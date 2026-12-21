//! Logs must contain no tokens, codes, email addresses or IPs. This binary installs the real
//! redacting subscriber globally and captures everything, including blocking-pool threads.

mod common;

use std::io::Write;
use std::sync::{Arc, Mutex};

use common::*;
use pm_relay::github::{GithubProfile, TokenPoll};
use pm_relay::obs::RedactFields;
use serde_json::json;
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Capture {
        self.clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn logs_contain_no_secrets_emails_or_ips() {
    let cap = Capture::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(cap.clone())
        .with_max_level(tracing::Level::TRACE)
        .fmt_fields(RedactFields)
        .with_ansi(false)
        .with_target(false)
        .finish();
    tracing::subscriber::set_global_default(sub).unwrap();

    // The layer itself: secret-named fields and secret-looking values never survive.
    tracing::info!(token = "pma_THISMUSTNOTAPPEAR0123456789", email = "leak@example.org", code = "12345678", "login of leak2@example.org from 203.0.113.250 key pmr_ALSOMUSTNOTAPPEAR0123456789");

    let h = Harness::start().await;
    let ip = "203.0.113.77";
    let email = "sentinel.user@example.org";
    let mut secrets: Vec<String> = vec![email.into(), "203.0.113.77".into(), "leak@example.org".into(), "leak2@example.org".into(), "203.0.113.250".into()];

    // email sign-in with a wrong code first
    let (_, v) = h.post_from("/v1/auth/email/start", None, json!({"email": email, "terms_version": TERMS}), Some(ip)).await;
    let rid = v["request_id"].as_str().unwrap().to_string();
    let (code, link) = h.mailer.last_sign_in(email).unwrap();
    secrets.extend([rid.clone(), code.clone(), link.clone(), link.split("t=").nth(1).unwrap().to_string()]);
    h.post_from("/v1/auth/email/verify", None, json!({"request_id": rid, "code": "00000000"}), Some(ip)).await;
    h.post_from("/v1/auth/email/verify", None, json!({"request_id": rid, "code": code}), Some(ip)).await;
    let (_, v) = h.post_from("/v1/auth/email/poll", None, json!({"request_id": rid}), Some(ip)).await;
    let sess = Session::from(&v["session"]);
    secrets.extend([sess.access.clone(), sess.refresh.clone()]);
    // rotation and a reuse
    let (_, v) = h.post_from("/v1/auth/refresh", None, json!({"refresh_token": sess.refresh}), Some(ip)).await;
    let rotated = Session::from(&v["session"]);
    secrets.extend([rotated.access.clone(), rotated.refresh.clone()]);
    h.post_from("/v1/auth/refresh", None, json!({"refresh_token": sess.refresh}), Some(ip)).await;
    // bad bearer
    h.get("/v1/devices", Some("pma_nottherealthingnottherealthing000000")).await;

    // GitHub sign-in
    {
        let mut g = h.github.0.lock().unwrap();
        g.polls.push_back(TokenPoll::Token(FAKE_GH_TOKEN.into()));
        g.profile = Some(GithubProfile { id: 99, email: Some("gh.person@example.org".into()) });
    }
    secrets.extend([FAKE_GH_TOKEN.into(), FAKE_GH_DEVICE_CODE.into(), FAKE_GH_USER_CODE.into(), "gh.person@example.org".into()]);
    let (_, v) = h.post_from("/v1/auth/github/start", None, json!({"terms_version": TERMS}), Some(ip)).await;
    let grid = v["request_id"].as_str().unwrap().to_string();
    secrets.push(grid.clone());
    h.post_from("/v1/auth/github/poll", None, json!({"request_id": grid}), Some(ip)).await;

    // a fresh account with devices, offers, and a websocket exchange
    let h2s = h.sign_in_email_from("second.person@example.org", Some("198.51.100.200")).await;
    secrets.extend([h2s.access.clone(), h2s.refresh.clone(), "second.person@example.org".into(), "198.51.100.200".into()]);
    let desktop = TestDevice::enroll(&h, &h2s.access, "desktop", "PC").await;
    let phone = TestDevice::enroll(&h, &h2s.access, "phone", "Phone").await;
    let (_, o) = h.post("/v1/offers", Some(&h2s.access), json!({"desktop_device_id": desktop.id, "psk_hash": pm_relay::util::b64(&[3u8; 32]), "short_code": true})).await;
    secrets.push(o["short_code"].as_str().unwrap().to_string());
    let mut d = ws_login(&h, &desktop).await.unwrap();
    let mut p = ws_login(&h, &phone).await.unwrap();
    let sid = pm_remote_proto::Sid(pm_relay::util::rand_bytes::<16>());
    send_frame(&mut p, pm_remote_proto::Frame::new(pm_remote_proto::FrameType::Open, sid, open_payload(0, desktop.id_bytes(), b"SECRET-NOISE-BYTES-1"))).await;
    let _ = recv_frame(&mut d).await;
    send_frame(&mut d, pm_remote_proto::Frame::new(pm_remote_proto::FrameType::Accept, sid, b"SECRET-NOISE-BYTES-2".to_vec())).await;
    let _ = recv_frame(&mut p).await;
    send_frame(&mut p, pm_remote_proto::Frame::new(pm_remote_proto::FrameType::Data, sid, b"SECRET-CIPHERTEXT-PAYLOAD".to_vec())).await;
    let _ = recv_frame(&mut d).await;
    h.delete(&format!("/v1/devices/{}", phone.id), Some(&h2s.access)).await;
    let _ = recv_frame(&mut p).await;
    h.get("/v1/account/export", Some(&h2s.access)).await;
    h.delete("/v1/account", Some(&h2s.access)).await;
    // run the janitor and let background tasks finish logging
    let now = h.state.clock.now();
    h.state.db.call(move |c| Ok(pm_relay::janitor::run_once(c, now)?)).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let log = String::from_utf8(cap.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("request"), "the request log must exist or this test proves nothing:\n{log}");
    assert!(log.contains("[redacted]"), "the redaction layer must have acted");
    assert!(log.lines().count() > 20);
    for needle in secrets.iter().chain(["pma_THISMUSTNOTAPPEAR", "pmr_ALSOMUSTNOTAPPEAR", "12345678", "SECRET-NOISE", "SECRET-CIPHERTEXT"].map(String::from).iter()) {
        assert!(!needle.is_empty());
        assert!(!log.contains(needle.as_str()), "log leaked {needle:?}");
    }
    // no query strings, no bearer headers, no hex device ids or other long opaque strings
    assert!(!log.contains("?t="));
    assert!(!log.to_lowercase().contains("authorization"));
    assert!(!log.contains(&desktop.id) && !log.contains(&phone.id) && !log.contains(&h2s.account_id));
    let ip_re = regex::Regex::new(r"\b\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}\b").unwrap();
    assert!(!ip_re.is_match(&log), "an IP address is in the log");
    assert!(!regex::Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[a-z]{2,}").unwrap().is_match(&log), "an email address is in the log");
}
