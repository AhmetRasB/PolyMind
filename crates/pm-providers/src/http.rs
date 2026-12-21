//! Shared HTTP helpers: client construction, error mapping, cancellable send.

use std::time::Duration;

use pm_types::{CancellationToken, ProviderError};
use reqwest::header::HeaderMap;
use serde_json::Value;

/// Idle timeout between two chunks of a streaming body.
pub const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// Build the shared HTTP client: 15 s connect timeout, no total timeout
/// (streams may run for minutes).
pub fn build_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .pool_idle_timeout(Duration::from_secs(60))
        .user_agent(concat!("polymind/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

pub fn map_reqwest_err(e: reqwest::Error) -> ProviderError {
    let e = e.without_url();
    if e.is_timeout() {
        ProviderError::network(format!("request timed out: {e}"))
    } else if e.is_connect() {
        ProviderError::network(format!("could not connect: {e}"))
    } else {
        ProviderError::network(e.to_string())
    }
}

fn snippet(s: &str, max: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= max {
        t.to_string()
    } else {
        let mut o: String = t.chars().take(max).collect();
        o.push('…');
        o
    }
}

/// Pull a human readable message out of a typical provider error body.
pub fn extract_error_message(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        let candidates = [
            v.pointer("/error/message"),
            v.pointer("/error"),
            v.pointer("/message"),
            v.pointer("/detail"),
            v.pointer("/errors/0/message"),
            v.pointer("/0/error/message"),
        ];
        for c in candidates.into_iter().flatten() {
            if let Some(s) = c.as_str() {
                if !s.is_empty() {
                    return snippet(s, 400);
                }
            }
        }
    }
    snippet(body, 400)
}

fn mentions_context_limit(lower: &str) -> bool {
    [
        "context length",
        "context_length",
        "context window",
        "maximum context",
        "too many tokens",
        "prompt is too long",
        "input is too long",
        "token limit",
        "tokens exceed",
        "exceeds the maximum",
        "reduce the length",
        "request too large",
        "input token count",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

/// Parse durations such as `1s`, `6m0s`, `20ms`, `1.5`, `2h` into milliseconds.
pub fn parse_duration_ms(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(f) = s.parse::<f64>() {
        if f >= 0.0 && f.is_finite() {
            // plain numbers are seconds
            return Some((f * 1000.0) as u64);
        }
        return None;
    }
    let mut total = 0f64;
    let mut num = String::new();
    let mut unit = String::new();
    let flush = |num: &mut String, unit: &mut String, total: &mut f64| -> bool {
        if num.is_empty() {
            return unit.is_empty();
        }
        let n: f64 = match num.parse() {
            Ok(n) => n,
            Err(_) => return false,
        };
        let mult = match unit.as_str() {
            "ms" => 1.0,
            "s" | "" => 1000.0,
            "m" => 60_000.0,
            "h" => 3_600_000.0,
            _ => return false,
        };
        *total += n * mult;
        num.clear();
        unit.clear();
        true
    };
    for c in s.chars() {
        if c.is_ascii_digit() || c == '.' {
            if !unit.is_empty() && !flush(&mut num, &mut unit, &mut total) {
                return None;
            }
            num.push(c);
        } else if c.is_ascii_alphabetic() {
            unit.push(c.to_ascii_lowercase());
        } else {
            return None;
        }
    }
    if !flush(&mut num, &mut unit, &mut total) {
        return None;
    }
    Some(total as u64)
}

/// Extract a retry delay from headers (`retry-after`, `x-ratelimit-reset*`) or a Gemini style body.
pub fn retry_after_ms(headers: &HeaderMap, body: &str) -> Option<u64> {
    let get = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    if let Some(v) = get("retry-after-ms") {
        if let Ok(n) = v.trim().parse::<u64>() {
            return Some(n);
        }
    }
    if let Some(v) = get("retry-after") {
        if let Some(ms) = parse_duration_ms(v) {
            return Some(ms);
        }
    }
    for h in [
        "x-ratelimit-reset-requests",
        "x-ratelimit-reset-tokens",
        "x-ratelimit-reset",
        "anthropic-ratelimit-requests-reset",
    ] {
        if let Some(v) = get(h) {
            if let Some(ms) = parse_duration_ms(v) {
                // Some servers send an epoch timestamp instead of a delta.
                if ms > 4_000_000_000 {
                    let now = pm_types::now_ms() as u64;
                    return Some(ms.saturating_sub(now));
                }
                return Some(ms);
            }
        }
    }
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(arr) = v.pointer("/error/details").and_then(|d| d.as_array()) {
            for d in arr {
                if let Some(s) = d.get("retryDelay").and_then(|s| s.as_str()) {
                    if let Some(ms) = parse_duration_ms(s) {
                        return Some(ms);
                    }
                }
            }
        }
    }
    None
}

/// Map an HTTP error response to a `ProviderError`.
pub fn map_http_error(status: u16, headers: &HeaderMap, body: &str) -> ProviderError {
    let msg = extract_error_message(body);
    let message = if msg.is_empty() { format!("HTTP {status}") } else { format!("HTTP {status}: {msg}") };
    let lower = body.to_ascii_lowercase();
    match status {
        401 | 403 => ProviderError::Auth { message },
        402 => ProviderError::QuotaExhausted { message },
        404 => ProviderError::ModelNotFound { message },
        413 => ProviderError::ContextTooLong { message },
        _ if mentions_context_limit(&lower) && status != 429 && status < 500 => ProviderError::ContextTooLong { message },
        429 => {
            if lower.contains("insufficient_quota") || lower.contains("exceeded your current quota") || lower.contains("billing") {
                ProviderError::QuotaExhausted { message }
            } else {
                ProviderError::RateLimited { retry_after_ms: retry_after_ms(headers, body), message }
            }
        }
        408 | 504 => ProviderError::Network { message },
        400 | 405 | 409 | 410 | 415 | 422 => ProviderError::BadRequest { message },
        500..=599 => ProviderError::Server { status, message },
        _ => ProviderError::Other { message },
    }
}

/// Send a request, honouring cancellation. `Ok(None)` means cancelled.
/// Non-2xx responses are converted into errors.
pub async fn send_checked(
    rb: reqwest::RequestBuilder,
    cancel: &CancellationToken,
) -> Result<Option<reqwest::Response>, ProviderError> {
    let resp = tokio::select! {
        _ = cancel.cancelled() => return Ok(None),
        r = rb.send() => r.map_err(map_reqwest_err)?,
    };
    let status = resp.status();
    if status.is_success() {
        return Ok(Some(resp));
    }
    let headers = resp.headers().clone();
    let body = tokio::time::timeout(Duration::from_secs(15), resp.text()).await.ok().and_then(|r| r.ok()).unwrap_or_default();
    Err(map_http_error(status.as_u16(), &headers, &body))
}

/// Simple JSON GET with auth already on the builder.
pub async fn get_json(rb: reqwest::RequestBuilder) -> Result<Value, ProviderError> {
    let resp = tokio::time::timeout(Duration::from_secs(30), rb.send())
        .await
        .map_err(|_| ProviderError::network("request timed out"))?
        .map_err(map_reqwest_err)?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = tokio::time::timeout(Duration::from_secs(30), resp.text())
        .await
        .map_err(|_| ProviderError::network("response timed out"))?
        .map_err(map_reqwest_err)?;
    if !status.is_success() {
        return Err(map_http_error(status.as_u16(), &headers, &body));
    }
    serde_json::from_str(&body).map_err(|e| ProviderError::other(format!("invalid JSON from server: {e}")))
}

/// Prefix marking an `extra_headers` entry that is NOT an HTTP header but a JSON
/// value merged into the request body (e.g. `body.provider` for OpenRouter's
/// provider-routing object). Lets the static catalog carry body-level options.
pub const EXTRA_BODY_PREFIX: &str = "body.";

/// Apply `extra_headers` from the provider config (entries with the
/// [`EXTRA_BODY_PREFIX`] are body options and are skipped here).
pub fn with_extra_headers(
    mut rb: reqwest::RequestBuilder,
    headers: &std::collections::BTreeMap<String, String>,
) -> reqwest::RequestBuilder {
    for (k, v) in headers {
        if k.starts_with(EXTRA_BODY_PREFIX) {
            continue;
        }
        rb = rb.header(k.as_str(), v.as_str());
    }
    rb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_statuses() {
        let h = HeaderMap::new();
        assert!(matches!(map_http_error(401, &h, "{}"), ProviderError::Auth { .. }));
        assert!(matches!(map_http_error(402, &h, "x"), ProviderError::QuotaExhausted { .. }));
        assert!(matches!(map_http_error(404, &h, "x"), ProviderError::ModelNotFound { .. }));
        assert!(matches!(map_http_error(413, &h, "x"), ProviderError::ContextTooLong { .. }));
        assert!(matches!(map_http_error(503, &h, "x"), ProviderError::Server { status: 503, .. }));
        let e = map_http_error(400, &h, r#"{"error":{"message":"This model's maximum context length is 8192 tokens"}}"#);
        assert!(matches!(e, ProviderError::ContextTooLong { .. }));
    }

    #[test]
    fn rate_limit_retry_after() {
        let mut h = HeaderMap::new();
        h.insert("retry-after", "7".parse().unwrap());
        match map_http_error(429, &h, "{}") {
            ProviderError::RateLimited { retry_after_ms, .. } => assert_eq!(retry_after_ms, Some(7000)),
            e => panic!("{e:?}"),
        }
        let mut h = HeaderMap::new();
        h.insert("x-ratelimit-reset-requests", "6m0s".parse().unwrap());
        assert_eq!(retry_after_ms(&h, ""), Some(360_000));
        assert_eq!(parse_duration_ms("20ms"), Some(20));
        assert_eq!(parse_duration_ms("1m30.5s"), Some(90_500));
        let body = r#"{"error":{"details":[{"retryDelay":"34s"}]}}"#;
        assert_eq!(retry_after_ms(&HeaderMap::new(), body), Some(34_000));
    }

    #[test]
    fn quota_429() {
        let e = map_http_error(429, &HeaderMap::new(), r#"{"error":{"code":"insufficient_quota","message":"You exceeded your current quota"}}"#);
        assert!(matches!(e, ProviderError::QuotaExhausted { .. }));
    }
}
