//! pm-relay: the Polymind remote-access relay (see docs/REMOTE_ACCESS.md).
//!
//! The relay routes opaque, end-to-end encrypted bytes between a desktop and its paired phones. It
//! also runs the small account service (GitHub device flow, email codes, terms, device registry,
//! pairing offers). It never sees plaintext and never stores provider keys or chat content.

pub mod account;
pub mod app;
pub mod auth;
pub mod config;
pub mod db;
pub mod devices;
pub mod error;
pub mod github;
pub mod janitor;
pub mod limits;
pub mod mailer;
pub mod obs;
pub mod offers;
pub mod session;
pub mod util;
pub mod ws;

pub use app::{router, serve, AppState};
pub use config::Config;
