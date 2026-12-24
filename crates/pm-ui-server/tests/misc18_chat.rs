//! What the windows are told about a chat: a run before its first event, the time in session rows, a team that cannot be
//! asked again, notes about cut files. Over a real UiServer (in-memory store, scripted provider, no network).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

/// Answers "ok" at once; a question with "keep going" is answered only when the run is stopped.
struct Scripted {
    cfg: ProviderConfig,
}

#[async_trait::async_trait]
impl Provider for Scripted {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, req: ChatRequest, cancel: CancellationToken) -> Result<ChatStream, ProviderError> {
        let last_user = req.messages.iter().rev().find(|m| m.role == Role::User).map(|m| m.text()).unwrap_or_default();
        if last_user.contains("keep going") {
            cancel.cancelled().await;
            return Err(ProviderError::Cancelled);
        }
        let events: Vec<Result<StreamEvent, ProviderError>> = vec![Ok(StreamEvent::TextDelta { text: "ok".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })];
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

struct Factory;
impl ProviderFactory for Factory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(Scripted { cfg: cfg.clone() })
    }
}

/// Between the engine and the hub: while `hold` accepts an event, it and all later ones wait. This stretches the
/// milliseconds in which the engine is ahead of the windows for as long as a test needs.
#[derive(Default)]
struct Valve {
    hold: Option<fn(&AgentEvent) -> bool>,
    waiting: Vec<AgentEvent>,
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    store: Arc<SqliteStore>,
    hub: UiEventHub,
    valve: Arc<Mutex<Valve>>,
}

impl Harness {
    fn hold(&self, from: fn(&AgentEvent) -> bool) {
        self.valve.lock().unwrap().hold = Some(from);
    }

    fn release(&self) {
        let mut v = self.valve.lock().unwrap();
        v.hold = None;
        let sink = self.hub.event_sink();
        for e in std::mem::take(&mut v.waiting) {
            sink.emit(e);
        }
    }
}

async fn harness() -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(Factory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] }, checkpoints_enabled: false, ..Default::default() };
    let valve = Arc::new(Mutex::new(Valve::default()));
    let (v, sink) = (valve.clone(), hub.event_sink());
    let events = EventSink::new(move |e| {
        let mut v = v.lock().unwrap();
        if !v.waiting.is_empty() || v.hold.is_some_and(|h| h(&e)) {
            v.waiting.push(e);
        } else {
            sink.emit(e);
        }
    });
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub: hub.clone(), extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, store, hub, valve }
}

struct Client {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness, locale: &str) -> Client {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        assert_eq!(c.read().await["event"], "connect.challenge");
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

    async fn request_raw(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        loop {
            let f = self.read().await;
            if f["type"] == "res" && f["id"] == id.as_str() {
                return f;
            }
            self.events.push_back(f);
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    async fn new_chat(&mut self, label: &str) -> String {
        self.request("sessions.create", json!({ "label": label })).await["key"].as_str().unwrap().to_string()
    }

    async fn send(&mut self, key: &str, text: &str, run: &str) {
        let r = self.request("chat.send", json!({ "sessionKey": key, "message": text, "idempotencyKey": run })).await;
        assert_eq!(r["status"], "started", "{r}");
    }

    /// The state the run ended with: `final`, `aborted` or `error`.
    async fn end_of(&mut self, run: &str) -> String {
        let end = |e: &Value| e["event"] == "chat" && e["payload"]["runId"] == run && matches!(e["payload"]["state"].as_str(), Some("final" | "aborted" | "error"));
        loop {
            if let Some(i) = self.events.iter().position(end) {
                return self.events.remove(i).unwrap()["payload"]["state"].as_str().unwrap().to_string();
            }
            let f = self.read().await;
            self.events.push_back(f);
        }
    }

    async fn history(&mut self, key: &str) -> Value {
        self.request("chat.history", json!({ "sessionKey": key })).await
    }

    /// The notices of a run that ended (its frames were read already).
    fn notices(&self, run: &str) -> Vec<Value> {
        self.events.iter().filter(|e| e["event"] == "agent" && e["payload"]["runId"] == run && e["payload"]["stream"] == "notice").map(|e| e["payload"]["data"].clone()).collect()
    }

    /// The `session.message` event of the stored message `id`.
    async fn message_event(&mut self, id: &str) -> Value {
        let wanted = |e: &Value| e["event"] == "session.message" && e["payload"]["messageId"] == id;
        loop {
            if let Some(i) = self.events.iter().position(wanted) {
                return self.events.remove(i).unwrap()["payload"].clone();
            }
            let f = self.read().await;
            self.events.push_back(f);
        }
    }
}

async fn session_titled(h: &Harness, title: &str) -> SessionMeta {
    h.store.list_sessions(None, true).await.unwrap().into_iter().find(|s| s.title == title).expect("session")
}

/// A chat that reads as running names its run, also before the server has seen the first event of it.
#[tokio::test]
async fn a_run_without_events_yet_is_in_flight_with_no_text() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let key = c.new_chat("In flight").await;
    assert!(c.history(&key).await.get("inFlightRun").is_none());

    h.hold(|_| true);
    c.send(&key, "keep going", "first").await;
    let p = c.history(&key).await;
    assert_eq!(p["sessionInfo"]["hasActiveRun"], true, "{p}");
    assert_eq!((&p["inFlightRun"]["runId"], &p["inFlightRun"]["text"]), (&json!("first"), &json!("")), "{p}");
    assert!(p["inFlightRun"]["startedAt"].as_i64().is_some_and(|t| t > 0), "{p}");

    c.request("chat.abort", json!({ "sessionKey": key })).await;
    h.release();
    assert_eq!(c.end_of("first").await, "aborted");
    let p = c.history(&key).await;
    assert_eq!(p["sessionInfo"]["hasActiveRun"], false, "{p}");
    assert!(p.get("inFlightRun").is_none(), "{p}");
}

/// The row inside a message event carries the stored time. A later one would make the UI refuse the rows that follow,
/// such as the one with a changed model.
#[tokio::test]
async fn the_row_in_a_message_event_has_the_stored_time() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let key = c.new_chat("Times").await;
    let mut meta = session_titled(&h, "Times").await;
    meta.updated_at = meta.created_at - 60_000;
    h.store.upsert_session(&meta).await.unwrap();

    let m = Message::user_text("hello");
    h.store.append_message(&meta.id, &m).await.unwrap();
    h.hub.event_sink().emit(AgentEvent::MessageCompleted { session_id: meta.id.clone(), message: m.clone() });
    let e = c.message_event(&m.id).await;
    assert_eq!(e["session"]["updatedAt"], meta.updated_at, "{e}");
    assert_eq!(e["session"]["key"], key.as_str(), "{e}");

    // a model change does not raise the time, and its row is still not older than the one of the event
    c.request("sessions.patch", json!({ "key": key, "model": "ovh/gpt-oss-120b" })).await;
    let list = c.request("sessions.list", json!({})).await;
    let row = list["sessions"].as_array().unwrap().iter().find(|r| r["key"] == key.as_str()).unwrap().clone();
    assert_eq!(row["model"], "gpt-oss-120b", "{row}");
    assert!(row["updatedAt"].as_i64() >= e["session"]["updatedAt"].as_i64(), "{row}");
}

/// A team with a member that is gone is not asked again, and nothing is removed for it.
#[tokio::test]
async fn a_retry_of_a_team_without_one_of_its_members_removes_nothing() {
    let h = harness().await;
    let mut en = Client::open(&h, "en").await;
    let mut tr = Client::open(&h, "tr").await;
    let scout: AgentProfile = serde_json::from_value(json!({
        "id": "a1", "handle": "scout", "name": "Scout", "target": RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] },
    }))
    .unwrap();
    h.store.upsert_agent(&scout).await.unwrap();
    let key = en.new_chat("Team").await;
    let sid = session_titled(&h, "Team").await.id;
    en.send(&key, "/team @scout : do it", "team").await;
    assert_eq!(en.end_of("team").await, "final");
    let before: Vec<String> = h.store.list_messages(&sid).await.unwrap().into_iter().map(|m| m.id).collect();
    assert_eq!(before.len(), 2);

    let retry = |run: &str, removes: Option<u64>| json!({ "sessionKey": key, "message": "", "idempotencyKey": run, "retryMessageId": before[0], "retryRemoves": removes });
    h.store.delete_agent("a1").await.unwrap();
    // with and without the agreement to remove the old answer
    for (i, removes) in [None, Some(1)].into_iter().enumerate() {
        for (c, text) in [
            (&mut en, "This team cannot be asked again: its member '@scout' no longer exists. Nothing was removed."),
            (&mut tr, "Bu ekibe yeniden sorulamıyor: '@scout' adlı üyesi artık yok. Hiçbir şey silinmedi."),
        ] {
            let r = c.request_raw("chat.send", retry(&format!("gone-{i}"), removes)).await;
            assert_eq!((&r["error"]["details"]["code"], &r["error"]["message"]), (&json!("unknown_team_member"), &json!(text)), "{r}");
        }
    }
    let now: Vec<String> = h.store.list_messages(&sid).await.unwrap().into_iter().map(|m| m.id).collect();
    assert_eq!(now, before);

    // the member is back: the team answers in place
    h.store.upsert_agent(&scout).await.unwrap();
    let r = en.request("chat.send", retry("back", Some(1))).await;
    assert_eq!(en.end_of(r["runId"].as_str().unwrap()).await, "final");
    let after = h.store.list_messages(&sid).await.unwrap();
    assert_eq!((after.len(), &after[0].id, after[1].agent.as_deref()), (2, &before[0], Some("team")));
}

/// S2-300: a team task stored without its members is answered by the chat's own model. Each window is told so in its
/// language, before anything is removed and again in the run.
#[tokio::test]
async fn a_retry_of_a_team_task_without_a_record_says_that_the_chat_answers() {
    let h = harness().await;
    let mut en = Client::open(&h, "en").await;
    let mut tr = Client::open(&h, "tr").await;
    let key = en.new_chat("Old team").await;
    let sid = session_titled(&h, "Old team").await.id;
    let task = Message::user_text("[Team: parallel] do it");
    for m in [&task, &Message::assistant_text("## Team results")] {
        h.store.append_message(&sid, m).await.unwrap();
    }
    let retry = |run: &str, id: &str, removes: Option<u64>| json!({ "sessionKey": key, "message": "", "idempotencyKey": run, "retryMessageId": id, "retryRemoves": removes });
    let texts = [
        "The members of this team were not saved with the task, so only this chat's own model answers it.",
        "Bu ekibin üyeleri görevle birlikte kaydedilmemiş; bu yüzden yalnızca bu sohbetin kendi modeli yanıt verir.",
    ];
    for (c, text) in [(&mut en, texts[0]), (&mut tr, texts[1])] {
        let e = c.request_raw("chat.send", retry("ask", &task.id, None)).await["error"].clone();
        assert_eq!((&e["details"]["code"], &e["details"]["teamUnknown"]), (&json!("retry_removes_messages"), &json!(true)), "{e}");
        assert!(e["message"].as_str().unwrap().ends_with(text), "{e}");
    }
    assert_eq!(h.store.list_messages(&sid).await.unwrap().len(), 2, "nothing is removed yet");

    let r = tr.request("chat.send", retry("yes", &task.id, Some(1))).await;
    assert_eq!((&r["runId"], &r["status"]), (&json!("yes"), &json!("started")), "{r}");
    for (c, text) in [(&mut en, texts[0]), (&mut tr, texts[1])] {
        assert_eq!(c.end_of("yes").await, "final");
        let notes = c.notices("yes");
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!((&notes[0]["code"], &notes[0]["phase"], &notes[0]["message"]), (&json!("team_unknown"), &json!("warning"), &json!(text)));
    }
    let after = h.store.list_messages(&sid).await.unwrap();
    assert_eq!((after.len(), &after[0].id, after[1].text().as_str(), after[1].agent.as_deref()), (2, &task.id, "ok", None));
    assert_eq!(en.history(&key).await["sessionInfo"]["hasActiveRun"], false);

    // a team that is remembered, and a text that only looks a little like a task, say nothing
    let key = en.new_chat("Others").await;
    let sid = session_titled(&h, "Others").await.id;
    en.send(&key, "/team @ovh/gpt-oss-120b : do it", "team").await;
    assert_eq!(en.end_of("team").await, "final");
    let team = h.store.list_messages(&sid).await.unwrap()[0].id.clone();
    let retry = |run: &str, id: &str, removes: u64| json!({ "sessionKey": key, "message": "", "idempotencyKey": run, "retryMessageId": id, "retryRemoves": removes });
    en.request("chat.send", retry("again", &team, 1)).await;
    assert_eq!(en.end_of("again").await, "final");
    assert!(en.notices("again").is_empty());
    let plain = Message::user_text("[Team: blue] is ahead");
    h.store.append_message(&sid, &plain).await.unwrap();
    en.request("chat.send", retry("plain", &plain.id, 0)).await;
    assert_eq!(en.end_of("plain").await, "final");
    assert!(en.notices("plain").is_empty());
}

/// S2-29: the models of a Compare chat and the council answer a stored message again in its place.
#[tokio::test]
async fn a_compare_message_and_a_council_question_are_retried_in_place() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    for (title, text) in [("Compare", "hello"), ("Council", "/council why")] {
        let key = c.new_chat(title).await;
        let mut meta = session_titled(&h, title).await;
        if title == "Compare" {
            meta.kind = SessionKind::Compare;
            meta.compare_models = vec!["ovh/gpt-oss-120b".parse().unwrap(), "ovh/other".parse().unwrap()];
            h.store.upsert_session(&meta).await.unwrap();
        }
        c.send(&key, text, &format!("{title}-1")).await;
        assert_eq!(c.end_of(&format!("{title}-1")).await, "final", "{title}");
        let before = h.store.list_messages(&meta.id).await.unwrap();
        let answers = before.len() - 1;
        assert_eq!(answers, if title == "Compare" { 2 } else { 1 }, "{title}");
        let run = format!("{title}-2");
        let r = c.request("chat.send", json!({ "sessionKey": key, "message": "", "idempotencyKey": run, "retryMessageId": before[0].id, "retryRemoves": answers })).await;
        assert_eq!(r["runId"], run.as_str(), "{r}");
        assert_eq!(c.end_of(&run).await, "final", "{title}");
        let after = h.store.list_messages(&meta.id).await.unwrap();
        assert_eq!((after.len(), &after[0].id), (before.len(), &before[0].id), "{title}: no copy at the end");
        assert!(after[1..].iter().all(|m| before.iter().all(|b| b.id != m.id)), "{title}: new answers");
        let who = |v: &[Message]| {
            let mut w: Vec<_> = v[1..].iter().map(|m| (m.agent.clone(), m.model.clone())).collect();
            w.sort_by_key(|x| format!("{x:?}"));
            w
        };
        assert_eq!(who(&after), who(&before), "{title}: the same models");
    }
}

/// The note at the end of a cut file is in the language of each window, live and in the history.
#[tokio::test]
async fn the_note_of_a_cut_file_follows_each_window() {
    use base64::Engine as _;
    let h = harness().await;
    let mut en = Client::open(&h, "en").await;
    let mut tr = Client::open(&h, "tr").await;
    let key = en.new_chat("Files").await;
    let sid = session_titled(&h, "Files").await.id;
    let m = Message::new(Role::User, vec![ContentPart::File { path: "/x/a.txt".into(), text: "a".repeat(9_000) }]);
    h.store.append_message(&sid, &m).await.unwrap();
    h.hub.event_sink().emit(AgentEvent::MessageCompleted { session_id: sid, message: m.clone() });
    let preview = |m: &Value| {
        let url = m["content"][0]["attachment"]["url"].as_str().unwrap().to_string();
        String::from_utf8(base64::engine::general_purpose::STANDARD.decode(url.rsplit(',').next().unwrap()).unwrap()).unwrap()
    };
    for (c, note) in [(&mut en, "a\n[truncated]"), (&mut tr, "a\n[kısaltıldı]")] {
        let live = c.message_event(&m.id).await;
        assert!(preview(&live["message"]).ends_with(note), "live: {note}");
        let p = c.history(&key).await;
        assert!(preview(&p["messages"][0]).ends_with(note), "history: {note}");
    }
}
