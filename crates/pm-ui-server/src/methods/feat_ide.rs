//! Polymind "Code" workspace (light IDE) server side: `polymind.ide.*`.
//!
//! Every method takes `sessionKey` or `projectId` and works inside that project folder (the session's `cwd`, else its
//! project path). All paths in requests and replies are root-relative with `/`. Path safety: everything goes through
//! `files::resolve_under` (canonicalised, a symlink may not lead out of the folder); targets that do not exist yet
//! are resolved by their nearest existing ancestor plus validated plain names; `.git/` is never written.
//!
//! File methods
//! * `polymind.ide.root`        -> `{root,name,isGit,branch,sessionKey,projectId,hasCheckpoints}`
//! * `polymind.ide.tree`        `{path}` -> `{path,entries:[{name,path,kind,size?,mtimeMs?,symlink?}],truncated}` (lazy, one level)
//! * `polymind.ide.fileList`    -> `{files,truncated}` (flat list for quick open)
//! * `polymind.ide.stat`        `{paths}` -> `{files:[{path,exists,hash?,size?,mtimeMs?}]}`
//! * `polymind.ide.file.read`   `{path}` -> text (<= 2 MB, line endings normalised to `\n`, BOM stripped, `eol`, `bom`),
//!   image (base64, <= 5 MB), binary or large (metadata only). `hash` = sha256 of the raw bytes.
//! * `polymind.ide.file.write`  `{path,content,expectedHash?,create?}` atomic (temp file + rename), keeps CRLF/BOM and
//!   permissions; a file that changed on disk (hash differs) answers error code `CONFLICT` with `details.currentHash`.
//! * `polymind.ide.file.create|rename|delete`, `polymind.ide.trash.list|restore` (delete moves into
//!   `<data dir>/ide-trash/<id>/` and can be undone)
//! * `polymind.ide.search`      ripgrep when it is on PATH, otherwise a built-in walker (10 s cap, 1 MB per file)
//!
//! Every change emits `polymind.ide.file.changed {projectRoot,path,op,hash?,from?}` so open editors refresh.
//!
//! Git (read-only `git` CLI in the folder; a non-repo answers `isGit:false`)
//! * `polymind.ide.git.status|diff|log`, `polymind.ide.git.discard {path,confirm:true,sessionKey?}` (file goes to the
//!   trash and a checkpoint is taken first, then `git checkout HEAD -- path`; an untracked file is moved to the trash,
//!   answer `deleted:true`). A checkpoint that fails stops the discard before anything is touched.
//!
//! Review of the agent's work
//! * `polymind.ide.checkpoint.take`, `polymind.ide.changes {sessionKey,sinceCheckpointId?}`,
//!   `polymind.ide.reviewed.get|set` (kv `ide/reviewed/<session id>`; without a chat the marks belong to the folder,
//!   kv `ide/reviewed/root/<sha256 of the folder>`).
//!
//! Open in another editor: `polymind.ide.openIn.list`, `polymind.ide.openIn {app,path?,line?}`. Fixed allow-list of
//! apps, `Command` with an argument array (no shell), the path must be inside the project. `POLYMIND_IDE_OPEN_DRY_RUN`
//! answers what would run without launching.
//!
//! Terminal (`portable-pty`): `polymind.ide.terminal.open|write|resize|close|list|replay`, events
//! `polymind.ide.terminal.data {terminalId,seq,data(base64)}` and `polymind.ide.terminal.exit`. Login shell in the
//! project folder, environment scrubbed of secrets. At most 4 live terminals. Dispatch has no per-connection
//! identity, so a reaper task (started with the first terminal) kills every terminal after the server had no client
//! connection for 30 s, drops exited ones after 60 s and kills idle ones after 12 h.
//! `POLYMIND_IDE_SHELL` overrides the shell (tests).

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, UNIX_EPOCH};

use base64::Engine as _;
use pm_types::*;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::feat_system::{missing_dirs, remove_new_dirs};
use super::files::{colon_refused, resolve_under};
use super::users::{hidden_chars_error, HIDDEN_CHARS_CODE};
use crate::ctx::UiCtx;
use crate::wire::*;

pub const METHODS: &[&str] = &[
    "polymind.ide.root",
    "polymind.ide.tree",
    "polymind.ide.fileList",
    "polymind.ide.stat",
    "polymind.ide.file.read",
    "polymind.ide.file.write",
    "polymind.ide.file.create",
    "polymind.ide.file.rename",
    "polymind.ide.file.delete",
    "polymind.ide.trash.list",
    "polymind.ide.trash.restore",
    "polymind.ide.search",
    "polymind.ide.git.status",
    "polymind.ide.git.diff",
    "polymind.ide.git.log",
    "polymind.ide.git.discard",
    "polymind.ide.checkpoint.take",
    "polymind.ide.changes",
    "polymind.ide.reviewed.get",
    "polymind.ide.reviewed.set",
    "polymind.ide.openIn.list",
    "polymind.ide.openIn",
    "polymind.ide.terminal.open",
    "polymind.ide.terminal.write",
    "polymind.ide.terminal.resize",
    "polymind.ide.terminal.close",
    "polymind.ide.terminal.list",
    "polymind.ide.terminal.replay",
];

const SKIP: &[&str] = &[".git", "node_modules", "target", ".DS_Store"];
const MAX_TREE: usize = 2000;
const MAX_FILE_LIST: usize = 30_000;
const MAX_TEXT: u64 = 2 * 1024 * 1024;
const MAX_IMAGE: u64 = 5 * 1024 * 1024;
const MAX_WRITE: usize = 8 * 1024 * 1024;
const MAX_DIFF: usize = 400_000;
/// Rows one git status answer lists.
const MAX_GIT_FILES: usize = 5000;
/// Files one `stat` call may hash (each up to 2 MB).
const MAX_STAT: usize = 500;
const SEARCH_TIME: Duration = Duration::from_secs(10);
const GIT_TIME: Duration = Duration::from_secs(20);

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    if !METHODS.contains(&method) {
        return None;
    }
    Some(run(ctx, method, p).await.map_err(|e| {
        // the disk work runs on a blocking thread, which does not know the language of the request
        let hidden = e.details.as_ref().is_some_and(|d| d["code"] == HIDDEN_CHARS_CODE);
        if hidden { hidden_chars_error(crate::translate::prefers_turkish(ctx)) } else { e }
    }))
}

async fn run(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> RpcResult {
    // Terminal calls that address an existing terminal need no folder.
    match method {
        "polymind.ide.terminal.write" => return term_write(p).await,
        "polymind.ide.terminal.resize" => return term_resize(p),
        "polymind.ide.terminal.close" => return term_close(p),
        "polymind.ide.terminal.list" => return Ok(term_list()),
        "polymind.ide.terminal.replay" => return term_replay(p),
        "polymind.ide.openIn.list" => return blocking(open_in_list).await,
        _ => {}
    }
    let sc = scope(ctx, p).await?;
    match method {
        "polymind.ide.root" => root_info(ctx, &sc).await,
        "polymind.ide.tree" => {
            let rel = p_str(p, "path").unwrap_or("").to_string();
            blocking(move || tree(&sc.root, &rel)).await
        }
        "polymind.ide.fileList" => blocking(move || file_list(&sc.root)).await,
        "polymind.ide.stat" => {
            let paths = p_str_list(p, "paths");
            if paths.len() > MAX_STAT {
                return Err(RpcError::invalid(format!("at most {MAX_STAT} paths")));
            }
            blocking(move || Ok(stat(&sc.root, &paths))).await
        }
        "polymind.ide.file.read" => {
            let rel = req_str(p, "path")?;
            blocking(move || file_read(&sc.root, &rel)).await
        }
        "polymind.ide.file.write" => file_write_rpc(ctx, &sc, p).await,
        "polymind.ide.file.create" => file_create_rpc(ctx, &sc, p).await,
        "polymind.ide.file.rename" => file_rename_rpc(ctx, &sc, p).await,
        "polymind.ide.file.delete" => file_delete_rpc(ctx, &sc, p).await,
        "polymind.ide.trash.list" => {
            let dir = trash_dir(ctx);
            blocking(move || trash_list(&dir, &sc.root)).await
        }
        "polymind.ide.trash.restore" => trash_restore_rpc(ctx, &sc, p).await,
        "polymind.ide.search" => search(&sc.root, p).await,
        "polymind.ide.git.status" => git_status_rpc(&sc.root).await,
        "polymind.ide.git.diff" => git_diff_rpc(&sc.root, p).await,
        "polymind.ide.git.log" => git_log_rpc(&sc.root, p).await,
        "polymind.ide.git.discard" => git_discard_rpc(ctx, &sc, p).await,
        "polymind.ide.checkpoint.take" => checkpoint_take_rpc(ctx, &sc, p).await,
        "polymind.ide.changes" => changes_rpc(ctx, &sc, p).await,
        "polymind.ide.reviewed.get" => reviewed_get(ctx, &sc).await,
        "polymind.ide.reviewed.set" => reviewed_set(ctx, &sc, p).await,
        "polymind.ide.openIn" => open_in_rpc(&sc, p).await,
        "polymind.ide.terminal.open" => term_open(ctx, &sc, p).await,
        _ => Err(RpcError::unknown_method(method)),
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, RpcError> + Send + 'static) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| RpcError::unavailable(e.to_string()))?
}

fn req_str(p: &Value, k: &str) -> Result<String, RpcError> {
    p_str(p, k).map(str::to_string).ok_or_else(|| RpcError::invalid(format!("{k} required")))
}

// ------------------------------------------------------------------ scope

struct Scope {
    root: PathBuf,
    session: Option<SessionMeta>,
    session_key: Option<String>,
    project_id: Option<String>,
}

async fn scope(ctx: &Arc<UiCtx>, p: &Value) -> Result<Scope, RpcError> {
    let no_folder = || RpcError::invalid("this chat has no project folder");
    let (mut root, session, session_key, project_id) = if let Some(key) = p_str(p, "sessionKey") {
        let meta = ctx.resolve_session(key, p_str(p, "agentId"), false).await?;
        let pid = meta.project_id.clone();
        (meta.cwd.clone(), Some(meta), Some(key.to_string()), pid)
    } else if let Some(pid) = p_str(p, "projectId") {
        let projects = ctx.deps.store.list_projects().await?;
        let found = projects.into_iter().find(|x| x.id == pid).ok_or_else(|| RpcError::invalid("project not found"))?;
        (Some(found.path), None, None, Some(pid.to_string()))
    } else {
        return Err(RpcError::invalid("sessionKey or projectId required"));
    };
    if root.is_none() {
        if let Some(pid) = &project_id {
            if let Ok(projects) = ctx.deps.store.list_projects().await {
                root = projects.into_iter().find(|x| &x.id == pid).map(|x| x.path);
            }
        }
    }
    let had_root = root.is_some();
    let root = root.and_then(|r| std::fs::canonicalize(r).ok()).filter(|r| r.is_dir()).ok_or_else(|| {
        // a folder that was recorded but is gone (moved or deleted) is not the same as a chat without a folder
        if had_root { RpcError::invalid("the project folder does not exist any more") } else { no_folder() }
    })?;
    Ok(Scope { root, session, session_key, project_id })
}

fn clean(p: &Path) -> String {
    let s = p.display().to_string();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => rest.to_string(),
        _ => s,
    }
}

fn rel_of(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).map(|r| if cfg!(windows) { r.to_string_lossy().replace('\\', "/") } else { r.to_string_lossy().into_owned() }).unwrap_or_default()
}

fn sha_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn mtime_ms(md: &std::fs::Metadata) -> Option<u64> {
    md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64)
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn skipped(name: &str) -> bool {
    SKIP.contains(&name)
}

// ------------------------------------------------------------ path safety

/// Plain, validated components of a root-relative path ("" -> empty).
fn components(rel: &str) -> Result<Vec<String>, RpcError> {
    if rel.starts_with('/') || rel.starts_with('\\') {
        return Err(RpcError::invalid("path must be relative to the project"));
    }
    let mut out = Vec::new();
    // `\` and `:` are separators / drive marks only on Windows; elsewhere they are ordinary name characters
    // (`back\slash.txt`, `time 10:30.txt`), and turning `\` into `/` there would address a different file.
    let normalized = if cfg!(windows) { rel.replace('\\', "/") } else { rel.to_string() };
    for c in normalized.split('/') {
        if c.is_empty() || c == "." {
            continue;
        }
        if c == ".." || colon_refused(c, out.is_empty()) || c.contains('\0') {
            return Err(RpcError::invalid("path is not allowed"));
        }
        out.push(c.to_string());
    }
    Ok(out)
}

fn refuse_git(comps: &[String]) -> Result<(), RpcError> {
    if comps.iter().any(|c| c.eq_ignore_ascii_case(".git")) {
        return Err(RpcError::invalid("the .git folder cannot be changed here"));
    }
    Ok(())
}

/// The resolved target (symlinks followed) may not be inside a `.git` folder of the project either.
fn refuse_git_real(root: &Path, real: &Path) -> Result<(), RpcError> {
    let rel = real.strip_prefix(root).map_err(|_| outside())?;
    if rel.components().any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case(".git")) {
        return Err(RpcError::invalid("the .git folder cannot be changed here"));
    }
    Ok(())
}

fn outside() -> RpcError {
    RpcError::invalid("path not found in this project")
}

/// Existing file or folder, symlinks resolved and checked.
fn resolve_existing(root: &Path, rel: &str) -> Result<PathBuf, RpcError> {
    let comps = components(rel)?;
    resolve_under(root, &comps.join("/")).ok_or_else(outside)
}

/// An existing entry itself (a symlink is not followed): parent resolved, last name joined.
fn resolve_entry(root: &Path, rel: &str) -> Result<PathBuf, RpcError> {
    let comps = components(rel)?;
    let Some((last, parents)) = comps.split_last() else { return Err(RpcError::invalid("path required")) };
    let parent = resolve_under(root, &parents.join("/")).filter(|d| d.is_dir()).ok_or_else(outside)?;
    let full = parent.join(last);
    std::fs::symlink_metadata(&full).map_err(|_| outside())?;
    refuse_git_real(root, &full)?;
    Ok(full)
}

/// A path that may not exist yet: nearest existing ancestor (resolved) plus plain new names. Nothing is created here
/// (see `with_parents`). Names that are on disk already are taken as they are: such a file can still be edited or renamed.
fn resolve_new(root: &Path, rel: &str) -> Result<PathBuf, RpcError> {
    let path = resolve_target(root, rel)?;
    let on_disk = path.ancestors().find(|a| std::fs::symlink_metadata(a).is_ok()).unwrap_or(root);
    let new_names = path.strip_prefix(on_disk).map_err(|_| outside())?;
    let bad = |n: std::path::Component| {
        let n = n.as_os_str().to_string_lossy();
        pm_remote_proto::names::has_hidden(&n) || super::feat_channels::nothing_to_see(&n)
    };
    if new_names.components().any(bad) {
        return Err(hidden_chars_error(false));
    }
    Ok(path)
}

/// Makes the missing folders above `path`, then runs `write`; when anything fails, the folders made here go again.
fn with_parents<T>(path: &Path, write: impl FnOnce() -> Result<T, RpcError>) -> Result<T, RpcError> {
    let Some(parent) = path.parent() else { return write() };
    let made = missing_dirs(parent);
    let done = std::fs::create_dir_all(parent).map_err(|e| RpcError::invalid(format!("could not create the folder: {e}"))).and_then(|()| write());
    if done.is_err() {
        remove_new_dirs(&made);
    }
    done
}

/// `resolve_new` without the check of the new names (the trash puts a file back under the name it had).
fn resolve_target(root: &Path, rel: &str) -> Result<PathBuf, RpcError> {
    let comps = components(rel)?;
    if comps.is_empty() {
        return Err(RpcError::invalid("path required"));
    }
    refuse_git(&comps)?;
    let mut keep = comps.len();
    let mut base = loop {
        if let Some(b) = resolve_under(root, &comps[..keep].join("/")) {
            break b;
        }
        if keep == 0 {
            return Err(outside());
        }
        keep -= 1;
    };
    refuse_git_real(root, &base)?;
    if keep == comps.len() {
        return Ok(base);
    }
    if !base.is_dir() {
        return Err(RpcError::invalid("parent is not a folder"));
    }
    let rest = &comps[keep..];
    for (i, name) in rest.iter().enumerate() {
        base.push(name);
        // a dangling symlink would lead the write elsewhere
        if let Ok(md) = std::fs::symlink_metadata(&base) {
            if md.file_type().is_symlink() || i + 1 < rest.len() {
                return Err(outside());
            }
        }
    }
    Ok(base)
}

// ------------------------------------------------------------------- tree

fn tree(root: &Path, rel: &str) -> RpcResult {
    let dir = resolve_existing(root, rel)?;
    if !dir.is_dir() {
        return Err(RpcError::invalid("not a folder"));
    }
    let mut entries: Vec<Value> = Vec::new();
    let mut truncated = false;
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if skipped(&name) {
                continue;
            }
            let Ok(lmd) = std::fs::symlink_metadata(e.path()) else { continue };
            let is_link = lmd.file_type().is_symlink();
            let md = if is_link {
                let Ok(real) = std::fs::canonicalize(e.path()) else { continue };
                if !real.starts_with(root) {
                    continue;
                }
                match std::fs::metadata(&real) {
                    Ok(m) => m,
                    Err(_) => continue,
                }
            } else {
                lmd
            };
            let mut v = json!({
                "name": name,
                "path": rel_of(root, &e.path()),
                "kind": if md.is_dir() { "directory" } else { "file" },
            });
            if md.is_file() {
                v["size"] = json!(md.len());
            }
            if let Some(t) = mtime_ms(&md) {
                v["mtimeMs"] = json!(t);
            }
            if is_link {
                v["symlink"] = json!(true);
            }
            entries.push(v);
            if entries.len() >= MAX_TREE {
                truncated = true;
                break;
            }
        }
    }
    entries.sort_by(|a, b| {
        let d = |v: &Value| v["kind"] == "directory";
        d(b).cmp(&d(a)).then_with(|| a["name"].as_str().unwrap_or("").to_lowercase().cmp(&b["name"].as_str().unwrap_or("").to_lowercase()))
    });
    Ok(json!({ "path": rel_of(root, &dir), "entries": entries, "truncated": truncated }))
}

/// Whether `p` is a symlink to a file inside the project (what the tree shows as a linked file).
fn links_to_inner_file(root: &Path, p: &Path) -> bool {
    std::fs::canonicalize(p).is_ok_and(|real| real.starts_with(root) && real.is_file())
}

/// Every file below `root`. With `links` also the symlinks to files inside the project (a search leaves them out: it
/// would find the same text twice).
fn walk_files(root: &Path, links: bool, mut each: impl FnMut(&Path) -> bool) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if skipped(&name) {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if (ft.is_file() || (links && ft.is_symlink() && links_to_inner_file(root, &e.path()))) && !each(&e.path()) {
                return;
            }
        }
    }
}

fn file_list(root: &Path) -> RpcResult {
    let mut files: Vec<String> = Vec::new();
    let mut truncated = false;
    walk_files(root, true, |p| {
        if files.len() >= MAX_FILE_LIST {
            truncated = true;
            return false;
        }
        files.push(rel_of(root, p));
        true
    });
    files.sort();
    Ok(json!({ "files": files, "truncated": truncated }))
}

fn stat(root: &Path, paths: &[String]) -> Value {
    let files: Vec<Value> = paths
        .iter()
        .map(|rel| match resolve_existing(root, rel) {
            Ok(real) if real.is_file() => {
                let md = std::fs::metadata(&real).ok();
                let mut v = json!({ "path": rel, "exists": true });
                if let Some(md) = md {
                    v["size"] = json!(md.len());
                    if let Some(t) = mtime_ms(&md) {
                        v["mtimeMs"] = json!(t);
                    }
                    if md.len() <= MAX_TEXT {
                        if let Ok(b) = std::fs::read(&real) {
                            v["hash"] = json!(sha_hex(&b));
                        }
                    }
                }
                v
            }
            _ => json!({ "path": rel, "exists": false }),
        })
        .collect();
    json!({ "files": files })
}

// ------------------------------------------------------------------- read

fn detect_eol(text: &str) -> &'static str {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count().saturating_sub(crlf);
    if crlf > lf {
        "crlf"
    } else {
        "lf"
    }
}

fn file_read(root: &Path, rel: &str) -> RpcResult {
    let real = resolve_existing(root, rel)?;
    let md = std::fs::metadata(&real).map_err(|_| outside())?;
    if !md.is_file() {
        return Err(RpcError::invalid("not a file"));
    }
    let name = real.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mime = mime_guess::from_path(&real).first_or_octet_stream().to_string();
    let writable = !md.permissions().readonly();
    let mut v = json!({
        "path": rel_of(root, &real), "name": name, "size": md.len(), "mime": mime,
        "eol": "lf", "bom": false, "readOnly": !writable,
    });
    if let Some(t) = mtime_ms(&md) {
        v["mtimeMs"] = json!(t);
    }
    let is_image = mime.starts_with("image/") && mime != "image/svg+xml";
    if (is_image && md.len() > MAX_IMAGE) || (!is_image && md.len() > MAX_TEXT) {
        v["kind"] = json!("large");
        v["readOnly"] = json!(true);
        return Ok(v);
    }
    let bytes = std::fs::read(&real).map_err(|e| RpcError::invalid(format!("could not read the file: {e}")))?;
    v["hash"] = json!(sha_hex(&bytes));
    if is_image {
        v["kind"] = json!("image");
        v["base64"] = json!(b64(&bytes));
        v["readOnly"] = json!(true);
        return Ok(v);
    }
    let binary = bytes.iter().take(8192).any(|b| *b == 0);
    let (body, bom) = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(rest) => (rest, true),
        None => (&bytes[..], false),
    };
    match (binary, std::str::from_utf8(body)) {
        (false, Ok(text)) => {
            v["kind"] = json!("text");
            v["eol"] = json!(detect_eol(text));
            v["bom"] = json!(bom);
            v["content"] = json!(text.replace("\r\n", "\n"));
        }
        _ => {
            v["kind"] = json!("binary");
            v["readOnly"] = json!(true);
        }
    }
    Ok(v)
}

// ------------------------------------------------------------------ write

fn event(ctx: &UiCtx, sc: &Scope, path: &str, op: &str, extra: Value) {
    let mut payload = json!({ "projectRoot": clean(&sc.root), "path": path, "op": op });
    if let (Some(o), Some(e)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, val) in e {
            o.insert(k.clone(), val.clone());
        }
    }
    ctx.emit_event("polymind.ide.file.changed", payload);
}

fn atomic_write(real: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = real.parent().ok_or_else(|| std::io::Error::other("no parent folder"))?;
    // a short temp name: the file's own name may already use most of the 255-byte limit of the file system
    let tmp = dir.join(format!(".pm-tmp-{}", &uuid::Uuid::new_v4().simple().to_string()[..16]));
    let res = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        if let Ok(md) = std::fs::metadata(real) {
            let _ = std::fs::set_permissions(&tmp, md.permissions());
        }
        std::fs::rename(&tmp, real)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

struct Written {
    path: String,
    hash: String,
    size: u64,
    mtime: Option<u64>,
    op: &'static str,
}

/// Held from the hash check (or the "does it exist" check) to the rename, so two writes that both expected the same
/// hash cannot both succeed, and two creates of one name cannot both succeed. Renames, deletes and restores hold it too:
/// the second of two finds the file gone and says so. All of these run on blocking threads and are short (a write is at
/// most 8 MB, a move is a rename), so one lock for all of them is enough.
fn write_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner())
}

fn do_write(root: &Path, rel: &str, content: &str, expected: Option<&str>, create: bool) -> Result<Written, RpcError> {
    if content.len() > MAX_WRITE {
        return Err(RpcError::invalid("content is larger than 8 MB"));
    }
    let _w = write_lock();
    let comps = components(rel)?;
    refuse_git(&comps)?;
    let (real, op, eol, bom) = match resolve_existing(root, rel) {
        Ok(real) => {
            if !real.is_file() {
                return Err(RpcError::invalid("not a file"));
            }
            refuse_git_real(root, &real)?;
            // the temp file + rename would replace a read-only file without complaint (file.read says readOnly)
            if std::fs::metadata(&real).map(|m| m.permissions().readonly()).unwrap_or(false) {
                return Err(RpcError::invalid("the file is read-only"));
            }
            let expected = expected.ok_or_else(|| RpcError::invalid("expectedHash required"))?;
            let current = std::fs::read(&real).map_err(|e| RpcError::invalid(format!("could not read the file: {e}")))?;
            let current_hash = sha_hex(&current);
            if !current_hash.eq_ignore_ascii_case(expected) {
                return Err(RpcError::new("CONFLICT", "the file changed on disk since it was opened")
                    .with_details(json!({ "currentHash": current_hash, "path": rel_of(root, &real) })));
            }
            let (body, bom) = match current.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
                Some(r) => (r, true),
                None => (&current[..], false),
            };
            let eol = detect_eol(&String::from_utf8_lossy(body));
            (real, "write", eol, bom)
        }
        Err(_) => {
            if !create {
                return Err(RpcError::invalid("file not found (pass create:true to create it)"));
            }
            (resolve_new(root, rel)?, "create", "lf", false)
        }
    };
    let normalized = content.replace("\r\n", "\n");
    let mut bytes: Vec<u8> = Vec::with_capacity(normalized.len() + 3);
    if bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    if eol == "crlf" {
        bytes.extend_from_slice(normalized.replace('\n', "\r\n").as_bytes());
    } else {
        bytes.extend_from_slice(normalized.as_bytes());
    }
    with_parents(&real, || atomic_write(&real, &bytes).map_err(|e| RpcError::invalid(format!("could not write the file: {e}"))))?;
    let md = std::fs::metadata(&real).ok();
    Ok(Written {
        path: rel_of(root, &real),
        hash: sha_hex(&bytes),
        size: bytes.len() as u64,
        mtime: md.as_ref().and_then(mtime_ms),
        op,
    })
}

async fn file_write_rpc(ctx: &Arc<UiCtx>, sc: &Scope, p: &Value) -> RpcResult {
    let rel = req_str(p, "path")?;
    let content = p.get("content").and_then(Value::as_str).ok_or_else(|| RpcError::invalid("content required"))?.to_string();
    let expected = p_str(p, "expectedHash").map(str::to_string);
    let create = p_bool(p, "create").unwrap_or(false);
    let root = sc.root.clone();
    let w = blocking(move || do_write(&root, &rel, &content, expected.as_deref(), create)).await?;
    event(ctx, sc, &w.path, w.op, json!({ "hash": w.hash }));
    Ok(json!({ "path": w.path, "hash": w.hash, "size": w.size, "mtimeMs": w.mtime }))
}

async fn file_create_rpc(ctx: &Arc<UiCtx>, sc: &Scope, p: &Value) -> RpcResult {
    let rel = req_str(p, "path")?;
    let kind = p_str(p, "kind").unwrap_or("file").to_string();
    let content = p.get("content").and_then(Value::as_str).unwrap_or("").to_string();
    if content.len() > MAX_WRITE {
        return Err(RpcError::invalid("content is larger than 8 MB"));
    }
    if !matches!(kind.as_str(), "file" | "directory") {
        return Err(RpcError::invalid("kind must be file or directory"));
    }
    let root = sc.root.clone();
    let path = blocking(move || {
        let _w = write_lock();
        let full = resolve_new(&root, &rel)?;
        if std::fs::symlink_metadata(&full).is_ok() {
            return Err(RpcError::invalid("already exists").with_detail_code("EXISTS"));
        }
        with_parents(&full, || match kind.as_str() {
            "directory" => std::fs::create_dir(&full).map_err(|e| RpcError::invalid(format!("could not create the folder: {e}"))),
            "file" => atomic_write(&full, content.as_bytes()).map_err(|e| RpcError::invalid(format!("could not create the file: {e}"))),
            _ => Err(RpcError::invalid("kind must be file or directory")),
        })?;
        Ok(rel_of(&root, &full))
    })
    .await?;
    event(ctx, sc, &path, "create", json!({}));
    Ok(json!({ "path": path }))
}

async fn file_rename_rpc(ctx: &Arc<UiCtx>, sc: &Scope, p: &Value) -> RpcResult {
    let from = req_str(p, "from")?;
    let to = req_str(p, "to")?;
    let root = sc.root.clone();
    let (f, t) = blocking(move || {
        let _w = write_lock();
        refuse_git(&components(&from)?)?;
        let src = resolve_entry(&root, &from)?;
        if src == root {
            return Err(RpcError::invalid("the project folder cannot be renamed"));
        }
        let mut dst = resolve_new(&root, &to)?;
        if std::fs::symlink_metadata(&dst).is_ok() {
            // A case-only rename ("padded.txt" -> "Padded.txt") on a case-insensitive disk finds the file itself.
            let new_name = components(&to)?.pop().unwrap_or_default();
            let old_name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let case_only = new_name != old_name && new_name.to_lowercase() == old_name.to_lowercase();
            match src.parent() {
                Some(parent) if case_only && same_entry(&src, &dst) => dst = parent.join(new_name),
                _ => return Err(RpcError::invalid("target exists")),
            }
        } else if dst.starts_with(&src) {
            return Err(RpcError::invalid("cannot move a folder into itself"));
        }
        with_parents(&dst, || std::fs::rename(&src, &dst).map_err(|e| RpcError::invalid(format!("could not rename: {e}"))))?;
        Ok((rel_of(&root, &src), rel_of(&root, &dst)))
    })
    .await?;
    event(ctx, sc, &t, "rename", json!({ "from": f }));
    Ok(json!({ "from": f, "to": t }))
}

/// Whether two paths name the same directory entry (a case-insensitive disk resolves "a.txt" and "A.txt" to one file).
fn same_entry(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase(),
            _ => false,
        }
    }
}

// ------------------------------------------------------------------ trash

fn trash_dir(ctx: &UiCtx) -> PathBuf {
    ctx.cfg.data_dir.clone().unwrap_or_else(|| std::env::temp_dir().join("polymind-ide-trash-root")).join("ide-trash")
}

/// The link itself, with the same target: never a copy of what it points to.
fn copy_link(src: &Path, dst: &Path) -> std::io::Result<()> {
    let target = std::fs::read_link(src)?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, dst)
    }
    #[cfg(windows)]
    {
        if std::fs::metadata(src).map(|m| m.is_dir()).unwrap_or(false) {
            std::os::windows::fs::symlink_dir(target, dst)
        } else {
            std::os::windows::fs::symlink_file(target, dst)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, dst);
        Err(std::io::Error::other("links are not supported here"))
    }
}

fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    let md = std::fs::symlink_metadata(src)?;
    if md.is_dir() {
        std::fs::create_dir_all(dst)?;
        for e in std::fs::read_dir(src)? {
            let e = e?;
            copy_recursive(&e.path(), &dst.join(e.file_name()))?;
        }
    } else if md.file_type().is_symlink() {
        copy_link(src, dst)?;
    } else {
        std::fs::copy(src, dst)?;
    }
    Ok(())
}

/// Moves `src` to `dst`, which does not exist yet (across disks: copy, then remove the source).
fn move_path(src: &Path, dst: &Path) -> std::io::Result<()> {
    if std::fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    if let Err(e) = copy_recursive(src, dst) {
        // the source is untouched: do not leave half a copy next to it
        if std::fs::symlink_metadata(dst).is_ok_and(|m| m.is_dir()) {
            let _ = std::fs::remove_dir_all(dst);
        } else {
            let _ = std::fs::remove_file(dst);
        }
        return Err(e);
    }
    if std::fs::symlink_metadata(src)?.is_dir() {
        std::fs::remove_dir_all(src)
    } else {
        std::fs::remove_file(src)
    }
}

/// Puts `src` (a copy when `keep`) into a new trash entry; returns the trash id.
fn trash_put(trash: &Path, root: &Path, src: &Path, keep: bool) -> Result<String, RpcError> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let dir = trash.join(&id);
    std::fs::create_dir_all(&dir).map_err(|e| RpcError::invalid(format!("trash is not available: {e}")))?;
    let is_dir = std::fs::symlink_metadata(src).map(|m| m.is_dir()).unwrap_or(false);
    let meta = json!({
        "root": clean(root), "rel": rel_of(root, src), "deletedAtMs": now() as u64,
        "kind": if is_dir { "directory" } else { "file" },
    });
    // The record first: an item moved into the trash without it could never be listed or restored.
    if let Err(e) = std::fs::write(dir.join("meta.json"), meta.to_string()) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(RpcError::invalid(format!("trash is not available: {e}")));
    }
    let item = dir.join("item");
    let res = if keep { copy_recursive(src, &item) } else { move_path(src, &item) };
    if let Err(e) = res {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(RpcError::invalid(format!("could not move to the trash: {e}")));
    }
    Ok(id)
}

async fn file_delete_rpc(ctx: &Arc<UiCtx>, sc: &Scope, p: &Value) -> RpcResult {
    let rel = req_str(p, "path")?;
    let root = sc.root.clone();
    let trash = trash_dir(ctx);
    let (id, path) = blocking(move || {
        let _w = write_lock();
        refuse_git(&components(&rel)?)?;
        let src = resolve_entry(&root, &rel)?;
        if src == root {
            return Err(RpcError::invalid("the project folder cannot be deleted"));
        }
        Ok((trash_put(&trash, &root, &src, false)?, rel_of(&root, &src)))
    })
    .await?;
    event(ctx, sc, &path, "delete", json!({}));
    Ok(json!({ "trashId": id, "path": path }))
}

fn trash_item(trash: &Path, id: &str) -> Result<(PathBuf, Value), RpcError> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(RpcError::invalid("invalid trashId"));
    }
    let dir = trash.join(id);
    let meta: Value = std::fs::read_to_string(dir.join("meta.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).ok_or_else(|| RpcError::invalid("trash item not found"))?;
    // a record without its item (restored a moment ago, or left by an older version) cannot be put back
    if std::fs::symlink_metadata(dir.join("item")).is_err() {
        return Err(RpcError::invalid("trash item not found"));
    }
    Ok((dir, meta))
}

fn trash_list(trash: &Path, root: &Path) -> RpcResult {
    let mut items: Vec<Value> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(trash) {
        for e in rd.flatten() {
            let id = e.file_name().to_string_lossy().into_owned();
            let Ok((_, meta)) = trash_item(trash, &id) else { continue };
            if meta["root"].as_str() != Some(clean(root).as_str()) {
                continue;
            }
            items.push(json!({ "trashId": id, "path": meta["rel"], "deletedAtMs": meta["deletedAtMs"], "kind": meta["kind"] }));
        }
    }
    items.sort_by_key(|v| std::cmp::Reverse(v["deletedAtMs"].as_u64().unwrap_or(0)));
    Ok(json!({ "items": items }))
}

async fn trash_restore_rpc(ctx: &Arc<UiCtx>, sc: &Scope, p: &Value) -> RpcResult {
    let id = req_str(p, "trashId")?;
    let root = sc.root.clone();
    let trash = trash_dir(ctx);
    let path = blocking(move || {
        let _w = write_lock();
        let (dir, meta) = trash_item(&trash, &id)?;
        if meta["root"].as_str() != Some(clean(&root).as_str()) {
            return Err(RpcError::invalid("trash item belongs to another project"));
        }
        let rel = meta["rel"].as_str().unwrap_or("").to_string();
        let target = resolve_target(&root, &rel)?;
        if std::fs::symlink_metadata(&target).is_ok() {
            return Err(RpcError::invalid("target exists"));
        }
        with_parents(&target, || move_path(&dir.join("item"), &target).map_err(|e| RpcError::invalid(format!("could not restore: {e}"))))?;
        let _ = std::fs::remove_dir_all(&dir);
        Ok(rel_of(&root, &target))
    })
    .await?;
    event(ctx, sc, &path, "create", json!({}));
    Ok(json!({ "path": path }))
}

// ----------------------------------------------------------------- search

fn glob_regex(glob: &str) -> Option<regex::Regex> {
    let mut re = String::from("^");
    let chars: Vec<char> = glob.trim_start_matches("./").chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' if chars.get(i + 1) == Some(&'*') => {
                i += 1;
                if chars.get(i + 1) == Some(&'/') {
                    i += 1;
                    re.push_str("(?:.*/)?");
                } else {
                    re.push_str(".*");
                }
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push('$');
    regex::Regex::new(&re).ok()
}

fn glob_ok(re: &regex::Regex, has_slash: bool, rel: &str) -> bool {
    if has_slash {
        re.is_match(rel)
    } else {
        re.is_match(rel.rsplit('/').next().unwrap_or(rel))
    }
}

fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let mut cands = vec![dir.join(name)];
        if cfg!(windows) {
            cands.push(dir.join(format!("{name}.exe")));
            cands.push(dir.join(format!("{name}.cmd")));
        }
        for c in cands {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

fn trim_line(s: &str) -> String {
    let t: String = s.trim_end_matches(['\r', '\n']).chars().take(300).collect();
    t
}

/// A plain-text query as a pattern that also pairs the Turkish letters `I`/`ı` and `İ`/`i` when letter case is ignored
/// (neither engine does: "istanbul" would miss "İstanbul", "IŞIK" would miss "ışık"). None when the query has none of
/// these letters and can be searched as it is.
fn turkish_case_pattern(query: &str) -> Option<String> {
    if query.contains(['\n', '\r']) || !query.contains(['i', 'I', '\u{130}', '\u{131}']) {
        return None;
    }
    let mut out = String::new();
    for c in query.chars() {
        match c {
            'i' => out.push_str("(?-i:[iI\u{130}])"),
            'I' => out.push_str("(?-i:[Ii\u{131}])"),
            '\u{130}' => out.push_str("(?-i:[\u{130}i])"),
            '\u{131}' => out.push_str("(?-i:[\u{131}I])"),
            c => out.push_str(&regex::escape(c.encode_utf8(&mut [0u8; 4]))),
        }
    }
    Some(out)
}

/// The same pairing for a typed pattern: its literal letters `i`, `I`, `ı` and `İ` also find their Turkish partner.
/// Escapes, group names, character ranges and class names stay as typed. None when nothing changes, when the pattern
/// sets its own case or free-spacing flags, or when the result is no pattern (the typed one is used then).
fn turkish_case_regex(pattern: &str) -> Option<String> {
    let s: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let (mut at, mut classes, mut changed) = (0, 0usize, false);
    // copies up to and including `end`
    let copy_to = |out: &mut String, at: &mut usize, end: &[char]| {
        while let Some(&c) = s.get(*at) {
            out.push(c);
            *at += 1;
            if end.contains(&c) {
                break;
            }
        }
    };
    while let Some(&c) = s.get(at) {
        let next = s.get(at + 1).copied();
        match c {
            '\\' => {
                out.push(c);
                out.extend(next);
                at += 2;
                if s.get(at) == Some(&'{') {
                    copy_to(&mut out, &mut at, &['}']);
                } else if let Some(n) = next.and_then(|n| match n { 'p' | 'P' => Some(1), 'x' => Some(2), 'u' => Some(4), 'U' => Some(8), _ => None }) {
                    out.extend(s.iter().skip(at).take(n));
                    at += n;
                }
            }
            '(' if classes == 0 && next == Some('?') => {
                let named = matches!(s.get(at + 2), Some('P' | '<'));
                let from = out.len();
                copy_to(&mut out, &mut at, if named { &['>'] } else { &[':', ')'] });
                if !named && out[from..].contains(['-', 'x']) {
                    return None;
                }
            }
            '[' => {
                if classes > 0 && next == Some(':') {
                    copy_to(&mut out, &mut at, &[']']);
                    continue;
                }
                classes += 1;
                out.push(c);
                at += 1;
                if s.get(at) == Some(&'^') {
                    out.push('^');
                    at += 1;
                }
                // a `]` or `-` right after the opening is a character of the class
                while let Some(&c) = s.get(at).filter(|c| matches!(c, ']' | '-')) {
                    out.push(c);
                    at += 1;
                }
            }
            ']' if classes > 0 => {
                classes -= 1;
                out.push(c);
                at += 1;
            }
            'i' | 'I' | '\u{130}' | '\u{131}' => {
                let letters = match c {
                    'i' => "iI\u{130}",
                    'I' => "Ii\u{131}",
                    '\u{130}' => "\u{130}i",
                    _ => "\u{131}I",
                };
                let in_range = at.checked_sub(1).and_then(|b| s.get(b)) == Some(&'-') || next == Some('-');
                if classes == 0 {
                    out.push_str(&format!("(?-i:[{letters}])"));
                    changed = true;
                } else if in_range {
                    out.push(c);
                } else {
                    out.push_str(letters);
                    changed = true;
                }
                at += 1;
            }
            c => {
                out.push(c);
                at += 1;
            }
        }
    }
    (changed && regex::Regex::new(&out).is_ok()).then_some(out)
}

async fn search(root: &Path, p: &Value) -> RpcResult {
    let query = p.get("query").and_then(Value::as_str).unwrap_or("").to_string();
    if query.is_empty() {
        return Err(RpcError::invalid("query required"));
    }
    let glob = p_str(p, "glob").map(str::trim).filter(|g| !g.is_empty()).map(str::to_string);
    let regex_mode = p_bool(p, "regex").unwrap_or(false);
    let case_sensitive = p_bool(p, "caseSensitive").unwrap_or(false);
    let limit = p_u64(p, "limit").unwrap_or(300).clamp(1, 1000) as usize;
    if let Some(rg) = find_program("rg") {
        match search_rg(&rg, root, &query, glob.as_deref(), regex_mode, case_sensitive, limit).await {
            Ok(v) => return Ok(v),
            Err(e) if e.code == "INVALID_REQUEST" => return Err(e),
            Err(_) => {} // fall back to the walker
        }
    }
    let root = root.to_path_buf();
    blocking(move || search_walk(&root, &query, glob.as_deref(), regex_mode, case_sensitive, limit)).await
}

/// One line of `rg --null` output: `path\0line:col:text` (a NUL after the name, so a name with `:` parses too).
fn parse_rg_line(line: &str) -> Option<(&str, u64, usize, &str)> {
    let (path, rest) = line.split_once('\0')?;
    let mut it = rest.splitn(3, ':');
    let (ln, col, text) = (it.next()?, it.next()?, it.next()?);
    Some((path, ln.parse().ok()?, col.parse().ok()?, text))
}

async fn search_rg(rg: &Path, root: &Path, query: &str, glob: Option<&str>, regex_mode: bool, case_sensitive: bool, limit: usize) -> RpcResult {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut cmd = tokio::process::Command::new(rg);
    cmd.current_dir(root).args(["--line-number", "--column", "--no-heading", "--with-filename", "--null", "--color", "never", "--max-columns", "300", "--max-columns-preview", "--max-filesize", "1M", "--hidden"]);
    for s in SKIP {
        cmd.arg("--glob").arg(format!("!{s}"));
    }
    if let Some(g) = glob {
        cmd.arg("--glob").arg(g);
    }
    let folded = match (case_sensitive, regex_mode) {
        (true, _) => None,
        (false, true) => turkish_case_regex(query),
        (false, false) => turkish_case_pattern(query),
    };
    if !regex_mode && folded.is_none() {
        cmd.arg("-F");
    }
    cmd.arg(if case_sensitive { "-s" } else { "-i" });
    cmd.arg("-e").arg(folded.as_deref().unwrap_or(query)).arg("--").arg(".");
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| RpcError::unavailable(e.to_string()))?;
    let stdout = child.stdout.take().ok_or_else(|| RpcError::unavailable("no output"))?;
    // raw bytes per line: a match in a file that is not UTF-8 must not end the whole search
    let mut reader = BufReader::new(stdout);
    let mut raw: Vec<u8> = Vec::new();
    let mut matches: Vec<Value> = Vec::new();
    let mut files: std::collections::HashSet<String> = Default::default();
    let mut truncated = false;
    let deadline = Instant::now() + SEARCH_TIME;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        raw.clear();
        match tokio::time::timeout(left, reader.read_until(b'\n', &mut raw)).await {
            Ok(Ok(0)) | Ok(Err(_)) => break,
            Ok(Ok(_)) => {}
            Err(_) => {
                truncated = true;
                break;
            }
        }
        let line = String::from_utf8_lossy(&raw);
        let Some((path, ln, col, text)) = parse_rg_line(line.trim_end_matches(['\r', '\n'])) else { continue };
        if matches.len() >= limit {
            truncated = true;
            break;
        }
        let path = path.trim_start_matches("./").to_string();
        files.insert(path.clone());
        // rg columns are bytes; the UI counts characters
        let char_col = text.get(..col.saturating_sub(1)).map(|s| s.chars().count() + 1).unwrap_or(col);
        matches.push(json!({ "path": path, "line": ln, "col": char_col, "text": trim_line(text) }));
    }
    if truncated {
        let _ = child.kill().await;
    } else if let Ok(Ok(st)) = tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        // exit 2 is also "some file could not be read": only a regex pattern can be the reason for an empty answer
        if st.code() == Some(2) && matches.is_empty() && regex_mode {
            return Err(RpcError::invalid("invalid search pattern"));
        }
    }
    Ok(json!({ "matches": matches, "truncated": truncated, "engine": "rg", "files": files.len() }))
}

fn search_walk(root: &Path, query: &str, glob: Option<&str>, regex_mode: bool, case_sensitive: bool, limit: usize) -> RpcResult {
    let pattern = if regex_mode {
        (!case_sensitive).then(|| turkish_case_regex(query)).flatten().unwrap_or_else(|| query.to_string())
    } else {
        (!case_sensitive).then(|| turkish_case_pattern(query)).flatten().unwrap_or_else(|| regex::escape(query))
    };
    let re = regex::RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .size_limit(2 << 20)
        .build()
        .map_err(|_| RpcError::invalid("invalid search pattern"))?;
    let glob_re = glob.map(|g| (glob_regex(g), g.contains('/')));
    if let Some((None, _)) = glob_re {
        return Err(RpcError::invalid("invalid glob"));
    }
    let deadline = Instant::now() + SEARCH_TIME;
    let mut matches: Vec<Value> = Vec::new();
    let mut scanned = 0usize;
    let mut truncated = false;
    walk_files(root, false, |path| {
        if Instant::now() > deadline {
            truncated = true;
            return false;
        }
        let rel = rel_of(root, path);
        if let Some((Some(g), slash)) = &glob_re {
            if !glob_ok(g, *slash, &rel) {
                return true;
            }
        }
        let Ok(md) = std::fs::metadata(path) else { return true };
        if md.len() > 1024 * 1024 {
            return true;
        }
        let Ok(bytes) = std::fs::read(path) else { return true };
        if bytes.iter().take(8192).any(|b| *b == 0) {
            return true;
        }
        // like rg: a file in another encoding is still searched (its odd bytes cannot match ASCII/UTF-8 text)
        let text = String::from_utf8_lossy(&bytes);
        scanned += 1;
        for (i, line) in text.lines().enumerate() {
            if let Some(m) = re.find(line) {
                if matches.len() >= limit {
                    truncated = true;
                    return false;
                }
                let col = line[..m.start()].chars().count() + 1;
                matches.push(json!({ "path": rel, "line": i + 1, "col": col, "text": trim_line(line) }));
            }
        }
        true
    });
    Ok(json!({ "matches": matches, "truncated": truncated, "engine": "walk", "files": scanned }))
}

// -------------------------------------------------------------------- git

struct GitOut {
    ok: bool,
    stdout: Vec<u8>,
}

async fn git(root: &Path, args: &[&str]) -> Option<GitOut> {
    let mut c = tokio::process::Command::new("git");
    c.arg("-C").arg(root).args(["-c", "core.quotepath=off", "-c", "core.fsmonitor=false"]).args(args);
    c.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C");
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    let out = tokio::time::timeout(GIT_TIME, c.output()).await.ok()?.ok()?;
    Some(GitOut { ok: out.status.success(), stdout: out.stdout })
}

fn text_of(o: &GitOut) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Prefix of `root` below the work-tree top (`""` at the top), None when `root` is not in a work tree.
async fn git_prefix(root: &Path) -> Option<String> {
    let o = git(root, &["rev-parse", "--show-prefix"]).await?;
    if !o.ok {
        return None;
    }
    let inside = git(root, &["rev-parse", "--is-inside-work-tree"]).await?;
    (inside.ok && text_of(&inside).trim() == "true").then(|| text_of(&o).trim().to_string())
}

async fn git_branch(root: &Path) -> Option<String> {
    if let Some(o) = git(root, &["symbolic-ref", "--short", "-q", "HEAD"]).await {
        let t = text_of(&o).trim().to_string();
        if o.ok && !t.is_empty() {
            return Some(t);
        }
    }
    let o = git(root, &["rev-parse", "--short", "HEAD"]).await?;
    let t = text_of(&o).trim().to_string();
    (o.ok && !t.is_empty()).then_some(t)
}

fn dominant(x: char, y: char) -> char {
    match (x, y) {
        ('?', _) => '?',
        ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D') => 'U',
        ('A', _) => 'A',
        ('R', _) | ('C', _) => 'R',
        ('D', _) | (_, 'D') => 'D',
        _ => 'M',
    }
}

fn space_if(c: char) -> String {
    match c {
        'C' => "R".into(),
        '!' => " ".into(),
        c => c.to_string(),
    }
}

async fn git_status_files(root: &Path) -> Option<(Option<String>, Vec<Value>)> {
    let prefix = git_prefix(root).await?;
    let branch = git_branch(root).await;
    // `all`: the files inside a new folder are listed one by one (`normal` folds them into a `dir/` row that cannot be
    // opened or reviewed). Ignored folders (node_modules, target) stay out either way; the list is capped.
    let o = git(root, &["status", "--porcelain=v1", "-z", "--untracked-files=all"]).await?;
    let raw = text_of(&o);
    let mut files = Vec::new();
    let mut parts = raw.split('\0');
    while let Some(entry) = parts.next() {
        if files.len() >= MAX_GIT_FILES {
            break;
        }
        let chars: Vec<char> = entry.chars().take(3).collect();
        if chars.len() < 3 {
            continue;
        }
        let (x, y) = (chars[0], chars[1]);
        let mut path = entry.chars().skip(3).collect::<String>();
        if x == 'R' || x == 'C' {
            parts.next(); // original name
        }
        let is_dir = path.ends_with('/');
        if is_dir {
            path.pop();
        }
        let Some(rel) = path.strip_prefix(prefix.as_str()) else { continue };
        let mut v = json!({
            "path": rel, "index": space_if(x), "worktree": space_if(y),
            "status": dominant(x, y).to_string(),
        });
        if is_dir {
            v["dir"] = json!(true);
        }
        files.push(v);
    }
    Some((branch, files))
}

async fn git_status_rpc(root: &Path) -> RpcResult {
    Ok(match git_status_files(root).await {
        Some((branch, files)) => json!({ "isGit": true, "branch": branch, "files": files }),
        None => json!({ "isGit": false, "branch": null, "files": [] }),
    })
}

/// Added/removed lines of a unified diff. Only lines inside a hunk count, so a removed line whose text starts with
/// "--" (or an added "++" line) is counted, while the `---`/`+++` file headers are not.
fn count_changes(diff: &str) -> (u32, u32) {
    let (mut add, mut del) = (0u32, 0u32);
    let mut in_hunk = false;
    for l in diff.lines() {
        if l.starts_with("@@") {
            in_hunk = true;
            continue;
        }
        if l.starts_with("diff ") {
            in_hunk = false;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if l.starts_with('+') {
            add += 1;
        } else if l.starts_with('-') {
            del += 1;
        }
    }
    (add, del)
}

fn cap(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut cut = max;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n... [diff truncated]\n");
    }
    s
}

fn new_file_diff(rel: &str, text: &str) -> String {
    let n = text.lines().count();
    let mut out = format!("diff --git a/{rel} b/{rel}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel}\n");
    if n > 0 {
        out.push_str(&format!("@@ -0,0 +1,{n} @@\n"));
        for l in text.lines() {
            out.push('+');
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

async fn git_diff_rpc(root: &Path, p: &Value) -> RpcResult {
    let rel = req_str(p, "path")?;
    let comps = components(&rel)?;
    let rel = comps.join("/");
    if rel.is_empty() {
        return Err(RpcError::invalid("path required"));
    }
    if git_prefix(root).await.is_none() {
        return Ok(json!({ "isGit": false, "path": rel, "diff": "", "base": null, "additions": 0, "deletions": 0 }));
    }
    let tracked = git(root, &["ls-files", "--error-unmatch", "--", &rel]).await.map(|o| o.ok).unwrap_or(false);
    let head_spec = format!("HEAD:./{rel}");
    let base = match git(root, &["show", &head_spec]).await {
        Some(o) if o.ok => String::from_utf8(o.stdout).ok(),
        _ => None,
    };
    let mut diff = String::new();
    if tracked || base.is_some() {
        if let Some(o) = git(root, &["diff", "HEAD", "--no-color", "--no-ext-diff", "--", &rel]).await {
            if o.ok {
                diff = text_of(&o);
            }
        }
        if diff.is_empty() && base.is_none() {
            // staged new file in a repository without commits
            if let Some(o) = git(root, &["diff", "--cached", "--no-color", "--no-ext-diff", "--", &rel]).await {
                diff = text_of(&o);
            }
        }
    } else if let Ok(real) = resolve_existing(root, &rel) {
        if std::fs::metadata(&real).map(|m| m.is_file() && m.len() <= MAX_TEXT).unwrap_or(false) {
            if let Ok(text) = std::fs::read_to_string(&real) {
                diff = new_file_diff(&rel, &text);
            }
        }
    }
    let (additions, deletions) = count_changes(&diff);
    Ok(json!({ "isGit": true, "path": rel, "diff": cap(diff, MAX_DIFF), "base": base, "additions": additions, "deletions": deletions }))
}

async fn git_log_rpc(root: &Path, p: &Value) -> RpcResult {
    let limit = p_u64(p, "limit").unwrap_or(30).clamp(1, 100).to_string();
    if git_prefix(root).await.is_none() {
        return Ok(json!({ "commits": [] }));
    }
    let mut args: Vec<String> = vec!["log".into(), "-n".into(), limit, "--pretty=format:%H%x1f%h%x1f%an%x1f%ct%x1f%s%x1e".into()];
    if let Some(path) = p_str(p, "path").filter(|s| !s.is_empty()) {
        args.push("--".into());
        args.push(components(path)?.join("/"));
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = git(root, &refs).await;
    let text = out.filter(|o| o.ok).map(|o| text_of(&o)).unwrap_or_default();
    let commits: Vec<Value> = text
        .split('\u{1e}')
        .filter_map(|rec| {
            let rec = rec.trim_matches(['\n', '\r']);
            let f: Vec<&str> = rec.split('\u{1f}').collect();
            (f.len() == 5).then(|| json!({ "hash": f[0], "short": f[1], "author": f[2], "dateMs": f[3].parse::<u64>().unwrap_or(0) * 1000, "subject": f[4] }))
        })
        .collect();
    Ok(json!({ "commits": commits }))
}

/// The old name (root-relative) of a file staged as the new name of a rename, if git pairs it as one.
async fn rename_source(root: &Path, rel: &str) -> Option<String> {
    let prefix = git_prefix(root).await?;
    let o = git(root, &["status", "--porcelain=v1", "-z", "--untracked-files=no"]).await?;
    let raw = text_of(&o);
    let full = format!("{prefix}{rel}");
    let mut parts = raw.split('\0');
    while let Some(entry) = parts.next() {
        let renamed = entry.starts_with('R') || entry.starts_with('C');
        let orig = if renamed { parts.next() } else { None };
        if entry.get(3..) == Some(full.as_str()) && entry.starts_with('R') {
            return orig.and_then(|o| o.strip_prefix(prefix.as_str())).map(str::to_string);
        }
    }
    None
}

async fn git_discard_rpc(ctx: &Arc<UiCtx>, sc: &Scope, p: &Value) -> RpcResult {
    if p_bool(p, "confirm") != Some(true) {
        return Err(RpcError::invalid("confirm required"));
    }
    let rel = req_str(p, "path")?;
    let comps = components(&rel)?;
    refuse_git(&comps)?;
    let rel = comps.join("/");
    if rel.is_empty() {
        return Err(RpcError::invalid("path required"));
    }
    if git_prefix(&sc.root).await.is_none() {
        return Err(RpcError::invalid("this folder is not a git repository"));
    }
    let tracked = git(&sc.root, &["ls-files", "--error-unmatch", "--", &rel]).await.map(|o| o.ok).unwrap_or(false);
    // A new file git does not know yet has no earlier version: "revert" means removing it (into the trash, undoable).
    let untracked = !tracked
        && git(&sc.root, &["status", "--porcelain", "--untracked-files=all", "--", &rel])
            .await
            .map(|o| text_of(&o).lines().any(|l| l.starts_with("??")))
            .unwrap_or(false);
    if !tracked && !untracked {
        return Err(RpcError::invalid("file is not tracked by git"));
    }
    // One discard at a time: two windows that revert together would meet at git's index lock, and one would be told that
    // git cannot restore the file.
    static DISCARDS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _discarding = DISCARDS.lock().await;
    // A staged file with no version in HEAD (`git add` of a new file, the new name of a `git mv`, any file of a
    // repository without commits) has nothing to go back to: reverting it removes it from the index and the disk, and a
    // rename gets its old name back. Decided before anything is touched.
    let in_head = tracked && git(&sc.root, &["cat-file", "-e", &format!("HEAD:./{rel}")]).await.map(|o| o.ok).unwrap_or(false);
    let staged_new = tracked && !in_head;
    let renamed_from = if staged_new { rename_source(&sc.root, &rel).await } else { None };
    let remove = untracked || staged_new;
    // 1. checkpoint (a failed one stops here), 2. keep what is on disk (undoable), 3. restore from HEAD / remove
    let checkpoint_id = take_checkpoint(ctx, sc, Some("before discard".into()))
        .await
        .map_err(|e| RpcError::invalid(format!("could not take a safety checkpoint: {}", e.message)))?
        .map(|c| c.id);
    let root = sc.root.clone();
    let trash = trash_dir(ctx);
    let rel2 = rel.clone();
    let trash_id = blocking(move || {
        let _w = write_lock();
        match resolve_entry(&root, &rel2) {
            Ok(src) => trash_put(&trash, &root, &src, !remove).map(Some),
            Err(_) => Ok(None), // already deleted on disk
        }
    })
    .await?;
    if staged_new {
        let unstaged = git(&sc.root, &["rm", "--cached", "--quiet", "--ignore-unmatch", "--", &rel]).await.map(|o| o.ok).unwrap_or(false);
        if !unstaged {
            return Err(RpcError::invalid("git could not unstage this file"));
        }
        if let Some(old) = &renamed_from {
            if !git(&sc.root, &["checkout", "HEAD", "--", old]).await.map(|o| o.ok).unwrap_or(false) {
                return Err(RpcError::invalid("git could not restore this file from HEAD"));
            }
            event(ctx, sc, old, "discard", json!({}));
        }
    }
    if remove {
        event(ctx, sc, &rel, "delete", json!({}));
        return Ok(json!({ "path": rel, "checkpointId": checkpoint_id, "trashId": trash_id, "deleted": true, "restored": renamed_from }));
    }
    let out = git(&sc.root, &["checkout", "HEAD", "--", &rel]).await;
    if !out.map(|o| o.ok).unwrap_or(false) {
        return Err(RpcError::invalid("git could not restore this file from HEAD"));
    }
    event(ctx, sc, &rel, "discard", json!({}));
    Ok(json!({ "path": rel, "checkpointId": checkpoint_id, "trashId": trash_id }))
}

// ------------------------------------------------------------ checkpoints

async fn take_checkpoint(ctx: &Arc<UiCtx>, sc: &Scope, label: Option<String>) -> Result<Option<Checkpoint>, RpcError> {
    let (Some(meta), Some(cpr)) = (&sc.session, &ctx.deps.extras.checkpointer) else { return Ok(None) };
    let Some(cwd) = &meta.cwd else { return Ok(None) };
    let msgs = ctx.deps.store.list_messages(&meta.id).await?;
    let message_id = msgs.last().map(|m| m.id.clone()).unwrap_or_default();
    let cp = cpr.snapshot(cwd, &meta.id, &message_id, Some(label.unwrap_or_else(|| "ide".into()))).await?;
    if let Some(c) = &cp {
        ctx.deps.store.add_checkpoint(c).await?;
    }
    Ok(cp)
}

fn cp_json(c: &Checkpoint, number: usize) -> Value {
    json!({ "id": c.id, "number": number, "label": c.label, "createdAt": c.created_at, "filesChanged": c.files_changed, "messageId": c.message_id })
}

async fn checkpoint_take_rpc(ctx: &Arc<UiCtx>, sc: &Scope, p: &Value) -> RpcResult {
    let available = sc.session.as_ref().map(|m| m.cwd.is_some()).unwrap_or(false) && ctx.deps.extras.checkpointer.is_some();
    if !available {
        return Ok(json!({ "available": false, "checkpoint": null }));
    }
    // the shared name rule; a label with nothing to see counts as none
    let label = p_str(p, "label").map(super::sessions::clean_label).filter(|l| !l.is_empty());
    let cp = take_checkpoint(ctx, sc, label).await?;
    let v = match &cp {
        Some(c) => {
            let n = ctx.deps.store.list_checkpoints(&c.session_id).await.map(|l| l.len()).unwrap_or(1);
            cp_json(c, n)
        }
        None => Value::Null,
    };
    Ok(json!({ "available": true, "checkpoint": v }))
}

async fn changes_rpc(ctx: &Arc<UiCtx>, sc: &Scope, p: &Value) -> RpcResult {
    let meta = sc.session.as_ref().ok_or_else(|| RpcError::invalid("sessionKey required"))?;
    let git_v = match git_status_files(&sc.root).await {
        Some((_, files)) => json!({ "isGit": true, "files": files }),
        None => json!({ "isGit": false, "files": [] }),
    };
    let reviewed = reviewed_map(ctx, &meta.id).await;
    let mut cps = ctx.deps.store.list_checkpoints(&meta.id).await?;
    cps.sort_by_key(|c| c.created_at);
    let list: Vec<Value> = cps.iter().enumerate().map(|(i, c)| cp_json(c, i + 1)).collect();
    let reason = if meta.cwd.is_none() {
        Some("no_project")
    } else if ctx.deps.extras.checkpointer.is_none() {
        Some("no_checkpointer")
    } else if !ctx.deps.engine.config().checkpoints_enabled {
        Some("disabled")
    } else {
        None
    };
    let mut out = json!({
        "available": reason.is_none() || reason == Some("disabled"), "reason": reason, "checkpoints": list,
        "sinceId": null, "files": [], "git": git_v, "reviewed": reviewed,
    });
    let since = match p_str(p, "sinceCheckpointId") {
        Some(id) => Some(cps.iter().find(|c| c.id == id).ok_or_else(|| RpcError::invalid("checkpoint not found"))?),
        None => cps.first(),
    };
    if let (Some(cp), Some(cpr), Some(cwd)) = (since, &ctx.deps.extras.checkpointer, &meta.cwd) {
        let diff = cpr.diff(cwd, cp).await?;
        let files: Vec<Value> = diff
            .files
            .iter()
            .filter(|f| !(f.path == ".git" || f.path.starts_with(".git/")))
            .map(|f| {
                let (a, d) = count_changes(&f.diff);
                let status = match f.status {
                    FileChangeStatus::Added => "added",
                    FileChangeStatus::Modified => "modified",
                    FileChangeStatus::Deleted => "deleted",
                };
                json!({ "path": f.path, "status": status, "diff": f.diff, "additions": a, "deletions": d })
            })
            .collect();
        out["sinceId"] = json!(cp.id);
        out["files"] = json!(files);
    }
    Ok(out)
}

fn reviewed_key(session_id: &str) -> String {
    format!("ide/reviewed/{session_id}")
}

/// Marks of a chat (`ide/reviewed/<session id>`), or of the project folder when the Code view has no chat
/// (`ide/reviewed/root/<sha256 of the folder>`).
fn reviewed_scope_key(sc: &Scope) -> String {
    match &sc.session {
        Some(meta) => reviewed_key(&meta.id),
        None => format!("ide/reviewed/root/{}", sha_hex(clean(&sc.root).as_bytes())),
    }
}

async fn reviewed_map_at(ctx: &Arc<UiCtx>, key: &str) -> Value {
    match ctx.deps.store.kv_get(key).await {
        Ok(Some(v)) if v.is_object() => v,
        _ => json!({}),
    }
}

async fn reviewed_map(ctx: &Arc<UiCtx>, session_id: &str) -> Value {
    reviewed_map_at(ctx, &reviewed_key(session_id)).await
}

async fn reviewed_get(ctx: &Arc<UiCtx>, sc: &Scope) -> RpcResult {
    Ok(json!({ "reviewed": reviewed_map_at(ctx, &reviewed_scope_key(sc)).await }))
}

const MAX_REVIEWED: usize = 20_000;

async fn reviewed_set(ctx: &Arc<UiCtx>, sc: &Scope, p: &Value) -> RpcResult {
    // Marks are a read-modify-write of one kv value: several quick clicks (each its own request, handled in parallel)
    // must not lose each other's mark.
    static WRITE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let key = reviewed_scope_key(sc);
    let path = components(&req_str(p, "path")?)?.join("/");
    if path.is_empty() {
        return Err(RpcError::invalid("path required"));
    }
    let hash = p_str(p, "hash");
    if hash.is_some_and(|h| h.len() > 128) {
        return Err(RpcError::invalid("hash is too long"));
    }
    let _w = WRITE.lock().await;
    let mut map = reviewed_map_at(ctx, &key).await;
    match hash {
        Some(h) => {
            if map.as_object().is_some_and(|o| o.len() >= MAX_REVIEWED && !o.contains_key(&path)) {
                return Err(RpcError::invalid("too many review marks in this chat"));
            }
            map[&path] = json!(h)
        }
        None => {
            if let Some(o) = map.as_object_mut() {
                o.remove(&path);
            }
        }
    }
    ctx.deps.store.kv_set(&key, &map).await?;
    Ok(json!({ "reviewed": map }))
}

// ----------------------------------------------------------------- root

async fn root_info(ctx: &Arc<UiCtx>, sc: &Scope) -> RpcResult {
    let status = git_prefix(&sc.root).await;
    let branch = if status.is_some() { git_branch(&sc.root).await } else { None };
    let name = sc.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| clean(&sc.root));
    let has_cp = sc.session.as_ref().map(|m| m.cwd.is_some()).unwrap_or(false) && ctx.deps.extras.checkpointer.is_some();
    Ok(json!({
        "root": clean(&sc.root), "name": name, "isGit": status.is_some(), "branch": branch,
        "sessionKey": sc.session_key, "projectId": sc.project_id, "hasCheckpoints": has_cp,
    }))
}

// ---------------------------------------------------------------- open in

struct OpenApp {
    id: &'static str,
    name: &'static str,
    cli: &'static str,
    mac_app: &'static str,
}

const OPEN_APPS: &[OpenApp] = &[
    OpenApp { id: "vscode", name: "Visual Studio Code", cli: "code", mac_app: "Visual Studio Code" },
    OpenApp { id: "cursor", name: "Cursor", cli: "cursor", mac_app: "Cursor" },
    OpenApp { id: "zed", name: "Zed", cli: "zed", mac_app: "Zed" },
    OpenApp { id: "windsurf", name: "Windsurf", cli: "windsurf", mac_app: "Windsurf" },
    OpenApp { id: "xcode", name: "Xcode", cli: "", mac_app: "Xcode" },
];

fn mac_app_installed(name: &str) -> bool {
    cfg!(target_os = "macos")
        && std::process::Command::new("open").args(["-Ra", name]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

fn app_available(a: &OpenApp) -> bool {
    if a.id == "xcode" {
        return cfg!(target_os = "macos") && mac_app_installed(a.mac_app);
    }
    (!a.cli.is_empty() && find_program(a.cli).is_some()) || mac_app_installed(a.mac_app)
}

fn open_in_list() -> RpcResult {
    let mut apps: Vec<Value> = OPEN_APPS
        .iter()
        .filter(|a| a.id != "xcode" || cfg!(target_os = "macos"))
        .map(|a| json!({ "id": a.id, "name": a.name, "available": app_available(a) }))
        .collect();
    let fm = if cfg!(target_os = "macos") {
        "Finder"
    } else if cfg!(windows) {
        "Explorer"
    } else {
        "File manager"
    };
    apps.push(json!({ "id": "file-manager", "name": fm, "available": true }));
    Ok(json!({ "apps": apps }))
}

fn open_command(app: &str, abs: &Path, is_dir: bool, line: Option<u64>) -> Result<(String, Vec<String>), RpcError> {
    let abs_s = clean(abs);
    let with_line = |sep_goto: bool| -> Vec<String> {
        match (line, is_dir) {
            (Some(l), false) if sep_goto => vec!["--goto".into(), format!("{abs_s}:{l}")],
            (Some(l), false) => vec![format!("{abs_s}:{l}")],
            _ => vec![abs_s.clone()],
        }
    };
    if app == "file-manager" {
        return Ok(if cfg!(target_os = "macos") {
            ("open".into(), if is_dir { vec![abs_s] } else { vec!["-R".into(), abs_s] })
        } else if cfg!(windows) {
            ("explorer".into(), if is_dir { vec![abs_s] } else { vec![format!("/select,{abs_s}")] })
        } else {
            let dir = if is_dir { abs.to_path_buf() } else { abs.parent().unwrap_or(abs).to_path_buf() };
            ("xdg-open".into(), vec![clean(&dir)])
        });
    }
    let a = OPEN_APPS.iter().find(|a| a.id == app).ok_or_else(|| RpcError::invalid("unknown app"))?;
    if !a.cli.is_empty() {
        if let Some(bin) = find_program(a.cli) {
            let goto = matches!(app, "vscode" | "cursor" | "windsurf");
            return Ok((bin.display().to_string(), with_line(goto)));
        }
    }
    if cfg!(target_os = "macos") && mac_app_installed(a.mac_app) {
        return Ok(("open".into(), vec!["-a".into(), a.mac_app.into(), abs_s]));
    }
    Err(RpcError::invalid(format!("{} is not installed", a.name)))
}

async fn open_in_rpc(sc: &Scope, p: &Value) -> RpcResult {
    let app = req_str(p, "app")?;
    let rel = p_str(p, "path").unwrap_or("").to_string();
    let line = p_u64(p, "line").filter(|l| *l > 0 && *l < 10_000_000);
    let root = sc.root.clone();
    blocking(move || {
        let abs = resolve_existing(&root, &rel)?;
        let (program, args) = open_command(&app, &abs, abs.is_dir(), line)?;
        if std::env::var_os("POLYMIND_IDE_OPEN_DRY_RUN").is_some() {
            return Ok(json!({ "ok": true, "dryRun": true, "program": program, "args": args }));
        }
        let mut cmd = std::process::Command::new(&program);
        cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().map_err(|e| RpcError::invalid(format!("could not start {app}: {e}")))?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(json!({ "ok": true }))
    })
    .await
}

// --------------------------------------------------------------- terminal

const MAX_TERMINALS: usize = 4;
const RING_MAX: usize = 256 * 1024;

#[derive(Default)]
struct Ring {
    buf: VecDeque<u8>,
    seq: u64,
}

struct Term {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    pid: Option<u32>,
    cwd: String,
    /// File name of the shell ("zsh", "bash", "pwsh"), so a reattached tab keeps its title.
    shell: String,
    /// Absolute project folder the terminal belongs to (the list answer carries it, so a reloaded page can reattach).
    root: String,
    alive: Arc<AtomicBool>,
    ring: Arc<Mutex<Ring>>,
    last_active: Mutex<Instant>,
    exited_at: Arc<Mutex<Option<Instant>>>,
    ctx: Weak<UiCtx>,
    orphan_since: Mutex<Option<Instant>>,
}

type Registry = Mutex<HashMap<String, Arc<Term>>>;

fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(Default::default)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn term_get(p: &Value) -> Result<Arc<Term>, RpcError> {
    let id = p_str(p, "terminalId").ok_or_else(|| RpcError::invalid("terminalId required"))?;
    lock(registry()).get(id).cloned().ok_or_else(|| RpcError::invalid("terminal not found"))
}

/// Environment for a terminal: the parent's, without anything that looks like a secret.
pub(crate) fn scrub_env(vars: impl Iterator<Item = (String, String)>) -> Vec<(String, String)> {
    const BAD: &[&str] = &["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL"];
    vars.filter(|(k, _)| {
        let u = k.to_uppercase();
        u == "SSH_AUTH_SOCK" || !(BAD.iter().any(|b| u.contains(b)) || u.starts_with("POLYMIND_") || u.starts_with("ANTHROPIC_") || u.starts_with("OPENAI_"))
    })
    .filter(|(k, _)| k != "TERM" && k != "COLORTERM")
    .collect()
}

fn pick_shell() -> (String, Vec<String>) {
    if let Some(s) = std::env::var_os("POLYMIND_IDE_SHELL").map(PathBuf::from).filter(|s| s.exists()) {
        return (s.display().to_string(), vec![]);
    }
    if cfg!(windows) {
        let sh = std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".into());
        return (sh, vec![]);
    }
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| Path::new(s).exists())
        .or_else(|| ["/bin/zsh", "/bin/bash", "/bin/sh"].iter().find(|s| Path::new(s).exists()).map(|s| s.to_string()))
        .unwrap_or_else(|| "/bin/sh".into());
    let name = Path::new(&shell).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let args = if matches!(name.as_str(), "zsh" | "bash" | "fish") { vec!["-l".to_string()] } else { vec![] };
    (shell, args)
}

/// A ZDOTDIR whose startup files hand over to the user's own. The only difference: while the user's `.zshrc` runs, a
/// silent `compdef` stand-in exists, so a `source <(tool completion zsh)` line placed before `compinit` does not print
/// "command not found: compdef" at the start of every terminal. A HISTFILE that the system zshrc derived from the
/// wrapper folder is pointed back at the user's own history file.
fn zsh_wrapper_dir() -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(format!("polymind-zdotdir-{}", std::env::var("USER").unwrap_or_default().replace(['/', '\\'], "_")));
    std::fs::create_dir_all(&dir).ok()?;
    let real = r#"${PM_REAL_ZDOTDIR:-$HOME}"#;
    let files: [(&str, String); 3] = [
        (".zshenv", format!("[[ -f \"{real}/.zshenv\" ]] && source \"{real}/.zshenv\"\n")),
        (".zprofile", format!("[[ -f \"{real}/.zprofile\" ]] && source \"{real}/.zprofile\"\n")),
        (
            ".zshrc",
            format!(
                "__pm_real=\"{real}\"\n[[ \"$HISTFILE\" == \"$ZDOTDIR/.zsh_history\" ]] && HISTFILE=\"$__pm_real/.zsh_history\"\nif [[ -n \"$PM_REAL_ZDOTDIR\" ]]; then ZDOTDIR=\"$PM_REAL_ZDOTDIR\"; else unset ZDOTDIR; fi\nunset PM_REAL_ZDOTDIR\n(( $+functions[compdef] )) || __pm_compdef() {{ :; }}\n(( $+functions[compdef] )) || functions[compdef]='__pm_compdef \"$@\"'\n[[ -f \"$__pm_real/.zshrc\" ]] && source \"$__pm_real/.zshrc\"\n[[ \"${{functions[compdef]}}\" == '__pm_compdef \"$@\"' ]] && unfunction compdef\nunfunction __pm_compdef 2>/dev/null\nunset __pm_real\n"
            ),
        ),
    ];
    for (name, body) in files {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).map(|c| c != body).unwrap_or(true) {
            std::fs::write(&path, body).ok()?;
        }
    }
    Some(dir)
}

/// The LANG a terminal gets when the server's own environment names no locale (none of LC_ALL, LC_CTYPE, LANG set).
fn default_utf8_locale(get: impl Fn(&str) -> Option<String>) -> Option<&'static str> {
    if cfg!(windows) || ["LC_ALL", "LC_CTYPE", "LANG"].iter().any(|k| get(k).is_some_and(|v| !v.trim().is_empty())) {
        return None;
    }
    Some(if cfg!(target_os = "macos") { "en_US.UTF-8" } else { "C.UTF-8" })
}

fn live_count() -> usize {
    lock(registry()).values().filter(|t| t.alive.load(Ordering::SeqCst)).count()
}

fn kill_term(t: &Term) {
    let _ = lock(&t.killer).kill();
}

fn ensure_reaper() {
    static H: Mutex<Option<tokio::task::JoinHandle<()>>> = Mutex::new(None);
    let mut h = lock(&H);
    if h.as_ref().map(|j| !j.is_finished()).unwrap_or(false) {
        return;
    }
    *h = Some(tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let terms: Vec<(String, Arc<Term>)> = lock(registry()).iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            if terms.is_empty() {
                continue;
            }
            let mut drop_ids: Vec<String> = Vec::new();
            for (id, t) in &terms {
                let orphan = t.ctx.upgrade().map(|c| c.conns.load(Ordering::SeqCst) == 0).unwrap_or(true);
                let mut since = lock(&t.orphan_since);
                if orphan {
                    since.get_or_insert_with(Instant::now);
                } else {
                    *since = None;
                }
                let orphaned = since.map(|s| s.elapsed() > Duration::from_secs(30)).unwrap_or(false);
                drop(since);
                if t.alive.load(Ordering::SeqCst) {
                    if orphaned || lock(&t.last_active).elapsed() > Duration::from_secs(12 * 3600) {
                        kill_term(t);
                    }
                } else if lock(&t.exited_at).map(|e| e.elapsed() > Duration::from_secs(60)).unwrap_or(true) || orphaned {
                    drop_ids.push(id.clone());
                }
            }
            if !drop_ids.is_empty() {
                let mut r = lock(registry());
                for id in drop_ids {
                    r.remove(&id);
                }
            }
        }
    }));
}

async fn term_open(ctx: &Arc<UiCtx>, sc: &Scope, p: &Value) -> RpcResult {
    let cols = p_u64(p, "cols").unwrap_or(100).clamp(10, 500) as u16;
    let rows = p_u64(p, "rows").unwrap_or(30).clamp(2, 300) as u16;
    let rel = p_str(p, "cwd").unwrap_or("").to_string();
    let root = sc.root.clone();
    let ctx2 = ctx.clone();
    let res = blocking(move || {
        // opens run on several blocking threads: without this, two at once could both pass the limit check
        static OPENING: Mutex<()> = Mutex::new(());
        let _opening = lock(&OPENING);
        if live_count() >= MAX_TERMINALS {
            return Err(RpcError::new("TERMINAL_LIMIT", "at most 4 terminals"));
        }
        let cwd = resolve_existing(&root, &rel)?;
        if !cwd.is_dir() {
            return Err(RpcError::invalid("cwd is not a folder"));
        }
        let (shell, args) = pick_shell();
        let pair = native_pty_system()
            .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
            .map_err(|e| RpcError::unavailable(format!("could not open a terminal: {e}")))?;
        let mut cmd = CommandBuilder::new(&shell);
        for a in &args {
            cmd.arg(a);
        }
        cmd.cwd(&cwd);
        cmd.env_clear();
        for (k, v) in scrub_env(std::env::vars()) {
            cmd.env(k, v);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        if let Some(lang) = default_utf8_locale(|k| std::env::var(k).ok()) {
            // an app started from the desktop often has no locale: the shell would then drop every non-ASCII key
            cmd.env("LANG", lang);
        }
        if Path::new(&shell).file_name().map(|n| n == "zsh").unwrap_or(false) && std::env::var_os("POLYMIND_IDE_SHELL").is_none() {
            if let Some(dir) = zsh_wrapper_dir() {
                let real = std::env::var("ZDOTDIR").ok().filter(|z| !z.is_empty());
                cmd.env("PM_REAL_ZDOTDIR", real.unwrap_or_default());
                cmd.env("ZDOTDIR", dir);
            }
        }
        let mut child = pair.slave.spawn_command(cmd).map_err(|e| RpcError::unavailable(format!("could not start the shell: {e}")))?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| RpcError::unavailable(e.to_string()))?;
        let writer = pair.master.take_writer().map_err(|e| RpcError::unavailable(e.to_string()))?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let alive = Arc::new(AtomicBool::new(true));
        let ring = Arc::new(Mutex::new(Ring::default()));
        let exited_at = Arc::new(Mutex::new(None));
        let pid = child.process_id();
        let term = Arc::new(Term {
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(child.clone_killer()),
            pid,
            cwd: rel_of(&root, &cwd),
            shell: Path::new(&shell).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "shell".into()),
            root: clean(&root),
            alive: alive.clone(),
            ring: ring.clone(),
            last_active: Mutex::new(Instant::now()),
            exited_at: exited_at.clone(),
            ctx: Arc::downgrade(&ctx2),
            orphan_since: Mutex::new(None),
        });
        lock(registry()).insert(id.clone(), term);
        let tid = id.clone();
        let ctx3 = ctx2.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let seq = {
                            let mut r = lock(&ring);
                            r.seq += 1;
                            r.buf.extend(&buf[..n]);
                            let over = r.buf.len().saturating_sub(RING_MAX);
                            if over > 0 {
                                r.buf.drain(..over);
                            }
                            r.seq
                        };
                        ctx3.emit_event("polymind.ide.terminal.data", json!({ "terminalId": tid, "seq": seq, "data": b64(&buf[..n]) }));
                    }
                }
            }
            let code = child.wait().ok().map(|s| s.exit_code());
            alive.store(false, Ordering::SeqCst);
            *lock(&exited_at) = Some(Instant::now());
            ctx3.emit_event("polymind.ide.terminal.exit", json!({ "terminalId": tid, "code": code }));
        });
        Ok(json!({ "terminalId": id, "shell": shell, "cwd": rel_of(&root, &cwd), "pid": pid }))
    })
    .await?;
    ensure_reaper();
    Ok(res)
}

async fn term_write(p: &Value) -> RpcResult {
    let t = term_get(p)?;
    let bytes: Vec<u8> = if let Some(b) = p_str(p, "dataBase64") {
        base64::engine::general_purpose::STANDARD.decode(b).map_err(|_| RpcError::invalid("dataBase64 is not valid base64"))?
    } else {
        // not p_str: it trims, and a lone "\r" is a valid input
        p.get("data").and_then(Value::as_str).ok_or_else(|| RpcError::invalid("data required"))?.as_bytes().to_vec()
    };
    if bytes.len() > 1024 * 1024 {
        return Err(RpcError::invalid("input too large"));
    }
    if !t.alive.load(Ordering::SeqCst) {
        return Err(RpcError::invalid("terminal has exited"));
    }
    blocking(move || {
        *lock(&t.last_active) = Instant::now();
        let mut w = lock(&t.writer);
        w.write_all(&bytes).and_then(|_| w.flush()).map_err(|e| RpcError::invalid(format!("could not write to the terminal: {e}")))?;
        Ok(json!({ "ok": true }))
    })
    .await
}

fn term_resize(p: &Value) -> RpcResult {
    let t = term_get(p)?;
    let cols = p_u64(p, "cols").unwrap_or(100).clamp(2, 1000) as u16;
    let rows = p_u64(p, "rows").unwrap_or(30).clamp(2, 1000) as u16;
    lock(&t.master).resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }).map_err(|e| RpcError::invalid(format!("could not resize: {e}")))?;
    Ok(json!({ "ok": true }))
}

fn term_close(p: &Value) -> RpcResult {
    let id = p_str(p, "terminalId").ok_or_else(|| RpcError::invalid("terminalId required"))?;
    let t = lock(registry()).remove(id).ok_or_else(|| RpcError::invalid("terminal not found"))?;
    kill_term(&t);
    Ok(json!({ "ok": true }))
}

fn term_list() -> Value {
    let r = lock(registry());
    let mut v: Vec<Value> = r.iter().map(|(id, t)| json!({ "terminalId": id, "cwd": t.cwd, "shell": t.shell, "root": t.root, "pid": t.pid, "alive": t.alive.load(Ordering::SeqCst) })).collect();
    v.sort_by_key(|x| x["terminalId"].as_str().unwrap_or("").to_string());
    json!({ "terminals": v })
}

fn term_replay(p: &Value) -> RpcResult {
    let t = term_get(p)?;
    let r = lock(&t.ring);
    let bytes: Vec<u8> = r.buf.iter().copied().collect();
    Ok(json!({ "data": b64(&bytes), "seq": r.seq, "alive": t.alive.load(Ordering::SeqCst) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_is_scrubbed() {
        let vars = vec![
            ("PATH", "/bin"),
            ("HOME", "/h"),
            ("OPENAI_API_KEY", "x"),
            ("GITHUB_TOKEN", "x"),
            ("POLYMIND_SECRET_FILE", "x"),
            ("ANTHROPIC_BASE_URL", "x"),
            ("MY_PASSWORD", "x"),
            ("SSH_AUTH_SOCK", "/s"),
            ("XDG_DATA_HOME", "/d"),
        ];
        let out: Vec<String> = scrub_env(vars.into_iter().map(|(a, b)| (a.to_string(), b.to_string()))).into_iter().map(|(k, _)| k).collect();
        assert_eq!(out, ["PATH", "HOME", "SSH_AUTH_SOCK", "XDG_DATA_HOME"]);
    }

    #[test]
    fn zsh_wrapper_silences_early_compdef() {
        if !Path::new("/bin/zsh").exists() {
            return;
        }
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(".zshrc"), "compdef _x y\nexport PM_RC_RAN=1\n").unwrap();
        let dir = zsh_wrapper_dir().unwrap();
        let out = std::process::Command::new("/bin/zsh")
            .args(["-i", "-c", "print -r -- rc=$PM_RC_RAN"])
            .env_clear()
            .env("HOME", home.path())
            .env("ZDOTDIR", &dir)
            .env("PM_REAL_ZDOTDIR", "")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!err.contains("compdef"), "{err}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("rc=1"), "the user's .zshrc must still run");
    }

    #[test]
    fn a_terminal_gets_a_utf8_locale_only_when_none_is_set() {
        let none = |_: &str| None;
        assert_eq!(default_utf8_locale(none).is_some(), !cfg!(windows));
        assert_eq!(default_utf8_locale(|k| (k == "LANG").then(|| "tr_TR.UTF-8".to_string())), None);
        assert_eq!(default_utf8_locale(|k| (k == "LC_ALL").then(|| "C.UTF-8".to_string())), None);
        assert_eq!(default_utf8_locale(|_| Some("  ".to_string())).is_some(), !cfg!(windows));
    }

    #[test]
    fn backslash_and_colon_are_name_characters_outside_windows() {
        let c = components("back\\slash.txt").unwrap();
        let t = components("time 10:30.txt");
        if cfg!(windows) {
            assert_eq!(c, ["back", "slash.txt"]);
            assert!(t.is_err());
        } else {
            assert_eq!(c, ["back\\slash.txt"]);
            assert_eq!(t.unwrap(), ["time 10:30.txt"]);
        }
        assert!(components("a/../b").is_err());
        assert!(components("C:/x").is_err(), "a Windows drive is refused everywhere");
    }

    #[test]
    fn zsh_history_goes_to_the_users_own_file() {
        if !Path::new("/bin/zsh").exists() {
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let dir = zsh_wrapper_dir().unwrap();
        // what macOS /etc/zshrc does: HISTFILE=${ZDOTDIR:-$HOME}/.zsh_history (here set before the wrapper rc runs)
        let out = std::process::Command::new("/bin/zsh")
            .args(["-i", "-c", "print -r -- hist=$HISTFILE"])
            .env_clear()
            .env("HOME", home.path())
            .env("ZDOTDIR", &dir)
            .env("HISTFILE", dir.join(".zsh_history"))
            .env("PM_REAL_ZDOTDIR", "")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains(&format!("hist={}/.zsh_history", home.path().display())), "{text}");
    }

    #[test]
    fn globs_match() {
        let g = |p: &str, s: &str| glob_regex(p).unwrap().is_match(s);
        assert!(g("*.rs", "a.rs") && !g("*.rs", "a/b.rs"));
        assert!(g("src/**/*.ts", "src/a/b/c.ts") && g("src/**/*.ts", "src/c.ts"));
        assert!(g("**/*.md", "README.md") && g("a?c", "abc"));
    }

    #[test]
    fn new_paths_are_validated() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        assert!(resolve_new(&root, "../x").is_err());
        assert!(resolve_new(&root, ".git/config").is_err());
        let p = resolve_new(&root, "a/b/c.txt").unwrap();
        assert_eq!(p, root.join("a/b/c.txt"));
        assert!(!root.join("a").exists(), "resolving creates nothing");
        with_parents(&p, || Ok(())).unwrap();
        assert!(root.join("a/b").is_dir());
        // a failed write takes the folders it made away again, and only those
        let p = resolve_new(&root, "a/new1/new2/x").unwrap();
        assert!(with_parents(&p, || Err::<(), _>(outside())).is_err());
        assert!(!root.join("a/new1").exists() && root.join("a/b").is_dir());
        // the second folder cannot be made (the name is too long): the first one goes too
        let p = resolve_new(&root, &format!("a/new1/{}/x", "y".repeat(300))).unwrap();
        assert!(with_parents(&p, || Ok(())).is_err());
        assert!(!root.join("a/new1").exists());
    }

    #[test]
    fn new_names_hold_no_hidden_characters_but_old_ones_can_be_changed() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for bad in ["nl\nname.txt", "ctl\u{1}\u{1b}[31m.txt", "bidi\u{202E}txt.exe", "zw\u{200B}.txt", "new\u{202E}dir/a.txt"] {
            let e = resolve_new(&root, bad).unwrap_err();
            assert_eq!(e.details.unwrap()["code"], HIDDEN_CHARS_CODE, "{bad:?}");
        }
        assert!(resolve_new(&root, "\u{131}\u{15f}\u{131}k \u{1F680}.txt").is_ok());
        let old = "old\u{202E}name.txt";
        std::fs::write(root.join(old), "x").unwrap();
        assert!(resolve_new(&root, old).is_ok());
    }

    #[test]
    fn search_pairs_the_turkish_letters() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("tr.txt"), "\u{130}stanbul \u{131}\u{15f}\u{131}k ISPARTA file.rs\n").unwrap();
        let col = |q: &str, case: bool| search_walk(&root, q, None, false, case, 10).unwrap()["matches"][0]["col"].as_u64();
        assert_eq!(col("istanbul", false), Some(1));
        assert_eq!(col("\u{130}STANBUL", false), Some(1));
        assert_eq!(col("I\u{15e}IK", false), Some(10));
        assert_eq!(col("\u{131}sparta", false), Some(15));
        assert_eq!(col("FILE.RS", false), Some(23));
        assert_eq!(col("filexrs", false), None, "the query is still plain text");
        assert_eq!(col("istanbul", true), None, "a case-sensitive search does not fold");
        assert_eq!(turkish_case_pattern("a.b"), None);
    }

    #[test]
    fn a_search_pattern_pairs_the_turkish_letters_too() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("tr.txt"), "\u{130}stanbul \u{131}\u{15f}\u{131}k ISPARTA file.rs\n").unwrap();
        let col = |q: &str, case: bool| search_walk(&root, q, None, true, case, 10).unwrap()["matches"][0]["col"].as_u64();
        assert_eq!(col("istan.*l", false), Some(1));
        assert_eq!(col("^i\\w+", false), Some(1));
        assert_eq!(col("I\u{15e}[I]K", false), Some(10));
        assert_eq!(col("(?P<city>\u{131}sparta|izmir)", false), Some(15));
        assert_eq!(col("[^a-hj-z ]stan", false), Some(1));
        assert_eq!(col("istan.*l", true), None, "a case-sensitive search does not fold");
        // what is no literal letter stays as typed
        for same in [r"\p{Lu}\x{49}", r"\pI", "[a-i]", "[[:digit:]]", "(?-i)istanbul", "(?x) i b", "a.b", "i(", "[i"] {
            assert_eq!(turkish_case_regex(same), None, "{same}");
        }
        assert!(search_walk(&root, "i(", None, true, false, 10).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_copied_across_disks_keeps_its_links() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub/a.txt"), "a").unwrap();
        std::os::unix::fs::symlink("sub/a.txt", src.join("in")).unwrap();
        std::os::unix::fs::symlink("/nowhere/at/all", src.join("dangling")).unwrap();
        let dst = dir.path().join("dst");
        copy_recursive(&src, &dst).unwrap();
        assert_eq!(std::fs::read_link(dst.join("in")).unwrap(), Path::new("sub/a.txt"));
        assert_eq!(std::fs::read_link(dst.join("dangling")).unwrap(), Path::new("/nowhere/at/all"));
        assert_eq!(std::fs::read_to_string(dst.join("sub/a.txt")).unwrap(), "a");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_into_dot_git_is_not_a_way_to_change_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        std::fs::write(root.join(".git/config"), "[core]\n").unwrap();
        std::os::unix::fs::symlink(root.join(".git"), root.join("g")).unwrap();
        std::os::unix::fs::symlink(root.join(".git/config"), root.join("cfg")).unwrap();
        let cfg_hash = sha_hex(b"[core]\n");
        assert!(resolve_new(&root, "g/hooks/pre-commit").is_err());
        assert!(resolve_entry(&root, "g/config").is_err());
        assert!(do_write(&root, "cfg", "x", Some(&cfg_hash), false).is_err());
        assert!(do_write(&root, "g/new", "x", None, true).is_err());
        assert_eq!(std::fs::read_to_string(root.join(".git/config")).unwrap(), "[core]\n");
        assert!(!root.join(".git/hooks/pre-commit").exists() && !root.join(".git/new").exists());
        // the link itself is a plain entry of the project and may be removed
        assert!(resolve_entry(&root, "cfg").is_ok());
    }

    #[test]
    fn trash_keeps_the_item_only_with_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let trash = tempfile::tempdir().unwrap();
        std::fs::write(root.join("f.txt"), "x").unwrap();
        let id = trash_put(trash.path(), &root, &root.join("f.txt"), false).unwrap();
        assert!(!root.join("f.txt").exists());
        let list = trash_list(trash.path(), &root).unwrap();
        assert_eq!(list["items"][0]["trashId"], id.as_str());
        assert_eq!(list["items"][0]["path"], "f.txt");
        // a source that cannot be moved leaves no half entry behind
        assert!(trash_put(trash.path(), &root, &root.join("missing.txt"), false).is_err());
        assert_eq!(std::fs::read_dir(trash.path()).unwrap().count(), 1);
    }

    #[test]
    fn rg_lines_with_colons_in_the_name_parse() {
        assert_eq!(parse_rg_line("./a:1:b.txt\x0012:5:x = a:b"), Some(("./a:1:b.txt", 12, 5, "x = a:b")));
        assert_eq!(parse_rg_line("./f\x001:1:"), Some(("./f", 1, 1, "")));
        assert_eq!(parse_rg_line("./f:1:1:no nul"), None);
        assert_eq!(parse_rg_line("./f\x00x:1:t"), None);
    }

    #[test]
    fn the_walker_searches_files_in_other_encodings_and_names_with_colons() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("latin.txt"), b"caf\xe9 hello\nhello again\n").unwrap();
        let v = search_walk(&root, "hello", None, false, false, 100).unwrap();
        assert_eq!(v["matches"].as_array().unwrap().len(), 2, "{v}");
        assert_eq!(v["matches"][0]["col"], 6);
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_file_is_not_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let f = root.join("ro.txt");
        std::fs::write(&f, "a").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o444)).unwrap();
        let e = do_write(&root, "ro.txt", "b", Some(&sha_hex(b"a")), false).err().expect("read-only must be refused");
        assert!(e.message.contains("read-only"), "{}", e.message);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "a");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(do_write(&root, "ro.txt", "b", Some(&sha_hex(b"a")), false).is_ok());
    }

    #[test]
    fn diff_counts_ignore_headers_but_not_dash_lines() {
        let d = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n keep\n---- old\n+++ new\n-gone\n+added\n";
        assert_eq!(count_changes(d), (2, 2));
        assert_eq!(count_changes(&new_file_diff("n.txt", "a\n--b\n")), (2, 0));
    }
}
