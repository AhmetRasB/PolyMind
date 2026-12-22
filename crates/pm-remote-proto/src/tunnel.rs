//! Tunnel records (inside Noise plaintext): `[flags u8][chunk bytes]`, flags bit 0 = more chunks follow.
//! One gateway JSON message is split into chunks of at most 60 KiB.

use zeroize::Zeroize;

use crate::constants::{FLAG_MORE, REMOTE_MAX_MESSAGE, TUNNEL_CHUNK};
use crate::error::{ProtoError, Result};

/// Split a message into tunnel records. An empty message yields one record `[0x00]`.
pub fn chunk_message(msg: &[u8]) -> Vec<Vec<u8>> {
    if msg.is_empty() {
        return vec![vec![0]];
    }
    let n = msg.len().div_ceil(TUNNEL_CHUNK);
    msg.chunks(TUNNEL_CHUNK)
        .enumerate()
        .map(|(i, c)| {
            let mut rec = Vec::with_capacity(1 + c.len());
            rec.push(if i + 1 < n { FLAG_MORE } else { 0 });
            rec.extend_from_slice(c);
            rec
        })
        .collect()
}

/// Bounded reassembler. Memory never exceeds `limit` (+ one in-flight record owned by the caller):
/// the buffer grows geometrically but its capacity is capped at `limit`.
/// After any error it is dead: further pushes fail with `TunnelDead`.
///
/// The buffer holds decrypted gateway plaintext, so it is wiped when it is dropped, when it grows
/// (the old allocation) and when the reassembler fails, and `Debug` prints only its length.
pub struct Reassembler {
    limit: usize,
    buf: Vec<u8>,
    dead: bool,
}

impl std::fmt::Debug for Reassembler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reassembler")
            .field("limit", &self.limit)
            .field("buffered", &self.buf.len())
            .field("dead", &self.dead)
            .finish()
    }
}

impl Drop for Reassembler {
    fn drop(&mut self) {
        self.buf.zeroize();
    }
}

impl Default for Reassembler {
    fn default() -> Self {
        Self::new(REMOTE_MAX_MESSAGE)
    }
}

impl Reassembler {
    pub fn new(limit: usize) -> Self {
        Self { limit, buf: Vec::new(), dead: false }
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn is_dead(&self) -> bool {
        self.dead
    }

    /// Bytes buffered for the message in progress.
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }

    fn fail(&mut self, e: ProtoError) -> ProtoError {
        self.dead = true;
        self.buf.zeroize();
        self.buf = Vec::new();
        e
    }

    /// Make room for `needed` bytes (`needed <= limit`, checked by the caller). Doubles the capacity
    /// but never past `limit`, and wipes the old allocation instead of letting `realloc` free it.
    fn reserve_for(&mut self, needed: usize) {
        if needed <= self.buf.capacity() {
            return;
        }
        let new_cap = needed.max(self.buf.capacity().saturating_mul(2)).min(self.limit);
        let mut grown = Vec::with_capacity(new_cap);
        grown.extend_from_slice(&self.buf);
        self.buf.zeroize();
        self.buf = grown;
    }

    /// Feed one record. Returns `Some(message)` when the final chunk arrived.
    pub fn push(&mut self, record: &[u8]) -> Result<Option<Vec<u8>>> {
        if self.dead {
            return Err(ProtoError::TunnelDead);
        }
        let Some((&flags, chunk)) = record.split_first() else {
            return Err(self.fail(ProtoError::TunnelEmptyRecord));
        };
        if flags & !FLAG_MORE != 0 {
            return Err(self.fail(ProtoError::TunnelBadFlags));
        }
        if chunk.len() > TUNNEL_CHUNK {
            return Err(self.fail(ProtoError::TunnelChunkTooLarge));
        }
        let more = flags & FLAG_MORE != 0;
        if more && chunk.is_empty() {
            return Err(self.fail(ProtoError::TunnelEmptyChunk));
        }
        let needed = self.buf.len() + chunk.len();
        if needed > self.limit {
            return Err(self.fail(ProtoError::TunnelOverflow));
        }
        self.reserve_for(needed);
        self.buf.extend_from_slice(chunk);
        if more {
            Ok(None)
        } else {
            Ok(Some(std::mem::take(&mut self.buf)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pseudo(n: usize) -> Vec<u8> {
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                (s >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn five_mib_round_trip() {
        let msg = pseudo(5 * 1024 * 1024);
        let recs = chunk_message(&msg);
        assert_eq!(recs.len(), (5 * 1024 * 1024usize).div_ceil(TUNNEL_CHUNK));
        assert!(recs.iter().all(|r| r.len() <= 1 + TUNNEL_CHUNK));
        assert!(recs[..recs.len() - 1].iter().all(|r| r[0] == FLAG_MORE));
        assert_eq!(recs.last().unwrap()[0], 0);
        let mut r = Reassembler::default();
        let mut out = None;
        for rec in &recs {
            out = r.push(rec).unwrap();
        }
        assert_eq!(out.unwrap(), msg);
        assert_eq!(r.buffered(), 0);
    }

    #[test]
    fn boundaries() {
        for n in [0usize, 1, TUNNEL_CHUNK - 1, TUNNEL_CHUNK, TUNNEL_CHUNK + 1, 2 * TUNNEL_CHUNK] {
            let msg = pseudo(n);
            let mut r = Reassembler::default();
            let mut out = None;
            for rec in chunk_message(&msg) {
                out = r.push(&rec).unwrap();
            }
            assert_eq!(out.unwrap(), msg, "n={n}");
        }
        assert_eq!(chunk_message(&[]), vec![vec![0u8]]);
        assert_eq!(chunk_message(&vec![1; TUNNEL_CHUNK]).len(), 1);
    }

    #[test]
    fn multiple_messages_in_sequence() {
        let mut r = Reassembler::default();
        for n in [10usize, 100_000, 3] {
            let msg = pseudo(n);
            let mut out = None;
            for rec in chunk_message(&msg) {
                out = r.push(&rec).unwrap();
            }
            assert_eq!(out.unwrap(), msg);
        }
    }

    #[test]
    fn overflow_errors_and_stays_dead() {
        let limit = 3 * TUNNEL_CHUNK;
        let mut r = Reassembler::new(limit);
        let recs = chunk_message(&pseudo(limit + 1));
        let mut err = None;
        for rec in &recs {
            if let Err(e) = r.push(rec) {
                err = Some(e);
                break;
            }
        }
        assert_eq!(err, Some(ProtoError::TunnelOverflow));
        assert!(r.is_dead());
        assert_eq!(r.buffered(), 0);
        assert_eq!(r.push(&[0, 1]), Err(ProtoError::TunnelDead));
    }

    #[test]
    fn exactly_at_limit_is_ok() {
        let limit = 2 * TUNNEL_CHUNK;
        let mut r = Reassembler::new(limit);
        let msg = pseudo(limit);
        let mut out = None;
        for rec in chunk_message(&msg) {
            out = r.push(&rec).unwrap();
        }
        assert_eq!(out.unwrap(), msg);
    }

    #[test]
    fn memory_is_bounded_by_limit() {
        // An endless stream of "more" chunks must fail before buffering beyond the limit.
        let limit = 10 * TUNNEL_CHUNK;
        let mut r = Reassembler::new(limit);
        let mut rec = vec![FLAG_MORE];
        rec.extend(vec![0u8; TUNNEL_CHUNK]);
        let mut n = 0;
        loop {
            match r.push(&rec) {
                Ok(None) => n += 1,
                Err(ProtoError::TunnelOverflow) => break,
                other => panic!("unexpected {other:?}"),
            }
            assert!(r.buffered() <= limit);
        }
        assert_eq!(n, 10);
    }

    #[test]
    fn capacity_never_exceeds_limit() {
        // 8 MiB is not a power-of-two multiple of the chunk size: plain doubling would reserve ~15.7 MB.
        let limit = REMOTE_MAX_MESSAGE;
        let mut r = Reassembler::new(limit);
        let mut rec = vec![FLAG_MORE];
        rec.extend(vec![7u8; TUNNEL_CHUNK]);
        while r.buffered() + TUNNEL_CHUNK <= limit {
            assert_eq!(r.push(&rec).unwrap(), None);
            assert!(r.buf.capacity() <= limit, "capacity {} > limit {limit}", r.buf.capacity());
        }
        let rest = limit - r.buffered();
        let mut last = vec![0u8];
        last.extend(vec![7u8; rest]);
        let msg = r.push(&last).unwrap().unwrap();
        assert_eq!(msg.len(), limit);
        assert!(msg.capacity() <= limit);
        assert!(msg.iter().all(|&b| b == 7));
    }

    #[test]
    fn debug_does_not_print_plaintext() {
        let mut r = Reassembler::default();
        r.push(&[FLAG_MORE, b's', b'e', b'c', b'r', b'e', b't']).unwrap();
        let d = format!("{r:?}");
        assert!(d.contains("buffered: 6"), "{d}");
        assert!(!d.contains("115"), "{d}"); // b's' as a decimal byte
    }

    #[test]
    fn strict_record_validation() {
        assert_eq!(Reassembler::default().push(&[]), Err(ProtoError::TunnelEmptyRecord));
        assert_eq!(Reassembler::default().push(&[0x02, 1]), Err(ProtoError::TunnelBadFlags));
        assert_eq!(Reassembler::default().push(&[0x80]), Err(ProtoError::TunnelBadFlags));
        assert_eq!(Reassembler::default().push(&[FLAG_MORE]), Err(ProtoError::TunnelEmptyChunk));
        let mut big = vec![0u8];
        big.extend(vec![0; TUNNEL_CHUNK + 1]);
        assert_eq!(Reassembler::default().push(&big), Err(ProtoError::TunnelChunkTooLarge));
        // a final empty chunk after more-chunks is fine
        let mut r = Reassembler::default();
        assert_eq!(r.push(&[FLAG_MORE, 1, 2]).unwrap(), None);
        assert_eq!(r.push(&[0]).unwrap(), Some(vec![1, 2]));
    }

    #[test]
    fn random_records_never_panic() {
        let mut s = 42u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for _ in 0..5_000 {
            let mut r = Reassembler::new(1000);
            for _ in 0..5 {
                let len = (next() % 200) as usize;
                let v: Vec<u8> = (0..len).map(|_| next() as u8).collect();
                let _ = r.push(&v);
            }
        }
    }
}
