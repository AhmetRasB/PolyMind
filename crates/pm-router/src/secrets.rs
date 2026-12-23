//! Secret stores: OS keychain (production) and in-memory (tests / fallback).

use std::collections::HashMap;
use std::sync::Mutex;

use pm_types::{async_trait, SecretStore};

const SERVICE: &str = "polymind";

fn user(provider_id: &str, label: &str) -> String {
    format!("{provider_id}:{label}")
}

/// The keychain calls the vault logic needs. `read` tells "no such item" (`Ok(None)`) from "could not read".
trait Backend {
    fn read(&self, user: &str) -> Result<Option<String>, String>;
    fn write(&self, user: &str, secret: &str) -> Result<(), String>;
    fn delete(&self, user: &str) -> Result<(), String>;
}

struct Keychain;

impl Backend for Keychain {
    fn read(&self, user: &str) -> Result<Option<String>, String> {
        match keyring::Entry::new(SERVICE, user).map_err(|e| e.to_string())?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn write(&self, user: &str, secret: &str) -> Result<(), String> {
        keyring::Entry::new(SERVICE, user).map_err(|e| e.to_string())?.set_password(secret).map_err(|e| e.to_string())
    }
    fn delete(&self, user: &str) -> Result<(), String> {
        match keyring::Entry::new(SERVICE, user).map_err(|e| e.to_string())?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// All secrets in one keychain item.
///
/// macOS asks for the login password once per keychain item whenever the app's signature is not the one that made
/// the item (a new build, the CLI). With one item per key that was one dialog per key. The vault is a single item
/// (a JSON map from `<provider_id>:<label>` to the secret), read once per process, so there is at most one dialog.
/// A key that is still in its own old item is read from there once and copied into the vault. A deleted key stays
/// in the map as `null` so the old item cannot bring it back.
const VAULT_USER: &str = "vault:v1";

type VaultMap = HashMap<String, Option<String>>;

fn vault_read(b: &dyn Backend) -> Result<VaultMap, String> {
    match b.read(VAULT_USER)? {
        None => Ok(VaultMap::new()),
        Some(text) => serde_json::from_str(&text).map_err(|e| format!("the saved keys could not be read: {e}")),
    }
}

fn vault_write(b: &dyn Backend, map: &VaultMap) -> Result<(), String> {
    b.write(VAULT_USER, &serde_json::to_string(map).map_err(|e| e.to_string())?)
}

fn vault_get(b: &dyn Backend, cache: &Mutex<Option<VaultMap>>, user: &str) -> Option<String> {
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        match vault_read(b) {
            Ok(map) => *guard = Some(map),
            // The vault cannot be read (access refused): fall back to the key's own item.
            Err(_) => return b.read(user).ok().flatten(),
        }
    }
    let map = guard.as_mut()?;
    if let Some(known) = map.get(user) {
        return known.clone();
    }
    let old = b.read(user).ok().flatten()?;
    map.insert(user.to_string(), Some(old.clone()));
    let _ = vault_write(b, map); // not saved: the old item is read again next launch
    Some(old)
}

/// Change one entry. The vault is read again first so a change another process made is kept.
fn vault_put(b: &dyn Backend, cache: &Mutex<Option<VaultMap>>, user: &str, value: Option<&str>) -> Result<(), String> {
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let mut map = vault_read(b)?;
    map.insert(user.to_string(), value.map(str::to_string));
    vault_write(b, &map)?;
    *guard = Some(map);
    Ok(())
}

fn vault_set(b: &dyn Backend, cache: &Mutex<Option<VaultMap>>, user: &str, secret: &str) -> Result<(), String> {
    // If the vault cannot be used, the key still gets saved in its own item.
    vault_put(b, cache, user, Some(secret)).or_else(|_| b.write(user, secret))
}

fn vault_delete(b: &dyn Backend, cache: &Mutex<Option<VaultMap>>, user: &str) -> Result<(), String> {
    let marked = vault_put(b, cache, user, None);
    let old = b.delete(user); // the key's own old item, if there is one
    marked.or(old)
}

static VAULT: Mutex<Option<VaultMap>> = Mutex::new(None);

/// Secrets in the OS keychain (macOS Keychain, Windows Credential Manager, Secret Service on Linux), service
/// `polymind`. On macOS all of them share one item (see [`VAULT_USER`]); elsewhere each key has its own item with
/// user `<provider_id>:<label>` (Windows limits the size of one item).
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringSecrets;

impl KeyringSecrets {
    pub fn new() -> Self {
        Self
    }
}

const ONE_ITEM: bool = cfg!(target_os = "macos");

#[async_trait]
impl SecretStore for KeyringSecrets {
    async fn get(&self, provider_id: &str, label: &str) -> Option<String> {
        let u = user(provider_id, label);
        tokio::task::spawn_blocking(move || if ONE_ITEM { vault_get(&Keychain, &VAULT, &u) } else { Keychain.read(&u).ok().flatten() })
            .await
            .ok()
            .flatten()
    }

    async fn set(&self, provider_id: &str, label: &str, secret: &str) -> Result<(), String> {
        let u = user(provider_id, label);
        let secret = secret.to_string();
        tokio::task::spawn_blocking(move || if ONE_ITEM { vault_set(&Keychain, &VAULT, &u, &secret) } else { Keychain.write(&u, &secret) })
            .await
            .map_err(|e| e.to_string())?
    }

    async fn delete(&self, provider_id: &str, label: &str) -> Result<(), String> {
        let u = user(provider_id, label);
        tokio::task::spawn_blocking(move || if ONE_ITEM { vault_delete(&Keychain, &VAULT, &u) } else { Keychain.delete(&u) })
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

#[cfg(test)]
mod vault_tests {
    use super::*;

    /// A fake keychain that counts reads per item and can refuse the vault.
    #[derive(Default)]
    struct Fake {
        items: Mutex<HashMap<String, String>>,
        reads: Mutex<HashMap<String, u32>>,
        vault_refused: bool,
    }

    impl Fake {
        fn with(items: &[(&str, &str)]) -> Self {
            Self { items: Mutex::new(items.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()), ..Self::default() }
        }
        fn reads(&self, user: &str) -> u32 {
            self.reads.lock().unwrap().get(user).copied().unwrap_or(0)
        }
    }

    impl Backend for Fake {
        fn read(&self, user: &str) -> Result<Option<String>, String> {
            *self.reads.lock().unwrap().entry(user.to_string()).or_default() += 1;
            if self.vault_refused && user == VAULT_USER {
                return Err("refused".into());
            }
            Ok(self.items.lock().unwrap().get(user).cloned())
        }
        fn write(&self, user: &str, secret: &str) -> Result<(), String> {
            if self.vault_refused && user == VAULT_USER {
                return Err("refused".into());
            }
            self.items.lock().unwrap().insert(user.to_string(), secret.to_string());
            Ok(())
        }
        fn delete(&self, user: &str) -> Result<(), String> {
            self.items.lock().unwrap().remove(user);
            Ok(())
        }
    }

    #[test]
    fn many_keys_cost_one_vault_read() {
        let b = Fake::default();
        let cache = Mutex::new(None);
        for i in 0..20 {
            vault_set(&b, &cache, &format!("p{i}:default"), "s").unwrap();
        }
        let fresh = Mutex::new(None); // a new launch
        for _ in 0..3 {
            for i in 0..20 {
                assert_eq!(vault_get(&b, &fresh, &format!("p{i}:default")).as_deref(), Some("s"));
            }
        }
        assert_eq!(b.reads(VAULT_USER), 20 + 1, "one read per save, and one for the whole new launch");
        assert_eq!(b.reads("p3:default"), 0, "no key has an item of its own");
    }

    #[test]
    fn an_old_item_is_read_once_and_moved_into_the_vault() {
        let b = Fake::with(&[("groq:default", "old")]);
        let cache = Mutex::new(None);
        assert_eq!(vault_get(&b, &cache, "groq:default").as_deref(), Some("old"));
        assert_eq!(vault_get(&b, &cache, "groq:default").as_deref(), Some("old"));
        let next_launch = Mutex::new(None);
        assert_eq!(vault_get(&b, &next_launch, "groq:default").as_deref(), Some("old"));
        assert_eq!(b.reads("groq:default"), 1);
    }

    #[test]
    fn a_deleted_key_does_not_come_back_from_its_old_item() {
        let b = Fake::with(&[("groq:default", "old")]);
        let cache = Mutex::new(None);
        vault_delete(&b, &cache, "groq:default").unwrap();
        assert_eq!(vault_get(&b, &Mutex::new(None), "groq:default"), None);
        assert!(!b.items.lock().unwrap().contains_key("groq:default"), "the old item is removed too");
        vault_set(&b, &cache, "groq:default", "new").unwrap();
        assert_eq!(vault_get(&b, &Mutex::new(None), "groq:default").as_deref(), Some("new"));
    }

    #[test]
    fn a_save_keeps_what_another_process_saved() {
        let b = Fake::default();
        let (app, cli) = (Mutex::new(None), Mutex::new(None));
        vault_set(&b, &app, "a:default", "1").unwrap();
        assert_eq!(vault_get(&b, &cli, "a:default").as_deref(), Some("1"));
        vault_set(&b, &cli, "b:default", "2").unwrap();
        vault_set(&b, &app, "c:default", "3").unwrap();
        let fresh = Mutex::new(None);
        for (k, v) in [("a:default", "1"), ("b:default", "2"), ("c:default", "3")] {
            assert_eq!(vault_get(&b, &fresh, k).as_deref(), Some(v));
        }
    }

    #[test]
    fn a_refused_vault_falls_back_to_the_keys_own_item() {
        let b = Fake { vault_refused: true, ..Fake::with(&[("groq:default", "old")]) };
        let cache = Mutex::new(None);
        assert_eq!(vault_get(&b, &cache, "groq:default").as_deref(), Some("old"));
        vault_set(&b, &cache, "x:default", "v").unwrap();
        assert_eq!(vault_get(&b, &cache, "x:default").as_deref(), Some("v"));
    }

    #[test]
    fn a_damaged_vault_is_not_overwritten() {
        let b = Fake::with(&[(VAULT_USER, "not json"), ("groq:default", "old")]);
        let cache = Mutex::new(None);
        assert_eq!(vault_get(&b, &cache, "groq:default").as_deref(), Some("old"));
        vault_set(&b, &cache, "x:default", "v").unwrap();
        assert_eq!(b.items.lock().unwrap().get(VAULT_USER).map(String::as_str), Some("not json"));
        assert_eq!(b.items.lock().unwrap().get("x:default").map(String::as_str), Some("v"));
    }
}
