//! pm-compact: spend fewer tokens on the same work (important with tiny free-tier quotas).
//!
//! A Rust port of the ideas of `caveman` (Apache-2.0, <https://github.com/JuliusBrussee/caveman>):
//!
//! 1. **Terse answers** - system-prompt fragments (off/lite/full/ultra, English and Turkish): [`terse`].
//! 2. **Tool-output compaction** - logs, grep results, listings, JSON, HTML and file reads shrink before the
//!    model reads them; the original is stored and recoverable through `compact:<id>` and the
//!    `recover_output` tool: [`Compactor::compact_text`], [`Compactor::compact_tool_output`].
//! 3. **History compaction** - old tool outputs become their compact form, repeats fold:
//!    [`Compactor::prepare_history`].
//! 4. **Savings report** - [`SavingsReport`] for the usage page.
//! 5. **Config** - [`CompactConfig`] / [`CompactSettings`] with per-tier defaults.
//!
//! Safety rules, same as caveman: never touch code the model has to edit byte-exactly (file reads keep
//! kept lines verbatim and are only elided in `full` mode), never rewrite the user's own messages, fail
//! closed (an output that is not clearly smaller is sent as it was), and keep every original.

mod config;
mod engine;
mod history;
mod html;
mod json;
mod lines;
mod recover;
mod report;
mod search;
mod store;
pub mod terse;
mod tokens;

pub use config::{CompactConfig, CompactSettings, TerseLang, TerseLevel, ToolCompaction};
pub use engine::{Compacted, Compactor, ContentKind, FOOTER_PREFIX, MAX_BODY_BYTES, PERSIST_MAX_AGE};
pub use recover::{slice_lines, RecoverOutputTool, RECOVER_TOOL_NAME};
pub use report::{KindSavings, SavingsMeter, SavingsReport};
pub use store::{handle_for, parse_handle, OriginalStore, HANDLE_PREFIX};
pub use terse::{detect_lang, resolve_lang, terse_fragment, Lang};
pub use tokens::estimate_tokens;
