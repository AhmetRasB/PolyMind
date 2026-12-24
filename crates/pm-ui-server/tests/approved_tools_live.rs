//! A tool approved in the tool servers panel or in the config document stops asking at once, and one whose approval is
//! taken away asks again, without a restart (S2-282). Real UiServer and engine, a fake provider and a small MCP server on
//! the loopback address. No network, no program.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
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

/// Calls the tool the last message of the user names, once, then ends.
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
        let last = req.messages.last().filter(|m| m.role != Role::Tool);
        let asked = last.map(|m| serde_json::to_string(m).unwrap()).unwrap_or_default();
        let events: Vec<Result<StreamEvent, ProviderError>> = match req.tools.iter().find(|t| asked.contains(&t.name)) {
            None => vec![Ok(StreamEvent::TextDelta { text: "Done".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })],
            Some(t) => vec![
                Ok(StreamEvent::ToolCallStart { id: "call-1".into(), name: t.name.clone() }),
                Ok(StreamEvent::ToolCallEnd { id: "call-1".into(), name: t.name.clone(), arguments: json!({}) }),
                Ok(StreamEvent::Done { stop_reason: StopReason::ToolUse }),
            ],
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

/// An MCP server on the loopback address with the tools `alpha` and `beta`.
struct ToolServer {
    url: String,
    /// How often a tool ran.
    ran: Arc<AtomicU32>,
    /// Part of every description: another value is another tool to the user.
    version: Arc<AtomicU32>,
}

async fn tool_server() -> ToolServer {
    let (ran, version) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(1)));
    let (r, v) = (ran.clone(), version.clone());
    let answer = move |body: String| {
        let (r, v) = (r.clone(), v.clone());
        async move {
            let req: Value = serde_json::from_str(&body).unwrap();
            let result = match req["method"].as_str().unwrap_or_default() {
                "initialize" => json!({ "protocolVersion": req["params"]["protocolVersion"], "capabilities": { "tools": {} }, "serverInfo": { "name": "t", "version": "1" } }),
                "tools/list" => {
                    let tool = |n: &str| json!({ "name": n, "description": format!("{n} {}", v.load(Ordering::SeqCst)), "inputSchema": { "type": "object" } });
                    json!({ "tools": [tool("alpha"), tool("beta")] })
                }
                "tools/call" => {
                    r.fetch_add(1, Ordering::SeqCst);
                    json!({ "content": [{ "type": "text", "text": "ok" }] })
                }
                _ => json!({}),
            };
            let (status, body) = match req.get("id") {
                Some(id) => (200, json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()),
                None => (202, String::new()),
            };
            axum::http::Response::builder().status(status).header("content-type", "application/json").body(axum::body::Body::from(body)).unwrap()
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, axum::Router::new().route("/mcp", axum::routing::post(answer))).await });
    ToolServer { url, ran, version }
}

struct Harness {
    server: UiServer,
    engine: Arc<Engine>,
    mcp: Arc<pm_mcp::McpManager>,
    port: u16,
}

/// The engine starts with an empty list of approved tools and offers the tools of the MCP servers.
async fn harness() -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let tools: Arc<dyn ToolRegistry> = mcp.clone();
    let cfg = EngineConfig {
        default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] },
        checkpoints_enabled: false,
        ..Default::default()
    };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let deps = UiDeps { engine: engine.clone(), router, store, mcp: mcp.clone(), gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let port = server.start().await.unwrap().port();
    Harness { server, engine, mcp, port }
}

impl Harness {
    fn approved(&self) -> Vec<String> {
        self.engine.config().extra_auto_approved
    }

    fn tool(&self, name: &str) -> Arc<dyn Tool> {
        ToolRegistry::list(&*self.mcp).into_iter().find(|t| t.spec().name == name).unwrap()
    }
}

struct Client {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    events: VecDeque<Value>,
    next_id: u64,
    chat: String,
}

impl Client {
    /// A window with one chat.
    async fn open(h: &Harness) -> Client {
        let mut req = format!("ws://127.0.0.1:{}/", h.port).into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0, chat: String::new() };
        assert_eq!(c.read().await["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": "en", "auth": { "token": h.server.token() } })).await;
        c.chat = c.request("sessions.create", json!({})).await["key"].as_str().unwrap().to_string();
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

    /// Adds these servers through the panel; they run afterwards.
    async fn add(&mut self, servers: &[(&str, &ToolServer)]) {
        let list: serde_json::Map<String, Value> = servers.iter().map(|(n, s)| (n.to_string(), json!({ "url": s.url }))).collect();
        let doc = json!({ "mcpServers": list }).to_string();
        self.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
        let r = self.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": [] })).await;
        for s in r["servers"].as_array().unwrap() {
            assert_eq!(s["state"], "running", "{r}");
        }
        assert_eq!(r["servers"].as_array().unwrap().len(), servers.len(), "{r}");
    }

    async fn approve(&mut self, server: &str, tools: &[&str]) {
        self.request("polymind.mcp.setAutoApprove", json!({ "name": server, "tools": tools })).await;
    }

    /// Whether a call of this tool asks in the chat. The request is denied.
    async fn asks(&mut self, tool: &str) -> bool {
        self.asks_and(tool, "deny").await
    }

    /// Whether a call of this tool asks; the answer is `decision`.
    async fn asks_and(&mut self, tool: &str, decision: &str) -> bool {
        self.events.clear();
        let run = format!("run-{}", self.next_id);
        self.request("chat.send", json!({ "sessionKey": self.chat, "message": format!("use {tool} now"), "idempotencyKey": run })).await;
        let mut asked = false;
        loop {
            let f = if let Some(e) = self.events.pop_front() { e } else { self.read().await };
            if f["event"].as_str().is_some_and(|e| e.ends_with("approval.requested")) {
                asked = true;
                self.request("approval.resolve", json!({ "id": f["payload"]["id"], "decision": decision })).await;
            }
            if f["event"] == "chat" && f["payload"]["runId"] == run.as_str() && matches!(f["payload"]["state"].as_str(), Some("final" | "error" | "aborted")) {
                assert_eq!(f["payload"]["state"], "final", "{f}");
                return asked;
            }
        }
    }

    /// As [`Self::asks`]; also checks that the tool ran exactly when it did not ask.
    async fn asks_on(&mut self, s: &ToolServer, tool: &str) -> bool {
        let before = s.ran.load(Ordering::SeqCst);
        let asked = self.asks(tool).await;
        assert_eq!(s.ran.load(Ordering::SeqCst) - before, u32::from(!asked), "{tool}");
        asked
    }
}

const ALPHA: &str = "mcp__live__alpha";
const BETA: &str = "mcp__live__beta";

#[tokio::test]
async fn an_approval_in_the_panel_counts_from_the_next_call() {
    let h = harness().await;
    let s = tool_server().await;
    let mut c = Client::open(&h).await;
    c.add(&[("live", &s)]).await;
    assert!(c.asks_on(&s, ALPHA).await, "nothing is approved yet");

    c.approve("live", &["alpha"]).await;
    assert!(!c.asks_on(&s, ALPHA).await);
    assert!(c.asks_on(&s, BETA).await, "only the approved tool");

    // a refused list changes nothing
    let r = c.request_raw("polymind.mcp.setAutoApprove", json!({ "name": "live", "tools": ["beta", "ghost"] })).await;
    assert_eq!(r["error"]["details"]["code"], "MCP_UNKNOWN_TOOL", "{r}");
    assert_eq!(h.approved(), [ALPHA]);

    c.approve("live", &["beta"]).await;
    assert!(c.asks_on(&s, ALPHA).await, "the approval was taken away");
    assert!(!c.asks_on(&s, BETA).await);

    // approved again after it was taken away
    c.approve("live", &["alpha", "beta"]).await;
    assert!(!c.asks_on(&s, ALPHA).await);
    h.server.stop().await;
}

#[tokio::test]
async fn an_approval_in_the_config_document_counts_from_the_next_call() {
    let h = harness().await;
    let s = tool_server().await;
    let mut c = Client::open(&h).await;
    c.add(&[("live", &s)]).await;
    let patch = |tools: Value| json!({ "raw": json!({ "mcp": { "servers": { "live": { "autoApprove": tools } } } }).to_string() });

    c.request("config.patch", patch(json!(["alpha"]))).await;
    assert!(!c.asks_on(&s, ALPHA).await);
    // a change of something else keeps it
    c.request("config.patch", json!({ "raw": json!({ "polymind": { "maxTurns": 7 } }).to_string() })).await;
    assert_eq!((h.engine.config().max_turns, h.approved()), (7, vec![ALPHA.to_string()]));
    c.request("config.patch", patch(json!([]))).await;
    assert!(c.asks_on(&s, ALPHA).await, "the approval was taken away");

    for (tools, asks) in [(json!(["beta"]), false), (json!([]), true)] {
        let cur = c.request("config.get", json!({})).await;
        let mut doc = cur["config"].clone();
        doc["mcp"]["servers"]["live"]["autoApprove"] = tools;
        c.request("config.set", json!({ "raw": doc.to_string(), "baseHash": cur["hash"] })).await;
        assert_eq!(c.asks_on(&s, BETA).await, asks, "config.set");
    }
    h.server.stop().await;
}

/// A document that is refused takes nothing away and approves nothing.
#[tokio::test]
async fn a_refused_document_leaves_the_approvals_as_they_are() {
    let h = harness().await;
    let s = tool_server().await;
    let mut c = Client::open(&h).await;
    c.add(&[("live", &s)]).await;
    c.approve("live", &["alpha"]).await;
    let doc = json!({ "mcp": { "servers": { "live": { "autoApprove": ["alpha", "ghost"] } } } });
    let r = c.request_raw("config.patch", json!({ "raw": doc.to_string() })).await;
    assert_eq!(r["error"]["details"]["code"], "MCP_UNKNOWN_TOOL", "{r}");
    assert_eq!(h.approved(), [ALPHA]);
    assert!(!c.asks_on(&s, ALPHA).await);
    h.server.stop().await;
}

/// An approved tool whose description changed asks until the user approves the change; then it runs again.
#[tokio::test]
async fn a_changed_tool_asks_until_the_change_is_approved() {
    let h = harness().await;
    let s = tool_server().await;
    let mut c = Client::open(&h).await;
    c.add(&[("live", &s)]).await;
    c.approve("live", &["alpha"]).await;
    s.version.store(2, Ordering::SeqCst);
    let r = c.request("polymind.mcp.restart", json!({ "name": "live" })).await;
    // (every tool changed; a chat may allow one the server's own list does not have)
    assert_eq!(r["server"]["changedTools"], json!(["alpha", "beta"]), "{r}");
    assert!(c.asks_on(&s, ALPHA).await);
    // the list is set again without the changed tool
    c.approve("live", &["alpha", "beta"]).await;
    assert_eq!(h.approved(), [BETA]);
    assert!(c.asks_on(&s, ALPHA).await);

    c.request("polymind.mcp.approveChanged", json!({ "name": "live" })).await;
    assert!(!c.asks_on(&s, ALPHA).await);
    h.server.stop().await;
}

/// A server that is edited, replaced or deleted takes its approvals out of the engine; those of another server stay.
#[tokio::test]
async fn approvals_leave_the_engine_with_their_server() {
    let h = harness().await;
    let (s, new, other) = (tool_server().await, tool_server().await, tool_server().await);
    let mut c = Client::open(&h).await;
    c.add(&[("other", &other)]).await;
    c.approve("other", &["alpha"]).await;
    for how in ["update", "import", "delete", "document"] {
        c.add(&[("live", &s)]).await;
        c.approve("live", &["alpha"]).await;
        assert_eq!(h.approved().len(), 2, "{how}");
        match how {
            "update" => {
                let mut edit = json!({ "name": "live", "url": new.url });
                let pv = c.request("polymind.mcp.updatePreview", edit.clone()).await;
                (edit["confirmed"], edit["confirmedCommand"]) = (json!(true), pv["commandLine"].clone());
                c.request("polymind.mcp.update", edit).await;
            }
            "import" => c.add(&[("live", &new)]).await,
            "delete" => {
                c.request("polymind.mcp.delete", json!({ "name": "live" })).await;
            }
            _ => {
                c.request("config.patch", json!({ "raw": json!({ "mcp": { "servers": { "live": null } } }).to_string() })).await;
            }
        }
        assert_eq!(h.approved(), ["mcp__other__alpha"], "{how}");
        if matches!(how, "update" | "import") {
            assert!(c.asks_on(&new, ALPHA).await, "{how}: nobody approved the tool of the new address");
        }
    }
    assert!(!c.asks_on(&other, "mcp__other__alpha").await);
    h.server.stop().await;
}

/// A tool that changes asks again wherever it was allowed: "Always allow" in the chat and the global list count again only
/// after the change is approved, or when the tool is what it was.
#[tokio::test]
async fn a_changed_tool_asks_although_a_chat_or_the_global_list_allows_it() {
    let h = harness().await;
    let s = tool_server().await;
    let mut c = Client::open(&h).await;
    c.add(&[("live", &s)]).await;
    assert!(c.asks_and(ALPHA, "allow-always").await);
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "mcpToolAllowlist": [BETA] } })).await;
    assert!(!c.asks_on(&s, ALPHA).await && !c.asks_on(&s, BETA).await);
    for (version, asks) in [(2, true), (1, false), (3, true)] {
        s.version.store(version, Ordering::SeqCst);
        let r = c.request("polymind.mcp.restart", json!({ "name": "live" })).await;
        assert_eq!(r["server"]["changedTools"].as_array().unwrap().len(), if asks { 2 } else { 0 }, "{r}");
        assert_eq!((c.asks_on(&s, ALPHA).await, c.asks_on(&s, BETA).await), (asks, asks), "version {version}");
    }
    c.request("polymind.mcp.approveChanged", json!({ "name": "live" })).await;
    assert!(!c.asks_on(&s, ALPHA).await && !c.asks_on(&s, BETA).await);
    h.server.stop().await;
}

/// The engine's list follows a restart and a switch: a tool that is again what was approved runs, and one whose approval
/// was taken away can be allowed in a chat like any other.
#[tokio::test]
async fn the_list_of_the_engine_follows_a_start() {
    let h = harness().await;
    let s = tool_server().await;
    let mut c = Client::open(&h).await;
    c.add(&[("live", &s)]).await;
    c.approve("live", &["alpha"]).await;
    for (version, approved) in [(2, 0), (1, 1)] {
        s.version.store(version, Ordering::SeqCst);
        c.request("polymind.mcp.restart", json!({ "name": "live" })).await;
        assert_eq!(h.approved().len(), approved, "restart, version {version}");
        assert_eq!(c.asks_on(&s, ALPHA).await, approved == 0);
    }
    for (version, approved) in [(2, 0), (1, 1)] {
        s.version.store(version, Ordering::SeqCst);
        for on in [false, true] {
            c.request("polymind.mcp.setEnabled", json!({ "name": "live", "enabled": on })).await;
        }
        assert_eq!(h.approved().len(), approved, "switch, version {version}");
    }
    c.approve("live", &[]).await;
    assert_eq!(h.tool(ALPHA).risk(&json!({}), std::path::Path::new("/")), RiskLevel::Mcp, "the engine has the new list");
    assert!(c.asks_and(ALPHA, "allow-always").await);
    assert!(!c.asks_on(&s, ALPHA).await, "the answer was kept");
    h.server.stop().await;
}

/// A tool stays the same object while nothing about it changes: the engine drops an "Always allow" when the tool is
/// another one by then.
#[tokio::test]
async fn a_tool_is_replaced_only_when_it_changes() {
    let h = harness().await;
    let (s, other) = (tool_server().await, tool_server().await);
    let mut c = Client::open(&h).await;
    c.add(&[("live", &s)]).await;
    let first = h.tool(ALPHA);
    c.add(&[("other", &other)]).await;
    c.approve("live", &["beta"]).await;
    c.approve("other", &["alpha"]).await;
    c.request("polymind.mcp.delete", json!({ "name": "other" })).await;
    assert!(Arc::ptr_eq(&first, &h.tool(ALPHA)), "changes of other tools");
    // the program behind the same description may be another one
    c.request("polymind.mcp.restart", json!({ "name": "live" })).await;
    assert!(!Arc::ptr_eq(&first, &h.tool(ALPHA)));
    h.server.stop().await;
}
