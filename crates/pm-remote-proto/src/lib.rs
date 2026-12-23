//! pm-remote-proto: the shared protocol and crypto layer for Polymind remote access.
//!
//! One implementation for desktop, iOS and the PWA (WASM). See `docs/REMOTE_ACCESS.md` sections 4 and 5
//! and `README.md` in this crate for the frozen contract.
//!
//! Layers (outermost first): relay [`frame`] -> Noise transport message ([`noise`]) -> tunnel record
//! ([`tunnel`]) -> gateway JSON frame.

#[cfg(all(feature = "test-vectors", not(debug_assertions)))]
compile_error!("feature `test-vectors` uses fixed ephemeral keys and must never be enabled in release builds");

pub mod auth;
pub mod constants;
pub mod error;
pub mod frame;
pub mod names;
pub mod noise;
pub mod pairing;
pub mod scope;
pub mod tunnel;

#[cfg(feature = "wasm")]
pub mod wasm;

#[cfg(test)]
mod vectors;

pub use error::ProtoError;
pub use frame::{CloseReason, Frame, FrameType, Sid};
pub use noise::{Handshake, Pattern, Role, Session, StaticKeypair};
pub use pairing::PairingOffer;
pub use scope::{DeviceGrant, Scope};
pub use tunnel::Reassembler;
