//! Live meeting recording (`polymind.meetings.record.*`) over the real WebSocket protocol, with the generated-tone
//! capture backend and the scripted speech-to-text (demo mode), so no audio device is opened: consent gate, start,
//! live segments with You/Others labels and `polymind.meetings.event` frames, pause/resume, stop, mixed recording
//! file, automatic summary, detection toast flow and settings.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiExtras, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

const SUMMARY_JSON: &str = "{\"overview\":\"The team agreed the launch date.\",\"decisions\":[\"Launch on Friday\"],\"actionItems\":[{\"text\":\"Send the deck\",\"owner\":\"Can\",\"due\":\"Thursday\"},{\"text\":\"Book the room\",\"owner\":null,\"due\":null}],\"risks\":[\"Vendor may be late\"]}";

struct ScriptedChat {
    cfg: ProviderConfig,
    reply_json: bool,
}

#[async_trait::async_trait]
impl Provider for ScriptedChat {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        let prompt = req.messages.last().map(|m| m.text()).unwrap_or_default();
        let text = if prompt.contains("Reply with ONLY one JSON object") && self.reply_json { SUMMARY_JSON.to_string() } else if prompt.contains("Reply with ONLY one JSON object") { "I cannot do JSON today.".to_string() } else { "Part notes.".to_string() };
        Ok(Box::pin(futures::stream::iter(vec![Ok(StreamEvent::TextDelta { text }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })])))
    }
}

struct Factory(bool);
impl ProviderFactory for Factory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(ScriptedChat { cfg: cfg.clone(), reply_json: self.0 })
    }
}

struct ScriptedTranscriber;

#[async_trait::async_trait]
impl MediaProvider for ScriptedTranscriber {
    fn id(&self) -> &str {
        "mocktx"
    }
    async fn models(&self) -> Vec<MediaModelInfo> {
        vec![MediaModelInfo { model: ModelRef::new("mocktx", "whisper"), kind: MediaKind::Transcription, display_name: "Mock whisper".into(), description: None, free: true, needs_key: false, local: true, voices: vec![], sizes: vec![], price_hint: None }]
    }
    async fn generate(&self, _model: &str, req: &MediaRequest, out_dir: &std::path::Path, _c: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let input = req.input_path.clone().unwrap_or_default();
        if !std::path::Path::new(&input).is_file() {
            return Err(ProviderError::other("input missing"));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        tokio::fs::create_dir_all(out_dir).await.unwrap();
        let p = out_dir.join(format!("{}.txt", pm_types::new_id()));
        let text = "We decided to launch on Friday. Can will send the deck.".to_string();
        tokio::fs::write(&p, &text).await.unwrap();
        Ok(vec![MediaAsset { path: p.to_string_lossy().to_string(), mime: "text/plain".into(), width: None, height: None, duration_secs: None, text: Some(text) }])
    }
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    _dir: tempfile::TempDir,
}

async fn harness(reply_json: bool) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecrets::new());
    let router = Router::new(store.clone(), secrets.clone(), Arc::new(Factory(reply_json)), Router::builtin_catalog()).await.unwrap();
    router.add_key("groq", "key-1", "test-key-0001").await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let media = pm_media::MediaHub::new(store.clone(), secrets, dir.path().join("media"), hub.event_sink());
    media.register(Arc::new(ScriptedTranscriber));
    let extras = UiExtras { media: Some(media), ..Default::default() };
    store.upsert_project(&Project { id: "proj-1".into(), name: "acme-api".into(), path: dir.path().to_path_buf(), created_at: 1, last_opened_at: None }).await.unwrap();
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, data_dir: Some(dir.path().to_path_buf()), ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, _dir: dir }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> Client {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } })).await;
        c
    }

    async fn read(&mut self) -> Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(20), self.ws.next()).await.expect("timeout waiting for frame") {
                Some(Ok(WsMsg::Text(t))) => return serde_json::from_str(&t).unwrap(),
                Some(Ok(_)) => continue,
                other => panic!("socket ended: {other:?}"),
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    async fn request_raw(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        loop {
            let f = self.read().await;
            if f["type"] == "res" && f["id"] == id.as_str() {
                return f;
            }
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }
}


fn fake_audio() {
    #[allow(unused_unsafe)]
    unsafe {
        std::env::set_var("POLYMIND_FAKE_AUDIO", "1");
    }
}

impl Client {
    async fn wait_event(&mut self, pred: impl Fn(&Value) -> bool, secs: u64) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(i) = self.events.iter().position(|e| e["event"] == "polymind.meetings.event" && pred(&e["payload"])) {
                return self.events.remove(i).unwrap()["payload"].clone();
            }
            assert!(std::time::Instant::now() < deadline, "no matching meetings event; saw {:?}", self.events.iter().filter(|e| e["event"] == "polymind.meetings.event").map(|e| e["payload"].to_string()).collect::<Vec<_>>());
            if let Ok(Some(Ok(WsMsg::Text(t)))) = tokio::time::timeout(Duration::from_millis(300), self.ws.next()).await {
                let f: Value = serde_json::from_str(&t).unwrap();
                if f["type"] == "event" {
                    self.events.push_back(f);
                }
            }
        }
    }
}

#[tokio::test]
async fn recording_needs_the_consent_notice_and_reports_devices_in_demo_mode() {
    fake_audio();
    let h = harness(true).await;
    let mut c = Client::open(&h).await;

    let devices = c.request("polymind.meetings.record.devices", json!({})).await;
    assert_eq!(devices["fake"], true);
    assert_eq!(devices["system"]["supported"], true);
    assert_eq!(devices["mics"].as_array().unwrap().len(), 1);
    assert!(devices["stt"]["models"].as_array().is_some());

    let perm = c.request("polymind.meetings.record.permission", json!({})).await;
    assert_eq!(perm["mic"]["state"], "granted");
    assert_eq!(perm["system"]["state"], "granted");
    assert_eq!(perm["consent"]["confirmed"], false);

    let refused = c.request_raw("polymind.meetings.record.start", json!({ "title": "Needs consent" })).await;
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["error"]["code"], "CONSENT_REQUIRED");
    // nothing was created
    let list = c.request("polymind.meetings.list", json!({})).await;
    assert!(list["meetings"].as_array().unwrap().is_empty());

    let st = c.request("polymind.meetings.record.status", json!({})).await;
    assert_eq!(st["state"], "idle");
    assert_eq!(st["consent"], false);

    c.request("polymind.meetings.record.consent", json!({ "confirm": true })).await;
    let perm = c.request("polymind.meetings.record.permission", json!({})).await;
    assert_eq!(perm["consent"]["confirmed"], true);

    let bad = c.request_raw("polymind.meetings.record.start", json!({ "sources": ["radio"] })).await;
    assert_eq!(bad["ok"], false);
    let none = c.request_raw("polymind.meetings.record.start", json!({ "sources": [] })).await;
    assert_eq!(none["ok"], false);
    assert_eq!(c.request_raw("polymind.meetings.record.stop", json!({})).await["ok"], false, "nothing to stop");

    let caps = c.request("polymind.meetings.capabilities", json!({})).await;
    assert_eq!(caps["liveRecording"]["native"], true);
    assert_eq!(caps["liveRecording"]["systemAudio"], true);
}

#[tokio::test]
async fn a_recording_produces_a_live_labelled_transcript_a_mixed_file_and_a_summary() {
    fake_audio();
    let h = harness(true).await;
    let mut c = Client::open(&h).await;
    c.request("polymind.meetings.record.consent", json!({ "confirm": true })).await;

    let started = c.request("polymind.meetings.record.start", json!({ "title": "Standup", "sources": ["mic", "system"], "language": "en", "summaryLanguage": "en" })).await;
    let id = started["meetingId"].as_str().unwrap().to_string();
    assert_eq!(started["state"], "recording");
    assert_eq!(started["meeting"]["status"], "recording");
    assert_eq!(started["sources"], json!(["mic", "system"]));
    assert_eq!(c.request_raw("polymind.meetings.record.start", json!({})).await["ok"], false, "a second recording is refused");

    // while recording: the transcript cannot be replaced (live lines would be lost), a rename reaches the banner,
    // and a detected meeting app is not offered for recording
    let r = c.request_raw("polymind.meetings.update", json!({ "id": id, "transcript": "typed over" })).await;
    assert_eq!(r["error"]["details"]["code"], "MEETING_RECORDING", "{r}");
    c.request("polymind.meetings.update", json!({ "id": id, "title": "Standup (renamed)" })).await;
    assert_eq!(c.request("polymind.meetings.record.status", json!({})).await["title"], "Standup (renamed)");
    c.request("polymind.meetings.update", json!({ "id": id, "title": "Standup" })).await;
    c.request("polymind.meetings.record.simulateDetected", json!({ "app": "Webex" })).await;
    assert!(c.request("polymind.meetings.record.detect", json!({})).await["detected"].as_array().unwrap().is_empty());

    // live meters
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let st = c.request("polymind.meetings.record.status", json!({})).await;
    assert_eq!(st["state"], "recording");
    assert_eq!(st["meetingId"], id.as_str());
    assert_eq!(st["levels"]["mic"]["live"], true);
    assert_eq!(st["levels"]["system"]["live"], true);
    assert!(st["levels"]["mic"]["rms"].as_f64().unwrap() > 0.01, "the demo microphone speaks from 0.8 s: {st}");
    assert!(st["elapsedMs"].as_u64().unwrap() >= 1000);

    // the first utterance ("You") arrives as an event and is stored in the meeting
    let seg = c.wait_event(|p| p["kind"] == "segment", 14).await;
    assert_eq!(seg["meetingId"], id.as_str());
    assert_eq!(seg["segment"]["speaker"], "You");
    assert!(seg["segment"]["text"].as_str().unwrap().contains("Good morning"));
    let m = c.request("polymind.meetings.get", json!({ "id": id })).await;
    assert_eq!(m["meeting"]["status"], "recording");
    assert!(!m["meeting"]["segments"].as_array().unwrap().is_empty());

    // pause freezes the clock
    c.request("polymind.meetings.record.pause", json!({})).await;
    let a = c.request("polymind.meetings.record.status", json!({})).await;
    assert_eq!(a["state"], "paused");
    tokio::time::sleep(Duration::from_millis(700)).await;
    let b = c.request("polymind.meetings.record.status", json!({})).await;
    assert_eq!(a["elapsedMs"], b["elapsedMs"]);
    c.request("polymind.meetings.record.resume", json!({})).await;

    // let the other side speak (4.8 s in the demo script), then stop
    let other = c.wait_event(|p| p["kind"] == "segment" && p["segment"]["speaker"] == "Others", 12).await;
    assert!(other["segment"]["text"].as_str().unwrap().contains("design side"));
    let stopped = c.request("polymind.meetings.record.stop", json!({})).await;
    assert_eq!(stopped["state"], "finalizing");
    c.wait_event(|p| p["kind"] == "state" && p["state"] == "stopped", 20).await;
    let done = c.wait_event(|p| p["kind"] == "state" && p["state"] == "done", 20).await;
    assert_eq!(done["summary"], true, "{done}");

    let st = c.request("polymind.meetings.record.status", json!({})).await;
    assert_eq!(st["state"], "idle");
    let m = c.request("polymind.meetings.get", json!({ "id": id })).await;
    let m = &m["meeting"];
    assert_eq!(m["status"], "ready");
    assert_eq!(m["title"], "Standup");
    assert_eq!(m["source"], "recording");
    let segs = m["segments"].as_array().unwrap();
    assert!(segs.iter().any(|s| s["speaker"] == "You") && segs.iter().any(|s| s["speaker"] == "Others"));
    let starts: Vec<u64> = segs.iter().map(|s| s["startMs"].as_u64().unwrap()).collect();
    assert!(starts.windows(2).all(|w| w[0] <= w[1]), "segments are in time order: {starts:?}");
    assert!(segs.iter().enumerate().all(|(i, s)| s["seq"] == i as u64));
    assert_eq!(m["audio"]["name"], "recording.wav");
    assert!(m["audio"]["size"].as_u64().unwrap() > 40_000);
    assert!(m["summary"]["overview"].as_str().unwrap().contains("launch date"));

    // the archive protocol sees it as live-audio and finished
    let list = c.request("transcripts.list", json!({})).await;
    assert_eq!(list["sessions"][0]["source"]["kind"], "live-audio");
    assert_eq!(list["sessions"][0]["active"], false);
    // the audio file exists on disk, valid WAV
    let wavs: Vec<_> = walk(h._dir.path()).into_iter().filter(|p| p.file_name().map(|n| n == "recording.wav").unwrap_or(false)).collect();
    assert_eq!(wavs.len(), 1);
    let (samples, rate) = pm_audio_capture::wav::read_mono16(&wavs[0]).unwrap();
    assert_eq!(rate, 16_000);
    assert!(samples.len() > 3 * 16_000);

    // a second recording in the same meeting, then "transcribe the saved audio again": the first recording's lines stay
    let text = |m: &Value| m["segments"].as_array().unwrap().iter().map(|s| s["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let first = text(m);
    c.request("polymind.meetings.record.start", json!({ "meetingId": id, "sources": ["mic"], "language": "en" })).await;
    c.wait_event(|p| p["kind"] == "segment" && p["segment"]["startMs"].as_u64().unwrap() > *starts.last().unwrap(), 14).await;
    c.request("polymind.meetings.record.stop", json!({})).await;
    c.wait_event(|p| p["kind"] == "state" && p["state"] == "done", 20).await;
    let both = c.request("polymind.meetings.get", json!({ "id": id })).await["meeting"].clone();
    assert_eq!(both["recordings"].as_array().unwrap().len(), 2, "{both}");
    assert!(text(&both).len() > first.len());
    c.request("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "existingAudio": true })).await;
    let mut again = Value::Null;
    for _ in 0..200 {
        again = c.request("polymind.meetings.get", json!({ "id": id })).await["meeting"].clone();
        if again["status"] != "transcribing" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(again["status"], "ready", "{again}");
    assert_eq!(text(&again)[..first.len()], first[..], "{again}");
    assert!(text(&again)[first.len()..].concat().contains("launch on Friday"), "{again}");
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

#[tokio::test]
async fn detection_settings_snooze_and_event_flow() {
    fake_audio();
    let h = harness(true).await;
    let mut c = Client::open(&h).await;

    let s = c.request("polymind.meetings.record.settings", json!({})).await;
    assert_eq!(s["settings"]["detectProcesses"], true);
    assert_eq!(s["settings"]["detectBrowsers"], false);
    assert_eq!(s["settings"]["autoSummarize"], true);
    let s = c.request("polymind.meetings.record.setSettings", json!({ "detectProcesses": false, "language": "tr", "sources": ["mic"] })).await;
    assert_eq!(s["settings"]["detectProcesses"], false);
    assert_eq!(s["settings"]["language"], "tr");
    assert_eq!(s["settings"]["sources"], json!(["mic"]));
    assert_eq!(c.request_raw("polymind.meetings.record.setSettings", json!({ "sources": ["bogus"] })).await["ok"], false);
    let again = c.request("polymind.meetings.record.settings", json!({})).await;
    assert_eq!(again["settings"]["language"], "tr", "settings persist");
    // back to "detect automatically" / "keep the live transcript": an empty string clears the choice
    c.request("polymind.meetings.record.setSettings", json!({ "finalModel": "mocktx/whisper" })).await;
    let cleared = c.request("polymind.meetings.record.setSettings", json!({ "language": "", "finalModel": "" })).await;
    assert_eq!(cleared["settings"]["language"], "");
    assert_eq!(cleared["settings"]["finalModel"], "");
    assert_eq!(c.request("polymind.meetings.record.settings", json!({})).await["settings"]["language"], "", "the cleared value persists");

    // a (simulated, demo only) detection pushes an event and shows in status; dismissing snoozes it
    c.request("polymind.meetings.record.simulateDetected", json!({ "app": "Zoom" })).await;
    let ev = c.wait_event(|p| p["kind"] == "detected", 5).await;
    assert_eq!(ev["new"][0]["app"], "Zoom");
    let st = c.request("polymind.meetings.record.status", json!({})).await;
    assert_eq!(st["detected"][0]["id"], "zoom");
    c.request("polymind.meetings.record.dismissDetected", json!({ "id": "zoom" })).await;
    let d = c.request("polymind.meetings.record.detect", json!({})).await;
    assert!(d["detected"].as_array().unwrap().is_empty());
}
