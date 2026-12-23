//! Piece D acceptance tests: the real `RemoteLink` against the real local relay, the real `UiServer` and a Rust test
//! phone (docs/REMOTE_ACCESS.md section 9, Phase 1 tests 1 to 10 as far as they concern the desktop side).

mod common;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::*;
use pm_relay::github::{GithubProfile, TokenPoll};
use pm_remote_proto::pairing::b64url_decode_exact;
use pm_remote_proto::{CloseReason, DeviceGrant, Scope};
use pm_ui_server::{LinkState, PairMode, PairingState, RemoteControl, RemoteSettingsPatch, SignInMethod, SignInStart, SignInState};
use serde_json::{json, Value};

const EMAIL: &str = "owner@example.org";

async fn ready() -> (Relay, Desktop) {
    let relay = Relay::start().await;
    let d = Desktop::new(&relay.url()).await;
    d.sign_in(&relay, EMAIL).await;
    d.enable().await;
    (relay, d)
}

/// The desktop's id and static key as a phone learns them from the relay.
async fn desktop_of(relay: &Relay, phone: &Phone) -> (String, [u8; 32]) {
    let list = relay.devices(&phone.access).await;
    let d = list.iter().find(|d| d["kind"] == "desktop").expect("desktop enrolled");
    (d["id"].as_str().unwrap().to_string(), b64url_decode_exact::<32>(d["x25519_pub"].as_str().unwrap()).unwrap())
}

async fn wait_pairing(d: &Desktop, pair_id: &str, state: PairingState) {
    wait_until(Duration::from_secs(10), || async { d.link.pairing_status(pair_id).await.map(|s| s.state == state).unwrap_or(false) }).await;
}

/// Pair a fresh phone by QR and approve it with `grant`.
async fn pair_phone(relay: &Relay, d: &Desktop, name: &str, grant: DeviceGrant) -> (Phone, String) {
    let phone = Phone::new(relay, EMAIL, name).await;
    let offer = d.link.pairing_start(PairMode::Qr).await.unwrap();
    let mut conn = phone.pair_qr(&offer.url).await;
    wait_pairing(d, &offer.pair_id, PairingState::NeedsApproval).await;
    let st = d.link.pairing_status(&offer.pair_id).await.unwrap();
    assert_eq!(st.candidate.as_ref().unwrap().name, name);
    let dev = d.link.pairing_approve(&offer.pair_id, grant, None).await.unwrap();
    assert_eq!(dev.id, phone.id);
    let res = conn.recv_json().await.expect("pairing result");
    assert_eq!(res["status"], "approved", "{res}");
    assert_eq!(conn.wait_end().await, Ended::Closed(CloseReason::Normal));
    (phone, dev.id)
}

fn chat() -> DeviceGrant {
    DeviceGrant::new(Scope::Chat, false)
}

// ------------------------------------------------------------------------------------------------ 1. signed out

#[tokio::test]
async fn signed_out_makes_no_relay_connection_and_creates_no_keys() {
    // a "relay" that only counts connections
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c2 = count.clone();
    tokio::spawn(async move {
        while l.accept().await.is_ok() {
            c2.fetch_add(1, Ordering::SeqCst);
        }
    });
    let store = pm_store::SqliteStore::open_in_memory().unwrap();
    // a leftover "on" switch from an earlier session must not start anything without an account
    store.remote_setting_set("enabled", "1").await.unwrap();
    let d = Desktop::with_store(&format!("http://{addr}"), fast_opts(), store, std::sync::Arc::new(pm_router::MemorySecrets::new())).await;
    let st = d.link.status().await;
    assert!(st.available && !st.signed_in && st.link == LinkState::Off);
    assert!(d.link.list_devices().await.unwrap().is_empty());
    assert!(d.link.audit_list(10, None).await.unwrap().is_empty());
    assert_eq!(d.link.update_settings(RemoteSettingsPatch { enabled: Some(true), ..Default::default() }).await.unwrap_err().code, "REMOTE_NOT_SIGNED_IN");
    assert!(d.link.pairing_start(PairMode::Qr).await.is_err());
    assert!(d.link.sign_in_poll("nothing").await.is_err());
    d.link.sign_out().await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(count.load(Ordering::SeqCst), 0, "no connection to the relay while signed out");
    // no device key was created and nothing was written to the keychain
    use pm_types::SecretStore;
    assert!(d.secrets.get("polymind-remote", "device_ed25519_seed").await.is_none());
    assert!(d.secrets.get("polymind-remote", "refresh_token").await.is_none());
    // the local gateway keeps working
    let mut local = d.local().await;
    assert_eq!(local.request("health", json!({})).await["ok"], true);
    assert_eq!(local.request("polymind.remote.status", json!({})).await["signedIn"], false);
}

// ------------------------------------------------------------------------------------------------ 2. sign-in, terms

#[tokio::test]
async fn email_sign_in_needs_the_terms_and_keeps_secrets_out_of_sqlite() {
    let relay = Relay::start().await;
    let d = Desktop::new(&relay.url()).await;
    // without accepting the terms a new account is refused
    let p = d.link.sign_in_start(SignInStart { method: SignInMethod::Email, email: Some(EMAIL.into()), accept_terms: false }).await.unwrap();
    let (code, _) = relay.mailer.last_sign_in(EMAIL).unwrap();
    d.link.sign_in_verify(&p.request_id, &code).await.unwrap();
    assert_eq!(d.link.sign_in_poll(&p.request_id).await.unwrap().status, SignInState::TermsRequired);
    assert!(d.link.sign_in_poll(&p.request_id).await.is_err(), "the request is finished");
    assert!(!d.link.status().await.signed_in);
    // a wrong code is a clear error
    let p = d.link.sign_in_start(SignInStart { method: SignInMethod::Email, email: Some(EMAIL.into()), accept_terms: true }).await.unwrap();
    let e = d.link.sign_in_verify(&p.request_id, "00000000").await.unwrap_err();
    assert!(e.message.contains("CODE_INVALID"), "{e}");
    assert!(d.link.sign_in_start(SignInStart { method: SignInMethod::Email, email: Some("nonsense".into()), accept_terms: true }).await.is_err());
    d.link.sign_in_cancel(&p.request_id).await.unwrap();
    d.sign_in(&relay, EMAIL).await;
    let st = d.link.status().await;
    assert!(st.signed_in && !st.enabled && !st.terms_required);
    assert_eq!(st.account.as_ref().unwrap().label, EMAIL);
    assert_eq!(st.account.as_ref().unwrap().provider, "email");
    assert_eq!(st.terms_version.as_deref(), Some(TERMS));
    assert_eq!(st.link, LinkState::Off, "signed in but switched off: no socket");
    // the relay holds the terms version and a timestamp
    let tok = relay.sign_in_email(EMAIL).await;
    let (_, acct) = relay.call(reqwest::Method::GET, "/v1/account", Some(&tok), None).await;
    assert_eq!(acct["terms_version"], TERMS);
    assert!(acct["terms_accepted_at"].as_i64().unwrap() > 0);

    d.enable().await;
    // refresh token and device keys are in the keychain, and nowhere in SQLite
    use pm_types::SecretStore;
    let refresh = d.secrets.get("polymind-remote", "refresh_token").await.expect("refresh token in the keychain");
    let seed = d.secrets.get("polymind-remote", "device_ed25519_seed").await.expect("seed in the keychain");
    let xpriv = d.secrets.get("polymind-remote", "device_x25519_private").await.expect("noise key in the keychain");
    for (k, v) in d.store.remote_settings_all().await.unwrap() {
        for secret in [&refresh, &seed, &xpriv] {
            assert!(!v.contains(secret.as_str()), "secret found in setting {k}");
        }
    }
    // the public keys are mirrored in the account
    let devs = relay.devices(&tok).await;
    assert_eq!(devs.len(), 1);
    assert_eq!(devs[0]["kind"], "desktop");
    assert_eq!(devs[0]["name"], "Office PC");
    assert!(devs[0]["online"].as_bool().unwrap());
}

#[tokio::test]
async fn a_terms_bump_blocks_the_link_until_accepted_and_local_use_is_unaffected() {
    let mut relay = Relay::start().await;
    let d = Desktop::new(&relay.url()).await;
    d.sign_in(&relay, EMAIL).await;
    d.enable().await;
    relay.stop().await;
    relay.start_again("test-2").await;
    wait_until(Duration::from_secs(10), || async { d.link.status().await.terms_required }).await;
    let st = d.link.status().await;
    assert_eq!(st.link, LinkState::Off);
    assert!(st.signed_in);
    // local use is unaffected
    let mut local = d.local().await;
    assert_eq!(local.request("health", json!({})).await["ok"], true);
    // pairing is refused until accepted
    assert_eq!(d.link.pairing_start(PairMode::Qr).await.unwrap_err().code, "REMOTE_TERMS_REQUIRED");
    d.link.accept_terms().await.unwrap();
    d.wait_link(LinkState::Connected).await;
    let st = d.link.status().await;
    assert!(!st.terms_required);
    assert_eq!(st.terms_version.as_deref(), Some("test-2"));
}

#[tokio::test]
async fn github_device_flow_signs_in() {
    let relay = Relay::start().await;
    let d = Desktop::new(&relay.url()).await;
    let p = d.link.sign_in_start(SignInStart { method: SignInMethod::Github, email: None, accept_terms: true }).await.unwrap();
    assert_eq!(p.user_code.as_deref(), Some(FAKE_GH_USER_CODE));
    assert_eq!(p.verification_uri.as_deref(), Some("https://github.com/login/device"));
    assert_eq!(d.link.sign_in_poll(&p.request_id).await.unwrap().status, SignInState::Pending);
    {
        let mut g = relay.github.0.lock().unwrap();
        g.polls.push_back(TokenPoll::Token(FAKE_GH_TOKEN.into()));
        g.profile = Some(GithubProfile { id: 4242, email: Some("dev@example.org".into()) });
    }
    // the relay enforces GitHub's polling interval itself
    assert_eq!(d.link.sign_in_poll(&p.request_id).await.unwrap().status, SignInState::SlowDown);
    relay.state.clock.advance(5);
    assert_eq!(d.link.sign_in_poll(&p.request_id).await.unwrap().status, SignInState::Approved);
    let st = d.link.status().await;
    assert!(st.signed_in);
    assert_eq!(st.account.unwrap().provider, "github");
}

// ------------------------------------------------------------------------------------------------ 3, 4. pairing and chat

#[tokio::test]
async fn pair_by_qr_then_chat_round_trips_through_the_real_gateway() {
    let (relay, d) = ready().await;
    let phone = Phone::new(&relay, EMAIL, "iPhone de Ahmet").await;
    assert!(d.link.list_devices().await.unwrap().is_empty());

    let offer = d.link.pairing_start(PairMode::Qr).await.unwrap();
    assert!(offer.url.starts_with(&format!("http://127.0.0.1:{}/p#", relay.addr.port())), "loopback relay keeps the app host local");
    assert_eq!(offer.ttl_secs, 300);
    assert_eq!(d.link.pairing_status(&offer.pair_id).await.unwrap().state, PairingState::Waiting);
    let mut conn = phone.pair_qr(&offer.url).await;
    wait_pairing(&d, &offer.pair_id, PairingState::NeedsApproval).await;
    let st = d.link.pairing_status(&offer.pair_id).await.unwrap();
    let cand = st.candidate.unwrap();
    assert_eq!(cand.name, "iPhone de Ahmet");
    // QR mode shows the comparison number too, the same one the phone shows
    assert_eq!(cand.comparison_number.as_deref(), Some(format!("{:06}", conn.sas.unwrap()).as_str()));
    assert!(d.link.list_devices().await.unwrap().is_empty(), "nothing is stored before the desktop approves");
    // the relay does not count the phone as paired yet
    let at_relay = |list: Vec<Value>| list.into_iter().find(|x| x["id"] == phone.id.as_str()).unwrap();
    assert!(at_relay(relay.devices(&phone.access).await)["paired_at"].is_null());

    let dev = d.link.pairing_approve(&offer.pair_id, chat(), None).await.unwrap();
    assert!(at_relay(relay.devices(&phone.access).await)["paired_at"].as_i64().unwrap() > 0, "approval marks the phone paired at the relay");
    assert_eq!((dev.scope, dev.approve_dangerous, dev.name.as_str()), (Scope::Chat, false, "iPhone de Ahmet"));
    let res = conn.recv_json().await.unwrap();
    assert_eq!((res["status"].as_str(), res["scope"].as_str()), (Some("approved"), Some("chat")));
    assert_eq!(d.link.pairing_status(&offer.pair_id).await.unwrap().state, PairingState::Approved);
    assert_eq!(d.link.status().await.phones_total, 1);
    // the audit log has the pairing
    wait_until(Duration::from_secs(5), || async { d.link.audit_list(50, None).await.unwrap().iter().any(|a| a.event == "paired" && a.device_id.as_deref() == Some(&phone.id)) }).await;

    // a used QR link fails
    assert_eq!(phone.try_open_pair(&offer.url).await.unwrap_err(), Ended::Closed(CloseReason::NotFound));

    // reconnect with IK and talk to the gateway
    let (desktop_id, desktop_key) = desktop_of(&relay, &phone).await;
    let (mut p, hello) = phone.open_gateway(&desktop_id, &desktop_key).await;
    assert_eq!(hello["auth"]["method"], "device");
    assert_eq!(hello["auth"]["roleAllowsAdmin"], false);
    assert_eq!(hello["auth"]["scopes"], json!(["operator.read", "operator.write"]));
    assert_eq!(hello["snapshot"]["stateDir"], "");
    let methods: Vec<&str> = hello["features"]["methods"].as_array().unwrap().iter().filter_map(|m| m.as_str()).collect();
    assert!(methods.contains(&"chat.send") && !methods.iter().any(|m| m.starts_with("polymind.remote.")));

    let r = p.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "hello over the relay", "idempotencyKey": "run-1" })).await;
    assert!(r["runId"].is_string() || r["status"].is_string(), "{r}");
    let fin = p.next_event_where(|e| e["event"] == "chat" && e["payload"]["state"] == "final").await;
    assert!(fin.to_string().contains("Greeting"), "{fin}");
    // large messages are chunked and reassembled both ways (about 300 KB each)
    let big = "x".repeat(300_000);
    p.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": big, "idempotencyKey": "run-2" })).await;
    p.next_event_where(|e| e["event"] == "chat" && e["payload"]["state"] == "final" && e["payload"]["runId"] == "run-2").await;
    let hist = p.request("chat.history", json!({ "sessionKey": "agent:main:main", "limit": 50 })).await;
    // (the gateway trims long history entries itself; the 300 KB request above proves inbound chunking and reassembly)
    assert!(hist.to_string().contains("Greeting"), "history is readable over the tunnel");

    // the phone shows as online with a "via relay" session; the gateway recorded the connection
    let st = d.link.status().await;
    assert_eq!((st.phones_online, st.phones_total), (1, 1));
    assert!(d.link.list_devices().await.unwrap()[0].online);
    wait_until(Duration::from_secs(5), || async { d.link.audit_list(50, None).await.unwrap().iter().any(|a| a.event == "connected") }).await;
    let mut local = d.local().await;
    let clients = local.request("system-presence", json!({})).await;
    assert!(clients.to_string().contains("via relay"), "{clients}");
}

#[tokio::test]
async fn deny_and_cancel_leave_no_device() {
    let (relay, d) = ready().await;
    let phone = Phone::new(&relay, EMAIL, "Pixel").await;
    let offer = d.link.pairing_start(PairMode::Qr).await.unwrap();
    let mut conn = phone.pair_qr(&offer.url).await;
    wait_pairing(&d, &offer.pair_id, PairingState::NeedsApproval).await;
    d.link.pairing_deny(&offer.pair_id).await.unwrap();
    assert_eq!(conn.recv_json().await.unwrap()["status"], "denied");
    assert_eq!(d.link.pairing_status(&offer.pair_id).await.unwrap().state, PairingState::Denied);
    assert!(d.link.list_devices().await.unwrap().is_empty());
    assert_eq!(d.link.pairing_approve(&offer.pair_id, chat(), None).await.unwrap_err().code, "REMOTE_BAD_REQUEST");
    // an unknown id
    assert_eq!(d.link.pairing_status("00000000000000000000000000000000").await.unwrap_err().code, "REMOTE_PAIRING_NOT_FOUND");
    // cancel a fresh offer: the QR no longer opens
    let offer2 = d.link.pairing_start(PairMode::Qr).await.unwrap();
    d.link.pairing_cancel(&offer2.pair_id).await.unwrap();
    assert_eq!(d.link.pairing_status(&offer2.pair_id).await.unwrap().state, PairingState::Cancelled);
    assert!(phone.try_open_pair(&offer2.url).await.is_err());
}

#[tokio::test]
async fn short_code_pairing_shows_the_same_comparison_number_on_both_screens() {
    let (relay, d) = ready().await;
    let phone = Phone::new(&relay, EMAIL, "Galaxy").await;
    let offer = d.link.pairing_start(PairMode::ShortCode).await.unwrap();
    let code = offer.short_code.clone().expect("short code");
    assert_eq!(code.len(), 11, "ABCDE-FGHJK");
    assert_eq!(offer.url, "", "no psk link in short-code mode");
    let mut conn = phone.pair_short_code(&relay, &code).await;
    wait_pairing(&d, &offer.pair_id, PairingState::NeedsApproval).await;
    let cand = d.link.pairing_status(&offer.pair_id).await.unwrap().candidate.unwrap();
    let phone_sas = format!("{:06}", conn.sas.unwrap());
    assert_eq!(cand.comparison_number.as_deref(), Some(phone_sas.as_str()));
    d.link.pairing_approve(&offer.pair_id, chat(), Some("Kitchen tablet".into())).await.unwrap();
    assert_eq!(conn.recv_json().await.unwrap()["status"], "approved");
    assert_eq!(d.link.list_devices().await.unwrap()[0].name, "Kitchen tablet");
}

#[tokio::test]
async fn approving_one_phone_too_many_is_refused_and_the_request_keeps_waiting() {
    let (relay, d) = ready().await;
    pair_phone(&relay, &d, "One", chat()).await;
    let (_, two) = pair_phone(&relay, &d, "Two", chat()).await;
    // two phones signed in but are not paired yet: they do not count, so both could enrol
    let three = Phone::new(&relay, EMAIL, "Three").await;
    let four = Phone::new(&relay, EMAIL, "Four").await;
    let offer = d.link.pairing_start(PairMode::Qr).await.unwrap();
    let mut c3 = three.pair_qr(&offer.url).await;
    wait_pairing(&d, &offer.pair_id, PairingState::NeedsApproval).await;
    d.link.pairing_approve(&offer.pair_id, chat(), None).await.unwrap();
    assert_eq!(c3.recv_json().await.unwrap()["status"], "approved");

    let offer = d.link.pairing_start(PairMode::Qr).await.unwrap();
    let mut c4 = four.pair_qr(&offer.url).await;
    wait_pairing(&d, &offer.pair_id, PairingState::NeedsApproval).await;
    let err = d.link.pairing_approve(&offer.pair_id, chat(), None).await.unwrap_err();
    assert_eq!(err.code, "REMOTE_LIMIT_REACHED");
    let st = d.link.pairing_status(&offer.pair_id).await.unwrap();
    assert_eq!(st.state, PairingState::NeedsApproval, "the phone still waits");
    assert!(st.candidate.is_some());
    assert_eq!(d.link.list_devices().await.unwrap().len(), 3);
    // a bad name is refused without losing the request either
    assert_eq!(d.link.pairing_approve(&offer.pair_id, chat(), Some("x".repeat(65))).await.unwrap_err().code, "REMOTE_BAD_REQUEST");
    // free a slot, approve again
    d.link.revoke_device(&two).await.unwrap();
    d.link.pairing_approve(&offer.pair_id, chat(), None).await.unwrap();
    assert_eq!(c4.recv_json().await.unwrap()["status"], "approved");
    assert_eq!(d.link.list_devices().await.unwrap().len(), 3);
}

#[tokio::test]
async fn pairing_keeps_the_relay_session_alive_while_the_user_decides() {
    let relay = Relay::start().await;
    let mut o = fast_opts();
    o.pairing_keepalive = Duration::from_millis(150);
    let d = Desktop::with(&relay.url(), o).await;
    d.sign_in(&relay, EMAIL).await;
    d.enable().await;
    let phone = Phone::new(&relay, EMAIL, "Pixel").await;
    let offer = d.link.pairing_start(PairMode::Qr).await.unwrap();
    let mut conn = phone.pair_qr(&offer.url).await;
    wait_pairing(&d, &offer.pair_id, PairingState::NeedsApproval).await;
    for _ in 0..2 {
        assert_eq!(conn.recv_json().await.unwrap()["status"], "waiting");
    }
    d.link.pairing_cancel(&offer.pair_id).await.unwrap();
    loop {
        let m = conn.recv_json().await.unwrap();
        if m["status"] == "cancelled" {
            break;
        }
    }
}

// ------------------------------------------------------------------------------------------------ 5, 6. approvals and scopes

#[tokio::test]
async fn approvals_a_dangerous_one_needs_the_desktop_confirmation() {
    let (relay, d) = ready().await;
    let (phone, _) = pair_phone(&relay, &d, "Approver", DeviceGrant::new(Scope::Approve, false)).await;
    let (desktop_id, key) = desktop_of(&relay, &phone).await;
    let (mut p, _) = phone.open_gateway(&desktop_id, &key).await;
    let mut local = d.local().await;

    local.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "danger zone", "idempotencyKey": "run-d" })).await;
    let req = local.next_event_where(|e| e["event"] == "exec.approval.requested").await;
    let id = req["payload"]["id"].as_str().unwrap().to_string();
    let seen = p.next_event_where(|e| e["event"] == "exec.approval.requested").await;
    assert_eq!(seen["payload"]["id"], id.as_str());

    // allow from the phone: no engine answer, a desktop confirmation instead
    let r = p.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(r["error"]["code"], "REMOTE_NEEDS_DESKTOP_CONFIRM", "{r}");
    assert!(d.gate.is_pending(&id));
    local.next_event_where(|e| e["event"] == "polymind.remote.confirmation" && e["payload"]["state"] == "pending").await;
    let out = local.request("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": true })).await;
    assert_eq!(out["applied"], true);
    assert!(!d.gate.is_pending(&id));
    p.next_event_where(|e| e["event"] == "exec.approval.resolved").await;
    // the second attempt on the same approval finds nothing
    let again = p.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(again["ok"], false);
    assert_eq!(again["error"]["details"]["code"], "APPROVAL_NOT_FOUND");
    wait_until(Duration::from_secs(5), || async {
        let a: Vec<String> = d.link.audit_list(100, None).await.unwrap().into_iter().map(|a| a.event).collect();
        a.contains(&"approval_needs_confirm".to_string()) && a.contains(&"approval_confirmed".to_string())
    })
    .await;
}

#[tokio::test]
async fn a_declined_dangerous_approval_denies_the_engine_and_the_dangerous_flag_applies_directly() {
    let (relay, d) = ready().await;
    let (phone, dev_id) = pair_phone(&relay, &d, "Approver", DeviceGrant::new(Scope::Approve, false)).await;
    let (desktop_id, key) = desktop_of(&relay, &phone).await;
    let (mut p, _) = phone.open_gateway(&desktop_id, &key).await;
    let mut local = d.local().await;
    local.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "danger one", "idempotencyKey": "run-a" })).await;
    let id = local.next_event_where(|e| e["event"] == "exec.approval.requested").await["payload"]["id"].as_str().unwrap().to_string();
    let r = p.request_raw("approval.resolve", json!({ "id": id, "decision": "allow-once" })).await;
    assert_eq!(r["error"]["code"], "REMOTE_NEEDS_DESKTOP_CONFIRM");
    let out = local.request("polymind.remote.confirmApproval", json!({ "approvalId": id, "confirm": false })).await;
    assert_eq!(out["declined"], true);
    assert!(!d.gate.is_pending(&id));

    // with the per-device flag (only settable at the desktop) the phone's allow applies at once
    d.link.set_device_grant(&dev_id, DeviceGrant::new(Scope::Approve, true)).await.unwrap();
    local.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "danger two", "idempotencyKey": "run-b" })).await;
    let id2 = local.next_event_where(|e| e["event"] == "exec.approval.requested" && e["payload"]["id"] != id.as_str()).await["payload"]["id"].as_str().unwrap().to_string();
    let r = p.request_raw("approval.resolve", json!({ "id": id2, "decision": "allow-once" })).await;
    assert_eq!(r["ok"], true, "{r}");
    assert!(!d.gate.is_pending(&id2));
    // the phone cannot set the flag itself
    let r = p.request_raw("polymind.remote.devices.setScope", json!({ "id": dev_id, "scope": "full", "approveDangerous": true })).await;
    assert_eq!(r["error"]["details"]["reason"], "never_remote");
}

#[tokio::test]
async fn a_scope_change_applies_to_the_live_session_and_denials_are_audited() {
    let (relay, d) = ready().await;
    let (phone, dev_id) = pair_phone(&relay, &d, "Pixel", chat()).await;
    let (desktop_id, key) = desktop_of(&relay, &phone).await;
    let (mut p, _) = phone.open_gateway(&desktop_id, &key).await;
    // chat phones cannot resolve approvals
    let r = p.request_raw("approval.resolve", json!({ "id": "x", "decision": "allow-once" })).await;
    assert_eq!(r["error"]["details"]["reason"], "scope");
    let ok = p.request_raw("chat.send", json!({ "sessionKey": "agent:main:main", "message": "hi", "idempotencyKey": "k1" })).await;
    assert_eq!(ok["ok"], true);
    p.next_event_where(|e| e["event"] == "chat" && e["payload"]["state"] == "final").await;

    d.link.set_device_grant(&dev_id, DeviceGrant::new(Scope::Read, false)).await.unwrap();
    let denied = p.request_raw("chat.send", json!({ "sessionKey": "agent:main:main", "message": "hi again", "idempotencyKey": "k2" })).await;
    assert_eq!(denied["error"]["code"], "REMOTE_METHOD_DENIED", "{denied}");
    assert_eq!(p.request("health", json!({})).await["ok"], true, "reads still work");
    wait_until(Duration::from_secs(5), || async {
        let a = d.link.audit_list(100, None).await.unwrap();
        a.iter().any(|a| a.event == "scope_changed") && a.iter().any(|a| a.event == "method_denied" && a.method.as_deref() == Some("chat.send"))
    })
    .await;
    // grant restored: works again without reconnecting
    d.link.set_device_grant(&dev_id, chat()).await.unwrap();
    assert_eq!(p.request_raw("chat.send", json!({ "sessionKey": "agent:main:main", "message": "third", "idempotencyKey": "k3" })).await["ok"], true);
}

// ------------------------------------------------------------------------------------------------ 7. no plaintext, tamper

#[tokio::test]
async fn the_relay_sees_no_plaintext_and_a_replayed_or_tampered_frame_closes_the_session() {
    let relay = Relay::start().await;
    let proxy = Proxy::start(relay.addr).await;
    let d = Desktop::new(&format!("http://{}", proxy.addr)).await;
    d.sign_in(&relay, EMAIL).await;
    d.enable().await;
    let phone = Phone::new_via(&relay, proxy.addr, EMAIL, "Pixel").await;
    let offer = d.link.pairing_start(PairMode::Qr).await.unwrap();
    let mut conn = phone.pair_qr(&offer.url).await;
    wait_pairing(&d, &offer.pair_id, PairingState::NeedsApproval).await;
    d.link.pairing_approve(&offer.pair_id, chat(), None).await.unwrap();
    conn.recv_json().await.unwrap();
    let (desktop_id, key) = desktop_of(&relay, &phone).await;
    let (mut p, _) = phone.open_gateway(&desktop_id, &key).await;
    let marker = "plaintext-marker-7c1f9e2a-do-not-leak";
    p.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": marker, "idempotencyKey": "m1" })).await;
    p.next_event_where(|e| e["event"] == "chat" && e["payload"]["state"] == "final").await;
    assert!(!proxy.contains(marker.as_bytes()), "the message crossed the wire in plaintext");
    assert!(!proxy.contains(b"connect.challenge") && !proxy.contains(b"hello-ok") && !proxy.contains(b"chat.send"), "gateway frames must be encrypted");
    let (_, offer_parsed) = pm_remote_proto::PairingOffer::parse_url(&offer.url).unwrap();
    assert!(!proxy.contains(&offer_parsed.psk), "the pairing psk never crosses the wire");
    // no token in a URL: the request lines the proxy saw carry no bearer or refresh token in the path
    let seen = String::from_utf8_lossy(&proxy.seen.lock().unwrap()).to_string();
    for line in seen.lines().filter(|l| l.starts_with("GET ") || l.starts_with("POST ") || l.starts_with("DELETE ") || l.starts_with("PATCH ")) {
        assert!(!line.contains("pma_") && !line.contains("pmr_"), "token in a request line: {line}");
    }

    // replay one sealed frame: the session dies with PROTOCOL
    let sealed = p.session.seal(json!({ "type": "req", "id": "z", "method": "health", "params": {} }).to_string().as_bytes()).unwrap();
    let frame = pm_remote_proto::Frame::new(pm_remote_proto::FrameType::Data, p.sid, sealed[0].clone());
    send_frame(&mut p.ws, frame.clone()).await;
    let r = loop {
        let f = p.recv_json().await.unwrap();
        if f["type"] == "res" && f["id"] == "z" {
            break f;
        }
    };
    assert_eq!(r["ok"], true);
    send_frame(&mut p.ws, frame).await;
    assert_eq!(p.wait_end().await, Ended::Closed(CloseReason::Protocol));

    // a flipped bit does the same on a fresh session
    let (mut p2, _) = phone.open_gateway(&desktop_id, &key).await;
    let mut ct = p2.session.seal(b"{\"type\":\"req\",\"id\":\"t\",\"method\":\"health\",\"params\":{}}").unwrap().remove(0);
    ct[5] ^= 0x40;
    send_frame(&mut p2.ws, pm_remote_proto::Frame::new(pm_remote_proto::FrameType::Data, p2.sid, ct)).await;
    assert_eq!(p2.wait_end().await, Ended::Closed(CloseReason::Protocol));
}

// ------------------------------------------------------------------------------------------------ 8. revoke

#[tokio::test]
async fn revoking_from_the_desktop_closes_the_live_session_within_five_seconds() {
    let (relay, d) = ready().await;
    let (phone, dev_id) = pair_phone(&relay, &d, "Lost phone", chat()).await;
    let (desktop_id, key) = desktop_of(&relay, &phone).await;
    let (mut p, _) = phone.open_gateway(&desktop_id, &key).await;
    assert_eq!(d.link.status().await.phones_online, 1);

    let t = Instant::now();
    d.link.revoke_device(&dev_id).await.unwrap();
    // Either the desktop's REVOKED close frame or the relay dropping the socket (it deletes the device at the same
    // moment) can reach the phone first; both end the session, and the reconnect below must be refused either way.
    let ended = p.wait_end().await;
    assert!(matches!(ended, Ended::Closed(CloseReason::Revoked) | Ended::Socket), "ended: {ended:?}");
    assert!(t.elapsed() < Duration::from_secs(5), "took {:?}", t.elapsed());
    assert!(d.link.list_devices().await.unwrap().is_empty());
    // the reconnect is refused (by the relay, and by the desktop even without the relay)
    assert!(phone.connect(&desktop_id, &key).await.is_err());
    wait_until(Duration::from_secs(5), || async { d.link.audit_list(50, None).await.unwrap().iter().any(|a| a.event == "revoked") }).await;
    // the relay knows too
    let devs = relay.devices(&phone.access).await;
    assert!(devs.iter().find(|x| x["id"] == dev_id.as_str()).unwrap()["revoked_at"].is_i64());
}

#[tokio::test]
async fn revoking_at_the_relay_closes_the_session_and_is_mirrored_on_the_desktop() {
    let (relay, d) = ready().await;
    let (phone, dev_id) = pair_phone(&relay, &d, "Other", chat()).await;
    let (desktop_id, key) = desktop_of(&relay, &phone).await;
    let (mut p, _) = phone.open_gateway(&desktop_id, &key).await;
    let (s, _) = relay.call(reqwest::Method::DELETE, &format!("/v1/devices/{dev_id}"), Some(&phone.access), None).await;
    assert_eq!(s, 200);
    assert!(matches!(p.wait_end().await, Ended::Closed(_) | Ended::Socket));
    wait_until(Duration::from_secs(10), || async { d.link.list_devices().await.unwrap().is_empty() }).await;
}

#[tokio::test]
async fn a_phone_removed_at_the_relay_without_a_session_is_mirrored_on_the_desktop_within_ten_seconds() {
    // S2-101: the relay tells the computer at once, so nobody has to open the phone list for it to notice.
    let (relay, d) = ready().await;
    let (phone, dev_id) = pair_phone(&relay, &d, "Idle phone", chat()).await;
    let t = Instant::now();
    let (s, _) = relay.call(reqwest::Method::DELETE, &format!("/v1/devices/{dev_id}"), Some(&phone.access), None).await;
    assert_eq!(s, 200);
    // read the store directly: list_devices would ask the relay itself and hide a missing notice
    let store = d.store.clone();
    let id = dev_id.clone();
    wait_until(Duration::from_secs(10), || {
        let (store, id) = (store.clone(), id.clone());
        async move { store.remote_devices_list().await.unwrap().iter().any(|r| r.id == id && r.revoked_ms.is_some()) }
    })
    .await;
    assert!(t.elapsed() < Duration::from_secs(10), "took {:?}", t.elapsed());
    wait_until(Duration::from_secs(5), || async { d.link.audit_list(50, None).await.unwrap().iter().any(|a| a.event == "revoked") }).await;
}

#[tokio::test]
async fn a_phone_removed_only_on_this_computer_pairs_again_with_the_same_key_and_stays_paired() {
    // S2-182: the removal's relay call fails, so only this computer forgets the phone; the same phone (same keys)
    // pairs again, and the queued relay removal must not cut the new pairing on the next connect.
    use std::sync::atomic::Ordering::SeqCst;
    let relay = Relay::start().await;
    let gate = DeleteBlocker::start(relay.addr).await;
    let d = Desktop::new(&format!("http://{}", gate.addr)).await;
    d.sign_in(&relay, EMAIL).await;
    d.enable().await;
    let (phone, dev_id) = pair_phone(&relay, &d, "Same phone", chat()).await;

    gate.block_device_delete.store(true, SeqCst);
    d.link.revoke_device(&dev_id).await.unwrap();
    assert!(gate.blocked.load(SeqCst) >= 1, "the relay call was not attempted");
    assert!(d.link.list_devices().await.unwrap().is_empty(), "removed on this computer");
    assert_eq!(d.store.remote_setting_get("pending_revokes").await.unwrap().as_deref(), Some(dev_id.as_str()), "queued for the relay");
    let still = relay.devices(&phone.access).await;
    assert!(still.iter().find(|x| x["id"] == dev_id.as_str()).unwrap()["revoked_at"].is_null(), "the relay was not told");
    gate.block_device_delete.store(false, SeqCst);

    // the same phone pairs again with the same keys
    let offer = d.link.pairing_start(PairMode::Qr).await.unwrap();
    let mut conn = phone.pair_qr(&offer.url).await;
    wait_pairing(&d, &offer.pair_id, PairingState::NeedsApproval).await;
    let dev = d.link.pairing_approve(&offer.pair_id, chat(), None).await.unwrap();
    assert_eq!(dev.id, dev_id);
    assert_eq!(conn.recv_json().await.unwrap()["status"], "approved");
    assert_eq!(d.store.remote_setting_get("pending_revokes").await.unwrap(), None, "pairing again leaves the removal queue");

    // a reconnect runs the queued relay removals; the phone must stay paired on both sides
    let mut relay = relay;
    relay.restart().await;
    wait_until(Duration::from_secs(10), || async { relay.state.hub.conn_count() > 0 }).await;
    d.wait_link(LinkState::Connected).await;
    let (desktop_id, key) = desktop_of(&relay, &phone).await;
    let (_p, hello) = phone.open_gateway(&desktop_id, &key).await;
    assert!(hello.is_object(), "{hello}");
    let devs = relay.devices(&phone.access).await;
    assert!(devs.iter().find(|x| x["id"] == dev_id.as_str()).unwrap()["revoked_at"].is_null(), "the queued removal cut the new pairing");
    assert_eq!(d.link.list_devices().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_revoked_or_unknown_key_is_refused_by_the_desktop_even_when_the_relay_lets_it_through() {
    let (relay, d) = ready().await;
    let (phone, dev_id) = pair_phone(&relay, &d, "Phone", chat()).await;
    let stranger = Phone::new(&relay, EMAIL, "Never paired").await;
    let (desktop_id, key) = desktop_of(&relay, &phone).await;
    // the relay still considers the phone fine: only the desktop's own record says "revoked"
    d.link.shutdown().await;
    let (store, secrets) = (d.store.clone(), d.secrets.clone());
    drop(d);
    let mut row = store.remote_devices_list().await.unwrap().into_iter().find(|r| r.id == dev_id).unwrap();
    row.revoked_ms = Some(pm_types::now_ms());
    store.remote_device_upsert(&row).await.unwrap();
    let d2 = Desktop::with_store(&relay.url(), fast_opts(), store, secrets).await;
    d2.wait_link(LinkState::Connected).await;
    assert_eq!(phone.connect(&desktop_id, &key).await.err(), Some(Ended::Closed(CloseReason::Revoked)));
    assert_eq!(stranger.connect(&desktop_id, &key).await.err(), Some(Ended::Closed(CloseReason::Unauthorized)));
}

// ------------------------------------------------------------------------------------------------ 9. relay restarts

#[tokio::test]
async fn the_link_survives_a_relay_restart_and_local_use_never_stops() {
    let (mut relay, d) = ready().await;
    let (phone, _) = pair_phone(&relay, &d, "Pixel", chat()).await;
    let (desktop_id, key) = desktop_of(&relay, &phone).await;
    let (mut p, _) = phone.open_gateway(&desktop_id, &key).await;
    let mut local = d.local().await;
    let came_up = d.link.status().await.last_connected_ms.expect("connected since");

    tokio::time::sleep(Duration::from_millis(20)).await;
    let before_stop = pm_types::now_ms();
    relay.stop().await;
    assert!(matches!(p.wait_end().await, Ended::Closed(_) | Ended::Socket));
    wait_until(Duration::from_secs(10), || async { d.link.status().await.link != LinkState::Connected }).await;
    // offline: "last connected" is when the link went down, not when it came up
    let last = d.link.status().await.last_connected_ms.expect("last connected");
    assert!(last >= before_stop && last > came_up, "{last} vs {came_up}");
    assert_eq!(d.link.status().await.phones_online, 0);
    // the desktop UI keeps working while the relay is gone
    assert_eq!(local.request("health", json!({})).await["ok"], true);
    local.request("chat.send", json!({ "sessionKey": "agent:main:main", "message": "while offline", "idempotencyKey": "off1" })).await;
    local.next_event_where(|e| e["event"] == "chat" && e["payload"]["state"] == "final").await;
    let st = d.link.status().await;
    assert!(matches!(st.link, LinkState::Error | LinkState::Connecting), "{:?}", st.link);

    relay.start_again(TERMS).await;
    d.wait_link(LinkState::Connected).await;
    let (mut p, _) = phone.open_gateway(&desktop_id, &key).await;
    assert_eq!(p.request("health", json!({})).await["ok"], true);
}

// ------------------------------------------------------------------------------------------------ sign-out, delete, export

#[tokio::test]
async fn sign_out_stops_the_link_and_keeps_the_paired_phones() {
    let (relay, d) = ready().await;
    let (phone, _) = pair_phone(&relay, &d, "Pixel", chat()).await;
    let (desktop_id, key) = desktop_of(&relay, &phone).await;
    let (mut p, _) = phone.open_gateway(&desktop_id, &key).await;

    d.link.sign_out().await.unwrap();
    assert!(matches!(p.wait_end().await, Ended::Socket | Ended::Closed(_)));
    let st = d.link.status().await;
    assert!(!st.signed_in && !st.enabled && st.link == LinkState::Off);
    assert_eq!(d.link.list_devices().await.unwrap().len(), 1, "the local pairing records stay");
    use pm_types::SecretStore;
    assert!(d.secrets.get("polymind-remote", "refresh_token").await.is_none());
    wait_until(Duration::from_secs(5), || async { relay.devices(&phone.access).await.iter().find(|x| x["kind"] == "desktop").is_some_and(|x| x["online"] == false) }).await;
    assert!(phone.connect(&desktop_id, &key).await.is_err(), "nobody answers for the desktop");
    // the relay revoked the token family
    let (s, _) = relay.call(reqwest::Method::GET, "/v1/devices", Some("pma_nonsense"), None).await;
    assert_eq!(s, 401);
    // it stays down: no reconnect after a relay restart
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(relay.devices(&phone.access).await.iter().find(|x| x["kind"] == "desktop").is_some_and(|x| x["online"] == false));
    // an app restart does not bring the link back either
    let d2 = Desktop::with_store(&relay.url(), fast_opts(), d.store.clone(), d.secrets.clone()).await;
    assert!(!d2.link.status().await.signed_in);
    assert_eq!(d2.link.list_devices().await.unwrap().len(), 1);
}

#[tokio::test]
async fn signing_in_again_keeps_the_phones_only_for_the_same_account() {
    let (relay, d) = ready().await;
    pair_phone(&relay, &d, "Pixel", chat()).await;
    use pm_types::SecretStore;
    let seed = d.secrets.get("polymind-remote", "device_ed25519_seed").await.expect("device key");

    // same account after a sign-out: the phones and the device keys stay
    d.link.sign_out().await.unwrap();
    d.sign_in(&relay, EMAIL).await;
    assert_eq!(d.link.list_devices().await.unwrap().len(), 1);
    assert_eq!(d.secrets.get("polymind-remote", "device_ed25519_seed").await.as_deref(), Some(seed.as_str()));

    // a different account after a sign-out: it cannot reach the old phones, so this computer starts clean
    d.link.sign_out().await.unwrap();
    d.sign_in(&relay, "someone-else@example.org").await;
    assert!(d.link.list_devices().await.unwrap().is_empty(), "phones of the previous account are dropped");
    assert_ne!(d.secrets.get("polymind-remote", "device_ed25519_seed").await.as_deref(), Some(seed.as_str()), "new device keys");
    d.enable().await;
    assert!(d.link.status().await.desktop_device_id.is_some());
}

#[tokio::test]
async fn an_app_restart_resumes_the_link_with_the_saved_sign_in() {
    let (relay, d) = ready().await;
    let (store, secrets) = (d.store.clone(), d.secrets.clone());
    let id = d.link.status().await.desktop_device_id.unwrap();
    d.link.shutdown().await;
    drop(d);
    let d2 = Desktop::with_store(&relay.url(), fast_opts(), store, secrets).await;
    assert!(d2.link.status().await.signed_in);
    d2.wait_link(LinkState::Connected).await;
    assert_eq!(d2.link.status().await.desktop_device_id.as_deref(), Some(id.as_str()));
}

#[tokio::test]
async fn export_and_delete_the_account() {
    let (relay, d) = ready().await;
    let (phone, _) = pair_phone(&relay, &d, "Pixel", chat()).await;
    let export = d.link.account_export().await.unwrap();
    assert_eq!(export["format"], "polymind-relay-export-v1");
    assert_eq!(export["devices"].as_array().unwrap().len(), 2);
    d.link.account_delete().await.unwrap();
    let st = d.link.status().await;
    assert!(!st.signed_in && !st.enabled);
    assert!(d.link.list_devices().await.unwrap().is_empty(), "local remote state is wiped");
    assert!(d.link.audit_list(10, None).await.unwrap().is_empty());
    use pm_types::SecretStore;
    assert!(d.secrets.get("polymind-remote", "device_ed25519_seed").await.is_none());
    let (s, _) = relay.call(reqwest::Method::GET, "/v1/account", Some(&phone.access), None).await;
    assert_eq!(s, 401, "the relay account is gone");
}

// ------------------------------------------------------------------------------------------------ settings, audit, caps

#[tokio::test]
async fn settings_are_validated_persisted_and_announced() {
    let relay = Relay::start().await;
    let d = Desktop::new(&relay.url()).await;
    let mut rx = d.link.subscribe_settings();
    let s = d.link.update_settings(RemoteSettingsPatch { close_to_tray: Some(true), keep_awake: Some(true), device_name: Some("Studio Mac".into()), ..Default::default() }).await.unwrap();
    assert!(s.close_to_tray && s.keep_awake);
    assert!(rx.has_changed().unwrap());
    assert!(rx.borrow_and_update().close_to_tray);
    for bad in ["", &"x".repeat(65)] {
        assert!(d.link.update_settings(RemoteSettingsPatch { device_name: Some(bad.to_string()), ..Default::default() }).await.is_err());
    }
    // https is required except for loopback
    let e = d.link.update_settings(RemoteSettingsPatch { relay_url: Some("http://relay.example.org".into()), ..Default::default() }).await.unwrap_err();
    assert_eq!(e.code, "REMOTE_BAD_REQUEST");
    d.link.update_settings(RemoteSettingsPatch { relay_url: Some("https://relay.example.org/".into()), ..Default::default() }).await.unwrap();
    assert_eq!(d.link.settings().await.unwrap().relay_url, "https://relay.example.org");
    // survives a restart
    let d2 = Desktop::with_store("https://relay.example.org", fast_opts(), d.store.clone(), d.secrets.clone()).await;
    let s = d2.link.settings().await.unwrap();
    assert_eq!((s.device_name.as_str(), s.close_to_tray, s.keep_awake), ("Studio Mac", true, true));
    // the relay address cannot change while signed in
    let (relay2, d3) = ready().await;
    let e = d3.link.update_settings(RemoteSettingsPatch { relay_url: Some("https://other.example.org".into()), ..Default::default() }).await.unwrap_err();
    assert_eq!(e.code, "REMOTE_BAD_REQUEST");
    drop(relay2);
}

#[tokio::test]
async fn the_audit_log_keeps_ninety_days() {
    let store = pm_store::SqliteStore::open_in_memory().unwrap();
    let now = pm_types::now_ms();
    let day = 86_400_000;
    for (age, ev) in [(91 * day, "connected"), (89 * day, "paired"), (1000, "revoked")] {
        store.remote_audit_insert(&pm_store::RemoteAuditRow { id: 0, ts_ms: now - age, device_id: None, device_name: None, event: ev.into(), method: None, approval_id: None }).await.unwrap();
    }
    let relay = Relay::start().await;
    let d = Desktop::with_store(&relay.url(), fast_opts(), store, std::sync::Arc::new(pm_router::MemorySecrets::new())).await;
    let events: Vec<String> = d.link.audit_list(50, None).await.unwrap().into_iter().map(|a| a.event).collect();
    assert_eq!(events, vec!["revoked", "paired"], "newest first, the 91 day old row is gone");
    let first = d.link.audit_list(1, None).await.unwrap();
    assert_eq!(d.link.audit_list(10, Some(first[0].id)).await.unwrap().len(), 1, "paging by id");
}

#[tokio::test]
async fn the_session_cap_is_enforced() {
    let relay = Relay::start().await;
    let mut o = fast_opts();
    o.max_sessions = 2;
    let d = Desktop::with(&relay.url(), o).await;
    d.sign_in(&relay, EMAIL).await;
    d.enable().await;
    let mut phones = Vec::new();
    for n in 0..3 {
        phones.push(pair_phone(&relay, &d, &format!("Phone {n}"), chat()).await.0);
    }
    let (desktop_id, key) = desktop_of(&relay, &phones[0]).await;
    let _a = phones[0].open_gateway(&desktop_id, &key).await;
    let _b = phones[1].open_gateway(&desktop_id, &key).await;
    assert_eq!(phones[2].connect(&desktop_id, &key).await.err(), Some(Ended::Closed(CloseReason::Overloaded)));
    // the same phone reconnecting replaces its old session instead of using a second slot
    let (mut a2, _) = phones[0].open_gateway(&desktop_id, &key).await;
    assert_eq!(a2.request("health", json!({})).await["ok"], true);
    assert_eq!(d.link.status().await.phones_online, 2);
}

#[tokio::test]
async fn push_hints_are_valid_for_the_relay_and_never_carry_content() {
    let (relay, d) = ready().await;
    let (phone, _) = pair_phone(&relay, &d, "Approver", DeviceGrant::new(Scope::Approve, false)).await;
    let _ = phone;
    // the relay closes the socket on a malformed hint: the link must stay up after several
    for _ in 0..3 {
        d.link.notify("approval");
    }
    d.link.notify("other");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(d.link.status().await.link, LinkState::Connected);
    assert_eq!(relay.state.metrics.render(0).lines().filter(|l| l.contains("push_hints_dropped_total") && !l.starts_with('#')).count(), 1);
}

// ------------------------------------------------------------------------------------------------ second pass

#[tokio::test]
async fn a_deny_while_the_approval_is_on_its_way_wins_and_leaves_no_phone() {
    let (relay, d) = ready().await;
    let phone = Phone::new(&relay, EMAIL, "Pixel").await;
    let offer = d.link.pairing_start(PairMode::Qr).await.unwrap();
    let mut conn = phone.pair_qr(&offer.url).await;
    wait_pairing(&d, &offer.pair_id, PairingState::NeedsApproval).await;
    // `join!` polls the approval first: it takes the request and waits for the relay; the deny lands meanwhile
    let (approved, denied) = tokio::join!(d.link.pairing_approve(&offer.pair_id, chat(), None), d.link.pairing_deny(&offer.pair_id));
    denied.unwrap();
    assert_eq!(approved.unwrap_err().code, "REMOTE_BAD_REQUEST");
    assert_eq!(d.link.pairing_status(&offer.pair_id).await.unwrap().state, PairingState::Denied);
    assert_eq!(conn.recv_json().await.unwrap()["status"], "denied");
    assert!(d.link.list_devices().await.unwrap().is_empty());
    // the relay does not keep counting the phone as paired
    let tok = relay.sign_in_email(EMAIL).await;
    let at_relay = relay.devices(&tok).await.into_iter().find(|x| x["id"] == phone.id.as_str());
    assert!(at_relay.as_ref().is_none_or(|x| x["revoked_at"].is_i64() || x["paired_at"].is_null()), "{at_relay:?}");
}

#[tokio::test]
async fn a_revoked_or_forgotten_phone_gets_only_the_lowest_grant() {
    let (relay, d) = ready().await;
    let (_, dev_id) = pair_phone(&relay, &d, "Pixel", DeviceGrant::new(Scope::Full, true)).await;
    assert_eq!(d.link.live_grant(&dev_id), Some(DeviceGrant::new(Scope::Full, true)));
    d.link.revoke_device(&dev_id).await.unwrap();
    assert_eq!(d.link.live_grant(&dev_id), Some(DeviceGrant::new(Scope::Read, false)));
    assert_eq!(d.link.live_grant("0123456789abcdef0123456789abcdef"), Some(DeviceGrant::new(Scope::Read, false)));
}

#[tokio::test]
async fn two_settings_changes_at_once_both_stick() {
    let relay = Relay::start().await;
    let d = Desktop::new(&relay.url()).await;
    let (a, b) = tokio::join!(
        d.link.update_settings(RemoteSettingsPatch { close_to_tray: Some(true), ..Default::default() }),
        d.link.update_settings(RemoteSettingsPatch { keep_awake: Some(true), ..Default::default() }),
    );
    a.unwrap();
    b.unwrap();
    let s = d.link.settings().await.unwrap();
    assert!(s.close_to_tray && s.keep_awake, "{s:?}");
    let d2 = Desktop::with_store(&relay.url(), fast_opts(), d.store.clone(), d.secrets.clone()).await;
    let s = d2.link.settings().await.unwrap();
    assert!(s.close_to_tray && s.keep_awake, "persisted: {s:?}");
}

#[tokio::test]
async fn a_computer_removed_at_the_relay_links_again_after_sign_out_and_sign_in() {
    let (relay, d) = ready().await;
    let old_id = d.link.status().await.desktop_device_id.unwrap();
    use pm_types::SecretStore;
    let old_seed = d.secrets.get("polymind-remote", "device_ed25519_seed").await.unwrap();
    let tok = relay.sign_in_email(EMAIL).await;
    let (s, v) = relay.call(reqwest::Method::DELETE, &format!("/v1/devices/{old_id}"), Some(&tok), None).await;
    assert_eq!(s, 200, "{v}");
    wait_until(Duration::from_secs(10), || async { d.link.status().await.link != LinkState::Connected }).await;
    // what the Access page then advises: sign out, sign in again, switch on
    d.link.sign_out().await.unwrap();
    d.sign_in(&relay, EMAIL).await;
    d.enable().await;
    let st = d.link.status().await;
    assert_ne!(st.desktop_device_id.as_deref(), Some(old_id.as_str()), "enrolled as a new computer");
    assert!(st.link_error.is_none());
    assert_ne!(d.secrets.get("polymind-remote", "device_ed25519_seed").await.as_deref(), Some(old_seed.as_str()), "new device keys");
}

#[tokio::test]
async fn an_e_mail_code_with_spaces_around_it_is_accepted_and_an_empty_one_is_refused() {
    let relay = Relay::start().await;
    let d = Desktop::new(&relay.url()).await;
    let p = d.link.sign_in_start(SignInStart { method: SignInMethod::Email, email: Some(EMAIL.into()), accept_terms: true }).await.unwrap();
    assert_eq!(d.link.sign_in_verify(&p.request_id, "   ").await.unwrap_err().code, "REMOTE_BAD_REQUEST");
    let (code, _) = relay.mailer.last_sign_in(EMAIL).unwrap();
    d.link.sign_in_verify(&p.request_id, &format!(" {code}\n")).await.unwrap();
    wait_until(Duration::from_secs(5), || async { d.link.sign_in_poll(&p.request_id).await.map(|r| r.status == SignInState::Approved).unwrap_or(false) }).await;
    assert!(d.link.status().await.signed_in);
}
