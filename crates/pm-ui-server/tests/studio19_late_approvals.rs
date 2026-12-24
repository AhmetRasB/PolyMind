//! An "Always allow" that is answered after the approvals of a changed tool server were cleared, but before its old tools
//! are gone, does not count for the new program (S2-301). Real UiServer and engine, a fake provider, a small MCP server on
//! the loopback address and a store that holds the save. No network, no program.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

/// Calls the tool the last message of the user names, once, then ends.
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
    async fn chat_stream(&self, req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        let last = req.messages.last().filter(|m| m.role != Role::Tool);
        let asked = last.map(|m| serde_json::to_string(m).unwrap()).unwrap_or_default();
        let events: Vec<Result<StreamEvent, ProviderError>> = match req.tools.iter().find(|t| asked.contains(&t.name)) {
            None => vec![Ok(StreamEvent::TextDelta { text: "Done".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })],
            Some(t) => vec![
                Ok(StreamEvent::ToolCallStart { id: "call-1".into(), name: t.name.clone() }),
                Ok(StreamEvent::ToolCallEnd { id: "call-1".into(), name: t.name.clone(), arguments: json!({}) }),
                Ok(StreamEvent::Done { stop_reason: StopReason::ToolUse }),
            ],
        };
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone() })
    }
}

/// An MCP server on the loopback address with the tools `alpha` and `beta`.
struct ToolServer {
    url: String,
}

async fn tool_server() -> ToolServer {
    let answer = move |body: String| {
        async move {
            let req: Value = serde_json::from_str(&body).unwrap();
            let result = match req["method"].as_str().unwrap_or_default() {
                "initialize" => json!({ "protocolVersion": req["params"]["protocolVersion"], "capabilities": { "tools": {} }, "serverInfo": { "name": "t", "version": "1" } }),
                "tools/list" => {
                    let tool = |n: &str| json!({ "name": n, "description": n, "inputSchema": { "type": "object" } });
                    json!({ "tools": [tool("alpha"), tool("beta")] })
                }
                "tools/call" => json!({ "content": [{ "type": "text", "text": "ok" }] }),
                _ => json!({}),
            };
            let (status, body) = match req.get("id") {
                Some(id) => (200, json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()),
                None => (202, String::new()),
            };
            axum::http::Response::builder().status(status).header("content-type", "application/json").body(axum::body::Body::from(body)).unwrap()
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, axum::Router::new().route("/mcp", axum::routing::post(answer))).await });
    ToolServer { url }
}

/// The database. The next save of the server list can be held, and grants can be made to stay.
struct Held {
    db: Arc<SqliteStore>,
    hold: AtomicBool,
    reached: Semaphore,
    go_on: Semaphore,
    stuck: AtomicBool,
}

macro_rules! pass_on {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $out:ty;)*) => {
        #[async_trait::async_trait]
        impl Store for Held {
            async fn kv_set(&self, key: &str, value: &Value) -> PmResult<()> {
                if key == "mcp/servers" && self.hold.swap(false, Ordering::SeqCst) {
                    self.reached.add_permits(1);
                    self.go_on.acquire().await.unwrap().forget();
                }
                self.db.kv_set(key, value).await
            }
            async fn delete_session_grant(&self, session_id: &str, grant_key: &str) -> PmResult<bool> {
                if self.stuck.load(Ordering::SeqCst) {
                    return Err(PmError::Other("the database cannot be written".into()));
                }
                self.db.delete_session_grant(session_id, grant_key).await
            }
            $(async fn $name(&self, $($arg: $ty),*) -> PmResult<$out> {
                self.db.$name($($arg),*).await
            })*
        }
    };
}

pass_on! {
    list_projects() -> Vec<Project>;
    kv_get(key: &str) -> Option<Value>;
    upsert_project(p: &Project) -> ();
    delete_project(id: &str) -> ();
    list_sessions(project_id: Option<&str>, include_archived: bool) -> Vec<SessionMeta>;
    get_session(id: &str) -> Option<SessionMeta>;
    delete_session(id: &str) -> ();
    child_sessions(parent_id: &str) -> Vec<SessionMeta>;
    list_messages(session_id: &str) -> Vec<Message>;
    append_message(session_id: &str, m: &Message) -> ();
    update_message(session_id: &str, m: &Message) -> ();
    truncate_after(session_id: &str, message_id: &str) -> ();
    search_messages(query: &str, limit: usize) -> Vec<(SessionMeta, Message)>;
    list_agents() -> Vec<AgentProfile>;
    upsert_agent(a: &AgentProfile) -> ();
    delete_agent(id: &str) -> ();
    list_checkpoints(session_id: &str) -> Vec<Checkpoint>;
    add_checkpoint(c: &Checkpoint) -> ();
    record_usage(u: &UsageRecord) -> ();
    usage_summary(q: &UsageQuery) -> UsageSummary;
    recent_usage(limit: usize) -> Vec<UsageRecord>;
    upsert_session(s: &SessionMeta) -> ();
    kv_delete(key: &str) -> ();
    kv_list(prefix: &str) -> Vec<(String, Value)>;
    list_session_grants() -> Vec<SessionGrant>;
    put_session_grant(g: &SessionGrant) -> ();
}

struct Harness {
    server: UiServer,
    store: Arc<Held>,
    port: u16,
}

/// The engine starts with an empty list of approved tools and offers the tools of the MCP servers.
async fn harness() -> Harness {
    let store = Arc::new(Held { db: SqliteStore::open_in_memory().unwrap(), hold: AtomicBool::new(false), reached: Semaphore::new(0), go_on: Semaphore::new(0), stuck: AtomicBool::new(false) });
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let tools: Arc<dyn ToolRegistry> = mcp.clone();
    let cfg = EngineConfig {
        default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] },
        checkpoints_enabled: false,
        ..Default::default()
    };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let port = server.start().await.unwrap().port();
    Harness { server, store, port }
}

struct Client {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    events: VecDeque<Value>,
    next_id: u64,
    chat: String,
}

impl Client {
    /// A window with one chat.
    async fn open(h: &Harness) -> Client {
        let mut req = format!("ws://127.0.0.1:{}/", h.port).into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0, chat: String::new() };
        assert_eq!(c.read().await["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": "en", "auth": { "token": h.server.token() } })).await;
        c.chat = c.request("sessions.create", json!({})).await["key"].as_str().unwrap().to_string();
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
            self.events.push_back(f);
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    /// Adds these servers through the panel; they run afterwards.
    async fn add(&mut self, servers: &[(&str, &ToolServer)]) {
        let list: serde_json::Map<String, Value> = servers.iter().map(|(n, s)| (n.to_string(), json!({ "url": s.url }))).collect();
        let doc = json!({ "mcpServers": list }).to_string();
        self.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
        let r = self.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": [] })).await;
        for s in r["servers"].as_array().unwrap() {
            assert_eq!(s["state"], "running", "{r}");
        }
        assert_eq!(r["servers"].as_array().unwrap().len(), servers.len(), "{r}");
    }

    /// Asks for `tool` and returns the id of the approval, which stays open.
    async fn question(&mut self, tool: &str) -> Value {
        self.events.clear();
        let run = format!("run-{}", self.next_id);
        self.request("chat.send", json!({ "sessionKey": self.chat, "message": format!("use {tool} now"), "idempotencyKey": run })).await;
        loop {
            let f = if let Some(e) = self.events.pop_front() { e } else { self.read().await };
            if f["event"].as_str().is_some_and(|e| e.ends_with("approval.requested")) {
                return f["payload"]["id"].clone();
            }
            assert!(f["event"] != "chat" || f["payload"]["state"] != "final", "it did not ask: {f}");
        }
    }
}

const ALPHA: &str = "mcp__live__alpha";

/// Changes the server `live` in one window; while its save is held, the other one answers an open question with "Always
/// allow". Returns the answer of the change. With `stuck` that approval cannot be removed.
async fn answered_during(h: &Harness, how: &str, stuck: bool) -> Value {
    let (old, new) = (tool_server().await, tool_server().await);
    let (mut chat, mut panel) = (Client::open(h).await, Client::open(h).await);
    panel.add(&[("live", &old)]).await;
    let id = chat.question(ALPHA).await;

    let doc = json!({ "mcpServers": { "live": { "url": new.url } } }).to_string();
    let (method, params) = match how {
        "update" => {
            let mut edit = json!({ "name": "live", "url": new.url });
            let pv = panel.request("polymind.mcp.updatePreview", edit.clone()).await;
            (edit["confirmed"], edit["confirmedCommand"]) = (json!(true), pv["commandLine"].clone());
            ("polymind.mcp.update", edit)
        }
        "import" => {
            panel.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
            ("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": [] }))
        }
        _ => ("config.patch", json!({ "raw": json!({ "mcp": { "servers": { "live": { "url": new.url } } } }).to_string() })),
    };
    h.store.hold.store(true, Ordering::SeqCst);
    let change = tokio::spawn(async move { panel.request_raw(method, params).await });
    tokio::time::timeout(Duration::from_secs(20), h.store.reached.acquire()).await.expect("the save was not reached").unwrap().forget();
    chat.request("approval.resolve", json!({ "id": id, "decision": "allow-always" })).await;
    // the gap: the old tool is still offered, so the grant is stored
    let stored = async {
        while h.store.db.list_session_grants().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), stored).await.expect("the answer was not stored");
    h.store.stuck.store(stuck, Ordering::SeqCst);
    h.store.go_on.add_permits(1);
    let r = change.await.unwrap();
    h.store.stuck.store(false, Ordering::SeqCst);
    r
}

#[tokio::test]
async fn an_answer_given_while_the_server_changes_does_not_count_for_the_new_one() {
    for how in ["update", "import", "document"] {
        let h = harness().await;
        let r = answered_during(&h, how, false).await;
        assert_eq!(r["ok"], true, "{how}: {r}");
        assert_eq!(h.store.db.list_session_grants().await.unwrap().len(), 0, "{how}");
        // the answer says that an approval is gone
        assert!(r["payload"]["notices"].to_string().contains("live"), "{how}: {r}");
        h.server.stop().await;
    }
}

/// When the late approval cannot be removed, the new program must not run with it.
#[tokio::test]
async fn a_server_whose_late_approval_stays_is_switched_off() {
    let h = harness().await;
    let r = answered_during(&h, "update", true).await;
    assert_eq!(r["error"]["details"]["code"], "approvals_not_removed", "{r}");
    let list = Client::open(&h).await.request("polymind.mcp.list", json!({})).await;
    assert_eq!((&list["servers"][0]["name"], &list["servers"][0]["enabled"], &list["servers"][0]["state"]), (&json!("live"), &json!(false), &json!("disabled")), "{list}");
    h.server.stop().await;
}

/// `config.get` hides the arguments the tool server list hides, and they come back with the document (S2-232).
#[tokio::test]
async fn the_document_hides_what_the_list_hides() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let doc = json!({ "mcpServers": { "s": { "command": "definitely-not-installed", "args": ["-pWORD1", "--access", "WORD2", "-p", "8080"], "disabled": true } } }).to_string();
    let pv = c.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
    let line = pv["servers"][0]["commandLine"].clone();
    assert!(line.as_str().unwrap().contains("-pWORD1 --access WORD2"), "a review shows everything: {line}");
    c.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": [line] })).await;
    let cur = c.request("config.get", json!({})).await;
    let list = c.request("polymind.mcp.list", json!({})).await;
    assert!(!cur.to_string().contains("WORD") && !list.to_string().contains("WORD"), "{list}");
    assert_eq!(cur["config"]["mcp"]["servers"]["s"]["args"], list["servers"][0]["edit"]["args"]);
    let mut doc = cur["config"].clone();
    doc["mcp"]["servers"]["s"]["args"].as_array_mut().unwrap().push(json!("--new"));
    c.request("config.set", json!({ "raw": doc.to_string(), "baseHash": cur["hash"] })).await;
    let saved = h.store.db.kv_get("mcp/servers").await.unwrap().unwrap().to_string();
    assert!(saved.contains(r#""-pWORD1","--access","WORD2","-p","8080","--new""#), "{saved}");
    h.server.stop().await;
}
