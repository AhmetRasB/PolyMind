# Polymind

An open-source desktop AI workbench (Windows and macOS), written in Rust. One app for every model you can reach:
free API tiers, your own keys, subscription CLIs (Claude Code, Codex, Gemini) and local models (Ollama, LM Studio).

> **Status: early development.** The Rust core, protocol server and most screens work and are tested; the desktop
> (Tauri) shell and installers are not finished yet. Expect breaking changes.

## What it does

- **Many providers, one router.** ~50 providers in the catalog, with free models first: key pools, per-model
  cooldowns, automatic fallback. Provider keys are stored in the OS keychain. No billing, no credits: providers link to
  their own sign-up pages.
- **Coding agent.** Plan/act modes, file edits with diff approval, checkpoints, `@model` mentions, sub-chats,
  compare answers across models.
- **Council.** A port of [AgentCouncil](https://github.com/zekigalip/AgentCouncil): analyst, coder, reviewer,
  security and tester roles across CLI agents and models, plus an "execute plan" pipeline with user-confirmed
  writes, builds and deploys.
- **Studio.** MCP server marketplace with install preview, image/video/speech/transcription, a local knowledge
  library with cited answers, and document generation (docx, xlsx, pptx, pdf, ics, eml).
- **Local models.** Hardware-aware recommendations and approval-gated install for Ollama and LM Studio.
- **Skills and plugins.** Agent Skills (`SKILL.md`) and Claude-Code-style plugins; two collections bundled, opt-in.
- **Token saver.** Terse replies and recoverable tool-output compaction, tuned for small free quotas.

## Layout

| Path | What |
|---|---|
| `crates/pm-types` | The shared contract (types, traits, events). |
| `crates/pm-engine`, `pm-tools`, `pm-router`, `pm-providers` | Agent loop, tools, routing, provider clients. |
| `crates/pm-claw` | WebSocket/HTTP server that drives the UI. |
| `crates/pm-council`, `pm-knowledge`, `pm-artifacts`, `pm-media`, `pm-mcp`, `pm-local`, `pm-compact` | Feature crates. |
| `crates/pm-cli` | `polymind` command-line tool (chat, run, models, keys). |
| `apps/claw-ui` | The UI: a rebranded fork of the MIT-licensed OpenClaw Control UI (SolidJS). |
| `apps/desktop` | Tauri desktop shell. |
| `catalog/` | Provider, MCP and media catalogs (JSON). |
| `docs/` | Architecture, roadmap, protocol spec, reviews. |

## Build

Requires Rust 1.85+, Node 24 and pnpm.

```sh
cargo test --workspace
cd apps/claw-ui && pnpm install && pnpm build
cargo run -p pm-claw --example claw_dev -- --port 18999   # prints a local URL with a token
```

CLI: `cargo run -p pm-cli -- models --free`, `... chat "hello"`, `... keys add groq` (hidden input).

## License

MIT, see [LICENSE](LICENSE). Bundled and adapted third-party code is listed in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
