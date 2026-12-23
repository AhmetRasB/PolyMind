//! Memory + search area (`polymind.memory.*` management methods, `webSearch.status`): real UiServer over WebSocket with an
//! in-memory knowledge store and an in-memory SQLite store. No network.

use std::collections::VecDeque;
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

struct Harness {
    server: UiServer,
    url: String,
    token: String,
    port: u16,
    store: Arc<SqliteStore>,
    knowledge: Arc<pm_knowledge::KnowledgeStore>,
}

async fn harness() -> Harness {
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
    let knowledge = Arc::new(pm_knowledge::KnowledgeStore::open_in_memory().unwrap());
    let extras = UiExtras { knowledge: Some(knowledge.clone()), ..Default::default() };
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), server, store, knowledge }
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
}


async fn add_project(h: &Harness, id: &str, name: &str, path: &str) {
    h.store
        .upsert_project(&Project { id: id.into(), name: name.into(), path: path.into(), created_at: 1, last_opened_at: None })
        .await
        .unwrap();
}

fn ids(v: &Value) -> Vec<String> {
    v["memories"].as_array().unwrap().iter().map(|m| m["content"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn methods_are_advertised_and_replace_the_empty_web_search() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["polymind.memory.overview", "polymind.memory.entries", "polymind.memory.setDisabled", "polymind.memory.setScopeEnabled", "polymind.memory.clear", "polymind.memory.export", "polymind.memory.importPreview", "polymind.memory.import", "webSearch.status"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    let ov = c.request("polymind.memory.overview", json!({})).await;
    assert_eq!(ov["available"], true);
    assert_eq!(ov["total"], 0);
    h.server.stop().await;
}

#[tokio::test]
async fn memories_of_every_scope_can_be_listed_disabled_and_switched_per_project() {
    let h = harness().await;
    add_project(&h, "p1", "Acme API", "/w/acme").await;
    let (mut c, _) = Client::open(&h).await;
    // saved the way the chat `remember` tool does (project key = folder) and through the Studio method (project id)
    h.knowledge.remember(None, "Prefers answers in Turkish", &[]).await.unwrap();
    h.knowledge.remember(Some("/w/acme"), "Uses pnpm and Vite", &[]).await.unwrap();
    c.request("polymind.memory.add", json!({ "content": "Deploys with fly.io", "projectId": "p1" })).await;
    h.knowledge.remember(Some("/gone/old"), "Old project fact", &[]).await.unwrap();

    let ov = c.request("polymind.memory.overview", json!({})).await;
    assert_eq!(ov["total"], 4);
    assert_eq!(ov["personal"]["count"], 1);
    let projects = ov["projects"].as_array().unwrap();
    let acme = projects.iter().find(|p| p["name"] == "Acme API").unwrap();
    assert_eq!(acme["count"], 2, "folder-keyed and id-keyed memories are one project: {ov}");
    assert_eq!(acme["key"], "/w/acme");
    let orphan = projects.iter().find(|p| p["key"] == "/gone/old").unwrap();
    assert_eq!(orphan["known"], false);
    assert_eq!(orphan["name"], "old");

    let all = c.request("polymind.memory.entries", json!({})).await;
    assert_eq!(all["total"], 4);
    let only_acme = c.request("polymind.memory.entries", json!({ "scope": "project", "projectKey": "/w/acme" })).await;
    assert_eq!(only_acme["total"], 2);
    let personal = c.request("polymind.memory.entries", json!({ "scope": "personal" })).await;
    assert_eq!(ids(&personal), vec!["Prefers answers in Turkish"]);
    let q = c.request("polymind.memory.entries", json!({ "query": "PNPM vite" })).await;
    assert_eq!(ids(&q), vec!["Uses pnpm and Vite"]);
    let bad = c.request_raw("polymind.memory.entries", json!({ "scope": "project", "projectKey": "/nope" })).await;
    assert_eq!(bad["ok"], false);

    // disable one memory: still listed, flagged, but hidden from recall and the prompt block
    let pnpm = only_acme["memories"].as_array().unwrap().iter().find(|m| m["content"] == "Uses pnpm and Vite").unwrap()["id"].as_str().unwrap().to_string();
    let r = c.request("polymind.memory.setDisabled", json!({ "id": pnpm, "disabled": true })).await;
    assert_eq!(r["memory"]["disabled"], true);
    assert_eq!(r["memory"]["active"], false);
    let ctx_text = h.knowledge.memory_context(Some("/w/acme"), "package manager pnpm", 500).await;
    assert!(!ctx_text.contains("pnpm"), "{ctx_text}");
    assert!(ctx_text.contains("fly.io") || ctx_text.contains("Turkish"));
    assert_eq!(h.knowledge.search_memories(Some("/w/acme"), "pnpm", 5).await.unwrap().len(), 0);
    let visible = c.request("polymind.memory.entries", json!({ "includeDisabled": false })).await;
    assert_eq!(visible["total"], 3);
    c.request("polymind.memory.setDisabled", json!({ "id": pnpm, "disabled": false })).await;
    assert!(h.knowledge.memory_context(Some("/w/acme"), "pnpm", 500).await.contains("pnpm"));

    // per-project switch covers memories saved under the folder and under the id
    c.request("polymind.memory.setScopeEnabled", json!({ "scope": "project", "projectKey": "/w/acme", "enabled": false })).await;
    let ov = c.request("polymind.memory.overview", json!({})).await;
    let acme = ov["projects"].as_array().unwrap().iter().find(|p| p["name"] == "Acme API").unwrap().clone();
    assert_eq!(acme["enabled"], false);
    assert_eq!(acme["active"], 0);
    assert_eq!(acme["count"], 2);
    let ctx_text = h.knowledge.memory_context(Some("/w/acme"), "pnpm fly", 500).await;
    assert!(!ctx_text.contains("pnpm") && !ctx_text.contains("fly.io"), "{ctx_text}");
    assert!(ctx_text.contains("Turkish"), "personal memories stay on: {ctx_text}");
    assert!(h.knowledge.list_active_memories(Some("p1"), true).await.unwrap().iter().all(|m| m.project_id.is_none()));
    c.request("polymind.memory.setScopeEnabled", json!({ "scope": "project", "projectKey": "/w/acme", "enabled": true })).await;
    assert!(h.knowledge.memory_context(Some("/w/acme"), "pnpm", 500).await.contains("pnpm"));

    // personal switch
    c.request("polymind.memory.setScopeEnabled", json!({ "scope": "personal", "enabled": false })).await;
    assert_eq!(c.request("polymind.memory.overview", json!({})).await["personal"]["enabled"], false);
    assert!(!h.knowledge.memory_context(None, "Turkish", 500).await.contains("Turkish"));
    c.request("polymind.memory.setScopeEnabled", json!({ "scope": "personal", "enabled": true })).await;

    // an unknown project key is rejected on clear only when scope is wrong; clearing a project removes both key styles
    let cl = c.request("polymind.memory.clear", json!({ "scope": "project", "projectKey": "/w/acme" })).await;
    assert_eq!(cl["removed"], 2);
    assert_eq!(c.request("polymind.memory.overview", json!({})).await["total"], 2);
    assert_eq!(c.request("polymind.memory.clear", json!({ "scope": "personal" })).await["removed"], 1);
    assert_eq!(c.request_raw("polymind.memory.clear", json!({ "scope": "everything" })).await["ok"], false);
    h.server.stop().await;
}

#[tokio::test]
async fn a_forgotten_memory_loses_its_disabled_flag_and_edits_show_up() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut other, _) = Client::open(&h).await;
    let m = c.request("polymind.memory.add", json!({ "content": "temp fact" })).await["memory"].clone();
    // a page open in another window is told
    let told = loop {
        let f = other.read().await;
        if f["event"] == "polymind.memory.changed" {
            break f;
        }
    };
    assert!(told["payload"]["reason"].is_string() && told["payload"].get("content").is_none(), "{told}");
    let id = m["id"].as_str().unwrap();
    c.request("polymind.memory.setDisabled", json!({ "id": id, "disabled": true })).await;
    c.request("polymind.memory.update", json!({ "id": id, "content": "edited fact" })).await;
    let e = c.request("polymind.memory.entries", json!({})).await;
    assert_eq!(e["memories"][0]["content"], "edited fact");
    assert_eq!(e["memories"][0]["disabled"], true, "editing keeps the switch");
    c.request("polymind.memory.forget", json!({ "id": id })).await;
    assert!(h.knowledge.disabled_memory_ids().await.unwrap().is_empty());
    assert_eq!(c.request("polymind.memory.entries", json!({})).await["total"], 0);
    h.server.stop().await;
}

#[tokio::test]
async fn export_round_trips_through_import() {
    let h = harness().await;
    add_project(&h, "p1", "Acme API", "/w/acme").await;
    let (mut c, _) = Client::open(&h).await;
    h.knowledge.remember(None, "Likes tea", &["drink".into()]).await.unwrap();
    h.knowledge.remember(Some("/w/acme"), "Uses axum", &[]).await.unwrap();

    let md = c.request("polymind.memory.export", json!({ "format": "markdown" })).await;
    assert_eq!(md["count"], 2);
    let text = md["content"].as_str().unwrap();
    assert!(text.contains("## Personal") && text.contains("## Project: Acme API") && text.contains("- Uses axum"), "{text}");
    let js = c.request("polymind.memory.export", json!({ "format": "json", "scope": "personal" })).await;
    assert_eq!(js["count"], 1);
    let doc: Value = serde_json::from_str(js["content"].as_str().unwrap()).unwrap();
    assert_eq!(doc["format"], "polymind-memory");
    assert_eq!(doc["memories"][0]["tags"][0], "drink");
    assert_eq!(c.request_raw("polymind.memory.export", json!({ "format": "csv" })).await["ok"], false);

    // import the markdown export into a clean store: sections route to the right scope
    h.knowledge.clear_memories(None).await.unwrap();
    h.knowledge.clear_memories(Some("/w/acme")).await.unwrap();
    let pv = c.request("polymind.memory.importPreview", json!({ "text": text })).await;
    assert_eq!(pv["format"], "markdown");
    assert_eq!(pv["counts"]["new"], 2);
    let items = pv["items"].as_array().unwrap();
    assert_eq!(items[0]["scope"], "personal");
    assert_eq!(items[1]["scope"], "project");
    assert_eq!(items[1]["projectKey"], "/w/acme");
    let done = c.request("polymind.memory.import", json!({ "items": items })).await;
    assert_eq!(done["imported"], 2);
    assert_eq!(h.knowledge.list_memories(Some("/w/acme"), false).await.unwrap().len(), 1);
    assert_eq!(h.knowledge.list_memories(None, false).await.unwrap().len(), 1);

    // the JSON export imports too, keeping tags; running it again reports duplicates
    let pv = c.request("polymind.memory.importPreview", json!({ "text": js["content"] })).await;
    assert_eq!(pv["format"], "json");
    assert_eq!(pv["counts"]["duplicate"], 1);
    let again = c.request("polymind.memory.import", json!({ "items": pv["items"] })).await;
    assert_eq!(again["imported"], 0);
    assert_eq!(again["duplicates"], 1);
    h.server.stop().await;
}

#[tokio::test]
async fn import_preview_flags_duplicates_long_and_bad_input() {
    let h = harness().await;
    add_project(&h, "p1", "Acme API", "/w/acme").await;
    let (mut c, _) = Client::open(&h).await;
    h.knowledge.remember(None, "already here", &[]).await.unwrap();
    let long = "x".repeat(2001);
    let text = format!("- already here\n- fresh one\n- fresh one\n- {long}\n");
    let pv = c.request("polymind.memory.importPreview", json!({ "text": text })).await;
    assert_eq!(pv["counts"], json!({ "new": 1, "duplicate": 2, "invalid": 1 }));
    let st: Vec<&str> = pv["items"].as_array().unwrap().iter().map(|i| i["status"].as_str().unwrap()).collect();
    assert_eq!(st, vec!["duplicate", "new", "duplicate", "tooLong"]);

    // a chosen target project applies to items without a section; ids work as keys
    let pv = c.request("polymind.memory.importPreview", json!({ "text": "one\ntwo", "scope": "project", "projectKey": "p1" })).await;
    assert_eq!(pv["items"][0]["projectKey"], "/w/acme");
    assert_eq!(pv["items"].as_array().unwrap().len(), 2);
    assert_eq!(c.request_raw("polymind.memory.importPreview", json!({ "text": "x", "scope": "project" })).await["ok"], false);
    assert_eq!(c.request_raw("polymind.memory.importPreview", json!({ "text": "   " })).await["ok"], false);
    // import refuses items without a project when they claim project scope and reports failures per item
    let r = c.request("polymind.memory.import", json!({ "items": [{ "content": "ok" }, { "content": "p", "scope": "project" }, { "content": "" }] })).await;
    assert_eq!(r["imported"], 1);
    assert_eq!(r["failed"].as_array().unwrap().len(), 2);
    // the same text twice in one import is saved once and counted once
    let r = c.request("polymind.memory.import", json!({ "items": [{ "content": "twice" }, { "content": "twice" }] })).await;
    assert_eq!(r["imported"], 1);
    assert_eq!(r["duplicates"], 1);
    assert_eq!(c.request_raw("polymind.memory.import", json!({})).await["ok"], false);
    h.server.stop().await;
}

#[tokio::test]
async fn an_unknown_project_is_never_created_and_unreadable_characters_are_dropped() {
    let h = harness().await;
    add_project(&h, "p1", "Acme API", "/w/acme").await;
    h.knowledge.remember(Some("/gone/old"), "Old project fact", &[]).await.unwrap();
    let (mut c, _) = Client::open(&h).await;
    let long = "x".repeat(2001);
    let r = c
        .request(
            "polymind.memory.import",
            json!({ "items": [
                { "content": "evil", "scope": "project", "projectKey": "/etc/passwd" },
                { "content": "by id", "scope": "project", "projectKey": "p1" },
                { "content": "old one", "scope": "project", "projectKey": "/gone/old" },
                { "content": long },
                { "content": "nul\u{0} bidi\u{202E} ok" },
            ] }),
        )
        .await;
    assert_eq!(r["imported"], 3, "{r}");
    let failed: Vec<(u64, &str)> = r["failed"].as_array().unwrap().iter().map(|f| (f["index"].as_u64().unwrap(), f["code"].as_str().unwrap())).collect();
    assert_eq!(failed, [(0, "unknown_project"), (3, "too_long")]);
    let ov = c.request("polymind.memory.overview", json!({})).await;
    assert!(!ov.to_string().contains("passwd"), "{ov}");
    let all = c.request("polymind.memory.entries", json!({ "scope": "personal" })).await;
    assert_eq!(all["memories"][0]["content"], "nul bidi ok");
    // the same text again, characters included, is the same memory
    let r = c.request("polymind.memory.import", json!({ "items": [{ "content": "nul\u{0} bidi\u{202E} ok" }] })).await;
    assert_eq!((&r["imported"], &r["duplicates"]), (&json!(0), &json!(1)));
    for (method, params) in [
        ("polymind.memory.importPreview", json!({ "text": "x", "scope": "project", "projectKey": "/nope" })),
        ("polymind.memory.setScopeEnabled", json!({ "scope": "project", "projectKey": "/nope", "enabled": false })),
        ("polymind.memory.entries", json!({ "scope": "project", "projectKey": "/nope" })),
    ] {
        let r = c.request_raw(method, params).await;
        assert_eq!(r["error"]["details"]["code"], "unknown_project", "{method}: {r}");
    }
}

#[tokio::test]
async fn web_search_status_lists_free_options_from_the_catalog() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let st = c.request("webSearch.status", json!({})).await;
    // the test harness registers no tools, so there is no built-in search
    assert_eq!(st["enabled"], false);
    assert_eq!(st["route"]["kind"], "disabled");
    assert_eq!(st["builtin"]["available"], false);
    assert!(st["providers"].is_array());
    let opts = st["freeOptions"].as_array().unwrap();
    for id in ["duckduckgo", "searxng", "exa"] {
        let o = opts.iter().find(|o| o["id"] == id).unwrap_or_else(|| panic!("{id} missing"));
        assert_eq!(o["installed"], false);
    }
    assert!(opts.iter().all(|o| o["name"].is_string()));
    h.server.stop().await;
}

#[tokio::test]
async fn memory_fixes_search_edit_import_and_off_state() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    // Turkish dotted / dotless I match in any case
    c.request("polymind.memory.add", json!({ "content": "Lives in İstanbul" })).await;
    for q in ["istanbul", "ISTANBUL", "İSTANBUL"] {
        assert_eq!(c.request("polymind.memory.entries", json!({ "query": q })).await["total"], 1, "{q}");
    }
    // adding the same text again says it already existed
    std::thread::sleep(std::time::Duration::from_millis(5));
    let again = c.request("polymind.memory.add", json!({ "content": "Lives in İstanbul" })).await;
    assert_eq!(again["existed"], true);
    // editing into another memory's text is refused with a code; editing a deleted memory says not_found
    let other = c.request("polymind.memory.add", json!({ "content": "double click test" })).await;
    assert_eq!(other["existed"], false);
    let id = other["memory"]["id"].as_str().unwrap().to_string();
    let r = c.request_raw("polymind.memory.update", json!({ "id": id, "content": "Lives in İstanbul" })).await;
    assert_eq!(r["error"]["details"]["code"], "duplicate");
    c.request("polymind.memory.forget", json!({ "id": id })).await;
    let r = c.request_raw("polymind.memory.update", json!({ "id": id, "content": "x" })).await;
    assert_eq!(r["error"]["details"]["code"], "not_found");

    // a switched-off memory stays off through a JSON export and import
    let m = c.request("polymind.memory.add", json!({ "content": "quiet fact" })).await["memory"].clone();
    c.request("polymind.memory.setDisabled", json!({ "id": m["id"], "disabled": true })).await;
    let js = c.request("polymind.memory.export", json!({ "format": "json" })).await;
    let md = c.request("polymind.memory.export", json!({ "format": "markdown" })).await;
    assert!(md["content"].as_str().unwrap().contains("- quiet fact _(off)_\n"), "{md}");
    h.knowledge.clear_memories(None).await.unwrap();
    let pv = c.request("polymind.memory.importPreview", json!({ "text": js["content"] })).await;
    c.request("polymind.memory.import", json!({ "items": pv["items"] })).await;
    let all = c.request("polymind.memory.entries", json!({})).await;
    let quiet = all["memories"].as_array().unwrap().iter().find(|m| m["content"] == "quiet fact").unwrap();
    assert_eq!(quiet["disabled"], true);

    // a long list can be imported in parts: entries already saved do not use up the limit
    h.knowledge.clear_memories(None).await.unwrap();
    let text: String = (0..1200).map(|i| format!("- fact number {i}\n")).collect();
    let pv = c.request("polymind.memory.importPreview", json!({ "text": text })).await;
    assert_eq!(pv["counts"]["new"], 1000);
    assert_eq!(pv["truncated"], true);
    let news: Vec<Value> = pv["items"].as_array().unwrap().iter().filter(|i| i["status"] == "new").cloned().collect();
    c.request("polymind.memory.import", json!({ "items": news })).await;
    let pv = c.request("polymind.memory.importPreview", json!({ "text": text })).await;
    assert_eq!(pv["counts"]["new"], 200);
    assert_eq!(pv["truncated"], false);
    h.server.stop().await;
}
