//! `polymind.channels.*` and the upstream `channels.*` methods over the real WebSocket protocol.
//! Detached: no channel runtime (demo server). Attached: the real pm-gateway runtime against a local mock
//! Telegram API (no internet).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_gateway::{Gateway, HeadlessRunner};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

struct NoProvider;
struct NoFactory;
impl ProviderFactory for NoFactory {
    fn build(&self, _cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(NoProvider)
    }
}
#[async_trait::async_trait]
impl Provider for NoProvider {
    fn config(&self) -> &ProviderConfig {
        unreachable!("no provider is built in these tests")
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(vec![])
    }
    async fn chat_stream(&self, _req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        Ok(Box::pin(futures::stream::iter(vec![Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })])))
    }
}

struct EchoRunner;
#[async_trait::async_trait]
impl HeadlessRunner for EchoRunner {
    async fn run(&self, prompt: &str, _t: Option<RouteTarget>, _a: Option<&str>, _c: Option<std::path::PathBuf>, session_id: Option<String>) -> PmResult<(String, String)> {
        Ok((session_id.unwrap_or_else(|| "sess-1".into()), format!("echo: {prompt}")))
    }
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    gw: Option<Arc<Gateway>>,
    store: Arc<dyn Store>,
}

async fn harness(attached: bool) -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(NoFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let gw = attached.then(|| Gateway::new(router.clone(), store.clone(), Arc::new(MemorySecrets::new()), hub.event_sink(), Arc::new(EchoRunner)));
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: gw.clone(), tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, static_dir: std::env::var_os("PM_UI_STATIC").map(Into::into), port: std::env::var("PM_UI_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(0), ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, gw, store }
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
}

fn channel<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["channels"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap_or_else(|| panic!("channel {id} missing in {list}"))
}

/// A value of the wrong type is refused with a code and changes nothing: it used to clear what was stored.
#[tokio::test]
async fn a_wrong_type_never_clears_a_channel_setting() {
    let h = harness(false).await;
    let (mut c, _) = Client::open(&h).await;
    let set = json!({ "kind": "telegram", "name": "Bot", "enabled": false, "allowFrom": ["ali"], "model": "polymind/free", "settings": { "default_to": "42" } });
    let id = c.request("polymind.channels.save", set).await["channel"]["id"].clone();
    let key = format!("gateway/channels/{}", id.as_str().unwrap());
    let before = h.store.kv_get(&key).await.unwrap();
    for bad in [
        json!({ "allowFrom": "ali" }),
        json!({ "allowFrom": [5, {}] }),
        json!({ "allowFrom": null }),
        json!({ "model": 5 }),
        json!({ "agentProfileId": 5 }),
        json!({ "settings": { "url": 5 } }),
        json!({ "settings": { "default_to": 42 } }),
        json!({ "settings": "x" }),
        json!({ "enabled": "no" }),
        json!({ "requireMention": "x" }),
        json!({ "rotateSecret": 1 }),
        json!({ "name": 5 }),
        json!({ "kind": 5 }),
        json!({ "token": 5 }),
    ] {
        let mut p = bad.clone();
        p["id"] = id.clone();
        let r = c.request_raw("polymind.channels.save", p).await;
        assert_eq!(r["error"]["details"]["code"], "wrong_type", "{bad}: {r}");
    }
    let r = c.request_raw("polymind.channels.save", json!({ "id": 5, "kind": "webhook", "name": "New" })).await;
    assert_eq!(r["error"]["details"]["code"], "wrong_type", "an id that is not text must not make a new channel: {r}");
    for id in ["", "  "] {
        let r = c.request_raw("polymind.channels.save", json!({ "id": id, "kind": "webhook", "name": "New" })).await;
        assert_eq!(r["error"]["details"]["code"], "CHANNEL_ID_REQUIRED", "a blank id must not make a new channel: {r}");
    }
    assert_eq!(h.store.kv_get(&key).await.unwrap(), before);
    assert_eq!(c.request("polymind.channels.list", json!({})).await["channels"].as_array().unwrap().len(), 1);
    // null and empty text still clear what may be cleared
    let e = c.request("polymind.channels.save", json!({ "id": id, "model": null, "settings": { "default_to": "" }, "allowFrom": [] })).await;
    assert_eq!((&e["channel"]["model"], &e["channel"]["allowFrom"], &e["channel"]["settings"]), (&Value::Null, &json!([]), &json!({})));
}

#[tokio::test]
async fn detached_channels_are_stored_masked_and_tested_by_simulation() {
    let h = harness(false).await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["polymind.channels.list", "polymind.channels.save", "polymind.channels.test", "channels.pairing.list", "channels.pairing.approve", "channels.status"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    let l = c.request("polymind.channels.list", json!({})).await;
    assert_eq!(l["runtime"], "detached");
    assert_eq!(l["channels"], json!([]));
    let kinds = l["kinds"].as_array().unwrap();
    assert!(kinds.iter().any(|k| k["id"] == "telegram" && k["available"] == true));
    assert!(kinds.iter().any(|k| k["id"] == "whatsapp" && k["available"] == false && k["reason"].as_str().is_some_and(|r| !r.is_empty())));

    // validation
    assert_eq!(c.request_raw("polymind.channels.save", json!({ "kind": "whatsapp", "name": "x" })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.channels.save", json!({ "kind": "telegram", "name": "  " })).await["ok"], false);
    let no_token = c.request_raw("polymind.channels.save", json!({ "kind": "telegram", "name": "Bot", "enabled": true })).await;
    assert_eq!(no_token["ok"], false, "enabling needs a token");
    let slack_no_app = c.request_raw("polymind.channels.save", json!({ "kind": "slack", "name": "S", "enabled": true, "token": "xoxb-1111-2222" })).await;
    assert_eq!(slack_no_app["ok"], false, "Slack needs the app token");
    assert_eq!(c.request_raw("polymind.channels.save", json!({ "kind": "webhook", "name": "H", "settings": { "url": "file:///etc/passwd" } })).await["ok"], false);
    // a model ref nobody lists, or a preset nobody saved, is refused (S2-151)
    for bad in ["groq/no-such-model-xyz", "nosuchprovider/model", "preset/ghost"] {
        let r = c.request_raw("polymind.channels.save", json!({ "kind": "telegram", "name": "Bot", "model": bad })).await;
        assert_eq!(r["error"]["details"]["code"], "unknown_model", "{bad}: {r}");
    }
    // a subscription CLI model on a bot anyone can write to is saved with a warning
    let w = c.request("polymind.channels.save", json!({ "kind": "telegram", "name": "Public", "enabled": false, "model": "claude-cli/sonnet" })).await;
    assert_eq!(w["warnings"], json!(["subscription_model_public"]), "{w}");
    let w2 = c.request("polymind.channels.save", json!({ "kind": "telegram", "name": "Private", "enabled": false, "model": "claude-cli/sonnet", "allowFrom": ["alice"] })).await;
    assert_eq!(w2["warnings"], json!([]));
    // a webhook has no allow list (its secret guards it): no warning it cannot act on (S2-181)
    let w3 = c.request("polymind.channels.save", json!({ "kind": "webhook", "name": "Hook", "enabled": false, "model": "claude-cli/sonnet" })).await;
    assert_eq!(w3["warnings"], json!([]), "{w3}");
    for id in [&w["channel"]["id"], &w2["channel"]["id"], &w3["channel"]["id"]] {
        c.request("polymind.channels.delete", json!({ "id": id })).await;
    }
    // a link-local (cloud metadata) or loopback outgoing address is refused with a code
    for url in ["http://169.254.169.254/latest/meta-data", "http://127.0.0.1:9/hook"] {
        let r = c.request_raw("polymind.channels.save", json!({ "kind": "webhook", "name": "H", "settings": { "url": url } })).await;
        assert_eq!(r["error"]["details"]["code"], "private_network_url", "{url}: {r}");
    }
    let spaced = c.request_raw("polymind.channels.save", json!({ "kind": "telegram", "name": "Bot", "token": "bad token" })).await;
    let text = spaced.to_string();
    assert!(text.contains("spaces or line breaks") && !text.contains("token is not a valid token"), "{text}");
    assert_eq!(c.request_raw("polymind.channels.save", json!({ "kind": "telegram", "name": "two\nlines" })).await["ok"], false);
    let many: Vec<String> = (0..5000).map(|i| format!("user{i}")).collect();
    let r = c.request_raw("polymind.channels.save", json!({ "kind": "telegram", "name": "Bot", "allowFrom": many })).await;
    assert!(r["error"]["message"].as_str().unwrap_or("").contains("At most 200"), "{r}");
    // names that could be spoofed (NUL, right-to-left override) are refused; emoji and RTL letters are not
    for bad in ["a\u{0}b", "ab\u{202E}evil", "x\u{2066}y"] {
        let r = c.request_raw("polymind.channels.save", json!({ "kind": "webhook", "name": bad })).await;
        assert_eq!(r["ok"], false, "{bad:?} was saved: {r}");
        assert!(r["error"]["message"].as_str().unwrap_or("").contains("text-direction"), "{r}");
    }
    let r = c.request_raw("polymind.channels.save", json!({ "kind": "telegram", "name": "Bot", "allowFrom": ["ok", "a\u{202E}b"] })).await;
    assert_eq!(r["ok"], false, "{r}");
    let long = "x".repeat(5000);
    let r = c.request_raw("polymind.channels.save", json!({ "kind": "telegram", "name": "Bot", "token": long })).await;
    assert!(r["error"]["message"].as_str().unwrap_or("").contains("too long"), "{r}");

    // create, secret is masked everywhere
    let secret = "123456:ABCDEF-secret-9Z8Y";
    let s = c.request("polymind.channels.save", json!({ "kind": "telegram", "name": "My bot", "enabled": true, "token": secret, "allowFrom": ["@Alice", "alice", " 42 "], "requireMention": false, "model": "polymind/free" })).await;
    let id = s["channel"]["id"].as_str().unwrap().to_string();
    assert_eq!(s["created"], true);
    assert_eq!(s["channel"]["tokenHint"], "9Z8Y");
    assert_eq!(s["channel"]["state"], "detached");
    assert_eq!(s["channel"]["allowFrom"], json!(["@Alice", "42"]));
    assert_eq!(s["channel"]["model"], "polymind/free");
    let l = c.request("polymind.channels.list", json!({})).await;
    assert!(!l.to_string().contains(secret) && !s.to_string().contains(secret));
    assert_eq!(channel(&l, &id)["tokenSet"], true);

    // edit keeps the token when none is sent; clearing the model works
    let e = c.request("polymind.channels.save", json!({ "id": id, "name": "Renamed", "model": "" })).await;
    assert_eq!(e["created"], false);
    assert_eq!((e["channel"]["name"].clone(), e["channel"]["tokenHint"].clone(), e["channel"]["model"].clone()), (json!("Renamed"), json!("9Z8Y"), Value::Null));
    assert_eq!(c.request_raw("polymind.channels.save", json!({ "id": id, "kind": "discord" })).await["ok"], false, "the type cannot change");

    // test = simulation, never claims a real call
    let t = c.request("polymind.channels.test", json!({ "id": id })).await;
    assert_eq!((t["ok"].clone(), t["simulated"].clone()), (json!(true), json!(true)));

    // disable / enable
    let d = c.request("polymind.channels.setEnabled", json!({ "id": id, "enabled": false })).await;
    assert_eq!(d["channel"]["state"], "disabled");
    let up = c.request("channels.status", json!({})).await;
    assert_eq!(up["channelOrder"], json!(["telegram"]));
    assert_eq!(up["channelAccounts"]["telegram"][0]["enabled"], false);

    // webhook: a secret is generated once
    let w = c.request("polymind.channels.save", json!({ "kind": "webhook", "name": "Hook", "settings": { "url": "https://example.com/in" } })).await;
    let gen = w["generatedSecret"].as_str().unwrap();
    assert!(gen.starts_with("pmh_"));
    let wid = w["channel"]["id"].as_str().unwrap().to_string();
    assert_eq!(w["channel"]["webhookPath"], format!("/channels/webhook/{wid}"));
    assert!(!c.request("polymind.channels.list", json!({})).await.to_string().contains(gen));
    // a token in the outgoing address is masked, and the form may send the masked address back
    let url = "https://example.com/in?token=abc";
    let t = c.request("polymind.channels.save", json!({ "id": wid, "settings": { "url": url } })).await;
    assert_eq!(t["channel"]["settings"]["url"], "https://example.com/in?token=••••••");
    c.request("polymind.channels.save", json!({ "id": wid, "settings": { "url": t["channel"]["settings"]["url"] } })).await;
    assert_eq!(h.store.kv_get(&format!("gateway/channels/{wid}")).await.unwrap().unwrap()["settings"]["url"], url);
    let r = c.request_raw("polymind.channels.save", json!({ "id": wid, "settings": { "url": "https://example.net/in?token=••••••" } })).await;
    assert_eq!(r["error"]["details"]["code"], "address_masked", "{r}");
    let r = c.request_raw("polymind.channels.save", json!({ "id": wid, "name": "\u{301}\u{302}" })).await;
    assert_eq!(r["error"]["details"]["code"], "name_hidden_chars", "{r}");
    // a secret in the path (the usual place of webhook services) is masked the same way
    let url = ["https://hooks.example.com/services/T0/B0/", "abc", "DEF", "123"].concat();
    let t = c.request("polymind.channels.save", json!({ "id": wid, "settings": { "url": url } })).await;
    assert_eq!(t["channel"]["settings"]["url"], "https://hooks.example.com/services/••••••/••••••/••••••");
    c.request("polymind.channels.save", json!({ "id": wid, "settings": { "url": t["channel"]["settings"]["url"] } })).await;
    assert_eq!(h.store.kv_get(&format!("gateway/channels/{wid}")).await.unwrap().unwrap()["settings"]["url"], url);
    // a hidden character is refused in a new address; one an earlier version saved is masked and can stay
    let hidden = "https://example.com/in?to\u{200B}ken=abc";
    let r = c.request_raw("polymind.channels.save", json!({ "id": wid, "settings": { "url": hidden } })).await;
    assert_eq!(r["error"]["details"]["code"], "url_hidden_chars", "{r}");
    let key = format!("gateway/channels/{wid}");
    let mut old = h.store.kv_get(&key).await.unwrap().unwrap();
    old["settings"]["url"] = json!(hidden);
    h.store.kv_set(&key, &old).await.unwrap();
    let list = c.request("polymind.channels.list", json!({})).await;
    let shown = channel(&list, &wid)["settings"]["url"].clone();
    assert_eq!(shown, "https://example.com/in?to\u{200B}ken=••••••");
    c.request("polymind.channels.save", json!({ "id": wid, "name": "Kept", "settings": { "url": shown } })).await;
    assert_eq!(h.store.kv_get(&key).await.unwrap().unwrap()["settings"]["url"], hidden);
    // two windows at once: both changes stay
    let (mut other, _) = Client::open(&h).await;
    for i in 0..10 {
        tokio::join!(
            c.request("polymind.channels.save", json!({ "id": wid, "name": format!("Hook {i}") })),
            other.request("polymind.channels.setEnabled", json!({ "id": wid, "enabled": i % 2 == 0 })),
        );
        let list = c.request("polymind.channels.list", json!({})).await;
        let row = channel(&list, &wid);
        assert_eq!((row["name"].as_str(), row["enabled"].as_bool()), (Some(format!("Hook {i}").as_str()), Some(i % 2 == 0)), "round {i}");
    }
    let again = c.request("polymind.channels.save", json!({ "id": wid, "name": "Hook 2" })).await;
    assert!(again["generatedSecret"].is_null());
    let rot = c.request("polymind.channels.save", json!({ "id": wid, "rotateSecret": true })).await;
    assert!(rot["generatedSecret"].as_str().is_some_and(|s| s != gen));

    // no runtime: no pairing requests, approving says why
    assert_eq!(c.request("channels.pairing.list", json!({})).await["requests"], json!([]));
    assert_eq!(c.request_raw("polymind.channels.pairing.approve", json!({ "channelId": id, "code": "123456" })).await["ok"], false);

    // delete
    c.request("polymind.channels.delete", json!({ "id": id })).await;
    c.request("polymind.channels.delete", json!({ "id": wid })).await;
    assert_eq!(c.request("polymind.channels.list", json!({})).await["channels"], json!([]));
    assert_eq!(c.request_raw("polymind.channels.delete", json!({ "id": id })).await["ok"], false);
}

/// S2-234, S2-235: Channels and Automations hide the same secrets in an address, take the shown address back as the
/// stored one, and refuse names only a local network knows.
#[tokio::test]
async fn channels_and_automations_share_the_address_rules() {
    let h = harness(true).await;
    let (mut c, _) = Client::open(&h).await;
    let first = "https://example.com/in";
    let ch = c.request("polymind.channels.save", json!({ "kind": "webhook", "name": "Hook", "enabled": false, "settings": { "url": first } })).await["channel"]["id"].clone();
    let job = json!({ "name": "x", "enabled": false, "schedule": { "kind": "every", "everyMs": 3_600_000 }, "payload": { "kind": "agentTurn", "message": "m" }, "delivery": { "mode": "webhook", "to": first } });
    let job = c.request("cron.add", job).await["id"].clone();
    let channel_url = |url: &str| json!({ "id": ch, "settings": { "url": url } });
    let job_url = |url: &str| json!({ "id": job, "patch": { "delivery": { "mode": "webhook", "to": url } } });
    let s = ["abc", "defgh", "ijk"].concat();
    for (url, shown) in [
        (format!("https://example.com/in?t={s}"), "https://example.com/in?t=••••••"),
        (format!("https://example.com/trigger/{s}"), "https://example.com/trigger/••••••"),
        (format!("https://{s}.m.pipedream.net/"), "https://••••••.m.pipedream.net/"),
        (format!("https://example.com/in?imza={s}"), "https://example.com/in?imza=••••••"),
        (format!("https://example.com/#/token/{s}"), "https://example.com/#/token/••••••"),
        (format!("https://example.com/in?cb=//u:{s}@h"), "https://example.com/in?cb=••••••"),
        (format!("https://example.com/in?user=name:{s}"), "https://example.com/in?user=••••••"),
        (format!("https://example.com/in?q=<token>{s}</token>"), "https://example.com/in?q=••••••"),
        (format!("https://example.com/in?p=token|{s}"), "https://example.com/in?p=••••••"),
    ] {
        // the second round sends the masked address back
        for sent in [url.as_str(), shown] {
            let r = c.request("polymind.channels.save", channel_url(sent)).await;
            assert_eq!(r["channel"]["settings"]["url"], shown);
            let r = c.request("cron.update", job_url(sent)).await;
            assert_eq!(r["delivery"]["to"], shown);
        }
        let gw = h.gw.as_ref().unwrap();
        let stored = gw.list_channels().await.into_iter().find(|x| json!(x.config.id) == ch).unwrap();
        assert_eq!(stored.config.settings["url"], url);
        let stored = serde_json::to_value(gw.get_automation(job.as_str().unwrap()).unwrap()).unwrap();
        assert!(stored.to_string().contains(&serde_json::to_string(&url).unwrap()), "the automation keeps the whole address");
    }
    for host in ["fritz.box", "nas.fritz.box", "nas.localnet", "pc.workgroup", "api.default.svc"] {
        let url = format!("https://{host}/hook");
        for (method, p) in [("polymind.channels.save", channel_url(&url)), ("cron.update", job_url(&url))] {
            let r = c.request_raw(method, p).await;
            assert_eq!(r["error"]["details"]["code"], "private_network_url", "{method} {url}: {r}");
        }
    }
    // reserved names that never resolve are the safe ones for a test
    for url in ["https://example.invalid/hook", "https://hooks.example/hook"] {
        assert_eq!(c.request("polymind.channels.save", channel_url(url)).await["channel"]["settings"]["url"], url);
        assert_eq!(c.request("cron.update", job_url(url)).await["delivery"]["to"], url);
    }
    h.gw.as_ref().unwrap().shutdown().await;
}

/// Mock Telegram Bot API: getMe, one DM from an unknown sender, then silence; records sent messages.
async fn mock_telegram(sent: Arc<std::sync::Mutex<Vec<String>>>) -> String {
    use axum::extract::State;
    use axum::routing::post;
    let polls = Arc::new(AtomicUsize::new(0));
    type BotState = (Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<String>>>);
    async fn get_me() -> axum::Json<Value> {
        axum::Json(json!({ "ok": true, "result": { "id": 99, "username": "pm_test_bot" } }))
    }
    async fn get_updates(State((polls, _)): State<BotState>) -> axum::Json<Value> {
        if polls.fetch_add(1, Ordering::SeqCst) == 0 {
            return axum::Json(json!({ "ok": true, "result": [{ "update_id": 1, "message": { "text": "hello", "chat": { "id": 555, "type": "private" }, "from": { "id": 555, "username": "carol" } } }] }));
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
        axum::Json(json!({ "ok": true, "result": [] }))
    }
    async fn send_message(State((_, sent)): State<BotState>, axum::Json(b): axum::Json<Value>) -> axum::Json<Value> {
        sent.lock().unwrap().push(b["text"].as_str().unwrap_or("").to_string());
        axum::Json(json!({ "ok": true, "result": {} }))
    }
    async fn chat_action() -> axum::Json<Value> {
        axum::Json(json!({ "ok": true, "result": true }))
    }
    let app = axum::Router::new()
        .route("/bot123:abcdWXYZ/getMe", post(get_me))
        .route("/bot123:abcdWXYZ/getUpdates", post(get_updates))
        .route("/bot123:abcdWXYZ/sendMessage", post(send_message))
        .route("/bot123:abcdWXYZ/sendChatAction", post(chat_action))
        .with_state((polls, sent));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    base
}

async fn wait_for<F: FnMut(&Value) -> bool>(c: &mut Client, method: &str, mut ok: F) -> Value {
    for _ in 0..100 {
        let v = c.request(method, json!({})).await;
        if ok(&v) {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("condition never became true for {method}");
}

#[tokio::test]
async fn attached_runtime_starts_stops_tests_and_pairs() {
    let h = harness(true).await;
    let gw = h.gw.clone().unwrap();
    let sent = Arc::new(std::sync::Mutex::new(vec![]));
    let base = mock_telegram(sent.clone()).await;
    let (mut c, _) = Client::open(&h).await;

    // The api_base test hook is not settable from the UI (it would redirect the token).
    let token = "123:abcdWXYZ";
    let created = c.request("polymind.channels.save", json!({ "kind": "telegram", "name": "Live", "enabled": false, "token": token, "settings": { "api_base": "http://evil.example" } })).await;
    let id = created["channel"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["channel"]["settings"].get("api_base"), None);
    // Point the runtime at the local mock (a host-side hook), then turn it on through the UI.
    let mut cfg = gw.list_channels().await.into_iter().find(|s| s.config.id == id).unwrap().config;
    cfg.settings.insert("api_base".into(), base);
    gw.save_channel(cfg, None).await.unwrap();

    let t = c.request("polymind.channels.test", json!({ "id": id })).await;
    assert_eq!((t["ok"].clone(), t["simulated"].clone(), t["identity"].clone()), (json!(true), json!(false), json!("@pm_test_bot")), "{t}");

    let on = c.request("polymind.channels.setEnabled", json!({ "id": id, "enabled": true })).await;
    assert!(["connecting", "running"].contains(&on["channel"]["state"].as_str().unwrap()));
    let l = wait_for(&mut c, "polymind.channels.list", |v| channel(v, &id)["pendingPairings"] == 1).await;
    assert_eq!(channel(&l, &id)["state"], "running");
    assert_eq!(l["runtime"], "attached");
    assert!(!l.to_string().contains(token));
    assert!(sent.lock().unwrap().iter().any(|m| m.contains("Pairing code")), "the sender must be told the code");

    // pairing list (both shapes)
    let pl = c.request("polymind.channels.pairing.list", json!({})).await;
    let req = &pl["requests"][0];
    assert_eq!((req["sender"].clone(), req["channelId"].clone()), (json!("555"), json!(id)));
    assert!(req["expiresAt"].as_i64().unwrap() > req["createdAt"].as_i64().unwrap());
    let code = req["code"].as_str().unwrap().to_string();
    let up = c.request("channels.pairing.list", json!({})).await;
    assert_eq!(up["requests"][0]["requestId"], code.as_str());
    assert!(up["requests"][0]["expiresAt"].as_str().unwrap().ends_with('Z'));

    // reject keeps the sender out; a second try says it is gone
    let rej = c.request("polymind.channels.pairing.reject", json!({ "channelId": id, "code": code })).await;
    assert_eq!(rej["approved"], false);
    assert_eq!(c.request_raw("polymind.channels.pairing.reject", json!({ "channelId": id, "code": code })).await["ok"], false);
    assert_eq!(channel(&c.request("polymind.channels.list", json!({})).await, &id)["allowFrom"], json!([]));

    // approving through the upstream name allows the sender
    let code = gw.list_channels().await; // (no pending left: approve a fresh one is covered in pm-gateway tests)
    assert!(code[0].pending_pairings.is_empty());
    let bad = c.request_raw("channels.pairing.approve", json!({ "channel": "telegram", "accountId": id, "requestId": "000000" })).await;
    assert_eq!(bad["ok"], false);

    // disabling stops the runtime
    let off = c.request("polymind.channels.setEnabled", json!({ "id": id, "enabled": false })).await;
    assert_eq!((off["channel"]["state"].clone(), off["channel"]["connected"].clone()), (json!("disabled"), json!(false)));
    assert!(!gw.list_channels().await[0].connected);

    // webhook through the real runtime: generated once, stored in the secret store, masked in lists
    let w = c.request("polymind.channels.save", json!({ "kind": "webhook", "name": "Hook" })).await;
    let gen = w["generatedSecret"].as_str().unwrap().to_string();
    assert_eq!(w["channel"]["tokenHint"], gen[gen.len() - 4..]);
    assert!(!c.request("polymind.channels.list", json!({})).await.to_string().contains(&gen));
    let t = c.request("polymind.channels.test", json!({ "id": w["channel"]["id"] })).await;
    assert_eq!((t["ok"].clone(), t["simulated"].clone()), (json!(true), json!(false)));

    // delete removes the runtime and the secret
    c.request("polymind.channels.delete", json!({ "id": id })).await;
    assert!(gw.list_channels().await.iter().all(|s| s.config.id != id));
    assert!(gw.channel_secret_hints(&id).await.0.is_none());
    gw.shutdown().await;
}

/// Manual helper (not run by default): an attached runtime against the mock Telegram API, served with a built UI so
/// the pairing / running states can be looked at in a browser.
/// `PM_UI_STATIC=<dist> PM_UI_PORT=19124 cargo test -p pm-ui-server --test feat_channels -- --ignored serve_for_browser --nocapture`
#[tokio::test]
#[ignore]
async fn serve_for_browser() {
    let h = harness(true).await;
    let gw = h.gw.clone().unwrap();
    let sent = Arc::new(std::sync::Mutex::new(vec![]));
    let base = mock_telegram(sent).await;
    let mut cfg = ChannelConfig { id: "demo-tg".into(), kind: ChannelKind::Telegram, name: "Support bot".into(), enabled: true, agent_profile_id: None, target: None, allow_from: vec!["42".into()], require_mention: true, settings: Default::default() };
    cfg.settings.insert("api_base".into(), base);
    gw.save_channel(cfg, Some("123:abcdWXYZ".into())).await.unwrap();
    println!("OPEN http://127.0.0.1:{}/#token={}", h.port, h.token);
    tokio::time::sleep(Duration::from_secs(900)).await;
}
