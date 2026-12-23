#![allow(dead_code)]
//! Test harness: the real local `pm-relay` (fake GitHub, fake mailer), the real `UiServer` with a scripted provider, the
//! real `RemoteLink`, and a Rust test phone built on `pm-remote-proto`. Nothing here reaches the internet.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_relay::config::Config as RelayConfig;
use pm_relay::db::Db;
use pm_relay::github::{DeviceCode, GithubApi, GithubError, GithubProfile, TokenPoll};
use pm_relay::mailer::FakeMailer;
use pm_relay::AppState;
use pm_remote::{LinkOptions, RemoteLink};
use pm_remote_proto::auth::{AuthRole, DeviceSigningKey};
use pm_remote_proto::pairing::{b64url, PairingOffer};
use pm_remote_proto::{CloseReason, Frame, FrameType, Handshake, Pattern, Session, Sid, StaticKeypair};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{LinkState, RemoteControl, SignInMethod, SignInStart, SignInState, UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

pub const TERMS: &str = "test-1";
pub const FAKE_GH_TOKEN: &str = "gho_FAKEGITHUBACCESSTOKEN0123456789abcdef";
pub const FAKE_GH_DEVICE_CODE: &str = "fake-device-code-0123456789abcdef0123456789abcdef";
pub const FAKE_GH_USER_CODE: &str = "WDJB-MJHT";

// ---------------------------------------------------------------- relay

#[derive(Default)]
pub struct FakeGithubState {
    pub polls: VecDeque<TokenPoll>,
    pub profile: Option<GithubProfile>,
}

#[derive(Clone, Default)]
pub struct FakeGithub(pub Arc<Mutex<FakeGithubState>>);

#[async_trait]
impl GithubApi for FakeGithub {
    async fn start_device(&self, _client_id: &str) -> Result<DeviceCode, GithubError> {
        Ok(DeviceCode { device_code: FAKE_GH_DEVICE_CODE.into(), user_code: FAKE_GH_USER_CODE.into(), verification_uri: "https://github.com/login/device".into(), expires_in: 900, interval: 5 })
    }
    async fn poll_token(&self, _client_id: &str, _device_code: &str) -> Result<TokenPoll, GithubError> {
        Ok(self.0.lock().unwrap().polls.pop_front().unwrap_or(TokenPoll::Pending))
    }
    async fn profile(&self, _access_token: &str) -> Result<GithubProfile, GithubError> {
        self.0.lock().unwrap().profile.clone().ok_or(GithubError::Upstream)
    }
}

pub struct Relay {
    pub addr: SocketAddr,
    pub state: Arc<AppState>,
    pub mailer: FakeMailer,
    pub github: FakeGithub,
    pub db: Db,
    serve: Option<tokio::task::JoinHandle<()>>,
    pub http: reqwest::Client,
}

fn relay_config(terms: &str) -> RelayConfig {
    let mut c = RelayConfig::for_tests();
    c.terms_version = terms.to_string();
    c
}

impl Relay {
    pub async fn start() -> Relay {
        Self::start_terms(TERMS).await
    }

    pub async fn start_terms(terms: &str) -> Relay {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let db = Db::memory().unwrap();
        let mailer = FakeMailer::new();
        let github = FakeGithub::default();
        let (state, serve) = Self::spawn(listener, db.clone(), &mailer, &github, terms);
        Relay { addr, state, mailer, github, db, serve: Some(serve), http: reqwest::Client::new() }
    }

    fn spawn(listener: TcpListener, db: Db, mailer: &FakeMailer, github: &FakeGithub, terms: &str) -> (Arc<AppState>, tokio::task::JoinHandle<()>) {
        let m: Option<Arc<dyn pm_relay::mailer::Mailer>> = Some(Arc::new(mailer.clone()));
        let state = AppState::new(relay_config(terms), db, m, Arc::new(github.clone()));
        pm_relay::ws::spawn_sweeper(state.clone());
        let st = state.clone();
        let h = tokio::spawn(async move {
            let _ = pm_relay::app::serve(st, listener).await;
        });
        (state, h)
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Stops the relay (sockets close, port freed). Accounts and devices stay in the database.
    pub async fn stop(&mut self) {
        self.state.shutdown.cancel();
        if let Some(h) = self.serve.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), h).await;
        }
    }

    /// Starts a fresh relay process on the same port with the same database (and maybe new terms).
    pub async fn start_again(&mut self, terms: &str) {
        if self.serve.is_some() {
            self.stop().await;
        }
        let mut last = None;
        for _ in 0..50 {
            match TcpListener::bind(self.addr).await {
                Ok(l) => {
                    let (state, serve) = Self::spawn(l, self.db.clone(), &self.mailer, &self.github, terms);
                    self.state = state;
                    self.serve = Some(serve);
                    return;
                }
                Err(e) => {
                    last = Some(e);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
        panic!("could not rebind the relay port: {last:?}");
    }

    pub async fn restart(&mut self) {
        self.stop().await;
        self.start_again(TERMS).await;
    }

    pub async fn call(&self, method: reqwest::Method, path: &str, token: Option<&str>, body: Option<Value>) -> (u16, Value) {
        let mut r = self.http.request(method, format!("{}{}", self.url(), path));
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        if let Some(b) = body {
            r = r.json(&b);
        }
        let resp = r.send().await.unwrap();
        let s = resp.status().as_u16();
        (s, resp.json::<Value>().await.unwrap_or(Value::Null))
    }

    /// Email sign-in done by hand (the phone side). Returns the access token.
    pub async fn sign_in_email(&self, email: &str) -> String {
        let (s, v) = self.call(reqwest::Method::POST, "/v1/auth/email/start", None, Some(json!({ "email": email, "terms_version": TERMS }))).await;
        assert_eq!(s, 200, "{v}");
        let rid = v["request_id"].as_str().unwrap().to_string();
        let (code, _) = self.mailer.last_sign_in(email).expect("mail sent");
        let (s, v) = self.call(reqwest::Method::POST, "/v1/auth/email/verify", None, Some(json!({ "request_id": rid, "code": code }))).await;
        assert_eq!(s, 200, "{v}");
        let (s, v) = self.call(reqwest::Method::POST, "/v1/auth/email/poll", None, Some(json!({ "request_id": rid }))).await;
        assert_eq!(s, 200, "{v}");
        v["session"]["access_token"].as_str().unwrap().to_string()
    }

    pub async fn devices(&self, token: &str) -> Vec<Value> {
        let (s, v) = self.call(reqwest::Method::GET, "/v1/devices?include_revoked=true", Some(token), None).await;
        assert_eq!(s, 200, "{v}");
        v["devices"].as_array().unwrap().clone()
    }
}

// ---------------------------------------------------------------- scripted provider and tools (as in pm-ui-server's tests)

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
        let events: Vec<Result<StreamEvent, ProviderError>> = if req.tools.is_empty() {
            vec![Ok(StreamEvent::TextDelta { text: "Greeting".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        } else if after_tool {
            vec![Ok(StreamEvent::TextDelta { text: "Done.".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        } else if first_user.starts_with("danger") {
            vec![
                Ok(StreamEvent::ToolCallStart { id: "call-1".into(), name: "fake_danger".into() }),
                Ok(StreamEvent::ToolCallEnd { id: "call-1".into(), name: "fake_danger".into(), arguments: json!({ "path": "a.txt" }) }),
                Ok(StreamEvent::Done { stop_reason: StopReason::ToolUse }),
            ]
        } else {
            vec![Ok(StreamEvent::TextDelta { text: "Greeting".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })]
        };
        Ok(Box::pin(futures::stream::iter(events)))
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
        ToolSpec { name: self.name.into(), description: "test tool".into(), input_schema: json!({ "type": "object" }) }
    }
    fn risk(&self, _input: &Value, _cwd: &Path) -> RiskLevel {
        self.risk
    }
    async fn call(&self, _input: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput { content: format!("{} ok", self.name), ..Default::default() }
    }
}

// ---------------------------------------------------------------- the desktop under test

pub struct Desktop {
    pub server: Arc<UiServer>,
    pub link: Arc<RemoteLink>,
    pub store: Arc<SqliteStore>,
    pub secrets: Arc<MemorySecrets>,
    pub gate: Arc<UiPermissionGate>,
    pub port: u16,
    pub token: String,
    pub dir: tempfile::TempDir,
    pub opts: LinkOptions,
}

pub fn fast_opts() -> LinkOptions {
    LinkOptions {
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(400),
        stable_after: Duration::from_millis(300),
        default_device_name: Some("Office PC".into()),
        ..Default::default()
    }
}

impl Desktop {
    pub async fn new(relay_url: &str) -> Desktop {
        Self::with(relay_url, fast_opts()).await
    }

    pub async fn with(relay_url: &str, opts: LinkOptions) -> Desktop {
        let store = SqliteStore::open_in_memory().unwrap();
        Self::with_store(relay_url, opts, store, Arc::new(MemorySecrets::new())).await
    }

    /// Same store and keychain as an earlier desktop (an app restart).
    pub async fn with_store(relay_url: &str, opts: LinkOptions, store: Arc<SqliteStore>, secrets: Arc<MemorySecrets>) -> Desktop {
        let dyn_store: Arc<dyn Store> = store.clone();
        let hub = UiEventHub::new();
        let gate = Arc::new(UiPermissionGate::new());
        let router = Router::new(dyn_store.clone(), Arc::new(MemorySecrets::new()), Arc::new(FakeFactory), Router::builtin_catalog()).await.unwrap();
        let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![
            Arc::new(FakeTool { name: "fake_echo", risk: RiskLevel::ReadOnly }),
            Arc::new(FakeTool { name: "fake_danger", risk: RiskLevel::Dangerous }),
        ]));
        let cfg = EngineConfig { default_target: RouteTarget::Model { model: "ovh/gpt-oss-120b".parse().unwrap(), fallbacks: vec![] }, checkpoints_enabled: false, ..Default::default() };
        let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: dyn_store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
        let mcp = pm_mcp::McpManager::new(dyn_store.clone(), hub.event_sink()).await;
        let dir = tempfile::tempdir().unwrap();
        let deps = UiDeps { engine, router, store: dyn_store, mcp, gateway: None, tools: Some(tools), gate: gate.clone(), hub, extras: Default::default() };
        let server = Arc::new(UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, data_dir: Some(dir.path().to_path_buf()), ..Default::default() }));
        let link = RemoteLink::start_with(store.clone(), secrets.clone(), opts.clone()).await;
        // a loopback relay is configured through the settings API, like the Access page would
        if link.settings_snapshot().relay_url != relay_url {
            link.update_settings(pm_ui_server::RemoteSettingsPatch { relay_url: Some(relay_url.to_string()), ..Default::default() }).await.unwrap();
        }
        server.attach_remote(link.clone());
        link.attach_server(&server);
        let addr = server.start().await.unwrap();
        link.resume().await;
        Desktop { token: server.token().to_string(), port: addr.port(), server, link, store, secrets, gate, dir, opts }
    }

    /// Email sign-in through the link (accepting the terms), as the Access page does.
    pub async fn sign_in(&self, relay: &Relay, email: &str) {
        let p = self.link.sign_in_start(SignInStart { method: SignInMethod::Email, email: Some(email.into()), accept_terms: true }).await.unwrap();
        let (code, _) = relay.mailer.last_sign_in(email).expect("sign-in mail");
        self.link.sign_in_verify(&p.request_id, &code).await.unwrap();
        for _ in 0..50 {
            let r = self.link.sign_in_poll(&p.request_id).await.unwrap();
            if r.status == SignInState::Approved {
                return;
            }
            assert_eq!(r.status, SignInState::Pending);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("sign-in did not finish");
    }

    pub async fn enable(&self) {
        self.link.update_settings(pm_ui_server::RemoteSettingsPatch { enabled: Some(true), ..Default::default() }).await.unwrap();
        self.wait_link(LinkState::Connected).await;
    }

    pub async fn wait_link(&self, want: LinkState) {
        wait_until(Duration::from_secs(10), || async { self.link.status().await.link == want }).await;
    }

    pub async fn local(&self) -> Local {
        Local::open(self.port, &self.token).await
    }
}

pub async fn wait_until<F, Fut>(timeout: Duration, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let end = tokio::time::Instant::now() + timeout;
    loop {
        if f().await {
            return;
        }
        assert!(tokio::time::Instant::now() < end, "condition not met in time");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

// ---------------------------------------------------------------- local (loopback) gateway client

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub struct Local {
    ws: Ws,
    pub events: VecDeque<Value>,
    next_id: u64,
}

impl Local {
    pub async fn open(port: u16, token: &str) -> Local {
        let mut req = format!("ws://127.0.0.1:{port}/").into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{port}").parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Local { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": token } })).await;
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

    pub async fn request_raw(&mut self, method: &str, params: Value) -> Value {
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

    pub async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    pub async fn next_event_where(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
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

// ---------------------------------------------------------------- the test phone

pub struct Phone {
    pub signing: DeviceSigningKey,
    pub noise: StaticKeypair,
    pub id: String,
    pub access: String,
    pub addr: SocketAddr,
    pub name: String,
}

pub type PhoneWs = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    Closed(CloseReason),
    Socket,
}

/// An open tunnel session on the phone side.
pub struct Conn {
    pub ws: PhoneWs,
    pub sid: Sid,
    pub session: Session,
    pub events: VecDeque<Value>,
    next_id: u64,
    pub sas: Option<u32>,
}

impl Phone {
    /// Signs in at the relay (same account as the desktop) and enrolls this phone's keys.
    pub async fn new(relay: &Relay, email: &str, name: &str) -> Phone {
        Self::new_via(relay, relay.addr, email, name).await
    }

    /// `addr` is where the phone dials (a recording proxy in one test).
    pub async fn new_via(relay: &Relay, addr: SocketAddr, email: &str, name: &str) -> Phone {
        let access = relay.sign_in_email(email).await;
        let signing = DeviceSigningKey::generate().unwrap();
        let noise = StaticKeypair::generate().unwrap();
        let (s, v) = relay
            .call(reqwest::Method::POST, "/v1/devices", Some(&access), Some(json!({ "kind": "phone", "name": name, "ed25519_pub": b64url(&signing.public_bytes()), "x25519_pub": noise.public_b64url() })))
            .await;
        assert_eq!(s, 200, "{v}");
        Phone { signing, noise, id: v["device"]["id"].as_str().unwrap().to_string(), access, addr, name: name.into() }
    }

    pub async fn login(&self) -> PhoneWs {
        self.try_login().await.expect("login")
    }

    /// `None` when the relay refuses the socket (revoked device, ...).
    pub async fn try_login(&self) -> Option<PhoneWs> {
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/ws?role=phone", self.addr)).await.ok()?;
        let hello = recv_frame(&mut ws).await?;
        assert_eq!(hello.ty, FrameType::Hello);
        let sig = self.signing.sign_hello(AuthRole::Phone, &hello.payload).unwrap();
        let mut p = hex::decode(&self.id).unwrap();
        p.extend_from_slice(&sig);
        send_frame(&mut ws, Frame::new(FrameType::Auth, Sid::ZERO, p)).await;
        let ack = recv_frame(&mut ws).await?;
        assert_eq!((ack.ty, ack.payload), (FrameType::Auth, vec![1]));
        Some(ws)
    }

    /// Pairing from a QR link: XXpsk3, desktop key pinned from the link. Returns the open session (the desktop is now
    /// waiting for its user).
    pub async fn pair_qr(&self, url: &str) -> Conn {
        let (_host, offer) = PairingOffer::parse_url(url).unwrap();
        let mut ws = self.login().await;
        let sid = Sid::random().unwrap();
        let mut hs = Handshake::initiator(Pattern::XXpsk3, &self.noise, Some(&offer.desktop_static_pub), Some(&offer.psk)).unwrap();
        let m1 = hs.write_message(b"").unwrap();
        let mut p = vec![1u8];
        p.extend_from_slice(&offer.pair_id);
        p.extend_from_slice(&m1);
        send_frame(&mut ws, Frame::new(FrameType::Open, sid, p)).await;
        let accept = recv_frame(&mut ws).await.expect("accept");
        assert_eq!(accept.ty, FrameType::Accept);
        hs.read_message(&accept.payload).unwrap();
        let m3 = hs.write_message(b"").unwrap();
        send_frame(&mut ws, Frame::new(FrameType::Data, sid, m3)).await;
        let sas = hs.comparison_number().ok();
        Conn { ws, sid, session: hs.into_session().unwrap(), events: VecDeque::new(), next_id: 0, sas }
    }

    /// Pairing with a short code: relay lookup, then plain XX; the comparison number is in `Conn::sas`.
    pub async fn pair_short_code(&self, relay: &Relay, code: &str) -> Conn {
        let (s, v) = relay.call(reqwest::Method::POST, "/v1/offers/lookup", Some(&self.access), Some(json!({ "short_code": code }))).await;
        assert_eq!(s, 200, "{v}");
        let pair: [u8; 16] = hex::decode(v["pair_id"].as_str().unwrap()).unwrap().try_into().unwrap();
        let mut ws = self.login().await;
        let sid = Sid::random().unwrap();
        let mut hs = Handshake::initiator(Pattern::XX, &self.noise, None, None).unwrap();
        let m1 = hs.write_message(b"").unwrap();
        let mut p = vec![1u8];
        p.extend_from_slice(&pair);
        p.extend_from_slice(&m1);
        send_frame(&mut ws, Frame::new(FrameType::Open, sid, p)).await;
        let accept = recv_frame(&mut ws).await.expect("accept");
        hs.read_message(&accept.payload).unwrap();
        let m3 = hs.write_message(b"").unwrap();
        send_frame(&mut ws, Frame::new(FrameType::Data, sid, m3)).await;
        let sas = hs.comparison_number().ok();
        Conn { ws, sid, session: hs.into_session().unwrap(), events: VecDeque::new(), next_id: 0, sas }
    }

    /// OPEN with a QR link that may be stale: returns what the relay or desktop answered.
    pub async fn try_open_pair(&self, url: &str) -> Result<Frame, Ended> {
        let (_h, offer) = PairingOffer::parse_url(url).unwrap();
        let mut ws = self.login().await;
        let sid = Sid::random().unwrap();
        let mut hs = Handshake::initiator(Pattern::XXpsk3, &self.noise, Some(&offer.desktop_static_pub), Some(&offer.psk)).unwrap();
        let m1 = hs.write_message(b"").unwrap();
        let mut p = vec![1u8];
        p.extend_from_slice(&offer.pair_id);
        p.extend_from_slice(&m1);
        send_frame(&mut ws, Frame::new(FrameType::Open, sid, p)).await;
        match recv_frame(&mut ws).await {
            Some(f) if f.ty == FrameType::Close => Err(Ended::Closed(f.close_reason().unwrap())),
            Some(f) => Ok(f),
            None => Err(Ended::Socket),
        }
    }

    /// Reconnect to a paired desktop (Noise IK). `Err` when the desktop or relay refuses.
    pub async fn connect(&self, desktop_id: &str, desktop_pub: &[u8; 32]) -> Result<Conn, Ended> {
        let Some(mut ws) = self.try_login().await else { return Err(Ended::Socket) };
        let sid = Sid::random().unwrap();
        let mut hs = Handshake::initiator(Pattern::IK, &self.noise, Some(desktop_pub), None).unwrap();
        let m1 = hs.write_message(b"").unwrap();
        let mut p = vec![0u8];
        p.extend_from_slice(&hex::decode(desktop_id).unwrap());
        p.extend_from_slice(&m1);
        send_frame(&mut ws, Frame::new(FrameType::Open, sid, p)).await;
        match recv_frame(&mut ws).await {
            Some(f) if f.ty == FrameType::Accept => {
                hs.read_message(&f.payload).unwrap();
                Ok(Conn { ws, sid, session: hs.into_session().unwrap(), events: VecDeque::new(), next_id: 0, sas: None })
            }
            Some(f) if f.ty == FrameType::Close => Err(Ended::Closed(f.close_reason().unwrap())),
            _ => Err(Ended::Socket),
        }
    }

    /// `connect` plus the gateway handshake; returns the hello-ok payload.
    pub async fn open_gateway(&self, desktop_id: &str, desktop_pub: &[u8; 32]) -> (Conn, Value) {
        let mut c = self.connect(desktop_id, desktop_pub).await.expect("session");
        let ch = c.recv_json().await.expect("challenge");
        assert_eq!(ch["event"], "connect.challenge");
        let hello = c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "phone", "version": "0", "platform": "ios", "mode": "webchat" }, "role": "operator", "auth": { "token": "ignored" } })).await;
        (c, hello)
    }
}

pub async fn recv_frame(ws: &mut PhoneWs) -> Option<Frame> {
    loop {
        match tokio::time::timeout(Duration::from_secs(15), ws.next()).await {
            Err(_) => panic!("timed out waiting for a relay frame"),
            Ok(None) | Ok(Some(Err(_))) => return None,
            Ok(Some(Ok(WsMsg::Binary(b)))) => return Some(Frame::decode(&b).expect("valid frame")),
            Ok(Some(Ok(WsMsg::Close(_)))) => return None,
            Ok(Some(Ok(_))) => continue,
        }
    }
}

pub async fn send_frame(ws: &mut PhoneWs, f: Frame) {
    ws.send(WsMsg::Binary(f.encode().unwrap().into())).await.unwrap();
}

impl Conn {
    pub async fn send_text(&mut self, text: &str) {
        for ct in self.session.seal(text.as_bytes()).unwrap() {
            send_frame(&mut self.ws, Frame::new(FrameType::Data, self.sid, ct)).await;
        }
    }

    /// Next whole message, or why the session ended.
    pub async fn recv_text(&mut self) -> Result<String, Ended> {
        loop {
            let Some(f) = recv_frame(&mut self.ws).await else { return Err(Ended::Socket) };
            match f.ty {
                FrameType::Data => {
                    if let Some(m) = self.session.open(&f.payload).expect("valid ciphertext") {
                        return Ok(String::from_utf8(m).unwrap());
                    }
                }
                FrameType::Close => return Err(Ended::Closed(f.close_reason().unwrap())),
                FrameType::Ping => send_frame(&mut self.ws, Frame::new(FrameType::Pong, Sid::ZERO, f.payload)).await,
                _ => {}
            }
        }
    }

    pub async fn recv_json(&mut self) -> Result<Value, Ended> {
        self.recv_text().await.map(|t| serde_json::from_str(&t).unwrap())
    }

    pub async fn request_raw(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("p{}", self.next_id);
        self.send_text(&json!({ "type": "req", "id": id, "method": method, "params": params }).to_string()).await;
        loop {
            let f = self.recv_json().await.expect("session ended while waiting for an answer");
            if f["type"] == "res" && f["id"] == id.as_str() {
                return f;
            }
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    pub async fn next_event_where(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        loop {
            if let Some(pos) = self.events.iter().position(&pred) {
                return self.events.remove(pos).unwrap();
            }
            let f = self.recv_json().await.expect("session ended while waiting for an event");
            if f["type"] == "event" {
                if pred(&f) {
                    return f;
                }
                self.events.push_back(f);
            }
        }
    }

    /// Waits for the end of the session (CLOSE frame or socket end).
    pub async fn wait_end(&mut self) -> Ended {
        loop {
            match self.recv_text().await {
                Ok(_) => continue,
                Err(e) => return e,
            }
        }
    }
}

// ---------------------------------------------------------------- recording TCP proxy

/// Forwards everything to `target` and records every byte in both directions (for "the relay sees no plaintext").
pub struct Proxy {
    pub addr: SocketAddr,
    pub seen: Arc<Mutex<Vec<u8>>>,
    pub accepted: Arc<std::sync::atomic::AtomicUsize>,
}

impl Proxy {
    pub async fn start(target: SocketAddr) -> Proxy {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (s2, a2) = (seen.clone(), accepted.clone());
        tokio::spawn(async move {
            loop {
                let Ok((client, _)) = l.accept().await else { return };
                a2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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
                            s3.lock().unwrap().extend_from_slice(&buf[..n]);
                        }
                    });
                    let mut buf = vec![0u8; 16384];
                    while let Ok(n) = sr.read(&mut buf).await {
                        if n == 0 || cw.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                        s4.lock().unwrap().extend_from_slice(&buf[..n]);
                    }
                    up.abort();
                });
            }
        });
        Proxy { addr, seen, accepted }
    }

    pub fn contains(&self, needle: &[u8]) -> bool {
        let g = self.seen.lock().unwrap();
        g.windows(needle.len()).any(|w| w == needle)
    }
}

// ---------------------------------------------------------------- proxy that can fail phone removals

/// Forwards everything to `target`, except that while `block_device_delete` is set an HTTP request that starts with
/// `DELETE /v1/devices/` drops its connection (the desktop's relay call fails, its link socket stays up).
pub struct DeleteBlocker {
    pub addr: SocketAddr,
    pub block_device_delete: Arc<std::sync::atomic::AtomicBool>,
    pub blocked: Arc<std::sync::atomic::AtomicUsize>,
}

impl DeleteBlocker {
    pub async fn start(target: SocketAddr) -> DeleteBlocker {
        use std::sync::atomic::Ordering::SeqCst;
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let block = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let blocked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (b2, n2) = (block.clone(), blocked.clone());
        tokio::spawn(async move {
            loop {
                let Ok((client, _)) = l.accept().await else { return };
                let (b3, n3) = (b2.clone(), n2.clone());
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let Ok(server) = tokio::net::TcpStream::connect(target).await else { return };
                    let (mut cr, mut cw) = client.into_split();
                    let (mut sr, mut sw) = server.into_split();
                    let up = tokio::spawn(async move {
                        let mut buf = vec![0u8; 16384];
                        while let Ok(n) = cr.read(&mut buf).await {
                            if n == 0 {
                                break;
                            }
                            if b3.load(SeqCst) && buf[..n].starts_with(b"DELETE /v1/devices/") {
                                n3.fetch_add(1, SeqCst);
                                break;
                            }
                            if sw.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    });
                    let mut buf = vec![0u8; 16384];
                    loop {
                        tokio::select! {
                            r = sr.read(&mut buf) => match r {
                                Ok(n) if n > 0 && cw.write_all(&buf[..n]).await.is_ok() => {}
                                _ => break,
                            },
                            _ = tokio::time::sleep(Duration::from_millis(50)), if up.is_finished() => break,
                        }
                    }
                    up.abort();
                });
            }
        });
        DeleteBlocker { addr, block_device_delete: block, blocked }
    }
}

pub fn text_of(v: &Value) -> String {
    v.to_string()
}
