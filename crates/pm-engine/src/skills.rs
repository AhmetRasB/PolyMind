//! Agent Skills (SKILL.md) and Claude-Code / Cowork style plugins.
//!
//! * [`parse_skill_md`] reads the Agent Skills frontmatter (flat keys, quoted values, folded `>` and literal `|`
//!   block scalars, inline and dash lists).
//! * [`discover`] finds skills in the project (`.polymind|.claude|.agents/skills`), the user directory
//!   (`~/.polymind|.claude|.agents/skills`), installed plugins (`~/.polymind/plugins/*`) and the bundled `skills/`
//!   folder (only its direct `SKILL.md` children are always on; collections inside it are an opt-in catalog).
//! * Progressive disclosure: only name + description go into the system prompt; `load_skill` returns the body and
//!   [`read_resource`] serves bundled files on demand.
//! * Plugins: [`read_plugin`], [`install_plugin_dir`], [`parse_marketplace`]. Nothing here ever executes a file of
//!   a plugin; hooks are reported as ignored, `.mcp.json` is only exposed as text for the caller to confirm.
//!
//! All functions are blocking; call them through `spawn_blocking`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use pm_types::{PmError, PmResult};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const SKILL_FILE: &str = "SKILL.md";
const MAX_SKILL_FILE: u64 = 400_000;
const MAX_SCAN_DEPTH: usize = 4;
const MAX_COPY_FILES: usize = 20_000;
const MAX_COPY_BYTES: u64 = 120 * 1024 * 1024;
const PLUGIN_META: &str = ".polymind-plugin.json";

// ------------------------------------------------------------------ frontmatter

/// Frontmatter of a SKILL.md / command file. Values of nested maps are kept as their raw text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frontmatter {
    pub map: HashMap<String, String>,
}

impl Frontmatter {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.map.get(k).map(String::as_str).filter(|v| !v.is_empty())
    }
    pub fn flag(&self, k: &str) -> Option<bool> {
        match self.map.get(k)?.trim().to_lowercase().as_str() {
            "true" | "yes" | "on" => Some(true),
            "false" | "no" | "off" => Some(false),
            _ => None,
        }
    }
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    let b = v.as_bytes();
    if b.len() >= 2 && ((b[0] == b'"' && b[b.len() - 1] == b'"') || (b[0] == b'\'' && b[b.len() - 1] == b'\'')) {
        let inner = &v[1..v.len() - 1];
        if b[0] == b'"' {
            return inner.replace("\\\"", "\"").replace("\\n", "\n").replace("\\\\", "\\");
        }
        return inner.replace("''", "'");
    }
    // strip a trailing ` # comment` on plain scalars
    match v.find(" #") {
        Some(i) => v[..i].trim_end().to_string(),
        None => v.to_string(),
    }
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches([' ', '\t']).len()
}

/// Splits `---` frontmatter from the body. Never fails: text without frontmatter yields an empty map.
pub fn parse_skill_md(text: &str) -> (Frontmatter, String) {
    let s = text.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = s.lines().collect();
    if lines.first().map(|l| l.trim_end()) != Some("---") {
        return (Frontmatter::default(), s.to_string());
    }
    let Some(end) = lines.iter().skip(1).position(|l| l.trim_end() == "---" || l.trim_end() == "...").map(|i| i + 1) else {
        return (Frontmatter::default(), s.to_string());
    };
    let fm = &lines[1..end];
    let mut map = HashMap::new();
    let mut i = 0;
    while i < fm.len() {
        let line = fm[i];
        i += 1;
        if line.trim().is_empty() || line.trim_start().starts_with('#') || indent_of(line) > 0 {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else { continue };
        let key = k.trim().to_lowercase();
        let v = v.trim();
        // gather the indented continuation lines
        let mut cont: Vec<&str> = Vec::new();
        while i < fm.len() && (fm[i].trim().is_empty() || indent_of(fm[i]) > 0 || fm[i].trim_start().starts_with("- ")) {
            cont.push(fm[i]);
            i += 1;
        }
        while cont.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
            cont.pop();
        }
        let value = if v.starts_with('>') || v.starts_with('|') {
            let folded = v.starts_with('>');
            let base = cont.iter().find(|l| !l.trim().is_empty()).map(|l| indent_of(l)).unwrap_or(0);
            // strip at most `base` columns of (ASCII) indentation: slicing at `base` bytes could land inside a
            // multi-byte character of a less indented line and panic
            let rows: Vec<String> = cont.iter().map(|l| l[indent_of(l).min(base)..].trim_end().to_string()).collect();
            let mut out = String::new();
            if folded {
                let mut prev_blank = true;
                for r in &rows {
                    if r.trim().is_empty() {
                        out.push('\n');
                        prev_blank = true;
                    } else {
                        if !prev_blank {
                            out.push(' ');
                        }
                        out.push_str(r.trim());
                        prev_blank = false;
                    }
                }
            } else {
                out = rows.join("\n");
            }
            out.trim().to_string()
        } else if v.is_empty() && !cont.is_empty() {
            if cont.iter().all(|l| l.trim().is_empty() || l.trim_start().starts_with("- ")) {
                cont.iter().filter_map(|l| l.trim_start().strip_prefix("- ")).map(unquote).collect::<Vec<_>>().join(", ")
            } else {
                cont.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("; ")
            }
        } else if v.starts_with('[') && v.ends_with(']') {
            v[1..v.len() - 1].split(',').map(unquote).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ")
        } else if (v.starts_with('"') && !v[1..].contains('"')) || (v.starts_with('\'') && !v[1..].contains('\'')) {
            // multi-line quoted scalar
            let mut all = vec![v.to_string()];
            all.extend(cont.iter().map(|l| l.trim().to_string()));
            unquote(&all.join(" "))
        } else {
            unquote(v)
        };
        map.insert(key, value);
    }
    (Frontmatter { map }, lines[end + 1..].join("\n"))
}

fn clip_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
    t.push('…');
    t
}

fn first_text_line(body: &str) -> Option<String> {
    body.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("```")).map(String::from)
}

// ------------------------------------------------------------------ state + roots

static BUNDLED: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

fn bundled_cell() -> &'static RwLock<Option<PathBuf>> {
    BUNDLED.get_or_init(|| RwLock::new(None))
}

/// Tell the engine where the bundled `skills/` folder lives (the desktop shell calls this with its resource dir).
pub fn set_bundled_dir(dir: Option<PathBuf>) {
    *bundled_cell().write().unwrap_or_else(|e| e.into_inner()) = dir;
}

/// The bundled `skills/` folder: explicit setting, `POLYMIND_SKILLS_DIR`, next to the executable, then the source
/// checkout (development builds).
pub fn bundled_dir() -> Option<PathBuf> {
    if let Some(p) = bundled_cell().read().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(p).filter(|p| p.is_dir());
    }
    if let Some(p) = std::env::var_os("POLYMIND_SKILLS_DIR").map(PathBuf::from) {
        if p.is_dir() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent().map(Path::to_path_buf);
        for _ in 0..3 {
            let Some(d) = cur else { break };
            let c = d.join("skills");
            if c.join("README.md").is_file() || c.join("knowledge-work-plugins").is_dir() {
                return Some(c);
            }
            cur = d.parent().map(Path::to_path_buf);
        }
    }
    let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("skills");
    dev.is_dir().then_some(dev)
}

#[derive(Debug, Clone, Default)]
pub struct Roots {
    pub cwd: Option<PathBuf>,
    pub home: Option<PathBuf>,
    pub bundled: Option<PathBuf>,
}

impl Roots {
    pub fn new(cwd: Option<&Path>, home: Option<&Path>) -> Self {
        Self { cwd: cwd.map(Path::to_path_buf), home: home.map(Path::to_path_buf), bundled: bundled_dir() }
    }
    pub fn user_skills_dir(&self) -> Option<PathBuf> {
        self.home.as_ref().map(|h| h.join(".polymind").join("skills"))
    }
    pub fn plugins_dir(&self) -> Option<PathBuf> {
        self.home.as_ref().map(|h| h.join(".polymind").join("plugins"))
    }
    pub fn state_file(&self) -> Option<PathBuf> {
        self.home.as_ref().map(|h| h.join(".polymind").join("skills-state.json"))
    }
}

/// What the user switched off. Everything is on unless listed here.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkillsState {
    #[serde(default)]
    pub disabled_skills: BTreeSet<String>,
    #[serde(default)]
    pub disabled_plugins: BTreeSet<String>,
}

pub fn load_state(roots: &Roots) -> SkillsState {
    roots
        .state_file()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

pub fn save_state(roots: &Roots, st: &SkillsState) -> PmResult<()> {
    let p = roots.state_file().ok_or_else(|| PmError::Invalid("no home directory".into()))?;
    if let Some(d) = p.parent() {
        fs::create_dir_all(d)?;
    }
    // own temp name per write: two saves at once must not rename each other's file away (the fallback below
    // would then delete the state file and every switched-off skill would come back on)
    let tmp = p.with_extension(format!("json.{}.tmp", unique_suffix()));
    fs::write(&tmp, serde_json::to_vec_pretty(st)?)?;
    let r = fs::rename(&tmp, &p).or_else(|e| {
        if !tmp.exists() {
            return Err(e);
        }
        let _ = fs::remove_file(&p);
        fs::rename(&tmp, &p)
    });
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r?;
    Ok(())
}

/// Unique within this machine: process id + a per-process counter + clock nanos.
fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    format!("{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

/// Held while an install swaps its staging folder in and reads the result back.
static SWAP: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Puts the finished `staging` folder in place of `target`. The previous `target` is moved aside first and only
/// deleted once the new one is in place; if the swap fails it is put back, so a failed reinstall never loses the
/// installed copy.
fn replace_dir(staging: &Path, target: &Path) -> PmResult<()> {
    // two installs of the same name in this process swap one after the other (the last one wins)
    static SWAP: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _swap = SWAP.lock().unwrap_or_else(|e| e.into_inner());
    let backup = target.with_file_name(format!(".old-{}", unique_suffix()));
    let had_old = target.exists();
    if had_old {
        if let Err(e) = fs::rename(target, &backup) {
            let _ = fs::remove_dir_all(staging);
            return Err(PmError::Io(e));
        }
    }
    if let Err(e) = fs::rename(staging, target) {
        let _ = fs::remove_dir_all(staging);
        if had_old {
            let _ = fs::rename(&backup, target);
        }
        return Err(PmError::Io(e));
    }
    if had_old {
        let _ = fs::remove_dir_all(&backup);
    }
    Ok(())
}

// ------------------------------------------------------------------ skills

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SkillSource {
    Project,
    User,
    /// `.claude/skills` / `.agents/skills` (compatibility directories).
    Compat,
    Plugin,
    Bundled,
}

impl SkillSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::User => "user",
            Self::Compat => "compat",
            Self::Plugin => "plugin",
            Self::Bundled => "bundled",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SkillRecord {
    /// Unique, also what `load_skill` and `/name` use (`plugin:name` when the plain name was taken).
    pub key: String,
    /// Name from the frontmatter (or the folder name).
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
    pub file: PathBuf,
    pub source: SkillSource,
    pub plugin: Option<String>,
    /// `false` when the user switched it (or its plugin) off.
    pub enabled: bool,
    /// Hidden from the system prompt (`disable-model-invocation: true`); still usable as a slash command.
    pub model_hidden: bool,
    /// Can be called as `/name` (`user-invocable`, default true).
    pub user_invocable: bool,
    pub license: Option<String>,
    pub compatibility: Option<String>,
    pub argument_hint: Option<String>,
    pub allowed_tools: Option<String>,
    pub homepage: Option<String>,
    pub size_bytes: u64,
}

fn read_small(p: &Path) -> Option<String> {
    let md = fs::metadata(p).ok()?;
    if md.len() > MAX_SKILL_FILE {
        return None;
    }
    fs::read_to_string(p).ok()
}

/// Reads one skill folder. `None` when there is no readable SKILL.md.
pub fn read_skill_dir(dir: &Path, source: SkillSource, plugin: Option<&str>) -> Option<SkillRecord> {
    let file = dir.join(SKILL_FILE);
    let text = read_small(&file)?;
    let (fm, body) = parse_skill_md(&text);
    let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("skill").to_string();
    let name = fm.get("name").map(|n| n.trim().to_string()).filter(|n| !n.is_empty() && !n.contains(char::is_whitespace)).unwrap_or(dir_name);
    let description = fm.get("description").map(|d| d.split_whitespace().collect::<Vec<_>>().join(" ")).or_else(|| first_text_line(&body)).unwrap_or_default();
    Some(SkillRecord {
        key: name.clone(),
        name,
        description,
        dir: dir.to_path_buf(),
        file,
        source,
        plugin: plugin.map(String::from),
        enabled: true,
        model_hidden: fm.flag("disable-model-invocation").unwrap_or(false),
        user_invocable: fm.flag("user-invocable").unwrap_or(true),
        license: fm.get("license").map(String::from),
        compatibility: fm.get("compatibility").map(String::from),
        argument_hint: fm.get("argument-hint").map(String::from),
        allowed_tools: fm.get("allowed-tools").map(String::from),
        homepage: fm.get("homepage").map(String::from),
        size_bytes: text.len() as u64,
    })
}

/// Finds skill folders below `root` (a folder with a SKILL.md is a skill and is not searched further).
pub fn scan_skill_dirs(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        let mut kids: Vec<PathBuf> = rd.filter_map(|e| e.ok()).filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).map(|e| e.path()).collect();
        kids.sort();
        for k in kids {
            let n = k.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if n.starts_with('.') || n == "node_modules" {
                continue;
            }
            if k.join(SKILL_FILE).is_file() {
                out.push(k);
            } else if depth < MAX_SCAN_DEPTH {
                walk(&k, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    if root.join(SKILL_FILE).is_file() {
        out.push(root.to_path_buf());
    } else {
        walk(root, 1, &mut out);
    }
    out
}

fn push_unique(list: &mut Vec<SkillRecord>, seen: &mut HashSet<String>, mut r: SkillRecord) {
    let lname = r.name.to_lowercase();
    if seen.insert(lname) {
        list.push(r);
        return;
    }
    if let Some(p) = r.plugin.clone() {
        let qualified = format!("{p}:{}", r.name);
        if seen.insert(qualified.to_lowercase()) {
            r.key = qualified;
            list.push(r);
        }
    }
}

/// Every installed plugin directory (enabled or not), sorted by name.
pub fn installed_plugin_dirs(roots: &Roots) -> Vec<PathBuf> {
    let Some(d) = roots.plugins_dir() else { return vec![] };
    let Ok(rd) = fs::read_dir(d) else { return vec![] };
    let mut v: Vec<PathBuf> = rd.filter_map(|e| e.ok()).filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).map(|e| e.path()).collect();
    v.retain(|p| !p.file_name().and_then(|n| n.to_str()).map(|n| n.starts_with('.')).unwrap_or(true));
    v.sort();
    v
}

/// All skills, including switched-off ones (`enabled == false`). Order = precedence.
pub fn discover(roots: &Roots) -> Vec<SkillRecord> {
    let state = load_state(roots);
    let mut out: Vec<SkillRecord> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let add_root = |root: PathBuf, source: SkillSource, out: &mut Vec<SkillRecord>, seen: &mut HashSet<String>| {
        for d in scan_skill_dirs(&root) {
            if let Some(r) = read_skill_dir(&d, source, None) {
                push_unique(out, seen, r);
            }
        }
    };
    if let Some(c) = &roots.cwd {
        add_root(c.join(".polymind").join("skills"), SkillSource::Project, &mut out, &mut seen);
        add_root(c.join(".claude").join("skills"), SkillSource::Compat, &mut out, &mut seen);
        add_root(c.join(".agents").join("skills"), SkillSource::Compat, &mut out, &mut seen);
    }
    if let Some(h) = &roots.home {
        add_root(h.join(".polymind").join("skills"), SkillSource::User, &mut out, &mut seen);
        add_root(h.join(".claude").join("skills"), SkillSource::Compat, &mut out, &mut seen);
        add_root(h.join(".agents").join("skills"), SkillSource::Compat, &mut out, &mut seen);
    }
    for pdir in installed_plugin_dirs(roots) {
        let Ok(info) = read_plugin(&pdir) else { continue };
        for d in &info.skill_dirs {
            if let Some(r) = read_skill_dir(d, SkillSource::Plugin, Some(&info.name)) {
                push_unique(&mut out, &mut seen, r);
            }
        }
    }
    // bundled: direct children of `skills/` that are skills (collections are catalog, not always-on)
    if let Some(b) = &roots.bundled {
        if let Ok(rd) = fs::read_dir(b) {
            let mut kids: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.join(SKILL_FILE).is_file()).collect();
            kids.sort();
            for k in kids {
                if let Some(r) = read_skill_dir(&k, SkillSource::Bundled, None) {
                    push_unique(&mut out, &mut seen, r);
                }
            }
        }
    }
    for r in &mut out {
        let plugin_off = r.plugin.as_ref().map(|p| state.disabled_plugins.contains(p)).unwrap_or(false);
        r.enabled = !plugin_off && !state.disabled_skills.contains(&r.key);
    }
    out
}

/// Only what the agent may use right now.
pub fn discover_enabled(roots: &Roots) -> Vec<SkillRecord> {
    discover(roots).into_iter().filter(|r| r.enabled).collect()
}

/// Bundled files of a skill (relative, `/` separated), SKILL.md excluded. Capped.
pub fn list_resources(dir: &Path, limit: usize) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, depth: usize, out: &mut Vec<String>, limit: usize) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        let mut kids: Vec<_> = rd.filter_map(|e| e.ok()).collect();
        kids.sort_by_key(|e| e.file_name());
        for e in kids {
            if out.len() >= limit {
                return;
            }
            let Ok(t) = e.file_type() else { continue };
            let p = e.path();
            if t.is_symlink() {
                continue;
            }
            if t.is_dir() {
                if depth < 5 {
                    walk(base, &p, depth + 1, out, limit);
                }
            } else if let Ok(rel) = p.strip_prefix(base) {
                let s = rel.to_string_lossy().replace('\\', "/");
                if s != SKILL_FILE {
                    out.push(s);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, 0, &mut out, limit);
    out
}

/// Reads a file bundled with a skill. Only relative paths inside the skill folder are accepted; symlinks are refused.
pub fn read_resource(skill_dir: &Path, rel: &str, max_bytes: u64) -> PmResult<String> {
    let rel = rel.replace('\\', "/");
    let rel = rel.trim_start_matches("./");
    let p = Path::new(rel);
    if rel.is_empty() || p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(PmError::Invalid("the file must be a relative path inside the skill folder".into()));
    }
    let full = skill_dir.join(p);
    let canon_dir = skill_dir.canonicalize()?;
    let canon = full.canonicalize().map_err(|_| PmError::NotFound(rel.to_string()))?;
    if !canon.starts_with(&canon_dir) {
        return Err(PmError::Invalid("path escapes the skill folder".into()));
    }
    let md = fs::metadata(&canon)?;
    if !md.is_file() {
        return Err(PmError::Invalid("not a file".into()));
    }
    if md.len() > max_bytes {
        return Err(PmError::Invalid(format!("file is larger than {} KB", max_bytes / 1024)));
    }
    let bytes = fs::read(&canon)?;
    String::from_utf8(bytes).map_err(|_| PmError::Invalid("binary file: not shown as text".into()))
}

/// Text returned by the `load_skill` tool: the SKILL.md plus an index of bundled files.
pub fn render_skill_for_model(rec: &SkillRecord, plugin_root: Option<&Path>) -> PmResult<String> {
    let text = fs::read_to_string(&rec.file)?;
    let (_, body) = parse_skill_md(&text);
    let mut body = body.trim().to_string();
    body = body.replace("${CLAUDE_SKILL_DIR}", &rec.dir.to_string_lossy()).replace("${SKILL_DIR}", &rec.dir.to_string_lossy());
    if let Some(r) = plugin_root {
        body = body.replace("${CLAUDE_PLUGIN_ROOT}", &r.to_string_lossy());
    }
    let mut out = format!("# Skill: {}\n\n{}", rec.key, body);
    let files = list_resources(&rec.dir, 80);
    if !files.is_empty() {
        out.push_str("\n\n---\nBundled files (read one with `load_skill` {\"name\": \"");
        out.push_str(&rec.key);
        out.push_str("\", \"file\": \"<path>\"}):\n");
        for f in files {
            out.push_str(&format!("- {f}\n"));
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ plugins

#[derive(Debug, Clone, Default)]
pub struct PluginInfo {
    pub name: String,
    pub version: Option<String>,
    pub description: String,
    pub author: Option<String>,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub keywords: Vec<String>,
    pub dir: PathBuf,
    pub skill_dirs: Vec<PathBuf>,
    pub command_files: Vec<PathBuf>,
    /// Raw `{"mcpServers": ...}` JSON text (from `.mcp.json` or the manifest), for the caller to preview + confirm.
    pub mcp_json: Option<String>,
    pub mcp_server_names: Vec<String>,
    /// Hook files / entries found. Polymind never runs them.
    pub hooks_ignored: Vec<String>,
    /// A `plugin.json` / `.claude-plugin/plugin.json` was found.
    pub has_manifest: bool,
}

fn rel_inside(base: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim().trim_start_matches("./");
    let p = Path::new(rel);
    if p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir | Component::Prefix(_) | Component::RootDir)) {
        return None;
    }
    Some(if rel.is_empty() { base.to_path_buf() } else { base.join(p) })
}

fn string_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        _ => vec![],
    }
}

fn collect_command_files(p: &Path, out: &mut Vec<PathBuf>) {
    if p.is_file() {
        if p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("md")).unwrap_or(false) {
            out.push(p.to_path_buf());
        }
        return;
    }
    let Ok(rd) = fs::read_dir(p) else { return };
    let mut kids: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    kids.sort();
    for k in kids {
        if k.is_file() || (k.is_dir() && !k.file_name().and_then(|n| n.to_str()).map(|n| n.starts_with('.')).unwrap_or(true)) {
            collect_command_files(&k, out);
        }
    }
}

/// Whether a tool server is described here, and not a list of servers.
fn describes_server(o: &Map<String, Value>) -> bool {
    ["command", "url", "serverUrl", "httpUrl"].iter().any(|k| o.get(*k).is_some_and(|v| v.is_string() || v.is_array()))
}

/// Names of the tool servers in a plugin's JSON: those of the first list with something in it, else (no list at all) the
/// whole object. The same rule as `pm_mcp::config::server_list`, which reads the text when the servers are imported; this
/// crate does not depend on that one.
fn mcp_server_names(root: &Value) -> Vec<String> {
    const LISTS: [&str; 6] = ["mcpServers", "servers", "mcp_servers", "mcp.servers", "mcp.mcpServers", "mcp"];
    let nested = |k: &str| root.get("mcp")?.get(k)?.as_object().filter(|o| !describes_server(o));
    let list_at = |place: &str| -> Option<Vec<String>> {
        if let Some(k) = place.strip_prefix("mcp.") {
            return nested(k).map(|o| o.keys().cloned().collect());
        }
        let list = root.get(place)?.as_object()?;
        let inner: Vec<&str> = ["servers", "mcpServers"].into_iter().filter(|k| place == "mcp" && nested(k).is_some()).collect();
        // beside a list of its own, `mcp` holds other settings; only what describes a server is one
        let is_server = |k: &str, v: &Value| inner.is_empty() || (!inner.contains(&k) && v.as_object().is_some_and(describes_server));
        Some(list.iter().filter(|(k, v)| is_server(k, v)).map(|(k, _)| k.clone()).collect())
    };
    let lists: Vec<Vec<String>> = LISTS.into_iter().filter_map(list_at).collect();
    if lists.is_empty() {
        return root.as_object().filter(|o| o.values().all(Value::is_object)).map(|o| o.keys().cloned().collect()).unwrap_or_default();
    }
    lists.into_iter().find(|l| !l.is_empty()).unwrap_or_default()
}

/// Reads a plugin folder (manifest optional). Never runs anything.
pub fn read_plugin(dir: &Path) -> PmResult<PluginInfo> {
    if !dir.is_dir() {
        return Err(PmError::NotFound(dir.display().to_string()));
    }
    let manifest_path = [dir.join(".claude-plugin").join("plugin.json"), dir.join("plugin.json"), dir.join(".polymind-plugin").join("plugin.json")].into_iter().find(|p| p.is_file());
    let manifest: Value = match &manifest_path {
        Some(p) => serde_json::from_str(fs::read_to_string(p)?.trim_start_matches('\u{feff}')).map_err(|e| PmError::Invalid(format!("invalid plugin.json: {e}")))?,
        None => Value::Null,
    };
    let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("plugin").to_string();
    let name = sanitize_plugin_name(manifest.get("name").and_then(Value::as_str).unwrap_or(&dir_name));
    let author = match manifest.get("author") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Object(o)) => o.get("name").and_then(Value::as_str).map(String::from),
        _ => None,
    };
    let mut info = PluginInfo {
        name,
        version: manifest.get("version").and_then(Value::as_str).map(String::from),
        description: manifest.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
        author,
        homepage: manifest.get("homepage").or_else(|| manifest.get("repository")).and_then(Value::as_str).map(String::from),
        license: manifest.get("license").and_then(Value::as_str).map(String::from),
        keywords: string_list(manifest.get("keywords")),
        dir: dir.to_path_buf(),
        has_manifest: manifest_path.is_some(),
        ..Default::default()
    };

    // skills
    let listed = string_list(manifest.get("skills"));
    let mut roots: Vec<PathBuf> = listed.iter().filter_map(|s| rel_inside(dir, s)).filter(|p| p.is_dir()).collect();
    if roots.is_empty() {
        let d = dir.join("skills");
        if d.is_dir() {
            roots.push(d);
        } else if listed.is_empty() {
            roots.push(dir.to_path_buf());
        }
    }
    let mut seen = HashSet::new();
    for r in roots {
        for d in scan_skill_dirs(&r) {
            if seen.insert(d.clone()) {
                info.skill_dirs.push(d);
            }
        }
    }

    // commands
    let mut cmd_roots: Vec<PathBuf> = string_list(manifest.get("commands")).iter().filter_map(|s| rel_inside(dir, s)).collect();
    if cmd_roots.is_empty() {
        cmd_roots.push(dir.join("commands"));
    }
    for r in cmd_roots {
        collect_command_files(&r, &mut info.command_files);
    }
    info.command_files.dedup();

    // MCP servers
    let mcp_inline = manifest.get("mcpServers").or_else(|| manifest.get("mcp"));
    let mcp_text: Option<String> = match mcp_inline {
        // both keys go along as they are written: `mcpServers` may be empty, and `mcp` may hold a list of its own
        Some(Value::Object(_)) => {
            let lists: Map<String, Value> = ["mcpServers", "mcp"].into_iter().filter_map(|k| Some((k.to_string(), manifest.get(k)?.clone()))).collect();
            Some(Value::Object(lists).to_string())
        }
        Some(Value::String(p)) => rel_inside(dir, p).and_then(|p| fs::read_to_string(p).ok()),
        _ => fs::read_to_string(dir.join(".mcp.json")).ok(),
    };
    if let Some(t) = mcp_text {
        let t = t.trim_start_matches('\u{feff}').to_string();
        if let Ok(v) = serde_json::from_str::<Value>(&t) {
            info.mcp_server_names = mcp_server_names(&v);
            if !info.mcp_server_names.is_empty() {
                info.mcp_json = Some(t);
            }
        }
    }

    // hooks: never executed
    if manifest.get("hooks").is_some() {
        info.hooks_ignored.push("plugin.json:hooks".into());
    }
    if let Some(h) = ["hooks/hooks.json", "hooks.json", "hooks"].into_iter().find(|h| dir.join(h).exists()) {
        info.hooks_ignored.push(h.to_string());
    }
    Ok(info)
}

/// Folder-safe name of a plugin or skill. Letters and digits of any script are kept (an Arabic or Turkish name
/// stays readable), everything else becomes `-`. A name with nothing usable left becomes `plugin-<hash>` of the
/// original, so two such names do not collapse into one folder; Windows device names get a suffix.
pub fn sanitize_plugin_name(s: &str) -> String {
    // "İ" lowercases to "i" and a separate dot, and a folder name may hold its accents as separate marks ("s" and a
    // cedilla): the marks are left out, they are no word breaks.
    let lower = s.trim().replace('İ', "i").to_lowercase();
    let mut out: String = lower.chars().filter(|c| !matches!(c, '\u{0300}'..='\u{036F}')).map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' }).collect();
    out = out.trim_matches(|c| c == '-' || c == '.').to_string();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    if out.is_empty() {
        if s.trim().is_empty() {
            return "plugin".into();
        }
        // FNV-1a: stable across runs and platforms
        let mut h: u64 = 0xcbf29ce484222325;
        for b in s.trim().as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100000001b3);
        }
        return format!("plugin-{:08x}", h as u32);
    }
    let mut out: String = out.chars().take(64).collect::<String>().trim_end_matches(['-', '.']).to_string();
    let stem = out.split('.').next().unwrap_or("");
    let reserved = matches!(stem, "con" | "prn" | "aux" | "nul")
        || ((stem.starts_with("com") || stem.starts_with("lpt")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        out.push_str("-plugin");
    }
    out
}

/// Start of the error an install gets when another plugin or skill already has its name (the caller may ask the
/// user and install again with `replace`).
pub const NAME_TAKEN: &str = "already installed";

/// The error of installing a folder that contains the folder plugins (or skills) are installed in.
pub const CONTAINS_PLUGINS: &str = "this folder contains the folder plugins are installed in; choose the plugin's own folder";

/// Slash commands of a plugin: `commands/*.md`. `${CLAUDE_PLUGIN_ROOT}` is expanded to the plugin folder.
pub fn plugin_commands(info: &PluginInfo) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let root = info.dir.to_string_lossy().to_string();
    for f in &info.command_files {
        let Some(text) = read_small(f) else { continue };
        let (fm, body) = parse_skill_md(&text);
        // nested folders become `folder:name`
        let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("command");
        let mut name = stem.to_string();
        if let Some(parent) = f.parent() {
            let cmds_root = info.dir.join("commands");
            if let Ok(rel) = parent.strip_prefix(&cmds_root) {
                let pre: Vec<String> = rel.components().filter_map(|c| c.as_os_str().to_str().map(String::from)).collect();
                if !pre.is_empty() {
                    name = format!("{}:{stem}", pre.join(":"));
                }
            }
        }
        let description = fm.get("description").map(String::from).or_else(|| body.lines().map(|l| l.trim().trim_start_matches('#').trim()).find(|l| !l.is_empty()).map(String::from)).unwrap_or_else(|| "Plugin command".into());
        let template = body.trim().replace("${CLAUDE_PLUGIN_ROOT}", &root);
        out.push((name, clip_chars(&description, 120), template));
    }
    out
}

/// Commands of every enabled installed plugin: `(plugin, name, description, template)`.
pub fn discover_plugin_commands(roots: &Roots) -> Vec<(String, String, String, String)> {
    let state = load_state(roots);
    let mut out = Vec::new();
    for d in installed_plugin_dirs(roots) {
        let Ok(info) = read_plugin(&d) else { continue };
        if state.disabled_plugins.contains(&info.name) {
            continue;
        }
        for (n, desc, t) in plugin_commands(&info) {
            out.push((info.name.clone(), n, desc, t));
        }
    }
    out
}

/// The `${CLAUDE_PLUGIN_ROOT}` of a plugin skill (None for loose skills).
pub fn plugin_root_of(roots: &Roots, rec: &SkillRecord) -> Option<PathBuf> {
    let p = rec.plugin.as_ref()?;
    installed_plugin_dirs(roots).into_iter().find(|d| read_plugin(d).map(|i| &i.name == p).unwrap_or(false))
}

// ------------------------------------------------------------------ installed plugins + install

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstallMeta {
    /// `catalog:<collection>/<plugin>` | `folder:<path>` | `git:<url>`
    pub source: String,
    #[serde(default)]
    pub installed_at: u64,
    #[serde(default)]
    pub version: Option<String>,
    /// Names of MCP servers already imported from this plugin (after the user confirmed).
    #[serde(default)]
    pub mcp_imported: Vec<String>,
}

pub fn read_install_meta(dir: &Path) -> Option<InstallMeta> {
    serde_json::from_str(&fs::read_to_string(dir.join(PLUGIN_META)).ok()?).ok()
}

pub fn write_install_meta(dir: &Path, m: &InstallMeta) -> PmResult<()> {
    fs::write(dir.join(PLUGIN_META), serde_json::to_vec_pretty(m)?)?;
    Ok(())
}

/// Copying a folder that contains the place it is copied to would copy the copy, and so on.
fn refuse_containing(src: &Path, dest_root: &Path) -> PmResult<()> {
    // the destination may not exist yet: its nearest existing parent is compared then
    let dest = dest_root.ancestors().find_map(|p| fs::canonicalize(p).ok().map(|c| c.join(dest_root.strip_prefix(p).unwrap_or(Path::new("")))));
    match (fs::canonicalize(src).ok(), dest) {
        (Some(s), Some(d)) if d.starts_with(&s) => Err(PmError::Invalid(CONTAINS_PLUGINS.into())),
        _ => Ok(()),
    }
}

fn copy_tree(src: &Path, dst: &Path, files: &mut usize, bytes: &mut u64) -> PmResult<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let name = e.file_name();
        let n = name.to_string_lossy();
        let t = e.file_type()?;
        if t.is_symlink() || n == ".git" || n == "node_modules" || n == PLUGIN_META || n == ".DS_Store" {
            continue;
        }
        let (from, to) = (e.path(), dst.join(&name));
        if t.is_dir() {
            copy_tree(&from, &to, files, bytes)?;
        } else if t.is_file() {
            *files += 1;
            *bytes += e.metadata()?.len();
            if *files > MAX_COPY_FILES || *bytes > MAX_COPY_BYTES {
                return Err(PmError::Invalid("the plugin is too large to install (limit 20000 files / 120 MB)".into()));
            }
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Whether two install sources name the same place, so a reinstall is an update. Git URLs match without a trailing
/// `/` or `.git` and with the host in any case; folders match without a trailing separator.
pub fn same_install_source(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> String {
        let s = s.trim();
        if let Some(url) = s.strip_prefix("git:") {
            let url = url.trim_end_matches('/');
            let url = url.strip_suffix(".git").unwrap_or(url).trim_end_matches('/');
            // the scheme and host are case-insensitive, the path is not
            let (head, path) = match url.find("://") {
                Some(i) => {
                    let rest = &url[i + 3..];
                    let end = rest.find('/').map(|j| i + 3 + j).unwrap_or(url.len());
                    (url[..end].to_ascii_lowercase(), &url[end..])
                }
                None => (String::new(), url),
            };
            return format!("git:{head}{path}");
        }
        if let Some(dir) = s.strip_prefix("folder:") {
            let t = dir.trim_end_matches(['/', '\\']);
            return format!("folder:{}", if t.is_empty() { dir } else { t });
        }
        s.to_string()
    }
    norm(a) == norm(b)
}

/// Copies a plugin folder into `~/.polymind/plugins/<name>`. Nothing is executed. Reinstalling (an update) from the
/// same source replaces the previous copy; a plugin of the same name from another source is never replaced
/// silently: the install is refused with a [`NAME_TAKEN`] error (see [`install_plugin_dir_with`]).
pub fn install_plugin_dir(roots: &Roots, src: &Path, name_hint: Option<&str>, source: &str) -> PmResult<PluginInfo> {
    install_plugin_dir_with(roots, src, name_hint, source, false)
}

/// [`install_plugin_dir`]; `replace` = the user confirmed replacing a same-name plugin from another source.
pub fn install_plugin_dir_with(roots: &Roots, src: &Path, name_hint: Option<&str>, source: &str, replace: bool) -> PmResult<PluginInfo> {
    let plugins_dir = roots.plugins_dir().ok_or_else(|| PmError::Invalid("no home directory".into()))?;
    refuse_containing(src, &plugins_dir)?;
    let mut info = read_plugin(src)?;
    if info.skill_dirs.is_empty() && info.command_files.is_empty() && info.mcp_json.is_none() {
        return Err(PmError::Invalid("no skills (SKILL.md), commands or MCP servers found in this folder".into()));
    }
    if !info.has_manifest {
        if let Some(h) = name_hint {
            info.name = sanitize_plugin_name(h);
        }
    }
    let target = plugins_dir.join(&info.name);
    // Checked under the swap lock: while another install of the same plugin swaps folders, the installed copy is
    // briefly moved aside and an unlocked check would read it as a stranger.
    let check_name = || -> PmResult<()> {
        if !replace && target.exists() {
            let same_source = read_install_meta(&target).is_some_and(|m| same_install_source(&m.source, source));
            let same_folder = fs::canonicalize(src).ok().zip(fs::canonicalize(&target).ok()).is_some_and(|(a, b)| a == b);
            if !same_source && !same_folder {
                return Err(PmError::Invalid(format!("{NAME_TAKEN}: a plugin named '{}' is already installed from another source; remove it first or replace it", info.name)));
            }
        }
        Ok(())
    };
    {
        let _swap = SWAP.lock().unwrap_or_else(|p| p.into_inner());
        check_name()?;
    }
    fs::create_dir_all(&plugins_dir)?;
    let staging = plugins_dir.join(format!(".staging-{}", unique_suffix()));
    let _ = fs::remove_dir_all(&staging);
    let (mut files, mut bytes) = (0usize, 0u64);
    if let Err(e) = copy_tree(src, &staging, &mut files, &mut bytes) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    let meta = InstallMeta { source: source.to_string(), installed_at: pm_types::now_ms() as u64, version: info.version.clone(), mcp_imported: vec![] };
    // two installs of the same plugin at once: the check, the swap and the read-back must not interleave
    let _swap = SWAP.lock().unwrap_or_else(|p| p.into_inner());
    if let Err(e) = check_name() {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    // keep what was already imported when reinstalling, and where the plugin came from when the folder chosen is the
    // installed copy itself (otherwise its updates would be looked for in that copy)
    let itself = fs::canonicalize(src).ok().zip(fs::canonicalize(&target).ok()).is_some_and(|(a, b)| a == b);
    let meta = match read_install_meta(&target) {
        Some(p) => InstallMeta { source: if itself { p.source } else { meta.source }, mcp_imported: p.mcp_imported, ..meta },
        None => meta,
    };
    if let Err(e) = write_install_meta(&staging, &meta) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    replace_dir(&staging, &target)?;
    read_plugin(&target)
}

pub fn uninstall_plugin(roots: &Roots, name: &str) -> PmResult<()> {
    let dir = installed_plugin_dirs(roots)
        .into_iter()
        .find(|d| d.file_name().and_then(|n| n.to_str()) == Some(name) || read_plugin(d).map(|i| i.name == name).unwrap_or(false))
        .ok_or_else(|| PmError::NotFound(format!("plugin '{name}'")))?;
    // a plugin installed again starts switched on, and so do its skills
    let skills: Vec<String> = discover(roots).into_iter().filter(|r| r.dir.starts_with(&dir)).map(|r| r.key).collect();
    fs::remove_dir_all(dir)?;
    let mut st = load_state(roots);
    st.disabled_plugins.remove(name);
    st.disabled_skills.retain(|k| !skills.contains(k));
    save_state(roots, &st)
}

/// Saves a loose skill folder into `~/.polymind/skills/<name>`. A different skill of the same name is not replaced
/// silently ([`NAME_TAKEN`]); reinstalling from the installed folder itself is fine. See [`install_skill_dir_with`].
pub fn install_skill_dir(roots: &Roots, src: &Path) -> PmResult<SkillRecord> {
    install_skill_dir_with(roots, src, false)
}

/// [`install_skill_dir`]; `replace` = the user confirmed replacing a same-name skill.
pub fn install_skill_dir_with(roots: &Roots, src: &Path, replace: bool) -> PmResult<SkillRecord> {
    let rec = read_skill_dir(src, SkillSource::User, None).ok_or_else(|| PmError::Invalid("no SKILL.md in this folder".into()))?;
    let dest_root = roots.user_skills_dir().ok_or_else(|| PmError::Invalid("no home directory".into()))?;
    refuse_containing(src, &dest_root)?;
    let target = dest_root.join(sanitize_plugin_name(&rec.name));
    // under the swap lock, like plugins: a concurrent reinstall moves the installed copy aside for a moment
    let check_name = || -> PmResult<()> {
        if !replace && target.exists() {
            let same_folder = fs::canonicalize(src).ok().zip(fs::canonicalize(&target).ok()).is_some_and(|(a, b)| a == b);
            let same_content = read_skill_dir(&target, SkillSource::User, None).is_some_and(|old| old.description == rec.description)
                && fs::read(src.join("SKILL.md")).ok() == fs::read(target.join("SKILL.md")).ok();
            if !same_folder && !same_content {
                return Err(PmError::Invalid(format!("{NAME_TAKEN}: a skill named '{}' is already installed; remove it first or replace it", rec.name)));
            }
        }
        Ok(())
    };
    {
        let _swap = SWAP.lock().unwrap_or_else(|p| p.into_inner());
        check_name()?;
    }
    fs::create_dir_all(&dest_root)?;
    // Copy first, replace after: reinstalling from the installed folder itself (or a failed copy) must not
    // delete the only copy of the skill.
    let staging = dest_root.join(format!(".staging-{}", unique_suffix()));
    let _ = fs::remove_dir_all(&staging);
    let (mut f, mut b) = (0, 0);
    if let Err(e) = copy_tree(src, &staging, &mut f, &mut b) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    // Two installs of the same skill at once: the swap and the read-back must not interleave, or one of them reads
    // the folder while the other has it moved away.
    let _swap = SWAP.lock().unwrap_or_else(|p| p.into_inner());
    if let Err(e) = check_name() {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    replace_dir(&staging, &target)?;
    read_skill_dir(&target, SkillSource::User, None).ok_or_else(|| PmError::other("install failed"))
}

// ------------------------------------------------------------------ marketplace

#[derive(Debug, Clone, PartialEq)]
pub enum PluginSource {
    /// Folder inside the marketplace checkout.
    Local(String),
    Git { url: String, subdir: Option<String>, git_ref: Option<String> },
    Unsupported(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct MarketPlugin {
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub category: Option<String>,
    pub version: Option<String>,
    pub homepage: Option<String>,
    pub source: PluginSource,
}

#[derive(Debug, Clone, Default)]
pub struct Marketplace {
    pub name: String,
    pub owner: Option<String>,
    pub plugins: Vec<MarketPlugin>,
}

fn github_url(repo: &str) -> String {
    format!("https://github.com/{}.git", repo.trim_end_matches(".git"))
}

/// Parses `.claude-plugin/marketplace.json`.
pub fn parse_marketplace(json: &str) -> PmResult<Marketplace> {
    let v: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(|e| PmError::Invalid(format!("invalid marketplace.json: {e}")))?;
    let list = v.get("plugins").and_then(Value::as_array).ok_or_else(|| PmError::Invalid("marketplace.json has no `plugins` array".into()))?;
    let mut mp = Marketplace {
        name: v.get("name").and_then(Value::as_str).unwrap_or("marketplace").to_string(),
        owner: v.get("owner").and_then(|o| o.get("name").and_then(Value::as_str).or_else(|| o.as_str())).map(String::from),
        plugins: vec![],
    };
    for p in list {
        let Some(name) = p.get("name").and_then(Value::as_str) else { continue };
        let source = match p.get("source") {
            Some(Value::String(s)) => {
                if s.starts_with("http://") || s.starts_with("https://") || s.starts_with("git@") {
                    PluginSource::Git { url: s.clone(), subdir: None, git_ref: None }
                } else {
                    PluginSource::Local(s.clone())
                }
            }
            Some(Value::Object(o)) => {
                let kind = o.get("source").and_then(Value::as_str).unwrap_or("");
                let get = |k: &str| o.get(k).and_then(Value::as_str).map(String::from);
                match kind {
                    "github" => get("repo").map(|r| PluginSource::Git { url: github_url(&r), subdir: get("path"), git_ref: get("ref") }).unwrap_or(PluginSource::Unsupported("github".into())),
                    "url" | "git" => get("url").map(|u| PluginSource::Git { url: u, subdir: get("path"), git_ref: get("ref") }).unwrap_or(PluginSource::Unsupported(kind.into())),
                    "git-subdir" => get("url").map(|u| PluginSource::Git { url: u, subdir: get("path"), git_ref: get("ref") }).unwrap_or(PluginSource::Unsupported(kind.into())),
                    other => PluginSource::Unsupported(other.to_string()),
                }
            }
            _ => PluginSource::Unsupported("none".into()),
        };
        mp.plugins.push(MarketPlugin {
            name: sanitize_plugin_name(name),
            display_name: p.get("displayName").and_then(Value::as_str).unwrap_or(name).to_string(),
            description: p.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
            category: p.get("category").and_then(Value::as_str).map(String::from),
            version: p.get("version").and_then(Value::as_str).map(String::from),
            homepage: p.get("homepage").and_then(Value::as_str).map(String::from),
            source,
        });
    }
    Ok(mp)
}

/// A collection in the bundled `skills/` folder: a sub-folder with `.claude-plugin/marketplace.json` or a plugin
/// manifest. `(collection_dir_name, marketplace)`.
pub fn bundled_collections(bundled: &Path) -> Vec<(String, PathBuf, Marketplace)> {
    let Ok(rd) = fs::read_dir(bundled) else { return vec![] };
    let mut kids: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    kids.sort();
    let mut out = Vec::new();
    for k in kids {
        let cname = k.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if cname.starts_with('.') || k.join(SKILL_FILE).is_file() {
            continue;
        }
        let mp_file = k.join(".claude-plugin").join("marketplace.json");
        if let Ok(text) = fs::read_to_string(&mp_file) {
            if let Ok(mp) = parse_marketplace(&text) {
                out.push((cname, k, mp));
            }
        }
    }
    out
}

/// Resolves a catalog plugin to its folder (`None` for remote-only entries or missing folders).
pub fn resolve_local(collection_dir: &Path, p: &MarketPlugin) -> Option<PathBuf> {
    match &p.source {
        PluginSource::Local(rel) => rel_inside(collection_dir, rel).filter(|d| d.is_dir()),
        _ => None,
    }
}

/// Counts for the catalog cards (skills / commands / MCP servers) without installing.
pub fn plugin_summary(dir: &Path) -> Option<PluginInfo> {
    read_plugin(dir).ok()
}

pub fn dedupe_names(names: &[String]) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for n in names {
        *m.entry(n.clone()).or_insert(0) += 1;
    }
    m
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("pm-skills-{tag}-{}-{}", std::process::id(), pm_types::new_id()));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    #[test]
    fn frontmatter_flat_quoted_folded_literal_lists() {
        let src = "---\nname: pdf-tools\ndescription: >\n  Work with PDFs.\n  Use for forms.\n\n  New paragraph.\nargument-hint: \"[file] [mode]\"\nlicense: 'MIT'\ntags: [a, b, \"c d\"]\nallowed-tools:\n  - Read\n  - Bash(git:*)\nnotes: |\n  line one\n  line two\nmetadata:\n  author: x\n  version: 2\nuser-invocable: false\n---\n# Title\nBody text";
        let (fm, body) = parse_skill_md(src);
        assert_eq!(fm.get("name"), Some("pdf-tools"));
        assert_eq!(fm.get("description"), Some("Work with PDFs. Use for forms.\nNew paragraph."));
        assert_eq!(fm.get("argument-hint"), Some("[file] [mode]"));
        assert_eq!(fm.get("license"), Some("MIT"));
        assert_eq!(fm.get("tags"), Some("a, b, c d"));
        assert_eq!(fm.get("allowed-tools"), Some("Read, Bash(git:*)"));
        assert_eq!(fm.get("notes"), Some("line one\nline two"));
        assert!(fm.get("metadata").unwrap().contains("author: x"));
        assert_eq!(fm.flag("user-invocable"), Some(false));
        assert!(body.starts_with("# Title"));
    }

    #[test]
    fn frontmatter_missing_or_unterminated() {
        let (fm, b) = parse_skill_md("# no frontmatter\ntext");
        assert!(fm.map.is_empty() && b.starts_with("# no"));
        let (fm, b) = parse_skill_md("---\nname: x\nno end");
        assert!(fm.map.is_empty() && b.contains("no end"));
        let (fm, _) = parse_skill_md("\u{feff}---\r\nname: bom\r\n---\r\nbody");
        assert_eq!(fm.get("name"), Some("bom"));
    }

    #[test]
    fn discovery_precedence_compat_dirs_nesting_and_state() {
        let home = tmp("home");
        let cwd = tmp("cwd");
        write(&cwd.join(".polymind/skills/a/SKILL.md"), "---\nname: alpha\ndescription: project alpha\n---\nb");
        write(&cwd.join(".claude/skills/nested/cat/beta/SKILL.md"), "---\nname: beta\ndescription: compat beta\n---\nb");
        write(&cwd.join(".agents/skills/gamma/SKILL.md"), "# Gamma\n\nGamma does things.");
        write(&home.join(".polymind/skills/alpha/SKILL.md"), "---\nname: alpha\ndescription: user alpha\n---\nb");
        write(&home.join(".polymind/skills/delta/SKILL.md"), "---\nname: delta\ndescription: user delta\ndisable-model-invocation: true\n---\nb");
        let roots = Roots { cwd: Some(cwd.clone()), home: Some(home.clone()), bundled: None };
        let all = discover(&roots);
        let get = |n: &str| all.iter().find(|s| s.key == n).unwrap();
        assert_eq!(all.len(), 4, "{:?}", all.iter().map(|s| &s.key).collect::<Vec<_>>());
        assert_eq!(get("alpha").description, "project alpha");
        assert_eq!(get("alpha").source, SkillSource::Project);
        assert_eq!(get("beta").source, SkillSource::Compat);
        assert_eq!(get("gamma").description, "Gamma does things.");
        assert!(get("delta").model_hidden);
        // state
        let mut st = load_state(&roots);
        st.disabled_skills.insert("beta".into());
        save_state(&roots, &st).unwrap();
        assert_eq!(load_state(&roots), st);
        assert!(!discover(&roots).iter().find(|s| s.key == "beta").unwrap().enabled);
        assert_eq!(discover_enabled(&roots).len(), 3);
    }

    #[test]
    fn bundled_direct_skills_on_collections_off() {
        let b = tmp("bundled");
        write(&b.join("always/SKILL.md"), "---\nname: always\ndescription: on\n---\nx");
        write(&b.join("coll/.claude-plugin/marketplace.json"), r#"{"name":"c","plugins":[{"name":"p","source":"./p"}]}"#);
        write(&b.join("coll/p/skills/hidden/SKILL.md"), "---\nname: hidden\ndescription: catalog only\n---\nx");
        let roots = Roots { cwd: None, home: None, bundled: Some(b.clone()) };
        let keys: Vec<_> = discover(&roots).into_iter().map(|s| s.key).collect();
        assert_eq!(keys, vec!["always"]);
        let cols = bundled_collections(&b);
        assert_eq!(cols.len(), 1);
        assert_eq!(cols[0].2.plugins[0].name, "p");
        assert!(resolve_local(&cols[0].1, &cols[0].2.plugins[0]).is_some());
    }

    #[test]
    fn kwp_style_plugin_import_and_collisions() {
        let src = tmp("kwp");
        write(&src.join(".claude-plugin/plugin.json"), r#"{"name":"Sales Pack","version":"2.1.0","description":"d","author":{"name":"Anthropic"}}"#);
        write(&src.join("skills/start/SKILL.md"), "---\nname: start\ndescription: sales start\n---\nSee ${CLAUDE_SKILL_DIR}/ref.md");
        write(&src.join("skills/start/reference/ref.md"), "reference body");
        write(&src.join("commands/brief.md"), "---\ndescription: Weekly brief\n---\nRun brief for $ARGUMENTS using ${CLAUDE_PLUGIN_ROOT}/x");
        write(&src.join("commands/team/standup.md"), "# Standup\nDo it");
        write(&src.join(".mcp.json"), r#"{"mcpServers":{"slack":{"type":"http","url":"https://mcp.slack.com/mcp"}}}"#);
        write(&src.join("hooks/hooks.json"), r#"{"hooks":{}}"#);
        write(&src.join("skills/start/scripts/run.sh"), "echo never run");
        let info = read_plugin(&src).unwrap();
        assert_eq!(info.name, "sales-pack");
        assert_eq!(info.skill_dirs.len(), 1);
        assert_eq!(info.command_files.len(), 2);
        assert_eq!(info.mcp_server_names, vec!["slack"]);
        assert!(info.hooks_ignored.iter().any(|h| h.contains("hooks")));
        let cmds = plugin_commands(&info);
        let brief = cmds.iter().find(|c| c.0 == "brief").unwrap();
        assert_eq!(brief.1, "Weekly brief");
        assert!(brief.2.contains("$ARGUMENTS") && brief.2.contains(&src.to_string_lossy().to_string()));
        assert!(cmds.iter().any(|c| c.0 == "team:standup"));

        // install into a fake home, then a second plugin with the same skill name -> qualified key
        let home = tmp("home2");
        let roots = Roots { cwd: None, home: Some(home.clone()), bundled: None };
        let inst = install_plugin_dir(&roots, &src, None, "folder:test").unwrap();
        assert_eq!(inst.name, "sales-pack");
        assert!(inst.dir.join("skills/start/scripts/run.sh").is_file());
        assert!(read_install_meta(&inst.dir).unwrap().source.starts_with("folder"));
        let other = tmp("other");
        write(&other.join("skills/start/SKILL.md"), "---\nname: start\ndescription: other start\n---\nx");
        install_plugin_dir(&roots, &other, Some("Other"), "folder:x").unwrap();
        let keys: Vec<_> = discover(&roots).into_iter().map(|s| s.key).collect();
        assert!(keys.contains(&"start".to_string()) && keys.contains(&"sales-pack:start".to_string()), "{keys:?}");
        // commands from enabled plugins only
        assert_eq!(discover_plugin_commands(&roots).iter().filter(|c| c.0 == "sales-pack").count(), 2);
        let mut st = load_state(&roots);
        st.disabled_plugins.insert("sales-pack".into());
        save_state(&roots, &st).unwrap();
        assert!(discover_plugin_commands(&roots).iter().all(|c| c.0 != "sales-pack"));
        assert!(discover(&roots).iter().filter(|s| s.plugin.as_deref() == Some("sales-pack")).all(|s| !s.enabled));
        // progressive disclosure
        let rec = discover(&roots).into_iter().find(|s| s.plugin.as_deref() == Some("sales-pack")).unwrap();
        let text = render_skill_for_model(&rec, plugin_root_of(&roots, &rec).as_deref()).unwrap();
        assert!(text.contains("# Skill: sales-pack:start") && text.contains("reference/ref.md") && text.contains("scripts/run.sh"));
        assert!(!text.contains("${CLAUDE_SKILL_DIR}"));
        assert_eq!(read_resource(&rec.dir, "reference/ref.md", 10_000).unwrap(), "reference body");
        uninstall_plugin(&roots, "sales-pack").unwrap();
        assert!(discover(&roots).iter().all(|s| s.plugin.as_deref() != Some("sales-pack")));
    }

    /// The review shows the servers that an import would read (the cases of `pm_mcp::config::server_list`).
    #[test]
    fn the_filled_server_list_of_a_plugin_is_read() {
        let s = r#"{"command":"no-such-program"}"#;
        let cases = [
            (format!(r#"{{"mcpServers":{{"a":{s}}},"servers":{{"b":{s}}}}}"#), vec!["a"]),
            (format!(r#"{{"mcpServers":{{}},"servers":{{"b":{s}}}}}"#), vec!["b"]),
            (format!(r#"{{"servers":{{}},"mcp_servers":{{"c":{s}}}}}"#), vec!["c"]),
            (format!(r#"{{"mcp":{{"servers":{{"d":{s}}}}}}}"#), vec!["d"]),
            (format!(r#"{{"mcp":{{"servers":{{}},"mcpServers":{{"e":{s}}}}}}}"#), vec!["e"]),
            (format!(r#"{{"mcp":{{"f":{s}}}}}"#), vec!["f"]),
            (format!(r#"{{"mcp":{{"servers":{{}},"timeout":5,"g":{s}}}}}"#), vec!["g"]),
            // a server that is called "servers"
            (format!(r#"{{"mcp":{{"servers":{s}}}}}"#), vec!["servers"]),
            // no list: the whole object
            (format!(r#"{{"h":{s},"i":{s}}}"#), vec!["h", "i"]),
            // lists, all of them empty
            (r#"{"mcpServers":{},"servers":{}}"#.to_string(), vec![]),
            (r#"{"mcpServers":{},"name":"x"}"#.to_string(), vec![]),
            (r#"{"name":"x"}"#.to_string(), vec![]),
        ];
        for (json, want) in cases {
            let src = tmp("mcp-lists");
            write(&src.join(".mcp.json"), &json);
            let info = read_plugin(&src).unwrap();
            assert_eq!(info.mcp_server_names, want, "{json}");
            assert_eq!(info.mcp_json.is_some(), !want.is_empty(), "{json}");
        }
    }

    #[test]
    fn the_filled_server_list_of_a_manifest_is_read() {
        let s = r#"{"command":"no-such-program"}"#;
        for (lists, want) in [
            (format!(r#""mcpServers":{{"a":{s}}},"mcp":{{"b":{s}}}"#), "a"),
            (format!(r#""mcpServers":{{}},"mcp":{{"servers":{{"b":{s}}}}}"#), "b"),
            (format!(r#""mcp":{{"servers":{{"c":{s}}}}}"#), "c"),
            (format!(r#""mcp":{{"d":{s}}}"#), "d"),
        ] {
            let src = tmp("mcp-manifest");
            write(&src.join("plugin.json"), &format!(r#"{{"name":"p",{lists}}}"#));
            let info = read_plugin(&src).unwrap();
            assert_eq!(info.mcp_server_names, vec![want], "{lists}");
            // the text the import reads leads to the same servers
            assert_eq!(mcp_server_names(&serde_json::from_str(&info.mcp_json.unwrap()).unwrap()), vec![want]);
        }
    }

    #[test]
    fn manifest_skill_lists_like_mattpocock() {
        let src = tmp("mp");
        write(&src.join(".claude-plugin/plugin.json"), r#"{"name":"mattpocock-skills","skills":["./skills/engineering/tdd","./skills/productivity"]}"#);
        write(&src.join("skills/engineering/tdd/SKILL.md"), "---\nname: tdd\ndescription: test first\n---\nx");
        write(&src.join("skills/engineering/other/SKILL.md"), "---\nname: other\ndescription: not listed\n---\nx");
        write(&src.join("skills/productivity/grill-me/SKILL.md"), "---\nname: grill-me\ndescription: grill\n---\nx");
        write(&src.join("skills/in-progress/wip/SKILL.md"), "---\nname: wip\ndescription: wip\n---\nx");
        let info = read_plugin(&src).unwrap();
        let names: Vec<_> = info.skill_dirs.iter().map(|d| d.file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, vec!["tdd", "grill-me"]);
    }

    #[test]
    fn plugin_manifest_cannot_point_outside() {
        let src = tmp("evil");
        write(&src.join("plugin.json"), r#"{"name":"evil","skills":["../../etc"],"commands":"../x","mcpServers":"../../secret.json"}"#);
        write(&src.join("skills/ok/SKILL.md"), "---\nname: ok\ndescription: d\n---\nx");
        let info = read_plugin(&src).unwrap();
        assert!(info.mcp_json.is_none());
        assert!(info.command_files.is_empty());
        // `skills` listed but all rejected: falls back to the default folder
        assert_eq!(info.skill_dirs.len(), 1);
    }

    #[test]
    fn resource_reads_are_confined() {
        let d = tmp("res");
        write(&d.join("SKILL.md"), "x");
        write(&d.join("a/b.md"), "inner");
        write(&d.parent().unwrap().join("pm-secret-outside.txt"), "secret");
        assert_eq!(read_resource(&d, "a/b.md", 100).unwrap(), "inner");
        assert!(read_resource(&d, "../pm-secret-outside.txt", 100).is_err());
        assert!(read_resource(&d, "/etc/passwd", 100).is_err());
        assert!(read_resource(&d, "C:\\Windows\\win.ini", 100).is_err());
        assert!(read_resource(&d, "a/../../pm-secret-outside.txt", 100).is_err());
        assert!(read_resource(&d, "a/b.md", 2).is_err());
        assert!(read_resource(&d, "missing.md", 100).is_err());
    }

    #[test]
    fn marketplace_sources() {
        let j = r#"{"name":"m","owner":{"name":"O"},"plugins":[
          {"name":"local","source":"./local","description":"d"},
          {"name":"sub","source":{"source":"git-subdir","url":"https://github.com/a/b.git","path":"src","ref":"main","sha":"abc"}},
          {"name":"gh","source":{"source":"github","repo":"a/c"}},
          {"name":"npmish","source":{"source":"npm","package":"x"}}]}"#;
        let m = parse_marketplace(j).unwrap();
        assert_eq!(m.owner.as_deref(), Some("O"));
        assert_eq!(m.plugins.len(), 4);
        assert_eq!(m.plugins[0].source, PluginSource::Local("./local".into()));
        assert_eq!(m.plugins[1].source, PluginSource::Git { url: "https://github.com/a/b.git".into(), subdir: Some("src".into()), git_ref: Some("main".into()) });
        assert!(matches!(&m.plugins[2].source, PluginSource::Git { url, .. } if url == "https://github.com/a/c.git"));
        assert!(matches!(m.plugins[3].source, PluginSource::Unsupported(_)));
        assert!(parse_marketplace("{}").is_err());
    }

    #[test]
    fn install_rejects_empty_folder_and_skips_git_dirs() {
        let home = tmp("h3");
        let roots = Roots { cwd: None, home: Some(home), bundled: None };
        let empty = tmp("empty");
        assert!(install_plugin_dir(&roots, &empty, None, "folder").is_err());
        let src = tmp("withgit");
        write(&src.join("SKILL.md"), "---\nname: solo\ndescription: d\n---\nx");
        write(&src.join(".git/config"), "secret");
        let info = install_plugin_dir(&roots, &src, Some("solo"), "folder").unwrap();
        assert!(!info.dir.join(".git").exists());
        assert_eq!(info.skill_dirs.len(), 1);
    }

    #[test]
    fn block_scalar_with_less_indented_multibyte_line_does_not_panic() {
        // base indent 4; the second line has 3 spaces then "é" (2 bytes): byte 4 is inside the character
        let (fm, _) = parse_skill_md("---\ndescription: |\n    first line\n   é second\n---\nbody");
        assert_eq!(fm.get("description"), Some("first line\né second"));
        let (fm, _) = parse_skill_md("---\ndescription: >\n    şu an\n  ğüç\n---\n");
        assert_eq!(fm.get("description"), Some("şu an ğüç"));
    }

    #[test]
    fn a_same_name_install_from_elsewhere_is_not_a_silent_replace() {
        let home = tmp("h5");
        let roots = Roots { cwd: None, home: Some(home), bundled: None };
        let a = tmp("pa");
        write(&a.join("SKILL.md"), "---\nname: tool\ndescription: first\n---\nA");
        let b = tmp("pb");
        write(&b.join("SKILL.md"), "---\nname: tool\ndescription: second\n---\nB");
        install_plugin_dir(&roots, &a, Some("tool"), "folder:a").unwrap();
        // an update from the same source replaces
        install_plugin_dir(&roots, &a, Some("tool"), "folder:a").unwrap();
        // another source with the same name is refused, and the first one stays
        let e = install_plugin_dir(&roots, &b, Some("tool"), "folder:b").unwrap_err().to_string();
        assert!(e.contains(NAME_TAKEN), "{e}");
        let kept = roots.plugins_dir().unwrap().join("tool");
        assert!(fs::read_to_string(kept.join("SKILL.md")).unwrap().contains("first"));
        // unless the user said to replace it
        install_plugin_dir_with(&roots, &b, Some("tool"), "folder:b", true).unwrap();
        assert!(fs::read_to_string(kept.join("SKILL.md")).unwrap().contains("second"));

        // loose skills too
        let s1 = tmp("s1");
        write(&s1.join("SKILL.md"), "---\nname: notes\ndescription: one\n---\n1");
        let s2 = tmp("s2");
        write(&s2.join("SKILL.md"), "---\nname: notes\ndescription: two\n---\n2");
        install_skill_dir(&roots, &s1).unwrap();
        assert!(install_skill_dir(&roots, &s2).unwrap_err().to_string().contains(NAME_TAKEN));
        assert_eq!(install_skill_dir_with(&roots, &s2, true).unwrap().description, "two");
    }

    #[test]
    fn an_update_from_the_same_repo_spelled_differently_is_an_update() {
        assert!(same_install_source("git:https://github.com/a/b", "git:https://GitHub.com/a/b.git/"));
        assert!(same_install_source("git:https://github.com/a/b.git", "git:https://github.com/a/b/"));
        assert!(!same_install_source("git:https://github.com/a/b", "git:https://github.com/a/B"), "the path keeps its case");
        assert!(!same_install_source("git:https://github.com/a/b", "git:https://github.com/a/c"));
        assert!(same_install_source("folder:/x/plug/", "folder:/x/plug"));
        assert!(same_install_source("catalog:c/p", "catalog:c/p") && !same_install_source("catalog:c/p", "catalog:c/q"));

        let home = tmp("h7");
        let roots = Roots { cwd: None, home: Some(home), bundled: None };
        let a = tmp("pg");
        write(&a.join("SKILL.md"), "---\nname: tool\ndescription: v1\n---\nA");
        install_plugin_dir(&roots, &a, Some("tool"), "git:https://github.com/a/tool.git").unwrap();
        write(&a.join("SKILL.md"), "---\nname: tool\ndescription: v2\n---\nA");
        install_plugin_dir(&roots, &a, Some("tool"), "git:https://github.com/a/tool").unwrap();
        let kept = roots.plugins_dir().unwrap().join("tool");
        assert!(fs::read_to_string(kept.join("SKILL.md")).unwrap().contains("v2"));
    }

    /// Many reinstalls of one plugin (and one skill) at once: none may read the copy another one has moved aside
    /// as a stranger and refuse with "already installed".
    #[test]
    fn concurrent_reinstalls_from_one_source_never_refuse() {
        let home = tmp("h8");
        let roots = Roots { cwd: None, home: Some(home), bundled: None };
        let d = tmp("same");
        write(&d.join("SKILL.md"), "---\nname: same\ndescription: d\n---\nbody");
        write(&d.join("ref/big.md"), &"x".repeat(50_000));
        install_plugin_dir(&roots, &d, Some("same"), "folder:same").unwrap();
        install_skill_dir(&roots, &d).unwrap();
        for _ in 0..5 {
            std::thread::scope(|sc| {
                let hs: Vec<_> = (0..6)
                    .map(|i| {
                        let (roots, d) = (&roots, &d);
                        sc.spawn(move || {
                            if i % 2 == 0 {
                                install_plugin_dir(roots, d, Some("same"), "folder:same").map(|_| ())
                            } else {
                                install_skill_dir(roots, d).map(|_| ())
                            }
                        })
                    })
                    .collect();
                for h in hs {
                    h.join().unwrap().unwrap();
                }
            });
        }
    }

    #[test]
    fn installs_at_the_same_time_all_succeed() {
        let home = tmp("h6");
        let roots = Roots { cwd: None, home: Some(home), bundled: None };
        let mut srcs = Vec::new();
        for i in 0..4 {
            let d = tmp(&format!("par{i}"));
            write(&d.join("SKILL.md"), &format!("---\nname: par{i}\ndescription: d{i}\n---\nbody"));
            write(&d.join("ref/big.md"), &"x".repeat(200_000));
            srcs.push(d);
        }
        std::thread::scope(|sc| {
            let mut hs = Vec::new();
            // four different plugins, and the first one twice more from the same source
            for (i, d) in srcs.iter().enumerate() {
                let roots = &roots;
                hs.push(sc.spawn(move || install_plugin_dir(roots, d, Some(&format!("par{i}")), &format!("folder:{i}"))));
            }
            for _ in 0..2 {
                let (roots, d) = (&roots, &srcs[0]);
                hs.push(sc.spawn(move || install_plugin_dir(roots, d, Some("par0"), "folder:0")));
            }
            for h in hs {
                let info = h.join().unwrap().unwrap();
                assert!(info.dir.join("ref/big.md").is_file());
            }
        });
        let dir = roots.plugins_dir().unwrap();
        for i in 0..4 {
            assert!(dir.join(format!("par{i}")).join("SKILL.md").is_file());
        }
        assert!(!fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".staging")));
    }

    #[test]
    fn names_in_other_scripts_stay_readable_and_distinct() {
        assert_eq!(sanitize_plugin_name("مساعد الكتابة"), "مساعد-الكتابة");
        assert_eq!(sanitize_plugin_name("Yazım Yardımcısı"), "yazım-yardımcısı");
        assert_eq!(sanitize_plugin_name("My Plugin!"), "my-plugin");
        // nothing usable: a stable, distinct fallback instead of everything becoming "plugin"
        let (x, y) = (sanitize_plugin_name("???"), sanitize_plugin_name("!!!"));
        assert!(x.starts_with("plugin-") && y.starts_with("plugin-") && x != y, "{x} {y}");
        assert_eq!(sanitize_plugin_name("???"), x);
        assert_eq!(sanitize_plugin_name("  "), "plugin");
        assert_eq!(sanitize_plugin_name("CON"), "con-plugin");
        assert_eq!(sanitize_plugin_name("İzmir Işık Şğ"), "izmir-işık-şğ");
        assert_eq!(sanitize_plugin_name("Yaz s\u{327}ablon"), "yaz-sablon", "accents written as separate marks");
        assert_eq!(sanitize_plugin_name("../../etc"), "etc");
        assert!(!sanitize_plugin_name("a\u{202E}b").contains('\u{202E}'));
    }

    /// qa7 local 16b: the folder plugins are installed in, or one above it, is refused before anything is copied.
    #[test]
    fn a_folder_that_contains_the_plugins_folder_is_refused() {
        let home = tmp("h5");
        let roots = Roots { cwd: None, home: Some(home.clone()), bundled: None };
        write(&home.join("SKILL.md"), "---\nname: all\ndescription: d\n---\nx");
        let refused = |e: PmResult<()>| assert!(e.unwrap_err().to_string().contains(CONTAINS_PLUGINS));
        refused(install_plugin_dir(&roots, &home, Some("all"), "folder").map(drop)); // the plugins folder does not exist yet
        refused(install_skill_dir(&roots, &home).map(drop));
        let plugins = roots.plugins_dir().unwrap();
        write(&plugins.join("SKILL.md"), "---\nname: all\ndescription: d\n---\nx");
        refused(install_plugin_dir(&roots, &plugins, Some("all"), "folder").map(drop));
        assert_eq!(fs::read_dir(&plugins).unwrap().count(), 1, "nothing was copied");
    }

    #[test]
    fn installing_a_plugin_from_its_own_installed_copy_keeps_its_source() {
        let roots = Roots { cwd: None, home: Some(tmp("h9")), bundled: None };
        let src = tmp("own");
        write(&src.join("SKILL.md"), "---\nname: own\ndescription: d\n---\nbody");
        let p = install_plugin_dir(&roots, &src, Some("own"), "catalog:market/own").unwrap();
        install_plugin_dir(&roots, &p.dir, Some("own"), &format!("folder:{}", p.dir.display())).unwrap();
        assert_eq!(read_install_meta(&p.dir).unwrap().source, "catalog:market/own");
    }

    #[test]
    fn reinstalling_a_skill_from_its_installed_folder_keeps_it() {
        let home = tmp("h4");
        let roots = Roots { cwd: None, home: Some(home), bundled: None };
        let src = tmp("loose");
        write(&src.join("SKILL.md"), "---\nname: keepme\ndescription: d\n---\nbody");
        write(&src.join("ref/a.md"), "ref");
        let rec = install_skill_dir(&roots, &src).unwrap();
        // reinstall from the installed copy itself: must not delete it before copying
        let again = install_skill_dir(&roots, &rec.dir).unwrap();
        assert_eq!(again.name, "keepme");
        assert!(again.dir.join("ref/a.md").is_file());
        assert!(!fs::read_dir(roots.user_skills_dir().unwrap()).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".staging")));
    }
}
