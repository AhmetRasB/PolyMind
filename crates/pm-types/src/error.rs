use serde::{Deserialize, Serialize};

/// Errors a model provider can return. The router uses the variant to decide
/// whether to retry, fall back to the next candidate, or surface the error.
#[derive(Debug, Clone, thiserror::Error, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ProviderError {
    #[error("authentication failed: {message}")]
    Auth { message: String },
    #[error("rate limited: {message}")]
    RateLimited { retry_after_ms: Option<u64>, message: String },
    #[error("quota exhausted: {message}")]
    QuotaExhausted { message: String },
    #[error("context too long: {message}")]
    ContextTooLong { message: String },
    #[error("bad request: {message}")]
    BadRequest { message: String },
    #[error("model not found: {message}")]
    ModelNotFound { message: String },
    #[error("network error: {message}")]
    Network { message: String },
    #[error("server error ({status}): {message}")]
    Server { status: u16, message: String },
    #[error("unsupported: {message}")]
    Unsupported { message: String },
    #[error("cancelled")]
    Cancelled,
    #[error("{message}")]
    Other { message: String },
}

impl ProviderError {
    pub fn other(m: impl Into<String>) -> Self {
        Self::Other { message: m.into() }
    }
    pub fn network(m: impl Into<String>) -> Self {
        Self::Network { message: m.into() }
    }
    pub fn bad_request(m: impl Into<String>) -> Self {
        Self::BadRequest { message: m.into() }
    }
    pub fn unsupported(m: impl Into<String>) -> Self {
        Self::Unsupported { message: m.into() }
    }

    /// Should the router try the next candidate (another key / provider / model)?
    pub fn should_fallback(&self) -> bool {
        matches!(
            self,
            Self::Auth { .. }
                | Self::RateLimited { .. }
                | Self::QuotaExhausted { .. }
                | Self::ModelNotFound { .. }
                | Self::Network { .. }
                | Self::Server { .. }
                | Self::Unsupported { .. }
        )
    }

    /// Is a plain retry against the same endpoint likely to succeed?
    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::RateLimited { .. } | Self::Network { .. } | Self::Server { .. })
    }

    /// The same error with account, organisation and project ids (and e-mail addresses) removed from its text,
    /// see [`scrub_account_ids`]. Provider error bodies are stored in usage rows and shown in the UI.
    pub fn scrubbed(self) -> Self {
        let s = |m: String| scrub_account_ids(&m);
        match self {
            Self::Auth { message } => Self::Auth { message: s(message) },
            Self::RateLimited { retry_after_ms, message } => Self::RateLimited { retry_after_ms, message: s(message) },
            Self::QuotaExhausted { message } => Self::QuotaExhausted { message: s(message) },
            Self::ContextTooLong { message } => Self::ContextTooLong { message: s(message) },
            Self::BadRequest { message } => Self::BadRequest { message: s(message) },
            Self::ModelNotFound { message } => Self::ModelNotFound { message: s(message) },
            Self::Network { message } => Self::Network { message: s(message) },
            Self::Server { status, message } => Self::Server { status, message: s(message) },
            Self::Unsupported { message } => Self::Unsupported { message: s(message) },
            Self::Cancelled => Self::Cancelled,
            Self::Other { message } => Self::Other { message: s(message) },
        }
    }
}

/// Words after which the next token or two name an account (e.g. "in organization `org_01h…`", "project_number:123…").
const ID_CONTEXT_WORDS: &[&str] = &[
    "org", "orgs", "organization", "organisation", "organizations", "project", "projects", "project_id", "project_number", "account",
    "account_id", "accounts", "acct", "user", "user_id", "workspace", "workspace_id", "tenant", "tenant_id", "customer", "customer_id",
    "team", "team_id", "consumer", "subscription_id",
];
/// Prefixes of account-like ids providers put in error texts.
const ID_PREFIXES: &[&str] =
    &["org_", "org-", "proj_", "proj-", "acct_", "acct-", "acc_", "user_", "user-", "ws_", "wrkspc_", "team_", "cus_", "tenant_"];

fn is_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '@' | '+')
}

fn looks_like_uuid(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { *c == b'-' } else { c.is_ascii_hexdigit() })
}

/// What a token is replaced with, or `None` to keep it.
fn scrub_token(t: &str, after_context: bool) -> Option<&'static str> {
    if let Some((user, host)) = t.split_once('@') {
        if !user.is_empty() && host.contains('.') && !host.starts_with('.') {
            return Some("[email]");
        }
    }
    if looks_like_uuid(t) {
        return Some("[id]");
    }
    let lower = t.to_ascii_lowercase();
    if let Some(rest) = ID_PREFIXES.iter().find_map(|p| lower.strip_prefix(p)) {
        if rest.len() >= 6 && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && (rest.chars().any(|c| c.is_ascii_digit()) || rest.len() >= 12) {
            return Some("[id]");
        }
    }
    let alnum = t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let has_digit = t.chars().any(|c| c.is_ascii_digit());
    if after_context && alnum && has_digit && t.len() >= 6 {
        return Some("[id]");
    }
    // a long opaque token (an account hash) even without a naming word in front of it
    if t.len() >= 24 && t.chars().all(|c| c.is_ascii_alphanumeric()) && has_digit && t.chars().any(|c| c.is_ascii_alphabetic()) {
        return Some("[id]");
    }
    None
}

/// Remove account, organisation and project identifiers and e-mail addresses from a provider's error text
/// ("Rate limit reached for model `x` in organization `org_01abc…`" → "… in organization `[id]`"). Model names, numbers
/// such as limits and plain words are kept.
pub fn scrub_account_ids(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    // tokens left that still count as "right after an account word"
    let mut context = 0u8;
    let mut i = 0;
    while i < chars.len() {
        if !is_id_char(chars[i]) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && is_id_char(chars[i]) {
            i += 1;
        }
        let raw: String = chars[start..i].iter().collect();
        let core = raw.trim_end_matches(['.', '-', '_', '+']);
        let tail = &raw[core.len()..];
        let lower = core.to_ascii_lowercase();
        match scrub_token(core, context > 0) {
            Some(r) => {
                out.push_str(r);
                context = 0;
            }
            None => {
                out.push_str(core);
                if ID_CONTEXT_WORDS.contains(&lower.as_str()) {
                    context = 2;
                } else if !matches!(lower.as_str(), "id" | "number" | "no" | "is" | "named" | "with") {
                    context = context.saturating_sub(1);
                }
            }
        }
        out.push_str(tail);
    }
    out
}

#[cfg(test)]
mod scrub_tests {
    use super::*;

    #[test]
    fn removes_account_ids_and_keeps_the_rest() {
        let groq = "Rate limit reached for model `openai/gpt-oss-120b` in organization `org_01abcdefghjkmnpqrstvwxyz2` service tier `on_demand` on tokens per minute (TPM): Limit 8000, Used 7100. Please try again in 10.86s.";
        let s = scrub_account_ids(groq);
        assert!(!s.contains("org_01"), "{s}");
        assert!(s.contains("organization `[id]`") && s.contains("openai/gpt-oss-120b") && s.contains("Limit 8000") && s.contains("10.86s."), "{s}");
        let s = scrub_account_ids("Function 'abc' not found for account '3f2a9c1e-8b7d-4e6f-9a0b-1c2d3e4f5a6b'");
        assert_eq!(s, "Function 'abc' not found for account '[id]'");
        let s = scrub_account_ids("Quota exceeded for quota metric 'Generate requests' of service for consumer 'project_number:123456789012'.");
        assert!(!s.contains("123456789012"), "{s}");
        assert!(!scrub_account_ids("signed in as someone@example.com").contains("example.com"));
        let s = scrub_account_ids("You exceeded your current quota for project proj_Ab12Cd34Ef56 (org-XyZ987abc123).");
        assert!(!s.contains("Ab12Cd34") && !s.contains("XyZ987"), "{s}");
        // nothing to remove
        let plain = "HTTP 404: model `llama-3.3-70b-versatile` does not exist or you do not have access to it";
        assert_eq!(scrub_account_ids(plain), plain);
        assert_eq!(scrub_account_ids("Your organization's balance is too low"), "Your organization's balance is too low");
    }

    #[test]
    fn scrubbed_error_keeps_kind_and_delay() {
        let e = ProviderError::RateLimited { retry_after_ms: Some(5), message: "org org_1234567890 slow".into() }.scrubbed();
        assert!(matches!(e, ProviderError::RateLimited { retry_after_ms: Some(5), ref message } if message == "org [id] slow"), "{e:?}");
    }
}

/// Generic error used by stores, tools, MCP, engine.
#[derive(Debug, thiserror::Error)]
pub enum PmError {
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Other(String),
}

impl PmError {
    pub fn other(m: impl std::fmt::Display) -> Self {
        Self::Other(m.to_string())
    }
}

impl Serialize for PmError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

pub type PmResult<T> = Result<T, PmError>;
