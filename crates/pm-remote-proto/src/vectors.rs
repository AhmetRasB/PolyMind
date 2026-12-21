//! Fixed-key test vectors for other implementations (Swift, TypeScript fallback, ...).
//!
//! `test-vectors/vectors.json` is generated here with deterministic static and ephemeral keys (the
//! ephemeral override exists only under `cfg(test)` / feature `test-vectors`, never in release) and
//! checked byte for byte. Regenerate after an intentional protocol change with
//! `PM_REMOTE_PROTO_REGEN=1 cargo test -p pm-remote-proto vectors`.

use serde_json::{json, Value};

use crate::auth::{AuthRole, DeviceSigningKey};
use crate::frame::{CloseReason, Frame, FrameType, Sid};
use crate::noise::{Handshake, Pattern, Role, StaticKeypair};
use crate::pairing::{self, PairingOffer};
use crate::tunnel::chunk_message;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn key(seed: u8) -> [u8; 32] {
    let mut k = [0u8; 32];
    for (i, b) in k.iter_mut().enumerate() {
        *b = seed.wrapping_add(i as u8);
    }
    k
}

fn noise_vector(pattern: Pattern) -> Value {
    let init_static = StaticKeypair::from_private(&key(0x10)).unwrap();
    let resp_static = StaticKeypair::from_private(&key(0x40)).unwrap();
    let init_eph = key(0x70);
    let resp_eph = key(0xa0);
    let psk = key(0xd0);
    let (use_psk, pin) = match pattern {
        Pattern::XXpsk3 => (true, false),
        Pattern::IK => (false, true),
        Pattern::XX => (false, false),
    };
    let remote = resp_static.public_bytes();
    let mut i = Handshake::with_fixed_ephemeral(
        Role::Initiator,
        pattern,
        &init_static,
        pin.then_some(&remote),
        use_psk.then_some(&psk),
        &init_eph,
    )
    .unwrap();
    let mut r = Handshake::with_fixed_ephemeral(
        Role::Responder,
        pattern,
        &resp_static,
        None,
        use_psk.then_some(&psk),
        &resp_eph,
    )
    .unwrap();
    let mut msgs = vec![];
    let mut n = 0;
    while !(i.is_finished() && r.is_finished()) {
        let payload = format!("hs-payload-{n}").into_bytes();
        let (from_i, m) = if i.is_my_turn() {
            let m = i.write_message(&payload).unwrap();
            assert_eq!(r.read_message(&m).unwrap(), payload);
            (true, m)
        } else {
            let m = r.write_message(&payload).unwrap();
            assert_eq!(i.read_message(&m).unwrap(), payload);
            (false, m)
        };
        msgs.push(json!({"from": if from_i {"initiator"} else {"responder"}, "payload_hex": hex(&payload), "message_hex": hex(&m)}));
        n += 1;
    }
    let h = i.handshake_hash().unwrap();
    assert_eq!(Some(h), r.handshake_hash());
    let cmp = i.comparison_number().unwrap();
    let mut si = i.into_session().unwrap();
    let mut sr = r.into_session().unwrap();
    let t1 = si.seal(b"{\"type\":\"req\",\"id\":1}").unwrap();
    let t2 = sr.seal(b"{\"type\":\"res\",\"id\":1}").unwrap();
    let t3 = si.seal(b"").unwrap();
    // decrypt to prove the vector is consistent
    assert_eq!(sr.open(&t1[0]).unwrap().unwrap(), b"{\"type\":\"req\",\"id\":1}");
    assert_eq!(si.open(&t2[0]).unwrap().unwrap(), b"{\"type\":\"res\",\"id\":1}");
    assert_eq!(sr.open(&t3[0]).unwrap().unwrap(), b"");
    json!({
        "pattern": pattern.name(),
        "prologue_utf8": std::str::from_utf8(crate::constants::NOISE_PROLOGUE).unwrap(),
        "initiator_static_private_hex": hex(&key(0x10)),
        "initiator_static_public_hex": hex(&init_static.public_bytes()),
        "responder_static_private_hex": hex(&key(0x40)),
        "responder_static_public_hex": hex(&resp_static.public_bytes()),
        "initiator_ephemeral_private_hex": hex(&init_eph),
        "responder_ephemeral_private_hex": hex(&resp_eph),
        "psk3_hex": if use_psk { Value::String(hex(&psk)) } else { Value::Null },
        "handshake_messages": msgs,
        "handshake_hash_hex": hex(&h),
        "comparison_number": pairing::format_comparison_number(cmp),
        "transport": [
            {"from": "initiator", "plaintext_utf8": "{\"type\":\"req\",\"id\":1}", "ciphertext_hex": hex(&t1[0])},
            {"from": "responder", "plaintext_utf8": "{\"type\":\"res\",\"id\":1}", "ciphertext_hex": hex(&t2[0])},
            {"from": "initiator", "plaintext_utf8": "", "ciphertext_hex": hex(&t3[0])},
        ],
    })
}

fn frame_vectors() -> Value {
    let sid = Sid(key(1)[..16].try_into().unwrap());
    let mut out = vec![];
    for (name, f) in [
        ("hello", Frame::new(FrameType::Hello, Sid::ZERO, key(2).to_vec())),
        ("open", Frame::new(FrameType::Open, sid, vec![1, 2, 3])),
        ("data", Frame::new(FrameType::Data, sid, vec![9; 5])),
        ("close_revoked", Frame::close(sid, CloseReason::Revoked)),
        ("ping", Frame::new(FrameType::Ping, Sid::ZERO, vec![])),
    ] {
        out.push(json!({"name": name, "type": f.ty.as_u8(), "sid_hex": hex(&f.sid.0), "payload_hex": hex(&f.payload), "encoded_hex": hex(&f.encode().unwrap())}));
    }
    let bad = [
        ("bad_version", "0212".to_string() + &"00".repeat(16) + "aa"),
        ("unknown_type", "0199".to_string() + &"00".repeat(16)),
        ("too_short", "0112".to_string()),
        ("close_two_bytes", "0113".to_string() + &"00".repeat(16) + "0000"),
        ("close_unknown_reason", "0113".to_string() + &"00".repeat(16) + "63"),
    ];
    json!({
        "valid": out,
        "invalid": bad.iter().map(|(n, h)| json!({"name": n, "encoded_hex": h})).collect::<Vec<_>>(),
        "close_reasons": {"normal":0,"revoked":1,"unauthorized":2,"not_found":3,"rate_limited":4,"protocol":5,"overloaded":6,"timeout":7,"replaced":8},
    })
}

fn tunnel_vectors() -> Value {
    let small = chunk_message(b"abc");
    let two: Vec<u8> = (0..crate::constants::TUNNEL_CHUNK + 5).map(|i| (i % 251) as u8).collect();
    let recs = chunk_message(&two);
    json!({
        "small": {"message_hex": hex(b"abc"), "records_hex": small.iter().map(|r| hex(r)).collect::<Vec<_>>()},
        "empty": {"records_hex": chunk_message(&[]).iter().map(|r| hex(r)).collect::<Vec<_>>()},
        "two_chunks": {
            "message": "bytes i % 251 for i in 0..(61440 + 5)",
            "record_lengths": recs.iter().map(|r| r.len()).collect::<Vec<_>>(),
            "record_flags": recs.iter().map(|r| r[0]).collect::<Vec<_>>(),
        },
    })
}

fn pairing_vectors() -> Value {
    let offer = PairingOffer {
        relay: "polymind-relay.agotasoft.com".into(),
        pair_id: key(0x01)[..16].try_into().unwrap(),
        desktop_static_pub: StaticKeypair::from_private(&key(0x40)).unwrap().public_bytes(),
        psk: key(0xd0),
    };
    let url = offer.to_url("polymind-app.agotasoft.com").unwrap();
    json!({
        "url": url.to_string(),
        "relay": offer.relay,
        "pair_id_hex": hex(&offer.pair_id),
        "desktop_static_pub_hex": hex(&offer.desktop_static_pub),
        "psk_hex": hex(&offer.psk),
        "psk_hash_hex": hex(&offer.psk_hash()),
        "comparison_number_of_hash_0xab": pairing::format_comparison_number(pairing::comparison_number(&[0xab; 32])),
        "short_code_normalize": {"input": "abcde-fghjk", "output": pairing::normalize_short_code("abcde-fghjk")},
    })
}

fn auth_vector() -> Value {
    let k = DeviceSigningKey::from_seed(&key(0x20));
    let nonce = key(0x30);
    json!({
        "seed_hex": hex(&key(0x20)),
        "public_hex": hex(&k.public_bytes()),
        "nonce_hex": hex(&nonce),
        "desktop_signature_hex": hex(&k.sign_hello(AuthRole::Desktop, &nonce).unwrap()),
        "phone_signature_hex": hex(&k.sign_hello(AuthRole::Phone, &nonce).unwrap()),
        "signed_message": "utf8(\"polymind-relay-auth/v1\") || 'd' or 'p' || nonce",
    })
}

fn generate() -> Value {
    json!({
        "_comment": "Generated by crates/pm-remote-proto/src/vectors.rs. Test keys only; never use them anywhere real.",
        "version": 1,
        "noise": [noise_vector(Pattern::XXpsk3), noise_vector(Pattern::IK), noise_vector(Pattern::XX)],
        "frames": frame_vectors(),
        "tunnel": tunnel_vectors(),
        "pairing": pairing_vectors(),
        "auth": auth_vector(),
    })
}

#[test]
fn vectors_match_checked_in_file() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/test-vectors/vectors.json");
    let now = generate();
    let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
    if std::env::var("PM_REMOTE_PROTO_REGEN").is_ok() {
        std::fs::write(path, &text).unwrap();
        return;
    }
    let stored = std::fs::read_to_string(path).expect("vectors.json missing; run with PM_REMOTE_PROTO_REGEN=1");
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(stored, now, "vectors changed; if intentional regenerate with PM_REMOTE_PROTO_REGEN=1");
}

#[test]
fn vectors_are_deterministic() {
    assert_eq!(generate(), generate());
}

/// Replay the stored transcript from the JSON only (inputs: keys, payloads; outputs must match).
#[test]
fn stored_transcript_replays() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/test-vectors/vectors.json");
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let v: Value = serde_json::from_str(&text).unwrap();
    let unhex = |s: &str| -> Vec<u8> { (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect() };
    for n in v["noise"].as_array().unwrap() {
        let pat = match n["pattern"].as_str().unwrap() {
            crate::constants::PATTERN_XX_PSK3 => Pattern::XXpsk3,
            crate::constants::PATTERN_IK => Pattern::IK,
            _ => Pattern::XX,
        };
        let i_static = StaticKeypair::from_private(&unhex(n["initiator_static_private_hex"].as_str().unwrap()).try_into().unwrap()).unwrap();
        let r_static = StaticKeypair::from_private(&unhex(n["responder_static_private_hex"].as_str().unwrap()).try_into().unwrap()).unwrap();
        let psk: Option<[u8; 32]> = n["psk3_hex"].as_str().map(|s| unhex(s).try_into().unwrap());
        let remote = r_static.public_bytes();
        let mut r = Handshake::with_fixed_ephemeral(
            Role::Responder,
            pat,
            &r_static,
            None,
            psk.as_ref(),
            &unhex(n["responder_ephemeral_private_hex"].as_str().unwrap()).try_into().unwrap(),
        )
        .unwrap();
        let mut i = Handshake::with_fixed_ephemeral(
            Role::Initiator,
            pat,
            &i_static,
            (pat == Pattern::IK).then_some(&remote),
            psk.as_ref(),
            &unhex(n["initiator_ephemeral_private_hex"].as_str().unwrap()).try_into().unwrap(),
        )
        .unwrap();
        for m in n["handshake_messages"].as_array().unwrap() {
            let bytes = unhex(m["message_hex"].as_str().unwrap());
            let payload = unhex(m["payload_hex"].as_str().unwrap());
            if m["from"] == "initiator" {
                assert_eq!(i.write_message(&payload).unwrap(), bytes);
                assert_eq!(r.read_message(&bytes).unwrap(), payload);
            } else {
                assert_eq!(r.write_message(&payload).unwrap(), bytes);
                assert_eq!(i.read_message(&bytes).unwrap(), payload);
            }
        }
        assert_eq!(hex(&i.handshake_hash().unwrap()), n["handshake_hash_hex"].as_str().unwrap());
    }
}
