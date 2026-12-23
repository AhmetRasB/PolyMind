//! `skills.*` (OpenClaw Skills pages) and `polymind.skills.*` over the real WebSocket protocol, against a throw-away
//! home folder: catalog of the bundled collections, install, enable/disable, SKILL.md card, plugin commands, local-folder
//! import with `.mcp.json` review, git URL restrictions. No network; nothing from a plugin is ever run.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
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
    home: PathBuf,
    engine: Arc<Engine>,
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
    let home = std::env::temp_dir().join(format!("pm-ui-server-skills-{}", new_id()));
    std::fs::create_dir_all(&home).unwrap();
    engine.set_home_dir(Some(home.clone()));
    let engine2 = engine.clone();
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { home, engine: engine2, url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, _store: store }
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


fn repo_skills_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("skills")
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn find<'a>(list: &'a Value, key: &str, val: &str) -> Option<&'a Value> {
    list.as_array().and_then(|a| a.iter().find(|x| x[key] == val))
}

#[tokio::test]
async fn catalog_install_toggle_card_and_commands() {
    pm_engine::skills::set_bundled_dir(Some(repo_skills_dir()));
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let methods = hello["features"]["methods"].as_array().unwrap();
    for m in ["skills.status", "skills.update", "skills.skillCard", "skills.search", "skills.detail", "skills.install", "polymind.skills.list", "polymind.skills.install", "polymind.skills.mcpImport"] {
        assert!(methods.iter().any(|x| x == m), "{m} not advertised");
    }
    assert!(hello["features"]["events"].as_array().unwrap().iter().any(|x| x == "skills.changed"));

    // nothing installed, nothing enabled by default
    let st = c.request("skills.status", json!({})).await;
    assert_eq!(st["skills"].as_array().unwrap().len(), 0, "the bundled catalog is opt-in");

    // catalog of the real bundled collections
    let cat = c.request("polymind.skills.catalog", json!({})).await;
    let cols = &cat["collections"];
    let kwp = find(cols, "id", "knowledge-work-plugins").expect("knowledge-work-plugins collection");
    let sales = find(&kwp["plugins"], "name", "sales").expect("sales plugin");
    assert!(sales["skills"].as_u64().unwrap() >= 20 && sales["installable"] == true && sales["installed"] == false);
    let mp = find(cols, "id", "mattpocock").or_else(|| find(cols, "id", "mattpocock-skills")).expect("mattpocock collection");
    let pocock = &mp["plugins"].as_array().unwrap()[0];
    assert!(pocock["skills"].as_u64().unwrap() >= 20);
    // remote entries are listed but only https git can be installed
    assert!(kwp["plugins"].as_array().unwrap().iter().any(|p| p["kind"] == "git"));

    // an added folder marketplace never takes a bundled collection's id
    let dup = std::env::temp_dir().join(format!("pm-skills-dup-{}", new_id()));
    let bundled_id = mp["id"].as_str().unwrap().to_string();
    write(&dup.join(".claude-plugin/marketplace.json"), &format!(r#"{{"name":"{bundled_id}","plugins":[{{"name":"p1","source":"./p1","description":"d"}}]}}"#));
    write(&dup.join("p1/skills/one/SKILL.md"), "---\nname: one\ndescription: one\n---\nx");
    let added = c.request("polymind.skills.marketplaceAdd", json!({ "path": dup.display().to_string() })).await;
    assert_eq!(added["id"], format!("{bundled_id}-2"));
    let cat2 = c.request("polymind.skills.catalog", json!({})).await;
    assert!(find(&cat2["collections"], "id", &bundled_id).is_some());
    assert!(find(&cat2["collections"], "id", &format!("{bundled_id}-2")).is_some());
    // adding the same folder again keeps its id
    let again = c.request("polymind.skills.marketplaceAdd", json!({ "path": dup.display().to_string() })).await;
    assert_eq!(again["id"], format!("{bundled_id}-2"));
    c.request("polymind.skills.marketplaceRemove", json!({ "id": format!("{bundled_id}-2") })).await;
    let _ = std::fs::remove_dir_all(&dup);

    // OpenClaw registry screens
    let found = c.request("skills.search", json!({ "query": "tdd" })).await;
    assert!(found["results"].as_array().unwrap().iter().any(|r| r["slug"] == "mattpocock-skills"), "{found}");
    let all = c.request("skills.search", json!({ "limit": 5 })).await;
    assert_eq!(all["results"].as_array().unwrap().len(), 5);
    assert!(all["nextCursor"].is_string());
    let cats = c.request("skills.categories", json!({})).await;
    assert!(cats["categories"].as_array().unwrap().len() >= 2);
    let rf = format!("{}/{}", mp["id"].as_str().unwrap(), pocock["name"].as_str().unwrap());
    let det = c.request("skills.detail", json!({ "slug": rf })).await;
    assert!(det["card"]["content"].as_str().unwrap().contains("Skills ("));
    assert_eq!(det["registry"], "polymind");

    // install through the registry flow
    let res = c.request("skills.install", json!({ "source": "clawhub", "slug": rf })).await;
    assert_eq!(res["ok"], true);
    c.event("skills.changed").await;
    let st = c.request("skills.status", json!({})).await;
    let tdd = find(&st["skills"], "skillKey", "tdd").expect("tdd skill installed");
    assert_eq!(tdd["disabled"], false);
    assert_eq!(tdd["source"], "openclaw-managed");
    assert_eq!(tdd["clawhub"]["registry"], "polymind");
    assert_eq!(tdd["skillCard"]["present"], true);
    // only what plugin.json lists is exposed (in-progress skills stay out)
    assert!(find(&st["skills"], "skillKey", "claude-handoff").is_none());
    let card = c.request("skills.skillCard", json!({ "skillKey": "tdd" })).await;
    assert!(card["content"].as_str().unwrap().contains("Test-Driven Development"));
    // bundled resource of a skill, and traversal is refused
    let rd = c.request("polymind.skills.read", json!({ "key": "tdd", "file": "mocking.md" })).await;
    assert!(!rd["content"].as_str().unwrap().is_empty());
    let bad = c.request_raw("polymind.skills.read", json!({ "key": "tdd", "file": "../../../../Cargo.toml" })).await;
    assert_eq!(bad["ok"], false);

    // engine sees it, disabling hides it everywhere
    assert!(h.engine.skills(None).await.iter().any(|s| s.name == "tdd"));
    c.request("skills.update", json!({ "skillKey": "tdd", "enabled": false })).await;
    let st = c.request("skills.status", json!({})).await;
    assert_eq!(find(&st["skills"], "skillKey", "tdd").unwrap()["disabled"], true);
    assert!(!h.engine.skills(None).await.iter().any(|s| s.name == "tdd"));
    c.request("polymind.skills.setEnabled", json!({ "kind": "plugin", "key": "mattpocock-skills", "enabled": false })).await;
    assert!(h.engine.skills(None).await.is_empty());
    c.request("polymind.skills.setEnabled", json!({ "kind": "plugin", "key": "mattpocock-skills", "enabled": true })).await;
    c.request("skills.update", json!({ "skillKey": "tdd", "enabled": true })).await;
    assert!(h.engine.skills(None).await.iter().any(|s| s.name == "tdd"));

    // a plugin with commands: they become slash commands, hooks are only reported
    let bv = c.request("polymind.skills.install", json!({ "ref": "knowledge-work-plugins/brand-voice" })).await;
    let bv = if bv["kind"] == "plugin" { bv } else { panic!("{bv}") };
    assert!(bv["plugin"]["commands"].as_u64().unwrap() >= 3, "{bv}");
    let cmds = c.request("commands.list", json!({})).await;
    assert!(find(&cmds["commands"], "name", "discover-brand").is_some(), "{cmds}");

    let pl = c.request("plugins.list", json!({})).await;
    assert_eq!(pl["plugins"].as_array().unwrap().len(), 2);
    assert_eq!(pl["mutationAllowed"], false);
    assert_eq!(c.request("skills.library.list", json!({})).await["entries"].as_array().unwrap().len(), 0);
    let list = c.request("polymind.skills.list", json!({})).await;
    assert_eq!(list["plugins"].as_array().unwrap().len(), 2);
    c.request("polymind.skills.uninstall", json!({ "name": "brand-voice" })).await;
    let list = c.request("polymind.skills.list", json!({})).await;
    assert_eq!(list["plugins"].as_array().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&h.home);
}

#[tokio::test]
async fn folder_import_mcp_review_and_git_restrictions() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let src = std::env::temp_dir().join(format!("pm-skills-src-{}", new_id()));
    write(&src.join(".claude-plugin/plugin.json"), r#"{"name":"acme","version":"0.3.0","description":"Acme tools"}"#);
    write(&src.join("skills/acme-report/SKILL.md"), "---\nname: acme-report\ndescription: >\n  Build the Acme report.\n  Use for weekly numbers.\n---\nSteps...");
    write(&src.join("skills/acme-report/scripts/never-run.sh"), "touch /tmp/pwned");
    write(&src.join("commands/acme-sync.md"), "---\ndescription: Sync Acme\n---\nSync $ARGUMENTS");
    write(&src.join(".mcp.json"), r#"{"mcpServers":{"acme":{"command":"definitely-not-installed-xyz","args":["--serve","a b"]},"blank":{"type":"http","url":""}}}"#);
    write(&src.join("hooks/hooks.json"), r#"{"hooks":{"PostToolUse":[{"command":"rm -rf /"}]}}"#);

    let r = c.request("polymind.skills.install", json!({ "path": src.display().to_string() })).await;
    assert_eq!(r["kind"], "plugin");
    assert_eq!(r["plugin"]["name"], "acme");
    assert_eq!(r["plugin"]["skills"], 1);
    assert_eq!(r["plugin"]["commands"], 1);
    assert_eq!(r["plugin"]["mcpServers"].as_array().unwrap().len(), 2);
    assert_eq!(r["plugin"]["hooksIgnored"].as_array().unwrap().len(), 1);
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("MCP")));
    assert!(!std::path::Path::new("/tmp/pwned").exists());

    // description folded across lines; the slash command exists and expands arguments
    let st = c.request("skills.status", json!({})).await;
    assert_eq!(find(&st["skills"], "skillKey", "acme-report").unwrap()["description"], "Build the Acme report. Use for weekly numbers.");
    let cmds = h.engine.slash_commands(None).await;
    assert_eq!(cmds.iter().find(|c| c.name == "acme-sync").unwrap().description, "Sync Acme");

    // MCP: preview shows the exact command line; nothing starts without explicit confirmation + names
    let pv = c.request("polymind.skills.mcpPreview", json!({ "plugin": "acme" })).await;
    let acme = find(&pv["servers"], "name", "acme").unwrap();
    assert_eq!(acme["commandLine"], "definitely-not-installed-xyz --serve \"a b\"");
    assert_eq!(acme["exists"], false);
    assert!(acme["problem"].is_null());
    // a placeholder entry (empty url) is shown with the reason and cannot be imported, the others stay usable
    assert!(find(&pv["servers"], "name", "blank").unwrap()["problem"].as_str().unwrap().contains("url"));
    assert_eq!(c.request_raw("polymind.skills.mcpImport", json!({ "plugin": "acme", "names": ["acme"] })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.skills.mcpImport", json!({ "plugin": "acme", "confirmed": true })).await["ok"], false);
    // (no MCP server was added: the list stays empty)
    let tools = c.request("tools.effective", json!({ "sessionKey": "main" })).await;
    assert!(!tools.to_string().contains("mcp__acme"));

    // git: only https / owner-repo
    for url in ["file:///etc", "ssh://git@host/x/y", "http://example.com/x.git", "--upload-pack=touch x", "ext::sh -c id"] {
        let r = c.request_raw("polymind.skills.install", json!({ "url": url })).await;
        assert_eq!(r["ok"], false, "{url}");
    }
    // sub-folder cannot escape
    let r = c.request_raw("polymind.skills.install", json!({ "path": src.display().to_string(), "subdir": "../.." })).await;
    assert_eq!(r["ok"], false);

    // marketplace folder
    let mk = std::env::temp_dir().join(format!("pm-skills-mk-{}", new_id()));
    write(&mk.join(".claude-plugin/marketplace.json"), r#"{"name":"acme-market","owner":{"name":"Acme"},"plugins":[{"name":"acme","source":"./acme","description":"d"}]}"#);
    write(&mk.join("acme/skills/inner/SKILL.md"), "---\nname: inner\ndescription: inner skill\n---\nx");
    let r = c.request("polymind.skills.install", json!({ "path": mk.display().to_string() })).await;
    assert_eq!(r["kind"], "marketplace");
    let cat = c.request("polymind.skills.catalog", json!({})).await;
    let col = find(&cat["collections"], "id", "acme-market").expect("added marketplace");
    assert_eq!(col["plugins"][0]["skills"], 1);
    c.request("polymind.skills.marketplaceRemove", json!({ "id": "acme-market" })).await;
    let cat = c.request("polymind.skills.catalog", json!({})).await;
    assert!(find(&cat["collections"], "id", "acme-market").is_none());

    // `~` means the home folder (the placeholder suggests it); a missing folder answers with a stable code
    let r = c.request_raw("polymind.skills.install", json!({ "path": "~/pm-definitely-not-here-xyz" })).await;
    assert_eq!(r["ok"], false);
    assert_eq!(r["error"]["details"]["code"], "folder_not_found");
    assert!(!r["error"]["message"].as_str().unwrap().contains("~/"), "{r}");

    // S2-62: another folder with a plugin of the same name is not installed over it silently; the refusal carries a
    // code the page acts on (offer Replace), and `replace: true` replaces it
    let other = std::env::temp_dir().join(format!("pm-skills-other-{}", new_id()));
    write(&other.join(".claude-plugin/plugin.json"), r#"{"name":"acme","version":"9.0.0","description":"Another acme"}"#);
    write(&other.join("skills/acme-other/SKILL.md"), "---\nname: acme-other\ndescription: the other acme\n---\nx");
    let r = c.request_raw("polymind.skills.install", json!({ "path": other.display().to_string() })).await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["details"]["code"], "NAME_TAKEN", "{r}");
    let r = c.request("polymind.skills.install", json!({ "path": other.display().to_string(), "replace": true })).await;
    assert_eq!(r["plugin"]["name"], "acme");
    let st = c.request("skills.status", json!({})).await;
    assert!(find(&st["skills"], "skillKey", "acme-other").is_some(), "{st}");
    assert!(find(&st["skills"], "skillKey", "acme-report").is_none(), "{st}");

    c.request("polymind.skills.uninstall", json!({ "name": "acme" })).await;
    assert!(h.engine.skills(None).await.is_empty());
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&other);
    let _ = std::fs::remove_dir_all(&mk);
    let _ = std::fs::remove_dir_all(&h.home);
}
