//! Shared helpers: path resolution, input parsing, output truncation.

use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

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

/// Is `target` inside (or equal to) `cwd`?
pub fn is_inside(cwd: &Path, target: &Path) -> bool {
    let c = best_canonical(cwd);
    let t = best_canonical(&if target.is_absolute() { target.to_path_buf() } else { cwd.join(target) });
    eq_prefix(&t, &c)
}

pub fn path_risk(cwd: &Path, target: &Path, write: bool) -> RiskLevel {
    let inside = is_inside(cwd, target);
    match (inside, write) {
        (true, false) => RiskLevel::ReadOnly,
        (false, false) => RiskLevel::ReadExternal,
        (true, true) => RiskLevel::Write,
        (false, true) => RiskLevel::WriteExternal,
    }
}

/// Last working directory seen by any tool call. `Tool::risk` has no access to the
/// context, so absolute paths are compared against this hint.
static CWD_HINT: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn set_cwd_hint(cwd: &Path) {
    if let Ok(mut g) = CWD_HINT.lock() {
        *g = Some(cwd.to_path_buf());
    }
}

/// Risk from the raw `path` input only (no ctx available).
pub fn input_path_risk(path: Option<&str>, write: bool) -> RiskLevel {
    let internal = if write { RiskLevel::Write } else { RiskLevel::ReadOnly };
    let external = if write { RiskLevel::WriteExternal } else { RiskLevel::ReadExternal };
    let Some(p) = path.map(str::trim).filter(|p| !p.is_empty()) else { return internal };
    let hint = CWD_HINT.lock().ok().and_then(|g| g.clone());
    if p.starts_with('~') {
        return external;
    }
    let pb = PathBuf::from(p);
    if pb.is_absolute() {
        return match hint {
            Some(h) if is_inside(&h, &pb) => internal,
            _ => external,
        };
    }
    // relative: external only if it climbs out of cwd
    let mut depth: i32 = 0;
    for c in pb.components() {
        match c {
            Component::ParentDir => depth -= 1,
            Component::Normal(_) => depth += 1,
            _ => {}
        }
        if depth < 0 {
            return external;
        }
    }
    internal
}

pub fn parse_input<T: DeserializeOwned>(input: &serde_json::Value) -> Result<T, ToolOutput> {
    serde_json::from_value(input.clone()).map_err(|e| ToolOutput::err(format!("Invalid tool input: {e}")))
}

pub fn str_field<'a>(input: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    input.get(key).and_then(|v| v.as_str())
}

/// Common pre-flight: remember cwd, refuse non-read tools in plan mode, honour cancellation.
pub fn preflight(ctx: &ToolContext, name: &str) -> Option<ToolOutput> {
    set_cwd_hint(&ctx.cwd);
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
