//! Dev desktop for the phone web client: the REAL stack, nothing faked on the desktop side.
//!
//!   cargo run -p pm-remote --example remote_dev_desktop -- --base 19271 [--ui-dir apps/ui/dist/remote-ui]
//!
//! Starts on 127.0.0.1 (base = B):
//!   B     recording TCP proxy in front of the relay (the relay URL of the desktop AND of the phone web app)
//!   B+2   static phone web app (SPA fallback, CSP and security headers, dynamic /config.json)
//!   B+4   control API (see `help` at GET /), loopback only
//!   B+5   the real `pm-relay` (library) with a fake GitHub and a fake mailer, file database, tracing log to a file
//! and the real `UiServer` (scripted provider, in-memory secrets) with the real `RemoteLink` attached.
//! Never touches the macOS keychain, the real relay, GitHub or SMTP. Everything lives in a temp dir.
//!
//! Scripted provider: a user message starting with `edit` asks to run a Write tool (normal approval), `danger` a
//! Dangerous tool, anything else is echoed back in small streamed pieces ("You said: <text>").

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, Request, Response, StatusCode};
use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_relay::config::Config as RelayConfig;
use pm_relay::db::Db;
use pm_relay::github::{DeviceCode, GithubApi, GithubError, GithubProfile, TokenPoll};
use pm_relay::mailer::FakeMailer;
use pm_relay::AppState;
use pm_remote::{LinkOptions, RemoteLink};
use pm_remote_proto::{DeviceGrant, Scope};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{PairMode, RemoteControl, RemoteSettingsPatch, SignInMethod, SignInStart, SignInState, UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

const TERMS: &str = "e2e-1";
const DEFAULT_EMAIL: &str = "owner@example.test";
const PROVIDER_KEY: &str = "sk-e2e-PROVIDER-KEY-must-never-leave-this-computer-0123456789";
const FAKE_GH_TOKEN: &str = "gho_E2EFAKEGITHUBACCESSTOKEN0123456789abcdef";

// ------------------------------------------------------------------ fake GitHub (the relay's GithubApi)

#[derive(Default)]
struct GhState {
    authorized: bool,
    profile: Option<GithubProfile>,
}
#[derive(Clone, Default)]
struct FakeGithub(Arc<Mutex<GhState>>);

#[async_trait]
impl GithubApi for FakeGithub {
    async fn start_device(&self, _client_id: &str) -> Result<DeviceCode, GithubError> {
        Ok(DeviceCode { device_code: "fake-device-code-e2e-0123456789abcdef0123456789".into(), user_code: "WDJB-MJHT".into(), verification_uri: "https://github.com/login/device".into(), expires_in: 900, interval: 5 })
    }
    async fn poll_token(&self, _client_id: &str, _device_code: &str) -> Result<TokenPoll, GithubError> {
        Ok(if self.0.lock().unwrap().authorized { TokenPoll::Token(FAKE_GH_TOKEN.into()) } else { TokenPoll::Pending })
    }
    async fn profile(&self, _access_token: &str) -> Result<GithubProfile, GithubError> {
        self.0.lock().unwrap().profile.clone().ok_or(GithubError::Upstream)
    }
}

// ------------------------------------------------------------------ relay (library, restartable)

struct RelayHandle {
    addr: SocketAddr,
    db: Db,
    mailer: FakeMailer,
    github: FakeGithub,
    app_origin: String,
    state: Option<Arc<AppState>>,
    serve: Option<tokio::task::JoinHandle<()>>,
}

impl RelayHandle {
    async fn start(&mut self) -> Result<(), String> {
        if self.serve.is_some() {
            return Ok(());
        }
        let mut last = None;
        for _ in 0..60 {
            match TcpListener::bind(self.addr).await {
                Ok(l) => {
                    let mut c = RelayConfig::for_tests();
                    c.terms_version = TERMS.to_string();
                    c.allowed_origins = vec![self.app_origin.clone()];
                    c.public_url = format!("http://{}", self.addr);
                    let m: Option<Arc<dyn pm_relay::mailer::Mailer>> = Some(Arc::new(self.mailer.clone()));
                    let state = AppState::new(c, self.db.clone(), m, Arc::new(self.github.clone()));
                    pm_relay::ws::spawn_sweeper(state.clone());
                    let st = state.clone();
                    self.serve = Some(tokio::spawn(async move {
                        let _ = pm_relay::app::serve(st, l).await;
                    }));
                    self.state = Some(state);
                    return Ok(());
                }
                Err(e) => {
                    last = Some(e);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
        Err(format!("could not bind the relay port: {last:?}"))
    }

    async fn stop(&mut self) {
        if let Some(s) = self.state.take() {
            s.shutdown.cancel();
        }
        if let Some(h) = self.serve.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), h).await;
        }
    }
}

// ------------------------------------------------------------------ recording proxy

struct Proxy {
    seen: Arc<Mutex<Vec<u8>>>,
}

const SEEN_CAP: usize = 64 * 1024 * 1024;

impl Proxy {
    async fn start(listen: SocketAddr, target: SocketAddr) -> std::io::Result<Proxy> {
        let l = TcpListener::bind(listen).await?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((client, _)) = l.accept().await else { return };
                let s3 = s2.clone();
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let Ok(server) = tokio::net::TcpStream::connect(target).await else { return };
                    let (mut cr, mut cw) = client.into_split();
                    let (mut sr, mut sw) = server.into_split();
                    let s4 = s3.clone();
                    let up = tokio::spawn(async move {
                        let mut buf = vec![0u8; 16384];
                        while let Ok(n) = cr.read(&mut buf).await {
                            if n == 0 || sw.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                            let mut g = s3.lock().unwrap();
                            if g.len() < SEEN_CAP {
                                g.extend_from_slice(&buf[..n]);
                            }
                        }
                    });
                    let mut buf = vec![0u8; 16384];
                    while let Ok(n) = sr.read(&mut buf).await {
                        if n == 0 || cw.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                        let mut g = s4.lock().unwrap();
                        if g.len() < SEEN_CAP {
                            g.extend_from_slice(&buf[..n]);
                        }
                    }
                    up.abort();
                });
            }
        });
        Ok(Proxy { seen })
    }
    fn count(&self, needle: &[u8]) -> usize {
        let g = self.seen.lock().unwrap();
        count_in(&g, needle)
    }
    fn http_request_lines(&self) -> Vec<String> {
        let g = self.seen.lock().unwrap();
        let text = String::from_utf8_lossy(&g);
        let mut out = Vec::new();
        for line in text.split("\r\n") {
            for m in ["GET ", "POST ", "PUT ", "PATCH ", "DELETE ", "OPTIONS "] {
                if line.starts_with(m) && line.ends_with(" HTTP/1.1") && line.len() < 400 {
                    out.push(line.to_string());
                }
            }
        }
        out
    }
}

fn count_in(hay: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || hay.len() < needle.len() {
        return 0;
    }
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}

// ------------------------------------------------------------------ scripted provider and tools

struct FakeProvider {
    cfg: ProviderConfig,
}

#[async_trait]
impl Provider for FakeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        let first_user = req
            .messages
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| m.parts.iter().filter_map(|p| if let ContentPart::Text { text } = p { Some(text.as_str()) } else { None }).collect::<Vec<_>>().join(""))
            .unwrap_or_default();
        let after_tool = req.messages.last().is_some_and(|m| m.role == Role::Tool);
        let tool_for = |name: &str| -> Vec<Result<StreamEvent, ProviderError>> {
            vec![
                Ok(StreamEvent::ToolCallStart { id: "call-1".into(), name: name.into() }),
                Ok(StreamEvent::ToolCallEnd { id: "call-1".into(), name: name.into(), arguments: json!({ "path": "a.txt" }) }),
                Ok(StreamEvent::Done { stop_reason: StopReason::ToolUse }),
            ]
        };
        let events: Vec<Result<StreamEvent, ProviderError>> = if req.tools.is_empty() {
            vec![Ok(StreamEvent::TextDelta { text: "Greeting".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        } else if after_tool {
            vec![Ok(StreamEvent::TextDelta { text: "Tool finished.".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        } else if first_user.starts_with("danger") {
            tool_for("fake_danger")
        } else if first_user.starts_with("edit") {
            tool_for("fake_edit")
        } else {
            vec![
                Ok(StreamEvent::TextDelta { text: "You said: ".into() }),
                Ok(StreamEvent::TextDelta { text: first_user.clone() }),
                Ok(StreamEvent::TextDelta { text: " (streamed".into() }),
                Ok(StreamEvent::TextDelta { text: " in several".into() }),
                Ok(StreamEvent::TextDelta { text: " small pieces)".into() }),
                Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn }),
            ]
        };
        Ok(Box::pin(futures::stream::iter(events).then(|e| async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            e
        })))
    }
}

struct FakeFactory;
impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone() })
    }
}

struct FakeTool {
    name: &'static str,
    risk: RiskLevel,
}

#[async_trait]
impl Tool for FakeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: self.name.into(), description: format!("{} (test tool)", self.name), input_schema: json!({ "type": "object" }) }
    }
    fn risk(&self, _input: &Value, _cwd: &Path) -> RiskLevel {
        self.risk
    }
    async fn call(&self, _input: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput { content: format!("{} ok", self.name), ..Default::default() }
    }
}

// ------------------------------------------------------------------ loopback gateway client (the desktop's own window)

type LocalReq = (String, Value, oneshot::Sender<Value>);

struct LocalClient {
    tx: mpsc::UnboundedSender<LocalReq>,
    main_session: String,
}

impl LocalClient {
    async fn connect(port: u16, token: &str) -> LocalClient {
        let mut req = format!("ws://127.0.0.1:{port}/").into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{port}").parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("local ws");
        // challenge
        loop {
            match ws.next().await {
                Some(Ok(WsMsg::Text(t))) => {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v["event"] == "connect.challenge" {
                        break;
                    }
                }
                Some(Ok(_)) => continue,
                other => panic!("local socket ended: {other:?}"),
            }
        }
        let connect = json!({ "type": "req", "id": "c0", "method": "connect", "params": { "minProtocol": 4, "maxProtocol": 4, "client": { "id": "remote-dev-desktop", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": token } } });
        ws.send(WsMsg::Text(connect.to_string().into())).await.unwrap();
        let mut main_session = "agent:main:main".to_string();
        loop {
            match ws.next().await {
                Some(Ok(WsMsg::Text(t))) => {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v["type"] == "res" && v["id"] == "c0" {
                        assert_eq!(v["ok"], true, "local connect failed: {v}");
                        if let Some(k) = v["payload"]["snapshot"]["sessionDefaults"]["mainSessionKey"].as_str() {
                            main_session = k.to_string();
                        }
                        break;
                    }
                }
                Some(Ok(_)) => continue,
                other => panic!("local socket ended: {other:?}"),
            }
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<LocalReq>();
        tokio::spawn(async move {
            let mut next_id = 0u64;
            let mut waiting: std::collections::HashMap<String, oneshot::Sender<Value>> = Default::default();
            loop {
                tokio::select! {
                    m = ws.next() => match m {
                        Some(Ok(WsMsg::Text(t))) => {
                            let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
                            if v["type"] == "res" {
                                if let Some(tx) = v["id"].as_str().and_then(|id| waiting.remove(id)) {
                                    let _ = tx.send(v);
                                }
                            }
                        }
                        Some(Ok(_)) => {}
                        _ => return,
                    },
                    r = rx.recv() => match r {
                        Some((method, params, reply)) => {
                            next_id += 1;
                            let id = format!("l{next_id}");
                            waiting.insert(id.clone(), reply);
                            let _ = ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await;
                        }
                        None => return,
                    },
                }
            }
        });
        LocalClient { tx, main_session }
    }

    /// The whole `res` frame (ok or error).
    async fn call(&self, method: &str, params: Value) -> Value {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send((method.to_string(), params, tx));
        match tokio::time::timeout(Duration::from_secs(20), rx).await {
            Ok(Ok(v)) => v,
            _ => json!({ "ok": false, "error": { "code": "LOCAL_TIMEOUT" } }),
        }
    }
}

// ------------------------------------------------------------------ control API

struct Ctl {
    relay: tokio::sync::Mutex<RelayHandle>,
    proxy: Proxy,
    link: Arc<RemoteLink>,
    local: LocalClient,
    last_pair: Mutex<Option<String>>,
    log_path: PathBuf,
    db_path: PathBuf,
    mailer: FakeMailer,
    github: FakeGithub,
    ui_dir: PathBuf,
    ports: Ports,
    quit: mpsc::UnboundedSender<()>,
}

#[derive(Clone, Copy)]
struct Ports {
    proxy: u16,
    app: u16,
    ctl: u16,
}

fn jr(v: Value) -> Response<Body> {
    let mut r = Response::new(Body::from(v.to_string()));
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    r
}

fn err(code: StatusCode, msg: &str) -> Response<Body> {
    let mut r = jr(json!({ "error": msg }));
    *r.status_mut() = code;
    r
}

fn q(req: &Request<Body>, key: &str) -> Option<String> {
    let u = reqwest::Url::parse(&format!("http://x{}", req.uri())).ok()?;
    u.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned())
}

fn tv<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

fn rerr(e: pm_ui_server::RemoteError) -> Response<Body> {
    err(StatusCode::BAD_REQUEST, &format!("{}: {}", e.code, e.message))
}

async fn file_count(path: &Path, needle: &[u8]) -> usize {
    let mut total = 0;
    for suffix in ["", "-wal", "-shm"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        if let Ok(b) = tokio::fs::read(PathBuf::from(p)).await {
            total += count_in(&b, needle);
        }
    }
    total
}

async fn control(State(c): State<Arc<Ctl>>, req: Request<Body>) -> Response<Body> {
    let key = format!("{} {}", req.method(), req.uri().path());
    let link = &c.link;
    match key.as_str() {
        "GET /" => jr(json!({ "help": ["GET /state", "POST /signin?email=", "POST /signout", "POST /enable?on=1", "POST /offer[?short=1]", "POST /pair/approve?scope=chat&dangerous=0", "POST /pair/deny", "POST /pair/cancel",
            "POST /approval?kind=normal|dangerous", "POST /approval/resolve?id=&decision=allow-once|deny", "POST /confirm?id=&allow=1", "GET /confirmations", "POST /scope?scope=&dangerous=&id=",
            "POST /revoke-phones", "POST /relay/stop|start|restart", "GET /audit", "GET /mail/last?to=", "POST /github/authorize?on=1&email=", "GET /log/count?needle=", "GET /wire/count?needle=",
            "GET /wire/requests", "GET /relaydb/count?needle=", "POST /quit"] })),
        "GET /state" => {
            let status = link.status().await;
            let devices = link.list_devices().await.map(|d| tv(&d)).unwrap_or(Value::Null);
            let pair_id = c.last_pair.lock().unwrap().clone();
            let pairing = match &pair_id {
                Some(id) => link.pairing_status(id).await.map(|s| tv(&s)).unwrap_or(Value::Null),
                None => Value::Null,
            };
            let conf = c.local.call("polymind.remote.pendingConfirmations", json!({})).await;
            let exec = c.local.call("exec.approval.list", json!({})).await;
            let plugin = c.local.call("plugin.approval.list", json!({})).await;
            let relay_up = c.relay.lock().await.serve.is_some();
            jr(json!({
                "status": tv(&status), "devices": devices, "pairing": pairing, "pairId": pair_id,
                "confirmations": conf["payload"]["confirmations"], "execApprovals": exec["payload"], "pluginApprovals": plugin["payload"],
                "relayUp": relay_up, "providerKeyLen": PROVIDER_KEY.len(),
                "urls": { "app": format!("http://127.0.0.1:{}", c.ports.app), "relay": format!("http://127.0.0.1:{}", c.ports.proxy), "control": format!("http://127.0.0.1:{}", c.ports.ctl) },
            }))
        }
        "POST /signin" => {
            let email = q(&req, "email").unwrap_or_else(|| DEFAULT_EMAIL.to_string());
            let p = match link.sign_in_start(SignInStart { method: SignInMethod::Email, email: Some(email.clone()), accept_terms: true }).await {
                Ok(p) => p,
                Err(e) => return rerr(e),
            };
            let Some((code, _)) = c.mailer.last_sign_in(&email) else { return err(StatusCode::INTERNAL_SERVER_ERROR, "no sign-in mail") };
            if let Err(e) = link.sign_in_verify(&p.request_id, &code).await {
                return rerr(e);
            }
            for _ in 0..60 {
                match link.sign_in_poll(&p.request_id).await {
                    Ok(r) if r.status == SignInState::Approved => return jr(json!({ "ok": true, "email": email })),
                    Ok(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                    Err(e) => return rerr(e),
                }
            }
            err(StatusCode::GATEWAY_TIMEOUT, "sign-in did not finish")
        }
        "POST /signout" => match link.sign_out().await {
            Ok(()) => jr(json!({ "ok": true })),
            Err(e) => rerr(e),
        },
        "POST /enable" => {
            let on = q(&req, "on").map(|v| v != "0").unwrap_or(true);
            match link.update_settings(RemoteSettingsPatch { enabled: Some(on), ..Default::default() }).await {
                Ok(s) => jr(json!({ "ok": true, "settings": tv(&s) })),
                Err(e) => rerr(e),
            }
        }
        "POST /offer" => {
            let mode = if q(&req, "short").is_some_and(|v| v != "0") { PairMode::ShortCode } else { PairMode::Qr };
            match link.pairing_start(mode).await {
                Ok(o) => {
                    *c.last_pair.lock().unwrap() = Some(o.pair_id.clone());
                    jr(json!({ "pairId": o.pair_id, "link": o.url, "shortCode": o.short_code, "expiresAtMs": o.expires_at_ms }))
                }
                Err(e) => rerr(e),
            }
        }
        "POST /pair/approve" => {
            let Some(id) = c.last_pair.lock().unwrap().clone() else { return err(StatusCode::BAD_REQUEST, "no offer") };
            let scope: Scope = q(&req, "scope").unwrap_or_else(|| "chat".into()).parse().unwrap_or_default();
            let dangerous = q(&req, "dangerous").is_some_and(|v| v == "1");
            match link.pairing_approve(&id, DeviceGrant::new(scope, dangerous), None).await {
                Ok(d) => jr(json!({ "ok": true, "device": tv(&d) })),
                Err(e) => rerr(e),
            }
        }
        "POST /pair/deny" | "POST /pair/cancel" => {
            let Some(id) = c.last_pair.lock().unwrap().clone() else { return err(StatusCode::BAD_REQUEST, "no offer") };
            let r = if key.ends_with("deny") { link.pairing_deny(&id).await } else { link.pairing_cancel(&id).await };
            match r {
                Ok(()) => jr(json!({ "ok": true })),
                Err(e) => rerr(e),
            }
        }
        "POST /approval" => {
            let dangerous = q(&req, "kind").is_some_and(|k| k == "dangerous");
            let text = q(&req, "text").unwrap_or_else(|| "now".into());
            let message = format!("{} {}", if dangerous { "danger" } else { "edit" }, text);
            let r = c.local.call("chat.send", json!({ "sessionKey": c.local.main_session, "message": message, "idempotencyKey": format!("dev-{}", pm_types::now_ms()) })).await;
            jr(json!({ "ok": r["ok"], "res": r }))
        }
        "POST /approval/resolve" => {
            let r = c.local.call("approval.resolve", json!({ "id": q(&req, "id").unwrap_or_default(), "decision": q(&req, "decision").unwrap_or_else(|| "allow-once".into()) })).await;
            jr(r)
        }
        "POST /confirm" => {
            let allow = q(&req, "allow").is_some_and(|v| v == "1");
            let r = c.local.call("polymind.remote.confirmApproval", json!({ "approvalId": q(&req, "id").unwrap_or_default(), "confirm": allow })).await;
            jr(r)
        }
        "GET /confirmations" => jr(c.local.call("polymind.remote.pendingConfirmations", json!({})).await),
        "POST /scope" => {
            let scope: Scope = q(&req, "scope").unwrap_or_else(|| "chat".into()).parse().unwrap_or_default();
            let dangerous = q(&req, "dangerous").is_some_and(|v| v == "1");
            let ids: Vec<String> = match q(&req, "id") {
                Some(i) => vec![i],
                None => link.list_devices().await.map(|l| l.into_iter().map(|d| d.id).collect()).unwrap_or_default(),
            };
            for id in &ids {
                if let Err(e) = link.set_device_grant(id, DeviceGrant::new(scope, dangerous)).await {
                    return rerr(e);
                }
            }
            jr(json!({ "ok": true, "changed": ids.len() }))
        }
        "POST /revoke-phones" => {
            let ids: Vec<String> = link.list_devices().await.map(|l| l.into_iter().map(|d| d.id).collect()).unwrap_or_default();
            for id in &ids {
                if let Err(e) = link.revoke_device(id).await {
                    return rerr(e);
                }
            }
            jr(json!({ "ok": true, "revoked": ids.len(), "atMs": pm_types::now_ms() }))
        }
        "POST /relay/stop" => {
            c.relay.lock().await.stop().await;
            jr(json!({ "ok": true }))
        }
        "POST /relay/start" => match c.relay.lock().await.start().await {
            Ok(()) => jr(json!({ "ok": true })),
            Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        },
        "POST /relay/restart" => {
            let mut r = c.relay.lock().await;
            r.stop().await;
            match r.start().await {
                Ok(()) => jr(json!({ "ok": true })),
                Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
            }
        }
        "GET /audit" => match link.audit_list(200, None).await {
            Ok(a) => jr(json!({ "audit": tv(&a) })),
            Err(e) => rerr(e),
        },
        "GET /mail/last" => {
            let to = q(&req, "to").unwrap_or_else(|| DEFAULT_EMAIL.into());
            match c.mailer.last_sign_in(&to) {
                Some((code, _)) => jr(json!({ "code": code })),
                None => jr(json!({ "code": null })),
            }
        }
        "POST /github/authorize" => {
            let on = q(&req, "on").is_none_or(|v| v != "0");
            let email = q(&req, "email").unwrap_or_else(|| DEFAULT_EMAIL.into());
            let mut g = c.github.0.lock().unwrap();
            g.authorized = on;
            g.profile = Some(GithubProfile { id: 424242, email: Some(email) });
            jr(json!({ "ok": true }))
        }
        // Greppable checks that never echo the secret: they return counts only.
        "GET /log/count" => {
            let needle = q(&req, "needle").unwrap_or_default();
            let b = tokio::fs::read(&c.log_path).await.unwrap_or_default();
            jr(json!({ "count": count_in(&b, needle.as_bytes()), "bytes": b.len() }))
        }
        "GET /wire/count" => {
            let needle = q(&req, "needle").unwrap_or_default();
            jr(json!({ "count": c.proxy.count(needle.as_bytes()), "bytes": c.proxy.seen.lock().unwrap().len() }))
        }
        "GET /wire/requests" => jr(json!({ "lines": c.proxy.http_request_lines() })),
        "GET /relaydb/count" => {
            let needle = q(&req, "needle").unwrap_or_default();
            jr(json!({ "count": file_count(&c.db_path, needle.as_bytes()).await }))
        }
        "GET /provider-key" => jr(json!({ "key": PROVIDER_KEY })),
        "POST /quit" => {
            let _ = c.quit.send(());
            jr(json!({ "ok": true }))
        }
        _ => err(StatusCode::NOT_FOUND, "unknown control call (GET / lists them)"),
    }
}

// ------------------------------------------------------------------ static phone web app

fn mime(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "wasm" => "application/wasm",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

async fn app_server(State(c): State<Arc<Ctl>>, req: Request<Body>) -> Response<Body> {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return err(StatusCode::METHOD_NOT_ALLOWED, "GET only");
    }
    let path = req.uri().path().to_string();
    let csp = format!(
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:; media-src 'self' blob:; connect-src 'self' http://127.0.0.1:{p} ws://127.0.0.1:{p}; manifest-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'; frame-ancestors 'none'",
        p = c.ports.proxy
    );
    let mut resp = if path == "/config.json" {
        let mut r = jr(json!({ "relayUrl": format!("http://127.0.0.1:{}", c.ports.proxy), "termsUrl": format!("http://127.0.0.1:{}/terms-placeholder", c.ports.app) }));
        r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        r
    } else {
        let rel = path.trim_start_matches('/');
        let ok_rel = !rel.split('/').any(|s| s == "..");
        let mut file = c.ui_dir.join(if ok_rel { rel } else { "index.html" });
        let has_ext = Path::new(rel).extension().is_some();
        if rel.is_empty() || !file.is_file() {
            if has_ext && path != "/p" {
                return err(StatusCode::NOT_FOUND, "not found");
            }
            file = c.ui_dir.join("index.html"); // SPA fallback, also for /p
        }
        match tokio::fs::read(&file).await {
            Ok(bytes) => {
                let mut r = Response::new(Body::from(bytes));
                r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime(&file)));
                let nocache = file.ends_with("index.html") || file.ends_with("sw.js");
                r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(if nocache { "no-cache" } else { "public, max-age=3600" }));
                r
            }
            Err(_) => return err(StatusCode::NOT_FOUND, "not found"),
        }
    };
    let h = resp.headers_mut();
    h.insert("content-security-policy", HeaderValue::from_str(&csp).unwrap());
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert("cross-origin-opener-policy", HeaderValue::from_static("same-origin"));
    resp
}

// ------------------------------------------------------------------ main

#[tokio::main]
async fn main() -> anyhow_free::Result<()> {
    let mut base: u16 = 19271;
    let mut ui_dir = PathBuf::from("apps/ui/dist/remote-ui");
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--base" => base = args.next().and_then(|v| v.parse().ok()).unwrap_or(base),
            "--ui-dir" => ui_dir = args.next().map(PathBuf::from).unwrap_or(ui_dir),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let ui_dir = std::fs::canonicalize(&ui_dir).unwrap_or(ui_dir);
    if !ui_dir.join("index.html").is_file() {
        return Err(format!("no index.html in {} (run the remote UI build first)", ui_dir.display()).into());
    }
    let ports = Ports { proxy: base, app: base + 2, ctl: base + 4 };
    let relay_port = base + 5;
    let tmp = tempfile::tempdir()?;

    // tracing to a file: relay + link + server logs, for the "no secrets in logs" check
    let log_path = tmp.path().join("relay.log");
    {
        let file = std::fs::File::create(&log_path)?;
        let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,pm_relay=debug,pm_remote=debug,pm_ui_server=info"));
        let _ = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(Mutex::new(file)).try_init();
    }

    // relay
    let db_path = tmp.path().join("relay.db");
    let relay_addr: SocketAddr = format!("127.0.0.1:{relay_port}").parse()?;
    let mailer = FakeMailer::new();
    let github = FakeGithub::default();
    let mut relay = RelayHandle { addr: relay_addr, db: Db::open(&db_path)?, mailer: mailer.clone(), github: github.clone(), app_origin: format!("http://127.0.0.1:{}", ports.app), state: None, serve: None };
    relay.start().await?;
    let proxy = Proxy::start(format!("127.0.0.1:{}", ports.proxy).parse()?, relay_addr).await?;
    let relay_url = format!("http://127.0.0.1:{}", ports.proxy);

    // desktop: real UiServer + real RemoteLink with in-memory secrets (never the keychain)
    let store = SqliteStore::open_in_memory()?;
    let dyn_store: Arc<dyn Store> = store.clone();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let provider_secrets = Arc::new(MemorySecrets::new());
    let router = Router::new(dyn_store.clone(), provider_secrets.clone(), Arc::new(FakeFactory), Router::builtin_catalog()).await?;
    router.add_key("groq", "key-1", PROVIDER_KEY).await?;
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![
        Arc::new(FakeTool { name: "fake_echo", risk: RiskLevel::ReadOnly }),
        Arc::new(FakeTool { name: "fake_edit", risk: RiskLevel::WriteExternal }),
        Arc::new(FakeTool { name: "fake_danger", risk: RiskLevel::Dangerous }),
    ]));
    let cfg = EngineConfig { default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] }, checkpoints_enabled: false, ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: dyn_store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(dyn_store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: dyn_store, mcp, gateway: None, tools: Some(tools), gate: gate.clone(), hub, extras: Default::default() };
    let server = Arc::new(UiServer::new(deps, UiConfig { token: Some("dev-desktop-token-0123456789abcdef".into()), tick_interval_ms: 60_000, data_dir: Some(tmp.path().join("ui")), ..Default::default() }));
    let opts = LinkOptions {
        backoff_min: Duration::from_millis(200),
        backoff_max: Duration::from_secs(2),
        stable_after: Duration::from_secs(2),
        default_device_name: Some("Office PC".into()),
        app_host: Some(format!("127.0.0.1:{}", ports.app)),
        ..Default::default()
    };
    let link = RemoteLink::start_with(store.clone(), Arc::new(MemorySecrets::new()), opts).await;
    link.update_settings(RemoteSettingsPatch { relay_url: Some(relay_url.clone()), ..Default::default() }).await.map_err(|e| e.message)?;
    server.attach_remote(link.clone());
    link.attach_server(&server);
    let addr = server.start().await?;
    link.resume().await;
    let local = LocalClient::connect(addr.port(), server.token()).await;

    let (quit_tx, mut quit_rx) = mpsc::unbounded_channel();
    let ctl = Arc::new(Ctl { relay: tokio::sync::Mutex::new(relay), proxy, link, local, last_pair: Mutex::new(None), log_path, db_path, mailer, github, ui_dir, ports, quit: quit_tx });
    let ctl_app = axum::Router::new().fallback(control).with_state(ctl.clone());
    let l = TcpListener::bind(format!("127.0.0.1:{}", ports.ctl)).await?;
    tokio::spawn(async move {
        let _ = axum::serve(l, ctl_app).await;
    });
    let web_app = axum::Router::new().fallback(app_server).with_state(ctl.clone());
    let l = TcpListener::bind(format!("127.0.0.1:{}", ports.app)).await?;
    tokio::spawn(async move {
        let _ = axum::serve(l, web_app).await;
    });

    println!("app     http://127.0.0.1:{}/", ports.app);
    println!("relay   {relay_url}   (recording proxy in front of the real relay on {relay_port})");
    println!("control http://127.0.0.1:{}/   (GET / lists the calls)", ports.ctl);
    println!("READY");
    tokio::select! {
        _ = quit_rx.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    ctl.link.shutdown().await;
    ctl.relay.lock().await.stop().await;
    Ok(())
}

mod anyhow_free {
    pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
}
