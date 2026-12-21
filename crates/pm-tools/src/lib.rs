//! Built-in agent tools, risk classification and shadow-git checkpoints.

mod bash;
mod checkpoint;
pub mod env;
mod fs;
mod misc;
pub mod risk;
pub mod scope;
mod search;
pub mod ssrf;
mod util;
mod web;

use std::sync::Arc;

use pm_types::{StaticTools, Tool};
use serde::{Deserialize, Serialize};

pub use checkpoint::GitCheckpointer;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolsConfig {
    pub searxng_url: Option<String>,
    pub brave_api_key: Option<String>,
    pub tavily_api_key: Option<String>,
    /// Override shell path.
    pub shell: Option<String>,
    pub bash_timeout_secs: Option<u64>,
    /// Extra environment variable names forwarded to child processes (the bash tool otherwise gets an
    /// allow-listed environment only, see `env.rs`).
    #[serde(default)]
    pub env_passthrough: Vec<String>,
}

/// All built-in tools.
pub fn builtin_tools(cfg: ToolsConfig) -> StaticTools {
    let jobs = Arc::new(bash::JobTable::default());
    let tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(fs::ReadFile),
        Arc::new(fs::WriteFile),
        Arc::new(fs::EditFile),
        Arc::new(search::ListDir),
        Arc::new(search::Glob),
        Arc::new(search::Grep),
        Arc::new(bash::Bash::new(cfg.clone(), jobs.clone())),
        Arc::new(bash::BashOutput { jobs: jobs.clone() }),
        Arc::new(bash::KillJob { jobs }),
        Arc::new(web::WebFetch),
        Arc::new(web::WebSearch { cfg }),
        Arc::new(misc::TodoWrite { store: misc::TodoStore::default() }),
        Arc::new(misc::Screenshot),
        Arc::new(web::OpenUrl),
    ];
    StaticTools(tools)
}

/// Tools allowed in Plan (read-only) mode.
pub fn read_only_tool_names() -> &'static [&'static str] {
    // `screenshot` is deliberately absent: it captures the whole screen and sends it to the model provider.
    &["read_file", "list_dir", "glob", "grep", "web_fetch", "web_search", "todo_write", "bash_output"]
}
