mod common;

use std::time::{Duration, Instant};

use common::*;
use futures::{SinkExt, StreamExt};
use pm_relay::util::rand_bytes;
use pm_remote_proto::{CloseReason, Frame, FrameType, Sid};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::Message;

async fn open_session(desk: &mut Ws, phone: &mut Ws, s: &Setup) -> Sid {
    let sid = Sid(rand_bytes::<16>());
    let noise1 = b"noise-message-1".to_vec();
    send_frame(phone, Frame::new(FrameType::Open, sid, open_payload(0, s.desktop.id_bytes(), &noise1))).await;
    let f = recv_frame(desk).await.expect("desktop gets OPEN");
    assert_eq!(f.ty, FrameType::Open);
    assert_eq!(f.sid, sid);
    assert_eq!(&f.payload[17..], &noise1[..], "the relay forwards the Noise bytes untouched");
    send_frame(desk, Frame::new(FrameType::Accept, sid, b"noise-message-2".to_vec())).await;
    let f = recv_frame(phone).await.expect("phone gets ACCEPT");
    assert_eq!((f.ty, f.sid, &f.payload[..]), (FrameType::Accept, sid, &b"noise-message-2"[..]));
    sid
}

/// WebSocket close code, skipping any frames still queued before it.
async fn close_code(ws: &mut Ws) -> u16 {
    loop {
        match recv_frame(ws).await {
            Ok(_) => continue,
            Err(c) => return c.expect("a close frame with a status").0,
        }
    }
}

fn expect_close(f: Result<Frame, Option<(u16, String)>>, reason: CloseReason) {
    let f = f.expect("a CLOSE frame");
    assert_eq!(f.ty, FrameType::Close, "{f:?}");
    assert_eq!(f.close_reason().unwrap(), reason);
}

fn fast(c: &mut pm_relay::Config) {
    c.ws.session_rate_per_sec = 1_000_000.0;
    c.ws.session_burst = 1_000_000.0;
    c.ws.conn_rate_per_sec = 1_000_000.0;
    c.ws.conn_burst = 1_000_000.0;
}

#[tokio::test]
async fn login_checks_signature_role_revocation_and_terms() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "w1@example.org").await;
    // good
    let _d = ws_login(&h, &s.desktop).await.unwrap();
    // wrong key
    let impostor = TestDevice { id: s.phone.id.clone(), key: ed25519_dalek::SigningKey::from_bytes(&[3u8; 32]), kind: "phone" };
    assert_eq!(ws_login(&h, &impostor).await.err().flatten().unwrap().0, 4001);
    // phone key on the desktop endpoint
    let mut ws = ws_raw(&h, "desktop").await;
    let hello = recv_frame(&mut ws).await.unwrap();
    send_frame(&mut ws, Frame::new(FrameType::Auth, Sid::ZERO, sign_auth(&s.phone, &hello.payload))).await;
    assert_eq!(close_code(&mut ws).await, 4001);
    // unknown device
    let ghost = TestDevice { id: "ab".repeat(16), key: ed25519_dalek::SigningKey::from_bytes(&[4u8; 32]), kind: "phone" };
    assert_eq!(ws_login(&h, &ghost).await.err().flatten().unwrap().0, 4001);
    // garbage instead of AUTH
    let mut ws = ws_raw(&h, "phone").await;
    let _ = recv_frame(&mut ws).await.unwrap();
    send_frame(&mut ws, Frame::new(FrameType::Ping, Sid::ZERO, vec![])).await;
    assert_eq!(close_code(&mut ws).await, 4000);

    // revoked: only the key holder is told so
    h.delete(&format!("/v1/devices/{}", s.phone.id), Some(&s.session.access)).await;
    let (code, reason) = ws_login(&h, &s.phone).await.err().flatten().unwrap();
    assert_eq!((code, reason.as_str()), (4004, "DEVICE_REVOKED"));

    // terms not accepted: no relay use
    let h2 = Harness::start().await;
    let s2 = setup_pair(&h2, "w2@example.org").await;
    h2.state.db.call(|c| Ok(c.execute("UPDATE accounts SET terms_version = 'older'", [])?)).await.unwrap();
    let (code, reason) = ws_login(&h2, &s2.desktop).await.err().flatten().unwrap();
    assert_eq!((code, reason.as_str()), (4003, "TERMS_REQUIRED"));
}

#[tokio::test]
async fn bad_origin_is_refused_and_missing_role_is_a_400() {
    let h = Harness::start().await;
    let mut req = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(format!("ws://{}/v1/ws?role=phone", h.addr)).unwrap();
    req.headers_mut().insert("Origin", "https://evil.example".parse().unwrap());
    assert!(tokio_tungstenite::connect_async(req).await.is_err());
    let mut req = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(format!("ws://{}/v1/ws?role=phone", h.addr)).unwrap();
    req.headers_mut().insert("Origin", "https://polymind-app.agotasoft.com".parse().unwrap());
    assert!(tokio_tungstenite::connect_async(req).await.is_ok());
    assert!(tokio_tungstenite::connect_async(format!("ws://{}/v1/ws", h.addr)).await.is_err());
    assert!(tokio_tungstenite::connect_async(format!("ws://{}/v1/ws?role=admin", h.addr)).await.is_err());
}

#[tokio::test]
async fn ten_megabytes_of_opaque_bytes_through_the_router() {
    let h = Harness::start_cfg(fast).await;
    let s = setup_pair(&h, "big@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let sid = open_session(&mut desk, &mut phone, &s).await;

    const TOTAL: usize = 10 * 1024 * 1024;
    const CHUNK: usize = 60_000;
    // the per-session queue is 1 MiB, so a burst stays under it (a real client windows its sends)
    const BACK: usize = 15 * CHUNK;
    // pseudo-random "ciphertext": the relay must not care what it is
    let mut payload = vec![0u8; TOTAL];
    let mut x = 0x9e3779b97f4a7c15u64;
    for b in payload.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = x as u8;
    }
    let want = Sha256::digest(&payload);
    let frames = TOTAL.div_ceil(CHUNK);

    let (mut p_tx, mut p_rx) = phone.split();
    let (mut d_tx, mut d_rx) = desk.split();

    // desktop: receive everything, ack every 8 frames (a simple window, like a real client must), then send 1 MiB back
    let desktop = tokio::spawn(async move {
        let mut hasher = Sha256::new();
        let mut got = 0usize;
        let mut n = 0usize;
        while got < TOTAL {
            let Some(Ok(Message::Binary(b))) = d_rx.next().await else { panic!("desktop socket ended at {got}") };
            let f = Frame::decode(&b).unwrap();
            assert_eq!((f.ty, f.sid), (FrameType::Data, sid));
            hasher.update(&f.payload);
            got += f.payload.len();
            n += 1;
            if n % 8 == 0 {
                d_tx.send(Message::Binary(Frame::new(FrameType::Data, sid, vec![0xAC]).encode().unwrap().into())).await.unwrap();
            }
        }
        let back: Vec<u8> = (0..BACK).map(|i| (i % 251) as u8).collect();
        for c in back.chunks(CHUNK) {
            d_tx.send(Message::Binary(Frame::new(FrameType::Data, sid, c.to_vec()).encode().unwrap().into())).await.unwrap();
        }
        (hasher.finalize(), back)
    });

    let window = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
    let w2 = window.clone();
    let phone_reader = tokio::spawn(async move {
        let mut back = Vec::new();
        while back.len() < BACK {
            let Some(Ok(Message::Binary(b))) = p_rx.next().await else { panic!("phone socket ended") };
            let f = Frame::decode(&b).unwrap();
            assert_eq!(f.ty, FrameType::Data, "phone got {:?} {:?}", f.ty, f.payload.first());
            if f.payload == [0xAC] {
                w2.add_permits(8);
            } else {
                back.extend_from_slice(&f.payload);
            }
        }
        back
    });
    for chunk in payload.chunks(CHUNK).take(frames) {
        window.acquire().await.unwrap().forget();
        p_tx.send(Message::Binary(Frame::new(FrameType::Data, sid, chunk.to_vec()).encode().unwrap().into())).await.unwrap();
    }
    let (got_hash, back) = desktop.await.unwrap();
    assert_eq!(got_hash.as_slice(), want.as_slice(), "10 MiB arrived intact");
    let phone_back = phone_reader.await.unwrap();
    assert_eq!(phone_back, back, "and the way back too");
    assert!(h.state.metrics.bytes_routed_total.load(std::sync::atomic::Ordering::Relaxed) >= (TOTAL + BACK) as u64);
}

#[tokio::test]
async fn revoking_a_phone_closes_its_live_session_within_five_seconds() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "rv@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let _sid = open_session(&mut desk, &mut phone, &s).await;
    let (_, list) = h.get("/v1/devices", Some(&s.session.access)).await;
    assert!(list["devices"].as_array().unwrap().iter().all(|d| d["online"] == true));

    let t0 = Instant::now();
    let (st, _) = h.delete(&format!("/v1/devices/{}", s.phone.id), Some(&s.session.access)).await;
    assert_eq!(st, 200);
    // phone: WebSocket close 4004; desktop: CLOSE(REVOKED) for the session
    let r = recv_frame(&mut phone).await;
    assert_eq!(r.err().flatten().unwrap().0, 4004);
    expect_close(recv_frame(&mut desk).await, CloseReason::Revoked);
    assert!(t0.elapsed() < Duration::from_secs(5), "took {:?}", t0.elapsed());
    // reconnect refused, and OPEN can no longer happen
    assert_eq!(ws_login(&h, &s.phone).await.err().flatten().unwrap().0, 4004);
    assert_eq!(h.state.hub.session_count(), 0);

    // a revoked desktop drops from the router too
    h.delete(&format!("/v1/devices/{}", s.desktop.id), Some(&s.session.access)).await;
    assert_eq!(close_code(&mut desk).await, 4004);
}

#[tokio::test]
async fn pairing_offer_is_single_use_over_the_router() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "pair@example.org").await;
    let phone2 = TestDevice::enroll(&h, &s.session.access, "phone", "Second").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let mut phone_b = ws_login(&h, &phone2).await.unwrap();

    let (_, v) = h.post("/v1/offers", Some(&s.session.access), json!({"desktop_device_id": s.desktop.id, "psk_hash": pm_relay::util::b64(&[7u8; 32])})).await;
    let pair = pair_id_bytes(v["pair_id"].as_str().unwrap());

    let sid = Sid(rand_bytes::<16>());
    send_frame(&mut phone, Frame::new(FrameType::Open, sid, open_payload(1, pair, b"xxpsk3-msg1"))).await;
    let f = recv_frame(&mut desk).await.unwrap();
    assert_eq!((f.ty, f.payload[0]), (FrameType::Open, 1));
    send_frame(&mut desk, Frame::new(FrameType::Accept, sid, b"msg2".to_vec())).await;
    assert_eq!(recv_frame(&mut phone).await.unwrap().ty, FrameType::Accept);

    // the offer is spent: a second phone gets nothing and the desktop sees nothing
    let sid2 = Sid(rand_bytes::<16>());
    send_frame(&mut phone_b, Frame::new(FrameType::Open, sid2, open_payload(1, pair, b"again"))).await;
    expect_close(recv_frame(&mut phone_b).await, CloseReason::NotFound);
    let (st, _) = h.post("/v1/offers/lookup", Some(&s.session.access), json!({"pair_id": v["pair_id"]})).await;
    assert_eq!(st, 404);
    assert!(tokio::time::timeout(Duration::from_millis(200), desk.next()).await.is_err(), "desktop must not get a second OPEN");
}

#[tokio::test]
async fn offer_expires_and_dies_after_five_failed_opens() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "fo@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let psk = pm_relay::util::b64(&[7u8; 32]);

    // desktop refuses 5 times (wrong psk, say) -> offer destroyed
    let (_, v) = h.post("/v1/offers", Some(&s.session.access), json!({"desktop_device_id": s.desktop.id, "psk_hash": psk})).await;
    let pair = pair_id_bytes(v["pair_id"].as_str().unwrap());
    for i in 0..5 {
        let sid = Sid(rand_bytes::<16>());
        send_frame(&mut phone, Frame::new(FrameType::Open, sid, open_payload(1, pair, b"m1"))).await;
        let f = recv_frame(&mut desk).await.unwrap_or_else(|_| panic!("OPEN {i} must reach the desktop"));
        assert_eq!(f.ty, FrameType::Open);
        send_frame(&mut desk, Frame::close(sid, CloseReason::Unauthorized)).await;
        expect_close(recv_frame(&mut phone).await, CloseReason::Unauthorized);
    }
    let sid = Sid(rand_bytes::<16>());
    send_frame(&mut phone, Frame::new(FrameType::Open, sid, open_payload(1, pair, b"m1"))).await;
    expect_close(recv_frame(&mut phone).await, CloseReason::NotFound);
    assert!(tokio::time::timeout(Duration::from_millis(200), desk.next()).await.is_err(), "destroyed offer: the desktop is not bothered");

    // expiry
    let (_, v) = h.post("/v1/offers", Some(&s.session.access), json!({"desktop_device_id": s.desktop.id, "psk_hash": psk})).await;
    let pair = pair_id_bytes(v["pair_id"].as_str().unwrap());
    h.state.clock.advance(301);
    let sid = Sid(rand_bytes::<16>());
    send_frame(&mut phone, Frame::new(FrameType::Open, sid, open_payload(1, pair, b"m1"))).await;
    expect_close(recv_frame(&mut phone).await, CloseReason::NotFound);
}

#[tokio::test]
async fn other_accounts_cannot_open_and_their_attempts_burn_the_offer() {
    let h = Harness::start().await;
    let a = setup_pair(&h, "acc-a@example.org").await;
    let b = setup_pair(&h, "acc-b@example.org").await;
    let mut desk_a = ws_login(&h, &a.desktop).await.unwrap();
    let mut phone_a = ws_login(&h, &a.phone).await.unwrap();
    let mut phone_b = ws_login(&h, &b.phone).await.unwrap();

    // reconnect-style OPEN towards a desktop of another account
    let sid = Sid(rand_bytes::<16>());
    send_frame(&mut phone_b, Frame::new(FrameType::Open, sid, open_payload(0, a.desktop.id_bytes(), b"m1"))).await;
    expect_close(recv_frame(&mut phone_b).await, CloseReason::NotFound);
    assert!(tokio::time::timeout(Duration::from_millis(150), desk_a.next()).await.is_err());

    // pairing OPEN with an offer of another account, five times
    let (_, v) = h.post("/v1/offers", Some(&a.session.access), json!({"desktop_device_id": a.desktop.id, "psk_hash": pm_relay::util::b64(&[7u8; 32])})).await;
    let pair = pair_id_bytes(v["pair_id"].as_str().unwrap());
    for _ in 0..5 {
        let sid = Sid(rand_bytes::<16>());
        send_frame(&mut phone_b, Frame::new(FrameType::Open, sid, open_payload(1, pair, b"m1"))).await;
        expect_close(recv_frame(&mut phone_b).await, CloseReason::NotFound);
    }
    assert!(tokio::time::timeout(Duration::from_millis(150), desk_a.next()).await.is_err(), "the desktop never saw a cross-account OPEN");
    // the real owner now finds the offer destroyed
    let sid = Sid(rand_bytes::<16>());
    send_frame(&mut phone_a, Frame::new(FrameType::Open, sid, open_payload(1, pair, b"m1"))).await;
    expect_close(recv_frame(&mut phone_a).await, CloseReason::NotFound);
}

#[tokio::test]
async fn protocol_violations_are_contained() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "pv@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();

    // DATA for a sid nobody opened
    let ghost = Sid(rand_bytes::<16>());
    send_frame(&mut phone, Frame::new(FrameType::Data, ghost, b"x".to_vec())).await;
    expect_close(recv_frame(&mut phone).await, CloseReason::NotFound);

    // DATA before ACCEPT kills the session on both sides
    let sid = Sid(rand_bytes::<16>());
    send_frame(&mut phone, Frame::new(FrameType::Open, sid, open_payload(0, s.desktop.id_bytes(), b"m1"))).await;
    assert_eq!(recv_frame(&mut desk).await.unwrap().ty, FrameType::Open);
    send_frame(&mut phone, Frame::new(FrameType::Data, sid, b"too early".to_vec())).await;
    expect_close(recv_frame(&mut phone).await, CloseReason::Protocol);
    expect_close(recv_frame(&mut desk).await, CloseReason::Protocol);

    // the same sid may not be reused while open; a stranger cannot inject into it
    let sid = open_session(&mut desk, &mut phone, &s).await;
    let phone2 = TestDevice::enroll(&h, &s.session.access, "phone", "P2").await;
    let mut p2 = ws_login(&h, &phone2).await.unwrap();
    send_frame(&mut p2, Frame::new(FrameType::Open, sid, open_payload(0, s.desktop.id_bytes(), b"m1"))).await;
    expect_close(recv_frame(&mut p2).await, CloseReason::Protocol);
    send_frame(&mut p2, Frame::new(FrameType::Data, sid, b"inject".to_vec())).await;
    expect_close(recv_frame(&mut p2).await, CloseReason::NotFound);
    assert!(tokio::time::timeout(Duration::from_millis(150), desk.next()).await.is_err(), "nothing leaked into the session");

    // bad frames close the socket: text, unknown type, wrong role frames
    phone.send(Message::Text("hi".into())).await.unwrap();
    assert_eq!(close_code(&mut phone).await, 4000);
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let mut raw = Frame::new(FrameType::Data, sid, b"x".to_vec()).encode().unwrap();
    raw[1] = 0x77;
    phone.send(Message::Binary(raw.into())).await.unwrap();
    assert_eq!(close_code(&mut phone).await, 4000);
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    send_frame(&mut phone, Frame::new(FrameType::Accept, sid, b"x".to_vec())).await;
    assert_eq!(close_code(&mut phone).await, 4000);
    send_frame(&mut desk, Frame::new(FrameType::Open, sid, open_payload(0, s.desktop.id_bytes(), b"m1"))).await;
    assert_eq!(close_code(&mut desk).await, 4000);
}

#[tokio::test]
async fn frame_over_64_kib_closes_the_socket() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "huge@example.org").await;
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    phone.send(Message::Binary(vec![1u8; 65_537].into())).await.unwrap();
    assert!(recv_frame(&mut phone).await.is_err());
}

#[tokio::test]
async fn session_rate_limit_closes_the_session() {
    let h = Harness::start_cfg(|c| {
        c.ws.session_rate_per_sec = 1.0;
        c.ws.session_burst = 3.0;
    })
    .await;
    let s = setup_pair(&h, "rate@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let sid = open_session(&mut desk, &mut phone, &s).await;
    for _ in 0..10 {
        send_frame(&mut phone, Frame::new(FrameType::Data, sid, vec![1u8; 100])).await;
    }
    let mut got_close = false;
    for _ in 0..12 {
        match recv_frame(&mut desk).await {
            Ok(f) if f.ty == FrameType::Close => {
                assert_eq!(f.close_reason().unwrap(), CloseReason::RateLimited);
                got_close = true;
                break;
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    assert!(got_close);
}

#[tokio::test]
async fn slow_reader_overflows_the_one_mebibyte_queue_and_the_session_is_closed() {
    let h = Harness::start_cfg(fast).await;
    let s = setup_pair(&h, "q@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let sid = open_session(&mut desk, &mut phone, &s).await;
    // the desktop never reads; the phone keeps sending until the relay gives up on the session
    let chunk = vec![7u8; 60_000];
    let mut closed = false;
    let (mut p_tx, mut p_rx) = phone.split();
    let reader = tokio::spawn(async move {
        while let Some(m) = p_rx.next().await {
            if let Ok(Message::Binary(b)) = m {
                if let Ok(f) = Frame::decode(&b) {
                    if f.ty == FrameType::Close {
                        return Some(f.close_reason().unwrap());
                    }
                }
            }
        }
        None
    });
    for _ in 0..2000 {
        if p_tx.send(Message::Binary(Frame::new(FrameType::Data, sid, chunk.clone()).encode().unwrap().into())).await.is_err() {
            break;
        }
        if reader.is_finished() {
            closed = true;
            break;
        }
    }
    let reason = tokio::time::timeout(Duration::from_secs(10), reader).await.expect("closed in time").unwrap();
    assert_eq!(reason, Some(CloseReason::Overloaded), "closed={closed}");
    drop(desk);
}

#[tokio::test]
async fn timeouts_unpaired_sockets_pong_and_idle_sessions() {
    // unauthenticated socket
    let h = Harness::start_cfg(|c| c.ws.unpaired_timeout = Duration::from_millis(300)).await;
    let mut ws = ws_raw(&h, "phone").await;
    let _hello = recv_frame(&mut ws).await.unwrap();
    let t0 = Instant::now();
    let r = recv_frame(&mut ws).await;
    assert_eq!(r.err().flatten().unwrap().0, 4002);
    assert!(t0.elapsed() < Duration::from_secs(3));
    // an authenticated phone without a session is "unpaired" too
    let s = setup_pair(&h, "to@example.org").await;
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let r = tokio::time::timeout(Duration::from_secs(5), recv_frame(&mut phone)).await.expect("closed");
    assert_eq!(r.err().flatten().unwrap().0, 4002);
    // the desktop is exempt
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(900), desk.next()).await.is_err());

    // PING / PONG
    let h = Harness::start_cfg(|c| {
        c.ws.ping_interval = Duration::from_millis(150);
        c.ws.pong_deadline = Duration::from_millis(150);
    })
    .await;
    let s = setup_pair(&h, "pp@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    // answers: stays connected over many intervals
    for _ in 0..4 {
        let f = recv_frame(&mut desk).await.unwrap();
        assert_eq!(f.ty, FrameType::Ping);
        send_frame(&mut desk, Frame::new(FrameType::Pong, Sid::ZERO, f.payload)).await;
    }
    // silent: PING arrives, then the socket is closed after the deadline
    let f = recv_frame(&mut desk).await.unwrap();
    assert_eq!(f.ty, FrameType::Ping);
    let t0 = Instant::now();
    loop {
        match recv_frame(&mut desk).await {
            Ok(f) => assert_eq!(f.ty, FrameType::Ping),
            Err(c) => {
                assert_eq!(c.unwrap().0, 4002);
                break;
            }
        }
    }
    assert!(t0.elapsed() < Duration::from_secs(3));

    // session idle timeout (90 s in production)
    let h = Harness::start_cfg(|c| {
        c.ws.idle_timeout = Duration::from_millis(400);
        c.ws.sweep_interval = Duration::from_millis(50);
        c.ws.ping_interval = Duration::from_millis(100);
        c.ws.pong_deadline = Duration::from_secs(5);
    })
    .await;
    let s = setup_pair(&h, "idle@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let _sid = open_session(&mut desk, &mut phone, &s).await;
    let t0 = Instant::now();
    let mut closed = false;
    while t0.elapsed() < Duration::from_secs(5) {
        tokio::select! {
            f = recv_frame(&mut phone) => match f {
                Ok(f) if f.ty == FrameType::Ping => send_frame(&mut phone, Frame::new(FrameType::Pong, Sid::ZERO, f.payload)).await,
                Ok(f) if f.ty == FrameType::Close => { assert_eq!(f.close_reason().unwrap(), CloseReason::Timeout); closed = true; break; }
                other => panic!("unexpected {other:?}"),
            },
            f = recv_frame(&mut desk) => match f {
                Ok(f) if f.ty == FrameType::Ping => send_frame(&mut desk, Frame::new(FrameType::Pong, Sid::ZERO, f.payload)).await,
                Ok(f) if f.ty == FrameType::Close => { assert_eq!(f.close_reason().unwrap(), CloseReason::Timeout); closed = true; break; }
                other => panic!("unexpected {other:?}"),
            },
        }
    }
    assert!(closed, "an idle session must be closed");
}

#[tokio::test]
async fn caps_sessions_per_desktop_unauthenticated_sockets_per_ip_and_replacement() {
    let h = Harness::start_cfg(|c| c.ws.max_sessions_per_phone_conn = 20).await;
    let s = setup_pair(&h, "caps@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    for _ in 0..8 {
        open_session(&mut desk, &mut phone, &s).await;
    }
    let sid = Sid(rand_bytes::<16>());
    send_frame(&mut phone, Frame::new(FrameType::Open, sid, open_payload(0, s.desktop.id_bytes(), b"m1"))).await;
    expect_close(recv_frame(&mut phone).await, CloseReason::RateLimited);

    // a newer desktop connection replaces the old one; its phones are told
    let mut desk2 = ws_login(&h, &s.desktop).await.unwrap();
    assert_eq!(close_code(&mut desk).await, 4009);
    let _ = desk2.send(Message::Ping(vec![].into())).await;

    // at most 5 unauthenticated sockets per IP
    let h = Harness::start().await;
    let mut held = vec![];
    for _ in 0..5 {
        held.push(ws_raw(&h, "phone").await);
    }
    assert!(tokio_tungstenite::connect_async(format!("ws://{}/v1/ws?role=phone", h.addr)).await.is_err());
    drop(held);
}

#[tokio::test]
async fn deleting_the_account_closes_its_sockets() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "gone@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let (st, _) = h.delete("/v1/account", Some(&s.session.access)).await;
    assert_eq!(st, 200);
    assert_eq!(close_code(&mut desk).await, 4010);
    assert_eq!(close_code(&mut phone).await, 4010);
}

#[tokio::test]
async fn desktop_going_away_tells_the_phone() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "away@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    let _sid = open_session(&mut desk, &mut phone, &s).await;
    drop(desk);
    expect_close(recv_frame(&mut phone).await, CloseReason::NotFound);
    // and a new OPEN towards an offline desktop is answered at once
    let sid = Sid(rand_bytes::<16>());
    send_frame(&mut phone, Frame::new(FrameType::Open, sid, open_payload(0, s.desktop.id_bytes(), b"m1"))).await;
    expect_close(recv_frame(&mut phone).await, CloseReason::NotFound);
}

#[tokio::test]
async fn shutdown_closes_sockets_gracefully() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "sd@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    h.state.shutdown.cancel();
    assert_eq!(close_code(&mut desk).await, 1001);
}

#[tokio::test]
async fn push_hint_from_desktop_is_validated_and_dropped() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "ph@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    send_frame(&mut desk, Frame::new(FrameType::PushHint, Sid::ZERO, json!({"phone": s.phone.id, "kind": "approval"}).to_string().into_bytes())).await;
    assert!(tokio::time::timeout(Duration::from_millis(200), desk.next()).await.is_err(), "still connected");
    send_frame(&mut desk, Frame::new(FrameType::PushHint, Sid::ZERO, b"not json".to_vec())).await;
    assert_eq!(close_code(&mut desk).await, 4000);
}

#[tokio::test]
async fn accept_from_a_stranger_desktop_does_not_spend_the_offer() {
    let h = Harness::start().await;
    let a = setup_pair(&h, "own-a@example.org").await;
    let b = setup_pair(&h, "own-b@example.org").await;
    let mut desk_a = ws_login(&h, &a.desktop).await.unwrap();
    let mut desk_b = ws_login(&h, &b.desktop).await.unwrap();
    let mut phone_a = ws_login(&h, &a.phone).await.unwrap();

    let (_, v) = h.post("/v1/offers", Some(&a.session.access), json!({"desktop_device_id": a.desktop.id, "psk_hash": pm_relay::util::b64(&[7u8; 32])})).await;
    let pair = pair_id_bytes(v["pair_id"].as_str().unwrap());
    let sid = Sid(rand_bytes::<16>());
    send_frame(&mut phone_a, Frame::new(FrameType::Open, sid, open_payload(1, pair, b"m1"))).await;
    assert_eq!(recv_frame(&mut desk_a).await.unwrap().ty, FrameType::Open);

    // another account's desktop that knows (or guessed) the sid: refused, the offer stays alive
    send_frame(&mut desk_b, Frame::new(FrameType::Accept, sid, b"evil".to_vec())).await;
    expect_close(recv_frame(&mut desk_b).await, CloseReason::NotFound);
    assert!(tokio::time::timeout(Duration::from_millis(150), phone_a.next()).await.is_err(), "the phone never sees the stranger");

    // the real desktop still completes the pairing
    send_frame(&mut desk_a, Frame::new(FrameType::Accept, sid, b"msg2".to_vec())).await;
    let f = recv_frame(&mut phone_a).await.unwrap();
    assert_eq!((f.ty, &f.payload[..]), (FrameType::Accept, &b"msg2"[..]));
}

#[tokio::test]
async fn open_on_the_control_sid_is_refused() {
    let h = Harness::start().await;
    let s = setup_pair(&h, "zero@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    send_frame(&mut phone, Frame::new(FrameType::Open, Sid::ZERO, open_payload(0, s.desktop.id_bytes(), b"m1"))).await;
    expect_close(recv_frame(&mut phone).await, CloseReason::Protocol);
    assert!(tokio::time::timeout(Duration::from_millis(150), desk.next()).await.is_err(), "the desktop is not bothered");
    assert_eq!(h.state.hub.session_count(), 0);
}

#[tokio::test]
async fn removing_a_phone_without_a_session_tells_the_computer_at_once() {
    // S2-101: the computer mirrors a removal made elsewhere without waiting for a session or a list refresh.
    let h = Harness::start().await;
    let s = setup_pair(&h, "notice@example.org").await;
    let mut desk = ws_login(&h, &s.desktop).await.unwrap();
    let (st, _) = h.delete(&format!("/v1/devices/{}", s.phone.id), Some(&s.session.access)).await;
    assert_eq!(st, 200);
    let f = recv_frame(&mut desk).await.expect("the removal notice");
    assert_eq!((f.ty, f.sid, f.close_reason().unwrap()), (FrameType::Close, Sid::ZERO, CloseReason::Revoked));
    // removing it again changes nothing and sends nothing
    let (st, _) = h.delete(&format!("/v1/devices/{}", s.phone.id), Some(&s.session.access)).await;
    assert_eq!(st, 200);
    assert!(tokio::time::timeout(Duration::from_millis(200), recv_frame(&mut desk)).await.is_err(), "no second notice");
}

#[tokio::test]
async fn purged_waiting_phones_lose_their_socket() {
    let h = Harness::start_cfg(|c| c.unpaired_phone_ttl_secs = 60).await;
    let s = setup_pair(&h, "purge@example.org").await;
    let mut phone = ws_login(&h, &s.phone).await.unwrap();
    // let the connect-time `last_seen` write land before the clock moves
    tokio::time::sleep(Duration::from_millis(100)).await;
    h.state.clock.advance(61);
    // the janitor removes the never-paired phone and closes its live socket
    let rep = pm_relay::janitor::run(&h.state, h.state.clock.now()).await.unwrap();
    assert_eq!(rep.unpaired_ids, vec![s.phone.id.clone()]);
    assert_eq!(close_code(&mut phone).await, 4004);
    assert_eq!(ws_login(&h, &s.phone).await.err().flatten().unwrap().0, 4001, "the device no longer exists");

    // same at enrolment: a stale waiting phone purged there is kicked too
    let waiting = TestDevice::enroll(&h, &s.session.access, "phone", "Waiting").await;
    let mut ws = ws_login(&h, &waiting).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    h.state.clock.advance(61);
    let _fresh = TestDevice::enroll(&h, &s.session.access, "phone", "Fresh").await;
    assert_eq!(close_code(&mut ws).await, 4004);
}
