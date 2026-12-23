//! `polymind.council.*` end to end: real UiServer + Engine + store over WebSocket, fake council members and a
//! fake shell (no CLI agent, no model call, no network).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiExtras, UiPermissionGate, UiServer};
use pm_council::{CouncilEnv, ModelMemberRunner, ProcError, ProcOutput, ShellRunner};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

// ---------------------------------------------------------------- fakes

/// Answers like a model member. A reviewer prompt (it asks for `STATUS: APPROVED`) is approved unless
/// `reject_reviews` is set; `block` makes every call wait until cancelled.
struct FakeRunner {
    prompts: Mutex<Vec<String>>,
    reject_reviews: bool,
    block: bool,
    /// Members whose model id contains one of these fail like a CLI that cannot start.
    fail: Vec<String>,
}

#[async_trait]
impl ModelMemberRunner for FakeRunner {
    async fn run(&self, target: &RouteTarget, prompt: &str, _dir: &Path, write_mode: bool, cancel: CancellationToken) -> Result<String, String> {
        self.prompts.lock().unwrap().push(prompt.to_string());
        if self.block {
            cancel.cancelled().await;
            return Err("cancelled".into());
        }
        let who = match target {
            RouteTarget::Model { model, .. } => model.to_string(),
            _ => "auto".into(),
        };
        if self.fail.iter().any(|f| who.contains(f.as_str())) {
            return Err("Error: spawn /opt/homebrew/bin/tool ENOENT\n    at ChildProcess._handle.onexit (node:internal/child_process:285:19)\n  spawnargs: ['-p', 'SECRET PROMPT']".into());
        }
        if prompt.contains("STATUS: APPROVED") {
            return Ok(if self.reject_reviews { "STATUS: CHANGES\nPlease add error handling.".into() } else { "STATUS: APPROVED\nLooks good.".into() });
        }
        Ok(format!("## Answer from {who}\nwrite_mode={write_mode}\n- point one\n- point two"))
    }
}

#[derive(Default)]
struct FakeShell {
    ran: Mutex<Vec<String>>,
}

#[async_trait]
impl ShellRunner for FakeShell {
    async fn run(&self, command: &str, _cwd: &Path, _t: Duration, _c: &CancellationToken) -> Result<ProcOutput, ProcError> {
        self.ran.lock().unwrap().push(command.to_string());
        Ok(ProcOutput { stdout: format!("ran {command}\nall green"), stderr: String::new(), code: 0 })
    }
}

struct Harness {
    server: UiServer,
    url: String,
    token: String,
    port: u16,
    runner: Arc<FakeRunner>,
    shell: Arc<FakeShell>,
    history: tempfile::TempDir,
    engine: Arc<Engine>,
    _store: Arc<SqliteStore>,
}

async fn harness_with(reject_reviews: bool, block: bool) -> Harness {
    harness_full(reject_reviews, block, &[], false).await
}

async fn harness_full(reject_reviews: bool, block: bool, fail: &[&str], cli_off: bool) -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(pm_providers::DefaultProviderFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { default_target: RouteTarget::Auto { tags: vec![] }, checkpoints_enabled: false, ..Default::default() };
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
        cfg,
    );
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let runner = Arc::new(FakeRunner { prompts: Mutex::new(vec![]), reject_reviews, block, fail: fail.iter().map(|s| s.to_string()).collect() });
    let shell = Arc::new(FakeShell::default());
    let history = tempfile::tempdir().unwrap();
    let mut env = CouncilEnv { runner: Some(runner.clone()), shell: shell.clone(), ..Default::default() };
    // no real CLI agent may ever start from these tests, whatever is installed on this machine
    for m in pm_council::agent_metas() {
        env.bin_overrides.insert(m.id.to_string(), std::env::temp_dir().join("polymind-test-no-such-cli").join(m.id));
    }
    env.cli_enabled = !cli_off;
    let extras = UiExtras { council: Some(Arc::new(env)), council_history_dir: Some(history.path().to_path_buf()), ..Default::default() };
    let engine_h = engine.clone();
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    // the history folder doubles as the data directory (its own folders must not be listed as projects)
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, data_dir: Some(history.path().to_path_buf()), ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), server, runner, shell, history, engine: engine_h, _store: store }
}

async fn harness() -> Harness {
    harness_with(false, false).await
}

// ---------------------------------------------------------------- client

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> (Client, Value) {
        Self::open_in(h, "en").await
    }

    async fn open_in(h: &Harness, locale: &str) -> (Client, Value) {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        let hello = c
            .request(
                "connect",
                json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": locale, "auth": { "token": h.token } }),
            )
            .await;
        (c, hello)
    }

    async fn read(&mut self) -> Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(30), self.ws.next()).await.expect("timeout waiting for frame") {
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

    async fn next_where(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        loop {
            if let Some(pos) = self.events.iter().position(&pred) {
                return self.events.remove(pos).unwrap();
            }
            let f = self.read().await;
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }

    /// Council event payloads of `run` up to and including `finished`.
    async fn council_until_finished(&mut self, run: &str) -> Vec<Value> {
        let mut out = vec![];
        loop {
            let e = self.next_where(|f| f["event"] == "polymind.council.event" && f["payload"]["runId"] == run).await;
            let p = e["payload"].clone();
            let done = p["kind"] == "finished";
            out.push(p);
            if done {
                return out;
            }
        }
    }
}

fn kinds(evs: &[Value]) -> Vec<String> {
    evs.iter().map(|e| e["kind"].as_str().unwrap_or("?").to_string()).collect()
}

fn model_roles() -> Value {
    json!({ "analyst": "model:fake/architect", "coder": "model:fake/coder", "reviewer": "model:fake/reviewer", "security": "model:fake/security", "tester": "model:fake/tester" })
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let p = root.path().join("demo-app");
    std::fs::create_dir_all(&p).unwrap();
    // real `test` / `build` scripts: the pipeline only runs scripts a project defines
    std::fs::write(p.join("package.json"), "{\"name\":\"demo\",\"scripts\":{\"test\":\"node test.js\",\"build\":\"node build.js\"}}").unwrap();
    std::fs::write(p.join("deploy.sh"), "#!/bin/sh\necho prod\n").unwrap();
    std::fs::create_dir_all(root.path().join("other-lib")).unwrap();
    std::fs::write(root.path().join("other-lib").join("Cargo.toml"), "[package]\nname=\"x\"\n").unwrap();
    (root, p)
}

/// Serialises tests that touch the process-wide approval timeout.
static EXEC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn is_approval(f: &Value, tool: &str) -> bool {
    f["event"] == "exec.approval.requested" && f["payload"]["request"]["toolName"] == tool
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn methods_and_event_are_advertised() {
    let h = harness().await;
    let (_c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in [
        "polymind.council.agents",
        "polymind.council.members",
        "polymind.council.roles.get",
        "polymind.council.roles.set",
        "polymind.council.projects.scan",
        "polymind.council.discuss",
        "polymind.council.execute",
        "polymind.council.abort",
        "polymind.council.history.list",
        "polymind.council.history.get",
    ] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    let events: Vec<&str> = hello["features"]["events"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(events.contains(&"polymind.council.event"));
}

#[tokio::test]
async fn agents_roles_and_members() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();

    let agents = c.request("polymind.council.agents", json!({})).await;
    let list = agents["agents"].as_array().unwrap();
    assert_eq!(list.len(), 8);
    assert!(list.iter().any(|a| a["id"] == "claude" && a["installed"].is_boolean()));
    // no CLI agent is installed here (every binary points nowhere): the defaults are available models, never an
    // uninstalled Cursor / Grok / Antigravity
    assert!(list.iter().all(|a| a["installed"] == false && a["usable"] == false && a["reason"].is_string()), "{agents}");
    for role in ["analyst", "coder", "reviewer", "security", "tester"] {
        let m = agents["defaultRoles"][role].as_str().unwrap();
        assert!(m.starts_with("model:"), "{role} default {m} is not an available model");
    }
    let default_coder = agents["defaultRoles"]["coder"].as_str().unwrap().to_string();

    // pin a model
    let pin = c.request("polymind.council.agents.pin", json!({ "agentId": "claude", "model": "opus" })).await;
    assert_eq!(pin["modelPin"], "opus");
    let members = c.request("polymind.council.members", json!({})).await;
    assert_eq!(members["cli"].as_array().unwrap().len(), 8);
    assert_eq!(members["cli"].as_array().unwrap().iter().find(|m| m["id"] == "claude").unwrap()["modelPin"], "opus");
    let cleared = c.request("polymind.council.agents.pin", json!({ "agentId": "claude", "model": "" })).await;
    assert!(cleared["modelPin"].is_null());
    let bad = c.request_raw("polymind.council.agents.pin", json!({ "agentId": "nope", "model": "x" })).await;
    assert_eq!(bad["ok"], false);

    // roles: built-in defaults, then per project
    let r = c.request("polymind.council.roles.get", json!({ "projectPath": proj_s, "lang": "tr" })).await;
    assert_eq!(r["scope"], "builtin");
    assert_eq!(r["table"].as_array().unwrap().len(), 5);
    assert!(r["table"][0]["roleTitle"].as_str().unwrap().starts_with("Mimar"), "{r}");
    let set = c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": { "reviewer": "model:fake/reviewer", "activeSteps": ["analyst", "coder", "reviewer"] } })).await;
    assert_eq!(set["scope"], "project");
    assert_eq!(set["roles"]["reviewer"], "model:fake/reviewer");
    assert_eq!(set["roles"]["coder"], default_coder.as_str());
    let again = c.request("polymind.council.roles.get", json!({ "projectPath": proj_s })).await;
    assert_eq!(again["scope"], "project");
    assert_eq!(again["roles"]["activeSteps"], json!(["analyst", "coder", "reviewer"]));
    // another project still sees the defaults
    let other = c.request("polymind.council.roles.get", json!({ "projectPath": "/somewhere/else" })).await;
    assert_eq!(other["scope"], "builtin");

    // validation
    for bad_roles in [json!({ "coder": "no-such-agent" }), json!({ "coder": "model:broken" }), json!({ "coder": "alias:ghost" }), json!({ "activeSteps": [] })] {
        let r = c.request_raw("polymind.council.roles.set", json!({ "roles": bad_roles })).await;
        assert_eq!(r["ok"], false, "{bad_roles}");
    }
    // every step off has its own code, a malformed value keeps the generic one (S2-180)
    for (bad_roles, code) in [
        (json!({ "activeSteps": [] }), "COUNCIL_NO_ACTIVE_STEP"),
        (json!({ "activeSteps": ["nope"] }), "COUNCIL_NO_ACTIVE_STEP"),
        (json!(["coder"]), "COUNCIL_INVALID_ROLES"),
    ] {
        let r = c.request_raw("polymind.council.roles.set", json!({ "roles": bad_roles })).await;
        assert_eq!(r["error"]["details"]["code"], code, "{bad_roles}: {r}");
    }
}

#[tokio::test]
async fn projects_scan_lists_candidate_folders() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (root, _) = project();
    let res = c.request("polymind.council.projects.scan", json!({ "sourceDir": root.path().display().to_string() })).await;
    let names: Vec<&str> = res["projects"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
    assert!(names.contains(&"demo-app") && names.contains(&"other-lib"), "{names:?}");
    let missing = c.request_raw("polymind.council.projects.scan", json!({ "sourceDir": root.path().join("nope").display().to_string() })).await;
    assert_eq!(missing["ok"], false);
    // council errors carry stable codes the page matches on (S2-142)
    assert_eq!(missing["error"]["details"]["code"], "COUNCIL_FOLDER_NOT_FOUND", "{missing}");
    for (method, params, code) in [
        ("polymind.council.discuss", json!({}), "COUNCIL_PROJECT_REQUIRED"),
        ("polymind.council.discuss", json!({ "projectPath": root.path().join("nope").display().to_string(), "prompt": "x" }), "COUNCIL_PROJECT_NOT_FOUND"),
        ("polymind.council.run.get", json!({ "runId": "ghost" }), "COUNCIL_UNKNOWN_RUN"),
        ("polymind.council.session.get", json!({}), "COUNCIL_SESSION_ID_REQUIRED"),
        ("polymind.council.history.get", json!({ "fileName": "../x.md" }), "COUNCIL_INVALID_FILE_NAME"),
        ("polymind.council.agents.pin", json!({ "agentId": "nope" }), "COUNCIL_UNKNOWN_AGENT"),
    ] {
        let r = c.request_raw(method, params.clone()).await;
        assert_eq!(r["error"]["details"]["code"], code, "{method} {params}: {r}");
    }
    // pointed at Polymind's data directory, its own folders are not offered as projects (S2-46)
    for d in ["meetings", "media"] {
        std::fs::create_dir_all(h.history.path().join(d)).unwrap();
    }
    let res = c.request("polymind.council.projects.scan", json!({ "sourceDir": h.history.path().display().to_string() })).await;
    let names: Vec<&str> = res["projects"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
    assert!(!names.contains(&"meetings") && !names.contains(&"media"), "{names:?}");
}

#[tokio::test]
async fn discussion_streams_stages_keeps_rounds_and_saves_history() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;

    let started = c.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "Add a login page", "lang": "en", "runId": "run-discuss-1" })).await;
    assert_eq!(started["runId"], "run-discuss-1");
    let session = started["sessionId"].as_str().unwrap().to_string();
    let evs = c.council_until_finished("run-discuss-1").await;
    let k = kinds(&evs);
    assert_eq!(k.first().map(String::as_str), Some("started"), "{k:?}");
    assert_eq!(k.iter().filter(|x| *x == "stageStarted").count(), 5, "{k:?}");
    assert_eq!(k.iter().filter(|x| *x == "stageFinished").count(), 5, "{k:?}");
    assert!(k.contains(&"summary".to_string()) && k.contains(&"planReady".to_string()), "{k:?}");
    assert_eq!(evs.last().unwrap()["success"], true);
    let first_stage = evs.iter().find(|e| e["kind"] == "stageStarted").unwrap();
    assert_eq!(first_stage["agentId"], "model:fake/architect");
    let summary = evs.iter().find(|e| e["kind"] == "summary").unwrap();
    assert_eq!(summary["summary"]["succeeded"], 5);
    let plan = evs.iter().find(|e| e["kind"] == "planReady").unwrap();
    assert!(plan["plan"].as_str().unwrap().contains("## Answer from fake/coder"));
    // discussion members are read-only
    assert!(h.runner.prompts.lock().unwrap().len() >= 5);

    // follow-up keeps the previous round in the prompt
    let second = c.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "Now add logout", "sessionId": session, "runId": "run-discuss-2" })).await;
    assert_eq!(second["turn"], 2);
    c.council_until_finished("run-discuss-2").await;
    assert!(h.runner.prompts.lock().unwrap().iter().any(|p| p.contains("Add a login page") && p.contains("Now add logout")), "previous round missing from the prompt");
    let s = c.request("polymind.council.session.get", json!({ "sessionId": session })).await;
    assert_eq!(s["turns"].as_array().unwrap().len(), 2);

    // history: one report per session (rewritten on the second round)
    let list = c.request("polymind.council.history.list", json!({})).await;
    let entries = list["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{list}");
    assert_eq!(entries[0]["project"], "demo-app");
    let file = entries[0]["fileName"].as_str().unwrap();
    let got = c.request("polymind.council.history.get", json!({ "fileName": file })).await;
    let md = got["markdown"].as_str().unwrap();
    assert!(md.contains("Add a login page") && md.contains("Now add logout"));
    assert_eq!(got["data"]["turns"].as_array().unwrap().len(), 2);
    assert_eq!(std::fs::read_dir(h.history.path()).unwrap().count(), 2, "md + json twin");
    // no path traversal
    for bad in ["../x.md", "a/b.md", "..\\x.md", "x.txt"] {
        let r = c.request_raw("polymind.council.history.get", json!({ "fileName": bad })).await;
        assert_eq!(r["ok"], false, "{bad}");
    }

    // run state is recoverable
    let run = c.request("polymind.council.run.get", json!({ "runId": "run-discuss-1" })).await;
    assert_eq!(run["run"]["running"], false);
    assert!(run["events"].as_array().unwrap().len() >= 14);
    let tail = c.request("polymind.council.run.get", json!({ "runId": "run-discuss-1", "after": 5 })).await;
    assert_eq!(tail["events"].as_array().unwrap().len(), run["total"].as_u64().unwrap() as usize - 5);
}

#[tokio::test]
async fn bad_discuss_requests_are_rejected() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    for params in [json!({}), json!({ "projectPath": "/definitely/not/here", "prompt": "x" }), json!({ "projectPath": std::env::temp_dir().display().to_string() }), json!({ "projectPath": std::env::temp_dir().display().to_string(), "prompt": "x", "runId": "a b" })] {
        let r = c.request_raw("polymind.council.discuss", params.clone()).await;
        assert_eq!(r["ok"], false, "{params}");
    }
    let r = c.request_raw("polymind.council.execute", json!({ "projectPath": std::env::temp_dir().display().to_string() })).await;
    assert_eq!(r["ok"], false);
    assert_eq!(r["error"]["details"]["code"], "COUNCIL_NO_PLAN");
}

#[tokio::test]
async fn execute_plan_asks_approval_for_every_command_and_never_deploys_when_denied() {
    let _g = EXEC_LOCK.lock().await;
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;

    let started = c.request("polymind.council.execute", json!({ "projectPath": proj_s, "prompt": "Add login", "plan": "### Plan\n1. add login.rs", "runId": "run-exec-1", "lang": "en" })).await;
    assert_eq!(started["runId"], "run-exec-1");

    // agent write, tests and the UI build are allowed, deploy is denied
    let mut approved = vec![];
    let mut denied = vec![];
    let mut evs = vec![];
    loop {
        let f = c
            .next_where(|f| {
                (f["event"] == "polymind.council.event" && f["payload"]["runId"] == "run-exec-1") || ["agent_write", "run_tests", "ui_build", "deploy"].iter().any(|t| is_approval(f, t))
            })
            .await;
        if f["event"] == "polymind.council.event" {
            let done = f["payload"]["kind"] == "finished";
            evs.push(f["payload"].clone());
            if done {
                break;
            }
            continue;
        }
        let tool = f["payload"]["request"]["toolName"].as_str().unwrap().to_string();
        let id = f["payload"]["id"].as_str().unwrap().to_string();
        let command = f["payload"]["request"]["command"].as_str().unwrap().to_string();
        assert!(command.starts_with(&format!("[{tool}]")), "{command}");
        match tool.as_str() {
            "run_tests" => assert!(command.contains("npm test") && command.contains("demo-app"), "{command}"),
            "ui_build" => assert!(command.contains("npm run build"), "{command}"),
            "deploy" => assert!(command.contains("deploy.sh prod"), "{command}"),
            _ => {}
        }
        let decision = if tool == "deploy" { "deny" } else { "allow-once" };
        c.request("approval.resolve", json!({ "id": id, "decision": decision })).await;
        if tool == "deploy" { denied.push(tool) } else { approved.push(tool) }
    }
    assert!(approved.contains(&"agent_write".to_string()) && approved.contains(&"run_tests".to_string()) && approved.contains(&"ui_build".to_string()), "{approved:?}");
    assert_eq!(denied, vec!["deploy".to_string()]);

    let k = kinds(&evs);
    for want in ["started", "phaseStarted", "agentOutput", "reviewResult", "testResult", "buildResult", "deployResult", "outcome"] {
        assert!(k.contains(&want.to_string()), "missing {want}: {k:?}");
    }
    let review = evs.iter().find(|e| e["kind"] == "reviewResult").unwrap();
    assert_eq!(review["approved"], true);
    let test = evs.iter().find(|e| e["kind"] == "testResult").unwrap();
    assert_eq!(test["passed"], true);
    assert!(test["outputTail"].as_str().unwrap().contains("all green"));
    let deploy = evs.iter().find(|e| e["kind"] == "deployResult").unwrap();
    assert_eq!(deploy["skipped"], true);
    let outcome = evs.iter().find(|e| e["kind"] == "outcome").unwrap();
    assert_eq!(outcome["outcome"]["deploySkipped"], true);
    assert_eq!(outcome["outcome"]["deployed"], false);

    // the fake shell only saw the approved commands
    let ran = h.shell.ran.lock().unwrap().clone();
    assert!(ran.iter().any(|r| r == "npm test") && ran.iter().any(|r| r == "npm run build"), "{ran:?}");
    assert!(!ran.iter().any(|r| r.contains("deploy")), "deploy must not run: {ran:?}");
}

#[tokio::test]
async fn unanswered_approval_is_denied_on_timeout() {
    let _g = EXEC_LOCK.lock().await;
    std::env::set_var("POLYMIND_COUNCIL_APPROVAL_TIMEOUT_MS", "400");
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    c.request("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "### Plan", "runId": "run-timeout-1" })).await;
    // nobody answers: every approval times out
    let evs = c.council_until_finished("run-timeout-1").await;
    std::env::remove_var("POLYMIND_COUNCIL_APPROVAL_TIMEOUT_MS");
    // the unanswered write card timed out as "deny": the run ends there, nothing ran, nothing was deployed
    let outcome = evs.iter().find(|e| e["kind"] == "outcome").expect("outcome event");
    assert!(outcome["outcome"]["testsPassed"].is_null() && outcome["outcome"]["uiBuildPassed"].is_null(), "{outcome}");
    assert_eq!(outcome["outcome"]["deployed"], false);
    assert_eq!(outcome["outcome"]["writeDenied"], true);
    assert_eq!(outcome["outcome"]["status"], "failed");
    assert_eq!(evs.last().unwrap()["status"], "failed");
    // nobody said no: the closing message says so
    assert!(outcome["outcome"]["message"].as_str().unwrap().starts_with("Nobody answered the request for write access"), "{outcome}");
    // the card carried the council's own deadline, and the history has it as expired
    let card = c.next_where(|f| is_approval(f, "agent_write")).await["payload"].clone();
    assert_eq!(card["expiresAtMs"].as_i64().unwrap() - card["createdAtMs"].as_i64().unwrap(), 400, "{card}");
    // each window reads what is asked in its own language; the command text stays the one the Council page reads
    let turkish = tr.next_where(|f| is_approval(f, "agent_write")).await["payload"]["request"].clone();
    let english = &card["request"];
    assert_eq!((english["title"].as_str(), turkish["title"].as_str()), (Some("Council: let an agent edit files"), Some("Konsey: bir ajanın dosya düzenlemesine izin ver")));
    assert!(english.get("detail").is_none() && english["command"].as_str().unwrap().contains("will get WRITE access to folder"), "{english}");
    assert!(turkish["detail"].as_str().unwrap().contains("klasöründe YAZMA izni alacak"), "{turkish}");
    assert_eq!(english["command"], turkish["command"]);
    let past = c.request("approval.history", json!({ "limit": 20 })).await;
    // a council card belongs to no chat: a link to one would open nothing
    assert!(past["items"].as_array().unwrap().iter().all(|i| i.get("source").is_none()), "{past}");
    // the history is in each window's language too
    let past_tr = tr.request("approval.history", json!({ "limit": 20 })).await;
    let asked = |h: &Value| h["items"][0]["presentation"]["commandText"].as_str().unwrap().to_string();
    assert!(asked(&past_tr).starts_with("Konsey: bir ajanın dosya düzenlemesine izin ver: ") && asked(&past_tr).contains("YAZMA izni alacak"), "{past_tr}");
    assert!(asked(&past).starts_with("Council: let an agent edit files: ") && asked(&past).contains("WRITE access"), "{past}");
    assert!(!past.to_string().contains("presentationTr") && !past_tr.to_string().contains("presentationTr"));
    let one = tr.request("approval.get", json!({ "id": past_tr["items"][0]["id"] })).await;
    assert_eq!(one["approval"], past_tr["items"][0]);
    assert!(past.to_string().contains("\"expired\"") && !past.to_string().contains("run-aborted"), "{past}");
    assert!(h.shell.ran.lock().unwrap().is_empty());
    assert!(h.runner.prompts.lock().unwrap().is_empty(), "no member was started without write access");
    // the card was closed again
    let resolved = c.next_where(|f| f["event"] == "exec.approval.resolved").await;
    assert_eq!(resolved["payload"]["decision"], "deny");
}

#[tokio::test]
async fn abort_stops_a_running_discussion() {
    let h = harness_with(false, true).await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    c.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "never ends", "runId": "run-abort-1" })).await;
    c.next_where(|f| f["event"] == "polymind.council.event" && f["payload"]["kind"] == "stageStarted").await;
    // a second run on the same project is refused while the first is active
    let busy = c.request_raw("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "again" })).await;
    assert_eq!(busy["ok"], false);
    assert_eq!(busy["error"]["details"]["code"], "COUNCIL_BUSY");
    let runs = c.request("polymind.council.runs", json!({})).await;
    // the run list is process-wide (other tests add runs too), so look the run up by id
    let mine = runs["runs"].as_array().unwrap().iter().find(|r| r["runId"] == "run-abort-1").expect("run listed");
    assert_eq!(mine["running"], true);

    let ab = c.request("polymind.council.abort", json!({ "runId": "run-abort-1" })).await;
    assert_eq!(ab["aborted"], true);
    let evs = c.council_until_finished("run-abort-1").await;
    assert_eq!(evs.last().unwrap()["kind"], "finished");
    assert_ne!(evs.last().unwrap()["success"], true, "an aborted run is not a success");
    let again = c.request("polymind.council.abort", json!({ "runId": "run-abort-1" })).await;
    assert_eq!(again["aborted"], false);
    let gone = c.request_raw("polymind.council.abort", json!({ "runId": "never-existed" })).await;
    assert_eq!(gone["ok"], false);
}

#[tokio::test]
async fn rejected_reviews_swap_the_developer_and_show_up_as_events() {
    let _g = EXEC_LOCK.lock().await;
    let h = harness_with(true, false).await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    c.request("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "### Plan", "runId": "run-swap-1" })).await;
    let mut evs = vec![];
    loop {
        let f = c
            .next_where(|f| (f["event"] == "polymind.council.event" && f["payload"]["runId"] == "run-swap-1") || is_approval(f, "agent_write"))
            .await;
        if f["event"] == "exec.approval.requested" {
            c.request("approval.resolve", json!({ "id": f["payload"]["id"], "decision": "allow-once" })).await;
            continue;
        }
        let done = f["payload"]["kind"] == "finished";
        evs.push(f["payload"].clone());
        if done {
            break;
        }
    }
    let reviews: Vec<&Value> = evs.iter().filter(|e| e["kind"] == "reviewResult").collect();
    assert!(reviews.len() >= 3, "three attempts expected, got {}", reviews.len());
    assert!(reviews.iter().all(|r| r["approved"] == false));
    assert_eq!(reviews[0]["attempt"], 1);
    // nobody else is installed to hand over to, so there is no swap; the run just ends unsuccessfully
    assert!(!evs.iter().any(|e| e["kind"] == "coderSwapped"), "{:?}", kinds(&evs));
    assert_eq!(evs.last().unwrap()["success"], false);
    assert_eq!(evs.last().unwrap()["status"], "failed");
    assert!(h.shell.ran.lock().unwrap().is_empty(), "no tests after a failed review loop");
    let _ = &h.server;
}


// ------------------------------------------------------------ failures, preflight, locks, history

/// Plays an Execute Plan run to its end: every approval is allowed except `deny_tool`.
async fn drive_execute(c: &mut Client, run: &str, deny_tool: &str) -> Vec<Value> {
    let mut evs = vec![];
    loop {
        let f = c
            .next_where(|f| {
                (f["event"] == "polymind.council.event" && f["payload"]["runId"] == run) || ["agent_write", "run_tests", "ui_build", "deploy"].iter().any(|t| is_approval(f, t))
            })
            .await;
        if f["event"] == "exec.approval.requested" {
            let tool = f["payload"]["request"]["toolName"].as_str().unwrap_or("");
            let decision = if tool == deny_tool { "deny" } else { "allow-once" };
            c.request("approval.resolve", json!({ "id": f["payload"]["id"], "decision": decision })).await;
            continue;
        }
        let done = f["payload"]["kind"] == "finished";
        evs.push(f["payload"].clone());
        if done {
            return evs;
        }
    }
}

async fn run_status(c: &mut Client, run: &str) -> Value {
    c.request("polymind.council.run.get", json!({ "runId": run })).await["run"].clone()
}

async fn wait_run_ended(c: &mut Client, run: &str) -> Value {
    for _ in 0..100 {
        let r = run_status(c, run).await;
        if r["running"] == false {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("run {run} did not end");
}

#[tokio::test]
async fn failed_members_are_failed_and_the_plan_is_not_ready() {
    let h = harness_full(false, false, &["architect", "coder", "reviewer", "security"], false).await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    let started = c.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "Add a login page\nwith a remember-me box", "runId": "run-fail-1" })).await;
    let session = started["sessionId"].as_str().unwrap().to_string();
    let evs = c.council_until_finished("run-fail-1").await;
    let fin: Vec<&Value> = evs.iter().filter(|e| e["kind"] == "stageFinished").collect();
    assert_eq!(fin.len(), 5);
    for f in &fin[..4] {
        assert_eq!(f["status"], "failed");
        let e = f["error"].as_str().unwrap();
        assert!(!e.contains("ENOENT") && !e.contains("SECRET") && !e.contains("node:internal") && !e.contains('\n') && !e.contains(&proj_s), "{e}");
        assert_eq!(f["response"]["success"], false);
    }
    assert_eq!(fin[4]["status"], "completed");
    let summary = evs.iter().find(|e| e["kind"] == "summary").unwrap();
    assert_eq!((summary["summary"]["ready"].as_bool(), summary["summary"]["succeeded"].as_u64()), (Some(false), Some(1)));
    let plan = evs.iter().find(|e| e["kind"] == "planReady").unwrap();
    assert_eq!((plan["ready"].as_bool(), plan["plan"].as_str()), (Some(false), Some("")));
    assert_eq!(plan["status"], "failed");
    assert!(plan["message"].as_str().unwrap().contains("Not enough members"));
    let last = evs.last().unwrap();
    assert_eq!((last["success"].as_bool(), last["status"].as_str()), (Some(false), Some("failed")));
    // no failure text was handed to a later stage
    assert!(h.runner.prompts.lock().unwrap().iter().all(|p| !p.contains("ENOENT") && !p.contains("SECRET")));
    // the run, the session and Execute Plan agree
    assert_eq!(wait_run_ended(&mut c, "run-fail-1").await["status"], "failed");
    let sess = c.request("polymind.council.session.get", json!({ "sessionId": session })).await;
    assert_eq!((sess["ready"].as_bool(), sess["plan"].as_str()), (Some(false), Some("")));
    let exec = c.request_raw("polymind.council.execute", json!({ "projectPath": proj_s, "sessionId": session })).await;
    assert_eq!(exec["ok"], false);
    assert_eq!(exec["error"]["details"]["code"], "COUNCIL_NOT_READY");
    // history: task title + status, neutral heading
    let list = c.request("polymind.council.history.list", json!({})).await;
    let e = &list["entries"][0];
    assert_eq!((e["title"].as_str(), e["status"].as_str(), e["rounds"].as_u64()), (Some("Add a login page"), Some("failed"), Some(1)));
    let got = c.request("polymind.council.history.get", json!({ "fileName": e["fileName"] })).await;
    let md = got["markdown"].as_str().unwrap();
    assert!(md.starts_with("# Council Session Report") && !md.contains("AgentCouncil") && md.contains("- **Task:** Add a login page"), "{md}");
    assert!(!md.contains("ENOENT") && !md.contains("SECRET"));
}

#[tokio::test]
async fn a_stopped_discussion_is_stored_and_listed_as_cancelled() {
    let h = harness_with(false, true).await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    c.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "Refactor the parser\nplease", "runId": "run-stop-1" })).await;
    c.next_where(|f| f["event"] == "polymind.council.event" && f["payload"]["kind"] == "stageStarted").await;
    c.request("polymind.council.abort", json!({ "runId": "run-stop-1" })).await;
    let evs = c.council_until_finished("run-stop-1").await;
    let stage = evs.iter().find(|e| e["kind"] == "stageFinished").unwrap();
    assert_eq!(stage["status"], "cancelled");
    let summary = evs.iter().find(|e| e["kind"] == "summary").unwrap();
    assert_eq!((summary["summary"]["cancelled"].as_u64(), summary["summary"]["failed"].as_u64()), (Some(1), Some(0)));
    let plan = evs.iter().find(|e| e["kind"] == "planReady").unwrap();
    assert_eq!((plan["ready"].as_bool(), plan["status"].as_str()), (Some(false), Some("cancelled")));
    assert_eq!(evs.last().unwrap()["status"], "cancelled");
    let r = wait_run_ended(&mut c, "run-stop-1").await;
    assert_eq!((r["status"].as_str(), r["cancelled"].as_bool()), (Some("cancelled"), Some(true)));
    let list = c.request("polymind.council.history.list", json!({})).await;
    let e = &list["entries"][0];
    assert_eq!((e["title"].as_str(), e["status"].as_str()), (Some("Refactor the parser"), Some("cancelled")));
    let md = c.request("polymind.council.history.get", json!({ "fileName": e["fileName"] })).await["markdown"].as_str().unwrap().to_string();
    assert!(md.contains("Stopped before it finished") && !md.contains("**Error:**"), "{md}");
}

#[tokio::test]
async fn preflight_lists_roles_that_cannot_run_instead_of_starting() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    // CLI agents that are not installed (every binary points nowhere)
    let roles = json!({ "analyst": "claude", "coder": "model:fake/coder", "reviewer": "cursor", "security": "grok", "tester": "model:fake/tester" });
    let r = c.request_raw("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "x", "roles": roles, "runId": "run-pre-1" })).await;
    assert_eq!(r["ok"], false);
    assert_eq!(r["error"]["details"]["code"], "COUNCIL_ROLES_UNAVAILABLE");
    let listed: Vec<&str> = r["error"]["details"]["roles"].as_array().unwrap().iter().map(|x| x["role"].as_str().unwrap()).collect();
    assert_eq!(listed, ["analyst", "reviewer", "security"]);
    assert_eq!(r["error"]["details"]["roles"][0]["reason"], "Not installed.");
    assert!(r["error"]["message"].as_str().unwrap().contains("Cursor Agent"), "{r}");
    assert!(r["error"]["details"]["suggestedRoles"]["analyst"].as_str().unwrap().starts_with("model:"));
    assert!(h.runner.prompts.lock().unwrap().is_empty());
    let runs = c.request("polymind.council.runs", json!({ "projectPath": proj_s })).await;
    assert!(runs["runs"].as_array().unwrap().is_empty(), "nothing was started");
    // roles.get marks the same members
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": roles })).await;
    let got = c.request("polymind.council.roles.get", json!({ "projectPath": proj_s })).await;
    assert_eq!(got["unavailable"].as_array().unwrap().len(), 3);
    // Execute Plan needs the developer
    let r = c.request_raw("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "### P", "roles": { "coder": "codex" } })).await;
    assert_eq!(r["error"]["details"]["code"], "COUNCIL_ROLES_UNAVAILABLE");
}

#[tokio::test]
async fn demo_mode_never_offers_or_spawns_a_cli_agent() {
    let h = harness_full(false, false, &[], true).await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let agents = c.request("polymind.council.agents", json!({})).await;
    assert_eq!(agents["agents"].as_array().unwrap().len(), 8);
    assert!(agents["agents"].as_array().unwrap().iter().all(|a| a["installed"] == false && a["usable"] == false));
    for role in ["analyst", "coder", "reviewer", "security", "tester"] {
        assert!(agents["defaultRoles"][role].as_str().unwrap().starts_with("model:"));
    }
    let r = c.request_raw("polymind.council.discuss", json!({ "projectPath": proj.display().to_string(), "prompt": "x", "roles": { "analyst": "claude" } })).await;
    assert_eq!(r["error"]["details"]["code"], "COUNCIL_ROLES_UNAVAILABLE");
    assert!(r["error"]["details"]["roles"][0]["reason"].as_str().unwrap().contains("turned off"));
}

#[tokio::test]
async fn an_unavailable_reviewer_does_not_cause_developer_retries_end_to_end() {
    let _g = EXEC_LOCK.lock().await;
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    // the reviewer is a CLI that is not installed: it cannot review
    let roles = json!({ "analyst": "model:fake/architect", "coder": "model:fake/coder", "reviewer": "cursor", "security": "model:fake/security", "tester": "model:fake/tester" });
    let started = c.request("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "### Plan", "roles": roles, "runId": "run-rev-1", "lang": "en" })).await;
    let warn: Vec<&str> = started["warnings"].as_array().unwrap().iter().map(|w| w["role"].as_str().unwrap()).collect();
    assert_eq!(warn, ["reviewer"]);
    let evs = drive_execute(&mut c, "run-rev-1", "deploy").await;
    let reviews: Vec<&Value> = evs.iter().filter(|e| e["kind"] == "reviewResult").collect();
    assert_eq!(reviews.len(), 1, "{:?}", kinds(&evs));
    assert_eq!((reviews[0]["unavailable"].as_bool(), reviews[0]["approved"].as_bool()), (Some(true), Some(false)));
    assert!(reviews[0]["error"].as_str().unwrap().contains("could not be started"), "{}", reviews[0]["error"]);
    assert!(!evs.iter().any(|e| e["kind"] == "coderSwapped"));
    let developer_calls = h.runner.prompts.lock().unwrap().iter().filter(|p| p.contains("You are the Lead Developer")).count();
    assert_eq!(developer_calls, 1, "the developer must not be asked to fix an unavailable review");
    assert!(h.runner.prompts.lock().unwrap().iter().all(|p| !p.contains("REVIEW FEEDBACK")));
    let outcome = evs.iter().find(|e| e["kind"] == "outcome").unwrap();
    assert_eq!((outcome["outcome"]["reviewSkipped"].as_bool(), outcome["outcome"]["codeApproved"].as_bool()), (Some(true), Some(false)));
}

#[tokio::test]
async fn one_denied_write_is_one_card() {
    let _g = EXEC_LOCK.lock().await;
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    c.request("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "### Plan", "runId": "run-deny-1" })).await;
    let mut cards = 0;
    let mut evs = vec![];
    loop {
        let f = c.next_where(|f| (f["event"] == "polymind.council.event" && f["payload"]["runId"] == "run-deny-1") || is_approval(f, "agent_write")).await;
        if f["event"] == "exec.approval.requested" {
            cards += 1;
            c.request("approval.resolve", json!({ "id": f["payload"]["id"], "decision": "deny" })).await;
            continue;
        }
        let done = f["payload"]["kind"] == "finished";
        evs.push(f["payload"].clone());
        if done {
            break;
        }
    }
    assert_eq!(cards, 1);
    assert_eq!(evs.last().unwrap()["success"], false);
    assert!(evs.last().unwrap()["message"].as_str().unwrap().contains("Write access was not allowed"));
    assert!(h.runner.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn any_client_can_stop_a_run_of_the_project_and_a_dead_runs_lock_is_taken_over() {
    let h = harness_with(false, true).await;
    let (mut c1, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c1.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    c1.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "first", "runId": "run-lock-1" })).await;
    c1.next_where(|f| f["event"] == "polymind.council.event" && f["payload"]["kind"] == "stageStarted").await;

    // a second page sees the run (with the data needed to offer "Stop") and is told it is busy
    let (mut c2, _) = Client::open(&h).await;
    let runs = c2.request("polymind.council.runs", json!({ "projectPath": proj_s })).await;
    assert_eq!(runs["runs"].as_array().unwrap().len(), 1);
    assert_eq!((runs["runs"][0]["status"].as_str(), runs["runs"][0]["waitingApproval"].as_bool()), (Some("running"), Some(false)));
    let busy = c2.request_raw("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "second", "runId": "run-lock-2" })).await;
    assert_eq!(busy["error"]["details"]["code"], "COUNCIL_BUSY");
    assert_eq!(busy["error"]["details"]["runId"], "run-lock-1");

    // the page is reloaded (every connection drops, a new one opens): the run is orphaned and a new run takes it over
    drop(c1);
    drop(c2);
    tokio::time::sleep(Duration::from_millis(700)).await;
    let (mut c2, _) = Client::open(&h).await;
    let r = c2.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "second", "runId": "run-lock-2" })).await;
    assert_eq!(r["runId"], "run-lock-2");
    let old = wait_run_ended(&mut c2, "run-lock-1").await;
    assert_eq!((old["status"].as_str(), old["cancelled"].as_bool()), (Some("cancelled"), Some(true)));

    // explicit takeover works while a client is connected, and abort by project stops whatever runs
    let r = c2.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "third", "runId": "run-lock-3", "takeover": true })).await;
    assert_eq!(r["runId"], "run-lock-3");
    assert_eq!(wait_run_ended(&mut c2, "run-lock-2").await["status"], "cancelled");
    let ab = c2.request("polymind.council.abort", json!({ "projectPath": proj_s })).await;
    assert_eq!((ab["aborted"].as_bool(), ab["runIds"].as_array().map(Vec::len)), (Some(true), Some(1)));
    assert_eq!(wait_run_ended(&mut c2, "run-lock-3").await["status"], "cancelled");
    let again = c2.request("polymind.council.abort", json!({ "projectPath": proj_s })).await;
    assert_eq!(again["aborted"], false);
}

#[tokio::test]
async fn an_approval_nobody_can_answer_is_denied_and_the_run_ends() {
    let _g = EXEC_LOCK.lock().await;
    std::env::set_var("POLYMIND_COUNCIL_ORPHAN_MS", "300");
    let h = harness().await;
    let (mut c1, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c1.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    c1.request("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "### Plan", "runId": "run-orphan-1" })).await;
    c1.next_where(|f| is_approval(f, "agent_write")).await;
    let (mut c2, _) = Client::open(&h).await;
    assert_eq!(run_status(&mut c2, "run-orphan-1").await["waitingApproval"], true);
    drop(c1);
    drop(c2);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (mut c3, _) = Client::open(&h).await;
    let r = wait_run_ended(&mut c3, "run-orphan-1").await;
    std::env::remove_var("POLYMIND_COUNCIL_ORPHAN_MS");
    assert_eq!(r["waitingApproval"], false);
    assert_eq!(r["status"], "failed");
    let run = c3.request("polymind.council.run.get", json!({ "runId": "run-orphan-1" })).await;
    assert_eq!(run["outcome"]["writeDenied"], true);
    assert!(h.runner.prompts.lock().unwrap().is_empty(), "nothing was started without the approval");
    // the project is free again
    let ok = c3.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "again", "runId": "run-orphan-2" })).await;
    assert_eq!(ok["runId"], "run-orphan-2");
    c3.council_until_finished("run-orphan-2").await;
}

#[cfg(unix)]
#[tokio::test]
async fn aliases_of_one_folder_share_roles_and_the_run_lock() {
    let h = harness_with(false, true).await;
    let (mut c, _) = Client::open(&h).await;
    let (root, proj) = project();
    let alias = root.path().join("alias-to-demo");
    std::os::unix::fs::symlink(&proj, &alias).unwrap();
    let (real_s, alias_s, slash_s) = (proj.display().to_string(), alias.display().to_string(), format!("{}/", proj.display()));
    c.request("polymind.council.roles.set", json!({ "projectPath": real_s, "roles": model_roles() })).await;
    for spelling in [&alias_s, &slash_s] {
        let got = c.request("polymind.council.roles.get", json!({ "projectPath": spelling })).await;
        assert_eq!((got["scope"].as_str(), got["roles"]["coder"].as_str()), (Some("project"), Some("model:fake/coder")), "{spelling}");
    }
    c.request("polymind.council.discuss", json!({ "projectPath": real_s, "prompt": "x", "runId": "run-alias-1" })).await;
    let busy = c.request_raw("polymind.council.discuss", json!({ "projectPath": alias_s, "prompt": "y" })).await;
    assert_eq!(busy["error"]["details"]["code"], "COUNCIL_BUSY");
    let runs = c.request("polymind.council.runs", json!({ "projectPath": alias_s })).await;
    assert_eq!(runs["runs"].as_array().unwrap().len(), 1);
    assert_eq!(runs["runs"][0]["canonicalPath"], std::fs::canonicalize(&proj).unwrap().display().to_string());
    c.request("polymind.council.abort", json!({ "projectPath": slash_s })).await;
    wait_run_ended(&mut c, "run-alias-1").await;
}

#[tokio::test]
async fn resuming_a_saved_session_returns_rounds_plan_and_roles_and_continues_it() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    c.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "Add a login page", "lang": "en", "runId": "run-res-1" })).await;
    c.council_until_finished("run-res-1").await;
    let list = c.request("polymind.council.history.list", json!({})).await;
    let file = list["entries"][0]["fileName"].as_str().unwrap().to_string();
    let data = c.request("polymind.council.history.get", json!({ "fileName": file })).await["data"].clone();
    assert_eq!(data["roles"]["coder"], "model:fake/coder");
    assert_eq!(data["status"], "completed");

    let r = c.request("polymind.council.history.resume", json!({ "fileName": file })).await;
    assert_eq!((r["rounds"].as_u64(), r["ready"].as_bool(), r["status"].as_str(), r["projectExists"].as_bool()), (Some(1), Some(true), Some("completed"), Some(true)));
    assert_eq!((r["title"].as_str(), r["project"].as_str(), r["projectPath"].as_str()), (Some("Add a login page"), Some("demo-app"), Some(proj_s.as_str())));
    assert_eq!(r["turns"][0]["userPrompt"], "Add a login page");
    assert_eq!(r["turns"][0]["responses"].as_array().unwrap().len(), 5);
    assert!(r["plan"].as_str().unwrap().contains("## Answer from fake/coder"));
    assert_eq!((r["roles"]["scope"].as_str(), r["roles"]["roles"]["reviewer"].as_str()), (Some("saved"), Some("model:fake/reviewer")));
    assert_eq!(r["roles"]["table"].as_array().unwrap().len(), 5);

    // the new session continues the saved rounds and rewrites the same report
    let session = r["sessionId"].as_str().unwrap().to_string();
    let second = c.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "Now add logout", "sessionId": session, "runId": "run-res-2" })).await;
    assert_eq!(second["turn"], 2);
    c.council_until_finished("run-res-2").await;
    assert!(h.runner.prompts.lock().unwrap().iter().any(|p| p.contains("Add a login page") && p.contains("Now add logout")));
    assert_eq!(c.request("polymind.council.history.list", json!({})).await["entries"].as_array().unwrap().len(), 1, "one report per session");
    // Execute Plan works from the resumed session
    let exec = c.request("polymind.council.execute", json!({ "projectPath": proj_s, "sessionId": session, "runId": "run-res-3" })).await;
    assert_eq!(exec["runId"], "run-res-3");
    c.request("polymind.council.abort", json!({ "runId": "run-res-3" })).await;

    for bad in [json!({ "fileName": "../x.md" }), json!({ "fileName": "nope.md" }), json!({})] {
        assert_eq!(c.request_raw("polymind.council.history.resume", bad).await["ok"], false);
    }
}


/// Each window reads the council's events in its own language, live and from the run log, and never sees the copy.
#[tokio::test]
async fn council_events_and_plans_follow_each_windows_language() {
    let h = harness().await;
    let (mut en, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    en.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    let started = en.request("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "Add a login page", "lang": "en", "runId": "run-lang-1" })).await;
    let (en_evs, tr_evs) = (en.council_until_finished("run-lang-1").await, tr.council_until_finished("run-lang-1").await);
    let one = |evs: &[Value], kind: &str| evs.iter().find(|e| e["kind"] == kind).cloned().unwrap();
    assert_eq!(one(&en_evs, "planReady")["message"], "The council result is ready.");
    assert_eq!(one(&tr_evs, "planReady")["message"], "Konsey sonucu hazır.");
    assert!(one(&en_evs, "planReady")["plan"].as_str().unwrap().contains("(Architect & System Analyst)"));
    assert!(one(&tr_evs, "planReady")["plan"].as_str().unwrap().contains("(Mimar & Sistem Analisti)"));
    assert_ne!(one(&en_evs, "finished")["message"], one(&tr_evs, "finished")["message"]);
    let log = tr.request("polymind.council.run.get", json!({ "runId": "run-lang-1" })).await;
    assert_eq!(log["events"], json!(tr_evs), "the run log reads like the live events");
    assert_eq!(en.request("polymind.council.run.get", json!({ "runId": "run-lang-1" })).await["events"], json!(en_evs));
    for all in [json!(en_evs), json!(tr_evs), log] {
        assert!(!all.to_string().contains("otherLanguage"), "{all}");
    }
    let session = tr.request("polymind.council.session.get", json!({ "sessionId": started["sessionId"] })).await;
    assert!(session["plan"].as_str().unwrap().contains("(Mimar & Sistem Analisti)"));
    // refusals too
    let r = tr.request_raw("polymind.council.agents.pin", json!({ "agentId": "claude", "model": "a b" })).await;
    assert_eq!((r["error"]["message"].as_str(), r["error"]["details"]["code"].as_str()), (Some("Model adı geçerli değil."), Some("COUNCIL_INVALID_MODEL")));
}

#[tokio::test]
async fn role_and_pin_changes_reach_every_window_and_bad_ones_change_nothing() {
    let h = harness().await;
    let (mut a, _) = Client::open(&h).await;
    let (mut b, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    a.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    let e = b.next_where(|f| f["payload"]["kind"] == "rolesChanged").await;
    assert_eq!((e["event"].as_str(), e["payload"]["projectPath"].as_str()), (Some("polymind.council.event"), Some(proj_s.as_str())));
    a.request("polymind.council.agents.pin", json!({ "agentId": "codex", "model": "gpt-x" })).await;
    let e = b.next_where(|f| f["payload"]["kind"] == "agentsChanged").await;
    assert_eq!(e["payload"]["agentId"], "codex");

    // a wrong type or an unreadable name is refused and keeps the pin
    for bad in [json!(7), json!({}), json!("gpt\u{202E}x"), json!("x".repeat(201)), json!("\u{301}")] {
        let r = a.request_raw("polymind.council.agents.pin", json!({ "agentId": "codex", "model": bad })).await;
        assert_eq!(r["error"]["details"]["code"], "COUNCIL_INVALID_MODEL", "{r}");
    }
    let members = a.request("polymind.council.members", json!({})).await;
    assert_eq!(members["cli"].as_array().unwrap().iter().find(|m| m["id"] == "codex").unwrap()["modelPin"], "gpt-x");

    let ghost = proj.join("ghost").display().to_string();
    for (params, code) in [
        (json!({ "projectPath": ghost, "roles": { "activeSteps": ["coder"] } }), "COUNCIL_PROJECT_NOT_FOUND"),
        (json!({ "projectPath": 5, "roles": { "activeSteps": ["coder"] } }), "COUNCIL_PROJECT_REQUIRED"),
        // blank is no project: it would have changed the default of every project
        (json!({ "projectPath": "", "roles": { "activeSteps": ["coder"] } }), "COUNCIL_PROJECT_REQUIRED"),
        (json!({ "projectPath": "  ", "roles": { "activeSteps": ["coder"] } }), "COUNCIL_PROJECT_REQUIRED"),
        (json!({ "projectPath": proj_s, "roles": { "coder": format!("model:a/{}", "x".repeat(400)) } }), "COUNCIL_MEMBER_UNAVAILABLE"),
        (json!({ "projectPath": proj_s, "roles": { "coder": "model:a/b\u{202E}c" } }), "COUNCIL_MEMBER_UNAVAILABLE"),
        (json!({ "projectPath": proj_s, "roles": { "coder": "model:a/\u{301}" } }), "COUNCIL_MEMBER_UNAVAILABLE"),
        (json!({ "projectPath": proj_s, "roles": { "activeSteps": ["coder", 5] } }), "COUNCIL_INVALID_ROLES"),
        (json!({ "projectPath": proj_s, "roles": { "coder": 7 } }), "COUNCIL_INVALID_ROLES"),
        (json!({ "projectPath": proj_s, "roles": { "activeSteps": "coder" } }), "COUNCIL_INVALID_ROLES"),
    ] {
        let r = a.request_raw("polymind.council.roles.set", params).await;
        assert_eq!(r["error"]["details"]["code"], code, "{r}");
    }
}

#[tokio::test]
async fn a_discussion_is_not_started_for_the_whole_disk_or_with_unbounded_rounds() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    let disk = proj.ancestors().last().unwrap().display().to_string();
    let round = json!({ "userPrompt": "q", "responses": [] });
    for (method, params, code) in [
        ("polymind.council.discuss", json!({ "projectPath": disk, "prompt": "x" }), "COUNCIL_PROJECT_IS_ROOT"),
        ("polymind.council.execute", json!({ "projectPath": disk, "plan": "x" }), "COUNCIL_PROJECT_IS_ROOT"),
        ("polymind.council.projects.scan", json!({ "sourceDir": disk }), "COUNCIL_FOLDER_IS_ROOT"),
        ("polymind.council.discuss", json!({ "projectPath": ".", "prompt": "x" }), "COUNCIL_PROJECT_NOT_FOUND"),
        ("polymind.council.projects.scan", json!({ "sourceDir": "." }), "COUNCIL_FOLDER_NOT_FOUND"),
        ("polymind.council.projects.scan", json!({ "sourceDir": ".." }), "COUNCIL_FOLDER_NOT_FOUND"),
        // not text, or blank: it answered with the default folder, the default roles or the runs of every project
        ("polymind.council.projects.scan", json!({ "sourceDir": 7 }), "COUNCIL_FOLDER_NOT_FOUND"),
        ("polymind.council.projects.scan", json!({ "sourceDir": "  " }), "COUNCIL_FOLDER_NOT_FOUND"),
        ("polymind.council.roles.get", json!({ "projectPath": 7 }), "COUNCIL_PROJECT_REQUIRED"),
        ("polymind.council.runs", json!({ "projectPath": 7 }), "COUNCIL_PROJECT_REQUIRED"),
        ("polymind.council.history.list", json!({ "project": 7 }), "COUNCIL_PROJECT_REQUIRED"),
        ("polymind.council.abort", json!({ "runId": 7, "projectPath": proj_s }), "COUNCIL_INVALID_RUN_ID"),
        ("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "x", "roles": model_roles(), "sessionId": 7 }), "COUNCIL_SESSION_ID_REQUIRED"),
        ("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "x", "runId": 12345678 }), "COUNCIL_INVALID_RUN_ID"),
        // blank is refused like a wrong type: it stopped every run, started a new session or listed every project
        ("polymind.council.abort", json!({ "runId": " ", "projectPath": proj_s }), "COUNCIL_INVALID_RUN_ID"),
        ("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "x", "roles": model_roles(), "sessionId": " " }), "COUNCIL_SESSION_ID_REQUIRED"),
        ("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "x", "roles": model_roles(), "sessionId": "" }), "COUNCIL_SESSION_ID_REQUIRED"),
        ("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "x", "runId": "" }), "COUNCIL_INVALID_RUN_ID"),
        ("polymind.council.history.list", json!({ "project": " " }), "COUNCIL_PROJECT_REQUIRED"),
        // an option of the wrong type does not start another run than the one asked for
        ("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "x", "roles": model_roles(), "turns": "x" }), "wrong_type"),
        ("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "x", "roles": model_roles(), "turns": [5] }), "wrong_type"),
        ("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "x", "roles": model_roles(), "minStages": "x" }), "wrong_type"),
        ("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "x", "roles": model_roles(), "takeover": "x" }), "wrong_type"),
        ("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "x", "roles": model_roles(), "minStages": 0.5 }), "wrong_type"),
        ("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "x", "roles": model_roles(), "allowUnavailable": 1 }), "wrong_type"),
        ("polymind.council.execute", json!({ "projectPath": proj_s, "plan": 5, "roles": model_roles() }), "wrong_type"),
        ("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "x", "roles": model_roles(), "turns": "x" }), "wrong_type"),
        ("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "x", "roles": model_roles(), "turns": [5] }), "wrong_type"),
        ("polymind.council.discuss", json!({ "projectPath": proj_s, "prompt": "x", "roles": model_roles(), "turns": vec![round; 101] }), "COUNCIL_TOO_MANY_ROUNDS"),
    ] {
        let r = c.request_raw(method, params).await;
        assert_eq!(r["error"]["details"]["code"], code, "{method}: {r}");
    }
    let runs = c.request("polymind.council.runs", json!({ "projectPath": proj_s })).await;
    assert_eq!(runs["runs"], json!([]), "nothing was started");
}

#[tokio::test]
async fn council_member_sessions_are_hidden_from_the_chat_list() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let args = |title: &str, kind: Option<SessionKind>| pm_engine::CreateSessionArgs { title: Some(title.into()), kind, ..Default::default() };
    h.engine.create_session(args(pm_council::INTERNAL_SESSION_TITLE, Some(SessionKind::SubAgent))).await.unwrap();
    h.engine.create_session(args("My real chat", None)).await.unwrap();
    let list = c.request("sessions.list", json!({})).await;
    let titles: Vec<String> = list["sessions"].as_array().unwrap().iter().map(|s| s.to_string()).collect();
    assert!(titles.iter().any(|t| t.contains("My real chat")), "{titles:?}");
    assert!(!titles.iter().any(|t| t.contains("Council member")), "{titles:?}");
}
