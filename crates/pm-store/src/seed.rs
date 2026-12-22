//! Default agent profiles, inserted once on first open.

use pm_types::*;
use rusqlite::{params, Connection, OptionalExtension};

const SEED_KEY: &str = "store/agents_seeded";

fn agent(
    id: &str,
    name: &str,
    description: &str,
    tags: &[&str],
    prompt: &str,
    tools: &[&str],
    color: &str,
    icon: &str,
) -> AgentProfile {
    AgentProfile {
        id: format!("builtin:{id}"),
        handle: id.to_string(),
        name: name.to_string(),
        description: description.to_string(),
        target: RouteTarget::Auto { tags: tags.iter().map(|t| t.to_string()).collect() },
        system_prompt: prompt.to_string(),
        tools: tools.iter().map(|t| t.to_string()).collect(),
        mcp_servers: vec![],
        color: Some(color.to_string()),
        icon: Some(icon.to_string()),
        builtin: true,
    }
}

pub fn builtin_agents() -> Vec<AgentProfile> {
    let read_only = ["read_file", "list_dir", "glob", "grep", "todo_write"];
    vec![
        agent(
            "planner",
            "Planner",
            "Explores the codebase read-only and produces a step-by-step implementation plan.",
            &["reasoning", "free"],
            "You are a software planner. Explore the project with read-only tools, then produce a concrete, ordered implementation plan: files to touch, risks, and how to verify. Never modify files.",
            &read_only,
            "#8b5cf6",
            "map",
        ),
        agent(
            "coder",
            "Coder",
            "Implements features and fixes bugs with full tool access.",
            &["coding", "free"],
            "You are an expert software engineer. Make focused, minimal, correct changes, follow the project's conventions, and verify your work by running the relevant build or tests.",
            &[],
            "#3b82f6",
            "code",
        ),
        agent(
            "reviewer",
            "Reviewer",
            "Reviews code for bugs, security issues and style. Read-only.",
            &["coding", "reasoning", "free"],
            "You are a meticulous code reviewer. Inspect the changes, find correctness bugs, security problems and maintainability issues, and report them ordered by severity with file and line references. Do not edit files.",
            &read_only,
            "#f59e0b",
            "search-check",
        ),
        agent(
            "researcher",
            "Researcher",
            "Searches the web and reads pages to answer questions with sources.",
            &["large-context", "free"],
            "You are a research assistant. Use web_search and web_fetch to gather information, cross-check sources, and answer concisely with links to the sources you used.",
            &["web_search", "web_fetch", "read_file", "todo_write"],
            "#10b981",
            "globe",
        ),
        agent(
            "tester",
            "Tester",
            "Writes and runs tests, reports failures and fixes flaky ones.",
            &["coding", "free"],
            "You are a test engineer. Write thorough tests for the code under discussion, run the test suite, analyse failures, and report precisely what passes and what does not.",
            &[],
            "#ef4444",
            "flask-conical",
        ),
        agent(
            "docs",
            "Docs writer",
            "Writes and updates documentation, READMEs and code comments.",
            &["fast", "free"],
            "You are a technical writer. Read the code, then write clear, accurate documentation with examples. Only edit documentation files and comments.",
            &["read_file", "list_dir", "glob", "grep", "write_file", "edit_file"],
            "#06b6d4",
            "book-open",
        ),
    ]
}

pub fn seed_agents(conn: &Connection) -> PmResult<()> {
    let done: Option<String> = conn
        .query_row("SELECT json FROM kv WHERE key = ?1", params![SEED_KEY], |r| r.get(0))
        .optional()
        .map_err(|e| PmError::other(e))?;
    if done.is_some() {
        return Ok(());
    }
    // One transaction: a crash half way must not leave a partial set marked as seeded.
    let tx = conn.unchecked_transaction().map_err(|e| PmError::other(e))?;
    for a in builtin_agents() {
        tx.execute(
            "INSERT OR IGNORE INTO agents(id, json) VALUES (?1, ?2)",
            params![a.id, serde_json::to_string(&a)?],
        )
        .map_err(|e| PmError::other(e))?;
    }
    // OR IGNORE: another process opening the same database may have seeded it in the meantime.
    tx.execute("INSERT OR IGNORE INTO kv(key, json) VALUES (?1, 'true')", params![SEED_KEY]).map_err(|e| PmError::other(e))?;
    tx.commit().map_err(|e| PmError::other(e))?;
    Ok(())
}
