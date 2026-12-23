//! `polymind.local.*` in the demo sandbox (`POLYMIND_FAKE_LOCAL=1`, set by `ui_dev --demo`): an approved install, a
//! download, start, tune and delete are all scripted. Nothing is run, fetched or probed on this machine. Its own test
//! binary, because the switch is a process-wide environment variable.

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

fn demo_mode() {
    #[allow(unused_unsafe)]
    unsafe {
        std::env::set_var("POLYMIND_FAKE_LOCAL", "1");
    }
}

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

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    _store: Arc<SqliteStore>,
}

async fn harness(gate_ttl: Duration) -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::with_ttl(gate_ttl));
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, _store: store }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> (Client, Value) {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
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

    async fn event(&mut self, name: &str) -> Value {
        loop {
            if let Some(pos) = self.events.iter().position(|e| e["event"] == name) {
                return self.events.remove(pos).unwrap();
            }
            let f = self.read().await;
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }
}


async fn progress_until(c: &mut Client, id: &str, statuses: &[&str]) -> Vec<Value> {
    let mut seen = Vec::new();
    loop {
        let e = c.event("polymind.local.progress").await;
        if e["payload"]["id"] != id {
            continue;
        }
        let done = statuses.contains(&e["payload"]["status"].as_str().unwrap_or(""));
        seen.push(e["payload"].clone());
        if done {
            return seen;
        }
    }
}

fn runtime<'a>(rt: &'a Value, id: &str) -> &'a Value {
    rt["runtimes"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap()
}

/// One test drives the whole scripted machine in order (the demo state is process-wide).
#[tokio::test]
async fn demo_install_pull_tune_delete_are_scripted() {
    demo_mode();
    // Programs an install could run are replaced by ones that leave a marker: the marker must never appear (S2-12).
    let fake_bin = tempfile::tempdir().unwrap();
    let marker = fake_bin.path().join("ran-marker");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for name in ["brew", "ollama", "curl", "winget", "llama-server", "whisper-server"] {
            let p = fake_bin.path().join(name);
            std::fs::write(&p, format!("#!/bin/sh\necho \"$0 $@\" >> '{}'\n", marker.display())).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!("{}:{}", fake_bin.path().display(), std::env::var("PATH").unwrap_or_default());
        #[allow(unused_unsafe)]
        unsafe {
            std::env::set_var("PATH", path);
        }
    }
    let h = harness(Duration::from_secs(3600)).await;
    let (mut c, _) = Client::open(&h).await;

    // Nothing is installed on the demo machine, whatever this computer has.
    let rt = c.request("polymind.local.runtimes", json!({})).await;
    let o = runtime(&rt, "ollama").clone();
    assert_eq!((o["installed"].clone(), o["running"].clone()), (json!(false), json!(false)));
    assert!(c.request("polymind.local.models", json!({})).await["models"].as_array().unwrap().is_empty());
    let pull_before = c.request_raw("polymind.local.pull", json!({ "runtime": "ollama", "model": "qwen3:8b" })).await;
    assert_eq!(pull_before["ok"], false, "{pull_before}");

    if o["install"]["available"] != true {
        return; // an OS without a scripted install command (Linux): the manual path is covered in local.rs
    }
    // The approval card is still raised; allowing it runs the script, not the installer.
    let raw = c.request("polymind.local.install", json!({ "runtime": "ollama" })).await;
    let ev = c.event("exec.approval.requested").await;
    assert_eq!(ev["payload"]["id"], raw["approvalId"]);
    c.request("approval.resolve", json!({ "id": raw["approvalId"], "decision": "allow-once" })).await;
    let seen = progress_until(&mut c, raw["id"].as_str().unwrap(), &["done", "error", "denied", "cancelled"]).await;
    assert_eq!(seen.last().unwrap()["status"], "done", "{seen:?}");
    assert!(seen.iter().any(|e| e["message"].as_str().unwrap_or("").starts_with("(demo)")), "{seen:?}");
    let rt = c.request("polymind.local.runtimes", json!({})).await;
    assert_eq!((runtime(&rt, "ollama")["installed"].clone(), runtime(&rt, "ollama")["running"].clone()), (json!(true), json!(true)));
    assert_eq!(runtime(&rt, "ollama")["version"], "0.0.0-demo");

    // Download: scripted progress, then the model is listed.
    let r = c.request("polymind.local.pull", json!({ "runtime": "ollama", "model": "qwen3:8b" })).await;
    let seen = progress_until(&mut c, r["id"].as_str().unwrap(), &["done", "error", "cancelled"]).await;
    assert_eq!(seen.last().unwrap()["status"], "done", "{seen:?}");
    assert!(seen.iter().any(|e| e["percent"] == 50.0), "{seen:?}");
    let models = c.request("polymind.local.models", json!({})).await;
    assert_eq!(models["models"][0]["id"], "qwen3:8b");
    assert!(models["models"][0]["sizeBytes"].as_u64().unwrap() > 0);

    // A scripted download can be cancelled.
    let r = c.request("polymind.local.pull", json!({ "runtime": "ollama", "model": "llama3.2:3b" })).await;
    let id = r["id"].as_str().unwrap().to_string();
    assert_eq!(c.request("polymind.local.cancel", json!({ "id": id })).await["cancelled"], true);
    assert_eq!(progress_until(&mut c, &id, &["done", "error", "cancelled"]).await.last().unwrap()["status"], "cancelled");

    // Tune and delete work on the scripted list.
    let t = c.request("polymind.local.tune", json!({ "model": "qwen3:8b", "numCtx": 32768 })).await;
    assert_eq!(t["name"], "qwen3-8b-pm");
    assert_eq!(c.request_raw("polymind.local.tune", json!({ "model": "qwen3:8b", "numCtx": 10 })).await["ok"], false);
    // tuning again replaces the tuned copy; another installed model is never replaced
    c.request("polymind.local.tune", json!({ "model": "qwen3:8b", "numCtx": 16384 })).await;
    let r = c.request_raw("polymind.local.tune", json!({ "model": "qwen3-8b-pm", "name": "Qwen3:8B", "numCtx": 16384 })).await;
    assert_eq!(r["error"]["details"]["code"], "MODEL_NAME_TAKEN", "{r}");
    c.request("polymind.local.delete", json!({ "runtime": "ollama", "model": "qwen3:8b" })).await;
    let ids: Vec<String> = c.request("polymind.local.models", json!({})).await["models"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(ids, ["qwen3-8b-pm"]);
    assert_eq!(c.request_raw("polymind.local.delete", json!({ "runtime": "ollama", "model": "qwen3:8b" })).await["ok"], false);
    assert!(!marker.exists(), "a program ran in demo mode: {:?}", std::fs::read_to_string(&marker));
}

/// An unanswered install request ends when the approval card says it does (the gate's TTL), and says it expired.
#[tokio::test]
async fn unanswered_install_expires_with_the_gate() {
    demo_mode();
    let h = harness(Duration::from_millis(600)).await;
    let (mut c, _) = Client::open(&h).await;
    let rt = c.request("polymind.local.runtimes", json!({})).await;
    if runtime(&rt, "lmstudio")["install"]["available"] != true {
        return;
    }
    let raw = c.request_raw("polymind.local.install", json!({ "runtime": "lmstudio" })).await;
    if raw["ok"] != true {
        return; // the other test installed it already in this process
    }
    let id = raw["payload"]["id"].as_str().unwrap().to_string();
    let started = std::time::Instant::now();
    let seen = progress_until(&mut c, &id, &["done", "error", "denied", "cancelled"]).await;
    let last = seen.last().unwrap();
    assert_eq!(last["status"], "denied", "{seen:?}");
    assert_eq!(last["error"], "the approval request expired");
    assert!(started.elapsed() < Duration::from_secs(10));
}
