//! `execution_engine.py`: autonomous Code -> Review (loop / swap) -> Test -> UI build -> Deploy pipeline.
//!
//! Every shell command (tests, UI build, deploy) goes through [`ExecutionGate::confirm`] first.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::agents::AgentResponse;
use crate::events::{CouncilEvent, CouncilEvents};
use crate::i18n::{t, Lang};
use crate::member::{CouncilEnv, Member, Roster};
use crate::process::{run_process, ProcError, ProcOutput};
use crate::roles::RoleConfig;

/// Asks the user (UI) before a shell command runs or an agent gets write access. `action` is `"run_tests"`,
/// `"ui_build"`, `"deploy"` or `"agent_write"` (an agent is about to be started with permission checks relaxed so
/// it can edit files / run commands in a project folder; `detail` names the agent, the folder and the flag set);
/// `detail` is the command line (and working directory) otherwise.
///
/// NOTE: this is a convenience prompt, not a sandbox. CLI agents run with their own permission model.
#[async_trait]
pub trait ExecutionGate: Send + Sync {
    async fn confirm(&self, action: &str, detail: &str) -> bool;

    /// `confirm("agent_write", detail)` with the same sentence in Turkish, for a gate that shows it in the reader's
    /// language.
    async fn confirm_write(&self, detail: &str, _detail_tr: &str) -> bool {
        self.confirm("agent_write", detail).await
    }

    /// Whether the last refusal came from nobody: the question timed out or no window was open to answer it. The run's
    /// closing message then does not claim that the user said no.
    fn unanswered(&self) -> bool {
        false
    }
}

/// Approves everything (tests / headless use only).
pub struct AllowAllGate;
#[async_trait]
impl ExecutionGate for AllowAllGate {
    async fn confirm(&self, _: &str, _: &str) -> bool {
        true
    }
}

/// Denies everything: nothing but the agents ever runs.
pub struct DenyAllGate;
#[async_trait]
impl ExecutionGate for DenyAllGate {
    async fn confirm(&self, _: &str, _: &str) -> bool {
        false
    }
}

fn agent_output(phase: u8, response: AgentResponse) -> CouncilEvent {
    CouncilEvent::AgentOutput { phase, status: response.status().to_string(), error: if response.usable() { None } else { response.error.clone() }, response }
}

/// The command itself is missing (shell "command not found", exit 127 / 9009): not a failing test.
fn command_missing(o: &ProcOutput) -> bool {
    let text = format!("{}\n{}", o.stdout, o.stderr).to_lowercase();
    o.code == 127 || o.code == 9009 || text.contains("command not found") || text.contains("is not recognized as an internal or external command")
}

/// Characters of test / build output handed back to an agent as feedback: the end, where the errors are. Full logs
/// can run to megabytes, which no agent prompt (or command line) takes.
const FEEDBACK_CHARS: usize = 12_000;

fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    if count <= n {
        s.to_string()
    } else {
        s.chars().skip(count - n).collect()
    }
}

/// Reviewer verdict: the first `STATUS: APPROVED` / `STATUS: REJECTED` line wins (markdown such as `**STATUS:**` is
/// fine). Without one, a bare `APPROVED` word near the top counts, but never `NOT APPROVED`, `UNAPPROVED` or
/// `DISAPPROVED`; anything else is a rejection (the text goes back to the developer as feedback).
pub fn review_approved(review: &str) -> bool {
    static STATUS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static WORD: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let upper = review.to_uppercase();
    let status = STATUS.get_or_init(|| regex::Regex::new(r"STATUS[\s*_`:]*(NOT\s+APPROVED|APPROVED|REJECTED)").expect("status regex"));
    if let Some(c) = status.captures(&upper) {
        return &c[1] == "APPROVED";
    }
    let top = head(&upper, 100);
    let word = WORD.get_or_init(|| regex::Regex::new(r"(^|[^A-Z])(NOT\s+)?APPROVED\b").expect("approved regex"));
    let mut approved = false;
    for c in word.captures_iter(&top) {
        if c.get(2).is_some() {
            return false;
        }
        approved = true;
    }
    approved && !top.contains("REJECTED")
}

/// `CoderPool`: current coder + automatic LLM swap on repeated failures.
pub struct CoderPool {
    pub candidates: Vec<Member>,
    pub current_index: usize,
}

impl CoderPool {
    /// `[primary] + [codex, cursor, agy, grok, claude] minus primary`; unresolvable ids are dropped and so are
    /// fallback CLIs that are not installed (a swap to a tool that cannot start only wastes an attempt).
    pub fn new(primary_coder: &str, roster: &Roster) -> Self {
        let mut candidates: Vec<Member> = roster.resolve(primary_coder).into_iter().collect();
        for k in ["codex", "cursor", "agy", "grok", "claude"].iter().filter(|k| **k != primary_coder) {
            if let Some(m) = roster.resolve_usable(k) {
                candidates.push(m);
            }
        }
        if candidates.is_empty() {
            candidates.push(roster.get_or("codex", "claude"));
        }
        Self { candidates, current_index: 0 }
    }

    pub fn current(&self) -> &Member {
        &self.candidates[self.current_index]
    }

    /// Advance (wrapping) and return `(old, new)`.
    pub fn advance(&mut self) -> (Member, Member) {
        let old = self.current().clone();
        self.current_index = (self.current_index + 1) % self.candidates.len();
        (old, self.current().clone())
    }

    /// `swap_to_next(reason)` + the swap notice. `reason` gives the reason in a language (S2-174).
    pub fn swap_to_next(&mut self, reason: impl Fn(Lang) -> String, lang: Lang, events: &CouncilEvents) -> Member {
        let (old, new) = self.advance();
        events.emit_in(lang, |l| CouncilEvent::CoderSwapped { from: old.name(), to: new.name(), reason: reason(l) });
        events.message_in("warn", lang, |l| {
            let reason = reason(l);
            t(
                l,
                format!("⚠️ {reason}\n\n🔄 Developer Swapped: {} ➔ {}", old.name(), new.name()),
                format!("⚠️ {reason}\n\n🔄 Geliştirici Değiştirildi: {} ➔ {}", old.name(), new.name()),
            )
        });
        new
    }
}

/// git arguments with repo-config program hooks disabled (a council-edited repo may carry a malicious `.git/config`).
fn git_args(rest: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = ["-c", "core.fsmonitor=false", "-c", "core.pager=cat", "-c", "core.hooksPath=", "-c", "diff.external="].iter().map(|s| s.to_string()).collect();
    v.extend(rest.iter().map(|s| s.to_string()));
    v
}

/// `get_git_diff_summary`: `(git status --short, git diff HEAD | git diff)`.
pub async fn get_git_diff_summary(project_path: &Path, lang: Lang) -> (String, String) {
    let cancel = CancellationToken::new();
    let git = Path::new("git");
    let status = match run_process(git, &git_args(&["status", "--short"]), project_path, Duration::from_secs(10), &cancel).await {
        Ok(o) => o.stdout.trim().to_string(),
        Err(_) => t(lang, "Could not read git status.", "Git status alınamadı."),
    };
    let diff = async {
        let o = run_process(git, &git_args(&["diff", "--no-ext-diff", "--no-textconv", "HEAD"]), project_path, Duration::from_secs(15), &cancel).await.ok()?;
        let mut d = o.stdout.trim().to_string();
        if d.is_empty() {
            let o2 = run_process(git, &git_args(&["diff", "--no-ext-diff", "--no-textconv"]), project_path, Duration::from_secs(15), &cancel).await.ok()?;
            d = o2.stdout.trim().to_string();
        }
        Some(d)
    }
    .await
    .unwrap_or_default();
    (status, diff)
}

/// `package.json` in `dir` defines a real `scripts.<name>` (npm's `"no test specified"` placeholder does not count).
fn npm_script(dir: &Path, name: &str) -> bool {
    let Ok(bytes) = std::fs::read(dir.join("package.json")) else { return false };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return false };
    v["scripts"][name].as_str().map(str::trim).is_some_and(|s| !s.is_empty() && !s.contains("no test specified"))
}

/// `tests/` or `test/` holds Python test files (a Rust / JS project also has a `tests/` folder: that is not pytest).
fn has_python_tests(p: &Path) -> bool {
    ["tests", "test"].iter().any(|d| {
        std::fs::read_dir(p.join(d)).is_ok_and(|rd| rd.flatten().any(|e| e.path().extension().and_then(|x| x.to_str()) == Some("py")))
    })
}

/// Auto-detect the test runner command for the project.
pub fn detect_test_command(project_path: &Path) -> Option<String> {
    let p = project_path;
    if p.join("pytest.ini").exists() || p.join("conftest.py").exists() || has_python_tests(p) {
        return Some("pytest".into());
    }
    if npm_script(p, "test") {
        return Some("npm test".into());
    }
    if p.join("Cargo.toml").exists() {
        return Some("cargo test".into());
    }
    if p.join("go.mod").exists() {
        return Some("go test ./...".into());
    }
    if p.join("test.sh").exists() {
        return Some("./test.sh".into());
    }
    None
}

/// Auto-detect frontend / UI build verification command.
pub fn detect_ui_build_command(project_path: &Path) -> Option<String> {
    let p = project_path;
    if npm_script(&p.join("portal").join("frontend"), "build") {
        return Some("npm --prefix portal/frontend run build".into());
    }
    if npm_script(&p.join("frontend"), "build") {
        return Some("npm --prefix frontend run build".into());
    }
    if npm_script(p, "build") {
        return Some("npm run build".into());
    }
    if p.join("scripts").join("capture_portal_screenshots.py").exists() {
        return Some("python3 scripts/capture_portal_screenshots.py".into());
    }
    None
}

/// Auto-detect deploy script in the project.
pub fn detect_deploy_command(project_path: &Path) -> Option<String> {
    let f = project_path.join("deploy.sh");
    if f.exists() {
        if let Ok(bytes) = std::fs::read(&f) {
            if String::from_utf8_lossy(&bytes).contains("prod") {
                return Some("./deploy.sh prod".into());
            }
        }
        return Some("./deploy.sh".into());
    }
    None
}

/// Plan text handed to the executor (`main.py`): successful responses as `### name (role):\ncontent`, with the role
/// titles in `lang`.
pub fn plan_from_responses(responses: &[AgentResponse], lang: Lang) -> String {
    responses.iter().filter(|r| r.success && !r.content.is_empty()).map(|r| format!("### {} ({}):\n{}", r.name, crate::roles::localized_role(&r.role, lang), r.content)).collect::<Vec<_>>().join("\n\n")
}

/// Why an agent did not get write access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteRefusal {
    /// Somebody said no.
    Denied,
    /// Nobody answered in time.
    Unanswered,
}

/// Bullet list of what each verification stage really did (used by the closing messages).
fn stage_report(lang: Lang, review_skipped: bool, tests_passed: bool, tests_denied: bool, test_writing: Option<WriteRefusal>, ui_passed: bool, ui_denied: bool) -> String {
    let review = if review_skipped { t(lang, "Skipped (no reviewer was available)", "Atlandı (kullanılabilir inceleyici yoktu)") } else { t(lang, "Approved", "Onaylandı") };
    let tests = if tests_passed {
        t(lang, "Passed", "Geçti")
    } else if tests_denied {
        t(lang, "Not run (not confirmed)", "Çalıştırılmadı (onaylanmadı)")
    } else {
        t(lang, "Not run (no test runner found)", "Çalıştırılmadı (test komutu bulunamadı)")
    };
    let tests = match test_writing {
        None => tests,
        Some(WriteRefusal::Denied) => t(lang, format!("{tests}; writing new tests was not allowed"), format!("{tests}; yeni test yazma izni verilmedi")),
        Some(WriteRefusal::Unanswered) => t(lang, format!("{tests}; nobody answered the request to write new tests"), format!("{tests}; yeni test yazma isteği yanıtlanmadı")),
    };
    let ui = if ui_passed {
        t(lang, "Passed", "Geçti")
    } else if ui_denied {
        t(lang, "Not run (not confirmed)", "Çalıştırılmadı (onaylanmadı)")
    } else {
        t(lang, "Not run (no UI build script found)", "Çalıştırılmadı (arayüz derleme komutu bulunamadı)")
    };
    t(
        lang,
        format!("• Implementation: Complete\n• Code Review: {review}\n• Tests: {tests}\n• UI Build: {ui}"),
        format!("• Kod Yazımı: Tamamlandı\n• Kod İncelemesi: {review}\n• Testler: {tests}\n• Arayüz Derlemesi: {ui}"),
    )
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionOutcome {
    /// What `execute_plan` returned in Python.
    pub success: bool,
    pub code_approved: bool,
    /// `None` = not run (no runner / not confirmed).
    pub tests_passed: Option<bool>,
    pub ui_build_passed: Option<bool>,
    pub deployed: bool,
    pub deploy_skipped: bool,
    pub cancelled: bool,
    pub message: String,
    /// No reviewer could run, so the code went on to the tests without a review (`code_approved` stays false).
    #[serde(default)]
    pub review_skipped: bool,
    /// The user did not allow an agent to write to the project folder; the run stopped there.
    #[serde(default)]
    pub write_denied: bool,
    /// The test command is missing (exit 127 / "command not found"): the tests did not run.
    #[serde(default)]
    pub tests_not_run: bool,
    /// The UI build command is missing: the build did not run.
    #[serde(default)]
    pub ui_build_not_run: bool,
    /// `completed` | `partial` (finished, but tests / build failed or did not run) | `failed` | `cancelled`.
    #[serde(default)]
    pub status: String,
}

impl ExecutionOutcome {
    fn new() -> Self {
        Self {
            success: false,
            code_approved: false,
            tests_passed: None,
            ui_build_passed: None,
            deployed: false,
            deploy_skipped: false,
            cancelled: false,
            message: String::new(),
            review_skipped: false,
            write_denied: false,
            tests_not_run: false,
            ui_build_not_run: false,
            status: String::new(),
        }
    }
}

enum Gated {
    Denied,
    Done(Result<ProcOutput, ProcError>),
}

pub struct PlanExecutor {
    pub env: Arc<CouncilEnv>,
    pub roster: Roster,
    pub gate: Arc<dyn ExecutionGate>,
    pub role_config: RoleConfig,
    pub coder_pool: CoderPool,
    /// `agent id|folder` pairs the user already confirmed for write access (asked once per agent and folder).
    write_grants: std::sync::Mutex<std::collections::HashSet<String>>,
    /// `agent id|folder` pairs the user refused: never asked again in this run (one denied write = one card).
    write_denials: std::sync::Mutex<std::collections::HashSet<String>>,
    /// `action|command [folder]` the user allowed: asked once per run.
    command_grants: std::sync::Mutex<std::collections::HashSet<String>>,
}

fn combined(o: &ProcOutput) -> String {
    format!("{}\n{}", o.stdout, o.stderr)
}

fn proc_err_text(e: &ProcError, cmd: &str, secs: u64) -> String {
    match e {
        ProcError::Timeout => format!("Command '{cmd}' timed out after {secs} seconds"),
        other => other.to_string(),
    }
}

impl PlanExecutor {
    pub fn new(env: Arc<CouncilEnv>, gate: Arc<dyn ExecutionGate>, role_config: RoleConfig) -> Self {
        let roster = Roster::new(env.clone());
        let coder_pool = CoderPool::new(&role_config.coder, &roster);
        Self { env, roster, gate, role_config, coder_pool, write_grants: Default::default(), write_denials: Default::default(), command_grants: Default::default() }
    }

    /// Select an independent reviewer distinct from the active coder.
    pub fn get_reviewer(&self, current_coder: &Member) -> Member {
        let target = self.role_config.reviewer.clone();
        let cur = current_coder.id();
        if cur != target {
            if let Some(m) = self.roster.resolve(&target) {
                return m;
            }
        }
        for backup in ["cursor", "grok", "claude", "agy"] {
            if backup != cur {
                if let Some(m) = self.roster.resolve(backup) {
                    return m;
                }
            }
        }
        self.roster.get_or("agy", "claude")
    }

    /// Reviewers to try, in order: the configured one (unless it is the coder), then installed backups.
    pub fn reviewer_candidates(&self, current_coder: &Member) -> Vec<Member> {
        let cur = current_coder.id();
        let mut out: Vec<Member> = vec![];
        let push = |m: Member, out: &mut Vec<Member>| {
            if m.id() != cur && !out.iter().any(|x| x.id() == m.id()) {
                out.push(m);
            }
        };
        if let Some(m) = self.roster.resolve(&self.role_config.reviewer) {
            push(m, &mut out);
        }
        for backup in ["cursor", "grok", "claude", "agy", "codex"] {
            if let Some(m) = self.roster.resolve_usable(backup) {
                push(m, &mut out);
            }
        }
        out
    }

    fn write_denied_for(&self, m: &Member, project_path: &Path) -> bool {
        self.write_denials.lock().unwrap_or_else(|e| e.into_inner()).contains(&format!("{}|{}", m.id(), project_path.display()))
    }

    async fn run_gated(&self, action: &str, cmd: &str, project_path: &Path, timeout: Duration, cancel: &CancellationToken) -> Gated {
        let detail = format!("{cmd}  [{}]", project_path.display());
        // Allowed once = allowed for this run: a retry of the same command in the same folder does not ask again.
        let key = format!("{action}|{detail}");
        let granted = self.command_grants.lock().unwrap_or_else(|e| e.into_inner()).contains(&key);
        if !granted {
            if !self.gate.confirm(action, &detail).await {
                // Stop pressed while the card was open: the card is closed as "no", but the user stopped the run;
                // that is not a refusal of the command.
                if cancel.is_cancelled() {
                    return Gated::Done(Err(ProcError::Cancelled));
                }
                return Gated::Denied;
            }
            self.command_grants.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
        }
        Gated::Done(self.env.shell.run(cmd, project_path, timeout, cancel).await)
    }

    #[allow(clippy::too_many_arguments)]
    async fn exec(&self, m: &Member, prompt: &str, project_path: &Path, write_mode: bool, role: &str, lang: Lang, cancel: &CancellationToken) -> AgentResponse {
        if write_mode && !self.confirm_agent_write(m, project_path).await {
            if cancel.is_cancelled() {
                // stopped while the write card was open: a stop, not a refusal (and nothing to remember as refused)
                self.write_denials.lock().unwrap_or_else(|e| e.into_inner()).remove(&format!("{}|{}", m.id(), project_path.display()));
                return AgentResponse {
                    agent_id: m.id(),
                    name: m.name(),
                    role: role.to_string(),
                    success: false,
                    content: String::new(),
                    execution_time_secs: 0.0,
                    error: Some(t(lang, "Stopped before it started.", "Başlamadan durduruldu.")),
                    is_limited: false,
                    cancelled: true,
                    denied: false,
                };
            }
            return AgentResponse {
                agent_id: m.id(),
                name: m.name(),
                role: role.to_string(),
                success: false,
                content: String::new(),
                execution_time_secs: 0.0,
                error: Some(t(
                    lang,
                    format!("Write access for {} in {} was not confirmed; the agent was not started.", m.name(), project_path.display()),
                    format!("{} için {} klasöründe yazma izni onaylanmadı; ajan başlatılmadı.", m.name(), project_path.display()),
                )),
                is_limited: false,
                cancelled: false,
                denied: true,
            };
        }
        m.execute(&self.env, prompt, project_path, write_mode, lang, role, cancel).await
    }

    /// Ask the gate (once per agent and folder) before an agent is started in write mode: which agent gets write
    /// access to which folder, and with which flags.
    async fn confirm_agent_write(&self, m: &Member, project_path: &Path) -> bool {
        let key = format!("{}|{}", m.id(), project_path.display());
        if self.write_grants.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) {
            return true;
        }
        if self.write_denials.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) {
            return false;
        }
        let (how, how_tr) = match m {
            Member::Cli(a) => {
                let cmd = a.build_command("<prompt>", true);
                let flags = cmd[1..].join(" ");
                (format!("flags: {flags}"), format!("seçenekler: {flags}"))
            }
            Member::Model(_) => ("Polymind model with edit/command tools".to_string(), "düzenleme ve komut araçları olan Polymind modeli".to_string()),
        };
        let detail = format!("{} ({}) will get WRITE access to folder {}; it can edit files and run commands there ({how})", m.name(), m.id(), project_path.display());
        let detail_tr = format!("{} ({}), {} klasöründe YAZMA izni alacak; orada dosya düzenleyip komut çalıştırabilir ({how_tr})", m.name(), m.id(), project_path.display());
        if !self.gate.confirm_write(&detail, &detail_tr).await {
            self.write_denials.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
            return false;
        }
        self.write_grants.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
        true
    }

    /// Ends the run: `msg` gives the closing text in a language; the outcome keeps it in `lang`.
    fn finish(&self, events: &CouncilEvents, mut o: ExecutionOutcome, lang: Lang, msg: impl Fn(Lang) -> String) -> ExecutionOutcome {
        o.message = msg(lang);
        if o.status.is_empty() {
            o.status = if o.cancelled { "cancelled" } else if o.success { "completed" } else { "failed" }.to_string();
        }
        events.emit_in(lang, |l| CouncilEvent::Finished { mode: "execute".into(), success: o.success, message: msg(l), status: o.status.clone() });
        o
    }

    fn cancelled(&self, events: &CouncilEvents, mut o: ExecutionOutcome, lang: Lang) -> ExecutionOutcome {
        o.success = false;
        o.cancelled = true;
        self.finish(events, o, lang, |l| t(l, "Execution cancelled.", "Uygulama iptal edildi."))
    }

    /// Execute the 5-stage autonomous pipeline.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_plan(
        &mut self,
        project_name: &str,
        project_path: &str,
        plan_content: &str,
        user_prompt: &str,
        role_config: Option<&RoleConfig>,
        lang: Lang,
        events: &CouncilEvents,
        cancel: &CancellationToken,
    ) -> ExecutionOutcome {
        if let Some(rc) = role_config {
            self.role_config = rc.clone();
            self.coder_pool = CoderPool::new(&rc.coder, &self.roster);
        }
        let path = Path::new(project_path);
        let mut out = ExecutionOutcome::new();
        let cfg = self.role_config.clone();

        events.emit_in(lang, |l| CouncilEvent::Started {
            mode: "execute".into(),
            project_name: project_name.into(),
            project_path: project_path.into(),
            message: t(
                l,
                format!(
                    "🚀 Autonomous Plan Execution Pipeline Starting\nProject: {project_name}\nDirectory: {project_path}\nCoder: {} | Reviewer: {} | Tester: {}\n\n1. Code Implementation ➔ 2. Code Review (Loop) ➔ 3. Test Suite ➔ 4. UI Build Check ➔ 5. Deploy",
                    cfg.coder.to_uppercase(),
                    cfg.reviewer.to_uppercase(),
                    cfg.tester.to_uppercase()
                ),
                format!(
                    "🚀 Plan Uygulama Hattı Başlatılıyor\nProje: {project_name}\nDizin: {project_path}\nGeliştirici: {} | İnceleyici: {} | Testçi: {}\n\n1. Kod Yazımı ➔ 2. Kod İncelemesi (Döngü) ➔ 3. Test Yazma ve Çalıştırma ➔ 4. Arayüz Derlemesi ➔ 5. Yayınlama",
                    cfg.coder.to_uppercase(),
                    cfg.reviewer.to_uppercase(),
                    cfg.tester.to_uppercase()
                ),
            ),
        });

        // ============ STAGES 1 & 2: CODING & CODE REVIEW LOOP (max 3 retries / LLM swap) ============
        let mut code_approved = false;
        let mut review_skipped = false;
        let mut coder = self.coder_pool.current().clone();
        let max_coder_swaps = 3;
        let mut coder_swap_count = 0;

        while !code_approved && coder_swap_count < max_coder_swaps {
            let mut review_attempt: u32 = 1;
            let max_review_attempts: u32 = 3;
            let mut current_feedback = String::new();

            events.message_in("info", lang, |l| t(l, "═══ [1/5] CODE IMPLEMENTATION STAGE ═══", "═══ [1/5] KOD YAZMA AŞAMASI ═══"));
            events.message_in("info", lang, |l| t(l, format!("Active Developer: {} ({})", coder.name(), coder.provider()), format!("Aktif Geliştirici: {} ({})", coder.name(), coder.provider())));

            while review_attempt <= max_review_attempts {
                if cancel.is_cancelled() {
                    return self.cancelled(events, out, lang);
                }
                let cn = coder.name();
                let (code_prompt, fixing) = if review_attempt == 1 && current_feedback.is_empty() {
                    (
                        t(
                            lang,
                            format!(
                                "You are the Lead Developer ({cn}) on this project.\n\
                                 Project Name: {project_name}\n\
                                 Project Directory: {project_path}\n\
                                 User Task: \"{user_prompt}\"\n\n\
                                 === PLAN TO EXECUTE ===\n{plan_content}\n\n\
                                 INSTRUCTION: Implement this plan directly by writing/editing the files in the project. \
                                 Create or modify all required files. \
                                 When finished, list the files modified and summarize the changes made."
                            ),
                            format!(
                                "Sen bu projedeki Baş Geliştiricisin ({cn}).\n\
                                 Proje Adı: {project_name}\n\
                                 Proje Dizini: {project_path}\n\
                                 Kullanıcı Görevi: \"{user_prompt}\"\n\n\
                                 === UYGULANACAK PLAN ===\n{plan_content}\n\n\
                                 TALİMAT: Lütfen bu planı doğrudan projedeki dosyalara KOD YAZARAK uygula. \
                                 Gereken dosyaları oluştur veya düzenle. \
                                 İşlem bitince hangi dosyaları düzenlediğini ve yaptığın değişiklikleri listele."
                            ),
                        ),
                        None,
                    )
                } else {
                    (
                        t(
                            lang,
                            format!(
                                "You are the Lead Developer ({cn}).\n\
                                 The Code Reviewer identified the following issues in your previous implementation:\n\n\
                                 === REVIEW FEEDBACK ===\n{current_feedback}\n\n\
                                 INSTRUCTION: Open the relevant files, fix these issues directly, and update the code."
                            ),
                            format!(
                                "Sen Baş Geliştiricisin ({cn}).\n\
                                 Code Reviewer bir önceki kodlamanda şu eksikleri ve hataları tespit etti:\n\n\
                                 === REVIEW GERİ BİLDİRİMİ ===\n{current_feedback}\n\n\
                                 TALİMAT: Lütfen ilgili dosyaları açarak bu hataları doğrudan DÜZELT ve kodları güncelle."
                            ),
                        ),
                        Some(review_attempt),
                    )
                };
                let status_msg = |l: Lang| match fixing {
                    None => t(l, format!("💻 {cn} is applying the plan and writing code to files..."), format!("💻 {cn} planı dosyalara uyguluyor ve kod yazıyor...")),
                    Some(n) => t(
                        l,
                        format!("🔧 {cn} is fixing review findings (Attempt {n}/{max_review_attempts})..."),
                        format!("🔧 {cn} inceleme bulgularını düzeltiyor (Deneme {n}/{max_review_attempts})..."),
                    ),
                };
                events.emit_in(lang, |l| CouncilEvent::PhaseStarted {
                    phase: 1,
                    name: t(l, "Code Implementation", "Kod Yazımı"),
                    attempt: review_attempt,
                    max_attempts: max_review_attempts,
                    agent_id: coder.id(),
                    agent_name: cn.clone(),
                    message: status_msg(l),
                });
                let mut code_resp = self.exec(&coder, &code_prompt, path, true, "coder", lang, cancel).await;
                if cancel.is_cancelled() && !code_resp.usable() {
                    code_resp.cancelled = true;
                }
                events.emit(agent_output(1, code_resp.clone()));
                if code_resp.cancelled {
                    return self.cancelled(events, out, lang);
                }
                if self.write_denied_for(&coder, path) {
                    // One refusal ends the run: asking again for every retry or developer swap only produces more cards.
                    let unanswered = self.gate.unanswered();
                    let msg = |l: Lang| if unanswered {
                        t(
                            l,
                            "Nobody answered the request for write access in time, so nothing was changed. The run stopped here.",
                            "Yazma izni isteği süresi içinde yanıtlanmadı, bu yüzden hiçbir şey değiştirilmedi. Çalıştırma burada durdu.",
                        )
                    } else {
                        t(
                            l,
                            "Write access was not allowed, so nothing was changed. The run stopped here.",
                            "Yazma izni verilmedi, bu yüzden hiçbir şey değiştirilmedi. Çalıştırma burada durdu.",
                        )
                    };
                    events.message_in("warn", lang, msg);
                    out.write_denied = true;
                    out.success = false;
                    return self.finish(events, out, lang, msg);
                }
                if !code_resp.usable() {
                    // The developer itself failed (not installed, signed out, crashed, timed out): there is nothing to
                    // review, and it is not a review verdict. Hand over to the next developer, if there is one.
                    let why = code_resp.error.clone().unwrap_or_default();
                    events.message_in(
                        "error",
                        lang, |l| t(l, format!("✗ {cn} could not carry out the plan. {why}"), format!("✗ {cn} planı uygulayamadı. {why}")),
                    );
                    current_feedback = why;
                    break;
                }

                let (status_text, diff_text) = get_git_diff_summary(path, lang).await;
                events.emit(CouncilEvent::ModifiedFiles { status: status_text.clone() });
                events.message_in(
                    "info",
                    lang, |l| t(
                        l,
                        format!("📂 Modified Files:\n{}", if status_text.is_empty() { "No changed or new files found in git" } else { &status_text }),
                        format!("📂 Değiştirilen Dosyalar:\n{}", if status_text.is_empty() { "Git'te değişen ya da yeni dosya bulunamadı" } else { &status_text }),
                    ),
                );

                // Try the configured reviewer, then installed backups. A reviewer that cannot run (not installed,
                // signed out, timed out) is "unavailable": that is not a verdict and never triggers a developer retry.
                let mut candidates = self.reviewer_candidates(&coder);
                if candidates.is_empty() {
                    candidates.push(self.get_reviewer(&coder));
                }
                let mut reviewed: Option<(Member, AgentResponse)> = None;
                for reviewer in candidates.iter().take(3) {
                    let rn = reviewer.name();
                    let status_msg = |l: Lang| t(
                        l,
                        format!("═══ [2/5] CODE REVIEW ({rn} - Attempt {review_attempt}/{max_review_attempts}) ═══"),
                        format!("═══ [2/5] KOD İNCELEMESİ ({rn} - Deneme {review_attempt}/{max_review_attempts}) ═══"),
                    );
                    // the stage header in the run log too, like the other stages
                    events.message_in("info", lang, status_msg);
                    events.emit_in(lang, |l| CouncilEvent::PhaseStarted {
                        phase: 2,
                        name: t(l, "Code Review", "Kod İncelemesi"),
                        attempt: review_attempt,
                        max_attempts: max_review_attempts,
                        agent_id: reviewer.id(),
                        agent_name: rn.clone(),
                        message: status_msg(l),
                    });
                    let changes = if diff_text.is_empty() { head(&code_resp.content, 4000) } else { head(&diff_text, 6000) };
                    let review_prompt = t(
                        lang,
                        format!(
                            "You are the Independent Code Reviewer ({rn}).\n\
                             Project Name: {project_name}\n\
                             Original User Task: \"{user_prompt}\"\n\n\
                             === REQUIRED PLAN ===\n{plan_content}\n\n\
                             === DEVELOPER CHANGES ===\n\
                             Git Status:\n{status_text}\n\n\
                             Git Diff:\n{changes}\n\n\
                             INSTRUCTION: Carefully audit the code for security, syntax, completeness, and adherence to the plan.\n\
                             If there are bugs, missing parts, or issues, write 'STATUS: REJECTED' on the first line and list the required fixes below.\n\
                             If the code is accurate, complete, and clean, write 'STATUS: APPROVED' on the first line."
                        ),
                        format!(
                            "Sen Bağımsız Code Reviewer'sın ({rn}).\n\
                             Proje Adı: {project_name}\n\
                             Kullanıcının Orijinal Görevi: \"{user_prompt}\"\n\n\
                             === UYGULANMASI GEREKEN PLAN ===\n{plan_content}\n\n\
                             === GELİŞTİRİCİNİN YAPTIĞI DEĞİŞİKLİKLER ===\n\
                             Git Status:\n{status_text}\n\n\
                             Git Diff:\n{changes}\n\n\
                             TALİMAT: Kodu güvenlik, sözdizimi, eksik implementasyon ve plana uygunluk açısından titizlikle denetle.\n\
                             Eğer kodda hata, eksik veya sorun varsa ilk satıra 'STATUS: REJECTED' yaz ve altına maddelerle düzeltilmesi gereken noktaları ekle.\n\
                             Eğer kod doğru, eksiksiz ve sorunsuzsa ilk satıra 'STATUS: APPROVED' yaz."
                        ),
                    );
                    events.message_in("info", lang, |l| t(l, format!("🔍 {rn} is reviewing the code..."), format!("🔍 {rn} kodu denetliyor...")));
                    let mut review_resp = self.exec(reviewer, &review_prompt, path, false, "reviewer", lang, cancel).await;
                    if cancel.is_cancelled() && !review_resp.usable() {
                        review_resp.cancelled = true;
                    }
                    events.emit(agent_output(2, review_resp.clone()));
                    if review_resp.cancelled {
                        return self.cancelled(events, out, lang);
                    }
                    if review_resp.usable() {
                        reviewed = Some((reviewer.clone(), review_resp));
                        break;
                    }
                    let why = review_resp.error.clone().unwrap_or_default();
                    events.emit(CouncilEvent::ReviewResult {
                        approved: false,
                        feedback: String::new(),
                        reviewer_id: reviewer.id(),
                        reviewer_name: rn.clone(),
                        attempt: review_attempt,
                        max_attempts: max_review_attempts,
                        unavailable: true,
                        error: Some(why.clone()),
                    });
                    events.message_in(
                        "warn",
                        lang, |l| t(l, format!("Reviewer {rn} is unavailable. {why}"), format!("İnceleyici {rn} kullanılamıyor. {why}")),
                    );
                }
                let Some((reviewer, review_resp)) = reviewed else {
                    review_skipped = true;
                    code_approved = true;
                    events.message_in(
                        "warn",
                        lang, |l| t(
                            l,
                            "No reviewer was available, so the code was not reviewed. Continuing with the tests.",
                            "Kullanılabilir bir inceleyici yoktu, bu yüzden kod incelenmedi. Testlerle devam ediliyor.",
                        ),
                    );
                    break;
                };
                let rn = reviewer.name();

                let approved = review_approved(&review_resp.content);
                events.emit(CouncilEvent::ReviewResult {
                    approved,
                    feedback: if approved { String::new() } else { review_resp.content.clone() },
                    reviewer_id: reviewer.id(),
                    reviewer_name: rn.clone(),
                    attempt: review_attempt,
                    max_attempts: max_review_attempts,
                    unavailable: false,
                    error: None,
                });
                if approved {
                    events.message_in(
                        "success",
                        lang, |l| t(
                            l,
                            format!("✓ Code Review APPROVED!\nReviewer: {rn}\nAttempt: {review_attempt}/{max_review_attempts}"),
                            format!("✓ Kod incelemesi onaylandı!\nİnceleyen: {rn}\nDeneme: {review_attempt}/{max_review_attempts}"),
                        ),
                    );
                    code_approved = true;
                    break;
                } else {
                    events.message_in(
                        "error",
                        lang, |l| t(
                            l,
                            format!("✗ Code Review Rejected (Attempt {review_attempt}/{max_review_attempts})"),
                            format!("✗ Kod incelemesi reddedildi (Deneme {review_attempt}/{max_review_attempts})"),
                        ),
                    );
                    current_feedback = review_resp.content.clone();
                    review_attempt += 1;
                }
            }

            if !code_approved {
                coder_swap_count += 1;
                if self.coder_pool.candidates.len() <= 1 {
                    // nobody else to hand over to
                    break;
                }
                let fb = head(&current_feedback, 200);
                coder = self.coder_pool.swap_to_next(
                    |l| t(l, format!("The developer's work was not approved. Last feedback: {fb}"), format!("Geliştiricinin işi onaylanmadı. Son geri bildirim: {fb}")),
                    lang,
                    events,
                );
            }
        }

        if !code_approved {
            let msg = |l: Lang| t(l, "ERROR: Code implementation and review reached maximum retry limit.", "HATA: Kod yazma ve inceleme en fazla deneme sayısına ulaştı.");
            events.message_in("error", lang, msg);
            out.success = false;
            return self.finish(events, out, lang, msg);
        }
        out.code_approved = !review_skipped;
        out.review_skipped = review_skipped;

        // ============ STAGE 3: TEST SUITE CREATION & EXECUTION (max 3 retries / swap) ============
        events.message_in("info", lang, |l| t(l, "═══ [3/5] TEST WRITING & EXECUTION STAGE ═══", "═══ [3/5] TEST YAZMA VE ÇALIŞTIRMA AŞAMASI ═══"));
        let test_cmd = detect_test_command(path);
        let mut test_approved = false;
        let mut test_attempt: u32 = 1;
        let max_test_attempts: u32 = 3;
        let mut test_feedback = String::new();
        let mut tests_denied = false;
        let mut test_writing: Option<WriteRefusal> = None;
        let mut ui_denied = false;
        let test_engineer = self.roster.get_or(&cfg.tester, "agy");
        let ten = test_engineer.name();
        let secs = self.env.test_timeout.as_secs();

        while test_attempt <= max_test_attempts && !test_approved {
            if cancel.is_cancelled() {
                return self.cancelled(events, out, lang);
            }
            let plan2000 = head(plan_content, 2000);
            let mut test_prompt = t(
                lang,
                format!(
                    "You are the QA & Verification Engineer ({ten}) on this project.\n\
                     Project Name: {project_name}\n\
                     Project Directory: {project_path}\n\
                     Task Completed: \"{user_prompt}\"\n\
                     Plan: {plan2000}\n\n\
                     INSTRUCTION: Write or update unit/integration tests matching the project's test structure. \
                     Write the test files directly into the project's test directory (e.g., tests/) and explain the test cases."
                ),
                format!(
                    "Sen bu projedeki Test ve Doğrulama Mühendisisin ({ten}).\n\
                     Proje Adı: {project_name}\n\
                     Proje Dizini: {project_path}\n\
                     Yapılan Görev: \"{user_prompt}\"\n\
                     Plan: {plan2000}\n\n\
                     TALİMAT: Projedeki test yapısına uygun birim veya entegrasyon testlerini yaz veya güncelle. \
                     Test dosyasını projedeki test dizinine (örn. tests/ veya ilgili dizine) doğrudan yaz. \
                     Yazdığın test dosyalarını ve test senaryolarını açıkla."
                ),
            );
            if !test_feedback.is_empty() {
                test_prompt.push_str(&t(
                    lang,
                    format!("\n\nErrors from the previous test run:\n{test_feedback}\nPlease fix both the implementation and the tests accordingly."),
                    format!("\n\nÖnceki test çalıştırmasında alınan hatalar:\n{test_feedback}\nLütfen hem kodu hem testleri buna göre düzelt."),
                ));
            }
            events.emit_in(lang, |l| CouncilEvent::PhaseStarted {
                phase: 3,
                name: t(l, "Tests", "Test"),
                attempt: test_attempt,
                max_attempts: max_test_attempts,
                agent_id: test_engineer.id(),
                agent_name: ten.clone(),
                message: t(l, format!("🧪 {ten} is writing/updating test cases..."), format!("🧪 {ten} test kodlarını yazıyor/güncelliyor...")),
            });
            let mut test_write_resp = self.exec(&test_engineer, &test_prompt, path, true, "tester", lang, cancel).await;
            if cancel.is_cancelled() && !test_write_resp.usable() {
                test_write_resp.cancelled = true;
            }
            let (stopped, write_denied) = (test_write_resp.cancelled, test_write_resp.denied);
            events.emit(agent_output(3, test_write_resp));
            if stopped {
                // stopped while the tests were being written: do not ask to run them
                return self.cancelled(events, out, lang);
            }
            // asked (and said) once per run: a retry is refused without a new card
            if write_denied && test_writing.is_none() {
                let refusal = if self.gate.unanswered() { WriteRefusal::Unanswered } else { WriteRefusal::Denied };
                test_writing = Some(refusal);
                events.message_in("warn", lang, |l| match refusal {
                    WriteRefusal::Denied => t(l, format!("{ten} was not allowed to write tests, so no new tests were added."), format!("{ten} için test yazma izni verilmedi, bu yüzden yeni test eklenmedi.")),
                    WriteRefusal::Unanswered => t(
                        l,
                        format!("Nobody answered the request to let {ten} write tests, so no new tests were added."),
                        format!("{ten} için test yazma isteği yanıtlanmadı, bu yüzden yeni test eklenmedi."),
                    ),
                });
            }

            if let Some(cmd) = &test_cmd {
                events.message_in("info", lang, |l| t(l, format!("⚙️ Running Tests: {cmd}"), format!("⚙️ Testler çalıştırılıyor: {cmd}")));
                match self.run_gated("run_tests", cmd, path, self.env.test_timeout, cancel).await {
                    Gated::Denied => {
                        events.emit(CouncilEvent::TestResult {
                            passed: false,
                            skipped: true,
                            command: Some(cmd.clone()),
                            exit_code: None,
                            output_tail: String::new(),
                            attempt: test_attempt,
                            max_attempts: max_test_attempts,
                            not_available: false,
                        });
                        events.message_in("warn", lang, |l| t(l, "Test run was not confirmed; test stage skipped.", "Test çalıştırma onaylanmadı; test aşaması atlandı."));
                        tests_denied = true;
                        test_approved = true;
                        break;
                    }
                    Gated::Done(Err(ProcError::Cancelled)) => return self.cancelled(events, out, lang),
                    Gated::Done(Ok(run)) => {
                        let test_output = combined(&run);
                        if run.code != 0 && command_missing(&run) {
                            // the tool is not there: that is not a failing test, and a developer cannot fix it
                            events.emit(CouncilEvent::TestResult {
                                passed: false,
                                skipped: true,
                                command: Some(cmd.clone()),
                                exit_code: Some(run.code),
                                output_tail: tail(&test_output, 300),
                                attempt: test_attempt,
                                max_attempts: max_test_attempts,
                                not_available: true,
                            });
                            events.message_in(
                                "warn",
                                lang, |l| t(
                                    l,
                                    format!("Test command not available ({cmd}). The tests were not run."),
                                    format!("Test komutu bulunamadı ({cmd}). Testler çalıştırılmadı."),
                                ),
                            );
                            out.tests_not_run = true;
                            test_approved = true;
                            break;
                        }
                        if run.code == 0 {
                            events.emit(CouncilEvent::TestResult {
                                passed: true,
                                skipped: false,
                                command: Some(cmd.clone()),
                                exit_code: Some(0),
                                output_tail: tail(&test_output, 1500),
                                attempt: test_attempt,
                                max_attempts: max_test_attempts,
                                not_available: false,
                            });
                            events.message_in(
                                "success",
                                lang, |l| t(
                                    l,
                                    format!("✓ All Tests Passed!\n\nCommand: {cmd}\nOutput:\n{}", tail(&test_output, 1500)),
                                    format!("✓ Testler Başarıyla Geçti!\n\nKomut: {cmd}\nÇıktı:\n{}", tail(&test_output, 1500)),
                                ),
                            );
                            test_approved = true;
                            out.tests_passed = Some(true);
                            break;
                        } else {
                            events.emit(CouncilEvent::TestResult {
                                passed: false,
                                skipped: false,
                                command: Some(cmd.clone()),
                                exit_code: Some(run.code),
                                output_tail: tail(&test_output, 2000),
                                attempt: test_attempt,
                                max_attempts: max_test_attempts,
                                not_available: false,
                            });
                            events.message_in(
                                "error",
                                lang, |l| t(
                                    l,
                                    format!("✗ Tests Failed (Exit Code: {})\n\n{}", run.code, tail(&test_output, 2000)),
                                    format!("✗ Testler Başarısız Oldu (Çıkış Kodu: {})\n\n{}", run.code, tail(&test_output, 2000)),
                                ),
                            );
                            test_feedback = tail(&test_output, FEEDBACK_CHARS);
                            test_attempt += 1;
                        }
                    }
                    Gated::Done(Err(e)) => {
                        let et = proc_err_text(&e, cmd, secs);
                        events.message_in("warn", lang, |l| t(l, format!("Exception while running tests: {et}"), format!("Test çalıştırılırken istisna oluştu: {et}")));
                        // the next tester / the fixing developer must see why the run failed (not an empty block)
                        test_feedback = et;
                        test_attempt += 1;
                    }
                }
            } else {
                // nothing ran, so nothing passed
                events.emit(CouncilEvent::TestResult {
                    passed: false,
                    skipped: true,
                    command: None,
                    exit_code: None,
                    output_tail: String::new(),
                    attempt: test_attempt,
                    max_attempts: max_test_attempts,
                    not_available: false,
                });
                events.message_in(
                    "info",
                    lang, |l| t(l, "No automated test runner detected; no tests were run.", "Otomatik test komutu bulunamadı; hiçbir test çalıştırılmadı."),
                );
                test_approved = true;
                break;
            }
        }

        if !test_approved {
            out.tests_passed = Some(false);
            let fb = head(&test_feedback, 200);
            let swapped = self.coder_pool.candidates.len() > 1;
            if swapped {
                coder = self.coder_pool.swap_to_next(|l| t(l, format!("Tests failed after 3 attempts: {fb}"), format!("Testler 3 denemede geçmedi: {fb}")), lang, events);
            }
            let cn = coder.name();
            events.message_in(
                "warn",
                lang, |l| if swapped {
                    t(l, format!("New Coder ({cn}) is stepping in to resolve test failures..."), format!("Yeni Coder ({cn}) test hatalarını çözmek için devreye giriyor..."))
                } else {
                    t(l, format!("{cn} is stepping in to resolve test failures..."), format!("{cn} test hatalarını çözmek için devreye giriyor..."))
                },
            );
            events.emit_in(lang, |l| CouncilEvent::PhaseStarted {
                phase: 3,
                name: t(l, "Test fix", "Test düzeltme"),
                attempt: 1,
                max_attempts: 1,
                agent_id: coder.id(),
                agent_name: cn.clone(),
                message: t(l, format!("🔧 {cn} is resolving test failures..."), format!("🔧 {cn} test hatalarını gideriyor...")),
            });
            let fix_resp = self
                .exec(
                    &coder,
                    &t(
                        lang,
                        format!("Tests failed with the following output:\n{test_feedback}\nPlease inspect and fix the code."),
                        format!("Testler şu hatayla başarısız oldu:\n{test_feedback}\nLütfen kodu açarak düzelt."),
                    ),
                    path,
                    true,
                    "coder",
                    lang,
                    cancel,
                )
                .await;
            let mut fix_resp = fix_resp;
            if cancel.is_cancelled() && !fix_resp.usable() {
                fix_resp.cancelled = true;
            }
            let stopped = fix_resp.cancelled;
            events.emit(agent_output(3, fix_resp));
            if stopped {
                return self.cancelled(events, out, lang);
            }
        }

        // ============ STAGE 4: UI / FRONTEND BUILD CHECK (max 3 retries) ============
        events.message_in("info", lang, |l| t(l, "═══ [4/5] UI & FRONTEND BUILD VERIFICATION ═══", "═══ [4/5] ARAYÜZ DERLEME DOĞRULAMASI ═══"));
        let ui_cmd = detect_ui_build_command(path);

        if let Some(ui_cmd) = &ui_cmd {
            events.message_in("info", lang, |l| t(l, format!("📱 UI Build Command Detected: {ui_cmd}"), format!("📱 Arayüz derleme komutu bulundu: {ui_cmd}")));
            let mut ui_attempt: u32 = 1;
            let max_ui_attempts: u32 = 3;
            let mut ui_approved = false;
            while ui_attempt <= max_ui_attempts && !ui_approved {
                if cancel.is_cancelled() {
                    return self.cancelled(events, out, lang);
                }
                events.emit_in(lang, |l| CouncilEvent::PhaseStarted {
                    phase: 4,
                    name: t(l, "UI Build", "Arayüz Derlemesi"),
                    attempt: ui_attempt,
                    max_attempts: max_ui_attempts,
                    agent_id: String::new(),
                    agent_name: String::new(),
                    message: t(
                        l,
                        format!("🖥️ Running UI / frontend build test ({ui_attempt}/{max_ui_attempts})..."),
                        format!("🖥️ Arayüz derlemesi çalıştırılıyor ({ui_attempt}/{max_ui_attempts})..."),
                    ),
                });
                match self.run_gated("ui_build", ui_cmd, path, self.env.test_timeout, cancel).await {
                    Gated::Denied => {
                        events.emit(CouncilEvent::BuildResult {
                            passed: false,
                            skipped: true,
                            command: Some(ui_cmd.clone()),
                            exit_code: None,
                            output_tail: String::new(),
                            attempt: ui_attempt,
                            max_attempts: max_ui_attempts,
                            not_available: false,
                        });
                        events.message_in("warn", lang, |l| t(l, "UI build was not confirmed; UI stage skipped.", "Arayüz derlemesi onaylanmadı; bu aşama atlandı."));
                        ui_denied = true;
                        ui_approved = true;
                    }
                    Gated::Done(Err(ProcError::Cancelled)) => return self.cancelled(events, out, lang),
                    Gated::Done(Ok(ui_run)) => {
                        let ui_output = combined(&ui_run);
                        if ui_run.code != 0 && command_missing(&ui_run) {
                            events.emit(CouncilEvent::BuildResult {
                                passed: false,
                                skipped: true,
                                command: Some(ui_cmd.clone()),
                                exit_code: Some(ui_run.code),
                                output_tail: tail(&ui_output, 300),
                                attempt: ui_attempt,
                                max_attempts: max_ui_attempts,
                                not_available: true,
                            });
                            events.message_in(
                                "warn",
                                lang, |l| t(
                                    l,
                                    format!("UI build command not available ({ui_cmd}). The build was not run."),
                                    format!("Arayüz derleme komutu bulunamadı ({ui_cmd}). Derleme çalıştırılmadı."),
                                ),
                            );
                            out.ui_build_not_run = true;
                            ui_approved = true;
                            continue;
                        }
                        if ui_run.code == 0 {
                            events.emit(CouncilEvent::BuildResult {
                                passed: true,
                                skipped: false,
                                command: Some(ui_cmd.clone()),
                                exit_code: Some(0),
                                output_tail: tail(&ui_output, 1000),
                                attempt: ui_attempt,
                                max_attempts: max_ui_attempts,
                                not_available: false,
                            });
                            events.message_in(
                                "success",
                                lang, |l| t(
                                    l,
                                    format!("✓ UI / Frontend Build Passed!\n\nCommand: {ui_cmd}\n{}", tail(&ui_output, 1000)),
                                    format!("✓ Arayüz derlemesi başarılı!\n\nKomut: {ui_cmd}\n{}", tail(&ui_output, 1000)),
                                ),
                            );
                            ui_approved = true;
                            out.ui_build_passed = Some(true);
                        } else {
                            events.emit(CouncilEvent::BuildResult {
                                passed: false,
                                skipped: false,
                                command: Some(ui_cmd.clone()),
                                exit_code: Some(ui_run.code),
                                output_tail: tail(&ui_output, 1500),
                                attempt: ui_attempt,
                                max_attempts: max_ui_attempts,
                                not_available: false,
                            });
                            events.message_in(
                                "error",
                                lang, |l| t(
                                    l,
                                    format!("✗ UI Build Failed (Attempt {ui_attempt}/{max_ui_attempts})\n\n{}", tail(&ui_output, 1500)),
                                    format!("✗ Arayüz derlemesi başarısız (Deneme {ui_attempt}/{max_ui_attempts})\n\n{}", tail(&ui_output, 1500)),
                                ),
                            );
                            let cn = coder.name();
                            events.message_in("warn", lang, |l| t(l, format!("🔧 {cn} is fixing the UI build error..."), format!("🔧 {cn} arayüz derleme hatasını düzeltiyor...")));
                            let r = self
                                .exec(
                                    &coder,
                                    &t(
                                        lang,
                                        format!("UI / build check failed with the following error:\n{}\nPlease fix the files.", tail(&ui_output, FEEDBACK_CHARS)),
                                        format!("Arayüz derlemesi şu hatayla başarısız oldu:\n{}\nLütfen dosyaları açarak düzelt.", tail(&ui_output, FEEDBACK_CHARS)),
                                    ),
                                    path,
                                    true,
                                    "coder",
                                    lang,
                                    cancel,
                                )
                                .await;
                            events.emit(agent_output(4, r));
                            ui_attempt += 1;
                        }
                    }
                    Gated::Done(Err(e)) => {
                        let et = proc_err_text(&e, ui_cmd, secs);
                        events.message_in("warn", lang, |l| t(l, format!("Error during UI check: {et}"), format!("UI testinde hata: {et}")));
                        ui_attempt += 1;
                    }
                }
            }
            if !ui_approved {
                out.ui_build_passed = Some(false);
                events.message_in("error", lang, |l| t(l, "⚠️ UI build check did not pass after 3 attempts.", "⚠️ Arayüz derlemesi 3 denemede geçemedi."));
            }
        } else {
            events.message_in(
                "info",
                lang, |l| t(
                    l,
                    "No separate UI build script found; UI stage complete.",
                    "Bu projede ayrı bir arayüz derleme komutu bulunamadı; arayüz aşaması tamamlandı.",
                ),
            );
        }

        // Stopped while a developer was fixing the last test / build failure: that is a stop, not a "partial" result.
        if cancel.is_cancelled() {
            return self.cancelled(events, out, lang);
        }

        // A run whose tests or build failed (or could not run) is not a success, and nothing unverified is deployed.
        let (tests_failed, tests_not_run, ui_failed, ui_not_run) = (out.tests_passed == Some(false), out.tests_not_run, out.ui_build_passed == Some(false), out.ui_build_not_run);
        let problems = |l: Lang| {
            let mut problems: Vec<String> = vec![];
            if tests_failed {
                problems.push(t(l, "the tests failed", "testler geçmedi"));
            }
            if tests_not_run {
                problems.push(t(l, "the test command is not available, so the tests did not run", "test komutu bulunamadığı için testler çalışmadı"));
            }
            if ui_failed {
                problems.push(t(l, "the UI build failed", "arayüz derlemesi başarısız oldu"));
            }
            if ui_not_run {
                problems.push(t(l, "the UI build command is not available, so the build did not run", "arayüz derleme komutu bulunamadığı için derleme çalışmadı"));
            }
            problems
        };
        if !problems(lang).is_empty() {
            let deploy_cmd = detect_deploy_command(path);
            if deploy_cmd.is_some() {
                events.emit(CouncilEvent::DeployResult { success: false, skipped: true, command: deploy_cmd, exit_code: None, output_tail: String::new() });
            }
            out.success = false;
            out.deploy_skipped = true;
            out.status = "partial".into();
            let msg = |l: Lang| {
                let list = problems(l).join("; ");
                t(
                l,
                format!("Finished with problems: {list}. The changes are saved in the project but not verified, and nothing was deployed."),
                format!("Sorunlarla tamamlandı: {list}. Değişiklikler projede kayıtlı ancak doğrulanmadı; hiçbir şey yayınlanmadı."),
            )
            };
            events.message_in("warn", lang, msg);
            return self.finish(events, out, lang, msg);
        }

        // ============ STAGE 5: DEPLOYMENT (always behind the confirmation gate) ============
        events.message_in("info", lang, |l| t(l, "═══ [5/5] DEPLOYMENT STAGE ═══", "═══ [5/5] YAYINLAMA AŞAMASI ═══"));
        let deploy_cmd = detect_deploy_command(path);
        // What really happened in each stage (a skipped review or test run is never reported as passed).
        let (review_skipped, tests_passed, ui_passed) = (out.review_skipped, out.tests_passed == Some(true), out.ui_build_passed == Some(true));
        let stages = |l: Lang| stage_report(l, review_skipped, tests_passed, tests_denied, test_writing, ui_passed, ui_denied);
        let fully_verified = !out.review_skipped && out.tests_passed == Some(true) && out.ui_build_passed != Some(false) && !ui_denied && test_writing.is_none();

        if let Some(deploy_cmd) = deploy_cmd {
            events.message_in("success", lang, |l| {
                let stages = stages(l);
                t(
                    l,
                    format!("✓ Verification stages finished.\n{stages}\n\nDeploy Command: `{deploy_cmd}`\n\nStarting deployment..."),
                    format!("✓ Doğrulama aşamaları tamamlandı.\n{stages}\n\nYayınlama komutu: `{deploy_cmd}`\n\nYayınlama başlatılıyor..."),
                )
            });
            events.emit_in(lang, |l| CouncilEvent::PhaseStarted {
                phase: 5,
                name: t(l, "Deploy", "Yayınlama"),
                attempt: 1,
                max_attempts: 1,
                agent_id: String::new(),
                agent_name: String::new(),
                message: t(l, format!("🚀 Running deploy command ({deploy_cmd})..."), format!("🚀 Yayınlama komutu çalıştırılıyor ({deploy_cmd})...")),
            });
            match self.run_gated("deploy", &deploy_cmd, path, self.env.deploy_timeout, cancel).await {
                Gated::Denied => {
                    events.emit(CouncilEvent::DeployResult { success: false, skipped: true, command: Some(deploy_cmd.clone()), exit_code: None, output_tail: String::new() });
                    out.success = true;
                    out.deploy_skipped = true;
                    let msg = |l: Lang| if fully_verified {
                        t(
                            l,
                            "Deployment was not confirmed and has been skipped. All changes are saved and verified locally.",
                            "Yayınlama onaylanmadı ve atlandı. Değişiklikler yerel olarak kayıtlı ve doğrulanmış durumda.",
                        )
                    } else {
                        let stages = stages(l);
                        t(
                            l,
                            format!("Deployment was not confirmed and has been skipped. The changes are saved in the project.\n{stages}"),
                            format!("Yayınlama onaylanmadı ve atlandı. Değişiklikler projede kayıtlı.\n{stages}"),
                        )
                    };
                    events.message_in("warn", lang, msg);
                    self.finish(events, out, lang, msg)
                }
                Gated::Done(Err(ProcError::Cancelled)) => self.cancelled(events, out, lang),
                Gated::Done(Ok(run)) => {
                    let o = combined(&run);
                    if run.code == 0 {
                        events.emit(CouncilEvent::DeployResult { success: true, skipped: false, command: Some(deploy_cmd), exit_code: Some(0), output_tail: tail(&o, 2000) });
                        let msg = |l: Lang| t(l, format!("🎉 DEPLOYMENT COMPLETED SUCCESSFULLY!\n\n{}", tail(&o, 2000)), format!("🎉 YAYINLAMA BAŞARIYLA TAMAMLANDI!\n\n{}", tail(&o, 2000)));
                        events.message_in("success", lang, msg);
                        out.success = true;
                        out.deployed = true;
                        self.finish(events, out, lang, msg)
                    } else {
                        events.emit(CouncilEvent::DeployResult { success: false, skipped: false, command: Some(deploy_cmd), exit_code: Some(run.code), output_tail: tail(&o, 2000) });
                        let msg = |l: Lang| t(l, format!("❌ Deployment Failed (Exit Code: {})\n\n{}", run.code, tail(&o, 2000)), format!("❌ Yayınlama başarısız (Çıkış kodu: {})\n\n{}", run.code, tail(&o, 2000)));
                        events.message_in("error", lang, msg);
                        out.success = false;
                        self.finish(events, out, lang, msg)
                    }
                }
                Gated::Done(Err(e)) => {
                    let et = proc_err_text(&e, &deploy_cmd, self.env.deploy_timeout.as_secs());
                    events.emit(CouncilEvent::DeployResult { success: false, skipped: false, command: Some(deploy_cmd), exit_code: None, output_tail: et.clone() });
                    let msg = |l: Lang| t(l, format!("Deployment execution error: {et}"), format!("Yayınlama çalıştırılamadı: {et}"));
                    events.message_in("error", lang, msg);
                    out.success = false;
                    self.finish(events, out, lang, msg)
                }
            }
        } else {
            let msg = |l: Lang| {
                let stages = stages(l);
                if fully_verified {
                t(
                    l,
                    format!("🎉 ALL IMPLEMENTATION, REVIEW, AND TEST STAGES COMPLETED!\n\n{stages}\n• Status: All changes are saved and verified in your project workspace.\n(No deploy.sh found in project root; finalized with local verification.)"),
                    format!("🎉 GELİŞTİRME, İNCELEME VE TEST AŞAMALARININ HEPSİ TAMAMLANDI!\n\n{stages}\n• Durum: Değişiklikler projenizde kayıtlı ve doğrulanmış durumdadır.\n(Projede deploy.sh olmadığı için yayınlama adımı yerel onayla tamamlandı.)"),
                )
            } else {
                t(
                    l,
                    format!("Implementation finished.\n\n{stages}\n• Status: The changes are saved in your project workspace; the stages marked above were not verified.\n(No deploy.sh found in project root.)"),
                    format!("Uygulama tamamlandı.\n\n{stages}\n• Durum: Değişiklikler projenizde kayıtlı; yukarıda belirtilen aşamalar doğrulanmadı.\n(Projede deploy.sh bulunmadı.)"),
                )
            }
            };
            events.message_in("success", lang, msg);
            out.success = true;
            self.finish(events, out, lang, msg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_commands() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        assert_eq!(detect_test_command(p), None);
        assert_eq!(detect_ui_build_command(p), None);
        assert_eq!(detect_deploy_command(p), None);
        std::fs::write(p.join("go.mod"), "").unwrap();
        assert_eq!(detect_test_command(p).as_deref(), Some("go test ./..."));
        std::fs::write(p.join("Cargo.toml"), "").unwrap();
        assert_eq!(detect_test_command(p).as_deref(), Some("cargo test"));
        // a package.json without scripts (or with npm's placeholder test script) has nothing to run
        std::fs::write(p.join("package.json"), "{}").unwrap();
        assert_eq!(detect_test_command(p).as_deref(), Some("cargo test"));
        assert_eq!(detect_ui_build_command(p), None);
        std::fs::write(p.join("package.json"), r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#).unwrap();
        assert_eq!(detect_test_command(p).as_deref(), Some("cargo test"));
        std::fs::write(p.join("package.json"), "not json").unwrap();
        assert_eq!(detect_test_command(p).as_deref(), Some("cargo test"));
        std::fs::write(p.join("package.json"), r#"{"scripts":{"test":"vitest run","build":"vite build"}}"#).unwrap();
        assert_eq!(detect_test_command(p).as_deref(), Some("npm test"));
        assert_eq!(detect_ui_build_command(p).as_deref(), Some("npm run build"));
        // a Rust / JS style tests/ folder is not a pytest project ...
        std::fs::create_dir(p.join("tests")).unwrap();
        std::fs::write(p.join("tests/flows.rs"), "").unwrap();
        assert_eq!(detect_test_command(p).as_deref(), Some("npm test"));
        // ... Python test files are
        std::fs::write(p.join("tests/test_app.py"), "").unwrap();
        assert_eq!(detect_test_command(p).as_deref(), Some("pytest"));
        std::fs::create_dir_all(p.join("frontend")).unwrap();
        std::fs::write(p.join("frontend/package.json"), "{}").unwrap();
        assert_eq!(detect_ui_build_command(p).as_deref(), Some("npm run build"), "frontend/ without a build script is skipped");
        std::fs::write(p.join("frontend/package.json"), r#"{"scripts":{"build":"vite build"}}"#).unwrap();
        assert_eq!(detect_ui_build_command(p).as_deref(), Some("npm --prefix frontend run build"));
        std::fs::create_dir_all(p.join("portal/frontend")).unwrap();
        std::fs::write(p.join("portal/frontend/package.json"), r#"{"scripts":{"build":"vite build"}}"#).unwrap();
        assert_eq!(detect_ui_build_command(p).as_deref(), Some("npm --prefix portal/frontend run build"));
        std::fs::write(p.join("deploy.sh"), "echo hi").unwrap();
        assert_eq!(detect_deploy_command(p).as_deref(), Some("./deploy.sh"));
        std::fs::write(p.join("deploy.sh"), "ENV=prod run").unwrap();
        assert_eq!(detect_deploy_command(p).as_deref(), Some("./deploy.sh prod"));
    }

    #[test]
    fn detect_test_sh_and_screenshot_script() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("test.sh"), "").unwrap();
        assert_eq!(detect_test_command(d.path()).as_deref(), Some("./test.sh"));
        std::fs::create_dir(d.path().join("scripts")).unwrap();
        std::fs::write(d.path().join("scripts/capture_portal_screenshots.py"), "").unwrap();
        assert_eq!(detect_ui_build_command(d.path()).as_deref(), Some("python3 scripts/capture_portal_screenshots.py"));
    }

    #[test]
    fn coder_pool_order_and_wrap() {
        // every CLI "installed" (a file exists at its override path), so the order does not depend on this machine
        let d = tempfile::tempdir().unwrap();
        let mut env = CouncilEnv::default();
        for m in crate::agents::agent_metas() {
            let f = d.path().join(m.id);
            std::fs::write(&f, "").unwrap();
            env.bin_overrides.insert(m.id.to_string(), f);
        }
        let r = Roster::new(Arc::new(env));
        let mut pool = CoderPool::new("codex", &r);
        let ids: Vec<_> = pool.candidates.iter().map(|m| m.id()).collect();
        assert_eq!(ids, ["codex", "cursor", "agy", "grok", "claude"]);
        let pool2 = CoderPool::new("qwen", &r);
        assert_eq!(pool2.candidates[0].id(), "qwen");
        assert_eq!(pool2.candidates.len(), 6);
        let (o, n) = pool.advance();
        assert_eq!((o.id().as_str(), n.id().as_str()), ("codex", "cursor"));
        for _ in 0..4 {
            pool.advance();
        }
        assert_eq!(pool.current().id(), "codex");
    }

    #[test]
    fn coder_pool_skips_fallback_clis_that_are_not_installed() {
        let d = tempfile::tempdir().unwrap();
        let mut env = CouncilEnv::default();
        for m in crate::agents::agent_metas() {
            env.bin_overrides.insert(m.id.to_string(), d.path().join("missing").join(m.id));
        }
        let f = d.path().join("agy");
        std::fs::write(&f, "").unwrap();
        env.bin_overrides.insert("agy".into(), f);
        let r = Roster::new(Arc::new(env));
        let ids: Vec<_> = CoderPool::new("codex", &r).candidates.iter().map(|m| m.id()).collect();
        assert_eq!(ids, ["codex", "agy"]);
        // CLI agents switched off: only the primary stays
        let off = Roster::new(Arc::new(CouncilEnv::default().without_cli()));
        assert_eq!(CoderPool::new("model:a/b", &off).candidates.len(), 1);
    }

    #[test]
    fn reviewer_never_current_coder() {
        let env = Arc::new(CouncilEnv::default());
        let rc = RoleConfig::default();
        let ex = PlanExecutor::new(env.clone(), Arc::new(DenyAllGate), rc);
        let roster = Roster::new(env);
        assert_eq!(ex.get_reviewer(&roster.resolve("codex").unwrap()).id(), "cursor");
        assert_eq!(ex.get_reviewer(&roster.resolve("cursor").unwrap()).id(), "grok");
        for id in ["claude", "codex", "cursor", "agy", "grok", "qwen", "muse", "hermes"] {
            assert_ne!(ex.get_reviewer(&roster.resolve(id).unwrap()).id(), id);
        }
    }

    #[test]
    fn review_verdicts() {
        assert!(review_approved("STATUS: APPROVED\nlooks good"));
        assert!(review_approved("**STATUS:** APPROVED"));
        assert!(review_approved("Status: approved"));
        assert!(!review_approved("STATUS: REJECTED\n1. fix it"));
        assert!(!review_approved("STATUS: NOT APPROVED"));
        // the first status line wins, later quotes do not flip it
        assert!(review_approved("STATUS: APPROVED\nEarlier this was STATUS: REJECTED, now fixed."));
        assert!(!review_approved("STATUS: REJECTED\nOnce fixed it will be STATUS: APPROVED."));
        // no status line: a bare verdict word near the top
        assert!(review_approved("Approved. Nice work."));
        assert!(!review_approved("Not approved: missing tests"));
        assert!(!review_approved("Disapproved: the plan was ignored"));
        assert!(!review_approved("Unapproved changes found"));
        assert!(!review_approved("Looks mostly fine but needs work"));
        assert!(!review_approved(""));
    }

    #[test]
    fn stage_report_never_claims_skipped_stages_passed() {
        let r = stage_report(Lang::En, true, false, true, None, false, false);
        assert!(r.contains("Code Review: Skipped") && r.contains("Tests: Not run (not confirmed)") && r.contains("UI Build: Not run (no UI build script"), "{r}");
        assert!(!r.contains("Passed") && !r.contains("Approved"));
        let ok = stage_report(Lang::Tr, false, true, false, None, true, false);
        assert!(ok.contains("Kod İncelemesi: Onaylandı") && ok.contains("Testler: Geçti") && ok.contains("Arayüz Derlemesi: Geçti"), "{ok}");
        assert!(!ok.contains("Code Review") && !ok.contains("UI"), "Turkish report without English stage names: {ok}");
    }

    #[test]
    fn char_helpers() {
        assert_eq!(head("héllo", 2), "hé");
        assert_eq!(tail("héllo", 2), "lo");
        assert_eq!(tail("ab", 5), "ab");
    }
}

#[cfg(test)]
mod write_gate_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Rec {
        actions: std::sync::Mutex<Vec<(String, String)>>,
        allow: bool,
        asked: AtomicUsize,
    }
    #[async_trait]
    impl ExecutionGate for Rec {
        async fn confirm(&self, action: &str, detail: &str) -> bool {
            self.asked.fetch_add(1, Ordering::SeqCst);
            self.actions.lock().unwrap().push((action.into(), detail.into()));
            self.allow
        }
    }

    /// Finding 7: starting an agent in write mode asks the gate first ("agent_write", naming agent + folder),
    /// once per agent and folder; a denial means the agent is never started.
    #[tokio::test]
    async fn write_mode_requires_agent_write_confirmation() {
        let env = Arc::new(CouncilEnv::default());
        let gate = Arc::new(Rec { actions: Default::default(), allow: true, asked: AtomicUsize::new(0) });
        let ex = PlanExecutor::new(env.clone(), gate.clone(), RoleConfig::default());
        let m = Roster::new(env.clone()).resolve("claude").unwrap();
        let dir = std::path::Path::new("proj-folder");
        assert!(ex.confirm_agent_write(&m, dir).await);
        assert!(ex.confirm_agent_write(&m, dir).await); // cached
        assert_eq!(gate.asked.load(Ordering::SeqCst), 1);
        let (action, detail) = gate.actions.lock().unwrap()[0].clone();
        assert_eq!(action, "agent_write");
        assert!(detail.contains("proj-folder") && detail.to_lowercase().contains("claude") && detail.contains("--dangerously-skip-permissions"), "{detail}");

        let deny = Arc::new(Rec { actions: Default::default(), allow: false, asked: AtomicUsize::new(0) });
        let ex = PlanExecutor::new(env.clone(), deny.clone(), RoleConfig::default());
        let r = ex.exec(&m, "do it", dir, true, "coder", Lang::En, &CancellationToken::new()).await;
        assert!(!r.success && r.error.unwrap().contains("not confirmed"));
        assert_eq!(deny.asked.load(Ordering::SeqCst), 1);
        // read mode never asks
        let _ = ex.exec(&m, "review", dir, false, "reviewer", Lang::En, &CancellationToken::new()).await;
        assert_eq!(deny.asked.load(Ordering::SeqCst), 1);
    }

    /// Stop pressed while a write or command card is open: the card closes as "no", but the stage is stopped, not
    /// "denied", and nothing is remembered as refused.
    #[tokio::test]
    async fn stop_at_an_approval_is_a_stop_not_a_denial() {
        let env = Arc::new(CouncilEnv::default());
        let gate = Arc::new(Rec { actions: Default::default(), allow: false, asked: AtomicUsize::new(0) });
        let ex = PlanExecutor::new(env.clone(), gate.clone(), RoleConfig::default());
        let m = Roster::new(env.clone()).resolve("claude").unwrap();
        let dir = std::path::Path::new("proj-folder");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let r = ex.exec(&m, "do it", dir, true, "coder", Lang::En, &cancel).await;
        assert!(r.cancelled && !r.denied, "{r:?}");
        assert_eq!(r.status(), "cancelled");
        assert!(!ex.write_denied_for(&m, dir));
        assert!(matches!(ex.run_gated("run_tests", "true", dir, Duration::from_secs(1), &cancel).await, Gated::Done(Err(ProcError::Cancelled))));
        // without a stop, a "no" is still a denial
        assert!(matches!(ex.run_gated("run_tests", "true", dir, Duration::from_secs(1), &CancellationToken::new()).await, Gated::Denied));
    }
}

#[cfg(test)]
mod git_args_tests {
    #[test]
    fn git_args_disable_repo_programs() {
        let a = super::git_args(&["diff", "--no-ext-diff"]);
        assert!(a.windows(2).any(|w| w == ["-c", "core.fsmonitor=false"]));
        assert_eq!(&a[a.len() - 2..], ["diff", "--no-ext-diff"]);
    }
}
