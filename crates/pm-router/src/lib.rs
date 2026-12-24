//! Polymind router: provider catalog, BYOK key pools, OpenRouter-style routing,
//! fallbacks, presets, live stats and local runtime detection.
//!
//! Depends only on `pm-types`; concrete providers are built through the
//! injected [`ProviderFactory`].

mod labels;
mod local;
mod routing;
mod secrets;
mod state;
mod stats;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use pm_types::*;

pub use labels::saved_label;
pub use local::LocalRuntime;
pub use routing::{fold_provider_id, USAGE_STOPPED};
pub use secrets::{KeyringSecrets, MemorySecrets};
pub use state::KEYS_PREFIX;

use state::*;
use stats::{StatAcc, StatsBook};

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// A sign-in CLI check runs the tool (`--version`, `auth status`): slower than an HTTP probe.
const CLI_CHECK_TIMEOUT: Duration = Duration::from_secs(20);

/// Health detail of a provider whose saved key the keychain did not give back (locked, access denied).
pub const KEY_UNREADABLE: &str = "key_unreadable: the saved key could not be read from the system keychain";

/// Catalog terms of one provider (see [`Router::provider_terms`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderTerms {
    /// `free`, `trial` or `paid`.
    pub allowance: Allowance,
    /// An experimental CLI bridge: labelled, never used by Auto.
    pub experimental: bool,
    /// Only holds a key for media models (Studio); no chat models.
    pub media_only: bool,
}

/// The label a key is saved under (see [`Router::save_key`]). A label that looks like a saved one is that one
/// ([`saved_label`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySlot<'a> {
    /// The next free `key-N`.
    Next,
    /// This label, which must not be taken yet.
    New(&'a str),
    /// This label, which must exist (its key is replaced).
    Existing(&'a str),
    /// This label: added, or replaced when it exists.
    Any(&'a str),
}

/// Why [`Router::save_key`] saved nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySlotError {
    /// [`KeySlot::New`] and the label is taken.
    Taken,
    /// [`KeySlot::Existing`] and there is no such key.
    Missing,
}

/// The model router. Implements [`ModelRouter`].
pub struct Router {
    pub(crate) store: Arc<dyn Store>,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) factory: Arc<dyn ProviderFactory>,
    pub(crate) st: RwLock<State>,
    pub(crate) sink: RwLock<EventSink>,
    pub(crate) stats: Mutex<StatsBook>,
    pub(crate) rr: AtomicUsize,
    pub(crate) me: Weak<Router>,
    /// Serialises "snapshot state, then write it to the store": without it a slow write of an older
    /// snapshot (refresh, a failing request) can land after a newer one and win after a restart.
    pub(crate) persist_lock: tokio::sync::Mutex<()>,
    /// One change to the key pools at a time: "is this label free?", the keychain write and the list entry are one
    /// step, so two windows adding the same label cannot both succeed.
    keys_lock: tokio::sync::Mutex<()>,
    /// List a provider's models in the background after a key is added (on when background work is allowed).
    pub(crate) list_on_key_add: std::sync::atomic::AtomicBool,
}

fn invalid(m: impl Into<String>) -> PmError {
    PmError::Invalid(m.into())
}

/// How often the background task lists every enabled provider's models again.
const RELIST_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// A "no longer listed" flag is forgotten after this long.
const DELISTED_KEEP_MS: i64 = 30 * 86_400_000;

/// What one live listing changed, compared with the previous list and with the catalog defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListingDiff {
    /// Listed now, not before.
    pub added: Vec<String>,
    /// Listed (or a catalog default) before, not now: flagged in `delisted_models`.
    pub removed: Vec<String>,
    /// Catalog defaults the listing does not show.
    pub catalog_missing: Vec<String>,
    /// Listed models the catalog does not describe.
    pub not_in_catalog: usize,
}

pub(crate) fn map_health(e: &ProviderError) -> ProviderHealth {
    match e {
        ProviderError::Auth { .. } => ProviderHealth::AuthError,
        ProviderError::RateLimited { .. } | ProviderError::QuotaExhausted { .. } => ProviderHealth::RateLimited,
        _ => ProviderHealth::Down,
    }
}

impl Router {
    /// Embedded `catalog/providers.json`.
    pub fn builtin_catalog() -> &'static str {
        include_str!("../../../catalog/providers.json")
    }

    pub async fn new(
        store: Arc<dyn Store>,
        secrets: Arc<dyn SecretStore>,
        factory: Arc<dyn ProviderFactory>,
        catalog_json: &str,
    ) -> PmResult<Arc<Self>> {
        Self::build(store, secrets, factory, catalog_json, true).await
    }

    pub(crate) async fn build(
        store: Arc<dyn Store>,
        secrets: Arc<dyn SecretStore>,
        factory: Arc<dyn ProviderFactory>,
        catalog_json: &str,
        background: bool,
    ) -> PmResult<Arc<Self>> {
        let mut builtin: Vec<ProviderConfig> = serde_json::from_str(catalog_json)?;
        for b in &mut builtin {
            b.builtin = true;
        }
        let extras = catalog_extras(catalog_json);
        let media_only = extras.iter().filter(|(_, x)| x.media_only).map(|(id, _)| id.clone()).collect();

        let mut st = State { builtin, media_only, extras, ..Default::default() };

        if let Some(v) = store.kv_get(KV_CUSTOM).await? {
            match serde_json::from_value::<Vec<ProviderConfig>>(v) {
                Ok(mut c) => {
                    for p in &mut c {
                        p.builtin = false;
                    }
                    st.custom = c;
                }
                Err(e) => tracing::warn!("ignoring corrupt custom providers: {e}"),
            }
        }
        if let Some(v) = store.kv_get(KV_ENABLED).await? {
            if let Ok(m) = serde_json::from_value::<HashMap<String, bool>>(v) {
                st.enabled = m;
            }
        }
        for (k, v) in store.kv_list(KEYS_PREFIX).await? {
            let Some(pid) = k.strip_prefix(KEYS_PREFIX) else { continue };
            match serde_json::from_value::<Vec<KeyInfo>>(v) {
                Ok(list) => {
                    st.keys.insert(pid.to_string(), list);
                }
                Err(e) => tracing::warn!("ignoring corrupt key list for {pid}: {e}"),
            }
        }
        if let Some(v) = store.kv_get(KV_MODELS).await? {
            if let Ok(list) = serde_json::from_value::<Vec<ModelInfo>>(v) {
                for m in list {
                    // re-apply the catalog's current knowledge (free flags, retired defaults) to the cached listing
                    let m = match st.config(&m.provider) {
                        Some(cfg) => enrich_model(&cfg, m),
                        None => m,
                    };
                    st.models.entry(m.provider.clone()).or_default().push(m);
                }
            }
        }
        if store.kv_get(KV_MODELS_V1).await.ok().flatten().is_some() {
            // stale free flags; the background refresh lists the models again
            let _ = store.kv_delete(KV_MODELS_V1).await;
        }
        if let Some(v) = store.kv_get(KV_COOLDOWNS).await? {
            let now = now_ms();
            if let Ok(c) = serde_json::from_value::<PersistedCooldowns>(v) {
                st.model_cooldown = c.models.into_iter().filter(|(_, t)| *t > now).collect();
                st.provider_cooldown = c.providers.into_iter().filter(|(_, t)| *t > now).collect();
                st.model_gone = c.gone.into_iter().filter(|(_, t)| *t > now).collect();
            }
        }
        if let Some(v) = store.kv_get(KV_DELISTED).await? {
            let cutoff = now_ms() - DELISTED_KEEP_MS;
            if let Ok(m) = serde_json::from_value::<HashMap<String, i64>>(v) {
                st.delisted = m.into_iter().filter(|(_, t)| *t > cutoff).collect();
            }
        }
        let mut book = StatsBook::default();
        if let Some(v) = store.kv_get(KV_STATS).await? {
            if let Ok(m) = serde_json::from_value::<HashMap<String, StatAcc>>(v) {
                book.map = m;
            }
        }

        let router = Arc::new_cyclic(|me| Router {
            store,
            secrets,
            factory,
            st: RwLock::new(st),
            sink: RwLock::new(EventSink::noop()),
            stats: Mutex::new(book),
            rr: AtomicUsize::new(0),
            me: me.clone(),
            persist_lock: tokio::sync::Mutex::new(()),
            keys_lock: tokio::sync::Mutex::new(()),
            list_on_key_add: std::sync::atomic::AtomicBool::new(background),
        });

        if background {
            let r = router.clone();
            tokio::spawn(async move {
                r.detect_local_runtimes().await;
                let _ = <Router as ModelRouter>::refresh(&r).await;
            });
            // list the models again once a day, so retired and new models show up without a restart
            let weak = Arc::downgrade(&router);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(RELIST_EVERY).await;
                    let Some(r) = weak.upgrade() else { break };
                    let _ = <Router as ModelRouter>::refresh(&r).await;
                }
            });
        }
        Ok(router)
    }

    pub fn set_event_sink(&self, sink: EventSink) {
        if let Ok(mut s) = self.sink.write() {
            *s = sink;
        }
    }

    pub(crate) fn emit(&self, e: AgentEvent) {
        let sink = self.sink.read().map(|s| s.clone()).unwrap_or_else(|_| EventSink::noop());
        sink.emit(e);
    }

    // ---------------------------------------------------------------- persistence

    pub(crate) async fn persist_keys(&self, provider_id: &str) {
        let _g = self.persist_lock.lock().await;
        let list =self.st.read().unwrap().keys.get(provider_id).cloned().unwrap_or_default();
        let key = format!("{KEYS_PREFIX}{provider_id}");
        let res = match serde_json::to_value(&list) {
            Ok(v) => self.store.kv_set(&key, &v).await,
            Err(e) => Err(e.into()),
        };
        if let Err(e) = res {
            tracing::warn!("persisting keys of {provider_id} failed: {e}");
        }
    }

    async fn persist_enabled(&self) -> PmResult<()> {
        let _g = self.persist_lock.lock().await;
        let m =self.st.read().unwrap().enabled.clone();
        self.store.kv_set(KV_ENABLED, &serde_json::to_value(m)?).await
    }

    async fn persist_custom(&self) -> PmResult<()> {
        let _g = self.persist_lock.lock().await;
        let c =self.st.read().unwrap().custom.clone();
        self.store.kv_set(KV_CUSTOM, &serde_json::to_value(c)?).await
    }

    pub(crate) async fn persist_models(&self) {
        let _g = self.persist_lock.lock().await;
        let all: Vec<ModelInfo> = self.st.read().unwrap().models.values().flatten().cloned().collect();
        if let Ok(v) = serde_json::to_value(all) {
            if let Err(e) = self.store.kv_set(KV_MODELS, &v).await {
                tracing::warn!("persisting model cache failed: {e}");
            }
        }
    }

    /// Keyless model/provider cooldowns survive process restarts (CLI runs, app relaunch).
    pub(crate) async fn persist_cooldowns(&self) {
        let _g = self.persist_lock.lock().await;
        let now = now_ms();
        let c = {
            let st = self.st.read().unwrap();
            PersistedCooldowns {
                models: st.model_cooldown.iter().filter(|(_, t)| **t > now).map(|(k, v)| (k.clone(), *v)).collect(),
                providers: st.provider_cooldown.iter().filter(|(_, t)| **t > now).map(|(k, v)| (k.clone(), *v)).collect(),
                gone: st.model_gone.iter().filter(|(_, t)| **t > now).map(|(k, v)| (k.clone(), *v)).collect(),
            }
        };
        if let Ok(v) = serde_json::to_value(&c) {
            if let Err(e) = self.store.kv_set(KV_COOLDOWNS, &v).await {
                tracing::warn!("persisting cooldowns failed: {e}");
            }
        }
    }

    pub(crate) async fn flush_stats(&self) {
        let _g = self.persist_lock.lock().await;
        let v = {
            let mut b = self.stats.lock().unwrap();
            b.dirty = false;
            b.last_flush = now_ms();
            serde_json::to_value(&b.map)
        };
        if let Ok(v) = v {
            if let Err(e) = self.store.kv_set(KV_STATS, &v).await {
                tracing::warn!("persisting stats failed: {e}");
            }
        }
    }

    // ---------------------------------------------------------------- providers

    fn status_of(&self, cfg: &ProviderConfig, now: i64) -> ProviderStatus {
        Self::status_in(&self.st.read().unwrap(), cfg, now)
    }

    fn status_in(st: &State, cfg: &ProviderConfig, now: i64) -> ProviderStatus {
        let enabled = st.is_enabled(cfg);
        let (stored_health, last_error) = st.health.get(&cfg.id).cloned().unwrap_or((ProviderHealth::Unknown, None));
        let mut keys = st.keys.get(&cfg.id).cloned().unwrap_or_default();
        if keys.is_empty() {
            if let (Some(_), Some(env)) = (env_key(cfg), cfg.api_key_env.as_ref()) {
                keys.push(KeyInfo {
                    provider_id: cfg.id.clone(),
                    label: "env".into(),
                    masked: format!("${env}"),
                    priority: 1000,
                    enabled: true,
                    cooldown_until: None,
                    last_error: None,
                });
            }
        }
        for k in &mut keys {
            if k.cooldown_until.is_some_and(|t| t <= now) {
                k.cooldown_until = None;
            }
        }
        let health = match cfg.auth {
            AuthMethod::ApiKey if !st.has_key(cfg) && keys.is_empty() => ProviderHealth::NoKey,
            AuthMethod::CliLogin if !cli_installed(cfg) => ProviderHealth::NotInstalled,
            // checked: the tool cannot start, or its login expired / is not accepted
            AuthMethod::CliLogin if st.cli_ready.get(&cfg.id).is_some_and(|r| r.installed == Some(false)) => ProviderHealth::NotInstalled,
            AuthMethod::CliLogin if st.cli_ready.get(&cfg.id).is_some_and(|r| r.logged_in == Some(false)) => ProviderHealth::AuthError,
            AuthMethod::None if cfg.tier == ProviderTier::Local && !st.local_running.contains(&cfg.id) => {
                if stored_health == ProviderHealth::Down {
                    ProviderHealth::Down
                } else {
                    ProviderHealth::NotInstalled
                }
            }
            _ => stored_health,
        };
        let (requests_today, tokens_today) = st.usage_for(&cfg.id, now);
        ProviderStatus {
            config: cfg.clone(),
            enabled,
            health,
            keys,
            model_count: st.provider_models(cfg).len(),
            requests_today,
            tokens_today,
            last_error,
        }
    }

    pub async fn list_providers(&self) -> Vec<ProviderStatus> {
        let now = now_ms();
        let cfgs = self.st.read().unwrap().all_configs();
        cfgs.iter().map(|c| self.status_of(c, now)).collect()
    }

    /// [`Self::list_providers`], each with its [`Self::cli_problem`]. Both are read at once: a sign-in check that ends in
    /// between cannot make a provider "signed out" without the reason, or the other way round.
    pub fn providers_with_problems(&self) -> Vec<(ProviderStatus, Option<&'static str>)> {
        let now = now_ms();
        let st = self.st.read().unwrap();
        st.all_configs().iter().map(|c| (Self::status_in(&st, c, now), st.cli_ready.get(&c.id).and_then(|r| r.problem))).collect()
    }

    fn require_config(&self, provider_id: &str) -> PmResult<ProviderConfig> {
        self.st
            .read()
            .unwrap()
            .config(provider_id)
            .ok_or_else(|| PmError::NotFound(format!("provider '{provider_id}'")))
    }

    pub async fn set_provider_enabled(&self, provider_id: &str, enabled: bool) -> PmResult<()> {
        self.require_config(provider_id)?;
        self.st.write().unwrap().enabled.insert(provider_id.to_string(), enabled);
        self.persist_enabled().await
    }

    /// The secret store the router keeps its keys in (other features keep their own secrets next to them).
    pub fn secret_store(&self) -> Arc<dyn SecretStore> {
        self.secrets.clone()
    }

    /// Adds a key, or replaces the one with this label, also when it is written another way ([`saved_label`]).
    pub async fn add_key(&self, provider_id: &str, label: &str, key: &str) -> PmResult<KeyInfo> {
        match self.save_key(provider_id, KeySlot::Any(label), key).await? {
            Ok(info) => Ok(info),
            Err(_) => Err(invalid("the key could not be saved")), // `Any` refuses no label
        }
    }

    /// Saves a key under `slot`. The label check and the save are one step, whatever other windows do meanwhile.
    pub async fn save_key(&self, provider_id: &str, slot: KeySlot<'_>, key: &str) -> PmResult<Result<KeyInfo, KeySlotError>> {
        let key = key.trim();
        if key.is_empty() {
            return Err(invalid("API key must not be empty"));
        }
        let guard = self.keys_lock.lock().await;
        self.require_config(provider_id)?;
        let keys = self.st.read().unwrap().keys.get(provider_id).cloned().unwrap_or_default();
        let taken = |l: &str| saved_label(&keys, l).is_some();
        let label = match slot {
            KeySlot::Next => {
                let mut n = keys.len() + 1;
                while taken(&format!("key-{n}")) {
                    n += 1;
                }
                format!("key-{n}")
            }
            KeySlot::New(l) | KeySlot::Existing(l) | KeySlot::Any(l) => saved_label(&keys, l.trim()).unwrap_or(l.trim()).to_string(),
        };
        let label = label.as_str();
        if label.is_empty() {
            return Err(invalid("key label must not be empty"));
        }
        match slot {
            KeySlot::New(_) if taken(label) => return Ok(Err(KeySlotError::Taken)),
            KeySlot::Existing(_) if !taken(label) => return Ok(Err(KeySlotError::Missing)),
            _ => {}
        }
        self.secrets.set(provider_id, label, key).await.map_err(|e| PmError::Other(format!("storing secret failed: {e}")))?;
        let info = {
            let mut st = self.st.write().unwrap();
            let list = st.keys.entry(provider_id.to_string()).or_default();
            let masked = mask_key(key);
            let info = if let Some(k) = list.iter_mut().find(|k| k.label == label) {
                k.masked = masked;
                k.enabled = true;
                k.cooldown_until = None;
                k.last_error = None;
                k.clone()
            } else {
                let priority = list.iter().map(|k| k.priority).max().map(|p| p + 1).unwrap_or(0);
                let k = KeyInfo {
                    provider_id: provider_id.to_string(),
                    label: label.to_string(),
                    masked,
                    priority,
                    enabled: true,
                    cooldown_until: None,
                    last_error: None,
                };
                list.push(k.clone());
                k
            };
            st.enabled.insert(provider_id.to_string(), true);
            st.health.remove(provider_id);
            info
        };
        drop(guard);
        self.persist_keys(provider_id).await;
        self.persist_enabled().await?;
        if self.list_on_key_add.load(std::sync::atomic::Ordering::Relaxed) {
            // a new key: list what this account can use now (in the background, the call returns at once)
            if let Some(r) = self.me.upgrade() {
                let id = provider_id.to_string();
                tokio::spawn(async move {
                    if let Err(e) = r.refresh_provider(&id).await {
                        tracing::info!(provider = %id, "listing models after a key was added failed: {}", scrub_account_ids(&e.to_string()));
                    }
                });
            }
        }
        Ok(Ok(info))
    }

    /// Lists one provider's models now (after a key is added; also used by the daily refresh through `refresh`).
    pub async fn refresh_provider(&self, provider_id: &str) -> Result<ListingDiff, ProviderError> {
        let cfg = self.require_config(provider_id).map_err(|e| ProviderError::other(e.to_string()))?;
        let now = now_ms();
        let plan = self.key_plan(&cfg, now, false);
        let cred = match plan.into_iter().next() {
            Some(p) => self.resolve_cred(&cfg, p, &mut HashMap::new()).await,
            None => None,
        };
        if cfg.auth == AuthMethod::ApiKey && cred.is_none() {
            return Err(ProviderError::Auth { message: "no key".into() });
        }
        let provider = self.factory.build(&cfg, cred.as_ref().and_then(|c| c.secret.clone()));
        let models = match tokio::time::timeout(PROBE_TIMEOUT, provider.list_models()).await {
            Ok(r) => r?,
            Err(_) => return Err(ProviderError::network("timed out after 10s")),
        };
        let diff = self.apply_listing(&cfg, models);
        self.persist_models().await;
        self.persist_delisted().await;
        self.emit(AgentEvent::Status { topic: "router.models".into(), payload: serde_json::json!({}) });
        Ok(diff)
    }

    /// Stores a provider's live listing, flags models it no longer shows and logs the change against the catalog.
    pub(crate) fn apply_listing(&self, cfg: &ProviderConfig, models: Vec<ModelInfo>) -> ListingDiff {
        let models: Vec<ModelInfo> = models.into_iter().filter(is_chat_model).map(|m| enrich_model(cfg, m)).collect();
        if models.is_empty() {
            return ListingDiff::default();
        }
        let now = now_ms();
        let ids: std::collections::BTreeSet<&str> = models.iter().map(|m| m.id.as_str()).collect();
        let catalog: Vec<&str> = cfg.default_models.iter().map(|m| m.id.as_str()).collect();
        let mut st = self.st.write().unwrap();
        let before: Vec<String> = match st.models.get(&cfg.id) {
            Some(old) if !old.is_empty() => old.iter().map(|m| m.id.clone()).collect(),
            _ => catalog.iter().map(|s| s.to_string()).collect(),
        };
        let mut diff = ListingDiff {
            added: ids.iter().filter(|id| !before.iter().any(|b| b == *id)).map(|s| s.to_string()).collect(),
            removed: before.iter().filter(|b| !ids.contains(b.as_str())).cloned().collect(),
            catalog_missing: catalog.iter().filter(|c| !ids.contains(*c)).map(|s| s.to_string()).collect(),
            not_in_catalog: ids.iter().filter(|id| !catalog.contains(id)).count(),
        };
        diff.removed.sort();
        for id in &diff.removed {
            st.delisted.insert(format!("{}/{id}", cfg.id), now);
        }
        for id in &ids {
            st.delisted.remove(&format!("{}/{id}", cfg.id));
        }
        st.models.insert(cfg.id.clone(), models);
        drop(st);
        if !diff.added.is_empty() || !diff.removed.is_empty() || !diff.catalog_missing.is_empty() {
            tracing::info!(
                provider = %cfg.id,
                added = ?diff.added,
                removed = ?diff.removed,
                catalog_missing = ?diff.catalog_missing,
                not_in_catalog = diff.not_in_catalog,
                "model listing differs from the previous list or the catalog"
            );
        }
        diff
    }

    /// A provider's catalog terms as the router applies them: catalog extras for builtin providers, else what the
    /// tier implies. `None` for an unknown id. Lets Accounts badge a provider that has no listed models without
    /// reading the catalog again (S1-60), and label media-only providers (S2-127).
    pub fn provider_terms(&self, provider_id: &str) -> Option<ProviderTerms> {
        let st = self.st.read().unwrap();
        let cfg = st.config(provider_id)?;
        Some(ProviderTerms { allowance: st.allowance(&cfg), experimental: st.is_experimental(&cfg), media_only: st.is_media_only(&cfg) })
    }

    /// Models a live listing stopped showing (`provider/model`, since when, unix ms), newest first.
    pub fn delisted_models(&self) -> Vec<(String, i64)> {
        let st = self.st.read().unwrap();
        let mut v: Vec<(String, i64)> = st.delisted.iter().map(|(k, t)| (k.clone(), *t)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }

    pub(crate) async fn persist_delisted(&self) {
        let _g = self.persist_lock.lock().await;
        let m = self.st.read().unwrap().delisted.clone();
        if let Ok(v) = serde_json::to_value(m) {
            if let Err(e) = self.store.kv_set(KV_DELISTED, &v).await {
                tracing::warn!("persisting delisted models failed: {e}");
            }
        }
    }

    pub async fn remove_key(&self, provider_id: &str, label: &str) -> PmResult<()> {
        // Labels are stored trimmed (`add_key`), so a label with stray spaces must still match.
        let label = label.trim();
        let not_found = || PmError::NotFound(format!("key '{label}' of '{provider_id}'"));
        let _keys = self.keys_lock.lock().await;
        if !self.st.read().unwrap().keys.get(provider_id).is_some_and(|l| l.iter().any(|k| k.label == label)) {
            return Err(not_found());
        }
        // Secret first: if the keychain refuses, nothing changed and the key stays listed (and usable),
        // instead of vanishing from the list now and coming back after a restart.
        self.secrets.delete(provider_id, label).await.map_err(PmError::Other)?;
        {
            let mut st = self.st.write().unwrap();
            let list = st.keys.get_mut(provider_id).ok_or_else(not_found)?;
            let before = list.len();
            list.retain(|k| k.label != label);
            if list.len() == before {
                return Err(not_found());
            }
            st.health.remove(provider_id);
        }
        self.persist_keys(provider_id).await;
        Ok(())
    }

    pub async fn set_key_priority(&self, provider_id: &str, label: &str, priority: i32) -> PmResult<()> {
        let label = label.trim();
        {
            let mut st = self.st.write().unwrap();
            let k = st
                .keys
                .get_mut(provider_id)
                .and_then(|l| l.iter_mut().find(|k| k.label == label))
                .ok_or_else(|| PmError::NotFound(format!("key '{label}' of '{provider_id}'")))?;
            k.priority = priority;
        }
        self.persist_keys(provider_id).await;
        Ok(())
    }

    /// Sets the order the keys are tried in, first to last, in one step. Keys `order` does not name keep their own
    /// order after the named ones, so no two keys end up with the same priority. An unknown or repeated label changes
    /// nothing.
    pub async fn set_key_order(&self, provider_id: &str, order: &[String]) -> PmResult<()> {
        {
            let mut st = self.st.write().unwrap();
            let list = st.keys.entry(provider_id.to_string()).or_default();
            let mut full: Vec<String> = Vec::with_capacity(list.len());
            for l in order {
                if !list.iter().any(|k| &k.label == l) {
                    return Err(PmError::NotFound(format!("key '{l}' of '{provider_id}'")));
                }
                if full.contains(l) {
                    return Err(invalid(format!("key '{l}' is listed twice")));
                }
                full.push(l.clone());
            }
            let mut rest: Vec<(i32, String)> = list.iter().filter(|k| !full.contains(&k.label)).map(|k| (k.priority, k.label.clone())).collect();
            rest.sort();
            full.extend(rest.into_iter().map(|(_, l)| l));
            for k in list.iter_mut() {
                let at = full.iter().position(|l| l == &k.label).unwrap_or(full.len());
                k.priority = (at as i32) * 10;
            }
        }
        self.persist_keys(provider_id).await;
        Ok(())
    }

    /// Check credentials/connectivity of one provider and refresh its model list.
    pub async fn test_provider(&self, provider_id: &str) -> PmResult<ProviderStatus> {
        let cfg = self.require_config(provider_id)?;
        if self.st.read().unwrap().is_media_only(&cfg) {
            // a media key holder has no chat endpoint to probe: a stored key is all the router can check
            let mut st = self.st.write().unwrap();
            let health = if st.has_key(&cfg) { ProviderHealth::Ok } else { ProviderHealth::NoKey };
            st.health.insert(cfg.id.clone(), (health, None));
            drop(st);
            return Ok(self.status_of(&cfg, now_ms()));
        }
        if cfg.tier == ProviderTier::Local {
            self.detect_local_runtimes().await;
        }
        // A manual test is how a model marked unavailable (404 / 410) gets another chance.
        self.clear_unavailable(&cfg.id).await;
        if cfg.auth == AuthMethod::CliLogin && cli_installed(&cfg) {
            let provider = self.factory.build(&cfg, None);
            let res = tokio::time::timeout(CLI_CHECK_TIMEOUT, provider.health()).await;
            self.note_cli_check(&cfg.id, res.ok());
        }
        let now = now_ms();
        let need_key = cfg.auth == AuthMethod::ApiKey;
        let mut plan = self.key_plan(&cfg, now, false);
        if plan.is_empty() && need_key {
            // Every stored key was switched off after an auth error. A manual test is how one comes back
            // (the provider re-activated it): test the first of them instead of reporting "no key".
            let parked = {
                let st = self.st.read().unwrap();
                let mut l: Vec<KeyInfo> = st.keys.get(&cfg.id).map(|l| l.iter().filter(|k| !k.enabled).cloned().collect()).unwrap_or_default();
                l.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.label.cmp(&b.label)));
                l.into_iter().next().map(|k| k.label)
            };
            if let Some(label) = parked {
                plan.push(routing::PlanItem { label: Some(label), env_secret: None });
            }
        }
        let first = match plan.into_iter().next() {
            Some(p) => Some(self.resolve_cred(&cfg, p, &mut HashMap::new()).await),
            None => None,
        };
        match first {
            None if need_key => {
                self.st.write().unwrap().health.insert(cfg.id.clone(), (ProviderHealth::NoKey, None));
            }
            None => {
                self.st.write().unwrap().health.insert(cfg.id.clone(), (ProviderHealth::NoKey, None));
            }
            Some(None) => {
                // a key is saved but the keychain did not give it back (S1-30): say so, not just "no key"
                self.st.write().unwrap().health.insert(cfg.id.clone(), (ProviderHealth::NoKey, Some(KEY_UNREADABLE.into())));
            }
            Some(Some(cred)) => {
                let provider = self.factory.build(&cfg, cred.secret.clone());
                let res = tokio::time::timeout(PROBE_TIMEOUT, provider.list_models()).await;
                match res {
                    Ok(Ok(models)) => {
                        self.apply_listing(&cfg, models);
                        {
                            let mut st = self.st.write().unwrap();
                            // a CLI lists its models even when signed out: keep the sign-in state its check found
                            if !st.cli_ready.get(&cfg.id).is_some_and(|r| r.known_not_ready()) {
                                st.health.insert(cfg.id.clone(), (ProviderHealth::Ok, None));
                            }
                            if let Some(label) = &cred.label {
                                if let Some(k) = st.keys.get_mut(&cfg.id).and_then(|l| l.iter_mut().find(|k| &k.label == label)) {
                                    k.last_error = None;
                                    k.enabled = true;
                                }
                            }
                        }
                        self.persist_models().await;
                        self.persist_delisted().await;
                    }
                    Ok(Err(e)) => self.note_probe_error(&cfg.id, &cred, &e),
                    Err(_) => {
                        let e = ProviderError::network("timed out after 10s");
                        self.note_probe_error(&cfg.id, &cred, &e);
                    }
                }
                self.persist_keys(&cfg.id).await;
            }
        }
        Ok(self.status_of(&cfg, now_ms()))
    }

    fn note_probe_error(&self, provider_id: &str, cred: &routing::Cred, e: &ProviderError) {
        let text = scrub_account_ids(&e.to_string());
        let mut st = self.st.write().unwrap();
        st.health.insert(provider_id.to_string(), (map_health(e), Some(text.clone())));
        if let Some(label) = &cred.label {
            if let Some(k) = st.keys.get_mut(provider_id).and_then(|l| l.iter_mut().find(|k| &k.label == label)) {
                k.last_error = Some(text);
            }
        }
    }

    /// Record a sign-in CLI check (`None` = it did not answer in time: nothing learned).
    fn note_cli_check(&self, provider_id: &str, res: Option<Result<(), ProviderError>>) {
        let Some(res) = res else { return };
        let mut st = self.st.write().unwrap();
        let r = match &res {
            Ok(()) => CliReadiness { installed: Some(true), logged_in: Some(true), ..Default::default() },
            Err(ProviderError::Unsupported { .. }) => CliReadiness { installed: Some(false), ..Default::default() },
            Err(e @ ProviderError::Auth { .. }) => {
                let problem = cli_sign_in_problem(&e.to_string());
                CliReadiness { installed: Some(true), logged_in: Some(false), problem, problem_at: if problem.is_some() { now_ms() } else { 0 } }
            }
            Err(_) => return,
        };
        st.cli_ready.insert(provider_id.to_string(), r);
        match res {
            Ok(()) => {
                st.provider_cooldown.remove(provider_id);
                st.health.insert(provider_id.to_string(), (ProviderHealth::Ok, None));
            }
            Err(e) => {
                let h = if r.installed == Some(false) { ProviderHealth::NotInstalled } else { ProviderHealth::AuthError };
                st.health.insert(provider_id.to_string(), (h, Some(scrub_account_ids(&e.to_string()))));
            }
        }
    }

    /// What the Accounts page found for a sign-in CLI (`installed` / `logged_in`, `None` = could not tell). A CLI that is
    /// known not installed or signed out is not offered by routing until a later check finds it ready.
    pub fn set_cli_readiness(&self, provider_id: &str, installed: Option<bool>, logged_in: Option<bool>) {
        self.note_cli_detection(provider_id, installed, logged_in, None, None);
    }

    /// [`Self::set_cli_readiness`] with what the check learned about the sign-in: `problem` (`"sign_in_again"` or
    /// `"not_eligible"`, from the CLI's own check) and `signed_in_at`, when the sign-in file it was judged by last
    /// changed (`None` = a live check answered). An expired login or an ineligible account seen in a real run stays
    /// until the user signs in again (a newer sign-in file) or a live check passes: an old sign-in file alone does not
    /// make the CLI ready again.
    pub fn note_cli_detection(&self, provider_id: &str, installed: Option<bool>, logged_in: Option<bool>, problem: Option<&str>, signed_in_at: Option<i64>) {
        let mut st = self.st.write().unwrap();
        let prev = st.cli_ready.get(provider_id).copied().unwrap_or_default();
        let problem = problem.and_then(|p| [CLI_SIGN_IN_AGAIN, CLI_NOT_ELIGIBLE].into_iter().find(|k| *k == p));
        let mut r = CliReadiness {
            installed,
            logged_in: if installed == Some(false) { None } else { logged_in },
            problem: if installed == Some(false) { None } else { problem },
            problem_at: if problem.is_some() { now_ms() } else { 0 },
        };
        let stale_sign_in = r.logged_in == Some(true) && signed_in_at.is_some_and(|t| t <= prev.problem_at);
        let unknown = r.logged_in.is_none() && installed != Some(false);
        if prev.problem.is_some() && (stale_sign_in || unknown) {
            r.logged_in = Some(false);
            r.problem = prev.problem;
            r.problem_at = prev.problem_at;
        }
        if r.installed == Some(true) && r.logged_in == Some(true) {
            st.provider_cooldown.remove(provider_id);
            if st.health.get(provider_id).is_some_and(|h| matches!(h.0, ProviderHealth::AuthError | ProviderHealth::NotInstalled)) {
                st.health.insert(provider_id.to_string(), (ProviderHealth::Ok, None));
            }
        }
        st.cli_ready.insert(provider_id.to_string(), r);
    }

    /// Why a sign-in CLI is not ready, when known: `"sign_in_again"` (its login expired) or `"not_eligible"`.
    pub fn cli_problem(&self, provider_id: &str) -> Option<&'static str> {
        self.st.read().unwrap().cli_ready.get(provider_id).and_then(|r| r.problem)
    }

    /// Models that answered 404 / 410 and are not offered until the given time (`provider/model`, until ms).
    pub fn unavailable_models(&self) -> Vec<(String, i64)> {
        let now = now_ms();
        let st = self.st.read().unwrap();
        let mut v: Vec<(String, i64)> = st.model_gone.iter().filter(|(_, t)| **t > now).map(|(k, t)| (k.clone(), *t)).collect();
        v.sort();
        v
    }

    /// Give every model of a provider that was marked unavailable another chance.
    pub async fn clear_unavailable(&self, provider_id: &str) {
        let prefix = format!("{provider_id}/");
        let changed = {
            let mut st = self.st.write().unwrap();
            let before = st.model_gone.len();
            st.model_gone.retain(|k, _| !k.starts_with(&prefix));
            before != st.model_gone.len()
        };
        if changed {
            self.persist_cooldowns().await;
        }
    }

    pub async fn save_custom_provider(&self, mut cfg: ProviderConfig) -> PmResult<()> {
        let id = cfg.id.trim().to_string();
        if id.is_empty() || id.contains('/') || id.contains(char::is_whitespace) {
            return Err(invalid("provider id must be non-empty and contain no '/' or whitespace"));
        }
        if cfg.kind != ProviderKind::CliBridge && cfg.base_url.as_deref().map(str::trim).unwrap_or("").is_empty() {
            return Err(invalid("custom provider needs a base URL"));
        }
        cfg.id = id;
        cfg.builtin = false;
        for m in &mut cfg.default_models {
            m.provider = cfg.id.clone();
        }
        let endpoint_changed = {
            let mut st = self.st.write().unwrap();
            let changed = st.config(&cfg.id).is_some_and(|old| old.kind != cfg.kind || old.base_url != cfg.base_url);
            if changed {
                // Models and health came from the old endpoint: drop them so pickers and the status card do
                // not show another server's list until the next test/refresh.
                st.models.remove(&cfg.id);
                st.health.remove(&cfg.id);
                let prefix = format!("{}/", cfg.id);
                st.model_gone.retain(|k, _| !k.starts_with(&prefix));
            }
            st.custom.retain(|c| c.id != cfg.id);
            st.custom.push(cfg);
            changed
        };
        self.persist_custom().await?;
        if endpoint_changed {
            self.persist_models().await;
        }
        Ok(())
    }

    /// Deletes a custom provider (or reverts a built-in override), its keys and cached models.
    pub async fn delete_custom_provider(&self, provider_id: &str) -> PmResult<()> {
        let _keys = self.keys_lock.lock().await;
        let (labels, overrides_builtin): (Vec<String>, bool) = {
            let mut st = self.st.write().unwrap();
            let before = st.custom.len();
            st.custom.retain(|c| c.id != provider_id);
            if st.custom.len() == before {
                return Err(PmError::NotFound(format!("custom provider '{provider_id}'")));
            }
            st.models.remove(provider_id);
            st.health.remove(provider_id);
            if !st.builtin.iter().any(|b| b.id == provider_id) {
                st.enabled.remove(provider_id);
                (st.keys.remove(provider_id).map(|l| l.into_iter().map(|k| k.label).collect()).unwrap_or_default(), false)
            } else {
                (Vec::new(), true)
            }
        };
        for l in labels {
            let _ = self.secrets.delete(provider_id, &l).await;
        }
        // Reverting a built-in override keeps the built-in's keys: their persisted list must survive a restart.
        if !overrides_builtin {
            let _ = self.store.kv_delete(&format!("{KEYS_PREFIX}{provider_id}")).await;
        }
        self.persist_custom().await?;
        self.persist_enabled().await?;
        self.persist_models().await;
        Ok(())
    }

    // ---------------------------------------------------------------- presets

    pub async fn list_presets(&self) -> PmResult<Vec<Preset>> {
        let mut out = Vec::new();
        for (k, v) in self.store.kv_list(PRESET_PREFIX).await? {
            match serde_json::from_value::<Preset>(v) {
                Ok(p) => out.push(p),
                Err(e) => tracing::warn!("ignoring corrupt preset {k}: {e}"),
            }
        }
        out.sort_by(|a, b| a.slug.cmp(&b.slug));
        Ok(out)
    }

    pub(crate) async fn load_preset(&self, slug: &str) -> PmResult<Option<Preset>> {
        match self.store.kv_get(&format!("{PRESET_PREFIX}{slug}")).await? {
            Some(v) => Ok(Some(serde_json::from_value(v)?)),
            None => Ok(None),
        }
    }

    /// Saves a preset; bumps `version` and sets `updated_at`.
    pub async fn save_preset(&self, mut p: Preset) -> PmResult<Preset> {
        let slug = p.slug.trim().to_string();
        if slug.is_empty() || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
            return Err(invalid("preset slug must be non-empty and use only letters, digits, '-', '_' or '.'"));
        }
        if p.models.is_empty() {
            return Err(invalid("preset needs at least one model"));
        }
        let prev = self.load_preset(&slug).await?.map(|x| x.version).unwrap_or(0);
        p.slug = slug;
        p.version = prev + 1;
        p.updated_at = now_ms();
        self.store.kv_set(&format!("{PRESET_PREFIX}{}", p.slug), &serde_json::to_value(&p)?).await?;
        Ok(p)
    }

    pub async fn delete_preset(&self, slug: &str) -> PmResult<()> {
        self.store.kv_delete(&format!("{PRESET_PREFIX}{}", slug.trim())).await
    }

    // ---------------------------------------------------------------- stats

    pub async fn model_stats(&self) -> Vec<ModelStats> {
        self.stats.lock().unwrap().to_vec()
    }

    // ---------------------------------------------------------------- aliases

    pub fn default_aliases() -> Vec<ModelAlias> {
        fn model(handle: &str, primary: &str, fallbacks: &[&str]) -> ModelAlias {
            ModelAlias {
                handle: handle.to_string(),
                target: RouteTarget::Model {
                    model: primary.parse().expect("valid builtin model ref"),
                    fallbacks: fallbacks.iter().map(|f| f.parse().expect("valid builtin model ref")).collect(),
                },
            }
        }
        fn auto(handle: &str, tags: &[&str]) -> ModelAlias {
            ModelAlias {
                handle: handle.to_string(),
                target: RouteTarget::Auto { tags: tags.iter().map(|t| t.to_string()).collect() },
            }
        }
        vec![
            model("claude", "anthropic/claude-sonnet-5-5", &["claude-cli/sonnet", "openrouter/anthropic/claude-sonnet-5-5"]),
            model("gpt", "openai/gpt-6.3-astra", &["codex-cli/gpt-6.3-astra", "openrouter/openai/gpt-6.3-astra"]),
            model("gemini", "gemini/gemini-3.8-flash", &["gemini-cli/gemini-3.8-flash"]),
            model("deepseek", "deepseek/deepseek-v4-pro", &["deepseek/deepseek-flash", "huggingface/deepseek-ai/DeepSeek-V4.1-Flash", "ovh/DeepSeek-V4.1-Flash-1017"]),
            model("grok", "xai/grok-4.7", &["xai/grok-4.3"]),
            // Groq retired its Llama models (404 since 2026-08): Llama comes from OVH, Groq's handle uses its successor.
            model("llama", "ovh/Meta-Llama-3_3-70B-Instruct", &["nvidia/nemotron-3.5-lightning-30b-a3b"]),
            model("groq", "groq/openai/gpt-oss-120b", &["groq/openai/gpt-oss-20b"]),
            model("mistral", "mistral/mistral-medium-latest", &["mistral/mistral-small-latest"]),
            model("kimi", "moonshot/kimi-k3.1-pro", &["nvidia/moonshotai/kimi-k3.1-pro", "huggingface/moonshotai/Kimi-K3.1-Pro"]),
            model("qwen", "qwen/qwen4-max", &["groq/qwen/qwen3.8-27b", "ovh/Qwen3.6-27B", "cerebras/qwen-3.8-27b"]),
            auto("local", &["local"]),
            auto("free", &["free"]),
            auto("fast", &["fast", "free"]),
            auto("coder", &["coding"]),
        ]
    }

    /// Picks the first target whose provider is usable (enabled + credentials/runtime),
    /// else the next fallback. Returns `None` when nothing is usable.
    pub async fn resolve_alias(&self, handle: &str, aliases: &[ModelAlias]) -> Option<RouteTarget> {
        let h = handle.trim().trim_start_matches('@').to_lowercase();
        let alias = aliases.iter().find(|a| a.handle.trim_start_matches('@').to_lowercase() == h)?;
        match &alias.target {
            RouteTarget::Model { model, fallbacks } => {
                let now = now_ms();
                let chain: Vec<&ModelRef> = std::iter::once(model).chain(fallbacks.iter()).collect();
                let st = self.st.read().unwrap();
                let idx = chain.iter().position(|m| st.config(&m.provider).is_some_and(|c| st.is_usable(&c, now)))?;
                Some(RouteTarget::Model {
                    model: chain[idx].clone(),
                    fallbacks: chain[idx + 1..].iter().map(|m| (*m).clone()).collect(),
                })
            }
            RouteTarget::Auto { .. } => Some(alias.target.clone()),
            RouteTarget::Preset { slug } => match self.load_preset(slug).await {
                Ok(Some(_)) => Some(alias.target.clone()),
                _ => None,
            },
        }
    }
}

#[async_trait]
impl ModelRouter for Router {
    async fn chat_stream(
        &self,
        target: &RouteTarget,
        prefs: &RoutingPrefs,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<(ModelRef, ChatStream), ProviderError> {
        self.route_chat(target, prefs, req, cancel).await
    }

    async fn list_models(&self) -> Vec<ModelInfo> {
        self.st.read().unwrap().enabled_models()
    }

    async fn get_model(&self, m: &ModelRef) -> Option<ModelInfo> {
        self.st.read().unwrap().find_model(m)
    }

    /// For Auto the head of `auto_candidates` (same filters, order and provider preference as a real request); for a
    /// fixed model that model. Presets are not resolved here.
    async fn first_candidate(&self, target: &RouteTarget, prefs: &RoutingPrefs, tools: bool) -> Option<ModelRef> {
        match target {
            RouteTarget::Model { model, .. } => Some(model.clone()),
            RouteTarget::Auto { tags } => self.auto_candidates(tags, prefs, &routing::Needs { tools, ..Default::default() }).into_iter().next(),
            RouteTarget::Preset { .. } => None,
        }
    }

    async fn refresh(&self) -> Result<(), ProviderError> {
        self.detect_local_runtimes().await;
        let now = now_ms();
        let cfgs: Vec<ProviderConfig> = {
            let st = self.st.read().unwrap();
            st.all_configs().into_iter().filter(|c| st.is_enabled(c) && !st.is_media_only(c)).collect()
        };
        let mut jobs = Vec::new();
        for cfg in cfgs {
            let plan = self.key_plan(&cfg, now, false);
            let cred = match plan.into_iter().next() {
                Some(p) => self.resolve_cred(&cfg, p, &mut HashMap::new()).await,
                None => None,
            };
            if cfg.auth == AuthMethod::ApiKey && cred.is_none() {
                continue;
            }
            if cfg.tier == ProviderTier::Local && !self.st.read().unwrap().local_running.contains(&cfg.id) {
                continue;
            }
            let provider = self.factory.build(&cfg, cred.as_ref().and_then(|c| c.secret.clone()));
            let check_cli = cfg.auth == AuthMethod::CliLogin && cli_installed(&cfg);
            jobs.push(async move {
                // a sign-in CLI that is on PATH may still be broken or signed out: check before offering its models
                let cli = if check_cli { tokio::time::timeout(CLI_CHECK_TIMEOUT, provider.health()).await.ok().map(Some) } else { None };
                let res = tokio::time::timeout(PROBE_TIMEOUT, provider.list_models()).await;
                (cfg, cred, res, cli)
            });
        }
        let results = futures::future::join_all(jobs).await;
        for (cfg, cred, res, cli) in results {
            if let Some(check) = cli {
                self.note_cli_check(&cfg.id, check);
            }
            match res {
                Ok(Ok(models)) => {
                    self.apply_listing(&cfg, models);
                    let mut st = self.st.write().unwrap();
                    if !st.cli_ready.get(&cfg.id).is_some_and(|r| r.known_not_ready()) {
                        st.health.insert(cfg.id.clone(), (ProviderHealth::Ok, None));
                    }
                }
                Ok(Err(e)) => {
                    if let Some(c) = &cred {
                        self.note_probe_error(&cfg.id, c, &e);
                    } else {
                        self.st.write().unwrap().health.insert(cfg.id.clone(), (map_health(&e), Some(scrub_account_ids(&e.to_string()))));
                    }
                }
                Err(_) => {
                    let e = ProviderError::network("timed out after 10s");
                    if let Some(c) = &cred {
                        self.note_probe_error(&cfg.id, c, &e);
                    } else {
                        self.st.write().unwrap().health.insert(cfg.id.clone(), (ProviderHealth::Down, Some(e.to_string())));
                    }
                }
            }
        }
        self.persist_models().await;
        self.persist_delisted().await;
        let ids: Vec<String> = self.st.read().unwrap().keys.keys().cloned().collect();
        for id in ids {
            self.persist_keys(&id).await;
        }
        self.emit(AgentEvent::Status { topic: "router.models".into(), payload: serde_json::json!({}) });
        Ok(())
    }
}
