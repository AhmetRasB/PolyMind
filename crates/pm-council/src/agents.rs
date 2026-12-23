//! `config.py` (AGENTS_META, binary discovery) + `agents/*.py` (build_command / parse_output / execute).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::i18n::{t, Lang};
use crate::process::{resolve_invocation, run_process, ProcError};

/// `TIMEOUT_SECONDS`
pub const DEFAULT_TIMEOUT_SECS: u64 = 300;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub provider: &'static str,
    pub role: &'static str,
    pub role_en: &'static str,
    pub role_tr: &'static str,
    pub icon: &'static str,
    /// Rich style of the original (e.g. "bold magenta").
    pub style: &'static str,
    pub border_style: &'static str,
    /// Hex colour for the UI.
    pub color: &'static str,
    /// Binary names tried on PATH, in order.
    pub bin_names: &'static [&'static str],
    /// Fallback location relative to the home directory.
    pub fallback_bin: &'static str,
    pub model_flag: &'static str,
    pub default_active: bool,
}

static METAS: [AgentMeta; 8] = [
    AgentMeta {
        id: "claude", name: "Claude Code", provider: "Anthropic",
        role: "Architect & System Analyst", role_en: "Architect & System Analyst", role_tr: "Mimar & Sistem Analisti",
        icon: "🟣", style: "bold magenta", border_style: "magenta", color: "#c026d3",
        bin_names: &["claude"], fallback_bin: ".local/bin/claude", model_flag: "--model", default_active: true,
    },
    AgentMeta {
        id: "codex", name: "OpenAI Codex", provider: "OpenAI",
        role: "Lead Developer & Coding Specialist", role_en: "Lead Developer & Coding Specialist", role_tr: "Geliştirici & Kodlama Uzmanı",
        icon: "🟢", style: "bold green", border_style: "green", color: "#16a34a",
        bin_names: &["codex"], fallback_bin: ".local/bin/codex", model_flag: "-m", default_active: true,
    },
    AgentMeta {
        id: "cursor", name: "Cursor Agent", provider: "Cursor",
        role: "Senior Code Reviewer & Optimizer", role_en: "Senior Code Reviewer & Optimizer", role_tr: "Kıdemli Kod İnceleyici & Optimizasyon",
        icon: "🔵", style: "bold cyan", border_style: "cyan", color: "#06b6d4",
        bin_names: &["cursor-agent", "cursor"], fallback_bin: ".local/bin/cursor-agent", model_flag: "--model", default_active: true,
    },
    AgentMeta {
        id: "agy", name: "Google Antigravity (Agy)", provider: "Google DeepMind",
        role: "Principal Engineer, QA & Synthesis Lead", role_en: "Principal Engineer, QA & Synthesis Lead", role_tr: "Baş Mühendis, Test & Sentez Lideri",
        icon: "🟡", style: "bold yellow", border_style: "yellow", color: "#eab308",
        bin_names: &["agy"], fallback_bin: ".local/bin/agy", model_flag: "--model", default_active: true,
    },
    AgentMeta {
        id: "grok", name: "xAI Grok", provider: "xAI",
        role: "Security & Edge-Case Analyst", role_en: "Security & Edge-Case Analyst", role_tr: "Güvenlik & Uç Durum Analisti",
        icon: "🔴", style: "bold red", border_style: "red", color: "#ef4444",
        bin_names: &["grok"], fallback_bin: ".grok/bin/grok", model_flag: "--model", default_active: true,
    },
    AgentMeta {
        id: "qwen", name: "Alibaba Qwen", provider: "Alibaba Cloud",
        role: "Performance & Algorithm Specialist", role_en: "Performance & Algorithm Specialist", role_tr: "Performans & Algoritma Uzmanı",
        icon: "🟠", style: "bold bright_yellow", border_style: "bright_yellow", color: "#f59e0b",
        bin_names: &["qwen"], fallback_bin: ".local/bin/qwen", model_flag: "-m", default_active: false,
    },
    AgentMeta {
        id: "muse", name: "Meta AI Muse", provider: "Meta AI",
        role: "Infrastructure & Framework Specialist", role_en: "Infrastructure & Framework Specialist", role_tr: "Altyapı & Framework Uzmanı",
        icon: "🔷", style: "bold blue", border_style: "blue", color: "#3b82f6",
        bin_names: &["muse"], fallback_bin: ".local/bin/muse", model_flag: "--model", default_active: false,
    },
    AgentMeta {
        id: "hermes", name: "Hermes Agent", provider: "Hermes / Nous",
        role: "Autonomous Integration & Tooling Specialist", role_en: "Autonomous Integration & Tooling Specialist", role_tr: "Otonom Entegrasyon & Araç Uzmanı",
        icon: "⚪", style: "bold white", border_style: "white", color: "#e5e7eb",
        bin_names: &["hermes"], fallback_bin: ".local/bin/hermes", model_flag: "-m", default_active: false,
    },
];

/// `AGENTS_META`, in declaration order.
pub fn agent_metas() -> &'static [AgentMeta] {
    &METAS
}

pub fn agent_meta(id: &str) -> Option<&'static AgentMeta> {
    METAS.iter().find(|m| m.id == id)
}

/// `get_agent_role(agent_id)`: localised role of a CLI agent ("" for unknown ids).
pub fn agent_role(id: &str, lang: Lang) -> String {
    agent_meta(id).map(|m| lang.pick(m.role_en, m.role_tr).to_string()).unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentResponse {
    pub agent_id: String,
    pub name: String,
    pub role: String,
    pub success: bool,
    pub content: String,
    pub execution_time_secs: f64,
    pub error: Option<String>,
    pub is_limited: bool,
    /// The run was stopped by the user (not a failure of the member).
    #[serde(default)]
    pub cancelled: bool,
    /// The user did not allow the member to write to the project folder (it was never started).
    #[serde(default)]
    pub denied: bool,
}

impl AgentResponse {
    /// A response that carries a usable answer.
    pub fn usable(&self) -> bool {
        self.success && !self.content.trim().is_empty()
    }

    /// Wire status: `completed`, `limited`, `cancelled`, `denied` or `failed`.
    pub fn status(&self) -> &'static str {
        if self.denied {
            "denied"
        } else if self.cancelled {
            "cancelled"
        } else if self.is_limited {
            "limited"
        } else if self.usable() {
            "completed"
        } else {
            "failed"
        }
    }
}

/// Short, human error text for a member failure: no stack traces, no prompt, no project path.
pub fn friendly_error(raw: &str, name: &str, project_dir: &Path, lang: Lang) -> String {
    let lower = raw.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
    let single_line = raw.trim().lines().count() <= 1;
    if has(&["enoent", "os error 2", "program not found", "is not recognized as", "cannot find the file"]) || (single_line && lower.contains("no such file or directory")) || (lower.contains("spawn") && lower.contains("error")) {
        return t(
            lang,
            format!("{name} could not be started. Check that it is installed."),
            format!("{name} başlatılamadı. Kurulu olduğundan emin olun."),
        );
    }
    if has(&["eacces", "permission denied"]) {
        return t(lang, format!("{name} could not be started (permission denied)."), format!("{name} başlatılamadı (izin reddedildi)."));
    }
    if is_auth_failure(&lower) {
        return t(lang, format!("{name} is not signed in. Sign in to it, then try again."), format!("{name} için oturum açılmamış. Oturum açıp tekrar deneyin."));
    }
    let stacky = has(&["\n    at ", "node:internal", "emitted 'error' event", "spawnargs", "traceback (most recent call last)", "panicked at", "stack backtrace"])
        || raw.lines().any(|l| l.trim_start().starts_with("at ") && l.contains('('));
    let first = raw.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if stacky || first.is_empty() {
        return t(lang, format!("{name} stopped with an error."), format!("{name} bir hatayla durdu."));
    }
    shorten(first, project_dir, 160)
}

/// Single line, project path and home folder masked, capped at `max` characters.
pub fn shorten(text: &str, project_dir: &Path, max: usize) -> String {
    let mut s = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
    let dir = project_dir.display().to_string();
    if dir.len() > 1 {
        s = s.replace(&dir, "the project folder");
        if let Ok(c) = project_dir.canonicalize() {
            s = s.replace(&c.display().to_string(), "the project folder");
        }
    }
    if let Some(h) = dirs::home_dir() {
        let h = h.display().to_string();
        if h.len() > 1 {
            s = s.replace(&h, "~");
        }
    }
    if s.chars().count() > max {
        s = s.chars().take(max.saturating_sub(1)).collect::<String>() + "…";
    }
    s
}

/// The text says the CLI is not signed in / not authorised (`lower` is lower-cased).
fn is_auth_failure(lower: &str) -> bool {
    [
        "not logged in", "please run /login", "run /login", "invalid api key", "invalid x-api-key", "authentication required", "authentication_error",
        "not authenticated", "not signed in", "login required", "oauth token has expired", "401 unauthorized", "please log in", "please sign in",
        "run 'agent login'", "invalid authentication credentials",
    ]
    .iter()
    .any(|n| lower.contains(n))
}

/// Result of `parse_output`: `(success, content, error, is_limited)`.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedOutput {
    pub success: bool,
    pub content: String,
    pub error: Option<String>,
    pub is_limited: bool,
}

impl ParsedOutput {
    fn ok(content: String) -> Self {
        Self { success: true, content, error: None, is_limited: false }
    }
    fn fail(error: impl Into<String>) -> Self {
        Self { success: false, content: String::new(), error: Some(error.into()), is_limited: false }
    }
    fn limited(error: impl Into<String>) -> Self {
        Self { success: false, content: String::new(), error: Some(error.into()), is_limited: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BinLocation {
    pub path: PathBuf,
    /// True when found on PATH or at the fallback location.
    pub found: bool,
}

fn fallback_candidates(p: &Path) -> Vec<PathBuf> {
    let mut v = vec![p.to_path_buf()];
    if cfg!(windows) {
        for ext in ["exe", "cmd", "bat"] {
            let mut s = p.as_os_str().to_os_string();
            s.push(".");
            s.push(ext);
            v.push(PathBuf::from(s));
        }
    }
    v
}

/// Binary discovery like `config.py`: `shutil.which(...)` for each name, else `~/<fallback>`. `overrides` (agent id
/// -> path) takes precedence. The lookup uses the augmented PATH (the process PATH plus the usual install folders),
/// so an app started from Finder finds the same CLIs as Accounts and the CLI providers (S1-24, S1-25).
pub fn discover_bin(id: &str, overrides: &HashMap<String, PathBuf>) -> Option<BinLocation> {
    let home = dirs::home_dir().unwrap_or_default();
    let path = crate::process::augmented_path_from(std::env::var_os("PATH").as_deref(), Some(&home));
    discover_bin_in(id, overrides, &path, &home)
}

/// [`discover_bin`] with the search PATH and home folder given.
pub fn discover_bin_in(id: &str, overrides: &HashMap<String, PathBuf>, path: &std::ffi::OsStr, home: &Path) -> Option<BinLocation> {
    let meta = agent_meta(id)?;
    if let Some(p) = overrides.get(id) {
        return Some(BinLocation { found: p.exists(), path: p.clone() });
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    for name in meta.bin_names {
        if let Ok(p) = which::which_in(name, Some(path), &cwd) {
            return Some(BinLocation { path: p, found: true });
        }
    }
    let fb = home.join(meta.fallback_bin);
    for c in fallback_candidates(&fb) {
        if c.is_file() {
            return Some(BinLocation { path: c, found: true });
        }
    }
    Some(BinLocation { path: fb, found: false })
}

/// Model pinning: configured model first, then `AGENT_COUNCIL_MODEL_<ID>`; empty = none.
pub fn resolve_model(id: &str, configured: &HashMap<String, String>, lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    configured
        .get(id)
        .cloned()
        .filter(|s| !s.is_empty())
        .or_else(|| lookup(&format!("AGENT_COUNCIL_MODEL_{}", id.to_uppercase())).filter(|s| !s.is_empty()))
}

/// Command-line cost of `c`: bytes on Unix (Linux caps one argument at 128 KiB); UTF-16 units plus the escaping of
/// quotes and backslashes on Windows (the whole command line is capped at 32767 units, 8191 through `cmd.exe`).
fn arg_char_cost(c: char) -> usize {
    if cfg!(windows) {
        c.len_utf16() + usize::from(c == '"' || c == '\\')
    } else {
        c.len_utf8()
    }
}

fn arg_cost(s: &str) -> usize {
    s.chars().map(arg_char_cost).sum()
}

/// Fit `prompt` into `budget` (see [`arg_char_cost`]) by leaving out its middle: the role, project and task at the
/// top and the instructions at the bottom stay. A prompt that already fits is returned unchanged.
pub fn fit_prompt(prompt: &str, budget: usize) -> std::borrow::Cow<'_, str> {
    if arg_cost(prompt) <= budget {
        return std::borrow::Cow::Borrowed(prompt);
    }
    let total = prompt.chars().count();
    let marker = |n: usize| format!("\n\n[... {n} characters left out here: the text was too long to pass to the agent ...]\n\n");
    let room = budget.saturating_sub(arg_cost(&marker(total)));
    let (head_room, tail_room) = (room * 2 / 5, room - room * 2 / 5);
    let mut head_len = 0usize;
    let mut used = 0usize;
    for c in prompt.chars() {
        let k = arg_char_cost(c);
        if used + k > head_room {
            break;
        }
        used += k;
        head_len += c.len_utf8();
    }
    let mut tail_start = prompt.len();
    used = 0;
    for (i, c) in prompt.char_indices().rev() {
        let k = arg_char_cost(c);
        if used + k > tail_room || i < head_len {
            break;
        }
        used += k;
        tail_start = i;
    }
    let (head, tail) = (&prompt[..head_len], &prompt[tail_start..]);
    let left_out = total - head.chars().count() - tail.chars().count();
    std::borrow::Cow::Owned(format!("{head}{}{tail}", marker(left_out)))
}

/// One of the 8 AgentCouncil CLI agents.
#[derive(Debug, Clone)]
pub struct CliAgent {
    pub meta: &'static AgentMeta,
    pub bin_path: PathBuf,
    pub model: Option<String>,
}

impl CliAgent {
    pub fn new(meta: &'static AgentMeta, bin_path: PathBuf, model: Option<String>) -> Self {
        Self { meta, bin_path, model }
    }

    pub fn id(&self) -> &'static str {
        self.meta.id
    }

    pub fn name(&self) -> &'static str {
        self.meta.name
    }

    pub fn installed(&self) -> bool {
        self.bin_path.exists() || which::which(&self.bin_path).is_ok()
    }

    /// `model_args()`: `[flag, slug]` when a model is pinned.
    pub fn model_args(&self) -> Vec<String> {
        match &self.model {
            Some(m) => vec![self.meta.model_flag.to_string(), m.clone()],
            None => vec![],
        }
    }

    /// `build_command(prompt, write_mode)`; element 0 is the binary path.
    pub fn build_command(&self, prompt: &str, write_mode: bool) -> Vec<String> {
        let mut c: Vec<String> = vec![self.bin_path.to_string_lossy().into_owned()];
        let s = |x: &str| x.to_string();
        match self.meta.id {
            "claude" => {
                // Discussion (read) mode must not be able to edit files or run commands: plan mode. Permission checks
                // are only skipped in write mode, which the ExecutionGate ("agent_write") confirmed first.
                if write_mode {
                    c.push(s("--dangerously-skip-permissions"));
                } else {
                    c.extend([s("--permission-mode"), s("plan")]);
                }
                c.extend(self.model_args());
                c.extend([s("-p"), s(prompt)]);
            }
            "codex" => {
                c.push(s("exec"));
                c.extend(self.model_args());
                c.push(s("--skip-git-repo-check"));
                c.extend([s("--sandbox"), s(if write_mode { "workspace-write" } else { "read-only" })]);
                c.push(s(prompt));
            }
            "cursor" => {
                c.push(s("--trust"));
                c.extend(self.model_args());
                if write_mode {
                    c.push(s("--force"));
                }
                c.extend([s("-p"), s(prompt)]);
            }
            "agy" => {
                c.extend(self.model_args());
                if write_mode {
                    c.extend([s("--dangerously-skip-permissions"), s("--mode"), s("accept-edits")]);
                }
                c.extend([s("-p"), s(prompt)]);
            }
            "grok" => {
                c.extend(self.model_args());
                c.extend([s("-p"), s(prompt), s("--permission-mode"), s(if write_mode { "bypassPermissions" } else { "dontAsk" })]);
            }
            "qwen" => {
                c.extend(self.model_args());
                c.extend([s("-p"), s(prompt)]);
            }
            "muse" => {
                c.push(s("exec"));
                c.extend(self.model_args());
                c.push(s(prompt));
            }
            "hermes" => {
                c.extend(self.model_args());
                c.extend([s("-z"), s(prompt)]);
                if write_mode {
                    c.push(s("--yolo")); // only after the "agent_write" confirmation
                }
            }
            _ => {
                c.push(s(prompt));
            }
        }
        c
    }

    /// Room left for the prompt on the command line (see [`arg_char_cost`]), after the program and the other arguments.
    pub fn prompt_budget(&self, write_mode: bool) -> usize {
        let cmd = self.build_command("", write_mode);
        let (prog, args) = resolve_invocation(Path::new(&cmd[0]), &cmd[1..]);
        let ext = prog.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
        let limit: usize = if !cfg!(windows) {
            128 * 1024
        } else if ext == "cmd" || ext == "bat" {
            8191
        } else {
            32767
        };
        let used = arg_cost(&prog.to_string_lossy()) + args.iter().map(|a| arg_cost(a) + 3).sum::<usize>();
        // margin for quoting and, on Unix, the terminating NUL
        limit.saturating_sub(used + 256).max(1024)
    }

    /// `parse_output(stdout, stderr, returncode)`, plus: a short "not signed in" / error message printed on stdout is
    /// a failure (the CLIs print their login errors there, sometimes with exit code 0), never an answer.
    pub fn parse_output(&self, stdout: &str, stderr: &str, returncode: i32, lang: Lang) -> ParsedOutput {
        let p = self.parse_output_raw(stdout, stderr, returncode, lang);
        if !p.success {
            return p;
        }
        let out = stdout.trim();
        let lower = format!("{out}\n{}", stderr.trim()).to_lowercase();
        let short = out.chars().count() < 600 && out.lines().count() <= 6;
        if short && is_auth_failure(&lower) {
            return ParsedOutput::fail(t(lang, format!("{} is not signed in. Sign in to it, then try again.", self.meta.name), format!("{} için oturum açılmamış. Oturum açıp tekrar deneyin.", self.meta.name)));
        }
        if returncode != 0 && out.chars().count() < 300 && out.lines().count() <= 3 && lower.contains("error") {
            return ParsedOutput::fail(out.to_string());
        }
        p
    }

    fn parse_output_raw(&self, stdout: &str, stderr: &str, returncode: i32, lang: Lang) -> ParsedOutput {
        let combined_lower = format!("{stdout}\n{stderr}").to_lowercase();
        let rc_fail = returncode != 0 && stdout.trim().is_empty();
        let err_trim = stderr.trim();
        match self.meta.id {
            "claude" => {
                if combined_lower.contains("session limit") || combined_lower.contains("rate limit") {
                    let combined = format!("{stdout}\n{stderr}");
                    let mut msg = String::new();
                    for line in combined.lines() {
                        let l = line.to_lowercase();
                        if l.contains("session limit") || l.contains("resets") {
                            msg = line.trim().to_string();
                            break;
                        }
                    }
                    if msg.is_empty() {
                        msg = t(lang, "Claude session limit reached.", "Claude oturum limitine ulaşıldı.");
                    }
                    return ParsedOutput::limited(msg);
                }
                if rc_fail {
                    return ParsedOutput::fail(if err_trim.is_empty() {
                        t(lang, format!("Claude exited with unexpected code: {returncode}"), format!("Claude beklenmedik hata koduyla çıktı: {returncode}"))
                    } else {
                        err_trim.to_string()
                    });
                }
                let content = stdout.trim().to_string();
                if content.is_empty() && !err_trim.is_empty() {
                    return ParsedOutput::fail(err_trim);
                }
                ParsedOutput::ok(content)
            }
            "codex" => {
                if rc_fail {
                    return ParsedOutput::fail(if err_trim.is_empty() {
                        t(lang, format!("Codex exited with error code: {returncode}"), format!("Codex hata kodu ile sonlandı: {returncode}"))
                    } else {
                        err_trim.to_string()
                    });
                }
                let raw = stdout;
                let mut clean: String = if let Some(idx) = raw.find("\ncodex\n") {
                    raw[idx + "\ncodex\n".len()..].to_string()
                } else {
                    const PREFIXES: [&str; 10] =
                        ["202", "OpenAI Codex", "--------", "workdir:", "model:", "provider:", "approval:", "sandbox:", "reasoning ", "session id:"];
                    raw.lines().filter(|l| !PREFIXES.iter().any(|p| l.starts_with(p))).collect::<Vec<_>>().join("\n")
                };
                if let Some(i) = clean.rfind("\ntokens used") {
                    clean.truncate(i);
                }
                let clean = clean.trim().to_string();
                if clean.is_empty() {
                    return ParsedOutput::fail(if err_trim.is_empty() { t(lang, "Codex returned an empty response.", "Codex boş yanıt döndürdü.") } else { err_trim.to_string() });
                }
                ParsedOutput::ok(clean)
            }
            id => {
                // cursor, agy, grok, qwen, muse, hermes share one shape.
                let (label, exit_en, exit_tr, empty_en, empty_tr) = match id {
                    "cursor" => (
                        "Cursor Agent",
                        format!("Cursor Agent exited with error code: {returncode}"),
                        format!("Cursor Agent hata kodu ile sonlandı: {returncode}"),
                        "Cursor Agent returned an empty response.",
                        "Cursor Agent boş yanıt döndürdü.",
                    ),
                    "agy" => ("Agy", format!("Agy exited with error code: {returncode}"), format!("Agy hata kodu ile sonlandı: {returncode}"), "Agy returned an empty response.", "Agy boş yanıt döndürdü."),
                    "grok" => ("Grok", format!("Grok error code: {returncode}"), format!("Grok hata kodu: {returncode}"), "Grok returned an empty response.", "Grok boş yanıt döndürdü."),
                    "qwen" => ("Qwen", format!("Qwen error code: {returncode}"), format!("Qwen hata kodu: {returncode}"), "Qwen returned an empty response.", "Qwen boş yanıt döndürdü."),
                    "muse" => ("Muse", format!("Muse error code: {returncode}"), format!("Muse hata kodu: {returncode}"), "Muse returned an empty response.", "Muse boş yanıt döndürdü."),
                    _ => ("Hermes", format!("Hermes error code: {returncode}"), format!("Hermes hata kodu: {returncode}"), "Hermes returned an empty response.", "Hermes boş yanıt döndürdü."),
                };
                let _ = label;
                if let Some(msg) = self.limit_message(&combined_lower, lang) {
                    return ParsedOutput::limited(msg);
                }
                if rc_fail {
                    return ParsedOutput::fail(if err_trim.is_empty() { t(lang, exit_en, exit_tr) } else { err_trim.to_string() });
                }
                let content = stdout.trim().to_string();
                if content.is_empty() {
                    return ParsedOutput::fail(if err_trim.is_empty() { t(lang, empty_en, empty_tr) } else { err_trim.to_string() });
                }
                ParsedOutput::ok(content)
            }
        }
    }

    /// Auth / session / quota detection of the agents that have one (besides claude).
    fn limit_message(&self, combined_lower: &str, lang: Lang) -> Option<String> {
        let has = |needles: &[&str]| needles.iter().any(|n| combined_lower.contains(n));
        match self.meta.id {
            "cursor" if has(&["authentication required", "run 'agent login'"]) => Some(t(
                lang,
                "Cursor Agent session expired or authentication is required.\nFix: run 'cursor-agent login' (or 'agent login') in a terminal to renew the session, or set the CURSOR_API_KEY environment variable.",
                "Cursor Agent oturum süresi dolmuş veya kimlik doğrulaması gerekiyor.\nÇözüm: Terminalde 'cursor-agent login' (veya 'agent login') çalıştırarak oturumu yenileyin, ya da CURSOR_API_KEY ortam değişkenini tanımlayın.",
            )),
            "grok" if has(&["not signed in"]) => Some(t(
                lang,
                "Not signed in to xAI Grok yet. You can sign in with the 'grok login' command.",
                "xAI Grok'a henüz giriş yapılmamış. 'grok login' komutuyla giriş yapabilirsiniz.",
            )),
            "hermes" if has(&["not logged in", "not configured", "select provider"]) => Some(t(
                lang,
                "No valid provider/model selected for Hermes Agent ('hermes setup' or 'hermes model').",
                "Hermes Agent için geçerli sağlayıcı/model seçilmemiş ('hermes setup' veya 'hermes model').",
            )),
            "muse" if has(&["missing meta credentials"]) => Some(t(
                lang,
                "Meta Muse is not authenticated ('muse login' or META_API_KEY required).",
                "Meta Muse kimlik doğrulama yapılmamış ('muse login' veya META_API_KEY gerekiyor).",
            )),
            "qwen" if has(&["no auth type", "not configured"]) => Some(t(
                lang,
                "Authentication is not configured for Alibaba Qwen-Code ('qwen auth' or an API key is required).",
                "Alibaba Qwen-Code için kimlik doğrulama ayarlanmamış ('qwen auth' veya API anahtarı gerekiyor).",
            )),
            _ => None,
        }
    }

    /// `execute(prompt, project_dir, timeout, write_mode)`.
    pub async fn execute(&self, prompt: &str, project_dir: &Path, timeout: Duration, write_mode: bool, lang: Lang, cancel: &CancellationToken) -> AgentResponse {
        // The prompt is a command-line argument: one that is too long would not even start (E2BIG / os error 206).
        let prompt = fit_prompt(prompt, self.prompt_budget(write_mode));
        let cmd = self.build_command(&prompt, write_mode);
        let start = Instant::now();
        let mk = |success: bool, content: String, error: Option<String>, is_limited: bool| AgentResponse {
            agent_id: self.meta.id.to_string(),
            name: self.meta.name.to_string(),
            role: self.meta.role.to_string(),
            success,
            content,
            execution_time_secs: start.elapsed().as_secs_f64(),
            error,
            is_limited,
            cancelled: false,
            denied: false,
        };
        match run_process(Path::new(&cmd[0]), &cmd[1..], project_dir, timeout, cancel).await {
            Ok(o) => {
                let p = self.parse_output(&o.stdout, &o.stderr, o.code, lang);
                let error = p.error.map(|e| if p.is_limited { shorten(&e, project_dir, 300) } else { friendly_error(&e, self.meta.name, project_dir, lang) });
                mk(p.success, p.content, error, p.is_limited)
            }
            Err(ProcError::Timeout) => mk(
                false,
                String::new(),
                Some(t(lang, format!("Timed out ({}s). The agent did not respond.", timeout.as_secs()), format!("Zaman aşımı ({}s). Ajan yanıt vermedi.", timeout.as_secs()))),
                false,
            ),
            Err(ProcError::Cancelled) => {
                let mut r = mk(false, String::new(), Some(t(lang, "Cancelled.", "İptal edildi.")), false);
                r.cancelled = true;
                r
            }
            Err(ProcError::Spawn(e)) => mk(false, String::new(), Some(friendly_error(&e, self.meta.name, project_dir, lang)), false),
        }
    }
}

/// Install status of one CLI agent (for the settings / council setup UI).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAvailability {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub icon: String,
    pub color: String,
    pub role_en: String,
    pub role_tr: String,
    pub default_active: bool,
    pub installed: bool,
    pub bin_path: String,
    pub version: Option<String>,
    /// A binary exists but does not run (broken install): reported as not installed.
    pub broken: bool,
}

/// `--version` of a binary; `None` when it does not run cleanly (spawn failure, non-zero exit, error text).
pub async fn probe_version(path: &Path) -> Option<String> {
    let cancel = CancellationToken::new();
    let out = run_process(path, &["--version".to_string()], &std::env::temp_dir(), Duration::from_secs(8), &cancel).await.ok()?;
    if out.code != 0 {
        return None;
    }
    let text = if out.stdout.trim().is_empty() { out.stderr } else { out.stdout };
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let lower = line.to_lowercase();
    if lower.starts_with("error") || lower.contains("enoent") || lower.contains("no such file") {
        return None;
    }
    Some(line.chars().take(120).collect())
}

/// Which of the 8 agents are installed (and their `--version`).
pub async fn detect_agents(overrides: &HashMap<String, PathBuf>) -> Vec<AgentAvailability> {
    let futs = METAS.iter().map(|m| async move {
        let loc = discover_bin(m.id, overrides).unwrap_or(BinLocation { path: PathBuf::new(), found: false });
        let version = if loc.found { probe_version(&loc.path).await } else { None };
        let broken = loc.found && version.is_none();
        AgentAvailability {
            id: m.id.into(),
            name: m.name.into(),
            provider: m.provider.into(),
            icon: m.icon.into(),
            color: m.color.into(),
            role_en: m.role_en.into(),
            role_tr: m.role_tr.into(),
            default_active: m.default_active,
            installed: loc.found && !broken,
            bin_path: loc.path.to_string_lossy().into_owned(),
            version,
            broken,
        }
    });
    futures::future::join_all(futs).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn agent(id: &str, model: Option<&str>) -> CliAgent {
        CliAgent::new(agent_meta(id).unwrap(), PathBuf::from(format!("/bin/{id}")), model.map(String::from))
    }

    #[test]
    fn registry_has_eight_agents_in_order() {
        let ids: Vec<_> = agent_metas().iter().map(|m| m.id).collect();
        assert_eq!(ids, ["claude", "codex", "cursor", "agy", "grok", "qwen", "muse", "hermes"]);
        assert_eq!(agent_metas().iter().filter(|m| m.default_active).count(), 5);
        assert_eq!(agent_role("claude", Lang::Tr), "Mimar & Sistem Analisti");
        assert_eq!(agent_role("nope", Lang::En), "");
    }

    #[test]
    fn no_model_leaves_command_unchanged() {
        let cmd = agent("claude", None).build_command("merhaba", false);
        assert!(!cmd.contains(&"--model".to_string()));
        assert_eq!(cmd[1..], ["--permission-mode", "plan", "-p", "merhaba"]);
    }

    #[test]
    fn env_model_inserts_flag_and_slug() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("AGENT_COUNCIL_MODEL_CLAUDE", "fable");
        let m = resolve_model("claude", &HashMap::new(), |k| std::env::var(k).ok());
        std::env::remove_var("AGENT_COUNCIL_MODEL_CLAUDE");
        let cmd = agent("claude", m.as_deref()).build_command("merhaba", false);
        let i = cmd.iter().position(|x| x == "--model").unwrap();
        assert_eq!(cmd[i + 1], "fable");
    }

    #[test]
    fn configured_model_wins_over_env_and_empty_is_none() {
        let mut cfg = HashMap::new();
        cfg.insert("codex".to_string(), "cfg-model".to_string());
        assert_eq!(resolve_model("codex", &cfg, |_| Some("env-model".into())).as_deref(), Some("cfg-model"));
        assert_eq!(resolve_model("qwen", &cfg, |_| Some("env-model".into())).as_deref(), Some("env-model"));
        assert_eq!(resolve_model("qwen", &cfg, |_| Some(String::new())), None);
    }

    #[test]
    fn codex_uses_dash_m_after_exec() {
        let cmd = agent("codex", Some("gpt-6-astra")).build_command("merhaba", false);
        assert_eq!(cmd[1], "exec");
        assert_eq!(cmd[2..4], ["-m", "gpt-6-astra"]);
        assert_eq!(cmd[4..], ["--skip-git-repo-check", "--sandbox", "read-only", "merhaba"]);
    }

    #[test]
    fn too_long_prompts_keep_their_top_and_bottom() {
        assert!(matches!(fit_prompt("short ğ", 100), std::borrow::Cow::Borrowed("short ğ")));
        let prompt = format!("ROLE AND TASK ş\n{}\nINSTRUCTION: write STATUS", "çğ\"\\ x".repeat(50_000));
        let fitted = fit_prompt(&prompt, 4_000);
        assert!(arg_cost(&fitted) <= 4_000, "{}", arg_cost(&fitted));
        assert!(fitted.starts_with("ROLE AND TASK ş\n") && fitted.ends_with("INSTRUCTION: write STATUS"));
        assert!(fitted.contains("characters left out here"));
        // the agent's own budget leaves room for the program and the other arguments, and a fitted prompt fits it
        let a = agent("claude", Some("m"));
        let budget = a.prompt_budget(true);
        let limit = if cfg!(windows) { 32767 } else { 128 * 1024 };
        assert!((1024..limit).contains(&budget), "{budget}");
        assert!(arg_cost(&fit_prompt(&prompt, budget)) <= budget);
    }

    #[test]
    fn build_command_write_mode_flags() {
        let p = "P";
        assert_eq!(agent("codex", None).build_command(p, true)[1..], ["exec", "--skip-git-repo-check", "--sandbox", "workspace-write", "P"]);
        assert_eq!(agent("cursor", None).build_command(p, false)[1..], ["--trust", "-p", "P"]);
        assert_eq!(agent("cursor", Some("m")).build_command(p, true)[1..], ["--trust", "--model", "m", "--force", "-p", "P"]);
        assert_eq!(agent("agy", None).build_command(p, false)[1..], ["-p", "P"]);
        assert_eq!(agent("agy", None).build_command(p, true)[1..], ["--dangerously-skip-permissions", "--mode", "accept-edits", "-p", "P"]);
        assert_eq!(agent("grok", None).build_command(p, false)[1..], ["-p", "P", "--permission-mode", "dontAsk"]);
        assert_eq!(agent("grok", None).build_command(p, true)[1..], ["-p", "P", "--permission-mode", "bypassPermissions"]);
        assert_eq!(agent("qwen", Some("q")).build_command(p, true)[1..], ["-m", "q", "-p", "P"]);
        assert_eq!(agent("muse", Some("x")).build_command(p, false)[1..], ["exec", "--model", "x", "P"]);
        assert_eq!(agent("hermes", None).build_command(p, true)[1..], ["-z", "P", "--yolo"]);
        assert_eq!(agent("hermes", None).build_command(p, false)[1..], ["-z", "P"]);
        assert_eq!(agent("claude", None).build_command(p, true)[1..], ["--dangerously-skip-permissions", "-p", "P"]);
        assert_eq!(agent("claude", None).build_command(p, false)[1..], ["--permission-mode", "plan", "-p", "P"]);
        assert_eq!(agent("codex", None).build_command(p, false)[1..], ["exec", "--skip-git-repo-check", "--sandbox", "read-only", "P"]);
    }

    /// Finding 7: discussion (read) mode never carries a permission-bypass flag, for any agent.
    #[test]
    fn read_mode_never_bypasses_permissions() {
        for meta in agent_metas() {
            let a = CliAgent::new(meta, PathBuf::from("x"), None);
            let cmd = a.build_command("P", false);
            for bad in ["--dangerously-skip-permissions", "--yolo", "bypassPermissions", "--force", "accept-edits", "--dangerously-bypass-approvals-and-sandbox", "workspace-write"] {
                assert!(!cmd.iter().any(|c| c == bad), "{} read mode must not use {bad}: {cmd:?}", meta.id);
            }
        }
    }

    #[test]
    fn claude_limit_detection() {
        let a = agent("claude", None);
        let o = a.parse_output("5-hour session limit reached\nresets at 3pm", "", 1, Lang::En);
        assert!(o.is_limited && !o.success);
        assert_eq!(o.error.as_deref(), Some("5-hour session limit reached"));
        let o = a.parse_output("", "Rate limit exceeded", 1, Lang::Tr);
        assert!(o.is_limited);
        assert_eq!(a.parse_output("hello", "", 0, Lang::En), ParsedOutput::ok("hello".into()));
        let f = a.parse_output("", "boom", 2, Lang::En);
        assert!(!f.success && !f.is_limited && f.error.as_deref() == Some("boom"));
        assert_eq!(a.parse_output("", "", 3, Lang::Tr).error.as_deref(), Some("Claude beklenmedik hata koduyla çıktı: 3"));
    }

    #[test]
    fn other_agents_auth_limits() {
        assert!(agent("cursor", None).parse_output("", "Authentication required", 1, Lang::En).is_limited);
        assert!(agent("grok", None).parse_output("Not signed in", "", 0, Lang::En).is_limited);
        assert!(agent("hermes", None).parse_output("", "select provider", 1, Lang::En).is_limited);
        assert!(agent("muse", None).parse_output("", "missing meta credentials", 1, Lang::En).is_limited);
        assert!(agent("qwen", None).parse_output("No auth type", "", 1, Lang::En).is_limited);
        assert!(!agent("codex", None).parse_output("rate limit", "", 0, Lang::En).is_limited);
    }

    #[test]
    fn empty_and_exit_errors() {
        let o = agent("agy", None).parse_output("", "", 0, Lang::Tr);
        assert_eq!(o.error.as_deref(), Some("Agy boş yanıt döndürdü."));
        let o = agent("grok", None).parse_output("", "", 7, Lang::En);
        assert_eq!(o.error.as_deref(), Some("Grok error code: 7"));
        let o = agent("qwen", None).parse_output("", "bad", 7, Lang::En);
        assert_eq!(o.error.as_deref(), Some("bad"));
    }

    #[test]
    fn codex_output_extraction() {
        let a = agent("codex", None);
        let raw = "OpenAI Codex v1\n--------\nuser\nhi\n\ncodex\nThe answer\nline2\ntokens used\n1,234\n";
        assert_eq!(a.parse_output(raw, "", 0, Lang::En).content, "The answer\nline2");
        let raw2 = "2026-01-01 log\nworkdir: x\nmodel: y\nreal answer\n";
        assert_eq!(a.parse_output(raw2, "", 0, Lang::En).content, "real answer");
        assert!(!a.parse_output("workdir: x\n", "", 0, Lang::En).success);
    }

    #[test]
    fn login_errors_on_stdout_are_failures_not_answers() {
        let a = agent("claude", None);
        // Claude Code prints this on stdout, with or without a non-zero exit code
        for code in [0, 1] {
            let o = a.parse_output("Not logged in · Please run /login", "", code, Lang::En);
            assert!(!o.success && !o.is_limited, "code {code}: {o:?}");
            assert_eq!(o.error.as_deref(), Some("Claude Code is not signed in. Sign in to it, then try again."));
        }
        // a real long answer that merely mentions logging in is still an answer
        let long = format!("{}\nTo log in run /login if you are not logged in.", "word ".repeat(200));
        assert!(a.parse_output(&long, "", 0, Lang::En).success);
        // short error text with a non-zero exit code
        let o = agent("codex", None).parse_output("Error: stream disconnected", "", 1, Lang::En);
        assert!(!o.success);
        assert!(agent("codex", None).parse_output("All done.", "", 0, Lang::En).success);
    }

    #[test]
    fn friendly_errors_have_no_stack_prompt_or_paths() {
        let dir = Path::new("/Users/me/secret-project");
        let stack = "Error: spawn /opt/homebrew/bin/codex ENOENT\n    at ChildProcess._handle.onexit (node:internal/child_process:285:19)\n  errno: -2,\n  spawnargs: [ 'exec', 'THE FULL PROMPT' ]";
        let e = friendly_error(stack, "OpenAI Codex", dir, Lang::En);
        assert_eq!(e, "OpenAI Codex could not be started. Check that it is installed.");
        assert_eq!(friendly_error("No such file or directory (os error 2)", "Grok", dir, Lang::En), "Grok could not be started. Check that it is installed.");
        assert!(friendly_error("401 Unauthorized", "Cursor Agent", dir, Lang::Tr).contains("oturum"));
        let generic = "TypeError: x is not a function\n    at run (/Users/me/secret-project/a.js:1:1)\n    at node:internal/main:1:1";
        assert_eq!(friendly_error(generic, "Qwen", dir, Lang::En), "Qwen stopped with an error.");
        let e = friendly_error("failed to open /Users/me/secret-project/src/x.rs for reading", "Hermes", dir, Lang::En);
        assert_eq!(e, "failed to open the project folder/src/x.rs for reading");
        let long = "x".repeat(500);
        assert!(friendly_error(&long, "Muse", dir, Lang::En).chars().count() <= 160);
        assert_eq!(friendly_error("", "Muse", dir, Lang::En), "Muse stopped with an error.");
    }

    #[test]
    fn response_status_names() {
        let mut r = AgentResponse { agent_id: "a".into(), name: "A".into(), role: "r".into(), success: true, content: "x".into(), execution_time_secs: 0.0, error: None, is_limited: false, cancelled: false, denied: false };
        assert_eq!(r.status(), "completed");
        r.content.clear();
        assert_eq!(r.status(), "failed");
        r.is_limited = true;
        assert_eq!(r.status(), "limited");
        r.cancelled = true;
        assert_eq!(r.status(), "cancelled");
    }

    #[test]
    fn discovery_uses_override_and_fallback() {
        let mut ov = HashMap::new();
        ov.insert("claude".to_string(), PathBuf::from("/definitely/not/here/claude"));
        let l = discover_bin("claude", &ov).unwrap();
        assert!(!l.found);
        let l = discover_bin("grok", &HashMap::new()).unwrap();
        if !l.found {
            assert!(l.path.ends_with(".grok/bin/grok") || l.path.ends_with(".grok\\bin\\grok"));
        }
        assert!(discover_bin("unknown", &ov).is_none());
    }

    /// An app started from Finder has a short PATH; a CLI that npm put in `~/.npm-global/bin` is still found, the
    /// same way Accounts and the CLI providers find it (S1-24).
    #[cfg(unix)]
    #[test]
    fn a_cli_outside_the_short_launcher_path_is_found() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".npm-global").join("bin");
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("codex");
        std::fs::write(&bin, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let empty = home.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let short = std::env::join_paths([empty]).unwrap();
        // the short PATH alone does not have it
        assert!(!discover_bin_in("codex", &HashMap::new(), &short, home.path()).unwrap().found);
        // the augmented PATH adds the npm folder (process::tests checks the folder list); only these two folders here,
        // so a codex installed on this machine does not count
        assert!(std::env::split_paths(&crate::process::augmented_path_from(Some(&short), Some(home.path()))).any(|d| d == dir));
        let path = std::env::join_paths([home.path().join("empty"), dir.clone()]).unwrap();
        let l = discover_bin_in("codex", &HashMap::new(), &path, home.path()).unwrap();
        assert!(l.found);
        assert_eq!(l.path, bin);
    }
}
