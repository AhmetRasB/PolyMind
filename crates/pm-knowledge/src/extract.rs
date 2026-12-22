//! File -> plain text extraction (txt/md/code, pdf, docx, pptx, html).

use std::io::{Cursor, Read};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Text,
    Pdf,
    Docx,
    Pptx,
    Html,
}

pub struct Extracted {
    pub text: String,
    pub kind: FileKind,
    /// Text carries `\x0c` page/slide separators.
    pub paged: bool,
}

const TEXT_EXTS: &[&str] = &[
    "txt", "md", "markdown", "mdx", "rst", "org", "adoc", "csv", "tsv", "json", "jsonl", "yaml", "yml", "toml", "xml",
    "ini", "cfg", "conf", "env", "log", "rs", "py", "js", "mjs", "cjs", "ts", "tsx", "jsx", "go", "java", "kt", "kts",
    "c", "h", "cc", "cpp", "hpp", "cs", "rb", "php", "swift", "sh", "bash", "zsh", "ps1", "bat", "cmd", "sql", "css",
    "scss", "less", "lua", "dart", "scala", "r", "pl", "ex", "exs", "erl", "hs", "ml", "clj", "vue", "svelte", "tex",
    "gradle", "proto", "graphql", "tf", "razor", "cshtml", "vb", "fs", "m", "mm",
];
const TEXT_NAMES: &[&str] = &["readme", "license", "makefile", "dockerfile", "changelog", "notice", "authors"];

pub fn classify(path: &Path) -> Option<FileKind> {
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf") => Some(FileKind::Pdf),
        Some("docx") => Some(FileKind::Docx),
        Some("pptx") => Some(FileKind::Pptx),
        Some("html") | Some("htm") | Some("xhtml") => Some(FileKind::Html),
        Some(e) if TEXT_EXTS.contains(&e) => Some(FileKind::Text),
        None => {
            let n = path.file_name()?.to_str()?.to_ascii_lowercase();
            TEXT_NAMES.contains(&n.as_str()).then_some(FileKind::Text)
        }
        _ => None,
    }
}

pub fn extract_file(path: &Path, max_bytes: u64) -> Result<(Extracted, Vec<u8>), String> {
    let kind = classify(path).ok_or_else(|| "unsupported file type".to_string())?;
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot stat: {e}"))?;
    if meta.len() > max_bytes {
        return Err(format!("file too large ({} bytes, limit {max_bytes})", meta.len()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read: {e}"))?;
    let ex = extract_bytes(&bytes, kind)?;
    Ok((ex, bytes))
}

pub fn extract_bytes(bytes: &[u8], kind: FileKind) -> Result<Extracted, String> {
    let (text, paged) = match kind {
        FileKind::Text => (extract_plain(bytes)?, false),
        FileKind::Html => (extract_html(bytes)?, false),
        FileKind::Pdf => (guarded(|| extract_pdf(bytes))?, true),
        FileKind::Docx => (guarded(|| extract_docx(bytes))?, false),
        FileKind::Pptx => (guarded(|| extract_pptx(bytes))?, true),
    };
    if text.chars().all(|c| c.is_whitespace()) {
        return Err(match kind {
            FileKind::Pdf => "no extractable text (scanned or image-only PDF?)".into(),
            _ => "no text content".into(),
        });
    }
    Ok(Extracted { text, kind, paged })
}

/// Parsers of untrusted formats must not take the process down.
fn guarded<F: FnOnce() -> Result<String, String> + std::panic::UnwindSafe>(f: F) -> Result<String, String> {
    match std::panic::catch_unwind(f) {
        Ok(r) => r,
        Err(_) => Err("parser crashed on malformed input".into()),
    }
}

fn extract_plain(bytes: &[u8]) -> Result<String, String> {
    crate::text::decode_text(bytes).ok_or_else(|| "binary file".to_string())
}

fn extract_html(bytes: &[u8]) -> Result<String, String> {
    html2text::from_read(Cursor::new(bytes), 120).map_err(|e| format!("html: {e}"))
}

fn extract_pdf(bytes: &[u8]) -> Result<String, String> {
    let doc = lopdf::Document::load_mem(bytes).map_err(|e| format!("pdf: {e}"))?;
    if doc.is_encrypted() {
        return Err("encrypted PDF".into());
    }
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    let mut out = String::new();
    for (i, p) in pages.iter().enumerate() {
        if i > 0 {
            out.push('\x0c');
        }
        if let Ok(t) = doc.extract_text(&[*p]) {
            out.push_str(t.replace("\r\n", "\n").trim());
        }
    }
    Ok(out)
}

fn read_zip_entry<R: Read + std::io::Seek>(z: &mut zip::ZipArchive<R>, name: &str) -> Result<Vec<u8>, String> {
    const CAP: u64 = 64 * 1024 * 1024;
    let f = z.by_name(name).map_err(|e| format!("{name}: {e}"))?;
    let mut buf = Vec::new();
    f.take(CAP + 1).read_to_end(&mut buf).map_err(|e| format!("{name}: {e}"))?;
    if buf.len() as u64 > CAP {
        return Err(format!("{name}: decompressed entry too large"));
    }
    Ok(buf)
}

fn extract_docx(bytes: &[u8]) -> Result<String, String> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("docx: {e}"))?;
    let xml = read_zip_entry(&mut z, "word/document.xml")?;
    Ok(ooxml_text(&xml))
}

fn extract_pptx(bytes: &[u8]) -> Result<String, String> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("pptx: {e}"))?;
    let mut slides: Vec<(u32, String)> = z
        .file_names()
        .filter_map(|n| {
            let n = n.ok()?;
            let num = n.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?;
            Some((num.parse::<u32>().ok()?, n.to_string()))
        })
        .collect();
    slides.sort();
    const PPTX_TOTAL_CAP: u64 = 256 * 1024 * 1024;
    let mut total = 0u64;
    let mut out = String::new();
    for (i, (_, name)) in slides.iter().enumerate() {
        if i > 0 {
            out.push('\x0c');
        }
        let xml = read_zip_entry(&mut z, name)?;
        // each entry is capped, but thousands of slides could still add up (zip bomb)
        total += xml.len() as u64;
        if total > PPTX_TOTAL_CAP {
            return Err("pptx: decompressed slides too large".into());
        }
        out.push_str(ooxml_text(&xml).trim());
    }
    Ok(out)
}

/// Collect `<w:t>` / `<a:t>` text, paragraph breaks, tabs and line breaks.
fn ooxml_text(xml: &[u8]) -> String {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut out = String::new();
    let mut in_t = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "t" => in_t = true,
                "tab" => out.push('\t'),
                "br" | "cr" => out.push('\n'),
                _ => {}
            },
            Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                "tab" => out.push('\t'),
                "br" | "cr" => out.push('\n'),
                _ => {}
            },
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "t" => in_t = false,
                "p" => out.push('\n'),
                _ => {}
            },
            Ok(Event::Text(t)) if in_t => out.push_str(&t.xml10_content()),
            Ok(Event::GeneralRef(r)) if in_t => {
                let name = r.into_inner();
                match name.as_ref() {
                    "amp" => out.push('&'),
                    "lt" => out.push('<'),
                    "gt" => out.push('>'),
                    "quot" => out.push('"'),
                    "apos" => out.push('\''),
                    n => {
                        let code = n
                            .strip_prefix("#x")
                            .and_then(|h| u32::from_str_radix(h, 16).ok())
                            .or_else(|| n.strip_prefix('#').and_then(|d| d.parse().ok()));
                        if let Some(c) = code.and_then(char::from_u32) {
                            out.push(c);
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_types() {
        assert_eq!(classify(Path::new("a/b.MD")), Some(FileKind::Text));
        assert_eq!(classify(Path::new("x.pdf")), Some(FileKind::Pdf));
        assert_eq!(classify(Path::new("Makefile")), Some(FileKind::Text));
        assert_eq!(classify(Path::new("img.png")), None);
    }

    #[test]
    fn binary_rejected() {
        assert!(extract_bytes(&[1, 0, 2, 3], FileKind::Text).is_err());
    }

    #[test]
    fn utf16_text_file_is_read() {
        let mut b = vec![0xFF, 0xFE];
        for u in "Merhaba dünya\r\n".encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(extract_bytes(&b, FileKind::Text).unwrap().text, "Merhaba dünya\n");
    }

    #[test]
    fn garbage_pdf_is_error_not_panic() {
        assert!(extract_bytes(b"%PDF-1.4 garbage", FileKind::Pdf).is_err());
        assert!(extract_bytes(b"not a zip", FileKind::Docx).is_err());
    }

    #[test]
    fn html_to_text() {
        let e = extract_bytes(b"<html><body><h1>Title</h1><p>Hello <b>world</b></p><script>x()</script></body></html>", FileKind::Html).unwrap();
        assert!(e.text.contains("Hello") && e.text.contains("world"));
        assert!(!e.text.contains("x()"));
    }
}
