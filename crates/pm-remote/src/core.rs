//! Shared state of the remote link: settings, account, device cache, live sessions, audit writer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

use pm_remote_proto::pairing::b64url_decode_exact;
use pm_remote_proto::{CloseReason, DeviceGrant, Scope};
use pm_store::{RemoteAuditRow, RemoteDeviceRow, SqliteStore};
use pm_types::{now_ms, SecretStore};
use pm_ui_server::{
    codes, AuditRecord, FrameIo, LinkState, Principal, RemoteAccount, RemoteDevice, RemoteError, RemoteEvents, RemoteSettings, RemoteStatus,
};
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::api::{normalize_relay_url, ApiError, RelayApi};
use crate::identity::{self, Identity, LABEL_REFRESH, SECRET_PROVIDER};
use crate::link::OutHandle;
use crate::pairing::PairSlot;

pub const DEFAULT_RELAY_URL: &str = "https://polymind-relay.agotasoft.com";
pub const AUDIT_RETENTION: Duration = Duration::from_secs(90 * 24 * 3600);

/// Starts one phone session on the gateway (`UiServer::serve_session`), type-erased so the link does not own the server.
pub type ServeFn = Arc<dyn Fn(Box<dyn FrameIo>, Principal) -> futures::future::BoxFuture<'static, ()> + Send + Sync>;

/// Timing and limits. Production defaults; tests shorten them.
#[derive(Debug, Clone)]
pub struct LinkOptions {
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// A connection that lived this long resets the backoff.
    pub stable_after: Duration,
    /// No frame from the relay for this long (it pings every 30 s) means the link is dead.
    pub idle_timeout: Duration,
    pub connect_timeout: Duration,
    /// Frames per second a session may send (the relay allows 20 sustained, 100 burst).
    pub send_rate: f64,
    pub send_burst: f64,
    /// Per-session send queue; full closes the session (1013).
    pub send_queue_bytes: usize,
    pub max_sessions: usize,
    /// Keep-alive for a pairing that waits for the desktop user (the relay drops a session silent for 90 s).
    pub pairing_keepalive: Duration,
    pub default_device_name: Option<String>,
    /// Host of the phone web app used in the pairing link; derived from the relay URL when `None`.
    pub app_host: Option<String>,
    pub audit_retention: Duration,
}

impl Default for LinkOptions {
    fn default() -> Self {
        Self {
            backoff_min: pm_remote_proto::constants::RECONNECT_BACKOFF_MIN,
            backoff_max: pm_remote_proto::constants::RECONNECT_BACKOFF_MAX,
            stable_after: Duration::from_secs(10),
            idle_timeout: pm_remote_proto::constants::IDLE_TIMEOUT,
            connect_timeout: Duration::from_secs(15),
            send_rate: 18.0,
            send_burst: 80.0,
            send_queue_bytes: 1024 * 1024,
            max_sessions: pm_remote_proto::constants::MAX_PHONE_SESSIONS_PER_DESKTOP,
            pairing_keepalive: Duration::from_secs(20),
            default_device_name: None,
            app_host: None,
            audit_retention: AUDIT_RETENTION,
        }
    }
}

pub(crate) fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A paired phone, as cached in memory.
#[derive(Debug, Clone)]
pub(crate) struct Dev {
    pub id: String,
    pub name: String,
    pub ed25519_pub: String,
    pub x25519_pub: String,
    pub x_bytes: [u8; 32],
    pub scope: Scope,
    pub approve_dangerous: bool,
    pub created_ms: i64,
    pub last_seen_ms: Option<i64>,
    pub revoked_ms: Option<i64>,
}

impl Dev {
    pub fn grant(&self) -> DeviceGrant {
        DeviceGrant::new(self.scope, self.approve_dangerous)
    }
    pub fn row(&self) -> RemoteDeviceRow {
        RemoteDeviceRow {
            id: self.id.clone(),
            name: self.name.clone(),
            ed25519_pub: self.ed25519_pub.clone(),
            x25519_pub: self.x25519_pub.clone(),
            scope: self.scope.as_str().to_string(),
            approve_dangerous: self.approve_dangerous,
            created_ms: self.created_ms,
            last_seen_ms: self.last_seen_ms,
            revoked_ms: self.revoked_ms,
        }
    }
    pub fn from_row(r: &RemoteDeviceRow) -> Option<Dev> {
        Some(Dev {
            id: r.id.clone(),
            name: r.name.clone(),
            ed25519_pub: r.ed25519_pub.clone(),
            x25519_pub: r.x25519_pub.clone(),
            x_bytes: b64url_decode_exact::<32>(&r.x25519_pub)?,
            scope: r.scope.parse().ok()?,
            approve_dangerous: r.approve_dangerous,
            created_ms: r.created_ms,
            last_seen_ms: r.last_seen_ms,
            revoked_ms: r.revoked_ms,
        })
    }
}

#[derive(Default)]
pub(crate) struct Acct {
    pub signed_in: bool,
    pub account_id: Option<String>,
    pub label: String,
    pub provider: String,
    /// Access token and when it expires. Memory only.
    pub access: Option<(String, Instant)>,
    pub terms_required: bool,
    pub terms_version: Option<String>,
    pub desktop_device_id: Option<String>,
}

pub(crate) struct LinkStatus {
    pub state: LinkState,
    pub error: Option<String>,
    pub last_connected_ms: Option<i64>,
}

pub(crate) struct LinkTask {
    pub cancel: CancellationToken,
    pub join: tokio::task::JoinHandle<()>,
}

/// Control of a live tunnel session: end it from outside with a close reason.
pub(crate) struct LiveCtl {
    pub cancel: CancellationToken,
    pub reason: AtomicU8,
}

impl LiveCtl {
    pub fn new(cancel: CancellationToken) -> Arc<Self> {
        Arc::new(Self { cancel, reason: AtomicU8::new(CloseReason::Normal.as_u8()) })
    }
    /// The first reason wins.
    pub fn end(&self, reason: CloseReason) {
        if !self.cancel.is_cancelled() {
            self.reason.store(reason.as_u8(), Ordering::SeqCst);
        }
        self.cancel.cancel();
    }
    pub fn reason(&self) -> CloseReason {
        CloseReason::from_u8(self.reason.load(Ordering::SeqCst)).unwrap_or(CloseReason::Normal)
    }
}

/// A live tunnel session (for the online flag and for closing it on revoke).
pub(crate) struct Live {
    pub device_id: String,
    pub ctl: Arc<LiveCtl>,
}

pub(crate) enum SignInKind {
    Github,
    Email,
}

pub(crate) struct Inner {
    pub store: Arc<SqliteStore>,
    pub secrets: Arc<dyn SecretStore>,
    pub opts: LinkOptions,
    pub events: RwLock<Option<RemoteEvents>>,
    pub serve: RwLock<Option<ServeFn>>,
    pub settings: Mutex<RemoteSettings>,
    /// Serializes read-modify-write of the settings (two quick toggles must not undo each other).
    pub settings_lock: tokio::sync::Mutex<()>,
    pub settings_tx: watch::Sender<RemoteSettings>,
    pub kv: Mutex<HashMap<String, String>>,
    pub acct: Mutex<Acct>,
    pub link: Mutex<LinkStatus>,
    pub link_task: Mutex<Option<LinkTask>>,
    pub refresh_lock: tokio::sync::Mutex<()>,
    pub identity: tokio::sync::Mutex<Option<Arc<Identity>>>,
    pub devices: RwLock<Vec<Dev>>,
    pub live: Mutex<HashMap<[u8; 16], Live>>,
    pub signins: Mutex<HashMap<String, SignInKind>>,
    pub pairing: Mutex<Option<PairSlot>>,
    /// Writer of the current relay connection (push hints, pairing replies).
    pub conn_out: Mutex<Option<OutHandle>>,
    pub audit_tx: mpsc::UnboundedSender<AuditRecord>,
    pub push_last: Mutex<HashMap<String, Instant>>,
    /// When the phone list was last compared with the relay's (a phone removed on the relay side, for example by
    /// itself, has no live session that could tell this computer).
    pub revoke_sync_at: Mutex<Option<Instant>>,
    pub me: std::sync::Weak<Inner>,
}

pub(crate) const K_ENABLED: &str = "enabled";
pub(crate) const K_DEVICE_NAME: &str = "device_name";
pub(crate) const K_RELAY_URL: &str = "relay_url";
pub(crate) const K_CLOSE_TO_TRAY: &str = "close_to_tray";
pub(crate) const K_KEEP_AWAKE: &str = "keep_awake";
pub(crate) const K_ACCOUNT_ID: &str = "account_id";
pub(crate) const K_ACCOUNT_LABEL: &str = "account_label";
pub(crate) const K_ACCOUNT_PROVIDER: &str = "account_provider";
pub(crate) const K_DESKTOP_ID: &str = "desktop_device_id";
pub(crate) const K_TERMS_VERSION: &str = "terms_version";
pub(crate) const K_PENDING_REVOKES: &str = "pending_revokes";
/// The account the local phones and device keys belong to. Survives sign-out (unlike `K_ACCOUNT_ID`) so that signing in
/// with a different account later can start clean.
pub(crate) const K_LAST_ACCOUNT: &str = "last_account_id";

fn default_device_name() -> String {
    for v in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(n) = std::env::var(v) {
            let n = n.trim();
            if !n.is_empty() {
                return n.chars().take(64).collect();
            }
        }
    }
    if let Ok(o) = std::process::Command::new("hostname").output() {
        let n = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if !n.is_empty() {
            return n.chars().take(64).collect();
        }
    }
    "This computer".to_string()
}

impl Inner {
    pub async fn load(store: Arc<SqliteStore>, secrets: Arc<dyn SecretStore>, opts: LinkOptions, audit_tx: mpsc::UnboundedSender<AuditRecord>) -> Arc<Inner> {
        let kv: HashMap<String, String> = store.remote_settings_all().await.unwrap_or_default().into_iter().collect();
        let flag = |k: &str| kv.get(k).is_some_and(|v| v == "1");
        let relay_url = kv.get(K_RELAY_URL).and_then(|u| normalize_relay_url(u).ok()).unwrap_or_else(|| DEFAULT_RELAY_URL.to_string());
        let settings = RemoteSettings {
            enabled: flag(K_ENABLED),
            // cleaned: the relay refuses a host name (or a name saved by an older version) with invisible characters
            device_name: kv
                .get(K_DEVICE_NAME)
                .cloned()
                .or_else(|| opts.default_device_name.clone())
                .or_else(|| Some(default_device_name()))
                .and_then(|n| pm_remote_proto::names::clean_name(&n, pm_remote_proto::names::DEVICE_NAME_MAX))
                .unwrap_or_else(|| "This computer".to_string()),
            relay_url,
            close_to_tray: flag(K_CLOSE_TO_TRAY),
            keep_awake: flag(K_KEEP_AWAKE),
        };
        let devices: Vec<Dev> = store.remote_devices_list().await.unwrap_or_default().iter().filter_map(Dev::from_row).collect();
        // Signed in = the account is recorded AND its refresh token is in the keychain. A keychain read only happens when an
        // account was recorded, so a fresh install never touches it.
        let mut acct = Acct::default();
        if let Some(id) = kv.get(K_ACCOUNT_ID) {
            if secrets.get(SECRET_PROVIDER, LABEL_REFRESH).await.is_some() {
                acct.signed_in = true;
                acct.account_id = Some(id.clone());
                acct.label = kv.get(K_ACCOUNT_LABEL).cloned().unwrap_or_default();
                acct.provider = kv.get(K_ACCOUNT_PROVIDER).cloned().unwrap_or_else(|| "email".into());
                acct.terms_version = kv.get(K_TERMS_VERSION).cloned();
                acct.desktop_device_id = kv.get(K_DESKTOP_ID).cloned();
            }
        }
        let (settings_tx, _) = watch::channel(settings.clone());
        Arc::new_cyclic(|me| Inner {
            store,
            secrets,
            opts,
            events: RwLock::new(None),
            serve: RwLock::new(None),
            settings: Mutex::new(settings),
            settings_lock: tokio::sync::Mutex::new(()),
            settings_tx,
            kv: Mutex::new(kv),
            acct: Mutex::new(acct),
            link: Mutex::new(LinkStatus { state: LinkState::Off, error: None, last_connected_ms: None }),
            link_task: Mutex::new(None),
            refresh_lock: tokio::sync::Mutex::new(()),
            identity: tokio::sync::Mutex::new(None),
            devices: RwLock::new(devices),
            live: Mutex::new(HashMap::new()),
            signins: Mutex::new(HashMap::new()),
            pairing: Mutex::new(None),
            conn_out: Mutex::new(None),
            audit_tx,
            push_last: Mutex::new(HashMap::new()),
            revoke_sync_at: Mutex::new(None),
            me: me.clone(),
        })
    }

    // ---------------------------------------------------------------- small helpers

    pub fn arc(&self) -> Arc<Inner> {
        self.me.upgrade().expect("Inner is alive while used")
    }

    pub fn emit(&self, what: &str) {
        if let Some(e) = self.events.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
            e.changed(what);
        }
    }

    pub fn emit_with(&self, what: &str, extra: Value) {
        if let Some(e) = self.events.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
            e.changed_with(what, extra);
        }
    }

    pub async fn kv_put(&self, key: &str, value: &str) {
        lk(&self.kv).insert(key.to_string(), value.to_string());
        if let Err(e) = self.store.remote_setting_set(key, value).await {
            tracing::warn!("remote: could not save setting {key}: {e}");
        }
    }

    pub async fn kv_del(&self, key: &str) {
        lk(&self.kv).remove(key);
        let _ = self.store.remote_setting_delete(key).await;
    }

    pub fn kv_get(&self, key: &str) -> Option<String> {
        lk(&self.kv).get(key).cloned()
    }

    pub fn settings(&self) -> RemoteSettings {
        lk(&self.settings).clone()
    }

    pub fn relay_url(&self) -> String {
        lk(&self.settings).relay_url.clone()
    }

    pub fn api(&self) -> RelayApi {
        RelayApi::new(&self.relay_url())
    }

    pub async fn save_settings(&self, s: &RemoteSettings) {
        let b = |v: bool| if v { "1" } else { "0" };
        self.kv_put(K_ENABLED, b(s.enabled)).await;
        self.kv_put(K_DEVICE_NAME, &s.device_name).await;
        self.kv_put(K_RELAY_URL, &s.relay_url).await;
        self.kv_put(K_CLOSE_TO_TRAY, b(s.close_to_tray)).await;
        self.kv_put(K_KEEP_AWAKE, b(s.keep_awake)).await;
        *lk(&self.settings) = s.clone();
        self.settings_tx.send_replace(s.clone());
    }

    pub async fn identity(&self) -> Result<Arc<Identity>, RemoteError> {
        let mut g = self.identity.lock().await;
        if let Some(i) = g.as_ref() {
            return Ok(i.clone());
        }
        let id = identity::load_or_create(self.secrets.as_ref()).await.map_err(|e| RemoteError::new(codes::UNAVAILABLE, format!("device key: {e}")))?;
        *g = Some(id.clone());
        Ok(id)
    }

    // ---------------------------------------------------------------- status

    pub fn set_link(&self, state: LinkState, error: Option<String>) {
        let changed = {
            let mut l = lk(&self.link);
            let changed = l.state != state || l.error != error;
            // `last_connected_ms`: while connected, when the link came up; otherwise, when it was last up.
            if (state == LinkState::Connected) != (l.state == LinkState::Connected) {
                l.last_connected_ms = Some(now_ms());
            }
            l.state = state;
            l.error = error;
            changed
        };
        if changed {
            self.emit("status");
        }
    }

    pub fn online_device_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = lk(&self.live).values().map(|l| l.device_id.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn status(&self) -> RemoteStatus {
        let s = self.settings();
        let a = lk(&self.acct);
        let l = lk(&self.link);
        let devices = self.devices.read().unwrap_or_else(|e| e.into_inner());
        let total = devices.iter().filter(|d| d.revoked_ms.is_none()).count() as u32;
        let online = self.online_device_ids().len() as u32;
        let linked = a.signed_in && s.enabled;
        RemoteStatus {
            available: true,
            signed_in: a.signed_in,
            account: a.signed_in.then(|| RemoteAccount { label: a.label.clone(), provider: a.provider.clone() }),
            enabled: s.enabled,
            link: if linked { l.state } else { LinkState::Off },
            link_error: if linked { l.error.clone() } else { None },
            last_connected_ms: l.last_connected_ms,
            relay_url: s.relay_url,
            device_name: s.device_name,
            desktop_device_id: a.desktop_device_id.clone(),
            terms_required: a.signed_in && a.terms_required,
            terms_version: a.terms_version.clone(),
            phones_online: online,
            phones_total: total,
        }
    }

    // ---------------------------------------------------------------- devices

    pub fn dev_to_public(&self, d: &Dev) -> RemoteDevice {
        let online = lk(&self.live).values().any(|l| l.device_id == d.id);
        RemoteDevice { id: d.id.clone(), name: d.name.clone(), scope: d.scope, approve_dangerous: d.approve_dangerous, created_ms: d.created_ms, last_seen_ms: d.last_seen_ms, online }
    }

    pub fn find_device(&self, id: &str) -> Option<Dev> {
        self.devices.read().unwrap_or_else(|e| e.into_inner()).iter().find(|d| d.id == id).cloned()
    }

    pub fn find_device_by_key(&self, x: &[u8; 32]) -> Option<Dev> {
        self.devices.read().unwrap_or_else(|e| e.into_inner()).iter().find(|d| &d.x_bytes == x).cloned()
    }

    /// Changes one cached device and persists it. `None` when the id is unknown.
    pub async fn update_device(&self, id: &str, f: impl FnOnce(&mut Dev)) -> Option<Dev> {
        let updated = {
            let mut g = self.devices.write().unwrap_or_else(|e| e.into_inner());
            let d = g.iter_mut().find(|d| d.id == id)?;
            f(d);
            d.clone()
        };
        if let Err(e) = self.store.remote_device_upsert(&updated.row()).await {
            tracing::warn!("remote: could not save device: {e}");
        }
        Some(updated)
    }

    pub async fn touch_device(&self, id: &str) {
        let now = now_ms();
        self.update_device(id, |d| d.last_seen_ms = Some(now)).await;
    }

    pub fn audit(&self, event: &'static str, dev: Option<(&str, &str)>) {
        let _ = self.audit_tx.send(AuditRecord {
            device_id: dev.map(|d| d.0.to_string()),
            device_name: dev.map(|d| d.1.to_string()),
            event,
            method: None,
            approval_id: None,
        });
    }

    /// Ends every live session of `device_id` (revoked, replaced, ...).
    pub fn end_device_sessions(&self, device_id: &str, reason: CloseReason) {
        for l in lk(&self.live).values().filter(|l| l.device_id == device_id) {
            l.ctl.end(reason);
        }
    }

    // ---------------------------------------------------------------- account

    /// A valid access token, refreshing it when needed. Network only when a refresh is due.
    pub async fn access_token(&self, force: bool) -> Result<String, RemoteError> {
        let _g = self.refresh_lock.lock().await;
        if !force {
            let a = lk(&self.acct);
            if let Some((t, exp)) = &a.access {
                if *exp > Instant::now() + Duration::from_secs(30) {
                    return Ok(t.clone());
                }
            }
            if !a.signed_in {
                return Err(RemoteError::new(codes::NOT_SIGNED_IN, "not signed in"));
            }
        } else if !lk(&self.acct).signed_in {
            return Err(RemoteError::new(codes::NOT_SIGNED_IN, "not signed in"));
        }
        let Some(refresh) = self.secrets.get(SECRET_PROVIDER, LABEL_REFRESH).await else {
            self.local_sign_out().await;
            return Err(RemoteError::new(codes::NOT_SIGNED_IN, "the saved sign-in is gone"));
        };
        let body = serde_json::json!({ "refresh_token": refresh });
        match self.api().post("/v1/auth/refresh", None, &body).await {
            Ok(v) => {
                let s = &v["session"];
                self.adopt_session(s).await?;
                self.acct_access().ok_or_else(|| RemoteError::new(codes::RELAY_ERROR, "no token in the answer"))
            }
            Err(ApiError::Relay { code, .. }) if matches!(code.as_str(), "UNAUTHORIZED" | "SESSION_REVOKED" | "TOKEN_EXPIRED") => {
                self.local_sign_out().await;
                Err(RemoteError::new(codes::NOT_SIGNED_IN, "the sign-in expired; sign in again"))
            }
            Err(e) => Err(map_api_error(&e)),
        }
    }

    fn acct_access(&self) -> Option<String> {
        lk(&self.acct).access.as_ref().map(|a| a.0.clone())
    }

    /// Stores a session object from the relay (sign-in or refresh): rotated refresh token to the keychain first.
    pub async fn adopt_session(&self, s: &Value) -> Result<(), RemoteError> {
        let access = s["access_token"].as_str().ok_or_else(|| RemoteError::new(codes::RELAY_ERROR, "malformed session"))?;
        let refresh = s["refresh_token"].as_str().ok_or_else(|| RemoteError::new(codes::RELAY_ERROR, "malformed session"))?;
        if self.secrets.set(SECRET_PROVIDER, LABEL_REFRESH, refresh).await.is_err() {
            // The old refresh token is consumed: without the keychain the sign-in cannot survive.
            self.local_sign_out().await;
            return Err(RemoteError::new(codes::UNAVAILABLE, "could not save the sign-in in the keychain"));
        }
        let secs = s["access_expires_in"].as_u64().unwrap_or(900);
        let terms_required = s["terms_required"].as_bool().unwrap_or(false);
        let tv = s["terms_version"].as_str().map(|s| s.to_string());
        {
            let mut a = lk(&self.acct);
            a.access = Some((access.to_string(), Instant::now() + Duration::from_secs(secs)));
            a.terms_required = terms_required;
            if tv.is_some() {
                a.terms_version = tv.clone();
            }
        }
        if let Some(tv) = tv {
            self.kv_put(K_TERMS_VERSION, &tv).await;
        }
        Ok(())
    }

    /// Forget the account on this computer: tokens, link, switch. Device keys and paired phones are kept.
    pub async fn local_sign_out(&self) {
        let _ = self.secrets.delete(SECRET_PROVIDER, LABEL_REFRESH).await;
        {
            let mut a = lk(&self.acct);
            *a = Acct::default();
        }
        for k in [K_ACCOUNT_ID, K_ACCOUNT_LABEL, K_ACCOUNT_PROVIDER, K_TERMS_VERSION, K_DESKTOP_ID] {
            self.kv_del(k).await;
        }
        {
            let _g = self.settings_lock.lock().await;
            let mut s = self.settings();
            if s.enabled {
                s.enabled = false;
                self.save_settings(&s).await;
            }
        }
        lk(&self.signins).clear();
        self.stop_link().await;
        self.emit("status");
    }

    /// Starts or stops the link to match "signed in, switched on, terms accepted".
    pub async fn reconcile(&self) {
        let want = {
            let a = lk(&self.acct);
            a.signed_in && !a.terms_required && self.settings().enabled
        };
        // A link task that already ended by itself (terms, sign-out, account gone) does not count as running, so a
        // later "on" starts a fresh one instead of waiting forever on a dead handle.
        let running = {
            let mut t = lk(&self.link_task);
            if t.as_ref().is_some_and(|t| t.join.is_finished()) {
                *t = None;
            }
            t.is_some()
        };
        if want && !running {
            *lk(&self.link_task) = Some(spawn_link(self.arc()));
            self.set_link(LinkState::Connecting, None);
        } else if !want && running {
            self.stop_link().await;
        } else if !want {
            self.set_link(LinkState::Off, None);
        }
    }

    pub async fn stop_link(&self) {
        let t = lk(&self.link_task).take();
        if let Some(t) = t {
            t.cancel.cancel();
            // Called from inside the link task itself (sign-out after a failed refresh): do not wait for ourselves.
            if tokio::task::try_id() != Some(t.join.id()) {
                let _ = tokio::time::timeout(Duration::from_secs(3), t.join).await;
            }
        }
        *lk(&self.conn_out) = None;
        self.set_link(LinkState::Off, None);
        // a pairing in progress cannot survive the link
        crate::pairing::link_lost(self);
    }

    /// An authenticated relay call: refresh when due, retry once after an `UNAUTHORIZED` / `TOKEN_EXPIRED`.
    pub async fn authed(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value, RemoteError> {
        let mut forced = false;
        loop {
            let tok = self.access_token(forced).await?;
            match self.api().request(method.clone(), path, Some(&tok), body.as_ref()).await {
                Ok(v) => return Ok(v),
                Err(ApiError::Relay { code, .. }) if !forced && matches!(code.as_str(), "UNAUTHORIZED" | "TOKEN_EXPIRED") => {
                    forced = true;
                    continue;
                }
                Err(e) => {
                    self.note_api_error(&e).await;
                    return Err(map_api_error(&e));
                }
            }
        }
    }

    /// Side effects of a relay error that mean something for the whole link.
    pub async fn note_api_error(&self, e: &ApiError) {
        if e.code() == "TERMS_REQUIRED" {
            self.mark_terms_required().await;
        }
    }

    /// The relay wants the (new) terms accepted: stop the link, show "review and accept".
    pub async fn mark_terms_required(&self) {
        let changed = {
            let mut a = lk(&self.acct);
            let c = a.signed_in && !a.terms_required;
            if c {
                a.terms_required = true;
            }
            c
        };
        if changed {
            self.reconcile().await;
            self.emit("status");
        }
    }

    // ---------------------------------------------------------------- audit

    pub async fn audit_write(&self, rec: AuditRecord) {
        let row = RemoteAuditRow { id: 0, ts_ms: now_ms(), device_id: rec.device_id, device_name: rec.device_name, event: rec.event.to_string(), method: rec.method, approval_id: rec.approval_id };
        if let Err(e) = self.store.remote_audit_insert(&row).await {
            tracing::warn!("remote: could not write the audit log: {e}");
        }
        self.emit("audit");
    }

    pub async fn audit_prune(&self) {
        let cutoff = now_ms() - self.opts.audit_retention.as_millis() as i64;
        let _ = self.store.remote_audit_prune(cutoff).await;
    }

    /// Wipes everything local that belongs to the account and the devices (account deleted).
    pub async fn wipe_all(&self) {
        self.local_sign_out().await;
        *self.devices.write().unwrap_or_else(|e| e.into_inner()) = Vec::new();
        let _ = self.store.remote_devices_clear().await;
        let _ = self.store.remote_audit_clear().await;
        self.kv_del(K_PENDING_REVOKES).await;
        self.kv_del(K_LAST_ACCOUNT).await;
        lk(&self.push_last).clear();
        identity::wipe(self.secrets.as_ref()).await;
        *self.identity.lock().await = None;
        self.emit("devices");
        self.emit("audit");
    }
}

/// Spawns the link task. A plain function (not `async`) so that `reconcile` -> `run` -> `reconcile` does not make the
/// compiler evaluate the auto traits of a cyclic opaque type.
fn spawn_link(inner: Arc<Inner>) -> LinkTask {
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    let join = tokio::spawn(async move { crate::link::run(inner, c2).await });
    LinkTask { cancel, join }
}

/// Relay error to the contract's `RemoteError`.
pub(crate) fn map_api_error(e: &ApiError) -> RemoteError {
    match e {
        ApiError::Net(m) => RemoteError::new(codes::UNAVAILABLE, format!("relay unreachable: {m}")),
        ApiError::Relay { code, message, .. } => match code.as_str() {
            "TERMS_REQUIRED" => RemoteError::new(codes::TERMS_REQUIRED, "the terms must be accepted"),
            "LIMIT_REACHED" => RemoteError::new(codes::LIMIT_REACHED, format!("{code}: {message}")),
            "UNAUTHORIZED" | "TOKEN_EXPIRED" | "SESSION_REVOKED" => RemoteError::new(codes::NOT_SIGNED_IN, format!("{code}: {message}")),
            "DEVICE_NOT_FOUND" => RemoteError::new(codes::DEVICE_NOT_FOUND, format!("{code}: {message}")),
            "OFFER_INVALID" => RemoteError::new(codes::PAIRING_NOT_FOUND, format!("{code}: {message}")),
            "BAD_REQUEST" | "CODE_INVALID" | "TERMS_VERSION_MISMATCH" => RemoteError::new(codes::BAD_REQUEST, format!("{code}: {message}")),
            _ => RemoteError::new(codes::RELAY_ERROR, format!("{code}: {message}")),
        },
    }
}

pub(crate) fn hex_to_16(s: &str) -> Option<[u8; 16]> {
    hex::decode(s).ok()?.try_into().ok()
}
