//! Default agent profiles, inserted once on first open.

use std::collections::BTreeSet;

use pm_types::*;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

const SEED_KEY: &str = "store/agents_seeded";

#[allow(clippy::too_many_arguments)] // one positional row per built-in agent in the seed table below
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

/// Ids of the built-in agents already offered once (JSON array). A built-in the user deleted stays deleted; a
/// built-in added by a later build is still inserted into an existing database.
const SEEDED_IDS_KEY: &str = "store/agents_seeded_ids";

fn kv_json(conn: &Connection, key: &str) -> PmResult<Option<String>> {
    conn.query_row("SELECT json FROM kv WHERE key = ?1", params![key], |r| r.get(0)).optional().map_err(PmError::other)
}

/// Built-ins not offered yet. Databases from before `SEEDED_IDS_KEY` existed only have the old marker: every
/// current built-in counts as offered there, so ones the user deleted are not brought back.
fn missing_builtins(conn: &Connection) -> PmResult<(Vec<AgentProfile>, BTreeSet<String>)> {
    let all = builtin_agents();
    let seeded: BTreeSet<String> = match kv_json(conn, SEEDED_IDS_KEY)? {
        Some(j) => serde_json::from_str::<Vec<String>>(&j).unwrap_or_default().into_iter().collect(),
        None if kv_json(conn, SEED_KEY)?.is_some() => all.iter().map(|a| a.id.clone()).collect(),
        None => BTreeSet::new(),
    };
    let missing = all.into_iter().filter(|a| !seeded.contains(&a.id)).collect();
    Ok((missing, seeded))
}

pub fn seed_agents(conn: &mut Connection) -> PmResult<()> {
    let (missing, _) = missing_builtins(conn)?;
    if missing.is_empty() && kv_json(conn, SEEDED_IDS_KEY)?.is_some() {
        return Ok(());
    }
    // One IMMEDIATE transaction, re-reading inside it: a crash half way must not leave a partial set marked as
    // seeded, and another process opening the same database at once must not seed (or skip) the same ids.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(PmError::other)?;
    let (missing, mut seeded) = missing_builtins(&tx)?;
    for a in missing {
        tx.execute("INSERT OR IGNORE INTO agents(id, json) VALUES (?1, ?2)", params![a.id, serde_json::to_string(&a)?])
            .map_err(PmError::other)?;
        seeded.insert(a.id);
    }
    tx.execute("INSERT OR IGNORE INTO kv(key, json) VALUES (?1, 'true')", params![SEED_KEY]).map_err(PmError::other)?;
    tx.execute(
        "INSERT INTO kv(key, json) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET json=excluded.json",
        params![SEEDED_IDS_KEY, serde_json::to_string(&seeded)?],
    )
    .map_err(PmError::other)?;
    tx.commit().map_err(PmError::other)?;
    Ok(())
}
