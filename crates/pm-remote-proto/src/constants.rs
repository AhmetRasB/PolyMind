//! Frozen protocol constants (docs/REMOTE_ACCESS.md section 5).

use std::time::Duration;

/// Relay frame version byte.
pub const PROTOCOL_VERSION: u8 = 1;
/// Relay frame header: version (1) + type (1) + sid (16).
pub const HEADER_LEN: usize = 18;
/// Length of a session id.
pub const SID_LEN: usize = 16;
/// Maximum size of one relay frame (one binary WebSocket message), header included: 64 KiB.
pub const MAX_FRAME: usize = 64 * 1024;
/// Maximum payload of one relay frame.
pub const MAX_FRAME_PAYLOAD: usize = MAX_FRAME - HEADER_LEN;

/// Noise per-message limit (ciphertext incl. 16-byte tag).
pub const NOISE_MAX_MESSAGE: usize = 65_535;
/// Poly1305 tag length.
pub const NOISE_TAG_LEN: usize = 16;
/// Maximum plaintext of one Noise transport message.
pub const NOISE_MAX_PLAINTEXT: usize = NOISE_MAX_MESSAGE - NOISE_TAG_LEN;

/// Maximum chunk bytes inside one tunnel record (60 KiB). Record = 1 flag byte + chunk.
pub const TUNNEL_CHUNK: usize = 60 * 1024;
/// Maximum reassembled gateway message for a remote device: 8 MiB.
pub const REMOTE_MAX_MESSAGE: usize = 8 * 1024 * 1024;
/// Reassembled limit of the local loopback server (`MAX_PAYLOAD`), for reference only: it is NOT used
/// on the relay path.
pub const LOCAL_MAX_MESSAGE: usize = 25 * 1024 * 1024;
/// Tunnel flag bit 0: more chunks follow.
pub const FLAG_MORE: u8 = 0x01;

/// Relay sends PING this often.
pub const PING_INTERVAL: Duration = Duration::from_secs(30);
/// PONG must arrive within this time after a PING.
pub const PONG_DEADLINE: Duration = Duration::from_secs(10);
/// A session silent for this long is closed.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Reconnect backoff bounds (exponential with jitter).
pub const RECONNECT_BACKOFF_MIN: Duration = Duration::from_secs(1);
pub const RECONNECT_BACKOFF_MAX: Duration = Duration::from_secs(60);
/// Pairing offer lifetime and attempt limit.
pub const PAIR_OFFER_TTL: Duration = Duration::from_secs(5 * 60);
pub const PAIR_MAX_FAILED_ATTEMPTS: u32 = 5;
/// Concurrent phone sessions multiplexed on one desktop socket.
pub const MAX_PHONE_SESSIONS_PER_DESKTOP: usize = 8;

/// Noise prologue mixed into every handshake (domain separation, versioned).
pub const NOISE_PROLOGUE: &[u8] = b"polymind-remote/v1";
/// Noise pattern strings.
pub const PATTERN_XX_PSK3: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s";
pub const PATTERN_IK: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
pub const PATTERN_XX: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";

/// Pairing.
pub const PAIR_ID_LEN: usize = 16;
pub const PSK_LEN: usize = 32;
pub const KEY_LEN: usize = 32;
pub const SHORT_CODE_LEN: usize = 10;
/// Unambiguous short-code alphabet (no 0, 1, O, I, L): 31 symbols.
pub const SHORT_CODE_ALPHABET: &[u8; 31] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
