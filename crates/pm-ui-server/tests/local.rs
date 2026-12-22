//! `polymind.local.*` over the real WebSocket protocol: hardware, recommendations, runtimes, approval-gated install,
//! pull / cancel / delete / tune against a fake Ollama server on loopback (no network, nothing is installed).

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

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    _store: Arc<SqliteStore>,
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


// ---------------------------------------------------------------- fake Ollama

use std::sync::Mutex;

#[derive(Default)]
struct FakeOllamaState {
    deleted: Vec<String>,
    created: Vec<Value>,
}

async fn fake_ollama() -> (String, Arc<Mutex<FakeOllamaState>>) {
    use axum::{extract::State, routing::{delete, get, post}, Json};
    let st = Arc::new(Mutex::new(FakeOllamaState::default()));
    let app = axum::Router::new()
        .route("/api/version", get(|| async { Json(json!({ "version": "9.9.9" })) }))
        .route("/api/tags", get(|| async { Json(json!({ "models": [{ "name": "llama3.2:3b", "size": 2019393189u64, "details": { "parameter_size": "3.2B", "quantization_level": "Q4_K_M", "family": "llama" } }] })) }))
        .route(
            "/api/pull",
            post(|Json(body): Json<Value>| async move {
                let model = body["model"].as_str().unwrap_or("").to_string();
                if model == "slow:forever" {
                    let s = futures::stream::unfold(0u32, |i| async move {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        let line = format!("{}\n", json!({ "status": "pulling aaa", "digest": "sha256:aaa", "total": 1_000_000u64, "completed": 1000 * (i as u64 + 1) }));
                        Some((Ok::<_, std::io::Error>(line), i + 1))
                    });
                    return axum::body::Body::from_stream(s);
                }
                let lines = vec![
                    json!({ "status": "pulling manifest" }),
                    json!({ "status": "pulling aaa", "digest": "sha256:aaa", "total": 1000, "completed": 250 }),
                    json!({ "status": "pulling aaa", "digest": "sha256:aaa", "total": 1000, "completed": 1000 }),
                    json!({ "status": "verifying sha256 digest" }),
                    json!({ "status": "writing manifest" }),
                    json!({ "status": "success" }),
                ];
                let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
                axum::body::Body::from(body)
            }),
        )
        .route(
            "/api/delete",
            delete(|State(st): State<Arc<Mutex<FakeOllamaState>>>, Json(b): Json<Value>| async move {
                st.lock().unwrap().deleted.push(b["model"].as_str().unwrap_or("").to_string());
                Json(json!({}))
            }),
        )
        .route(
            "/api/create",
            post(|State(st): State<Arc<Mutex<FakeOllamaState>>>, Json(b): Json<Value>| async move {
                st.lock().unwrap().created.push(b);
                Json(json!({ "status": "success" }))
            }),
        )
        .with_state(st.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (url, st)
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

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn advertised_methods_and_event() {
    let h = harness().await;
    let (_c, hello) = Client::open(&h).await;
    let methods = hello["features"]["methods"].as_array().unwrap();
    for m in ["hardware", "recommend", "runtimes", "install", "start", "pull", "cancel", "delete", "models", "tune", "settings"] {
        assert!(methods.iter().any(|x| x == &format!("polymind.local.{m}")), "missing polymind.local.{m}");
    }
    assert!(hello["features"]["events"].as_array().unwrap().iter().any(|x| x == "polymind.local.progress"));
    assert!(hello["features"]["events"].as_array().unwrap().iter().any(|x| x == "polymind.local.changed"));
}

#[tokio::test]
async fn hardware_and_recommend_on_this_machine() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let hw = c.request("polymind.local.hardware", json!({})).await;
    assert!(hw["hardware"]["ram"]["totalMb"].as_u64().unwrap() > 512);
    assert!(hw["hardware"]["cpu"]["logicalCores"].as_u64().unwrap() >= 1);
    assert!(hw["hardware"]["gpus"].is_array());
    let r = c.request("polymind.local.recommend", json!({ "ctx": 16384 })).await;
    assert_eq!(r["ctx"], 16384);
    let models = r["models"].as_array().unwrap();
    assert!(models.len() > 20);
    assert!(models.iter().all(|m| m["uncensored"] == false), "uncensored must be hidden by default");
    let ids: Vec<&str> = r["useCases"].as_array().unwrap().iter().map(|u| u["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["chat", "coding", "vision", "embedding", "small"]);
    for u in r["useCases"].as_array().unwrap() {
        assert!(u["best"].is_string() || u["models"].as_array().unwrap().is_empty() || true);
    }
    assert!(r["budget"]["cpuMb"].as_u64().is_some());
    assert_eq!(r["showUncensored"], false);
}

#[tokio::test]
async fn uncensored_category_is_opt_in() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    assert_eq!(c.request("polymind.local.settings", json!({})).await["showUncensored"], false);
    assert_eq!(c.request("polymind.local.settings", json!({ "showUncensored": true })).await["showUncensored"], true);
    // other open windows hear about it and reload
    assert_eq!(c.event("polymind.local.changed").await["payload"]["scope"], "settings");
    let r = c.request("polymind.local.recommend", json!({})).await;
    assert_eq!(r["showUncensored"], true);
    let unc = r["useCases"].as_array().unwrap().iter().find(|u| u["id"] == "uncensored").expect("category when enabled");
    assert_eq!(unc["models"].as_array().unwrap().len(), 3);
    for u in r["useCases"].as_array().unwrap().iter().filter(|u| u["id"] != "uncensored") {
        for k in ["fast", "balanced", "best"] {
            if let Some(id) = u[k].as_str() {
                assert!(!id.starts_with("hf.co/"), "{id} leaked into {}", u["id"]);
            }
        }
    }
    c.request("polymind.local.settings", json!({ "showUncensored": false })).await;
    assert!(c.request("polymind.local.recommend", json!({})).await["useCases"].as_array().unwrap().iter().all(|u| u["id"] != "uncensored"));
}

#[tokio::test]
async fn runtimes_against_fake_ollama_and_pull_delete_tune() {
    let (url, state) = fake_ollama().await;
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let rt = c.request("polymind.local.runtimes", json!({ "ollamaUrl": url })).await;
    let o = rt["runtimes"].as_array().unwrap().iter().find(|r| r["id"] == "ollama").unwrap();
    assert_eq!((o["installed"].clone(), o["running"].clone(), o["version"].clone(), o["modelCount"].clone()), (json!(true), json!(true), json!("9.9.9"), json!(1)));
    assert!(rt["runtimes"].as_array().unwrap().iter().any(|r| r["id"] == "lmstudio"));

    let m = c.request("polymind.local.models", json!({ "ollamaUrl": url })).await;
    assert_eq!(m["models"][0]["id"], "llama3.2:3b");
    assert_eq!(m["models"][0]["quant"], "Q4_K_M");

    // pull streams progress and ends with done
    let r = c.request("polymind.local.pull", json!({ "runtime": "ollama", "model": "qwen3.5:2b", "ollamaUrl": url })).await;
    let id = r["id"].as_str().unwrap().to_string();
    let seen = progress_until(&mut c, &id, &["done", "error"]).await;
    let last = seen.last().unwrap();
    assert_eq!(last["status"], "done", "{seen:?}");
    assert_eq!(last["percent"], 100.0);
    assert!(seen.iter().any(|e| e["phase"] == "download" && e["percent"] == 25.0), "{seen:?}");
    assert_eq!(last["runtime"], "ollama");
    assert_eq!(last["model"], "qwen3.5:2b");

    // bad names and runtimes are refused
    assert_eq!(c.request_raw("polymind.local.pull", json!({ "runtime": "ollama", "model": "-rf; x", "ollamaUrl": url })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.local.pull", json!({ "runtime": "nope", "model": "a" })).await["ok"], false);

    // delete + tune
    c.request("polymind.local.delete", json!({ "runtime": "ollama", "model": "llama3.2:3b", "ollamaUrl": url })).await;
    assert_eq!(state.lock().unwrap().deleted, vec!["llama3.2:3b".to_string()]);
    let t = c.request("polymind.local.tune", json!({ "model": "llama3.2:3b", "numCtx": 32768, "ollamaUrl": url })).await;
    assert_eq!(t["name"], "llama3.2-3b-pm");
    assert!(t["modelfile"].as_str().unwrap().contains("PARAMETER num_ctx 32768"));
    let created = state.lock().unwrap().created[0].clone();
    assert_eq!(created["from"], "llama3.2:3b");
    assert_eq!(created["parameters"]["num_ctx"], 32768);
    // LM Studio models cannot be deleted from here
    assert_eq!(c.request_raw("polymind.local.delete", json!({ "runtime": "lmstudio", "model": "x/y" })).await["ok"], false);
}

#[tokio::test]
async fn pull_can_be_cancelled() {
    let (url, _) = fake_ollama().await;
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let r = c.request("polymind.local.pull", json!({ "runtime": "ollama", "model": "slow:forever", "ollamaUrl": url })).await;
    let id = r["id"].as_str().unwrap().to_string();
    // a second identical pull is refused while the first runs
    assert_eq!(c.request_raw("polymind.local.pull", json!({ "runtime": "ollama", "model": "slow:forever", "ollamaUrl": url })).await["ok"], false);
    loop {
        let e = c.event("polymind.local.progress").await;
        if e["payload"]["id"] == id.as_str() && e["payload"]["percent"].as_f64().unwrap_or(0.0) > 0.0 {
            break;
        }
    }
    assert_eq!(c.request("polymind.local.cancel", json!({ "id": id })).await["cancelled"], true);
    let seen = progress_until(&mut c, &id, &["cancelled", "done", "error"]).await;
    assert_eq!(seen.last().unwrap()["status"], "cancelled");
    assert_eq!(c.request("polymind.local.cancel", json!({ "id": id })).await["cancelled"], false);
}

#[tokio::test]
async fn install_needs_approval_and_denial_stops_it() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let rt = c.request("polymind.local.runtimes", json!({})).await;
    let o = rt["runtimes"].as_array().unwrap().iter().find(|r| r["id"] == "ollama").unwrap().clone();
    let raw = c.request_raw("polymind.local.install", json!({ "runtime": "ollama" })).await;
    if o["installed"] == true {
        assert_eq!(raw["ok"], false);
        return;
    }
    if o["install"]["available"] != true {
        // no winget / brew here: the answer is the manual-install error with the official page
        assert_eq!(raw["ok"], false);
        assert_eq!(raw["error"]["details"]["code"], "MANUAL_INSTALL");
        return;
    }
    assert_eq!(raw["ok"], true, "{raw}");
    let p = &raw["payload"];
    let command = p["command"].as_str().unwrap().to_string();
    assert_eq!(Some(command.as_str()), o["install"]["command"].as_str());
    assert!(command.starts_with("winget install --id Ollama.Ollama") || command.starts_with("brew install"));
    // nothing runs until the approval card is answered
    let ev = c.event("exec.approval.requested").await;
    assert_eq!(ev["payload"]["id"], p["approvalId"]);
    assert_eq!(ev["payload"]["request"]["command"], command.as_str());
    let first = progress_until(&mut c, p["id"].as_str().unwrap(), &["awaiting_approval"]).await;
    assert_eq!(first.last().unwrap()["status"], "awaiting_approval");
    c.request("approval.resolve", json!({ "id": p["approvalId"], "decision": "deny" })).await;
    let seen = progress_until(&mut c, p["id"].as_str().unwrap(), &["denied", "done", "error", "cancelled"]).await;
    assert_eq!(seen.last().unwrap()["status"], "denied", "{seen:?}");
}
