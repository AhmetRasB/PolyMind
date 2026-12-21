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

## Local end-to-end stack

```sh
export PATH=$HOME/.cargo/bin:$PATH; cargo build -p pm-relay        # target/debug/relay
REMOTE_RELAY_ORIGIN=http://127.0.0.1:19262 REMOTE_OUT_DIR=/tmp/pm-remote-ui node_modules/.bin/vite build --config vite.remote.config.ts
REMOTE_UI_DIR=/tmp/pm-remote-ui node remote-dev/dev-stack.ts --base 19262     # Node 24 (type stripping)
```

`dev-stack.ts` starts, on 127.0.0.1 (base = 19262): the REAL relay binary (base), a fake GitHub (base+1), the static app server with
SPA fallback, CSP and security headers (base+2), a fake SMTP server (base+3) and a control API (base+4). It signs a fake desktop in with
the fake GitHub, enrols it, and runs `FakeDesktop` (the WASM module in Node: Noise responder for IK/XXpsk3/XX, stub gateway or a proxy
to a real `ui_dev --demo` gateway with `--proxy ws://127.0.0.1:PORT/ --proxy-token TOKEN`).

* Open `http://127.0.0.1:19264/`, tick the terms box, "Continue with GitHub", then
  `curl -XPOST localhost:19266/github/authorize?on=1` (what you would do on github.com). Email login: the code is at
  `curl localhost:19266/mail/last?to=dev-user@example.test`.
* Control API (all on base+4): `GET /state`, `POST /offer` (QR link) and `POST /offer?short=1` (short code), `POST /pair-mode?mode=manual|auto`,
  `POST /pending/decide?allow=1|0`, `POST /approval[?dangerous=1]`, `POST /confirm?id=..&allow=1`, `POST /revoke-phones`,
  `POST /forget-phones`, `POST /relay/restart`, `GET /audit`, `GET /relay-log`.
* The relay has no dev mailer mode. The harness instead gives it a fake SMTP server over implicit TLS with a throw-away self-signed
  certificate for `localhost`, trusted through `SSL_CERT_FILE` (works with the relay's rustls-native-certs on macOS, verified). If a
  platform ignores `SSL_CERT_FILE` the email step cannot run; what would remove the need is a relay option such as
  `PM_RELAY_DEV_MAILER=file` or `PM_RELAY_SMTP_TLS=insecure` (not added: crate is not ours).
* `e2e/run.sh` builds, starts the stack, drives headless Chrome at 375x812 through `e2e/e2e.mjs`, and stops everything
  (`CDP_DRIVER=/abs/cdp.mjs`, ports `E2E_BASE`, `E2E_CDP`). Steps: GitHub login with terms gating, QR-link pairing, streamed chat, normal
  approval, dangerous approval (needs desktop confirm), relay restart reconnect, Turkish switch, email login, short-code pairing with
  equal 6-digit comparison numbers, denied pairing, revoked device refused. It also asserts no CSP violation and no page error.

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
  6-digit comparison number. ASSUMPTION (contract section 3 was a placeholder when this was built): pairing is complete when the
  desktop sends its first DATA frame or CLOSE NORMAL after approving; the phone then closes the pairing session and opens a fresh IK
  session. If pieces C/D choose another completion signal, only `pairing.ts` changes.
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
suspension), real Web Push, the real Rust desktop side (pieces C and D: the fake desktop follows the frozen contract and the proto
test vectors), a real SMTP provider, GitHub's real device flow, production hosting headers, the full-UI transport hook against the real
full UI, long background sleep on a phone (only simulated by relay restart and socket kill).
