# Polymind remote client (phone / PWA) - dev harness and notes

Piece E of `docs/REMOTE_ACCESS.md`. A small, separate web app (vanilla TypeScript, about 90 KB JS plus 300 KB WASM) that talks to the
relay (`pm-relay`) and tunnels the unchanged gateway v4 JSON frames to a paired desktop through relay WebSocket + Noise IK.

## Layout

| Path | What |
| --- | --- |
| `src/remote/wasm/` | vendored `wasm-bindgen --target web` output of `pm-remote-proto` (frames, chunking, Noise XXpsk3/XX/IK, pairing URL, hello signing). Loaded lazily (`proto.ts`). Rebuild: `remote-dev/build-wasm.sh` |
| `src/remote/` | protocol client: `relay-client.ts` (HTTP API, refresh, device flow), `relay-connection.ts` (WS, HELLO/AUTH, ping/pong), `noise-bridge.ts`, `remote-socket.ts` (WebSocket-shaped transport), `reconnect.ts` (backoff + state machine), `send-queue.ts`, `pairing.ts`, `key-store.ts`, `device.ts`, `gateway-lite.ts` (gateway v4 session, resync), `chat-model.ts`, `app.ts` (state), `transport.ts` (hook for the full UI), `i18n.ts` (EN + TR) |
| `src/pages/remote/` | screens: login, terms, computers, pair, chat, approvals, activity, settings, shell/router, `remote.css` |
| `src/main.remote.ts`, `src/remote/index.html` | entry; CSP meta is stamped in at build time |
| `public-remote/` | `sw.js`, `manifest.webmanifest`, `config.json` (relay URL, terms URL), icons |
| `vite.remote.config.ts` | build to `apps/ui/dist/remote-ui` (never `dist/control-ui`) |
| `remote-dev/` | this harness: `dev-stack.ts`, `fake-desktop.ts`, `memory-relay.ts`, `e2e/` |

## Commands (from `apps/ui/ui`)

```sh
node_modules/.bin/vite build --config vite.remote.config.ts      # same as "pnpm build:remote"; output apps/ui/dist/remote-ui
npx --yes vitest@latest run --config src/remote/vitest.config.mjs # unit tests (also "pnpm test:remote"); vitest is not a dependency
npx --yes -p typescript -p @types/node tsc -p tsconfig.remote.json # type check
```

Build env: `REMOTE_RELAY_ORIGIN` (CSP connect-src, default `https://polymind-relay.agotasoft.com`), `REMOTE_OUT_DIR`,
`REMOTE_CSP_EXTRA_CONNECT`. The relay URL and terms URL used at runtime come from `/config.json` (not baked in).
If you use pnpm, run `git checkout apps/ui/pnpm-workspace.yaml` afterwards (pnpm rewrites it).

## Local end-to-end stack (REAL desktop)

`crates/pm-remote/examples/remote_dev_desktop.rs` is the dev desktop: the real `pm-relay` (as a library: fake GitHub and fake mailer,
file database, tracing log in a temp dir), the real `UiServer` with a scripted provider and the real `RemoteLink` (in-memory secret
store, never the macOS keychain), a recording TCP proxy in front of the relay, the static phone app and a loopback control API.
Nothing reaches the real relay, GitHub or SMTP.

```sh
export PATH=$HOME/.cargo/bin:$PATH
REMOTE_RELAY_ORIGIN=http://127.0.0.1:19271 node_modules/.bin/vite build --config vite.remote.config.ts      # -> apps/ui/dist/remote-ui
cargo run -p pm-remote --example remote_dev_desktop -- --base 19271                                          # prints the URLs, then READY
```

Ports (base B): relay URL seen by desktop and phone = recording proxy B, phone app B+2, control API B+4, real relay B+5.
Open `http://127.0.0.1:B+2/`, sign in: GitHub (`POST /github/authorize?on=1`) or email (`GET /mail/last?to=owner@example.test`).
Desktop side first: `POST /signin` (email, accepts terms) then `POST /enable`.

Control API (`GET /` lists it): `GET /state`, `POST /signin|/signout|/enable?on=`, `POST /offer[?short=1]` (QR link, or short code with
an empty `link`), `POST /pair/approve?scope=&dangerous=`, `/pair/deny`, `/pair/cancel`, `POST /approval?kind=normal|dangerous` (the
desktop's own chat asks for a Write or a Dangerous tool; any phone message starting with `edit` or `danger` does the same),
`POST /approval/resolve?id=&decision=`, `GET /confirmations`, `POST /confirm?id=&allow=1|0` (desktop confirmation of a dangerous
approval), `POST /scope?scope=&dangerous=` (live, all phones), `POST /revoke-phones`, `POST /relay/stop|start|restart`, `GET /audit`,
`GET /mail/last`, and count-only greps that never echo the needle: `GET /log/count`, `/wire/count`, `/relaydb/count?needle=`,
`GET /wire/requests` (HTTP request lines seen on the wire), `POST /quit`.

`e2e/run.sh` builds the example and the web client for the local origin, starts the stack, drives headless Chrome at 375x812 through
`e2e/e2e.mjs`, stops everything and rebuilds the default web build (`CDP_DRIVER=/abs/cdp.mjs`, `E2E_BASE`, `E2E_CDP`, `E2E_SHOTS`).
Steps: no traffic before sign-in, GitHub login with terms gating, QR-link pairing with desktop approval (candidate shown, scope
`approve`, reused QR refused, fragment removed), chat streaming in pieces, normal approval (audit row, second answer stale), dangerous
approval pending until the desktop confirms, dangerous approval declined, scope check (a phone lowered to `chat` is refused with
`REMOTE_METHOD_DENIED`, a reload shows no approve rights, `read` cannot send), relay stopped and restarted (both sides reconnect),
wire/log/db check (no chat text, provider key, pairing secret or token), Turkish switch, short-code pairing with equal 6-digit
numbers (also across the 20 s `waiting` keep-alive), denied and cancelled pairing, email login, revoke closes the live session
within 5 s and reconnect is refused. It also asserts no CSP violation and no page error.

The old Node harness (`dev-stack.ts`, `fake-desktop.ts`, `memory-relay.ts`) is kept for the unit tests and for UI work without Rust;
it is no longer the acceptance check.

## Design notes and decisions

* **Own small app, not the full UI.** The spike showed that the full UI would work through `window.__openclawTransport` only together
  with `<html data-openclaw-id-enabled="true">` (a side effect: OpenClaw-ID labs paths and web-push reconcile are enabled), and the full
  UI assumes a local server (token auth, static assets, many RPCs). `createBrowserGatewaySocket` itself only uses
  `addEventListener(open|message|close|error)` and `close()`, so `RemoteSocket` is drop-in. `transport.ts` provides the hook
  (`installUiTransportHook`) for the full UI but it was NOT exercised against the real full UI.
* **One RemoteSocket = one relay WS + one Noise session = one gateway connection.** Reconnect policy is outside the socket
  (`reconnect.ts` reducer: 1-60 s backoff with jitter, floors for rate limit 10 s / overloaded 3 s / offline 5 s; fatal on revoked,
  unauthorized, terms, account deleted). Wake from background (visibilitychange, online, pageshow) probes the socket (PING with 10 s
  PONG deadline) and reconnects if dead.
* **Resync after wake or reconnect** (`gateway-lite.ts` `onReady(hello, reconnect=true)`, `pages/remote/chat.ts`): re-send `connect`,
  then `sessions.messages.subscribe {key}`, `chat.history {sessionKey}` (replaces local lines, keeps unsent ones), `exec.approval.list`
  and `plugin.approval.list` (replaces approval cards; ids that vanished are marked handled elsewhere). Streams in flight are not
  resumed; the history read shows the final text.
* **Send queue**: 1 MiB cap (frames sealed lazily in order, a single oversized message is still admitted, overflow closes with 1013),
  client side rate limiter 15 frames/s burst 40 (relay allows 20/s burst 100). Reassembly cap 8 MiB (close 1009).
* **Pairing**: the `#fragment` is read once from `/p#...`, removed with `history.replaceState`, held in memory, never sent anywhere or
  logged. The phone pins the desktop key from the QR (XXpsk3) and checks it equals the relay's record; short-code pairing (XX) shows the
  6-digit comparison number. The desktop (pm-remote) reports the outcome as one sealed JSON
  `{"polymind":"pairing","status":"approved|denied|cancelled|waiting"}` and then closes normally (`waiting` is a keep-alive every
  20 s). `pairing.ts` reads it; the older signals (first gateway DATA frame, bare CLOSE NORMAL = approved) remain as fallback. The phone
  then closes the pairing session and opens a fresh IK session. The phone is enrolled at the relay (`POST /v1/devices` with the same
  X25519 key it uses in Noise) before it pairs, which the desktop requires (`PHONE_NOT_ENROLLED` otherwise).
* **State is per relay origin**: a QR naming a different relay than `config.json` never gets our tokens; the page warns and offers
  "use that relay", which signs in again there.
* **Key store limits** (`key-store.ts`): device keys (Ed25519 seed, X25519 private) are AES-GCM encrypted with a non-extractable
  WebCrypto key held in IndexedDB. This keeps keys out of backups and casual dumps of the DB, but script running on this origin (XSS)
  can still use them, and it is not hardware backed. Tokens are stored in IndexedDB in clear (needed to refresh). No cookies, no
  localStorage except the language choice. Clearing site data removes the phone identity; remove the phone in the account then.
* **No innerHTML anywhere**; all text through `textContent`. `h()` sets `style` through CSSOM because the CSP forbids inline style
  attributes. Links from the relay (GitHub verification URI) are only shown when http(s) on a safe host.
* **Not implemented**: Web Push subscription (the relay has no push endpoint yet; `sw.js` has a `push` / `notificationclick` stub that shows
  a fixed local string and validates the payload), WebAuthn app lock, jsQR fallback for browsers without `BarcodeDetector` (they get
  "paste the link or type the short code"), audit of the phone's actions beyond the local activity list and the relay account events.

## Static host: CSP and headers

The built `index.html` already carries this CSP as a meta tag (stamped by `vite.remote.config.ts`); serve the same as a header, plus the
header-only directives:

```
Content-Security-Policy: default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:; media-src 'self' blob:; connect-src 'self' https://RELAY wss://RELAY; manifest-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'; frame-ancestors 'none'
X-Content-Type-Options: nosniff
Referrer-Policy: no-referrer
Cross-Origin-Opener-Policy: same-origin
Permissions-Policy: camera=(self), microphone=(), geolocation=()
Strict-Transport-Security: max-age=31536000
```

* `'wasm-unsafe-eval'` is needed only to compile the WASM module; there is no inline script, no eval, no inline style.
* Serve `*.wasm` as `application/wasm`; `index.html` and `sw.js` with `Cache-Control: no-cache`; hashed `/assets/*` immutable;
  `/config.json` with `Cache-Control: no-store`.
* SPA fallback: unknown paths without a file extension, and especially `/p` (the pairing link), return `index.html`.
* The relay must list the app origin in `PM_RELAY_ALLOWED_ORIGINS` (CORS and WS Origin check).

## Unverified

Real camera and `BarcodeDetector` scanning, iOS Safari / standalone PWA behaviour (install flow, IndexedDB eviction, background
suspension), real Web Push, a real SMTP provider, GitHub's real device flow, production hosting headers, the full-UI transport hook
against the real full UI, long background sleep on a phone (only simulated by relay stop/start), the desktop confirmation dialog in the
real desktop shell (the e2e answers through the loopback `polymind.remote.confirmApproval`), `hello-ok auth.method:"device"` is only
recorded (`HelloInfo.authMethod`), not asserted in the browser.
