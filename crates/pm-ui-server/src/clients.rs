//! The UI clients (browser tabs, the desktop window) connected to one server right now.
//!
//! The connection loop registers each connection after a successful `connect` ([`register`]) and holds the
//! returned [`ClientGuard`] until the socket closes. The Devices page reads [`list`] and can ask a client to leave
//! ([`kick_device`]); the loop then closes that socket.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};
use tokio::sync::Notify;

use crate::ctx::UiCtx;
use crate::hub::OutFrame;

#[derive(Debug, Clone)]
pub struct ClientInfo {
    pub conn_id: String,
    /// Stable id of the browser profile / window (`client.instanceId`), else the connection id.
    pub device_id: String,
    pub client_id: String,
    pub display_name: Option<String>,
    pub label: String,
    pub platform: String,
    pub device_family: Option<String>,
    pub version: String,
    pub mode: String,
    pub user_agent: Option<String>,
    pub locale: Option<String>,
    pub time_zone: Option<String>,
    pub remote_ip: Option<String>,
    pub connected_at: i64,
}

struct Entry {
    info: ClientInfo,
    /// The phone's name, for a phone session (its label is this name with "via relay").
    phone: Option<String>,
    kick: Arc<Notify>,
}

fn registry() -> &'static Mutex<HashMap<String, HashMap<String, Entry>>> {
    static R: OnceLock<Mutex<HashMap<String, HashMap<String, Entry>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with<R>(f: impl FnOnce(&mut HashMap<String, HashMap<String, Entry>>) -> R) -> R {
    f(&mut registry().lock().unwrap_or_else(|e| e.into_inner()))
}

/// Longest text kept of what a client says about itself.
const MAX_TEXT: usize = 200;

/// A text the client sent about itself, as one readable line: it goes to the log and to every other window, so line
/// breaks, escape codes and invisible or direction-changing characters are dropped.
pub(crate) fn clean(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).and_then(|x| pm_remote_proto::names::clean_name(x, MAX_TEXT))
}

fn is_turkish(locale: Option<&str>) -> bool {
    locale.is_some_and(|l| l.to_ascii_lowercase().starts_with("tr"))
}

impl Entry {
    /// The screen's name for a reader in Turkish or English.
    fn label(&self, turkish: bool) -> String {
        match &self.phone {
            Some(name) if turkish => format!("{name} (aktarıcı üzerinden)"),
            Some(name) => format!("{name} (via relay)"),
            None => label_for(self.info.display_name.as_deref(), self.info.user_agent.as_deref(), &self.info.platform, &self.info.mode, Some(if turkish { "tr" } else { "en" })),
        }
    }

    fn relabel(&mut self) {
        self.info.label = self.label(is_turkish(self.info.locale.as_deref()));
    }
}

/// A readable name for a client: "Chrome on macOS", "Polymind desktop", ...
pub fn label_for(display_name: Option<&str>, user_agent: Option<&str>, platform: &str, mode: &str, locale: Option<&str>) -> String {
    if let Some(n) = display_name {
        return n.to_string();
    }
    let ua = user_agent.unwrap_or("");
    let os = if ua.contains("Windows") || platform.eq_ignore_ascii_case("win32") || platform.to_ascii_lowercase().starts_with("win") {
        "Windows"
    } else if ua.contains("iPhone") || ua.contains("iPad") {
        "iOS"
    } else if ua.contains("Android") {
        "Android"
    } else if ua.contains("Mac OS") || platform.to_ascii_lowercase().starts_with("mac") {
        "macOS"
    } else if ua.contains("Linux") || platform.to_ascii_lowercase().starts_with("linux") {
        "Linux"
    } else {
        ""
    };
    let turkish = is_turkish(locale);
    let app = if ua.contains("Tauri") || ua.contains("Polymind") {
        if turkish { "Polymind masaüstü" } else { "Polymind desktop" }
    } else if ua.contains("Edg/") {
        "Edge"
    } else if ua.contains("OPR/") || ua.contains("Opera") {
        "Opera"
    } else if ua.contains("Firefox/") {
        "Firefox"
    } else if ua.contains("Chrome/") || ua.contains("Chromium/") {
        "Chrome"
    } else if ua.contains("Safari/") {
        "Safari"
    } else if mode == "webchat" || mode == "ui" || mode.is_empty() {
        if turkish { "Tarayıcı" } else { "Browser" }
    } else if turkish {
        "İstemci"
    } else {
        "Client"
    };
    if os.is_empty() {
        app.to_string()
    } else if turkish {
        format!("{os} üzerinde {app}")
    } else {
        format!("{app} on {os}")
    }
}

/// Parse the `connect` request params into a [`ClientInfo`].
pub fn info_from_connect(conn_id: &str, params: &Value, remote_ip: Option<String>, now_ms: i64) -> ClientInfo {
    let c = params.get("client").cloned().unwrap_or(Value::Null);
    let platform = clean(&c, "platform").unwrap_or_default();
    let mode = clean(&c, "mode").unwrap_or_default();
    let display_name = clean(&c, "displayName");
    let user_agent = clean(params, "userAgent");
    let device_id = clean(&c, "instanceId").unwrap_or_else(|| conn_id.to_string());
    ClientInfo {
        conn_id: conn_id.to_string(),
        device_id,
        client_id: clean(&c, "id").unwrap_or_else(|| "ui".into()),
        label: label_for(display_name.as_deref(), user_agent.as_deref(), &platform, &mode, clean(params, "locale").as_deref()),
        display_name,
        platform,
        device_family: clean(&c, "deviceFamily"),
        version: clean(&c, "version").unwrap_or_default(),
        mode,
        user_agent,
        locale: clean(params, "locale"),
        time_zone: clean(&c, "timeZone"),
        remote_ip,
        connected_at: now_ms,
    }
}

/// Removes the client from the list when dropped.
pub struct ClientGuard {
    server: String,
    conn_id: String,
    label: String,
    kick: Arc<Notify>,
}

impl ClientGuard {
    /// Completes when the user removed this client on the Devices page. Cancel-safe.
    pub async fn kicked(&self) {
        self.kick.notified().await;
    }

    /// The window shows another language now.
    pub(crate) fn set_locale(&self, locale: &str) {
        with(|r| {
            if let Some(e) = r.get_mut(&self.server).and_then(|m| m.get_mut(&self.conn_id)) {
                e.info.locale = Some(locale.to_string());
                e.relabel();
            }
        });
    }
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        tracing::info!(target: "pm_ui_server::clients", "screen disconnected: {}", self.label);
        with(|r| {
            if let Some(m) = r.get_mut(&self.server) {
                m.remove(&self.conn_id);
                if m.is_empty() {
                    r.remove(&self.server);
                }
            }
        });
    }
}

/// Add a connection to `server`'s list (`server` = `UiCtx::boot_id`).
pub fn register(server: &str, info: ClientInfo) -> ClientGuard {
    register_as(server, info, None)
}

/// [`register`], for a phone session with the phone's name.
pub(crate) fn register_as(server: &str, info: ClientInfo, phone: Option<String>) -> ClientGuard {
    let kick = Arc::new(Notify::new());
    let mut entry = Entry { info, phone, kick: kick.clone() };
    if entry.phone.is_some() {
        entry.relabel();
    }
    let conn_id = entry.info.conn_id.clone();
    let label = entry.info.label.clone();
    tracing::info!(target: "pm_ui_server::clients", "screen connected: {} (version {}, {})", label, entry.info.version, entry.info.platform);
    with(|r| {
        r.entry(server.to_string()).or_default().insert(conn_id.clone(), entry);
    });
    ClientGuard { server: server.to_string(), conn_id, label, kick }
}

/// Connected clients, oldest first.
pub fn list(server: &str) -> Vec<ClientInfo> {
    let mut v: Vec<ClientInfo> = with(|r| r.get(server).map(|m| m.values().map(|e| e.info.clone()).collect()).unwrap_or_default());
    v.sort_by(|a, b| a.connected_at.cmp(&b.connected_at).then_with(|| a.conn_id.cmp(&b.conn_id)));
    v
}

/// A phone was renamed: its live sessions carry the new name from now on.
pub(crate) fn rename_phone(server: &str, device_id: &str, name: &str) {
    with(|r| {
        for e in r.get_mut(server).into_iter().flat_map(|m| m.values_mut()).filter(|e| e.phone.is_some() && e.info.device_id == device_id) {
            e.phone = Some(name.to_string());
            e.relabel();
        }
    });
}

/// The current name of a connected phone.
pub(crate) fn phone_name(server: &str, device_id: &str) -> Option<String> {
    with(|r| r.get(server)?.values().find(|e| e.info.device_id == device_id).and_then(|e| e.phone.clone()))
}

/// Ask every connection of `device_id` to close. Returns how many were asked.
pub fn kick_device(server: &str, device_id: &str) -> usize {
    with(|r| {
        let Some(m) = r.get(server) else { return 0 };
        let mut n = 0;
        for e in m.values().filter(|e| e.info.device_id == device_id || e.info.conn_id == device_id) {
            e.kick.notify_one();
            n += 1;
        }
        n
    })
}

// ------------------------------------------------------------------------------------------------- presence

/// One `PresenceEntry` per connected screen. This computer is listed by `node.list`, not here.
pub fn presence_entries(server: &str, now_ms: i64) -> Vec<(String, Value)> {
    list(server)
        .into_iter()
        .map(|c| {
            let mut e = json!({
                "connectionId": c.conn_id,
                "host": c.label,
                "clientId": c.client_id,
                "platform": c.platform,
                "version": c.version,
                "mode": if c.mode.is_empty() { "webchat" } else { c.mode.as_str() },
                "roles": ["operator"],
                "text": format!("{} connected", c.label),
                "ts": now_ms,
                "onlineSince": c.connected_at,
                "deviceId": c.device_id,
                "instanceId": c.device_id,
            });
            if let Some(f) = &c.device_family {
                e["deviceFamily"] = json!(f);
            }
            if let Some(ip) = &c.remote_ip {
                e["ip"] = json!(ip);
            }
            (c.conn_id, e)
        })
        .collect()
}

static PRESENCE_VERSION: AtomicU64 = AtomicU64::new(1);

/// The full-list form (`reset`) the UI's presence observer accepts, as a `system-presence` snapshot answer and as the
/// `presence` event payload.
pub fn presence_reset(server: &str, now_ms: i64, bump: bool) -> Value {
    let version = if bump { PRESENCE_VERSION.fetch_add(1, Ordering::SeqCst) + 1 } else { PRESENCE_VERSION.load(Ordering::SeqCst) };
    let (keys, presence): (Vec<String>, Vec<Value>) = presence_entries(server, now_ms).into_iter().unzip();
    json!({ "reset": true, "version": version, "keys": keys, "presence": presence })
}

/// `presence` with the screen names in one language.
fn named(server: &str, mut presence: Value, turkish: bool) -> Value {
    for e in presence["presence"].as_array_mut().into_iter().flatten() {
        let id = e["connectionId"].as_str().unwrap_or_default().to_string();
        let Some(label) = with(|r| r.get(server)?.get(&id).map(|c| c.label(turkish))) else { continue };
        e["text"] = json!(if turkish { format!("{label} bağlandı") } else { format!("{label} connected") });
        e["host"] = json!(label);
    }
    presence
}

/// Tell every open page, in its own language, that the list of connected screens changed.
pub(crate) fn broadcast_presence(ctx: &UiCtx) {
    let list = presence_reset(&ctx.boot_id, chrono::Utc::now().timestamp_millis(), true);
    let tr = named(&ctx.boot_id, list.clone(), true);
    let en = named(&ctx.boot_id, list, false);
    ctx.deps.hub.broadcast(crate::translate::in_both(OutFrame::new("presence", en), false, |p| *p = tr));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn labels_are_readable() {
        let chrome = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36";
        assert_eq!(label_for(None, Some(chrome), "MacIntel", "webchat", None), "Chrome on macOS");
        let ff = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:130.0) Gecko/20100101 Firefox/130.0";
        assert_eq!(label_for(None, Some(ff), "Win32", "webchat", Some("en-US")), "Firefox on Windows");
        assert_eq!(label_for(Some("Work laptop"), Some(ff), "Win32", "webchat", None), "Work laptop");
        assert_eq!(label_for(None, None, "", "webchat", None), "Browser");
        assert_eq!(label_for(None, Some(chrome), "MacIntel", "webchat", Some("tr-TR")), "macOS üzerinde Chrome");
        assert_eq!(label_for(None, None, "", "webchat", Some("tr")), "Tarayıcı");
        assert_eq!(label_for(None, None, "", "cli", Some("tr-TR")), "İstemci");
        assert_eq!(label_for(None, Some("Polymind/1.0 Tauri"), "MacIntel", "ui", Some("tr-TR")), "macOS üzerinde Polymind masaüstü");
    }

    #[tokio::test]
    async fn register_list_kick_and_drop() {
        let params = json!({ "client": { "id": "ui", "version": "1.2", "platform": "MacIntel", "mode": "webchat", "instanceId": "inst-1" }, "userAgent": "Mozilla/5.0 (Macintosh) Safari/605", "locale": "tr-TR" });
        let a = register("srv-c", info_from_connect("conn-a", &params, Some("127.0.0.1".into()), 100));
        let b = register("srv-c", info_from_connect("conn-b", &json!({ "client": { "id": "ui", "version": "1", "platform": "x", "mode": "webchat" } }), None, 200));
        let _other = register("srv-d", info_from_connect("conn-z", &params, None, 1));
        let l = list("srv-c");
        assert_eq!(l.iter().map(|c| c.conn_id.as_str()).collect::<Vec<_>>(), ["conn-a", "conn-b"]);
        assert_eq!((l[0].device_id.as_str(), l[0].locale.as_deref(), l[0].label.as_str()), ("inst-1", Some("tr-TR"), "macOS üzerinde Safari"));
        assert_eq!(l[1].device_id, "conn-b");
        assert_eq!(kick_device("srv-c", "inst-1"), 1);
        tokio::time::timeout(std::time::Duration::from_secs(1), a.kicked()).await.expect("kick delivered");
        assert!(tokio::time::timeout(std::time::Duration::from_millis(50), b.kicked()).await.is_err());
        assert_eq!(kick_device("srv-c", "nobody"), 0);
        drop(a);
        assert_eq!(list("srv-c").len(), 1);
        drop(b);
        assert!(list("srv-c").is_empty());
        assert_eq!(list("srv-d").len(), 1);
    }

    /// qa7 system 7: what a client says about itself cannot forge a log line or hide characters.
    #[test]
    fn client_texts_are_one_clean_line() {
        let i = info_from_connect("c", &json!({ "client": { "displayName": "Good\n2026 ERROR forged\u{202e} line", "platform": "p\u{1b}[31m", "version": "1\r\n2" }, "locale": "tr\n" }), None, 1);
        for t in [&i.label, i.display_name.as_ref().unwrap(), &i.platform, &i.version, i.locale.as_ref().unwrap()] {
            assert!(!t.chars().any(|c| c.is_control() || c == '\u{202e}'), "{t:?}");
        }
        assert!(i.label.starts_with("Good") && i.label.ends_with("line"), "{}", i.label);
    }

    /// qa7 access 3 and 8: a renamed phone has its new name at once, and each reader gets the list in its language.
    #[test]
    fn a_phone_is_named_by_its_current_name_in_each_language() {
        let mut info = info_from_connect("conn-ph", &json!({ "locale": "tr" }), None, 5);
        info.device_id = "phone-1".into();
        let g = register_as("srv-ph", info, Some("Old".into()));
        assert_eq!(list("srv-ph")[0].label, "Old (aktarıcı üzerinden)");
        rename_phone("srv-ph", "phone-1", "New");
        assert_eq!(phone_name("srv-ph", "phone-1").as_deref(), Some("New"));
        let text = |tr| named("srv-ph", presence_reset("srv-ph", 1, false), tr)["presence"][0]["text"].clone();
        assert_eq!((text(true), text(false)), (json!("New (aktarıcı üzerinden) bağlandı"), json!("New (via relay) connected")));
        g.set_locale("en-US");
        assert_eq!(list("srv-ph")[0].label, "New (via relay)");
    }

    #[test]
    fn presence_reset_matches_what_the_ui_accepts() {
        let _a = register("srv-p", info_from_connect("conn-p1", &json!({ "client": { "id": "ui", "version": "1", "platform": "x", "mode": "webchat", "instanceId": "dev-p1" } }), None, 5));
        let r = presence_reset("srv-p", 100, false);
        assert_eq!(r["reset"], true);
        assert_eq!(r["keys"], json!(["conn-p1"]));
        assert_eq!(r["presence"].as_array().unwrap().len(), 1);
        assert_eq!(r["presence"][0]["deviceId"], "dev-p1");
        let v1 = r["version"].as_u64().unwrap();
        assert!(presence_reset("srv-p", 100, true)["version"].as_u64().unwrap() > v1);
    }
}
