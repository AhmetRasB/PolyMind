# caveman (ideas ported to Rust in `crates/pm-compact`)

- Project: caveman
- Author: Julius Brussee
- URL: https://github.com/JuliusBrussee/caveman
- Version studied: shallow clone of `main` (Dec 2026, v5.1.x)
- License: Apache-2.0 (with MIT for parts older than 3.0.0)

## What was ported

`crates/pm-compact` is an independent Rust implementation of caveman's ideas. No Go source or binary
asset is copied; the prompt rules are re-written (and extended with a Turkish variant).

| caveman | Rust (`pm-compact`) |
|---|---|
| `skills/caveman`, `skills/ultracave` (voice rules: answer first, no ceremony, payload verbatim, negations and numbers never dropped, plain prose for security warnings / irreversible actions) | `terse.rs` (off / lite / full / ultra, English + Turkish) |
| `engine/compressors/log.go`, `terminal.go`, `repetition.go` (keep head/tail and error lines, strip ANSI, collapse CR redraws, collapse identical runs, elision markers) | `lines.rs` |
| `engine/compressors/searchresult.go`, listings | `search.rs` |
| `engine/compressors/json.go` (elide big arrays, keep error subtrees) | `json.rs` |
| `engine/compressors/html.go` (article extraction) | `html.rs` (regex based, smaller scope) |
| CCR store + `caveman_retrieve` (every original recoverable) | `store.rs`, `recover.rs` (`compact:<id>`, `recover_output`) |
| Old output folds, repeats fold | `history.rs` (`prepare_history`) |
| `caveman stats` | `report.rs` (`SavingsReport`) |

Not ported: the trim-2 learned relevance model, the HTTP proxy, TOON encoding, code-aware (tree-sitter)
compressors, Auto model routing, Blocks. Polymind does the equivalent steps inside its own agent loop.

## License note

caveman is Apache-2.0. pm-compact contains no caveman source, so the crate stays MIT; this file and the
line in `THIRD_PARTY_NOTICES.md` credit the design. Apache-2.0 text: https://www.apache.org/licenses/LICENSE-2.0
