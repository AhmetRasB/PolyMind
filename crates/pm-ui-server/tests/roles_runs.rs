//! The role of a chat at the moment something runs in it, over the real WebSocket protocol: queued messages, the action items
//! of a meeting, a retry, the Main chat of an agent, a sub-agent and a team member. Also the approved tools of a role, and how long a change of the
//! roles takes with thousands of chats (`#[ignore]`). Fake provider and tools, no network beyond the loopback address.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

/// Calls one tool, then ends: the dangerous one for a message with "wipe" in it, else the one that edits. "delegate to
/// <agent>" has that agent edit instead, after the dangerous tool when "wipe" is there as well.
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
        let called = req.messages.iter().rev().take_while(|m| m.role != Role::User).filter(|m| m.role == Role::Tool).count();
        let asked = req.messages.iter().rev().find(|m| m.role == Role::User).map(|m| m.text()).unwrap_or_default();
        let mut calls = vec![];
        if asked.contains("wipe") {
            calls.push(("fake_wipe", json!({})));
        }
        if let Some((_, agent)) = asked.split_once("delegate to ") {
            calls.push(("spawn_agent", json!({ "task": "edit it", "agent": agent })));
        }
        if calls.is_empty() {
            calls.push(("fake_edit", json!({})));
        }
        let done = req.tools.is_empty() || called >= calls.len();
        let (name, arguments) = calls[called.min(calls.len() - 1)].clone();
        let id = format!("call-{called}");
        let events: Vec<Result<StreamEvent, ProviderError>> = if done {
            vec![Ok(StreamEvent::TextDelta { text: "Done".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        } else {
            vec![
                Ok(StreamEvent::ToolCallStart { id: id.clone(), name: name.into() }),
                Ok(StreamEvent::ToolCallEnd { id, name: name.into(), arguments }),
                Ok(StreamEvent::Done { stop_reason: StopReason::ToolUse }),
            ]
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

/// Counts how often it ran.
struct FakeTool(&'static str, RiskLevel, Arc<AtomicUsize>);

#[async_trait::async_trait]
impl Tool for FakeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: self.0.into(), description: "test tool".into(), input_schema: json!({ "type": "object" }) }
    }
    fn risk(&self, _input: &Value, _cwd: &Path) -> RiskLevel {
        self.1
    }
    async fn call(&self, _input: Value, _ctx: &ToolContext) -> ToolOutput {
        self.2.fetch_add(1, Ordering::SeqCst);
        ToolOutput { content: "ok".into(), ..Default::default() }
    }
}

/// The database, with reads that can be made to fail.
struct Shaky {
    db: Arc<SqliteStore>,
    /// What fails (`projects`, or a key), and how many reads of it still work before.
    broken: Mutex<Option<(&'static str, usize)>>,
    failed: AtomicUsize,
}

impl Shaky {
    fn read(&self, what: &str) -> PmResult<()> {
        let mut broken = self.broken.lock().unwrap();
        match broken.as_mut().filter(|(w, _)| *w == what) {
            Some((_, 0)) => {
                self.failed.fetch_add(1, Ordering::SeqCst);
                Err(PmError::Other("the database cannot be read".into()))
            }
            Some((_, left)) => {
                *left -= 1;
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn fail(&self, what: &'static str, after: usize) {
        self.failed.store(0, Ordering::SeqCst);
        *self.broken.lock().unwrap() = Some((what, after));
    }

    /// Reads work again. Returns how many failed.
    fn repair(&self) -> usize {
        *self.broken.lock().unwrap() = None;
        self.failed.load(Ordering::SeqCst)
    }
}

macro_rules! pass_on {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $out:ty;)*) => {
        #[async_trait::async_trait]
        impl Store for Shaky {
            async fn list_projects(&self) -> PmResult<Vec<Project>> {
                self.read("projects")?;
                self.db.list_projects().await
            }
            async fn kv_get(&self, key: &str) -> PmResult<Option<Value>> {
                self.read(key)?;
                self.db.kv_get(key).await
            }
            $(async fn $name(&self, $($arg: $ty),*) -> PmResult<$out> {
                self.db.$name($($arg),*).await
            })*
        }
    };
}

pass_on! {
    upsert_project(p: &Project) -> ();
    delete_project(id: &str) -> ();
    list_sessions(project_id: Option<&str>, include_archived: bool) -> Vec<SessionMeta>;
    get_session(id: &str) -> Option<SessionMeta>;
    upsert_session(s: &SessionMeta) -> ();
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
    delete_session_grant(session_id: &str, grant_key: &str) -> bool;
}

struct Harness {
    server: UiServer,
    url: String,
    token: String,
    port: u16,
    store: Arc<Shaky>,
    engine: Arc<Engine>,
    /// How often a tool ran.
    ran: Arc<AtomicUsize>,
    dir: tempfile::TempDir,
}

/// Two agents (`ag1` @zetabot, `ag2` @etabot) and no project. The database is a file.
async fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Shaky { db: SqliteStore::open(&dir.path().join("test.db")).unwrap(), broken: Mutex::new(None), failed: AtomicUsize::new(0) });
    for (id, handle) in [("ag1", "zetabot"), ("ag2", "etabot")] {
        let agent = json!({ "id": id, "handle": handle, "name": handle, "target": RouteTarget::Auto { tags: vec![] } });
        store.upsert_agent(&serde_json::from_value(agent).unwrap()).await.unwrap();
    }
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let ran = Arc::new(AtomicUsize::new(0));
    let tools: Arc<dyn ToolRegistry> =
        Arc::new(StaticTools(vec![Arc::new(FakeTool("fake_wipe", RiskLevel::Dangerous, ran.clone())), Arc::new(FakeTool("fake_edit", RiskLevel::Write, ran.clone()))]));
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
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), server, store, engine, ran, dir }
}

impl Harness {
    fn ran(&self) -> usize {
        self.ran.load(Ordering::SeqCst)
    }

    /// `<root>/<path>`, made when it is not there.
    fn folder(&self, path: &str) -> PathBuf {
        let dir = std::fs::canonicalize(self.dir.path()).unwrap().join(path);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn rules(&self, id: &str) -> Option<AutoApprove> {
        self.store.get_session(id).await.unwrap().unwrap().auto_approve
    }

    async fn texts(&self, id: &str) -> Vec<String> {
        self.store.list_messages(id).await.unwrap().iter().map(|m| m.text()).collect()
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

    async fn event(&mut self) -> Value {
        match self.events.pop_front() {
            Some(e) => e,
            None => self.read().await,
        }
    }

    async fn chat(&mut self, params: Value) -> (String, String) {
        let r = self.request("sessions.create", params).await;
        (r["key"].as_str().unwrap().to_string(), r["sessionId"].as_str().unwrap().to_string())
    }

    async fn register(&mut self, path: &Path) -> String {
        self.request("projects.register", json!({ "path": path })).await["id"].as_str().unwrap().to_string()
    }

    async fn assign(&mut self, role: &str, kind: &str, target: &str) -> Value {
        self.request("polymind.roles.assign", json!({ "roleId": role, "kind": kind, "target": target })).await
    }

    async fn yolo(&mut self) {
        self.request("polymind.autoApprove.set", json!({ "scope": "global", "acknowledgeYolo": true, "patch": { "yolo": true } })).await;
    }

    async fn send(&mut self, key: &str, message: &str, run: &str) {
        self.request("chat.send", json!({ "sessionKey": key, "message": message, "idempotencyKey": run })).await;
    }

    /// The next question for an approval.
    async fn question(&mut self) -> Value {
        loop {
            let f = self.event().await;
            if f["event"].as_str().is_some_and(|e| e.ends_with("approval.requested")) {
                return f["payload"]["id"].clone();
            }
        }
    }

    async fn deny(&mut self, question: Value) {
        self.request("approval.resolve", json!({ "id": question, "decision": "deny" })).await;
    }

    /// Follows a run to its end and denies what it asks for: how often it asked, and its last frame.
    async fn end_of(&mut self, run: &str) -> (usize, Value) {
        // a question may be announced under two event names
        let mut asked: Vec<Value> = vec![];
        loop {
            let f = self.event().await;
            if f["event"].as_str().is_some_and(|e| e.ends_with("approval.requested")) && !asked.contains(&f["payload"]["id"]) {
                asked.push(f["payload"]["id"].clone());
                self.deny(f["payload"]["id"].clone()).await;
            }
            if f["event"] == "chat" && f["payload"]["runId"] == run && matches!(f["payload"]["state"].as_str(), Some("final" | "error" | "aborted")) {
                return (asked.len(), f["payload"].clone());
            }
        }
    }
}

#[cfg(unix)]
fn point(link: &Path, to: &Path) {
    let _ = std::fs::remove_file(link);
    std::os::unix::fs::symlink(to, link).unwrap();
}

/// A meeting with one open action item.
async fn meeting(c: &mut Client) -> String {
    let made = c.request("polymind.meetings.create", json!({ "title": "Sync", "transcript": "Ayse: Can will send the deck." })).await;
    let id = made["meeting"]["id"].as_str().unwrap().to_string();
    c.request("polymind.meetings.update", json!({ "id": id, "summary": { "overview": "x", "actionItems": [{ "text": "Send the deck" }] } })).await;
    id
}

/// S2-273: a queued message, the action items of a meeting and a retry have the role the chat has when they run. The link of
/// the chat led to a project where edits run unasked, and leads to a read-only one by then.
#[cfg(unix)]
#[tokio::test]
async fn whatever_runs_has_the_role_of_that_moment() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    c.yolo().await;
    let (strict, loose, link) = (h.folder("strict"), h.folder("loose"), h.folder("links").join("l"));
    let (s, l) = (c.register(&strict).await, c.register(&loose).await);
    c.assign("read-only", "project", &s).await;
    c.assign("coder", "project", &l).await;
    let meeting = meeting(&mut c).await;
    point(&link, &loose);
    let (key, id) = c.chat(json!({ "cwd": link })).await;

    // in the loose project a queued edit runs unasked, in the strict one it asks
    for (n, (to, asks)) in [(&loose, 0), (&strict, 1)].into_iter().enumerate() {
        point(&link, &loose);
        let before = h.ran();
        c.send(&key, "wipe it", &format!("first-{n}")).await;
        let question = c.question().await;
        c.send(&key, "edit it", &format!("queued-{n}")).await;
        let waiting = h.texts(&id).await.iter().filter(|t| *t == "edit it").count();
        assert_eq!(waiting, n, "it waits");
        point(&link, to);
        c.deny(question).await;
        assert_eq!(c.end_of(&format!("first-{n}")).await.1["state"], "final");
        assert_eq!(c.end_of(&format!("queued-{n}")).await.0, asks, "queued, {to:?}");
        assert_eq!(h.ran() - before, 1 - asks);
    }
    for (to, asks) in [(&loose, 0), (&strict, 1)] {
        point(&link, to);
        let before = h.ran();
        let sent = c.request("polymind.meetings.sendActionItems", json!({ "id": meeting, "sessionKey": key })).await;
        assert_eq!(c.end_of(sent["runId"].as_str().unwrap()).await.0, asks, "action items, {to:?}");
        assert_eq!(h.ran() - before, 1 - asks);
    }
    let last = h.store.list_messages(&id).await.unwrap().into_iter().rfind(|m| m.role == Role::User).unwrap().id;
    for (n, (to, asks)) in [(&loose, 0), (&strict, 1)].into_iter().enumerate() {
        point(&link, to);
        let before = h.ran();
        let msgs = h.store.list_messages(&id).await.unwrap();
        let after = msgs.len() - 1 - msgs.iter().position(|m| m.id == last).unwrap();
        let retry = json!({ "sessionKey": key, "idempotencyKey": format!("retry-{n}"), "retryMessageId": last, "retryRemoves": after });
        let run = c.request("chat.send", retry).await["runId"].as_str().unwrap().to_string();
        assert_eq!(c.end_of(&run).await.0, asks, "retry, {to:?}");
        assert_eq!(h.ran() - before, 1 - asks);
    }
    h.server.stop().await;
}

/// S2-273: when the role of a chat cannot be found out, nothing runs there and nothing is removed from it.
#[tokio::test]
async fn nothing_runs_when_the_role_cannot_be_found_out() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    c.yolo().await;
    let project = c.register(&h.folder("p")).await;
    c.assign("read-only", "project", &project).await;
    let meeting = meeting(&mut c).await;
    let (key, id) = c.chat(json!({ "projectId": project })).await;
    let had = h.rules(&id).await;
    assert_eq!(had, Some(AutoApprove::default()));
    for (n, what) in ["projects", "access/roles", "access/role-assign"].into_iter().enumerate() {
        // queued
        let (first, queued) = (format!("first-{n}"), format!("queued-{n}"));
        c.send(&key, "wipe it", &first).await;
        let question = c.question().await;
        c.send(&key, "never sent", &queued).await;
        h.store.fail(what, 0);
        c.deny(question).await;
        let (asked, end) = c.end_of(&queued).await;
        assert_eq!((asked, &end["state"]), (0, &json!("error")), "{what}: {end}");
        assert!(h.store.repair() > 0, "{what}");
        let before = h.texts(&id).await;
        assert!(!before.contains(&"never sent".to_string()), "{what}");

        // action items, a message, and a retry whose first or second look at the role fails
        h.store.fail(what, 0);
        assert_eq!(c.request_raw("polymind.meetings.sendActionItems", json!({ "id": meeting, "sessionKey": key })).await["ok"], false, "{what}");
        assert_eq!(c.request_raw("chat.send", json!({ "sessionKey": key, "message": "never sent", "idempotencyKey": format!("send-{n}") })).await["ok"], false, "{what}");
        let msgs = h.store.list_messages(&id).await.unwrap();
        let at = msgs.iter().position(|m| m.role == Role::User).unwrap();
        for after in [0, 1] {
            h.store.repair();
            h.store.fail(what, after);
            let retry = json!({ "sessionKey": key, "idempotencyKey": format!("retry-{n}-{after}"), "retryMessageId": msgs[at].id, "retryRemoves": msgs.len() - at - 1 });
            assert_eq!(c.request_raw("chat.send", retry).await["ok"], false, "{what} {after}");
            assert!(h.store.repair() > 0);
        }
        assert_eq!(h.texts(&id).await, before, "{what}: nothing was added or removed");
        assert_eq!((h.ran(), h.rules(&id).await), (0, had.clone()), "{what}");
        // a change of the roles is not stored over what could not be read
        h.store.fail(what, 0);
        let save = c.request_raw("polymind.roles.save", json!({ "name": "New", "autoApprove": {} })).await;
        assert_eq!(save["ok"], false, "{what}: {save}");
        h.store.repair();
    }
    // it works again
    c.send(&key, "edit it", "again").await;
    assert_eq!(c.end_of("again").await.0, 1);
    h.server.stop().await;
}

/// S2-247: the Main chat of an agent has the agent's role when it is made, and its first message asks.
#[tokio::test]
async fn the_main_chat_of_an_agent_is_made_with_its_role() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    c.yolo().await;
    // a role with the rules of the read-only one and every tool, so that there is one to ask for
    let role = c.request("polymind.roles.save", json!({ "name": "Strict", "autoApprove": { "readProject": true } })).await["role"]["id"].as_str().unwrap().to_string();
    let main_of = |agent: &'static str| {
        let store = h.store.clone();
        async move { store.list_sessions(None, true).await.unwrap().into_iter().find(|s| s.agent_profile_id.as_deref() == Some(agent)) }
    };
    for agent in ["ag1", "ag2"] {
        c.assign(&role, "agent", agent).await;
        assert!(main_of(agent).await.is_none());
    }
    // looked at: made without a run
    c.request("chat.history", json!({ "sessionKey": "agent:zetabot:main" })).await;
    assert_eq!(main_of("ag1").await.unwrap().auto_approve, Some(AutoApprove::default()));
    // made by its first message
    c.send("agent:etabot:main", "edit it", "first").await;
    assert_eq!(c.end_of("first").await.0, 1);
    assert_eq!((h.ran(), main_of("ag2").await.unwrap().auto_approve), (0, Some(AutoApprove::default())));
    h.server.stop().await;
}

/// S2-248: a sub-agent and a team member have the role of their agent in their very first run, also when the chat above
/// them runs every edit unasked.
#[tokio::test]
async fn a_sub_agent_has_the_role_of_its_agent_from_its_first_run() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    c.yolo().await;
    let role = c.request("polymind.roles.save", json!({ "name": "Strict", "autoApprove": { "readProject": true } })).await["role"]["id"].as_str().unwrap().to_string();
    c.assign(&role, "agent", "ag1").await;
    // ag2 has no role: its edit runs, so the edit of ag1 is really tried
    for (n, (message, asks)) in [("delegate to zetabot", 1), ("/team @zetabot : edit it", 1), ("delegate to etabot", 0), ("/team @etabot : edit it", 0)].into_iter().enumerate() {
        let (key, id) = c.chat(json!({})).await;
        let before = h.ran();
        c.send(&key, message, &format!("run-{n}")).await;
        let (asked, end) = c.end_of(&format!("run-{n}")).await;
        assert_eq!((asked, &end["state"]), (asks, &json!("final")), "{message}: {end}");
        assert_eq!(h.ran() - before, 1 - asks, "{message}");
        let child = h.store.child_sessions(&id).await.unwrap().remove(0);
        assert_eq!(child.auto_approve, (asks == 1).then(AutoApprove::default), "{message}");
    }
    h.server.stop().await;
}

/// S2-248: when the role of a sub-agent cannot be found out it does not run: its chat is not made, or it does nothing there.
#[tokio::test]
async fn a_sub_agent_does_not_run_when_its_role_cannot_be_found_out() {
    // the reads fail from the making of its chat on, or from after that
    for working in [0, 1] {
        let h = harness().await;
        let mut c = Client::open(&h, "en").await;
        // the chat above runs edits unasked and asks for the dangerous tool; the sub-agent starts with a copy of these rules
        let project = c.register(&h.folder("p")).await;
        c.assign("coder", "project", &project).await;
        let (key, id) = c.chat(json!({ "projectId": project })).await;
        c.send(&key, "wipe it, then delegate to zetabot", "run").await;
        let question = c.question().await;
        // from here on, in the middle of the run of the chat above it
        h.store.fail("access/roles", working);
        c.deny(question).await;
        let (asked, end) = c.end_of("run").await;
        assert_eq!((asked, &end["state"]), (0, &json!("final")), "{end}");
        assert!(h.store.repair() > 0);
        assert_eq!(h.ran(), 0);
        let children = h.store.child_sessions(&id).await.unwrap();
        assert!(children.len() <= working, "{children:?}");
        for child in children {
            assert_eq!(h.texts(&child.id).await, ["edit it"], "it has its task and did nothing");
        }
        h.server.stop().await;
    }
}

/// A fork or sub-chat whose rules cannot be checked is not made: it would keep a copy that follows no role.
#[tokio::test]
async fn a_chat_whose_rules_cannot_be_checked_is_not_made_from_another() {
    let h = harness().await;
    let project = h.folder("p");
    for (locale, text) in [("en", "The new chat was not made"), ("tr", "sohbet oluşturulmadı")] {
        let mut c = Client::open(&h, locale).await;
        let project = c.register(&project).await;
        c.assign("full", "project", &project).await;
        let (key, id) = c.chat(json!({ "projectId": project })).await;
        h.store.append_message(&id, &Message::user_text("question")).await.unwrap();
        for fork in [true, false] {
            h.store.fail("access/roles", 0);
            let r = c.request_raw("sessions.create", json!({ "parentSessionKey": key, "fork": fork })).await;
            assert!(h.store.repair() > 0);
            assert!(r["error"]["message"].as_str().is_some_and(|m| m.contains(text)), "{r}");
            assert!(h.store.child_sessions(&id).await.unwrap().is_empty());
        }
        c.chat(json!({ "parentSessionKey": key, "fork": true })).await;
        assert_eq!(h.store.child_sessions(&id).await.unwrap().len(), 1);
    }
    h.server.stop().await;
}

/// S2-285: a plugin is uninstalled with its servers, but their tool approvals cannot be removed: the servers stay, and the
/// answer says why in the language of the window.
#[tokio::test]
async fn servers_whose_approvals_cannot_be_removed_stay_and_are_named() {
    let h = harness().await;
    h.engine.set_home_dir(Some(h.dir.path().to_path_buf()));
    let mut texts = vec![];
    for locale in ["en", "tr-TR"] {
        let mut c = Client::open(&h, locale).await;
        let (plugin, server) = (format!("pack-{}", texts.len()), format!("srv-{}", texts.len()));
        let dir = h.folder(&format!(".polymind/plugins/{plugin}"));
        std::fs::create_dir_all(dir.join(".claude-plugin")).unwrap();
        std::fs::write(dir.join(".claude-plugin/plugin.json"), json!({ "name": plugin }).to_string()).unwrap();
        let servers = json!({ "mcpServers": { &server: { "command": "definitely-not-installed", "disabled": true } } });
        std::fs::write(dir.join(".mcp.json"), servers.to_string()).unwrap();
        c.request("polymind.skills.mcpPreview", json!({ "plugin": plugin })).await;
        let import = json!({ "plugin": plugin, "names": [server], "confirmed": true, "confirmedCommands": ["definitely-not-installed"] });
        assert_eq!(c.request("polymind.skills.mcpImport", import).await["servers"][0]["name"], server.as_str());

        h.store.fail("access/roles", 0);
        let r = c.request("polymind.skills.uninstall", json!({ "name": plugin, "removeServers": true })).await;
        assert!(h.store.repair() > 0);
        assert_eq!((&r["mcpServersLeft"], &r["mcpServersRemoved"]), (&json!([server]), &json!([])), "{r}");
        assert_eq!(r["notices"].as_array().unwrap().len(), 1, "{r}");
        let notice = &r["notices"][0];
        assert_eq!((&notice["code"], &notice["servers"]), (&json!("approvals_not_removed"), &json!([server])), "{r}");
        texts.push(notice["message"].as_str().unwrap().replace(&server, ""));
        let list = c.request("polymind.mcp.list", json!({})).await;
        assert!(list["servers"].as_array().unwrap().iter().any(|s| s["name"] == server.as_str()), "{list}");
    }
    assert!(texts[0].starts_with("These servers were not removed") && texts[1].starts_with("Araç onayları"), "{texts:?}");
    h.server.stop().await;
}

/// S2-287: a chat elsewhere, opened in a project by its id, whose folder is a link into another project by now.
#[cfg(unix)]
#[tokio::test]
async fn the_link_of_the_project_a_chat_was_opened_in_is_followed() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    c.yolo().await;
    let (outer, inner, plain, elsewhere) = (h.folder("o"), h.folder("o/in"), h.folder("p"), h.folder("e"));
    let (o, p) = (c.register(&outer).await, c.register(&plain).await);
    c.assign("read-only", "project", &o).await;
    let (key, id) = c.chat(json!({ "projectId": p, "cwd": elsewhere })).await;
    assert_eq!(h.rules(&id).await, None);
    std::fs::remove_dir(&plain).unwrap();
    point(&plain, &inner);
    c.send(&key, "edit it", "linked").await;
    assert_eq!(c.end_of("linked").await.0, 1);
    assert_eq!((h.ran(), h.rules(&id).await), (0, Some(AutoApprove::default())));
    h.server.stop().await;
}

/// A real MCP server on the loopback address (Polymind's own tools over HTTP); returns its address.
async fn tool_server() -> String {
    let store = SqliteStore::open_in_memory().unwrap();
    let router = Router::new(store, Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, pm_mcp::polymind_mcp_service(router)).await });
    url
}

/// S2-284: a role approves no tool that nobody has seen, as the global list does. A name it has may stay, also in a copy.
#[tokio::test]
async fn a_role_takes_no_tool_that_no_server_lists() {
    let h = harness().await;
    let mut en = Client::open(&h, "en").await;
    let mut tr = Client::open(&h, "tr").await;
    let doc = json!({ "mcpServers": { "live": { "url": tool_server().await } } }).to_string();
    en.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
    let live = en.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": [] })).await;
    let tools: Vec<String> = live["servers"][0]["tools"].as_array().unwrap().iter().map(|t| pm_mcp::tool_name("live", t["name"].as_str().unwrap())).collect();
    let role = |id: Option<&str>, name: &str, list: &[&str]| {
        let mut r = json!({ "name": name, "autoApprove": { "readProject": true, "mcpToolAllowlist": list } });
        if let Some(id) = id {
            r["id"] = json!(id);
        }
        r
    };
    let ghost = "mcp__ghost__nobody_saw";
    let mut texts = vec![];
    for c in [&mut en, &mut tr] {
        let r = c.request_raw("polymind.roles.save", role(None, "Mine", &[&tools[0], ghost])).await;
        assert_eq!(r["error"]["details"]["code"], "MCP_UNKNOWN_TOOL", "{r}");
        texts.push(r["error"]["message"].clone());
    }
    assert_ne!(texts[0], texts[1], "both languages");
    let saved = en.request("polymind.roles.save", role(None, "Mine", &[&tools[0]])).await;
    assert_eq!(saved["role"]["autoApprove"]["mcpToolAllowlist"], json!([tools[0]]));

    // the server is off and lists nothing: what the role has stays, also in a copy; nothing is added
    en.request("polymind.mcp.setEnabled", json!({ "name": "live", "enabled": false })).await;
    let kept = en.request("polymind.roles.save", role(Some("mine"), "Renamed", &[&tools[0]])).await;
    assert_eq!(kept["role"]["autoApprove"]["mcpToolAllowlist"], json!([tools[0]]));
    let copy = en.request("polymind.roles.save", role(None, "Copy", &[&tools[0]])).await;
    assert_eq!(copy["role"]["autoApprove"]["mcpToolAllowlist"], json!([tools[0]]));
    for bad in [role(Some("mine"), "Again", &[&tools[0], ghost]), role(None, "New", &[&tools[1]])] {
        let r = en.request_raw("polymind.roles.save", bad).await;
        assert_eq!(r["error"]["details"]["code"], "MCP_UNKNOWN_TOOL", "{r}");
    }
    let roles = en.request("polymind.roles.list", json!({})).await["roles"].clone();
    let own: Vec<&Value> = roles.as_array().unwrap().iter().filter(|r| r["builtin"] == false).collect();
    assert_eq!(own.iter().map(|r| r["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Copy", "Renamed"], "a refused role is not saved");
    h.server.stop().await;
}

/// S2-274: how long the changes of roles and projects take with 5,000 chats in 500 folders, and how long a message sent
/// meanwhile waits. `cargo test --release -p pm-ui-server --test roles_runs -- --ignored --nocapture`. A folder that is
/// missing can be measured, a drive that answers slowly cannot.
#[ignore = "a measurement"]
#[tokio::test(flavor = "multi_thread")]
async fn measure_role_changes_with_thousands_of_chats() {
    const CHATS: usize = 5000;
    const FOLDERS: usize = 500;
    for missing in [false, true] {
        let h = harness().await;
        let mut c = Client::open(&h, "en").await;
        let mut other = Client::open(&h, "en").await;
        let (root, side) = (h.folder("all"), h.folder("side"));
        let all = c.register(&root).await;
        let beside = c.register(&side).await;
        let (key, id) = c.chat(json!({ "cwd": side })).await;
        let like = h.store.get_session(&id).await.unwrap().unwrap();
        for n in 0..CHATS {
            let at = root.join(format!("a{}/b/c{}", n % 20, n % FOLDERS));
            if !missing && n < FOLDERS {
                std::fs::create_dir_all(&at).unwrap();
            }
            h.store.upsert_session(&SessionMeta { id: format!("{n:032x}"), cwd: Some(at), ..like.clone() }).await.unwrap();
        }
        println!("{CHATS} chats, {FOLDERS} folders, {}", if missing { "all missing" } else { "on a local disk" });
        let project = |id: &str| json!({ "kind": "project", "target": id });
        let with = |role: &str, id: &str| json!({ "roleId": role, "kind": "project", "target": id });
        let inner = h.folder("all/a1");
        let steps = [
            ("put a role on (every chat)", "polymind.roles.assign", with("read-only", &all)),
            ("another role (every chat)", "polymind.roles.assign", with("coder", &all)),
            ("a role that reaches one chat", "polymind.roles.assign", with("read-only", &beside)),
            ("register a project", "projects.register", json!({ "path": inner })),
            ("open it again", "projects.register", json!({ "path": inner })),
            ("take the role off (every chat)", "polymind.roles.unassign", project(&all)),
            ("put it on again (every chat)", "polymind.roles.assign", with("read-only", &all)),
            ("remove the project with the role", "projects.remove", json!({ "projectId": all })),
        ];
        for (n, (what, method, params)) in steps.into_iter().enumerate() {
            let sent = async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let at = Instant::now();
                other.send(&key, "/help", &format!("m-{n}")).await;
                at.elapsed()
            };
            let at = Instant::now();
            let change = async {
                let r = c.request(method, params).await;
                (at.elapsed(), r["sessionsUpdated"].clone())
            };
            let ((took, reached), waited) = tokio::join!(change, sent);
            println!("  {what}: {took:.2?} (chats: {reached}), a message sent meanwhile: {waited:.2?}");
        }
        h.server.stop().await;
    }
}
