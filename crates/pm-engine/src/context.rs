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
    let s = s.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = s.lines().collect();
    if lines.first().map(|l| l.trim()) != Some("---") {
        return (HashMap::new(), s.to_string());
    }
    let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---").map(|i| i + 1) else {
        return (HashMap::new(), s.to_string());
    };
    let mut map = HashMap::new();
    for l in &lines[1..end] {
        if let Some((k, v)) = l.split_once(':') {
            let v = v.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
            map.insert(k.trim().to_lowercase(), v);
        }
    }
    (map, lines[end + 1..].join("\n"))
}

fn read_capped(p: &Path, cap: usize) -> Option<String> {
    let s = fs::read_to_string(p).ok()?;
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
    let mut push = |label: String, content: String, out: &mut Vec<RuleFile>| {
        if total >= MAX_RULES_TOTAL {
            return;
        }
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

pub(crate) fn skill_dirs(cwd: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(c) = cwd {
        v.push(c.join(".polymind").join("skills"));
        v.push(c.join(".claude").join("skills"));
    }
    if let Some(h) = home {
        v.push(h.join(".polymind").join("skills"));
        v.push(h.join(".claude").join("skills"));
    }
    v
}

pub(crate) fn discover_skills(cwd: Option<&Path>, home: Option<&Path>) -> Vec<Skill> {
    let mut out: Vec<Skill> = Vec::new();
    let mut seen = HashSet::new();
    for dir in skill_dirs(cwd, home) {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        entries.sort();
        for d in entries {
            let f = d.join("SKILL.md");
            if !f.is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(&f) else { continue };
            let (fm, body) = parse_frontmatter(&text);
            let dir_name = d.file_name().and_then(|n| n.to_str()).unwrap_or("skill").to_string();
            let name = fm.get("name").cloned().filter(|n| !n.is_empty()).unwrap_or(dir_name);
            if !seen.insert(name.to_lowercase()) {
                continue;
            }
            let description = fm
                .get("description")
                .cloned()
                .or_else(|| body.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).map(String::from))
                .unwrap_or_default();
            out.push(Skill { id: name.clone(), name, description, path: f.display().to_string(), enabled: true });
        }
    }
    out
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
    out
}

pub(crate) fn read_skill_file(path: &str) -> Option<String> {
    fs::read_to_string(path).ok()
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
