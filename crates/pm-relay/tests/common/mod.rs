#![allow(dead_code)]
//! Shared test harness: real server on an ephemeral port, fake GitHub, fake mailer.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ed25519_dalek::SigningKey;
use futures::{SinkExt, StreamExt};
use pm_relay::config::Config;
use pm_relay::db::Db;
use pm_relay::github::{DeviceCode, GithubApi, GithubError, GithubProfile, TokenPoll};
use pm_relay::mailer::FakeMailer;
use pm_relay::util::{b64, rand_bytes};
use pm_remote_proto::auth::{AuthRole, DeviceSigningKey};
use pm_relay::{app, AppState};
use pm_remote_proto::{Frame, FrameType, Sid};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

pub const TERMS: &str = "test-1";

#[derive(Default)]
pub struct FakeGithubState {
    pub polls: VecDeque<TokenPoll>,
    pub profile: Option<GithubProfile>,
    pub start_calls: usize,
    pub poll_calls: usize,
    pub profile_calls: usize,
    pub fail_start: bool,
}

#[derive(Clone, Default)]
pub struct FakeGithub(pub Arc<Mutex<FakeGithubState>>);

pub const FAKE_GH_TOKEN: &str = "gho_FAKEGITHUBACCESSTOKEN0123456789abcdef";
pub const FAKE_GH_DEVICE_CODE: &str = "fake-device-code-0123456789abcdef0123456789abcdef";
pub const FAKE_GH_USER_CODE: &str = "WDJB-MJHT";

#[async_trait]
impl GithubApi for FakeGithub {
    async fn start_device(&self, client_id: &str) -> Result<DeviceCode, GithubError> {
        let mut s = self.0.lock().unwrap();
        s.start_calls += 1;
        assert_eq!(client_id, "test-client-id");
        if s.fail_start {
            return Err(GithubError::Upstream);
        }
        Ok(DeviceCode {
            device_code: FAKE_GH_DEVICE_CODE.into(),
            user_code: FAKE_GH_USER_CODE.into(),
            verification_uri: "https://github.com/login/device".into(),
            expires_in: 900,
            interval: 5,
        })
    }

    async fn poll_token(&self, _client_id: &str, device_code: &str) -> Result<TokenPoll, GithubError> {
        let mut s = self.0.lock().unwrap();
        s.poll_calls += 1;
        assert_eq!(device_code, FAKE_GH_DEVICE_CODE);
        Ok(s.polls.pop_front().unwrap_or(TokenPoll::Pending))
    }

    async fn profile(&self, access_token: &str) -> Result<GithubProfile, GithubError> {
        let mut s = self.0.lock().unwrap();
        s.profile_calls += 1;
        assert_eq!(access_token, FAKE_GH_TOKEN);
        s.profile.clone().ok_or(GithubError::Upstream)
    }
}

pub struct Harness {
    pub base: String,
    pub addr: SocketAddr,
    pub state: Arc<AppState>,
    pub mailer: FakeMailer,
    pub github: FakeGithub,
    pub http: reqwest::Client,
}

pub fn test_config() -> Config {
    let mut c = Config::for_tests();
    c.terms_version = TERMS.into();
    c
}

impl Harness {
    pub async fn start() -> Harness {
        Self::start_with(test_config(), Db::memory().unwrap(), true).await
    }

    pub async fn start_cfg(f: impl FnOnce(&mut Config)) -> Harness {
        let mut c = test_config();
        f(&mut c);
        Self::start_with(c, Db::memory().unwrap(), true).await
    }

    pub async fn start_with(cfg: Config, db: Db, with_mailer: bool) -> Harness {
        let mailer = FakeMailer::new();
        let github = FakeGithub::default();
        let m: Option<Arc<dyn pm_relay::mailer::Mailer>> = if with_mailer { Some(Arc::new(mailer.clone())) } else { None };
        let state = AppState::new(cfg, db, m, Arc::new(github.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        pm_relay::ws::spawn_sweeper(state.clone());
        let st = state.clone();
        tokio::spawn(async move {
            let _ = app::serve(st, listener).await;
        });
        Harness { base: format!("http://{addr}"), addr, state, mailer, github, http: reqwest::Client::new() }
    }

    pub async fn post(&self, path: &str, token: Option<&str>, body: Value) -> (u16, Value) {
        self.post_from(path, token, body, None).await
    }

    pub async fn post_from(&self, path: &str, token: Option<&str>, body: Value, ip: Option<&str>) -> (u16, Value) {
        let mut r = self.http.post(format!("{}{}", self.base, path)).json(&body);
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        if let Some(ip) = ip {
            r = r.header("CF-Connecting-IP", ip);
        }
        let resp = r.send().await.unwrap();
        let status = resp.status().as_u16();
        let v = resp.json::<Value>().await.unwrap_or(Value::Null);
        (status, v)
    }

    pub async fn get(&self, path: &str, token: Option<&str>) -> (u16, Value) {
        let mut r = self.http.get(format!("{}{}", self.base, path));
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        let resp = r.send().await.unwrap();
        let status = resp.status().as_u16();
        (status, resp.json::<Value>().await.unwrap_or(Value::Null))
    }

    pub async fn delete(&self, path: &str, token: Option<&str>) -> (u16, Value) {
        let mut r = self.http.delete(format!("{}{}", self.base, path));
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        let resp = r.send().await.unwrap();
        let status = resp.status().as_u16();
        (status, resp.json::<Value>().await.unwrap_or(Value::Null))
    }

    /// Full email sign-in; returns the access token. `ip` simulates the client address.
    pub async fn sign_in_email(&self, email: &str) -> Session {
        self.sign_in_email_from(email, None).await
    }

    pub async fn sign_in_email_from(&self, email: &str, ip: Option<&str>) -> Session {
        let (s, v) = self.post_from("/v1/auth/email/start", None, json!({"email": email, "terms_version": TERMS}), ip).await;
        assert_eq!(s, 200, "{v}");
        let rid = v["request_id"].as_str().unwrap().to_string();
        let (code, _link) = self.mailer.last_sign_in(email).expect("mail was sent");
        let (s, v) = self.post_from("/v1/auth/email/verify", None, json!({"request_id": rid, "code": code}), ip).await;
        assert_eq!(s, 200, "{v}");
        let (s, v) = self.post("/v1/auth/email/poll", None, json!({"request_id": rid})).await;
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["status"], "approved");
        Session::from(&v["session"])
    }
}

#[derive(Clone, Debug)]
pub struct Session {
    pub account_id: String,
    pub access: String,
    pub refresh: String,
}

impl Session {
    pub fn from(v: &Value) -> Session {
        Session {
            account_id: v["account_id"].as_str().unwrap().to_string(),
            access: v["access_token"].as_str().unwrap().to_string(),
            refresh: v["refresh_token"].as_str().unwrap().to_string(),
        }
    }
}

pub struct TestDevice {
    pub id: String,
    pub key: SigningKey,
    pub kind: &'static str,
}

impl TestDevice {
    pub async fn enroll(h: &Harness, token: &str, kind: &'static str, name: &str) -> TestDevice {
        let key = SigningKey::from_bytes(&rand_bytes::<32>());
        let (s, v) = h
            .post(
                "/v1/devices",
                Some(token),
                json!({"kind": kind, "name": name, "ed25519_pub": b64(key.verifying_key().as_bytes()), "x25519_pub": b64(&rand_bytes::<32>())}),
            )
            .await;
        assert_eq!(s, 200, "{v}");
        TestDevice { id: v["device"]["id"].as_str().unwrap().to_string(), key, kind }
    }

    pub fn id_bytes(&self) -> [u8; 16] {
        hex::decode(&self.id).unwrap().try_into().unwrap()
    }
}

pub type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub async fn ws_raw(h: &Harness, role: &str) -> Ws {
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/ws?role={role}", h.addr)).await.unwrap();
    ws
}

pub async fn recv_frame(ws: &mut Ws) -> Result<Frame, Option<(u16, String)>> {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), ws.next()).await {
            Err(_) => panic!("timed out waiting for a frame"),
            Ok(None) => return Err(None),
            Ok(Some(Err(_))) => return Err(None),
            Ok(Some(Ok(Message::Binary(b)))) => return Ok(Frame::decode(&b).expect("relay sent a valid frame")),
            Ok(Some(Ok(Message::Close(c)))) => return Err(c.map(|c| (u16::from(c.code), c.reason.to_string()))),
            Ok(Some(Ok(_))) => continue,
        }
    }
}

pub async fn send_frame(ws: &mut Ws, f: Frame) {
    ws.send(Message::Binary(f.encode().unwrap().into())).await.unwrap();
}

pub fn sign_auth(dev: &TestDevice, nonce: &[u8]) -> Vec<u8> {
    let role = if dev.kind == "desktop" { AuthRole::Desktop } else { AuthRole::Phone };
    let sig = DeviceSigningKey::from_seed(&dev.key.to_bytes()).sign_hello(role, nonce).unwrap();
    let mut p = dev.id_bytes().to_vec();
    p.extend_from_slice(&sig);
    p
}

/// Connect, answer HELLO, send AUTH. Returns the socket after the AUTH echo, or the close info.
pub async fn ws_login(h: &Harness, dev: &TestDevice) -> Result<Ws, Option<(u16, String)>> {
    let mut ws = ws_raw(h, dev.kind).await;
    let hello = recv_frame(&mut ws).await?;
    assert_eq!(hello.ty, FrameType::Hello);
    assert_eq!(hello.payload.len(), 32);
    send_frame(&mut ws, Frame::new(FrameType::Auth, Sid::ZERO, sign_auth(dev, &hello.payload))).await;
    let f = recv_frame(&mut ws).await?;
    assert_eq!(f.ty, FrameType::Auth);
    assert_eq!(f.payload, vec![1]);
    Ok(ws)
}

pub fn open_payload(kind: u8, target: [u8; 16], noise: &[u8]) -> Vec<u8> {
    let mut p = vec![kind];
    p.extend_from_slice(&target);
    p.extend_from_slice(noise);
    p
}

pub fn pair_id_bytes(hex_id: &str) -> [u8; 16] {
    hex::decode(hex_id).unwrap().try_into().unwrap()
}

/// Account with one desktop and one phone enrolled.
pub struct Setup {
    pub session: Session,
    pub desktop: TestDevice,
    pub phone: TestDevice,
}

pub async fn setup_pair(h: &Harness, email: &str) -> Setup {
    let session = h.sign_in_email(email).await;
    let desktop = TestDevice::enroll(h, &session.access, "desktop", "Office PC").await;
    let phone = TestDevice::enroll(h, &session.access, "phone", "Phone").await;
    Setup { session, desktop, phone }
}
