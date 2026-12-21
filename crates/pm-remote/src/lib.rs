//! Polymind remote access, desktop side (docs/REMOTE_ACCESS.md, piece D).
//!
//! [`RemoteLink`] implements `pm_ui_server::RemoteControl`: account sign-in against the relay, this computer's device
//! identity, the outbound WSS link, pairing of phones, and the phone sessions that run the unchanged gateway protocol
//! through the end-to-end encrypted tunnel. Nothing here touches the network until the user signs in and switches
//! remote access on.

mod api;
mod control;
mod core;
mod identity;
mod link;
mod pairing;
mod session;

pub use api::{normalize_relay_url, ApiError, RelayApi};
pub use control::RemoteLink;
pub use core::{LinkOptions, DEFAULT_RELAY_URL};
pub use identity::SECRET_PROVIDER;
