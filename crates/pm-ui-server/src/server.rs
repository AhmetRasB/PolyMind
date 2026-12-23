//! axum server: static UI, bootstrap JSON, and the WebSocket on a single loopback listener.
//!
//! Security posture (see docs/reviews/security-2026-12-21.md, section 21):
//! loopback-only bind enforced in code, `Host` must equal the bound authority, WebSocket upgrades need an
//! allow-listed `Origin` (a missing Origin is refused), token compared in constant time on the first
//! frame, the token is never served over HTTP, static files are canonicalised under the root.

use std::net::{IpAddr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use axum::body::Body;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router as AxumRouter;
use serde_json::json;
use tokio::sync::oneshot;

use crate::ctx::{UiConfig, UiCtx, UiDeps};
use crate::frameio::FrameIo;
use crate::policy::Principal;
use crate::remote::{RemoteControl, RemoteEvents};

/// Content-Security-Policy for the served UI: same-origin scripts, no remote images.
pub(crate) const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
font-src 'self' data:; media-src 'self' data: blob:; connect-src 'self' data: ws://127.0.0.1:* ws://localhost:*; \
object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

/// The OpenClaw-compatible gateway endpoint.
pub struct UiServer {
    ctx: Arc<UiCtx>,
    shutdown: Mutex<Option<oneshot::Sender<()>>>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

/// 256 bits from the OS-seeded v4 UUID generator (hex).
fn random_token() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

impl UiServer {
    pub fn new(deps: UiDeps, cfg: UiConfig) -> Self {
        let token = cfg.token.clone().filter(|t| t.len() >= 16).unwrap_or_else(random_token);
        Self { ctx: UiCtx::new(deps, cfg, token), shutdown: Mutex::new(None), tasks: Mutex::new(Vec::new()) }
    }

    /// Bind, spawn the event translator and start serving. Returns the bound address.
    /// Fails for non-loopback bind addresses.
    pub async fn start(&self) -> Result<SocketAddr> {
        if let Some(a) = self.ctx.local_addr() {
            return Ok(a);
        }
        let bind = self.ctx.cfg.bind;
        if !bind.is_loopback() {
            return Err(anyhow!("refusing to bind non-loopback address {bind}"));
        }
        let listener = tokio::net::TcpListener::bind(SocketAddr::new(bind, self.ctx.cfg.port)).await?;
        let addr = listener.local_addr()?;
        if !addr.ip().is_loopback() {
            return Err(anyhow!("listener is not loopback: {addr}"));
        }
        *crate::ctx::lk(&self.ctx.addr) = Some(addr);

        self.ctx.load_state().await;
        // the default model, routing, aliases, auto-approve, instructions and checkpoints the user saved, before the
        // first chat can start (the host builds the engine with built-in defaults)
        let restored = crate::methods::restore_saved_settings(&self.ctx).await;
        if restored > 0 {
            tracing::info!("restored {restored} saved engine setting(s)");
        }
        if let Err(e) = self.ctx.create_main_session(crate::convert::MAIN_AGENT).await {
            tracing::warn!("could not create the main session: {e}");
        }

        self.ctx.closing.send_replace(false);
        let (tx, rx) = oneshot::channel::<()>();
        *self.shutdown.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut events) = self.ctx.deps.hub.take_receiver() {
            // The translator never ends on its own (the hub keeps its sender): it stops with the server and gives the
            // receiver back, so `stop` does not wait for it and a later `start` translates again.
            let ctx = self.ctx.clone();
            let mut closing = self.ctx.closing.subscribe();
            tasks.push(tokio::spawn(async move {
                tokio::select! {
                    _ = crate::translate::run_loop(ctx.clone(), &mut events) => {}
                    _ = async { let _ = closing.wait_for(|c| *c).await; } => {}
                }
                ctx.deps.hub.restore_receiver(events);
            }));
        }
        let app = AxumRouter::new().fallback(any(handler)).with_state(self.ctx.clone());
        tasks.push(tokio::spawn(async move {
            // every socket gets a read budget that applies between the WebSocket upgrade and the token check (S2-76)
            let listener = crate::read_gate::GatedListener::new(listener);
            let _ = axum::serve(listener, app.into_make_service_with_connect_info::<crate::read_gate::ConnGate>())
                .with_graceful_shutdown(async move {
                    let _ = rx.await;
                })
                .await;
        }));
        Ok(addr)
    }

    /// `http://127.0.0.1:<port>/#token=<token>` (the UI picks the token up from the fragment).
    pub fn url_with_token(&self) -> String {
        format!("{}/#token={}", self.url(), self.ctx.token)
    }

    /// Base URL without the token.
    pub fn url(&self) -> String {
        let addr = self.ctx.local_addr().unwrap_or_else(|| SocketAddr::new(self.ctx.cfg.bind, self.ctx.cfg.port));
        format!("http://{}", authority(addr))
    }

    pub fn token(&self) -> &str {
        &self.ctx.token
    }

    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.ctx.local_addr()
    }

    /// Attach the remote-access service (`pm-remote`, or `FakeRemote` in tests). Until then `polymind.remote.*` answers
    /// "not available" ([`crate::NullRemote`]). May be called before or after [`UiServer::start`]; a second call replaces the first.
    pub fn attach_remote(&self, remote: Arc<dyn RemoteControl>) {
        remote.bind(RemoteEvents::new(&self.ctx));
        *self.ctx.remote.write().unwrap_or_else(|e| e.into_inner()) = remote;
        crate::remote::emit_changed(&self.ctx, "status", serde_json::Value::Null);
    }

    /// Serve one phone session that arrives through the relay tunnel, over `io` (see [`crate::ChannelIo`]) as `principal`.
    /// Runs the same `connect.challenge` / `connect` / `hello-ok` flow as a loopback window; the loopback listener, its
    /// Host / Origin checks and the token are not involved. Resolves when the session ends. Call after [`UiServer::start`].
    pub fn serve_session(&self, io: Box<dyn FrameIo>, principal: Principal) -> impl std::future::Future<Output = ()> + Send + 'static {
        crate::conn::serve_io(self.ctx.clone(), io, principal)
    }

    /// The shared context (the attached remote service is `ctx().remote()`).
    pub fn ctx(&self) -> Arc<UiCtx> {
        self.ctx.clone()
    }

    /// How long a phone's dangerous allow waits for the user at the computer before it is denied (default 2 minutes).
    pub fn set_remote_confirm_timeout(&self, d: std::time::Duration) {
        self.ctx.confirm_timeout_ms.store(d.as_millis() as u64, std::sync::atomic::Ordering::SeqCst);
    }

    /// Stop serving and drop all connections.
    pub async fn stop(&self) {
        // open WebSocket / phone sessions run in their own tasks, outside axum's graceful shutdown: tell them to close
        self.ctx.closing.send_replace(true);
        if let Some(tx) = self.shutdown.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(());
        }
        let tasks: Vec<_> = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(|e| e.into_inner()));
        for mut t in tasks {
            if tokio::time::timeout(std::time::Duration::from_millis(1500), &mut t).await.is_err() {
                t.abort();
            }
        }
        *crate::ctx::lk(&self.ctx.addr) = None;
    }
}

fn authority(addr: SocketAddr) -> String {
    match addr.ip() {
        IpAddr::V6(v6) => format!("[{v6}]:{}", addr.port()),
        IpAddr::V4(v4) => format!("{v4}:{}", addr.port()),
    }
}

// ------------------------------------------------------------------- origin / host policy

/// `Host` must be exactly one of the loopback spellings of the bound port.
pub(crate) fn host_allowed(host: Option<&str>, port: u16) -> bool {
    let Some(h) = host else { return false };
    let h = h.to_ascii_lowercase();
    [format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}")].contains(&h)
}

/// Explicit allow-list: served UI origins, Tauri webviews, and configured extras. No wildcard.
pub(crate) fn origin_allowed(origin: &str, port: u16, extra: &[String]) -> bool {
    let o = origin.to_ascii_lowercase();
    if matches!(o.as_str(), "tauri://localhost" | "http://tauri.localhost" | "https://tauri.localhost") {
        return true;
    }
    if [format!("http://127.0.0.1:{port}"), format!("http://localhost:{port}"), format!("http://[::1]:{port}")].contains(&o) {
        return true;
    }
    extra.iter().any(|e| e.eq_ignore_ascii_case(origin))
}

// ------------------------------------------------------------------- handler

async fn handler(State(ctx): State<Arc<UiCtx>>, ConnectInfo(gate): ConnectInfo<crate::read_gate::ConnGate>, method: Method, uri: Uri, headers: HeaderMap, ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>) -> Response {
    let port = ctx.local_addr().map(|a| a.port()).unwrap_or(ctx.cfg.port);
    if !host_allowed(headers.get(header::HOST).and_then(|v| v.to_str().ok()), port) {
        return plain(StatusCode::FORBIDDEN, "forbidden host");
    }
    if let Ok(ws) = ws {
        let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
        match origin {
            Some(o) if origin_allowed(o, port, &ctx.cfg.allowed_origins) => {}
            _ => return plain(StatusCode::FORBIDDEN, "origin not allowed"),
        }
        // Frames up to MAX_PAYLOAD are for signed-in windows; until the token is proved the socket reads only
        // PRE_AUTH_READ_BUDGET bytes (read_gate.rs), so one big frame cannot make the server buffer it.
        gate.0.start_pre_auth();
        return ws
            .max_message_size(crate::conn::MAX_PAYLOAD)
            .max_frame_size(crate::conn::MAX_PAYLOAD)
            .on_upgrade(move |s| crate::conn::serve(ctx, s, gate.0));
    }
    if method != Method::GET && method != Method::HEAD {
        return plain(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
    }
    let path = uri.path();
    if path == "/control-ui-config.json" || path == "/__openclaw__/control-ui-config.json" {
        // never contains the token
        let body = json!({
            "basePath": "",
            "assistantName": ctx.cfg.assistant_name,
            "assistantAvatar": "",
            "assistantAgentId": ctx.default_agent_id(),
            "serverVersion": ctx.cfg.server_version,
            "localMediaPreviewRoots": [],
            "embedSandbox": "scripts",
            "allowExternalEmbedUrls": false,
        });
        return secure(Response::builder().status(StatusCode::OK).header(header::CONTENT_TYPE, "application/json; charset=utf-8"), Body::from(body.to_string()));
    }
    match &ctx.cfg.static_dir {
        Some(dir) => serve_static(dir.clone(), path.to_string(), method == Method::HEAD).await,
        None => plain(StatusCode::NOT_FOUND, "Polymind gateway: no UI configured (connect a client over WebSocket)"),
    }
}

/// CSP for an HTML document: inline scripts of the (trusted, locally built) page are allowed by hash only.
pub(crate) fn csp_for_html(html: &str) -> String {
    use base64::Engine as _;
    use sha2::{Digest, Sha256};
    let mut hashes = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find("<script") {
        let tail = &rest[i..];
        let Some(open_end) = tail.find('>') else { break };
        let tag = &tail[..open_end];
        let Some(close) = tail.find("</script>") else { break };
        if !tag.contains(" src=") && close > open_end {
            let body = &tail[open_end + 1..close];
            if !body.trim().is_empty() {
                let h = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(body.as_bytes()));
                hashes.push(format!("'sha256-{h}'"));
            }
        }
        rest = &tail[close + 9..];
    }
    if hashes.is_empty() {
        return CSP.to_string();
    }
    CSP.replacen("script-src 'self'", &format!("script-src 'self' {}", hashes.join(" ")), 1)
}

fn secure(b: axum::http::response::Builder, body: Body) -> Response {
    b.header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"))
        .header(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP))
        .header(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"))
        .header("x-frame-options", HeaderValue::from_static("DENY"))
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn plain(status: StatusCode, msg: &'static str) -> Response {
    secure(Response::builder().status(status).header(header::CONTENT_TYPE, "text/plain; charset=utf-8"), Body::from(msg))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    while i < b.len() {
        // byte-wise: slicing the `str` at i+1..i+3 panics when a multi-byte character follows the '%'
        if b[i] == b'%' && i + 3 <= b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Map a URL path to a path under `root`; rejects `..`, drive prefixes, absolute components and NULs.
pub(crate) fn safe_join(root: &Path, url_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(url_path.trim_start_matches('/'));
    if decoded.contains('\0') {
        return None;
    }
    let mut out = root.to_path_buf();
    for c in PathBuf::from(decoded.replace('\\', "/")).components() {
        match c {
            // A ':' marks a Windows drive letter or alternate data stream; reject it on every platform.
            Component::Normal(p) if p.to_string_lossy().contains(':') => return None,
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

/// The UI is built with relative asset URLs (`./assets/..`). On a deep link or a reload at `/chat/main` they would
/// resolve to `/chat/assets/..` (404, blank page), so the served HTML pins the base to the site root.
fn pin_base_href(html: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(html);
    if text.contains("<base ") {
        return html.to_vec();
    }
    // `<head>` / `<head lang=..>`, never `<header>` inside the body
    let lower = text.to_ascii_lowercase();
    let head = lower.match_indices("<head").map(|(i, _)| i).find(|&i| matches!(lower.as_bytes().get(i + 5), Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')));
    match head.and_then(|i| text[i..].find('>').map(|j| i + j + 1)) {
        Some(at) => format!("{}<base href=\"/\">{}", &text[..at], &text[at..]).into_bytes(),
        None => html.to_vec(),
    }
}

async fn serve_static(root: PathBuf, url_path: String, head: bool) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        let root = std::fs::canonicalize(&root).ok()?;
        let is_asset = url_path.rsplit('/').next().is_some_and(|f| f.contains('.'));
        let candidate = safe_join(&root, &url_path)?;
        let mut file = if candidate.is_file() {
            candidate
        } else if candidate.is_dir() && candidate.join("index.html").is_file() {
            candidate.join("index.html")
        } else if is_asset {
            return None;
        } else {
            root.join("index.html") // SPA fallback
        };
        // symlinks must not lead out of the root
        file = std::fs::canonicalize(&file).ok()?;
        if !file.starts_with(&root) {
            return None;
        }
        let mut bytes = std::fs::read(&file).ok()?;
        let mime = mime_guess::from_path(&file).first_or_octet_stream().to_string();
        if mime.starts_with("text/html") {
            bytes = pin_base_href(&bytes);
        }
        let csp = mime.starts_with("text/html").then(|| csp_for_html(&String::from_utf8_lossy(&bytes)));
        Some((bytes, mime, csp))
    })
    .await;
    match res {
        Ok(Some((bytes, mime, csp))) => {
            // HEAD names the length GET would send
            let builder = Response::builder().status(StatusCode::OK).header(header::CONTENT_TYPE, mime).header(header::CONTENT_LENGTH, bytes.len());
            let mut r = secure(builder, if head { Body::empty() } else { Body::from(bytes) });
            if let Some(v) = csp.and_then(|c| HeaderValue::from_str(&c).ok()) {
                r.headers_mut().insert(header::CONTENT_SECURITY_POLICY, v);
            }
            r
        }
        _ => plain(StatusCode::NOT_FOUND, "not found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// qa7 system 10: HEAD names the length GET would send.
    #[tokio::test]
    async fn head_has_the_length_of_get() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<html><head></head><body>hi</body></html>").unwrap();
        let get = serve_static(dir.path().into(), "/".into(), false).await;
        let head = serve_static(dir.path().into(), "/".into(), true).await;
        assert_eq!(get.headers()[header::CONTENT_LENGTH], head.headers()[header::CONTENT_LENGTH]);
        let body = axum::body::to_bytes(get.into_body(), 1 << 20).await.unwrap();
        assert_eq!(head.headers()[header::CONTENT_LENGTH], body.len().to_string().as_str());
        assert!(axum::body::to_bytes(head.into_body(), 1 << 20).await.unwrap().is_empty());
    }

    #[test]
    fn origin_policy() {
        assert!(origin_allowed("http://127.0.0.1:4000", 4000, &[]));
        assert!(origin_allowed("http://localhost:4000", 4000, &[]));
        assert!(!origin_allowed("http://localhost:4001", 4000, &[]));
        assert!(!origin_allowed("https://evil.example", 4000, &[]));
        assert!(!origin_allowed("http://127.0.0.1.evil.example:4000", 4000, &[]));
        assert!(!origin_allowed("null", 4000, &[]));
        assert!(!origin_allowed("", 4000, &[]));
        assert!(origin_allowed("tauri://localhost", 4000, &[]));
        assert!(origin_allowed("http://localhost:5173", 4000, &["http://localhost:5173".into()]));
    }

    #[test]
    fn inline_scripts_are_hashed() {
        let html = "<script>alert(1)</script><script src=\"x.js\"></script><script type=\"module\">1+1</script>";
        let csp = csp_for_html(html);
        assert_eq!(csp.matches("'sha256-").count(), 2, "{csp}");
        assert!(!csp.contains("script-src 'self' 'unsafe-inline'"));
        assert_eq!(csp_for_html("<p>none</p>"), CSP);
    }

    #[test]
    fn host_policy() {
        assert!(host_allowed(Some("127.0.0.1:4000"), 4000));
        assert!(host_allowed(Some("localhost:4000"), 4000));
        assert!(!host_allowed(Some("127.0.0.1:4001"), 4000));
        assert!(!host_allowed(Some("evil.com:4000"), 4000));
        assert!(!host_allowed(Some("127.0.0.1.evil.com:4000"), 4000));
        assert!(!host_allowed(None, 4000));
    }

    #[test]
    fn traversal_is_rejected() {
        let root = Path::new("/srv/ui");
        assert!(safe_join(root, "/../secret").is_none());
        assert!(safe_join(root, "/a/%2e%2e/b").is_none());
        assert!(safe_join(root, "/a/..%5c..%5csecret").is_none());
        assert!(safe_join(root, "/C:/Windows/win.ini").is_none());
        assert!(safe_join(root, "/a%00b").is_none());
        assert_eq!(safe_join(root, "/assets/x.js"), Some(root.join("assets").join("x.js")));
    }

    #[test]
    fn percent_decoding_never_panics_on_multibyte_input() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("%C3%A9"), "é");
        assert_eq!(percent_decode("%aé"), "%aé");
        assert_eq!(percent_decode("%é"), "%é");
        assert_eq!(percent_decode("x%"), "x%");
        assert_eq!(percent_decode("x%4"), "x%4");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert!(safe_join(Path::new("/srv/ui"), "/%a\u{e9}/x").is_some());
    }

    #[test]
    fn base_href_goes_into_head_not_header() {
        let pin = |s: &str| String::from_utf8(pin_base_href(s.as_bytes())).unwrap();
        assert_eq!(pin("<body><header>x</header></body>"), "<body><header>x</header></body>");
        assert_eq!(pin("<HEAD lang=\"tr\"><title>ş</title></HEAD>"), "<HEAD lang=\"tr\"><base href=\"/\"><title>ş</title></HEAD>");
        assert_eq!(pin("<header>a</header><head><meta></head>"), "<header>a</header><head><base href=\"/\"><meta></head>");
        assert_eq!(pin("<head><base href=\"/x/\"></head>"), "<head><base href=\"/x/\"></head>");
    }

    #[tokio::test]
    async fn static_serving_is_confined() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<html>ok</html>").unwrap();
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("assets").join("a.js"), "1").unwrap();
        let root = dir.path().to_path_buf();
        assert_eq!(serve_static(root.clone(), "/".into(), false).await.status(), StatusCode::OK);
        assert_eq!(serve_static(root.clone(), "/chat/some-route".into(), false).await.status(), StatusCode::OK);
        assert_eq!(serve_static(root.clone(), "/assets/a.js".into(), false).await.status(), StatusCode::OK);
        assert_eq!(serve_static(root.clone(), "/assets/missing.js".into(), false).await.status(), StatusCode::NOT_FOUND);
        assert_eq!(serve_static(root.clone(), "/../Cargo.toml".into(), false).await.status(), StatusCode::NOT_FOUND);
        assert_eq!(serve_static(root.clone(), "/assets".into(), false).await.status(), StatusCode::OK); // falls back to index, never a listing
        std::fs::write(dir.path().join("index.html"), "<!doctype html><html><head><meta charset=\"utf-8\"><link href=\"./assets/a.css\"></head></html>").unwrap();
        let body = axum::body::to_bytes(serve_static(root.clone(), "/chat/main".into(), false).await.into_body(), 1 << 20).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(body.contains("<head><base href=\"/\"><meta"), "deep links must keep resolving ./assets from the root: {body}");
        let r = serve_static(root, "/".into(), false).await;
        assert!(r.headers().get(header::CONTENT_SECURITY_POLICY).is_some());
        assert_eq!(r.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
    }
}
