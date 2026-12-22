//! `polymind.portals.*`: a shareable link needs a server, and Polymind has none on the internet. What can be real:
//! write a chat session or a council report to a standalone `.html` / `.md` file the user can send anywhere.
//!
//! Exports live in `<data dir>/exports`. The HTML is one self-contained file (inline style, no script, no remote
//! resource, a CSP that forbids everything else) and everything that came from a conversation is escaped.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use pm_types::{ContentPart, Role};
use serde_json::{json, Value};

use super::{data_subdir, kv_object, kv_put};
use crate::ctx::UiCtx;
use crate::wire::*;

const KV_INDEX: &str = "portals/index";
const MAX_EXPORTS: usize = 500;

fn export_dir(ctx: &UiCtx) -> PathBuf {
    data_subdir(ctx, "exports")
}

// ------------------------------------------------------------------ time

/// `YYYYMMDD-HHMMSS` and `YYYY-MM-DD HH:MM` in UTC (no date crate in this crate's dependencies).
fn civil(ms: i64) -> (i64, u32, u32, u32, u32, u32) {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    // Howard Hinnant's days -> civil algorithm
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

fn stamp(ms: i64) -> String {
    let (y, mo, d, h, mi, s) = civil(ms);
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

fn pretty(ms: i64) -> String {
    let (y, mo, d, h, mi, _) = civil(ms);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02} UTC")
}

// ------------------------------------------------------------------ text

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// Inline code (`x`) and bold (`**x**`) over already escaped text; everything else stays literal.
fn inline(text: &str) -> String {
    let mut out = String::new();
    for (i, seg) in esc(text).split('`').enumerate() {
        if i % 2 == 1 {
            out.push_str("<code>");
            out.push_str(seg);
            out.push_str("</code>");
        } else {
            for (j, b) in seg.split("**").enumerate() {
                if j % 2 == 1 {
                    out.push_str("<strong>");
                    out.push_str(b);
                    out.push_str("</strong>");
                } else {
                    out.push_str(b);
                }
            }
        }
    }
    out
}

/// A small, safe Markdown subset: headings, fenced code, quotes, lists, rules, paragraphs, inline code and bold.
/// Links and raw HTML are never interpreted: they come out as text.
pub(crate) fn md_to_html(md: &str) -> String {
    let mut out = String::new();
    let lines: Vec<&str> = md.lines().collect();
    let mut i = 0;
    let mut para: Vec<String> = vec![];
    fn flush(out: &mut String, para: &mut Vec<String>) {
        if !para.is_empty() {
            out.push_str("<p>");
            out.push_str(&para.join("<br>\n"));
            out.push_str("</p>\n");
            para.clear();
        }
    }
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim();
        if t.starts_with("```") {
            flush(&mut out, &mut para);
            let mut code = vec![];
            i += 1;
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code.push(lines[i]);
                i += 1;
            }
            out.push_str("<pre><code>");
            out.push_str(&esc(&code.join("\n")));
            out.push_str("</code></pre>\n");
        } else if t.is_empty() {
            flush(&mut out, &mut para);
        } else if t == "---" || t == "***" {
            flush(&mut out, &mut para);
            out.push_str("<hr>\n");
        } else if let Some(level) = (1..=6).rev().find(|n| t.starts_with(&format!("{} ", "#".repeat(*n)))) {
            flush(&mut out, &mut para);
            out.push_str(&format!("<h{level}>{}</h{level}>\n", inline(t[level + 1..].trim())));
        } else if t.starts_with('>') {
            flush(&mut out, &mut para);
            let mut q = vec![];
            while i < lines.len() && lines[i].trim().starts_with('>') {
                q.push(inline(lines[i].trim().trim_start_matches('>').trim()));
                i += 1;
            }
            i -= 1;
            out.push_str(&format!("<blockquote>{}</blockquote>\n", q.join("<br>\n")));
        } else if t.starts_with("- ") || t.starts_with("* ") {
            flush(&mut out, &mut para);
            out.push_str("<ul>\n");
            while i < lines.len() && (lines[i].trim().starts_with("- ") || lines[i].trim().starts_with("* ")) {
                out.push_str(&format!("<li>{}</li>\n", inline(lines[i].trim()[2..].trim())));
                i += 1;
            }
            i -= 1;
            out.push_str("</ul>\n");
        } else if t.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.len() < 4 && n.chars().all(|c| c.is_ascii_digit())) {
            flush(&mut out, &mut para);
            out.push_str("<ol>\n");
            while i < lines.len() {
                let Some((n, rest)) = lines[i].trim().split_once(". ") else { break };
                if n.is_empty() || n.len() >= 4 || !n.chars().all(|c| c.is_ascii_digit()) {
                    break;
                }
                out.push_str(&format!("<li>{}</li>\n", inline(rest.trim())));
                i += 1;
            }
            i -= 1;
            out.push_str("</ol>\n");
        } else {
            para.push(inline(t));
        }
        i += 1;
    }
    flush(&mut out, &mut para);
    out
}

fn html_doc(title: &str, meta: &str, body: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:\">\n<title>{t}</title>\n<style>\n\
:root{{color-scheme:light dark;--fg:#1c1c1e;--bg:#fff;--muted:#6b6b70;--line:#e3e3e6;--card:#f6f6f8;--accent:#3b5bdb}}\n\
@media (prefers-color-scheme:dark){{:root{{--fg:#ececf0;--bg:#141416;--muted:#9a9aa2;--line:#2c2c31;--card:#1d1d21;--accent:#8aa2ff}}}}\n\
body{{margin:0;background:var(--bg);color:var(--fg);font:16px/1.6 system-ui,-apple-system,Segoe UI,sans-serif}}\n\
main{{max-width:760px;margin:0 auto;padding:40px 20px 80px}}\n\
h1{{font-size:1.7rem;margin:0 0 .3rem}}h2,h3,h4{{margin:1.6em 0 .4em}}\n\
.meta{{color:var(--muted);font-size:.9rem;margin-bottom:2rem;border-bottom:1px solid var(--line);padding-bottom:1rem}}\n\
.turn{{margin:1.2rem 0;padding:1rem 1.2rem;border:1px solid var(--line);border-radius:12px;background:var(--card)}}\n\
.turn.user{{border-color:var(--accent)}}.who{{font-size:.8rem;font-weight:600;text-transform:uppercase;letter-spacing:.04em;color:var(--muted);margin-bottom:.4rem}}\n\
.plain{{white-space:pre-wrap;word-wrap:break-word}}.note{{color:var(--muted);font-size:.85rem}}\n\
pre{{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:12px;overflow:auto}}code{{font:13px/1.5 ui-monospace,Menlo,Consolas,monospace}}\n\
blockquote{{margin:1em 0;padding:.2em 1em;border-left:3px solid var(--line);color:var(--muted)}}hr{{border:0;border-top:1px solid var(--line)}}\n\
</style>\n</head>\n<body>\n<main>\n<h1>{t}</h1>\n<div class=\"meta\">{meta}</div>\n{body}\n</main>\n</body>\n</html>\n",
        t = esc(title),
        meta = meta,
        body = body
    )
}

// ------------------------------------------------------------------ session export

struct Rendered {
    title: String,
    markdown: String,
    html: String,
}

async fn render_session(ctx: &UiCtx, id: &str) -> Result<Rendered, RpcError> {
    let meta = ctx.deps.store.get_session(id).await?.ok_or_else(|| RpcError::invalid("unknown session"))?;
    let msgs = ctx.deps.store.list_messages(id).await?;
    let title = if meta.title.trim().is_empty() { "Polymind chat".to_string() } else { meta.title.clone() };
    let when = now();
    let mut md = format!("# {title}\n\n- Exported: {}\n- Messages: {}\n\n---\n\n", pretty(when), msgs.len());
    let mut body = String::new();
    let mut shown = 0;
    for m in &msgs {
        let who = match m.role {
            Role::User => "You".to_string(),
            Role::Assistant => match (&m.agent, &m.model) {
                (Some(a), _) => format!("Assistant ({a})"),
                (None, Some(mr)) => format!("Assistant ({mr})"),
                _ => "Assistant".to_string(),
            },
            _ => continue,
        };
        let mut text = String::new();
        let mut notes: Vec<String> = vec![];
        for part in &m.parts {
            match part {
                ContentPart::Text { text: t } => {
                    if !text.is_empty() {
                        text.push_str("\n\n");
                    }
                    text.push_str(t);
                }
                ContentPart::Image { .. } => notes.push("[image]".into()),
                ContentPart::File { path, .. } => notes.push(format!("[file: {}]", Path::new(path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default())),
                ContentPart::ToolCall { name, .. } => notes.push(format!("[tool: {name}]")),
                _ => {}
            }
        }
        if text.trim().is_empty() && notes.is_empty() {
            continue;
        }
        shown += 1;
        md.push_str(&format!("## {who}\n\n"));
        if !text.trim().is_empty() {
            md.push_str(&text);
            md.push_str("\n\n");
        }
        if !notes.is_empty() {
            md.push_str(&format!("_{}_\n\n", notes.join(" ")));
        }
        let class = if m.role == Role::User { "turn user" } else { "turn" };
        body.push_str(&format!("<section class=\"{class}\"><div class=\"who\">{}</div>", esc(&who)));
        if !text.trim().is_empty() {
            if m.role == Role::User {
                body.push_str(&format!("<div class=\"plain\">{}</div>", esc(&text)));
            } else {
                body.push_str(&md_to_html(&text));
            }
        }
        if !notes.is_empty() {
            body.push_str(&format!("<p class=\"note\">{}</p>", esc(&notes.join(" "))));
        }
        body.push_str("</section>\n");
    }
    let html = html_doc(&title, &format!("Exported from Polymind, {} · {shown} messages", pretty(when)), &body);
    Ok(Rendered { title, markdown: md, html })
}

// ------------------------------------------------------------------ council export

async fn render_council(ctx: &Arc<UiCtx>, file_name: &str) -> Result<Rendered, RpcError> {
    let got = super::super::polymind_council::dispatch(ctx, "polymind.council.history.get", &json!({ "fileName": file_name }))
        .await
        .ok_or_else(|| RpcError::unavailable("council reports are not available"))??;
    let md = got.get("markdown").and_then(Value::as_str).unwrap_or("").to_string();
    let title = got.pointer("/data/title").and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string).or_else(|| md.lines().find_map(|l| l.strip_prefix("# ").map(str::to_string))).unwrap_or_else(|| "Council report".into());
    let project = got.pointer("/data/project").and_then(Value::as_str).unwrap_or("");
    let meta = format!("Council report{} · exported {}", if project.is_empty() { String::new() } else { format!(" · {}", esc(project)) }, pretty(now()));
    let html = html_doc(&title, &meta, &md_to_html(&md));
    Ok(Rendered { title, markdown: md, html })
}

// ------------------------------------------------------------------ files

fn slug(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let t = t.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    let t: String = t.chars().take(40).collect();
    if t.is_empty() {
        "export".into()
    } else {
        t
    }
}

fn safe_name(name: &str) -> bool {
    !name.is_empty() && name.len() < 200 && !name.contains(['/', '\\']) && !name.contains("..") && (name.ends_with(".html") || name.ends_with(".md"))
}

pub(super) async fn sources(ctx: &Arc<UiCtx>) -> RpcResult {
    let mut sessions = ctx.deps.store.list_sessions(None, false).await?;
    sessions.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
    let sessions: Vec<Value> = sessions
        .into_iter()
        .filter(|s| s.parent_id.is_none())
        .take(80)
        .map(|s| json!({ "id": s.id, "title": s.title, "updatedAt": s.updated_at, "projectId": s.project_id }))
        .collect();
    let councils = match super::super::polymind_council::dispatch(ctx, "polymind.council.history.list", &json!({})).await {
        Some(Ok(v)) => v.get("entries").cloned().unwrap_or(json!([])),
        _ => json!([]),
    };
    Ok(json!({ "sessions": sessions, "councils": councils }))
}

pub(super) async fn export(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let kind = p_str(p, "kind").ok_or_else(|| RpcError::invalid("kind required (session | council)"))?;
    let format = p_str(p, "format").unwrap_or("html");
    if !["html", "md"].contains(&format) {
        return Err(RpcError::invalid("format must be html or md"));
    }
    let (rendered, source) = match kind {
        "session" => {
            let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
            (render_session(ctx, id).await?, id.to_string())
        }
        "council" => {
            let f = p_str(p, "fileName").ok_or_else(|| RpcError::invalid("fileName required"))?;
            (render_council(ctx, f).await?, f.to_string())
        }
        _ => return Err(RpcError::invalid("kind must be session or council")),
    };
    let dir = export_dir(ctx);
    tokio::fs::create_dir_all(&dir).await.map_err(|e| RpcError::unavailable(format!("cannot create the export folder: {e}")))?;
    let base = format!("{kind}-{}-{}", slug(&rendered.title), stamp(now()));
    let content = if format == "html" { &rendered.html } else { &rendered.markdown };
    // `create_new` claims the name atomically: two exports in the same second never overwrite each other.
    let mut name = format!("{base}.{format}");
    let mut n = 2;
    loop {
        match tokio::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(&name)).await {
            Ok(mut f) => {
                use tokio::io::AsyncWriteExt;
                let written = async {
                    f.write_all(content.as_bytes()).await?;
                    f.flush().await
                }
                .await;
                if let Err(e) = written {
                    let _ = tokio::fs::remove_file(dir.join(&name)).await;
                    return Err(RpcError::unavailable(format!("cannot write the file: {e}")));
                }
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => {
                name = format!("{base}-{n}.{format}");
                n += 1;
            }
            Err(e) => return Err(RpcError::unavailable(format!("cannot write the file: {e}"))),
        }
    }
    let mut idx = kv_object(ctx, KV_INDEX).await;
    idx.insert(name.clone(), json!({ "kind": kind, "title": rendered.title, "source": source, "createdAt": now() }));
    // Keep the index in step with the folder: forget entries whose file is gone.
    let gone: Vec<String> = idx.keys().filter(|k| !dir.join(k).exists()).cloned().collect();
    for k in gone {
        idx.remove(&k);
    }
    kv_put(ctx, KV_INDEX, idx).await?;
    Ok(json!({ "name": name, "path": dir.join(&name).display().to_string(), "sizeBytes": content.len(), "format": format, "kind": kind, "title": rendered.title }))
}

pub(super) async fn list(ctx: &Arc<UiCtx>) -> RpcResult {
    let dir = export_dir(ctx);
    let idx = kv_object(ctx, KV_INDEX).await;
    let mut files: Vec<Value> = vec![];
    if let Ok(mut rd) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            let name = e.file_name().to_string_lossy().into_owned();
            if !safe_name(&name) {
                continue;
            }
            let Ok(md) = e.metadata().await else { continue };
            if !md.is_file() {
                continue;
            }
            let created = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            let info = idx.get(&name);
            files.push(json!({
                "name": name,
                "format": if name.ends_with(".html") { "html" } else { "md" },
                "kind": info.and_then(|i| i.get("kind")).and_then(Value::as_str),
                "title": info.and_then(|i| i.get("title")).and_then(Value::as_str),
                "sizeBytes": md.len(),
                "createdAt": info.and_then(|i| i.get("createdAt")).and_then(Value::as_i64).unwrap_or(created),
            }));
        }
    }
    files.sort_by_key(|f| std::cmp::Reverse(f["createdAt"].as_i64().unwrap_or(0)));
    files.truncate(MAX_EXPORTS);
    Ok(json!({ "dir": dir.display().to_string(), "files": files }))
}

pub(super) async fn read(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let name = p_str(p, "name").ok_or_else(|| RpcError::invalid("name required"))?;
    if !safe_name(name) {
        return Err(RpcError::invalid("invalid file name"));
    }
    let text = tokio::fs::read_to_string(export_dir(ctx).join(name)).await.map_err(|_| RpcError::invalid("file not found"))?;
    Ok(json!({ "name": name, "format": if name.ends_with(".html") { "html" } else { "md" }, "content": text }))
}

pub(super) async fn delete(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let name = p_str(p, "name").ok_or_else(|| RpcError::invalid("name required"))?;
    if !safe_name(name) {
        return Err(RpcError::invalid("invalid file name"));
    }
    tokio::fs::remove_file(export_dir(ctx).join(name)).await.map_err(|_| RpcError::invalid("file not found"))?;
    let mut idx = kv_object(ctx, KV_INDEX).await;
    idx.remove(name);
    kv_put(ctx, KV_INDEX, idx).await?;
    Ok(json!({ "deleted": name }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(stamp(1_000_000_000_000), "20010909-014640");
        assert_eq!(civil(1_709_164_800_000).0, 2024);
        assert_eq!(pretty(1_709_164_800_000), "2024-02-29 00:00 UTC");
    }

    #[test]
    fn markdown_is_escaped_and_never_runs_script() {
        let h = md_to_html("# <script>alert(1)</script>\n\nhello **bold** and `a<b` [x](javascript:alert(1))\n\n- one\n- <img src=x onerror=alert(1)>\n\n```\n</pre><script>x</script>\n```\n");
        assert!(!h.contains("<script"), "{h}");
        assert!(!h.contains("<img"), "{h}");
        assert!(h.contains("<h1>&lt;script&gt;"));
        assert!(h.contains("<strong>bold</strong>") && h.contains("<code>a&lt;b</code>"));
        assert!(h.contains("<ul>") && h.contains("<pre><code>&lt;/pre&gt;"));
        // a link stays text: there is no anchor with a javascript: target
        assert!(!h.contains("<a "));
    }

    #[test]
    fn file_names_cannot_escape_the_folder() {
        for bad in ["../x.md", "a/b.md", "a\\b.html", "x.txt", "", "..", "x.md/.."] {
            assert!(!safe_name(bad), "{bad}");
        }
        assert!(safe_name("session-hello-20250101-101010.html") && safe_name("a.md"));
        assert_eq!(slug("Hello, World! ÄÖ"), "hello-world");
        assert_eq!(slug("ÄÖ"), "export");
    }

    #[test]
    fn html_document_carries_a_locked_down_policy() {
        let d = html_doc("T <x>", "meta", "<p>b</p>");
        assert!(d.contains("default-src 'none'") && d.contains("<title>T &lt;x&gt;</title>") && !d.contains("<script"));
    }
}
