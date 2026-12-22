//! `.eml` email draft generator (RFC 5322 / MIME). `X-Unsent: 1` makes Outlook open it as an
//! editable draft; nothing is ever sent.

use base64::Engine;

use crate::spec::EmailDraftSpec;
use crate::util::{decode_base64, read_inside};
use crate::{ArtifactError, RenderOptions, Rendered, Result};

const MAX_ATTACH: usize = 25 * 1024 * 1024;

pub fn render_eml(spec: &EmailDraftSpec, opts: &RenderOptions) -> Result<Rendered> {
    if spec.to.is_empty() && spec.cc.is_empty() && spec.bcc.is_empty() {
        // Drafts without recipients are legal, the user fills them in. Allowed.
    }
    no_crlf(&spec.subject, "subject")?;
    let mut h: Vec<String> = Vec::new();
    h.push("X-Unsent: 1".into());
    if let Some(f) = spec.from.as_deref().filter(|s| !s.trim().is_empty()) {
        h.push(format!("From: {}", addr(f)?));
    }
    for (name, list) in [("To", &spec.to), ("Cc", &spec.cc), ("Bcc", &spec.bcc)] {
        if !list.is_empty() {
            let v: Result<Vec<String>> = list.iter().map(|a| addr(a)).collect();
            h.push(format!("{name}: {}", v?.join(", ")));
        }
    }
    h.push(format!("Subject: {}", encode_word(&spec.subject)));
    h.push(format!("Date: {}", chrono::Utc::now().to_rfc2822()));
    h.push(format!("Message-ID: <{}@polymind>", uuid::Uuid::new_v4()));
    if let Some(r) = spec.in_reply_to.as_deref().filter(|s| !s.trim().is_empty()) {
        no_crlf(r, "in_reply_to")?;
        let r = r.trim().trim_start_matches('<').trim_end_matches('>');
        if r.contains(['<', '>', ' ']) {
            return Err(ArtifactError::Invalid("invalid in_reply_to".into()));
        }
        h.push(format!("In-Reply-To: <{r}>"));
        h.push(format!("References: <{r}>"));
    }
    h.push("MIME-Version: 1.0".into());

    // body
    let text_part = |ct: &str, body: &str| -> String {
        format!(
            "Content-Type: {ct}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}",
            b64_lines(body.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes())
        )
    };
    let body_block: (String, String) = match spec.body_html.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(html) => {
            let b = boundary();
            (
                format!("multipart/alternative; boundary=\"{b}\""),
                format!(
                    "--{b}\r\n{}\r\n--{b}\r\n{}\r\n--{b}--\r\n",
                    text_part("text/plain", &spec.body),
                    text_part("text/html", html)
                ),
            )
        }
        None => ("text/plain; charset=utf-8".into(), String::new()),
    };

    let mut atts: Vec<(String, String, Vec<u8>)> = Vec::new();
    let mut total = 0usize;
    for a in &spec.attachments {
        no_crlf(&a.filename, "attachment filename")?;
        let data = match (&a.base64, &a.path) {
            (Some(b), _) => decode_base64(b)?,
            (None, Some(p)) => read_inside(opts, p)?,
            _ => return Err(ArtifactError::Invalid(format!("attachment `{}` needs base64 or path", a.filename))),
        };
        total += data.len();
        if total > MAX_ATTACH {
            return Err(ArtifactError::Invalid("attachments larger than 25 MB".into()));
        }
        let mime = a.mime.clone().filter(|m| valid_mime(m)).unwrap_or_else(|| guess_mime(&a.filename).to_string());
        // An empty name would give `filename=""`, which mail apps show as a nameless blob.
        let name = if a.filename.trim().is_empty() { "attachment".to_string() } else { a.filename.trim().to_string() };
        atts.push((name, mime, data));
    }

    let mut out = h.join("\r\n");
    out.push_str("\r\n");
    if atts.is_empty() {
        if body_block.1.is_empty() {
            out.push_str(&text_part("text/plain", &spec.body));
        } else {
            out.push_str(&format!("Content-Type: {}\r\n\r\n{}", body_block.0, body_block.1));
        }
    } else {
        let b = boundary();
        out.push_str(&format!("Content-Type: multipart/mixed; boundary=\"{b}\"\r\n\r\n--{b}\r\n"));
        if body_block.1.is_empty() {
            out.push_str(&text_part("text/plain", &spec.body));
        } else {
            out.push_str(&format!("Content-Type: {}\r\n\r\n{}", body_block.0, body_block.1));
        }
        for (name, mime, data) in &atts {
            let ascii: String = name.chars().map(|c| if c.is_ascii() && !c.is_control() && c != '"' && c != '\\' { c } else { '_' }).collect();
            out.push_str(&format!(
                "\r\n--{b}\r\nContent-Type: {mime}; name=\"{ascii}\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"{ascii}\"; filename*=UTF-8''{}\r\n\r\n{}",
                pct(name),
                b64_lines(data)
            ));
        }
        out.push_str(&format!("\r\n--{b}--\r\n"));
    }
    Ok(Rendered {
        bytes: out.into_bytes(),
        ext: "eml",
        summary: format!(
            "Email draft \"{}\" to {} recipient(s), {} attachment(s)",
            spec.subject,
            spec.to.len() + spec.cc.len() + spec.bcc.len(),
            atts.len()
        ),
    })
}

fn boundary() -> String {
    format!("=_pm_{}", uuid::Uuid::new_v4().simple())
}

fn no_crlf(s: &str, what: &str) -> Result<()> {
    if s.contains(['\r', '\n']) {
        Err(ArtifactError::Invalid(format!("{what} must not contain line breaks")))
    } else {
        Ok(())
    }
}

fn valid_mime(m: &str) -> bool {
    m.len() < 100 && m.contains('/') && m.chars().all(|c| c.is_ascii_alphanumeric() || "/+.-".contains(c))
}

fn guess_mime(name: &str) -> &'static str {
    match name.rsplit('.').next().map(|e| e.to_lowercase()).as_deref() {
        Some("pdf") => "application/pdf",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("txt") | Some("md") => "text/plain",
        Some("csv") => "text/csv",
        Some("ics") => "text/calendar",
        Some("zip") => "application/zip",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

/// `Name <a@b.c>` or `a@b.c`; non-ASCII names become RFC 2047 encoded words.
fn addr(s: &str) -> Result<String> {
    let s = s.trim();
    no_crlf(s, "address")?;
    let bad = |e: &str| ArtifactError::Invalid(format!("invalid email address `{e}`"));
    let valid = |a: &str| {
        a.contains('@')
            && !a.starts_with('@')
            && !a.ends_with('@')
            && !a.chars().any(|c| c.is_whitespace() || c.is_control() || "<>;,\"()[]\\".contains(c))
    };
    if let (Some(l), Some(r)) = (s.rfind('<'), s.rfind('>')) {
        if l < r {
            let a = s[l + 1..r].trim();
            if !valid(a) {
                return Err(bad(s));
            }
            let name = s[..l].trim().trim_matches('"').trim();
            if name.is_empty() {
                return Ok(a.to_string());
            }
            let name: String = name.chars().filter(|c| *c != '"' && *c != '\\').collect();
            let shown = if name.is_ascii() { format!("\"{name}\"") } else { encode_word(&name) };
            return Ok(format!("{shown} <{a}>"));
        }
    }
    if valid(s) {
        Ok(s.to_string())
    } else {
        Err(bad(s))
    }
}

/// RFC 2047 encoded-word (UTF-8, base64), split so each word stays under 75 chars.
fn encode_word(s: &str) -> String {
    if s.is_ascii() && !s.chars().any(|c| c.is_control()) {
        return s.to_string();
    }
    let mut words = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if cur.len() + ch.len_utf8() > 42 {
            words.push(std::mem::take(&mut cur));
        }
        cur.push(ch);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
        .iter()
        .map(|w| format!("=?UTF-8?B?{}?=", base64::engine::general_purpose::STANDARD.encode(w.as_bytes())))
        .collect::<Vec<_>>()
        .join("\r\n ")
}

fn b64_lines(data: &[u8]) -> String {
    let enc = base64::engine::general_purpose::STANDARD.encode(data);
    let mut out = String::with_capacity(enc.len() + enc.len() / 38 + 4);
    for chunk in enc.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push_str("\r\n");
    }
    out
}

fn pct(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}
