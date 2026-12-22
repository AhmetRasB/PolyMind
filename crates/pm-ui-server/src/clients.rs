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
    kick: Arc<Notify>,
}

fn registry() -> &'static Mutex<HashMap<String, HashMap<String, Entry>>> {
    static R: OnceLock<Mutex<HashMap<String, HashMap<String, Entry>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with<R>(f: impl FnOnce(&mut HashMap<String, HashMap<String, Entry>>) -> R) -> R {
    f(&mut registry().lock().unwrap_or_else(|e| e.into_inner()))
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::trim).filter(|x| !x.is_empty()).map(|x| x.chars().take(200).collect())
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
    let turkish = locale.is_some_and(|l| l.to_ascii_lowercase().starts_with("tr"));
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
    let platform = s(&c, "platform").unwrap_or_default();
    let mode = s(&c, "mode").unwrap_or_default();
    let display_name = s(&c, "displayName");
    let user_agent = s(params, "userAgent");
    let device_id = s(&c, "instanceId").unwrap_or_else(|| conn_id.to_string());
    ClientInfo {
        conn_id: conn_id.to_string(),
        device_id,
        client_id: s(&c, "id").unwrap_or_else(|| "ui".into()),
        label: label_for(display_name.as_deref(), user_agent.as_deref(), &platform, &mode, s(params, "locale").as_deref()),
        display_name,
        platform,
        device_family: s(&c, "deviceFamily"),
        version: s(&c, "version").unwrap_or_default(),
        mode,
        user_agent,
        locale: s(params, "locale"),
        time_zone: s(&c, "timeZone"),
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
    let kick = Arc::new(Notify::new());
    let conn_id = info.conn_id.clone();
    let label = info.label.clone();
    tracing::info!(target: "pm_ui_server::clients", "screen connected: {} (version {}, {})", info.label, info.version, info.platform);
    with(|r| {
        r.entry(server.to_string()).or_default().insert(conn_id.clone(), Entry { info, kick: kick.clone() });
    });
    ClientGuard { server: server.to_string(), conn_id, label, kick }
}

/// Connected clients, oldest first.
pub fn list(server: &str) -> Vec<ClientInfo> {
    let mut v: Vec<ClientInfo> = with(|r| r.get(server).map(|m| m.values().map(|e| e.info.clone()).collect()).unwrap_or_default());
    v.sort_by(|a, b| a.connected_at.cmp(&b.connected_at).then_with(|| a.conn_id.cmp(&b.conn_id)));
    v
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

/// Tell every open page that the list of connected screens changed.
pub(crate) fn broadcast_presence(ctx: &UiCtx) {
    ctx.deps.hub.broadcast(OutFrame::new("presence", presence_reset(&ctx.boot_id, chrono::Utc::now().timestamp_millis(), true)));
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
