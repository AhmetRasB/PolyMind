//! S1-60: Accounts gets each provider's allowance, experimental flag and delisted models, and adding a key lists
//! that provider's models once (the router does it; the server no longer runs a second, full refresh).
//! Real Router with a fake provider factory that counts listings; in-memory secrets, no network.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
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

type Counts = Arc<Mutex<HashMap<String, usize>>>;

struct FakeProvider {
    cfg: ProviderConfig,
    counts: Counts,
}

#[async_trait::async_trait]
impl Provider for FakeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        *self.counts.lock().unwrap().entry(self.cfg.id.clone()).or_default() += 1;
        // the live listing no longer shows the first catalog model: it becomes "delisted"
        Ok(self.cfg.default_models.iter().skip(1).cloned().collect())
    }
    async fn chat_stream(&self, _req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        Ok(Box::pin(futures::stream::iter(vec![Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })])))
    }
}

struct FakeFactory(Counts);
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone(), counts: self.0.clone() })
    }
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    counts: Counts,
    /// How many times the router finished a model listing (`router.models` status).
    listings: Arc<AtomicUsize>,
}

async fn harness() -> Harness {
    let counts: Counts = Arc::default();
    let listings = Arc::new(AtomicUsize::new(0));
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory(counts.clone())), Router::builtin_catalog()).await.unwrap();
    let sink = hub.event_sink();
    let seen = listings.clone();
    router.set_event_sink(EventSink::new(move |e| {
        if matches!(&e, AgentEvent::Status { topic, .. } if topic == "router.models") {
            seen.fetch_add(1, Ordering::SeqCst);
        }
        sink.emit(e);
    }));
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router: router.clone(), store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, counts, listings }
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
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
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

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        loop {
            let f = self.read().await;
            if f["type"] == "res" && f["id"] == id.as_str() {
                assert_eq!(f["ok"], true, "{method} failed: {f}");
                return f["payload"].clone();
            }
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }
}

/// Waits (polling, up to 20 s) until `cond` holds.
async fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !cond() {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn provider<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["providers"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap_or_else(|| panic!("provider {id} missing"))
}

#[tokio::test]
async fn badges_delisted_models_and_one_listing_per_new_key() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    // the router's own start-up listing ends first, so it cannot be mistaken for one caused by the key
    wait_for("the start-up listing", || h.listings.load(Ordering::SeqCst) >= 1).await;
    let groq_lists = || h.counts.lock().unwrap().get("groq").copied().unwrap_or(0);
    assert_eq!(groq_lists(), 0, "groq has no key yet, so it is not listed");

    let list = c.request("polymind.providers.list", json!({})).await;
    // an experimental bridge with no listed models still carries its badge
    let grok = provider(&list, "grok-cli");
    assert_eq!(grok["experimental"], true, "{grok}");
    assert_eq!(grok["allowance"], "paid");
    let groq = provider(&list, "groq");
    assert_eq!(groq["experimental"], false);
    assert_eq!(groq["allowance"], "free");
    assert_eq!(groq["delistedModels"], json!([]));
    for p in list["providers"].as_array().unwrap() {
        assert!(matches!(p["allowance"].as_str(), Some("free" | "trial" | "paid")), "{}: {}", p["id"], p["allowance"]);
        assert!(p["mediaOnly"].is_boolean(), "{}: {}", p["id"], p["mediaOnly"]);
    }
    // S2-127: a provider that only holds a key for Studio's media models says so; a chat provider does not
    assert_eq!(groq["mediaOnly"], false);
    assert_eq!(grok["mediaOnly"], false);
    let media_only: Vec<&str> = list["providers"].as_array().unwrap().iter().filter(|p| p["mediaOnly"] == true).filter_map(|p| p["id"].as_str()).collect();
    assert!(media_only.contains(&"fal"), "{media_only:?}");

    let before = h.listings.load(Ordering::SeqCst);
    let others_before: usize = h.counts.lock().unwrap().iter().filter(|(k, _)| *k != "groq").map(|(_, v)| v).sum();
    c.request("polymind.keys.add", json!({ "provider": "groq", "apiKey": "gsk_test_0123456789abcdef", "label": "main" })).await;
    wait_for("the listing after the new key", || groq_lists() >= 1 && h.listings.load(Ordering::SeqCst) > before).await;
    // A second refresh would have started together with the router's own listing; give it time to show up.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(groq_lists(), 1, "groq was listed more than once after one key");
    let others_after: usize = h.counts.lock().unwrap().iter().filter(|(k, _)| *k != "groq").map(|(_, v)| v).sum();
    assert_eq!(others_after, others_before, "adding a groq key listed other providers too");

    // the listing dropped the first catalog model: Accounts can show it as delisted
    let list = c.request("polymind.providers.list", json!({})).await;
    let delisted = provider(&list, "groq")["delistedModels"].as_array().unwrap().clone();
    assert_eq!(delisted.len(), 1, "{delisted:?}");
    let gone_ref = delisted[0]["ref"].as_str().unwrap().to_string();
    assert!(gone_ref.starts_with("groq/"));
    assert!(delisted[0]["since"].as_i64().is_some_and(|t| t > 0));
    let models = c.request("polymind.models.list", json!({})).await;
    let m = models["models"].as_array().unwrap().iter().find(|m| m["ref"] == gone_ref.as_str()).expect("the catalog default is still listed");
    assert!(m["delistedSince"].as_i64().is_some(), "{m}");
    assert!(models["models"].as_array().unwrap().iter().filter(|m| m["provider"] == "groq" && m["ref"] != gone_ref.as_str()).all(|m| m["delistedSince"].is_null()));
}
