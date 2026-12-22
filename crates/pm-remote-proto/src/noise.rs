//! Noise wrappers around `snow`.
//!
//! * pairing: `Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s` (psk from the QR code)
//! * reconnect: `Noise_IK_25519_ChaChaPoly_BLAKE2s` (phone pins the desktop static key)
//! * short-code pairing (no psk): `Noise_XX_25519_ChaChaPoly_BLAKE2s`, confirmed by the 6-digit
//!   comparison number
//!
//! All handshakes mix [`NOISE_PROLOGUE`] so a transcript cannot be reused in another context.
//! Key material is zeroized on drop. Randomness comes from `getrandom` 0.2 (OS RNG natively,
//! `crypto.getRandomValues` on wasm), supplied to `snow` through a small resolver so that the
//! wasm build needs no `--cfg` flags.

use snow::params::{DHChoice, NoiseParams};
use snow::resolvers::{BoxedCryptoResolver, CryptoResolver, DefaultResolver};
use snow::types::{Cipher, Dh, Hash, Random};
use snow::{Builder, HandshakeState, TransportState};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::constants::*;
use crate::error::{ProtoError, Result};
use crate::tunnel::{chunk_message, Reassembler};

/// Fill `buf` from the OS CSPRNG.
pub fn fill_random(buf: &mut [u8]) -> Result<()> {
    getrandom::getrandom(buf).map_err(|_| ProtoError::Rng)
}

struct OsRandom;
impl Random for OsRandom {
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> std::result::Result<(), snow::Error> {
        getrandom::getrandom(dest).map_err(|_| snow::Error::Rng)
    }
}

struct PmResolver(DefaultResolver);
impl CryptoResolver for PmResolver {
    fn resolve_rng(&self) -> Option<Box<dyn Random>> {
        Some(Box::new(OsRandom))
    }
    fn resolve_dh(&self, c: &DHChoice) -> Option<Box<dyn Dh>> {
        self.0.resolve_dh(c)
    }
    fn resolve_hash(&self, c: &snow::params::HashChoice) -> Option<Box<dyn Hash>> {
        self.0.resolve_hash(c)
    }
    fn resolve_cipher(&self, c: &snow::params::CipherChoice) -> Option<Box<dyn Cipher>> {
        self.0.resolve_cipher(c)
    }
}

fn resolver() -> BoxedCryptoResolver {
    Box::new(PmResolver(DefaultResolver))
}

fn snow_err(e: snow::Error) -> ProtoError {
    ProtoError::Handshake(e.to_string())
}

/// X25519 static keypair. The private half is zeroized on drop and never printed.
#[derive(Clone, ZeroizeOnDrop)]
pub struct StaticKeypair {
    private: [u8; KEY_LEN],
    #[zeroize(skip)]
    public: [u8; KEY_LEN],
}

impl std::fmt::Debug for StaticKeypair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StaticKeypair(public={}, private=<redacted>)", crate::pairing::b64url(&self.public))
    }
}

impl StaticKeypair {
    pub fn generate() -> Result<Self> {
        let mut sk = Zeroizing::new([0u8; KEY_LEN]);
        fill_random(&mut sk[..])?;
        Self::from_private(&sk)
    }

    /// Rebuild a keypair from the 32-byte private key (the public key is derived).
    pub fn from_private(private: &[u8; KEY_LEN]) -> Result<Self> {
        let mut dh = DefaultResolver.resolve_dh(&DHChoice::Curve25519).ok_or(ProtoError::BadKey)?;
        dh.set(private);
        let mut public = [0u8; KEY_LEN];
        public.copy_from_slice(dh.pubkey());
        Ok(Self { private: *private, public })
    }

    /// Serialized form for storage: the 32-byte private key. Treat as a secret (keychain / IndexedDB
    /// non-extractable wrapping is the caller's job).
    pub fn private_bytes(&self) -> Zeroizing<[u8; KEY_LEN]> {
        Zeroizing::new(self.private)
    }

    pub fn public_bytes(&self) -> [u8; KEY_LEN] {
        self.public
    }

    pub fn public_b64url(&self) -> String {
        crate::pairing::b64url(&self.public)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    /// Pairing with the QR psk.
    XXpsk3,
    /// Reconnect; the initiator pins the responder's static key.
    IK,
    /// Short-code pairing without psk (needs the comparison number check).
    XX,
}

impl Pattern {
    pub fn name(self) -> &'static str {
        match self {
            Pattern::XXpsk3 => PATTERN_XX_PSK3,
            Pattern::IK => PATTERN_IK,
            Pattern::XX => PATTERN_XX,
        }
    }
    fn params(self) -> NoiseParams {
        // The constants are valid pattern strings (covered by tests).
        self.name().parse().expect("valid noise pattern")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Initiator,
    Responder,
}

/// Optional knobs; `Default` is what production code uses.
#[derive(Default)]
struct Extra<'a> {
    #[allow(dead_code)]
    fixed_ephemeral: Option<&'a [u8; KEY_LEN]>,
}

/// An in-progress handshake. Any error kills it (`is_dead`): create a new one to retry.
pub struct Handshake {
    state: Option<HandshakeState>,
    pattern: Pattern,
    role: Role,
    pinned_remote: Option<[u8; KEY_LEN]>,
    dead: bool,
}

impl Handshake {
    /// Initiator side (the phone).
    ///
    /// * `XXpsk3`: `psk` required; pass `pin_remote` = desktop static key from the QR so the handshake
    ///   fails if the relay swapped keys.
    /// * `IK`: `remote_static` required (the pinned desktop key); `psk` must be `None`.
    /// * `XX`: neither.
    pub fn initiator(
        pattern: Pattern,
        local: &StaticKeypair,
        remote_static: Option<&[u8; KEY_LEN]>,
        psk: Option<&[u8; PSK_LEN]>,
    ) -> Result<Self> {
        Self::build(Role::Initiator, pattern, local, remote_static, psk, Extra::default())
    }

    /// Responder side (the desktop).
    pub fn responder(pattern: Pattern, local: &StaticKeypair, psk: Option<&[u8; PSK_LEN]>) -> Result<Self> {
        Self::build(Role::Responder, pattern, local, None, psk, Extra::default())
    }

    /// Test vectors only: fixed ephemeral key. Not compiled into release builds.
    #[cfg(any(test, feature = "test-vectors"))]
    pub fn with_fixed_ephemeral(
        role: Role,
        pattern: Pattern,
        local: &StaticKeypair,
        remote_static: Option<&[u8; KEY_LEN]>,
        psk: Option<&[u8; PSK_LEN]>,
        ephemeral_private: &[u8; KEY_LEN],
    ) -> Result<Self> {
        Self::build(role, pattern, local, remote_static, psk, Extra { fixed_ephemeral: Some(ephemeral_private) })
    }

    fn build(
        role: Role,
        pattern: Pattern,
        local: &StaticKeypair,
        remote_static: Option<&[u8; KEY_LEN]>,
        psk: Option<&[u8; PSK_LEN]>,
        extra: Extra<'_>,
    ) -> Result<Self> {
        match (pattern, psk.is_some()) {
            (Pattern::XXpsk3, false) | (Pattern::IK, true) | (Pattern::XX, true) => return Err(ProtoError::BadKey),
            _ => {}
        }
        if pattern == Pattern::IK && role == Role::Initiator && remote_static.is_none() {
            return Err(ProtoError::BadKey);
        }
        let mut b = Builder::with_resolver(pattern.params(), resolver())
            .prologue(NOISE_PROLOGUE)
            .map_err(snow_err)?;
        b = b.local_private_key(&local.private).map_err(snow_err)?;
        if let Some(p) = psk {
            b = b.psk(3, p).map_err(snow_err)?;
        }
        // IK: snow needs the remote static up front. XX*: we pin it ourselves after the handshake read.
        let mut pinned_remote = None;
        if let Some(rs) = remote_static {
            if pattern == Pattern::IK {
                b = b.remote_public_key(rs).map_err(snow_err)?;
            } else {
                pinned_remote = Some(*rs);
            }
        }
        #[cfg(any(test, feature = "test-vectors"))]
        if let Some(e) = extra.fixed_ephemeral {
            b = b.fixed_ephemeral_key_for_testing_only(e);
        }
        #[cfg(not(any(test, feature = "test-vectors")))]
        let _ = &extra;
        let state = match role {
            Role::Initiator => b.build_initiator(),
            Role::Responder => b.build_responder(),
        }
        .map_err(snow_err)?;
        Ok(Self { state: Some(state), pattern, role, pinned_remote, dead: false })
    }

    pub fn pattern(&self) -> Pattern {
        self.pattern
    }
    pub fn role(&self) -> Role {
        self.role
    }
    pub fn is_dead(&self) -> bool {
        self.dead
    }

    fn st(&mut self) -> Result<&mut HandshakeState> {
        if self.dead {
            return Err(ProtoError::SessionDead);
        }
        self.state.as_mut().ok_or(ProtoError::SessionDead)
    }

    fn kill<T>(&mut self, e: ProtoError) -> Result<T> {
        self.dead = true;
        self.state = None;
        Err(e)
    }

    /// Whether it is this side's turn to call [`write_message`](Self::write_message).
    pub fn is_my_turn(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s.is_my_turn())
    }

    pub fn is_finished(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s.is_handshake_finished())
    }

    /// Produce the next handshake message (carrying `payload`, which may be empty).
    pub fn write_message(&mut self, payload: &[u8]) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; NOISE_MAX_MESSAGE];
        let r = self.st()?.write_message(payload, &mut buf);
        match r {
            Ok(n) => {
                buf.truncate(n);
                Ok(buf)
            }
            Err(e) => self.kill(snow_err(e)),
        }
    }

    /// Consume the peer's handshake message; returns its payload.
    pub fn read_message(&mut self, msg: &[u8]) -> Result<Vec<u8>> {
        // A dead handshake reports SessionDead for every later input, oversized or not.
        self.st()?;
        if msg.len() > NOISE_MAX_MESSAGE {
            return self.kill(ProtoError::NoiseMessageTooLarge);
        }
        let mut buf = vec![0u8; NOISE_MAX_MESSAGE];
        let r = self.st()?.read_message(msg, &mut buf);
        match r {
            Ok(n) => {
                buf.truncate(n);
                if let (Some(pin), Some(got)) = (self.pinned_remote, self.remote_static()) {
                    if pin != got {
                        return self.kill(ProtoError::RemoteStaticMismatch);
                    }
                }
                Ok(buf)
            }
            Err(e) => self.kill(snow_err(e)),
        }
    }

    /// Peer static key, once learned (XX: after message 2 for the initiator, message 3 for the responder).
    pub fn remote_static(&self) -> Option<[u8; KEY_LEN]> {
        self.state.as_ref()?.get_remote_static().and_then(|s| s.try_into().ok())
    }

    /// Handshake hash `h` (32 bytes). Equal on both sides once the handshake is finished; used for the
    /// 6-digit comparison number.
    pub fn handshake_hash(&self) -> Option<[u8; 32]> {
        self.state.as_ref()?.get_handshake_hash().try_into().ok()
    }

    /// 6-digit comparison number (see [`crate::pairing::comparison_number`]); only after both sides
    /// have processed the same messages (i.e. the handshake is finished).
    pub fn comparison_number(&self) -> Result<u32> {
        if !self.is_finished() {
            return Err(ProtoError::HandshakeNotFinished);
        }
        Ok(crate::pairing::comparison_number(&self.handshake_hash().ok_or(ProtoError::HandshakeNotFinished)?))
    }

    /// Switch to transport mode with the default (remote device) reassembly limit.
    pub fn into_session(self) -> Result<Session> {
        self.into_session_with_limit(REMOTE_MAX_MESSAGE)
    }

    pub fn into_session_with_limit(mut self, limit: usize) -> Result<Session> {
        if !self.is_finished() {
            return Err(ProtoError::HandshakeNotFinished);
        }
        let hash = self.handshake_hash().ok_or(ProtoError::HandshakeNotFinished)?;
        let remote = self.remote_static();
        let st = self.state.take().ok_or(ProtoError::SessionDead)?;
        let transport = st.into_transport_mode().map_err(snow_err)?;
        Ok(Session {
            transport: Some(transport),
            reassembler: Reassembler::new(limit),
            handshake_hash: hash,
            remote_static: remote,
            send_limit: limit,
            dead: false,
        })
    }
}

/// Established transport. Any decrypt/reassembly error marks the session dead; the caller must
/// close it (CLOSE frame) and reconnect with a fresh handshake.
pub struct Session {
    transport: Option<TransportState>,
    reassembler: Reassembler,
    handshake_hash: [u8; 32],
    remote_static: Option<[u8; KEY_LEN]>,
    send_limit: usize,
    dead: bool,
}

impl Session {
    pub fn is_dead(&self) -> bool {
        self.dead
    }
    pub fn handshake_hash(&self) -> [u8; 32] {
        self.handshake_hash
    }
    pub fn remote_static(&self) -> Option<[u8; KEY_LEN]> {
        self.remote_static
    }

    /// Mark dead and drop the keys.
    pub fn kill(&mut self) {
        self.dead = true;
        self.transport = None;
        self.reassembler = Reassembler::new(0);
        self.handshake_hash.zeroize();
    }

    fn transport(&mut self) -> Result<&mut TransportState> {
        if self.dead {
            return Err(ProtoError::SessionDead);
        }
        self.transport.as_mut().ok_or(ProtoError::SessionDead)
    }

    /// Encrypt one tunnel record (plaintext up to 65 519 bytes) into one Noise message.
    pub fn encrypt_record(&mut self, record: &[u8]) -> Result<Vec<u8>> {
        if record.len() > NOISE_MAX_PLAINTEXT {
            return Err(ProtoError::NoiseMessageTooLarge);
        }
        let mut out = vec![0u8; record.len() + NOISE_TAG_LEN];
        let r = self.transport()?.write_message(record, &mut out);
        match r {
            Ok(n) => {
                out.truncate(n);
                Ok(out)
            }
            Err(_) => {
                self.kill();
                Err(ProtoError::Encrypt)
            }
        }
    }

    /// Decrypt one Noise message into a tunnel record. Tampered, replayed, reordered or truncated
    /// input errors and kills the session.
    pub fn decrypt_record(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>> {
        if self.dead {
            return Err(ProtoError::SessionDead);
        }
        if ciphertext.len() > NOISE_MAX_MESSAGE || ciphertext.len() < NOISE_TAG_LEN {
            self.kill();
            return Err(ProtoError::Decrypt);
        }
        let mut out = vec![0u8; ciphertext.len()];
        let r = self.transport()?.read_message(ciphertext, &mut out);
        match r {
            Ok(n) => {
                out.truncate(n);
                Ok(out)
            }
            Err(_) => {
                self.kill();
                Err(ProtoError::Decrypt)
            }
        }
    }

    /// Chunk a gateway message and encrypt every chunk. Each returned buffer is the payload of one
    /// relay DATA frame, in order.
    pub fn seal(&mut self, message: &[u8]) -> Result<Vec<Vec<u8>>> {
        if self.dead {
            return Err(ProtoError::SessionDead);
        }
        if message.len() > self.send_limit {
            return Err(ProtoError::TunnelOverflow);
        }
        // The records are plaintext copies of the message: wipe each one once it is encrypted.
        chunk_message(message)
            .into_iter()
            .map(|rec| {
                let rec = Zeroizing::new(rec);
                self.encrypt_record(&rec)
            })
            .collect()
    }

    /// Decrypt one DATA payload and feed the reassembler; `Some(message)` when a message completed.
    pub fn open(&mut self, ciphertext: &[u8]) -> Result<Option<Vec<u8>>> {
        let rec = Zeroizing::new(self.decrypt_record(ciphertext)?);
        match self.reassembler.push(&rec) {
            Ok(m) => Ok(m),
            Err(e) => {
                self.kill();
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kp() -> StaticKeypair {
        StaticKeypair::generate().unwrap()
    }

    /// Drive a full handshake; returns (initiator session, responder session).
    fn run(pattern: Pattern, a: &StaticKeypair, b: &StaticKeypair, psk: Option<&[u8; 32]>) -> (Session, Session) {
        let remote = if pattern == Pattern::IK { Some(b.public_bytes()) } else { None };
        let mut i = Handshake::initiator(pattern, a, remote.as_ref(), psk).unwrap();
        let mut r = Handshake::responder(pattern, b, psk).unwrap();
        while !(i.is_finished() && r.is_finished()) {
            if i.is_my_turn() {
                let m = i.write_message(b"hi").unwrap();
                assert_eq!(r.read_message(&m).unwrap(), b"hi");
            } else {
                let m = r.write_message(b"yo").unwrap();
                assert_eq!(i.read_message(&m).unwrap(), b"yo");
            }
        }
        assert_eq!(i.handshake_hash(), r.handshake_hash());
        assert_eq!(i.comparison_number().unwrap(), r.comparison_number().unwrap());
        assert_eq!(i.remote_static().unwrap(), b.public_bytes());
        assert_eq!(r.remote_static().unwrap(), a.public_bytes());
        (i.into_session().unwrap(), r.into_session().unwrap())
    }

    #[test]
    fn pattern_strings_parse() {
        for p in [Pattern::XX, Pattern::XXpsk3, Pattern::IK] {
            let _ = p.params();
        }
    }

    #[test]
    fn keypair_round_trip() {
        let k = kp();
        let k2 = StaticKeypair::from_private(&k.private_bytes()).unwrap();
        assert_eq!(k.public_bytes(), k2.public_bytes());
        assert_ne!(k.public_bytes(), kp().public_bytes());
        assert!(!format!("{k:?}").contains(&crate::pairing::b64url(&k.private_bytes()[..])));
    }

    #[test]
    fn xxpsk3_ik_xx_round_trip() {
        let (a, b) = (kp(), kp());
        let psk = [9u8; 32];
        for (p, psk) in [(Pattern::XXpsk3, Some(&psk)), (Pattern::IK, None), (Pattern::XX, None)] {
            let (mut i, mut r) = run(p, &a, &b, psk);
            let ct = i.seal(b"hello desktop").unwrap();
            assert_eq!(ct.len(), 1);
            assert_eq!(r.open(&ct[0]).unwrap().unwrap(), b"hello desktop");
            let ct = r.seal(b"hello phone").unwrap();
            assert_eq!(i.open(&ct[0]).unwrap().unwrap(), b"hello phone");
        }
    }

    #[test]
    fn wrong_psk_fails() {
        let (a, b) = (kp(), kp());
        let mut i = Handshake::initiator(Pattern::XXpsk3, &a, None, Some(&[1; 32])).unwrap();
        let mut r = Handshake::responder(Pattern::XXpsk3, &b, Some(&[2; 32])).unwrap();
        let m1 = i.write_message(b"").unwrap();
        r.read_message(&m1).unwrap();
        let m2 = r.write_message(b"").unwrap();
        i.read_message(&m2).unwrap();
        let m3 = i.write_message(b"").unwrap();
        assert!(r.read_message(&m3).is_err());
        assert!(r.is_dead());
        assert_eq!(r.write_message(b"").unwrap_err(), ProtoError::SessionDead);
    }

    #[test]
    fn swapped_desktop_key_is_caught_by_pin() {
        let (phone, desktop, mitm) = (kp(), kp(), kp());
        let psk = [5u8; 32];
        // the phone expects `desktop` (from the QR) but the relay talks to a responder with `mitm` keys
        let pin = desktop.public_bytes();
        let mut i = Handshake::initiator(Pattern::XXpsk3, &phone, Some(&pin), Some(&psk)).unwrap();
        let mut r = Handshake::responder(Pattern::XXpsk3, &mitm, Some(&psk)).unwrap();
        let m1 = i.write_message(b"").unwrap();
        r.read_message(&m1).unwrap();
        let m2 = r.write_message(b"").unwrap();
        assert_eq!(i.read_message(&m2).unwrap_err(), ProtoError::RemoteStaticMismatch);
        assert!(i.is_dead());
    }

    #[test]
    fn ik_wrong_pinned_key_fails() {
        let (a, b, other) = (kp(), kp(), kp());
        let pin = other.public_bytes();
        let mut i = Handshake::initiator(Pattern::IK, &a, Some(&pin), None).unwrap();
        let mut r = Handshake::responder(Pattern::IK, &b, None).unwrap();
        let m1 = i.write_message(b"").unwrap();
        assert!(r.read_message(&m1).is_err());
    }

    #[test]
    fn bad_config_rejected() {
        let a = kp();
        assert!(Handshake::initiator(Pattern::XXpsk3, &a, None, None).is_err());
        assert!(Handshake::initiator(Pattern::IK, &a, None, None).is_err());
        assert!(Handshake::initiator(Pattern::IK, &a, Some(&[1; 32]), Some(&[1; 32])).is_err());
        assert!(Handshake::responder(Pattern::XX, &a, Some(&[1; 32])).is_err());
    }

    #[test]
    fn tamper_kills_session() {
        let (a, b) = (kp(), kp());
        let (mut i, mut r) = run(Pattern::IK, &a, &b, None);
        let mut ct = i.seal(b"approve").unwrap().remove(0);
        ct[3] ^= 0x01;
        assert_eq!(r.open(&ct).unwrap_err(), ProtoError::Decrypt);
        assert!(r.is_dead());
        // even a good message is refused afterwards
        let good = i.seal(b"again").unwrap().remove(0);
        assert_eq!(r.open(&good).unwrap_err(), ProtoError::SessionDead);
    }

    #[test]
    fn truncated_and_tiny_ciphertext_kill_session() {
        let (a, b) = (kp(), kp());
        let (mut i, mut r) = run(Pattern::IK, &a, &b, None);
        let ct = i.seal(b"approve").unwrap().remove(0);
        assert!(r.open(&ct[..ct.len() - 1]).is_err());
        assert!(r.is_dead());
        let (_, mut r2) = run(Pattern::IK, &a, &b, None);
        assert!(r2.open(&[1, 2, 3]).is_err());
        assert!(r2.is_dead());
        // a dead session reports SessionDead for any later input, short or not
        assert_eq!(r2.open(&[1, 2, 3]), Err(ProtoError::SessionDead));
        assert_eq!(r2.open(&ct), Err(ProtoError::SessionDead));
        assert_eq!(r2.seal(b"x"), Err(ProtoError::SessionDead));
        // also when the input would fail a size check first
        assert_eq!(r2.seal(&vec![0u8; REMOTE_MAX_MESSAGE + 1]), Err(ProtoError::SessionDead));
        assert_eq!(r2.open(&vec![0u8; NOISE_MAX_MESSAGE + 1]), Err(ProtoError::SessionDead));
    }

    #[test]
    fn dead_handshake_reports_session_dead_for_any_input() {
        let (a, b) = (kp(), kp());
        let mut r = Handshake::responder(Pattern::IK, &b, None).unwrap();
        assert!(r.read_message(&[0u8; 5]).is_err());
        assert!(r.is_dead());
        assert!(!r.is_my_turn() && !r.is_finished());
        assert_eq!(r.read_message(&vec![0u8; NOISE_MAX_MESSAGE + 1]), Err(ProtoError::SessionDead));
        assert_eq!(r.read_message(&[]), Err(ProtoError::SessionDead));
        assert_eq!(r.write_message(b""), Err(ProtoError::SessionDead));
        assert_eq!(r.comparison_number(), Err(ProtoError::HandshakeNotFinished));
        assert!(matches!(r.into_session(), Err(ProtoError::HandshakeNotFinished)));
        // an oversized first message kills a live handshake with its own code
        let mut r = Handshake::responder(Pattern::IK, &b, None).unwrap();
        assert_eq!(r.read_message(&vec![0u8; NOISE_MAX_MESSAGE + 1]), Err(ProtoError::NoiseMessageTooLarge));
        assert!(r.is_dead());
        let _ = a;
    }

    #[test]
    fn premature_into_session_and_wrong_turn() {
        let (a, b) = (kp(), kp());
        let mut i = Handshake::initiator(Pattern::XX, &a, None, None).unwrap();
        let mut r = Handshake::responder(Pattern::XX, &b, None).unwrap();
        assert!(i.is_my_turn() && !r.is_my_turn());
        assert_eq!(i.comparison_number(), Err(ProtoError::HandshakeNotFinished));
        // writing out of turn is a misuse: it errors and kills that handshake
        assert!(r.write_message(b"").is_err());
        assert!(r.is_dead());
        let m1 = i.write_message(b"").unwrap();
        assert_eq!(r.read_message(&m1), Err(ProtoError::SessionDead));
        assert!(matches!(i.into_session(), Err(ProtoError::HandshakeNotFinished)));
    }

    #[test]
    fn many_messages_both_directions_interleaved() {
        let (a, b) = (kp(), kp());
        let (mut i, mut r) = run(Pattern::XX, &a, &b, None);
        for n in 0..500u32 {
            let m = format!("{{\"id\":{n},\"text\":\"merhaba dünya ğüşıöç {n}\"}}");
            for ct in i.seal(m.as_bytes()).unwrap() {
                if let Some(got) = r.open(&ct).unwrap() {
                    assert_eq!(got, m.as_bytes());
                }
            }
            let back = vec![(n % 251) as u8; (n as usize * 997) % (3 * TUNNEL_CHUNK)];
            let mut got = None;
            for ct in r.seal(&back).unwrap() {
                got = i.open(&ct).unwrap();
            }
            assert_eq!(got.unwrap(), back);
        }
        assert!(!i.is_dead() && !r.is_dead());
    }

    #[test]
    fn replay_kills_session() {
        let (a, b) = (kp(), kp());
        let (mut i, mut r) = run(Pattern::XX, &a, &b, None);
        let ct = i.seal(b"approve once").unwrap().remove(0);
        assert_eq!(r.open(&ct).unwrap().unwrap(), b"approve once");
        assert_eq!(r.open(&ct).unwrap_err(), ProtoError::Decrypt); // replay
        assert!(r.is_dead());
    }

    #[test]
    fn reorder_kills_session() {
        let (a, b) = (kp(), kp());
        let (mut i, mut r) = run(Pattern::IK, &a, &b, None);
        let c1 = i.seal(b"one").unwrap().remove(0);
        let c2 = i.seal(b"two").unwrap().remove(0);
        assert!(r.open(&c2).is_err());
        assert!(r.is_dead());
        let _ = c1;
    }

    #[test]
    fn five_mib_through_session() {
        let (a, b) = (kp(), kp());
        let (mut i, mut r) = run(Pattern::IK, &a, &b, None);
        let msg: Vec<u8> = (0..5 * 1024 * 1024u32).map(|x| (x.wrapping_mul(2654435761) >> 13) as u8).collect();
        let cts = i.seal(&msg).unwrap();
        assert!(cts.iter().all(|c| c.len() <= NOISE_MAX_MESSAGE));
        // each ciphertext fits a relay frame
        assert!(cts.iter().all(|c| c.len() + HEADER_LEN <= MAX_FRAME));
        let mut out = None;
        for c in &cts {
            out = r.open(c).unwrap();
        }
        assert_eq!(out.unwrap(), msg);
    }

    #[test]
    fn oversize_send_and_receive_limits() {
        let (a, b) = (kp(), kp());
        let (mut i, mut r) = run(Pattern::IK, &a, &b, None);
        let big = vec![1u8; REMOTE_MAX_MESSAGE + 1];
        assert_eq!(i.seal(&big).unwrap_err(), ProtoError::TunnelOverflow);
        // A hostile peer that ignores the limit: receiver errors and dies.
        let mut r2 = {
            let mut ii = Handshake::initiator(Pattern::IK, &a, Some(&b.public_bytes()), None).unwrap();
            let mut rr = Handshake::responder(Pattern::IK, &b, None).unwrap();
            let m = ii.write_message(b"").unwrap();
            rr.read_message(&m).unwrap();
            let m = rr.write_message(b"").unwrap();
            ii.read_message(&m).unwrap();
            i = ii.into_session_with_limit(usize::MAX / 2).unwrap();
            rr.into_session_with_limit(2 * TUNNEL_CHUNK).unwrap()
        };
        let cts = i.seal(&vec![1u8; 3 * TUNNEL_CHUNK]).unwrap();
        let mut err = None;
        for c in &cts {
            if let Err(e) = r2.open(c) {
                err = Some(e);
                break;
            }
        }
        assert_eq!(err, Some(ProtoError::TunnelOverflow));
        assert!(r2.is_dead());
        let _ = &mut r;
    }

    #[test]
    fn record_size_limit() {
        let (a, b) = (kp(), kp());
        let (mut i, _r) = run(Pattern::IK, &a, &b, None);
        assert!(i.encrypt_record(&vec![0; NOISE_MAX_PLAINTEXT]).is_ok());
        assert_eq!(i.encrypt_record(&vec![0; NOISE_MAX_PLAINTEXT + 1]).unwrap_err(), ProtoError::NoiseMessageTooLarge);
    }

    #[test]
    fn forward_secrecy_fresh_sessions_differ() {
        let (a, b) = (kp(), kp());
        let (s1, _) = run(Pattern::IK, &a, &b, None);
        let (s2, _) = run(Pattern::IK, &a, &b, None);
        assert_ne!(s1.handshake_hash(), s2.handshake_hash());
    }

    #[test]
    fn handshake_garbage_never_panics() {
        let a = kp();
        let mut seed = 7u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..300 {
            let mut r = Handshake::responder(Pattern::IK, &a, None).unwrap();
            let len = (next() % 200) as usize;
            let v: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            let _ = r.read_message(&v);
        }
    }
}
