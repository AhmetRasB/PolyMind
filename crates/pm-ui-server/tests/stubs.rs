//! `polymind.providers/keys/cli/models/aliases/routing.*` over the real WebSocket protocol,
//! real Router with a fake provider factory and in-memory secrets (no network).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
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

async fn harness() -> Harness {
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

    async fn event(&mut self, name: &str) -> Value {
        loop {
            if let Some(pos) = self.events.iter().position(|e| e["event"] == name) {
                return self.events.remove(pos).unwrap();
            }
            let f = self.read().await;
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }
}

fn provider<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["providers"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap_or_else(|| panic!("provider {id} missing"))
}

/// Methods the UI calls on ordinary pages that Polymind has no feature for: they must answer with a valid,
/// empty result (not an "unknown method" error) and must be advertised.
#[tokio::test]
async fn unsupported_features_answer_with_empty_results() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["artifacts.list", "question.list", "sessions.processes.list", "presence.activity", "progressCard.get", "update.status", "talk.catalog", "talk.config"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    assert_eq!(c.request("artifacts.list", json!({})).await["artifacts"], json!([]));
    assert_eq!(c.request("question.list", json!({})).await["questions"], json!([]));
    let p = c.request("sessions.processes.list", json!({ "key": "main" })).await;
    assert_eq!((p["sessionId"].as_str(), p["processes"].clone(), p["truncated"].clone()), (Some("main"), json!([]), json!(false)));
    assert!(c.request("progressCard.get", json!({ "sessionKey": "main" })).await["card"].is_null());
    assert!(c.request("talk.catalog", json!({})).await["speech"]["providers"].as_array().unwrap().is_empty());
    assert!(c.request("talk.config", json!({})).await["config"].is_object());
    c.request("presence.activity", json!({})).await;
    c.request("update.status", json!({})).await;
    for m in ["cron.list", "users.listModelAccounts", "users.channelIdentity", "channels.status", "users.github.status", "tools.github.status"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    let cron = c.request("cron.list", json!({ "limit": 25, "offset": 0 })).await;
    assert_eq!((cron["jobs"].clone(), cron["limit"].clone(), cron["hasMore"].clone(), cron["nextOffset"].clone()), (json!([]), json!(25), json!(false), json!(null)));
    assert_eq!(c.request("users.listModelAccounts", json!({ "profileId": "main" })).await["accounts"], json!([]));
    assert_eq!(c.request("users.channelIdentity", json!({ "action": "status" })).await["status"], "ready");
    assert_eq!(c.request("channels.status", json!({})).await["channelOrder"], json!([]));
    assert_eq!(c.request("users.github.status", json!({})).await["personal"]["state"], "disconnected");
    assert_eq!(c.request("tools.github.status", json!({ "agentId": "main", "selectedScope": "agent" })).await["selectedScope"], "agent");
    // anything else is still reported as unknown
    let r = c.request_raw("no.such.method", json!({})).await;
    assert_eq!(r["ok"], false);
}

/// The coding session's files panel, the new-session placement policy, display name and interface preferences
/// (language) must work, and the update methods must not be offered where the host cannot update itself.
#[tokio::test]
async fn files_panel_prefs_and_profile_work() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(!methods.iter().any(|m| m.starts_with("polymind.update.")), "no updater in a plain host");
    for m in ["sessions.files.list", "sessions.files.get", "environments.list", "node.list", "worktrees.list", "users.setDisplayName"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    assert!(c.request("agents.list", json!({ "includeSessionPlacement": true })).await["sessionPlacement"].is_object());
    assert_eq!(c.request("environments.list", json!({})).await["environments"], json!([]));

    // files panel over a registered folder
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src").join("main.rs"), "fn main() {}\n").unwrap();
    std::fs::create_dir(dir.path().join("target")).unwrap();
    let project = c.request("projects.register", json!({ "path": dir.path().display().to_string() })).await;
    let created = c.request("sessions.create", json!({ "label": "files", "projectId": project["id"] })).await;
    let key = created["key"].as_str().unwrap().to_string();
    let root = c.request("sessions.files.list", json!({ "sessionKey": key })).await;
    let names: Vec<&str> = root["browser"]["entries"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
    assert_eq!(names, vec!["src"], "target/ and .git are hidden: {root}");
    let src = c.request("sessions.files.list", json!({ "sessionKey": key, "path": "src" })).await;
    assert_eq!(src["browser"]["entries"][0]["path"], "src/main.rs");
    assert_eq!(src["browser"]["parentPath"], "");
    let file = c.request("sessions.files.get", json!({ "sessionKey": key, "path": "src/main.rs" })).await;
    assert_eq!((file["file"]["previewKind"].as_str(), file["file"]["content"].as_str()), (Some("text"), Some("fn main() {}\n")));
    let found = c.request("sessions.files.list", json!({ "sessionKey": key, "search": "MAIN" })).await;
    assert_eq!(found["browser"]["entries"][0]["name"], "main.rs");
    let st = c.request("sessions.files.stat", json!({ "sessionKey": key, "files": [{ "path": "src/main.rs" }, { "path": "nope.rs" }] })).await;
    assert_eq!((st["files"][0]["status"].as_str(), st["files"][1]["status"].as_str()), (Some("file"), Some("missing")));
    // nothing outside the folder is readable
    for bad in ["../x", "/etc/passwd", "src/../../x"] {
        let r = c.request_raw("sessions.files.get", json!({ "sessionKey": key, "path": bad })).await;
        assert_eq!(r["ok"], false, "{bad}");
    }

    // display name and language survive
    assert!(c.request("users.self", json!({})).await["profile"]["displayName"].is_null());
    let named = c.request("users.setDisplayName", json!({ "profileId": "local", "displayName": "Ayşe" })).await;
    assert_eq!(named["profile"]["displayName"], "Ayşe");
    assert_eq!(c.request("users.self", json!({})).await["profile"]["displayName"], "Ayşe");
    let cfg = c.request("config.get", json!({})).await;
    let hash = cfg["hash"].as_str().unwrap().to_string();
    c.request("config.patch", json!({ "raw": "{\"ui\":{\"prefs\":{\"locale\":\"tr\"}}}", "baseHash": hash })).await;
    assert_eq!(c.request("config.get", json!({})).await["config"]["ui"]["prefs"]["locale"], "tr");
}

#[tokio::test]
async fn open_url_is_restricted_and_reports_when_the_host_cannot_open_it() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    // no desktop opener in this harness: the UI is told to open the link itself
    assert_eq!(c.request("polymind.system.openUrl", json!({ "url": "https://github.com/login/device" })).await["unsupported"], true);
    for bad in ["file:///etc/passwd", "javascript:alert(1)", "https://a b"] {
        assert_eq!(c.request_raw("polymind.system.openUrl", json!({ "url": bad })).await["ok"], false, "{bad}");
    }
}
