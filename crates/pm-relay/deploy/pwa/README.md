# Polymind phone app: static deploy unit

The phone client (`apps/ui/ui/src/remote`, built by `vite.remote.config.ts`) is a static PWA. This directory serves it with
unprivileged nginx, separately from the relay (`../compose.yml`). Nothing here holds secrets.

## Build

From the repository root:

```sh
cd apps/ui
pnpm install --frozen-lockfile
git checkout pnpm-workspace.yaml                                              # pnpm may rewrite it
cd ui                                                                         # the build:remote script lives in apps/ui/ui
REMOTE_RELAY_ORIGIN=https://polymind-relay.agotasoft.com pnpm build:remote   # -> apps/ui/dist/remote-ui
cd ../../..
docker build -f crates/pm-relay/deploy/pwa/Dockerfile \
  --build-arg RELAY_ORIGIN=https://polymind-relay.agotasoft.com \
  -t "$REGISTRY/polymind-pwa:$(git rev-parse --short HEAD)" .
```

`REMOTE_RELAY_ORIGIN` (build of the app) and `RELAY_ORIGIN` (image) must be the same origin: the app's own CSP meta tag and the
server's CSP header both allow `connect-src` to that relay only. The relay must list the app's origin in
`PM_RELAY_ALLOWED_ORIGINS`. `config.json` in the output names the relay and the terms page; it is served with `no-cache`.

## Run

```sh
GIT_SHA=<tag> REGISTRY=<registry> docker compose -f crates/pm-relay/deploy/pwa/compose.yml up -d
curl -sI http://127.0.0.1:8101/ | head -20
```

The container listens on 8080 inside, published only on `127.0.0.1:8101`; a Cloudflare Tunnel (or another TLS proxy) points the
app hostname (for example `https://polymind-app.agotasoft.com`) at it. It runs as uid 101 with a read-only root filesystem, a 16 MB
tmpfs on `/tmp`, all capabilities dropped and `no-new-privileges`. `GET /healthz` answers `ok`.

## What the server sends

| Path | Cache-Control | Notes |
| --- | --- | --- |
| `/assets/*` (hashed names) | `public, max-age=31536000, immutable` | source maps are never served |
| `/sw.js` | `no-cache, no-store, must-revalidate` | the service worker itself must never be cached, or phones keep an old app |
| `/index.html`, `/config.json`, `/manifest.webmanifest` | `no-cache` | revalidated on every load |
| icons (`*.png`, `*.svg`, `*.ico`) | `public, max-age=86400` | |
| any other path (`/`, `/p` for pairing links, ...) | `no-cache` | SPA fallback: answers with `index.html` |

Every HTML response carries `Content-Security-Policy` (the build's policy plus `frame-ancestors 'none'`),
`X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cross-Origin-Opener-Policy: same-origin`,
`Strict-Transport-Security` and a `Permissions-Policy` that allows only the camera (QR scanning). The access log has no query
strings; the pairing secret is in the URL fragment, which browsers never send.

## Update

Build a new image, then `docker compose up -d` with the new `GIT_SHA`. Open phones see "New version ready" from the service worker
and reload on tap; nothing else is needed.
