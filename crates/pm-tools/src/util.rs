//! Shared helpers: path resolution, input parsing, output truncation.

use std::path::{Component, Path, PathBuf};

use pm_types::{RiskLevel, ToolContext, ToolOutput};
use serde::de::DeserializeOwned;

/// Resolve `p` against `cwd` (absolute paths are kept) and normalise `.`/`..` lexically.
/// A leading `~` is expanded to the user's home directory.
pub fn resolve(cwd: &Path, p: &str) -> PathBuf {
    let p = p.trim();
    let expanded: PathBuf = if p == "~" || p.starts_with("~/") || p.starts_with("~\\") {
        match home_dir() {
            Some(h) => h.join(p[1..].trim_start_matches(['/', '\\'])),
            None => PathBuf::from(p),
        }
    } else {
        PathBuf::from(p)
    };
    let joined = if expanded.is_absolute() { expanded } else { cwd.join(expanded) };
    normalize(&joined)
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Lexical normalisation (no filesystem access).
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    p
}

/// Canonicalise as far as the path exists (so symlinks / 8.3 names / case are resolved),
/// keeping the non-existing tail lexically.
pub fn best_canonical(p: &Path) -> PathBuf {
    let p = normalize(p);
    let mut existing = p.clone();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(c) = std::fs::canonicalize(&existing) {
            let mut c = strip_verbatim(c);
            for t in tail.iter().rev() {
                c.push(t);
            }
            return c;
        }
        match (existing.file_name().map(|s| s.to_os_string()), existing.parent().map(|x| x.to_path_buf())) {
            (Some(name), Some(parent)) => {
                tail.push(name);
                existing = parent;
            }
            _ => return p,
        }
    }
}

fn eq_prefix(target: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let t = target.to_string_lossy().to_lowercase().replace('/', "\\");
        let r = root.to_string_lossy().to_lowercase().replace('/', "\\");
        let r = r.trim_end_matches('\\');
        t == r || t.starts_with(&format!("{r}\\"))
    }
    #[cfg(not(windows))]
    {
        target.starts_with(root)
    }
}

/// Network / device paths (`\\\\server\\share`, `//server/share`, `\\\\?\\UNC\\...`). Touching one on Windows
/// makes the OS send NTLM credentials to the server, so they are refused lexically, before any
/// filesystem access (canonicalize, metadata, read).
pub fn is_unc(p: &str) -> bool {
    p.trim().replace('/', "\\").starts_with("\\\\")
}

/// Tool-level refusal for UNC paths.
pub fn unc_refusal(p: &str) -> Option<ToolOutput> {
    if is_unc(p) {
        Some(ToolOutput::err("Network (UNC) paths such as \\\\server\\share are not accessible to tools."))
    } else {
        None
    }
}

/// Does the path point into a `.git` directory (hooks, config: code-execution vectors)?
fn touches_git_dir(p: &Path) -> bool {
    p.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
}

/// Is `target` inside (or equal to) `cwd`?
pub fn is_inside(cwd: &Path, target: &Path) -> bool {
    if is_unc(&target.to_string_lossy()) {
        return false;
    }
    let c = best_canonical(cwd);
    let t = best_canonical(&if target.is_absolute() { target.to_path_buf() } else { cwd.join(target) });
    eq_prefix(&t, &c)
}

pub fn path_risk(cwd: &Path, target: &Path, write: bool) -> RiskLevel {
    let mut inside = is_inside(cwd, target);
    // Writing inside `.git` (config/hooks) can plant code that later "safe" git commands execute.
    if write && inside {
        let t = normalize(&if target.is_absolute() { target.to_path_buf() } else { cwd.join(target) });
        let c = normalize(cwd);
        // Also judge the resolved path: a symlink inside the project can point into `.git`.
        let (tc, cc) = (best_canonical(&t), best_canonical(&c));
        if touches_git_dir(t.strip_prefix(&c).unwrap_or(&t)) || touches_git_dir(tc.strip_prefix(&cc).unwrap_or(&tc)) {
            inside = false;
        }
    }
    match (inside, write) {
        (true, false) => RiskLevel::ReadOnly,
        (false, false) => RiskLevel::ReadExternal,
        (true, true) => RiskLevel::Write,
        (false, true) => RiskLevel::WriteExternal,
    }
}

/// Risk from the raw `path` input judged against the session `cwd`.
pub fn input_path_risk(cwd: &Path, path: Option<&str>, write: bool) -> RiskLevel {
    let internal = if write { RiskLevel::Write } else { RiskLevel::ReadOnly };
    let external = if write { RiskLevel::WriteExternal } else { RiskLevel::ReadExternal };
    let Some(p) = path.map(str::trim).filter(|p| !p.is_empty()) else { return internal };
    if p.starts_with('~') || is_unc(p) {
        return external;
    }
    path_risk(cwd, Path::new(p), write)
}

pub fn parse_input<T: DeserializeOwned>(input: &serde_json::Value) -> Result<T, ToolOutput> {
    serde_json::from_value(input.clone()).map_err(|e| ToolOutput::err(format!("Invalid tool input: {e}")))
}

pub fn str_field<'a>(input: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    input.get(key).and_then(|v| v.as_str())
}

/// Common pre-flight: refuse non-read tools in plan mode, honour cancellation.
pub fn preflight(ctx: &ToolContext, name: &str) -> Option<ToolOutput> {
    if ctx.read_only && !crate::read_only_tool_names().contains(&name) {
        return Some(ToolOutput::err(format!(
            "The `{name}` tool is not available in Plan (read-only) mode. Explore with read_file, list_dir, glob and grep, \
             then ask the user to switch to Act mode to make changes."
        )));
    }
    if ctx.cancel.is_cancelled() {
        return Some(ToolOutput::err("Cancelled"));
    }
    None
}

/// Keep the head and tail of `s` when it exceeds `max` chars.
pub fn truncate_middle(s: &str, max: usize) -> String {
    let total = s.chars().count();
    if total <= max {
        return s.to_string();
    }
    let half = max / 2;
    let head: String = s.chars().take(half).collect();
    let tail: String = s.chars().skip(total - half).collect();
    format!("{head}\n\n... [{} characters truncated] ...\n\n{tail}", total - 2 * half)
}

pub fn truncate_end(s: &str, max: usize) -> (String, bool) {
    if s.chars().count() <= max {
        return (s.to_string(), false);
    }
    (s.chars().take(max).collect(), true)
}

pub fn rel_display(cwd: &Path, p: &Path) -> String {
    let c = best_canonical(cwd);
    let t = best_canonical(p);
    match t.strip_prefix(&c) {
        Ok(r) if !r.as_os_str().is_empty() => r.to_string_lossy().replace('\\', "/"),
        Ok(_) => ".".to_string(),
        Err(_) => p.to_string_lossy().replace('\\', "/"),
    }
}

pub fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|b| *b == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_dir_writes_are_external() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        std::fs::create_dir_all(cwd.join(".git/hooks")).unwrap();
        assert_eq!(path_risk(cwd, Path::new(".git/hooks/pre-commit"), true), RiskLevel::WriteExternal);
        assert_eq!(path_risk(cwd, Path::new(".git/config"), false), RiskLevel::ReadOnly);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(cwd.join(".git"), cwd.join("innocent")).unwrap();
            assert_eq!(path_risk(cwd, Path::new("innocent/hooks/pre-commit"), true), RiskLevel::WriteExternal);
        }
        assert_eq!(path_risk(cwd, Path::new("src/main.rs"), true), RiskLevel::Write);
    }
}
