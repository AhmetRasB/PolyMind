# Roadmap

## Phase 1 (in progress) — core desktop app
See ARCHITECTURE.md. Ten parallel workstreams: providers, router, tools, MCP, engine, store + Tauri, media,
gateway, UI shell/chat, UI hubs/settings.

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
- Contract: `Tool::risk(&self, input)` lacks cwd → pm-tools keeps a last-write-wins static cwd. Change to
  `risk(&self, input, cwd: &Path)` in pm-types and update pm-tools/pm-mcp/pm-engine.
- Engine emits PermissionRequested/Resolved itself; desktop gate must not.
- Engine compare / multi-mention fan-out is text-only (no tools) — add per-member tool loops when cwd set.
- Engine: `/mcp` prompts as slash commands need an MCP prompts API on the registry.
- UI: shell must handle `polymind:navigate`, `polymind:open-session`, `polymind:settings-changed`.
- Providers: CLI bridges read `cwd: <path>` and `web_search: on` lines from the system prompt → engine should
  emit a `cwd:` line when the session has a folder (or add `cwd`/`web_search` to ChatRequest in pm-types).
- Providers: a mid-stream error ends the stream with Err and no Done — engine/router must treat that as end.
- MCP: `polymind_mcp_service` uses fallback_service → mount as `Router::new().nest_service("/mcp", ..)` before
  passing as gateway `extra`. Engine must merge `McpManager::auto_approved_tool_names()` into the MCP allowlist.
  SSE servers are bridged through `npx mcp-remote` (rmcp 3.16 has no SSE client). Most catalog entries besides
  Freefall/DeskDive/Open Skydive/DDG/SearXNG/Serena are unverified package names.
- Fixed: `RoutingPrefs::default()` now matches serde defaults (allow_fallbacks/require_capabilities true).
- Usage double-counting: router records a UsageRecord per attempt (source "chat"); engine and gateway ALSO
  record. Pick one: router records (has TTFT), engine/gateway pass session/source via a request context.
- Router catalog (33 providers) is mostly from memory: verify base URLs / model ids / free-tier limits.
  CLI provider ids: claude-cli, codex-cli, gemini-cli.
