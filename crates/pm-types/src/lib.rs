//! Polymind shared contract.
//!
//! Every crate in the workspace talks to every other crate ONLY through the
//! types and traits in this crate. The desktop UI mirrors these types in
//! `apps/desktop/src/lib/types.ts` (camelCase JSON).
//!
//! JSON conventions (keep in sync with TS):
//! - structs: `#[serde(rename_all = "camelCase")]`
//! - enums with data: internally tagged `"type"`, variant names snake_case,
//!   variant fields camelCase.
//! - plain enums: snake_case strings.
//! - timestamps: i64 unix milliseconds.

pub mod error;
pub mod event;
pub mod gateway;
pub mod media;
pub mod message;
pub mod model;
pub mod permission;
pub mod provider;
pub mod router;
pub mod session;
pub mod store;
pub mod tool;
pub mod usage_ctx;

#[cfg(test)]
mod tests;

pub use error::*;
pub use event::*;
pub use gateway::*;
pub use media::*;
pub use message::*;
pub use model::*;
pub use permission::*;
pub use provider::*;
pub use router::*;
pub use session::*;
pub use store::*;
pub use tool::*;

pub use async_trait::async_trait;
pub use tokio_util::sync::CancellationToken;

/// Current unix time in milliseconds.
pub fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// New random id (uuid v4, simple form).
pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
