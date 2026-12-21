# knowledge-work-plugins (bundled as an opt-in catalog in `skills/knowledge-work-plugins`)

- Project: knowledge-work-plugins
- Author: Anthropic
- URL: https://github.com/anthropics/knowledge-work-plugins
- Version: shallow clone of `main` (Dec 2026)
- License: Apache-2.0 (`skills/knowledge-work-plugins/LICENSE`); partner-built plugins carry their own MIT or
  Apache-2.0 `LICENSE` in `partner-built/<name>/`, a few skill folders carry their own `LICENSE.txt`.

## What is included

The plugin folders (skills, commands, `.mcp.json`) are copied unchanged, together with their license files and the
upstream `.claude-plugin/marketplace.json`. Left out: `.git`, `.github`, and `partner-built/zoom-plugin` (size).
Marketplace entries that point at other git repositories are listed in the catalog and can be installed by the user
with `git clone`; they are not bundled.

## How Polymind uses it

`crates/pm-engine/src/skills.rs` reads the plugin format (`plugin.json`, `skills/*/SKILL.md`, `commands/*.md`,
`.mcp.json`, marketplace listing). A plugin is copied to `~/.polymind/plugins/<name>` only when the user installs it.
Hooks are never executed, bundled scripts are only read, and MCP servers are started only after the user confirmed the
exact command line. No upstream code is compiled into Polymind.
