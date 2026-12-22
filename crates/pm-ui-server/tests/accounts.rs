//! `polymind.providers/keys/cli/models/aliases/routing.*` over the real WebSocket protocol,
//! real Router with a fake provider factory and in-memory secrets (no network).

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

fn provider<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["providers"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap_or_else(|| panic!("provider {id} missing"))
}

#[tokio::test]
async fn advertised_and_providers_list() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["polymind.providers.list", "polymind.keys.add", "polymind.cli.detect", "polymind.models.list", "polymind.aliases.set", "polymind.routing.presets.save"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    let events: Vec<&str> = hello["features"]["events"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(events.contains(&"polymind.accounts.changed"));

    let list = c.request("polymind.providers.list", json!({})).await;
    let all = list["providers"].as_array().unwrap();
    assert!(all.len() >= 47, "expected the full catalog, got {}", all.len());
    let tiers: std::collections::HashSet<&str> = all.iter().filter_map(|p| p["tier"].as_str()).collect();
    for t in ["free", "local", "subscription", "paid"] {
        assert!(tiers.contains(t), "tier {t} missing");
    }
    for p in all {
        assert!(p["signupUrl"].as_str().is_some_and(|u| u.starts_with("https://")), "{} has no signup url", p["id"]);
    }
    let claude = provider(&list, "claude-cli");
    assert_eq!(claude["cli"]["command"], "claude");
    assert!(claude["cli"]["loginSteps"][0].as_str().unwrap().contains("claude"));
    assert!(provider(&list, "groq")["freeTier"].is_object());
}

#[tokio::test]
async fn key_pool_lifecycle_never_echoes_secret() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let secret1 = "gsk_live_0123456789abcdefghij";
    let r = c.request("polymind.keys.add", json!({ "provider": "groq", "apiKey": secret1 })).await;
    assert_eq!(r["key"]["label"], "key-1");
    assert!(!r.to_string().contains(secret1));
    assert!(r["key"]["masked"].as_str().unwrap().contains('…'));
    let r2 = c.request("polymind.keys.add", json!({ "provider": "groq", "apiKey": "gsk_second_0123456789abcdefgh", "label": "work" })).await;
    assert_eq!(r2["key"]["label"], "work");

    let list = c.request("polymind.providers.list", json!({})).await;
    assert!(!list.to_string().contains(secret1), "secret leaked in providers.list");
    let g = provider(&list, "groq");
    assert_eq!(g["keys"].as_array().unwrap().len(), 2);
    assert_eq!(g["enabled"], true);

    let r = c.request("polymind.keys.setPriority", json!({ "provider": "groq", "order": ["work", "key-1"] })).await;
    assert_eq!(r["keys"][0]["label"], "work");

    for bad in [
        json!({ "provider": "groq", "apiKey": "has space in it" }),
        json!({ "provider": "claude-cli", "apiKey": "sk-whatever-123456" }),
        json!({ "provider": "nope", "apiKey": "abcdefghijklmnop" }),
    ] {
        assert_eq!(c.request_raw("polymind.keys.add", bad).await["ok"], false);
    }

    let ev = c.event("polymind.accounts.changed").await;
    assert!(ev["payload"]["scope"].is_string());

    c.request("polymind.keys.remove", json!({ "provider": "groq", "label": "key-1" })).await;
    let list = c.request("polymind.providers.list", json!({})).await;
    assert_eq!(provider(&list, "groq")["keys"].as_array().unwrap().len(), 1);
    assert_eq!(c.request_raw("polymind.keys.remove", json!({ "provider": "groq", "label": "ghost" })).await["ok"], false);
}

#[tokio::test]
async fn test_connection_reports_auth_error_and_enable_toggle() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    c.request("polymind.keys.add", json!({ "provider": "groq", "apiKey": "bad_key_0123456789abcdef" })).await;
    let r = c.request("polymind.providers.test", json!({ "provider": "groq" })).await;
    assert_eq!(r["ok"], false);
    assert_eq!(r["provider"]["health"], "auth_error");
    assert!(r["error"].as_str().unwrap().contains("invalid"));
    let off = c.request("polymind.providers.setEnabled", json!({ "provider": "groq", "enabled": false })).await;
    assert_eq!(off["enabled"], false);
    assert_eq!(c.request_raw("polymind.providers.setEnabled", json!({ "provider": "groq" })).await["ok"], false);
}

#[tokio::test]
async fn custom_endpoint_and_models_catalog() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let r = c.request("polymind.providers.saveCustom", json!({ "id": "my-lab", "displayName": "My lab", "baseUrl": "http://localhost:5555/v1", "models": ["qwen-7b", "llama-8b"] })).await;
    assert_eq!(r["tier"], "local");
    assert_eq!(r["builtin"], false);
    for bad in [json!({ "id": "groq", "baseUrl": "https://x.example/v1" }), json!({ "id": "bad id", "baseUrl": "https://x.example/v1" }), json!({ "id": "x", "baseUrl": "ftp://x" })] {
        assert_eq!(c.request_raw("polymind.providers.saveCustom", bad).await["ok"], false);
    }
    let models = c.request("polymind.models.list", json!({})).await;
    let list = models["models"].as_array().unwrap();
    assert!(list.len() > 60, "catalog models missing: {}", list.len());
    let q = list.iter().find(|m| m["ref"] == "my-lab/qwen-7b").expect("custom model listed");
    assert_eq!(q["kind"], "local");
    assert!(list.iter().any(|m| m["kind"] == "free") && list.iter().any(|m| m["kind"] == "subscription") && list.iter().any(|m| m["kind"] == "paid"));
    assert_eq!(c.request("polymind.providers.deleteCustom", json!({ "id": "my-lab" })).await["deleted"], true);
    assert_eq!(c.request_raw("polymind.providers.deleteCustom", json!({ "id": "groq" })).await["ok"], false);
}

#[tokio::test]
async fn defaults_aliases_and_routing_roundtrip() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;

    let d = c.request("polymind.models.defaults.set", json!({ "model": "groq/llama-3.3-70b-versatile", "planModel": "anthropic/claude-sonnet-5-5" })).await;
    assert_eq!(d["model"]["ref"], "groq/llama-3.3-70b-versatile");
    assert_eq!(d["planModel"]["ref"], "anthropic/claude-sonnet-5-5");
    let d = c.request("polymind.models.defaults.set", json!({ "planModel": null })).await;
    assert!(d["planModel"].is_null());
    assert_eq!(c.request_raw("polymind.models.defaults.set", json!({ "model": "nonsense" })).await["ok"], false);
    let cfg = c.request("config.get", json!({})).await;
    assert!(cfg.to_string().contains("groq/llama-3.3-70b-versatile"));

    let a = c.request("polymind.aliases.list", json!({})).await;
    assert!(a["aliases"].as_array().unwrap().iter().any(|x| x["handle"] == "claude" && x["kind"] == "model"));
    assert!(a["aliases"].as_array().unwrap().iter().any(|x| x["handle"] == "free" && x["kind"] == "auto"));
    let a = c
        .request(
            "polymind.aliases.set",
            json!({ "aliases": [
                { "handle": "@Fast", "kind": "model", "target": "groq/llama-3.1-8b-instant", "fallbacks": ["ovh/gpt-oss-120b"] },
                { "handle": "cheap", "kind": "auto", "tags": ["free", "fast"] },
            ] }),
        )
        .await;
    let list = a["aliases"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["handle"], "fast");
    assert_eq!(list[0]["fallbacks"][0], "ovh/gpt-oss-120b");
    assert_eq!(list[1]["tags"], json!(["free", "fast"]));
    for bad in [
        json!({ "aliases": [{ "handle": "a b", "target": "x/y" }] }),
        json!({ "aliases": [{ "handle": "a", "target": "x/y" }, { "handle": "A", "target": "x/z" }] }),
        json!({ "aliases": [{ "handle": "a", "target": "nonsense" }] }),
    ] {
        assert_eq!(c.request_raw("polymind.aliases.set", bad).await["ok"], false);
    }
    let a = c.request("polymind.aliases.reset", json!({})).await;
    assert!(a["aliases"].as_array().unwrap().len() >= 14);

    let r = c.request("polymind.routing.set", json!({ "prefs": { "sort": "throughput", "freeOnly": true, "ignore": ["openrouter"], "allowFallbacks": false } })).await;
    assert_eq!(r["prefs"]["sort"], "throughput");
    assert_eq!(r["prefs"]["freeOnly"], true);
    assert_eq!(r["prefs"]["allowFallbacks"], false);
    assert_eq!(c.request_raw("polymind.routing.set", json!({ "prefs": { "sort": "sideways" } })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.routing.set", json!({ "prefs": { "maxPriceInput": -1 } })).await["ok"], false);
}

#[tokio::test]
async fn presets_are_chat_picker_targets() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let saved = c
        .request(
            "polymind.routing.presets.save",
            json!({ "slug": "cheap-fast", "name": "Cheap and fast", "models": ["groq/llama-3.3-70b-versatile", "ovh/gpt-oss-120b"], "routing": { "sort": "latency", "freeOnly": true }, "temperature": 0.3 }),
        )
        .await;
    assert_eq!(saved["preset"]["version"], 1);
    let again = c.request("polymind.routing.presets.save", json!({ "slug": "cheap-fast", "name": "Cheap and fast", "models": ["groq/llama-3.3-70b-versatile"] })).await;
    assert_eq!(again["preset"]["version"], 2);
    assert_eq!(c.request_raw("polymind.routing.presets.save", json!({ "slug": "bad slug", "models": ["a/b"] })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.routing.presets.save", json!({ "slug": "empty", "models": [] })).await["ok"], false);

    let picker = c.request("models.list", json!({})).await;
    assert!(picker["models"].as_array().unwrap().iter().any(|m| m["provider"] == "preset" && m["id"] == "cheap-fast"), "preset missing from the chat model picker");

    let routing = c.request("polymind.routing.get", json!({})).await;
    assert_eq!(routing["presets"].as_array().unwrap().len(), 1);
    c.request("polymind.routing.presets.delete", json!({ "slug": "cheap-fast" })).await;
    assert!(c.request("polymind.routing.presets.list", json!({})).await["presets"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn cli_detection_shape() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let cli = c.request("polymind.cli.detect", json!({})).await;
    let list = cli["clis"].as_array().unwrap();
    assert!(list.len() >= 7, "claude, codex, gemini, agy, grok, qwen, copilot");
    for e in list {
        assert!(e["installed"].is_boolean());
        assert!(e["loginSteps"].as_array().is_some_and(|s| !s.is_empty()), "{} has no login steps", e["command"]);
    }
    assert!(list.iter().any(|e| e["command"] == "claude" && e["loginSteps"][0] == "claude auth login"));
}

#[tokio::test]
async fn config_writes_keep_alias_fallbacks() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    c.request("polymind.aliases.set", json!({ "aliases": [{ "handle": "fast", "target": "groq/llama-3.1-8b-instant", "fallbacks": ["ovh/gpt-oss-120b"] }] })).await;
    // An unrelated settings write (the UI language) goes through the whole config document.
    let hash = c.request("config.get", json!({})).await["hash"].as_str().unwrap().to_string();
    c.request("config.patch", json!({ "raw": "{\"ui\":{\"prefs\":{\"locale\":\"tr\"}}}", "baseHash": hash })).await;
    let a = c.request("polymind.aliases.list", json!({})).await;
    assert_eq!(a["aliases"][0]["fallbacks"], json!(["ovh/gpt-oss-120b"]), "{a}");
    // Editing aliases through the document normalises handles and refuses bad ones.
    let hash = c.request("config.get", json!({})).await["hash"].as_str().unwrap().to_string();
    let bad = c.request_raw("config.patch", json!({ "raw": "{\"polymind\":{\"aliases\":{\"a b\":\"x/y\"}}}", "baseHash": hash })).await;
    assert_eq!(bad["ok"], false);
}

#[tokio::test]
async fn auth_set_api_key_follows_the_key_rules() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let cli = c.request("polymind.providers.list", json!({})).await["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["auth"] == "cli_login")
        .map(|p| p["id"].as_str().unwrap().to_string())
        .expect("a CLI provider in the catalog");
    for params in [
        json!({ "provider": "groq", "apiKey": "gsk-AAAAAAAAAAAAAAAAAAAA", "profileId": "env" }),
        json!({ "provider": "groq", "apiKey": "gsk-AAAA AAAA" }),
        json!({ "provider": "no-such-provider", "apiKey": "gsk-AAAAAAAAAAAAAAAAAAAA" }),
        json!({ "provider": cli, "apiKey": "gsk-AAAAAAAAAAAAAAAAAAAA" }),
    ] {
        let r = c.request_raw("models.authSetApiKey", params.clone()).await;
        assert_eq!(r["ok"], false, "{params}");
        assert!(!r.to_string().contains("gsk-AAAA"), "an error must not echo the key: {r}");
    }
    let ok = c.request("models.authSetApiKey", json!({ "provider": "groq", "apiKey": "gsk-AAAAAAAAAAAAAAAAAAAA" })).await;
    assert_eq!(ok["profileId"], "key-1");
    c.event("polymind.accounts.changed").await;
}

#[tokio::test]
async fn user_prefs_are_bounded_but_removals_make_room() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let mut many = serde_json::Map::new();
    for i in 0..256 {
        many.insert(format!("k{i}"), json!(i));
    }
    c.request("users.prefs.set", json!({ "entries": many })).await;
    let over = c.request_raw("users.prefs.set", json!({ "entries": { "extra": 1 } })).await;
    assert_eq!(over["ok"], false);
    // swapping one key for another at the limit works
    c.request("users.prefs.set", json!({ "entries": { "k0": null, "extra": 1 } })).await;
    let got = c.request("users.prefs.get", json!({ "keys": ["extra", "k0"] })).await;
    assert_eq!(got["entries"], json!({ "extra": 1 }));
    assert_eq!(c.request_raw("users.prefs.set", json!({ "entries": { "": 1 } })).await["ok"], false);
    assert_eq!(c.request_raw("users.prefs.set", json!({ "entries": { "big": "x".repeat(300 * 1024) } })).await["ok"], false);
}
