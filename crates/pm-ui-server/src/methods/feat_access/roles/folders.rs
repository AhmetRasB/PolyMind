//! Where the folders of chats and projects are. A drive that hangs (a network share that went away) answers no question
//! about its folders, not even with an error, and a thread that asked cannot be called back. So folders are asked in
//! threads kept for that, with a time limit for whoever waits, and one that is still waiting for its answer is not
//! asked again.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

use crate::methods::users::clean_path;

/// What tells one folder from another: the folder itself, however its path is written.
#[cfg(unix)]
pub(super) type FolderKey = (u64, u64);
#[cfg(not(unix))]
pub(super) type FolderKey = String;

#[cfg(unix)]
fn folder_key(p: &Path) -> Option<FolderKey> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(p).ok().filter(|m| m.is_dir()).map(|m| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn folder_key(p: &Path) -> Option<FolderKey> {
    std::fs::canonicalize(p).ok().filter(|p| p.is_dir()).map(|p| p.to_string_lossy().to_lowercase())
}

/// Where a folder is, links followed. `None`: it cannot be found.
fn real_folder(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok().filter(|p| p.is_dir()).map(clean_path)
}

/// What is known about where one chat is.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub(super) struct Clues {
    /// Its folder, as it was given.
    pub folder: Option<PathBuf>,
    /// Where that was the last time it was found.
    pub noted: Option<PathBuf>,
    /// The folder of the project it was opened in by its id.
    pub project: Option<PathBuf>,
}

/// Where a chat is.
pub(super) struct Seen {
    /// Where its folder is now, links followed. `None`: it cannot be found.
    pub found: Option<PathBuf>,
    /// The folders from there outward, then those from its project outward.
    around: Vec<(PathBuf, Option<FolderKey>)>,
}

impl Seen {
    /// What tells the folder itself from others.
    fn key(&self) -> Option<&FolderKey> {
        self.found.as_ref().and(self.around.first()?.1.as_ref())
    }
}

impl Clues {
    /// Only a folder.
    pub fn of(folder: &Path) -> Clues {
        Clues { folder: Some(folder.to_path_buf()), ..Clues::default() }
    }

    /// Asks the drive, for as long as that takes.
    pub fn look(&self) -> Seen {
        #[cfg(test)]
        slow::wait(self);
        let found = self.folder.as_deref().and_then(real_folder);
        let project = self.project.as_ref().map(|p| real_folder(p).unwrap_or_else(|| p.clone()));
        self.outward(found, project, folder_key)
    }

    /// By the paths alone, without asking any drive.
    pub fn guess(&self) -> Seen {
        self.outward(None, self.project.clone(), |_| None)
    }

    fn outward(&self, found: Option<PathBuf>, project: Option<PathBuf>, key: impl Fn(&Path) -> Option<FolderKey>) -> Seen {
        let start = found.as_ref().or(self.noted.as_ref()).or(self.folder.as_ref());
        let around = start.into_iter().chain(&project).flat_map(|p| p.ancestors()).map(|at| (at.to_path_buf(), key(at))).collect();
        Seen { found, around }
    }
}

/// The registered projects, by their folder.
pub(super) struct Registered<'a> {
    projects: &'a [(String, PathBuf)],
    by_path: HashMap<&'a Path, Vec<usize>>,
    by_key: HashMap<&'a FolderKey, Vec<usize>>,
}

impl<'a> Registered<'a> {
    /// A project whose folder was not looked at, or did not answer, is known by its path only.
    pub fn new(projects: &'a [(String, PathBuf)], looked: &'a Looked) -> Registered<'a> {
        let mut r = Registered { projects, by_path: HashMap::new(), by_key: HashMap::new() };
        for (n, (_, path)) in projects.iter().enumerate() {
            r.by_path.entry(path).or_default().push(n);
            if let Some(key) = looked.get(&Clues::of(path)).and_then(|s| s.as_ref()?.key()) {
                r.by_key.entry(key).or_default().push(n);
            }
        }
        r
    }

    /// The projects around a chat, the closest first; those that are one folder stay together.
    pub fn around(&self, seen: &Seen) -> Vec<Vec<String>> {
        let here = |(path, key): &(PathBuf, Option<FolderKey>)| {
            let by_key = key.as_ref().and_then(|k| self.by_key.get(&k));
            let mut all: Vec<usize> = self.by_path.get(path.as_path()).into_iter().chain(by_key).flatten().copied().collect();
            all.sort_unstable();
            all.dedup();
            all.into_iter().map(|n| self.projects[n].0.clone()).collect::<Vec<_>>()
        };
        seen.around.iter().map(here).filter(|same_folder| !same_folder.is_empty()).collect()
    }
}

/// What the drives said. `None`: no answer in time.
pub(super) type Looked = HashMap<Clues, Option<Arc<Seen>>>;

/// Questions that wait for a drive, of all callers, and since when.
static WAITING: LazyLock<Mutex<HashMap<Clues, Instant>>> = LazyLock::new(Default::default);

/// Threads that ask at the same time, those that wait for a slow drive not counted.
const AT_ONCE: usize = 16;
/// Threads of one call, all counted. With more hung folders than this the rest is not reached in time either.
const MOST: usize = 64;
/// A question that takes longer than this does not count for [`AT_ONCE`] any more.
const SLOW: Duration = Duration::from_millis(50);

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

enum Word {
    /// Another caller asks this just now.
    Later(Clues),
    Asked(Clues),
    Answer(Clues, Seen),
    ThreadDone,
}

/// Takes the question off [`WAITING`], also when the thread ends in a panic.
struct Answered<'a>(&'a Clues);

impl Drop for Answered<'_> {
    fn drop(&mut self) {
        lk(&WAITING).remove(self.0);
    }
}

fn ask(queue: &Mutex<VecDeque<Clues>>, tx: &UnboundedSender<Word>) {
    while !tx.is_closed() {
        let Some(clues) = lk(queue).pop_front() else { break };
        {
            let mut waiting = lk(&WAITING);
            if waiting.contains_key(&clues) {
                let _ = tx.send(Word::Later(clues));
                continue;
            }
            waiting.insert(clues.clone(), Instant::now());
        }
        let _ = tx.send(Word::Asked(clues.clone()));
        let answered = Answered(&clues);
        let seen = clues.look();
        drop(answered);
        let _ = tx.send(Word::Answer(clues, seen));
    }
    let _ = tx.send(Word::ThreadDone);
}

/// Finds out where all these are, for `limit` at most. What has waited that long already is not waited for again. An
/// answer is never older than the call: a question that another caller asks just now is asked once more after it.
pub(super) async fn look(wanted: HashSet<Clues>, limit: Duration) -> Looked {
    let end = Instant::now() + limit;
    let mut out: Looked = wanted.into_iter().map(|c| (c, None)).collect();
    let queue: VecDeque<Clues> = {
        let waiting = lk(&WAITING);
        out.keys().filter(|c| waiting.get(*c).is_none_or(|since| since.elapsed() < limit)).cloned().collect()
    };
    let mut open = queue.len();
    let queue = Arc::new(Mutex::new(queue));
    // the threads stop when the receiver is dropped
    let (tx, mut rx) = unbounded_channel();
    let mut asked: HashMap<Clues, Instant> = HashMap::new();
    let mut later: Vec<Clues> = vec![];
    let mut threads = 0;
    while open > 0 {
        let queued = {
            let mut queue = lk(&queue);
            if !later.is_empty() {
                let waiting = lk(&WAITING);
                later.retain(|c| match waiting.get(c) {
                    None => {
                        queue.push_back(c.clone());
                        false
                    }
                    Some(since) if since.elapsed() >= limit => {
                        open -= 1;
                        false
                    }
                    Some(_) => true,
                });
            }
            queue.len()
        };
        let slow = asked.values().filter(|since| since.elapsed() > SLOW).count();
        for _ in threads - slow.min(threads)..queued.min(AT_ONCE) {
            let (queue, tx) = (queue.clone(), tx.clone());
            // not `spawn_blocking`: the app could not close while one of its threads hangs
            if threads == MOST || std::thread::Builder::new().name("folders".into()).spawn(move || ask(&queue, &tx)).is_err() {
                break;
            }
            threads += 1;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let Ok(Some(first)) = tokio::time::timeout(left.min(Duration::from_millis(10)), rx.recv()).await else { continue };
        for word in std::iter::once(first).chain(std::iter::from_fn(|| rx.try_recv().ok())) {
            match word {
                Word::Later(c) => later.push(c),
                Word::Asked(c) => {
                    asked.insert(c, Instant::now());
                }
                Word::Answer(c, seen) => {
                    asked.remove(&c);
                    out.insert(c, Some(Arc::new(seen)));
                    open -= 1;
                }
                Word::ThreadDone => threads -= 1,
            }
        }
    }
    out
}

/// A drive for tests that hangs or is slow.
#[cfg(test)]
pub(super) mod slow {
    use super::*;
    use std::sync::Condvar;

    /// Folder -> how long each question about it, or a folder in it, takes (`None`: until the drive is dropped).
    static DRIVES: Mutex<Vec<(PathBuf, Option<Duration>)>> = Mutex::new(vec![]);
    static CHANGED: Condvar = Condvar::new();

    pub struct Drive(PathBuf);

    impl Drive {
        pub fn new(folder: &Path, takes: Option<Duration>) -> Drive {
            lk(&DRIVES).push((folder.to_path_buf(), takes));
            Drive(folder.to_path_buf())
        }
    }

    impl Drop for Drive {
        fn drop(&mut self) {
            lk(&DRIVES).retain(|(p, _)| *p != self.0);
            CHANGED.notify_all();
        }
    }

    pub fn wait(c: &Clues) {
        let mut drives = lk(&DRIVES);
        loop {
            let on = |d: &Path| [&c.folder, &c.project].into_iter().flatten().any(|p| p.starts_with(d));
            match drives.iter().find(|(d, _)| on(d)).map(|(_, takes)| *takes) {
                None => return,
                Some(Some(takes)) => {
                    drop(drives);
                    return std::thread::sleep(takes);
                }
                Some(None) => drives = CHANGED.wait(drives).unwrap_or_else(|e| e.into_inner()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(folders: &[PathBuf]) -> HashSet<Clues> {
        folders.iter().map(|p| Clues::of(p)).collect()
    }

    #[tokio::test]
    async fn a_hung_folder_holds_up_no_other_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let folders = |of: &str| -> Vec<PathBuf> {
            (0..30).map(|n| root.join(of).join(n.to_string())).inspect(|p| std::fs::create_dir_all(p).unwrap()).collect()
        };
        let (good, hung) = (folders("good"), folders("hung"));
        let drive = slow::Drive::new(&root.join("hung"), None);
        let both: Vec<PathBuf> = hung.iter().chain(&good).cloned().collect();
        let limit = Duration::from_secs(2);
        let seen = look(all(&both), limit).await;
        for p in &both {
            let at = seen[&Clues::of(p)].as_ref().map(|s| s.found.clone());
            assert_eq!(at, good.contains(p).then(|| Some(p.clone())), "{p:?}");
        }
        // not asked again, and nobody waits for it again
        let at = Instant::now();
        assert!(look(all(&hung), limit).await.values().all(Option::is_none));
        assert!(at.elapsed() < limit / 2);
        assert_eq!(lk(&WAITING).keys().filter(|c| c.folder.as_ref().is_some_and(|p| p.starts_with(&root))).count(), 30);
        // it answers again
        drop(drive);
        while lk(&WAITING).keys().any(|c| c.folder.as_ref().is_some_and(|p| p.starts_with(&root))) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(look(all(&both), Duration::from_secs(30)).await.values().all(Option::is_some));
    }

    #[tokio::test]
    async fn two_callers_get_their_own_answer() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let _drive = slow::Drive::new(&root, Some(Duration::from_millis(100)));
        let long = Duration::from_secs(30);
        let one = || HashSet::from([Clues::of(&root)]);
        let (a, b) = tokio::join!(look(one(), long), look(one(), long));
        assert!(a.into_values().chain(b.into_values()).all(|s| s.unwrap().found.as_deref() == Some(root.as_path())));
    }
}
