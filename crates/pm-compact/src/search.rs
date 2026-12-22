//! Grep-style results (`path:line:text`) and path listings (`find`, `ls -R`, glob, `git ls-files`).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;

use crate::tokens::estimate_tokens;

fn re_hit() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^((?:[A-Za-z]:)?[^:\r\n]+?):(\d+)([:-])(.*)$").unwrap())
}

pub(crate) struct Hit {
    file: String,
    line: String,
    sep: char,
    text: String,
}

pub(crate) fn parse_hits(s: &str) -> Option<(Vec<String>, Vec<Hit>)> {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty() && *l != "--").collect();
    if lines.len() < 8 {
        return None;
    }
    let mut hits = Vec::new();
    let mut other = Vec::new();
    for l in &lines {
        match re_hit().captures(l) {
            // a dotted part with a space is a timestamp (`12.03.2024 10:22:33 ...`), not a file name
            Some(c) if (c[1].contains(['/', '\\']) || (c[1].contains('.') && !c[1].contains(' '))) && !c[1].starts_with(char::is_whitespace) && !c[1].contains('\u{1b}') => hits.push(Hit { file: c[1].to_string(), line: c[2].to_string(), sep: c[3].chars().next().unwrap_or(':'), text: c[4].to_string() }),
            _ => other.push((*l).to_string()),
        }
    }
    if hits.len() * 10 >= lines.len() * 7 && other.len() <= 4 {
        Some((other, hits))
    } else {
        None
    }
}

fn clip(s: &str, n: usize) -> String {
    let t = s.trim_end();
    let count = t.chars().count();
    if count <= n {
        t.to_string()
    } else {
        format!("{}…(+{} chars)", t.chars().take(n).collect::<String>(), count - n)
    }
}

/// Group hits by file. `full` adds per-file and global caps.
pub(crate) fn compact_hits(other: &[String], hits: &[Hit], full: bool, max_tokens: u64) -> String {
    let mut order: Vec<&str> = Vec::new();
    let mut by: BTreeMap<&str, Vec<&Hit>> = BTreeMap::new();
    for h in hits {
        by.entry(h.file.as_str()).or_insert_with(|| {
            order.push(h.file.as_str());
            Vec::new()
        });
        by.get_mut(h.file.as_str()).unwrap().push(h);
    }
    let per_file_cap = if full { 8 } else { usize::MAX };
    let line_clip = if full { 180 } else { 400 };
    let mut out = String::new();
    for o in other {
        out.push_str(o);
        out.push('\n');
    }
    let total_files = order.len();
    let mut shown_files = 0;
    let mut skipped_files: Vec<&str> = Vec::new();
    let mut skipped_hits = 0;
    for f in &order {
        let hs = &by[f];
        if full && estimate_tokens(&out) > max_tokens {
            skipped_files.push(f);
            skipped_hits += hs.len();
            continue;
        }
        shown_files += 1;
        out.push_str(&format!("{} ({})\n", f, if hs.len() == 1 { "1 hit".to_string() } else { format!("{} hits", hs.len()) }));
        for h in hs.iter().take(per_file_cap) {
            out.push_str(&format!("  {}{} {}\n", h.line, if h.sep == ':' { ":" } else { "-" }, clip(&h.text, line_clip).trim_start()));
        }
        if hs.len() > per_file_cap {
            let rest: Vec<&str> = hs[per_file_cap..].iter().map(|h| h.line.as_str()).take(12).collect();
            out.push_str(&format!("  … +{} more hits at lines {}{}\n", hs.len() - per_file_cap, rest.join(","), if hs.len() - per_file_cap > 12 { ",…" } else { "" }));
        }
    }
    if !skipped_files.is_empty() {
        let names: Vec<&str> = skipped_files.iter().take(10).copied().collect();
        out.push_str(&format!(
            "… {} more files with {} hits not shown ({}{}); narrow the search or use recover_output with grep …\n",
            skipped_files.len(),
            skipped_hits,
            names.join(", "),
            if skipped_files.len() > 10 { ", …" } else { "" }
        ));
    }
    let _ = (total_files, shown_files);
    out.trim_end().to_string()
}

fn split_dir(p: &str) -> (&str, &str) {
    let t = p.trim_end_matches(['/', '\\']);
    match t.rfind(['/', '\\']) {
        Some(i) => (&t[..=i], &p[i + 1..]),
        None => ("", p),
    }
}

/// Is this a list of paths, one per line?
pub(crate) fn looks_like_listing(s: &str) -> bool {
    let lines: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.len() < 15 {
        return false;
    }
    let pathish = lines.iter().filter(|l| l.len() <= 240 && !l.contains(": ") && !l.contains("  ") && {
        let slash = l.contains('/') || l.contains('\\');
        let spaces = l.matches(' ').count();
        (spaces == 0 && (slash || l.contains('.'))) || (slash && spaces <= 1)
    }).count();
    pathish * 100 >= lines.len() * 85
}

pub(crate) fn compact_listing(s: &str, full: bool) -> String {
    let mut order: Vec<String> = Vec::new();
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for l in s.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (d, n) = split_dir(l);
        let d = d.to_string();
        if !by.contains_key(&d) {
            order.push(d.clone());
        }
        by.entry(d).or_default().push(n.to_string());
    }
    // lite promises lossless-ish clean-up: it only folds the repeated directory prefix, every name stays
    let cap = if full { 12 } else { usize::MAX };
    let mut out = String::new();
    for d in &order {
        let names = &by[d];
        let dir = if d.is_empty() { "./" } else { d.as_str() };
        if names.len() <= cap {
            out.push_str(&format!("{dir}: {}\n", names.join(", ")));
        } else {
            let mut ext: BTreeMap<String, usize> = BTreeMap::new();
            for n in names {
                let e = n.rsplit_once('.').map(|(_, e)| format!(".{e}")).unwrap_or_else(|| "(none)".into());
                *ext.entry(e).or_default() += 1;
            }
            let mut ev: Vec<_> = ext.into_iter().collect();
            ev.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let exts: Vec<String> = ev.iter().take(6).map(|(e, c)| format!("{e}×{c}")).collect();
            out.push_str(&format!("{dir}: {} … +{} more ({} files: {})\n", names[..cap].join(", "), names.len() - cap, names.len(), exts.join(" ")));
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_hits_by_file_and_caps() {
        let mut s = String::new();
        for i in 1..=30 {
            s.push_str(&format!("src/engine.rs:{i}:    let value = compute_something_long({i});\n"));
        }
        for i in 1..=4 {
            s.push_str(&format!("C:\\proj\\src\\main.rs:{i}:fn main() {{}}\n"));
        }
        let (other, hits) = parse_hits(&s).unwrap();
        let out = compact_hits(&other, &hits, true, 1500);
        assert!(out.contains("src/engine.rs (30 hits)"));
        assert!(out.contains("C:\\proj\\src\\main.rs (4 hits)"));
        assert!(out.contains("+22 more hits at lines 9,10"));
        assert!(estimate_tokens(&out) < estimate_tokens(&s) / 2);
    }

    #[test]
    fn listing_groups_dirs() {
        let mut s = String::new();
        for i in 0..80 {
            s.push_str(&format!("src/components/Widget{i}.tsx\n"));
        }
        for i in 0..5 {
            s.push_str(&format!("docs/page{i}.md\n"));
        }
        assert!(looks_like_listing(&s));
        let out = compact_listing(&s, true);
        assert!(out.contains("src/components/: Widget0.tsx"));
        assert!(out.contains("+68 more (80 files: .tsx×80)"));
        assert!(out.contains("docs/: page0.md, page1.md"));
    }

    #[test]
    fn dotted_timestamps_are_not_file_hits() {
        let s: String = (0..20).map(|i| format!("12.03.2026 10:{i:02}:33 worker started job {i}\n")).collect();
        assert!(parse_hits(&s).is_none());
    }

    #[test]
    fn lite_listing_keeps_every_name() {
        let s: String = (0..80).map(|i| format!("src/components/Widget{i}.tsx\n")).collect();
        let out = compact_listing(&s, false);
        assert!(out.contains("Widget79.tsx") && !out.contains("more ("), "{out}");
    }

    #[test]
    fn prose_is_not_hits_or_listing() {
        let s = "This is a sentence.\n".repeat(30);
        assert!(parse_hits(&s).is_none());
        assert!(!looks_like_listing(&s));
    }
}
