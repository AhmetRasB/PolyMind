//! Media Studio backend: image / video / speech / transcription / music generation
//! with multi-model fan-out (one request -> one job per selected model).
//!
//! Depends only on `pm-types`. Providers implement `pm_types::MediaProvider`.

pub mod lang;
pub mod oneshot;
pub mod providers;
pub mod util;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use futures::FutureExt as _;
use pm_types::*;
use tokio::sync::Semaphore;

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
    tuning: Tuning,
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

/// Validate a request; returns its kind. Pure, no I/O except checking the input file exists.
pub fn validate_request(req: &MediaRequest) -> PmResult<MediaKind> {
    let kind = req.kind.ok_or_else(|| PmError::Invalid("media kind is required".into()))?;
    if req.models.is_empty() {
        return Err(PmError::Invalid("select at least one model".into()));
    }
    if req.models.len() > MAX_MODELS {
        return Err(PmError::Invalid(format!("at most {MAX_MODELS} models per request")));
    }
    for (i, m) in req.models.iter().enumerate() {
        if req.models[..i].contains(m) {
            return Err(PmError::Invalid(format!("model {m} selected twice")));
        }
    }
    match kind {
        MediaKind::Transcription => {
            let p = req.input_path.as_deref().filter(|p| !p.trim().is_empty()).ok_or_else(|| PmError::Invalid("transcription needs an audio/video file".into()))?;
            if !Path::new(p).is_file() {
                return Err(PmError::Invalid(format!("input file not found: {p}")));
            }
        }
        _ => {
            if req.prompt.trim().is_empty() {
                return Err(PmError::Invalid(if kind == MediaKind::Speech { "text to speak is empty".into() } else { "prompt is empty".into() }));
            }
            if let Some(p) = req.input_path.as_deref().filter(|p| !p.trim().is_empty()) {
                if !Path::new(p).is_file() {
                    return Err(PmError::Invalid(format!("input file not found: {p}")));
                }
            }
        }
    }
    if req.prompt.chars().count() > 20_000 {
        return Err(PmError::Invalid("prompt is too long (max 20000 characters)".into()));
    }
    if let Some(c) = req.count {
        if c == 0 || c > 8 {
            return Err(PmError::Invalid("count must be between 1 and 8".into()));
        }
    }
    if let Some(d) = req.duration_secs {
        if !d.is_finite() || d <= 0.0 || d > 600.0 {
            return Err(PmError::Invalid("duration must be between 0 and 600 seconds".into()));
        }
    }
    if let Some(s) = req.size.as_deref() {
        if util::parse_size(s).is_none() {
            return Err(PmError::Invalid(format!("invalid size '{s}', expected WIDTHxHEIGHT")));
        }
    }
    Ok(kind)
}

impl MediaHub {
    pub fn new(store: Arc<dyn Store>, secrets: Arc<dyn SecretStore>, out_dir: PathBuf, events: EventSink) -> Arc<Self> {
        Self::build(store, secrets, out_dir, events, Tuning { backoff: vec![Duration::from_secs(2), Duration::from_secs(6)], timeout: None })
    }

    fn build(store: Arc<dyn Store>, secrets: Arc<dyn SecretStore>, out_dir: PathBuf, events: EventSink, tuning: Tuning) -> Arc<Self> {
        let hub = Arc::new(Self {
            store,
            secrets: secrets.clone(),
            out_dir,
            events,
            providers: RwLock::new(vec![]),
            sems: Mutex::new(HashMap::new()),
            cancels: Mutex::new(HashMap::new()),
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
            if key_info(&id).is_some() {
                for m in &mut ms {
                    m.needs_key = missing;
                }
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
        let kind = validate_request(&req)?;
        let mut targets = vec![];
        for m in &req.models {
            let p = self.provider(&m.provider).ok_or_else(|| PmError::Invalid(format!("unknown media provider '{}'", m.provider)))?;
            let known = tokio::time::timeout(Duration::from_secs(5), p.models()).await.unwrap_or_default();
            if let Some(info) = known.iter().find(|i| i.model == *m) {
                if info.kind != kind {
                    return Err(PmError::Invalid(format!("{m} is a {:?} model, request is {:?}", info.kind, kind)));
                }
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

    // ----------------------------------------------------------------- internals

    async fn publish(&self, job: &MediaJob) {
        let v = serde_json::to_value(job).unwrap_or(serde_json::Value::Null);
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
                job.error = Some(e.to_string());
            }
        }
        job.finished_at = Some(now_ms());
        // Persist the final state first: while the job is still registered as active, a concurrent `list_jobs`
        // shows its stored (running) state instead of reporting it as interrupted.
        self.publish(&job).await;
        self.cancels.lock().unwrap_or_else(|e| e.into_inner()).remove(&job.id);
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
        let limit = self.tuning.timeout.unwrap_or_else(|| timeout_for(kind));
        let started = std::time::Instant::now();
        let mut attempt = 0usize;
        let assets = loop {
            let fut = tokio::time::timeout(limit.saturating_sub(started.elapsed()), provider.generate(&job.model.model, &one, scratch, cancel.clone()));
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
            tracing::info!("media job {} retry {attempt} after {err}", job.id);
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
