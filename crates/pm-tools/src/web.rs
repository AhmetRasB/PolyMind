//! web_fetch / web_search / open_url.

use std::time::Duration;

use pm_types::{RiskLevel, Tool, ToolContext, ToolOutput, ToolSpec};
use serde::Deserialize;
use serde_json::json;

use crate::util::*;
use crate::ToolsConfig;

const MAX_BODY_BYTES: usize = 5 * 1024 * 1024;
const UA: &str = "Polymind";

/// Client for `web_search` (may talk to a user-configured local SearXNG, so no SSRF filter).
fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(UA)
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()
        .map_err(|e| e.to_string())
}

/// Client for `web_fetch`: public addresses only (see `ssrf.rs`); redirects are followed manually so
/// every hop is re-validated.
fn fetch_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(UA)
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(crate::ssrf::PublicOnlyResolver)
        .build()
        .map_err(|e| e.to_string())
}

const MAX_REDIRECTS: usize = 8;

/// GET `start`, validating the URL (and every redirect target) against the SSRF rules.
/// `first_hop_exempt` exists for tests only (a local test server as the first hop).
async fn fetch_following(c: &reqwest::Client, start: reqwest::Url, first_hop_exempt: bool) -> Result<reqwest::Response, String> {
    let mut cur = start;
    for hop in 0..=MAX_REDIRECTS {
        if !(hop == 0 && first_hop_exempt) {
            crate::ssrf::check_url_resolved(&cur).await?;
        }
        let resp = c
            .get(cur.clone())
            .header("Accept", "text/html,application/json,text/plain,*/*;q=0.8")
            .send()
            .await
            .map_err(|e| format!("Request failed: {e}"))?;
        if resp.status().is_redirection() {
            if let Some(loc) = resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()) {
                if hop == MAX_REDIRECTS {
                    return Err("Too many redirects.".into());
                }
                cur = cur.join(loc).map_err(|e| format!("Invalid redirect target: {e}"))?;
                continue;
            }
        }
        return Ok(resp);
    }
    Err("Too many redirects.".into())
}

// ---------------------------------------------------------------- web_fetch

pub struct WebFetch;

#[derive(Deserialize)]
struct FetchInput {
    url: String,
    max_chars: Option<usize>,
}

pub fn html_to_text(bytes: &[u8]) -> String {
    html2text::from_read(bytes, 100).unwrap_or_else(|_| String::from_utf8_lossy(bytes).into_owned())
}

/// `charset` parameter of a (lower-cased) Content-Type header.
fn charset_param(ctype: &str) -> Option<&str> {
    ctype.split(';').skip(1).find_map(|p| p.trim().strip_prefix("charset=")).map(|v| v.trim().trim_matches(['"', '\'']))
}

/// Encoding declared by `<meta charset=...>` or `<meta http-equiv="Content-Type" content="...; charset=...">`
/// in the start of an HTML document.
fn meta_charset(head: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    let h = String::from_utf8_lossy(head).to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = h[from..].find("<meta") {
        let tag_start = from + i;
        let tag = &h[tag_start..h[tag_start..].find('>').map(|j| tag_start + j).unwrap_or(h.len())];
        if let Some(k) = tag.find("charset") {
            let v = tag[k + "charset".len()..].trim_start().strip_prefix('=').unwrap_or("").trim_start().trim_start_matches(['"', '\'']);
            let label: String = v.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')).collect();
            if let Some(e) = encoding_rs::Encoding::for_label(label.as_bytes()) {
                // A UTF-16 declaration in a document that was readable as ASCII is wrong (HTML spec: use UTF-8).
                return Some(if e == encoding_rs::UTF_16LE || e == encoding_rs::UTF_16BE { encoding_rs::UTF_8 } else { e });
            }
        }
        from = tag_start + 5;
    }
    None
}

/// Decode a response body: byte-order mark first, then the Content-Type charset, then (HTML only) a meta
/// declaration in the first 1024 bytes; UTF-8 otherwise. Pages in windows-1254 / ISO-8859-9 / Shift_JIS ...
/// were shown with U+FFFD in place of every non-ASCII letter before.
pub fn decode_body(ctype: &str, body: &[u8], html: bool) -> String {
    let enc = encoding_rs::Encoding::for_bom(body)
        .map(|(e, _)| e)
        .or_else(|| charset_param(ctype).and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes())))
        .or_else(|| if html { meta_charset(&body[..body.len().min(1024)]) } else { None })
        .unwrap_or(encoding_rs::UTF_8);
    enc.decode(body).0.into_owned()
}

#[async_trait::async_trait]
impl Tool for WebFetch {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web_fetch".into(),
            description: "Fetch a URL (http/https) and return its content as readable text: HTML pages are converted to markdown-like text, \
                JSON is pretty-printed, other text is returned as is. Content is truncated to `max_chars` (default 20000). \
                Use it to read documentation or API responses; it cannot run JavaScript."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "url": {"type": "string", "description": "Absolute http(s) URL."},
                    "max_chars": {"type": "integer", "minimum": 500, "maximum": 100000, "description": "Maximum characters returned (default 20000)."}
                },
                "required": ["url"]
            }),
        }
    }
    fn risk(&self, _input: &serde_json::Value, _cwd: &std::path::Path) -> RiskLevel {
        RiskLevel::Network
    }
    /// Scope of an "allow always" grant (see the Tool trait).
    fn grant_scope(&self, input: &serde_json::Value, cwd: &std::path::Path) -> String {
        crate::scope::grant_scope("web_fetch", input, cwd)
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Fetch {}", str_field(input, "url").unwrap_or("?"))
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "web_fetch") {
            return e;
        }
        let inp: FetchInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        let url = match reqwest::Url::parse(inp.url.trim()) {
            Ok(u) => u,
            Err(e) => return ToolOutput::err(format!("Invalid URL: {e}")),
        };
        if let Err(e) = crate::ssrf::check_url_literal(&url) {
            return ToolOutput::err(e);
        }
        let max = inp.max_chars.unwrap_or(20_000).clamp(500, 100_000);
        let c = match fetch_client() {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(e),
        };
        let work = async {
            let mut resp = fetch_following(&c, url.clone(), false).await?;
            let status = resp.status();
            let ctype = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
            let mut body: Vec<u8> = Vec::new();
            let mut cut = false;
            while let Some(chunk) = resp.chunk().await.map_err(|e| format!("Read failed: {e}"))? {
                body.extend_from_slice(&chunk);
                if body.len() > MAX_BODY_BYTES {
                    body.truncate(MAX_BODY_BYTES);
                    cut = true;
                    break;
                }
            }
            Ok::<_, String>((status, ctype, body, cut))
        };
        let result = tokio::select! {
            r = work => r,
            _ = ctx.cancel.cancelled() => return ToolOutput::err("Cancelled"),
        };
        let (status, ctype, body, cut) = match result {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(e),
        };
        let looks_html = ctype.contains("html") || (ctype.is_empty() && body.trim_ascii_start().starts_with(b"<"));
        // UTF-16 text contains NUL bytes, so only a body without a UTF-16 byte-order mark counts as binary.
        let utf16 = matches!(encoding_rs::Encoding::for_bom(&body), Some((e, _)) if e != encoding_rs::UTF_8);
        let text = if ctype.contains("json") {
            let raw = decode_body(&ctype, &body, false);
            match serde_json::from_str::<serde_json::Value>(&raw) {
                Ok(v) => serde_json::to_string_pretty(&v).unwrap_or(raw),
                Err(_) => raw,
            }
        } else if looks_html {
            let ct = ctype.clone();
            tokio::task::spawn_blocking(move || html_to_text(decode_body(&ct, &body, true).as_bytes())).await.unwrap_or_default()
        } else if ctype.starts_with("text/") || ctype.contains("xml") || ctype.contains("javascript") || ctype.is_empty() {
            if looks_binary(&body) && !utf16 {
                return ToolOutput::err(format!("Binary content ({ctype}, {} bytes) cannot be shown as text.", body.len()));
            }
            decode_body(&ctype, &body, false)
        } else {
            return ToolOutput::err(format!("Unsupported content type `{ctype}` ({} bytes).", body.len()));
        };
        let (text, truncated) = truncate_end(text.trim(), max);
        let mut out = format!("URL: {url}\nStatus: {}\n\n{text}", status.as_u16());
        if cut {
            out.push_str(&format!("\n\n... [the response is larger than {} MB; only its start was read]", MAX_BODY_BYTES / (1024 * 1024)));
        } else if truncated {
            out.push_str(&format!("\n\n... [truncated to {max} characters]"));
        }
        let mut o = if status.is_success() { ToolOutput::ok(out) } else { ToolOutput::err(out) };
        o.metadata = Some(json!({"url": url.as_str(), "status": status.as_u16()}));
        o
    }
}

// ---------------------------------------------------------------- web_search

pub struct WebSearch {
    pub cfg: ToolsConfig,
}

#[derive(Deserialize)]
struct SearchInput {
    query: String,
    max_results: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Parse the DuckDuckGo HTML endpoint response.
pub fn parse_ddg(html: &str) -> Vec<SearchHit> {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(html);
    let (Ok(res_sel), Ok(a_sel), Ok(sn_sel)) = (Selector::parse(".result"), Selector::parse("a.result__a"), Selector::parse(".result__snippet")) else {
        return vec![];
    };
    let mut hits = Vec::new();
    for r in doc.select(&res_sel) {
        let Some(a) = r.select(&a_sel).next() else { continue };
        let title = a.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
        let href = a.value().attr("href").unwrap_or("");
        let url = ddg_target(href);
        if title.is_empty() || url.is_empty() {
            continue;
        }
        let snippet = r
            .select(&sn_sel)
            .next()
            .map(|s| s.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        hits.push(SearchHit { title, url, snippet });
    }
    hits
}

fn ddg_target(href: &str) -> String {
    let full = if href.starts_with("//") {
        format!("https:{href}")
    } else if href.starts_with('/') {
        format!("https://duckduckgo.com{href}")
    } else {
        href.to_string()
    };
    if let Ok(u) = reqwest::Url::parse(&full) {
        if u.host_str().map(|h| h.ends_with("duckduckgo.com")).unwrap_or(false) {
            if let Some((_, v)) = u.query_pairs().find(|(k, _)| k == "uddg") {
                return v.into_owned();
            }
            return String::new(); // ad / internal link
        }
    }
    full
}

async fn search_ddg(c: &reqwest::Client, q: &str) -> Result<Vec<SearchHit>, String> {
    let resp = c
        .post("https://html.duckduckgo.com/html/")
        .form(&[("q", q)])
        .header("Accept", "text/html")
        .send()
        .await
        .map_err(|e| format!("DuckDuckGo request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("DuckDuckGo returned HTTP {}", resp.status().as_u16()));
    }
    let html = resp.text().await.map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || parse_ddg(&html)).await.map_err(|e| e.to_string())
}

fn s(v: &serde_json::Value) -> String {
    v.as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collect(v: &serde_json::Value, snippet_key: &str) -> Vec<SearchHit> {
    v.as_array()
        .map(|a| a.iter().map(|r| SearchHit { title: s(&r["title"]), url: s(&r["url"]), snippet: s(&r[snippet_key]) }).collect())
        .unwrap_or_default()
}

async fn search_searxng(c: &reqwest::Client, base: &str, q: &str) -> Result<Vec<SearchHit>, String> {
    let url = format!("{}/search", base.trim_end_matches('/'));
    let v: serde_json::Value = c
        .get(url)
        .query(&[("q", q), ("format", "json")])
        .send()
        .await
        .map_err(|e| format!("SearXNG request failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("SearXNG error: {e}"))?
        .json()
        .await
        .map_err(|e| format!("SearXNG returned invalid JSON (is the json format enabled?): {e}"))?;
    Ok(collect(&v["results"], "content"))
}

async fn search_brave(c: &reqwest::Client, key: &str, q: &str, n: usize) -> Result<Vec<SearchHit>, String> {
    let v: serde_json::Value = c
        .get("https://api.search.brave.com/res/v1/web/search")
        .query(&[("q", q), ("count", &n.to_string())])
        .header("X-Subscription-Token", key)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("Brave request failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("Brave error: {e}"))?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(collect(&v["web"]["results"], "description"))
}

async fn search_tavily(c: &reqwest::Client, key: &str, q: &str, n: usize) -> Result<Vec<SearchHit>, String> {
    let v: serde_json::Value = c
        .post("https://api.tavily.com/search")
        .bearer_auth(key)
        .json(&json!({"api_key": key, "query": q, "max_results": n}))
        .send()
        .await
        .map_err(|e| format!("Tavily request failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("Tavily error: {e}"))?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(collect(&v["results"], "content"))
}

fn nonempty(o: &Option<String>) -> Option<&str> {
    o.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

#[async_trait::async_trait]
impl Tool for WebSearch {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web_search".into(),
            description: "Search the web and return a list of results (title, URL, snippet). Use it for current information, documentation \
                and error messages; follow up with `web_fetch` to read a result page."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Search query."},
                    "max_results": {"type": "integer", "minimum": 1, "maximum": 20, "description": "Maximum results (default 8)."}
                },
                "required": ["query"]
            }),
        }
    }
    fn risk(&self, _input: &serde_json::Value, _cwd: &std::path::Path) -> RiskLevel {
        RiskLevel::Network
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Search: {}", str_field(input, "query").unwrap_or("?"))
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "web_search") {
            return e;
        }
        let inp: SearchInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        let q = inp.query.trim().to_string();
        if q.is_empty() {
            return ToolOutput::err("query is empty");
        }
        let n = inp.max_results.unwrap_or(8).clamp(1, 20);
        let c = match client() {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(e),
        };
        let cfg = self.cfg.clone();
        let work = async {
            let mut errors: Vec<String> = Vec::new();
            if let Some(k) = nonempty(&cfg.tavily_api_key) {
                match search_tavily(&c, k, &q, n).await {
                    Ok(h) if !h.is_empty() => return Ok(("Tavily", h)),
                    Ok(_) => {}
                    Err(e) => errors.push(e),
                }
            }
            if let Some(k) = nonempty(&cfg.brave_api_key) {
                match search_brave(&c, k, &q, n).await {
                    Ok(h) if !h.is_empty() => return Ok(("Brave", h)),
                    Ok(_) => {}
                    Err(e) => errors.push(e),
                }
            }
            if let Some(u) = nonempty(&cfg.searxng_url) {
                match search_searxng(&c, u, &q).await {
                    Ok(h) if !h.is_empty() => return Ok(("SearXNG", h)),
                    Ok(_) => {}
                    Err(e) => errors.push(e),
                }
            }
            match search_ddg(&c, &q).await {
                Ok(h) => Ok(("DuckDuckGo", h)),
                Err(e) => {
                    errors.push(e);
                    Err(errors.join("; "))
                }
            }
        };
        let res = tokio::select! {
            r = work => r,
            _ = ctx.cancel.cancelled() => return ToolOutput::err("Cancelled"),
        };
        match res {
            Ok((engine, hits)) => {
                if hits.is_empty() {
                    return ToolOutput::ok(format!("No results found ({engine})."));
                }
                let mut out = String::new();
                for (i, h) in hits.iter().take(n).enumerate() {
                    out.push_str(&format!("{}. {}\n   {}\n", i + 1, h.title, h.url));
                    if !h.snippet.is_empty() {
                        out.push_str(&format!("   {}\n", h.snippet));
                    }
                }
                let results: Vec<_> = hits.iter().take(n).map(|h| json!({"title": h.title, "url": h.url, "snippet": h.snippet})).collect();
                ToolOutput::ok(out).with_meta(json!({"engine": engine, "results": results}))
            }
            Err(e) => ToolOutput::err(format!("Search failed: {e}")),
        }
    }
}

// ---------------------------------------------------------------- open_url

pub struct OpenUrl;

#[derive(Deserialize)]
struct OpenInput {
    url: String,
}

#[async_trait::async_trait]
impl Tool for OpenUrl {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "open_url".into(),
            description: "Open a URL (http/https/mailto) in the user's default web browser. Use it to show the user a page, e.g. a local dev server or documentation."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {"url": {"type": "string", "description": "URL to open."}},
                "required": ["url"]
            }),
        }
    }
    fn risk(&self, _input: &serde_json::Value, _cwd: &std::path::Path) -> RiskLevel {
        RiskLevel::Browser
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Open {} in browser", str_field(input, "url").unwrap_or("?"))
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "open_url") {
            return e;
        }
        let inp: OpenInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        let url = match reqwest::Url::parse(inp.url.trim()) {
            Ok(u) if matches!(u.scheme(), "http" | "https" | "mailto") => u,
            Ok(u) => return ToolOutput::err(format!("Scheme `{}` is not allowed; use http, https or mailto.", u.scheme())),
            Err(e) => return ToolOutput::err(format!("Invalid URL: {e}")),
        };
        let u = url.to_string();
        match tokio::task::spawn_blocking(move || open::that(u)).await {
            Ok(Ok(())) => ToolOutput::ok(format!("Opened {url} in the default browser.")),
            Ok(Err(e)) => ToolOutput::err(format!("Could not open the browser: {e}")),
            Err(e) => ToolOutput::err(format!("open_url failed: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddg_parse() {
        let html = r#"<div class="result"><h2><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa%3Fx%3D1&rut=abc">Example  Title</a></h2>
        <a class="result__snippet">Some   snippet text</a></div>
        <div class="result"><a class="result__a" href="https://duckduckgo.com/y.js?ad=1">Ad</a></div>"#;
        let h = parse_ddg(html);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].url, "https://example.com/a?x=1");
        assert_eq!(h[0].snippet, "Some snippet text");
    }

    fn test_ctx() -> ToolContext {
        use pm_types::{AllowAll, EventSink};
        ToolContext {
            session_id: "s".into(),
            run_id: "r".into(),
            call_id: "c".into(),
            cwd: std::env::temp_dir(),
            cancel: tokio_util::sync::CancellationToken::new(),
            events: EventSink::noop(),
            permission: std::sync::Arc::new(AllowAll),
            read_only: false,
        }
    }

    /// A TCP listener that counts accepted connections and answers with `reply`.
    async fn counting_server(reply: String) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h2 = hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else { break };
                h2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let reply = reply.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = s.read(&mut buf).await;
                    let _ = s.write_all(reply.as_bytes()).await;
                });
            }
        });
        (port, hits)
    }

    /// Finding 4: the gateway (127.0.0.1:4141) and any local service must be unreachable via web_fetch.
    #[tokio::test]
    async fn web_fetch_refuses_loopback_without_connecting() {
        let (port, hits) = counting_server("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Type: text/plain\r\n\r\nhi".into()).await;
        for u in [format!("http://127.0.0.1:{port}/v1/models"), format!("http://localhost:{port}/"), format!("http://[::ffff:127.0.0.1]:{port}/"), format!("http://2130706433:{port}/")] {
            let r = WebFetch.call(json!({"url": u}), &test_ctx()).await;
            assert!(r.is_error && r.content.contains("Blocked"), "{u}: {}", r.content);
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0, "a connection reached the local server");
    }

    /// Finding 4: a redirect to a private/metadata address is re-validated and refused.
    #[tokio::test]
    async fn redirect_to_private_address_is_blocked() {
        let (target_port, target_hits) = counting_server("HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nsecret".into()).await;
        for loc in [format!("http://127.0.0.1:{target_port}/secret"), "http://169.254.169.254/latest/meta-data/".to_string(), "http://[fd00:ec2::254]/".to_string(), "//2130706433/".to_string()] {
            let (first, _) = counting_server(format!("HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\n\r\n")).await;
            let c = fetch_client().unwrap();
            let start = reqwest::Url::parse(&format!("http://127.0.0.1:{first}/start")).unwrap();
            // first hop exempt only so a local server can issue the redirect; the redirect target must be refused
            let r = fetch_following(&c, start, true).await;
            match r {
                Err(e) => assert!(e.contains("Blocked"), "{loc}: {e}"),
                Ok(resp) => panic!("redirect to {loc} was followed: {}", resp.status()),
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(target_hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn non_utf8_pages_are_decoded() {
        // windows-1254 (Turkish): "dünya" with 0xFC, "ş" with 0xFE
        assert_eq!(decode_body("text/plain; charset=windows-1254", b"d\xfcnya \xfe", false), "dünya ş");
        assert_eq!(decode_body("text/plain; charset=\"ISO-8859-9\"", b"\xdd", false), "İ");
        // HTML meta declarations, both forms
        let html = b"<html><head><meta charset=\"iso-8859-9\"></head><body>\xdd\xfe</body></html>";
        assert!(decode_body("text/html", html, true).contains("İş"));
        let html = b"<meta http-equiv='Content-Type' content='text/html; charset=windows-1254'><p>\xe7</p>";
        assert!(decode_body("text/html", html, true).contains("<p>ç</p>"));
        // the header wins over the meta tag, a BOM wins over both
        assert!(decode_body("text/html; charset=utf-8", "<meta charset=windows-1254>ç".as_bytes(), true).ends_with('ç'));
        assert_eq!(decode_body("text/plain; charset=windows-1254", b"\xef\xbb\xbf\xc3\xa7", false), "ç");
        // UTF-16 meta in an ASCII-compatible document means UTF-8; unknown labels fall back to UTF-8
        assert!(decode_body("", "<meta charset=utf-16>ç".as_bytes(), true).ends_with('ç'));
        assert_eq!(decode_body("text/plain; charset=no-such-thing", "ç".as_bytes(), false), "ç");
        assert_eq!(charset_param("text/html; charset=utf-8"), Some("utf-8"));
        assert_eq!(charset_param("text/html"), None);
    }

    #[test]
    fn html_text() {
        let t = html_to_text(b"<html><body><h1>Hi</h1><p>Hello <b>world</b></p></body></html>");
        assert!(t.contains("Hi") && t.contains("Hello"));
    }
}
