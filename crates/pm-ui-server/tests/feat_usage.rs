//! Usage page RPCs over the real WebSocket protocol: records written by the real router during a chat are
//! grouped per session / provider / model / day / source; no money figures anywhere.

#![allow(dead_code, unused_variables)]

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
    store: Arc<SqliteStore>,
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
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), gate, server, store }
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
        }
        #[allow(unreachable_code)]
        {
            let _ = what;
            unreachable!()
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

#[allow(clippy::too_many_arguments)] // test row builder: one positional argument per column
fn rec(id: &str, session: Option<&str>, provider: &str, model: &str, input: u64, output: u64, ok: bool, source: &str, at: i64) -> UsageRecord {
    UsageRecord {
        id: id.into(),
        session_id: session.map(str::to_string),
        model: ModelRef { provider: provider.into(), model: model.into() },
        input_tokens: input,
        output_tokens: output,
        cost_usd: 0.0,
        ttft_ms: Some(120),
        duration_ms: 800,
        ok,
        error: if ok { None } else { Some("rate limited".into()) },
        source: source.into(),
        created_at: at,
    }
}

fn no_money(v: &Value) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if k.to_lowercase().contains("cost") || k.to_lowercase().contains("usd") {
                    assert!(x == &json!(0) || x == &json!([]) || x.is_array() && k == "costDaily", "money field {k} = {x}");
                }
                no_money(x);
            }
        }
        Value::Array(a) => a.iter().for_each(no_money),
        _ => {}
    }
}

#[tokio::test]
async fn usage_methods_are_advertised_and_empty_state_is_honest() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["usage.status", "sessions.usage", "sessions.usage.timeseries", "sessions.usage.logs"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    assert!(c.request("usage.status", json!({})).await["providers"].is_array());
    let r = c.request("sessions.usage", json!({ "range": "30d", "mode": "utc", "limit": 50, "projection": "overview" })).await;
    assert_eq!(r["sessions"], json!([]));
    assert_eq!(r["totals"]["totalTokens"], 0);
    assert_eq!(r["overview"]["total"], 0);
    assert_eq!(r["overview"]["hourTokens"].as_array().unwrap().len(), 24);
    assert_eq!(r["overview"]["weekdayTokens"].as_array().unwrap().len(), 7);
    no_money(&r);
}

#[tokio::test]
async fn a_chat_writes_usage_attributed_to_its_session() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let key = "agent:main:main";
    c.request("chat.send", json!({ "sessionKey": key, "message": "hello there", "idempotencyKey": "run-u1" })).await;
    c.collect_run("run-u1").await;
    // the router records usage from a spawned task: wait for it
    let mut r = Value::Null;
    for _ in 0..50 {
        r = c.request("sessions.usage", json!({ "range": "30d", "mode": "utc", "projection": "overview" })).await;
        if r["totals"]["requests"].as_u64().unwrap_or(0) >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let sessions = r["sessions"].as_array().unwrap();
    let main = sessions.iter().find(|s| s["key"] == key).unwrap_or_else(|| panic!("chat session missing from usage: {r}"));
    assert_eq!(main["channel"], "chat");
    assert_eq!(main["agentId"], "main");
    assert!(main["usage"]["messageCounts"]["total"].as_u64().unwrap() >= 2, "{main}");
    assert!(main["usage"]["totalTokens"].as_u64().unwrap() >= 9, "{main}");
    assert_eq!(main["modelProvider"], "ovh");
    no_money(&r);

    // detail views
    let ts = c.request("sessions.usage.timeseries", json!({ "key": key, "range": "30d" })).await;
    assert!(ts["points"].as_array().unwrap().len() >= 2, "{ts}");
    let logs = c.request("sessions.usage.logs", json!({ "key": key, "limit": 1000 })).await;
    assert!(logs["logs"].as_array().unwrap().iter().any(|l| l["content"].as_str().unwrap().starts_with("ovh/")), "{logs}");
}

#[tokio::test]
async fn usage_groups_by_provider_model_day_source_and_filters() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let day = 86_400_000i64;
    let now = pm_types::now_ms();
    let s1 = c.request("sessions.create", json!({ "agentId": "main", "label": "alpha" })).await["key"].as_str().unwrap().to_string();
    let id1 = h.store.list_sessions(None, true).await.unwrap().into_iter().find(|m| m.title == "alpha").map(|m| m.id).unwrap_or_else(|| panic!("alpha session missing"));
    for r in [
        rec("a1", Some(&id1), "groq", "llama-3.3-70b", 100, 50, true, "chat", now - 1000),
        rec("a2", Some(&id1), "groq", "llama-3.3-70b", 10, 0, false, "chat", now - 500),
        rec("a3", Some(&id1), "nvidia", "nemotron", 40, 60, true, "agent", now - day),
        rec("g1", None, "openrouter", "free-model", 7, 3, true, "gateway", now - 2 * day),
        rec("old", None, "groq", "llama-3.3-70b", 999, 999, true, "chat", now - 200 * day),
    ] {
        h.store.record_usage(&r).await.unwrap();
    }
    let p = json!({ "range": "30d", "mode": "utc", "projection": "overview" });
    let r = c.request("sessions.usage", p.clone()).await;
    // the old record is outside the 30 day range
    assert_eq!(r["totals"]["totalTokens"], 100 + 50 + 10 + 40 + 60 + 7 + 3);
    assert_eq!(r["totals"]["requests"], 4);
    assert_eq!(r["totals"]["errors"], 1);
    assert_eq!(r["totals"]["cacheRead"], 0);
    assert_eq!(r["overview"]["total"], 2);
    let agg = &r["aggregates"];
    assert_eq!(agg["messages"]["total"], 4);
    assert_eq!(agg["messages"]["errors"], 1);
    let providers: Vec<&str> = agg["byProvider"].as_array().unwrap().iter().filter_map(|p| p["provider"].as_str()).collect();
    assert_eq!(providers, vec!["groq", "nvidia", "openrouter"]);
    let channels: Vec<&str> = agg["byChannel"].as_array().unwrap().iter().filter_map(|p| p["channel"].as_str()).collect();
    assert!(channels.contains(&"chat") && channels.contains(&"agent") && channels.contains(&"gateway"), "{channels:?}");
    assert_eq!(agg["byModel"][0]["model"], "llama-3.3-70b");
    assert_eq!(agg["byModel"][0]["count"], 2);
    assert!(agg["daily"].as_array().unwrap().len() >= 3);
    assert_eq!(agg["latency"]["count"], 4);
    assert_eq!(r["overview"]["filterOptions"]["provider"], json!(["groq", "nvidia", "openrouter"]));
    // the session without an id is shown as such, never invented
    let keys: Vec<&str> = r["sessions"].as_array().unwrap().iter().filter_map(|s| s["key"].as_str()).collect();
    assert!(keys.contains(&s1.as_str()) && keys.contains(&"usage:unattributed:gateway"), "{keys:?}");
    no_money(&r);

    // query filters
    let r2 = c.request("sessions.usage", json!({ "range": "30d", "mode": "utc", "query": "provider:nvidia" })).await;
    assert_eq!(r2["overview"]["total"], 1);
    let r3 = c.request("sessions.usage", json!({ "range": "30d", "mode": "utc", "query": "has:errors" })).await;
    assert_eq!(r3["overview"]["total"], 1);
    let r4 = c.request("sessions.usage", json!({ "range": "30d", "mode": "utc", "query": "bogus:1" })).await;
    assert_eq!(r4["overview"]["queryWarnings"][0], "Unknown filter: bogus");

    // day selection narrows totals but the calendar keeps every day
    let today = r["aggregates"]["daily"].as_array().unwrap().last().unwrap()["date"].as_str().unwrap().to_string();
    let r5 = c.request("sessions.usage", json!({ "range": "30d", "mode": "utc", "selectedDays": [today.clone()] })).await;
    assert_eq!(r5["totals"]["totalTokens"], 160);
    assert!(r5["aggregates"]["costDaily"].as_array().unwrap().len() >= 3);

    // sorting + paging
    let r6 = c.request("sessions.usage", json!({ "range": "30d", "mode": "utc", "sort": "tokens", "sortDirection": "desc", "limit": 1, "offset": 0 })).await;
    assert_eq!(r6["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(r6["sessions"][0]["key"], s1.as_str());
    assert_eq!(r6["overview"]["total"], 2);

    // single session + unattributed detail
    let one = c.request("sessions.usage", json!({ "range": "30d", "mode": "utc", "key": "usage:unattributed:gateway", "limit": 1 })).await;
    assert_eq!(one["sessions"][0]["usage"]["totalTokens"], 10);
    let ts = c.request("sessions.usage.timeseries", json!({ "key": s1, "range": "30d", "mode": "utc" })).await;
    let pts = ts["points"].as_array().unwrap();
    assert_eq!(pts.len(), 3);
    assert_eq!(pts.last().unwrap()["cumulativeTokens"], 260 - 10 + 10);
    let logs = c.request("sessions.usage.logs", json!({ "key": s1, "limit": 2 })).await;
    let l = logs["logs"].as_array().unwrap();
    assert_eq!(l.len(), 2);
    assert!(l.iter().any(|x| x["content"].as_str().unwrap().contains("rate limited")));
}

/// S2-103: a request the user stopped is counted on its own, not as an error and not hidden among plain successes.
#[tokio::test]
async fn stopped_requests_have_their_own_count() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let now = pm_types::now_ms();
    let mut stopped = rec("s1", None, "groq", "llama-3.3-70b", 10, 4, true, "chat", now - 1000);
    stopped.error = Some(pm_router::USAGE_STOPPED.into());
    for r in [stopped, rec("s2", None, "groq", "llama-3.3-70b", 10, 4, true, "chat", now - 900), rec("s3", None, "groq", "llama-3.3-70b", 10, 0, false, "chat", now - 800)] {
        h.store.record_usage(&r).await.unwrap();
    }
    let r = c.request("sessions.usage", json!({ "range": "30d", "mode": "utc", "projection": "overview" })).await;
    assert_eq!(r["totals"]["requests"], 3);
    assert_eq!(r["totals"]["errors"], 1);
    assert_eq!(r["totals"]["stopped"], 1);
    assert_eq!(r["aggregates"]["messages"]["stopped"], 1);
    assert_eq!(r["aggregates"]["messages"]["errors"], 1);
}
