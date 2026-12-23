//! In-process end-to-end tests: real UiServer + real Engine + real Router (fake provider, in-memory store)
//! driven by a tokio-tungstenite client that speaks the OpenClaw protocol.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

// ---------------------------------------------------------------- fakes

struct FakeProvider {
    cfg: ProviderConfig,
}

#[async_trait::async_trait]
impl Provider for FakeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        let first_user = req
            .messages
            .iter()
            .find(|m| m.role == Role::User)
            .map(|m| m.parts.iter().filter_map(|p| if let ContentPart::Text { text } = p { Some(text.as_str()) } else { None }).collect::<Vec<_>>().join(""))
            .unwrap_or_default();
        let after_tool = req.messages.last().is_some_and(|m| m.role == Role::Tool);
        let events: Vec<Result<StreamEvent, ProviderError>> = if req.tools.is_empty() {
            // title generation and friends
            vec![Ok(StreamEvent::TextDelta { text: "Greeting".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        } else if after_tool {
            vec![
                Ok(StreamEvent::TextDelta { text: "Done: ".into() }),
                Ok(StreamEvent::TextDelta { text: "all good.".into() }),
                Ok(StreamEvent::Usage { usage: Usage { input_tokens: 5, output_tokens: 4, ..Default::default() } }),
                Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn }),
            ]
        } else {
            let (name, args) = if first_user.starts_with("write") { ("fake_write", json!({ "path": "a.txt" })) } else { ("fake_echo", json!({ "text": "ping" })) };
            vec![
                Ok(StreamEvent::TextDelta { text: "Let me check. ".into() }),
                Ok(StreamEvent::ToolCallStart { id: "call-1".into(), name: name.into() }),
                Ok(StreamEvent::ToolCallEnd { id: "call-1".into(), name: name.into(), arguments: args }),
                Ok(StreamEvent::Done { stop_reason: StopReason::ToolUse }),
            ]
        };
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone() })
    }
}

struct FakeTool {
    name: &'static str,
    risk: RiskLevel,
}

#[async_trait::async_trait]
impl Tool for FakeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: self.name.into(), description: "test tool".into(), input_schema: json!({ "type": "object" }) }
    }
    fn risk(&self, _input: &Value, _cwd: &Path) -> RiskLevel {
        self.risk
    }
    async fn preview(&self, _input: &Value, _cwd: &Path) -> Option<String> {
        (self.risk == RiskLevel::Write).then(|| "--- a/a.txt\n+++ b/a.txt\n@@ -0,0 +1 @@\n+hello\n".to_string())
    }
    async fn call(&self, _input: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput { content: format!("{} ok", self.name), ..Default::default() }
    }
}

struct Harness {
    server: UiServer,
    gate: Arc<UiPermissionGate>,
    url: String,
    token: String,
    port: u16,
    _store: Arc<SqliteStore>,
}

async fn harness() -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![Arc::new(FakeTool { name: "fake_echo", risk: RiskLevel::ReadOnly }), Arc::new(FakeTool { name: "fake_write", risk: RiskLevel::Write })]));
    let cfg = EngineConfig {
        default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] },
        checkpoints_enabled: false,
        ..Default::default()
    };
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
        cfg,
    );
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate: gate.clone(), hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), gate, server, _store: store }
}

/// The settings the user saved (`app/settings`) are back in the engine once the server started; a value that no
/// longer parses keeps the built-in default instead of failing the start.
#[tokio::test]
async fn saved_engine_settings_are_restored_at_start() {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .kv_set("app/settings", &json!({ "maxTurns": 7, "globalInstructions": "Yanıtları Türkçe ver.", "checkpointsEnabled": "not a bool" }))
        .await
        .unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: true, ..Default::default() };
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
        cfg,
    );
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine: engine.clone(), router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { tick_interval_ms: 60_000, ..Default::default() });
    assert_eq!(engine.config().max_turns, 60, "nothing applied before start");
    server.start().await.unwrap();
    let c = engine.config();
    assert_eq!(c.max_turns, 7);
    assert_eq!(c.global_instructions, "Yanıtları Türkçe ver.");
    assert!(c.checkpoints_enabled, "an unreadable saved value keeps the default");
    server.stop().await;
}

// ---------------------------------------------------------------- client

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn connect_raw(h: &Harness, origin: Option<&str>) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
        let mut req = h.url.as_str().into_client_request().unwrap();
        if let Some(o) = origin {
            req.headers_mut().insert("Origin", o.parse().unwrap());
        }
        tokio_tungstenite::connect_async(req).await.map(|(ws, _)| ws)
    }

    async fn open(h: &Harness) -> (Client, Value) {
        let origin = format!("http://127.0.0.1:{}", h.port);
        let ws = Self::connect_raw(h, Some(&origin)).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge", "first frame must be the challenge: {challenge}");
        let hello = c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } })).await;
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

    async fn send_req(&mut self, method: &str, params: Value) -> String {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        id
    }

    /// Returns the `res` payload (panics on error); buffers events seen meanwhile.
    async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    async fn request_raw(&mut self, method: &str, params: Value) -> Value {
        let id = self.send_req(method, params).await;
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

    async fn next_event_where(&mut self, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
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
            let _ = what;
        }
    }

    /// Everything up to and including the terminal chat event of `run` (in arrival order).
    async fn collect_run(&mut self, run: &str) -> Vec<Value> {
        let mut out = Vec::new();
        loop {
            let f = if let Some(e) = self.events.pop_front() { e } else { self.read().await };
            if f["type"] != "event" {
                continue;
            }
            let is_final = f["event"] == "chat" && f["payload"]["runId"] == run && matches!(f["payload"]["state"].as_str(), Some("final" | "error" | "aborted"));
            out.push(f);
            if is_final {
                return out;
            }
        }
    }
}

fn summarize(evs: &[Value]) -> Vec<String> {
    evs.iter()
        .map(|e| match e["event"].as_str().unwrap_or("") {
            "chat" => format!("chat:{}", e["payload"]["state"].as_str().unwrap_or("?")),
            "agent" => format!("agent:{}:{}", e["payload"]["stream"].as_str().unwrap_or("?"), e["payload"]["data"]["phase"].as_str().unwrap_or("")),
            other => other.to_string(),
        })
        .collect()
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn handshake_lists_and_chat_roundtrip() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;

    // hello-ok
    assert_eq!(hello["type"], "hello-ok");
    assert_eq!(hello["protocol"], 4);
    assert_eq!(hello["server"]["controlUiBuildSource"], "configured");
    assert_eq!(hello["auth"]["role"], "operator");
    assert!(hello["auth"]["scopes"].as_array().unwrap().iter().any(|s| s == "operator.admin"));
    assert_eq!(hello["policy"]["tickIntervalMs"], 60_000);
    assert!(hello.get("deviceToken").is_none() && hello["auth"].get("deviceToken").is_none());
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["chat.send", "chat.history", "sessions.list", "models.list", "config.get", "approval.resolve"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    assert_eq!(hello["snapshot"]["sessionDefaults"]["mainSessionKey"], "agent:main:main");

    // unknown method
    let r = c.request_raw("does.not.exist", json!({})).await;
    assert_eq!(r["ok"], false);
    assert_eq!(r["error"]["code"], "INVALID_REQUEST");
    assert!(r["error"]["message"].as_str().unwrap().contains("unknown method"));

    // every advertised method is dispatchable (never "unknown method")
    for m in &methods {
        if matches!(*m, "chat.send" | "sessions.create") {
            continue;
        }
        let r = c.request_raw(m, json!({})).await;
        let msg = r["error"]["message"].as_str().unwrap_or("");
        assert!(!msg.contains("unknown method"), "{m} is advertised but not implemented");
    }

    // sessions + models
    let list = c.request("sessions.list", json!({})).await;
    let keys: Vec<&str> = list["sessions"].as_array().unwrap().iter().filter_map(|s| s["key"].as_str()).collect();
    assert!(keys.contains(&"agent:main:main"), "main session missing: {keys:?}");
    let models = c.request("models.list", json!({})).await;
    let ids: Vec<String> = models["models"].as_array().unwrap().iter().map(|m| format!("{}/{}", m["provider"].as_str().unwrap(), m["id"].as_str().unwrap())).collect();
    assert!(ids.iter().any(|i| i == "polymind/auto"), "{ids:?}");
    assert!(ids.iter().any(|i| i.starts_with("pollinations/")), "{ids:?}");

    // chat
    let key = "agent:main:main";
    let ack = c.request("chat.send", json!({ "sessionKey": key, "message": "hello there", "idempotencyKey": "run-1" })).await;
    assert_eq!(ack["runId"], "run-1");
    assert_eq!(ack["status"], "started");
    let evs = c.collect_run("run-1").await;
    let s = summarize(&evs);

    // exactly one terminal chat event, and it is `final`
    let finals: Vec<&Value> = evs.iter().filter(|e| e["event"] == "chat" && matches!(e["payload"]["state"].as_str(), Some("final" | "error" | "aborted"))).collect();
    assert_eq!(finals.len(), 1, "{s:?}");
    assert_eq!(finals[0]["payload"]["state"], "final", "{s:?}");
    assert_eq!(finals[0]["payload"]["sessionKey"], key);

    // events of the run are for run-1 and chat seq is strictly increasing from 0
    let chat: Vec<&Value> = evs.iter().filter(|e| e["event"] == "chat").collect();
    let seqs: Vec<u64> = chat.iter().map(|e| e["payload"]["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[1] > w[0]), "chat seq not increasing: {seqs:?}");
    assert!(chat.iter().any(|e| e["payload"]["state"] == "delta" && e["payload"]["deltaText"].is_string()), "{s:?}");

    // the tool call surfaced as agent tool events, in order start -> result
    let tool_phases: Vec<&str> = evs.iter().filter(|e| e["event"] == "agent" && e["payload"]["stream"] == "tool").filter_map(|e| e["payload"]["data"]["phase"].as_str()).collect();
    let start = tool_phases.iter().position(|p| *p == "start").unwrap_or_else(|| panic!("no tool start: {s:?}"));
    let result = tool_phases.iter().position(|p| *p == "result").unwrap_or_else(|| panic!("no tool result: {s:?}"));
    assert!(start < result);

    // lifecycle start precedes the end
    let lc: Vec<&str> = evs.iter().filter(|e| e["event"] == "agent" && e["payload"]["stream"] == "lifecycle").filter_map(|e| e["payload"]["data"]["phase"].as_str()).collect();
    assert_eq!(lc.first().copied(), Some("start"), "{s:?}");
    assert_eq!(lc.last().copied(), Some("end"), "{s:?}");

    // user message was announced
    assert!(evs.iter().any(|e| e["event"] == "session.message" && e["payload"]["message"]["role"] == "user"), "{s:?}");

    // history
    let hist = c.request("chat.history", json!({ "sessionKey": key })).await;
    let roles: Vec<&str> = hist["messages"].as_array().unwrap().iter().filter_map(|m| m["role"].as_str()).collect();
    assert_eq!(roles, vec!["user", "assistant", "toolResult", "assistant"], "{hist}");
    let last = hist["messages"].as_array().unwrap().last().unwrap();
    let text: String = last["content"].as_array().unwrap().iter().filter_map(|b| b["text"].as_str()).collect();
    assert_eq!(text, "Done: all good.");
    assert_eq!(hist["messages"][1]["content"].as_array().unwrap().iter().filter(|b| b["type"] == "toolCall").count(), 1);
    assert!(hist["sessionInfo"]["key"] == key);
    assert!(hist.get("inFlightRun").is_none());

    // duplicate idempotency key is not a second run
    let dup = c.request("chat.send", json!({ "sessionKey": key, "message": "hello there", "idempotencyKey": "run-1" })).await;
    assert_eq!(dup["runId"], "run-1");
    assert!(matches!(dup["status"].as_str(), Some("in_flight" | "ok")), "{dup}");
    let hist2 = c.request("chat.history", json!({ "sessionKey": key })).await;
    assert_eq!(hist2["messages"].as_array().unwrap().len(), 4);

    h.server.stop().await;
}

#[tokio::test]
async fn approval_roundtrip_allow_and_deny() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let key = "agent:main:main";

    // allow-once
    c.request("chat.send", json!({ "sessionKey": key, "message": "write the file", "idempotencyKey": "run-a" })).await;
    let req = c.next_event_where("plugin approval", |e| e["event"] == "plugin.approval.requested").await;
    let id = req["payload"]["id"].as_str().unwrap().to_string();
    assert!(req["payload"]["request"]["detail"].as_str().unwrap_or("").contains("+hello"), "diff must be in the detail: {req}");
    let listed = c.request("plugin.approval.list", json!({})).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    let res = c.request("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(res["applied"], true);
    let evs = c.collect_run("run-a").await;
    assert!(evs.iter().any(|e| e["event"] == "plugin.approval.resolved"), "{:?}", summarize(&evs));
    let tool_result = evs.iter().find(|e| e["event"] == "agent" && e["payload"]["stream"] == "tool" && e["payload"]["data"]["phase"] == "result").expect("tool result");
    assert_ne!(tool_result["payload"]["data"]["isError"], true, "{tool_result}");
    assert_eq!(c.request("plugin.approval.list", json!({})).await.as_array().unwrap().len(), 0);

    // unknown / replayed id
    let r = c.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(r["ok"], false);
    let r = c.request_raw("approval.resolve", json!({ "id": "nope", "decision": "allow-once" })).await;
    assert_eq!(r["ok"], false);
    assert!(!h.gate.is_pending("nope"));

    // deny
    c.request("chat.send", json!({ "sessionKey": key, "message": "write again", "idempotencyKey": "run-b" })).await;
    let req = c.next_event_where("plugin approval", |e| e["event"] == "plugin.approval.requested").await;
    let id = req["payload"]["id"].as_str().unwrap().to_string();
    c.request("approval.resolve", json!({ "id": id, "decision": "deny" })).await;
    let evs = c.collect_run("run-b").await;
    let tool_result = evs.iter().find(|e| e["event"] == "agent" && e["payload"]["stream"] == "tool" && e["payload"]["data"]["phase"] == "result").expect("tool result");
    assert_eq!(tool_result["payload"]["data"]["isError"], true, "denied tool must report an error: {tool_result}");

    h.server.stop().await;
}

#[tokio::test]
async fn auth_origin_and_host_are_enforced() {
    let h = harness().await;
    let good_origin = format!("http://127.0.0.1:{}", h.port);

    // wrong token -> res error + close
    let ws = Client::connect_raw(&h, Some(&good_origin)).await.unwrap();
    let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
    let _challenge = c.read().await;
    let r = c.request_raw("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "auth": { "token": "wrong" } })).await;
    assert_eq!(r["ok"], false);
    assert_eq!(r["error"]["details"]["code"], "AUTH_TOKEN_MISMATCH");

    // missing token
    let ws = Client::connect_raw(&h, Some(&good_origin)).await.unwrap();
    let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
    let _ = c.read().await;
    let r = c.request_raw("connect", json!({ "minProtocol": 4, "maxProtocol": 4 })).await;
    assert_eq!(r["error"]["details"]["code"], "AUTH_TOKEN_MISSING");

    // requests before connect are refused
    let ws = Client::connect_raw(&h, Some(&good_origin)).await.unwrap();
    let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
    let _ = c.read().await;
    let r = c.request_raw("sessions.list", json!({})).await;
    assert_eq!(r["ok"], false);

    // Origin: missing, foreign, null, other port
    assert!(Client::connect_raw(&h, None).await.is_err(), "missing Origin must be refused");
    assert!(Client::connect_raw(&h, Some("https://evil.example")).await.is_err());
    assert!(Client::connect_raw(&h, Some("null")).await.is_err());
    assert!(Client::connect_raw(&h, Some(&format!("http://127.0.0.1:{}", h.port + 1))).await.is_err());
    assert!(Client::connect_raw(&h, Some("tauri://localhost")).await.is_ok());

    // Host header (DNS rebinding): same socket, foreign Host
    let mut req = h.url.as_str().into_client_request().unwrap();
    req.headers_mut().insert("Origin", good_origin.parse().unwrap());
    req.headers_mut().insert("Host", format!("evil.example:{}", h.port).parse().unwrap());
    assert!(tokio_tungstenite::connect_async(req).await.is_err(), "foreign Host must be refused");

    // the bootstrap JSON never contains the token
    let body = raw_http_get(h.port, "/control-ui-config.json", &format!("127.0.0.1:{}", h.port)).await;
    assert!(body.contains("assistantName"), "{body}");
    assert!(!body.contains(&h.token));
    let foreign = raw_http_get(h.port, "/control-ui-config.json", "evil.example").await;
    assert!(foreign.starts_with("HTTP/1.1 403"), "{foreign}");

    h.server.stop().await;
}

/// Section 6 of the review: connection cap, first frame must be `connect`, repeated bad approvals close the socket,
/// HTTP answers carry no CORS grant and no token.
#[tokio::test]
async fn connection_and_approval_limits() {
    let h = harness().await;
    let good_origin = format!("http://127.0.0.1:{}", h.port);

    // the first request must be `connect`
    let ws = Client::connect_raw(&h, Some(&good_origin)).await.unwrap();
    let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
    let _ = c.read().await;
    let r = c.request_raw("health", json!({})).await;
    assert_eq!(r["ok"], false);
    assert!(matches!(c.ws.next().await, Some(Ok(WsMsg::Close(_))) | None | Some(Err(_))), "the socket must be closed after a bad handshake");

    // ten failed approval.resolve calls close the connection
    let (mut c, _) = Client::open(&h).await;
    let mut closed = false;
    for i in 0..12 {
        let id = c.send_req("approval.resolve", json!({ "id": format!("no-such-{i}"), "decision": "bogus" })).await;
        let _ = id;
        loop {
            match tokio::time::timeout(Duration::from_secs(5), c.ws.next()).await {
                Ok(Some(Ok(WsMsg::Text(t))))
                    if serde_json::from_str::<Value>(&t).map(|v| v["type"] == "res").unwrap_or(false) => break,
                Ok(Some(Ok(WsMsg::Text(_) | WsMsg::Ping(_) | WsMsg::Pong(_)))) => continue,
                _ => {
                    closed = true;
                    break;
                }
            }
        }
        if closed {
            break;
        }
    }
    assert!(closed, "a connection that keeps sending bad approvals must be closed");

    // at most 16 simultaneous signed-in connections; sockets that have not sent the token yet do not count (S2-75,
    // tests/remote.rs idle_sockets_without_the_token_do_not_lock_out_the_real_window)
    let mut open = vec![];
    let mut refused = false;
    for _ in 0..20 {
        let ws = Client::connect_raw(&h, Some(&good_origin)).await.unwrap();
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let _challenge = tokio::time::timeout(Duration::from_secs(5), c.ws.next()).await;
        let hello = json!({ "type": "req", "id": "c1", "method": "connect", "params": { "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } } });
        c.ws.send(WsMsg::Text(hello.to_string().into())).await.unwrap();
        match tokio::time::timeout(Duration::from_secs(5), c.ws.next()).await {
            Ok(Some(Ok(WsMsg::Text(t)))) if t.contains("hello-ok") => open.push(c),
            _ => {
                refused = true;
                break;
            }
        }
    }
    assert!(refused && open.len() <= 16, "the 17th connection must be refused (opened {})", open.len());
    drop(open);

    // plain HTTP: no CORS grant, hardened headers, no token anywhere
    let resp = raw_http_get(h.port, "/control-ui-config.json", &format!("127.0.0.1:{}", h.port)).await.to_ascii_lowercase();
    assert!(!resp.contains("access-control-allow-origin"), "{resp}");
    assert!(resp.contains("cache-control: no-store") && resp.contains("content-security-policy") && resp.contains("x-content-type-options: nosniff"), "{resp}");
    assert!(!resp.contains(&h.token));

    h.server.stop().await;
}

#[tokio::test]
async fn refuses_non_loopback_bind() {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let engine = Engine::new(EngineDeps { router: router.clone(), tools, store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, EngineConfig::default());
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store, mcp, gateway: None, tools: None, gate, hub, extras: Default::default() };
    let cfg = UiConfig { bind: "0.0.0.0".parse().unwrap(), ..Default::default() };
    assert!(UiServer::new(deps, cfg).start().await.is_err());
}

async fn raw_http_get(port: u16, path: &str, host: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    let mut buf = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_string(&mut buf)).await;
    buf
}

/// "Always allow" leaves a grant that the Approvals page lists (and can revoke); every decision lands in the history.
#[tokio::test]
async fn approval_history_and_always_allow_grants() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let key = "agent:main:main";
    assert_eq!(c.request("approval.history", json!({})).await["items"].as_array().unwrap().len(), 0);

    c.request("chat.send", json!({ "sessionKey": key, "message": "write the file", "idempotencyKey": "run-g" })).await;
    let req = c.next_event_where("plugin approval", |e| e["event"] == "plugin.approval.requested").await;
    let id = req["payload"]["id"].as_str().unwrap().to_string();
    let res = c.request("approval.resolve", json!({ "id": id, "decision": "allow-always" })).await;
    assert_eq!(res["approval"]["decision"], "allow-always");
    let _ = c.collect_run("run-g").await;

    let hist = c.request("approval.history", json!({})).await;
    let items = hist["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{hist}");
    assert_eq!(items[0]["id"], id.as_str());
    assert_eq!(items[0]["status"], "allowed");
    assert_eq!(items[0]["source"]["sessionKey"], key);

    let grants = c.request("exec.approval.grants.list", json!({})).await;
    let list = grants["grants"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{grants}");
    assert_eq!(list[0]["mintedByApprovalId"], id.as_str());
    assert!(list[0]["command"].as_str().unwrap().contains("fake_write"), "{grants}");
    // the grant is in the database, so a restart keeps it
    let stored = h._store.list_session_grants().await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].approval_id.as_deref(), Some(id.as_str()));

    let gid = list[0]["grantId"].as_str().unwrap().to_string();
    assert_eq!(c.request("exec.approval.grants.revoke", json!({ "grantId": gid })).await["outcome"], "revoked");
    assert_eq!(c.request("exec.approval.grants.revoke", json!({ "grantId": gid })).await["outcome"], "not-found");
    assert_eq!(c.request("exec.approval.grants.list", json!({})).await["grants"].as_array().unwrap().len(), 0);
    assert!(h._store.list_session_grants().await.unwrap().is_empty());
    h.server.stop().await;
}

/// `stop` closes open windows at once (they run outside axum's graceful shutdown) and returns quickly; a later
/// `start` still turns engine events into chat frames.
#[tokio::test]
async fn stop_closes_sockets_and_restart_keeps_translating() {
    let mut h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let t = std::time::Instant::now();
    h.server.stop().await;
    assert!(t.elapsed() < Duration::from_millis(1000), "stop took {:?}", t.elapsed());
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match c.ws.next().await {
                Some(Ok(WsMsg::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => continue,
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "the open socket was not closed by stop");

    let addr = h.server.start().await.unwrap();
    h.port = addr.port();
    h.url = format!("ws://127.0.0.1:{}/", addr.port());
    let (mut c, _) = Client::open(&h).await;
    c.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "hello again", "idempotencyKey": "run-restart" })).await;
    let evs = c.collect_run("run-restart").await;
    assert!(evs.iter().any(|e| e["event"] == "chat" && e["payload"]["state"] == "final"), "{:?}", summarize(&evs));
    h.server.stop().await;
}

/// qa11 B 1: with YOLO on for every chat, a chat set to Guarded (or taken out of Plan again) still asks before a tool
/// writes.
#[tokio::test]
async fn a_guarded_chat_asks_although_yolo_is_on_globally() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "acknowledgeYolo": true, "patch": { "yolo": true } })).await;
    let ended = |evs: &[Value]| {
        let r = evs.iter().find(|e| e["event"] == "agent" && e["payload"]["stream"] == "tool" && e["payload"]["data"]["phase"] == "result").expect("tool result");
        r["payload"]["data"]["isError"] == true
    };

    // without a choice of its own a chat follows the global setting: nothing is asked
    let free = c.request("sessions.create", json!({ "label": "free" })).await["key"].clone();
    c.request("chat.send", json!({ "sessionKey": free, "message": "write the file", "idempotencyKey": "run-free" })).await;
    let evs = c.collect_run("run-free").await;
    assert!(!evs.iter().any(|e| e["event"] == "plugin.approval.requested") && !ended(&evs), "{:?}", summarize(&evs));

    for (i, chosen) in ["guarded", "read-only"].into_iter().enumerate() {
        // chosen at creation, and for a chat that exists
        for at_create in [true, false] {
            let mut p = json!({ "label": format!("{chosen} {at_create}") });
            if at_create {
                p["permissionMode"] = json!(chosen);
            }
            let key = c.request("sessions.create", p).await["key"].clone();
            if !at_create {
                c.request("sessions.patch", json!({ "key": key, "permissionMode": chosen })).await;
            }
            if chosen == "read-only" {
                c.request("polymind.mode.set", json!({ "sessionKey": key, "mode": "act" })).await;
            }
            let run = format!("run-{i}-{at_create}");
            c.request("chat.send", json!({ "sessionKey": key, "message": "write the file", "idempotencyKey": run })).await;
            let req = c.next_event_where("plugin approval", |e| e["event"] == "plugin.approval.requested").await;
            c.request("approval.resolve", json!({ "id": req["payload"]["id"], "decision": "deny" })).await;
            assert!(ended(&c.collect_run(&run).await), "{run}: the denied tool did not run");
        }
    }
    h.server.stop().await;
}
