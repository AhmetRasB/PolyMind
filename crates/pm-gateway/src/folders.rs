//! Is a folder there? Asked with a time limit: a network drive that does not answer can hold such a question for minutes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::watch;

/// How long a folder may take to answer.
const LIMIT: Duration = Duration::from_secs(5);

/// What is known about a folder now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderState {
    There,
    /// Not there, or not a folder.
    Missing,
    /// No answer in time: it is not known whether it is there.
    NoAnswer,
}

/// Looks a folder up; may block.
pub type FolderLookup = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

type Pending = HashMap<PathBuf, watch::Receiver<Option<bool>>>;

pub(crate) struct Folders {
    how: Mutex<(FolderLookup, Duration)>,
    /// Lookups that have not ended. A folder is looked up once at a time, so a drive that hangs holds one thread per
    /// folder, however often its automations run.
    pending: Arc<Mutex<Pending>>,
}

impl Default for Folders {
    fn default() -> Self {
        Self { how: Mutex::new((Arc::new(|p: &Path| p.is_dir()), LIMIT)), pending: Default::default() }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Folders {
    pub(crate) fn set(&self, look: FolderLookup, limit: Duration) {
        *lock(&self.how) = (look, limit);
    }

    pub(crate) async fn state(&self, dir: &Path) -> FolderState {
        let (look, limit) = lock(&self.how).clone();
        let Some(mut answer) = self.ask(dir, look) else { return FolderState::NoAnswer };
        let answered = tokio::time::timeout(limit, answer.wait_for(Option::is_some)).await;
        match answered {
            Ok(Ok(there)) if *there == Some(true) => FolderState::There,
            Ok(Ok(_)) => FolderState::Missing,
            _ => FolderState::NoAnswer,
        }
    }

    /// Joins the lookup of this folder that is going on, or starts one. On a thread of its own: one that hangs must not
    /// use up the threads the rest of the program does its blocking work on.
    fn ask(&self, dir: &Path, look: FolderLookup) -> Option<watch::Receiver<Option<bool>>> {
        let mut pending = lock(&self.pending);
        // (one whose thread ended without an answer is asked again)
        if let Some(rx) = pending.get(dir).filter(|rx| rx.has_changed().is_ok()) {
            return Some(rx.clone());
        }
        let (tx, rx) = watch::channel(None);
        let (path, list) = (dir.to_path_buf(), self.pending.clone());
        let work = move || {
            let there = look(&path);
            lock(&list).remove(&path);
            let _ = tx.send(Some(there));
        };
        std::thread::Builder::new().name("folder-check".into()).spawn(work).ok()?;
        pending.insert(dir.to_path_buf(), rx.clone());
        Some(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn a_folder_is_there_or_missing() {
        let folders = Folders::default();
        let dir = std::env::temp_dir().join(format!("pm-folders-{}", uuid::Uuid::new_v4()));
        assert_eq!(folders.state(&dir).await, FolderState::Missing);
        std::fs::write(&dir, "x").unwrap();
        assert_eq!(folders.state(&dir).await, FolderState::Missing, "a file is no folder");
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(folders.state(&dir).await, FolderState::There);
        std::fs::remove_dir(&dir).unwrap();
        assert!(lock(&folders.pending).is_empty());
    }

    #[tokio::test]
    async fn a_folder_that_hangs_is_looked_up_once_and_holds_up_no_other() {
        let folders = Folders::default();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (held, asked) = (Mutex::new(held), Arc::new(AtomicUsize::new(0)));
        let count = asked.clone();
        let look = move |p: &Path| {
            if p.ends_with("hangs") {
                count.fetch_add(1, Ordering::SeqCst);
                let _ = held.lock().unwrap().recv();
            }
            true
        };
        folders.set(Arc::new(look), Duration::from_millis(50));
        for _ in 0..3 {
            assert_eq!(folders.state(Path::new("/x/hangs")).await, FolderState::NoAnswer);
        }
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        lock(&folders.how).1 = Duration::from_secs(20);
        assert_eq!(folders.state(Path::new("/x/other")).await, FolderState::There);
        drop(release);
        assert_eq!(folders.state(Path::new("/x/hangs")).await, FolderState::There, "it is asked again once it answers");
    }
}
