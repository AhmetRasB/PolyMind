//! `polymind.access/roles/apps/labs/infra/portals/workers.*` over the real WebSocket protocol, with a real local
//! API gateway (port picked by the test), an in-memory keychain and no network.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_gateway::{Gateway, HeadlessRunner};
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

struct NoRunner;
#[async_trait::async_trait]
impl HeadlessRunner for NoRunner {
    async fn run(&self, _p: &str, _t: Option<RouteTarget>, _a: Option<&str>, _c: Option<PathBuf>, _s: Option<String>) -> PmResult<(String, String)> {
        Ok(("s".into(), "ok".into()))
    }
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    store: Arc<SqliteStore>,
    engine: Arc<Engine>,
    dir: tempfile::TempDir,
}

async fn harness() -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let secrets = Arc::new(MemorySecrets::new());
    let router = Router::new(store.clone(), secrets.clone(), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: true, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let gateway = Gateway::new(router.clone(), store.clone(), secrets, hub.event_sink(), Arc::new(NoRunner));
    let dir = tempfile::tempdir().unwrap();
    let deps = UiDeps { engine: engine.clone(), router, store: store.clone(), mcp, gateway: Some(gateway), tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, data_dir: Some(dir.path().to_path_buf()), ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, store, engine, dir }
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

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn agent(id: &str, handle: &str, tools: &[&str]) -> AgentProfile {
    AgentProfile {
        id: id.into(),
        handle: handle.into(),
        name: handle.into(),
        description: String::new(),
        target: RouteTarget::Auto { tags: vec!["free".into()] },
        system_prompt: String::new(),
        tools: tools.iter().map(|s| s.to_string()).collect(),
        mcp_servers: vec![],
        color: None,
        icon: None,
        builtin: false,
    }
}

#[tokio::test]
async fn methods_are_advertised() {
    let h = harness().await;
    let (_c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in [
        "polymind.access.get", "polymind.access.token.reveal", "polymind.access.api.set", "polymind.access.api.keys.create", "polymind.access.api.keys.remove",
        "polymind.roles.list", "polymind.roles.save", "polymind.roles.delete", "polymind.roles.assign", "polymind.roles.unassign", "polymind.apps.list",
        "polymind.labs.list", "polymind.labs.set", "polymind.labs.reset", "polymind.infra.status", "polymind.portals.sources", "polymind.portals.list",
        "polymind.portals.export", "polymind.portals.read", "polymind.portals.delete", "polymind.workers.list", "polymind.workers.stop",
    ] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
}

#[tokio::test]
async fn access_masks_the_token_and_manages_the_local_api() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let a = c.request("polymind.access.get", json!({})).await;
    let text = a.to_string();
    assert!(!text.contains(&h.token), "the token must never be in the overview");
    assert_eq!(a["ui"]["tokenPersistent"], true);
    assert_eq!(a["ui"]["port"], h.port);
    assert!(a["ui"]["tokenMasked"].as_str().unwrap().contains('…'));
    assert!(a["origins"]["builtin"].as_array().unwrap().iter().any(|o| o == &json!(format!("http://127.0.0.1:{}", h.port))));
    // The test's own connection is the one open window (the module's own event receiver is not counted).
    assert_eq!(a["ui"]["windows"], 1);
    assert_eq!(a["api"]["available"], true);
    assert_eq!(a["api"]["enabled"], false);
    assert_eq!(c.request("polymind.access.token.reveal", json!({})).await["token"], h.token);

    // non-loopback hosts and silly ports are refused
    let r = c.request_raw("polymind.access.api.set", json!({ "host": "0.0.0.0" })).await;
    assert_eq!(r["ok"], false);
    assert_eq!(c.request_raw("polymind.access.api.set", json!({ "port": 80 })).await["ok"], false);

    let port = free_port();
    let on = c.request("polymind.access.api.set", json!({ "enabled": true, "port": port })).await;
    assert_eq!(on["api"]["running"], true, "{on}");
    assert_eq!(on["api"]["port"], port);
    assert!(on["api"]["endpoints"].as_array().unwrap().iter().any(|e| e["path"] == "/mcp"));
    let health = reqwest::get(format!("http://127.0.0.1:{port}/health")).await.unwrap();
    assert!(health.status().is_success());

    // keys: shown once, masked afterwards, removable by id
    let made = c.request("polymind.access.api.keys.create", json!({})).await;
    let key = made["key"].as_str().unwrap().to_string();
    assert!(key.starts_with("pm-") && key.len() > 40);
    let listed = c.request("polymind.access.get", json!({})).await;
    assert!(!listed.to_string().contains(&key));
    let entry = &listed["api"]["keys"][0];
    assert_ne!(entry["masked"], json!(key));
    let client = reqwest::Client::new();
    let denied = client.get(format!("http://127.0.0.1:{port}/v1/models")).send().await.unwrap();
    assert_eq!(denied.status().as_u16(), 401, "with a key set, the API needs it");
    let allowed = client.get(format!("http://127.0.0.1:{port}/v1/models")).bearer_auth(&key).send().await.unwrap();
    assert!(allowed.status().is_success());
    let gone = c.request("polymind.access.api.keys.remove", json!({ "id": entry["id"] })).await;
    assert_eq!(gone["api"]["keys"], json!([]));
    assert_eq!(c.request_raw("polymind.access.api.keys.remove", json!({ "id": "nope" })).await["ok"], false);

    let off = c.request("polymind.access.api.set", json!({ "enabled": false })).await;
    assert_eq!(off["api"]["running"], false);
}

#[tokio::test]
async fn roles_apply_to_agents_projects_and_the_global_default() {
    let h = harness().await;
    h.store.upsert_agent(&agent("ag1", "zetabot", &["grep"])).await.unwrap();
    h.store.upsert_project(&Project { id: "pr1".into(), name: "acme".into(), path: h.dir.path().to_path_buf(), created_at: 1, last_opened_at: None }).await.unwrap();
    let (mut c, _) = Client::open(&h).await;

    let l = c.request("polymind.roles.list", json!({})).await;
    let ids: Vec<&str> = l["roles"].as_array().unwrap().iter().filter_map(|r| r["id"].as_str()).collect();
    assert_eq!(ids, vec!["read-only", "coder", "full"]);
    assert!(l["agents"].as_array().unwrap().iter().any(|a| a["id"] == "ag1" && a["roleId"].is_null()));

    // built-ins are fixed; custom roles never carry YOLO
    assert_eq!(c.request_raw("polymind.roles.delete", json!({ "id": "coder" })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.roles.save", json!({ "id": "coder", "name": "x", "autoApprove": {} })).await["ok"], false);
    let mut aa = serde_json::to_value(AutoApprove::default()).unwrap();
    aa["editProject"] = json!(true);
    let saved = c.request("polymind.roles.save", json!({ "name": "Reviewer bot", "description": "x", "autoApprove": aa, "tools": ["read_file", "grep"] })).await;
    let role_id = saved["role"]["id"].as_str().unwrap().to_string();
    // A partial matrix is fine: what is not mentioned stays off.
    let partial = c.request("polymind.roles.save", json!({ "name": "Partial", "autoApprove": { "readAll": true }, "tools": ["grep"] })).await;
    assert_eq!(partial["role"]["autoApprove"]["readAll"], true);
    assert_eq!(partial["role"]["autoApprove"]["editProject"], false);
    c.request("polymind.roles.delete", json!({ "id": "partial" })).await;
    assert_eq!(role_id, "reviewer-bot");
    assert_eq!(saved["role"]["autoApprove"]["yolo"], false);
    assert_eq!(c.request_raw("polymind.roles.save", json!({ "name": "reviewer BOT", "autoApprove": aa })).await["ok"], false, "names are unique");

    // the shared name rule, and no setting of a wrong type: a tool list that is not a list meant "every tool"
    for hidden in ["\u{200C}", "\u{3164}", "\u{34F}", "\u{E0041}", "\u{2060}", "\u{2800}", "\u{202E}"] {
        for name in [hidden.to_string(), format!("Rev{hidden}iew")] {
            let r = c.request_raw("polymind.roles.save", json!({ "name": name, "autoApprove": aa })).await;
            assert_eq!(r["error"]["details"]["code"], "name_hidden_chars", "{name:?}: {r}");
        }
    }
    for (bad, code) in [
        (json!({ "name": "\u{301}" }), "name_hidden_chars"),
        (json!({ "name": "x".repeat(61) }), "name_too_long"),
        (json!({ "name": " " }), "name_required"),
        (json!({ "name": "R", "tools": "grep" }), "wrong_type"),
        (json!({ "name": "R", "tools": ["grep", 5] }), "wrong_type"),
        (json!({ "name": "R", "tools": ["\u{301}"] }), "ROLE_BAD_TOOLS"),
        (json!({ "name": "R", "autoApprove": "all" }), "wrong_type"),
        (json!({ "name": "R", "autoApprove": { "network": "yes" } }), "wrong_type"),
        (json!({ "name": "R", "autoApprove": { "yolo": true } }), "ROLE_NO_YOLO"),
        (json!({ "name": "R", "autoApprove": { "yolo": "true" } }), "wrong_type"),
        (json!({ "name": "R", "id": 5 }), "wrong_type"),
        (json!({ "name": "R", "autoApprove": { "editproject": true } }), "unknown_field"),
        (json!({ "name": "R", "tool": ["grep"] }), "unknown_field"),
        (json!({ "name": "R", "description": "a\u{202E}b" }), "ROLE_BAD_DESCRIPTION"),
    ] {
        let r = c.request_raw("polymind.roles.save", bad.clone()).await;
        assert_eq!(r["error"]["details"]["code"], code, "{bad}: {r}");
    }
    assert_eq!(c.request("polymind.roles.list", json!({})).await["roles"].as_array().unwrap().len(), 4, "nothing was saved");

    // an agent with an existing session
    let s1 = c.request("sessions.create", json!({ "agentId": "zetabot", "label": "old" })).await;
    let a = c.request("polymind.roles.assign", json!({ "roleId": "read-only", "kind": "agent", "target": "ag1" })).await;
    assert_eq!(a["sessionsUpdated"], 1);
    let prof = h.store.list_agents().await.unwrap().into_iter().find(|p| p.id == "ag1").unwrap();
    assert_eq!(prof.tools, vec!["read_file", "list_dir", "glob", "grep", "todo_write"]);
    let sid = s1["sessionId"].as_str().unwrap();
    let meta = h.store.get_session(sid).await.unwrap().unwrap();
    assert_eq!(meta.auto_approve.as_ref().map(|a| (a.read_project, a.edit_project, a.execute_safe)), Some((true, false, false)));

    // a session made after the assignment picks the policy up on its own
    let s2 = c.request("sessions.create", json!({ "agentId": "zetabot", "label": "new" })).await;
    let sid2 = s2["sessionId"].as_str().unwrap().to_string();
    let mut got = None;
    for _ in 0..50 {
        let m = h.store.get_session(&sid2).await.unwrap().unwrap();
        if m.auto_approve.is_some() {
            got = m.auto_approve;
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert_eq!(got.map(|a| a.edit_project), Some(false), "new sessions of the agent follow its role");

    // swapping the role changes the tools and the sessions; removing it gives everything back
    c.request("polymind.roles.assign", json!({ "roleId": "coder", "kind": "agent", "target": "ag1" })).await;
    let prof = h.store.list_agents().await.unwrap().into_iter().find(|p| p.id == "ag1").unwrap();
    assert!(prof.tools.iter().any(|t| t == "edit_file"));
    assert!(h.store.get_session(sid).await.unwrap().unwrap().auto_approve.unwrap().edit_project);
    c.request("polymind.roles.unassign", json!({ "kind": "agent", "target": "ag1" })).await;
    let prof = h.store.list_agents().await.unwrap().into_iter().find(|p| p.id == "ag1").unwrap();
    assert_eq!(prof.tools, vec!["grep"], "the tool list from before any role comes back");
    assert!(h.store.get_session(sid).await.unwrap().unwrap().auto_approve.is_none());

    // project role
    let ps = c.request("sessions.create", json!({ "projectId": "pr1", "label": "p" })).await;
    let r = c.request("polymind.roles.assign", json!({ "roleId": "reviewer-bot", "kind": "project", "target": "pr1" })).await;
    assert_eq!(r["sessionsUpdated"], 1);
    let pm = h.store.get_session(ps["sessionId"].as_str().unwrap()).await.unwrap().unwrap();
    assert!(pm.auto_approve.as_ref().unwrap().edit_project);
    // editing the role re-applies it
    let mut aa2 = aa.clone();
    aa2["editProject"] = json!(false);
    c.request("polymind.roles.save", json!({ "id": "reviewer-bot", "name": "Reviewer bot", "autoApprove": aa2, "tools": ["read_file"] })).await;
    let pm = h.store.get_session(ps["sessionId"].as_str().unwrap()).await.unwrap().unwrap();
    assert!(!pm.auto_approve.as_ref().unwrap().edit_project);
    // deleting a role detaches it first
    c.request("polymind.roles.delete", json!({ "id": "reviewer-bot" })).await;
    assert!(h.store.get_session(ps["sessionId"].as_str().unwrap()).await.unwrap().unwrap().auto_approve.is_none());

    // global default
    let before = h.engine.config().auto_approve;
    c.request("polymind.roles.assign", json!({ "roleId": "full", "kind": "global" })).await;
    assert!(h.engine.config().auto_approve.network && !h.engine.config().auto_approve.yolo);
    let l = c.request("polymind.roles.list", json!({})).await;
    assert_eq!(l["globalRoleId"], "full");
    c.request("polymind.roles.unassign", json!({ "kind": "global" })).await;
    assert_eq!(h.engine.config().auto_approve, before);
    assert_eq!(c.request_raw("polymind.roles.assign", json!({ "roleId": "nope", "kind": "global" })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.roles.assign", json!({ "roleId": "full", "kind": "agent", "target": "ghost" })).await["ok"], false);
}

#[tokio::test]
async fn labs_really_change_the_engine() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let l = c.request("polymind.labs.list", json!({})).await;
    let ids: Vec<&str> = l["flags"].as_array().unwrap().iter().filter_map(|f| f["id"].as_str()).collect();
    assert_eq!(ids, vec!["checkpoints", "maxTurns", "tokenSaver", "toolCompaction", "terse", "historyCompaction"]);
    assert!(h.engine.config().checkpoints_enabled);

    let l = c.request("polymind.labs.set", json!({ "id": "checkpoints", "value": false })).await;
    assert!(!h.engine.config().checkpoints_enabled);
    let f = l["flags"].as_array().unwrap().iter().find(|f| f["id"] == "checkpoints").unwrap();
    assert_eq!((f["value"].clone(), f["changed"].clone()), (json!(false), json!(true)));

    c.request("polymind.labs.set", json!({ "id": "maxTurns", "value": 120 })).await;
    assert_eq!(h.engine.config().max_turns, 120);
    assert_eq!(c.request_raw("polymind.labs.set", json!({ "id": "maxTurns", "value": 7 })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.labs.set", json!({ "id": "terse", "value": "shouting" })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.labs.set", json!({ "id": "nope", "value": true })).await["ok"], false);

    assert!(h.engine.compaction_report().is_none());
    c.request("polymind.labs.set", json!({ "id": "terse", "value": "full" })).await;
    assert!(h.engine.compaction_report().is_some(), "choosing a token saver mode turns it on");
    let l = c.request("polymind.labs.set", json!({ "id": "tokenSaver", "value": false })).await;
    assert!(h.engine.compaction_report().is_none());
    assert_eq!(l["flags"].as_array().unwrap().iter().find(|f| f["id"] == "tokenSaver").unwrap()["value"], false);

    c.request("polymind.labs.reset", json!({})).await;
    assert!(h.engine.config().checkpoints_enabled);
    assert_eq!(h.engine.config().max_turns, 60);
    // what was saved is what the settings page sees
    let settings = h.store.kv_get("app/settings").await.unwrap().unwrap();
    assert_eq!(settings["checkpointsEnabled"], true);
}

#[tokio::test]
async fn apps_and_infrastructure_report_real_state() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let apps = c.request("polymind.apps.list", json!({})).await;
    let items = apps["items"].as_array().unwrap();
    assert!(items.iter().any(|i| i["kind"] == "api" && i["state"] == "off" && i["route"] == "access"), "{apps}");
    assert!(items.iter().any(|i| i["kind"] == "runtime"));
    assert!(items.iter().all(|i| i["name"].is_string() && i["route"].is_string() && i["state"].is_string()));

    let infra = c.request("polymind.infra.status", json!({})).await;
    let checks = infra["checks"].as_array().unwrap();
    let by = |id: &str| checks.iter().find(|c| c["id"] == id).unwrap_or_else(|| panic!("{id} missing: {infra}")).clone();
    assert_eq!(by("db")["status"], "ok");
    assert_eq!(by("db")["writable"], true);
    assert!(by("db")["sessions"].is_u64());
    for id in ["git", "node", "npx", "uv", "docker", "keychain", "uiServer", "ollama", "lmstudio", "knowledge", "checkpoints"] {
        by(id);
    }
    assert!(["ok", "warn", "error"].contains(&infra["overall"].as_str().unwrap()));
    // read-only probes: no secret anywhere
    assert!(!infra.to_string().contains(&h.token));
}

#[tokio::test]
async fn portals_export_sessions_as_safe_standalone_files() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let created = c.request("sessions.create", json!({ "label": "Tax <b>notes</b>" })).await;
    let sid = created["sessionId"].as_str().unwrap().to_string();
    h.store.append_message(&sid, &Message::user_text("hello <script>alert(1)</script>")).await.unwrap();
    h.store.append_message(&sid, &Message::assistant_text("# Answer\n\n- one **bold**\n\n```\n<img src=x onerror=1>\n```")).await.unwrap();

    let src = c.request("polymind.portals.sources", json!({})).await;
    assert!(src["sessions"].as_array().unwrap().iter().any(|s| s["id"] == json!(sid)));
    assert_eq!(c.request("polymind.portals.list", json!({})).await["files"], json!([]));

    let e = c.request("polymind.portals.export", json!({ "kind": "session", "id": sid, "format": "html" })).await;
    let name = e["name"].as_str().unwrap().to_string();
    assert!(name.starts_with("session-tax-b-notes-b-") && name.ends_with(".html"), "{name}");
    let on_disk = std::fs::read_to_string(h.dir.path().join("exports").join(&name)).unwrap();
    assert!(!on_disk.contains("<script") && !on_disk.contains("<img") && !on_disk.contains("<b>notes"), "{on_disk}");
    assert!(on_disk.contains("&lt;script&gt;alert(1)&lt;/script&gt;") && on_disk.contains("<h1>Answer</h1>") && on_disk.contains("<strong>bold</strong>"));
    assert!(on_disk.contains("default-src 'none'"));

    let m = c.request("polymind.portals.export", json!({ "kind": "session", "id": sid, "format": "md" })).await;
    let md = c.request("polymind.portals.read", json!({ "name": m["name"] })).await;
    assert!(md["content"].as_str().unwrap().contains("## You") && md["content"].as_str().unwrap().contains("## Assistant"));

    let l = c.request("polymind.portals.list", json!({})).await;
    assert_eq!(l["files"].as_array().unwrap().len(), 2);
    assert!(l["files"].as_array().unwrap().iter().all(|f| f["kind"] == "session" && f["sizeBytes"].as_u64().unwrap() > 0));

    for bad in ["../x.md", "a/b.html", "x.txt", ".."] {
        assert_eq!(c.request_raw("polymind.portals.read", json!({ "name": bad })).await["ok"], false, "{bad}");
        assert_eq!(c.request_raw("polymind.portals.delete", json!({ "name": bad })).await["ok"], false, "{bad}");
    }
    assert_eq!(c.request_raw("polymind.portals.export", json!({ "kind": "session", "id": "nope" })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.portals.export", json!({ "kind": "session", "id": sid, "format": "pdf" })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.portals.export", json!({ "kind": "council", "fileName": "../x.md" })).await["ok"], false);

    c.request("polymind.portals.delete", json!({ "name": name })).await;
    assert_eq!(c.request("polymind.portals.list", json!({})).await["files"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn workers_list_and_refuse_unknown_runs() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let l = c.request("polymind.workers.list", json!({})).await;
    assert_eq!(l["running"], json!([]));
    assert_eq!(l["automations"], json!([]));
    assert!(l["recent"].is_array());
    assert_eq!(c.request_raw("polymind.workers.stop", json!({ "kind": "run", "id": "nope" })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.workers.stop", json!({ "kind": "council", "id": "nope-nope" })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.workers.stop", json!({ "kind": "vm", "id": "x" })).await["ok"], false);
}
