//! Automations and channels: the folder of a run, folders that are too broad, and saves that meet the delete of their
//! provider (S2-236, S2-252, S2-294, S2-295). No network, no model, no program.

use std::collections::VecDeque;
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

struct FakeProvider {
    cfg: ProviderConfig,
    key: Option<String>,
}

#[async_trait::async_trait]
impl Provider for FakeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        if self.key.as_deref().is_some_and(|k| k.starts_with("bad")) {
            return Err(ProviderError::Auth { message: "invalid api key".into() });
        }
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, _req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        Ok(Box::pin(futures::stream::iter(vec![Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })])))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone(), key })
    }
}

/// Stands in for the engine: makes a session with one answer, like a real headless run.
struct FakeRunner {
    store: Arc<SqliteStore>,
}

#[async_trait::async_trait]
impl pm_gateway::HeadlessRunner for FakeRunner {
    async fn run(&self, prompt: &str, target: Option<RouteTarget>, _agent: Option<&str>, cwd: Option<std::path::PathBuf>, session_id: Option<String>) -> PmResult<(String, String)> {
        let id = session_id.unwrap_or_else(new_id);
        let now = now_ms();
        let mut meta = match self.store.get_session(&id).await? {
            Some(m) => m,
            None => SessionMeta {
                id: id.clone(), project_id: None, parent_id: None, parent_message_id: None, title: prompt.chars().take(40).collect(), kind: SessionKind::Chat, cwd,
                target: target.unwrap_or(RouteTarget::Auto { tags: vec!["free".into()] }), plan_target: None, compare_models: vec![], agent_profile_id: None, mode: Default::default(),
                routing: Default::default(), auto_approve: None, created_at: now, updated_at: now, archived: false, pinned: false, cost_usd: 0.0, total_tokens: 0,
            },
        };
        meta.total_tokens += 120;
        self.store.upsert_session(&meta).await?;
        self.store.append_message(&id, &Message::user_text(prompt)).await?;
        Ok((id, format!("report for: {prompt}")))
    }
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    store: Arc<SqliteStore>,
    gateway: Arc<pm_gateway::Gateway>,
    project: tempfile::TempDir,
}

async fn harness() -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let runner = Arc::new(FakeRunner { store: store.clone() });
    let gateway = pm_gateway::Gateway::new(router.clone(), store.clone(), Arc::new(MemorySecrets::new()), hub.event_sink(), runner);
    gateway.init().await.unwrap();
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: Some(gateway.clone()), tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, store, gateway, project: tempfile::tempdir().unwrap() }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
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
}

fn job(name: &str, extra: Value) -> Value {
    let mut j = json!({ "name": name, "enabled": false, "schedule": { "kind": "every", "everyMs": 3_600_000 }, "sessionTarget": "isolated", "wakeMode": "now", "payload": { "kind": "agentTurn", "message": "m" } });
    j.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    j
}

fn code(r: &Value) -> &str {
    r["error"]["details"]["code"].as_str().unwrap_or_default()
}

/// S2-295: an automation that continues a chat works in that chat's folder.
#[tokio::test]
async fn run_now_is_refused_while_the_folder_of_the_continued_chat_is_gone() {
    let h = harness().await;
    let dir = h.project.path().join("work");
    std::fs::create_dir(&dir).unwrap();
    let (mut c, _) = Client::open_in(&h, "en").await;
    let (mut tr, _) = Client::open_in(&h, "tr-TR").await;
    let chat = c.request("sessions.create", json!({ "cwd": dir })).await["key"].clone();
    let job = c.request("cron.add", job("goes on", json!({ "sessionTarget": "current", "sessionKey": chat }))).await;
    assert_eq!(job["projectDir"], "", "it has no folder of its own");

    std::fs::remove_dir(&dir).unwrap();
    for (w, end) in [(&mut c, "work' does not exist"), (&mut tr, "work' proje klasörü bulunamadı.")] {
        let r = w.request_raw("cron.run", json!({ "id": job["id"] })).await;
        assert_eq!(code(&r), "folder_not_found", "{r}");
        assert!(r["error"]["message"].as_str().unwrap().ends_with(end), "{r}");
    }
    assert_eq!(c.request("cron.runs", json!({ "id": job["id"] })).await["total"], 0);

    std::fs::create_dir(&dir).unwrap();
    assert_eq!(c.request("cron.run", json!({ "id": job["id"] })).await["enqueued"], true);
}

/// S2-294: a folder that does not answer in time refuses the run and the save; other windows go on meanwhile.
#[tokio::test]
async fn a_folder_that_hangs_refuses_run_now_and_holds_up_no_other_save() {
    let h = harness().await;
    let dir = h.project.path().join("hangs");
    std::fs::create_dir(&dir).unwrap();
    let (mut c, _) = Client::open_in(&h, "en").await;
    let (mut tr, _) = Client::open_in(&h, "tr-TR").await;
    let slow = c.request("cron.add", job("slow", json!({ "projectDir": dir }))).await;
    let other = c.request("cron.add", job("other", json!({}))).await;

    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    let (asked, mut was_asked) = tokio::sync::mpsc::unbounded_channel();
    let look = move |p: &std::path::Path| {
        if p.ends_with("hangs") {
            let _ = asked.send(());
            let _ = held.lock().unwrap().recv();
        }
        true
    };
    h.gateway.set_folder_lookup(Arc::new(look), Duration::from_secs(3));

    // while one window waits for the folder, another one saves and runs
    let id = slow["id"].clone();
    let waiting = tokio::spawn(async move {
        let r = c.request_raw("cron.update", json!({ "id": id, "patch": { "projectDir": dir } })).await;
        (c, r)
    });
    was_asked.recv().await.unwrap();
    tr.request("cron.update", json!({ "id": other["id"], "patch": { "name": "renamed" } })).await;
    assert_eq!(tr.request("cron.run", json!({ "id": other["id"] })).await["enqueued"], true);
    assert!(!waiting.is_finished(), "the other window did not wait for the folder");
    let (mut c, r) = waiting.await.unwrap();
    assert_eq!(code(&r), "CRON_BAD_FIELD", "{r}");
    assert!(r["error"]["message"].as_str().unwrap().ends_with("hangs' did not answer in time"), "{r}");

    h.gateway.set_folder_lookup(Arc::new(|_| unreachable!("the lookup that is going on is used")), Duration::from_millis(50));
    for (w, end) in [(&mut c, "hangs' did not answer in time"), (&mut tr, "hangs' proje klasörü zamanında yanıt vermedi.")] {
        let r = w.request_raw("cron.run", json!({ "id": slow["id"] })).await;
        assert_eq!(code(&r), "folder_no_answer", "{r}");
        assert!(r["error"]["message"].as_str().unwrap().ends_with(end), "{r}");
    }
    drop(release);
}

/// S2-236: the folder of all users or all programs is no project; one below it is.
#[tokio::test]
async fn a_folder_of_the_system_is_no_project_folder() {
    let h = harness().await;
    let (mut c, _) = Client::open_in(&h, "en").await;
    let (mut tr, _) = Client::open_in(&h, "tr-TR").await;
    let broad = if cfg!(windows) { "C:\\Users" } else { "/usr" };
    let auto = [
        "this folder is too broad for the project folder; choose a folder in it",
        "Bu klasör proje klasörü olamayacak kadar geniş; içinden bir klasör seçin.",
    ];
    let council = ["This folder is too broad for a project. Choose a folder in it.", "Bu klasör bir proje için fazla geniş. İçinden bir klasör seçin."];
    let ok = c.request("cron.add", job("fine", json!({ "projectDir": h.project.path() }))).await;
    let count = c.request("cron.list", json!({})).await["total"].clone();
    for (w, auto, council) in [(&mut c, auto[0], council[0]), (&mut tr, auto[1], council[1])] {
        for (method, params) in [("cron.add", job("broad", json!({ "projectDir": broad }))), ("cron.update", json!({ "id": ok["id"], "patch": { "projectDir": broad } }))] {
            let r = w.request_raw(method, params).await;
            assert_eq!((code(&r), r["error"]["message"].as_str()), ("CRON_BAD_FIELD", Some(auto)), "{method}: {r}");
        }
        for (method, params) in [("polymind.council.discuss", json!({ "projectPath": broad, "prompt": "x" })), ("polymind.council.execute", json!({ "projectPath": broad, "plan": "x" }))] {
            let r = w.request_raw(method, params).await;
            assert_eq!((code(&r), r["error"]["message"].as_str()), ("COUNCIL_PROJECT_TOO_BROAD", Some(council)), "{method}: {r}");
        }
    }
    assert_eq!(c.request("cron.list", json!({})).await["total"], count, "nothing was saved");
}

/// S2-252: a save that meets the delete of its provider is refused, or the delete names it.
#[tokio::test]
async fn a_save_during_the_delete_of_its_provider_is_refused_or_named() {
    let h = harness().await;
    let (mut c, _) = Client::open_in(&h, "en").await;
    let (mut other, _) = Client::open_in(&h, "en").await;
    let (mut refused, mut named) = (0, 0);
    for round in 0..60 {
        c.request("polymind.providers.saveCustom", json!({ "id": "lab", "baseUrl": "http://localhost:5555/v1", "models": ["m"] })).await;
        let name = format!("save {round}");
        let (method, params, list) = match round % 3 {
            0 => ("cron.add", job(&name, json!({ "payload": { "kind": "agentTurn", "message": "m", "model": "lab/m" } })), "automationsUsing"),
            1 => {
                let saved = c.request("cron.add", job(&name, json!({}))).await;
                ("cron.update", json!({ "id": saved["id"], "patch": { "payload": { "kind": "agentTurn", "model": "lab/m" } } }), "automationsUsing")
            }
            _ => ("polymind.channels.save", json!({ "kind": "telegram", "name": name, "enabled": false, "model": "lab/m" }), "channelsUsing"),
        };
        // moves the delete over the time the save takes
        let wait = Duration::from_micros(40 * (round as u64 / 3));
        let delete = async {
            tokio::time::sleep(wait).await;
            c.request("polymind.providers.deleteCustom", json!({ "id": "lab" })).await
        };
        let (saved, deleted) = tokio::join!(other.request_raw(method, params), delete);
        let is_named = deleted[list].as_array().unwrap().contains(&json!(name));
        assert_eq!(saved["ok"].as_bool(), Some(is_named), "{method}, round {round}: {saved} {deleted}");
        if is_named {
            named += 1;
        } else {
            assert_eq!(code(&saved), "unknown_model", "{saved}");
            refused += 1;
        }
    }
    assert_eq!(refused + named, 60);
    // what the refused ones left behind: nothing on the deleted provider
    let automations = h.gateway.list_automations().await.into_iter().filter(|a| matches!(&a.target, Some(RouteTarget::Model { model, .. }) if model.provider == "lab")).count();
    let channels = h.store.kv_list("gateway/channels/").await.unwrap().len();
    assert_eq!(automations + channels, named);
}
