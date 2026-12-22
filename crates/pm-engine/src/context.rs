//! Filesystem-derived context: rules files, skills, workflows, memory bank, git branch.
//! All functions here are blocking; call them through `spawn_blocking`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::{Skill, SlashCommand};

const MAX_RULE_FILE: usize = 20_000;
const MAX_RULES_TOTAL: usize = 60_000;
const MAX_MEMORY_TOTAL: usize = 40_000;

pub(crate) fn default_home() -> Option<PathBuf> {
    let v = if cfg!(windows) {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    };
    v.map(PathBuf::from)
}

pub(crate) fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n…[truncated]", &s[..end])
}

/// Parses a YAML-ish `---` frontmatter block (flat `key: value` pairs only).
pub(crate) fn parse_frontmatter(s: &str) -> (HashMap<String, String>, String) {
    // Full Agent Skills frontmatter (folded/literal blocks, lists): see `skills::parse_skill_md`.
    let (fm, body) = crate::skills::parse_skill_md(s);
    (fm.map, body)
}

/// Reads at most `cap` bytes of text (plus a little, so `clip` still marks the cut). A huge rules or memory file
/// is never loaded whole; a file that is not UTF-8 is skipped (a multi-byte character cut at the end is dropped).
fn read_prefix(p: &Path, cap: usize) -> Option<String> {
    use std::io::Read;
    let mut buf = Vec::new();
    fs::File::open(p).ok()?.take(cap as u64 + 8).read_to_end(&mut buf).ok()?;
    match String::from_utf8(buf) {
        Ok(s) => Some(s),
        Err(e) if e.utf8_error().error_len().is_none() => {
            let n = e.utf8_error().valid_up_to();
            let mut b = e.into_bytes();
            b.truncate(n);
            String::from_utf8(b).ok()
        }
        Err(_) => None,
    }
}

fn read_capped(p: &Path, cap: usize) -> Option<String> {
    let s = read_prefix(p, cap)?;
    let s = s.trim();
    if s.is_empty() {
        None
    } else {
        Some(clip(s, cap))
    }
}

fn md_files_in(dir: &Path, exts: &[&str]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .map(|e| exts.iter().any(|x| x.eq_ignore_ascii_case(e)))
                            .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[derive(Debug, Clone)]
pub(crate) struct RuleFile {
    pub label: String,
    pub content: String,
}

/// Rules files from the filesystem root down to `cwd` (most specific last), then global ones.
pub(crate) fn collect_rules(cwd: &Path, home: Option<&Path>) -> Vec<RuleFile> {
    let mut out = Vec::new();
    let mut total = 0usize;
    // A project inside the home folder reaches `~/.polymind/rules` as an ancestor too: each file goes in once.
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut push = |label: String, content: String, out: &mut Vec<RuleFile>| {
        if total >= MAX_RULES_TOTAL || !seen.insert(PathBuf::from(&label)) {
            return;
        }
        let content = clip(&content, MAX_RULES_TOTAL - total);
        total += content.len();
        out.push(RuleFile { label, content });
    };
    let dirs: Vec<&Path> = cwd.ancestors().collect();
    for dir in dirs.into_iter().rev() {
        for name in ["AGENTS.md", "CLAUDE.md", ".cursorrules", ".windsurfrules"] {
            let p = dir.join(name);
            if p.is_file() {
                if let Some(c) = read_capped(&p, MAX_RULE_FILE) {
                    push(p.display().to_string(), c, &mut out);
                }
            }
        }
        let cl = dir.join(".clinerules");
        if cl.is_file() {
            if let Some(c) = read_capped(&cl, MAX_RULE_FILE) {
                push(cl.display().to_string(), c, &mut out);
            }
        } else if cl.is_dir() {
            for p in md_files_in(&cl, &["md", "txt"]) {
                if let Some(c) = read_capped(&p, MAX_RULE_FILE) {
                    push(p.display().to_string(), c, &mut out);
                }
            }
        }
        let gh = dir.join(".github").join("copilot-instructions.md");
        if gh.is_file() {
            if let Some(c) = read_capped(&gh, MAX_RULE_FILE) {
                push(gh.display().to_string(), c, &mut out);
            }
        }
        for p in md_files_in(&dir.join(".polymind").join("rules"), &["md"]) {
            if let Some(c) = read_capped(&p, MAX_RULE_FILE) {
                push(p.display().to_string(), c, &mut out);
            }
        }
    }
    if let Some(h) = home {
        for p in md_files_in(&h.join(".polymind").join("rules"), &["md"]) {
            if let Some(c) = read_capped(&p, MAX_RULE_FILE) {
                push(p.display().to_string(), c, &mut out);
            }
        }
    }
    out
}

/// Cline-style memory bank (`memory-bank/*.md`).
pub(crate) fn collect_memory_bank(cwd: &Path) -> Option<String> {
    let dir = cwd.join("memory-bank");
    if !dir.is_dir() {
        return None;
    }
    let mut total = 0;
    let mut out = String::new();
    for p in md_files_in(&dir, &["md"]) {
        if total >= MAX_MEMORY_TOTAL {
            break;
        }
        if let Some(c) = read_capped(&p, MAX_MEMORY_TOTAL - total) {
            total += c.len();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("?");
            out.push_str(&format!("### memory-bank/{name}\n{c}\n\n"));
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub(crate) fn git_branch(cwd: &Path) -> Option<String> {
    for dir in cwd.ancestors() {
        let g = dir.join(".git");
        let head = if g.is_dir() {
            g.join("HEAD")
        } else if g.is_file() {
            let c = fs::read_to_string(&g).ok()?;
            let p = c.trim().strip_prefix("gitdir:")?.trim().to_string();
            let p = PathBuf::from(p);
            let p = if p.is_absolute() { p } else { dir.join(p) };
            p.join("HEAD")
        } else {
            continue;
        };
        let h = fs::read_to_string(head).ok()?;
        let h = h.trim();
        return Some(match h.strip_prefix("ref:") {
            Some(r) => r.trim().trim_start_matches("refs/heads/").to_string(),
            None => h.chars().take(8).collect(),
        });
    }
    None
}

/// Skills the agent may use: project / user / compat folders, enabled plugins and the bundled `skills/` folder.
/// Description is shortened for the system prompt; `enabled == false` here means "not listed in the prompt"
/// (`disable-model-invocation`), switched-off skills are not returned at all. See `skills::discover` for the
/// full records.
pub(crate) fn discover_skills(cwd: Option<&Path>, home: Option<&Path>) -> Vec<Skill> {
    let roots = crate::skills::Roots::new(cwd, home);
    crate::skills::discover_enabled(&roots)
        .into_iter()
        .map(|r| Skill {
            id: r.key.clone(),
            name: r.key,
            description: clip(&r.description, 300),
            path: r.file.display().to_string(),
            enabled: !r.model_hidden,
        })
        .collect()
}

pub(crate) fn workflow_dirs(cwd: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(c) = cwd {
        v.push(c.join(".polymind").join("workflows"));
        v.push(c.join(".clinerules").join("workflows"));
        v.push(c.join(".claude").join("commands"));
    }
    if let Some(h) = home {
        v.push(h.join(".polymind").join("workflows"));
        v.push(h.join(".claude").join("commands"));
    }
    v
}

pub(crate) fn discover_workflows(cwd: Option<&Path>, home: Option<&Path>) -> Vec<SlashCommand> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for dir in workflow_dirs(cwd, home) {
        for p in md_files_in(&dir, &["md"]) {
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else { continue };
            if !seen.insert(stem.to_lowercase()) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&p) else { continue };
            let (fm, body) = parse_frontmatter(&text);
            let description = fm
                .get("description")
                .cloned()
                .or_else(|| body.lines().map(|l| l.trim().trim_start_matches('#').trim()).find(|l| !l.is_empty()).map(String::from))
                .unwrap_or_else(|| "Workflow".into());
            out.push(SlashCommand {
                name: stem.to_string(),
                description: clip(&description, 120),
                source: "workflow".into(),
                template: Some(body.trim().to_string()),
            });
        }
    }
    // commands of enabled installed plugins (`~/.polymind/plugins/*/commands`); `plugin:name` when the name is taken
    if let Some(h) = home {
        for (plugin, name, description, template) in crate::skills::discover_plugin_commands(&crate::skills::Roots::new(cwd, Some(h))) {
            let name = if seen.contains(&name.to_lowercase()) { format!("{plugin}:{name}") } else { name };
            if !seen.insert(name.to_lowercase()) {
                continue;
            }
            out.push(SlashCommand { name, description, source: "workflow".into(), template: Some(template) });
        }
    }
    out
}

/// Everything the system prompt needs from disk.
#[derive(Debug, Clone, Default)]
pub(crate) struct DiskContext {
    pub rules: Vec<RuleFile>,
    pub memory_bank: Option<String>,
    pub skills: Vec<Skill>,
    pub git_branch: Option<String>,
}

pub(crate) fn load_disk_context(cwd: Option<PathBuf>, home: Option<PathBuf>) -> DiskContext {
    let skills = discover_skills(cwd.as_deref(), home.as_deref());
    match cwd {
        Some(c) => DiskContext {
            rules: collect_rules(&c, home.as_deref()),
            memory_bank: collect_memory_bank(&c),
            skills,
            git_branch: git_branch(&c),
        },
        None => DiskContext {
            rules: home
                .as_deref()
                .map(|h| {
                    md_files_in(&h.join(".polymind").join("rules"), &["md"])
                        .into_iter()
                        .filter_map(|p| read_capped(&p, MAX_RULE_FILE).map(|c| RuleFile { label: p.display().to_string(), content: c }))
                        .collect()
                })
                .unwrap_or_default(),
            memory_bank: None,
            skills,
            git_branch: None,
        },
    }
}

/// (year, month, day) from unix ms (UTC).
pub(crate) fn ymd(ms: i64) -> (i64, u32, u32) {
    let days = ms.div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
