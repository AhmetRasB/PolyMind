//! Small helpers: time, randomness, encodings, hashing, client IP.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicI64, Ordering};

use axum::http::HeaderMap;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Wall clock with a test offset, so tests can age tokens, offers and events without sleeping.
#[derive(Debug, Default)]
pub struct Clock {
    offset: AtomicI64,
}

impl Clock {
    pub fn now(&self) -> i64 {
        let real = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        real + self.offset.load(Ordering::Relaxed)
    }

    /// Move the clock forward (tests only; harmless in production because nothing calls it).
    pub fn advance(&self, secs: i64) {
        self.offset.fetch_add(secs, Ordering::Relaxed);
    }
}

pub fn rand_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    rand::rng().fill_bytes(&mut b);
    b
}

pub fn b64(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s.trim()).ok()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Random id of 16 bytes as 32 lowercase hex characters.
pub fn new_id() -> String {
    hex::encode(rand_bytes::<16>())
}

/// Opaque 256-bit secret with a readable prefix (`pma_` access, `pmr_` refresh).
pub fn new_token(prefix: &str) -> String {
    format!("{prefix}{}", b64(&rand_bytes::<32>()))
}

pub fn hash_token(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

pub fn ct_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

/// 8 decimal digits, uniformly random.
pub fn new_code() -> String {
    let n = rand::rng().next_u32() % 100_000_000;
    format!("{n:08}")
}

/// Client IP. `CF-Connecting-IP` is trusted only when the TCP peer is loopback (the tunnel).
pub fn client_ip(headers: &HeaderMap, peer: SocketAddr) -> IpAddr {
    if peer.ip().is_loopback() {
        if let Some(ip) = headers
            .get("cf-connecting-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<IpAddr>().ok())
        {
            return ip;
        }
    }
    peer.ip()
}

/// IPv4 -> `a.b.c.0/24`, IPv6 -> first 48 bits `x:y:z::/48`. Anything unparsable becomes `invalid`.
pub fn truncate_ip(s: &str) -> String {
    match s.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            let o = v4.octets();
            format!("{}.{}.{}.0/24", o[0], o[1], o[2])
        }
        Ok(IpAddr::V6(v6)) => {
            let sg = v6.segments();
            format!("{:x}:{:x}:{:x}::/48", sg[0], sg[1], sg[2])
        }
        Err(_) => {
            if s.ends_with("/24") || s.ends_with("/48") {
                s.to_string()
            } else {
                "invalid".to_string()
            }
        }
    }
}

/// Short stable tag for logs: never reversible to the input.
pub fn log_tag(value: &str) -> String {
    sha256_hex(value.as_bytes())[..8].to_string()
}

pub fn valid_email(s: &str) -> bool {
    if s.len() > 254 || s.len() < 5 {
        return false;
    }
    if s.chars().any(|c| c.is_whitespace() || c.is_control() || c == '<' || c == '>' || c == ',' || c == ';' || c == '"') {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else { return false };
    if local.is_empty() || local.len() > 64 || domain.contains('@') {
        return false;
    }
    domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && !domain.starts_with('-')
}

pub fn normalize_email(s: &str) -> String {
    s.trim().to_lowercase()
}

/// Extractor for the client IP (see [`client_ip`]).
#[derive(Debug, Clone, Copy)]
pub struct ClientIp(pub IpAddr);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut axum::http::request::Parts, _: &S) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<axum::extract::ConnectInfo<SocketAddr>>()
            .map(|c| c.0)
            .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 0)));
        Ok(ClientIp(client_ip(&parts.headers, peer)))
    }
}

/// `Json` extractor that answers with the API error format.
pub struct ApiJson<T>(pub T);

impl<S: Send + Sync, T: serde::de::DeserializeOwned> axum::extract::FromRequest<S> for ApiJson<T> {
    type Rejection = crate::error::ApiError;

    async fn from_request(req: axum::extract::Request, state: &S) -> Result<Self, Self::Rejection> {
        match <axum::Json<T> as axum::extract::FromRequest<S>>::from_request(req, state).await {
            Ok(axum::Json(v)) => Ok(ApiJson(v)),
            Err(_) => Err(crate::error::ApiError::bad_request("request body is not the expected JSON")),
        }
    }
}
