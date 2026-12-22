//! sessions.* / sessions.files.* over a real UiServer (in-memory store, no provider calls).

use std::collections::VecDeque;
use std::sync::Arc;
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

struct NoProvider {
    cfg: ProviderConfig,
}

#[async_trait::async_trait]
impl Provider for NoProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, _req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        let events: Vec<Result<StreamEvent, ProviderError>> = vec![Ok(StreamEvent::TextDelta { text: "ok".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })];
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

struct NoFactory;
impl ProviderFactory for NoFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(NoProvider { cfg: cfg.clone() })
    }
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    store: Arc<SqliteStore>,
}

async fn harness() -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(NoFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] }, checkpoints_enabled: false, ..Default::default() };
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
        cfg,
    );
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, store }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    _events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> Client {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, _events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } })).await;
        c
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

    async fn request_raw(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        loop {
            let f = self.read().await;
            if f["type"] == "res" && f["id"] == id.as_str() {
                return f;
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }
}

async fn session_id_titled(store: &SqliteStore, title: &str) -> String {
    store.list_sessions(None, true).await.unwrap().into_iter().find(|s| s.title == title).map(|s| s.id).expect("session")
}

#[tokio::test]
async fn reset_clears_the_transcript_but_keeps_child_chats() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let parent = c.request("sessions.create", json!({ "label": "Parent" })).await;
    let parent_key = parent["key"].as_str().unwrap().to_string();
    let child = c.request("sessions.create", json!({ "label": "Child", "parentSessionKey": parent_key })).await;
    assert_eq!(child["entry"]["spawnedBy"], parent_key.as_str(), "a new child chat names its real parent: {child}");

    let pid = session_id_titled(&h.store, "Parent").await;
    let cid = session_id_titled(&h.store, "Child").await;
    h.store.append_message(&pid, &Message::new(Role::User, vec![ContentPart::text("parent message")])).await.unwrap();
    h.store.append_message(&cid, &Message::new(Role::User, vec![ContentPart::text("child message")])).await.unwrap();

    c.request("sessions.reset", json!({ "key": parent_key })).await;

    assert!(h.store.list_messages(&pid).await.unwrap().is_empty(), "the reset chat is empty");
    let kid = h.store.get_session(&cid).await.unwrap().expect("the child chat survives a reset of its parent");
    assert_eq!(kid.parent_id.as_deref(), Some(pid.as_str()), "and stays attached to it");
    assert_eq!(h.store.list_messages(&cid).await.unwrap().len(), 1, "with its own transcript");

    // a rename of the child keeps pointing at the parent in the emitted row
    let patched = c.request("sessions.patch", json!({ "key": child["key"], "label": "Child 2" })).await;
    assert_eq!(patched["entry"]["spawnedBy"], parent_key.as_str());
}

#[tokio::test]
async fn search_finds_turkish_text_and_snippets_the_match() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.request("sessions.create", json!({ "label": "Trip" })).await;
    let sid = session_id_titled(&h.store, "Trip").await;
    let text = format!("{} Dün İstanbul'a gittik, hava güzeldi.", "İĞŞ ".repeat(40));
    h.store.append_message(&sid, &Message::new(Role::User, vec![ContentPart::text(text)])).await.unwrap();
    let r = c.request("sessions.search", json!({ "query": "İstanbul" })).await;
    let results = r["results"].as_array().unwrap();
    assert_eq!(results.len(), 1, "{r}");
    let snippet = results[0]["snippet"].as_str().unwrap();
    assert!(snippet.contains("İstanbul'a gittik"), "the snippet shows the match: {snippet}");
    assert!(snippet.starts_with('…'), "and is cut before it: {snippet}");
}

#[tokio::test]
async fn renaming_a_group_onto_an_existing_one_merges_them() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.request("sessions.groups.create", json!({ "name": "Work" })).await;
    c.request("sessions.groups.create", json!({ "name": "Home" })).await;
    let r = c.request("sessions.groups.rename", json!({ "name": "Home", "to": "Work" })).await;
    let names: Vec<&str> = r["groups"].as_array().unwrap().iter().filter_map(|g| g["name"].as_str()).collect();
    assert_eq!(names, vec!["Work"]);
    let r = c.request("sessions.groups.put", json!({ "names": ["A", " A ", "", "B"] })).await;
    let names: Vec<&str> = r["groups"].as_array().unwrap().iter().filter_map(|g| g["name"].as_str()).collect();
    assert_eq!(names, vec!["A", "B"]);
}

#[tokio::test]
async fn files_panel_sorts_before_cutting_and_checks_absolute_paths() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("proj");
    std::fs::create_dir(&dir).unwrap();
    for i in 0..520 {
        std::fs::write(dir.join(format!("f{i:03}.txt")), "x").unwrap();
    }
    std::fs::create_dir(dir.join("zz_folder")).unwrap();
    std::fs::write(dir.join("a.txt"), "hello").unwrap();
    // a sibling whose name starts with the project folder's name
    std::fs::create_dir(base.path().join("proj-old")).unwrap();
    std::fs::write(base.path().join("proj-old").join("secret.txt"), "no").unwrap();

    let s = c.request("sessions.create", json!({ "label": "Code", "cwd": dir.display().to_string() })).await;
    let key = s["key"].as_str().unwrap().to_string();

    let l = c.request("sessions.files.list", json!({ "sessionKey": key })).await;
    let entries = l["browser"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 500);
    assert_eq!(l["browser"]["truncated"], true);
    assert_eq!((entries[0]["name"].as_str(), entries[0]["kind"].as_str()), (Some("zz_folder"), Some("directory")), "folders come first even in a big folder");
    assert_eq!(entries[1]["name"], "a.txt");
    assert_eq!(entries[2]["name"], "f000.txt");

    // relative, absolute (non-canonical on macOS: /var vs /private/var) and canonical absolute paths all work
    for path in ["a.txt".to_string(), dir.join("a.txt").display().to_string(), std::fs::canonicalize(dir.join("a.txt")).unwrap().display().to_string()] {
        let g = c.request("sessions.files.get", json!({ "sessionKey": key, "path": path })).await;
        assert_eq!(g["file"]["content"], "hello", "{path}");
    }
    // an absolute path outside the folder, even one sharing its name as a prefix, is refused
    let root = l["root"].as_str().unwrap().to_string();
    for path in [format!("{root}-old/secret.txt"), base.path().join("proj-old/secret.txt").display().to_string()] {
        let g = c.request_raw("sessions.files.get", json!({ "sessionKey": key, "path": path })).await;
        assert_eq!(g["ok"], false, "{path}: {g}");
    }
    let st = c.request("sessions.files.stat", json!({ "sessionKey": key, "files": [{ "path": "a.txt" }, { "path": format!("{root}-old/secret.txt") }, { "path": "nope.txt" }] })).await;
    let status: Vec<&str> = st["files"].as_array().unwrap().iter().filter_map(|f| f["status"].as_str()).collect();
    assert_eq!(status, vec!["file", "missing", "missing"]);
}
