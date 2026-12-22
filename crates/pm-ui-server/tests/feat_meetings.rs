//! `polymind.meetings.*` and `transcripts.*` over the real WebSocket protocol: create, edit, delete, transcript import,
//! audio transcription through the media hub (a scripted media provider), summaries through the router (a scripted
//! chat provider), export, project link and "send action items to a chat session".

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
    let mut extras = UiExtras::default();
    extras.media = Some(media);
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

#[tokio::test]
async fn create_edit_transcript_summary_export_and_delete() {
    let h = harness(true).await;
    let mut c = Client::open(&h).await;

    // create with a pasted transcript, participants and a project
    let created = c
        .request("polymind.meetings.create", json!({ "title": "Launch sync", "date": 1_766_275_200_000i64, "participants": ["Ayse", " Can ", "Ayse", ""], "projectId": "proj-1", "transcript": "[00:05] Ayse: We decided to launch on Friday.\n\nCan will send the deck." }))
        .await;
    let m = &created["meeting"];
    let id = m["id"].as_str().unwrap().to_string();
    assert_eq!(m["participants"], json!(["Ayse", "Can"]));
    assert_eq!(m["status"], "ready");
    assert_eq!(m["segments"].as_array().unwrap().len(), 2);
    assert_eq!(m["segments"][0]["startMs"], 5000);
    assert_eq!(m["segments"][1]["speaker"], Value::Null);

    // empty title and unknown project are refused
    assert_eq!(c.request_raw("polymind.meetings.create", json!({ "title": "  " })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.meetings.create", json!({ "title": "x", "projectId": "nope" })).await["ok"], false);

    // list + search + project name
    let l = c.request("polymind.meetings.list", json!({})).await;
    assert_eq!(l["meetings"].as_array().unwrap().len(), 1);
    assert_eq!(l["meetings"][0]["projectName"], "acme-api");
    assert_eq!(c.request("polymind.meetings.list", json!({ "query": "deck" })).await["meetings"].as_array().unwrap().len(), 1);
    assert_eq!(c.request("polymind.meetings.list", json!({ "query": "zzz" })).await["meetings"].as_array().unwrap().len(), 0);

    // summarize through the router with the user's (scripted) model
    let s = c.request("polymind.meetings.summarize", json!({ "id": id, "language": "en" })).await;
    let sum = &s["meeting"]["summary"];
    assert_eq!(sum["source"], "model");
    assert_eq!(sum["decisions"], json!(["Launch on Friday"]));
    assert_eq!(sum["actionItems"].as_array().unwrap().len(), 2);
    assert_eq!(sum["actionItems"][0]["owner"], "Can");
    assert!(!sum["model"].as_str().unwrap().is_empty(), "the model that answered is recorded");
    let item_id = sum["actionItems"][0]["id"].as_str().unwrap().to_string();

    // tick an action item, edit title and unlink the project
    let u = c
        .request("polymind.meetings.update", json!({ "id": id, "title": "Launch sync (final)", "projectId": null, "summary": { "actionItems": [ { "id": item_id, "text": "Send the deck", "owner": "Can", "due": "Thursday", "done": true }, { "text": "Book the room" } ] } }))
        .await;
    assert_eq!(u["meeting"]["title"], "Launch sync (final)");
    assert_eq!(u["meeting"]["projectId"], Value::Null);
    assert_eq!(u["meeting"]["summary"]["actionItems"][0]["done"], true);

    // upstream archive protocol is a view over the same record
    let sel = format!("pm:{id}");
    let tl = c.request("transcripts.list", json!({})).await;
    assert_eq!(tl["sessions"][0]["selector"], sel.as_str());
    assert_eq!(tl["sessions"][0]["hasSummary"], true);
    let tg = c.request("transcripts.get", json!({ "selector": sel, "includeUtterances": true, "limit": 1 })).await;
    assert_eq!(tg["utterances"].as_array().unwrap().len(), 1);
    assert_eq!(tg["nextCursor"], "1");
    assert_eq!(tg["summary"]["decisions"], json!(["Launch on Friday"]));
    let te = c.request("transcripts.export", json!({ "selector": sel, "format": "jsonl" })).await;
    assert_eq!(te["encoding"], "base64");
    assert_eq!(c.request("transcripts.status", json!({})).await["enabled"], true);

    // export markdown
    let e = c.request("polymind.meetings.export", json!({ "id": id, "format": "markdown" })).await;
    let md = e["text"].as_str().unwrap();
    assert!(e["filename"].as_str().unwrap().ends_with("launch-sync-final.md"), "{}", e["filename"]);
    for needle in ["# Launch sync (final)", "2025-12-21", "Ayse, Can", "- Launch on Friday", "- [x] Send the deck (owner: Can) (due: Thursday)", "- [ ] Book the room", "[00:05] Ayse: We decided to launch on Friday."] {
        assert!(md.contains(needle), "missing {needle:?} in\n{md}");
    }

    // send open action items to a chat session
    let sent = c.request("polymind.meetings.sendActionItems", json!({ "id": id, "sessionKey": "main" })).await;
    assert_eq!(sent["ok"], true);
    assert_eq!(sent["sent"], 1);

    // delete
    c.request("polymind.meetings.delete", json!({ "id": id })).await;
    assert_eq!(c.request_raw("polymind.meetings.get", json!({ "id": id })).await["ok"], false);
    assert_eq!(c.request("polymind.meetings.list", json!({})).await["meetings"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn audio_goes_through_media_transcription_and_fills_the_timeline() {
    let h = harness(true).await;
    let mut c = Client::open(&h).await;
    let caps = c.request("polymind.meetings.capabilities", json!({})).await;
    assert!(caps["transcription"]["models"].as_array().unwrap().iter().any(|m| m["ref"] == "mocktx/whisper"));
    // Native recording exists now; whether other apps' audio can be captured depends on this computer.
    assert_eq!(caps["liveRecording"]["native"], true);
    assert!(caps["liveRecording"]["systemAudio"].is_boolean());

    let id = c.request("polymind.meetings.create", json!({ "title": "Recorded call" })).await["meeting"]["id"].as_str().unwrap().to_string();
    // no models / no file are refused
    assert_eq!(c.request_raw("polymind.meetings.transcribe", json!({ "id": id, "models": [], "audioBase64": "AAAA", "fileName": "a.wav" })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"] })).await["ok"], false);
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"RIFFfakewav");
    let t = c.request("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "audioBase64": b64, "fileName": "../call one.wav" })).await;
    assert_eq!(t["meeting"]["status"], "transcribing");
    assert_eq!(t["meeting"]["audio"]["name"], "call one.wav");
    assert!(t["meeting"]["audio"].get("path").is_none(), "paths stay on the server");
    // the answer carries no cost field (S2-162)
    let jobs = t["jobs"].as_array().expect("jobs array");
    assert!(!jobs.is_empty());
    assert!(jobs.iter().all(|j| j.get("costUsd").is_none()), "{t}");
    // a second start while running is refused
    assert_eq!(c.request_raw("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "audioBase64": b64, "fileName": "x.wav" })).await["ok"], false);

    let mut done = Value::Null;
    for _ in 0..60 {
        let g = c.request("polymind.meetings.get", json!({ "id": id })).await;
        if g["meeting"]["status"] != "transcribing" {
            done = g["meeting"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(done["status"], "ready", "{done}");
    assert_eq!(done["source"], "audio");
    assert!(done["segments"].as_array().unwrap().iter().any(|s| s["text"].as_str().unwrap().contains("launch on Friday")));
}

#[tokio::test]
async fn a_model_that_ignores_the_json_shape_falls_back_to_an_honest_heuristic() {
    let h = harness(false).await;
    let mut c = Client::open(&h).await;
    let id = c.request("polymind.meetings.create", json!({ "title": "Odd model", "transcript": "We decided to ship on Friday.\n\nAyse: Action item: send the deck." })).await["meeting"]["id"].as_str().unwrap().to_string();
    let s = c.request("polymind.meetings.summarize", json!({ "id": id })).await;
    assert_eq!(s["meeting"]["summary"]["source"], "heuristic");
    assert_eq!(s["meeting"]["summary"]["decisions"].as_array().unwrap().len(), 1);
    // an empty meeting cannot be summarized
    let e = c.request("polymind.meetings.create", json!({ "title": "Empty" })).await["meeting"]["id"].as_str().unwrap().to_string();
    assert_eq!(c.request_raw("polymind.meetings.summarize", json!({ "id": e })).await["ok"], false);
}

#[tokio::test]
async fn two_transcriptions_started_at_once_run_only_once_and_errors_carry_codes() {
    let h = harness(true).await;
    let mut c = Client::open(&h).await;
    let mut c2 = Client::open(&h).await;
    let r = c.request_raw("polymind.meetings.get", json!({ "id": "nope" })).await;
    assert_eq!(r["error"]["details"]["code"], "MEETING_NOT_FOUND", "{r}");
    let id = c.request("polymind.meetings.create", json!({ "title": "Double click" })).await["meeting"]["id"].as_str().unwrap().to_string();
    assert_eq!(c.request_raw("polymind.meetings.create", json!({ "title": "ç".repeat(201) })).await["error"]["details"]["code"], "TITLE_TOO_LONG");

    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"RIFFfakewav");
    let p = json!({ "id": id, "models": ["mocktx/whisper"], "audioBase64": b64, "fileName": "a.wav" });
    let (a, b) = tokio::join!(c.request_raw("polymind.meetings.transcribe", p.clone()), c2.request_raw("polymind.meetings.transcribe", p.clone()));
    assert_eq!([&a, &b].iter().filter(|r| r["ok"] == true).count(), 1, "exactly one starts:\n{a}\n{b}");
    let refused = if a["ok"] == true { &b } else { &a };
    assert_eq!(refused["error"]["details"]["code"], "MEETING_TRANSCRIBING", "{refused}");

    // cancelled: back to empty, with no error left on the record
    let x = c.request("polymind.meetings.cancelTranscription", json!({ "id": id })).await;
    assert_eq!(x["meeting"]["status"], "empty");
    assert!(x["meeting"].get("errorCode").is_none(), "{x}");
    let r = c.request_raw("polymind.meetings.summarize", json!({ "id": id })).await;
    assert_eq!(r["error"]["details"]["code"], "NO_TRANSCRIPT", "{r}");
}

#[tokio::test]
async fn action_items_change_one_at_a_time_and_two_clients_keep_both_changes() {
    let h = harness(true).await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open(&h).await;
    let id = a.request("polymind.meetings.create", json!({ "title": "Items", "transcript": "We decided to launch on Friday." })).await["meeting"]["id"].as_str().unwrap().to_string();
    let s = a.request("polymind.meetings.summarize", json!({ "id": id, "language": "en" })).await;
    let items = s["meeting"]["summary"]["actionItems"].as_array().unwrap().clone();
    // the automatic choice answered with a free API model, never a signed-in subscription
    let used = s["meeting"]["summary"]["model"].as_str().unwrap().to_string();
    assert!(!used.contains("-cli/"), "{used}");
    let (i0, i1) = (items[0]["id"].as_str().unwrap().to_string(), items[1]["id"].as_str().unwrap().to_string());

    // two clients tick two items at once: both stay ticked
    let (x, y) = tokio::join!(
        a.request_raw("polymind.meetings.update", json!({ "id": id, "actionItem": { "op": "set", "id": i0, "done": true } })),
        b.request_raw("polymind.meetings.update", json!({ "id": id, "actionItem": { "op": "set", "id": i1, "done": true } })),
    );
    assert_eq!((x["ok"].clone(), y["ok"].clone()), (json!(true), json!(true)));
    let m = a.request("polymind.meetings.get", json!({ "id": id })).await;
    assert!(m["meeting"]["summary"]["actionItems"].as_array().unwrap().iter().all(|i| i["done"] == true), "{m}");

    // add, refuse a duplicate, remove twice (the second is a no-op)
    let added = a.request("polymind.meetings.update", json!({ "id": id, "actionItem": { "op": "add", "text": "Book the venue" } })).await;
    let new_id = added["meeting"]["summary"]["actionItems"].as_array().unwrap().last().unwrap()["id"].as_str().unwrap().to_string();
    let dup = b.request_raw("polymind.meetings.update", json!({ "id": id, "actionItem": { "op": "add", "text": "book the venue!" } })).await;
    assert_eq!(dup["error"]["details"]["code"], "ITEM_DUPLICATE", "{dup}");
    a.request("polymind.meetings.update", json!({ "id": id, "actionItem": { "op": "remove", "id": new_id } })).await;
    b.request("polymind.meetings.update", json!({ "id": id, "actionItem": { "op": "remove", "id": new_id } })).await;

    // a transcript edit marks the summary stale (the page compares the two times)
    let e = a.request("polymind.meetings.update", json!({ "id": id, "transcript": "Something else entirely." })).await;
    assert!(e["meeting"]["transcriptUpdatedAt"].as_i64().unwrap() >= e["meeting"]["summary"]["generatedAt"].as_i64().unwrap());
    // a hand edit of the summary is flagged
    let ed = a.request("polymind.meetings.update", json!({ "id": id, "summary": { "overview": "Mine", "decisions": ["Ship v2", "ship v2"] } })).await;
    assert_eq!(ed["meeting"]["summary"]["edited"], true);
    assert_eq!(ed["meeting"]["summary"]["decisions"], json!(["Ship v2"]));

    // Turkish export with the local date
    let ex = a.request("polymind.meetings.export", json!({ "id": id, "format": "markdown", "language": "tr", "tzOffsetMinutes": 180 })).await;
    assert!(ex["text"].as_str().unwrap().contains("## Özet"), "{ex}");
}

#[tokio::test]
async fn files_that_are_not_audio_are_refused_and_saved_audio_can_be_transcribed() {
    let h = harness(true).await;
    let mut c = Client::open(&h).await;
    let id = c.request("polymind.meetings.create", json!({ "title": "Files" })).await["meeting"]["id"].as_str().unwrap().to_string();
    use base64::Engine as _;
    let text = base64::engine::general_purpose::STANDARD.encode(b"just some text, not audio\n");
    let r = c.request_raw("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "audioBase64": text, "fileName": "fake.wav" })).await;
    assert_eq!(r["error"]["details"]["code"], "NOT_AUDIO", "{r}");
    let r = c.request_raw("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "existingAudio": true })).await;
    assert_eq!(r["error"]["details"]["code"], "NO_AUDIO", "{r}");

    // a real upload keeps its audio; it can be transcribed again from the saved copy
    let wav = base64::engine::general_purpose::STANDARD.encode(b"RIFF\x24\0\0\0WAVEfmt ");
    c.request("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "audioBase64": wav, "fileName": "call.wav" })).await;
    for _ in 0..60 {
        if c.request("polymind.meetings.get", json!({ "id": id })).await["meeting"]["status"] != "transcribing" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let again = c.request("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "existingAudio": true })).await;
    assert_eq!(again["meeting"]["status"], "transcribing");
    assert_eq!(again["meeting"]["audio"]["name"], "call.wav");
}
