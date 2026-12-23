//! Log capture for the Logs and Debug pages.
//!
//! * [`log_layer`] is a `tracing_subscriber` layer that copies every event the process emits into a bounded
//!   in-memory ring buffer ([`log_buffer`]). Secrets are scrubbed BEFORE a line is stored ([`scrub`]), so a
//!   key or token never sits in memory, in `logs.tail` replies or in an exported log file.
//! * The same module keeps the last RPC errors per server (the Debug page lists them).
//!
//! The host installs the layer once at process start, next to its own formatter:
//!
//! ```ignore
//! use tracing_subscriber::layer::SubscriberExt;
//! tracing_subscriber::registry()
//!     .with(filter)
//!     .with(tracing_subscriber::fmt::layer())
//!     .with(pm_ui_server::log_layer())
//!     .try_init();
//! ```

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::Layer;

/// Lines kept in memory (oldest dropped first).
pub const LOG_CAPACITY: usize = 5_000;
/// One stored message is cut at this many characters.
pub const MAX_MESSAGE_CHARS: usize = 4_000;
const MAX_RPC_ERRORS: usize = 100;
const MAX_UNKNOWN_METHODS: usize = 200;

pub const LEVELS: [&str; 5] = ["trace", "debug", "info", "warn", "error"];

/// Rank of a level name (trace = 0 ... error = 4, "fatal" counts as error). `None` for anything else.
pub fn level_rank(level: &str) -> Option<u8> {
    match level.trim().to_ascii_lowercase().as_str() {
        "trace" => Some(0),
        "debug" => Some(1),
        "info" => Some(2),
        "warn" | "warning" => Some(3),
        "error" | "fatal" => Some(4),
        _ => None,
    }
}

// ----------------------------------------------------------------------------- scrubbing

const REDACTED: &str = "[redacted]";

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '~' | '+' | '/' | '=')
}

/// 0 = harmless key, 1 = "token" only (counts are fine), 2 = always a secret.
fn key_kind(word: &str) -> u8 {
    let w = word.to_ascii_lowercase();
    const STRONG: [&str; 14] = [
        "apikey", "api_key", "api-key", "secret", "password", "passwd", "authorization", "cookie", "credential",
        "private_key", "private-key", "access_key", "accesskey", "passphrase",
    ];
    if STRONG.iter().any(|k| w.contains(k)) || w == "auth" || w == "pwd" || w.ends_with("_auth") {
        return 2;
    }
    if w.contains("token") {
        return 1;
    }
    0
}

fn is_plain_value(v: &str) -> bool {
    let v = v.trim();
    v.is_empty()
        || v.parse::<f64>().is_ok()
        || matches!(v.to_ascii_lowercase().as_str(), "true" | "false" | "null" | "none" | "undefined")
}

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36 && [8, 13, 18, 23].iter().all(|&i| b[i] == b'-') && b.iter().enumerate().all(|(i, c)| [8, 13, 18, 23].contains(&i) || c.is_ascii_hexdigit())
}

/// `scheme://user:password@host` -> `scheme://[redacted]@host`.
fn scrub_url_credentials(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == ':' && chars.get(i + 1) == Some(&'/') && chars.get(i + 2) == Some(&'/') {
            out.push_str("://");
            i += 3;
            let start = i;
            let mut end = i;
            while end < chars.len() && !matches!(chars[end], '/' | '?' | '#' | ' ' | '\t' | '"' | '\'' | '<' | '>' | ')' | ']') {
                end += 1;
            }
            let authority: String = chars[start..end].iter().collect();
            if let Some(at) = authority.rfind('@') {
                out.push_str(REDACTED);
                out.push('@');
                out.push_str(&authority[at + 1..]);
            } else {
                out.push_str(&authority);
            }
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `password=hunter2`, `"api_key": "abc"`, `Authorization: Bearer abc`, `?token=abc&x=1`.
fn scrub_key_values(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if !is_word(chars[i]) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let ws = i;
        while i < chars.len() && is_word(chars[i]) {
            i += 1;
        }
        let word: String = chars[ws..i].iter().collect();
        out.extend(&chars[ws..i]);
        let kind = key_kind(&word);
        if kind == 0 {
            continue;
        }
        // key, optional closing quote, separator
        let mut j = i;
        while j < chars.len() && matches!(chars[j], '"' | '\'' | '\\') {
            j += 1;
        }
        while j < chars.len() && chars[j] == ' ' {
            j += 1;
        }
        if !matches!(chars.get(j), Some('=') | Some(':')) {
            continue;
        }
        j += 1;
        if chars.get(j) == Some(&'=') || chars.get(j) == Some(&'>') {
            j += 1; // `==`, `=>`
        }
        while j < chars.len() && chars[j] == ' ' {
            j += 1;
        }
        let mut quote = None;
        while j < chars.len() && chars[j] == '\\' {
            j += 1;
        }
        if matches!(chars.get(j), Some('"') | Some('\'')) {
            quote = Some(chars[j]);
            j += 1;
        }
        let vs = j;
        let whole_rest = word.to_ascii_lowercase().contains("authorization") || word.to_ascii_lowercase().contains("cookie");
        let mut ve = vs;
        match quote {
            Some(q) => {
                while ve < chars.len() && chars[ve] != q {
                    if chars[ve] == '\\' {
                        ve += 1;
                    }
                    ve += 1;
                }
                ve = ve.min(chars.len());
            }
            None if whole_rest => {
                while ve < chars.len() && !matches!(chars[ve], '"' | '\'' | '\n') {
                    ve += 1;
                }
            }
            None => {
                while ve < chars.len() && !chars[ve].is_whitespace() && !matches!(chars[ve], ',' | ';' | '&' | ')' | '}' | ']' | '"' | '\'' | '<' | '>') {
                    ve += 1;
                }
            }
        }
        let value: String = chars[vs..ve].iter().collect();
        if value.is_empty() || value == REDACTED || (kind == 1 && is_plain_value(&value)) {
            continue;
        }
        out.extend(&chars[i..vs]);
        out.push_str(REDACTED);
        i = ve;
    }
    out
}

/// `Bearer abc.def`, `Basic dXNlcjpwYXNz`.
fn scrub_bearer(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_ascii_lowercase()).collect();
    let schemes: [(Vec<char>, usize); 2] = [("bearer ".chars().collect(), 8), ("basic ".chars().collect(), 16)];
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    'outer: while i < chars.len() {
        let boundary = i == 0 || !chars[i - 1].is_ascii_alphanumeric();
        if boundary {
            for (scheme, min_len) in &schemes {
                if !lower[i..].starts_with(scheme) {
                    continue;
                }
                let ts = i + scheme.len();
                let mut te = ts;
                while te < chars.len() && is_token_char(chars[te]) {
                    te += 1;
                }
                let tok: String = chars[ts..te].iter().collect();
                let secret_shape = tok.len() >= 24 || tok.chars().any(|c| c.is_ascii_digit() || matches!(c, '.' | '_' | '-' | '~' | '+' | '/' | '='));
                if tok.len() >= *min_len && secret_shape && tok != REDACTED {
                    out.extend(&chars[i..ts]);
                    out.push_str(REDACTED);
                    i = te;
                    continue 'outer;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

const TOKEN_PREFIXES: [&str; 22] = [
    "sk-", "sk_", "gsk_", "nvapi-", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "xoxb-", "xoxp-", "xoxa-", "xoxs-", "xapp-",
    "AIza", "AKIA", "hf_", "pplx-", "fw_", "r8_", "glpat-",
];

fn looks_secret_run(run: &str) -> bool {
    if run.len() < 12 || run == REDACTED || is_uuid(run) {
        return false;
    }
    for p in TOKEN_PREFIXES {
        if run.starts_with(p) && run.len() >= p.len() + 8 {
            return true;
        }
    }
    if run.len() >= 32 {
        let digits = run.chars().any(|c| c.is_ascii_digit());
        let letters = run.chars().any(|c| c.is_ascii_alphabetic());
        let others = run.chars().filter(|c| !c.is_ascii_alphanumeric()).count();
        return digits && letters && others * 100 <= run.len() * 15;
    }
    false
}

/// Provider key shapes (`sk-...`, `ghp_...`, `AIza...`), JWTs and long random-looking runs.
fn scrub_tokens(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if !is_word(chars[i]) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let st = i;
        while i < chars.len() && is_word(chars[i]) {
            i += 1;
        }
        let run: String = chars[st..i].iter().collect();
        if run.starts_with("eyJ") && run.matches('.').count() >= 2 && run.len() >= 20 {
            out.push_str(REDACTED);
            continue;
        }
        let parts: Vec<&str> = run.split('.').collect();
        for (n, part) in parts.iter().enumerate() {
            if n > 0 {
                out.push('.');
            }
            if looks_secret_run(part) {
                out.push_str(REDACTED);
            } else {
                out.push_str(part);
            }
        }
    }
    out
}

/// Remove secrets from one log line or message. Safe to call on any text; never panics.
pub fn scrub(line: &str) -> String {
    let s = scrub_url_credentials(line);
    let s = scrub_key_values(&s);
    let s = scrub_bearer(&s);
    scrub_tokens(&s)
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max).collect();
    t.push_str("...");
    t
}

// ----------------------------------------------------------------------------- the buffer

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub seq: u64,
    pub ts_ms: i64,
    pub level: &'static str,
    pub target: String,
    pub message: String,
}

impl LogEntry {
    /// The JSON line `pages/logs` parses: `time`, `level`, `subsystem`, `message`.
    pub fn to_line(&self) -> String {
        let time = chrono::DateTime::from_timestamp_millis(self.ts_ms)
            .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            .unwrap_or_default();
        json!({ "time": time, "level": self.level, "subsystem": self.target, "message": self.message }).to_string()
    }
}

#[derive(Default)]
struct Inner {
    entries: VecDeque<LogEntry>,
    next_seq: u64,
    dropped: u64,
}

/// Bounded in-memory log ring.
pub struct LogBuffer {
    inner: Mutex<Inner>,
    capacity: usize,
    layer_attached: AtomicBool,
    notice_added: AtomicBool,
}

/// What `logs.tail` asks for.
#[derive(Debug, Clone, Default)]
pub struct TailQuery {
    pub cursor: Option<u64>,
    pub limit: usize,
    pub max_bytes: usize,
    /// Show only this level and above ("warn" = warn + error).
    pub min_level: Option<u8>,
    /// Case-insensitive substring over target + message.
    pub search: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TailResult {
    pub lines: Vec<String>,
    pub cursor: u64,
    pub size: u64,
    pub truncated: bool,
    pub reset: bool,
    pub skipped: u64,
}

impl LogBuffer {
    pub fn new(capacity: usize) -> Self {
        Self { inner: Mutex::new(Inner::default()), capacity: capacity.max(1), layer_attached: AtomicBool::new(false), notice_added: AtomicBool::new(false) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Store one line (scrubbed, clipped). `level` is one of [`LEVELS`].
    pub fn push(&self, level: &str, target: &str, message: &str) {
        let level = LEVELS.iter().copied().find(|l| *l == level.to_ascii_lowercase()).unwrap_or("info");
        let entry_msg = clip(&scrub(message), MAX_MESSAGE_CHARS);
        let mut g = self.lock();
        let seq = g.next_seq;
        g.next_seq += 1;
        g.entries.push_back(LogEntry { seq, ts_ms: chrono::Utc::now().timestamp_millis(), level, target: scrub(target), message: entry_msg });
        while g.entries.len() > self.capacity {
            g.entries.pop_front();
            g.dropped += 1;
        }
    }

    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Lines evicted because the ring was full.
    pub fn dropped(&self) -> u64 {
        self.lock().dropped
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// True once [`log_layer`] was created in this process (the host installed capture).
    pub fn layer_attached(&self) -> bool {
        self.layer_attached.load(Ordering::Relaxed)
    }

    /// Entries as stored, newest last (tests, the Debug page).
    pub fn snapshot(&self) -> Vec<LogEntry> {
        self.lock().entries.iter().cloned().collect()
    }

    /// Counts per level over the retained lines.
    pub fn level_counts(&self) -> Value {
        let g = self.lock();
        let mut c = [0u64; 5];
        for e in &g.entries {
            if let Some(r) = level_rank(e.level) {
                c[r as usize] += 1;
            }
        }
        json!({ "trace": c[0], "debug": c[1], "info": c[2], "warn": c[3], "error": c[4] })
    }

    /// Read forward from `cursor` (the `seq` of the first line not yet delivered).
    /// Without a cursor, or with one this buffer never issued (another process run), the newest lines come back with `reset`.
    pub fn tail(&self, q: &TailQuery) -> TailResult {
        if !self.layer_attached() && !self.notice_added.swap(true, Ordering::Relaxed) {
            self.push("warn", "pm_ui_server::logcap", "Log capture is not installed in this process, so only a few Polymind messages are listed here. The app has to add pm_ui_server::log_layer() to its tracing subscriber at start.");
        }
        let limit = q.limit.clamp(1, 5_000);
        let max_bytes = if q.max_bytes == 0 { 1_000_000 } else { q.max_bytes.min(1_000_000) };
        let search = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
        let g = self.lock();
        let first_seq = g.entries.front().map(|e| e.seq).unwrap_or(g.next_seq);
        let size: u64 = g.entries.iter().map(|e| e.message.len() as u64 + e.target.len() as u64 + 40).sum();
        let (start, reset) = match q.cursor {
            Some(c) if c <= g.next_seq => (c, false),
            _ => (first_seq, true),
        };
        let mut truncated = false;
        let mut skipped = 0u64;
        if !reset && start < first_seq {
            truncated = true; // lines were evicted between two polls
            skipped = first_seq - start;
        }
        let matches = |e: &LogEntry| {
            q.min_level.is_none_or(|m| level_rank(e.level).unwrap_or(2) >= m)
                && search.as_ref().is_none_or(|s| e.message.to_lowercase().contains(s) || e.target.to_lowercase().contains(s))
        };
        let mut lines: Vec<String> = Vec::new();
        let mut bytes = 0usize;
        let mut next = start.max(first_seq);
        let from = next.saturating_sub(first_seq) as usize;
        if reset {
            // newest matching lines, counted from the newest one backwards, as many as fit in both limits
            for e in g.entries.iter().rev().filter(|e| matches(e)) {
                let line = e.to_line();
                if lines.len() >= limit || (bytes + line.len() > max_bytes && !lines.is_empty()) {
                    truncated = true;
                    break;
                }
                bytes += line.len();
                lines.push(line);
            }
            lines.reverse();
            next = g.next_seq;
        } else {
            for e in g.entries.iter().skip(from) {
                if lines.len() >= limit || (bytes >= max_bytes && !lines.is_empty()) {
                    break;
                }
                next = e.seq + 1;
                if matches(e) {
                    let line = e.to_line();
                    bytes += line.len();
                    lines.push(line);
                }
            }
            if lines.len() < limit && bytes < max_bytes {
                next = g.next_seq;
            }
        }
        TailResult { lines, cursor: next, size, truncated, reset, skipped }
    }
}

static BUFFER: OnceLock<Arc<LogBuffer>> = OnceLock::new();

/// The process-wide buffer the layer writes into.
pub fn log_buffer() -> Arc<LogBuffer> {
    BUFFER.get_or_init(|| Arc::new(LogBuffer::new(LOG_CAPACITY))).clone()
}

// ----------------------------------------------------------------------------- the tracing layer

/// Copies every tracing event into [`log_buffer`]. Add it to the subscriber with `.with(pm_ui_server::log_layer())`.
pub struct LogLayer {
    buffer: Arc<LogBuffer>,
}

pub fn log_layer() -> LogLayer {
    let buffer = log_buffer();
    buffer.layer_attached.store(true, Ordering::Relaxed);
    LogLayer { buffer }
}

struct MessageVisitor {
    message: String,
    fields: String,
}

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.fields, " {}={value:?}", field.name());
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            let _ = write!(self.fields, " {}={value}", field.name());
        }
    }
}

fn level_name(l: &Level) -> &'static str {
    match *l {
        Level::ERROR => "error",
        Level::WARN => "warn",
        Level::INFO => "info",
        Level::DEBUG => "debug",
        Level::TRACE => "trace",
    }
}

impl<S: Subscriber> Layer<S> for LogLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let mut v = MessageVisitor { message: String::new(), fields: String::new() };
        event.record(&mut v);
        let text = format!("{}{}", v.message, v.fields);
        self.buffer.push(level_name(meta.level()), meta.target(), &text);
    }
}

// ----------------------------------------------------------------------------- RPC errors (Debug page)

#[derive(Debug, Clone)]
pub struct RpcErrorRecord {
    pub ts_ms: i64,
    pub method: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct UnknownMethodRecord {
    pub method: String,
    pub count: u64,
    pub first_ms: i64,
    pub last_ms: i64,
}

#[derive(Default)]
struct RpcLog {
    errors: VecDeque<RpcErrorRecord>,
    unknown: HashMap<String, UnknownMethodRecord>,
    total_calls: u64,
    total_errors: u64,
}

fn rpc_logs() -> &'static Mutex<HashMap<String, RpcLog>> {
    static LOGS: OnceLock<Mutex<HashMap<String, RpcLog>>> = OnceLock::new();
    LOGS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with_rpc_log<R>(server: &str, f: impl FnOnce(&mut RpcLog) -> R) -> R {
    let mut g = rpc_logs().lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(server.to_string()).or_default())
}

/// Count one answered request (called by the connection loop for every request).
pub fn note_rpc_ok(server: &str) {
    with_rpc_log(server, |l| l.total_calls += 1);
}

/// Record a failed request. `server` is the `UiCtx::boot_id`. Messages are scrubbed and clipped.
pub fn note_rpc_error(server: &str, method: &str, code: &str, message: &str) {
    let now = chrono::Utc::now().timestamp_millis();
    with_rpc_log(server, |l| {
        l.total_calls += 1;
        l.total_errors += 1;
        if message.starts_with("unknown method") {
            // `unknown method: foo.bar` names the method that was missing (it may have been called through the call box)
            let missing = message.strip_prefix("unknown method:").map(str::trim).filter(|m| !m.is_empty()).unwrap_or(method);
            if l.unknown.len() < MAX_UNKNOWN_METHODS || l.unknown.contains_key(missing) {
                let r = l.unknown.entry(missing.to_string()).or_insert(UnknownMethodRecord { method: clip(missing, 120), count: 0, first_ms: now, last_ms: now });
                r.count += 1;
                r.last_ms = now;
            }
        }
        l.errors.push_back(RpcErrorRecord { ts_ms: now, method: clip(method, 120), code: clip(code, 60), message: clip(&scrub(message), 400) });
        while l.errors.len() > MAX_RPC_ERRORS {
            l.errors.pop_front();
        }
    });
}

/// `(recent errors newest first, unknown methods most recent first, total calls, total errors)`.
pub fn rpc_error_snapshot(server: &str) -> (Vec<RpcErrorRecord>, Vec<UnknownMethodRecord>, u64, u64) {
    with_rpc_log(server, |l| {
        let errors: Vec<RpcErrorRecord> = l.errors.iter().rev().cloned().collect();
        let mut unknown: Vec<UnknownMethodRecord> = l.unknown.values().cloned().collect();
        unknown.sort_by_key(|u| std::cmp::Reverse(u.last_ms));
        (errors, unknown, l.total_calls, l.total_errors)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_key_value_pairs() {
        assert_eq!(scrub("login with password=hunter2 for bob"), "login with password=[redacted] for bob");
        assert_eq!(scrub(r#"{"api_key":"abc123xyz","model":"m"}"#), r#"{"api_key":"[redacted]","model":"m"}"#);
        assert_eq!(scrub("GET /v1?token=abcdef&x=1"), "GET /v1?token=[redacted]&x=1");
        assert_eq!(scrub("x-api-key: k_live_12345"), "x-api-key: [redacted]");
        assert_eq!(scrub("OPENAI_API_KEY=sk-proj-aaaaaaaaaaaaaaaaaaaa"), "OPENAI_API_KEY=[redacted]");
        assert!(!scrub("client_secret = 'topsecret'").contains("topsecret"));
    }

    #[test]
    fn scrubs_authorization_and_bearer() {
        let s = scrub("request header Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig done");
        assert!(!s.contains("eyJ") && !s.contains("payload"), "{s}");
        let s = scrub("sent Bearer abcdef0123456789 to server");
        assert_eq!(s, "sent Bearer [redacted] to server");
        assert_eq!(scrub("Bearer authentication is on"), "Bearer authentication is on");
        let s = scrub("Authorization: Basic dXNlcjpwYXNzd29yZDEyMzQ=");
        assert!(!s.contains("dXNlcj"), "{s}");
        let s = scrub("headers: {\"Authorization\":\"Bearer abc.def.ghi\"}");
        assert!(!s.contains("abc.def"), "{s}");
    }

    #[test]
    fn scrubs_provider_key_shapes() {
        for key in [
            "sk-ant-api03-ABCDEFGHIJKLMNOP",
            "gsk_abcdefghijklmnopqrstuvwx",
            "nvapi-abcdefghijklmnop",
            "ghp_abcdefghijklmnopqrstuvwxyz0123",
            "github_pat_11ABCDEFG0abcdefghijkl",
            "AIzaSyA-abcdefghijklmnopqrstuvwxyz01234",
            "AKIAABCDEFGHIJKLMNOP",
            "hf_abcdefghijklmnopqrst",
            "xoxb-123456789-abcdefghij",
        ] {
            let s = scrub(&format!("provider answered with {key} and moved on"));
            assert!(!s.contains(key), "{key} survived: {s}");
            assert!(s.contains("[redacted]") && s.ends_with("and moved on"), "{s}");
        }
    }

    #[test]
    fn scrubs_jwt_and_random_runs_and_url_credentials() {
        let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        assert!(!scrub(&format!("jwt {jwt}")).contains("eyJ"));
        // the UI token (43 base64url characters)
        let t = "kQ3vB9xLm2Zp7RtYw1Hn5CdA8sEfGjUo4iXe6TqPb0M";
        assert!(!scrub(&format!("token is {t}.")).contains(t));
        assert!(!scrub(&format!("seen {t}")).contains(t));
        let s = scrub("fetching https://user:pa55w0rd@example.com/path?q=1");
        assert_eq!(s, "fetching https://[redacted]@example.com/path?q=1");
        assert_eq!(scrub("clone https://ghp_abcdefghijklmnopqrstuvwxyz0123@github.com/o/r.git"), "clone https://[redacted]@github.com/o/r.git");
    }

    #[test]
    fn keeps_ordinary_text_numbers_and_ids() {
        for plain in [
            "run 3f2b1c9e-1111-4222-8333-444455556666 finished in 120 ms",
            "max_tokens=4096 total_tokens: 1200",
            "the token budget was exceeded",
            "session 'main' opened from 127.0.0.1:19125",
            "listening on /Users/me/Library/Application Support/Polymind/polymind.db",
            "tokens used 1500, cached 0",
            "provider groq model llama-3.3-70b-versatile ok",
            "UI called unimplemented method sessions.foo",
        ] {
            assert_eq!(scrub(plain), plain, "changed: {plain}");
        }
    }

    #[test]
    fn scrub_handles_odd_input_without_panicking() {
        for s in ["", "=", "password", "password=", "password:\"", "Bearer ", "://@", "\u{1F600} token=\u{1F600}x", "api_key\\\":\\\"abc\\\"", "a".repeat(10_000).as_str()] {
            let _ = scrub(s);
        }
        assert!(!scrub(r#"{\"api_key\":\"abcdef12345\"}"#).contains("abcdef12345"));
    }

    #[test]
    fn buffer_is_bounded_and_scrubbed_before_storage() {
        let b = LogBuffer::new(3);
        b.layer_attached.store(true, Ordering::Relaxed);
        for i in 0..5 {
            b.push("info", "t", &format!("line {i} password=secret{i}"));
        }
        let snap = b.snapshot();
        assert_eq!(snap.len(), 3);
        assert_eq!(b.dropped(), 2);
        assert!(snap.iter().all(|e| !e.message.contains("secret")), "{snap:?}");
        assert_eq!(snap[0].seq, 2);
    }

    #[test]
    fn tail_follows_a_cursor_and_filters() {
        let b = LogBuffer::new(100);
        b.layer_attached.store(true, Ordering::Relaxed);
        b.push("info", "pm_a", "first hello");
        b.push("debug", "pm_b", "second quiet");
        b.push("warn", "pm_a", "third Careful");
        b.push("error", "pm_c", "fourth boom");
        let q = TailQuery { limit: 100, max_bytes: 100_000, ..Default::default() };
        let first = b.tail(&q);
        assert!(first.reset);
        assert_eq!(first.lines.len(), 4);
        assert_eq!(first.cursor, 4);
        // nothing new
        let again = b.tail(&TailQuery { cursor: Some(first.cursor), ..q.clone() });
        assert!(!again.reset && again.lines.is_empty() && again.cursor == 4);
        // new lines only
        b.push("info", "pm_a", "fifth");
        let more = b.tail(&TailQuery { cursor: Some(first.cursor), ..q.clone() });
        assert_eq!(more.lines.len(), 1);
        assert!(more.lines[0].contains("fifth"));
        assert_eq!(more.cursor, 5);
        // level + search
        let warn = b.tail(&TailQuery { min_level: level_rank("warn"), ..q.clone() });
        assert_eq!(warn.lines.len(), 2);
        let search = b.tail(&TailQuery { search: Some("CAREFUL".into()), ..q.clone() });
        assert_eq!(search.lines.len(), 1);
        let target = b.tail(&TailQuery { search: Some("pm_c".into()), ..q.clone() });
        assert_eq!(target.lines.len(), 1);
        // a cursor from another process run
        // the newest lines that fit in the byte limit, not what is left after an overflow
        let two = b.snapshot().iter().rev().take(2).map(|e| e.to_line()).collect::<Vec<_>>();
        let fit = b.tail(&TailQuery { max_bytes: two.iter().map(String::len).sum::<usize>() + 1, ..q.clone() });
        assert_eq!((fit.lines, fit.truncated), (vec![two[1].clone(), two[0].clone()], true));
        let foreign = b.tail(&TailQuery { cursor: Some(9_999), ..q.clone() });
        assert!(foreign.reset);
        // the page's JSON shape
        let v: Value = serde_json::from_str(&first.lines[0]).unwrap();
        assert_eq!((v["level"].as_str(), v["subsystem"].as_str(), v["message"].as_str()), (Some("info"), Some("pm_a"), Some("first hello")));
        assert!(v["time"].as_str().unwrap().ends_with('Z'));
    }

    #[test]
    fn tail_reports_evicted_lines_and_respects_limit() {
        let b = LogBuffer::new(4);
        b.layer_attached.store(true, Ordering::Relaxed);
        b.push("info", "t", "a");
        let c = b.tail(&TailQuery { limit: 10, max_bytes: 10_000, ..Default::default() }).cursor;
        for i in 0..10 {
            b.push("info", "t", &format!("n{i}"));
        }
        let r = b.tail(&TailQuery { cursor: Some(c), limit: 3, max_bytes: 10_000, ..Default::default() });
        assert!(r.truncated && r.skipped > 0, "{r:?}");
        assert_eq!(r.lines.len(), 3);
        let rest = b.tail(&TailQuery { cursor: Some(r.cursor), limit: 10, max_bytes: 10_000, ..Default::default() });
        assert_eq!(rest.lines.len(), 1);
        assert!(rest.lines[0].contains("n9"));
    }

    #[test]
    fn layer_captures_events_with_level_target_and_fields() {
        use tracing_subscriber::layer::SubscriberExt;
        let layer = log_layer();
        let buf = log_buffer();
        let sub = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(sub, || {
            tracing::warn!(target: "pm_test_target", key = "visible", "layer probe 7731 api_key=sk-test-abcdefghijklmnop");
        });
        let e = buf.snapshot().into_iter().rev().find(|e| e.message.contains("layer probe 7731")).expect("event captured");
        assert_eq!((e.level, e.target.as_str()), ("warn", "pm_test_target"));
        assert!(e.message.contains("key=visible"));
        assert!(!e.message.contains("sk-test"), "{}", e.message);
    }

    #[test]
    fn rpc_errors_are_recorded_per_server() {
        note_rpc_error("srv-a", "nope.method", "INVALID_REQUEST", "unknown method: nope.method");
        note_rpc_error("srv-a", "nope.method", "INVALID_REQUEST", "unknown method: nope.method");
        note_rpc_error("srv-a", "config.set", "INVALID_REQUEST", "bad value for api_key=abcdefgh1234");
        note_rpc_ok("srv-a");
        let (errors, unknown, calls, failed) = rpc_error_snapshot("srv-a");
        assert_eq!((calls, failed), (4, 3));
        assert_eq!(errors[0].method, "config.set");
        assert!(!errors[0].message.contains("abcdefgh1234"));
        assert_eq!((unknown.len(), unknown[0].count), (1, 2));
        assert!(rpc_error_snapshot("srv-b").0.is_empty());
    }
}
