//! Live recording of online meetings: microphone ("You") and the audio of the meeting app or browser tab ("Others")
//! are captured locally by `pm-audio-capture`, cut into speech chunks, transcribed by the user's own models while the
//! call is running, and appended to the meeting's transcript. Everything stays on this computer except the audio
//! chunks sent to a cloud transcription model the user chose (the local whisper server is tried first).
//!
//! RPC: `polymind.meetings.record.*` (devices, permission, requestPermission, consent, settings, setSettings, start,
//! stop, pause, resume, status, detect, dismissDetected, simulateDetected [demo only]). Pushes
//! `polymind.meetings.event` frames: `{kind: "segment" | "state" | "detected" | "warning", meetingId?, ...}`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use pm_audio_capture::{BackendMode, CaptureOptions, CaptureSession, Chunker, Source, SourceProblem, SpeechChunk, StartError, StopSummary};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

use super::detect::{self, Detected};
use super::stt::{self, Engine};
use super::*;

pub(super) const EVENT: &str = "polymind.meetings.event";
const KV_CONSENT: &str = "meetings/record-consent";
const KV_SETTINGS: &str = "meetings/record-settings";
const SNOOZE_MS: i64 = 30 * 60 * 1000;


// ------------------------------------------------------------------ settings and consent

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RecSettings {
    pub detect_processes: bool,
    pub detect_browsers: bool,
    pub auto_summarize: bool,
    /// Transcription model for the live transcript (`provider/model`); empty = automatic (local first, then free).
    pub stt_model: String,
    /// A better model to run over the whole recording once after it ends; empty = keep the live transcript.
    pub final_model: String,
    /// Spoken language code ("tr", "en"); empty = detect.
    pub language: String,
    pub mic_device: String,
    pub sources: Vec<String>,
}

impl Default for RecSettings {
    fn default() -> Self {
        Self { detect_processes: true, detect_browsers: false, auto_summarize: true, stt_model: String::new(), final_model: String::new(), language: String::new(), mic_device: String::new(), sources: vec!["mic".into(), "system".into()] }
    }
}

async fn load_settings(ctx: &UiCtx) -> RecSettings {
    match ctx.deps.store.kv_get(KV_SETTINGS).await {
        Ok(Some(v)) => serde_json::from_value(v).unwrap_or_default(),
        _ => RecSettings::default(),
    }
}

async fn consent_at(ctx: &UiCtx) -> Option<i64> {
    ctx.deps.store.kv_get(KV_CONSENT).await.ok().flatten().and_then(|v| v.get("confirmedAt").and_then(Value::as_i64))
}

// ------------------------------------------------------------------ state

#[derive(Default)]
struct Counters {
    pending: AtomicUsize,
    segments: AtomicUsize,
    failed: AtomicUsize,
    last_error: Mutex<Option<String>>,
    model: Mutex<Option<String>>,
}

struct Active {
    meeting_id: String,
    title: String,
    started_at: i64,
    sources: Vec<Source>,
    session: Option<CaptureSession>,
    /// "recording" | "paused" | "finalizing"
    state: &'static str,
    stage: String,
    counters: Arc<Counters>,
    problems: Vec<SourceProblem>,
    engine: Arc<Engine>,
    tasks: Vec<JoinHandle<()>>,
    dir: PathBuf,
    offset_ms: u64,
    final_model: Option<String>,
    language: Option<String>,
    summary_language: String,
    auto_summarize: bool,
    final_elapsed_ms: u64,
}

pub(super) struct Recorder {
    active: Mutex<Option<Active>>,
    /// Serialises writes of the meeting record while segments arrive from two workers (also taken by the meeting
    /// edits and summaries in the parent module, so their saves never drop a segment).
    pub(super) write: tokio::sync::Mutex<()>,
    detected: Mutex<Vec<Detected>>,
    snoozed: Mutex<HashMap<String, i64>>,
    detector: AtomicBool,
    /// Set while `start` is opening the capture, so a double click cannot open two sessions.
    starting: AtomicBool,
    browser_note: Mutex<Option<String>>,
    warned: Mutex<HashSet<String>>,
    /// The summary being written per meeting id, to cancel it (S2-112).
    summaries: Mutex<HashMap<String, CancellationToken>>,
    /// Meetings whose transcription of a file is being started right now, to cancel it before it has a job.
    transcribing: Mutex<HashMap<String, CancellationToken>>,
    /// Held while the recording settings are read, changed and saved.
    settings: tokio::sync::Mutex<()>,
}

/// The right to start a transcription of one meeting. Dropping it lets the next one start.
pub(super) struct TranscriptionClaim {
    rec: Arc<Recorder>,
    id: String,
    pub(super) stop: CancellationToken,
}

impl Drop for TranscriptionClaim {
    fn drop(&mut self) {
        lock(&self.rec.transcribing).remove(&self.id);
    }
}

/// A running summary: its cancel token. Dropping it frees the meeting for the next summary.
pub(super) struct RunningSummary {
    rec: Arc<Recorder>,
    id: String,
    pub(super) stop: CancellationToken,
}

impl Drop for RunningSummary {
    fn drop(&mut self) {
        lock(&self.rec.summaries).remove(&self.id);
    }
}

impl Recorder {
    /// Claim the start of a transcription of meeting `id`; `None` when another call is starting one.
    pub(super) fn claim_transcription(self: &Arc<Self>, id: &str) -> Option<TranscriptionClaim> {
        let mut g = lock(&self.transcribing);
        if g.contains_key(id) {
            return None;
        }
        let stop = CancellationToken::new();
        g.insert(id.to_string(), stop.clone());
        Some(TranscriptionClaim { rec: self.clone(), id: id.to_string(), stop })
    }

    /// Cancel the transcription of `id` that is being started; false when none is.
    pub(super) fn cancel_transcription_start(&self, id: &str) -> bool {
        lock(&self.transcribing).get(id).map(CancellationToken::cancel).is_some()
    }

    /// Start a summary of meeting `id`; `None` when one is already running.
    pub(super) fn start_summary(self: &Arc<Self>, id: &str) -> Option<RunningSummary> {
        let mut g = lock(&self.summaries);
        if g.contains_key(id) {
            return None;
        }
        let stop = CancellationToken::new();
        g.insert(id.to_string(), stop.clone());
        Some(RunningSummary { rec: self.clone(), id: id.to_string(), stop })
    }

    /// The meetings a summary is being written for.
    pub(super) fn running_summaries(&self) -> HashSet<String> {
        lock(&self.summaries).keys().cloned().collect()
    }

    /// Cancel the running summary of `id`; false when none runs.
    pub(super) fn cancel_summary(&self, id: &str) -> bool {
        match lock(&self.summaries).get(id) {
            Some(t) => {
                t.cancel();
                true
            }
            None => false,
        }
    }
}

static REG: OnceLock<Mutex<HashMap<String, Arc<Recorder>>>> = OnceLock::new();

pub(super) fn recorder(ctx: &UiCtx) -> Arc<Recorder> {
    let reg = REG.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = reg.lock().unwrap_or_else(|e| e.into_inner());
    g.entry(ctx.boot_id.clone())
        .or_insert_with(|| {
            Arc::new(Recorder {
                active: Mutex::new(None),
                write: tokio::sync::Mutex::new(()),
                detected: Mutex::new(vec![]),
                snoozed: Mutex::new(HashMap::new()),
                detector: AtomicBool::new(false),
                starting: AtomicBool::new(false),
                browser_note: Mutex::new(None),
                warned: Mutex::new(HashSet::new()),
                summaries: Mutex::new(HashMap::new()),
                transcribing: Mutex::new(HashMap::new()),
                settings: tokio::sync::Mutex::new(()),
            })
        })
        .clone()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The meeting was renamed: the recording banner shows the new title from the next status read on.
pub(super) fn retitle(ctx: &UiCtx, meeting_id: &str, title: &str) {
    let changed = match lock(&recorder(ctx).active).as_mut() {
        Some(a) if a.meeting_id == meeting_id && a.title != title => {
            a.title = title.to_string();
            true
        }
        _ => false,
    };
    if changed {
        emit(ctx, json!({ "kind": "title", "meetingId": meeting_id, "title": title, "ts": now() }));
    }
}

/// True while a recording of this meeting is running (or being finished) in this process.
pub(super) fn is_active(ctx: &UiCtx, meeting_id: &str) -> bool {
    lock(&recorder(ctx).active).as_ref().map(|a| a.meeting_id == meeting_id).unwrap_or(false)
}

/// Every window gets the failure texts of the payload in its own language.
fn emit(ctx: &UiCtx, payload: Value) {
    let f = crate::hub::OutFrame::new(EVENT, payload);
    ctx.emit(crate::translate::in_both(f, false, |v| texts_tr(v, &["message", "detail", "error"])));
}

fn state_event(ctx: &UiCtx, meeting_id: &str, state: &str, extra: Value) {
    let mut v = json!({ "kind": "state", "state": state, "meetingId": meeting_id, "ts": now() });
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, x) in e {
            o.insert(k.clone(), x.clone());
        }
    }
    emit(ctx, v);
}

fn problems_json(p: &[SourceProblem]) -> Value {
    serde_json::to_value(p).unwrap_or(Value::Null)
}

fn parse_sources(v: Option<&Value>, fallback: &[String]) -> Result<Vec<Source>, RpcError> {
    let raw: Vec<String> = match v {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        None | Some(Value::Null) => fallback.to_vec(),
        // Never guessed: "mic" sent as plain text must not record the other side too.
        Some(_) => return Err(RpcError::invalid("the audio sources must be a list (mic, system)").with_detail_code("UNKNOWN_SOURCE")),
    };
    let mut out: Vec<Source> = vec![];
    for s in raw {
        let src = Source::parse(&s).ok_or_else(|| RpcError::invalid(format!("unknown audio source '{s}' (use mic or system)")).with_detail_code("UNKNOWN_SOURCE"))?;
        if !out.contains(&src) {
            out.push(src);
        }
    }
    if out.is_empty() {
        return Err(RpcError::invalid("choose at least one audio source (microphone or meeting app audio)").with_detail_code("NO_SOURCE"));
    }
    Ok(out)
}

fn lang_of(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty() && t != "auto").then(|| t.to_string())
}

// ------------------------------------------------------------------ meeting writes

async fn append_segment(ctx: &UiCtx, rec: &Recorder, meeting_id: &str, seg: Segment, pending: usize) {
    let _w = rec.write.lock().await;
    let Ok(mut m) = load(ctx, meeting_id).await else { return };
    let at = seg.start_ms.unwrap_or(0);
    let idx = m.segments.iter().rposition(|s| s.start_ms.unwrap_or(0) <= at).map(|i| i + 1).unwrap_or(0);
    m.segments.insert(idx, seg);
    for (i, s) in m.segments.iter_mut().enumerate() {
        s.seq = i as u32;
    }
    m.updated_at = now();
    m.transcript_updated_at = Some(m.updated_at);
    let seg = Segment { src: None, ..m.segments[idx].clone() };
    if save(ctx, &m).await.is_ok() {
        emit(ctx, json!({ "kind": "segment", "meetingId": meeting_id, "index": idx, "segment": seg, "segmentCount": m.segments.len(), "pending": pending, "ts": now() }));
    }
}

// ------------------------------------------------------------------ workers

#[allow(clippy::too_many_arguments)] // one transcription worker per source; all inputs are owned by the task
async fn worker(ctx: Arc<UiCtx>, rec: Arc<Recorder>, engine: Arc<Engine>, meeting_id: String, src: String, offset_ms: u64, mut rx: UnboundedReceiver<SpeechChunk>, counters: Arc<Counters>, tmp: PathBuf) {
    let mut tail = String::new();
    while let Some(chunk) = rx.recv().await {
        let res = engine.transcribe(&chunk, &tmp).await;
        match res {
            Ok(h) => {
                *lock(&counters.model) = Some(h.model.clone());
                let mut text = h.text.trim().to_string();
                let mut start = chunk.start_ms;
                if chunk.overlap_ms > 0 && !tail.is_empty() {
                    let (t, dropped) = stt::merge_overlap(&tail, &text);
                    if dropped > 0 {
                        start += chunk.overlap_ms as u64;
                    }
                    text = t;
                }
                if !text.is_empty() && !stt::is_hallucination(&text) {
                    tail = stt::tail_words(&format!("{tail} {text}"), 24);
                    counters.segments.fetch_add(1, Ordering::Relaxed);
                    let seg = Segment { seq: 0, start_ms: Some(offset_ms + start), speaker: Some(chunk.source.label().to_string()), text, src: Some(src.clone()) };
                    append_segment(&ctx, &rec, &meeting_id, seg, counters.pending.load(Ordering::Relaxed).saturating_sub(1)).await;
                }
            }
            Err(e) => {
                counters.failed.fetch_add(1, Ordering::Relaxed);
                *lock(&counters.last_error) = Some(e.clone());
                let first = lock(&rec.warned).insert(e.chars().take(80).collect());
                if first {
                    emit(&ctx, json!({ "kind": "warning", "code": "CHUNK_FAILED", "meetingId": meeting_id, "message": format!("{CHUNK_FAILED}{e}"), "detail": e, "ts": now() }));
                }
            }
        }
        counters.pending.fetch_sub(1, Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_arguments)] // wires the recorder, engine and per-source workers together in one place
fn spawn_pipeline(ctx: &Arc<UiCtx>, rec: &Arc<Recorder>, engine: &Arc<Engine>, meeting_id: &str, src: &str, offset_ms: u64, sources: &[Source], mut chunks: UnboundedReceiver<SpeechChunk>, counters: &Arc<Counters>, tmp: PathBuf) -> Vec<JoinHandle<()>> {
    let mut senders: HashMap<Source, UnboundedSender<SpeechChunk>> = HashMap::new();
    let mut tasks = vec![];
    for s in sources {
        let (tx, rx) = unbounded_channel();
        senders.insert(*s, tx);
        tasks.push(tokio::spawn(worker(ctx.clone(), rec.clone(), engine.clone(), meeting_id.to_string(), src.to_string(), offset_ms, rx, counters.clone(), tmp.clone())));
    }
    let c = counters.clone();
    tasks.push(tokio::spawn(async move {
        while let Some(chunk) = chunks.recv().await {
            c.pending.fetch_add(1, Ordering::Relaxed);
            if let Some(tx) = senders.get(&chunk.source) {
                if tx.send(chunk).is_err() {
                    c.pending.fetch_sub(1, Ordering::Relaxed);
                }
            } else {
                c.pending.fetch_sub(1, Ordering::Relaxed);
            }
        }
    }));
    tasks
}

// ------------------------------------------------------------------ RPC: devices, permission, consent, settings

async fn stt_models(ctx: &UiCtx) -> (Vec<Value>, Option<String>) {
    let Some(hub) = ctx.deps.extras.media.clone() else { return (vec![], None) };
    let list = stt::usable_sorted(&hub.list_models().await);
    let models: Vec<Value> = list.iter().map(|m| json!({ "ref": m.model.to_string(), "name": m.display_name, "free": m.free, "local": m.local })).collect();
    (models, list.first().map(|m| m.model.to_string()))
}

async fn devices(ctx: &UiCtx) -> RpcResult {
    let mode = BackendMode::from_env();
    let list = tokio::task::spawn_blocking(move || pm_audio_capture::list_devices(mode)).await.map_err(|e| RpcError::new("INTERNAL", e.to_string()))?;
    let (models, auto) = stt_models(ctx).await;
    let mut v = serde_json::to_value(&list)?;
    v["stt"] = json!({ "models": models, "auto": auto });
    Ok(v)
}

async fn permission_json(ctx: &UiCtx, report: pm_audio_capture::PermissionReport) -> RpcResult {
    let consent = consent_at(ctx).await;
    let mut v = serde_json::to_value(report)?;
    v["consent"] = json!({ "confirmed": consent.is_some(), "confirmedAt": consent });
    Ok(v)
}

async fn permission(ctx: &UiCtx) -> RpcResult {
    let mode = BackendMode::from_env();
    let r = tokio::task::spawn_blocking(move || pm_audio_capture::permission::check(mode)).await.map_err(|e| RpcError::new("INTERNAL", e.to_string()))?;
    permission_json(ctx, r).await
}

async fn request_permission(ctx: &UiCtx, p: &Value) -> RpcResult {
    let source = Source::parse(p_str(p, "source").unwrap_or("mic")).ok_or_else(|| RpcError::invalid("source must be mic or system"))?;
    let mode = BackendMode::from_env();
    let r = tokio::task::spawn_blocking(move || pm_audio_capture::permission::request(source, mode)).await.map_err(|e| RpcError::new("INTERNAL", e.to_string()))?;
    permission_json(ctx, r).await
}

async fn consent(ctx: &UiCtx, p: &Value) -> RpcResult {
    if p_bool(p, "confirm") == Some(true) {
        let t = now();
        ctx.deps.store.kv_set(KV_CONSENT, &json!({ "confirmedAt": t, "version": 1 })).await?;
        return Ok(json!({ "confirmed": true, "confirmedAt": t }));
    }
    let at = consent_at(ctx).await;
    Ok(json!({ "confirmed": at.is_some(), "confirmedAt": at }))
}

async fn settings_get(ctx: &UiCtx) -> RpcResult {
    Ok(json!({ "settings": load_settings(ctx).await, "browserTabsSupported": cfg!(target_os = "macos") }))
}

async fn settings_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let rec = recorder(ctx);
    let _write = rec.settings.lock().await;
    let mut s = load_settings(ctx).await;
    if let Some(b) = p_bool(p, "detectProcesses") {
        s.detect_processes = b;
    }
    if let Some(b) = p_bool(p, "detectBrowsers") {
        s.detect_browsers = b && cfg!(target_os = "macos");
    }
    if let Some(b) = p_bool(p, "autoSummarize") {
        s.auto_summarize = b;
    }
    // An empty string is a real value here ("detect automatically", "keep the live transcript"), so it is read as
    // is: `p_str` treats "" as missing and the old choice could never be cleared.
    for (key, slot) in [("sttModel", &mut s.stt_model), ("finalModel", &mut s.final_model), ("language", &mut s.language), ("micDevice", &mut s.mic_device)] {
        if let Some(v) = p.get(key).and_then(Value::as_str) {
            if v.len() > 300 {
                return Err(RpcError::invalid(format!("{key} is too long")));
            }
            *slot = v.trim().to_string();
        }
    }
    if p.get("sources").is_some() {
        s.sources = parse_sources(p.get("sources"), &[])?.iter().map(|x| x.as_str().to_string()).collect();
    }
    ctx.deps.store.kv_set(KV_SETTINGS, &serde_json::to_value(&s)?).await?;
    ensure_detector(ctx);
    // other windows show the same settings
    emit(ctx, json!({ "kind": "settings", "ts": now() }));
    Ok(json!({ "settings": s, "browserTabsSupported": cfg!(target_os = "macos") }))
}

/// Opens the OS page where the user grants the permission. Only fixed addresses, picked by name.
#[allow(clippy::needless_return)] // each cfg(target_os) block returns; which block comes last depends on the target
async fn open_settings(p: &Value) -> RpcResult {
    let target = p_str(p, "target").unwrap_or("system");
    if BackendMode::from_env() == BackendMode::Fake {
        return Ok(json!({ "opened": false, "demo": true }));
    }
    #[cfg(target_os = "macos")]
    {
        let url = match target {
            "mic" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
            "system" => "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture",
            "automation" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation",
            _ => return Err(RpcError::invalid("target must be mic, system or automation")),
        };
        let ok = tokio::process::Command::new("open").arg(url).status().await.map(|s| s.success()).unwrap_or(false);
        return Ok(json!({ "opened": ok }));
    }
    #[cfg(target_os = "windows")]
    {
        let uri = match target {
            "mic" => "ms-settings:privacy-microphone",
            "system" | "automation" => return Ok(json!({ "opened": false })),
            _ => return Err(RpcError::invalid("target must be mic or system")),
        };
        let ok = tokio::process::Command::new("cmd").args(["/C", "start", "", uri]).status().await.map(|s| s.success()).unwrap_or(false);
        return Ok(json!({ "opened": ok }));
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = target;
        Ok(json!({ "opened": false }))
    }
}

// ------------------------------------------------------------------ RPC: start / stop / pause / status

/// Title of a recording started without one, in the language the summary is written in.
fn default_title(language: &str) -> String {
    let t = chrono::Local::now();
    if language.to_lowercase().starts_with("tr") {
        format!("Toplantı {}", t.format("%d.%m.%Y %H:%M"))
    } else {
        format!("Meeting {}", t.format("%d %b %Y %H:%M"))
    }
}

/// Marks the meeting as recording. An existing meeting is read again first (under the caller's write lock), so an
/// edit saved while the capture was opening is kept and a file transcription started meanwhile is not overrun.
async fn mark_recording(ctx: &UiCtx, mut m: Meeting, existing: bool, at: i64, offset_ms: u64) -> Result<Meeting, RpcError> {
    if existing {
        m = load(ctx, &m.id).await?;
        if m.status == "transcribing" {
            return Err(RpcError::invalid("this meeting is being transcribed from a file; wait for it to finish").with_detail_code("MEETING_TRANSCRIBING"));
        }
    }
    m.status = "recording".into();
    m.rec_offset_ms = Some(offset_ms);
    m.clear_error();
    if m.segments.is_empty() {
        m.source = "recording".into();
    }
    m.updated_at = at;
    save(ctx, &m).await?;
    Ok(m)
}

fn problem_error(StartError(list): StartError) -> RpcError {
    let permission = list.iter().any(|(_, e)| matches!(e, pm_audio_capture::CaptureError::Permission(_)));
    let msg = list.iter().map(|(s, e)| format!("{}: {e}", s.label())).collect::<Vec<_>>().join(" | ");
    RpcError::new(if permission { "PERMISSION" } else { "UNAVAILABLE" }, msg)
}

/// The id of a recording's audio: the name of its `rec-...` folder.
fn audio_id(dir: &Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

async fn start(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let rec = recorder(ctx);
    ensure_detector(ctx);
    if consent_at(ctx).await.is_none() {
        return Err(RpcError::new("CONSENT_REQUIRED", "confirm the recording notice first: tell the participants you are recording and check the law where you and they are"));
    }
    if lock(&rec.active).is_some() {
        return Err(RpcError::invalid("a recording is already running (or still being finished)").with_detail_code("RECORDING_BUSY"));
    }
    if rec.starting.swap(true, Ordering::SeqCst) {
        return Err(RpcError::invalid("a recording is already being started").with_detail_code("RECORDING_BUSY"));
    }
    struct Starting<'a>(&'a AtomicBool);
    impl Drop for Starting<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    let _starting = Starting(&rec.starting);
    let settings = load_settings(ctx).await;
    let sources = parse_sources(p.get("sources"), &settings.sources)?;
    let mode = BackendMode::from_env();

    let summary_language = language_param(p, "summaryLanguage");
    let existing = p_str(p, "meetingId").filter(|s| !s.is_empty());
    let m = match existing {
        Some(id) => {
            let mut m = load(ctx, id).await?;
            // Left "recording" by a crash: attach that earlier audio first, so this recording does not hide it.
            if m.status == "recording" {
                recover_interrupted(ctx, &mut m).await;
            }
            m
        }
        None => {
            let t = now();
            let title = p_str(p, "title").map(|s| clean_line(s).chars().take(200).collect::<String>()).filter(|s| !s.is_empty()).unwrap_or_else(|| default_title(&summary_language));
            Meeting { id: new_id(), title, date: t, source: "recording".into(), status: "empty".into(), created_at: t, updated_at: t, ..Default::default() }
        }
    };
    if m.status == "transcribing" {
        return Err(RpcError::invalid("this meeting is being transcribed from a file; wait for it to finish").with_detail_code("MEETING_TRANSCRIBING"));
    }
    let offset_ms = m.segments.iter().filter_map(|s| s.start_ms).max().map(|x| x + 1500).unwrap_or(0);

    let dir = meetings_dir(ctx).join(&m.id).join(format!("rec-{}", now()));
    let mut opts = CaptureOptions::new("rec", &dir, sources.clone());
    opts.backend = mode;
    opts.mic_device = p_str(p, "micDevice").map(str::to_string).or_else(|| Some(settings.mic_device.clone())).filter(|s| !s.is_empty());
    let outcome = tokio::task::spawn_blocking(move || CaptureSession::start(opts)).await.map_err(|e| RpcError::new("INTERNAL", e.to_string()))?.map_err(problem_error)?;

    let pm_audio_capture::StartOutcome { session, chunks, mut problems } = outcome;
    let language = lang_of(p_str(p, "language").unwrap_or(&settings.language));
    let preferred = p_str(p, "model").map(str::to_string).unwrap_or_else(|| settings.stt_model.clone());
    let engine = Engine::new(ctx.clone(), preferred, language.clone(), mode == BackendMode::Fake);
    let model = engine.first_model().await;
    if model.is_none() && !engine.scripted() {
        problems.push(SourceProblem { source: sources[0], kind: "stt".into(), message: "No transcription model is usable, so no live transcript will appear. The audio is still recorded and can be transcribed afterwards: add a Groq or Gemini key in Accounts & models or start a local whisper server.".into() });
    }
    let counters = Arc::new(Counters::default());
    let tasks = spawn_pipeline(ctx, &rec, &engine, &m.id, &audio_id(&dir), offset_ms, &session.sources(), chunks, &counters, dir.join(".chunks"));

    let started_at = now();
    let started_sources = session.sources();
    let mut active = Active {
        meeting_id: m.id.clone(),
        title: m.title.clone(),
        started_at,
        sources: started_sources.clone(),
        session: Some(session),
        state: "recording",
        stage: String::new(),
        counters,
        problems: problems.clone(),
        engine,
        tasks,
        dir,
        offset_ms,
        final_model: Some(settings.final_model.clone()).filter(|s| !s.is_empty()),
        language,
        summary_language,
        auto_summarize: p_bool(p, "autoSummarize").unwrap_or(settings.auto_summarize),
        final_elapsed_ms: 0,
    };
    // The record is marked and the recorder registered under one write lock: a list or get that runs in between
    // would otherwise see "recording" with no active recorder and treat it as a crashed recording.
    let w = rec.write.lock().await;
    let m = match mark_recording(ctx, m, existing.is_some(), started_at, offset_ms).await {
        Ok(m) => m,
        Err(e) => {
            drop(w);
            // Nothing may keep the microphone open when the recording could not be registered.
            for t in &active.tasks {
                t.abort();
            }
            if let Some(session) = active.session.take() {
                let _ = tokio::task::spawn_blocking(move || session.stop()).await;
            }
            let _ = tokio::fs::remove_dir_all(&active.dir).await;
            return Err(e);
        }
    };
    active.title = m.title.clone();
    *lock(&rec.active) = Some(active);
    drop(w);
    lock(&rec.detected).clear();
    state_event(ctx, &m.id, "recording", json!({ "sources": started_sources.iter().map(|s| s.as_str()).collect::<Vec<_>>() }));
    Ok(json!({
        "meetingId": m.id, "state": "recording", "problems": problems_json(&problems), "model": model.map(|x| x.model.to_string()),
        "sources": started_sources.iter().map(|s| s.as_str()).collect::<Vec<_>>(), "meeting": full_view(&m),
    }))
}

async fn pause_resume(ctx: &Arc<UiCtx>, pause: bool) -> RpcResult {
    let rec = recorder(ctx);
    let id = {
        let mut g = lock(&rec.active);
        let a = g.as_mut().ok_or_else(|| RpcError::invalid("nothing is being recorded").with_detail_code("NOT_RECORDING"))?;
        if a.state == "finalizing" {
            return Err(RpcError::invalid("the recording is already finishing").with_detail_code("RECORDING_FINISHING"));
        }
        if let Some(s) = a.session.as_mut() {
            if pause {
                s.pause();
            } else {
                s.resume();
            }
        }
        a.state = if pause { "paused" } else { "recording" };
        a.meeting_id.clone()
    };
    state_event(ctx, &id, if pause { "paused" } else { "recording" }, json!({}));
    Ok(json!({ "meetingId": id, "state": if pause { "paused" } else { "recording" } }))
}

async fn stop(ctx: &Arc<UiCtx>) -> RpcResult {
    let rec = recorder(ctx);
    let (session, id) = {
        let mut g = lock(&rec.active);
        let a = g.as_mut().ok_or_else(|| RpcError::invalid("nothing is being recorded").with_detail_code("NOT_RECORDING"))?;
        if a.state == "finalizing" {
            return Err(RpcError::invalid("the recording is already finishing").with_detail_code("RECORDING_FINISHING"));
        }
        let Some(s) = a.session.take() else { return Err(RpcError::invalid("the recording is already finishing").with_detail_code("RECORDING_FINISHING")) };
        a.final_elapsed_ms = s.elapsed_ms();
        a.state = "finalizing";
        a.stage = "stopping".into();
        (s, a.meeting_id.clone())
    };
    state_event(ctx, &id, "finalizing", json!({ "stage": "stopping" }));
    let summary = match tokio::task::spawn_blocking(move || session.stop()).await {
        Ok(s) => s,
        Err(e) => {
            // The capture crashed while stopping: free the recorder (it would refuse every new recording forever)
            // and let the crash recovery attach whatever audio reached the disk.
            let tasks = lock(&rec.active).take().map(|a| a.tasks).unwrap_or_default();
            for t in tasks {
                t.abort();
            }
            if let Ok(mut m) = load(ctx, &id).await {
                recover_interrupted(ctx, &mut m).await;
            }
            state_event(ctx, &id, "stopped", json!({ "error": e.to_string() }));
            return Err(RpcError::new("INTERNAL", format!("the recording could not be stopped cleanly: {e}")));
        }
    };
    let (c, r) = (ctx.clone(), rec.clone());
    tokio::spawn(async move { finalize(c, r, summary).await });
    Ok(json!({ "meetingId": id, "state": "finalizing" }))
}

fn set_stage(rec: &Recorder, stage: &str) {
    if let Some(a) = lock(&rec.active).as_mut() {
        a.stage = stage.to_string();
    }
}

/// Transcribes a whole recorded file with one model (the optional "better model once at the end" pass). Returns the
/// segments and how many chunks failed.
async fn retranscribe(ctx: &Arc<UiCtx>, engine: &Arc<Engine>, files: &[pm_audio_capture::RecordedFile], offset_ms: u64, tmp: &Path) -> (Vec<Segment>, usize, usize) {
    let mut segs: Vec<Segment> = vec![];
    let (mut failed, mut total) = (0usize, 0usize);
    for f in files {
        let mut chunker = Chunker::new(f.source, 0);
        let path = f.path.clone();
        let chunks: Vec<SpeechChunk> = tokio::task::spawn_blocking(move || {
            let mut out = vec![];
            let _ = pm_audio_capture::wav::for_each_block(&path, |b| out.extend(chunker.push(b)));
            out.extend(chunker.finish());
            out
        })
        .await
        .unwrap_or_default();
        let mut tail = String::new();
        for c in chunks {
            total += 1;
            match engine.transcribe(&c, tmp).await {
                Ok(h) => {
                    let mut text = h.text.trim().to_string();
                    let mut start = c.start_ms;
                    if c.overlap_ms > 0 && !tail.is_empty() {
                        let (t, dropped) = stt::merge_overlap(&tail, &text);
                        if dropped > 0 {
                            start += c.overlap_ms as u64;
                        }
                        text = t;
                    }
                    if !text.is_empty() && !stt::is_hallucination(&text) {
                        tail = stt::tail_words(&format!("{tail} {text}"), 24);
                        segs.push(Segment { seq: 0, start_ms: Some(offset_ms + start), speaker: Some(f.source.label().to_string()), text, src: None });
                    }
                }
                Err(_) => failed += 1,
            }
        }
    }
    let _ = ctx;
    segs.sort_by_key(|s| s.start_ms.unwrap_or(0));
    (segs, failed, total)
}

async fn finalize(ctx: Arc<UiCtx>, rec: Arc<Recorder>, summary: StopSummary) {
    let (tasks, meeting_id, dir, counters, engine, final_model, language, offset_ms, auto, sum_lang) = {
        let mut g = lock(&rec.active);
        let Some(a) = g.as_mut() else { return };
        a.stage = "transcribing".into();
        (std::mem::take(&mut a.tasks), a.meeting_id.clone(), a.dir.clone(), a.counters.clone(), a.engine.clone(), a.final_model.clone(), a.language.clone(), a.offset_ms, a.auto_summarize, a.summary_language.clone())
    };
    state_event(&ctx, &meeting_id, "finalizing", json!({ "stage": "transcribing", "pending": counters.pending.load(Ordering::Relaxed) }));
    for t in tasks {
        let _ = t.await;
    }
    set_stage(&rec, "saving");
    state_event(&ctx, &meeting_id, "finalizing", json!({ "stage": "saving" }));

    // One file for the whole call: both tracks mixed.
    let mixed_path = dir.join("recording.wav");
    let inputs: Vec<PathBuf> = summary.files.iter().map(|f| f.path.clone()).collect();
    let mixed_ok = if inputs.is_empty() {
        false
    } else {
        let (i, o) = (inputs.clone(), mixed_path.clone());
        tokio::task::spawn_blocking(move || pm_audio_capture::wav::mix_files(&i, &o)).await.map(|r| r.is_ok()).unwrap_or(false)
    };

    // Optional: the whole recording again with a (better) model.
    let mut replaced = false;
    if let Some(fm) = final_model.filter(|_| !summary.files.is_empty()) {
        set_stage(&rec, "retranscribing");
        state_event(&ctx, &meeting_id, "finalizing", json!({ "stage": "retranscribing", "model": fm }));
        let eng = Engine::new(ctx.clone(), fm.clone(), language.clone(), engine.scripted());
        let (segs, failed, total) = retranscribe(&ctx, &eng, &summary.files, offset_ms, &dir.join(".chunks")).await;
        if !segs.is_empty() && failed * 2 <= total.max(1) {
            let _w = rec.write.lock().await;
            if let Ok(mut m) = load(&ctx, &meeting_id).await {
                // Only this recording's live lines are replaced: earlier recordings and typed lines stay.
                m.put_heard(&audio_id(&dir), Some(offset_ms), segs);
                m.transcript_updated_at = Some(now());
                let _ = save(&ctx, &m).await;
                replaced = true;
            }
        }
    }

    let had_text;
    {
        let _w = rec.write.lock().await;
        if let Ok(mut m) = load(&ctx, &meeting_id).await {
            m.status = if m.segments.is_empty() { "empty".into() } else { "ready".into() };
            if mixed_ok {
                let size = tokio::fs::metadata(&mixed_path).await.map(|x| x.len()).unwrap_or(0);
                m.add_audio(AudioRef { id: audio_id(&dir), path: mixed_path.to_string_lossy().to_string(), name: "recording.wav".into(), size, offset_ms: Some(offset_ms) });
            }
            m.rec_offset_ms = None;
            let failed = counters.failed.load(Ordering::Relaxed);
            let last_error = lock(&counters.last_error).clone();
            match last_error.filter(|_| m.segments.is_empty() && failed > 0) {
                Some(e) => m.set_error("LIVE_TRANSCRIPTION_FAILED", live_failed(&e)),
                None if m.segments.is_empty() => m.set_error("NO_SPEECH", "no speech was heard"),
                None => m.clear_error(),
            }
            m.updated_at = now();
            had_text = !m.segments.is_empty();
            let _ = save(&ctx, &m).await;
        } else {
            had_text = false;
        }
    }
    let _ = tokio::fs::remove_dir_all(dir.join(".chunks")).await;
    *lock(&rec.active) = None;
    state_event(&ctx, &meeting_id, "stopped", json!({ "segments": counters.segments.load(Ordering::Relaxed), "retranscribed": replaced, "hasText": had_text, "durationMs": summary.duration_ms }));

    if auto && had_text {
        state_event(&ctx, &meeting_id, "summarizing", json!({}));
        let r = summarize(&ctx, &json!({ "id": meeting_id, "language": sum_lang })).await;
        state_event(&ctx, &meeting_id, "done", json!({ "summary": r.is_ok(), "error": r.err().map(|e| e.message) }));
    } else {
        state_event(&ctx, &meeting_id, "done", json!({ "summary": false }));
    }
}

async fn status(ctx: &Arc<UiCtx>) -> RpcResult {
    let rec = recorder(ctx);
    ensure_detector(ctx);
    let consent = consent_at(ctx).await;
    let detected = serde_json::to_value(&*lock(&rec.detected))?;
    let g = lock(&rec.active);
    let Some(a) = g.as_ref() else {
        return Ok(json!({ "state": "idle", "consent": consent.is_some(), "detected": detected }));
    };
    let (levels, elapsed) = match a.session.as_ref() {
        Some(s) => (serde_json::to_value(s.levels())?, s.elapsed_ms()),
        None => (Value::Null, a.final_elapsed_ms),
    };
    let c = &a.counters;
    Ok(json!({
        "state": a.state, "stage": a.stage, "meetingId": a.meeting_id, "title": a.title, "startedAt": a.started_at,
        "elapsedMs": elapsed, "levels": levels, "sources": a.sources.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
        "pending": c.pending.load(Ordering::Relaxed), "segments": c.segments.load(Ordering::Relaxed), "failed": c.failed.load(Ordering::Relaxed),
        "lastError": lock(&c.last_error).clone(), "model": lock(&c.model).clone(), "scripted": a.engine.scripted(),
        "problems": problems_json(&a.problems), "consent": consent.is_some(), "detected": detected,
    }))
}

// ------------------------------------------------------------------ detection

pub(super) fn ensure_detector(ctx: &Arc<UiCtx>) {
    let rec = recorder(ctx);
    if rec.detector.swap(true, Ordering::SeqCst) {
        return;
    }
    let weak = Arc::downgrade(ctx);
    tokio::spawn(async move {
        let mut prev: HashSet<String> = HashSet::new();
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let Some(ctx) = weak.upgrade() else { break };
            let rec = recorder(&ctx);
            if lock(&rec.active).is_some() {
                continue;
            }
            let settings = load_settings(&ctx).await;
            if BackendMode::from_env() == BackendMode::Fake {
                // Demo: nothing is scanned; `simulateDetected` drives the page.
                continue;
            }
            let mut found: Vec<Detected> = vec![];
            if settings.detect_processes || settings.detect_browsers {
                let names = tokio::task::spawn_blocking(detect::process_names).await.unwrap_or_default();
                let mic = tokio::task::spawn_blocking(pm_audio_capture::microphone_in_use).await.unwrap_or(None);
                let t = now();
                if settings.detect_processes {
                    found.extend(detect::match_processes(&names, mic, t));
                }
                if settings.detect_browsers {
                    let (tabs, note) = detect::browser_titles(&names).await;
                    *lock(&rec.browser_note) = note;
                    found.extend(detect::browser_matches(&tabs, mic, t));
                } else {
                    *lock(&rec.browser_note) = None;
                }
            }
            publish_detected(&ctx, &rec, found, &mut prev);
        }
    });
}

fn publish_detected(ctx: &UiCtx, rec: &Recorder, mut found: Vec<Detected>, prev: &mut HashSet<String>) {
    let t = now();
    // While a recording runs (or finishes) "Record this meeting?" can only fail: nothing is offered.
    if lock(&rec.active).is_some() {
        found.clear();
    }
    {
        let mut sn = lock(&rec.snoozed);
        sn.retain(|_, until| *until > t);
        found.retain(|d| !sn.contains_key(&d.id));
    }
    let ids: HashSet<String> = found.iter().map(|d| d.id.clone()).collect();
    let fresh: Vec<Detected> = found.iter().filter(|d| !prev.contains(&d.id)).cloned().collect();
    *lock(&rec.detected) = found.clone();
    *prev = ids;
    if !fresh.is_empty() {
        emit(ctx, json!({ "kind": "detected", "detected": found, "new": fresh, "ts": t }));
    }
}

async fn detect_status(ctx: &Arc<UiCtx>) -> RpcResult {
    let rec = recorder(ctx);
    ensure_detector(ctx);
    let s = load_settings(ctx).await;
    Ok(json!({
        "detected": &*lock(&rec.detected), "settings": { "detectProcesses": s.detect_processes, "detectBrowsers": s.detect_browsers },
        "browserTabsSupported": cfg!(target_os = "macos"), "browserNote": lock(&rec.browser_note).clone(),
    }))
}

async fn dismiss(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let rec = recorder(ctx);
    let id = need(p, "id")?.to_string();
    lock(&rec.snoozed).insert(id.clone(), now() + SNOOZE_MS);
    lock(&rec.detected).retain(|d| d.id != id);
    Ok(json!({ "ok": true }))
}

/// Demo only: pretends an app was detected, so the whole toast flow can be driven without a real call.
async fn simulate(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    if BackendMode::from_env() != BackendMode::Fake {
        return Err(RpcError::invalid("simulated detection is only available in demo mode"));
    }
    let rec = recorder(ctx);
    let app = p_str(p, "app").unwrap_or("Zoom").to_string();
    let d = Detected { id: app.to_lowercase().replace(' ', "-"), app, kind: "process".into(), detected_at: now(), reason: "demo: simulated meeting".into() };
    let mut prev: HashSet<String> = lock(&rec.detected).iter().map(|x| x.id.clone()).collect();
    lock(&rec.snoozed).remove(&d.id);
    let mut all = lock(&rec.detected).clone();
    all.push(d);
    publish_detected(ctx, &rec, all, &mut prev);
    Ok(json!({ "ok": true }))
}

// ------------------------------------------------------------------ crash recovery

/// A meeting left in "recording" by a crash: attach what was written to disk so nothing is lost.
pub(super) async fn recover_interrupted(ctx: &UiCtx, m: &mut Meeting) {
    if m.status != "recording" || is_active(ctx, &m.id) {
        return;
    }
    let root = meetings_dir(ctx).join(&m.id);
    let mut wavs: Vec<PathBuf> = vec![];
    let mut newest: Option<PathBuf> = None;
    if let Ok(mut rd) = tokio::fs::read_dir(&root).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            let p = e.path();
            if p.is_dir() && e.file_name().to_string_lossy().starts_with("rec-") && newest.as_ref().map(|n| p > *n).unwrap_or(true) {
                newest = Some(p);
            }
        }
    }
    let mut audio: Option<AudioRef> = None;
    if let Some(dir) = newest {
        let out = dir.join("recording-recovered.wav");
        if out.is_file() {
            // Already mixed by an earlier pass whose save did not land.
            let size = tokio::fs::metadata(&out).await.map(|x| x.len()).unwrap_or(0);
            audio = Some(AudioRef { id: audio_id(&dir), path: out.to_string_lossy().to_string(), name: "recording-recovered.wav".into(), size, offset_ms: None });
        } else {
            if let Ok(mut rd) = tokio::fs::read_dir(&dir).await {
                while let Ok(Some(e)) = rd.next_entry().await {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.ends_with("-mic.wav") || name.ends_with("-system.wav") {
                        wavs.push(e.path());
                    }
                }
            }
            wavs.sort();
            if !wavs.is_empty() {
                let (i, o) = (wavs.clone(), out.clone());
                if tokio::task::spawn_blocking(move || pm_audio_capture::wav::mix_files(&i, &o)).await.map(|r| r.is_ok()).unwrap_or(false) {
                    let size = tokio::fs::metadata(&out).await.map(|x| x.len()).unwrap_or(0);
                    audio = Some(AudioRef { id: audio_id(&dir), path: out.to_string_lossy().to_string(), name: "recording-recovered.wav".into(), size, offset_ms: None });
                }
            }
        }
    }
    // Saved on the current record under the write lock, and only if it is still a dead recording: a recording
    // that started meanwhile, or another reader that already recovered it, wins.
    let rec = recorder(ctx);
    let _w = rec.write.lock().await;
    let Ok(mut cur) = load(ctx, &m.id).await else { return };
    if cur.status != "recording" || is_active(ctx, &cur.id) {
        *m = cur;
        return;
    }
    let offset_ms = cur.rec_offset_ms.take();
    let saved = audio.is_some();
    if let Some(a) = audio {
        cur.add_audio(AudioRef { offset_ms, ..a });
    }
    cur.status = if cur.segments.is_empty() { "empty".into() } else { "ready".into() };
    // An earlier recording's audio is not this one's: transcribing it would not bring the lost part back.
    if saved {
        cur.set_error("RECORDING_INTERRUPTED", "the recording was interrupted (the app closed); the audio up to the last few seconds was saved and can be transcribed");
    } else {
        cur.set_error("RECORDING_INTERRUPTED_NO_AUDIO", "the recording was interrupted before any audio was saved");
    }
    cur.updated_at = now();
    if save(ctx, &cur).await.is_ok() {
        changed(ctx, &cur, "updated");
    }
    *m = cur;
}

// ------------------------------------------------------------------ dispatch

pub(super) async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(match method {
        "polymind.meetings.record.devices" => devices(ctx).await,
        "polymind.meetings.record.permission" => permission(ctx).await,
        "polymind.meetings.record.requestPermission" => request_permission(ctx, p).await,
        "polymind.meetings.record.consent" => consent(ctx, p).await,
        "polymind.meetings.record.openSettings" => open_settings(p).await,
        "polymind.meetings.record.settings" => settings_get(ctx).await,
        "polymind.meetings.record.setSettings" => settings_set(ctx, p).await,
        "polymind.meetings.record.start" => start(ctx, p).await,
        "polymind.meetings.record.stop" => stop(ctx).await,
        "polymind.meetings.record.pause" => pause_resume(ctx, true).await,
        "polymind.meetings.record.resume" => pause_resume(ctx, false).await,
        "polymind.meetings.record.status" => status(ctx).await,
        "polymind.meetings.record.detect" => detect_status(ctx).await,
        "polymind.meetings.record.dismissDetected" => dismiss(ctx, p).await,
        "polymind.meetings.record.simulateDetected" => simulate(ctx, p).await,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_title_follows_the_summary_language() {
        assert!(default_title("tr").starts_with("Toplantı "), "{}", default_title("tr"));
        assert!(default_title("tr-TR").starts_with("Toplantı "));
        assert!(default_title("en").starts_with("Meeting "));
        assert!(default_title("").starts_with("Meeting "));
    }

    #[test]
    fn sources_must_be_a_list() {
        let both = ["mic".to_string(), "system".to_string()];
        assert_eq!(parse_sources(None, &both).unwrap().len(), 2);
        assert_eq!(parse_sources(Some(&json!(["mic"])), &both).unwrap(), [Source::Mic]);
        assert_eq!(parse_sources(Some(&json!("mic")), &both).unwrap_err().details.unwrap()["code"], "UNKNOWN_SOURCE");
        assert_eq!(parse_sources(Some(&json!([])), &both).unwrap_err().details.unwrap()["code"], "NO_SOURCE");
    }
}
