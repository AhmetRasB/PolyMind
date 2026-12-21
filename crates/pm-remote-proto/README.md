# pm-remote-proto

Shared protocol and crypto layer for Polymind remote access (see `docs/REMOTE_ACCESS.md` sections 4 and 5). One Rust
implementation, built natively (desktop, relay, iOS) and to WASM (PWA).

```
gateway JSON  ->  tunnel record (chunking)  ->  Noise transport message  ->  relay frame (binary WebSocket)
```

## Public API (native)

| Module | Items |
|--------|-------|
| `frame` | `Frame { ty, sid, payload }` with `encode()` / `decode()` (strict), `Frame::close(sid, reason)`, `close_reason()`, `FrameType`, `CloseReason`, `Sid` (`random()`, `ZERO`) |
| `constants` | all constants of section 1.2 below, pattern strings, `NOISE_PROLOGUE`, short-code alphabet |
| `tunnel` | `chunk_message(&[u8]) -> Vec<Vec<u8>>`, `Reassembler::new(limit)` / `push(record) -> Result<Option<Vec<u8>>>` |
| `noise` | `StaticKeypair` (`generate`, `from_private`, `private_bytes`, `public_bytes`), `Pattern { XXpsk3, IK, XX }`, `Handshake::initiator/responder`, `write_message`, `read_message`, `is_my_turn`, `is_finished`, `remote_static`, `handshake_hash`, `comparison_number`, `into_session`, `Session::{seal, open, encrypt_record, decrypt_record, is_dead, kill, handshake_hash, remote_static}` |
| `pairing` | `PairingOffer { relay, pair_id, desktop_static_pub, psk }` with `generate`, `to_url`, `parse_url`, `parse_fragment`, `psk_hash`; `generate_short_code`, `normalize_short_code`, `format_short_code`, `comparison_number`, `format_comparison_number` |
| `scope` | `Scope { Read, Chat, Approve, Full }` (ordered, serde), `DeviceGrant { scope, approve_dangerous }` (`can_resolve_approval(dangerous)`) |
| `auth` | `DeviceSigningKey` (`generate`, `from_seed`, `sign_hello(role, nonce)`), `verify_hello(pub, role, nonce, sig)` |
| `error` | `ProtoError` with stable `code()` strings |

Typical flows:

```rust
// phone, pairing from the QR (XXpsk3), desktop key pinned from the QR
let offer = PairingOffer::parse_url(qr)?.1;
let mut hs = Handshake::initiator(Pattern::XXpsk3, &phone_keys, Some(&offer.desktop_static_pub), Some(&offer.psk))?;
let m1 = hs.write_message(b"")?;            // send in OPEN
hs.read_message(&accept_payload)?;          // ACCEPT
let m3 = hs.write_message(b"")?;            // send in DATA
let sas = hs.comparison_number()?;          // show; the desktop user confirms
let mut session = hs.into_session()?;
for ct in session.seal(gateway_json)? { /* one DATA frame each */ }
if let Some(msg) = session.open(&data_payload)? { /* a whole gateway message */ }
```

Rules for users of the crate:
* A `Session` that returns an error is dead (`is_dead()`): send CLOSE, drop it, reconnect with a new handshake.
* Never log keys, the psk, the pairing URL or its fragment. `Debug` output of the key types, `Frame` and `PairingOffer` is redacted.
* XXpsk3 initiators must pass the QR desktop key as `remote_static` so a swapped key fails the handshake.
* The desktop learns the phone's static key from `remote_static()` after the handshake and stores it only after the explicit
  desktop approval; later reconnects use IK with that key.

## WASM API (feature `wasm`)

Exports (camelCase): `constants()` (JSON string), `encodeFrame(type, sid, payload)`, `decodeFrame(bytes)` -> `Frame {type, sid, payload}`,
`encodeClose(sid, reason)`, `randomSid()`, `chunkMessage(bytes)` -> `Uint8Array[]`, `Reassembler(limit?)` with `push(record)`,
`Keypair` (`generate`, `fromPrivate`, `publicKey`, `privateKey`), `Handshake` (`initiator(pattern, kp, remote?, psk?)`,
`responder(pattern, kp, psk?)`, `writeMessage`, `readMessage`, `isMyTurn`, `isFinished`, `remoteStatic`, `handshakeHash`,
`comparisonNumber`, `intoSession`), `Session` (`seal` -> `Uint8Array[]`, `open` -> `Uint8Array | undefined`, `isDead`, `handshakeHash`,
`remoteStatic`, `kill`), `PairingOffer.parseUrl / parseFragment` (getters `appHost`, `relay`, `pairId`, `desktopStaticPub`, `psk`, `pskHash()`),
`comparisonNumber(hash)`, `normalizeShortCode`, `DeviceSigningKey` (`generate`, `fromSeed`, `seed`, `publicKey`, `signHello(role, nonce)`),
`verifyHello`. Patterns are the strings `"XXpsk3" | "IK" | "XX"`. Errors are thrown as `Error` whose message starts with the stable code.

Build (verified, see spike below):

```
rustup target add wasm32-unknown-unknown
cargo build -p pm-remote-proto --features wasm --target wasm32-unknown-unknown --release
wasm-bindgen --target web --out-dir <dir> target/wasm32-unknown-unknown/release/pm_remote_proto.wasm   # CLI version must equal the wasm-bindgen crate (0.2.130 at time of writing)
```
`wasm-pack` is not required; piece E can use either. Release wasm is about 0.85 MB unoptimized (run `wasm-opt -Oz` to shrink).

## WASM spike result (2026-12-21)

* `snow` 0.10.3 compiles to `wasm32-unknown-unknown` with no flags when used as configured here (`default-features = false`; ChaChaPoly,
  BLAKE2s, Curve25519 only; our own RNG resolver on `getrandom` 0.2 with feature `js`). The stock `snow` default features need
  `RUSTFLAGS=--cfg getrandom_backend="wasm_js"` (getrandom 0.3); we avoid that. So the fallback (own ~300-line Noise) is NOT needed.
* Verified by running the release wasm under Node 24 (via `wasm-bindgen --target nodejs`, CLI installed in a scratch dir, not globally):
  frame, pairing URL and Ed25519 vectors match the native vectors; XXpsk3, IK and XX random handshakes complete with equal comparison
  numbers; a 5 MiB message round-trips; a replayed ciphertext throws `NOISE_DECRYPT` and kills the session.
* Wasm and native produce byte-identical handshake transcripts, handshake hashes and transport ciphertexts for the fixed-key vectors
  (a debug wasm build with `--features wasm,test-vectors`, run in Node, compared against `test-vectors/vectors.json`).
* Not verified: browsers (Safari/Chrome) and bundlers (only Node was used); `crypto.getRandomValues` availability is a given in
  every supported browser but was not exercised there; no `wasm-bindgen-test` suite exists.

## Test vectors

`test-vectors/vectors.json`: fixed static and ephemeral keys (test keys only) for XXpsk3, IK and XX (every handshake message in hex,
handshake hash, comparison number, first transport ciphertexts), frame encodings (valid and invalid), tunnel records, pairing URL and
hashes, Ed25519 signature. Ephemeral key injection exists only under `cfg(test)` or feature `test-vectors`, and the feature refuses to
compile in release builds. Check: `cargo test -p pm-remote-proto`. Regenerate after an intentional change:
`PM_REMOTE_PROTO_REGEN=1 cargo test -p pm-remote-proto vectors`.

## Frozen contract (summary; same text lives in `docs/REMOTE_CONTRACTS.md` section 1)

Source of truth: `crates/pm-remote-proto` (code and `test-vectors/vectors.json`). Owner: piece A. Version 1.

### 1.1 Frame (one binary WebSocket message, 64 KiB cap including header)

```
byte 0       version = 0x01
byte 1       type
bytes 2..18  sid, 16 bytes (random per phone connection; all zero for socket-level frames)
bytes 18..   payload
```

| Type | Byte | Direction | Payload |
|------|------|-----------|---------|
| HELLO | 0x01 | relay -> client | nonce, 16 to 64 bytes (the relay's auth challenge). Format otherwise owned by the relay API. |
| AUTH | 0x02 | client -> relay | opaque to this crate (device id + Ed25519 signature, see 1.4); defined by the relay API contract |
| OPEN | 0x10 | phone -> relay -> desktop | Noise message 1 (non-empty; routing fields before it are owned by the relay API contract) |
| ACCEPT | 0x11 | desktop -> relay -> phone | Noise message 2 (non-empty) |
| DATA | 0x12 | both | one Noise transport message (non-empty, at most 65 518 bytes in a frame) |
| CLOSE | 0x13 | both | exactly 1 byte, reason code (1.3) |
| PING | 0x20 | relay -> client | 0 to 32 opaque bytes |
| PONG | 0x21 | client -> relay | 0 to 32 bytes, echo the PING payload |
| PUSH_HINT | 0x30 | desktop -> relay only | JSON, owned by the relay API contract |

Strict parsing, each failure is an error and never "best effort": wrong version byte; unknown type; fewer than 18 bytes;
more than 65 536 bytes; CLOSE payload not exactly 1 known reason byte; PING/PONG payload over 32 bytes; empty
OPEN/ACCEPT/DATA payload. A relay that gets a bad frame closes the socket (or sends CLOSE `PROTOCOL` for a session).
Frame payloads (Noise bytes) are opaque to the relay.

### 1.2 Constants

| Name | Value |
|------|-------|
| `PROTOCOL_VERSION` | 1 |
| `HEADER_LEN` / `SID_LEN` | 18 / 16 |
| `MAX_FRAME` | 65 536 bytes (header included) |
| `NOISE_MAX_MESSAGE` | 65 535 (Noise limit); plaintext per message 65 519 (16-byte tag) |
| `TUNNEL_CHUNK` | 61 440 (60 KiB) chunk bytes per tunnel record (record = 1 flag byte + chunk) |
| `REMOTE_MAX_MESSAGE` | 8 MiB reassembled gateway message (remote device); local loopback `MAX_PAYLOAD` is 25 MiB and is not used on this path |
| `PING_INTERVAL` / `PONG_DEADLINE` / `IDLE_TIMEOUT` | 30 s / 10 s / 90 s |
| reconnect backoff | 1 s to 60 s, exponential with jitter |
| `PAIR_OFFER_TTL` / `PAIR_MAX_FAILED_ATTEMPTS` | 5 min / 5 |
| `MAX_PHONE_SESSIONS_PER_DESKTOP` | 8 |

### 1.3 CLOSE reason byte

`0 NORMAL`, `1 REVOKED`, `2 UNAUTHORIZED`, `3 NOT_FOUND`, `4 RATE_LIMITED`, `5 PROTOCOL`, `6 OVERLOADED` (same intent as
WebSocket 1013: the peer resyncs), `7 TIMEOUT`, `8 REPLACED`. Unknown reason bytes are rejected.

### 1.4 Layers inside DATA

* Tunnel record (Noise plaintext): `[flags u8][chunk]`. `flags` bit 0 = more chunks follow; any other bit set is an error. A chunk is
  at most 61 440 bytes; a non-final chunk is never empty; an empty message is the single record `[0x00]`. The reassembler is bounded
  (default 8 MiB): overflow is an error and the session must be closed.
* Noise: patterns `Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s` (pairing, psk at position 3, 32 bytes), `Noise_IK_25519_ChaChaPoly_BLAKE2s`
  (reconnect, phone = initiator, desktop static key pinned) and `Noise_XX_25519_ChaChaPoly_BLAKE2s` (short-code pairing, no psk; the
  6-digit comparison number must be confirmed on the desktop). Prologue for every handshake: the ASCII bytes `polymind-remote/v1`.
  The phone is always the initiator. Handshake payloads are free (may be empty). With XXpsk3 the phone must pin the desktop key from
  the QR and fail if the learned key differs (`NOISE_REMOTE_STATIC_MISMATCH`).
* Any decrypt failure (tamper, replay, reorder, truncation) or reassembly error kills the session: send CLOSE `PROTOCOL` and reconnect
  with a new handshake. Noise counters give replay protection; there is no resend or gap fill.
* Comparison number: first 8 bytes (big endian) of `BLAKE2s-256("polymind-remote/sas/v1" || handshake_hash)` modulo 1 000 000, shown
  as 6 digits, zero padded.
* Pairing offer hash for the relay: `BLAKE2s-256("polymind-remote/pair-offer/v1" || psk)`.
* Device auth over HELLO: Ed25519 signature over `"polymind-relay-auth/v1" || role || nonce`, `role` = ASCII `d` (desktop) or `p` (phone).
  Verify with a strict verifier.
* QR URL: `https://<app host>/p#<relay>.<pair_id>.<desktop_static_pub>.<psk>`. `relay` is a host name (dots allowed, optional `:port`), the last three
  fields are unpadded base64url of 16, 32 and 32 bytes (22, 43, 43 characters, canonical encoding). The fragment is split from the right.
  `http` is accepted only for `localhost` / `127.0.0.1`. The fragment never goes to a server and must never be logged.

### 1.5 Error codes (stable strings, `ProtoError::code()`)

`FRAME_BAD_VERSION`, `FRAME_UNKNOWN_TYPE`, `FRAME_TOO_SHORT`, `FRAME_TOO_LONG`, `FRAME_BAD_PAYLOAD`, `TUNNEL_EMPTY_RECORD`,
`TUNNEL_BAD_FLAGS`, `TUNNEL_CHUNK_TOO_LARGE`, `TUNNEL_EMPTY_CHUNK`, `TUNNEL_OVERFLOW`, `TUNNEL_DEAD`, `BAD_KEY`, `RNG_FAILED`,
`NOISE_HANDSHAKE`, `NOISE_NOT_FINISHED`, `NOISE_REMOTE_STATIC_MISMATCH`, `NOISE_DECRYPT`, `NOISE_ENCRYPT`, `SESSION_DEAD`,
`NOISE_MESSAGE_TOO_LARGE`, `PAIRING_BAD_URL`, `BAD_SIGNATURE`, `BAD_SCOPE`.

### 1.6 Scopes

`read < chat < approve < full` (JSON lowercase) plus the independent flag `approveDangerous` (camelCase, default false):
`{"scope":"chat","approveDangerous":false}`; unknown fields are rejected. `full` does not switch the flag on.

## Checks

```
cargo test -p pm-remote-proto
cargo clippy -p pm-remote-proto --all-targets -- -D warnings
cargo build -p pm-remote-proto --features wasm --target wasm32-unknown-unknown
```
