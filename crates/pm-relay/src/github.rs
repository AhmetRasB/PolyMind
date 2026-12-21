//! GitHub OAuth device flow (public client id only, no client secret). The endpoints are behind a
//! trait so tests use a fake and never reach github.com.
//!
//! Scopes requested: `read:user user:email`. The access token lives only inside one call chain and
//! is dropped as soon as the profile is read.

use async_trait::async_trait;
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone)]
pub enum TokenPoll {
    Pending,
    SlowDown,
    Denied,
    Expired,
    Token(String),
}

#[derive(Debug, Clone)]
pub struct GithubProfile {
    pub id: i64,
    /// Verified primary email, when GitHub exposes one.
    pub email: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum GithubError {
    #[error("github is unreachable or answered with an error")]
    Upstream,
}

#[async_trait]
pub trait GithubApi: Send + Sync {
    async fn start_device(&self, client_id: &str) -> Result<DeviceCode, GithubError>;
    async fn poll_token(&self, client_id: &str, device_code: &str) -> Result<TokenPoll, GithubError>;
    async fn profile(&self, access_token: &str) -> Result<GithubProfile, GithubError>;
}

pub struct HttpGithub {
    web_url: String,
    api_url: String,
    http: reqwest::Client,
}

impl HttpGithub {
    pub fn new(web_url: &str, api_url: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .user_agent("polymind-relay")
            .build()
            .expect("reqwest client");
        Self { web_url: web_url.trim_end_matches('/').to_string(), api_url: api_url.trim_end_matches('/').to_string(), http }
    }
}

#[derive(Deserialize)]
struct DeviceCodeResp {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: Option<u64>,
}

#[derive(Deserialize)]
struct TokenResp {
    access_token: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct UserResp {
    id: i64,
}

#[derive(Deserialize)]
struct EmailResp {
    email: String,
    primary: bool,
    verified: bool,
}

#[async_trait]
impl GithubApi for HttpGithub {
    async fn start_device(&self, client_id: &str) -> Result<DeviceCode, GithubError> {
        let resp = self
            .http
            .post(format!("{}/login/device/code", self.web_url))
            .header("Accept", "application/json")
            .form(&[("client_id", client_id), ("scope", "read:user user:email")])
            .send()
            .await
            .map_err(|_| GithubError::Upstream)?;
        if !resp.status().is_success() {
            return Err(GithubError::Upstream);
        }
        let d: DeviceCodeResp = resp.json().await.map_err(|_| GithubError::Upstream)?;
        Ok(DeviceCode {
            device_code: d.device_code,
            user_code: d.user_code,
            verification_uri: d.verification_uri,
            expires_in: d.expires_in,
            interval: d.interval.unwrap_or(5),
        })
    }

    async fn poll_token(&self, client_id: &str, device_code: &str) -> Result<TokenPoll, GithubError> {
        let resp = self
            .http
            .post(format!("{}/login/oauth/access_token", self.web_url))
            .header("Accept", "application/json")
            .form(&[
                ("client_id", client_id),
                ("device_code", device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ])
            .send()
            .await
            .map_err(|_| GithubError::Upstream)?;
        if !resp.status().is_success() {
            return Err(GithubError::Upstream);
        }
        let t: TokenResp = resp.json().await.map_err(|_| GithubError::Upstream)?;
        if let Some(tok) = t.access_token {
            return Ok(TokenPoll::Token(tok));
        }
        Ok(match t.error.as_deref() {
            Some("authorization_pending") => TokenPoll::Pending,
            Some("slow_down") => TokenPoll::SlowDown,
            Some("access_denied") => TokenPoll::Denied,
            Some("expired_token") => TokenPoll::Expired,
            _ => return Err(GithubError::Upstream),
        })
    }

    async fn profile(&self, access_token: &str) -> Result<GithubProfile, GithubError> {
        let auth = format!("Bearer {access_token}");
        let user = self
            .http
            .get(format!("{}/user", self.api_url))
            .header("Authorization", &auth)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|_| GithubError::Upstream)?;
        if !user.status().is_success() {
            return Err(GithubError::Upstream);
        }
        let user: UserResp = user.json().await.map_err(|_| GithubError::Upstream)?;
        let emails = self
            .http
            .get(format!("{}/user/emails", self.api_url))
            .header("Authorization", &auth)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|_| GithubError::Upstream)?;
        let email = if emails.status().is_success() {
            let list: Vec<EmailResp> = emails.json().await.unwrap_or_default();
            list.into_iter().find(|e| e.primary && e.verified).map(|e| e.email)
        } else {
            None
        };
        Ok(GithubProfile { id: user.id, email })
    }
}
