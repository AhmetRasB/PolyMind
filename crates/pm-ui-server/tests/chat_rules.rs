//! The permission rules chosen for a chat against the roles of its agent and project, over the real WebSocket protocol:
//! a role that is assigned, changed or removed never takes them away. Fake provider and tool, no network.

use std::collections::VecDeque;
use std::path::Path;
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

/// Calls the dangerous tool once, then ends.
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
        let done = req.tools.is_empty() || req.messages.last().is_some_and(|m| m.role == Role::Tool);
        let events: Vec<Result<StreamEvent, ProviderError>> = if done {
            vec![Ok(StreamEvent::TextDelta { text: "Done".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        } else {
            vec![
                Ok(StreamEvent::ToolCallStart { id: "call-1".into(), name: "fake_wipe".into() }),
                Ok(StreamEvent::ToolCallEnd { id: "call-1".into(), name: "fake_wipe".into(), arguments: json!({}) }),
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

struct Wipe;

#[async_trait::async_trait]
impl Tool for Wipe {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: "fake_wipe".into(), description: "test tool".into(), input_schema: json!({ "type": "object" }) }
    }
    fn risk(&self, _input: &Value, _cwd: &Path) -> RiskLevel {
        RiskLevel::Dangerous
    }
    async fn call(&self, _input: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput { content: "wiped".into(), ..Default::default() }
    }
}

struct Harness {
    server: UiServer,
    url: String,
    token: String,
    port: u16,
    store: Arc<SqliteStore>,
    engine: Arc<Engine>,
    _dir: tempfile::TempDir,
}

/// One project (`pr1`) and one agent (`ag1`, @zetabot).
async fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open_in_memory().unwrap();
    store.upsert_project(&Project { id: "pr1".into(), name: "acme".into(), path: dir.path().to_path_buf(), created_at: 1, last_opened_at: None }).await.unwrap();
    let agent = json!({ "id": "ag1", "handle": "zetabot", "name": "Zeta", "target": RouteTarget::Auto { tags: vec![] } });
    store.upsert_agent(&serde_json::from_value(agent).unwrap()).await.unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![Arc::new(Wipe)]));
    let cfg = EngineConfig {
        default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] },
        checkpoints_enabled: false,
        ..Default::default()
    };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine: engine.clone(), router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), server, store, engine, _dir: dir }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> Client {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        assert_eq!(c.read().await["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } })).await;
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

    async fn code_of(&mut self, method: &str, params: Value) -> String {
        let r = self.request_raw(method, params.clone()).await;
        assert_eq!(r["ok"], false, "{method} {params} should have failed: {r}");
        r["error"]["details"]["code"].as_str().unwrap_or_default().to_string()
    }

    /// The wire key and the id of a new chat.
    async fn chat(&mut self, params: Value) -> (String, String) {
        let r = self.request("sessions.create", params).await;
        (r["key"].as_str().unwrap().to_string(), r["sessionId"].as_str().unwrap().to_string())
    }

    async fn assign(&mut self, role: &str, kind: &str, target: &str) -> Value {
        self.request("polymind.roles.assign", json!({ "roleId": role, "kind": kind, "target": target })).await
    }

    async fn unassign(&mut self, kind: &str, target: &str) {
        self.request("polymind.roles.unassign", json!({ "kind": kind, "target": target })).await;
    }

    async fn global_yolo(&mut self, on: bool) {
        self.request("polymind.autoApprove.set", json!({ "scope": "global", "acknowledgeYolo": true, "patch": { "yolo": on } })).await;
    }

    /// Whether the dangerous tool asks in this chat. The request is denied.
    async fn asks(&mut self, key: &str) -> bool {
        self.events.clear();
        let run = format!("run-{}", self.next_id);
        self.request("chat.send", json!({ "sessionKey": key, "message": "wipe it", "idempotencyKey": run })).await;
        let mut asked = false;
        loop {
            let f = if let Some(e) = self.events.pop_front() { e } else { self.read().await };
            if f["event"].as_str().is_some_and(|e| e.ends_with("approval.requested")) {
                asked = true;
                let id = f["payload"]["id"].clone();
                self.request("approval.resolve", json!({ "id": id, "decision": "deny" })).await;
            }
            if f["event"] == "chat" && f["payload"]["runId"] == run.as_str() && matches!(f["payload"]["state"].as_str(), Some("final" | "error" | "aborted")) {
                assert_eq!(f["payload"]["state"], "final", "{f}");
                return asked;
            }
        }
    }
}

async fn rules(h: &Harness, id: &str) -> Option<AutoApprove> {
    h.store.get_session(id).await.unwrap().unwrap().auto_approve
}

/// The rules of a new chat once its role was put on it (that happens right after `sessions.create`).
async fn rules_soon(h: &Harness, id: &str) -> AutoApprove {
    for _ in 0..500 {
        if let Some(r) = rules(h, id).await {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no role was put on the chat");
}

/// QA13 B 1: with YOLO on for every chat, whatever happens to the roles of its project or agent, a chat keeps the mode the
/// user chose for it. The read-only role writes just what Guarded writes.
#[tokio::test]
async fn a_chosen_mode_survives_every_role_change() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    let place = |kind: &str| if kind == "agent" { json!({ "agentId": "zetabot" }) } else { json!({ "projectId": "pr1" }) };
    for (kind, target) in [("project", "pr1"), ("agent", "ag1")] {
        for mode in ["guarded", "read-only", "workspace", "full"] {
            let mut with_mode = place(kind);
            with_mode["permissionMode"] = json!(mode);
            // chosen when the chat was made, and in a chat that is there
            let (key, id) = c.chat(with_mode.clone()).await;
            let (key2, id2) = c.chat(place(kind)).await;
            c.request("sessions.patch", json!({ "key": key2, "permissionMode": mode })).await;
            let mut chats = vec![(key, id.clone()), (key2, id2)];
            let chosen = rules(&h, &id).await;
            assert_eq!(chosen.as_ref().unwrap().yolo, mode == "full");

            macro_rules! kept {
                ($what:expr) => {
                    for (key, id) in &chats {
                        assert_eq!(rules(&h, id).await, chosen, "{kind} {mode}: {}", $what);
                        let got = c.request("polymind.autoApprove.get", json!({ "sessionKey": key })).await;
                        assert_eq!(got["effective"]["yolo"], mode == "full", "{kind} {mode}: {}", $what);
                        assert_eq!(c.request("sessions.describe", json!({ "key": key })).await["session"]["permissionMode"], mode);
                    }
                };
            }
            for role in ["read-only", "coder", "full"] {
                assert_eq!(c.assign(role, kind, target).await["sessionsUpdated"], 0);
                kept!(format!("{role} assigned"));
                c.unassign(kind, target).await;
                kept!(format!("{role} removed"));
            }
            // one role after the other, and a chat whose mode is chosen while the role is on
            c.assign("read-only", kind, target).await;
            chats.push(c.chat(with_mode).await);
            let late = c.chat(place(kind)).await;
            rules_soon(&h, &late.1).await;
            c.request("sessions.patch", json!({ "key": late.0, "permissionMode": mode })).await;
            chats.push(late);
            c.assign("full", kind, target).await;
            kept!("another role");
            c.unassign(kind, target).await;
            kept!("removed after another role");

            // a role of the user's own: edited, then deleted
            let role = json!({ "name": "Mine", "autoApprove": { "readProject": true } });
            let role_id = c.request("polymind.roles.save", role).await["role"]["id"].as_str().unwrap().to_string();
            c.assign(&role_id, kind, target).await;
            kept!("own role assigned");
            let edit = json!({ "id": role_id, "name": "Mine", "autoApprove": { "readProject": true, "editProject": true, "executeSafe": true } });
            assert_eq!(c.request("polymind.roles.save", edit).await["reapplied"], 0);
            kept!("own role edited");
            c.request("polymind.roles.delete", json!({ "id": role_id })).await;
            kept!("own role deleted");
            for (key, _) in &chats {
                c.request("sessions.delete", json!({ "key": key })).await;
            }
        }
    }
    h.server.stop().await;
}

/// QA13 B 1, what it leads to: the dangerous tool still asks in the guarded chat after each way a role goes away.
#[tokio::test]
async fn a_guarded_chat_still_asks_after_its_role_is_gone() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    let (free, _) = c.chat(json!({ "label": "free" })).await;
    assert!(!c.asks(&free).await, "YOLO is on: a chat without a mode of its own does not ask");
    let (key, _) = c.chat(json!({ "projectId": "pr1", "permissionMode": "guarded" })).await;
    assert!(c.asks(&key).await);
    c.assign("read-only", "project", "pr1").await;
    c.unassign("project", "pr1").await;
    assert!(c.asks(&key).await, "after the role was removed");
    let saved = c.request("polymind.roles.save", json!({ "name": "Mine", "autoApprove": { "readProject": true } })).await;
    let id = saved["role"]["id"].as_str().unwrap().to_string();
    c.assign(&id, "project", "pr1").await;
    c.request("polymind.roles.delete", json!({ "id": id })).await;
    assert!(c.asks(&key).await, "after the role was deleted");
    h.server.stop().await;
}

/// Rules that came from a role still follow it, also in a chat made under another one, and go with it.
#[tokio::test]
async fn rules_that_came_from_a_role_follow_it() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, id) = c.chat(json!({ "projectId": "pr1" })).await;
    assert_eq!(c.assign("read-only", "project", "pr1").await["sessionsUpdated"], 1);
    let (_, child) = c.chat(json!({ "parentSessionKey": key, "label": "sub" })).await;
    let (_, own) = c.chat(json!({ "parentSessionKey": key, "label": "own", "permissionMode": "guarded" })).await;
    h.store.append_message(&id, &Message::assistant_text("answer")).await.unwrap();
    let entry = h.store.list_messages(&id).await.unwrap()[0].id.clone();
    let forked = c.request("sessions.fork", json!({ "sessionKey": key, "entryId": entry })).await;
    let fork = c.request("sessions.describe", json!({ "key": forked["sessionKey"] })).await["session"]["sessionId"].as_str().unwrap().to_string();

    assert_eq!(c.assign("coder", "project", "pr1").await["sessionsUpdated"], 3);
    for s in [&id, &child, &fork] {
        assert!(rules(&h, s).await.unwrap().edit_project);
    }
    assert_eq!(rules(&h, &own).await, Some(AutoApprove::default()), "a mode chosen for the child is the child's");

    // the role of the agent comes before that of the project, and the project's is back when it goes
    let (_, both) = c.chat(json!({ "projectId": "pr1", "agentId": "zetabot" })).await;
    assert!(rules_soon(&h, &both).await.edit_project);
    c.assign("read-only", "agent", "ag1").await;
    assert!(!rules(&h, &both).await.unwrap().edit_project);
    c.unassign("agent", "ag1").await;
    assert!(rules(&h, &both).await.unwrap().edit_project);

    c.unassign("project", "pr1").await;
    for s in [&id, &child, &fork, &both] {
        assert_eq!(rules(&h, s).await, None);
    }
    assert_eq!(rules(&h, &own).await, Some(AutoApprove::default()));
    h.server.stop().await;
}

/// Chats from before it was noted who chose their rules: the stricter reading wins.
#[tokio::test]
async fn unknown_rules_are_never_loosened_by_a_role() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    let (_, id) = c.chat(json!({ "projectId": "pr1" })).await;
    c.assign("read-only", "project", "pr1").await;
    let note = format!("access/rules-from/{id}");
    assert!(h.store.kv_get(&note).await.unwrap().is_some());
    h.store.kv_delete(&note).await.unwrap();
    c.assign("full", "project", "pr1").await;
    assert_eq!(rules(&h, &id).await, Some(AutoApprove::default()));
    c.unassign("project", "pr1").await;
    assert_eq!(rules(&h, &id).await, Some(AutoApprove::default()));
    h.server.stop().await;
}

/// The same for the global role: rules changed by hand while it is on are the user's.
#[tokio::test]
async fn global_rules_changed_by_hand_survive_the_global_role() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    let saved = c.request("polymind.roles.save", json!({ "name": "Mine", "autoApprove": { "readProject": true, "network": true } })).await;
    let id = saved["role"]["id"].as_str().unwrap().to_string();
    c.request("polymind.roles.assign", json!({ "roleId": id, "kind": "global" })).await;
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "network": false } })).await;
    let by_hand = h.engine.config().auto_approve;
    c.request("polymind.roles.save", json!({ "id": id, "name": "Mine", "autoApprove": { "readProject": true, "editProject": true } })).await;
    assert_eq!(h.engine.config().auto_approve, by_hand);
    c.request("polymind.roles.unassign", json!({ "kind": "global" })).await;
    assert_eq!(h.engine.config().auto_approve, by_hand, "YOLO does not come back");
    h.server.stop().await;
}

/// QA13 B 4: YOLO is only stored on a chat when it was asked for and acknowledged there.
#[tokio::test]
async fn global_yolo_is_not_copied_onto_a_chat() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, id) = c.chat(json!({ "label": "a" })).await;
    c.global_yolo(true).await;
    // nothing to change: nothing is stored
    assert_eq!(c.code_of("polymind.autoApprove.set", json!({ "sessionKey": key })).await, "nothing_to_change");
    c.request("polymind.autoApprove.set", json!({ "sessionKey": key, "patch": {} })).await;
    for (p, code) in [
        (json!({ "reset": "true" }), "wrong_type"),
        (json!({ "patch": { "yolo": true }, "acknowledgeYolo": "true" }), "wrong_type"),
        (json!({ "patch": { "yolo": true } }), "YOLO_NOT_ACKNOWLEDGED"),
    ] {
        let mut p = p;
        p["sessionKey"] = json!(key);
        assert_eq!(c.code_of("polymind.autoApprove.set", p).await, code);
    }
    assert_eq!(rules(&h, &id).await, None);
    // another switch does not take YOLO along
    let r = c.request("polymind.autoApprove.set", json!({ "sessionKey": key, "patch": { "browser": true } })).await;
    assert_eq!((&r["session"]["browser"], &r["session"]["yolo"]), (&json!(true), &json!(false)));
    c.global_yolo(false).await;
    assert!(c.asks(&key).await);
    // acknowledged it is stored, and the next switch keeps it
    c.request("polymind.autoApprove.set", json!({ "sessionKey": key, "acknowledgeYolo": true, "patch": { "yolo": true } })).await;
    c.request("polymind.autoApprove.set", json!({ "sessionKey": key, "patch": { "browser": false } })).await;
    assert!(rules(&h, &id).await.unwrap().yolo);
    h.server.stop().await;
}

/// QA13 B 5: the rules of every chat change only when the call says so.
#[tokio::test]
async fn a_misspelled_or_missing_chat_never_means_every_chat() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, id) = c.chat(json!({ "label": "a" })).await;
    let (other, _) = c.chat(json!({ "label": "b" })).await;
    let before = h.engine.config().auto_approve;
    for change in [json!({ "patch": { "yolo": true }, "acknowledgeYolo": true }), json!({ "patch": { "browser": true } }), json!({ "reset": true })] {
        for (field, code) in [("sessionkey", "unknown_field"), ("session_key", "unknown_field"), ("SessionKey", "unknown_field"), ("sessionId", "unknown_field"), ("sessionKey\u{200B}", "unknown_field"), ("", "scope_required")] {
            let mut p = change.clone();
            if !field.is_empty() {
                p[field] = json!(key);
            }
            assert_eq!(c.code_of("polymind.autoApprove.set", p.clone()).await, code, "{p}");
            if !field.is_empty() {
                p["scope"] = json!("global");
                assert_eq!(c.code_of("polymind.autoApprove.set", p.clone()).await, code, "{p}");
            }
        }
        let mut p = change.clone();
        (p["sessionKey"], p["key"]) = (json!(key), json!(other));
        assert_eq!(c.code_of("polymind.autoApprove.set", p).await, "bad_session_key");
    }
    assert_eq!(c.code_of("polymind.autoApprove.get", json!({ "sessionkey": key })).await, "unknown_field");
    assert_eq!(h.engine.config().auto_approve, before);
    assert_eq!(rules(&h, &id).await, None);
    h.server.stop().await;
}

/// QA13 B 6: a permission mode that would not be set is refused, and so is a field of the wrong type.
#[tokio::test]
async fn sessions_create_refuses_what_it_would_not_do() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let count = h.store.list_sessions(None, true).await.unwrap().len();
    for field in ["permission_mode", "permissionmode", "PermissionMode", "permisionMode"] {
        assert_eq!(c.code_of("sessions.create", json!({ field: "guarded" })).await, "unknown_field");
    }
    for p in [json!({ "projectId": 5 }), json!({ "agentId": ["ag1"] }), json!({ "cwd": 5 }), json!({ "label": 5 }), json!({ "parentSessionKey": 5 }), json!({ "fork": "true" }), json!({ "key": 5 })] {
        assert_eq!(c.code_of("sessions.create", p).await, "wrong_type");
    }
    assert_eq!(h.store.list_sessions(None, true).await.unwrap().len(), count, "nothing was made");

    // the same key again gives the same chat, unless another mode is asked for: "ok" would be untrue
    let (key, id) = c.chat(json!({ "key": "once", "permissionMode": "workspace" })).await;
    let again = c.request("sessions.create", json!({ "key": "once", "permissionMode": "workspace" })).await;
    assert_eq!((&again["adopted"], &again["key"]), (&json!(true), &json!(key)));
    let before = rules(&h, &id).await;
    assert_eq!(c.code_of("sessions.create", json!({ "key": "once", "permissionMode": "guarded" })).await, "chat_exists_other_mode");
    assert_eq!(rules(&h, &id).await, before);
    assert_eq!(c.code_of("sessions.patch", json!({ "key": key, "permission_mode": "guarded" })).await, "unknown_field");
    h.server.stop().await;
}
