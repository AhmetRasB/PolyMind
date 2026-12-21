# Polymind — architecture

Open-source desktop AI workbench (macOS + Windows). One app that:

- **pools free model APIs** (NVIDIA NIM, Groq, Gemini, OpenRouter `:free`, Cerebras, Mistral, GitHub Models, Cloudflare, Hugging Face, SambaNova, …) and routes/falls back between them like OpenRouter;
- lets users **connect every account they have**: API keys (OpenAI, Anthropic, DeepSeek, xAI, …) and subscriptions through the official CLIs they are already logged into (`claude`, `codex`, `gemini`);
- runs **local models** (Ollama, LM Studio, llama.cpp, vLLM, Jan);
- is a **coding agent** with Claude Code / Cline parity: folder projects, tools, Plan/Act, checkpoints, diff approval, auto-approve, sub-chats, sub-agents, agent teams, @mentions ("@claude ask @gpt …");
- is an **MCP hub**: client for any MCP server, a curated marketplace of free servers (incl. free alternatives to paid products, e.g. computer-use agents), and an MCP server itself;
- has a **media studio** (image / video / speech / transcription) with multi-model fan-out;
- runs a **local gateway** (OpenAI-compatible API on localhost), **messaging channels** (Telegram/Discord/Slack) and **automations** (cron/heartbeat/webhooks) — OpenClaw-style.

No billing, credits or subscriptions inside the app. Providers/tools link out to their own signup / API-key pages.

## Tech

- Rust core (Cargo workspace), Tauri 2 desktop shell, React 19 + TypeScript + Tailwind v4 UI.
- SQLite (rusqlite, bundled) for state; OS keychain (`keyring`) for secrets.
- CLI is phase 2 (`crates/pm-cli`), reusing the same crates.

## Layout

```
crates/
  pm-types      shared contract: types + traits. NOTHING else is shared.
  pm-providers  Provider impls: openai-compatible, anthropic, gemini, ollama, cli-bridge (claude/codex/gemini CLIs)
  pm-router     ModelRouter impl: provider catalog, BYOK key pools, routing prefs, fallbacks, presets, stats, local runtime detection
  pm-tools      built-in tools (fs, edit, bash, grep, glob, web fetch/search, todo), risk classification, shadow-git checkpoints, rules/skills loader
  pm-mcp        MCP client manager (stdio / streamable HTTP / SSE), MCP tools as `Tool`s, marketplace catalog, Polymind-as-MCP-server
  pm-store      Store impl on SQLite
  pm-engine     agent loop, Plan/Act, sub-agents, teams (parallel / council / pipeline / coordinator), mentions, compaction, system prompt
  pm-media      MediaProvider impls + job runner (image / video / tts / stt), multi-model fan-out
  pm-gateway    local OpenAI-compatible HTTP API, webhooks, channels (Telegram/Discord/Slack), automations scheduler
  pm-cli        phase 2
apps/desktop/
  src-tauri/    composition root: builds everything, exposes Tauri commands (names == src/lib/api.ts), forwards AgentEvents
  src/          React UI
catalog/
  providers.json  built-in provider catalog (ProviderConfig[])
  mcp.json        MCP marketplace (McpCatalogEntry[])
  media.json      media model catalog
```

Dependency rule: every library crate depends on `pm-types` (+ third-party crates) only.
`pm-engine` talks to routing, tools, MCP and storage exclusively through the traits
`ModelRouter`, `ToolRegistry`, `Store`, `PermissionGate`, `EventSink`. Only
`apps/desktop/src-tauri` (and later `pm-cli`) depends on all crates and wires them.

## Contracts

- Rust: `crates/pm-types/src/*.rs` — read it first. Do not change it without being told; if you need
  something extra, define it inside your own crate. If a change is unavoidable, make it additive
  (new optional field with `#[serde(default)]`) and report it.
- UI ↔ backend: `apps/desktop/src/lib/api.ts` (command names/args) and `apps/desktop/src/lib/types.ts`.
  Tauri commands use the same snake_case names; params named exactly as the JS keys (Tauri maps
  camelCase JS keys to snake_case Rust params). Single event channel `"agent-event"` carrying `AgentEvent`.
- JSON: structs camelCase; tagged enums `type` + snake_case variants.

## Key flows

**Send message**: UI `send_message` → desktop creates run → `pm-engine::Engine::run` → builds system prompt
(rules files, skills index, project info, mode) → `ModelRouter::chat_stream` → streams `TextDelta` / tool calls →
for each tool call: risk → auto-approve or `PermissionGate` (UI prompt with diff) → `Tool::call` → checkpoint
after writes → loop until end_turn → persist messages → `RunFinished`.

**@mentions**: `@claude`, `@gpt`, `@gemini`, `@deepseek`, `@groq`, `@local`, `@free` resolve through
`ModelAlias` to RouteTargets; `@<agent-handle>` resolves to an AgentProfile. A message with one leading
mention re-targets the turn. In addition the engine gives the main model orchestration tools:
`ask_model` (one-shot question to another model), `spawn_agent` (sub-agent in a child session — shows as a
sub-chat), `run_parallel` (fan-out to several agents), `council` (several models answer, one synthesizes).
So "Claude, ask GPT and Gemini X and compare" just works.

**Routing**: `RouteTarget::Model` → that model with key rotation; on fallback-able error before first token,
try `fallbacks`, then (if `allow_fallbacks`) equivalent free models. `RouteTarget::Auto` → candidates filtered by
capabilities / prefs, sorted by `RouteSort` (default free_first) using local stats (TTFT, tok/s, error rate).
Rate-limited keys get a cooldown. Every request records a `UsageRecord`.

**Checkpoints**: shadow git repo per project under app data dir (`GIT_DIR` separate, `GIT_WORK_TREE`=project),
commit after each write/exec tool; compare & restore (files / task / both).

**MCP marketplace**: `catalog/mcp.json` entries with params → one click writes a `McpServerConfig`.
Polymind itself is exposed as an MCP server (gateway `/mcp`) offering `ask_model`, `list_models`, `council`,
`generate_image` so Claude Code / Cursor / Codex can use the free model pool.
