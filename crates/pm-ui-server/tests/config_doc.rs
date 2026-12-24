//! `config.get/patch/set` for tool (MCP) servers over the real WebSocket protocol: what is refused before anything is
//! saved, hidden values, renaming, and the defaults of a setting taken out. No network, no program is started.

use std::sync::atomic::{AtomicBool, Ordering};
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

/// A database that can refuse to delete an "Always allow".
struct Stuck {
    db: Arc<SqliteStore>,
    keeps_grants: AtomicBool,
}

macro_rules! pass_on {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $out:ty;)*) => {
        #[async_trait::async_trait]
        impl Store for Stuck {
            async fn delete_session_grant(&self, session_id: &str, grant_key: &str) -> PmResult<bool> {
                if self.keeps_grants.load(Ordering::SeqCst) {
                    return Err(PmError::Other("the database cannot be written".into()));
                }
                self.db.delete_session_grant(session_id, grant_key).await
            }
            $(async fn $name(&self, $($arg: $ty),*) -> PmResult<$out> {
                self.db.$name($($arg),*).await
            })*
        }
    };
}

pass_on! {
    list_projects() -> Vec<Project>;
    upsert_project(p: &Project) -> ();
    delete_project(id: &str) -> ();
    list_sessions(project_id: Option<&str>, include_archived: bool) -> Vec<SessionMeta>;
    get_session(id: &str) -> Option<SessionMeta>;
    upsert_session(s: &SessionMeta) -> ();
    delete_session(id: &str) -> ();
    child_sessions(parent_id: &str) -> Vec<SessionMeta>;
    list_messages(session_id: &str) -> Vec<Message>;
    append_message(session_id: &str, m: &Message) -> ();
    update_message(session_id: &str, m: &Message) -> ();
    truncate_after(session_id: &str, message_id: &str) -> ();
    search_messages(query: &str, limit: usize) -> Vec<(SessionMeta, Message)>;
    list_agents() -> Vec<AgentProfile>;
    upsert_agent(a: &AgentProfile) -> ();
    delete_agent(id: &str) -> ();
    list_checkpoints(session_id: &str) -> Vec<Checkpoint>;
    add_checkpoint(c: &Checkpoint) -> ();
    record_usage(u: &UsageRecord) -> ();
    usage_summary(q: &UsageQuery) -> UsageSummary;
    recent_usage(limit: usize) -> Vec<UsageRecord>;
    kv_get(key: &str) -> Option<Value>;
    kv_set(key: &str, value: &Value) -> ();
    kv_delete(key: &str) -> ();
    kv_list(prefix: &str) -> Vec<(String, Value)>;
    list_session_grants() -> Vec<SessionGrant>;
    put_session_grant(g: &SessionGrant) -> ();
}

struct Harness {
    server: UiServer,
    mcp: Arc<pm_mcp::McpManager>,
    engine: Arc<Engine>,
    store: Arc<Stuck>,
    port: u16,
}

async fn harness() -> Harness {
    let store = Arc::new(Stuck { db: SqliteStore::open_in_memory().unwrap(), keeps_grants: AtomicBool::new(false) });
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(NoFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine: engine.clone(), router, store: store.clone(), mcp: mcp.clone(), gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let port = server.start().await.unwrap().port();
    Harness { server, mcp, engine, store, port }
}

struct Client {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness, locale: &str) -> Client {
        let mut req = format!("ws://127.0.0.1:{}/", h.port).into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, next_id: 0 };
        let r = c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": locale, "auth": { "token": h.server.token() } })).await;
        assert_eq!(r["ok"], true, "{r}");
        c
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        loop {
            match tokio::time::timeout(Duration::from_secs(20), self.ws.next()).await.expect("timeout waiting for frame") {
                Some(Ok(WsMsg::Text(t))) => {
                    let f: Value = serde_json::from_str(&t).unwrap();
                    if f["type"] == "res" && f["id"] == id.as_str() {
                        return f;
                    }
                }
                Some(Ok(_)) => {}
                other => panic!("socket ended: {other:?}"),
            }
        }
    }

    async fn patch(&mut self, doc: Value) -> Value {
        self.request("config.patch", json!({ "raw": doc.to_string() })).await
    }

    async fn servers(&mut self, patch: Value) -> Value {
        self.patch(json!({ "mcp": { "servers": patch } })).await
    }
}

fn code(r: &Value) -> &str {
    r["error"]["details"]["code"].as_str().unwrap_or("(none)")
}

#[tokio::test]
async fn a_tool_server_that_cannot_work_is_refused_before_anything_is_saved() {
    let h = harness().await;
    let mut en = Client::open(&h, "en").await;
    let mut tr = Client::open(&h, "tr").await;
    let r = en.servers(json!({ "fs": { "command": "definitely-not-installed", "enabled": false } })).await;
    assert_eq!(r["ok"], true, "{r}");
    // the answer already knows the new server
    assert_eq!(r["payload"]["config"]["mcp"]["servers"]["fs"]["command"], "definitely-not-installed", "{r}");
    let before = en.request("config.get", json!({})).await["payload"]["hash"].clone();
    let off = |extra: Value| {
        let mut e = json!({ "enabled": false });
        e.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        e
    };
    for (name, entry, want) in [
        ("web", off(json!({ "url": "file:///etc/passwd" })), "invalid_config"),
        ("web", off(json!({ "url": "junk" })), "invalid_config"),
        ("web", off(json!({ "command": "definitely-not-installed", "timeoutSecs": -5 })), "invalid_config"),
        ("fs", json!({ "timeoutSecs": -5 }), "invalid_config"),
        (&"n".repeat(5_000), off(json!({ "command": "definitely-not-installed" })), "server_name_too_long"),
        ("a\u{FFFC}b", off(json!({ "command": "definitely-not-installed" })), "server_name_hidden"),
        (" fs ", off(json!({ "command": "other" })), "server_name_duplicate"),
        ("web", off(json!({ "command": "definitely-not-installed", "env": { "K": "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}" } })), "MCP_VALUE_NEEDED"),
    ] {
        // the setting next to it is not saved either
        let doc = json!({ "polymind": { "maxTurns": 7 }, "mcp": { "servers": { name: entry } } });
        let (e, t) = (en.patch(doc.clone()).await, tr.patch(doc).await);
        assert_eq!((code(&e), code(&t)), (want, want), "{e}");
        assert_ne!(e["error"]["message"], t["error"]["message"], "both languages");
        assert!(e["error"]["message"].as_str().unwrap().len() < 400);
    }
    assert_eq!(en.request("config.get", json!({})).await["payload"]["hash"], before);
    // two new names that become one
    let r = en.servers(json!({ "a": off(json!({ "command": "definitely-not-installed" })), "a ": off(json!({ "command": "definitely-not-installed-2" })) })).await;
    assert_eq!(code(&r), "server_name_duplicate");
    h.server.stop().await;
}

#[tokio::test]
async fn hidden_values_survive_a_rename_and_are_never_mixed_up() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let args = json!(["--api-key", "hush1", "https://a:hush2@h.invalid/", "https://b:hush3@h.invalid/"]);
    let r = c.servers(json!({ "r1": { "enabled": false, "command": "definitely-not-installed", "args": args, "env": { "K": "hush4" } } })).await;
    assert!(r["ok"] == true && !r.to_string().contains("hush"), "{r}");
    let shown = c.request("config.get", json!({})).await["payload"].clone();
    assert!(!shown.to_string().contains("hush"), "{shown}");
    let entry = shown["config"]["mcp"]["servers"]["r1"].clone();
    // the whole entry under a new name, as it was shown
    let r = c.servers(json!({ "r1": null, "r2": entry })).await;
    assert_eq!(r["ok"], true, "{r}");
    let list = h.mcp.list().await;
    assert_eq!(list.len(), 1);
    let McpTransport::Stdio { args: saved, env, .. } = &list[0].config.transport else { panic!("stdio") };
    assert_eq!((list[0].config.name.as_str(), json!(saved), env["K"].as_str()), ("r2", args, "hush4"));
    // one of two arguments that look the same is taken out; a copy has no saved values
    let r = c.servers(json!({ "r2": { "args": ["--api-key", entry["args"][1], entry["args"][3]] } })).await;
    assert_eq!(code(&r), "MCP_VALUE_NEEDED", "{r}");
    let r = c.servers(json!({ "r3": entry })).await;
    assert_eq!(code(&r), "MCP_VALUE_NEEDED", "{r}");
    assert_eq!(json!(h.mcp.list().await[0].config), json!(list[0].config));
    // settings taken out are gone
    assert_eq!(code(&c.servers(json!({ "r2": { "timeoutSecs": 30, "autoApprove": ["t"] } })).await), "MCP_UNKNOWN_TOOL");
    assert_eq!(h.mcp.list().await[0].config.timeout_secs, None, "nothing of a refused change is saved");
    assert_eq!(c.servers(json!({ "r2": { "timeoutSecs": 30 } })).await["ok"], true);
    assert_eq!(h.mcp.list().await[0].config.timeout_secs, Some(30));
    assert_eq!(c.servers(json!({ "r2": { "timeoutSecs": null, "autoApprove": null } })).await["ok"], true);
    let now = h.mcp.list().await[0].config.clone();
    assert_eq!((now.timeout_secs, now.auto_approve.len()), (None, 0));
    h.server.stop().await;
}

/// What nobody reviewed does not start: a server written into the settings document is saved switched off.
#[tokio::test]
async fn a_server_written_into_the_document_is_saved_switched_off() {
    let h = harness().await;
    let mut en = Client::open(&h, "en").await;
    let mut tr = Client::open(&h, "tr").await;
    let saved = |name: &'static str| {
        let mcp = h.mcp.clone();
        async move { mcp.list().await.into_iter().find(|s| s.config.name == name).unwrap().config }
    };
    let program = "definitely-not-installed";
    let r = en.servers(json!({ "p": { "command": program, "enabled": true } })).await;
    let notice = r["payload"]["notices"][0].clone();
    assert_eq!((&notice["code"], &notice["servers"]), (&json!("MCP_SAVED_OFF"), &json!(["p"])), "{r}");
    assert_eq!(r["payload"]["config"]["mcp"]["servers"]["p"]["enabled"], false, "{r}");
    assert!(!saved("p").await.enabled);
    let r = tr.servers(json!({ "p2": { "command": program } })).await;
    assert!(!saved("p2").await.enabled);
    assert_ne!(r["payload"]["notices"][0]["message"].as_str().unwrap().replace("p2", "p"), notice["message"].as_str().unwrap(), "both languages");
    // the whole document
    let get = en.request("config.get", json!({})).await["payload"].clone();
    let mut doc = get["config"].clone();
    doc["mcp"]["servers"]["p3"] = json!({ "command": program });
    let r = en.request("config.set", json!({ "raw": doc.to_string(), "baseHash": get["hash"] })).await;
    assert_eq!(r["payload"]["notices"][0]["servers"], json!(["p3"]), "{r}");
    assert!(!saved("p3").await.enabled);
    // a server that is on, with an approval: another program switches it off and takes the approval away
    let mut on = saved("p").await;
    (on.enabled, on.auto_approve) = (true, vec!["read".into()]);
    h.mcp.save(on).await.unwrap();
    let r = en.servers(json!({ "p": { "args": ["other"] } })).await;
    assert_eq!(r["payload"]["notices"][0]["code"], "MCP_SAVED_OFF", "{r}");
    let now = saved("p").await;
    assert_eq!((now.enabled, now.auto_approve.len()), (false, 0));
    // one that is saved can be switched on, in a change of its own
    let r = en.servers(json!({ "p": { "enabled": true } })).await;
    assert!(r["ok"] == true && r["payload"]["notices"].is_null(), "{r}");
    assert!(saved("p").await.enabled);
    h.server.stop().await;
}

/// A document that says less than the saved one (no `enabled`) is no change, however often it is saved.
#[tokio::test]
async fn saving_the_same_servers_twice_changes_nothing() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let mut doc = c.request("config.get", json!({})).await["payload"]["config"].clone();
    doc["mcp"]["servers"] = json!({ "t2": { "command": "definitely-not-installed", "args": ["a"] } });
    for round in 0..3 {
        let hash = c.request("config.get", json!({})).await["payload"]["hash"].clone();
        let r = c.request("config.set", json!({ "raw": doc.to_string(), "baseHash": hash })).await;
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!((r["payload"]["noop"] == true, r["payload"]["hash"] == hash), (round > 0, round > 0), "{r}");
        assert!(!h.mcp.list().await[0].config.enabled, "round {round}");
    }
    let r = c.servers(json!({ "t2": { "enabled": null } })).await;
    assert_eq!(r["payload"]["noop"], true, "{r}");
    assert!(!h.mcp.list().await[0].config.enabled);
    h.server.stop().await;
}

/// Approvals belong to the server they were given to: under a new name, or put back after it was deleted, it is saved
/// switched off and without them, and the answer says so.
#[tokio::test]
async fn a_server_with_approvals_can_be_renamed_and_put_back() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    assert_eq!(c.servers(json!({ "off": { "command": "definitely-not-installed", "enabled": false } })).await["ok"], true);
    let mut cfg = h.mcp.list().await[0].config.clone();
    cfg.auto_approve = vec!["a".into(), "b".into()];
    h.mcp.save(cfg).await.unwrap();
    // an approval taken away is gone, also when another one is named twice
    let entry = c.request("config.get", json!({})).await["payload"]["config"]["mcp"]["servers"]["off"].clone();
    assert_eq!(entry["autoApprove"], json!(["a", "b"]));
    for patch in [json!({ "off": null, "off2": entry }), json!({ "off2": null }), json!({ "off": entry })] {
        let r = c.servers(patch.clone()).await;
        assert_eq!(r["ok"], true, "{r}");
        if patch["off2"].is_null() && patch["off"].is_null() {
            assert!(h.mcp.list().await.is_empty() && r["payload"]["notices"].is_null());
            continue;
        }
        assert_eq!((&r["payload"]["notices"][0]["code"], r["payload"]["notices"].as_array().unwrap().len()), (&json!("MCP_APPROVALS_CLEARED"), 1), "{r}");
        let list = h.mcp.list().await;
        assert_eq!((list.len(), list[0].config.enabled, list[0].config.auto_approve.len()), (1, false, 0));
    }
    let mut cfg = h.mcp.list().await[0].config.clone();
    cfg.auto_approve = vec!["a".into(), "b".into()];
    h.mcp.save(cfg).await.unwrap();
    assert_eq!(c.servers(json!({ "off": { "autoApprove": ["a", "a"] } })).await["ok"], true);
    assert_eq!(h.mcp.list().await[0].config.auto_approve, ["a"]);
    h.server.stop().await;
}

/// What the user allowed for the tools of a server outside its entry ("Always allow" in a chat, the global list) goes when
/// the server runs something else, gets another name or is deleted, and only then.
#[tokio::test]
async fn approvals_outside_the_entry_follow_the_server() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let program = json!({ "command": "definitely-not-installed", "enabled": false });
    assert_eq!(c.servers(json!({ "run": program, "off": program, "sec": program, "keep": program })).await["ok"], true);
    let chat = h.engine.create_session(Default::default()).await.unwrap().id;
    let names: Vec<String> = ["run", "off", "sec", "keep", "left"].iter().map(|s| format!("mcp__{s}__a")).collect();
    for tool in &names {
        h.store.put_session_grant(&SessionGrant { session_id: chat.clone(), grant_key: format!("{tool}|Mcp|"), tool: tool.clone(), approval_id: None, created_at: 1 }).await.unwrap();
    }
    let mut cfg = h.engine.config();
    cfg.auto_approve.mcp_tool_allowlist = names;
    h.engine.update_config(cfg);

    let mut left = vec!["run", "off", "sec", "keep", "left"];
    for (patch, gone) in [
        // the same program: nothing goes
        (json!({ "run": { "timeoutSecs": 9 }, "keep": { "enabled": false } }), None),
        (json!({ "run": { "args": ["other"] } }), Some("run")),
        (json!({ "off": null, "off2": program }), Some("off")),
        (json!({ "sec": null }), Some("sec")),
        // a new server does not get what was left for one that had its name before
        (json!({ "left": program }), Some("left")),
    ] {
        let r = c.servers(patch.clone()).await;
        assert_eq!(r["ok"], true, "{r}");
        match gone {
            Some(name) => {
                left.retain(|n| *n != name);
                let n = &r["payload"]["notices"];
                assert_eq!((&n[0]["code"], &n[0]["servers"], n.as_array().unwrap().len()), (&json!("MCP_APPROVALS_CLEARED"), &json!([name]), 1), "{patch}: {r}");
            }
            None => assert!(r["payload"]["notices"].is_null(), "{r}"),
        }
        let want: Vec<String> = left.iter().map(|s| format!("mcp__{s}__a")).collect();
        assert_eq!(h.engine.config().auto_approve.mcp_tool_allowlist, want, "{patch}");
        assert_eq!(json!(want), r["payload"]["config"]["polymind"]["autoApprove"]["mcpToolAllowlist"]);
        let mut grants: Vec<String> = h.store.list_session_grants().await.unwrap().into_iter().map(|g| g.tool).collect();
        grants.sort_by_key(|g| want.iter().position(|w| w == g));
        assert_eq!(grants, want, "{patch}");
    }
    h.server.stop().await;
}

/// The global list of tools that never ask takes no tool that no saved server lists, whichever way it is written.
#[tokio::test]
async fn the_global_list_takes_no_tool_nobody_has_seen() {
    let h = harness().await;
    let mut en = Client::open(&h, "en").await;
    let mut tr = Client::open(&h, "tr").await;
    assert_eq!(en.servers(json!({ "run": { "command": "definitely-not-installed", "enabled": false } })).await["ok"], true);
    let list = json!({ "mcpToolAllowlist": ["mcp__run__a", "mcp__ghost__nobody_saw"] });
    let mut texts = vec![];
    for c in [&mut en, &mut tr] {
        let doc = c.patch(json!({ "polymind": { "autoApprove": list } })).await;
        let page = c.request("polymind.autoApprove.set", json!({ "scope": "global", "patch": list })).await;
        assert_eq!((code(&doc), code(&page)), ("MCP_UNKNOWN_TOOL", "MCP_UNKNOWN_TOOL"), "{doc} {page}");
        texts.push(doc["error"]["message"].clone());
    }
    assert_ne!(texts[0], texts[1], "both languages");
    assert!(h.engine.config().auto_approve.mcp_tool_allowlist.is_empty());
    h.server.stop().await;
}

#[tokio::test]
async fn a_section_taken_out_goes_back_to_its_defaults_and_refusals_follow_the_window() {
    let h = harness().await;
    let mut c = Client::open(&h, "tr").await;
    let count = |r: &Value| r["payload"]["config"]["polymind"]["aliases"].as_object().unwrap().len();
    let first = count(&c.request("config.get", json!({})).await);
    assert_eq!(first, Router::default_aliases().len());
    for gone in [json!({ "polymind": { "aliases": null } }), json!({ "polymind": null })] {
        // an empty list is what the user asked for, a missing one is not
        let none: serde_json::Map<String, Value> = Router::default_aliases().iter().map(|a| (a.handle.clone(), Value::Null)).collect();
        let r = c.patch(json!({ "polymind": { "aliases": none } })).await;
        assert_eq!(count(&r), 0, "{r}");
        let r = c.patch(gone).await;
        assert_eq!(count(&r), first, "{r}");
    }
    for (doc, want, text) in [
        (json!({ "polymind": { "routing": { "sort": "zz" } } }), "invalid_config", "izin verilen"),
        (json!({ "polymind": { "maxTurns": 0 } }), "invalid_config", "1 ile 1000"),
        (json!({ "polymind": { "routing": { "maxPriceInput": -1 } } }), "invalid_config", "pozitif bir sayı"),
        (json!({ "polymind": { "routing": { "maxTokens": 0 } } }), "invalid_config", "geçersiz yapılandırma: polymind.routing.maxTokens"),
        (json!({ "ui": 5 }), "invalid_config", "beklenen: nesne"),
        (json!({ "agents": { "defaults": { "model": { "primary": "groq/openai/gpt-oss-120b", "fallbacks": ["junk"] } } } }), "bad_fallback", "biçiminde değil"),
    ] {
        let r = c.patch(doc).await;
        assert_eq!(code(&r), want, "{r}");
        assert!(r["error"]["message"].as_str().unwrap().contains(text), "{r}");
    }
    h.server.stop().await;
}

/// A document that is refused because approvals cannot be removed saves nothing: no setting, no server, no approval.
#[tokio::test]
async fn a_document_refused_for_its_approvals_saves_nothing() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let program = json!({ "command": "definitely-not-installed", "enabled": false });
    assert_eq!(c.servers(json!({ "f1": program, "f2": program, "f3": program })).await["ok"], true);
    let mut cfg = h.mcp.list().await.into_iter().find(|s| s.config.name == "f2").unwrap().config;
    cfg.auto_approve = vec!["a".into(), "b".into()];
    h.mcp.save(cfg).await.unwrap();
    let mut cfg = h.engine.config();
    cfg.auto_approve.mcp_tool_allowlist = vec!["mcp__f1__a".into(), "mcp__f2__a".into()];
    h.engine.update_config(cfg);
    let chat = h.engine.create_session(Default::default()).await.unwrap().id;
    h.store.put_session_grant(&SessionGrant { session_id: chat, grant_key: "mcp__f1__a|Mcp|".into(), tool: "mcp__f1__a".into(), approval_id: None, created_at: 1 }).await.unwrap();

    let doc = json!({
        "polymind": { "maxTurns": 77, "globalInstructions": "new" },
        "ui": { "prefs": { "theme": "x" } },
        "mcp": { "servers": { "f1": { "args": ["other"] }, "f2": { "autoApprove": ["a"], "timeoutSecs": 9 }, "f3": null, "f4": program } },
    });
    // (not the note of where the folder of a chat is, which any look at the chats may write, nor what the router learns on
    // its own about the models)
    let saved = async || h.store.kv_list("").await.unwrap().into_iter().filter(|(k, _)| !k.starts_with("access/home/") && !k.starts_with("router/")).collect::<Vec<_>>();
    let before = (c.request("config.get", json!({})).await["payload"].clone(), json!(h.mcp.list().await), saved().await);
    h.store.keeps_grants.store(true, Ordering::SeqCst);
    let r = c.patch(doc.clone()).await;
    assert_eq!(code(&r), "approvals_not_removed", "{r}");
    let after = (c.request("config.get", json!({})).await["payload"].clone(), json!(h.mcp.list().await), saved().await);
    assert_eq!(before, after);
    assert_eq!(h.engine.config().max_turns, EngineConfig::default().max_turns);
    assert_eq!(h.store.list_session_grants().await.unwrap().len(), 1);

    // the same document once the database can be written
    h.store.keeps_grants.store(false, Ordering::SeqCst);
    let r = c.patch(doc).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!((&r["payload"]["notices"][0]["code"], &r["payload"]["notices"][0]["servers"]), (&json!("MCP_APPROVALS_CLEARED"), &json!(["f1"])), "{r}");
    assert_eq!(h.engine.config().max_turns, 77);
    assert_eq!(h.engine.config().auto_approve.mcp_tool_allowlist, ["mcp__f2__a"]);
    let list = h.mcp.list().await;
    let f2 = &list.iter().find(|s| s.config.name == "f2").unwrap().config;
    assert_eq!((list.len(), f2.auto_approve.as_slice(), f2.timeout_secs), (3, ["a".to_string()].as_slice(), Some(9)));
    h.server.stop().await;
}

/// Two servers whose tools would have the same names are never both saved.
#[tokio::test]
async fn a_name_that_gives_the_tool_names_of_another_server_is_refused() {
    let h = harness().await;
    let mut en = Client::open(&h, "en").await;
    let mut tr = Client::open(&h, "tr").await;
    let program = json!({ "command": "definitely-not-installed", "enabled": false });
    assert_eq!(en.servers(json!({ "my srv": program })).await["ok"], true);
    let doc = json!({ "polymind": { "maxTurns": 77 }, "mcp": { "servers": { "my_srv": program } } });
    let (e, t) = (en.patch(doc.clone()).await, tr.patch(doc).await);
    assert_eq!((code(&e), code(&t)), ("server_name_similar", "server_name_similar"), "{e}");
    assert!(e["error"]["message"].as_str().unwrap().contains("too close to 'my srv'"), "{e}");
    assert!(t["error"]["message"].as_str().unwrap().contains("'my srv' adına çok yakın"), "{t}");
    assert_eq!(code(&en.servers(json!({ "çay": program, "şay": program })).await), "server_name_similar");
    assert_eq!((h.mcp.list().await.len(), h.engine.config().max_turns), (1, EngineConfig::default().max_turns));
    // a new name for the same server is fine
    let r = en.servers(json!({ "my srv": null, "my_srv": program })).await;
    assert_eq!(r["ok"], true, "{r}");
    let list = h.mcp.list().await;
    assert_eq!((list.len(), list[0].config.name.as_str()), (1, "my_srv"));
    h.server.stop().await;
}

/// A command for a server that has an address is not used, and the answer says so.
#[tokio::test]
async fn settings_the_kind_of_server_does_not_use_are_named() {
    let h = harness().await;
    let mut en = Client::open(&h, "en").await;
    let mut tr = Client::open(&h, "tr").await;
    let web = json!({ "url": "http://127.0.0.1:9/mcp", "headers": { "X-Mode": "a" }, "enabled": false });
    let r = en.servers(json!({ "web": web })).await;
    assert!(r["ok"] == true && r["payload"]["notices"].is_null(), "{r}");
    let saved = json!(h.mcp.list().await[0].config);
    let patch = json!({ "web": { "command": "definitely-not-installed", "args": ["a"], "env": {} } });
    let (e, t) = (en.servers(patch.clone()).await, tr.servers(patch).await);
    for (r, text) in [(&e, "were not saved"), (&t, "kaydedilmedi")] {
        let n = &r["payload"]["notices"];
        assert_eq!((&r["payload"]["noop"], n.as_array().unwrap().len()), (&json!(true), 1), "{r}");
        assert_eq!((&n[0]["code"], &n[0]["servers"]), (&json!("MCP_SETTINGS_IGNORED"), &json!(["web"])));
        let message = n[0]["message"].as_str().unwrap();
        assert!(message.contains(text) && message.contains("web (command, args)"), "{message}");
    }
    assert_eq!(json!(h.mcp.list().await[0].config), saved);
    // beside a real change
    let r = en.servers(json!({ "web": { "timeoutSecs": 9, "command": "definitely-not-installed" } })).await;
    assert!(r["payload"]["noop"].is_null() && r["payload"]["notices"][0]["code"] == "MCP_SETTINGS_IGNORED", "{r}");
    // with the other kind the command counts; the address left over from before was not written by the user
    let r = en.servers(json!({ "web": { "transport": "stdio", "command": "definitely-not-installed" } })).await;
    assert!(r["ok"] == true && r["payload"]["notices"].is_null(), "{r}");
    assert!(matches!(&h.mcp.list().await[0].config.transport, McpTransport::Stdio { command, .. } if command == "definitely-not-installed"));
    let r = en.servers(json!({ "web": { "transport": "stdio", "url": "http://127.0.0.1:9/other" } })).await;
    assert!(r["payload"]["notices"][0]["message"].as_str().unwrap().contains("web (url)"), "{r}");
    h.server.stop().await;
}
