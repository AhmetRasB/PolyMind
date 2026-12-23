//! `polymind.ide.*` (the Code workspace): files, search, git, review, open-in and terminals over the real WebSocket
//! protocol with a real `GitCheckpointer`.

use std::collections::VecDeque;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiExtras, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

struct FakeProvider {
    cfg: ProviderConfig,
}

#[async_trait::async_trait]
impl Provider for FakeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, _req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        Ok(Box::pin(futures::stream::iter(vec![Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })])))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone() })
    }
}

struct Harness {
    server: UiServer,
    url: String,
    token: String,
    port: u16,
    project: tempfile::TempDir,
    _data: tempfile::TempDir,
    _cp_data: tempfile::TempDir,
}

async fn harness() -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cp_data = tempfile::tempdir().unwrap();
    let cps: Arc<dyn Checkpointer> = Arc::new(pm_tools::GitCheckpointer::new(cp_data.path().to_path_buf()));
    let cfg = EngineConfig { checkpoints_enabled: true, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: Some(cps.clone()), permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let extras = UiExtras { checkpointer: Some(cps), ..Default::default() };
    let deps = UiDeps { engine, router, store, mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let data = tempfile::tempdir().unwrap();
    let server = UiServer::new(
        deps,
        UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, data_dir: Some(data.path().to_path_buf()), ..Default::default() },
    );
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), server, project: tempfile::tempdir().unwrap(), _data: data, _cp_data: cp_data }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
    key: String,
}

impl Client {
    async fn open(h: &Harness) -> Client {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0, key: String::new() };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        c.request(
            "connect",
            json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } }),
        )
        .await;
        let r = c.request("sessions.create", json!({ "label": "ide", "cwd": h.project.path().display().to_string() })).await;
        c.key = r["key"].as_str().unwrap().to_string();
        c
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

    async fn raw(&mut self, method: &str, params: Value) -> Value {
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

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    /// Request inside the session folder.
    async fn ide(&mut self, method: &str, mut params: Value) -> Value {
        params["sessionKey"] = json!(self.key);
        self.request(method, params).await
    }

    async fn ide_err(&mut self, method: &str, mut params: Value) -> Value {
        params["sessionKey"] = json!(self.key);
        let r = self.raw(method, params).await;
        assert_eq!(r["ok"], false, "{method} should have failed: {r}");
        r["error"].clone()
    }

    async fn event_where(&mut self, name: &str, pred: impl Fn(&Value) -> bool) -> Value {
        loop {
            if let Some(pos) = self.events.iter().position(|e| e["event"] == name && pred(&e["payload"])) {
                return self.events.remove(pos).unwrap()["payload"].clone();
            }
            let f = self.read().await;
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }
}

fn data_of(p: &Value) -> String {
    String::from_utf8_lossy(&base64::engine::general_purpose::STANDARD.decode(p["data"].as_str().unwrap()).unwrap()).to_string()
}

fn git_available() -> bool {
    Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.email=t@example.com", "-c", "user.name=T", "-c", "commit.gpgsign=false"])
        .args(args)
        // A developer's own GIT_AUTHOR_*/GIT_COMMITTER_* variables must not leak into the test repo.
        .env("GIT_AUTHOR_NAME", "T")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "T")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

#[tokio::test]
async fn methods_are_advertised() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let info = c.ide("polymind.ide.root", json!({})).await;
    assert_eq!(info["isGit"], false);
    assert_eq!(info["hasCheckpoints"], true);
    assert!(info["root"].as_str().unwrap().len() > 3);
    for m in pm_ui_server::advertised_methods() {
        let _ = m;
    }
    assert!(pm_ui_server::advertised_methods().contains(&"polymind.ide.file.write"));
    // a chat without a folder gets a plain error
    let r = c.raw("polymind.ide.tree", json!({ "sessionKey": "main" })).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"]["message"].as_str().unwrap().contains("no project folder"));
    h.server.stop().await;
}

#[tokio::test]
async fn write_conflicts_keeps_crlf_and_bom_and_refuses_escapes() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    std::fs::write(dir.join("a.txt"), b"\xEF\xBB\xBFone\r\ntwo\r\n").unwrap();

    let r = c.ide("polymind.ide.file.read", json!({ "path": "a.txt" })).await;
    assert_eq!((r["kind"].as_str(), r["eol"].as_str(), r["bom"].as_bool()), (Some("text"), Some("crlf"), Some(true)));
    assert_eq!(r["content"], "one\ntwo\n");
    let hash = r["hash"].as_str().unwrap().to_string();

    // refuse without expectedHash
    let e = c.ide_err("polymind.ide.file.write", json!({ "path": "a.txt", "content": "x" })).await;
    assert!(e["message"].as_str().unwrap().contains("expectedHash"));

    let w = c.ide("polymind.ide.file.write", json!({ "path": "a.txt", "content": "one\nTWO\nthree\n", "expectedHash": hash })).await;
    assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"\xEF\xBB\xBFone\r\nTWO\r\nthree\r\n");
    let new_hash = w["hash"].as_str().unwrap().to_string();
    let ev = c.event_where("polymind.ide.file.changed", |p| p["op"] == "write").await;
    assert_eq!((ev["path"].as_str(), ev["hash"].as_str()), (Some("a.txt"), Some(new_hash.as_str())));
    // no temp files left behind
    assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains("pm-tmp")));

    // stale hash -> CONFLICT with the current hash
    std::fs::write(dir.join("a.txt"), "changed elsewhere\n").unwrap();
    let e = c.ide_err("polymind.ide.file.write", json!({ "path": "a.txt", "content": "mine", "expectedHash": new_hash })).await;
    assert_eq!(e["code"], "CONFLICT");
    assert_eq!(e["details"]["currentHash"].as_str().unwrap().len(), 64);
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed elsewhere\n");

    // create: parent folders only with create:true
    let e = c.ide_err("polymind.ide.file.write", json!({ "path": "deep/er/n.txt", "content": "x" })).await;
    assert!(e["message"].as_str().unwrap().contains("create:true"));
    assert!(!dir.join("deep").exists());
    let e = c.ide_err("polymind.ide.file.create", json!({ "path": "a.txt", "kind": "file" })).await;
    assert!(e["message"].as_str().unwrap().contains("exists"));
    c.ide("polymind.ide.file.write", json!({ "path": "deep/er/n.txt", "content": "x\n", "create": true })).await;
    assert_eq!(std::fs::read_to_string(dir.join("deep/er/n.txt")).unwrap(), "x\n");

    // traversal and .git are refused
    for bad in ["../evil.txt", "a/../../evil.txt", "/etc/passwd", ".git/config", "C:/x"] {
        let e = c.ide_err("polymind.ide.file.write", json!({ "path": bad, "content": "x", "create": true })).await;
        assert!(e["message"].is_string(), "{bad}");
    }
    assert!(!dir.parent().unwrap().join("evil.txt").exists());
    c.ide_err("polymind.ide.file.read", json!({ "path": "../x" })).await;

    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "top secret").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.join("link")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), dir.join("filelink")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("nothing-yet.txt"), dir.join("dangling")).unwrap();
        c.ide_err("polymind.ide.file.read", json!({ "path": "link/secret.txt" })).await;
        c.ide_err("polymind.ide.file.read", json!({ "path": "filelink" })).await;
        c.ide_err("polymind.ide.file.write", json!({ "path": "link/new.txt", "content": "x", "create": true })).await;
        c.ide_err("polymind.ide.file.write", json!({ "path": "dangling", "content": "x", "create": true })).await;
        c.ide_err("polymind.ide.file.write", json!({ "path": "filelink", "content": "x", "expectedHash": "00" })).await;
        assert_eq!(std::fs::read_to_string(outside.path().join("secret.txt")).unwrap(), "top secret");
        assert!(!outside.path().join("nothing-yet.txt").exists());
        // the tree hides links that leave the project
        let t = c.ide("polymind.ide.tree", json!({ "path": "" })).await;
        let names: Vec<&str> = t["entries"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
        assert!(names.contains(&"a.txt") && !names.contains(&"link") && !names.contains(&"filelink"), "{names:?}");
    }
    h.server.stop().await;
}

#[tokio::test]
async fn read_kinds_tree_rename_delete_and_undo() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    std::fs::create_dir_all(dir.join("src/inner")).unwrap();
    std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.join("src/inner/lib.rs"), "pub fn f() {}\n").unwrap();
    std::fs::write(dir.join("bin.dat"), [1u8, 0, 2, 0, 3]).unwrap();
    std::fs::write(dir.join("big.txt"), vec![b'a'; 2 * 1024 * 1024 + 10]).unwrap();
    std::fs::write(dir.join("pic.png"), [0x89, b'P', b'N', b'G']).unwrap();

    let t = c.ide("polymind.ide.tree", json!({ "path": "" })).await;
    let names: Vec<&str> = t["entries"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
    assert_eq!(names, ["src", "big.txt", "bin.dat", "pic.png"]);
    let t = c.ide("polymind.ide.tree", json!({ "path": "src" })).await;
    assert_eq!(t["entries"][0]["name"], "inner");
    assert_eq!(t["entries"][1]["path"], "src/main.rs");

    assert_eq!(c.ide("polymind.ide.file.read", json!({ "path": "bin.dat" })).await["kind"], "binary");
    let big = c.ide("polymind.ide.file.read", json!({ "path": "big.txt" })).await;
    assert_eq!((big["kind"].as_str(), big["readOnly"].as_bool()), (Some("large"), Some(true)));
    assert!(big.get("content").is_none());
    let img = c.ide("polymind.ide.file.read", json!({ "path": "pic.png" })).await;
    assert_eq!(img["kind"], "image");
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(img["base64"].as_str().unwrap()).unwrap(), [0x89, b'P', b'N', b'G']);

    let l = c.ide("polymind.ide.fileList", json!({})).await;
    let files: Vec<&str> = l["files"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(files.contains(&"src/inner/lib.rs") && !files.iter().any(|f| f.starts_with("node_modules")));
    let s = c.ide("polymind.ide.stat", json!({ "paths": ["src/main.rs", "nope.txt"] })).await;
    assert_eq!((s["files"][0]["exists"].as_bool(), s["files"][1]["exists"].as_bool()), (Some(true), Some(false)));
    assert_eq!(s["files"][0]["hash"].as_str().unwrap().len(), 64);

    // create, rename
    c.ide("polymind.ide.file.create", json!({ "path": "docs/guide", "kind": "directory" })).await;
    assert!(dir.join("docs/guide").is_dir());
    c.ide("polymind.ide.file.create", json!({ "path": "docs/guide/a.md", "kind": "file", "content": "# hi\n" })).await;
    let r = c.ide("polymind.ide.file.rename", json!({ "from": "docs/guide/a.md", "to": "docs/b.md" })).await;
    assert_eq!(r["to"], "docs/b.md");
    assert!(!dir.join("docs/guide/a.md").exists() && dir.join("docs/b.md").exists());
    let e = c.ide_err("polymind.ide.file.rename", json!({ "from": "docs/b.md", "to": "src/main.rs" })).await;
    assert!(e["message"].as_str().unwrap().contains("exists"));
    c.ide_err("polymind.ide.file.rename", json!({ "from": "docs/b.md", "to": "../b.md" })).await;

    // delete -> trash -> restore (file and folder)
    let d = c.ide("polymind.ide.file.delete", json!({ "path": "src" })).await;
    assert!(!dir.join("src").exists());
    let id = d["trashId"].as_str().unwrap().to_string();
    let list = c.ide("polymind.ide.trash.list", json!({})).await;
    assert_eq!(list["items"][0]["path"], "src");
    assert_eq!(list["items"][0]["kind"], "directory");
    // restoring over an existing path is refused
    std::fs::create_dir(dir.join("src")).unwrap();
    let e = c.ide_err("polymind.ide.trash.restore", json!({ "trashId": id })).await;
    assert!(e["message"].as_str().unwrap().contains("target exists"));
    std::fs::remove_dir(dir.join("src")).unwrap();
    c.ide("polymind.ide.trash.restore", json!({ "trashId": id })).await;
    assert_eq!(std::fs::read_to_string(dir.join("src/inner/lib.rs")).unwrap(), "pub fn f() {}\n");
    assert!(c.ide("polymind.ide.trash.list", json!({})).await["items"].as_array().unwrap().is_empty());
    c.ide_err("polymind.ide.file.delete", json!({ "path": "" })).await;
    c.ide_err("polymind.ide.file.delete", json!({ "path": ".git" })).await;
    c.ide_err("polymind.ide.trash.restore", json!({ "trashId": "../../etc" })).await;
    h.server.stop().await;
}

#[tokio::test]
async fn search_finds_text_with_glob_regex_and_case() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("target")).unwrap();
    std::fs::write(dir.join("src/a.rs"), "fn Alpha() {}\nlet needle = 1;\n").unwrap();
    std::fs::write(dir.join("src/b.txt"), "a needle here\nNEEDLE too\n").unwrap();
    std::fs::write(dir.join("target/x.rs"), "needle in target").unwrap();
    std::fs::write(dir.join("bin.dat"), b"needle\0binary").unwrap();

    let r = c.ide("polymind.ide.search", json!({ "query": "needle" })).await;
    assert!(r["engine"] == "walk" || r["engine"] == "rg");
    let hits: Vec<(String, u64)> = r["matches"].as_array().unwrap().iter().map(|m| (m["path"].as_str().unwrap().to_string(), m["line"].as_u64().unwrap())).collect();
    for want in [("src/a.rs", 2), ("src/b.txt", 1), ("src/b.txt", 2)] {
        assert!(hits.contains(&(want.0.to_string(), want.1)), "{want:?} in {hits:?}");
    }
    assert!(!hits.iter().any(|(p, _)| p.starts_with("target") || p == "bin.dat"), "{hits:?}");
    assert_eq!(r["matches"].as_array().unwrap().iter().find(|m| m["path"] == "src/a.rs").unwrap()["col"], 5);

    let r = c.ide("polymind.ide.search", json!({ "query": "needle", "caseSensitive": true, "glob": "*.txt" })).await;
    assert_eq!(r["matches"].as_array().unwrap().len(), 1);
    let r = c.ide("polymind.ide.search", json!({ "query": "fn\\s+Alp.a", "regex": true })).await;
    assert_eq!(r["matches"].as_array().unwrap().len(), 1);
    // a literal query with regex characters
    std::fs::write(dir.join("src/c.txt"), "a.b(c)\n").unwrap();
    let r = c.ide("polymind.ide.search", json!({ "query": "a.b(c)" })).await;
    assert_eq!(r["matches"].as_array().unwrap().len(), 1);
    let r = c.ide("polymind.ide.search", json!({ "query": "needle", "limit": 1 })).await;
    assert_eq!((r["matches"].as_array().unwrap().len(), r["truncated"].as_bool()), (1, Some(true)));
    let e = c.ide_err("polymind.ide.search", json!({ "query": "(", "regex": true })).await;
    assert!(e["message"].as_str().unwrap().contains("invalid"));
    h.server.stop().await;
}

#[tokio::test]
async fn git_status_diff_log_and_discard_after_a_checkpoint() {
    if !git_available() {
        eprintln!("git missing; skipping");
        return;
    }
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();

    // not a repository yet
    assert_eq!(c.ide("polymind.ide.git.status", json!({})).await["isGit"], false);

    git(&dir, &["init", "-q"]);
    std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(dir.join("keep.txt"), "keep\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "first"]);
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    std::fs::write(dir.join("new.txt"), "fresh\n").unwrap();
    std::fs::remove_file(dir.join("keep.txt")).unwrap();

    let s = c.ide("polymind.ide.git.status", json!({})).await;
    assert_eq!(s["isGit"], true);
    assert!(s["branch"].is_string());
    let st = |p: &str| s["files"].as_array().unwrap().iter().find(|f| f["path"] == p).map(|f| f["status"].as_str().unwrap().to_string());
    assert_eq!((st("a.txt").as_deref(), st("new.txt").as_deref(), st("keep.txt").as_deref()), (Some("M"), Some("?"), Some("D")));
    assert_eq!(c.ide("polymind.ide.root", json!({})).await["isGit"], true);

    let d = c.ide("polymind.ide.git.diff", json!({ "path": "a.txt" })).await;
    assert_eq!(d["base"], "one\ntwo\n");
    assert_eq!((d["additions"].as_u64(), d["deletions"].as_u64()), (Some(2), Some(1)));
    assert!(d["diff"].as_str().unwrap().contains("@@"));
    let d = c.ide("polymind.ide.git.diff", json!({ "path": "new.txt" })).await;
    assert_eq!((d["base"].is_null(), d["additions"].as_u64()), (true, Some(1)));
    assert!(d["diff"].as_str().unwrap().contains("+fresh"));

    let log = c.ide("polymind.ide.git.log", json!({ "limit": 5 })).await;
    assert_eq!(log["commits"][0]["subject"], "first");
    assert_eq!(log["commits"][0]["author"], "T");
    let log = c.ide("polymind.ide.git.log", json!({ "path": "a.txt" })).await;
    assert_eq!(log["commits"].as_array().unwrap().len(), 1);

    // discard needs confirm
    let e = c.ide_err("polymind.ide.git.discard", json!({ "path": "a.txt" })).await;
    assert!(e["message"].as_str().unwrap().contains("confirm"));

    let r = c.ide("polymind.ide.git.discard", json!({ "path": "a.txt", "confirm": true })).await;
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "one\ntwo\n");
    assert!(r["trashId"].is_string());
    assert!(r["checkpointId"].is_string(), "a checkpoint must be taken first: {r}");
    // undoable two ways: the trash copy ...
    let list = c.ide("polymind.ide.trash.list", json!({})).await;
    assert_eq!(list["items"][0]["path"], "a.txt");
    // ... and the checkpoint (it holds the edited file)
    let ch = c.ide("polymind.ide.changes", json!({})).await;
    assert_eq!(ch["available"], true);
    let first = ch["checkpoints"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(ch["checkpoints"][0]["number"], 1);
    assert_eq!(ch["sinceId"], first.as_str());
    assert_eq!(ch["git"]["isGit"], true);

    // an untracked file is "reverted" by deleting it: checkpoint first, the file goes to the trash (undoable)
    let r = c.ide("polymind.ide.git.discard", json!({ "path": "new.txt", "confirm": true })).await;
    assert_eq!(r["deleted"], true);
    assert!(r["checkpointId"].is_string(), "a checkpoint must be taken first: {r}");
    assert!(!dir.join("new.txt").exists());
    let back = c.ide("polymind.ide.trash.restore", json!({ "trashId": r["trashId"] })).await;
    assert!(back.is_object());
    assert_eq!(std::fs::read_to_string(dir.join("new.txt")).unwrap(), "fresh\n");
    h.server.stop().await;
}

#[tokio::test]
async fn git_lists_files_in_new_folders_and_reverts_staged_new_and_renamed_files() {
    if !git_available() {
        eprintln!("git missing; skipping");
        return;
    }
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    git(&dir, &["init", "-q"]);
    std::fs::write(dir.join("old.txt"), "old\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "first"]);

    // files inside an untracked folder are listed one by one (no `dir/` row)
    std::fs::create_dir_all(dir.join("newdir")).unwrap();
    std::fs::write(dir.join("newdir/a.txt"), "a\n").unwrap();
    std::fs::write(dir.join("newdir/b.txt"), "b\n").unwrap();
    let s = c.ide("polymind.ide.git.status", json!({})).await;
    let paths: Vec<&str> = s["files"].as_array().unwrap().iter().filter_map(|f| f["path"].as_str()).collect();
    assert!(paths.contains(&"newdir/a.txt") && paths.contains(&"newdir/b.txt"), "{paths:?}");
    assert!(!s["files"].as_array().unwrap().iter().any(|f| f["dir"] == true), "{s}");

    // a staged new file: revert removes it from the index and the disk (into the trash)
    std::fs::write(dir.join("staged.txt"), "staged\n").unwrap();
    git(&dir, &["add", "staged.txt"]);
    let r = c.ide("polymind.ide.git.discard", json!({ "path": "staged.txt", "confirm": true })).await;
    assert_eq!(r["deleted"], true, "{r}");
    assert!(!dir.join("staged.txt").exists());
    let s = c.ide("polymind.ide.git.status", json!({})).await;
    assert!(!s["files"].as_array().unwrap().iter().any(|f| f["path"] == "staged.txt"), "{s}");

    // a rename: reverting the new name brings the old one back
    git(&dir, &["mv", "old.txt", "moved.txt"]);
    let r = c.ide("polymind.ide.git.discard", json!({ "path": "moved.txt", "confirm": true })).await;
    assert_eq!((r["deleted"].as_bool(), r["restored"].as_str()), (Some(true), Some("old.txt")), "{r}");
    assert!(!dir.join("moved.txt").exists());
    assert_eq!(std::fs::read_to_string(dir.join("old.txt")).unwrap(), "old\n");
    h.server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn names_with_backslash_or_colon_and_long_names_work_outside_windows() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    std::fs::create_dir_all(dir.join("back")).unwrap();
    std::fs::write(dir.join("back/slash.txt"), "decoy\n").unwrap();
    std::fs::write(dir.join("back\\slash.txt"), "real\n").unwrap();
    std::fs::write(dir.join("time 10:30.txt"), "colon\n").unwrap();
    assert_eq!(c.ide("polymind.ide.file.read", json!({ "path": "back\\slash.txt" })).await["content"], "real\n");
    assert_eq!(c.ide("polymind.ide.file.read", json!({ "path": "time 10:30.txt" })).await["content"], "colon\n");
    c.ide("polymind.ide.file.delete", json!({ "path": "back\\slash.txt" })).await;
    assert!(!dir.join("back\\slash.txt").exists());
    assert_eq!(std::fs::read_to_string(dir.join("back/slash.txt")).unwrap(), "decoy\n");

    // a name near the file-system limit can be created and saved (the temp name does not grow with it)
    let long = format!("{}.txt", "n".repeat(240));
    c.ide("polymind.ide.file.create", json!({ "path": long, "kind": "file", "content": "x" })).await;
    let read = c.ide("polymind.ide.file.read", json!({ "path": long })).await;
    c.ide("polymind.ide.file.write", json!({ "path": long, "content": "y", "expectedHash": read["hash"] })).await;
    assert_eq!(std::fs::read_to_string(dir.join(&long)).unwrap(), "y");
    h.server.stop().await;
}

#[tokio::test]
async fn a_case_only_rename_works() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    std::fs::write(dir.join("padded.txt"), "p\n").unwrap();
    let r = c.ide("polymind.ide.file.rename", json!({ "from": "padded.txt", "to": "Padded.txt" })).await;
    assert_eq!(r["to"], "Padded.txt");
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.contains(&"Padded.txt".to_string()) && !names.contains(&"padded.txt".to_string()), "{names:?}");
    // a different file with that name is still refused
    std::fs::write(dir.join("other.txt"), "o\n").unwrap();
    let e = c.ide_err("polymind.ide.file.rename", json!({ "from": "other.txt", "to": "Padded.txt" })).await;
    assert!(e["message"].as_str().unwrap().contains("exists"));
    h.server.stop().await;
}

#[tokio::test]
async fn changes_list_what_changed_since_a_checkpoint_and_review_marks() {
    if !git_available() {
        return;
    }
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();

    // nothing yet
    let ch = c.ide("polymind.ide.changes", json!({})).await;
    assert_eq!((ch["checkpoints"].as_array().unwrap().len(), ch["files"].as_array().unwrap().len()), (0, 0));

    let cp = c.ide("polymind.ide.checkpoint.take", json!({ "label": "\u{202E}ba\u{200B}se" })).await;
    assert_eq!(cp["available"], true);
    assert_eq!(cp["checkpoint"]["label"], "base", "hidden characters are dropped");
    assert_eq!(cp["checkpoint"]["number"], 1);
    // unchanged project: no second checkpoint
    assert!(c.ide("polymind.ide.checkpoint.take", json!({})).await["checkpoint"].is_null());

    // the "agent" edits a file and adds one
    std::fs::write(dir.join("a.txt"), "one\nTWO\n").unwrap();
    std::fs::write(dir.join("b.txt"), "b\n").unwrap();
    let ch = c.ide("polymind.ide.changes", json!({})).await;
    let files = ch["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{ch}");
    let a = files.iter().find(|f| f["path"] == "a.txt").unwrap();
    assert_eq!((a["status"].as_str(), a["additions"].as_u64(), a["deletions"].as_u64()), (Some("modified"), Some(1), Some(1)));
    assert_eq!(files.iter().find(|f| f["path"] == "b.txt").unwrap()["status"], "added");

    // reviewed marks
    let hash = c.ide("polymind.ide.file.read", json!({ "path": "a.txt" })).await["hash"].as_str().unwrap().to_string();
    c.ide("polymind.ide.reviewed.set", json!({ "path": "a.txt", "hash": hash })).await;
    let ch = c.ide("polymind.ide.changes", json!({})).await;
    assert_eq!(ch["reviewed"]["a.txt"], hash.as_str());
    c.ide("polymind.ide.reviewed.set", json!({ "path": "a.txt", "hash": null })).await;
    assert!(c.ide("polymind.ide.reviewed.get", json!({})).await["reviewed"].as_object().unwrap().is_empty());
    c.ide_err("polymind.ide.changes", json!({ "sinceCheckpointId": "nope" })).await;
    h.server.stop().await;
}

#[tokio::test]
async fn open_in_is_an_allow_list_inside_the_project() {
    std::env::set_var("POLYMIND_IDE_OPEN_DRY_RUN", "1");
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    std::fs::write(dir.join("a.txt"), "x").unwrap();

    let list = c.ide("polymind.ide.openIn.list", json!({})).await;
    let apps = list["apps"].as_array().unwrap();
    assert!(apps.iter().any(|a| a["id"] == "file-manager" && a["available"] == true));
    assert!(apps.iter().any(|a| a["id"] == "vscode"));

    let r = c.ide("polymind.ide.openIn", json!({ "app": "file-manager", "path": "a.txt" })).await;
    assert_eq!(r["dryRun"], true);
    // macOS reveals the file itself; Linux opens its folder: either way the argument points inside the project.
    let dir_s = dir.to_string_lossy().to_string();
    assert!(r["args"].as_array().unwrap().iter().any(|a| {
        let a = a.as_str().unwrap();
        a.ends_with("a.txt") || a.trim_end_matches('/') == dir_s.trim_end_matches('/')
    }));
    for bad in ["../outside", "/etc/passwd", ""] {
        if bad.is_empty() {
            c.ide("polymind.ide.openIn", json!({ "app": "file-manager", "path": bad })).await;
        } else {
            c.ide_err("polymind.ide.openIn", json!({ "app": "file-manager", "path": bad })).await;
        }
    }
    // never a program name from the client
    let e = c.ide_err("polymind.ide.openIn", json!({ "app": "bash", "path": "a.txt" })).await;
    assert!(e["message"].as_str().unwrap().contains("unknown app"));
    // an installed editor gets the goto form
    if let Some(a) = apps.iter().find(|a| a["id"] == "vscode" && a["available"] == true) {
        let _ = a;
        let r = c.ide("polymind.ide.openIn", json!({ "app": "vscode", "path": "a.txt", "line": 7 })).await;
        assert_eq!(r["args"][0], "--goto");
        assert!(r["args"][1].as_str().unwrap().ends_with("a.txt:7"));
    }
    h.server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn terminals_echo_scrub_secrets_limit_and_clean_up() {
    std::env::set_var("POLYMIND_IDE_SHELL", "/bin/sh");
    std::env::set_var("MY_TEST_SECRET_TOKEN", "abc123");
    let h = harness().await;
    let mut c = Client::open(&h).await;

    let t = c.ide("polymind.ide.terminal.open", json!({ "cols": 80, "rows": 24 })).await;
    let id = t["terminalId"].as_str().unwrap().to_string();
    assert!(t["pid"].as_u64().is_some());

    // wait for the prompt (input typed before the shell set up the tty can be lost)
    let mut seen = String::new();
    while !seen.contains("$ ") {
        seen.push_str(&data_of(&c.event_where("polymind.ide.terminal.data", |p| p["terminalId"] == id.as_str()).await));
    }
    c.request("polymind.ide.terminal.write", json!({ "terminalId": id, "data": "echo polytest_$((20+22)) \"[$MY_TEST_SECRET_TOKEN]\"; pwd\r" })).await;
    while !seen.contains("polytest_42 []") {
        let p = c.event_where("polymind.ide.terminal.data", |p| p["terminalId"] == id.as_str()).await;
        seen.push_str(&data_of(&p));
        assert!(seen.len() < 100_000, "{seen}");
    }
    assert!(!seen.contains("abc123"), "secret leaked into the terminal: {seen}");
    let rep = c.request("polymind.ide.terminal.replay", json!({ "terminalId": id })).await;
    let replay = String::from_utf8_lossy(&base64::engine::general_purpose::STANDARD.decode(rep["data"].as_str().unwrap()).unwrap()).to_string();
    assert!(replay.contains("polytest_42"));
    c.request("polymind.ide.terminal.resize", json!({ "terminalId": id, "cols": 120, "rows": 40 })).await;

    // limit of four live terminals
    let mut ids = vec![id.clone()];
    for _ in 0..3 {
        ids.push(c.ide("polymind.ide.terminal.open", json!({})).await["terminalId"].as_str().unwrap().to_string());
    }
    let e = c.ide_err("polymind.ide.terminal.open", json!({})).await;
    assert_eq!(e["code"], "TERMINAL_LIMIT");
    let listed = c.request("polymind.ide.terminal.list", json!({})).await;
    assert_eq!(listed["terminals"].as_array().unwrap().len(), 4);

    // a shell that exits reports it
    c.request("polymind.ide.terminal.write", json!({ "terminalId": ids[1], "dataBase64": base64::engine::general_purpose::STANDARD.encode("exit 3\r") })).await;
    let ex = c.event_where("polymind.ide.terminal.exit", |p| p["terminalId"] == ids[1].as_str()).await;
    assert_eq!(ex["code"], 3);

    // closing kills and forgets the rest
    for id in &ids {
        let r = c.raw("polymind.ide.terminal.close", json!({ "terminalId": id })).await;
        assert!(r["ok"] == true || *id == ids[1], "{r}");
    }
    let listed = c.request("polymind.ide.terminal.list", json!({})).await;
    assert!(listed["terminals"].as_array().unwrap().is_empty());
    assert_eq!(c.raw("polymind.ide.terminal.write", json!({ "terminalId": id, "data": "x" })).await["ok"], false);
    // a cwd outside the project is refused
    c.ide_err("polymind.ide.terminal.open", json!({ "cwd": "../.." })).await;
    h.server.stop().await;
}

#[tokio::test]
async fn parallel_review_marks_are_all_kept_and_inputs_are_bounded() {
    let h = harness().await;
    let mut clients = Vec::new();
    for _ in 0..4 {
        clients.push(Client::open(&h).await);
    }
    let key = clients[0].key.clone();
    for c in clients.iter_mut() {
        c.key = key.clone();
    }
    // four windows mark files of the same chat at the same time: no mark may be lost
    let marks = clients.iter_mut().enumerate().map(|(i, c)| async move {
        for j in 0..5 {
            c.ide("polymind.ide.reviewed.set", json!({ "path": format!("d/f{i}-{j}.txt"), "hash": format!("h{i}{j}") })).await;
        }
    });
    futures::future::join_all(marks).await;
    let c = &mut clients[0];
    let got = c.ide("polymind.ide.reviewed.get", json!({})).await;
    assert_eq!(got["reviewed"].as_object().unwrap().len(), 20, "{got}");
    assert_eq!(got["reviewed"]["d/f3-4.txt"], "h34");
    c.ide_err("polymind.ide.reviewed.set", json!({ "path": "a.txt", "hash": "x".repeat(200) })).await;
    // stat hashes every file it is given: the list is bounded
    let many: Vec<String> = (0..501).map(|i| format!("x{i}.txt")).collect();
    c.ide_err("polymind.ide.stat", json!({ "paths": many })).await;
    assert_eq!(c.ide("polymind.ide.stat", json!({ "paths": ["nope.txt"] })).await["files"][0]["exists"], false);
    h.server.stop().await;
}

#[tokio::test]
async fn the_folder_picker_lists_every_subfolder_of_a_crowded_folder() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    // many files first in name order, the folders after them
    for i in 0..5200 {
        std::fs::write(dir.join(format!("a{i:05}.txt")), "").unwrap();
    }
    for d in ["zz1", "zz2", "zz3"] {
        std::fs::create_dir(dir.join(d)).unwrap();
    }
    let l = c.request("fs.listDir", json!({ "path": dir.display().to_string() })).await;
    let names: Vec<&str> = l["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["zz1", "zz2", "zz3"], "{l}");
    assert!(l.get("truncated").is_none());
    // a missing folder is reported the way the new-chat folder check recognises; relative paths are refused
    let r = c.raw("fs.listDir", json!({ "path": dir.join("gone").display().to_string() })).await;
    assert!(r["error"]["message"].as_str().unwrap().starts_with("ENOENT:"), "{r}");
    let r = c.raw("fs.listDir", json!({ "path": "some/relative" })).await;
    assert_eq!(r["ok"], false, "{r}");
    // "~" is the home folder
    let home = c.request("fs.listDir", json!({ "path": "~" })).await;
    assert_eq!(home["path"], home["home"]);
    h.server.stop().await;
}

#[tokio::test]
async fn a_bad_plan_model_leaves_the_mode_unchanged() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let key = c.key.clone();
    assert_eq!(c.request("polymind.mode.get", json!({ "sessionKey": key })).await["mode"], "act");
    let r = c.raw("polymind.mode.set", json!({ "sessionKey": key, "mode": "plan", "planModel": "bogus" })).await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(c.request("polymind.mode.get", json!({ "sessionKey": key })).await["mode"], "act");
    let r = c.raw("polymind.mode.set", json!({ "sessionKey": key, "mode": "nope" })).await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(c.request("polymind.mode.set", json!({ "sessionKey": key, "mode": "plan" })).await["mode"], "plan");
    h.server.stop().await;
}

#[tokio::test]
async fn a_model_nobody_lists_and_wrong_types_are_refused_for_plan_mode() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let key = c.key.clone();
    let model = "ovh/gpt-oss-20b";
    assert_eq!(c.request("polymind.mode.set", json!({ "sessionKey": key, "planModel": model })).await["planModel"], model);
    for (params, code) in [
        (json!({ "mode": "plan", "planModel": "nope/nope" }), "unknown_model"),
        (json!({ "planModel": 123 }), "unknown_model"),
        (json!({ "planModel": ["x"] }), "unknown_model"),
        (json!({ "mode": 5 }), "bad_mode"),
    ] {
        let mut p = params.clone();
        p["sessionKey"] = json!(key);
        let r = c.raw("polymind.mode.set", p).await;
        assert_eq!(r["error"]["details"]["code"], code, "{params}: {r}");
        let now = c.request("polymind.mode.get", json!({ "sessionKey": key })).await;
        assert_eq!((now["mode"].as_str(), now["planModel"].as_str()), (Some("act"), Some(model)), "{params} changed something");
    }
    assert!(c.request("polymind.mode.set", json!({ "sessionKey": key, "planModel": null })).await["planModel"].is_null());
    h.server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_reverted_symlink_can_be_restored_and_the_file_list_shows_links() {
    if !git_available() {
        return;
    }
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    std::fs::write(dir.join("b.txt"), "b").unwrap();
    std::os::unix::fs::symlink("a.txt", dir.join("sl")).unwrap();
    std::os::unix::fs::symlink("/etc/hosts", dir.join("outside")).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "first"]);
    assert_eq!(c.ide("polymind.ide.fileList", json!({})).await["files"], json!(["a.txt", "b.txt", "sl"]), "a link out of the project stays out");

    std::fs::remove_file(dir.join("sl")).unwrap();
    std::os::unix::fs::symlink("b.txt", dir.join("sl")).unwrap();
    let r = c.ide("polymind.ide.git.discard", json!({ "path": "sl", "confirm": true })).await;
    assert_eq!(std::fs::read_link(dir.join("sl")).unwrap(), std::path::Path::new("a.txt"));
    std::fs::remove_file(dir.join("sl")).unwrap();
    c.ide("polymind.ide.trash.restore", json!({ "trashId": r["trashId"] })).await;
    assert_eq!(std::fs::read_link(dir.join("sl")).unwrap(), std::path::Path::new("b.txt"));
    assert_eq!(c.ide("polymind.ide.trash.list", json!({})).await["items"], json!([]));
    h.server.stop().await;
}

#[tokio::test]
async fn lost_delete_and_restore_races_say_so_and_failed_creates_leave_nothing() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    std::fs::create_dir_all(dir.join("folder/sub")).unwrap();
    std::fs::write(dir.join("folder/sub/a.txt"), "a").unwrap();
    let split = |answers: Vec<Value>| -> (Vec<Value>, Vec<String>) {
        let (ok, lost): (Vec<Value>, Vec<Value>) = answers.into_iter().partition(|a| a["ok"] == true);
        (ok, lost.iter().map(|a| a["error"]["message"].as_str().unwrap().to_string()).collect())
    };
    let (ok, lost) = split(burst(&mut c, "polymind.ide.file.delete", json!({ "path": "folder" }), 6).await);
    assert_eq!((ok.len(), lost), (1, vec!["path not found in this project".to_string(); 5]));
    let id = ok[0]["payload"]["trashId"].clone();
    let (ok, lost) = split(burst(&mut c, "polymind.ide.trash.restore", json!({ "trashId": id }), 6).await);
    assert_eq!((ok.len(), lost), (1, vec!["trash item not found".to_string(); 5]));
    assert_eq!(std::fs::read_to_string(dir.join("folder/sub/a.txt")).unwrap(), "a");

    for kind in ["file", "directory"] {
        let long = format!("left1/left2/{}", "y".repeat(300));
        c.ide_err("polymind.ide.file.create", json!({ "path": long, "kind": kind })).await;
        assert!(!dir.join("left1").exists(), "{kind}");
    }
    let e = c.ide_err("polymind.ide.file.create", json!({ "path": "bidi\u{202E}txt.exe" })).await;
    assert_eq!(e["details"]["code"], "name_hidden_chars");
    for bad in ["\u{301}\u{302}", "ok/\u{2800}", "a\u{3164}.txt"] {
        let e = c.ide_err("polymind.ide.file.create", json!({ "path": bad })).await;
        assert_eq!(e["details"]["code"], "name_hidden_chars", "{bad:?}");
    }
    h.server.stop().await;
}

/// Sends `n` copies of a request at once (the server answers them in parallel) and returns the answers.
async fn burst(c: &mut Client, method: &str, params: Value, n: usize) -> Vec<Value> {
    let mut ids = vec![];
    for _ in 0..n {
        c.next_id += 1;
        let id = format!("b{}", c.next_id);
        let mut p = params.clone();
        p["sessionKey"] = json!(c.key);
        c.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": p }).to_string().into())).await.unwrap();
        ids.push(id);
    }
    let mut out = vec![];
    while out.len() < n {
        let f = c.read().await;
        if f["type"] == "res" && ids.iter().any(|i| f["id"] == i.as_str()) {
            out.push(f);
        }
    }
    out
}

#[tokio::test]
async fn parallel_writes_with_one_expected_hash_and_parallel_creates_let_only_one_win() {
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let dir = std::fs::canonicalize(h.project.path()).unwrap();
    std::fs::write(dir.join("race.txt"), b"start\n").unwrap();
    let hash = c.ide("polymind.ide.file.read", json!({ "path": "race.txt" })).await["hash"].as_str().unwrap().to_string();
    let answers = burst(&mut c, "polymind.ide.file.write", json!({ "path": "race.txt", "content": "mine\n", "expectedHash": hash }), 20).await;
    let ok = answers.iter().filter(|a| a["ok"] == true).count();
    let conflicts = answers.iter().filter(|a| a["error"]["code"] == "CONFLICT").count();
    assert_eq!((ok, conflicts), (1, 19), "{answers:?}");

    let answers = burst(&mut c, "polymind.ide.file.create", json!({ "path": "new.txt", "kind": "file", "content": "x" }), 20).await;
    let ok = answers.iter().filter(|a| a["ok"] == true).count();
    let exists = answers.iter().filter(|a| a["error"]["details"]["code"] == "EXISTS").count();
    assert_eq!((ok, exists), (1, 19), "{answers:?}");
    h.server.stop().await;
}

#[tokio::test]
async fn a_checkpoint_label_with_nothing_to_see_is_not_saved() {
    if !git_available() {
        return;
    }
    let h = harness().await;
    let mut c = Client::open(&h).await;
    std::fs::write(h.project.path().join("a.txt"), "one\n").unwrap();
    let cp = c.ide("polymind.ide.checkpoint.take", json!({ "label": "\u{200B}\u{3164}" })).await;
    assert_eq!(cp["checkpoint"]["label"], "ide", "{cp}");
}
