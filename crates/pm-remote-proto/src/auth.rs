//! Device authentication toward the relay: Ed25519 signature over the relay's HELLO nonce.
//!
//! Signed message = `"polymind-relay-auth/v1" || role || nonce` where `role` is the single ASCII byte
//! `d` (desktop) or `p` (phone), so a signature for one role cannot be replayed as the other.
//! Library: `ed25519-dalek` 2.x (RustCrypto/dalek, BSD-3-Clause, widely audited). Verification uses
//! `verify_strict` (rejects small-order keys and non-canonical signatures).

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use zeroize::Zeroizing;

use crate::error::{ProtoError, Result};
use crate::noise::fill_random;

pub const SIGNATURE_LEN: usize = 64;
pub const NONCE_MIN: usize = 16;
pub const NONCE_MAX: usize = 64;
const DOMAIN: &[u8] = b"polymind-relay-auth/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthRole {
    Desktop,
    Phone,
}

impl AuthRole {
    /// Strict parse of `"desktop"` / `"phone"`. Anything else is an error, never a silent default:
    /// a typo must not sign or verify for the wrong role.
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "desktop" => Ok(AuthRole::Desktop),
            "phone" => Ok(AuthRole::Phone),
            _ => Err(ProtoError::BadSignature),
        }
    }

    fn byte(self) -> u8 {
        match self {
            AuthRole::Desktop => b'd',
            AuthRole::Phone => b'p',
        }
    }
}

fn message(role: AuthRole, nonce: &[u8]) -> Result<Vec<u8>> {
    if !(NONCE_MIN..=NONCE_MAX).contains(&nonce.len()) {
        return Err(ProtoError::BadSignature);
    }
    let mut m = Vec::with_capacity(DOMAIN.len() + 1 + nonce.len());
    m.extend_from_slice(DOMAIN);
    m.push(role.byte());
    m.extend_from_slice(nonce);
    Ok(m)
}

/// Ed25519 device identity key. The secret is zeroized on drop (ed25519-dalek `zeroize` feature).
pub struct DeviceSigningKey(SigningKey);

impl std::fmt::Debug for DeviceSigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DeviceSigningKey(<redacted>)")
    }
}

impl DeviceSigningKey {
    pub fn generate() -> Result<Self> {
        let mut seed = Zeroizing::new([0u8; 32]);
        fill_random(&mut seed[..])?;
        Ok(Self::from_seed(&seed))
    }

    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(seed))
    }

    pub fn seed_bytes(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.0.to_bytes())
    }

    pub fn public_bytes(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    pub fn sign_hello(&self, role: AuthRole, nonce: &[u8]) -> Result<[u8; SIGNATURE_LEN]> {
        Ok(self.0.sign(&message(role, nonce)?).to_bytes())
    }
}

pub fn verify_hello(public: &[u8; 32], role: AuthRole, nonce: &[u8], signature: &[u8]) -> Result<()> {
    let vk = VerifyingKey::from_bytes(public).map_err(|_| ProtoError::BadSignature)?;
    let sig = Signature::from_slice(signature).map_err(|_| ProtoError::BadSignature)?;
    vk.verify_strict(&message(role, nonce)?, &sig).map_err(|_| ProtoError::BadSignature)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_verify() {
        let k = DeviceSigningKey::generate().unwrap();
        let nonce = [7u8; 32];
        let sig = k.sign_hello(AuthRole::Desktop, &nonce).unwrap();
        verify_hello(&k.public_bytes(), AuthRole::Desktop, &nonce, &sig).unwrap();
        // wrong role, nonce, key, signature
        assert!(verify_hello(&k.public_bytes(), AuthRole::Phone, &nonce, &sig).is_err());
        assert!(verify_hello(&k.public_bytes(), AuthRole::Desktop, &[8u8; 32], &sig).is_err());
        let other = DeviceSigningKey::generate().unwrap();
        assert!(verify_hello(&other.public_bytes(), AuthRole::Desktop, &nonce, &sig).is_err());
        let mut bad = sig;
        bad[0] ^= 1;
        assert!(verify_hello(&k.public_bytes(), AuthRole::Desktop, &nonce, &bad).is_err());
        assert!(verify_hello(&k.public_bytes(), AuthRole::Desktop, &nonce, &sig[..63]).is_err());
    }

    #[test]
    fn nonce_length_enforced_and_seed_round_trip() {
        let k = DeviceSigningKey::generate().unwrap();
        assert!(k.sign_hello(AuthRole::Phone, &[1; 15]).is_err());
        assert!(k.sign_hello(AuthRole::Phone, &[1; 65]).is_err());
        let k2 = DeviceSigningKey::from_seed(&k.seed_bytes());
        assert_eq!(k.public_bytes(), k2.public_bytes());
        // Ed25519 is deterministic
        assert_eq!(k.sign_hello(AuthRole::Phone, &[1; 16]).unwrap(), k2.sign_hello(AuthRole::Phone, &[1; 16]).unwrap());
        assert!(!format!("{k:?}").contains("seed"));
    }

    #[test]
    fn role_parse_is_strict() {
        assert_eq!(AuthRole::parse("desktop"), Ok(AuthRole::Desktop));
        assert_eq!(AuthRole::parse("phone"), Ok(AuthRole::Phone));
        for bad in ["Desktop", "", "d", "p", "phone ", "relay"] {
            assert_eq!(AuthRole::parse(bad), Err(ProtoError::BadSignature), "{bad:?}");
        }
    }
}
