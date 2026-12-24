//! What a phone may not do with methods it may call in general (S2-210, S2-218): clear the permission rules of a chat,
//! or answer an older message again in its place. The computer can do both. No network, no keychain, no program.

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

/// Answers every message with one line of text.
struct FakeProvider(ProviderConfig);

#[async_trait::async_trait]
impl Provider for FakeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.0
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.0.default_models.clone())
    }
    async fn chat_stream(&self, _req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        let events: Vec<Result<StreamEvent, ProviderError>> =
            vec![Ok(StreamEvent::TextDelta { text: "Answer".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })];
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider(cfg.clone()))
    }
}

struct Harness {
    server: UiServer,
    remote: Arc<FakeRemote>,
    store: Arc<SqliteStore>,
    port: u16,
    _dir: tempfile::TempDir,
}

async fn harness() -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] }, checkpoints_enabled: false, ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let dir = tempfile::tempdir().unwrap();
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { tick_interval_ms: 60_000, data_dir: Some(dir.path().to_path_buf()), ..Default::default() });
    let remote = Arc::new(FakeRemote::new());
    server.attach_remote(remote.clone());
    let port = server.start().await.unwrap().port();
    Harness { server, remote, store, port, _dir: dir }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

enum Link {
    /// A window of this computer, over the loopback WebSocket.
    Computer(Box<Ws>),
    /// A paired phone, over the channel pair the relay link serves.
    Phone(ChannelPeer),
}

struct Client {
    link: Link,
    next_id: u64,
    events: Vec<Value>,
}

impl Client {
    async fn computer(h: &Harness) -> Client {
        let mut req = format!("ws://127.0.0.1:{}/", h.port).into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        Self::connect(Link::Computer(Box::new(ws)), h.server.token()).await
    }

    async fn phone(h: &Harness, scope: Scope) -> Client {
        let (io, peer) = ChannelIo::pair(512);
        tokio::spawn(h.server.serve_session(Box::new(io), Principal::device("t-1", "Phone", DeviceGrant::new(scope, true))));
        Self::connect(Link::Phone(peer), "ignored").await
    }

    async fn connect(link: Link, token: &str) -> Client {
        let mut c = Client { link, next_id: 0, events: Vec::new() };
        assert_eq!(c.read().await["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": "en", "auth": { "token": token } })).await;
        c
    }

    async fn read(&mut self) -> Value {
        let next = async {
            match &mut self.link {
                Link::Phone(peer) => peer.outbound.recv().await.expect("session ended"),
                Link::Computer(ws) => loop {
                    match ws.next().await {
                        Some(Ok(WsMsg::Text(t))) => break t.to_string(),
                        Some(Ok(_)) => continue,
                        other => panic!("socket ended: {other:?}"),
                    }
                },
            }
        };
        serde_json::from_str(&tokio::time::timeout(Duration::from_secs(20), next).await.expect("timeout waiting for a frame")).unwrap()
    }

    async fn request_raw(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        let frame = json!({ "type": "req", "id": id, "method": method, "params": params }).to_string();
        match &mut self.link {
            Link::Phone(peer) => peer.inbound.send(frame).await.unwrap(),
            Link::Computer(ws) => ws.send(WsMsg::Text(frame.into())).await.unwrap(),
        }
        loop {
            let f = self.read().await;
            if f["type"] == "res" && f["id"] == id.as_str() {
                return f;
            }
            self.events.push(f);
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    /// Refused by the method policy: the reason.
    async fn denied(&mut self, method: &str, params: Value) -> String {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["error"]["code"], "REMOTE_METHOD_DENIED", "{method}: {r}");
        r["error"]["details"]["reason"].as_str().unwrap().to_string()
    }

    /// `chat.send`, then wait until its answer is complete and the chat is idle.
    async fn send_and_wait(&mut self, params: Value) {
        let key = params["sessionKey"].clone();
        let run = self.request("chat.send", params).await["runId"].clone();
        let ended = |e: &Value| e["event"] == "chat" && e["payload"]["runId"] == run && e["payload"]["state"] == "final";
        while !self.events.iter().any(ended) {
            let f = self.read().await;
            self.events.push(f);
        }
        for _ in 0..1000 {
            if self.request("chat.history", json!({ "sessionKey": key })).await["sessionInfo"]["hasActiveRun"] == false {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the chat is still answering");
    }

    async fn ask(&mut self, key: &str, text: &str) {
        self.send_and_wait(json!({ "sessionKey": key, "message": text, "idempotencyKey": format!("k-{text}") })).await;
    }
}

async fn chat(h: &Harness, c: &mut Client, label: &str) -> (String, String) {
    let key = c.request("sessions.create", json!({ "label": label })).await["key"].as_str().unwrap().to_string();
    let id = h.store.list_sessions(None, true).await.unwrap().into_iter().find(|s| s.title == label).expect("chat stored").id;
    (key, id)
}

async fn stored(h: &Harness, id: &str) -> (AgentMode, Option<AutoApprove>) {
    let s = h.store.get_session(id).await.unwrap().unwrap();
    (s.mode, s.auto_approve)
}

fn denials(h: &Harness, method: &str) -> usize {
    h.remote.audit_rows().iter().filter(|a| a.event == "method_denied" && a.method.as_deref() == Some(method)).count()
}

/// S2-210: "Agent default" sends `permissionMode: null`. With YOLO on for every chat that opens a guarded chat, so only
/// the computer may do it.
#[tokio::test]
async fn agent_default_clears_the_rules_of_a_chat_from_the_computer_only() {
    let h = harness().await;
    let mut c = Client::computer(&h).await;
    let (key, id) = chat(&h, &mut c, "Rules").await;
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "acknowledgeYolo": true, "patch": { "yolo": true } })).await;
    c.request("sessions.patch", json!({ "key": key, "permissionMode": "guarded" })).await;
    let guarded = stored(&h, &id).await;
    assert!(guarded.1.is_some());

    for (n, scope) in [Scope::Chat, Scope::Approve, Scope::Full].into_iter().enumerate() {
        let mut phone = Client::phone(&h, scope).await;
        let reason = phone.denied("sessions.patch", json!({ "key": key, "label": "Taken", "permissionMode": null })).await;
        assert_eq!(reason, "param_permission_mode", "{scope:?}");
        assert_eq!(denials(&h, "sessions.patch"), n + 1);
        assert_eq!(stored(&h, &id).await, guarded, "{scope:?}");
        assert_eq!(h.store.get_session(&id).await.unwrap().unwrap().title, "Rules", "nothing else of the call is done");
    }

    // a patch that does not name the mode leaves it alone
    c.request("sessions.patch", json!({ "key": key, "pinned": true })).await;
    assert_eq!(stored(&h, &id).await, guarded);

    // from every mode, Plan included, the chat goes back to the rules of all chats
    for mode in ["guarded", "read-only", "workspace"] {
        c.request("sessions.patch", json!({ "key": key, "permissionMode": mode })).await;
        let r = c.request("sessions.patch", json!({ "key": key, "permissionMode": null })).await;
        assert_eq!(r["entry"]["permissionMode"], "full", "{mode}: the row shows the global mode");
        assert_eq!(stored(&h, &id).await, (AgentMode::Act, None), "{mode}");
    }
    // and follows them from then on
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "reset": true })).await;
    assert_eq!(c.request("sessions.describe", json!({ "key": key })).await["session"]["permissionMode"], "guarded");
    h.server.stop().await;
}

/// S2-210: for a new chat `null` stays the same as leaving the mode out.
#[tokio::test]
async fn a_new_chat_with_a_null_mode_has_no_rules_of_its_own() {
    let h = harness().await;
    let mut c = Client::computer(&h).await;
    c.request("sessions.create", json!({ "label": "Null", "permissionMode": null })).await;
    let id = h.store.list_sessions(None, true).await.unwrap().into_iter().find(|s| s.title == "Null").unwrap().id;
    assert_eq!(stored(&h, &id).await, (AgentMode::Act, None));
    h.server.stop().await;
}

/// S2-218: a retry in place removes the later messages for good, so a phone may not ask for it, whatever its scope.
#[tokio::test]
async fn a_phone_cannot_retry_in_place() {
    let h = harness().await;
    let mut c = Client::computer(&h).await;
    let (key, id) = chat(&h, &mut c, "Retry").await;
    c.ask(&key, "one").await;
    c.ask(&key, "two").await;
    let ids = |msgs: Vec<Message>| msgs.into_iter().map(|m| m.id).collect::<Vec<_>>();
    let before = ids(h.store.list_messages(&id).await.unwrap());
    assert_eq!(before.len(), 4);
    let retry = |run: &str| json!({ "sessionKey": key, "message": "", "idempotencyKey": run, "retryMessageId": before[0], "retryRemoves": 3 });

    for (n, scope) in [Scope::Chat, Scope::Approve, Scope::Full].into_iter().enumerate() {
        let mut phone = Client::phone(&h, scope).await;
        assert_eq!(phone.denied("chat.send", retry(&format!("p{n}"))).await, "param_retry", "{scope:?}");
        assert_eq!(denials(&h, "chat.send"), n + 1);
        assert_eq!(ids(h.store.list_messages(&id).await.unwrap()), before, "{scope:?}");
    }
    // an ordinary message from the phone still goes through, and only adds to the chat
    Client::phone(&h, Scope::Chat).await.ask(&key, "three").await;
    let after = ids(h.store.list_messages(&id).await.unwrap());
    assert_eq!((after.len(), &after[..4]), (6, &before[..]));

    // the computer may: the same call with the number that is right now
    let mut again = retry("c1");
    again["retryRemoves"] = json!(5);
    c.send_and_wait(again).await;
    let left = ids(h.store.list_messages(&id).await.unwrap());
    assert_eq!((left.len(), &left[0]), (2, &before[0]));
    h.server.stop().await;
}
