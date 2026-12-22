//! Line-oriented compaction used for logs, command output, file reads and extracted text.
//!
//! Every output line keeps the number of the original line(s) it stands for, so elision markers can
//! name exact ranges (`lines 41-160`) that `recover_output` can fetch back verbatim.

use std::sync::OnceLock;

use regex::Regex;

use crate::tokens::estimate_tokens;

fn re_ansi() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\x{1b}\[[0-9;?]*[ -/]*[@-~]|\x{1b}\][^\x{07}\x{1b}]*(?:\x{07}|\x{1b}\\)|\x{1b}[@-Z\\-_]").unwrap())
}

fn re_important() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?i)\b(error|errors|fatal|panic|panicked|exception|traceback|fail|failed|failure|failures|warn|warning|critical|denied|refused|timeout|timed out|cannot|unresolved|undefined|segfault|hata|uyar[ıi]|ba[şs]ar[ıi]s[ıi]z)\b|^\s+at\s|^\s+File \x22|\.go:\d+|[^\d\s:]:\d+:\d+|caused by|exit (status|code):? [1-9]|npm err!|error\[E\d+\]|✗|✖|^(test result|tests?:|finished|added \d+ packages|summary|total|ran \d+)",
        )
        .unwrap()
    })
}

pub(crate) fn strip_ansi(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains('\u{1b}') {
        re_ansi().replace_all(s, "")
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

pub(crate) fn is_important(line: &str) -> bool {
    re_important().is_match(line)
}

#[derive(Debug, Clone)]
pub(crate) struct Item {
    /// First original line (1-based) this item stands for.
    pub no: usize,
    /// Last original line.
    pub to: usize,
    pub text: String,
    pub marker: bool,
}

impl Item {
    fn line(no: usize, text: String) -> Self {
        Self { no, to: no, text, marker: false }
    }
    fn marker(no: usize, to: usize, text: String) -> Self {
        Self { no, to, text, marker: true }
    }
    fn tokens(&self) -> u64 {
        estimate_tokens(&self.text) + 1
    }
}

/// Split into display lines: CRLF/CR redraws collapsed, ANSI stripped, trailing blanks trimmed.
pub(crate) fn prep(original: &str) -> Vec<Item> {
    original
        .split('\n')
        .enumerate()
        .map(|(i, raw)| {
            let mut l = raw.strip_suffix('\r').unwrap_or(raw);
            if l.contains('\r') {
                // progress redraw: only the last non-empty frame is visible
                l = l.rsplit('\r').find(|p| !p.trim().is_empty()).unwrap_or("");
            }
            let l = strip_ansi(l);
            Item::line(i + 1, l.trim_end().to_string())
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Profile {
    /// Keep error/warning-like lines (with their indented continuation) when eliding.
    pub important: bool,
    /// Fold runs of repetitive build/progress/log-level lines (`Compiling x`, `INFO ...`).
    pub fold_prefix: bool,
    /// Share of the token budget given to the start / end of the output.
    pub head_frac: f32,
    pub tail_frac: f32,
    /// Markers name the line numbers they stand for. Only true when the lines being compacted ARE the
    /// lines of the stored original (so `recover_output` start/end fetch exactly them); extracted HTML
    /// text and already-rewritten bodies use plain markers instead of misleading numbers.
    pub numbered: bool,
}

impl Profile {
    pub const LOG: Profile = Profile { important: true, fold_prefix: true, head_frac: 0.15, tail_frac: 0.30, numbered: true };
    pub const TEXT: Profile = Profile { important: false, fold_prefix: false, head_frac: 0.55, tail_frac: 0.30, numbered: true };

    /// Same profile, but markers do not cite line numbers (the lines are not the original's).
    pub const fn unnumbered(self) -> Profile {
        Profile { numbered: false, ..self }
    }
}

/// ` (lines a-b)`-style suffix, or nothing when the numbers would not match the stored original.
fn range(numbered: bool, label: &str, a: usize, b: usize) -> String {
    if numbered {
        format!(" ({label}{a}-{b})")
    } else {
        String::new()
    }
}

/// Lossless-ish clean-up: blank runs and exactly repeated lines.
pub(crate) fn tidy(items: Vec<Item>, numbered: bool) -> Vec<Item> {
    // 1. blank runs -> one blank; no leading blanks
    let mut a: Vec<Item> = Vec::with_capacity(items.len());
    for it in items {
        if it.text.is_empty() && a.last().map(|l| l.text.is_empty()).unwrap_or(true) {
            continue;
        }
        a.push(it);
    }
    while a.last().map(|l| l.text.is_empty()).unwrap_or(false) {
        a.pop();
    }
    // 2. repeated identical lines
    let mut out: Vec<Item> = Vec::with_capacity(a.len());
    let mut i = 0;
    while i < a.len() {
        let mut j = i + 1;
        while j < a.len() && !a[i].text.is_empty() && a[j].text == a[i].text && !a[i].marker {
            j += 1;
        }
        let run = j - i;
        out.push(a[i].clone());
        if run >= 3 {
            let last = a[j - 1].to;
            let r = if numbered { format!(", lines {}-{}", a[i + 1].no, last) } else { String::new() };
            out.push(Item::marker(a[i].to + 1, last, format!("(line above repeated {} more times{r})", run - 1)));
        } else {
            out.extend(a[i + 1..j].iter().cloned());
        }
        i = j;
    }
    out
}

/// Words that open repetitive, low-information lines (build steps, progress, log levels, test names).
/// Folding is limited to these so that ordinary prose and code are never summarised away.
const FOLDABLE: &[&str] = &[
    "compiling", "downloaded", "downloading", "fetching", "installing", "updating", "checking", "building", "fresh", "resolving", "unpacking", "extracting",
    "collecting", "requirement", "copying", "pulling", "waiting", "linking", "preparing", "get:", "hit:", "ign:", "reading", "selecting", "setting", "processing",
    "npm", "info", "debug", "trace", "test", "pass", "get", "post", "put", "delete", "head", "ok", "retrying", "uploading", "added", "removed", "created",
    "[info]", "[debug]", "[trace]", "info:", "debug:", "trace:", "step", "running",
];

fn first_word(s: &str) -> Option<&str> {
    let w = s.split_whitespace().next()?;
    if w.len() <= 20 && FOLDABLE.contains(&w.to_ascii_lowercase().as_str()) {
        Some(w)
    } else {
        None
    }
}

/// Fold runs (>= 6) of non-important lines sharing a foldable first word into first + marker + last.
pub(crate) fn fold_prefixes(items: Vec<Item>, numbered: bool) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    let mut i = 0;
    while i < items.len() {
        let key = if items[i].marker || is_important(&items[i].text) { None } else { first_word(items[i].text.trim_start()) };
        let Some(key) = key else {
            out.push(items[i].clone());
            i += 1;
            continue;
        };
        let mut j = i + 1;
        while j < items.len() && !items[j].marker && !is_important(&items[j].text) && first_word(items[j].text.trim_start()).map(|k| k.eq_ignore_ascii_case(key)).unwrap_or(false) {
            j += 1;
        }
        let run = j - i;
        if run >= 6 {
            let mut names: Vec<&str> = Vec::new();
            for it in &items[i + 1..j - 1] {
                if let Some(n) = it.text.split_whitespace().nth(1) {
                    if n.len() <= 28 && names.len() < 8 {
                        names.push(n);
                    }
                }
            }
            let more = (run - 2).saturating_sub(names.len());
            let list = if names.is_empty() {
                String::new()
            } else {
                format!(" [{}{}]", names.join(", "), if more > 0 { format!(", +{more}") } else { String::new() })
            };
            out.push(items[i].clone());
            out.push(Item::marker(items[i + 1].no, items[j - 2].to, format!("… {} more \"{}\" lines{}{} …", run - 2, key, list, range(numbered, "lines ", items[i + 1].no, items[j - 2].to))));
            out.push(items[j - 1].clone());
        } else {
            out.extend(items[i..j].iter().cloned());
        }
        i = j;
    }
    out
}

fn is_continuation(s: &str) -> bool {
    let t = s.trim_start();
    !s.is_empty() && (s.starts_with(char::is_whitespace) || t.starts_with('|') || t.starts_with('=') || t.starts_with("-->") || t.starts_with("help:") || t.starts_with("note:"))
}

fn is_important_start(s: &str) -> bool {
    // a new error/warning header starts its own block
    is_important(s) && !s.starts_with(char::is_whitespace)
}

/// Keep within `max_tokens`: head, tail, then important blocks; elided runs become markers.
pub(crate) fn budget(items: Vec<Item>, max_tokens: u64, p: Profile) -> Vec<Item> {
    let total: u64 = items.iter().map(Item::tokens).sum();
    if total <= max_tokens || items.len() < 8 {
        return items;
    }
    let n = items.len();
    let mut keep = vec![false; n];
    let costs: Vec<u64> = items.iter().map(Item::tokens).collect();
    let mut used = 0u64;

    // head
    let head_cap = (max_tokens as f32 * p.head_frac) as u64;
    let mut i = 0;
    while i < n && used + costs[i] <= head_cap.max(1) {
        keep[i] = true;
        used += costs[i];
        i += 1;
    }
    // tail
    let tail_cap = (max_tokens as f32 * p.tail_frac) as u64;
    let mut t = 0u64;
    let mut k = n;
    while k > i && t + costs[k - 1] <= tail_cap.max(1) {
        k -= 1;
        keep[k] = true;
        t += costs[k];
    }
    used += t;

    // important blocks in the middle
    if p.important {
        let mut blocks: Vec<(usize, usize, u64)> = Vec::new(); // (start, end exclusive, cost)
        let mut m = i;
        while m < k {
            if !items[m].marker && !keep[m] && is_important(&items[m].text) {
                let mut e = m + 1;
                while e < k && e - m <= 8 && is_continuation(&items[e].text) && !is_important_start(&items[e].text) {
                    e += 1;
                }
                blocks.push((m, e, costs[m..e].iter().sum()));
                m = e;
            } else {
                m += 1;
            }
        }
        let cap = max_tokens.saturating_sub(used + 40);
        let all: u64 = blocks.iter().map(|b| b.2).sum();
        if all <= cap {
            for (s, e, _) in &blocks {
                keep[*s..*e].iter_mut().for_each(|x| *x = true);
            }
        } else {
            // first half of the capacity from the earliest blocks, second half from the latest
            let mut left = cap / 2;
            for (s, e, c) in &blocks {
                if *c <= left {
                    keep[*s..*e].iter_mut().for_each(|x| *x = true);
                    left -= c;
                } else {
                    break;
                }
            }
            let mut right = cap - cap / 2;
            for (s, e, c) in blocks.iter().rev() {
                if keep[*s] {
                    continue;
                }
                if *c <= right {
                    keep[*s..*e].iter_mut().for_each(|x| *x = true);
                    right -= c;
                } else {
                    break;
                }
            }
        }
    }

    // render with markers for dropped runs
    let mut out: Vec<Item> = Vec::new();
    let mut m = 0;
    while m < n {
        if keep[m] {
            out.push(items[m].clone());
            m += 1;
            continue;
        }
        let s = m;
        while m < n && !keep[m] {
            m += 1;
        }
        let (a, b) = (items[s].no, items[m - 1].to);
        let dropped_lines = items[s..m].iter().map(|x| x.to - x.no + 1).sum::<usize>();
        out.push(Item::marker(a, b, format!("… {} lines elided{} …", dropped_lines, range(p.numbered, "original lines ", a, b))));
    }
    out
}

pub(crate) fn render(items: &[Item]) -> String {
    let mut s = String::with_capacity(items.iter().map(|i| i.text.len() + 1).sum());
    for (k, it) in items.iter().enumerate() {
        if k > 0 {
            s.push('\n');
        }
        s.push_str(&it.text);
    }
    s
}

/// Full pipeline for line-based content.
pub(crate) fn compact_lines(original: &str, full: bool, max_tokens: u64, p: Profile) -> String {
    let mut items = tidy(prep(original), p.numbered);
    if full {
        if p.fold_prefix {
            items = fold_prefixes(items, p.numbered);
        }
        items = clip_long_lines(items, max_tokens, p.numbered);
        items = budget(items, max_tokens, p);
        // scattered important lines each bring their own marker; if that still blows the budget,
        // elide again (markers keep their original ranges, so numbers stay exact)
        if items.iter().map(Item::tokens).sum::<u64>() > max_tokens.saturating_mul(2) {
            items = budget(items, max_tokens / 2, p);
        }
    }
    render(&items)
}

/// Over-budget output with huge single lines (minified bundles, one-line dumps) cannot be helped by
/// line elision alone: clip each such line to head + tail. Only used for logs and text, never for
/// file contents that must stay byte-exact.
fn clip_long_lines(items: Vec<Item>, max_tokens: u64, numbered: bool) -> Vec<Item> {
    let total: u64 = items.iter().map(Item::tokens).sum();
    if total <= max_tokens {
        return items;
    }
    let cap_tokens = (max_tokens / 3).max(80);
    // ~3 chars per token keeps the clipped line safely inside the cap
    let keep_chars = (cap_tokens as usize).saturating_mul(3);
    items
        .into_iter()
        .map(|it| {
            if it.marker || it.tokens() <= cap_tokens {
                return it;
            }
            let count = it.text.chars().count();
            if count <= keep_chars + 40 {
                return it;
            }
            let head_n = keep_chars * 2 / 3;
            let tail_n = keep_chars - head_n;
            let head: String = it.text.chars().take(head_n).collect();
            let tail: String = it.text.chars().skip(count - tail_n).collect();
            let hint = if numbered && it.no == it.to { format!("; full line: recover_output start={0} end={0}", it.no) } else { String::new() };
            Item { text: format!("{head} …(+{} chars{hint})… {tail}", count - head_n - tail_n), ..it }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_not_error_locations() {
        assert!(!is_important("2026-12-22 10:22:33 INFO started worker"));
        assert!(!is_important("2026-12-22T10:22:33Z served /api in 3ms"));
        assert!(is_important("  --> src/main.rs:3:5"));
        assert!(is_important("app/models.py:120:4: E501 line too long"));
        assert!(is_important("2026-12-22 10:22:33 ERROR boom"));
    }

    #[test]
    fn ansi_cr_and_blank_cleanup() {
        let raw = "\u{1b}[32mok\u{1b}[0m  \n\n\n\nprogress 10%\rprogress 100%\n";
        let out = compact_lines(raw, false, 0, Profile::LOG);
        assert_eq!(out, "ok\n\nprogress 100%");
    }

    #[test]
    fn repeated_lines_collapse() {
        let raw = "a\nretry\nretry\nretry\nretry\nretry\nz";
        let out = compact_lines(raw, false, 0, Profile::LOG);
        assert!(out.contains("repeated 4 more times, lines 3-6"), "{out}");
        assert_eq!(out.lines().count(), 4);
    }

    #[test]
    fn prefix_fold_lists_names() {
        let mut raw = String::new();
        for c in ["serde", "tokio", "regex", "bytes", "futures", "anyhow", "axum", "tower"] {
            raw.push_str(&format!("   Compiling {c} v1.0.0\n"));
        }
        raw.push_str("error[E0308]: mismatched types\n  --> src/main.rs:3:5\nFinished\n");
        let out = compact_lines(&raw, true, 10_000, Profile::LOG);
        assert!(out.contains("more \"Compiling\" lines"), "{out}");
        assert!(out.contains("tokio"));
        assert!(out.contains("error[E0308]"));
    }

    #[test]
    fn prose_is_never_folded() {
        let raw: String = (0..40).map(|i| format!("Sentence number {i} says something unique.\n")).collect();
        let out = compact_lines(&raw, true, 100_000, Profile::TEXT);
        assert_eq!(out.lines().count(), 40);
    }

    #[test]
    fn budget_keeps_errors_head_tail() {
        let mut raw = String::from("HEAD LINE\n");
        for i in 0..400 {
            raw.push_str(&format!("INFO processed item number {i} without any problem at all\n"));
            if i == 200 {
                raw.push_str("ERROR: database connection refused at host db1\n  at connect (db.js:10:5)\n");
            }
        }
        raw.push_str("TAIL LINE\n");
        let out = compact_lines(&raw, true, 600, Profile::LOG);
        assert!(out.contains("HEAD LINE") && out.contains("TAIL LINE"));
        assert!(out.contains("connection refused") && out.contains("db.js:10:5"));
        assert!(out.contains("elided") || out.contains("more \"INFO\" lines"), "{out}");
        assert!(estimate_tokens(&out) < 800);
    }

    #[test]
    fn unnumbered_markers_cite_no_lines() {
        let raw: String = (0..400).map(|i| format!("paragraph {i} of extracted page text goes here\n")).collect();
        let out = compact_lines(&raw, true, 300, Profile::TEXT.unnumbered());
        assert!(out.contains("lines elided"), "{out}");
        assert!(!out.contains("original lines"), "{out}");
        let rep = compact_lines("a\nx\nx\nx\nx\nb", false, 0, Profile::TEXT.unnumbered());
        assert!(rep.contains("repeated 3 more times)") && !rep.contains("lines 3-5"), "{rep}");
    }

    #[test]
    fn huge_single_lines_are_clipped_in_full_mode() {
        let line = "abcdefgh ".repeat(20_000);
        let raw = format!("start\n{line}\nend\n");
        let out = compact_lines(&raw, true, 600, Profile::TEXT);
        assert!(estimate_tokens(&out) < 1200, "{}", estimate_tokens(&out));
        assert!(out.contains("recover_output start=2 end=2") && out.starts_with("start") && out.ends_with("end"), "{}", &out[..200]);
        // lite mode never clips
        assert!(!compact_lines(&raw, false, 600, Profile::TEXT).contains("chars; full line"));
    }

    #[test]
    fn scattered_errors_still_fit_and_keep_exact_ranges() {
        let mut raw = String::new();
        for i in 0..3000 {
            if i % 7 == 3 {
                raw.push_str(&format!("ERROR job {i} failed\n"));
            } else {
                raw.push_str(&format!("routine line {i} nothing to see\n"));
            }
        }
        let out = compact_lines(&raw, true, 600, Profile::LOG);
        assert!(estimate_tokens(&out) <= 1300, "{}", estimate_tokens(&out));
        // every cited range must map back to the original lines
        let orig: Vec<&str> = raw.split('\n').collect();
        let re = Regex::new(r"original lines (\d+)-(\d+)").unwrap();
        let mut n = 0;
        for c in re.captures_iter(&out) {
            let (a, b): (usize, usize) = (c[1].parse().unwrap(), c[2].parse().unwrap());
            assert!(a >= 1 && a <= b && b <= orig.len());
            n += 1;
        }
        assert!(n > 0);
        for l in out.lines().filter(|l| !l.starts_with('…')) {
            assert!(orig.contains(&l), "kept line not verbatim: {l}");
        }
    }
}
