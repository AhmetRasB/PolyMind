//! Remote access, desktop core: a phone session over a channel pair (the same flow the relay tunnel uses), the method
//! policy, dangerous approvals that wait for the user at the computer, rate limits, and the `polymind.remote.*` methods
//! over the real loopback WebSocket. No network, no keychain.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_remote_proto::{DeviceGrant, Scope};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{ChannelIo, ChannelPeer, FakeRemote, Principal, UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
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
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| m.parts.iter().filter_map(|p| if let ContentPart::Text { text } = p { Some(text.as_str()) } else { None }).collect::<Vec<_>>().join(""))
            .unwrap_or_default();
        let after_tool = req.messages.last().is_some_and(|m| m.role == Role::Tool);
        let events: Vec<Result<StreamEvent, ProviderError>> = if req.tools.is_empty() {
            vec![Ok(StreamEvent::TextDelta { text: "Greeting".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        } else if after_tool {
            vec![Ok(StreamEvent::TextDelta { text: "Done.".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        } else {
            let name = if first_user.starts_with("danger") {
                "fake_danger"
            } else if first_user.starts_with("write") {
                "fake_write"
            } else {
                "fake_echo"
            };
            vec![
                Ok(StreamEvent::ToolCallStart { id: "call-1".into(), name: name.into() }),
                Ok(StreamEvent::ToolCallEnd { id: "call-1".into(), name: name.into(), arguments: json!({ "path": "a.txt" }) }),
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
    remote: Arc<FakeRemote>,
    gate: Arc<UiPermissionGate>,
    url: String,
    token: String,
    port: u16,
    dir: tempfile::TempDir,
    _store: Arc<SqliteStore>,
}

async fn harness_with(attach: bool) -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![
        Arc::new(FakeTool { name: "fake_echo", risk: RiskLevel::ReadOnly }),
        Arc::new(FakeTool { name: "fake_write", risk: RiskLevel::Write }),
        Arc::new(FakeTool { name: "fake_danger", risk: RiskLevel::Dangerous }),
    ]));
    let cfg = EngineConfig { default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] }, checkpoints_enabled: false, ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let dir = tempfile::tempdir().unwrap();
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate: gate.clone(), hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, data_dir: Some(dir.path().to_path_buf()), ..Default::default() });
    let remote = Arc::new(FakeRemote::new());
    if attach {
        server.attach_remote(remote.clone());
    }
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), gate, server, remote, dir, _store: store }
}

async fn harness() -> Harness {
    harness_with(true).await
}

// ---------------------------------------------------------------- local client (real WebSocket)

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
        let hello = c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": locale, "auth": { "token": h.token } })).await;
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

    async fn next_event_where(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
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

    /// Everything up to and including the terminal chat event of `run`.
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

// ---------------------------------------------------------------- phone client (channel pair, as the relay link serves it)

struct Phone {
    peer: ChannelPeer,
    events: VecDeque<Value>,
    next_id: u64,
    task: tokio::task::JoinHandle<()>,
}

fn grant(scope: Scope, dangerous: bool) -> DeviceGrant {
    DeviceGrant::new(scope, dangerous)
}

impl Phone {
    async fn start(h: &Harness, principal: Principal) -> Phone {
        let (io, peer) = ChannelIo::pair(512);
        let task = tokio::spawn(h.server.serve_session(Box::new(io), principal));
        Phone { peer, events: VecDeque::new(), next_id: 0, task }
    }

    /// Challenge, `connect` (with a wrong token: it must be ignored), hello-ok.
    async fn open(h: &Harness, principal: Principal) -> (Phone, Value) {
        let mut p = Phone::start(h, principal).await;
        let challenge = p.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        let hello = p.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "phone", "version": "0", "platform": "ios", "mode": "webchat" }, "role": "operator", "auth": { "token": "not-the-token" } })).await;
        (p, hello)
    }

    async fn read(&mut self) -> Value {
        let t = tokio::time::timeout(Duration::from_secs(20), self.peer.outbound.recv()).await.expect("timeout waiting for a frame").expect("session ended");
        serde_json::from_str(&t).unwrap()
    }

    async fn send_req(&mut self, method: &str, params: Value) -> String {
        self.next_id += 1;
        let id = format!("p{}", self.next_id);
        self.peer.inbound.send(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string()).await.unwrap();
        id
    }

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

    async fn next_event_where(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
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

    /// Everything that arrives until the line is quiet for `quiet_ms`.
    async fn drain(&mut self, quiet_ms: u64) -> Vec<Value> {
        let mut out: Vec<Value> = self.events.drain(..).collect();
        while let Ok(Some(t)) = tokio::time::timeout(Duration::from_millis(quiet_ms), self.peer.outbound.recv()).await {
            out.push(serde_json::from_str(&t).unwrap());
        }
        out
    }

    /// Waits until the server ended the session; returns the close code.
    async fn closed_with(mut self) -> Option<(u16, String)> {
        while tokio::time::timeout(Duration::from_secs(10), self.peer.outbound.recv()).await.expect("session did not end").is_some() {}
        let _ = (&mut self.task).await;
        self.peer.close_reason()
    }
}

fn dev(id: &str, scope: Scope, dangerous: bool) -> Principal {
    Principal::device(id, format!("Phone {id}"), grant(scope, dangerous))
}

fn tool_result_is_error(evs: &[Value]) -> bool {
    let r = evs.iter().find(|e| e["event"] == "agent" && e["payload"]["stream"] == "tool" && e["payload"]["data"]["phase"] == "result").expect("tool result");
    r["payload"]["data"]["isError"] == true
}

fn error_code(r: &Value) -> String {
    r["error"]["code"].as_str().unwrap_or("").to_string()
}

fn detail_code(r: &Value) -> String {
    r["error"]["details"]["code"].as_str().unwrap_or("").to_string()
}

async fn start_danger_run(local: &mut Client, run: &str) -> String {
    local.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "danger zone", "idempotencyKey": run })).await;
    let req = local.next_event_where(|e| e["event"] == "exec.approval.requested").await;
    assert_eq!(req["payload"]["request"]["risk"], "dangerous", "{req}");
    req["payload"]["id"].as_str().unwrap().to_string()
}

// ---------------------------------------------------------------- the session itself

#[tokio::test]
async fn a_device_session_runs_the_unchanged_handshake_and_hides_local_details() {
    let h = harness().await;
    let (mut local, local_hello) = Client::open(&h).await;
    // loopback hello-ok is what it always was: paths, admin scopes, every method
    let state_dir = h.dir.path().display().to_string();
    assert_eq!(local_hello["snapshot"]["stateDir"], state_dir);
    assert_eq!(local_hello["snapshot"]["bindHost"], "127.0.0.1");
    assert!(local_hello["auth"]["scopes"].as_array().unwrap().iter().any(|s| s == "operator.admin"));
    assert_eq!(local_hello["auth"]["roleAllowsAdmin"], true);
    let local_methods: Vec<&str> = local_hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(local_methods.contains(&"polymind.remote.status") && local_methods.contains(&"config.set") && local_methods.contains(&"polymind.secrets.set"));
    assert!(local_hello["features"]["events"].as_array().unwrap().iter().any(|e| e == "polymind.remote.confirmation"));

    // the phone: wrong token ignored, paths blank, scopes truthful, only what chat may call
    let (mut phone, hello) = Phone::open(&h, dev("t-chat", Scope::Chat, false)).await;
    assert_eq!(hello["type"], "hello-ok");
    for k in ["stateDir", "configPath", "bindHost"] {
        assert_eq!(hello["snapshot"][k], "", "{k} must be blank for a phone");
    }
    assert_eq!(hello["auth"]["scopes"], json!(["operator.read", "operator.write"]));
    assert_eq!(hello["auth"]["roleAllowsAdmin"], false);
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(methods.contains(&"chat.send") && methods.contains(&"chat.history") && methods.contains(&"exec.approval.list"));
    for m in ["approval.resolve", "config.set", "polymind.secrets.set", "polymind.remote.status", "polymind.remote.confirmApproval", "polymind.ide.terminal.open", "polymind.ide.file.write"] {
        assert!(!methods.contains(&m), "{m} must not be advertised to a chat phone");
    }
    let events: Vec<&str> = hello["features"]["events"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(events.contains(&"chat") && !events.contains(&"config.changed") && !events.contains(&"polymind.remote.changed"));
    assert_eq!(phone.request("health", json!({})).await["ok"], true);

    // the session shows up in the connected-clients list as a relay phone
    let paired = local.request("device.pair.list", json!({})).await;
    let remote_entry = paired["paired"].as_array().unwrap().iter().find(|d| d["clientMode"] == "remote").expect("the phone is listed");
    assert_eq!(remote_entry["displayName"], "Phone t-chat (via relay)");
    assert_eq!(remote_entry["deviceId"], "t-chat");
    assert!(h.remote.audit_events().contains(&"connected".to_string()));
    let task = phone.task;
    drop(phone.peer);
    tokio::time::timeout(Duration::from_secs(5), task).await.expect("session ends when the tunnel drops").unwrap();
    assert!(h.remote.audit_events().contains(&"disconnected".to_string()));
}

#[tokio::test]
async fn an_unclassified_method_is_denied_and_audited_whatever_the_scope() {
    let h = harness().await;
    for scope in Scope::ALL {
        let (mut phone, _) = Phone::open(&h, dev("t-x", scope, true)).await;
        let r = phone.request_raw("polymind.brand.new.method", json!({})).await;
        assert_eq!(r["ok"], false);
        assert_eq!(error_code(&r), "REMOTE_METHOD_DENIED");
        assert_eq!(r["error"]["details"]["reason"], "unclassified");
        // a never-remote method is refused too, with the right reason
        let r = phone.request_raw("polymind.secrets.list", json!({})).await;
        assert_eq!(r["error"]["details"]["reason"], "never_remote", "{scope:?}");
        let r = phone.request_raw("polymind.remote.pairing.start", json!({})).await;
        assert_eq!(r["error"]["details"]["reason"], "never_remote", "a phone must not pair other phones");
    }
    let denied = h.remote.audit_rows().into_iter().filter(|a| a.event == "method_denied").count();
    assert!(denied >= 12, "{denied}");
    assert!(h.remote.audit_rows().iter().any(|a| a.event == "method_denied" && a.method.as_deref() == Some("polymind.secrets.list")));
}

#[tokio::test]
async fn read_and_chat_scopes_are_enforced_on_every_request() {
    let h = harness().await;
    let (mut read, _) = Phone::open(&h, dev("t-read", Scope::Read, false)).await;
    assert!(read.request("sessions.list", json!({})).await.is_object());
    let r = read.request_raw("chat.send", json!({ "sessionKey": "agent:main:main", "message": "hi", "idempotencyKey": "x" })).await;
    assert_eq!(r["error"]["details"]["reason"], "scope");
    assert_eq!(r["error"]["details"]["requiredScope"], "chat");
    // permissionMode is the approval policy: never from a phone, even with full scope
    let (mut full, _) = Phone::open(&h, dev("t-full", Scope::Full, true)).await;
    let r = full.request_raw("sessions.patch", json!({ "key": "agent:main:main", "permissionMode": "yolo" })).await;
    assert_eq!(r["error"]["details"]["reason"], "param_permission_mode");
}

// ---------------------------------------------------------------- approvals

#[tokio::test]
async fn a_chat_principal_cannot_resolve_approvals() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let (mut phone, _) = Phone::open(&h, dev("t-chat", Scope::Chat, true)).await;
    let id = start_danger_run(&mut local, "run-chat").await;
    let r = phone.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(error_code(&r), "REMOTE_METHOD_DENIED");
    assert_eq!(r["error"]["details"]["requiredScope"], "approve");
    assert!(h.gate.is_pending(&id), "the engine must still be waiting");
    // it can read the list
    let listed = phone.request("exec.approval.list", json!({})).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    // the user answers at the computer
    local.request("approval.resolve", json!({ "id": id, "decision": "deny" })).await;
    let evs = local.collect_run("run-chat").await;
    assert!(tool_result_is_error(&evs));
}

#[tokio::test]
async fn a_dangerous_approval_stays_pending_until_the_desktop_confirms() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let (mut phone, _) = Phone::open(&h, dev("t-approve", Scope::Approve, false)).await;
    let id = start_danger_run(&mut local, "run-ok").await;
    assert!(phone.next_event_where(|e| e["event"] == "exec.approval.requested").await["payload"]["id"] == id.as_str());

    let r = phone.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(r["ok"], false);
    assert_eq!(error_code(&r), "REMOTE_NEEDS_DESKTOP_CONFIRM", "{r}");
    assert_eq!(detail_code(&r), "REMOTE_NEEDS_DESKTOP_CONFIRM");
    assert!(r["error"]["details"]["expiresAtMs"].as_i64().unwrap() > 0);
    assert!(h.gate.is_pending(&id), "no engine response before the desktop confirms");

    // the desktop is told, with everything the dialog needs
    let ev = local.next_event_where(|e| e["event"] == "polymind.remote.confirmation").await;
    assert_eq!(ev["payload"]["state"], "pending");
    assert_eq!(ev["payload"]["confirmation"]["approvalId"], id.as_str());
    assert_eq!(ev["payload"]["confirmation"]["deviceName"], "Phone t-approve");
    assert_eq!(ev["payload"]["confirmation"]["decision"], "allow-once");
    assert!(ev["payload"]["confirmation"]["summary"].as_str().unwrap().len() > 2);
    // Regression: a tool request without a `detail` field must still send a string (the dialog calls `.trim()` on it).
    assert!(ev["payload"]["confirmation"]["detail"].is_string(), "detail must be a string: {ev}");
    let list = local.request("polymind.remote.pendingConfirmations", json!({})).await;
    assert_eq!(list["confirmations"].as_array().unwrap().len(), 1);
    assert!(list["confirmations"][0]["detail"].is_string(), "detail must be a string in the list too: {list}");
    assert_eq!(local.request("polymind.remote.status", json!({})).await["pendingConfirmations"], 1);
    assert_eq!(local.request("polymind.access.get", json!({})).await["remote"]["pendingConfirmations"], 1);

    // a retry does not create a second dialog and does not count as a failed attempt
    for _ in 0..12 {
        let again = phone.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
        assert_eq!(error_code(&again), "REMOTE_NEEDS_DESKTOP_CONFIRM");
    }
    assert_eq!(local.request("polymind.remote.pendingConfirmations", json!({})).await["confirmations"].as_array().unwrap().len(), 1);
    assert_eq!(phone.request("health", json!({})).await["ok"], true, "the session survives 12 retries");

    // the phone cannot confirm its own request, or even see the list
    for m in ["polymind.remote.confirmApproval", "polymind.remote.pendingConfirmations"] {
        let r = phone.request_raw(m, json!({ "approvalId": id, "confirm": true })).await;
        assert_eq!(r["error"]["details"]["reason"], "never_remote", "{m}");
    }
    assert!(h.gate.is_pending(&id));

    // confirm at the computer: now the engine is answered
    let out = local.request("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": true })).await;
    assert_eq!(out["applied"], true);
    assert!(!h.gate.is_pending(&id));
    let evs = local.collect_run("run-ok").await;
    assert!(!tool_result_is_error(&evs), "the confirmed action must run");
    assert!(local.request("polymind.remote.pendingConfirmations", json!({})).await["confirmations"].as_array().unwrap().is_empty());
    phone.next_event_where(|e| e["event"] == "exec.approval.resolved").await;
    let audit = h.remote.audit_events();
    for ev in ["approval_needs_confirm", "approval_confirmed"] {
        assert!(audit.contains(&ev.to_string()), "{audit:?}");
    }
    assert!(h.remote.audit_rows().iter().any(|a| a.event == "approval_confirmed" && a.approval_id.as_deref() == Some(id.as_str())));
    // the history row names the phone in the shape the UI's closed history schema accepts (kind device + its id);
    // that the computer confirmed it is in the audit row above
    let hist = local.request("approval.history", json!({})).await;
    assert_eq!(hist["items"][0]["resolver"]["kind"], "device");
    assert!(hist["items"][0]["resolver"]["id"].as_str().is_some_and(|i| !i.is_empty()), "{}", hist["items"][0]);
    // S2-37: and by its name, which the history shows instead of the id
    assert_eq!(hist["items"][0]["resolver"]["label"], "Phone t-approve", "{}", hist["items"][0]);
    assert!(hist["items"][0]["resolver"].get("confirmedAtComputer").is_none());
}

#[tokio::test]
async fn a_declined_confirmation_denies_the_engine() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let (mut phone, _) = Phone::open(&h, dev("t-approve", Scope::Full, false)).await;
    let id = start_danger_run(&mut local, "run-no").await;
    let r = phone.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(error_code(&r), "REMOTE_NEEDS_DESKTOP_CONFIRM");
    let out = local.request("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": false })).await;
    assert_eq!(out["declined"], true);
    assert!(!h.gate.is_pending(&id));
    let evs = local.collect_run("run-no").await;
    assert!(tool_result_is_error(&evs), "a declined action must not run");
    assert!(h.remote.audit_events().contains(&"approval_declined".to_string()));
    // nothing left to confirm
    let again = local.request_raw("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": true })).await;
    assert_eq!(detail_code(&again), "REMOTE_CONFIRMATION_NOT_FOUND");
}

#[tokio::test]
async fn an_unanswered_confirmation_times_out_to_deny() {
    let h = harness().await;
    h.server.set_remote_confirm_timeout(Duration::from_millis(300));
    let (mut local, _) = Client::open(&h).await;
    let (mut phone, _) = Phone::open(&h, dev("t-approve", Scope::Approve, false)).await;
    let id = start_danger_run(&mut local, "run-late").await;
    let r = phone.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(error_code(&r), "REMOTE_NEEDS_DESKTOP_CONFIRM");
    let ev = local.next_event_where(|e| e["event"] == "polymind.remote.confirmation" && e["payload"]["state"] == "expired").await;
    assert_eq!(ev["payload"]["approvalId"], id.as_str());
    let evs = local.collect_run("run-late").await;
    assert!(tool_result_is_error(&evs), "no confirmation: the action is denied");
    assert!(!h.gate.is_pending(&id));
    assert!(h.remote.audit_events().contains(&"approval_confirm_expired".to_string()));
    let late = local.request_raw("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": true })).await;
    assert_eq!(late["ok"], false);
}

#[tokio::test]
async fn the_desktop_answering_itself_closes_the_confirmation() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let (mut phone, _) = Phone::open(&h, dev("t-approve", Scope::Approve, false)).await;
    let id = start_danger_run(&mut local, "run-self").await;
    phone.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    local.request("approval.resolve", json!({ "id": id, "decision": "deny" })).await;
    local.next_event_where(|e| e["event"] == "polymind.remote.confirmation" && e["payload"]["state"] == "closed").await;
    assert!(local.request("polymind.remote.pendingConfirmations", json!({})).await["confirmations"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn deny_the_flag_and_non_dangerous_approvals_apply_directly() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    // approveDangerous on the device: the allow applies at once and is audited
    let (mut trusted, _) = Phone::open(&h, dev("t-trusted", Scope::Approve, true)).await;
    let id = start_danger_run(&mut local, "run-flag").await;
    let r = trusted.request("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(r["applied"], true);
    assert!(!tool_result_is_error(&local.collect_run("run-flag").await));
    // S2-186: the dangerous allow has its own event, not the plain "answered an approval"
    let answers = |id: &str| -> Vec<String> { h.remote.audit_rows().into_iter().filter(|a| a.approval_id.as_deref() == Some(id)).map(|a| a.event).collect() };
    assert_eq!(answers(&id), ["approval_dangerous_remote"]);
    // the same phone denying a dangerous action is a plain answer
    let id = start_danger_run(&mut local, "run-flag-deny").await;
    trusted.request("approval.resolve", json!({ "id": id, "decision": "deny" })).await;
    assert!(tool_result_is_error(&local.collect_run("run-flag-deny").await));
    assert_eq!(answers(&id), ["approval_resolved_remote"]);

    // a deny from a phone without the flag applies at once (denying is always safe)
    let (mut plain, _) = Phone::open(&h, dev("t-plain", Scope::Approve, false)).await;
    let id = start_danger_run(&mut local, "run-deny").await;
    plain.request("approval.resolve", json!({ "id": id, "decision": "deny" })).await;
    assert!(tool_result_is_error(&local.collect_run("run-deny").await));
    assert!(local.request("polymind.remote.pendingConfirmations", json!({})).await["confirmations"].as_array().unwrap().is_empty());

    // a non-dangerous approval (an edit with a diff) from an approve phone applies directly
    local.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "write it", "idempotencyKey": "run-edit" })).await;
    let req = local.next_event_where(|e| e["event"] == "plugin.approval.requested").await;
    let id = req["payload"]["id"].as_str().unwrap().to_string();
    assert_eq!(req["payload"]["request"]["severity"], "warning");
    plain.request("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert!(!tool_result_is_error(&local.collect_run("run-edit").await));
    assert_eq!(answers(&id), ["approval_resolved_remote"]);
}

#[tokio::test]
async fn loopback_resolves_a_dangerous_approval_directly() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let id = start_danger_run(&mut local, "run-local").await;
    let r = local.request("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(r["applied"], true);
    assert!(!tool_result_is_error(&local.collect_run("run-local").await));
    assert!(local.request("polymind.remote.pendingConfirmations", json!({})).await["confirmations"].as_array().unwrap().is_empty());
    assert!(!h.remote.audit_events().contains(&"approval_needs_confirm".to_string()));
}

#[tokio::test]
async fn too_many_failed_approvals_close_a_device_session() {
    let h = harness().await;
    let (mut phone, _) = Phone::open(&h, dev("t-bad", Scope::Approve, false)).await;
    let mut ids = Vec::new();
    for i in 0..10 {
        ids.push(phone.send_req("approval.resolve", json!({ "id": format!("nope-{i}"), "decision": "allow-once" })).await);
    }
    let reason = phone.closed_with().await;
    assert_eq!(reason.map(|r| r.0), Some(1008));
}

// ---------------------------------------------------------------- limits and events

#[tokio::test]
async fn requests_are_rate_limited_per_device_but_the_session_survives() {
    let h = harness().await;
    let (mut phone, _) = Phone::open(&h, dev("t-rate", Scope::Read, false)).await;
    let mut ids = Vec::new();
    for _ in 0..320 {
        ids.push(phone.send_req("health", json!({})).await);
    }
    let (mut ok, mut limited) = (0, 0);
    let mut seen = 0;
    while seen < ids.len() {
        let f = phone.read().await;
        if f["type"] != "res" {
            continue;
        }
        seen += 1;
        if f["ok"] == true {
            ok += 1;
        } else {
            assert_eq!(error_code(&f), "REMOTE_RATE_LIMITED");
            assert_eq!(f["error"]["retryable"], true);
            assert!(f["error"]["retryAfterMs"].as_u64().unwrap() > 0);
            limited += 1;
        }
    }
    assert!((200..=240).contains(&ok), "burst of 200 plus a trickle: {ok} ok, {limited} limited");
    assert!(limited >= 80, "{limited}");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(phone.request("health", json!({})).await["ok"], true);
    assert!(h.remote.audit_events().contains(&"rate_limited".to_string()));
}

#[tokio::test]
async fn a_phone_never_receives_settings_or_remote_events() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let (mut phone, _) = Phone::open(&h, dev("t-ev", Scope::Full, false)).await;
    // events a phone must not see, then one it must
    h.server.ctx().emit_event("config.changed", json!({ "reason": "x" }));
    h.server.ctx().emit_event("polymind.accounts.changed", json!({}));
    h.server.ctx().emit_event("polymind.mcp.status", json!({}));
    local.request("polymind.remote.settings.set", json!({ "keepAwake": true })).await;
    local.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "hello", "idempotencyKey": "run-ev" })).await;
    local.collect_run("run-ev").await;
    let seen = phone.drain(300).await;
    let names: Vec<String> = seen.iter().filter_map(|e| e["event"].as_str().map(str::to_string)).collect();
    assert!(names.iter().any(|n| n == "chat"), "chat events flow to a phone: {names:?}");
    for bad in ["config.changed", "polymind.accounts.changed", "polymind.mcp.status", "polymind.remote.changed", "polymind.remote.confirmation", "presence"] {
        assert!(!names.iter().any(|n| n == bad), "{bad} reached a phone: {names:?}");
    }
}

#[tokio::test]
async fn phone_sessions_have_their_own_cap_of_eight() {
    let h = harness().await;
    let mut phones = Vec::new();
    for i in 0..8 {
        phones.push(Phone::open(&h, dev(&format!("t-cap-{i}"), Scope::Read, false)).await.0);
    }
    let ninth = Phone::start(&h, dev("t-cap-9", Scope::Read, false)).await;
    let reason = ninth.closed_with().await;
    assert_eq!(reason.map(|r| r.0), Some(1013));
    // local windows are not affected by phone sessions
    let (mut local, _) = Client::open(&h).await;
    assert_eq!(local.request("health", json!({})).await["ok"], true);
    drop(phones);
}

#[tokio::test]
async fn a_big_message_from_a_phone_closes_the_session() {
    let h = harness().await;
    let (phone, _) = Phone::open(&h, dev("t-big", Scope::Full, false)).await;
    let big = "x".repeat(8 * 1024 * 1024 + 1);
    phone.peer.inbound.send(big).await.unwrap();
    assert_eq!(phone.closed_with().await.map(|r| r.0), Some(1009));
}

// ---------------------------------------------------------------- polymind.remote.* over loopback

#[tokio::test]
async fn remote_methods_drive_the_service_and_emit_changes() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let st = c.request("polymind.remote.status", json!({})).await;
    assert_eq!((st["available"].as_bool(), st["signedIn"].as_bool(), st["link"].as_str()), (Some(true), Some(true), Some("connected")));
    assert_eq!(st["phonesTotal"], 2);
    assert_eq!(c.request("polymind.access.get", json!({})).await["remote"]["signedIn"], true);

    let devices = c.request("polymind.remote.devices.list", json!({})).await["devices"].clone();
    assert_eq!(devices.as_array().unwrap().len(), 2);
    let id = devices[0]["id"].as_str().unwrap().to_string();
    assert_eq!((devices[0]["scope"].as_str(), devices[0]["approveDangerous"].as_bool()), (Some("chat"), Some(false)));

    // choosing a scope never switches the flag on; the flag is only set when given
    let d = c.request("polymind.remote.devices.setScope", json!({ "id": id, "scope": "full" })).await;
    assert_eq!((d["device"]["scope"].as_str(), d["device"]["approveDangerous"].as_bool()), (Some("full"), Some(false)));
    c.next_event_where(|e| e["event"] == "polymind.remote.changed" && e["payload"]["what"] == "devices").await;
    let d = c.request("polymind.remote.devices.setScope", json!({ "id": id, "scope": "approve", "approveDangerous": true })).await;
    assert_eq!(d["device"]["approveDangerous"], true);
    let d = c.request("polymind.remote.devices.setScope", json!({ "id": id, "scope": "chat" })).await;
    assert_eq!(d["device"]["approveDangerous"], false, "a scope below approve cannot keep the flag");
    assert_eq!(c.request_raw("polymind.remote.devices.setScope", json!({ "id": id, "scope": "root" })).await["ok"], false);
    assert_eq!(detail_code(&c.request_raw("polymind.remote.devices.setScope", json!({ "id": "nope", "scope": "chat" })).await), "REMOTE_DEVICE_NOT_FOUND");
    let r = c.request("polymind.remote.devices.rename", json!({ "id": id, "name": "My phone" })).await;
    assert_eq!(r["device"]["name"], "My phone");

    // pairing, scripted
    let offer = c.request("polymind.remote.pairing.start", json!({ "mode": "short_code" })).await["offer"].clone();
    assert!(offer["url"].as_str().unwrap().starts_with("https://polymind-app.agotasoft.com/p#"));
    assert!(offer["shortCode"].is_string());
    let pair_id = offer["pairId"].as_str().unwrap().to_string();
    let mut state = String::new();
    for _ in 0..4 {
        let s = c.request("polymind.remote.pairing.status", json!({ "pairId": pair_id })).await;
        state = s["pairing"]["state"].as_str().unwrap().to_string();
        if state == "needs_approval" {
            assert_eq!(s["pairing"]["candidate"]["comparisonNumber"], "482915");
            break;
        }
    }
    assert_eq!(state, "needs_approval");
    let dev = c.request("polymind.remote.pairing.approve", json!({ "pairId": pair_id })).await;
    assert_eq!((dev["device"]["scope"].as_str(), dev["device"]["approveDangerous"].as_bool()), (Some("chat"), Some(false)), "defaults: chat, no dangerous approvals");
    assert_eq!(c.request("polymind.remote.devices.list", json!({})).await["devices"].as_array().unwrap().len(), 3);
    assert_eq!(detail_code(&c.request_raw("polymind.remote.pairing.start", json!({})).await), "REMOTE_LIMIT_REACHED");

    let settings = c.request("polymind.remote.settings.set", json!({ "closeToTray": false, "keepAwake": true })).await["settings"].clone();
    assert_eq!((settings["closeToTray"].as_bool(), settings["keepAwake"].as_bool()), (Some(false), Some(true)));
    assert_eq!(c.request_raw("polymind.remote.settings.set", json!({ "bogus": 1 })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.remote.settings.set", json!({ "relayUrl": "http://evil.example" })).await["ok"], false);

    let audit = c.request("polymind.remote.audit.list", json!({ "limit": 3 })).await["entries"].clone();
    assert_eq!(audit.as_array().unwrap().len(), 3);
    assert!(audit[0]["id"].as_i64() > audit[1]["id"].as_i64(), "newest first");

    c.request("polymind.remote.devices.revoke", json!({ "id": id })).await;
    assert_eq!(h.remote.revoked_ids(), vec![id]);
    assert_eq!(c.request_raw("polymind.remote.account.delete", json!({})).await["ok"], false, "needs confirm:true");
    c.request("polymind.remote.signOut", json!({})).await;
    assert_eq!(c.request("polymind.remote.status", json!({})).await["signedIn"], false);
}

#[tokio::test]
async fn revoke_and_account_delete_reach_the_activity_list_and_the_page() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let id = c.request("polymind.remote.devices.list", json!({})).await["devices"][0]["id"].as_str().unwrap().to_string();
    c.request("polymind.remote.devices.setScope", json!({ "id": id, "scope": "read" })).await;
    c.request("polymind.remote.devices.revoke", json!({ "id": id })).await;
    let audit = c.request("polymind.remote.audit.list", json!({ "limit": 2 })).await["entries"].clone();
    assert_eq!((audit[0]["event"].as_str(), audit[0]["deviceId"].as_str()), (Some("revoked"), Some(id.as_str())), "{audit}");
    assert_eq!(audit[1]["event"], "scope_changed");
    assert_eq!(detail_code(&c.request_raw("polymind.remote.devices.revoke", json!({ "id": id })).await), "REMOTE_DEVICE_NOT_FOUND");

    // deleting the account empties the activity list too: the page is told to reload it
    c.events.clear();
    c.request("polymind.remote.account.delete", json!({ "confirm": true })).await;
    for what in ["status", "devices", "audit", "pairing"] {
        c.next_event_where(|e| e["event"] == "polymind.remote.changed" && e["payload"]["what"] == what).await;
    }
    assert_eq!(c.request("polymind.remote.audit.list", json!({})).await["entries"], json!([]));
    let st = c.request("polymind.remote.status", json!({})).await;
    assert_eq!((st["signedIn"].as_bool(), st["phonesTotal"].as_u64()), (Some(false), Some(0)));
}

#[tokio::test]
async fn sign_in_follows_the_script() {
    let h = harness_with(false).await;
    h.server.attach_remote(Arc::new(FakeRemote::signed_out()));
    let (mut c, _) = Client::open(&h).await;
    assert_eq!(c.request("polymind.remote.status", json!({})).await["signedIn"], false);
    let p = c.request("polymind.remote.signIn.start", json!({ "method": "github", "acceptTerms": true })).await;
    assert_eq!(p["userCode"], "WDJB-MJHT");
    let rid = p["requestId"].as_str().unwrap().to_string();
    let mut last = Value::Null;
    for _ in 0..4 {
        last = c.request("polymind.remote.signIn.poll", json!({ "requestId": rid })).await;
        if last["status"] == "approved" {
            break;
        }
        assert_eq!(last["status"], "pending");
    }
    assert_eq!(last["status"], "approved");
    assert_eq!(c.request("polymind.remote.status", json!({})).await["signedIn"], true);
}

#[tokio::test]
async fn without_a_remote_service_everything_says_not_available() {
    let h = harness_with(false).await;
    let (mut c, hello) = Client::open(&h).await;
    assert!(hello["features"]["methods"].as_array().unwrap().iter().any(|m| m == "polymind.remote.status"));
    let st = c.request("polymind.remote.status", json!({})).await;
    assert_eq!(st["available"], false);
    assert_eq!(st["signedIn"], false);
    assert_eq!(st["link"], "off");
    assert_eq!(c.request("polymind.remote.devices.list", json!({})).await["devices"], json!([]));
    assert_eq!(c.request("polymind.remote.audit.list", json!({})).await["entries"], json!([]));
    assert_eq!(c.request("polymind.access.get", json!({})).await["remote"]["available"], false);
    for (m, p) in [("polymind.remote.pairing.start", json!({})), ("polymind.remote.signIn.start", json!({ "method": "github" })), ("polymind.remote.signOut", json!({}))] {
        let r = c.request_raw(m, p).await;
        assert_eq!(r["ok"], false);
        assert_eq!(r["error"]["code"], "UNAVAILABLE");
        assert_eq!(detail_code(&r), "REMOTE_UNAVAILABLE", "{m}");
    }
    // a device session still works without a service (the policy does not depend on it)
    let (mut phone, _) = Phone::open(&h, dev("t-null", Scope::Read, false)).await;
    assert_eq!(phone.request("health", json!({})).await["ok"], true);
}

#[tokio::test]
async fn a_scope_change_applies_to_a_live_session_at_once() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    // the fake service holds this device at `chat`, whatever the session started with
    let id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1";
    let (mut phone, hello) = Phone::open(&h, Principal::device(id, "Pixel 8", grant(Scope::Full, false))).await;
    assert_eq!(hello["auth"]["scopes"], json!(["operator.read", "operator.write", "operator.approvals"]), "hello-ok shows the grant the session started with");
    let r = phone.request_raw("polymind.ide.file.write", json!({ "path": "a.txt", "content": "x" })).await;
    assert_eq!(r["error"]["details"]["reason"], "scope", "the live grant (chat) wins: {r}");
    local.request("polymind.remote.devices.setScope", json!({ "id": id, "scope": "full" })).await;
    let r = phone.request_raw("polymind.ide.file.write", json!({ "path": "a.txt", "content": "x" })).await;
    assert_ne!(error_code(&r), "REMOTE_METHOD_DENIED", "now allowed by scope (it fails later for lack of a project): {r}");
    local.request("polymind.remote.devices.setScope", json!({ "id": id, "scope": "read" })).await;
    let r = phone.request_raw("chat.send", json!({ "sessionKey": "agent:main:main", "message": "hi", "idempotencyKey": "z" })).await;
    assert_eq!(error_code(&r), "REMOTE_METHOD_DENIED");
    let _ = &h.token;
}

#[tokio::test]
async fn a_phone_cannot_start_a_session_in_a_free_folder() {
    let h = harness().await;
    let (mut phone, _) = Phone::open(&h, dev("t-cwd", Scope::Full, false)).await;
    let outside = h.dir.path().join("elsewhere").display().to_string();
    for k in ["cwd", "workspaceDir"] {
        let r = phone.request_raw("sessions.create", json!({ k: outside, "label": "x" })).await;
        assert_eq!(error_code(&r), "REMOTE_METHOD_DENIED", "{k}: {r}");
        assert_eq!(r["error"]["details"]["reason"], "param_cwd");
    }
    // without a folder it is an ordinary chat-scope call
    let ok = phone.request("sessions.create", json!({ "label": "from the phone" })).await;
    assert!(ok["key"].is_string(), "{ok}");
    assert!(h.remote.audit_events().iter().any(|e| e == "method_denied"));
}

// ---------------------------------------------------------------- S2-83, S2-85, S2-86

#[tokio::test]
async fn revoking_a_phone_closes_its_live_session_and_refuses_its_calls() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let id = local.request("polymind.remote.devices.list", json!({})).await["devices"][0]["id"].as_str().unwrap().to_string();
    // two live sessions of the same phone: one is idle when the phone is revoked, the other sends right after
    let (mut idle, _) = Phone::open(&h, Principal::device(id.clone(), "Lost phone", grant(Scope::Chat, false))).await;
    let (mut busy, _) = Phone::open(&h, Principal::device(id.clone(), "Lost phone", grant(Scope::Chat, false))).await;
    assert_eq!(idle.request("health", json!({})).await["ok"], true);
    assert_eq!(busy.request("health", json!({})).await["ok"], true);
    local.request("polymind.remote.devices.revoke", json!({ "id": id })).await;
    // the idle session is closed without sending anything
    let (code, reason) = idle.closed_with().await.expect("a close frame");
    assert_eq!((code, reason.as_str()), (1008, "device revoked"));
    // any call that still reaches the server fails (or finds the session closed)
    let req = json!({ "type": "req", "id": "late", "method": "chat.send", "params": { "sessionKey": "agent:main:main", "message": "after revoke", "idempotencyKey": "rv1" } });
    let _ = busy.peer.inbound.send(req.to_string()).await;
    let mut answered_ok = false;
    while let Ok(Some(t)) = tokio::time::timeout(Duration::from_secs(10), busy.peer.outbound.recv()).await {
        let f: Value = serde_json::from_str(&t).unwrap();
        if f["type"] == "res" && f["ok"] == true {
            answered_ok = true;
        }
    }
    assert!(!answered_ok, "a revoked phone must not run another request");
    let _ = (&mut busy.task).await;
    assert_eq!(busy.peer.close_reason().map(|c| c.0), Some(1008));
    // a new session of the revoked phone runs nothing either
    let (mut again, _) = Phone::open(&h, Principal::device(id.clone(), "Lost phone", grant(Scope::Chat, false))).await;
    let r = again.request_raw("health", json!({})).await;
    assert_eq!((error_code(&r), detail_code(&r)), ("REMOTE_METHOD_DENIED".to_string(), "device_revoked".to_string()), "{r}");
    assert_eq!(r["error"]["message"], "this device was removed on the computer");
    assert_eq!(again.closed_with().await.map(|c| c.0), Some(1008));
}

#[tokio::test]
async fn a_phone_reaches_files_only_in_registered_projects() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let proj = h.dir.path().join("proj");
    let free = h.dir.path().join("free");
    for d in [&proj, &free] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("a.txt"), "hello").unwrap();
    }
    let project = local.request("projects.register", json!({ "path": proj.display().to_string() })).await;
    let in_project = local.request("sessions.create", json!({ "label": "in project", "projectId": project["id"] })).await["key"].as_str().unwrap().to_string();
    let in_free = local.request("sessions.create", json!({ "label": "elsewhere", "cwd": free.display().to_string() })).await["key"].as_str().unwrap().to_string();
    let plain = local.request("sessions.create", json!({ "label": "plain" })).await["key"].as_str().unwrap().to_string();

    let (mut read, _) = Phone::open(&h, dev("t-files", Scope::Read, false)).await;
    // inside a registered project: allowed
    let ok = read.request("polymind.ide.file.read", json!({ "sessionKey": in_project, "path": "a.txt" })).await;
    assert!(ok.to_string().contains("hello"), "{ok}");
    read.request("sessions.files.get", json!({ "sessionKey": in_project, "path": "a.txt" })).await;
    // a desktop chat in some other folder: refused for every file method, the folder is not named
    for m in ["polymind.ide.file.read", "polymind.ide.tree", "polymind.ide.search", "sessions.files.get", "sessions.files.list"] {
        let r = read.request_raw(m, json!({ "sessionKey": in_free, "path": "a.txt", "query": "hello" })).await;
        assert_eq!(error_code(&r), "REMOTE_METHOD_DENIED", "{m}: {r}");
        assert_eq!(r["error"]["details"]["reason"], "outside_project", "{m}");
        assert!(!r.to_string().contains(&free.display().to_string()), "{m} must not echo the folder: {r}");
    }
    // a chat without a folder still answers (with an empty panel)
    assert!(read.request("sessions.files.list", json!({ "sessionKey": plain })).await["files"].is_array());

    // a chat phone cannot get there through a child session or a fork either
    let (mut chat, _) = Phone::open(&h, dev("t-child", Scope::Chat, false)).await;
    let r = chat.request_raw("sessions.create", json!({ "label": "child", "parentSessionKey": in_free })).await;
    assert_eq!(r["error"]["details"]["reason"], "outside_project", "{r}");
    let r = chat.request_raw("sessions.fork", json!({ "sessionKey": in_free, "entryId": "x" })).await;
    assert_eq!(r["error"]["details"]["reason"], "outside_project", "{r}");
    let child = chat.request("sessions.create", json!({ "label": "child", "parentSessionKey": in_project })).await;
    assert!(child["key"].is_string(), "a child of a project chat is fine: {child}");
    assert!(h.remote.audit_rows().iter().any(|a| a.event == "method_denied" && a.method.as_deref() == Some("sessions.create")));
    // the desktop itself is not limited
    local.request("polymind.ide.file.read", json!({ "sessionKey": in_free, "path": "a.txt" })).await;
}

#[tokio::test]
async fn a_read_phone_gets_no_host_diagnostics_from_status() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let full = local.request("status", json!({})).await;
    assert!(full.get("pid").is_some() && full.get("host").is_some(), "the desktop keeps the full answer: {full}");
    let (mut read, _) = Phone::open(&h, dev("t-status", Scope::Read, false)).await;
    let s = read.request("status", json!({})).await;
    let mut keys: Vec<&str> = s.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["activeRuns", "ok", "version"], "{s}");
    let health = read.request("health", json!({})).await;
    assert!(health.get("components").is_none() && health.get("uptimeMs").is_none(), "{health}");
}

// ---------------------------------------------------------------- S2-75, S2-76 (pre-auth sockets)

#[tokio::test]
async fn idle_sockets_without_the_token_do_not_lock_out_the_real_window() {
    let h = harness().await;
    let mut idle = Vec::new();
    for _ in 0..20 {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        // the challenge arrives, and then the socket says nothing
        let first = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.unwrap();
        assert!(matches!(first, Some(Ok(WsMsg::Text(_)))), "{first:?}");
        idle.push(ws);
    }
    let (mut c, _) = Client::open(&h).await;
    assert_eq!(c.request("health", json!({})).await["ok"], true);
    // A huge `connect` before the token is checked is refused at once: the server stops reading at the pre-auth budget
    // (S2-76, read_gate.rs) and closes with 1009, or the peer only sees the socket end when the close frame is lost to
    // the unread rest of the frame.
    let mut req = h.url.as_str().into_client_request().unwrap();
    req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
    let (mut big, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let _ = big.next().await;
    let pad = "x".repeat(200 * 1024);
    let _ = tokio::time::timeout(Duration::from_secs(10), big.send(WsMsg::Text(json!({ "type": "req", "id": "1", "method": "connect", "params": { "pad": pad } }).to_string().into()))).await;
    let mut ended = None;
    while let Ok(m) = tokio::time::timeout(Duration::from_secs(10), big.next()).await {
        match m {
            Some(Ok(WsMsg::Close(Some(f)))) => {
                ended = Some(Some(u16::from(f.code)));
                break;
            }
            Some(Ok(WsMsg::Close(None))) | Some(Err(_)) | None => {
                ended = Some(None);
                break;
            }
            Some(Ok(_)) => continue,
        }
    }
    assert!(matches!(ended, Some(Some(1009)) | Some(None)), "the big pre-auth frame must end the socket: {ended:?}");
    drop(idle);
}

// ---------------------------------------------------------------- S2-84

#[tokio::test]
async fn revoking_a_phone_declines_its_pending_confirmation() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let dev_id = local.request("polymind.remote.devices.list", json!({})).await["devices"][0]["id"].as_str().unwrap().to_string();
    local.request("polymind.remote.devices.setScope", json!({ "id": dev_id, "scope": "approve" })).await;
    let (mut phone, _) = Phone::open(&h, Principal::device(dev_id.clone(), "Lost phone", grant(Scope::Approve, false))).await;
    let id = start_danger_run(&mut local, "run-revoked").await;
    let r = phone.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(error_code(&r), "REMOTE_NEEDS_DESKTOP_CONFIRM", "{r}");
    local.next_event_where(|e| e["event"] == "polymind.remote.confirmation" && e["payload"]["state"] == "pending").await;

    local.request("polymind.remote.devices.revoke", json!({ "id": dev_id })).await;
    // the dialog is closed (the desktop is told the confirmation is gone), the engine is denied
    let gone = local.next_event_where(|e| e["event"] == "polymind.remote.confirmation" && e["payload"]["state"] != "pending").await;
    assert_eq!(gone["payload"]["approvalId"], id.as_str(), "{gone}");
    assert!(!h.gate.is_pending(&id));
    let evs = local.collect_run("run-revoked").await;
    assert!(tool_result_is_error(&evs), "a revoked phone's allow must not run");
    assert!(local.request("polymind.remote.pendingConfirmations", json!({})).await["confirmations"].as_array().unwrap().is_empty());
    // Allow at the computer is no longer possible
    let late = local.request_raw("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": true })).await;
    assert_eq!(detail_code(&late), "REMOTE_CONFIRMATION_NOT_FOUND", "{late}");
    assert_eq!(phone.closed_with().await.map(|c| c.0), Some(1008));
}

// ---------------------------------------------------------------- qa7: access, devices, approvals

const IPHONE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2";

/// The fake service's "iPhone 15" (scope approve) asks to allow a dangerous action; the approval's id.
async fn iphone_asks(h: &Harness, local: &mut Client, run: &str) -> (Phone, String) {
    let (mut phone, _) = Phone::open(h, Principal::device(IPHONE, "iPhone 15", grant(Scope::Approve, false))).await;
    let id = start_danger_run(local, run).await;
    let r = phone.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(error_code(&r), "REMOTE_NEEDS_DESKTOP_CONFIRM", "{r}");
    (phone, id)
}

/// What a phone asked for was declined: nothing waits, Allow is refused and the action did not run.
async fn assert_declined(h: &Harness, local: &mut Client, run: &str, id: &str) {
    assert_eq!(local.request("polymind.remote.pendingConfirmations", json!({})).await["confirmations"], json!([]));
    let late = local.request_raw("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": true })).await;
    assert_eq!(detail_code(&late), "REMOTE_CONFIRMATION_NOT_FOUND", "{late}");
    assert!(!h.gate.is_pending(id));
    assert!(tool_result_is_error(&local.collect_run(run).await), "the action must not run");
    // nobody at the computer said no: every record says the request was closed by the system
    let row = local.request("approval.history", json!({})).await["items"][0].clone();
    assert_eq!((row["id"].as_str(), row["status"].as_str(), row["reason"].as_str()), (Some(id), Some("denied"), Some("no-route")), "{row}");
    assert_eq!(row["resolver"], json!({ "kind": "system" }));
    let ends: Vec<String> = h.remote.audit_rows().into_iter().filter(|a| a.approval_id.as_deref() == Some(id) && a.event != "approval_needs_confirm").map(|a| a.event).collect();
    assert_eq!(ends, ["approval_confirm_closed"]);
}

#[tokio::test]
async fn switching_off_and_signing_out_decline_what_phones_asked_and_end_their_sessions() {
    for (run, method, params) in [("run-off", "polymind.remote.settings.set", json!({ "enabled": false })), ("run-out", "polymind.remote.signOut", json!({}))] {
        let h = harness().await;
        let (mut local, _) = Client::open(&h).await;
        let (phone, id) = iphone_asks(&h, &mut local, run).await;
        local.request(method, params).await;
        assert_declined(&h, &mut local, run, &id).await;
        assert!(phone.closed_with().await.is_some(), "{method} ends the phone's session");
        let devices = local.request("polymind.remote.devices.list", json!({})).await;
        assert!(devices["devices"].as_array().unwrap().iter().all(|d| d["online"] == false), "{devices}");
    }
}

#[tokio::test]
async fn a_setting_that_leaves_remote_access_on_keeps_the_request_waiting() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let (_phone, id) = iphone_asks(&h, &mut local, "run-keep").await;
    local.request("polymind.remote.settings.set", json!({ "keepAwake": true })).await;
    assert_eq!(local.request("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": true })).await["applied"], true);
}

#[tokio::test]
async fn access_lost_without_a_call_from_the_page_still_stops_the_allow() {
    // the service itself signs out (its saved sign-in expired): no RPC declines the request, so Allow has to look
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let (_phone, id) = iphone_asks(&h, &mut local, "run-expired").await;
    pm_ui_server::RemoteControl::sign_out(h.remote.as_ref()).await.unwrap();
    let r = local.request_raw("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": true })).await;
    assert_eq!(detail_code(&r), "REMOTE_CONFIRMATION_NOT_FOUND", "{r}");
    assert_declined(&h, &mut local, "run-expired", &id).await;
}

#[tokio::test]
async fn a_scope_that_cannot_approve_declines_the_waiting_request() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let (_phone, id) = iphone_asks(&h, &mut local, "run-scope").await;
    // full may still approve: nothing changes
    local.request("polymind.remote.devices.setScope", json!({ "id": IPHONE, "scope": "full" })).await;
    assert_eq!(local.request("polymind.remote.pendingConfirmations", json!({})).await["confirmations"].as_array().unwrap().len(), 1);
    local.request("polymind.remote.devices.setScope", json!({ "id": IPHONE, "scope": "read" })).await;
    assert_declined(&h, &mut local, "run-scope", &id).await;
}

#[tokio::test]
async fn a_renamed_phone_has_its_new_name_everywhere_at_once() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr-TR").await;
    let (mut phone, id) = iphone_asks(&h, &mut local, "run-name").await;
    let name = "Ayşe'nin telefonu";
    for c in [&mut local, &mut tr] {
        let first = c.next_event_where(|e| e["event"] == "polymind.remote.confirmation").await;
        assert_eq!(first["payload"]["confirmation"]["deviceName"], "iPhone 15");
        c.events.clear();
    }
    local.request("polymind.remote.devices.rename", json!({ "id": IPHONE, "name": name })).await;

    // the open dialog, in the event and in the list
    let ev = tr.next_event_where(|e| e["event"] == "polymind.remote.confirmation").await;
    assert_eq!((ev["payload"]["state"].as_str(), ev["payload"]["confirmation"]["deviceName"].as_str()), (Some("pending"), Some(name)));
    assert_eq!(local.request("polymind.remote.pendingConfirmations", json!({})).await["confirmations"][0]["deviceName"], name);
    // the screens, in each window's language
    for (c, label) in [(&mut local, format!("{name} (via relay)")), (&mut tr, format!("{name} (aktarıcı üzerinden)"))] {
        let host = |list: &Value| list.as_array().unwrap().iter().find(|e| e["deviceId"] == IPHONE).unwrap()["host"].clone();
        let ev = c.next_event_where(|e| e["event"] == "presence").await;
        assert_eq!(host(&ev["payload"]["presence"]), label.as_str());
        assert_eq!(host(&c.request("system-presence", json!({})).await), label.as_str());
        assert_eq!(host(&c.request("system-presence", json!({ "snapshot": true })).await["presence"]), label.as_str());
        let paired = c.request("device.pair.list", json!({})).await["paired"].clone();
        assert_eq!(paired.as_array().unwrap().iter().find(|d| d["deviceId"] == IPHONE).unwrap()["displayName"], label.as_str());
    }
    // history and activity of this request and of the next one, from the same live session
    local.request("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": true })).await;
    local.collect_run("run-name").await;
    let next = start_danger_run(&mut local, "run-name-2").await;
    phone.request("approval.resolve", json!({ "id": next, "decision": "deny" })).await;
    let items = local.request("approval.history", json!({})).await["items"].clone();
    assert_eq!((items[0]["resolver"]["label"].as_str(), items[1]["resolver"]["label"].as_str()), (Some(name), Some(name)), "{items}");
    let last = h.remote.audit_rows().pop().unwrap();
    assert_eq!((last.event.as_str(), last.device_name.as_deref()), ("approval_resolved_remote", Some(name)));
}

#[tokio::test]
async fn a_decision_the_approval_does_not_offer_is_refused_and_changes_nothing() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let (mut trusted, _) = Phone::open(&h, dev("t-trusted", Scope::Approve, true)).await;
    let (_phone, id) = iphone_asks(&h, &mut local, "run-always").await;
    let r = local.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-always" })).await;
    assert_eq!(detail_code(&r), "APPROVAL_DECISION_NOT_OFFERED", "{r}");
    let r = trusted.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-always" })).await;
    assert_eq!(detail_code(&r), "APPROVAL_DECISION_NOT_OFFERED", "{r}");
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let r = tr.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-always" })).await;
    assert_eq!((detail_code(&r).as_str(), r["error"]["message"].as_str()), ("APPROVAL_DECISION_NOT_OFFERED", Some("Bu onay o yanıtı sunmuyor.")), "{r}");
    assert!(h.gate.is_pending(&id));
    assert_eq!(local.request("approval.history", json!({})).await["items"], json!([]));
    assert_eq!(local.request("polymind.remote.pendingConfirmations", json!({})).await["confirmations"].as_array().unwrap().len(), 1, "the phone's request still waits");
    // an edit does offer it
    local.request("approval.resolve", json!({ "id": id, "decision": "deny" })).await;
    local.collect_run("run-always").await;
    local.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "write it", "idempotencyKey": "run-edit-always" })).await;
    let edit = local.next_event_where(|e| e["event"] == "plugin.approval.requested").await["payload"]["id"].as_str().unwrap().to_string();
    assert_eq!(local.request("approval.resolve", json!({ "id": edit, "decision": "allow-always" })).await["approval"]["decision"], "allow-always");
}

#[tokio::test]
async fn the_activity_log_says_how_every_phone_request_ended() {
    let h = harness().await;
    let (mut local, _) = Client::open(&h).await;
    let ends = |h: &Harness, id: &str| -> Vec<String> { h.remote.audit_rows().into_iter().filter(|a| a.approval_id.as_deref() == Some(id) && a.event != "approval_needs_confirm").map(|a| a.event).collect() };
    // answered on the approval card instead of the dialog
    for (run, decision, event) in [("run-card-no", "deny", "approval_declined"), ("run-card-yes", "allow-once", "approval_confirmed")] {
        let (_phone, id) = iphone_asks(&h, &mut local, run).await;
        local.request("approval.resolve", json!({ "id": id, "decision": decision })).await;
        local.collect_run(run).await;
        assert_eq!(ends(&h, &id), [event], "{run}");
    }
    // the chat was stopped
    let (_phone, id) = iphone_asks(&h, &mut local, "run-stopped").await;
    local.request("chat.abort", json!({ "sessionKey": "agent:main:main" })).await;
    local.next_event_where(|e| e["event"] == "polymind.remote.confirmation" && e["payload"]["approvalId"] == id.as_str() && e["payload"]["state"] == "closed").await;
    assert_eq!(ends(&h, &id), ["approval_confirm_closed"]);
}

#[tokio::test]
async fn missing_and_wrong_fields_come_back_with_a_stable_code() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    for (m, p) in [
        ("polymind.remote.devices.rename", json!({ "id": IPHONE, "name": "" })),
        ("polymind.remote.devices.setScope", json!({ "id": IPHONE })),
        ("polymind.remote.confirmApproval", json!({})),
        ("polymind.remote.confirmApproval", json!({ "approvalId": "x" })),
        ("polymind.remote.pairing.status", json!({})),
        ("polymind.remote.signIn.start", json!({})),
        ("polymind.remote.signIn.start", json!({ "method": "email", "email": 5 })),
        ("polymind.remote.settings.set", json!({ "enabled": "yes" })),
    ] {
        let r = c.request_raw(m, p.clone()).await;
        assert_eq!(detail_code(&r), "REMOTE_BAD_REQUEST", "{m} {p}: {r}");
    }
    let r = c.request_raw("polymind.remote.signIn.start", json!({ "method": "owner@example.org" })).await;
    assert!(!r.to_string().contains("owner@example.org"), "what was typed is not repeated: {r}");
}

#[tokio::test]
async fn approval_get_serves_a_waiting_edit_with_its_whole_diff_and_an_answered_one_from_the_history() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    c.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "write it", "idempotencyKey": "run-get" })).await;
    let id = c.next_event_where(|e| e["event"] == "plugin.approval.requested").await["payload"]["id"].as_str().unwrap().to_string();
    let r = c.request("approval.get", json!({ "id": id, "includeReviewEvidence": true })).await;
    let a = &r["approval"];
    assert_eq!((a["id"].as_str(), a["status"].as_str(), a["presentation"]["kind"].as_str()), (Some(id.as_str()), Some("pending"), Some("plugin")));
    assert_eq!(a["presentation"]["hasReviewEvidence"], true);
    assert!(a.get("resolvedAtMs").is_none(), "the schema of a waiting approval is closed: {a}");
    assert!(r["reviewEvidence"].as_str().unwrap().contains("+hello"));
    assert!(c.request("approval.get", json!({ "id": id })).await.get("reviewEvidence").is_none());
    c.request("approval.resolve", json!({ "id": id, "decision": "deny" })).await;
    assert_eq!(c.request("approval.get", json!({ "id": id, "includeReviewEvidence": true })).await["approval"]["status"], "denied");
    assert_eq!(detail_code(&c.request_raw("approval.get", json!({ "id": "nope" })).await), "APPROVAL_NOT_FOUND");
}
