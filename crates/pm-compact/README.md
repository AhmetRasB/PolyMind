# pm-compact

Spend fewer tokens on the same work: Polymind runs on free model APIs with tiny daily quotas.
A Rust port of the ideas of [caveman](https://github.com/JuliusBrussee/caveman) (Apache-2.0, see
`docs/notices/caveman.md`). Depends on `pm-types` only; the engine wires it in (see below).

| Part | What | API |
|---|---|---|
| Terse answers | system-prompt fragment, levels off/lite/full/ultra, English + Turkish | `Compactor::system_with_terse`, `terse::terse_fragment` |
| Tool-output compaction | ANSI/CR/blank/duplicate clean-up, log elision keeping errors, grep grouping, listing summary, JSON/HTML shrink, file-read middle elision | `Compactor::compact_text`, `compact_tool_output` |
| Recovery | every rewritten output is stored; footer `[compact:<id> ...]`; tool `recover_output` returns all / a line range / grep matches of the original, byte-exact | `Compactor::recover_tool` |
| History | old tool outputs get a smaller budget, identical old outputs fold into a back-reference; input is never mutated (persist originals) | `Compactor::prepare_history` |
| Report | tokens before/after, per kind, recoveries, terse-prompt overhead, net saved | `Compactor::report() -> SavingsReport` |
| Config | per tier defaults: Free -> full tool compaction + `lite` terse replies, Paid/Local/Subscription -> lite; per-provider overrides | `CompactConfig`, `CompactSettings::resolve(provider_id, tier)` |

Safety rules (same spirit as caveman): the user's messages are never rewritten; file reads are never
reformatted (lite leaves them alone; full only elides the middle of huge files and keeps the rest byte-exact);
anything that is not clearly smaller (`minSavingsTokens`, `minSavingsRatio`) is sent unchanged; the output is
deterministic so provider prompt caches keep matching; originals are content-hash addressed (`compact:<16 hex>`),
bounded in memory (`storeMaxBytes`) and optionally mirrored to `persistDir`. Mirrored files older than 30 days
(`PERSIST_MAX_AGE`) are pruned on a background thread by `Compactor::from_config`; history preparation reads a
handle from the mirror when memory no longer has it (after a restart), so old outputs still shrink.

Huge outputs: the engine clips every tool output at 100 000 bytes. A body longer than `MAX_BODY_BYTES` (96 000) is
cut here instead, keeping its head and tail with a note in between, so the footer and its handle survive and the
cut part stays recoverable. This also applies in lite mode (file reads included: the note then names the exact
original lines left out, e.g. `recover_output start=1201 end=4800`).

## Terse mode and Turkish

English rules ("drop articles/connectives") do not carry over: Turkish has no articles and the things an English
terse mode may cut are carried by suffixes and particles (`-ma/-me`, `-dı/-miş`, case endings, `de/da`, `mi`).
The Turkish fragments therefore compress ceremony, hedging, recap and tool-call narration only, forbid dropping
suffixes and particles, never drop `değil/yok/asla/hiç/yalnız/hariç`, keep code/paths/errors/numbers verbatim, and
require plain full sentences for security warnings and irreversible actions. `TerseLang::Auto` picks Turkish from the
user's last message (Turkish letters / common words), otherwise English. Each fragment costs 250-480 input tokens (`lite` ~150-180, `full` ~375) **on every request**, which is why the free tier defaults to `lite` terse: `full` lost against its own output savings on short turns (measured in `pm-engine` tests). The `recover_output` tool is only offered once something in the conversation was compacted.

## Benchmarks (estimated tokens, synthetic but realistic fixtures in `tests/fixtures.rs`)

`cargo test -p pm-compact --test compact -- --nocapture` prints these tables. Tokens are `estimate_tokens`
(heuristic, about +-15% of a BPE tokenizer); every row is also asserted to be exactly recoverable.
The fixtures are repetitive by design (that is what real build/test/grep output looks like); expect less on
dense, unique text, which is passed through unchanged.

Free tier (`CompactConfig::free_tier()`, full):

| fixture | before | after | saved |
|---|---:|---:|---:|
| cargo build log (180 crates, 1 error) | 2793 | 481 | 83% |
| npm install log (360 lines) | 11061 | 1214 | 89% |
| cargo test log (520 tests, 1 fail) | 9524 | 350 | 96% |
| ANSI progress + health log | 5566 | 636 | 89% |
| grep results (400 hits, 40 files) | 21200 | 1566 | 93% |
| pretty JSON API (250 items) | 18533 | 308 | 98% |
| minified JSON log (600 rows) | 17403 | 225 | 99% |
| HTML docs page | 5723 | 461 | 92% |
| file listing (830 paths) | 16250 | 341 | 98% |
| source file read (400 fns) | 35200 | 2091 | 94% |
| **total** | 143253 | 7673 | 95% |

Lite (`CompactConfig::gentle()`, paid/local): build/npm/test logs 0% (no elision in lite; only ANSI, CR, blank
runs, exact repeats), ANSI log 42%, grep 26%, pretty JSON 27% (minify), minified JSON 0%, HTML 92%, listing 69% (lite only folds the shared directory prefix; every name stays), file read 0%.

## Wiring into pm-engine

See the final report of the engineer who built this crate, or the section "Wiring" in `docs/notices/caveman.md`'s
companion notes. Summary: build one `Arc<Compactor>` in `EngineDeps`, register `compactor.recover_tool()` in
`build_tools`, call `compactor.prepare_history(&cfg, history)` after `build_history`, append the terse fragment to
the system prompt, surface `compactor.report()` on the usage page.
