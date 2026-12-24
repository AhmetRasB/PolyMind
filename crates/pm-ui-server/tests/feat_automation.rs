//! Automations (`cron.*`, `polymind.automation.*`) over the real WebSocket protocol: real gateway scheduler and run
//! history, fake headless runner (no network, no model).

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
    async fn chat_stream(&self, req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        if format!("{:?}", req.messages).contains("NEVER ENDS") {
            return Ok(Box::pin(futures::stream::pending()));
        }
        Ok(Box::pin(futures::stream::iter(vec![Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })])))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone(), key })
    }
}

/// Stands in for the engine: makes a session with one answer, like a real headless run, or fails on request.
struct FakeRunner {
    store: Arc<SqliteStore>,
}

#[async_trait::async_trait]
impl pm_gateway::HeadlessRunner for FakeRunner {
    async fn run(&self, prompt: &str, target: Option<RouteTarget>, _agent: Option<&str>, cwd: Option<std::path::PathBuf>, session_id: Option<String>) -> PmResult<(String, String)> {
        if prompt.contains("FAIL PROVIDER GONE") {
            return Err(PmError::Other("that provider is not set up in Polymind".into()));
        }
        if prompt.contains("FAIL") {
            return Err(PmError::Other("model unavailable".into()));
        }
        let id = session_id.unwrap_or_else(new_id);
        let now = now_ms();
        let mut meta = match self.store.get_session(&id).await? {
            Some(m) => m,
            None => SessionMeta {
                id: id.clone(), project_id: None, parent_id: None, parent_message_id: None, title: prompt.chars().take(40).collect(), kind: SessionKind::Chat, cwd,
                target: target.unwrap_or(RouteTarget::Auto { tags: vec!["free".into()] }), plan_target: None, compare_models: vec![], agent_profile_id: None, mode: Default::default(),
                routing: Default::default(), auto_approve: None, created_at: now, updated_at: now, archived: false, pinned: false, cost_usd: 0.0, total_tokens: 0,
            },
        };
        meta.total_tokens += 120;
        self.store.upsert_session(&meta).await?;
        self.store.append_message(&id, &Message::user_text(prompt)).await?;
        Ok((id, format!("report for: {prompt}")))
    }
}

/// Runs through the engine and reports its chat, like the desktop app's runner.
struct EngineRunner(Arc<Engine>);

#[async_trait::async_trait]
impl pm_gateway::HeadlessRunner for EngineRunner {
    async fn run(&self, prompt: &str, target: Option<RouteTarget>, agent: Option<&str>, cwd: Option<std::path::PathBuf>, session_id: Option<String>) -> PmResult<(String, String)> {
        self.0.run_headless(prompt, target, agent, cwd, session_id).await
    }

    async fn run_outcome_reporting(&self, prompt: &str, target: Option<RouteTarget>, agent: Option<&str>, cwd: Option<std::path::PathBuf>, session_id: Option<String>, policy: Option<AutoApprove>, on_session: pm_gateway::SessionReport) -> PmResult<pm_gateway::HeadlessRunOutcome> {
        let o = self.0.run_headless_outcome_reporting(prompt, target, agent, cwd, session_id, policy, on_session).await?;
        Ok(pm_gateway::HeadlessRunOutcome { session_id: o.session_id, text: o.text, cancelled: o.cancelled })
    }
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    _store: Arc<SqliteStore>,
    project: tempfile::TempDir,
}

async fn harness() -> Harness {
    harness_with(false).await
}

/// `through_engine`: runs go through the engine (with a key for one provider) instead of the scripted runner.
async fn harness_with(through_engine: bool) -> Harness {
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let router = Router::new(store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let runner: Arc<dyn pm_gateway::HeadlessRunner> = if through_engine {
        router.add_key("groq", "key-1", "test-key-0001").await.unwrap();
        Arc::new(EngineRunner(engine.clone()))
    } else {
        Arc::new(FakeRunner { store: store.clone() })
    };
    let gateway = pm_gateway::Gateway::new(router.clone(), store.clone(), Arc::new(MemorySecrets::new()), hub.event_sink(), runner);
    gateway.init().await.unwrap();
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: Some(gateway), tools: Some(tools), gate, hub, extras: Default::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, _store: store, project: tempfile::tempdir().unwrap() }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> (Client, Value) {
        Self::open_in(h, "en").await
    }

    async fn open_in(h: &Harness, locale: &str) -> (Client, Value) {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        let hello = c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": locale, "auth": { "token": h.token } })).await;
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

    #[allow(dead_code)]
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


async fn wait_runs(c: &mut Client, id: &str, n: usize) -> Value {
    for _ in 0..100 {
        let r = c.request("cron.runs", json!({ "scope": "job", "id": id, "limit": 20 })).await;
        if r["entries"].as_array().map(|e| e.len()).unwrap_or(0) >= n {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("run did not finish");
}

#[tokio::test]
async fn job_lifecycle_run_history_and_board() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for m in ["cron.list", "cron.get", "cron.status", "cron.add", "cron.update", "cron.remove", "cron.run", "cron.runs", "cron.history", "polymind.automation.board", "polymind.automation.preview"] {
        assert!(methods.contains(&m), "{m} not advertised");
    }
    // the seeded (disabled) heartbeat is the only job at first
    let first = c.request("cron.list", json!({ "limit": 50 })).await;
    assert_eq!(first["total"], 1, "{first}");
    assert_eq!(first["jobs"][0]["enabled"], false);

    // schedule preview: valid and invalid
    let pv = c.request("polymind.automation.preview", json!({ "schedule": { "kind": "cron", "expr": "*/5 * * * *" } })).await;
    assert_eq!(pv["ok"], true);
    assert_eq!(pv["nextRuns"].as_array().unwrap().len(), 5);
    let bad = c.request("polymind.automation.preview", json!({ "schedule": { "kind": "cron", "expr": "61 * * * *" } })).await;
    assert_eq!(bad["ok"], false);
    assert!(bad["error"].as_str().unwrap().contains("not a valid cron expression"), "{bad}");

    // refused: unsupported kinds, bad folder, missing prompt
    let r = c.request_raw("cron.add", json!({ "name": "x", "schedule": { "kind": "stream", "command": ["tail"] }, "sessionTarget": "isolated", "wakeMode": "now", "payload": { "kind": "agentTurn", "message": "m" } })).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"]["message"].as_str().unwrap().contains("not supported"));
    let r = c.request_raw("cron.add", json!({ "name": "x", "schedule": { "kind": "cron", "expr": "0 9 * * *" }, "sessionTarget": "isolated", "wakeMode": "now", "projectDir": "/definitely/not/here", "payload": { "kind": "agentTurn", "message": "m" } })).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"]["message"].as_str().unwrap().contains("does not exist"));

    // add
    let dir = h.project.path().display().to_string();
    let job = c
        .request("cron.add", json!({
            "name": "Morning report", "description": "daily", "enabled": true,
            "schedule": { "kind": "cron", "expr": "0 9 * * *" },
            "sessionTarget": "isolated", "wakeMode": "now",
            "projectDir": dir, "permissions": { "editProject": false },
            // all day: "Run now" below follows the active hours (see `run_now_follows_the_active_hours`)
            "activeHours": { "start": "00:00", "end": "24:00" },
            "payload": { "kind": "agentTurn", "message": "summarise the repo", "model": "groq/openai/gpt-oss-120b" },
            "delivery": { "mode": "none" },
        }))
        .await;
    let id = job["id"].as_str().unwrap().to_string();
    assert_eq!(job["name"], "Morning report");
    assert_eq!(job["schedule"], json!({ "kind": "cron", "expr": "0 9 * * *" }));
    assert_eq!(job["payload"]["model"], "groq/openai/gpt-oss-120b");
    assert_eq!(job["projectDir"], dir);
    assert_eq!((job["activeHours"]["start"].clone(), job["activeHours"]["end"].clone()), (json!("00:00"), json!("24:00")));
    assert!(job["state"]["nextRunAtMs"].as_i64().unwrap() > now_ms());
    assert_eq!(job["permissions"]["editProject"], false);

    // list: filters, sort, compact rows
    let all = c.request("cron.list", json!({})).await;
    assert_eq!(all["total"], 2);
    let q = c.request("cron.list", json!({ "query": "morning" })).await;
    assert_eq!(q["total"], 1);
    let none = c.request("cron.list", json!({ "enabled": "disabled", "query": "morning" })).await;
    assert_eq!(none["total"], 0);
    let compact = c.request("cron.list", json!({ "compact": true, "query": "morning" })).await;
    assert_eq!(compact["jobs"][0]["scheduleKind"], "cron");
    assert!(compact["jobs"][0]["nextRunAt"].is_string());
    let status = c.request("cron.status", json!({})).await;
    assert_eq!((status["enabled"].clone(), status["jobs"].clone()), (json!(true), json!(2)));
    assert!(status["nextWakeAtMs"].is_i64());

    // run now: a real session and a history row
    let started = c.request("cron.run", json!({ "id": id, "mode": "force" })).await;
    assert_eq!(started["ok"], true);
    let runs = wait_runs(&mut c, &id, 1).await;
    let e = &runs["entries"][0];
    assert_eq!((e["status"].clone(), e["jobName"].clone(), e["trigger"].clone()), (json!("ok"), json!("Morning report"), json!("manual")));
    assert_eq!(e["usage"]["total_tokens"], 120);
    assert!(e["summary"].as_str().unwrap().contains("report for: summarise the repo"));
    assert!(e["durationMs"].is_u64());
    let session_key = e["sessionKey"].as_str().unwrap().to_string();
    let history = c.request("cron.history", json!({ "id": id, "runId": e["runId"] })).await;
    assert!(!history["messages"].as_array().unwrap().is_empty());
    let sess = c.request("sessions.list", json!({})).await;
    assert!(sess["sessions"].as_array().unwrap().iter().any(|s| s["key"] == session_key.as_str()), "the run's session is in the sidebar");
    let got = c.request("cron.get", json!({ "id": id })).await;
    assert_eq!(got["state"]["lastRunStatus"], "ok");
    assert_eq!(got["state"]["consecutiveErrors"], Value::Null);

    // a failing run records the error text
    c.request("cron.update", json!({ "id": id, "patch": { "payload": { "kind": "agentTurn", "message": "FAIL please" } } })).await;
    c.request("cron.run", json!({ "id": id })).await;
    let runs = wait_runs(&mut c, &id, 2).await;
    assert_eq!(runs["entries"][0]["status"], "error");
    assert!(runs["entries"][0]["error"].as_str().unwrap().contains("model unavailable"));
    let failed = c.request("cron.runs", json!({ "scope": "all", "statuses": ["error"] })).await;
    assert_eq!(failed["total"], 1);
    let got = c.request("cron.get", json!({ "id": id })).await;
    assert_eq!((got["state"]["lastRunStatus"].clone(), got["state"]["consecutiveErrors"].clone()), (json!("error"), json!(1)));

    // board columns
    let b = c.request("polymind.automation.board", json!({})).await;
    assert_eq!(b["available"], true);
    assert_eq!(b["columns"]["done"].as_array().unwrap().len(), 1);
    assert_eq!(b["columns"]["failed"].as_array().unwrap().len(), 1);
    assert!(b["columns"]["scheduled"].as_array().unwrap().iter().any(|c| c["jobId"] == id.as_str()));
    assert_eq!(b["columns"]["running"], json!([]));

    // update: pause + new schedule; persistence across a reload of the list
    let upd = c.request("cron.update", json!({ "id": id, "patch": { "enabled": false, "schedule": { "kind": "every", "everyMs": 1_800_000 }, "name": "Renamed" } })).await;
    assert_eq!((upd["enabled"].clone(), upd["name"].clone()), (json!(false), json!("Renamed")));
    assert_eq!(upd["schedule"], json!({ "kind": "every", "everyMs": 1_800_000 }));
    assert!(upd["state"]["nextRunAtMs"].is_null());
    let stale = c.request_raw("cron.update", json!({ "id": id, "expectedConfigRevision": "1", "patch": { "enabled": true } })).await;
    assert_eq!(stale["ok"], false);

    // one-shot in the past runs once by itself and ends
    let at = c
        .request("cron.add", json!({ "name": "Once", "schedule": { "kind": "at", "at": "2020-01-01T00:00:00.000Z" }, "sessionTarget": "isolated", "wakeMode": "now", "payload": { "kind": "agentTurn", "message": "once" } }))
        .await;
    wait_runs(&mut c, at["id"].as_str().unwrap(), 1).await;
    let ended = c.request("cron.get", json!({ "id": at["id"] })).await;
    assert_eq!(ended["enabled"], false);
    assert_eq!(ended["state"]["oneShotEnded"], true);

    // remove: job, its history and unknown ids
    c.request("cron.remove", json!({ "id": id })).await;
    let r = c.request_raw("cron.get", json!({ "id": id })).await;
    assert_eq!(r["ok"], false);
    let r = c.request_raw("cron.runs", json!({ "scope": "job", "id": id })).await;
    assert_eq!(r["ok"], false);
    let all = c.request("cron.runs", json!({ "scope": "all" })).await;
    assert!(all["entries"].as_array().unwrap().iter().all(|e| e["jobId"] != id.as_str()));
}

#[tokio::test]
async fn jobs_survive_a_restart_of_the_scheduler() {
    // the store is the source of truth: a second gateway over the same store sees the job and its history
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let job = c
        .request("cron.add", json!({ "name": "Keep", "schedule": { "kind": "every", "everyMs": 3_600_000 }, "sessionTarget": "isolated", "wakeMode": "now", "payload": { "kind": "agentTurn", "message": "keep me" } }))
        .await;
    c.request("cron.run", json!({ "id": job["id"] })).await;
    wait_runs(&mut c, job["id"].as_str().unwrap(), 1).await;
    let runner: Arc<dyn pm_gateway::HeadlessRunner> = Arc::new(FakeRunner { store: h._store.clone() });
    let router = Router::new(h._store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
    let gw2 = pm_gateway::Gateway::new(router, h._store.clone(), Arc::new(MemorySecrets::new()), UiEventHub::new().event_sink(), runner);
    gw2.init().await.unwrap();
    assert!(gw2.list_automations().await.iter().any(|a| a.name == "Keep"));
    assert_eq!(gw2.list_automation_runs(None).await.len(), 1);
}

#[tokio::test]
async fn channel_delivery_one_shot_cleanup_and_turkish_errors() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;

    // a (disabled, so nothing connects) Telegram channel; the UI names the platform, not the channel id
    let ch = c.request("polymind.channels.save", json!({ "kind": "telegram", "name": "Team bot", "enabled": false })).await;
    let cid = ch["channel"]["id"].as_str().unwrap().to_string();
    let job = c
        .request("cron.add", json!({
            "name": "To Telegram", "schedule": { "kind": "every", "everyMs": 3_600_000 }, "sessionTarget": "isolated", "wakeMode": "now",
            "payload": { "kind": "agentTurn", "message": "hi" }, "delivery": { "mode": "announce", "channel": "telegram", "to": "42" },
        }))
        .await;
    assert_eq!((job["delivery"]["channel"].clone(), job["delivery"]["accountId"].clone(), job["delivery"]["to"].clone()), (json!("telegram"), json!(cid), json!("42")));
    // a platform with no channel is refused up front (it would only fail at delivery time)
    let r = c.request_raw("cron.add", json!({ "name": "x", "schedule": { "kind": "every", "everyMs": 3_600_000 }, "payload": { "kind": "agentTurn", "message": "m" }, "delivery": { "mode": "announce", "channel": "slack" } })).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"]["message"].as_str().unwrap().contains("no Slack channel"), "{r}");
    // switching to a webhook does not keep the chat fields
    let upd = c.request("cron.update", json!({ "id": job["id"], "patch": { "delivery": { "mode": "webhook", "to": "https://example.invalid/hook" } } })).await;
    assert_eq!(upd["delivery"], json!({ "mode": "webhook", "to": "https://example.invalid/hook" }));

    // a one-shot keeps itself and its run history after its scheduled run, even when an older client asked for
    // "delete after run" (the job used to vanish together with its only run)
    let once = c
        .request("cron.add", json!({ "name": "Once", "deleteAfterRun": true, "schedule": { "kind": "at", "at": "2020-01-01T00:00:00.000Z" }, "sessionTarget": "isolated", "payload": { "kind": "agentTurn", "message": "once" } }))
        .await;
    let oid = once["id"].as_str().unwrap().to_string();
    wait_runs(&mut c, &oid, 1).await;
    for _ in 0..20 {
        // the list, the board and the detail all read the snapshot; give a reaper (if any) the time to act
        c.request("polymind.automation.board", json!({})).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let kept = c.request("cron.get", json!({ "id": oid })).await;
    assert_eq!((kept["enabled"].clone(), kept["state"]["oneShotEnded"].clone()), (json!(false), json!(true)), "{kept}");
    assert_eq!(c.request("cron.list", json!({ "query": "Once" })).await["total"], 1);
    assert_eq!(wait_runs(&mut c, &oid, 1).await["entries"].as_array().unwrap().len(), 1);
    let board = c.request("polymind.automation.board", json!({})).await;
    let card = board["columns"]["scheduled"].as_array().unwrap().iter().find(|c| c["jobId"] == oid.as_str()).cloned().unwrap();
    assert_eq!(card["oneShotEnded"], true);
    assert!(card["lastRunAtMs"].is_i64());

    // an interval that is not a whole number of minutes is refused, not rounded
    let r = c.request_raw("cron.add", json!({ "name": "x", "schedule": { "kind": "every", "everyMs": 90_000 }, "payload": { "kind": "agentTurn", "message": "m" } })).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"]["message"].as_str().unwrap().contains("whole number of minutes"), "{r}");

    // a Turkish screen reads the errors in Turkish
    let mut req = h.url.as_str().into_client_request().unwrap();
    req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
    let (ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let mut tr = Client { ws, events: VecDeque::new(), next_id: 0 };
    tr.read().await;
    tr.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "locale": "tr-TR", "auth": { "token": h.token } })).await;
    let r = tr.request_raw("cron.get", json!({ "id": "nope" })).await;
    assert_eq!(r["error"]["message"], "Otomasyon bulunamadı: nope");
    let pv = tr.request("polymind.automation.preview", json!({ "schedule": { "kind": "every", "everyMs": 1000 } })).await;
    assert_eq!(pv["error"], "Aralık en az 1 dakika olmalı.");
    // the cron parser's English text never reaches a Turkish screen
    let pv = tr.request("polymind.automation.preview", json!({ "schedule": { "kind": "cron", "expr": "61 * * * *" } })).await;
    let msg = pv["error"].as_str().unwrap();
    assert!(msg.starts_with("'61 * * * *' geçerli bir cron ifadesi değil"), "{msg}");
    assert!(!msg.contains("Number out of bounds"), "{msg}");
    let r = tr.request_raw("polymind.channels.delete", json!({ "id": "nope" })).await;
    assert_eq!(r["error"]["message"], "Bu kanal artık yok.");
}

#[tokio::test]
async fn ended_one_shots_are_rescheduled_not_silently_left_on() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let once = c
        .request("cron.add", json!({ "name": "Once", "schedule": { "kind": "at", "at": "2020-01-01T00:00:00.000Z" }, "sessionTarget": "isolated", "payload": { "kind": "agentTurn", "message": "once" } }))
        .await;
    let id = once["id"].as_str().unwrap().to_string();
    wait_runs(&mut c, &id, 1).await;
    for _ in 0..50 {
        if c.request("cron.get", json!({ "id": id })).await["enabled"] == false {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // turning it on again without a new time would leave it "on" with no run: refused with a reason
    let r = c.request_raw("cron.update", json!({ "id": id, "patch": { "enabled": true } })).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"]["message"].as_str().unwrap().contains("already ran"), "{r}");
    // a new time (the edit form does not send `enabled`) schedules it again
    let upd = c.request("cron.update", json!({ "id": id, "patch": { "schedule": { "kind": "at", "at": "2099-06-01T09:00:00.000Z" } } })).await;
    assert_eq!(upd["enabled"], true);
    assert_eq!(upd["state"]["nextRunAtMs"].as_i64(), Some(4_083_987_600_000));

    // a time zone the scheduler cannot honour is refused instead of being ignored
    let far = c.request("polymind.automation.preview", json!({ "schedule": { "kind": "cron", "expr": "0 9 * * *", "tz": "Pacific/Kiritimati" } })).await;
    let far2 = c.request("polymind.automation.preview", json!({ "schedule": { "kind": "cron", "expr": "0 9 * * *", "tz": "Etc/GMT+12" } })).await;
    assert!(far["ok"] == false || far2["ok"] == false, "{far} {far2}");
    let local = c.request("polymind.automation.preview", json!({ "schedule": { "kind": "cron", "expr": "0 9 * * *", "tz": "local" } })).await;
    assert_eq!(local["ok"], true);
    // a newline in the name is refused; Turkish search finds "İ"
    let r = c.request_raw("cron.update", json!({ "id": id, "patch": { "name": "a\nb" } })).await;
    assert_eq!(r["ok"], false);
    c.request("cron.update", json!({ "id": id, "patch": { "name": "İstanbul raporu" } })).await;
    assert_eq!(c.request("cron.list", json!({ "query": "istanbul" })).await["total"], 1);
}

/// Two windows saving at the same moment: both changes stay, and only one of two edits of the same revision wins.
#[tokio::test]
async fn edits_from_two_windows_do_not_overwrite_each_other() {
    let h = harness().await;
    let (mut a, _) = Client::open(&h).await;
    let (mut b, _) = Client::open(&h).await;
    let job = a.request("cron.add", json!({ "name": "Shared", "schedule": { "kind": "every", "everyMs": 3_600_000 }, "payload": { "kind": "agentTurn", "message": "m" } })).await;
    let id = job["id"].as_str().unwrap().to_string();
    for i in 0..10 {
        let every = 60_000 * (i + 2);
        tokio::join!(
            a.request("cron.update", json!({ "id": id, "patch": { "name": format!("name-{i}") } })),
            b.request("cron.update", json!({ "id": id, "patch": { "description": format!("desc-{i}"), "schedule": { "kind": "every", "everyMs": every } } })),
        );
        let got = a.request("cron.get", json!({ "id": id })).await;
        assert_eq!((got["name"].clone(), got["description"].clone(), got["schedule"]["everyMs"].clone()), (json!(format!("name-{i}")), json!(format!("desc-{i}")), json!(every)), "round {i}");
        let edit = |name: &str| json!({ "id": id, "expectedConfigRevision": got["configRevision"], "patch": { "name": name } });
        let (x, y) = tokio::join!(a.request_raw("cron.update", edit("from a")), b.request_raw("cron.update", edit("from b")));
        let lost = match (x["ok"] == true, y["ok"] == true) {
            (true, false) => y,
            (false, true) => x,
            _ => panic!("one edit must win: {x} {y}"),
        };
        assert_eq!(lost["error"]["details"]["code"], "CRON_CONFIG_REVISION_MISMATCH", "{lost}");
    }
}

/// The root of the disk the tests run on.
fn h_root() -> String {
    std::env::temp_dir().ancestors().last().unwrap().display().to_string()
}

/// A token in a webhook address is not sent back to the windows, and saving the form again keeps it.
#[tokio::test]
async fn the_token_of_a_webhook_address_is_masked_and_kept() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let url = "https://hooks.example.org/in?room=1&token=xyzxyz";
    let job = c
        .request("cron.add", json!({ "name": "x", "schedule": { "kind": "every", "everyMs": 3_600_000 }, "payload": { "kind": "agentTurn", "message": "m" }, "delivery": { "mode": "webhook", "to": url } }))
        .await;
    let shown = "https://hooks.example.org/in?room=1&token=••••••";
    assert_eq!(job["delivery"]["to"], shown);
    let id = job["id"].as_str().unwrap().to_string();
    let key = format!("gateway/automations/{id}");
    c.request("cron.update", json!({ "id": id, "patch": { "name": "y", "delivery": { "mode": "webhook", "to": shown } } })).await;
    assert!(h._store.kv_get(&key).await.unwrap().unwrap().to_string().contains(url));
    assert!(!c.request("cron.list", json!({})).await.to_string().contains("xyzxyz"));
    // the same for a name in Turkish capitals and for a secret inside a JSON value
    for (url, shown) in [("https://hooks.example.org/in?ŞİFRE=gizli1", "https://hooks.example.org/in?ŞİFRE=••••••"), (r#"https://hooks.example.org/in?q={"token":"gizli1"}"#, "https://hooks.example.org/in?q=••••••")] {
        let u = c.request("cron.update", json!({ "id": id, "patch": { "delivery": { "mode": "webhook", "to": url } } })).await;
        assert_eq!(u["delivery"]["to"], shown);
        c.request("cron.update", json!({ "id": id, "patch": { "delivery": { "mode": "webhook", "to": shown } } })).await;
        assert_eq!(h._store.kv_get(&key).await.unwrap().unwrap()["delivery"]["url"], url);
        for m in ["cron.list", "polymind.automation.board"] {
            assert!(!c.request(m, json!({})).await.to_string().contains("gizli1"), "{m}");
        }
    }
    c.request("cron.update", json!({ "id": id, "patch": { "delivery": { "mode": "webhook", "to": url } } })).await;
    // an edited address that still has the hidden part cannot be put together again
    let r = tr.request_raw("cron.update", json!({ "id": id, "patch": { "delivery": { "mode": "webhook", "to": shown.replace("room=1", "room=2") } } })).await;
    assert_eq!(r["error"]["details"]["code"], "address_masked", "{r}");
    assert!(r["error"]["message"].as_str().unwrap().starts_with("Webhook adresinin"), "{r}");
    assert!(h._store.kv_get(&key).await.unwrap().unwrap().to_string().contains(url));
}

#[tokio::test]
async fn bad_settings_are_refused_when_saved() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr").await;
    let base = json!({ "name": "x", "schedule": { "kind": "every", "everyMs": 3_600_000 }, "payload": { "kind": "agentTurn", "message": "m" } });
    let with = |k: &str, v: Value| {
        let mut p = base.clone();
        p[k] = v;
        p
    };
    let before = c.request("cron.list", json!({})).await["total"].clone();
    for bad in [
        with("enabled", json!("false")),
        with("name", json!(123)),
        with("name", json!({})),
        with("agentId", json!("ghost-agent")),
        with("delivery", json!("webhook")),
        with("delivery", json!({ "mode": "webhook", "to": "http://169.254.169.254/latest/meta-data" })),
        with("payload", json!({ "kind": "agentTurn", "message": "m", "model": "nope/nope" })),
        with("payload", json!({ "kind": 7, "message": "m" })),
        with("payload", json!({ "kind": "agentTurn", "message": "m", "lightContext": "yes" })),
        with("permissions", json!("all")),
        with("permissions", json!({ "network": "true" })),
        with("projectDir", json!(5)),
        with("sessionTarget", json!(5)),
        with("deleteAfterRun", json!("yes")),
        with("activeHours", json!("09:00-18:00")),
        with("name", json!("\u{301}\u{302}")),
        with("name", json!("a\u{2800}b")),
        with("permissions", json!({ "yolo": true })),
        with("permissions", json!({ "executeAll": true })),
        with("schedule", json!({ "kind": "every", "everyMs": 3_600_000, "tz": "Mars/X" })),
        with("schedule", json!({ "kind": "every", "everyMs": 3_600_000, "tz": 5 })),
        with("delivery", json!({ "mode": "announce", "channel": 5 })),
        with("delivery", json!({ "mode": "announce", "accountId": 5 })),
        with("delivery", json!({ "mode": "webhook", "to": 5 })),
        with("delivery", json!({ "mode": 5 })),
        with("wakeMode", json!(5)),
        with("wakeMode", json!("later")),
        with("description", json!("a\u{202E}b")),
        with("description", json!("ring\u{7}")),
        with("delivery", json!({ "mode": "webhook", "to": "http://router.corp/hook" })),
        with("delivery", json!({ "mode": "webhook", "to": "http://[64:ff9b::a9fe:a9fe]/" })),
    ] {
        let en = c.request_raw("cron.add", bad.clone()).await;
        let t = tr.request_raw("cron.add", bad.clone()).await;
        assert_eq!((en["ok"].as_bool(), t["ok"].as_bool()), (Some(false), Some(false)), "{bad}");
        assert_ne!(en["error"]["message"], t["error"]["message"], "{bad}");
    }
    assert_eq!(c.request("cron.list", json!({})).await["total"], before, "nothing was saved");
    let job = c.request("cron.add", base.clone()).await;
    for bad in [json!({ "enabled": "false" }), json!({ "name": 5 }), json!({ "delivery": "none" }), json!({ "agentId": "ghost" }), json!({ "payload": { "kind": "agentTurn", "model": "nope/nope" } })] {
        assert_eq!(c.request_raw("cron.update", json!({ "id": job["id"], "patch": bad })).await["ok"], false, "{bad}");
    }
    let whole_disk = h_root();
    let r = tr.request_raw("cron.update", json!({ "id": job["id"], "patch": { "projectDir": whole_disk } })).await;
    assert_eq!((r["error"]["details"]["code"].as_str(), r["error"]["message"].as_str()), (Some("CRON_BAD_FIELD"), Some("Diskin tamamı proje klasörü olamaz; içinden bir klasör seçin.")));
    for bad in [json!({ "permissions": [] }), json!({ "permissions": { "editProject": 1 } }), json!({ "sessionTarget": 1 }), json!({ "sessionKey": {} }), json!({ "deleteAfterRun": 1 }),
        json!({ "permissions": { "yolo": true } }), json!({ "schedule": { "kind": "every", "everyMs": 3_600_000, "tz": 5 } }), json!({ "delivery": { "mode": "announce", "channel": 5 } }), json!({ "delivery": { "accountId": 5 } }),
        json!({ "wakeMode": 5 }), json!({ "description": "a\u{202E}b" })] {
        let r = c.request_raw("cron.update", json!({ "id": job["id"], "patch": bad })).await;
        assert_eq!(r["error"]["details"]["code"], "CRON_BAD_FIELD", "{bad}: {r}");
    }
    // a run mode nobody knows does not start a run
    for mode in [json!(5), json!("dew"), json!(""), json!(" "), json!("\t\n")] {
        let r = c.request_raw("cron.run", json!({ "id": job["id"], "mode": mode })).await;
        assert_eq!(r["error"]["details"]["code"], "CRON_BAD_FIELD", "{mode}: {r}");
    }
    let r = tr.request_raw("cron.run", json!({ "id": job["id"], "mode": " " })).await;
    assert_eq!(r["error"]["message"], "Bilinmeyen çalıştırma biçimi: ''.");
    let ran = c.request("cron.runs", json!({ "id": job["id"] })).await;
    assert_eq!(ran["total"], 0, "{ran}");
    let r = tr.request_raw("cron.update", json!({ "id": job["id"], "patch": { "delivery": { "mode": "webhook", "to": "https://example.com/?to\u{200B}ken=abc" } } })).await;
    assert_eq!((r["error"]["details"]["code"].as_str(), r["error"]["message"].as_str()), (Some("url_hidden_chars"), Some("Webhook adresi görünmeyen karakter ya da yazı yönü karakteri içermemeli.")));
    let lines = c.request("cron.update", json!({ "id": job["id"], "patch": { "description": "one\n\ttwo", "wakeMode": "next-heartbeat" } })).await;
    assert_eq!(lines["description"], "one\n\ttwo", "a description may have several lines");
    // a revision that cannot be read does not switch the check off
    for rev in [json!(1), json!(""), json!({}), json!(true)] {
        let r = c.request_raw("cron.update", json!({ "id": job["id"], "expectedConfigRevision": rev, "patch": { "name": "lost" } })).await;
        assert_eq!(r["error"]["details"]["code"], "CRON_BAD_FIELD", "{rev}: {r}");
    }
    assert_eq!(c.request("cron.get", json!({ "id": job["id"] })).await["name"], "x");
    let r = tr.request_raw("polymind.workers.stop", json!({ "kind": "zzz", "id": "x" })).await;
    assert_eq!((r["error"]["details"]["code"].as_str(), r["error"]["message"].as_str()), (Some("BACKGROUND_RUN_KIND"), Some("Tür run ya da council olmalı.")));
    // the council takes only models Polymind knows as members (this server has no member runner of its own)
    let r = c.request_raw("polymind.council.roles.set", json!({ "roles": { "coder": "model:groq/ghost" } })).await;
    assert_eq!(r["error"]["details"]["code"], "COUNCIL_MEMBER_UNAVAILABLE", "{r}");
    c.request("polymind.council.roles.set", json!({ "roles": { "coder": "model:groq/openai/gpt-oss-120b" } })).await;
}

/// Deleting an automation stops its run, and until it ended Background runs shows it under its name.
#[tokio::test]
async fn deleting_a_running_automation_stops_the_run() {
    let h = harness_with(true).await;
    let (mut c, _) = Client::open(&h).await;
    let job = c
        .request("cron.add", json!({ "name": "Long one", "schedule": { "kind": "every", "everyMs": 3_600_000 }, "payload": { "kind": "agentTurn", "message": "NEVER ENDS", "model": "groq/openai/gpt-oss-120b" } }))
        .await;
    let id = job["id"].as_str().unwrap().to_string();
    c.request("cron.run", json!({ "id": id })).await;
    let running = |l: &Value| l["running"].as_array().unwrap().iter().find(|r| r["automationId"] == id.as_str()).cloned();
    let mut seen = None;
    for _ in 0..200 {
        seen = running(&c.request("polymind.workers.list", json!({})).await);
        if seen.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(seen.expect("the run is listed")["title"], "Long one");
    c.request("cron.remove", json!({ "id": id })).await;
    let mut left = true;
    for _ in 0..200 {
        let l = c.request("polymind.workers.list", json!({})).await;
        assert!(!l["running"].as_array().unwrap().iter().chain(l["automations"].as_array().unwrap()).any(|r| r["title"] == id.as_str() || r["name"] == id.as_str()), "the raw id is shown: {l}");
        left = !l["running"].as_array().unwrap().is_empty() || !l["automations"].as_array().unwrap().is_empty();
        if !left {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!left, "the run of a deleted automation goes on");
}

#[tokio::test]
async fn run_now_follows_the_active_hours() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    // a one-hour window that starts two hours from now: closed right now
    let now = chrono::Local::now();
    let start = (now + chrono::Duration::hours(2)).format("%H:%M").to_string();
    let end = (now + chrono::Duration::hours(3)).format("%H:%M").to_string();
    let job = c
        .request("cron.add", json!({
            "name": "Office hours", "schedule": { "kind": "every", "everyMs": 3_600_000 }, "sessionTarget": "isolated",
            "activeHours": { "start": start, "end": end }, "payload": { "kind": "agentTurn", "message": "check" },
        }))
        .await;
    let id = job["id"].as_str().unwrap().to_string();
    let r = c.request("cron.run", json!({ "id": id, "mode": "force" })).await;
    assert_eq!((r["ran"].clone(), r["reason"].clone()), (json!(false), json!("outside-active-hours")), "{r}");
    // the next run shown is one the scheduler will really make: inside the window
    let next = job["state"]["nextRunAtMs"].as_i64().unwrap();
    let t = chrono::TimeZone::timestamp_millis_opt(&chrono::Local, next).single().unwrap().format("%H:%M").to_string();
    assert!(t >= start || start > end, "next run {t} is before the window {start}-{end}");
    // with the window open all day it runs
    c.request("cron.update", json!({ "id": id, "patch": { "activeHours": null } })).await;
    let r = c.request("cron.run", json!({ "id": id, "mode": "force" })).await;
    assert_eq!(r["enqueued"], true, "{r}");
    wait_runs(&mut c, &id, 1).await;
}

/// The result of an automation delivered as an app notification reaches every window as its own event.
#[tokio::test]
async fn a_notification_delivery_sends_its_own_event() {
    let h = harness().await;
    let (mut c, hello) = Client::open(&h).await;
    let (mut other, _) = Client::open_in(&h, "tr").await;
    assert!(hello["features"]["events"].as_array().unwrap().contains(&json!("polymind.automation.notice")));
    let job = c
        .request("cron.add", json!({ "name": "Morning note", "schedule": { "kind": "every", "everyMs": 3_600_000 }, "payload": { "kind": "agentTurn", "message": "say hi" }, "delivery": { "mode": "announce", "channel": "last" } }))
        .await;
    c.request("cron.run", json!({ "id": job["id"], "mode": "force" })).await;
    for w in [&mut c, &mut other] {
        let e = w.event("polymind.automation.notice").await["payload"].clone();
        assert_eq!((&e["jobId"], e["name"].as_str(), e["text"].as_str()), (&job["id"], Some("Morning note"), Some("report for: say hi")), "{e}");
        assert_eq!(e["status"], "ok", "{e}");
    }
}

/// S2-188: a failed run with this delivery reaches every window too, in its own language and in no chat.
#[tokio::test]
async fn a_failed_run_with_notification_delivery_sends_its_own_event() {
    let h = harness().await;
    let (mut c, _) = Client::open(&h).await;
    let (mut other, _) = Client::open_in(&h, "tr").await;
    let job = c
        .request("cron.add", json!({ "name": "Morning note", "schedule": { "kind": "every", "everyMs": 3_600_000 }, "payload": { "kind": "agentTurn", "message": "FAIL PROVIDER GONE" }, "delivery": { "mode": "announce", "channel": "last" } }))
        .await;
    c.request("cron.run", json!({ "id": job["id"], "mode": "force" })).await;
    let texts = [
        "The provider of this model is not set up in Polymind. Pick another model.",
        "Bu modelin sağlayıcısı Polymind'de kurulu değil. Başka bir model seçin.",
    ];
    for (w, text) in [&mut c, &mut other].into_iter().zip(texts) {
        let e = w.event("polymind.automation.notice").await["payload"].clone();
        assert_eq!((&e["jobId"], e["name"].as_str(), e["status"].as_str(), e["text"].as_str()), (&job["id"], Some("Morning note"), Some("error"), Some(text)), "{e}");
        assert!(e.get("sessionKey").is_none() && e.get("runId").is_none(), "{e}");
    }
    let runs = wait_runs(&mut c, job["id"].as_str().unwrap(), 1).await;
    assert_eq!(runs["entries"][0]["status"], "error", "{runs}");
    for w in [&mut c, &mut other] {
        w.request("cron.status", json!({})).await; // everything sent before this answer has been read
        let in_chat: Vec<&Value> = w.events.iter().filter(|e| ["chat", "agent"].contains(&e["event"].as_str().unwrap())).collect();
        assert!(in_chat.is_empty(), "{in_chat:?}");
        assert!(!w.events.iter().any(|e| e["event"] == "polymind.automation.notice"), "announced once");
    }
}

/// S2-270: a scheduled run whose folder is gone is refused, and each window reads why in its own language.
#[tokio::test]
async fn a_scheduled_run_in_a_missing_folder_says_why_in_each_language() {
    let h = harness().await;
    let dir = h.project.path().join("work");
    std::fs::create_dir(&dir).unwrap();
    let (mut c, _) = Client::open(&h).await;
    let (mut tr, _) = Client::open_in(&h, "tr-TR").await;
    let at = (chrono::Utc::now() + chrono::Duration::milliseconds(1500)).to_rfc3339();
    let job = c
        .request(
            "cron.add",
            json!({ "name": "x", "schedule": { "kind": "at", "at": at }, "sessionTarget": "isolated", "wakeMode": "now", "projectDir": dir, "payload": { "kind": "agentTurn", "message": "m" }, "delivery": { "mode": "announce", "channel": "last" } }),
        )
        .await;
    std::fs::remove_dir(&dir).unwrap();
    let id = job["id"].as_str().unwrap();
    for (w, end) in [(&mut c, "' does not exist"), (&mut tr, "' proje klasörü bulunamadı.")] {
        let run = wait_runs(w, id, 1).await["entries"][0].clone();
        assert_eq!(run["status"], "error", "{run}");
        let text = run["error"].as_str().unwrap();
        assert!(text.ends_with(end) && text.contains("work"), "{run}");
        let notice = w.event("polymind.automation.notice").await;
        assert_eq!(notice["payload"]["text"], text, "{notice}");
        let state = w.request("cron.get", json!({ "id": id })).await["state"].clone();
        assert_eq!(state["lastError"], text, "{state}");
    }
}

/// QA16 B 4: the folder was there when the automation was saved and is gone now: "Run now" is refused and makes no chat.
#[tokio::test]
async fn an_automation_does_not_run_in_a_missing_folder() {
    let h = harness().await;
    let dir = h.project.path().join("work");
    std::fs::create_dir(&dir).unwrap();
    let (mut c, _) = Client::open(&h).await;
    let job = c
        .request(
            "cron.add",
            json!({ "name": "x", "enabled": false, "schedule": { "kind": "cron", "expr": "0 9 * * *" }, "sessionTarget": "isolated", "wakeMode": "now", "projectDir": dir, "payload": { "kind": "agentTurn", "message": "m" } }),
        )
        .await;
    std::fs::remove_dir(&dir).unwrap();
    let count = h._store.list_sessions(None, true).await.unwrap().len();
    let r = c.request_raw("cron.run", json!({ "id": job["id"] })).await;
    assert_eq!((&r["ok"], &r["error"]["details"]["code"]), (&json!(false), &json!("folder_not_found")), "{r}");
    assert!(r["error"]["message"].as_str().unwrap().ends_with("does not exist"), "{r}");
    let (mut tr, _) = Client::open_in(&h, "tr-TR").await;
    let r = tr.request_raw("cron.run", json!({ "id": job["id"] })).await;
    assert!(r["error"]["message"].as_str().unwrap().ends_with("proje klasörü bulunamadı."), "{r}");
    assert_eq!(h._store.list_sessions(None, true).await.unwrap().len(), count, "no chat was made");
    std::fs::create_dir(&dir).unwrap();
    assert_eq!(c.request("cron.run", json!({ "id": job["id"] })).await["enqueued"], true);
}
