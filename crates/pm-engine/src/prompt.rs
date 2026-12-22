//! System prompt assembly.

use std::path::Path;

use pm_types::*;

use crate::context::{ymd, DiskContext};

pub(crate) struct PromptInput<'a> {
    pub cwd: Option<&'a Path>,
    pub mode: AgentMode,
    pub disk: &'a DiskContext,
    pub global_instructions: &'a str,
    pub profile: Option<&'a AgentProfile>,
    pub tools_enabled: bool,
    pub summary: Option<&'a str>,
    pub aliases: &'a [ModelAlias],
    pub agents: &'a [AgentProfile],
    pub extra: Option<&'a str>,
    pub depth: u32,
    pub model_label: String,
}

fn target_label(t: &RouteTarget) -> String {
    match t {
        RouteTarget::Model { model, .. } => model.to_string(),
        RouteTarget::Auto { tags } => format!("auto[{}]", tags.join(",")),
        RouteTarget::Preset { slug } => format!("@preset/{slug}"),
    }
}

/// `UTC`, `UTC+03:00`, `UTC-05:30`.
pub(crate) fn utc_offset_label(offset_s: i32) -> String {
    if offset_s == 0 {
        return "UTC".into();
    }
    let sign = if offset_s < 0 { '-' } else { '+' };
    let a = offset_s.unsigned_abs();
    format!("UTC{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
}

pub(crate) fn build_system_prompt(i: &PromptInput<'_>) -> String {
    let mut s = String::new();
    s.push_str(
        "You are Polymind, an open-source AI workbench and coding agent. You can read and edit code, run commands, \
use MCP tools and coordinate other models and sub-agents on the user's behalf. Be concise, accurate and proactive; \
prefer doing the work with tools over describing it. Never invent file contents or command output.\n",
    );
    if !i.model_label.is_empty() {
        s.push_str(&format!("You are currently running as model: {}.\n", i.model_label));
    }
    // The user's calendar date, not UTC: at 01:30 in Istanbul (UTC+3) UTC still says yesterday. The offset is
    // stated so "today"/"tomorrow" in a request are read the same way the user means them.
    let offset_s = chrono::Local::now().offset().local_minus_utc();
    let (y, m, d) = ymd(now_ms() + offset_s as i64 * 1000);
    s.push_str("\n# Environment\n");
    s.push_str(&format!("- OS: {} ({})\n", std::env::consts::OS, std::env::consts::ARCH));
    match i.cwd {
        Some(c) => s.push_str(&format!("- Working directory: {}\ncwd: {}\n", c.display(), c.display())),
        None => s.push_str("- Working directory: none (no project folder is open; file tools are unavailable or limited)\n"),
    }
    s.push_str(&format!("- Date: {y:04}-{m:02}-{d:02} ({})\n", utc_offset_label(offset_s)));
    if let Some(b) = &i.disk.git_branch {
        s.push_str(&format!("- Git branch: {b}\n"));
    }

    s.push_str("\n# Mode\n");
    match i.mode {
        AgentMode::Plan => s.push_str(
            "PLAN MODE is active. You are read-only: explore the codebase with read/search tools, gather facts, ask \
clarifying questions and produce a concrete step-by-step plan. Do NOT edit files or run state-changing commands (they \
will be refused). End your plan by asking the user to switch to Act mode so you can execute it.\n",
        ),
        AgentMode::Act => s.push_str(
            "ACT MODE is active. Execute the task: make the edits, run the commands, verify the result, and report \
what you did. Use tools until the work is done, then give a short summary.\n",
        ),
    }

    if !i.tools_enabled {
        s.push_str("\nNote: the current model has no tool-calling capability, so no tools are available this turn. Answer directly from your knowledge and the conversation; if the task needs tools, tell the user to pick a tool-capable model.\n");
    } else {
        s.push_str(
            "\n# Orchestration\nBesides regular tools you can coordinate: `ask_model` (one-shot question to another model), \
`spawn_agent` (delegate a task to a sub-agent in its own sub-chat), `run_parallel` (several sub-agents at once), \
`council` (several models answer independently), `load_skill` (read a skill's full instructions), `switch_mode`. \
When the user says things like \"ask GPT ...\" use `ask_model`. Delegate big independent subtasks to sub-agents.\n",
        );
        if i.depth >= crate::MAX_AGENT_DEPTH {
            s.push_str("You are a deeply nested sub-agent; you cannot spawn further sub-agents.\n");
        }
    }
    if i.depth > 0 {
        s.push_str("\nYou are a sub-agent working on a delegated task. Finish it and reply with a complete, self-contained final answer; it is returned to the agent that delegated it.\n");
    }

    if !i.aliases.is_empty() || !i.agents.is_empty() {
        s.push_str("\n# Known model aliases and agents\n");
        for a in i.aliases {
            s.push_str(&format!("- @{} -> {}\n", a.handle.trim_start_matches('@'), target_label(&a.target)));
        }
        for a in i.agents {
            s.push_str(&format!("- @{} (agent: {}) {}\n", a.handle.trim_start_matches('@'), a.name, a.description));
        }
    }

    if let Some(p) = i.profile {
        if !p.system_prompt.trim().is_empty() {
            s.push_str(&format!("\n# Agent profile: {}\n{}\n", p.name, p.system_prompt.trim()));
        }
    }

    if !i.global_instructions.trim().is_empty() {
        s.push_str(&format!("\n# User's global instructions\n{}\n", i.global_instructions.trim()));
    }
    if !i.disk.rules.is_empty() {
        s.push_str("\n# Project rules\nFollow these instructions from the user's rules files.\n");
        for r in &i.disk.rules {
            s.push_str(&format!("\n## {}\n{}\n", r.label, r.content));
        }
    }
    if let Some(mb) = &i.disk.memory_bank {
        s.push_str("\n# Memory bank\nPersistent project memory maintained across sessions (read it; update the files when you learn something durable).\n\n");
        s.push_str(mb);
    }
    if i.tools_enabled && !i.disk.skills.is_empty() {
        s.push_str("\n# Skills\nCall `load_skill` with the skill name to read its full instructions when relevant.\n");
        for k in i.disk.skills.iter().filter(|k| k.enabled) {
            s.push_str(&format!("- {}: {}\n", k.name, k.description));
        }
    }
    if let Some(sum) = i.summary {
        s.push_str(&format!("\n# Summary of earlier conversation\n(older turns were compacted)\n{sum}\n"));
    }
    if let Some(e) = i.extra {
        s.push_str(&format!("\n{e}\n"));
    }
    s
}
