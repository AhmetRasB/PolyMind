//! Sign-in (GitHub device flow, email code / link), sessions, terms.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::error::{ApiError, ApiResult};
use crate::github::TokenPoll;
use crate::limits::Rule;
use crate::mailer::{MailError, MailTemplate};
use crate::obs::Metrics;
use crate::session::{self, issue, record_event, revoke_family, Authed};
use crate::util::{
    b64, ct_eq, hash_token, new_code, new_id, normalize_email, rand_bytes, sha256_hex, valid_email, ApiJson, ClientIp,
};

pub const CODE_TTL_SECS: i64 = 600;
pub const MAX_CODE_ATTEMPTS: i64 = 5;
const BLOCK_SECS: i64 = 30 * 24 * 3600;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/auth/github/start", post(github_start))
        .route("/v1/auth/github/poll", post(poll))
        .route("/v1/auth/email/start", post(email_start))
        .route("/v1/auth/email/verify", post(email_verify))
        .route("/v1/auth/email/poll", post(poll))
        .route("/v1/auth/email/link", get(link_page).post(link_confirm))
        .route("/v1/auth/poll", post(poll))
        .route("/v1/auth/refresh", post(refresh))
        .route("/v1/auth/logout", post(logout))
        .route("/v1/auth/terms", get(terms_get).post(terms_accept))
}

#[derive(Deserialize)]
struct StartReq {
    terms_version: Option<String>,
}

#[derive(Deserialize)]
struct EmailStartReq {
    email: String,
    terms_version: Option<String>,
}

#[derive(Deserialize)]
struct PollReq {
    request_id: String,
}

#[derive(Deserialize)]
struct VerifyReq {
    request_id: String,
    code: String,
}

#[derive(Deserialize)]
struct RefreshReq {
    refresh_token: String,
}

#[derive(Deserialize)]
struct TermsReq {
    version: String,
}

fn check_terms_at_start(state: &AppState, v: Option<String>) -> ApiResult<Option<String>> {
    match v {
        None => Ok(None),
        Some(v) if v == state.cfg.terms_version => Ok(Some(v)),
        Some(_) => Err(ApiError::terms_required(&state.cfg.terms_version)),
    }
}

fn new_request_id() -> String {
    b64(&rand_bytes::<32>())
}

fn rate_limited(state: &AppState, scope: &str, retry: u64) -> ApiError {
    Metrics::inc(&state.metrics.rate_limited_total);
    ApiError::rate_limited(scope, retry)
}

// ---------------------------------------------------------------- GitHub

async fn github_start(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, ApiJson(req): ApiJson<StartReq>) -> ApiResult<Json<Value>> {
    let terms = check_terms_at_start(&st, req.terms_version)?;
    let client_id = st
        .cfg
        .github_client_id
        .clone()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "GITHUB_UNAVAILABLE", "GitHub sign-in is not configured on this relay"))?;
    let now = st.clock.now();
    let key = format!("gh:ip:{ip}");
    st.limiter
        .try_acquire(&[Rule { key: &key, limit: 30, window_secs: 3600 }], now)
        .map_err(|d| rate_limited(&st, "ip", d.retry_after))?;
    let dc = st
        .github
        .start_device(&client_id)
        .await
        .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "UPSTREAM_ERROR", "GitHub did not answer"))?;
    let interval = dc.interval.max(st.cfg.poll_min_interval_secs);
    let id = new_request_id();
    let (rid, device_code, expires_in) = (id.clone(), dc.device_code.clone(), dc.expires_in as i64);
    st.db
        .call(move |c| {
            c.execute(
                "INSERT INTO auth_requests (id, kind, status, terms_version, device_code, interval_secs, created_at, expires_at) \
                 VALUES (?1, 'github', 'pending', ?2, ?3, ?4, ?5, ?6)",
                params![rid, terms, device_code, interval as i64, now, now + expires_in],
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({
        "request_id": id,
        "user_code": dc.user_code,
        "verification_uri": dc.verification_uri,
        "expires_in": dc.expires_in,
        "interval": interval,
    })))
}

#[derive(Debug, Clone)]
struct AuthReq {
    id: String,
    kind: String,
    status: String,
    terms_version: Option<String>,
    email: Option<String>,
    code_hash: Option<String>,
    attempts: i64,
    device_code: Option<String>,
    interval_secs: i64,
    fail_code: Option<String>,
    expires_at: i64,
}

const REQ_COLS: &str = "id, kind, status, terms_version, email, code_hash, attempts, device_code, interval_secs, fail_code, expires_at";

fn map_req(r: &rusqlite::Row<'_>) -> rusqlite::Result<AuthReq> {
    Ok(AuthReq {
        id: r.get(0)?,
        kind: r.get(1)?,
        status: r.get(2)?,
        terms_version: r.get(3)?,
        email: r.get(4)?,
        code_hash: r.get(5)?,
        attempts: r.get(6)?,
        device_code: r.get(7)?,
        interval_secs: r.get(8)?,
        fail_code: r.get(9)?,
        expires_at: r.get(10)?,
    })
}

fn load_req(conn: &Connection, id: &str) -> rusqlite::Result<Option<AuthReq>> {
    conn.query_row(&format!("SELECT {REQ_COLS} FROM auth_requests WHERE id = ?1"), [id], map_req).optional()
}

fn fail_error(code: &str, current_terms: &str) -> ApiError {
    match code {
        "TERMS_REQUIRED" => ApiError::terms_required(current_terms),
        "AUTH_DENIED" => ApiError::forbidden("AUTH_DENIED", "sign-in was denied"),
        "ACCOUNT_SUSPENDED" => ApiError::forbidden("ACCOUNT_SUSPENDED", "account is suspended"),
        "UPSTREAM_ERROR" => ApiError::new(StatusCode::BAD_GATEWAY, "UPSTREAM_ERROR", "the identity provider failed"),
        _ => ApiError::gone("AUTH_EXPIRED", "this sign-in request has expired"),
    }
}

fn mark_failed(conn: &Connection, id: &str, code: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE auth_requests SET status = 'failed', fail_code = ?2 WHERE id = ?1 AND status IN ('pending', 'approved')", params![id, code])?;
    Ok(())
}

type AccountRow = (String, i64, Option<i64>, Option<String>, Option<String>);
type RefreshRow = (String, String, i64, Option<i64>, Option<i64>, i64);

enum Identity {
    Email(String),
    Github { id: i64, email: Option<String> },
}

/// Find or create the account for a proven identity, record terms acceptance, mark the request
/// approved. On `TERMS_REQUIRED` and `ACCOUNT_SUSPENDED` the request is marked failed and nothing
/// else is written.
fn complete_request(conn: &Connection, req: &AuthReq, identity: &Identity, now: i64, current_terms: &str, ip: &str) -> ApiResult<String> {
    let accepted_now = req.terms_version.as_deref() == Some(current_terms);
    let found: Option<AccountRow> = match identity {
        Identity::Email(e) => conn
            .query_row("SELECT id, suspended, github_id, email, terms_version FROM accounts WHERE email = ?1", [e], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?,
        Identity::Github { id, email } => {
            let by_id = conn
                .query_row("SELECT id, suspended, github_id, email, terms_version FROM accounts WHERE github_id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .optional()?;
            match (by_id, email) {
                (Some(a), _) => Some(a),
                (None, Some(e)) => conn
                    .query_row("SELECT id, suspended, github_id, email, terms_version FROM accounts WHERE email = ?1", [e], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                    })
                    .optional()?,
                (None, None) => None,
            }
        }
    };
    let (account_id, stored_terms) = match found {
        Some((id, suspended, gh, email, terms)) => {
            if suspended != 0 {
                mark_failed(conn, &req.id, "ACCOUNT_SUSPENDED")?;
                return Err(fail_error("ACCOUNT_SUSPENDED", current_terms));
            }
            if let Identity::Github { id: gid, email: gemail } = identity {
                if gh.is_none() {
                    conn.execute("UPDATE accounts SET github_id = ?2 WHERE id = ?1", params![id, gid])?;
                }
                if email.is_none() {
                    if let Some(e) = gemail {
                        // best effort: the address may belong to another account
                        let _ = conn.execute("UPDATE accounts SET email = ?2 WHERE id = ?1", params![id, e]);
                    }
                }
            }
            (id, terms)
        }
        None => {
            if !accepted_now {
                mark_failed(conn, &req.id, "TERMS_REQUIRED")?;
                return Err(fail_error("TERMS_REQUIRED", current_terms));
            }
            let id = new_id();
            let (email, gh) = match identity {
                Identity::Email(e) => (Some(e.clone()), None),
                Identity::Github { id, email } => (email.clone(), Some(*id)),
            };
            conn.execute(
                "INSERT INTO accounts (id, email, github_id, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![id, email, gh, now],
            )?;
            record_event(conn, &id, "account_created", None, Some(ip), now)?;
            (id, None)
        }
    };
    if accepted_now && stored_terms.as_deref() != Some(current_terms) {
        conn.execute("UPDATE accounts SET terms_version = ?2, terms_accepted_at = ?3 WHERE id = ?1", params![account_id, current_terms, now])?;
        conn.execute("INSERT INTO terms_acceptances (account_id, version, accepted_at) VALUES (?1, ?2, ?3)", params![account_id, current_terms, now])?;
        record_event(conn, &account_id, "terms_accepted", Some(current_terms), Some(ip), now)?;
    }
    let method = match identity {
        Identity::Email(_) => "email",
        Identity::Github { .. } => "github",
    };
    record_event(conn, &account_id, "sign_in", Some(method), Some(ip), now)?;
    conn.execute("UPDATE auth_requests SET status = 'approved', account_id = ?2, device_code = NULL, code_hash = NULL, email = NULL WHERE id = ?1", params![req.id, account_id])?;
    Ok(account_id)
}

/// Mint tokens for an approved request, once.
fn mint(conn: &mut Connection, id: &str, now: i64, current_terms: &str) -> ApiResult<session::SessionOut> {
    let tx = conn.transaction()?;
    let changed = tx.execute("UPDATE auth_requests SET status = 'consumed' WHERE id = ?1 AND status = 'approved'", [id])?;
    if changed == 0 {
        return Err(ApiError::gone("AUTH_EXPIRED", "this sign-in request has already been used"));
    }
    let account_id: String = tx.query_row("SELECT account_id FROM auth_requests WHERE id = ?1", [id], |r| r.get(0))?;
    let out = issue(&tx, &account_id, None, now, current_terms)?;
    tx.commit()?;
    Ok(out)
}

async fn poll(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, ApiJson(req): ApiJson<PollReq>) -> ApiResult<Json<Value>> {
    let now = st.clock.now();
    let current = st.cfg.terms_version.clone();
    let rid = req.request_id.clone();
    let r = st.db.call(move |c| Ok(load_req(c, &rid)?)).await?;
    let Some(r) = r else {
        return Err(ApiError::gone("AUTH_EXPIRED", "unknown or expired sign-in request"));
    };
    match r.status.as_str() {
        "failed" => return Err(fail_error(r.fail_code.as_deref().unwrap_or("AUTH_EXPIRED"), &current)),
        "consumed" => return Err(ApiError::gone("AUTH_EXPIRED", "this sign-in request has already been used")),
        "approved" => return finish_poll(&st, &r.id, now).await,
        _ => {}
    }
    if r.expires_at <= now {
        let rid = r.id.clone();
        st.db.call(move |c| Ok(mark_failed(c, &rid, "AUTH_EXPIRED")?)).await?;
        return Err(fail_error("AUTH_EXPIRED", &current));
    }
    if r.kind == "email" {
        return Ok(Json(json!({ "status": "pending", "interval": 2 })));
    }
    // GitHub: enforce the poll interval with an atomic claim, then ask GitHub.
    let rid = r.id.clone();
    let interval = r.interval_secs;
    let claimed = st
        .db
        .call(move |c| {
            Ok(c.execute(
                "UPDATE auth_requests SET last_poll_at = ?2 WHERE id = ?1 AND status = 'pending' AND last_poll_at <= ?2 - ?3",
                params![rid, now, interval],
            )?)
        })
        .await?;
    if claimed == 0 {
        return Ok(Json(json!({ "status": "slow_down", "interval": interval + 5 })));
    }
    let client_id = st.cfg.github_client_id.clone().ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "GITHUB_UNAVAILABLE", "GitHub sign-in is not configured on this relay"))?;
    let device_code = r.device_code.clone().unwrap_or_default();
    let polled = st.github.poll_token(&client_id, &device_code).await;
    let rid = r.id.clone();
    match polled {
        Err(_) => Err(ApiError::new(StatusCode::BAD_GATEWAY, "UPSTREAM_ERROR", "GitHub did not answer")),
        Ok(TokenPoll::Pending) => Ok(Json(json!({ "status": "pending", "interval": interval }))),
        Ok(TokenPoll::SlowDown) => {
            let new_interval = interval + 5;
            let rid2 = rid.clone();
            st.db.call(move |c| Ok(c.execute("UPDATE auth_requests SET interval_secs = ?2 WHERE id = ?1", params![rid2, new_interval])?)).await?;
            Ok(Json(json!({ "status": "slow_down", "interval": new_interval })))
        }
        Ok(TokenPoll::Denied) => {
            st.db.call(move |c| Ok(mark_failed(c, &rid, "AUTH_DENIED")?)).await?;
            Err(fail_error("AUTH_DENIED", &current))
        }
        Ok(TokenPoll::Expired) => {
            st.db.call(move |c| Ok(mark_failed(c, &rid, "AUTH_EXPIRED")?)).await?;
            Err(fail_error("AUTH_EXPIRED", &current))
        }
        Ok(TokenPoll::Token(token)) => {
            // The token is used for the profile read and dropped at the end of this arm.
            let profile = st.github.profile(&token).await;
            drop(token);
            let Ok(profile) = profile else {
                st.db.call(move |c| Ok(mark_failed(c, &rid, "UPSTREAM_ERROR")?)).await?;
                return Err(fail_error("UPSTREAM_ERROR", &current));
            };
            let identity = Identity::Github { id: profile.id, email: profile.email.map(|e| normalize_email(&e)).filter(|e| valid_email(e)) };
            let ip_s = ip.to_string();
            let cur = current.clone();
            let req2 = r.clone();
            st.db
                .call(move |c| {
                    let tx = c.transaction()?;
                    let res = complete_request(&tx, &req2, &identity, now, &cur, &ip_s);
                    tx.commit()?;
                    res.map(|_| ())
                })
                .await?;
            finish_poll(&st, &r.id, now).await
        }
    }
}

async fn finish_poll(st: &AppState, id: &str, now: i64) -> ApiResult<Json<Value>> {
    let (id, cur) = (id.to_string(), st.cfg.terms_version.clone());
    let out = st.db.call(move |c| mint(c, &id, now, &cur)).await?;
    Metrics::inc(&st.metrics.sign_ins_total);
    Ok(Json(json!({ "status": "approved", "session": out })))
}

// ---------------------------------------------------------------- email

fn ok_start_response(request_id: &str) -> Json<Value> {
    Json(json!({ "request_id": request_id, "expires_in": CODE_TTL_SECS, "interval": 2, "message": "if the address can receive mail, a message is on its way" }))
}

async fn email_start(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, ApiJson(req): ApiJson<EmailStartReq>) -> ApiResult<Json<Value>> {
    let terms = check_terms_at_start(&st, req.terms_version)?;
    let email = normalize_email(&req.email);
    if !valid_email(&email) {
        return Err(ApiError::bad_request("not a valid email address"));
    }
    let mailer = st
        .mailer
        .clone()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "MAIL_UNAVAILABLE", "email sign-in is not available, use GitHub"))?;
    let now = st.clock.now();
    let addr_hash = sha256_hex(email.as_bytes());
    let (k_ip, k_ah, k_ad) = (format!("mail:ip:{ip}"), format!("mail:addr-h:{addr_hash}"), format!("mail:addr-d:{addr_hash}"));
    let rules = [
        Rule { key: &k_ip, limit: st.cfg.mail_per_ip_hour, window_secs: 3600 },
        Rule { key: &k_ah, limit: st.cfg.mail_per_address_hour, window_secs: 3600 },
        Rule { key: &k_ad, limit: st.cfg.mail_per_address_day, window_secs: 86_400 },
        Rule { key: "mail:global", limit: st.cfg.mail_budget_per_hour, window_secs: 3600 },
    ];
    if let Err(d) = st.limiter.try_acquire(&rules, now) {
        let scope = ["ip", "address", "address", "mail_budget"][d.rule];
        return Err(rate_limited(&st, scope, d.retry_after));
    }
    let request_id = new_request_id();
    // Blocked address (the SMTP server refused it for good): same answer, nothing is sent.
    let ah = addr_hash.clone();
    let blocked = st
        .db
        .call(move |c| {
            Ok(c.query_row("SELECT 1 FROM email_blocklist WHERE address_hash = ?1 AND blocked_until > ?2", params![ah, now], |_| Ok(())).optional()?.is_some())
        })
        .await?;
    if blocked {
        return Ok(ok_start_response(&request_id));
    }
    let code = new_code();
    let link_token = hex::encode(rand_bytes::<32>());
    let (rid, e2, ch, lh) = (request_id.clone(), email.clone(), hash_token(&code), hash_token(&link_token));
    st.db
        .call(move |c| {
            c.execute(
                "INSERT INTO auth_requests (id, kind, status, terms_version, email, code_hash, link_hash, interval_secs, created_at, expires_at) \
                 VALUES (?1, 'email', 'pending', ?2, ?3, ?4, ?5, 2, ?6, ?7)",
                params![rid, terms, e2, ch, lh, now, now + CODE_TTL_SECS],
            )?;
            Ok(())
        })
        .await?;
    let link = format!("{}/v1/auth/email/link?t={}", st.cfg.public_url, link_token);
    match mailer.send(&email, &MailTemplate::SignIn { code, link }).await {
        Ok(()) => {
            Metrics::inc(&st.metrics.mails_sent_total);
            tracing::info!(domain_class = "mail", result = "sent", "sign-in mail");
            Ok(ok_start_response(&request_id))
        }
        Err(e) => {
            let (rid, ah) = (request_id.clone(), addr_hash);
            let reject = e == MailError::Rejected;
            st.db
                .call(move |c| {
                    c.execute("DELETE FROM auth_requests WHERE id = ?1", [&rid])?;
                    if reject {
                        c.execute(
                            "INSERT OR REPLACE INTO email_blocklist (address_hash, blocked_until) VALUES (?1, ?2)",
                            params![ah, now + BLOCK_SECS],
                        )?;
                    }
                    Ok(())
                })
                .await?;
            tracing::warn!(result = e.class(), "sign-in mail failed");
            if reject {
                Ok(ok_start_response(&request_id))
            } else {
                Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "MAIL_UNAVAILABLE", "could not send mail, try again later or use GitHub"))
            }
        }
    }
}

fn normalize_code(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace() && *c != '-').collect()
}

async fn email_verify(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, ApiJson(req): ApiJson<VerifyReq>) -> ApiResult<Json<Value>> {
    let now = st.clock.now();
    let current = st.cfg.terms_version.clone();
    let code_hash = hash_token(&normalize_code(&req.code));
    let ip_s = ip.to_string();
    st.db
        .call(move |c| {
            let tx = c.transaction()?;
            let res = verify_tx(&tx, &req.request_id, &code_hash, now, &current, &ip_s);
            tx.commit()?;
            res
        })
        .await?;
    Ok(Json(json!({ "status": "approved" })))
}

fn verify_tx(tx: &Connection, id: &str, code_hash: &str, now: i64, current: &str, ip: &str) -> ApiResult<()> {
    let Some(r) = load_req(tx, id)? else {
        return Err(ApiError::gone("AUTH_EXPIRED", "unknown or expired sign-in request"));
    };
    if r.kind != "email" {
        return Err(ApiError::gone("AUTH_EXPIRED", "unknown or expired sign-in request"));
    }
    match r.status.as_str() {
        "pending" => {}
        "failed" => return Err(fail_error(r.fail_code.as_deref().unwrap_or("AUTH_EXPIRED"), current)),
        _ => return Err(ApiError::gone("AUTH_EXPIRED", "this sign-in request has already been used")),
    }
    if r.expires_at <= now {
        mark_failed(tx, id, "AUTH_EXPIRED")?;
        return Err(fail_error("AUTH_EXPIRED", current));
    }
    let matches = r.code_hash.as_deref().is_some_and(|h| ct_eq(h, code_hash));
    if !matches {
        let attempts = r.attempts + 1;
        tx.execute("UPDATE auth_requests SET attempts = ?2 WHERE id = ?1", params![id, attempts])?;
        if attempts >= MAX_CODE_ATTEMPTS {
            mark_failed(tx, id, "CODE_BURNED")?;
            return Err(ApiError::gone("AUTH_EXPIRED", "too many wrong codes, request a new one"));
        }
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "CODE_INVALID", "the code is not correct")
            .with_details(json!({ "attempts_left": MAX_CODE_ATTEMPTS - attempts })));
    }
    let email = r.email.clone().unwrap_or_default();
    complete_request(tx, &r, &Identity::Email(email), now, current, ip).map(|_| ())
}

const PAGE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";

/// A two-language page: English, then Turkish, each marked with its language (screen readers and translation tools read
/// the Turkish line as Turkish). `extra` is markup after the text (the confirm form).
fn page(en: &str, tr: &str, extra: &str) -> Response {
    html_page(&format!("<h1>Polymind</h1><p lang=\"en\">{en}</p><p lang=\"tr\">{tr}</p>{extra}"))
}

fn html_page(body: &str) -> Response {
    let page = format!(
        "<!doctype html><html lang=\"mul\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light dark\"><title>Polymind</title><style>:root{{color-scheme:light dark}}body{{font-family:system-ui,sans-serif;max-width:28rem;margin:4rem auto;padding:0 1rem;color:#222;background:#fff}}button{{font-size:1rem;padding:.6rem 1.2rem}}@media (prefers-color-scheme:dark){{body{{color:#e8e8ea;background:#16171b}}}}</style></head><body>{body}</body></html>"
    );
    let mut resp = Html(page).into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static(PAGE_CSP));
    h.insert(header::X_FRAME_OPTIONS, header::HeaderValue::from_static("DENY"));
    h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    resp
}

#[derive(Deserialize)]
struct LinkQuery {
    t: Option<String>,
}

#[derive(Deserialize)]
struct LinkForm {
    /// Missing field: answered with the "expired" page instead of a bare 422 from the extractor.
    #[serde(default)]
    t: String,
}

/// The mailed link only shows a button; a mail scanner that opens it (GET) cannot burn the request.
async fn link_page(Query(q): Query<LinkQuery>) -> Response {
    let t = q.t.unwrap_or_default();
    if t.len() != 64 || !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return page("This link is not valid.", "Bu bağlantı geçerli değil.", "");
    }
    page(
        "Confirm sign-in on your Polymind app?",
        "Polymind uygulamasında girişi onaylayın.",
        &format!("<form method=\"post\" action=\"/v1/auth/email/link\"><input type=\"hidden\" name=\"t\" value=\"{t}\"><button type=\"submit\">Confirm / Onayla</button></form>"),
    )
}

async fn link_confirm(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, Form(f): Form<LinkForm>) -> Response {
    let now = st.clock.now();
    let key = format!("link:ip:{ip}");
    if st.limiter.try_acquire(&[Rule { key: &key, limit: 60, window_secs: 3600 }], now).is_err() {
        return page("Too many attempts. Try again later.", "Çok fazla deneme yapıldı. Daha sonra yeniden deneyin.", "");
    }
    let (current, lh, ip_s) = (st.cfg.terms_version.clone(), hash_token(&f.t), ip.to_string());
    let res = st
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let r: Option<AuthReq> = tx
                .query_row(&format!("SELECT {REQ_COLS} FROM auth_requests WHERE link_hash = ?1"), [&lh], map_req)
                .optional()?;
            let out = match r {
                Some(r) if r.status == "pending" && r.expires_at > now && r.kind == "email" => {
                    let email = r.email.clone().unwrap_or_default();
                    complete_request(&tx, &r, &Identity::Email(email), now, &current, &ip_s).map(|_| ())
                }
                Some(r) if r.status == "failed" && r.fail_code.as_deref() == Some("TERMS_REQUIRED") => Err(ApiError::terms_required(&current)),
                _ => Err(ApiError::gone("AUTH_EXPIRED", "expired")),
            };
            tx.commit()?;
            out
        })
        .await;
    match res {
        Ok(()) => page("Done. Go back to the Polymind app.", "Tamam. Polymind uygulamasına dönün.", ""),
        Err(e) if e.code == "TERMS_REQUIRED" => page(
            "Accept the terms in the Polymind app first, then request a new code.",
            "Önce Polymind uygulamasında koşulları kabul edin, sonra yeni bir kod isteyin.",
            "",
        ),
        Err(_) => page(
            "This link has expired or was already used. Request a new code in the app.",
            "Bu bağlantının süresi dolmuş ya da daha önce kullanılmış. Uygulamadan yeni bir kod isteyin.",
            "",
        ),
    }
}

// ---------------------------------------------------------------- sessions and terms

async fn refresh(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, ApiJson(req): ApiJson<RefreshReq>) -> ApiResult<Json<Value>> {
    let now = st.clock.now();
    let current = st.cfg.terms_version.clone();
    let hash = hash_token(&req.refresh_token);
    let ip_s = ip.to_string();
    let out = st
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let row: Option<RefreshRow> = tx
                .query_row(
                    "SELECT t.family_id, t.account_id, t.expires_at, t.used_at, f.revoked_at, a.suspended \
                     FROM refresh_tokens t JOIN session_families f ON f.id = t.family_id JOIN accounts a ON a.id = t.account_id WHERE t.hash = ?1",
                    [&hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .optional()?;
            let Some((family, account, exp, used, revoked, suspended)) = row else {
                return Err(ApiError::unauthorized("invalid refresh token"));
            };
            if revoked.is_some() {
                return Err(ApiError::new(StatusCode::UNAUTHORIZED, "SESSION_REVOKED", "session was revoked"));
            }
            if used.is_some() {
                // Reuse of a rotated token: someone holds a stolen copy. Kill the whole family.
                revoke_family(&tx, &family, now)?;
                record_event(&tx, &account, "refresh_reuse", None, Some(&ip_s), now)?;
                tx.commit()?;
                return Err(ApiError::new(StatusCode::UNAUTHORIZED, "SESSION_REVOKED", "refresh token reuse detected, sign in again"));
            }
            if exp <= now {
                return Err(ApiError::new(StatusCode::UNAUTHORIZED, "TOKEN_EXPIRED", "refresh token expired, sign in again"));
            }
            if suspended != 0 {
                return Err(ApiError::forbidden("ACCOUNT_SUSPENDED", "account is suspended"));
            }
            tx.execute("UPDATE refresh_tokens SET used_at = ?2 WHERE hash = ?1", params![hash, now])?;
            let out = issue(&tx, &account, Some(&family), now, &current)?;
            tx.commit()?;
            Ok(out)
        })
        .await?;
    Ok(Json(json!({ "session": out })))
}

async fn logout(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    let now = st.clock.now();
    let family = auth.family_id.clone();
    st.db.call(move |c| Ok(revoke_family(c, &family, now)?)).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn terms_get(State(st): State<Arc<AppState>>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let mut out = json!({ "current_version": st.cfg.terms_version });
    if session::bearer(&headers).is_some() {
        let auth = session::authenticate(&st, &headers).await?;
        let id = auth.account_id.clone();
        let (v, at): (Option<String>, Option<i64>) = st
            .db
            .call(move |c| Ok(c.query_row("SELECT terms_version, terms_accepted_at FROM accounts WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?))
            .await?;
        out["accepted_version"] = json!(v);
        out["accepted_at"] = json!(at);
        out["terms_required"] = json!(!auth.terms_ok);
    }
    Ok(Json(out))
}

async fn terms_accept(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, auth: Authed, ApiJson(req): ApiJson<TermsReq>) -> ApiResult<Json<Value>> {
    if req.version != st.cfg.terms_version {
        return Err(ApiError::conflict("TERMS_VERSION_MISMATCH", "that is not the current terms version")
            .with_details(json!({ "current_terms_version": st.cfg.terms_version })));
    }
    let now = st.clock.now();
    let (acc, ver, ip_s) = (auth.account_id.clone(), req.version.clone(), ip.to_string());
    st.db
        .call(move |c| {
            let tx = c.transaction()?;
            tx.execute("UPDATE accounts SET terms_version = ?2, terms_accepted_at = ?3 WHERE id = ?1", params![acc, ver, now])?;
            tx.execute("INSERT INTO terms_acceptances (account_id, version, accepted_at) VALUES (?1, ?2, ?3)", params![acc, ver, now])?;
            record_event(&tx, &acc, "terms_accepted", Some(&ver), Some(&ip_s), now)?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "accepted_version": req.version, "accepted_at": now, "terms_required": false })))
}
