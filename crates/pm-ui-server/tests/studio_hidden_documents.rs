//! S2-175: a document the app wrote opens from its chat card even when the documents folder sits inside a hidden
//! folder (on Linux the data folder is `~/.local/share/...`), while other files in hidden folders and system files
//! stay refused. Runs with `PM_UI_DEMO_NO_SPAWN=1` so "Open" starts no program; this file is its own test process.

use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiExtras, UiPermissionGate, UiServer};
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
async fn documents_in_a_hidden_data_folder_still_open_from_their_cards() {
    // SAFETY of the test: set before the server starts, in a test binary of its own
    unsafe { std::env::set_var("PM_UI_DEMO_NO_SPAWN", "1") };
    // a project folder (visible name) with the app's documents inside one of its dot-folders
    let root = tempfile::Builder::new().prefix("pm-proj-").tempdir().unwrap();
    let docs = root.path().join(".polymind").join("documents");
    std::fs::create_dir_all(&docs).unwrap();
    let written = docs.join("report.pdf");
    std::fs::write(&written, b"%PDF-1.4").unwrap();
    // a file next to it that the app did not write
    let other = root.path().join(".polymind").join("notes.pdf");
    std::fs::write(&other, b"%PDF-1.4").unwrap();

    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(NoFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let extras = UiExtras { artifacts_dir: Some(docs.clone()), ..Default::default() };
    let deps = UiDeps { engine, router: router.clone(), store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    let mut req = format!("ws://127.0.0.1:{}/", addr.port()).into_client_request().unwrap();
    req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", addr.port()).parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
    assert_eq!(read(&mut ws).await["event"], "connect.challenge");
    let hello = request(&mut ws, "c", "connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": server.token() } })).await;
    assert_eq!(hello["ok"], true, "{hello}");

    for (i, method) in ["polymind.files.open", "polymind.files.reveal"].into_iter().enumerate() {
        let r = request(&mut ws, &format!("w{i}"), method, json!({ "path": written.to_string_lossy() })).await;
        assert_eq!(r["ok"], true, "{method} of the app's own document: {r}");
        let r = request(&mut ws, &format!("o{i}"), method, json!({ "path": other.to_string_lossy() })).await;
        assert_eq!(r["error"]["details"]["code"], "FILE_NOT_ALLOWED", "{method} of a hidden file the app did not write: {r}");
        let system = if cfg!(windows) { r"C:\Windows\win.ini" } else { "/etc/hosts" };
        let r = request(&mut ws, &format!("s{i}"), "polymind.files.reveal", json!({ "path": system })).await;
        assert_eq!(r["error"]["details"]["code"], "FILE_NOT_ALLOWED", "{r}");
    }
    // a path that walks out of the documents folder is judged by where it ends, not by its prefix
    let escape = docs.join("..").join("notes.pdf");
    let r = request(&mut ws, "e", "polymind.files.open", json!({ "path": escape.to_string_lossy() })).await;
    assert_eq!(r["error"]["details"]["code"], "FILE_NOT_ALLOWED", "{r}");
    server.stop().await;
}
