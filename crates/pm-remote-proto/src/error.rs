//! Error type with stable, machine-readable codes.

use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProtoError {
    // frame
    #[error("frame version is not supported")]
    FrameBadVersion,
    #[error("unknown frame type 0x{0:02x}")]
    FrameUnknownType(u8),
    #[error("frame shorter than the 18 byte header")]
    FrameTooShort,
    #[error("frame larger than the 64 KiB cap")]
    FrameTooLong,
    #[error("frame payload is invalid for its type")]
    FrameBadPayload,
    // tunnel
    #[error("empty tunnel record")]
    TunnelEmptyRecord,
    #[error("unknown tunnel flag bits")]
    TunnelBadFlags,
    #[error("tunnel chunk larger than 60 KiB")]
    TunnelChunkTooLarge,
    #[error("empty non-final tunnel chunk")]
    TunnelEmptyChunk,
    #[error("reassembled message exceeds the limit")]
    TunnelOverflow,
    #[error("reassembler failed earlier and is dead")]
    TunnelDead,
    // noise
    #[error("invalid key material")]
    BadKey,
    #[error("random number generator failed")]
    Rng,
    #[error("noise handshake error: {0}")]
    Handshake(String),
    #[error("handshake not finished")]
    HandshakeNotFinished,
    #[error("remote static key does not match the pinned key")]
    RemoteStaticMismatch,
    #[error("noise decrypt failed (tampered, replayed or out of order)")]
    Decrypt,
    #[error("noise encrypt failed")]
    Encrypt,
    #[error("session is dead")]
    SessionDead,
    #[error("noise message too large")]
    NoiseMessageTooLarge,
    // pairing
    #[error("invalid pairing url: {0}")]
    BadPairingUrl(&'static str),
    // auth
    #[error("invalid signature or key")]
    BadSignature,
    #[error("invalid scope")]
    BadScope,
}

impl ProtoError {
    /// Stable code string (safe to put in logs and to match in other languages).
    pub fn code(&self) -> &'static str {
        match self {
            Self::FrameBadVersion => "FRAME_BAD_VERSION",
            Self::FrameUnknownType(_) => "FRAME_UNKNOWN_TYPE",
            Self::FrameTooShort => "FRAME_TOO_SHORT",
            Self::FrameTooLong => "FRAME_TOO_LONG",
            Self::FrameBadPayload => "FRAME_BAD_PAYLOAD",
            Self::TunnelEmptyRecord => "TUNNEL_EMPTY_RECORD",
            Self::TunnelBadFlags => "TUNNEL_BAD_FLAGS",
            Self::TunnelChunkTooLarge => "TUNNEL_CHUNK_TOO_LARGE",
            Self::TunnelEmptyChunk => "TUNNEL_EMPTY_CHUNK",
            Self::TunnelOverflow => "TUNNEL_OVERFLOW",
            Self::TunnelDead => "TUNNEL_DEAD",
            Self::BadKey => "BAD_KEY",
            Self::Rng => "RNG_FAILED",
            Self::Handshake(_) => "NOISE_HANDSHAKE",
            Self::HandshakeNotFinished => "NOISE_NOT_FINISHED",
            Self::RemoteStaticMismatch => "NOISE_REMOTE_STATIC_MISMATCH",
            Self::Decrypt => "NOISE_DECRYPT",
            Self::Encrypt => "NOISE_ENCRYPT",
            Self::SessionDead => "SESSION_DEAD",
            Self::NoiseMessageTooLarge => "NOISE_MESSAGE_TOO_LARGE",
            Self::BadPairingUrl(_) => "PAIRING_BAD_URL",
            Self::BadSignature => "BAD_SIGNATURE",
            Self::BadScope => "BAD_SCOPE",
        }
    }
}

pub type Result<T> = std::result::Result<T, ProtoError>;
