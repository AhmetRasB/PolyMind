//! Secret stores: OS keychain (production) and in-memory (tests / fallback).

use std::collections::HashMap;
use std::sync::Mutex;

use pm_types::{async_trait, SecretStore};

const SERVICE: &str = "polymind";

fn user(provider_id: &str, label: &str) -> String {
    format!("{provider_id}:{label}")
}

/// Secrets in the OS keychain (macOS Keychain, Windows Credential Manager,
/// Secret Service on Linux). Service `polymind`, user `<provider_id>:<label>`.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringSecrets;

impl KeyringSecrets {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl SecretStore for KeyringSecrets {
    async fn get(&self, provider_id: &str, label: &str) -> Option<String> {
        let u = user(provider_id, label);
        tokio::task::spawn_blocking(move || {
            let e = keyring::Entry::new(SERVICE, &u).ok()?;
            e.get_password().ok()
        })
        .await
        .ok()
        .flatten()
    }

    async fn set(&self, provider_id: &str, label: &str, secret: &str) -> Result<(), String> {
        let u = user(provider_id, label);
        let secret = secret.to_string();
        tokio::task::spawn_blocking(move || {
            let e = keyring::Entry::new(SERVICE, &u).map_err(|e| e.to_string())?;
            e.set_password(&secret).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    async fn delete(&self, provider_id: &str, label: &str) -> Result<(), String> {
        let u = user(provider_id, label);
        tokio::task::spawn_blocking(move || {
            let e = keyring::Entry::new(SERVICE, &u).map_err(|e| e.to_string())?;
            match e.delete_credential() {
                Ok(()) => Ok(()),
                Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

/// Non-persistent secret store (tests, or fallback when no keychain exists).
#[derive(Debug, Default)]
pub struct MemorySecrets {
    map: Mutex<HashMap<String, String>>,
}

impl MemorySecrets {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl SecretStore for MemorySecrets {
    async fn get(&self, provider_id: &str, label: &str) -> Option<String> {
        self.map.lock().ok()?.get(&user(provider_id, label)).cloned()
    }
    async fn set(&self, provider_id: &str, label: &str, secret: &str) -> Result<(), String> {
        self.map
            .lock()
            .map_err(|e| e.to_string())?
            .insert(user(provider_id, label), secret.to_string());
        Ok(())
    }
    async fn delete(&self, provider_id: &str, label: &str) -> Result<(), String> {
        self.map.lock().map_err(|e| e.to_string())?.remove(&user(provider_id, label));
        Ok(())
    }
}
