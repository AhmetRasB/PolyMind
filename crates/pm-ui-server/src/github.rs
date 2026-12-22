//! Optional "Sign in with GitHub" (OAuth Device Flow). Gives Polymind a user identity (login, name, avatar); nothing in
//! the local app depends on it.
//!
//! The client id is public (a device-flow app has no secret). The access token is stored in the secret store (OS
//! keychain, `github` / `token`); only the non-secret profile (login, name, avatar) is kept in the SQLite kv.
//! Scope is `read:user`: no repository access.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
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
    /// Bumped by every `start` and `cancel`: a poll task that ended after a newer flow began must not clear that
    /// flow's code or report its own outcome.
    flow: AtomicU64,
}

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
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
            flow: AtomicU64::new(0),
        })
    }

    pub async fn status(&self) -> Value {
        let profile = self.store.kv_get(KV_PROFILE).await.ok().flatten();
        let signed_in = profile.is_some() && self.secrets.get(SECRET_PROVIDER, SECRET_LABEL).await.is_some();
        let pending = lk(&self.pending).clone().filter(|p| p.expires_at_ms > now_ms());
        json!({
            "signedIn": signed_in,
            "profile": if signed_in { profile.unwrap_or(Value::Null) } else { Value::Null },
            "pending": pending.map(|p| json!({ "userCode": p.user_code, "verificationUri": p.verification_uri, "expiresAt": p.expires_at_ms })),
            "error": lk(&self.last_error).clone(),
        })
    }

    /// Ask GitHub for a device code and poll for the user's approval in the background. `on_done` runs when the flow
    /// ends (signed in, denied, expired, failed).
    pub async fn start(self: &Arc<Self>, on_done: impl Fn() + Send + Sync + 'static) -> Result<Value, String> {
        self.cancel();
        let flow = self.flow.fetch_add(1, Ordering::SeqCst) + 1;
        *lk(&self.last_error) = None;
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
        let interval = r["interval"].as_u64().unwrap_or(5).clamp(1, 60);
        let expires_in = r["expires_in"].as_u64().unwrap_or(900);
        // a newer `start` (or a `cancel`) ran while this one waited for GitHub: that one wins
        if self.flow.load(Ordering::SeqCst) != flow {
            return Err("A newer sign-in was started.".into());
        }
        let expires_in = expires_in.min(24 * 3600);
        let pending = Pending { user_code: user_code.to_string(), verification_uri: uri.to_string(), expires_at_ms: now_ms() + (expires_in as i64) * 1000 };
        *lk(&self.pending) = Some(pending.clone());

        let me = self.clone();
        let device = device.to_string();
        let handle = tokio::spawn(async move {
            let outcome = me.poll(&device, interval, expires_in).await;
            if me.flow.load(Ordering::SeqCst) != flow {
                return;
            }
            *lk(&me.pending) = None;
            if let Err(e) = outcome {
                *lk(&me.last_error) = Some(e);
            }
            on_done();
        });
        if let Some(old) = lk(&self.task).replace(handle) {
            old.abort();
        }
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
                    interval = r["interval"].as_u64().unwrap_or(interval + 5).clamp(1, 60);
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
        self.flow.fetch_add(1, Ordering::SeqCst);
        if let Some(t) = lk(&self.task).take() {
            t.abort();
        }
        *lk(&self.pending) = None;
    }

    /// Forget the account: the token leaves the keychain, the profile leaves the store. (The token stays valid on
    /// GitHub until the user revokes the app there.)
    pub async fn logout(&self) {
        self.cancel();
        let _ = self.secrets.delete(SECRET_PROVIDER, SECRET_LABEL).await;
        let _ = self.store.kv_delete(KV_PROFILE).await;
        *lk(&self.last_error) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::post;
    use axum::{Json, Router};

    /// GitHub stand-in: a device code per request (after a short delay, so two starts overlap) and "still pending".
    async fn fake_github() -> String {
        let n = Arc::new(AtomicU64::new(0));
        let app = Router::new()
            .route(
                "/login/device/code",
                post(move || {
                    let n = n.clone();
                    async move {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        let i = n.fetch_add(1, Ordering::SeqCst);
                        Json(json!({ "device_code": format!("dev{i}"), "user_code": format!("CODE-{i}"), "verification_uri": "https://example.invalid/device", "expires_in": u64::MAX, "interval": 1 }))
                    }
                }),
            )
            .route("/login/oauth/access_token", post(|| async { Json(json!({ "error": "authorization_pending" })) }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn overlapping_starts_leave_one_flow() {
        let base = fake_github().await;
        let store = pm_store::SqliteStore::open_in_memory().unwrap();
        let gh = GithubLogin::with_endpoints("test", &base, &base, Arc::new(pm_router::MemorySecrets::new()), store);
        let (a, b) = tokio::join!(gh.start(|| {}), gh.start(|| {}));
        assert_eq!(a.is_ok() as u8 + b.is_ok() as u8, 1, "{a:?} {b:?}");
        let winner = a.or(b).unwrap();
        // a huge `expires_in` from the server is capped instead of overflowing the deadline
        assert!(winner["expiresAt"].as_i64().unwrap() <= now_ms() + 24 * 3600 * 1000);
        let st = gh.status().await;
        assert_eq!(st["pending"]["userCode"], winner["userCode"], "{st}");
        assert!(st["error"].is_null());
        gh.cancel();
        assert!(gh.status().await["pending"].is_null());
        assert!(lk(&gh.task).is_none());
    }
}
