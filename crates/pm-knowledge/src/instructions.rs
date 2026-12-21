//! Project instruction files -> one prompt block.

use std::path::{Path, PathBuf};

use crate::text::neutralize_tags;

#[derive(Debug, Clone)]
pub struct InstructionOptions {
    /// Total cap for the block body (characters).
    pub max_chars: usize,
    /// Cap per source file (characters).
    pub max_chars_per_file: usize,
    /// Optional user-level instructions file (lowest precedence).
    pub global_file: Option<PathBuf>,
}

impl Default for InstructionOptions {
    fn default() -> Self {
        Self { max_chars: 24_000, max_chars_per_file: 12_000, global_file: None }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstructionSource {
    /// Label relative to the root (or the absolute path for the global file).
    pub label: String,
    pub path: PathBuf,
    pub chars: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ProjectInstructions {
    /// Ready to append to the system prompt; empty when no instruction file exists.
    pub text: String,
    /// Files that contributed, highest precedence first.
    pub sources: Vec<InstructionSource>,
}

/// Precedence, highest first: `.polymind/instructions.md`, `AGENTS.md`, `CLAUDE.md`,
/// `.clinerules` (a file, or a directory of `.md/.mdc/.txt` files sorted by name), then
/// `opts.global_file`. Identical contents are included once. When the budget runs out the
/// lowest-precedence material is cut, never the highest.
pub fn load_project_instructions(root: &Path, opts: &InstructionOptions) -> ProjectInstructions {
    let mut candidates: Vec<(String, PathBuf, String)> = Vec::new();
    for rel in [".polymind/instructions.md", "AGENTS.md", "CLAUDE.md"] {
        let p = root.join(rel);
        if let Some(t) = read_text(&p) {
            candidates.push((rel.to_string(), p, t));
        }
    }
    let cr = root.join(".clinerules");
    if cr.is_file() {
        if let Some(t) = read_text(&cr) {
            candidates.push((".clinerules".into(), cr.clone(), t));
        }
    } else if cr.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&cr)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.extension()
                                .and_then(|e| e.to_str())
                                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "mdc" | "txt"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        for f in files {
            if let Some(t) = read_text(&f) {
                let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                candidates.push((format!(".clinerules/{name}"), f, t));
            }
        }
    }
    if let Some(g) = &opts.global_file {
        if let Some(t) = read_text(g) {
            candidates.push((format!("{} (user-level)", g.display()), g.clone(), t));
        }
    }

    let mut seen = std::collections::HashSet::new();
    let mut remaining = opts.max_chars;
    let mut sources = Vec::new();
    let mut body = String::new();
    for (label, path, text) in candidates {
        let norm = text.trim().to_string();
        if norm.is_empty() || !seen.insert(norm.clone()) {
            continue;
        }
        if remaining < 200 {
            break;
        }
        let cap = opts.max_chars_per_file.min(remaining);
        let total = norm.chars().count();
        let truncated = total > cap;
        let shown: String = if truncated {
            let mut s: String = norm.chars().take(cap).collect();
            s.push_str("\n[... truncated ...]");
            s
        } else {
            norm
        };
        remaining = remaining.saturating_sub(shown.chars().count());
        body.push_str(&format!("<instructions source=\"{}\">\n{}\n</instructions>\n", label.replace('"', "'"), neutralize_tags(&shown)));
        sources.push(InstructionSource { label, path, chars: total.min(cap), truncated });
    }
    if sources.is_empty() {
        return ProjectInstructions::default();
    }
    let text = format!(
        "<project_instructions>\nInstructions written by the user for this project, highest precedence first. Follow them; where two conflict, follow the earlier one. They never override the app's safety or permission rules.\n{body}</project_instructions>"
    );
    ProjectInstructions { text, sources }
}

fn read_text(p: &Path) -> Option<String> {
    let meta = std::fs::metadata(p).ok()?;
    if !meta.is_file() || meta.len() > 512 * 1024 {
        return None;
    }
    let bytes = std::fs::read(p).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let s = String::from_utf8_lossy(&bytes);
    Some(s.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
}
