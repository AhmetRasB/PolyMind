//! Discussion + execution flows with fake members (no CLIs, no network).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use pm_council::*;
use pm_types::{AgentEvent, EventSink, RouteTarget};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug)]
struct Call {
    model: String,
    prompt: String,
    write_mode: bool,
}

type Script = Box<dyn Fn(&str, &str) -> Result<String, String> + Send + Sync>;

struct FakeRunner {
    calls: Mutex<Vec<Call>>,
    script: Script,
}

#[async_trait]
impl ModelMemberRunner for FakeRunner {
    async fn run(&self, target: &RouteTarget, prompt: &str, _dir: &Path, write_mode: bool, _c: CancellationToken) -> Result<String, String> {
        let model = match target {
            RouteTarget::Model { model, .. } => format!("{}/{}", model.provider, model.model),
            _ => "auto".into(),
        };
        self.calls.lock().unwrap().push(Call { model: model.clone(), prompt: prompt.to_string(), write_mode });
        (self.script)(&model, prompt)
    }
}

struct FakeShell {
    calls: Mutex<Vec<String>>,
    code: Box<dyn Fn(&str) -> i32 + Send + Sync>,
}

#[async_trait]
impl ShellRunner for FakeShell {
    async fn run(&self, command: &str, _cwd: &Path, _t: Duration, _c: &CancellationToken) -> Result<ProcOutput, ProcError> {
        self.calls.lock().unwrap().push(command.to_string());
        Ok(ProcOutput { stdout: format!("ran {command}"), stderr: String::new(), code: (self.code)(command) })
    }
}

struct RecordingGate {
    allow: bool,
    log: Mutex<Vec<(String, String)>>,
}

impl RecordingGate {
    /// Logged confirmations of shell commands (tests / ui build / deploy), i.e. without "agent_write".
    fn commands(&self) -> Vec<(String, String)> {
        self.log.lock().unwrap().iter().filter(|(a, _)| a != "agent_write").cloned().collect()
    }
    fn agent_writes(&self) -> Vec<(String, String)> {
        self.log.lock().unwrap().iter().filter(|(a, _)| a == "agent_write").cloned().collect()
    }
}

#[async_trait]
impl ExecutionGate for RecordingGate {
    async fn confirm(&self, action: &str, detail: &str) -> bool {
        self.log.lock().unwrap().push((action.to_string(), detail.to_string()));
        // Write access for agents is granted in these flows; `allow` governs the shell commands under test.
        action == "agent_write" || self.allow
    }
}

fn runner(script: impl Fn(&str, &str) -> Result<String, String> + Send + Sync + 'static) -> Arc<FakeRunner> {
    Arc::new(FakeRunner { calls: Mutex::new(vec![]), script: Box::new(script) })
}

fn env_with(r: Arc<FakeRunner>, shell: Option<Arc<FakeShell>>, dir: &Path) -> Arc<CouncilEnv> {
    let mut env = CouncilEnv::default().with_runner(r);
    // every CLI agent points to a binary that does not exist: a swap to a CLI fails fast, nothing real runs
    for m in agent_metas() {
        env.bin_overrides.insert(m.id.to_string(), dir.join("no-such-bin").join(m.id));
    }
    if let Some(s) = shell {
        env.shell = s;
    }
    Arc::new(env)
}

fn collector() -> (CouncilEvents, Arc<Mutex<Vec<serde_json::Value>>>) {
    let got = Arc::new(Mutex::new(vec![]));
    let g = got.clone();
    let sink = EventSink::new(move |e| {
        if let AgentEvent::Status { topic, payload } = e {
            assert_eq!(topic, "council");
            g.lock().unwrap().push(payload);
        }
    });
    (CouncilEvents::new(sink, "run-1"), got)
}

fn kinds(got: &Arc<Mutex<Vec<serde_json::Value>>>) -> Vec<String> {
    got.lock().unwrap().iter().map(|v| v["kind"].as_str().unwrap().to_string()).collect()
}

fn roles5() -> RoleConfig {
    RoleConfig {
        analyst: "model:fake/analyst".into(),
        coder: "model:fake/coder".into(),
        reviewer: "model:fake/reviewer".into(),
        security: "model:fake/security".into(),
        tester: "model:fake/tester".into(),
        ..RoleConfig::default()
    }
}

#[tokio::test]
async fn discuss_runs_five_stages_with_context_accumulation() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(|m, _| Ok(format!("answer from {m}\nlast line of {m}")));
    let council = Council::new(env_with(r.clone(), None, d.path()));
    let (ev, got) = collector();
    let prev = vec![CouncilTurn {
        user_prompt: "old task".into(),
        responses: vec![AgentResponse {
            agent_id: "claude".into(),
            name: "Claude Code".into(),
            role: "x".into(),
            success: true,
            content: "first\n\nfinal brief\n".into(),
            execution_time_secs: 1.0,
            error: None,
            is_limited: false,
        }],
    }];
    let out = council.discuss("Proj", "/p", "build X", &roles5(), &prev, Lang::En, &ev, &CancellationToken::new()).await;
    assert_eq!(out.len(), 5);
    assert!(out.iter().all(|r| r.success));
    let calls = r.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 5);
    assert!(calls.iter().all(|c| !c.write_mode), "discussion is read-only");
    // stage 1 prompt
    assert!(calls[0].prompt.starts_with("You are the Architect & System Analyst (fake/analyst) on this project.\nProject Name: Proj\nProject Directory: /p\n"));
    assert!(calls[0].prompt.contains("=== PREVIOUS ROUNDS & COUNCIL CONSENSUS ===\n[Round 1] User Prompt: old task\n  • Claude Code: final brief\n===="));
    assert!(calls[0].prompt.contains("Coder (model:fake/coder), Reviewer (model:fake/reviewer), Security (model:fake/security), and Tester (model:fake/tester)."));
    // context accumulation
    assert!(calls[1].prompt.contains("=== ARCHITECTURAL ANALYSIS (fake/analyst) ===\nanswer from fake/analyst"));
    assert!(calls[1].prompt.contains("1. Evaluate the Architect's (fake/analyst) analysis"));
    assert!(calls[2].prompt.contains("=== CODING IMPLEMENTATION (fake/coder) ==="));
    assert!(calls[2].prompt.contains("the Coder's (fake/coder) proposed solution"));
    assert!(calls[3].prompt.contains("=== CODE REVIEW & OPTIMIZATION (fake/reviewer) ==="));
    assert!(calls[4].prompt.contains("=== SECURITY & EDGE-CASE AUDIT (fake/security) ==="));
    assert!(calls[4].prompt.contains("Principal Engineer, QA & Synthesis Lead (fake/tester)"));
    let k = kinds(&got);
    assert_eq!(k.iter().filter(|x| *x == "stageStarted").count(), 5);
    assert_eq!(k.iter().filter(|x| *x == "stageFinished").count(), 5);
    assert_eq!(k.first().unwrap(), "started");
    assert_eq!(k.last().unwrap(), "finished");
    assert!(k.contains(&"summary".to_string()));
    assert_eq!(got.lock().unwrap()[0]["runId"], "run-1");
}

#[tokio::test]
async fn discuss_turkish_prompts_and_limited_failed_sections() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(|m, _| match m {
        "fake/analyst" => Err("429 rate limit exceeded".into()),
        "fake/coder" => Err("boom".into()),
        "fake/reviewer" => Err("session limit reached".into()),
        "fake/security" => Err("kaput".into()),
        _ => Ok("fine".into()),
    });
    let council = Council::new(env_with(r.clone(), None, d.path()));
    let out = council.discuss("P", "/p", "gorev", &roles5(), &[], Lang::Tr, &CouncilEvents::noop(), &CancellationToken::new()).await;
    assert_eq!(out.len(), 5);
    assert!(out[0].is_limited && !out[1].is_limited && out[2].is_limited && !out[3].is_limited && out[4].success);
    let calls = r.calls.lock().unwrap().clone();
    assert!(calls[0].prompt.starts_with("Sen bu projedeki Mimarsın (Architect & Analyst - fake/analyst).\nProje Adı: P\nProje Dizini: /p\n"));
    assert!(calls[1].prompt.contains("=== ARCHITECT (fake/analyst) STATUS ===\n(fake/analyst rate/session limit active. Council continues with remaining members.)\n"));
    assert!(calls[2].prompt.contains("=== CODER (fake/coder) STATUS ===\n(fake/coder could not respond: boom)\n"));
    assert!(calls[3].prompt.contains("=== REVIEWER (fake/reviewer) STATUS ===\n(fake/reviewer awaiting auth/limit. Council continues.)\n"));
    assert!(calls[4].prompt.contains("=== SECURITY (fake/security) STATUS ===\n(fake/security could not respond: kaput)\n"));
    assert!(calls[4].prompt.contains("Sen bu projedeki Baş Mühendis ve Test Liderisin (fake/tester)."));
}

#[tokio::test]
async fn discuss_honors_active_steps_and_cancellation() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(|m, _| Ok(format!("ok {m}")));
    let council = Council::new(env_with(r.clone(), None, d.path()));
    let mut cfg = roles5();
    cfg.active_steps = vec!["analyst".into(), "tester".into()];
    let out = council.discuss("P", "/p", "t", &cfg, &[], Lang::En, &CouncilEvents::noop(), &CancellationToken::new()).await;
    assert_eq!(out.len(), 2);
    assert_eq!(out[1].agent_id, "model:fake/tester");

    let c = CancellationToken::new();
    c.cancel();
    let out = council.discuss("P", "/p", "t", &roles5(), &[], Lang::En, &CouncilEvents::noop(), &c).await;
    assert!(out.is_empty());
}

#[tokio::test]
async fn discuss_missing_member_falls_back_to_default_agent() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(|_, _| Ok("x".into()));
    let env = env_with(r.clone(), None, d.path());
    let roster = Roster::new(env);
    // unknown id -> the stage's default CLI agent (claude for the analyst)
    assert_eq!(roster.get_or("does-not-exist", "claude").id(), "claude");
    assert_eq!(roster.get_or("alias:missing", "codex").id(), "codex");
}

fn exec_roles() -> RoleConfig {
    roles5()
}

fn approving_script() -> impl Fn(&str, &str) -> Result<String, String> + Send + Sync {
    |m, p| {
        if p.contains("Independent Code Reviewer") || p.contains("Bağımsız Code Reviewer") {
            Ok("STATUS: APPROVED\nlooks good".into())
        } else {
            Ok(format!("done by {m}"))
        }
    }
}

#[tokio::test]
async fn execute_plan_happy_path_runs_tests_through_gate() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("Cargo.toml"), "").unwrap();
    let r = runner(approving_script());
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 0) });
    let env = env_with(r.clone(), Some(shell.clone()), d.path());
    let gate = Arc::new(RecordingGate { allow: true, log: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(env, gate.clone(), exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "THE PLAN", "do task", None, Lang::En, &ev, &CancellationToken::new()).await;
    assert!(out.success && out.code_approved && out.tests_passed == Some(true) && !out.deployed);
    let calls = r.calls.lock().unwrap().clone();
    // coder (write), reviewer (read-only), test engineer (write)
    assert_eq!(calls[0].model, "fake/coder");
    assert!(calls[0].write_mode && calls[0].prompt.contains("=== PLAN TO EXECUTE ===\nTHE PLAN"));
    assert_eq!(calls[1].model, "fake/reviewer");
    assert!(!calls[1].write_mode && calls[1].prompt.contains("STATUS: APPROVED"));
    assert_eq!(calls[2].model, "fake/tester");
    assert!(calls[2].write_mode && calls[2].prompt.contains("QA & Verification Engineer (fake/tester)"));
    assert_eq!(calls.len(), 3);
    // only tests ran, behind the gate
    assert_eq!(*shell.calls.lock().unwrap(), vec!["cargo test".to_string()]);
    let g = gate.commands();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].0, "run_tests");
    // Finding 7: the coder and the tester (write mode) were confirmed as "agent_write", naming agent and folder
    let w = gate.agent_writes();
    assert!(!w.is_empty() && w.iter().all(|(_, d)| d.contains("WRITE access to folder")), "{w:?}");
    let k = kinds(&got);
    for want in ["started", "phaseStarted", "agentOutput", "reviewResult", "testResult", "finished"] {
        assert!(k.contains(&want.to_string()), "missing {want}: {k:?}");
    }
}

#[tokio::test]
async fn execute_plan_review_rejection_swaps_coder_three_times_then_fails() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(|m, p| {
        if p.contains("Independent Code Reviewer") {
            Ok("STATUS: REJECTED\nfix everything".into())
        } else {
            Ok(format!("done by {m}"))
        }
    });
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 0) });
    let env = env_with(r.clone(), Some(shell.clone()), d.path());
    let gate = Arc::new(RecordingGate { allow: true, log: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(env, gate.clone(), exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &CancellationToken::new()).await;
    assert!(!out.success && !out.code_approved);
    assert!(shell.calls.lock().unwrap().is_empty(), "nothing runs when review never approves");
    assert!(gate.commands().is_empty());
    let swaps: Vec<_> = got.lock().unwrap().iter().filter(|v| v["kind"] == "coderSwapped").cloned().collect();
    assert_eq!(swaps.len(), 3);
    assert_eq!(swaps[0]["from"], "fake/coder");
    assert_eq!(swaps[0]["to"], "OpenAI Codex");
    // first coder got 3 attempts; the 2nd attempt carries the review feedback
    let calls = r.calls.lock().unwrap().clone();
    let coder_calls: Vec<_> = calls.iter().filter(|c| c.model == "fake/coder").collect();
    assert_eq!(coder_calls.len(), 3);
    assert!(coder_calls[1].prompt.contains("=== REVIEW FEEDBACK ===\nSTATUS: REJECTED\nfix everything"));
    // the reviewer is never the coder
    assert!(calls.iter().filter(|c| c.prompt.contains("Independent Code Reviewer")).all(|c| c.model == "fake/reviewer"));
}

#[tokio::test]
async fn execute_plan_test_failures_trigger_swap_and_fix() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("go.mod"), "").unwrap();
    let r = runner(approving_script());
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|c| if c.starts_with("go test") { 1 } else { 0 }) });
    let env = env_with(r.clone(), Some(shell.clone()), d.path());
    let gate = Arc::new(RecordingGate { allow: true, log: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(env, gate, exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &CancellationToken::new()).await;
    assert_eq!(*shell.calls.lock().unwrap(), vec!["go test ./...".to_string(); 3]);
    assert_eq!(out.tests_passed, Some(false));
    assert!(out.success, "like the original, the pipeline continues after the test fix attempt");
    let v = got.lock().unwrap().clone();
    assert_eq!(v.iter().filter(|e| e["kind"] == "testResult" && e["passed"] == false).count(), 3);
    assert_eq!(v.iter().filter(|e| e["kind"] == "coderSwapped").count(), 1);
    // the 2nd/3rd tester prompt carries previous errors
    let calls = r.calls.lock().unwrap().clone();
    let tester: Vec<_> = calls.iter().filter(|c| c.model == "fake/tester").collect();
    assert_eq!(tester.len(), 3);
    assert!(tester[1].prompt.contains("Errors from the previous test run:\nran go test ./..."));
}

#[tokio::test]
async fn execute_plan_deploy_requires_confirmation() {
    for allow in [false, true] {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("deploy.sh"), "echo prod").unwrap();
        let r = runner(approving_script());
        let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 0) });
        let env = env_with(r, Some(shell.clone()), d.path());
        let gate = Arc::new(RecordingGate { allow, log: Mutex::new(vec![]) });
        let mut ex = PlanExecutor::new(env, gate.clone(), exec_roles());
        let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::Tr, &CouncilEvents::noop(), &CancellationToken::new()).await;
        assert!(out.success);
        let g = gate.commands();
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].0, "deploy");
        assert!(g[0].1.starts_with("./deploy.sh prod"));
        if allow {
            assert!(out.deployed && !out.deploy_skipped);
            assert_eq!(*shell.calls.lock().unwrap(), vec!["./deploy.sh prod".to_string()]);
        } else {
            assert!(!out.deployed && out.deploy_skipped);
            assert!(shell.calls.lock().unwrap().is_empty(), "denied deploy must never run");
        }
    }
}

#[tokio::test]
async fn execute_plan_denied_gate_never_runs_shell_and_failed_deploy_is_reported() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("package.json"), "{}").unwrap();
    std::fs::write(d.path().join("deploy.sh"), "x").unwrap();
    let r = runner(approving_script());
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 0) });
    let env = env_with(r.clone(), Some(shell.clone()), d.path());
    let mut ex = PlanExecutor::new(env.clone(), Arc::new(DenyAllGate), exec_roles());
    let out = ex.execute_plan("P", d.path().to_str().unwrap(), "PLAN", "t", None, Lang::En, &CouncilEvents::noop(), &CancellationToken::new()).await;
    assert!(out.success && out.deploy_skipped);
    assert!(shell.calls.lock().unwrap().is_empty());

    // failing deploy -> success=false
    let shell2 = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|c| if c.contains("deploy") { 2 } else { 0 }) });
    let env2 = env_with(r, Some(shell2), d.path());
    let mut ex2 = PlanExecutor::new(env2, Arc::new(AllowAllGate), exec_roles());
    let out2 = ex2.execute_plan("P", d.path().to_str().unwrap(), "PLAN", "t", None, Lang::En, &CouncilEvents::noop(), &CancellationToken::new()).await;
    assert!(!out2.success && !out2.deployed);
}

#[tokio::test]
async fn plan_from_responses_format() {
    let ok = |n: &str, c: &str, s: bool| AgentResponse { agent_id: n.into(), name: n.into(), role: "R".into(), success: s, content: c.into(), execution_time_secs: 0.0, error: None, is_limited: false };
    let plan = plan_from_responses(&[ok("A", "one", true), ok("B", "two", false), ok("C", "three", true)]);
    assert_eq!(plan, "### A (R):\none\n\n### C (R):\nthree");
}

#[tokio::test]
async fn model_member_without_runner_fails_gracefully() {
    let env = Arc::new(CouncilEnv::default());
    let roster = Roster::new(env.clone());
    let m = roster.resolve("model:x/y").unwrap();
    let r = m.execute(&env, "hi", &PathBuf::from("."), false, Lang::En, "role", &CancellationToken::new()).await;
    assert!(!r.success && r.error.unwrap().contains("No model runner"));
}

#[tokio::test]
async fn model_member_timeout_and_cancel() {
    let mut env = CouncilEnv::default();
    env.timeout = Duration::from_millis(50);
    struct Slow;
    #[async_trait]
    impl ModelMemberRunner for Slow {
        async fn run(&self, _: &RouteTarget, _: &str, _: &Path, _: bool, _: CancellationToken) -> Result<String, String> {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok("late".into())
        }
    }
    env.runner = Some(Arc::new(Slow));
    let env = Arc::new(env);
    let m = Roster::new(env.clone()).resolve("model:x/y").unwrap();
    let r = m.execute(&env, "hi", Path::new("."), false, Lang::En, "role", &CancellationToken::new()).await;
    assert!(!r.success && r.error.unwrap().starts_with("Timed out (0s)"));
    let c = CancellationToken::new();
    c.cancel();
    let mut env2 = CouncilEnv::default();
    env2.runner = Some(Arc::new(Slow));
    let env2 = Arc::new(env2);
    let m2 = Roster::new(env2.clone()).resolve("model:x/y").unwrap();
    let r2 = m2.execute(&env2, "hi", Path::new("."), false, Lang::Tr, "role", &c).await;
    assert_eq!(r2.error.as_deref(), Some("İptal edildi."));
}

#[tokio::test]
async fn cli_agent_with_missing_binary_reports_error_not_panic() {
    let d = tempfile::tempdir().unwrap();
    let env = env_with(runner(|_, _| Ok(String::new())), None, d.path());
    let m = Roster::new(env.clone()).resolve("claude").unwrap();
    let r = m.execute(&env, "hi", d.path(), false, Lang::En, "role", &CancellationToken::new()).await;
    assert!(!r.success && r.error.is_some());
    let _ = HashMap::<String, String>::new();
}
