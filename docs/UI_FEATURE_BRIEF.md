# Brief for Polymind feature engineers (UI + adapter), 2026-12-21

Polymind = open-source desktop AI workbench. UI = the OpenClaw Control UI (SolidJS, MIT) vendored and rebranded in
`apps/claw-ui` (read `apps/claw-ui/POLYMIND_NOTES.md`). The Rust core talks to it through `crates/pm-claw`
(OpenClaw gateway WS protocol; read `crates/pm-claw/README.md` and `docs/OPENCLAW_PROTOCOL.md` parts 0, 1, 5, 6).
The user LOVES this UI's look: new screens must be indistinguishable in quality and style from existing ones —
reuse existing components, layout primitives, tokens, page shells, empty/loading/error states, keyboard behaviour.
No new design system, no gradients/sparkles, no generic "AI dashboard" look. Users are Turkish: every string in EN + TR.

## Rules (in addition to docs/AGENT_RULES.md)
- Adapter: put ALL your methods in your own module `crates/pm-claw/src/methods/polymind_<area>.rs`
  (already scaffolded: `METHODS` + `dispatch`). Method names `polymind.<area>.<verb>`. Services come from
  `ctx.deps.extras` (`ClawExtras` in `src/ctx.rs`) or the core deps. Don't edit other modules of pm-claw except, if
  unavoidable, one-line additions — re-read the file immediately before editing (other engineers work in parallel).
  Events: emit through the hub as a new event name `polymind.<area>.<event>` (add it to `EVENTS` in methods/mod.rs —
  one line, re-read first). Unit/e2e tests in `crates/pm-claw/tests/<area>.rs`.
- UI: new code under `apps/claw-ui/ui/src/polymind/<area>/` (pages, components, gateway calls, i18n strings).
  Shared registry files (routes, navigation/sidebar, settings sections, i18n index) get minimal additions only,
  each marked `// POLYMIND:` — re-read immediately before each edit. Gate every new page/entry on the server
  advertising its methods (`hello.features.methods` includes them) the same way the UI gates its own features.
- i18n: follow how the UI registers locale namespaces; add an EN namespace file and the TR equivalent for your area.
- Build `pnpm build` in apps/claw-ui must pass. Run the real thing: `cargo run -p pm-claw --example claw_dev --
  apps/claw-ui/dist/control-ui --port <your own port: accounts 19101, coding 19102, council 19103, studio 19104>` and use
  the built-in browser tools (mcp__Claude_Browser__*, load with ToolSearch; open the printed URL incl. #token=) to
  click through your screens in EN and TR, light and dark; screenshot them into
  `apps/claw-ui/polymind/screenshots/<area>-*.jpg` and look at them critically. Stop your server by PID afterwards.
  The example wires `extras` = Default; extend `examples/claw_dev.rs` to construct your service (keep others' lines).
- Free models are currently rate-limited (no keys on this machine). Use fake providers in tests; for live runs a
  failing model call is acceptable — verify the UI states (running/error) render well.
- Final report: methods/events added, screens added (paths + screenshots), tests, what is not done.
