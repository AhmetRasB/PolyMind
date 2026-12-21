# claw-ui: vendored OpenClaw Control UI

Upstream: https://github.com/openclaw/openclaw (MIT), commit `adca7a31b8de20c59ec21d8e3b9833ed89c0f7cf`, folder `ui/`.
License kept in `LICENSE.openclaw`; see `../../THIRD_PARTY_NOTICES.md`.

## How it is vendored

The UI is NOT self-contained inside `ui/`: `ui/src` and `ui/vite.config.ts` import with relative paths
(`../../../src/shared/...`, `../../packages/gateway-protocol/src/...`) from the monorepo root. To keep upstream
updates a plain copy, `apps/claw-ui/` mirrors the upstream repo layout (deviation from "vendor/<name>"):

- `ui/` : upstream `ui/` minus tests, e2e, fixtures, vitest configs.
- `packages/<name>/` : workspace packages (source aliases in `ui/vite.config.ts` resolve them to `src/`, no dist build).
- `src/`, `scripts/lib/`, `*.mjs` at root : only the upstream root files transitively reached at runtime (type-only imports skipped).
- `extensions/{active-memory,memory-wiki}/control-ui.presentation.json` : imported by the en settings locale.
- `package.json`, `pnpm-workspace.yaml` : ours. Root deps are those needed by copied root `src/` and `scripts/`.
  `ui/package.json`: dropped `openclaw: workspace:*`, Grafana Faro, vitest/playwright/jsdom; added `@openclaw/llm-core`, `@openclaw/retry`.
- `scripts/prepare-protocol-validators.mjs` : our replacement (generates TypeBox validators only if missing; `pnpm gen:validators` forces it).
  Generated outputs live in `packages/gateway-protocol/src/compiled/` and `ui/src/lib/protocol-validators.generated/`.
- `ui/scripts/` : upstream bench/boot helper scripts, unused (kept as-is).

### Local modifications (grep `POLYMIND`)
- `ui/vite.config.ts`: dev port 1430 (`strictPort`).
- `ui/index.html`: `<title>Polymind</title>` (only rebrand so far).
- `ui/src/app/browser-telemetry.runtime.ts`: Grafana Faro/OTel telemetry replaced by a no-op stub (upstream only relayed to the gateway when it opted in).
- `scripts/lib/prepare-control-ui-settings.mts`: skips the plugin-settings bundling step (no OpenClaw extensions vendored); set `POLYMIND_CLAW_UI_PLUGIN_SETTINGS=1` to re-enable.
- `packages/tsconfig.json`: `extends ../tsconfig.json`.
- Remaining external links (docs.openclaw.ai, github.com/openclaw, x.com/openclaw, community.openclaw.ai in login gate, About, sidebar menu, `ui/src/lib/product-links.ts`) are user-click links only; no automatic update check or analytics requests were found in the UI. Update/"Updates" page and OpenClaw ID (`ui/src/lib/openclaw-id`) call the gateway, not third parties. Replace these links when rebranding.

### Updating from upstream
1. `git -C _vendor/openclaw fetch && git checkout <new commit>`; `git sparse-checkout add ui src scripts packages`.
2. Re-copy `ui/` (keep our `ui/package.json` edits, `vite.config.ts` port, `index.html` title, the telemetry stub), refresh `packages/*`.
3. Run `pnpm build`; for each "Could not resolve" error copy the missing upstream file at the same relative path; for each missing bare module add it to root `package.json` (versions from upstream root `package.json`).
4. `pnpm gen:validators`; diff vs previous commit; update commit hash here and in THIRD_PARTY_NOTICES.md.

## Commands (Node 24, pnpm 12; run in `apps/claw-ui`)
- `pnpm install`
- `pnpm dev` : Vite dev server on http://localhost:1430
- `pnpm build` : static output in `apps/claw-ui/dist/control-ui/` (~3 min; relative asset URLs, works served from `/` by any static server; `sw.js`, `.br`/`.gz` precompressed variants included)
- `pnpm gen:validators` : regenerate protocol validators
Notes: upstream engines want Node >=24.16 (we ran 24.11, works). Build prints `node:path externalized` warnings from `packages/media-core` (same as upstream).

## Gateway URL / token
- Default gateway URL (`ui/src/app/settings.ts deriveDefaultGatewayUrl`): production build = same origin as the page (`ws(s)://<location.host><basePath>`); dev server (`OPENCLAW_UI_DEV_SERVER`) = `ws://<hostname>:18789`. Verified: with no gateway, `pnpm dev` retries `ws://localhost:18789/` and shows "Still connecting".
- Startup URL params (`ui/src/app/startup-settings.ts`), query or hash: `gatewayUrl`, `token` (also `#token=...`), `password`, `bootstrapToken`; they are read then stripped from the URL. A changed gatewayUrl needs confirmation in the UI. Example: `http://127.0.0.1:<port>/#token=XYZ`.
- Persistence: localStorage `openclaw.control.settings.v1:<gateway origin>` (token per gateway), `openclaw.control.currentGateway.v1:<page origin>`.
- Dev proxy: `OPENCLAW_UI_DEV_GATEWAY_URL=ws://host:port pnpm dev` proxies through `/__openclaw_dev_gateway__/...` (`ui/config/control-ui-dev-gateway.ts`, `ui/src/dev-gateway.ts`).
- Bootstrap doc: UI fetches `<basePath>/control-ui-config.json` (`basePath`, `assistantName`, `assistantAvatar`, ...). The dev server stubs it (`control-ui-dev-stubs` plugin in vite.config.ts); the Rust server must serve it. Base path env: `OPENCLAW_CONTROL_UI_BASE_PATH`. Protocol spec: `docs/OPENCLAW_PROTOCOL.md`.

## Routes (`ui/src/app-route-paths.ts` APP_ROUTE_DEFINITIONS; presentation in `app-navigation.ts`)
Main/sidebar (`sidebar-entries.ts` SIDEBAR_NAV_ROUTES: dashboards, usage, cron, sessions, systems, meetings, plugins, portals):
- `/chat` chat with the agent; `/new` new session; `/dashboard` chat dashboard; `/dashboards` dashboards; `/terminal` terminal
- `/activity` activity feed; `/access` access (online users/sharing); `/meetings` meetings; `/apps` apps; `/portals` portals
- `/templates` templates; `/skills` skills; `/skills/workshop` skill workshop; `/plugins` plugins hub (Customize); `/plugin` plugin-provided tab host
- `/automations` (`/cron`) cron/automations; `/sessions` sessions hub; `/projects` projects; `/worktrees` worktrees; `/workboard` workboard
- `/systems` systems; `/usage` usage stats; `/custodian` custodian assistant; `/memory-import` memory import
- `/debug` debug; `/logs` logs
Settings (`/settings` shell, default `/settings/profile`):
- Preferences: `/settings/profile`, `/settings/appearance` (themes), `/settings/notifications`
- Device: `/settings/device`, `/settings/device/permissions`
- Connections: `/settings/connection` (gateway URL/token), `/settings/channels`, `/settings/communications`, `/settings/talk`, `/settings/devices` (`/nodes`), `/settings/cloud-workers`
- Agents: `/settings/agents`, `/settings/model-providers`, `/settings/model-setup`, `/settings/ai-agents`, `/settings/mcp`, `/settings/memory`, `/settings/search`, `/settings/automation`, `/settings/skills`, `/settings/plugins`
- Security: `/settings/security`, `/settings/secrets`, `/settings/approvals`, `/settings/roles`
- System: `/settings/infrastructure`, `/settings/labs`, `/settings/advanced`, `/settings/general` (`/config`), `/settings/updates`, `/settings/about`, `/settings/lobsterdex`
Document routes (no shell): `/approve`, `/ask`.

## Branding (for the later "Polymind" rebrand)
- Name strings: `OpenClaw` in ~500 places of `ui/src/i18n/locales/en-*.ts` (plus per-locale files and `ui/src/i18n/.i18n/*.tm.jsonl` translation memory); default brand name in `packages/gateway-protocol/src/theme-builtin-branding.ts` (`brandName ?? "OpenClaw"`); `assistantName` from `control-ui-config.json`.
- Title/manifest: `ui/index.html` (title done; theme-color metas `openclaw-theme-color-*`), `ui/public/manifest.webmanifest` ("OpenClaw Control"), `social-preview`/`social-card` assets, `ui/config/control-ui-social-card.ts`.
- Logos/icons: `ui/public/favicon*.svg|png|ico`, `apple-touch-icon.png`, `ui/src/assets/brand/openclaw-horizontal-{dark,light}-text.svg`, favicon animation `ui/src/app/control-ui-favicon-artwork.runtime.ts`.
- Mascot (red lobster/claw): `ui/src/components/openclaw-mascot.tsx`, used by login/connect view, chat welcome (`pages/chat/components/chat-welcome.tsx`), working indicator, channels; mascot/`brandIcon`/`workingIndicator`/`lobsterdex`/`communityLinks` come from theme descriptors (`ui/src/app/theme-branding.ts`, `ui/src/app/bootstrap-theme.ts`); "Lobsterdex" page `/settings/lobsterdex` and critters are lobster-themed.
- Colors/themes: `ui/src/styles/base.css` (`--accent: #ff5c5c` dark, `#bd4531` light), `ui/src/styles/theme-backgrounds.css`, theme CSS in `ui/public/themes/*.css`, theme preview art `ui/src/assets/themes/`.
- Links: `ui/src/lib/product-links.ts`, `components/sidebar-identity-menu-links.tsx`, `pages/about/view.tsx`, `components/login-gate-feedback.ts` (docs.openclaw.ai).
- localStorage keys / internal params use the `openclaw.*` / `__openclaw*` prefix (functional, rename only with care).
