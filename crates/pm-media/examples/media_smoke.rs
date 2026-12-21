//! Live smoke test of the keyless paths. Run with:
//!   cargo run -p pm-media --example media_smoke -- <out_dir>
//! Uses an in-memory store/secret store (no keys), generates through `MediaHub`, then validates
//! the files (size + magic bytes). Never touches Edge TTS.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pm_media::{util::sniff, MediaHub};
use pm_types::*;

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

async fn run(hub: &Arc<MediaHub>, req: MediaRequest, label: &str) -> Vec<MediaJob> {
    let jobs = match hub.generate(req).await {
        Ok(j) => j,
        Err(e) => {
            println!("[{label}] rejected: {e}");
            return vec![];
        }
    };
    let ids: Vec<String> = jobs.iter().map(|j| j.id.clone()).collect();
    let started = std::time::Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let all = hub.list_jobs(100).await;
        let mine: Vec<MediaJob> = all.into_iter().filter(|j| ids.contains(&j.id)).collect();
        if mine.iter().all(|j| !matches!(j.status, MediaJobStatus::Queued | MediaJobStatus::Running)) || started.elapsed() > Duration::from_secs(240) {
            return mine;
        }
    }
}

fn report(label: &str, jobs: &[MediaJob], expect_ok: bool) -> bool {
    let mut ok = true;
    for j in jobs {
        println!("[{label}] {} -> {:?} {}", j.model, j.status, j.error.as_deref().unwrap_or(""));
        if j.status == MediaJobStatus::Succeeded {
            for a in &j.assets {
                let bytes = std::fs::read(&a.path).unwrap_or_default();
                let magic = sniff(&bytes);
                println!("    {} size={} mime={} sniff={:?} dims={:?}x{:?}", a.path, bytes.len(), a.mime, magic, a.width, a.height);
                if bytes.len() < 1000 || magic.is_none() {
                    ok = false;
                }
            }
        } else if expect_ok {
            ok = false;
        }
    }
    if jobs.is_empty() {
        ok = !expect_ok;
    }
    ok
}

#[tokio::main]
async fn main() {
    let out: PathBuf = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("pm-media-smoke"));
    std::fs::create_dir_all(&out).expect("out dir");
    let hub = MediaHub::new(Arc::new(MemStore::default()), Arc::new(Secrets::default()), out.clone(), EventSink::noop());
    let mut all_ok = true;

    let models = hub.list_models().await;
    println!("{} models; keyless+free: {:?}", models.len(), models.iter().filter(|m| !m.needs_key && m.free && !m.local).map(|m| m.model.to_string()).collect::<Vec<_>>());

    // (a) keyless image via Pollinations (legacy anonymous host, model sana). count=2 exercises the 45 s rate-limit retry.
    let r = MediaRequest {
        kind: Some(MediaKind::Image),
        prompt: "a small red lighthouse on a green cliff at sunset, flat illustration".into(),
        models: vec![ModelRef::new("pollinations", "sana")],
        size: Some("768x768".into()),
        count: Some(2),
        ..Default::default()
    };
    all_ok &= report("image", &run(&hub, r, "image").await, true);

    // (b) speech has no legitimate keyless provider: Pollinations speech must fail with a clear key error.
    let r = MediaRequest { kind: Some(MediaKind::Speech), prompt: "Hello from Polymind.".into(), models: vec![ModelRef::new("pollinations", "tts-1")], ..Default::default() };
    let jobs = run(&hub, r, "speech-nokey").await;
    let clear = jobs.iter().all(|j| j.status == MediaJobStatus::Failed && j.error.as_deref().unwrap_or("").contains("key"));
    println!("[speech-nokey] clear key error: {clear}");
    all_ok &= clear;

    // (c) a keyed image model without key must also fail clearly.
    let r = MediaRequest { kind: Some(MediaKind::Image), prompt: "a cat".into(), models: vec![ModelRef::new("pollinations", "flux")], ..Default::default() };
    let jobs = run(&hub, r, "image-nokey").await;
    let clear = jobs.iter().all(|j| j.status == MediaJobStatus::Failed && j.error.as_deref().unwrap_or("").contains("key"));
    println!("[image-nokey] clear key error: {clear}");
    all_ok &= clear;

    println!("output dir: {}", out.display());
    println!("{}", if all_ok { "SMOKE OK" } else { "SMOKE FAILED" });
    if !all_ok {
        std::process::exit(1);
    }
}
