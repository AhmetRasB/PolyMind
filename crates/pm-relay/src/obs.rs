//! Logging with a redaction layer, and counters.
//!
//! Policy (doc section 8): no payloads, no tokens, no codes, no emails, no IPs, no `Authorization`
//! headers, no query strings. Fields are redacted by name, and every remaining value is scrubbed by
//! pattern as a second line of defence. `log_tag()` gives a short hash for account/device correlation.

use std::fmt::{self, Debug, Write as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use regex::Regex;
use tracing::field::{Field, Visit};
use tracing_subscriber::field::RecordFields;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::FormatFields;

const REDACTED: &str = "[redacted]";

fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    const CONTAINS: &[&str] = &["token", "secret", "password", "passwd", "authoriz", "cookie", "email", "nonce", "signature", "psk", "private", "credential"];
    const EXACT: &[&str] = &["code", "key", "sig", "ip", "addr", "address", "query", "body", "payload", "url", "uri", "user_code", "device_code", "link", "peer", "remote"];
    CONTAINS.iter().any(|c| n.contains(c)) || EXACT.contains(&n.as_str())
}

struct Patterns {
    email: Regex,
    ipv4: Regex,
    ipv6: Regex,
    prefixed: Regex,
    opaque: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        email: Regex::new(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}").expect("regex"),
        ipv4: Regex::new(r"\b\d{1,3}(?:\.\d{1,3}){3}\b").expect("regex"),
        ipv6: Regex::new(r"(?i)\b(?:[0-9a-f]{1,4}:){2,7}[0-9a-f]{0,4}\b").expect("regex"),
        prefixed: Regex::new(r"pm[ar]_[A-Za-z0-9_\-]{8,}").expect("regex"),
        opaque: Regex::new(r"[A-Za-z0-9_\-+/=]{32,}").expect("regex"),
    })
}

/// Value scrubbing used for every logged value.
pub fn scrub(s: &str) -> String {
    let p = patterns();
    let s = p.email.replace_all(s, REDACTED);
    let s = p.prefixed.replace_all(&s, REDACTED);
    let s = p.opaque.replace_all(&s, REDACTED);
    let s = p.ipv4.replace_all(&s, REDACTED);
    let s = p.ipv6.replace_all(&s, REDACTED);
    s.into_owned()
}

struct RedactVisitor {
    out: String,
    first: bool,
}

impl RedactVisitor {
    fn put(&mut self, name: &str, value: String) {
        if !self.first {
            self.out.push(' ');
        }
        self.first = false;
        if name == "message" {
            self.out.push_str(&value);
        } else {
            let _ = write!(self.out, "{name}={value}");
        }
    }
}

impl Visit for RedactVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        let name = field.name();
        if secret_name(name) {
            self.put(name, REDACTED.to_string());
        } else {
            self.put(name, scrub(&format!("{value:?}")));
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        let name = field.name();
        if secret_name(name) {
            self.put(name, REDACTED.to_string());
        } else {
            self.put(name, scrub(value));
        }
    }
}

/// `FormatFields` implementation used by the subscriber (event fields and span fields).
#[derive(Debug, Default, Clone, Copy)]
pub struct RedactFields;

impl<'w> FormatFields<'w> for RedactFields {
    fn format_fields<R: RecordFields>(&self, mut writer: Writer<'w>, fields: R) -> fmt::Result {
        let mut v = RedactVisitor { out: String::new(), first: true };
        fields.record(&mut v);
        writer.write_str(&v.out)
    }
}

/// Install the global subscriber (stdout, no ANSI, no targets, redacted fields).
pub fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .fmt_fields(RedactFields)
        .with_ansi(false)
        .with_target(false)
        .try_init();
}

/// Counters only: never ids, emails or addresses.
#[derive(Default)]
pub struct Metrics {
    pub ws_connections_total: AtomicU64,
    pub ws_active: AtomicU64,
    pub sessions_opened_total: AtomicU64,
    pub bytes_routed_total: AtomicU64,
    pub mails_sent_total: AtomicU64,
    pub sign_ins_total: AtomicU64,
    pub rate_limited_total: AtomicU64,
    pub push_hints_dropped_total: AtomicU64,
}

impl Metrics {
    pub fn inc(c: &AtomicU64) {
        c.fetch_add(1, Ordering::Relaxed);
    }

    pub fn render(&self, mails_last_hour: usize) -> String {
        let g = |a: &AtomicU64| a.load(Ordering::Relaxed);
        format!(
            "pm_relay_ws_connections_total {}\npm_relay_ws_active {}\npm_relay_sessions_opened_total {}\npm_relay_bytes_routed_total {}\npm_relay_mails_sent_total {}\npm_relay_mails_sent_last_hour {}\npm_relay_sign_ins_total {}\npm_relay_rate_limited_total {}\npm_relay_push_hints_dropped_total {}\n",
            g(&self.ws_connections_total),
            g(&self.ws_active),
            g(&self.sessions_opened_total),
            g(&self.bytes_routed_total),
            g(&self.mails_sent_total),
            mails_last_hour,
            g(&self.sign_ins_total),
            g(&self.rate_limited_total),
            g(&self.push_hints_dropped_total),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_removes_emails_ips_tokens() {
        let s = scrub("user ahmet@example.org from 203.0.113.7 via 2001:db8:1:2::1 token pma_AbCdEfGhIjKlMnOp");
        assert!(!s.contains("ahmet@"), "{s}");
        assert!(!s.contains("203.0.113.7"), "{s}");
        assert!(!s.contains("2001:db8"), "{s}");
        assert!(!s.contains("pma_"), "{s}");
        assert!(scrub("rate limited").contains("rate limited"));
    }

    #[test]
    fn secret_names() {
        for n in ["token", "access_token", "password", "email", "code", "ip", "Authorization", "device_code", "query"] {
            assert!(secret_name(n), "{n}");
        }
        for n in ["err_code", "route", "status", "acct", "dev", "bytes"] {
            assert!(!secret_name(n), "{n}");
        }
    }
}
