# pm-claw

OpenClaw Control UI gateway protocol (v4) on top of the Polymind core. `ClawServer` serves the vendored UI
(`apps/claw-ui/dist/control-ui`) and speaks the OpenClaw WebSocket protocol, backed by `pm-engine`,
`pm-router`, `Store`, `pm-mcp` (and optionally `pm-gateway`). See `docs/OPENCLAW_PROTOCOL.md`.

## API

```rust
let hub  = ClawEventHub::new();                      // feed it every AgentEvent
let gate = Arc::new(ClawPermissionGate::new());      // give the SAME gate to the engine
// engine events sink / router sink / mcp sink  ->  hub.event_sink()
let deps = ClawDeps { engine, router, store, mcp, gateway: None, tools: Some(tools), gate, hub };
let server = ClawServer::new(deps, ClawConfig { static_dir: Some(dir), ..Default::default() });
let addr = server.start().await?;      // loopback only; non-loopback bind is an error
let url  = server.url_with_token();    // http://127.0.0.1:<port>/#token=<256-bit token>
server.stop().await;
```

* The token is random per start unless `ClawConfig.token` is set (>= 16 chars; keep it in the keychain).
  It is only handed out by `url_with_token()`/`token()`; it is never served over HTTP or logged.
* `ClawEventHub::event_sink()` must be fanned into the engine (`EngineDeps.events`), the router and the MCP
  manager, together with any other sink (e.g. the Tauri UI emitter).
* `ClawDeps.tools` should be the engine's full registry (built-ins + MCP) for `tools.catalog/effective`.
* Run a dev server: `cargo run -p pm-claw --example claw_dev`.

## Security

* Bind: loopback only (checked in code). `Host` must equal the bound authority.
* WebSocket upgrade requires an `Origin` from an explicit allow-list: the served UI origin(s),
  `tauri://localhost`, `http(s)://tauri.localhost`, `ClawConfig.allowed_origins`. Missing Origin is refused.
* Token checked in the first `connect` frame in constant time; failures answer `AUTH_TOKEN_MISMATCH` /
  `AUTH_TOKEN_MISSING` and close with 1008.
* 16 concurrent connections max, 25 MiB frames, 30 min idle timeout, 10 failed `approval.resolve` calls close the socket.
* Early (pre-answered) approval decisions are capped (64) and expire after 30 s; pending approvals expire after 6 h (deny).
* Static files: canonicalised under the root, symlinks leaving it are refused, no listing, `no-store`, CSP
  (`default-src 'self'`, `img-src 'self' data: blob:`, `connect-src 'self' data: ws://127.0.0.1:*`).
* `allow-always` maps to `AllowSession`, which the engine currently scopes per tool name (review #9);
  narrowing is an engine-side change.

## Implemented methods (advertised in `hello-ok.features.methods`, test-enforced)

health, status, chat.send/history/abort/metadata, sessions.list/describe/create/patch/delete/reset/resolve/abort/subscribe,
sessions.messages.subscribe/unsubscribe, sessions.groups.list/create/rename/delete/put, agents.list, agent.identity.get,
models.list, models.authStatus/authSetApiKey/authLogout/authOrderSet, models.probe, users.self/list/prefs.get/prefs.set,
projects.list/register/remove/rename, config.get/set/patch/schema, tools.effective/catalog, commands.list,
approval.resolve, exec/plugin/openclaw.approval.list, exec.approvals.get.

Events: connect.challenge, tick, chat, agent, session.message, sessions.changed, exec/plugin.approval.requested/resolved,
config.changed, chat.metadata.changed, users.prefs.changed.

Everything the UI may call that is not listed answers `INVALID_REQUEST "unknown method: <m>"`; the UI treats that as
"feature absent". Nothing is advertised that is not implemented.

## Notes

* Run ids are the `idempotencyKey` of `chat.send`; `res` for `chat.send` is always written before any event of that run.
* `sessions.reset` is delete + re-insert of the session row (no `Store::clear_messages`); child sessions are lost.
* Sessions: `agent:<agentId>:dashboard:<uuid>`; the Main session `agent:main:main` is created lazily.
* No cost is ever emitted.
