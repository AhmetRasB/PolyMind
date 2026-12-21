//! Store of original tool outputs: every compacted output stays recoverable via `compact:<id>`.
//!
//! Memory first (bounded, oldest evicted), optionally mirrored to a directory so handles survive
//! restarts. Ids are content hashes, so the same output is stored once and ids are stable.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

pub const HANDLE_PREFIX: &str = "compact:";

/// Normalise `compact:abc`, `abc` -> `abc`; `None` if not a valid id (also blocks path tricks).
pub fn parse_handle(s: &str) -> Option<String> {
    let id = s.trim().trim_start_matches(HANDLE_PREFIX).trim();
    if id.len() >= 8 && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(id.to_ascii_lowercase())
    } else {
        None
    }
}

pub fn handle_for(id: &str) -> String {
    format!("{HANDLE_PREFIX}{id}")
}

pub(crate) fn fnv64(bytes: &[u8], seed: u64) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325 ^ seed;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[derive(Default)]
struct Inner {
    map: HashMap<String, Arc<str>>,
    order: VecDeque<String>,
    bytes: u64,
}

pub struct OriginalStore {
    inner: Mutex<Inner>,
    max_bytes: u64,
    dir: Option<PathBuf>,
}

impl OriginalStore {
    pub fn new(max_bytes: u64, dir: Option<PathBuf>) -> Arc<Self> {
        if let Some(d) = &dir {
            let _ = std::fs::create_dir_all(d);
        }
        Arc::new(Self { inner: Mutex::new(Inner::default()), max_bytes: max_bytes.max(1024 * 1024), dir })
    }

    pub fn memory_only() -> Arc<Self> {
        Self::new(64 * 1024 * 1024, None)
    }

    /// Store `content`, returning its id (16 hex chars). Idempotent for equal content.
    pub fn put(&self, content: &str) -> String {
        let mut salt = 0u64;
        let id = loop {
            let id = format!("{:016x}", fnv64(content.as_bytes(), salt) ^ (content.len() as u64).rotate_left(17));
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            match g.map.get(&id) {
                Some(existing) if &**existing == content => return id,
                Some(_) => {
                    salt += 1; // hash collision with different content: re-salt
                    continue;
                }
                None => {
                    g.bytes += content.len() as u64;
                    g.map.insert(id.clone(), Arc::from(content));
                    g.order.push_back(id.clone());
                    while g.bytes > self.max_bytes && g.order.len() > 1 {
                        if let Some(old) = g.order.pop_front() {
                            if let Some(v) = g.map.remove(&old) {
                                g.bytes = g.bytes.saturating_sub(v.len() as u64);
                            }
                        }
                    }
                    break id;
                }
            }
        };
        self.persist(&id, content);
        id
    }

    fn path_for(&self, id: &str) -> Option<PathBuf> {
        let dir = self.dir.as_ref()?;
        parse_handle(id)?;
        Some(dir.join(format!("{id}.txt")))
    }

    fn persist(&self, id: &str, content: &str) {
        let Some(path) = self.path_for(id) else { return };
        if path.exists() {
            return;
        }
        let content = content.to_string();
        let write = move || {
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, content.as_bytes()).is_ok() && std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(h) => {
                h.spawn_blocking(write);
            }
            Err(_) => write(),
        }
    }

    /// Memory lookup only (never blocks on I/O).
    pub fn get(&self, id: &str) -> Option<Arc<str>> {
        let id = parse_handle(id)?;
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).map.get(&id).cloned()
    }

    /// Memory, then disk (read on a blocking thread when called inside a runtime).
    pub async fn get_async(self: &Arc<Self>, id: &str) -> Option<Arc<str>> {
        let id = parse_handle(id)?;
        if let Some(v) = self.get(&id) {
            return Some(v);
        }
        let path = self.path_for(&id)?;
        let text = tokio::task::spawn_blocking(move || std::fs::read_to_string(path).ok()).await.ok()??;
        Some(Arc::from(text))
    }

    /// Delete mirrored files older than `max_age` (call once at startup, off the UI thread).
    pub fn prune_dir(dir: &Path, max_age: Duration) -> usize {
        let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
        let now = SystemTime::now();
        let mut n = 0;
        for e in rd.flatten() {
            let p = e.path();
            let ours = p.extension().and_then(|x| x.to_str()).map(|x| x == "txt" || x == "tmp").unwrap_or(false);
            if !ours {
                continue;
            }
            let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| now.duration_since(t).ok()).map(|d| d > max_age).unwrap_or(false);
            if old && std::fs::remove_file(&p).is_ok() {
                n += 1;
            }
        }
        n
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_get_dedup_and_handle_parsing() {
        let s = OriginalStore::memory_only();
        let a = s.put("hello\nworld");
        let b = s.put("hello\nworld");
        assert_eq!(a, b);
        assert_eq!(&*s.get(&a).unwrap(), "hello\nworld");
        assert_eq!(&*s.get(&handle_for(&a)).unwrap(), "hello\nworld");
        assert_eq!(s.len(), 1);
        assert!(parse_handle("../../etc/passwd").is_none());
        assert!(parse_handle("compact:zz").is_none());
        assert!(s.get("nothex!!").is_none());
    }

    #[test]
    fn eviction_is_bounded() {
        let s = OriginalStore::new(1, None); // clamped to 1 MiB
        let big = "x".repeat(600_000);
        let a = s.put(&format!("{big}1"));
        let b = s.put(&format!("{big}2"));
        let c = s.put(&format!("{big}3"));
        assert!(s.get(&a).is_none());
        assert!(s.get(&b).is_some() || s.get(&c).is_some());
    }

    #[tokio::test]
    async fn disk_survives_memory_loss() {
        let dir = tempfile::tempdir().unwrap();
        let s1 = OriginalStore::new(1 << 20, Some(dir.path().to_path_buf()));
        let id = s1.put("persist me");
        // wait for the blocking write
        for _ in 0..50 {
            if dir.path().join(format!("{id}.txt")).exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let s2 = OriginalStore::new(1 << 20, Some(dir.path().to_path_buf()));
        assert!(s2.get(&id).is_none());
        assert_eq!(&*s2.get_async(&id).await.unwrap(), "persist me");
    }
}
