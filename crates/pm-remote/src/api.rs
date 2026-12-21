//! Relay HTTP client (docs/REMOTE_CONTRACTS.md section 2). Tokens go in the `Authorization` header only, never in
//! URLs and never into logs.

use std::time::Duration;

use serde_json::Value;

/// What a relay call can fail with.
#[derive(Debug, Clone)]
pub enum ApiError {
    /// Could not reach the relay (DNS, TLS, timeout, connection refused, bad body).
    Net(String),
    /// The relay answered with `{"error":{"code","message","details"}}`.
    Relay { status: u16, code: String, message: String, details: Value },
}

impl ApiError {
    /// The relay's stable code, or `NETWORK` for transport failures.
    pub fn code(&self) -> &str {
        match self {
            ApiError::Net(_) => "NETWORK",
            ApiError::Relay { code, .. } => code,
        }
    }
    pub fn is_net(&self) -> bool {
        matches!(self, ApiError::Net(_))
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Net(m) => write!(f, "relay unreachable: {m}"),
            ApiError::Relay { code, message, .. } => write!(f, "{code}: {message}"),
        }
    }
}

#[derive(Clone)]
pub struct RelayApi {
    http: reqwest::Client,
    base: String,
}

/// Validates a relay base URL: `https`, or `http` for loopback only (development). Returns `scheme://host[:port]`.
pub fn normalize_relay_url(raw: &str) -> Result<String, String> {
    let u = reqwest::Url::parse(raw.trim()).map_err(|_| "the relay address is not a valid URL".to_string())?;
    let host = u.host_str().ok_or("the relay address has no host")?.to_string();
    let loopback = matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1");
    match u.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => return Err("the relay address must use https (http is allowed for localhost only)".into()),
    }
    if !u.username().is_empty() || u.password().is_some() || u.query().is_some() || u.fragment().is_some() || !(u.path() == "/" || u.path().is_empty()) {
        return Err("the relay address must be a bare origin such as https://relay.example.org".into());
    }
    let authority = match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    };
    Ok(format!("{}://{}", u.scheme(), authority))
}

/// `host[:port]` of a normalized relay URL (the `relay` field of the pairing link).
pub fn relay_authority(base: &str) -> String {
    base.split_once("://").map(|(_, r)| r).unwrap_or(base).trim_end_matches('/').to_string()
}

/// `wss://host/v1/ws?role=desktop` for a normalized relay URL.
pub fn ws_url(base: &str, role: &str) -> String {
    let (scheme, rest) = base.split_once("://").unwrap_or(("https", base));
    let ws = if scheme == "http" { "ws" } else { "wss" };
    format!("{ws}://{}/v1/ws?role={role}", rest.trim_end_matches('/'))
}

impl RelayApi {
    pub fn new(base: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(8))
            .user_agent("polymind-desktop")
            .build()
            .unwrap_or_default();
        Self { http, base: base.trim_end_matches('/').to_string() }
    }

    pub async fn request(&self, method: reqwest::Method, path: &str, bearer: Option<&str>, body: Option<&Value>) -> Result<Value, ApiError> {
        let mut r = self.http.request(method, format!("{}{}", self.base, path));
        if let Some(t) = bearer {
            r = r.bearer_auth(t);
        }
        if let Some(b) = body {
            r = r.json(b);
        }
        let resp = r.send().await.map_err(|e| ApiError::Net(short_net_error(&e)))?;
        let status = resp.status().as_u16();
        let bytes = resp.bytes().await.map_err(|e| ApiError::Net(short_net_error(&e)))?;
        let v: Value = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap_or(Value::Null) };
        if (200..300).contains(&status) {
            return Ok(v);
        }
        let e = &v["error"];
        Err(ApiError::Relay {
            status,
            code: e["code"].as_str().unwrap_or("INTERNAL").to_string(),
            message: e["message"].as_str().unwrap_or("").to_string(),
            details: e["details"].clone(),
        })
    }

    pub async fn get(&self, path: &str, bearer: Option<&str>) -> Result<Value, ApiError> {
        self.request(reqwest::Method::GET, path, bearer, None).await
    }

    pub async fn post(&self, path: &str, bearer: Option<&str>, body: &Value) -> Result<Value, ApiError> {
        self.request(reqwest::Method::POST, path, bearer, Some(body)).await
    }

    pub async fn delete(&self, path: &str, bearer: Option<&str>) -> Result<Value, ApiError> {
        self.request(reqwest::Method::DELETE, path, bearer, None).await
    }

    pub async fn patch(&self, path: &str, bearer: Option<&str>, body: &Value) -> Result<Value, ApiError> {
        self.request(reqwest::Method::PATCH, path, bearer, Some(body)).await
    }
}

/// Error text without the URL (it can carry a pairing id or a query) and without deep causes.
fn short_net_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timed out".into()
    } else if e.is_connect() {
        "connection failed".into()
    } else {
        "request failed".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_urls_are_validated() {
        assert_eq!(normalize_relay_url("https://polymind-relay.agotasoft.com/").unwrap(), "https://polymind-relay.agotasoft.com");
        assert_eq!(normalize_relay_url("http://127.0.0.1:8100").unwrap(), "http://127.0.0.1:8100");
        assert_eq!(normalize_relay_url("http://localhost:1").unwrap(), "http://localhost:1");
        for bad in ["http://relay.example.org", "ftp://x", "https://u:p@x.org", "https://x.org/path", "https://x.org/?q=1", "nonsense", "https://x.org/#f"] {
            assert!(normalize_relay_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ws_and_authority() {
        assert_eq!(ws_url("https://a.b", "desktop"), "wss://a.b/v1/ws?role=desktop");
        assert_eq!(ws_url("http://127.0.0.1:9", "desktop"), "ws://127.0.0.1:9/v1/ws?role=desktop");
        assert_eq!(relay_authority("http://127.0.0.1:9"), "127.0.0.1:9");
        assert_eq!(relay_authority("https://a.b"), "a.b");
    }
}
