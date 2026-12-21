//! Optional "Sign in with GitHub" (OAuth Device Flow). Gives Polymind a user identity (login, name, avatar); nothing in
//! the local app depends on it.
//!
//! The client id is public (a device-flow app has no secret). The access token is stored in the secret store (OS
//! keychain, `github` / `token`); only the non-secret profile (login, name, avatar) is kept in the SQLite kv.
//! Scope is `read:user`: no repository access.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use pm_types::{SecretStore, Store};
use serde_json::{json, Value};
use tokio::task::JoinHandle;

/// Client id of the "Polymind" OAuth app (public by design).
pub const POLYMIND_CLIENT_ID: &str = "Ov23liReT98oBsaOzNT6";

const SECRET_PROVIDER: &str = "github";
const SECRET_LABEL: &str = "token";
const KV_PROFILE: &str = "github/profile";

#[derive(Clone, Debug)]
struct Pending {
    user_code: String,
    verification_uri: String,
    expires_at_ms: i64,
}

pub struct GithubLogin {
    client_id: String,
    /// `https://github.com` (the device-flow endpoints) and `https://api.github.com`; overridable for tests.
    web_base: String,
    api_base: String,
    secrets: Arc<dyn SecretStore>,
    store: Arc<dyn Store>,
    http: reqwest::Client,
    pending: Mutex<Option<Pending>>,
    last_error: Mutex<Option<String>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl GithubLogin {
    pub fn new(secrets: Arc<dyn SecretStore>, store: Arc<dyn Store>) -> Arc<Self> {
        Self::with_endpoints(POLYMIND_CLIENT_ID, "https://github.com", "https://api.github.com", secrets, store)
    }

    pub fn with_endpoints(client_id: &str, web_base: &str, api_base: &str, secrets: Arc<dyn SecretStore>, store: Arc<dyn Store>) -> Arc<Self> {
        Arc::new(Self {
            client_id: client_id.to_string(),
            web_base: web_base.trim_end_matches('/').to_string(),
            api_base: api_base.trim_end_matches('/').to_string(),
            secrets,
            store,
            http: reqwest::Client::builder().timeout(Duration::from_secs(20)).user_agent("Polymind").build().unwrap_or_default(),
            pending: Mutex::new(None),
            last_error: Mutex::new(None),
            task: Mutex::new(None),
        })
    }

    pub async fn status(&self) -> Value {
        let profile = self.store.kv_get(KV_PROFILE).await.ok().flatten();
        let signed_in = profile.is_some() && self.secrets.get(SECRET_PROVIDER, SECRET_LABEL).await.is_some();
        let pending = self.pending.lock().unwrap().clone().filter(|p| p.expires_at_ms > now_ms());
        json!({
            "signedIn": signed_in,
            "profile": if signed_in { profile.unwrap_or(Value::Null) } else { Value::Null },
            "pending": pending.map(|p| json!({ "userCode": p.user_code, "verificationUri": p.verification_uri, "expiresAt": p.expires_at_ms })),
            "error": self.last_error.lock().unwrap().clone(),
        })
    }

    /// Ask GitHub for a device code and poll for the user's approval in the background. `on_done` runs when the flow
    /// ends (signed in, denied, expired, failed).
    pub async fn start(self: &Arc<Self>, on_done: impl Fn() + Send + Sync + 'static) -> Result<Value, String> {
        self.cancel();
        *self.last_error.lock().unwrap() = None;
        let r: Value = self
            .http
            .post(format!("{}/login/device/code", self.web_base))
            .header("Accept", "application/json")
            .form(&[("client_id", self.client_id.as_str()), ("scope", "read:user")])
            .send()
            .await
            .map_err(|e| format!("GitHub is not reachable: {}", e.without_url()))?
            .json()
            .await
            .map_err(|e| format!("unexpected answer from GitHub: {}", e.without_url()))?;
        if let Some(err) = r["error"].as_str() {
            return Err(match err {
                "device_flow_disabled" => "Device Flow is not enabled for the Polymind OAuth app on GitHub".to_string(),
                other => format!("GitHub refused the request: {other}"),
            });
        }
        let (Some(device), Some(user_code), Some(uri)) = (r["device_code"].as_str(), r["user_code"].as_str(), r["verification_uri"].as_str()) else {
            return Err("unexpected answer from GitHub".into());
        };
        let interval = r["interval"].as_u64().unwrap_or(5).max(1);
        let expires_in = r["expires_in"].as_u64().unwrap_or(900);
        let pending = Pending { user_code: user_code.to_string(), verification_uri: uri.to_string(), expires_at_ms: now_ms() + (expires_in as i64) * 1000 };
        *self.pending.lock().unwrap() = Some(pending.clone());

        let me = self.clone();
        let device = device.to_string();
        let handle = tokio::spawn(async move {
            let outcome = me.poll(&device, interval, expires_in).await;
            *me.pending.lock().unwrap() = None;
            if let Err(e) = outcome {
                *me.last_error.lock().unwrap() = Some(e);
            }
            on_done();
        });
        *self.task.lock().unwrap() = Some(handle);
        Ok(json!({ "userCode": pending.user_code, "verificationUri": pending.verification_uri, "expiresAt": pending.expires_at_ms, "interval": interval }))
    }

    async fn poll(&self, device: &str, mut interval: u64, expires_in: u64) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(expires_in);
        loop {
            tokio::time::sleep(Duration::from_secs(interval)).await;
            if tokio::time::Instant::now() >= deadline {
                return Err("The code expired. Start again.".into());
            }
            let r: Value = match self
                .http
                .post(format!("{}/login/oauth/access_token", self.web_base))
                .header("Accept", "application/json")
                .form(&[("client_id", self.client_id.as_str()), ("device_code", device), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code")])
                .send()
                .await
            {
                Ok(resp) => match resp.json().await {
                    Ok(v) => v,
                    Err(_) => continue,
                },
                Err(_) => continue, // offline for a moment: keep trying until the code expires
            };
            match r["error"].as_str() {
                Some("authorization_pending") => continue,
                Some("slow_down") => {
                    interval = r["interval"].as_u64().unwrap_or(interval + 5);
                    continue;
                }
                Some("access_denied") => return Err("Sign-in was cancelled on GitHub.".into()),
                Some("expired_token") => return Err("The code expired. Start again.".into()),
                Some(other) => return Err(format!("GitHub refused the sign-in: {other}")),
                None => {}
            }
            let Some(token) = r["access_token"].as_str() else { return Err("unexpected answer from GitHub".into()) };
            let profile = self.fetch_profile(token).await?;
            self.secrets.set(SECRET_PROVIDER, SECRET_LABEL, token).await.map_err(|e| format!("the keychain refused the token: {e}"))?;
            self.store.kv_set(KV_PROFILE, &profile).await.map_err(|e| e.to_string())?;
            return Ok(());
        }
    }

    async fn fetch_profile(&self, token: &str) -> Result<Value, String> {
        let u: Value = self
            .http
            .get(format!("{}/user", self.api_base))
            .header("Accept", "application/vnd.github+json")
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| format!("GitHub is not reachable: {}", e.without_url()))?
            .json()
            .await
            .map_err(|e| format!("unexpected answer from GitHub: {}", e.without_url()))?;
        let Some(login) = u["login"].as_str() else { return Err("GitHub did not return a user".into()) };
        Ok(json!({ "login": login, "name": u["name"], "avatarUrl": u["avatar_url"], "profileUrl": u["html_url"] }))
    }

    /// Stop a running sign-in.
    pub fn cancel(&self) {
        if let Some(t) = self.task.lock().unwrap().take() {
            t.abort();
        }
        *self.pending.lock().unwrap() = None;
    }

    /// Forget the account: the token leaves the keychain, the profile leaves the store. (The token stays valid on
    /// GitHub until the user revokes the app there.)
    pub async fn logout(&self) {
        self.cancel();
        let _ = self.secrets.delete(SECRET_PROVIDER, SECRET_LABEL).await;
        let _ = self.store.kv_delete(KV_PROFILE).await;
        *self.last_error.lock().unwrap() = None;
    }
}
