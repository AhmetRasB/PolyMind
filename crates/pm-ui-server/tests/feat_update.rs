//! `polymind.update.*` over the real WebSocket protocol with a scripted updater: check, skip, snooze, progress events,
//! install, restart and the "Updated to" notice.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

struct FakeProvider {
    cfg: ProviderConfig,
    key: Option<String>,
}

#[async_trait::async_trait]
impl Provider for FakeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        if self.key.as_deref().is_some_and(|k| k.starts_with("bad")) {
            return Err(ProviderError::Auth { message: "invalid api key".into() });
        }
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, _req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        Ok(Box::pin(futures::stream::iter(vec![Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })])))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone(), key })
    }
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    _store: Arc<SqliteStore>,
}

async fn harness(updater: Arc<dyn pm_ui_server::AppUpdater>) -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let extras = pm_ui_server::UiExtras { updater: Some(updater), ..Default::default() };
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, _store: store }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> (Client, Value) {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        let hello = c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } })).await;
        (c, hello)
    }

    async fn read(&mut self) -> Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(20), self.ws.next()).await.expect("timeout waiting for frame") {
                Some(Ok(WsMsg::Text(t))) => return serde_json::from_str(&t).unwrap(),
                Some(Ok(_)) => continue,
                other => panic!("socket ended: {other:?}"),
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    async fn request_raw(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        loop {
            let f = self.read().await;
            if f["type"] == "res" && f["id"] == id.as_str() {
                return f;
            }
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }
}


struct Scripted {
    restarted: AtomicBool,
    restarts: AtomicUsize,
    fail_install: AtomicBool,
    has_update: AtomicBool,
    installs: AtomicUsize,
}

impl Scripted {
    fn new() -> Arc<Self> {
        Arc::new(Self { restarted: AtomicBool::new(false), restarts: AtomicUsize::new(0), fail_install: AtomicBool::new(false), has_update: AtomicBool::new(true), installs: AtomicUsize::new(0) })
    }
}

#[async_trait::async_trait]
impl pm_ui_server::AppUpdater for Scripted {
    fn current_version(&self) -> String {
        if self.restarted.load(Ordering::SeqCst) { "2.0.0".into() } else { "1.0.0".into() }
    }
    async fn check(&self) -> Result<pm_ui_server::UpdateInfo, String> {
        if !self.has_update.load(Ordering::SeqCst) {
            return Err("error sending request for url (https://example.invalid/latest.json)".into());
        }
        Ok(pm_ui_server::UpdateInfo { current: self.current_version(), available: if self.restarted.load(Ordering::SeqCst) { None } else { Some("2.0.0".into()) }, notes: Some("- faster\n- fixes".into()) })
    }
    async fn install(&self, progress: pm_ui_server::UpdateProgressFn) -> Result<(), String> {
        self.installs.fetch_add(1, Ordering::SeqCst);
        for i in 0..=10u64 {
            progress(i * 100, Some(1000));
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        if self.fail_install.swap(false, Ordering::SeqCst) {
            return Err("the signature could not be verified".into());
        }
        Ok(())
    }
    fn restart(&self) {
        self.restarts.fetch_add(1, Ordering::SeqCst);
        self.restarted.store(true, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn check_snooze_skip_and_auto_toggle() {
    let u = Scripted::new();
    let h = harness(u.clone()).await;
    let (mut c, hello) = Client::open(&h).await;
    let methods = hello["features"]["methods"].as_array().unwrap();
    assert!(methods.iter().any(|m| m == "polymind.update.check") && methods.iter().any(|m| m == "polymind.update.restart"));

    let s = c.request("polymind.update.status", json!({})).await;
    assert_eq!((s["supported"].clone(), s["available"].clone(), s["current"].clone(), s["autoCheck"].clone()), (json!(true), json!(false), json!("1.0.0"), json!(true)));
    assert!(s["lastChecked"].is_null());

    let s = c.request("polymind.update.check", json!({})).await;
    assert_eq!((s["available"].clone(), s["version"].clone(), s["notify"].clone()), (json!(true), json!("2.0.0"), json!(true)));
    assert!(s["lastChecked"].as_i64().unwrap() > 0);
    assert_eq!(s["notes"], "- faster\n- fixes");

    let s = c.request("polymind.update.snooze", json!({ "version": "2.0.0" })).await;
    assert_eq!((s["available"].clone(), s["notify"].clone()), (json!(true), json!(false)));
    assert!(s["snoozedUntil"].as_i64().unwrap() > pm_types::now_ms() + 23 * 3600 * 1000);

    // the choices survive a fresh status call (they are stored, not held by the page)
    let s = c.request("polymind.update.status", json!({})).await;
    assert_eq!(s["notify"], false);
    // "Later" can be undone: the popup may show again at once (S2-136)
    let s = c.request("polymind.update.snooze", json!({ "version": "2.0.0", "snooze": false })).await;
    assert_eq!(s["notify"], true, "{s}");
    assert!(s["snoozedUntil"].is_null());
    let s = c.request("polymind.update.status", json!({})).await;
    assert_eq!(s["notify"], true);
    c.request("polymind.update.snooze", json!({ "version": "2.0.0" })).await;

    let s = c.request("polymind.update.skip", json!({ "version": "2.0.0" })).await;
    assert_eq!((s["skippedVersion"].clone(), s["notify"].clone()), (json!("2.0.0"), json!(false)));
    let s = c.request("polymind.update.skip", json!({ "version": "2.0.0", "skip": false })).await;
    assert!(s["skippedVersion"].is_null());

    let s = c.request("polymind.update.setAuto", json!({ "enabled": false })).await;
    assert_eq!(s["autoCheck"], false);
    let s = c.request("polymind.update.setAuto", json!({ "enabled": true })).await;
    assert_eq!(s["autoCheck"], true);

    // an unreachable update server is a quiet `checkError`, never an RPC failure; the last good answer stays
    u.has_update.store(false, Ordering::SeqCst);
    let s = c.request("polymind.update.check", json!({})).await;
    assert_eq!(s["checkError"]["code"], "network");
    assert_eq!(s["version"], "2.0.0");
}

#[tokio::test]
async fn install_streams_progress_then_restart_shows_the_notice() {
    let u = Scripted::new();
    let h = harness(u.clone()).await;
    let (mut c, _) = Client::open(&h).await;

    let nope = c.request_raw("polymind.update.install", json!({})).await;
    assert_eq!(nope["ok"], false, "nothing to install before a check found a release");
    let nope = c.request_raw("polymind.update.restart", json!({})).await;
    assert_eq!(nope["ok"], false, "nothing to restart into yet");

    c.request("polymind.update.check", json!({})).await;
    let s = c.request("polymind.update.install", json!({})).await;
    assert_eq!(s["phase"], "ready");
    assert_eq!(s["installVersion"], "2.0.0");

    let mut percents = vec![];
    let mut phases = vec![];
    while let Some(pos) = c.events.iter().position(|e| e["event"] == "polymind.update.progress") {
        let e = c.events.remove(pos).unwrap();
        // no phase: "read the state again" after the check above
        let Some(phase) = e["payload"]["phase"].as_str() else { continue };
        phases.push(phase.to_string());
        if e["payload"]["phase"] == "downloading" {
            if let Some(p) = e["payload"]["percent"].as_u64() {
                percents.push(p);
            }
        }
    }
    assert_eq!(phases.first().map(String::as_str), Some("downloading"));
    assert_eq!(phases.last().map(String::as_str), Some("ready"));
    assert!(percents.windows(2).all(|w| w[0] <= w[1]), "progress never goes backwards: {percents:?}");
    assert!(percents.len() >= 3 && *percents.last().unwrap() == 100, "{percents:?}");

    // waiting for a restart: still shown as ready after the page asks again
    let s = c.request("polymind.update.status", json!({})).await;
    assert_eq!(s["phase"], "ready");
    assert!(s["updated"].is_null());

    let s = c.request("polymind.update.restart", json!({})).await;
    assert_eq!(s["phase"], "restarting");
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert_eq!(u.restarts.load(Ordering::SeqCst), 1);

    // "after the relaunch": the running version is the installed one -> the notice, once
    let s = c.request("polymind.update.status", json!({})).await;
    assert_eq!(s["updated"]["version"], "2.0.0");
    assert_eq!(s["updated"]["notes"], "- faster\n- fixes");
    let s = c.request("polymind.update.ackUpdated", json!({})).await;
    assert!(s["updated"].is_null());
    let s = c.request("polymind.update.status", json!({})).await;
    assert!(s["updated"].is_null(), "shown once");
    assert_eq!(s["phase"], "idle", "an acknowledged restart must not leave a 'restarting' phase behind");
}

#[tokio::test]
async fn a_failed_install_says_why_and_can_be_retried() {
    let u = Scripted::new();
    u.fail_install.store(true, Ordering::SeqCst);
    let h = harness(u.clone()).await;
    let (mut c, _) = Client::open(&h).await;
    c.request("polymind.update.check", json!({})).await;
    let s = c.request("polymind.update.install", json!({})).await;
    assert_eq!(s["phase"], "failed");
    assert_eq!(s["error"]["code"], "signature");
    assert!(s["available"] == true, "the update is still offered");
    let s = c.request("polymind.update.install", json!({})).await;
    assert_eq!(s["phase"], "ready", "second try works");
    assert!(s["error"].is_null());
    assert_eq!(u.restarts.load(Ordering::SeqCst), 0, "installing never restarts by itself");
}

#[tokio::test]
async fn a_second_window_cannot_start_a_second_download_and_choices_made_meanwhile_survive() {
    let u = Scripted::new();
    let h = harness(u.clone()).await;
    let (mut a, _) = Client::open(&h).await;
    let (mut b, _) = Client::open(&h).await;
    a.request("polymind.update.check", json!({})).await;
    let (first, (second, skipped)) = tokio::join!(a.request("polymind.update.install", json!({})), async {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let second = b.request_raw("polymind.update.install", json!({})).await;
        let skipped = b.request("polymind.update.skip", json!({ "version": "2.0.0" })).await;
        (second, skipped)
    });
    assert_eq!(second["ok"], false, "the download is already running: {second}");
    assert_eq!(skipped["phase"], "downloading");
    assert_eq!(first["phase"], "ready");
    assert_eq!(first["skippedVersion"], "2.0.0", "a skip made during the download is kept");
    assert_eq!(u.installs.load(Ordering::SeqCst), 1);

    // installing again while the same version waits for a restart downloads nothing
    let again = b.request("polymind.update.install", json!({})).await;
    assert_eq!(again["phase"], "ready");
    assert_eq!(u.installs.load(Ordering::SeqCst), 1);

    for bad in [json!({}), json!({ "version": "  " }), json!({ "version": "9".repeat(65) }), json!({ "version": "1.0\n" })] {
        assert_eq!(b.request_raw("polymind.update.snooze", bad.clone()).await["ok"], false, "{bad}");
    }
}

#[tokio::test]
async fn choices_made_in_one_window_tell_the_other_to_read_the_state_again() {
    let u = Scripted::new();
    let h = harness(u.clone()).await;
    let (mut a, _) = Client::open(&h).await;
    let (mut b, _) = Client::open(&h).await;
    for (method, params, reason) in [
        ("polymind.update.check", json!({}), "check"),
        ("polymind.update.skip", json!({ "version": "2.0.0" }), "skip"),
        ("polymind.update.snooze", json!({ "version": "2.0.0" }), "snooze"),
        ("polymind.update.setAuto", json!({ "enabled": false }), "auto"),
    ] {
        a.request(method, params).await;
        let e = loop {
            if let Some(e) = b.events.pop_front() {
                if e["event"] == "polymind.update.progress" {
                    break e;
                }
                continue;
            }
            let f = b.read().await;
            b.events.push_back(f);
        };
        assert_eq!(e["payload"]["reason"], reason);
        // without a phase the page asks for the state instead of overwriting its own
        assert!(e["payload"].get("phase").is_none(), "{e}");
    }
    let s = b.request("polymind.update.status", json!({})).await;
    assert_eq!((s["autoCheck"].clone(), s["skippedVersion"].clone()), (json!(false), json!("2.0.0")));
}
