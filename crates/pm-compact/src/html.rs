//! HTML -> readable text (headings, lists, links, tables kept as light markup; scripts, styles,
//! navigation, footers and tags dropped). Regex based: no HTML parser dependency.

use std::sync::OnceLock;

use regex::Regex;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static R: OnceLock<Regex> = OnceLock::new();
            R.get_or_init(|| Regex::new($pat).unwrap())
        }
    };
}

re!(re_drop, r"(?is)<!--.*?-->|<script\b.*?</script\s*>|<style\b.*?</style\s*>|<noscript\b.*?</noscript\s*>|<svg\b.*?</svg\s*>|<nav\b.*?</nav\s*>|<footer\b.*?</footer\s*>|<aside\b.*?</aside\s*>|<template\b.*?</template\s*>|<iframe\b.*?</iframe\s*>|<head\b.*?</head\s*>");
re!(re_title, r"(?is)<title[^>]*>(.*?)</title\s*>");
re!(re_heading, r"(?is)<h([1-6])\b[^>]*>(.*?)</h[1-6]\s*>");
re!(re_link, r#"(?is)<a\b[^>]*?href\s*=\s*["']([^"']*)["'][^>]*>(.*?)</a\s*>"#);
re!(re_img, r#"(?is)<img\b[^>]*?alt\s*=\s*["']([^"']+)["'][^>]*>"#);
re!(re_li, r"(?is)<li\b[^>]*>");
re!(re_cell, r"(?is)</?(?:td|th)\b[^>]*>");
re!(re_block, r"(?is)</?(?:p|div|section|article|br|tr|ul|ol|table|thead|tbody|pre|blockquote|main|header|form|figure|figcaption|dl|dt|dd|hr|details|summary)\b[^>]*>");
re!(re_tag, r"(?s)<[^>]*>");
re!(re_ws, r"[ \t\x{a0}]+");
re!(re_entity, r"&(#x[0-9a-fA-F]+|#[0-9]+|[a-zA-Z]+);");

pub(crate) fn looks_like_html(s: &str) -> bool {
    let head: String = s.chars().take(3000).collect::<String>().to_lowercase();
    if head.contains("<!doctype html") || head.contains("<html") || head.contains("<body") {
        return true;
    }
    let tags = head.matches("</").count();
    tags >= 8 && head.matches('<').count() * 25 > head.len().min(3000) / 10 && (head.contains("<div") || head.contains("<p>") || head.contains("<p "))
}

fn decode_entities(s: &str) -> String {
    re_entity()
        .replace_all(s, |c: &regex::Captures| {
            let e = &c[1];
            let ch = if let Some(h) = e.strip_prefix("#x") {
                u32::from_str_radix(h, 16).ok().and_then(char::from_u32)
            } else if let Some(d) = e.strip_prefix('#') {
                d.parse::<u32>().ok().and_then(char::from_u32)
            } else {
                match e {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    "copy" => Some('©'),
                    "hellip" => Some('…'),
                    "mdash" => Some('—'),
                    "ndash" => Some('–'),
                    "rsquo" | "lsquo" => Some('\''),
                    "rdquo" | "ldquo" => Some('"'),
                    "laquo" => Some('«'),
                    "raquo" => Some('»'),
                    _ => None,
                }
            };
            ch.map(|c| c.to_string()).unwrap_or_else(|| c[0].to_string())
        })
        .into_owned()
}

/// Convert to text. Line structure is created from block tags; blank runs are tidied later.
pub(crate) fn to_text(html: &str) -> String {
    let title = re_title().captures(html).map(|c| c[1].trim().to_string());
    let s = re_drop().replace_all(html, "");
    let s = re_heading().replace_all(&s, |c: &regex::Captures| format!("\n\n{} {}\n", "#".repeat(c[1].parse::<usize>().unwrap_or(2)), re_tag().replace_all(&c[2], "").trim()));
    let s = re_link().replace_all(&s, |c: &regex::Captures| {
        let text = re_tag().replace_all(&c[2], "");
        let text = text.trim();
        let href = c[1].trim();
        if text.is_empty() {
            String::new()
        } else if href.starts_with("http") && href.len() <= 90 && !text.starts_with("http") {
            format!("{text} ({href})")
        } else {
            text.to_string()
        }
    });
    let s = re_img().replace_all(&s, "[$1]");
    let s = re_li().replace_all(&s, "\n- ");
    let s = re_cell().replace_all(&s, " | ");
    let s = re_block().replace_all(&s, "\n");
    let s = re_tag().replace_all(&s, "");
    let s = decode_entities(&s);
    let mut out = String::new();
    if let Some(t) = title {
        let t = decode_entities(&re_tag().replace_all(&t, ""));
        if !t.trim().is_empty() {
            out.push_str("Title: ");
            out.push_str(re_ws().replace_all(t.trim(), " ").as_ref());
            out.push('\n');
        }
    }
    for line in s.lines() {
        let l = re_ws().replace_all(line, " ");
        let l = l.trim().trim_matches('|').trim();
        out.push_str(l);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_text_structure() {
        let h = r#"<!doctype html><html><head><title>Docs &amp; API</title><style>.a{color:red}</style></head>
<body><nav><a href="/">Home</a></nav><script>var x=1;</script>
<h1>Install</h1><p>Run <code>cargo add foo</code> now.</p><ul><li>One</li><li><a href="https://example.com/x">Two</a></li></ul>
<table><tr><td>a</td><td>b</td></tr></table><footer>copyright</footer></body></html>"#;
        assert!(looks_like_html(h));
        let t = to_text(h);
        assert!(t.contains("Title: Docs & API"));
        assert!(t.contains("# Install"));
        assert!(t.contains("Run cargo add foo now."));
        assert!(t.contains("- Two (https://example.com/x)"));
        assert!(!t.contains("var x") && !t.contains("color:red") && !t.contains("copyright") && !t.contains("Home"));
    }
}
