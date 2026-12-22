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
/// A gateway's catch-all text that hides what the upstream provider said.
fn is_generic_message(s: &str) -> bool {
    let l = s.trim().trim_end_matches('.').to_ascii_lowercase();
    ["provider returned error", "bad request", "invalid request", "upstream error", "error"].contains(&l.as_str())
}

/// What the upstream provider said behind a gateway's generic error (`error.metadata.raw`, a JSON text or a string).
fn upstream_detail(v: &Value) -> Option<String> {
    let raw = v.pointer("/error/metadata/raw").or_else(|| v.pointer("/error/metadata/error"))?;
    let text = match raw {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let inner = extract_error_message(&text);
    let inner = inner.trim();
    (!inner.is_empty() && !is_generic_message(inner)).then(|| inner.to_string())
}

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
                    if is_generic_message(s) {
                        if let Some(d) = upstream_detail(&v) {
                            let from = v.pointer("/error/metadata/provider_name").and_then(Value::as_str).map(|p| format!(" from {p}")).unwrap_or_default();
                            return snippet(&format!("{} (upstream{from}: {d})", s.trim()), 400);
                        }
                    }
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

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * ((m as i64 + 9) % 12) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[allow(clippy::too_many_arguments)]
fn epoch_ms_of(y: i64, mo: u32, d: u32, h: u32, mi: u32, s: u32, frac_ms: u32, offset_min: i64) -> Option<u64> {
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let secs = days_from_civil(y, mo, d) * 86_400 + h as i64 * 3600 + mi as i64 * 60 + s as i64 - offset_min * 60;
    let ms = secs.checked_mul(1000)?.checked_add(frac_ms as i64)?;
    u64::try_from(ms).ok()
}

/// RFC 3339 / ISO 8601 timestamp (`2025-01-02T03:04:05.678Z`, `...+02:00`) to Unix ms.
/// A timestamp without a zone is read as UTC.
fn parse_rfc3339_ms(s: &str) -> Option<u64> {
    let s = s.trim();
    let (date, rest) = s.split_once(['T', 't', ' '])?;
    let mut dp = date.splitn(3, '-');
    let y: i64 = dp.next()?.parse().ok()?;
    let mo: u32 = dp.next()?.parse().ok()?;
    let d: u32 = dp.next()?.parse().ok()?;
    let zone_at = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (time, zone) = rest.split_at(zone_at);
    let (hms, frac) = time.split_once('.').unwrap_or((time, ""));
    let mut tp = hms.splitn(3, ':');
    let h: u32 = tp.next()?.parse().ok()?;
    let mi: u32 = tp.next()?.parse().ok()?;
    let sec: u32 = tp.next().map(|x| x.parse().ok()).unwrap_or(Some(0))?;
    let frac_ms: u32 = if frac.is_empty() {
        0
    } else {
        if !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        format!("{:0<3}", &frac[..frac.len().min(3)]).parse().ok()?
    };
    let offset_min: i64 = match zone {
        "" | "Z" | "z" => 0,
        z => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let digits: String = z[1..].chars().filter(|c| *c != ':').collect();
            if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let hh: i64 = digits[..2].parse().ok()?;
            let mm: i64 = digits[2..].parse().ok()?;
            sign * (hh * 60 + mm)
        }
    };
    epoch_ms_of(y, mo, d, h, mi, sec, frac_ms, offset_min)
}

/// HTTP date (`Wed, 21 Oct 2015 07:28:00 GMT`, RFC 9110 IMF-fixdate) to Unix ms.
fn parse_http_date_ms(s: &str) -> Option<u64> {
    let rest = s.trim().split_once(',').map(|(_, r)| r).unwrap_or(s).trim();
    let mut it = rest.split_whitespace();
    let d: u32 = it.next()?.parse().ok()?;
    let mon = it.next()?.to_ascii_lowercase();
    let mo = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|m| mon.starts_with(m))? as u32 + 1;
    let y: i64 = it.next()?.parse().ok()?;
    let mut tp = it.next()?.splitn(3, ':');
    let h: u32 = tp.next()?.parse().ok()?;
    let mi: u32 = tp.next()?.parse().ok()?;
    let sec: u32 = tp.next()?.parse().ok()?;
    match it.next().map(|z| z.to_ascii_uppercase()) {
        None => {}
        Some(z) if z == "GMT" || z == "UTC" || z == "+0000" => {}
        Some(_) => return None,
    }
    epoch_ms_of(y, mo, d, h, mi, sec, 0, 0)
}

/// Delay until an absolute time given as a date (HTTP date or RFC 3339).
fn delay_until_date_ms(s: &str) -> Option<u64> {
    let at = parse_http_date_ms(s).or_else(|| parse_rfc3339_ms(s))?;
    Some(at.saturating_sub(pm_types::now_ms().max(0) as u64))
}

/// `ms` came from a plain number read as seconds. Values this large are absolute Unix
/// timestamps, not delays: seconds (already multiplied by 1000), or, when larger still,
/// milliseconds (OpenRouter's `X-RateLimit-Reset`).
fn delay_from_number_ms(ms: u64) -> u64 {
    if ms <= 4_000_000_000 {
        return ms;
    }
    let at = if ms >= 100_000_000_000_000 { ms / 1000 } else { ms };
    at.saturating_sub(pm_types::now_ms().max(0) as u64)
}

/// Extract a retry delay from headers (`retry-after`, `x-ratelimit-reset*`) or a Gemini style body.
/// Delays, Unix timestamps (seconds or milliseconds), HTTP dates and RFC 3339 times are understood.
pub fn retry_after_ms(headers: &HeaderMap, body: &str) -> Option<u64> {
    let get = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    if let Some(v) = get("retry-after-ms") {
        if let Ok(n) = v.trim().parse::<u64>() {
            return Some(n);
        }
    }
    if let Some(v) = get("retry-after") {
        if let Some(ms) = parse_duration_ms(v) {
            return Some(delay_from_number_ms(ms));
        }
        if let Some(ms) = delay_until_date_ms(v) {
            return Some(ms);
        }
    }
    for h in [
        "x-ratelimit-reset-requests",
        "x-ratelimit-reset-tokens",
        "x-ratelimit-reset",
        "anthropic-ratelimit-requests-reset",
        "anthropic-ratelimit-tokens-reset",
    ] {
        if let Some(v) = get(h) {
            if let Some(ms) = parse_duration_ms(v) {
                return Some(delay_from_number_ms(ms));
            }
            if let Some(ms) = delay_until_date_ms(v) {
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

/// A delay the provider names in its message text: "Please try again in 10.86s", "retry in 1m30s",
/// "try again in 20 seconds" (Groq, OpenAI-style bodies that carry no `Retry-After` header).
pub fn retry_after_from_text(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    for marker in ["try again in ", "retry in ", "retry after ", "retrying in ", "wait "] {
        let Some(at) = lower.find(marker) else { continue };
        let rest = &lower[at + marker.len()..];
        let mut words = rest.split_whitespace();
        let Some(first) = words.next() else { continue };
        let token = first.trim_end_matches(['.', ',', ';', ')', '!']);
        if !token.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let unit_word = words.next().map(|w| w.trim_end_matches(['.', ',', ';', ')', '!'])).unwrap_or("");
        // "20 seconds" / "2 minutes": a bare number followed by a unit word
        if token.chars().all(|c| c.is_ascii_digit() || c == '.') {
            if let Ok(n) = token.parse::<f64>() {
                let mult = if unit_word.starts_with("ms") || unit_word.starts_with("millisecond") {
                    1.0
                } else if unit_word.starts_with("min") {
                    60_000.0
                } else if unit_word.starts_with("hour") || unit_word == "h" {
                    3_600_000.0
                } else {
                    1000.0
                };
                if n.is_finite() && n >= 0.0 {
                    return Some((n * mult) as u64);
                }
            }
            continue;
        }
        if let Some(ms) = parse_duration_ms(token) {
            return Some(ms);
        }
    }
    None
}

/// A 429 about a per-minute (or per-second) window: tokens or requests per minute. These clear within a minute.
fn is_short_window_limit(lower: &str) -> bool {
    ["per minute", "perminute", "per-minute", "(tpm)", "(rpm)", " tpm", " rpm", "tpm:", "rpm:", "per second", "persecond", "rate limit reached", "too many requests"]
        .iter()
        .any(|k| lower.contains(k))
}

/// A 429 about a daily (or longer) allowance.
fn is_daily_limit(lower: &str) -> bool {
    ["per day", "perday", "per-day", "(tpd)", "(rpd)", " tpd", " rpd", "daily", "per month", "permonth"].iter().any(|k| lower.contains(k))
}

/// Map an HTTP error response to a `ProviderError`. The text is scrubbed of account, organisation and project ids
/// (it is stored in usage rows and shown to the user).
pub fn map_http_error(status: u16, headers: &HeaderMap, body: &str) -> ProviderError {
    map_http_error_raw(status, headers, body).scrubbed()
}

fn map_http_error_raw(status: u16, headers: &HeaderMap, body: &str) -> ProviderError {
    let msg = extract_error_message(body);
    let message = if msg.is_empty() { format!("HTTP {status}") } else { format!("HTTP {status}: {msg}") };
    let lower = body.to_ascii_lowercase();
    match status {
        401 | 403 => ProviderError::Auth { message },
        402 => ProviderError::QuotaExhausted { message },
        // 410 Gone: the model reached its end of life. Same handling as an unknown model.
        404 | 410 => ProviderError::ModelNotFound { message },
        413 =>ProviderError::ContextTooLong { message },
        // Anthropic answers an empty prepaid balance with a plain 400
        400 if lower.contains("credit balance is too low") => ProviderError::QuotaExhausted { message },
        _ if mentions_context_limit(&lower) && status != 429 && status < 500 => ProviderError::ContextTooLong { message },
        429 => {
            // A delay the server names wins over the wording: Gemini answers its per-minute limits with "You exceeded
            // your current quota, please check your plan and billing details" plus a short `retryDelay`, and Groq's
            // per-minute 429 ends with a pointer to its billing page. Such a key cools down for seconds, not an hour.
            let retry = retry_after_ms(headers, body).or_else(|| retry_after_from_text(&msg));
            if lower.contains("insufficient_quota") {
                ProviderError::QuotaExhausted { message }
            } else if retry.is_some() || (is_short_window_limit(&lower) && !is_daily_limit(&lower)) {
                ProviderError::RateLimited { retry_after_ms: retry, message }
            } else if is_daily_limit(&lower) || lower.contains("exceeded your current quota") || lower.contains("billing") {
                ProviderError::QuotaExhausted { message }
            } else {
                ProviderError::RateLimited { retry_after_ms: None, message }
            }
        }
        408 | 504 => ProviderError::Network { message },
        400 | 405 | 409 | 415 | 422 => ProviderError::BadRequest { message },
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
mod upstream_tests {
    use super::extract_error_message;

    /// S1-17: a gateway's "Provider returned error" shows what the upstream provider said.
    #[test]
    fn a_generic_gateway_error_shows_the_upstream_detail() {
        let body = r#"{"error":{"message":"Provider returned error","code":400,"metadata":{"raw":"{\"error\":{\"message\":\"tools are not supported by this model\"}}","provider_name":"Example"}}}"#;
        assert_eq!(extract_error_message(body), "Provider returned error (upstream from Example: tools are not supported by this model)");
        let plain = r#"{"error":{"message":"Provider returned error","metadata":{"raw":"temperature must be at most 1"}}}"#;
        assert_eq!(extract_error_message(plain), "Provider returned error (upstream: temperature must be at most 1)");
        // nothing behind it: unchanged
        assert_eq!(extract_error_message(r#"{"error":{"message":"Provider returned error"}}"#), "Provider returned error");
        // a specific message is kept as it is
        assert_eq!(extract_error_message(r#"{"error":{"message":"max_tokens is too large","metadata":{"raw":"x"}}}"#), "max_tokens is too large");
    }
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
    fn retry_after_absolute_times() {
        let now = pm_types::now_ms() as u64;
        // OpenRouter: Unix time in milliseconds, 30 s ahead
        let mut h = HeaderMap::new();
        h.insert("x-ratelimit-reset", (now + 30_000).to_string().parse().unwrap());
        let d = retry_after_ms(&h, "").unwrap();
        assert!((25_000..=30_000).contains(&d), "{d}");
        // Unix time in seconds
        let mut h = HeaderMap::new();
        h.insert("x-ratelimit-reset", (now / 1000 + 60).to_string().parse().unwrap());
        let d = retry_after_ms(&h, "").unwrap();
        assert!((55_000..=60_000).contains(&d), "{d}");
        // a time already in the past means "retry now", not a huge delay
        let mut h = HeaderMap::new();
        h.insert("x-ratelimit-reset", (now - 5_000).to_string().parse().unwrap());
        assert_eq!(retry_after_ms(&h, ""), Some(0));
        // HTTP date in the past
        let mut h = HeaderMap::new();
        h.insert("retry-after", "Wed, 21 Oct 2015 07:28:00 GMT".parse().unwrap());
        assert_eq!(retry_after_ms(&h, ""), Some(0));
    }

    #[test]
    fn date_parsing_handles_zones() {
        assert_eq!(parse_http_date_ms("Wed, 21 Oct 2015 07:28:00 GMT"), Some(1_445_412_480_000));
        assert_eq!(parse_rfc3339_ms("2015-10-21T07:28:00Z"), Some(1_445_412_480_000));
        assert_eq!(parse_rfc3339_ms("2015-10-21T09:28:00+02:00"), Some(1_445_412_480_000));
        assert_eq!(parse_rfc3339_ms("2015-10-21T03:58:00.250-03:30"), Some(1_445_412_480_250));
        assert_eq!(parse_rfc3339_ms("2000-02-29T00:00:00Z"), Some(951_782_400_000));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_ms("2015-13-01T00:00:00Z"), None);
        assert_eq!(parse_rfc3339_ms("not a date"), None);
        assert_eq!(parse_http_date_ms("Wed, 21 Foo 2015 07:28:00 GMT"), None);
        assert_eq!(parse_http_date_ms("Wed, 21 Oct 2015 07:28:00 PST"), None);
        // an RFC 3339 reset header far in the future gives a positive delay
        let mut h = HeaderMap::new();
        h.insert("anthropic-ratelimit-requests-reset", "2999-01-01T00:00:00Z".parse().unwrap());
        assert!(retry_after_ms(&h, "").unwrap() > 1_000_000_000);
    }

    #[test]
    fn empty_balance_is_quota() {
        let e = map_http_error(400, &HeaderMap::new(), r#"{"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API."}}"#);
        assert!(matches!(e, ProviderError::QuotaExhausted { .. }));
        assert!(matches!(map_http_error(400, &HeaderMap::new(), "{}"), ProviderError::BadRequest { .. }));
    }

    #[test]
    fn gemini_per_minute_429_is_a_rate_limit() {
        let body = r#"{"error":{"code":429,"message":"You exceeded your current quota, please check your plan and billing details.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[{"quotaId":"GenerateRequestsPerMinutePerProjectPerModel-FreeTier"}]},{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"34s"}]}}"#;
        match map_http_error(429, &HeaderMap::new(), body) {
            ProviderError::RateLimited { retry_after_ms, .. } => assert_eq!(retry_after_ms, Some(34_000)),
            e => panic!("{e:?}"),
        }
        // the same wording without any delay stays a quota error
        let body = r#"{"error":{"code":429,"message":"You exceeded your current quota, please check your plan and billing details."}}"#;
        assert!(matches!(map_http_error(429, &HeaderMap::new(), body), ProviderError::QuotaExhausted { .. }));
    }

    #[test]
    fn groq_per_minute_429_is_a_short_rate_limit_not_a_quota() {
        // no Retry-After header; the body names the delay and points at the billing page
        let body = r#"{"error":{"message":"Rate limit reached for model `openai/gpt-oss-120b` in organization `org_01abcdefghjkmnpqrstvwxyz2` service tier `on_demand` on tokens per minute (TPM): Limit 8000, Used 7980, Requested 900. Please try again in 10.86s. Need more tokens? Upgrade to Dev Tier today at https://console.groq.com/settings/billing","type":"tokens","code":"rate_limit_exceeded"}}"#;
        match map_http_error(429, &HeaderMap::new(), body) {
            ProviderError::RateLimited { retry_after_ms, message } => {
                assert_eq!(retry_after_ms, Some(10_860));
                assert!(!message.contains("org_01"), "account id must be scrubbed: {message}");
            }
            e => panic!("{e:?}"),
        }
        // the same per-minute wording without any delay: still a short rate limit (default cooldown), never an hour
        let body = r#"{"error":{"message":"Rate limit reached on requests per minute (RPM). Upgrade at /settings/billing"}}"#;
        assert!(matches!(map_http_error(429, &HeaderMap::new(), body), ProviderError::RateLimited { retry_after_ms: None, .. }));
        // a daily allowance without a delay is a quota
        let body = r#"{"error":{"message":"You have used your allowance of requests per day (RPD)."}}"#;
        assert!(matches!(map_http_error(429, &HeaderMap::new(), body), ProviderError::QuotaExhausted { .. }));
    }

    #[test]
    fn retry_delay_in_text() {
        assert_eq!(retry_after_from_text("Please try again in 10.86s."), Some(10_860));
        assert_eq!(retry_after_from_text("try again in 1m30s"), Some(90_000));
        assert_eq!(retry_after_from_text("Please retry in 20 seconds"), Some(20_000));
        assert_eq!(retry_after_from_text("retry after 2 minutes"), Some(120_000));
        assert_eq!(retry_after_from_text("try again later"), None);
    }

    #[test]
    fn gone_model_is_not_found() {
        assert!(matches!(map_http_error(410, &HeaderMap::new(), r#"{"detail":"model reached its end of life"}"#), ProviderError::ModelNotFound { .. }));
    }

    #[test]
    fn quota_429() {
        let e = map_http_error(429, &HeaderMap::new(), r#"{"error":{"code":"insufficient_quota","message":"You exceeded your current quota"}}"#);
        assert!(matches!(e, ProviderError::QuotaExhausted { .. }));
    }
}
