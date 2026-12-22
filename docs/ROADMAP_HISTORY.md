> History: this is the roadmap as it stood on 2026-12-22, moved here verbatim when docs/ROADMAP.md became the master roadmap; it is kept for reference and is no longer updated.

# Roadmap

## Where we are / next steps (2026-12-22)
Done and tested: Rust core (engine, tools, router, providers, store), the UI protocol server `pm-ui-server`, council,
knowledge library, artifacts, media, MCP, local models, skills/plugins, token saver (`pm-compact`), and the screens on the
forked OpenClaw UI: chat/coding, Code view (light IDE), Council, Accounts & models, Studio (MCP / media / library /
documents), Meetings (records, live recording, calendar), Local models, Skills & plugins, Automations, Channels, Worktrees,
Templates, Talk, Systems, Secrets, Dashboard and Access (with Remote access).

Also done since the last update:
- **Tauri shell** (`apps/desktop/src-tauri`): hosts `pm-ui-server` on loopback and the bundled UI, native folder picker,
  tray and keep-awake, zoom, external links to the system browser, `pm-compact` and the library tools wired into the engine.
- **Releases**: `.github/workflows/release.yml` builds macOS (Apple silicon and Intel), Windows and Linux installers on a
  `vX.Y.Z` tag, and the in-app updater installs signed update bundles (see `docs/RELEASING.md`).
- **Remote access Phase 0 and 1**: relay, pairing, desktop link and phone client (see `docs/REMOTE_ACCESS.md`).
- MCP credentials and gateway API keys are in the OS keychain.

Not done yet (in order):
1. Integrated click-through of every screen (TR/EN, light/dark) with a real model; fix what it finds.
2. **Code signing**: Apple Developer ID signing and notarization (also stops macOS asking for permissions again after
   each update), and a Windows code-signing certificate. Until then the installers show a warning on first launch.
3. Remote access Phase 2 (push notifications), Phase 3 (native iOS app) and Phase 4 (self-hosting guide).
4. M11 debate mode, phase-2 CLI.

Open caveats: Codex app-server provider (`pm-providers/src/codex_app.rs`) is untested against a real codex; Windows and
Linux builds get far less testing than macOS; findings 5, 15, 16, 17 and 18 of `docs/reviews/security-2026-12-21.md` were
fixed only in part (the deferred parts are listed in its remediation table).

## Milestones (agreed 2026-12-21: vertical slice first; OpenClaw UI migration is mandatory)

Rule: each milestone ends with the app actually used end-to-end, not just compiled/unit-tested.

- **M0 — foundations (in progress)**: vendor OpenClaw Control UI into `apps/ui`; OpenClaw protocol spec
  (`docs/OPENCLAW_PROTOCOL.md`); AgentCouncil port (`crates/pm-council`).
- **M1 — backend vertical slice, verified live**: fix integration notes below; zero-setup free model
  (Pollinations keyless, OpenAI-compatible, tools) as the default; headless smoke runner (`pm-cli` minimal:
  chat / agent-in-folder / council) run against real models (Pollinations, claude-cli).
- **M2 — OpenClaw UI on Rust (phase A)**: Rust adapter for the OpenClaw gateway protocol (connect, chat stream,
  sessions, agents, models, config); Tauri hosts the UI; Windows (WebView2) app opens and chats with a free
  model. Checkpoint: macOS WKWebView compatibility check.
- **M3 — coding agent in the new UI**: folder projects, tool cards, approvals with diff, checkpoints
  compare/restore, Plan/Act, sub-agents/sub-chats, @mentions, model compare.
- **M4 — Council**: council view (roles, stage cards, summary) + Execute Plan pipeline UI with confirmations.
- **M5 — accounts & models**: providers/keys/CLI accounts/local models UI; live-verify the provider catalog;
  presets & routing; usage analytics (single source of usage records).
- **M6 — MCP**: installed servers, marketplace (verify every package/command), import, Polymind-as-MCP server.
- **M7 — gateway & automation**: local OpenAI/Anthropic API (Claude Code → free models), channels, cron
  (OpenClaw UI already has cron/channel screens → mostly adapter work).
- **M8 — media studio** (image/video/speech/transcription, multi-model).
- **M9 — workplace extras** (see below): memory, artifacts, library/RAG, company mode, app channel.
- **M11 — "Zıt düşünme" / debate before done (requested 2026-12-21)**: before an agent declares a task finished,
  several models (as many free ones as possible) argue opposing positions about the result (critic / defender /
  judge rounds), and the agent only finishes after the debate converges or the user decides. Builds on the
  engine's `council` tool and pm-council's review loop. Breadth of free providers in the catalog is a prerequisite.
- **M10 — ship**: Windows installer, macOS dmg + signing, no telemetry; then phase 2 CLI (Codex CLI Rust TUI
  as base, Apache-2.0).

## Phase 1.5 — workplace backlog
Features an in-house AI workspace typically needs, to add after the first integration pass:

- **Codex `app-server` provider** (JSON-RPC/stdio, long-lived process, per-thread web search, read-only sandbox,
  env allowlist), implemented from the public openai/codex app-server protocol.
- **OpenAI Responses API provider** alongside Chat Completions.
- **Company mode**: admin-managed model allowlist, provider access policy / explicit approval flag before paid
  API keys are used.
- **App channel**: other internal apps call Polymind through an authenticated API (maps to the gateway).
- **Memory**: personal + project memory the user can view/edit/disable; "remember / forget" commands in chat.
- **Projects with instructions + files + shared memory** (we have folder projects and rules files; add
  project-level instructions/files in the UI).
- **Artifact studio**: real file generation (docx / xlsx / pptx / pdf / html preview / csv / svg / mermaid)
  with versioning.
- **Knowledge library (RAG)**: local document collections, chunk index (SQLite FTS5), cited `[K1]` sources.
- **MCP governance**: read-only mode (only tools with `readOnlyHint=true`), tool allow/deny glob patterns,
  per-call audit log with masked args, per-turn call limits, result size caps, personal keys per connection.
- **Saved live reports**: save a table-returning MCP tool call (tool + args) and re-run it without AI;
  table / bar / line views, CSV export, auto-refresh.
- **Chat actions**: email draft card (send only after user confirmation), meeting invite (.ics), task proposals
  created disabled until the user enables them.
- **Request queue**: per-user and per-provider concurrency limits with visible queue position instead of errors.
- **Scheduled tasks**: per-task IANA time zone, end date, run limits, one retry, conditional email.

## Phase 2 — CLI
`crates/pm-cli` reusing pm-engine/pm-router/pm-tools/pm-mcp with a TUI and headless/JSON modes.

## Integration notes (from workstream reports)
- DONE (M1): `Tool::risk(&self, input, cwd: &Path)`; pm-tools static cwd hint removed.
- Engine emits PermissionRequested/Resolved itself; desktop gate must not.
- Engine compare / multi-mention fan-out is text-only (no tools) — add per-member tool loops when cwd set.
- Engine: `/mcp` prompts as slash commands need an MCP prompts API on the registry.
- UI: shell must handle `polymind:navigate`, `polymind:open-session`, `polymind:settings-changed`.
- DONE (M1): engine emits a `cwd: <path>` line for CLI bridges (`web_search:` still not emitted).
- DONE (M1): mid-stream error ends the run with RunFinished{error} + Error notice; router never falls back after the first event.
- MCP: `polymind_mcp_service` uses fallback_service → mount as `Router::new().nest_service("/mcp", ..)` before
  passing as gateway `extra`. DONE (M1): `EngineConfig::extra_auto_approved`, synced from src-tauri (`AppState::sync_mcp_approvals`).
  SSE servers are bridged through `npx mcp-remote` (rmcp 3.16 has no SSE client). Most catalog entries besides
  Freefall/DeskDive/Open Skydive/DDG/SearXNG/Serena are unverified package names.
- Fixed: `RoutingPrefs::default()` now matches serde defaults (allow_fallbacks/require_capabilities true).
- DONE (M1): usage double-counting removed: ONLY the router writes UsageRecords (per attempt, source "chat",
  session_id None). Open: attribute session/source (needs a request context field in ChatRequest).
- Router catalog (33 providers) is mostly from memory: verify base URLs / model ids / free-tier limits.
  CLI provider ids: claude-cli, codex-cli, gemini-cli.

## M1 live findings (2026-12-21)
- `polymind` CLI (crates/pm-cli): `models [--free]`, `chat`, `run --cwd`, `ask`. Agent loop verified live
  (read/edit/bash) against OVH anonymous models.
- Keyless providers (auth none, non-local) are now enabled by default; keyless 429 cools down per MODEL, not
  per provider (OVH limits per model).
- Zero-setup reality: Pollinations anonymous endpoint returned HTTP 400 "Invalid model or alias" for every
  request after the first successful call; OVH anonymous quota is tiny (a few requests per model, then
  429 with multi-day retry-after); LLM7 anonymous quota exhausted. Keyless free models are best-effort only.
- claude-cli bridge: `<synthetic>` assistant error messages are now ignored so the auth error becomes a real
  error (router falls back). The local `claude` login was expired (OAuth) so the bridge could not be verified.
- Embedding models (e.g. ovh/bge-m3) are listed as chat models: filter by id/modality in the catalog parser.
