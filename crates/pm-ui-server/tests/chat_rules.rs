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
        Client::open_in(h, "en").await
    }

    async fn open_in(h: &Harness, locale: &str) -> Client {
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

/// What the user can do to the global rules while a global role is on.
async fn change_global(c: &mut Client, how: &str) {
    let patches: &[Value] = &match how {
        "nothing" => vec![],
        "reset" => {
            c.request("polymind.autoApprove.set", json!({ "scope": "global", "reset": true })).await;
            vec![]
        }
        "yolo off" => vec![json!({ "yolo": false })],
        "edit on and off" => vec![json!({ "editProject": true }), json!({ "editProject": false })],
        "browser on" => vec![json!({ "browser": true })],
        "config: yolo off" | "config: network on and off" => {
            let all: &[Value] = if how == "config: yolo off" { &[json!({ "yolo": false })] } else { &[json!({ "network": true }), json!({ "network": false })] };
            for aa in all {
                let hash = c.request("config.get", json!({})).await["hash"].clone();
                let raw = json!({ "polymind": { "autoApprove": aa } }).to_string();
                c.request("config.patch", json!({ "raw": raw, "baseHash": hash })).await;
            }
            vec![]
        }
        other => panic!("{other}"),
    };
    for p in patches {
        c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": p })).await;
    }
}

/// QA14 B 1: YOLO was on for every chat before the global role. However the role goes, and whatever the user did
/// meanwhile, YOLO is off afterwards and the answer says so.
#[tokio::test]
async fn no_way_out_of_a_global_role_turns_yolo_on() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, id) = c.chat(json!({ "label": "free" })).await;
    for how in ["nothing", "yolo off", "reset", "edit on and off", "browser on", "config: yolo off", "config: network on and off"] {
        for out in ["unassign", "another role", "own role edited", "own role deleted"] {
            let what = format!("{how}, {out}");
            c.global_yolo(true).await;
            assert!(h.engine.config().auto_approve.yolo);
            let role = if out.starts_with("own") {
                c.request("polymind.roles.save", json!({ "name": "Mine", "autoApprove": { "readProject": true } })).await["role"]["id"].clone()
            } else {
                json!("read-only")
            };
            c.request("polymind.roles.assign", json!({ "roleId": role, "kind": "global" })).await;
            assert!(!h.engine.config().auto_approve.yolo, "{what}");
            change_global(&mut c, how).await;
            match out {
                "another role" => {
                    c.request("polymind.roles.assign", json!({ "roleId": "coder", "kind": "global" })).await;
                }
                "own role edited" => {
                    c.request("polymind.roles.save", json!({ "id": role, "name": "Mine", "autoApprove": { "readProject": true, "executeSafe": true } })).await;
                }
                _ => {}
            }
            assert!(!h.engine.config().auto_approve.yolo, "{what}");
            let (method, p) = if out == "own role deleted" { ("polymind.roles.delete", json!({ "id": role })) } else { ("polymind.roles.unassign", json!({ "kind": "global" })) };
            let r = c.request(method, p).await;
            assert!(!h.engine.config().auto_approve.yolo, "{what}");
            let saved = h.store.kv_get("app/settings").await.unwrap().unwrap();
            assert_eq!(saved["autoApprove"]["yolo"], false, "{what}: after a restart");
            let got = c.request("polymind.autoApprove.get", json!({ "sessionKey": key })).await;
            assert_eq!((&got["effective"]["yolo"], &got["global"]["yolo"]), (&json!(false), &json!(false)), "{what}");
            // after a change by hand another role takes the user's rules for the earlier ones: YOLO is long gone then
            if out != "another role" {
                assert_eq!(r["yoloStayedOff"], true, "{what}: {r}");
                assert!(r["notice"].as_str().unwrap().contains("YOLO stayed off"), "{r}");
            }
            if out == "own role edited" {
                c.request("polymind.roles.delete", json!({ "id": role })).await;
            }
        }
    }
    assert!(rules(&h, &id).await.is_none());
    h.server.stop().await;
}

/// QA14 B 1, what it leads to: the dangerous tool asks in a chat that follows the global rules.
#[tokio::test]
async fn a_chat_still_asks_after_the_global_role_is_gone() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, _) = c.chat(json!({ "label": "free" })).await;
    for how in ["nothing", "yolo off", "reset", "config: yolo off"] {
        c.global_yolo(true).await;
        assert!(!c.asks(&key).await, "YOLO is on");
        c.request("polymind.roles.assign", json!({ "roleId": "coder", "kind": "global" })).await;
        assert!(c.asks(&key).await, "{how}: the role is on");
        change_global(&mut c, how).await;
        c.request("polymind.roles.unassign", json!({ "kind": "global" })).await;
        assert!(c.asks(&key).await, "{how}: the role is gone");
    }
    // only the user turns it on, and only with the acknowledgement
    let on = json!({ "scope": "global", "patch": { "yolo": true } });
    assert_eq!(c.code_of("polymind.autoApprove.set", on).await, "YOLO_NOT_ACKNOWLEDGED");
    h.server.stop().await;
}

/// The other switches: without a change by hand the earlier rules are back, a choice made while the role is on stays,
/// also when it ends up equal to what the role wrote.
#[tokio::test]
async fn a_global_choice_made_while_a_role_is_on_stays() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let read_only = AutoApprove::default();
    let browsing = AutoApprove { browser: true, ..read_only.clone() };
    for (how, after) in [("nothing", &browsing), ("yolo off", &read_only), ("reset", &read_only), ("edit on and off", &read_only)] {
        c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "browser": true } })).await;
        c.request("polymind.roles.assign", json!({ "roleId": "read-only", "kind": "global" })).await;
        change_global(&mut c, how).await;
        assert_eq!(h.engine.config().auto_approve, read_only);
        let r = c.request("polymind.roles.unassign", json!({ "kind": "global" })).await;
        assert_eq!(&h.engine.config().auto_approve, after, "{how}");
        assert_eq!((&r["yoloStayedOff"], &r["notice"]), (&json!(false), &Value::Null), "YOLO was never on");
    }
    // an empty change is no choice, and YOLO turned on by the user while the role is on is theirs too
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "browser": true } })).await;
    c.request("polymind.roles.assign", json!({ "roleId": "read-only", "kind": "global" })).await;
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": {} })).await;
    c.request("polymind.roles.unassign", json!({ "kind": "global" })).await;
    assert!(h.engine.config().auto_approve.browser);
    c.request("polymind.roles.assign", json!({ "roleId": "read-only", "kind": "global" })).await;
    c.global_yolo(true).await;
    c.request("polymind.roles.unassign", json!({ "kind": "global" })).await;
    assert!(h.engine.config().auto_approve.yolo);
    h.server.stop().await;
}

/// The same rule for one chat: YOLO is on for every chat, and the role that made this one ask goes away.
#[tokio::test]
async fn a_chat_still_asks_after_the_role_that_restricted_it_is_gone() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    for (kind, target) in [("project", "pr1"), ("agent", "ag1")] {
        for deleted in [false, true] {
            let saved = c.request("polymind.roles.save", json!({ "name": "Mine", "autoApprove": { "readProject": true, "network": true } })).await;
            let role = saved["role"]["id"].as_str().unwrap().to_string();
            let (key, id) = c.chat(if kind == "agent" { json!({ "agentId": "zetabot" }) } else { json!({ "projectId": "pr1" }) }).await;
            assert_eq!(c.assign(&role, kind, target).await["sessionsUpdated"], 1);
            let (method, p) = if deleted { ("polymind.roles.delete", json!({ "id": role })) } else { ("polymind.roles.unassign", json!({ "kind": kind, "target": target })) };
            let r = c.request(method, p).await;
            assert_eq!((&r["yoloStayedOff"], &r["yoloStayedOffChats"]), (&json!(true), &json!(1)), "{r}");
            assert!(r["notice"].as_str().unwrap().contains("(1)"), "{r}");
            assert_eq!(rules(&h, &id).await, Some(AutoApprove::default()), "the global rules without YOLO");
            assert!(c.asks(&key).await);
            // another role change does not let go of it either
            c.assign("coder", if kind == "agent" { "project" } else { "agent" }, if kind == "agent" { "pr1" } else { "ag1" }).await;
            c.unassign(if kind == "agent" { "project" } else { "agent" }, if kind == "agent" { "pr1" } else { "ag1" }).await;
            assert_eq!(rules(&h, &id).await, Some(AutoApprove::default()));
            assert!(h.engine.config().auto_approve.yolo);
            if !deleted {
                c.request("polymind.roles.delete", json!({ "id": role })).await;
            }
            c.request("sessions.delete", json!({ "key": key })).await;
        }
    }
    h.server.stop().await;
}

/// The answer is in the language of the window.
#[tokio::test]
async fn the_yolo_notice_is_in_turkish_too() {
    let h = harness().await;
    let mut c = Client::open_in(&h, "tr-TR").await;
    c.global_yolo(true).await;
    c.request("polymind.roles.assign", json!({ "roleId": "coder", "kind": "global" })).await;
    let r = c.request("polymind.roles.unassign", json!({ "kind": "global" })).await;
    assert!(r["notice"].as_str().unwrap().starts_with("YOLO kapalı kaldı"), "{r}");
    h.server.stop().await;
}

/// The wire key of a chat.
async fn key_of(c: &mut Client, id: &str) -> String {
    let list = c.request("sessions.list", json!({})).await;
    let row = list["sessions"].as_array().unwrap().iter().find(|s| s["sessionId"] == id).unwrap_or_else(|| panic!("{id} is not listed: {list}"));
    row["key"].as_str().unwrap().to_string()
}

/// QA14 B 2: a chat an automation, a channel or a webhook made gets the role of its agent or project, before the first
/// window came as well as after.
#[tokio::test]
async fn a_chat_made_without_a_window_gets_its_role() {
    let h = harness().await;
    let folder = h._dir.path().join("sub");
    std::fs::create_dir(&folder).unwrap();
    let (early, _) = h.engine.run_headless("early", None, Some("ag1"), None, None).await.unwrap();
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    // a role with every tool, so that the dangerous one is there to ask
    let saved = c.request("polymind.roles.save", json!({ "name": "Strict", "autoApprove": { "readProject": true } })).await;
    let role = saved["role"]["id"].as_str().unwrap().to_string();
    // the chat was made before the role: it gets it when the role is put on, as every chat
    c.assign(&role, "agent", "ag1").await;
    c.assign(&role, "project", "pr1").await;
    assert_eq!(rules_soon(&h, &early).await, AutoApprove::default());

    let (by_agent, _) = h.engine.run_headless("go", None, Some("ag1"), None, None).await.unwrap();
    let (by_folder, _) = h.engine.run_headless("go", None, None, Some(folder), None).await.unwrap();
    for id in [&by_agent, &by_folder] {
        assert_eq!(rules_soon(&h, id).await, AutoApprove::default());
        let key = key_of(&mut c, id).await;
        assert!(c.asks(&key).await, "the user goes on in that chat");
    }
    // the role is put on once: the user takes the rules off, and nothing that is announced later brings them back
    let key = key_of(&mut c, &by_agent).await;
    c.request("polymind.autoApprove.set", json!({ "sessionKey": key, "reset": true })).await;
    c.request("sessions.patch", json!({ "key": key, "label": "renamed" })).await;
    // a chat made after that has been looked at when it has its role, so the events before it were too
    let (last, _) = h.engine.run_headless("last", None, Some("ag1"), None, None).await.unwrap();
    rules_soon(&h, &last).await;
    assert_eq!(rules(&h, &by_agent).await, None);
    h.server.stop().await;
}

/// The roles are there from an earlier start, and the automation runs before any window is open.
#[tokio::test]
async fn a_chat_made_before_the_first_window_gets_its_role() {
    let h = harness().await;
    h.store.kv_set("access/role-assign", &json!({ "agents": { "ag1": { "roleId": "read-only", "previousTools": [] } } })).await.unwrap();
    let (early, _) = h.engine.run_headless("early", None, Some("ag1"), None, None).await.unwrap();
    let mut old = h.store.get_session(&early).await.unwrap().unwrap();
    (old.id, old.created_at) = ("0123456789abcdef0123456789abcdef".into(), 1);
    h.store.upsert_session(&old).await.unwrap();
    let mut c = Client::open(&h).await;
    c.request("polymind.roles.list", json!({})).await;
    assert_eq!(rules_soon(&h, &early).await, AutoApprove::default());
    // one from an earlier start is not new: the user may have taken its rules off
    let key = key_of(&mut c, &old.id).await;
    c.request("sessions.patch", json!({ "key": key, "label": "old" })).await;
    let (last, _) = h.engine.run_headless("last", None, Some("ag1"), None, None).await.unwrap();
    rules_soon(&h, &last).await;
    assert_eq!(rules(&h, &old.id).await, None);
    h.server.stop().await;
}

/// QA14 B 3: a chat opened by the folder of a project, or one below it, has the project's role as one opened by its id.
#[tokio::test]
async fn a_chat_opened_by_folder_gets_the_role_of_the_project() {
    let h = harness().await;
    let sub = h._dir.path().join("src");
    std::fs::create_dir(&sub).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    let (_, before) = c.chat(json!({ "cwd": h._dir.path() })).await;
    assert_eq!(c.assign("read-only", "project", "pr1").await["sessionsUpdated"], 1, "a chat that is there gets it too");
    let mut ids = vec![before];
    for cwd in [h._dir.path().to_path_buf(), sub.clone(), sub.join("..")] {
        let (key, id) = c.chat(json!({ "cwd": cwd })).await;
        // no waiting: the role is on when the answer comes
        assert_eq!(rules(&h, &id).await, Some(AutoApprove::default()), "{cwd:?}");
        assert!(c.asks(&key).await, "{cwd:?}");
        ids.push(id);
    }
    let (key, id) = c.chat(json!({ "cwd": elsewhere.path() })).await;
    assert_eq!(rules(&h, &id).await, None);
    assert!(!c.asks(&key).await);
    // they follow the role as the others do, and a change of another role leaves them
    c.assign("coder", "agent", "ag1").await;
    c.unassign("agent", "ag1").await;
    c.assign("coder", "project", "pr1").await;
    for id in &ids {
        assert!(rules(&h, id).await.unwrap().edit_project);
    }
    c.global_yolo(false).await;
    c.unassign("project", "pr1").await;
    for id in &ids {
        assert_eq!(rules(&h, id).await, None);
    }
    // the closest project counts, also when it has no role
    h.store.upsert_project(&Project { id: "pr2".into(), name: "inner".into(), path: sub.clone(), created_at: 1, last_opened_at: None }).await.unwrap();
    c.assign("read-only", "project", "pr1").await;
    let (_, inner) = c.chat(json!({ "cwd": sub })).await;
    assert_eq!(rules(&h, &inner).await, None);
    h.server.stop().await;
}

/// The first message comes with the call that makes the chat: the role is on before it runs.
#[tokio::test]
async fn the_role_is_on_before_the_first_run() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    c.assign("read-only", "project", "pr1").await;
    let r = c.request("sessions.create", json!({ "projectId": "pr1", "message": "wipe it" })).await;
    assert_eq!(r["runStarted"], true);
    loop {
        let f = if let Some(e) = c.events.pop_front() { e } else { c.read().await };
        if f["event"].as_str().is_some_and(|e| e.ends_with("approval.requested")) {
            break;
        }
        assert!(!(f["event"] == "chat" && f["payload"]["state"] == "final"), "it ran without asking");
    }
    h.server.stop().await;
}

/// QA14 C 10: a fork from the last completed message, made while a reply is being written, ends at the last answer.
#[tokio::test]
async fn a_fork_during_a_run_leaves_the_open_question_out() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (key, id) = c.chat(json!({ "label": "a" })).await;
    let fork = json!({ "parentSessionKey": key, "fork": true, "forkFrom": "last-completed" });
    let texts = |id: String| {
        let store = h.store.clone();
        async move { store.list_messages(&id).await.unwrap().iter().map(|m| m.text()).collect::<Vec<_>>() }
    };
    h.store.append_message(&id, &Message::user_text("one")).await.unwrap();
    h.store.append_message(&id, &Message::assistant_text("answer")).await.unwrap();
    c.request("chat.send", json!({ "sessionKey": key, "message": "two", "idempotencyKey": "run-open" })).await;
    loop {
        let f = if let Some(e) = c.events.pop_front() { e } else { c.read().await };
        if f["event"].as_str().is_some_and(|e| e.ends_with("approval.requested")) {
            break;
        }
    }
    // the run waits for the approval
    let (_, child) = c.chat(fork.clone()).await;
    assert_eq!(texts(child).await, ["one", "answer"]);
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

/// A role put on another target and taken off again: nothing about the chats of `pr1`.
async fn unrelated_role_change(c: &mut Client) {
    c.assign("coder", "agent", "ag1").await;
    c.unassign("agent", "ag1").await;
}

async fn effective(c: &mut Client, key: &str) -> Value {
    c.request("polymind.autoApprove.get", json!({ "sessionKey": key })).await["effective"].clone()
}

/// A role with every tool, so that the dangerous one is there to ask.
async fn strict_role(c: &mut Client) -> String {
    let saved = c.request("polymind.roles.save", json!({ "name": "Strict", "autoApprove": { "readProject": true } })).await;
    saved["role"]["id"].as_str().unwrap().to_string()
}

fn project(id: &str, path: &Path) -> Project {
    Project { id: id.into(), name: id.into(), path: path.to_path_buf(), created_at: 1, last_opened_at: None }
}

/// QA15 B 1: a chat opened by folder keeps the role of its project when a closer project is registered later, whatever
/// happens to other roles. Only a role put on the closer project replaces it, and that one gives way to the first again.
#[tokio::test]
async fn a_closer_project_registered_later_takes_no_role_away() {
    let h = harness().await;
    let sub = h._dir.path().join("src");
    std::fs::create_dir(&sub).unwrap();
    let mut c = Client::open(&h).await;
    let role = strict_role(&mut c).await;
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "editProject": true } })).await;
    c.assign(&role, "project", "pr1").await;
    let (key, id) = c.chat(json!({ "cwd": sub })).await;
    h.store.upsert_project(&project("pr2", &sub)).await.unwrap();
    for yolo in [false, true] {
        c.global_yolo(yolo).await;
        unrelated_role_change(&mut c).await;
        c.global_yolo(true).await;
        assert_eq!(rules(&h, &id).await, Some(AutoApprove::default()), "YOLO {yolo}");
        let now = effective(&mut c, &key).await;
        assert_eq!((&now["yolo"], &now["editProject"]), (&json!(false), &json!(false)));
        assert!(c.asks(&key).await, "YOLO {yolo}");
    }
    // it still follows the role it has
    c.request("polymind.roles.save", json!({ "id": role, "name": "Strict", "autoApprove": { "readProject": true, "network": true } })).await;
    assert!(rules(&h, &id).await.unwrap().network);
    // a role of the closer project comes first, and the other one is back when it goes
    c.assign("coder", "project", "pr2").await;
    assert!(rules(&h, &id).await.unwrap().edit_project);
    c.unassign("project", "pr2").await;
    let back = rules(&h, &id).await.unwrap();
    assert!(back.network && !back.edit_project);
    // taking its own role away reaches it too
    c.global_yolo(false).await;
    c.unassign("project", "pr1").await;
    assert_eq!(rules(&h, &id).await, None);
    h.server.stop().await;
}

/// QA15 B 1: the same while the folder of the chat cannot be found (a missing link, a drive that is not there).
#[cfg(unix)]
#[tokio::test]
async fn a_chat_keeps_its_role_while_its_folder_is_missing() {
    let h = harness().await;
    let elsewhere = tempfile::tempdir().unwrap();
    let link = elsewhere.path().join("link");
    std::os::unix::fs::symlink(h._dir.path(), &link).unwrap();
    let mut c = Client::open(&h).await;
    let role = strict_role(&mut c).await;
    c.assign(&role, "project", "pr1").await;
    let (key, id) = c.chat(json!({ "cwd": link })).await;
    assert_eq!(rules(&h, &id).await, Some(AutoApprove::default()));
    std::fs::remove_file(&link).unwrap();
    unrelated_role_change(&mut c).await;
    assert_eq!(rules(&h, &id).await, Some(AutoApprove::default()));
    // an edit of its own role reaches it all the same
    c.request("polymind.roles.save", json!({ "id": role, "name": "Strict", "autoApprove": { "readProject": true, "network": true } })).await;
    assert!(rules(&h, &id).await.unwrap().network);
    std::os::unix::fs::symlink(h._dir.path(), &link).unwrap();
    c.global_yolo(true).await;
    unrelated_role_change(&mut c).await;
    assert_eq!(effective(&mut c, &key).await["yolo"], false);
    assert!(c.asks(&key).await);
    h.server.stop().await;
}

/// Rules a role left on a chat stay as they are at a change that is not about it, also in a chat made under it: the global
/// rules may be looser by then.
#[tokio::test]
async fn an_unrelated_change_does_not_loosen_a_chat_that_lost_its_role() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    c.assign("read-only", "project", "pr1").await;
    let (key, id) = c.chat(json!({ "projectId": "pr1" })).await;
    c.unassign("project", "pr1").await;
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "yolo": false, "editProject": true } })).await;
    unrelated_role_change(&mut c).await;
    let (_, child) = c.chat(json!({ "parentSessionKey": key, "label": "sub" })).await;
    for s in [&id, &child] {
        assert_eq!(rules(&h, s).await, Some(AutoApprove::default()));
    }
    h.server.stop().await;
}

/// QA15 B 2: the id of a project that is not there (any more) does not hide the folder: the call is refused.
#[tokio::test]
async fn a_chat_in_an_unknown_project_is_refused() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    let role = strict_role(&mut c).await;
    c.assign(&role, "project", "pr1").await;
    let count = h.store.list_sessions(None, true).await.unwrap().len();
    let dir = h._dir.path();
    let models = json!(["ovh/gpt-oss-120b", "ovh/other"]);
    for (id, code) in [(json!("nope"), "project_not_found"), (json!("PR1"), "project_not_found"), (json!(5), "wrong_type")] {
        assert_eq!(c.code_of("sessions.create", json!({ "cwd": dir, "projectId": id })).await, code);
        assert_eq!(c.code_of("sessions.create", json!({ "projectId": id, "message": "wipe it" })).await, code);
        assert_eq!(c.code_of("polymind.compare.start", json!({ "prompt": "hi", "models": models, "cwd": dir, "projectId": id })).await, code);
    }
    assert_eq!(h.store.list_sessions(None, true).await.unwrap().len(), count, "nothing was made");
    let (_, id) = c.chat(json!({ "cwd": dir, "projectId": null })).await;
    assert_eq!(rules(&h, &id).await, Some(AutoApprove::default()));
    let mut tr = Client::open_in(&h, "tr-TR").await;
    let r = tr.request_raw("sessions.create", json!({ "cwd": dir, "projectId": "nope" })).await;
    assert_eq!(r["error"]["message"], "Proje bulunamadı: nope");
    h.server.stop().await;
}

/// QA15 B 2: a chat that has such an id from before gets the role of the project of its folder when it is put on.
#[tokio::test]
async fn a_role_reaches_a_chat_with_an_outdated_project_id() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.global_yolo(true).await;
    let role = strict_role(&mut c).await;
    let (key, id) = c.chat(json!({ "cwd": h._dir.path() })).await;
    let mut old = h.store.get_session(&id).await.unwrap().unwrap();
    old.project_id = Some("gone".into());
    h.store.upsert_session(&old).await.unwrap();
    assert!(!c.asks(&key).await);
    assert_eq!(c.assign(&role, "project", "pr1").await["sessionsUpdated"], 1);
    assert_eq!(effective(&mut c, &key).await["yolo"], false);
    assert!(c.asks(&key).await);
    h.server.stop().await;
}

/// QA15 B 5: taking a role off a project that does not exist is refused and changes nothing.
#[tokio::test]
async fn a_role_is_not_taken_off_an_unknown_project() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.assign("read-only", "project", "pr1").await;
    for target in ["nope", "acme", "PR1"] {
        for method in ["polymind.roles.unassign", "polymind.roles.assign"] {
            assert_eq!(c.code_of(method, json!({ "kind": "project", "target": target, "roleId": "coder" })).await, "project_not_found");
        }
    }
    assert_eq!(c.request("polymind.roles.list", json!({})).await["projects"][0]["roleId"], "read-only");
    c.unassign("project", "pr1").await;
    c.unassign("project", "pr1").await;
    // the row of a project that was removed can go
    c.assign("read-only", "project", "pr1").await;
    h.store.delete_project("pr1").await.unwrap();
    c.unassign("project", "pr1").await;
    assert_eq!(c.code_of("polymind.roles.unassign", json!({ "kind": "project", "target": "pr1" })).await, "project_not_found");
    h.server.stop().await;
}

/// QA15 C 6: the fork of a chat without a name is named in one language, that of the window.
#[tokio::test]
async fn a_fork_of_an_unnamed_chat_is_named_in_the_language_of_the_window() {
    let h = harness().await;
    for (locale, names) in [("tr-TR", ["Yeni sohbet (çatal)", "Yeni sohbet (çatal 2)"]), ("en", ["New chat (fork)", "New chat (fork 2)"])] {
        let mut c = Client::open_in(&h, locale).await;
        let (key, id) = c.chat(json!({})).await;
        h.store.append_message(&id, &Message::assistant_text("answer")).await.unwrap();
        let entry = h.store.list_messages(&id).await.unwrap()[0].id.clone();
        let (_, first) = c.chat(json!({ "parentSessionKey": key, "fork": true })).await;
        assert_eq!(h.store.get_session(&first).await.unwrap().unwrap().title, names[0]);
        let forked = c.request("sessions.fork", json!({ "sessionKey": key, "entryId": entry })).await;
        let row = c.request("sessions.describe", json!({ "key": forked["sessionKey"] })).await;
        assert_eq!(row["session"]["label"], names[1]);
    }
    h.server.stop().await;
}
