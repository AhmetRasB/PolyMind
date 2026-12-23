# Contributing to Polymind

Thanks for helping. This page covers how to build and test, where things live, and the rules a change has to follow.
Build requirements and the crate layout are in the [README](README.md); the architecture is in
[ARCHITECTURE.md](ARCHITECTURE.md).

## Build and test

These are the steps CI runs (`.github/workflows/ci.yml`):

```sh
mkdir -p apps/ui/dist/control-ui                                # see the note below
cargo test --workspace --locked --no-fail-fast                  # all Rust tests
cargo clippy --workspace --all-targets --locked -- -D warnings  # CI runs this on Linux
sh scripts/check-release-version.sh "v$(node -p "require('./apps/desktop/src-tauri/tauri.conf.json').version")"
sh scripts/prepush-check.test.sh                                # tests of the pre-push check
cd apps/ui && pnpm install --frozen-lockfile
cd apps/ui/ui && npx --yes vitest@5.1.2 run                     # UI unit tests (vitest is not a dependency; CI pins this version)
cd apps/ui && pnpm test:remote                                  # phone client unit tests
cd apps/ui && pnpm build                                        # the UI, into apps/ui/dist/control-ui
cd apps/ui && pnpm build:remote                                 # the phone client
```

- The desktop crate bundles the built UI. To run the Rust tests without building the UI first, create the empty
  folder like CI does: `mkdir -p apps/ui/dist/control-ui`.
- For a single crate use `cargo test -p <crate>` and `cargo clippy -p <crate> --all-targets --locked -- -D warnings`.
  Never run `cargo clean`; the target folder may be shared, so if you see "Blocking waiting for file lock", wait.
- Tests must not reach the network, real providers, the real OS keychain or programs on your `PATH`.
- Code used only on one OS (for example under `cfg(target_os = "macos")`) must be gated the same way everywhere it is
  used, or clippy fails on Linux.
- Before a push, run `sh scripts/prepush-check.sh` (key-shaped strings, a private word list, matching versions).
- To click through the UI without your real keys, use the demo server (needs the built UI):
  `cargo run -p pm-ui-server --example ui_dev -- --demo --port 18999`. It uses a fake provider and in-memory secrets.
  Without `--demo` it reads the real OS keychain. Until roadmap tasks S2-12 and S2-13 are done, approving a local
  runtime install or toggling an MCP server in demo mode can still run real commands, so do not approve those.
- To test the real desktop app from a browser (debug builds only), start it from a terminal with
  `POLYMIND_QA_BROWSER=1 cargo run -p polymind-desktop`. The app asks first; if you agree it prints its local link
  with this run's access token to that terminal once. Anyone with the link can use the app until it quits, so do not
  share it. Release builds ignore the variable.

## Where things live

- Rust crates are in `crates/`, the Tauri shell in `apps/desktop/src-tauri`, the UI in `apps/ui/ui`.
- The UI is a fork of the OpenClaw Control UI. Polymind's own screens are in `apps/ui/ui/src/polymind/<area>/`. When
  you change an upstream OpenClaw file, mark the change with a `POLYMIND:` comment and add a line to
  `apps/ui/POLYMIND_NOTES.md`, so upstream updates can be merged later.

## Text: English and Turkish

Every text a user can see needs an English and a Turkish version.

- Polymind screens keep their strings next to the code (`strings.ts` or `i18n.ts` in the area folder) as
  `[English, Turkish]` pairs.
- OpenClaw screens take Turkish from the translation memory `apps/ui/ui/src/i18n/.i18n/tr.tm.jsonl` plus Polymind's
  rows in `apps/ui/polymind/tr-overrides.json`. After adding rows, run `node polymind/apply-tr-overrides.mjs` (it merges
  them into the translation memory) and check what is still missing with `pnpm exec tsx polymind/tr-coverage.mts tr --list` (both from `apps/ui`).
- Notices that the Rust side sends into a chat are translated in `crates/pm-ui-server/src/translate.rs`.

## Rules for every change

The full rule list, including the git rules, is in [docs/AGENT_RULES.md](docs/AGENT_RULES.md). In short:

- **Licences.** Only add code or dependencies under MIT, Apache-2.0, BSD or a similarly permissive licence. If you port
  or copy code from another project, add it to [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) with a file in
  `docs/notices/`. After changing dependencies, regenerate the licence lists:
  `python3 docs/notices/inventory.py` (see the script's header for options).
- **Line endings.** `.gitattributes` keeps every file's line endings exactly as committed, and the tree has both LF and
  CRLF files. Check with `file <path>` and keep what the file already uses.
- **No telemetry**, no analytics, and no accounts, billing or pricing in the product. Providers link to their own
  sign-up and API-key pages.
- **No stubs.** A feature that is in the UI must work; do not hide or fake one that does not.
- **The user stays in control.** Actions that write files outside a project, run commands, spend a provider's quota
  without being asked, or reach the network from a tool go through the existing approval and permission checks. Do not
  add shortcuts around them. The security review in `docs/reviews/` lists the threats these checks address.
- **Secrets** go to the OS keychain through the existing secret store, never into settings files, logs or test output.

## Releases

How a version is tagged, built and published, and how the in-app updater picks it up: [docs/RELEASING.md](docs/RELEASING.md).
