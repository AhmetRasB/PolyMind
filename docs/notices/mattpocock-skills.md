# mattpocock/skills (bundled as an opt-in catalog in `skills/mattpocock-skills`)

- Project: skills ("Skills For Real Engineers")
- Author: Matt Pocock
- URL: https://github.com/mattpocock/skills
- Version: 1.3.2 (shallow clone of `main`, Dec 2026)
- License: MIT (`skills/mattpocock-skills/LICENSE`, Copyright (c) 2026 Matt Pocock)

## What is included

`.claude-plugin/` (plugin + marketplace manifest), `skills/` (engineering, productivity, misc, in-progress folders;
only the skills listed in `plugin.json` are exposed), `LICENSE` and `README.md`, unchanged. Repository tooling
(changesets, CI, scripts) is left out.

## How Polymind uses it

Same as the other bundled collection: nothing is enabled by default; the user installs the plugin from the catalog
and can switch single skills on or off. The text of a skill is only sent to a model when the agent loads it.
