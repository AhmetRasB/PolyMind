//! Shared state, router assembly, CORS and security headers, health and metrics endpoints.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::config::Config;
use crate::db::Db;
use crate::github::GithubApi;
use crate::limits::RateLimiter;
use crate::mailer::Mailer;
use crate::obs::Metrics;
use crate::util::Clock;
use crate::ws::Hub;

pub struct AppState {
    pub cfg: Config,
    pub db: Db,
    pub clock: Clock,
    pub limiter: RateLimiter,
    /// `None` when SMTP is not configured: email sign-in answers `MAIL_UNAVAILABLE`.
    pub mailer: Option<Arc<dyn Mailer>>,
    pub github: Arc<dyn GithubApi>,
    pub hub: Arc<Hub>,
    pub metrics: Metrics,
    pub shutdown: CancellationToken,
}

impl AppState {
    pub fn new(cfg: Config, db: Db, mailer: Option<Arc<dyn Mailer>>, github: Arc<dyn GithubApi>) -> Arc<AppState> {
        let hub = Arc::new(Hub::new(cfg.ws.clone()));
        Arc::new(AppState {
            cfg,
            db,
            clock: Clock::default(),
            limiter: RateLimiter::default(),
            mailer,
            github,
            hub,
            metrics: Metrics::default(),
            shutdown: CancellationToken::new(),
        })
    }

    pub fn origin_allowed(&self, origin: &str) -> bool {
        self.cfg.allowed_origins.iter().any(|o| o == origin.trim_end_matches('/'))
    }
}

/// Largest request body any endpoint accepts.
pub const BODY_LIMIT: usize = 64 * 1024;

/// What `/healthz` reports as the build: the commit the image was built from (`PM_RELAY_BUILD`, set by the Dockerfile),
/// so a stale deployment can be told apart from the reviewed code. Never the crate version, which does not change.
pub const BUILD: &str = match option_env!("PM_RELAY_BUILD") {
    Some(b) => b,
    None => "dev",
};

pub fn router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .merge(crate::auth::routes())
        .merge(crate::devices::routes())
        .merge(crate::offers::routes())
        .merge(crate::account::routes())
        .route("/v1/ws", get(crate::ws::upgrade))
        .route("/healthz", get(healthz))
        .route("/metrics", get(metrics))
        .route_layer(middleware::from_fn(request_log))
        // Unknown paths and methods answer in the documented error format, not with an empty body.
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed);
    api.layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn_with_state(state.clone(), cors_and_headers))
        .with_state(state)
}

async fn not_found() -> Response {
    crate::error::ApiError::not_found("NOT_FOUND", "no such endpoint").into_response()
}

async fn method_not_allowed() -> Response {
    crate::error::ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "METHOD_NOT_ALLOWED", "this method is not allowed here").into_response()
}

/// One log line per request: method, route template (never the real path or query), status, time.
async fn request_log(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let route = req.extensions().get::<MatchedPath>().map(|m| m.as_str().to_string()).unwrap_or_default();
    let start = Instant::now();
    let resp = next.run(req).await;
    tracing::info!(method = %method, route = %route, status = resp.status().as_u16(), ms = start.elapsed().as_millis() as u64, "request");
    resp
}

async fn cors_and_headers(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let origin = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()).map(|s| s.to_string());
    let allowed = origin.as_deref().filter(|o| state.origin_allowed(o)).map(|s| s.to_string());
    let is_preflight = req.method() == Method::OPTIONS && req.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let mut resp = if is_preflight {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };
    let h = resp.headers_mut();
    if let Some(o) = allowed {
        if let Ok(v) = HeaderValue::from_str(&o) {
            h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
        }
        h.insert(header::VARY, HeaderValue::from_static("Origin"));
        if is_preflight {
            h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, PATCH, DELETE, OPTIONS"));
            h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("authorization, content-type"));
            h.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
        }
    }
    h.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    h.insert(HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    // Browsers ignore it over plain http (local development), and keep later visits on https once they saw it.
    h.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    resp
}

async fn healthz(State(state): State<Arc<AppState>>) -> Response {
    match state.db.call(|c| Ok(c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))?)).await {
        Ok(_) => Json(json!({ "status": "ok", "build": BUILD })).into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "status": "db_unavailable" }))).into_response(),
    }
}

/// Counts only. Reachable from the loopback peer (or a trusted proxy peer) only, and never through the tunnel
/// (Cloudflare always adds `CF-Connecting-IP`).
async fn metrics(State(state): State<Arc<AppState>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, req: Request) -> Response {
    // A trusted proxy peer without the tunnel's header is a local request through the published port (`curl` on the host).
    let local = peer.ip().is_loopback() || state.cfg.trusted_proxies.iter().any(|n| n.contains(peer.ip()));
    if !local || req.headers().contains_key("cf-connecting-ip") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mails = state.limiter.count("mail:global", 3600, state.clock.now());
    (StatusCode::OK, [(header::CONTENT_TYPE, "text/plain; version=0.0.4")], state.metrics.render(mails)).into_response()
}

/// Bind and serve until `state.shutdown` is cancelled. Returns the bound address through `bound`
/// before serving (tests bind port 0).
pub async fn serve(state: Arc<AppState>, listener: tokio::net::TcpListener) -> anyhow::Result<()> {
    let app = router(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let shutdown = state.shutdown.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown.cancelled().await;
            // Sockets get a CLOSE and a going-away status, then the server stops accepting.
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        })
        .await?;
    Ok(())
}
