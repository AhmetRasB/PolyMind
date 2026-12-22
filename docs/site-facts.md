# Polymind: verified facts for the promo site (as of 2026-12-21, commit 8bff09c; platform and feature rows updated 2026-12-22)

Status words: **works** = used by hand or covered by tests; **partial** = exists, with a known gap; **planned** = not built.

## Features
| Feature | Status | Note |
|---|---|---|
| Router: free models first, key pools, per-model cooldowns, automatic fallback | works | auto skips a model that answers 400 and prefers providers the user added a key for |
| Catalog of ~50 providers | works | listing, not a promise that each one was tested live |
| Providers tested live with real keys | works | Groq, OpenRouter (`:free` models, sometimes 429), NVIDIA (some models 404/410) |
| Gemini API key | partial | not tested live (key stuck in cooldown) |
| SambaNova, Cerebras | partial | need a payment method (HTTP 402 seen); flagged in the wizard |
| Claude Code CLI bridge | partial | detected and wired; last live call hit a cooldown, not confirmed end to end |
| Gemini CLI bridge | partial | the CLI itself failed on this account (project id error) |
| Codex CLI / app-server | partial | code and unit tests exist; never run against a real Codex (the install here was broken) |
| Ollama, LM Studio | partial | hardware-aware recommendations and gated install are built; not run live in this review |
| Plan / Act agent, diff approval, checkpoints | works | tested; Plan mode refuses write tools |
| `@mention` of people | partial | the composer menu lists people only; `@model` routing is in the README but did not work from the composer in a manual try (`@groq` found nobody) |
| Sub-chats, multi-agent | partial | present in the UI, not re-verified end to end in this review |
| Council | partial | built and tested (31 + 13 tests); not re-run live in this review |
| MCP marketplace and server manager | works | tests; credentials stored in the keychain (new) |
| Media generation (image, video, speech, transcription) | partial | built; depends on provider keys, not verified live |
| Knowledge library with cited answers, documents (docx, xlsx, pptx, pdf, ics, eml) | works | tests |
| Token saver (pm-compact) | works | terse replies + tool-output compaction, on by default for free models |
| Key setup wizard (`/setup`) | works | step by step, opens on first launch, tested with the app; a key that fails its test is removed |
| Key storage | works | OS keychain (service `polymind`); SQLite keeps only labels, priorities, cooldowns. MCP credentials and gateway API keys moved there too |
| Telemetry | none | no analytics or telemetry code in the repo (grep) |
| Sign-up inside Polymind | none by design | providers link to their own sign-up pages; remote access sign-in is optional |
| Local OpenAI-compatible API (gateway) | works | tests; API keys in the keychain |
| Turkish + English UI | partial | some provider descriptions and a few labels are English only |
| GitHub sign-in (app) | works | optional, OAuth device flow, `read:user` only, token in the keychain; nothing local depends on it |
| Code view (light IDE) | works | file tree, CodeMirror editor, agent diff review with hunk accept/reject, search, terminals, "Open in" editor; tests |
| Meetings | partial | records, file transcription, live recording (mic + meeting-app audio, macOS 14.2+ for app audio), calendar feeds, call-app detection, AI summary; tests; transcription quality depends on the user's models |
| Remote access (phone) | partial | relay, GitHub/email sign-in, QR and short-code pairing, end-to-end encryption, per-phone scopes, desktop confirmation of dangerous approvals; tests; push notifications and the iOS app are planned |
| In-app updates | works | signed update bundles from GitHub Releases, checks 15 s after start then every 6 h, installs only on click; demo updater in tests |

## Platforms and roadmap
- Installers: the release workflow builds macOS (Apple silicon and Intel) `.dmg`, Windows and Linux packages on a version tag
  (v0.1.0 tagged). **None are code-signed or notarized yet**: macOS Gatekeeper and Windows SmartScreen warn on first launch.
- Testing happens on macOS (Apple silicon). Windows and Linux get far less testing. Native iOS app: **planned**.
- Minimum macOS / Intel vs Apple Silicon: **not decided or tested**; development was on Apple Silicon only. Do not state a minimum.
- License: MIT. Repo: https://github.com/AhmetRasB/PolyMind

## Not delivered here (and why)
- Screenshots: not taken yet. Needs a dev server with fake data so no key or personal data shows. Ahmet should say go.
- Logo: corrected, the repo does have original Polymind branding (`apps/ui/ui/public/favicon-still.svg`, teal `#0f766e`, favicons, wordmark; font Instrument Sans per THIRD_PARTY_NOTICES.md). My earlier "no logo" line was wrong.
- Slogan: the owner's motto is "Ne kadar fazla free API, o kadar iyi." Suggestions for Ahmet to pick from:
  TR "Tüm modeller, tek masaüstü. Önce ücretsiz olanlar." / EN "Every model, one desktop. Free ones first."
