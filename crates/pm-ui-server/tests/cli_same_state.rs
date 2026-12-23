//! One fake sign-in CLI, asked for on the four pages that show it: Accounts (`polymind.cli.detect`), Dashboard
//! (`polymind.dashboard.overview`), Systems (`polymind.system.info`) and Council (`polymind.council.agents` and
//! `.members`). They must all tell the same state, also right after it changed (S1-24).
//!
//! The fake is a shell script in a temp folder. The router finds it through the catalog's `cliCommand`, Council through
//! `CouncilEnv::bin_overrides`; PATH is not touched. This file is its own test process with one test, so the variables
//! set here (an empty config folder for the CLI, scripted local runtimes) change no other test.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_council::CouncilEnv;
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiExtras, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

const PROVIDER: &str = "claude-cli";
const AGENT: &str = "claude";

// ---------------------------------------------------------------- the fake CLI

/// `<dir>/claude`: answers `--version` and `auth status` from the file `state` next to it.
struct FakeCli {
    dir: tempfile::TempDir,
}

const SCRIPT: &str = r#"#!/bin/sh
read -r state < "${0%/*}/state"
[ "$state" = broken ] && { echo "cannot start" >&2; exit 1; }
[ "$1" = --version ] && { echo "9.9.9 (fake)"; exit 0; }
case "$state" in
  ready) echo "Logged in"; exit 0 ;;
  signed_out) echo "Not logged in" ;;
  sign_in_again) echo "Your login has expired" ;;
  not_eligible) echo "This service is not available for your account" ;;
esac
exit 1
"#;

impl FakeCli {
    fn new(state: &str) -> Self {
        let cli = Self { dir: tempfile::tempdir().unwrap() };
        cli.set(state);
        cli
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join(AGENT)
    }

    /// Puts the CLI in a state; `not_installed` removes the program.
    fn set(&self, state: &str) {
        std::fs::write(self.dir.path().join("state"), format!("{state}\n")).unwrap();
        if state == "not_installed" {
            std::fs::remove_file(self.path()).unwrap();
        } else if !self.path().exists() {
            std::fs::write(self.path(), SCRIPT).unwrap();
            std::fs::set_permissions(self.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

// ---------------------------------------------------------------- server and client

/// Only the fake CLI's provider, so nothing else is listed, started or asked over the network.
fn catalog(cli: &Path) -> String {
    let all: Vec<Value> = serde_json::from_str(Router::builtin_catalog()).unwrap();
    let mut one: Vec<Value> = all.into_iter().filter(|p| p["id"] == PROVIDER).collect();
    assert_eq!(one.len(), 1);
    one[0]["cliCommand"] = json!(cli);
    json!(one).to_string()
}

async fn start(cli: &FakeCli, data: &Path) -> UiServer {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(pm_providers::DefaultProviderFactory), &catalog(&cli.path())).await.unwrap();
    // The router checks its CLIs once in the background when it starts, and stores the model list at the end. Wait for
    // that, so it cannot write its (older) answer over a later one.
    let mut listed = false;
    for _ in 0..1200 {
        listed = store.kv_get("router/models.v2").await.unwrap().is_some();
        if listed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(listed, "the router's first listing did not finish");
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let mut env = CouncilEnv::default();
    // no CLI of this machine is started: the others point nowhere
    for m in pm_council::agent_metas() {
        env.bin_overrides.insert(m.id.to_string(), cli.dir.path().join("missing").join(m.id));
    }
    env.bin_overrides.insert(AGENT.into(), cli.path());
    let extras = UiExtras { council: Some(Arc::new(env)), council_history_dir: Some(data.to_path_buf()), ..Default::default() };
    let deps = UiDeps { engine, router, store, mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, data_dir: Some(data.to_path_buf()), ..Default::default() })
}

struct Client {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    next_id: u64,
}

impl Client {
    async fn open(port: u16, token: &str) -> Client {
        let mut req = format!("ws://127.0.0.1:{port}/").into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{port}").parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, next_id: 0 };
        assert_eq!(c.read().await["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": "en", "auth": { "token": token } })).await;
        c
    }

    async fn read(&mut self) -> Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(60), self.ws.next()).await.expect("timeout waiting for frame") {
                Some(Ok(WsMsg::Text(t))) => return serde_json::from_str(&t).unwrap(),
                Some(Ok(_)) => continue,
                other => panic!("socket ended: {other:?}"),
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        loop {
            let f = self.read().await;
            if f["type"] == "res" && f["id"] == id.as_str() {
                assert_eq!(f["ok"], true, "{method} failed: {f}");
                return f["payload"].clone();
            }
        }
    }
}

// ---------------------------------------------------------------- what each page says, in the same words

fn row<'a>(list: &'a Value, key: &str, id: &str) -> &'a Value {
    list.as_array().and_then(|l| l.iter().find(|e| e[key] == id)).unwrap_or_else(|| panic!("{id} is not listed: {list}"))
}

/// An entry of `polymind.cli.detect`, which Systems shows as well.
fn cli_entry(e: &Value) -> String {
    match (e["installed"].as_bool(), e["loggedIn"].as_bool(), e["problem"].as_str()) {
        (Some(false), _, None) => "not_installed".into(),
        (Some(true), Some(true), None) => "ready".into(),
        (Some(true), Some(false), None) => "signed_out".into(),
        (Some(true), Some(false), Some(p)) => p.into(),
        _ => format!("unclear: {e}"),
    }
}

fn council_entry(e: &Value) -> String {
    match (e["usable"].as_bool(), e["reason"].as_str()) {
        (Some(true), None) => "ready".into(),
        // Council also says why a program that is there cannot be used; the other pages offer the install for both
        (Some(false), Some("Not installed." | "Installed, but it does not start. Reinstall it.")) => "not_installed".into(),
        (Some(false), Some("Not signed in.")) => "signed_out".into(),
        (Some(false), Some("Sign in again.")) => "sign_in_again".into(),
        (Some(false), Some("Not available for this account.")) => "not_eligible".into(),
        _ => format!("unclear: {e}"),
    }
}

async fn page(c: &mut Client, page: &str) -> String {
    match page {
        "accounts" => cli_entry(row(&c.request("polymind.cli.detect", json!({})).await["clis"], "provider", PROVIDER)),
        "systems" => cli_entry(row(&c.request("polymind.system.info", json!({})).await["clis"], "provider", PROVIDER)),
        "dashboard" => {
            let d = c.request("polymind.dashboard.overview", json!({})).await;
            // the Dashboard lists the providers in use: a CLI that is not on this computer is left out
            let shown = d["providers"]["rows"].as_array().unwrap().iter().find(|r| r["id"] == PROVIDER);
            shown.map_or("not_installed", |r| r["health"].as_str().unwrap()).to_string()
        }
        "council" => {
            let a = c.request("polymind.council.agents", json!({})).await;
            let a = row(&a["agents"], "id", AGENT);
            let state = council_entry(a);
            let m = c.request("polymind.council.members", json!({})).await;
            let picker = council_entry(row(&m["cli"], "id", AGENT));
            if a["installed"] != json!(state != "not_installed") || picker != state {
                return format!("{state} (installed: {}, in the member picker: {picker})", a["installed"]);
            }
            state
        }
        other => panic!("no page {other}"),
    }
}

/// Is `got` what this page must say in `state`? The Dashboard shows provider health: one value for every sign-in
/// problem.
fn agrees(page: &str, state: &str, got: &str) -> bool {
    got == wanted(page, state)
}

fn wanted(page: &str, state: &str) -> String {
    let state = if state == "broken" { "not_installed" } else { state };
    match (page, state) {
        ("dashboard", "ready") => "ok",
        ("dashboard", "signed_out" | "sign_in_again" | "not_eligible") => "auth_error",
        _ => state,
    }
    .to_string()
}

#[test]
fn one_cli_has_one_state_on_every_page() {
    let cli = FakeCli::new("signed_out");
    let data = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    // Set before any thread is started: the CLI's sign-in file is looked for in an empty folder, not in this user's
    // home, and no local model runtime of this machine is asked.
    #[allow(unused_unsafe)]
    unsafe {
        std::env::set_var("CLAUDE_CONFIG_DIR", config.path());
        std::env::set_var("POLYMIND_FAKE_LOCAL", "1");
        std::env::remove_var("PM_UI_DEMO_NO_SPAWN");
    }
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(async {
        let server = start(&cli, data.path()).await;
        let addr = server.start().await.unwrap();
        let mut c = Client::open(addr.port(), server.token()).await;
        let mut wrong = Vec::new();
        // The page opened first after a change is the one that checks; the others must follow it. The Dashboard starts
        // no program: it shows what the last check found, so it is never the first.
        let orders = [["accounts", "dashboard", "systems", "council"], ["council", "dashboard", "accounts", "systems"], ["systems", "council", "dashboard", "accounts"]];
        for order in orders {
            for state in ["signed_out", "ready", "sign_in_again", "ready", "not_eligible", "broken", "ready", "not_installed", "ready"] {
                cli.set(state);
                for p in order {
                    let (got, want) = (page(&mut c, p).await, wanted(p, state));
                    if !agrees(p, state, &got) {
                        wrong.push(format!("{state}, {} first: {p} says {got}, not {want}", order[0]));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{} differences:\n{}", wrong.len(), wrong.join("\n"));
    });
}
