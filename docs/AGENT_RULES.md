# Engineering rules for agents and contributors

Read [AGENTS.md](../AGENTS.md) first, then this file, then the task you picked in [ROADMAP.md](ROADMAP.md). Several
agents may work in the same tree at the same time, each in its own area. How to build and test is also in
[CONTRIBUTING.md](../CONTRIBUTING.md); the architecture is in [ARCHITECTURE.md](../ARCHITECTURE.md).

Setup: Rust (rustup, stable), Node 24 and pnpm 11 on macOS, Linux or Windows. On macOS also the Xcode Command Line
Tools. CI runs on Linux (Ubuntu) and needs the WebKitGTK libraries listed in `.github/workflows/ci.yml`.

## Hard rules

These are never negotiable. The short form is in AGENTS.md.

1. **No money in the product.** No billing, pricing, credits or paid-plan UI or wording. Token, request and latency
   counts are fine. Providers are only linked to their own sign-up and API-key pages.
2. **Only official access.** No unofficial or reverse-engineered free proxies, no reuse of other apps' logins, no
   shared keys.
3. **Licences.** Reuse code only from MIT, Apache-2.0 or BSD projects, and add the notice to
   `THIRD_PARTY_NOTICES.md` (with a file in `docs/notices/`). GPL, AGPL, custom-licence and closed projects are idea
   sources only.
4. **Secrets.** Never type, print or log API keys, passwords or tokens. Secrets go to the OS keychain through the
   existing secret store, never into settings files, logs or test output. Real-provider runs use keys the owner
   already stored, and only when the owner approves the run.
5. **Private data.** Never write personal data, account ids, e-mail addresses or provider error bodies into the
   repository, commit messages or logs. Never name any employer or private company of the owner.
6. **Your files only.** Edit only the files your task names (plus tests). Ask before changing `crates/pm-types` (the
   shared contract) or the root `Cargo.toml`. If you need a contract change, describe it in your report instead.
7. **Git.** No destructive git commands (`reset --hard`, `clean`, `checkout -- <path>` over others' work, `stash`,
   history rewrites). Never force-push. Pushing and publishing releases need the owner's approval every time. Commit
   only if the owner allowed commits for your session, with the identity the owner configured. Before a push, run
   `sh scripts/prepush-check.sh`.
8. **The user stays in control.** An approval that times out is a deny. No telemetry. Every download or install is
   previewed and approved. Actions that write outside a project, run commands, use a provider's quota without being
   asked, or reach the network from a tool go through the existing approval and permission checks.
9. **Language.** Plain, short English in docs and code comments. Every text a user can see exists in English and
   Turkish (see CONTRIBUTING.md, "Text: English and Turkish").

## Working rules

1. **Contract.** Read `crates/pm-types/src/` before you change code that crosses crates. Additive changes only
   (a new optional field with `#[serde(default)]`), and only after the owner agreed.
2. **Dependencies.** Add them to your crate's own `Cargo.toml`. Use `foo.workspace = true` for crates listed in the
   root `[workspace.dependencies]`. Library versions may be newer than your training data (Tauri 2, SolidJS 2,
   Vite 8, reqwest 0.13, axum 0.8, rmcp 3); if an API does not compile, read the crate source under
   `~/.cargo/registry/src/` or `node_modules` instead of guessing.
3. **Build and test.** Run the narrowest check first, then what CI runs (next section). The Cargo target directory
   is shared: never run `cargo clean`, and if you see "Blocking waiting for file lock", wait.
4. **Tests.** Every fix gets a test where practical. Tests must not hit the network, real providers, the real OS
   keychain or programs on the machine's `PATH`. Do not use fixed sleeps that a slow CI machine breaks; wait for the
   result instead. A test that undoes a safety check to see it fail follows the same rule: it calls only the check, or
   uses a program that does not exist or a loopback address.
5. **Cross-platform.** Paths and processes must work on macOS, Windows and Linux. CI runs clippy on Linux with
   `-D warnings`, so code or imports used only under `cfg(target_os = "macos")` must be gated the same way.
6. **Quality.** No `todo!()` or `unimplemented!()` in real paths, no panics on bad input, errors mapped to
   `PmError` / `ProviderError`, no blocking I/O on async threads (`spawn_blocking`), cancellation honoured, timeouts
   on network calls.
7. **No stubs.** A feature that is in the UI must work; do not fake one that does not.
8. **Line endings.** The tree has both LF and CRLF files. Check with `file <path>` and keep what the file uses.
9. **UI (SolidJS 2).** Signal writes are batched: guard double-submit with a plain variable, use `setX(prev => ...)`
   when the new value depends on the old one, and call `flush()` from `solid-js` in tests.
10. **Demo server.** Use `--demo` for clicking through the UI, never the server without it. In demo mode local runtime
    installs and MCP servers start no program and open no connection (S2-12, S2-13).

## Commands (match CI)

```sh
mkdir -p apps/ui/dist/control-ui                              # the desktop crate bundles the UI; an empty folder is enough for tests
cargo test --workspace --locked --no-fail-fast                # Rust tests
cargo clippy --workspace --all-targets --locked -- -D warnings
sh scripts/check-release-version.sh "v$(node -p "require('./apps/desktop/src-tauri/tauri.conf.json').version")"
sh scripts/prepush-check.test.sh                               # tests of the pre-push script
cd apps/ui && pnpm install --frozen-lockfile
cd apps/ui/ui && npx --yes vitest@5.1.2 run                    # UI unit tests (vitest is not a dependency)
cd apps/ui && pnpm test:remote                                 # phone client unit tests
cd apps/ui && pnpm build && pnpm build:remote                  # both UI bundles
```

For one crate: `cargo test -p <crate>` and `cargo clippy -p <crate> --all-targets --locked -- -D warnings`.

## Final report

When you may not commit, end with: what you changed (files), the roadmap ids you finished with their evidence in the
commit-message form from AGENTS.md, what is incomplete, and any contract change you need.
