//! Frame helpers, RPC error type and lenient parameter accessors.

use pm_types::PmError;
use serde_json::{json, Map, Value};

/// Error answered to a request (`res` frame with `ok:false`).
#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
    pub retryable: Option<bool>,
    pub retry_after_ms: Option<u64>,
}

pub type RpcResult = Result<Value, RpcError>;

impl RpcError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.to_string(), message: message.into(), details: None, retryable: None, retry_after_ms: None }
    }
    /// The default code: bad params, unknown method, conflicts.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("INVALID_REQUEST", message)
    }
    pub fn unavailable(message: impl Into<String>) -> Self {
        let mut e = Self::new("UNAVAILABLE", message);
        e.retryable = Some(true);
        e
    }
    pub fn unknown_method(method: &str) -> Self {
        Self::invalid(format!("unknown method: {method}"))
    }
    pub fn with_details(mut self, d: Value) -> Self {
        self.details = Some(d);
        self
    }
    pub fn with_detail_code(self, code: &str) -> Self {
        self.with_details(json!({ "code": code, "reason": code }))
    }

    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("code".into(), Value::String(self.code.clone()));
        m.insert("message".into(), Value::String(if self.message.is_empty() { "error".into() } else { self.message.clone() }));
        if let Some(d) = &self.details {
            m.insert("details".into(), d.clone());
        }
        if let Some(r) = self.retryable {
            m.insert("retryable".into(), Value::Bool(r));
        }
        if let Some(r) = self.retry_after_ms {
            m.insert("retryAfterMs".into(), json!(r));
        }
        Value::Object(m)
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl From<PmError> for RpcError {
    fn from(e: PmError) -> Self {
        match e {
            // a chat deleted meanwhile: the same code as a call that comes after the delete, without the internal id
            PmError::NotFound(m) if m.starts_with("session ") => RpcError::invalid("session not found").with_detail_code("session_not_found"),
            PmError::NotFound(m) => RpcError::invalid(format!("not found: {m}")),
            other => RpcError::invalid(other.to_string()),
        }
    }
}

impl From<serde_json::Error> for RpcError {
    fn from(e: serde_json::Error) -> Self {
        RpcError::invalid(format!("invalid params: {e}"))
    }
}

pub fn res_ok(id: &str, payload: Value) -> String {
    json!({ "type": "res", "id": id, "ok": true, "payload": payload }).to_string()
}

pub fn res_err(id: &str, err: &RpcError) -> String {
    json!({ "type": "res", "id": id, "ok": false, "error": err.to_value() }).to_string()
}

pub fn event_frame(event: &str, payload: &Value) -> String {
    json!({ "type": "event", "event": event, "payload": payload }).to_string()
}

// ------------------------------------------------------------ param access

pub fn p_str<'a>(p: &'a Value, k: &str) -> Option<&'a str> {
    p.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}
pub fn p_bool(p: &Value, k: &str) -> Option<bool> {
    p.get(k).and_then(Value::as_bool)
}
pub fn p_u64(p: &Value, k: &str) -> Option<u64> {
    p.get(k).and_then(|v| v.as_u64().or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)))
}
pub fn p_str_list(p: &Value, k: &str) -> Vec<String> {
    p.get(k)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}
/// Present-but-null is distinguishable from absent (patch semantics).
pub fn p_has(p: &Value, k: &str) -> bool {
    p.get(k).is_some()
}

pub fn now() -> i64 {
    pm_types::now_ms()
}
