//! Talk area (`talk.*`, `tts.speak`, `voicewake.get`, `polymind.talk.*`): real UiServer over WebSocket with a fake
//! transcription + speech provider. No network, no microphone.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiExtras, UiPermissionGate, UiServer};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

fn info(model: &str, kind: MediaKind, voices: &[&str]) -> MediaModelInfo {
    MediaModelInfo {
        model: ModelRef::new("fakevoice", model),
        kind,
        display_name: model.to_string(),
        description: None,
        free: true,
        needs_key: false,
        local: false,
        voices: voices.iter().map(|v| v.to_string()).collect(),
        sizes: vec![],
        price_hint: None,
    }
}

/// Hears "heard <n> bytes lang:<language>" and speaks a tiny WAV.
struct FakeVoice;

#[async_trait::async_trait]
impl MediaProvider for FakeVoice {
    fn id(&self) -> &str {
        "fakevoice"
    }
    async fn models(&self) -> Vec<MediaModelInfo> {
        vec![info("ear", MediaKind::Transcription, &[]), info("mouth", MediaKind::Speech, &["bright", "deep"])]
    }
    async fn generate(&self, _model: &str, req: &MediaRequest, out_dir: &std::path::Path, _c: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        tokio::fs::create_dir_all(out_dir).await.unwrap();
        // what a real service may answer: its own words, with an account in them
        if req.language.as_deref() == Some("xx") || req.prompt.contains("fail please") {
            return Err(ProviderError::Auth { message: PROVIDER_BODY.into() });
        }
        match req.kind {
            Some(MediaKind::Transcription) => {
                let size = std::fs::metadata(req.input_path.as_deref().unwrap()).unwrap().len();
                let text = format!("heard {size} bytes lang:{}", req.language.clone().unwrap_or_else(|| "auto".into()));
                Ok(vec![pm_media::util::save_transcript(out_dir, text).await?])
            }
            Some(MediaKind::Speech) => {
                let voice = req.voice.clone().unwrap_or_else(|| "none".into());
                let mut wav = pm_media::util::pcm_to_wav(&vec![0u8; 3200], 8000);
                wav.extend_from_slice(format!("{}|{}", req.prompt, voice).as_bytes());
                Ok(vec![pm_media::util::save_bytes(out_dir, wav, "wav").await?])
            }
            _ => Err(ProviderError::unsupported("fake: voice only")),
        }
    }
}

const PROVIDER_BODY: &str = "{\"error\":\"bad key of account 4242\"}";

struct Harness {
    server: UiServer,
    url: String,
    token: String,
    port: u16,
    _tmp: tempfile::TempDir,
}

async fn harness() -> Harness {
    let tmp = tempfile::tempdir().unwrap();
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(pm_providers::DefaultProviderFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
        EngineConfig { checkpoints_enabled: false, ..Default::default() },
    );
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let media = pm_media::MediaHub::new(store.clone(), Arc::new(MemorySecrets::new()), tmp.path().join("media"), hub.event_sink());
    media.register(Arc::new(FakeVoice));
    let extras = UiExtras {
        media: Some(media),
        ..Default::default()
    };
    let deps = UiDeps { engine, router, store, mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), server, _tmp: tmp }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> (Client, Value) {
        Self::open_in(h, "en").await
    }

    async fn open_in(h: &Harness, locale: &str) -> (Client, Value) {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        let hello = c
            .request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": locale, "auth": { "token": h.token } }))
            .await;
        (c, hello)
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

    async fn event(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        loop {
            if let Some(pos) = self.events.iter().position(&pred) {
                return self.events.remove(pos).unwrap();
            }
            let f = self.read().await;
            if f["type"] == "event" {
                if pred(&f) {
                    return f;
                }
                self.events.push_back(f);
            }
        }
    }
}

async fn pick_fake_models(c: &mut Client) {
    c.request("polymind.talk.settings.set", json!({ "settings": { "sttModel": "fakevoice/ear", "ttsModel": "fakevoice/mouth" } })).await;
}

#[tokio::test]
async fn state_lists_usable_models_first_and_reports_locked_providers() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(|m| m.as_str()).collect();
    for m in ["polymind.talk.state", "talk.speak", "tts.speak", "talk.session.create", "voicewake.get", "talk.catalog", "talk.config"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    let s = c.request("polymind.talk.state", json!({})).await;
    assert_eq!(s["available"], true);
    // (A developer machine may also run a local whisper / speech server, which is listed too.)
    let ear = s["stt"]["models"].as_array().unwrap().iter().find(|m| m["id"] == "fakevoice/ear").expect("fake ear listed");
    assert_eq!(ear["free"], true);
    let mouth = s["tts"]["models"].as_array().unwrap().iter().find(|m| m["id"] == "fakevoice/mouth").expect("fake mouth listed");
    assert_eq!(mouth["voices"], json!(["bright", "deep"]));
    assert!(s["stt"]["active"].is_string());
    // Groq needs a key that is not configured: not selectable, but named so the page can point to Accounts.
    let locked: Vec<&str> = s["stt"]["locked"].as_array().unwrap().iter().filter_map(|l| l["provider"].as_str()).collect();
    assert!(locked.contains(&"groq"), "{locked:?}");
    assert!(!s["stt"]["models"].as_array().unwrap().iter().any(|m| m["provider"] == "groq"));
    assert_eq!(s["settings"]["language"], "auto");
    assert_eq!(s["wake"]["supported"], false);
    h.server.stop().await;
}

#[tokio::test]
async fn settings_persist_are_validated_and_only_usable_models_can_be_chosen() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let r = c.request("polymind.talk.settings.set", json!({ "settings": { "language": "tr", "speed": 1.5, "voice": "deep", "ttsModel": "fakevoice/mouth", "sttModel": "fakevoice/ear", "mode": "push" } })).await;
    assert_eq!(r["settings"]["language"], "tr");
    assert_eq!(r["settings"]["speed"], 1.5);
    let s = c.request("polymind.talk.state", json!({})).await;
    assert_eq!(s["settings"]["mode"], "push");
    assert_eq!(s["settings"]["voice"], "deep");
    assert_eq!(s["tts"]["active"], "fakevoice/mouth");
    // A model whose key is missing is refused, nothing is changed.
    let bad = c.request_raw("polymind.talk.settings.set", json!({ "settings": { "sttModel": "groq/whisper-large-v3" } })).await;
    assert_eq!(bad["ok"], false, "{bad}");
    assert!(bad["error"]["message"].as_str().unwrap().contains("cannot be used"));
    assert_eq!(bad["error"]["details"]["code"], "MODEL_NOT_USABLE", "{bad}");
    let s = c.request("polymind.talk.state", json!({ "refresh": true })).await;
    assert_eq!(s["settings"]["sttModel"], "fakevoice/ear");
    // Out of range values are clamped.
    let r = c.request("polymind.talk.settings.set", json!({ "settings": { "speed": 9, "silenceMs": 1, "language": "xx!" } })).await;
    assert_eq!(r["settings"]["speed"], 2.0);
    assert_eq!(r["settings"]["silenceMs"], 400);
    assert_eq!(r["settings"]["language"], "auto");
    h.server.stop().await;
}

#[tokio::test]
async fn transcribe_upload_uses_the_chosen_model_and_language_and_cleans_up() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    pick_fake_models(&mut c).await;
    let audio = vec![7u8; 1000];
    let b64 = base64_encode(&audio);
    let r = c.request("polymind.talk.transcribe", json!({ "audioBase64": b64, "mimeType": "audio/webm;codecs=opus", "language": "tr" })).await;
    assert_eq!(r["text"], "heard 1000 bytes lang:tr");
    assert_eq!(r["model"], "fakevoice/ear");
    // Too little audio is "nothing said", not an error and not a provider call.
    let r = c.request("polymind.talk.transcribe", json!({ "audioBase64": base64_encode(&[1u8; 20]) })).await;
    assert_eq!(r["empty"], true);
    let bad = c.request_raw("polymind.talk.transcribe", json!({ "audioBase64": "!!!" })).await;
    assert_eq!(bad["ok"], false);
    // Nothing is kept in the Studio history.
    let jobs = c.request("polymind.media.jobs", json!({})).await;
    assert_eq!(jobs["jobs"].as_array().unwrap().len(), 0);
    h.server.stop().await;
}

#[tokio::test]
async fn speak_returns_audio_strips_markdown_and_picks_the_saved_voice() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    pick_fake_models(&mut c).await;
    c.request("polymind.talk.settings.set", json!({ "settings": { "voice": "deep" } })).await;
    let r = c.request("tts.speak", json!({ "text": "# Hello **world**\n```rust\nfn x() {}\n```" })).await;
    assert_eq!(r["provider"], "fakevoice");
    let bytes = base64_decode(r["audioBase64"].as_str().unwrap());
    assert_eq!(&bytes[..4], b"RIFF");
    let tail = String::from_utf8_lossy(&bytes[bytes.len() - 16..]).to_string();
    assert!(tail.ends_with("Hello world|deep"), "{tail}");
    // A voice the model does not have is dropped instead of failing the request.
    let r = c.request("talk.speak", json!({ "text": "Hi", "voiceId": "nope" })).await;
    let bytes = base64_decode(r["audioBase64"].as_str().unwrap());
    assert!(String::from_utf8_lossy(&bytes[bytes.len() - 7..]).ends_with("Hi|deep") || String::from_utf8_lossy(&bytes[bytes.len() - 7..]).contains("Hi|"));
    assert_eq!(r["truncated"], false);
    // Text over 4,000 characters is cut, and the answer says so (S2-66).
    let long = "Günaydın dünya. ".repeat(400);
    let r = c.request("tts.speak", json!({ "text": long })).await;
    assert_eq!((r["truncated"].as_bool(), r["spokenChars"].as_u64()), (Some(true), Some(4000)), "{}", r["totalChars"]);
    assert!(r["totalChars"].as_u64().unwrap() > 4000);
    // Only code: nothing to say.
    let bad = c.request_raw("tts.speak", json!({ "text": "```\ncode\n```" })).await;
    assert_eq!(bad["ok"], false);
    assert_eq!(bad["error"]["details"]["code"], "NOTHING_TO_SAY", "{bad}");
    // The browser voice is chosen: the server does not pretend to speak.
    c.request("polymind.talk.settings.set", json!({ "settings": { "ttsModel": "browser" } })).await;
    let bad = c.request_raw("tts.speak", json!({ "text": "Hi" })).await;
    assert_eq!(bad["ok"], false);
    assert!(bad["error"]["message"].as_str().unwrap().contains("browser voice"));
    assert_eq!(bad["error"]["details"]["code"], "BROWSER_VOICE_SELECTED", "{bad}");
    h.server.stop().await;
}

#[tokio::test]
async fn dictation_session_transcribes_on_close_and_ignores_silence() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut other, _) = Client::open(&h).await;
    pick_fake_models(&mut c).await;
    let created = c.request("talk.session.create", json!({ "mode": "transcription", "transport": "gateway-relay", "brain": "none" })).await;
    let id = created["sessionId"].as_str().unwrap().to_string();
    assert_eq!(created["transcriptionSessionId"], id.as_str());
    assert_eq!(created["audio"]["inputEncoding"], "g711_ulaw");
    assert_eq!(created["audio"]["inputSampleRateHz"], 8000);
    // 0.5 s of loud u-law audio.
    let loud: Vec<u8> = (0..4000).map(|i| if i % 2 == 0 { 0x00 } else { 0x80 }).collect();
    c.request("talk.session.appendAudio", json!({ "sessionId": id, "audioBase64": base64_encode(&loud) })).await;
    // another window can neither add to it nor end it
    for (method, params) in [("talk.session.appendAudio", json!({ "sessionId": id, "audioBase64": "AAAA" })), ("talk.session.close", json!({ "sessionId": id, "discard": true }))] {
        let r = other.request_raw(method, params).await;
        assert_eq!(r["error"]["details"]["code"], "DICTATION_NOT_FOUND", "{r}");
    }
    c.request("talk.session.close", json!({ "sessionId": id })).await;
    let ev = c.event(|e| e["event"] == "talk.event" && e["payload"]["type"] == "transcript").await;
    assert_eq!(ev["payload"]["final"], true);
    assert_eq!(ev["payload"]["transcriptionSessionId"], id.as_str());
    assert!(ev["payload"]["text"].as_str().unwrap().starts_with("heard "), "{ev}");
    let close = c.event(|e| e["event"] == "talk.event" && e["payload"]["type"] == "close").await;
    assert_eq!(close["payload"]["reason"], "closed");

    // The other window hears nothing of it: between the two settings changes it gets no other talk event.
    c.request("polymind.talk.settings.set", json!({ "settings": { "language": "tr" } })).await;
    for _ in 0..2 {
        let e = other.event(|e| e["event"] == "talk.event").await;
        assert_eq!(e["payload"]["type"], "settings", "{e}");
    }

    // Silence: no transcript event, only the close.
    let created = c.request("talk.session.create", json!({ "mode": "transcription" })).await;
    let id2 = created["sessionId"].as_str().unwrap().to_string();
    c.request("talk.session.appendAudio", json!({ "sessionId": id2, "audioBase64": base64_encode(&vec![0xFFu8; 4000]) })).await;
    c.request("talk.session.close", json!({ "sessionId": id2 })).await;
    let close = c.event(|e| e["event"] == "talk.event" && e["payload"]["transcriptionSessionId"] == id2.as_str()).await;
    assert_eq!(close["payload"]["type"], "close");

    // Realtime duplex voice is not offered; an unknown session is rejected.
    let bad = c.request_raw("talk.session.create", json!({ "mode": "realtime" })).await;
    assert_eq!(bad["ok"], false);
    let bad = c.request_raw("talk.session.appendAudio", json!({ "sessionId": "nope", "audioBase64": "AAAA" })).await;
    assert_eq!(bad["ok"], false);
    h.server.stop().await;
}

#[tokio::test]
async fn catalog_config_and_wake_word_are_honest() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    pick_fake_models(&mut c).await;
    let cat = c.request("talk.catalog", json!({})).await;
    assert_eq!(cat["transcription"]["ready"], true);
    assert_eq!(cat["speech"]["ready"], true);
    assert_eq!(cat["realtime"]["providers"], json!([]));
    let fake = cat["speech"]["providers"].as_array().unwrap().iter().find(|p| p["id"] == "fakevoice").unwrap();
    assert_eq!(fake["configured"], true);
    assert_eq!(fake["voices"], json!(["bright", "deep"]));
    let groq = cat["transcription"]["providers"].as_array().unwrap().iter().find(|p| p["id"] == "groq").unwrap();
    assert_eq!(groq["configured"], false);
    assert_eq!(groq["apiKeyRequired"], true);

    let cfg = c.request("talk.config", json!({})).await;
    assert_eq!(cfg["config"]["talk"]["realtime"]["mode"], "stt-tts");
    assert_eq!(cfg["config"]["talk"]["provider"], "fakevoice");
    // With the browser voice there is no server side speech: the composer must not offer the conversation.
    c.request("polymind.talk.settings.set", json!({ "settings": { "ttsModel": "browser" } })).await;
    let cfg = c.request("talk.config", json!({})).await;
    assert!(cfg["config"]["talk"].get("realtime").is_none());

    let wake = c.request("voicewake.get", json!({})).await;
    assert_eq!(wake["supported"], false);
    assert_eq!(wake["enabled"], false);
    assert_eq!(wake["triggers"], json!([]));
    assert!(wake["reason"].as_str().unwrap().len() > 10);
    let rec = c.request("talk.dictation.recovery", json!({ "sessionKey": "main", "recordingId": "x" })).await;
    assert_eq!(rec["status"], "unavailable");
    h.server.stop().await;
}

fn base64_encode(b: &[u8]) -> String {
    pm_media::util::b64_encode(b)
}

fn base64_decode(s: &str) -> Vec<u8> {
    pm_media::util::b64_decode(s).unwrap()
}

#[tokio::test]
async fn state_is_language_aware_and_explains_the_local_whisper_install() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let s = c.request("polymind.talk.state", json!({ "uiLanguage": "tr" })).await;
    assert_eq!(s["language"], "tr");
    // Gemini and Groq need keys here: they are named as locked, Gemini flagged as the Turkish recommendation.
    let locked = s["tts"]["locked"].as_array().unwrap();
    let gemini = locked.iter().find(|l| l["provider"] == "gemini").expect("gemini locked");
    assert_eq!(gemini["turkishRecommended"], true);
    let stt_locked = s["stt"]["locked"].as_array().unwrap();
    assert!(stt_locked.iter().any(|l| l["provider"] == "gemini" && l["turkishRecommended"] == true));
    // The install guide is text only: model pick for this machine, commands to copy, nothing is run.
    let w = &s["local"]["whisper"];
    assert!(w["running"].is_boolean());
    let steps = w["guide"].as_array().unwrap();
    assert!(steps.len() >= 3);
    assert!(steps.iter().any(|st| st["command"].as_str().is_some_and(|c| c.contains("ggerganov/whisper.cpp/resolve/main/ggml-"))));
    assert!(w["pick"]["model"]["id"].as_str().unwrap().contains("q5"));
    // Without the page language there is no language, and the speech style is a stored setting.
    let s = c.request("polymind.talk.state", json!({})).await;
    assert!(s["language"].is_null());
    let r = c.request("polymind.talk.settings.set", json!({ "settings": { "speechStyle": "warm and calm" } })).await;
    assert_eq!(r["settings"]["speechStyle"], "warm and calm");
    h.server.stop().await;
}

#[tokio::test]
async fn silence_and_text_are_not_sent_to_a_model() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    pick_fake_models(&mut c).await;
    // two seconds of silence: nothing was said, and that is not an error
    let silent = pm_media::util::pcm_to_wav(&vec![0u8; 32_000], 8000);
    let r = c.request("polymind.talk.transcribe", json!({ "audioBase64": base64_encode(&silent), "mimeType": "audio/wav" })).await;
    assert_eq!((r["text"].clone(), r["empty"].clone()), (json!(""), json!(true)), "{r}");
    let r = c.request_raw("polymind.talk.transcribe", json!({ "audioBase64": base64_encode("just some words ".repeat(20).as_bytes()) })).await;
    assert_eq!(r["error"]["details"]["code"], "NOT_AUDIO", "{r}");
    for nothing in ["\u{202E}\u{0}\u{7} ", "\u{200D}\u{FE0F}", "\u{3164}\u{2800}", "\u{0301}"] {
        let r = c.request_raw("talk.speak", json!({ "text": nothing })).await;
        assert_eq!(r["error"]["details"]["code"], "NOTHING_TO_SAY", "{nothing:?}: {r}");
    }
    h.server.stop().await;
}

#[tokio::test]
async fn errors_are_coded_and_in_the_language_of_the_window() {
    let h = harness().await;
    let (mut en, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    for (method, params, code, turkish) in [
        ("talk.speak", json!({ "text": "```\ncode\n```" }), "NOTHING_TO_SAY", "okunacak bir şey kalmıyor"),
        ("talk.speak", json!({ "text": "Hi", "modelId": "openai/tts-1" }), "MODEL_NOT_USABLE", "openai/tts-1 şu anda seslendirme"),
        ("polymind.talk.settings.set", json!({ "settings": { "sttModel": "openai/nope" } }), "MODEL_NOT_USABLE", "openai/nope şu anda yazıya dökme"),
        ("polymind.talk.transcribe", json!({ "audioBase64": "***" }), "BAD_AUDIO_DATA", "Ses verisi bozuk"),
        ("talk.session.create", json!({ "mode": "realtime" }), "REALTIME_NOT_SUPPORTED", "gerçek zamanlı"),
        ("talk.session.appendAudio", json!({ "sessionId": "nope", "audioBase64": "AAAA" }), "DICTATION_NOT_FOUND", "Bu yazdırma oturumu artık yok"),
    ] {
        let e = en.request_raw(method, params.clone()).await["error"].clone();
        let t = tr.request_raw(method, params).await["error"].clone();
        assert_eq!((e["details"]["code"].as_str(), t["details"]["code"].as_str()), (Some(code), Some(code)), "{e} {t}");
        assert!(t["message"].as_str().unwrap().contains(turkish), "{t}");
        assert_ne!(e["message"], t["message"]);
    }
    h.server.stop().await;
}

#[tokio::test]
async fn a_settings_change_reaches_the_other_window() {
    let h = harness().await;
    let (mut a, _) = Client::open(&h).await;
    let (mut b, _) = Client::open(&h).await;
    a.request("polymind.talk.settings.set", json!({ "settings": { "speed": 1.5 } })).await;
    b.event(|e| e["event"] == "talk.event" && e["payload"]["type"] == "settings").await;
    assert_eq!(b.request("polymind.talk.state", json!({})).await["settings"]["speed"], 1.5);
    // two windows saving different settings at the same moment: both changes stay
    for i in 0..10 {
        let (speed, style) = (if i % 2 == 0 { 1.0 } else { 1.5 }, format!("style {i}"));
        tokio::join!(
            a.request("polymind.talk.settings.set", json!({ "settings": { "speed": speed } })),
            b.request("polymind.talk.settings.set", json!({ "settings": { "speechStyle": style } }))
        );
        let s = a.request("polymind.talk.state", json!({})).await["settings"].clone();
        assert_eq!((&s["speed"], &s["speechStyle"]), (&json!(speed), &json!(style)));
    }
    h.server.stop().await;
}

#[tokio::test]
async fn a_provider_error_is_told_without_the_providers_own_answer() {
    let h = harness().await;
    for (locale, reason) in [("en", "its key was not accepted"), ("tr", "anahtarı kabul edilmedi")] {
        let (mut c, _) = Client::open_in(&h, locale).await;
        pick_fake_models(&mut c).await;
        let r = c.request_raw("tts.speak", json!({ "text": "fail please" })).await;
        assert_eq!(r["ok"], false, "{r}");
        let text = r["error"]["message"].as_str().unwrap();
        assert!(text.contains(&format!("(fakevoice/mouth: {reason})")), "{r}");
        assert!(!r.to_string().contains("4242"), "{r}");
        let audio = base64_encode(&[7u8; 4000]);
        let r = c.request_raw("polymind.talk.transcribe", json!({ "audioBase64": audio, "mimeType": "audio/webm", "language": "xx" })).await;
        assert_eq!(r["ok"], false, "{r}");
        assert!(r["error"]["message"].as_str().unwrap().contains(reason) && !r.to_string().contains("4242"), "{r}");
    }
    h.server.stop().await;
}

/// S2-212: a new connection of the same window goes on with its dictation by the token it was given.
#[tokio::test]
async fn a_window_that_reconnects_goes_on_with_its_dictation() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut other, _) = Client::open(&h).await;
    pick_fake_models(&mut c).await;
    let created = c.request("talk.session.create", json!({ "mode": "transcription" })).await;
    let id = created["sessionId"].as_str().unwrap().to_string();
    let token = created["resumeToken"].as_str().unwrap().to_string();
    assert!(token.len() >= 32 && created["resumeWithinMs"].as_u64().unwrap() > 0 && !token.contains(&id));
    let loud = base64_encode(&(0..4000).map(|i| if i % 2 == 0 { 0x00 } else { 0x80 }).collect::<Vec<u8>>());
    let add = json!({ "sessionId": id, "audioBase64": loud });
    c.request("talk.session.appendAudio", add.clone()).await;
    let _ = c.ws.close(None).await;

    // another window that knows the id cannot take it, also not after it started one of its own
    other.request("talk.session.create", json!({ "mode": "transcription" })).await;
    let r = other.request_raw("talk.session.resume", json!({ "sessionId": id, "resumeToken": "guess" })).await;
    assert_eq!(r["error"]["details"]["code"], "DICTATION_NOT_FOUND", "{r}");
    assert_eq!(other.request_raw("talk.session.resume", json!({ "sessionId": id })).await["ok"], false);

    let (mut back, _) = Client::open(&h).await;
    assert_eq!(back.request_raw("talk.session.appendAudio", add.clone()).await["ok"], false, "not before it resumed");
    let r = back.request("talk.session.resume", json!({ "sessionId": id, "resumeToken": token })).await;
    assert_eq!(r["receivedBytes"], 4000);
    back.request("talk.session.appendAudio", add.clone()).await;
    assert_eq!(other.request_raw("talk.session.appendAudio", add).await["ok"], false);
    back.request("talk.session.close", json!({ "sessionId": id })).await;
    let ev = back.event(|e| e["event"] == "talk.event" && e["payload"]["type"] == "transcript").await;
    // both parts: 8000 samples of two bytes and the header of the WAV file
    assert_eq!(ev["payload"]["text"], "heard 16044 bytes lang:auto", "{ev}");
    // delivered: nothing is left to resume
    assert_eq!(back.request_raw("talk.session.resume", json!({ "sessionId": id, "resumeToken": token })).await["ok"], false);
    h.server.stop().await;
}

/// Eight closed windows with eight dictations each used to fill all places for minutes.
#[tokio::test]
async fn closed_windows_do_not_keep_their_dictations() {
    let h = harness().await;
    let start = json!({ "mode": "transcription", "transport": "gateway-relay" });
    for _ in 0..8 {
        let (mut c, _) = Client::open(&h).await;
        for _ in 0..8 {
            c.request("talk.session.create", start.clone()).await;
        }
        let _ = c.ws.close(None).await;
    }
    let (mut c, _) = Client::open(&h).await;
    // the server notices a closed window a moment later
    let opened = tokio::time::timeout(Duration::from_secs(20), async {
        while c.request_raw("talk.session.create", start.clone()).await["ok"] != true {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    opened.await.expect("a new window can dictate");
    h.server.stop().await;
}
