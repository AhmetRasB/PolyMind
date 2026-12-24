//! sessions.* / sessions.files.* over a real UiServer (in-memory store, no provider calls).

use std::collections::VecDeque;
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

struct NoProvider {
    cfg: ProviderConfig,
}

#[async_trait::async_trait]
impl Provider for NoProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        // a little latency, so a second send can arrive while a run is still going
        tokio::time::sleep(Duration::from_millis(60)).await;
        let last_user = req.messages.iter().rev().find(|m| m.role == Role::User).map(|m| m.text()).unwrap_or_default();
        if last_user.contains("take your time") {
            tokio::time::sleep(Duration::from_millis(1_500)).await;
        }
        if last_user.contains("please fail") {
            return Err(ProviderError::Other { message: "scripted failure".into() });
        }
        let events: Vec<Result<StreamEvent, ProviderError>> = vec![Ok(StreamEvent::TextDelta { text: "ok".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })];
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

struct NoFactory;
impl ProviderFactory for NoFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(NoProvider { cfg: cfg.clone() })
    }
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    store: Arc<SqliteStore>,
}

async fn harness() -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(NoFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] }, checkpoints_enabled: false, ..Default::default() };
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
        cfg,
    );
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, store }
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
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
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

    /// Send a request without waiting for its answer.
    async fn post(&mut self, method: &str, params: Value) -> String {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        id
    }

    async fn request_raw(&mut self, method: &str, params: Value) -> Value {
        let id = self.post(method, params).await;
        self.answer(&id).await
    }

    async fn answer(&mut self, id: &str) -> Value {
        // answers of requests sent ahead may come in any order: kept like the events
        if let Some(i) = self.events.iter().position(|f| f["type"] == "res" && f["id"] == id) {
            return self.events.remove(i).unwrap();
        }
        loop {
            let f = self.read().await;
            if f["type"] == "res" && f["id"] == id {
                return f;
            }
            self.events.push_back(f);
        }
    }

    /// The first event (already received or arriving within a few seconds) that `pred` accepts.
    async fn wait_event(&mut self, pred: impl Fn(&Value) -> bool) -> Option<Value> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(i) = self.events.iter().position(&pred) {
                return self.events.remove(i);
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(left, self.ws.next()).await {
                Ok(Some(Ok(WsMsg::Text(t)))) => {
                    let f: Value = serde_json::from_str(&t).unwrap();
                    self.events.push_back(f);
                }
                Ok(Some(Ok(_))) => continue,
                _ => return None,
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }
}

async fn session_id_titled(store: &SqliteStore, title: &str) -> String {
    store.list_sessions(None, true).await.unwrap().into_iter().find(|s| s.title == title).map(|s| s.id).expect("session")
}

#[tokio::test]
async fn reset_clears_the_transcript_but_keeps_child_chats() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let parent = c.request("sessions.create", json!({ "label": "Parent" })).await;
    let parent_key = parent["key"].as_str().unwrap().to_string();
    let child = c.request("sessions.create", json!({ "label": "Child", "parentSessionKey": parent_key })).await;
    assert_eq!(child["entry"]["spawnedBy"], parent_key.as_str(), "a new child chat names its real parent: {child}");

    let pid = session_id_titled(&h.store, "Parent").await;
    let cid = session_id_titled(&h.store, "Child").await;
    h.store.append_message(&pid, &Message::new(Role::User, vec![ContentPart::text("parent message")])).await.unwrap();
    h.store.append_message(&cid, &Message::new(Role::User, vec![ContentPart::text("child message")])).await.unwrap();

    c.request("sessions.reset", json!({ "key": parent_key })).await;

    assert!(h.store.list_messages(&pid).await.unwrap().is_empty(), "the reset chat is empty");
    let kid = h.store.get_session(&cid).await.unwrap().expect("the child chat survives a reset of its parent");
    assert_eq!(kid.parent_id.as_deref(), Some(pid.as_str()), "and stays attached to it");
    assert_eq!(h.store.list_messages(&cid).await.unwrap().len(), 1, "with its own transcript");

    // a rename of the child keeps pointing at the parent in the emitted row
    let patched = c.request("sessions.patch", json!({ "key": child["key"], "label": "Child 2" })).await;
    assert_eq!(patched["entry"]["spawnedBy"], parent_key.as_str());
}

#[tokio::test]
async fn search_finds_turkish_text_and_snippets_the_match() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.request("sessions.create", json!({ "label": "Trip" })).await;
    let sid = session_id_titled(&h.store, "Trip").await;
    let text = format!("{} Dün İstanbul'a gittik, hava güzeldi.", "İĞŞ ".repeat(40));
    h.store.append_message(&sid, &Message::new(Role::User, vec![ContentPart::text(text)])).await.unwrap();
    let r = c.request("sessions.search", json!({ "query": "İstanbul" })).await;
    let results = r["results"].as_array().unwrap();
    assert_eq!(results.len(), 1, "{r}");
    let snippet = results[0]["snippet"].as_str().unwrap();
    assert!(snippet.contains("İstanbul'a gittik"), "the snippet shows the match: {snippet}");
    assert!(snippet.starts_with('…'), "and is cut before it: {snippet}");
}

#[tokio::test]
async fn renaming_a_group_onto_an_existing_one_merges_them() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.request("sessions.groups.create", json!({ "name": "Work" })).await;
    c.request("sessions.groups.create", json!({ "name": "Home" })).await;
    let r = c.request("sessions.groups.rename", json!({ "name": "Home", "to": "Work" })).await;
    let names: Vec<&str> = r["groups"].as_array().unwrap().iter().filter_map(|g| g["name"].as_str()).collect();
    assert_eq!(names, vec!["Work"]);
    let r = c.request("sessions.groups.put", json!({ "names": ["A", " A ", "", "B"] })).await;
    let names: Vec<&str> = r["groups"].as_array().unwrap().iter().filter_map(|g| g["name"].as_str()).collect();
    assert_eq!(names, vec!["A", "B"]);
}

#[tokio::test]
async fn files_panel_sorts_before_cutting_and_checks_absolute_paths() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("proj");
    std::fs::create_dir(&dir).unwrap();
    for i in 0..520 {
        std::fs::write(dir.join(format!("f{i:03}.txt")), "x").unwrap();
    }
    std::fs::create_dir(dir.join("zz_folder")).unwrap();
    std::fs::write(dir.join("a.txt"), "hello").unwrap();
    // a sibling whose name starts with the project folder's name
    std::fs::create_dir(base.path().join("proj-old")).unwrap();
    std::fs::write(base.path().join("proj-old").join("secret.txt"), "no").unwrap();

    let s = c.request("sessions.create", json!({ "label": "Code", "cwd": dir.display().to_string() })).await;
    let key = s["key"].as_str().unwrap().to_string();

    let l = c.request("sessions.files.list", json!({ "sessionKey": key })).await;
    let entries = l["browser"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 500);
    assert_eq!(l["browser"]["truncated"], true);
    assert_eq!((entries[0]["name"].as_str(), entries[0]["kind"].as_str()), (Some("zz_folder"), Some("directory")), "folders come first even in a big folder");
    assert_eq!(entries[1]["name"], "a.txt");
    assert_eq!(entries[2]["name"], "f000.txt");

    // relative, absolute (non-canonical on macOS: /var vs /private/var) and canonical absolute paths all work
    for path in ["a.txt".to_string(), dir.join("a.txt").display().to_string(), std::fs::canonicalize(dir.join("a.txt")).unwrap().display().to_string()] {
        let g = c.request("sessions.files.get", json!({ "sessionKey": key, "path": path })).await;
        assert_eq!(g["file"]["content"], "hello", "{path}");
    }
    // an absolute path outside the folder, even one sharing its name as a prefix, is refused
    let root = l["root"].as_str().unwrap().to_string();
    for path in [format!("{root}-old/secret.txt"), base.path().join("proj-old/secret.txt").display().to_string()] {
        let g = c.request_raw("sessions.files.get", json!({ "sessionKey": key, "path": path })).await;
        assert_eq!(g["ok"], false, "{path}: {g}");
    }
    let st = c.request("sessions.files.stat", json!({ "sessionKey": key, "files": [{ "path": "a.txt" }, { "path": format!("{root}-old/secret.txt") }, { "path": "nope.txt" }] })).await;
    let status: Vec<&str> = st["files"].as_array().unwrap().iter().filter_map(|f| f["status"].as_str()).collect();
    assert_eq!(status, vec!["file", "missing", "missing"]);
}

fn texts(page: &Value) -> Vec<String> {
    page["messages"].as_array().unwrap().iter().map(|m| m.to_string()).collect()
}

#[tokio::test]
async fn history_pages_by_offset_and_a_lost_boundary_gives_an_empty_page() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let s = c.request("sessions.create", json!({ "label": "Long" })).await;
    let key = s["key"].as_str().unwrap().to_string();
    let sid = session_id_titled(&h.store, "Long").await;
    for i in 0..10 {
        h.store.append_message(&sid, &Message::new(Role::User, vec![ContentPart::text(format!("message number {i:02}"))])).await.unwrap();
    }
    // the copy-transcript loop: offset = how many of the newest messages it already has
    let p1 = c.request("chat.history", json!({ "sessionKey": key, "limit": 4 })).await;
    assert_eq!((p1["messages"].as_array().unwrap().len(), &p1["hasMore"], &p1["nextOffset"]), (4, &json!(true), &json!(4)), "{p1}");
    assert!(texts(&p1)[3].contains("message number 09"));
    let p2 = c.request("chat.history", json!({ "sessionKey": key, "limit": 4, "offset": 4 })).await;
    let t2 = texts(&p2);
    assert_eq!(t2.len(), 4, "{p2}");
    assert!(t2[0].contains("message number 02") && t2[3].contains("message number 05"), "{t2:?}");
    assert_eq!(p2["nextOffset"], 8);
    let p3 = c.request("chat.history", json!({ "sessionKey": key, "limit": 4, "offset": 8 })).await;
    assert_eq!((texts(&p3).len(), &p3["hasMore"]), (2, &json!(false)), "{p3}");

    // an older page from the cursor the first page gave
    let older = c.request("chat.history", json!({ "sessionKey": key, "limit": 4, "cursor": p1["olderCursor"] })).await;
    assert_eq!(texts(&older), t2, "the cursor page is the page before the first one");

    // a boundary that is no longer in the transcript: nothing older, not the newest messages again
    let lost = c.request("chat.history", json!({ "sessionKey": key, "limit": 4, "messageId": "gone" })).await;
    assert_eq!((texts(&lost).len(), &lost["hasMore"]), (0, &json!(false)), "{lost}");
}

#[tokio::test]
async fn deleting_a_chat_removes_and_announces_its_child_chats() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.request("sessions.subscribe", json!({})).await;
    let parent = c.request("sessions.create", json!({ "label": "Parent" })).await;
    let child = c.request("sessions.create", json!({ "label": "Child", "parentSessionKey": parent["key"] })).await;
    let grandchild = c.request("sessions.create", json!({ "label": "Grandchild", "parentSessionKey": child["key"] })).await;
    let gid = session_id_titled(&h.store, "Grandchild").await;
    c.request("sessions.patch", json!({ "key": grandchild["key"], "category": "Work", "unread": true })).await;
    c.events.clear();

    let d = c.request("sessions.delete", json!({ "key": parent["key"] })).await;
    assert_eq!(d["deleted"], true);
    // the reply names the chats that went with it, and promises no archived copy
    let mut gone: Vec<&str> = d["removedChildren"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap()).collect();
    gone.sort();
    assert_eq!(gone, vec!["Child", "Grandchild"], "{d}");
    assert_eq!(d["archived"], json!([]));
    let left: Vec<String> = h.store.list_sessions(None, true).await.unwrap().into_iter().map(|s| s.title).collect();
    assert!(!left.iter().any(|t| ["Parent", "Child", "Grandchild"].contains(&t.as_str())), "the whole tree is gone: {left:?}");
    for k in [&child["key"], &grandchild["key"], &parent["key"]] {
        let ev = c.wait_event(|e| e["event"] == "sessions.changed" && e["payload"]["reason"] == "delete" && e["payload"]["sessionKey"] == *k).await;
        assert!(ev.is_some(), "a delete event for {k}");
    }
    assert!(h.store.kv_get(&format!("oc/cat/{gid}")).await.unwrap().is_none(), "the grandchild's group entry is dropped");
    assert!(h.store.kv_get(&format!("oc/unread/{gid}")).await.unwrap().is_none(), "and its unread mark");
}

#[tokio::test]
async fn a_refused_permission_mode_changes_nothing() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let before = h.store.list_sessions(None, true).await.unwrap().len();
    let r = c.request_raw("sessions.create", json!({ "label": "Half", "permissionMode": "bogus" })).await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(h.store.list_sessions(None, true).await.unwrap().len(), before, "no half-made chat is left behind");

    let s = c.request("sessions.create", json!({ "label": "Kept" })).await;
    let r = c.request_raw("sessions.patch", json!({ "key": s["key"], "label": "Renamed", "pinned": true, "permissionMode": "bogus" })).await;
    assert_eq!(r["ok"], false, "{r}");
    let sid = session_id_titled(&h.store, "Kept").await;
    let m = h.store.get_session(&sid).await.unwrap().unwrap();
    assert_eq!((m.title.as_str(), m.pinned), ("Kept", false), "the rest of the patch is not applied either");
}

#[tokio::test]
async fn search_ignores_accents_like_the_index_does() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.request("sessions.create", json!({ "label": "Şirket notları" })).await;
    let sid = session_id_titled(&h.store, "Şirket notları").await;
    let text = format!("{} bugün Güneş açtı ve hava ısındı", "lorem ipsum ".repeat(20));
    h.store.append_message(&sid, &Message::new(Role::User, vec![ContentPart::text(text)])).await.unwrap();
    let r = c.request("sessions.search", json!({ "query": "gunes" })).await;
    let results = r["results"].as_array().unwrap();
    assert_eq!(results.len(), 1, "{r}");
    assert!(results[0]["snippet"].as_str().unwrap().contains("Güneş açtı"), "{r}");
    // the chat list's title filter too
    let l = c.request("sessions.list", json!({ "search": "sirket" })).await;
    assert_eq!(l["count"], 1, "{l}");
}

#[tokio::test]
async fn files_panel_finds_names_without_accents_and_takes_its_absolute_root_back() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("proj");
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(dir.join("docs").join("Şirket Planı.md"), "x").unwrap();
    std::fs::write(dir.join("other.md"), "x").unwrap();
    let s = c.request("sessions.create", json!({ "label": "Docs", "cwd": dir.display().to_string() })).await;
    let key = s["key"].as_str().unwrap().to_string();

    let r = c.request("sessions.files.list", json!({ "sessionKey": key, "search": "sirket plani" })).await;
    let names: Vec<&str> = r["browser"]["entries"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
    assert_eq!(names, vec!["Şirket Planı.md"], "{r}");
    assert_eq!(r["browser"]["search"], "sirket plani", "the search is echoed as typed");

    // the absolute root (or a folder under it) the panel was given comes back as the same listing
    let root = r["root"].as_str().unwrap().to_string();
    let l = c.request("sessions.files.list", json!({ "sessionKey": key, "path": format!("{root}/docs") })).await;
    assert_eq!(l["browser"]["path"], "docs", "{l}");
    let l = c.request("sessions.files.list", json!({ "sessionKey": key, "path": "/docs" })).await;
    assert_eq!(l["browser"]["path"], "docs", "a leading slash still means under the folder: {l}");

    // stat checks at most the protocol's 64 paths
    let many: Vec<Value> = (0..100).map(|i| json!({ "path": format!("f{i}.md") })).collect();
    let st = c.request("sessions.files.stat", json!({ "sessionKey": key, "files": many })).await;
    assert_eq!(st["files"].as_array().unwrap().len(), 64);
}

#[tokio::test]
async fn a_double_create_with_one_key_makes_one_chat() {
    let h = harness().await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open(&h).await;
    let p = json!({ "label": "idem-race", "idempotencyKey": "k-1" });
    let (ra, rb) = tokio::join!(a.request("sessions.create", p.clone()), b.request("sessions.create", p.clone()));
    assert_eq!(ra["sessionId"], rb["sessionId"], "{ra} / {rb}");
    let all = h.store.list_sessions(None, true).await.unwrap();
    assert_eq!(all.iter().filter(|s| s.title == "idem-race").count(), 1);
}

#[tokio::test]
async fn bad_session_params_are_refused_and_change_nothing() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    // a model nobody knows, a folder that does not exist, a file instead of a folder
    assert_eq!(c.request_raw("sessions.create", json!({ "label": "mx", "model": "x/y" })).await["ok"], false);
    assert_eq!(c.request_raw("sessions.create", json!({ "label": "mx", "model": 42 })).await["ok"], false);
    assert_eq!(c.request_raw("sessions.create", json!({ "label": "mx", "cwd": "/definitely/not/here" })).await["ok"], false);
    let file = std::env::temp_dir().join(format!("pm-srv-chat-{}.txt", std::process::id()));
    std::fs::write(&file, "x").unwrap();
    assert_eq!(c.request_raw("sessions.create", json!({ "label": "mx", "cwd": file.display().to_string() })).await["ok"], false);
    let _ = std::fs::remove_file(&file);
    assert!(h.store.list_sessions(None, true).await.unwrap().iter().all(|s| s.title != "mx"), "no half-made chat");

    // patch: garbage and numbers are refused, the model stays; null goes back to the default
    let s = c.request("sessions.create", json!({ "label": "pm" })).await;
    let key = s["key"].clone();
    let before = s["entry"]["model"].clone();
    for bad in [json!("garbage"), json!(42)] {
        assert_eq!(c.request_raw("sessions.patch", json!({ "key": key, "model": bad })).await["ok"], false, "{bad}");
    }
    let row = c.request("sessions.describe", json!({ "key": key })).await;
    assert_eq!(row["session"]["model"], before);

    // a wrong type never wipes the groups
    c.request("sessions.groups.put", json!({ "names": ["Work", "Home"], "sectionOrder": ["x", "x", "y"] })).await;
    assert_eq!(c.request_raw("sessions.groups.put", json!({ "names": "abc" })).await["ok"], false);
    let g = c.request("sessions.groups.list", json!({})).await;
    assert_eq!(g["groups"].as_array().unwrap().len(), 2, "{g}");
    assert_eq!(g["sectionOrder"], json!(["x", "y"]));

    // labels are one clean, capped line
    let r = c.request("sessions.create", json!({ "label": format!("\u{202E}gnp.exe\u{202C}\0{}", "a".repeat(5000)) })).await;
    let label = r["entry"]["label"].as_str().or(r["entry"]["displayName"].as_str()).unwrap_or_default().to_string();
    assert!(label.starts_with("gnp.exe") && label.chars().count() <= 200, "{label}");
}

#[tokio::test]
async fn a_stopped_answer_comes_back_stopped_and_a_fallback_names_both_models() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let s = c.request("sessions.create", json!({ "label": "Stopped" })).await;
    let key = s["key"].as_str().unwrap().to_string();
    let sid = session_id_titled(&h.store, "Stopped").await;
    h.store.append_message(&sid, &Message::user_text("write a long story")).await.unwrap();
    let mut half = Message::assistant_text("Once upon a");
    half.model = Some("b/y".parse().unwrap());
    h.store.append_message(&sid, &half).await.unwrap();
    pm_engine::msgmeta::mark_stopped(&*h.store, &sid, &half.id).await;
    pm_engine::msgmeta::put(&*h.store, &sid, &half.id, pm_engine::msgmeta::ROUTE, json!({ "from": "a/x", "to": "b/y", "reasonCode": "rate_limit" })).await;
    let done = Message::assistant_text("The end.");
    h.store.append_message(&sid, &done).await.unwrap();

    let p = c.request("chat.history", json!({ "sessionKey": key })).await;
    let msgs = p["messages"].as_array().unwrap();
    let stopped = msgs.iter().find(|m| m["__openclaw"]["id"] == half.id.as_str()).unwrap();
    assert_eq!(stopped["stopReason"], "aborted", "{stopped}");
    assert_eq!(stopped["openclawAbort"]["aborted"], true);
    assert_eq!(stopped["polymindRoute"]["requested"], "a/x");
    assert_eq!(stopped["polymindRoute"]["answered"], "b/y");
    assert_eq!(stopped["polymindRoute"]["reasonCode"], "rate_limit");
    let fin = msgs.iter().find(|m| m["__openclaw"]["id"] == done.id.as_str()).unwrap();
    assert_eq!(fin["stopReason"], "stop");
    assert!(fin.get("polymindRoute").is_none());

    // deleting the chat drops its facts too
    c.request("sessions.delete", json!({ "key": key })).await;
    assert!(pm_engine::msgmeta::load_session(&*h.store, &sid).await.is_empty());
}

/// Wait until the session has no active run and nothing queued (bounded).
async fn wait_idle(c: &mut Client, key: &str) {
    for _ in 0..200 {
        let d = c.request("sessions.describe", json!({ "key": key })).await;
        if d["session"]["hasActiveRun"] != true {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let d = c.request("sessions.describe", json!({ "key": key })).await;
            if d["session"]["hasActiveRun"] != true {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the session never became idle");
}

#[tokio::test]
async fn quick_sends_run_one_after_another_and_one_key_makes_one_run() {
    let h = harness().await;
    let mut clients = Vec::new();
    for _ in 0..5 {
        clients.push(Client::open(&h).await);
    }
    let s = clients[0].request("sessions.create", json!({ "label": "Burst" })).await;
    let key = s["key"].as_str().unwrap().to_string();
    let sid = session_id_titled(&h.store, "Burst").await;

    // five windows send at the same moment: one run starts, the rest wait their turn
    let futs = clients.iter_mut().enumerate().map(|(i, c)| {
        let key = key.clone();
        async move { c.request("chat.send", json!({ "sessionKey": key, "message": format!("message {i}"), "idempotencyKey": format!("burst-{i}") })).await }
    });
    let replies = futures::future::join_all(futs).await;
    assert!(replies.iter().all(|r| r["status"] == "started"), "{replies:?}");
    // On a slow machine the session looks idle for a moment between two queued runs, so wait for the transcript too.
    for _ in 0..100 {
        wait_idle(&mut clients[0], &key).await;
        if h.store.list_messages(&sid).await.unwrap().len() >= 10 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let roles: Vec<Role> = h.store.list_messages(&sid).await.unwrap().iter().map(|m| m.role).collect();
    assert_eq!(roles.len(), 10, "five questions, five answers: {roles:?}");
    for pair in roles.chunks(2) {
        assert_eq!(pair, [Role::User, Role::Assistant], "no two runs at once mixed the transcript: {roles:?}");
    }

    // the same key sent twice at once makes one run
    let p = json!({ "sessionKey": key, "message": "once", "idempotencyKey": "same-key" });
    let (a, b) = clients.split_at_mut(1);
    let (ra, rb) = tokio::join!(a[0].request("chat.send", p.clone()), b[0].request("chat.send", p.clone()));
    let statuses = [ra["status"].as_str().unwrap().to_string(), rb["status"].as_str().unwrap().to_string()];
    assert!(statuses.contains(&"started".to_string()), "{statuses:?}");
    wait_idle(&mut clients[0], &key).await;
    let users = h.store.list_messages(&sid).await.unwrap().iter().filter(|m| m.role == Role::User && m.text() == "once").count();
    assert_eq!(users, 1, "one message for one key");
    // and again after it finished: still nothing new
    let again = clients[0].request("chat.send", p).await;
    assert_eq!(again["status"], "ok", "{again}");
}

#[tokio::test]
async fn too_many_or_too_big_attachments_are_refused_with_a_code() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let s = c.request("sessions.create", json!({ "label": "Files" })).await;
    let att = json!({ "mimeType": "text/plain", "fileName": "a.txt", "content": "aGk=" });
    let many: Vec<Value> = (0..12).map(|_| att.clone()).collect();
    let r = c.request_raw("chat.send", json!({ "sessionKey": s["key"], "message": "x", "idempotencyKey": "f1", "attachments": many })).await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["details"]["code"], "attachment_too_many", "{r}");
    let sid = session_id_titled(&h.store, "Files").await;
    assert!(h.store.list_messages(&sid).await.unwrap().is_empty(), "nothing was sent");
}

/// S1-34: a message typed after a failed run is never dropped: a new send starts a run, and so does the same message
/// sent again with the key of the failed one.
#[tokio::test]
async fn a_send_after_a_failed_run_is_not_dropped() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let s = c.request("sessions.create", json!({ "label": "AfterError" })).await;
    let key = s["key"].as_str().unwrap().to_string();
    let sid = session_id_titled(&h.store, "AfterError").await;

    let r = c.request("chat.send", json!({ "sessionKey": key, "message": "please fail", "idempotencyKey": "k-fail" })).await;
    assert_eq!(r["status"], "started", "{r}");
    let err = c.wait_event(|e| e["event"] == "chat" && e["payload"]["runId"] == "k-fail" && e["payload"]["state"] == "error").await;
    assert!(err.is_some(), "the failure is visible");
    wait_idle(&mut c, &key).await;

    // the next message starts a run and gets an answer
    let r = c.request("chat.send", json!({ "sessionKey": key, "message": "next one", "idempotencyKey": "k-next" })).await;
    assert_eq!(r["status"], "started", "{r}");
    let fin = c.wait_event(|e| e["event"] == "chat" && e["payload"]["runId"] == "k-next" && e["payload"]["state"] == "final").await;
    assert!(fin.is_some(), "the message after the error got a run");

    // the failed message sent again with its old key runs again instead of being answered "ok" and lost
    let r = c.request("chat.send", json!({ "sessionKey": key, "message": "please fail again", "idempotencyKey": "k-fail" })).await;
    assert_eq!(r["status"], "started", "a retry with the failed key must start a run: {r}");
    wait_idle(&mut c, &key).await;
    let users: Vec<String> = h.store.list_messages(&sid).await.unwrap().iter().filter(|m| m.role == Role::User).map(|m| m.text()).collect();
    assert_eq!(users, vec!["please fail", "next one", "please fail again"], "no typed text is lost");
}

// ------------------------------------------------------------------ S1-35: Auto run with two fallbacks

/// `pa` is rate limited, `pb` has a server error, `pc` answers.
struct ScriptedProvider {
    cfg: ProviderConfig,
}

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, _req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        match self.cfg.id.as_str() {
            "pa" => Err(ProviderError::RateLimited { retry_after_ms: None, message: "slow down".into() }),
            "pb" => Err(ProviderError::Server { status: 503, message: "overloaded".into() }),
            _ => {
                let events: Vec<Result<StreamEvent, ProviderError>> =
                    vec![Ok(StreamEvent::TextDelta { text: "hello from pc".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })];
                Ok(Box::pin(futures::stream::iter(events)))
            }
        }
    }
}

struct ScriptedFactory;
impl ProviderFactory for ScriptedFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(ScriptedProvider { cfg: cfg.clone() })
    }
}

/// Three free providers with one tool-capable model each, built from the shape of a catalog entry.
fn three_provider_catalog() -> String {
    let all: Vec<Value> = serde_json::from_str(Router::builtin_catalog()).unwrap();
    let tpl = all.iter().find(|c| c["id"] == "groq").unwrap().clone();
    let out: Vec<Value> = ["pa", "pb", "pc"]
        .iter()
        .map(|id| {
            let mut c = tpl.clone();
            c["id"] = json!(id);
            c["displayName"] = json!(id.to_uppercase());
            c["apiKeyEnv"] = json!(format!("PM_TEST_{}_KEY", id.to_uppercase()));
            c["baseUrl"] = json!("http://127.0.0.1:9/v1");
            c.as_object_mut().unwrap().remove("freeTier");
            let mut m = c["defaultModels"][0].clone();
            m["id"] = json!("m");
            m["provider"] = json!(id);
            m["displayName"] = json!(format!("{id} m"));
            c["defaultModels"] = json!([m]);
            c
        })
        .collect();
    serde_json::to_string(&out).unwrap()
}

#[tokio::test]
async fn an_auto_run_with_two_fallbacks_names_the_answering_model_and_each_reason() {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(ScriptedFactory), &three_provider_catalog()).await.unwrap();
    for p in ["pa", "pb", "pc"] {
        router.add_key(p, "k", "test-key-0001").await.unwrap();
    }
    router.set_event_sink(hub.event_sink());
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let order: Vec<String> = ["pa", "pb", "pc"].iter().map(|s| s.to_string()).collect();
    let cfg = EngineConfig {
        default_target: RouteTarget::Auto { tags: vec!["free".into()] },
        routing: RoutingPrefs { order: order.clone(), only: order, ..Default::default() },
        checkpoints_enabled: false,
        ..Default::default()
    };
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
        cfg,
    );
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    let h = Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, store };

    let mut c = Client::open(&h).await;
    let s = c.request("sessions.create", json!({ "label": "Auto" })).await;
    let key = s["key"].as_str().unwrap().to_string();
    let r = c.request("chat.send", json!({ "sessionKey": key, "message": "hi", "idempotencyKey": "auto-1" })).await;
    assert_eq!(r["status"], "started", "{r}");
    let fin = c
        .wait_event(|e| e["event"] == "chat" && e["payload"]["runId"] == "auto-1" && matches!(e["payload"]["state"].as_str(), Some("final" | "error")))
        .await
        .expect("the run ends");
    assert_eq!(fin["payload"]["state"], "final", "{fin}");
    let route = &fin["payload"]["message"]["polymindRoute"];
    assert_eq!(route["answered"], "pc/m", "{fin}");
    assert_eq!(route["requested"], "pa/m", "{route}");
    assert_eq!(route["fallbacks"], 2, "{route}");
    assert_eq!(route["summary"], "Answered by pc/m after 2 fallbacks", "{route}");
    let codes: Vec<&str> = route["hops"].as_array().unwrap().iter().map(|h| h["reasonCode"].as_str().unwrap()).collect();
    assert_eq!(codes, vec!["rate_limit", "server_error"], "{route}");

    // the same note comes back with the history
    let p = c.request("chat.history", json!({ "sessionKey": key })).await;
    let last = p["messages"].as_array().unwrap().iter().rev().find(|m| m["role"] == "assistant").unwrap().clone();
    assert_eq!(last["polymindRoute"]["fallbacks"], 2, "{last}");
    assert_eq!(last["polymindRoute"]["hops"][1]["from"], "pb/m", "{last}");
}

/// S2-73: a Stop without a run id (what the phone sends) stops the run but keeps the messages queued behind it.
#[tokio::test]
async fn a_stop_without_a_run_id_keeps_queued_messages() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let s = c.request("sessions.create", json!({ "label": "QueueStop" })).await;
    let key = s["key"].as_str().unwrap().to_string();
    let sid = session_id_titled(&h.store, "QueueStop").await;
    let r = c.request("chat.send", json!({ "sessionKey": key, "message": "take your time", "idempotencyKey": "q-slow" })).await;
    assert_eq!(r["status"], "started");
    let r = c.request("chat.send", json!({ "sessionKey": key, "message": "queued after", "idempotencyKey": "q-next" })).await;
    assert_eq!(r["status"], "started");
    let a = c.request("chat.abort", json!({ "sessionKey": key })).await;
    assert_eq!(a["aborted"], true, "{a}");
    let fin = c.wait_event(|e| e["event"] == "chat" && e["payload"]["runId"] == "q-next" && e["payload"]["state"] == "final").await;
    assert!(fin.is_some(), "the queued message ran after the stop");
    wait_idle(&mut c, &key).await;
    let users: Vec<String> = h.store.list_messages(&sid).await.unwrap().iter().filter(|m| m.role == Role::User).map(|m| m.text()).collect();
    assert_eq!(users, vec!["take your time", "queued after"]);
}

/// S2-31: the Main session cannot be archived.
#[tokio::test]
async fn the_main_session_cannot_be_archived() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let list = c.request("sessions.list", json!({})).await;
    let main = list["sessions"].as_array().unwrap().iter().find(|s| s["isMain"] == true).cloned().expect("a Main session");
    let r = c.request_raw("sessions.patch", json!({ "key": main["key"], "archived": true, "label": "Renamed" })).await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["details"]["code"], "main_session_protected", "{r}");
    let list = c.request("sessions.list", json!({})).await;
    let again = list["sessions"].as_array().unwrap().iter().find(|s| s["isMain"] == true).cloned().unwrap();
    assert_eq!(again["archived"], false);
    assert_ne!(again["label"], "Renamed", "nothing of the refused patch was applied");
    // un-archiving (a no-op) and other edits still work
    c.request("sessions.patch", json!({ "key": main["key"], "archived": false, "pinned": true })).await;
}

// ------------------------------------------------------------------ qa7-chat-sessions

async fn new_chat(c: &mut Client, label: &str) -> String {
    c.request("sessions.create", json!({ "label": label })).await["key"].as_str().unwrap().to_string()
}

async fn chat_end(c: &mut Client, run: &str) -> Value {
    c.wait_event(|e| e["event"] == "chat" && e["payload"]["runId"] == run && matches!(e["payload"]["state"].as_str(), Some("final" | "error" | "aborted"))).await.unwrap_or_else(|| panic!("run {run} never ended"))
}

async fn user_texts(h: &Harness, sid: &str) -> Vec<String> {
    h.store.list_messages(sid).await.unwrap().iter().filter(|m| m.role == Role::User).map(|m| m.text()).collect()
}

/// qa7 chat 1 and 6: a command's answer appears in its own chat only, in the language of each window.
#[tokio::test]
async fn a_command_answer_stays_in_its_chat_and_follows_each_window_language() {
    let h = harness().await;
    let mut tr = Client::open_in(&h, "tr").await;
    let mut en = Client::open(&h).await; // connected last
    let busy = new_chat(&mut en, "Busy").await;
    let quiet = new_chat(&mut en, "Quiet").await;
    en.request("chat.send", json!({ "sessionKey": busy, "message": "take your time", "idempotencyKey": "busy" })).await;
    tr.request("chat.send", json!({ "sessionKey": quiet, "message": "/nosuch", "idempotencyKey": "cmd" })).await;
    let note = |e: &Value| e["event"] == "chat" && e["payload"]["message"]["__polymindNote"] == true;
    let (a, b) = (en.wait_event(note).await.expect("EN answer"), tr.wait_event(note).await.expect("TR answer"));
    assert_eq!((&a["payload"]["sessionKey"], &b["payload"]["sessionKey"]), (&json!(quiet), &json!(quiet)));
    assert!(a.to_string().contains("Unknown command /nosuch"), "{a}");
    assert!(b.to_string().contains("/nosuch") && !b.to_string().contains("Unknown command"), "{b}");
    let end = chat_end(&mut en, "busy").await;
    assert!(!end.to_string().contains("nosuch"), "{end}");
    assert!(!en.events.iter().chain(&tr.events).any(|e| e["payload"]["sessionKey"] == busy.as_str() && e.to_string().contains("nosuch")), "nothing in the busy chat");
}

/// qa7 chat 2 and 3: deleting or clearing a chat stops its reply first.
#[tokio::test]
async fn delete_and_reset_during_a_reply_stop_it_cleanly() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let gone = new_chat(&mut c, "Gone").await;
    c.request("chat.send", json!({ "sessionKey": gone, "message": "take your time", "idempotencyKey": "g" })).await;
    c.request("sessions.delete", json!({ "key": gone })).await;
    let end = chat_end(&mut c, "g").await;
    assert_eq!(end["payload"]["state"], "aborted", "{end}");
    assert!(!c.events.iter().any(|e| e.to_string().contains("FOREIGN KEY")));

    let cleared = new_chat(&mut c, "Cleared").await;
    let sid = session_id_titled(&h.store, "Cleared").await;
    c.request("chat.send", json!({ "sessionKey": cleared, "message": "take your time", "idempotencyKey": "r" })).await;
    c.request("sessions.reset", json!({ "key": cleared })).await;
    assert_eq!(chat_end(&mut c, "r").await["payload"]["state"], "aborted");
    wait_idle(&mut c, &cleared).await;
    assert!(h.store.list_messages(&sid).await.unwrap().is_empty(), "the cleared chat stays empty");
}

/// qa7 chat 4 and 5: frames of one window about one chat take effect in the order they were sent.
#[tokio::test]
async fn a_window_can_send_ahead_and_keeps_its_order() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let key = new_chat(&mut c, "Ahead").await;
    let sid = session_id_titled(&h.store, "Ahead").await;
    // Stop sent together with the message it stops
    c.post("chat.send", json!({ "sessionKey": key, "message": "take your time", "idempotencyKey": "s" })).await;
    let stop = c.request("chat.abort", json!({ "sessionKey": key, "runId": "s" })).await;
    assert_eq!((&stop["aborted"], &stop["runIds"]), (&json!(true), &json!(["s"])), "{stop}");
    assert_eq!(chat_end(&mut c, "s").await["payload"]["state"], "aborted");

    for i in 0..8 {
        c.post("chat.send", json!({ "sessionKey": key, "message": format!("m{i}"), "idempotencyKey": format!("o{i}") })).await;
    }
    chat_end(&mut c, "o7").await;
    let sent: Vec<String> = user_texts(&h, &sid).await.into_iter().filter(|t| t.starts_with('m')).collect();
    assert_eq!(sent, (0..8).map(|i| format!("m{i}")).collect::<Vec<_>>());
}

/// qa7 chat 7: `/stop` typed while a reply is running stops it instead of waiting for its end.
#[tokio::test]
async fn a_typed_stop_stops_the_running_reply() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let key = new_chat(&mut c, "TypedStop").await;
    c.request("chat.send", json!({ "sessionKey": key, "message": "take your time", "idempotencyKey": "slow" })).await;
    c.request("chat.send", json!({ "sessionKey": key, "message": "/stop", "idempotencyKey": "stop" })).await;
    assert_eq!(chat_end(&mut c, "slow").await["payload"]["state"], "aborted");
    chat_end(&mut c, "stop").await;
}

/// qa7 chat 8, 9, 15 and 16.
#[tokio::test]
async fn main_stays_errors_keep_their_code_and_archived_chats_are_searchable() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let list = c.request("sessions.list", json!({})).await;
    let main = list["sessions"].as_array().unwrap().iter().find(|s| s["isMain"] == true).cloned().expect("a Main session");
    let r = c.request_raw("sessions.delete", json!({ "key": main["key"] })).await;
    assert_eq!(r["error"]["details"]["code"], "main_session_not_deletable", "{r}");

    let bad = json!({ "label": "Bad file", "message": "x", "attachments": [{ "mimeType": "text/plain", "fileName": "a.txt", "content": "***" }] });
    let r = c.request("sessions.create", bad).await;
    assert!(r["runError"]["details"]["code"].is_string(), "{r}");

    let r = c.request_raw("sessions.create", json!({ "label": "F", "fork": true })).await;
    assert_eq!(r["error"]["details"]["code"], "fork_needs_parent", "{r}");

    let old = new_chat(&mut c, "Old").await;
    let sid = session_id_titled(&h.store, "Old").await;
    h.store.append_message(&sid, &Message::user_text("pineapple notes")).await.unwrap();
    c.request("sessions.patch", json!({ "key": old, "archived": true })).await;
    let found = |v: Value| v["results"].as_array().unwrap().len();
    assert_eq!(found(c.request("sessions.search", json!({ "query": "pineapple" })).await), 0);
    assert_eq!(found(c.request("sessions.search", json!({ "query": "pineapple", "archived": true })).await), 1);
}

/// qa7 chat 12, 17 and 18.
#[tokio::test]
async fn a_dropped_queued_message_is_announced_and_a_key_belongs_to_one_chat() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let (a, b) = (new_chat(&mut c, "A").await, new_chat(&mut c, "B").await);
    c.request("chat.send", json!({ "sessionKey": a, "message": "take your time", "idempotencyKey": "same" })).await;
    let r = c.request("chat.send", json!({ "sessionKey": b, "message": "in b", "idempotencyKey": "same" })).await;
    assert_eq!(r["status"], "started", "{r}");
    c.request("chat.send", json!({ "sessionKey": a, "message": "waiting", "idempotencyKey": "wait" })).await;
    let stop = c.request("chat.abort", json!({ "sessionKey": a, "runId": "wait" })).await;
    assert_eq!(stop["aborted"], true, "{stop}");
    assert_eq!(chat_end(&mut c, "wait").await["payload"]["state"], "aborted");
    wait_idle(&mut c, &a).await;
    wait_idle(&mut c, &b).await;
    let (sa, sb) = (session_id_titled(&h.store, "A").await, session_id_titled(&h.store, "B").await);
    assert_eq!((user_texts(&h, &sa).await, user_texts(&h, &sb).await), (vec!["take your time".to_string()], vec!["in b".to_string()]));
}

/// qa9 A 3: two windows that change one chat at the same moment both keep their change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changes_from_two_windows_at_once_are_both_kept() {
    let h = harness().await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open_in(&h, "tr").await;
    let key = new_chat(&mut a, "Shared").await;
    let sid = session_id_titled(&h.store, "Shared").await;
    for i in 0..25 {
        let (name, pin) = (format!("name {i}"), i % 2 == 0);
        let ra = a.post("sessions.patch", json!({ "key": key, "label": name })).await;
        let rb = b.post("sessions.patch", json!({ "key": key, "pinned": pin })).await;
        assert_eq!((&a.answer(&ra).await["ok"], &b.answer(&rb).await["ok"]), (&json!(true), &json!(true)));
        let s = h.store.get_session(&sid).await.unwrap().unwrap();
        assert_eq!((s.title, s.pinned), (name, pin), "round {i}");

        let name = format!("after reset {i}");
        let ra = a.post("sessions.reset", json!({ "key": key })).await;
        let rb = b.post("sessions.patch", json!({ "key": key, "label": name })).await;
        assert_eq!((&a.answer(&ra).await["ok"], &b.answer(&rb).await["ok"]), (&json!(true), &json!(true)));
        assert_eq!(h.store.get_session(&sid).await.unwrap().unwrap().title, name, "round {i}");
    }
}

/// qa9 A 2 and 6: once a delete answered, nothing the other window sends brings the chat back, and what it sends too
/// late is refused with the code of a chat that is gone, without the internal id.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_chat_stays_deleted_whatever_the_other_window_sends() {
    let h = harness().await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open(&h).await;
    for i in 0..8 {
        let label = format!("Gone {i}");
        let key = new_chat(&mut a, &label).await;
        let sid = session_id_titled(&h.store, &label).await;
        a.request("chat.send", json!({ "sessionKey": key, "message": "take your time", "idempotencyKey": format!("g{i}") })).await;
        let del = a.post("sessions.delete", json!({ "key": key })).await;
        let mut sent = Vec::new();
        for n in 0..5 {
            sent.push(b.post("sessions.patch", json!({ "key": key, "label": format!("back {n}") })).await);
            sent.push(b.post("chat.send", json!({ "sessionKey": key, "message": "hi", "idempotencyKey": format!("late{i}-{n}") })).await);
            sent.push(b.post("sessions.create", json!({ "parentSessionKey": key, "fork": true })).await);
        }
        assert_eq!(a.answer(&del).await["payload"]["deleted"], true);
        for id in sent {
            let r = b.answer(&id).await;
            assert!(r["ok"] == true || r["error"]["details"]["code"] == "session_not_found", "{r}");
            assert!(r["ok"] == true || !r["error"]["message"].as_str().unwrap().contains(&sid), "{r}");
        }
        assert!(h.store.get_session(&sid).await.unwrap().is_none(), "round {i}");
    }
    let left: Vec<String> = h.store.list_sessions(None, true).await.unwrap().into_iter().map(|s| s.title).filter(|t| t.contains("Gone") || t.contains("back")).collect();
    assert!(left.is_empty(), "{left:?}");
}

/// qa11 A 5: a fork or a sub-chat made while its parent is being deleted is either refused, or its end is announced
/// after its start and named in the answer. It never just disappears.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_made_under_a_chat_being_deleted_does_not_vanish_unseen() {
    let h = harness().await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open(&h).await;
    b.request("sessions.subscribe", json!({})).await;
    for i in 0..10 {
        let label = format!("Parent {i}");
        let key = new_chat(&mut a, &label).await;
        let sid = session_id_titled(&h.store, &label).await;
        let q = Message::user_text("q");
        let answer = Message::assistant_text("a");
        for m in [&q, &answer] {
            h.store.append_message(&sid, m).await.unwrap();
        }
        a.request("chat.send", json!({ "sessionKey": key, "message": "take your time", "idempotencyKey": format!("p{i}") })).await;
        let del = a.post("sessions.delete", json!({ "key": key })).await;
        let made = [
            b.post("sessions.create", json!({ "parentSessionKey": key, "fork": true })).await,
            b.post("sessions.create", json!({ "parentSessionKey": key, "label": "sub" })).await,
            b.post("sessions.fork", json!({ "sessionKey": key, "entryId": answer.id })).await,
            b.post("sessions.fork", json!({ "sessionKey": key, "entryId": q.id })).await,
        ];
        let deleted = a.answer(&del).await["payload"].clone();
        assert_eq!(deleted["deleted"], true);
        for id in made {
            let r = b.answer(&id).await;
            if r["ok"] != true {
                assert_eq!(r["error"]["details"]["code"], "session_not_found", "round {i}: {r}");
                continue;
            }
            let child = r["payload"].get("key").or_else(|| r["payload"].get("sessionKey")).unwrap().clone();
            assert!(deleted["removedChildren"].as_array().unwrap().iter().any(|k| k["key"] == child), "round {i}: {child} in {deleted}");
            // a window that saw the chat appear also sees it go, in that order
            for reason in ["created", "delete"] {
                let ours = |e: &Value| e["event"] == "sessions.changed" && e["payload"]["sessionKey"] == child && matches!(e["payload"]["reason"].as_str(), Some("created" | "delete"));
                let e = b.wait_event(ours).await.unwrap_or_else(|| panic!("round {i}: no {reason} event for {child}"));
                assert_eq!(e["payload"]["reason"], reason, "round {i}: {child}");
            }
        }
        assert!(h.store.child_sessions(&sid).await.unwrap().is_empty() && h.store.get_session(&sid).await.unwrap().is_none(), "round {i}");
    }
}

/// qa9 A 4: forks made at the same moment get their own numbers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn forks_made_at_once_get_distinct_names() {
    let h = harness().await;
    let mut a = Client::open(&h).await;
    let mut b = Client::open(&h).await;
    let key = new_chat(&mut a, "Family").await;
    let sid = session_id_titled(&h.store, "Family").await;
    h.store.append_message(&sid, &Message::user_text("q")).await.unwrap();
    let mut ids = Vec::new();
    for _ in 0..4 {
        let p = json!({ "parentSessionKey": key, "fork": true });
        ids.push((a.post("sessions.create", p.clone()).await, b.post("sessions.create", p).await));
    }
    for (x, y) in ids {
        assert_eq!((&a.answer(&x).await["ok"], &b.answer(&y).await["ok"]), (&json!(true), &json!(true)));
    }
    let mut names: Vec<String> = h.store.child_sessions(&sid).await.unwrap().into_iter().map(|s| s.title).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 8, "{names:?}");
}

/// qa9 A 5: a file sent along does not make `/stop` wait behind the reply.
#[tokio::test]
async fn a_typed_stop_with_a_file_stops_the_reply() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let key = new_chat(&mut c, "StopFile").await;
    c.request("chat.send", json!({ "sessionKey": key, "message": "take your time", "idempotencyKey": "slow" })).await;
    let file = json!([{ "mimeType": "text/plain", "fileName": "a.txt", "content": "aGk=" }]);
    c.request("chat.send", json!({ "sessionKey": key, "message": "/stop", "attachments": file, "idempotencyKey": "stop" })).await;
    assert_eq!(chat_end(&mut c, "slow").await["payload"]["state"], "aborted");
    chat_end(&mut c, "stop").await;
}

async fn ask(c: &mut Client, key: &str, text: &str, run: &str) {
    c.request("chat.send", json!({ "sessionKey": key, "message": text, "idempotencyKey": run })).await;
    chat_end(c, run).await;
    wait_idle(c, key).await;
}

/// S2-29: Retry on an older message answers it in place. Nothing is added at the end, and what follows is removed only
/// after the user agreed to exactly that.
#[tokio::test]
async fn retry_on_an_older_message_answers_it_in_place() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let key = new_chat(&mut c, "Retry").await;
    let sid = session_id_titled(&h.store, "Retry").await;
    for (n, text) in ["one", "two", "three"].iter().enumerate() {
        ask(&mut c, &key, text, &format!("k{n}")).await;
    }
    let before = h.store.list_messages(&sid).await.unwrap();
    assert_eq!(before.len(), 6);
    let two = before[2].id.clone();
    pm_engine::msgmeta::mark_unanswered(&*h.store, &sid, &two).await;
    h.store.kv_set(&format!("engine:summary:{sid}"), &json!({ "summary": "all of it", "uptoMessageId": before[3].id })).await.unwrap();

    // not without asking: the refusal says how many messages would go, and nothing changed
    let retry = |run: &str, removes: Option<u64>| json!({ "sessionKey": key, "message": "", "idempotencyKey": run, "retryMessageId": two, "retryRemoves": removes });
    let r = c.request_raw("chat.send", retry("r0", None)).await;
    assert_eq!((&r["error"]["details"]["code"], &r["error"]["details"]["removes"]), (&json!("retry_removes_messages"), &json!(3)), "{r}");
    // an outdated number (something arrived since the user was asked) is refused as well
    assert_eq!(c.request_raw("chat.send", retry("r1", Some(2))).await["error"]["details"]["code"], "retry_removes_messages");
    assert_eq!(h.store.list_messages(&sid).await.unwrap().len(), 6);

    let r = c.request("chat.send", retry("r2", Some(3))).await;
    assert_eq!(r["status"], "started", "{r}");
    let run = r["runId"].as_str().unwrap().to_string();
    assert_eq!(chat_end(&mut c, &run).await["payload"]["state"], "final");
    let changed = c.wait_event(|e| e["event"] == "sessions.changed" && e["payload"]["reason"] == "rewind").await;
    assert!(changed.is_some(), "other windows reload the chat");
    wait_idle(&mut c, &key).await;

    let after = h.store.list_messages(&sid).await.unwrap();
    assert_eq!(user_texts(&h, &sid).await, ["one", "two"], "no copy at the end");
    assert_eq!(after.len(), 4);
    assert_eq!(after[2].id, two, "the message itself stays");
    assert!(before.iter().all(|m| m.id != after[3].id), "the answer is a new one");
    let hist = c.request("chat.history", json!({ "sessionKey": key })).await;
    assert!(!hist.to_string().contains("polymindUnanswered"), "the question has an answer now: {hist}");
    assert!(h.store.kv_get(&format!("engine:summary:{sid}")).await.unwrap().is_none(), "a summary of removed messages is dropped");
}

/// S2-29: a message without anything after it needs no question; what cannot be answered in place says why.
#[tokio::test]
async fn retry_in_place_is_refused_with_a_code_when_it_cannot_be_done() {
    let h = harness().await;
    let mut c = Client::open_in(&h, "tr").await;
    let key = new_chat(&mut c, "Codes").await;
    let sid = session_id_titled(&h.store, "Codes").await;
    let (last, picked) = (Message::user_text("unanswered"), Message::user_text("@groq hello"));
    h.store.append_message(&sid, &picked).await.unwrap();
    h.store.append_message(&sid, &last).await.unwrap();
    let retry = |id: &str, run: &str| json!({ "sessionKey": key, "message": "", "idempotencyKey": run, "retryMessageId": id });

    let r = c.request_raw("chat.send", retry("nope", "a")).await;
    assert_eq!((&r["error"]["details"]["code"], &r["error"]["message"]), (&json!("retry_message_gone"), &json!("Bu mesaj artık sohbette yok.")));
    // a message to a chosen model is answered in place too (S2-29)
    let r = c.request_raw("chat.send", retry(&picked.id, "b")).await;
    assert_eq!((&r["error"]["details"]["code"], &r["error"]["details"]["removes"]), (&json!("retry_removes_messages"), &json!(1)), "{r}");

    let r = c.request("chat.send", retry(&last.id, "c")).await;
    chat_end(&mut c, r["runId"].as_str().unwrap()).await;
    wait_idle(&mut c, &key).await;
    assert_eq!(user_texts(&h, &sid).await, ["@groq hello", "unanswered"]);
    let mut again = retry(&picked.id, "c2");
    again["retryRemoves"] = json!(2);
    let r = c.request("chat.send", again).await;
    chat_end(&mut c, r["runId"].as_str().unwrap()).await;
    wait_idle(&mut c, &key).await;
    let left = h.store.list_messages(&sid).await.unwrap();
    assert_eq!((left.len(), &left[0].id, left[1].role), (2, &picked.id, Role::Assistant), "answered where it stands");

    c.request("chat.send", json!({ "sessionKey": key, "message": "take your time", "idempotencyKey": "busy" })).await;
    let r = c.request_raw("chat.send", retry(&last.id, "d")).await;
    assert_eq!(r["error"]["details"]["code"], "session_active", "{r}");
}

/// S2-174: a queued message that cannot start is reported to each window in its own language, with a stable code.
#[tokio::test]
async fn a_queued_message_that_cannot_start_is_reported_in_each_windows_language() {
    let h = harness().await;
    let mut tr = Client::open_in(&h, "tr").await;
    let mut en = Client::open(&h).await; // connected last
    let key = new_chat(&mut en, "Vanishes").await;
    let sid = session_id_titled(&h.store, "Vanishes").await;
    en.request("chat.send", json!({ "sessionKey": key, "message": "take your time", "idempotencyKey": "first" })).await;
    en.request("chat.send", json!({ "sessionKey": key, "message": "waiting", "idempotencyKey": "later" })).await;
    // the chat goes away under the queue (not through the server, which would drop the queue first)
    h.store.delete_session(&sid).await.unwrap();
    let (a, b) = (chat_end(&mut en, "later").await, chat_end(&mut tr, "later").await);
    for e in [&a, &b] {
        assert_eq!((&e["payload"]["state"], &e["payload"]["errorCode"]), (&json!("error"), &json!("session_not_found")), "{e}");
    }
    assert!(a["payload"]["errorMessage"].as_str().unwrap().starts_with("This chat no longer exists"), "{a}");
    assert!(b["payload"]["errorMessage"].as_str().unwrap().starts_with("Bu sohbet artık yok"), "{b}");
}
