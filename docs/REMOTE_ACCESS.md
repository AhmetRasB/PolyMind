# Remote access: control Polymind from a phone

Status (2026-12-22): Phase 0 and Phase 1 are built: the relay (`crates/pm-relay`, with GitHub and email-code sign-in),
the shared protocol (`crates/pm-remote-proto`), the desktop link (`crates/pm-remote`), the Remote access card on the Access
page (sign-in, link on/off, tray and keep-awake settings, QR and short-code pairing, per-phone scopes, revoke, data export and
account deletion), the desktop confirmation for dangerous approvals, and the phone client (`apps/ui/ui/src/remote`, built with
`pnpm build:remote` in `apps/ui/ui`, output `apps/ui/dist/remote-ui`). Not built yet: push notifications (Phase 2), the native iOS app (Phase 3)
and the self-hosting guide (Phase 4). The rest of this file is the original design and is kept as the reference.
Scope: a small hosted relay under `agotasoft.com`, a phone client (PWA now, native iOS later), and the desktop changes that
connect them.

## Ozet (Turkce)

1. Telefon (PWA, sonra iOS) evdeki/ofisteki Polymind masaustune internet uzerinden baglanir; router ayari gerekmez.
2. Masaustu relay'e DISARI dogru bir WSS baglantisi acar; telefon da relay'e baglanir; relay sadece sifreli paketleri yonlendirir.
3. Sohbet icerigi, dosyalar ve onaylar uctan uca sifrelidir (Noise protokolu); relay icerigi goremez. Saglayici API anahtarlari bilgisayardan hic cikmaz.
4. agotasoft.com sitesinde hesap/kayit yok: site sadece "okudum, kabul ediyorum" (sartlar) sayfasidir. Giris Polymind uygulamasinin icinde yapilir (GitHub veya e-posta baglantisi).
5. Giris SADECE bulut ozellikleri icin gerekir ve istege baglidir; giris yapmayan kullanici Polymind'i tamamen yerel kullanmaya devam eder.
6. Telefon eslestirme: masaustunde QR kod; her telefonun kendi anahtari ve yetkisi (okuma / sohbet / onay / tam; varsayilan sohbet; tehlikeli onaylar masaustunde ikinci onay ister) vardir, tek tikla iptal edilir.
7. Bildirimler icerik tasimaz: sadece "onay bekliyor". PWA icin Web Push, iOS icin APNs (Apple team id JNAH2FUTH5; anahtari kullanici elle olusturur).
8. Relay kucuk, MIT lisansli bir Rust (axum) servisidir; SQLite kullanir; VDS'te Docker Compose projesi olarak, Cloudflare Tunnel arkasinda calisir; herkes kendi sunucusunda calistirabilir.
9. Relay cokerse masaustu yerelde aynen calisir; sadece uzaktan erisim durur.
10. Asamalar: 0 Telegram kanali kontrolu, 1 relay+eslestirme+PWA, 2 push, 3 iOS uygulamasi, 4 self-host belgeleri. Giris: GitHub (device flow) ve e-posta kodu (mevcut agotasoft.com posta hosting'i uzerinden SMTP); yedekleme simdilik kapsam disi; hukuki taslaklar docs/legal/ altinda.

## Decisions taken (by the user, 2026-12-21)

| # | Topic | Decision |
|---|-------|----------|
| T1 | Hostnames | Single-level names only, no paid certificates or services: `polymind-relay.agotasoft.com` (WSS + API) and `polymind-app.agotasoft.com` (PWA). Cloudflare Tunnel on the existing VDS tunnel. No Cloudflare Access in front of the relay or the PWA. WAF rate rules are allowed. The relay sends an app-level ping every 30 s (Cloudflare idles WebSockets at about 100 s); the client answers with a pong and reconnects with backoff. |
| T2 | Deployment | Separate Compose project `polymind-relay`: non-root, read-only rootfs, `cap_drop: [ALL]`, `no-new-privileges`, `cpus: 1.0`, `mem_limit: 512m`, `pids_limit: 256`. Relay on `127.0.0.1:8100`, static PWA on `127.0.0.1:8101`, SQLite (WAL) in a named volume. Image tag = git SHA, built by the existing Forgejo runner; rollback = previous tag; migrations stay backward compatible. |
| T3 | Accounts | Identity lives inside the relay (its own user table). GitHub sign-in by OAuth device flow (no client secret), the OAuth app owned by the GitHub organization `https://github.com/AgotaSoft` (manual steps in section 3). Email sign-in by magic link / one-time code sent by authenticated SMTP submission (host `mail.agotasoft.com`, port 465 implicit TLS preferred, 587 STARTTLS as alternative; both verified reachable from the VDS) through the existing agotasoft.com mail hosting, sender `info@agotasoft.com`, display name "Polymind" (SPF and DKIM already aligned; no DNS change, no mail server on the VDS). Sending sits behind a `Mailer` trait: SMTP now, a transactional provider such as Brevo later, self-hosted Postfix only as a documented fallback. Terms acceptance is recorded with version and timestamp. |
| T4 | Remote safety (hard requirement) | Default scope of a new phone is read/chat (`chat`). A dangerous tool approval requested from a remote device needs a SECOND confirmation on the desktop, or the explicit per-device flag "approve dangerous" (default off). See section 5. |
| T5 | Backups | Out of scope for now. Known gap: if the VDS volume is lost, accounts and device lists are lost and users sign in and re-pair again (no chat content is affected). Later plan, one line: a nightly SQLite `.backup` file, encrypted with `age`, copied to an off-box target. |
| T6 | KVKK and terms | Draft Turkish privacy notice and terms outline are appendix files: `docs/legal/PRIVACY_TR.md` and `docs/legal/TERMS_TR.md`. Both are drafts that need legal review and the controller details filled in by Ahmet. |

Carried from the earlier proposal (accepted by default, no objection recorded): no passwords; passkeys later; the account
store is standalone and the website has no sign-up or session; the relay and the shared protocol crate are MIT and live in
this repository (`crates/pm-relay`, `crates/pm-remote-proto`).

### Still open (small, none blocks Phase 1a)

| # | Question | Recommendation | Needed by |
|---|----------|----------------|-----------|
| O1 | iOS bundle id and APNs key | Bundle id `dev.polymind.mobile`; the user creates the APNs `.p8` key by hand (team id JNAH2FUTH5) | Phase 2 (native) / 3 |
| O2 | Close-to-tray and keep-awake | Add both as settings, because closing the app today stops everything | Phase 1a |
| O3 | Dependency licence check for the MIT promise | Review `THIRD_PARTY_NOTICES.md` after the new crates land | Before first release |
| O4 | Mail hosting facts: the hourly send limit, the SMTP host and the login of `info@agotasoft.com`, and whether the VDS can reach it on 587 | Ask whoever manages the hosting; store the SMTP password as a Docker secret file | Before email sign-in ships |
| O5 | Legal review and controller details for the Turkish drafts | Fill the placeholders in the two legal files, have them reviewed | Before public launch |

## 1. Goals and non-goals

### Goals
- From a phone: chat with agents (stream replies, send text and photos), resolve approvals (exec and plugin), watch Council
  runs and automations (status, results), review files and diffs produced by agents (read first, edit only with `full`).
- Works behind NAT and CGNAT with no router change: both sides connect outward to the relay.
- Same UI on the phone: the existing UI (`apps/ui`) runs unchanged through a `RemoteTransport` (the gateway v4 JSON
  frames are tunnelled).
- End-to-end encrypted: the relay cannot read or alter content.
- Per-phone, revocable, scoped access (read / chat / approve / full, default `chat`) instead of the single shared local token.
- Optional cloud login: Polymind stays fully usable without any account.
- Small, self-hostable, open source (MIT, Rust, axum).

### Non-goals
- Hosting models, running agents in the cloud, or storing chat history on a server.
- Storing provider API keys, MCP secrets, or gateway API keys anywhere but the user's computer. They never enter the
  tunnel (see the deny-list in section 5).
- Billing, credits, plans, or usage metering in the product. Abuse is handled with plain rate limits and caps.
- Accounts on the marketing website. The website only shows the terms; it has no sign-up, sign-in, or session.
- Multi-user team features, shared workspaces, or remote desktop/screen streaming.
- A generic tunnel/VPN. The relay only carries paired Polymind traffic.
- Remote terminal (`polymind.ide.terminal.*`) in v1.

## 2. Architecture

```
                         +-------------------------------+
   Phone                 |  VDS (Docker, CF Tunnel)      |            Desktop (Polymind app)
 +-------------+  WSS    |  +-------------------------+  |   WSS    +-----------------------------+
 | PWA / iOS   |-------->|  | polymind-relay (axum)   |<-+----------| pm-remote: RemoteLink       |
 | RemoteSocket|<--------|  |  - router (sid -> pair) |  |  (out)   |  Noise endpoint, device     |
 | Noise (WASM)|  cipher |  |  - device registry      |  |          |  store, relay client        |
 +------+------+  text   |  |  - account service      |  |          |            |                |
        |                |  |  - push service         |  |          |            v                |
        | HTTPS          |  +------------+------------+  |          |  pm-ui-server (conn.rs)     |
        v                |               |               |          |   Principal::Device(scope)  |
polymind-app (static PWA) |            SQLite (WAL)        |          |   same gateway v4 frames    |
 (static PWA, own host)  +---------------|---------------+          +-----------------------------+
                                         |  HTTPS
                                         +--> APNs (iOS)   +--> Web Push services (VAPID)
```

Flow in words: the desktop dials out to the relay and stays connected. A phone dials the relay, names a desktop in its
own account, and both run a Noise handshake through the relay. After that every gateway frame is encrypted on one side
and decrypted on the other; the relay copies bytes and counts them.

### Where each part runs

| Part | Runs on | Notes |
|------|---------|-------|
| `polymind-relay` (router, registry, account service, push sender) | The existing VDS, one container in a new Compose project `polymind-relay` (`127.0.0.1:8100`), exposed through Cloudflare Tunnel | One binary (`crates/pm-relay`), MIT, built into one image. |
| Static PWA (`apps/ui` built in remote mode) | `polymind-app.agotasoft.com`, its own container (`127.0.0.1:8101`) behind the same Cloudflare Tunnel | Separate origin and deploy key from the relay so a relay bug cannot rewrite the web app (section 4 explains why this matters). |
| Marketing site + terms page | `polymind.agotasoft.com` (existing) | No accounts; the terms page is static text with a version number. |
| Desktop link (`pm-remote`) | The user's computer, inside the Polymind app | Outbound only. No listening port is added. |
| Push to phones | From the relay to APNs and Web Push endpoints | Payload carries no content. |

Recommendation: account service and push service are modules of the same relay binary (one process, one SQLite file).
Rejected: separate microservices (more to run for one person; no scaling need), serverless/edge (long-lived WebSockets
and open-source self-hosting both favour one plain binary), reusing the website backend (decided against by the user,
and it would couple release cycles).

### Domain proposal

| Host | Purpose |
|------|---------|
| `polymind-relay.agotasoft.com` | WSS endpoint `/v1/ws`, HTTPS API `/v1/*` (auth, devices, push registration), health `/healthz`. |
| `polymind-app.agotasoft.com` | The PWA (static, service worker, manifest). |
| `polymind.agotasoft.com/terms` | Terms page (static). |

Browser WebSocket upgrades to the relay must carry `Origin: https://polymind-app.agotasoft.com`; other origins are
refused (native clients send no Origin and authenticate with device keys).

## 3. Accounts and auth

### What the user decided
- No registration on the website. Sign-up and sign-in happen inside Polymind (and inside the PWA).
- Login is required only for cloud features (the relay now, other cloud features later), and is optional. A user who
  never signs in keeps full local Polymind: local chat, agents, Council, MCP, local API, Telegram/Discord/Slack channels.
- The terms text lives on the site (`polymind.agotasoft.com/terms`); the acceptance ("I have read and accept") is recorded by the account, with the terms version and a timestamp.

### Sign-in options

| Option | Verdict | One-line reason |
|--------|---------|-----------------|
| GitHub OAuth device flow | Chosen (primary) | Developers already have it; no password; the app already has a GitHub login pattern (`crates/pm-ui-server/src/github.rs`; the relay's own flow is separate). |
| Email magic link / one-time code (SMTP via existing mail hosting) | Chosen (second) | Covers non-GitHub users; no password storage. |
| Email + password (Argon2id) | Rejected for v1 | We would hold password hashes, need reset flows and breach monitoring for little gain. |
| Passkeys (WebAuthn) | Later add-on | Great UX but adds RP-ID and credential-store work; add after Phase 1 as a second factor or login method. |
| Google / Apple sign-in | Rejected for v1 | More OAuth apps to maintain; Apple needed only if the iOS app offers third-party login (it would, if we added Google; GitHub and email alone avoid the rule). Revisit for Phase 3. |

### GitHub OAuth app (manual steps for the user)
The app is owned by the GitHub organization `https://github.com/AgotaSoft` (not a personal account). The user does this once:
1. As an owner of the organization: GitHub > organization `AgotaSoft` > Settings > Developer settings > OAuth Apps > "New OAuth App".
2. Application name `Polymind`; Homepage URL `https://polymind.agotasoft.com`; description one line; Authorization callback URL `https://polymind-relay.agotasoft.com/v1/auth/github/unused` (GitHub requires the field; the device flow never uses it).
3. Tick "Enable Device Flow". Register the application. Optionally upload the Polymind logo.
4. Do NOT generate a client secret (the device flow does not need one; leaving none removes a secret to protect).
5. Copy the Client ID (it is public, not a secret) and give it to the relay as the setting `github.client_id` (env `PM_RELAY_GITHUB_CLIENT_ID`).

That Client ID is the only value needed. The relay asks GitHub for the scopes `read:user` and `user:email` only. It reads
the numeric GitHub id and the verified primary email, stores those two, and discards the GitHub access token immediately.
It must not reuse the coding-agent GitHub token of the app.

### In-app sign-in flow (desktop and iOS app)

Device-code flow. It needs no deep-link registration (fragile on Windows/Linux), works when the system's default browser
is on another machine, and also works in the iOS app. Rejected: loopback redirect on a random local port (another
listening socket plus a pre-registered redirect), and a login form inside the app's WebView (GitHub forbids embedded
user agents and credentials would be typed into an app-controlled surface).

Common first step: Settings > Access > Remote access > "Sign in". If this account has not accepted the current terms,
the app first shows the terms version with a link to the site text and a checkbox "I have read and accept". The client
sends `terms_version` in the start request. The account is created only with an accepted version; when the terms version
later changes, the relay answers `TERMS_REQUIRED` at the next sign-in or token refresh and the app shows the same
screen; until accepted the relay refuses to connect (local use is unaffected). Stored on the account: `terms_version`,
`accepted_at`, and the history.

GitHub path:
1. App: `POST /v1/auth/github/start {terms_version}`. The relay calls GitHub's device-code endpoint with its client id and returns GitHub's `user_code`, `verification_uri` (`https://github.com/login/device`), `interval`, and its own `request_id`.
2. The app opens the system browser at the verification URL and shows the code; the user approves in GitHub.
3. The relay polls GitHub (respecting `interval` and `slow_down`), reads the profile, creates or finds the account, discards the GitHub token.
4. The app polls `POST /v1/auth/poll {request_id}` and receives a session: access token (15 min) and rotating refresh token (30 days, single use, reuse revokes the family).

Email path:
1. App: `POST /v1/auth/email/start {email, terms_version}`. The relay always answers "if the address can receive mail, a message is on its way" (no account enumeration), and sends a message with an 8-digit one-time code and a link.
2. The user types the code in the app (preferred, works across devices) or opens the link, which lands on a relay page that confirms the pending request; the app's poll then completes.
3. Code: single use, 10 minutes, 5 wrong attempts burn it, bound to the `request_id` of the device that asked.
4. Session issued as above.

Tokens are stored in the OS keychain through the existing `KeyringSecrets` store (same mechanism as provider keys),
never in the SQLite store or logs. Optional later: a `polymind://auth/callback` deep link only to bring the app to the
front; the poll stays the source of truth.

### Email sending (decision T3, updated)

The relay talks to a `Mailer` trait (`send(to, template, vars)`). Implementations:
- `SmtpMailer` (now): authenticated submission to `mail.agotasoft.com` on port 465 with implicit TLS (587 with STARTTLS as alternative; certificate verified, no plain-text fallback, add `Auto-Submitted: auto-generated`, global send budget 60/hour) to the SMTP host of the existing agotasoft.com mail hosting. Sender `info@agotasoft.com`, display name "Polymind". SPF and DKIM for that domain are already aligned with this hosting, so there is no DNS change and no mail server on the VDS.
- `HttpApiMailer` (later): a transactional provider such as Brevo, chosen by config; nothing else changes.
- Fallback, documented only: a self-hosted send-only Postfix with OpenDKIM. It needs SPF/DKIM/DMARC DNS changes, a PTR record and outbound port 25, and has the usual new-IP deliverability problems, so it is not planned.

Credentials: the SMTP password lives only in a Docker secret file (`/run/secrets/smtp_password`, read-only, 0400, kept
outside the repository and the image); the config reads the file path, never the value. The password is never put in an
environment variable, a compose file, a log line or the image. Host, port and username are ordinary config. A startup
self-check connects and authenticates (no mail sent) and reports only success or the failure class.

Limits and abuse control:
- Per address: 5 messages per hour and 10 per day; per IP: 20 per hour. Over the limit the relay returns `429` and sends nothing; the answer to the user stays "if the address can receive mail, a message is on its way", so addresses cannot be enumerated.
- The hosting has an hourly send cap (value unknown, O4). The relay keeps a global hourly budget set to about 80% of that cap, counts every send, and when the budget is used up it refuses further email sign-ins with "try again later or use GitHub" while GitHub sign-in keeps working. Metrics expose sends per hour so the cap is visible before it is hit.
- Codes: 8 digits, single use, 10 minutes, 5 wrong attempts burn the code, bound to the `request_id` of the device that asked. Messages are plain text, short, one code and one link, no tracking, no marketing.
- Bounces: replies and bounce messages arrive in the `info@agotasoft.com` mailbox. Phase 1 reads them by hand; an address the SMTP server rejects during submission (5xx on `RCPT`) is blocked for 30 days; automatic parsing of later bounce mail is a later improvement. Sign-in codes are never retried after 10 minutes.
- Logs: recipient domain and result class only, never the address or the body; the code never appears in any log.

Honest risk: this shares the mail hosting's reputation and hourly cap with the rest of agotasoft.com mail, so a burst of
sign-in mail or abuse could slow or block normal company mail. The limits, the global budget and GitHub as the first
choice in the UI are the protections. Some mail scanners open links and burn them, so the code typed in the app is the
preferred path; the email screen says "check your spam folder". If the hosting's terms forbid automated sending
(section "Infra facts"), email sign-in stays off and GitHub remains until a provider is plugged in.

### PWA sign-in (phone)
The PWA is a web page on `polymind-app.agotasoft.com` that calls the relay API (CORS limited to that origin) with the same start/poll endpoints and the same terms screen, then holds the access and refresh tokens in IndexedDB (no cookies, so no CSRF surface; requests carry `Authorization: Bearer`).

### Sessions and tokens

| Item | Value |
|------|-------|
| Access token | Opaque random 256-bit, 15 min, stored hashed server-side (no JWT: instant revocation, no key-rotation surface). |
| Refresh token | Opaque, 30 days, rotating, family revocation on reuse. |
| Device credential | Each desktop and phone has its own Ed25519 signing key and X25519 static key (section 4). Relay connections authenticate by signing a server nonce; the account session is needed to enroll, list, and revoke devices, not for every reconnect. This keeps long-lived desktops connected without refresh-token handling. |
| Cookies | None. |
| Web pages served by the relay | The email-confirmation page only: strict CSP, `frame-ancestors 'none'`, no cookies. |

### What the app does while logged out
- Everything local works exactly as today. No network call to `agotasoft.com` happens in the background. The Remote access
  card is shown with "Sign in to use your phone" and a sentence stating what signing in does and does not send.
- The `RemoteLink` module is not started, no socket is opened, no device key is created until the user signs in and turns remote on.
- Signing out: asks "Keep paired phones? They stop working until you sign in again" (default: disconnect and keep the
  local pairing records), clears tokens from the keychain, closes the relay socket.
- If the relay or the account service is unreachable while logged in: local use unaffected; the card shows "Relay
  unreachable, retrying". Existing sessions with phones drop; nothing else changes.

### Account recovery
- GitHub: recovery is GitHub's.
- Email: a new magic link to the same address. There is no password to forget.
- If a user loses access to both: they create a new account and re-pair. The old devices are orphaned and deleted after 90 days of inactivity. Because chat content is not on the server, nothing is lost beyond the pairing.
- Account takeover protection: adding or switching sign-in method requires a fresh sign-in; a new device enrolment emails the account owner ("a new phone was added") and shows in the desktop Devices page.

### What the account stores

| Stored | Not stored |
|--------|------------|
| Account id, email (verified), GitHub numeric id (optional), created time | Chat content, files, approvals content |
| `terms_version`, `terms_accepted_at` (history kept) | Provider API keys, MCP secrets, gateway keys |
| Device list: id, name, kind (desktop/phone), public keys, created, last seen, revoked flag | GitHub access tokens, passwords |
| Push tokens (APNs token, Web Push subscription) per phone | Private keys of any device |
| Security events (sign-in, device added/revoked, terms accepted), 90 days | IP addresses beyond 7 days (section 8) |

### Deletion and export
- "Delete account" in Settings: the relay deletes account, devices, push tokens and security events immediately, and
  tells connected devices to drop their relay state. Backups roll off within 30 days (stated in the privacy notice). The terms-acceptance record is deleted with the account.
- "Export my data": JSON with account fields, device list, terms history and security events.

### KVKK / GDPR in plain words (not legal advice; confirm with counsel before launch)
- We are the data controller for the account data: email, device names/keys, push tokens, short-lived IPs. We do not hold chat content because it is encrypted end to end with keys we never see.
- Purpose and basis: running the service the user asked for (contract) and keeping it secure (legitimate interest). Optional things (marketing mail) are off.
- People can see, export and delete their data in the app; we answer requests within 30 days.
- Processors to list in the privacy notice: the VDS host, the mail hosting, GitHub (sign-in), Apple and the browser vendors' push services. If any is outside Turkey/EEA, the notice must say so (cross-border transfer rules in KVKK and GDPR).
- Prepare an aydinlatma metni (KVKK privacy notice) and a short retention table; check whether VERBIS registration applies at our size.
- Breach plan: 72 hours to notify the authority/users when personal data is exposed (both KVKK and GDPR use 72 hours). Because the relay holds only metadata, the realistic breach is the account table; keep it small.
- Age: terms state the service is for adults; no child-specific features.

## 4. Device pairing and end-to-end encryption

### Identity model
Today `conn.rs` authenticates every client with one shared token (`ctx.token`, 256-bit, constant-time compare, loopback
only, origin allow-list, `MAX_CONNECTIONS = 16`) and grants the fixed scopes `operator.admin/read/write/approvals/pairing/talk.secrets`.
Remote devices must not use that token. Each paired phone gets its own capability:

```
Device { id, name, kind, x25519_static_pub, ed25519_pub, scope: read | approve | full,
         created, last_seen, expires (optional), revoked }
```
stored on the desktop (SQLite store + keychain for the private key) and mirrored (public parts only) in the account
device list. The loopback token stays for local windows only and is never accepted through the relay.

### Crypto choice: Noise, not hand-rolled NaCl box

| Option | Verdict | Reason |
|--------|---------|--------|
| Noise `XXpsk3` for pairing, then `IK` for reconnects (`Noise_*_25519_ChaChaPoly_BLAKE2s`) | Recommended | Well-specified, mutual auth with static keys, forward secrecy per connection (fresh ephemeral keys on every reconnect), built-in replay protection through the transport counter, identity hiding in XX; Rust `snow` is mature. |
| NaCl `box` (X25519 + XSalsa20-Poly1305) with a per-message nonce | Rejected | Simple but no forward secrecy, we would design nonce/replay handling ourselves. |
| X25519 + XChaCha20-Poly1305 with our own key schedule | Rejected | Same "own protocol" risk; XChaCha's long nonce is nice but Noise's counter nonces are safe inside one ordered session. |
| TLS-over-tunnel (mutual TLS with self-signed certs) | Rejected | Heavy in browsers (no client cert control from JS), certificate management for no gain. |

One implementation for all clients: a small crate `pm-remote-proto` wraps `snow`, compiled natively (desktop, iOS) and
to WASM (PWA). This avoids three differing JS/Swift/Rust implementations. (If `snow` does not compile cleanly to WASM,
fall back to a ~300-line Noise implementation over audited primitives; decide in a short spike at the start of Phase 1.)

### Pairing (QR, or short code)

```
Desktop (signed in)                          Relay                           Phone
 1. generate psk (32 B), pair_id
 2. register offer {pair_id, hash(psk), ttl 5 min}  ------>  stores hash, account id
 3. show QR: https://polymind-app.agotasoft.com/p#<relay>.<pair_id>.<desktop_static_pub>.<psk>
       (the fragment after # is never sent to any server)
                                                              4. user scans with the camera -> PWA opens
                                                              5. phone signs in (if needed), makes its keys
                                          <------ 6. OPEN{pair_id} (relay checks: same account, offer valid)
 7. Noise XXpsk3 handshake, relayed as opaque bytes  <================================>
 8. desktop shows "Pair 'iPhone de Ahmet'? scope [chat] (default)  [Approve] [Cancel]"  (explicit tap on the desktop)
 9. desktop stores phone keys + scope; phone stores desktop keys; relay records the device pair
```
- The QR carries the desktop's static public key and the psk, so a malicious relay cannot swap keys: the handshake would fail.
- The relay learns only `pair_id`, `hash(psk)`, account id and timing.
- The offer is single use, 5-minute lifetime, max 5 failed OPEN attempts then the offer is destroyed.
- Short-code fallback (when a camera is unavailable): the desktop shows a 10-character code instead of the QR. A short code is guessable offline, so it is not used as a Noise psk. Instead, both sides finish a handshake with the code only as a lookup, and each shows a 6-digit comparison number derived from the handshake hash; the user must confirm they match on the desktop before step 8 completes. The relay rate-limits lookups (5 per offer).
- The user must be signed in on both sides to the same account: the relay refuses `OPEN` across accounts. Account membership gates relay usage; trust in the phone comes from the QR and the desktop approval.

### Per-device scopes, mapped onto existing scopes

| Device scope | Existing UI scopes granted | Meaning |
|--------------|---------------------------|---------|
| `read` | `operator.read` | View chats, sessions, files, status, Council and automation results. No sending. |
| `chat` (default for a new phone) | `operator.read`, `operator.write` (chat subset) | Read plus send messages and abort your own chat runs. No approvals, no file writes, no starting Council or automations. |
| `approve` | `chat` plus `operator.approvals` | Adds resolving approvals (non-dangerous) and aborting Council runs and workers. |
| `full` | `operator.read`, `operator.write`, `operator.approvals` | Everything above plus starting Council/runs, `cron.run`, and editing files in registered projects. Still subject to the never-remote list in section 5. |

Independent flag per device: `approveDangerous` (default off, see section 5). It is not part of any scope level, so
choosing `full` does not switch it on.

`operator.admin`, `operator.pairing` and `operator.talk.secrets` are never granted to a remote device. The hello-ok
`auth.scopes` and `roleAllowsAdmin` reflect the device scope truthfully so the UI hides what it cannot do.

### Reconnects, rotation, revocation
- Reconnect: `Noise_IK` (phone knows the desktop's static key), fresh ephemeral keys each time, so a stolen log of old ciphertext stays unreadable even if a static key leaks later.
- Static key rotation every 90 days, done inside an authenticated session: the device proposes a new static key signed by the old one; the peer pins it. The old key is accepted for 14 days as an overlap. If a device was offline longer, it re-pairs.
- Revoke from any of three places: desktop Access/Devices page, account page (a minimal web page on the relay host), or the phone itself ("forget this computer"). Desktop-side deletion of the phone's key makes the desktop refuse the handshake even if the relay is compromised or lagging. Relay-side revocation closes live sockets and blocks `OPEN`.
- Lost phone flow: 1) sign in on the desktop or any browser, 2) revoke the phone (one tap; sockets close within seconds), 3) the audit log shows its last activity, 4) pair a new phone. If the thief has the unlocked phone and the desktop is offline, the relay-side revocation still prevents any connection. PWA/iOS app lock (Face ID / passkey prompt on open) is on by default so a stolen locked phone is not a session.
- Optional step-up: approvals of "warning" risk can require a passkey / Face ID on the phone before sending the decision.

### Threat model

| Threat | Impact | Mitigation | Residual risk |
|--------|--------|------------|---------------|
| Relay compromised (passive) | Sees who talks to whom, when, how many bytes | E2E Noise; only ciphertext and routing metadata exist on the relay. | Metadata exposure. |
| Relay compromised (active) | Drop, delay, reorder, inject bytes; refuse service | Noise authenticates every record (inject/modify fails); counters detect reorder/replay; static keys pinned from the QR so it cannot swap a phone or desktop. | Denial of service only. |
| Relay host also serves a tampered PWA | Malicious JS could read keys and plaintext in the web client | Static PWA hosted on a separate origin and deploy key; strict CSP, SRI on all scripts, no third-party scripts, signed release hashes published in the open-source repo with a "verify build" page; native iOS app (bundled assets) avoids this class. | Real for the PWA: a web app is only as trustworthy as its host. State it plainly in docs; offer self-host of the PWA. |
| Account takeover (email or GitHub) | Attacker can enrol a new phone | Enrolment needs the desktop's QR (attacker cannot see it) and the desktop's explicit approval; new-device email and desktop notice. Attacker can only list/delete devices (nuisance). | Account deletion/denial of service. |
| Stolen phone | Access to the desktop within the phone's scope | App lock, scope limits (default `chat`, no approvals), instant revocation, dangerous approvals desktop-only by default, audit log. | Window between theft and revoke. |
| Malicious website origin | Page in a browser tries to reach the relay or the loopback UI server | Loopback server keeps Host and Origin allow-list (`server.rs`); relay accepts browser sockets only from `polymind-app.agotasoft.com`; no cookies, so no CSRF; tokens never in URLs. | None known. |
| Replay | Resend a recorded approval | Noise transport counters per session; approval ids are single use and expire (`expiresAtMs`); `approval.resolve` already fails with `APPROVAL_NOT_FOUND` on stale ids. | None. |
| DoS on relay | Remote access unavailable | Per-IP and per-account limits, connection caps, bounded buffers, Cloudflare WAF rate rules in front (not Cloudflare Access: it would break the phone client). Desktop stays usable locally. | Availability is best-effort. |
| Desktop link abused as a proxy | Using remote to reach local services | Methods go through the same dispatcher with a deny-list/allow-list; no raw TCP forwarding exists. | New methods must be classified (enforced by a test). |
| Brute force of pairing | Attacker guesses a code | 256-bit psk in QR; short code needs desktop SAS confirmation; 5 attempts per offer; 5-minute TTL. | Low. |

### Rate limits and abuse controls (relay)

| Limit | Value (starting point) |
|-------|------------------------|
| Auth start / magic link sends | 5 per email per hour, 20 per IP per hour |
| Device-code polls | 1 per `interval` seconds (default 5), `slow_down` response beyond |
| Pairing offers | 10 per account per hour |
| Devices per account | 1 desktop and 3 phones to start (raise later by config) |
| Concurrent WebSockets | 20 per account, 5 per IP for unauthenticated routes |
| Frames | 64 KiB per message; 20 messages/s sustained per session, bursts 100; unpaired sockets closed after 30 s |
| Data | Soft cap 5 GB per account per month (throttle, no charge); hard per-session send queue 1 MiB |
| Push hints | 30 per hour per phone |

Abuse handling: account suspension by the operator (a CLI on the relay: `polymind-relay admin suspend <id>`), blocklist by device id. No content inspection is possible or wanted.

### Audit log visible in the Devices page
- Desktop-local `remote_audit` table (in the existing SQLite store, the same one logs use): time, device id and name, event (`connected`, `disconnected`, `method_denied`, `approval_resolved_remote`, `approval_dangerous_remote`, `scope_changed`, `paired`, `revoked`; the full list is in [REMOTE_CONTRACTS.md](REMOTE_CONTRACTS.md), section 3.3), method name for denials, approval id for approvals. No message text, no arguments, no secrets.
- Surfaced in a "Remote activity" list on the Devices page next to the existing connected-clients list (`crates/pm-ui-server/src/clients.rs` already lists UI clients and can kick one; remote phones appear there with a "via relay" badge and the same "remove" action).
- The relay keeps its own account-level security events (90 days) shown on the account page.

## 5. Protocol

### Layers

```
gateway v4 JSON frames (req / res / event)       <- unchanged, same as conn.rs speaks locally
  tunnel record (chunking, 60 KiB)                <- RemoteTransport / RemoteLink
    Noise transport message (ChaChaPoly, counter) <- end to end
      relay frame (binary WebSocket message)      <- relay routes by sid
        TLS (Cloudflare edge, tunnel to the VDS)
```

### Relay frame (binary WebSocket message)

```
byte 0      version = 1
byte 1      type: 0x01 HELLO  0x02 AUTH  0x10 OPEN  0x11 ACCEPT  0x12 DATA  0x13 CLOSE
                  0x20 PING   0x21 PONG  0x30 PUSH_HINT (desktop -> relay only)
bytes 2..17 sid (16 random bytes, one per phone connection)
bytes 18..  payload (OPEN/ACCEPT/DATA: Noise bytes; CLOSE: 1-byte reason; PUSH_HINT: JSON)
```
- Desktop connects once to `wss://polymind-relay.agotasoft.com/v1/ws?role=desktop` and, as its first message, sends `AUTH` with its device id and a signature over the relay's `HELLO` nonce. Tokens and keys are never in the URL.
- A phone connects with `role=phone`, authenticates the same way, then sends `OPEN{desktop_id}` + Noise message 1. The relay checks "same account, neither revoked" and forwards `OPEN` to the desktop; the desktop answers `ACCEPT` with Noise message 2 or `CLOSE`.
- One desktop socket multiplexes all its phones by `sid`. Max 8 concurrent phone sessions per desktop (3 phones by default account limit).

### Tunnel record (inside Noise plaintext)
`[flags u8][chunk bytes]` where `flags` bit 0 = "more chunks follow". One gateway frame (a JSON text message) is
split into chunks of at most 60 KiB (Noise's per-message limit is 65 535 bytes). The reassembled message limit for a
remote device is 8 MiB (local is 25 MiB, `MAX_PAYLOAD`), and attachments from a phone are capped at 8 MiB each (the local cap is 20 MiB) with the UI downscaling photos before sending.

### Connection lifecycle
1. Phone socket opens, relay `HELLO`, device `AUTH`.
2. `OPEN`/`ACCEPT` with the Noise IK handshake. The desktop looks up the phone's static key in its device store: unknown or revoked means `CLOSE`.
3. The desktop creates a connection with `Principal::Device{id, scope}` and then runs the existing flow unchanged inside the tunnel: `connect.challenge` event, `connect` request, `hello-ok`, request/response/event loop, `tick` events (`ctx.cfg.tick_interval_ms`, default 30 s). The `connect` `auth.token` is ignored for device principals (authentication already happened in Noise).
4. Idle: the relay sends `PING` every 30 s and the client answers `PONG` within 10 s, otherwise the side that waited closes and the client reconnects with exponential backoff (1 s to 60 s, jitter) (Cloudflare closes idle WebSockets after about 100 s, so the app-level ping is required); sessions silent for 90 s are closed (shorter than the local 30 min idle because mobile links die quietly).
5. Close: either side sends `CLOSE`; the relay forgets the `sid` immediately. There is no server-side session state to clean beyond the map entry.
6. Phone removed elsewhere: when a phone is revoked for the first time at the relay (account page or the phone itself), the relay sends the account's desktop a `CLOSE` with the all-zero `sid` and reason `REVOKED`. No session uses the zero `sid`, so this closes nothing; the desktop treats it as a notice, re-reads the relay's device list and marks the removed phone as revoked within seconds, even when that phone had no live session. Older desktops ignore it (a `CLOSE` for an unknown `sid`) and catch up on their next device-list check. Details: `docs/REMOTE_CONTRACTS.md` 1.3.

### Resume after sleep or offline
Mobile browsers freeze sockets. Recommended: no replay buffer on the relay or the desktop link. On wake, the phone opens a new session (fresh `IK` handshake) and the existing UI resync logic does the rest: the local server already closes slow consumers with code 1013 "so the UI resyncs", and the UI re-reads `chat.history`, `sessions.list` and pending approvals (`exec.approval.list`, `plugin.approval.list`) after reconnect. Rejected: buffering ciphertext on the relay for offline phones (retains data, grows state, complicates deletion) and a gap-fill protocol with sequence numbers (more state in the already large `ctx.rs`, little benefit because history is re-readable). Push (section 6) is what wakes a sleeping phone.

### Backpressure and limits
- The desktop `RemoteLink` keeps a bounded send queue per session (1 MiB). When full, the session is closed with 1013, same behaviour as the local broadcast lag handling, and the phone resyncs.
- Event frames that are only live status (token deltas) may be coalesced per run when the queue is above 50% (send the latest `chat` delta state, which the UI already tolerates after a reconnect). Control frames (approvals, `res`) are never dropped.
- The relay has a per-session 1 MiB queue and per-frame 64 KiB cap; exceeding either closes the session.
- Request-rate limits per device on the desktop: 30 req/s sustained, 200 burst; failed `approval.resolve` calls still close the session after 10 (`MAX_APPROVAL_FAILURES`).
- What the remote does not receive: `hello-ok.snapshot` fields `stateDir`, `configPath`, `bindHost` are blanked for remote principals (they reveal local paths).

### Which RPC methods a remote device may call

Method names below are the ones this server advertises today (`methods/mod.rs`, `feat_*.rs`, `polymind_*.rs`). The policy is an allow-list by default: a method that is not classified is denied remotely. A unit test enumerates `advertised_methods` and fails when a new method has no classification.

| Class | Methods | `read` | `chat` | `approve` | `full` |
|-------|---------|:------:|:------:|:---------:|:------:|
| Read: chat and sessions | `health`, `status`, `chat.history`, `chat.startup`, `chat.metadata`, `sessions.list/search/describe/resolve`, `sessions.messages.subscribe/unsubscribe`, `sessions.subscribe`, `sessions.groups.list`, `agents.list`, `agent.identity.get`, `models.list`, `users.self/list`, `users.prefs.get`, `projects.list`, `commands.list`, `tools.effective/catalog`, `artifacts.list`, `question.list`, `sessions.processes.list`, `presence.activity`, `progressCard.get`, `update.status`, `channels.status` | yes | yes | yes | yes |
| Read: automation and Council status | `cron.list/get/status/runs/history/listSuspended`, `polymind.automation.board/preview`, `polymind.council.runs/run.get/session.get/history.list/history.get/members/agents`, `polymind.workers.list` | yes | yes | yes | yes |
| Read: files and git (registered projects only) | `polymind.ide.root/tree/fileList/stat/file.read/search/git.status/git.diff/git.log/changes/reviewed.get/trash.list`, `polymind.portals.list/read` | yes | yes | yes | yes |
| Chat | `chat.send`, `chat.abort`, `sessions.abort`, `sessions.create/patch`, `users.prefs.set`, `users.setDisplayName` | no | yes | yes | yes |
| Approvals | `approval.resolve`, `exec.approval.list`, `plugin.approval.list`, `openclaw.approval.list`, `exec.approvals.get` | list only | list only | yes | yes |
| Stop Council and workers | `polymind.council.abort`, `polymind.workers.stop` | no | no | yes | yes |
| Write: runs and organisation | `sessions.delete`, `sessions.reset`, `sessions.groups.create/rename/delete/put`, `projects.register/remove/rename`, `polymind.council.discuss/execute`, `cron.run`, `cron.acknowledgeFailure`, `polymind.ide.reviewed.set`, `polymind.ide.checkpoint.take` | no | no | no | yes |
| Write: files | `polymind.ide.file.write/create/rename/delete`, `polymind.ide.trash.restore`, `polymind.ide.git.discard`, `polymind.portals.export/delete` | no | no | no | yes (inside project roots only; size cap 2 MiB per write) |
| Never remote (v1) | see list below | no | no | no | no |

Never allowed through the relay, regardless of scope:
- Secrets and keys: `polymind.secrets.*`, `polymind.keys.add/remove/setPriority`, `models.authSetApiKey/authLogout/authOrderSet`, `polymind.access.token.reveal`, `polymind.access.api.*`, `polymind.providers.saveCustom/deleteCustom/test` (a custom provider can redirect traffic and keys).
- Terminal and code execution surface: `polymind.ide.terminal.*`, `polymind.ide.openIn*`, `polymind.system.openUrl`.
- Anything that adds or changes automatic behaviour (persistence): `cron.add/update/remove`, `polymind.channels.save/setEnabled/delete/test/pairing.*`, `channels.pairing.*`, `channels.logout`, `polymind.mcp.install/import/importPreview/installPreview/setAutoApprove/approveChanged/delete/setEnabled/restart`, `polymind.roles.*` (the auto-approve matrix), `polymind.labs.*`, `polymind.templates.*`, `polymind.models.defaults.set`, `polymind.routing.set/presets.*`.
- Configuration and updates: `config.get/set/patch/schema`, `polymind.update.install/restart/skip/snooze/setAuto`, `polymind.system.*` except read-only info, `polymind.infra.status`.
- Account linking: `users.github.*`, `tools.github.*`.

Rationale: the phone gets what the user does from the couch (talk, approve, review), and nothing that could silently
weaken approvals, add a standing task, install code, or reveal a key. Users who want more must be at the desktop. A
later opt-in "advanced remote" setting can move individual methods out of the never list; it is out of scope for v1.

### Hard requirement: dangerous approvals from a remote device

This is a hard requirement of the design, not a setting to relax later. Reason: an account takeover or a stolen phone
must not be able to make the agent run dangerous commands on the computer.

1. Default remote scope is `chat` (read and chat). A new phone cannot resolve any approval until the user raises it to `approve` or `full` on the desktop.
2. `approval.resolve` from a remote principal on an approval whose `risk` is `Dangerous` (`translate.rs`, mapped to severity `critical`) never takes effect directly unless the device has the flag `approveDangerous`.
3. Without the flag, the decision becomes a pending remote decision: the desktop shows a confirmation dialog ("Phone 'X' wants to allow: <command>"), with Confirm and Deny, and the engine's gate is only answered after the user confirms on the desktop. The phone sees "waiting for confirmation on your computer"; a timeout (the approval's own expiry) means deny. This second confirmation cannot be answered through any remote method (the confirm call is on the never-remote list).
4. With the flag (set only on the desktop, per device, default off, shown in the device list with a warning badge), a phone decision applies immediately; each dangerous allow is written to the audit log as `approval_dangerous_remote`.
5. Non-dangerous approvals from an `approve` or `full` phone apply directly, as before.
6. Tests: a `chat` phone cannot resolve any approval; an `approve` phone on a dangerous approval produces a pending desktop confirmation and no engine response; the engine is answered only after the desktop confirm; the flag cannot be set by a remote call.

The reply to the phone for case 3 is a normal response with detail code `REMOTE_NEEDS_DESKTOP_CONFIRM`; the mobile screen
explains it. Optional step-up (Face ID / passkey on the phone) is an extra, not a substitute.

Events are filtered the same way: a remote principal receives the same `chat`, `agent`, `session.message`,
`exec/plugin.approval.*`, `sessions.changed`, `polymind.council.event` frames, and never receives `config.changed` payloads, `polymind.accounts.changed`, `polymind.mcp.status` or other settings events (it receives a content-free "refresh" hint if needed).

### Approvals: deep link and push payload
- Deep link: `https://polymind-app.agotasoft.com/#/approval/<approvalId>?c=<desktopId>`. The UI already has the `/approval/<id>` path (the `urlPath` in the `approval.resolve` result), so the PWA only adds the computer id parameter and opens the existing approval card.
- If the approval already resolved (on the desktop or another device) the page shows "already handled" using `APPROVAL_NOT_FOUND`.
- Push payload for an approval (Web Push body, before the standard Web Push encryption; for APNs the same keys under a custom dictionary):

```json
{ "v": 1, "k": "approval", "c": "<desktop device id>", "n": "<random 8 bytes base64url>" }
```
  The notification title and body are fixed local strings chosen by the service worker / iOS app (`"Polymind"`, `"An approval is waiting"`; Turkish: "Bir onay bekliyor"). The approval id, command, file names and agent names are never in the push. After the user taps it, the app opens, connects through the tunnel, and fetches the pending approval list.
- Other kinds: `run_done`, `council_done`, `automation_failed`, same shape, user can turn each off.

## 6. Push notifications

### Who triggers it
Only the desktop knows that something happened (`exec.approval.requested` / `plugin.approval.requested` in
`translate.rs`). It sends `PUSH_HINT {phone_device_id, kind}` over its relay socket. The relay turns the hint into a Web Push or APNs call, only when the phone has no live session (a connected phone already shows it in the UI). The relay never sees the approval itself.

Cheap protection: the desktop sends at most one hint per approval and coalesces bursts (max 1 per 10 s per phone, kinds merged).

### Web Push (PWA)
- VAPID key pair generated by `polymind-relay keygen` on first run; the private key stays in the relay's secret file (0600, never logged); the public key is served to the PWA.
- The PWA subscribes through the service worker (`PushManager.subscribe`) and registers the subscription with the relay (`POST /v1/push/register`, account + phone device bound).
- Payload encrypted per RFC 8291 to the subscription; the relay uses the standard `web-push` crate.
- iOS Safari supports Web Push only for PWAs added to the Home Screen (iOS 16.4+); the install screen says so. Android Chrome works in the browser.
- Subscriptions that return 404/410 are deleted.

### APNs (native iOS)
- Provider auth with a token key (`.p8`), not certificates. Team id `JNAH2FUTH5`. The key id and the `.p8` file are created by the user in the Apple Developer portal (Certificates, Identifiers & Profiles > Keys > "+" > enable Apple Push Notifications service). This is a manual step for the user; the file goes to the relay host as `/etc/polymind-relay/apns_key.p8` (0600) with the key id in the relay config. Tell the relay nothing else.
- Topic = the iOS bundle id (O1). Production and sandbox endpoints chosen by build type (the app registers which one).
- The app's push entitlement `aps-environment` and the "Push Notifications" capability are enabled for the App ID by the user in the portal.
- Payload: `{"aps":{"alert":{"loc-key":"APPROVAL_WAITING"},"sound":"default","thread-id":"<desktopId>"},"k":"approval","c":"<desktopId>"}`. `loc-key` strings live in the app bundle (English and Turkish), so no readable content crosses Apple.
- No notification service extension is needed, because nothing needs decrypting.

### Privacy statement for push
Apple, Google/Mozilla/Microsoft push services see: that Polymind sent a notification to that device, when, and the
fixed payload. They never see the content of any approval or chat. The relay stores push tokens per phone and deletes them when a phone is revoked, signs out, or the subscription expires.

### Limits that must be stated to users
- Push cannot wake a computer that is asleep: the desktop link needs the computer on and the app running. The card shows "Computer last seen 2 hours ago" and the PWA says it plainly.
- Notifications are a hint; the source of truth is the desktop's pending list.

## 7. Required changes

### 7.1 Desktop (Rust)

New crate `crates/pm-remote` (MIT; depends on `pm-ui-server`, `pm-store`, `pm-types`, `pm-remote-proto`; keeps the `snow` dependency out of the UI server crate).

| Piece | Where | What |
|-------|-------|------|
| `RemoteLink` | `crates/pm-remote/src/link.rs` | Outbound WSS client with reconnect (backoff 1 s to 60 s with jitter), auth by device key, session table keyed by `sid`, bounded queues, push hints, status for the UI. Not started unless the user is signed in and Remote is on. |
| Account client | `crates/pm-remote/src/account.rs` | Device-code sign-in (`/v1/auth/device/*`), token refresh, token storage via `SecretStore` (the keychain implementation `KeyringSecrets` already used in `runtime.rs`), terms-version handling, sign-out, account deletion/export calls. |
| Device store | `crates/pm-remote/src/devices.rs` | Paired phones (id, name, public keys, scope, created, last seen, revoked), private key in the keychain, `remote_audit` table (migration in `pm-store`). |
| Pairing | `crates/pm-remote/src/pairing.rs` | Offer creation, QR payload, Noise XXpsk3 responder, approval prompt event, short-code SAS flow. |
| Protocol and crypto | `crates/pm-remote-proto` (also compiled to WASM) | Relay frame types and constants of section 5, tunnel chunking, scopes, QR payload, Noise XX/IK wrappers and key rotation messages; used by relay, desktop and the WASM client so they cannot drift. |
| `Principal` and `FrameIo` | `crates/pm-ui-server/src/conn.rs`, `ctx.rs` | Refactor `serve(ctx, WebSocket)` into `serve(ctx, impl FrameIo, Principal)`, where `FrameIo` is a text-frame stream/sink (the axum WebSocket implements it; the tunnel session implements it). `Principal::LocalOwner` keeps today's behaviour byte for byte; `Principal::Device{id, scope}` skips `check_auth`, narrows `SCOPES`, redacts snapshot paths, and applies the method policy. `advertised_methods_for(ctx)` gets the principal so the UI only sees what it can call. |
| Method policy | `crates/pm-ui-server/src/policy.rs` (new) | The table of section 5 as code; `dispatch` consults it before calling a method; the "unclassified method is denied" test. |
| Public attach API | `crates/pm-ui-server/src/server.rs` | `UiServer::attach_remote(io, principal)` so `pm-remote` can feed sessions in without opening another listener. Loopback-only bind and Host/Origin checks stay untouched. |
| Methods `polymind.remote.*` | `crates/pm-ui-server/src/methods/feat_access/remote.rs` | `status`, `signIn.start/poll/cancel`, `signOut`, `enable/disable`, `deviceName.set`, `pair.start` (returns QR payload and short code, ends at `pair.cancel`), `pair.confirm`, `devices.list`, `devices.setScope`, `devices.revoke`, `audit.list`, `settings.get/set` (dangerous approvals, keep awake, relay URL), `account.export/delete`. Delegates to a `RemoteControl` trait object in `UiDeps` (`Option<Arc<dyn RemoteControl>>`, the same optional-dependency pattern as `github`). These methods are on the never-remote list, so a phone cannot pair other phones. |
| Events | `translate.rs`, `hub.rs` | New `polymind.remote.changed` event (status, device list, pairing prompt). Approval hooks call `RemoteControl::notify(kind)` to send a push hint. |
| `access.get` | `feat_access/access.rs` | Adds a `remote` summary (signed in, linked, phones online) beside `ui`, `origins`, `api`. The loopback token stays; its copy states "for local windows only". |
| Tauri | `apps/desktop/src-tauri/src/runtime.rs`, `lib.rs` | `runtime::start` builds `RemoteLink` with the existing `secrets` and `store`, passes it in `UiDeps`, stops it in `core.shutdown()`. Close-to-tray (window close hides instead of exiting, quit from the tray menu) and an optional keep-awake (power-assertion crate) behind settings (D9). No new Tauri IPC surface and no CSP change (the relay socket is opened by Rust, not the webview); the webview CSP in `server.rs` is untouched. |

Settings (stored in the app database, not in the keychain, except secrets): `remote.enabled`, `remote.relayUrl`
(default `https://polymind-relay.agotasoft.com`, editable for self-hosters, `https` required except loopback for
development), `remote.deviceName`, per-device `approveDangerous` (default false, never global), `remote.keepAwake`, `remote.pushKinds`.

### 7.2 Access page and Devices page (UI)

- `apps/ui/ui/src/pages/access/remote-section.tsx` (new, Solid): the "Remote access" card with four states.
  1. Logged out: explanation (what is sent, what is not), "Sign in" (GitHub / email), "Skip, keep Polymind local".
  2. Signing in: shows the code and a "Open browser again" button, cancel.
  3. Signed in, off: device name field, "Turn on remote access".
  4. On: relay status (connected, last seen), "Pair a phone" (QR + short code + countdown), list of phones (name, scope selector, last seen, online dot, Revoke), settings (dangerous approvals, keep awake, notification kinds), "Sign out", "Delete my account", "Export my data".
- Terms: if the account's accepted version is older than the current one, the card shows "Terms updated, review and accept in the browser".
- `apps/ui/ui/src/pages/devices/`: add a "Remote activity" list from `polymind.remote.audit.list`, and a "via relay" badge on remote entries in the connected-clients list.
- Strings in `src/i18n/locales/en-*.ts`, Turkish in `polymind/tr-overrides.json` (project rule: Turkish UI text must be reviewed against the glossary).
- Tests: Solid page smoke test in the style of the existing `*.test-support.tsx` files.

### 7.3 Phone / PWA

`apps/ui` gets a second build target (`remote` mode, same code base, no fork):
- `RemoteTransport`: the UI already has an embedder hook, `window.__openclawTransport.createWebSocket(url)` (`gateway-browser-socket.ts`, `remote-ingress.ts`). The PWA installs a `RemoteSocket` that implements the `WebSocket` interface (send, onmessage, onclose, readyState) on top of relay + Noise (WASM). `GatewayBrowserClient` stays unchanged. Check: `hasEmbedderTransport()` also requires `openClawIdDocumentConfig()`; the remote build must provide it, or the hook is gated differently (spike in Phase 1).
- Login screen (GitHub / email, same relay `/login` page), terms notice.
- Computer picker: list of the account's desktops with online state and last seen; remembers the last one; "no computers yet, open Polymind on your computer and turn on remote access".
- Pairing screen: opens from the QR link; shows the computer name, scope requested, waits for the desktop approval; short-code entry with the comparison number.
- Mobile layout: the remote build hides pages that are never allowed remotely (Secrets, Accounts & models setup, MCP install, Terminal) and shows Chat, Approvals, Council status, Automation, Files (review). Touch-sized approval screen: command or diff summary collapsed by default, big Approve and Deny, "dangerous: approve on your computer" state, expiry countdown.
- Service worker (`sw.js`): caches the app shell only (never gateway data), handles `push` (shows the fixed string) and `notificationclick` (opens the deep link), updates with a visible "new version" prompt.
- `manifest.webmanifest` (exists in `index.html`): remote build sets `start_url`, icons, `display: standalone`, theme colours. Install prompt (`beforeinstallprompt` on Android; instructions for iOS "Share > Add to Home Screen").
- Keys at rest: IndexedDB; device keys wrapped with a WebCrypto non-extractable key where the browser allows; app lock with WebAuthn user verification (Face ID / fingerprint) when the PWA is opened after 5 minutes in the background.
- CSP for the PWA host: `default-src 'self'; connect-src 'self' https://polymind-relay.agotasoft.com wss://polymind-relay.agotasoft.com; script-src 'self' 'wasm-unsafe-eval'; frame-ancestors 'none'`.

### 7.4 iOS native (Phase 3)

- Tauri 2 mobile target (`tauri ios init`) in `apps/desktop/src-tauri` or a sibling `apps/mobile` that reuses `apps/ui`. The desktop crate already has `#[cfg_attr(mobile, tauri::mobile_entry_point)]`, a good sign.
- The UI assets are bundled inside the app, so the "tampered web host" risk of the PWA disappears.
- A Tauri plugin (`tauri-plugin-polymind-remote`) owns the relay socket and Noise in Rust (shared crates) and exposes a `RemoteSocket` to the webview through a Tauri channel; keys live in the iOS Keychain with biometry access control. (Alternative: keep the WASM client in the webview, simpler, same as PWA; fall back to it if the plugin slips.)
- Pairing: universal link `https://polymind-app.agotasoft.com/p#...` opens the app; or in-app QR scanner (`AVFoundation`).
- Push: enable Push Notifications capability and `aps-environment`, `UIApplication.registerForRemoteNotifications`, send the device token to the relay, localized `loc-key` strings in the bundle.
- App Store notes: Sign in with Apple is required only if we add other third-party logins beyond our own account system; GitHub and email only keeps us out of that rule but confirm at review time. Include privacy labels (email, device id, no tracking). Risk: Tauri 2 iOS plugins are younger than desktop; the Phase 3 spike decides plugin vs WASM-in-webview. Rejected: a SwiftUI rewrite (doubles all UI work).

### 7.5 Relay (`crates/pm-relay` in this repository, MIT)

| Module | Purpose |
|--------|---------|
| `ws` | WebSocket router, `sid` map, frame validation, backpressure, ping/pong. |
| `auth` | GitHub device flow, email codes and links through the `Mailer` interface (`SmtpMailer` first), session tokens, terms gate. |
| `devices` | Device registry, offers, revocation, key rotation records. |
| `push` | Web Push (VAPID) and APNs clients, hint rate limiting. |
| `admin` | CLI: `keygen`, `migrate`, `admin suspend/unsuspend`, `export`. |
| `config` | TOML + env; `auth.mode = "accounts" | "single_user"` (self-hosters can run with one pre-shared owner credential and no email). |
| `obs` | Metrics (Prometheus text), structured logs with a redaction layer. |

Stack: axum, tokio, sqlx or rusqlite (WAL), `tower` rate limiting, `web-push`, a minimal APNs HTTP/2 client (`a2` or `reqwest`), `lettre` for SMTP submission (behind the `Mailer` trait; a provider HTTP API implementation can be added later).

## 8. Infrastructure

### Facts about the VDS (reported by the Brain session, read-only check, 22 Dec)
Ubuntu 26.04 LTS, 9 vCPU, 35 GiB RAM, 217 GB disk (86 GB free). It is shared with customer production stacks (ERP
builds, Forgejo and its runners keep the load average at 6 to 16). Everything runs as Docker Compose projects (no custom
systemd units). Ports 22, 80 and 443 are open; 80/443 belong to another product's Caddy. All other services bind
`127.0.0.1` and are published through a Cloudflare Tunnel (TLS ends at Cloudflare). The Polymind site is the container
`polymindsite-site-1` on `127.0.0.1:8099` via the `agotavds` tunnel. There is no end-user SSO at agotasoft, so identity lives
inside the relay's own user table.

### Sizing and layout

| Item | Recommendation |
|------|----------------|
| Deployment unit | New Compose project `polymind-relay` with two services: `relay` (`127.0.0.1:8100`) and `pwa` (static files, `127.0.0.1:8101`). We do not touch the other Caddy on 80/443 and we open no new public port. |
| Container hardening | Non-root user, read-only root filesystem (writable named volume for SQLite only, tmpfs for `/tmp`), `cap_drop: [ALL]`, `security_opt: [no-new-privileges:true]`, `cpus: 1.0`, `mem_limit: 512m`, `pids_limit: 256`. Limits matter because the host is busy with customer stacks. |
| Capacity | About 1000 concurrent WebSockets is roughly 100 MiB RAM, so 512 MiB fits well past the early account limits. CPU is mostly Noise-free (the relay copies ciphertext), so 1 vCPU is plenty; the real risk is host contention, not our load. |
| TLS and proxy | Cloudflare Tunnel terminates TLS: add two public hostnames to the tunnel (`polymind-relay.agotasoft.com` to `http://127.0.0.1:8100`, `polymind-app.agotasoft.com` to `http://127.0.0.1:8101`). No Caddy block, no certificates to manage on the box. |
| Cloudflare settings | WebSockets enabled; WAF rate-limiting rules allowed and useful; Cloudflare Access must NOT sit in front of the relay or the PWA (it breaks the phone client). Cloudflare idles WebSockets after roughly 100 s, so the relay and clients send an app-level ping every 30 s (section 5). The client IP arrives in `CF-Connecting-IP`; the relay trusts that header only from the tunnel (loopback peer). |
| Supervision | Compose `restart: unless-stopped`, a `/healthz` endpoint plus a Compose `healthcheck`, graceful shutdown that sends `CLOSE` (clients reconnect with jitter). |
| Releases | Image tag = git SHA, built by the existing Forgejo runner; deploy by pulling that tag; rollback = start the previous tag. Database migrations must be backward compatible for one release so a rollback works. |
| Firewall | Nothing new: no extra inbound port. Outbound 443 to GitHub, the email sender, APNs and Web Push endpoints. |
| Secrets | Compose secrets or an env file outside the repo with 0600 permissions: session HMAC key, VAPID private key, APNs `.p8`, email API key. No GitHub client secret is needed (device flow). Never in the repository, never in the image, never logged. |
| Longer term | A separate small VPS is cleaner than sharing a busy host. The Compose project moves unchanged. |


Compose sketch (illustrative; real file lives in `deploy/compose.yml` of `crates/pm-relay`):

```yaml
services:
  relay:
    image: <registry>/polymind-relay:${GIT_SHA}
    user: "10001:10001"
    read_only: true
    tmpfs: ["/tmp"]
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    cpus: 1.0
    mem_limit: 512m
    pids_limit: 256
    ports: ["127.0.0.1:8100:8100"]
    volumes: ["relay-data:/data"]          # SQLite WAL lives here
    environment:
      PM_RELAY_GITHUB_CLIENT_ID: "<public client id>"
      PM_RELAY_SMTP_HOST: "<smtp host of the mail hosting>"
      PM_RELAY_SMTP_PORT: "465"   # implicit TLS; 587 = STARTTLS
      PM_RELAY_SMTP_USER: info@agotasoft.com
      PM_RELAY_SMTP_PASSWORD_FILE: /run/secrets/smtp_password
    secrets: [smtp_password]
    healthcheck: { test: ["CMD", "/pm-relay", "healthcheck"], interval: 30s }
    logging: { driver: json-file, options: { max-size: 10m, max-file: "3" } }
  pwa:
    image: <registry>/polymind-pwa:${GIT_SHA}
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    ports: ["127.0.0.1:8101:8101"]
volumes: { relay-data: {} }
secrets:
  smtp_password:
    file: /srv/polymind-relay/secrets/smtp_password   # 0400, outside the repo
```

### Database: SQLite (recommended) vs Postgres

| Option | Verdict | Reason |
|--------|---------|--------|
| SQLite (WAL) in a named volume | Recommended | One file, no extra service, fits a one-VDS, single-process design; data is small (accounts, devices, tokens). Self-hosting is one binary. |
| Postgres | Rejected for now | Needed only for multi-node relays; adds an operational burden. The schema stays portable so a later move is possible. |

Backups: out of scope for now (T5). Known gap: losing the named volume loses accounts and device lists; users sign in
and re-pair, and no chat content is affected because none is stored. Later plan, one line: nightly SQLite `.backup`
encrypted with `age` and copied off the box.

### Monitoring
Prometheus text endpoint on loopback; a small external uptime check on `https://polymind-relay.agotasoft.com/healthz`;
alerts on process down, disk above 80%, certificate expiry under 14 days, error rate, socket count near the limit. Metrics contain counts only, never ids or emails.

### Logging policy
- No payload ever (the relay cannot read it) and no tokens, device keys, codes, `Authorization` headers, or query strings (tokens are not in URLs by design).
- Application logs: event type, account id hash, device id prefix, result code. A redaction layer drops fields named like secrets, tests assert it.
- No access log with full IPs: the relay logs time, hashed account id, event type and byte count only. An IP, when needed for rate limiting or abuse, is kept at most 7 days (or truncated to /24 for IPv4, /48 for IPv6). Docker `json-file` log driver with `max-size: 10m`, `max-file: 3`, so logs cannot fill the disk.
- Rate-limit counters live in memory. Security events (sign-in, device add/revoke, terms accepted) kept 90 days in the database and shown to the account owner.

### Running it in plain terms
The product has no paid features. What the service runs on: the VDS (already owned and shared; a separate small VPS later), the domain
(already owned), the existing mail hosting (it has an hourly send cap), APNs and Web Push, the Apple Developer account (the user already has one), and later an off-box backup target. Bandwidth is small
because only text is carried; the per-account monthly soft cap prevents one account from using the box up.

### Abuse and terms points (short list for the terms page)
- The service is for controlling your own Polymind installation; no proxying of other traffic, no scraping, no sharing of one account among many people.
- We may suspend an account that attacks the service, exceeds limits repeatedly, or is used for abuse; we cannot see or moderate content, so we act on behaviour and volume.
- No uptime guarantee; best effort. No warranty.
- Data practices (what we store and delete) link to the privacy notice.
- The terms page carries a version string; changing it triggers re-acceptance (section 3).

### Uptime expectations and failure behaviour
- Target: best-effort single node, aim for 99.5% monthly, planned restarts in under 30 s. No SLA.
- Relay down: the desktop works normally offline from the relay; its link retries with backoff; the card says "Relay unreachable". Phones show "Cannot reach the relay" and cannot control the computer until it returns. No data loss, since nothing important lives on the relay.
- Database lost (no backups yet, T5): users sign in again and re-pair. Local data is untouched.
- Planned breaking changes use protocol version in `HELLO`; old clients get a clear "update required".

### Infra facts to confirm with Brain
The Brain session (VDS owner) reported the facts above and the user took decisions T1 to T6. Still unknown, and not
assumed by the plan:

1. Cloudflare: is the `agotavds` tunnel managed from the dashboard or a config file, who can add the two public hostnames, and are the two DNS names free (T1)? Measure the real WebSocket idle timeout with a test socket before Phase 1.
2. The Forgejo runner: can it build and push an image for the monorepo (a Rust workspace build is heavy), where images are stored (local registry or Forgejo packages), and who holds the deploy credentials and the compose-up step?
3. Mail hosting for agotasoft.com: SMTP host name, that port 587 with STARTTLS is reachable from the VDS, who creates the password for `info@agotasoft.com`, the exact hourly send limit (O4), and whether the hosting's terms allow an automated sender.
4. Where the Docker secret file lives on the VDS and who can read it (0400, deploy user only).
5. Outbound connectivity to api.github.com / github.com, `api.push.apple.com` and Web Push endpoints on 443 (expected to work; never tested here).
6. Host load headroom: how often load spikes starve a 1.0 CPU container; who watches `/healthz` and gets the alert.
7. Disk growth watch (86 GB free is plenty): Docker images, logs (`json-file` capped at 10m x3 per container).
8. Data-centre country and disk-encryption/provider-access policy of the VDS, for the privacy notice (O5).
9. Legal: controller details, VERBIS status, final processor list (Cloudflare, VDS host, GitHub, Apple and browser push services); the draft files carry placeholders.

## 9. Phased plan

Sizes: S under 1 week, M 1 to 3 weeks, L over 3 weeks (one developer).

### Phase 0: Telegram channel check (S, already built)
What: verify the existing Telegram channel end to end as the interim "phone control" (`crates/pm-gateway/src/channels.rs`, long polling and OpenClaw-style pairing codes, 10-minute TTL, 20 pending max, 5 per minute).
Acceptance test:
- With a real bot token, a new Telegram sender gets a pairing code, the user approves it in the app (Channels page), then a message gets an agent reply on the phone.
- An unpaired sender gets only the pairing prompt, and the spam limit refuses the 6th request in a minute.
- No inbound port is opened. The page states that Telegram sees the content (not end to end) and that approvals are not offered there; this is the reason for the relay.

### Phase 1: relay, pairing, PWA chat and approvals (L; split 1a, 1b)
1a (M): relay (`ws`, `auth` with GitHub + email, `devices`), `pm-remote-proto`, `pm-remote`, `Principal`/`FrameIo` refactor and method policy in `pm-ui-server`, in-app sign-in, Remote access card, QR pairing. Test client in Rust.
1b (M): PWA remote build, `RemoteSocket`, login, computer picker, pairing screen, mobile chat and approval screens, audit list.
Acceptance tests:
1. A fresh install, never signed in: no network traffic to agotasoft.com; everything local works (checked with a request log).
2. Sign in with GitHub (device flow, only the public client id configured) and with an email code from the app (SMTP submission through the existing mail hosting; per-address, per-IP and hourly-budget limits are exercised); terms are required on first sign-in; the account has the terms version and timestamp; bumping the version forces a new acceptance and blocks the relay until then, local use unaffected.
3. Pair a phone by QR: the desktop shows the prompt, approve, the phone lists the computer online; a QR reused after use or after 5 minutes fails; a short code needs the matching comparison number.
4. From the phone: send a message, see streamed tokens, upload a photo, abort a run; reconnect after 10 minutes of sleep resyncs history and pending approvals.
5. Trigger an exec approval on the desktop: it appears on the phone, Approve resolves it once, a second attempt gets `APPROVAL_NOT_FOUND`; a `Dangerous` approval from a phone without `approveDangerous` stays pending until the desktop confirmation dialog is accepted (`REMOTE_NEEDS_DESKTOP_CONFIRM`), and is denied when declined or on timeout.
6. Scopes: a new phone defaults to `chat`; a `read` phone cannot send (denied and logged), a `chat` phone cannot resolve approvals or write files, an `approve` phone cannot start Council or write files, no scope can call anything on the never-remote list (automated test over `advertised_methods`, plus a test that unclassified methods are denied).
7. Relay captured with a packet/log dump during a chat: no plaintext, no secrets, no tokens in URLs or logs; a tampered or replayed frame closes the session.
8. Revoke the phone from the desktop and from the account page: the live session closes within 5 s, reconnect is refused; stolen-phone drill documented and passed.
9. Kill the relay: the desktop UI keeps working; restart: the link reconnects on its own.
10. Provider API keys never leave the computer: a grep of the relay database and logs after the run finds no key material, and the method policy test shows no key-bearing method is reachable.

### Phase 2: push notifications (M)
What: Web Push (VAPID) for the PWA, push hints from desktop approvals and run completion, notification settings, service worker handlers.
Acceptance test:
- Android Chrome PWA and an iOS 16.4+ Home Screen PWA receive "An approval is waiting" with the screen locked; the payload inspected on the wire contains only `v`, `k`, `c`, `n`.
- Tapping opens the approval deep link and resolves it.
- No push is sent while the phone has a live session; bursts are coalesced; a revoked phone stops receiving pushes; expired subscriptions are removed.
- (iOS native APNs is verified in Phase 3.)

### Phase 3: iOS app (L)
What: Tauri 2 iOS target, bundled UI, Keychain, in-app scanner and universal link pairing, APNs, TestFlight. Needs O1 and the user's APNs `.p8` key (manual steps in section 6).
Acceptance test:
- TestFlight build pairs by QR, chats, resolves an approval, and receives an APNs notification with the app closed, with only the fixed localized text.
- Keys are in the Keychain with biometry required; a deleted app leaves no usable session after revocation.
- Same method-policy and revocation tests as Phase 1 pass against the iOS client.
- App Review notes ready (account method, no purchases, privacy labels).

### Phase 4: self-host documentation (S, optional)
What: a README and `docs/SELF_HOSTING.md`: Docker Compose and bare-systemd options, a Caddyfile and a Cloudflare Tunnel example, config reference, `single_user` auth mode, how to build the PWA for a custom origin, the desktop "Relay URL" setting, upgrade notes (backups are a known gap, T5).
Acceptance test: on a clean VM, following only the docs, a stranger gets a working relay, pairs a phone and approves a request in under 30 minutes; `https` is required, a plain-HTTP relay URL is refused.

### Phase 1 work breakdown (parallel ownership)

Five separately ownable pieces. Each owner touches only the files listed for them; shared files are owned by one piece
only, and everyone else asks that owner. Before anyone starts, the lead adds the empty crates to the workspace
`Cargo.toml` (`pm-remote-proto`, `pm-relay`, `pm-remote`) so no one edits the workspace file afterwards.

| Piece | Owner scope (files they may edit) | Depends on | Must not touch |
|-------|-----------------------------------|------------|----------------|
| A. Protocol and crypto: `crates/pm-remote-proto` | `crates/pm-remote-proto/**` (frames, chunking, Noise wrappers, pairing payloads, scopes, test vectors, WASM bindings in `wasm/`) | nothing (publishes the contract first) | every other crate |
| B. Relay: `crates/pm-relay` | `crates/pm-relay/**` (`main.rs`, `config.rs`, `ws.rs`, `auth/{github,email,session,terms}.rs`, `mailer.rs`, `devices.rs`, `offers.rs`, `limits.rs`, `obs.rs`, `admin.rs`, `db/migrations/`, `Dockerfile`, `deploy/compose.yml`, tests) | A (frame types, scopes) | desktop, UI, `pm-ui-server` |
| C. Desktop core: `pm-ui-server` changes | `crates/pm-ui-server/src/{conn.rs,ctx.rs,server.rs,translate.rs,hub.rs,policy.rs (new)}`, `methods/mod.rs` (method registration), `methods/feat_access/remote.rs` (new), `methods/feat_access/access.rs`, `methods/approvals.rs` (pending desktop confirmation), tests | A (scope names) | `crates/pm-remote`, `apps/**` |
| D. Desktop RemoteLink: `crates/pm-remote` | `crates/pm-remote/**` (`link.rs`, `account.rs`, `devices.rs`, `pairing.rs`, `audit.rs`), `crates/pm-store` migration for `remote_*` tables, `apps/desktop/src-tauri/src/{runtime.rs,lib.rs}`, `tauri.conf.json` if needed for tray | A, C (the `RemoteControl` trait and `attach_remote`), B (API for integration tests) | `crates/pm-ui-server/**`, `apps/ui/**` |
| E. PWA transport: `apps/ui` remote build | `apps/ui/ui/src/remote/**` (`remote-socket.ts`, `relay-client.ts`, `noise-bridge.ts`, `pairing.ts`, `key-store.ts`), `apps/ui/ui/src/pages/remote/**` (login, computer picker, pairing, mobile approval screen), `apps/ui/ui/src/main.remote.ts`, remote build config, `sw.js`, `manifest.webmanifest` | A (WASM), B (HTTP API) | `pages/access/**`, `pages/devices/**`, i18n files of piece F |
| F. Access page UI | `apps/ui/ui/src/pages/access/remote-section.tsx` and its CSS and tests, additions in `pages/devices/` (remote activity list, "via relay" badge), `src/i18n/locales/en-remote.ts`, `polymind/tr-overrides.json` entries | C (the `polymind.remote.*` method shapes) | `src/remote/**`, `pages/remote/**` |

Contracts to freeze in the first two days (a short `docs/REMOTE_CONTRACTS.md` owned by the lead, or comments in the
crates above), so pieces can be built against stubs:
1. Relay frame format and constants (section 5): owner A, consumers B, D, E.
2. Relay HTTP API: `/v1/auth/{github,email}/start`, `/v1/auth/poll`, `/v1/auth/refresh`, `/v1/devices`, `/v1/offers`, `/healthz`, request and response JSON and error codes (`TERMS_REQUIRED`, `RATE_LIMITED`, ...): owner B, consumers D, E.
3. `polymind.remote.*` methods and the `polymind.remote.changed` event payloads, plus the `RemoteControl` trait and `UiServer::attach_remote`: owner C, consumers D, F.
4. Scope names (`read`, `chat`, `approve`, `full`, flag `approveDangerous`) and the method classification table of section 5: owner C (as `policy.rs`), reviewed by A.

Suggested merge order: A first (small), then B and C in parallel, then D and E in parallel (against B and C), F any time
after the C contract. Each piece ships its own tests; the Phase 1 acceptance tests above are run by the lead once all
pieces are merged. Piece-level done checks:
- A: round-trip vectors for XX, XXpsk3 and IK; chunking of a 5 MiB message; WASM and native produce the same transcript for the same keys.
- B: two test clients (desktop and phone role) exchange 10 MB through the relay; revoked device refused; rate limits trigger; logs contain no tokens (redaction test); `Mailer` fake used in tests.
- C: unclassified-method-denied test; `chat` principal cannot resolve approvals; dangerous approval stays pending until a desktop confirm; loopback behaviour unchanged (existing tests pass byte for byte).
- D: the desktop pairs with a Rust test phone through a local relay; reconnect after relay restart; sign-out stops the link.
- E: the UI connects through `RemoteSocket` to a local relay and desktop, chat streams, approval screen works on a 375 px viewport.
- F: the card shows all four states; revoke and scope change call the right methods; Turkish strings present.

### Order and dependencies

```
Phase 0 (check) --> Phase 1a --> Phase 1b --> Phase 2 --> Phase 3
                        \------------------------------> Phase 4 (any time after 1b)
```
All decisions T1 to T6 are taken, so 1a can start. O1 before Phase 3; O2 before the desktop settings land in 1a; O4 before email sign-in ships.

## 10. Open risks
- Web E2E honesty: the PWA cannot be more trustworthy than the host that serves it (section 4); documented and mitigated, fully solved only by the native app or self-hosting the PWA.
- The desktop must be awake and the app running for anything to work; close-to-tray and keep-awake (O2) reduce but do not remove this.
- `snow` in WASM, the `__openclawTransport` hook preconditions and Tauri iOS plugins each need a short spike at the start of their phase (noted above).
- Method classification must stay complete as the server adds methods; the denied-by-default test is the guard.
- Legal items (privacy notice, VERBIS, processors list) need a person's review before public launch.
