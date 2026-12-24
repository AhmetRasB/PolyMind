use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

#[derive(Default)]
struct MemStore(Mutex<std::collections::BTreeMap<String, serde_json::Value>>);

macro_rules! unused {
    () => {
        Err(PmError::other("unused in tests"))
    };
}

#[async_trait::async_trait]
impl Store for MemStore {
    async fn list_projects(&self) -> PmResult<Vec<Project>> { unused!() }
    async fn upsert_project(&self, _: &Project) -> PmResult<()> { unused!() }
    async fn delete_project(&self, _: &str) -> PmResult<()> { unused!() }
    async fn list_sessions(&self, _: Option<&str>, _: bool) -> PmResult<Vec<SessionMeta>> { unused!() }
    async fn get_session(&self, _: &str) -> PmResult<Option<SessionMeta>> { unused!() }
    async fn upsert_session(&self, _: &SessionMeta) -> PmResult<()> { unused!() }
    async fn delete_session(&self, _: &str) -> PmResult<()> { unused!() }
    async fn child_sessions(&self, _: &str) -> PmResult<Vec<SessionMeta>> { unused!() }
    async fn list_messages(&self, _: &str) -> PmResult<Vec<Message>> { unused!() }
    async fn append_message(&self, _: &str, _: &Message) -> PmResult<()> { unused!() }
    async fn update_message(&self, _: &str, _: &Message) -> PmResult<()> { unused!() }
    async fn truncate_after(&self, _: &str, _: &str) -> PmResult<()> { unused!() }
    async fn search_messages(&self, _: &str, _: usize) -> PmResult<Vec<(SessionMeta, Message)>> { unused!() }
    async fn list_agents(&self) -> PmResult<Vec<AgentProfile>> { unused!() }
    async fn upsert_agent(&self, _: &AgentProfile) -> PmResult<()> { unused!() }
    async fn delete_agent(&self, _: &str) -> PmResult<()> { unused!() }
    async fn list_checkpoints(&self, _: &str) -> PmResult<Vec<Checkpoint>> { unused!() }
    async fn add_checkpoint(&self, _: &Checkpoint) -> PmResult<()> { unused!() }
    async fn record_usage(&self, _: &UsageRecord) -> PmResult<()> { unused!() }
    async fn usage_summary(&self, _: &UsageQuery) -> PmResult<UsageSummary> { unused!() }
    async fn recent_usage(&self, _: usize) -> PmResult<Vec<UsageRecord>> { unused!() }
    async fn kv_get(&self, k: &str) -> PmResult<Option<serde_json::Value>> {
        Ok(self.0.lock().unwrap().get(k).cloned())
    }
    async fn kv_set(&self, k: &str, v: &serde_json::Value) -> PmResult<()> {
        self.0.lock().unwrap().insert(k.into(), v.clone());
        Ok(())
    }
    async fn kv_delete(&self, k: &str) -> PmResult<()> {
        self.0.lock().unwrap().remove(k);
        Ok(())
    }
    async fn kv_list(&self, p: &str) -> PmResult<Vec<(String, serde_json::Value)>> {
        Ok(self.0.lock().unwrap().iter().filter(|(k, _)| k.starts_with(p)).map(|(k, v)| (k.clone(), v.clone())).collect())
    }
}

#[derive(Default)]
struct Secrets(Mutex<HashMap<String, String>>);

#[async_trait::async_trait]
impl SecretStore for Secrets {
    async fn get(&self, p: &str, l: &str) -> Option<String> {
        self.0.lock().unwrap().get(&format!("{p}/{l}")).cloned()
    }
    async fn set(&self, p: &str, l: &str, s: &str) -> Result<(), String> {
        self.0.lock().unwrap().insert(format!("{p}/{l}"), s.into());
        Ok(())
    }
    async fn delete(&self, p: &str, l: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(&format!("{p}/{l}"));
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Ok,
    Fail,
    Hang,
    RateLimitOnce,
    Slow,
    /// Writes one file, then fails (a partial result).
    PartialFail,
    /// Ignores the cancellation token and takes long.
    Deaf,
    Panic,
    /// First call is rate limited (retry after 30 s), then each picture takes this many seconds, one after another.
    SlowEachAfterRateLimit(u64),
}

struct Fake {
    id: &'static str,
    mode: Mode,
    calls: AtomicUsize,
    running: AtomicUsize,
    peak: AtomicUsize,
}

impl Fake {
    fn new(id: &'static str, mode: Mode) -> Arc<Self> {
        Arc::new(Self { id, mode, calls: 0.into(), running: 0.into(), peak: 0.into() })
    }
}

#[async_trait::async_trait]
impl MediaProvider for Fake {
    fn id(&self) -> &str {
        self.id
    }
    async fn models(&self) -> Vec<MediaModelInfo> {
        vec![util::model_info(self.id, "m1", MediaKind::Image, "Fake", true).done(), util::model_info(self.id, "voice", MediaKind::Speech, "FakeTTS", true).done()]
    }
    async fn generate(&self, _m: &str, r: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        let res = match self.mode {
            Mode::Fail => Err(ProviderError::bad_request("nope")),
            Mode::Hang => {
                cancel.cancelled().await;
                Err(ProviderError::Cancelled)
            }
            Mode::RateLimitOnce if n == 0 => Err(ProviderError::RateLimited { retry_after_ms: None, message: "slow down".into() }),
            Mode::Slow => {
                tokio::time::sleep(Duration::from_millis(150)).await;
                util::save_bytes(out_dir, vec![0x89, b'P', b'N', b'G', 1, 2, 3], "png").await.map(|a| vec![a])
            }
            Mode::PartialFail => {
                util::save_bytes(out_dir, vec![0x89, b'P', b'N', b'G', 1], "png").await?;
                Err(ProviderError::bad_request("second image failed"))
            }
            Mode::Deaf => {
                util::save_bytes(out_dir, vec![0x89, b'P', b'N', b'G', 1], "png").await?;
                tokio::time::sleep(Duration::from_secs(30)).await;
                Err(ProviderError::other("too late"))
            }
            Mode::Panic => panic!("provider bug"),
            Mode::SlowEachAfterRateLimit(_) if n == 0 => Err(ProviderError::RateLimited { retry_after_ms: Some(30_000), message: "slow down".into() }),
            Mode::SlowEachAfterRateLimit(secs) => {
                let mut out = vec![];
                for _ in 0..util::count(r) {
                    tokio::time::sleep(Duration::from_secs(secs)).await;
                    out.push(util::save_bytes(out_dir, vec![0x89, b'P', b'N', b'G', 1, 2, 3], "png").await?);
                }
                Ok(out)
            }
            _ => {
                let a = util::save_bytes(out_dir, vec![0x89, b'P', b'N', b'G', 1, 2, 3], "png").await?;
                let b = util::save_bytes(out_dir, b"hello".to_vec(), "txt").await?;
                Ok(vec![a, b])
            }
        };
        self.running.fetch_sub(1, Ordering::SeqCst);
        res
    }
}

fn hub_with(p: Arc<Fake>, dir: &Path, timeout: Option<Duration>) -> (Arc<MediaHub>, Arc<Mutex<Vec<MediaJob>>>) {
    let seen: Arc<Mutex<Vec<MediaJob>>> = Arc::default();
    let s2 = seen.clone();
    let events = EventSink::new(move |e| {
        if let AgentEvent::Status { topic, payload } = e {
            if topic == "media_job" {
                s2.lock().unwrap().push(serde_json::from_value(payload).unwrap());
            }
        }
    });
    let hub = MediaHub::build(
        Arc::new(MemStore::default()),
        Arc::new(Secrets::default()),
        dir.to_path_buf(),
        events,
        Tuning { backoff: vec![Duration::from_millis(10), Duration::from_millis(10)], timeout },
    );
    hub.register(p);
    (hub, seen)
}

fn req(models: &[&str]) -> MediaRequest {
    MediaRequest {
        kind: Some(MediaKind::Image),
        prompt: "a cat".into(),
        models: models.iter().map(|m| m.parse().unwrap()).collect(),
        ..Default::default()
    }
}

async fn wait_done(hub: &Arc<MediaHub>, n: usize) -> Vec<MediaJob> {
    for _ in 0..400 {
        let js = hub.list_jobs(50).await;
        if js.len() >= n && js.iter().all(|j| !matches!(j.status, MediaJobStatus::Queued | MediaJobStatus::Running)) {
            return js;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("jobs did not finish");
}

#[test]
fn validation() {
    let mut r = req(&["a/m1"]);
    assert!(validate_request(&r).is_ok());
    r.prompt = "  ".into();
    assert!(validate_request(&r).is_err());
    let mut r = req(&["a/m1"]);
    r.models.clear();
    assert!(validate_request(&r).is_err());
    let mut r = req(&["a/m1", "a/m1"]);
    assert!(validate_request(&r).is_err());
    r = req(&["a/m1"]);
    r.kind = None;
    assert!(validate_request(&r).is_err());
    r = req(&["a/m1"]);
    r.size = Some("big".into());
    assert!(validate_request(&r).is_err());
    r = req(&["a/m1"]);
    r.count = Some(99);
    assert!(validate_request(&r).is_err());
    let mut t = req(&["a/m1"]);
    t.kind = Some(MediaKind::Transcription);
    t.input_path = Some("/definitely/not/here.wav".into());
    assert!(validate_request(&t).is_err());
    t.input_path = None;
    assert!(validate_request(&t).is_err());
}

#[tokio::test]
async fn lifecycle_and_naming() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, seen) = hub_with(Fake::new("fake", Mode::Ok), dir.path(), None);
    let jobs = hub.generate(req(&["fake/m1"])).await.unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].status, MediaJobStatus::Queued);
    let done = wait_done(&hub, 1).await;
    let j = &done[0];
    assert_eq!(j.status, MediaJobStatus::Succeeded);
    assert_eq!(j.assets.len(), 2);
    let day = util::local_date_dir_name(now_ms());
    let p0 = PathBuf::from(&j.assets[0].path);
    assert_eq!(p0.file_name().unwrap().to_string_lossy(), format!("{}-1.png", j.id));
    assert_eq!(PathBuf::from(&j.assets[1].path).file_name().unwrap().to_string_lossy(), format!("{}-2.txt", j.id));
    assert!(p0.is_file());
    assert!(p0.parent().unwrap().ends_with(&day));
    assert_eq!(j.assets[0].mime, "image/png");
    let evs = seen.lock().unwrap();
    assert!(evs.iter().any(|e| e.status == MediaJobStatus::Queued));
    assert!(evs.iter().any(|e| e.status == MediaJobStatus::Running));
    assert!(evs.iter().any(|e| e.status == MediaJobStatus::Succeeded));
}

#[tokio::test]
async fn fan_out_and_failure_isolated() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("a", Mode::Ok), dir.path(), None);
    hub.register(Fake::new("b", Mode::Fail));
    let jobs = hub.generate(req(&["a/m1", "b/m1"])).await.unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].batch_id, jobs[1].batch_id);
    let done = wait_done(&hub, 1).await;
    assert_eq!(done.iter().filter(|j| j.status == MediaJobStatus::Succeeded).count(), 1);
    let f = done.iter().find(|j| j.status == MediaJobStatus::Failed).unwrap();
    assert_eq!(f.error.as_deref(), Some("bad request: the provider refused the request"), "the kind of failure, not the provider's words");
    // a job stored by an older version is told the same way
    let mut old = serde_json::to_value(f).unwrap();
    old["error"] = "rate limited: org 123 is over its limit".into();
    hub.store.kv_set(&format!("{JOB_PREFIX}{}", f.id), &old).await.unwrap();
    let again = hub.list_jobs(10).await;
    assert_eq!(again.iter().find(|j| j.id == f.id).unwrap().error.as_deref(), Some("rate limited: too many requests right now"));
}

#[tokio::test]
async fn unknown_provider_and_wrong_kind() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("a", Mode::Ok), dir.path(), None);
    assert!(hub.generate(req(&["zzz/m"])).await.is_err());
    // "voice" is a speech model
    assert!(hub.generate(req(&["a/voice"])).await.is_err());
    assert!(hub.list_jobs(10).await.is_empty());
}

#[tokio::test]
async fn cancel_running() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("a", Mode::Hang), dir.path(), None);
    let jobs = hub.generate(req(&["a/m1"])).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    hub.cancel(&jobs[0].id);
    let done = wait_done(&hub, 1).await;
    assert_eq!(done[0].status, MediaJobStatus::Cancelled);
}

#[tokio::test]
async fn timeout_fails_job() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("a", Mode::Hang), dir.path(), Some(Duration::from_millis(100)));
    hub.generate(req(&["a/m1"])).await.unwrap();
    let done = wait_done(&hub, 1).await;
    assert_eq!(done[0].status, MediaJobStatus::Failed);
    assert!(done[0].error.as_deref().unwrap().contains("timed out"));
}

/// Waits on the paused test clock (it moves forward by itself while every task is idle).
async fn wait_done_virtual(hub: &Arc<MediaHub>) -> MediaJob {
    for _ in 0..20_000 {
        let js = hub.list_jobs(5).await;
        if let Some(j) = js.into_iter().find(|j| !matches!(j.status, MediaJobStatus::Queued | MediaJobStatus::Running)) {
            return j;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    panic!("job did not finish");
}

/// S1-45: 4 pictures at 100 s each (400 s) after a 30 s rate-limit wait finish; the image limit is per attempt and
/// grows with the count, and the wait between attempts is not counted.
#[tokio::test(start_paused = true)]
async fn slow_provider_with_count_4_outlives_the_3_minute_limit() {
    let dir = tempfile::tempdir().unwrap();
    let p = Fake::new("a", Mode::SlowEachAfterRateLimit(100));
    let (hub, _) = hub_with(p.clone(), dir.path(), None);
    let mut r = req(&["a/m1"]);
    r.count = Some(4);
    hub.generate(r).await.unwrap();
    let job = wait_done_virtual(&hub).await;
    assert_eq!(job.status, MediaJobStatus::Succeeded, "{:?}", job.error);
    assert_eq!(job.assets.len(), 4);
    assert_eq!(p.calls.load(Ordering::SeqCst), 2);

    // one picture: 170 s after the 30 s wait still fits the 180 s limit (the wait does not eat into it)
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("a", Mode::SlowEachAfterRateLimit(170)), dir.path(), None);
    hub.generate(req(&["a/m1"])).await.unwrap();
    let job = wait_done_virtual(&hub).await;
    assert_eq!(job.status, MediaJobStatus::Succeeded, "{:?}", job.error);
}

/// S1-46: a silent WAV is refused with `no_speech` before any job starts (nothing is uploaded).
#[tokio::test]
async fn silent_wav_is_refused_before_upload() {
    let dir = tempfile::tempdir().unwrap();
    let p = Fake::new("a", Mode::Ok);
    let (hub, _) = hub_with(p.clone(), dir.path(), None);
    let mut data = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    data.extend_from_slice(&16u32.to_le_bytes());
    for x in [1u16, 1] {
        data.extend_from_slice(&x.to_le_bytes());
    }
    data.extend_from_slice(&16_000u32.to_le_bytes());
    data.extend_from_slice(&32_000u32.to_le_bytes());
    data.extend_from_slice(&2u16.to_le_bytes());
    data.extend_from_slice(&16u16.to_le_bytes());
    data.extend_from_slice(b"data");
    data.extend_from_slice(&64_000u32.to_le_bytes());
    data.extend(std::iter::repeat_n(0u8, 64_000));
    let wav = dir.path().join("silent.wav");
    std::fs::write(&wav, &data).unwrap();
    let r = MediaRequest { kind: Some(MediaKind::Transcription), models: vec!["a/m1".parse().unwrap()], input_path: Some(wav.to_string_lossy().into_owned()), ..Default::default() };
    let e = check_request(&r).unwrap_err();
    assert_eq!(e.code, "no_speech");
    assert!(matches!(hub.generate_checked(r).await, Err(GenerateError::Invalid(InvalidRequest { code: "no_speech", .. }))));
    assert_eq!(p.calls.load(Ordering::SeqCst), 0);
    assert!(hub.list_jobs(5).await.is_empty());
}

#[test]
fn attempt_limit_grows_with_image_count_only() {
    let base = timeout_for(MediaKind::Image);
    assert_eq!(attempt_limit(base, MediaKind::Image, None), base);
    assert_eq!(attempt_limit(base, MediaKind::Image, Some(4)), base * 4);
    assert_eq!(attempt_limit(base, MediaKind::Image, Some(50)), base * 8);
    let speech = timeout_for(MediaKind::Speech);
    assert_eq!(attempt_limit(speech, MediaKind::Speech, Some(4)), speech);
}

#[tokio::test]
async fn retries_rate_limit() {
    let dir = tempfile::tempdir().unwrap();
    let p = Fake::new("a", Mode::RateLimitOnce);
    let (hub, _) = hub_with(p.clone(), dir.path(), None);
    hub.generate(req(&["a/m1"])).await.unwrap();
    let done = wait_done(&hub, 1).await;
    assert_eq!(done[0].status, MediaJobStatus::Succeeded);
    assert_eq!(p.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn provider_concurrency_limit() {
    let dir = tempfile::tempdir().unwrap();
    let p = Fake::new("a", Mode::Slow);
    let (hub, _) = hub_with(p.clone(), dir.path(), None);
    let mut r = req(&["a/m1"]);
    for _ in 0..5 {
        hub.generate(r.clone()).await.unwrap();
    }
    r.prompt = "x".into();
    wait_done(&hub, 5).await;
    assert!(p.peak.load(Ordering::SeqCst) <= 2);
    assert_eq!(p.calls.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn needs_key_from_secret_store() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(Secrets::default());
    let hub = MediaHub::new(Arc::new(MemStore::default()), secrets.clone(), dir.path().into(), EventSink::noop());
    let find = |ms: &[MediaModelInfo], p: &str| ms.iter().find(|m| m.model.provider == p).map(|m| m.needs_key);
    let ms = hub.list_models().await;
    assert_eq!(find(&ms, "pollinations"), Some(false));
    assert_eq!(find(&ms, "fal"), Some(true));
    secrets.set("fal", "default", "k").await.unwrap();
    assert_eq!(find(&hub.list_models().await, "fal"), Some(false));
    // cloudflare needs the account id as well
    secrets.set("cloudflare", "default", "tok").await.unwrap();
    assert_eq!(find(&hub.list_models().await, "cloudflare"), Some(true));
    secrets.set("cloudflare", "account_id", "acc").await.unwrap();
    assert_eq!(find(&hub.list_models().await, "cloudflare"), Some(false));
    // free + usable models are listed first
    assert!(!hub.list_models().await[0].needs_key);
}

#[tokio::test]
async fn missing_key_error_message() {
    let dir = tempfile::tempdir().unwrap();
    let hub = MediaHub::new(Arc::new(MemStore::default()), Arc::new(Secrets::default()), dir.path().into(), EventSink::noop());
    // ensure env does not satisfy it
    if std::env::var("FAL_KEY").is_ok() {
        return;
    }
    hub.generate(req(&["fal/fal-ai/flux/schnell"])).await.unwrap();
    let done = wait_done(&hub, 1).await;
    assert_eq!(done[0].status, MediaJobStatus::Failed);
    let e = done[0].error.as_deref().unwrap();
    assert!(e.contains("needs API key for fal.ai") && e.contains("https://fal.ai"), "{e}");
}

#[test]
fn civil_dates() {
    assert_eq!(util::date_dir_name(0), "1970-01-01");
    assert_eq!(util::date_dir_name(1_798_761_600_000), "2027-01-01");
    assert_eq!(util::civil(1_798_761_600_000).6, 5);
}

#[tokio::test]
async fn empty_transcript_is_text_not_error() {
    let dir = tempfile::tempdir().unwrap();
    let a = util::save_transcript(dir.path(), "  \n".into()).await.unwrap();
    assert_eq!(a.text.as_deref(), Some(""));
    assert!(a.path.is_empty());
    // the hub accepts such a text-only asset as a finished job
    let out = finalize_assets(vec![a], dir.path(), "job").await.unwrap();
    assert_eq!(out[0].text.as_deref(), Some(""));
    let b = util::save_transcript(dir.path(), "Merhaba".into()).await.unwrap();
    assert_eq!(b.text.as_deref(), Some("Merhaba"));
    assert!(PathBuf::from(&b.path).is_file());
}

#[test]
fn base64_with_line_breaks() {
    assert_eq!(util::b64_decode("aGVs\r\nbG8=\n").unwrap(), b"hello");
    assert_eq!(util::b64_decode("data:image/png;base64,aGVs bG8=").unwrap(), b"hello");
}

#[tokio::test]
async fn finalize_moves_scratch_files_and_names_them() {
    let dir = tempfile::tempdir().unwrap();
    let a = util::save_bytes(dir.path(), vec![0x89, b'P', b'N', b'G', 0], "png").await.unwrap();
    let src = PathBuf::from(&a.path);
    let day = dir.path().join("day");
    let out = finalize_assets(vec![a], &day, "j1").await.unwrap();
    assert_eq!(PathBuf::from(&out[0].path), day.join("j1-1.png"));
    assert!(!src.exists(), "scratch file must not be left behind");
    assert!(finalize_assets(vec![], &day, "j2").await.is_err());
}

#[tokio::test]
async fn running_job_is_never_reported_interrupted() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("a", Mode::Slow), dir.path(), None);
    hub.generate(req(&["a/m1"])).await.unwrap();
    for _ in 0..20 {
        for j in hub.list_jobs(10).await {
            assert!(j.error.as_deref().map(|e| !e.contains("interrupted")).unwrap_or(true), "{j:?}");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    wait_done(&hub, 1).await;
}

/// Day folder entries that are scratch (`.pmtmp-*`).
fn scratch_left(dir: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    for day in std::fs::read_dir(dir).unwrap().flatten() {
        if day.path().is_dir() {
            for e in std::fs::read_dir(day.path()).unwrap().flatten() {
                if e.file_name().to_string_lossy().starts_with(".pmtmp-") {
                    v.push(e.path());
                }
            }
        }
    }
    v
}

#[tokio::test]
async fn partial_failure_leaves_no_scratch_files() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("a", Mode::PartialFail), dir.path(), None);
    hub.register(Fake::new("b", Mode::Ok));
    hub.generate(req(&["a/m1", "b/m1"])).await.unwrap();
    let done = wait_done(&hub, 2).await;
    assert!(done.iter().any(|j| j.status == MediaJobStatus::Failed));
    let ok = done.iter().find(|j| j.status == MediaJobStatus::Succeeded).unwrap();
    assert!(ok.assets.iter().all(|a| PathBuf::from(&a.path).is_file()));
    assert!(scratch_left(dir.path()).is_empty(), "{:?}", scratch_left(dir.path()));
}

#[tokio::test]
async fn cancel_stops_a_provider_that_ignores_the_token() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("a", Mode::Deaf), dir.path(), None);
    let jobs = hub.generate(req(&["a/m1"])).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let t = std::time::Instant::now();
    hub.cancel(&jobs[0].id);
    let done = wait_done(&hub, 1).await;
    assert_eq!(done[0].status, MediaJobStatus::Cancelled);
    assert!(t.elapsed() < Duration::from_secs(5));
    assert!(scratch_left(dir.path()).is_empty());
}

#[tokio::test]
async fn panicking_provider_fails_the_job_instead_of_hanging() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("a", Mode::Panic), dir.path(), None);
    hub.generate(req(&["a/m1"])).await.unwrap();
    let done = wait_done(&hub, 1).await;
    assert_eq!(done[0].status, MediaJobStatus::Failed);
    assert!(done[0].error.as_deref().unwrap().contains("stopped unexpectedly"));
    assert!(hub.cancels.lock().unwrap().is_empty(), "job must be unregistered");
}

#[tokio::test]
async fn stale_scratch_is_swept_and_fresh_or_real_files_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let day = dir.path().join("2026-12-21");
    std::fs::create_dir_all(day.join(".pmtmp-job1")).unwrap();
    std::fs::write(day.join(".pmtmp-job1").join("x.png"), b"x").unwrap();
    std::fs::write(day.join(".pmtmp-abc.png"), b"x").unwrap();
    std::fs::write(day.join("job-1.png"), b"x").unwrap();
    std::fs::create_dir_all(day.join("deeper")).unwrap();
    std::fs::write(day.join("deeper").join(".pmtmp-keep.png"), b"x").unwrap();
    assert_eq!(util::remove_stale_scratch(dir.path(), Duration::from_secs(3600)), 0);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(util::remove_stale_scratch(dir.path(), Duration::ZERO), 2);
    assert!(!day.join(".pmtmp-job1").exists() && !day.join(".pmtmp-abc.png").exists());
    assert!(day.join("job-1.png").is_file());
    assert!(day.join("deeper").join(".pmtmp-keep.png").is_file(), "only the day folders are swept");
    assert_eq!(util::remove_stale_scratch(&dir.path().join("missing"), Duration::ZERO), 0);
}

#[test]
fn local_day_folder_uses_the_local_calendar_date() {
    let now = now_ms();
    let name = util::local_date_dir_name(now);
    assert_eq!(name.len(), 10);
    let expect = chrono::Local::now().format("%Y-%m-%d").to_string();
    assert!(name == expect || util::local_date_dir_name(now_ms()) == expect, "{name} vs {expect}");
}

#[test]
fn request_helpers() {
    let mut r = req(&["a/m1"]);
    assert_eq!(util::input_path(&r), None);
    r.input_path = Some("   ".into());
    assert_eq!(util::input_path(&r), None, "a blank path is no input file");
    r.input_path = Some(" /x/y.png ".into());
    assert_eq!(util::input_path(&r), Some("/x/y.png"));
    for (l, want) in [(None, None), (Some(""), None), (Some("auto"), None), (Some("AUTO"), None), (Some("tr-TR"), Some("tr")), (Some("EN_us"), Some("en"))] {
        r.language = l.map(String::from);
        assert_eq!(util::lang_hint(&r).as_deref(), want, "{l:?}");
    }
    assert_eq!(util::audio_ext_from_name("clip.M4A"), "m4a");
    assert_eq!(util::audio_ext_from_name("clip"), "wav");
    assert_eq!(util::audio_ext_from_name("audio"), "wav");
    assert_eq!(util::audio_ext_from_name("a.longextension"), "wav");
}

#[test]
fn status_mapping() {
    assert!(util::map_status(408, None, "").is_retryable());
    assert!(matches!(util::map_status(414, None, "URI too long"), ProviderError::BadRequest { .. }));
    assert!(matches!(util::map_status(402, None, r#"{"error":{"message":"Free limit reached"}}"#), ProviderError::RateLimited { .. }));
    assert!(matches!(util::map_status(402, None, "no balance"), ProviderError::QuotaExhausted { .. }));
}

#[test]
fn jpeg_size_skips_fill_bytes_and_standalone_markers() {
    // SOI, fill byte, RST0, APP0 (len 4), SOF0 with 16x8
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xFF, 0xD0, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
    b.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x08, 0x00, 0x10, 0x03, 0, 0, 0, 0, 0, 0]);
    assert_eq!(util::image_dimensions(&b), Some((16, 8)));
}

#[tokio::test]
async fn oversized_and_blank_inputs_are_rejected_before_reading() {
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("huge.wav");
    std::fs::File::create(&big).unwrap().set_len(util::MAX_INPUT_BYTES + 1).unwrap();
    let mut r = req(&["a/m1"]);
    r.input_path = Some(big.to_string_lossy().into());
    let e = util::read_input(&r).await.unwrap_err();
    assert!(e.to_string().contains("too large"), "{e}");
    r.input_path = Some(" ".into());
    assert!(util::read_input(&r).await.unwrap_err().to_string().contains("input file is required"));
}

#[tokio::test]
async fn runway_with_a_blank_input_path_asks_for_an_image() {
    let secrets = Arc::new(Secrets::default());
    secrets.set("runway", "default", "k").await.unwrap();
    let p = providers::queue::Runway::new(secrets);
    let mut r = req(&["runway/gen4_turbo"]);
    r.kind = Some(MediaKind::Video);
    r.input_path = Some("".into());
    let dir = tempfile::tempdir().unwrap();
    let e = p.generate("gen4_turbo", &r, dir.path(), CancellationToken::new()).await.unwrap_err();
    assert!(e.to_string().contains("need an input image"), "{e}");
}

#[tokio::test]
async fn transcription_language_auto_is_left_out_and_regions_are_trimmed() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("a.wav");
    std::fs::write(&input, util::pcm_to_wav(&[0u8; 64], 16000)).unwrap();
    let secrets = Arc::new(Secrets::default());
    secrets.set("groq", "default", "k").await.unwrap();
    for (lang, want) in [("auto", None), ("tr-TR", Some("tr"))] {
        let (base, seen) = mockhttp::serve(vec![mockhttp::Canned::json(serde_json::json!({ "text": "Merhaba" }))]).await;
        let p = providers::oai::OaiProvider::new(providers::oai::Flavor::Groq, secrets.clone()).with_base(&base);
        let r = MediaRequest { kind: Some(MediaKind::Transcription), input_path: Some(input.to_string_lossy().into()), language: Some(lang.into()), ..Default::default() };
        let out = p.generate("whisper-large-v3", &r, dir.path(), CancellationToken::new()).await.unwrap();
        assert_eq!(out[0].text.as_deref(), Some("Merhaba"));
        let body = String::from_utf8_lossy(&seen.lock().unwrap()[0].body).to_string();
        match want {
            None => assert!(!body.contains("name=\"language\""), "{body}"),
            Some(w) => assert!(body.contains(&format!("name=\"language\"\r\n\r\n{w}\r\n")), "{body}"),
        }
    }
}

#[tokio::test]
async fn built_in_models_carry_no_pricing_text() {
    let words = ["free", "paid", "price", "credit", "plan", "cheap", "pay per"];
    for p in providers::builtin(Arc::new(Secrets::default())) {
        for m in tokio::time::timeout(Duration::from_secs(5), p.models()).await.unwrap_or_default() {
            assert!(m.price_hint.is_none(), "{}", m.model);
            let text = format!("{} {}", m.display_name, m.description.unwrap_or_default()).to_lowercase();
            assert!(!words.iter().any(|w| text.contains(w)), "{}: {text}", m.model);
        }
    }
    for k in [MediaKind::Transcription, MediaKind::Speech] {
        for m in ["gemini/gemini-transcribe-1", "groq/whisper-large-v3", "gemini/gemini-3.8-flash-tts", "local/whisper.cpp"] {
            if let Some(r) = lang::turkish_reason(k, m) {
                assert!(!r.to_lowercase().contains("free"), "{r}");
            }
        }
    }
}

/// Live smoke test (network). Run with `cargo test -p pm-media -- --ignored --nocapture`.
#[tokio::test]
#[ignore]
async fn live_pollinations() {
    let dir = tempfile::tempdir().unwrap();
    let hub = MediaHub::new(Arc::new(MemStore::default()), Arc::new(Secrets::default()), dir.path().into(), EventSink::noop());
    let mut r = req(&["pollinations/flux"]);
    r.size = Some("256x256".into());
    
    hub.generate(r).await.unwrap();
    for j in wait_done(&hub, 1).await {
        println!("{:?} {:?} {:?} {:?}", j.model, j.status, j.error, j.assets);
        assert_eq!(j.status, MediaJobStatus::Succeeded);
    }
}

#[test]
fn input_file_reasons_are_coded() {
    let dir = tempfile::tempdir().unwrap();
    let audio = dir.path().join("kayıt.m4a");
    std::fs::write(&audio, b"x").unwrap();
    let text = dir.path().join("notes.txt");
    std::fs::write(&text, b"x").unwrap();
    let mut t = req(&["a/m1"]);
    t.kind = Some(MediaKind::Transcription);
    t.input_path = Some(audio.to_string_lossy().into_owned());
    assert!(check_request(&t).is_ok());
    t.input_path = Some(dir.path().to_string_lossy().into_owned());
    assert_eq!(check_request(&t).unwrap_err().code, "input_is_folder");
    t.input_path = Some(text.to_string_lossy().into_owned());
    let e = check_request(&t).unwrap_err();
    assert_eq!((e.code, e.message.as_str()), ("input_not_audio", "not an audio or video file: notes.txt"), "the folder is not told");
    t.input_path = Some(dir.path().join("gone.wav").to_string_lossy().into_owned());
    assert_eq!(check_request(&t).unwrap_err().code, "input_not_found");
    let mut long = req(&["a/m1"]);
    long.prompt = "x".repeat(MAX_PROMPT_CHARS + 1);
    assert_eq!(check_request(&long).unwrap_err().code, "prompt_too_long");
}

#[test]
fn home_folder_is_expanded() {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    let Some(home) = home else { return };
    let got = expand_home("~/Downloads/a.m4a");
    assert_eq!(PathBuf::from(got), PathBuf::from(&home).join("Downloads/a.m4a"));
    assert_eq!(PathBuf::from(expand_home("~")), PathBuf::from(&home));
    assert_eq!(expand_home(" /tmp/x.wav "), "/tmp/x.wav");
    assert_eq!(expand_home("~other/x"), "~other/x");
}

#[tokio::test]
async fn unknown_model_of_a_known_provider_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("fake", Mode::Ok), dir.path(), None);
    match hub.generate_checked(req(&["fake/doesnotexist"])).await {
        Err(GenerateError::Invalid(e)) => assert_eq!(e.code, "unknown_model"),
        other => panic!("expected unknown_model, got {other:?}"),
    }
    match hub.generate_checked(req(&["fake/voice"])).await {
        Err(GenerateError::Invalid(e)) => assert_eq!(e.code, "wrong_kind"),
        other => panic!("expected wrong_kind, got {other:?}"),
    }
}

/// A key added on the Accounts page is stored under its own label (`key-1`), not "default": media must find it.
#[tokio::test]
async fn keys_added_in_accounts_unlock_media_models() {
    let store: Arc<dyn Store> = Arc::new(MemStore::default());
    let inner: Arc<dyn SecretStore> = Arc::new(Secrets::default());
    let view: Arc<dyn SecretStore> = Arc::new(util::AccountSecrets::new(inner.clone(), store.clone()));
    assert!(!util::has_credentials(&view, "fal").await || std::env::var("FAL_KEY").is_ok());
    inner.set("fal", "key-2", "second").await.unwrap();
    inner.set("fal", "key-1", "first").await.unwrap();
    inner.set("fal", "off", "disabled").await.unwrap();
    let info = |label: &str, priority: i32, enabled: bool| {
        serde_json::json!({ "providerId": "fal", "label": label, "masked": "x", "priority": priority, "enabled": enabled })
    };
    store
        .kv_set(&format!("{}fal", util::ACCOUNT_KEYS_PREFIX), &serde_json::json!([info("off", -1, false), info("key-2", 1, true), info("key-1", 0, true)]))
        .await
        .unwrap();
    assert_eq!(view.get("fal", "default").await.as_deref(), Some("first"));
    assert!(util::has_credentials(&view, "fal").await);
    // other labels are looked up as they are
    assert_eq!(view.get("fal", "account_id").await, None);
    // an explicit "default" key still wins
    inner.set("fal", "default", "explicit").await.unwrap();
    assert_eq!(view.get("fal", "default").await.as_deref(), Some("explicit"));
}

/// S1-43: with a local whisper.cpp server answering, a short file transcribes with no key stored anywhere.
#[tokio::test]
async fn local_whisper_transcribes_without_any_key() {
    use crate::mockhttp::{serve, Canned};
    let (base, seen) = serve(vec![Canned { status: 200, headers: vec![], body: b"ok".to_vec() }, Canned::json(serde_json::json!({ "text": " Merhaba dünya " }))]).await;
    let dir = tempfile::tempdir().unwrap();
    let hub = MediaHub::build(Arc::new(MemStore::default()), Arc::new(Secrets::default()), dir.path().into(), EventSink::noop(), Tuning { backoff: vec![], timeout: None });
    hub.register(Arc::new(providers::local::Local::with_urls(&base, "http://127.0.0.1:1", "http://127.0.0.1:1")));
    // half a second of a quiet tone: short, but not silent
    let pcm: Vec<u8> = (0..8000i32).flat_map(|i| (((f64::from(i) * 0.2).sin() * 3000.0) as i16).to_le_bytes()).collect();
    let input = dir.path().join("short.wav");
    std::fs::write(&input, util::pcm_to_wav(&pcm, 16000)).unwrap();
    let r = MediaRequest { kind: Some(MediaKind::Transcription), models: vec!["local/whisper.cpp".parse().unwrap()], input_path: Some(input.to_string_lossy().into_owned()), ..Default::default() };
    let jobs = hub.generate_checked(r).await.map_err(|e| format!("{e:?}")).unwrap();
    assert_eq!(jobs.len(), 1);
    let done = wait_done(&hub, 1).await;
    assert_eq!(done[0].status, MediaJobStatus::Succeeded, "{:?}", done[0].error);
    assert_eq!(done[0].assets[0].text.as_deref(), Some("Merhaba dünya"));
    let seen = seen.lock().unwrap();
    assert!(seen[1].request_line.starts_with("POST /inference"));
    assert!(seen.iter().all(|c| c.header("authorization").is_none()), "no key is sent");
}

/// S1-40: an Accounts key with a label the user picked (not `key-1`, not "default") unlocks the provider's models.
#[tokio::test]
async fn accounts_key_with_a_custom_label_unlocks_media_models() {
    if std::env::var("ELEVENLABS_API_KEY").is_ok() || std::env::var("XI_API_KEY").is_ok() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn Store> = Arc::new(MemStore::default());
    let inner: Arc<dyn SecretStore> = Arc::new(Secrets::default());
    let hub = MediaHub::new(store.clone(), inner.clone(), dir.path().into(), EventSink::noop());
    let eleven = |ms: &[MediaModelInfo]| ms.iter().filter(|m| m.model.provider == "elevenlabs").map(|m| m.needs_key).collect::<Vec<_>>();
    let before = eleven(&hub.list_models().await);
    assert!(!before.is_empty() && before.iter().all(|n| *n), "{before:?}");
    inner.set("elevenlabs", "kişisel hesap", "k").await.unwrap();
    let list = serde_json::json!([{ "providerId": "elevenlabs", "label": "kişisel hesap", "masked": "x", "priority": 0, "enabled": true }]);
    store.kv_set(&format!("{}elevenlabs", pm_router::KEYS_PREFIX), &list).await.unwrap();
    let after = eleven(&hub.list_models().await);
    assert!(after.iter().all(|n| !*n), "{after:?}");
}

struct Priced;

#[async_trait::async_trait]
impl MediaProvider for Priced {
    fn id(&self) -> &str {
        "priced"
    }
    async fn models(&self) -> Vec<MediaModelInfo> {
        let mut m = util::model_info("priced", "m1", MediaKind::Image, "Priced", false).done();
        m.price_hint = Some("0.01 per image".into());
        vec![m]
    }
    async fn generate(&self, _m: &str, _r: &MediaRequest, _o: &Path, _c: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        Err(ProviderError::other("unused"))
    }
}

/// No pricing reaches the UI: model lists carry no price hint, and job events, stored jobs and `jobs_json` carry no
/// `costUsd`.
#[tokio::test]
async fn no_pricing_fields_reach_the_ui() {
    let dir = tempfile::tempdir().unwrap();
    let payloads: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
    let p2 = payloads.clone();
    let events = EventSink::new(move |e| {
        if let AgentEvent::Status { topic, payload } = e {
            if topic == "media_job" {
                p2.lock().unwrap().push(payload);
            }
        }
    });
    let store = Arc::new(MemStore::default());
    let hub = MediaHub::build(store.clone(), Arc::new(Secrets::default()), dir.path().into(), events, Tuning { backoff: vec![], timeout: None });
    hub.register(Arc::new(Priced));
    hub.register(Fake::new("fake", Mode::Ok));
    assert!(hub.list_models().await.iter().all(|m| m.price_hint.is_none()));
    hub.generate(req(&["fake/m1"])).await.unwrap();
    let jobs = wait_done(&hub, 1).await;
    let seen = payloads.lock().unwrap().clone();
    assert!(seen.len() >= 2);
    assert!(seen.iter().all(|v| v.get("costUsd").is_none() && v.get("id").is_some()), "{seen:?}");
    let stored = store.kv_list(JOB_PREFIX).await.unwrap();
    assert!(!stored.is_empty() && stored.iter().all(|(_, v)| v.get("costUsd").is_none()));
    let arr = jobs_json(&jobs);
    assert_eq!(arr.as_array().map(Vec::len), Some(1));
    assert!(arr[0].get("costUsd").is_none() && arr[0]["status"] == "succeeded");
    // a stored job without the field still reads back
    assert_eq!(hub.list_jobs(5).await[0].cost_usd, None);
}

/// Every provider with a model that can be locked behind a key names the key to add (for the "no model ready" note).
#[tokio::test]
async fn every_locked_provider_names_its_key() {
    for p in providers::builtin(Arc::new(Secrets::default())) {
        let ms = tokio::time::timeout(Duration::from_secs(5), p.models()).await.unwrap_or_default();
        if p.id() == "local" || ms.is_empty() {
            continue;
        }
        let info = util::setup_info(p.id()).unwrap_or_else(|| panic!("{} has no key setup", p.id()));
        assert!(info.url.starts_with("https://") && !info.env.is_empty(), "{}", p.id());
    }
    assert!(util::key_info("pollinations").is_none(), "keyless Pollinations models must stay usable");
    assert_eq!(util::setup_info("pollinations").map(|k| k.url), Some("https://enter.pollinations.ai"));
}

#[tokio::test]
async fn delete_job_removes_record_and_files_but_not_running_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, seen) = hub_with(Fake::new("a", Mode::Ok), dir.path(), None);
    let jobs = hub.generate(req(&["a/m1"])).await.unwrap();
    let done = wait_done(&hub, 1).await;
    let files: Vec<PathBuf> = done[0].assets.iter().map(|a| PathBuf::from(&a.path)).collect();
    assert!(files.iter().all(|f| f.is_file()));
    // a file outside the media folder named by a stored job is never removed
    let outside = tempfile::tempdir().unwrap();
    let foreign = outside.path().join("keep.png");
    std::fs::write(&foreign, b"x").unwrap();
    let mut forged = done[0].clone();
    forged.id = "forged".into();
    forged.assets[0].path = foreign.to_string_lossy().into_owned();
    hub.store.kv_set("media/jobs/forged", &job_json(&forged)).await.unwrap();

    assert!(hub.delete_job(&jobs[0].id).await.unwrap());
    assert!(files.iter().all(|f| !f.exists()));
    assert!(hub.list_jobs(10).await.iter().all(|j| j.id != jobs[0].id));
    assert!(!hub.delete_job(&jobs[0].id).await.unwrap(), "unknown job");
    assert!(hub.delete_job("forged").await.unwrap());
    assert!(foreign.is_file());
    // the event tells other windows; it carries no price field either
    assert!(seen.lock().unwrap().iter().any(|j| j.id == jobs[0].id));

    // a running job is refused
    let (hub, _) = hub_with(Fake::new("h", Mode::Hang), dir.path(), None);
    let running = hub.generate(req(&["h/m1"])).await.unwrap();
    assert!(hub.delete_job(&running[0].id).await.is_err());
    hub.cancel(&running[0].id);
}

// ------------------------------------------------------------------ input pictures, discarding jobs

#[test]
fn only_a_picture_is_taken_as_the_input_of_a_generation() {
    let dir = tempfile::tempdir().unwrap();
    let put = |name: &str, bytes: &[u8]| {
        let p = dir.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        p.to_string_lossy().into_owned()
    };
    for kind in [MediaKind::Image, MediaKind::Video, MediaKind::Music] {
        let mut r = req(&["a/m1"]);
        r.kind = Some(kind);
        for (name, bytes) in [("a.png", &b"\x89PNG\r\n\x1a\n"[..]), ("b.jpg", b"\xFF\xD8\xFF\xE0"), ("c.heic", b"\0\0\0\x18ftypheic\0\0"), ("d.bmp", b"BM\0\0")] {
            r.input_path = Some(put(name, bytes));
            assert!(check_request(&r).is_ok(), "{kind:?} {name}");
        }
        // the name does not decide: a key file renamed to .png, an empty file and a film are refused
        for (name, bytes) in [("passwd", &b"root:x:0:0:root:/root:/bin/sh\n"[..]), ("key.png", concat!("-----BEGIN PRIVATE ", "KEY-----").as_bytes()), ("empty.png", b""), ("film.mp4", b"\0\0\0\x18ftypisom\0\0")] {
            r.input_path = Some(put(name, bytes));
            assert_eq!(check_request(&r).unwrap_err().code, "input_not_image", "{kind:?} {name}");
        }
    }
}

#[test]
fn absurd_picture_sizes_are_refused() {
    let mut r = req(&["a/m1"]);
    r.size = Some("4096x4096".into());
    assert!(check_request(&r).is_ok());
    r.size = Some("99999x99999".into());
    assert_eq!(check_request(&r).unwrap_err().code, "bad_size");
}

#[tokio::test]
async fn two_windows_deleting_one_job_get_one_yes_and_one_event() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, seen) = hub_with(Fake::new("a", Mode::Ok), dir.path(), None);
    let jobs = hub.generate(req(&["a/m1"])).await.unwrap();
    let id = jobs[0].id.clone();
    hub.wait_ended(&id).await;
    let before = seen.lock().unwrap().len();
    let (x, y) = tokio::join!(hub.delete_job(&id), hub.delete_job(&id));
    assert_eq!([x.unwrap(), y.unwrap()].iter().filter(|d| **d).count(), 1);
    assert_eq!(seen.lock().unwrap().len(), before + 1, "one delete event");
}

#[tokio::test]
async fn discarded_jobs_are_stopped_and_deleted_with_their_files() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = hub_with(Fake::new("a", Mode::Ok), dir.path(), None);
    let jobs = hub.generate(req(&["a/m1"])).await.unwrap();
    let done = wait_done(&hub, 1).await;
    let file = PathBuf::from(&done[0].assets[0].path);
    assert!(file.is_file());
    hub.discard_jobs(&[jobs[0].id.clone(), "unknown".into()]).await;
    assert!(!file.exists());
    assert!(hub.list_jobs(10).await.is_empty());

    // a running one is cancelled first
    let (hub, _) = hub_with(Fake::new("a", Mode::Hang), dir.path(), None);
    let jobs = hub.generate(req(&["a/m1"])).await.unwrap();
    hub.discard_jobs(&[jobs[0].id.clone()]).await;
    assert!(hub.list_jobs(10).await.is_empty());
}
