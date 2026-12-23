//! Dashboard, Systems, Secrets, Worktrees and Templates over the real WebSocket protocol.
//! Worktree tests use real temporary git repositories (skipped when `git` is not installed).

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
}


fn git_ok() -> bool {
    std::process::Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn run_git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C").arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("pm-feat-system-{tag}-{}", uuid_like()));
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    format!("{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos())
}

#[tokio::test]
async fn dashboard_and_system_info_are_real_and_free_of_cost_fields() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["polymind.dashboard.overview", "polymind.system.info", "polymind.secrets.list", "polymind.secrets.set", "polymind.secrets.remove", "polymind.secrets.test", "worktrees.list", "worktrees.branches", "worktrees.create", "worktrees.remove", "projects.checkoutOptions", "polymind.templates.list", "polymind.templates.save"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    let d = c.request("polymind.dashboard.overview", json!({})).await;
    for k in ["sessions", "running", "providers", "today", "council", "studio"] {
        assert!(d.get(k).is_some(), "dashboard lacks {k}: {d}");
    }
    let text = d.to_string().to_lowercase();
    assert!(!text.contains("cost") && !text.contains("price") && !text.contains("usd"), "dashboard leaks money fields: {d}");
    let s = c.request("polymind.system.info", json!({})).await;
    assert!(s["app"]["version"].is_string());
    assert!(s.get("data").is_some());
    assert!(s["mcp"]["servers"].is_array());
}

#[tokio::test]
async fn secrets_never_return_values() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let secret = "sk-test-SECRET-VALUE-0123456789";
    let list = c.request("polymind.secrets.list", json!({})).await;
    let provider_id = list["providers"].as_array().unwrap().iter().find(|p| p["status"] == "notSet").expect("a provider without a key")["provider"].as_str().unwrap().to_string();
    let set = c.request("polymind.secrets.set", json!({ "provider": provider_id, "label": "work", "apiKey": secret })).await;
    assert_eq!(set["set"], true);
    assert!(!set.to_string().contains(secret));
    let list = c.request("polymind.secrets.list", json!({})).await;
    assert!(!list.to_string().contains(secret), "secret leaked in list");
    let p = list["providers"].as_array().unwrap().iter().find(|p| p["provider"] == provider_id.as_str()).unwrap();
    assert_eq!(p["status"], "set");
    assert!(p["keys"].as_array().unwrap().iter().any(|k| k["label"] == "work" && k["updatedAt"].is_i64()), "{p}");
    let t = c.request("polymind.secrets.test", json!({ "provider": provider_id })).await;
    assert!(!t.to_string().contains(secret));
    let r = c.request_raw("polymind.secrets.set", json!({ "provider": provider_id, "label": "work", "apiKey": "" })).await;
    assert_eq!(r["ok"], false, "empty key must be rejected");
    // Replace of a key that still exists works; once it is deleted, Replace is refused instead of re-creating it
    let rep = c.request_raw("polymind.secrets.set", json!({ "provider": provider_id, "label": "work", "apiKey": "sk-test-OTHER-0123456789", "replace": true })).await;
    assert_eq!(rep["ok"], true, "{rep}");
    let rm = c.request("polymind.secrets.remove", json!({ "provider": provider_id, "label": "work" })).await;
    assert!(rm.to_string().contains("true"));
    let stale = c.request_raw("polymind.secrets.set", json!({ "provider": provider_id, "label": "work", "apiKey": "sk-test-OTHER-0123456789", "replace": true })).await;
    assert_eq!(stale["error"]["details"]["code"], "not_found", "{stale}");
    let list = c.request("polymind.secrets.list", json!({})).await;
    let p = list["providers"].as_array().unwrap().iter().find(|p| p["provider"] == provider_id.as_str());
    assert!(p.map(|p| p["keys"].as_array().map(|k| k.is_empty()).unwrap_or(true)).unwrap_or(true));
}

#[tokio::test]
async fn templates_crud_export_import() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    assert_eq!(c.request("polymind.templates.list", json!({})).await["templates"], json!([]));
    let bad = c.request_raw("polymind.templates.save", json!({ "name": "", "prompt": "x" })).await;
    assert_eq!(bad["ok"], false);
    let bad = c.request_raw("polymind.templates.save", json!({ "name": "\u{301}\u{302}", "prompt": "x" })).await;
    assert_eq!(bad["error"]["details"]["code"], "name_hidden_chars", "{bad}");
    let bad = c.request_raw("polymind.templates.save", json!({ "name": "x", "prompt": "  " })).await;
    assert_eq!(bad["ok"], false);
    let saved = c.request("polymind.templates.save", json!({ "name": "Review", "prompt": "Review my diff", "mode": "plan", "description": "d" })).await;
    let id = saved["id"].as_str().unwrap().to_string();
    assert_eq!(saved["mode"], "plan");
    let edited = c.request("polymind.templates.save", json!({ "id": id, "name": "Review 2", "prompt": "Review my diff", "mode": "act" })).await;
    assert_eq!(edited["id"], id.as_str());
    let list = c.request("polymind.templates.list", json!({})).await;
    assert_eq!(list["templates"].as_array().unwrap().len(), 1);
    assert_eq!(list["templates"][0]["name"], "Review 2");
    c.request("polymind.templates.used", json!({ "id": id })).await;
    let list = c.request("polymind.templates.list", json!({})).await;
    assert_eq!(list["templates"][0]["useCount"], 1);
    let export = c.request("polymind.templates.export", json!({})).await;
    assert_eq!(export["format"], "polymind-templates");
    // Importing the export again adds a renamed copy instead of overwriting.
    let imp = c.request("polymind.templates.import", json!({ "json": export.to_string() })).await;
    assert_eq!(imp["imported"], 1);
    let list = c.request("polymind.templates.list", json!({})).await;
    let names: Vec<&str> = list["templates"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"Review 2") && names.contains(&"Review 2 (2)"), "{names:?}");
    let junk = c.request_raw("polymind.templates.import", json!({ "json": "not json" })).await;
    assert_eq!(junk["ok"], false);
    assert_eq!(junk["error"]["details"]["code"], "not_json");
    let other = c.request_raw("polymind.templates.import", json!({ "json": { "format": "something-else", "templates": [] } })).await;
    assert_eq!(other["error"]["details"]["code"], "not_export");
    // Per-item problems also come back as codes with their position, so the page can word them in Turkish.
    let bad = json!([{ "name": "", "prompt": "x" }, { "name": "No prompt" }, { "name": "Bad model", "prompt": "x", "model": "nope" }, "just text"]);
    let imp = c.request("polymind.templates.import", json!({ "json": bad })).await;
    assert_eq!((imp["imported"].as_u64(), imp["skipped"].as_u64()), (Some(0), Some(4)));
    let codes: Vec<(u64, &str)> = imp["problems"].as_array().unwrap().iter().map(|p| (p["index"].as_u64().unwrap(), p["code"].as_str().unwrap())).collect();
    assert_eq!(codes, vec![(1, "name_required"), (2, "prompt_required"), (3, "bad_model"), (4, "invalid")]);
    assert_eq!(imp["errors"].as_array().unwrap().len(), 4);
    // a huge file reports at most 10 problems
    let many: Vec<Value> = (0..500).map(|_| json!({ "name": "" })).collect();
    let imp = c.request("polymind.templates.import", json!({ "json": many })).await;
    assert_eq!(imp["skipped"], 500);
    assert_eq!((imp["errors"].as_array().unwrap().len(), imp["problems"].as_array().unwrap().len()), (10, 10));
    c.request("polymind.templates.delete", json!({ "id": id })).await;
    assert_eq!(c.request("polymind.templates.list", json!({})).await["templates"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn worktrees_follow_real_git() {
    if !git_ok() {
        eprintln!("git not installed, skipping");
        return;
    }
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let repo = temp_dir("repo");
    let plain = temp_dir("plain");
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-q", "-m", "first"]);
    let shop = c.request("projects.register", json!({ "path": repo.to_string_lossy() })).await;
    let notes = c.request("projects.register", json!({ "path": plain.to_string_lossy() })).await;
    let shop_id = shop["id"].as_str().unwrap().to_string();
    let notes_id = notes["id"].as_str().unwrap().to_string();

    assert_eq!(c.request("projects.checkoutOptions", json!({ "projectId": shop_id })).await["worktree"], true);
    assert_eq!(c.request("projects.checkoutOptions", json!({ "projectId": notes_id })).await["worktree"], false);

    let list = c.request("worktrees.list", json!({})).await;
    let st = |id: &str| list["projects"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap()["status"].clone();
    assert_eq!(st(&shop_id), "git");
    assert_eq!(st(&notes_id), "not_git");
    assert_eq!(list["worktrees"].as_array().unwrap().len(), 1);

    let nb = c.request("worktrees.branches", json!({ "projectId": notes_id })).await;
    assert_eq!(nb["repositoryStatus"], "not_git");
    let err = c.request_raw("worktrees.create", json!({ "projectId": notes_id, "name": "x", "newBranch": "b" })).await;
    assert_eq!(err["ok"], false);
    assert_eq!(err["error"]["details"]["code"], "NOT_GIT");

    let bad = c.request_raw("worktrees.create", json!({ "projectId": shop_id, "name": "../escape", "newBranch": "b" })).await;
    assert_eq!(bad["ok"], false);
    let bad = c.request_raw("worktrees.create", json!({ "projectId": shop_id, "name": "w", "newBranch": "bad name" })).await;
    assert_eq!(bad["ok"], false);

    let created = c.request("worktrees.create", json!({ "projectId": shop_id, "name": "feat-a", "newBranch": "feature/a" })).await;
    let path = created["path"].as_str().unwrap().to_string();
    assert!(std::path::Path::new(&path).join("a.txt").exists());
    let branches = c.request("worktrees.branches", json!({ "projectId": shop_id })).await;
    let b = branches["branches"].as_array().unwrap().iter().find(|b| b["name"] == "feature/a").unwrap();
    assert_eq!(b["checkedOutAt"].as_str().map(|p| p.ends_with("feat-a")), Some(true));
    let dup = c.request_raw("worktrees.create", json!({ "projectId": shop_id, "name": "feat-b", "branch": "feature/a" })).await;
    assert_eq!(dup["ok"], false, "a branch can be checked out only once");

    // Uncommitted work blocks removal; the main checkout and foreign paths never go.
    std::fs::write(std::path::Path::new(&path).join("new.txt"), "x").unwrap();
    let dirty = c.request_raw("worktrees.remove", json!({ "projectId": shop_id, "path": path })).await;
    assert_eq!(dirty["error"]["details"]["code"], "DIRTY");
    assert!(std::path::Path::new(&path).exists());
    let main = c.request_raw("worktrees.remove", json!({ "projectId": shop_id, "path": repo.to_string_lossy() })).await;
    assert_eq!(main["ok"], false);
    let foreign = c.request_raw("worktrees.remove", json!({ "projectId": shop_id, "path": plain.to_string_lossy() })).await;
    assert_eq!(foreign["ok"], false);
    let gone = c.request("worktrees.remove", json!({ "projectId": shop_id, "path": path, "force": true, "deleteBranch": true })).await;
    assert_eq!(gone["removed"], true);
    assert!(!std::path::Path::new(&path).exists());
    assert_eq!(c.request("worktrees.list", json!({ "projectId": shop_id })).await["worktrees"].as_array().unwrap().len(), 1);

    let _ = std::fs::remove_dir_all(&repo);
    let _ = std::fs::remove_dir_all(&plain);
    let _ = std::fs::remove_dir_all(repo.with_file_name(format!("{}-worktrees", repo.file_name().unwrap().to_string_lossy())));
}

#[tokio::test]
async fn worktree_create_checks_names_before_touching_the_disk() {
    if !git_ok() {
        eprintln!("git not installed, skipping");
        return;
    }
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let repo = temp_dir("checks");
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    let id = c.request("projects.register", json!({ "path": repo.to_string_lossy() })).await["id"].as_str().unwrap().to_string();
    let wt_dir = repo.with_file_name(format!("{}-worktrees", repo.file_name().unwrap().to_string_lossy()));

    // No commit yet: refused with a code, and no empty "<repo>-worktrees" folder is left behind.
    let r = c.request_raw("worktrees.create", json!({ "projectId": id, "name": "w", "newBranch": "b" })).await;
    assert_eq!(r["error"]["details"]["code"], "NO_COMMITS", "{r}");
    assert!(!wt_dir.exists(), "a failed create left {} behind", wt_dir.display());

    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-q", "-m", "first"]);
    // git's check-ref-format lets these through; they are not plain branch names.
    for bad in ["@", "@{-1}", "refs/heads/x", "HEAD"] {
        let r = c.request_raw("worktrees.create", json!({ "projectId": id, "name": "w", "newBranch": bad })).await;
        assert_eq!(r["error"]["details"]["code"], "BAD_BRANCH", "{bad}: {r}");
    }
    assert!(!wt_dir.exists());
    let r = c.request_raw("worktrees.create", json!({ "projectId": id, "name": "w", "newBranch": "main" })).await;
    assert_eq!(r["error"]["details"]["code"], "BRANCH_EXISTS", "{r}");
    assert!(!wt_dir.exists());

    // A branch that is not merged is kept, with a fixed sentence and a code instead of git's hint text.
    let made = c.request("worktrees.create", json!({ "projectId": id, "name": "w", "newBranch": "qa/t5" })).await;
    let path = made["path"].as_str().unwrap().to_string();
    std::fs::write(std::path::Path::new(&path).join("b.txt"), "b").unwrap();
    run_git(std::path::Path::new(&path), &["add", "."]);
    run_git(std::path::Path::new(&path), &["commit", "-q", "-m", "second"]);
    let gone = c.request("worktrees.remove", json!({ "projectId": id, "path": path, "deleteBranch": true })).await;
    assert_eq!(gone["branchErrorCode"], "BRANCH_NOT_MERGED", "{gone}");
    assert!(!gone["branchError"].as_str().unwrap().contains("hint"), "{gone}");

    let _ = std::fs::remove_dir_all(&repo);
    let _ = std::fs::remove_dir_all(&wt_dir);
}

#[tokio::test]
async fn two_creates_of_one_worktree_folder_make_one_working_worktree_and_one_branch() {
    if !git_ok() {
        eprintln!("git not installed, skipping");
        return;
    }
    let h = harness().await;
    let (mut a, _) = Client::open(&h).await;
    let (mut b, _) = Client::open(&h).await;
    let repo = temp_dir("race");
    for i in 0..40 {
        std::fs::write(repo.join(format!("f{i}.txt")), "x").unwrap();
    }
    run_git(&repo, &["init", "-q", "-b", "main"]);
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-q", "-m", "first"]);
    let id = a.request("projects.register", json!({ "path": repo.to_string_lossy() })).await["id"].as_str().unwrap().to_string();
    let wt_dir = repo.with_file_name(format!("{}-worktrees", repo.file_name().unwrap().to_string_lossy()));
    for round in 0..4 {
        let name = format!("dbl{round}");
        let params = |s: &str| json!({ "projectId": id, "name": name, "newBranch": format!("{name}-{s}") });
        let (x, y) = tokio::join!(a.request_raw("worktrees.create", params("a")), b.request_raw("worktrees.create", params("b")));
        let (won, lost) = if x["ok"] == true { (&x, &y) } else { (&y, &x) };
        assert_eq!((won["ok"].as_bool(), lost["ok"].as_bool()), (Some(true), Some(false)), "{x} {y}");
        assert_eq!(lost["error"]["details"]["code"], "EXISTS_NOT_EMPTY", "{lost}");
        assert_eq!(won["payload"]["worktree"]["prunable"], false, "{won}");
        assert_eq!(won["payload"]["worktree"]["dirtyCount"], 0, "no file is missing: {won}");
        let folder = wt_dir.join(&name);
        assert!(folder.join(".git").exists() && folder.join("f39.txt").exists());
    }
    // one branch per round plus main: the refused calls made none
    let list = a.request("worktrees.branches", json!({ "projectId": id })).await;
    assert_eq!(list["branches"].as_array().unwrap().len(), 5, "{list}");
    let _ = std::fs::remove_dir_all(&repo);
    let _ = std::fs::remove_dir_all(&wt_dir);
}

#[tokio::test]
async fn a_failed_worktree_create_leaves_no_branch_and_no_folder() {
    if !git_ok() {
        eprintln!("git not installed, skipping");
        return;
    }
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let repo = temp_dir("fail");
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-q", "-m", "first"]);
    let id = c.request("projects.register", json!({ "path": repo.to_string_lossy() })).await["id"].as_str().unwrap().to_string();
    let wt_dir = repo.with_file_name(format!("{}-worktrees", repo.file_name().unwrap().to_string_lossy()));

    // `..` is refused before anything is made; so are hidden characters in a new branch name
    let up = repo.join("inside").join("..").join("..").join("escape-wt");
    let r = c.request_raw("worktrees.create", json!({ "projectId": id, "name": "w", "newBranch": "up", "path": up.to_string_lossy() })).await;
    assert_eq!(r["error"]["details"]["code"], "BAD_PATH", "{r}");
    assert!(!repo.join("inside").exists());
    for bad in ["x\u{202E}y", "x\u{2800}y", "\u{301}\u{302}"] {
        let r = c.request_raw("worktrees.create", json!({ "projectId": id, "name": "w", "newBranch": bad })).await;
        assert_eq!(r["error"]["details"]["code"], "BAD_BRANCH", "{r}");
    }

    // A custom folder is echoed as git reports it, so the new row is found.
    let custom = wt_dir.join(".").join("own");
    let made = c.request("worktrees.create", json!({ "projectId": id, "name": "own", "newBranch": "own", "path": custom.to_string_lossy() })).await;
    assert_eq!(made["worktree"]["branch"], "own", "{made}");
    c.request("worktrees.remove", json!({ "projectId": id, "path": made["path"], "deleteBranch": true })).await;
    let _ = std::fs::remove_dir_all(&wt_dir);

    // git makes the branch first and then fails on its own `worktrees` folder (a file is in the way)
    let _ = std::fs::remove_dir_all(repo.join(".git").join("worktrees"));
    std::fs::write(repo.join(".git").join("worktrees"), "in the way").unwrap();
    let r = c.request_raw("worktrees.create", json!({ "projectId": id, "name": "w", "newBranch": "left" })).await;
    assert_eq!(r["ok"], false, "{r}");
    let list = c.request("worktrees.branches", json!({ "projectId": id })).await;
    let names: Vec<&str> = list["branches"].as_array().unwrap().iter().map(|b| b["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["main"]);
    assert!(!wt_dir.exists());
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn parallel_template_uses_are_all_counted_and_a_missing_one_is_not_deleted() {
    let h = harness().await;
    let (mut a, _) = Client::open(&h).await;
    let id = a.request("polymind.templates.save", json!({ "name": "T", "prompt": "p" })).await["id"].as_str().unwrap().to_string();
    let mut waiting = std::collections::HashSet::new();
    for i in 0..20 {
        let rid = format!("u{i}");
        a.ws.send(WsMsg::Text(json!({ "type": "req", "id": rid, "method": "polymind.templates.used", "params": { "id": id } }).to_string().into())).await.unwrap();
        waiting.insert(rid);
    }
    while !waiting.is_empty() {
        let f = a.read().await;
        if f["type"] == "res" {
            assert_eq!(f["ok"], true, "{f}");
            waiting.remove(f["id"].as_str().unwrap());
        }
    }
    assert_eq!(a.request("polymind.templates.list", json!({})).await["templates"][0]["useCount"], 20);
    assert_eq!(a.request("polymind.templates.delete", json!({ "id": "nope" })).await["deleted"], false);
    assert_eq!(a.request("polymind.templates.delete", json!({ "id": id })).await["deleted"], true);
}

#[tokio::test]
async fn project_and_profile_changes_reach_the_other_window_and_wrong_types_are_refused() {
    let h = harness().await;
    let (mut a, _) = Client::open(&h).await;
    let (mut b, _) = Client::open(&h).await;
    async fn wait_for(b: &mut Client, reason: &str) {
        loop {
            if let Some(i) = b.events.iter().position(|e| e["event"] == "sessions.changed" && e["payload"]["reason"] == reason) {
                b.events.remove(i);
                return;
            }
            let f = b.read().await;
            b.events.push_back(f);
        }
    }
    let dir = temp_dir("proj");
    let id = a.request("projects.register", json!({ "path": dir.to_string_lossy() })).await["id"].clone();
    wait_for(&mut b, "projects").await;
    a.request("projects.rename", json!({ "projectId": id, "name": "Yeni" })).await;
    wait_for(&mut b, "projects").await;
    a.request("users.setDisplayName", json!({ "displayName": "Ayşe" })).await;
    wait_for(&mut b, "profile-identity").await;

    let code = |r: &Value| r["error"]["details"]["code"].as_str().unwrap_or("").to_string();
    for bad in [json!(5), json!(["x"]), json!({})] {
        let r = a.request_raw("users.setDisplayName", json!({ "displayName": bad })).await;
        assert_eq!(code(&r), "wrong_type", "{r}");
    }
    assert_eq!(a.request_raw("users.setDisplayName", json!({})).await["ok"], false);
    assert_eq!(code(&a.request_raw("users.setDisplayName", json!({ "displayName": "a".repeat(81) })).await), "name_too_long");
    assert_eq!(a.request("users.self", json!({})).await["profile"]["displayName"], "Ayşe", "a refused call keeps the name");
    let r = a.request_raw("users.prefs.set", json!({ "entries": { "qa.x": 2 }, "expectedEntries": "bad" })).await;
    assert_eq!(code(&r), "wrong_type", "{r}");
    assert_eq!(a.request("users.prefs.get", json!({ "keys": ["qa.x"] })).await["entries"], json!({}));
    let r = a.request_raw("projects.rename", json!({ "projectId": id, "name": "gnp\u{202E}exe" })).await;
    assert_eq!(code(&r), "name_hidden_chars", "{r}");
    let r = a.request_raw("projects.rename", json!({ "projectId": "zz", "name": "x" })).await;
    assert_eq!(code(&r), "project_not_found", "{r}");

    a.request("users.setDisplayName", json!({ "displayName": null })).await;
    assert!(a.request("users.self", json!({})).await["profile"]["displayName"].is_null());
    a.request("projects.remove", json!({ "id": id })).await;
    wait_for(&mut b, "projects").await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn templates_copy_long_names_and_keep_import_order() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let long = "L".repeat(80);
    c.request("polymind.templates.save", json!({ "name": long, "prompt": "p" })).await;
    // the page's copy is "<name> (copy)", which the 80-character limit cuts back to the same name
    let copy = c.request("polymind.templates.save", json!({ "name": format!("{long} (copy)"), "prompt": "p" })).await;
    let name = copy["name"].as_str().unwrap();
    assert_ne!(name, long);
    assert!(name.chars().count() <= 80, "{name}");
    let gone = c.request_raw("polymind.templates.used", json!({ "id": "nope" })).await;
    assert_eq!(gone["error"]["details"]["code"], "not_found");

    let items: Vec<Value> = (0..12).map(|i| json!({ "name": format!("Bulk {i}"), "prompt": "p" })).collect();
    c.request("polymind.templates.import", json!({ "json": items })).await;
    let list = c.request("polymind.templates.list", json!({})).await;
    let bulk: Vec<&str> = list["templates"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).filter(|n| n.starts_with("Bulk")).collect();
    let want: Vec<String> = (0..12).map(|i| format!("Bulk {i}")).collect();
    assert_eq!(bulk, want);
}

#[tokio::test]
async fn demo_system_info_uses_the_scripted_local_runtimes() {
    // the demo server sets this; nothing on this machine is probed then
    #[allow(unused_unsafe)]
    unsafe {
        std::env::set_var("POLYMIND_FAKE_LOCAL", "1");
    }
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let s = c.request("polymind.system.info", json!({})).await;
    let rt = s["local"]["runtimes"].as_array().unwrap();
    let ids: Vec<&str> = rt.iter().filter_map(|r| r["id"].as_str()).collect();
    assert_eq!(ids, ["ollama", "lmstudio"], "{s}");
    for r in rt {
        assert!(r["path"].is_null() || r["path"].as_str().is_some_and(|p| p.starts_with("demo/")), "a real path leaked: {r}");
        assert!(r.get("modelCount").is_some() && r.get("baseUrl").is_some());
    }
}
