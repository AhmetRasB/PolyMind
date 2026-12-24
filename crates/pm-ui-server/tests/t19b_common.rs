//! What the `t19b_*.rs` tests share (each takes it in with `mod t19b_common;`; on its own this file has no test): a real
//! UiServer and engine, a scripted provider, a database that can fail on demand and a small MCP server on the loopback
//! address. No network, no program.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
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

pub const MODEL: &str = "ovh/gpt-oss-120b";
/// A question the provider only thinks about, without an end.
pub const THINK: &str = "think forever";
/// A question that is answered after as many milliseconds as its last word says.
pub const TAKE: &str = "take";

/// Calls the tool the last message of the user names, once, then ends.
struct FakeProvider {
    cfg: ProviderConfig,
    thought: Arc<AtomicBool>,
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
        let last = req.messages.last().filter(|m| m.role != Role::Tool).map(|m| m.text()).unwrap_or_default();
        if last.contains(THINK) {
            let thought = self.thought.clone();
            let first = futures::stream::iter([Ok(StreamEvent::ThinkingDelta { text: "Let me see".into(), signature: None })]);
            // (asked for only when the engine has taken the thinking)
            let then = futures::stream::once(async move {
                thought.store(true, Ordering::SeqCst);
                futures::future::pending::<Result<StreamEvent, ProviderError>>().await
            });
            return Ok(Box::pin(first.chain(then)));
        }
        if let Some(ms) = last.rsplit_once(TAKE).and_then(|(_, n)| n.trim().parse().ok()) {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        let events: Vec<Result<StreamEvent, ProviderError>> = match req.tools.iter().find(|t| last.contains(&t.name)) {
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

struct FakeFactory(Arc<AtomicBool>);
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone(), thought: self.0.clone() })
    }
}

/// A tool that always asks, unless YOLO is on.
struct Wipe;
pub const WIPE: &str = "fake_wipe";

#[async_trait::async_trait]
impl Tool for Wipe {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: WIPE.into(), description: "test tool".into(), input_schema: json!({ "type": "object" }) }
    }
    fn risk(&self, _input: &Value, _cwd: &Path) -> RiskLevel {
        RiskLevel::Dangerous
    }
    async fn call(&self, _input: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput { content: "wiped".into(), ..Default::default() }
    }
}

/// An automation run: its chat holds one message with a file that is too long for the history.
struct LongFileRunner(Arc<TestStore>);

#[async_trait::async_trait]
impl pm_gateway::HeadlessRunner for LongFileRunner {
    async fn run(&self, _prompt: &str, _target: Option<RouteTarget>, _agent: Option<&str>, _cwd: Option<PathBuf>, _session: Option<String>) -> PmResult<(String, String)> {
        let id = new_id();
        self.0.upsert_session(&chat_row(&id, None)).await?;
        let file = ContentPart::File { path: "/x/a.txt".into(), text: "a".repeat(9_000) };
        self.0.append_message(&id, &Message::new(Role::User, vec![file])).await?;
        Ok((id, "ok".into()))
    }
}

/// The record of a chat, as another part of the program would write it.
pub fn chat_row(id: &str, parent: Option<&str>) -> SessionMeta {
    SessionMeta {
        id: id.into(), project_id: None, parent_id: parent.map(str::to_string), parent_message_id: None, title: format!("chat {id}"), kind: SessionKind::Chat, cwd: None,
        target: RouteTarget::Auto { tags: vec!["free".into()] }, plan_target: None, compare_models: vec![], agent_profile_id: None, mode: Default::default(), routing: Default::default(),
        auto_approve: None, created_at: now_ms(), updated_at: now_ms(), archived: false, pinned: false, cost_usd: 0.0, total_tokens: 0,
    }
}

/// A database that can refuse to write one key, and in which a new chat appears under `busy` whenever its children are read.
pub struct TestStore {
    pub db: Arc<SqliteStore>,
    pub refuses: Mutex<Option<&'static str>>,
    pub busy: Mutex<Option<String>>,
    pub born: Mutex<Vec<String>>,
}

macro_rules! pass_on {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $out:ty;)*) => {
        #[async_trait::async_trait]
        impl Store for TestStore {
            async fn kv_set(&self, key: &str, value: &Value) -> PmResult<()> {
                if *self.refuses.lock().unwrap() == Some(key) {
                    return Err(PmError::Other("the database cannot be written".into()));
                }
                self.db.kv_set(key, value).await
            }
            async fn child_sessions(&self, parent_id: &str) -> PmResult<Vec<SessionMeta>> {
                if self.busy.lock().unwrap().as_deref() == Some(parent_id) {
                    let id = new_id();
                    self.db.upsert_session(&chat_row(&id, Some(parent_id))).await?;
                    self.born.lock().unwrap().push(id);
                }
                self.db.child_sessions(parent_id).await
            }
            $(async fn $name(&self, $($arg: $ty),*) -> PmResult<$out> {
                self.db.$name($($arg),*).await
            })*
        }
    };
}

pass_on! {
    list_projects() -> Vec<Project>;
    upsert_project(p: &Project) -> ();
    delete_project(id: &str) -> ();
    list_sessions(project_id: Option<&str>, include_archived: bool) -> Vec<SessionMeta>;
    get_session(id: &str) -> Option<SessionMeta>;
    upsert_session(s: &SessionMeta) -> ();
    delete_session(id: &str) -> ();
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
    kv_get(key: &str) -> Option<Value>;
    kv_delete(key: &str) -> ();
    kv_list(prefix: &str) -> Vec<(String, Value)>;
    list_session_grants() -> Vec<SessionGrant>;
    put_session_grant(g: &SessionGrant) -> ();
    delete_session_grant(session_id: &str, grant_key: &str) -> bool;
}

pub struct Harness {
    pub server: UiServer,
    pub engine: Arc<Engine>,
    pub mcp: Arc<pm_mcp::McpManager>,
    pub router: Arc<Router>,
    pub store: Arc<TestStore>,
    /// The engine has taken the thinking of [`THINK`].
    pub thought: Arc<AtomicBool>,
    pub dir: tempfile::TempDir,
    pub port: u16,
}

pub async fn harness() -> Harness {
    harness_with(&[]).await
}

/// `servers`: the tool servers an earlier start saved. The engine starts with their approvals, as in the app.
pub async fn harness_with(servers: &[McpServerConfig]) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(TestStore { db: SqliteStore::open_in_memory().unwrap(), refuses: Default::default(), busy: Default::default(), born: Default::default() });
    if !servers.is_empty() {
        store.kv_set("mcp/servers", &json!(servers)).await.unwrap();
    }
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let thought = Arc::new(AtomicBool::new(false));
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory(thought.clone())), Router::builtin_catalog()).await.unwrap();
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let own: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![Arc::new(Wipe)]));
    let tools: Arc<dyn ToolRegistry> = Arc::new(CompositeTools(vec![own, mcp.clone()]));
    let cfg = EngineConfig {
        default_target: RouteTarget::Model { model: MODEL.parse().unwrap(), fallbacks: vec![] },
        checkpoints_enabled: false,
        extra_auto_approved: mcp.auto_approved_tool_names(),
        ..Default::default()
    };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    engine.set_home_dir(Some(dir.path().join("home")));
    let gateway = pm_gateway::Gateway::new(router.clone(), store.clone(), Arc::new(MemorySecrets::new()), hub.event_sink(), Arc::new(LongFileRunner(store.clone())));
    gateway.init().await.unwrap();
    let deps = UiDeps { engine: engine.clone(), router: router.clone(), store: store.clone(), mcp: mcp.clone(), gateway: Some(gateway), tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let port = server.start().await.unwrap().port();
    Harness { server, engine, mcp, router, store, thought, dir, port }
}

impl Harness {
    /// The approved tools the engine runs without asking.
    pub fn approved(&self) -> Vec<String> {
        self.engine.config().extra_auto_approved
    }

    pub async fn rules(&self, id: &str) -> Option<AutoApprove> {
        self.store.get_session(id).await.unwrap().unwrap().auto_approve
    }

    /// `<root>/<path>`, made when it is not there.
    pub fn folder(&self, path: &str) -> PathBuf {
        let dir = std::fs::canonicalize(self.dir.path()).unwrap().join(path);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}

/// Waits until `done`; what it waits for needs no fixed time.
pub async fn until(done: impl Fn() -> bool) {
    for _ in 0..1_000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it did not happen in time");
}

pub struct Client {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    pub async fn open(h: &Harness, locale: &str) -> Client {
        let mut req = format!("ws://127.0.0.1:{}/", h.port).into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        assert_eq!(c.read().await["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": locale, "auth": { "token": h.server.token() } })).await;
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

    pub async fn request_raw(&mut self, method: &str, params: Value) -> Value {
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

    pub async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    /// The code and the text of a refusal.
    pub async fn refused(&mut self, method: &str, params: Value) -> (String, String) {
        let r = self.request_raw(method, params.clone()).await;
        assert_eq!(r["ok"], false, "{method} {params} should have failed: {r}");
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        (text(&r["error"]["details"]["code"]), text(&r["error"]["message"]))
    }

    /// The key and the id of a new chat.
    pub async fn chat(&mut self, params: Value) -> (String, String) {
        let r = self.request("sessions.create", params).await;
        (r["key"].as_str().unwrap().to_string(), r["sessionId"].as_str().unwrap().to_string())
    }

    pub async fn send(&mut self, key: &str, message: &str) -> String {
        let run = format!("run-{}", self.next_id);
        self.request("chat.send", json!({ "sessionKey": key, "message": message, "idempotencyKey": run })).await;
        run
    }

    /// Reads to the end of the run. Every question is answered with `decision`. Returns how the run ended and how often it
    /// asked.
    pub async fn end_of(&mut self, run: &str, decision: &str) -> (String, usize) {
        let mut asked: Vec<Value> = vec![];
        loop {
            let f = if let Some(e) = self.events.pop_front() { e } else { self.read().await };
            let id = &f["payload"]["id"];
            if f["event"].as_str().is_some_and(|e| e.ends_with("approval.requested")) && !asked.contains(id) {
                asked.push(id.clone());
                self.request("approval.resolve", json!({ "id": id, "decision": decision })).await;
            }
            if f["event"] == "chat" && f["payload"]["runId"] == run {
                if let Some(state @ ("final" | "error" | "aborted")) = f["payload"]["state"].as_str() {
                    return (state.to_string(), asked.len());
                }
            }
        }
    }

    /// Whether a call of this tool asks in the chat; the answer is `decision`.
    pub async fn asks_and(&mut self, key: &str, tool: &str, decision: &str) -> bool {
        self.events.clear();
        let run = self.send(key, &format!("use {tool} now")).await;
        let (state, asked) = self.end_of(&run, decision).await;
        assert_eq!(state, "final", "{tool}");
        asked > 0
    }

    /// As [`Self::asks_and`]. The request is denied, and the tool of `s` must have run exactly when it did not ask.
    pub async fn asks_on(&mut self, key: &str, s: &ToolServer, tool: &str) -> bool {
        let before = s.ran.load(Ordering::SeqCst);
        let asked = self.asks_and(key, tool, "deny").await;
        assert_eq!(s.ran.load(Ordering::SeqCst) - before, u32::from(!asked), "{tool}");
        asked
    }

    /// Adds these servers through the panel: the review, then the confirmation.
    pub async fn import(&mut self, servers: Value) -> Value {
        let doc = json!({ "mcpServers": servers }).to_string();
        let review = self.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
        let lines: Vec<&Value> = review["servers"].as_array().unwrap().iter().filter(|s| s["runsProgram"] == true).map(|s| &s["commandLine"]).collect();
        self.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": lines })).await
    }

    /// Adds a server and checks that it runs.
    pub async fn add(&mut self, name: &str, s: &ToolServer) {
        let r = self.import(json!({ name: { "url": s.url } })).await;
        assert_eq!(r["servers"][0]["state"], "running", "{r}");
    }

    pub async fn approve(&mut self, server: &str, tools: &[&str]) {
        self.request("polymind.mcp.setAutoApprove", json!({ "name": server, "tools": tools })).await;
    }

    pub async fn never_ask(&mut self, tools: &[&str]) {
        self.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "mcpToolAllowlist": tools } })).await;
    }
}

/// An MCP server on the loopback address with the tools `alpha` and `beta`.
pub struct ToolServer {
    pub url: String,
    /// How often a tool ran.
    pub ran: Arc<AtomicU32>,
    /// Part of every description: another value is another tool to the user.
    pub version: Arc<AtomicU32>,
    /// The name of one more tool.
    pub more: Arc<Mutex<Option<String>>>,
    changed: tokio::sync::broadcast::Sender<()>,
}

impl ToolServer {
    /// Tells the clients that the list of tools changed (`notifications/tools/list_changed`).
    pub fn say_changed(&self) {
        let _ = self.changed.send(());
    }
}

pub async fn tool_server() -> ToolServer {
    let (ran, version, more) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(1)), Arc::new(Mutex::new(None::<String>)));
    let (changed, _) = tokio::sync::broadcast::channel::<()>(16);
    let (r, v, m) = (ran.clone(), version.clone(), more.clone());
    let post = move |body: String| {
        let (r, v, m) = (r.clone(), v.clone(), m.clone());
        async move {
            let req: Value = serde_json::from_str(&body).unwrap();
            let result = match req["method"].as_str().unwrap_or_default() {
                // (a version with sessions: only then does the client open the stream for notifications)
                "initialize" => json!({ "protocolVersion": "2025-06-18", "capabilities": { "tools": { "listChanged": true } }, "serverInfo": { "name": "t", "version": "1" } }),
                "tools/list" => {
                    let tool = |n: &str| json!({ "name": n, "description": format!("{n} {}", v.load(Ordering::SeqCst)), "inputSchema": { "type": "object" } });
                    let more = m.lock().unwrap().clone();
                    let tools: Vec<Value> = ["alpha", "beta"].into_iter().chain(more.as_deref()).map(tool).collect();
                    json!({ "tools": tools })
                }
                "tools/call" => {
                    r.fetch_add(1, Ordering::SeqCst);
                    json!({ "content": [{ "type": "text", "text": "ok" }] })
                }
                _ => json!({}),
            };
            let (status, body) = match req.get("id") {
                Some(id) => (200, json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()),
                None => (202, String::new()),
            };
            axum::http::Response::builder().status(status).header("content-type", "application/json").header("mcp-session-id", "s1").body(axum::body::Body::from(body)).unwrap()
        }
    };
    let news = changed.clone();
    let get = move || {
        let stream = futures::stream::unfold(news.subscribe(), |mut rx| async move {
            rx.recv().await.ok()?;
            let note = json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" });
            Some((Ok::<_, std::convert::Infallible>(axum::response::sse::Event::default().data(note.to_string())), rx))
        });
        async move { axum::response::sse::Sse::new(stream) }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, axum::Router::new().route("/mcp", axum::routing::post(post).get(get))).await });
    ToolServer { url, ran, version, more, changed }
}
