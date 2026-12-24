//! Adapter tests for the coding-agent methods (`polymind_coding`): real UiServer + Engine + Router (fake provider,
//! in-memory SQLite, fake checkpointer) driven over the OpenClaw WebSocket protocol.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiExtras, UiPermissionGate, UiServer, FolderPicker};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

// ---------------------------------------------------------------- fakes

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
        let text = format!("answer from {}", req.model);
        Ok(Box::pin(futures::stream::iter(vec![
            Ok(StreamEvent::TextDelta { text }),
            Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn }),
        ])))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone() })
    }
}

#[derive(Default)]
struct FakeCheckpointer {
    restored: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Checkpointer for FakeCheckpointer {
    async fn snapshot(&self, _root: &std::path::Path, _s: &str, _m: &str, _l: Option<String>) -> PmResult<Option<Checkpoint>> {
        Ok(None)
    }
    async fn diff(&self, _root: &std::path::Path, cp: &Checkpoint) -> PmResult<CheckpointDiff> {
        Ok(CheckpointDiff {
            files: vec![
                FileDiff {
                    path: "src/a.txt".into(),
                    status: FileChangeStatus::Modified,
                    diff: format!("--- a/src/a.txt\n+++ b/src/a.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+three ({})\n", cp.commit),
                },
                FileDiff { path: "new.txt".into(), status: FileChangeStatus::Added, diff: "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+hello\n".into() },
            ],
        })
    }
    async fn restore(&self, _root: &std::path::Path, cp: &Checkpoint) -> PmResult<()> {
        self.restored.lock().unwrap().push(cp.id.clone());
        Ok(())
    }
}

struct Harness {
    server: UiServer,
    url: String,
    token: String,
    port: u16,
    store: Arc<SqliteStore>,
    engine: Arc<Engine>,
    cps: Arc<FakeCheckpointer>,
    dir: tempfile::TempDir,
}

async fn harness() -> Harness {
    harness_with(None).await
}

async fn harness_with(folder_picker: Option<Arc<dyn FolderPicker>>) -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cps = Arc::new(FakeCheckpointer::default());
    let cfg = EngineConfig {
        default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] },
        checkpoints_enabled: true,
        aliases: vec![ModelAlias { handle: "claude".into(), target: RouteTarget::Model { model: "ovh/gpt-oss-20b".parse().unwrap(), fallbacks: vec![] } }],
        ..Default::default()
    };
    let engine = Engine::new(
        EngineDeps {
            router: router.clone(),
            tools: tools.clone(),
            store: store.clone(),
            checkpointer: Some(cps.clone() as Arc<dyn Checkpointer>),
            permission: gate.clone(),
            events: hub.event_sink(),
        },
        cfg,
    );
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let extras = UiExtras { checkpointer: Some(cps.clone() as Arc<dyn Checkpointer>), folder_picker, ..Default::default() };
    let deps = UiDeps { engine: engine.clone(), router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness {
        url: format!("ws://127.0.0.1:{}/", addr.port()),
        token: server.token().to_string(),
        port: addr.port(),
        server,
        store,
        engine,
        cps,
        dir: tempfile::tempdir().unwrap(),
    }
}

// ---------------------------------------------------------------- client

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    next_id: u64,
    hello: Value,
}

impl Client {
    async fn open(h: &Harness) -> Client {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, next_id: 0, hello: Value::Null };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        c.hello = c
            .request(
                "connect",
                json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } }),
            )
            .await;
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

    async fn error_of(&mut self, method: &str, params: Value) -> String {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], false, "{method} should have failed: {r}");
        r["error"]["message"].as_str().unwrap_or_default().to_string()
    }
}

/// New session inside a real folder; returns its key.
async fn new_session(c: &mut Client, h: &Harness) -> (String, SessionMeta) {
    let cwd = h.dir.path().display().to_string();
    let r = c.request("sessions.create", json!({ "label": "coding", "cwd": cwd })).await;
    let key = r["key"].as_str().unwrap().to_string();
    let id = r["sessionId"].as_str().unwrap().to_string();
    let meta = h.store.get_session(&id).await.unwrap().unwrap();
    (key, meta)
}

fn cp(session: &SessionMeta, n: i64, message_id: &str) -> Checkpoint {
    Checkpoint {
        id: format!("cp{n}"),
        session_id: session.id.clone(),
        message_id: message_id.to_string(),
        commit: format!("deadbeef{n}"),
        created_at: 1000 + n,
        files_changed: 2,
        label: Some("write_file".into()),
    }
}

// ----------------------------------------------------------------- tests

#[tokio::test]
async fn methods_are_advertised() {
    let h = harness().await;
    let c = Client::open(&h).await;
    let methods: Vec<&str> = c.hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in [
        "polymind.projects.pickFolder",
        "polymind.mode.set",
        "polymind.autoApprove.set",
        "polymind.checkpoints.restore",
        "polymind.compare.start",
        "fs.listDir",
        "sessions.fork",
        "users.mentionable",
    ] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    h.server.stop().await;
}

struct FakePicker(std::sync::Mutex<Vec<Result<Option<std::path::PathBuf>, String>>>);

#[async_trait::async_trait]
impl FolderPicker for FakePicker {
    async fn pick_folder(&self) -> Result<Option<std::path::PathBuf>, String> {
        self.0.lock().unwrap().remove(0)
    }
}

#[tokio::test]
async fn pick_folder_uses_the_host_dialog() {
    let picker = Arc::new(FakePicker(std::sync::Mutex::new(vec![Ok(Some("/tmp/proj".into())), Ok(None), Err("boom".into())])));
    let h = harness_with(Some(picker)).await;
    let mut c = Client::open(&h).await;
    assert_eq!(c.request("polymind.projects.pickFolder", json!({})).await, json!({ "path": "/tmp/proj" }));
    assert_eq!(c.request("polymind.projects.pickFolder", json!({})).await, json!({ "cancelled": true }));
    // A dialog failure is an error, not a silent "unsupported".
    let err = c.error_of("polymind.projects.pickFolder", json!({})).await;
    assert!(err.contains("boom"), "{err}");
    h.server.stop().await;
}

#[tokio::test]
async fn projects_pick_folder_recent_and_list_dir() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    assert_eq!(c.request("polymind.projects.pickFolder", json!({})).await, json!({ "unsupported": true }));

    let root = h.dir.path();
    std::fs::create_dir_all(root.join("alpha")).unwrap();
    std::fs::create_dir_all(root.join(".hidden")).unwrap();
    std::fs::write(root.join("file.txt"), "x").unwrap();
    let listing = c.request("fs.listDir", json!({ "path": root.display().to_string() })).await;
    let names: Vec<&str> = listing["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec![".hidden", "alpha"], "directories only, sorted");
    assert_eq!(listing["entries"][0]["hidden"], true);
    assert!(listing["parent"].is_string() && listing["home"].is_string());
    let err = c.error_of("fs.listDir", json!({ "path": root.join("file.txt").display().to_string() })).await;
    assert!(err.contains("ENOTDIR"), "{err}");
    let err = c.error_of("fs.listDir", json!({ "path": root.join("missing").display().to_string() })).await;
    assert!(err.contains("cannot open folder"), "{err}");
    // no path = home folder
    assert!(c.request("fs.listDir", json!({})).await["entries"].is_array());

    // registering a folder makes it a recent project and sessions created with projectId inherit its cwd
    let project = c.request("projects.register", json!({ "path": root.join("alpha").display().to_string() })).await;
    let recent = c.request("polymind.projects.recent", json!({})).await;
    assert_eq!(recent["folders"][0]["projectId"], project["id"]);
    assert_eq!(recent["folders"][0]["exists"], true);
    let created = c.request("sessions.create", json!({ "label": "in project", "projectId": project["id"] })).await;
    assert_eq!(created["entry"]["workspaceDir"], project["repoRoot"]);
    h.server.stop().await;
}

#[tokio::test]
async fn plan_act_mode_and_plan_model() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, meta) = new_session(&mut c, &h).await;

    let got = c.request("polymind.mode.get", json!({ "sessionKey": key })).await;
    assert_eq!(got["mode"], "act");
    assert!(got["planModel"].is_null());

    let set = c.request("polymind.mode.set", json!({ "sessionKey": key, "mode": "plan", "planModel": "@claude" })).await;
    assert_eq!(set["mode"], "plan");
    assert_eq!(set["planModel"], "ovh/gpt-oss-20b");
    let stored = h.store.get_session(&meta.id).await.unwrap().unwrap();
    assert_eq!(stored.mode, AgentMode::Plan);
    assert!(stored.plan_target.is_some());
    // the stock permission chip shows Plan as read-only
    let row = c.request("sessions.describe", json!({ "key": key })).await;
    assert_eq!(row["session"]["permissionMode"], "read-only");

    let back = c.request("polymind.mode.set", json!({ "sessionKey": key, "mode": "act", "planModel": null })).await;
    assert_eq!(back["mode"], "act");
    assert!(back["planModel"].is_null());

    assert!(c.error_of("polymind.mode.set", json!({ "sessionKey": key, "mode": "yolo" })).await.contains("invalid mode"));
    assert!(c.error_of("polymind.mode.set", json!({ "sessionKey": key, "planModel": "nope" })).await.contains("unknown model"));
    h.server.stop().await;
}

#[tokio::test]
async fn auto_approve_global_session_and_yolo_guard() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, meta) = new_session(&mut c, &h).await;

    let got = c.request("polymind.autoApprove.get", json!({})).await;
    assert_eq!(got["scope"], "global");
    assert_eq!(got["safeDefaults"]["network"], false, "safe defaults never auto-approve network");
    assert_eq!(got["safeDefaults"]["editProject"], false);

    // global: persisted into the engine config
    let set = c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "editProject": true, "executeSafe": true } })).await;
    assert_eq!(set["global"]["editProject"], true);
    assert!(h.engine.config().auto_approve.edit_project && h.engine.config().auto_approve.execute_safe);

    // YOLO needs an explicit acknowledgement
    let err = c.error_of("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "yolo": true } })).await;
    assert!(err.contains("acknowledgeYolo"), "{err}");
    assert!(!h.engine.config().auto_approve.yolo);
    let ok = c.request("polymind.autoApprove.set", json!({ "scope": "global", "acknowledgeYolo": true, "patch": { "yolo": true } })).await;
    assert_eq!(ok["global"]["yolo"], true);

    // session override starts from the global value, leaves global alone and can be reset
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "yolo": false } })).await;
    let s = c.request("polymind.autoApprove.set", json!({ "sessionKey": key, "patch": { "browser": true } })).await;
    assert_eq!(s["scope"], "session");
    assert_eq!(s["session"]["browser"], true);
    assert_eq!(s["session"]["editProject"], true, "inherits the global value it overrides");
    assert_eq!(s["effective"]["browser"], true);
    assert!(!h.engine.config().auto_approve.browser);
    assert!(h.store.get_session(&meta.id).await.unwrap().unwrap().auto_approve.is_some());
    let got = c.request("polymind.autoApprove.get", json!({ "sessionKey": key })).await;
    assert_eq!(got["effective"]["browser"], true);
    let reset = c.request("polymind.autoApprove.set", json!({ "sessionKey": key, "reset": true })).await;
    assert!(reset["session"].is_null());
    assert_eq!(reset["effective"]["browser"], false);

    // validation
    assert!(c.error_of("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "everything": true } })).await.contains("unknown auto-approve setting"));
    assert!(c.error_of("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "network": "yes" } })).await.contains("boolean"));
    // global reset goes back to the safe defaults
    let r = c.request("polymind.autoApprove.set", json!({ "scope": "global", "reset": true })).await;
    assert_eq!(r["global"]["editProject"], false);
    assert_eq!(r["global"]["network"], false);
    h.server.stop().await;
}

/// qa11 B 1: the mode chosen for a chat is stored and wins over the global rules, also when it is the stricter one.
#[tokio::test]
async fn a_permission_mode_chosen_for_a_chat_wins_over_global_yolo() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, meta) = new_session(&mut c, &h).await;
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "acknowledgeYolo": true, "patch": { "yolo": true, "mcp": true } })).await;
    c.request("polymind.autoApprove.set", json!({ "sessionKey": key, "patch": { "yolo": false } })).await;
    for mode in ["guarded", "read-only", "workspace", "full", "guarded"] {
        let r = c.request("sessions.patch", json!({ "key": key, "permissionMode": mode })).await;
        assert_eq!(r["entry"]["permissionMode"], mode, "{r}");
        let got = c.request("polymind.autoApprove.get", json!({ "sessionKey": key })).await;
        assert_eq!(got["session"], got["effective"], "the chat has rules of its own: {got}");
        assert_eq!(got["effective"]["yolo"], mode == "full", "{mode}: {got}");
        assert_eq!(got["effective"]["mcp"], false, "{mode}: {got}");
        assert_eq!(got["global"]["yolo"], true);
    }
    // a value that is no mode is refused with a code and changes nothing; null in a patch goes back to the global rules
    for bad in [json!(""), json!(" "), json!(5), json!({ "mode": "full" }), json!("yolo")] {
        for (method, p) in [("sessions.patch", json!({ "key": key, "permissionMode": bad })), ("sessions.create", json!({ "permissionMode": bad }))] {
            let r = c.request_raw(method, p).await;
            assert_eq!(r["error"]["details"]["code"], "bad_permission_mode", "{method} {bad}: {r}");
        }
    }
    assert!(h.store.get_session(&meta.id).await.unwrap().unwrap().auto_approve.is_some());
    c.request("sessions.patch", json!({ "key": key, "permissionMode": null })).await;
    assert!(h.store.get_session(&meta.id).await.unwrap().unwrap().auto_approve.is_none(), "null takes the chat's own rules off");
    h.server.stop().await;
}

/// qa11 B 2: a chat named by a blank or by a value that is no text does not turn a chat setting into a global one.
#[tokio::test]
async fn a_bad_session_key_never_changes_every_chat() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, _) = new_session(&mut c, &h).await;
    let before = h.engine.config().auto_approve;
    for bad in [json!(""), json!(" "), json!(5), json!({}), json!([]), json!(true), json!(null)] {
        for field in ["sessionKey", "key"] {
            for p in [json!({ "patch": { "browser": true } }), json!({ "patch": { "yolo": true }, "acknowledgeYolo": true }), json!({ "reset": true })] {
                let mut p = p;
                p[field] = bad.clone();
                let r = c.request_raw("polymind.autoApprove.set", p).await;
                assert_eq!(r["error"]["details"]["code"], "bad_session_key", "{field} {bad}: {r}");
            }
            let r = c.request_raw("polymind.autoApprove.get", json!({ field: bad })).await;
            assert_eq!(r["error"]["details"]["code"], "bad_session_key", "{field} {bad}: {r}");
        }
        c.error_of("polymind.autoApprove.set", json!({ "scope": "session", "sessionKey": bad, "patch": { "browser": true } })).await;
    }
    for bad in [json!(""), json!(5), json!("everything")] {
        let r = c.request_raw("polymind.autoApprove.set", json!({ "scope": bad, "patch": { "browser": true } })).await;
        assert_eq!(r["error"]["details"]["code"], "bad_scope", "{bad}: {r}");
    }
    assert_eq!(h.engine.config().auto_approve, before);
    // `key` names a chat as everywhere else
    let r = c.request("polymind.autoApprove.set", json!({ "key": key, "patch": { "browser": true } })).await;
    assert_eq!((&r["scope"], &r["global"]["browser"]), (&json!("session"), &json!(false)));
    // the panel sends the chat along when it changes the global rules
    let r = c.request("polymind.autoApprove.set", json!({ "scope": "global", "sessionKey": key, "patch": { "browser": true } })).await;
    assert_eq!((&r["scope"], &r["global"]["browser"]), (&json!("global"), &json!(true)));
    h.server.stop().await;
}

/// Two windows change different switches of one chat at the same moment: a YOLO switched off stays off.
#[tokio::test]
async fn settings_of_one_chat_changed_from_two_windows_are_all_kept() {
    let h = harness().await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open(&h).await;
    let (key, meta) = new_session(&mut a, &h).await;
    for i in 0..15 {
        a.request("polymind.autoApprove.set", json!({ "sessionKey": key, "acknowledgeYolo": true, "patch": { "yolo": true, "browser": false } })).await;
        let target = format!("fake/plan-{i}");
        let engine = h.engine.clone();
        let id = meta.id.clone();
        tokio::join!(
            a.request("polymind.autoApprove.set", json!({ "sessionKey": key, "patch": { "yolo": false } })),
            b.request("polymind.autoApprove.set", json!({ "sessionKey": key, "patch": { "browser": true } })),
            async { engine.update_session(&id, |m| m.title = target.clone()).await.unwrap() },
        );
        let now = h.store.get_session(&meta.id).await.unwrap().unwrap();
        let aa = now.auto_approve.unwrap();
        assert_eq!((aa.yolo, aa.browser, now.title.as_str()), (false, true, target.as_str()), "round {i}");
    }
    // a refused patch changes nothing
    a.error_of("polymind.autoApprove.set", json!({ "sessionKey": key, "patch": { "browser": false, "everything": true } })).await;
    assert!(h.store.get_session(&meta.id).await.unwrap().unwrap().auto_approve.unwrap().browser);
    for bad in ["a\u{301}\u{202E}b", "\u{2800}", "x\u{3164}"] {
        a.error_of("polymind.autoApprove.set", json!({ "sessionKey": key, "patch": { "mcpToolAllowlist": [bad] } })).await;
    }
    h.server.stop().await;
}

#[tokio::test]
async fn forks_made_at_the_same_moment_get_their_own_numbers() {
    let h = harness().await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open(&h).await;
    let (key, meta) = new_session(&mut a, &h).await;
    let m = Message::assistant_text("answer");
    h.store.append_message(&meta.id, &m).await.unwrap();
    for _ in 0..5 {
        let p = json!({ "sessionKey": key, "entryId": m.id });
        tokio::join!(a.request("sessions.fork", p.clone()), b.request("sessions.fork", p.clone()));
    }
    let titles: Vec<String> = h.store.list_sessions(None, true).await.unwrap().into_iter().filter(|s| s.parent_id.as_deref() == Some(meta.id.as_str())).map(|s| s.title).collect();
    let distinct: std::collections::HashSet<&String> = titles.iter().collect();
    assert_eq!((titles.len(), distinct.len()), (10, 10), "{titles:?}");
    h.server.stop().await;
}

/// qa11 B 3: a rename at the same moment does not give two forks one name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn forks_made_during_a_rename_get_their_own_numbers() {
    let h = harness().await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open(&h).await;
    let mut c = Client::open(&h).await;
    let mut d = Client::open(&h).await;
    for round in 0..15 {
        let (key, meta) = new_session(&mut a, &h).await;
        let m = Message::assistant_text("answer");
        h.store.append_message(&meta.id, &m).await.unwrap();
        let p = json!({ "sessionKey": key, "entryId": m.id });
        tokio::join!(
            a.request("sessions.fork", p.clone()),
            b.request("sessions.fork", p.clone()),
            c.request("sessions.fork", p.clone()),
            d.request("sessions.patch", json!({ "key": key, "label": format!("Renamed {round}") })),
        );
        let titles: Vec<String> = h.store.child_sessions(&meta.id).await.unwrap().into_iter().map(|s| s.title).collect();
        let distinct: std::collections::HashSet<&String> = titles.iter().collect();
        assert_eq!((titles.len(), distinct.len()), (3, 3), "round {round}: {titles:?}");
    }
    h.server.stop().await;
}

#[tokio::test]
async fn checkpoints_list_diff_restore() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, meta) = new_session(&mut c, &h).await;

    let u1 = Message::user_text("add a greeting");
    let a1 = Message::assistant_text("I will write the file");
    let u2 = Message::user_text("now rename it");
    let a2 = Message::assistant_text("renamed");
    for m in [&u1, &a1, &u2, &a2] {
        h.store.append_message(&meta.id, m).await.unwrap();
    }
    h.store.add_checkpoint(&cp(&meta, 1, &a1.id)).await.unwrap();
    h.store.add_checkpoint(&cp(&meta, 2, &a2.id)).await.unwrap();

    let list = c.request("polymind.checkpoints.list", json!({ "sessionKey": key })).await;
    assert_eq!(list["available"], true);
    assert_eq!(list["enabled"], true);
    let items = list["checkpoints"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], "cp1");
    assert_eq!(items[0]["messageIndex"], 1);
    assert_eq!(items[0]["promptExcerpt"], "add a greeting");
    assert_eq!(items[1]["promptExcerpt"], "now rename it");
    assert_eq!(items[1]["messageExcerpt"], "renamed");

    let diff = c.request("polymind.checkpoints.diff", json!({ "sessionKey": key, "checkpointId": "cp2" })).await;
    assert_eq!(diff["files"].as_array().unwrap().len(), 2);
    assert_eq!(diff["files"][0]["status"], "modified");
    assert_eq!(diff["files"][0]["additions"], 1);
    assert_eq!(diff["files"][0]["deletions"], 1);
    assert_eq!(diff["additions"], 2);
    assert_eq!(diff["deletions"], 1);
    assert!(c.error_of("polymind.checkpoints.diff", json!({ "sessionKey": key, "checkpointId": "nope" })).await.contains("not found"));

    // files only: transcript untouched
    c.request("polymind.checkpoints.restore", json!({ "sessionKey": key, "checkpointId": "cp1", "mode": "files" })).await;
    assert_eq!(h.cps.restored.lock().unwrap().as_slice(), ["cp1"]);
    assert_eq!(h.store.list_messages(&meta.id).await.unwrap().len(), 4);

    // task only: files are not touched, messages after the anchor are dropped
    c.request("polymind.checkpoints.restore", json!({ "sessionKey": key, "checkpointId": "cp1", "mode": "task" })).await;
    assert_eq!(h.cps.restored.lock().unwrap().len(), 1);
    let left = h.store.list_messages(&meta.id).await.unwrap();
    assert_eq!(left.len(), 2);
    assert_eq!(left[1].id, a1.id);

    assert!(c.error_of("polymind.checkpoints.restore", json!({ "sessionKey": key, "checkpointId": "cp1", "mode": "everything" })).await.contains("invalid restore mode"));
    h.server.stop().await;
}

#[tokio::test]
async fn checkpoints_report_when_unavailable() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    // a session without a folder has nothing to snapshot
    let r = c.request("sessions.create", json!({ "label": "plain" })).await;
    let list = c.request("polymind.checkpoints.list", json!({ "sessionKey": r["key"] })).await;
    assert_eq!(list["available"], false);
    assert_eq!(list["unavailableReason"], "no_project");
    assert_eq!(list["checkpoints"], json!([]));
    h.server.stop().await;
}

#[tokio::test]
async fn fork_from_user_and_assistant_messages() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, meta) = new_session(&mut c, &h).await;
    let u1 = Message::user_text("first question");
    let a1 = Message::assistant_text("first answer");
    let u2 = Message::user_text("second question");
    for m in [&u1, &a1, &u2] {
        h.store.append_message(&meta.id, m).await.unwrap();
    }

    // user message: history before it, its text handed back for editing
    let f = c.request("sessions.fork", json!({ "sessionKey": key, "entryId": u2.id })).await;
    assert_eq!(f["editorText"], "second question");
    let child_key = f["sessionKey"].as_str().unwrap().to_string();
    let child = c.request("sessions.describe", json!({ "key": child_key })).await;
    assert_eq!(child["session"]["parentSessionKey"], key);
    assert_eq!(child["session"]["polymindKind"], "sub_chat");
    let child_id = child["session"]["sessionId"].as_str().unwrap().to_string();
    assert_eq!(h.store.list_messages(&child_id).await.unwrap().len(), 2);

    // first message: an empty sub-chat that still inherits the folder
    let f0 = c.request("sessions.fork", json!({ "sessionKey": key, "entryId": u1.id })).await;
    assert_eq!(f0["editorText"], "first question");
    let row0 = c.request("sessions.describe", json!({ "key": f0["sessionKey"] })).await;
    assert_eq!(row0["session"]["workspaceDir"], meta.cwd.as_ref().unwrap().display().to_string());

    // assistant message: history up to and including it, no editor text
    let fa = c.request("sessions.fork", json!({ "sessionKey": key, "entryId": a1.id })).await;
    assert!(fa.get("editorText").is_none());
    let rowa = c.request("sessions.describe", json!({ "key": fa["sessionKey"] })).await;
    let ida = rowa["session"]["sessionId"].as_str().unwrap().to_string();
    assert_eq!(h.store.list_messages(&ida).await.unwrap().len(), 2);

    assert!(c.error_of("sessions.fork", json!({ "sessionKey": key, "entryId": "missing" })).await.contains("message not found"));
    h.server.stop().await;
}

#[tokio::test]
async fn compare_runs_models_side_by_side() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    assert!(c.error_of("polymind.compare.start", json!({ "prompt": "hi", "models": ["ovh/gpt-oss-120b"] })).await.contains("2 to 4"));
    assert!(c.error_of("polymind.compare.start", json!({ "prompt": "hi", "models": ["ovh/gpt-oss-120b", "polymind/auto"] })).await.contains("not a concrete model"));
    assert!(c
        .error_of("polymind.compare.start", json!({ "prompt": "hi", "models": ["ovh/gpt-oss-120b", "a/b", "c/d", "e/f", "g/h"] }))
        .await
        .contains("2 to 4"));

    let start = c.request("polymind.compare.start", json!({ "prompt": "which is best?", "models": ["ovh/gpt-oss-120b", "@claude"], "cwd": h.dir.path().display().to_string(), "title": "Hı\u{200B}z\u{202E} testi" })).await;
    let key = start["sessionKey"].as_str().unwrap().to_string();
    let mut got = Value::Null;
    for _ in 0..100 {
        got = c.request("polymind.compare.get", json!({ "sessionKey": key })).await;
        if got["running"] == false && got["columns"].as_array().is_some_and(|cols| cols.iter().all(|c| c["status"] != "running")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(got["prompt"], "which is best?");
    let cols = got["columns"].as_array().unwrap();
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0]["model"], "ovh/gpt-oss-120b");
    assert_eq!(cols[0]["status"], "done", "{got}");
    assert_eq!(cols[0]["text"], "answer from gpt-oss-120b");
    assert_eq!(cols[1]["model"], "ovh/gpt-oss-20b");
    assert_eq!(cols[1]["text"], "answer from gpt-oss-20b");

    // it is a Compare session in the sidebar rows, and a normal chat is not comparable
    let row = c.request("sessions.describe", json!({ "key": key })).await;
    assert_eq!(row["session"]["polymindKind"], "compare");
    let id = row["session"]["sessionId"].as_str().unwrap();
    assert_eq!(h.store.get_session(id).await.unwrap().unwrap().title, "Hız testi", "hidden characters are dropped");
    let (plain, _) = new_session(&mut c, &h).await;
    assert!(c.error_of("polymind.compare.get", json!({ "sessionKey": plain })).await.contains("not a compare session"));
    h.server.stop().await;
}

#[tokio::test]
async fn mentionable_lists_agents_and_aliases() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    h.store
        .upsert_agent(&AgentProfile {
            id: "ag1".into(),
            handle: "reviewer".into(),
            name: "Reviewer".into(),
            description: String::new(),
            target: RouteTarget::Auto { tags: vec![] },
            system_prompt: String::new(),
            tools: vec![],
            mcp_servers: vec![],
            color: None,
            icon: None,
            builtin: false,
        })
        .await
        .unwrap();
    let all = c.request("users.mentionable", json!({ "sessionKey": "main", "agentId": "main" })).await;
    let names: Vec<&str> = all["users"].as_array().unwrap().iter().map(|u| u["displayName"].as_str().unwrap()).collect();
    assert!(names.contains(&"reviewer") && names.contains(&"claude"), "{names:?}");
    assert_eq!(all["truncated"], false);
    let q = c.request("users.mentionable", json!({ "sessionKey": "main", "query": "CLA" })).await;
    assert_eq!(q["users"].as_array().unwrap().len(), 1);
    assert_eq!(q["users"][0]["profileId"], "model:claude");
    let one = c.request("users.mentionable", json!({ "sessionKey": "main", "profileId": "agent:reviewer" })).await;
    assert_eq!(one["users"][0]["displayName"], "reviewer");
    h.server.stop().await;
}
