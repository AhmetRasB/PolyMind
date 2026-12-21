# Third-party notices

## OpenClaw Control UI

- Project: OpenClaw (https://github.com/openclaw/openclaw)
- Commit: adca7a31b8de20c59ec21d8e3b9833ed89c0f7cf
- License: MIT, Copyright (c) 2026 OpenClaw Foundation (full text: `apps/ui/LICENSE.openclaw`)
- Taken: the `ui/` web app (SolidJS Control UI) plus the subset of upstream `packages/*` (gateway-client,
  gateway-protocol, llm-core, media-core, mermaid-renderer, model-catalog-core, net-policy, normalization-core,
  retry, session-url-contract, workboard-contract, plugin-package-contract), root `src/*` and `scripts/*`
  files and two `extensions/*/control-ui.presentation.json` files that the UI imports at build time.
  Copyright headers in source files are kept. Local modifications are marked `POLYMIND:` and listed in
  `apps/ui/POLYMIND_NOTES.md`.
- Location: `apps/ui/`
- Polymind branding (mark, favicons, wordmark outlines) is original Polymind artwork; the wordmark letters are outlines of Instrument Sans (SIL OFL, file `apps/ui/ui/public/fonts/instrument-sans-OFL.txt`). The About page keeps the visible upstream attribution ("Interface based on OpenClaw, MIT").

All npm dependencies of `apps/ui` keep their own licenses (see `apps/ui/node_modules/*/package.json`).

## all-uncensored-ai (MIT)
- Hardware budget / num_ctx / Modelfile logic and an opt-in community model list ported into `crates/pm-local`; credit and MIT text in `docs/notices/all-uncensored-ai.md` (upstream: https://github.com/51bodila/all-uncensored-ai).

## caveman (design reference for `crates/pm-compact`)

Token-saving ideas (terse-answer rules, recoverable tool-output compaction) after caveman by Julius Brussee, Apache-2.0, https://github.com/JuliusBrussee/caveman. Independent Rust implementation, no code copied; see `docs/notices/caveman.md`.

## knowledge-work-plugins (Apache-2.0, bundled opt-in catalog)

Anthropic's plugins for knowledge workers (skills, commands, MCP connector lists), bundled unchanged in `skills/knowledge-work-plugins` with their license files, https://github.com/anthropics/knowledge-work-plugins. Nothing is enabled by default; see `docs/notices/knowledge-work-plugins.md`.

## mattpocock/skills (MIT, bundled opt-in catalog)

Matt Pocock's engineering skills, bundled unchanged in `skills/mattpocock-skills` with the MIT license, https://github.com/mattpocock/skills. See `docs/notices/mattpocock-skills.md`.

## portable-pty 0.9.0 (MIT)

Pseudo-terminal for the Code workspace terminal (`crates/pm-ui-server`, `polymind.ide.terminal.*`), https://github.com/wezterm/wezterm (crate `portable-pty`). Linked as a normal Cargo dependency; its own transitive crates keep their licences (see `Cargo.lock`).

## CodeMirror 6, @codemirror/merge, @codemirror/search, @codemirror/language-data (MIT)

Editor, diff/merge view and find/replace of the Code workspace (`apps/ui/ui/src/polymind/ide`, loaded as a lazy chunk), https://codemirror.net, Copyright (C) Marijn Haverbeke and others. Installed as normal npm dependencies; the language packs keep their own MIT (or compatible) licences in `node_modules`.

## xterm.js and @xterm/addon-fit (MIT)

Terminal emulator of the Code workspace (lazy chunk, `apps/ui/ui/src/polymind/ide/terminal.ts`), https://xtermjs.org, Copyright (c) The xterm.js authors. Installed as normal npm dependencies.
