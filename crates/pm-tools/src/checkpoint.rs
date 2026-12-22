//! Shadow-git checkpoints.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use pm_types::{Checkpoint, CheckpointDiff, Checkpointer, FileChangeStatus, FileDiff, PmError, PmResult};
use tokio::process::Command;

use crate::util::best_canonical;

const EXCLUDES: &[&str] = &[
    "node_modules/", "target/", "dist/", ".git/", "build/", ".venv/", "__pycache__/", "*.log",
    // Secrets must never be copied into the shadow repository (it is a plain, unencrypted git object store that
    // could be diffed, exported or committed by mistake).
    ".env", ".env.*", "*.env", ".envrc", ".npmrc", ".pypirc", ".netrc", ".git-credentials", ".htpasswd", "*.pem", "*.key", "*.p12", "*.pfx",
    "*.jks", "*.keystore", "id_rsa", "id_rsa.*", "id_dsa", "id_ecdsa", "id_ed25519", "*.kdbx", "credentials.json", "service-account*.json",
    "secrets.json", "secrets.yml", "secrets.yaml", ".aws/", ".ssh/", ".gnupg/", ".docker/config.json", "terraform.tfstate", "terraform.tfstate.*",
    "*.tfvars", "kubeconfig", ".kube/config",
];
const GIT_TIMEOUT: Duration = Duration::from_secs(30);
const GIT_LONG_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_FILE_DIFF: usize = 100_000;
const MAX_DIFF_FILES: usize = 500;
/// Untracked files larger than this are left out of snapshots (model weights, datasets, disk images, videos):
/// copying them into the shadow repository took minutes and gigabytes, and the 180 s timeout then left the
/// snapshot half done. Such files are neither shown in checkpoint diffs nor touched by a restore.
const MAX_SNAPSHOT_FILE: u64 = 50 * 1024 * 1024;
/// An `index.lock` older than this was left by a git process that died (app crash, kill on timeout).
const STALE_LOCK_AGE: Duration = Duration::from_secs(10 * 60);

pub struct GitCheckpointer {
    data_dir: PathBuf,
    locks: std::sync::Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
}

fn fnv1a(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

struct GitOut {
    ok: bool,
    stdout: String,
    stderr: String,
}

impl GitCheckpointer {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir, locks: Default::default() }
    }

    /// Is `git` available on PATH?
    pub async fn available() -> bool {
        let mut c = Command::new("git");
        c.arg("--version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        c.creation_flags(0x0800_0000);
        matches!(tokio::time::timeout(GIT_TIMEOUT, c.status()).await, Ok(Ok(s)) if s.success())
    }

    fn shadow_dir(&self, project: &Path) -> PathBuf {
        let canon = best_canonical(project);
        let key = canon.to_string_lossy().to_lowercase().replace('\\', "/");
        self.data_dir.join("checkpoints").join(fnv1a(&key))
    }

    fn lock_for(&self, shadow: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let mut g = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        g.entry(shadow.to_path_buf()).or_default().clone()
    }

    async fn git(&self, shadow: &Path, work: &Path, args: &[&str], timeout: Duration) -> PmResult<GitOut> {
        let mut c = Command::new("git");
        c.arg(format!("--git-dir={}", shadow.display()))
            .arg(format!("--work-tree={}", work.display()))
            .args([
                "-c", "core.quotepath=off", "-c", "core.autocrlf=false", "-c", "core.safecrlf=false", "-c", "core.longpaths=true",
                "-c", "gc.auto=0", "-c", "core.fsmonitor=false",
            ])
            // A global `core.hooksPath` would run the user's post-checkout / post-commit / reference-transaction
            // hooks against the shadow repository (`--no-verify` only skips pre-commit and commit-msg).
            .arg("-c")
            .arg(format!("core.hooksPath={}", shadow.join("polymind-no-hooks").display()))
            .args(args)
            .current_dir(work)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            // File names are passed as pathspecs: `*`, `?`, `[` and `:(...)` in a name must match only that file.
            .env("GIT_LITERAL_PATHSPECS", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // Variables inherited from a parent git process (e.g. the app started from a hook) would point the
        // commands at the user's real repository / index instead of the shadow one.
        for v in [
            "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_COMMON_DIR",
            "GIT_NAMESPACE", "GIT_CEILING_DIRECTORIES", "GIT_CONFIG_PARAMETERS", "GIT_CONFIG_COUNT",
        ] {
            c.env_remove(v);
        }
        #[cfg(windows)]
        c.creation_flags(0x0800_0000);
        let out = match tokio::time::timeout(timeout, c.output()).await {
            Ok(r) => r.map_err(|e| PmError::other(format!("cannot run git: {e}")))?,
            Err(_) => {
                // The killed git process cannot remove its `index.lock`; every later `git add` would fail on it and
                // snapshots would silently stop. Callers hold the per-repository lock, so no other git runs here.
                let _ = tokio::fs::remove_file(shadow.join("index.lock")).await;
                return Err(PmError::other(format!("git {} timed out", args.first().unwrap_or(&""))));
            }
        };
        Ok(GitOut {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    async fn git_ok(&self, shadow: &Path, work: &Path, args: &[&str], timeout: Duration) -> PmResult<String> {
        let o = self.git(shadow, work, args, timeout).await?;
        if o.ok {
            Ok(o.stdout)
        } else {
            Err(PmError::other(format!("git {} failed: {}", args.first().unwrap_or(&""), o.stderr.trim())))
        }
    }

    async fn ensure_repo(&self, shadow: &Path, work: &Path) -> PmResult<()> {
        if shadow.join("HEAD").exists() {
            // Refresh the exclude list of repositories created by older versions.
            let info = shadow.join("info");
            let _ = tokio::fs::create_dir_all(&info).await;
            let _ = tokio::fs::write(info.join("exclude"), EXCLUDES.join("\n") + "\n").await;
            return Ok(());
        }
        tokio::fs::create_dir_all(shadow).await?;
        self.git_ok(shadow, work, &["init", "-q"], GIT_TIMEOUT).await?;
        for (k, v) in [
            ("user.name", "Polymind"),
            ("user.email", "checkpoints@polymind.local"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            self.git_ok(shadow, work, &["config", k, v], GIT_TIMEOUT).await?;
        }
        let info = shadow.join("info");
        tokio::fs::create_dir_all(&info).await?;
        tokio::fs::write(info.join("exclude"), EXCLUDES.join("\n") + "\n").await?;
        Ok(())
    }

    /// Remove an `index.lock` left behind by a git process that died (the app was killed mid-snapshot).
    /// Called with the per-repository lock held.
    async fn clear_stale_lock(shadow: &Path) {
        let lock = shadow.join("index.lock");
        let old = tokio::fs::metadata(&lock)
            .await
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_LOCK_AGE);
        if old {
            let _ = tokio::fs::remove_file(&lock).await;
        }
    }

    /// Rewrite `info/exclude`: the fixed list plus every untracked file over [`MAX_SNAPSHOT_FILE`], so the
    /// following `git add -A` skips them. Best effort: on any failure only the fixed list applies.
    async fn refresh_excludes(&self, shadow: &Path, work: &Path) {
        let info = shadow.join("info");
        let _ = tokio::fs::create_dir_all(&info).await;
        let base = EXCLUDES.join("\n") + "\n";
        if tokio::fs::write(info.join("exclude"), &base).await.is_err() {
            return;
        }
        let Ok(o) = self.git(shadow, work, &["ls-files", "-z", "--others", "--exclude-standard"], GIT_LONG_TIMEOUT).await else { return };
        if !o.ok {
            return;
        }
        let work = work.to_path_buf();
        let big = tokio::task::spawn_blocking(move || {
            o.stdout
                .split('\0')
                .filter(|n| !n.is_empty())
                .filter(|n| std::fs::symlink_metadata(work.join(n)).is_ok_and(|m| m.is_file() && m.len() > MAX_SNAPSHOT_FILE))
                .filter_map(literal_exclude)
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        if !big.is_empty() {
            let _ = tokio::fs::write(info.join("exclude"), base + &big.join("\n") + "\n").await;
        }
    }

    async fn has_head(&self, shadow: &Path, work: &Path) -> bool {
        self.git(shadow, work, &["rev-parse", "--verify", "-q", "HEAD"], GIT_TIMEOUT).await.map(|o| o.ok).unwrap_or(false)
    }

    /// Parse `diff --name-status -z` output (`STATUS\0path\0...`, renames disabled) into (status char, path).
    /// NUL separation keeps names with spaces, quotes, tabs, newlines or non-ASCII characters intact
    /// (the line format C-quotes such names).
    fn parse_name_status(s: &str) -> Vec<(char, String)> {
        let mut out = Vec::new();
        let mut it = s.split('\0');
        while let (Some(st), Some(p)) = (it.next(), it.next()) {
            let Some(st) = st.trim_start_matches(['\n', '\r']).chars().next() else { break };
            if p.is_empty() {
                break;
            }
            out.push((st, p.to_string()));
        }
        out
    }
}

/// Anchored gitignore pattern that matches exactly the file `name` (a path relative to the work tree, `/`
/// separated): every glob or otherwise special character is backslash-escaped. `None` for names a pattern
/// line cannot hold (line breaks).
fn literal_exclude(name: &str) -> Option<String> {
    if name.contains(['\n', '\r']) {
        return None;
    }
    let mut p = String::with_capacity(name.len() + 8);
    p.push('/');
    for ch in name.chars() {
        if matches!(ch, '\\' | '*' | '?' | '[' | ']' | '!' | '#' | ' ') {
            p.push('\\');
        }
        p.push(ch);
    }
    Some(p)
}

#[async_trait::async_trait]
impl Checkpointer for GitCheckpointer {
    async fn snapshot(&self, project_root: &Path, session_id: &str, message_id: &str, label: Option<String>) -> PmResult<Option<Checkpoint>> {
        if !project_root.is_dir() || !Self::available().await {
            return Ok(None);
        }
        let work = best_canonical(project_root);
        let shadow = self.shadow_dir(&work);
        let lock = self.lock_for(&shadow);
        let _g = lock.lock().await;
        self.ensure_repo(&shadow, &work).await?;
        Self::clear_stale_lock(&shadow).await;
        self.refresh_excludes(&shadow, &work).await;
        self.git_ok(&shadow, &work, &["add", "-A", "--ignore-errors"], GIT_LONG_TIMEOUT).await.ok();
        let first = !self.has_head(&shadow, &work).await;
        let names = self
            .git_ok(&shadow, &work, &["diff", "--cached", "--name-only", "--no-renames"], GIT_TIMEOUT)
            .await
            .unwrap_or_default();
        let changed = names.lines().filter(|l| !l.trim().is_empty()).count();
        if changed == 0 && !first {
            return Ok(None);
        }
        let msg = format!(
            "polymind checkpoint\n\nsession: {session_id}\nmessage: {message_id}{}",
            label.as_ref().map(|l| format!("\nlabel: {l}")).unwrap_or_default()
        );
        let mut args = vec!["commit", "-q", "--no-verify", "--no-gpg-sign", "-m", &msg];
        if changed == 0 {
            args.push("--allow-empty");
        }
        self.git_ok(&shadow, &work, &args, GIT_LONG_TIMEOUT).await?;
        let commit = self.git_ok(&shadow, &work, &["rev-parse", "HEAD"], GIT_TIMEOUT).await?.trim().to_string();
        Ok(Some(Checkpoint {
            id: uuid::Uuid::new_v4().to_string(),
            session_id: session_id.to_string(),
            message_id: message_id.to_string(),
            commit,
            created_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0),
            files_changed: changed as u32,
            label,
        }))
    }

    async fn diff(&self, project_root: &Path, cp: &Checkpoint) -> PmResult<CheckpointDiff> {
        let work = best_canonical(project_root);
        let shadow = self.shadow_dir(&work);
        if !shadow.join("HEAD").exists() {
            return Err(PmError::NotFound("no checkpoints exist for this project".into()));
        }
        let lock = self.lock_for(&shadow);
        let _g = lock.lock().await;
        Self::clear_stale_lock(&shadow).await;
        self.refresh_excludes(&shadow, &work).await;
        self.git_ok(&shadow, &work, &["add", "-A", "--ignore-errors"], GIT_LONG_TIMEOUT).await.ok();
        let ns = self
            .git_ok(&shadow, &work, &["diff", "--cached", "--name-status", "-z", "--no-renames", &cp.commit], GIT_TIMEOUT)
            .await?;
        let mut files = Vec::new();
        for (st, path) in Self::parse_name_status(&ns).into_iter().take(MAX_DIFF_FILES) {
            let status = match st {
                'A' => FileChangeStatus::Added,
                'D' => FileChangeStatus::Deleted,
                _ => FileChangeStatus::Modified,
            };
            let mut diff = self
                .git(&shadow, &work, &["diff", "--cached", "--no-renames", "--no-color", &cp.commit, "--", &path], GIT_TIMEOUT)
                .await
                .map(|o| o.stdout)
                .unwrap_or_default();
            if diff.len() > MAX_FILE_DIFF {
                let mut cut = MAX_FILE_DIFF;
                while !diff.is_char_boundary(cut) {
                    cut -= 1;
                }
                diff.truncate(cut);
                diff.push_str("\n... [diff truncated]\n");
            }
            files.push(FileDiff { path, status, diff });
        }
        Ok(CheckpointDiff { files })
    }

    async fn restore(&self, project_root: &Path, cp: &Checkpoint) -> PmResult<()> {
        let work = best_canonical(project_root);
        let shadow = self.shadow_dir(&work);
        if !shadow.join("HEAD").exists() {
            return Err(PmError::NotFound("no checkpoints exist for this project".into()));
        }
        let lock = self.lock_for(&shadow);
        let _g = lock.lock().await;
        Self::clear_stale_lock(&shadow).await;
        self.refresh_excludes(&shadow, &work).await;
        self.git_ok(&shadow, &work, &["add", "-A", "--ignore-errors"], GIT_LONG_TIMEOUT).await.ok();
        let ns = self
            .git_ok(&shadow, &work, &["diff", "--cached", "--name-status", "-z", "--no-renames", &cp.commit], GIT_TIMEOUT)
            .await?;
        let mut to_checkout: Vec<String> = Vec::new();
        for (st, path) in Self::parse_name_status(&ns) {
            if path.split(['/', '\\']).any(|c| c == "..") {
                continue;
            }
            if st == 'A' {
                let full = work.join(&path);
                let _ = tokio::fs::remove_file(&full).await;
                // prune now-empty parent directories (never the root)
                let mut dir = full.parent().map(Path::to_path_buf);
                while let Some(d) = dir {
                    if d == work || !d.starts_with(&work) || tokio::fs::remove_dir(&d).await.is_err() {
                        break;
                    }
                    dir = d.parent().map(Path::to_path_buf);
                }
            } else {
                to_checkout.push(path);
            }
        }
        for chunk in to_checkout.chunks(100) {
            let mut args: Vec<&str> = vec!["checkout", "-q", "-f", &cp.commit, "--"];
            args.extend(chunk.iter().map(String::as_str));
            self.git_ok(&shadow, &work, &args, GIT_LONG_TIMEOUT).await?;
        }
        // keep the shadow index in sync with the restored tree
        self.git(&shadow, &work, &["read-tree", &cp.commit], GIT_TIMEOUT).await.ok();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finding 20: secret files are never copied into the shadow repository.
    #[tokio::test]
    async fn secrets_are_not_checkpointed() {
        if !GitCheckpointer::available().await {
            return;
        }
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let p = proj.path();
        std::fs::write(p.join("a.txt"), "code\n").unwrap();
        for f in [".env", ".env.local", ".npmrc", "id_rsa", "server.pem", "prod.env", "credentials.json"] {
            std::fs::write(p.join(f), "SECRET=hunter2\n").unwrap();
        }
        std::fs::create_dir_all(p.join(".ssh")).unwrap();
        std::fs::write(p.join(".ssh/config"), "x").unwrap();
        let cp = GitCheckpointer::new(data.path().to_path_buf());
        let c = cp.snapshot(p, "s", "m", None).await.unwrap().expect("snapshot");
        assert_eq!(c.files_changed, 1, "only a.txt may be tracked");
        // the secret bytes are nowhere in the shadow repository
        let mut hits = 0;
        let mut stack = vec![data.path().to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let path = e.path();
                if path.is_dir() {
                    stack.push(path);
                } else if std::fs::read(&path).map(|b| b.windows(7).any(|w| w == b"hunter2")).unwrap_or(false) {
                    hits += 1;
                }
            }
        }
        assert_eq!(hits, 0);
    }

    #[test]
    fn literal_exclude_escapes_globs() {
        assert_eq!(literal_exclude("a/b.bin").as_deref(), Some("/a/b.bin"));
        assert_eq!(literal_exclude("#x [1]*?! .bin").as_deref(), Some("/\\#x\\ \\[1\\]\\*\\?\\!\\ .bin"));
        assert_eq!(literal_exclude("tail "), Some("/tail\\ ".to_string()));
        assert!(literal_exclude("new\nline").is_none());
    }

    /// Huge untracked files stay out of the shadow repository, and a stale `index.lock` (git killed mid-add)
    /// no longer stops every later snapshot.
    #[tokio::test]
    async fn big_files_skipped_and_stale_lock_cleared() {
        if !GitCheckpointer::available().await {
            return;
        }
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let p = proj.path();
        std::fs::write(p.join("a.txt"), "one\n").unwrap();
        for n in ["model.gguf", "we ird [1]*.bin"] {
            // sparse: instant to create, but git would still read and compress every byte
            std::fs::File::create(p.join(n)).unwrap().set_len(MAX_SNAPSHOT_FILE + 1).unwrap();
        }
        std::fs::write(p.join("[1].bin"), "small, must not be caught by the escaped pattern\n").unwrap();
        let cp = GitCheckpointer::new(data.path().to_path_buf());
        let c1 = cp.snapshot(p, "s", "m1", None).await.unwrap().expect("snapshot");
        assert_eq!(c1.files_changed, 2, "only a.txt and [1].bin are tracked");
        let shadow = cp.shadow_dir(&best_canonical(p));
        let lock = shadow.join("index.lock");
        std::fs::write(&lock, "").unwrap();
        let old = std::time::SystemTime::now() - STALE_LOCK_AGE - Duration::from_secs(60);
        std::fs::File::options().write(true).open(&lock).unwrap().set_modified(old).unwrap();
        std::fs::write(p.join("a.txt"), "two\n").unwrap();
        let c2 = cp.snapshot(p, "s", "m2", None).await.unwrap().expect("snapshot after a stale lock");
        assert_eq!(c2.files_changed, 1);
        let d = cp.diff(p, &c1).await.unwrap();
        assert_eq!(d.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), vec!["a.txt"]);
        cp.restore(p, &c1).await.unwrap();
        assert_eq!(std::fs::read_to_string(p.join("a.txt")).unwrap(), "one\n");
        assert_eq!(std::fs::metadata(p.join("model.gguf")).unwrap().len(), MAX_SNAPSHOT_FILE + 1, "restore leaves big files alone");
    }

    #[test]
    fn name_status_z_parsing() {
        let v = GitCheckpointer::parse_name_status("M\0a b.txt\0A\0 lead\ttab\0D\0q\"uote\nnl.txt\0");
        assert_eq!(
            v,
            vec![('M', "a b.txt".to_string()), ('A', " lead\ttab".to_string()), ('D', "q\"uote\nnl.txt".to_string())]
        );
        assert!(GitCheckpointer::parse_name_status("").is_empty());
    }

    /// Names that git would C-quote, and names that look like pathspec globs, round-trip through restore.
    #[tokio::test]
    async fn restore_handles_special_file_names() {
        if !GitCheckpointer::available().await {
            return;
        }
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let p = proj.path();
        let names = ["sp ace.txt", "q\"uote.txt", "ünï.txt", "*.txt", "[a].txt", "a.txt"];
        for n in names {
            std::fs::write(p.join(n), "v1\n").unwrap();
        }
        let cp = GitCheckpointer::new(data.path().to_path_buf());
        let c1 = cp.snapshot(p, "s", "m1", None).await.unwrap().expect("snapshot");
        std::fs::write(p.join("*.txt"), "v2\n").unwrap();
        std::fs::write(p.join("q\"uote.txt"), "v2\n").unwrap();
        std::fs::write(p.join("ünï.txt"), "v2\n").unwrap();
        std::fs::write(p.join("new \"file\".txt"), "x\n").unwrap();
        let d = cp.diff(p, &c1).await.unwrap();
        let mut paths: Vec<_> = d.files.iter().map(|f| f.path.clone()).collect();
        paths.sort();
        assert_eq!(paths, vec!["*.txt", "new \"file\".txt", "q\"uote.txt", "ünï.txt"]);
        assert!(d.files.iter().all(|f| !f.diff.is_empty()), "every file has a diff");
        // `*.txt` is a literal name, not a glob: its diff shows only that file
        let star = d.files.iter().find(|f| f.path == "*.txt").unwrap();
        assert!(!star.diff.contains("uote") && !star.diff.contains("new "), "{}", star.diff);
        cp.restore(p, &c1).await.unwrap();
        for n in ["*.txt", "q\"uote.txt", "ünï.txt", "sp ace.txt", "[a].txt"] {
            assert_eq!(std::fs::read_to_string(p.join(n)).unwrap(), "v1\n", "{n}");
        }
        assert!(!p.join("new \"file\".txt").exists());
    }

    #[tokio::test]
    async fn snapshot_diff_restore() {
        if !GitCheckpointer::available().await {
            eprintln!("git missing; skipping");
            return;
        }
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let p = proj.path();
        std::fs::write(p.join("a.txt"), "one\n").unwrap();
        std::fs::create_dir_all(p.join("node_modules")).unwrap();
        std::fs::write(p.join("node_modules/x.js"), "ignored").unwrap();
        let cp = GitCheckpointer::new(data.path().to_path_buf());

        let c1 = cp.snapshot(p, "s1", "m1", Some("start".into())).await.unwrap().expect("first snapshot");
        assert_eq!(c1.files_changed, 1);
        // no changes -> None
        assert!(cp.snapshot(p, "s1", "m2", None).await.unwrap().is_none());

        // modify, add
        std::fs::write(p.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::create_dir_all(p.join("sub")).unwrap();
        std::fs::write(p.join("sub/new.txt"), "new\n").unwrap();
        std::fs::write(p.join("node_modules/y.js"), "still ignored").unwrap();
        let d = cp.diff(p, &c1).await.unwrap();
        let by: HashMap<_, _> = d.files.iter().map(|f| (f.path.clone(), f)).collect();
        assert_eq!(by.len(), 2, "{:?}", d.files.iter().map(|f| &f.path).collect::<Vec<_>>());
        assert_eq!(by["a.txt"].status, FileChangeStatus::Modified);
        assert!(by["a.txt"].diff.contains("+two"));
        assert_eq!(by["sub/new.txt"].status, FileChangeStatus::Added);

        let c2 = cp.snapshot(p, "s1", "m3", None).await.unwrap().expect("second snapshot");
        assert_eq!(c2.files_changed, 2);

        cp.restore(p, &c1).await.unwrap();
        assert_eq!(std::fs::read_to_string(p.join("a.txt")).unwrap(), "one\n");
        assert!(!p.join("sub/new.txt").exists());
        assert!(!p.join("sub").exists());
        assert!(p.join("node_modules/y.js").exists(), "ignored files untouched");

        // and forward again
        cp.restore(p, &c2).await.unwrap();
        assert_eq!(std::fs::read_to_string(p.join("a.txt")).unwrap(), "one\ntwo\n");
        assert!(p.join("sub/new.txt").exists());
    }
}
