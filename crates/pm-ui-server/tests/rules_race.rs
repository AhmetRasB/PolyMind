//! A chat is made from another one while a role or a tool server is being changed, over the real WebSocket protocol: the new
//! chat never keeps the rules from before the change. The making is held in the middle, so the order is forced. Also: a
//! change of a tool server that is refused changes nothing. Fake provider and tool, no network.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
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

/// "delegate to <agent>" starts that agent, everything else is answered with a word.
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
        let last = req.messages.last().filter(|m| m.role == Role::User && !req.tools.is_empty()).map(|m| m.text()).unwrap_or_default();
        let events: Vec<Result<StreamEvent, ProviderError>> = match last.split_once("delegate to ") {
            None => vec![Ok(StreamEvent::TextDelta { text: "Done".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })],
            Some((_, agent)) => vec![
                Ok(StreamEvent::ToolCallStart { id: "call-1".into(), name: "spawn_agent".into() }),
                Ok(StreamEvent::ToolCallEnd { id: "call-1".into(), name: "spawn_agent".into(), arguments: json!({ "task": "say it", "agent": agent }) }),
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

/// The database. The next new chat under a certain one is held just before it is stored, with a copy of the rules of the
/// other one. A grant can be made to stay.
struct Held {
    db: Arc<SqliteStore>,
    /// The chat above the one to hold.
    hold: Mutex<Option<String>>,
    reached: Semaphore,
    go_on: Semaphore,
    /// The key of the grant that cannot be deleted.
    stuck: Mutex<Option<&'static str>>,
}

macro_rules! pass_on {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $out:ty;)*) => {
        #[async_trait::async_trait]
        impl Store for Held {
            async fn upsert_session(&self, s: &SessionMeta) -> PmResult<()> {
                let held = {
                    let mut hold = self.hold.lock().unwrap();
                    let it = hold.is_some() && *hold == s.parent_id;
                    if it {
                        *hold = None;
                    }
                    it
                };
                if held {
                    self.reached.add_permits(1);
                    self.go_on.acquire().await.unwrap().forget();
                }
                self.db.upsert_session(s).await
            }
            async fn delete_session_grant(&self, session_id: &str, grant_key: &str) -> PmResult<bool> {
                if *self.stuck.lock().unwrap() == Some(grant_key) {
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
    kv_set(key: &str, value: &Value) -> ();
    kv_delete(key: &str) -> ();
    kv_list(prefix: &str) -> Vec<(String, Value)>;
    list_session_grants() -> Vec<SessionGrant>;
    put_session_grant(g: &SessionGrant) -> ();
}

struct Harness {
    server: UiServer,
    url: String,
    token: String,
    port: u16,
    store: Arc<Held>,
    engine: Arc<Engine>,
    _dir: tempfile::TempDir,
}

/// One agent (`ag1`, @zetabot) and one project (`pr1`).
async fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Held { db: SqliteStore::open_in_memory().unwrap(), hold: Mutex::new(None), reached: Semaphore::new(0), go_on: Semaphore::new(0), stuck: Mutex::new(None) });
    store.upsert_project(&Project { id: "pr1".into(), name: "acme".into(), path: dir.path().to_path_buf(), created_at: 1, last_opened_at: None }).await.unwrap();
    let agent = json!({ "id": "ag1", "handle": "zetabot", "name": "Zeta", "target": RouteTarget::Auto { tags: vec![] } });
    store.upsert_agent(&serde_json::from_value(agent).unwrap()).await.unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig {
        default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] },
        checkpoints_enabled: false,
        ..Default::default()
    };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine: engine.clone(), router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), server, store, engine, _dir: dir }
}

impl Harness {
    async fn rules(&self, id: &str) -> Option<AutoApprove> {
        self.store.get_session(id).await.unwrap().unwrap().auto_approve
    }

    /// A tool server that is switched off; its program does not exist.
    async fn add_server(&self, c: &mut Client, name: &str) {
        let doc = json!({ "mcpServers": { name: { "command": "definitely-not-installed", "disabled": true } } }).to_string();
        c.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
        c.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": ["definitely-not-installed"] })).await;
    }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness, locale: &str) -> Client {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        assert_eq!(c.read().await["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": locale, "auth": { "token": h.token } })).await;
        c
    }

    async fn read(&mut self) -> Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(60), self.ws.next()).await.expect("timeout waiting for frame") {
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

    async fn chat(&mut self, params: Value) -> (String, String) {
        let r = self.request("sessions.create", params).await;
        (r["key"].as_str().unwrap().to_string(), r["sessionId"].as_str().unwrap().to_string())
    }

    /// Send a message and wait for the end of its run.
    async fn run(&mut self, key: &str, message: &str) {
        let run = format!("run-{}", self.next_id);
        self.request("chat.send", json!({ "sessionKey": key, "message": message, "idempotencyKey": run })).await;
        loop {
            let f = match self.events.pop_front() {
                Some(e) => e,
                None => self.read().await,
            };
            if f["event"] == "chat" && f["payload"]["runId"] == run.as_str() && matches!(f["payload"]["state"].as_str(), Some("final" | "error" | "aborted")) {
                assert_eq!(f["payload"]["state"], "final", "{f}");
                return;
            }
        }
    }

    /// Make a chat from the one with this key.
    async fn make(&mut self, how: &str, key: &str, entries: &[String]) {
        match how {
            "sub-chat" => drop(self.chat(json!({ "parentSessionKey": key, "label": "sub" })).await),
            "fork" => drop(self.chat(json!({ "parentSessionKey": key, "fork": true })).await),
            "fork before the first message" => drop(self.request("sessions.fork", json!({ "sessionKey": key, "entryId": entries[0] })).await),
            "fork from a message" => drop(self.request("sessions.fork", json!({ "sessionKey": key, "entryId": entries[1] })).await),
            "/newtask" => self.run(key, "/newtask").await,
            "sub-agent" => self.run(key, "delegate to zetabot").await,
            other => panic!("{other}"),
        }
    }
}

const WAYS: [&str; 6] = ["sub-chat", "fork", "fork before the first message", "fork from a message", "/newtask", "sub-agent"];

/// A chat in the project with a question and an answer: its key, its id and the ids of the messages.
async fn asked(h: &Harness, c: &mut Client) -> (String, String, Vec<String>) {
    let (key, id) = c.chat(json!({ "projectId": "pr1" })).await;
    for m in [Message::user_text("question"), Message::assistant_text("answer")] {
        h.store.append_message(&id, &m).await.unwrap();
    }
    let entries = h.store.list_messages(&id).await.unwrap().iter().map(|m| m.id.clone()).collect();
    (key, id, entries)
}

/// Window `b` makes a chat from `id`. While it is held, with its copy of the rules taken but not stored, window `a` calls
/// `method`. Returns the new chat after both are done.
async fn made_during(h: &Harness, (a, b): (&mut Client, &mut Client), how: &str, (key, id, entries): &(String, String, Vec<String>), method: &str, params: Value) -> SessionMeta {
    let before: Vec<String> = h.store.child_sessions(id).await.unwrap().into_iter().map(|s| s.id).collect();
    *h.store.hold.lock().unwrap() = Some(id.clone());
    let change = async {
        tokio::time::timeout(Duration::from_secs(60), h.store.reached.acquire()).await.expect("the chat is being made").unwrap().forget();
        assert!(h.engine.rules_lock().try_lock().is_err(), "{how}: no rules can change between the copy and the note about it");
        let change = a.request(method, params);
        let let_go = async { h.store.go_on.add_permits(1) };
        tokio::join!(change, let_go);
    };
    tokio::join!(b.make(how, key, entries), change);
    let mut new: Vec<SessionMeta> = h.store.child_sessions(id).await.unwrap().into_iter().filter(|s| !before.contains(&s.id)).collect();
    assert_eq!(new.len(), 1, "{how}");
    new.remove(0)
}

/// QA18 B 1: another role is put on the project, or the role is taken off, while a chat is made from one that has it.
#[tokio::test]
async fn a_chat_made_during_a_role_change_has_the_new_role() {
    let h = harness().await;
    let mut a = Client::open(&h, "en").await;
    let mut b = Client::open(&h, "tr").await;
    let role = |id: &str| json!({ "roleId": id, "kind": "project", "target": "pr1" });
    for how in WAYS {
        a.request("polymind.roles.assign", role("full")).await;
        let chat = asked(&h, &mut a).await;
        assert!(h.rules(&chat.1).await.unwrap().edit_all);
        let new = made_during(&h, (&mut a, &mut b), how, &chat, "polymind.roles.assign", role("read-only")).await;
        assert_eq!(h.rules(&new.id).await, Some(AutoApprove::default()), "{how}");
        // it is the role's, not the user's: it goes on following
        a.request("polymind.roles.assign", role("coder")).await;
        let now = h.rules(&new.id).await.unwrap();
        assert!(now.edit_project && !now.edit_all, "{how}");
        let gone = made_during(&h, (&mut a, &mut b), how, &chat, "polymind.roles.unassign", json!({ "kind": "project", "target": "pr1" })).await;
        for s in [&new, &gone] {
            assert_eq!(h.rules(&s.id).await, None, "{how}: the role went");
        }
    }
    h.server.stop().await;
}

/// The other order: a role change is under way, so the chat above has its old rules still. The new one waits for the change.
#[tokio::test]
async fn a_chat_is_not_made_in_the_middle_of_a_change() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    c.request("polymind.roles.assign", json!({ "roleId": "full", "kind": "project", "target": "pr1" })).await;
    for how in WAYS {
        let (key, id, entries) = asked(&h, &mut c).await;
        let old = h.rules(&id).await.unwrap();
        let change = h.engine.rules_lock().lock().await;
        let mut make = Box::pin(c.make(how, &key, &entries));
        assert!(futures::poll!(make.as_mut()).is_pending());
        let strict = AutoApprove { browser: true, ..AutoApprove::default() };
        h.engine.update_session(&id, |s| s.auto_approve = Some(strict.clone())).await.unwrap();
        h.store.kv_set(&format!("access/rules-from/{id}"), &json!({ "by": "user" })).await.unwrap();
        assert!(h.store.child_sessions(&id).await.unwrap().is_empty(), "{how}");
        drop(change);
        make.await;
        let new = h.store.child_sessions(&id).await.unwrap().remove(0);
        assert_ne!(old, strict);
        assert_eq!(new.auto_approve, Some(strict), "{how}");
    }
    h.server.stop().await;
}

/// QA18 A 1: a tool server is deleted while a chat is made from one that lets its tool run unasked.
#[tokio::test]
async fn a_chat_made_during_a_server_change_has_no_approvals_of_the_old_server() {
    let h = harness().await;
    let mut a = Client::open(&h, "en").await;
    let mut b = Client::open(&h, "en").await;
    for (n, how) in WAYS.into_iter().enumerate() {
        let server = format!("srv{n}");
        h.add_server(&mut a, &server).await;
        let chat = asked(&h, &mut a).await;
        let rules = |tools: &[String]| AutoApprove { edit_project: true, mcp_tool_allowlist: tools.to_vec(), ..AutoApprove::default() };
        let (gone, other) = (pm_mcp::tool_name(&server, "a"), pm_mcp::tool_name("other", "a"));
        h.engine.update_session(&chat.1, |s| s.auto_approve = Some(rules(&[gone, other.clone()]))).await.unwrap();
        h.store.kv_set(&format!("access/rules-from/{}", chat.1), &json!({ "by": "user" })).await.unwrap();
        let new = made_during(&h, (&mut a, &mut b), how, &chat, "polymind.mcp.delete", json!({ "name": server })).await;
        for id in [&chat.1, &new.id] {
            assert_eq!(h.rules(id).await, Some(rules(std::slice::from_ref(&other))), "{how}");
        }
    }
    h.server.stop().await;
}

/// QA18 C 1, A 5: one of two grants of a server cannot be removed. The change is refused and everything is as it was.
#[tokio::test]
async fn a_server_change_that_is_refused_takes_no_approval_away() {
    let h = harness().await;
    let mut texts = vec![];
    for locale in ["en", "tr"] {
        let mut c = Client::open(&h, locale).await;
        h.add_server(&mut c, "srv").await;
        let (_, id) = c.chat(json!({ "projectId": "pr1" })).await;
        let tool = pm_mcp::tool_name("srv", "a");
        let rules = AutoApprove { mcp_tool_allowlist: vec![tool.clone()], ..AutoApprove::default() };
        h.engine.update_session(&id, |s| s.auto_approve = Some(rules.clone())).await.unwrap();
        h.engine.update_config(EngineConfig { auto_approve: rules.clone(), ..h.engine.config() });
        let role = json!({ "r": { "id": "r", "name": "R", "autoApprove": rules, "tools": [] } });
        h.store.kv_set("access/roles", &role).await.unwrap();
        for key in ["a|Mcp|", "b|Mcp|"] {
            let grant = SessionGrant { session_id: id.clone(), grant_key: key.into(), tool: tool.clone(), approval_id: None, created_at: 1 };
            h.store.put_session_grant(&grant).await.unwrap();
        }
        let grants = h.store.list_session_grants().await.unwrap();

        *h.store.stuck.lock().unwrap() = Some("b|Mcp|");
        let r = c.request_raw("polymind.mcp.delete", json!({ "name": "srv" })).await;
        assert_eq!(r["error"]["details"]["code"], "approvals_not_removed", "{r}");
        texts.push(r["error"]["message"].clone());
        assert_eq!(h.rules(&id).await, Some(rules.clone()));
        assert_eq!(h.engine.config().auto_approve, rules);
        assert_eq!(h.store.kv_get("access/roles").await.unwrap(), Some(role));
        assert_eq!(h.store.list_session_grants().await.unwrap(), grants);

        *h.store.stuck.lock().unwrap() = None;
        c.request("polymind.mcp.delete", json!({ "name": "srv" })).await;
        assert_eq!(h.rules(&id).await, Some(AutoApprove::default()));
        assert_eq!(h.engine.config().auto_approve, AutoApprove::default());
        assert_eq!((h.store.list_session_grants().await.unwrap(), h.engine.session_grants(&id).await), (vec![], vec![]));
        assert_eq!(h.store.kv_get("access/roles").await.unwrap().unwrap()["r"]["autoApprove"]["mcpToolAllowlist"], json!([]));
    }
    assert_ne!(texts[0], texts[1], "both languages");
    h.server.stop().await;
}
