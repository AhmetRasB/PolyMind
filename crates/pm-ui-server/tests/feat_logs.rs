//! Logs, Debug and Devices over the real WebSocket protocol: `logs.tail`, `diagnostics.lanes`, `status`, `health`,
//! `last-heartbeat`, `polymind.debug.*`, `node.list`, `device.pair.*`, `system-presence`.

use std::collections::VecDeque;
use std::sync::{Arc, Once};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

struct FakeProvider {
    cfg: ProviderConfig,
}

#[async_trait::async_trait]
impl Provider for FakeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, _req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        Ok(Box::pin(futures::stream::iter(vec![Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })])))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone() })
    }
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    _store: Arc<SqliteStore>,
}

static LOG_INIT: Once = Once::new();

async fn harness() -> Harness {
    LOG_INIT.call_once(|| {
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        let filter = tracing_subscriber::EnvFilter::new("feat_logs_probe=trace,pm_ui_server=info");
        let _ = tracing_subscriber::registry().with(filter).with(pm_ui_server::log_layer()).try_init();
    });
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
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
    async fn open(h: &Harness, instance: &str) -> (Client, Value) {
        Self::open_in(h, instance, "en").await
    }

    async fn open_in(h: &Harness, instance: &str, locale: &str) -> (Client, Value) {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        let hello = c
            .request(
                "connect",
                json!({
                    "minProtocol": 4, "maxProtocol": 4,
                    "client": { "id": "test", "version": "9.9", "platform": "MacIntel", "mode": "webchat", "instanceId": instance },
                    "userAgent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/130.0 Safari/537.36",
                    "role": "operator", "locale": locale, "auth": { "token": h.token },
                }),
            )
            .await;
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

    async fn next_event(&mut self, name: &str) -> Value {
        loop {
            if let Some(i) = self.events.iter().position(|e| e["event"] == name) {
                return self.events.remove(i).unwrap();
            }
            let f = self.read().await;
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }

    /// True once the server closed this socket (after skipping any frames still in flight).
    async fn closed_within(&mut self, secs: u64) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
        loop {
            match tokio::time::timeout_at(deadline, self.ws.next()).await {
                Err(_) => return false,
                Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(WsMsg::Close(_)))) => return true,
                Ok(Some(Ok(_))) => continue,
            }
        }
    }
}

fn lines(v: &Value) -> Vec<Value> {
    v["lines"].as_array().unwrap().iter().map(|l| serde_json::from_str(l.as_str().unwrap()).unwrap()).collect()
}

#[tokio::test]
async fn logs_tail_serves_scrubbed_lines_with_a_cursor_and_filters() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h, "logs-1").await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["logs.tail", "diagnostics.lanes", "node.list", "device.pair.list", "device.pair.remove", "device.pair.rename", "system-presence", "last-heartbeat", "polymind.debug.snapshot", "polymind.debug.call"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }

    tracing::info!(target: "feat_logs_probe", "alpha-7714 Authorization: Bearer abcdefghijklmnop0123 api_key=sk-live-ZZZZZZZZZZZZZZZZ");
    tracing::warn!(target: "feat_logs_probe", "bravo-7714 something odd");
    let first = c.request("logs.tail", json!({ "limit": 500, "maxBytes": 250000 })).await;
    assert!(first["file"].as_str().is_some_and(|f| !f.is_empty()));
    assert!(first["cursor"].as_u64().is_some() && first["size"].as_u64().is_some());
    let parsed = lines(&first);
    let alpha = parsed.iter().find(|l| l["message"].as_str().unwrap().contains("alpha-7714")).expect("info line captured");
    assert_eq!((alpha["level"].as_str(), alpha["subsystem"].as_str()), (Some("info"), Some("feat_logs_probe")));
    let raw = first["lines"].to_string();
    assert!(!raw.contains("abcdefghijklmnop0123") && !raw.contains("sk-live"), "secret leaked: {raw}");
    assert!(alpha["message"].as_str().unwrap().contains("[redacted]"));
    assert!(alpha["time"].as_str().unwrap().ends_with('Z'));

    // Reading on from the cursor returns only what is new.
    let cursor = first["cursor"].as_u64().unwrap();
    let idle = c.request("logs.tail", json!({ "cursor": cursor })).await;
    assert!(!lines(&idle).iter().any(|l| l["message"].as_str().unwrap().contains("alpha-7714")));
    tracing::error!(target: "feat_logs_probe", "charlie-7714 failed");
    let next = c.request("logs.tail", json!({ "cursor": cursor })).await;
    assert!(lines(&next).iter().any(|l| l["message"].as_str().unwrap().contains("charlie-7714")));
    assert!(!lines(&next).iter().any(|l| l["message"].as_str().unwrap().contains("alpha-7714")));
    assert!(next["cursor"].as_u64().unwrap() > cursor);

    // Level and search filters (server side).
    let warn = c.request("logs.tail", json!({ "level": "warn" })).await;
    assert!(lines(&warn).iter().all(|l| matches!(l["level"].as_str(), Some("warn" | "error"))));
    assert!(lines(&warn).iter().any(|l| l["message"].as_str().unwrap().contains("bravo-7714")));
    let found = c.request("logs.tail", json!({ "search": "BRAVO-7714" })).await;
    assert_eq!(lines(&found).len(), 1);
    let bad = c.request_raw("logs.tail", json!({ "level": "loud" })).await;
    assert_eq!(bad["ok"], false);

    // A cursor from another run is answered with a reset, not an error.
    let foreign = c.request("logs.tail", json!({ "cursor": 4_000_000_000u64, "limit": 5 })).await;
    assert_eq!(foreign["reset"], true);
    assert!(foreign["lines"].as_array().unwrap().len() <= 5);
}

#[tokio::test]
async fn lanes_status_health_and_heartbeat_are_real() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h, "dbg-1").await;
    let lanes = c.request("diagnostics.lanes", json!({})).await;
    let rows = lanes["lanes"].as_array().unwrap();
    assert!(rows.iter().any(|l| l["lane"] == "chat") && rows.iter().any(|l| l["lane"] == "sub-agent"));
    for l in rows {
        assert_eq!((l["activeCount"].as_u64(), l["queuedCount"].as_u64(), l["maxConcurrent"].as_u64()), (Some(0), Some(0), Some(1)));
    }
    assert!(lanes["dynamic"].is_null());

    let status = c.request("status", json!({})).await;
    assert_eq!(status["ok"], true);
    assert_eq!(status["bootId"], hello["server"]["buildId"]);
    assert!(status["connections"].as_u64().unwrap() >= 1);
    assert_eq!(status["activeRuns"], 0);
    assert!(status["runs"].as_array().unwrap().is_empty());
    assert!(status["os"].as_str().is_some() && status["pid"].as_u64().is_some());

    let health = c.request("health", json!({})).await;
    assert_eq!(health["ok"], true);
    assert_eq!(health["components"]["store"]["ok"], true);
    assert!(health.get("channels").is_none(), "health must not look like a complete upstream snapshot");

    let beat = c.request("last-heartbeat", json!({})).await;
    assert_eq!((beat["ok"].clone(), beat["tickIntervalMs"].clone()), (json!(true), json!(60_000)));
}

#[tokio::test]
async fn active_only_session_list_is_empty_when_nothing_runs() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h, "act-1").await;
    let all = c.request("sessions.list", json!({})).await;
    assert!(!all["sessions"].as_array().unwrap().is_empty(), "the main session exists");
    let active = c.request("sessions.list", json!({ "activeOnly": true, "archived": "all", "includeGlobal": true })).await;
    assert!(active["sessions"].as_array().unwrap().is_empty());
    assert_eq!((active["totalCount"].clone(), active["count"].clone(), active["hasMore"].clone()), (json!(0), json!(0), json!(false)));
}

#[tokio::test]
async fn this_computer_is_the_one_node() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h, "node-1").await;
    let nodes = c.request("node.list", json!({})).await;
    let list = nodes["nodes"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    let n = &list[0];
    assert_eq!((n["connected"].clone(), n["paired"].clone()), (json!(true), json!(false)));
    assert!(n["displayName"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(matches!(n["platform"].as_str(), Some("macos" | "windows" | "linux")));
    assert!(n["caps"].as_array().unwrap().iter().any(|c| c == "system"));
    assert!(n["hostStats"]["cpuCount"].as_u64().unwrap() >= 1);
    assert!(n["hostStats"]["memoryTotalBytes"].as_u64().unwrap() > 0);
    assert!(n["version"].as_str().is_some());
}

#[tokio::test]
async fn connected_screens_are_listed_renamed_and_disconnected() {
    let h = harness().await;
    let (mut me, _) = Client::open(&h, "screen-me").await;
    let (mut other, _) = Client::open(&h, "screen-other").await;

    let list = me.request("device.pair.list", json!({})).await;
    assert!(list["pending"].as_array().unwrap().is_empty());
    let paired = list["paired"].as_array().unwrap();
    assert_eq!(paired.len(), 2, "{list}");
    let d = paired.iter().find(|d| d["deviceId"] == "screen-other").unwrap();
    assert_eq!((d["displayName"].as_str(), d["connected"].clone(), d["platform"].as_str()), (Some("Chrome on macOS"), json!(true), Some("MacIntel")));
    assert!(d["approvedAtMs"].as_i64().unwrap() > 0);

    let presence = me.request("system-presence", json!({})).await;
    assert!(presence.as_array().unwrap().iter().any(|e| e["deviceId"] == "screen-other" && e["version"] == "9.9"));
    // the full-list form the UI's presence observer keeps
    let snap = me.request("system-presence", json!({ "snapshot": true })).await;
    assert_eq!(snap["reset"], true);
    assert_eq!(snap["keys"].as_array().unwrap().len(), 2);
    assert_eq!(snap["keys"].as_array().unwrap().len(), snap["presence"].as_array().unwrap().len());
    assert!(snap["version"].as_u64().is_some());
    // connecting a screen told the other pages (a `presence` event with the whole list)
    let ev = loop {
        let e = me.events.pop_front();
        match e {
            Some(e) if e["event"] == "presence" => break e,
            Some(_) => continue,
            None => {
                let f = me.read().await;
                if f["type"] == "event" {
                    me.events.push_back(f);
                }
            }
        }
    };
    assert_eq!(ev["payload"]["reset"], true);

    // rename sticks (and an empty label clears it)
    me.request("device.pair.rename", json!({ "deviceId": "screen-other", "label": "Desk monitor" })).await;
    let again = me.request("device.pair.list", json!({})).await;
    let d = again["paired"].as_array().unwrap().iter().find(|d| d["deviceId"] == "screen-other").unwrap().clone();
    assert_eq!(d["operatorLabel"], "Desk monitor");
    // the other window is told, so its list follows
    let ev = other.next_event("device.pair.changed").await;
    assert_eq!(ev["payload"]["deviceId"], "screen-other");
    // a call without a usable label neither erases nor changes the saved one
    let long = "x".repeat(81);
    for bad in [json!(42), Value::Null, json!("Çalışma\nmasası"), json!("a\u{202E}gnp.exe"), json!("\u{200B}"), json!(long)] {
        let r = me.request_raw("device.pair.rename", json!({ "deviceId": "screen-other", "label": bad })).await;
        assert_eq!(r["error"]["details"]["code"], "DEVICE_LABEL_INVALID", "{bad}: {r}");
    }
    assert_eq!(me.request_raw("device.pair.rename", json!({ "deviceId": "screen-other" })).await["ok"], false);
    let kept = me.request("device.pair.list", json!({})).await;
    assert!(kept["paired"].as_array().unwrap().iter().any(|d| d["operatorLabel"] == "Desk monitor"), "{kept}");
    let r = me.request("device.pair.rename", json!({ "deviceId": "screen-other", "label": " Çalışma masası " })).await;
    assert_eq!(r["label"], "Çalışma masası");
    me.request("device.pair.rename", json!({ "deviceId": "screen-other", "label": "  " })).await;
    let cleared = me.request("device.pair.list", json!({})).await;
    assert!(cleared["paired"].as_array().unwrap().iter().find(|d| d["deviceId"] == "screen-other").unwrap().get("operatorLabel").is_none());

    // unknown ids are refused
    assert_eq!(me.request_raw("device.pair.remove", json!({ "deviceId": "nobody" })).await["ok"], false);
    assert_eq!(me.request_raw("device.pair.rename", json!({ "deviceId": "nobody", "label": "x" })).await["ok"], false);
    assert_eq!(me.request_raw("device.pair.remove", json!({})).await["ok"], false);

    // removing disconnects that screen and only that one
    let removed = me.request("device.pair.remove", json!({ "deviceId": "screen-other" })).await;
    assert_eq!((removed["removed"].clone(), removed["disconnected"].clone()), (json!(true), json!(1)));
    assert!(other.closed_within(5).await, "the removed screen should be disconnected");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let left = me.request("device.pair.list", json!({})).await;
    assert_eq!(left["paired"].as_array().unwrap().len(), 1);
    assert_eq!(left["paired"][0]["deviceId"], "screen-me");
    assert_eq!(me.request("status", json!({})).await["connections"], 1);
}

#[tokio::test]
async fn each_window_reads_the_screen_names_in_its_own_language() {
    let h = harness().await;
    let (mut en, _) = Client::open_in(&h, "screen-en", "en-US").await;
    let (mut tr, _) = Client::open_in(&h, "screen-tr", "tr-TR").await;
    let r = tr.request_raw("device.pair.rename", json!({ "deviceId": "screen-en", "label": 42 })).await;
    assert_eq!((r["error"]["details"]["code"].as_str(), r["error"]["message"].as_str()), (Some("DEVICE_LABEL_INVALID"), Some("Ad metin olmalı.")), "{r}");
    for (c, name) in [(&mut en, "Chrome on macOS"), (&mut tr, "macOS üzerinde Chrome")] {
        for (method, params, list, key) in [
            ("system-presence", json!({}), "", "host"),
            ("system-presence", json!({ "snapshot": true }), "/presence", "host"),
            ("device.pair.list", json!({}), "/paired", "displayName"),
        ] {
            let r = c.request(method, params).await;
            let rows = r.pointer(list).unwrap().as_array().unwrap();
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|e| e[key] == name), "{method} for {name}: {r}");
        }
    }
}

#[tokio::test]
async fn debug_snapshot_says_tracking_is_on_before_the_first_counted_call() {
    let h = harness().await;
    let (mut c, _hello) = Client::open(&h, "dbg-first").await;
    // the very first request on a fresh server: nothing has been counted yet, but tracking is installed
    let snap = c.request("polymind.debug.snapshot", json!({})).await;
    assert_eq!(snap["rpc"]["tracked"], true);
    assert_eq!(snap["rpc"]["failed"], 0);
}

#[tokio::test]
async fn debug_snapshot_lists_unknown_methods_and_errors_and_the_call_box_is_read_only() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h, "dbg-2").await;
    let boot = hello["server"]["buildId"].as_str().unwrap().to_string();

    let r = c.request_raw("totally.unknownThing", json!({})).await;
    assert_eq!(r["ok"], false);
    c.request_raw("totally.unknownThing", json!({})).await;
    c.request_raw("device.pair.remove", json!({ "deviceId": "x" })).await;
    let _ = boot;

    let snap = c.request("polymind.debug.snapshot", json!({})).await;
    assert_eq!(snap["rpc"]["tracked"], true);
    let unknown = snap["rpc"]["unknownMethods"].as_array().unwrap();
    assert_eq!(unknown.len(), 1);
    assert_eq!((unknown[0]["method"].as_str(), unknown[0]["count"].as_u64()), (Some("totally.unknownThing"), Some(2)));
    let errors = snap["rpc"]["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 3);
    assert_eq!(errors[0]["method"], "device.pair.remove", "newest first");
    assert!(snap["rpc"]["failed"].as_u64().unwrap() >= 3 && snap["rpc"]["calls"].as_u64().unwrap() >= 3);
    assert_eq!(snap["logs"]["captureInstalled"], true);
    assert!(snap["logs"]["capacity"].as_u64().unwrap() >= 1000);

    let ro: Vec<&str> = snap["readOnlyMethods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["status", "health", "logs.tail", "sessions.list", "node.list"] {
        assert!(ro.contains(&m), "{m} should be callable");
    }
    for m in ["chat.send", "config.set", "sessions.delete", "device.pair.remove", "polymind.debug.call", "models.authSetApiKey"] {
        assert!(!ro.contains(&m), "{m} must not be callable");
    }

    // the call box runs read-only methods ...
    let status = c.request("polymind.debug.call", json!({ "method": "status", "params": {} })).await;
    assert_eq!(status["ok"], true);
    let tail = c.request("polymind.debug.call", json!({ "method": "logs.tail", "params": { "limit": 3 } })).await;
    assert!(tail["lines"].is_array());
    // ... and refuses everything else
    for m in ["config.set", "chat.send", "device.pair.remove", "polymind.debug.call"] {
        let r = c.request_raw("polymind.debug.call", json!({ "method": m, "params": {} })).await;
        assert_eq!(r["ok"], false, "{m} must be refused");
        assert!(r["error"]["message"].as_str().unwrap().contains("read-only"), "{r}");
    }
    assert_eq!(c.request_raw("polymind.debug.call", json!({})).await["ok"], false);
    assert_eq!(c.request_raw("polymind.debug.call", json!({ "method": "status", "params": [1] })).await["ok"], false);
    // a missing method is a normal error, not a crash
    let r = c.request_raw("polymind.debug.call", json!({ "method": "nothing.list" })).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"]["message"].as_str().unwrap().contains("unknown method"));
    // ... and the method it asked for is listed as unknown (not the call box itself)
    let snap = c.request("polymind.debug.snapshot", json!({})).await;
    let names: Vec<&str> = snap["rpc"]["unknownMethods"].as_array().unwrap().iter().filter_map(|u| u["method"].as_str()).collect();
    assert!(names.contains(&"nothing.list") && !names.contains(&"polymind.debug.call"), "{names:?}");
    // S2-138: the error rows name the method the call box called
    let errors: Vec<&str> = snap["rpc"]["errors"].as_array().unwrap().iter().filter_map(|e| e["method"].as_str()).collect();
    assert_eq!(errors[0], "nothing.list (via polymind.debug.call)", "newest first: {errors:?}");
    assert!(errors.contains(&"config.set (via polymind.debug.call)"), "{errors:?}");
    assert!(errors.contains(&"polymind.debug.call"), "a call with no method keeps the call box's own name: {errors:?}");
}

#[tokio::test]
async fn error_messages_in_the_debug_snapshot_are_scrubbed() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h, "dbg-3").await;
    // models.authSetApiKey with a bad provider echoes input in some error texts; any such text must not keep a key
    c.request_raw("config.set", json!({ "raw": "{ not json api_key=sk-secret-AAAAAAAAAAAAAAAA", "baseHash": "x" })).await;
    let snap = c.request("polymind.debug.snapshot", json!({})).await;
    assert!(!snap.to_string().contains("sk-secret-AAAAAAAAAAAAAAAA"), "{snap}");
}
