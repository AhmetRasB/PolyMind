//! HTTP surface: OpenAI + Anthropic compatible endpoints, webhooks, health.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures::StreamExt;
use pm_types::*;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::common::*;
use crate::{anthropic, openai, routing, Gateway};

pub(crate) fn build_app(gw: Arc<Gateway>, extra: Option<Router>) -> Router {
    let mut app = Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(list_models))
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/messages", post(messages))
        .route("/v1/messages/count_tokens", post(count_tokens))
        .route("/hooks/{id}", post(automation_hook))
        .route("/channels/webhook/{id}", post(channel_webhook))
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(gw.clone());
    if let Some(e) = extra {
        app = app.merge(e);
    }
    app.layer(middleware::from_fn_with_state(gw, guard))
}

// ------------------------------------------------------------- auth ----

fn is_local_origin(origin: &str) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    let rest = o.split("://").nth(1).unwrap_or(&o);
    let host = rest.split('/').next().unwrap_or("");
    let host = host.rsplit_once(':').map(|(h, p)| if p.chars().all(|c| c.is_ascii_digit()) { h } else { host }).unwrap_or(host);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    // exact host match only: a prefix test would also accept `tauri://localhost.evil.example`
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "tauri.localhost")
}

/// Constant-time string comparison (no early exit on the first differing byte).
pub(crate) fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = (a.len() ^ b.len()) as u64;
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= u64::from(x ^ y);
    }
    std::hint::black_box(diff) == 0
}

/// Is the `Host` header a loopback authority (`localhost`, `127.0.0.1`, `[::1]`, optional port)?
/// A DNS-rebinding page reaches the gateway with `Host: attacker.example`.
fn host_is_loopback(headers: &HeaderMap) -> bool {
    let Some(h) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    let h = h.trim().to_ascii_lowercase();
    let name = if let Some(rest) = h.strip_prefix('[') {
        match rest.split_once(']') {
            Some((ip, tail)) if tail.is_empty() || (tail.starts_with(':') && tail[1..].chars().all(|c| c.is_ascii_digit())) => ip.to_string(),
            _ => return false,
        }
    } else {
        match h.rsplit_once(':') {
            Some((n, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => n.to_string(),
            Some(_) => return false,
            None => h.clone(),
        }
    };
    matches!(name.as_str(), "localhost" | "127.0.0.1" | "::1")
}

/// Headers a reverse proxy / tunnel (cloudflared, ngrok, nginx, tailscale funnel ...) adds. In no-key mode the
/// gateway trusts loopback peers, which a same-machine proxy would turn into "the whole internet".
fn has_proxy_headers(headers: &HeaderMap) -> bool {
    ["forwarded", "x-forwarded-for", "x-forwarded-host", "x-forwarded-proto", "x-forwarded-port", "x-real-ip", "cf-connecting-ip", "true-client-ip", "x-original-forwarded-for", "cf-ray", "x-envoy-external-address"]
        .iter()
        .any(|h| headers.contains_key(*h))
}

fn presented_key(headers: &HeaderMap) -> Option<String> {
    if let Some(v) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        let v = v.trim();
        // the auth scheme is case-insensitive (RFC 9110): `Bearer`, `bearer` and `BEARER` all work
        let k = match v.split_once(' ') {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("bearer") => rest,
            _ => v,
        };
        return Some(k.trim().to_string());
    }
    headers.get("x-api-key").and_then(|v| v.to_str().ok()).map(|s| s.trim().to_string())
}

fn err_response(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({"error": {"message": msg, "type": "invalid_request_error", "code": status.as_u16()}}))).into_response()
}

async fn guard(State(gw): State<Arc<Gateway>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    let keys = gw.cfg.read().await.api_keys.clone();
    let origin = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()).map(String::from);
    // Without API keys the gateway is a loopback-only, no-auth service: refuse
    // cross-site browser calls so a random web page cannot spend the user's keys.
    let origin_ok = match (&origin, keys.is_empty()) {
        (Some(o), true) => is_local_origin(o),
        _ => true,
    };
    let cors = |mut resp: Response| {
        if let Some(o) = &origin {
            if origin_ok {
                if let Ok(v) = HeaderValue::from_str(o) {
                    let h = resp.headers_mut();
                    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
                    h.insert(header::VARY, HeaderValue::from_static("Origin"));
                    h.insert(
                        header::ACCESS_CONTROL_ALLOW_HEADERS,
                        HeaderValue::from_static("authorization, content-type, x-api-key, anthropic-version, anthropic-beta"),
                    );
                    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, OPTIONS"));
                }
            }
        }
        resp
    };
    if req.method() == Method::OPTIONS {
        let r = if origin_ok { StatusCode::NO_CONTENT.into_response() } else { StatusCode::FORBIDDEN.into_response() };
        return cors(r);
    }
    if !origin_ok {
        return err_response(StatusCode::FORBIDDEN, "cross-origin requests are not allowed without an API key");
    }
    if keys.is_empty() {
        // No-key mode = "only this machine, only Polymind-local callers". Enforce it:
        // loopback Host (DNS rebinding) and no reverse-proxy headers (a same-machine tunnel looks like loopback).
        if !host_is_loopback(req.headers()) {
            return err_response(StatusCode::FORBIDDEN, "no API key configured: requests must use a loopback Host (localhost / 127.0.0.1 / [::1])");
        }
        if has_proxy_headers(req.headers()) {
            return err_response(StatusCode::FORBIDDEN, "no API key configured: proxied/forwarded requests are not allowed; configure an API key to expose the gateway");
        }
    }
    if req.uri().path() == "/health" {
        return cors(next.run(req).await);
    }
    if keys.is_empty() {
        if !peer.ip().is_loopback() {
            return cors(err_response(StatusCode::UNAUTHORIZED, "no API key configured: only loopback clients are accepted"));
        }
    } else {
        // compare against every key without early exit (constant time per key)
        let ok = presented_key(req.headers()).map(|k| keys.iter().fold(false, |acc, x| acc | ct_eq(x, &k))).unwrap_or(false);
        if !ok {
            return cors(err_response(StatusCode::UNAUTHORIZED, "invalid or missing API key"));
        }
    }
    cors(next.run(req).await)
}

// --------------------------------------------------------- handlers ----

async fn health(State(gw): State<Arc<Gateway>>) -> Json<Value> {
    Json(json!({"status":"ok","requestsServed": gw.requests.load(Ordering::Relaxed)}))
}

async fn list_models(State(gw): State<Arc<Gateway>>) -> Json<Value> {
    let models = gw.router.list_models().await;
    let mut data: Vec<Value> = routing::VIRTUAL_IDS
        .iter()
        .map(|id| json!({"id": id, "object":"model", "created": 0, "owned_by":"polymind", "name": id}))
        .collect();
    for m in models {
        let (p_in, p_out) = match &m.pricing {
            Pricing::PerMillion { input, output } => (input / 1e6, output / 1e6),
            _ => (0.0, 0.0),
        };
        data.push(json!({
            "id": m.model_ref().to_string(),
            "object": "model",
            "created": 0,
            "owned_by": m.provider,
            "name": m.display_name,
            "description": m.description,
            "context_length": m.context_window,
            "max_output_tokens": m.max_output,
            "free": m.free,
            "pricing": {"prompt": p_in.to_string(), "completion": p_out.to_string()},
            "architecture": {"input_modalities": m.input_modalities, "output_modalities": m.output_modalities},
            "supported_parameters": if m.capabilities.tools { json!(["tools","tool_choice","temperature","max_tokens"]) } else { json!(["temperature","max_tokens"]) },
            "tags": m.tags,
        }));
    }
    Json(json!({"object":"list","data":data}))
}

fn bad(msg: impl AsRef<str>) -> Response {
    err_response(StatusCode::BAD_REQUEST, msg.as_ref())
}

fn status_of(e: &ProviderError) -> StatusCode {
    StatusCode::from_u16(error_status(e).0).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
}

#[derive(Clone, Copy, PartialEq)]
enum Flavor {
    OpenAi,
    Anthropic,
}

struct Prepared {
    req: ChatRequest,
    target: RouteTarget,
    prefs: RoutingPrefs,
    stream: bool,
}

async fn chat_completions(State(gw): State<Arc<Gateway>>, body: Bytes) -> Response {
    let v: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return bad(format!("invalid JSON: {e}")),
    };
    match openai::parse_chat_request(&v) {
        Ok(p) => serve(gw, Flavor::OpenAi, Prepared { req: p.req, target: p.target, prefs: p.prefs, stream: p.stream }).await,
        Err(e) => bad(e),
    }
}

async fn messages(State(gw): State<Arc<Gateway>>, body: Bytes) -> Response {
    let v: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return bad(format!("invalid JSON: {e}")),
    };
    match anthropic::parse_messages_request(&v) {
        Ok(p) => serve(gw, Flavor::Anthropic, Prepared { req: p.req, target: p.target, prefs: p.prefs, stream: p.stream }).await,
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"type":"error","error":{"type":"invalid_request_error","message":e}}))).into_response(),
    }
}

async fn count_tokens(body: Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    Json(json!({"input_tokens": anthropic::estimate_tokens(&v)})).into_response()
}

fn error_response(flavor: Flavor, e: &ProviderError) -> Response {
    let body = match flavor {
        Flavor::OpenAi => openai::error_json(e),
        Flavor::Anthropic => anthropic::error_json(e),
    };
    (status_of(e), Json(body)).into_response()
}

async fn serve(gw: Arc<Gateway>, flavor: Flavor, p: Prepared) -> Response {
    gw.requests.fetch_add(1, Ordering::Relaxed);
    let started = Instant::now();
    let cancel = CancellationToken::new();
    let (used, stream) = match gw.router.chat_stream(&p.target, &p.prefs, p.req, cancel.clone()).await {
        Ok(x) => x,
        Err(e) => {
            return error_response(flavor, &e);
        }
    };
    let model_str = used.to_string();
    if p.stream {
        let enc: Box<dyn Encoder> = match flavor {
            Flavor::OpenAi => Box::new(openai::ChunkEncoder::new(&model_str)),
            Flavor::Anthropic => Box::new(anthropic::EventEncoder::new(&model_str)),
        };
        let (tx, rx) = mpsc::channel::<SseItem>(128);
        tokio::spawn(pump(stream, cancel, enc, tx));
        let body = futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| {
                let mut ev = Event::default().data(item.data);
                if let Some(n) = item.event {
                    ev = ev.event(n);
                }
                (Ok::<Event, Infallible>(ev), rx)
            })
        });
        return Sse::new(body).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))).into_response();
    }

    // non-streaming: aggregate
    let _guard = cancel.clone().drop_guard();
    let mut stream = stream;
    let mut agg = Aggregate::default();
    let mut ttft = None;
    let mut err: Option<ProviderError> = None;
    while let Some(ev) = stream.next().await {
        match ev {
            Ok(ev) => {
                if ttft.is_none() && matches!(ev, StreamEvent::TextDelta { .. } | StreamEvent::ThinkingDelta { .. } | StreamEvent::ToolCallStart { .. }) {
                    ttft = Some(started.elapsed().as_millis() as u64);
                }
                agg.push(&ev);
            }
            Err(e) => {
                err = Some(e);
                break;
            }
        }
    }
    if let Some(e) = err {
        return error_response(flavor, &e);
    }
    match flavor {
        Flavor::OpenAi => Json(openai::completion_json(&format!("chatcmpl-{}", new_id()), now_ms() / 1000, &model_str, &agg)).into_response(),
        Flavor::Anthropic => Json(anthropic::message_json(&format!("msg_{}", new_id()), &model_str, &agg)).into_response(),
    }
}

async fn pump(mut stream: ChatStream, cancel: CancellationToken, mut enc: Box<dyn Encoder>, tx: mpsc::Sender<SseItem>) {
    let mut error: Option<String> = None;
    'outer: loop {
        let next = tokio::select! {
            _ = tx.closed() => { cancel.cancel(); error = Some("client disconnected".into()); break; }
            n = stream.next() => n,
        };
        match next {
            None => break,
            Some(Ok(ev)) => {
                for item in enc.push(&ev) {
                    if tx.send(item).await.is_err() {
                        cancel.cancel();
                        error = Some("client disconnected".into());
                        break 'outer;
                    }
                }
            }
            Some(Err(e)) => {
                error = Some(e.to_string());
                for item in enc.error(&e) {
                    let _ = tx.send(item).await;
                }
                break;
            }
        }
    }
    if error.is_none() {
        for item in enc.finish() {
            let _ = tx.send(item).await;
        }
    }
}

// --------------------------------------------------------- webhooks ----

#[derive(serde::Deserialize, Default)]
struct HookQuery {
    wait: Option<String>,
    secret: Option<String>,
}

/// The per-webhook secret presented by the caller: `X-Polymind-Hook-Secret` header or `?secret=`.
fn presented_hook_secret(headers: &HeaderMap, query: Option<&str>) -> Option<String> {
    headers
        .get("x-polymind-hook-secret")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .or_else(|| query.map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
}

/// Constant-time check of a presented webhook secret against the stored one. No stored secret = reject.
pub(crate) fn hook_secret_ok(stored: Option<&str>, presented: Option<&str>) -> bool {
    match (stored.filter(|s| !s.is_empty()), presented) {
        (Some(s), Some(p)) => ct_eq(s, p),
        (Some(s), None) => {
            let _ = ct_eq(s, "");
            false
        }
        (None, _) => false,
    }
}

async fn automation_hook(
    State(gw): State<Arc<Gateway>>,
    Path(id): Path<String>,
    Query(q): Query<HookQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // Authenticate before revealing anything (unknown id and wrong secret look the same).
    let stored = gw.secrets.get(&crate::sched::hook_secret_scope(&id), crate::sched::HOOK_SECRET_LABEL).await;
    if !hook_secret_ok(stored.as_deref(), presented_hook_secret(&headers, q.secret.as_deref()).as_deref()) {
        return err_response(StatusCode::UNAUTHORIZED, "invalid or missing webhook secret (X-Polymind-Hook-Secret)");
    }
    let a = gw.automations.lock().unwrap().get(&id).cloned();
    let Some(a) = a else { return err_response(StatusCode::NOT_FOUND, "unknown automation") };
    if !a.enabled || !matches!(a.schedule, Schedule::Webhook) {
        return err_response(StatusCode::CONFLICT, "automation is disabled or not webhook-triggered");
    }
    let payload: Value = serde_json::from_slice(&body).unwrap_or_else(|_| {
        if body.is_empty() {
            Value::Null
        } else {
            Value::String(String::from_utf8_lossy(&body).to_string())
        }
    });
    gw.requests.fetch_add(1, Ordering::Relaxed);
    if q.wait.as_deref().map(|w| w == "1" || w == "true").unwrap_or(false) {
        return match gw.run_automation(a, Some(payload), true).await {
            Ok(sid) => Json(json!({"ok": true, "sessionId": sid})).into_response(),
            // the only `Invalid` here is "already running": a conflict the caller can retry, not a server fault
            Err(PmError::Invalid(m)) => err_response(StatusCode::CONFLICT, &m),
            Err(e) => err_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        };
    }
    let gw2 = gw.clone();
    tokio::spawn(async move {
        if let Err(e) = gw2.run_automation(a, Some(payload), true).await {
            tracing::warn!("webhook automation failed: {e}");
        }
    });
    (StatusCode::ACCEPTED, Json(json!({"ok": true}))).into_response()
}

async fn channel_webhook(
    State(gw): State<Arc<Gateway>>,
    Path(id): Path<String>,
    Query(q): Query<HookQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ctx = gw.channels.lock().unwrap().get(&id).cloned();
    let Some(ctx) = ctx else { return err_response(StatusCode::UNAUTHORIZED, "invalid or missing webhook secret (X-Polymind-Hook-Secret)") };
    let stored = ctx.hook_secret().await;
    if !hook_secret_ok(stored.as_deref(), presented_hook_secret(&headers, q.secret.as_deref()).as_deref()) {
        return err_response(StatusCode::UNAUTHORIZED, "invalid or missing webhook secret (X-Polymind-Hook-Secret)");
    }
    if ctx.kind() != ChannelKind::Webhook || !ctx.enabled() {
        return err_response(StatusCode::CONFLICT, "channel is not an enabled webhook channel");
    }
    let (text, chat) = match serde_json::from_slice::<Value>(&body) {
        Ok(Value::Object(o)) => {
            let t = ["text", "message", "prompt", "content"].iter().find_map(|k| o.get(*k).and_then(|v| v.as_str())).unwrap_or("").to_string();
            let chat = o.get("chat").or_else(|| o.get("chatId")).and_then(|v| v.as_str()).unwrap_or("default").to_string();
            (t, chat)
        }
        Ok(Value::String(s)) => (s, "default".to_string()),
        _ => (String::from_utf8_lossy(&body).to_string(), "default".to_string()),
    };
    if text.trim().is_empty() {
        return bad("empty message");
    }
    gw.requests.fetch_add(1, Ordering::Relaxed);
    match ctx.run_chat(&chat, &text).await {
        Ok((sid, reply)) => Json(json!({"reply": reply, "sessionId": sid})).into_response(),
        Err(e) => err_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_origins() {
        assert!(is_local_origin("http://localhost:3000"));
        assert!(is_local_origin("http://127.0.0.1:5173"));
        assert!(is_local_origin("tauri://localhost"));
        assert!(is_local_origin("http://[::1]:8080"));
        assert!(!is_local_origin("https://evil.example.com"));
        assert!(!is_local_origin("https://localhost.evil.com"));
        assert!(!is_local_origin("tauri://localhost.evil.com"));
        assert!(is_local_origin("https://tauri.localhost"));
        assert!(!is_local_origin("null"));
    }

    #[test]
    fn constant_time_compare() {
        assert!(ct_eq("sk-abc", "sk-abc"));
        assert!(!ct_eq("sk-abc", "sk-abd"));
        assert!(!ct_eq("sk-abc", "sk-ab"));
        assert!(!ct_eq("", "x"));
        assert!(ct_eq("", ""));
        assert!(hook_secret_ok(Some("s"), Some("s")));
        assert!(!hook_secret_ok(Some("s"), None));
        assert!(!hook_secret_ok(None, Some("s")));
        assert!(!hook_secret_ok(Some(""), Some("")));
        assert!(!hook_secret_ok(None, None));
    }

    #[test]
    fn bearer_scheme_is_case_insensitive() {
        let h = |v: &str| {
            let mut m = HeaderMap::new();
            m.insert(header::AUTHORIZATION, HeaderValue::from_str(v).unwrap());
            m
        };
        for v in ["Bearer sk-1", "bearer sk-1", "BEARER  sk-1 ", "sk-1"] {
            assert_eq!(presented_key(&h(v)).as_deref(), Some("sk-1"), "{v}");
        }
        let mut m = HeaderMap::new();
        m.insert("x-api-key", HeaderValue::from_static(" sk-2 "));
        assert_eq!(presented_key(&m).as_deref(), Some("sk-2"));
        assert_eq!(presented_key(&HeaderMap::new()), None);
    }

    #[test]
    fn host_checks() {
        let h = |v: &str| {
            let mut m = HeaderMap::new();
            m.insert(header::HOST, HeaderValue::from_str(v).unwrap());
            m
        };
        for ok in ["localhost", "localhost:4141", "127.0.0.1:4141", "127.0.0.1", "[::1]:4141", "[::1]", "LOCALHOST:80"] {
            assert!(host_is_loopback(&h(ok)), "{ok}");
        }
        for bad in ["attacker.example", "localhost.attacker.example", "127.0.0.1.nip.io", "evil.com:4141", "192.168.1.5:4141", "0.0.0.0:4141", "[::2]:1", "localhost:abc"] {
            assert!(!host_is_loopback(&h(bad)), "{bad}");
        }
        assert!(!host_is_loopback(&HeaderMap::new()));
    }
}
