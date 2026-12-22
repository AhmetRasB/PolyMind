//! list_dir / glob / grep (gitignore-aware).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use ignore::overrides::OverrideBuilder;
use ignore::{WalkBuilder, WalkState};
use pm_types::{RiskLevel, Tool, ToolContext, ToolOutput, ToolSpec};
use regex::RegexBuilder;
use serde::Deserialize;
use serde_json::json;

use crate::util::*;

fn walker(root: &Path) -> WalkBuilder {
    let mut b = WalkBuilder::new(root);
    b.hidden(false).git_ignore(true).git_global(true).git_exclude(true).require_git(false);
    b.filter_entry(|e| e.file_name() != ".git");
    b
}

// ---------------------------------------------------------------- list_dir

pub struct ListDir;

#[derive(Deserialize)]
struct ListInput {
    path: Option<String>,
    depth: Option<usize>,
}

const LIST_MAX: usize = 500;

#[async_trait::async_trait]
impl Tool for ListDir {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "list_dir".into(),
            description: "List files and directories as a tree, respecting .gitignore. Defaults to the working directory with depth 2. \
                Directories end with `/`. Output is capped at 500 entries; narrow `path` or lower `depth` for big trees."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Directory to list (default: working directory)."},
                    "depth": {"type": "integer", "minimum": 1, "maximum": 10, "description": "Maximum depth (default 2)."}
                }
            }),
        }
    }
    fn risk(&self, input: &serde_json::Value, cwd: &Path) -> RiskLevel {
        input_path_risk(cwd, str_field(input, "path"), false)
    }
    fn grant_scope(&self, input: &serde_json::Value, cwd: &Path) -> String {
        crate::scope::grant_scope("list_dir", input, cwd)
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("List {}", str_field(input, "path").unwrap_or("."))
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "list_dir") {
            return e;
        }
        let inp: ListInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        if let Some(e) = unc_refusal(inp.path.as_deref().unwrap_or("")) {
            return e;
        }
        let root = resolve(&ctx.cwd, inp.path.as_deref().unwrap_or("."));
        if !root.is_dir() {
            return ToolOutput::err(format!("{} is not a directory.", root.display()));
        }
        let depth = inp.depth.unwrap_or(2).clamp(1, 10);
        let cancel = ctx.cancel.clone();
        let root2 = root.clone();
        let res = tokio::task::spawn_blocking(move || {
            let mut entries: Vec<(usize, String, bool)> = Vec::new();
            let mut truncated = false;
            let walk = walker(&root2).max_depth(Some(depth)).sort_by_file_path(|a, b| a.cmp(b)).build();
            for e in walk.flatten() {
                if cancel.is_cancelled() {
                    break;
                }
                if e.depth() == 0 {
                    continue;
                }
                if entries.len() >= LIST_MAX {
                    truncated = true;
                    break;
                }
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                entries.push((e.depth(), e.file_name().to_string_lossy().into_owned(), is_dir));
            }
            (entries, truncated)
        })
        .await;
        let (entries, truncated) = match res {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("list_dir failed: {e}")),
        };
        let mut out = format!("{}/\n", root.display());
        for (d, name, is_dir) in &entries {
            out.push_str(&"  ".repeat(*d));
            out.push_str(name);
            if *is_dir {
                out.push('/');
            }
            out.push('\n');
        }
        if entries.is_empty() {
            out.push_str("  (empty)\n");
        }
        if truncated {
            out.push_str(&format!("... [truncated at {LIST_MAX} entries]\n"));
        }
        ToolOutput::ok(out)
    }
}

// ---------------------------------------------------------------- glob

pub struct Glob;

#[derive(Deserialize)]
struct GlobInput {
    pattern: String,
    path: Option<String>,
}

const GLOB_MAX: usize = 200;

pub fn glob_files(root: &Path, pattern: &str, cancel: &tokio_util::sync::CancellationToken) -> Result<(Vec<(PathBuf, SystemTime)>, bool), String> {
    let mut ob = OverrideBuilder::new(root);
    ob.add(pattern).map_err(|e| format!("Invalid glob pattern: {e}"))?;
    let ov = ob.build().map_err(|e| format!("Invalid glob pattern: {e}"))?;
    let newest_first = |a: &(PathBuf, SystemTime), b: &(PathBuf, SystemTime)| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0));
    let mut found: Vec<(PathBuf, SystemTime)> = Vec::new();
    let mut total = 0usize;
    for e in walker(root).overrides(ov).build().flatten() {
        if cancel.is_cancelled() {
            break;
        }
        if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            let mt = e.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(SystemTime::UNIX_EPOCH);
            found.push((e.into_path(), mt));
            total += 1;
            // `**/*` over a huge tree must not hold every path in memory: keep only the newest candidates.
            if found.len() >= GLOB_MAX * 8 {
                found.sort_by(newest_first);
                found.truncate(GLOB_MAX);
            }
        }
    }
    found.sort_by(newest_first);
    found.truncate(GLOB_MAX);
    Ok((found, total > GLOB_MAX))
}

#[async_trait::async_trait]
impl Tool for Glob {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "glob".into(),
            description: "Find files by glob pattern (e.g. `**/*.rs`, `src/**/*.test.ts`, `*.md`). Respects .gitignore. \
                Results are sorted by modification time (newest first) and capped at 200."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "Glob pattern."},
                    "path": {"type": "string", "description": "Directory to search in (default: working directory)."}
                },
                "required": ["pattern"]
            }),
        }
    }
    fn risk(&self, input: &serde_json::Value, cwd: &Path) -> RiskLevel {
        input_path_risk(cwd, str_field(input, "path"), false)
    }
    fn grant_scope(&self, input: &serde_json::Value, cwd: &Path) -> String {
        crate::scope::grant_scope("glob", input, cwd)
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Glob {}", str_field(input, "pattern").unwrap_or("?"))
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "glob") {
            return e;
        }
        let inp: GlobInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        if let Some(e) = unc_refusal(inp.path.as_deref().unwrap_or("")) {
            return e;
        }
        let root = resolve(&ctx.cwd, inp.path.as_deref().unwrap_or("."));
        if !root.is_dir() {
            return ToolOutput::err(format!("{} is not a directory.", root.display()));
        }
        let cancel = ctx.cancel.clone();
        let (r2, pat) = (root.clone(), inp.pattern.clone());
        let res = tokio::task::spawn_blocking(move || glob_files(&r2, &pat, &cancel)).await;
        match res {
            Ok(Ok((files, truncated))) => {
                if files.is_empty() {
                    return ToolOutput::ok("No files matched.");
                }
                let mut out = String::new();
                for (p, _) in &files {
                    out.push_str(&rel_display(&root, p));
                    out.push('\n');
                }
                if truncated {
                    out.push_str(&format!("... [truncated at {GLOB_MAX} results]\n"));
                }
                ToolOutput::ok(out)
            }
            Ok(Err(e)) => ToolOutput::err(e),
            Err(e) => ToolOutput::err(format!("glob failed: {e}")),
        }
    }
}

// ---------------------------------------------------------------- grep

pub struct Grep;

#[derive(Deserialize)]
struct GrepInput {
    pattern: String,
    path: Option<String>,
    glob: Option<String>,
    #[serde(default)]
    case_insensitive: bool,
    context: Option<usize>,
    output_mode: Option<String>,
    max_results: Option<usize>,
}

const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;

struct FileHit {
    path: PathBuf,
    count: usize,
    lines: Vec<String>,
}

fn search_file(path: &Path, display: &str, re: &regex::Regex, ctx_lines: usize, want_lines: bool) -> Option<FileHit> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if looks_binary(&bytes) {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let hits: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| re.is_match(l)).map(|(i, _)| i).collect();
    if hits.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    if want_lines {
        let mut last_printed: Option<usize> = None;
        for &h in &hits {
            let from = h.saturating_sub(ctx_lines);
            let to = (h + ctx_lines).min(lines.len() - 1);
            let from = match last_printed {
                Some(lp) if from <= lp => lp + 1,
                Some(_) if ctx_lines > 0 => {
                    out.push("--".to_string());
                    from
                }
                _ => from,
            };
            for i in from..=to {
                if last_printed.map(|lp| i <= lp).unwrap_or(false) {
                    continue;
                }
                let sep = if hits.binary_search(&i).is_ok() { ':' } else { '-' };
                let mut l = lines[i].to_string();
                if l.chars().count() > 500 {
                    l = l.chars().take(500).collect::<String>() + "...";
                }
                out.push(format!("{display}{sep}{}{sep}{l}", i + 1));
                last_printed = Some(i);
            }
        }
    }
    Some(FileHit { path: path.to_path_buf(), count: hits.len(), lines: out })
}

#[async_trait::async_trait]
impl Tool for Grep {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "grep".into(),
            description: "Search file contents with a regular expression (Rust regex syntax). Respects .gitignore and skips binary files. \
                `output_mode`: `content` (default; `path:line:text` with optional `context` lines), `files` (only matching file paths), \
                or `count` (matches per file). Use `glob` (e.g. `*.ts`) to restrict the files searched."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "Regular expression to search for."},
                    "path": {"type": "string", "description": "File or directory to search (default: working directory)."},
                    "glob": {"type": "string", "description": "Only search files matching this glob, e.g. `*.rs` or `src/**/*.ts`."},
                    "case_insensitive": {"type": "boolean", "description": "Case-insensitive match (default false)."},
                    "context": {"type": "integer", "minimum": 0, "maximum": 20, "description": "Lines of context around each match (content mode)."},
                    "output_mode": {"type": "string", "enum": ["content", "files", "count"], "description": "Output format (default content)."},
                    "max_results": {"type": "integer", "minimum": 1, "description": "Maximum result lines/files (default 250)."}
                },
                "required": ["pattern"]
            }),
        }
    }
    fn risk(&self, input: &serde_json::Value, cwd: &Path) -> RiskLevel {
        input_path_risk(cwd, str_field(input, "path"), false)
    }
    fn grant_scope(&self, input: &serde_json::Value, cwd: &Path) -> String {
        crate::scope::grant_scope("grep", input, cwd)
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Grep `{}`", str_field(input, "pattern").unwrap_or("?"))
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "grep") {
            return e;
        }
        let inp: GrepInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        let re = match RegexBuilder::new(&inp.pattern).case_insensitive(inp.case_insensitive).size_limit(10 << 20).build() {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("Invalid regex: {e}")),
        };
        if let Some(e) = unc_refusal(inp.path.as_deref().unwrap_or("")) {
            return e;
        }
        let root = resolve(&ctx.cwd, inp.path.as_deref().unwrap_or("."));
        if !root.exists() {
            return ToolOutput::err(format!("{} does not exist.", root.display()));
        }
        let mode = inp.output_mode.clone().unwrap_or_else(|| "content".into());
        if !matches!(mode.as_str(), "content" | "files" | "count") {
            return ToolOutput::err("output_mode must be one of: content, files, count");
        }
        let max = inp.max_results.unwrap_or(250).max(1);
        let ctx_lines = inp.context.unwrap_or(0).min(20);
        let cancel = ctx.cancel.clone();
        let glob = inp.glob.clone();
        let root2 = root.clone();
        let mode2 = mode.clone();
        let res = tokio::task::spawn_blocking(move || -> Result<(Vec<FileHit>, bool), String> {
            let hits: Arc<Mutex<Vec<FileHit>>> = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let total = Arc::new(AtomicUsize::new(0));
            let base = if root2.is_file() { root2.parent().unwrap_or(&root2).to_path_buf() } else { root2.clone() };
            let mut wb = walker(&root2);
            if let Some(g) = &glob {
                let mut ob = OverrideBuilder::new(&base);
                ob.add(g).map_err(|e| format!("Invalid glob: {e}"))?;
                wb.overrides(ob.build().map_err(|e| format!("Invalid glob: {e}"))?);
            }
            let want_lines = mode2 == "content";
            let is_file_root = root2.is_file();
            wb.build_parallel().run(|| {
                let (hits, stop, total, re, cancel, base) = (hits.clone(), stop.clone(), total.clone(), re.clone(), cancel.clone(), base.clone());
                Box::new(move |entry| {
                    if stop.load(Ordering::Relaxed) || cancel.is_cancelled() {
                        return WalkState::Quit;
                    }
                    let Ok(e) = entry else { return WalkState::Continue };
                    if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                        return WalkState::Continue;
                    }
                    let display = if is_file_root { rel_display(&base, e.path()) } else { rel_display(&base, e.path()) };
                    if let Some(h) = search_file(e.path(), &display, &re, ctx_lines, want_lines) {
                        let n = if want_lines { h.lines.len().max(1) } else { 1 };
                        let t = total.fetch_add(n, Ordering::Relaxed) + n;
                        if let Ok(mut g) = hits.lock() {
                            g.push(h);
                        }
                        if t > max.saturating_mul(2) {
                            stop.store(true, Ordering::Relaxed);
                            return WalkState::Quit;
                        }
                    }
                    WalkState::Continue
                })
            });
            let mut v = Arc::try_unwrap(hits).map(|m| m.into_inner().unwrap_or_default()).unwrap_or_default();
            v.sort_by(|a, b| a.path.cmp(&b.path));
            Ok((v, stop.load(Ordering::Relaxed)))
        })
        .await;
        let (hits, _stopped) = match res {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => return ToolOutput::err(e),
            Err(e) => return ToolOutput::err(format!("grep failed: {e}")),
        };
        if hits.is_empty() {
            return ToolOutput::ok("No matches found.");
        }
        let base = if root.is_file() { root.parent().unwrap_or(&root).to_path_buf() } else { root.clone() };
        let mut out = String::new();
        let mut n = 0usize;
        let mut truncated = false;
        match mode.as_str() {
            "files" => {
                for h in &hits {
                    if n >= max {
                        truncated = true;
                        break;
                    }
                    out.push_str(&rel_display(&base, &h.path));
                    out.push('\n');
                    n += 1;
                }
            }
            "count" => {
                for h in &hits {
                    if n >= max {
                        truncated = true;
                        break;
                    }
                    out.push_str(&format!("{}:{}\n", rel_display(&base, &h.path), h.count));
                    n += 1;
                }
            }
            _ => {
                'outer: for h in &hits {
                    for l in &h.lines {
                        if n >= max {
                            truncated = true;
                            break 'outer;
                        }
                        out.push_str(l);
                        out.push('\n');
                        n += 1;
                    }
                }
            }
        }
        if truncated {
            out.push_str(&format!("... [truncated at {max} results; refine the pattern or path]\n"));
        }
        ToolOutput::ok(out).with_meta(json!({"files": hits.len()}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pm_types::{AllowAll, EventSink};

    fn ctx(dir: &Path) -> ToolContext {
        ToolContext {
            session_id: "s".into(),
            run_id: "r".into(),
            call_id: "c".into(),
            cwd: dir.to_path_buf(),
            cancel: Default::default(),
            events: EventSink::noop(),
            permission: Arc::new(AllowAll),
            read_only: false,
        }
    }

    fn setup() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::create_dir_all(p.join("ignored")).unwrap();
        std::fs::write(p.join(".gitignore"), "ignored/\n").unwrap();
        std::fs::write(p.join("src/a.rs"), "fn main() {\n    println!(\"Hello\");\n}\n").unwrap();
        std::fs::write(p.join("src/b.txt"), "hello world\nsecond\n").unwrap();
        std::fs::write(p.join("ignored/c.rs"), "fn hello() {}\n").unwrap();
        std::fs::write(p.join("bin.dat"), [0u8, 1, 2, b'h', b'e', b'l', b'l', b'o']).unwrap();
        d
    }

    #[tokio::test]
    async fn grep_modes() {
        let d = setup();
        let c = ctx(d.path());
        let r = Grep.call(json!({"pattern":"hello","case_insensitive":true}), &c).await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("src/a.rs:2:"), "{}", r.content);
        assert!(r.content.contains("src/b.txt:1:"));
        assert!(!r.content.contains("ignored"));
        assert!(!r.content.contains("bin.dat"));
        let r = Grep.call(json!({"pattern":"hello","output_mode":"files","glob":"*.txt"}), &c).await;
        assert_eq!(r.content.trim(), "src/b.txt");
        let r = Grep.call(json!({"pattern":"Hello","output_mode":"count"}), &c).await;
        assert!(r.content.contains("src/a.rs:1"));
        let r = Grep.call(json!({"pattern":"println","context":1}), &c).await;
        assert!(r.content.contains("src/a.rs-1-fn main"), "{}", r.content);
        let r = Grep.call(json!({"pattern":"("}), &c).await;
        assert!(r.is_error);
        let r = Grep.call(json!({"pattern":"nomatchxyz"}), &c).await;
        assert!(r.content.contains("No matches"));
    }

    #[tokio::test]
    async fn glob_and_list() {
        let d = setup();
        let c = ctx(d.path());
        let r = Glob.call(json!({"pattern":"**/*.rs"}), &c).await;
        assert!(r.content.contains("src/a.rs"), "{}", r.content);
        assert!(!r.content.contains("ignored"));
        let r = Glob.call(json!({"pattern":"*.txt","path":"src"}), &c).await;
        assert_eq!(r.content.trim(), "b.txt");
        // more matches than the cap: the newest files are kept, the result says it was truncated
        for i in 0..(GLOB_MAX * 10) {
            std::fs::write(d.path().join(format!("src/gen{i}.log")), "x").unwrap();
        }
        let newest = d.path().join("src/zz-newest.log");
        std::fs::write(&newest, "x").unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&newest).unwrap().set_modified(later).unwrap();
        let r = Glob.call(json!({"pattern":"**/*.log"}), &c).await;
        assert_eq!(r.content.lines().count(), GLOB_MAX + 1, "{}", r.content);
        assert!(r.content.starts_with("src/zz-newest.log"), "{}", &r.content[..200]);
        assert!(r.content.contains("truncated"));
        let r = ListDir.call(json!({}), &c).await;
        assert!(r.content.contains("src/") && r.content.contains("a.rs"), "{}", r.content);
        assert!(!r.content.contains("c.rs"));
    }
}
