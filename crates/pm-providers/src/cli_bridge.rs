//! Bridge to official CLIs the user is already logged into (`claude`, `codex`,
//! `gemini`), so their subscription is used legitimately.
//!
//! Conventions (there is no cwd / options field in `ChatRequest`), read from
//! the system prompt, one per line, and removed from the text sent to the CLI:
//! - `cwd: <path>`       working directory for the CLI (must exist; default: current process dir)
//! - `web_search: on`    enable live web search (codex app-server only)
//!
//! The CLIs execute their own tools, so `Capabilities.tools` is false for these
//! providers and `req.tools` is ignored; tool activity is rendered as text
//! lines such as `⚙ Read(src/main.rs)`.
//!
//! Codex uses the structured `codex app-server` JSON-RPC mode as the primary path
//! (see `codex_app`), falling back to `codex exec --json`. Qwen Code (a Gemini CLI
//! fork) is driven like the Gemini CLI. The Antigravity (`agy`), Grok and Copilot
//! CLIs get the prompt with `-p` and their plain-text answer is streamed line by line.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use pm_types::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::codex_app::{classify_message, CodexRuntime, TurnOptions, TurnStartError};
use crate::models::*;
use crate::stream::{Decoder, Frame, Framing, Pipeline};

// ------------------------------------------------------------------ helpers

#[derive(Debug, Default, Clone)]
pub struct PromptOptions {
    pub system: Option<String>,
    pub cwd: Option<PathBuf>,
    pub web_search: bool,
}

/// Extract `cwd:` / `web_search:` convention lines from the system prompt.
pub fn parse_system(system: Option<&str>) -> PromptOptions {
    let mut o = PromptOptions::default();
    let Some(s) = system else { return o };
    let mut kept = Vec::new();
    for line in s.lines() {
        let t = line.trim();
        let lower = t.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("cwd:") {
            let _ = rest;
            let p = t[4..].trim().trim_matches('"').trim_matches('\'');
            if !p.is_empty() && Path::new(p).is_dir() {
                o.cwd = Some(PathBuf::from(p));
                continue;
            }
        } else if let Some(rest) = lower.strip_prefix("web_search:") {
            let v = rest.trim();
            o.web_search = matches!(v, "on" | "true" | "live" | "yes" | "1");
            continue;
        }
        kept.push(line);
    }
    let text = kept.join("\n");
    if !text.trim().is_empty() {
        o.system = Some(text);
    }
    o
}

fn shorten(s: &str, n: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > n {
        let mut o: String = one.chars().take(n).collect();
        o.push('…');
        o
    } else {
        one
    }
}

fn render_part(p: &ContentPart) -> Option<String> {
    match p {
        ContentPart::Text { text } if !text.is_empty() => Some(text.clone()),
        ContentPart::File { path, text } => Some(format!("<file path=\"{path}\">\n{text}\n</file>")),
        ContentPart::Image { .. } => Some("[image omitted]".into()),
        ContentPart::ToolCall { name, arguments, .. } => Some(format!("[called tool {name} with {}]", shorten(&arguments.to_string(), 300))),
        ContentPart::ToolResult { name, content, is_error, .. } => {
            Some(format!("[tool result{}{}: {}]", if name.is_empty() { "" } else { " " }, name, shorten(content, 2000)) + if *is_error { " (error)" } else { "" })
        }
        _ => None,
    }
}

/// Render the conversation as a single prompt.
pub fn render_transcript(system: Option<&str>, messages: &[Message]) -> String {
    let turns: Vec<(&Message, String)> = messages
        .iter()
        .filter(|m| m.role != Role::System)
        .filter_map(|m| {
            let t = m.parts.iter().filter_map(render_part).collect::<Vec<_>>().join("\n");
            if t.trim().is_empty() {
                None
            } else {
                Some((m, t))
            }
        })
        .collect();
    let mut out = String::new();
    if let Some(s) = system.filter(|s| !s.trim().is_empty()) {
        out.push_str("<system>\n");
        out.push_str(s.trim());
        out.push_str("\n</system>\n\n");
    }
    if turns.len() == 1 && turns[0].0.role == Role::User {
        out.push_str(&turns[0].1);
        return out;
    }
    out.push_str("Below is the conversation so far. Reply as the assistant to the last user message.\n\n");
    for (m, t) in turns {
        let who = match m.role {
            Role::Assistant => "assistant",
            Role::Tool => "tool",
            _ => "user",
        };
        out.push_str(&format!("[{who}]\n{t}\n\n"));
    }
    out
}

fn tool_line(name: &str, input: &Value) -> String {
    let mut summary = String::new();
    if let Some(o) = input.as_object() {
        for k in ["file_path", "path", "command", "pattern", "url", "query", "description", "prompt"] {
            if let Some(s) = o.get(k).and_then(|s| s.as_str()) {
                summary = s.to_string();
                break;
            }
        }
        if summary.is_empty() {
            if let Some(s) = o.values().find_map(|v| v.as_str()) {
                summary = s.to_string();
            }
        }
    }
    format!("\n⚙ {}({})\n", name, shorten(&summary, 80))
}

fn classify_stderr(stderr: &str, code: Option<i32>) -> ProviderError {
    let t = stderr.trim();
    if t.is_empty() {
        return ProviderError::other(format!("CLI exited with status {}", code.map(|c| c.to_string()).unwrap_or_else(|| "unknown".into())));
    }
    let tail: String = t.chars().rev().take(600).collect::<Vec<_>>().into_iter().rev().collect();
    classify_message(&tail)
}

/// Find a CLI on the augmented PATH, so it is also found when the app was started from Finder (S1-25).
fn resolve(command: &str) -> Result<PathBuf, ProviderError> {
    crate::cli_path::resolve(command).ok_or_else(|| ProviderError::Unsupported { message: format!("'{command}' CLI not found in PATH (install it and log in)") })
}

/// Environment variables forwarded to coding-agent CLIs (everything else is dropped, so a CLI -- or a prompt-injected
/// tool it runs -- cannot read e.g. `AWS_SECRET_ACCESS_KEY`, `GITHUB_TOKEN`). Besides the OS basics this lists what
/// the supported CLIs need to find their login / config and reach their API. Documented in docs/reviews.
pub const CLI_ENV_ALLOWLIST: &[&str] = &[
    "PATH", "PATHEXT", "SystemRoot", "SystemDrive", "windir", "ComSpec", "OS", "TEMP", "TMP", "TMPDIR", "USERPROFILE", "HOMEDRIVE",
    "HOMEPATH", "APPDATA", "LOCALAPPDATA", "ProgramData", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "CommonProgramFiles",
    "CommonProgramFiles(x86)", "COMPUTERNAME", "USERNAME", "USERDOMAIN", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "HOME",
    "USER", "LOGNAME", "SHELL", "LANG", "LANGUAGE", "LC_ALL", "TERM", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
    "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "no_proxy", "all_proxy", "SSL_CERT_FILE",
    "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS", "REQUESTS_CA_BUNDLE",
    // CLI-specific config / auth (each CLI only needs its own, but they are all provider keys the user already gave that CLI)
    "CLAUDE_CONFIG_DIR", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX",
    "CODEX_HOME", "CODEX_API_KEY", "OPENAI_API_KEY", "OPENAI_BASE_URL", "OPENAI_ORG_ID", "OPENAI_PROJECT_ID",
    "GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_CLOUD_PROJECT", "GOOGLE_APPLICATION_CREDENTIALS", "GOOGLE_GENAI_USE_VERTEXAI",
    "CURSOR_API_KEY", "XAI_API_KEY", "GROK_API_KEY", "QWEN_API_KEY", "DASHSCOPE_API_KEY", "OPENROUTER_API_KEY",
];

/// Is `name` forwarded to a CLI child (case-insensitive on Windows)?
pub fn cli_env_allowed(name: &str) -> bool {
    CLI_ENV_ALLOWLIST.iter().any(|k| if cfg!(windows) { k.eq_ignore_ascii_case(name) } else { *k == name })
        || name.starts_with("LC_")
}

fn make_command(program: &Path, args: &[String], cwd: Option<&Path>) -> Command {
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    c.env_clear();
    for (k, v) in std::env::vars_os() {
        if k.to_str().is_some_and(cli_env_allowed) {
            c.env(k, v);
        }
    }
    // a CLI that is a Node script needs `node`, which a Finder-launched app's PATH does not have
    c.env("PATH", crate::cli_path::augmented_path());
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}

/// A CLI that prints nothing for this long is treated as hung (its own tools time out sooner).
const CLI_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Bytes of stderr kept for the error message (the reason a CLI failed is printed last).
const STDERR_KEEP: usize = 16_384;

/// What a CLI prints on stdout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CliOutput {
    /// One JSON event per line.
    JsonLines,
    /// The answer as plain text. Blank lines are kept (paragraphs), and a non-zero exit
    /// with only a short answer is an error: these CLIs print "not signed in" and similar
    /// failures on stdout.
    PlainText,
}

/// Spawn a CLI, feed `stdin_text`, stream stdout lines through `decoder`.
fn run_cli<D: Decoder>(program: PathBuf, args: Vec<String>, cwd: Option<PathBuf>, stdin_text: String, decoder: D, cancel: CancellationToken, output: CliOutput) -> ChatStream {
    let strict_exit = output == CliOutput::PlainText;
    let framing = if strict_exit { Framing::Lines } else { Framing::Ndjson };
    let s = async_stream::stream! {
        let mut child = match make_command(&program, &args, cwd.as_deref()).spawn() {
            Ok(c) => c,
            Err(e) => {
                // the tool cannot start at all: treat it as not installed so routing moves on
                yield Err(ProviderError::unsupported(format!("cannot start {}: {e}", program.display())));
                return;
            }
        };
        let stdin = child.stdin.take();
        let mut stdout = child.stdout.take();
        let stderr = child.stderr.take();
        tokio::spawn(async move {
            if let Some(mut si) = stdin {
                let _ = si.write_all(stdin_text.as_bytes()).await;
                let _ = si.shutdown().await;
            }
        });
        let stderr_buf = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let stderr_task = {
            let buf = stderr_buf.clone();
            tokio::spawn(async move {
                if let Some(mut e) = stderr {
                    let mut tmp = [0u8; 2048];
                    while let Ok(n) = e.read(&mut tmp).await {
                        if n == 0 { break; }
                        if let Ok(mut b) = buf.lock() {
                            // keep the newest bytes (bytes, not text: a chunk may end inside a character)
                            b.extend_from_slice(&tmp[..n]);
                            if b.len() > STDERR_KEEP * 2 {
                                let cut = b.len() - STDERR_KEEP;
                                b.drain(..cut);
                            }
                        }
                    }
                }
            })
        };
        let Some(mut out) = stdout.take() else {
            yield Err(ProviderError::other("no stdout from CLI"));
            return;
        };
        let mut pipe = Pipeline::new(framing, decoder);
        let mut any_text = false;
        // the start of the answer, for `strict_exit`
        let mut shown = String::new();
        let mut tmp = vec![0u8; 8192];
        loop {
            let n = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = child.start_kill();
                    yield Ok(StreamEvent::Done { stop_reason: StopReason::Cancelled });
                    return;
                }
                r = tokio::time::timeout(CLI_IDLE_TIMEOUT, out.read(&mut tmp)) => match r {
                    Ok(Ok(n)) => n,
                    Ok(Err(_)) => 0,
                    Err(_) => {
                        let _ = child.start_kill();
                        yield Err(ProviderError::network(format!("{} printed nothing for 15 minutes; stopped it", program.display())));
                        return;
                    }
                },
            };
            if n == 0 { break; }
            match pipe.push(&tmp[..n]) {
                Ok(evs) => {
                    for ev in evs {
                        if let StreamEvent::TextDelta { text } = &ev {
                            any_text = true;
                            if shown.len() < 2048 { shown.push_str(text); }
                        }
                        yield Ok(ev);
                    }
                    if pipe.is_done() {
                        let _ = child.start_kill();
                        return;
                    }
                }
                Err(e) => { let _ = child.start_kill(); yield Err(e); return; }
            }
        }
        let status = tokio::time::timeout(Duration::from_secs(10), child.wait()).await.ok().and_then(|r| r.ok());
        let ok = status.map(|s| s.success()).unwrap_or(true);
        let short_answer = shown.trim().chars().count() < 600;
        if !ok && (!any_text || (strict_exit && short_answer)) {
            // let the stderr reader drain what the CLI printed last (bounded: a grandchild may hold the pipe)
            let _ = tokio::time::timeout(Duration::from_secs(2), stderr_task).await;
            let err = stderr_buf.lock().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let err = if any_text { format!("{}\n{}", shown.trim(), err.trim()) } else { err };
            yield Err(classify_stderr(&err, status.and_then(|s| s.code())));
            return;
        }
        match pipe.finish() {
            Ok(evs) => { for ev in evs { yield Ok(ev); } }
            Err(e) => yield Err(e),
        }
    };
    Box::pin(s)
}

/// Drop terminal escape sequences (`ESC [ ... final`, `ESC ] ... BEL`) a CLI may print
/// even when its output is not a terminal.
pub fn strip_ansi(s: &str) -> String {
    if !s.contains('\u{1b}') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match it.peek() {
            Some('[') => {
                it.next();
                for d in it.by_ref() {
                    if ('@'..='~').contains(&d) {
                        break;
                    }
                }
            }
            Some(']') => {
                it.next();
                while let Some(d) = it.next() {
                    if d == '\u{7}' {
                        break;
                    }
                    if d == '\u{1b}' && it.peek() == Some(&'\\') {
                        it.next();
                        break;
                    }
                }
            }
            Some(_) => {
                it.next();
            }
            None => {}
        }
    }
    out
}

/// Plain-text CLI output: every line is answer text.
#[derive(Default)]
pub struct PlainDecoder {
    started: bool,
}

impl Decoder for PlainDecoder {
    fn frame(&mut self, f: Frame) -> Result<Vec<StreamEvent>, ProviderError> {
        let line = strip_ansi(f.data.trim_end());
        if line.trim().is_empty() && !self.started {
            return Ok(vec![]);
        }
        let text = if self.started { format!("\n{line}") } else { line };
        self.started = true;
        Ok(vec![StreamEvent::TextDelta { text }])
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        vec![StreamEvent::Done { stop_reason: StopReason::EndTurn }]
    }
}

/// Longest prompt passed as one command-line argument (Linux caps a single argument at
/// 128 KiB, Windows a whole command line at 32 767 characters).
const MAX_ARG_PROMPT: usize = if cfg!(windows) { 30_000 } else { 120_000 };

/// Arguments for the CLIs that take the prompt with `-p` and answer in plain text.
pub fn plain_cli_args(kind: &str, model_args: Vec<String>, prompt: &str) -> Result<Vec<String>, ProviderError> {
    if prompt.len() > MAX_ARG_PROMPT {
        return Err(ProviderError::ContextTooLong {
            message: format!("the conversation is too long to pass to the {kind} CLI ({} bytes, at most {MAX_ARG_PROMPT})", prompt.len()),
        });
    }
    // a prompt that starts with '-' would be read as an option
    let p = if prompt.starts_with('-') { format!(" {prompt}") } else { prompt.to_string() };
    let mut args = model_args;
    args.push("-p".into());
    args.push(p);
    if kind == "grok" {
        // no approval prompts in a non-interactive run: actions that need one are refused
        args.push("--permission-mode".into());
        args.push("dontAsk".into());
    }
    Ok(args)
}

fn non_json_line(data: &str) -> Vec<StreamEvent> {
    if data.trim().is_empty() {
        vec![]
    } else {
        vec![StreamEvent::TextDelta { text: format!("{data}\n") }]
    }
}

// ------------------------------------------------------------------ claude

#[derive(Default)]
pub struct ClaudeDecoder {
    partial_text: bool,
    partial_thinking: bool,
    emitted: bool,
    done: bool,
}

impl Decoder for ClaudeDecoder {
    fn frame(&mut self, f: Frame) -> Result<Vec<StreamEvent>, ProviderError> {
        let data = f.data.trim();
        let Ok(v) = serde_json::from_str::<Value>(data) else { return Ok(non_json_line(&f.data)) };
        let mut out = Vec::new();
        match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "stream_event" => {
                let ev = v.get("event").cloned().unwrap_or(Value::Null);
                if ev.get("type").and_then(|t| t.as_str()) == Some("content_block_delta") {
                    match ev.pointer("/delta/type").and_then(|t| t.as_str()) {
                        Some("text_delta") => {
                            if let Some(t) = ev.pointer("/delta/text").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                                self.partial_text = true;
                                self.emitted = true;
                                out.push(StreamEvent::TextDelta { text: t.to_string() });
                            }
                        }
                        Some("thinking_delta") => {
                            if let Some(t) = ev.pointer("/delta/thinking").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                                self.partial_thinking = true;
                                out.push(StreamEvent::ThinkingDelta { text: t.to_string(), signature: None });
                            }
                        }
                        _ => {}
                    }
                }
            }
            "assistant" => {
                // the CLI fabricates a `<synthetic>` assistant message for its own errors (auth, rate limit);
                // the following `result` (is_error) carries the same text and becomes the error.
                if v.pointer("/message/model").and_then(|m| m.as_str()) == Some("<synthetic>") {
                    return Ok(out);
                }
                if let Some(blocks) = v.pointer("/message/content").and_then(|c| c.as_array()) {
                    for b in blocks {
                        match b.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                            "text" if !self.partial_text => {
                                if let Some(t) = b.get("text").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                                    self.emitted = true;
                                    out.push(StreamEvent::TextDelta { text: t.to_string() });
                                }
                            }
                            // already streamed as `thinking_delta` partials: do not repeat it
                            "thinking" if !self.partial_thinking => {
                                if let Some(t) = b.get("thinking").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                                    out.push(StreamEvent::ThinkingDelta { text: t.to_string(), signature: None });
                                }
                            }
                            "tool_use" => {
                                let name = b.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                                out.push(StreamEvent::TextDelta { text: tool_line(name, b.get("input").unwrap_or(&Value::Null)) });
                            }
                            _ => {}
                        }
                    }
                }
                self.partial_text = false;
                self.partial_thinking = false;
            }
            "result" => {
                let is_error = v.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false)
                    || v.get("subtype").and_then(|s| s.as_str()).map(|s| s.starts_with("error") && s != "error_max_turns").unwrap_or(false);
                let result_text = v.get("result").and_then(|r| r.as_str()).unwrap_or("");
                if is_error {
                    let msg = if result_text.is_empty() { "claude CLI reported an error".to_string() } else { result_text.to_string() };
                    return Err(classify_message(&msg));
                }
                if !self.emitted && !result_text.is_empty() {
                    out.push(StreamEvent::TextDelta { text: result_text.to_string() });
                }
                if let Some(u) = v.get("usage") {
                    let g = |k: &str| u.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                    let cached = g("cache_read_input_tokens");
                    out.push(StreamEvent::Usage {
                        usage: Usage {
                            input_tokens: g("input_tokens") + cached + g("cache_creation_input_tokens"),
                            output_tokens: g("output_tokens"),
                            cached_input_tokens: cached,
                            reasoning_tokens: 0,
                        },
                    });
                }
                self.done = true;
                out.push(StreamEvent::Done { stop_reason: StopReason::EndTurn });
            }
            _ => {}
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            vec![]
        } else {
            vec![StreamEvent::Done { stop_reason: StopReason::EndTurn }]
        }
    }
}

// ------------------------------------------------------------------ codex exec (fallback)

#[derive(Default)]
pub struct CodexExecDecoder {
    shown: std::collections::HashSet<String>,
    done: bool,
}

impl Decoder for CodexExecDecoder {
    fn frame(&mut self, f: Frame) -> Result<Vec<StreamEvent>, ProviderError> {
        let Ok(v) = serde_json::from_str::<Value>(f.data.trim()) else { return Ok(non_json_line(&f.data)) };
        let mut out = Vec::new();

        // legacy format: {"id":"0","msg":{"type":"agent_message","message":"..."}}
        if let Some(msg) = v.get("msg").filter(|m| m.is_object()) {
            match msg.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                "agent_message" => {
                    if let Some(t) = msg.get("message").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                        out.push(StreamEvent::TextDelta { text: t.to_string() });
                    }
                }
                "agent_reasoning" => {
                    if let Some(t) = msg.get("text").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                        out.push(StreamEvent::ThinkingDelta { text: t.to_string(), signature: None });
                    }
                }
                "task_complete" => {
                    self.done = true;
                    out.push(StreamEvent::Done { stop_reason: StopReason::EndTurn });
                }
                "error" => return Err(classify_message(msg.get("message").and_then(|m| m.as_str()).unwrap_or("codex error"))),
                _ => {}
            }
            return Ok(out);
        }

        match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "item.started" | "item.completed" => {
                let completed = v.get("type").and_then(|t| t.as_str()) == Some("item.completed");
                let Some(item) = v.get("item") else { return Ok(out) };
                let id = item.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
                match item.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "agent_message" if completed => {
                        if let Some(t) = item.get("text").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                            out.push(StreamEvent::TextDelta { text: t.to_string() });
                        }
                    }
                    "reasoning" if completed => {
                        if let Some(t) = item.get("text").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                            out.push(StreamEvent::ThinkingDelta { text: t.to_string(), signature: None });
                        }
                    }
                    kind @ ("command_execution" | "file_change" | "mcp_tool_call" | "web_search") if self.shown.insert(id.clone()) => {
                        let line = match kind {
                            "command_execution" => format!("\n⚙ shell({})\n", shorten(item.get("command").and_then(|c| c.as_str()).unwrap_or(""), 120)),
                            "file_change" => "\n⚙ edit_files\n".to_string(),
                            "web_search" => format!("\n⚙ web_search({})\n", shorten(item.get("query").and_then(|c| c.as_str()).unwrap_or(""), 120)),
                            _ => format!("\n⚙ {}\n", item.get("tool").and_then(|c| c.as_str()).unwrap_or("tool")),
                        };
                        out.push(StreamEvent::TextDelta { text: line });
                    }
                    _ => {}
                }
            }
            "turn.completed" => {
                if let Some(u) = v.get("usage") {
                    let g = |k: &str| u.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                    out.push(StreamEvent::Usage {
                        usage: Usage { input_tokens: g("input_tokens"), output_tokens: g("output_tokens"), cached_input_tokens: g("cached_input_tokens"), reasoning_tokens: g("reasoning_output_tokens") },
                    });
                }
                self.done = true;
                out.push(StreamEvent::Done { stop_reason: StopReason::EndTurn });
            }
            "turn.failed" => {
                let m = v.pointer("/error/message").and_then(|m| m.as_str()).unwrap_or("codex turn failed");
                return Err(classify_message(m));
            }
            "error" => {
                let m = v.get("message").and_then(|m| m.as_str()).unwrap_or("codex error");
                if !m.to_ascii_lowercase().starts_with("reconnecting") {
                    return Err(classify_message(m));
                }
            }
            _ => {}
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            vec![]
        } else {
            vec![StreamEvent::Done { stop_reason: StopReason::EndTurn }]
        }
    }
}

// ------------------------------------------------------------------ gemini

#[derive(Default)]
pub struct GeminiCliDecoder {
    done: bool,
}

impl Decoder for GeminiCliDecoder {
    fn frame(&mut self, f: Frame) -> Result<Vec<StreamEvent>, ProviderError> {
        let trimmed = f.data.trim();
        let parsed = if trimmed.starts_with('{') { serde_json::from_str::<Value>(trimmed).ok() } else { None };
        let Some(v) = parsed else { return Ok(non_json_line(&f.data)) };
        let mut out = Vec::new();
        match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "message" => {
                if v.get("role").and_then(|r| r.as_str()) == Some("assistant") {
                    if let Some(t) = v.get("content").and_then(|c| c.as_str()).filter(|t| !t.is_empty()) {
                        out.push(StreamEvent::TextDelta { text: t.to_string() });
                    }
                }
            }
            "tool_use" => {
                let name = v.get("tool_name").and_then(|n| n.as_str()).unwrap_or("tool");
                out.push(StreamEvent::TextDelta { text: tool_line(name, v.get("parameters").unwrap_or(&Value::Null)) });
            }
            "error" => {
                let m = v.get("message").and_then(|m| m.as_str()).unwrap_or("gemini CLI error");
                if v.get("severity").and_then(|s| s.as_str()) != Some("warning") {
                    return Err(classify_message(m));
                }
            }
            "result" => {
                if v.get("status").and_then(|s| s.as_str()) == Some("error") {
                    let m = v.pointer("/error/message").and_then(|m| m.as_str()).unwrap_or("gemini CLI error");
                    return Err(classify_message(m));
                }
                if let Some(s) = v.get("stats") {
                    let g = |k: &str| s.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                    let input = g("input_tokens").max(g("input"));
                    let output = g("output_tokens").max(g("output"));
                    if input > 0 || output > 0 {
                        out.push(StreamEvent::Usage { usage: Usage { input_tokens: input, output_tokens: output, cached_input_tokens: g("cached"), reasoning_tokens: 0 } });
                    }
                }
                self.done = true;
                out.push(StreamEvent::Done { stop_reason: StopReason::EndTurn });
            }
            _ => {}
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            vec![]
        } else {
            vec![StreamEvent::Done { stop_reason: StopReason::EndTurn }]
        }
    }
}

// ------------------------------------------------------------------ provider

pub struct CliBridgeProvider {
    cfg: ProviderConfig,
    command: String,
    kind: String,
    codex: Option<Arc<CodexRuntime>>,
    gemini_json: tokio::sync::OnceCell<bool>,
}

fn kind_of(command: &str) -> String {
    // Split on both separators so Windows-style paths resolve the same on every platform.
    let file = command.rsplit(['/', '\\']).next().unwrap_or(command);
    let stem = Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or(file);
    stem.to_ascii_lowercase()
}

impl CliBridgeProvider {
    pub fn new(cfg: ProviderConfig) -> Arc<Self> {
        let command = cfg.cli_command.clone().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| cfg.id.clone());
        let kind = kind_of(&command);
        let codex = if kind == "codex" { resolve(&command).ok().map(CodexRuntime::new) } else { None };
        Arc::new(Self { cfg, command, kind, codex, gemini_json: tokio::sync::OnceCell::new() })
    }

    fn model_args(&self, flag: &str, model: &str) -> Vec<String> {
        let m = model.trim();
        let ok = !m.is_empty() && m != "default" && m != "codex-default" && m.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '[' | ']'));
        if ok {
            vec![flag.to_string(), m.to_string()]
        } else {
            vec![]
        }
    }

    async fn codex_exec(&self, program: PathBuf, req: &ChatRequest, opts: &PromptOptions, cancel: CancellationToken) -> ChatStream {
        let mut args: Vec<String> = vec!["exec".into(), "--json".into(), "--skip-git-repo-check".into()];
        args.extend(self.model_args("-m", &req.model));
        args.push("-".into());
        let prompt = render_transcript(opts.system.as_deref(), &req.messages);
        run_cli(program, args, opts.cwd.clone(), prompt, CodexExecDecoder::default(), cancel, CliOutput::JsonLines)
    }
}

#[async_trait::async_trait]
impl Provider for CliBridgeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let mut models = defaults_only(&self.cfg);
        for m in models.iter_mut() {
            m.capabilities.tools = false;
        }
        if let Some(rt) = &self.codex {
            for (id, name) in rt.list_models().await {
                if models.iter().any(|m| m.id == id) {
                    continue;
                }
                let mut m = base_info(&self.cfg.id, &id);
                m.capabilities = Capabilities { tools: false, vision: false, reasoning: true, streaming: true, json_mode: false };
                m.display_name = name.unwrap_or_else(|| id.clone());
                m.pricing = Pricing::Subscription;
                m.free = false; // needs a paid subscription: never routed as "free"
                derive_tags(&mut m);
                models.push(m);
            }
        }
        Ok(models)
    }

    async fn chat_stream(&self, req: ChatRequest, cancel: CancellationToken) -> Result<ChatStream, ProviderError> {
        let program = {
            let c = self.command.clone();
            tokio::task::spawn_blocking(move || resolve(&c)).await.map_err(|e| ProviderError::other(e.to_string()))??
        };
        let opts = parse_system(req.system.as_deref());
        match self.kind.as_str() {
            "claude" => {
                let mut args: Vec<String> =
                    ["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages", "--no-session-persistence"].iter().map(|s| s.to_string()).collect();
                args.extend(self.model_args("--model", &req.model));
                let prompt = render_transcript(opts.system.as_deref(), &req.messages);
                Ok(run_cli(program, args, opts.cwd.clone(), prompt, ClaudeDecoder::default(), cancel, CliOutput::JsonLines))
            }
            "codex" => {
                if let Some(rt) = &self.codex {
                    let prompt = render_transcript(None, &req.messages);
                    let turn = TurnOptions {
                        model: Some(req.model.clone()),
                        system: opts.system.clone(),
                        prompt,
                        cwd: opts.cwd.clone().unwrap_or_else(|| std::env::current_dir().unwrap_or_default()),
                        web_search: opts.web_search,
                        effort: req.reasoning,
                    };
                    match rt.start_turn(turn, cancel.clone()).await {
                        Ok(s) => return Ok(s),
                        Err(TurnStartError::Provider(e)) => return Err(e),
                        Err(TurnStartError::Unavailable(why)) => {
                            tracing::warn!("codex app-server unavailable ({why}); falling back to `codex exec`");
                        }
                    }
                }
                Ok(self.codex_exec(program, &req, &opts, cancel).await)
            }
            // Qwen Code is a Gemini CLI fork with the same headless flags
            "gemini" | "qwen" => {
                let json_ok = *self
                    .gemini_json
                    .get_or_init(|| async {
                        let p = program.clone();
                        let out = tokio::time::timeout(Duration::from_secs(8), make_command(&p, &["--help".to_string()], None).output()).await;
                        match out {
                            Ok(Ok(o)) => {
                                let t = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
                                t.contains("stream-json")
                            }
                            _ => false,
                        }
                    })
                    .await;
                let mut args: Vec<String> = vec!["-p".into(), "Respond to the conversation transcript provided on stdin.".into()];
                if json_ok {
                    args.push("--output-format".into());
                    args.push("stream-json".into());
                }
                args.extend(self.model_args("-m", &req.model));
                let prompt = render_transcript(opts.system.as_deref(), &req.messages);
                Ok(run_cli(program, args, opts.cwd.clone(), prompt, GeminiCliDecoder::default(), cancel, CliOutput::JsonLines))
            }
            kind @ ("agy" | "grok" | "copilot") => {
                let prompt = render_transcript(opts.system.as_deref(), &req.messages);
                let args = plain_cli_args(kind, self.model_args("--model", &req.model), &prompt)?;
                Ok(run_cli(program, args, opts.cwd.clone(), String::new(), PlainDecoder::default(), cancel, CliOutput::PlainText))
            }
            other => Err(ProviderError::unsupported(format!(
                "unknown CLI '{other}' (supported: claude, codex, gemini, qwen, agy, grok, copilot)"
            ))),
        }
    }

    async fn health(&self) -> Result<(), ProviderError> {
        let info = detect_cli(&self.kind, &self.command).await;
        if !info.installed {
            return Err(ProviderError::Unsupported { message: format!("'{}' CLI is not installed", self.command) });
        }
        if info.logged_in == Some(false) {
            return Err(ProviderError::Auth { message: format!("'{}' CLI is not logged in", self.command) });
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ detection

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CliInfo {
    pub id: String,
    pub command: String,
    pub installed: bool,
    pub logged_in: Option<bool>,
    pub version: Option<String>,
    /// Why it is not signed in, when its own check says so: `"sign_in_again"` (expired login) or `"not_eligible"`
    /// (see [`pm_types::cli_sign_in_problem`]).
    #[serde(default)]
    pub problem: Option<String>,
    /// When the sign-in file it was judged by last changed (unix ms). `None` when a live check answered instead: a
    /// login problem seen in a real run only counts as fixed once the sign-in is newer than it.
    #[serde(default)]
    pub signed_in_at: Option<i64>,
    /// A probe did not answer in time: what is not known is "couldn't check", never "not installed" or "signed out".
    #[serde(default)]
    pub timed_out: bool,
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from)
}

/// Outcome of a short probe run of a CLI (`--version`, `auth status`).
enum Quick {
    /// It ran: did it exit with success, and what did it print.
    Ran(bool, String),
    /// It is still running after the time limit (a slow first start, a network check): nothing is known.
    TimedOut,
    /// It could not be started at all.
    Failed,
}

/// How long a probe may take. Some CLIs need several seconds on a cold start (`claude auth status` about 5 s,
/// a Node based CLI far longer on its first run), so a slow answer is "unknown", never "not installed" or "signed out".
const QUICK_TIMEOUT: Duration = Duration::from_secs(8);

async fn run_quick_within(program: &Path, args: &[&str], limit: Duration) -> Quick {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut c = make_command(program, &args, None);
    c.stdin(Stdio::null());
    let out = match tokio::time::timeout(limit, c.output()).await {
        Err(_) => return Quick::TimedOut,
        Ok(Err(_)) => return Quick::Failed,
        Ok(Ok(o)) => o,
    };
    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&out.stderr).to_string();
    }
    Quick::Ran(out.status.success(), text)
}

/// Detect whether a CLI is installed and (where possible) logged in. `logged_in` is `None` when it cannot be told
/// (no known check, or the check did not answer in time).
pub async fn detect_cli(id: &str, command: &str) -> CliInfo {
    detect_cli_within(id, command, QUICK_TIMEOUT).await
}

async fn detect_cli_within(id: &str, command: &str, limit: Duration) -> CliInfo {
    let mut info =
        CliInfo { id: id.to_string(), command: command.to_string(), installed: false, logged_in: None, version: None, problem: None, signed_in_at: None, timed_out: false };
    let cmd = command.to_string();
    let Ok(Ok(program)) = tokio::task::spawn_blocking(move || resolve(&cmd)).await else { return info };
    info.installed = true;
    // A command that is on PATH but cannot report its version is broken (e.g. an npm install whose platform binary is
    // missing prints "spawn ... ENOENT"): offer it as not installed, so the user is pointed at reinstalling instead of
    // seeing a login prompt for a tool that cannot start. One that is merely slow stays installed.
    match run_quick_within(&program, &["--version"], limit).await {
        Quick::Ran(true, text) => info.version = text.lines().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_string()),
        Quick::TimedOut => {
            info.timed_out = true;
            return info;
        }
        Quick::Ran(false, _) | Quick::Failed => {
            info.installed = false;
            return info;
        }
    }
    let home = home_dir();
    // the sign-in file's last change (unix ms), `None` when it does not exist
    let changed = |p: PathBuf| async move {
        let meta = tokio::fs::metadata(p).await.ok()?;
        let t = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
        Some(t.unwrap_or(0))
    };
    let (logged_in, signed_in_at, problem) = match kind_of(if id.is_empty() { command } else { id }).as_str() {
        "claude" => {
            let base = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).or_else(|| home.clone().map(|h| h.join(".claude")));
            let file = match base {
                Some(b) => changed(b.join(".credentials.json")).await,
                None => None,
            };
            if file.is_some() {
                (Some(true), file, None)
            } else {
                match run_quick_within(&program, &["auth", "status"], limit).await {
                    Quick::Ran(true, _) => (Some(true), None, None),
                    Quick::Ran(false, text) => (Some(false), None, pm_types::cli_sign_in_problem(&text)),
                    // slow or not startable: unknown, not "signed out"
                    Quick::TimedOut => {
                        info.timed_out = true;
                        (None, None, None)
                    }
                    Quick::Failed => (None, None, None),
                }
            }
        }
        "codex" => {
            let base = std::env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| home.clone().map(|h| h.join(".codex")));
            match base {
                Some(b) => {
                    let file = changed(b.join("auth.json")).await;
                    (Some(file.is_some()), file, None)
                }
                None => (None, None, None),
            }
        }
        "gemini" => {
            let file = match home.clone() {
                Some(h) => changed(h.join(".gemini").join("oauth_creds.json")).await,
                None => None,
            };
            if file.is_some() {
                (Some(true), file, None)
            } else {
                (Some(std::env::var_os("GEMINI_API_KEY").is_some()), None, None)
            }
        }
        _ => (None, None, None),
    };
    info.logged_in = logged_in;
    info.signed_in_at = signed_in_at;
    info.problem = problem.map(str::to_string);
    info
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[tokio::test]
    async fn a_cli_that_cannot_report_its_version_is_not_installed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("codex-broken");
        std::fs::write(&bad, "#!/bin/sh\necho 'Error: spawn ENOENT' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o755)).unwrap();
        let info = super::detect_cli("codex-cli", bad.to_str().unwrap()).await;
        assert!(!info.installed && info.version.is_none(), "{info:?}");
        let good = dir.path().join("codex-good");
        std::fs::write(&good, "#!/bin/sh\necho 'codex 1.2.3'\n").unwrap();
        std::fs::set_permissions(&good, std::fs::Permissions::from_mode(0o755)).unwrap();
        let info = super::detect_cli("codex-cli", good.to_str().unwrap()).await;
        assert!(info.installed && info.version.as_deref() == Some("codex 1.2.3"), "{info:?}");
    }

    /// S1-23a: a fake `claude` without a credentials file whose `auth status` says the login expired, or that the
    /// account is not served, reports why; a plain "not logged in" has no special reason.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_cli_check_tells_an_expired_login_from_an_ineligible_account() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("cfg");
        std::fs::create_dir_all(&cfg).unwrap();
        // the credentials file is looked up under CLAUDE_CONFIG_DIR: point it at an empty folder for this process
        std::env::set_var("CLAUDE_CONFIG_DIR", &cfg);
        let fake = |name: &str, status: &str| {
            let p = dir.path().join(name);
            let body = format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'claude 9.9'; exit 0; fi\necho '{status}'\nexit 1\n"
            );
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let expired = fake("claude-expired", "Your login reached its time limit. Please run /login");
        let info = super::detect_cli("claude", expired.to_str().unwrap()).await;
        assert_eq!((info.installed, info.logged_in, info.problem.as_deref()), (true, Some(false), Some("sign_in_again")), "{info:?}");
        let ineligible = fake("claude-tier", "This service is not available for your account");
        let info = super::detect_cli("claude", ineligible.to_str().unwrap()).await;
        assert_eq!(info.problem.as_deref(), Some("not_eligible"), "{info:?}");
        let out = fake("claude-out", "Not logged in");
        let info = super::detect_cli("claude", out.to_str().unwrap()).await;
        assert_eq!((info.logged_in, info.problem.as_deref()), (Some(false), None), "{info:?}");
        // a credentials file: signed in, judged by the file's time
        std::fs::write(cfg.join(".credentials.json"), "{}").unwrap();
        let info = super::detect_cli("claude", out.to_str().unwrap()).await;
        assert!(info.logged_in == Some(true) && info.signed_in_at.is_some_and(|t| t > 0), "{info:?}");
        let missing = super::detect_cli("claude", dir.path().join("no-such-claude").to_str().unwrap()).await;
        assert!(!missing.installed, "{missing:?}");
        std::env::remove_var("CLAUDE_CONFIG_DIR");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_cli_is_installed_and_unknown_not_missing_or_signed_out() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let slow = dir.path().join("claude");
        std::fs::write(&slow, "#!/bin/sh\nsleep 3\necho 'x 1.0'\n").unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
        let info = super::detect_cli_within("claude-cli", slow.to_str().unwrap(), Duration::from_millis(300)).await;
        assert!(info.installed && info.logged_in.is_none() && info.timed_out, "{info:?}");
    }

    /// S1-25: the child of a CLI gets the longer PATH, so a Node script finds `node` when the app started from Finder.
    /// Nothing is started here.
    #[test]
    fn a_cli_child_gets_the_longer_path() {
        let c = make_command(Path::new("pm-no-such-cli"), &[], None);
        let path = c.as_std().get_envs().find(|(k, _)| *k == "PATH").and_then(|(_, v)| v).expect("PATH is set");
        assert_eq!(path, crate::cli_path::augmented_path());
        let e = resolve("pm-no-such-cli").unwrap_err();
        assert!(matches!(&e, ProviderError::Unsupported { message } if message.contains("not found in PATH")), "{e:?}");
    }

    #[test]
    fn cli_env_is_allowlisted() {
        for ok in ["PATH", "HOME", "USERPROFILE", "ANTHROPIC_API_KEY", "LC_CTYPE", "SystemRoot"] {
            assert!(cli_env_allowed(ok), "{ok}");
        }
        for bad in ["AWS_SECRET_ACCESS_KEY", "GITHUB_TOKEN", "GH_TOKEN", "NPM_TOKEN", "DATABASE_URL", "SSH_AUTH_SOCK", "AZURE_CLIENT_SECRET"] {
            assert!(!cli_env_allowed(bad), "{bad}");
        }
    }

    use super::*;
    use crate::stream::replay;
    use serde_json::json;

    #[test]
    fn system_conventions() {
        let dir = std::env::temp_dir();
        let sys = format!("You are helpful.\ncwd: {}\nweb_search: on\nBe brief.", dir.display());
        let o = parse_system(Some(&sys));
        assert_eq!(o.cwd.as_deref(), Some(dir.as_path()));
        assert!(o.web_search);
        assert_eq!(o.system.as_deref(), Some("You are helpful.\nBe brief."));
        let o = parse_system(Some("cwd: /definitely/not/here\nhi"));
        assert!(o.cwd.is_none());
        assert!(!o.web_search);
    }

    #[test]
    fn transcript() {
        let one = render_transcript(None, &[Message::user_text("hello")]);
        assert_eq!(one, "hello");
        let msgs = vec![Message::user_text("a"), Message::assistant_text("b"), Message::user_text("c")];
        let t = render_transcript(Some("sys"), &msgs);
        assert!(t.starts_with("<system>\nsys\n</system>"));
        assert!(t.contains("[user]\na") && t.contains("[assistant]\nb") && t.contains("[user]\nc"));
    }

    #[test]
    fn claude_stream_with_partials() {
        let fx = [
            json!({"type":"system","subtype":"init"}),
            json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Let me "}}}),
            json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"look."}}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"Let me look."},{"type":"tool_use","name":"Read","input":{"file_path":"a.rs"}}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"Done."}]}}),
            json!({"type":"result","subtype":"success","is_error":false,"result":"Done.","usage":{"input_tokens":5,"output_tokens":9,"cache_read_input_tokens":10}}),
        ]
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
            + "\n";
        let evs = replay(Framing::Ndjson, ClaudeDecoder::default(), &fx, 17).unwrap();
        let text: String = evs.iter().filter_map(|e| if let StreamEvent::TextDelta { text } = e { Some(text.as_str()) } else { None }).collect();
        assert_eq!(text, "Let me look.\n⚙ Read(a.rs)\nDone.");
        assert!(evs.iter().any(|e| matches!(e, StreamEvent::Usage { usage } if usage.input_tokens == 15 && usage.output_tokens == 9)));
        assert_eq!(evs.last(), Some(&StreamEvent::Done { stop_reason: StopReason::EndTurn }));
    }

    #[test]
    fn claude_streamed_thinking_is_not_repeated() {
        let fx = [
            json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"plan"}}}),
            json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"plan"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"ls"}}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"unstreamed"}]}}),
            json!({"type":"result","subtype":"success","is_error":false,"result":""}),
        ]
        .iter()
        .map(|v| v.to_string() + "\n")
        .collect::<String>();
        let evs = replay(Framing::Ndjson, ClaudeDecoder::default(), &fx, 1000).unwrap();
        let thinking: Vec<&str> = evs.iter().filter_map(|e| if let StreamEvent::ThinkingDelta { text, .. } = e { Some(text.as_str()) } else { None }).collect();
        assert_eq!(thinking, vec!["plan", "unstreamed"]);
    }

    #[test]
    fn claude_error_result_and_plain_lines() {
        let fx = "{\"type\":\"result\",\"is_error\":true,\"result\":\"Invalid API key. Please run /login\"}\n";
        let e = replay(Framing::Ndjson, ClaudeDecoder::default(), fx, 100).unwrap_err();
        assert!(matches!(e, ProviderError::Auth { .. }));
        let evs = replay(Framing::Ndjson, ClaudeDecoder::default(), "just text\n", 100).unwrap();
        assert_eq!(evs[0], StreamEvent::TextDelta { text: "just text\n".into() });
        assert!(matches!(evs.last(), Some(StreamEvent::Done { .. })));
    }

    #[test]
    fn codex_exec_events() {
        let fx = [
            json!({"type":"thread.started","thread_id":"t"}),
            json!({"type":"item.completed","item":{"id":"i0","type":"reasoning","text":"thinking"}}),
            json!({"type":"item.started","item":{"id":"i1","type":"command_execution","command":"ls"}}),
            json!({"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"ls","exit_code":0}}),
            json!({"type":"item.completed","item":{"id":"i2","type":"agent_message","text":"Hi there"}}),
            json!({"type":"turn.completed","usage":{"input_tokens":3,"cached_input_tokens":1,"output_tokens":4}}),
        ]
        .iter()
        .map(|v| v.to_string() + "\n")
        .collect::<String>();
        let evs = replay(Framing::Ndjson, CodexExecDecoder::default(), &fx, 1000).unwrap();
        assert_eq!(evs[0], StreamEvent::ThinkingDelta { text: "thinking".into(), signature: None });
        assert_eq!(evs[1], StreamEvent::TextDelta { text: "\n⚙ shell(ls)\n".into() });
        assert_eq!(evs[2], StreamEvent::TextDelta { text: "Hi there".into() });
        assert!(matches!(evs[3], StreamEvent::Usage { usage } if usage.input_tokens == 3 && usage.cached_input_tokens == 1));
        assert_eq!(evs.len(), 5);
        // legacy shape + failure
        let legacy = "{\"id\":\"0\",\"msg\":{\"type\":\"agent_message\",\"message\":\"yo\"}}\n{\"id\":\"1\",\"msg\":{\"type\":\"task_complete\"}}\n";
        let evs = replay(Framing::Ndjson, CodexExecDecoder::default(), legacy, 1000).unwrap();
        assert_eq!(evs[0], StreamEvent::TextDelta { text: "yo".into() });
        let e = replay(Framing::Ndjson, CodexExecDecoder::default(), "{\"type\":\"turn.failed\",\"error\":{\"message\":\"usage limit reached\"}}\n", 100).unwrap_err();
        assert!(matches!(e, ProviderError::RateLimited { .. }));
    }

    #[test]
    fn gemini_cli_events() {
        let fx = "{\"type\":\"init\",\"session_id\":\"s\"}\n{\"type\":\"message\",\"role\":\"user\",\"content\":\"q\"}\n{\"type\":\"message\",\"role\":\"assistant\",\"content\":\"Hel\",\"delta\":true}\n{\"type\":\"tool_use\",\"tool_name\":\"read_file\",\"parameters\":{\"path\":\"x\"}}\n{\"type\":\"message\",\"role\":\"assistant\",\"content\":\"lo\",\"delta\":true}\n{\"type\":\"result\",\"status\":\"success\",\"stats\":{\"input_tokens\":4,\"output_tokens\":2}}\n";
        let evs = replay(Framing::Ndjson, GeminiCliDecoder::default(), fx, 9).unwrap();
        let text: String = evs.iter().filter_map(|e| if let StreamEvent::TextDelta { text } = e { Some(text.as_str()) } else { None }).collect();
        assert_eq!(text, "Hel\n⚙ read_file(x)\nlo");
        assert!(matches!(evs.last(), Some(StreamEvent::Done { .. })));
    }

    #[test]
    fn ansi_is_stripped() {
        assert_eq!(strip_ansi("\u{1b}[1;32mok\u{1b}[0m done"), "ok done");
        assert_eq!(strip_ansi("\u{1b}]0;title\u{7}text"), "text");
        assert_eq!(strip_ansi("plain ışık"), "plain ışık");
        assert_eq!(strip_ansi("cut \u{1b}["), "cut ");
    }

    #[test]
    fn plain_output_streams_lines() {
        let evs = replay(Framing::Lines, PlainDecoder::default(), "\n\u{1b}[2mHello\u{1b}[0m\r\n\n{\"a\":1}\n  - item\nbye", 3).unwrap();
        let text: String = evs.iter().filter_map(|e| if let StreamEvent::TextDelta { text } = e { Some(text.as_str()) } else { None }).collect();
        // JSON-looking answer lines stay text; paragraph breaks and indentation are kept
        assert_eq!(text, "Hello\n\n{\"a\":1}\n  - item\nbye");
        assert_eq!(evs.last(), Some(&StreamEvent::Done { stop_reason: StopReason::EndTurn }));
    }

    #[test]
    fn plain_cli_arguments() {
        let a = plain_cli_args("grok", vec!["--model".into(), "m".into()], "hi").unwrap();
        assert_eq!(a, ["--model", "m", "-p", "hi", "--permission-mode", "dontAsk"]);
        let a = plain_cli_args("agy", vec![], "-v please").unwrap();
        assert_eq!(a, ["-p", " -v please"]);
        let a = plain_cli_args("copilot", vec![], "x").unwrap();
        assert_eq!(a, ["-p", "x"]);
        let e = plain_cli_args("agy", vec![], &"x".repeat(MAX_ARG_PROMPT + 1)).unwrap_err();
        assert!(matches!(e, ProviderError::ContextTooLong { .. }));
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    async fn collect(s: ChatStream) -> Vec<Result<StreamEvent, ProviderError>> {
        use futures::StreamExt;
        s.collect().await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn plain_cli_failure_on_stdout_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = script(dir.path(), "agy", "echo 'Error: not signed in. Please log in.'\nexit 1");
        let out = collect(run_cli(p, vec![], None, String::new(), PlainDecoder::default(), CancellationToken::new(), CliOutput::PlainText)).await;
        assert!(matches!(out.last(), Some(Err(ProviderError::Auth { .. }))), "{out:?}");
        // a successful plain answer
        let p = script(dir.path(), "agy2", "echo 'line one'\necho 'line two'");
        let out = collect(run_cli(p, vec![], None, String::new(), PlainDecoder::default(), CancellationToken::new(), CliOutput::PlainText)).await;
        let text: String = out.iter().filter_map(|e| if let Ok(StreamEvent::TextDelta { text }) = e { Some(text.as_str()) } else { None }).collect();
        assert_eq!(text, "line one\nline two");
        assert!(matches!(out.last(), Some(Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn }))));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stderr_tail_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        // 40 KB of noise on stderr, then the real reason, then a failing exit
        let p = script(dir.path(), "noisy", "i=0; while [ $i -lt 800 ]; do echo 'warning: something unimportant happened here....' >&2; i=$((i+1)); done; echo 'rate limit reached, try later' >&2; exit 3");
        let out = collect(run_cli(p, vec![], None, String::new(), ClaudeDecoder::default(), CancellationToken::new(), CliOutput::JsonLines)).await;
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(matches!(&out[0], Err(ProviderError::RateLimited { .. })), "{out:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_stops_a_cli() {
        let dir = tempfile::tempdir().unwrap();
        let p = script(dir.path(), "slow", "echo start\nsleep 30\necho never");
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            c2.cancel();
        });
        let t = std::time::Instant::now();
        let out = collect(run_cli(p, vec![], None, String::new(), PlainDecoder::default(), cancel, CliOutput::PlainText)).await;
        assert!(t.elapsed() < Duration::from_secs(10));
        assert!(matches!(out.last(), Some(Ok(StreamEvent::Done { stop_reason: StopReason::Cancelled }))), "{out:?}");
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of("claude"), "claude");
        assert_eq!(kind_of("C:\\x\\codex.cmd"), "codex");
    }
}
