# Polymind

An open-source desktop AI workbench for macOS, Windows and Linux, written in Rust (Tauri shell, SolidJS UI). One app
for every model you can reach: free API tiers, your own keys, CLI agents you are already signed in to (Claude Code,
Codex, Gemini) and local models (Ollama, LM Studio).

> **Status: early (v0.1.x).** Day-to-day development and testing happen on macOS (Apple silicon). The Windows and
> Linux installers come from the same release workflow but get less testing. The installers are not code-signed yet
> (see "Install on macOS" below). Expect breaking changes.

## What it does

- **Many providers, one router.** About 50 providers in the catalog, free models first: key pools, per-model
  cooldowns, automatic fallback. Provider keys are stored in the OS keychain. Providers link to their own sign-up
  pages; Polymind itself has no accounts or usage metering.
- **Coding agent.** Plan/Act modes, file edits with diff approval, checkpoints, `@` mentions of models and agents,
  sub-chats, git worktrees, and comparing answers across models.
- **Code view.** A light IDE for a coding chat's project folder: file tree, tabs, CodeMirror editor (find/replace,
  go to line), review of what the agent wrote (diffs with per-hunk accept/reject), project search, quick open, real
  terminals, and "Open in" your installed editor.
- **Council.** A port of [AgentCouncil](https://github.com/zekigalip/AgentCouncil): analyst, coder, reviewer,
  security and tester roles across CLI agents and models, plus an "execute plan" pipeline with user-confirmed
  writes, builds and deploys.
- **Meetings.** Meeting records with transcripts (typed, imported from .txt/.md/.vtt/.srt, or transcribed from an
  audio/video file), live recording of your microphone and the meeting app's audio with a live transcript, a summary
  with decisions and action items written by your own models, export, and sending action items to a chat. Upcoming
  meetings come from your calendars (private iCal link, `.ics` import, or the Google Workspace / Microsoft 365 MCP
  connectors). Polymind can notice a running call app and offer to record. Transcription tries a local whisper.cpp
  server first, then the transcription models you set up.
- **Remote access (optional).** Use this computer's Polymind from your phone through a small relay. Pairing by QR
  code or short code, end-to-end encrypted (Noise), per-phone access levels (read, chat, chat and approvals, full),
  and dangerous approvals from a phone need a second confirmation on the computer unless you allow otherwise for that
  phone. Sign-in (GitHub or an email code) is only needed for this; without it everything stays local. Design:
  [docs/REMOTE_ACCESS.md](docs/REMOTE_ACCESS.md). The relay (`crates/pm-relay`) is MIT and can be self-hosted.
- **Studio.** MCP server marketplace with install preview, image/video/speech/transcription, a local knowledge
  library with cited answers, and document generation (docx, xlsx, pptx, pdf, ics, eml).
- **Automation and channels.** Scheduled automations, and Telegram, Discord, Slack and webhook channels that let
  people talk to your agents. A local OpenAI-compatible API (gateway) with its own keys.
- **Local models.** Hardware-aware recommendations and approval-gated install for Ollama and LM Studio.
- **Skills and plugins.** Agent Skills (`SKILL.md`) and Claude-Code-style plugins; two collections bundled, opt-in.
- **Token saver.** Terse replies and recoverable tool-output compaction, tuned for small free quotas.
- **In-app updates.** The desktop app checks for a new release about 15 seconds after start and then every 6 hours
  (can be switched off in Settings > Accounts & models > Updates), and installs only after you click "Update now".
  Every update is verified against Polymind's signing key. Details: [docs/RELEASING.md](docs/RELEASING.md).
- **English and Turkish UI.**

No telemetry or analytics code.

## Install on macOS (for teammates)

1. Download the `.dmg` for your Mac from the
   [latest release](https://github.com/AhmetRasB/PolyMind/releases/latest): `aarch64` for Apple silicon (M1 and
   later), `x64` for Intel.
2. Open the `.dmg` and drag **Polymind** into **Applications**.
3. **Gatekeeper.** The app is not signed with an Apple Developer ID or notarized yet, so macOS blocks the first launch.
   - Open Polymind once and close the warning. Then go to **System Settings > Privacy & Security**, scroll down to
     the message about Polymind and click **Open Anyway**, and confirm.
   - If macOS instead says the app "is damaged and can't be opened", the download quarantine flag is the cause, not a
     broken file. Remove it in Terminal, then open the app again:
     `xattr -dr com.apple.quarantine /Applications/Polymind.app`
4. On first launch the key setup wizard opens. Add a key for one or more providers, or skip it (a few keyless free
   models work without setup, best effort). Keys go to the macOS keychain, which may ask you to allow access.
5. Permissions are asked when a feature needs them: microphone (dictation, voice, meeting recording), system audio
   recording (meeting audio, macOS 14.2 or later) and calendars.

Known gap: because the builds are not signed with a stable identity, macOS may ask for those permissions and for
keychain access again after an update. See [docs/RELEASING.md](docs/RELEASING.md).

App data lives in `~/Library/Application Support/dev.polymind.desktop`. Updates arrive inside the app; you do not need
to download new `.dmg` files.

## Build from source

Requires Rust 1.85+ (rustup), Node 24 and pnpm. On macOS also the Xcode Command Line Tools (`xcode-select --install`).

```sh
cd apps/ui && pnpm install && pnpm build && cd ../..   # UI -> apps/ui/dist/control-ui
cargo test --workspace --locked                         # Rust tests (CI also runs clippy, vitest and the phone client)
cargo run -p polymind-desktop                           # the desktop app from the checkout
cd apps/desktop && pnpm install && pnpm tauri build     # a local .app / .dmg under target/release/bundle
```

UI development in a browser without touching your real keys (after the UI build above):
`cargo run -p pm-ui-server --example ui_dev -- --demo --port 18999` (fake provider, in-memory secrets; prints a local
URL with a token). Without `--demo` it uses the real OS keychain.

How to test a change, the Turkish text workflow and the rules for contributions: [CONTRIBUTING.md](CONTRIBUTING.md).

CLI: `cargo run -p pm-cli -- models --free`, `... chat "hello"`, `... keys add groq` (hidden input).

## Layout

| Path | What |
|---|---|
| `crates/pm-types` | The shared contract (types, traits, events). |
| `crates/pm-engine`, `pm-tools`, `pm-router`, `pm-providers` | Agent loop, tools, routing, provider clients. |
| `crates/pm-ui-server` | WebSocket/HTTP server that drives the UI. |
| `crates/pm-council`, `pm-knowledge`, `pm-artifacts`, `pm-media`, `pm-mcp`, `pm-local`, `pm-compact`, `pm-gateway`, `pm-store` | Feature crates. |
| `crates/pm-audio-capture`, `pm-calendar` | Meeting audio capture and calendar (iCalendar) parsing. |
| `crates/pm-remote`, `pm-remote-proto`, `pm-relay` | Remote access: desktop link, shared protocol, relay server. |
| `crates/pm-cli` | `polymind` command-line tool (chat, run, models, keys). |
| `crates/pm-meet-probe` | Developer probe: an example that lists audio input/output devices. Records nothing, not part of the app. |
| `apps/ui` | The UI: a rebranded fork of the MIT-licensed OpenClaw Control UI (SolidJS), plus the phone client. |
| `apps/desktop` | Tauri desktop shell. |
| `catalog/` | Provider, MCP and media catalogs (JSON). |
| `docs/` | Protocol spec, design notes, roadmap, reviews. |

## License

MIT, see [LICENSE](LICENSE). Bundled and adapted third-party code, fonts and artwork, and the licences of every
dependency are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
