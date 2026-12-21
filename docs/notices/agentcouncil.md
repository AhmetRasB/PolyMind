# AgentCouncil (ported to Rust in `crates/pm-council`)

- Project: AgentCouncil
- Author: Zeki Galip
- URL: https://github.com/zekigalip/AgentCouncil
- Version ported: commit `8da261d`
- License: MIT

## What was ported

`crates/pm-council` is a Rust port of the complete Python source (27 files), with the same behaviour in
English and Turkish:

| Python | Rust (`pm-council`) |
|---|---|
| `config.py` (agent registry, binary discovery, timeout) | `agents.rs` |
| `agents/*.py` (8 CLI agents: build_command, parse_output, execute) | `agents.rs` |
| `orchestrator.py` (5-stage deliberation and every stage prompt) | `orchestrator.rs` |
| `execution_engine.py` (CoderPool, reviewer selection, detect_*, 5-phase pipeline) | `engine.rs` |
| `role_manager.py` (RoleConfig, role info, roles table) | `roles.rs` |
| `history_manager.py` | `history.rs` |
| `project_selector.py` | `projects.rs` |
| `ui.py` (summary card; Rich rendering is replaced by typed events) | `summary.rs`, `events.rs` |
| `i18n.py` | `i18n.rs` |
| `tests/test_model_selection.py` | `agents.rs` tests |

Changes relative to the original: Polymind models can take part as council members, progress is emitted
as typed events instead of Rich output, and every shell command of the execution pipeline (tests, UI
build, deploy) must be confirmed through an `ExecutionGate` before it runs. The interactive terminal
prompts (`prompt_toolkit` menus in `main.py`, `project_selector.py`, `role_manager.py`) are not ported;
the desktop UI replaces them.

## License text

MIT License

Copyright (c) 2026 Zeki Galip

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
