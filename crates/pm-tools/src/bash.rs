//! bash / bash_output / kill_job.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pm_types::{AgentEvent, EventSink, RiskLevel, Tool, ToolContext, ToolOutput, ToolSpec};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use crate::util::*;
use crate::ToolsConfig;

const MAX_OUTPUT_CHARS: usize = 30_000;
const MAX_BG_BUFFER: usize = 1_000_000;

#[derive(Clone, Debug)]
enum ShellKind {
    Posix,
    PowerShell,
    Cmd,
}

#[derive(Clone, Debug)]
pub struct Shell {
    path: PathBuf,
    kind: ShellKind,
}

fn kind_of(p: &Path) -> ShellKind {
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    match stem.as_str() {
        "powershell" | "pwsh" => ShellKind::PowerShell,
        "cmd" => ShellKind::Cmd,
        _ => ShellKind::Posix,
    }
}

pub fn detect_shell(cfg: &ToolsConfig) -> Shell {
    if let Some(s) = cfg.shell.as_ref().filter(|s| !s.trim().is_empty()) {
        let path = PathBuf::from(s);
        return Shell { kind: kind_of(&path), path };
    }
    #[cfg(windows)]
    {
        let mut candidates: Vec<PathBuf> = vec![
            PathBuf::from(r"C:\Program Files\Git\bin\bash.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Git\bin\bash.exe"),
        ];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            candidates.push(PathBuf::from(local).join(r"Programs\Git\bin\bash.exe"));
        }
        for c in candidates {
            if c.exists() {
                return Shell { path: c, kind: ShellKind::Posix };
            }
        }
        Shell { path: PathBuf::from("powershell.exe"), kind: ShellKind::PowerShell }
    }
    #[cfg(not(windows))]
    {
        let path = std::env::var("SHELL").ok().filter(|s| !s.is_empty() && Path::new(s).exists()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/bin/bash"));
        Shell { kind: kind_of(&path), path }
    }
}

fn build_command(shell: &Shell, command: &str, cwd: &Path, env_extra: &[String]) -> Command {
    let mut c = Command::new(&shell.path);
    match shell.kind {
        ShellKind::Posix => {
            #[cfg(windows)]
            c.arg("-c");
            #[cfg(not(windows))]
            c.arg("-lc");
            c.arg(command);
        }
        ShellKind::PowerShell => {
            c.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", command]);
        }
        ShellKind::Cmd => {
            c.arg("/C").arg(command);
        }
    }
    c.current_dir(cwd);
    // Allow-listed environment only: no API keys / tokens, no code-injecting variables (LD_PRELOAD, NODE_OPTIONS, GIT_*).
    crate::env::apply(&mut c, env_extra);
    c.env("CHERE_INVOKING", "1").env("TERM", "dumb").env("GIT_PAGER", "cat").env("PAGER", "cat").env("GIT_TERMINAL_PROMPT", "0");
    // Defence in depth for "safe" git commands: never run a repo-configured fsmonitor program.
    c.env("GIT_CONFIG_COUNT", "1").env("GIT_CONFIG_KEY_0", "core.fsmonitor").env("GIT_CONFIG_VALUE_0", "false");
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    #[cfg(unix)]
    c.process_group(0);
    c
}

/// Kill a process and all its children.
async fn kill_tree(pid: Option<u32>, child: &mut Child) {
    if let Some(pid) = pid {
        #[cfg(windows)]
        {
            let mut k = Command::new("taskkill");
            k.args(["/PID", &pid.to_string(), "/T", "/F"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            k.creation_flags(0x0800_0000);
            let _ = tokio::time::timeout(Duration::from_secs(5), k.status()).await;
        }
        #[cfg(unix)]
        {
            let mut k = Command::new("kill");
            k.args(["-KILL", &format!("-{pid}")]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            let _ = tokio::time::timeout(Duration::from_secs(5), k.status()).await;
        }
    }
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
}

/// Captured output of a command. Only the most recent `cap` bytes are kept; `dropped` counts the bytes
/// discarded from the front so readers can keep absolute positions, and `head` keeps the start of the
/// output (foreground commands) so the final result still shows how the command began.
#[derive(Default)]
struct OutBuf {
    text: String,
    dropped: usize,
    head: Option<String>,
}

impl OutBuf {
    fn push(&mut self, s: &str, cap: usize, keep_head: bool) {
        self.text.push_str(s);
        if self.text.len() > cap {
            if keep_head && self.head.is_none() {
                self.head = Some(self.text.chars().take(MAX_OUTPUT_CHARS / 2).collect());
            }
            let mut cut = self.text.len() - cap;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.drain(..cut);
            self.dropped += cut;
        }
    }

    /// Final, size-limited text for a tool result.
    fn finish(&self) -> String {
        match &self.head {
            Some(head) => {
                let tail = truncate_middle(self.text.trim_end(), MAX_OUTPUT_CHARS / 2);
                format!("{head}\n\n... [output truncated: {} bytes omitted] ...\n\n{tail}", self.dropped)
            }
            None => finish_output(&self.text),
        }
    }
}

type Buffer = Arc<Mutex<OutBuf>>;

/// Memory cap for the output of a foreground command (head and tail are kept, see [`OutBuf`]).
const MAX_FG_BUFFER: usize = 2_000_000;
/// A line longer than this (or output without newlines) is flushed in pieces.
const MAX_LINE_BYTES: usize = 64 * 1024;

/// Live progress is batched: at most one event per interval per stream. One event per line made a chatty
/// build send hundreds of thousands of frames, each carrying the whole visible tail, to the UI.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);
/// Progress text waiting for the next event; older lines are dropped first (the UI shows a tail anyway).
const MAX_PENDING_PROGRESS: usize = 16 * 1024;

type Progress = (EventSink, String, String, String);

fn emit_progress(progress: &Option<Progress>, pending: &mut String, last: &mut Option<tokio::time::Instant>) {
    if pending.is_empty() {
        return;
    }
    let text = std::mem::take(pending);
    *last = Some(tokio::time::Instant::now());
    if let Some((sink, run, session, call)) = progress {
        sink.emit(AgentEvent::ToolCallProgress { run_id: run.clone(), session_id: session.clone(), call_id: call.clone(), text });
    }
}

fn pump<R: AsyncRead + Unpin + Send + 'static>(
    r: R,
    buf: Buffer,
    progress: Option<Progress>,
    cap: usize,
    keep_head: bool,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut rd = BufReader::new(r);
        let mut line: Vec<u8> = Vec::new();
        let mut pending = String::new();
        let mut last_emit: Option<tokio::time::Instant> = None;
        loop {
            let due = last_emit.map(|t| t + PROGRESS_INTERVAL);
            let step = tokio::select! {
                r = rd.fill_buf() => Some(match r {
                    Err(_) => (0, true, true),
                    Ok([]) => (0, true, true),
                    Ok(avail) => match avail.iter().position(|b| *b == b'\n') {
                        Some(i) => {
                            line.extend_from_slice(&avail[..=i]);
                            (i + 1, true, false)
                        }
                        None => {
                            line.extend_from_slice(avail);
                            (avail.len(), line.len() >= MAX_LINE_BYTES, false)
                        }
                    },
                }),
                // Quiet stream with batched text waiting: send it once the interval is over.
                _ = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)), if due.is_some() && !pending.is_empty() => None,
            };
            let Some((consumed, complete, eof)) = step else {
                emit_progress(&progress, &mut pending, &mut last_emit);
                continue;
            };
            rd.consume(consumed);
            if complete && !line.is_empty() {
                // Do not split a UTF-8 sequence across two flushes of an over-long line.
                let keep_from = if eof {
                    line.len()
                } else {
                    match std::str::from_utf8(&line) {
                        Err(e) if e.error_len().is_none() => e.valid_up_to(),
                        _ => line.len(),
                    }
                };
                let rest = line.split_off(keep_from);
                let s = String::from_utf8_lossy(&line).into_owned();
                line = rest;
                if let Ok(mut b) = buf.lock() {
                    b.push(&s, cap, keep_head);
                }
                if progress.is_some() {
                    if !pending.is_empty() {
                        pending.push('\n');
                    }
                    pending.extend(s.trim_end_matches(['\r', '\n']).chars().take(2000));
                    if pending.len() > MAX_PENDING_PROGRESS {
                        let mut cut = pending.len() - MAX_PENDING_PROGRESS;
                        while !pending.is_char_boundary(cut) {
                            cut += 1;
                        }
                        pending.drain(..cut);
                    }
                    if last_emit.is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL) {
                        emit_progress(&progress, &mut pending, &mut last_emit);
                    }
                }
            }
            if eof {
                emit_progress(&progress, &mut pending, &mut last_emit);
                break;
            }
        }
    })
}

/// Wait briefly for the output readers to drain, then stop them: a grandchild that inherited the pipes
/// (e.g. `server &`) must not keep a reader task alive and growing after the command has finished.
async fn drain_readers(readers: Vec<tokio::task::JoinHandle<()>>) {
    for mut r in readers {
        if tokio::time::timeout(Duration::from_secs(2), &mut r).await.is_err() {
            r.abort();
        }
    }
}

// ------------------------------------------------------------------ jobs

pub struct Job {
    buf: Buffer,
    /// Absolute output position (bytes, counting those dropped from the buffer) already returned by bash_output.
    read_pos: Mutex<usize>,
    exit: AtomicI64,
    done: AtomicBool,
    kill: CancellationToken,
    command: String,
    started: Instant,
}

const NOT_EXITED: i64 = i64::MIN;

#[derive(Default)]
pub struct JobTable {
    jobs: Mutex<HashMap<String, Arc<Job>>>,
}

/// Finished background jobs kept for `bash_output` (each holds up to `MAX_BG_BUFFER` of output). Older
/// finished jobs are forgotten when a new job starts; running jobs are never dropped.
const MAX_FINISHED_JOBS: usize = 16;

impl JobTable {
    fn get(&self, id: &str) -> Option<Arc<Job>> {
        self.jobs.lock().ok()?.get(id).cloned()
    }

    fn insert(&self, id: String, job: Arc<Job>) {
        let mut t = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let mut finished: Vec<(Instant, String)> =
            t.iter().filter(|(_, j)| j.done.load(Ordering::SeqCst)).map(|(k, j)| (j.started, k.clone())).collect();
        if finished.len() >= MAX_FINISHED_JOBS {
            finished.sort();
            for (_, k) in finished.iter().take(finished.len() + 1 - MAX_FINISHED_JOBS) {
                t.remove(k);
            }
        }
        t.insert(id, job);
    }
}

// ------------------------------------------------------------------ bash

pub struct Bash {
    cfg: ToolsConfig,
    shell: Shell,
    jobs: Arc<JobTable>,
}

impl Bash {
    pub fn new(cfg: ToolsConfig, jobs: Arc<JobTable>) -> Self {
        let shell = detect_shell(&cfg);
        Self { cfg, shell, jobs }
    }
    fn shell_hint(&self) -> String {
        match self.shell.kind {
            ShellKind::Posix => "bash (POSIX shell syntax)".to_string(),
            ShellKind::PowerShell => "PowerShell (use PowerShell syntax, not bash)".to_string(),
            ShellKind::Cmd => "cmd.exe".to_string(),
        }
    }
}

#[derive(Deserialize)]
struct BashInput {
    command: String,
    timeout_secs: Option<u64>,
    cwd: Option<String>,
    #[serde(default)]
    background: bool,
}

fn finish_output(raw: &str) -> String {
    truncate_middle(raw.trim_end(), MAX_OUTPUT_CHARS)
}

#[async_trait::async_trait]
impl Tool for Bash {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "bash".into(),
            description: format!(
                "Run a shell command in the working directory using {}. Output (stdout and stderr) is streamed and returned, \
                 capped at 30000 characters (head and tail kept). Default timeout is {}s (`timeout_secs` to change); the whole process \
                 tree is killed on timeout. Commands run non-interactively with no stdin, so never run commands that wait for input. \
                 Set `background=true` for long-running processes (dev servers, watchers): it returns a job id immediately; read new output \
                 with `bash_output` and stop it with `kill_job`. Prefer the dedicated tools (read_file, edit_file, grep, glob, list_dir) \
                 over shell equivalents (cat, sed, grep, find, ls).",
                self.shell_hint(),
                self.cfg.bash_timeout_secs.unwrap_or(120)
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "The command to execute."},
                    "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 3600, "description": "Timeout in seconds (foreground only)."},
                    "cwd": {"type": "string", "description": "Directory to run in (default: working directory)."},
                    "background": {"type": "boolean", "description": "Run detached and return a job id."}
                },
                "required": ["command"]
            }),
        }
    }
    fn risk(&self, input: &serde_json::Value, cwd: &Path) -> RiskLevel {
        let mut r = crate::risk::classify_command(str_field(input, "command").unwrap_or(""));
        if let Some(dir) = str_field(input, "cwd") {
            if input_path_risk(cwd, Some(dir), false) == RiskLevel::ReadExternal {
                r = r.max(RiskLevel::Execute);
            }
        }
        if input.get("background").and_then(|b| b.as_bool()).unwrap_or(false) {
            r = r.max(RiskLevel::Execute);
        }
        r
    }
    fn grant_scope(&self, input: &serde_json::Value, cwd: &Path) -> String {
        crate::scope::grant_scope("bash", input, cwd)
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        let c = str_field(input, "command").unwrap_or("?");
        let one: String = c.lines().next().unwrap_or("").chars().take(200).collect();
        format!("Run: {one}")
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "bash") {
            return e;
        }
        let inp: BashInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        if inp.command.trim().is_empty() {
            return ToolOutput::err("command is empty");
        }
        if let Some(e) = inp.cwd.as_deref().and_then(unc_refusal) {
            return e;
        }
        let cwd = inp.cwd.as_deref().map(|c| resolve(&ctx.cwd, c)).unwrap_or_else(|| ctx.cwd.clone());
        if !cwd.is_dir() {
            return ToolOutput::err(format!("Working directory {} does not exist.", cwd.display()));
        }
        let mut cmd = build_command(&self.shell, &inp.command, &cwd, &self.cfg.env_passthrough);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(format!("Failed to start shell {}: {e}", self.shell.path.display())),
        };
        let pid = child.id();
        let buf: Buffer = Arc::new(Mutex::new(OutBuf::default()));
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        if inp.background {
            let id = format!("job_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
            let job = Arc::new(Job {
                buf: buf.clone(),
                read_pos: Mutex::new(0),
                exit: AtomicI64::new(NOT_EXITED),
                done: AtomicBool::new(false),
                kill: CancellationToken::new(),
                command: inp.command.clone(),
                started: Instant::now(),
            });
            self.jobs.insert(id.clone(), job.clone());
            let readers: Vec<_> = [stdout.map(|s| pump(s, buf.clone(), None, MAX_BG_BUFFER, false)), stderr.map(|s| pump(s, buf.clone(), None, MAX_BG_BUFFER, false))]
                .into_iter()
                .flatten()
                .collect();
            let j2 = job.clone();
            tokio::spawn(async move {
                let code = tokio::select! {
                    st = child.wait() => st.ok().and_then(|s| s.code()).unwrap_or(-1) as i64,
                    _ = j2.kill.cancelled() => {
                        kill_tree(pid, &mut child).await;
                        -9
                    }
                };
                drain_readers(readers).await;
                j2.exit.store(code, Ordering::SeqCst);
                j2.done.store(true, Ordering::SeqCst);
            });
            return ToolOutput::ok(format!(
                "Started background job {id}. Use bash_output with job_id=\"{id}\" to read output and kill_job to stop it."
            ))
            .with_meta(json!({"job_id": id, "pid": pid}));
        }

        let progress = Some((ctx.events.clone(), ctx.run_id.clone(), ctx.session_id.clone(), ctx.call_id.clone()));
        let readers: Vec<_> = [
            stdout.map(|s| pump(s, buf.clone(), progress.clone(), MAX_FG_BUFFER, true)),
            stderr.map(|s| pump(s, buf.clone(), progress.clone(), MAX_FG_BUFFER, true)),
        ]
        .into_iter()
        .flatten()
        .collect();
        let timeout = Duration::from_secs(inp.timeout_secs.or(self.cfg.bash_timeout_secs).unwrap_or(120).clamp(1, 3600));
        let started = Instant::now();
        enum End {
            Exit(Option<i32>),
            Timeout,
            Cancelled,
        }
        let end = tokio::select! {
            st = child.wait() => End::Exit(st.ok().and_then(|s| s.code())),
            _ = tokio::time::sleep(timeout) => End::Timeout,
            _ = ctx.cancel.cancelled() => End::Cancelled,
        };
        if !matches!(end, End::Exit(_)) {
            kill_tree(pid, &mut child).await;
        }
        drain_readers(readers).await;
        let dur = started.elapsed().as_millis() as u64;
        let out = buf.lock().map(|b| b.finish()).unwrap_or_default();
        match end {
            End::Exit(code) => {
                let code = code.unwrap_or(-1);
                let mut text = if out.is_empty() { "(no output)".to_string() } else { out };
                if code != 0 {
                    text.push_str(&format!("\n\nExit code: {code}"));
                }
                let mut o = if code == 0 { ToolOutput::ok(text) } else { ToolOutput::err(text) };
                o.metadata = Some(json!({"exit_code": code, "duration_ms": dur}));
                o
            }
            End::Timeout => ToolOutput::err(format!("{out}\n\nCommand timed out after {}s and was killed.", timeout.as_secs()))
                .with_meta(json!({"exit_code": -1, "duration_ms": dur, "timed_out": true})),
            End::Cancelled => ToolOutput::err(format!("{out}\n\nCommand cancelled.")).with_meta(json!({"exit_code": -1, "duration_ms": dur, "cancelled": true})),
        }
    }
}

// ------------------------------------------------------------------ bash_output

pub struct BashOutput {
    pub jobs: Arc<JobTable>,
}

#[derive(Deserialize)]
struct JobInput {
    job_id: String,
}

#[async_trait::async_trait]
impl Tool for BashOutput {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "bash_output".into(),
            description: "Read new output from a background bash job (started with bash background=true) since the last call, and its status \
                (running / exited with code)."
                .into(),
            input_schema: json!({"type":"object","properties":{"job_id":{"type":"string","description":"Job id returned by bash."}},"required":["job_id"]}),
        }
    }
    fn risk(&self, _input: &serde_json::Value, _cwd: &Path) -> RiskLevel {
        RiskLevel::ReadOnly
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Read output of {}", str_field(input, "job_id").unwrap_or("?"))
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "bash_output") {
            return e;
        }
        let inp: JobInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        let Some(job) = self.jobs.get(&inp.job_id) else {
            return ToolOutput::err(format!("No such job: {} (finished jobs are forgotten once newer jobs start).", inp.job_id));
        };
        let (buf, dropped) = job.buf.lock().map(|b| (b.text.clone(), b.dropped)).unwrap_or_default();
        let mut pos = job.read_pos.lock().unwrap_or_else(|e| e.into_inner());
        // Output older than the buffer window was discarded before it could be read.
        let lost = dropped.saturating_sub(*pos);
        let mut start = (*pos).saturating_sub(dropped).min(buf.len());
        while !buf.is_char_boundary(start) {
            start += 1;
        }
        let new = &buf[start..];
        *pos = dropped + buf.len();
        let status = if job.done.load(Ordering::SeqCst) {
            format!("exited with code {}", job.exit.load(Ordering::SeqCst))
        } else {
            "running".to_string()
        };
        let mut body = if new.is_empty() { "(no new output)".to_string() } else { finish_output(new) };
        if lost > 0 {
            body = format!("... [{lost} bytes of earlier output were discarded before they were read] ...\n{body}");
        }
        ToolOutput::ok(format!("[{}: {} | {}s | {}]\n{body}", inp.job_id, status, job.started.elapsed().as_secs(), job.command.chars().take(80).collect::<String>()))
            .with_meta(json!({"running": !job.done.load(Ordering::SeqCst)}))
    }
}

// ------------------------------------------------------------------ kill_job

pub struct KillJob {
    pub jobs: Arc<JobTable>,
}

#[async_trait::async_trait]
impl Tool for KillJob {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "kill_job".into(),
            description: "Stop a background bash job and its child processes.".into(),
            input_schema: json!({"type":"object","properties":{"job_id":{"type":"string","description":"Job id returned by bash."}},"required":["job_id"]}),
        }
    }
    fn risk(&self, _input: &serde_json::Value, _cwd: &Path) -> RiskLevel {
        RiskLevel::Execute
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Kill {}", str_field(input, "job_id").unwrap_or("?"))
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "kill_job") {
            return e;
        }
        let inp: JobInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        let Some(job) = self.jobs.get(&inp.job_id) else {
            return ToolOutput::err(format!("No such job: {} (finished jobs are forgotten once newer jobs start).", inp.job_id));
        };
        if job.done.load(Ordering::SeqCst) {
            return ToolOutput::ok(format!("Job {} already exited.", inp.job_id));
        }
        job.kill.cancel();
        for _ in 0..50 {
            if job.done.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        ToolOutput::ok(format!("Killed job {}.", inp.job_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pm_types::AllowAll;

    fn ctx(dir: &Path) -> ToolContext {
        ToolContext {
            session_id: "s".into(),
            run_id: "r".into(),
            call_id: "c".into(),
            cwd: dir.to_path_buf(),
            cancel: CancellationToken::new(),
            events: EventSink::noop(),
            permission: Arc::new(AllowAll),
            read_only: false,
        }
    }

    #[tokio::test]
    async fn runs_and_times_out() {
        let d = tempfile::tempdir().unwrap();
        let jobs = Arc::new(JobTable::default());
        let b = Bash::new(ToolsConfig::default(), jobs.clone());
        let r = b.call(json!({"command":"echo hello"}), &ctx(d.path())).await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("hello"));
        let r = b.call(json!({"command":"exit 3"}), &ctx(d.path())).await;
        assert!(r.is_error && r.content.contains("Exit code: 3"), "{}", r.content);
        let sleep = if matches!(b.shell.kind, ShellKind::PowerShell) { "Start-Sleep 20" } else { "sleep 20" };
        let t = Instant::now();
        let r = b.call(json!({"command":sleep,"timeout_secs":1}), &ctx(d.path())).await;
        assert!(r.is_error && r.content.contains("timed out"), "{}", r.content);
        assert!(t.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn outbuf_tracks_dropped_bytes_and_keeps_head() {
        let mut b = OutBuf::default();
        b.push("0123456789", 8, false);
        assert_eq!(b.text, "23456789");
        assert_eq!(b.dropped, 2);
        b.push("ab", 8, false);
        assert_eq!((b.text.as_str(), b.dropped), ("456789ab", 4));
        let mut f = OutBuf::default();
        f.push("START\n", 10, true);
        f.push("middle-middle\nEND\n", 10, true);
        let out = f.finish();
        assert!(out.starts_with("START"), "{out}");
        assert!(out.contains("END") && out.contains("omitted"), "{out}");
        // multi-byte characters are never split
        let mut u = OutBuf::default();
        u.push("ğğğğ", 5, false);
        assert!(u.text.chars().all(|c| c == 'ğ'));
    }

    /// bash_output keeps returning new output after the background buffer cap was hit.
    #[tokio::test]
    async fn bash_output_after_buffer_overflow() {
        let jobs = Arc::new(JobTable::default());
        let mut ob = OutBuf::default();
        ob.push(&"x".repeat(100), 50, false);
        let job = Arc::new(Job {
            buf: Arc::new(Mutex::new(ob)),
            read_pos: Mutex::new(0),
            exit: AtomicI64::new(NOT_EXITED),
            done: AtomicBool::new(false),
            kill: CancellationToken::new(),
            command: "x".into(),
            started: Instant::now(),
        });
        jobs.jobs.lock().unwrap().insert("j".into(), job.clone());
        let d = tempfile::tempdir().unwrap();
        let tool = BashOutput { jobs: jobs.clone() };
        let r = tool.call(json!({"job_id": "j"}), &ctx(d.path())).await;
        assert!(r.content.contains("50 bytes of earlier output were discarded"), "{}", r.content);
        job.buf.lock().unwrap().push("NEW-LINE\n", 50, false);
        let r = tool.call(json!({"job_id": "j"}), &ctx(d.path())).await;
        assert!(r.content.contains("NEW-LINE") && !r.content.contains("discarded"), "{}", r.content);
        let r = tool.call(json!({"job_id": "j"}), &ctx(d.path())).await;
        assert!(r.content.contains("(no new output)"), "{}", r.content);
    }

    #[tokio::test]
    async fn long_line_without_newline_is_captured() {
        let d = tempfile::tempdir().unwrap();
        let b = Bash::new(ToolsConfig::default(), Arc::new(JobTable::default()));
        if !matches!(b.shell.kind, ShellKind::Posix) {
            return;
        }
        let r = b.call(json!({"command":"head -c 200000 /dev/zero | tr '\\0' 'a'; printf END"}), &ctx(d.path())).await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.starts_with("aaaa") && r.content.ends_with("END"), "{}", &r.content[r.content.len().saturating_sub(100)..]);
    }

    /// A command printing many lines sends a handful of batched progress events, not one per line, and
    /// nothing is lost: the last line still arrives.
    #[tokio::test]
    async fn progress_is_batched() {
        let d = tempfile::tempdir().unwrap();
        let b = Bash::new(ToolsConfig::default(), Arc::new(JobTable::default()));
        if !matches!(b.shell.kind, ShellKind::Posix) {
            return;
        }
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let s2 = seen.clone();
        let mut c = ctx(d.path());
        c.events = EventSink::new(move |e| {
            if let AgentEvent::ToolCallProgress { text, .. } = e {
                s2.lock().unwrap().push(text);
            }
        });
        let r = b.call(json!({"command":"i=0; while [ $i -lt 20000 ]; do echo line$i; i=$((i+1)); done; sleep 0.4; echo tail-after-pause"}), &c).await;
        assert!(!r.is_error, "{}", r.content);
        let ev = seen.lock().unwrap().clone();
        assert!(ev.len() < 2000, "{} progress events for 20001 lines", ev.len());
        assert!(ev.iter().any(|t| t.contains("line0")), "first line missing");
        assert!(ev.last().is_some_and(|t| t.ends_with("tail-after-pause")), "{:?}", ev.last());
        assert!(ev.iter().all(|t| t.len() <= MAX_PENDING_PROGRESS + 2000));
    }

    #[test]
    fn finished_jobs_are_pruned() {
        let t = JobTable::default();
        let mk = |done: bool| {
            Arc::new(Job {
                buf: Arc::default(),
                read_pos: Mutex::new(0),
                exit: AtomicI64::new(0),
                done: AtomicBool::new(done),
                kill: CancellationToken::new(),
                command: "x".into(),
                started: Instant::now(),
            })
        };
        t.insert("running".into(), mk(false));
        for i in 0..40 {
            t.insert(format!("done{i}"), mk(true));
        }
        let n = t.jobs.lock().unwrap().len();
        assert!(n <= MAX_FINISHED_JOBS + 1, "{n}");
        assert!(t.get("running").is_some(), "running jobs are never pruned");
        assert!(t.get("done39").is_some(), "the newest job is kept");
    }

    #[tokio::test]
    async fn background_job() {
        let d = tempfile::tempdir().unwrap();
        let jobs = Arc::new(JobTable::default());
        let b = Bash::new(ToolsConfig::default(), jobs.clone());
        let r = b.call(json!({"command":"echo bg-out","background":true}), &ctx(d.path())).await;
        let id = r.metadata.unwrap()["job_id"].as_str().unwrap().to_string();
        let mut o = BashOutput { jobs: jobs.clone() }.call(json!({"job_id": id}), &ctx(d.path())).await;
        for _ in 0..60 {
            if o.content.contains("exited") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            o = BashOutput { jobs: jobs.clone() }.call(json!({"job_id": id}), &ctx(d.path())).await;
        }
        assert!(o.content.contains("bg-out") && o.content.contains("exited"), "{}", o.content);
    }
}
