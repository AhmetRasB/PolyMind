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
    async fn chat_stream(&self, req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        // a retired model: the provider answers 410
        if req.model == "openai/gpt-oss-20b" {
            return Err(ProviderError::ModelNotFound { message: "HTTP 410: model reached its end of life".into() });
        }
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
    router: Arc<Router>,
}

async fn harness() -> Harness {
    harness_with(Router::builtin_catalog()).await
}

/// The built-in catalog with `program` as the command of every sign-in CLI, so whether they count as installed does not
/// depend on what this machine has on its PATH. The tests start no CLI.
fn catalog_with_cli(program: &std::path::Path) -> String {
    let mut c: Value = serde_json::from_str(Router::builtin_catalog()).unwrap();
    fn walk(v: &mut Value, program: &str) {
        match v {
            Value::Object(m) => m.iter_mut().for_each(|(k, v)| if k == "cliCommand" { *v = json!(program) } else { walk(v, program) }),
            Value::Array(a) => a.iter_mut().for_each(|v| walk(v, program)),
            _ => {}
        }
    }
    walk(&mut c, &program.to_string_lossy());
    c.to_string()
}

async fn harness_with(catalog: &str) -> Harness {
    harness_full(catalog, false).await
}

/// Answers every automation run without a model.
struct QuietRunner;
#[async_trait::async_trait]
impl pm_gateway::HeadlessRunner for QuietRunner {
    async fn run(&self, _prompt: &str, _target: Option<RouteTarget>, _agent: Option<&str>, _cwd: Option<std::path::PathBuf>, session_id: Option<String>) -> PmResult<(String, String)> {
        Ok((session_id.unwrap_or_default(), String::new()))
    }
}

/// `scheduler`: with automations and channels (nothing is started and no channel is switched on).
async fn harness_full(catalog: &str, scheduler: bool) -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), catalog).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let gateway = scheduler.then(|| pm_gateway::Gateway::new(router.clone(), store.clone(), Arc::new(MemorySecrets::new()), hub.event_sink(), Arc::new(QuietRunner)));
    let deps = UiDeps { engine, router: router.clone(), store: store.clone(), mcp, gateway, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, _store: store, router }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> (Client, Value) {
        Self::open_in(h, "en").await
    }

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
async fn custom_endpoints_are_local_or_remote_by_their_parsed_host() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    // a remote host that only starts with "localhost": remote, and not called paid
    let r = c.request("polymind.providers.saveCustom", json!({ "id": "far", "baseUrl": "https://localhost.example.com/v1", "models": ["m1"] })).await;
    assert_ne!(r["tier"], "local");
    // a LAN address: local
    let r = c.request("polymind.providers.saveCustom", json!({ "id": "lan", "baseUrl": "http://192.168.1.20:8000/v1", "models": ["m2"] })).await;
    assert_eq!(r["tier"], "local");
    let r = c.request("polymind.providers.saveCustom", json!({ "id": "lan6", "baseUrl": "http://[fd00::5]:8000/v1", "models": ["m3"] })).await;
    assert_eq!(r["tier"], "local");
    let models = c.request("polymind.models.list", json!({})).await;
    let list = models["models"].as_array().unwrap();
    let kind = |r: &str| list.iter().find(|m| m["ref"] == r).map(|m| m["kind"].clone()).unwrap_or(Value::Null);
    assert_eq!(kind("far/m1"), "custom");
    assert_eq!(kind("lan/m2"), "local");
    assert_eq!(kind("lan6/m3"), "local");
}

#[tokio::test]
async fn defaults_aliases_and_routing_roundtrip() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;

    let d = c.request("polymind.models.defaults.set", json!({ "model": "groq/openai/gpt-oss-120b", "planModel": "anthropic/claude-sonnet-5-5" })).await;
    assert_eq!(d["model"]["ref"], "groq/openai/gpt-oss-120b");
    assert_eq!(d["planModel"]["ref"], "anthropic/claude-sonnet-5-5");
    let d = c.request("polymind.models.defaults.set", json!({ "planModel": null })).await;
    assert!(d["planModel"].is_null());
    assert_eq!(c.request_raw("polymind.models.defaults.set", json!({ "model": "nonsense" })).await["ok"], false);
    let cfg = c.request("config.get", json!({})).await;
    assert!(cfg.to_string().contains("groq/openai/gpt-oss-120b"));

    let a = c.request("polymind.aliases.list", json!({})).await;
    assert!(a["aliases"].as_array().unwrap().iter().any(|x| x["handle"] == "claude" && x["kind"] == "model"));
    assert!(a["aliases"].as_array().unwrap().iter().any(|x| x["handle"] == "free" && x["kind"] == "auto"));
    let a = c
        .request(
            "polymind.aliases.set",
            json!({ "aliases": [
                { "handle": "@Fast", "kind": "model", "target": "groq/openai/gpt-oss-20b", "fallbacks": ["ovh/gpt-oss-120b"] },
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
            json!({ "slug": "cheap-fast", "name": "Cheap and fast", "models": ["groq/openai/gpt-oss-120b", "ovh/gpt-oss-120b"], "routing": { "sort": "latency", "freeOnly": true }, "temperature": 0.3 }),
        )
        .await;
    assert_eq!(saved["preset"]["version"], 1);
    let again = c.request("polymind.routing.presets.save", json!({ "slug": "cheap-fast", "name": "Cheap and fast", "models": ["groq/openai/gpt-oss-120b"] })).await;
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
    c.request("polymind.aliases.set", json!({ "aliases": [{ "handle": "fast", "target": "groq/openai/gpt-oss-20b", "fallbacks": ["ovh/gpt-oss-120b"] }] })).await;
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

#[tokio::test]
async fn key_labels_and_orders_are_checked_before_anything_changes() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    c.request("polymind.keys.add", json!({ "provider": "groq", "apiKey": "gsk_one_0123456789abcdef", "label": "one" })).await;
    c.request("polymind.keys.add", json!({ "provider": "groq", "apiKey": "gsk_two_0123456789abcdef", "label": " two " })).await;
    for bad in [
        json!({ "provider": "groq", "apiKey": "gsk_x_0123456789abcdef", "label": "ENV" }),
        json!({ "provider": "groq", "apiKey": "gsk_x_0123456789abcdef", "label": "a\u{200B}b" }),
        json!({ "provider": "groq", "apiKey": "gsk_x\u{0}0123456789abcdef" }),
    ] {
        assert_eq!(c.request_raw("polymind.keys.add", bad.clone()).await["ok"], false, "{bad}");
    }
    let labels = |v: &Value| provider(v, "groq")["keys"].as_array().unwrap().iter().map(|k| k["label"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let list = c.request("polymind.providers.list", json!({})).await;
    assert_eq!(labels(&list), ["one", "two"], "labels are stored trimmed");

    // a stale order (a key another window removed) changes nothing at all
    let r = c.request_raw("polymind.keys.setPriority", json!({ "provider": "groq", "order": ["two", "ghost", "one"] })).await;
    assert_eq!(r["ok"], false);
    assert_eq!(c.request_raw("polymind.keys.setPriority", json!({ "provider": "groq", "order": ["two", "two"] })).await["ok"], false);
    assert_eq!(c.request_raw("models.authOrderSet", json!({ "provider": "groq", "profileIds": ["two", "ghost"] })).await["ok"], false);
    let list = c.request("polymind.providers.list", json!({})).await;
    assert_eq!(labels(&list), ["one", "two"], "order unchanged");
    c.request("models.authOrderSet", json!({ "provider": "groq", "profileIds": ["two", "one"] })).await;
    let list = c.request("polymind.providers.list", json!({})).await;
    assert_eq!(labels(&list), ["two", "one"]);

    // the environment key is not removable from here
    assert_eq!(c.request_raw("polymind.keys.remove", json!({ "provider": "groq", "label": "env" })).await["ok"], false);
    assert_eq!(c.request_raw("models.authLogout", json!({ "provider": "groq", "profileIds": ["env"] })).await["ok"], false);

    // a logout that fails half way still reports the keys it removed to the pages
    c.events.clear();
    let r = c.request_raw("models.authLogout", json!({ "provider": "groq", "profileIds": ["one", "ghost"] })).await;
    assert_eq!(r["ok"], false);
    c.event("polymind.accounts.changed").await;
    let list = c.request("polymind.providers.list", json!({})).await;
    assert_eq!(labels(&list), ["two"]);

    // custom endpoints: the address is trimmed, a key with a line break is refused before anything is saved
    let bad = c.request_raw("polymind.providers.saveCustom", json!({ "id": "lab2", "baseUrl": "https://x.example/v1", "apiKey": "sk-a\nb" })).await;
    assert_eq!(bad["ok"], false);
    let list = c.request("polymind.providers.list", json!({})).await;
    assert!(list["providers"].as_array().unwrap().iter().all(|p| p["id"] != "lab2"), "nothing saved");
    let r = c.request("polymind.providers.saveCustom", json!({ "id": "lab2", "displayName": "  ", "baseUrl": "  https://x.example/v1/  " })).await;
    assert_eq!(r["baseUrl"], "https://x.example/v1");
    assert_eq!(r["displayName"], "lab2", "a blank name falls back to the id");
}

#[tokio::test]
async fn engine_settings_are_saved_for_the_next_start() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    c.request("polymind.models.defaults.set", json!({ "model": "groq/openai/gpt-oss-120b" })).await;
    c.request("polymind.routing.set", json!({ "prefs": { "sort": "latency" } })).await;
    c.request("polymind.aliases.set", json!({ "aliases": [{ "handle": "fast", "target": "groq/openai/gpt-oss-20b" }] })).await;
    let hash = c.request("config.get", json!({})).await["hash"].as_str().unwrap().to_string();
    c.request("config.patch", json!({ "raw": "{\"polymind\":{\"globalInstructions\":\"Kısa yanıt ver.\",\"maxTurns\":12}}", "baseHash": hash })).await;
    let saved = h._store.kv_get("app/settings").await.unwrap().expect("settings saved");
    assert_eq!(saved["defaultTarget"]["model"], "groq/openai/gpt-oss-120b", "{saved}");
    assert_eq!(saved["routing"]["sort"], "latency");
    assert_eq!(saved["aliases"][0]["handle"], "fast");
    assert_eq!(saved["globalInstructions"], "Kısa yanıt ver.");
    assert_eq!(saved["maxTurns"], 12);

    let hash = c.request("config.get", json!({})).await["hash"].as_str().unwrap().to_string();
    let huge = json!({ "polymind": { "globalInstructions": "ü".repeat(100_001) } }).to_string();
    let r = c.request_raw("config.patch", json!({ "raw": huge, "baseHash": hash })).await;
    assert_eq!(r["ok"], false, "oversized global instructions are refused");
    assert_eq!(h._store.kv_get("app/settings").await.unwrap().unwrap()["globalInstructions"], "Kısa yanıt ver.");
}

#[tokio::test]
async fn concurrent_settings_writes_do_not_undo_each_other() {
    let h = harness().await;
    let (mut a, _) = Client::open(&h).await;
    let (mut b, _) = Client::open(&h).await;
    for i in 0..8 {
        let sort = if i % 2 == 0 { "latency" } else { "throughput" };
        let raw = json!({ "polymind": { "globalInstructions": format!("round {i}") } }).to_string();
        let (pa, pb) = tokio::join!(
            // no base hash: the patch applies on top of whatever the other window just saved
            a.request("config.patch", json!({ "raw": raw })),
            b.request("polymind.routing.set", json!({ "prefs": { "sort": sort } })),
        );
        assert_eq!(pa["ok"], true);
        assert_eq!(pb["prefs"]["sort"], sort);
        let doc = a.request("config.get", json!({})).await;
        assert_eq!(doc["config"]["polymind"]["routing"]["sort"], sort, "round {i}: the routing change was lost");
        assert_eq!(doc["config"]["polymind"]["globalInstructions"], format!("round {i}"));
    }
}

#[tokio::test]
async fn profile_and_project_names_are_cleaned() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    assert_eq!(c.request_raw("users.setDisplayName", json!({ "displayName": "Ayşe\nYılmaz" })).await["ok"], false);
    let p = c.request("users.setDisplayName", json!({ "displayName": "  Ayşe Yılmaz  " })).await;
    assert_eq!(p["profile"]["displayName"], "Ayşe Yılmaz");

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_string_lossy().to_string();
    let (mut b, _) = Client::open(&h).await;
    let (r1, r2) = tokio::join!(
        c.request("projects.register", json!({ "path": path.clone(), "name": "  Ödev  " })),
        b.request("projects.register", json!({ "path": path.clone() })),
    );
    assert_eq!(r1["id"], r2["id"], "one folder, one project");
    // the same folder in other letter case (case-insensitive disks: macOS, Windows) is still one project (S2-70)
    let upper = dir.path().join("CaseTest");
    std::fs::create_dir_all(&upper).unwrap();
    let lower = dir.path().join("casetest");
    if lower.is_dir() {
        let a = c.request("projects.register", json!({ "path": upper.to_string_lossy() })).await;
        let b2 = c.request("projects.register", json!({ "path": lower.to_string_lossy() })).await;
        assert_eq!(a["id"], b2["id"], "same folder, other case");
        c.request("projects.remove", json!({ "id": a["id"] })).await;
    }
    let list = c.request("projects.list", json!({})).await;
    assert_eq!(list["projects"].as_array().unwrap().len(), 1);
    assert_eq!(c.request_raw("projects.rename", json!({ "projectId": r1["id"], "name": "   " })).await["ok"], false);
    assert_eq!(c.request_raw("projects.rename", json!({ "projectId": r1["id"], "name": "a\tb" })).await["ok"], false);
    let r = c.request("projects.rename", json!({ "projectId": r1["id"], "name": " Tez çalışması " })).await;
    assert_eq!(r["displayName"], "Tez çalışması");
}

#[tokio::test]
async fn a_model_the_provider_retired_is_listed_as_unavailable() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    c.request("polymind.keys.add", json!({ "provider": "groq", "apiKey": "gsk_test_0123456789abcdef", "label": "main" })).await;
    let t = RouteTarget::Model { model: "groq/openai/gpt-oss-20b".parse().unwrap(), fallbacks: vec![] };
    let prefs = RoutingPrefs { allow_fallbacks: false, ..serde_json::from_str("{}").unwrap() };
    let req = ChatRequest { messages: vec![], ..Default::default() };
    assert!(h.router.chat_stream(&t, &prefs, req, CancellationToken::new()).await.is_err());
    let models = c.request("polymind.models.list", json!({})).await;
    let list = models["models"].as_array().unwrap();
    let gone = list.iter().find(|m| m["ref"] == "groq/openai/gpt-oss-20b").expect("listed");
    assert_eq!(gone["unavailable"], true, "{gone}");
    assert_eq!(gone["usable"], false);
    let ok = list.iter().find(|m| m["ref"] == "groq/openai/gpt-oss-120b").expect("listed");
    assert_eq!(ok["unavailable"], false);
    assert_eq!(ok["usable"], true);
}

#[tokio::test]
async fn keys_with_invisible_characters_are_refused_with_their_own_codes() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    for (key, code) in [
        ("gsk_test_0123\u{200B}456789abcdef", "key_invisible_chars"),
        ("\u{FEFF}gsk_test_0123456789abcdef", "key_invisible_chars"),
        ("gsk_test_0123\u{2060}456789abcdef", "key_invisible_chars"),
        ("gsk test 0123456789abcdef", "key_has_spaces"),
    ] {
        for method in ["polymind.keys.add", "models.authSetApiKey"] {
            let r = c.request_raw(method, json!({ "provider": "groq", "apiKey": key, "label": "main" })).await;
            assert_eq!(r["ok"], false, "{method} {key:?}");
            assert_eq!(r["error"]["details"]["code"], code, "{method} {key:?}: {r}");
        }
    }
    let long = "k".repeat(5000);
    let r = c.request_raw("polymind.keys.add", json!({ "provider": "groq", "apiKey": long, "label": "main" })).await;
    assert_eq!(r["error"]["details"]["code"], "key_too_long", "{r}");
    assert!(r["error"]["message"].as_str().unwrap().contains("4096"));
    let status = c.request("polymind.providers.list", json!({})).await;
    assert!(!status.to_string().contains("gsk_test"), "nothing was stored");
}

#[tokio::test]
async fn adding_a_key_label_or_custom_id_twice_says_it_already_exists() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let add = json!({ "provider": "groq", "apiKey": "gsk_test_0123456789abcdef", "label": "main", "isNew": true });
    assert_eq!(c.request_raw("polymind.keys.add", add.clone()).await["ok"], true);
    let again = c.request_raw("polymind.keys.add", add).await;
    assert_eq!(again["error"]["details"]["code"], "key_exists", "{again}");
    assert!(again["error"]["message"].as_str().unwrap().contains("already exists"));
    // "replace" (no isNew) still updates the saved key
    let replace = json!({ "provider": "groq", "apiKey": "gsk_test_9999999999abcdef", "label": "main" });
    assert_eq!(c.request_raw("polymind.keys.add", replace).await["ok"], true);

    let custom = json!({ "id": "my-lab", "baseUrl": "http://localhost:5555/v1", "models": ["qwen-7b"], "isNew": true });
    assert_eq!(c.request_raw("polymind.providers.saveCustom", custom.clone()).await["ok"], true);
    let again = c.request_raw("polymind.providers.saveCustom", custom).await;
    assert_eq!(again["error"]["details"]["code"], "provider_exists", "{again}");
    let edit = json!({ "id": "my-lab", "baseUrl": "http://localhost:5556/v1", "models": ["qwen-7b"] });
    assert_eq!(c.request_raw("polymind.providers.saveCustom", edit).await["ok"], true);
}

#[tokio::test]
async fn unknown_model_refs_are_refused_when_saved() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let cases = [
        ("polymind.models.defaults.set", json!({ "model": "groq/no-such-model" })),
        ("polymind.models.defaults.set", json!({ "model": "groq/openai/gpt-oss-120b", "fallbacks": ["ghost/model"] })),
        ("polymind.models.defaults.set", json!({ "planModel": "preset/ghost" })),
        ("polymind.aliases.set", json!({ "aliases": [{ "handle": "x", "target": "groq/typo-model" }] })),
        ("polymind.routing.presets.save", json!({ "slug": "p1", "models": ["groq/openai/gpt-oss-120b", "nosuch/provider-model"] })),
    ];
    for (method, params) in cases {
        let r = c.request_raw(method, params.clone()).await;
        assert_eq!(r["error"]["details"]["code"], "unknown_model", "{method} {params}: {r}");
        assert!(r["error"]["details"]["refs"].as_array().is_some_and(|a| a.len() == 1), "{r}");
    }
    // the built-in aliases are all known, so saving the list back unchanged works
    let aliases: Vec<Value> = Router::default_aliases()
        .iter()
        .map(|a| match &a.target {
            RouteTarget::Model { model, fallbacks } => json!({ "handle": a.handle, "kind": "model", "target": model.to_string(), "fallbacks": fallbacks.iter().map(|f| f.to_string()).collect::<Vec<_>>() }),
            RouteTarget::Preset { slug } => json!({ "handle": a.handle, "kind": "preset", "target": slug }),
            RouteTarget::Auto { tags } => json!({ "handle": a.handle, "kind": "auto", "tags": tags }),
        })
        .collect();
    let r = c.request_raw("polymind.aliases.set", json!({ "aliases": aliases })).await;
    assert_eq!(r["ok"], true, "{r}");
    // known refs still save
    c.request("polymind.models.defaults.set", json!({ "model": "groq/openai/gpt-oss-120b" })).await;
    c.request("polymind.routing.presets.save", json!({ "slug": "p2", "models": ["groq/openai/gpt-oss-120b"] })).await;
    c.request("polymind.models.defaults.set", json!({ "planModel": "preset/p2" })).await;
}

#[tokio::test]
async fn the_chat_picker_marks_retired_models_and_cli_sign_in_problems() {
    // a program that certainly exists: this test itself (it is never started)
    let h = harness_with(&catalog_with_cli(&std::env::current_exe().unwrap())).await;
    let (mut c, _) = Client::open(&h).await;
    c.request("polymind.keys.add", json!({ "provider": "groq", "apiKey": "gsk_test_0123456789abcdef", "label": "main" })).await;
    let t = RouteTarget::Model { model: "groq/openai/gpt-oss-20b".parse().unwrap(), fallbacks: vec![] };
    let prefs = RoutingPrefs { allow_fallbacks: false, ..serde_json::from_str("{}").unwrap() };
    let req = ChatRequest { messages: vec![], ..Default::default() };
    assert!(h.router.chat_stream(&t, &prefs, req, CancellationToken::new()).await.is_err());
    // The router's first background listing may still be running. Its own CLI check replaces what is noted here, also
    // between the two things one answer is made of (the state of the provider, then the problem of its sign-in): note it
    // again until an answer shows both problems, not only "not available".
    let mut models = Value::Null;
    for _ in 0..800 {
        h.router.note_cli_detection("claude-cli", Some(true), Some(false), Some("sign_in_again"), None);
        h.router.note_cli_detection("codex-cli", Some(true), Some(false), Some("not_eligible"), None);
        models = c.request("models.list", json!({})).await;
        let shows = |cli: &str, problem: &str| {
            let mut of = models["models"].as_array().unwrap().iter().filter(|m| m["provider"] == cli).peekable();
            of.peek().is_some() && of.all(|m| m["cliProblem"] == problem)
        };
        if shows("claude-cli", "sign_in_again") && shows("codex-cli", "not_eligible") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let list = models["models"].as_array().unwrap();
    let find = |p: &str, id: &str| list.iter().find(|m| m["provider"] == p && m["id"] == id).unwrap_or_else(|| panic!("{p}/{id} not listed")).clone();
    let gone = find("groq", "openai/gpt-oss-20b");
    assert_eq!((gone["available"].as_bool(), gone["unavailableReason"].as_str()), (Some(false), Some("model-gone")), "{gone}");
    assert!(gone["unavailableUntil"].as_i64().unwrap() > 0);
    let ok = find("groq", "openai/gpt-oss-120b");
    assert_eq!(ok["available"], true, "{ok}");
    assert!(ok.get("unavailableReason").is_none());
    let signed_out = find("claude-cli", "sonnet");
    assert_eq!((signed_out["available"].as_bool(), signed_out["unavailableReason"].as_str()), (Some(false), Some("auth-failed")), "{signed_out}");
    assert_eq!(signed_out["cliProblem"], "sign_in_again");
    let ineligible = list.iter().find(|m| m["provider"] == "codex-cli").expect("a Codex model");
    assert_eq!((ineligible["available"].as_bool(), ineligible["unavailableReason"].as_str()), (Some(false), Some("not-eligible")), "{ineligible}");
    assert_eq!(ineligible["cliProblem"], "not_eligible");
}

/// The same without the programs: the models read "not installed", whatever this machine has.
#[tokio::test]
async fn models_of_a_missing_cli_are_not_offered() {
    let h = harness_with(&catalog_with_cli(std::path::Path::new("/polymind-test/no-such-cli"))).await;
    let (mut c, _) = Client::open(&h).await;
    h.router.note_cli_detection("claude-cli", Some(true), Some(true), None, None);
    let models = c.request("models.list", json!({})).await;
    for m in models["models"].as_array().unwrap().iter().filter(|m| m["provider"] == "claude-cli") {
        assert_eq!((m["available"].as_bool(), m["unavailableReason"].as_str()), (Some(false), Some("unsupported-runtime")), "{m}");
    }
}

/// The settings document follows the rules of the Models and Routing pages.
#[tokio::test]
async fn config_writes_keep_the_free_limit_and_check_provider_ids() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    async fn patch(c: &mut Client, doc: Value) -> Value {
        let hash = c.request("config.get", json!({})).await["hash"].clone();
        c.request_raw("config.patch", json!({ "raw": doc.to_string(), "baseHash": hash })).await
    }
    let first = c.request("polymind.models.defaults.get", json!({})).await["model"].clone();
    assert_eq!(first["target"]["tags"], json!(["free"]));
    // away from Auto and back: the free-only Auto of a fresh install, not one that takes any model
    for primary in ["groq/openai/gpt-oss-120b", "polymind/auto"] {
        assert_eq!(patch(&mut c, json!({ "agents": { "defaults": { "model": { "primary": primary }, "planModel": primary } } })).await["ok"], true);
    }
    let r = c.request("polymind.models.defaults.get", json!({})).await;
    assert_eq!(r["model"], first, "{r}");
    assert_eq!(r["planModel"]["target"]["tags"], json!(["free"]), "{r}");
    // a change next to it leaves the kind of Auto alone
    c.request("polymind.models.defaults.set", json!({ "model": { "type": "auto", "tags": ["coding"] } })).await;
    assert_eq!(patch(&mut c, json!({ "agents": { "defaults": { "model": { "fallbacks": ["groq/openai/gpt-oss-120b"] } } } })).await["ok"], true);
    assert_eq!(c.request("polymind.models.defaults.get", json!({})).await["model"]["target"]["tags"], json!(["coding"]));

    let r = patch(&mut c, json!({ "polymind": { "routing": { "only": ["groqq"] } } })).await;
    assert_eq!((r["error"]["details"]["code"].as_str(), &r["error"]["details"]["providers"]), (Some("unknown_provider"), &json!(["groqq"])), "{r}");
    assert_eq!(patch(&mut c, json!({ "polymind": { "routing": { "only": ["GEMİNİ"] } } })).await["ok"], true);
    assert_eq!(c.request("polymind.routing.get", json!({})).await["prefs"]["only"], json!(["gemini"]));

    // a model or preset nobody knows is refused here too, and changes nothing
    let before = c.request("polymind.models.defaults.get", json!({})).await;
    for doc in [
        json!({ "agents": { "defaults": { "model": { "primary": "preset/nope" } } } }),
        json!({ "agents": { "defaults": { "model": { "primary": "groq/openai/gpt-oss-120b", "fallbacks": ["ghost/m"] } } } }),
        json!({ "agents": { "defaults": { "planModel": "groq/nope" } } }),
        json!({ "polymind": { "aliases": { "nope": "preset/nope" } } }),
    ] {
        let r = patch(&mut c, doc).await;
        assert_eq!(r["error"]["details"]["code"], "unknown_model", "{r}");
    }
    assert_eq!(c.request("polymind.models.defaults.get", json!({})).await, before);
    // a setting taken out goes back to its default
    assert_eq!(patch(&mut c, json!({ "polymind": { "maxTurns": 7 } })).await["ok"], true);
    assert_eq!(patch(&mut c, json!({ "polymind": { "maxTurns": null } })).await["ok"], true);
    assert_eq!(c.request("config.get", json!({})).await["config"]["polymind"]["maxTurns"], 60);

    // a setting nobody reads is refused instead of "saved", and a wrong type does not clear what is there
    assert_eq!(patch(&mut c, json!({ "ui": { "prefs": { "locale": "tr" } } })).await["ok"], true);
    for (doc, path) in [(json!({ "ui": 5 }), "ui"), (json!({ "nope": { "x": 1 } }), "nope"), (json!({ "polymind": { "maxTurn": 5 } }), "polymind.maxTurn")] {
        let r = patch(&mut c, doc).await;
        assert_eq!(r["error"]["details"]["issues"][0]["path"], path, "{r}");
    }
    assert_eq!(c.request("config.get", json!({})).await["config"]["ui"]["prefs"]["locale"], "tr");
}

#[tokio::test]
async fn a_new_preset_does_not_replace_a_saved_one_and_numbers_are_checked() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let first = json!({ "slug": "fast", "name": "Fast", "models": ["groq/openai/gpt-oss-120b"], "isNew": true });
    assert_eq!(c.request_raw("polymind.routing.presets.save", first.clone()).await["ok"], true);
    assert_eq!(c.request_raw("polymind.routing.presets.save", first).await["ok"], false, "same slug as a new preset");
    // editing the saved one is fine
    let edit = json!({ "slug": "fast", "name": "Faster", "models": ["groq/openai/gpt-oss-120b"], "isNew": false });
    assert_eq!(c.request_raw("polymind.routing.presets.save", edit).await["ok"], true);
    for bad in [json!({ "temperature": 99 }), json!({ "temperature": -1 }), json!({ "maxTokens": 0 })] {
        let mut p = json!({ "slug": "x", "models": ["groq/openai/gpt-oss-120b"] });
        p.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert_eq!(c.request_raw("polymind.routing.presets.save", p).await["ok"], false);
    }
    // a preset saved without routing gets the documented defaults (fallbacks on)
    let r = c.request("polymind.routing.presets.save", json!({ "slug": "plain", "models": ["groq/openai/gpt-oss-120b"] })).await;
    assert_eq!(r["preset"]["routing"]["allowFallbacks"], true, "{r}");
}

#[tokio::test]
async fn routing_provider_lists_are_normalised() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let prefs = json!({ "only": ["Groq cerebras", "GROQ"], "ignore": [" OpenRouter "], "order": [] });
    let r = c.request("polymind.routing.set", json!({ "prefs": prefs })).await;
    assert_eq!(r["prefs"]["only"], json!(["groq", "cerebras"]), "{r}");
    assert_eq!(r["prefs"]["ignore"], json!(["openrouter"]));
}

// ---------------------------------------------------------------- QA7

#[tokio::test]
async fn routing_understands_turkish_capitals_and_refuses_unknown_providers() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let r = tr.request("polymind.routing.set", json!({ "prefs": { "only": ["GEMİNİ"], "ignore": ["NVİDİA"] } })).await;
    assert_eq!((&r["prefs"]["only"], &r["prefs"]["ignore"]), (&json!(["gemini"]), &json!(["nvidia"])), "{r}");

    for list in ["only", "ignore", "order"] {
        let r = c.request_raw("polymind.routing.set", json!({ "prefs": { list: ["groq", "groqq"] } })).await;
        assert_eq!(r["error"]["details"]["code"], "unknown_provider", "{list}: {r}");
        assert_eq!(r["error"]["details"]["providers"], json!(["groqq"]));
    }
    let r = tr.request_raw("polymind.routing.set", json!({ "prefs": { "only": ["groqq"] } })).await;
    assert!(r["error"]["message"].as_str().unwrap().starts_with("bilinmeyen sağlayıcı: groqq"), "{r}");
    let r = c.request_raw("polymind.routing.set", json!({ "prefs": { "only": ["\u{202E}groq"] } })).await;
    assert_eq!(r["ok"], false);
    let many: Vec<String> = (0..20_000).map(|i| format!("p{i}")).collect();
    assert_eq!(c.request_raw("polymind.routing.set", json!({ "prefs": { "only": many } })).await["ok"], false);
    let r = c.request_raw("polymind.routing.presets.save", json!({ "slug": "p", "models": ["groq/openai/gpt-oss-120b"], "routing": { "only": ["groqq"] } })).await;
    assert_eq!(r["error"]["details"]["code"], "unknown_provider", "{r}");
    assert_eq!(c.request("polymind.routing.get", json!({})).await["prefs"]["only"], json!(["gemini"]), "refused saves change nothing");

    // a deleted provider an older version left in the list does not lock the form
    c.request("polymind.providers.saveCustom", json!({ "id": "lab", "baseUrl": "http://localhost:5555/v1", "models": ["m"] })).await;
    c.request("polymind.routing.set", json!({ "prefs": { "ignore": ["lab"] } })).await;
    h.router.delete_custom_provider("lab").await.unwrap();
    let r = c.request("polymind.routing.set", json!({ "prefs": { "ignore": ["lab"], "freeOnly": true } })).await;
    assert_eq!(r["prefs"]["freeOnly"], true);
}

#[tokio::test]
async fn picking_auto_again_keeps_the_free_limit() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let first = c.request("polymind.models.defaults.get", json!({})).await["model"].clone();
    assert_eq!(first["target"]["tags"], json!(["free"]));
    c.request("polymind.models.defaults.set", json!({ "model": "groq/openai/gpt-oss-120b" })).await;
    let r = c.request("polymind.models.defaults.set", json!({ "model": first["ref"] })).await;
    assert_eq!(r["model"], first, "{r}");
    // an Auto the user set up otherwise is not changed by picking Auto
    let any = json!({ "type": "auto", "tags": ["coding"] });
    c.request("polymind.models.defaults.set", json!({ "model": any })).await;
    let r = c.request("polymind.models.defaults.set", json!({ "model": "polymind/auto" })).await;
    assert_eq!(r["model"]["target"]["tags"], json!(["coding"]), "{r}");
}

#[tokio::test]
async fn two_windows_adding_one_label_do_not_both_succeed() {
    let h = harness().await;
    let (mut a, _) = Client::open(&h).await;
    let (mut b, _) = Client::open(&h).await;
    for i in 0..8 {
        let add = |k: &str| json!({ "provider": "sambanova", "apiKey": format!("fake-qa-{k}-{i}"), "label": format!("dbl{i}"), "isNew": true });
        let (ra, rb) = tokio::join!(a.request_raw("polymind.keys.add", add("one")), b.request_raw("polymind.keys.add", add("two")));
        let ok = [&ra, &rb].iter().filter(|r| r["ok"] == true).count();
        assert_eq!(ok, 1, "{ra} {rb}");
        let refused = if ra["ok"] == true { &rb } else { &ra };
        assert_eq!(refused["error"]["details"]["code"], "key_exists", "{refused}");
    }
    // unnamed keys (the setup wizard) all get their own name
    let add = |k: &str| json!({ "provider": "mistral", "apiKey": format!("fake-qa-{k}"), "isNew": true });
    let (ra, rb) = tokio::join!(a.request("polymind.keys.add", add("one")), b.request("polymind.keys.add", add("two")));
    assert_ne!(ra["key"]["label"], rb["key"]["label"]);
}

#[tokio::test]
async fn deleting_a_preset_in_use_puts_the_defaults_back_to_auto() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut other, _) = Client::open(&h).await;
    for slug in ["gone", "kept"] {
        c.request("polymind.routing.presets.save", json!({ "slug": slug, "models": ["groq/openai/gpt-oss-20b"] })).await;
    }
    c.request("polymind.models.defaults.set", json!({ "model": "preset/gone", "planModel": "preset/gone" })).await;
    let r = c.request("polymind.routing.presets.delete", json!({ "slug": "kept" })).await;
    assert_eq!(r["defaultsReset"], json!([]));
    assert_eq!(c.request("polymind.models.defaults.get", json!({})).await["model"]["ref"], "preset/gone");
    other.request("polymind.models.defaults.get", json!({})).await;
    other.events.clear();

    let r = c.request("polymind.routing.presets.delete", json!({ "slug": "gone" })).await;
    assert_eq!(r["defaultsReset"], json!(["model", "planModel"]), "{r}");
    let d = c.request("polymind.models.defaults.get", json!({})).await;
    assert_eq!(d["model"]["target"], json!({ "type": "auto", "tags": ["free"] }), "{d}");
    assert!(d["planModel"].is_null());
    other.event("config.changed").await;
    let saved = h._store.kv_get("app/settings").await.unwrap().unwrap();
    assert_eq!(saved["defaultTarget"]["type"], "auto", "also after a restart: {saved}");

    for slug in ["gone", "nope", "../../etc"] {
        let r = c.request_raw("polymind.routing.presets.delete", json!({ "slug": slug })).await;
        assert_eq!(r["error"]["details"]["code"], "not_found", "{slug}: {r}");
    }
}

/// qa9 B 2: the default model of a deleted server would fail every new chat.
#[tokio::test]
async fn deleting_a_custom_provider_in_use_puts_the_defaults_back_to_auto() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    c.request("polymind.providers.saveCustom", json!({ "id": "lab", "baseUrl": "http://localhost:5555/v1", "models": ["m"] })).await;
    c.request("polymind.models.defaults.set", json!({ "model": "lab/m", "planModel": "lab/m" })).await;
    let r = c.request("polymind.providers.deleteCustom", json!({ "id": "lab" })).await;
    assert_eq!(r["defaultsReset"], json!(["model", "planModel"]));
    let d = c.request("polymind.models.defaults.get", json!({})).await;
    assert_eq!((&d["model"]["target"]["tags"], &d["planModel"]), (&json!(["free"]), &Value::Null), "{d}");
}

/// qa11 A 1: left in an "only" list, a deleted server fails every chat; the same goes for fallbacks, aliases and presets.
#[tokio::test]
async fn deleting_a_custom_provider_takes_it_out_of_every_setting() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut other, _) = Client::open(&h).await;
    let groq = "groq/openai/gpt-oss-120b";
    for id in ["lab", "lab2"] {
        c.request("polymind.providers.saveCustom", json!({ "id": id, "baseUrl": "http://localhost:5555/v1", "models": ["m"] })).await;
    }
    c.request("polymind.routing.set", json!({ "prefs": { "only": ["LAB"], "ignore": ["lab2"], "order": ["groq", "lab", "lab2"] } })).await;
    c.request("polymind.routing.presets.save", json!({ "slug": "mixed", "models": ["lab/m", groq], "routing": { "only": ["lab", "groq"] } })).await;
    c.request("polymind.routing.presets.save", json!({ "slug": "dead", "models": ["lab/m"] })).await;
    c.request("polymind.routing.presets.save", json!({ "slug": "other", "models": ["lab2/m"] })).await;
    c.request("polymind.models.defaults.set", json!({ "model": groq, "fallbacks": ["lab/m", "lab2/m"], "planModel": "preset/dead" })).await;
    let alias = |h: &str, t: &str, f: Value| json!({ "handle": h, "target": t, "fallbacks": f });
    c.request("polymind.aliases.set", json!({ "aliases": [alias("next", "lab/m", json!([groq])), alias("tail", groq, json!(["lab/m"])), alias("only", "lab/m", json!([])), alias("near", "lab2/m", json!([]))] })).await;
    other.request("polymind.routing.get", json!({})).await;
    other.events.clear();

    let r = c.request("polymind.providers.deleteCustom", json!({ "id": "lab" })).await;
    assert_eq!(
        r,
        json!({
            "id": "lab", "deleted": true, "defaultsReset": ["planModel"], "routingCleaned": ["only", "order"], "fallbacksCleaned": ["model"],
            "aliasesChanged": ["next", "tail"], "aliasesRemoved": ["only"], "presetsChanged": ["mixed"], "presetsWithoutModel": ["dead"],
            "automationsUsing": [], "channelsUsing": [], "templatesUsing": [], "agentsUsing": [],
            "councilProjectsUsing": [], "councilPinsUsing": [],
        })
    );
    let routing = c.request("polymind.routing.get", json!({})).await;
    let p = &routing["prefs"];
    assert_eq!((&p["only"], &p["ignore"], &p["order"]), (&json!([]), &json!(["lab2"]), &json!(["groq", "lab2"])), "a longer id is another provider");
    let preset = |slug: &str| routing["presets"].as_array().unwrap().iter().find(|p| p["slug"] == slug).unwrap().clone();
    assert_eq!((&preset("mixed")["models"], &preset("mixed")["routing"]["only"]), (&json!([groq]), &json!(["groq"])));
    assert_eq!(preset("dead")["models"], json!(["lab/m"]), "kept for the user to edit");
    let d = c.request("polymind.models.defaults.get", json!({})).await;
    assert_eq!(d["model"]["target"]["fallbacks"], json!(["lab2/m"]), "{d}");
    let a = c.request("polymind.aliases.list", json!({})).await;
    let rows: Vec<(&str, &str, usize)> = a["aliases"].as_array().unwrap().iter().map(|a| (a["handle"].as_str().unwrap(), a["target"].as_str().unwrap(), a["fallbacks"].as_array().unwrap().len())).collect();
    assert_eq!(rows, [("next", groq, 0), ("tail", groq, 0), ("near", "lab2/m", 0)]);

    // other windows hear of it, and it is the same after a restart
    loop {
        if other.event("config.changed").await["payload"]["paths"].as_array().unwrap().contains(&json!("polymind.routing")) {
            break;
        }
    }
    let saved = h._store.kv_get("app/settings").await.unwrap().unwrap();
    assert_eq!((&saved["routing"]["only"], saved["aliases"].as_array().unwrap().len()), (&json!([]), 3), "{saved}");
    assert!(!saved.to_string().contains("lab/m"), "{saved}");
    // what the page has now can be saved again
    c.request("polymind.routing.set", json!({ "prefs": p })).await;
}

/// qa13 A 5: what is saved with a model of its own keeps it, and the answer says where.
#[tokio::test]
async fn deleting_a_custom_provider_names_what_still_uses_it() {
    let h = harness_full(Router::builtin_catalog(), true).await;
    let (mut c, _) = Client::open(&h).await;
    for id in ["lab", "lab2"] {
        c.request("polymind.providers.saveCustom", json!({ "id": id, "baseUrl": "http://localhost:5555/v1", "models": ["m"] })).await;
    }
    c.request("polymind.routing.presets.save", json!({ "slug": "dead", "models": ["lab/m"] })).await;
    c.request("polymind.routing.presets.save", json!({ "slug": "mixed", "models": ["lab/m", "groq/openai/gpt-oss-120b"] })).await;
    for (name, model) in [("Özet", "lab/m"), ("By preset", "preset/dead"), ("Goes on", "preset/mixed"), ("Near", "lab2/m"), ("Free", "polymind/free")] {
        c.request("cron.add", json!({ "name": name, "schedule": { "kind": "every", "everyMs": 3_600_000 }, "sessionTarget": "isolated", "payload": { "kind": "agentTurn", "message": "hi", "model": model } })).await;
        c.request("polymind.channels.save", json!({ "kind": "telegram", "name": format!("{name} bot"), "enabled": false, "model": model })).await;
        c.request("polymind.templates.save", json!({ "name": format!("{name} text"), "prompt": "x", "model": model })).await;
    }
    c.request("polymind.templates.save", json!({ "name": "No model", "prompt": "x" })).await;
    let agent: AgentProfile = serde_json::from_value(json!({ "id": "a1", "handle": "helper", "name": "Helper", "target": { "type": "model", "model": "lab/m" } })).unwrap();
    h._store.upsert_agent(&agent).await.unwrap();

    let r = c.request("polymind.providers.deleteCustom", json!({ "id": "lab" })).await;
    assert_eq!(r["automationsUsing"], json!(["By preset", "Özet"]), "{r}");
    assert_eq!(r["channelsUsing"], json!(["By preset bot", "Özet bot"]), "{r}");
    assert_eq!(r["templatesUsing"], json!(["By preset text", "Özet text"]), "{r}");
    assert_eq!(r["agentsUsing"], json!(["Helper"]), "{r}");
    // nothing of theirs was changed
    let jobs = c.request("cron.list", json!({})).await;
    assert_eq!(jobs["jobs"].as_array().unwrap().iter().find(|j| j["name"] == "Özet").unwrap()["payload"]["model"], "lab/m", "{jobs}");
}

/// qa11 A 6 and 7: ids and addresses with parts nobody can see, routing settings nobody reads.
#[tokio::test]
async fn unseen_characters_and_unknown_routing_settings_are_refused_with_codes() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let custom = |url: &str, model: &str| json!({ "id": "lab", "baseUrl": url, "models": [model] });
    let local = "http://localhost:5555/v1";
    for bad in ["m\u{301}\u{301} \u{301}", "\u{301}", "org/\u{301}", "a\u{200B}b"] {
        let r = c.request_raw("polymind.providers.saveCustom", custom(local, bad)).await;
        assert_eq!(r["error"]["details"]["code"], "bad_model_name", "{bad:?}: {r}");
    }
    for bad in ["https://ex.inva\u{202E}lid/v1", "https://ex.invalid/\u{200B}v1"] {
        let r = tr.request_raw("polymind.providers.saveCustom", custom(bad, "m")).await;
        assert_eq!(r["error"]["details"]["code"], "url_hidden_chars", "{r}");
        assert!(r["error"]["message"].as_str().unwrap().starts_with("adreste görünmeyen"), "{r}");
    }
    let r = c.request_raw("polymind.providers.saveCustom", custom("ftp://ex.invalid", "m")).await;
    assert_eq!(r["error"]["details"]["code"], "url_invalid", "{r}");
    // letters with their marks written apart (file names on macOS) and names with spaces stay possible
    c.request("polymind.providers.saveCustom", custom(local, "Tu\u{308}rkc\u{327}e Model.gguf")).await;

    // an address an older version saved is shown with its hidden characters written out
    let old: ProviderConfig = serde_json::from_value(json!({ "id": "old", "displayName": "Old", "kind": "openai_compatible", "tier": "paid", "auth": "none", "baseUrl": "https://ex.inva\u{202E}lid/v1" })).unwrap();
    h.router.save_custom_provider(old).await.unwrap();
    let list = c.request("polymind.providers.list", json!({})).await;
    assert_eq!(provider(&list, "old")["baseUrl"], "https://ex.inva\\u{202E}lid/v1");

    for (prefs, path) in [(json!({ "zz": 1 }), "polymind.routing.zz"), (json!({ "sort": "sideways" }), "polymind.routing.sort"), (json!({ "maxPriceInput": -1 }), "polymind.routing.maxPriceInput"), (json!([]), "polymind.routing")] {
        let r = tr.request_raw("polymind.routing.set", json!({ "prefs": prefs })).await;
        let e = &r["error"];
        assert_eq!((e["details"]["code"].as_str(), e["details"]["issues"][0]["path"].as_str()), (Some("invalid_config"), Some(path)), "{r}");
        assert!(e["message"].as_str().unwrap().starts_with("geçersiz yönlendirme ayarı"), "{r}");
    }
    let preset = |extra: Value| {
        let mut p = json!({ "slug": "x", "models": ["groq/openai/gpt-oss-120b"] });
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    let r = c.request_raw("polymind.routing.presets.save", preset(json!({ "routing": { "zz": 1 } }))).await;
    assert_eq!(r["error"]["details"]["issues"][0]["path"], "routing.zz", "{r}");
    let r = tr.request_raw("polymind.routing.presets.save", preset(json!({ "maxTokens": 1.5 }))).await;
    assert_eq!(r["error"]["details"]["code"], "bad_number", "{r}");
    assert!(r["error"]["message"].as_str().unwrap().contains("tam sayı"), "{r}");
    // everything the server itself gives out can be sent back
    let prefs = c.request("polymind.routing.get", json!({})).await["prefs"].clone();
    c.request("polymind.routing.set", json!({ "prefs": prefs })).await;
}

/// qa9 B 1: an alias whose preset or server is gone does not stop the other rows from being saved.
#[tokio::test]
async fn an_alias_of_a_deleted_preset_does_not_block_the_others() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let model = "groq/openai/gpt-oss-120b";
    c.request("polymind.routing.presets.save", json!({ "slug": "gone", "models": [model] })).await;
    let dead = json!({ "handle": "dead", "kind": "preset", "target": "gone" });
    c.request("polymind.aliases.set", json!({ "aliases": [dead] })).await;
    c.request("polymind.routing.presets.delete", json!({ "slug": "gone" })).await;
    let r = c.request("polymind.aliases.set", json!({ "aliases": [dead, { "handle": "yeni", "target": model }] })).await;
    assert_eq!(r["aliases"].as_array().unwrap().len(), 2);
    // a new row with the dead target is still refused, and the error names the row
    let r = c.request_raw("polymind.aliases.set", json!({ "aliases": [dead, { "handle": "yeni", "kind": "preset", "target": "gone" }] })).await;
    assert_eq!((r["error"]["details"]["code"].as_str(), r["error"]["details"]["field"].as_str()), (Some("unknown_model"), Some("alias @yeni")), "{r}");
}

#[tokio::test]
async fn custom_providers_refuse_reserved_ids_and_passwords_in_the_address() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    for id in ["polymind", "Preset", "auto", ".", ".."] {
        let r = c.request_raw("polymind.providers.saveCustom", json!({ "id": id, "baseUrl": "http://127.0.0.1:9/v1", "models": ["m"], "isNew": true })).await;
        assert_eq!(r["error"]["details"]["code"], "provider_id_reserved", "{id}: {r}");
    }
    let r = c.request_raw("polymind.providers.saveCustom", json!({ "id": "lab", "baseUrl": "https://user:fakepass@example.com/v1" })).await;
    assert_eq!(r["error"]["details"]["code"], "url_has_password", "{r}");
    assert!(!r.to_string().contains("fakepass"));

    // one saved by an older version is not shown
    let old: ProviderConfig = serde_json::from_value(json!({ "id": "old", "displayName": "Old", "kind": "openai_compatible", "tier": "paid", "auth": "none", "baseUrl": "https://user:fakepass@example.com/v1" })).unwrap();
    h.router.save_custom_provider(old).await.unwrap();
    let list = c.request("polymind.providers.list", json!({})).await;
    assert!(!list.to_string().contains("fakepass"));
    assert_eq!(provider(&list, "old")["baseUrl"], json!(pm_mcp::mask_url("https://user:fakepass@example.com/v1")));
    // a key in the query is as visible as a password, and the mask is not an address
    for bad in ["https://example.com/v1?api_key=fakepass", provider(&list, "old")["baseUrl"].as_str().unwrap()] {
        let r = c.request_raw("polymind.providers.saveCustom", json!({ "id": "lab", "baseUrl": bad })).await;
        assert_eq!(r["error"]["details"]["code"], "url_has_password", "{r}");
    }
}

#[tokio::test]
async fn the_secrets_page_shows_when_the_current_key_was_set() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let stamp = "polymind/secrets/updated/mistral/s1";
    let old = json!(1_000);
    let add = json!({ "provider": "mistral", "apiKey": "fake-qa-sec1", "label": "s1", "isNew": true });
    for (method, params) in [
        ("polymind.keys.remove", json!({ "provider": "mistral", "label": "s1" })),
        ("polymind.secrets.remove", json!({ "provider": "mistral", "label": "s1" })),
        ("models.authLogout", json!({ "provider": "mistral" })),
    ] {
        c.request("polymind.secrets.set", add.clone()).await;
        h._store.kv_set(stamp, &old).await.unwrap();
        c.request(method, params).await;
        assert_eq!(h._store.kv_get(stamp).await.unwrap(), None, "{method} leaves no old time");
        c.request("polymind.keys.add", add.clone()).await;
        let list = c.request("polymind.secrets.list", json!({})).await;
        let at = provider_row(&list, "mistral")["keys"][0]["updatedAt"].as_i64();
        assert!(at.is_some_and(|t| t > 1_000), "{method}: {at:?}");
        c.request("polymind.keys.remove", json!({ "provider": "mistral", "label": "s1" })).await;
    }
    // replacing a key on the Accounts side updates the time too
    c.request("polymind.keys.add", add).await;
    h._store.kv_set(stamp, &old).await.unwrap();
    c.request("models.authSetApiKey", json!({ "provider": "mistral", "apiKey": "fake-qa-sec2", "profileId": "s1" })).await;
    assert_ne!(h._store.kv_get(stamp).await.unwrap(), Some(old));
    // "Replace" does not bring back a key another window removed
    let r = c.request_raw("polymind.keys.add", json!({ "provider": "mistral", "apiKey": "fake-qa-sec3", "label": "ghost", "replace": true })).await;
    assert_eq!(r["error"]["details"]["code"], "not_found", "{r}");
}

fn provider_row<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["providers"].as_array().unwrap().iter().find(|p| p["provider"] == id).unwrap()
}

#[tokio::test]
async fn a_partial_key_order_puts_the_other_keys_after_it() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    for l in ["s1", "s2", "s3"] {
        c.request("polymind.keys.add", json!({ "provider": "mistral", "apiKey": "fake-qa-order", "label": l })).await;
    }
    let order = |v: &Value| v["keys"].as_array().unwrap().iter().map(|k| (k["label"].as_str().unwrap().to_string(), k["priority"].as_i64().unwrap())).collect::<Vec<_>>();
    let r = c.request("polymind.keys.setPriority", json!({ "provider": "mistral", "order": ["s2"] })).await;
    assert_eq!(order(&r), [("s2".into(), 0), ("s1".into(), 10), ("s3".into(), 20)]);
    c.request("models.authOrderSet", json!({ "provider": "mistral", "profileIds": ["s3"] })).await;
    let list = c.request("polymind.providers.list", json!({})).await;
    assert_eq!(order(provider(&list, "mistral")), [("s3".into(), 0), ("s2".into(), 10), ("s1".into(), 20)]);
}

#[tokio::test]
async fn names_lengths_and_types_are_checked() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let model = "groq/openai/gpt-oss-120b";
    for (k, v) in [("name", "N".repeat(81)), ("description", "D".repeat(2_001)), ("systemPrompt", "S".repeat(100_001))] {
        let mut p = json!({ "slug": "x", "models": [model] });
        p[k] = json!(v);
        let r = c.request_raw("polymind.routing.presets.save", p.clone()).await;
        assert_eq!(r["error"]["details"]["code"], "text_too_long", "{k}: {}", r["error"]["message"]);
        assert!(tr.request_raw("polymind.routing.presets.save", p).await["error"]["message"].as_str().unwrap().contains("çok uzun"));
    }
    for bad in [json!({ "temperature": "1" }), json!({ "maxTokens": -5 }), json!({ "maxTokens": 1.5 }), json!({ "name": "\u{3164}" }), json!({ "name": "\u{200D}" }), json!({ "maxTokens": "9" }), json!({ "models": "abc" }), json!({ "name": 5 })] {
        let mut p = json!({ "slug": "x", "models": [model] });
        p.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert_eq!(c.request_raw("polymind.routing.presets.save", p).await["ok"], false, "{bad}");
    }
    // the UI sends null for an empty number field
    let r = c.request("polymind.routing.presets.save", json!({ "slug": "x", "name": "İş\u{202E}txt.exe\u{7}", "models": [model, model], "temperature": null, "maxTokens": null })).await;
    assert_eq!(r["preset"]["name"], "İştxt.exe");
    assert_eq!(r["preset"]["models"].as_array().unwrap().len(), 1);

    let custom = |extra: Value| {
        let mut p = json!({ "id": "lab", "baseUrl": "http://localhost:5555/v1" });
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    for bad in [
        json!({ "models": "abc" }),
        json!({ "models": [1] }),
        json!({ "models": ["\u{202E}x"] }),
        json!({ "models": ["x\u{3164}"] }),
        json!({ "displayName": "\u{3164}" }),
        json!({ "displayName": "N".repeat(81) }),
        json!({ "models": ["../../x"] }),
        json!({ "models": (0..1_001).map(|i| format!("m{i}")).collect::<Vec<_>>() }),
        json!({ "description": "D".repeat(2_001) }),
    ] {
        assert_eq!(c.request_raw("polymind.providers.saveCustom", custom(bad)).await["ok"], false);
    }
    let r = c.request("polymind.providers.saveCustom", custom(json!({ "displayName": "Sunucu İş\u{202E}gnp.exe 🚀", "models": ["dup", "dup", "org/m"] }))).await;
    assert_eq!(r["displayName"], "Sunucu İşgnp.exe 🚀");
    assert_eq!(r["modelCount"], 2);

    for bad in [json!({ "kind": "auto", "tags": ["\u{202E}"] }), json!({ "kind": "auto", "tags": ["x".repeat(5_000)] }), json!({ "kind": "auto", "tags": ["\u{3164}"] }), json!({ "target": model, "fallbacks": ["junk"] }), json!({ "target": model, "fallbacks": "a/b" }), json!({ "kind": "weird", "target": model })] {
        let mut a = json!({ "handle": "a" });
        a.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert_eq!(c.request_raw("polymind.aliases.set", json!({ "aliases": [a] })).await["ok"], false);
    }
}

#[tokio::test]
async fn keys_that_could_never_be_used_are_refused() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let r = tr.request_raw("polymind.keys.add", json!({ "provider": "sambanova", "apiKey": "fake🔑İşğ", "label": "uni" })).await;
    assert_eq!(r["error"]["details"]["code"], "key_not_ascii", "{r}");
    assert!(r["error"]["message"].as_str().unwrap().contains("API anahtarına benzemiyor"));
    assert_eq!(c.request_raw("polymind.keys.add", json!({ "provider": "sambanova", "apiKey": "fake-qa-1", "label": 5 })).await["ok"], false);
    for method in ["polymind.keys.add", "models.authSetApiKey"] {
        let r = c.request_raw(method, json!({ "provider": "ollama", "apiKey": "fake-qa-1" })).await;
        assert_eq!(r["error"]["details"]["code"], "key_not_used", "{method}: {r}");
    }
    // hosted providers that also work without a key take one (higher limits, Studio)
    c.request("polymind.keys.add", json!({ "provider": "pollinations", "apiKey": "fake-qa-1" })).await;
    // a custom server saved without a key starts to use the one added later
    c.request("polymind.providers.saveCustom", json!({ "id": "lab", "baseUrl": "http://localhost:5555/v1", "models": ["m"] })).await;
    c.request("polymind.keys.add", json!({ "provider": "lab", "apiKey": "fake-qa-1" })).await;
    let list = c.request("polymind.providers.list", json!({})).await;
    assert_eq!(provider(&list, "lab")["auth"], "api_key");
}

/// S2-203: the server is saved after the answer, so a name that save refuses must be refused before it.
#[tokio::test]
async fn config_writes_refuse_a_bad_tool_server_name_before_answering() {
    let h = harness().await;
    let (mut en, _) = Client::open_in(&h, "en").await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let before = en.request("config.get", json!({})).await;
    for (name, code, en_text, tr_text) in [
        ("b\u{202E}d", "server_name_hidden", "hidden characters", "görünmeyen karakterler"),
        ("  ", "server_name_empty", "empty name", "adı boş"),
    ] {
        // the setting next to it must not be saved either
        let doc = json!({ "polymind": { "maxTurns": 7 }, "mcp": { "servers": { name: { "command": "definitely-not-installed", "enabled": false } } } });
        for (c, text) in [(&mut en, en_text), (&mut tr, tr_text)] {
            let r = c.request_raw("config.patch", json!({ "raw": doc.to_string(), "baseHash": before["hash"] })).await;
            assert_eq!((r["ok"].as_bool(), r["error"]["details"]["code"].as_str()), (Some(false), Some(code)), "{r}");
            assert!(r["error"]["message"].as_str().unwrap().contains(text), "{r}");
            assert!(!r.to_string().contains('\u{202E}'), "the hidden character is written out: {r}");
            // config.set (the whole document) takes the same way
            let mut whole = before["config"].clone();
            whole["mcp"] = doc["mcp"].clone();
            let r = c.request_raw("config.set", json!({ "raw": whole.to_string(), "baseHash": before["hash"] })).await;
            assert_eq!(r["error"]["details"]["code"], code, "{r}");
        }
    }
    assert_eq!(en.request("config.get", json!({})).await["hash"], before["hash"], "nothing was applied");
    // a name with an emoji is fine
    let doc = json!({ "mcp": { "servers": { "\u{2764}\u{FE0F} notlar": { "command": "definitely-not-installed", "enabled": false } } } });
    en.request("config.patch", json!({ "raw": doc.to_string(), "baseHash": before["hash"] })).await;
}

/// S2-18: a key label is a name like any other: Unicode letters pass, what cannot be seen is refused with a code.
#[tokio::test]
async fn key_labels_take_unicode_letters_and_refuse_hidden_characters() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let fake = "fake-qa-label-1";
    for l in ["kişisel", "İş anahtarı"] {
        let r = c.request("polymind.keys.add", json!({ "provider": "groq", "apiKey": fake, "label": l, "isNew": true })).await;
        assert_eq!(r["key"]["label"], l);
    }
    // the second way to save a key, and the Secrets page's Replace
    assert_eq!(c.request("models.authSetApiKey", json!({ "provider": "mistral", "apiKey": fake, "profileId": "yedek ğ" })).await["profileId"], "yedek ğ");
    c.request("polymind.secrets.set", json!({ "provider": "groq", "apiKey": "fake-qa-label-2", "label": "kişisel", "replace": true })).await;
    let again = c.request_raw("polymind.keys.add", json!({ "provider": "groq", "apiKey": fake, "label": "kişisel", "isNew": true })).await;
    assert_eq!(again["error"]["details"]["code"], "key_exists", "{again}");

    // the time a key was set is found again, order and removal work by the same label
    let list = c.request("polymind.secrets.list", json!({})).await;
    let groq = list["providers"].as_array().unwrap().iter().find(|p| p["provider"] == "groq").unwrap();
    let key = groq["keys"].as_array().unwrap().iter().find(|k| k["label"] == "kişisel").unwrap();
    assert!(key["updatedAt"].is_i64(), "{key}");
    c.request("polymind.keys.setPriority", json!({ "provider": "groq", "order": ["İş anahtarı", "kişisel"] })).await;
    c.request("polymind.keys.remove", json!({ "provider": "groq", "label": "kişisel" })).await;
    let list = c.request("polymind.secrets.list", json!({})).await;
    let groq = list["providers"].as_array().unwrap().iter().find(|p| p["provider"] == "groq").unwrap();
    assert_eq!(groq["keys"].as_array().unwrap().iter().map(|k| k["label"].as_str().unwrap()).collect::<Vec<_>>(), ["İş anahtarı"]);

    let (mut tr, _) = Client::open_in(&h, "tr").await;
    for l in ["wo\u{200B}rk", "\u{202E}krow", "\u{3164}", "ENV", &"ş".repeat(41)] {
        let r = tr.request_raw("polymind.keys.add", json!({ "provider": "groq", "apiKey": fake, "label": l })).await;
        assert_eq!(r["error"]["details"]["code"], "key_label_invalid", "{l:?}: {r}");
        assert!(r["error"]["message"].as_str().unwrap().contains("Anahtarın adı"), "{r}");
    }
}

/// qa13 C 4: "ş" typed as one character or as two gives one name, on every way to save a key.
#[tokio::test]
async fn key_labels_that_look_the_same_are_one_label() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut other, _) = Client::open(&h).await;
    let (one, two) = ("kişisel", "kis\u{327}isel");
    let add = |label: &str, key: &str| json!({ "provider": "groq", "apiKey": key, "label": label, "isNew": true });
    c.request("polymind.keys.add", add(one, "fake-qa-look-1")).await;
    let r = c.request_raw("polymind.keys.add", add(two, "fake-qa-look-2")).await;
    assert_eq!(r["error"]["details"]["code"], "key_exists", "{r}");

    // replacing by the other spelling replaces that key and keeps its name
    let r = c.request("polymind.secrets.set", json!({ "provider": "groq", "apiKey": "fake-qa-look-3", "label": two, "replace": true })).await;
    assert!(!r.to_string().contains("fake-qa-look-3"), "{r}");
    assert_eq!(c.request("models.authSetApiKey", json!({ "provider": "groq", "apiKey": "fake-qa-look-4", "profileId": two })).await["profileId"], one);
    c.request("polymind.keys.add", add("İŞ", "fake-qa-look-5")).await;
    c.request("polymind.keys.add", add("iş", "fake-qa-look-6")).await;
    let keys = h.router.list_providers().await.into_iter().find(|s| s.config.id == "groq").unwrap().keys;
    assert_eq!(keys.iter().map(|k| k.label.as_str()).collect::<Vec<_>>(), [one, "İŞ", "iş"], "letter case still makes two names");

    // two windows at once, one spelling each
    for i in 0..8 {
        let (la, lb) = (format!("ğ{i}"), format!("g\u{306}{i}"));
        let (ra, rb) = tokio::join!(c.request_raw("polymind.keys.add", add(&la, "fake-qa-look-7")), other.request_raw("polymind.keys.add", add(&lb, "fake-qa-look-8")));
        assert_eq!([&ra, &rb].iter().filter(|r| r["ok"] == true).count(), 1, "{ra} {rb}");
    }
}

/// qa14 C 7: spaces of another kind or number make no new name. qa14 A 10: a key is found by its other spelling.
#[tokio::test]
async fn a_key_is_found_by_every_spelling_of_its_label() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let add = |label: &str| json!({ "provider": "groq", "apiKey": "fake-qa-space-1", "label": label, "isNew": true });
    let (one, two) = ("work ş1", "work\u{A0} s\u{327}1");
    c.request("polymind.keys.add", add(one)).await;
    for space in ["\u{A0}", "  ", "\u{2009}", "\u{3000}"] {
        let r = c.request_raw("polymind.keys.add", add(&format!("work{space}ş1"))).await;
        assert_eq!(r["error"]["details"]["code"], "key_exists", "{space:?} {r}");
    }
    c.request("polymind.keys.add", add("b")).await;
    let labels = || async {
        let mut keys = h.router.list_providers().await.into_iter().find(|s| s.config.id == "groq").unwrap().keys;
        keys.sort_by_key(|k| k.priority);
        keys.into_iter().map(|k| k.label).collect::<Vec<_>>()
    };

    c.request("polymind.keys.setPriority", json!({ "provider": "groq", "order": ["b", two] })).await;
    assert_eq!(labels().await, ["b", one]);
    c.request("polymind.keys.setPriority", json!({ "provider": "groq", "label": two, "priority": -5 })).await;
    assert_eq!(labels().await, [one, "b"]);
    c.request("models.authOrderSet", json!({ "provider": "groq", "profileIds": ["b", two] })).await;
    assert_eq!(labels().await, ["b", one]);
    let r = c.request_raw("polymind.keys.setPriority", json!({ "provider": "groq", "order": [one, two] })).await;
    assert_eq!(r["ok"], false, "two spellings of one key: {r}");

    let r = c.request("polymind.keys.remove", json!({ "provider": "groq", "label": two })).await;
    assert_eq!(r["label"], one);
    assert_eq!(labels().await, ["b"]);
    c.request("polymind.keys.add", add(one)).await;
    let r = c.request("models.authLogout", json!({ "provider": "groq", "profileIds": [two, one] })).await;
    assert_eq!(r["removedProfiles"], json!([one]));
    assert_eq!(labels().await, ["b"]);
}

/// S2-249: the answer names the key that was removed, and a refused name is worded in the language of the window.
#[tokio::test]
async fn secrets_answer_with_the_saved_label_in_the_language_of_the_window() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let (one, two) = ("work ş1", "work\u{A0}s\u{327}1");
    let add = |label: &str| json!({ "provider": "groq", "apiKey": "fake-qa-lang-1", "label": label, "isNew": true });
    c.request("polymind.keys.add", add(one)).await;
    for label in [one, two] {
        let r = c.request_raw("polymind.keys.add", add(label)).await;
        assert_eq!(r["error"]["details"]["code"], "key_exists", "{r}");
        assert!(r["error"]["message"].as_str().unwrap().contains("already exists"), "{r}");
        let r = tr.request_raw("polymind.keys.add", add(label)).await;
        assert_eq!(r["error"]["details"]["code"], "key_exists", "{r}");
        assert!(r["error"]["message"].as_str().unwrap().contains("adlı bir anahtar zaten var"), "{r}");
    }
    let r = c.request("polymind.secrets.remove", json!({ "provider": "groq", "label": two })).await;
    assert_eq!(r, json!({ "provider": "groq", "label": one, "removed": true }));
    let r = tr.request_raw("polymind.secrets.set", json!({ "provider": "groq", "apiKey": "fake-qa-lang-2", "label": one, "replace": true })).await;
    assert_eq!((r["error"]["details"]["code"].as_str(), r["error"]["message"].as_str()), (Some("not_found"), Some("Bu anahtar artık yok.")), "{r}");
}

/// S2-213: an account id in the path is a part of the address. It is not shown, and comes back when the form is saved.
#[tokio::test]
async fn a_custom_address_with_an_account_id_in_its_path_is_hidden_and_kept() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let id = "0a1b2c3d".repeat(4);
    let real = format!("https://example.invalid/client/v4/accounts/{id}/ai/v1");
    let save = |url: &str, name: &str| json!({ "id": "lab", "displayName": name, "baseUrl": url, "models": ["m"] });
    let r = c.request("polymind.providers.saveCustom", save(&real, "One")).await;
    assert!(!r.to_string().contains(&id), "{r}");
    let list = c.request("polymind.providers.list", json!({})).await;
    assert!(!list.to_string().contains(&id));
    let shown = provider(&list, "lab")["baseUrl"].as_str().unwrap().to_string();
    assert_eq!(shown, format!("https://example.invalid/client/v4/accounts/{}/ai/v1", pm_mcp::MASK));

    let address = || async { h.router.list_providers().await.into_iter().find(|s| s.config.id == "lab").map(|s| (s.config.display_name, s.config.base_url.unwrap())).unwrap() };
    c.request("polymind.providers.saveCustom", save(&shown, "Two")).await;
    assert_eq!(address().await, ("Two".to_string(), real.clone()));
    // changed around the mask, nobody knows the real address; the mask of another server is no address either
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let r = tr.request_raw("polymind.providers.saveCustom", save(&shown.replace("example", "other"), "Three")).await;
    assert_eq!(r["error"]["details"]["code"], "address_masked", "{r}");
    assert!(r["error"]["message"].as_str().unwrap().contains("adresin tamamını"), "{r}");
    let r = c.request_raw("polymind.providers.saveCustom", json!({ "id": "lab2", "baseUrl": shown })).await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(address().await, ("Two".to_string(), real));
}

/// S2-213: the same for the address of a tool server, in the list, the settings document and the edit form.
#[tokio::test]
async fn a_token_in_the_path_of_a_tool_server_is_hidden_and_kept() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let token = "aB3dE5fG7hJ9kL1mN3pQ";
    let real = format!("https://example.invalid/s/{token}/sse");
    // switched off: nothing is connected
    let doc = |url: &str, secs: u32| json!({ "raw": json!({ "mcp": { "servers": { "hooked": { "enabled": false, "transport": "sse", "url": url, "timeoutSecs": secs } } } }).to_string() });
    let r = c.request("config.patch", doc(&real, 20)).await;
    assert!(!r.to_string().contains(token), "{r}");
    let shown = format!("https://example.invalid/s/{}/sse", pm_mcp::MASK);
    let list = c.request("polymind.mcp.list", json!({})).await;
    assert!(!list.to_string().contains(token) && list.to_string().contains(&shown), "{list}");
    let conf = c.request("config.get", json!({})).await;
    assert!(!conf.to_string().contains(token), "{conf}");
    assert_eq!(conf["config"]["mcp"]["servers"]["hooked"]["url"], json!(shown));

    // sent back as shown, in the document and in the edit form (whose review shows what will be used)
    c.request("config.patch", doc(&shown, 30)).await;
    let mut edit = json!({ "name": "hooked", "url": shown, "headers": { "X-Mode": "fast" } });
    let review = c.request("polymind.mcp.updatePreview", edit.clone()).await;
    assert!(review.to_string().contains(&real), "{review}");
    (edit["confirmed"], edit["confirmedCommand"]) = (json!(true), review["commandLine"].clone());
    let r = c.request("polymind.mcp.update", edit).await;
    assert!(r["changed"] == true && !r.to_string().contains(token), "{r}");
    let review = c.request("polymind.mcp.updatePreview", json!({ "name": "hooked" })).await;
    assert!(review.to_string().contains(&real), "the real address is still saved: {review}");
    // changed around the mask
    let r = c.request_raw("config.patch", doc(&shown.replace("example", "other"), 30)).await;
    assert_eq!(r["ok"], false, "{r}");
}

/// S2-231: council roles and pins are saved with a model of their own too.
#[tokio::test]
async fn deleting_a_custom_provider_names_the_council_roles_and_pins_on_it() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let root = tempfile::tempdir().unwrap();
    let dir = |n: &str| {
        let d = root.path().join(n);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let project = Project { id: "p1".into(), name: "Özel Proje".into(), path: dir("Mine"), created_at: 1, last_opened_at: None };
    h._store.upsert_project(&project).await.unwrap();
    let roles = |coder: &str| json!({ "analyst": "claude", "coder": coder, "reviewer": "claude", "security": "claude", "tester": "claude" });
    let key = |n: &str| format!("council/roles/{}", pm_council::project_key(&dir(n).to_string_lossy()));
    h._store.kv_set(&key("Mine"), &roles("model:lab/m")).await.unwrap();
    h._store.kv_set(&key("unlisted"), &roles("model:lab/org/m")).await.unwrap();
    h._store.kv_set(&key("near"), &roles("model:lab2/m")).await.unwrap();
    h._store.kv_set("council/roles", &roles("model:lab/m")).await.unwrap();
    h._store.kv_set("council/pins", &json!({ "claude": "lab/m", "codex": "lab2/m", "grok": "lab" })).await.unwrap();
    let add = || json!({ "id": "lab", "baseUrl": "http://localhost:5555/v1", "models": ["m"] });

    c.request("polymind.providers.saveCustom", add()).await;
    let r = c.request("polymind.providers.deleteCustom", json!({ "id": "lab" })).await;
    assert_eq!(r["councilProjectsUsing"], json!(["Default council roles", "unlisted", "Özel Proje"]), "{r}");
    assert_eq!(r["councilPinsUsing"], json!([pm_council::agent_meta("claude").unwrap().name]), "{r}");
    // the roles stay as they are, for the user to change
    assert_eq!(h._store.kv_get(&key("Mine")).await.unwrap().unwrap()["coder"], "model:lab/m");
    tr.request("polymind.providers.saveCustom", add()).await;
    let r = tr.request("polymind.providers.deleteCustom", json!({ "id": "lab" })).await;
    assert_eq!(r["councilProjectsUsing"][0], "Varsayılan konsey rolleri", "{r}");
}

/// S2-231: what is saved with a preset as its model keeps it, and the answer says where.
#[tokio::test]
async fn deleting_a_preset_names_what_still_uses_it() {
    let h = harness_full(Router::builtin_catalog(), true).await;
    let (mut c, _) = Client::open(&h).await;
    for slug in ["gone", "kept"] {
        c.request("polymind.routing.presets.save", json!({ "slug": slug, "models": ["groq/openai/gpt-oss-120b"] })).await;
    }
    for (name, model) in [("Özet", "preset/gone"), ("Other", "preset/kept"), ("Model", "groq/openai/gpt-oss-120b")] {
        c.request("cron.add", json!({ "name": name, "schedule": { "kind": "every", "everyMs": 3_600_000 }, "sessionTarget": "isolated", "payload": { "kind": "agentTurn", "message": "hi", "model": model } })).await;
        c.request("polymind.channels.save", json!({ "kind": "telegram", "name": format!("{name} bot"), "enabled": false, "model": model })).await;
        c.request("polymind.templates.save", json!({ "name": format!("{name} text"), "prompt": "x", "model": model })).await;
    }
    let agent: AgentProfile = serde_json::from_value(json!({ "id": "a1", "handle": "helper", "name": "Helper", "target": { "type": "preset", "slug": "gone" } })).unwrap();
    h._store.upsert_agent(&agent).await.unwrap();
    let r = c.request("polymind.routing.presets.delete", json!({ "slug": "gone" })).await;
    assert_eq!(
        r,
        json!({
            "slug": "gone", "deleted": true, "defaultsReset": [],
            "automationsUsing": ["Özet"], "channelsUsing": ["Özet bot"], "templatesUsing": ["Özet text"], "agentsUsing": ["Helper"],
        })
    );
}
