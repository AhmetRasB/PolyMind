# Remote access contracts

Frozen interfaces between the Phase 1 pieces (see `docs/REMOTE_ACCESS.md`, "Phase 1 work breakdown"). Each section is owned by
one piece; change it only through its owner.

## 1. Relay frame format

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

Phone-removed notice (relay -> desktop): when a phone is revoked for the first time (account page, the phone itself, or
`DELETE /v1/devices/{id}`), the relay sends the account's connected desktop one `CLOSE` with the zero sid and reason
`REVOKED`. It is not a new frame type and has no payload beyond the reason byte. No session ever uses the zero sid (the
relay refuses `OPEN` on it), so the frame closes nothing; the desktop reads it as "a phone of this account was removed",
re-reads the relay's device list (`include_revoked=true`) and revokes on its side every phone the relay lists as revoked
(within seconds, even when that phone had no live session). A second delete of the same phone sends nothing. Older desktops ignore a `CLOSE` for an unknown sid
and still catch up on their next device-list check. Code: `Hub::notify_phone_revoked` (`crates/pm-relay/src/ws.rs`),
`is_revocation_notice` (`crates/pm-remote/src/link.rs`).

### 1.4 Layers inside DATA

* Tunnel record (Noise plaintext): `[flags u8][chunk]`. `flags` bit 0 = more chunks follow; any other bit set is an error. A chunk is
  at most 61 440 bytes; a non-final chunk is never empty; an empty message is the single record `[0x00]`. The reassembler is bounded
  (default 8 MiB): overflow is an error and the session must be closed.
* Noise: patterns `Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s` (pairing, psk at position 3, 32 bytes), `Noise_IK_25519_ChaChaPoly_BLAKE2s`
  (reconnect, phone = initiator, desktop static key pinned) and `Noise_XX_25519_ChaChaPoly_BLAKE2s` (short-code pairing, no psk; the
  6-digit comparison number must be confirmed on the desktop). Both pairing modes derive the same 6-digit comparison number from the
  handshake hash and both sides show it: with a short code comparing it is what protects the pairing, with a QR code (psk) it is an extra
  check the phone and the desktop word the same way. Prologue for every handshake: the ASCII bytes `polymind-remote/v1`.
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

## 2. Relay HTTP API

Source of truth: `crates/pm-relay` (code and tests `tests/api.rs`, `tests/ws.rs`). Owner: piece B. Base URL
`https://polymind-relay.agotasoft.com` (self-hosters: their own). All bodies are JSON (`Content-Type: application/json`, 64 KiB max)
except the two email-link calls (2.3). Times are Unix seconds. Binary values (public keys, hashes) are base64url without padding;
ids (`device id`, `pair_id`, `account_id`) are 32 lowercase hex characters (16 random bytes). No cookies; authenticated calls send
`Authorization: Bearer <access token>`. Browser callers are allowed by CORS only from the configured app origin
(`PM_RELAY_ALLOWED_ORIGINS`, default `https://polymind-app.agotasoft.com`). Tokens never go in URLs.

### 2.1 Errors

Every failure is `{"error":{"code":"<STABLE_CODE>","message":"<human text, English, do not match on it>","details":{...optional}}}`.
`429` also carries `Retry-After` (seconds) and `details: {"scope","retry_after"}`.

| HTTP | `code` | Meaning |
|------|--------|---------|
| 400 | `BAD_REQUEST` | Malformed JSON, missing or invalid field |
| 400 | `CODE_INVALID` | Wrong email code; `details.attempts_left` |
| 401 | `UNAUTHORIZED` | Missing, unknown or deleted access token (also: wrong refresh token) |
| 401 | `TOKEN_EXPIRED` | Access or refresh token expired; refresh (or sign in again) |
| 401 | `SESSION_REVOKED` | Sign-out, or refresh-token reuse detected (the whole token family is dead): sign in again |
| 403 | `TERMS_REQUIRED` | Current terms not accepted yet; `details.current_terms_version`. Returned by sign-in when no terms version was sent for a new account, and by `/v1/devices`, `/v1/offers` and the WebSocket until accepted |
| 403 | `AUTH_DENIED` | The user denied the GitHub request |
| 403 | `ACCOUNT_SUSPENDED` | Operator suspended the account |
| 403 | `DEVICE_REVOKED` | That device key was revoked and can never be enrolled again |
| 403 | `ORIGIN_NOT_ALLOWED` | WebSocket upgrade from a browser origin that is not allowed |
| 404 | `DEVICE_NOT_FOUND`, `OFFER_INVALID`, `NOT_FOUND` | Unknown id. `OFFER_INVALID` covers unknown, expired, used, destroyed and other-account offers alike |
| 409 | `LIMIT_REACHED` | 1 desktop and 3 paired phones per account; `details.kind`, `details.max` (section 2.5) |
| 409 | `TERMS_VERSION_MISMATCH` | `POST /v1/auth/terms` with a version that is not current |
| 410 | `AUTH_EXPIRED` | Sign-in request expired, burned (5 wrong codes) or already used |
| 429 | `RATE_LIMITED` | `details.scope` is `ip`, `address`, `mail_budget`, `account` or `offer` |
| 502 | `UPSTREAM_ERROR` | GitHub did not answer |
| 503 | `MAIL_UNAVAILABLE` | SMTP is not configured or failed; use GitHub |
| 503 | `GITHUB_UNAVAILABLE` | `PM_RELAY_GITHUB_CLIENT_ID` is not set on this relay |
| 500 | `INTERNAL` | Bug or database failure; nothing else is said |

### 2.2 Session object

Returned inside `{"status":"approved","session":...}` (poll) and `{"session":...}` (refresh):

```json
{ "account_id": "<hex>", "token_type": "Bearer",
  "access_token": "pma_...", "access_expires_in": 900,
  "refresh_token": "pmr_...", "refresh_expires_in": 2592000,
  "terms_required": false, "terms_version": "<current version>" }
```
Access token 15 min; refresh token 30 days, single use, rotates inside a family; using an already-rotated refresh token revokes the
family. `terms_required: true` means call `POST /v1/auth/terms` before using devices, offers or the WebSocket (a deliberate
refinement of the design text: tokens are still issued so the app can show the terms screen and accept).

### 2.3 Sign-in

All sign-in endpoints are unauthenticated. `terms_version` is optional but must equal the relay's current version when sent
(otherwise `403 TERMS_REQUIRED`). A **new** account is created only if the request carried the current version; an existing account
that sends it has it recorded (history kept).

`POST /v1/auth/github/start` `{"terms_version"?}` -> `{"request_id","user_code","verification_uri","expires_in","interval"}`.
The app shows `user_code` and opens `verification_uri`. Limit: 30 per hour per IP. The relay asks GitHub for `read:user user:email`,
reads the numeric id and the verified primary email (stored), and discards the GitHub token immediately.

`POST /v1/auth/github/poll` or `POST /v1/auth/poll` `{"request_id"}` (same handler):
* `{"status":"pending","interval":N}`
* `{"status":"slow_down","interval":N}` (polled earlier than `interval`, or GitHub said so; wait `N` seconds)
* `{"status":"approved","session":{...}}`, exactly once; afterwards `410 AUTH_EXPIRED`
* errors: `AUTH_DENIED`, `AUTH_EXPIRED`, `TERMS_REQUIRED` (new account without an accepted version; start again), `UPSTREAM_ERROR`

`POST /v1/auth/email/start` `{"email","terms_version"?}` -> `{"request_id","expires_in":600,"interval":2,"message"}`. The answer has
the same shape whether or not the address exists, is blocked, or the SMTP server refused it (no enumeration). It sends a plain-text
mail with an 8-digit code and a link. Limits (all `429 RATE_LIMITED`, nothing is sent or queued): 5 per address per hour and 10 per
day, 20 per IP per hour, global budget 60 per hour (`details.scope = "mail_budget"` means "try again later or use GitHub").
`503 MAIL_UNAVAILABLE` when mail cannot be sent right now.

`POST /v1/auth/email/verify` `{"request_id","code"}` -> `{"status":"approved"}`; spaces and dashes in `code` are ignored. Code:
single use, 10 minutes, bound to the `request_id`, burned after 5 wrong attempts (`CODE_INVALID`, then `410 AUTH_EXPIRED`).
The app then calls `POST /v1/auth/email/poll` `{"request_id"}` (alias `/v1/auth/poll`): `{"status":"pending","interval":2}` until
verified, then the `approved` form above.

`GET /v1/auth/email/link?t=<64 hex>` (opened from the mail): HTML page with a confirm button (strict CSP, `frame-ancestors 'none'`);
`POST /v1/auth/email/link` (`application/x-www-form-urlencoded`, field `t`) confirms the pending request, so a mail scanner that only
fetches the link cannot burn it. The app's poll then completes. The relay logs neither the query nor the form.

### 2.4 Sessions and terms

* `POST /v1/auth/refresh` `{"refresh_token"}` -> `{"session":{...}}` (rotates). Errors: `UNAUTHORIZED`, `TOKEN_EXPIRED`, `SESSION_REVOKED`.
* `POST /v1/auth/logout` (bearer) -> `{"ok":true}`; revokes the token family.
* `GET /v1/auth/terms` -> `{"current_version"}`; with a bearer also `"accepted_version","accepted_at","terms_required"`.
* `POST /v1/auth/terms` (bearer) `{"version"}` -> `{"accepted_version","accepted_at","terms_required":false}`; `409 TERMS_VERSION_MISMATCH`
  when `version` is not the current one.

### 2.5 Devices (bearer, terms accepted)

Device object: `{"id","name","kind":"desktop"|"phone","ed25519_pub","x25519_pub","created_at","last_seen","revoked_at","paired_at","online"}`.
Public keys only, 32 bytes each. `paired_at` is `null` for a phone that enrolled but has not been approved on the desktop yet (always set for a
desktop, and for devices that existed before migration 0002).

* `POST /v1/devices` `{"kind","name","ed25519_pub","x25519_pub"}` -> `{"device":{...},"created":bool}`. Idempotent for the same
  Ed25519 key of the same account (`created:false`). `LIMIT_REACHED` at 1 desktop / 3 **paired** phones (non-revoked); `DEVICE_REVOKED`
  for a revoked key. Name: 1 to 64 printable characters. Enrolling a phone sends a best-effort "new device" mail to the account email.
  The phone client enrols when pairing starts, not at sign-in.
* Phones waiting to pair (`paired_at` null) do not count toward the limit. One that is not paired within 15 minutes of its enrolment (or of
  its last re-enrolment of the same key, which restarts the wait) is deleted (`PM_RELAY_UNPAIRED_PHONE_TTL_SECS`, default 900; checked at
  every phone enrolment of the account and by the hourly janitor). At most 3 phones of an account may wait at once: enrolling a 4th deletes
  the oldest waiting one and closes its sockets. A deleted waiting phone that comes back just enrols again with a new id.
* `POST /v1/devices/{id}/paired` `{}` -> `{"device":{...}}` (desktop session of the same account): marks a phone paired. Called by the
  desktop when the user approves the phone, before the phone is told. Idempotent; `LIMIT_REACHED` (`details.kind:"phone"`) if 3 other
  phones are paired already (the desktop then keeps the request waiting so the user can revoke one and approve again); `NOT_FOUND` for an
  unknown, revoked, desktop or other-account id. Records a `device_paired` event.
* `GET /v1/devices[?include_revoked=true]` -> `{"devices":[...]}` (`online` = has a live relay socket now).
* `PATCH /v1/devices/{id}` `{"name"}` -> `{"ok":true}`.
* `DELETE /v1/devices/{id}` -> `{"revoked":true,"id"}`. Idempotent. Sets `revoked_at`, deletes the device's push tokens, destroys its
  open offers and closes its live sockets and sessions immediately (WebSocket close 4004; peers get CLOSE `REVOKED`); measured well
  under the 5 s target. A newly revoked phone also sends the account's desktop the phone-removed notice (1.3). A revoked key can
  never log in or be enrolled again.

### 2.6 Pairing offers (bearer, terms accepted)

* `POST /v1/offers` `{"desktop_device_id","psk_hash","short_code"?:bool}` -> `{"pair_id","expires_at","ttl_secs":300,"short_code"?}`.
  `psk_hash` = 32 bytes (`PairingOffer::psk_hash`, base64url); the relay never sees the psk. With `short_code:true` the relay returns a
  10-symbol code once (alphabet of `pm-remote-proto`, hash stored only). A desktop has one live offer: a new one destroys the previous
  unused one. Limit: 10 offers per account per hour.
* `POST /v1/offers/lookup` `{"pair_id"}` or `{"short_code"}` (case, spaces and dashes ignored) -> `{"pair_id","expires_at",
  "desktop_device_id","desktop_name","desktop_ed25519_pub","desktop_x25519_pub"}`. Short-code lookups are limited to 5 per offer (6th:
  `429`, `details.scope = "offer"`) and 30 per account per hour. Another account's offer is indistinguishable from an unknown one.
* `DELETE /v1/offers/{pair_id}` -> `{"ok":true}` (cancel).

Offer rules: single use (spent by the desktop's first ACCEPT), 5 minutes, destroyed after 5 failed OPEN attempts (a cross-account OPEN or
a desktop CLOSE before ACCEPT each count one).

### 2.7 Account (bearer; not blocked by unaccepted terms)

* `GET /v1/account` -> `{"id","email","github_linked","created_at","terms_version","terms_accepted_at","current_terms_version","terms_required"}`.
* `GET /v1/account/export` -> `{"format":"polymind-relay-export-v1","exported_at","account","terms_history":[{version,accepted_at}],"devices","security_events"}`.
* `GET /v1/account/events` -> `{"events":[{kind,detail,ip,at}]}` (latest 200; kinds: `account_created`, `sign_in`, `terms_accepted`,
  `device_added`, `device_paired`, `device_revoked`, `refresh_reuse`, `data_exported`).
* `DELETE /v1/account` -> `{"deleted":true}`. Deletes the account, devices, push tokens, sessions, terms history, offers and events at once
  and closes the account's live sockets (WebSocket close 4010 `ACCOUNT_DELETED`: drop all relay state).

### 2.8 Operations

`GET /healthz` -> `{"status":"ok","version"}` (`503` if the database is unreachable). `GET /metrics` (Prometheus text, counts only) answers
only to a loopback peer without `CF-Connecting-IP`. `relay healthcheck` (no curl in the image) does the same check on the local listener.
Retention: security events 90 days; their IP is kept 7 days, then truncated to /24 (IPv4) or /48 (IPv6); expired sign-in requests, offers
and tokens are purged hourly; revoked devices are deleted after 90 days; phones that never paired are deleted after 15 minutes (2.5).

### 2.9 WebSocket `GET /v1/ws?role=desktop|phone` (relay-owned payloads of the frame contract in section 1)

A browser upgrade must carry an allowed `Origin`; native clients send none. At most 5 unauthenticated sockets per IP and 20 live sockets per
account. Sequence:

1. Relay sends `HELLO` (sid zero) with payload = 32 random bytes (the nonce).
2. Client sends `AUTH` (sid zero) within 30 s, payload = `device_id (16 raw bytes) || signature (64 bytes)`, the signature from
   `pm_remote_proto::auth` (`sign_hello(role, nonce)`, `d` for desktop, `p` for phone). The device kind must match the role.
3. Success: relay sends `AUTH` (sid zero) with the single payload byte `0x01`. Failure: WebSocket close with a stable reason:

| WS close code | reason text | Meaning |
|---------------|-------------|---------|
| 4000 | `PROTOCOL` | bad frame, wrong direction, text frame, oversized frame (also 1009 from the transport) |
| 4001 | `UNAUTHORIZED` | unknown device, bad signature, wrong role, suspended account |
| 4002 | `TIMEOUT` | no AUTH in 30 s, PONG missed (10 s), 90 s silence, phone socket without a session for 30 s |
| 4003 | `TERMS_REQUIRED` | current terms not accepted |
| 4004 | `DEVICE_REVOKED` | device revoked (only a holder of the key learns this) |
| 4008 | `RATE_LIMITED` | socket-level flood or account socket cap |
| 4009 | `REPLACED` | a newer connection of the same desktop took over |
| 4010 | `ACCOUNT_DELETED` | account deleted |
| 1001 | `GOING_AWAY` | relay shutting down; reconnect with backoff and jitter |
| 1013 | `OVERLOADED` | relay could not keep up |

4. **Phone OPEN** (sid chosen by the phone, 16 random bytes): payload = `[target_kind u8][target 16 raw bytes][Noise message 1 (>= 1 byte)]`.
   `target_kind 0` = desktop device id (reconnect, IK); `target_kind 1` = `pair_id` (pairing, XXpsk3 or XX). The relay checks: phone and
   desktop in the same account, neither revoked, desktop online, sid unused, offer valid (kind 1), at most 8 sessions per desktop and 4 per phone
   socket. It forwards the **identical frame** to the desktop (the desktop sees `target_kind` and the id, so it can pick the psk of the pair).
   Refusals come back to the phone as `CLOSE(sid)` with `NOT_FOUND` (offline, other account, bad offer), `RATE_LIMITED` (caps), `PROTOCOL`.
5. **Desktop ACCEPT** (same sid, Noise message 2) is forwarded to the phone; for a pairing offer it spends the offer. A desktop `CLOSE` before
   ACCEPT is forwarded and counts as a failed OPEN. After ACCEPT, `DATA` flows both ways; `DATA` before ACCEPT, from a socket outside the session, or for an
   unknown sid is refused (`CLOSE` `PROTOCOL` / `NOT_FOUND`). `CLOSE` from either side ends the session and is forwarded.
6. When a socket disappears the relay sends `CLOSE` to its peers: `REVOKED` if it was revoked, `NOT_FOUND` for a vanished desktop, `NORMAL` for a phone.
7. Relay `PING` every 30 s (empty payload); answer with `PONG` echoing the payload within 10 s. A client may also send `PING`; the relay answers `PONG`.
8. Per session: 1 MiB queue per direction (overflow closes the session with `OVERLOADED`: clients must window their sends, about 16 frames of 60 KB in
   flight), 20 frames/s sustained with bursts of 100 (excess closes the session with `RATE_LIMITED`), 90 s without DATA closes it with `TIMEOUT`.
   Frames are at most 64 KiB including the header.
9. `PUSH_HINT` (desktop only, JSON object, at most 1 KiB) is validated and dropped in Phase 1 (push delivery is Phase 2).

The relay never inspects `OPEN`/`ACCEPT`/`DATA` Noise bytes and stores none of them.

### 2.10 Relay configuration (environment)

`PM_RELAY_LISTEN` (default `0.0.0.0:8080`), `PM_RELAY_DB_PATH` (`/data/relay.db`), `PM_RELAY_PUBLIC_URL`, `PM_RELAY_ALLOWED_ORIGINS`,
`PM_RELAY_TERMS_VERSION`, `PM_RELAY_GITHUB_CLIENT_ID` (public id only), `PM_RELAY_SMTP_HOST` / `_PORT` (465 implicit TLS, 587 STARTTLS) / `_USER` /
`_FROM` / `_FROM_NAME` / `_TLS`, `PM_RELAY_SMTP_PASSWORD_FILE` (or `SMTP_PASSWORD_FILE`; a file path, never the value), `PM_RELAY_MAIL_BUDGET_PER_HOUR` (60),
`PM_RELAY_UNPAIRED_PHONE_TTL_SECS` (900).
Subcommands: `relay serve`, `relay healthcheck`, `relay send-test-mail <address>`.

## 3. `polymind.remote.*` methods, `RemoteControl` trait, `UiServer::attach_remote`

Owner: piece C (`crates/pm-ui-server`: `src/remote.rs` types and trait, `src/remote_fake.rs`, `src/methods/feat_access/remote.rs`). Consumers: D
(`pm-remote` implements the trait and feeds sessions in), F (Access page calls the methods). JSON is camelCase, enum values are lowercase
snake_case, times are Unix milliseconds unless the name says `Secs`. Everything in this section is reachable by the **local principal only**
(a phone gets `REMOTE_METHOD_DENIED`, `reason: "never_remote"`, and the methods are not advertised to it).

### 3.1 Wiring (for D)

```rust
use pm_ui_server::{UiServer, RemoteControl, FrameIo, ChannelIo, ChannelPeer, Principal, RemoteEvents};
use pm_remote_proto::{DeviceGrant, Scope};

server.attach_remote(Arc::new(my_remote));            // once, any time after UiServer::new (before or after start)

// one phone session, after the Noise handshake and the device-store lookup:
let (io, peer) = ChannelIo::pair(256);                // bounded text-frame queues, 256 frames each way
let principal = Principal::device(device_id_hex, device_name, DeviceGrant::new(scope, approve_dangerous));
let done = server.serve_session(Box::new(io), principal);   // Future<Output=()>; spawn it. Needs `start()` to have run.
// phone -> desktop: peer.inbound.send(json_text).await     (one reassembled gateway message per call)
// desktop -> phone: while let Some(json_text) = peer.outbound.recv().await { seal + send }
// when `outbound` yields None the session is over: peer.close_reason() = Some((code, reason)); send CLOSE (1013 -> OVERLOADED)
```

* The server speaks the unchanged flow inside the tunnel: it sends the `connect.challenge` event first; the phone answers with a `connect`
  request; the server answers `hello-ok`. For a device principal `connect.params.auth.token` is **ignored** (authentication happened in Noise);
  `minProtocol` / `maxProtocol` are still checked.
* `hello-ok` for a device: `snapshot.stateDir`, `snapshot.configPath`, `snapshot.bindHost` are `""`; `auth.method = "device"`,
  `auth.role = "operator"`, `auth.roleAllowsAdmin = false`, `auth.scopes` = `["operator.read"]` (read), `+ "operator.write"` (chat), `+ "operator.approvals"`
  (approve, full); `features.methods` = only the methods this device may call (section 4), `features.events` = only the events it receives.
* Device sessions do not count against the 16 local connections; they have their own cap of 8 (`MAX_PHONE_SESSIONS_PER_DESKTOP`); a ninth is closed with 1013.
* A frame over 8 MiB from the phone closes the session (1009). The session shows up in the Devices page list with label `"<name> (via relay)"`, `mode: "remote"`,
  `deviceId` = the device id.
* `serve_session` ends when: the phone sends nothing for 30 minutes (D's own idle rules are shorter), the outbound queue is full (1013), more than 10 failed
  `approval.resolve` calls (1008), the Devices page removes it, or `outbound`/`inbound` is dropped. To end it from D (revoke, sign-out): drop `peer.inbound`.
* `RemoteEvents` (given to `RemoteControl::bind`) has `changed(what)` and `changed_with(what, extra_json_object)`; both emit `polymind.remote.changed`.
* The server keeps the live grant check: before every request of a session it asks `RemoteControl::live_grant(device_id)`; `Some(grant)` replaces the
  scope the session started with, so `devices.setScope` applies at once without reconnecting.
* `UiServer::set_remote_confirm_timeout(Duration)` changes the 2-minute desktop-confirmation timeout (tests). `UiServer::ctx()` returns the shared `Arc<UiCtx>`;
  `UiCtx::remote()` returns the attached `Arc<dyn RemoteControl>` (the `NullRemote` until one is attached).

### 3.2 `RemoteControl` trait (crate `pm-ui-server`, async, object safe)

```rust
#[async_trait] pub trait RemoteControl: Send + Sync {
    fn bind(&self, events: RemoteEvents) {}                                  // called by attach_remote
    async fn status(&self) -> RemoteStatus;
    async fn sign_in_start(&self, req: SignInStart) -> RemoteResult<SignInPrompt>;
    async fn sign_in_verify(&self, request_id: &str, code: &str) -> RemoteResult<()>;   // email code
    async fn sign_in_poll(&self, request_id: &str) -> RemoteResult<SignInPoll>;
    async fn sign_in_cancel(&self, request_id: &str) -> RemoteResult<()>;
    async fn sign_out(&self) -> RemoteResult<()>;
    async fn accept_terms(&self) -> RemoteResult<()>;
    async fn account_export(&self) -> RemoteResult<serde_json::Value>        { Err(unavailable) }   // default
    async fn account_delete(&self) -> RemoteResult<()>                       { Err(unavailable) }   // default
    async fn settings(&self) -> RemoteResult<RemoteSettings>;
    async fn update_settings(&self, patch: RemoteSettingsPatch) -> RemoteResult<RemoteSettings>;
    async fn list_devices(&self) -> RemoteResult<Vec<RemoteDevice>>;
    async fn revoke_device(&self, id: &str) -> RemoteResult<()>;
    async fn set_device_grant(&self, id: &str, grant: DeviceGrant) -> RemoteResult<RemoteDevice>;
    async fn rename_device(&self, id: &str, name: &str) -> RemoteResult<RemoteDevice>;
    async fn pairing_start(&self, mode: PairMode) -> RemoteResult<PairingOffer>;
    async fn pairing_status(&self, pair_id: &str) -> RemoteResult<PairingStatus>;
    async fn pairing_approve(&self, pair_id: &str, grant: DeviceGrant, name: Option<String>) -> RemoteResult<RemoteDevice>;
    async fn pairing_deny(&self, pair_id: &str) -> RemoteResult<()>;
    async fn pairing_cancel(&self, pair_id: &str) -> RemoteResult<()>;
    async fn audit_list(&self, limit: usize, before: Option<i64>) -> RemoteResult<Vec<RemoteAuditEntry>>;
    // hooks called by the gateway; synchronous, must not block:
    fn record_audit(&self, rec: AuditRecord) {}          // store one row; events listed under 3.4
    fn notify(&self, kind: &str) {}                      // push hint, kind = "approval" (never content)
    fn live_grant(&self, device_id: &str) -> Option<DeviceGrant> { None }
}
pub struct RemoteError { pub code: String, pub message: String }   // code from `pm_ui_server::remote::codes`
```

`NullRemote` (the default): `status` = `RemoteStatus::default()` (`available:false`), `settings` = defaults, `list_devices` / `audit_list` = empty,
every mutation = `REMOTE_UNAVAILABLE`. `FakeRemote` (`pm_ui_server::FakeRemote`, scripted): see 3.6.

`RemoteError` codes (RPC: `error.code` is `UNAVAILABLE` for `REMOTE_UNAVAILABLE` / `REMOTE_RELAY_ERROR`, else `INVALID_REQUEST`; **`error.details.code` is always
the stable string**; match on it): `REMOTE_UNAVAILABLE`, `REMOTE_NOT_SIGNED_IN`, `REMOTE_TERMS_REQUIRED`, `REMOTE_DEVICE_NOT_FOUND`, `REMOTE_PAIRING_NOT_FOUND`,
`REMOTE_LIMIT_REACHED`, `REMOTE_BAD_REQUEST`, `REMOTE_RELAY_ERROR` (relay code in the message). `error.details` is `{code, reason, relayCode?}`:
`relayCode` is the relay's own code (section 2.1, for example `CODE_INVALID`) when the error came from the relay. `error.message` / `reason` are English
diagnostics for logs, never for display: the UI maps `relayCode`, then `code`, to its own translated sentences.

### 3.3 RPC methods (local principal only)

Request params -> result. A mutation that succeeds also emits `polymind.remote.changed`.

| Method | Params | Result |
|--------|--------|--------|
| `polymind.remote.status` | none | `RemoteStatus` + `pendingConfirmations: n` |
| `polymind.remote.signIn.start` | `{method:"github"\|"email", email?, acceptTerms?: bool}` | `SignInPrompt` |
| `polymind.remote.signIn.verify` | `{requestId, code}` (email) | `{ok:true}` |
| `polymind.remote.signIn.poll` | `{requestId}` | `SignInPoll` |
| `polymind.remote.signIn.cancel` | `{requestId}` | `{ok:true}` |
| `polymind.remote.signOut` | none | `{ok:true}` |
| `polymind.remote.terms.accept` | none | `{ok:true}` |
| `polymind.remote.account.export` | none | `{export: <relay export JSON>}` |
| `polymind.remote.account.delete` | `{confirm:true}` (required) | `{ok:true}` |
| `polymind.remote.settings.get` | none | `{settings: RemoteSettings}` |
| `polymind.remote.settings.set` | any of `{enabled, deviceName, relayUrl, closeToTray, keepAwake}` (unknown keys rejected) | `{settings}` |
| `polymind.remote.devices.list` | none | `{devices: RemoteDevice[]}` |
| `polymind.remote.devices.revoke` | `{id}` | `{ok:true}` |
| `polymind.remote.devices.setScope` | `{id, scope:"read"\|"chat"\|"approve"\|"full", approveDangerous?: bool}` (flag omitted = unchanged) | `{device}` |
| `polymind.remote.devices.rename` | `{id, name}` (1 to 64 characters, name rule below) | `{device}` |
| `polymind.remote.pairing.start` | `{mode?: "qr"\|"short_code"}` (default `qr`) | `{offer: PairingOffer}` |
| `polymind.remote.pairing.status` | `{pairId}` | `{pairing: PairingStatus}` |
| `polymind.remote.pairing.approve` | `{pairId, scope?: default "chat", approveDangerous?: default false, name?}` | `{device}` |
| `polymind.remote.pairing.deny` | `{pairId}` | `{ok:true}` |
| `polymind.remote.pairing.cancel` | `{pairId}` | `{ok:true}` |
| `polymind.remote.audit.list` | `{limit?: 1..200 default 50, before?: id}` | `{entries: RemoteAuditEntry[]}` newest first |
| `polymind.remote.pendingConfirmations` | none | `{confirmations: Confirmation[]}` oldest first |
| `polymind.remote.confirmApproval` | `{approvalId, confirm: bool}` | `{applied:true, approval}` (same shape as `approval.resolve`) when `confirm:true`, `{declined:true}` otherwise |

Name rule (phones, computers and screen labels; `pm_remote_proto::names`, the UI copy is `apps/ui/ui/src/lib/name-rule.ts`): every letter and emoji
is allowed. Control characters, line separators, bidi marks and invisible characters are refused; joiners are allowed only where a script or an emoji needs
them. A missing or wrong field in any method above fails with `REMOTE_BAD_REQUEST`.

Types (all fields always present; `null` = none):

* `RemoteStatus {available, signedIn, account:{label,provider:"github"|"email"}|null, enabled, link:"off"|"connecting"|"connected"|"error", linkError, lastConnectedMs,
  relayUrl, deviceName, desktopDeviceId, termsRequired, termsVersion, phonesOnline, phonesTotal}`
* `SignInPrompt {requestId, method, userCode, verificationUri, expiresInSecs, intervalSecs, message}`;
  `SignInPoll {status:"pending"|"slow_down"|"approved"|"denied"|"expired"|"terms_required"|"failed", intervalSecs, error}`
* `RemoteDevice {id, name, scope, approveDangerous, createdMs, lastSeenMs, online}`
* `PairingOffer {pairId, url, shortCode, expiresAtMs, ttlSecs}` (`url` is the QR payload, a secret: do not log it);
  `PairingStatus {pairId, state:"waiting"|"connecting"|"needs_approval"|"approved"|"denied"|"expired"|"cancelled"|"failed", expiresAtMs, candidate:{name,comparisonNumber}|null, device|null}`
  (`comparisonNumber` is set in both modes, section 1.4). `linkError` is a stable code (`LIMIT_REACHED`, `DEVICE_REVOKED`, `UNAUTHORIZED`, `REPLACED`, ...), shown translated.
  `lastConnectedMs`: while `link` is `connected`, when this connection came up; otherwise when the link was last up (null = never).
* `RemoteSettings {enabled, deviceName, relayUrl, closeToTray, keepAwake}`
* `RemoteAuditEntry {id, tsMs, deviceId, deviceName, event, method, approvalId}`; `event` in: `connected`, `disconnected`, `method_denied`, `rate_limited`,
  `approval_resolved_remote`, `approval_dangerous_remote` (a phone with `approveDangerous` allowed a dangerous action at once),
  `approval_needs_confirm`, `approval_confirmed`, `approval_declined`, `approval_confirm_expired`,
  `approval_confirm_closed` (the request ended without an answer to it: the chat was stopped, the approval was answered elsewhere, or the phone lost its access),
  `scope_changed`, `paired`, `revoked`. The gateway records all but the last three (through `record_audit`); D records `scope_changed`, `paired`, `revoked`.
* `Confirmation {approvalId, kind:"exec"|"plugin", deviceId, deviceName, decision:"allow-once"|"allow-always", summary, detail, cwd, toolName, agentId, sessionKey,
  risk:"dangerous", requestedAtMs, expiresAtMs}`. `detail` is always a string (empty when the tool has no preview); `summary` falls back to the tool name.
  Clients still treat a `null` detail as empty.

### 3.4 Events (local principal only; never sent to a phone)

* `polymind.remote.changed` `{what:"status"|"devices"|"pairing"|"audit"|"settings", ts, pairId?}`: content free, the page re-reads. Emitted by the RPC layer after
  each successful mutation and by D through `RemoteEvents` for anything that happens on its own (phone connects, link state, pairing offer scanned: `what:"pairing", pairId`).
* `polymind.remote.confirmation` `{approvalId, state:"pending"|"confirmed"|"declined"|"expired"|"closed", ts, confirmation?: Confirmation}`: `pending` carries the
  full `confirmation` so the desktop can open the dialog at once; the other states close it (`closed` = the approval was answered or cancelled another way).
  Both events are in `hello-ok.features.events` for the local principal only.

### 3.5 Dangerous approvals from a phone (what C implements, what D and E may rely on)

1. `approval.resolve` needs scope `approve` or `full`; below that: `REMOTE_METHOD_DENIED` (`reason:"scope"`, `requiredScope:"approve"`).
2. A **deny** decision always applies at once. An **allow** (`allow-once` / `allow-always`) of an approval whose risk is Dangerous (event severity `critical`, exec `risk: "dangerous"`)
   from a device **without** `approveDangerous` does not touch the engine: it creates a desktop confirmation and the call fails with `error.code = "REMOTE_NEEDS_DESKTOP_CONFIRM"`
   (`details.code` the same, `details.expiresAtMs`). Retrying the call does not create a second confirmation. The approval stays pending in `exec/plugin.approval.list`.
3. The desktop gets `polymind.remote.confirmation` (`pending`), lists it with `polymind.remote.pendingConfirmations`, and answers with `polymind.remote.confirmApproval`.
   Confirm applies the phone's decision to the engine; decline answers the engine with deny. **No answer within 2 minutes = deny** (`expired`). Whatever the outcome, the phone
   sees the normal `exec/plugin.approval.resolved` event. If the desktop answers the approval itself with `approval.resolve`, the confirmation closes (`closed`).
4. With `approveDangerous` on the device the phone's allow applies at once; the audit row is `approval_dangerous_remote` (a deny is `approval_resolved_remote`).
   The flag can only be set by `devices.setScope` / `pairing.approve`, which are local only.
   A phone that may no longer ask cannot be confirmed: sign-out, switching remote access off, deleting the account and lowering the phone's scope below `approve`
   decline its waiting requests, and `confirmApproval` checks the phone's access again before it applies an allow.
5. `REMOTE_NEEDS_DESKTOP_CONFIRM` is not counted as a failed approval (the 10-failure session close does not apply to it).

### 3.6 `FakeRemote` (tests and `ui_dev --demo`)

`FakeRemote::new()`: signed in as `demo@example.com` (GitHub), link `connected`, two phones (`Pixel 8` read-only-ish `chat`, `iPhone 15` `approve`; one online), seeded audit entries.
`FakeRemote::signed_out()`: starts signed out; `signIn.start` (github) returns code `WDJB-MJHT`, `poll` answers `pending`, `pending`, then `approved` and the status becomes signed in.
`pairing.start` returns an offer with a fake QR link (`https://polymind-app.agotasoft.com/p#...`, not a real secret) and, in `short_code` mode, `ABCDE-FGHJK`; each `pairing.status`
call advances `waiting` -> `connecting` -> `needs_approval` (candidate `New phone`, comparison number `482915` in both modes); `approve` adds the device. Audit rows reported through `record_audit` are
appended and readable with `audit.list`, and `FakeRemote::audit_events()` returns them for tests. Mutations emit `polymind.remote.changed` through the bound `RemoteEvents`.
Ui_dev: `cargo run -p pm-ui-server --example ui_dev -- --demo` attaches `FakeRemote::new()` and a scripted demo phone session (`iPhone 15`, scope `approve`,
no dangerous approvals): type "Clean the build folder" (or "build klasörünü temizle") in a demo chat; the agent asks for the dangerous no-op tool `demo_cleanup`,
the demo phone allows it 1.5 s later and the desktop confirmation dialog opens. `PM_DEMO_LANG=tr` gives the demo update Turkish release notes.

## 4. Scope names and method classification

Owner: piece C (`crates/pm-ui-server/src/policy.rs`, the table `TABLE` and `classify`); reviewed by A. Scope names and the `approveDangerous` flag are fixed in section 1.6
(`pm_remote_proto::{Scope, DeviceGrant}`, `read < chat < approve < full`).

### 4.1 Principals

`Principal::Local` (the loopback token; unrestricted, behaviour unchanged) and `Principal::Device { id, name, scope, approve_dangerous }`. A device principal is checked on **every**
request: first the connection loop's rate limit (30 requests per second sustained, burst 200 per session; over it the request fails with `REMOTE_RATE_LIMITED`,
`retryable: true` and `retryAfterMs`, the session stays open and one `rate_limited` audit row is written per 10 s), then `methods::dispatch_as` calls `policy::authorize` before any handler runs.

### 4.2 Rule

Allow-list. `policy::classify(method)` returns a class, or `None`; **`None` is denied for every scope**. The unit test `every_advertised_method_is_classified` fails when a method
in `advertised_methods()` has no entry, and `no_scope_can_call_the_never_remote_list` pins the never list. Denials are `error.code = "REMOTE_METHOD_DENIED"` with
`details {code, reason: "unclassified" | "never_remote" | "scope" | "param_permission_mode" | "param_retry" | "param_cwd", method, class?, requiredScope?}` and one `method_denied` audit row.

| Class (`details.class`) | Minimum scope | Examples |
|-------------------------|---------------|----------|
| `read.chat` | read | `chat.history`, `sessions.list`, `models.list`, `users.self`, `projects.list`, `tools.catalog`, `channels.status` |
| `read.automation` | read | `cron.list/get/status/runs/history/listSuspended`, `polymind.council.runs/run.get/...`, `polymind.workers.list` |
| `read.files` | read | `polymind.ide.tree/file.read/search/git.*`, `polymind.portals.list/read`, `sessions.files.*` |
| `approvals.list` | read | `exec.approval.list`, `plugin.approval.list`, `openclaw.approval.list`, `exec.approvals.get`, `exec.approval.grants.list`, `approval.history`, `approval.get` |
| `chat` | chat | `chat.send`, `chat.abort`, `sessions.abort/create/patch/fork`, `users.prefs.set`, `users.setDisplayName` |
| `approve` | approve | `approval.resolve` (dangerous allows: see 3.5) |
| `stop` | approve | `polymind.council.abort`, `polymind.workers.stop` |
| `write.runs` | full | `sessions.delete`, `sessions.reset`, `sessions.groups.create/rename/delete/put`, `projects.remove/rename`, `polymind.council.discuss/execute/history.resume`, `cron.run`, `cron.acknowledgeFailure`, `polymind.ide.reviewed.set`, `polymind.ide.checkpoint.take` |
| `write.files` | full | `polymind.ide.file.write/create/rename/delete`, `polymind.ide.trash.restore`, `polymind.ide.git.discard`, `polymind.portals.export/delete` (content over 2 MiB: `REMOTE_WRITE_TOO_LARGE`) |
| `never` | nobody | everything below |

Never remote, any scope, any flag: `polymind.secrets.*`, `polymind.keys.*`, `models.auth*`, `models.probe`, `polymind.access.*`, `polymind.providers.*`, `polymind.ide.terminal.*`,
`polymind.ide.openIn*`, `polymind.system.*`, `polymind.files.*`, `polymind.projects.*`, `fs.listDir`, `cron.add/update/remove`, `polymind.channels.*`, `channels.*` (except the read-only
`channels.status`), `polymind.mcp.*`, `mcp.*`, `polymind.roles.*`, `polymind.labs.*`, `polymind.templates.*`, `polymind.models.*`, `polymind.routing.*`, `polymind.aliases.*`,
`polymind.autoApprove.*`, `polymind.mode.*`, `exec.approval.grants.revoke`, `projects.register`, `config.*`, `polymind.update.*`, `polymind.infra.*`, `polymind.debug.*`, `logs.*`,
`diagnostics.*`, `users.github.*`, `tools.github.*`, `polymind.github.*`, **`polymind.remote.*`**, and the v1 not-exposed areas (calendar, meetings, memory, knowledge, media, local models,
skills, studio, talk, tts, transcripts, checkpoints, worktrees, usage, themes, ...). Full list: `TABLE` in `policy.rs` (first match wins; trailing `*` = prefix).
Deviation from the design table: `projects.register` is never remote (a phone must not widen the "registered projects only" file boundary).

Parameter rules (allowed methods, refused for devices of every scope; nothing of the call is applied):

* `permissionMode` in `sessions.patch` and `sessions.create` (`reason:"param_permission_mode"`): the approval policy of a session is changed on the computer only.
  In `sessions.patch` `null` is refused too: it takes the chat's own rules off, and the global ones may allow more. In `sessions.create` `null` means "left out" and is allowed.
* `retryMessageId` in `chat.send` (`reason:"param_retry"`): a retry in place removes the later messages of the chat for good. `null` means "left out" and is allowed.
  A phone sends the text as a new message instead.
* `cwd` and `workspaceDir` in `sessions.create` (`reason:"param_cwd"`): a phone starts sessions in a registered project (`projectId`) or the default place. `null` means "left out".

### 4.3 What a device sees

`hello-ok.features.methods` = `policy::advertised_for(principal, advertised_methods())` (only methods the scope may call; the `polymind.remote.*` methods are never in it)
plus `polymind.window.setLanguage`, which the connection answers itself for every scope (it changes only that connection's language).
Events delivered to a device: `connect.challenge`, `tick`, `chat`, `agent`, `session.message`, `sessions.changed`, `exec.approval.requested|resolved`, `plugin.approval.requested|resolved`,
`polymind.council.event`, `chat.metadata.changed`, `agent.identity.changed`, `users.prefs.changed`, `health`, `shutdown`. Everything else (`config.changed`, `presence`,
`polymind.accounts.changed`, `polymind.mcp.status`, `polymind.remote.*`, ...) is dropped for devices.
