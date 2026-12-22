//! OpenClaw gateway-protocol (v4) adapter for Polymind.
//!
//! `UiServer` serves the vendored OpenClaw Control UI and speaks its WebSocket protocol on top of
//! the Polymind engine, router, store and MCP manager. See `README.md` for composition.

mod changes; // grants, templates, worktrees change events (S2-10)
mod clients; // POLYMIND: devices
mod conn;
mod convert;
mod ctx;
mod frameio; // remote access
mod gate;
mod github;
mod hub;
mod logcap; // POLYMIND: logs
mod methods;
mod policy; // remote access
mod read_gate; // pre-auth read budget (S2-76)
mod remote; // remote access
mod remote_fake; // remote access
mod send;
mod studio_tools; // POLYMIND: studio
mod server;
mod translate;
mod wire;

pub use ctx::{UiConfig, UiCtx, UiDeps, UiExtras, FolderPicker, UrlOpener, AppUpdater, UpdateInfo, UpdateProgressFn}; // POLYMIND: coding (FolderPicker)
pub use gate::UiPermissionGate;
pub use github::{GithubLogin, POLYMIND_CLIENT_ID};
pub use hub::{UiEventHub, OutFrame};
pub use methods::{advertised_methods, EVENTS as ADVERTISED_EVENTS, METHODS as ADVERTISED_METHODS};
pub use server::UiServer;
pub use studio_tools::{document_tools, library_tools}; // POLYMIND: studio
pub use wire::RpcError;
pub use clients::{info_from_connect, register as register_client, ClientGuard, ClientInfo}; // POLYMIND: devices
pub use logcap::{log_buffer, log_layer, note_rpc_error, note_rpc_ok, scrub as scrub_log_text, LogBuffer, LogLayer}; // POLYMIND: logs
pub use frameio::{ChannelIo, ChannelPeer, FrameIo, Inbound}; // remote access
pub use policy::{advertised_for as advertised_for_principal, authorize as authorize_method, classify as classify_method, Class as MethodClass, Principal, TokenBucket}; // remote access
pub use remote::*; // remote access (RemoteControl trait, its data types, NullRemote, RemoteEvents, `codes`)
pub use remote_fake::FakeRemote; // remote access
