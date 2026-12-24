//! The demo server (`PM_UI_DEMO_NO_SPAWN=1`) runs no host program: "Open", "Show in folder" and the sign-in CLI check
//! answer without starting anything (S2-13). This file is its own test process, so setting the variable here does not
//! change any other test.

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

struct NoProvider(ProviderConfig);

#[async_trait::async_trait]
impl Provider for NoProvider {
    fn config(&self) -> &ProviderConfig {
        &self.0
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.0.default_models.clone())
    }
    async fn chat_stream(&self, _req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        Err(ProviderError::Other { message: "no provider in this test".into() })
    }
}

struct NoFactory;
impl ProviderFactory for NoFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(NoProvider(cfg.clone()))
    }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn read(ws: &mut Ws) -> Value {
    loop {
        match tokio::time::timeout(Duration::from_secs(20), ws.next()).await.expect("timeout waiting for frame") {
            Some(Ok(WsMsg::Text(t))) => return serde_json::from_str(&t).unwrap(),
            Some(Ok(_)) => continue,
            other => panic!("socket ended: {other:?}"),
        }
    }
}

async fn request(ws: &mut Ws, id: &str, method: &str, params: Value) -> Value {
    ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
    loop {
        let f = read(ws).await;
        if f["type"] == "res" && f["id"] == id {
            return f;
        }
    }
}

#[tokio::test]
async fn demo_opens_no_program_no_connection_and_checks_no_cli() {
    // SAFETY of the test: set before the server starts, in a test binary of its own
    unsafe { std::env::set_var("PM_UI_DEMO_NO_SPAWN", "1") };
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(NoFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let home = tempfile::tempdir().unwrap();
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    engine.set_home_dir(Some(home.path().to_path_buf()));
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router: router.clone(), store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    let mut req = format!("ws://127.0.0.1:{}/", addr.port()).into_client_request().unwrap();
    req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", addr.port()).parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
    assert_eq!(read(&mut ws).await["event"], "connect.challenge");
    let hello = request(&mut ws, "c", "connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": server.token() } })).await;
    assert_eq!(hello["ok"], true, "{hello}");

    // a document in the user's own folders: allowed, and answered without opening anything
    // (tempfile's default ".tmp..." folder name is hidden, and files in hidden folders are refused)
    let dir = tempfile::Builder::new().prefix("pm-demo-").tempdir().unwrap();
    let doc = dir.path().join("report.pdf");
    std::fs::write(&doc, b"%PDF-1.4").unwrap();
    for (i, method) in ["polymind.files.open", "polymind.files.reveal"].into_iter().enumerate() {
        let r = request(&mut ws, &format!("f{i}"), method, json!({ "path": doc.to_string_lossy() })).await;
        assert_eq!(r["ok"], true, "{method}: {r}");
        assert_eq!(r["payload"]["demo"], true, "{method}: {r}");
    }
    // the refusals still apply in demo mode
    let r = request(&mut ws, "f9", "polymind.files.reveal", json!({ "path": if cfg!(windows) { r"C:\Windows\win.ini" } else { "/etc/hosts" } })).await;
    assert_eq!(r["error"]["details"]["code"], "FILE_NOT_ALLOWED", "{r}");

    // no CLI is run: every sign-in CLI reads as not installed, and not as "could not check"
    let r = request(&mut ws, "d", "polymind.cli.detect", json!({})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["payload"]["demo"], true);
    let clis = r["payload"]["clis"].as_array().unwrap();
    assert!(!clis.is_empty());
    for c in clis {
        assert_eq!((c["installed"].as_bool(), c["checkTimedOut"].as_bool()), (Some(false), Some(false)), "{c}");
        assert!(c["version"].is_null());
    }

    // MCP servers of a plugin are saved switched off: none is contacted, HTTP ones included
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let plugin = home.path().join("pack");
    std::fs::create_dir_all(&plugin).unwrap();
    let servers = json!({ "mcpServers": { "web": { "url": format!("{base}/mcp") }, "off": { "url": format!("{base}/off"), "disabled": true }, "cmd": { "command": "definitely-not-installed" } } });
    std::fs::write(plugin.join(".mcp.json"), servers.to_string()).unwrap();
    let r = request(&mut ws, "p1", "polymind.skills.install", json!({ "path": plugin.to_string_lossy() })).await;
    assert_eq!(r["ok"], true, "{r}");
    // the review says so
    let r = request(&mut ws, "p1b", "polymind.skills.mcpPreview", json!({ "plugin": "pack" })).await;
    let shown = r["payload"]["servers"].as_array().unwrap();
    assert!(shown.len() == 3 && shown.iter().all(|s| s["enabled"] == false), "{r}");
    let r = request(&mut ws, "p2", "polymind.skills.mcpImport", json!({ "plugin": "pack", "names": ["web", "off", "cmd"], "confirmed": true, "confirmedCommands": ["definitely-not-installed"] })).await;
    assert_eq!(r["payload"]["servers"].as_array().unwrap().len(), 3, "{r}");
    let r = request(&mut ws, "p3", "polymind.mcp.list", json!({})).await;
    for s in r["payload"]["servers"].as_array().unwrap() {
        assert_eq!((s["enabled"].as_bool(), s["state"].as_str()), (Some(false), Some("disabled")), "{s}");
    }
    // the settings document too: new and changed servers are saved switched off, switching one on is refused
    let doc = json!({ "mcp": { "servers": { "doc-web": { "url": format!("{base}/doc") }, "doc-cmd": { "command": "definitely-not-installed" }, "web": { "url": format!("{base}/changed"), "enabled": true } } } });
    let r = request(&mut ws, "d1", "config.patch", json!({ "raw": doc.to_string() })).await;
    assert_eq!(r["ok"], true, "{r}");
    let switch = |on: Value| json!({ "raw": json!({ "mcp": { "servers": { "doc-cmd": { "enabled": on } } } }).to_string() });
    let r = request(&mut ws, "d20", "config.patch", switch(json!(true))).await;
    assert_eq!(r["error"]["details"]["code"], "demo_no_start", "{r}");
    // (`null` leaves it as it is)
    let r = request(&mut ws, "d21", "config.patch", switch(Value::Null)).await;
    assert_eq!(r["payload"]["noop"], true, "{r}");
    let r = request(&mut ws, "d3", "polymind.mcp.list", json!({})).await;
    let list = r["payload"]["servers"].as_array().unwrap();
    assert_eq!(list.len(), 5, "{r}");
    for s in list {
        assert_eq!((s["enabled"].as_bool(), s["state"].as_str()), (Some(false), Some("disabled")), "{s}");
    }
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    server.stop().await;
}
