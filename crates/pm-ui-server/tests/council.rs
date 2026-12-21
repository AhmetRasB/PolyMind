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
    _store: Arc<SqliteStore>,
}

async fn harness_with(reject_reviews: bool, block: bool) -> Harness {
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
    let runner = Arc::new(FakeRunner { prompts: Mutex::new(vec![]), reject_reviews, block });
    let shell = Arc::new(FakeShell::default());
    let history = tempfile::tempdir().unwrap();
    let mut env = CouncilEnv::default();
    env.runner = Some(runner.clone());
    env.shell = shell.clone();
    let extras = UiExtras { council: Some(Arc::new(env)), council_history_dir: Some(history.path().to_path_buf()), ..Default::default() };
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), server, runner, shell, history, _store: store }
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
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        let hello = c
            .request(
                "connect",
                json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } }),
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
    std::fs::write(p.join("package.json"), "{\"name\":\"demo\"}").unwrap();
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
    assert_eq!(agents["defaultRoles"]["coder"], "codex");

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
    assert_eq!(set["roles"]["coder"], "codex");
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
    let (_root, proj) = project();
    let proj_s = proj.display().to_string();
    c.request("polymind.council.roles.set", json!({ "projectPath": proj_s, "roles": model_roles() })).await;
    c.request("polymind.council.execute", json!({ "projectPath": proj_s, "plan": "### Plan", "runId": "run-timeout-1" })).await;
    // nobody answers: every approval times out
    let evs = c.council_until_finished("run-timeout-1").await;
    std::env::remove_var("POLYMIND_COUNCIL_APPROVAL_TIMEOUT_MS");
    // every unanswered card timed out as "deny": no command ran, nothing was deployed
    let outcome = evs.iter().find(|e| e["kind"] == "outcome").expect("outcome event");
    assert!(outcome["outcome"]["testsPassed"].is_null() && outcome["outcome"]["uiBuildPassed"].is_null(), "{outcome}");
    assert_eq!(outcome["outcome"]["deployed"], false);
    assert_eq!(outcome["outcome"]["deploySkipped"], true);
    assert!(h.shell.ran.lock().unwrap().is_empty());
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
    assert!(evs.iter().any(|e| e["kind"] == "coderSwapped"), "{:?}", kinds(&evs));
    assert_eq!(evs.last().unwrap()["success"], false);
    assert!(h.shell.ran.lock().unwrap().is_empty(), "no tests after a failed review loop");
    let _ = &h.server;
}
