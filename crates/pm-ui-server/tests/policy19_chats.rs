//! What a session row says (S2-260 names of unnamed forks, S2-293 rules of its own), the run in a sub-agent's own chat
//! (S2-297) and who may reset a chat (S2-299). No network, no keychain, no program.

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
    hub: UiEventHub,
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
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub: hub.clone(), extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { tick_interval_ms: 60_000, data_dir: Some(dir.path().to_path_buf()), ..Default::default() });
    let remote = Arc::new(FakeRemote::new());
    server.attach_remote(remote.clone());
    let port = server.start().await.unwrap().port();
    Harness { server, remote, store, hub, port, _dir: dir }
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
    async fn computer(h: &Harness, locale: &str) -> Client {
        let mut req = format!("ws://127.0.0.1:{}/", h.port).into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        Self::connect(Link::Computer(Box::new(ws)), h.server.token(), locale).await
    }

    async fn phone(h: &Harness, scope: Scope) -> Client {
        Self::phone_in(h, scope, "en").await
    }

    async fn phone_in(h: &Harness, scope: Scope, locale: &str) -> Client {
        let (io, peer) = ChannelIo::pair(512);
        tokio::spawn(h.server.serve_session(Box::new(io), Principal::device("t-1", "Phone", DeviceGrant::new(scope, true))));
        Self::connect(Link::Phone(peer), "ignored", locale).await
    }

    async fn connect(link: Link, token: &str, locale: &str) -> Client {
        let mut c = Client { link, next_id: 0, events: Vec::new() };
        assert_eq!(c.read().await["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": locale, "auth": { "token": token } })).await;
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

    /// The first event `wanted` accepts, taken out of the ones seen so far or waited for.
    async fn event(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            if let Some(i) = self.events.iter().position(&wanted) {
                return self.events.remove(i);
            }
            let f = self.read().await;
            self.events.push(f);
        }
    }

    /// The row in the next `sessions.changed` of the chat `key` with this reason.
    async fn changed(&mut self, key: &str, reason: &str) -> Value {
        let e = self.event(|e| e["event"] == "sessions.changed" && e["payload"]["reason"] == reason && e["payload"]["sessionKey"] == key).await;
        e["payload"]["session"].clone()
    }

    async fn describe(&mut self, key: &str) -> Value {
        self.request("sessions.describe", json!({ "key": key })).await["session"].clone()
    }

    async fn history(&mut self, key: &str) -> Value {
        self.request("chat.history", json!({ "sessionKey": key })).await
    }
}

/// The stored id behind a key.
async fn id_of(h: &Harness, c: &mut Client, key: &str) -> String {
    let wire = c.describe(key).await["sessionId"].as_str().unwrap().replace('-', "");
    h.store.list_sessions(None, true).await.unwrap().into_iter().find(|s| wire.starts_with(&s.id.replace('-', ""))).expect("chat stored").id
}

async fn stored(h: &Harness, id: &str) -> (AgentMode, Option<AutoApprove>) {
    let s = h.store.get_session(id).await.unwrap().unwrap();
    (s.mode, s.auto_approve)
}

fn denials(h: &Harness, method: &str) -> usize {
    h.remote.audit_rows().iter().filter(|a| a.event == "method_denied" && a.method.as_deref() == Some(method)).count()
}

fn names(row: &Value) -> [&Value; 3] {
    [&row["displayName"], &row["derivedTitle"], &row["label"]]
}

/// S2-260: the name the program gave a copy of an unnamed chat is in the language of each window, in rows and events.
#[tokio::test]
async fn an_unnamed_copy_is_named_in_the_language_of_each_window() {
    let h = harness().await;
    let mut en = Client::computer(&h, "en").await;
    let mut tr = Client::computer(&h, "tr-TR").await;
    // (stored, in English, in Turkish): a name the program gave, stored in either language, and names the user gave
    for (stored, in_en, in_tr) in [
        ("New chat (fork 2)", "New chat (fork 2)", "Yeni sohbet (çatal 2)"),
        ("Yeni sohbet (çatal 3)", "New chat (fork 3)", "Yeni sohbet (çatal 3)"),
        ("New chat (continued)", "New chat (continued)", "Yeni sohbet (devamı)"),
        ("Yeni sohbet (devamı)", "New chat (continued)", "Yeni sohbet (devamı)"),
        ("Plan (fork 2)", "Plan (fork 2)", "Plan (fork 2)"),
        ("Yeni sohbet", "Yeni sohbet", "Yeni sohbet"),
    ] {
        // one window makes and changes the chat, both are told
        let key = en.request("sessions.create", json!({ "label": stored })).await["key"].as_str().unwrap().to_string();
        tr.request("sessions.patch", json!({ "key": key, "pinned": true })).await;
        en.request("sessions.reset", json!({ "key": key })).await;
        for (c, want) in [(&mut en, in_en), (&mut tr, in_tr)] {
            for reason in ["created", "patch", "reset"] {
                assert_eq!(names(&c.changed(&key, reason).await), [want; 3], "{stored}: {reason}");
            }
            assert_eq!(names(&c.describe(&key).await), [want; 3], "{stored}");
            // found by the name the window shows
            let found = c.request("sessions.list", json!({ "search": want })).await;
            assert!(found["sessions"].as_array().unwrap().iter().any(|s| s["key"] == key.as_str() && s["displayName"] == want), "{stored}: {found}");
            assert_eq!(c.request("sessions.resolve", json!({ "key": key })).await["displayName"], want, "{stored}");
        }
        let id = id_of(&h, &mut en, &key).await;
        assert_eq!(h.store.get_session(&id).await.unwrap().unwrap().title, stored, "what is stored does not change");
        en.request("sessions.delete", json!({ "key": key })).await;
    }
    h.server.stop().await;
}

/// S2-293: the row says whether the mode it shows is the chat's own or the global one.
#[tokio::test]
async fn a_row_says_whether_the_chat_follows_the_global_rules() {
    let h = harness().await;
    let mut c = Client::computer(&h, "en").await;
    let key = c.request("sessions.create", json!({ "label": "Rules" })).await["key"].as_str().unwrap().to_string();
    let says = |v: &Value| (v["permissionMode"].as_str().unwrap().to_string(), v["permissionModeInherited"].clone());
    let want = |mode: &str, inherited: bool| (mode.to_string(), json!(inherited));

    assert_eq!(says(&c.changed(&key, "created").await), want("guarded", true));
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "acknowledgeYolo": true, "patch": { "yolo": true } })).await;
    assert_eq!(says(&c.describe(&key).await), want("full", true));
    // "full" chosen for the chat reads the same as the global mode, and is not inherited
    for (mode, shown, inherited) in [
        (json!("full"), "full", false),
        (json!("guarded"), "guarded", false),
        (json!("workspace"), "workspace", false),
        (Value::Null, "full", true),
        (json!("read-only"), "read-only", false),
        (Value::Null, "full", true),
    ] {
        c.events.clear();
        let r = c.request("sessions.patch", json!({ "key": key, "permissionMode": mode })).await;
        assert_eq!(says(&r["entry"]), want(shown, inherited), "{mode}: answer");
        // (a late event about the change before this one may come first)
        c.event(|e| e["event"] == "sessions.changed" && e["payload"]["sessionKey"] == key.as_str() && says(&e["payload"]["session"]) == want(shown, inherited)).await;
        assert_eq!(says(&c.describe(&key).await), want(shown, inherited), "{mode}: row");
        assert_eq!(says(&c.history(&key).await["sessionInfo"]), want(shown, inherited), "{mode}: history");
    }
    // Plan mode is a mode of the chat, also when it has no rules of its own
    let id = id_of(&h, &mut c, &key).await;
    let mut s = h.store.get_session(&id).await.unwrap().unwrap();
    s.mode = AgentMode::Plan;
    h.store.upsert_session(&s).await.unwrap();
    assert_eq!(stored(&h, &id).await, (AgentMode::Plan, None));
    assert_eq!(says(&c.describe(&key).await), want("read-only", false));
    h.server.stop().await;
}

/// S2-297: a run another run started is in flight in its own chat, with the text so far.
#[tokio::test]
async fn the_run_of_a_sub_agent_is_in_flight_in_its_own_chat() {
    let h = harness().await;
    let mut c = Client::computer(&h, "en").await;
    let parent = c.request("sessions.create", json!({ "label": "Lead" })).await["key"].as_str().unwrap().to_string();
    let child = c.request("sessions.create", json!({ "label": "Helper", "parentSessionKey": parent, "spawnDepth": 1 })).await["key"].as_str().unwrap().to_string();
    let (lead, helper) = (id_of(&h, &mut c, &parent).await, id_of(&h, &mut c, &child).await);
    let sink = h.hub.event_sink();
    let start = |run: &str, session: &str, parent: Option<&str>| {
        sink.emit(AgentEvent::RunStarted { run_id: run.into(), session_id: session.into(), model: Some("ovh/gpt-oss-120b".parse().unwrap()), parent_run_id: parent.map(Into::into), agent: None, mode: AgentMode::Act });
    };
    let says = |run: &str, text: &str| sink.emit(AgentEvent::TextDelta { run_id: run.into(), session_id: helper.clone(), message_id: "m".into(), text: text.into() });

    start("r-lead", &lead, None);
    start("r-helper", &helper, Some("r-lead"));
    says("r-helper", "Half");
    let delta = c.event(|e| e["event"] == "chat" && e["payload"]["runId"] == "r-helper" && e["payload"]["state"] == "delta").await;
    let p = c.history(&child).await;
    assert_eq!((&p["sessionInfo"]["hasActiveRun"], &p["sessionInfo"]["activeRunIds"]), (&json!(true), &json!(["r-helper"])), "{p}");
    let f = &p["inFlightRun"];
    assert_eq!((&f["runId"], &f["text"], &f["textThroughEventSeq"]), (&json!("r-helper"), &json!("Half"), &delta["payload"]["seq"]), "{p}");
    // the chat above it names its own run only
    assert_eq!(c.history(&parent).await["inFlightRun"]["runId"], "r-lead");

    // a message the user sends in the sub-agent's chat comes first
    start("r-user", &helper, None);
    c.event(|e| e["event"] == "chat" && e["payload"]["runId"] == "r-user").await;
    assert_eq!(c.history(&child).await["inFlightRun"]["runId"], "r-user");

    for (run, session) in [("r-user", &helper), ("r-helper", &helper), ("r-lead", &lead)] {
        sink.emit(AgentEvent::RunFinished { run_id: run.into(), session_id: session.clone(), stop_reason: StopReason::EndTurn, error: None, usage: Default::default() });
        c.event(|e| e["event"] == "chat" && e["payload"]["runId"] == run && e["payload"]["state"] == "final").await;
    }
    let p = c.history(&child).await;
    assert_eq!(p["sessionInfo"]["hasActiveRun"], false, "{p}");
    assert!(p.get("inFlightRun").is_none(), "{p}");
    h.server.stop().await;
}

/// S2-299: a reset clears the chat for good, so a phone needs the scope that may delete it.
#[tokio::test]
async fn a_phone_resets_a_chat_only_with_the_scope_that_may_delete_it() {
    let h = harness().await;
    let mut c = Client::computer(&h, "en").await;
    let key = c.request("sessions.create", json!({ "label": "Keep" })).await["key"].as_str().unwrap().to_string();
    let id = id_of(&h, &mut c, &key).await;
    h.store.append_message(&id, &Message::assistant_text("answer")).await.unwrap();

    for (n, scope) in [Scope::Read, Scope::Chat, Scope::Approve].into_iter().enumerate() {
        let r = Client::phone(&h, scope).await.request_raw("sessions.reset", json!({ "key": key })).await;
        let e = &r["error"];
        assert_eq!((&e["code"], &e["details"]["reason"], &e["details"]["requiredScope"]), (&json!("REMOTE_METHOD_DENIED"), &json!("scope"), &json!("full")), "{scope:?}: {r}");
        assert_eq!(denials(&h, "sessions.reset"), n + 1);
        assert_eq!(h.store.list_messages(&id).await.unwrap().len(), 1, "{scope:?}");
    }
    Client::phone(&h, Scope::Full).await.request("sessions.reset", json!({ "key": key })).await;
    assert_eq!(h.store.list_messages(&id).await.unwrap().len(), 0);
    // and the computer always may
    h.store.append_message(&id, &Message::assistant_text("again")).await.unwrap();
    c.request("sessions.reset", json!({ "key": key })).await;
    assert_eq!(h.store.list_messages(&id).await.unwrap().len(), 0);
    h.server.stop().await;
}

/// S2-298: a phone reads why something was refused in its own language, with the same codes.
#[tokio::test]
async fn a_refusal_is_in_the_language_of_the_phone() {
    let h = harness().await;
    for (locale, text) in [("en", "sessions.patch: the permission mode can only be changed on the computer itself"), ("tr-TR", "sessions.patch: izin modu yalnızca bilgisayarın kendisinde değiştirilebilir")] {
        let mut p = Client::phone_in(&h, Scope::Full, locale).await;
        let r = p.request_raw("sessions.patch", json!({ "key": "main", "permissionMode": "full" })).await;
        assert_eq!((r["error"]["message"].as_str(), &r["error"]["details"]["reason"]), (Some(text), &json!("param_permission_mode")), "{r}");
    }
    h.server.stop().await;
}
