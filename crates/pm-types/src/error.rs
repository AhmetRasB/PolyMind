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

/// Prefixes of API keys and tokens (a key fragment in an error text is replaced as a whole).
const KEY_PREFIXES: &[&str] = &[
    "sk-", "sk_", "pk-", "pk_", "rk_", "gsk_", "xai-", "hf_", "nvapi-", "r8_", "csk-", "pplx-", "fw_", "ghp_", "gho_", "ghu_", "ghs_",
    "github_pat_", "glpat-", "aiza",
];
/// Words in a link that point at a billing, plan or payment page; such links are replaced by `[link]`.
const BILLING_LINK_WORDS: &[&str] =
    &["billing", "pricing", "/plans", "/plan/", "upgrade", "credit", "payment", "checkout", "subscri", "purchase", "topup", "top-up"];

fn looks_like_key(t: &str) -> bool {
    let lower = t.to_ascii_lowercase();
    KEY_PREFIXES.iter().any(|p| lower.strip_prefix(p).is_some_and(|rest| !rest.is_empty() && rest.chars().any(|c| c.is_ascii_alphanumeric())))
}

/// A link that starts at `i` (`http://` or `https://`): its end index.
fn link_end(chars: &[char], i: usize) -> Option<usize> {
    let starts = |p: &str| p.chars().enumerate().all(|(k, c)| chars.get(i + k).is_some_and(|x| x.eq_ignore_ascii_case(&c)));
    if !(starts("https://") || starts("http://")) {
        return None;
    }
    let mut j = i;
    while j < chars.len() && !chars[j].is_whitespace() && !matches!(chars[j], '"' | '\'' | '`' | '<' | '>' | ')' | ']' | '}' | ',') {
        j += 1;
    }
    // a sentence-ending dot is not part of the link
    while j > i && chars[j - 1] == '.' {
        j -= 1;
    }
    Some(j)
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

/// Remove account, organisation and project identifiers, e-mail addresses, API key fragments and billing links from a
/// provider's error text ("Rate limit reached for model `x` in organization `org_01abc…`" → "… in organization `[id]`",
/// "Incorrect API key provided: sk-proj-****abcd" → "… provided: [key]", "see https://…/billing" → "see [link]"). Model
/// names, numbers such as limits, other links and plain words are kept.
pub fn scrub_account_ids(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    // tokens left that still count as "right after an account word"
    let mut context = 0u8;
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = link_end(&chars, i) {
            let link: String = chars[i..end].iter().collect::<String>().to_ascii_lowercase();
            if BILLING_LINK_WORDS.iter().any(|w| link.contains(w)) {
                out.push_str("[link]");
                i = end;
                context = 0;
                continue;
            }
        }
        // a masked key ("****abcd", "...wxyz" after a key prefix) or a run of stars with a tail
        if chars[i] == '*' && chars[i..].iter().take_while(|c| **c == '*').count() >= 3 {
            while i < chars.len() && chars[i] == '*' {
                i += 1;
            }
            let from = i;
            while i < chars.len() && is_id_char(chars[i]) {
                i += 1;
            }
            while i > from && chars[i - 1] == '.' {
                i -= 1;
            }
            out.push_str("[key]");
            continue;
        }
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
        if looks_like_key(core) {
            out.push_str("[key]");
            // the masked rest of the same key ("sk-proj-****abcd")
            i = start + core.len();
            let from = i;
            while i < chars.len() && (chars[i] == '*' || is_id_char(chars[i])) {
                i += 1;
            }
            // a sentence-ending dot is not part of the key
            while i > from && chars[i - 1] == '.' {
                i -= 1;
            }
            context = 0;
            continue;
        }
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

/// Why a sign-in CLI cannot be used, read from its own output: `"sign_in_again"` (its login expired) or
/// `"not_eligible"` (the service does not serve this account's tier). `None` when the text says neither, for example a
/// plain "not logged in".
pub fn cli_sign_in_problem(text: &str) -> Option<&'static str> {
    let l = text.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| l.contains(n));
    if has(&[
        "ineligibletier",
        "ineligible tier",
        "ineligible_tier",
        "not eligible",
        "not available for your account",
        "not available for this account",
        "isn't available for your account",
        "not supported for your account",
    ]) {
        return Some(CLI_NOT_ELIGIBLE);
    }
    if has(&[
        "reached its time limit",
        "login has expired",
        "login expired",
        "session has expired",
        "session expired",
        "token has expired",
        "token expired",
        "credentials have expired",
        "run /login",
        "log in again",
        "login again",
        "sign in again",
        "re-authenticate",
        "reauthenticate",
        "invalid_grant",
    ]) {
        return Some(CLI_SIGN_IN_AGAIN);
    }
    None
}

/// [`cli_sign_in_problem`]: the login expired.
pub const CLI_SIGN_IN_AGAIN: &str = "sign_in_again";
/// [`cli_sign_in_problem`]: the account's tier is not served.
pub const CLI_NOT_ELIGIBLE: &str = "not_eligible";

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
    fn removes_key_fragments_and_billing_links() {
        let s = scrub_account_ids("Incorrect API key provided: sk-proj-****************************abcd. You can find your API key at https://platform.example.com/account/api-keys.");
        assert!(!s.contains("abcd") && !s.contains("sk-proj"), "{s}");
        assert!(s.contains("provided: [key]."), "{s}");
        let s = scrub_account_ids("Invalid API Key gsk_Ab12Cd34Ef56Gh78.");
        assert_eq!(s, "Invalid API Key [key].");
        let s = scrub_account_ids("API key not valid: AIzaSyA1b2C3d4E5f6G7h8 (key ...wxyz9 is expired)");
        assert!(!s.contains("AIza") && s.contains("[key]"), "{s}");
        let s = scrub_account_ids("key sk-or-v1-abc123...ef45 rejected; masked ***ef45");
        assert!(!s.contains("abc123") && !s.contains("ef45"), "{s}");
        let s = scrub_account_ids("You exceeded your current quota, please check your plan and billing details: https://platform.example.com/docs/guides/error-codes/api-errors and https://platform.example.com/account/billing.");
        assert!(!s.contains("/account/billing") && s.contains("[link]."), "{s}");
        // a docs link stays
        assert!(s.contains("https://platform.example.com/docs/guides/error-codes/api-errors"), "{s}");
        let s = scrub_account_ids("Insufficient credits. Add more at https://example.ai/settings/credits or upgrade (https://example.ai/pricing)");
        assert!(!s.contains("example.ai"), "{s}");
        assert!(s.contains("at [link] or upgrade ([link])"), "{s}");
        // model ids that start like nothing key-shaped stay
        let plain = "model `gemma-4-31b-it` is not available for this key";
        assert_eq!(scrub_account_ids(plain), plain);
    }

    #[test]
    fn cli_sign_in_problems_are_told_apart() {
        assert_eq!(cli_sign_in_problem("API Error: 401 Your login reached its time limit. Please run /login"), Some(CLI_SIGN_IN_AGAIN));
        assert_eq!(cli_sign_in_problem("Error: OAuth token has expired"), Some(CLI_SIGN_IN_AGAIN));
        assert_eq!(cli_sign_in_problem("{\"reason\":\"INELIGIBLE_TIER\"} ineligibleTier"), Some(CLI_NOT_ELIGIBLE));
        assert_eq!(cli_sign_in_problem("This service is not available for your account."), Some(CLI_NOT_ELIGIBLE));
        assert_eq!(cli_sign_in_problem("Not logged in"), None);
        assert_eq!(cli_sign_in_problem("rate limited"), None);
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
