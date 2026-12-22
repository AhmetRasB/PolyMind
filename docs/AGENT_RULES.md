# Rules for parallel engineers (read fully before starting)

You are one of 10 engineers building Polymind in parallel, in
the repository root (Windows 11, Git Bash + PowerShell available).
Rust: in bash run `export PATH="$HOME/.cargo/bin:$PATH"` first. Node 24 + pnpm: the UI is in `apps/ui` (SolidJS),
`apps/desktop` only holds the Tauri CLI. How to build and test today: `CONTRIBUTING.md`.

1. Read `ARCHITECTURE.md` and every file in `crates/pm-types/src/` first. That is the binding contract.
2. Only create/edit files inside YOUR area. Others edit other areas at the same time.
   Never edit `crates/pm-types`, the root `Cargo.toml`, or another engineer's area. If you need a contract
   change, work around it locally and describe the change in your final report.
3. Dependencies go in your own Cargo.toml. Use `foo.workspace = true` (optionally `features = [...]`) for crates
   in root `[workspace.dependencies]`: tokio, tokio-util, futures, async-trait, serde, serde_json, thiserror,
   anyhow, tracing, reqwest 0.13 (rustls), axum 0.8, rmcp 3.16, rusqlite 0.44 (bundled), keyring 4,
   tokio-tungstenite 0.30, ignore, regex, similar, uuid. Others: `cargo add` inside your crate dir.
4. Verify with `cargo check -p <crate>` and `cargo test -p <crate>` (shared target dir: if you see
   "Blocking waiting for file lock", wait). Never `cargo clean`. Tests must not hit the network.
5. No state-changing git commands (no commit / checkout / stash / reset / clean).
6. Quality: production-grade. No `todo!()`/`unimplemented!()` in real paths, no panics on bad input,
   errors mapped to `PmError`/`ProviderError`, cross-platform paths (Windows + macOS), no blocking I/O on async
   threads (`spawn_blocking`), cancellation honoured, timeouts on network calls.
7. Open source, no billing: no credits/pricing/subscription system. Providers/tools only link to their own
   signup / API-key pages.
8. Library versions may be newer than your training data (Dec 2026: reqwest 0.13, rmcp 3.x, axum 0.8,
   Tauri 2.13, SolidJS 2, Vite 8). If an API does not compile, read the crate source
   under `~/.cargo/registry/src/*/<crate>-<version>/` or node_modules instead of guessing.
9. Keep going until your area is complete and compiles cleanly (no warnings you introduced, if feasible).
10. Final report (concise): what you built, exact public API signatures, what is incomplete, contract changes needed.
