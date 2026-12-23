//! PATH for coding-agent CLIs (claude, codex, gemini, ...).
//!
//! An app started from Finder or a desktop launcher gets a short PATH (`/usr/bin:/bin:/usr/sbin:/sbin`), so a CLI
//! installed with Homebrew or npm is not found, and a CLI that is a Node script cannot find `node`. The CLI lookup and
//! the CLI child process both use this longer PATH: the inherited one first, then the usual install folders that exist.
//! The folder list matches pm-mcp's `augmented_path`, plus the npm, pnpm and Claude Code install folders.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Folders under the home folder where CLIs are commonly installed.
const HOME_DIRS: &[&str] = &[
    ".local/bin",
    ".cargo/bin",
    ".bun/bin",
    ".deno/bin",
    ".volta/bin",
    "go/bin",
    ".npm-global/bin",
    ".claude/local",
    "Library/pnpm",
    ".local/share/pnpm",
];

#[cfg(not(windows))]
const SYSTEM_DIRS: &[&str] = &["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin", "/usr/bin", "/bin"];
#[cfg(windows)]
const SYSTEM_DIRS: &[&str] = &[];

#[cfg(windows)]
const WINDOWS_HOME_DIRS: &[&str] = &["AppData/Roaming/npm", "AppData/Local/pnpm"];
#[cfg(not(windows))]
const WINDOWS_HOME_DIRS: &[&str] = &[];

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// `base` (the inherited PATH) followed by each install folder that exists and is not already in it.
pub fn augment_path(base: Option<&OsStr>, home: Option<&Path>) -> OsString {
    let mut dirs: Vec<PathBuf> = base.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    let mut extra: Vec<PathBuf> = SYSTEM_DIRS.iter().map(PathBuf::from).collect();
    if let Some(h) = home {
        extra.extend(HOME_DIRS.iter().chain(WINDOWS_HOME_DIRS).map(|d| h.join(d)));
    }
    for d in extra {
        if d.is_dir() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| base.map(OsStr::to_os_string).unwrap_or_default())
}

/// The inherited PATH plus the install folders.
pub fn augmented_path() -> OsString {
    augment_path(std::env::var_os("PATH").as_deref(), home_dir().as_deref())
}

/// Find `command` (a name or a path) on `path`.
pub fn resolve_in(command: &str, path: &OsStr) -> Option<PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_default();
    which::which_in(command, Some(path), cwd).ok()
}

/// Find `command` on the augmented PATH.
pub fn resolve(command: &str) -> Option<PathBuf> {
    resolve_in(command, &augmented_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_folders_are_added_after_the_inherited_path() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".local/bin")).unwrap();
        std::fs::create_dir_all(home.path().join(".npm-global/bin")).unwrap();
        let first = home.path().join("first");
        std::fs::create_dir_all(&first).unwrap();
        let base = std::env::join_paths([first.clone(), home.path().join(".local/bin")]).unwrap();
        let out: Vec<PathBuf> = std::env::split_paths(&augment_path(Some(&base), Some(home.path()))).collect();
        assert_eq!(out[0], first, "the inherited PATH stays first");
        assert_eq!(out.iter().filter(|d| **d == home.path().join(".local/bin")).count(), 1, "no folder twice");
        assert!(out.contains(&home.path().join(".npm-global/bin")));
        // folders that do not exist are not added
        assert!(!out.contains(&home.path().join(".cargo/bin")));
    }

    #[test]
    fn no_inherited_path_still_gives_the_install_folders() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".claude/local")).unwrap();
        let out: Vec<PathBuf> = std::env::split_paths(&augment_path(None, Some(home.path()))).collect();
        assert!(out.contains(&home.path().join(".claude/local")));
    }

    #[cfg(unix)]
    #[test]
    fn a_cli_outside_the_short_launcher_path_is_found() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let cli = bin.join("pm-fake-agent-cli");
        std::fs::write(&cli, "#!/bin/sh\necho ok\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        // the PATH a Finder-launched app gets
        let short = home.path().join("empty");
        std::fs::create_dir_all(&short).unwrap();
        let short = short.into_os_string();
        assert_eq!(resolve_in("pm-fake-agent-cli", &short), None);
        let long = augment_path(Some(&short), Some(home.path()));
        assert_eq!(resolve_in("pm-fake-agent-cli", &long), Some(cli));
    }
}
