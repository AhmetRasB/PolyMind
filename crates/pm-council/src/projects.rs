//! `project_selector.py`: scan candidate project folders (same detection rules) and pick by number / name.

use std::path::{Path, PathBuf};

use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    /// 1-based, in the sorted order.
    pub index: usize,
    /// Real location (symlinks and aliases such as macOS `/var` -> `/private/var` resolved): the identity of the
    /// project for run locks and saved roles.
    pub canonical_path: String,
    /// NFC-normalised folder name.
    pub name: String,
    pub path: PathBuf,
    /// `YYYY-MM-DD HH:MM` or `-`.
    pub modified: String,
    pub has_git: bool,
}

/// The real location of a project folder: symlinks and OS aliases resolved (`/var` -> `/private/var` on macOS),
/// trailing separators and `.` segments dropped, Windows verbatim prefix removed. A path that does not exist (yet)
/// resolves its nearest existing parent and keeps the rest. Empty stays empty.
pub fn canonical_project_path(path: &str) -> String {
    let raw = path.trim();
    if raw.is_empty() {
        return String::new();
    }
    let p = Path::new(raw);
    let mut tail: Vec<std::ffi::OsString> = vec![];
    let mut cur = p.to_path_buf();
    let base = loop {
        if let Ok(c) = std::fs::canonicalize(&cur) {
            break Some(c);
        }
        match (cur.file_name().map(|f| f.to_os_string()), cur.parent().map(Path::to_path_buf)) {
            (Some(name), Some(parent)) if !parent.as_os_str().is_empty() => {
                tail.push(name);
                cur = parent;
            }
            _ => break None,
        }
    };
    let mut out = match base {
        Some(b) => b,
        None => PathBuf::from(raw),
    };
    for seg in tail.iter().rev() {
        if seg != "." {
            out.push(seg);
        }
    }
    let mut s = out.to_string_lossy().into_owned();
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        s = rest.to_string();
    }
    while s.len() > 1 && (s.ends_with('/') || s.ends_with('\\')) && !s.ends_with(":\\") {
        s.pop();
    }
    s
}

/// Stable lock / storage key of a project: [`canonical_project_path`], forward slashes, lower case.
pub fn project_key(path: &str) -> String {
    canonical_project_path(path).replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// `SOURCE_DIR`: `AGENT_COUNCIL_SOURCE_DIR` / `AJAN_SOURCE_DIR`, else the parent of the current directory.
pub fn default_source_dir() -> PathBuf {
    for k in ["AGENT_COUNCIL_SOURCE_DIR", "AJAN_SOURCE_DIR"] {
        if let Ok(v) = std::env::var(k) {
            if !v.trim().is_empty() {
                return PathBuf::from(v);
            }
        }
    }
    std::env::current_dir().ok().and_then(|d| d.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

/// Folders Polymind keeps in its own data directory: they are never projects, even when the scan is pointed there.
const INTERNAL_DIRS: &[&str] = &["checkpoints", "ide-trash"];

/// Blocking implementation of [`scan_projects`].
pub fn scan_projects_blocking(source_dir: &Path) -> Vec<ProjectInfo> {
    let Ok(rd) = std::fs::read_dir(source_dir) else { return vec![] };
    let mut dirs: Vec<(String, PathBuf)> = vec![];
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || INTERNAL_DIRS.contains(&name.as_str()) {
            continue; // dot-folders (also "._*") and Polymind's own folders
        }
        let p = e.path();
        // is_dir() and not is_symlink()
        let Ok(md) = std::fs::symlink_metadata(&p) else { continue };
        if md.file_type().is_symlink() || !md.is_dir() {
            continue;
        }
        dirs.push((name, p));
    }
    dirs.sort_by_key(|(n, _)| n.to_lowercase());
    dirs.into_iter()
        .enumerate()
        .map(|(i, (name, path))| {
            let modified = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_else(|_| "-".to_string());
            ProjectInfo { index: i + 1, name: name.nfc().collect(), has_git: path.join(".git").exists(), canonical_path: canonical_project_path(&path.to_string_lossy()), path, modified }
        })
        .collect()
}

/// Scan and list projects under `source_dir`.
pub async fn scan_projects(source_dir: &Path) -> Vec<ProjectInfo> {
    let d = source_dir.to_path_buf();
    tokio::task::spawn_blocking(move || scan_projects_blocking(&d)).await.unwrap_or_default()
}

/// `f <keyword>` filter of the selector table.
pub fn filter_projects<'a>(projects: &'a [ProjectInfo], filter_text: &str) -> Vec<&'a ProjectInfo> {
    if filter_text.is_empty() {
        return projects.iter().collect();
    }
    let term = filter_text.to_lowercase();
    projects.iter().filter(|p| p.name.to_lowercase().contains(&term)).collect()
}

/// Selection logic of `interactive_select_project`: number, exact name or a unique partial match.
/// `Err` carries the candidates when the choice is ambiguous (empty = not found).
pub fn find_project<'a>(projects: &'a [ProjectInfo], choice: &str) -> Result<&'a ProjectInfo, Vec<&'a ProjectInfo>> {
    let choice: String = choice.trim().nfc().collect();
    if choice.is_empty() {
        return Err(vec![]);
    }
    if choice.chars().all(|c| c.is_ascii_digit()) {
        let n: usize = choice.parse().unwrap_or(0);
        return projects.iter().find(|p| p.index == n).ok_or_default();
    }
    let lc = choice.to_lowercase();
    if let Some(p) = projects.iter().find(|p| p.name.to_lowercase() == lc) {
        return Ok(p);
    }
    let partial: Vec<&ProjectInfo> = projects.iter().filter(|p| p.name.to_lowercase().contains(&lc)).collect();
    if partial.len() == 1 {
        Ok(partial[0])
    } else {
        Err(partial)
    }
}

trait OkOrDefault<'a> {
    fn ok_or_default(self) -> Result<&'a ProjectInfo, Vec<&'a ProjectInfo>>;
}
impl<'a> OkOrDefault<'a> for Option<&'a ProjectInfo> {
    fn ok_or_default(self) -> Result<&'a ProjectInfo, Vec<&'a ProjectInfo>> {
        self.ok_or_else(Vec::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_rules() {
        let d = tempfile::tempdir().unwrap();
        for n in ["beta", "Alpha", ".hidden", "._mac", "gamma", "checkpoints", "ide-trash"] {
            std::fs::create_dir(d.path().join(n)).unwrap();
        }
        std::fs::create_dir(d.path().join("Alpha/.git")).unwrap();
        std::fs::write(d.path().join("file.txt"), "").unwrap();
        let ps = scan_projects_blocking(d.path());
        let names: Vec<_> = ps.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta", "gamma"]);
        assert!(ps[0].has_git && !ps[1].has_git);
        assert_eq!(ps[2].index, 3);
        assert_eq!(ps[0].modified.len(), 16);
        assert!(!ps[0].canonical_path.is_empty());
        assert!(scan_projects_blocking(&d.path().join("missing")).is_empty());
    }

    #[test]
    fn canonical_path_resolves_aliases_symlinks_and_slashes() {
        let d = tempfile::tempdir().unwrap();
        let real = d.path().join("acme-api");
        std::fs::create_dir(&real).unwrap();
        let canon = canonical_project_path(&real.to_string_lossy());
        assert_eq!(canon, std::fs::canonicalize(&real).unwrap().to_string_lossy());
        // trailing slash, "." segments and a not yet existing tail
        assert_eq!(canonical_project_path(&format!("{}/", real.display())), canon);
        assert_eq!(canonical_project_path(&format!("{}/./", real.display())), canon);
        assert_eq!(canonical_project_path(&format!("{}/new-dir", real.display())), format!("{canon}/new-dir"));
        assert_eq!(project_key(&format!("{}/", real.display())), project_key(&real.to_string_lossy()));
        assert_eq!(canonical_project_path("  "), "");
        #[cfg(unix)]
        {
            let link = d.path().join("alias");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert_eq!(canonical_project_path(&link.to_string_lossy()), canon);
            assert_eq!(project_key(&link.to_string_lossy()), project_key(&real.to_string_lossy()));
        }
        // the macOS temp dir is itself reached through the /var alias: both spellings are one project
        if let Some(alias) = real.to_string_lossy().strip_prefix("/private") {
            assert_eq!(project_key(alias), project_key(&real.to_string_lossy()));
        }
    }

    #[test]
    fn selection() {
        let d = tempfile::tempdir().unwrap();
        for n in ["alpha", "alphabet", "zed"] {
            std::fs::create_dir(d.path().join(n)).unwrap();
        }
        let ps = scan_projects_blocking(d.path());
        assert_eq!(find_project(&ps, "3").unwrap().name, "zed");
        assert!(find_project(&ps, "9").unwrap_err().is_empty());
        assert_eq!(find_project(&ps, "ALPHA").unwrap().name, "alpha");
        assert_eq!(find_project(&ps, "ze").unwrap().name, "zed");
        assert_eq!(find_project(&ps, "alph").unwrap_err().len(), 2);
        assert_eq!(filter_projects(&ps, "BET").len(), 1);
    }
}
