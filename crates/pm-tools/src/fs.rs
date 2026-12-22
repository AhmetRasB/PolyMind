//! read_file / write_file / edit_file.

use std::path::Path;

use base64::Engine as _;
use pm_types::{RiskLevel, Tool, ToolContext, ToolOutput, ToolSpec};
use serde::Deserialize;
use serde_json::json;

use crate::util::*;

const MAX_READ_BYTES: u64 = 20 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LINE_CHARS: usize = 2000;

fn image_media_type(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_string_lossy().to_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

// ---------------------------------------------------------------- read_file

pub struct ReadFile;

#[derive(Deserialize)]
struct ReadInput {
    path: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[async_trait::async_trait]
impl Tool for ReadFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "read_file".into(),
            description: "Read a file from the filesystem. Returns the content with line numbers (`cat -n` style, 1-based). \
                Reads up to 2000 lines by default; use `offset` (1-based start line) and `limit` for large files. \
                Lines longer than 2000 characters are truncated. Image files (png, jpg, gif, webp) are returned as image data. \
                PDF files are converted to text when possible. Paths may be relative to the working directory or absolute. \
                Always read a file before editing it."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path (relative to the working directory, or absolute)."},
                    "offset": {"type": "integer", "minimum": 1, "description": "1-based line number to start reading from."},
                    "limit": {"type": "integer", "minimum": 1, "description": "Maximum number of lines to read (default 2000)."}
                },
                "required": ["path"]
            }),
        }
    }
    fn risk(&self, input: &serde_json::Value, cwd: &Path) -> RiskLevel {
        input_path_risk(cwd, str_field(input, "path"), false)
    }
    fn grant_scope(&self, input: &serde_json::Value, cwd: &Path) -> String {
        crate::scope::grant_scope("read_file", input, cwd)
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Read {}", str_field(input, "path").unwrap_or("?"))
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "read_file") {
            return e;
        }
        let inp: ReadInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        if let Some(e) = unc_refusal(&inp.path) {
            return e;
        }
        let path = resolve(&ctx.cwd, &inp.path);
        let meta = match tokio::fs::metadata(&path).await {
            Ok(m) => m,
            Err(e) => return ToolOutput::err(format!("Cannot read {}: {e}", path.display())),
        };
        if meta.is_dir() {
            return ToolOutput::err(format!("{} is a directory; use list_dir instead.", path.display()));
        }
        if let Some(e) = not_regular(&path, &meta) {
            return e;
        }
        if let Some(mt) = image_media_type(&path) {
            if meta.len() > MAX_IMAGE_BYTES {
                return ToolOutput::err(format!("Image is too large ({} bytes, max {MAX_IMAGE_BYTES}).", meta.len()));
            }
            return match tokio::fs::read(&path).await {
                Ok(b) => ToolOutput::ok(format!("Image file {} ({mt}, {} bytes) attached.", path.display(), b.len())).with_meta(json!({
                    "image_base64": base64::engine::general_purpose::STANDARD.encode(&b),
                    "media_type": mt,
                    "path": path.to_string_lossy(),
                })),
                Err(e) => ToolOutput::err(format!("Cannot read {}: {e}", path.display())),
            };
        }
        if meta.len() > MAX_READ_BYTES {
            return ToolOutput::err(format!("File is too large to read ({} bytes). Use grep or read a slice with a shell command.", meta.len()));
        }
        let bytes = match tokio::fs::read(&path).await {
            Ok(b) => b,
            Err(e) => return ToolOutput::err(format!("Cannot read {}: {e}", path.display())),
        };
        if path.extension().map(|e| e.eq_ignore_ascii_case("pdf")).unwrap_or(false) || bytes.starts_with(b"%PDF-") {
            let text = tokio::task::spawn_blocking(move || pdf_text(&bytes)).await.unwrap_or_default();
            return match text {
                Some(t) if !t.trim().is_empty() => {
                    let (t, trunc) = truncate_end(&t, 60_000);
                    ToolOutput::ok(format!("{t}{}", if trunc { "\n... [truncated]" } else { "" }))
                }
                _ => ToolOutput::ok(format!(
                    "{} is a PDF file; text could not be extracted (scanned or compressed with an unsupported filter). \
                     Try a shell tool such as `pdftotext` if it is installed.",
                    path.display()
                )),
            };
        }
        if looks_binary(&bytes) {
            return ToolOutput::ok(format!("{} appears to be a binary file ({} bytes); not displayed.", path.display(), bytes.len()));
        }
        let text = String::from_utf8_lossy(&bytes);
        let all: Vec<&str> = text.lines().collect();
        let total = all.len();
        let start = inp.offset.unwrap_or(1).max(1) - 1;
        let limit = inp.limit.unwrap_or(2000).max(1);
        if total == 0 {
            return ToolOutput::ok("(empty file)");
        }
        if start >= total {
            return ToolOutput::err(format!("offset {} is beyond the end of the file ({total} lines).", start + 1));
        }
        let end = start.saturating_add(limit).min(total);
        let mut out = String::new();
        for (i, line) in all[start..end].iter().enumerate() {
            let n = start + i + 1;
            if line.chars().count() > MAX_LINE_CHARS {
                let cut: String = line.chars().take(MAX_LINE_CHARS).collect();
                out.push_str(&format!("{n:>6}\t{cut}... [line truncated]\n"));
            } else {
                out.push_str(&format!("{n:>6}\t{line}\n"));
            }
        }
        if end < total {
            out.push_str(&format!("... [{} more lines; continue with offset={}]\n", total - end, end + 1));
        }
        ToolOutput::ok(out).with_meta(json!({"path": path.to_string_lossy(), "totalLines": total, "startLine": start + 1, "endLine": end}))
    }
}

/// Extract text from a PDF with `lopdf`. Returns None on failure.
fn pdf_text(bytes: &[u8]) -> Option<String> {
    let doc = lopdf::Document::load_mem(bytes).ok()?;
    let mut out = String::new();
    for (num, _) in doc.get_pages() {
        if let Ok(t) = doc.extract_text(&[num]) {
            out.push_str(&format!("--- page {num} ---\n{t}\n"));
        }
        if out.len() > 200_000 {
            break;
        }
    }
    if out.trim().is_empty() { None } else { Some(out) }
}

// ---------------------------------------------------------------- diff helpers

pub fn unified_diff(path: &str, old: &str, new: &str) -> (String, usize, usize) {
    use similar::{ChangeTag, TextDiff};
    let diff = TextDiff::from_lines(old, new);
    let (mut added, mut removed) = (0, 0);
    for c in diff.iter_all_changes() {
        match c.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    let text = diff.unified_diff().context_radius(3).header(&format!("a/{path}"), &format!("b/{path}")).to_string();
    (text, added, removed)
}

/// Refuse devices, FIFOs and sockets: reading `/dev/zero` never ends (memory grows until the app dies) and
/// opening a FIFO blocks until some other process writes to it.
fn not_regular(path: &Path, meta: &std::fs::Metadata) -> Option<ToolOutput> {
    if meta.is_file() {
        None
    } else {
        Some(ToolOutput::err(format!("{} is not a regular file (device, FIFO or socket); it cannot be read or edited.", path.display())))
    }
}

/// Current text of a regular file of reasonable size (used for diffs and previews); `None` otherwise.
async fn read_text_if_exists(path: &Path) -> Option<String> {
    let meta = tokio::fs::metadata(path).await.ok()?;
    if !meta.is_file() || meta.len() > MAX_READ_BYTES {
        return None;
    }
    let b = tokio::fs::read(path).await.ok()?;
    if looks_binary(&b) {
        return None;
    }
    Some(String::from_utf8_lossy(&b).into_owned())
}

// ---------------------------------------------------------------- write_file

pub struct WriteFile;

#[derive(Deserialize)]
struct WriteInput {
    path: String,
    content: String,
}

#[async_trait::async_trait]
impl Tool for WriteFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "write_file".into(),
            description: "Create a new file or completely overwrite an existing one with the given content. Parent directories are \
                created automatically. For changes to an existing file prefer `edit_file`; only use write_file for new files or full \
                rewrites. Always provide the complete file content, never a placeholder like `... rest unchanged ...`."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path (relative to the working directory, or absolute)."},
                    "content": {"type": "string", "description": "The full content to write."}
                },
                "required": ["path", "content"]
            }),
        }
    }
    fn risk(&self, input: &serde_json::Value, cwd: &Path) -> RiskLevel {
        input_path_risk(cwd, str_field(input, "path"), true)
    }
    fn grant_scope(&self, input: &serde_json::Value, cwd: &Path) -> String {
        crate::scope::grant_scope("write_file", input, cwd)
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Write {}", str_field(input, "path").unwrap_or("?"))
    }
    async fn preview(&self, input: &serde_json::Value, cwd: &Path) -> Option<String> {
        let inp: WriteInput = serde_json::from_value(input.clone()).ok()?;
        if is_unc(&inp.path) {
            return None;
        }
        let path = resolve(cwd, &inp.path);
        let old = read_text_if_exists(&path).await.unwrap_or_default();
        Some(unified_diff(&inp.path, &old, &inp.content).0)
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "write_file") {
            return e;
        }
        let inp: WriteInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        if let Some(e) = unc_refusal(&inp.path) {
            return e;
        }
        let path = resolve(&ctx.cwd, &inp.path);
        if path.is_dir() {
            return ToolOutput::err(format!("{} is a directory.", path.display()));
        }
        if let Ok(meta) = tokio::fs::metadata(&path).await {
            // Writing to a FIFO blocks until a reader appears; writing to a device is never what was meant.
            if let Some(e) = not_regular(&path, &meta) {
                return e;
            }
        }
        let existed = path.exists();
        let old = read_text_if_exists(&path).await.unwrap_or_default();
        if let Some(parent) = path.parent() {
            if let Err(e) = tokio::fs::create_dir_all(parent).await {
                return ToolOutput::err(format!("Cannot create directory {}: {e}", parent.display()));
            }
        }
        if let Err(e) = tokio::fs::write(&path, inp.content.as_bytes()).await {
            return ToolOutput::err(format!("Cannot write {}: {e}", path.display()));
        }
        let (diff, added, removed) = unified_diff(&inp.path, &old, &inp.content);
        ToolOutput::ok(format!(
            "{} {} ({} lines).",
            if existed { "Overwrote" } else { "Created" },
            path.display(),
            inp.content.lines().count()
        ))
        .with_meta(json!({"path": path.to_string_lossy(), "diff": diff, "added": added, "removed": removed, "created": !existed}))
    }
}

// ---------------------------------------------------------------- edit_file

pub struct EditFile;

#[derive(Deserialize, Clone)]
pub struct EditOp {
    pub old_string: String,
    pub new_string: String,
    #[serde(default)]
    pub replace_all: bool,
}

#[derive(Deserialize)]
struct EditInput {
    path: String,
    old_string: Option<String>,
    new_string: Option<String>,
    #[serde(default)]
    replace_all: bool,
    edits: Option<Vec<EditOp>>,
}

fn collect_ops(inp: &EditInput) -> Result<Vec<EditOp>, String> {
    let mut ops = Vec::new();
    if let Some(old) = &inp.old_string {
        ops.push(EditOp { old_string: old.clone(), new_string: inp.new_string.clone().unwrap_or_default(), replace_all: inp.replace_all });
    }
    if let Some(e) = &inp.edits {
        ops.extend(e.iter().cloned());
    }
    if ops.is_empty() {
        return Err("Provide `old_string` and `new_string`, or an `edits` array.".into());
    }
    Ok(ops)
}

/// Apply all edits sequentially to `content`; fails (without partial result) on any problem.
/// CRLF line endings of the original are preserved. A file with mixed endings is edited as is (only the
/// replaced text changes), trying the edit text with LF and then with CRLF line breaks.
pub fn apply_edits(content: &str, ops: &[EditOp]) -> Result<String, String> {
    let has_crlf = content.contains("\r\n");
    let has_lf = content.replace("\r\n", "").contains('\n');
    let crlf = has_crlf && !has_lf;
    let mixed = has_crlf && has_lf;
    let mut text = if crlf { content.replace("\r\n", "\n") } else { content.to_string() };
    for (i, op) in ops.iter().enumerate() {
        let label = if ops.len() > 1 { format!("Edit #{}: ", i + 1) } else { String::new() };
        let mut old = op.old_string.replace("\r\n", "\n");
        let mut new = op.new_string.replace("\r\n", "\n");
        if mixed && !text.contains(&old) {
            let (o, n) = (old.replace('\n', "\r\n"), new.replace('\n', "\r\n"));
            if text.contains(&o) {
                (old, new) = (o, n);
            }
        }
        if old.is_empty() {
            return Err(format!("{label}old_string must not be empty."));
        }
        if old == new {
            return Err(format!("{label}old_string and new_string are identical."));
        }
        let count = text.matches(&old).count();
        if count == 0 {
            return Err(format!(
                "{label}old_string was not found in the file. It must match exactly, including whitespace and indentation. \
                 Re-read the file and copy the text verbatim."
            ));
        }
        if count > 1 && !op.replace_all {
            return Err(format!(
                "{label}old_string appears {count} times in the file. Add more surrounding context to make it unique, \
                 or set replace_all=true to replace every occurrence."
            ));
        }
        text = if op.replace_all { text.replace(&old, &new) } else { text.replacen(&old, &new, 1) };
    }
    Ok(if crlf { text.replace('\n', "\r\n") } else { text })
}

#[async_trait::async_trait]
impl Tool for EditFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "edit_file".into(),
            description: "Edit an existing file by exact string replacement. `old_string` must match the file content exactly \
                (whitespace and indentation included) and be unique in the file; otherwise the call fails and you must add more \
                context or set `replace_all=true` to replace every occurrence. For several changes to one file pass `edits`, an \
                array of {old_string, new_string, replace_all?}; they are applied in order and atomically (all or nothing). \
                CRLF line endings are preserved. Read the file first. To create a new file use `write_file`."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path (relative to the working directory, or absolute)."},
                    "old_string": {"type": "string", "description": "Exact text to replace."},
                    "new_string": {"type": "string", "description": "Replacement text."},
                    "replace_all": {"type": "boolean", "description": "Replace every occurrence of old_string (default false)."},
                    "edits": {
                        "type": "array",
                        "description": "Multiple edits applied atomically in order (alternative to old_string/new_string).",
                        "items": {
                            "type": "object",
                            "properties": {
                                "old_string": {"type": "string"},
                                "new_string": {"type": "string"},
                                "replace_all": {"type": "boolean"}
                            },
                            "required": ["old_string", "new_string"]
                        }
                    }
                },
                "required": ["path"]
            }),
        }
    }
    fn risk(&self, input: &serde_json::Value, cwd: &Path) -> RiskLevel {
        input_path_risk(cwd, str_field(input, "path"), true)
    }
    fn grant_scope(&self, input: &serde_json::Value, cwd: &Path) -> String {
        crate::scope::grant_scope("edit_file", input, cwd)
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Edit {}", str_field(input, "path").unwrap_or("?"))
    }
    async fn preview(&self, input: &serde_json::Value, cwd: &Path) -> Option<String> {
        let inp: EditInput = serde_json::from_value(input.clone()).ok()?;
        let ops = collect_ops(&inp).ok()?;
        if is_unc(&inp.path) {
            return None;
        }
        let path = resolve(cwd, &inp.path);
        let old = read_text_if_exists(&path).await?;
        let new = apply_edits(&old, &ops).ok()?;
        Some(unified_diff(&inp.path, &old, &new).0)
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "edit_file") {
            return e;
        }
        let inp: EditInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        let ops = match collect_ops(&inp) {
            Ok(o) => o,
            Err(e) => return ToolOutput::err(e),
        };
        if let Some(e) = unc_refusal(&inp.path) {
            return e;
        }
        let path = resolve(&ctx.cwd, &inp.path);
        let meta = match tokio::fs::metadata(&path).await {
            Ok(m) => m,
            Err(e) => return ToolOutput::err(format!("Cannot read {}: {e}", path.display())),
        };
        if meta.is_dir() {
            return ToolOutput::err(format!("{} is a directory.", path.display()));
        }
        if let Some(e) = not_regular(&path, &meta) {
            return e;
        }
        if meta.len() > MAX_READ_BYTES {
            return ToolOutput::err(format!("{} is too large to edit ({} bytes).", path.display(), meta.len()));
        }
        let bytes = match tokio::fs::read(&path).await {
            Ok(b) => b,
            Err(e) => return ToolOutput::err(format!("Cannot read {}: {e}", path.display())),
        };
        if looks_binary(&bytes) {
            return ToolOutput::err(format!("{} is a binary file and cannot be edited as text.", path.display()));
        }
        // Lossy decoding would silently replace every non-UTF-8 byte (Latin-1 / Windows-1254 text) with U+FFFD on write.
        let old = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(_) => {
                return ToolOutput::err(format!(
                    "{} is not UTF-8 encoded; edit_file would corrupt it. Convert it to UTF-8 first or rewrite it with write_file.",
                    path.display()
                ))
            }
        };
        let new = match apply_edits(&old, &ops) {
            Ok(n) => n,
            Err(e) => return ToolOutput::err(e),
        };
        if let Err(e) = tokio::fs::write(&path, new.as_bytes()).await {
            return ToolOutput::err(format!("Cannot write {}: {e}", path.display()));
        }
        let (diff, added, removed) = unified_diff(&inp.path, &old, &new);
        ToolOutput::ok(format!("Edited {} ({} edit{}, +{added} -{removed}).", path.display(), ops.len(), if ops.len() == 1 { "" } else { "s" }))
            .with_meta(json!({"path": path.to_string_lossy(), "diff": diff, "added": added, "removed": removed}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(o: &str, n: &str, all: bool) -> EditOp {
        EditOp { old_string: o.into(), new_string: n.into(), replace_all: all }
    }

    #[test]
    fn ambiguity_and_missing() {
        let src = "foo\nbar\nfoo\n";
        let e = apply_edits(src, &[op("foo", "x", false)]).unwrap_err();
        assert!(e.contains("2 times"), "{e}");
        assert!(apply_edits(src, &[op("zzz", "x", false)]).unwrap_err().contains("not found"));
        assert_eq!(apply_edits(src, &[op("bar", "baz", false)]).unwrap(), "foo\nbaz\nfoo\n");
    }

    #[test]
    fn replace_all() {
        assert_eq!(apply_edits("a b a", &[op("a", "c", true)]).unwrap(), "c b c");
    }

    #[test]
    fn crlf_preserved() {
        let src = "line1\r\nline2\r\nline3\r\n";
        let out = apply_edits(src, &[op("line1\nline2", "A\nB", false)]).unwrap();
        assert_eq!(out, "A\r\nB\r\nline3\r\n");
    }

    #[test]
    fn multi_edit_atomic() {
        let src = "one\ntwo\n";
        assert!(apply_edits(src, &[op("one", "1", false), op("missing", "x", false)]).is_err());
        assert_eq!(apply_edits(src, &[op("one", "1", false), op("two", "2", false)]).unwrap(), "1\n2\n");
        // later edits see earlier results
        assert_eq!(apply_edits(src, &[op("one", "uno", false), op("uno", "ein", false)]).unwrap(), "ein\ntwo\n");
    }

    #[test]
    fn mixed_line_endings_are_not_normalised() {
        let src = "a\r\nb\nc\r\n";
        assert_eq!(apply_edits(src, &[op("b", "B", false)]).unwrap(), "a\r\nB\nc\r\n");
        assert_eq!(apply_edits(src, &[op("a\nb", "x\ny", false)]).unwrap(), "x\r\ny\nc\r\n");
        assert!(apply_edits(src, &[op("zz\nb", "x", false)]).unwrap_err().contains("not found"));
        assert_eq!(apply_edits("a\r\nb\r\nc\n", &[op("a\nb", "x\ny", false)]).unwrap(), "x\r\ny\r\nc\n");
    }

    #[tokio::test]
    async fn read_file_huge_limit_and_non_utf8_edit() {
        use pm_types::{AllowAll, EventSink};
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.path().join("latin.txt"), b"caf\xe9 x\n").unwrap();
        let ctx = ToolContext {
            session_id: "s".into(),
            run_id: "r".into(),
            call_id: "c".into(),
            cwd: dir.path().to_path_buf(),
            cancel: Default::default(),
            events: EventSink::noop(),
            permission: Arc::new(AllowAll),
            read_only: false,
        };
        let r = ReadFile.call(json!({"path":"a.txt","offset":2,"limit":u64::MAX}), &ctx).await;
        assert!(!r.is_error && r.content.contains("     2\ttwo"), "{}", r.content);
        let r = EditFile.call(json!({"path":"latin.txt","old_string":"x","new_string":"y"}), &ctx).await;
        assert!(r.is_error && r.content.contains("UTF-8"), "{}", r.content);
        assert_eq!(std::fs::read(dir.path().join("latin.txt")).unwrap(), b"caf\xe9 x\n");
    }

    #[tokio::test]
    async fn edit_tool_end_to_end() {
        use pm_types::{AllowAll, EventSink};
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x\r\ny\r\nx\r\n").unwrap();
        let ctx = ToolContext {
            session_id: "s".into(),
            run_id: "r".into(),
            call_id: "c".into(),
            cwd: dir.path().to_path_buf(),
            cancel: Default::default(),
            events: EventSink::noop(),
            permission: Arc::new(AllowAll),
            read_only: false,
        };
        let r = EditFile.call(json!({"path":"a.txt","old_string":"x","new_string":"z"}), &ctx).await;
        assert!(r.is_error);
        let r = EditFile.call(json!({"path":"a.txt","old_string":"x","new_string":"z","replace_all":true}), &ctx).await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(std::fs::read_to_string(dir.path().join("a.txt")).unwrap(), "z\r\ny\r\nz\r\n");
        let ro = ToolContext { read_only: true, ..ctx.clone() };
        let r = WriteFile.call(json!({"path":"b.txt","content":"hi"}), &ro).await;
        assert!(r.is_error && r.content.contains("Plan"));
        let r = WriteFile.call(json!({"path":"sub/b.txt","content":"hi\n"}), &ctx).await;
        assert!(!r.is_error);
        let r = ReadFile.call(json!({"path":"sub/b.txt"}), &ctx).await;
        assert!(r.content.contains("     1\thi"));
    }

    /// Devices and FIFOs are refused instead of reading forever (`/dev/zero`) or blocking (FIFO), also in the
    /// approval preview, which runs before the user has said anything.
    #[cfg(unix)]
    #[tokio::test]
    async fn non_regular_files_are_refused() {
        use pm_types::{AllowAll, EventSink};
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            session_id: "s".into(),
            run_id: "r".into(),
            call_id: "c".into(),
            cwd: dir.path().to_path_buf(),
            cancel: Default::default(),
            events: EventSink::noop(),
            permission: Arc::new(AllowAll),
            read_only: false,
        };
        let t = std::time::Duration::from_secs(5);
        let r = tokio::time::timeout(t, ReadFile.call(json!({"path":"/dev/zero"}), &ctx)).await.expect("read_file hung");
        assert!(r.is_error && r.content.contains("not a regular file"), "{}", r.content);
        let r = tokio::time::timeout(t, EditFile.call(json!({"path":"/dev/zero","old_string":"a","new_string":"b"}), &ctx)).await.expect("edit hung");
        assert!(r.is_error && r.content.contains("not a regular file"), "{}", r.content);
        let p = tokio::time::timeout(t, WriteFile.preview(&json!({"path":"/dev/zero","content":"x"}), dir.path())).await.expect("preview hung");
        assert!(p.is_some());
        let fifo = dir.path().join("pipe");
        if std::process::Command::new("mkfifo").arg(&fifo).status().map(|s| s.success()).unwrap_or(false) {
            let r = tokio::time::timeout(t, ReadFile.call(json!({"path":"pipe"}), &ctx)).await.expect("fifo read hung");
            assert!(r.is_error, "{}", r.content);
            let r = tokio::time::timeout(t, WriteFile.call(json!({"path":"pipe","content":"x"}), &ctx)).await.expect("fifo write hung");
            assert!(r.is_error, "{}", r.content);
            let p = tokio::time::timeout(t, EditFile.preview(&json!({"path":"pipe","old_string":"a","new_string":"b"}), dir.path())).await.expect("preview hung");
            assert!(p.is_none());
        }
    }
}
