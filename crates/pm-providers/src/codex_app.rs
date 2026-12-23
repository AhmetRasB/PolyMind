//! Client for `codex app-server`: JSON-RPC over stdio, one JSON message per line.
//!
//! Written from the public protocol definitions of the openai/codex repository
//! (Apache-2.0), `codex-rs/app-server-protocol` (`src/protocol/common.rs`, `rpc.rs`,
//! `v1.rs`, `v2/{thread,turn,item,notification,shared,model}.rs`) and the
//! `codex-rs/app-server` README. No code was copied; only wire names and field
//! shapes are taken from there.
//!
//! Wire facts used (messages omit the `"jsonrpc"` field):
//! - requests `initialize` (+ `initialized` notification), `thread/start`, `turn/start`,
//!   `turn/interrupt`, `thread/unsubscribe`, `model/list`
//! - notifications `item/agentMessage/delta`, `item/reasoning/summaryTextDelta`,
//!   `item/reasoning/textDelta`, `thread/tokenUsage/updated`, `error`, `turn/completed`
//!
//! Design: one long-lived app-server child shared by all requests (re-spawned when it
//! dies, with a back-off after repeated failures). Each request is an ephemeral thread
//! with a single turn, read-only sandbox and approval policy `never`; notifications are
//! routed to the request by thread id. A stream ends with exactly one terminal event
//! (`Done`, or one `Err`). The child runs with an allowlisted environment only.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use pm_types::*;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, Mutex};

const INIT_TIMEOUT: Duration = Duration::from_secs(25);
const RPC_TIMEOUT: Duration = Duration::from_secs(60);
const IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const BACKOFF_AFTER: u32 = 3;
const BACKOFF_WINDOW: Duration = Duration::from_secs(30);

// ------------------------------------------------------------------ error mapping

/// Map free-form codex error text to a `ProviderError`.
pub(crate) fn classify_message(msg: &str) -> ProviderError {
    classify_message_raw(msg).scrubbed()
}

fn classify_message_raw(msg: &str) -> ProviderError {
    let m = msg.trim();
    let l = m.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| l.contains(n));
    let message = if m.is_empty() { "codex error".to_string() } else { m.to_string() };
    // The tool itself cannot start (an npm install whose platform binary is missing): not installed, try another model.
    if has(&["enoent", "cannot find module"]) {
        return ProviderError::Unsupported { message };
    }
    // An account the tool will not serve any more: an expired login, or a sign-in tier the service no longer accepts.
    if has(&["ineligibletier", "ineligible tier", "ineligible_tier", "reached its time limit", "login has expired", "session has expired", "session expired", "please run /login", "run /login", "re-authenticate", "reauthenticate"]) {
        return ProviderError::Auth { message };
    }
    if has(&["not logged in", "login required", "please log in", "please login", "log in to", "sign in", "unauthorized", "401", "invalid api key", "incorrect api key", "authentication", "codex login", "missing bearer", "token expired"]) {
        ProviderError::Auth { message }
    } else if has(&["quota", "insufficient_quota", "billing", "spend limit", "out of credits", "run out of credits"]) {
        ProviderError::QuotaExhausted { message }
    } else if has(&["usage limit", "rate limit", "rate_limit", "ratelimit", "429", "too many requests", "overloaded"]) {
        ProviderError::RateLimited { retry_after_ms: None, message }
    } else if has(&["model_not_found"]) || (l.contains("model") && has(&["not found", "does not exist", "unknown model", "not supported", "not available"])) {
        ProviderError::ModelNotFound { message }
    } else if has(&["context length", "context window", "context_length", "maximum context"]) {
        ProviderError::ContextTooLong { message }
    } else {
        ProviderError::Other { message }
    }
}

/// Map a `TurnError` object (`message` + `codexErrorInfo`) to a `ProviderError`.
fn classify_turn_error(err: &Value) -> ProviderError {
    let message = err.get("message").and_then(|m| m.as_str()).unwrap_or("codex turn failed").to_string();
    let info = match err.get("codexErrorInfo") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Object(o)) => o.keys().next().cloned(),
        _ => None,
    };
    match info.as_deref() {
        Some("apiKeySpendLimitExceeded" | "projectSpendLimitExceeded" | "organizationSpendLimitExceeded" | "gatewaySpendLimitExceeded" | "sessionBudgetExceeded") => {
            ProviderError::QuotaExhausted { message }
        }
        Some("usageLimitExceeded" | "rateLimitExceeded" | "serverOverloaded") => ProviderError::RateLimited { retry_after_ms: None, message },
        Some("modelNotFound") => ProviderError::ModelNotFound { message },
        Some("unauthorized") => ProviderError::Auth { message },
        Some("contextWindowExceeded") => ProviderError::ContextTooLong { message },
        Some("badRequest") => ProviderError::BadRequest { message },
        Some("httpConnectionFailed" | "responseStreamConnectionFailed" | "responseStreamDisconnected") => ProviderError::Network { message },
        Some("internalServerError") => ProviderError::Server { status: 500, message },
        _ => classify_message(&message),
    }
}

// ------------------------------------------------------------------ turn state machine

/// Converts the notifications of one turn into stream events. Emits exactly one
/// terminal item (`Done` or an `Err`); everything after that is ignored.
#[derive(Default)]
pub(crate) struct TurnMachine {
    ended: bool,
    usage: Option<Usage>,
}

type Out = Result<StreamEvent, ProviderError>;

fn n(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(|x| x.as_i64()).unwrap_or(0).max(0) as u64
}

impl TurnMachine {
    pub fn is_ended(&self) -> bool {
        self.ended
    }

    fn finish_ok(&mut self, reason: StopReason) -> Vec<Out> {
        self.ended = true;
        let mut out = Vec::new();
        if let Some(u) = self.usage.take() {
            out.push(Ok(StreamEvent::Usage { usage: u }));
        }
        out.push(Ok(StreamEvent::Done { stop_reason: reason }));
        out
    }

    fn finish_err(&mut self, e: ProviderError) -> Vec<Out> {
        self.ended = true;
        vec![Err(e)]
    }

    pub fn feed(&mut self, method: &str, params: &Value) -> Vec<Out> {
        if self.ended {
            return vec![];
        }
        let delta = || params.get("delta").and_then(|d| d.as_str()).filter(|d| !d.is_empty()).map(str::to_string);
        match method {
            "item/agentMessage/delta" => delta().map(|text| vec![Ok(StreamEvent::TextDelta { text })]).unwrap_or_default(),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                delta().map(|text| vec![Ok(StreamEvent::ThinkingDelta { text, signature: None })]).unwrap_or_default()
            }
            "thread/tokenUsage/updated" => {
                if let Some(t) = params.pointer("/tokenUsage/total") {
                    self.usage = Some(Usage {
                        input_tokens: n(t, "inputTokens"),
                        output_tokens: n(t, "outputTokens"),
                        cached_input_tokens: n(t, "cachedInputTokens"),
                        reasoning_tokens: n(t, "reasoningOutputTokens"),
                    });
                }
                vec![]
            }
            "error" => {
                if params.get("willRetry").and_then(|w| w.as_bool()).unwrap_or(false) {
                    return vec![];
                }
                let err = params.get("error").cloned().unwrap_or(Value::Null);
                self.finish_err(classify_turn_error(&err))
            }
            "turn/completed" => {
                let turn = params.get("turn").unwrap_or(&Value::Null);
                match turn.get("status").and_then(|s| s.as_str()) {
                    Some("completed") => self.finish_ok(StopReason::EndTurn),
                    Some("interrupted") => self.finish_ok(StopReason::Cancelled),
                    Some("failed") => {
                        let err = turn.get("error").cloned().unwrap_or(Value::Null);
                        self.finish_err(if err.is_null() { ProviderError::other("codex turn failed") } else { classify_turn_error(&err) })
                    }
                    // `inProgress` or unknown: not terminal.
                    _ => vec![],
                }
            }
            _ => vec![],
        }
    }

    /// The app-server went away before the turn ended.
    pub fn on_disconnect(&mut self) -> Vec<Out> {
        if self.ended {
            return vec![];
        }
        self.finish_err(ProviderError::network("codex app-server exited during the turn"))
    }
}

// ------------------------------------------------------------------ model list parsing

/// Parse a `model/list` result into `(id, display name)` pairs plus the next cursor.
pub(crate) fn parse_model_list(result: &Value) -> (Vec<(String, Option<String>)>, Option<String>) {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    if let Some(items) = result.get("data").and_then(|d| d.as_array()) {
        for it in items {
            if it.get("hidden").and_then(|h| h.as_bool()).unwrap_or(false) {
                continue;
            }
            let id = it.get("model").and_then(|v| v.as_str()).or_else(|| it.get("id").and_then(|v| v.as_str())).map(str::trim).unwrap_or("");
            if id.is_empty() || out.iter().any(|(i, _)| i == id) {
                continue;
            }
            let name = it.get("displayName").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty() && *s != id).map(str::to_string);
            out.push((id.to_string(), name));
        }
    }
    let next = result.get("nextCursor").and_then(|c| c.as_str()).filter(|c| !c.is_empty()).map(str::to_string);
    (out, next)
}

// ------------------------------------------------------------------ connection

#[derive(Debug, Clone)]
struct RpcError {
    code: i64,
    message: String,
}

type Notif = (String, Value);

/// One live stdio connection to an app-server.
struct Conn {
    tx: mpsc::UnboundedSender<String>,
    pending: StdMutex<HashMap<i64, oneshot::Sender<Result<Value, RpcError>>>>,
    routes: StdMutex<HashMap<String, mpsc::UnboundedSender<Notif>>>,
    next_id: AtomicI64,
    alive: AtomicBool,
    good_turns: AtomicU32,
    kill: tokio_util::sync::CancellationToken,
    stderr_tail: Arc<StdMutex<String>>,
}

impl Conn {
    fn start<R, W>(reader: R, mut writer: W, kill: tokio_util::sync::CancellationToken, stderr_tail: Arc<StdMutex<String>>) -> Arc<Conn>
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let conn = Arc::new(Conn {
            tx,
            pending: StdMutex::new(HashMap::new()),
            routes: StdMutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            alive: AtomicBool::new(true),
            good_turns: AtomicU32::new(0),
            kill,
            stderr_tail,
        });
        // writer
        {
            let c = conn.clone();
            tokio::spawn(async move {
                while let Some(line) = rx.recv().await {
                    if writer.write_all(line.as_bytes()).await.is_err() || writer.write_all(b"\n").await.is_err() || writer.flush().await.is_err() {
                        break;
                    }
                }
                c.mark_dead();
            });
        }
        // reader
        {
            let c = conn.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(reader).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    c.dispatch(&line);
                }
                c.mark_dead();
            });
        }
        conn
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Fail all waiters, close all routes, ask the child to be killed.
    fn mark_dead(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let pending: Vec<_> = self.pending.lock().map(|mut p| p.drain().collect()).unwrap_or_default();
        for (_, s) in pending {
            let _ = s.send(Err(RpcError { code: -1, message: "codex app-server connection closed".into() }));
        }
        if let Ok(mut r) = self.routes.lock() {
            r.clear(); // dropping the senders ends every routed stream
        }
        self.kill.cancel();
    }

    fn send_value(&self, v: &Value) -> bool {
        self.is_alive() && self.tx.send(v.to_string()).is_ok()
    }

    fn dispatch(&self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            tracing::debug!("codex app-server: non-JSON line ignored");
            return;
        };
        let method = v.get("method").and_then(|m| m.as_str());
        let id = v.get("id");
        match (method, id) {
            // server -> client request (approvals etc.): we never grant anything
            (Some(_), Some(id)) => {
                let _ = self.send_value(&json!({ "id": id, "error": { "code": -32601, "message": "not supported by this client" } }));
            }
            (Some(method), None) => {
                let params = v.get("params").cloned().unwrap_or(Value::Null);
                let tid = params
                    .get("threadId")
                    .and_then(|t| t.as_str())
                    .or_else(|| params.pointer("/thread/id").and_then(|t| t.as_str()))
                    .map(str::to_string);
                if let Some(tid) = tid {
                    let target = self.routes.lock().ok().and_then(|r| r.get(&tid).cloned());
                    if let Some(t) = target {
                        let _ = t.send((method.to_string(), params));
                    }
                }
            }
            (None, Some(id)) => {
                let Some(id) = id.as_i64() else { return };
                let waiter = self.pending.lock().ok().and_then(|mut p| p.remove(&id));
                let Some(waiter) = waiter else { return };
                let res = if let Some(e) = v.get("error") {
                    Err(RpcError {
                        code: e.get("code").and_then(|c| c.as_i64()).unwrap_or(0),
                        message: e.get("message").and_then(|m| m.as_str()).unwrap_or("codex app-server error").to_string(),
                    })
                } else {
                    Ok(v.get("result").cloned().unwrap_or(Value::Null))
                };
                let _ = waiter.send(res);
            }
            _ => {}
        }
    }

    async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, RpcError> {
        if !self.is_alive() {
            return Err(RpcError { code: -1, message: "codex app-server is not running".into() });
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (s, r) = oneshot::channel();
        if let Ok(mut p) = self.pending.lock() {
            p.insert(id, s);
        }
        if !self.send_value(&json!({ "id": id, "method": method, "params": params })) || !self.is_alive() {
            if let Ok(mut p) = self.pending.lock() {
                p.remove(&id);
            }
            return Err(RpcError { code: -1, message: "codex app-server is not running".into() });
        }
        match tokio::time::timeout(timeout, r).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(RpcError { code: -1, message: "codex app-server connection closed".into() }),
            Err(_) => {
                if let Ok(mut p) = self.pending.lock() {
                    p.remove(&id);
                }
                Err(RpcError { code: -2, message: format!("codex app-server did not answer `{method}` in time") })
            }
        }
    }

    /// Fire-and-forget request (used from `Drop`); the response is ignored.
    fn request_detached(&self, method: &str, params: Value) {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let _ = self.send_value(&json!({ "id": id, "method": method, "params": params }));
    }

    fn notify(&self, method: &str) {
        let _ = self.send_value(&json!({ "method": method }));
    }

    async fn handshake(&self) -> Result<(), RpcError> {
        let params = json!({ "clientInfo": { "name": "polymind", "title": "Polymind", "version": env!("CARGO_PKG_VERSION") } });
        self.request("initialize", params, INIT_TIMEOUT).await?;
        self.notify("initialized");
        Ok(())
    }

    fn register(&self, thread_id: &str) -> mpsc::UnboundedReceiver<Notif> {
        let (t, r) = mpsc::unbounded_channel();
        if let Ok(mut routes) = self.routes.lock() {
            routes.insert(thread_id.to_string(), t);
        }
        r
    }

    fn unregister(&self, thread_id: &str) {
        if let Ok(mut routes) = self.routes.lock() {
            routes.remove(thread_id);
        }
    }
}

/// Cleans up a request's thread when its stream ends or is dropped.
struct TurnGuard {
    conn: Arc<Conn>,
    thread_id: String,
    turn_id: String,
    finished: bool,
}

impl TurnGuard {
    fn finish(&mut self) {
        self.finished = true;
    }
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.conn.request_detached("turn/interrupt", json!({ "threadId": self.thread_id, "turnId": self.turn_id }));
        } else {
            self.conn.good_turns.fetch_add(1, Ordering::SeqCst);
        }
        self.conn.unregister(&self.thread_id);
        self.conn.request_detached("thread/unsubscribe", json!({ "threadId": self.thread_id }));
    }
}

// ------------------------------------------------------------------ process spawning

/// Environment variables the app-server child may see.
const ENV_ALLOW: &[&str] = &[
    "PATH", "PATHEXT", "SystemRoot", "SystemDrive", "windir", "ComSpec", "OS", "TEMP", "TMP", "TMPDIR", "USERPROFILE", "HOMEDRIVE", "HOMEPATH",
    "APPDATA", "LOCALAPPDATA", "ProgramData", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "CommonProgramFiles", "CommonProgramFiles(x86)",
    "COMPUTERNAME", "USERNAME", "USERDOMAIN", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "HOME", "USER", "LOGNAME", "SHELL", "LANG",
    "LANGUAGE", "LC_ALL", "TERM", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY",
    "ALL_PROXY", "http_proxy", "https_proxy", "no_proxy", "all_proxy", "SSL_CERT_FILE", "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS", "REQUESTS_CA_BUNDLE",
    "CODEX_HOME", "CODEX_API_KEY", "OPENAI_API_KEY", "OPENAI_BASE_URL",
];

fn env_allowed(name: &str) -> bool {
    ENV_ALLOW.iter().any(|k| if cfg!(windows) { k.eq_ignore_ascii_case(name) } else { *k == name }) || name.starts_with("LC_")
}

async fn spawn_conn(program: &PathBuf) -> Result<Arc<Conn>, String> {
    let mut cmd = Command::new(program);
    cmd.arg("app-server").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        if k.to_str().is_some_and(env_allowed) {
            cmd.env(k, v);
        }
    }
    // codex is a Node script: it needs `node`, which a Finder-launched app's PATH does not have
    cmd.env("PATH", crate::cli_path::augmented_path());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = cmd.spawn().map_err(|e| format!("cannot start {} app-server: {e}", program.display()))?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr = child.stderr.take();
    let tail = Arc::new(StdMutex::new(String::new()));
    if let Some(mut e) = stderr {
        let t = tail.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut buf = [0u8; 2048];
            while let Ok(k) = e.read(&mut buf).await {
                if k == 0 {
                    break;
                }
                if let Ok(mut s) = t.lock() {
                    s.push_str(&String::from_utf8_lossy(&buf[..k]));
                    if s.len() > 4096 {
                        let cut = s.len() - 4096;
                        let cut = (cut..s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(s.len());
                        s.drain(..cut);
                    }
                }
            }
        });
    }
    let kill = tokio_util::sync::CancellationToken::new();
    let conn = Conn::start(stdout, stdin, kill.clone(), tail);
    {
        let c = conn.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = child.wait() => {}
                _ = kill.cancelled() => { let _ = child.start_kill(); let _ = child.wait().await; }
            }
            c.mark_dead();
        });
    }
    Ok(conn)
}

// ------------------------------------------------------------------ runtime

pub enum TurnStartError {
    /// The app-server is unusable; the caller should fall back to `codex exec`.
    Unavailable(String),
    Provider(ProviderError),
}

#[derive(Debug, Clone)]
pub struct TurnOptions {
    pub model: Option<String>,
    pub system: Option<String>,
    pub prompt: String,
    pub cwd: PathBuf,
    pub web_search: bool,
    pub effort: Option<ReasoningEffort>,
}

#[derive(Default)]
struct Inner {
    conn: Option<Arc<Conn>>,
    failures: u32,
    last_failure: Option<Instant>,
}

pub struct CodexRuntime {
    program: PathBuf,
    inner: Mutex<Inner>,
}

fn effort_str(e: ReasoningEffort) -> &'static str {
    match e {
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
    }
}

fn model_arg(m: &Option<String>) -> Option<String> {
    m.as_deref().map(str::trim).filter(|m| !m.is_empty() && *m != "default" && *m != "codex-default").map(str::to_string)
}

impl CodexRuntime {
    pub fn new(program: PathBuf) -> Arc<Self> {
        Arc::new(Self { program, inner: Mutex::new(Inner::default()) })
    }

    #[cfg(test)]
    async fn with_connection(conn: Arc<Conn>) -> Arc<Self> {
        let rt = Self::new(PathBuf::from("codex-test-double"));
        rt.inner.lock().await.conn = Some(conn);
        rt
    }

    /// A live, initialized connection (spawning one if needed).
    async fn conn(&self) -> Result<Arc<Conn>, String> {
        let mut g = self.inner.lock().await;
        if let Some(c) = &g.conn {
            if c.is_alive() {
                return Ok(c.clone());
            }
            if c.good_turns.load(Ordering::SeqCst) > 0 {
                g.failures = 0;
            } else {
                g.failures += 1;
                g.last_failure = Some(Instant::now());
            }
            g.conn = None;
        }
        if g.failures >= BACKOFF_AFTER && g.last_failure.is_some_and(|t| t.elapsed() < BACKOFF_WINDOW) {
            return Err("codex app-server keeps failing; backing off".into());
        }
        let started = async {
            let c = spawn_conn(&self.program).await?;
            match c.handshake().await {
                Ok(()) => Ok(c),
                Err(e) => {
                    let tail = c.stderr_tail.lock().map(|s| s.trim().to_string()).unwrap_or_default();
                    c.mark_dead();
                    let tail: String = tail.chars().rev().take(300).collect::<Vec<_>>().into_iter().rev().collect();
                    Err(format!("codex app-server handshake failed: {}{}", e.message, if tail.is_empty() { String::new() } else { format!(" ({tail})") }))
                }
            }
        };
        match started.await {
            Ok(c) => {
                g.conn = Some(c.clone());
                Ok(c)
            }
            Err(e) => {
                g.failures += 1;
                g.last_failure = Some(Instant::now());
                Err(e)
            }
        }
    }

    /// Models offered by the logged-in account: `(id, display name)`. Empty on any failure.
    pub async fn list_models(&self) -> Vec<(String, Option<String>)> {
        let Ok(conn) = self.conn().await else { return vec![] };
        let mut all: Vec<(String, Option<String>)> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c, "limit": 100 }),
                None => json!({ "limit": 100 }),
            };
            let Ok(res) = conn.request("model/list", params, Duration::from_secs(20)).await else { break };
            let (page, next) = parse_model_list(&res);
            for m in page {
                if !all.iter().any(|(i, _)| *i == m.0) {
                    all.push(m);
                }
            }
            match next {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        all
    }

    fn rpc_failure(e: RpcError) -> TurnStartError {
        if e.code >= 0 {
            // an error answer from a live server
            match classify_message(&e.message) {
                ProviderError::Other { message } if matches!(e.code, -32700 | -32600 | -32601 | -32602) => TurnStartError::Unavailable(message),
                other => TurnStartError::Provider(other),
            }
        } else {
            TurnStartError::Unavailable(e.message)
        }
    }

    pub async fn start_turn(&self, opts: TurnOptions, cancel: CancellationToken) -> Result<ChatStream, TurnStartError> {
        if cancel.is_cancelled() {
            return Err(TurnStartError::Provider(ProviderError::Cancelled));
        }
        let conn = self.conn().await.map_err(TurnStartError::Unavailable)?;

        let mut tp = json!({
            "cwd": opts.cwd.to_string_lossy(),
            "approvalPolicy": "never",
            "sandbox": "read-only",
            "ephemeral": true,
            "serviceName": "polymind",
        });
        if let Some(m) = model_arg(&opts.model) {
            tp["model"] = json!(m);
        }
        if let Some(s) = opts.system.as_deref().filter(|s| !s.trim().is_empty()) {
            tp["developerInstructions"] = json!(s);
        }
        if opts.web_search {
            tp["config"] = json!({ "web_search": "live" });
        }
        let started = tokio::select! {
            _ = cancel.cancelled() => return Err(TurnStartError::Provider(ProviderError::Cancelled)),
            r = conn.request("thread/start", tp, RPC_TIMEOUT) => r.map_err(Self::rpc_failure)?,
        };
        let thread_id = started
            .pointer("/thread/id")
            .and_then(|t| t.as_str())
            .map(str::to_string)
            .ok_or_else(|| TurnStartError::Unavailable("thread/start returned no thread id".into()))?;
        let mut rx = conn.register(&thread_id);

        let mut up = json!({
            "threadId": thread_id,
            "input": [{ "type": "text", "text": opts.prompt, "text_elements": [] }],
            "approvalPolicy": "never",
            "sandboxPolicy": { "type": "readOnly" },
        });
        if let Some(e) = opts.effort {
            up["effort"] = json!(effort_str(e));
        }
        if let Some(m) = model_arg(&opts.model) {
            up["model"] = json!(m);
        }
        let started = tokio::select! {
            _ = cancel.cancelled() => {
                conn.unregister(&thread_id);
                conn.request_detached("thread/unsubscribe", json!({ "threadId": thread_id }));
                return Err(TurnStartError::Provider(ProviderError::Cancelled));
            }
            r = conn.request("turn/start", up, RPC_TIMEOUT) => r,
        };
        let turn_id = match started {
            Ok(v) => v.pointer("/turn/id").and_then(|t| t.as_str()).unwrap_or_default().to_string(),
            Err(e) => {
                conn.unregister(&thread_id);
                conn.request_detached("thread/unsubscribe", json!({ "threadId": thread_id }));
                return Err(Self::rpc_failure(e));
            }
        };

        let mut guard = TurnGuard { conn: conn.clone(), thread_id: thread_id.clone(), turn_id, finished: false };
        let stream = async_stream::stream! {
            let mut machine = TurnMachine::default();
            loop {
                let item = tokio::select! {
                    _ = cancel.cancelled() => {
                        // guard's Drop sends the interrupt
                        yield Ok(StreamEvent::Done { stop_reason: StopReason::Cancelled });
                        return;
                    }
                    r = tokio::time::timeout(IDLE_TIMEOUT, rx.recv()) => r,
                };
                let outs = match item {
                    Ok(Some((method, params))) => machine.feed(&method, &params),
                    Ok(None) => machine.on_disconnect(),
                    Err(_) => {
                        machine.ended = true;
                        vec![Err(ProviderError::network("codex app-server sent nothing for 15 minutes"))]
                    }
                };
                for o in outs {
                    yield o;
                }
                if machine.is_ended() {
                    guard.finish();
                    return;
                }
            }
        };
        Ok(Box::pin(stream))
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    fn cls(s: &str) -> ProviderError {
        classify_message(s)
    }

    #[test]
    fn classify_maps_common_messages() {
        assert!(matches!(cls("Not logged in. Run `codex login`"), ProviderError::Auth { .. }));
        assert!(matches!(cls("401 Unauthorized"), ProviderError::Auth { .. }));
        assert!(matches!(cls("You've hit your usage limit. Try again later."), ProviderError::RateLimited { .. }));
        assert!(matches!(cls("insufficient_quota: exceeded your current quota"), ProviderError::QuotaExhausted { .. }));
        assert!(matches!(cls("429 Too Many Requests"), ProviderError::RateLimited { .. }));
        assert!(matches!(cls("rate limit reached for requests"), ProviderError::RateLimited { .. }));
        assert!(matches!(cls("The model `foo` does not exist"), ProviderError::ModelNotFound { .. }));
        assert!(matches!(cls("model_not_found"), ProviderError::ModelNotFound { .. }));
        assert!(matches!(cls("exceeds the context window"), ProviderError::ContextTooLong { .. }));
        assert!(matches!(cls("something odd happened"), ProviderError::Other { .. }));
        assert!(matches!(cls(""), ProviderError::Other { .. }));
    }

    #[test]
    fn classify_expired_logins_and_broken_installs() {
        assert!(matches!(cls("Your login reached its time limit. Please run /login again."), ProviderError::Auth { .. }));
        assert!(matches!(cls("IneligibleTierError: this account tier is not supported"), ProviderError::Auth { .. }));
        assert!(matches!(cls("Error: spawn /usr/local/lib/node_modules/x/bin ENOENT"), ProviderError::Unsupported { .. }));
        // e-mail addresses in a CLI's message do not reach the UI
        match cls("Not logged in as someone@example.com") {
            ProviderError::Auth { message } => assert!(!message.contains("example.com"), "{message}"),
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn classify_turn_error_uses_info() {
        let e = json!({ "message": "boom", "codexErrorInfo": "projectSpendLimitExceeded" });
        assert!(matches!(classify_turn_error(&e), ProviderError::QuotaExhausted { .. }));
        let e = json!({ "message": "boom", "codexErrorInfo": { "httpConnectionFailed": { "httpStatusCode": 502 } } });
        assert!(matches!(classify_turn_error(&e), ProviderError::Network { .. }));
        let e = json!({ "message": "please log in", "codexErrorInfo": null });
        assert!(matches!(classify_turn_error(&e), ProviderError::Auth { .. }));
    }

    #[test]
    fn parses_model_list() {
        let v = json!({
            "data": [
                { "id": "a", "model": "gpt-x", "displayName": "GPT X", "hidden": false },
                { "id": "b", "model": "gpt-y", "displayName": "gpt-y", "hidden": false },
                { "id": "c", "model": "hidden-one", "displayName": "Hidden", "hidden": true },
                { "id": "gpt-x", "model": "gpt-x", "displayName": "dup", "hidden": false },
                { "id": "only-id", "displayName": "", "hidden": false }
            ],
            "nextCursor": "p2"
        });
        let (m, next) = parse_model_list(&v);
        assert_eq!(m, vec![("gpt-x".into(), Some("GPT X".into())), ("gpt-y".into(), None), ("only-id".into(), None)]);
        assert_eq!(next.as_deref(), Some("p2"));
        assert_eq!(parse_model_list(&json!({})).0.len(), 0);
        assert_eq!(parse_model_list(&json!({ "data": [], "nextCursor": null })).1, None);
    }

    fn feed_all(steps: &[(&str, Value)]) -> Vec<Out> {
        let mut m = TurnMachine::default();
        steps.iter().flat_map(|(meth, p)| m.feed(meth, p)).collect()
    }

    #[test]
    fn machine_streams_and_ends_once() {
        let out = feed_all(&[
            ("item/reasoning/summaryTextDelta", json!({ "delta": "thinking" })),
            ("item/agentMessage/delta", json!({ "delta": "Hel" })),
            ("item/agentMessage/delta", json!({ "delta": "" })),
            ("item/agentMessage/delta", json!({ "delta": "lo" })),
            ("thread/tokenUsage/updated", json!({ "tokenUsage": { "total": { "inputTokens": 10, "cachedInputTokens": 4, "outputTokens": 5, "reasoningOutputTokens": 2, "totalTokens": 15 } } })),
            ("turn/completed", json!({ "threadId": "t", "turn": { "id": "u", "status": "completed" } })),
            ("turn/completed", json!({ "threadId": "t", "turn": { "id": "u", "status": "completed" } })),
            ("item/agentMessage/delta", json!({ "delta": "late" })),
        ]);
        let evs: Vec<StreamEvent> = out.into_iter().map(|o| o.unwrap()).collect();
        assert_eq!(
            evs,
            vec![
                StreamEvent::ThinkingDelta { text: "thinking".into(), signature: None },
                StreamEvent::TextDelta { text: "Hel".into() },
                StreamEvent::TextDelta { text: "lo".into() },
                StreamEvent::Usage { usage: Usage { input_tokens: 10, output_tokens: 5, cached_input_tokens: 4, reasoning_tokens: 2 } },
                StreamEvent::Done { stop_reason: StopReason::EndTurn },
            ]
        );
    }

    #[test]
    fn machine_error_is_single_terminal() {
        let out = feed_all(&[
            ("error", json!({ "willRetry": true, "threadId": "t", "turnId": "u", "error": { "message": "reconnecting" } })),
            ("item/agentMessage/delta", json!({ "delta": "x" })),
            ("error", json!({ "willRetry": false, "threadId": "t", "turnId": "u", "error": { "message": "You've hit your usage limit", "codexErrorInfo": "projectSpendLimitExceeded" } })),
            ("turn/completed", json!({ "turn": { "status": "failed", "error": { "message": "again" } } })),
        ]);
        assert_eq!(out.len(), 2);
        assert!(matches!(out[0], Ok(StreamEvent::TextDelta { .. })));
        assert!(matches!(out[1], Err(ProviderError::QuotaExhausted { .. })));
    }

    #[test]
    fn machine_failed_and_interrupted_and_disconnect() {
        let out = feed_all(&[("turn/completed", json!({ "turn": { "status": "failed", "error": { "message": "model not found" } } }))]);
        assert!(matches!(out.as_slice(), [Err(ProviderError::ModelNotFound { .. })]));
        let out = feed_all(&[("turn/completed", json!({ "turn": { "status": "interrupted" } }))]);
        assert!(matches!(out.as_slice(), [Ok(StreamEvent::Done { stop_reason: StopReason::Cancelled })]));
        let mut m = TurnMachine::default();
        assert!(m.feed("turn/completed", &json!({ "turn": { "status": "inProgress" } })).is_empty());
        let d = m.on_disconnect();
        assert!(matches!(d.as_slice(), [Err(ProviderError::Network { .. })]));
        assert!(m.on_disconnect().is_empty());
    }

    #[test]
    fn env_allowlist() {
        assert!(env_allowed("PATH"));
        assert!(env_allowed("CODEX_HOME"));
        assert!(env_allowed("OPENAI_API_KEY"));
        assert!(env_allowed("LC_CTYPE"));
        assert!(!env_allowed("AWS_SECRET_ACCESS_KEY"));
        assert!(!env_allowed("GITHUB_TOKEN"));
        assert!(!env_allowed("ANTHROPIC_API_KEY"));
    }

    // ---- in-process fake app-server over duplex pipes

    #[derive(Clone, Copy, PartialEq)]
    enum Script {
        Normal,
        HangThenInterrupt,
        Die,
    }

    /// Returns the client-side connection plus a log of method names the fake received.
    fn fake_server(script: Script) -> (Arc<Conn>, Arc<StdMutex<Vec<String>>>) {
        let (c_read, s_write) = tokio::io::duplex(64 * 1024);
        let (s_read, c_write) = tokio::io::duplex(64 * 1024);
        let log = Arc::new(StdMutex::new(Vec::new()));
        let log2 = log.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(s_read).lines();
            let mut w = s_write;
            async fn send(w: &mut tokio::io::DuplexStream, v: Value) {
                let mut s = v.to_string();
                s.push('\n');
                w.write_all(s.as_bytes()).await.unwrap();
                w.flush().await.unwrap();
            }
            while let Ok(Some(line)) = lines.next_line().await {
                let v: Value = serde_json::from_str(&line).unwrap();
                let method = v["method"].as_str().unwrap_or("").to_string();
                log2.lock().unwrap().push(method.clone());
                let id = v.get("id").cloned();
                match method.as_str() {
                    "initialize" => send(&mut w, json!({ "id": id, "result": { "userAgent": "fake" } })).await,
                    "model/list" => {
                        let cursor = v["params"]["cursor"].as_str();
                        let res = if cursor.is_none() {
                            json!({ "data": [{ "id": "m1", "model": "m1", "displayName": "Model One", "hidden": false }], "nextCursor": "c2" })
                        } else {
                            json!({ "data": [{ "id": "m2", "model": "m2", "displayName": "m2", "hidden": false }], "nextCursor": null })
                        };
                        send(&mut w, json!({ "id": id, "result": res })).await;
                    }
                    "thread/start" => {
                        // check the safety-relevant parameters
                        let p = &v["params"];
                        assert_eq!(p["approvalPolicy"], "never");
                        assert_eq!(p["sandbox"], "read-only");
                        assert_eq!(p["ephemeral"], true);
                        send(&mut w, json!({ "id": id, "result": { "thread": { "id": "th1" }, "model": "m1" } })).await;
                    }
                    "turn/start" => {
                        let p = &v["params"];
                        assert_eq!(p["threadId"], "th1");
                        assert_eq!(p["sandboxPolicy"]["type"], "readOnly");
                        assert_eq!(p["input"][0]["text"], "hi");
                        send(&mut w, json!({ "id": id, "result": { "turn": { "id": "tu1", "status": "inProgress" } } })).await;
                        match script {
                            Script::Normal => {
                                send(&mut w, json!({ "method": "turn/started", "params": { "threadId": "th1", "turn": { "id": "tu1" } } })).await;
                                send(&mut w, json!({ "method": "item/agentMessage/delta", "params": { "threadId": "other", "turnId": "x", "itemId": "i", "delta": "NOT MINE" } })).await;
                                send(&mut w, json!({ "method": "item/reasoning/textDelta", "params": { "threadId": "th1", "turnId": "tu1", "itemId": "r", "delta": "hmm", "contentIndex": 0 } })).await;
                                send(&mut w, json!({ "method": "item/agentMessage/delta", "params": { "threadId": "th1", "turnId": "tu1", "itemId": "i", "delta": "Hello" } })).await;
                                send(&mut w, json!({ "method": "item/agentMessage/delta", "params": { "threadId": "th1", "turnId": "tu1", "itemId": "i", "delta": " world" } })).await;
                                send(&mut w, json!({ "method": "thread/tokenUsage/updated", "params": { "threadId": "th1", "turnId": "tu1", "tokenUsage": { "total": { "totalTokens": 12, "inputTokens": 7, "cachedInputTokens": 0, "outputTokens": 5, "reasoningOutputTokens": 1 }, "last": {}, "modelContextWindow": 1000 } } })).await;
                                send(&mut w, json!({ "method": "turn/completed", "params": { "threadId": "th1", "turn": { "id": "tu1", "status": "completed", "items": [] } } })).await;
                            }
                            Script::HangThenInterrupt => {
                                send(&mut w, json!({ "method": "item/agentMessage/delta", "params": { "threadId": "th1", "turnId": "tu1", "itemId": "i", "delta": "partial" } })).await;
                            }
                            Script::Die => return, // drops pipes -> EOF on the client
                        }
                    }
                    "turn/interrupt" => {
                        send(&mut w, json!({ "id": id, "result": {} })).await;
                        send(&mut w, json!({ "method": "turn/completed", "params": { "threadId": "th1", "turn": { "id": "tu1", "status": "interrupted" } } })).await;
                    }
                    _ => {
                        if let Some(id) = id {
                            send(&mut w, json!({ "id": id, "result": {} })).await;
                        }
                    }
                }
            }
        });
        let conn = Conn::start(c_read, c_write, tokio_util::sync::CancellationToken::new(), Arc::new(StdMutex::new(String::new())));
        (conn, log)
    }

    fn opts() -> TurnOptions {
        TurnOptions { model: Some("m1".into()), system: Some("be brief".into()), prompt: "hi".into(), cwd: std::env::temp_dir(), web_search: false, effort: Some(ReasoningEffort::Low) }
    }

    async fn collect(mut s: ChatStream) -> Vec<Out> {
        let mut v = Vec::new();
        while let Some(i) = tokio::time::timeout(Duration::from_secs(5), s.next()).await.expect("stream stalled") {
            v.push(i);
        }
        v
    }

    #[tokio::test]
    async fn fake_server_full_turn_and_models() {
        let (conn, log) = fake_server(Script::Normal);
        conn.handshake().await.unwrap();
        let rt = CodexRuntime::with_connection(conn).await;

        let models = rt.list_models().await;
        assert_eq!(models, vec![("m1".into(), Some("Model One".into())), ("m2".into(), None)]);

        let s = rt.start_turn(opts(), CancellationToken::new()).await.ok().expect("turn starts");
        let evs: Vec<StreamEvent> = collect(s).await.into_iter().map(|o| o.unwrap()).collect();
        assert_eq!(
            evs,
            vec![
                StreamEvent::ThinkingDelta { text: "hmm".into(), signature: None },
                StreamEvent::TextDelta { text: "Hello".into() },
                StreamEvent::TextDelta { text: " world".into() },
                StreamEvent::Usage { usage: Usage { input_tokens: 7, output_tokens: 5, cached_input_tokens: 0, reasoning_tokens: 1 } },
                StreamEvent::Done { stop_reason: StopReason::EndTurn },
            ]
        );
        // thread cleanup is sent after the stream is dropped
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(log.lock().unwrap().iter().any(|m| m == "thread/unsubscribe"));
        assert!(!log.lock().unwrap().iter().any(|m| m == "turn/interrupt"), "{:?}", log.lock().unwrap());
    }

    #[tokio::test]
    async fn fake_server_cancel_interrupts() {
        let (conn, log) = fake_server(Script::HangThenInterrupt);
        conn.handshake().await.unwrap();
        let rt = CodexRuntime::with_connection(conn).await;
        let cancel = CancellationToken::new();
        let mut s = rt.start_turn(opts(), cancel.clone()).await.ok().expect("turn starts");
        let first = s.next().await.unwrap().unwrap();
        assert_eq!(first, StreamEvent::TextDelta { text: "partial".into() });
        cancel.cancel();
        let rest: Vec<_> = collect(s).await;
        assert!(matches!(rest.as_slice(), [Ok(StreamEvent::Done { stop_reason: StopReason::Cancelled })]));
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(log.lock().unwrap().iter().any(|m| m == "turn/interrupt"));
    }

    #[tokio::test]
    async fn fake_server_death_yields_one_error() {
        let (conn, _log) = fake_server(Script::Die);
        conn.handshake().await.unwrap();
        let rt = CodexRuntime::with_connection(conn.clone()).await;
        let s = rt.start_turn(opts(), CancellationToken::new()).await.ok().expect("turn starts");
        let out = collect(s).await;
        assert!(matches!(out.as_slice(), [Err(ProviderError::Network { .. })]));
        assert!(!conn.is_alive());
    }

    #[tokio::test]
    async fn missing_program_is_unavailable() {
        let rt = CodexRuntime::new(PathBuf::from("definitely-not-a-real-codex-binary"));
        match rt.start_turn(opts(), CancellationToken::new()).await {
            Err(TurnStartError::Unavailable(_)) => {}
            _ => panic!("expected Unavailable"),
        }
        assert!(rt.list_models().await.is_empty());
    }
}
