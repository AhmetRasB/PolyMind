//! Whole ways through the program that other tests only see a part of (S2-255): chats made by a real automation, channel and
//! webhook run, a catalog install, the review of a server whose secret cannot be read, and approvals against another change
//! at the same moment. Fake provider and tools; every address is on this computer and no program is started.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_gateway::{Gateway, HeadlessRunOutcome, HeadlessRunner, SessionReport};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

/// Calls the dangerous tool once, then ends.
struct FakeProvider(ProviderConfig);

#[async_trait::async_trait]
impl Provider for FakeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.0
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.0.default_models.clone())
    }
    async fn chat_stream(&self, req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        let done = req.tools.is_empty() || req.messages.last().is_some_and(|m| m.role == Role::Tool);
        let events: Vec<Result<StreamEvent, ProviderError>> = if done {
            vec![Ok(StreamEvent::TextDelta { text: "Done".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        } else {
            vec![
                Ok(StreamEvent::ToolCallStart { id: "call-1".into(), name: "fake_wipe".into() }),
                Ok(StreamEvent::ToolCallEnd { id: "call-1".into(), name: "fake_wipe".into(), arguments: json!({}) }),
                Ok(StreamEvent::Done { stop_reason: StopReason::ToolUse }),
            ]
        };
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider(cfg.clone()))
    }
}

/// Counts how often it ran.
struct Wipe(Arc<AtomicUsize>);

#[async_trait::async_trait]
impl Tool for Wipe {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: "fake_wipe".into(), description: "test tool".into(), input_schema: json!({ "type": "object" }) }
    }
    fn risk(&self, _input: &Value, _cwd: &Path) -> RiskLevel {
        RiskLevel::Dangerous
    }
    async fn call(&self, _input: Value, _ctx: &ToolContext) -> ToolOutput {
        self.0.fetch_add(1, Ordering::SeqCst);
        ToolOutput { content: "wiped".into(), ..Default::default() }
    }
}

/// Runs through the engine and reports its chat, like the runner of the desktop app.
struct EngineRunner(Arc<Engine>);

#[async_trait::async_trait]
impl HeadlessRunner for EngineRunner {
    async fn run(&self, prompt: &str, target: Option<RouteTarget>, agent: Option<&str>, cwd: Option<PathBuf>, session_id: Option<String>) -> PmResult<(String, String)> {
        self.0.run_headless(prompt, target, agent, cwd, session_id).await
    }
    async fn run_outcome_reporting(&self, prompt: &str, target: Option<RouteTarget>, agent: Option<&str>, cwd: Option<PathBuf>, session_id: Option<String>, policy: Option<AutoApprove>, on_session: SessionReport) -> PmResult<HeadlessRunOutcome> {
        let o = self.0.run_headless_outcome_reporting(prompt, target, agent, cwd, session_id, policy, on_session).await?;
        Ok(HeadlessRunOutcome { session_id: o.session_id, text: o.text, cancelled: o.cancelled })
    }
}

/// A keychain that can be locked: then nothing can be read.
#[derive(Default)]
struct Keychain {
    kept: MemorySecrets,
    locked: AtomicBool,
}

#[async_trait::async_trait]
impl SecretStore for Keychain {
    async fn get(&self, provider: &str, label: &str) -> Option<String> {
        if self.locked.load(Ordering::SeqCst) {
            return None;
        }
        self.kept.get(provider, label).await
    }
    async fn set(&self, provider: &str, label: &str, secret: &str) -> Result<(), String> {
        self.kept.set(provider, label, secret).await
    }
    async fn delete(&self, provider: &str, label: &str) -> Result<(), String> {
        self.kept.delete(provider, label).await
    }
}

struct Harness {
    server: UiServer,
    engine: Arc<Engine>,
    gateway: Arc<Gateway>,
    mcp: Arc<pm_mcp::McpManager>,
    store: Arc<SqliteStore>,
    port: u16,
    wiped: Arc<AtomicUsize>,
    dir: tempfile::TempDir,
}

async fn harness() -> Harness {
    harness_with(SqliteStore::open_in_memory().unwrap(), Arc::new(Keychain::default())).await
}

/// One project (`pr1`) and one agent (`ag1`, @zetabot).
async fn harness_with(store: Arc<SqliteStore>, keychain: Arc<Keychain>) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    store.upsert_project(&Project { id: "pr1".into(), name: "acme".into(), path: dir.path().to_path_buf(), created_at: 1, last_opened_at: None }).await.unwrap();
    let agent = json!({ "id": "ag1", "handle": "zetabot", "name": "Zeta", "target": RouteTarget::Auto { tags: vec![] } });
    store.upsert_agent(&serde_json::from_value(agent).unwrap()).await.unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let wiped = Arc::new(AtomicUsize::new(0));
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![Arc::new(Wipe(wiped.clone()))]));
    let cfg = EngineConfig {
        default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] },
        checkpoints_enabled: false,
        ..Default::default()
    };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::with_secrets(store.clone(), hub.event_sink(), keychain).await;
    let gateway = Gateway::new(router.clone(), store.clone(), Arc::new(MemorySecrets::new()), hub.event_sink(), Arc::new(EngineRunner(engine.clone())));
    gateway.init().await.unwrap();
    let deps = UiDeps { engine: engine.clone(), router, store: store.clone(), mcp: mcp.clone(), gateway: Some(gateway.clone()), tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let port = server.start().await.unwrap().port();
    Harness { server, engine, gateway, mcp, store, port, wiped, dir }
}

impl Harness {
    async fn chats(&self) -> HashSet<String> {
        self.store.list_sessions(None, true).await.unwrap().into_iter().map(|s| s.id).collect()
    }

    /// The chat that was not there `before`, once its run has answered.
    async fn new_chat(&self, before: &HashSet<String>) -> String {
        for _ in 0..1_000 {
            if let Some(id) = self.chats().await.difference(before).next() {
                if self.store.list_messages(id).await.unwrap().last().is_some_and(|m| m.role == Role::Assistant && m.text() == "Done") {
                    return id.clone();
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no run made a chat");
    }

    /// The rules of a chat once the role was put on it: that happens when the chat is announced.
    async fn rules_soon(&self, id: &str) -> AutoApprove {
        for _ in 0..1_000 {
            if let Some(r) = self.store.get_session(id).await.unwrap().unwrap().auto_approve {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no role was put on the chat");
    }

    async fn stop(self) {
        self.gateway.shutdown().await;
        self.server.stop().await;
    }
}

struct Client {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> Client {
        let mut req = format!("ws://127.0.0.1:{}/", h.port).into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        assert_eq!(c.read().await["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": "en", "auth": { "token": h.server.token() } })).await;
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

    /// Whether the dangerous tool asks when the user goes on in this chat. The request is denied.
    async fn asks(&mut self, id: &str) -> bool {
        let list = self.request("sessions.list", json!({ "limit": 500 })).await;
        let key = list["sessions"].as_array().unwrap().iter().find(|s| s["sessionId"] == id).unwrap_or_else(|| panic!("{id} not listed: {list}"))["key"].clone();
        self.events.clear();
        let run = format!("run-{}", self.next_id);
        self.request("chat.send", json!({ "sessionKey": key, "message": "wipe it", "idempotencyKey": run })).await;
        let mut asked = false;
        loop {
            let f = if let Some(e) = self.events.pop_front() { e } else { self.read().await };
            if f["event"].as_str().is_some_and(|e| e.ends_with("approval.requested")) {
                asked = true;
                self.request("approval.resolve", json!({ "id": f["payload"]["id"], "decision": "deny" })).await;
            }
            if f["event"] == "chat" && f["payload"]["runId"] == run.as_str() && matches!(f["payload"]["state"].as_str(), Some("final" | "error" | "aborted")) {
                assert_eq!(f["payload"]["state"], "final", "{f}");
                return asked;
            }
        }
    }
}

// ------------------------------------------------------------------ chats made by background runs

/// A Telegram Bot API on the loopback address: one direct message from sender 555, then silence.
async fn telegram() -> String {
    let polls = Arc::new(AtomicUsize::new(0));
    let answer = move |uri: axum::http::Uri| {
        let polls = polls.clone();
        async move {
            let result = match uri.path().rsplit('/').next().unwrap() {
                "getMe" => json!({ "id": 99, "username": "pm_test_bot" }),
                "getUpdates" if polls.fetch_add(1, Ordering::SeqCst) == 0 => {
                    json!([{ "update_id": 1, "message": { "text": "hello", "chat": { "id": 555, "type": "private" }, "from": { "id": 555, "username": "carol" } } }])
                }
                "getUpdates" => {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    json!([])
                }
                _ => json!({}),
            };
            axum::Json(json!({ "ok": true, "result": result }))
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, axum::Router::new().fallback(answer)).await });
    base
}

/// S2-255: a chat made by a scheduled run, a webhook automation, a Telegram message or a webhook channel has the role of its
/// agent or project. YOLO is on for every chat, so without the role the tool would run unasked when the user goes on there.
#[tokio::test]
async fn chats_of_real_background_runs_have_their_role() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "acknowledgeYolo": true, "patch": { "yolo": true } })).await;
    // a role with every tool, so that the dangerous one is there to ask
    let role = c.request("polymind.roles.save", json!({ "name": "Strict", "autoApprove": { "readProject": true } })).await["role"]["id"].clone();
    for (kind, target) in [("agent", "ag1"), ("project", "pr1")] {
        c.request("polymind.roles.assign", json!({ "roleId": role, "kind": kind, "target": target })).await;
    }
    let folder = h.dir.path().join("sub");
    std::fs::create_dir(&folder).unwrap();
    let gateway = h.gateway.start(GatewayConfig { enabled: true, port: 0, mcp_server: false, ..Default::default() }, None).await.unwrap().url.unwrap();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut made = vec![];

    // the schedule itself starts the run
    let before = h.chats().await;
    let at = (chrono::Utc::now() + chrono::Duration::milliseconds(1_000)).to_rfc3339();
    let job = json!({ "name": "nightly", "schedule": { "kind": "at", "at": at }, "sessionTarget": "isolated", "wakeMode": "now", "projectDir": folder, "payload": { "kind": "agentTurn", "message": "go" } });
    c.request("cron.add", job).await;
    made.push(("schedule, by folder", h.new_chat(&before).await));

    // a call of its webhook
    for (what, agent, cwd) in [("webhook automation, by agent", Some("ag1"), None), ("webhook automation, by folder", None, Some(folder.display().to_string()))] {
        let before = h.chats().await;
        let a = Automation {
            id: String::new(),
            name: what.into(),
            enabled: true,
            schedule: Schedule::Webhook,
            prompt: "go".into(),
            agent_profile_id: agent.map(Into::into),
            target: None,
            cwd,
            delivery: Delivery::None,
            active_hours: None,
            allow_silent: true,
            last_run_at: None,
            next_run_at: None,
            last_result: None,
            permissions: None,
            webhook_secret: None,
        };
        let a = h.gateway.save_automation(a).await.unwrap();
        let r = http.post(format!("{gateway}/hooks/{}?wait=1", a.id)).header("X-Polymind-Hook-Secret", a.webhook_secret.unwrap()).body("{}").send().await.unwrap();
        assert_eq!(r.status(), 200, "{what}");
        made.push((what, h.new_chat(&before).await));
    }

    // a message on a channel
    let before = h.chats().await;
    let bot = ChannelConfig {
        id: "bot".into(),
        kind: ChannelKind::Telegram,
        name: "Bot".into(),
        enabled: true,
        agent_profile_id: Some("ag1".into()),
        target: None,
        allow_from: vec!["555".into()],
        require_mention: true,
        settings: BTreeMap::from([("api_base".to_string(), telegram().await)]),
    };
    h.gateway.save_channel(bot, Some("fake".into())).await.unwrap();
    made.push(("Telegram", h.new_chat(&before).await));
    let before = h.chats().await;
    let hook = c.request("polymind.channels.save", json!({ "kind": "webhook", "name": "Hook", "enabled": true, "agentId": "ag1" })).await;
    let mut cfg = h.gateway.list_channels().await.into_iter().find(|s| hook["channel"]["id"] == s.config.id.as_str()).unwrap().config;
    (cfg.enabled, cfg.agent_profile_id) = (true, Some("ag1".into()));
    let url = format!("{gateway}/channels/webhook/{}", cfg.id);
    h.gateway.save_channel(cfg, None).await.unwrap();
    let r = http.post(url).header("X-Polymind-Hook-Secret", hook["generatedSecret"].as_str().unwrap()).body(json!({ "text": "hello" }).to_string()).send().await.unwrap();
    assert_eq!(r.status(), 200);
    made.push(("webhook channel", h.new_chat(&before).await));

    assert_eq!(h.wiped.load(Ordering::SeqCst), 0, "a run nobody watches never does something dangerous");
    for (what, id) in &made {
        assert_eq!(h.rules_soon(id).await, AutoApprove::default(), "{what}");
        assert!(c.asks(id).await, "{what}");
    }
    assert!(h.engine.config().auto_approve.yolo);
    h.stop().await;
}

// ------------------------------------------------------------------ tool servers

/// Polymind's own tools as an MCP server on `listener`.
async fn tool_server(listener: tokio::net::TcpListener) -> String {
    let router = Router::new(SqliteStore::open_in_memory().unwrap(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let app = axum::Router::new().nest_service("/mcp", pm_mcp::polymind_mcp_service(router));
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

/// S2-255: a catalog entry is reviewed, confirmed, saved, connected to, used and removed. It is the one entry whose address is
/// on this computer; every other one would start a program or go to the internet.
#[tokio::test]
async fn a_catalog_entry_is_installed_from_start_to_finish() {
    // The address is fixed in the catalog. When something else has it (a running Polymind), nothing is installed here.
    let Ok(listener) = tokio::net::TcpListener::bind("127.0.0.1:4141").await else {
        eprintln!("skipped: port 4141 is in use");
        return;
    };
    let url = tool_server(listener).await;
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let entry = |cat: Value| cat["entries"].as_array().unwrap().iter().find(|e| e["id"] == "polymind-self").unwrap().clone();
    assert_eq!(entry(c.request("polymind.mcp.catalog", json!({})).await)["installed"], false);

    let pv = c.request("polymind.mcp.installPreview", json!({ "catalogId": "polymind-self" })).await;
    assert_eq!((&pv["url"], &pv["runsProgram"], &pv["enabled"], &pv["replaces"]), (&json!(url), &json!(false), &json!(true), &json!(false)), "{pv}");
    let confirm = json!({ "catalogId": "polymind-self", "confirmed": true, "confirmedCommand": pv["commandLine"] });
    // another window has reviewed nothing
    let mut other = Client::open(&h).await;
    assert_eq!(other.request_raw("polymind.mcp.install", confirm.clone()).await["error"]["details"]["code"], "MCP_REVIEW_STALE");
    assert!(h.mcp.list().await.is_empty());

    let done = c.request("polymind.mcp.install", confirm).await["server"].clone();
    assert_eq!((&done["state"], &done["catalogId"], &done["autoApprove"]), (&json!("running"), &json!("polymind-self"), &json!([])), "{done}");
    assert!(!done["tools"].as_array().unwrap().is_empty(), "{done}");
    assert_eq!(ToolRegistry::list(&*h.mcp).len(), done["tools"].as_array().unwrap().len(), "agents are offered its tools");
    assert_eq!(entry(c.request("polymind.mcp.catalog", json!({})).await)["installed"], true);
    assert_eq!(c.request("polymind.mcp.installPreview", json!({ "catalogId": "polymind-self" })).await["replaces"], true);

    c.request("polymind.mcp.delete", json!({ "name": done["name"] })).await;
    assert!(ToolRegistry::list(&*h.mcp).is_empty());
    assert_eq!(entry(c.request("polymind.mcp.catalog", json!({})).await)["installed"], false);
    h.stop().await;
}

/// S2-255: the keychain is locked when the app starts, so the stored value of a server is not known. The review of an edit
/// says `@keychain` in its place, and saving the edit does not lose the value.
#[tokio::test]
async fn a_review_with_a_locked_keychain_shows_where_the_value_is() {
    let store = SqliteStore::open_in_memory().unwrap();
    let keychain = Arc::new(Keychain::default());
    let h = harness_with(store.clone(), keychain.clone()).await;
    let env = BTreeMap::from([("API_KEY".to_string(), "kept".to_string()), ("MODE".to_string(), "plain".to_string())]);
    let transport = |arg: &str, env: &BTreeMap<String, String>| McpTransport::Stdio { command: "definitely-not-installed".into(), args: vec![arg.into()], env: env.clone() };
    h.mcp.save(McpServerConfig { name: "s".into(), transport: transport("0", &env), enabled: false, auto_approve: vec![], timeout_secs: None, catalog_id: None }).await.unwrap();
    h.stop().await;

    keychain.locked.store(true, Ordering::SeqCst);
    let h = harness_with(store.clone(), keychain.clone()).await;
    let mut c = Client::open(&h).await;
    let edit = json!({ "name": "s", "args": ["1"] });
    let pv = c.request("polymind.mcp.updatePreview", edit.clone()).await;
    let shown: BTreeMap<&str, &str> = pv["env"].as_array().unwrap().iter().map(|r| (r["key"].as_str().unwrap(), r["value"].as_str().unwrap())).collect();
    assert_eq!(shown, BTreeMap::from([("API_KEY", "@keychain"), ("MODE", "plain")]), "{pv}");
    let mut confirm = edit;
    (confirm["confirmed"], confirm["confirmedCommand"]) = (json!(true), pv["commandLine"].clone());
    assert_eq!(c.request("polymind.mcp.update", confirm).await["changed"], true);
    h.stop().await;

    keychain.locked.store(false, Ordering::SeqCst);
    let h = harness_with(store, keychain).await;
    assert_eq!(h.mcp.list().await[0].config.transport, transport("1", &env), "the edit and the value are both there");
    h.stop().await;
}

/// S2-255: one window approves tools (or approves changed ones again) while another changes, switches or deletes the server.
/// Whichever comes first, nothing of either is lost and no approval is left for something else.
#[tokio::test]
async fn approvals_and_another_change_at_the_same_moment() {
    let h = harness().await;
    let (mut a, mut b) = (Client::open(&h).await, Client::open(&h).await);
    let url = tool_server(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap()).await;
    let nowhere = "http://127.0.0.1:9/other";
    let doc = json!({ "mcpServers": { "live": { "url": url } } }).to_string();
    for method in ["setAutoApprove", "approveChanged"] {
        for change in ["update", "delete", "document", "take away"] {
            for round in 0..12u64 {
                let what = format!("{method}, {change}, round {round}");
                a.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
                let live = a.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": [] })).await["servers"][0].clone();
                assert_eq!(live["state"], "running", "{what}: {live}");
                let tool = live["tools"][0]["name"].as_str().unwrap().to_string();
                let approve = json!({ "name": "live", "tools": [tool] });
                if method == "approveChanged" || change == "take away" {
                    a.request("polymind.mcp.setAutoApprove", approve.clone()).await;
                }
                let (other, params) = match change {
                    "update" => {
                        let mut edit = json!({ "name": "live", "url": nowhere });
                        let pv = b.request("polymind.mcp.updatePreview", edit.clone()).await;
                        (edit["confirmed"], edit["confirmedCommand"]) = (json!(true), pv["commandLine"].clone());
                        ("polymind.mcp.update", edit)
                    }
                    "delete" => ("polymind.mcp.delete", json!({ "name": "live" })),
                    "document" => ("config.patch", json!({ "raw": json!({ "mcp": { "servers": { "live": { "timeoutSecs": 77 } } } }).to_string() })),
                    _ => ("polymind.mcp.setAutoApprove", json!({ "name": "live", "tools": [] })),
                };
                let params_a = if method == "setAutoApprove" { approve } else { json!({ "name": "live" }) };
                let method_a = format!("polymind.mcp.{method}");
                // (now one, now the other is a little earlier)
                let wait = |on: bool| Duration::from_micros(if on { round * 150 } else { 0 });
                let (ra, rb) = tokio::join!(
                    async {
                        tokio::time::sleep(wait(round % 2 == 0)).await;
                        a.request_raw(&method_a, params_a).await
                    },
                    async {
                        tokio::time::sleep(wait(round % 2 == 1)).await;
                        b.request_raw(other, params).await
                    }
                );
                let what = format!("{what}: {ra} {rb}");
                let now = h.mcp.list().await.into_iter().find(|s| s.config.name == "live").map(|s| s.config);
                let approved = now.as_ref().map(|s| s.auto_approve.clone()).unwrap_or_default();
                match change {
                    "delete" => assert!(rb["ok"] == true && now.is_none(), "{what}"),
                    "update" if rb["ok"] == true => {
                        assert!(matches!(&now.unwrap().transport, McpTransport::StreamableHttp { url, .. } if url == nowhere), "{what}");
                        assert!(approved.is_empty(), "the approval was for the old address. {what}");
                    }
                    "update" => {
                        // the review was about a server without the approval
                        assert_eq!(rb["error"]["details"]["code"], "MCP_REVIEW_STALE", "{what}");
                        assert_eq!((ra["ok"] == true, &approved), (true, &vec![tool.clone()]), "{what}");
                    }
                    "document" => {
                        assert!(ra["ok"] == true && rb["ok"] == true, "{what}");
                        assert_eq!((now.unwrap().timeout_secs, &approved), (Some(77), &vec![tool.clone()]), "{what}");
                    }
                    _ => {
                        assert!(ra["ok"] == true && rb["ok"] == true, "{what}");
                        // approving the changed tools again never puts one back on the list
                        assert!(approved.is_empty() || (method == "setAutoApprove" && approved == [tool.clone()]), "{what}");
                    }
                }
                // the engine runs without asking exactly what the server's list has
                let names: Vec<String> = approved.iter().map(|t| pm_mcp::tool_name("live", t)).collect();
                assert_eq!(h.engine.config().extra_auto_approved, names, "{what}");
                b.request_raw("polymind.mcp.delete", json!({ "name": "live" })).await;
            }
        }
    }
    h.stop().await;
}
