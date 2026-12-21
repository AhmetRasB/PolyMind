//! `polymind.providers/keys/cli/models/aliases/routing.*` over the real WebSocket protocol,
//! real Router with a fake provider factory and in-memory secrets (no network).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_ui_server::{UiConfig, UiDeps, UiExtras, UiEventHub, UiPermissionGate, UiServer};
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

async fn harness(base: &str, secrets: Arc<MemorySecrets>) -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let gh = pm_ui_server::GithubLogin::with_endpoints("test-client", base, base, secrets, store.clone());
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: UiExtras { github: Some(gh), ..Default::default() } };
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

fn provider<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["providers"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap_or_else(|| panic!("provider {id} missing"))
}

/// A fake github.com + api.github.com: the code is approved on the second poll.
async fn fake_github() -> String {
    use axum::{routing::{get, post}, Json, Router as Axum};
    let polls = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let app = Axum::new()
        .route("/login/device/code", post(|| async { Json(json!({ "device_code": "dev123", "user_code": "ABCD-1234", "verification_uri": "https://github.com/login/device", "expires_in": 900, "interval": 1 })) }))
        .route("/login/oauth/access_token", post(move || {
            let polls = polls.clone();
            async move {
                if polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    Json(json!({ "error": "authorization_pending" }))
                } else {
                    Json(json!({ "access_token": "gho_fake_token_value", "token_type": "bearer", "scope": "read:user" }))
                }
            }
        }))
        .route("/user", get(|| async { Json(json!({ "login": "octo", "name": "Octo Cat", "avatar_url": "https://example.test/a.png", "html_url": "https://github.com/octo" })) }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn device_flow_signs_in_stores_the_token_in_the_secret_store_and_logs_out() {
    let base = fake_github().await;
    let secrets = Arc::new(MemorySecrets::new());
    let h = harness(&base, secrets.clone()).await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(methods.contains(&"polymind.github.login.start"));
    assert_eq!(c.request("polymind.github.status", json!({})).await["signedIn"], false);

    let start = c.request("polymind.github.login.start", json!({})).await;
    assert_eq!(start["userCode"], "ABCD-1234");
    assert_eq!(c.request("polymind.github.status", json!({})).await["pending"]["userCode"], "ABCD-1234");

    // wait for the background poll to finish (2 polls at 1 s)
    let mut st = json!({});
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(300)).await;
        st = c.request("polymind.github.status", json!({})).await;
        if st["signedIn"] == true {
            break;
        }
    }
    assert_eq!(st["signedIn"], true, "{st}");
    assert_eq!(st["profile"]["login"], "octo");
    assert!(st["pending"].is_null());
    assert!(!st.to_string().contains("gho_fake_token_value"), "the token must never reach the UI");
    assert_eq!(secrets.get("github", "token").await.as_deref(), Some("gho_fake_token_value"));

    c.request("polymind.github.logout", json!({})).await;
    assert_eq!(c.request("polymind.github.status", json!({})).await["signedIn"], false);
    assert!(secrets.get("github", "token").await.is_none());
}

#[tokio::test]
async fn unreachable_github_is_a_clean_error() {
    let h = harness("http://127.0.0.1:1", Arc::new(MemorySecrets::new())).await;
    let (mut c, _) = Client::open(&h).await;
    let r = c.request_raw("polymind.github.login.start", json!({})).await;
    assert_eq!(r["ok"], false);
    assert_eq!(c.request("polymind.github.status", json!({})).await["signedIn"], false);
}
