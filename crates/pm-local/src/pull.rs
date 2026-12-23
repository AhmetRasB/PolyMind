//! Model downloads with progress: Ollama (`/api/pull` NDJSON stream) and LM Studio (`lms get`, text progress).

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;

use futures::StreamExt;
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::proc::command;
use crate::LocalError;

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct PullProgress {
    /// manifest | download | verify | finalize | done | info
    pub phase: String,
    /// Raw status text from the runtime.
    pub message: String,
    /// 0-100 across all layers; `None` while unknown.
    pub percent: Option<f64>,
    pub completed: u64,
    pub total: u64,
    pub speed_bps: Option<u64>,
    pub eta_secs: Option<u64>,
}

/// Aggregates Ollama `/api/pull` lines (one per layer digest) into overall progress.
#[derive(Default)]
pub struct OllamaPullTracker {
    layers: HashMap<String, (u64, u64)>,
    best_percent: f64,
    window: Option<(u64, u64)>, // (ms, completed)
    speed: Option<f64>,
}

impl OllamaPullTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one NDJSON object. `Err(text)` for an `{"error": ...}` line. `now_ms`: monotonic clock.
    pub fn feed(&mut self, v: &Value, now_ms: u64) -> Result<Option<PullProgress>, String> {
        if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
            return Err(e.to_string());
        }
        let Some(status) = v.get("status").and_then(|s| s.as_str()) else { return Ok(None) };
        let digest = v.get("digest").and_then(|d| d.as_str());
        let total = v.get("total").and_then(|t| t.as_u64());
        let done = v.get("completed").and_then(|t| t.as_u64()).unwrap_or(0);
        if let (Some(d), Some(t)) = (digest, total) {
            self.layers.insert(d.to_string(), (t, done.min(t)));
        }
        let sum_total: u64 = self.layers.values().map(|l| l.0).sum();
        let sum_done: u64 = self.layers.values().map(|l| l.1).sum();
        let lower = status.to_ascii_lowercase();
        let (phase, percent) = if lower == "success" {
            ("done", Some(100.0))
        } else if lower.contains("manifest") && lower.starts_with("pulling") {
            ("manifest", None)
        } else if lower.starts_with("verifying") {
            ("verify", Some(self.pct(sum_done, sum_total)))
        } else if lower.starts_with("writing manifest") || lower.starts_with("removing") {
            ("finalize", Some(self.pct(sum_done, sum_total).max(99.0)))
        } else if sum_total > 0 {
            ("download", Some(self.pct(sum_done, sum_total)))
        } else {
            ("info", None)
        };
        if let Some(p) = percent {
            self.best_percent = self.best_percent.max(p);
        }
        // speed: exponential average over >= 400 ms windows
        if phase == "download" {
            match self.window {
                None => self.window = Some((now_ms, sum_done)),
                Some((t0, c0)) if now_ms >= t0 + 400 && sum_done >= c0 => {
                    let inst = (sum_done - c0) as f64 * 1000.0 / (now_ms - t0) as f64;
                    self.speed = Some(match self.speed {
                        Some(s) => s * 0.7 + inst * 0.3,
                        None => inst,
                    });
                    self.window = Some((now_ms, sum_done));
                }
                // A layer restarted (Ollama retries a part): start a new window instead of freezing the speed.
                Some((_, c0)) if sum_done < c0 => self.window = Some((now_ms, sum_done)),
                _ => {}
            }
        }
        let speed = self.speed.filter(|s| *s > 0.0);
        let eta = match (speed, phase) {
            (Some(s), "download") if sum_total > sum_done => Some(((sum_total - sum_done) as f64 / s) as u64),
            _ => None,
        };
        Ok(Some(PullProgress {
            phase: phase.into(),
            message: status.to_string(),
            percent: percent.map(|_| self.best_percent),
            completed: sum_done,
            total: sum_total,
            speed_bps: speed.map(|s| s as u64),
            eta_secs: eta,
        }))
    }

    fn pct(&self, done: u64, total: u64) -> f64 {
        if total == 0 {
            0.0
        } else {
            ((done as f64 / total as f64) * 1000.0).round() / 10.0
        }
    }
}

/// Model names are passed to the runtime as data (JSON body / one argv entry); still keep them boring. The runtime
/// stores a model under its name, so no part of it may be `.` or `..`.
pub fn valid_model_name(m: &str) -> bool {
    !m.split(['/', ':']).any(|part| part == "." || part == "..") && !m.is_empty() && m.len() <= 200 && !m.starts_with('-') && m.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '@' | '+'))
}

fn feed_ndjson_line(tracker: &mut OllamaPullTracker, line: &[u8], now_ms: u64, saw_success: &mut bool, on: &mut impl FnMut(PullProgress)) -> Result<(), LocalError> {
    let Ok(v) = serde_json::from_slice::<Value>(line) else { return Ok(()) };
    match tracker.feed(&v, now_ms) {
        Err(e) => Err(LocalError::Failed(e)),
        Ok(Some(p)) => {
            *saw_success |= p.phase == "done";
            on(p);
            Ok(())
        }
        Ok(None) => Ok(()),
    }
}

/// Longest NDJSON line accepted from `/api/pull` (real lines are a few hundred bytes).
const MAX_NDJSON_LINE: usize = 1 << 20;

/// Pull from Ollama; `on` receives progress updates.
pub async fn ollama_pull(base: &str, model: &str, cancel: CancellationToken, mut on: impl FnMut(PullProgress) + Send) -> Result<(), LocalError> {
    if !valid_model_name(model) {
        return Err(LocalError::Invalid(format!("invalid model name: {model}")));
    }
    let root = crate::runtime::ollama_root(base);
    let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).no_proxy().user_agent(concat!("polymind/", env!("CARGO_PKG_VERSION"))).build().map_err(|e| LocalError::Failed(e.to_string()))?;
    let req = client.post(format!("{root}/api/pull")).json(&json!({ "model": model, "stream": true })).send();
    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(LocalError::Cancelled),
        r = req => r.map_err(|e| LocalError::Failed(format!("cannot reach Ollama at {root}: {}", e.without_url())))?,
    };
    if !resp.status().is_success() {
        let st = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<Value>(&body).ok().and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from)).unwrap_or(body);
        return Err(LocalError::Failed(format!("Ollama answered {st}: {}", msg.trim())));
    }
    let started = std::time::Instant::now();
    let mut tracker = OllamaPullTracker::new();
    let mut body = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    let mut saw_success = false;
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => return Err(LocalError::Cancelled),
            r = tokio::time::timeout(Duration::from_secs(300), body.next()) => r,
        };
        let chunk = match next {
            Err(_) => return Err(LocalError::Failed("download stalled (no data for 300 s)".into())),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(LocalError::Failed(e.without_url().to_string())),
            Ok(Some(Ok(c))) => c,
        };
        buf.extend_from_slice(&chunk);
        if buf.len() > MAX_NDJSON_LINE && !buf.contains(&b'\n') {
            return Err(LocalError::Failed("Ollama sent an unreadable answer (a progress line over 1 MB)".into()));
        }
        while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            feed_ndjson_line(&mut tracker, &line, started.elapsed().as_millis() as u64, &mut saw_success, &mut on)?;
        }
    }
    // The last object may arrive without a trailing newline.
    if !buf.is_empty() {
        feed_ndjson_line(&mut tracker, &buf, started.elapsed().as_millis() as u64, &mut saw_success, &mut on)?;
    }
    if saw_success {
        Ok(())
    } else {
        Err(LocalError::Failed("the download ended before Ollama reported success".into()))
    }
}

// ------------------------------------------------------------------ LM Studio / child processes

fn ansi_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").expect("regex"))
}

pub fn strip_ansi(s: &str) -> String {
    ansi_re().replace_all(s, "").into_owned()
}

fn size_to_bytes(n: f64, unit: &str) -> u64 {
    let u = unit.to_ascii_lowercase();
    let m: f64 = match u.as_str() {
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        "kib" => 1024.0,
        "mib" => 1024.0 * 1024.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        "tib" => 1024.0_f64.powi(4),
        _ => 1.0,
    };
    (n * m) as u64
}

/// Parse a progress line from `lms get`: `45.12% | 1.25 GB / 2.50 GB | 35.2 MB/s | ETA 00:35` (tolerant of the exact layout).
pub fn parse_lms_progress(line: &str) -> Option<PullProgress> {
    static PCT: OnceLock<Regex> = OnceLock::new();
    static PAIR: OnceLock<Regex> = OnceLock::new();
    static SPEED: OnceLock<Regex> = OnceLock::new();
    static ETA: OnceLock<Regex> = OnceLock::new();
    let pct = PCT.get_or_init(|| Regex::new(r"(\d{1,3}(?:\.\d+)?)\s*%").expect("regex"));
    let pair = PAIR.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?)\s*(kb|mb|gb|tb|kib|mib|gib|tib)\s*/\s*(\d+(?:\.\d+)?)\s*(kb|mb|gb|tb|kib|mib|gib|tib)").expect("regex"));
    let speed = SPEED.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?)\s*(kb|mb|gb|kib|mib|gib)/s").expect("regex"));
    let eta = ETA.get_or_init(|| Regex::new(r"(?i)eta\s*:?\s*(?:(\d+):)?(\d{1,2}):(\d{2})").expect("regex"));
    let clean = strip_ansi(line);
    let p: f64 = pct.captures(&clean)?.get(1)?.as_str().parse().ok()?;
    if !(0.0..=100.0).contains(&p) {
        return None;
    }
    let (completed, total) = pair
        .captures(&clean)
        .map(|c| (size_to_bytes(c[1].parse().unwrap_or(0.0), &c[2]), size_to_bytes(c[3].parse().unwrap_or(0.0), &c[4])))
        .unwrap_or((0, 0));
    let speed_bps = speed.captures(&clean).map(|c| size_to_bytes(c[1].parse().unwrap_or(0.0), &c[2]));
    let eta_secs = eta.captures(&clean).map(|c| {
        let h: u64 = c.get(1).and_then(|x| x.as_str().parse().ok()).unwrap_or(0);
        let m: u64 = c[2].parse().unwrap_or(0);
        let s: u64 = c[3].parse().unwrap_or(0);
        h * 3600 + m * 60 + s
    });
    Some(PullProgress { phase: if p >= 100.0 { "finalize".into() } else { "download".into() }, message: clean.trim().to_string(), percent: Some(p), completed, total, speed_bps, eta_secs })
}

/// Splits raw process output into lines on `\n` and `\r` (progress bars redraw with `\r`).
/// Works on bytes so a multi-byte UTF-8 character (progress bar blocks) split across two reads stays intact.
#[derive(Default)]
pub struct SegmentSplitter {
    buf: Vec<u8>,
}

impl SegmentSplitter {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|b| *b == b'\n' || *b == b'\r') {
            let seg: Vec<u8> = self.buf.drain(..=pos).collect();
            let seg = strip_ansi(String::from_utf8_lossy(&seg).trim_end_matches(['\n', '\r']));
            if !seg.trim().is_empty() {
                out.push(seg);
            }
        }
        out
    }
    pub fn finish(&mut self) -> Option<String> {
        let s = strip_ansi(String::from_utf8_lossy(&self.buf).trim());
        self.buf.clear();
        (!s.is_empty()).then_some(s)
    }
}

/// Run a program, streaming its combined output as lines to `on_line`. Killed (with the processes it started) on cancel.
/// Returns the exit code once the program ended; a background process that inherited the pipes cannot hold it up
/// for longer than [`crate::proc::PIPE_GRACE`].
pub async fn run_streaming(program: &str, args: &[String], cancel: &CancellationToken, mut on_line: impl FnMut(String) + Send) -> Result<i32, LocalError> {
    let mut c = command(program);
    c.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| LocalError::Failed(format!("cannot start {program}: {e}")))?;
    // (stream index, bytes): stdout and stderr get their own splitter so a partial line of one is never glued to the other.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(usize, Vec<u8>)>();
    let streams = [child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>)];
    let mut readers = Vec::new();
    for (idx, stream) in streams.into_iter().enumerate() {
        let Some(stream) = stream else { continue };
        let tx = tx.clone();
        readers.push(tokio::spawn(async move {
            let mut s = stream;
            let mut b = vec![0u8; 4096];
            while let Ok(n) = s.read(&mut b).await {
                if n == 0 || tx.send((idx, b[..n].to_vec())).is_err() {
                    break;
                }
            }
        }));
    }
    drop(tx);
    let mut split = [SegmentSplitter::default(), SegmentSplitter::default()];
    let mut status: Option<std::process::ExitStatus> = None;
    let mut grace_until = tokio::time::Instant::now();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                crate::proc::kill_tree(&mut child).await;
                readers.iter().for_each(|r| r.abort());
                return Err(LocalError::Cancelled);
            }
            chunk = rx.recv() => match chunk {
                Some((idx, c)) => for l in split[idx].push(&c) { on_line(l) },
                None => break,
            },
            st = child.wait(), if status.is_none() => {
                status = Some(st.map_err(|e| LocalError::Failed(e.to_string()))?);
                grace_until = tokio::time::Instant::now() + crate::proc::PIPE_GRACE;
            }
            _ = tokio::time::sleep_until(grace_until), if status.is_some() => break,
        }
    }
    readers.iter().for_each(|r| r.abort());
    for s in split.iter_mut() {
        if let Some(l) = s.finish() {
            on_line(l);
        }
    }
    let st = match status {
        Some(st) => st,
        None => tokio::select! {
            _ = cancel.cancelled() => { crate::proc::kill_tree(&mut child).await; return Err(LocalError::Cancelled) }
            s = child.wait() => s.map_err(|e| LocalError::Failed(e.to_string()))?,
        },
    };
    Ok(st.code().unwrap_or(-1))
}

/// `lms get <model> -y`, parsing progress. `lms_path`: the CLI binary.
pub async fn lms_get(lms_path: &str, model: &str, cancel: CancellationToken, mut on: impl FnMut(PullProgress) + Send) -> Result<(), LocalError> {
    if !valid_model_name(model) {
        return Err(LocalError::Invalid(format!("invalid model name: {model}")));
    }
    let args = vec!["get".to_string(), model.to_string(), "-y".to_string()];
    let mut last_err = String::new();
    let code = run_streaming(lms_path, &args, &cancel, |line| {
        if let Some(p) = parse_lms_progress(&line) {
            on(p);
        } else {
            let l = line.to_ascii_lowercase();
            if l.contains("error") || l.contains("not found") || l.contains("failed") {
                last_err = line.clone();
            }
            on(PullProgress { phase: "info".into(), message: line, ..Default::default() });
        }
    })
    .await?;
    if code == 0 {
        on(PullProgress { phase: "done".into(), message: "success".into(), percent: Some(100.0), ..Default::default() });
        Ok(())
    } else {
        Err(LocalError::Failed(if last_err.is_empty() { format!("lms get exited with code {code}") } else { format!("lms get failed: {last_err}") }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(t: &mut OllamaPullTracker, v: Value, ms: u64) -> PullProgress {
        t.feed(&v, ms).unwrap().unwrap()
    }

    #[test]
    fn ollama_stream_progress() {
        let mut t = OllamaPullTracker::new();
        let p = feed(&mut t, json!({"status":"pulling manifest"}), 0);
        assert_eq!((p.phase.as_str(), p.percent), ("manifest", None));
        let p = feed(&mut t, json!({"status":"pulling aaa","digest":"sha256:aaa","total":1000,"completed":100}), 100);
        assert_eq!(p.phase, "download");
        assert_eq!(p.percent, Some(10.0));
        let p = feed(&mut t, json!({"status":"pulling aaa","digest":"sha256:aaa","total":1000,"completed":600}), 1100);
        assert_eq!(p.percent, Some(60.0));
        assert_eq!(p.speed_bps, Some(500));
        assert_eq!(p.eta_secs, Some(0)); // 400 B left at 500 B/s
        // a second, small layer appears: percent never goes backwards
        let p = feed(&mut t, json!({"status":"pulling bbb","digest":"sha256:bbb","total":1000,"completed":0}), 1200);
        assert_eq!(p.total, 2000);
        assert_eq!(p.percent, Some(60.0));
        feed(&mut t, json!({"status":"pulling aaa","digest":"sha256:aaa","total":1000,"completed":1000}), 1300);
        let p = feed(&mut t, json!({"status":"verifying sha256 digest"}), 1400);
        assert_eq!(p.phase, "verify");
        let p = feed(&mut t, json!({"status":"writing manifest"}), 1500);
        assert_eq!(p.phase, "finalize");
        let p = feed(&mut t, json!({"status":"success"}), 1600);
        assert_eq!((p.phase.as_str(), p.percent), ("done", Some(100.0)));
    }

    #[test]
    fn ollama_error_line() {
        let mut t = OllamaPullTracker::new();
        let e = t.feed(&json!({"error":"pull model manifest: file does not exist"}), 0).unwrap_err();
        assert!(e.contains("does not exist"));
        assert!(t.feed(&json!({"foo":1}), 0).unwrap().is_none());
    }

    #[test]
    fn lms_progress_lines() {
        let p = parse_lms_progress("\x1b[32m ████████░░░░ \x1b[0m 45.12% | 1.25 GB / 2.50 GB | 35.2 MB/s | ETA 00:35").unwrap();
        assert_eq!(p.percent, Some(45.12));
        assert_eq!(p.completed, 1_250_000_000);
        assert_eq!(p.total, 2_500_000_000);
        assert_eq!(p.speed_bps, Some(35_200_000));
        assert_eq!(p.eta_secs, Some(35));
        assert_eq!(p.phase, "download");
        assert_eq!(parse_lms_progress("Downloading 100% done").unwrap().phase, "finalize");
        assert!(parse_lms_progress("Searching for models with the term qwen").is_none());
        assert!(parse_lms_progress("150% nonsense").is_none());
    }

    #[test]
    fn splitter_handles_carriage_returns() {
        let mut s = SegmentSplitter::default();
        let mut v = s.push(b"10%\r20%\r3");
        v.extend(s.push(b"0%\nlast"));
        assert_eq!(v, vec!["10%", "20%", "30%"]);
        assert_eq!(s.finish().as_deref(), Some("last"));
    }

    #[test]
    fn splitter_keeps_utf8_split_across_reads() {
        let mut s = SegmentSplitter::default();
        let bytes = "██ 50%\n".as_bytes();
        // cut inside the first 3-byte block character
        let mut v = s.push(&bytes[..1]);
        v.extend(s.push(&bytes[1..]));
        assert_eq!(v, vec!["██ 50%"]);
    }

    #[test]
    fn speed_recovers_after_layer_restart() {
        let mut t = OllamaPullTracker::new();
        feed(&mut t, json!({"status":"pulling aaa","digest":"sha256:aaa","total":1000,"completed":500}), 0);
        // the layer restarts from 0: the window must reset, not freeze
        feed(&mut t, json!({"status":"pulling aaa","digest":"sha256:aaa","total":1000,"completed":0}), 100);
        let p = feed(&mut t, json!({"status":"pulling aaa","digest":"sha256:aaa","total":1000,"completed":400}), 1100);
        assert_eq!(p.speed_bps, Some(400));
    }

    #[test]
    fn ndjson_line_without_newline_counts() {
        let mut t = OllamaPullTracker::new();
        let mut ok = false;
        let mut seen = vec![];
        feed_ndjson_line(&mut t, br#"{"status":"success"}"#, 0, &mut ok, &mut |p| seen.push(p)).unwrap();
        assert!(ok);
        assert_eq!(seen.len(), 1);
        feed_ndjson_line(&mut t, b"garbage", 0, &mut ok, &mut |_| {}).unwrap();
        assert!(feed_ndjson_line(&mut t, br#"{"error":"boom"}"#, 0, &mut ok, &mut |_| {}).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streaming_keeps_stdout_and_stderr_lines_apart() {
        let args = vec!["-c".to_string(), "printf 'out-a'; printf 'err-line\\n' 1>&2; sleep 0.1; printf 'out-b\\n'; exit 3".to_string()];
        let mut lines = vec![];
        let code = run_streaming("sh", &args, &CancellationToken::new(), |l| lines.push(l)).await.unwrap();
        assert_eq!(code, 3);
        lines.sort();
        assert_eq!(lines, vec!["err-line", "out-aout-b"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streaming_ends_when_the_program_ends() {
        // a background process inherits stdout and keeps it open: the exit code must still come back promptly
        let args = vec!["-c".to_string(), "echo done; sleep 6 & exit 0".to_string()];
        let t = std::time::Instant::now();
        let mut lines = vec![];
        let code = run_streaming("sh", &args, &CancellationToken::new(), |l| lines.push(l)).await.unwrap();
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert_eq!((code, lines), (0, vec!["done".to_string()]));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_stops_the_whole_process_group() {
        let args = vec!["-c".to_string(), "sleep 30 & echo $!; wait".to_string()];
        let cancel = CancellationToken::new();
        let pid = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let (c2, p2) = (cancel.clone(), pid.clone());
        let res = run_streaming("sh", &args, &cancel, move |l| {
            *p2.lock().unwrap() = l;
            c2.cancel();
        })
        .await;
        assert_eq!(res, Err(LocalError::Cancelled));
        let pid = pid.lock().unwrap().clone();
        assert!(pid.parse::<u32>().is_ok(), "{pid}");
        let mut alive = true;
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            alive = std::process::Command::new("kill").args(["-0", &pid]).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
            if !alive {
                break;
            }
        }
        assert!(!alive, "the grandchild {pid} survived the cancel");
    }

    #[test]
    fn lms_get_error_lines_keep_a_known_prefix() {
        let e = LocalError::Failed(format!("lms get failed: {}", "Error: model not found"));
        assert_eq!(e.code(), Some("lms_get_failed"));
    }

    #[test]
    fn model_names() {
        assert!(valid_model_name("qwen3.5:9b"));
        assert!(valid_model_name("hf.co/unsloth/gemma-GGUF:Q4_K_M"));
        assert!(!valid_model_name("-y"));
        assert!(!valid_model_name("a b"));
        assert!(!valid_model_name("a;rm -rf /"));
        assert!(!valid_model_name(""));
    }
}
