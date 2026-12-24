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

/// What a real service may answer: its own words, with an account in them.
const PROVIDER_BODY: &str = "{\"error\":\"bad request of account 4242\"}";

/// Lets a model with "WAIT-FOR-GO" in its prompt answer.
static GO: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(0);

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
        // a model that never answers, to cancel a summary while it runs
        if prompt.contains("HANG-UNTIL-CANCELLED") {
            return Ok(Box::pin(futures::stream::pending()));
        }
        if prompt.contains("WAIT-FOR-GO") {
            GO.acquire().await.unwrap().forget();
        }
        if prompt.contains("REFUSED-AT-ONCE") {
            return Err(ProviderError::bad_request(PROVIDER_BODY));
        }
        if prompt.contains("BREAKS-MIDWAY") {
            return Ok(Box::pin(futures::stream::iter(vec![Ok(StreamEvent::TextDelta { text: "The".into() }), Err(ProviderError::Server { status: 500, message: PROVIDER_BODY.into() })])));
        }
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
        if req.language.as_deref() == Some("xx") {
            return Err(ProviderError::Auth { message: PROVIDER_BODY.into() });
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
    store: Arc<dyn Store>,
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
    let kept: Arc<dyn Store> = store.clone();
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, data_dir: Some(dir.path().to_path_buf()), ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, store: kept, _dir: dir }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> Client {
        Self::open_in(h, "en").await
    }

    async fn open_in(h: &Harness, locale: &str) -> Client {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": locale, "auth": { "token": h.token } })).await;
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

    // no known ending: the content says what it is, and data nobody knows is refused without naming a folder
    let id = c.request("polymind.meetings.create", json!({ "title": "Endings" })).await["meeting"]["id"].as_str().unwrap().to_string();
    let r = c.request("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "audioBase64": wav, "fileName": "Yeni kayıt" })).await;
    assert!(r["meeting"]["audio"]["name"].as_str().unwrap().ends_with(".wav"), "{r}");
    let x = c.request("polymind.meetings.cancelTranscription", json!({ "id": id })).await;
    assert_eq!(x["cancelled"], true);
    let odd = base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3, 4, 5, 6]);
    let r = c.request_raw("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "audioBase64": odd, "fileName": "x.bin" })).await;
    assert_eq!(r["error"]["details"]["code"], "NOT_AUDIO", "{r}");
}

#[tokio::test]
async fn a_cancel_during_the_start_stops_the_transcription() {
    let h = harness(true).await;
    let mut c = Client::open(&h).await;
    let mut other = Client::open(&h).await;
    use base64::Engine as _;
    let wav = base64::engine::general_purpose::STANDARD.encode([b"RIFF\x24\0\0\0WAVEfmt ".to_vec(), vec![7u8; 4_000_000]].concat());
    // The cancel lands before, during or after the start; whenever it says it cancelled, nothing runs on.
    for _ in 0..6 {
        let id = c.request("polymind.meetings.create", json!({ "title": "Cancel" })).await["meeting"]["id"].as_str().unwrap().to_string();
        let (started, _) = tokio::join!(
            c.request_raw("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "audioBase64": wav, "fileName": "a.wav" })),
            async {
                while other.request("polymind.meetings.cancelTranscription", json!({ "id": id })).await["cancelled"] != true {
                    tokio::task::yield_now().await;
                }
            }
        );
        let m = c.request("polymind.meetings.get", json!({ "id": id })).await;
        assert_eq!(m["meeting"]["status"], "empty", "{m}");
        if started["ok"] != true {
            assert_eq!(started["error"]["details"]["code"], "TRANSCRIPTION_CANCELLED", "{started}");
            assert!(file_names(&h._dir.path().join("meetings").join(&id)).is_empty());
        }
    }
}

/// A silent recording (16 kHz mono, two seconds of zeros) as a WAV file.
fn silent_wav() -> Vec<u8> {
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
    data
}

#[tokio::test]
async fn a_silent_recording_is_no_speech_and_the_upload_limit_fits_one_frame() {
    let h = harness(true).await;
    let mut c = Client::open(&h).await;
    // S2-80: the advertised upload limit, base64-encoded, fits in the connection's frame limit
    let hello_max = 26_214_400u64;
    let caps = c.request("polymind.meetings.capabilities", json!({})).await;
    let up = caps["limits"]["uploadBytes"].as_u64().expect("uploadBytes");
    assert!(up > 1_000_000 && up.div_ceil(3) * 4 < hello_max, "{up}");

    // S1-46 / pm-media: a silent recording is refused before any job starts, with a code the UI words itself
    let id = c.request("polymind.meetings.create", json!({ "title": "Quiet" })).await["meeting"]["id"].as_str().unwrap().to_string();
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(silent_wav());
    let r = c.request_raw("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "audioBase64": b64, "fileName": "quiet.wav" })).await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["details"]["code"], "NO_SPEECH", "{r}");
    // nothing started: the meeting is not left "transcribing"
    let g = c.request("polymind.meetings.get", json!({ "id": id })).await;
    assert_ne!(g["meeting"]["status"], "transcribing", "{g}");
}

impl Client {
    /// The next event (already read or arriving) that `pick` accepts.
    async fn event_where(&mut self, pick: impl Fn(&Value) -> bool) -> Value {
        if let Some(i) = self.events.iter().position(&pick) {
            return self.events.remove(i).unwrap();
        }
        loop {
            let f = self.read().await;
            if f["type"] == "event" && pick(&f) {
                return f;
            }
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }
}

fn summary_event(id: &str, state: &str) -> impl Fn(&Value) -> bool {
    let (id, state) = (id.to_string(), state.to_string());
    move |f: &Value| f["event"] == "polymind.meetings.event" && f["payload"]["kind"] == "summary" && f["payload"]["meetingId"] == id.as_str() && f["payload"]["state"] == state.as_str()
}

#[tokio::test]
async fn a_long_summary_reports_its_parts_and_can_be_cancelled() {
    // S2-112: a chunked summary says "part n of m" per model call, ends with "done"
    let h = harness(true).await;
    let mut a = Client::open(&h).await;
    let sentence = "We decided to launch on Friday and Can will send the deck before the review. ";
    let long = sentence.repeat(14_000 / sentence.len() * 2 + 10);
    let id = a.request("polymind.meetings.create", json!({ "title": "Long", "transcript": long })).await["meeting"]["id"].as_str().unwrap().to_string();
    let s = a.request("polymind.meetings.summarize", json!({ "id": id, "language": "en" })).await;
    assert!(s["meeting"]["summary"]["overview"].is_string(), "{s}");
    let mut parts = vec![];
    while let Some(i) = a.events.iter().position(summary_event(&id, "running")) {
        let e = a.events.remove(i).unwrap();
        parts.push((e["payload"]["part"].as_u64().unwrap(), e["payload"]["parts"].as_u64().unwrap()));
    }
    let n = parts.len() as u64;
    assert!(n >= 3, "two or more pieces and the combining call: {parts:?}");
    assert_eq!(parts, (1..=n).map(|i| (i, n)).collect::<Vec<_>>());
    a.event_where(summary_event(&id, "done")).await;
    // S2-155: the summary's model calls are counted in Usage as "meetings" (the router writes them in the background)
    let mut channels = vec![];
    for _ in 0..100 {
        let u = a.request("sessions.usage", json!({ "range": "30d", "mode": "utc", "projection": "overview" })).await;
        channels = u["aggregates"]["byChannel"].as_array().unwrap().iter().filter_map(|p| p["channel"].as_str().map(str::to_string)).collect::<Vec<_>>();
        if channels.iter().any(|c| c == "meetings") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(channels.iter().any(|c| c == "meetings"), "{channels:?}");
    assert!(!channels.iter().any(|c| c == "chat"), "{channels:?}");

    // a summary that is running can be cancelled from another window; nothing is saved
    let id = a.request("polymind.meetings.create", json!({ "title": "Stuck", "transcript": "HANG-UNTIL-CANCELLED. We met." })).await["meeting"]["id"].as_str().unwrap().to_string();
    let mut b = Client::open(&h).await;
    assert_eq!(b.request("polymind.meetings.cancelSummary", json!({ "id": id })).await["cancelled"], false, "nothing runs yet");
    a.ws.send(WsMsg::Text(json!({ "type": "req", "id": "sum-1", "method": "polymind.meetings.summarize", "params": { "id": id } }).to_string().into())).await.unwrap();
    b.event_where(summary_event(&id, "running")).await;
    // one summary per meeting at a time
    let again = b.request_raw("polymind.meetings.summarize", json!({ "id": id })).await;
    assert_eq!(again["error"]["details"]["code"], "SUMMARY_RUNNING", "{again}");
    assert_eq!(b.request("polymind.meetings.cancelSummary", json!({ "id": id })).await["cancelled"], true);
    let r = loop {
        let f = a.read().await;
        if f["type"] == "res" && f["id"] == "sum-1" {
            break f;
        }
    };
    assert_eq!(r["error"]["details"]["code"], "SUMMARY_CANCELLED", "{r}");
    b.event_where(summary_event(&id, "cancelled")).await;
    let g = b.request("polymind.meetings.get", json!({ "id": id })).await;
    assert!(g["meeting"]["summary"].is_null(), "{g}");
    // and the meeting is free for the next summary
    assert_eq!(b.request("polymind.meetings.cancelSummary", json!({ "id": id })).await["cancelled"], false);
}

fn changed_event(id: &str, reason: &str) -> impl Fn(&Value) -> bool {
    let (id, reason) = (id.to_string(), reason.to_string());
    move |f: &Value| f["event"] == "polymind.meetings.event" && f["payload"]["kind"] == "changed" && f["payload"]["meetingId"] == id.as_str() && f["payload"]["reason"] == reason.as_str()
}

/// Files below `dir`, by name.
fn file_names(dir: &std::path::Path) -> Vec<String> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.path().is_dir() {
            out.extend(file_names(&e.path()));
        } else {
            out.push(e.file_name().to_string_lossy().to_string());
        }
    }
    out.sort();
    out
}

async fn transcribed(c: &mut Client, id: &str) -> Value {
    for _ in 0..200 {
        let g = c.request("polymind.meetings.get", json!({ "id": id })).await;
        if g["meeting"]["status"] != "transcribing" {
            return g["meeting"].clone();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the transcription did not end");
}

#[tokio::test]
async fn a_refused_transcription_leaves_the_meeting_as_it_was() {
    let h = harness(true).await;
    let mut c = Client::open(&h).await;
    let mut other = Client::open(&h).await;
    let id = c.request("polymind.meetings.create", json!({ "title": "Kept" })).await["meeting"]["id"].as_str().unwrap().to_string();
    let folder = h._dir.path().join("meetings").join(&id);
    use base64::Engine as _;
    let enc = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let good = enc(b"RIFF\x24\0\0\0WAVEfmt ");
    let call = |b64: &str, model: &str| json!({ "id": id, "models": [model], "audioBase64": b64, "fileName": "a.wav" });

    // refused before anything started: no file, no job
    let r = c.request_raw("polymind.meetings.transcribe", call(&good, "mocktx/nope")).await;
    assert_eq!(r["error"]["details"]["code"], "unknown_model", "{r}");
    assert!(file_names(&folder).is_empty());

    // two windows at once: one file and one job
    let (a, b) = tokio::join!(c.request_raw("polymind.meetings.transcribe", call(&good, "mocktx/whisper")), other.request_raw("polymind.meetings.transcribe", call(&good, "mocktx/whisper")));
    assert_eq!([&a, &b].iter().filter(|r| r["ok"] == true).count(), 1, "{a}\n{b}");
    assert_eq!(transcribed(&mut c, &id).await["status"], "ready");
    other.event_where(changed_event(&id, "transcribed")).await;
    assert_eq!(file_names(&folder), ["a.wav"]);
    assert_eq!(c.request("polymind.media.jobs", json!({})).await["jobs"].as_array().unwrap().len(), 1);

    // a silent file of the same name is refused and does not take the place of the good one
    let r = c.request_raw("polymind.meetings.transcribe", call(&enc(&silent_wav()), "mocktx/whisper")).await;
    assert_eq!(r["error"]["details"]["code"], "NO_SPEECH", "{r}");
    assert_eq!(file_names(&folder), ["a.wav"]);
    // a line typed since then stays when the saved audio is transcribed again
    c.request("polymind.meetings.update", json!({ "id": id, "transcript": "Typed by hand." })).await;
    c.request("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "existingAudio": true })).await;
    let m = transcribed(&mut c, &id).await;
    let texts: Vec<&str> = m["segments"].as_array().unwrap().iter().map(|s| s["text"].as_str().unwrap()).collect();
    assert_eq!(texts.first(), Some(&"Typed by hand."), "{m}");
    assert!(texts.iter().any(|t| t.contains("launch on Friday")), "{m}");
}

/// S2-209: a failed transcription or summary names the model and the kind of failure, in the window's language.
#[tokio::test]
async fn a_failed_model_is_told_without_the_providers_own_answer() {
    let h = harness(true).await;
    let mut en = Client::open(&h).await;
    let mut tr = Client::open_in(&h, "tr").await;
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"RIFF\x24\0\0\0WAVEfmt ");
    let id = en.request("polymind.meetings.create", json!({ "title": "Broken" })).await["meeting"]["id"].as_str().unwrap().to_string();
    en.request("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "language": "xx", "audioBase64": b64, "fileName": "a.wav" })).await;
    let m = transcribed(&mut en, &id).await;
    assert_eq!((&m["errorCode"], &m["error"]), (&json!("TRANSCRIPTION_FAILED"), &json!("transcription failed (mocktx/whisper: its key was not accepted)")));
    let m = transcribed(&mut tr, &id).await;
    assert_eq!(m["error"], "Yazıya dökme başarısız oldu (mocktx/whisper: anahtarı kabul edilmedi)");
    let jobs = en.request("polymind.media.jobs", json!({})).await;
    assert_eq!((&jobs["jobs"][0]["model"], &jobs["jobs"][0]["error"]), (&json!("mocktx/whisper"), &json!("authentication failed: the provider did not accept the key")));
    assert!(!jobs.to_string().contains("4242"));

    let ok = en.request("polymind.meetings.create", json!({ "title": "Fine", "transcript": "We met." })).await["meeting"]["id"].as_str().unwrap().to_string();
    let model = en.request("polymind.meetings.summarize", json!({ "id": ok })).await["meeting"]["summary"]["model"].as_str().unwrap().to_string();
    for (text, code, why_en, why_tr) in [
        ("REFUSED-AT-ONCE", "MODEL_UNREACHABLE", "it refused the request", "isteği reddetti"),
        ("BREAKS-MIDWAY", "MODEL_FAILED", "the provider has a problem right now", "sağlayıcıda şu anda bir sorun var"),
    ] {
        let id = en.request("polymind.meetings.create", json!({ "title": text, "transcript": text })).await["meeting"]["id"].as_str().unwrap().to_string();
        let ask = json!({ "id": id, "model": model });
        let e = en.request_raw("polymind.meetings.summarize", ask.clone()).await["error"].clone();
        let t = tr.request_raw("polymind.meetings.summarize", ask).await["error"].clone();
        assert_eq!((e["details"]["code"].as_str(), t["details"]["code"].as_str()), (Some(code), Some(code)), "{e} {t}");
        assert_eq!(e["message"], format!("the summary failed ({model}: {why_en})"));
        assert_eq!(t["message"], format!("Özet yazılamadı ({model}: {why_tr})"));
        let job = tr.request("polymind.meetings.jobs", json!({ "limit": 1 })).await["jobs"][0].clone();
        assert_eq!((&job["status"], &job["errorCode"], &job["error"]), (&json!("failed"), &json!(code), &t["message"]), "{job}");
    }
}

/// A finished summary that cannot be saved ends as failed in every window, not as one that still runs.
#[tokio::test]
async fn a_summary_that_cannot_be_saved_is_announced_as_failed() {
    let h = harness(true).await;
    let (mut a, mut b) = (Client::open(&h).await, Client::open(&h).await);
    let id = a.request("polymind.meetings.create", json!({ "title": "Lost", "transcript": "WAIT-FOR-GO. We met." })).await["meeting"]["id"].as_str().unwrap().to_string();
    a.ws.send(WsMsg::Text(json!({ "type": "req", "id": "s-1", "method": "polymind.meetings.summarize", "params": { "id": id } }).to_string().into())).await.unwrap();
    b.event_where(summary_event(&id, "running")).await;
    // the record goes while the model writes
    let rows = h.store.kv_list("meetings/").await.unwrap();
    let key = rows.iter().find(|(_, v)| v["id"] == id.as_str() && v["title"] == "Lost").map(|(k, _)| k.clone()).unwrap();
    h.store.kv_delete(&key).await.unwrap();
    GO.add_permits(1);
    b.event_where(summary_event(&id, "failed")).await;
    let r = loop {
        let f = a.read().await;
        if f["type"] == "res" && f["id"] == "s-1" {
            break f;
        }
    };
    assert_eq!(r["ok"], false, "{r}");
    // (the list leaves out the jobs of a meeting that is gone)
    let jobs = h.store.kv_list("meetings/summary-job/").await.unwrap();
    assert_eq!((jobs.len(), &jobs[0].1["status"]), (1, &json!("failed")));
    assert!(!b.events.iter().any(summary_event(&id, "done")));
}

/// S2-155: Studio can list the summaries that run and ran.
#[tokio::test]
async fn summaries_are_listed_as_jobs() {
    let h = harness(true).await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open(&h).await;
    let mut new = vec![];
    for (title, transcript) in [("Done", "We met."), ("Stuck", "HANG-UNTIL-CANCELLED. We met."), ("Empty", "")] {
        new.push(a.request("polymind.meetings.create", json!({ "title": title, "transcript": transcript })).await["meeting"]["id"].as_str().unwrap().to_string());
    }
    // refused before a model was asked: no job
    assert_eq!(a.request_raw("polymind.meetings.summarize", json!({ "id": new[2] })).await["error"]["details"]["code"], "NO_TRANSCRIPT");
    assert_eq!(a.request("polymind.meetings.jobs", json!({})).await["jobs"], json!([]));

    let s = a.request("polymind.meetings.summarize", json!({ "id": new[0] })).await;
    let jobs = a.request("polymind.meetings.jobs", json!({})).await["jobs"].clone();
    assert_eq!(jobs.as_array().unwrap().len(), 1);
    let j = &jobs[0];
    assert_eq!((&j["kind"], &j["status"], &j["meetingId"], &j["prompt"]), (&json!("summary"), &json!("succeeded"), &json!(new[0]), &json!("Done")), "{j}");
    assert_eq!(j["model"], s["meeting"]["summary"]["model"]);
    assert!(j["finishedAt"].as_i64().unwrap() >= j["createdAt"].as_i64().unwrap() && j["error"].is_null(), "{j}");

    // running, then cancelled
    a.ws.send(WsMsg::Text(json!({ "type": "req", "id": "s-1", "method": "polymind.meetings.summarize", "params": { "id": new[1] } }).to_string().into())).await.unwrap();
    b.event_where(summary_event(&new[1], "running")).await;
    let of = |jobs: &Value, id: &str| jobs["jobs"].as_array().unwrap().iter().find(|j| j["meetingId"] == id).cloned().unwrap();
    let j = of(&b.request("polymind.meetings.jobs", json!({})).await, &new[1]);
    assert!(j["status"] == "running" && j["finishedAt"].is_null(), "{j}");
    b.request("polymind.meetings.cancelSummary", json!({ "id": new[1] })).await;
    b.event_where(summary_event(&new[1], "cancelled")).await;
    assert_eq!(of(&b.request("polymind.meetings.jobs", json!({})).await, &new[1])["status"], "cancelled");

    // the app was closed during a summary: the job does not run for ever
    let left = json!({ "id": "left", "meetingId": new[0], "status": "running", "createdAt": 1 });
    h.store.kv_set("meetings/summary-job/left", &left).await.unwrap();
    let jobs = b.request("polymind.meetings.jobs", json!({})).await;
    let j = jobs["jobs"].as_array().unwrap().last().unwrap();
    assert_eq!((&j["id"], &j["status"], &j["errorCode"]), (&json!("left"), &json!("failed"), &json!("SUMMARY_INTERRUPTED")));

    // the jobs of a deleted meeting go with it
    a.request("polymind.meetings.delete", json!({ "id": new[0] })).await;
    let jobs = b.request("polymind.meetings.jobs", json!({})).await;
    assert!(jobs["jobs"].as_array().unwrap().iter().all(|j| j["meetingId"] == new[1].as_str()), "{jobs}");
    assert_eq!(h.store.kv_list("meetings/summary-job/").await.unwrap().len(), 1);
}

/// The lines of an edited transcript are matched outside the write lock: changes saved meanwhile are kept, also to the
/// transcript itself (the later save wins as a whole, never a mix).
#[tokio::test]
async fn changes_saved_during_a_transcript_edit_are_kept() {
    let h = harness(true).await;
    let (mut a, mut b, mut c) = (Client::open(&h).await, Client::open(&h).await, Client::open(&h).await);
    let text = |mark: &str| (0..400).map(|n| format!("[{:02}:{:02}] {mark} line number {n}", n / 60, n % 60)).collect::<Vec<_>>().join("\n");
    let id = a.request("polymind.meetings.create", json!({ "title": "Start", "transcript": text("first") })).await["meeting"]["id"].as_str().unwrap().to_string();
    for round in 0..5 {
        let title = format!("Title {round}");
        let (x, y, z) = tokio::join!(
            a.request("polymind.meetings.update", json!({ "id": id, "transcript": text("mine") })),
            b.request("polymind.meetings.update", json!({ "id": id, "title": title })),
            c.request("polymind.meetings.update", json!({ "id": id, "transcript": text("other") })),
        );
        assert!([&x, &y, &z].iter().all(|r| r["meeting"]["segments"].as_array().unwrap().len() == 400));
        let m = a.request("polymind.meetings.get", json!({ "id": id })).await["meeting"].clone();
        assert_eq!(m["title"], title);
        let lines: Vec<&str> = m["segments"].as_array().unwrap().iter().map(|s| s["text"].as_str().unwrap()).collect();
        assert!(["mine", "other"].iter().any(|w| lines.iter().all(|l| l.starts_with(w))), "{lines:?}");
    }
}

#[tokio::test]
async fn deleting_a_meeting_deletes_its_transcripts_in_studio() {
    let h = harness(true).await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open(&h).await;
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"RIFF\x24\0\0\0WAVEfmt ");
    let mut ids = vec![];
    for title in ["Private", "Other"] {
        let id = a.request("polymind.meetings.create", json!({ "title": title })).await["meeting"]["id"].as_str().unwrap().to_string();
        a.request("polymind.meetings.transcribe", json!({ "id": id, "models": ["mocktx/whisper"], "audioBase64": b64, "fileName": "call.wav" })).await;
        transcribed(&mut a, &id).await;
        ids.push(id);
    }
    b.event_where(changed_event(&ids[0], "created")).await;
    let jobs = a.request("polymind.media.jobs", json!({})).await["jobs"].as_array().unwrap().clone();
    let of = |id: &str| jobs.iter().find(|j| j["prompt"].as_str().unwrap().contains(id)).unwrap()["assets"][0]["path"].as_str().unwrap().to_string();
    let (gone, kept) = (of(&ids[0]), of(&ids[1]));
    a.request("polymind.meetings.delete", json!({ "id": ids[0] })).await;
    b.event_where(changed_event(&ids[0], "deleted")).await;
    assert_eq!(a.request_raw("polymind.media.read", json!({ "path": gone })).await["ok"], false);
    assert!(!std::path::Path::new(&gone).exists());
    assert!(!h._dir.path().join("meetings").join(&ids[0]).exists());
    // the other meeting's transcript is not touched
    assert_eq!(a.request("polymind.media.jobs", json!({})).await["jobs"].as_array().unwrap().len(), 1);
    assert!(std::path::Path::new(&kept).exists());
}

#[tokio::test]
async fn meeting_search_reads_turkish_letters_and_titles_are_one_clean_line() {
    let h = harness(true).await;
    let mut c = Client::open(&h).await;
    let m = c.request("polymind.meetings.create", json!({ "title": "Haftalık İş\n\u{202E}Planı\u{0}", "transcript": "IŞIK açık kaldı." })).await["meeting"].clone();
    assert_eq!(m["title"], "Haftalık İş Planı");
    for q in ["iş", "İŞ", "haftalık", "HAFTALIK", "planı", "PLANI", "ışık", "Işık"] {
        assert_eq!(c.request("polymind.meetings.list", json!({ "query": q })).await["meetings"].as_array().unwrap().len(), 1, "{q}");
        assert_eq!(c.request("transcripts.list", json!({ "query": q })).await["sessions"].as_array().unwrap().len(), 1, "{q}");
    }
    assert!(c.request("polymind.meetings.list", json!({ "query": "yok" })).await["meetings"].as_array().unwrap().is_empty());
    let r = c.request_raw("polymind.meetings.update", json!({ "id": m["id"], "title": "  " })).await;
    assert_eq!(r["error"]["details"]["code"], "TITLE_EMPTY", "{r}");
}
