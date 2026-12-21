//! This computer's device identity: an Ed25519 signing key (relay authentication) and an X25519 static key (Noise).
//! Generated on first use. The private halves live only in the OS keychain (through the app's `SecretStore`); the
//! public halves are mirrored in the relay account.

use std::sync::Arc;

use pm_remote_proto::auth::DeviceSigningKey;
use pm_remote_proto::pairing::{b64url, b64url_decode_exact};
use pm_remote_proto::StaticKeypair;
use pm_types::SecretStore;

/// Keychain namespace (the `provider id` of the secret store).
pub const SECRET_PROVIDER: &str = "polymind-remote";
pub const LABEL_ED25519: &str = "device_ed25519_seed";
pub const LABEL_X25519: &str = "device_x25519_private";
pub const LABEL_REFRESH: &str = "refresh_token";

pub struct Identity {
    pub signing: DeviceSigningKey,
    pub noise: StaticKeypair,
}

impl Identity {
    pub fn ed25519_pub_b64(&self) -> String {
        b64url(&self.signing.public_bytes())
    }
    pub fn x25519_pub_b64(&self) -> String {
        self.noise.public_b64url()
    }
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Identity(ed25519={}, x25519={}, private=<redacted>)", self.ed25519_pub_b64(), self.x25519_pub_b64())
    }
}

/// Loads the identity from the keychain, creating (and storing) it when either half is missing.
pub async fn load_or_create(secrets: &dyn SecretStore) -> Result<Arc<Identity>, String> {
    let seed = secrets.get(SECRET_PROVIDER, LABEL_ED25519).await.and_then(|s| b64url_decode_exact::<32>(s.trim()));
    let xpriv = secrets.get(SECRET_PROVIDER, LABEL_X25519).await.and_then(|s| b64url_decode_exact::<32>(s.trim()));
    if let (Some(seed), Some(xpriv)) = (seed, xpriv) {
        let noise = StaticKeypair::from_private(&xpriv).map_err(|e| e.code().to_string())?;
        return Ok(Arc::new(Identity { signing: DeviceSigningKey::from_seed(&seed), noise }));
    }
    let signing = DeviceSigningKey::generate().map_err(|e| e.code().to_string())?;
    let noise = StaticKeypair::generate().map_err(|e| e.code().to_string())?;
    secrets.set(SECRET_PROVIDER, LABEL_ED25519, &b64url(&*signing.seed_bytes())).await.map_err(|_| "keychain write failed".to_string())?;
    secrets.set(SECRET_PROVIDER, LABEL_X25519, &b64url(&*noise.private_bytes())).await.map_err(|_| "keychain write failed".to_string())?;
    Ok(Arc::new(Identity { signing, noise }))
}

/// Removes the device keys (account deleted or switched).
pub async fn wipe(secrets: &dyn SecretStore) {
    let _ = secrets.delete(SECRET_PROVIDER, LABEL_ED25519).await;
    let _ = secrets.delete(SECRET_PROVIDER, LABEL_X25519).await;
}
