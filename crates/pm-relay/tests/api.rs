mod common;

use common::*;
use pm_relay::db::Db;
use pm_relay::github::{GithubProfile, TokenPoll};
use pm_relay::mailer::MailError;
use serde_json::{json, Value};

fn code_of(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

#[tokio::test]
async fn healthz_and_error_format() {
    let h = Harness::start().await;
    let (s, v) = h.get("/healthz", None).await;
    assert_eq!(s, 200);
    assert_eq!(v["status"], "ok");
    let (s, v) = h.get("/v1/devices", None).await;
    assert_eq!(s, 401);
    assert_eq!(code_of(&v), "UNAUTHORIZED");
    assert!(v["error"]["message"].is_string());
    let (s, v) = h.post("/v1/auth/refresh", None, json!({"nope": 1})).await;
    assert_eq!(s, 400);
    assert_eq!(code_of(&v), "BAD_REQUEST");
}

#[tokio::test]
async fn unknown_paths_methods_and_big_bodies_answer_in_the_error_format() {
    let h = Harness::start().await;
    let (s, v) = h.get("/does-not-exist", None).await;
    assert_eq!((s, code_of(&v)), (404, "NOT_FOUND"));
    let (s, v) = h.delete("/healthz", None).await;
    assert_eq!((s, code_of(&v)), (405, "METHOD_NOT_ALLOWED"));
    let (s, v) = h.get("/v1/ws?role=phone", None).await;
    assert_eq!((s, code_of(&v)), (400, "BAD_REQUEST"), "no upgrade: the error format, not the framework's text");
    let big = json!({ "refresh_token": "x".repeat(70 * 1024) });
    let (s, v) = h.post("/v1/auth/refresh", None, big).await;
    assert_eq!((s, code_of(&v)), (413, "PAYLOAD_TOO_LARGE"));

    let resp = h.http.get(format!("{}/healthz", h.base)).send().await.unwrap();
    assert_eq!(resp.headers().get("strict-transport-security").and_then(|v| v.to_str().ok()), Some("max-age=31536000"));
    let v = resp.json::<Value>().await.unwrap();
    assert!(v["build"].is_string() && v.get("version").is_none(), "{v}");
}

#[tokio::test]
async fn the_link_page_marks_both_languages_and_follows_dark_mode() {
    let h = Harness::start().await;
    let body = h.http.get(format!("{}/v1/auth/email/link", h.base)).send().await.unwrap().text().await.unwrap();
    assert!(body.contains("<p lang=\"tr\">Bu bağlantı geçerli değil.</p>") && body.contains("<p lang=\"en\">This link is not valid.</p>"), "{body}");
    assert!(body.contains("prefers-color-scheme:dark") && !body.contains("<html lang=\"en\">"));
}

#[tokio::test]
async fn github_device_flow_with_fake_github() {
    let h = Harness::start().await;
    // wrong terms version is refused up front
    let (s, v) = h.post("/v1/auth/github/start", None, json!({"terms_version": "old"})).await;
    assert_eq!((s, code_of(&v)), (403, "TERMS_REQUIRED"));
    assert_eq!(v["error"]["details"]["current_terms_version"], TERMS);

    let (s, v) = h.post("/v1/auth/github/start", None, json!({"terms_version": TERMS})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["user_code"], FAKE_GH_USER_CODE);
    assert_eq!(v["verification_uri"], "https://github.com/login/device");
    let rid = v["request_id"].as_str().unwrap().to_string();

    let (s, v) = h.post("/v1/auth/github/poll", None, json!({"request_id": rid})).await;
    assert_eq!((s, v["status"].as_str()), (200, Some("pending")));

    {
        let mut g = h.github.0.lock().unwrap();
        g.polls.push_back(TokenPoll::Token(FAKE_GH_TOKEN.into()));
        g.profile = Some(GithubProfile { id: 4242, email: Some("Dev@Example.org".into()) });
    }
    // the relay enforces GitHub's interval itself
    let (_, v) = h.post("/v1/auth/github/poll", None, json!({"request_id": rid})).await;
    assert_eq!(v["status"], "slow_down");
    h.state.clock.advance(5);
    let (s, v) = h.post("/v1/auth/github/poll", None, json!({"request_id": rid})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["status"], "approved");
    let session = Session::from(&v["session"]);
    assert_eq!(v["session"]["terms_required"], false);
    assert_eq!(v["session"]["access_expires_in"], 900);

    // one use only
    let (s, v) = h.post("/v1/auth/github/poll", None, json!({"request_id": rid})).await;
    assert_eq!((s, code_of(&v)), (410, "AUTH_EXPIRED"));

    let (s, v) = h.get("/v1/account", Some(&session.access)).await;
    assert_eq!(s, 200);
    assert_eq!(v["email"], "dev@example.org");
    assert_eq!(v["github_linked"], true);

    // the GitHub token and device code are nowhere in the database
    let dump = h.state.db.call(|c| {
        let mut out = String::new();
        for t in ["accounts", "auth_requests", "security_events", "terms_acceptances", "devices"] {
            let mut st = c.prepare(&format!("SELECT * FROM {t}"))?;
            let n = st.column_count();
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                for i in 0..n {
                    out.push_str(&format!("{:?} ", r.get_ref(i)?));
                }
            }
        }
        Ok(out)
    }).await.unwrap();
    assert!(!dump.contains(FAKE_GH_TOKEN));
    assert!(!dump.contains(FAKE_GH_DEVICE_CODE));
    assert_eq!(h.github.0.lock().unwrap().profile_calls, 1);

    // a second sign-in with the same GitHub id finds the same account
    let (_, v) = h.post("/v1/auth/github/start", None, json!({"terms_version": TERMS})).await;
    let rid2 = v["request_id"].as_str().unwrap().to_string();
    h.github.0.lock().unwrap().polls.push_back(TokenPoll::Token(FAKE_GH_TOKEN.into()));
    h.state.clock.advance(5);
    let (_, v) = h.post("/v1/auth/poll", None, json!({"request_id": rid2})).await;
    assert_eq!(v["session"]["account_id"], session.account_id.as_str());
}

#[tokio::test]
async fn github_denied_expired_slow_down_and_new_account_needs_terms() {
    let h = Harness::start().await;
    let (_, v) = h.post("/v1/auth/github/start", None, json!({"terms_version": TERMS})).await;
    let rid = v["request_id"].as_str().unwrap().to_string();
    h.github.0.lock().unwrap().polls.push_back(TokenPoll::SlowDown);
    h.state.clock.advance(5);
    let (_, v) = h.post("/v1/auth/github/poll", None, json!({"request_id": rid})).await;
    assert_eq!(v["status"], "slow_down");
    assert_eq!(v["interval"], 10);
    h.github.0.lock().unwrap().polls.push_back(TokenPoll::Denied);
    // interval is 10 s after slow_down: the relay itself refuses to hammer GitHub
    h.state.clock.advance(10);
    let (s, v) = h.post("/v1/auth/github/poll", None, json!({"request_id": rid})).await;
    assert_eq!((s, code_of(&v)), (403, "AUTH_DENIED"));
    let (s, v) = h.post("/v1/auth/github/poll", None, json!({"request_id": rid})).await;
    assert_eq!((s, code_of(&v)), (403, "AUTH_DENIED"));

    // no terms version sent: a NEW account is not created
    let (_, v) = h.post("/v1/auth/github/start", None, json!({})).await;
    let rid = v["request_id"].as_str().unwrap().to_string();
    {
        let mut g = h.github.0.lock().unwrap();
        g.polls.push_back(TokenPoll::Token(FAKE_GH_TOKEN.into()));
        g.profile = Some(GithubProfile { id: 7, email: None });
    }
    h.state.clock.advance(10);
    let (s, v) = h.post("/v1/auth/github/poll", None, json!({"request_id": rid})).await;
    assert_eq!((s, code_of(&v)), (403, "TERMS_REQUIRED"));
    let n: i64 = h.state.db.call(|c| Ok(c.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))?)).await.unwrap();
    assert_eq!(n, 0);

    // expiry
    let (_, v) = h.post("/v1/auth/github/start", None, json!({"terms_version": TERMS})).await;
    let rid = v["request_id"].as_str().unwrap().to_string();
    h.state.clock.advance(901);
    let (s, v) = h.post("/v1/auth/github/poll", None, json!({"request_id": rid})).await;
    assert_eq!((s, code_of(&v)), (410, "AUTH_EXPIRED"));
}

#[tokio::test]
async fn email_code_flow_and_enumeration_safety() {
    let h = Harness::start().await;
    let (s, v) = h.post("/v1/auth/email/start", None, json!({"email": "not-an-email", "terms_version": TERMS})).await;
    assert_eq!((s, code_of(&v)), (400, "BAD_REQUEST"));
    let (s, v) = h.post("/v1/auth/email/start", None, json!({"email": "a@example.org", "terms_version": "stale"})).await;
    assert_eq!((s, code_of(&v)), (403, "TERMS_REQUIRED"));

    let (s, v1) = h.post("/v1/auth/email/start", None, json!({"email": "Alice@Example.org", "terms_version": TERMS})).await;
    assert_eq!(s, 200);
    let rid = v1["request_id"].as_str().unwrap().to_string();
    let (code, link) = h.mailer.last_sign_in("alice@example.org").unwrap();
    assert_eq!(code.len(), 8);
    assert!(code.chars().all(|c| c.is_ascii_digit()));
    assert!(link.starts_with(&h.state.cfg.public_url));

    // pending until verified
    let (_, v) = h.post("/v1/auth/email/poll", None, json!({"request_id": rid})).await;
    assert_eq!(v["status"], "pending");
    // wrong code
    let (s, v) = h.post("/v1/auth/email/verify", None, json!({"request_id": rid, "code": "00000000"})).await;
    assert_eq!((s, code_of(&v)), (400, "CODE_INVALID"));
    assert_eq!(v["error"]["details"]["attempts_left"], 4);
    // right code, with the formatting a human might type
    let spaced = format!("{} {}", &code[..4], &code[4..]);
    let (s, _) = h.post("/v1/auth/email/verify", None, json!({"request_id": rid, "code": spaced})).await;
    assert_eq!(s, 200);
    let (s, v) = h.post("/v1/auth/email/poll", None, json!({"request_id": rid})).await;
    assert_eq!((s, v["status"].as_str()), (200, Some("approved")));
    // single use
    let (s, _) = h.post("/v1/auth/email/verify", None, json!({"request_id": rid, "code": code})).await;
    assert_eq!(s, 410);

    // same response shape for an address that never existed and one that does
    let (_, v2) = h.post("/v1/auth/email/start", None, json!({"email": "alice@example.org", "terms_version": TERMS})).await;
    let (_, v3) = h.post("/v1/auth/email/start", None, json!({"email": "nobody@example.org", "terms_version": TERMS})).await;
    let keys = |v: &Value| {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(keys(&v2), keys(&v3));
    assert_eq!(keys(&v1), keys(&v3));
}

#[tokio::test]
async fn email_code_burns_after_five_wrong_attempts() {
    let h = Harness::start().await;
    let (_, v) = h.post("/v1/auth/email/start", None, json!({"email": "b@example.org", "terms_version": TERMS})).await;
    let rid = v["request_id"].as_str().unwrap().to_string();
    let (code, _) = h.mailer.last_sign_in("b@example.org").unwrap();
    for i in 0..5 {
        let (s, v) = h.post("/v1/auth/email/verify", None, json!({"request_id": rid, "code": "11111111"})).await;
        if i < 4 {
            assert_eq!((s, code_of(&v)), (400, "CODE_INVALID"));
        } else {
            assert_eq!((s, code_of(&v)), (410, "AUTH_EXPIRED"));
        }
    }
    // even the right code no longer works
    let (s, _) = h.post("/v1/auth/email/verify", None, json!({"request_id": rid, "code": code})).await;
    assert_eq!(s, 410);
}

#[tokio::test]
async fn email_code_expires_after_ten_minutes() {
    let h = Harness::start().await;
    let (_, v) = h.post("/v1/auth/email/start", None, json!({"email": "c@example.org", "terms_version": TERMS})).await;
    let rid = v["request_id"].as_str().unwrap().to_string();
    let (code, _) = h.mailer.last_sign_in("c@example.org").unwrap();
    h.state.clock.advance(601);
    let (s, v) = h.post("/v1/auth/email/verify", None, json!({"request_id": rid, "code": code})).await;
    assert_eq!((s, code_of(&v)), (410, "AUTH_EXPIRED"));
}

#[tokio::test]
async fn email_link_needs_a_post_so_scanners_cannot_burn_it() {
    let h = Harness::start().await;
    let (_, v) = h.post("/v1/auth/email/start", None, json!({"email": "d@example.org", "terms_version": TERMS})).await;
    let rid = v["request_id"].as_str().unwrap().to_string();
    let (_code, link) = h.mailer.last_sign_in("d@example.org").unwrap();
    let url = link.replace(&h.state.cfg.public_url, &h.base);
    // GET (scanner): HTML page, nothing burned
    let page = h.http.get(&url).send().await.unwrap();
    assert_eq!(page.status(), 200);
    assert!(page.headers().get("content-security-policy").unwrap().to_str().unwrap().contains("frame-ancestors 'none'"));
    let body = page.text().await.unwrap();
    assert!(body.contains("<form"));
    let (_, v) = h.post("/v1/auth/email/poll", None, json!({"request_id": rid})).await;
    assert_eq!(v["status"], "pending");
    // POST (the human)
    let t = url.split("t=").nth(1).unwrap();
    let r = h.http.post(format!("{}/v1/auth/email/link", h.base)).form(&[("t", t)]).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let (_, v) = h.post("/v1/auth/email/poll", None, json!({"request_id": rid})).await;
    assert_eq!(v["status"], "approved");
}

#[tokio::test]
async fn mail_rate_limits_trigger_and_nothing_is_queued() {
    // per address: 5 per hour
    let h = Harness::start().await;
    for i in 0..5 {
        let (s, v) = h.post_from("/v1/auth/email/start", None, json!({"email": "rl@example.org", "terms_version": TERMS}), Some(&format!("198.51.100.{i}"))).await;
        assert_eq!(s, 200, "{v}");
    }
    let (s, v) = h.post_from("/v1/auth/email/start", None, json!({"email": "rl@example.org", "terms_version": TERMS}), Some("198.51.100.99")).await;
    assert_eq!((s, code_of(&v)), (429, "RATE_LIMITED"));
    assert_eq!(h.mailer.sent().len(), 5, "the refused request must not send");

    // per IP: 20 per hour
    let h = Harness::start_cfg(|c| c.mail_budget_per_hour = 1000).await;
    for i in 0..20 {
        let (s, v) = h.post_from("/v1/auth/email/start", None, json!({"email": format!("u{i}@example.org"), "terms_version": TERMS}), Some("203.0.113.5")).await;
        assert_eq!(s, 200, "{v}");
    }
    let (s, v) = h.post_from("/v1/auth/email/start", None, json!({"email": "u21@example.org", "terms_version": TERMS}), Some("203.0.113.5")).await;
    assert_eq!((s, code_of(&v)), (429, "RATE_LIMITED"));
    assert_eq!(v["error"]["details"]["scope"], "ip");
    // another IP is fine
    let (s, _) = h.post_from("/v1/auth/email/start", None, json!({"email": "u22@example.org", "terms_version": TERMS}), Some("203.0.113.6")).await;
    assert_eq!(s, 200);

    // global hourly budget (default 60 in production; 3 here)
    let h = Harness::start_cfg(|c| c.mail_budget_per_hour = 3).await;
    for i in 0..3 {
        let (s, _) = h.post_from("/v1/auth/email/start", None, json!({"email": format!("g{i}@example.org"), "terms_version": TERMS}), Some(&format!("192.0.2.{i}"))).await;
        assert_eq!(s, 200);
    }
    let (s, v) = h.post_from("/v1/auth/email/start", None, json!({"email": "g9@example.org", "terms_version": TERMS}), Some("192.0.2.50")).await;
    assert_eq!((s, code_of(&v)), (429, "RATE_LIMITED"));
    assert_eq!(v["error"]["details"]["scope"], "mail_budget");
    assert_eq!(h.mailer.sent().len(), 3, "over budget never queues");
    // GitHub keeps working when the mail budget is spent
    let (s, _) = h.post("/v1/auth/github/start", None, json!({"terms_version": TERMS})).await;
    assert_eq!(s, 200);
    // the window slides
    h.state.clock.advance(3601);
    let (s, _) = h.post_from("/v1/auth/email/start", None, json!({"email": "g9@example.org", "terms_version": TERMS}), Some("192.0.2.50")).await;
    assert_eq!(s, 200);
}

#[tokio::test]
async fn default_mail_budget_is_60_per_hour() {
    assert_eq!(pm_relay::Config::defaults().mail_budget_per_hour, 60);
    assert_eq!(pm_relay::Config::defaults().mail_per_address_hour, 5);
    assert_eq!(pm_relay::Config::defaults().mail_per_ip_hour, 20);
}

#[tokio::test]
async fn rejected_recipient_is_blocked_without_revealing_it_and_outage_is_reported() {
    let h = Harness::start().await;
    h.mailer.fail_with(Some(MailError::Rejected));
    let (s, v) = h.post("/v1/auth/email/start", None, json!({"email": "gone@example.org", "terms_version": TERMS})).await;
    assert_eq!(s, 200, "a rejected address looks like any other");
    assert!(v["request_id"].is_string());
    h.mailer.fail_with(None);
    let (s, _) = h.post("/v1/auth/email/start", None, json!({"email": "gone@example.org", "terms_version": TERMS})).await;
    assert_eq!(s, 200);
    assert!(h.mailer.sent().is_empty(), "blocked for 30 days: nothing is sent");
    // transient failure is reported
    h.mailer.fail_with(Some(MailError::Transient));
    let (s, v) = h.post("/v1/auth/email/start", None, json!({"email": "ok@example.org", "terms_version": TERMS})).await;
    assert_eq!((s, code_of(&v)), (503, "MAIL_UNAVAILABLE"));
    // no mailer at all
    let h = Harness::start_with(test_config(), Db::memory().unwrap(), false).await;
    let (s, v) = h.post("/v1/auth/email/start", None, json!({"email": "ok@example.org", "terms_version": TERMS})).await;
    assert_eq!((s, code_of(&v)), (503, "MAIL_UNAVAILABLE"));
}

#[tokio::test]
async fn refresh_rotation_and_reuse_revokes_the_family() {
    let h = Harness::start().await;
    let s1 = h.sign_in_email("r@example.org").await;
    let (s, v) = h.post("/v1/auth/refresh", None, json!({"refresh_token": s1.refresh})).await;
    assert_eq!(s, 200, "{v}");
    let s2 = Session::from(&v["session"]);
    assert_ne!(s2.refresh, s1.refresh);
    let (s, _) = h.get("/v1/account", Some(&s2.access)).await;
    assert_eq!(s, 200);
    // replaying the old refresh token is theft: the whole family dies
    let (s, v) = h.post("/v1/auth/refresh", None, json!({"refresh_token": s1.refresh})).await;
    assert_eq!((s, code_of(&v)), (401, "SESSION_REVOKED"));
    let (s, _) = h.get("/v1/account", Some(&s2.access)).await;
    assert_eq!(s, 401);
    let (s, _) = h.post("/v1/auth/refresh", None, json!({"refresh_token": s2.refresh})).await;
    assert_eq!(s, 401);
    // tokens are hashed at rest
    let leaked: i64 = h.state.db.call({
        let (a, r) = (s1.access.clone(), s1.refresh.clone());
        move |c| Ok(c.query_row("SELECT COUNT(*) FROM access_tokens WHERE hash = ?1 OR hash = ?2", [a, r], |r| r.get(0))?)
    }).await.unwrap();
    assert_eq!(leaked, 0);
}

#[tokio::test]
async fn access_token_expires_after_fifteen_minutes() {
    let h = Harness::start().await;
    let s = h.sign_in_email("exp@example.org").await;
    h.state.clock.advance(899);
    assert_eq!(h.get("/v1/account", Some(&s.access)).await.0, 200);
    h.state.clock.advance(2);
    let (st, v) = h.get("/v1/account", Some(&s.access)).await;
    assert_eq!((st, code_of(&v)), (401, "TOKEN_EXPIRED"));
    let (st, _) = h.post("/v1/auth/refresh", None, json!({"refresh_token": s.refresh})).await;
    assert_eq!(st, 200);
}

#[tokio::test]
async fn terms_gating_and_reacceptance() {
    let db = Db::memory().unwrap();
    let mut c1 = test_config();
    c1.terms_version = "v1".into();
    let h1 = Harness::start_with(c1, db.clone(), true).await;
    let (_, v) = h1.post("/v1/auth/email/start", None, json!({"email": "t@example.org", "terms_version": "v1"})).await;
    let rid = v["request_id"].as_str().unwrap().to_string();
    let (code, _) = h1.mailer.last_sign_in("t@example.org").unwrap();
    h1.post("/v1/auth/email/verify", None, json!({"request_id": rid, "code": code})).await;
    let (_, v) = h1.post("/v1/auth/email/poll", None, json!({"request_id": rid})).await;
    let s = Session::from(&v["session"]);
    assert_eq!(h1.get("/v1/devices", Some(&s.access)).await.0, 200);

    // the terms version is bumped; same database
    let mut c2 = test_config();
    c2.terms_version = "v2".into();
    let h2 = Harness::start_with(c2, db.clone(), true).await;
    let (st, v) = h2.get("/v1/devices", Some(&s.access)).await;
    assert_eq!((st, code_of(&v)), (403, "TERMS_REQUIRED"));
    let (st, v) = h2.post("/v1/offers", Some(&s.access), json!({"desktop_device_id": "00", "psk_hash": "x"})).await;
    assert_eq!((st, code_of(&v)), (403, "TERMS_REQUIRED"));
    // refresh still works and says so
    let (st, v) = h2.post("/v1/auth/refresh", None, json!({"refresh_token": s.refresh})).await;
    assert_eq!(st, 200);
    assert_eq!(v["session"]["terms_required"], true);
    let s = Session::from(&v["session"]);
    // wrong version is refused, the right one is recorded
    let (st, v) = h2.post("/v1/auth/terms", Some(&s.access), json!({"version": "v1"})).await;
    assert_eq!((st, code_of(&v)), (409, "TERMS_VERSION_MISMATCH"));
    let (st, v) = h2.post("/v1/auth/terms", Some(&s.access), json!({"version": "v2"})).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(h2.get("/v1/devices", Some(&s.access)).await.0, 200);
    let (_, v) = h2.get("/v1/auth/terms", Some(&s.access)).await;
    assert_eq!(v["accepted_version"], "v2");
    assert_eq!(v["terms_required"], false);
    // history kept: both versions with timestamps
    let (_, v) = h2.get("/v1/account/export", Some(&s.access)).await;
    let hist = v["terms_history"].as_array().unwrap();
    assert_eq!(hist.len(), 2);
    assert_eq!(hist[0]["version"], "v1");
    assert_eq!(hist[1]["version"], "v2");
    assert!(hist[1]["accepted_at"].as_i64().unwrap() > 0);
    // anonymous callers can read the current version
    let (_, v) = h2.get("/v1/auth/terms", None).await;
    assert_eq!(v["current_version"], "v2");
}

#[tokio::test]
async fn devices_enroll_list_limits_and_revoke() {
    let h = Harness::start().await;
    let s = h.sign_in_email("dev@example.org").await;
    let desktop = TestDevice::enroll(&h, &s.access, "desktop", "Office PC").await;
    // same key again is idempotent
    let (st, v) = h.post("/v1/devices", Some(&s.access), json!({"kind": "desktop", "name": "again", "ed25519_pub": pm_relay::util::b64(desktop.key.verifying_key().as_bytes()), "x25519_pub": pm_relay::util::b64(&[1u8; 32])})).await;
    assert_eq!((st, v["created"].clone()), (200, json!(false)));
    // a second desktop is refused
    let key = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
    let (st, v) = h.post("/v1/devices", Some(&s.access), json!({"kind": "desktop", "name": "two", "ed25519_pub": pm_relay::util::b64(key.verifying_key().as_bytes()), "x25519_pub": pm_relay::util::b64(&[1u8; 32])})).await;
    assert_eq!((st, code_of(&v)), (409, "LIMIT_REACHED"));
    // bad key material
    let (st, _) = h.post("/v1/devices", Some(&s.access), json!({"kind": "phone", "name": "x", "ed25519_pub": "AAAA", "x25519_pub": "AAAA"})).await;
    assert_eq!(st, 400);
    let mut phones = vec![];
    for i in 0..3 {
        phones.push(TestDevice::enroll(&h, &s.access, "phone", &format!("Phone {i}")).await);
    }
    // only phones a desktop approved count against the limit
    for p in &phones {
        let (st, v) = h.post(&format!("/v1/devices/{}/paired", p.id), Some(&s.access), json!({})).await;
        assert_eq!(st, 200, "{v}");
        assert!(v["device"]["paired_at"].as_i64().unwrap() > 0);
    }
    let key = ed25519_dalek::SigningKey::from_bytes(&[10u8; 32]);
    let (st, v) = h.post("/v1/devices", Some(&s.access), json!({"kind": "phone", "name": "4th", "ed25519_pub": pm_relay::util::b64(key.verifying_key().as_bytes()), "x25519_pub": pm_relay::util::b64(&[1u8; 32])})).await;
    assert_eq!((st, code_of(&v)), (409, "LIMIT_REACHED"));

    let (_, v) = h.get("/v1/devices", Some(&s.access)).await;
    assert_eq!(v["devices"].as_array().unwrap().len(), 4);
    // only public keys come back
    let dev = &v["devices"][0];
    assert!(dev.get("ed25519_pub").is_some() && dev.get("private").is_none());

    // another account cannot see or revoke them
    let other = h.sign_in_email("other@example.org").await;
    assert_eq!(h.get("/v1/devices", Some(&other.access)).await.1["devices"].as_array().unwrap().len(), 0);
    assert_eq!(h.delete(&format!("/v1/devices/{}", phones[0].id), Some(&other.access)).await.0, 404);

    // revoke frees the slot, and the key can never be re-enrolled
    let (st, _) = h.delete(&format!("/v1/devices/{}", phones[0].id), Some(&s.access)).await;
    assert_eq!(st, 200);
    let (st, _) = h.delete(&format!("/v1/devices/{}", phones[0].id), Some(&s.access)).await;
    assert_eq!(st, 200, "revoke is idempotent");
    let (st, v) = h.post("/v1/devices", Some(&s.access), json!({"kind": "phone", "name": "back", "ed25519_pub": pm_relay::util::b64(phones[0].key.verifying_key().as_bytes()), "x25519_pub": pm_relay::util::b64(&[1u8; 32])})).await;
    assert_eq!((st, code_of(&v)), (403, "DEVICE_REVOKED"));
    let (_, v) = h.get("/v1/devices", Some(&s.access)).await;
    assert_eq!(v["devices"].as_array().unwrap().len(), 3);
    let (_, v) = h.get("/v1/devices?include_revoked=true", Some(&s.access)).await;
    assert_eq!(v["devices"].as_array().unwrap().len(), 4);
    // new-phone mail went out for each phone (best effort)
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let notices = h.mailer.sent().into_iter().filter(|m| matches!(m.template, pm_relay::mailer::MailTemplate::NewDevice { .. })).count();
    assert!(notices >= 3);
}

fn phone_body(key: &ed25519_dalek::SigningKey, name: &str) -> Value {
    json!({"kind": "phone", "name": name, "ed25519_pub": pm_relay::util::b64(key.verifying_key().as_bytes()), "x25519_pub": pm_relay::util::b64(&[7u8; 32])})
}

async fn phone_ids(h: &Harness, token: &str) -> Vec<String> {
    let (_, v) = h.get("/v1/devices", Some(token)).await;
    v["devices"].as_array().unwrap().iter().filter(|d| d["kind"] == "phone").map(|d| d["id"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn phones_that_never_pair_do_not_use_up_the_limit() {
    let h = Harness::start_cfg(|c| c.unpaired_phone_ttl_secs = 60).await;
    let s = h.sign_in_email("unpaired@example.org").await;
    TestDevice::enroll(&h, &s.access, "desktop", "PC").await;

    // abandoned sign-ins: three phones enrol and never pair; a fourth still gets in (the oldest waiting one makes room)
    let mut waiting = vec![];
    for i in 0..3 {
        waiting.push(TestDevice::enroll(&h, &s.access, "phone", &format!("Abandoned {i}")).await);
    }
    let fourth = TestDevice::enroll(&h, &s.access, "phone", "Fourth").await;
    let ids = phone_ids(&h, &s.access).await;
    assert_eq!(ids.len(), 3, "at most 3 phones wait for pairing");
    assert!(!ids.contains(&waiting[0].id), "the oldest waiting phone was evicted");
    assert!(ids.contains(&fourth.id));
    let (_, v) = h.get("/v1/devices", Some(&s.access)).await;
    assert!(v["devices"].as_array().unwrap().iter().filter(|d| d["kind"] == "phone").all(|d| d["paired_at"].is_null()));

    // pairing: the desktop marks phones paired; idempotent; unknown ids, desktops and other accounts are refused
    let (st, v) = h.post(&format!("/v1/devices/{}/paired", fourth.id), Some(&s.access), json!({})).await;
    assert_eq!(st, 200, "{v}");
    let first = v["device"]["paired_at"].as_i64().unwrap();
    let (st, v) = h.post(&format!("/v1/devices/{}/paired", fourth.id), Some(&s.access), json!({})).await;
    assert_eq!((st, v["device"]["paired_at"].as_i64().unwrap()), (200, first));
    assert_eq!(h.post("/v1/devices/00000000000000000000000000000000/paired", Some(&s.access), json!({})).await.0, 404);
    let other = h.sign_in_email("other-unpaired@example.org").await;
    assert_eq!(h.post(&format!("/v1/devices/{}/paired", waiting[1].id), Some(&other.access), json!({})).await.0, 404);
    for w in &waiting[1..] {
        assert_eq!(h.post(&format!("/v1/devices/{}/paired", w.id), Some(&s.access), json!({})).await.0, 200);
    }

    // three paired phones: a new phone is refused at enrolment, and a waiting one cannot be marked paired either
    let key = ed25519_dalek::SigningKey::from_bytes(&[21u8; 32]);
    let (st, v) = h.post("/v1/devices", Some(&s.access), phone_body(&key, "Too many")).await;
    assert_eq!((st, code_of(&v)), (409, "LIMIT_REACHED"));
    h.delete(&format!("/v1/devices/{}", waiting[1].id), Some(&s.access)).await;
    let late = TestDevice::enroll(&h, &s.access, "phone", "Late").await;
    let extra = TestDevice::enroll(&h, &s.access, "phone", "Extra").await;
    assert_eq!(h.post(&format!("/v1/devices/{}/paired", late.id), Some(&s.access), json!({})).await.0, 200);
    let (st, v) = h.post(&format!("/v1/devices/{}/paired", extra.id), Some(&s.access), json!({})).await;
    assert_eq!((st, code_of(&v)), (409, "LIMIT_REACHED"));

    // a waiting phone expires after the TTL: at the next enrolment and in the janitor
    h.delete(&format!("/v1/devices/{}", late.id), Some(&s.access)).await;
    h.state.clock.advance(61);
    let key2 = ed25519_dalek::SigningKey::from_bytes(&[22u8; 32]);
    let (st, v) = h.post("/v1/devices", Some(&s.access), phone_body(&key2, "Fresh")).await;
    assert_eq!(st, 200, "{v}");
    let ids = phone_ids(&h, &s.access).await;
    assert!(!ids.contains(&extra.id), "the stale waiting phone was purged");
    let fresh = v["device"]["id"].as_str().unwrap().to_string();
    let now = h.state.clock.now();
    let rep = h.state.db.call(move |c| Ok(pm_relay::janitor::run_once_with(c, now + 61, 60)?)).await.unwrap();
    assert_eq!(rep.unpaired_deleted, 1);
    assert!(!phone_ids(&h, &s.access).await.contains(&fresh));
    assert!(phone_ids(&h, &s.access).await.contains(&fourth.id), "paired phones are never purged");
}

#[tokio::test]
async fn enrolling_again_while_pairing_restarts_the_waiting_time() {
    let h = Harness::start_cfg(|c| c.unpaired_phone_ttl_secs = 60).await;
    let s = h.sign_in_email("again@example.org").await;
    let key = ed25519_dalek::SigningKey::from_bytes(&[23u8; 32]);
    let (_, v) = h.post("/v1/devices", Some(&s.access), phone_body(&key, "Phone")).await;
    let id = v["device"]["id"].as_str().unwrap().to_string();
    h.state.clock.advance(40);
    let (st, v) = h.post("/v1/devices", Some(&s.access), phone_body(&key, "Phone")).await;
    assert_eq!((st, v["created"].clone(), v["device"]["id"].as_str().unwrap()), (200, json!(false), id.as_str()));
    h.state.clock.advance(40);
    let now = h.state.clock.now();
    let rep = h.state.db.call(move |c| Ok(pm_relay::janitor::run_once_with(c, now, 60)?)).await.unwrap();
    assert_eq!(rep.unpaired_deleted, 0, "seen 40 s ago, created 80 s ago: kept");
    assert_eq!(phone_ids(&h, &s.access).await, vec![id]);
}

#[tokio::test]
async fn offers_single_use_expiry_and_lookup_limits() {
    let h = Harness::start().await;
    let s = h.sign_in_email("o@example.org").await;
    let desktop = TestDevice::enroll(&h, &s.access, "desktop", "PC").await;
    let psk_hash = pm_relay::util::b64(&[5u8; 32]);

    let (st, v) = h.post("/v1/offers", Some(&s.access), json!({"desktop_device_id": desktop.id, "psk_hash": psk_hash, "short_code": true})).await;
    assert_eq!(st, 200, "{v}");
    let pair = v["pair_id"].as_str().unwrap().to_string();
    let code = v["short_code"].as_str().unwrap().to_string();
    assert_eq!(code.len(), 10);
    assert_eq!(v["ttl_secs"], 300);

    let (st, v) = h.post("/v1/offers/lookup", Some(&s.access), json!({"pair_id": pair})).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["desktop_device_id"], desktop.id.as_str());

    // short-code lookups: 5 per offer, the 6th is refused
    for i in 0..5 {
        let (st, v) = h.post("/v1/offers/lookup", Some(&s.access), json!({"short_code": code.to_lowercase()})).await;
        assert_eq!(st, 200, "lookup {i}: {v}");
    }
    let (st, v) = h.post("/v1/offers/lookup", Some(&s.access), json!({"short_code": code})).await;
    assert_eq!((st, code_of(&v)), (429, "RATE_LIMITED"));

    // another account cannot use it and cannot tell it exists
    let other = h.sign_in_email("o2@example.org").await;
    let (st, v) = h.post("/v1/offers/lookup", Some(&other.access), json!({"pair_id": pair})).await;
    assert_eq!((st, code_of(&v)), (404, "OFFER_INVALID"));
    let (st, v) = h.post("/v1/offers/lookup", Some(&other.access), json!({"pair_id": "00".repeat(16)})).await;
    assert_eq!((st, code_of(&v)), (404, "OFFER_INVALID"));

    // expiry: 5 minutes
    let (_, v) = h.post("/v1/offers", Some(&s.access), json!({"desktop_device_id": desktop.id, "psk_hash": psk_hash})).await;
    let pair2 = v["pair_id"].as_str().unwrap().to_string();
    h.state.clock.advance(299);
    assert_eq!(h.post("/v1/offers/lookup", Some(&s.access), json!({"pair_id": pair2})).await.0, 200);
    h.state.clock.advance(2);
    let (st, v) = h.post("/v1/offers/lookup", Some(&s.access), json!({"pair_id": pair2})).await;
    assert_eq!((st, code_of(&v)), (404, "OFFER_INVALID"));

    // 5 failed OPENs destroy an offer
    let (_, v) = h.post("/v1/offers", Some(&s.access), json!({"desktop_device_id": desktop.id, "psk_hash": psk_hash})).await;
    let pair3 = v["pair_id"].as_str().unwrap().to_string();
    for _ in 0..5 {
        let p = pair3.clone();
        h.state.db.call(move |c| Ok(pm_relay::offers::record_failed_open(c, &p, 1)?)).await.unwrap();
    }
    let (st, _) = h.post("/v1/offers/lookup", Some(&s.access), json!({"pair_id": pair3})).await;
    assert_eq!(st, 404);

    // bad inputs
    assert_eq!(h.post("/v1/offers", Some(&s.access), json!({"desktop_device_id": desktop.id, "psk_hash": "short"})).await.0, 400);
    assert_eq!(h.post("/v1/offers", Some(&s.access), json!({"desktop_device_id": "ff".repeat(16), "psk_hash": psk_hash})).await.0, 404);
    assert_eq!(h.post("/v1/offers", None, json!({})).await.0, 401);
}

#[tokio::test]
async fn pairing_offers_are_limited_to_ten_per_hour() {
    let h = Harness::start().await;
    let s = h.sign_in_email("lim@example.org").await;
    let d = TestDevice::enroll(&h, &s.access, "desktop", "PC").await;
    for _ in 0..10 {
        let (st, v) = h.post("/v1/offers", Some(&s.access), json!({"desktop_device_id": d.id, "psk_hash": pm_relay::util::b64(&[1u8; 32])})).await;
        assert_eq!(st, 200, "{v}");
    }
    let (st, v) = h.post("/v1/offers", Some(&s.access), json!({"desktop_device_id": d.id, "psk_hash": pm_relay::util::b64(&[1u8; 32])})).await;
    assert_eq!((st, code_of(&v)), (429, "RATE_LIMITED"));
}

#[tokio::test]
async fn account_export_and_delete() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "del@example.org").await;
    let (st, v) = h.get("/v1/account/export", Some(&s.session.access)).await;
    assert_eq!(st, 200);
    assert_eq!(v["account"]["email"], "del@example.org");
    assert_eq!(v["devices"].as_array().unwrap().len(), 2);
    assert!(v["security_events"].as_array().unwrap().iter().any(|e| e["kind"] == "sign_in"));
    assert!(v["terms_history"].as_array().unwrap().len() == 1);
    assert!(!v.to_string().contains("private"));

    let (st, _) = h.delete("/v1/account", Some(&s.session.access)).await;
    assert_eq!(st, 200);
    let (st, _) = h.get("/v1/account", Some(&s.session.access)).await;
    assert_eq!(st, 401);
    for t in ["accounts", "devices", "security_events", "terms_acceptances", "push_tokens", "offers", "session_families", "access_tokens", "refresh_tokens"] {
        let n: i64 = h.state.db.call(move |c| Ok(c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))?)).await.unwrap();
        assert_eq!(n, 0, "{t} must be empty after deletion");
    }
}

#[tokio::test]
async fn logout_revokes_the_session() {
    let h = Harness::start().await;
    let s = h.sign_in_email("lo@example.org").await;
    assert_eq!(h.post("/v1/auth/logout", Some(&s.access), json!({})).await.0, 200);
    assert_eq!(h.get("/v1/account", Some(&s.access)).await.0, 401);
    assert_eq!(h.post("/v1/auth/refresh", None, json!({"refresh_token": s.refresh})).await.0, 401);
}

#[tokio::test]
async fn cors_allows_only_the_pwa_origin() {
    let h = Harness::start().await;
    let r = h
        .http
        .request(reqwest::Method::OPTIONS, format!("{}/v1/devices", h.base))
        .header("Origin", "https://polymind-app.agotasoft.com")
        .header("Access-Control-Request-Method", "POST")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    assert_eq!(r.headers().get("access-control-allow-origin").unwrap(), "https://polymind-app.agotasoft.com");
    let r = h
        .http
        .request(reqwest::Method::OPTIONS, format!("{}/v1/devices", h.base))
        .header("Origin", "https://evil.example")
        .header("Access-Control-Request-Method", "POST")
        .send()
        .await
        .unwrap();
    assert!(r.headers().get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn janitor_enforces_retention() {
    let h = Harness::start().await;
    let s = h.sign_in_email_from("jan@example.org", Some("203.0.113.77")).await;
    let day = 86_400i64;
    let now = h.state.clock.now();
    // events of different ages, with full IPs
    h.state
        .db
        .call({
            let acc = s.account_id.clone();
            move |c| {
                for (age_days, ip) in [(1i64, "198.51.100.10"), (8, "198.51.100.11"), (30, "2001:db8:abcd:12::1"), (89, "198.51.100.12"), (91, "198.51.100.13")] {
                    c.execute(
                        "INSERT INTO security_events (account_id, kind, ip, created_at) VALUES (?1, ?2, ?3, ?4)",
                        rusqlite::params![acc, format!("age{age_days}"), ip, now - age_days * day],
                    )?;
                }
                Ok(())
            }
        })
        .await
        .unwrap();
    let rep = h.state.db.call(move |c| Ok(pm_relay::janitor::run_once(c, now)?)).await.unwrap();
    assert_eq!(rep.events_deleted, 1, "only the 91 day old event goes");
    let rows: Vec<(String, Option<String>, i64)> = h
        .state
        .db
        .call(|c| {
            let mut st = c.prepare("SELECT kind, ip, ip_truncated FROM security_events WHERE kind LIKE 'age%' ORDER BY kind")?;
            let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<Vec<_>, _>>()?;
            Ok(v)
        })
        .await
        .unwrap();
    let get = |k: &str| rows.iter().find(|r| r.0 == k).cloned().unwrap();
    assert_eq!(get("age1").1.as_deref(), Some("198.51.100.10"), "fresh IPs stay whole for 7 days");
    assert_eq!(get("age8").1.as_deref(), Some("198.51.100.0/24"));
    assert_eq!(get("age30").1.as_deref(), Some("2001:db8:abcd::/48"));
    assert_eq!(get("age89").1.as_deref(), Some("198.51.100.0/24"));
    assert!(rows.iter().all(|r| r.0 != "age91"));
    // idempotent
    let rep2 = h.state.db.call(move |c| Ok(pm_relay::janitor::run_once(c, now)?)).await.unwrap();
    assert_eq!(rep2.ips_truncated, 0);
    // the sign-in event written by the flow itself (203.0.113.77) is whole today, truncated in a week
    let later = now + 8 * day;
    h.state.db.call(move |c| Ok(pm_relay::janitor::run_once(c, later)?)).await.unwrap();
    let ip: String = h.state.db.call(|c| Ok(c.query_row("SELECT ip FROM security_events WHERE kind = 'sign_in'", [], |r| r.get(0))?)).await.unwrap();
    assert_eq!(ip, "203.0.113.0/24");
}

#[tokio::test]
async fn janitor_purges_expired_requests_offers_and_tokens() {
    let h = Harness::start().await;
    let s = h.sign_in_email("jp@example.org").await;
    let d = TestDevice::enroll(&h, &s.access, "desktop", "PC").await;
    h.post("/v1/offers", Some(&s.access), json!({"desktop_device_id": d.id, "psk_hash": pm_relay::util::b64(&[1u8; 32])})).await;
    h.post("/v1/auth/email/start", None, json!({"email": "pending@example.org", "terms_version": TERMS})).await;
    let later = h.state.clock.now() + 31 * 86_400;
    let rep = h.state.db.call(move |c| Ok(pm_relay::janitor::run_once(c, later)?)).await.unwrap();
    assert!(rep.requests_deleted >= 1 && rep.offers_deleted == 1 && rep.tokens_deleted >= 2);
    // the pending request's address is gone from the database
    let n: i64 = h.state.db.call(|c| Ok(c.query_row("SELECT COUNT(*) FROM auth_requests WHERE email IS NOT NULL", [], |r| r.get(0))?)).await.unwrap();
    assert_eq!(n, 0);
}

#[test]
fn smtp_password_comes_from_a_file_only() {
    use pm_relay::config::{SmtpConfig, SmtpTls};
    let dir = std::env::temp_dir().join(format!("pm-relay-test-{}", pm_relay::util::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let missing = SmtpConfig {
        host: "mail.example.org".into(),
        port: 465,
        tls: SmtpTls::Implicit,
        user: "info@example.org".into(),
        password_file: dir.join("nope"),
        from_address: "info@example.org".into(),
        from_name: "Polymind".into(),
    };
    assert!(pm_relay::mailer::SmtpMailer::from_config(&missing).is_err());
    let f = dir.join("pw");
    std::fs::write(&f, "secret\n").unwrap();
    let ok = SmtpConfig { password_file: f.clone(), ..missing.clone() };
    assert!(pm_relay::mailer::SmtpMailer::from_config(&ok).is_ok());
    std::fs::write(&f, "\n").unwrap();
    assert!(pm_relay::mailer::SmtpMailer::from_config(&ok).is_err(), "an empty file is refused");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn device_names_refuse_bidi_overrides_but_keep_unicode() {
    let h = Harness::start().await;
    let s = h.sign_in_email("names@example.org").await;
    let body = |name: &str, seed: u8| {
        let key = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        json!({"kind": "desktop", "name": name, "ed25519_pub": pm_relay::util::b64(key.verifying_key().as_bytes()), "x25519_pub": pm_relay::util::b64(&[1u8; 32])})
    };
    for bad in ["PC\u{202E}gpj.exe", "a\u{2066}b", "x\u{200F}", "line\nbreak", "   ", "\u{2060}", "\u{3164}", "iPhone\u{2060}15"] {
        let (st, v) = h.post("/v1/devices", Some(&s.access), body(bad, 41)).await;
        assert_eq!((st, code_of(&v)), (400, "BAD_REQUEST"), "{bad:?}");
    }
    let (st, v) = h.post("/v1/devices", Some(&s.access), body("  Çalışma Masası 👩\u{200D}💻  ", 42)).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["device"]["name"], "Çalışma Masası 👩\u{200D}💻");
    let id = v["device"]["id"].as_str().unwrap().to_string();
    let r = h
        .http
        .patch(format!("{}/v1/devices/{id}", h.base))
        .bearer_auth(&s.access)
        .json(&json!({"name": "Ofis\u{202E}"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 400, "rename uses the same rule");
}
