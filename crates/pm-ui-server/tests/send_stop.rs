//! Stop and "is this chat running" in the moments between the engine and the windows, over a real UiServer
//! (in-memory store, scripted provider, no network).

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
    engine: Arc<Engine>,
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

    /// Wait until the engine has ended every run and the end of one is held back.
    async fn ended_unseen(&self) {
        until(|| self.engine.active_runs().is_empty() && self.valve.lock().unwrap().waiting.iter().any(|e| matches!(e, AgentEvent::RunFinished { .. }))).await;
    }
}

async fn until(done: impl Fn() -> bool) {
    for _ in 0..1_000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it did not happen in time");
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
    let deps = UiDeps { engine: engine.clone(), router, store, mcp, gateway: None, tools: Some(tools), gate, hub: hub.clone(), extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, engine, hub, valve }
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

    async fn info(&mut self, key: &str) -> Value {
        self.request("chat.history", json!({ "sessionKey": key })).await["sessionInfo"].clone()
    }
}

/// S2-217: the engine has finished the answer and the windows are not told yet. A Stop then stopped nothing.
#[tokio::test]
async fn a_stop_after_the_run_ended_is_not_answered_as_accepted() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let key = c.new_chat("Late stop").await;
    h.hold(|e| matches!(e, AgentEvent::RunFinished { .. }));
    c.send(&key, "hello", "late").await;
    h.ended_unseen().await;

    for params in [json!({ "sessionKey": key, "runId": "late" }), json!({ "sessionKey": key })] {
        let a = c.request("chat.abort", params).await;
        assert_eq!((&a["aborted"], &a["runIds"]), (&json!(false), &json!([])), "{a}");
    }
    let a = c.request("sessions.abort", json!({ "key": key, "runId": "late" })).await;
    assert_eq!((&a["status"], &a["abortedRunId"]), (&json!("no-active-run"), &Value::Null), "{a}");

    h.release();
    assert_eq!(c.end_of("late").await, "final", "the answer ends as the complete answer it is");
    let p = c.request("chat.history", json!({ "sessionKey": key })).await;
    assert!(!p["messages"].to_string().contains("aborted"), "{p}");
}

/// The other side of S2-217: a run that is going is stopped, also before the windows have heard of it.
#[tokio::test]
async fn a_stop_of_a_going_run_is_accepted_before_its_first_event_too() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let key = c.new_chat("Early stop").await;
    h.hold(|_| true);
    c.send(&key, "keep going", "early").await;
    let a = c.request("chat.abort", json!({ "sessionKey": key, "runId": "early" })).await;
    assert_eq!((&a["aborted"], &a["runIds"]), (&json!(true), &json!(["early"])), "{a}");
    h.release();
    assert_eq!(c.end_of("early").await, "aborted");
}

/// S2-217, background runs: a stop is confirmed for a run that was going, and refused in the window's language after it.
#[tokio::test]
async fn a_background_run_is_stopped_once() {
    let h = harness().await;
    let mut c = Client::open(&h, "tr").await;
    let engine = h.engine.clone();
    let run = tokio::spawn(async move { engine.run_headless_outcome("keep going", None, None, None, None, None).await });
    until(|| !h.engine.headless_runs().is_empty()).await;
    let id = h.engine.headless_runs()[0].0.clone();
    let r = c.request("polymind.workers.stop", json!({ "kind": "run", "id": id })).await;
    assert_eq!(r["stopped"], true, "{r}");
    assert!(run.await.unwrap().unwrap().cancelled);

    let r = c.request_raw("polymind.workers.stop", json!({ "kind": "run", "id": id })).await;
    assert_eq!(r["error"]["details"]["code"], "BACKGROUND_RUN_ENDED", "{r}");
    assert_eq!(r["error"]["message"], "Bu çalıştırma zaten bitti.", "{r}");
}

/// S2-220: files that cannot be sent do not keep `/stop` from stopping the reply.
#[tokio::test]
async fn a_typed_stop_works_with_files_that_cannot_be_sent() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let key = c.new_chat("Stop with files").await;
    let good = json!({ "mimeType": "text/plain", "fileName": "a.txt", "content": "aGk=" });
    let unreadable = json!([{ "mimeType": "text/plain", "fileName": "a.txt", "content": "***" }]);
    let nine = Value::Array(vec![good; 9]);
    for (i, files) in [unreadable, nine].into_iter().enumerate() {
        let (slow, stop) = (format!("slow-{i}"), format!("stop-{i}"));
        c.send(&key, "keep going", &slow).await;
        // any other message with these files is still refused
        let r = c.request_raw("chat.send", json!({ "sessionKey": key, "message": "look at this", "attachments": files, "idempotencyKey": format!("other-{i}") })).await;
        assert_eq!(r["ok"], false, "{r}");
        c.request("chat.send", json!({ "sessionKey": key, "message": "/stop", "attachments": files, "idempotencyKey": stop })).await;
        assert_eq!(c.end_of(&slow).await, "aborted");
        assert_eq!(c.end_of(&stop).await, "final");
    }
}

/// S2-228: the chat reads as running from the moment `chat.send` answers, for a new message and for a retry.
#[tokio::test]
async fn a_chat_is_running_as_soon_as_the_send_is_answered() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let key = c.new_chat("Running").await;
    assert_eq!(c.info(&key).await["hasActiveRun"], false);

    // no event of the run reaches the server's own list
    h.hold(|_| true);
    c.send(&key, "keep going", "first").await;
    let info = c.info(&key).await;
    assert_eq!((&info["hasActiveRun"], &info["activeRunIds"], &info["status"]), (&json!(true), &json!(["first"]), &json!("running")), "{info}");
    c.request("chat.abort", json!({ "sessionKey": key })).await;
    h.release();
    assert_eq!(c.end_of("first").await, "aborted");
    let info = c.info(&key).await;
    assert_eq!((&info["hasActiveRun"], &info["activeRunIds"]), (&json!(false), &json!([])), "{info}");

    let p = c.request("chat.history", json!({ "sessionKey": key })).await;
    let question = p["messages"].as_array().unwrap().iter().find(|m| m["role"] == "user").unwrap()["__openclaw"]["id"].clone();
    h.hold(|_| true);
    let r = c.request("chat.send", json!({ "sessionKey": key, "message": "", "retryMessageId": question, "idempotencyKey": "again" })).await;
    assert_eq!((&r["status"], &r["runId"]), (&json!("started"), &json!("again")), "{r}");
    let info = c.info(&key).await;
    assert_eq!((&info["hasActiveRun"], &info["activeRunIds"]), (&json!(true), &json!(["again"])), "{info}");
    c.request("chat.abort", json!({ "sessionKey": key })).await;
    h.release();
    assert_eq!(c.end_of("again").await, "aborted");
    assert_eq!(c.info(&key).await["hasActiveRun"], false);
}
