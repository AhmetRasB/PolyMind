//! In-memory router state (guarded by one `RwLock`) and its pure helpers.

use std::collections::{BTreeMap, HashMap, HashSet};

use pm_types::*;

/// Store key prefix of a provider's key list: `router/keys/<provider>` holds a JSON array of `KeyInfo`.
/// Media (`pm-media`) reads it too, so keys added on the Accounts page unlock media models.
pub const KEYS_PREFIX: &str = "router/keys/";
pub(crate) const KV_CUSTOM: &str = "router/providers/custom";
pub(crate) const KV_ENABLED: &str = "router/providers/enabled";
/// Model cache. Version 2: the free flag of gateway and subscription models is computed by the current rules (a
/// version-1 cache had rewritten unknown prices to "free", so it cannot be re-checked and is dropped).
pub(crate) const KV_MODELS: &str = "router/models.v2";
pub(crate) const KV_MODELS_V1: &str = "router/models";
pub(crate) const KV_STATS: &str = "router/stats";
pub(crate) const KV_COOLDOWNS: &str = "router/cooldowns";
/// `provider/model` -> unix ms: models a live listing no longer shows.
pub(crate) const KV_DELISTED: &str = "router/delisted";
pub(crate) const PRESET_PREFIX: &str = "router/presets/";

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct PersistedCooldowns {
    #[serde(default)]
    pub models: HashMap<String, i64>,
    #[serde(default)]
    pub providers: HashMap<String, i64>,
    /// `provider/model` -> until: models that answered 404 / 410 (gone).
    #[serde(default)]
    pub gone: HashMap<String, i64>,
}

/// What the last check of a sign-in CLI found. `None` = not checked / could not tell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CliReadiness {
    pub installed: Option<bool>,
    pub logged_in: Option<bool>,
    /// Why it is signed out, when known: `pm_types::CLI_SIGN_IN_AGAIN` or `CLI_NOT_ELIGIBLE`.
    pub problem: Option<&'static str>,
    /// When `problem` was learned (unix ms).
    pub problem_at: i64,
}

impl CliReadiness {
    /// Known to be unable to answer: not installed (or cannot start), or signed out.
    pub fn known_not_ready(&self) -> bool {
        self.installed == Some(false) || self.logged_in == Some(false)
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub builtin: Vec<ProviderConfig>,
    pub custom: Vec<ProviderConfig>,
    pub enabled: HashMap<String, bool>,
    pub keys: HashMap<String, Vec<KeyInfo>>,
    /// Cached model lists per provider.
    pub models: HashMap<String, Vec<ModelInfo>>,
    pub health: HashMap<String, (ProviderHealth, Option<String>)>,
    pub local_running: HashSet<String>,
    /// Provider-level cooldown (keyless providers: local / CLI).
    pub provider_cooldown: HashMap<String, i64>,
    /// Cooldown per `provider/model` for keyless providers that rate limit per model (OVH anonymous).
    pub model_cooldown: HashMap<String, i64>,
    /// provider -> (day number, requests, tokens)
    pub usage_today: HashMap<String, (i64, u64, u64)>,
    /// `provider/model` -> until: the model answered 404 / 410 (retired or unknown). Never tried before that time.
    pub model_gone: HashMap<String, i64>,
    /// Sign-in CLIs: installed / signed in, as last checked.
    pub cli_ready: HashMap<String, CliReadiness>,
    /// Catalog providers marked `"mediaOnly": true` (fal, Replicate, Runway, ElevenLabs): listed so their keys can be
    /// added on the Accounts page, but they have no chat models and are never probed or routed to.
    pub media_only: HashSet<String>,
    /// Catalog fields that are not part of `ProviderConfig` (allowance, experimental, verified dates), per builtin id.
    pub extras: BTreeMap<String, CatalogExtras>,
    /// `provider/model` -> when a live listing stopped showing it (it was listed before, or is a catalog default).
    pub delisted: HashMap<String, i64>,
}

pub(crate) fn day_number(ms: i64) -> i64 {
    ms.div_euclid(86_400_000)
}

pub(crate) fn env_key(cfg: &ProviderConfig) -> Option<String> {
    let name = cfg.api_key_env.as_deref()?;
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => Some(v.trim().to_string()),
        _ => None,
    }
}

/// Set by the demo server, which runs no host program (`ui_dev --demo`).
const DEMO_NO_SPAWN_ENV: &str = "PM_UI_DEMO_NO_SPAWN";

pub(crate) fn cli_installed(cfg: &ProviderConfig) -> bool {
    cli_installed_in(cfg, std::env::var_os(DEMO_NO_SPAWN_ENV).is_some_and(|v| v == "1"))
}

/// In the demo no CLI counts as installed: the CLI page says "not installed" there, and routing, the model list and
/// the aliases must agree with it (the usual install folders would still find the host's own CLIs).
fn cli_installed_in(cfg: &ProviderConfig, demo: bool) -> bool {
    if demo {
        return false;
    }
    match cfg.cli_command.as_deref() {
        Some(c) => which::which_in(c, Some(cli_search_path()), std::env::current_dir().unwrap_or_default()).is_ok(),
        None => false,
    }
}

/// The inherited PATH plus the usual CLI install folders that exist. A Finder-launched app gets only
/// `/usr/bin:/bin:/usr/sbin:/sbin`, so without this a Homebrew or npm CLI reads "not installed" (S1-25).
/// Same folders as `pm_providers::cli_path`, which runs the CLI: keep the two lists equal.
pub(crate) fn cli_search_path() -> std::ffi::OsString {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).filter(|h| !h.is_empty()).map(std::path::PathBuf::from);
    augment_cli_path(std::env::var_os("PATH").as_deref(), home.as_deref())
}

pub(crate) fn augment_cli_path(base: Option<&std::ffi::OsStr>, home: Option<&std::path::Path>) -> std::ffi::OsString {
    use std::path::PathBuf;
    let mut dirs: Vec<PathBuf> = base.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    let mut extra: Vec<PathBuf> = Vec::new();
    if cfg!(not(windows)) {
        extra.extend(["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin", "/usr/bin", "/bin"].iter().map(PathBuf::from));
    }
    if let Some(h) = home {
        let home_dirs = [".local/bin", ".cargo/bin", ".bun/bin", ".deno/bin", ".volta/bin", "go/bin", ".npm-global/bin", ".claude/local", "Library/pnpm", ".local/share/pnpm"];
        extra.extend(home_dirs.iter().map(|d| h.join(d)));
        if cfg!(windows) {
            extra.extend(["AppData/Roaming/npm", "AppData/Local/pnpm"].iter().map(|d| h.join(d)));
        }
    }
    for d in extra {
        if d.is_dir() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| base.map(std::ffi::OsStr::to_os_string).unwrap_or_default())
}

/// How a stored key is shown: a long key as its first and last four characters, a shorter one (under 24 characters)
/// as its last three only, a very short one (under 8) not at all (S2-148: a short key must not be half shown).
pub(crate) fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() < 8 {
        return "••••".to_string();
    }
    if chars.len() < 24 {
        let tail: String = chars[chars.len() - 3..].iter().collect();
        return format!("••••{tail}");
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

impl State {
    pub fn config(&self, id: &str) -> Option<ProviderConfig> {
        self.custom
            .iter()
            .find(|c| c.id == id)
            .or_else(|| self.builtin.iter().find(|c| c.id == id))
            .cloned()
    }

    /// Builtins (minus ones overridden by a custom config with the same id) then customs.
    pub fn all_configs(&self) -> Vec<ProviderConfig> {
        let mut out: Vec<ProviderConfig> = self
            .builtin
            .iter()
            .filter(|b| !self.custom.iter().any(|c| c.id == b.id))
            .cloned()
            .collect();
        out.extend(self.custom.iter().cloned());
        out
    }

    pub fn has_key(&self, cfg: &ProviderConfig) -> bool {
        match self.keys.get(&cfg.id) {
            Some(k) if !k.is_empty() => k.iter().any(|k| k.enabled),
            _ => env_key(cfg).is_some(),
        }
    }

    pub fn default_enabled(&self, cfg: &ProviderConfig) -> bool {
        match cfg.auth {
            AuthMethod::ApiKey => self.has_key(cfg),
            AuthMethod::None => {
                if cfg.tier == ProviderTier::Local {
                    self.local_running.contains(&cfg.id)
                } else {
                    // keyless hosted providers (Pollinations) work out of the box
                    true
                }
            }
            AuthMethod::CliLogin => cli_installed(cfg),
        }
    }

    /// A built-in media key holder (no chat models). A custom provider with the same id is a real chat provider.
    pub fn is_media_only(&self, cfg: &ProviderConfig) -> bool {
        cfg.builtin && self.media_only.contains(&cfg.id)
    }

    pub fn is_enabled(&self, cfg: &ProviderConfig) -> bool {
        self.enabled.get(&cfg.id).copied().unwrap_or_else(|| self.default_enabled(cfg))
    }

    /// Enabled and able to serve a request right now (credentials / runtime present).
    pub fn is_usable(&self, cfg: &ProviderConfig, now: i64) -> bool {
        if !self.is_enabled(cfg) || self.is_media_only(cfg) {
            return false;
        }
        if self.provider_cooldown.get(&cfg.id).is_some_and(|&t| t > now) {
            return false;
        }
        match cfg.auth {
            AuthMethod::ApiKey => self.has_key(cfg),
            AuthMethod::None => cfg.tier != ProviderTier::Local || self.local_running.contains(&cfg.id),
            AuthMethod::CliLogin => self.cli_ready_now(cfg),
        }
    }

    /// A sign-in CLI is on PATH and not known to be broken or signed out.
    pub fn cli_ready_now(&self, cfg: &ProviderConfig) -> bool {
        cli_installed(cfg) && !self.cli_ready.get(&cfg.id).is_some_and(|r| r.known_not_ready())
    }

    /// The model answered 404 / 410 recently: it is not offered and not tried.
    pub fn is_gone(&self, mref: &str, now: i64) -> bool {
        self.model_gone.get(mref).is_some_and(|&t| t > now)
    }

    /// Models of one provider: cache, else the catalog defaults. Labelled (see `label_model`).
    pub fn provider_models(&self, cfg: &ProviderConfig) -> Vec<ModelInfo> {
        let cached: Vec<ModelInfo> = self.models.get(&cfg.id).map(|m| m.iter().filter(|m| is_chat_model(m)).cloned().collect()).unwrap_or_default();
        let list = if !cached.is_empty() {
            cached
        } else {
            cfg.default_models
                .iter()
                .cloned()
                .map(|mut m| {
                    m.provider = cfg.id.clone();
                    m
                })
                .collect()
        };
        list.into_iter().map(|m| self.label_model(cfg, m)).collect()
    }

    /// Catalog extras of a builtin provider (a custom provider with the same id has none).
    pub fn extras_of(&self, cfg: &ProviderConfig) -> Option<&CatalogExtras> {
        if cfg.builtin {
            self.extras.get(&cfg.id)
        } else {
            None
        }
    }

    /// The provider's allowance: what the catalog states, else what its tier implies.
    pub fn allowance(&self, cfg: &ProviderConfig) -> Allowance {
        self.extras_of(cfg).and_then(|x| x.allowance).unwrap_or_else(|| Allowance::of_tier(cfg.tier))
    }

    /// Used without a key right now: a keyless hosted provider the user added no key for.
    pub fn is_anonymous(&self, cfg: &ProviderConfig) -> bool {
        is_keyless_hosted(cfg) && !self.has_key(cfg)
    }

    /// An experimental CLI bridge (catalog `"experimental": true`): labelled, never used by Auto.
    pub fn is_experimental(&self, cfg: &ProviderConfig) -> bool {
        self.extras_of(cfg).is_some_and(|x| x.experimental)
    }

    /// Adds the picker labels (`pm_types::model_label`) and applies the allowance: a trial model is never `free`.
    pub fn label_model(&self, cfg: &ProviderConfig, mut m: ModelInfo) -> ModelInfo {
        let mut add = |t: String| {
            if !m.tags.contains(&t) {
                m.tags.push(t);
            }
        };
        if cfg.tier == ProviderTier::Subscription {
            add(model_label::SUBSCRIPTION.into());
        }
        if self.is_experimental(cfg) {
            add(model_label::EXPERIMENTAL.into());
        }
        if self.is_anonymous(cfg) {
            add(model_label::BEST_EFFORT.into());
        }
        if self.allowance(cfg) == Allowance::Trial {
            add(model_label::TRIAL.into());
            m.free = false;
            if m.pricing == Pricing::Free {
                m.pricing = Pricing::Unknown;
            }
        }
        if m.free && cfg.tier != ProviderTier::Local {
            match self.extras_of(cfg).and_then(|x| x.verified.get(&m.id)) {
                Some(date) => add(format!("{}{date}", model_label::VERIFIED_PREFIX)),
                None => add(model_label::UNVERIFIED.into()),
            }
        }
        m
    }

    /// Models of all enabled providers.
    pub fn enabled_models(&self) -> Vec<ModelInfo> {
        self.all_configs()
            .iter()
            .filter(|c| self.is_enabled(c))
            .flat_map(|c| self.provider_models(c))
            .collect()
    }

    pub fn find_model(&self, m: &ModelRef) -> Option<ModelInfo> {
        let cfg = self.config(&m.provider)?;
        self.provider_models(&cfg).into_iter().find(|x| x.id == m.model)
    }

    pub fn bump_usage(&mut self, provider: &str, tokens: u64, now: i64) {
        let day = day_number(now);
        let e = self.usage_today.entry(provider.to_string()).or_insert((day, 0, 0));
        if e.0 != day {
            *e = (day, 0, 0);
        }
        e.1 += 1;
        e.2 += tokens;
    }

    pub fn usage_for(&self, provider: &str, now: i64) -> (u64, u64) {
        match self.usage_today.get(provider) {
            Some((d, r, t)) if *d == day_number(now) => (*r, *t),
            _ => (0, 0),
        }
    }
}

/// A hosted provider that works without a key (Pollinations, LLM7, OVH, Kilo): best effort, ranked last by Auto.
pub(crate) fn is_keyless_hosted(cfg: &ProviderConfig) -> bool {
    cfg.auth == AuthMethod::None && cfg.tier != ProviderTier::Local
}

/// Fill in catalog knowledge (tags, caps, free flag) on a model coming from a live listing.
pub(crate) fn enrich_model(cfg: &ProviderConfig, mut mi: ModelInfo) -> ModelInfo {
    mi.provider = cfg.id.clone();
    let default = cfg.default_models.iter().find(|d| d.id == mi.id);
    if let Some(d) = default {
        if mi.tags.is_empty() {
            mi.tags = d.tags.clone();
        }
        if mi.context_window.is_none() {
            mi.context_window = d.context_window;
        }
        let c = &mi.capabilities;
        if !c.tools && !c.vision && !c.reasoning {
            mi.capabilities = d.capabilities.clone();
            mi.input_modalities = d.input_modalities.clone();
        }
        if mi.display_name.is_empty() || mi.display_name == mi.id {
            mi.display_name = d.display_name.clone();
        }
    }
    if mi.tags.is_empty() {
        mi.tags = infer_tags(&mi.id);
    }
    match cfg.tier {
        ProviderTier::Local => {
            mi.free = true;
            mi.pricing = Pricing::Local;
        }
        ProviderTier::Subscription => {
            // Runs on the user's own subscription: it needs a paid plan, so it is never labelled or routed as free.
            mi.free = false;
            mi.pricing = Pricing::Subscription;
        }
        ProviderTier::Free => {
            let free = match default {
                Some(d) => d.free,
                None => live_model_is_free(cfg, &mi),
            };
            mi.free = free;
            if free {
                mi.pricing = Pricing::Free;
            }
        }
        ProviderTier::Paid => {
            let free = mi.pricing == Pricing::Free || named_free(&mi.id) || default.is_some_and(|d| d.free);
            mi.free = free;
            if free {
                mi.pricing = Pricing::Free;
            }
        }
    }
    mi
}

/// Providers whose free tier covers every chat model they list, so a listed model without a price is free.
/// Gateways that resell other vendors' models (OpenRouter, Kilo, OpenCode, Together...) are NOT here: there an
/// unknown price means "not known to be free", and only a `:free` / `-free` variant or a real zero price counts.
const WHOLE_LIST_FREE: &[&str] = &["groq", "nvidia", "cerebras", "cloudflare", "cohere", "gemini", "pollinations", "llm7", "ovh"];

/// The model id itself says it is the free variant (`deepseek-r1:free`, `mimo-flash-free`, `kilo-auto/free`).
fn named_free(id: &str) -> bool {
    let l = id.to_ascii_lowercase();
    l.ends_with(":free") || l.ends_with("-free") || l.ends_with("/free") || l.ends_with("_free")
}

/// Is a live-listed model of a free-tier provider (one the catalog does not describe) usable at no cost?
fn live_model_is_free(cfg: &ProviderConfig, mi: &ModelInfo) -> bool {
    if mi.pricing == Pricing::Free || named_free(&mi.id) {
        return true;
    }
    // a listing that carries a real price (LLM7 "pro" models need a paid token) is not free
    if matches!(mi.pricing, Pricing::PerMillion { .. }) {
        return false;
    }
    match cfg.id.as_str() {
        "together" => mi.id.to_lowercase().contains("free"),
        // Gemini's free tier does not cover its Pro and agent models (they answer 429 "check your plan")
        "gemini" => {
            let l = mi.id.to_ascii_lowercase();
            !(l.contains("-pro") || l.contains("deep-research") || l.contains("computer-use") || l.contains("ultra"))
        }
        id => WHOLE_LIST_FREE.contains(&id),
    }
}

pub(crate) fn infer_tags(id: &str) -> Vec<String> {
    let l = id.to_lowercase();
    let mut t = Vec::new();
    if l.contains("coder") || l.contains("code") || l.contains("devstral") {
        t.push("coding");
    }
    if l.contains("r1") || l.contains("reason") || l.contains("thinking") || l.contains("qwq") || l.contains("gpt-oss") {
        t.push("reasoning");
    }
    if l.contains("vision") || l.contains("-vl") || l.contains("llava") || l.contains("pixtral") {
        t.push("vision");
    }
    if l.contains("flash") || l.contains("instant") || l.contains("mini") || l.contains("nano") || l.contains("lite") {
        t.push("fast");
    }
    if l.contains("1b") || l.contains("3b") || l.contains("7b") || l.contains("8b") || l.contains("nano") || l.contains("small") {
        t.push("small");
    }
    if t.is_empty() {
        t.push("general");
    }
    t.into_iter().map(String::from).collect()
}

/// Does a model satisfy a tag filter? Pseudo tags: `free`, `local`, `subscription`.
/// `free` means usable at no cost: a subscription (paid plan) is never free, whatever a stale cache says.
pub(crate) fn model_has_tag(m: &ModelInfo, tier: Option<ProviderTier>, tag: &str) -> bool {
    match tag {
        "free" => m.free && tier != Some(ProviderTier::Subscription),
        "local" => tier == Some(ProviderTier::Local) || m.tags.iter().any(|t| t == "local"),
        "subscription" => tier == Some(ProviderTier::Subscription),
        other => m.tags.iter().any(|t| t == other),
    }
}

/// Heuristic: embedding / rerank / moderation / speech / image models are not chat models.
pub(crate) fn is_chat_model(m: &ModelInfo) -> bool {
    if m.output_modalities.contains(&Modality::Embedding) || m.input_modalities.contains(&Modality::Embedding) {
        return false;
    }
    if !m.output_modalities.is_empty() && !m.output_modalities.contains(&Modality::Text) {
        return false;
    }
    // A model whose answer is audio/image/video (music, image or video generators) is not a chat model even if it also
    // accepts text, and gateways such as Kilo often list them without any modality metadata.
    if m.output_modalities.iter().any(|o| matches!(o, Modality::Audio | Modality::Image | Modality::Video)) {
        return false;
    }
    let l = m.id.to_ascii_lowercase();
    !["embed", "bge-", "bge_", "-e5-", "gte-", "rerank", "moderation", "whisper", "tts", "guard", "stable-diffusion", "dall-e", "transcribe", "lyria", "imagen", "veo-", "sora-", "musicgen", "deep-research", "orpheus"]
        .iter()
        .any(|k| l.contains(k))
}

#[cfg(test)]
mod chat_filter_tests {
    use super::*;

    fn model(id: &str, outputs: serde_json::Value) -> ModelInfo {
        serde_json::from_value(serde_json::json!({
            "id": id, "provider": "p", "displayName": id, "outputModalities": outputs, "pricing": {"type": "free"}, "free": true
        }))
        .unwrap()
    }

    #[test]
    fn media_generators_are_not_chat_models() {
        assert!(is_chat_model(&model("llama-3.3-70b", serde_json::json!(["text"]))));
        // gateways often list generators without metadata: the id decides
        assert!(!is_chat_model(&model("google/lyria-4", serde_json::json!(["text"]))));
        assert!(!is_chat_model(&model("google/imagen-4", serde_json::json!(["text"]))));
        // or with metadata that says the answer is audio/image/video
        assert!(!is_chat_model(&model("x/some-model", serde_json::json!(["text", "audio"]))));
        assert!(!is_chat_model(&model("x/other", serde_json::json!(["image"]))));
    }
}

#[cfg(test)]
mod cli_path_tests {
    use super::{augment_cli_path, cli_installed_in};
    use std::path::PathBuf;

    #[cfg(unix)]
    #[test]
    fn a_cli_outside_the_short_launcher_path_counts_as_installed() {
        use std::os::unix::fs::PermissionsExt;
        let home = std::env::temp_dir().join(format!("pm-router-cli-path-{}", std::process::id()));
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let cli = bin.join("pm-fake-agent-cli");
        std::fs::write(&cli, "#!/bin/sh\necho ok\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let short = home.join("empty");
        std::fs::create_dir_all(&short).unwrap();
        let short = short.into_os_string();
        let find = |p: &std::ffi::OsStr| which::which_in("pm-fake-agent-cli", Some(p), &home).ok();
        assert_eq!(find(&short), None);
        let long = augment_cli_path(Some(&short), Some(&home));
        let dirs: Vec<PathBuf> = std::env::split_paths(&long).collect();
        assert_eq!(dirs[0], PathBuf::from(&short), "the inherited PATH stays first");
        assert!(!dirs.contains(&home.join(".cargo/bin")), "missing folders are not added");
        assert_eq!(find(&long), Some(cli));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(unix)]
    #[test]
    fn the_demo_has_no_installed_cli() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pm-router-cli-demo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cli = dir.join("pm-fake-agent-cli");
        std::fs::write(&cli, "#!/bin/sh\necho ok\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cfg: pm_types::ProviderConfig = serde_json::from_value(serde_json::json!({
            "id": "fake-cli", "displayName": "Fake", "kind": "cli_bridge", "tier": "subscription", "auth": "cli_login", "cliCommand": cli.to_string_lossy()
        }))
        .unwrap();
        assert!(cli_installed_in(&cfg, false));
        assert!(!cli_installed_in(&cfg, true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_folder_is_listed_twice() {
        let home = std::env::temp_dir().join(format!("pm-router-cli-dup-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        let base = std::env::join_paths([home.join(".local/bin")]).unwrap();
        let dirs: Vec<PathBuf> = std::env::split_paths(&augment_cli_path(Some(&base), Some(&home))).collect();
        assert_eq!(dirs.iter().filter(|d| **d == home.join(".local/bin")).count(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }
}
