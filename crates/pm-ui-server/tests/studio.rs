//! Studio area (`polymind.mcp.*`, `polymind.media.*`, `polymind.knowledge.*`, `polymind.memory.*`,
//! `polymind.artifacts.*`, `polymind.files.*`): real UiServer over WebSocket with a fake media provider, an in-memory
//! knowledge store and a temp documents dir. No network.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiExtras, UiPermissionGate, UiServer};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

// 1x1 transparent PNG
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00,
    0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

struct FakeImages;

#[async_trait::async_trait]
impl MediaProvider for FakeImages {
    fn id(&self) -> &str {
        "fakeimg"
    }
    async fn models(&self) -> Vec<MediaModelInfo> {
        vec![MediaModelInfo {
            model: ModelRef::new("fakeimg", "tiny"),
            kind: MediaKind::Image,
            display_name: "Tiny".into(),
            description: None,
            free: true,
            needs_key: false,
            local: false,
            voices: vec![],
            sizes: vec!["512x512".into()],
            price_hint: None,
        }]
    }
    async fn generate(&self, _model: &str, req: &MediaRequest, out_dir: &std::path::Path, _c: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        if req.prompt.contains("boom") {
            return Err(ProviderError::other("provider exploded"));
        }
        tokio::fs::create_dir_all(out_dir).await.unwrap();
        let p = out_dir.join(".pmtmp-fake.png");
        tokio::fs::write(&p, PNG).await.unwrap();
        Ok(vec![MediaAsset { path: p.to_string_lossy().into(), mime: "image/png".into(), width: Some(1), height: Some(1), duration_secs: None, text: None }])
    }
}

struct Harness {
    server: UiServer,
    url: String,
    token: String,
    port: u16,
    docs: PathBuf,
    tmp: tempfile::TempDir,
    store: Arc<SqliteStore>,
    knowledge: Arc<pm_knowledge::KnowledgeStore>,
}

async fn harness() -> Harness {
    let tmp = tempfile::tempdir().unwrap();
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(pm_providers::DefaultProviderFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
        EngineConfig { checkpoints_enabled: false, ..Default::default() },
    );
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let media = pm_media::MediaHub::new(store.clone(), Arc::new(MemorySecrets::new()), tmp.path().join("media"), hub.event_sink());
    media.register(Arc::new(FakeImages));
    let docs = tmp.path().join("documents");
    std::fs::create_dir_all(&docs).unwrap();
    let knowledge = Arc::new(pm_knowledge::KnowledgeStore::open_in_memory().unwrap());
    let extras = UiExtras {
        media: Some(media),
        knowledge: Some(knowledge.clone()),
        artifacts_dir: Some(docs.clone()),
        ..Default::default()
    };
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), docs, server, tmp, store, knowledge }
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
        let hello = c
            .request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } }))
            .await;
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

    async fn event(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        loop {
            if let Some(pos) = self.events.iter().position(&pred) {
                return self.events.remove(pos).unwrap();
            }
            let f = self.read().await;
            if f["type"] == "event" {
                if pred(&f) {
                    return f;
                }
                self.events.push_back(f);
            }
        }
    }
}

#[tokio::test]
async fn methods_and_events_are_advertised_and_capabilities_reported() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["polymind.studio.capabilities", "polymind.mcp.catalog", "polymind.media.generate", "polymind.knowledge.search", "polymind.memory.add", "polymind.artifacts.list", "polymind.files.open"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    let events: Vec<&str> = hello["features"]["events"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(events.contains(&"polymind.media.job") && events.contains(&"polymind.knowledge.ingest"));
    let caps = c.request("polymind.studio.capabilities", json!({})).await;
    assert_eq!(caps, json!({ "mcp": true, "media": true, "knowledge": true, "artifacts": true }));
    h.server.stop().await;
}

/// A real MCP server on the loopback address (Polymind's own tools over HTTP); returns its address.
async fn tool_server() -> String {
    let store = SqliteStore::open_in_memory().unwrap();
    let router = Router::new(store, Arc::new(MemorySecrets::new()), Arc::new(pm_providers::DefaultProviderFactory), Router::builtin_catalog()).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, pm_mcp::polymind_mcp_service(router)).await });
    url
}

#[tokio::test]
async fn only_tools_the_server_lists_are_auto_approved_and_an_edit_drops_them() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let url = tool_server().await;
    let doc = json!({ "mcpServers": { "live": { "url": url } } }).to_string();
    c.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
    let live = c.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": [] })).await["servers"][0].clone();
    assert_eq!(live["state"], "running", "{live}");
    let tool = live["tools"][0]["name"].clone();

    for bad in [json!("delete_everything"), json!(""), json!("\u{202E}")] {
        let r = c.request_raw("polymind.mcp.setAutoApprove", json!({ "name": "live", "tools": [tool, bad] })).await;
        assert_eq!(r["error"]["details"]["code"], "MCP_UNKNOWN_TOOL", "{r}");
    }
    let auto = c.request("polymind.mcp.setAutoApprove", json!({ "name": "live", "tools": [tool, tool] })).await;
    assert_eq!(auto["server"]["autoApprove"], json!([tool]));
    assert_eq!(auto["server"]["state"], "running", "the server keeps running");
    // an approved tool can be kept and removed while the server is off
    c.request("polymind.mcp.setEnabled", json!({ "name": "live", "enabled": false })).await;
    let auto = c.request("polymind.mcp.setAutoApprove", json!({ "name": "live", "tools": [tool] })).await;
    assert_eq!(auto["server"]["autoApprove"], json!([tool]));

    // approvals were given to this address: a changed one starts without them, and the preview says so
    let edit = json!({ "name": "live", "url": "http://127.0.0.1:9/other" });
    let pv = c.request("polymind.mcp.updatePreview", edit.clone()).await;
    assert_eq!(pv["clearsAutoApprove"], true, "{pv}");
    let mut r = edit;
    r["confirmed"] = json!(true);
    r["confirmedCommand"] = pv["commandLine"].clone();
    let up = c.request("polymind.mcp.update", r).await;
    assert_eq!(up["server"]["autoApprove"], json!([]), "{up}");
    assert_eq!(up["notices"][0]["code"], "MCP_APPROVALS_CLEARED", "{up}");
    h.server.stop().await;
}

/// The list of tools that never ask takes a tool a server lists right now, and loses it (with the "Always allow" of a chat)
/// when the server is edited, replaced by an import or deleted in the panel.
#[tokio::test]
async fn approvals_outside_a_server_go_with_every_change_in_the_panel() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let doc = |url: &str| json!({ "mcpServers": { "live": { "url": url } } }).to_string();
    let chat = c.request("sessions.create", json!({})).await;
    let chat = h.store.list_sessions(None, true).await.unwrap().pop().unwrap_or_else(|| panic!("{chat}")).id;
    let mut tool = String::new();
    for (round, change) in ["update", "import", "delete"].into_iter().enumerate() {
        let url = tool_server().await;
        c.request("polymind.mcp.importPreview", json!({ "json": doc(&url) })).await;
        let r = c.request("polymind.mcp.import", json!({ "json": doc(&url), "confirmed": true, "confirmedCommands": [] })).await;
        assert_eq!(r["servers"][0]["state"], "running", "{r}");
        if round == 0 {
            tool = pm_mcp::tool_name("live", r["servers"][0]["tools"][0]["name"].as_str().unwrap());
            h.store.put_session_grant(&SessionGrant { session_id: chat.clone(), grant_key: format!("{tool}|Mcp|"), tool: tool.clone(), approval_id: None, created_at: 1 }).await.unwrap();
        }
        let set = c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "mcpToolAllowlist": [tool] } })).await;
        assert_eq!(set["global"]["mcpToolAllowlist"], json!([tool]), "{set}");
        let other = "http://127.0.0.1:9/other";
        let done = match change {
            "update" => {
                let mut edit = json!({ "name": "live", "url": other });
                let pv = c.request("polymind.mcp.updatePreview", edit.clone()).await;
                assert_eq!(pv["clearsAutoApprove"], true, "{pv}");
                (edit["confirmed"], edit["confirmedCommand"]) = (json!(true), pv["commandLine"].clone());
                c.request("polymind.mcp.update", edit).await
            }
            "import" => {
                c.request("polymind.mcp.importPreview", json!({ "json": doc(other) })).await;
                c.request("polymind.mcp.import", json!({ "json": doc(other), "confirmed": true, "confirmedCommands": [] })).await
            }
            _ => c.request("polymind.mcp.delete", json!({ "name": "live" })).await,
        };
        assert_eq!((&done["notices"][0]["code"], &done["notices"][0]["servers"]), (&json!("MCP_APPROVALS_CLEARED"), &json!(["live"])), "{change}: {done}");
        let now = c.request("polymind.autoApprove.get", json!({ "scope": "global" })).await;
        assert_eq!(now["global"]["mcpToolAllowlist"], json!([]), "{change}: {now}");
        assert_eq!(c.request("exec.approval.grants.list", json!({})).await["grants"], json!([]), "{change}");
        assert!(h.store.list_session_grants().await.unwrap().is_empty());
    }
    h.server.stop().await;
}

#[tokio::test]
async fn mcp_catalog_preview_confirm_and_import() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;

    let cat = c.request("polymind.mcp.catalog", json!({})).await;
    let entries = cat["entries"].as_array().unwrap();
    assert!(entries.len() >= 50, "52-entry marketplace expected, got {}", entries.len());
    let gh = entries.iter().find(|e| e["id"] == "github").unwrap();
    assert_eq!(gh["params"][0]["secret"], true);
    assert_eq!(gh["installed"], false);
    assert!(cat["categories"].as_array().unwrap().iter().any(|v| v == "search"));

    // install preview shows the exact command and values, and validates required params
    let missing = c.request_raw("polymind.mcp.installPreview", json!({ "catalogId": "filesystem", "params": {} })).await;
    assert_eq!(missing["ok"], false);
    let pv = c.request("polymind.mcp.installPreview", json!({ "catalogId": "filesystem", "params": { "ROOT_DIR": "C:\\Work Space" } })).await;
    assert_eq!(pv["commandLine"], "npx -y @modelcontextprotocol/server-filesystem@2.5.0 \"C:\\\\Work Space\"");
    let pv = c.request("polymind.mcp.installPreview", json!({ "catalogId": "brave-search", "params": { "BRAVE_API_KEY": "sk-very-secret" } })).await;
    assert_eq!((&pv["env"][0]["value"], &pv["env"][0]["masked"]), (&json!("sk-very-secret"), &json!(false)));

    // install is refused without confirmation and with a stale command line. The entry is one on the loopback address:
    // should a check ever be missing, no program is downloaded or started (S2-253). A whole install: t19a_start_to_finish.rs
    let pv = c.request("polymind.mcp.installPreview", json!({ "catalogId": "polymind-self" })).await;
    let address = pv["url"].as_str().unwrap();
    assert!(address.starts_with("http://127.0.0.1:") && pv["runsProgram"] == false, "{pv}");
    for wrong in [json!({}), json!({ "confirmed": false, "confirmedCommand": address }), json!({ "confirmed": true }), json!({ "confirmed": true, "confirmedCommand": "http://127.0.0.1:9/other" })] {
        let mut p = json!({ "catalogId": "polymind-self" });
        p.as_object_mut().unwrap().extend(wrong.as_object().unwrap().clone());
        assert_eq!(c.request_raw("polymind.mcp.install", p).await["ok"], false, "{wrong}");
    }
    assert_eq!(c.request("polymind.mcp.list", json!({})).await["servers"], json!([]));

    // import: preview, then confirm (disabled servers are stored without starting anything)
    let doc = r#"{"mcpServers":{"alpha":{"command":"definitely-not-installed","args":["--x"],"env":{"API_KEY":"top-secret"},"disabled":true,"autoApprove":["t1"]},"beta":{"url":"https://example.invalid/mcp?token=abc","disabled":true}}}"#;
    let prev = c.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
    assert_eq!(prev["servers"].as_array().unwrap().len(), 2);
    // a review hides nothing: the user confirms these values
    assert!(prev.to_string().contains("top-secret") && prev.to_string().contains("token=abc"), "{prev}");
    let r = c.request_raw("polymind.mcp.import", json!({ "json": doc })).await;
    assert_eq!(r["ok"], false, "import without confirmation must fail");
    let r = c.request_raw("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "names": ["alpha"] })).await;
    assert_eq!(r["ok"], false, "a command server needs the second confirm with its exact command line");
    let r = c.request_raw("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "names": ["alpha"], "confirmedCommands": ["other --x"] })).await;
    assert_eq!(r["ok"], false, "a stale command line is refused");
    let done = c.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "names": ["alpha"], "confirmedCommands": ["definitely-not-installed --x"] })).await;
    assert_eq!(done["servers"].as_array().unwrap().len(), 1);

    let list = c.request("polymind.mcp.list", json!({})).await;
    let servers = list["servers"].as_array().unwrap();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0]["name"], "alpha");
    assert_eq!(servers[0]["state"], "disabled");
    assert_eq!(servers[0]["envKeys"], json!(["API_KEY"]));
    assert!(!list.to_string().contains("top-secret"));
    // auto-approvals in a paste are never imported (destructive tools must go through the confirm in Polymind)
    assert_eq!(servers[0]["autoApprove"], json!([]));
    assert_eq!(prev["servers"][0]["ignoredAutoApprove"], json!(["t1"]));

    assert_eq!(servers[0]["label"], "alpha");
    // a server that lists no tools has nothing to approve
    assert_eq!(c.request_raw("polymind.mcp.setAutoApprove", json!({ "name": "alpha", "tools": ["a", "b"] })).await["ok"], false);
    let en = c.request("polymind.mcp.setEnabled", json!({ "name": "alpha", "enabled": false })).await;
    assert_eq!(en["server"]["enabled"], false);
    assert_eq!(c.request("polymind.mcp.delete", json!({ "name": "alpha" })).await["ok"], true);
    assert_eq!(c.request_raw("polymind.mcp.restart", json!({ "name": "alpha" })).await["ok"], false);

    // a custom server that shares a marketplace id is not that marketplace entry
    let own = r#"{"mcpServers":{"deepwiki":{"url":"http://127.0.0.1:9/mcp","disabled":true}}}"#;
    c.request("polymind.mcp.importPreview", json!({ "json": own })).await;
    c.request("polymind.mcp.import", json!({ "json": own, "confirmed": true, "confirmedCommands": [] })).await;
    let cat = c.request("polymind.mcp.catalog", json!({})).await;
    let dw = cat["entries"].as_array().unwrap().iter().find(|e| e["id"] == "deepwiki").expect("deepwiki entry");
    assert_eq!(dw["installed"], false);
    assert_eq!(dw["nameTaken"], true);
    // the install preview says that it takes the place of that server
    assert_eq!(c.request("polymind.mcp.installPreview", json!({ "catalogId": "deepwiki" })).await["replaces"], true);
    assert_eq!(c.request("polymind.mcp.installPreview", json!({ "catalogId": "filesystem", "params": { "ROOT_DIR": "/tmp" } })).await["replaces"], false);
    h.server.stop().await;
}

#[tokio::test]
async fn one_bad_server_does_not_block_an_import_and_addresses_hide_their_password() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let doc = json!({ "mcpServers": {
        "good": { "url": "https://me:hunter2@example.invalid/mcp?token=abc", "disabled": true },
        "b\u{202E}d": { "command": "definitely-not-installed" },
        "empty": {},
    } }).to_string();
    let pv = c.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
    assert_eq!(pv["servers"].as_array().unwrap().len(), 1, "{pv}");
    let codes: Vec<&str> = pv["invalid"].as_array().unwrap().iter().map(|i| i["code"].as_str().unwrap()).collect();
    assert!(codes.len() == 2 && codes.contains(&"server_name_hidden") && codes.contains(&"server_no_command_or_url"), "{pv}");
    assert!(pv.to_string().contains("hunter2") && !pv.to_string().contains('\u{202E}'), "{pv}");
    // the bad ones matter only when they are chosen
    let r = c.request_raw("polymind.mcp.import", json!({ "json": doc, "confirmed": true })).await;
    assert!(r["error"]["details"]["code"].as_str().unwrap().starts_with("server_n"), "{r}");
    let r = c.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "names": ["good"] })).await;
    assert_eq!(r["servers"].as_array().unwrap().len(), 1, "{r}");
    let l = c.request("polymind.mcp.list", json!({})).await;
    assert!(!l.to_string().contains("hunter2") && !l.to_string().contains("me:"), "{l}");
    // only bad ones: refused with the reason
    let r = c.request_raw("polymind.mcp.importPreview", json!({ "json": r#"{"mcpServers":{"x":{}}}"# })).await;
    assert_eq!(r["error"]["details"]["code"], "server_no_command_or_url", "{r}");
}

#[tokio::test]
async fn an_mcp_server_is_edited_in_place_with_its_secrets_kept() {
    // S2-157: edit a server without removing it; nothing starts (both servers are switched off)
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let doc = r#"{"mcpServers":{"editme":{"command":"definitely-not-installed","args":["--old"],"env":{"API_KEY":"top-secret","ROOT":"/a"},"disabled":true},"web":{"url":"https://example.invalid/mcp?token=abc&x=1","headers":{"Authorization":"Bearer hdr-secret"},"disabled":true}}}"#;
    c.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
    c.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": ["definitely-not-installed --old"] })).await;
    let list = c.request("polymind.mcp.list", json!({})).await;
    let s0 = list["servers"].as_array().unwrap().iter().find(|s| s["name"] == "editme").unwrap().clone();
    // the edit form gets command, args and env with the secret masked
    assert_eq!(s0["edit"]["command"], "definitely-not-installed");
    assert_eq!(s0["edit"]["args"], json!(["--old"]));
    let mask = s0["edit"]["env"].as_array().unwrap().iter().find(|e| e["key"] == "API_KEY").unwrap()["value"].as_str().unwrap().to_string();
    assert!(!list.to_string().contains("top-secret") && !list.to_string().contains("hdr-secret") && !list.to_string().contains("token=abc"), "{list}");

    // preview: the masked value is kept and shown in full, nothing is saved yet
    let edit = json!({ "name": "editme", "args": ["--new", "two words"], "env": { "API_KEY": mask, "ROOT": "/b" } });
    let pv = c.request("polymind.mcp.updatePreview", edit.clone()).await;
    assert_eq!(pv["commandLine"], "definitely-not-installed --new \"two words\"");
    assert_eq!(pv["changed"], true);
    assert_eq!(pv["restarts"], false, "a switched-off server stays off");
    assert!(pv.to_string().contains("top-secret"), "{pv}");
    // the change needs the confirm with the exact command line
    let mut r = edit.clone();
    r["confirmed"] = json!(true);
    r["confirmedCommand"] = json!("definitely-not-installed --old");
    let stale = c.request_raw("polymind.mcp.update", r.clone()).await;
    assert_eq!(stale["error"]["details"]["code"], "MCP_REVIEW_STALE", "a stale command line is refused: {stale}");
    r["confirmedCommand"] = pv["commandLine"].clone();
    let up = c.request("polymind.mcp.update", r).await;
    assert_eq!(up["changed"], true);
    assert_eq!(up["server"]["edit"]["args"], json!(["--new", "two words"]));
    assert_eq!(up["server"]["enabled"], false);
    assert_eq!(up["server"]["envKeys"], json!(["API_KEY", "ROOT"]));
    // the secret is still the old one: preview with the mask again shows no change to it
    let again = c.request("polymind.mcp.updatePreview", json!({ "name": "editme", "args": ["--new", "two words"], "env": { "API_KEY": mask, "ROOT": "/b" } })).await;
    assert_eq!(again["changed"], false, "{again}");
    // a masked value the server does not have must be typed again
    let r = c.request_raw("polymind.mcp.updatePreview", json!({ "name": "editme", "env": { "NEW_TOKEN": mask } })).await;
    assert_eq!(r["error"]["details"]["code"], "MCP_VALUE_NEEDED", "{r}");
    // a server not from the catalog cannot take catalog parameters
    assert_eq!(c.request_raw("polymind.mcp.updatePreview", json!({ "name": "editme", "params": { "ROOT_DIR": "/x" } })).await["ok"], false);

    // an address keeps its masked query value when sent back as it was shown
    let web = c.request("polymind.mcp.list", json!({})).await["servers"].as_array().unwrap().iter().find(|s| s["name"] == "web").unwrap().clone();
    let shown_url = web["edit"]["url"].as_str().unwrap().to_string();
    assert!(!shown_url.contains("abc"), "{shown_url}");
    let pv = c.request("polymind.mcp.updatePreview", json!({ "name": "web", "url": shown_url })).await;
    assert_eq!(pv["changed"], false, "{pv}");
    // changed around the masked part: must be typed again
    let r = c.request_raw("polymind.mcp.updatePreview", json!({ "name": "web", "url": format!("{shown_url}&y=2") })).await;
    assert_eq!(r["error"]["details"]["code"], "MCP_VALUE_NEEDED", "{r}");
    let r = c.request_raw("polymind.mcp.updatePreview", json!({ "name": "web", "url": "ftp://example.invalid" })).await;
    assert_eq!(r["ok"], false);
    assert_eq!(c.request_raw("polymind.mcp.updatePreview", json!({ "name": "nope" })).await["ok"], false);
    h.server.stop().await;
}

#[tokio::test]
async fn secrets_in_arguments_are_hidden_after_the_review_and_kept_by_an_edit() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let args = json!(["--api-key", "SEKRET1", "--token=SEKRET2", "https://a:SEKRET3$x@h.invalid/", "https://b:SEKRET4@h.invalid/", "--header", "Authorization: Bearer SEKRET5", "--n", "1"]);
    let doc = json!({ "mcpServers": {
        "s": { "command": "definitely-not-installed", "args": args, "env": { "GH_PASS": "SEKRET6", "MODE": "fast" }, "disabled": true },
        "w": { "url": "https://h.invalid/a;token=SEKRET7?next=https://u:SEKRET8@g.invalid/", "headers": { "X-Sig": "SEKRET9" }, "disabled": true },
    } }).to_string();
    let pv = c.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
    let line = pv["servers"].as_array().unwrap().iter().find(|s| s["name"] == "s").unwrap()["commandLine"].clone();
    let done = c.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": [line] })).await;
    let list = c.request("polymind.mcp.list", json!({})).await;
    for n in 1..=9 {
        assert!(pv.to_string().contains(&format!("SEKRET{n}")), "{pv}");
    }
    for shown in [&done, &list] {
        assert!(!shown.to_string().contains("SEKRET") && shown.to_string().contains("fast"), "{shown}");
    }

    let stored = || async {
        let saved = h.store.kv_get("mcp/servers").await.unwrap().unwrap();
        saved.as_array().unwrap().iter().find(|s| s["name"] == "s").unwrap()["transport"]["args"].clone()
    };
    let shown = list["servers"].as_array().unwrap().iter().find(|s| s["name"] == "s").unwrap()["edit"]["args"].clone();
    // one argument changed: the hidden ones stay what they are
    let (mut sent, mut want) = (shown.clone(), args.clone());
    sent[7] = json!("2");
    want[7] = json!("2");
    let pv = c.request("polymind.mcp.updatePreview", json!({ "name": "s", "args": sent })).await;
    assert!(pv.to_string().contains("SEKRET1") && !pv.to_string().contains('\u{2022}'), "{pv}");
    let up = c.request("polymind.mcp.update", json!({ "name": "s", "args": sent, "confirmed": true, "confirmedCommand": pv["commandLine"] })).await;
    assert!(!up.to_string().contains("SEKRET"), "{up}");
    assert_eq!(stored().await, want);
    // one of two addresses that look the same, a cut mask, a mask in the command or in a value: refused
    let cut = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";
    for bad in [json!({ "args": [shown[4]] }), json!({ "args": ["--api-key", cut] }), json!({ "command": format!("x {cut}") }), json!({ "env": { "GH_PASS": format!("a{cut}") } })] {
        let mut p = bad.clone();
        p["name"] = json!("s");
        let r = c.request_raw("polymind.mcp.updatePreview", p).await;
        assert_eq!(r["error"]["details"]["code"], "MCP_VALUE_NEEDED", "{bad}: {r}");
    }
    assert_eq!(stored().await, want);
    h.server.stop().await;
}

#[tokio::test]
async fn an_import_reports_a_name_that_differs_only_by_spaces() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    c.request("polymind.window.setLanguage", json!({ "locale": "tr" })).await;
    let doc = r#"{"mcpServers":{"dup":{"command":"one","disabled":true}," dup ":{"command":"two","disabled":true}}}"#;
    let pv = c.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
    assert_eq!(pv["servers"].as_array().unwrap().len(), 1, "{pv}");
    assert_eq!(pv["invalid"][0]["code"], "server_name_duplicate", "{pv}");
    assert!(pv["invalid"][0]["message"].as_str().unwrap().ends_with("adında bir araç sunucusu zaten var"), "{pv}");
    // everything at once is refused; the chosen one is saved
    let r = c.request_raw("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": ["one", "two"] })).await;
    assert_eq!(r["error"]["details"]["code"], "server_name_duplicate", "{r}");
    let r = c.request_raw("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "names": ["dup"], "confirmedCommands": ["two"] })).await;
    assert_eq!(r["error"]["details"]["code"], "MCP_REVIEW_STALE", "{r}");
    assert!(r["error"]["message"].as_str().unwrap().starts_with("Kaydedilecek ayarlar"), "{r}");
    let r = c.request("polymind.mcp.import", json!({ "json": doc, "confirmed": true, "names": ["dup"], "confirmedCommands": ["one"] })).await;
    assert_eq!(r["servers"][0]["commandLine"], "one", "{r}");
    h.server.stop().await;
}

/// An import takes no server whose tools would have the names of those of another one.
#[tokio::test]
async fn an_import_refuses_a_name_too_close_to_a_saved_one() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let one = |name: &str| json!({ "mcpServers": { name: { "command": "one", "disabled": true } } }).to_string();
    let import = |doc: &str| json!({ "json": doc, "confirmed": true, "confirmedCommands": ["one"] });
    for _ in 0..2 {
        // the second time it replaces itself
        c.request("polymind.mcp.importPreview", json!({ "json": one("my srv") })).await;
        c.request("polymind.mcp.import", import(&one("my srv"))).await;
    }
    let mut texts = vec![];
    for locale in ["en", "tr"] {
        c.request("polymind.window.setLanguage", json!({ "locale": locale })).await;
        for method in ["polymind.mcp.importPreview", "polymind.mcp.import"] {
            let r = c.request_raw(method, import(&one("my_srv"))).await;
            assert_eq!(r["error"]["details"]["code"], "server_name_similar", "{r}");
            texts.push(r["error"]["message"].clone());
        }
    }
    assert!(texts[0] == texts[1] && texts[2] == texts[3] && texts[0] != texts[2], "{texts:?}");
    let doc = json!({ "mcpServers": { "my_srv": { "command": "one", "disabled": true }, "z": { "command": "one", "disabled": true } } }).to_string();
    let pv = c.request("polymind.mcp.importPreview", json!({ "json": doc })).await;
    assert_eq!((&pv["servers"][0]["name"], &pv["invalid"][0]["code"]), (&json!("z"), &json!("server_name_similar")), "{pv}");
    assert_eq!(c.request("polymind.mcp.list", json!({})).await["servers"].as_array().unwrap().len(), 1);
    h.server.stop().await;
}

#[tokio::test]
async fn media_models_generate_read_and_files_policy() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;

    let models = c.request("polymind.media.models", json!({})).await;
    let list = models["models"].as_array().unwrap();
    let sana = list.iter().find(|m| m["id"] == "pollinations/sana").expect("keyless sana model");
    assert_eq!(sana["keyless"], true);
    assert_eq!(sana["rateLimit"], json!({ "count": 1, "perSeconds": 45 }));
    assert_eq!(models["defaultImageModel"], "pollinations/sana");
    // no price text reaches the UI
    assert!(list.iter().all(|m| m.get("priceHint").is_none()));
    let flux = list.iter().find(|m| m["id"] == "pollinations/flux").unwrap();
    assert_eq!(flux["needsKey"], true);
    assert_eq!(flux["signupUrl"], "https://enter.pollinations.ai");
    // Pollinations is listed in the "no model ready" key steps of its locked models
    assert_eq!(flux["keySetup"]["name"], "Pollinations");
    assert_eq!(flux["keySetup"]["url"], "https://enter.pollinations.ai");

    // validation errors come back as errors, not panics
    assert_eq!(c.request_raw("polymind.media.generate", json!({ "kind": "image", "prompt": "", "models": ["fakeimg/tiny"] })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.media.generate", json!({ "kind": "bogus", "prompt": "x", "models": ["fakeimg/tiny"] })).await["ok"], false);

    let out = c.request("polymind.media.generate", json!({ "kind": "image", "prompt": "a cat", "models": ["fakeimg/tiny"], "size": "512x512" })).await;
    let job = out["jobs"][0].clone();
    // no pricing leaves the server: media answers carry no costUsd
    assert!(job.as_object().is_some_and(|o| !o.contains_key("costUsd")), "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    let ev = c.event(|e| e["event"] == "polymind.media.job" && e["payload"]["id"] == id.as_str() && e["payload"]["status"] == "succeeded").await;
    let path = ev["payload"]["assets"][0]["path"].as_str().unwrap().to_string();
    let jobs = c.request("polymind.media.jobs", json!({})).await;
    assert_eq!(jobs["jobs"][0]["status"], "succeeded");
    assert!(jobs["jobs"].as_array().unwrap().iter().all(|j| j.as_object().is_some_and(|o| !o.contains_key("costUsd"))), "{jobs}");

    let read = c.request("polymind.media.read", json!({ "path": path })).await;
    assert_eq!(read["mime"], "image/png");
    use base64::Engine as _;
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(read["base64"].as_str().unwrap()).unwrap(), PNG);

    // a failing provider yields a failed job with the message
    let out = c.request("polymind.media.generate", json!({ "kind": "image", "prompt": "boom", "models": ["fakeimg/tiny"] })).await;
    let id2 = out["jobs"][0]["id"].as_str().unwrap().to_string();
    let ev = c.event(|e| e["event"] == "polymind.media.job" && e["payload"]["id"] == id2.as_str() && e["payload"]["status"] == "failed").await;
    assert!(ev["payload"]["error"].as_str().unwrap().contains("exploded"));
    c.request("polymind.media.cancel", json!({ "jobId": id2 })).await;

    // a gallery item can be deleted: the job and its file are gone, other windows get a "deleted" event
    let del = c.request("polymind.media.delete", json!({ "jobId": id })).await;
    assert_eq!(del["deleted"], true);
    let ev = c.event(|e| e["event"] == "polymind.media.job" && e["payload"]["id"] == id.as_str() && e["payload"]["deleted"] == true).await;
    assert!(ev["payload"].get("costUsd").is_none());
    assert!(!std::path::Path::new(&path).exists());
    let jobs = c.request("polymind.media.jobs", json!({})).await;
    assert!(jobs["jobs"].as_array().unwrap().iter().all(|j| j["id"] != id.as_str()));
    assert_eq!(c.request("polymind.media.delete", json!({ "jobId": id })).await["deleted"], false);

    // files outside the studio are not readable (media.read) and programs are never launched (files.open)
    let secret = h.tmp.path().join("secret.txt");
    std::fs::write(&secret, "x").unwrap();
    assert_eq!(c.request_raw("polymind.media.read", json!({ "path": secret.to_string_lossy() })).await["ok"], false);
    let exe = h.tmp.path().join("run.exe");
    std::fs::write(&exe, "MZ").unwrap();
    assert_eq!(c.request_raw("polymind.files.open", json!({ "path": exe.to_string_lossy() })).await["ok"], false);
    h.server.stop().await;
}

#[tokio::test]
async fn knowledge_memory_and_session_switch() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;

    let col = c.request("polymind.knowledge.createCollection", json!({ "name": "Notes", "description": "test" })).await["collection"].clone();
    let cid = col["id"].as_str().unwrap().to_string();
    let dir = h.tmp.path().join("lib");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.md"), "# Plan\nThe quarterly zeppelin budget is approved for Ankara.\n").unwrap();
    assert_eq!(c.request_raw("polymind.knowledge.addPath", json!({ "collection": cid, "path": "Z:/nope/not-there" })).await["ok"], false);
    c.request("polymind.knowledge.addPath", json!({ "collection": cid, "path": dir.to_string_lossy() })).await;
    let done = c.event(|e| e["event"] == "polymind.knowledge.ingest" && e["payload"]["state"] == "done").await;
    assert_eq!(done["payload"]["report"]["added"], 1);

    let cols = c.request("polymind.knowledge.collections", json!({})).await;
    assert_eq!(cols["collections"][0]["documentCount"], 1);
    assert_eq!(cols["collections"][0]["ingesting"], false);
    let docs = c.request("polymind.knowledge.documents", json!({ "collection": cid })).await;
    assert_eq!(docs["documents"][0]["title"], "a.md");
    let hits = c.request("polymind.knowledge.search", json!({ "query": "zeppelin budget" })).await;
    assert_eq!(hits["hits"][0]["label"], "K1");
    assert!(hits["hits"][0]["text"].as_str().unwrap().contains("Ankara"));

    // re-index (nothing changed) works and reports through the same event
    c.request("polymind.knowledge.reindex", json!({ "collection": cid })).await;
    let done = c.event(|e| e["event"] == "polymind.knowledge.ingest" && e["payload"]["state"] == "done").await;
    assert_eq!(done["payload"]["report"]["added"], 0);

    // memory: personal + project scopes
    let m = c.request("polymind.memory.add", json!({ "content": "Prefers Turkish answers" })).await["memory"].clone();
    let proj_dir = h.tmp.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let proj = c.request("projects.register", json!({ "path": proj_dir.to_string_lossy() })).await;
    let pid = proj["id"].as_str().unwrap().to_string();
    c.request("polymind.memory.add", json!({ "content": "Uses pnpm", "projectId": pid })).await;
    // a project id nobody registered (and no memory uses) is refused with a code the page translates
    let ghost = c.request_raw("polymind.memory.add", json!({ "content": "Ghost fact", "projectId": "ghost-project" })).await;
    assert_eq!(ghost["ok"], false);
    assert_eq!(ghost["error"]["details"]["code"], "unknown_project", "{ghost}");
    let personal = c.request("polymind.memory.list", json!({})).await;
    assert_eq!(personal["memories"].as_array().unwrap().len(), 1);
    let project = c.request("polymind.memory.list", json!({ "projectId": pid })).await;
    assert_eq!(project["memories"].as_array().unwrap().len(), 1);
    let upd = c.request("polymind.memory.update", json!({ "id": m["id"], "content": "Prefers Turkish replies" })).await;
    assert_eq!(upd["memory"]["content"], "Prefers Turkish replies");
    assert_eq!(c.request("polymind.memory.forget", json!({ "id": m["id"] })).await["forgotten"], true);

    // "use library in chat" per session
    let s = c.request("sessions.create", json!({ "label": "Chat A" })).await;
    let key = s["key"].as_str().unwrap().to_string();
    let list = c.request("polymind.knowledge.sessions", json!({})).await;
    let row = list["sessions"].as_array().unwrap().iter().find(|r| r["key"] == key.as_str()).expect("session listed");
    assert_eq!(row["enabled"], false);
    c.request("polymind.knowledge.sessionSet", json!({ "key": key, "enabled": true })).await;
    let list = c.request("polymind.knowledge.sessions", json!({})).await;
    assert_eq!(list["sessions"].as_array().unwrap().iter().find(|r| r["key"] == key.as_str()).unwrap()["enabled"], true);

    c.request("polymind.knowledge.deleteCollection", json!({ "collection": cid })).await;
    assert_eq!(c.request("polymind.knowledge.collections", json!({})).await["collections"].as_array().unwrap().len(), 0);
    h.server.stop().await;
}

#[tokio::test]
async fn documents_listing_and_open_policy() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    std::fs::write(h.docs.join("report.pdf"), b"%PDF-1.4").unwrap();
    std::fs::write(h.docs.join("tool.exe"), b"MZ").unwrap();
    let l = c.request("polymind.artifacts.list", json!({})).await;
    let files = l["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    let exe = files.iter().find(|f| f["name"] == "tool.exe").unwrap();
    assert_eq!(exe["openable"], false);
    // executables are never launched; missing files are rejected
    assert_eq!(c.request_raw("polymind.files.open", json!({ "path": exe["path"] })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.files.reveal", json!({ "path": h.docs.join("missing.pdf").to_string_lossy() })).await["ok"], false);
    h.server.stop().await;
}

#[tokio::test]
async fn open_and_reveal_refuse_system_files_without_saying_whether_they_exist() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (system, missing) = if cfg!(windows) {
        (r"C:\Windows\win.ini", r"C:\Windows\no-such-file-pm.ini")
    } else {
        ("/etc/hosts", "/etc/no-such-file-pm.conf")
    };
    let hidden_dir = h.tmp.path().join(".private");
    std::fs::create_dir_all(&hidden_dir).unwrap();
    std::fs::write(hidden_dir.join("key.txt"), "x").unwrap();
    let hidden = hidden_dir.join("key.txt").to_string_lossy().to_string();
    let mut messages = vec![];
    for method in ["polymind.files.reveal", "polymind.files.open"] {
        for path in [system, missing, hidden.as_str(), "relative/report.pdf"] {
            let r = c.request_raw(method, json!({ "path": path })).await;
            assert_eq!(r["ok"], false, "{method} {path}: {r}");
            // `/etc/hosts` has no openable type, so open refuses it by type before looking at the disk
            let code = r["error"]["details"]["code"].as_str().unwrap_or_default().to_string();
            if method == "polymind.files.open" && !path.ends_with(".pdf") && !path.ends_with(".txt") {
                assert_eq!(code, "FILE_TYPE_NOT_OPENABLE", "{method} {path}: {r}");
            } else {
                assert_eq!(code, "FILE_NOT_ALLOWED", "{method} {path}: {r}");
                messages.push(r["error"]["message"].clone());
            }
        }
    }
    // the same words for an existing system file, a missing one and a hidden one
    messages.dedup();
    assert_eq!(messages.len(), 1, "{messages:?}");
    // html is not opened from here (it could run scripts in the browser)
    std::fs::write(h.docs.join("page.html"), "<p>x</p>").unwrap();
    let r = c.request_raw("polymind.files.open", json!({ "path": h.docs.join("page.html").to_string_lossy() })).await;
    assert_eq!(r["error"]["details"]["code"], "FILE_TYPE_NOT_OPENABLE", "{r}");
    let l = c.request("polymind.artifacts.list", json!({})).await;
    assert_eq!(l["files"].as_array().unwrap().iter().find(|f| f["name"] == "page.html").unwrap()["openable"], false);
    h.server.stop().await;
}

#[tokio::test]
async fn a_generation_takes_only_pictures_from_the_users_folders_and_whole_counts() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    // the default temp folder name starts with a dot, and hidden folders are refused
    let mine = tempfile::Builder::new().prefix("pictures-").tempdir().unwrap();
    let ask = |extra: Value| {
        let mut p = json!({ "kind": "image", "prompt": "x", "models": ["fakeimg/tiny"] });
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    let pic = mine.path().join("cat.png");
    std::fs::write(&pic, PNG).unwrap();
    let text = mine.path().join("notes.png");
    std::fs::write(&text, "a private note").unwrap();
    let hidden = mine.path().join(".keys");
    std::fs::create_dir(&hidden).unwrap();
    std::fs::write(hidden.join("cat.png"), PNG).unwrap();
    let mut refused = vec![(text, "input_not_image"), (hidden.join("cat.png"), "FILE_NOT_ALLOWED"), (mine.path().join("gone.png"), "input_not_found"), (mine.path().to_path_buf(), "input_is_folder")];
    if cfg!(unix) {
        refused.push(("/etc/passwd".into(), "FILE_NOT_ALLOWED"));
    }
    for (path, code) in refused {
        let r = c.request_raw("polymind.media.generate", ask(json!({ "inputPath": path.to_string_lossy() }))).await;
        assert_eq!(r["error"]["details"]["code"], code, "{}: {r}", path.display());
    }
    for bad in [json!("3"), json!(-1), json!(1.5), json!(0)] {
        let r = c.request_raw("polymind.media.generate", ask(json!({ "count": bad }))).await;
        assert_eq!(r["error"]["details"]["code"], "bad_count", "{bad}: {r}");
    }
    // the refusals follow the window's language
    let (mut tr, _) = Client::open(&h).await;
    tr.request("polymind.window.setLanguage", json!({ "locale": "tr" })).await;
    for (bad, text) in [(json!({ "count": "3" }), "Adet 1 ile 8"), (json!({ "count": 0 }), "Adet 1 ile 8"), (json!({ "size": "9999999x1" }), "Boyut GENİŞLİK")] {
        let r = tr.request_raw("polymind.media.generate", ask(bad)).await;
        assert!(r["error"]["message"].as_str().unwrap().starts_with(text), "{r}");
    }
    assert!(c.request("polymind.media.jobs", json!({})).await["jobs"].as_array().unwrap().is_empty(), "no job was started");
    c.request("polymind.media.generate", ask(json!({ "inputPath": pic.to_string_lossy(), "count": 1 }))).await;
    h.server.stop().await;
}

#[tokio::test]
async fn library_changes_reach_the_other_window_and_refusals_are_coded() {
    let h = harness().await;
    let (mut a, _) = Client::open(&h).await;
    let (mut b, _) = Client::open(&h).await;
    let changed = |reason: &'static str| move |e: &Value| e["event"] == "polymind.knowledge.ingest" && e["payload"]["state"] == "changed" && e["payload"]["reason"] == reason;
    let col = a.request("polymind.knowledge.createCollection", json!({ "name": "Notlar" })).await["collection"]["id"].as_str().unwrap().to_string();
    assert_eq!(b.event(changed("created")).await["payload"]["collection"], col.as_str());
    let doc = h.tmp.path().join("plan.md");
    std::fs::write(&doc, "# Plan\nA short text about the plan.\n").unwrap();
    a.request("polymind.knowledge.addPath", json!({ "collection": col, "path": doc.to_string_lossy() })).await;
    a.event(|e| e["event"] == "polymind.knowledge.ingest" && e["payload"]["state"] == "done").await;
    // the running mark is cleared right after that event
    while a.request("polymind.knowledge.collections", json!({})).await["collections"][0]["ingesting"] == true {
        tokio::task::yield_now().await;
    }
    let id = a.request("polymind.knowledge.documents", json!({ "collection": col })).await["documents"][0]["id"].clone();
    a.request("polymind.knowledge.removeDocument", json!({ "collection": col, "document": id })).await;
    b.event(changed("document_removed")).await;

    for (method, params, code) in [
        ("polymind.knowledge.createCollection", json!({ "name": "Notlar" }), "collection_exists"),
        ("polymind.knowledge.createCollection", json!({ "name": "x".repeat(200) }), "collection_name"),
        ("polymind.knowledge.deleteCollection", json!({ "collection": "nope" }), "unknown_collection"),
        ("polymind.knowledge.addPath", json!({ "collection": "nope", "path": doc.to_string_lossy() }), "unknown_collection"),
        ("polymind.knowledge.createCollection", json!({ "name": "\u{0301}" }), "collection_name"),
        ("polymind.memory.add", json!({ "content": "x".repeat(3000) }), "too_long"),
    ] {
        let r = a.request_raw(method, params).await;
        assert_eq!(r["error"]["details"]["code"], code, "{method}: {r}");
        assert!(!r["error"]["message"].as_str().unwrap().starts_with("invalid:"), "{r}");
    }
    a.request("polymind.knowledge.deleteCollection", json!({ "collection": col })).await;
    b.event(changed("deleted")).await;
    h.server.stop().await;
}

#[tokio::test]
async fn a_project_has_one_memory_list_whether_named_by_id_or_folder() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let dir = h.tmp.path().join("proj");
    std::fs::create_dir_all(&dir).unwrap();
    let id = c.request("projects.register", json!({ "path": dir.to_string_lossy() })).await["id"].as_str().unwrap().to_string();
    let folder = h.store.list_projects().await.unwrap().iter().find(|p| p.id == id).unwrap().path.to_string_lossy().to_string();
    let first = c.request("polymind.memory.add", json!({ "content": "Uses cargo", "projectId": id })).await;
    assert_eq!(first["existed"], false);
    // what an older version saved under the id stays part of the project
    h.knowledge.remember(Some(&id), "Old fact", &[]).await.unwrap();
    assert_eq!(c.request("polymind.memory.add", json!({ "content": " Uses cargo ", "projectId": folder })).await["existed"], true);
    assert_eq!(c.request("polymind.memory.add", json!({ "content": "Old fact", "projectId": folder })).await["existed"], true);
    for key in [&id, &folder] {
        assert_eq!(c.request("polymind.memory.list", json!({ "projectId": key })).await["memories"].as_array().unwrap().len(), 2, "{key}");
    }
    let r = c.request_raw("polymind.memory.update", json!({ "id": first["memory"]["id"], "content": "Old fact" })).await;
    assert_eq!(r["error"]["details"]["code"], "duplicate", "{r}");
    assert!(c.request("polymind.memory.list", json!({})).await["memories"].as_array().unwrap().is_empty(), "personal memories are apart");
    h.server.stop().await;
}
