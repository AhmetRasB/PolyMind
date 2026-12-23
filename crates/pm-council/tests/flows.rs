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
            cancelled: false,
            denied: false,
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
    assert!(!calls[2].prompt.contains("boom") && !calls[4].prompt.contains("kaput"), "a failure text must not be handed on as an answer");
    assert!(calls[2].prompt.contains("=== CODER (fake/coder) STATUS ===\n(fake/coder did not deliver an answer, so there is nothing to build on from this stage.)\n"));
    assert!(calls[3].prompt.contains("=== REVIEWER (fake/reviewer) STATUS ===\n(fake/reviewer awaiting auth/limit. Council continues.)\n"));
    assert!(calls[4].prompt.contains("=== SECURITY (fake/security) STATUS ===\n(fake/security did not deliver an answer, so there is nothing to build on from this stage.)\n"));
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
    // no other developer is installed: nothing to swap to, so the run ends after the first developer's 3 attempts
    let swaps: Vec<_> = got.lock().unwrap().iter().filter(|v| v["kind"] == "coderSwapped").cloned().collect();
    assert!(swaps.is_empty(), "{swaps:?}");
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
    let mut ex = PlanExecutor::new(env, gate.clone(), exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &CancellationToken::new()).await;
    assert_eq!(*shell.calls.lock().unwrap(), vec!["go test ./...".to_string(); 3]);
    assert_eq!(out.tests_passed, Some(false));
    assert!(!out.success && out.status == "partial" && out.deploy_skipped, "failed tests are not a success: {out:?}");
    assert_eq!(gate.commands().iter().filter(|(a, _)| a == "run_tests").count(), 1, "allowed once = asked once for the retries");
    let v = got.lock().unwrap().clone();
    assert_eq!(v.iter().filter(|e| e["kind"] == "testResult" && e["passed"] == false).count(), 3);
    assert_eq!(v.iter().filter(|e| e["kind"] == "coderSwapped").count(), 0, "no other developer installed: no swap to oneself");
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
    // agents may write, but no command is confirmed
    let gate = Arc::new(RecordingGate { allow: false, log: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(env.clone(), gate, exec_roles());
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
    let ok = |n: &str, c: &str, s: bool| AgentResponse { agent_id: n.into(), name: n.into(), role: "R".into(), success: s, content: c.into(), execution_time_secs: 0.0, error: None, is_limited: false, cancelled: false, denied: false };
    let plan = plan_from_responses(&[ok("A", "one", true), ok("B", "two", false), ok("C", "three", true)], Lang::En);
    assert_eq!(plan, "### A (R):\none\n\n### C (R):\nthree");
    // the role titles follow the reader's language, whichever language the round was held in
    let mut coder = ok("A", "one", true);
    coder.role = "coder".into();
    assert_eq!(plan_from_responses(&[coder.clone()], Lang::Tr), "### A (Geliştirici & Kodlama Uzmanı):\none");
    coder.role = "Geliştirici & Kodlama Uzmanı".into();
    assert_eq!(plan_from_responses(&[coder], Lang::En), "### A (Lead Developer & Coder):\none");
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
    struct Slow;
    #[async_trait]
    impl ModelMemberRunner for Slow {
        async fn run(&self, _: &RouteTarget, _: &str, _: &Path, _: bool, _: CancellationToken) -> Result<String, String> {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok("late".into())
        }
    }
    let env = Arc::new(CouncilEnv { timeout: Duration::from_millis(50), runner: Some(Arc::new(Slow)), ..Default::default() });
    let m = Roster::new(env.clone()).resolve("model:x/y").unwrap();
    let r = m.execute(&env, "hi", Path::new("."), false, Lang::En, "role", &CancellationToken::new()).await;
    assert!(!r.success && r.error.unwrap().starts_with("Timed out (0s)"));
    let c = CancellationToken::new();
    c.cancel();
    let env2 = Arc::new(CouncilEnv { runner: Some(Arc::new(Slow)), ..Default::default() });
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


// ------------------------------------------------------------ failures are failures

fn events_of(got: &Arc<Mutex<Vec<serde_json::Value>>>, kind: &str) -> Vec<serde_json::Value> {
    got.lock().unwrap().iter().filter(|v| v["kind"] == kind).cloned().collect()
}

#[tokio::test]
async fn failed_stages_are_failed_not_passed_on_and_the_summary_says_not_ready() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(|m, _| match m {
        "fake/analyst" => Err("Error: spawn /opt/homebrew/bin/claude ENOENT\n    at ChildProcess._handle.onexit (node:internal/child_process:285:19)\n  spawnargs: ['-p', 'THE WHOLE SECRET PROMPT']".into()),
        "fake/coder" => Err("Not logged in · Please run /login".into()),
        "fake/reviewer" => Err("boom\n    at foo (/Users/me/proj/x.js:1:1)".into()),
        "fake/security" => Err("kaput".into()),
        _ => Ok("fine".into()),
    });
    let council = Council::new(env_with(r.clone(), None, d.path()));
    let (ev, got) = collector();
    let out = council.discuss("P", "/p", "gorev", &roles5(), &[], Lang::En, &ev, &CancellationToken::new()).await;
    assert_eq!(out.iter().filter(|x| x.usable()).count(), 1);
    // nothing of a failure is handed on to the next stage
    let calls = r.calls.lock().unwrap().clone();
    for c in &calls[1..] {
        for bad in ["ENOENT", "spawn", "SECRET", "Not logged in", "/login", "node:internal", "/Users/me"] {
            assert!(!c.prompt.contains(bad), "{bad} leaked into a later prompt");
        }
        assert!(!c.prompt.contains("=== ARCHITECTURAL ANALYSIS"), "a failed analyst must not become 'the analysis'");
    }
    // stage events carry status + a short human error
    let fin = events_of(&got, "stageFinished");
    assert_eq!(fin.len(), 5);
    assert_eq!(fin[0]["status"], "failed");
    assert_eq!(fin[4]["status"], "completed");
    assert!(fin[4]["error"].is_null());
    for f in &fin[..4] {
        let e = f["error"].as_str().unwrap();
        assert!(e.len() < 120 && !e.contains("ENOENT") && !e.contains("node:internal") && !e.contains("SECRET") && !e.contains('\n'), "{e}");
    }
    assert!(fin[0]["error"].as_str().unwrap().contains("could not be started"));
    assert!(fin[1]["error"].as_str().unwrap().contains("not signed in"), "{}", fin[1]["error"]);
    // the summary and the final event say it is not ready
    let sum = &events_of(&got, "summary")[0]["summary"];
    assert_eq!((sum["succeeded"].as_u64(), sum["failed"].as_u64(), sum["ready"].as_bool(), sum["required"].as_u64()), (Some(1), Some(4), Some(false), Some(2)));
    assert!(sum["message"].as_str().unwrap().starts_with("Not ready"));
    assert_eq!(sum["rows"][0]["status"], "failed");
    assert!(!sum["rows"][0]["error"].as_str().unwrap().is_empty());
    let fin_ev = events_of(&got, "finished");
    assert_eq!((fin_ev[0]["success"].as_bool(), fin_ev[0]["status"].as_str()), (Some(false), Some("failed")));
    assert!(!is_ready(&out, 2) && is_ready(&out, 1));
}

#[tokio::test]
async fn enough_answers_make_the_council_ready_and_a_stopped_run_is_cancelled_not_failed() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(|m, _| if m == "fake/security" { Err("kaput".into()) } else { Ok(format!("ok {m}")) });
    let council = Council::new(env_with(r, None, d.path()));
    let (ev, got) = collector();
    let out = council.discuss("P", "/p", "t", &roles5(), &[], Lang::En, &ev, &CancellationToken::new()).await;
    assert!(is_ready(&out, 2));
    assert_eq!(events_of(&got, "summary")[0]["summary"]["ready"], true);
    assert_eq!(events_of(&got, "finished")[0]["status"], "completed");

    // the user stops the run while the coder works
    let token = CancellationToken::new();
    let t2 = token.clone();
    let r2 = runner(move |m, _| {
        if m == "fake/coder" {
            t2.cancel();
            Err("cancelled".into())
        } else {
            Ok("ok".into())
        }
    });
    let council = Council::new(env_with(r2, None, d.path()));
    let (ev, got) = collector();
    let out = council.discuss("P", "/p", "t", &roles5(), &[], Lang::En, &ev, &token).await;
    assert_eq!(out.len(), 2, "no stage starts after the stop");
    assert!(out[1].cancelled);
    assert_eq!(events_of(&got, "stageFinished")[1]["status"], "cancelled");
    let sum = &events_of(&got, "summary")[0]["summary"];
    assert_eq!((sum["cancelled"].as_u64(), sum["failed"].as_u64(), sum["ready"].as_bool()), (Some(1), Some(0), Some(false)));
    let fin = &events_of(&got, "finished")[0];
    assert_eq!((fin["success"].as_bool(), fin["status"].as_str()), (Some(false), Some("cancelled")));
    assert_eq!(session_status(&[CouncilTurn { user_prompt: "t".into(), responses: out }]), "cancelled");
}

#[tokio::test]
async fn an_unavailable_reviewer_is_not_a_verdict_and_never_triggers_a_developer_retry() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("Cargo.toml"), "").unwrap();
    let r = runner(|m, p| {
        if p.contains("Independent Code Reviewer") {
            Err("Error: spawn /usr/local/bin/cursor-agent ENOENT".into())
        } else {
            Ok(format!("done by {m}"))
        }
    });
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 0) });
    let env = env_with(r.clone(), Some(shell.clone()), d.path());
    let gate = Arc::new(RecordingGate { allow: true, log: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(env, gate, exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &CancellationToken::new()).await;
    let calls = r.calls.lock().unwrap().clone();
    assert_eq!(calls.iter().filter(|c| c.model == "fake/coder").count(), 1, "the developer must not be asked to 'fix' anything");
    assert!(calls.iter().all(|c| !c.prompt.contains("REVIEW FEEDBACK")));
    let reviews = events_of(&got, "reviewResult");
    assert_eq!(reviews.len(), 1);
    assert_eq!((reviews[0]["unavailable"].as_bool(), reviews[0]["approved"].as_bool()), (Some(true), Some(false)));
    assert!(reviews[0]["feedback"].as_str().unwrap().is_empty());
    assert!(!reviews[0]["error"].as_str().unwrap().contains("ENOENT"));
    assert!(events_of(&got, "coderSwapped").is_empty());
    assert!(out.review_skipped && !out.code_approved && out.success, "{out:?}");
    assert_eq!(*shell.calls.lock().unwrap(), vec!["cargo test".to_string()], "the tests still ran");
}

struct CountingGate {
    deny_write: bool,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl ExecutionGate for CountingGate {
    async fn confirm(&self, action: &str, _detail: &str) -> bool {
        self.asked.lock().unwrap().push(action.to_string());
        !(self.deny_write && action == "agent_write")
    }
}

#[tokio::test]
async fn one_denied_write_is_one_card_and_ends_the_run() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(approving_script());
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 0) });
    let env = env_with(r.clone(), Some(shell.clone()), d.path());
    let gate = Arc::new(CountingGate { deny_write: true, asked: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(env, gate.clone(), exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &CancellationToken::new()).await;
    assert_eq!(*gate.asked.lock().unwrap(), vec!["agent_write".to_string()], "exactly one card");
    assert!(out.write_denied && !out.success && out.status == "failed");
    assert!(r.calls.lock().unwrap().is_empty(), "no agent was started");
    assert!(shell.calls.lock().unwrap().is_empty());
    let fin = &events_of(&got, "finished")[0];
    assert_eq!(fin["success"], false);
    assert!(fin["message"].as_str().unwrap().contains("Write access was not allowed"));
}

#[tokio::test]
async fn a_developer_that_cannot_run_hands_over_without_a_review_round() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(|m, p| if m == "fake/coder" && !p.contains("Independent Code Reviewer") { Err("Not logged in".into()) } else { Ok("STATUS: APPROVED".into()) });
    let env = env_with(r.clone(), None, d.path());
    let mut ex = PlanExecutor::new(env, Arc::new(AllowAllGate), exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &CancellationToken::new()).await;
    assert!(!out.success && !out.code_approved);
    let calls = r.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "the failed developer is not retried or reviewed: {}", calls.len());
    assert!(events_of(&got, "reviewResult").is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn rejected_reviews_swap_to_an_installed_developer() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("fake-codex");
    std::fs::write(&bin, "#!/bin/sh\necho done by the cli\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let r = runner(|m, p| if p.contains("Independent Code Reviewer") { Ok("STATUS: REJECTED\nfix".into()) } else { Ok(format!("done by {m}")) });
    let mut env = CouncilEnv::default().with_runner(r.clone());
    for m in agent_metas() {
        env.bin_overrides.insert(m.id.to_string(), d.path().join("no-such-bin").join(m.id));
    }
    env.bin_overrides.insert("codex".into(), bin);
    let mut ex = PlanExecutor::new(Arc::new(env), Arc::new(AllowAllGate), exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &CancellationToken::new()).await;
    assert!(!out.success);
    let swaps = events_of(&got, "coderSwapped");
    assert_eq!(swaps.len(), 3);
    assert_eq!((swaps[0]["from"].as_str(), swaps[0]["to"].as_str()), (Some("fake/coder"), Some("OpenAI Codex")));
}

#[tokio::test]
async fn cli_members_never_spawn_when_cli_is_disabled() {
    let d = tempfile::tempdir().unwrap();
    let env = Arc::new(CouncilEnv::default().without_cli());
    let roster = Roster::new(env.clone());
    assert!(!roster.is_usable("claude") && roster.resolve_usable("claude").is_none());
    let m = roster.resolve("claude").unwrap();
    let r = m.execute(&env, "hi", d.path(), false, Lang::En, "role", &CancellationToken::new()).await;
    assert!(!r.success && r.error.as_deref().unwrap().contains("not available here"), "{r:?}");
    assert!(r.execution_time_secs < 0.1);
}


#[tokio::test]
async fn a_missing_test_tool_is_not_a_failing_test_and_the_run_is_not_a_success() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("Cargo.toml"), "").unwrap();
    std::fs::write(d.path().join("deploy.sh"), "echo prod").unwrap();
    let r = runner(approving_script());
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 127) });
    let env = env_with(r.clone(), Some(shell.clone()), d.path());
    let gate = Arc::new(RecordingGate { allow: true, log: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(env, gate.clone(), exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &CancellationToken::new()).await;
    assert_eq!(shell.calls.lock().unwrap().len(), 1, "no retry for a command that does not exist");
    assert_eq!(gate.commands().len(), 1);
    assert!(out.tests_not_run && out.tests_passed.is_none() && !out.success && out.status == "partial" && out.deploy_skipped && !out.deployed, "{out:?}");
    assert!(out.message.contains("test command is not available"), "{}", out.message);
    let res = &events_of(&got, "testResult")[0];
    assert_eq!((res["notAvailable"].as_bool(), res["passed"].as_bool(), res["skipped"].as_bool()), (Some(true), Some(false), Some(true)));
    assert!(events_of(&got, "coderSwapped").is_empty());
    let calls = r.calls.lock().unwrap().clone();
    assert_eq!(calls.iter().filter(|c| c.model == "fake/tester").count(), 1);
    assert!(!calls.iter().any(|c| c.prompt.contains("Tests failed with the following output")));
    assert_eq!(events_of(&got, "finished")[0]["status"], "partial");
}

#[tokio::test]
async fn a_denied_write_is_status_denied_and_members_show_their_display_name() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(approving_script());
    let mut env = CouncilEnv::default().with_runner(r.clone());
    env.member_names.insert("model:fake/coder".into(), "Fake · Coder 1".into());
    for m in agent_metas() {
        env.bin_overrides.insert(m.id.to_string(), d.path().join("no").join(m.id));
    }
    let gate = Arc::new(CountingGate { deny_write: true, asked: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(Arc::new(env), gate.clone(), exec_roles());
    let (ev, got) = collector();
    ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &CancellationToken::new()).await;
    let outs = events_of(&got, "agentOutput");
    assert_eq!(outs.len(), 1);
    assert_eq!(outs[0]["status"], "denied");
    assert_eq!(outs[0]["response"]["denied"], true);
    assert_eq!(outs[0]["response"]["name"], "Fake · Coder 1");
    assert_eq!(outs[0]["response"]["agentId"], "model:fake/coder");
}

#[tokio::test]
async fn stop_while_tests_are_written_never_asks_to_run_them() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("Cargo.toml"), "").unwrap();
    let token = CancellationToken::new();
    let t2 = token.clone();
    let r = runner(move |m, p| {
        if p.contains("Independent Code Reviewer") {
            Ok("STATUS: APPROVED".into())
        } else if m == "fake/tester" {
            t2.cancel();
            Err("cancelled".into())
        } else {
            Ok(format!("done by {m}"))
        }
    });
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 0) });
    let env = env_with(r, Some(shell.clone()), d.path());
    let gate = Arc::new(RecordingGate { allow: true, log: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(env, gate.clone(), exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &token).await;
    assert!(out.cancelled && !out.success && out.status == "cancelled", "{out:?}");
    assert!(shell.calls.lock().unwrap().is_empty());
    assert!(gate.commands().is_empty(), "no run_tests card after a stop: {:?}", gate.commands());
    assert_eq!(events_of(&got, "finished")[0]["status"], "cancelled");
}

/// Allows the first `agent_write` (the developer) and refuses the next one (the tester).
struct OnlyDeveloperWrites {
    writes: Mutex<usize>,
    unanswered: bool,
}

#[async_trait]
impl ExecutionGate for OnlyDeveloperWrites {
    async fn confirm(&self, action: &str, _detail: &str) -> bool {
        if action != "agent_write" {
            return true;
        }
        let mut n = self.writes.lock().unwrap();
        *n += 1;
        *n == 1
    }
    fn unanswered(&self) -> bool {
        self.unanswered
    }
}

#[tokio::test]
async fn a_tester_without_write_access_is_named_in_the_summary_and_nothing_says_passed() {
    for (unanswered, runner_present, want) in [
        (false, false, "Tests: Not run (no test runner found); writing new tests was not allowed"),
        (true, false, "Tests: Not run (no test runner found); nobody answered the request to write new tests"),
        // the tests that exist still run
        (false, true, "Tests: Passed; writing new tests was not allowed"),
    ] {
        let d = tempfile::tempdir().unwrap();
        if runner_present {
            std::fs::write(d.path().join("Cargo.toml"), "").unwrap();
        }
        let r = runner(approving_script());
        let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 0) });
        let env = env_with(r.clone(), Some(shell), d.path());
        let gate = Arc::new(OnlyDeveloperWrites { writes: Mutex::new(0), unanswered });
        let mut ex = PlanExecutor::new(env, gate.clone(), exec_roles());
        let (ev, got) = collector();
        let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &CancellationToken::new()).await;
        assert!(out.message.contains(want), "{}", out.message);
        assert!(!out.message.contains("ALL IMPLEMENTATION"), "{}", out.message);
        assert_eq!(*gate.writes.lock().unwrap(), 2, "one card for the developer, one for the tester");
        assert!(!r.calls.lock().unwrap().iter().any(|c| c.model == "fake/tester"));
        let test = &events_of(&got, "testResult")[0];
        assert_eq!((test["passed"].as_bool(), test["skipped"].as_bool()), (Some(runner_present), Some(!runner_present)));
        if !runner_present {
            assert!(!events_of(&got, "message").iter().any(|m| m["message"].as_str().is_some_and(|t| t.contains("static verification"))));
        }
    }
}

#[tokio::test]
async fn closing_message_does_not_claim_tests_that_never_ran() {
    let d = tempfile::tempdir().unwrap();
    // no test runner and no UI build script in this folder
    let r = runner(approving_script());
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 0) });
    let env = env_with(r, Some(shell), d.path());
    let mut ex = PlanExecutor::new(env, Arc::new(AllowAllGate), exec_roles());
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &CouncilEvents::noop(), &CancellationToken::new()).await;
    assert!(out.success && out.tests_passed.is_none());
    assert!(out.message.contains("Tests: Not run (no test runner found)"), "{}", out.message);
    assert!(!out.message.contains("Tests: Passed") && !out.message.contains("verified in your project"), "{}", out.message);
}

#[tokio::test]
async fn stop_while_the_developer_fixes_failing_tests_is_a_stop_not_a_partial_run() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("go.mod"), "").unwrap();
    let token = CancellationToken::new();
    let t2 = token.clone();
    let r = runner(move |m, p| {
        if p.contains("Independent Code Reviewer") {
            Ok("STATUS: APPROVED".into())
        } else if p.starts_with("Tests failed with the following output:") {
            t2.cancel();
            Err("cancelled".into())
        } else {
            Ok(format!("done by {m}"))
        }
    });
    // a huge failing test log: only its end goes back to the agents
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|_| 1) });
    struct LoudShell(Arc<FakeShell>);
    #[async_trait]
    impl ShellRunner for LoudShell {
        async fn run(&self, command: &str, cwd: &Path, t: Duration, c: &CancellationToken) -> Result<ProcOutput, ProcError> {
            let mut o = self.0.run(command, cwd, t, c).await?;
            o.stdout = format!("{}\nLAST ERROR LINE", "noise line\n".repeat(100_000));
            Ok(o)
        }
    }
    let mut env = (*env_with(r.clone(), None, d.path())).clone();
    env.shell = Arc::new(LoudShell(shell.clone()));
    let gate = Arc::new(RecordingGate { allow: true, log: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(Arc::new(env), gate, exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "task", None, Lang::En, &ev, &token).await;
    assert!(out.cancelled && !out.success && out.status == "cancelled", "{out:?}");
    assert_eq!(events_of(&got, "finished")[0]["status"], "cancelled");
    assert!(events_of(&got, "deployResult").is_empty());
    let calls = r.calls.lock().unwrap().clone();
    let fix = calls.iter().find(|c| c.prompt.starts_with("Tests failed with the following output:")).expect("fix prompt");
    assert!(fix.prompt.contains("LAST ERROR LINE") && fix.prompt.chars().count() < 13_000, "{}", fix.prompt.len());
    assert!(calls.iter().filter(|c| c.model == "fake/tester").all(|c| c.prompt.chars().count() < 20_000));
}

/// Every event whose text the council writes itself, with that text in the other language (S2-174).
fn texts_in_both(got: &Arc<Mutex<Vec<serde_json::Value>>>) -> Vec<(serde_json::Value, serde_json::Value)> {
    got.lock().unwrap().iter().filter_map(|p| p.get(OTHER_LANGUAGE).map(|o| (p.clone(), o.clone()))).collect()
}

/// S2-174: a Turkish run's own texts also reach an English window in English, and the other way round.
#[tokio::test]
async fn an_execute_run_sends_its_own_texts_in_both_languages() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("go.mod"), "").unwrap();
    let r = runner(approving_script());
    // the tests fail: the "finished with problems" text is built from a list in each language
    let shell = Arc::new(FakeShell { calls: Mutex::new(vec![]), code: Box::new(|c| if c.starts_with("go test") { 1 } else { 0 }) });
    let env = env_with(r, Some(shell), d.path());
    let gate = Arc::new(RecordingGate { allow: true, log: Mutex::new(vec![]) });
    let mut ex = PlanExecutor::new(env, gate, exec_roles());
    let (ev, got) = collector();
    let out = ex.execute_plan("Proj", d.path().to_str().unwrap(), "PLAN", "görev", None, Lang::Tr, &ev, &CancellationToken::new()).await;
    assert_eq!(out.status, "partial");
    assert!(out.message.starts_with("Sorunlarla tamamlandı: testler geçmedi."), "{}", out.message);

    let both = texts_in_both(&got);
    for kind in ["started", "phaseStarted", "message", "finished"] {
        assert!(both.iter().any(|(p, _)| p["kind"] == kind), "{kind} has no English copy");
    }
    for (p, o) in &both {
        assert_eq!(o["lang"], "en");
        assert_eq!(o["payload"]["kind"], p["kind"]);
        assert_eq!(o["payload"]["runId"], "run-1");
    }
    let (fin, other) = both.iter().find(|(p, _)| p["kind"] == "finished").unwrap();
    assert_eq!(fin["message"], out.message);
    assert_eq!(other["payload"]["message"], "Finished with problems: the tests failed. The changes are saved in the project but not verified, and nothing was deployed.");
    assert_eq!(other["payload"]["status"], "partial");
    let phase_names: Vec<_> = both.iter().filter(|(p, _)| p["kind"] == "phaseStarted").map(|(p, o)| (p["name"].clone(), o["payload"]["name"].clone())).collect();
    assert!(phase_names.contains(&(serde_json::json!("Kod İncelemesi"), serde_json::json!("Code Review"))), "{phase_names:?}");
    // an event with no text of its own carries no copy
    assert!(got.lock().unwrap().iter().filter(|p| p["kind"] == "testResult").all(|p| p.get(OTHER_LANGUAGE).is_none()));

    // the server takes the copy out and is left with the plain event
    let mut plain = fin.clone();
    let (payload_is_turkish, english) = take_other_language(&mut plain).unwrap();
    assert!(payload_is_turkish);
    assert!(plain.get(OTHER_LANGUAGE).is_none());
    assert_eq!(english["message"], other["payload"]["message"]);
}

/// S2-174: a discussion's stage lines, summary and closing text come in both languages.
#[tokio::test]
async fn a_discussion_sends_its_stage_lines_summary_and_end_in_both_languages() {
    let d = tempfile::tempdir().unwrap();
    let r = runner(|m, _| Ok(format!("answer from {m}")));
    let council = Council::new(env_with(r, None, d.path()));
    let (ev, got) = collector();
    council.discuss("P", "/p", "task", &roles5(), &[], Lang::En, &ev, &CancellationToken::new()).await;
    let both = texts_in_both(&got);
    for kind in ["started", "stageStarted", "summary", "finished"] {
        assert!(both.iter().any(|(p, _)| p["kind"] == kind), "{kind} has no Turkish copy");
    }
    let (fin, other) = both.iter().find(|(p, _)| p["kind"] == "finished").unwrap();
    assert_eq!(fin["message"], "Council deliberation finished.");
    assert_eq!(other["lang"], "tr");
    assert_eq!(other["payload"]["message"], "Konsey görüşmesi tamamlandı.");
    let (stage, other) = both.iter().find(|(p, _)| p["kind"] == "stageStarted" && p["stage"] == 1).unwrap();
    assert_eq!(stage["roleTitle"], "Architect & System Analyst");
    assert_eq!(other["payload"]["roleTitle"], "Mimar & Sistem Analisti");
}
