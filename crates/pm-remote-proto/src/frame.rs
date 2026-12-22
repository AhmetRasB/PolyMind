//! Relay frame codec (binary WebSocket message).
//!
//! ```text
//! byte 0      version = 1
//! byte 1      type
//! bytes 2..18 sid (16 bytes)
//! bytes 18..  payload
//! ```
//! Parsing is strict: bad version, unknown type, short or oversized frames and malformed CLOSE
//! payloads are rejected, never "best effort" accepted.

use crate::constants::{HEADER_LEN, MAX_FRAME, PROTOCOL_VERSION, SID_LEN};
use crate::error::{ProtoError, Result};

/// 16-byte session id (random, one per phone connection). Session-less frames use all zeros.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Sid(pub [u8; SID_LEN]);

impl Sid {
    pub const ZERO: Sid = Sid([0; SID_LEN]);

    pub fn random() -> Result<Sid> {
        let mut b = [0u8; SID_LEN];
        crate::noise::fill_random(&mut b)?;
        Ok(Sid(b))
    }

    pub fn as_bytes(&self) -> &[u8; SID_LEN] {
        &self.0
    }
}

impl std::fmt::Debug for Sid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Sid(")?;
        for b in &self.0[..4] {
            write!(f, "{b:02x}")?;
        }
        write!(f, "..)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FrameType {
    Hello = 0x01,
    Auth = 0x02,
    Open = 0x10,
    Accept = 0x11,
    Data = 0x12,
    Close = 0x13,
    Ping = 0x20,
    Pong = 0x21,
    /// desktop -> relay only; payload is JSON.
    PushHint = 0x30,
}

impl FrameType {
    pub fn from_u8(b: u8) -> Result<Self> {
        Ok(match b {
            0x01 => Self::Hello,
            0x02 => Self::Auth,
            0x10 => Self::Open,
            0x11 => Self::Accept,
            0x12 => Self::Data,
            0x13 => Self::Close,
            0x20 => Self::Ping,
            0x21 => Self::Pong,
            0x30 => Self::PushHint,
            other => return Err(ProtoError::FrameUnknownType(other)),
        })
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Reason byte of a CLOSE frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CloseReason {
    /// Orderly close.
    Normal = 0,
    /// Device or account revoked.
    Revoked = 1,
    /// Authentication failed or missing.
    Unauthorized = 2,
    /// Target desktop/offer unknown, offline or not in the same account.
    NotFound = 3,
    /// Rate limit hit.
    RateLimited = 4,
    /// Protocol violation (bad frame, bad handshake).
    Protocol = 5,
    /// Send queue full / overload (same intent as WebSocket 1013: the peer resyncs).
    Overloaded = 6,
    /// PONG missed or idle timeout.
    Timeout = 7,
    /// Replaced by a newer connection of the same device.
    Replaced = 8,
}

impl CloseReason {
    pub fn from_u8(b: u8) -> Result<Self> {
        Ok(match b {
            0 => Self::Normal,
            1 => Self::Revoked,
            2 => Self::Unauthorized,
            3 => Self::NotFound,
            4 => Self::RateLimited,
            5 => Self::Protocol,
            6 => Self::Overloaded,
            7 => Self::Timeout,
            8 => Self::Replaced,
            _ => return Err(ProtoError::FrameBadPayload),
        })
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Maximum payload of PING/PONG (an optional opaque token).
pub const PING_MAX_PAYLOAD: usize = 32;

#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub ty: FrameType,
    pub sid: Sid,
    pub payload: Vec<u8>,
}

impl std::fmt::Debug for Frame {
    // Payloads can carry handshake bytes or tokens: print only the length.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("ty", &self.ty)
            .field("sid", &self.sid)
            .field("payload_len", &self.payload.len())
            .finish()
    }
}

impl Frame {
    pub fn new(ty: FrameType, sid: Sid, payload: Vec<u8>) -> Self {
        Self { ty, sid, payload }
    }

    pub fn close(sid: Sid, reason: CloseReason) -> Self {
        Self::new(FrameType::Close, sid, vec![reason.as_u8()])
    }

    /// Reason of a CLOSE frame.
    pub fn close_reason(&self) -> Result<CloseReason> {
        if self.ty != FrameType::Close || self.payload.len() != 1 {
            return Err(ProtoError::FrameBadPayload);
        }
        CloseReason::from_u8(self.payload[0])
    }

    fn validate(ty: FrameType, payload: &[u8]) -> Result<()> {
        match ty {
            FrameType::Close => {
                if payload.len() != 1 {
                    return Err(ProtoError::FrameBadPayload);
                }
                CloseReason::from_u8(payload[0])?;
            }
            FrameType::Ping | FrameType::Pong => {
                if payload.len() > PING_MAX_PAYLOAD {
                    return Err(ProtoError::FrameBadPayload);
                }
            }
            // Noise bytes are never empty (an ephemeral key or a 16-byte tag at least).
            FrameType::Open | FrameType::Accept | FrameType::Data => {
                if payload.is_empty() {
                    return Err(ProtoError::FrameBadPayload);
                }
            }
            // HELLO (nonce), AUTH and PUSH_HINT payload formats belong to the relay API contract.
            FrameType::Hello | FrameType::Auth | FrameType::PushHint => {}
        }
        Ok(())
    }

    pub fn encoded_len(&self) -> usize {
        HEADER_LEN + self.payload.len()
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.encoded_len() > MAX_FRAME {
            return Err(ProtoError::FrameTooLong);
        }
        Self::validate(self.ty, &self.payload)?;
        let mut out = Vec::with_capacity(self.encoded_len());
        out.push(PROTOCOL_VERSION);
        out.push(self.ty.as_u8());
        out.extend_from_slice(&self.sid.0);
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Frame> {
        if bytes.len() > MAX_FRAME {
            return Err(ProtoError::FrameTooLong);
        }
        if bytes.len() < HEADER_LEN {
            return Err(ProtoError::FrameTooShort);
        }
        if bytes[0] != PROTOCOL_VERSION {
            return Err(ProtoError::FrameBadVersion);
        }
        let ty = FrameType::from_u8(bytes[1])?;
        let mut sid = [0u8; SID_LEN];
        sid.copy_from_slice(&bytes[2..HEADER_LEN]);
        let payload = &bytes[HEADER_LEN..];
        Self::validate(ty, payload)?;
        Ok(Frame { ty, sid: Sid(sid), payload: payload.to_vec() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sid() -> Sid {
        Sid([7; 16])
    }

    #[test]
    fn round_trip_all_types() {
        for (ty, payload) in [
            (FrameType::Hello, vec![1u8; 32]),
            (FrameType::Auth, b"{}".to_vec()),
            (FrameType::Open, vec![9; 10]),
            (FrameType::Accept, vec![9; 10]),
            (FrameType::Data, vec![0; 1000]),
            (FrameType::Close, vec![CloseReason::Revoked.as_u8()]),
            (FrameType::Ping, vec![]),
            (FrameType::Pong, vec![1, 2, 3]),
            (FrameType::PushHint, b"{\"x\":1}".to_vec()),
        ] {
            let f = Frame::new(ty, sid(), payload);
            let bytes = f.encode().unwrap();
            assert_eq!(bytes[0], 1);
            assert_eq!(bytes[1], ty.as_u8());
            assert_eq!(Frame::decode(&bytes).unwrap(), f);
        }
    }

    #[test]
    fn exact_byte_layout() {
        let f = Frame::new(FrameType::Data, sid(), vec![0xAA, 0xBB]);
        let b = f.encode().unwrap();
        assert_eq!(&b[..2], &[0x01, 0x12]);
        assert_eq!(&b[2..18], &[7u8; 16]);
        assert_eq!(&b[18..], &[0xAA, 0xBB]);
    }

    #[test]
    fn rejects_bad_version_type_length() {
        let good = Frame::new(FrameType::Data, sid(), vec![1]).encode().unwrap();
        let mut b = good.clone();
        b[0] = 2;
        assert_eq!(Frame::decode(&b), Err(ProtoError::FrameBadVersion));
        let mut b = good.clone();
        b[1] = 0x99;
        assert_eq!(Frame::decode(&b), Err(ProtoError::FrameUnknownType(0x99)));
        assert_eq!(Frame::decode(&good[..17]), Err(ProtoError::FrameTooShort));
        assert_eq!(Frame::decode(&[]), Err(ProtoError::FrameTooShort));
        let big = vec![0u8; MAX_FRAME + 1];
        assert_eq!(Frame::decode(&big), Err(ProtoError::FrameTooLong));
    }

    #[test]
    fn frame_cap_is_inclusive_of_header() {
        let ok = Frame::new(FrameType::Data, sid(), vec![0; MAX_FRAME - HEADER_LEN]);
        let bytes = ok.encode().unwrap();
        assert_eq!(bytes.len(), MAX_FRAME);
        assert_eq!(Frame::decode(&bytes).unwrap(), ok);
        let too_big = Frame::new(FrameType::Data, sid(), vec![0; MAX_FRAME - HEADER_LEN + 1]);
        assert_eq!(too_big.encode(), Err(ProtoError::FrameTooLong));
    }

    #[test]
    fn close_payload_is_strict() {
        let mut h = vec![1u8, 0x13];
        h.extend_from_slice(&[0; 16]);
        assert_eq!(Frame::decode(&h), Err(ProtoError::FrameBadPayload)); // empty
        let mut two = h.clone();
        two.extend_from_slice(&[0, 0]);
        assert_eq!(Frame::decode(&two), Err(ProtoError::FrameBadPayload)); // 2 bytes
        let mut unknown = h.clone();
        unknown.push(200);
        assert_eq!(Frame::decode(&unknown), Err(ProtoError::FrameBadPayload)); // unknown reason
        let mut ok = h;
        ok.push(CloseReason::Timeout.as_u8());
        assert_eq!(Frame::decode(&ok).unwrap().close_reason().unwrap(), CloseReason::Timeout);
    }

    #[test]
    fn empty_noise_payloads_rejected() {
        for ty in [0x10u8, 0x11, 0x12] {
            let mut h = vec![1u8, ty];
            h.extend_from_slice(&[0; 16]);
            assert_eq!(Frame::decode(&h), Err(ProtoError::FrameBadPayload));
        }
    }

    #[test]
    fn ping_pong_payload_cap_and_debug_redaction() {
        for ty in [FrameType::Ping, FrameType::Pong] {
            assert!(Frame::new(ty, Sid::ZERO, vec![1; PING_MAX_PAYLOAD]).encode().is_ok());
            assert_eq!(Frame::new(ty, Sid::ZERO, vec![1; PING_MAX_PAYLOAD + 1]).encode(), Err(ProtoError::FrameBadPayload));
            let mut raw = vec![1u8, ty.as_u8()];
            raw.extend_from_slice(&[0; 16]);
            raw.extend_from_slice(&[9; PING_MAX_PAYLOAD + 1]);
            assert_eq!(Frame::decode(&raw), Err(ProtoError::FrameBadPayload));
        }
        // encode applies the same payload rules as decode
        assert_eq!(Frame::new(FrameType::Data, sid(), vec![]).encode(), Err(ProtoError::FrameBadPayload));
        assert_eq!(Frame::new(FrameType::Close, sid(), vec![99]).encode(), Err(ProtoError::FrameBadPayload));
        assert_eq!(Frame::new(FrameType::Data, sid(), vec![1]).close_reason(), Err(ProtoError::FrameBadPayload));
        let secret = Frame::new(FrameType::Auth, Sid([0xab; 16]), b"token-abcdef".to_vec());
        let d = format!("{secret:?}");
        assert!(!d.contains("token") && d.contains("payload_len: 12"), "{d}");
        assert!(!d.contains("abababababababab"), "{d}"); // sid is shortened
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..20_000 {
            let len = (next() % 80) as usize;
            let mut v: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            if len >= 2 && next() % 2 == 0 {
                v[0] = 1; // reach deeper branches
                v[1] = [0x01, 0x02, 0x10, 0x11, 0x12, 0x13, 0x20, 0x21, 0x30][(next() % 9) as usize];
            }
            if let Ok(f) = Frame::decode(&v) {
                // anything accepted must re-encode to the same bytes
                assert_eq!(f.encode().unwrap(), v);
            }
        }
    }
}
