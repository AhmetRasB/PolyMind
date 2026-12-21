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
