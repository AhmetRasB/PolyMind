//! Media Studio backend: image / video / speech / transcription / music generation
//! with multi-model fan-out (one request -> one job per selected model).
//!
//! Depends on `pm-types`, and on `pm-router` only for the shared Accounts key-list prefix. Providers implement
//! `pm_types::MediaProvider`.
//!
//! No pricing reaches the UI: `price_hint` is always cleared and job JSON carries no `costUsd` (see `job_json`).

mod failure;
pub mod lang;
pub mod oneshot;
pub mod providers;
pub mod silence;
pub mod util;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use futures::FutureExt as _;
use pm_types::*;
use tokio::sync::Semaphore;

pub use failure::safe_error;
use util::{has_credentials, key_info, local_date_dir_name};

const JOB_PREFIX: &str = "media/jobs/";
const MAX_MODELS: usize = 12;
const MAX_STORED_JOBS: usize = 500;
const PER_PROVIDER_CONCURRENCY: usize = 2;
const MAX_RETRIES: usize = 2;
/// Scratch files older than this belong to no running job (the longest job limit is 20 minutes).
const STALE_SCRATCH: Duration = Duration::from_secs(24 * 3600);

struct Tuning {
    backoff: Vec<Duration>,
    timeout: Option<Duration>,
}

pub struct MediaHub {
    store: Arc<dyn Store>,
    secrets: Arc<dyn SecretStore>,
    out_dir: PathBuf,
    events: EventSink,
    providers: RwLock<Vec<Arc<dyn MediaProvider>>>,
    sems: Mutex<HashMap<String, Arc<Semaphore>>>,
    cancels: Mutex<HashMap<String, CancellationToken>>,
    /// Woken each time a job ends (after its last state was saved).
    ended: tokio::sync::Notify,
    /// One deletion at a time: two windows deleting the same job must not both report it deleted.
    deleting: tokio::sync::Mutex<()>,
    tuning: Tuning,
}

/// A job as the UI sees it (events, stored copy, RPC answers): the `costUsd` field is left out, the app shows no
/// pricing. A stored job without it reads back as `cost_usd: None`.
pub fn job_json(job: &MediaJob) -> serde_json::Value {
    let mut v = serde_json::to_value(job).unwrap_or(serde_json::Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.remove("costUsd");
    }
    v
}

/// Several jobs as a JSON array, each through `job_json`.
pub fn jobs_json(jobs: &[MediaJob]) -> serde_json::Value {
    serde_json::Value::Array(jobs.iter().map(job_json).collect())
}

/// Per-kind job timeout.
pub fn timeout_for(kind: MediaKind) -> Duration {
    match kind {
        MediaKind::Image => Duration::from_secs(180),
        MediaKind::Speech => Duration::from_secs(120),
        MediaKind::Transcription => Duration::from_secs(600),
        MediaKind::Music => Duration::from_secs(600),
        MediaKind::Video => Duration::from_secs(20 * 60),
    }
}

/// Time one attempt may take. Image providers make `count` pictures one after another, so the image limit grows with
/// the count. Each retry gets the full limit again and the backoff or rate-limit wait between attempts is not counted:
/// a slow provider asked for 4 pictures must not fail at 3 minutes because an earlier attempt was rate limited.
pub fn attempt_limit(base: Duration, kind: MediaKind, count: Option<u32>) -> Duration {
    match kind {
        MediaKind::Image => base.saturating_mul(count.unwrap_or(1).clamp(1, 8)),
        _ => base,
    }
}

/// Why `generate_checked` refused a request.
#[derive(Debug)]
pub enum GenerateError {
    Invalid(InvalidRequest),
    Other(PmError),
}

impl From<InvalidRequest> for GenerateError {
    fn from(e: InvalidRequest) -> Self {
        GenerateError::Invalid(e)
    }
}

fn kind_name(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "image",
        MediaKind::Video => "video",
        MediaKind::Speech => "speech",
        MediaKind::Transcription => "transcription",
        MediaKind::Music => "music",
    }
}

/// Rough expected duration, used to animate the progress bar.
fn expected_secs(kind: MediaKind) -> f32 {
    match kind {
        MediaKind::Image => 20.0,
        MediaKind::Speech => 8.0,
        MediaKind::Transcription => 20.0,
        MediaKind::Music => 60.0,
        MediaKind::Video => 150.0,
    }
}

/// A request the hub refuses before any job starts. `code` is stable (the UI translates it); `message` is the
/// English text for logs and API callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidRequest {
    pub code: &'static str,
    pub message: String,
}

impl InvalidRequest {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

impl From<InvalidRequest> for PmError {
    fn from(e: InvalidRequest) -> Self {
        PmError::Invalid(e.message)
    }
}

/// Longest prompt accepted, in characters.
pub const MAX_PROMPT_CHARS: usize = 20_000;

/// Longest picture side accepted, in pixels (no listed model makes more).
const MAX_SIDE: u32 = 8192;
/// How long [`MediaHub::discard_jobs`] waits for a cancelled job to end.
const DISCARD_WAIT: Duration = Duration::from_secs(10);

/// File types a transcription accepts (audio, or video with a sound track), by extension.
const TRANSCRIBE_EXTS: &[&str] = &[
    "mp3", "mpga", "mpeg", "m4a", "mp4", "m4v", "aac", "wav", "wave", "ogg", "oga", "opus", "flac", "webm", "weba",
    "mov", "mkv", "avi", "aiff", "aif", "caf", "amr", "3gp", "wma",
];

/// `~` and `~/...` (also `~\...` on Windows) expanded to the home folder; other paths are returned trimmed.
pub fn expand_home(path: &str) -> String {
    let p = path.trim();
    let rest = if p == "~" {
        Some("")
    } else {
        p.strip_prefix("~/").or_else(|| if cfg!(windows) { p.strip_prefix("~\\") } else { None })
    };
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|h| !h.is_empty());
    match (rest, home) {
        (Some(r), Some(h)) => {
            let base = PathBuf::from(h);
            (if r.is_empty() { base } else { base.join(r) }).to_string_lossy().into_owned()
        }
        _ => p.to_string(),
    }
}

/// Expands `~` in the request's input path (the file box has no picker, people type `~/Downloads/...`).
pub fn normalize_request(req: &mut MediaRequest) {
    if let Some(p) = req.input_path.as_mut() {
        *p = expand_home(p);
    }
}

/// Whether a file with this ending (without the dot) can be transcribed.
pub fn can_transcribe_ext(ext: &str) -> bool {
    TRANSCRIBE_EXTS.contains(&ext.to_ascii_lowercase().as_str())
}

/// Whether the first bytes of a file are a picture (the formats image-to-video and image-edit models take).
fn looks_like_image(head: &[u8]) -> bool {
    if util::sniff(head).is_some_and(|(_, mime)| mime.starts_with("image/")) {
        return true;
    }
    // HEIC / AVIF share the MP4 container and are told apart by their brand
    let brand = head.get(4..12).filter(|b| b.starts_with(b"ftyp")).map(|b| &b[4..]);
    matches!(brand, Some(b"heic" | b"heix" | b"heif" | b"mif1" | b"avif")) || head.starts_with(b"BM") || head.starts_with(b"II*\0") || head.starts_with(b"MM\0*")
}

/// The first bytes of a file (fewer when it is shorter), or `None` when it cannot be read.
fn file_head(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut head = Vec::with_capacity(64);
    std::fs::File::open(path).ok()?.take(64).read_to_end(&mut head).ok()?;
    Some(head)
}

fn check_input_file(p: &str, transcription: bool) -> Result<(), InvalidRequest> {
    let path = Path::new(p);
    // The caller may pass a copy PolyMind made: its name is the user's, its folder means nothing to them.
    let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    if path.is_dir() {
        return Err(InvalidRequest::new("input_is_folder", format!("this is a folder, not a file: {p}")));
    }
    if !path.is_file() {
        return Err(InvalidRequest::new("input_not_found", format!("input file not found: {p}")));
    }
    if transcription {
        let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
        if !can_transcribe_ext(&ext) {
            return Err(InvalidRequest::new("input_not_audio", format!("not an audio or video file: {name}")));
        }
        // A silent recording is refused here, before it is sent to any model (they answer silence with made-up text).
        if matches!(ext.as_str(), "wav" | "wave") && silence::wav_is_silent(path) == Some(true) {
            return Err(InvalidRequest::new("no_speech", "no speech was found: the recording is silent"));
        }
    } else if !file_head(path).is_some_and(|h| looks_like_image(&h)) {
        // Every other kind sends the file to the provider as a picture: nothing else may leave this computer.
        return Err(InvalidRequest::new("input_not_image", format!("not an image file: {name}")));
    }
    Ok(())
}

/// Validate a request; returns its kind or a coded reason. No I/O except looking at the input file.
pub fn check_request(req: &MediaRequest) -> Result<MediaKind, InvalidRequest> {
    let kind = req.kind.ok_or_else(|| InvalidRequest::new("kind_required", "media kind is required"))?;
    if req.models.is_empty() {
        return Err(InvalidRequest::new("no_model", "select at least one model"));
    }
    if req.models.len() > MAX_MODELS {
        return Err(InvalidRequest::new("too_many_models", format!("at most {MAX_MODELS} models per request")));
    }
    for (i, m) in req.models.iter().enumerate() {
        if req.models[..i].contains(m) {
            return Err(InvalidRequest::new("model_twice", format!("model {m} selected twice")));
        }
    }
    match kind {
        MediaKind::Transcription => {
            let p = req.input_path.as_deref().filter(|p| !p.trim().is_empty()).ok_or_else(|| InvalidRequest::new("input_required", "transcription needs an audio/video file"))?;
            check_input_file(p, true)?;
        }
        _ => {
            if req.prompt.trim().is_empty() {
                return Err(if kind == MediaKind::Speech { InvalidRequest::new("prompt_empty", "text to speak is empty") } else { InvalidRequest::new("prompt_empty", "prompt is empty") });
            }
            if let Some(p) = req.input_path.as_deref().filter(|p| !p.trim().is_empty()) {
                check_input_file(p, false)?;
            }
        }
    }
    if req.prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(InvalidRequest::new("prompt_too_long", format!("prompt is too long (max {MAX_PROMPT_CHARS} characters)")));
    }
    if let Some(c) = req.count {
        if c == 0 || c > 8 {
            return Err(InvalidRequest::new("bad_count", "count must be between 1 and 8"));
        }
    }
    if let Some(d) = req.duration_secs {
        if !d.is_finite() || d <= 0.0 || d > 600.0 {
            return Err(InvalidRequest::new("bad_duration", "duration must be between 0 and 600 seconds"));
        }
    }
    if let Some(s) = req.size.as_deref() {
        if util::parse_size(s).is_none_or(|(w, h)| w > MAX_SIDE || h > MAX_SIDE) {
            return Err(InvalidRequest::new("bad_size", format!("invalid size '{s}', expected WIDTHxHEIGHT (at most {MAX_SIDE} each)")));
        }
    }
    Ok(kind)
}

/// Validate a request; returns its kind. Pure, no I/O except checking the input file exists.
pub fn validate_request(req: &MediaRequest) -> PmResult<MediaKind> {
    check_request(req).map_err(PmError::from)
}

impl MediaHub {
    pub fn new(store: Arc<dyn Store>, secrets: Arc<dyn SecretStore>, out_dir: PathBuf, events: EventSink) -> Arc<Self> {
        Self::build(store, secrets, out_dir, events, Tuning { backoff: vec![Duration::from_secs(2), Duration::from_secs(6)], timeout: None })
    }

    fn build(store: Arc<dyn Store>, secrets: Arc<dyn SecretStore>, out_dir: PathBuf, events: EventSink, tuning: Tuning) -> Arc<Self> {
        // keys added on the Accounts page carry their own labels (`key-1`, ...): media must find them too
        let secrets: Arc<dyn SecretStore> = Arc::new(util::AccountSecrets::new(secrets, store.clone()));
        let hub = Arc::new(Self {
            store,
            secrets: secrets.clone(),
            out_dir,
            events,
            providers: RwLock::new(vec![]),
            sems: Mutex::new(HashMap::new()),
            cancels: Mutex::new(HashMap::new()),
            ended: tokio::sync::Notify::new(),
            deleting: tokio::sync::Mutex::new(()),
            tuning,
        });
        for p in providers::builtin(secrets) {
            hub.register(p);
        }
        hub
    }

    /// Register (or replace, by id) a provider.
    pub fn register(&self, p: Arc<dyn MediaProvider>) {
        let mut g = self.providers.write().unwrap_or_else(|e| e.into_inner());
        g.retain(|x| x.id() != p.id());
        g.push(p);
    }

    fn provider(&self, id: &str) -> Option<Arc<dyn MediaProvider>> {
        self.providers.read().unwrap_or_else(|e| e.into_inner()).iter().find(|p| p.id() == id).cloned()
    }

    fn all_providers(&self) -> Vec<Arc<dyn MediaProvider>> {
        self.providers.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// All models of all providers; `needs_key` is computed from the SecretStore + env vars.
    pub async fn list_models(&self) -> Vec<MediaModelInfo> {
        let provs = self.all_providers();
        let lists = futures::future::join_all(provs.iter().map(|p| async {
            let id = p.id().to_string();
            let missing = key_info(&id).is_some() && !has_credentials(&self.secrets, &id).await;
            let mut ms = tokio::time::timeout(Duration::from_secs(5), p.models()).await.unwrap_or_default();
            for m in &mut ms {
                if key_info(&id).is_some() {
                    m.needs_key = missing;
                }
                // the app shows no pricing, whatever a provider reports
                m.price_hint = None;
            }
            ms
        }))
        .await;
        let mut all: Vec<MediaModelInfo> = lists.into_iter().flatten().collect();
        // Usable models without a key requirement first, then usable, then those that still need a key (stable).
        all.sort_by_key(|m| (m.needs_key, !m.free));
        all
    }

    /// Validate, create one `Queued` job per model, spawn them and return immediately.
    pub async fn generate(self: &Arc<Self>, req: MediaRequest) -> PmResult<Vec<MediaJob>> {
        self.generate_checked(req).await.map_err(|e| match e {
            GenerateError::Invalid(i) => i.into(),
            GenerateError::Other(e) => e,
        })
    }

    /// Like `generate`, with refusals kept as coded `InvalidRequest`s (the UI translates the code).
    pub async fn generate_checked(self: &Arc<Self>, mut req: MediaRequest) -> Result<Vec<MediaJob>, GenerateError> {
        normalize_request(&mut req);
        let kind = check_request(&req)?;
        let mut targets = vec![];
        for m in &req.models {
            let p = self.provider(&m.provider).ok_or_else(|| InvalidRequest::new("unknown_provider", format!("unknown media provider '{}'", m.provider)))?;
            let known = tokio::time::timeout(Duration::from_secs(5), p.models()).await.unwrap_or_default();
            match known.iter().find(|i| i.model == *m) {
                Some(info) if info.kind != kind => {
                    return Err(InvalidRequest::new("wrong_kind", format!("{m} is not a {} model", kind_name(kind))).into());
                }
                Some(_) => {}
                // A provider that listed its models but not this one would get a made-up id (an empty list means the
                // list could not be read in time: the provider decides then).
                None if !known.is_empty() => {
                    return Err(InvalidRequest::new("unknown_model", format!("unknown model {m}")).into());
                }
                None => {}
            }
            targets.push((m.clone(), p));
        }
        let batch_id = new_id();
        let now = now_ms();
        let day = self.out_dir.join(local_date_dir_name(now));
        let mut jobs = vec![];
        for (model, p) in targets {
            let job = MediaJob {
                id: new_id(),
                batch_id: batch_id.clone(),
                kind,
                model,
                prompt: if kind == MediaKind::Transcription { req.input_path.clone().unwrap_or_default() } else { req.prompt.clone() },
                status: MediaJobStatus::Queued,
                progress: None,
                assets: vec![],
                error: None,
                created_at: now,
                finished_at: None,
                cost_usd: None,
            };
            // Register the job as active before it becomes visible, so `list_jobs` never reports a fresh job as interrupted.
            let token = CancellationToken::new();
            self.cancels.lock().unwrap_or_else(|e| e.into_inner()).insert(job.id.clone(), token.clone());
            self.publish(&job).await;
            let this = self.clone();
            let (j, r, d) = (job.clone(), req.clone(), day.clone());
            tokio::spawn(async move { this.run_job(j, r, p, d, token).await });
            jobs.push(job);
        }
        let this = self.clone();
        tokio::spawn(async move { this.prune().await });
        Ok(jobs)
    }

    /// Latest jobs first. Jobs left `Queued`/`Running` by a previous process are reported failed.
    pub async fn list_jobs(&self, limit: usize) -> Vec<MediaJob> {
        let rows = self.store.kv_list(JOB_PREFIX).await.unwrap_or_default();
        let active: Vec<String> = self.cancels.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
        let mut jobs: Vec<MediaJob> = rows
            .into_iter()
            .filter_map(|(_, v)| serde_json::from_value::<MediaJob>(v).ok())
            .map(|mut j| {
                if matches!(j.status, MediaJobStatus::Queued | MediaJobStatus::Running) && !active.contains(&j.id) {
                    j.status = MediaJobStatus::Failed;
                    j.error = Some("interrupted (the app was closed while this job was running)".into());
                }
                // an older version stored the provider's answer
                j.error = j.error.as_deref().map(safe_error);
                j
            })
            .collect();
        jobs.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
        jobs.truncate(limit);
        jobs
    }

    /// Request cancellation of a running or queued job (no-op if unknown / finished).
    pub fn cancel(&self, job_id: &str) {
        if let Some(t) = self.cancels.lock().unwrap_or_else(|e| e.into_inner()).get(job_id) {
            t.cancel();
        }
    }

    /// Delete a finished job and its files. Returns `Ok(false)` for an unknown job. A queued or running job is
    /// refused (cancel it first). Only files inside the media folder are removed. Other windows learn about it from a
    /// `media_job` event that carries `"deleted": true`.
    pub async fn delete_job(&self, job_id: &str) -> PmResult<bool> {
        if self.cancels.lock().unwrap_or_else(|e| e.into_inner()).contains_key(job_id) {
            return Err(PmError::Invalid("the job is still running: cancel it first".into()));
        }
        let _one = self.deleting.lock().await;
        let key = format!("{JOB_PREFIX}{job_id}");
        let Some(v) = self.store.kv_get(&key).await? else {
            return Ok(false);
        };
        let job: Option<MediaJob> = serde_json::from_value(v.clone()).ok();
        if let Some(job) = &job {
            let root = self.out_dir.clone();
            let paths: Vec<PathBuf> = job.assets.iter().filter(|a| !a.path.is_empty()).map(|a| PathBuf::from(&a.path)).collect();
            let _ = tokio::task::spawn_blocking(move || {
                let Ok(root) = std::fs::canonicalize(&root) else { return };
                for p in paths {
                    if let Ok(c) = std::fs::canonicalize(&p) {
                        if c.starts_with(&root) && c.is_file() {
                            let _ = std::fs::remove_file(&c);
                        }
                    }
                }
            })
            .await;
        }
        self.store.kv_delete(&key).await?;
        let mut ev = v;
        if let Some(o) = ev.as_object_mut() {
            o.remove("costUsd");
            o.insert("deleted".into(), serde_json::Value::Bool(true));
        }
        self.events.emit(AgentEvent::Status { topic: "media_job".into(), payload: ev });
        Ok(true)
    }

    /// Cancel these jobs if they still run, then delete them with their files. For a caller whose own record of the
    /// work is gone or was refused (a deleted meeting, a second transcription started by a double click).
    pub async fn discard_jobs(&self, job_ids: &[String]) {
        for id in job_ids {
            self.cancel(id);
        }
        for id in job_ids {
            if tokio::time::timeout(DISCARD_WAIT, self.wait_ended(id)).await.is_err() {
                tracing::warn!("media job {id} did not stop in time and was kept");
                continue;
            }
            if let Err(e) = self.delete_job(id).await {
                tracing::warn!("cannot delete media job {id}: {e}");
            }
        }
    }

    /// Discard every transcription whose input file lies in `dir` (see [`MediaHub::discard_jobs`]).
    pub async fn discard_transcriptions_in(&self, dir: &Path) {
        let jobs = self.list_jobs(usize::MAX).await;
        let ids: Vec<String> = jobs.into_iter().filter(|j| j.kind == MediaKind::Transcription && Path::new(&j.prompt).starts_with(dir)).map(|j| j.id).collect();
        self.discard_jobs(&ids).await;
    }

    async fn wait_ended(&self, job_id: &str) {
        loop {
            let ended = self.ended.notified();
            tokio::pin!(ended);
            // Registered before the check, so an end in between is not missed.
            ended.as_mut().enable();
            if !self.cancels.lock().unwrap_or_else(|e| e.into_inner()).contains_key(job_id) {
                return;
            }
            ended.await;
        }
    }

    // ----------------------------------------------------------------- internals

    async fn publish(&self, job: &MediaJob) {
        let v = job_json(job);
        if let Err(e) = self.store.kv_set(&format!("{JOB_PREFIX}{}", job.id), &v).await {
            tracing::warn!("cannot persist media job {}: {e}", job.id);
        }
        self.events.emit(AgentEvent::Status { topic: "media_job".into(), payload: v });
    }

    async fn prune(&self) {
        let jobs = self.list_jobs(usize::MAX).await;
        for j in jobs.into_iter().skip(MAX_STORED_JOBS) {
            let _ = self.store.kv_delete(&format!("{JOB_PREFIX}{}", j.id)).await;
        }
        // Scratch left by failed attempts or by an app closed mid-job.
        let dir = self.out_dir.clone();
        if let Ok(n) = tokio::task::spawn_blocking(move || util::remove_stale_scratch(&dir, STALE_SCRATCH)).await {
            if n > 0 {
                tracing::info!("removed {n} stale media scratch entries");
            }
        }
    }

    fn semaphore(&self, provider: &str) -> Arc<Semaphore> {
        self.sems
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(provider.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(PER_PROVIDER_CONCURRENCY)))
            .clone()
    }

    async fn run_job(self: Arc<Self>, mut job: MediaJob, req: MediaRequest, provider: Arc<dyn MediaProvider>, day_dir: PathBuf, cancel: CancellationToken) {
        // Providers write into a per-job scratch folder; finished files are moved into the day folder and the scratch
        // folder (with whatever a failed, cancelled or timed-out attempt left behind) is removed afterwards.
        let scratch = day_dir.join(format!(".pmtmp-{}", job.id));
        // A panicking provider must not leave the job "running" (and registered) forever.
        let outcome = std::panic::AssertUnwindSafe(self.run_job_inner(&mut job, &req, provider, &day_dir, &scratch, &cancel))
            .catch_unwind()
            .await
            .unwrap_or_else(|_| Err(ProviderError::other("the media provider stopped unexpectedly")));
        if tokio::fs::metadata(&scratch).await.is_ok() {
            let _ = tokio::fs::remove_dir_all(&scratch).await;
        }
        match outcome {
            Ok(assets) => {
                job.status = MediaJobStatus::Succeeded;
                job.progress = Some(1.0);
                job.assets = assets;
                job.error = None;
            }
            Err(ProviderError::Cancelled) => {
                job.status = MediaJobStatus::Cancelled;
                job.error = None;
            }
            Err(e) => {
                job.status = MediaJobStatus::Failed;
                job.error = Some(safe_error(&e.to_string()));
            }
        }
        job.finished_at = Some(now_ms());
        // Persist the final state first: while the job is still registered as active, a concurrent `list_jobs`
        // shows its stored (running) state instead of reporting it as interrupted.
        self.publish(&job).await;
        self.cancels.lock().unwrap_or_else(|e| e.into_inner()).remove(&job.id);
        self.ended.notify_waiters();
    }

    async fn run_job_inner(&self, job: &mut MediaJob, req: &MediaRequest, provider: Arc<dyn MediaProvider>, day_dir: &Path, scratch: &Path, cancel: &CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        // Wait for a slot (max concurrent jobs per provider).
        let sem = self.semaphore(provider.id());
        let _permit = tokio::select! {
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            p = sem.acquire_owned() => p.map_err(|_| ProviderError::other("job queue closed"))?,
        };
        job.status = MediaJobStatus::Running;
        job.progress = Some(0.0);
        self.publish(job).await;

        let mut one = req.clone();
        one.models = vec![job.model.clone()];
        let kind = job.kind;
        let limit = attempt_limit(self.tuning.timeout.unwrap_or_else(|| timeout_for(kind)), kind, req.count);
        let started = tokio::time::Instant::now();
        let mut attempt = 0usize;
        let assets = loop {
            let fut = tokio::time::timeout(limit, provider.generate(&job.model.model, &one, scratch, cancel.clone()));
            tokio::pin!(fut);
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            let res = loop {
                tokio::select! {
                    r = &mut fut => break r,
                    // Stop at once even when a provider does not watch the token (dropping the call aborts its request).
                    _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                    _ = tick.tick() => {
                        let t = started.elapsed().as_secs_f32();
                        let p = 0.95 * (1.0 - (-t / expected_secs(kind)).exp());
                        if job.progress.map(|o| p - o > 0.02).unwrap_or(true) {
                            job.progress = Some(p);
                            self.publish(job).await;
                        }
                    }
                }
            };
            let err = match res {
                Err(_) => return Err(ProviderError::other(format!("timed out after {} min", (limit.as_secs() / 60).max(1)))),
                Ok(Ok(a)) => break a,
                Ok(Err(e)) => e,
            };
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            if !err.is_retryable() || attempt >= MAX_RETRIES.min(self.tuning.backoff.len()) {
                return Err(err);
            }
            let mut wait = self.tuning.backoff[attempt];
            if let ProviderError::RateLimited { retry_after_ms: Some(ms), .. } = &err {
                wait = wait.max(Duration::from_millis((*ms).min(30_000)));
            }
            attempt += 1;
            tracing::info!("media job {} retry {attempt} after {}", job.id, safe_error(&err.to_string()));
            tokio::select! {
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                _ = tokio::time::sleep(wait) => {}
            }
        };
        finalize_assets(assets, day_dir, &job.id).await
    }
}

/// Rename provider temp files to `<job_id>-<n>.<ext>` (n starts at 1).
pub async fn finalize_assets(assets: Vec<MediaAsset>, day_dir: &Path, job_id: &str) -> Result<Vec<MediaAsset>, ProviderError> {
    if assets.is_empty() {
        return Err(ProviderError::other("provider returned no output"));
    }
    let mut out = Vec::with_capacity(assets.len());
    for (i, mut a) in assets.into_iter().enumerate() {
        if !a.path.is_empty() {
            let src = PathBuf::from(&a.path);
            let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("bin").to_string();
            let name = format!("{job_id}-{}.{ext}", i + 1);
            let dst = day_dir.join(name);
            let is_scratch = src.file_name().and_then(|n| n.to_str()).map(util::is_scratch_name).unwrap_or(false);
            if src != dst {
                tokio::fs::create_dir_all(day_dir).await.map_err(|e| ProviderError::other(format!("cannot create output dir: {e}")))?;
                let moved = tokio::fs::rename(&src, &dst).await;
                if moved.is_err() {
                    tokio::fs::copy(&src, &dst).await.map_err(|e| ProviderError::other(format!("cannot save output: {e}")))?;
                    // Our own scratch file (`.pmtmp-*`) is removed once copied; a provider-owned file is kept.
                    if is_scratch {
                        let _ = tokio::fs::remove_file(&src).await;
                    }
                }
            }
            a.path = dst.to_string_lossy().into_owned();
        }
        out.push(a);
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod mockhttp;
#[cfg(test)]
mod tests;
