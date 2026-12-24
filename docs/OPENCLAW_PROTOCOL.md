# OpenClaw Control UI <-> Polymind: gateway protocol spec

Audience: the Rust engineer who implements the `pm-openclaw` gateway adapter (a WebSocket + HTTP server inside the Polymind
backend that the unmodified OpenClaw Control UI talks to). It is written so that you do not have to read OpenClaw.
Every schema cites the OpenClaw source file it was taken from. Source root used below:

* `OC/` = a local clone of `openclaw/openclaw` (OpenClaw repo, MIT, release train 2026.x)
* `GP/` = `OC/packages/gateway-protocol/src` (TypeBox schemas = the wire contract; protocol version **4**)
* `GC/` = `OC/packages/gateway-client/src` (client state machine, stream projection)
* `SG/` = `OC/src/gateway` (the real Node server; read-only reference for behaviour)
* `UI/` = `OC/ui/src` (the SolidJS app)

Scope of this document: WebSocket/HTTP contract only, no code. How it was produced: schemas read from `GP/`, behaviour
verified against the UI call sites and reducers in `UI/` and `GC/` (not only the schemas). Items I could not verify are
listed in "Open items" at the end of each part.

---

## 0. Executive summary (read this first)

1. **The protocol is much larger than the "~140 methods" estimate.** The UI source contains about **350 distinct RPC
   method names** (`UI/**` call sites, list in `app2.txt`/appendix of part C), ~60 event names, 3.8k non-test TS files and
   ~40 pages (chat, sessions, agents, config, cron, channels, plugins, skills, templates, talk, terminal, worktrees,
   boards, multi-user sharing, device pairing ...). Polymind only needs a small core of it, and the UI is designed to
   degrade by itself (see 0.2). Phase A below is ~55 methods + ~12 events.
2. **The single most useful lever is advertisement gating.** The UI calls a method only if it is listed in
   `hello-ok.features.methods` *and* the granted scopes allow it (`UI/lib/gateway-methods.ts`:
   `isGatewayMethodAdvertised`, `canCallGatewayMethod`, `canPresentGatewayMethod`). Buttons/panels for unadvertised
   methods are hidden or disabled with a reason, never called. So: **advertise only what you implement**, grant
   `operator.admin` (it satisfies every other scope), and the rest of the UI "just disappears" cleanly. An unknown method
   that is called anyway gets `{ok:false,error:{code:"INVALID_REQUEST",message:"unknown method: <m>"}}`
   (`SG/server-methods.ts:418`); the UI shows it as an inline callout/toast and never crashes on it.
3. **Build blocker (affects the "take the UI unchanged" plan).** `UI/**` imports **448 distinct modules (617 files)
   from the OpenClaw repo outside `ui/`** (`../../../src/shared/*` e.g. `listeners.js`, `deferred.js`,
   `operator-scope-compat.js`; `src/gateway/control-ui-*`; `src/state/user-profiles`; `src/plugin-sdk/control-ui`;
   `src/canvas/wrap`; `src/chat/tool-content`; `src/agents/tool-display-call`; `src/cron/*`; `src/config/*`; `src/infra/*`)
   plus pnpm workspace packages (`packages/*`). Many are type-only (erased by Vite) but dozens are runtime imports. The sparse
   clone (`ui/`, `packages/`, `src/gateway`, `src/shared`, `src/chat`, ...) is therefore **not buildable as-is**. Plan to
   vendor the **full monorepo tree at a pinned tag** (or at least the audited `src/` subtrees) and build with
   `pnpm --filter openclaw-control-ui build` (`ui/package.json`; prepare step `scripts/prepare-protocol-validators.mjs`),
   then ship the resulting `dist` as static assets of the Rust server. Not verified: whether the published `openclaw` npm
   package carries a prebuilt `dist/control-ui` that could be used instead (the real gateway serves a "bundled" build,
   `hello.server.controlUiBuildSource:"bundled"`).
4. **Auth for a loopback desktop app is easy**: one random token per install, delivered to the UI through the URL
   fragment (`http://127.0.0.1:<port>/#token=<token>`, `UI/app/startup-settings.ts:193`). The UI *does* generate an
   ed25519 device identity and signs the challenge, but a Rust server may accept it without verification (or verify it,
   Section 1.5). Pairing can be skipped entirely.
5. **The streaming contract is strict in a few places** (details in part A): `chat` events need per-run `seq`, `runId`,
   `sessionKey`; every `delta` needs `deltaText` and should also carry the cumulative `message`; exactly one terminal
   event (`final|aborted|error`) per run; `chat.send` must be acked within 60 s (first-reply watchdog) and *before* any run
   event; `sessions.messages.subscribe` must exist (history hydration waits on it); `tick` + `health` must work (silence
   watchdog).
6. **Provider/key management has a real home in the UI** (`models.auth*` + `models.probe` -> Settings > Model providers)
   and so does MCP (config `mcp.servers` + `tools.effective`), cron (`cron.*`), channels (`channels.status` + config),
   approvals (`approval.resolve` + `exec.approval.*` events), projects (`projects.*`). Polymind features **with no OpenClaw
   surface**: MCP marketplace, media studio, compare/council, local-model runtime management, routing-pref editor, Plan/Act
   toggle, checkpoint restore. Section 5 says where each should go (many can ride on the generic config-schema renderer
   with **zero UI code**).

### 0.1 Files of this spec

| Part | Content |
|---|---|
| 1 | Transport, HTTP surface, handshake, auth, hello-ok, keepalive, reconnect, seq/gap, errors |
| A | Chat / agent run streaming, events, history, approvals (the critical part) |
| B | Sessions, agents, models, users, projects, tools/skills/commands, session events, data model |
| C | Config RPC (+ schema/uiHints), cron, channels, approvals RPC, plugins/MCP apps, model auth, misc/ops methods |
| 5 | Mapping to Polymind APIs, gaps, where Polymind-only features fit |
| 6 | Phase A / Phase B method+event sets, implementation order, risks |
| 7 | Polymind methods and events that tell other windows about a change, with their payloads |

### 0.2 Legend used in all parts

* **REQ** - UI is unusable or blocks without it. **DEG** - UI degrades (panel hidden/disabled/error callout) if unadvertised or
  failing. **OPT / STUB** - safe to omit, or answer with an empty result.
* "closed object" = TypeBox schema with `additionalProperties:false`. The real server rejects unknown *params*; a Rust
  server should be **lenient** on input (serde without `deny_unknown_fields`) because the UI sends extra fields
  (e.g. `chat.send.__controlUiReconnectResume`). Results are read defensively by the UI; unknown result fields are ignored.
* Timestamps are unix **milliseconds** unless the field name says otherwise (`signedAt`, `ts`, `*AtMs`, `*At`).

---

## 1. Transport, handshake, auth, keepalive (Part 1)

### 1.1 HTTP surface the Rust server must provide

The UI is a static SPA plus a tiny HTTP bootstrap; everything else is WebSocket.

| Route | Needed | Notes |
|---|---|---|
| `GET /` and SPA fallback for every non-asset path (`/chat/...`, `/settings/...`) | REQ | Serve the built `ui/dist` with `index.html` fallback. `basePath` defaults to `""` (root). Real gateway can mount under a prefix; keep `""`. |
| static assets (`/assets/*`, wasm/workers, fonts) | REQ | Serve with correct MIME types; the build uses workers + wasm (ghostty, mediabunny). Real server sends a CSP (`SG/control-ui-csp.ts`); you may send a permissive one for loopback. |
| `GET /control-ui-config.json` (also `/__openclaw__/control-ui-config.json` when basePath is `""`) | REQ | JSON `ControlUiBootstrapConfig` (`SG/control-ui-bootstrap-contract.ts`). Fetched by `UI/app/config.ts:218` with `Authorization: Bearer <token>` when a token is known. Minimal body below. |
| `GET /<basePath>` WebSocket upgrade (same path as the page, same origin) | REQ | See 1.2. |
| `GET /avatar/<agentId>`, `/api/users/<id>/avatar`, `/__openclaw__/assistant-media`, `/api/artifacts/download/...`, `/api/sessions/files...` | OPT | Only needed for custom avatars / generated-media / file downloads. Missing routes -> broken image, no crash. |
| MCP-app sandbox HTTP (`SG/mcp-app-sandbox-http.ts`), plugin asset routes, canvas/board routes, `/v1/responses` | OPT | Phase C. |

Minimal `control-ui-config.json` (all fields optional except `basePath`, `assistantName`, `assistantAvatar`; names from
`ControlUiBootstrapConfig`):

```json
{
  "basePath": "",
  "assistantName": "Polymind",
  "assistantAvatar": "P",
  "assistantAgentId": "main",
  "serverVersion": "0.1.0",
  "serverBuildId": "<same value as hello.server.buildId>",
  "terminalEnabled": false,
  "uploadsEnabled": true,
  "cliAgentsEnabled": false,
  "openclawIdEnabled": false,
  "chatBubblesEnabled": true,
  "configReadOnly": false,
  "newSessionModelDefaults": "configured",
  "preferences": { "profileId": "local", "config": {}, "entries": {} }
}
```

`openclawIdEnabled:false` hides the OpenClaw-ID account feature; `terminalEnabled:false` hides the terminal route.
`UI/app/config.ts` also reads the same object from `<html data-openclaw-bootstrap-config='...'>` when the server inlines it into
`index.html` (saves a round trip; optional).

### 1.2 WebSocket URL, origin, frames

* URL = same origin as the page: `ws://127.0.0.1:<port>` + `basePath` (`UI/app/settings.ts:134 deriveDefaultGatewayUrl`: `proto://location.host + basePath`).
  In dev-server mode the UI would use port 18789; ignore. So **serve the UI and the WS from the same axum listener**, and load
  the Tauri webview from `http://127.0.0.1:<port>/#token=<token>` (loopback is a secure context, so `crypto.subtle` Ed25519 works;
  a `tauri://` origin would work too but then WS is cross-origin and you must allow that Origin).
* Text frames only, JSON, one frame per WS message. No subprotocol. Client uses permessage-deflate if offered (optional).
* Frame types (`GP/schema/frames.ts`; discriminator `type`):

```jsonc
// request  (client -> server)
{ "type":"req", "id":"<non-empty string, unique per connection>", "method":"<name>", "params":{...}?, "traceparent"?:"<=128", "expectedProfileId"?:"..." }
// response (server -> client): exactly one per request id
{ "type":"res", "id":"<same id>", "ok":true,  "payload":{...}? }
{ "type":"res", "id":"<same id>", "ok":false, "error":{ "code":"INVALID_REQUEST", "message":"...", "details"?:{...}, "retryable"?:bool, "retryAfterMs"?:int } }
// event    (server -> client)
{ "type":"event", "event":"<name>", "payload":{...}?, "seq"?:int>=0, "stateVersion"?:{"presence":int,"health":int}, "recipientProfileId"?:"..." }
```

* `error.code` and `error.message` are non-empty strings. Codes the UI interprets (`GP/gateway-error-codes.ts`):
  `INVALID_REQUEST` (bad params / unknown method / conflicts; the default), `FORBIDDEN` (scope; with
  `details:{code:"MISSING_SCOPE",missingScope,requiredScopes}`), `UNAVAILABLE` (transient; with `retryable:true` and optional
  `retryAfterMs` the UI retries reads), `NOT_PAIRED`, `APPROVAL_NOT_FOUND`. Method-specific `details.code` values are listed where
  relevant (`CRON_JOB_NOT_FOUND`, `WIZARD_NOT_FOUND`, `APPROVAL_ALREADY_RESOLVED`, `USER_PREFS_LIMIT_EXCEEDED`, ...). Everything else
  is shown as text.
* A request frame is validated against `RequestFrameSchema`; anything else before `connect` closes the socket with
  `1008 "invalid-handshake"` (`SG/server/ws-connection/message-handler.ts:285-336`).
* Max sizes: advertise `policy.maxPayload = 26214400` (25 MiB, real value `SG/payload-limits.ts`), `maxBufferedBytes = 52428800`.
  Close `1009` for oversize pre-auth frames.

### 1.3 Handshake sequence (exact)

```
S: (socket open)                 event connect.challenge { nonce, ts, capabilities? }     <- sent IMMEDIATELY on open
C: req  connect                  { minProtocol:4, maxProtocol:4, client:{...}, role, scopes, device?, auth?, caps:[...], ... }
S: res  ok hello-ok              { type:"hello-ok", protocol:4, server, features, snapshot, policy, auth, ... }
S: events begin (tick every tickIntervalMs, ...)
C: sessions.subscribe, sessions.list, agents.list, users.self, models.list, config.get, ... (concurrently)
```

* **The server MUST send `connect.challenge` first.** The UI runs in `handshake.mode = "require-challenge"` with a 30 s timeout
  (`GC/protocol-client.ts:224-255`, `DEFAULT_PREAUTH_HANDSHAKE_TIMEOUT_MS = 30000`, `GC/timeouts.ts`); no challenge -> client
  closes `1008 "connect challenge timeout"` and reconnects forever.
* `connect.challenge` payload: `{ "nonce": "<uuid, non-empty>", "ts": <unix ms int>, "capabilities": [] }`. `ts` MUST be a safe
  non-negative integer (client signs it; `null` ts aborts with "challenge timestamp invalid"). Send `capabilities: []`
  (`GP/server-capabilities.ts` lists optional server caps such as `model-catalog-snapshot`; omitting them keeps the UI on the
  plain code paths: no `connect.params.modelCatalog`, no compact model snapshots, no `session-list-exclude-subagent-keys`
  request variants). Real server sends 4 caps (`SG/server/connection.ts:331`); **do not**.
* The first request MUST be `connect`; its `id` is arbitrary. Server must answer within the client's connect timeout
  (`GC/timeouts.ts`, ~30 s; after that client closes `4000 "connect timeout"`).
* After `hello-ok` the client sets `maxPayloadBytes = policy.maxPayload` for outgoing requests and starts the inbound-silence
  watchdog from `policy.tickIntervalMs` (1.7).

### 1.4 `connect` request params (`ConnectParamsSchema`, `GP/schema/frames.ts`; built by `UI/api/gateway-connect-plan.ts`)

What the Control UI actually sends:

```json
{
  "minProtocol": 4, "maxProtocol": 4,
  "client": {
    "id": "openclaw-control-ui", "version": "control-ui", "buildId": "<UI build id>", "platform": "Win32",
    "deviceFamily": "Mac"?, "mode": "webchat", "instanceId": "<uuid>"?, "timeZone": "Europe/Istanbul"
  },
  "role": "operator",
  "scopes": ["operator.admin","operator.read","operator.write","operator.approvals","operator.questions","operator.pairing"],
  "device": { "id":"<sha256-hex of raw pubkey>", "publicKey":"<base64url raw 32-byte ed25519 pubkey>",
              "signature":"<base64url ed25519 signature>", "signedAt": <challenge ts>, "nonce":"<challenge nonce>" },
  "auth": { "token":"<t>", "password":"<t>"  },
  "caps": ["agent-kind","approvals","approval-review-evidence","template-greeting-pending","template-scripts",
           "terminal-offset-seq","terminal-session-metadata","terminal-upload-path-style","tool-events","compact-tool-events",
           "google-live-interactions-webrtc","chat-only-assistant-text","chat-queue-status","chat-history-compact-delta-v1",
           "hello-health-on-demand","health-summary","hello-presence-self","secret-store-owner","session-scoped-events",
           "session-editor-attachment-warnings","session-editor-inline-video","personal-session-pins","presence-deltas",
           "presence-on-demand","chat-cursor-commands-on-demand","chat-history-silent-reply","session-search-match-lines",
           "session-row-deltas","session-event-field-refs","roster-message-bodies-optional","inline-widgets",
           "invite-pending-profiles","model-selection-policy","model-wait-status","long-operation-receipts-v1",
           "optional-auth-account-name","question-form-message","question-requester-session","ui-agent-github-settings",
           "ui-commands","ultrafast","update-host-install","usage-refreshing","hello-feature-catalog-v1[:<rev>]"],
  "userAgent": "<navigator.userAgent>", "locale": "tr",
  "includeSessionMessageBodies": true?
}
```

Notes:
* `auth.token` and `auth.password` are both set to the same string when only a token is known
  (`selectedAuth.authPassword ??= authToken`). Compare against your token for either field.
* `auth` is absent when the UI has no token (first load without fragment). Reply with the error in 1.6.
* `device` is present whenever the browser can create the identity (always on loopback); absent otherwise.
* All `caps` are **hints**; none grants authorization. Only `hello-feature-catalog-v1` changes the response shape (1.5);
  **ignore it** and always send the full `features` object (the UI handles that: `UI/api/gateway-hello-feature-catalog.ts`
  only errors when it receives `catalogUnchanged:true` it did not ask for). Capability effects relevant to streaming are in
  part A.2.3.
* `client.id` is `openclaw-control-ui` (`GP/client-info.ts`); mode `webchat`. Do not branch on it.

### 1.5 Auth: what the UI requires, what a loopback app can skip

Order of credentials the UI offers (`UI/api/gateway-connect-plan.ts selectBrowserGatewayConnectAuth`, `GC/connect-auth.ts`):
bootstrap token (from `#bootstrapToken=`; not used) > explicit token/password (from `#token=`/login gate) > stored device token
(`hello.auth.deviceToken` from an earlier connect) . If the server never returns `auth.deviceToken`, the UI keeps using the
token. **Recommended policy ("auth mode token", `snapshot.authMode:"token"`):**

1. Generate a random 256-bit token at first run, keep it in the OS keychain (`keyring`), pass it to the webview via
   `#token=<token>`. The UI persists it in sessionStorage per gateway URL (`persistSessionToken`) and re-sends on reconnect.
2. On `connect`: accept iff `auth.token == token || auth.password == token` (constant-time compare). Origin check on the HTTP
   upgrade: allow only `http://127.0.0.1:<port>`, `http://localhost:<port>` (+ your Tauri origins). Bind to `127.0.0.1` only.
3. **Device identity can be skipped.** Do not require `device`; if present, either ignore it or verify it (optional
   defence in depth): `deviceId = lowercase hex SHA-256(raw 32-byte pubkey)`, `publicKey = base64url(raw pubkey)` (no padding),
   signature = base64url(Ed25519(UTF-8 payload)), payload (v2, `GC/device-auth.ts buildDeviceAuthPayload`) =
   `"v2|" + deviceId + "|" + client.id + "|" + client.mode + "|" + role + "|" + scopes.join(",") + "|" + signedAt + "|" + token + "|" + nonce`
   where `token` is the shared token used for the connection (empty string when none), `nonce` = the challenge nonce, and
   `signedAt` should equal the challenge `ts` (reject if |now-signedAt| is large). A v3 payload (adds lowercase platform|deviceFamily) exists for
   native clients; the browser uses v2.
4. **Can the UI connect with just a token? Yes.** No pairing, no device token, no scope upgrade flow is needed as long as
   `hello.auth` carries `role:"operator"` and `scopes:["operator.admin", ...]` (below) and you never emit
   `PAIRING_REQUIRED`. `authMode:"none"` (accept any connect, `hello.auth.method:"none"`) also works on loopback but removes the only
   defence against other local web pages that can open a WS to localhost; not recommended.
5. `hello.auth.deviceToken`: **omit**. (If you return one the UI stores it as the credential for later connects
   (`storeDeviceAuthToken`) and a bootstrap-token result causes a stop/start cycle.)

### 1.6 `hello-ok` response (`HelloOkSchema`, `GP/schema/frames.ts`) - complete minimal example

```json
{
  "type": "hello-ok",
  "protocol": 4,
  "server": { "version": "0.1.0", "buildId": "pm-0.1.0", "connId": "c_7f3a", "controlUiBuildSource": "configured" },
  "features": {
    "methods": ["health","status","sessions.list","sessions.describe","...phase A list in part 6..."],
    "events":  ["connect.challenge","tick","chat","agent","session.message","sessions.changed","exec.approval.requested","exec.approval.resolved","config.changed","presence","health","shutdown","cron","cron.inventory.changed","chat.metadata.changed","agent.identity.changed","users.prefs.changed"],
    "capabilities": []
  },
  "snapshot": {
    "presence": [],
    "health": { "ok": true, "ts": 1766300000000, "defaultAgentId": "main" },
    "stateVersion": { "presence": 0, "health": 0 },
    "uptimeMs": 1234,
    "appliedConfigHash": "<config hash or null>",
    "configPath": "C:\\Users\\me\\AppData\\Roaming\\polymind\\config.json",
    "stateDir": "C:\\Users\\me\\AppData\\Roaming\\polymind",
    "sessionDefaults": { "defaultAgentId": "main", "modelConfigured": true, "mainKey": "main",
                         "mainSessionKey": "agent:main:main", "scope": "per-sender" },
    "authMode": "token", "bindHost": "127.0.0.1"
  },
  "auth": { "method": "token", "role": "operator",
            "scopes": ["operator.admin","operator.read","operator.write","operator.approvals","operator.questions","operator.pairing"],
            "roleAllowsAdmin": true },
  "policy": { "maxPayload": 26214400, "maxBufferedBytes": 52428800, "tickIntervalMs": 30000,
              "attachments": { "maxBytes": 26214400, "maxImageBytes": 10485760 } }
}
```

Field rules (the schema is closed: only these keys; `GP/schema/frames.ts`, `GP/schema/snapshot.ts`):
* `protocol` must be 4 (client range is exactly [4,4]; `MIN_CLIENT_PROTOCOL_VERSION = PROTOCOL_VERSION = 4`, `GP/version.ts`). If the client range
  excludes yours, answer `INVALID_REQUEST` with `details:{code:"PROTOCOL_MISMATCH", minProtocol, maxProtocol}`; the UI then reloads itself.
* `server.version` + `server.buildId`: **the UI compares them with its own build and reloads the page when they differ**
  (`UI/build-info.ts controlUiBuildDiffersFrom`, `UI/app/gateway-store.ts:463-490`) unless `controlUiBuildSource === "configured"`.
  Therefore send `controlUiBuildSource:"configured"` (disables the check) **or** set `server.buildId` to the UI bundle's build id.
  Getting this wrong causes an endless reload loop.
* `server.connId` required (any string). `commit`, `builtAt`, `bootId` optional.
* `features.methods` / `features.events`: arrays of strings (required). `methods` drives UI gating (0, item 2). `capabilities`:
  list server capabilities that you really implement; **send `[]`** (e.g. do **not** list `session-approval-recipients-v1`,
  `presence-on-demand`, `long-operation-receipts-v1`, see part A). Never send `catalogUnchanged`/`catalogRevision`.
* `snapshot` (REQ keys: `presence[]`, `health{}`, `stateVersion{presence,health}`, `uptimeMs`). Useful optional keys:
  `sessionDefaults` (**REQ in practice**: `mainSessionKey` is used to alias `"main"`/`"global"` session keys - `UI/lib/sessions/*`;
  set `modelConfigured:true` once any model is usable, otherwise the UI opens the model-setup wizard), `configPath`, `stateDir`,
  `authMode`, `appliedConfigHash`, `updateAvailable` (omit). Do not send `suspension`.
* `health` in the snapshot is a `HealthSnapshot` (`GP/schema/snapshot.ts`): all keys optional; `{ok:true,ts}` is enough.
  Optional: `channels{}`, `channelOrder[]`, `channelLabels{}`, `agents[]`, `defaultAgentId`.
* `auth`: `role` + `scopes[]` REQ. Grant all six scopes above (`operator.admin` already satisfies every `operator.*` check;
  `src/shared/operator-scope-compat.ts operatorScopeSatisfied`); listing all avoids edge cases in UI code that tests scopes directly.
  Optional `recoveryScope` (string) - **omit** (UI then derives a local one).
* `policy.attachments.maxBytes/maxImageBytes` drive the composer's attachment limits; `maxVideoUploadBytes` optional.
* Optional top-level keys `controlUiUrl`, `controlUiTabs`, `controlUiWidgetKinds`, `controlUiLinkReaders`, `pluginSurfaceUrls`: omit.

### 1.7 Keepalive, silence watchdog, first-reply watchdog, reconnect, seq/gaps

* **tick**: send `event tick {"ts": <unix ms>}` every `policy.tickIntervalMs` (30 000). The UI treats any inbound frame as activity;
  if none arrives for `2 * tickIntervalMs` while the tab is visible it sends `health {probe:false}` itself and forces a reconnect
  (`close "inbound silence probe timeout"`) if there is no response (`UI/api/gateway.ts:530-650`, `gateway-heartbeat-policy.ts`).
  Required: **answer `health`** quickly and send ticks.
* **first-reply watchdog**: for every request that is not in the long-operation list the client arms a 60 s timer
  (`FIRST_REPLY_TIMEOUT_MS = 60000`, `GP/long-operation-receipts.ts`); if **no response frame of any request** arrives in 60 s it
  reconnects ("gateway first reply timeout"). Consequence: `chat.send`, `sessions.create` (with `message`) etc. must return
  their ack immediately, never wait for the run to finish. Long-wait methods (`agent.wait`, `*.approval.waitDecision`,
  `question.waitAnswer`) are exempt; do not implement them in phase A.
* **reconnect** (client-side, you cannot tune it): exponential backoff `800 ms * 1.7^n`, max 15 s, +-20% jitter
  (`UI/api/gateway.ts:288`); an `error.retryAfterMs` on the failed connect response raises the floor. On reconnect the whole
  handshake runs again, so **all server-side per-connection state (subscriptions, snapshot) must be rebuildable**; the UI then
  re-requests `sessions.subscribe`, `sessions.messages.subscribe` and `chat.history` and recovers an in-flight run from
  `chat.history.inFlightRun` (part A.4.4). **Run state must survive a WS reconnect** (keep it in the backend, keyed by runId).
* **Frame-level `seq` / gaps**: optional. If you set `seq` it must be a gap-free monotonic counter per connection starting at
  any value; a jump (`seq > last+1`) makes the client close `4000 "event sequence gap"` (terminal chat events are still dispatched
  first). **Recommendation: do not set the frame-level `seq` at all** (no gap detection). Per-run `payload.seq` of `chat` and
  `agent` events is a different thing and is REQUIRED (part A.2.1). `stateVersion` on frames: omit.
* **Close codes** the UI understands: `1008` policy/auth failure (after an error response), `4000` client-initiated
  protocol close, `4001` operator access revoked (reason text pattern `"Gateway access stopped [access-cause=<cause>]; ..."`;
  `GP/connect-error-details.ts readGatewayOperatorAccessClose`), `1009` too large, `1007` invalid JSON. Normal server shutdown:
  send `event shutdown {reason, restartExpectedMs?}` then close; with `restartExpectedMs` the UI shows "restarting" and
  retries (`GC/protocol-client.ts` marks suspension "draining").

### 1.8 Connect failures the UI interprets (`GP/connect-error-details.ts`, `UI/api/gateway-connect-errors.ts`)

Failure = `res ok:false` for the connect request, **then close `1008`** (reason = the same message, <=123 bytes). Shape used by
the real server for bad credentials (`SG/server/ws-connection/connect-auth.ts:229-241`):

```json
{ "type":"res","id":"<connect id>","ok":false,
  "error":{ "code":"INVALID_REQUEST","message":"unauthorized: gateway token mismatch",
            "details":{ "code":"AUTH_TOKEN_MISMATCH","authReason":"token_mismatch","canRetryWithDeviceToken":false,
                       "recommendedNextStep":"update_auth_credentials" } } }
```

`details.code` values and the UI reaction (login gate = full-screen token prompt; `shouldPauseGatewayReconnect` = stop auto-retry):

| `details.code` | When | UI reaction |
|---|---|---|
| `AUTH_TOKEN_MISSING` / `AUTH_REQUIRED` | connect without credentials | login gate asks for the token |
| `AUTH_TOKEN_MISMATCH` | wrong token | login gate with error; reconnect paused |
| `AUTH_RATE_LIMITED` | too many bad attempts (`retryable:true,retryAfterMs`) | retries after the delay |
| `PROTOCOL_MISMATCH` | version range does not include 4 | page reload |
| `CONTROL_UI_BUILD_MISMATCH` (+ `details.gatewayBuildId`) | server wants a newer UI | reload |
| `CONTROL_UI_ORIGIN_NOT_ALLOWED` | bad Origin | error banner |
| `PAIRING_REQUIRED` (+`reason`, `requestId`) | device pairing needed | pairing screen. **Never send in Polymind.** |
| `DEVICE_AUTH_*`, `DEVICE_IDENTITY_REQUIRED` | signature problems | error banner. Not needed if you skip verification. |
| `OPERATOR_ACCESS_DENIED` | revoked | login gate |

Other transient errors during `connect` (startup not ready): `error.code:"UNAVAILABLE", retryable:true, retryAfterMs:<ms>`; the UI shows
"gateway starting" and retries (`GP/startup-unavailable.ts`). Use this while the Polymind backend is still opening SQLite/MCP.

### 1.9 Server-initiated events that exist for the shell (all optional except tick)

`tick`, `shutdown {reason, restartExpectedMs?, updateRunId?}`, `health` (payload = HealthSnapshot; when `hello-health-on-demand` cap is
offered the client calls `health` instead), `presence {presence:[PresenceEntry]}` (can be omitted; single user), `heartbeat`,
`gateway.suspension` (never), `update.available` (never). Complete event lists with payloads: part A.2 and part B.5, part C.2.3.


---

# Part A. Chat, agent run, streaming and history contract

Paths are relative to `OC/` (see top). Protocol version 4.
Legend: REQ = UI breaks or hides the feature if missing; OPT = safe to omit; IGN = UI ignores.
"Closed object" = TypeBox schema with `additionalProperties:false`; an unknown field is rejected by the real server, but a Rust server should be lenient on input (the UI sends at least one extra field, see chat.send).

## A.0 Frames and transport facts that affect chat

```
req : {"type":"req","id":"<str>","method":"chat.send","params":{...},"traceparent"?,"expectedProfileId"?}
res : {"type":"res","id":"<same>","ok":true,"payload":{...}}   |  {"type":"res","id":"..","ok":false,"error":{"code","message","details"?,"retryable"?,"retryAfterMs"?}}
event: {"type":"event","event":"chat","payload":{...},"seq"?:int,"stateVersion"?:{...},"recipientProfileId"?}
```
(`packages/gateway-protocol/src/schema/frames.ts`)

- Frame-level `seq` is OPTIONAL. If present and `seq > last+1`, the client closes with 4000 "event sequence gap" (`packages/gateway-client/src/protocol-client.ts`). Terminal chat events are dispatched before closing. A Rust server can simply never send frame `seq` (gap detection off). Do not confuse it with `payload.seq` of chat/agent events (per run, see below).
- Silence watchdog (`ui/src/api/gateway.ts` ~L529-640): client sends `health {probe:false}` itself when inbound silence exceeds `policy.tickIntervalMs*2` and reconnects if no reply. Rust server must (a) answer `health`, (b) emit `tick {ts}` every `tickIntervalMs`.
- First-reply watchdog: every non-long request registers an `awaitingReply`; if no response frame (any response) arrives within `FIRST_REPLY_TIMEOUT_MS = 60000` (`packages/gateway-protocol/src/long-operation-receipts.ts`) the UI force-reconnects ("gateway first reply timeout"). So `chat.send` MUST be acked quickly (do not hold the response until the run ends). Methods in the long-op list (`agent.wait` with timeout >= 60000, `exec.approval.waitDecision`, `plugin.approval.waitDecision`, `question.waitAnswer`, ...) are exempt.
- Method gating: UI hides features unless the method is in `hello.features.methods` and scope allows (`ui/src/lib/gateway-methods.ts`: `isGatewayMethodAdvertised`, `canCallGatewayMethod`, `roleScopesAllow`). Registry with required scope: `src/gateway/methods/core-descriptors.ts`.

Scopes relevant here: `operator.read` (history, metadata, subscribe, identity), `operator.write` (send, abort, agent.wait, sessions.send/abort), `operator.admin` (chat.inject), `operator.approvals` (exec.approval.*, approval.resolve). Give the single local user all of them in `hello.auth.scopes`.

## A.1 Methods

### A.1.1 chat.send  (scope write)
Schema: `ChatSendParamsSchema` in `packages/gateway-protocol/src/schema/logs-chat.ts` (closed). Required: `sessionKey`(string), `message`(string, may be empty if attachments), `idempotencyKey`(string). The idempotencyKey IS the runId of the run that will be started.

Optional (server must accept): `agentId, sessionId, expectedSessionId, requireIdle, retryAbortedAttempt, mentions, appContext, workContext, intent, useTalkSettings, thinking, fastMode, fastAutoOnSeconds, queueMode("steer"|"followup"|"collect"|"interrupt"), deliver, originating*, replyToId, attachments, toolBindings, timeoutMs, expectedLeafEntryId`.

What the UI actually sends (`ui/src/pages/chat/chat-send-request.ts`):
```json
{"sessionKey":"main","message":"hello","deliver":false,"idempotencyKey":"<uuid>",
 "attachments":[...],            // [] or omitted when none
 "agentId":"main",               // only when sessionKey is the "global" key
 "sessionId":"...","expectedSessionId":"...","requireIdle":true,   // OPT
 "queueMode":"steer","replyToId":"...","mentions":[...],"workContext":{...},"appContext":{...},
 "intent":"...","useTalkSettings":true,"widgetPrompt":"...","expectedLeafEntryId":"...",
 "__controlUiReconnectResume":{...}}   // extra unknown field -> do NOT reject unknown fields
```
Request option `timeoutMs = GATEWAY_STARTUP_ADMISSION_WAIT_MS` (null for audio). Treat as long wait but still reply fast.

Attachment shape (`ChatAttachment`): `{type?:"image"|..., mimeType, fileName?, content:<base64 or data-url string>}` - verify the exact members in `logs-chat.ts ChatAttachmentSchema` before implementing; the UI builds them in `chat-send-request.ts` from pasted files.

Ack result (`ui/src/pages/chat/chat-send-ack.ts normalizeChatSendAck`):
```json
{"runId":"<idempotencyKey>","status":"started","messageSeq":12}
```
- `status` in `started|in_flight|ok|timeout|error`. Anything unknown is treated as `started`. A missing/non-object payload is treated as `{runId: idempotencyKey, status:"started"}`.
- `in_flight`: returned when the same idempotencyKey is replayed while the run is still active (UI reconnect-resume re-sends). `ok`: replay of an already finished run. Server must dedupe by idempotencyKey: same key -> never start a second run.
- `messageSeq` OPT (user message transcript seq). `stopReason:"restart"`, `retryAbortedAttempt` OPT.
- Ack is sent BEFORE any event of the run (server: `src/gateway/server-methods/chat-send-input-dispatch.ts`). The run's `chat` events carry `runId == idempotencyKey`.
- Errors: normal error frame; UI shows the message in the transcript. Use `code:"INVALID_REQUEST"`, `"UNAVAILABLE"`.

### A.1.2 chat.history / chat.startup  (scope read)
See A.4 for the full response. Params (`ChatHistoryParamsSchema`; UI builder `ui/src/pages/chat/chat-history-request-params.ts`):
```json
{"sessionKey":"main","limit":80,"maxBytes":262144,"toolResultMaxChars":2000,
 "knownState":{},"agentId":"main","cursor":"<deltaCursor>","inputRunIds":["run1"]}
```
Other selectors (older-page paging): `offset`, `messageId`, `sessionId`, `cursor` ("history-page:<b64url>"); mutually exclusive rules in `src/gateway/chat-history-page-cursor.ts resolveChatHistorySelectorError`. Compact opening uses `limit 8`, `toolResultMaxChars 512`; older pages use `limit CHAT_HISTORY_OLDER_PAGE_LIMIT`, `maxBytes CHAT_HISTORY_OLDER_PAGE_MAX_BYTES`, selector `{messageId, sessionId}` of the oldest native message (`ui/src/pages/chat/chat-history-request.ts requestOlderChatHistoryPage`).
`chat.startup` has the same response plus optional `metadata` (commands/models bootstrap). The UI uses `chat.startup` for the first load of a session when advertised and falls back to `chat.history`; implementing only `chat.history` and NOT advertising `chat.startup` is the minimal path (verify `ui/src/pages/chat/chat-history.ts` fallback when implementing; method gating via `canCallGatewayMethod`).

### A.1.3 chat.abort  (scope write)
Params (`ChatAbortParamsSchema`): `{sessionKey, agentId?, runId?, sessionId?, userInitiated?, discardPendingInput?, preserveSideRuns?}`.
Result: `{"ok":true,"aborted":true|false,"runIds":["..."]}`. PolyMind adds `removedRunIds`; see "Stopping a run" in 7.2.
UI chooses the method in `ui/src/pages/chat/chat-abort-request.ts`: `sessions.abort` when `intent.runId===null || sessionAbortable`, else `chat.abort`. If result `aborted===false` the UI refreshes history instead of waiting for an `aborted` event. After a successful abort the server must emit `chat` state `aborted` for the run (A.3.5).

### A.1.4 sessions.abort  (scope write)
Params (`SessionsAbortParamsSchema`): `{key?, runId?, agentId?, clearQueued?, userInitiated?}`.
Result: `{"ok":true,"abortedRunId":"run1"|null,"status":"aborted"|"no-active-run"}`. UI refreshes history when `abortedRunId===null` or `status==="no-active-run"`. PolyMind adds `removedRunIds`; see "Stopping a run" in 7.2.
Implement both abort methods onto the same internal cancel.

### A.1.5 chat.inject  (scope admin, UNADVERTISED)
Params `{sessionKey, agentId?, message(non-empty), label?(<=100)}` -> `{"ok":true,"messageId":"..."}`. Appends an assistant message to the transcript and emits a `chat` `final` with `runId:"inject-<messageId>"`, `seq:0`, message having `__openclaw.id=messageId` (UI: `readInjectedChatMessageId`). Not advertised by the real gateway -> safe to skip entirely (UI feature is hidden). Skip in v1.

### A.1.6 chat.metadata  (scope read)
Params (`ChatMetadataParamsSchema`): `{agentId?, includeModels?, ifRevision?, authProfileId?, sessionKey?}` (`authProfileId` XOR `sessionKey`).
Result: `{revision, commands?:CommandEntry[], models?:ModelChoice[], accountSelection?, modelSelectionPolicy?}` or `{revision, unchanged:true}` when `ifRevision` equals current. UI cache: `ui/src/lib/chat/chat-metadata-cache.ts`.
- `CommandEntry` (`schema/commands.ts`): `{name, nativeName?, textAliases?, description, category?, source:"native"|"skill"|"plugin", scope:"text"|"native"|"both", acceptsArgs:boolean, args?:[...]}`. REQ: name, description, source, scope, acceptsArgs.
- `ModelChoice` (`schema/model-catalog.ts`): `{id, name, provider, alias?, tags?, available?, contextWindow?, reasoning?, thinkingLevels?}`. REQ: id, name, provider.
- Minimal viable: `{"revision":"1","commands":[],"models":[{"id":"m","name":"M","provider":"p"}]}`. Without models the model picker is empty but chat still works.
- Event `chat.metadata.changed {agentId, usageUpdatedAt?, usageRefreshFailed?}` triggers a refetch. OPT.

### A.1.7 chat.message.get  (scope read)
Params `{sessionKey, agentId?, sessionId?, messageId, maxChars?}` -> `{"ok":true,"message":{...}}` or `{"ok":false,"unavailableReason":"not_found"|"oversized"|"not_visible"}`. Used to expand truncated/oversized messages and tool results. OPT in v1 (UI shows truncated content); implement when you truncate in history.

### A.1.8 agent  (scope dynamic)
`AgentParamsSchema` (`schema/agent.ts`): required `message`, `idempotencyKey`; optional `agentId, sessionKey, sessionId, provider, model, thinking, deliver, attachments, timeout, label, ...`. The Chat page does NOT use `agent` to send (it uses `chat.send`); `agent` is used by other surfaces (workflows, talk). Skip in v1 unless a non-chat page needs it. Result is an ack `{runId, status:"accepted", acceptedAt}` (verify in `src/gateway/server-methods/agent.ts` if implemented).

### A.1.9 agent.wait  (scope write)
Params `{runId, timeoutMs?}`. Result `{status:"ok"|"timeout"|"error", startedAt?, endedAt?, error?}`; error "agent run was not found" if unknown. Treated as long-op when `timeoutMs >= 60000`. UI chat page does not depend on it. Skip in v1.

### A.1.10 agent.identity.get  (scope read)
Params `{agentId?, sessionKey?}` -> `{agentId, name?, nameSource?:"config"|"agent"|"workspace"|"default", avatar?, avatarSource?, avatarStatus?:"none"|"local"|"remote"|"data", avatarReason?, emoji?}` (`schema/agent.ts AgentIdentityResult`). Called by `ui/src/lib/agents/identity.ts` with `{agentId:key}`; can return null. Minimal: `{"agentId":"main","name":"Assistant","avatarStatus":"none"}`. Event `agent.identity.changed` triggers refresh (OPT).

### A.1.11 sessions.send  (scope write)
Params `{key, agentId?, message, mentions?, thinking?, attachments?, timeoutMs?, idempotencyKey?}`. Used for sending into a non-selected/other session (e.g. background/child sessions). Same semantics as chat.send with `key`. Not on the main composer path. Skip in v1 or alias to chat.send implementation.

### A.1.12 sessions.messages.subscribe  (scope read) - EFFECTIVELY REQUIRED
Params (`SessionsMessagesSubscribeParamsSchema`):
```json
{"key":"main","agentId"?:"main","subscriptionId"?:"<=128 chars","mode"?:"narration",
 "includeApprovals"?:true,"includeLiveToolOutput"?:true,
 "initialHistory"?:{"cursor":"..","knownState":{},"limit":8,"maxBytes":262144,"toolResultMaxChars":512,"inputRunIds":[]}}
```
Result: `{"key":"main","agentId"?:"main","approvalReplay"?:[...],"initialHistory"?:{"ok":true,"payload":<chat.history result>}|{"ok":false,"error":{...}}}`.
- The UI always subscribes for the selected session BEFORE loading history (`ui/src/pages/chat/chat-history-subscription.ts`, `subscriptionReady` gate; `packages/gateway-client/src/session-subscriptions.ts`). Hydration waits on it; failure fails the history load. REQ: return at least `{key}` (echo the canonical session key; the UI uses `key` to retire streams).
- `initialHistory` is OPT: if the request carries it, you may omit it from the result and the UI falls back to a separate `chat.history`. (Verify `chat-history-subscription.ts` when implementing.)
- Subscription controls routing of `session.message`, `session.tool`, `session.approval` (when `includeApprovals` and capability `session-approval-recipients-v1`), and tool live output (`includeLiveToolOutput`) events. A single-user Rust server may broadcast everything to the one client and treat subscribe as a no-op that returns `{key}`; but keep per-session filtering off: send events for any session, UI filters by `sessionKey`.

### A.1.13 sessions.messages.unsubscribe  (scope read)
Params `{key, agentId?, subscriptionId?}` -> `{ "key": "..." , "subscribed": false }` (UI reads `key`). No-op OK.

### A.1.14 sessions.subscribe  (scope read)
Params = SessionsList params (+`includeMessageBodies?`) (`schema/sessions-list.ts`). Sidebar list subscription; results mirror `sessions.list`, then `sessions.changed` events flow (A.2.5). Part of the sessions section (another fork); chat does not depend on it except for sidebar status.

## A.2 Events (everything the Chat page and shell consume)

Master list: `src/gateway/events.ts GATEWAY_EVENTS`; the server advertises it in `hello.features.events`. UI-side handlers: `ui/src/app/gateway-store.ts recordGatewayEvent`, `ui/src/pages/chat/chat-gateway.ts handleChatGatewayEvent`, `ui/src/pages/chat/chat-state-events.ts`, `ui/src/api/gateway-chat-events.ts`.

| event | needed for chat? | payload |
|---|---|---|
| `connect.challenge` | REQ (handshake) | `{nonce, ts, capabilities?}` |
| `tick` | REQ (watchdog) | `{ts}` |
| `chat` | REQ | A.3 |
| `agent` | REQ for tool cards/status | A.3.6 |
| `session.tool` | OPT (same shape as `agent`, tool stream only, routed per subscription) | as `agent` |
| `session.message` | REQ for persisted transcript sync | A.2.4 |
| `sessions.changed` | REQ-ish (sidebar, run state) | A.2.5 |
| `exec.approval.requested/resolved`, `plugin.approval.*`, `openclaw.approval.*`, `session.approval` | REQ for approvals | A.3.9 |
| `session.operation` | OPT (compaction banners) | `{sessionKey, operation:"compact", phase:"start"|"end", operationId?, completed?}` |
| `chat.metadata.changed` | OPT | `{agentId, usageUpdatedAt?, usageRefreshFailed?}` |
| `agent.identity.changed` | OPT | `{agentId?}` -> roster refresh |
| `shutdown` | OPT | `{reason, restartExpectedMs?, updateRunId?}`; numeric `restartExpectedMs` sets restartPending |
| `presence` | OPT | `{presence:[...]}`; self-user derivation from instanceId |
| `health`, `heartbeat`, `cron`, `config.changed`, `plugins.changed`, `skills.changed`, `users.prefs.changed`, `models.snapshot` | IGN for chat | |
| `session.narration`, `session.observer`, `session.typing`, `session.reaction`, `session.suggestion`, `session.sharing*`, `mentions.*`, `model-run-output`, `ui.command` | IGN in v1 | |

Server must only emit events from the advertised list; unknown events are ignored by the UI, so over-emitting is harmless.

### A.2.1 Two seq spaces (do not mix)
1. Frame `seq` (optional, global, monotonic). Omit it.
2. `payload.seq` on `chat` (REQ int>=0) and `agent` events (REQ int): per-run monotonic counter starting at 0 (chat) / 0 or 1 (agent). The UI dedups tool events per tool call by `seq` and orders deltas by `seq` (`packages/gateway-client/src/chat-stream-projection.ts`). Never reuse or decrease within a run. `chat` and `agent` counters are independent per run.
3. `stateVersion` on frames (`{presence,health}`) is only meaningful for presence/health snapshot diffing; omit.

### A.2.2 Subscription/routing model
Real server routes by session subscription + `recipientProfileId`. Rust single-user: broadcast every event to the single socket, include `sessionKey` in payload. All chat/agent events MUST contain `sessionKey` (the UI drops chat events with no matching session) and SHOULD contain `agentId` when the session key is a global/agent-scoped key.

### A.2.3 Capability negotiation
The UI offers in `connect.params.caps`: `tool-events`, `compact-tool-events`, `chat-only-assistant-text`, `chat-queue-status`, `chat-history-compact-delta-v1`, `session-row-deltas`, `presence-deltas`, `approvals`, `model-wait-status`, `hello-feature-catalog-v1[:rev]`, `session-scoped-events`, ... (`ui/src/api/gateway-connect-plan.ts` ~L300; names in `packages/gateway-protocol/src/client-info.ts GATEWAY_CLIENT_CAPS`). All are OPT hints for the server:
- `tool-events`: the client wants `agent` events with `stream:"tool"` (start/update/result). Without the cap the real server withholds them. A Rust server should always emit them (the UI renders tool cards from them and from the transcript).
- `compact-tool-events`: allow trimming `args`/`result` in tool events to a short form; the full content then arrives in history/`session.message`. Safe to ignore (send full but size-capped).
- `chat-only-assistant-text`: client wants `chat` deltas to contain only user-visible assistant text (no tool-call/thinking blocks inside `message.content`). Always send text-only blocks in `chat` deltas; reasoning goes through `agent stream:"thinking"`.
- `chat-queue-status`: gates `broadcastChatQueueNotice` (`src/gateway/server-methods/chat-broadcast.ts`), which is NOT a distinct event: it is a `chat` frame `state:"delta"` carrying queue text as an ordinary assistant delta (and only to clients with the cap). Queue state for the UI otherwise comes from `chat.history.pendingInputs` and `sessionInfo.queueMode/hasActiveRun` (A.3.8). Skip in v1.
- `chat-history-compact-delta-v1`: gates `deltaCursor`/`kind:"delta"` history responses; omit `deltaCursor` in responses to disable cursor mode entirely (A.4.6).
- `model-wait-status`: gates `chat` `status` frames and `agent run_status` waiting phases; OPT.

### A.2.4 session.message
Emitted when a message is appended to the persisted transcript (user message accepted, assistant message finished, tool result, injected). Built in `src/gateway/session-transcript-message.ts projectSessionMessagePayload`:
```json
{"sessionKey":"main","agentId":"main","message":{<transcript message with __openclaw>},
 "messageId":"m-123","messageSeq":12,"runId":"run1",
 "session":{<partial/complete session row snapshot, e.g. {key,sessionId,updatedAt,hasActiveRun,activeRunIds,status,lastRunId,activeLeafEntryId}>},
 "senderIsOwner"?:true}
```
UI behavior (`ui/src/pages/chat/session-message-apply.ts applySessionMessagePayload`, `packages/gateway-client/src/session-projection-message-identity.ts`):
- REQ: `sessionKey`, `message` (object with `role`), and message identity: `message.__openclaw.id` or `.seq` (positive int) or `.idempotencyKey`. Without any identity the payload is dropped.
- `__openclaw` shape: `{id?:string, seq?:int>=1, runId?, idempotencyKey?, transcriptPosition?, importedFrom?}`. For a user message `runId`/`idempotencyKey` may carry a `:user` suffix which the UI strips. Use `runId = <chat.send idempotencyKey>`, `idempotencyKey = <idempotencyKey>:user` for the user echo so the optimistic bubble reconciles instead of duplicating.
- Live non-user messages are only applied while an active-run owner matches (`runId` equals the streaming run); otherwise the UI schedules a history refresh. So for assistant messages: emit `session.message` AFTER `chat final` is NOT required; in the real server the persisted assistant message arrives just before/with `final`. Safe order: `session.message(user)` right after ack, `session.message(assistant)` immediately BEFORE the `chat final`, and put the same message in the `final`.
- `session` snapshot is OPT but when present is merged into the sidebar row (`ui/src/lib/sessions/session-row-reconcile.ts parseSessionChangedEvent`: key from `session.key` or `sessionKey`; reads `hasActiveRun` bool, `activeRunIds` string[], `status`, `updatedAt`, `snapshotAt`, `archived`, `thinkingLevel`, `runId`, `clientRunId`, `agentId`).
- A terminal assistant message with `hasActiveRun:false` is treated as run end for the sidebar.
- `requiresHistoryReset` situations (silent end-of-turn, delivery mirrors) just make the server omit the payload; you can ignore them.
- Row-delta encoding (`ui/src/api/gateway-session-row-events.ts`): if the client advertised `session-row-deltas`, a `session` field MAY be `{key,agentId?,version,full|base+set+remove,retain?}`; plain row objects are passed through unchanged. Send plain rows (never wrapped) and the UI decodes `value` as-is.

### A.2.5 sessions.changed
Payload (`src/gateway/server-methods/session-change-event.ts SessionChangedPayload`): `{sessionKey?, sessionId?, agentId?, reason:string, compacted?:boolean, catalogChanged?:true, session?:<row snapshot>, ancestorSessions?:[row], ts?, hasActiveRun?, activeRunIds?, status?}`.
- `reason` examples: `"created" | "updated" | "deleted" | "send" | "run-start" | "run-end" | "abort" | "reset" | "compact" | "activity-summary" | "profile-identity"`; the UI branches only on `"activity-summary"` and `"profile-identity"` (special handling) and on `"deleted"` (recoverDeletedActiveSession). Others are generic "refresh/merge row".
- REQ for the sidebar to show a running spinner and to clear it: emit `sessions.changed` with `session:{key,hasActiveRun:true,status:"running",activeRunIds:[runId],updatedAt}` at run start and `hasActiveRun:false,status:"done"` (or `failed|killed|timeout|interrupted`) at run end. Status enum: `queued|running|done|failed|interrupted|killed|timeout`.
- A row with `updatedAt` older than the cached one is rejected; always send monotonically increasing `updatedAt` (ms).
- Row required members: `key` (string) and `kind` (`direct|group|global|unknown`) per `SessionRowSchema` (`packages/gateway-protocol/src/schema/sessions-row.ts`), everything else optional. `isPersistedSessionRow` filtering means a brand-new row without `updatedAt`/`sessionId` may be treated as "unpersisted"; always include `sessionId` and `updatedAt`.

## A.3 Streaming sequence for one assistant turn

### A.3.1 Overview (normal text turn)
```
C -> S  req chat.send {sessionKey, message, idempotencyKey:R}
S -> C  res {runId:R, status:"started"}                      (immediate)
S -> C  event session.message  (user echo, __openclaw.runId=R)           [recommended]
S -> C  event sessions.changed {session:{hasActiveRun:true,status:"running",activeRunIds:[R]}}
S -> C  event agent {runId:R, stream:"lifecycle", data:{phase:"start"}, seq:0}
S -> C  event chat  {state:"status", phase:"starting_model", seq:0}                 [OPT]
S -> C  event chat  {state:"delta", seq:1, message:<cumulative>, deltaText:"Hel"}
S -> C  event chat  {state:"delta", seq:2, message:<cumulative>, deltaText:"lo"}
S -> C  event agent {stream:"lifecycle", data:{phase:"end"}}
S -> C  event session.message (assistant, persisted)
S -> C  event chat  {state:"final", seq:3, message:<full assistant msg>, usage, stopReason:"end_turn"}
S -> C  event sessions.changed {session:{hasActiveRun:false,status:"done"}}
```
Run adoption: the UI ties the live run to the first event whose `runId` equals the sent idempotencyKey (`chat-gateway.ts`). Events for an unknown `runId` of the current session are adopted as an externally started run (it will show as streaming but cannot be aborted by the local send path).

### A.3.2 chat event base (all states)
`ChatEventSchema` (`schema/logs-chat.ts`):
```
runId:string (REQ)  sessionKey:string (REQ)  agentId?:string  spawnedBy?:string
seq:int>=0 (REQ, per-run monotonic)  state:"status"|"delta"|"final"|"aborted"|"error" (REQ)
```

### A.3.3 state: "delta" (CRITICAL)
```json
{"runId":"R","sessionKey":"main","seq":1,"state":"delta","deltaText":"Hel",
 "message":{"role":"assistant","content":[{"type":"text","text":"Hel"}],"timestamp":1760000000000},
 "replace":false,"usage":{...}}
```
- `deltaText` REQ (string; may be ""). `message`, `replace`, `usage` OPT.
- Merge logic (`packages/gateway-client/src/chat-stream-message.ts mergeChatStreamMessage`, used by `chat-stream-projection.ts GatewayChatStreamProjection`):
  1. if `payload.message !== undefined` -> that message is the new cumulative message (wins; `deltaText` ignored).
  2. else if a previous message exists for the run -> append `deltaText` to its last text block.
  3. else if `replace:true` -> create `{role:"assistant",content:[{type:"text",text:deltaText}]}`.
  4. else -> no baseline: the projection forces a reconnect/history reload ("chat stream baseline missing").
- The real server sends the full `message` only on the first delta/snapshot (and `deltaText`+`replace:true` for resync) and then pure `deltaText` increments (`projectChatWireDelta` in `src/gateway/server-chat-live-text.ts`; buffer logic `takeBufferDelta` in `server-chat-state.ts`).
- RECOMMENDED for Rust: on EVERY delta send BOTH the cumulative `message` and `deltaText` (the increment). Always valid (rule 1), no baseline pitfalls on reconnect, costs bandwidth only. If bandwidth matters: first delta (and after any gap) full `message`, later deltas `deltaText` only.
- Content must be text-only blocks for the live message (`chat-only-assistant-text`). `timestamp` ms epoch OPT but recommended (sorting/age labels).
- The UI renders markdown progressively from the cumulative text; throttle server-side to ~30-60 ms coalescing (real server coalesces latest-wins, `dropIfSlow`). Deltas are lossy-OK because later ones carry the cumulative text only if you include `message`; if you send only `deltaText`, never drop a delta.

### A.3.4 state: "final"
```json
{"runId":"R","sessionKey":"main","seq":9,"state":"final",
 "message":{"role":"assistant","content":[{"type":"text","text":"Hello!"}],"timestamp":1760000001000,
            "model":"m","provider":"p","usage":{...},"stopReason":"stop",
            "__openclaw":{"id":"m-2","seq":2,"runId":"R"}},
 "usage":{...},"stopReason":"end_turn","yielded":true}
```
- `message` OPT in schema but REQ in practice: `normalizeFinalAssistantMessage` (`ui/src/pages/chat/terminal-message-identity.ts`) needs a record with `role` "assistant" (or missing) AND a `content` key (or a `text` string, which becomes a text block). Without a usable message the UI falls back to the last streamed text; with neither it triggers a history reload. Always include the full final message.
- Run status mapping (`packages/gateway-client/src/session-projection-run-event.ts`): `final` -> completed; `yielded===true && stopReason==="end_turn"` -> yielded (turn paused, waiting for children/background); `stopReason==="error"` -> error.
- Terminal events delete the run from the stream projection. After `final` no more `delta` for that run may be sent.
- `usage`/`stopReason` OPT. `stopReason` on the wire (chat event): free string, common `"end_turn"|"stop"|"tool_use"|"max_tokens"|"error"|"aborted"`.

### A.3.5 state: "aborted"
```json
{"runId":"R","sessionKey":"main","seq":5,"state":"aborted",
 "message":{"role":"assistant","content":[{"type":"text","text":"partial..."}]},
 "errorMessage"?:"..", "stopReason":"aborted","localModelMayStillBeFinishing"?:true}
```
`message` OPT (partial text kept in transcript when it is an assistant message with an ARRAY `content`; otherwise ignored). The UI clears the working indicator. If the user aborted before any text, send `aborted` without `message`.

### A.3.6 state: "error"
```json
{"runId":"R","sessionKey":"main","seq":4,"state":"error",
 "errorMessage":"Provider returned 429","errorKind":"rate_limit",
 "message"?:{...}, "suppressErrorNotice"?:false,
 "errorDetail"?:{"provider":"p","model":"m","failoverReason":"..","httpStatus":429,"providerErrorMessagePreview":".."},
 "usage"?,"stopReason"?:"error"}
```
`errorKind` in `refusal|timeout|rate_limit|context_length|state_contention|payment_required|unknown`; `retryAfterMs` (optional) says in how many ms the models can be used again (UI maps `timeout` to run status timeout). `errorMessage` REQ in practice (displayed). Also the UI accepts an `agent` event `stream:"notice"` with `data.phase:"chat_error"` as a chat error fallback; not needed if you send `chat error`.

### A.3.7 state: "status"
`{"state":"status","phase":"starting_model","waitReason"?:"response"|"slot","retry"?:{"attempt":1,"maxAttempts":3,"reason":"..","retryAt"?:ms}}`.
`phase` enum: `waiting_for_state, preparing_workspace, naming_worktree, preparing_worktree_base, creating_worktree, running_setup, provisioning_environment, preparing_context, memory_flushing, starting_model, waiting_for_model`. Drives the "working" sub-status line. OPT; send `starting_model` then nothing.

### A.3.8 Queue-status
There is no separate queue-status event. Mechanisms:
1. `chat.send` with `queueMode` (default `followup`; `steer` injects into the active run; `collect`, `interrupt`). If a run is active for the session and the mode is not interrupt, the new message is queued server-side. Ack for a queued message: `{runId:R2,status:"started"}` is still returned by the real server, and the pending item is reported through `chat.history.pendingInputs` (A.4.4) and `sessions.changed.session.queueMode`.
2. With cap `chat-queue-status` the server may push queue notices as `chat delta` text (see A.2.3).
Minimal Rust: serialize runs per session; when a send arrives while a run is active, return ack `started`, push the item to a queue, emit no events until it runs, and expose it in `pendingInputs.items` (optional). `requireIdle:true` from the UI means: if a run is active return error `{code:"INVALID_REQUEST", message:"session busy", details:{reason:"session_active"}}` rather than queueing (verify in `chat-send-input-dispatch.ts`).

### A.3.9 agent events (tool/lifecycle/etc.)
Schema `AgentEventSchema` (`schema/agent.ts`): `{runId, seq:int, stream:string, ts:ms, data:object, sessionKey?, agentId?, spawnedBy?, isHeartbeat?, preamble?:{retainedText?}}`. UI reducer: `ui/src/pages/chat/tool-stream.ts handleAgentEvent`; same shape also arrives as `session.tool`. `sessionKey` SHOULD be present (events without it are matched to the active run by `runId`).

Streams the UI uses:

**stream "lifecycle"** `data.phase`:
- `start`: run began. `end`: run finished (`data` may contain `terminalReply:{disposition:"silent"}`, `executionSettled`, `yielded`, `replayInvalid`, `aborted`). `error`: run failed (`data.error`/`message`). `finishing`, `fallback`, `fallback_cleared`, `fallback_step`, `model` (`data.provider/model`), `waiting-approval`, `approval-resolved` (both with `data.approvalId`; tracked in `waitingApprovalStatuses`, shows the "waiting for approval" status).
- Minimal: `start` and `end` (error -> `error`).

**stream "tool"** (`data.phase`: `start|update|result|review|input_delta|widget_preview`):
```json
{"runId":"R","seq":3,"stream":"tool","ts":1760000000500,"sessionKey":"main",
 "data":{"phase":"start","toolCallId":"call_1","name":"exec","args":{"command":"ls -la"}}}
{"... ,"seq":4,"stream":"tool","data":{"phase":"update","toolCallId":"call_1","name":"exec","partialResult":{"content":[{"type":"text","text":"total 0\n"}]}}}
{"... ,"seq":5,"stream":"tool","data":{"phase":"result","toolCallId":"call_1","name":"exec","isError":false,
   "result":{"content":[{"type":"text","text":"total 0\nfile\n"}],"details":{"exitCode":0}}}}
```
- REQ per tool event: `data.toolCallId`, `data.phase`. `name` REQ on `start` (card title; `tool-cards.ts` resolves a label/icon by name). `args` on start (object; rendered as JSON/command preview). `result` (any JSON; commonly `{content:[{type:"text",text}],details,exitCode}` or a plain string) terminal for the call; `isError:true` marks failure. `partialResult` for live output (also gated by `includeLiveToolOutput` for `outputOnly` updates).
- OPT: `parentToolCallId` (nesting), `textLengthBeforeTool` (anchor in the streamed text so the card renders inline at the right position; strongly recommended = length of the assistant text streamed so far), `display:false` (hide), `review`, `input_delta`, `widget_preview`.
- Dedup by `seq` per tool call: keep seq strictly increasing; a repeated seq is dropped.
- `result` ends the call; if the run ends with a started tool never resulted, the UI shows it as interrupted.

**stream "item"**: `AgentActivityItem` `{itemId, phase:"start"|"update"|"end", kind:string, title, status?, name?, toolCallId?, startedAt?, endedAt?}`; `kind:"preamble"` drives preamble progress, `kind:"analysis"` ignored. OPT (generic activity timeline). Skip in v1.

**stream "run_status"**: `data.phase` in `preparing_tool|waiting_for_model|starting_model|retrying` (+`message`, `retryAt`). OPT.

**stream "assistant"**: `data.text`/`data.delta`/`data.phase`; used only for the startup status line ("answer" when `phase!=="commentary"`). Text rendering comes from `chat` deltas. OPT, IGN.

**stream "thinking"**: `data.text`/`data.delta` -> `updateChatReasoning` (reasoning panel). OPT; send if you want a thinking block while streaming.

**stream "usage"**: `data.outputTokens`, `data.usageReport.state`. OPT.

**stream "compaction"**: `data.phase` (`start`|`end`|`context_bounded`...) -> banner. OPT. PolyMind: only `end`, for a compaction that was done, see "Notices of a run" in 7.3.

**stream "notice"**: `data.phase` `chat_error` (becomes chat error), `provider_policy`, `warning` (toast). OPT. PolyMind sends `warning` and `info`, see "Notices of a run" in 7.3.

Other streams (`fallback`, `codex_app_server.guardian`, ...) IGN.

### A.3.10 Approval request/resolve flow
Events (all carry the same request envelope):
```json
event "exec.approval.requested" payload:
{"id":"appr_1","createdAtMs":1760000000000,"expiresAtMs":1760000300000,"canDecide":true,
 "request":{"command":"rm -rf build","sessionKey":"main","agentId":"main","runId":"R",
            "cwd":"/work","host":"gateway","nodeId"?:"..","security"?:"allowlist","ask"?:"on-miss",
            "resolvedPath"?:"/bin/rm","envKeys"?:[],"commandSpans"?:[{"startIndex":0,"endIndex":2}],
            "allowedDecisions":["allow-once","allow-always","deny"],"acceptsNote"?:true,
            "warningText"?:"..","turnActor"?:{"id":"u","label":"me"},"scope"?:"..","toolCallId"?:"call_1"}}
event "exec.approval.resolved" payload: {"id":"appr_1", ...}
```
- Parsing: `ui/src/app/exec-approval.ts`. REQ: `id`, `request.command` (non-blank), `createdAtMs`, `expiresAtMs`. `plugin.approval.requested` needs `request.title` (+`description`); `openclaw.approval.requested` (system-agent) needs `request.description`, `command`, `proposalHash`. Use `exec.approval.*` for tool/command approvals.
- Event names: `exec.approval.requested`, `exec.approval.resolved`, `plugin.approval.requested/resolved`, `openclaw.approval.requested/resolved`. Per-session variant `session.approval` is used only if the client subscribed with `includeApprovals` AND `hello.features.capabilities` contains `session-approval-recipients-v1`; otherwise the global events apply (recommended: do NOT advertise that capability).
- Bootstrap/reconnect: UI calls `exec.approval.list`, `plugin.approval.list`, `openclaw.approval.list` (scope approvals) -> arrays of pending request payloads (the same `{id,request,createdAtMs,expiresAtMs}` objects). Return `[]` when none. `approval.get {id}` and `approval.history` exist (OPT).
- Decision (UI -> server) `approval.resolve` (scope approvals):
```json
{"id":"appr_1","kind":"exec","decision":"allow-once"|"allow-always"|"deny","note"?:"<=500 chars","reviewer"?:"..","grantExpiresInDays"?:7}
```
 Result: `{"applied":true,"approval":{"id","urlPath","createdAtMs","expiresAtMs","presentation":{"kind":"exec",...,"allowedDecisions":[...]},"status":"allowed"|"denied"|"expired"|"cancelled","resolvedAtMs","decision":"allow-once","reason"?}}`.
 Stale/duplicate: error with `details.reason` of `APPROVAL_ALREADY_RESOLVED` or `APPROVAL_NOT_FOUND` (UI treats these as "already handled", drops the card).
- Server sequence with approval:
 1. `agent tool phase:start` (toolCallId, name, args)
 2. `agent lifecycle phase:"waiting-approval" data.approvalId=id` + `exec.approval.requested`
 3. UI `approval.resolve` -> `exec.approval.resolved {id}` + `agent lifecycle phase:"approval-resolved" data.approvalId=id`
 4. allow -> tool runs -> `tool update/result`; deny -> `tool result isError:true` with text like "denied by user" and the model continues.
 5. If `expiresAtMs` passes: emit `exec.approval.resolved` and treat as deny.
- Long-wait helpers `exec.approval.waitDecision` / `plugin.approval.waitDecision` are used by agents/CLI, not by the UI chat page; skip.

### A.3.11 Recommended minimal event sequences

All events include `sessionKey`, `runId=R`. `c#` = chat payload seq, `a#` = agent payload seq.

**Plain text turn**
1. res chat.send `{runId:R,status:"started"}`
2. session.message (user, `__openclaw{id,seq,runId:R,idempotencyKey:"R:user"}`)
3. sessions.changed (running)
4. agent lifecycle `start` (a0)
5. chat delta c0..cN-1 (message cumulative + deltaText)
6. agent lifecycle `end`
7. session.message (assistant, persisted, `__openclaw{id,seq,runId:R}`)
8. chat final cN (message full, usage, stopReason "end_turn")
9. sessions.changed (done; `updatedAt` newer)

**Tool-call turn without approval**
1-4 as above; 5. chat deltas for pre-tool text; 6. agent tool `start` (textLengthBeforeTool = streamed length), `update`* , `result`; 7. more chat deltas (cumulative text continues; keep ONE cumulative message per run, or start a new one but do not send contradictory prefixes); 8. persist: `session.message` for assistant tool-call message (`content:[text,toolCall]`), `session.message` for toolResult message, `session.message` for final assistant; 9. lifecycle `end`, chat `final`, sessions.changed.
(The UI after `final` reconciles with persisted `session.message`/history; transcript messages carry the toolCall/toolResult blocks, A.4.2.)

**Tool-call turn with approval**: as above, between tool `start` and `update/result` insert lifecycle `waiting-approval` + `exec.approval.requested`; wait; on `approval.resolve` emit `exec.approval.resolved` + lifecycle `approval-resolved`; continue/deny. Run stays active (`hasActiveRun:true`) the whole time; no chat events are required while waiting (the UI keeps the spinner because lifecycle has not ended; consider a `tick` or `chat status` heartbeat if idle > tickInterval*2 with no other frames, since silence triggers the health probe, which you answer, so this is fine).

**Aborted turn**: UI sends `chat.abort`/`sessions.abort` -> server cancels model/tool -> res `{ok:true,aborted:true,runIds:[R]}` (or `{ok:true,abortedRunId:R,status:"aborted"}`) -> emit `agent lifecycle phase:"end" data.aborted:true` (or error) -> persist partial assistant message with `stopReason:"aborted"` as `session.message` (optional) -> `chat state:"aborted"` (message = partial assistant, optional) -> `sessions.changed` (hasActiveRun false, status "killed" or "done"; the UI treats any non-queued/running status as inactive). Pending tools: emit `tool result isError:true` ("aborted") for each started call.

**Error turn**: `agent lifecycle phase:"error"` (data.message) -> persist assistant error message optional (`stopReason:"error"`, `errorMessage`) -> `chat state:"error"` with `errorMessage` and `errorKind` -> `sessions.changed` (status "failed", `lastRunError`). No `final` after `error`.

Rules: exactly ONE terminal chat event (`final|aborted|error`) per run; after it, nothing for that run on `chat` (late `agent` tool events are tolerated).

## A.4 chat.history response (verified against UI)

### A.4.1 Top-level result (`ChatHistoryResult`, `ui/src/pages/chat/chat-history-snapshot.ts`; server payload built in `src/gateway/server-methods/chat-history-handler.ts` ~L612-640)
```json
{"sessionKey":"main","sessionId":"sess_abc",
 "messages":[ ... ],
 "sessionInfo":{"key":"main","kind":"direct","sessionId":"sess_abc","updatedAt":1760000000000,
                "hasActiveRun":false,"status":"done","lastRunId":"R","activeLeafEntryId":"m-9",
                "activeRunIds":[],"queueMode":"followup","thinkingLevel":"off","verboseLevel":"off",
                "model":"m","modelProvider":"p","totalTokens":1234,"contextTokens":200000},
 "thinkingLevel":"off","verboseLevel":"off","fastMode":false,
 "defaults":{...},"toolOverrides":{...},
 "pendingInputs":{"items":[],"total":0},
 "hasMore":true,"olderCursor":"history-page:...","nextOffset":80,"totalMessages":412,"completeSnapshot":false,
 "deltaCursor":"...","stateRevision":{...},"windowReset":false,
 "inFlightRun":{"runId":"R","text":"partial so far","textThroughEventSeq":7,"startedAt":1760000000000},
 "activity":[{"messageId":"m-3","items":[...]}],"metadata":{...}}
```
All keys are OPT at the type level (the UI has defensive defaults). Practical REQ set for a working chat:
- `messages` (array; missing -> empty transcript).
- `sessionInfo` (strongly recommended; the UI derives the physical session id from `sessionInfo.sessionId` || `sessionId`, run-active state from `hasActiveRun`/`status` (`src/shared/session-run-state.ts isSessionRunStateActive`: status other than queued/running means inactive; else `hasActiveRun` boolean wins), and `activeLeafEntryId` for edit/branch features). If `sessionInfo` is missing in a full (non-delta) response the UI still renders but cannot know the session id and may refetch; always send it. Minimum: `{key, kind, sessionId, updatedAt, hasActiveRun, status}`.
- `sessionId` top-level (physical id; keep stable per transcript; changes on reset/new-session -> UI clears and reloads).
- `thinkingLevel`, `verboseLevel`: OPT (default "off").
- Everything else OPT.

### A.4.2 Message formats (transcript messages)
Type source: `packages/llm-core/src/types.ts`; UI normalizers: `ui/src/lib/chat/message-normalizer.ts`, `src/chat/tool-content.ts`, `ui/src/lib/chat/tool-cards.ts`. Every message REQ: `role` (`visibleChatHistoryMessages` drops entries without a string role). Content is a string OR an array of blocks; always send arrays except trivial user text.

User:
```json
{"role":"user","content":[{"type":"text","text":"hi"},{"type":"image","data":"<b64>","mimeType":"image/png"}],
 "timestamp":1760000000000,"__openclaw":{"id":"m-1","seq":1,"runId":"R","idempotencyKey":"R:user"}}
```
Assistant:
```json
{"role":"assistant","content":[
   {"type":"thinking","thinking":"reasoning text"},
   {"type":"text","text":"Running ls"},
   {"type":"toolCall","id":"call_1","name":"exec","arguments":{"command":"ls"}}],
 "api":"anthropic-messages","provider":"anthropic","model":"claude-x",
 "usage":{"input":10,"output":20,"cacheRead":0,"cacheWrite":0,"totalTokens":30,
          "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},
 "stopReason":"toolUse","timestamp":1760000000500,"errorMessage"?:"..",
 "__openclaw":{"id":"m-2","seq":2,"runId":"R"}}
```
`stopReason` (transcript) in `stop|length|toolUse|error|aborted`. Tool result:
```json
{"role":"toolResult","toolCallId":"call_1","toolName":"exec",
 "content":[{"type":"text","text":"file.txt"}],"details":{"exitCode":0},"isError":false,
 "timestamp":1760000000900,"__openclaw":{"id":"m-3","seq":3,"runId":"R"}}
```
Facts verified in the UI normalizers:
- Tool call block accepted as `type` in `toolCall|tool_use|tool_call|toolUse`; id from `id|tool_call_id|toolCallId|tool_use_id|toolUseId`; args from `args|arguments|input` (object or JSON string). Name from `name`.
- Tool result accepted as separate message `role:"toolResult"` (also `"tool"`) or inline block `type:"tool_result"` (`tool_use_id`/`toolCallId`, `content`). The UI pairs call and result by id; an unpaired call renders as a pending/unknown card.
- Thinking: block `type:"thinking"` with `thinking` string (also `text`). Shown in the reasoning disclosure; omit if not wanted.
- Attachments/images: user `image` block `{type:"image",data:<base64 no prefix>,mimeType}`; also tolerated `{type:"image",source:{type:"base64",media_type,data}}` and `url`. Non-image attachments are referenced via text; no separate attachments field in history. Large images should be omitted/replaced by a placeholder text block to stay under `maxBytes`.
- `usage`/`model`/`provider`/`api`/`timestamp` OPT for display (token/cost footer, model chip). `timestamp` REQ-ish: messages without it sort by array order but show no time.
- Display override `openclawDisplayContent` (array of blocks) on a message replaces `content` for rendering at display time (used for command/skill expansions, redactions). OPT.
- Identity `__openclaw` OPT in history, but strongly recommended: `id` (stable string) lets the UI dedup history vs `session.message` and request older pages by `messageId`; `seq` positive int increasing in transcript order; without ids, live `session.message` reconciliation can duplicate bubbles.
- Truncation markers: when `toolResultMaxChars` is exceeded, truncate the text block and append a marker; optionally set `__openclaw.truncated`/`omitted` so the UI offers expansion via `chat.message.get` (field names: see `src/gateway/chat-display-projection.ts`; skippable).

### A.4.3 Ordering and window
`messages` ascending (oldest first), last element newest. History returns the newest `limit` messages (default UI request 80, compact 8) not exceeding `maxBytes` (262144); drop oldest first when over budget and set `hasMore`.

### A.4.4 Pagination (older pages)
Response fields: `hasMore:boolean`, `olderCursor:string` (opaque, `history-page:<base64url({sessionId,source,messageId,direction:"older"|"newer"})>`, <=4096 chars), `nextOffset:int`, `totalMessages:int`, `completeSnapshot:boolean`, `offset?:int`.
- UI "load older" (`ui/src/pages/chat/chat-older-history-page.ts`): requires `pagination.hasMore` and `olderCursor`; it requests `chat.history` with the oldest known native message as selector `{messageId, sessionId}` (or `{cursor}`) plus `limit/maxBytes`. The server must return the page of messages strictly older than `messageId`, ascending, and a new `olderCursor`/`hasMore`.
- Simplest consistent implementation: support `offset` + `limit` internally; return `hasMore = (nextOffset < totalMessages)`, `nextOffset`, `totalMessages`; implement the `messageId` selector as "page ending before that message".
- If `hasMore:false`/absent the UI never asks for older pages. A server may return the entire transcript (bounded by maxBytes) with `completeSnapshot:true`, `hasMore:false` for small chats. Guard against infinite loops: if `hasMore && olderCursor === requestedCursor` the UI aborts the loop (`chat-older-history-page.ts` ~L213).
- Held-gap logic (`chat-history-held-gap.ts`) uses `totalMessages - nextOffset` arithmetic: keep `totalMessages` and `nextOffset` consistent (nextOffset = count of messages newer than... i.e. number of messages already delivered from the newest end) when you return them; if unsure, omit `totalMessages`/`nextOffset` and send only `hasMore`+`olderCursor`.
- `pendingInputs` page (`ChatPendingInputsPage`): `{items:[{runId,messageId?,text,...}],total,queuedCount?,nextBefore?}`; OPT (default empty). `inputReceipts`/`inputConsumptions` OPT.
- `inFlightRun` (REQ for correct reload mid-run): `{runId, text?:string, textThroughEventSeq?:int, startedAt?:ms, events?:[agent-like tool events], plan?}`. When the UI reconnects or a second window loads history during a run, it seeds the streaming bubble from `inFlightRun.text` and continues from chat deltas with `seq > textThroughEventSeq`. Send it whenever `sessionInfo.hasActiveRun===true`; omit otherwise. If you omit it during an active run, the UI shows an idle-looking transcript until the next delta, then hits "missing baseline" unless deltas carry `message` (another reason to send cumulative `message` on every delta). PolyMind: right after a start `inFlightRun` has an empty `text` and no `textThroughEventSeq`, see "A chat that is running" in 7.2.

### A.4.5 `chat.history` while a run is active - consistency rule
The history snapshot must not include the in-flight assistant message in `messages` (it is represented by `inFlightRun.text`); user message of the active run IS in `messages`. After the run completes the persisted assistant message appears in messages and `inFlightRun` disappears.

### A.4.6 Cursor / compact-delta mode (OPT, skip)
`knownState` (`{stateRevision?, sessionInfo?, ...}`) plus `cursor` (previous `deltaCursor`) request `chat-history-compact-delta-v1` responses: `{"kind":"delta","messages":[<envelope with message>],"deltaCursor":"..","sessionInfo":{...REQUIRED},"stateRevision":{...}}` or `{"kind":"reset"}`. The UI only sends `cursor` if a previous response contained `deltaCursor`. A Rust server that never returns `deltaCursor` always gets full snapshots; this is fully supported. If you do return `kind:"delta"`, omitting `sessionInfo` makes the UI raise "chat history delta omitted uncached session metadata". `{kind:"reset"}` makes the UI retry without cursor.
`windowReset:true` means the returned window replaced a previous one (UI discards cached older pages).

### A.4.7 What breaks the UI if missing (summary)
| missing | effect |
|---|---|
| `role` on a message | message dropped |
| `sessionInfo` / `sessionId` | session identity unknown, repeated reloads, abort/send `expectedSessionId` mismatch |
| `inFlightRun` during active run + deltas without `message` | "chat stream baseline missing" -> reconnect loop |
| `delta.deltaText` field absent | schema error, event dropped |
| `final.message` | falls back to streamed text; if none, history reload |
| `payload.seq` / `runId` / `sessionKey` on chat events | event dropped |
| `__openclaw` identity on `session.message` | payload dropped |
| `sessions.messages.subscribe` not implemented | history hydration fails |
| ack to `chat.send` slower than 60 s | forced reconnect |
| `tick` events / `health` method | watchdog reconnect every 2*tickInterval |
| `hasMore:true` without `olderCursor` | no older-page loading |

## A.5 Method/event minimum set for chat (checklist for Rust)
Methods: `connect`, `health`, `chat.send`, `chat.history`, `chat.abort` (+`sessions.abort`), `sessions.messages.subscribe`, `sessions.messages.unsubscribe`, `agent.identity.get`, `chat.metadata`, `exec.approval.list`, `plugin.approval.list`, `openclaw.approval.list`, `approval.resolve`, `sessions.subscribe`/`sessions.list` (sessions section).
Events: `connect.challenge`, `tick`, `chat`, `agent`, `session.message`, `sessions.changed`, `exec.approval.requested/resolved`.
Do NOT advertise (UI hides feature, no server work): `chat.startup`, `chat.inject`, `chat.message.get`, `agent`, `agent.wait`, `sessions.send`, capability `session-approval-recipients-v1`, any `deltaCursor` use.

## A.6 Unverified / to double-check while implementing
- Exact `ChatAttachmentSchema` members and base64 vs data-URL expectation (`schema/logs-chat.ts`, `ui/src/pages/chat/chat-send-request.ts`).
- Exact `sessions.send` result and `agent` ack shape (only needed if those methods are advertised).
- `sessions.messages.unsubscribe` result shape beyond `key`.
- Whether `chat.startup` can be un-advertised without a UI fallback cost (`ui/src/pages/chat/chat-history.ts`).
- Exact truncation marker fields on messages (`src/gateway/chat-display-projection.ts`).
- `requireIdle` busy error code/details (`chat-send-input-dispatch.ts`).
- Full `GatewaySessionRow` required fields beyond `key` and `kind` (`schema/sessions-row.ts` has ~140 optional fields; the UI sanitizes missing ones).

---

# Part B. Sessions, agents, models, users, projects, tools, session events

Source tree: `_vendor/openclaw` (OC). Paths below are relative to that root.
Legend: **REQ** = UI is unusable or blocks without it; **DEG** = UI degrades (panel hidden/disabled/error toast) when
unadvertised or failing; **OPT** = safe to omit. "Advertised" = present in `hello-ok.features.methods`.

## B0. Cross-cutting facts that drive every decision below

1. **Advertisement gating is the main lever.** Almost every UI feature calls
   `canCallGatewayMethod / canPresentGatewayMethod / readSessionMethodAccess` (`ui/src/lib/gateway-methods.ts`,
   `ui/src/lib/session-method-access.ts`). These require BOTH:
   - `hello.features.methods` contains the method name (`isGatewayMethodAdvertised`; if `features.methods` is not an array
     it returns `null` which is treated as "not advertised" -> feature hidden), and
   - `hello.auth.scopes` satisfy the method's required scope (`roleScopesAllow`, `src/shared/operator-scope-compat.ts`).
   `operator.admin` satisfies every operator scope, so a loopback desktop app can return
   `auth: {role:"operator", scopes:["operator.admin"]}` and never think about scopes again.
   => **Advertise only what you implement.** Unadvertised methods are never sent; the matching button/panel is hidden
   or disabled with a reason string. Calling an unknown method anyway yields (OC server behaviour,
   `src/gateway/server-methods.ts:418`) `{ok:false,error:{code:"INVALID_REQUEST",message:"unknown method: <m>"}}`; use the same.
   Error codes: `packages/gateway-protocol/src/gateway-error-codes.ts` (INVALID_REQUEST, FORBIDDEN, UNAVAILABLE, NOT_PAIRED, ...).
   Missing-scope errors carry `details:{code:"MISSING_SCOPE",missingScope,requiredScopes:[..]}` (`schema/error-codes.ts`).
2. **Method -> required scope table** lives in `src/gateway/methods/core-descriptors.ts` (rows
   `[method, group, scope, since, opts]`), e.g. `sessions.describe operator.read`, `sessions.patch dynamic`,
   `sessions.create dynamic`, `sessions.abort operator.write`. Irrelevant if you grant `operator.admin`.
3. **Schemas are TypeBox "closedObject"** (additionalProperties:false) for *params* — the UI only sends fields in the schema, so
   your server can use serde with `deny_unknown_fields = false` and ignore everything it does not model. *Results* are mostly
   open on the client side (UI reads fields defensively), except where noted. Session rows have `additionalProperties:true`.
4. **Capability strings** the UI offers in `connect.params.caps` are listed in `ui/src/api/gateway-connect-plan.ts:~235-290`
   (`session-row-deltas`, `chat-history-compact-delta-v1`, `model-catalog-snapshot`, ...). Every compact/delta encoding is
   *opt-in on the server side*: if the server never emits `sharedFacts / rowsRevision / rowsDelta / sessionFieldRefs /
   full|base|set|remove row deltas / models.snapshot`, the UI works with plain full payloads. **Do not implement the delta
   encodings in phase A.**
5. **Server capabilities** (`connect.challenge.payload.capabilities`, `packages/gateway-protocol/src/server-capabilities.ts`):
   send `[]` (or omit). If the challenge does not list `model-catalog-snapshot` the client never sends
   `connect.params.modelCatalog` (`packages/gateway-client/src/model-catalog-connect.ts`), so the model catalog is fetched
   with plain `models.list` only. Likewise omit `session-list-exclude-subagent-keys`, `session-settings-cas-v1`, etc.
   (the UI then falls back to older request shapes).
6. **Hello snapshot keys used here** (`schema/snapshot.ts`): `snapshot.sessionDefaults = {defaultAgentId, mainKey, mainSessionKey, scope, ownership?, selectionRequired?, modelConfigured?}`.
   `mainSessionKey` is read by `ui/src/lib/sessions/navigation.ts`, `session-key.ts`, `session-deletions.ts` to alias
   `"main"` / `"global"` -> canonical key. Required for correct routing.

## B1. Session identity / key grammar (the UI hard-codes this)

Source: `packages/session-url-contract/src/{session-key.ts,grammar.ts,index.ts}`, `src/routing/session-key.ts`.

- Canonical store key: `agent:<agentId>:<rest>`; `agentId` is lower-case `[a-z0-9_-]`, `rest` is non-empty, no empty `:` segments.
- Main session of an agent: `agent:<agentId>:main` (`buildAgentMainSessionKey`, `DEFAULT_MAIN_KEY="main"`).
  `hello.snapshot.sessionDefaults.mainKey="main"`, `mainSessionKey="agent:<default>:main"`, `scope:"per-sender"`.
- Dashboard/new sessions created by `sessions.create` have `agent:<id>:dashboard:<uuid>` (placeholder in
  `src/gateway/server-methods/session-create-root.ts:95` is `agent:<id>:dashboard:pending`). Any `rest` is legal as long as it
  is stable and unique; **recommend `agent:<id>:dashboard:<uuid-v4>`** because the UI URL builder
  (`buildControlUiSessionPath`) extracts a trailing UUID (`SESSION_UUID_SUFFIX_RE`) to make short URLs
  `/chat/<agent>/<slug>-<first 8 hex of uuid>` and resolves them back with `sessions.resolve {shortId, slugHint, agentId}`.
  If the key has no UUID suffix the URL becomes `/chat/<agent>/<seg1>/<seg2>...` (works, just longer).
- Reserved `rest` values: `main`, `global`, `boot`, `sessions` (`isReservedSessionRest`).
- Other known shapes: `agent:<id>:subagent:<uuid>`, `agent:<id>:cron:<jobId>[:run:<runId>]`, incognito
  `agent:<id>:(dashboard|subagent|internal-session-effects):incognito-<x>` (`INCOGNITO_SESSION_RE`).
  Polymind sub-chats / sub-agents map to `subagent:` + `parentSessionKey/spawnedBy` (see row fields).
- Requests accept a bare `key` (`"main"`) plus optional `agentId`; the server canonicalises via `toAgentStoreSessionKey`.
  Simplest Rust rule: if `key` parses as `agent:*` use it, else if `key=="main"` -> main session of `agentId||defaultAgentId`,
  else `agent:<agentId||default>:<key>`. Echo the **canonical** key in every result/event.
- `sessionId` (opaque per-transcript id, uuid) differs from `key` and changes on `sessions.reset`; UI uses it for
  optimistic-concurrency (`expectedSessionId`) and stale-event rejection. Provide it on every row.

## B2. Session row (`SessionRow`) — what the UI reads

Schema: `packages/gateway-protocol/src/schema/sessions-row.ts` (`SessionRowSchema`, additionalProperties:true), extended on
the wire by `src/gateway/session-utils.types.ts` (`GatewaySessionRow`; UI type alias in `ui/src/api/types.ts:125`).
All fields except `key` and `kind` are optional on the wire; below is what matters.

**Minimal row (sidebar + chat header + model picker functional):**
```json
{
  "key": "agent:main:dashboard:7b1c5c2e-1a3f-4c0e-9d57-0a1b2c3d4e5f",
  "kind": "direct",
  "agentId": "main",
  "sessionId": "0b8e...uuid",
  "hasMessages": true,
  "displayName": "Refactor the router",
  "derivedTitle": "Refactor the router",
  "label": null,
  "lastMessagePreview": "Done. I moved ...",
  "updatedAt": 1766300000000,
  "createdAt": 1766299000000,
  "status": "running",
  "hasActiveRun": true,
  "activeRunIds": ["run_01"],
  "model": "claude-sonnet-4-5",
  "modelProvider": "anthropic",
  "modelOverrideSource": "user",
  "isMain": false,
  "archived": false,
  "pinned": false,
  "unread": false,
  "totalTokens": 1234,
  "contextTokens": 200000,
  "permissionMode": "guarded",
  "thinkingLevel": "medium"
}
```
Field semantics:
| field | type | notes |
|---|---|---|
| `key` | string REQ | canonical key (B1) |
| `kind` | `"direct"\|"group"\|"global"\|"unknown"` REQ | use `direct` for all user chats, `global` for key `global`. List params `includeGlobal/includeUnknown` filter on it. |
| `agentId` | string | owner agent; UI falls back to parsing the key |
| `sessionId` | string | see B1 |
| `label` | string\|null | user-set name (patch `label`). Unique per agent/group on server (see `SessionLabelString`). |
| `displayName` | string | prepared title; UI title = first non-empty of `label`, `displayName`, `derivedTitle`, `lastMessagePreview`. Safe approach: always fill `displayName` with the best title. |
| `derivedTitle`, `autoLabel`, `titlePending` | | auto title; `titlePending:true` shows skeleton until a later `sessions.changed` supplies the title |
| `lastMessagePreview`, `lastAssistantMessage{text,timestamp}` | | only emitted when list param `includeLastMessage:true` |
| `updatedAt` | number\|null (ms) | sort key; list default sort is `updatedAt` desc. Rows with `null` allowed. |
| `snapshotAt`, `lastActivityAt`, `lastInteractionAt` | ms | optional; `lastInteractionAt` used when `sortBy:"lastInteractionAt"` |
| `status` | `queued\|running\|done\|failed\|interrupted\|killed\|timeout` | drives the sidebar spinner/dot; terminal statuses clear "running". Map Polymind run state. |
| `hasActiveRun`, `activeRunIds` | bool, string[] | in `GatewaySessionRow`; used by event reconciliation (`parseSessionChangedEvent`) to decide "run ended". Keep consistent with `status`. |
| `model`, `modelProvider` | strings | `model` is the bare id, `modelProvider` the provider id; UI forms ref `${modelProvider}/${model}` (cf. `components/model-picker-options.ts:77`). `modelDisplayName`, `activeModel`, `activeModelProvider` optional. |
| `modelOverrideSource` | `user\|auto\|inherited\|null` | `user` = explicit override -> picker shows it as pinned |
| `modelSelectionLocked`, `runtimeSelectionLocked` | bool | disables picker; omit |
| `thinkingLevel`, `thinkingLevels[{id,label,fallback?}]`, `thinkingOptions[]`, `thinkingDefault`, `reasoningLevel`, `fastMode` | | composer reasoning control; omit => control hidden |
| `contextWindow(s)`, `contextWindowDefault`, `contextTokens`, `totalTokens`, `totalTokensFresh`, `inputTokens`, `outputTokens`, `estimatedCostUsd`, `usageReport{state}` | | context meter/usage; optional. (No-billing policy: never send cost, or send 0/omit.) |
| `archived`, `archivedAt`, `archiveReason`, `archivedBy` | | archive; `archived` filter on list |
| `pinned`, `pinnedAt`, `sidebarRoot`, `sidebarParentKey`, `sidebarParentHidden`, `snoozedUntil`, `snoozedAt` | | sidebar organisation; optional |
| `unread`, `lastReadAt`, `markedUnreadAt` | | unread dot; patch `unread:false` marks read |
| `isMain`, `isBackground`, `isDock` | bool | main row highlighted; `isDock` rows hidden when `excludeDock:true` (UI always sends it) |
| `spawnedBy`, `parentSessionKey`, `parentSessionId`, `childSessions[]`, `spawnDepth`, `subagentRole`, `controlOwnerSessionKey` | | sub-agent tree (sidebar children, subagents panel). Map Polymind sub-chats/sub-agents here. `spawnedBy` is the filter param for "children of X". |
| `projectId`, `workspaceDir`, `execCwd`, `worktree{id,branch,repoRoot}`, `worktreeState`, `repository{url,ref,branch}`, `deviceFolder{deviceId,path}` | | workspace binding shown in header/diff panel; `projectId`+`workspaceDir` are the useful ones for Polymind folder projects |
| `permissionMode`, `permissionModeInherited?` | `read-only\|guarded\|workspace\|full`, boolean | composer permission chip. Map Polymind Plan/Act + auto-approve here (read-only ~ Plan, guarded ~ Act w/ prompts, workspace/full ~ auto-approve). |
| `toolOverrides{mcpServers:{name:bool},mcpToolsDeny:{name:[tools]},skills:{name:bool},webSearch}` | | per-session MCP/skill toggles (`sessions.patch toolOverrides`) |
| `visibility`, `owner`, `participants`, `createdActor`, `sharingRole`... | | multi-user/sharing; omit (single local user) |
| `channel`, `accountId`, `peerKind`, `chatType`, `origin`, `deliveryContext`, `lastChannel`, `lastTo` | | channel-originated sessions (Telegram etc.); omit for local |
| `hasBoard`, `boardFace`, `boardPresentation` | | "board/dashboard" feature; omit (`hasBoard:false`) |
| `placement`, `placementMove` | | remote worker placement; omit |
| `rowMode`, `sharedFacts`, `lifecycleRevision`, `sessionModelRevision`, `ancestorRevision` | | delta/CAS plumbing; omit (see B0.4). If you want CAS later: `lifecycleRevision` is an opaque string that changes on reset/delete. |

`SessionRow` field groups per `rowMode` (`packages/gateway-protocol/src/session-row-fields.ts`: `SESSION_DASHBOARD_ROW_FIELDS`,
`SESSION_ROW_DETAIL_FIELDS`): `sidebar`/`compact`/`dashboard` are just *projections*; returning full rows for every mode is valid.

## B3. Sessions methods

### B3.1 `sessions.list` — **REQ**
Params (`schema/sessions-list.ts` `SessionsListParamsSchema`; the UI composes them in `ui/src/lib/sessions/session-requests.ts:buildSessionListParams`):
`{source?: "sidebar"|"dashboard"|"activity"|"sessions-page"|"chat-pane"|"agent-roster"|"command-palette"|..., rowMode?: "compact"|"dashboard"|"sidebar", limit?, offset?, activeMinutes?, activeOnly?, snoozedOnly?, sortBy?: "updatedAt"|"lastInteractionAt"|"activity", includeGlobal?, includeUnknown?, excludeSubagents?, excludeSubagentKeys?, excludeCron?, excludeCronKeys?, excludeSystem?, excludeDock?, configuredAgentsOnly?, includeDerivedTitles?, includeLastMessage?, includeActivitySummary?, includeOwnerSessionCounts?, includeAgentActivity?, unreadAgentsOnly?, label?, projectId?, workspaceDir?, group?, pinned?, hasBoard?, boardFace?, ownerId?, involvingMe?, spawnedBy?, sidebarChildren?, subagentView?: "working"|"finished", agentId?, search?, searchTitlesOnly?, archived?: bool|"all", ifRowsRevision?}`.
Typical sidebar call: `{source:"sidebar",rowMode:"sidebar",limit:<SIDEBAR_SESSION_ROSTER_LIMIT>,agentId:"main",excludeDock:true,includeGlobal:true,includeUnknown:true,configuredAgentsOnly:true,includeDerivedTitles:true,includeLastMessage:true}`.
The UI additionally sends `ifRowsRevision:""` (conditional-read opt-in) in non-sidebar modes: **ignore it** and return full rows without `rowsRevision`.
Result (`src/shared/session-types.ts:SessionsListResultBase`, `src/gateway/session-utils.types.ts:SessionsListResult`):
```json
{
  "ts": 1766300000000,
  "path": "polymind.db",
  "count": 2,
  "totalCount": 2,
  "limitApplied": 100,
  "offset": 0,
  "nextOffset": null,
  "hasMore": false,
  "defaults": { "modelProvider": "anthropic", "model": "claude-sonnet-4-5", "contextTokens": 200000 },
  "sessions": [ { "key": "agent:main:main", "kind": "direct", "isMain": true, "updatedAt": 1766300000000 } ]
}
```
REQ fields: `ts`(int), `path`(string, display only), `count`, `defaults{modelProvider|null, model|null, contextTokens|null}`, `sessions[]`.
Pagination: UI loops while `hasMore` using `nextOffset ?? offset+len` and aborts with "Session list pagination did not advance" if it does not grow. Optional: `owners`, `ownerSessionCounts`, `unreadAgentIds[]`, `agentActivity[{agentId,reply?,activeKeys?}]` (when `includeAgentActivity`), `people`, `activityPulse`, `activityExpiresAt`, `involvingProfileId`.
`defaults` extras the new-session page uses: `contextWindow(s)`, `thinkingLevels`, `thinkingDefault`, `agentRuntime`, `communication`, `modelSelectionTarget`.
If the call fails the sidebar shows the error text (`primarySessionListError`) and retries on events; chat of the main session still opens via direct key. Not a crash, but practically unusable => REQ.
Filtering the server must honour at minimum: `agentId`, `archived`, `limit/offset`, `spawnedBy`, `excludeSubagents`, `excludeCron`, `search`, `pinned`; others may be ignored (but then keep `excludeDock` semantic = hide `isDock`).

### B3.2 `sessions.describe` — **REQ** (called for chat header/route load and sidebar refresh)
Params `{key, agentId?, includeNativeSubagents?, includeDerivedTitles?, includeLastMessage?}` (`schema/sessions.ts:260`).
Result `{ "session": <SessionRow> | null, "nativeSubagents"?: {coverage:"live", children:[{id,label,status}], truncated:bool} }`
(`src/gateway/server-methods/sessions-read-by-key.ts:44-230`). `session:null` = does not exist/not visible (UI shows "session not found"/home). Include list-only `includeDerivedTitles/includeLastMessage` fields when asked.

### B3.3 `sessions.create` — **REQ** (new-session page, "+" button, first message)
Params `SessionsCreateParamsSchema` (`schema/sessions-create.ts`); everything optional:
`key?, idempotencyKey?, agentId?, label?, displayName?, titleSource?, category?, model?, agentRuntime?, contextWindow?, thinkingLevel?, fastMode?, permissionMode?, communication?, toolOverrides?, incognito?, visibility?("normal"|"draft"|"incognito"...), catalogId?, parentSessionKey?, spawnDepth?, fork?, forkFrom?, task?, message?, mentions?, attachments?, projectId?, projectGitUrl?, repository?, deviceFolder?, worktree?, worktreeSource?, worktreeBaseRef?, worktreeName?, execNode?, cwd?, timeoutMs?, widgetPrompt?, surface?`.
The new-session page sends (`ui/src/pages/new-session/draft-create-params.ts`): `agentId, model ("provider/id" or "<model>@<authProfileId>"), agentRuntime, contextWindow, thinkingLevel, fastMode, projectId, cwd, worktree..., permissionMode, visibility, toolOverrides, category, message ("" when remote placement), displayName, attachments, mentions`.
**`message` non-empty starts the first agent turn inside `sessions.create`** — this is the primary "first message" path, not `chat.send`.
Result (`SessionsCreateResultSchema`, additionalProperties:true):
```json
{ "ok": true, "key": "agent:main:dashboard:<uuid>", "sessionId": "<uuid>", "entry": { ...row-ish... },
  "runStarted": true, "runId": "run_01", "messageSeq": 1 }
```
On failure to start the run after creating: `{ok:true,key,runStarted:false,runError:{code,message}}`. Idempotent on `idempotencyKey`/`key` ("adopt existing" when the same key is re-sent). Must be **advertised** — `readSessionMethodAccess` blocks submit otherwise ("method-unavailable"). Then emit `sessions.changed {reason:"create"}` (B5).

### B3.4 `sessions.patch` — **REQ** (rename, model/permission/thinking change, archive, pin, unread)
Params (`schema/sessions-patch.ts`): `{key, agentId?, expectedSessionId?, expectedLifecycleRevision?, expectedMarkedUnreadAt?, ...mutation}` where mutation fields (all optional, `null` clears):
`label, autoLabel, icon, color, category, boardFace, boardPresentation, statusNote, attention, ttlMinutes, archived, requestArchiveUndo, pinned, sidebarRoot, sidebarParentKey, snoozedUntil, unread, contextWindow, thinkingLevel, cyberAccessProgram, fastMode, toolOverrides, verboseLevel, traceLevel, reasoningLevel, responseUsage, elevatedLevel, exec*, permissionMode, communication, sandboxMode, model, agentRuntime, sendPolicy, groupActivation, ...`.
Model change = `{key, model:"provider/id"}` (or `null` to reset to agent default). Result (`packages/gateway-protocol/src/sessions-patch-result.ts`):
```json
{ "ok": true, "path": "polymind.db", "key": "agent:main:main", "entry": { /* partial row */ },
  "resolved": { "modelProvider":"anthropic","model":"claude-sonnet-4-5","thinkingLevel":"medium",
                "thinkingLevels":[{"id":"off","label":"Off"}],"contextWindow":"200k" },
  "archiveUndoToken": "tok" }
```
`resolved` is optional but feeds the composer chips; `archiveUndoToken` only if `requestArchiveUndo:true` (omit and the undo toast is not shown). Delete-via-patch variant returns `{ok:true,key,deleted:true}`.
`sessions.patch.many` (`SessionsPatchManyParamsSchema {targets[],patch}` -> `{outcomes[{ok,key,agentId?,error?}]}`) is used by multi-select organiser: **OPT**.
Expectation fields (`expectedSessionId`, `expectedLifecycleRevision`...): on mismatch respond `error{code:"INVALID_REQUEST"|"UNAVAILABLE",message:"session changed"}`; safe to ignore in phase A.
`archived:true` uses a long timeout (`SESSION_ARCHIVE_REQUEST_OPTIONS`).

### B3.5 `sessions.delete` — **DEG** (menu "Delete")
Params `{key, agentId?, deleteTranscript?, purge?, expectedSessionId?, expectedLifecycleRevision?, expectedSessionUpdatedAt?, emitLifecycleHooks?, archivedOnly?}` (`schema/sessions-delete.ts`).
Result `{ok:true,key,deleted:bool,archived:string[],purgeStatus?:"purged"|"already-absent",worktreePreserved?}`. Emit `sessions.changed {reason:"delete"}`.
Unadvertised => Delete item hidden (`components/session-menu-access.ts`).

### B3.6 `sessions.reset` — **DEG** ("New chat in same key"/`/new`, `/reset`)
Params `{key, agentId?, reason?: "new"|"reset", expectedSessionId?}`; result `{ok:true,key,entry,resolved?}` (same shape as patch). Must rotate `sessionId`, clear transcript pointer, emit `sessions.changed {reason:"reset"|"new"}`. UI ignores the result body (`requestSessionReset` returns void) but waits for the response.

### B3.7 `sessions.resolve` — **REQ for deep links/reload** (route loader)
Params `{key?, sessionId?, label?, reference?{key,slug?}, shortId?, slugHint?, agentId?, spawnedBy?, includeGlobal?, includeUnknown?, allowMissing?}`.
Result union (`schema/sessions-resolve.ts`): `{ok:true,key,agentId,displayName?,boardFace?,boardPresentation?}` or `{ok:false,candidates?:[{key,agentId,displayName?}...]}` (ambiguous short id). Used by `ui/src/pages/chat/route-loader-*.ts`, `app/bootstrap-location.ts`. Without it, opening `/chat/<agent>/<slug>-<shortid>` URLs after reload shows "session not found" (the main session `/chat/<agent>` still works). `shortId` = first >=8 hex chars of the uuid suffix.

### B3.8 `sessions.abort` — **REQ** (Stop button)
Params `{key?, runId?, agentId?, clearQueued?, userInitiated?}`; result `{ok:true,abortedRunId:string|null,status:"aborted"|"no-active-run"}` (`sessions-abort.ts:71`). (`chat.abort` is the other stop path — Part A.) Also should push the terminal chat/agent event for the run.

### B3.9 `sessions.subscribe` — **REQ** (call right after hello; `ui/src/app/gateway-message-bodies.ts`, `lib/sessions/session-event-subscription.ts`)
Params = `SessionsListParams` fields + `includeMessageBodies?: bool` (`SessionsSubscribeParamsSchema`). Result `{subscribed:true}` or `{subscribed:true,list:<sessions.list result>}` when list params given. Semantics: registers this connection for `sessions.changed` / `session.message` events (server `context.subscribeSessionEvents(connId)`). In a single-client desktop app you may broadcast session events to every connection unconditionally, but still answer this call. `sessions.messages.subscribe/unsubscribe` (`{key,agentId?,subscriptionId?...}` -> `{subscribed,key}`) are for per-session message streaming — Part A's area.
`sessions.viewers.set {sessionKeys[],agentId?}` -> `{sessionKeys[]}` (presence "viewing" markers): OPT.

### B3.10 `sessions.search` — **DEG** (sessions page transcript search, command palette)
Params (`schema/sessions-search.ts`): `{query (1..4096), limit?(<=25), agentId?|sessionKeys?|recall?|scope?{...list filters}}`.
Result `{results:[{sessionKey,sessionId,messageId,role:"user"|"assistant",timestamp,snippet,matchLines?,score}], sessions?:SessionRow[](<=25), indexing?:bool, truncated?:bool, archivedTranscriptsExcluded?:int}`. Needs full-text over Polymind messages (SQLite FTS5). Omit in phase A (search box falls back to title filtering via `sessions.list {search}`).

### B3.11 `sessions.usage` — **DEG/OPT** (Usage page, context meter report `lib/session-context-report.ts`, `lib/sessions/usage.ts`)
Params `SessionsUsageParamsSchema` (`schema/sessions.ts:530`): `{key?, agentId?, agentScope?:"all", startDate?, endDate?, range?:"7d"|"30d"|"90d"|"1y"|"all", groupBy?, timeZone?, limit?, offset?, projection?:"overview"|"activity", sort?, includeContextWeight?,...}`.
Result type is the UI-private `SessionsUsageResult` in `ui/src/pages/usage/data-types.ts` (not in protocol package) — **read that file before implementing**. Do not advertise in phase A (Usage nav item then hidden/disabled). Map later onto Polymind `UsageRecord` (tokens, latency; NO cost per no-billing policy).

### B3.12 `sessions.move`, `sessions.dispatch`, `sessions.reclaim`, `sessions.processes.list`, `sessions.github.*`, `sessions.files.*`, `sessions.diff`
- `sessions.move/dispatch/reclaim` = remote worker/device placement (`schema/session-placement.ts`): **OPT, never advertise** (local app).
- `sessions.processes.list` = background process panel: OPT.
- `sessions.github.status/publish`: OPT.
- `sessions.files.{list,get,set,stat,preview,preview.release,reveal,download,assets}` (`schema/sessions-files.ts`): workspace file browser/preview in the chat side panel. **DEG** — map to project file tree later (Polymind pm-tools fs). Note only.
- `sessions.diff {sessionKey,agentId?,scope?:"all"|"uncommitted"|"commit",commit?,summaryOnly?,poll?}` -> `{sessionKey,root?,branch?,baseRef?,aheadCount?,commits?,files:[{path,oldPath?,status:"added|modified|deleted|renamed",additions,deletions,binary?,untracked?,patch?,truncated?}],additions,deletions,truncated?,computing?,unavailableReason?:"unknown_session|not_git|unknown_commit|workspace_stopped"}` (`schema/sessions.ts:183-243`). This is the natural home for Polymind **checkpoints/diff** (shadow-git compare). **DEG**; strongly recommended in phase B.
- `sessions.branches.list/switch`, `sessions.fork`, `sessions.rewind {...}` (`schema/sessions.ts:477-528`): message edit/branch/rewind. Map to Polymind checkpoint **restore**. Phase B.
- `sessions.catalog.list/read/continue/import/archive/route/startTerminal` (`schema/sessions-catalog.ts`): external CLI session catalog (Claude Code/Codex transcripts on disk). Polymind-relevant (import existing `claude`/`codex` CLI sessions) but **OPT**. If not advertised, sidebar catalog section is simply absent (`components/app-sidebar-session-catalog-live.ts:39` checks `canCallGatewayMethod("sessions.catalog.list")`). Result `{catalogs:[SessionCatalog]}` (empty array valid).
- `sessions.groups.{list,defaults,create,put,rename,update,delete}` (`schema/sessions.ts:411-470`; handlers `sessions-groups.ts`): sidebar folders ("categories"). **DEG** (without them no groups UI). Shapes: list -> `{groups:[{name,position}],sectionOrder?:string[]}`; defaults -> `{defaults:[{name,cwd?,worktree?}]}`; create `{name}` / rename `{name,to}` / delete `{name}` / put `{names[],sectionOrder?}` / update `{name,cwd|null,worktree}` -> `{ok:true,groups,sectionOrder?,updatedSessions?}`. Group name = row `category`; filtering via list param `group`. Emit `sessions.changed {reason:"groups"}` after group mutation (UI reloads groups on that reason, `lib/sessions/index.ts`).
- `sessions.compact {key,...}`: context compaction button: map to engine compaction; **DEG**.
- `sessions.send`, `sessions.steer*`, `sessions.goal.*`, `sessions.pluginPatch`, `sessions.preview`, `sessions.cleanup`, `sessions.members.*`, `sessions.visibility.set`, `session.discussion.*`, `session.reactions.*`, `session.typing`, `sessions.assignOwner`, `sessions.observer/companion`: OPT (multi-user / OC-specific).

## B4. Agents, models, tools, skills

### B4.1 `agents.list` — **REQ**
Params `{includeSessionPlacement?: bool}` (UI sends `true` on boot; ignore). Result (`schema/agents-models-skills.ts:AgentsListResultSchema`):
```json
{
  "defaultId": "main",
  "mainKey": "main",
  "scope": "per-sender",
  "ownership": "sole",
  "agents": [
    { "id": "main", "name": "Polymind", "kind": "agent", "description": "General assistant",
      "identity": { "name": "Polymind", "emoji": "🤖", "avatar": "https://...|data:...", "theme": "..." },
      "workspace": "C:/Users/me/proj", "workspaceGit": true,
      "model": { "primary": "anthropic/claude-sonnet-4-5", "fallbacks": ["groq/llama-3.3-70b"] },
      "thinkingLevels": [{"id":"off","label":"Off"},{"id":"medium","label":"Medium"}], "thinkingDefault": "medium",
      "defaultPermissionMode": "guarded", "newSessionPermissionMode": "guarded" } ]
}
```
REQ: `defaultId, mainKey, scope, agents[].id`. Everything else optional. `status:"degraded"` shows a warning chip. `kind:"system"` hides the agent from pickers (use `"agent"`). `selectionRequired:true` forces an agent-picker first-run flow — **omit**. `sessionPlacement` omit.
`model` is the agent's configured model *ref string* `provider/id`. Agent ids = lower-case slug; **Polymind AgentProfile -> OC agent** (id=handle e.g. `claude`? no — use stable slug; `@handle` mentions stay engine-side).
Failure: `agentsError` is shown on the Agents page and the sidebar agent switcher; chat can still load the main session of the default agent from `hello.snapshot.sessionDefaults`. Practically REQ (new-session page needs an agent).

### B4.2 `agents.create / update / delete / files.list|get|set`, `agent.identity.get` — **DEG**
- `agents.create {name, agentId?, workspace?, model?, emoji?, avatar?, onboarding?, locale?, expectedOwnerId?}` -> `{ok:true,agentId,name,workspace,agentDir?,model?,onboarding?}` (`schema/agents-create.ts`). "Create agent" button gated on advertisement.
- `agents.update {agentId, name?, workspace?, model?|null, agentRuntime?, emoji?, avatar?}` -> `{ok:true,agentId}`; `agents.delete {agentId,deleteFiles?}` -> `{ok:true,agentId,removedBindings:0,removed?[],failed?[]}`.
- `agents.files.list {agentId}` -> `{agentId,workspace,files:[{name,path,missing,size?,updatedAtMs?,hash?,content?}]}` (`schema/agents-files.ts`); `agents.files.get {agentId,name}` -> `{agentId,workspace,file}`; `agents.files.set {agentId,name,content,expectedHash?...}` -> `{ok:true,agentId,workspace,file}`. These are the agent "Files" tab = `AGENTS.md / SOUL.md / IDENTITY.md ...` workspace files. Polymind equivalent: rules files (`AGENTS.md`, `CLAUDE.md`, `.polymind/rules`), skills index. Panel "files" needs BOTH `agents.files.list` and `agents.files.get` advertised (`lib/agents/settings-access.ts:25`).
- `agent.identity.get {agentId?,sessionKey?}` -> `{agentId,name?,nameSource?:"config|agent|workspace|default",avatar?,avatarSource?,avatarStatus?:"none|local|remote|data",avatarReason?,emoji?}` (`schema/agent.ts:299`); drives assistant name/avatar in chat bubbles. Also `agent.identity.changed` event. **DEG** — if missing, name falls back to `control-ui-config.json.assistantName`.
- Agents-page panel availability (`lib/agents/settings-access.ts:resolveAgentSettingsAccess`): overview=`agents.list`; files=`agents.files.list`+`agents.files.get`; tools=`tools.catalog`|`tools.effective`|`config.get`; skills=`skills.status`; channels=`channels.status`; cron=`cron.list`+`cron.status`; memory=`doctor.memory.status`. Panel state `"denied"` when unadvertised (tab shows disabled/hidden, no crash).

### B4.3 `models.list` — **REQ** (new-session model picker, chat header picker, agent model setting)
Params (`schema/model-catalog.ts:ModelsListParamsSchema`, strict): `{agentId?, sessionKey?, authProfileId?, provider?, includeDetails?, includeProviderCapabilities?, includeDefaultModels?, preparedOnly?, refresh?, view?: "default"|"configured"|"provider-config"|"all"}` (UI defaults `view:"configured"`, `lib/model-catalog-cache.ts:161`). `preparedOnly` & `refresh` are mutually exclusive; `sessionKey`/`authProfileId` mutually exclusive. Cache key is the whole param set, so ignoring them is safe.
Result:
```json
{
  "models": [
    { "id": "claude-sonnet-4-5", "name": "Claude Sonnet 4.5", "provider": "anthropic",
      "providerName": "Anthropic", "providerIcon": {"source":"builtin","name":"anthropic"},
      "available": true, "local": false, "reasoning": true, "contextWindow": 200000,
      "input": ["text","image"], "supportsTools": true, "recommended": true,
      "tags": ["free"], "family": "claude-sonnet",
      "thinkingLevels": [{"id":"off","label":"Off"},{"id":"high","label":"High"}], "thinkingDefault": "high" } ],
  "providerPresentations": { "anthropic": { "providerName": "Anthropic", "providerIcon": {"source":"builtin","name":"anthropic"} } },
  "refreshFailed": false,
  "pendingProviders": []
}
```
`ModelChoice` REQ: `id` (bare model id), `name`, `provider`. Selection value the UI sends back everywhere = **`"<provider>/<id>"`** (`components/model-picker-options.ts:77`, `pages/chat/chat-composer-snapshot.ts:57`); with account selection `"<model>@<authProfileId>"` (omit `authProfileId` features). ModelChoice optional (`ModelRuntimeProperties`): `available`(false => greyed out), `manualSelectionAllowed`, `unavailableReason: "missing-auth"|"auth-failed"|"cooldown"|"unsupported-runtime"`, `unavailableUntil`, `contextWindow`, `contextTokens`, `local`, `contextWindows[{id,label,contextWindow}]`, `contextWindowDefault`, `reasoning`, `thinkingLevels`, `thinkingDefault`, `effectiveFastMode`, `serviceTiers`, `supportsFastMode`, `supportsTools`, `input[]("text|image|audio|video|document")` (controls attachment buttons!), `alias`, `family`, `tags`, `recommended`, `apiKeySupported`, `runtimeChoices[]`, `defaultModelRuntimes`.
Result optional: `providerPresentations{providerId:{providerName?,providerIcon?}}`, `modelSelectionPolicy{restricted:true,defaultModel}` (locks picker to one model — omit), `sessionModelRevision`, `defaultModels{automaticUtilityModel,utilityRuntime?}`, `refreshFailed`/`refreshFailures`, `pendingProviders[]` (shows "loading providers" spinner), `accountSelection`, `providerOutcomes[{provider,profileId?,status:"ready"|"auth-rejected"|"unavailable",unlistedConfiguredModelIds?}]`.
Polymind mapping: `Router::list_models` -> `ModelChoice`; **include free-pool models and mark `available:false`+`unavailableReason:"missing-auth"` for providers without key**; use `tags:["free"]` for the free-tier badge (just text); local models -> `local:true`. Provide `Auto` as a pseudo-model? OC has no "auto" concept in the picker; implement as a model `{id:"auto",provider:"polymind",name:"Auto (free first)"}`.
`models.snapshot` event + `connect.modelCatalog`/`knownModelCatalogRevision` (`schema/frames.ts:ModelCatalogTargetSchema`, `model-catalog-publication.ts`): opt-in streaming catalog; skip (B0.5).
`models.list` failure => picker shows "models unavailable" (`chat.modelControls.modelsUnavailable`) and the new-session submit is allowed with default model only. Practically REQ.

### B4.4 `models.probe`, `models.auth*`, `model-providers` page — **DEG**
`models.probe {provider,profileId?,timeoutMs?,agentId?}` -> `{provider,status:"skipped|ok|auth|rate_limit|billing|timeout|format|unknown|no_model",latencyMs?,error?,results:[{profileId?,label,status,latencyMs?,error?}]}` (`agents-models-skills.ts:ModelsProbe*`). Used by the "Model providers"/"Model setup" pages (`ui/src/pages/model-providers`, `model-setup`). **This is the natural surface for Polymind provider+API-key management** — see Part 5.7; implement `models.probe` (key test) + the `models.auth*` family (phase A, Part 6.1) (`ModelAuthStatusResult` in `src/gateway/server-methods/models-auth-status.types.ts`, not fetched) (Part C.4 has the exact shapes), or host Polymind's own provider settings as a custom route.

### B4.5 `tools.catalog`, `tools.effective` — **DEG**
- `tools.catalog {agentId?,includePlugins?}` -> `{agentId, profiles:[{id:"minimal|coding|messaging|full",label}], groups:[{id,label,source:"core|plugin",pluginId?,tools:[{id,label,description,source,risk?:"low|medium|high",tags?,defaultProfiles[]...}]}]}` (`schema/tools-catalog.ts`).
- `tools.effective {agentId?, sessionKey}` -> `{agentId, profile, groups:[{id:"core|plugin|channel|mcp",label,source,tools:[{id,label,description,rawDescription,source,mcpServer?,mcpToolName?,deniedBySession?}]}], notices?:[{id,severity:"info|warning",message,servers?}], toolAccess?}` — feeds the composer "tools" popover and the MCP servers card (`components/mcp-servers-card.tsx`). **Map: Polymind `ToolRegistry` (built-ins grouped `core`, MCP tools grouped `mcp` with `mcpServer`)**. Unadvertised => tools tab hidden. Good phase-B item because it is how per-session MCP toggles (`toolOverrides.mcpServers`) get listed.
- `tools.github.*`, `tools.invoke`, `tools.usage.*`: OPT.

### B4.6 `skills.*` — **DEG/OPT**
`skills.status {agentId?,sessionKey?,refresh?,projection?:"names"}` -> `SkillStatusReport` (UI type `ui/src/api/types.ts` -> `src/agents/skills-status` not fetched; shape: `{workspaceDir,managedSkillsDir,skills:[{name,description,source,enabled,eligible,...}]}` — verify before use); `projection:"names"` -> `{skills:[{name}]}` (`SkillsStatusNamesResultSchema`, used by command palette). Also `skills.categories`, `skills.detail`, `skills.install`, `skills.update`, `skills.bins`, `skills.library.{list,read,save,upload}`, `skills.workshop.*` (all in `agents-models-skills.ts`, `skill-library-schemas.ts`): ClawHub marketplace/workshop. Polymind has rules/skills loader (pm-tools): expose `skills.status` (+`skills.library.list/read/save`) in phase B; the ClawHub install flow is OPT (could be repointed to the Polymind MCP marketplace later).

### B4.7 `commands.list` — **DEG** (slash-command menu in composer, `ui/src/lib/chat/slash-command-catalog.ts`)
Params `{sessionKey?,agentId?,projectId?,provider?,scope?:"text"|"native"|"both",includeArgs?}`; result `{commands:[CommandEntry]}` (max 500) with `CommandEntry {name, nativeName?, textAliases?[], description, category?:"session|options|status|management|media|tools", source:"native|skill|plugin", scope:"text|native|both", acceptsArgs, args?:[{name,description,type:"string|number|boolean",required?,choices?:[{value,label}],dynamic?}], skillDisplayName?, ...}` (`schema/commands.ts`). Unadvertised => slash menu just lists client-side built-ins (verify `slash-command-catalog.ts`; no crash seen). Polymind: expose `/new /reset /compact /model /plan /act /compare` etc. Phase B (cheap).

### B4.8 `projects.*` — **DEG** (project/folder picker on new-session page, `ui/src/lib/projects.ts`, `pages/projects`)
- `projects.list {includeObserved?}` -> `{projects:[{id,displayName,repositoryIdentity?,repoRoot?,originUrl?,source:"workspace"|"registered"|"cloned",agentId?}], defaultRepository?, githubHost?, recents?:[{kind:"project",projectId,displayName}|{kind:"folder",folder,displayName,execNode?}|{kind:"repository",url,displayName}], observedProjects?}`.
- `projects.register {path,name?}` / `projects.add {gitUrl,name?}` / `projects.rename {projectId,name}` -> `ProjectRecord`; `projects.remove {id,deleteCheckout?}` -> `{removed:bool}`; `projects.searchRemote {query}`; `projects.checkoutOptions {projectId,agentId}` -> `{current,worktree,refreshing?}`.
Source: `schema/projects.ts`. Polymind folder projects map 1:1 to `projects.register`/`list`; the new-session page then sends `projectId` and/or `cwd` in `sessions.create`. Without them the new-session page only offers the agent workspace as folder. Phase A recommended: `projects.list` + `projects.register` + `projects.remove` + `projects.rename` (all trivial). Folder picking itself (native dialog) is not part of this protocol — UI types a path or picks a recent; a Tauri-side dialog would be a UI patch.

### B4.9 `conversations.list` — **OPT** (cron delivery target picker): `{agentId,channel?,query?,limit?}` -> `{conversations:[{conversationRef,channel,accountId,kind:"direct|group|channel",target,threadId?,label?,firstSeenAt,lastSeenAt}]}` (`schema/agent.ts:133-154`). Needed only for cron->channel delivery (phase B with channels).

## B5. Session events (server -> UI) used by the sidebar/list

Names in `src/gateway/events.ts:GATEWAY_EVENTS`. Subscribe via `sessions.subscribe`. (Chat/agent/approval stream events are Part A's section.)

### `sessions.changed`
Primary list/row invalidation. Producer: `src/gateway/server-methods/session-change-event.ts` (debounced 100ms/500ms max). UI parser: `ui/src/lib/sessions/session-row-reconcile.ts:parseSessionChangedEvent` — it merges `event` flat fields with `event.session` row:
```json
{ "sessionKey": "agent:main:dashboard:<uuid>", "agentId": "main", "sessionId": "<uuid>",
  "reason": "create|patch|reset|new|delete|send|activity-summary|groups|compact|run-start|run-end|...",
  "session": { /* full SessionRow, absent on delete */ },
  "hasActiveRun": true, "activeRunIds": ["run_01"], "status": "running", "runId": "run_01",
  "compacted": false, "catalogChanged": true }
```
Rules: `sessionKey` (or `session.key`) REQ; `reason` string; include `session` (full row, incl. `updatedAt`) whenever the row exists so the sidebar patches in place without refetch; on `reason:"delete"` omit `session`. `reason:"groups"` triggers a groups reload; `reason:"activity-summary"` is a dedicated light-weight channel (skip). When `hasActiveRun:false` or terminal `status` is present the UI treats the run as ended for that row. Ancestors (`ancestorSessions`, `ancestorSessionRefs`) and `sessionFieldRefs` are optional compressions (skip).
Emit on: session create/patch/reset/delete/rename, run start (status running, hasActiveRun true), run end (status done/failed/interrupted + `updatedAt`, + title update with `titlePending:false`), archive/unarchive, unread change.
### `session.message`
Per-message ticks that also reconcile the row: `{sessionKey, agentId?, sessionId?, messageSeq, message?, session?(row), ...}` (Part A defines body). The UI calls `sessions.changed`-style reconciliation on it too (`lib/sessions/index.ts:583`), so for phase A emitting only `sessions.changed` at run start/end plus Part A's `chat`/`agent` events is sufficient.
### Other
`chat.metadata.changed` (invalidates `sessions.describe` caches; `{sessionKey?,agentId?}`), `agent.identity.changed {agentId}`, `users.prefs.changed {profileId,keys[]}` (`UsersPrefsChangedEventSchema`; invalidates prefs cache and, for key `ui.rail.shortcuts`?—`UI_RAIL_SHORTCUTS_PREFERENCE_KEY`—the session list), `skills.changed`, `plugins.changed`, `models.snapshot` (skip), `session.tool/session.operation/session.narration/session.observer/session.sharing/...` (OPT).

## B6. Users, preferences, themes, usage

### `users.self` — **REQ-ish** (`ui/src/app/gateway-store.self-profile.ts:84`; called once after hello when `operator.read`)
Params `{}`; result `{profile: UserProfile & {ssoEmail?}}`, `UserProfileSchema` (`schema/users.ts:62`) REQ fields: `id, displayName|null, avatarMime|null, mergedInto|null, createdAt, updatedAt, emails[], githubIdentity|null, hasAvatar`. Return a fixed local profile:
```json
{ "profile": { "id": "local", "displayName": "You", "avatarMime": null, "mergedInto": null,
  "createdAt": 1766000000000, "updatedAt": 1766000000000, "emails": [], "githubIdentity": null,
  "hasAvatar": false, "role": "owner", "effectiveRole": "owner", "roleSource": "default" } }
```
`selfUser` feeds presence/self identity, mention directory, personal pins and `users.prefs`. If the call errors the UI sets `selfUser=null` and silently hides person features (does not crash) but also loses server-side prefs. Also advertise `users.list` (`{githubAccountIds?}` -> `{profiles:[UserProfile],githubProfiles?}`; return `[self]`) for `lib/profile-directory.ts`.
### `users.prefs.get / set` — **DEG but recommended** (stores favorites, last-used model, new-session defaults, rail shortcuts, theme prefs)
- get params `{keys?: string[]}` (keys 1..256 chars) -> `{status:"ok",entries:{<key>:<any json>}}` or `{status:"no_durable_identity"}`. UI treats `no_durable_identity` as "use localStorage only" — a legit minimal answer, but then `users.prefs.set` conflicts are never exercised.
- set `{entries:{key:json|null}, expectedEntries?:{key:json}}` -> `{status:"ok"}` | `{status:"conflict"}` (when `expectedEntries` differ from stored; UI retries) | `{status:"no_durable_identity"}`. Store as a SQLite `kv(profile,key,value_json)` table; limit `USER_PREFS_ENTRY_LIMIT` entries (`schema/user-profile-constants.ts`); on overflow error `details:{code:"USER_PREFS_LIMIT_EXCEEDED",limit,currentCount}`. After set emit `users.prefs.changed {profileId,keys}`. Called from `app/user-prefs-request.ts`, `pages/new-session/draft-preference-state.ts`, `pages/chat/components/chat-model-favorites.ts`.
- `users.background.get` (appearance background image; OPT), `users.github.*`, `users.mentionable` (@mentions of humans; OPT — Polymind `@model` mentions are separate).
### `themes.list / get / set` — **OPT** (`ui/src/app/theme-catalog.ts`, `server-prefs-profile-runtime.ts`)
`themes.list {}` -> `ThemesListResult = {current:{id,mode,effectiveMode?,scope:"profile"|"gateway",overrides:{id?,mode?},requestedId?}, theme:ThemeDescriptor, definition?:ThemeDefinition, artwork?, themes:ThemeDescriptor[]}` where `ThemeDescriptor{id,name,description,source:"builtin"|"plugin"|"user",modes:["light","dark"],...}` (`schema/themes.ts`, `theme.ts`). Built-in themes are also bundled in the client (`BUILTIN_THEMES`); on error the catalog stores an error string and keeps built-ins (no crash). `themes.set {id?,mode?,appearance?{accent,fontUi,fontChat}}` persists the choice. Omit in phase A (theme saved in localStorage) — **this is the right hook to ship a Polymind theme: `themes.import {id,definition,apply}` or simply patch `BUILTIN_THEMES`/branding in `packages/gateway-protocol/src/theme-builtin-branding.ts` (brand name/mascot "claw" -> "none")**.
### `usage.status` — **OPT** (provider rate-limit/usage summary; `ui/src/lib/provider-usage-request.ts`): failure => `{ok:false}` (silent). Type `UsageSummary` in `src/infra/provider-usage.types.ts` (not fetched). Could surface free-pool quota/rate-limit cooldowns from `pm-router` stats; phase B.
### `status`, `health` — see Part 1 (handshake/keepalive). `health` result is `HealthSnapshot` (`schema/snapshot.ts`), `ok:true` minimal.

## B7. Minimal phase-A method set owned by this section (advertise exactly these)
`sessions.list, sessions.describe, sessions.create, sessions.patch, sessions.delete, sessions.reset, sessions.resolve, sessions.abort, sessions.subscribe, sessions.groups.list, sessions.groups.create, sessions.groups.rename, sessions.groups.delete, sessions.groups.put, agents.list, agent.identity.get, models.list, users.self, users.list, users.prefs.get, users.prefs.set, projects.list, projects.register, projects.remove, projects.rename`
(plus Part A's `chat.*`, `config.*`, `health`, `status`, approvals). Phase B adds: `sessions.search, sessions.usage, sessions.diff, sessions.files.*, sessions.compact, sessions.branches.*, sessions.fork, sessions.rewind, sessions.catalog.list/read/import, agents.create/update/delete, agents.files.list/get/set, tools.catalog, tools.effective, skills.status, skills.library.*, commands.list, models.probe, models.auth*, themes.*, usage.status, conversations.list`.
Events phase A: `sessions.changed` (+ `session.message`, `chat.metadata.changed`, `users.prefs.changed`, `agent.identity.changed` when relevant).

## B8. Polymind <-> OC mapping for this area (concept level; exact API names in Part 5)
| OC concept | Polymind source |
|---|---|
| session row | `Store::list_sessions` + engine run state (status/hasActiveRun) + router-selected model |
| `agents.list` agent | `AgentProfile`s (Polymind agents/handles) + one default agent "main" for plain chats |
| agent `workspace` / session `workspaceDir`,`projectId` | Polymind project (folder) |
| `permissionMode` | Plan/Act + auto-approve (`read-only`=Plan, `guarded`=Act prompt, `workspace`/`full`=auto-approve levels) |
| sub-agent children (`spawnedBy`,`childSessions`) | `spawn_agent` child sessions / sub-chats |
| `models.list` | `Router::list_models` (+ key presence -> `available`) |
| `sessions.diff`, `branches`, `rewind` | pm-tools shadow-git checkpoints (compare/restore) |
| `toolOverrides.mcpServers` / `tools.effective` | `McpManager` server enable state + tool list |
| `sessions.catalog.*` | CLI-bridge session import (claude/codex transcripts) |
| groups/`category` | Polymind project folders or tags |

## B9. Gotchas collected while reading
- `sessions.list` rows must keep **stable ordering** and `updatedAt` monotonic per run event, otherwise the sidebar "reconcile" logic (`session-reconciliation.ts`) treats events as stale (`snapshotAt`/`updatedAt` comparisons); always set `updatedAt` to now on every emitted change.
- `kind` is REQUIRED on rows; missing it makes rows be dropped as invalid by TypeBox validation in tests, and the sidebar groups rows by it (`includeUnknown`).
- The UI's `readSessionMethodAccess` also needs the specific method advertised even for *mutations triggered from menus*: e.g. rename needs `sessions.patch`, archive needs `sessions.patch`, delete needs `sessions.delete`. Advertise them or the menu entries disappear.
- Session-scoped scopes: `operator.sessions.read/write` are satisfied by `operator.write`/`operator.admin` (`operatorScopeSatisfied`). Grant `["operator.admin"]` only; never put exotic scopes in `hello.auth.scopes`.
- Unfetched type sources referenced by `ui/src` that need follow-up if a feature is built: `src/infra/provider-usage.types.ts` (usage.status), `src/gateway/server-methods/models-auth-status.types.ts` (models.auth.status), `ui/src/pages/usage/data-types.ts` (sessions.usage; already in the tree), `src/config/sessions/types.ts` (`SessionEntry`; `git sparse-checkout add src/config/sessions` was run but not read), `src/agents/skills-status*` (skills.status). 
- **Build blocker affecting all sections:** `ui/src` imports ~448 distinct modules from the repo's `src/` (617 files; e.g. `src/shared/*`, `src/gateway/control-ui-*`, `src/state/user-profiles`, `src/plugin-sdk/control-ui`, `src/canvas/wrap`, `src/chat/tool-content`, `src/agents/tool-display-call`, `src/cron/*`, `src/infra/*`, `src/config/*`). The UI cannot be built from `ui/` + `packages/` alone; the vendor checkout must include (at least) those `src/` subtrees (type-only imports are erased by esbuild/vite, but value imports are real). Needs a full-tree build or a vendored subset audit.

---

# Part C. Config, cron, channels, approvals RPC, plugins/MCP, model auth, misc ops

Source root: `_vendor/openclaw` (OC). Abbreviations: `GP` = `packages/gateway-protocol/src`, `SG` = `src/gateway`, `UI` = `ui/src`.
Sparse-checkout additions made while researching (read-only use): `src/gateway src/shared src/chat src/config src/cron`.

## C.0 Scale warning and the single most useful lever

* A multi-line-aware grep of `ui/src` finds about 350 distinct dotted method names called through `client.request(...)` (plus `health`, `status`, `wake`, `last-heartbeat`, `system-presence`). The "~140 methods" estimate is far too low. Full list: appendix C.A.
* The UI imports hundreds of modules from the OpenClaw repo outside `ui/` (`../../../src/shared/*`, `src/gateway/control-ui-*`, `src/config/*`, `src/plugin-sdk/*`, etc.). It cannot be built from a `ui/` + `packages/` sparse tree alone. The vendor step must keep the full monorepo source for the build, or those modules must be vendored selectively. Many are type-only imports, which Vite/esbuild erases; the runtime imports (`src/shared/listeners.js`, `deferred.js`, `operator-scope-compat.js`, `session-method-scopes-base.js`, `canvas/wrap.js`, `plugin-sdk/control-ui.js`, ...) are not.
* UI gating works by advertisement. `UI/lib/gateway-methods.ts`:
  * `isGatewayMethodAdvertised(host, m)` returns `hello.features.methods.includes(m)`, or `null` when `features.methods` is absent.
  * `canCallGatewayMethod(snapshot, m, requiredScope, {requireAdvertisement?})` returns true only if the client is connected, `m` is advertised (unless `requireAdvertisement:false`), and `roleScopesAllow(auth.role, requiredScope, hello.auth.scopes)` passes.
  * Rule for the Rust server: advertise in `hello-ok.features.methods` ONLY methods you implement. The UI then hides or disables the feature instead of calling it and failing. Grant `hello.auth.role="operator"`, `scopes=["operator.admin","operator.read","operator.write","operator.approvals","operator.questions","operator.pairing"]`. `operator.admin` satisfies every other scope (`src/shared/operator-scope-compat.ts: operatorScopeSatisfied`). `operator.cron`, `operator.talk`, `operator.sessions.*` are implied by admin or write.
* Unknown-method behaviour: the real server answers `{ok:false,error:{code:"INVALID_REQUEST",message:"unknown method: <m>"}}` (`SG/server-methods.ts:418`). The UI never crashes on it. Typical handling is `state.lastError = formatUiError(err)` (inline callout or toast). Panels use `canRead(method)` and render "denied/unavailable" panels (`UI/lib/agents/settings-access.ts`). Calls batched with `Promise.allSettled` (approvals refresh, `UI/app/exec-approval.ts:465`) ignore failures. A scope failure is `FORBIDDEN` + `details:{code:"MISSING_SCOPE",missingScope,requiredScopes}` (`GP/schema/error-codes.ts: missingScopeErrorShape`) and the UI treats it as "access denied" (`isGatewayAccessDeniedError`). Error codes the UI interprets: `INVALID_REQUEST`, `FORBIDDEN`, `UNAVAILABLE`, `NOT_PAIRED`, `APPROVAL_NOT_FOUND` (`GP/gateway-error-codes.ts`). `UNAVAILABLE` with `retryable:true` (+`retryAfterMs`) triggers read retries (`isRetryableGatewayReadError`).
* Navigation is static (not method-gated): `UI/app-navigation.ts` lists settings routes (`profile, appearance, notifications, device, connection, channels, communications, talk, devices, cloud-workers, agents, model-providers, search, plugin-settings, skill-settings, mcp, memory, automation, roles, security, secrets, approvals, infrastructure, labs, advanced, debug, logs, updates, about, custodian`). Pages degrade internally. To hide a whole route, the UI has no switch; the page just shows an empty/denied state.
* Bootstrap document (not WS): the UI reads `GET <basePath>/control-ui-config.json` (`SG/control-ui-bootstrap-contract.ts: CONTROL_UI_BOOTSTRAP_CONFIG_PATH`), type `ControlUiBootstrapConfig` (fields: `basePath, assistantName, assistantAvatar, assistantAgentId?, serverVersion?, configReadOnly?, configReadOnlyNotice?, terminalEnabled?, uploadsEnabled?, cliAgentsEnabled?, openclawIdEnabled?, chatBubblesEnabled?, preferences?{profileId,config,entries}, pluginControlUiModules?, ...`). The Rust server must serve it. `configReadOnly:true` makes the shell render a "Gateway configuration is read-only" banner (`UI/app/config.ts:128`, `app-shell-view.tsx:459`) but does not itself block writes; the server enforces via `details.code=OPENCLAW_CONFIG_READONLY` errors.

---------------------------------------------------------------------------

## C.1 Config RPC family

All schemas in `GP/schema/config.ts`; the `config.get` result is built in `SG/config-get-response.ts`; handlers in `SG/server-methods/config.ts`, `config-write-snapshot.ts`, `config-write-flow.ts`. Scopes: `config.schema` needs `operator.read`; `config.get/set/patch/apply/openFile/schema.lookup` are treated as `operator.admin` by the UI (`UI/lib/config/runtime-config-capability.ts:358`; `config.get` is called when `hasOperatorReadAccess`). Core: **CORE** (Settings pages, model/provider pages, agent pages, MCP page, channels config, cron defaults all read/write through these).

### C.1.1 `config.get`
* params `{}` (closed object). Result = `ConfigSnapshot` (`UI/api/types.ts:94`):
```json
{ "path":"C:/Users/x/.polymind/config.json5", "exists":true, "raw":"{...json5 text, secrets redacted...}",
  "parsed":{...}, "sourceConfig":{...}, "resolved":{...}, "runtimeConfig":{...}, "config":{...},
  "valid":true, "hash":"<opaque revision string>", "configRevisionHash":"<opaque>", "appliedConfigHash":"<opaque>|null",
  "issues":[{"path":"agents.entries.x.model","message":"..."}], "warnings":[], "legacyIssues":[],
  "includedPaths":["..."], "applyFailed":true, "writeError":{"code":"..","message":".."} }
```
* The UI renders the form from `config` (falls back through `resolveEditableSnapshotConfig`: `sourceConfig`/`resolved`/`config`) and the raw editor from `raw`. Minimum useful set: `path, exists, raw, config, sourceConfig, resolved, valid, hash, issues`. `raw` is the JSON5 file text; the UI submits `raw` back on `config.set`, so keep the on-disk representation round-trippable (JSON is a valid JSON5 subset; the UI parses with `json5`).
* `hash` is the optimistic-concurrency token. `SG/server-methods/config-write-snapshot.ts`: it is `projectRawHash(sha-of-raw-file)`. Opaque to the UI; any stable string that changes on every content change works (suggest sha256 hex of the file bytes).
* Redaction (`config` tier admin): every field flagged sensitive is replaced by the sentinel `"__OPENCLAW_REDACTED__"` (`src/config/redact-sentinel.ts`; also treated as redacted on write: `REDACTED`, `***`, `[redacted]`, `<redacted>` ...). Sensitive = schema fields registered `sensitive` (e.g. `mcp.servers.*.env.*`, `mcp.servers.*.headers.*`, `models.providers.*.apiKey`, channel tokens). On write the server MUST restore sentinel values from the stored config (`restoreRedactedValues(parsed, snapshot.config, uiHints)`) so a form round-trip does not wipe secrets. Read-tier (non-admin) callers get `raw:null`, `parsed:null` and a projected config (`projectPublicConfig`); the Polymind loopback single-user app can always serve the admin tier.

### C.1.2 `config.set`
* params `{ raw: string (JSON5 whole file), baseHash?: string }`. Result `{ ok:true, path, config:<redacted new config>, hash:<new hash> , ...}` (the UI only requires `isConfigWriteAck`: `config` object + non-empty `hash`; `UI/lib/config/config-draft-model.ts:225`).
* Replaces the whole config. `baseHash` is REQUIRED if the file exists: missing -> `INVALID_REQUEST "config base hash required; re-run config.get and retry"`; mismatch -> `INVALID_REQUEST "config changed since last load; re-run config.get and retry"`. The UI string-matches `"config changed since last load"` to enter the "conflict" state (`config-mutation-error.ts:34`), so keep that exact substring.
* Validation failure: `INVALID_REQUEST`, message `invalid config: ...`, `details:{ issues:[{path,message}] }` (UI shows "rejected" with field issues only when every issue has string `path`+`message` and no `details.publication/persistedConfig`).
* Dropping existing agent entries via `set` is rejected (`agents.delete` must be used).
* Partial/restart outcomes: `UNAVAILABLE` + `details.persistedConfig:{config,hash}` (+`details.application.status:"deferred"`) means "saved but not applied"; the UI adopts the persisted receipt. Not required for a first cut (return plain success).
* `config.set` writes without restarting; the UI marks "awaiting apply" (`markConfigAwaitingApply`) and shows an Apply button only if `config.apply` is callable.

### C.1.3 `config.apply`
* params `{ raw, baseHash?, sessionKey?, deliveryContext?{channel,to,accountId,threadId}, note?, restartDelayMs? }`; same as set plus "apply now" (real server restarts gateway). Result like `config.set`. For Polymind: implement as `set` + hot reload of the affected subsystems (router/MCP/gateway); no process restart needed. The UI sends `sessionKey` of the active chat so the server can post a "restarted" notice there (optional).

### C.1.4 `config.patch` (used for almost every single-field settings save: autosave, model defaults, MCP server editor, channel toggles)
* params `{ raw: string (JSON merge-patch document, JSON5), baseHash?, sessionKey?, note?, deliveryContext?, restartDelayMs?, replacePaths?: string[<=256], response?: "summary" }`.
* Semantics (`SG/server-methods/config.ts:603-800`): RFC 7396 merge patch (`null` deletes a key; objects merged recursively) with two extensions: arrays of objects that carry an `id` are merged BY ID (`mergeObjectArraysById:true`), and any array path listed in `replacePaths` (dotted path, e.g. `"agents.defaults.model.fallbacks"`, `"mcp.servers.foo.args"`) is replaced wholesale. Destructive array patches without `replacePaths` are rejected (`rejectDestructiveArrayPatchWithoutIntent`). Duplicate ids rejected (`assertNoDuplicateConfigPatchIds`).
* `baseHash` rules: if provided, must match (same errors as `set`). A hash-less patch is allowed only for a whitelisted "last-writer-wins" structure/paths (`hasHashlessPatchLwwStructure`, `isHashlessPatchLwwPath`); otherwise `INVALID_REQUEST "config base hash required for <paths>; re-run config.get and retry with baseHash"`. The UI always sends the `baseHash` it loaded (`config-gateway-operations.ts:669`), so a simple "always require hash" server is compatible.
* Invalid current snapshot -> `INVALID_REQUEST "<issues>; fix (openclaw doctor) before patching"`.
* Result: `{ ok:true, path, config:<redacted>, hash }`, or when nothing changed `{ ok:true, noop:true, changedPaths:[], path, config }` (the UI handles `noop:true` -> `{config, hash:baseHash}`; `UI/lib/config/config-draft-model.ts: ConfigPatchAck`). With `response:"summary"` omit `config`.
* Deleting an agent: a patch `agents.entries.<id>: null` is permitted only with `baseHash` (`allowedAgentRosterRemovals`).
* Side effects after write: broadcast event `config.changed` (below); invalidate `config.get`/`config.schema` caches.

### C.1.5 `config.schema` (settings pages are generated from this)
* params `{}`; result `ConfigSchemaResponse`:
```json
{ "schema": { "type":"object", "properties":{ "agents":{...}, "models":{...}, "mcp":{ "type":"object","properties":{ "servers":{"type":"object","additionalProperties":{ "type":"object","properties":{"command":{"type":"string"},"args":{"type":"array","items":{"type":"string"}},"env":{"type":"object","additionalProperties":{"type":["string","number","boolean"]}},"url":{"type":"string"},"transport":{"enum":["stdio","sse","streamable-http"]},"enabled":{"type":"boolean"},"headers":{...},"auth":{"const":"oauth"},"toolFilter":{...}} } } } } } },
  "uiHints": { "mcp.servers.*.env.*":{"label":"Value","sensitive":true}, "agents.defaults.model":{"label":"Default model","group":"Models","order":10,"advanced":false,"placeholder":"..","help":"..","docsUrl":"..","tags":["..."]} },
  "version":"<string>", "generatedAt":"2026-12-21T00:00:00Z" }
```
* `schema` = standard JSON Schema (draft-07-style; objects with `properties`, `additionalProperties` for maps, `items`, `enum`, `anyOf`/`oneOf`, `required`, `default`, `description`, `title`). `uiHints` keys are dotted schema paths where `*` is a wildcard segment; value `ConfigUiHint` = `{label?, help?, docsUrl?, tags?[], group?, groups?[{id,title,order?,properties[]}], order?, advanced?, sensitive?, placeholder?, multiline?, inheritedDefault?, presentation?:"phone-number", itemTemplate?}` (`GP/schema/config.ts`).
* The UI (`UI/lib/config-form-utils.ts`, `UI/pages/config/view-schema.tsx`) walks `schema.properties.<section>`; settings pages are fixed groupings of top-level sections (`UI/pages/config/config-sections.ts`):
  * communications: `messages, tts, transcripts`; appearance: `ui`; security: `security, approvals`; automation: `commands, hooks, bindings, cron`; mcp: `mcp`; memory: `memory`; talk: `talk`; infrastructure: `gateway, browser, nodeHost, discovery, acp`; updates: `update`; ai-agents: `agents, skills, tools, session`; advanced: every other section.
  * Top-level properties absent from the schema simply produce no section. The Rust backend can ship a SMALL hand-written schema (e.g. `agents, models, mcp, cron, channels, gateway, security`) and the UI renders only those. `sensitive:true` hints control masking/placeholder behaviour. The MCP page narrows the schema itself (`UI/pages/config/mcp-schema.ts`) and requires `properties.mcp.properties.servers.additionalProperties.properties` (per-server fields) to be present.
  * Plugin-owned config: `plugins.entries.<id>.config` schemas appear only if plugins are present; skip.
* `config.schema.lookup`: params `{path}` (regex `^[A-Za-z0-9_./\[\]\-*]+$`), result `{path, schema, reloadKind?:"restart"|"hot"|"none", hint?, hintPath?, children:[{key,path,type?,required,hasChildren,reloadKind?,hint?,hintPath?}]}`. Optional (used by the config-chat/agent tooling, `UI/lib/config/config-gateway-operations.ts:753`); safe to omit (do not advertise).
* `config.openFile` `{}` -> `{ok:boolean,path?,error?}` opens the file in the OS editor ("Open config file" button). SAFE-STUB: return `{ok:false,path,error:"unsupported"}` or implement via shell open.

### C.1.6 Event `config.changed`
Broadcast after every committed config change (`SG/server-reload-managed.ts:315`), scope read:
`{ "path":"...", "changedPaths":["agents.defaults.model.primary"], "hash":"<new hash>|null", "ts":1766275200000 }`.
Consumers: config page refresh, MCP app catalog (`mcp-app-catalog.ts`), cron inventory invalidation (`cron-inventory`), agent lists. Emit it from the Rust config writer. It is also used with a `dropIfSlow` flag (events may be dropped; the UI re-reads).

### C.1.7 Config data model the core pages assume (keys the UI reads/writes)
(OC config type root: `src/config/types.openclaw.ts`; zod schemas in `src/config/zod-schema*.ts`.)

| Page / feature | Config paths | Notes |
|---|---|---|
| Model defaults (`UI/pages/model-providers/data.ts:546`, `config-mutation.ts`, `lib/model-setting.ts`) | `agents.defaults.model` (string `"provider/model"` OR `{primary, fallbacks[]}`), `agents.defaults.utilityModel` (same shape), `agents.defaults.decisionModel` (string), `agents.defaults.subagents.model`, `agents.defaults.models` (map `"provider/model"` -> entry: alias/params/runtime), `agents.defaults.thinkingDefault` (string level), `agents.defaults.fastModeDefault` (`"auto"|"ultrafast"|boolean`) | Fallback arrays are patched with `replacePaths:["agents.defaults.model.fallbacks","agents.defaults.utilityModel.fallbacks"]`. Model refs are `provider/model` strings. |
| Custom providers (`models.providers`) | `models.providers.<providerId>` = `{baseUrl, apiKey?: SecretInput, api?: <MODEL_APIS e.g. "openai-completions">, auth?, headers?{k:SecretInput}, request?, models:[{id,name,reasoning:boolean,input:["text","image"],cost:{input,output,cacheRead,cacheWrite},contextWindow?,maxTokens,compat?,...}]}` (`src/config/types.models.ts`) | Provider-key management in the UI is via `models.authStatus`/`models.authSetApiKey` (auth profiles), not via `models.providers.*.apiKey` (see C.5). |
| Agents roster (`UI/lib/config/config-state-model.ts:252,313`) | `agents.entries.<agentId>` (map; legacy `agents.list` array still accepted by server, `readAgentRosterProperty`), `agents.ownership:"explicit"`, per-entry: `name, model, workspace, tools{...}, sandbox, memory.search, tts, skills, subagents, identity...`; default agent = flag/ordering (`config-state-model` `stageDefaultAgent`) | Create/delete go through `agents.create/agents.delete` RPCs, not patches. |
| MCP servers (`UI/lib/config/mcp-servers.ts`, `pages/config/mcp-server-editor.tsx`) | `mcp.servers.<name>` = `{enabled?, command?, args?[], env?{k:string|number|bool}, cwd?, url?, transport?:"stdio"|"sse"|"streamable-http", headers?{}, connectionTimeoutMs?, requestTimeoutMs?, supportsParallelToolCalls?, auth?:"oauth", oauth?{identity,authProfileId,scope,redirectUrl,clientMetadataUrl}, sslVerify?, clientCert?, clientKey?, toolFilter?{include[],exclude[]}, codex?{agents[],defaultToolsApprovalMode}}` (`src/config/zod-schema.mcp-server.ts`); also `mcp.apps.*` | Add/edit/delete = `config.patch` with `replacePaths` for arrays (`mcp-servers.ts:225`); live status comes from `tools.effective` (C.4) not config. `disabled` key is rejected; use `enabled`. |
| Channels (`UI/pages/channels/view.config.tsx:234`, `lib/channels`) | `channels.<channelId>` (telegram/discord/slack/whatsapp/signal/imessage/irc/googlechat/msteams ...), each with `enabled, accounts.<id>{...}, dmPolicy, allowFrom[], botToken/appToken (SecretInput)`; `bindings[]` (`{type:"route", agentId, match{channel,accountId,peer...}}`) | The channel setup panel edits `channels.<id>` via config.patch using the channel's schema subtree from `config.schema` (UI message `channels.config.schemaUnavailable` when missing). |
| Cron defaults | `cron.enabled, cron.maxConcurrentRuns, cron.retention...` (`src/config/types.cron.ts`) | Jobs themselves are NOT in config (SQLite in OC, `cron.*` RPC). |
| Security / approvals page | `security.*, approvals.*, tools.exec.*` (exec policy `ask/security/allowlist` via `exec.approvals.get/set` file, not config) | |
| Gateway | `gateway.port, gateway.bind, gateway.auth.{mode,token,password}, gateway.controlUi.*` | Snapshot fields `authMode,bindHost` mirror it. |
| Plugins/skills/tools/session/memory/talk/tts/messages/commands/hooks/browser/nodeHost/update/ui | top-level sections of same names | `ui.prefs.*` etc.; ignore unless advertised in schema. |

* Secrets in config use `SecretInput` = string literal OR SecretRef object (`src/config/types.secrets.ts`, e.g. `{source:"env"|"file"|"exec"|"store", provider?, id}`); the UI's secret-field editors (`UI/lib/config/config-secret-fields.ts`, `config-secret-field-patch.ts`) write plain strings or `{source,id}` refs. Simplest Polymind approach: store plain strings in the OS keychain and project the redaction sentinel in `config.get`.

### C.1.8 `secrets.store.*` (Settings > Secrets; `UI/lib/secrets-store/index.ts`; schemas `GP/schema/secrets.ts`; admin scope)
* `secrets.store.list {}` -> `{ entries:[ {name, scopeKind:"team", scopeId:"", createdAtMs, updatedAtMs, updatedBy?, kind:"secret", allowedHosts?:string[]} | {…, kind:"env", value:string} ], ownerId?:string }`. `name` must match `^[A-Z][A-Z0-9_]{0,127}$`. Secret entries never return values.
* `secrets.store.set {name, value<=64KiB, kind:"secret"|"env", allowedHosts?:string[<=128], expectedOwnerId?, inheritExistingKind?, valueSource?}` -> `{ok:true, reloaded:boolean, kind?, warningCount?}`.
* `secrets.store.delete {name, expectedOwnerId?}`; `secrets.store.allowedHosts {expectedOwnerId, name, allowedHosts[], expectedEntry?{createdAtMs,updatedAtMs,allowedHosts}}`; `secrets.store.import {expectedOwnerId, inheritExistingKind, entries[{name,value,kind}]}` (bulk). All return `SecretsStoreMutationResult`.
* Class: OPTIONAL-degrades. If not advertised, the Secrets settings page shows an error callout via `state.lastError`; nothing else depends on it except GitHub identity setup (`features/github-connections`). Map to keychain (`keyring`) if desired.

---------------------------------------------------------------------------

## C.2 Cron / automations (UI route `cron`, sidebar "Automations", agent-page cron panel, chat session automation inventory)

Schemas: `GP/schema/cron.ts`, `cron-shared.ts`, `cron-automation-result.ts`; result envelopes `src/cron/service/list-page-types.ts`, `src/cron/service/state.ts` (CronStatusSummary, CronRunResult), `src/cron/run-history.ts`. UI: `UI/pages/cron/*`, `UI/lib/cron/*`. Scope: read methods `operator.read`; mutations effectively `operator.cron` (implied by write/admin). Class: **CORE** for the "automations" feature; the rest of the app does not break without it (sidebar section + route + agent panel degrade; `canRead("cron.list") && canRead("cron.status")` controls the agent panel).

ids: every `id` param accepts `{id}` OR `{jobId}`.

### C.2.1 Job object (`CronJob`)
```json
{ "id":"job_abc", "name":"Daily digest", "description":"", "enabled":true, "deleteAfterRun":false,
  "agentId":"main", "sessionKey":"agent:main:main",
  "createdAtMs":1766270000000, "updatedAtMs":1766270000000, "configRevision":"<<=128 chars>",
  "schedule": {"kind":"cron","expr":"0 9 * * *","tz":"Europe/Istanbul","staggerMs":0},
  "sessionTarget":"isolated",
  "wakeMode":"next-heartbeat",
  "payload": {"kind":"agentTurn","message":"Summarise ...","model":"groq/llama-3.3-70b","fallbacks":[],"thinking":"low","timeoutSeconds":300,"toolsAllow":["web_fetch"],"lightContext":false},
  "delivery": {"mode":"announce","channel":"last","to":"123456","accountId":"default","bestEffort":true,"failureDestination":{"channel":"telegram","to":"1"}},
  "failureAlert": {"after":3,"channel":"last","cooldownMs":3600000,"mode":"announce"},
  "state": {"nextRunAtMs":1766307600000,"runningAtMs":null,"lastRunAtMs":1766221200000,"lastRunStatus":"ok","lastError":"","lastDurationMs":4200,"consecutiveErrors":0,"lastDelivered":true,"lastDeliveryStatus":"delivered"},
  "nextRunAtMs":1766307600000,"lastRunAtMs":1766221200000,"lastRunStatus":"ok" }
```
* `schedule` union (`kind`): `at {at:ISO string}`; `every {everyMs:int>=1, anchorMs?}`; `cron {expr, tz?, staggerMs?}`; `event {source:/^[a-z0-9][a-z0-9._-]*$/, options:{}}`; `on-exit {command,cwd?}`; `stream {command[], cwd?, mode?:"line"|"match", match?, batchMs?, maxBatchBytes?}`. The UI form creates `at/every/cron` (and `event` when MCP event sources exist). Polymind should support at/every/cron; `event/on-exit/stream` can be rejected (`INVALID_REQUEST`).
* `payload` union (`kind`): `systemEvent {text, toolsAllow?}` (inject text into the main session; "wakeMode"); `agentTurn {message, model?, fallbacks?, thinking?, timeoutSeconds?, allowUnsafeExternalContent?, lightContext?, skipIfScratchEmpty?, includeReasoning?, toolsAllow?, toolsAllowIsDefault?}`; `command {argv[], cwd?, env?, input?, timeoutSeconds?, noOutputTimeoutSeconds?, outputMaxBytes?, toolsAllow?}`; `script {script<=64KiB, timeoutSeconds?, toolBudget?, toolsAllow?}`. Map `agentTurn` to a Polymind engine run; `systemEvent` to injecting a user/system message; reject `command/script` unless exposing a shell runner.
* `sessionTarget`: `"main" | "isolated" | "current" | "session:<id>"`. `wakeMode` is deprecated (`"next-heartbeat"|"now"`, both accepted; required in add).
* `delivery` union by `mode`: `none | announce | webhook`. announce: `{channel:"last"|<channelId>, to?, accountId?, threadId?, bestEffort?, target?:"owner", directPolicy?:"allow"|"block", completionDestination?{mode:"webhook",to}, failureDestination?}`; webhook: `{to:<url>}`.
* Other optional: `pacing{min,max}`, `activeHours{start:"HH:MM",end:"HH:MM|24:00",timezone?}`, `idleOnly`, `trigger{script,once?}`, `ownerProfileId`, `canManage`, `declarationKey`, `displayName`, `reauthorizationRequired`, `scheduledToolPolicy`, `payloadSource`. Ignore for v1.
* `state` additional fields: `lastRunStatus:"ok"|"error"|"skipped"`, `lastErrorReason`, `scheduleErrorCount`, `autoDisabled{reason,atMs,consecutiveErrors}`, `consecutiveSkipped`, `lastDelivered/lastDeliveryStatus("delivered"|"not-delivered"|"unknown"|"not-requested")/lastDeliveryError`, `lastDiagnostics`, `lastMeaningfulResult`, `review`, `admissionDeferred`, `streamStatus...`. The UI tolerates absence of all of them except `state` itself being an object (required key; `{}` is fine).

### C.2.2 Methods
| method | params | result | notes |
|---|---|---|---|
| `cron.status` | `{}` | `{enabled:bool, triggersEnabled:bool, storePath, storage:"sqlite", sqlitePath, jobs:int, nextWakeAtMs:int\|null, reauthorizationRequired:int}` (`CronStatusSummary`) | UI uses `enabled, triggersEnabled, jobs, nextWakeAtMs`. |
| `cron.list` | `{sessionKey?, sessionAgentId?, includeDisabled?, limit<=200, offset, query?, enabled?:"all"\|"enabled"\|"disabled", scheduleKind?:"all"\|at\|every\|cron\|on-exit\|stream\|event, lastRunStatus?:"all"\|ok\|error\|skipped\|unknown, trigger?:"all"\|"conditional"\|"unconditional", sortBy?:"nextRunAtMs"\|"updatedAtMs"\|"name", sortDir?, agentId?, compact?:bool, includeDeliveryPreviews?}` | `{jobs:CronJob[], snapshotRevision:string, total, offset, limit, hasMore, nextOffset:int\|null}` (`CronListPageResult`) | `compact:true` returns `CronCompactJob` rows (subset: id,name,enabled,schedule,payload{kind},state{...},...). `snapshotRevision` any string that changes when inventory changes. |
| `cron.get` | `{id\|jobId}` | `CronJob` | `CRON_JOB_NOT_FOUND`: `INVALID_REQUEST` + `details:{code:"CRON_JOB_NOT_FOUND",jobId}`. |
| `cron.add` | CronAddParams: `{name, schedule, sessionTarget, wakeMode, payload, delivery?, failureAlert?:false\|{...}, agentId?, sessionKey?, description?, enabled?, deleteAfterRun?, pacing?, activeHours?, idleOnly?, trigger?, owner?, declarationKey?, displayName?, activationPending?}` | `CronJob` + optional `deliveryPreview{label,detail}`, `warning` (or declarative `{created,updated?,job,...}` when `declarationKey` set) | |
| `cron.update` | `{id\|jobId, patch:{name?,schedule?,payload?(partial per kind),delivery?(partial; null clears),failureAlert?,enabled?,...,state?}, expectedConfigRevision?}` | `CronJob` | `expectedConfigRevision` mismatch -> `INVALID_REQUEST` (UI shows conflict, `cron-page.conflict`). Setting `enabled:false/true` is the pause/resume toggle. |
| `cron.remove` | `{id\|jobId, expectedConfigRevision?}` | `{ok:true, removed:true}` (CronRemoveResult; UI only checks success) | |
| `cron.run` | `{id\|jobId, mode?:"due"\|"force"\|"if-enabled", expectedProcessInstanceId?, waitTimeoutMs?}` | `CronRunResult`: `{ok:true,ran:true}` \| `{ok:true,enqueued:true,runId}` \| `{ok:true,ran:false,reason:"disabled"\|"not-due"\|"already-running"\|"invalid-spec"\|"stopped"\|"ownerless"}` \| `{ok:false}` | "Run now" button uses `mode:"force"`. |
| `cron.runs` | `{agentId?, view?:"full"\|"summary", scope?:"job"\|"all", id?/jobId?, runId?, limit<=200, offset, statuses?[], status?, deliveryStatuses?[], deliveryStatus?, query?, sortDir?}` | `{entries:CronRunLogEntry[], total, offset, limit, hasMore, nextOffset}` (`projectCronRunHistoryPage`) | |
| `cron.scratch.get` / `cron.scratch.set` | `{id}` / `{id, content:string<=256KiB\|null, expectedRevision?}` | `{scratch:{content,revision,updatedAtMs}\|null, currentRevision, maxBytes}` / `{ok:true,...same}` or `{ok:false,reason:"revision-conflict",currentRevision}` | Per-job notes. OPTIONAL. |
| `cron.acknowledgeFailure`, `cron.listSuspended`, `cron.reauthorize`, `cron.history` | see schema | | OPTIONAL: multi-user ownership / suspension features; do not advertise. |
| `mcp.events.list` | (cron "event" source editor) | | OPTIONAL, do not advertise; hides the event-trigger editor. |

`CronRunLogEntry` (`GP/schema/cron.ts: CronRunLogEntrySchema`):
`{ts:int, jobId, action:"finished", status?:"ok"|"error"|"skipped", completionStatus?:"succeeded"|"failed"|"unknown", error?, errorReason?, summary?, diagnostics?{summary?,entries[{ts,source,severity,message,toolName?,exitCode?,truncated?}]}, delivered?, deliveryStatus?, deliveryError?, delivery?(trace), sessionId?, sessionKey?, runId?, runAtMs?, durationMs?, nextRunAtMs?, model?, provider?, usage?{input_tokens,output_tokens,total_tokens,cache_read_tokens,cache_write_tokens}, jobName?, result?}`.

### C.2.3 Events
* `cron` (scope read), live status feed; the UI parses strictly (`UI/lib/cron/inventory-connection.ts: readCronRuntimeEvent`): payload must contain `action:"started"|"finished"|"scheduled"`, `jobId`, `job:{id (==jobId), name, agentId?, enabled, updatedAtMs:number, state:{...}}`, optional `error`, `durationMs`, and for `finished` (+ delivery) `runAtMs, delivered, deliveryStatus, deliveryError, deliverySuppressionReason`. Emit `started` when a run begins (state.runningAtMs set), `finished` at end, `scheduled` when nextRunAtMs changes.
* `cron.inventory.changed` (no required payload): any job added/removed/edited; UI re-lists (50 ms debounce). Also invalidated by `config.changed` and by `sessions.changed` with `reason in [sharing, profile-identity, delete, reset, archive]`.

### C.2.4 Fit with Polymind
Gateway automations scheduler (`pm-gateway`) maps to `cron.*`; `agentTurn` -> `Engine::send` into an isolated child session; "announce" delivery -> channel send. Polymind automations are cron/heartbeat/webhooks: heartbeat = `every` schedule; webhook trigger has no UI schedule kind (closest: `event`, unsupported by default). Gap: webhook triggers need either a new route or reuse `schedule.kind:"event"` with `source:"webhook"` (the UI treats event sources as MCP event sources; verify before using).

---------------------------------------------------------------------------

## C.3 Channels, pairing, approvals, plugins, MCP apps

### C.3.1 `channels.status` (Settings > Channels; agent channels panel; notifications page)
* params `{probe?:bool, timeoutMs?:int, channel?:string}`. Result `ChannelsStatusResult` (`GP/schema/channels.ts:597`):
```json
{ "ts":1766275200000, "channelOrder":["telegram","discord"],
  "channelLabels":{"telegram":"Telegram","discord":"Discord"},
  "channelDetailLabels":{"telegram":"Telegram Bot"}, "channelSystemImages":{},
  "channelMeta":[{"id":"telegram","label":"Telegram","detailLabel":"Telegram Bot","systemImage":"paperplane"}],
  "channels":{"telegram":{"configured":true,"running":true,"probe":{"ok":true}}},
  "channelAccounts":{"telegram":[{"accountId":"default","name":"@bot","enabled":true,"configured":true,"linked":true,"running":true,"connected":true,"lastConnectedAt":1766270000000,"lastError":null,"lastInboundAt":null,"lastOutboundAt":null,"mode":"polling","dmPolicy":"pairing","allowFrom":[],"tokenSource":"config","busy":false,"activeRuns":0}]},
  "channelDefaultAccountId":{"telegram":"default"},
  "partial":false,"warnings":[],"statusIssues":[{"channel":"telegram","accountId":"default","kind":"auth","message":"Token invalid","fix":"Re-enter the token"}] }
```
* `channels` entries and `probe/audit/application` per-account are open (`Unknown`). Required keys: `ts, channelOrder, channelLabels, channels, channelAccounts, channelDefaultAccountId`. The UI also reads `health.channels` in the hello snapshot (HealthSnapshot `channels, channelOrder, channelLabels`) for the sidebar health.
* Other channel methods: `channels.start/stop/logout {channel, accountId?}` (`logout` used by the UI), `web.login.start/wait` (WhatsApp QR; `QrDataUrl data:image/png;base64,...`), `channels.pairing.list {channel?,accountId?}` -> `{accounts:[{channel,channelLabel,accountId,accountLabel?,notifySupported}], requests:[{requestId,channel,channelLabel,accountId,senderId,senderLabel,metadata?,createdAt(ISO),lastSeenAt,expiresAt,notifySupported}], commandOwnerConfigured:bool, limits:{pendingPerAccount,ttlMs}}`; `channels.pairing.approve {channel,accountId,requestId,notify?,bootstrapCommandOwner?,linkProfileId?}` -> `{requestId,senderId,notification:"not-requested"|"sent"|"unsupported"|"failed",commandOwnerBootstrap:"not-requested"|"configured"|"already-configured"|"unavailable",identityLink:"not-requested"|"linked"|"linked-elsewhere"|"unavailable"}`; `channels.pairing.dismiss {channel,accountId,requestId}` -> `{requestId,senderId}` (`GP/schema/channel-pairing.ts`).
* Behaviour when absent: `UI/lib/channels/index.ts:357` catches the error and sets `state.channelsError`; page shows the error banner; Polymind-wise: implement `channels.status` (Telegram/Discord/Slack accounts from `pm-gateway` channels) + config-driven setup through `config.patch` on `channels.<id>`; pairing is OPTIONAL (Polymind could skip DM pairing; return empty `{accounts:[],requests:[],commandOwnerConfigured:true,limits:{pendingPerAccount:0,ttlMs:0}}` or do not advertise).
* Class: OPTIONAL-degrades (CORE only if channels are in v1 scope).

### C.3.2 Approvals (request/response schemas only; event flow belongs to Part A)
`GP/schema/approvals.ts`, `exec-approvals.ts`; UI: `UI/app/exec-approval.ts`, `UI/pages/approvals/approvals-page.tsx`, `UI/pages/config/security.tsx`.
* `approval.resolve` {id (string, well-formed), kind:"exec"|"plugin"|"system-agent", decision:"allow-once"|"allow-always"|"deny", note?<=500, reviewer?{channel,accountId,senderId,conversationId?}, grantExpiresInDays?} -> `{applied:boolean, approval: <TerminalApprovalSnapshot>}`. THIS is what the in-chat/overlay Allow/Deny buttons call (`resolveApprovalRequest`, `exec-approval.ts:307`). **CORE** if you want tool-permission prompts.
* `approval.get {id, includeReviewEvidence?, includeParticipation?}` -> `{approval: ApprovalSnapshot, reviewEvidence?:string, canDecide?:bool}` (deep-link page `/approval/<id>`); `approval.history {cursor?,limit<=100,kind?}` -> `{items:TerminalApprovalSnapshot[], nextCursor?}` (Approvals settings history). OPTIONAL.
* Snapshot union by `status`: `pending {id,urlPath,createdAtMs,expiresAtMs,presentation,canDecide?,sourceSessionKey?,turnActor?{id,label}}`, `allowed{decision:"allow-once"|"allow-always",reason:"user",resolvedAtMs,source?,resolver?}`, `denied{decision:"deny",reason:"user"|"malformed-verdict"|"no-route"|"storage-corrupt"}`, `expired{reason:"timeout"}`, `cancelled{reason:"run-aborted"|"gateway-restart"}`. `presentation.kind` = `exec {commandText, commandPreview?, warningText?, host?, nodeId?, agentId?, scope?, allowedDecisions[] (must include "deny")}` | `plugin {title<=80, description<=512, detail?, severity:"info"|"warning"|"critical", pluginId?, toolName?, agentId?, scope?, allowedDecisions, externalResolution?}` | `system-agent {...,proposalHash(64 hex),allowedDecisions:["allow-once","deny"]}`.
* Pending lists used on (re)connect: `exec.approval.list {}`, `plugin.approval.list {}`, `openclaw.approval.list {}` each return a plain ARRAY (not an object) of legacy-shaped entries `{id, createdAtMs, expiresAtMs, canDecide?, request:{...}}` (parsed by `parseApprovalRequested`, `UI/app/exec-approval.ts:181`):
  * exec `request`: `{command (required non-blank), agentId?, sessionKey?, cwd?, envKeys?[], host?, nodeId?, security?, ask?, resolvedPath?, runId?, warningText?, allowedDecisions?[], scope?, acceptsNote?, turnActor?, commandSpans?, streamProposal?}`.
  * plugin `request`: `{title (required), description?, detail?, severity?, pluginId?, agentId?, sessionKey?, allowedDecisions?, scope?, hasReviewEvidence?, actions?}`; system-agent: `{title, description, command, proposalHash}`.
  * The three calls are run with `Promise.allSettled`; failures are ignored, so you may implement only `exec.approval.list` (or return `[]`). Live arrivals use events `exec.approval.requested` / `exec.approval.resolved` (payload `{id, createdAtMs, expiresAtMs, request:{...as above}}` / `{id}`; also `plugin.approval.*`, `openclaw.approval.*`). Scope `operator.approvals`.
* `exec.approvals.get {}` -> `{path, exists, hash, file:{version?, defaults?, agents?{}...}, resolvedDefaults?:{security,ask,askFallback,autoAllowSkills}}` (security page reads `resolvedDefaults` only; optional, `.catch(()=>undefined)`). `exec.approvals.set` OPTIONAL. `exec.approval.grants.list {limit<=500}` -> `{grants:[{grantId,mintedByApprovalId,agentId,cronJobId,cronJobName,command,cwd,createdAtMs,expiresAtMs,revokedAtMs,revokedBy,lastUsedAtMs,useCount}]}`; `...grants.revoke {grantId}` -> `{outcome:"revoked"|"already-revoked"|"not-found"}` (standing grants for cron jobs; OPTIONAL).
* Polymind mapping: `PermissionGate` request -> broadcast `exec.approval.requested` (with `request.command` = tool+args summary, `allowedDecisions:["allow-once","allow-always","deny"]`) and keep a pending map; `approval.resolve` -> resolve the gate; Plan/Act diff approvals map to `kind:"plugin"` (title/description/detail = diff) with `severity`. `approval.resolve` applied/approval snapshot must be returned.

### C.3.3 Plugins (`plugins.*`; routes `plugins`, `plugin-settings`, `skills`, `templates`)
Schemas: `GP/schema/plugins.ts` (790 lines), `skill-library-schemas.ts`, `templates.ts`. `plugins.list {}` (read) returns installed + catalog plugins with `enabled/status`; `plugins.setEnabled`, `plugins.install`, `plugins.uninstall`, `plugins.reload`, `plugins.inspect`, `plugins.catalog.*`, `plugins.controlUi.*` (custom plugin tabs/widgets/panels), `plugins.uiDescriptors`, `plugins.skills.read`, `plugins.credentials.inspect`. Events `plugins.changed`, `plugins.install.progress`, `plugins.controlUi.changed`. `hello-ok.controlUiTabs/controlUiWidgetKinds/controlUiLinkReaders/pluginSurfaceUrls` are optional plugin-supplied UI surfaces (omit).
* OC plugins are Node packages (channels, providers, tools, skills, UI tabs). Polymind has no equivalent runtime; do NOT advertise `plugins.install/uninstall/reload/controlUi.*`. The Plugins page then shows an empty/denied state (calls guarded by `canCallGatewayMethod(...,"plugins.list")`, `plugins.setEnabled`; pages hold `lastError`). Class: SAFE-STUB (return `{plugins:[]}`-style empty list; verify exact key in `GP/schema/plugins.ts` `PluginsListResultSchema` before stubbing) or do not advertise.
* `tools.catalog {agentId?, includePlugins?}` -> `{agentId, profiles:[{id:"minimal"|"coding"|"messaging"|"full",label}], groups:[{id,label,source:"core"|"plugin",pluginId?,tools:[{id,label,description,source,risk?:"low"|"medium"|"high",tags?,defaultProfiles[],parameters?}]}]}`; `tools.effective {agentId?, sessionKey}` -> `{agentId, profile, groups:[{id:"core"|"plugin"|"channel"|"mcp",label,source,tools:[{id,label,description,rawDescription,source,pluginId?,channelId?,mcpServer?,mcpToolName?,risk?,tags?,deniedBySession?:true}]}], notices?:[{id,severity:"info"|"warning",message,servers?[]}], toolAccess?}` (`GP/schema/tools-catalog.ts`). IMPORTANT: the MCP settings page derives per-server runtime status entirely from `tools.effective`: tools with `source:"mcp"`, `mcpServer`, `mcpToolName` = connected; a notice with id `mcp-server-diagnostic:<serverName>` = failing (message prefixed `MCP server "<name>": `); notices `mcp-not-yet-connected|mcp-not-yet-listed|mcp-stale-catalog` + `servers[]` = pending (`UI/lib/config/mcp-server-status.ts`). So `tools.effective` is the one method required to make the MCP page show live status; map from `McpManager` status + `ToolRegistry`. Tool settings in the agent page also use `tools.catalog`. Class: `tools.catalog`/`tools.effective` OPTIONAL-degrades (MCP rows show "unknown").

### C.3.4 MCP (`mcp.*`)
* Config-driven (C.1.7): servers live in `mcp.servers`. Methods:
  * `mcp.authLogin {serverName, callbackUrl?}` / `{sessionId, serverName,...}` -> `{status:"authorized"|"expired", serverName}` | `{status:"redirect", serverName, authorizationUrl, redirectUrl, usesPublicOrigin}` | wizard start result (`GP/schema/wizard.ts`); `mcp.authLogout {serverName}`; `mcp.authStatus` (`UI/pages/config/mcp-settings-auth.tsx`). OAuth for HTTP MCP servers. OPTIONAL (button hidden unless `canCallGatewayMethod(...,"mcp.authLogin","operator.admin")`).
  * `mcp.events.list` (cron event sources) OPTIONAL.
* MCP Apps (ext-apps; HTML UIs served by MCP servers, rendered in sandboxed iframes) = `mcp.app.*` (`src/shared/mcp-app-extensions.ts`, `SG/server-methods/mcp-app.ts`): `mcp.app.discover {sessionKey, agentId?}` -> `{servers:[{serverName,pluginId?,marketplace?,label,icons?[{src,mimeType?,sizes?,theme?}],entrypoints:[{toolName,title,resourceUri,icons?,entrypoint:{type:"global"|"thread"|"file"|"settings", quickAction?, extensions?, searchTerms?}}],settings?{readTool,updateTool},mentionTool?}], onboarding?:[{pluginId,title}]}`; `mcp.app.launch {sessionKey,agentId?,serverName,toolName,entrypointType,quickAction?,filePath?,deepLink?}` -> `{viewId?, toolResult?{isError?...}}`; `mcp.app.view` -> view payload (HTML resource + CSP + grant); `mcp.app.settings {sessionKey,agentId?,serverName,action:"read"|"update"|"tool",arguments?{set},toolName?}` -> `McpAppSettings {schema{type:"object",properties{<k>:{type:boolean|string|number|integer,title,description?,enum?...}},required?}, values{}, layout?[...]}`; `mcp.app.mention` -> `{resources:[{type:"resource_link",uri,name,title?,description?,mimeType?}]}`; plus bridge calls `mcp.app.callTool/listTools/listResources/listResourceTemplates/readResource/writeResource/subscribeResource/unsubscribeResource/openFile/modelContext/updateModelContext/removeModelContext/formResource/onboard`, events `mcp.app.hostContextChanged`, `mcp.app.resourceUpdated`. Needs an HTTP sandbox route (`SG/mcp-app-sandbox-http.ts`) for the iframe origin.
* Class for Polymind: OPTIONAL. Gating: composer menu and catalog use `isGatewayMethodAdvertised(.., "mcp.app.discover")`; if not advertised, no MCP-app UI. Later phase: support `discover/launch/view/callTool/readResource` to render MCP-UI servers; Polymind's MCP marketplace has no matching surface in OC UI (see C.6).

---------------------------------------------------------------------------

## C.4 Model auth / provider management methods (needed for Settings > Model providers)
(Part B owns `models.list`; the provider-management page also calls the following. Schemas: `GP/schema/models-auth.ts`, `src/gateway/server-methods/models-auth-status.types.ts`.)
* `models.authStatus {refresh?, refreshUsage?, agentId?}` (read) -> `ModelAuthStatusResult {ts, providers:[{provider, authProvider?, displayName, status: <AuthProviderHealthStatus e.g. "ok"|"expiring"|"expired"|"missing"|"static">, expiry?{at,remainingMs,label}, profiles:[{profileId,type:"api_key"|"oauth"|"token",status,reasonCode?,displayName?,email?,source?:"config"|"external"|"inherited"|"saved",lastUsedAt?,cooldownUntil?,...}], effectiveProfileOrder?[], profileOrder?[], apiKey?{source:"config"|"env",envVar?}, usage?{windows,summary,plan,billing,accountEmail}, ...}], providerCapabilities?:[{provider,apiKeySupported,quickApiKeySetup,quickApiKeyGroupLabel?,quickApiKeyLabel?,groupId?,featured?,loginOptions?[]}], personalAccounts?[], unavailable?{code,message}}`. Page: `UI/pages/model-providers`. Without it, the page shows no providers; `models.list` still drives the chat model picker.
* `models.authSetApiKey {provider, apiKey, profileId?, agentId?}` -> `{provider, profileId, warning?, billingRouteWarnings?[]}` (the "paste API key" action; **the** mapping for Polymind BYOK key pools: one `profileId` per key). `models.authLogout {provider, profileIds?[], credentialType?:"api_key", revoke?, agentId?}` -> `{provider, removedProfiles[], abortedRunIds[], warning?}`; `models.authOrderSet {provider, profileIds?\|null}` -> `{provider, profileIds, warning?}` (key rotation order); `models.authProfileRename {…}` -> `{profileId, displayName, warning?}`; `models.probe {provider, profileId?, timeoutMs?, agentId?}` -> `{provider, status:"ok"|"auth"|"rate_limit"|"billing"|"timeout"|"format"|"unknown"|"no_model"|"skipped", latencyMs?, error?, results:[{profileId?,label,status,latencyMs?,error?}]}` ("Test key"); `models.authLogin` / `openclaw.setup.*` / `wizard.*` (OAuth/device-code flows; see wizard below). Class: CORE for "settings usable": Phase A should implement `authStatus`, `authSetApiKey`, `authLogout`, `authOrderSet`, `probe`.
* Wizard (`GP/schema/wizard.ts`): `wizard.next {sessionId, answer?{stepId,value}}` -> `{done:bool, step?{id,type:"note"|"select"|"text"|"confirm"|"multiselect"|"progress"|"action",title?,message?,options?[{value,label,hint?}],initialValue?,placeholder?,sensitive?,executor?:"gateway"|"client",externalUrl?,deviceCode?{code,expiresInMinutes?,message?}}, status?:"running"|"done"|"cancelled"|"error", error?, channels?, accounts?, preparedModelRef?, modelActivation?{modelRef,modelName?,modelTarget?,gatewayRestartRequired?}}`; `wizard.status {sessionId}` -> `{status,error?}`; `wizard.cancel {sessionId, closeInput?}`. Wizards are started by `models.authLogin`, `openclaw.setup.*.start`, `mcp.authLogin`, `wizard.start` and drive first-run model setup (`UI/pages/model-setup`) and channel setup. Polymind can implement a tiny server-side wizard engine later (CLI login for `claude/codex/gemini` subscriptions fits the device-code step). Error `WIZARD_NOT_FOUND` = `INVALID_REQUEST` + `details.code="WIZARD_NOT_FOUND"`. OPTIONAL for Phase A.
* First-run: `openclaw.setup.detect/options/welcome/auto/activate/verify` and `hello.snapshot.sessionDefaults.modelConfigured/selectionRequired` decide whether the UI opens the model-setup page. Set `sessionDefaults.modelConfigured:true` in the hello snapshot when at least one model is usable to skip it.

---------------------------------------------------------------------------

## C.5 Misc / ops methods: purpose, screen, failure behaviour, class
Legend: CORE = needed for a usable first release; OPT = optional, UI degrades gracefully when unadvertised/erroring; STUB = return empty/ok or leave unadvertised, no loss. "Gated" = `canCallGatewayMethod` (needs advertisement + scope) hides/disables the control; "err" = error text in page callout/toast; none of these crash the UI.

| method(s) | purpose / screen | failure behaviour | class | suggested Polymind result |
|---|---|---|---|---|
| `health` (op.admin) | Gateway health snapshot (sidebar health, debug) | gated at `sidebar-gateway-health.ts`; absence hides health badge | OPT | `HealthSnapshot` object as in hello.snapshot.health (`{ok:true,ts,channels?,channelOrder?,agents?...}`) |
| `status` | Status summary used by status/debug (`StatusSummary`) | err | OPT | any object |
| `system.info` (read/admin) | version/build/host info in Settings > About and sidebar | gated (`UI/lib/system-info.ts:30`) | OPT | `{version, ...}` see `UI/lib/system-info.ts` for fields |
| `system-presence`, `presence.activity`, `last-heartbeat`, `heartbeat` event | presence list & last heartbeat in sidebar/Debug | cap `presence-on-demand`; err ignored | OPT | `[]` / `null` |
| `usage.status` | provider usage/quota windows (`UsageSummary`) in Model providers/ Usage; `provider-usage-request.ts` | err ignored | OPT | `{providers:[]}`; Polymind has no billing (AGENT_RULES, hard rule 1) -> STUB |
| `sessions.usage*`, `codex.accountUsage` | Usage page (tokens/cost per session; Part B/A) | gated `canCallGatewayMethod("sessions.usage")` | OPT | can feed from `pm-store` usage records |
| `logs.tail` | Logs page tail | err on page | OPT | return `{lines:[],cursor}` or unadvertise; (shape: `GP/schema/logs-chat.ts` LogsTail*) |
| `doctor.memory.status` | Memory settings/agent memory panel | panel "denied" (`settings-access.ts:29`) | STUB | unadvertise |
| `diagnostics.lanes`, `gateway.suspend.*`, `update.*` (status/run/hold/report/runs.*) | Updates page, restart/upgrade overlay | `update.status` gated; Updates page shows "check unavailable" | STUB for Polymind (desktop app updates via Tauri updater) | unadvertise; do not emit `update.available` |
| `device.pair.*`, `device.token.revoke/rotate`, `node.pair.*`, `node.list`, `devices` settings | pairing remote devices/nodes (phones) | Devices page empty/err | STUB (loopback desktop) | unadvertise or empty lists `{pending:[],paired:[]}` |
| `push.web.*` | web push subscriptions | gated `push.web.subscribe` | STUB | unadvertise |
| `talk.*`, `voicewake.*`, `tts.status/speak`, `transcripts.summarize` | voice/talk mode, TTS | Talk page err; mic buttons hidden if not advertised (`tts.speak` gated) | OPT (Phase C: map `pm-media` TTS/STT) | unadvertise |
| `terminal.*` | embedded terminal (route `terminal`) | route shows unavailable (bootstrap `terminalEnabled:false` hides it) | OPT | set `terminalEnabled:false` in control-ui-config |
| `worktrees.*`, `environments.*`, `projects.*`, `crabbox.*`, `storage.locations.probe` | git worktrees, project registry, remote environments | gated (`environments.list`, `projects.list/add`); empty states | `projects.list/add/register/remove/rename` OPT-but-valuable (maps to Polymind folder projects); worktrees/environments/crabbox STUB | `projects.list` -> `{projects:[...]}` (see `GP/schema/projects.ts`) |
| `browser.request`, `desktop.*`, `computer.*`, `portal.*`, `canvas.*`, `board.*` | browser/desktop control, portals (live app windows), canvas/boards | features hidden unless advertised (`portal.list` gated) | STUB | unadvertise |
| `templates.*`, `skills.*` (status/install/update/library/workshop), `plugins.catalog.*` | skill/template marketplace (ClawHub) | pages show error/empty | OPT: `skills.status` listing could surface Polymind rules/skills; others STUB | |
| `memory.search`, `memory.knowledgeImport.check`, `migrations.memory.*`, `wiki.get` | memory import/search | gated at memory pages | STUB | |
| `logbook.*` | screen-capture logbook feature | hidden | STUB | |
| `openclaw.chat`, `openclaw.chat.history`, `openclaw.changes.list`, `openclaw.setup.*`, `openclawId.*` | built-in "system agent"/custodian assistant, OpenClaw ID accounts | custodian route shows setup state; `openclawIdEnabled` bootstrap flag false hides ID | STUB (set `openclawIdEnabled:false`; custodian optional) | unadvertise |
| `users.*` (self, list, prefs.get/set, mentionable, background, authConnect.*, setRole...) | multi-user profiles/prefs | `users.prefs.get/set` carry UI prefs (pinned sessions, nav); `canCallGatewayMethod("users.prefs.set")` selects server-side vs local pin storage (`gateway-methods.ts: usesGatewayTimedSessionPins`) | OPT: implement `users.self` + `users.prefs.get/set` if you want server-persisted prefs, else unadvertise (UI falls back to local storage via bootstrap `preferences`) | |
| `session.*` (members, reactions, typing, visibility, discussion, suggestions), `sessions.github.*`, `controlUi.*` | multi-user chat sharing/GitHub PR features | controls hidden by gating | STUB | |
| `agent.identity.get`, `agent.wait`, `agents.files.*` | agent avatar/name; run wait; agent workspace files editor | Part B (agents); `agents.files.*` panel "denied" if absent | OPT | |
| `commands.list` | slash-command catalog for composer | composer degrades to no slash menu | OPT-valuable | list built-in commands |
| `themes.get/list/set` | server-stored themes | local theme fallback | STUB | |
| `artifacts.list/download`, `sessions.files.*`, `sessions.diff` | files/artifacts panel (checkpoints/diff fit here; Part B) | gated | OPT | |
| `tools.github.*`, `users.github.*` | GitHub PR integration | hidden | STUB | |
| `audit.run.inspect` | run audit viewer | gated read | STUB | |
| `settings.test`, `webSearch.status/test`, `web.login.*` | settings probes (search provider, WhatsApp QR) | err on button | OPT | |
| `question.*` events/methods (`question.requested`) | agent asks the user a structured question (scope `operator.questions`); this is the vehicle for "AskUserQuestion" | answer methods in `GP/schema/questions.ts` | OPT-valuable | later |

Event names the UI actually consumes beyond chat/agent (frequency from grep, `ui/src`): `sessions.changed`(31), `session.message`, `config.changed`, `presence`, `chat.metadata.changed`, `cron`, `agent`, `models.snapshot`, `users.prefs.changed`, `session.tool`, `plugins.changed`, `node.runnerInventory.changed`, `tick`, `session.operation`, `session.observer`, `plugins.controlUi.changed`, `node.pair.resolved`, `health`, `agent.identity.changed`, `session.typing`, `question.requested`, `portal.changed`, `terminal.data/exit`, `templates.add.progress`, `skills.changed`, `session.approval`, `plugin.approval.requested`, `mcp.app.*`, `gateway.suspension`, `shutdown`, `device.pair.*`, `board.*`. Scope table for broadcast events: `SG/server-broadcast-scopes.ts` (e.g. `health`, `shutdown`, `tick`, `gateway.suspension` need no scope; `config.changed` needs read; `exec.approval.*` needs approvals). With admin scope all are deliverable. Unknown events are ignored by the UI, so over-/under-emission is safe.

---------------------------------------------------------------------------

## C.6 Mapping to Polymind and fit gaps (sections C scope)

| OC method / area | Polymind backing | gap / note |
|---|---|---|
| `config.get/set/patch/apply/schema` | new `pm-config` doc store (JSON5/JSON file under app data) + generated JSON Schema; apply = reload `Router`, `McpManager`, gateway channels, automations | Polymind has no single config file today (SQLite `Store` + keychain + `catalog/*.json`). Add a config facade that projects to/from: providers (`ProviderConfig`, routing prefs), `McpServerConfig` list, `AgentProfile`s, default model targets, channels, automations. Redaction sentinel for keychain-held keys. |
| `models.providers`, model defaults | `Router::list_models`, `ModelAlias`/`RouteTarget::Auto`, routing prefs | OC model refs are `provider/model`; Polymind `@free`/Auto/fallbacks have no OC concept -> encode `agents.defaults.model.primary="polymind/auto"` (a virtual provider) and `fallbacks`. `RouteSort`, key pools, rate-limit cooldown, local runtimes (Ollama etc.) need NEW settings UI (see below). |
| `models.authStatus/authSetApiKey/authLogout/authOrderSet/probe` | `pm-router` key pools + keyring + provider test call | Best match for BYOK. Free-API-pool providers without keys: show as providers with `status:"missing"` + signup link; OC has `oauthAccountActions.manage.url` (link-out) and `providerCapabilities.loginOptions` to host signup links. CLI-subscription bridges (`claude/codex/gemini`) map to `loginOptions` / wizard device flow. |
| `mcp.servers` config + `tools.effective` | `McpManager` (stdio/http/sse) + status | OC schema lacks Polymind marketplace; add a NEW route/section "MCP Marketplace" (best fit: a new page under Settings > Agents next to `mcp`, or a "Browse" panel in the existing MCP settings page) calling a Polymind-only RPC (e.g. `polymind.mcp.catalog/install`) -> writes `mcp.servers.<name>` through `config.patch`. Polymind-as-MCP-server (gateway `/mcp`) is just an extra server entry; no UI needed. |
| `cron.*` | `pm-gateway` automations scheduler | `webhook` trigger and heartbeat kinds: heartbeat ≈ `every`; webhook has no schedule kind (use `event`) -> gap. `delivery.channel` ties to channels. |
| `channels.status`, pairing | `pm-gateway` channels (Telegram/Discord/Slack) | Pairing optional. Config via `channels.<id>`. |
| `approval.*`, `exec.approval.*` events | `PermissionGate`, `Plan/Act` | Diff approval payload: put unified diff in `plugin` presentation `detail` (<=16 KiB) with `hasReviewEvidence` + `approval.get includeReviewEvidence` returning full diff in `reviewEvidence` (the UI renders review evidence). Auto-approve policy -> `exec.approvals.get` `resolvedDefaults`. |
| `tools.catalog/effective`, `skills.status` | `ToolRegistry`, rules/skills loader | straightforward. |
| Media studio, compare, local models, checkpoints | `pm-media`, `ask_model/council`, router local detection, shadow-git | No OC UI surface; add NEW routes to the Solid app (router is `@openclaw/uirouter`; route table `UI/app-routes.ts`, nav `UI/app-navigation.ts`, `sidebar-entries.ts`): `media`, `compare`/`council`, `local-models` (could instead extend Settings > Model providers with a "Local runtimes" group). Checkpoints/diff best fit: existing session workspace panel (`sessions.diff`, `sessions.files.*`, `artifacts.list`) which already renders a changed-files diff; restore button needs a new action. Plan/Act: maps to `sessions.patch` session setting (mode) shown in composer; closest existing control is the thinking/fast-mode selector, otherwise a new composer control. |

---------------------------------------------------------------------------

## C.7 Phase proposal for the methods in this section

Phase A (settings usable, chat unaffected): `config.get`, `config.set`, `config.patch`, `config.schema` (+ event `config.changed`); `models.authStatus`, `models.authSetApiKey`, `models.authLogout`, `models.authOrderSet`, `models.probe`; `tools.effective` (MCP status) + `tools.catalog`; `approval.resolve` + `exec.approval.list` (+ events `exec.approval.requested/resolved`); `exec.approvals.get` (security page); `secrets.store.list/set/delete` optional; `channels.status` (if channels in v1); bootstrap doc `control-ui-config.json`.
Phase B: `cron.status/list/get/add/update/remove/run/runs` (+ events `cron`, `cron.inventory.changed`), `config.apply`, `config.schema.lookup`, `approval.get/history`, `exec.approval.grants.*`, `channels.pairing.*/logout/start/stop`, `mcp.authLogin/authLogout/authStatus`, `commands.list`, `projects.*`, `usage.status`, `logs.tail`, `system.info`, `health`, `wizard.*` + `models.authLogin`, `skills.status`, `question.*`.
Phase C: `mcp.app.*`, `talk.*/tts.*`, `plugins.*` (read-only), `templates.*`, `users.*`, `terminal.*`, `worktrees.*`, device/node pairing (only if remote access wanted).
Never advertise: `update.*`, `gateway.suspend.*`, `push.web.*`, `device.pair.*` (unless remote), `openclawId.*`, `logbook.*`, `browser.request`, `desktop.*`, `board.*`, `portal.*`, `crabbox.*`, `plugins.install/uninstall`.

---------------------------------------------------------------------------

## C.A Appendix: dotted method names called from `ui/src` (non-test), 349 names
Prefix counts: sessions 48, users 20, skills 20, talk 15, plugins 15, cron 12, templates 11, openclaw 11, session 10, mcp 10, device 10, chat 10, projects 8, models 7, config 7, worktrees 6, update 6, push 6, openclawId 6, logbook 6, environments 6, agents 6, channels 6, board 5, tools 4, terminal 4, secrets 4, node 4, exec 4, controlUi 4, wizard 3, themes 3, progressCard 3, portal 3, memory 3, desktop 3, approval 3. Non-dotted: `health, status, wake, last-heartbeat, system-presence, connect, agent, send, poll`.

## C.B Open items / not verified
* `plugins.list`, `usage.status`, `status`, `system.info`, `logs.tail`, `projects.list` result key names were not read; verify in `GP/schema/plugins.ts`, `GP/schema/logs-chat.ts`, `GP/schema/projects.ts`, `src/infra/provider-usage.types.ts`, `UI/lib/system-info.ts` before stubbing.
* `config.get` for `tier=read` (non-admin) and multi-profile redaction were not exercised; the loopback desktop always uses the admin tier.
* UI build dependency on `src/*` (448 distinct imported modules across 617 UI files) is the main feasibility risk; see C.0.

---

# Part 5. Mapping to Polymind

Polymind facts used (from `ARCHITECTURE.md`, `crates/pm-types/src/*.rs`, public APIs of `pm-engine`, `pm-router`, `pm-mcp`, `pm-gateway`,
`pm-media`, `pm-store`, `apps/desktop/src-tauri/src/commands/*.rs`):

* Events: `AgentEvent` (`pm-types/src/event.rs`) arrives through `EventSink`; text is **incremental** (`TextDelta{run_id,session_id,message_id,text}`).
* `Engine::send(SendArgs{session_id,text,attachments(paths),images[{mediaType,dataBase64}],target,mode}) -> run_id`, `cancel(run_id)`,
  `cancel_session(session_id)`, `active_runs()`, `create_session(CreateSessionArgs)`, `set_mode`, `fork`, `edit_and_resend`, `regenerate`,
  `restore_checkpoint`, `slash_commands(cwd)`, `skills(cwd)`.
* `Store` (`pm-types/src/store.rs`): projects, sessions, messages, agents, checkpoints, usage, kv (JSON). `SqliteStore` in `pm-store`.
* `Router` (`pm-router`): `list_models()`, `list_providers()->ProviderStatus{config,enabled,health,keys[KeyInfo],modelCount,...}`,
  `add_key/remove_key/set_key_priority/test_provider/set_provider_enabled/save_custom_provider`, presets, aliases, stats.
* `McpManager` (`pm-mcp`): `list()->McpServerStatus`, `save/delete/set_enabled/restart`, `catalog()`, `install_from_catalog`, `import_json`; also a `ToolRegistry`.
* `Gateway` (`pm-gateway`): `list_channels/save_channel/delete_channel/approve_pairing`, `list_automations/save_automation/delete_automation/run_automation_now`,
  and `start(cfg, extra: Option<axum::Router>)` which can mount extra axum routes. `MediaHub` (`pm-media`): `list_models/generate/list_jobs/cancel`.
* Session ids and message ids are `uuid simple` (32 hex, `pm_types::new_id`). Model refs are `provider/model` strings (`ModelRef`), same convention as OpenClaw.

**Where the adapter lives**: a new crate (suggested `pm-openclaw`, depends on `pm-types` + axum + tokio-tungstenite/axum ws), composed in
`apps/desktop/src-tauri` next to the other crates. It owns: the WS server, connection registry, per-run stream state, the
`AgentEvent -> OpenClaw event` translator, the key/id mapping, and the config facade. Use **its own listener** (random free port on
127.0.0.1) rather than the user-facing OpenAI-compatible gateway (`GatewayConfig`, default 4141, API keys, optional); the UI listener must be
always on while the app runs.

## 5.1 Identity and key mapping (decide once)

| OpenClaw | Polymind | Rule |
|---|---|---|
| `agentId` | `AgentProfile.handle` (lowercase `[a-z0-9_-]`) plus a synthetic default agent `main` for sessions without a profile | `agents.list` returns `main` + every `AgentProfile`. `defaultId:"main"`. `AgentProfile.id` stays internal. |
| session `key` | `SessionMeta.id` | `agent:<agentId>:dashboard:<uuid-with-dashes(session.id)>`; main aliases `main`/`agent:main:main` map to a pinned "Main" session (create lazily, stored in kv `oc/main-session/<agent>`). Convert 32-hex <-> dashed uuid losslessly (the UI extracts a trailing UUID for short URLs, Part B.1). |
| `sessionId` | `SessionMeta.id` + epoch | OpenClaw rotates `sessionId` on `sessions.reset`; Polymind has no such notion. Use `sessionId = <session.id>` and keep a kv counter `oc/epoch/<id>`; reset = delete messages (see gap G3) and bump epoch -> `sessionId = "<id>-<epoch>"`. |
| `runId` | `run_id` | `chat.send.idempotencyKey` **is** the runId the UI expects in every event. `Engine::send` generates its own id, so keep a map `idempotencyKey <-> engine run_id` and rewrite `runId` on all outgoing events (also dedupe replays: same key -> `{status:"in_flight"|"ok"}`). Sub-agent runs have their own run_id (use it verbatim). |
| message `__openclaw.id` / `seq` | `Message.id` / index in `Store::list_messages` (1-based, ascending) | stable across reloads. |
| model ref | `ModelRef` `provider/id` | same string. Extras: `polymind/auto` = `RouteTarget::Auto{tags}`; `preset/<slug>` = `RouteTarget::Preset`. `models.list` publishes these two kinds as pseudo-models. |
| `permissionMode` | `SessionMeta.mode` (Plan/Act) + `AutoApprove` | `read-only` = Plan; `guarded` = Act with prompts; `workspace` = Act + auto-approve project edits/reads; `full` = `yolo`. Every mode stores the chat's own rules, `read-only` and `guarded` too. `null` in `sessions.create` is the same as leaving it out; in `sessions.patch` it takes the chat's own rules off. See "Permission mode of a chat" in 7.2. |
| `projectId` / `workspaceDir` | `Project.id` / `Project.path` (+ `SessionMeta.cwd`) | |
| `spawnedBy` / `parentSessionKey` | `SessionMeta.parent_id` (SubChat / SubAgent kinds) | |
| `kind` (row) | `"direct"` for every Polymind kind (`Chat/SubChat/SubAgent/Compare/Team`); `"global"` only for key `global` | Compare/Team extras travel in `row.tags`/custom fields (UI ignores unknown row fields: rows are `additionalProperties:true`). |
| `status` | derived: any `active_runs()` entry for the session -> `running`; else last `RunFinished.stop_reason` (`EndTurn/ToolUse/MaxTokens/StopSequence`->`done`, `Cancelled`->`killed`, `Error`->`failed`) | |
| `label`/`displayName` | `SessionMeta.title` | `sessions.patch label` writes `title`. |
| `archived`, `pinned` | same fields | |
| `unread` | kv `oc/unread/<id>` | set on `RunFinished` when no client is focused on that session; clear on patch `unread:false`. |

## 5.2 AgentEvent -> OpenClaw event translation (the core of the adapter)

The adapter keeps `RunState{ run_id (oc), engine_run_id, session_key, agent_id, cumulative_text, chat_seq, agent_seq, tool_text_offsets,
 started_at, last_message, terminal_sent }` per active run (survives reconnects, queried by `chat.history.inFlightRun`).
All events broadcast to every authenticated connection (single user), carry `sessionKey` (+`agentId`). Coalesce `chat` deltas to ~30-60 ms.

| `AgentEvent` | OpenClaw frames emitted (details = part A) |
|---|---|
| `RunStarted{run_id,session_id,model,parent_run_id,agent,mode}` | `session.message` (user echo, if not already sent) -> `sessions.changed{reason:"run-start", session:{key,hasActiveRun:true,status:"running",activeRunIds:[R],updatedAt:now,model,modelProvider}}` -> `agent{stream:"lifecycle",data:{phase:"start"}}` -> optional `chat{state:"status",phase:"starting_model"}`. If `model` differs from session target add `agent{stream:"lifecycle",data:{phase:"model",provider,model}}`. |
| `TextDelta{message_id,text}` | append to `cumulative_text`; `chat{state:"delta",seq:n++,deltaText:text,message:{role:"assistant",content:[{type:"text",text:cumulative}],timestamp}}` (send BOTH `message` and `deltaText`). Text in a *new* `message_id` of the same run (after a tool round) continues the same cumulative message; start of a later assistant message after tools stays in the same run's cumulative buffer separated by `"\n\n"` only if needed. |
| `ThinkingDelta{text}` | `agent{stream:"thinking",data:{delta:text}}` (not in `chat` deltas: `chat-only-assistant-text`). |
| `ToolCallStarted{call_id,name,input,summary}` | `agent{stream:"tool",seq,data:{phase:"start",toolCallId:call_id,name,args:input,textLengthBeforeTool:len(cumulative_text)}}`. `summary` -> put in `data.args` only if input is empty; otherwise unused. |
| `ToolCallProgress{call_id,text}` | `agent{stream:"tool",data:{phase:"update",toolCallId,name,partialResult:{content:[{type:"text",text}]}}}` (text is a *line*; OpenClaw `partialResult` replaces: keep a per-call accumulated buffer and send the accumulated text). |
| `ToolCallFinished{call_id,output,is_error,metadata}` | `agent{stream:"tool",data:{phase:"result",toolCallId,name,isError:is_error,result:{content:[{type:"text",text:output}],details:metadata}}}`. |
| `PermissionRequested{request}` | `agent{stream:"lifecycle",data:{phase:"waiting-approval",approvalId:request.id}}` + `exec.approval.requested{id:request.id,createdAtMs,expiresAtMs:now+10min,canDecide:true,request:{command,sessionKey,agentId,runId,cwd,toolCallId,allowedDecisions:["allow-once","allow-always","deny"],warningText?}}`. Command text: `request.summary` (fallback `tool + JSON(input)`). `risk` -> `warningText` for `Dangerous`. If `request.diff` is present use `plugin.approval.requested{id,request:{title:summary,description:tool,detail:diff(<=16 KiB),severity,hasReviewEvidence:true}}` instead (Part C.3.2) so the diff is rendered. |
| `PermissionResolved{request_id,allowed}` | `exec.approval.resolved{id}` (or `plugin.approval.resolved`) + `agent{stream:"lifecycle",data:{phase:"approval-resolved",approvalId}}`. |
| `MessageCompleted{session_id,message}` | `session.message{sessionKey,messageId,messageSeq,runId,message:<converted, with __openclaw{id,seq,runId}>,session:<row>}`; one frame per converted OpenClaw message (a Polymind `Role::Tool` message with N `ToolResult` parts becomes N `toolResult` messages). Order rule (part A.2.4): assistant message BEFORE `chat final`. |
| `UsageUpdated{usage,model,cost_usd}` | `agent{stream:"usage",data:{outputTokens}}` (optional). Keep usage for the `final` message `usage:{input,output,cacheRead,cacheWrite,totalTokens}`. **Never emit cost** (no-billing rule); omit `usage.cost`/`estimatedCostUsd`. |
| `ModelFallback{from,to,reason}` | `agent{stream:"lifecycle",data:{phase:"fallback",...}}` + `agent{stream:"notice",data:{phase:"warning",message:"Switched <from> -> <to>: <reason>"}}`. |
| `SubAgentSpawned{child_session_id,child_run_id,agent,model,task}` | `sessions.changed{reason:"created",session:<child row with spawnedBy:parentKey,parentSessionKey,subagentRole:agent,status:"running",hasActiveRun:true>}` and a `session.message`-less start; the child run then streams as its own run under its own `sessionKey`. Parent tool card: `ask_model`/`spawn_agent` are ordinary tools (ToolCallStarted/Finished). |
| `CheckpointCreated{checkpoint}` | none in phase A; phase B: `sessions.changed{reason:"checkpoint"}` / a `polymind.checkpoint` event for the custom panel. |
| `ModeChanged{session_id,mode}` | `sessions.changed{reason:"patch",session:{key,permissionMode,...}}`. |
| `RunFinished{stop_reason,error,usage}` | `EndTurn/ToolUse/MaxTokens/StopSequence`: `agent{lifecycle end}` -> `session.message(assistant)` (if not yet sent) -> `chat{state:"final",message:<full>,usage,stopReason:"end_turn"|"max_tokens"}` -> `sessions.changed{reason:"run-end",session:{hasActiveRun:false,status:"done",updatedAt}}`. `Cancelled`: `agent{lifecycle end,data:{aborted:true}}` -> `chat{state:"aborted",message:<partial>?,stopReason:"aborted"}` + pending tools get `tool result isError:true "aborted"` -> `sessions.changed status:"killed"`. `Error`: `agent{lifecycle error,data:{message:error}}` -> `chat{state:"error",errorMessage:error,errorKind}` (map `ProviderError::RateLimited->rate_limit`, `ContextTooLong->context_length`, `Cancelled->refusal` no, else `unknown`) -> `sessions.changed status:"failed"`. Exactly one terminal chat event. |
| `SessionUpdated{session}` | `sessions.changed{reason:"patch",sessionKey,session:<row>}` (title updates: set `titlePending:false`). |
| `Status{topic,payload}` | `topic` `mcp*` -> `config.changed` (UI re-reads `tools.effective`) and `plugins.changed` no; `catalog`/provider topics -> `models` refresh (`chat.metadata.changed{agentId}`); `media*` -> custom event `polymind.media` (phase C); automation topics -> `cron` event. |
| `Notice{level,message}` | `agent{stream:"notice",data:{phase:"warning",message}}` (toast). Error level outside a run: the next `chat error`. |

Message conversion (`Message` -> OpenClaw transcript message, part A.4.2): `Role::User` -> `{role:"user",content:[text|image{type:"image",data,mimeType}...]}`;
`ContentPart::File{path,text}` -> a `text` block `"[file: <basename>]\n<text clipped>"` (OpenClaw has no file block in history); `Role::Assistant` ->
blocks `thinking{thinking}`, `text{text}`, `toolCall{id,name,arguments}` + `model`/`provider` from `Message.model`, `stopReason` (`toolUse` when it contains tool calls else `stop`),
`timestamp = created_at`; `Role::Tool` -> one `{role:"toolResult",toolCallId:call_id,toolName:name,content:[{type:"text",text:content}],isError:is_error}` per `ToolResult` part;
`Role::System` -> skip. Add `__openclaw:{id:message.id,seq:<1-based index>,runId?}`.

## 5.3 Method mapping (phase A first; REQ methods only)

| OpenClaw method | Polymind implementation | Notes / gaps |
|---|---|---|
| `connect`, `health`, `status`, `tick` | adapter | `health` = `{ok:true,ts,defaultAgentId,agents?,channels?}`; channels from `Gateway::list_channels()` |
| `sessions.list` | `Store::list_sessions(project_id?, include_archived)` + `Engine::active_runs()` + `Router::get_model` | filter params honoured: `agentId`, `archived`, `limit/offset`, `spawnedBy`(->`parent_id`), `excludeSubagents`(kind), `search`(title substring), `pinned`, `projectId`; sort `updatedAt desc` |
| `sessions.describe` | `Store::get_session` | `session:null` when missing |
| `sessions.create` | `Engine::create_session(CreateSessionArgs{project_id,title(label/displayName),kind:Chat,target,agent_profile_id,cwd})`; if `message` -> `Engine::send` and return `{runStarted:true,runId}` | model param `"provider/id"` -> `RouteTarget::Model`, `"polymind/auto"` -> `Auto`; `parentSessionKey/spawnDepth` -> `kind SubChat/SubAgent` |
| `sessions.patch` | `Store::get_session` + mutate + `upsert_session`; `permissionMode` -> `Engine::set_mode`; `model` -> `target` | `thinkingLevel`, `fastMode`, `toolOverrides` etc.: accept and ignore, or persist in kv and report in `resolved` (gap G6) |
| `sessions.delete` | `Store::delete_session` (cascades children) | |
| `sessions.reset` | gap G3 | |
| `sessions.resolve` | parse key / `shortId` (first 8 hex of the dashed uuid) -> `Store::get_session` | |
| `sessions.abort`, `chat.abort` | `Engine::cancel(run)` / `cancel_session` | result per part A.1.3/1.4 |
| `sessions.subscribe`, `sessions.messages.subscribe/unsubscribe` | adapter registry (no-op bookkeeping; broadcast everything) | must exist |
| `chat.send` | `Engine::send(SendArgs{...})` | `attachments[]` (base64) -> `images[]` for images, other mime -> write to temp file and pass as `attachments` path; `queueMode`: serialize runs per session in the adapter; `mentions` -> prepend `@handle` text (Polymind mentions are text-based) |
| `chat.history` | `Store::list_messages` -> convert -> window (`limit`, newest N) + `inFlightRun` from adapter | pagination via offset/index; `deltaCursor` never |
| `chat.metadata` | `Engine::slash_commands(cwd)` + `Router::list_models()` | optional, return `{revision}` quickly |
| `agents.list`, `agent.identity.get` | `Store::list_agents` (+ synthetic `main`) | `identity.emoji`<-`icon`, `name`<-`name`, `description`; `model.primary` <- `target` if `Model` |
| `models.list` | `Router::list_models()` + `Router::list_providers()` (key presence -> `available`) | Part B.4.3; add `polymind/auto` and presets |
| `users.self`, `users.list`, `users.prefs.get/set` | local constants + `Store::kv_*` (`oc/prefs/<key>`) | |
| `projects.list/register/remove/rename` | `Store::list_projects/upsert_project/delete_project` | `register {path}` = `desktop add_project` (canonicalize path) |
| `sessions.groups.*` | kv `oc/groups` | optional; or do not advertise (hides folders) |
| `config.get/set/patch/schema` (+`config.changed`) | config facade (5.4) | |
| `models.authStatus/authSetApiKey/authLogout/authOrderSet/probe` | `Router::list_providers`, `add_key(provider,label,key)`, `remove_key`, `set_key_priority`, `test_provider` | `profileId` = `KeyInfo.label`; order = priority; `probe.status`: `Ok->ok, AuthError->auth, RateLimited->rate_limit, NoKey->skipped, Down->timeout/unknown, NotInstalled->no_model` |
| `tools.effective`, `tools.catalog` | `ToolRegistry::list()` (built-ins group `core`, MCP tools group `mcp` with `mcpServer`,`mcpToolName`) + `McpManager::list()` statuses -> notices | MCP page live status derives only from this (Part C.3.3) |
| `approval.resolve`, `exec.approval.list` | pending map keyed by `PermissionRequest.id`; resolve -> `respond_permission(request_id, PermissionDecision)` | `allow-once->Allow`, `allow-always->AllowSession` (session-scoped; OpenClaw's "always" is persistent allowlist: document in the UI tooltip or hide via `allowedDecisions:["allow-once","deny"]` when persistent allow is not implemented), `deny->Deny{reason:note}` |
| `cron.*` | `Gateway::list_automations/save_automation/delete_automation/run_automation_now` | schedule mapping 5.5 |
| `channels.status`, `channels.pairing.*` | `Gateway::list_channels()` (`ChannelStatus.connected/error/pending_pairings`), `approve_pairing(channel_id, code)` | 5.5 |
| `commands.list` | `Engine::slash_commands(cwd)` | |
| `skills.status` | `Engine::skills(cwd)` | phase B |
| `sessions.search` | `Store::search_messages(query, limit)` -> `(SessionMeta, Message)` | phase B |
| `sessions.diff`, `sessions.rewind`, `sessions.fork`, `sessions.branches.*` | `Store::list_checkpoints`, `Checkpointer::diff/restore` (`Engine::restore_checkpoint`), `Engine::fork`, `edit_and_resend` | phase B |
| `usage.status`, `sessions.usage` | `Store::usage_summary(UsageQuery)` / `recent_usage` | tokens/latency only; no cost |
| `sessions.compact` | engine compaction (pm-engine has compaction; no public method listed) | gap G7 |

## 5.4 Config facade (OpenClaw has one JSON5 file; Polymind has SQLite + keychain + catalogs)

`config.get/set/patch/schema` are the way **every** settings page persists. Build a *virtual* config document and route writes:

| Config path (OpenClaw shape, Part C.1.7) | Polymind source / sink |
|---|---|
| `agents.defaults.model` `{primary,fallbacks[]}` | `EngineConfig.default_target` (`RouteTarget::Model{model,fallbacks}`; `Auto` <-> `"polymind/auto"`) in kv `app/settings` |
| `agents.entries.<handle>` / `agents.list` | `AgentProfile`s (`Store::upsert_agent`); also `agents.create/update/delete` RPCs |
| `models.providers.<id>` (`baseUrl`, `api`, `models[]`) | `Router::save_custom_provider(ProviderConfig)` / `delete_custom_provider`; built-in providers are read-only entries |
| provider API keys | **never in config**; keychain via `Router::add_key`; `config.get` shows `"__OPENCLAW_REDACTED__"` where a key exists |
| `mcp.servers.<name>` `{command,args,env,url,transport,headers,enabled,toolFilter}` | `McpServerConfig` (`McpManager::save/delete/set_enabled`); `transport` mapping `stdio->Stdio`, `streamable-http->StreamableHttp`, `sse->Sse`; `toolFilter` -> `auto_approve` is NOT equivalent (gap G8) |
| `channels.<kind>` / `channels.<kind>.accounts.<id>` | `ChannelConfig` (`Gateway::save_channel(cfg, secret)`); tokens via secret arg, redacted on read |
| `cron.*` defaults | none needed |
| `polymind.routing` (NEW top-level section), `polymind.autoApprove`, `polymind.checkpoints`, `polymind.globalInstructions`, `polymind.localRuntimes`, `polymind.gateway` | `RoutingPrefs`, `AutoApprove`, `checkpoints_enabled`, `global_instructions`, `GatewayConfig` -> rendered **for free** in Settings > Advanced because the UI renders every top-level schema section it does not know (Part C.1.5). Add `uiHints` with `group`, `label`, `help`, `docsUrl` for signup links. |

Rules: `hash` = hex SHA-256 of the canonical (sorted-key) JSON of the redacted-independent document; `config.set/patch` check `baseHash` and return
`INVALID_REQUEST "config changed since last load; re-run config.get and retry"` on mismatch (exact substring, part C.1.2); after a successful write emit
`config.changed{path,changedPaths,hash,ts}`; the patch engine = RFC 7396 + merge-arrays-of-objects-by-`id` + `replacePaths` (Part C.1.4); restore
`__OPENCLAW_REDACTED__` values from the stored secret before applying; validate against the schema you serve in `config.schema`.

## 5.5 Cron, channels, approvals specifics

**Automation -> CronJob** (`pm-types/src/gateway.rs` `Automation`):

| Polymind | OpenClaw | gap |
|---|---|---|
| `Schedule::Cron{expr}` | `schedule:{kind:"cron",expr,tz:<local tz>}` | |
| `Schedule::Every{minutes}` | `{kind:"every",everyMs:minutes*60000}` | |
| `Schedule::At{at_ms}` | `{kind:"at",at:<ISO-8601>}` | |
| `Schedule::Webhook` | none | G5: UI has no webhook trigger kind. Options: show as `{kind:"event",source:"webhook"}` (the editor then treats it as an MCP event source - unverified) or hide these automations from `cron.list` and manage them in a Polymind panel. |
| `prompt` | `payload:{kind:"agentTurn",message:prompt,model?:<target model>}`; `sessionTarget:"isolated"`, `wakeMode:"now"` | |
| `agent_profile_id` | `agentId` | |
| `cwd` | no cron field | G5 (kv side data; or run in project's session) |
| `Delivery::Session{session_id}` | `sessionTarget:"session:<key>"` or `"current"`; `delivery:{mode:"none"}` | |
| `Delivery::Channel{channel_id,to}` | `delivery:{mode:"announce",channel:<kind>,to,accountId}` | |
| `Delivery::Webhook{url}` | `delivery:{mode:"webhook",to:url}` | |
| `Delivery::Notification` | `delivery:{mode:"none"}` | G5 (OS notification not representable) |
| `active_hours "09:00-18:00"` | `activeHours:{start,end,timezone}` | |
| `allow_silent` | none | ignore |
| `last_run_at`, `next_run_at`, `last_result` | `state.lastRunAtMs`, `state.nextRunAtMs`, `state.lastRunStatus/lastError`, `lastMeaningfulResult` | `cron.runs` needs a run-history log (not in Polymind: store entries in kv `oc/cron-runs/<id>`) - G4 |

Events: emit `cron{action:"started"|"finished"|"scheduled",jobId,job:{id,name,enabled,updatedAtMs,state}}` and `cron.inventory.changed` from the scheduler hooks
(`Gateway::run_automation_now` result id = runId) (Part C.2.3).

**Channels**: `ChannelKind` Telegram/Discord/Slack/Webhook -> OpenClaw channel ids `telegram|discord|slack`; `Webhook` kind has no channel panel (hide). Several
Polymind channels of one kind become several `channelAccounts[<kind>]` entries (`accountId = ChannelConfig.id`, `name = ChannelConfig.name`,
`connected = ChannelStatus.connected`, `lastError = error`). `pending_pairings (sender, code)` -> `channels.pairing.list.requests[]` (`requestId = code`,
`senderId = sender`); approve -> `Gateway::approve_pairing(channel_id, code)`.

## 5.6 What the OpenClaw UI has that Polymind lacks (do not advertise, UI hides it)

| OpenClaw feature (methods) | Why it can be dropped |
|---|---|
| multi-user/sharing/invites/reactions/discussion (`session.*`, `users.*` beyond self, `sessions.visibility.set`) | single local user |
| device/node pairing, push, remote workers/placement (`device.*`, `node.*`, `sessions.move/dispatch`, `push.web.*`, `cloud-workers`) | loopback desktop |
| plugin runtime/ClawHub marketplace (`plugins.install`, `skills.install`, `templates.*`) | Polymind has MCP instead |
| boards/canvas/portals/desktop-control/browser-control/terminal/worktrees/environments | out of scope for v1 |
| talk/voicewake/TTS | later (`pm-media` speech/transcription could back `talk.*`, phase C) |
| exec approvals allowlist files (`exec.approvals.set`) | Polymind uses `AutoApprove` |
| memory/wiki/logbook, OpenClaw-ID, update/suspend | not applicable (Tauri updater) |

## 5.7 Polymind features with no OpenClaw UI surface: recommended placement

| Polymind feature | Best fit in the OpenClaw UI | UI source change? |
|---|---|---|
| **Provider + API-key management, free pool** | Settings > Model providers (`UI/pages/model-providers`) via `models.authStatus/authSetApiKey/authLogout/authOrderSet/probe`; free providers appear as rows with `status:"missing"` and `providerCapabilities.loginOptions`/`oauthAccountActions.manage.url` for the "get a free key" signup link | none |
| **Free badge / local badge / "Auto (free first)"** | `models.list` entries: `tags:["free"]`, `local:true`, pseudo-model `polymind/auto`; shown in the model picker as text/tags | none (cosmetic polish later) |
| **Routing prefs (sort, order, only/ignore, free_only, fallbacks), auto-approve matrix, checkpoints toggle, global instructions, gateway** | new top-level config section `polymind` (+ `agents.defaults.model.fallbacks`) rendered automatically by Settings > Advanced from `config.schema` + `uiHints` | none |
| **MCP servers (CRUD, status)** | existing Settings > MCP page (`config mcp.servers` + `tools.effective`) | none |
| **MCP marketplace (catalog, 1-click install, `import_json`)** | new tab/section in Settings > MCP ("Browse") calling Polymind-only RPCs (`polymind.mcp.catalog`, `polymind.mcp.install`, `polymind.mcp.import`) which write `mcp.servers.*`; alternatively reuse the Plugins page layout | **yes** (new Solid component + RPC) |
| **Plan/Act** | session `permissionMode` chip in the composer (`read-only` = Plan); keep Plan/Act wording through `uiHints`/i18n override | small (label/i18n) |
| **Checkpoints + diff approval + restore** | session workspace panel (`sessions.diff`, `sessions.files.*`) already renders changed files; diff approvals ride on `plugin.approval.requested.detail` / `approval.get includeReviewEvidence`; restore = `sessions.rewind` (message-level) | restore button/mapping may need a patch |
| **Compare / council / team (several models answer)** | session `kind` Compare/Team rows + `spawnedBy` children (sub-agent tree in sidebar); a "side by side" view is new | **yes** (new route `compare`, or reuse subagent panel) |
| **@mentions (`@claude ask @gpt`)** | composer already has `mentions` (human mentions) + `commands.list`; Polymind `@model` aliases are plain text parsed by the engine -> works unchanged; autocomplete would need `commands.list` entries or a UI patch | optional |
| **Media studio (image/video/speech/transcription, fan-out)** | no equivalent page | **yes** (new route `media` using `pm-media` via Polymind-only RPCs `polymind.media.*` + `polymind.media` events; generated files served from an HTTP route like assistant-media) |
| **Local models (Ollama/LM Studio/llama.cpp/vLLM/Jan, pull)** | `models.list` (`local:true`) for use; detection/pull UI: group under Settings > Model providers (extra "Local runtimes" card) | **yes** (small card) or `polymind.localRuntimes` config section for detection toggles only |
| **CLI bridges (claude/codex/gemini subscriptions)** | `models.authStatus.providerCapabilities[].loginOptions` + `wizard.*` device flow (phase B/C) | none if wizard implemented |
| **Usage/analytics (savings, TTFT, tok/s, errors)** | Usage page (`sessions.usage`) - tokens only; savings/latency charts are new | optional |

Rule of thumb: anything expressible as config schema (settings) needs **no** UI change; anything with its own page (media, compare, marketplace) needs a new
route in `UI/app-routes.ts` + `UI/app-navigation.ts` (router `@openclaw/uirouter`) and Polymind-namespaced RPCs (`polymind.*`) that you also advertise in
`features.methods`.

## 5.8 Gaps list (referenced above)

* G1 No "run adoption by idempotencyKey" in `Engine::send` -> adapter map (5.1).
* G2 Engine run events have no per-run sequence numbers or cumulative text -> adapter computes them.
* G3 No session reset/id rotation or "clear messages" in `Store` (only `truncate_after(message_id)` and `delete_session`): implement `reset` as delete + recreate with same id (children are lost) or add `Store::clear_messages` (contract change in `pm-types`, additive).
* G4 No automation run history (needed by `cron.runs`): persist entries in kv or add to `pm-gateway`.
* G5 Automation fields without OpenClaw equivalent: Webhook schedule, `cwd`, `Notification` delivery.
* G6 Per-session thinking level / fast mode / tool overrides do not exist in `SessionMeta`: accept & store in kv, or ignore.
* G7 Compaction has no public Engine method (needed by `sessions.compact`).
* G8 OpenClaw `toolFilter`/`toolOverrides` vs Polymind `auto_approve` and `AgentProfile.mcp_servers/tools`: partially mappable (agent-level MCP allowlist); per-session MCP toggles are not stored.
* G9 Queueing semantics (`queueMode steer/followup/collect/interrupt`): Polymind engine runs one send at a time per session (unverified); adapter must serialize.
* G10 History "older pages" by `messageId`: implement on top of `list_messages` index.
* G11 `Message.parts[File]` and per-message attachments are not first-class in OpenClaw history (flattened to text).

---

# Part 6. Phases, implementation order, risks

## 6.1 Phase A - "UI fully usable for chat + sessions + agents + models + settings"

**HTTP**: static UI + `control-ui-config.json` (1.1). **WS methods (advertise exactly these, ~55)**:

* shell: `health`, `status`
* chat: `chat.send`, `chat.history`, `chat.abort`, `chat.metadata`, `sessions.messages.subscribe`, `sessions.messages.unsubscribe`
* sessions: `sessions.list`, `sessions.describe`, `sessions.create`, `sessions.patch`, `sessions.delete`, `sessions.reset`, `sessions.resolve`, `sessions.abort`, `sessions.subscribe`, `sessions.groups.list`, `sessions.groups.create`, `sessions.groups.rename`, `sessions.groups.delete`, `sessions.groups.put`
* agents/models: `agents.list`, `agent.identity.get`, `models.list`, `models.authStatus`, `models.authSetApiKey`, `models.authLogout`, `models.authOrderSet`, `models.probe`
* users/projects: `users.self`, `users.list`, `users.prefs.get`, `users.prefs.set`, `projects.list`, `projects.register`, `projects.remove`, `projects.rename`
* config/tools: `config.get`, `config.set`, `config.patch`, `config.schema`, `tools.effective`, `tools.catalog`, `commands.list`
* approvals: `approval.resolve`, `exec.approval.list`, `plugin.approval.list`, `openclaw.approval.list` (the latter two may return `[]`)

**Events (emit)**: `connect.challenge`, `tick`, `chat`, `agent`, `session.message`, `sessions.changed`, `exec.approval.requested/resolved`,
`plugin.approval.requested/resolved` (diff approvals), `config.changed`, `chat.metadata.changed`, `agent.identity.changed`, `users.prefs.changed`, `shutdown`,
`health` (optional), `presence` (optional, may never fire).

**hello**: `capabilities:[]`, `controlUiBuildSource:"configured"`, `sessionDefaults` filled, `auth` = operator + all scopes (1.6).

Exit criteria: open app -> sidebar lists sessions; new session with model picker; send message with streamed markdown; tool cards; approval prompt
allow/deny; stop button; rename/pin/archive/delete; Settings pages for model providers (add key/test), MCP servers (add/enable, live status), Advanced (routing).

## 6.2 Phase B - the rest of the core experience

`cron.status/list/get/add/update/remove/run/runs` (+ events `cron`, `cron.inventory.changed`), `channels.status`, `channels.pairing.list/approve/dismiss`,
`config.apply`, `config.schema.lookup` (skip unless needed), `sessions.search`, `sessions.diff`, `sessions.rewind`/`sessions.fork`/`sessions.branches.*`,
`sessions.files.*` (project file tree/preview), `sessions.compact`, `sessions.usage`, `usage.status`, `skills.status`, `skills.library.*`, `agents.create/update/delete`,
`agents.files.list/get/set` (rules files), `approval.get/history`, `exec.approvals.get`, `secrets.store.*` (keychain), `mcp.authLogin/authLogout/authStatus`,
`wizard.*` + `models.authLogin` (CLI subscription login), `logs.tail`, `system.info`, `themes.*` (Polymind theme), `users.background.get`, `question.*`.
Polymind-only (namespaced): `polymind.mcp.catalog/install/import`, `polymind.media.*`, `polymind.compare.*`, `polymind.local.detect/pull`.

## 6.3 Phase C (only if wanted)

`mcp.app.*` (+ sandbox HTTP route), `talk.*`/`tts.*` (via `pm-media`), `plugins.*` read-only, `terminal.*`, `worktrees.*`, `users.*` multi-profile, device pairing for remote access.

## 6.4 Never advertise

`update.*`, `gateway.suspend.*`, `push.web.*`, `device.pair.*`, `node.*`, `openclawId.*`, `openclaw.setup.*`, `logbook.*`, `browser.request`, `desktop.*`, `board.*`,
`portal.*`, `crabbox.*`, `plugins.install/uninstall`, `chat.inject`, `agent.wait`, capability `session-approval-recipients-v1`, any `deltaCursor`/row-delta/model-snapshot encodings.

## 6.5 Suggested implementation order

1. HTTP static + bootstrap JSON; WS accept; `connect.challenge` -> `connect` -> `hello-ok` (empty methods); tick; `health`. UI reaches the empty shell.
2. `sessions.list/describe/create/patch/delete/resolve/subscribe`, `agents.list`, `users.*`, `models.list`, `config.get/schema` (read-only first). Sidebar + new-session page work.
3. `chat.send` + translator + `chat.history` + `sessions.messages.subscribe` + abort + approvals. Chat works end-to-end (golden tests: record the event sequences of part A.3.11 and replay them against the real UI bundle in a headless browser).
4. Config write path (`set/patch`), `models.auth*`, `tools.effective`, `projects.*`. Settings usable.
5. Phase B items by value: cron, channels, diff/checkpoints, search, usage.

## 6.6 Risks / unverified

1. **Build integration** (0, item 3): the UI needs the whole monorepo tree at build time; pin a tag; plan for upstream drift (the protocol version is 4 and "additive first", `GP/../CHANGELOG.md`). Keep branding/patches as a small patch queue.
2. **Hidden required fields**: results are read defensively but a few paths are strict (e.g. `sessions.list` needs `ts,path,count,defaults,sessions`; `chat.history` best with `sessionInfo`; `config.set` ack needs `config`+`hash`). Use the minimal examples in parts A-C, and run the UI against the adapter with the browser console open (UI logs schema/shape errors with `[gateway]` prefix).
3. **Validators**: the UI imports `@openclaw/gateway-protocol` validators in some paths (`validate*Result`); a malformed result can be rejected client-side with a console error and a missing feature rather than a crash.
4. **Event ordering** (part A.2.4/A.3): `session.message` identity, assistant message before `final`, monotonic `updatedAt` - the main sources of duplicated or missing bubbles.
5. `models.list` view modes, `sessions.usage` shape (`UI/pages/usage/data-types.ts`), `skills.status`, `usage.status`, `plugins.list`, `projects.list` result key names, `ChatAttachmentSchema` exact members: not verified, see "Open items".
6. License: OpenClaw is MIT; keep `LICENSE`/`THIRD_PARTY_NOTICES.md` with the bundled UI; trademarks/branding (name, mascot, "claw") should be replaced (`GP/theme-builtin-branding.ts`, `UI/assets`).

---

# Part 7. Polymind additions as built (methods and events)

Parts 1 to 6 are the plan written before the server existed. This part describes code that exists in `crates/pm-ui-server/src`.
It is not the full method list: that is `advertised_methods()` in `methods/mod.rs` (each area has its own `METHODS`), and the
events are `EVENTS` in the same file. Remote access (`polymind.remote.*`) is in [REMOTE_CONTRACTS.md](REMOTE_CONTRACTS.md), section 3.

## 7.1 Conventions

* A refusal carries a stable code in `error.details.code`. Match on the code, never on the message: most messages follow the
  language of the window, a few are English only.
* A change event says what to read again; it does not replace the read. Times (`ts`) are unix milliseconds.
* Phones receive only the events in `policy::DEVICE_EVENTS`. Of the events below that is `sessions.changed` and
  `polymind.council.event`.

## 7.2 Methods

| Method | Params | Result | Notes |
|---|---|---|---|
| `chat.send` | adds `retryMessageId`, `retryRemoves?` | `{runId, status}` | Answers a stored user message again in its place (see below the table). Without `retryMessageId` it is A.1.1. |
| `polymind.window.setLanguage` | `{locale}` | `{locale}` | Changes the language of this connection only (`connect.locale` names the first one). Requests after it and events use the new language. No usable `locale`: code `locale_required`. Answered in `conn.rs`, so it is not in `METHODS`, but `hello-ok` lists it. |
| `polymind.meetings.cancelSummary` | `{id}` | `{cancelled}` | `false` when no summary was being written. The waiting `polymind.meetings.summarize` call fails with `SUMMARY_CANCELLED`. A second `summarize` for the same meeting fails with `SUMMARY_RUNNING`. |
| `polymind.meetings.cancelTranscription` | `{id}` | `{meeting, cancelled}` | `cancelled` is `false` when no transcription was running or being prepared. One that is still being prepared (a large file is copied) stops too: the waiting `polymind.meetings.transcribe` call then fails with `TRANSCRIPTION_CANCELLED`. |
| `polymind.meetings.jobs` | `{limit?}` | `{jobs}` | The summary jobs, newest first, for a job list such as the one of Studio; `limit` is 1 to 100, default 60. See "Summary jobs" below the table. |
| `talk.session.create` | as before | adds `resumeToken`, `resumeWithinMs` | What a window needs to go on with its dictation after a lost connection (see "Dictation after a lost connection" below the table). |
| `talk.session.resume` | `{sessionId, resumeToken}` | `{ok, sessionId, transcriptionSessionId, receivedBytes}` | Moves the dictation to the connection that calls. `DICTATION_NOT_FOUND`: unknown or expired session, or a wrong token. |
| `polymind.workers.stop` | `{kind: "run"\|"council", id}` | `{kind, id, stopped}` | Stops a run without a window, or a council. A `run` that has ended, also one that ends while the call is handled, is refused with `BACKGROUND_RUN_ENDED`. For a `council` that has ended the call succeeds with `stopped: false`; an id the server does not know: `COUNCIL_UNKNOWN_RUN`. Other refusals: `BACKGROUND_RUN_KIND`, `BACKGROUND_RUN_ID_REQUIRED`. |
| `polymind.meetings.transcribe` | adds `existingAudio: true`, `audioId?` | as before | Transcribes audio the meeting already keeps: the newest, or the recording named by `audioId`. Only the lines of that audio are replaced. An added file still replaces the whole transcript. |
| `polymind.mcp.updatePreview` | `{name}` plus the edit: `command`, `args`, `env` (command server), `url`, `headers` (HTTP or SSE), or `params` (catalog server) | `{name, transport, commandLine, url, env, enabled, timeoutSecs, runsProgram, commandAvailable, changed, clearsAutoApprove, restarts}` | Saves nothing. Shows every value unmasked (see "Reviews of a tool server" below the table). A masked value sent back (as `edit` of `polymind.mcp.list` gives it) keeps the saved one, and the review shows that one in full. `MCP_VALUE_NEEDED`: a hidden value must be typed again. Other refusals: `server_no_command` (the command is empty), `server_bad_address`, `server_address_too_long`. `clearsAutoApprove`: what runs changes, and a tool of the server is approved now: by the server's own approvals, an "Always allow" of any chat, the global list, the list of a chat, or a saved role (also one nobody has). |
| `polymind.mcp.update` | the same, plus `confirmed: true` and `confirmedCommand` (the preview's `commandLine`) | `{server, changed, notices?}` | Needs an `updatePreview` of exactly these settings from the same window, else `MCP_REVIEW_STALE`. When what runs changes, the approvals of its tools are cleared, also those outside the server (see "Tool approvals" below the table). |
| `polymind.mcp.delete` | `{name}` | `{ok, notices?}` | The approvals of its tools go with it. |
| `polymind.mcp.installPreview` | `{catalogId, params?}` | `{name, transport, commandLine, url, env, enabled, timeoutSecs, requires, runsProgram, commandAvailable, license, homepage, replaces}` | Saves nothing. Values unmasked. |
| `polymind.mcp.install` | `{catalogId, params?, confirmed: true, confirmedCommand}` | `{server, notices?}` | Needs an `installPreview` of exactly these settings from the same window, else `MCP_REVIEW_STALE`. Replaces a server of the same name (`replaces` in the preview); its approvals go. |
| `polymind.mcp.importPreview` | `{json}` | `{servers, invalid}` | Saves nothing. `servers`: what can be imported, each with `env` (names and values, unmasked), `replaces`, `ignoredSettings` and `ignoredAutoApprove`. `invalid`: `{name, code, message}` of each server, or list of servers, that cannot be imported (codes below the table). When `servers` is empty and `invalid` is not, the call fails with the code of the first one. |
| `polymind.mcp.import` | `{json, names?, confirmed: true, confirmedCommands?}` | `{servers, errors, notices?}` | Needs an `importPreview` from the same window that showed exactly these servers. `confirmedCommands` holds the `commandLine` of every chosen server with `runsProgram: true`, in any order; it may be left out only when there is none. Else: `MCP_REVIEW_STALE`. Without `names` every server is chosen. A chosen server that cannot be imported refuses the whole call with its code. Replaces servers of the same name; their approvals go. Which list of `json` is read: see "Server lists" below the table. |
| `polymind.autoApprove.set` | `{scope: "global"}` or `{sessionKey}`, plus `patch` or `reset: true` | the rules | A call that names neither a chat nor a scope is refused with `scope_required`; it never means every chat. Other refusals: `nothing_to_change` (no `patch` and no `reset`), `bad_scope`, `bad_session_key` (blank, no text, or `sessionKey` and `key` differ), `unknown_field`, `wrong_type`, `YOLO_NOT_ACKNOWLEDGED` (`patch.yolo: true` needs `acknowledgeYolo: true`). `patch.mcpToolAllowlist` replaces the list of tools that never ask. A new name in it must be a tool that a saved server lists right now, else `MCP_UNKNOWN_TOOL` (see "Tool approvals"). |
| `polymind.skills.uninstall` | `{name, removeServers?}` | `{ok, name, mcpServersLeft, mcpServersRemoved, notices?}` | MCP servers imported from the plugin stay unless `removeServers` is true. The approvals of removed ones go. When those cannot be removed, the call still succeeds, the servers are in `mcpServersLeft`, and `notices` has `{code: "approvals_not_removed", servers, message}`. |
| `polymind.skills.mcpPreview` | `{plugin}` | `{plugin, servers}` | Saves nothing. Values unmasked. A server that cannot be imported is a row of `servers` with `problem` (a text in the window's language) and `problemCode` (codes below the table); one that can has `problem: null`. |
| `polymind.skills.mcpImport` | `{plugin, names, confirmed: true, confirmedCommands?, overwrite?}` | `{servers, errors, notices?}` | Needs an `mcpPreview` of the plugin from the same window. `confirmedCommands` as in `polymind.mcp.import`: required as soon as a chosen server runs a program. `commands_changed` (here not `MCP_REVIEW_STALE`) when it is not what would run, or when a chosen server is not the one the preview showed. A chosen server that cannot be used is in `errors` with its code; the others are imported. Auto-approvals in the plugin file are ignored. Without `overwrite: true` a server that exists stays as it is, with its approvals, and is in `errors` with the code `exists`. |
| `sessions.create`, `polymind.compare.start` | `projectId?`, `cwd?` (or `workspaceDir?`) | as before | The folder is `cwd`, or that of the project when no `cwd` is given. When it does not exist or is not a folder: `folder_not_found`, and no chat is made. A `cwd` that exists is enough, also when the project's folder is gone. Unknown `projectId`: `project_not_found`. |
| `projects.register` | `{path, name?}` | the project | A folder that is registered already gives the project that is there, not a second one (see "Two projects in one folder" below the table). |
| `polymind.providers.deleteCustom` | `{id}` | `{id, deleted, defaultsReset, routingCleaned, fallbacksCleaned, aliasesChanged, aliasesRemoved, presetsChanged, presetsWithoutModel, automationsUsing, channelsUsing, templatesUsing, agentsUsing, councilProjectsUsing, councilPinsUsing}` | Takes the provider out of the settings that name it. Every field after `deleted` is a list and always there; see "Deleting a custom provider" below the table. |
| `polymind.roles.save` | `{id?, name, description?, autoApprove?, tools?}` | `{role, reapplied}` | `reapplied`: how many chats got other rules. `autoApprove.yolo: true` is refused with `ROLE_NO_YOLO`: a role never turns YOLO on. Other refusals: `ROLE_NAME_TAKEN`, `ROLE_BAD_TOOLS`, `ROLE_BAD_DESCRIPTION`, `ROLE_BUILTIN`, `ROLE_NOT_FOUND`, `name_required`, `name_too_long`, `name_hidden_chars`, `unknown_field`, `wrong_type`, `MCP_UNKNOWN_TOOL`. |
| `polymind.roles.unassign` | `{kind: "agent"\|"project"\|"global", target?}` | `{kind, target, yoloStayedOff, yoloStayedOffChats, notice?}` | Taking a role away never turns YOLO on. `yoloStayedOff`: YOLO was on for every chat before the global role and is off now, or `yoloStayedOffChats` is not 0. `yoloStayedOffChats`: the number of chats that lost the role while YOLO is on for every chat; they keep asking. `notice`: a text for the user in the window's language, only when `yoloStayedOff` is true. |
| `polymind.roles.delete` | `{id}` | `{deleted, yoloStayedOff, yoloStayedOffChats, notice?}` | `deleted` is the id. The rest as in `unassign`. `projects.remove` of a registered project answers the same three fields: the project's role goes with it. |
| `polymind.routing.presets.delete` | `{slug}` | `{slug, deleted, defaultsReset, automationsUsing, channelsUsing, templatesUsing, agentsUsing}` | `defaultsReset` lists the settings that used the preset and were put back: `model` (now Auto), `planModel` (now the same as the default). The four `*Using` lists are always there: the names of those that still have this preset as their model. They are not changed; the user picks another model there. Unknown slug: `not_found`. |
| `polymind.secrets.remove` | `{provider, label}` | `{provider, label, removed}` | `label` is the saved label of the key that was removed. It can differ from the one sent: a label that looks the same but is spelled with other characters (composed or combining letters) finds the key too. `polymind.keys.remove` answers the same. |
| `approval.get` | `{id, includeReviewEvidence?}` | `{approval, canDecide?, reviewEvidence?}` | A waiting or an answered approval. `reviewEvidence` is the whole diff of a waiting edit, when asked for. |
| `approval.resolve` | as in A.3.10 | | A decision the approval does not offer is refused with `APPROVAL_DECISION_NOT_OFFERED`; nothing changes. |
| `device.pair.rename` | `{deviceId, label}` | `{deviceId, label}` | Names a connected screen. An empty string clears the label; more than 80 characters, line breaks or hidden characters: `DEVICE_LABEL_INVALID`. |

Retry in place (`chat.send` with `retryMessageId`):

* Only from the computer. A phone is refused with `REMOTE_METHOD_DENIED`, `details.reason` `param_retry`, whatever its scope: a
  retry removes messages for good. `retryMessageId: null` is the same as leaving it out. See
  [REMOTE_CONTRACTS.md](REMOTE_CONTRACTS.md), 4.2.
* `sessionKey` and `idempotencyKey` are still required. `agentId` works as before; `message`, `attachments` and the
  other options are ignored.
* Everything after the message is removed and the message is answered again. It keeps its id, text and attachments. Project
  files are not touched. Windows get `sessions.changed` with `reason: "rewind"` and load the chat again.
* The `runId` of the result and of the events is the `idempotencyKey` of the call.
* When messages follow, the first call is refused with `retry_removes_messages` and their number in `details.removes`. Ask the
  user, then repeat the call with `retryRemoves` set to that number. If the number changed in between, it is refused again.
* Other refusals: `retry_message_gone` (no such user message in the chat), `session_active` (a reply is running or a message is
  waiting).
* A message to chosen models or agents (`@`) and one of a Compare chat are answered in place too, by the same ones.
* A task given to a team (stored as `[Team: <mode>] <task>`) is answered by the same members in the same mode again. For one
  stored before the members were kept with the message, the chat's own model answers. The refusal `retry_removes_messages` then
  has `details.teamUnknown: true`, and the run sends a notice with the code `team_unknown`.
* `unknown_team_member`: a member of that team no longer exists. Nothing is removed, and `retry_removes_messages` is not asked
  first. The message names the member.

Stopping a run (`chat.abort`, `sessions.abort`):

* Only a run that was still going counts as stopped. When it had ended, also when its last events are still on their way,
  nothing was stopped: `chat.abort` answers `aborted: false, runIds: []`, `sessions.abort` answers
  `status: "no-active-run", abortedRunId: null`. Both have `ok: true`. The answer of the run is complete: read the history again
  and do not show it as stopped.
* `removedRunIds` (both methods) lists the waiting messages that were dropped before they ran: all of the chat with
  `discardPendingInput: true` (`chat.abort`) or `clearQueued: true` (`sessions.abort`), else only one that `runId` names. That
  one also counts as stopped; the others are only in `removedRunIds`.

A chat that is running. `hasActiveRun: true`, `activeRunIds` and `status: "running"` hold from the moment `chat.send` answers
`started`, in `sessionInfo` of `chat.history`, in session rows and in session events. `chat.history` then always has `inFlightRun`
too. For a moment after the start, before the first event of the run, it is `{runId, text: "", startedAt}` without
`textThroughEventSeq`, and `startedAt` is the time of the request. This also holds for the run of a sub-agent in its own chat.

Summary jobs (`polymind.meetings.jobs`):

* A job has the fields of a media job: `{id, meetingId, kind: "summary", prompt, model, status, progress: null, assets: [], error,
  errorCode, createdAt, finishedAt}`. `prompt` is the title of the meeting. No text of the meeting is in it.
* `status`: `running`, `succeeded`, `failed` or `cancelled`. `model`: the one the user picked, then the one that answered; `null`
  while the automatic choice has not answered. `error` and `errorCode` are set for a failed job only; match on the code.
  `SUMMARY_INTERRUPTED`: the app was closed while the summary was written.
* A summary that is refused before a model is asked (no transcript, a bad model id) is no job. About the newest 100 jobs are kept.
  The jobs of a meeting are deleted with it; there is no call to delete one.
* Read the list again on `polymind.meetings.event` with `kind: "summary"` (its `part` and `parts` are the progress). Cancel with
  `polymind.meetings.cancelSummary {id: meetingId}`.

Dictation after a lost connection:

* Only the connection that owns a dictation can send its audio or close it. `resumeToken` proves to a new connection that the
  dictation is its own. Keep it in memory only, and never log it.
* After the reconnect call `talk.session.resume`, send the audio again from `receivedBytes` on (one byte per sample, 8000 per
  second), then go on or close. The old connection has no access any more.
* `resumeWithinMs` (60000) counts from the last audio. It is no promise: when the places for dictations of all windows
  are taken, one without a connection is dropped at once.
* When the connection breaks after `talk.session.close` but before the text was sent, the session can still be resumed and closed
  again. This works only when the server had noticed the lost connection by the time it sent the text. Once the text was
  delivered, the session is gone.

Permission mode of a chat (`permissionMode` of `sessions.create` and `sessions.patch`):

* `permissionModeInherited` in session rows, session events and the answer of `sessions.patch` is `true` when the chat has no
  rules of its own. `permissionMode` is then only the mode that applies right now.
* Every mode stores rules on the chat itself. So a chat set to `guarded` or `read-only` still asks when YOLO is on for every
  chat. `read-only` stores the rules of `guarded`: they count after the chat leaves Plan mode.
* `null` in `sessions.create` is the same as leaving the field out. In `sessions.patch` it takes the chat's own rules off: the
  chat follows the global rules again and leaves Plan mode. A field that is left out changes nothing.
* A role never changes a chat whose mode the user chose, or whose rules the user set with `polymind.autoApprove.set`, also
  not when it is assigned, edited or taken away later. A chat whose rules the user took off (`null` here, or `reset`) follows
  the global rules; it gets a role only when one is newly assigned to its agent or project.
* A chat made from such a chat (a fork, a sub-chat, `/newtask`) stays on the global rules too. One with another agent, or in
  another folder or project, does not: it gets the role of that agent or place.
* Making a chat from another one waits while a role or a tool server is being changed, so it never starts with rules that are
  just being taken away. When its rules cannot be checked, the chat is not made and the call fails.
* Refusals: `bad_permission_mode` (blank, unknown or no text), `unknown_field` (the name spelled another way, such as
  `permission_mode`). `chat_exists_other_mode`: `sessions.create` with the `idempotencyKey` (or `key`) of a chat that exists
  with another mode; change the mode in the chat.

Chat titles. A chat made without a title is named after its first user message. A message that shows a sign of a secret, or
has no words, gives no title: the chat stays unnamed (stored as `New chat`) until a later message gives a safe one.
A comparison (`polymind.compare.start`) takes the given `title`; without one the same rule holds for its prompt.

Reviews of a tool server. A preview (`polymind.mcp.updatePreview`, `installPreview`, `importPreview` and
`polymind.skills.mcpPreview`) shows what the user confirms:

* Command line, address, variables and headers come back as they will be used, never masked: a mask could cover the part that
  runs. Show them only for the confirmation. `polymind.mcp.list` masks secrets. Hidden characters are written out
  (`\u{202E}`) and a backslash is doubled.
* `env` is a list of `{kind: "env"|"header", key, value, masked: false, variable?}`. `variable`: the program of an SSE server
  gets this header in the variable of that name.
* The server remembers the last preview per connection and per edited server, catalog entry, import or plugin. A preview that
  fails, and a new connection, leave nothing to confirm. The saving call must give the same settings, also whether the server
  is on and its timeout, and the saved server it replaces must be unchanged. Else it is refused with `MCP_REVIEW_STALE`
  (`commands_changed` for a plugin): preview again.
* `polymind.mcp.update` and `install` compare `confirmedCommand` with `commandLine` for every kind of server. For an HTTP
  server `commandLine` is the address.
* Codes of a server that cannot be imported (`invalid[].code`, `problemCode`, `errors[].code`): `server_name_empty`,
  `server_name_hidden`, `server_name_too_long`, `server_name_duplicate`, `server_not_object`, `server_no_command_or_url`,
  `server_bad_address`, `server_address_too_long`, `server_bad_timeout`, `MCP_VALUE_NEEDED` (a value is a mask or another
  placeholder), `server_list_ignored` (see "Server lists"), `server_name_similar`.
* `server_name_similar`: the tools of a new server would have the same names as those of another one (`my server` and
  `my_server`; every character outside `a-z`, `A-Z`, `0-9`, `_` and `-` becomes `_`). Of two such names in one
  import only the first can be taken. `polymind.mcp.installPreview`, `polymind.mcp.install`, `config.set` and `config.patch`
  refuse it with this code too.

Deleting a custom provider. The lists in the answer of `polymind.providers.deleteCustom`:

* Changed by the call: `defaultsReset` (`model` is now Auto, `planModel` is now the same as the default), `routingCleaned`
  (`only`, `ignore`, `order`: the provider was taken out; an empty `only` means every provider again), `fallbacksCleaned`
  (`model`, `planModel`: a fallback model was taken out), `aliasesChanged` (go on with their other models), `aliasesRemoved`
  (had no other model), `presetsChanged` (go on with their other models and lists).
* Not changed, for the user to edit: `presetsWithoutModel` (all models of the preset were on it), and `automationsUsing`,
  `channelsUsing`, `templatesUsing`, `agentsUsing` (names of those whose model or fallback was on it, or whose preset is in
  `presetsWithoutModel`).
* Also not changed: `councilProjectsUsing` (names of the projects with a council role on one of its models; the default roles are
  an entry of their own, worded in the window's language) and `councilPinsUsing` (names of the CLI agents of the council whose
  pinned model is written `<provider id>/<model>`).

Other refusal codes:

| Code | From | Meaning |
|---|---|---|
| `url_invalid`, `url_hidden_chars`, `url_has_password` | `polymind.providers.saveCustom` | The address is not `http(s)://` with a host, has characters nobody can see, or carries a login or key. `url_hidden_chars` also comes from the outgoing address of a channel and the webhook address of an automation. |
| `address_masked` | outgoing address of a channel, webhook address of an automation | The address still has a masked part: type all of it again. |
| `bad_number` | `polymind.routing.presets.save` | `temperature` is not 0 to 2, or `maxTokens` is not a whole number of at least 1. The message says which. |
| `bad_fallback` | saving a model with fallbacks | A fallback is not `provider/model`. |
| `invalid_config` | `config.set`, `config.patch`, saving routing settings | A setting is not valid. `details.issues` is a list of `{path, message}`. |
| `key_label_invalid` | saving a provider key | The label is too long, has hidden characters or is `env`. |
| `server_name_similar` | adding a tool server | Its tools would have the names of those of another server (see "Reviews of a tool server"). |
| `server_not_saved` | `config.set`, `config.patch` | Tool servers of the document could not be saved; the message names them. |
| `demo_no_start` | `polymind.mcp.setEnabled` (on), `polymind.mcp.restart`, `config.set`, `config.patch` | Demo mode starts no tool server. |
| `wrong_type` | channels, roles, `sessions.create`, `polymind.compare.start`, `polymind.autoApprove.set`, `users.prefs.set`, names of projects and of the profile | A field has a value of the wrong type. It is never read as "not given". |
| `unknown_field` | `polymind.roles.save`, `polymind.autoApprove.get` and `.set`; `sessions.create` and `.patch` for a misspelled `permissionMode` | The call has a field the server does not know. |
| `CHANNEL_ID_REQUIRED` | saving a channel | `id` is there but blank. Leave it out for a new channel. |
| `CRON_BAD_FIELD` | `cron.*` | A field has the wrong type or a value that is not known, such as a blank `mode` of `cron.run`. |
| `MODEL_NAME_TAKEN` | `polymind.local.tune` | A local model has this name already. |
| `folder_no_answer` | `chat.send`, `cron.run`, anything else that starts a run | The drive with the folder of the chat does not answer, so its rules could not be checked. Nothing was started. |
| `COUNCIL_PROJECT_TOO_BROAD` | `polymind.council.*` with a project folder | The folder holds everybody's files or every program (such as `/Users`). Choose one in it. |
| `not_from_catalog` | `polymind.mcp.update` with `params` | The server was not installed from the catalog. Edit its command or address. |
| `installed_copy` | installing a plugin from a folder | The folder is the installed copy of a plugin. Choose the one it came from. |
| `input_not_audio`, `bad_size`, `bad_duration` | `polymind.media.generate` | The input file is no audio or video, or the size or length is out of range. |

Tool approvals of a tool server. When a server is new, replaced, renamed or deleted, or its program, arguments, variables,
address or headers change, nothing the user allowed for the tools of that name counts any more:

* Besides the server's own approvals this takes the "Always allow" grants of every chat, and the names (`mcp__<server>__<tool>`)
  in the global list, in the list of every chat (archived ones too) and in the rules kept with the saved roles. It is done
  before the new program can start. A change of only `enabled` or `timeoutSecs` takes nothing.
* It is the same for `polymind.mcp.update`, `polymind.mcp.delete`, `polymind.mcp.import`, `polymind.mcp.install`,
  `polymind.skills.mcpImport`, `polymind.skills.uninstall` (with `removeServers`), `config.patch` and `config.set`.
* The answer then has `notices: [{code: "MCP_APPROVALS_CLEARED", servers, message}]`: `servers` are the names that lost
  something, `message` is in the window's language. Without a loss there is no `notices`. Approvals that were only in the
  entry of a server that is changed, replaced or deleted are reported too. `config.patch` and
  `config.set` also report approvals that the document gives and that were not saved, and can add the notices
  `MCP_SAVED_OFF` and `MCP_SETTINGS_IGNORED` (see "Settings documents").
* `approvals_not_removed`: a grant could not be removed, so the server was not changed. No approval was removed either. When
  only grants given during the change could not be removed, the message says so: the change is saved, the servers are off.
  `polymind.skills.uninstall` does not fail with it (see the table).
* `MCP_UNKNOWN_TOOL`: only a tool that a saved server lists right now can be approved. This holds for
  `polymind.mcp.setAutoApprove`, for `mcpToolAllowlist` in `polymind.autoApprove.set` (global or one chat) and for
  `polymind.autoApprove` in the config document. `polymind.roles.save` refuses a new name no saved server lists in the same
  way; a name already in the saved role may stay. A name that is in the list already may stay. A chat without rules of its own
  is compared with the global list. Nothing of the list is saved when it is refused.
* A new server whose tool names would be those of another one is refused (`server_name_similar`). For two such servers that were
  saved before, every tool has a name with a mark made of the real names, so an approval of the plain name counts for neither.
  Where one name goes on with `__` after the other (`a` and `a__b`), only a tool of the first that reaches into the names of the
  second has a mark. A change of one of such a pair can still take the approvals of the other outside its entry.

Changed tools of a tool server. `changedTools` of a server (`polymind.mcp.list` and the other answers with a server) names every
tool whose description or schema is not the one the server listed first or the user approved last:

* Such a tool asks every time, whatever approved it: the server's own approvals, an "Always allow", the list of a chat, a role or
  the global rules, or the switch that allows all MCP tools. It is listed also when nobody had approved it. "Always allow" is
  not stored for it, and a run without a window (automation, channel) may not use it. Only YOLO lets it run.
* It ends with `polymind.mcp.approveChanged`, when the tool is added to the server's own approvals anew, or when the tool is again
  what it was. The old approvals were kept and count again. Taking the tool off the server's own approvals does not end it.
* The server remembers 5000 tools of each tool server. A further one is in `changedTools` until it is approved.

Settings documents (`config.set`, `config.patch`). Everything that can refuse the document is checked, and the approvals of
changed servers are removed, before the first setting is saved: a refused document saves nothing. Only a failure of the
database or of saving a server after that (`server_not_saved`) can leave a part of it saved.

* `notices` can have `{code: "MCP_SETTINGS_IGNORED", servers, message}`, also next to `noop: true`: the document gives settings that do
  not fit how the server is reached, and they were not saved. These are `command`, `args` and `env` for a server with an address,
  `url` and `headers` for one that runs a program. `message` names the servers and the settings, in the window's language.

Server lists (`json` of `polymind.mcp.importPreview` and `polymind.mcp.import`, and the `.mcp.json` of a plugin):

* Read is the first of these that has something in it: `mcpServers`, `servers`, `mcp_servers`, `mcp.servers`,
  `mcp.mcpServers`, `mcp`. An empty one, or one that is not an object, is passed over. `mcp.servers` with a `command` or an
  address of its own is a server with that name, not a list.
* Without any of these keys the whole JSON is the list. In a plugin's file `mcp` alone does not count as a list: there the
  whole file is the list, and `mcp` is the name of a server.
* Another filled list is not read. The preview names it with the code `server_list_ignored`: in `invalid` of
  `polymind.mcp.importPreview`, as a row with `problemCode` in `servers` of `polymind.skills.mcpPreview`.

Two projects in one folder. This happens when a registered folder is replaced by a link to the folder of another project:

* A chat gets the role of the closest project around its folder that has one. When several projects with a role are the same
  folder, the chat may do without asking only what all their roles allow. So it can ask more than with any one of them. Which was
  registered or opened first does not matter, and projects without a role do not count. The role of the chat's agent still
  comes before that of a project.
* `projects.register` answers with the project registered at just the given path; else with the one at the real path (links
  followed); else with the one registered first of those that lead to the same folder. A given `name` renames it.

The chat that `/newtask` makes keeps the agent of the chat it comes from, with its tools and its role, as it keeps the
project, the folder and the model.

`device.pair.list`, `device.pair.remove` and `device.pair.rename` are advertised for the Devices page (connected screens). This
replaces 6.4 for these three; pairing phones is `polymind.remote.pairing.*`.

## 7.3 Events

| Event | Payload | Sent when |
|---|---|---|
| `device.pair.changed` | `{deviceId, reason: "renamed", ts}` | The label of a connected screen changed. |
| `sessions.changed` | `{reason: "projects", ts}` or `{reason: "profile-identity", ts}` | A project, or the profile's name, changed. These carry no session: read the project list or the profile again. |
| `polymind.automation.notice` | `{jobId, name, status: "ok"\|"error", text, ts}` | A run of an automation with app notification delivery ended. `ok`: `text` is the answer. `error`: `text` is why the run failed. Not sent for a stopped run, an empty answer or a silent one (`NO_REPLY`, when the automation allows it). It belongs to no chat. |
| `polymind.memory.changed` | `{reason: "add"\|"update"\|"forget"\|"clear"\|"import"\|"setDisabled"\|"setScopeEnabled", ts}` | A `polymind.memory.*` call of that name changed the memories: read them again. Not sent when nothing changed (the memory was already gone, the list was empty, no line was imported). |
| `polymind.meetings.event` | `{kind: "changed", meetingId, reason, updatedAt, ts}` | A meeting was created, edited, deleted, transcribed or summarized. |
| | `{kind: "summary", meetingId, state, part, parts, ts}` | Progress of a summary (`state: "running"`, model call `part` of `parts`) or its end (`done`, `cancelled`, `failed`). |
| | `{kind: "settings", ts}` | The recording settings changed. |
| `talk.event` | `{type: "settings", ts}` | The Talk settings changed. |
| `polymind.update.progress` | `{reason}`, without `phase` | A check, a skip, a snooze, the automatic-check switch or closing the "updated" notice: read `polymind.update.status` again. With `phase` it is the progress of an install. |
| `polymind.council.event` | `{kind: "agentsChanged", agentId, ts}` or `{kind: "rolesChanged", projectPath, ts}`, without `runId` | A pinned model or the roles of a project changed. |
| `polymind.knowledge.ingest` | `{collection, name, state: "changed", reason, ts}` | A collection was created or deleted, or a document removed. Other `state` values are the progress of indexing. |
| `polymind.grants.changed` | `{reason: "grant"\|"revoke"\|"session-delete"\|"session-reset"\|"mcp-server", ts, ...}` | A standing "Always allow" was added or dropped. `mcp-server`: those for the tools of a changed or deleted tool server went; it carries only `reason` and `ts`. If the global list lost names too, `config.changed` with `reason: "autoApprove"` is sent; each chat whose list lost names gets `sessions.changed` with `reason: "patch"`. |
| `polymind.templates.changed` | `{reason: "save"\|"delete"\|"import", id, ts}` | A chat template changed. |
| `polymind.worktrees.changed` | `{reason: "create"\|"remove"\|"prune", projectId, repoRoot, ts}` | A worktree changed. |

Notices of a run. An `agent` event with `stream: "notice"` and `data: {phase: "warning"|"info", message, code}` says something about
a run, such as a model switch. `message` is in the language of each connection; `code` is `null` when the text has none. Phones get
it too (`agent` is one of `policy::DEVICE_EVENTS`), and the phone client shows it in the chat. A notice is not stored:
`chat.history` does not have it, so it is gone after a reload. Only the notice of a
compaction that was done comes as `stream: "compaction"` with `phase: "end"` instead; the phone client does not show that one. A
compaction that failed is a notice with `phase: "warning"`, like any other.

A queued message that is dropped before it runs ends with a `chat` event `state: "aborted"` for its run id; one that cannot start
ends with `state: "error"`, `errorMessage` (in the window's language) and `errorCode`: `session_not_found`, another code of the
refusal, or `queued_send_failed` when it has none. Other `chat` error events carry no `errorCode`. Neither had a `session.message`
before, so a client marks its own bubble as not sent.
