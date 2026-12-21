# Bundled skills catalog

Skill collections that ship with Polymind. **Nothing here is switched on by default**: the Skills & plugins page
(Settings > Skills & plugins, or the Skills page) lists them, and a plugin only becomes visible to the agent after you
install it. Installing copies the plugin into `~/.polymind/plugins/<name>`; nothing in a plugin is executed (hooks are
ignored, bundled scripts are only read, `.mcp.json` servers need your explicit confirmation).

| Folder | Upstream | License |
|---|---|---|
| `knowledge-work-plugins/` | https://github.com/anthropics/knowledge-work-plugins (Anthropic; partner-built plugins keep their own LICENSE file, `zoom-plugin` is not bundled) | Apache-2.0 (partner plugins: MIT / Apache-2.0, see each folder) |
| `mattpocock-skills/` | https://github.com/mattpocock/skills (Matt Pocock) | MIT |

Files are copied unchanged from the upstream repositories (shallow clone, Dec 2026) except that repository
metadata (`.git`, `.github`, build files) and the large `zoom-plugin` were left out. See `docs/notices/` and
`THIRD_PARTY_NOTICES.md`.

A skill folder placed directly in this directory (`skills/<name>/SKILL.md`) would be always on; collections (folders with
`.claude-plugin/marketplace.json`) are the opt-in catalog.
