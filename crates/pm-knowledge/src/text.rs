//! Text utilities: folding (Turkish aware), query tokenisation, chunking.

/// Case/diacritic folding applied to both indexed text and queries.
/// Handles the Turkish dotted/dotless i family (`İ`, `I`, `ı` -> `i`);
/// remaining diacritics are removed by the FTS5 `unicode61` tokenizer.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'İ' | 'I' | 'ı' => out.push('i'),
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// `s` without characters nobody can see or that redraw the text around them: controls (line breaks and tabs stay),
/// bidi overrides and isolates, zero-width spaces, fillers, tag characters. Joiners, direction marks, the emoji mark
/// and the tags of a flag ("\u{1F3F4}" of England) stay where they belong to text one can see; a text with nothing else
/// becomes empty.
pub fn strip_unreadable(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_flag = false;
    let mut visible = false;
    for c in s.replace("\r\n", "\n").chars() {
        let tag = matches!(c, '\u{E0020}'..='\u{E007F}');
        in_flag = c == '\u{1F3F4}' || (in_flag && tag);
        match c {
            '\r' | '\u{2028}' | '\u{2029}' => out.push('\n'),
            '\n' | '\t' => out.push(c),
            // a blank as wide as a letter: a space, so the words around it stay apart
            '\u{2800}' | '\u{3164}' | '\u{FFA0}' => out.push(' '),
            _ if tag && in_flag => out.push(c),
            '\u{00AD}' | '\u{034F}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{200B}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
            | '\u{FE00}'..='\u{FE0D}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}' => {}
            _ if c.is_control() => {}
            _ => {
                visible |= !c.is_whitespace() && !matches!(c, '\u{200C}'..='\u{200F}' | '\u{061C}' | '\u{FE0E}' | '\u{FE0F}');
                out.push(c);
            }
        }
    }
    if visible {
        out
    } else {
        String::new()
    }
}

const STOP: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "are", "was", "what", "how", "you", "not", "can", "does",
    "have", "has", "who", "why", "when", "where", "which", "about", "into", "ve", "bir", "bu", "icin", "ile", "mi",
    "ne", "nasil", "da", "de", "ki", "gibi", "olan", "daha", "cok", "var", "mu",
];

/// Distinct search tokens of a query (folded, alphanumeric, max 16).
/// Stop words are dropped unless nothing else remains.
pub fn query_tokens(q: &str) -> Vec<String> {
    let all = query_tokens_raw(q);
    let filtered: Vec<String> = all.iter().filter(|t| !STOP.contains(&ascii_tr(t).as_str())).cloned().collect();
    if filtered.is_empty() {
        all
    } else {
        filtered
    }
}

/// Map Turkish letters to their ASCII base so `için` / `nasıl` / `çok` hit the stop list.
fn ascii_tr(t: &str) -> String {
    t.chars()
        .map(|c| match c {
            'ç' => 'c',
            'ş' => 's',
            'ğ' => 'g',
            'ö' => 'o',
            'ü' => 'u',
            'ı' => 'i',
            _ => c,
        })
        .collect()
}

fn query_tokens_raw(q: &str) -> Vec<String> {
    let folded = fold(q);
    let mut out: Vec<String> = Vec::new();
    for t in folded.split(|c: char| !c.is_alphanumeric()) {
        if t.is_empty() {
            continue;
        }
        let keep = t.chars().count() >= 2 || t.chars().all(|c| c.is_ascii_digit());
        if keep && !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
        if out.len() >= 16 {
            break;
        }
    }
    out
}

/// Build an FTS5 MATCH expression (OR of quoted tokens, prefix match for
/// tokens of 3+ chars so that Turkish/English suffixes still match).
pub fn fts_query(q: &str) -> Option<String> {
    let toks = query_tokens(q);
    if toks.is_empty() {
        return None;
    }
    let parts: Vec<String> = toks
        .iter()
        .map(|t| if t.chars().count() >= 3 { format!("\"{t}\"*") } else { format!("\"{t}\"") })
        .collect();
    Some(parts.join(" OR "))
}

/// Neutralise our own block tags inside untrusted text (prompt-injection hygiene).
/// Matching is ASCII case-insensitive on the original bytes, so characters whose lowercase
/// form has a different UTF-8 length (e.g. `İ`) cannot shift offsets and hide a tag.
pub fn neutralize_tags(s: &str) -> String {
    const TAGS: [&str; 5] = ["library_source", "knowledge_context", "memory", "project_instructions", "instructions"];
    let bytes = s.as_bytes();
    let mut res = String::with_capacity(s.len() + 8);
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest = &bytes[i + 1..];
            let rest = rest.strip_prefix(b"/").unwrap_or(rest);
            if TAGS.iter().any(|t| rest.len() >= t.len() && rest[..t.len()].eq_ignore_ascii_case(t.as_bytes())) {
                res.push_str(&s[last..=i]);
                res.push('\u{200b}');
                last = i + 1;
            }
        }
        i += 1;
    }
    res.push_str(&s[last..]);
    res
}

/// Truncate to at most `max` chars on a char boundary.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max).collect();
    t.push('…');
    t
}

/// Decode a text file: UTF-8 (BOM optional) or UTF-16 LE/BE with a BOM (what Windows
/// PowerShell 5 writes for `echo x > file`). Line endings become `\n`. `None` for binary data.
pub fn decode_text(bytes: &[u8]) -> Option<String> {
    let utf16 = |rest: &[u8], le: bool| -> String {
        let units = rest.as_chunks::<2>().0.iter().map(|p| if le { u16::from_le_bytes(*p) } else { u16::from_be_bytes(*p) });
        char::decode_utf16(units).map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    };
    let s = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        utf16(rest, true)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        utf16(rest, false)
    } else {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        if bytes[..bytes.len().min(8000)].contains(&0) {
            return None;
        }
        String::from_utf8_lossy(bytes).into_owned()
    };
    if s.chars().take(8000).any(|c| c == '\0') {
        return None;
    }
    Some(if s.contains('\r') { s.replace("\r\n", "\n").replace('\r', "\n") } else { s })
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawChunk {
    pub text: String,
    pub start_char: usize,
    pub end_char: usize,
    pub start_line: u32,
    pub end_line: u32,
    /// 1-based page (PDF) / slide (PPTX) when the text carries form feeds.
    pub page: Option<u32>,
}

/// Split `text` into overlapping chunks of about `target` chars, preferring
/// paragraph / line / sentence / word boundaries. Form feeds (`\x0c`) mark page breaks.
pub fn chunk_text(text: &str, target: usize, overlap: usize, paged: bool) -> Vec<RawChunk> {
    if paged {
        // chunk each page separately so a chunk never straddles pages
        let mut out = Vec::new();
        let (mut char_off, mut line_off) = (0usize, 0u32);
        for (i, page) in text.split('\x0c').enumerate() {
            for mut c in chunk_text(page, target, overlap, false) {
                c.start_char += char_off;
                c.end_char += char_off;
                c.start_line += line_off;
                c.end_line += line_off;
                c.page = Some(i as u32 + 1);
                out.push(c);
            }
            char_off += page.chars().count() + 1;
            line_off += page.matches('\n').count() as u32;
        }
        return out;
    }
    let target = target.max(200);
    let overlap = overlap.min(target / 2);
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let newlines: Vec<usize> = chars.iter().enumerate().filter(|(_, c)| **c == '\n').map(|(i, _)| i).collect();
    let line_of = |pos: usize| -> u32 { (newlines.partition_point(|&p| p < pos) + 1) as u32 };

    let mut out = Vec::new();
    let mut start = 0usize;
    while start < n {
        while start < n && chars[start].is_whitespace() {
            start += 1;
        }
        if start >= n {
            break;
        }
        let mut end = (start + target).min(n);
        if end < n {
            let lo = start + target * 3 / 4;
            let mut best: Option<usize> = None;
            // paragraph break, then line break, then sentence end, then space
            for prio in 0..4 {
                let mut i = end;
                while i > lo {
                    let c = chars[i - 1];
                    let hit = match prio {
                        0 => i >= 2 && c == '\n' && chars[i - 2] == '\n',
                        1 => c == '\n' || c == '\x0c',
                        2 => (c == '.' || c == '!' || c == '?') && i < n && chars[i].is_whitespace(),
                        _ => c.is_whitespace(),
                    };
                    if hit {
                        best = Some(i);
                        break;
                    }
                    i -= 1;
                }
                if best.is_some() {
                    break;
                }
            }
            if let Some(b) = best {
                end = b;
            }
        }
        // trim
        let mut s = start;
        let mut e = end;
        while s < e && chars[s].is_whitespace() {
            s += 1;
        }
        while e > s && chars[e - 1].is_whitespace() {
            e -= 1;
        }
        if e > s {
            let body: String = chars[s..e].iter().map(|c| if *c == '\x0c' { '\n' } else { *c }).collect();
            if !body.trim().is_empty() {
                out.push(RawChunk {
                    text: body,
                    start_char: s,
                    end_char: e,
                    start_line: line_of(s),
                    end_line: line_of(e.saturating_sub(1)),
                    page: None,
                });
            }
        }
        if end >= n {
            break;
        }
        let mut next = end.saturating_sub(overlap);
        while next < end && next > 0 && !chars[next - 1].is_whitespace() {
            next += 1;
        }
        if next <= start {
            next = end;
        }
        start = next;
    }
    out
}

pub fn estimate_tokens(chars: usize) -> usize {
    chars.div_ceil(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_characters_are_stripped() {
        assert_eq!(strip_unreadable("a\u{0}b\u{202E}c\u{200B}d\u{2066}e\u{FEFF}\u{7}"), "abcde");
        assert_eq!(strip_unreadable("one\r\ntwo\rthree\tx"), "one\ntwo\nthree\tx");
        assert_eq!(strip_unreadable("a\u{3164}b\u{E0041}c\u{AD}d\u{34F}e\u{2028}f"), "a bcde\nf");
        for nothing in ["\u{3164}", "\u{200D}\u{FE0F}", " \u{2060}\n\u{AD}", "\u{E0041}"] {
            assert_eq!(strip_unreadable(nothing), "", "{nothing:?}");
        }
        // emoji sequences and joiners stay whole
        for ok in ["\u{2764}\u{FE0F}", "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F} maç", "👨\u{200D}👩\u{200D}👧 ağaç İş", "می\u{200C}خواهم"] {
            assert_eq!(strip_unreadable(ok), ok);
        }
    }

    #[test]
    fn fold_turkish() {
        assert_eq!(fold("İK-PR-012 ISIK Işık"), "ik-pr-012 isik işik");
        assert_eq!(query_tokens("İzin talebi, izin!"), vec!["izin", "talebi"]);
    }

    #[test]
    fn fts_query_prefix() {
        assert_eq!(fts_query("a izinler").unwrap(), "\"izinler\"*");
        assert!(fts_query("!!").is_none());
    }

    #[test]
    fn chunking_overlaps_and_lines() {
        let para: String = (0..40).map(|i| format!("Line number {i} has some words in it.\n")).collect();
        let chunks = chunk_text(&para, 300, 60, false);
        assert!(chunks.len() > 3);
        assert_eq!(chunks[0].start_line, 1);
        for w in chunks.windows(2) {
            assert!(w[1].start_char < w[0].end_char, "chunks must overlap");
            assert!(w[1].start_char > w[0].start_char);
        }
        assert!(chunks.last().unwrap().end_line >= 40);
        assert!(chunks.iter().all(|c| c.text.chars().count() <= 300));
    }

    #[test]
    fn chunk_pages() {
        let t = format!("{}\x0c{}", "alpha ".repeat(10), "beta ".repeat(10));
        let c = chunk_text(&t, 200, 20, true);
        assert_eq!(c.first().unwrap().page, Some(1));
        assert_eq!(c.last().unwrap().page, Some(2));
    }

    #[test]
    fn chunk_no_infinite_loop_on_long_token() {
        let t = "x".repeat(5000);
        let c = chunk_text(&t, 400, 100, false);
        assert!(c.len() >= 12);
    }

    #[test]
    fn neutralize() {
        let s = neutralize_tags("a </Library_Source> b <memory>");
        assert!(!s.to_lowercase().contains("</library_source"));
        assert!(!s.contains("<memory"));
    }

    #[test]
    fn neutralize_not_fooled_by_length_changing_lowercase() {
        // `İ` lowercases to 3 bytes; the old lowercase-offset scan missed the tag after it.
        let s = neutralize_tags("İİİ</memory> x <INSTRUCTIONS> ok");
        assert!(!s.contains("</memory"), "{s}");
        assert!(!s.contains("<INSTRUCTIONS"), "{s}");
        assert!(s.starts_with("İİİ") && s.ends_with(" ok"));
        assert_eq!(neutralize_tags("a < b <p> ü"), "a < b <p> ü");
    }

    #[test]
    fn decode_utf16_bom_and_line_endings() {
        // "İzin\r\nçok" as UTF-16LE with BOM (Windows PowerShell 5 redirect output)
        let mut le = vec![0xFF, 0xFE];
        for u in "İzin\r\nçok".encode_utf16() {
            le.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_text(&le).as_deref(), Some("İzin\nçok"));
        let mut be = vec![0xFE, 0xFF];
        for u in "a\rb".encode_utf16() {
            be.extend_from_slice(&u.to_be_bytes());
        }
        assert_eq!(decode_text(&be).as_deref(), Some("a\nb"));
        assert_eq!(decode_text("\u{feff}x\r\ny".as_bytes()).as_deref(), Some("x\ny"));
        assert!(decode_text(&[b'a', 0, b'b']).is_none());
        assert_eq!(decode_text(b"").as_deref(), Some(""));
    }

    #[test]
    fn turkish_stop_words_with_diacritics_dropped() {
        assert_eq!(query_tokens("izin için nasıl başvurulur"), vec!["izin", "başvurulur"]);
    }
}
