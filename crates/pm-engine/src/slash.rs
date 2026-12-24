//! Slash commands: builtins, workflows (`.polymind/workflows`, `.clinerules/workflows`,
//! `.claude/commands`) and skills.

use std::path::PathBuf;
use std::sync::Arc;

use pm_types::*;

use crate::agentloop::{LoopOutcome, RunParams};
use crate::context::{self, clip};
use crate::{Engine, RunTeamArgs, SlashCommand, TeamMode};

pub(crate) enum Slash {
    NotCommand,
    /// Continue the normal send with this text.
    Replace(String),
    /// Fully handled: this short answer is the whole reply (shown in the chat as the answer of an instant run).
    Note(NoticeLevel, String),
    /// Needs an async run.
    Action(SlashAction),
}

/// How a `/council` question is stored in the chat.
pub(crate) const COUNCIL_PREFIX: &str = "/council ";
/// Stands in front of the brief in the first message of a `/newtask` chat.
pub(crate) const HANDOFF_PREFIX: &str = "Continue the work below in this new task.\n\n";

pub(crate) enum SlashAction {
    Compact,
    NewTask,
    /// `stored`: the id of the question when it is already in the chat (answered again), else it is added.
    Council { question: String, stored: Option<String> },
    /// `stored`: as for the council.
    Team { args: RunTeamArgs, stored: Option<String> },
}

const BUILTINS: &[(&str, &str)] = &[
    ("plan", "Switch to Plan mode (read-only exploration)"),
    ("act", "Switch to Act mode (execute)"),
    ("compact", "Summarize older turns to free context (alias /smol)"),
    ("smol", "Alias of /compact"),
    ("clear", "Start fresh: open a new chat"),
    ("deep-planning", "Explore the codebase thoroughly and write an implementation plan"),
    ("newtask", "Summarize this chat into a new sub-chat"),
    ("review", "Review the uncommitted git changes"),
    ("init", "Create AGENTS.md from the codebase"),
    ("model", "Switch this chat's model: /model <alias or provider/model>"),
    ("council", "Ask several models and compare: /council <question>"),
    ("team", "Run an agent team: /team [parallel|council|pipeline|coordinator] @a @b : task"),
    ("stop", "Stop the reply that is running in this chat"),
    ("help", "List available commands"),
];

pub(crate) const DEEP_PLANNING_USAGE: &str = "Usage: /deep-planning <what you want to build or change>";
pub(crate) const COUNCIL_USAGE: &str = "Usage: /council <question>";
pub(crate) const TEAM_USAGE: &str = "Usage: /team [parallel|council|pipeline|coordinator] @agent1 @agent2 ... : task";
pub const NO_PROJECT: &str = "This chat has no project folder. Start a chat in a project folder to use";
pub const UNKNOWN_MODEL: &str = "Unknown model";
/// `/foo` that is no command, workflow or skill: "Unknown command /foo. ...".
pub const UNKNOWN_COMMAND: &str = "Unknown command /";
/// `/stop` answers: a running reply was stopped, or nothing was running.
pub const STOPPED: &str = "Stopped the running reply.";
pub const NOTHING_TO_STOP: &str = "Nothing is running in this chat.";

/// A command name for matching: lower case, and the Turkish capitals `İ` and `I` both name `i` (a Turkish keyboard
/// types `/İNİT`, and Turkish lower-casing gives `/ınıt`).
fn fold_name(name: &str) -> String {
    name.chars().filter(|c| *c != '\u{307}').flat_map(|c| if matches!(c, 'İ' | 'ı') { 'i'.to_lowercase() } else { c.to_lowercase() }).collect()
}

/// Whether a message is the `/stop` command: it stops the running reply, so it must never wait behind it.
pub fn is_stop_command(text: &str) -> bool {
    let first = text.split_whitespace().next().unwrap_or("");
    first.strip_prefix('/').is_some_and(|n| fold_name(n) == "stop")
}

/// Top-level folders of macOS and Linux a message may start with ("/tmp is full" is a message, not a command). Same
/// list as the UI's `ROOT_FOLDERS` (lib/chat/commands.ts).
const ROOT_FOLDERS: &[&str] = &[
    "Applications", "Library", "System", "Users", "Volumes", "bin", "boot", "dev", "etc", "home", "lib",
    "media", "mnt", "nix", "opt", "private", "proc", "root", "run", "sbin", "snap", "srv", "sys", "tmp",
    "usr", "var",
];

/// Whether `/name` looks like a command nobody knows (the UI's rule): letters, digits, `_` and `-` only, so a path
/// (`/usr/bin`) or a `/name:arg` form stays a message, and not a top-level folder.
fn looks_like_command(name: &str) -> bool {
    name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-')) && !ROOT_FOLDERS.contains(&name)
}

/// A few model ids close to what was typed (same provider or a shared word), for the "unknown model" answer.
fn model_suggestions(models: &[ModelInfo], typed: &str) -> String {
    let low = typed.to_lowercase();
    let provider = low.split('/').next().unwrap_or("").to_string();
    let split = |t: &str| t.split(|c: char| matches!(c, '/' | '-' | ':' | '.' | '_') || c.is_whitespace()).map(str::to_string).collect::<Vec<_>>();
    // generic words such as "model" say nothing about which model was meant
    let words: Vec<String> = split(&low).into_iter().filter(|w| w.len() >= 3 && !matches!(w.as_str(), "model" | "models" | "chat" | "latest" | "preview" | "instruct" | "free" | "beta")).collect();
    let mut picks: Vec<String> = models
        .iter()
        .filter(|m| {
            (!provider.is_empty() && m.provider.eq_ignore_ascii_case(&provider))
                || split(&m.id.to_lowercase()).iter().any(|t| words.iter().any(|w| t.starts_with(w.as_str())))
        })
        .map(|m| m.model_ref().to_string())
        .collect();
    picks.dedup();
    picks.truncate(5);
    if picks.is_empty() {
        "Use /model with an @alias, auto, or a provider/model from Settings > Accounts & models.".into()
    } else {
        format!("Did you mean: {}?", picks.join(", "))
    }
}

const DEEP_PLANNING: &str = "Do deep planning for the following task. Work in these steps and do not edit anything yet:\n\
1. Explore: read the relevant code, configs, tests and docs with read-only tools; map how the pieces fit together.\n\
2. List every file that will be affected and why.\n\
3. Ask me any clarifying questions that would change the design (ask them now, in one batch, if there are real unknowns).\n\
4. Write a detailed step-by-step implementation plan with risks, edge cases and how to verify it (tests/commands).\n\
5. End by asking me to switch to Act mode so you can implement it.\n\nTask:";

const REVIEW: &str = "Review the uncommitted changes in this repository. Run `git status` and `git diff` (and `git diff --staged`), \
read the surrounding code where needed, then report: bugs and logic errors, security issues, missing tests, risky changes, and style \
problems. Order findings by severity, reference file:line, and suggest concrete fixes. Do not modify files unless I ask.";

const INIT: &str = "Explore this codebase and create an `AGENTS.md` file at the project root that future AI agents will read first. \
Include: what the project is, directory layout, how to build/test/lint/run (exact commands you verified or found in config), \
coding conventions you observe, architecture notes, and gotchas. Keep it concise and factual; do not invent commands. \
If AGENTS.md already exists, improve it instead of replacing useful content.";

pub(crate) fn builtin_commands() -> Vec<SlashCommand> {
    BUILTINS
        .iter()
        .map(|(n, d)| SlashCommand { name: (*n).into(), description: (*d).into(), source: "builtin".into(), template: None })
        .collect()
}

pub(crate) async fn all_commands(e: &Engine, cwd: Option<PathBuf>) -> Vec<SlashCommand> {
    let mut v = builtin_commands();
    let home = e.home();
    let (c2, h2) = (cwd.clone(), home.clone());
    let wf = tokio::task::spawn_blocking(move || context::discover_workflows(c2.as_deref(), h2.as_deref())).await.unwrap_or_default();
    let (c3, h3) = (cwd, home);
    let sk = tokio::task::spawn_blocking(move || context::discover_skills(c3.as_deref(), h3.as_deref())).await.unwrap_or_default();
    for w in wf {
        if !v.iter().any(|b| b.name == w.name) {
            v.push(w);
        }
    }
    for s in sk {
        if !v.iter().any(|b| b.name.eq_ignore_ascii_case(&s.name)) {
            v.push(SlashCommand { name: s.name, description: s.description, source: "skill".into(), template: None });
        }
    }
    v
}

fn with_args(prefix: &str, args: &str) -> String {
    if args.trim().is_empty() {
        prefix.trim_end_matches("Task:").trim().to_string()
    } else {
        format!("{prefix}\n{}", args.trim())
    }
}

impl Engine {
    pub(crate) async fn interpret_slash(&self, session: &SessionMeta, text: &str) -> Slash {
        let t = text.trim_start();
        let body = &t[1..];
        if !body.chars().next().map(|c| c.is_alphabetic()).unwrap_or(false) {
            return Slash::NotCommand;
        }
        let (name, args) = match body.split_once(char::is_whitespace) {
            Some((n, a)) => (n, a.trim()),
            None => (body, ""),
        };
        let lname = fold_name(name);
        match lname.as_str() {
            "plan" | "act" => {
                let mode = if lname == "plan" { AgentMode::Plan } else { AgentMode::Act };
                if let Err(e) = self.set_mode(&session.id, mode).await {
                    return Slash::Note(NoticeLevel::Error, e.to_string());
                }
                if args.is_empty() {
                    Slash::Note(NoticeLevel::Info, format!("Switched to {} mode", lname.to_uppercase()))
                } else {
                    Slash::Replace(args.to_string())
                }
            }
            "compact" | "smol" => Slash::Action(SlashAction::Compact),
            "clear" => Slash::Note(NoticeLevel::Info, "Start a new chat to clear the context (this chat keeps its history).".into()),
            "deep-planning" => {
                if args.is_empty() {
                    Slash::Note(NoticeLevel::Info, DEEP_PLANNING_USAGE.into())
                } else {
                    Slash::Replace(with_args(DEEP_PLANNING, args))
                }
            }
            "newtask" => Slash::Action(SlashAction::NewTask),
            // both read the project folder: without one the agent could only guess
            "review" | "init" if session.cwd.is_none() => Slash::Note(NoticeLevel::Info, format!("{NO_PROJECT} /{lname}")),
            "review" => Slash::Replace(if args.is_empty() { REVIEW.to_string() } else { format!("{REVIEW}\n\nFocus: {args}") }),
            "init" => Slash::Replace(if args.is_empty() { INIT.to_string() } else { format!("{INIT}\n\nExtra instructions: {args}") }),
            "model" => {
                if args.is_empty() {
                    let al = self.config().aliases.iter().map(|a| format!("@{}", a.handle.trim_start_matches('@'))).collect::<Vec<_>>().join(", ");
                    return Slash::Note(NoticeLevel::Info, format!("Usage: /model <alias or provider/model>. Aliases: {al}"));
                }
                // back to the default (Auto unless the user changed the default model)
                let reset = matches!(args.trim_start_matches('@').to_lowercase().as_str(), "default" | "reset");
                let resolved = if reset { Ok(self.config().default_target.clone()) } else { self.resolve_target_str(args).await };
                match resolved {
                    Ok(target) => {
                        // a provider/model the catalog does not know would only fail on the next message
                        if let RouteTarget::Model { model, .. } = &target {
                            let known = self.deps.router.list_models().await;
                            if !known.is_empty() && !known.iter().any(|m| m.model_ref() == *model) {
                                return Slash::Note(NoticeLevel::Error, format!("{UNKNOWN_MODEL} '{args}'. {}", model_suggestions(&known, args)));
                            }
                        }
                        let shown = match &target {
                            RouteTarget::Model { model, .. } => model.to_string(),
                            RouteTarget::Auto { .. } if reset => "auto".to_string(),
                            _ => args.to_string(),
                        };
                        let switched = self
                            .update_session(&session.id, |s| {
                                s.target = target;
                                s.updated_at = now_ms();
                            })
                            .await;
                        match switched {
                            Ok((s, ())) => {
                                self.emit(AgentEvent::SessionUpdated { session: s });
                                Slash::Note(NoticeLevel::Info, format!("Model switched to {shown}"))
                            }
                            Err(e) => Slash::Note(NoticeLevel::Error, e.to_string()),
                        }
                    }
                    // an @alias or name nobody knows: the same coded answer as an unknown provider/model
                    Err(PmError::Invalid(m)) if m.starts_with("unknown model or alias") => {
                        let known = self.deps.router.list_models().await;
                        Slash::Note(NoticeLevel::Error, format!("{UNKNOWN_MODEL} '{args}'. {}", model_suggestions(&known, args)))
                    }
                    Err(e) => Slash::Note(NoticeLevel::Error, e.to_string()),
                }
            }
            "council" => {
                if args.is_empty() {
                    Slash::Note(NoticeLevel::Info, COUNCIL_USAGE.into())
                } else {
                    Slash::Action(SlashAction::Council { question: args.to_string(), stored: None })
                }
            }
            "team" => match parse_team(&session.id, args) {
                Ok(a) => Slash::Action(SlashAction::Team { args: a, stored: None }),
                Err(m) => Slash::Note(NoticeLevel::Info, m),
            },
            // never a model call: stop what runs in this chat, or say that nothing does (a new chat)
            "stop" => {
                let mut stopped = false;
                for r in crate::lock(&self.runs).values().filter(|r| r.session_id == session.id) {
                    r.cancel.cancel();
                    stopped = true;
                }
                Slash::Note(NoticeLevel::Info, if stopped { STOPPED } else { NOTHING_TO_STOP }.into())
            }
            "help" => {
                let cmds = all_commands(self, session.cwd.clone()).await;
                let list = cmds.iter().map(|c| format!("/{} - {}", c.name, c.description)).collect::<Vec<_>>().join("\n");
                Slash::Note(NoticeLevel::Info, format!("Commands:\n{list}"))
            }
            _ => {
                // workflows, then skills
                let (c, h) = (session.cwd.clone(), self.home());
                let found = tokio::task::spawn_blocking(move || {
                    let wf = context::discover_workflows(c.as_deref(), h.as_deref());
                    let sk = context::discover_skills(c.as_deref(), h.as_deref());
                    (wf, sk)
                })
                .await
                .unwrap_or_default();
                if let Some(w) = found.0.iter().find(|w| fold_name(&w.name) == lname) {
                    let tpl = w.template.clone().unwrap_or_default();
                    let out = if tpl.contains("$ARGUMENTS") {
                        tpl.replace("$ARGUMENTS", args)
                    } else if args.is_empty() {
                        tpl
                    } else {
                        format!("{tpl}\n\n{args}")
                    };
                    return Slash::Replace(out);
                }
                if let Some(s) = found.1.iter().find(|s| fold_name(&s.name) == lname) {
                    return Slash::Replace(format!("Use the skill `{}`: call `load_skill` with name \"{}\" first and follow its instructions.\n\n{}", s.name, s.name, args).trim().to_string());
                }
                if looks_like_command(name) {
                    // never a model call for a mistyped command
                    return Slash::Note(NoticeLevel::Info, format!("{UNKNOWN_COMMAND}{}. Type /help to see the commands.", clip(name, 60)));
                }
                Slash::NotCommand
            }
        }
    }

    pub(crate) async fn run_slash_action(self: &Arc<Self>, rp: RunParams, session: SessionMeta, action: SlashAction, turkish: bool) {
        self.emit(AgentEvent::RunStarted {
            run_id: rp.run_id.clone(),
            session_id: session.id.clone(),
            model: None,
            parent_run_id: None,
            agent: None,
            mode: session.mode,
        });
        // these two answer in this chat, so a Stop leaves its mark there
        let answers_here = matches!(action, SlashAction::Council { .. } | SlashAction::Team { .. });
        let result: Result<String, String> = match action {
            SlashAction::Compact => {
                let target = self.resolve_target(&session, &rp, None);
                match self.compact(&session.id, &target, true, &rp.cancel).await {
                    Ok(true) => Ok("Conversation compacted: older turns were summarized.".into()),
                    Ok(false) => Ok("Nothing to compact yet.".into()),
                    Err(e) => Err(format!("Compaction failed: {e}")),
                }
            }
            SlashAction::NewTask => self.new_task_from(&session, &rp, turkish).await.map_err(|e| e.to_string()),
            SlashAction::Council { question, stored } => self.slash_council(&session, &rp, &question, stored).await.map(|_| String::new()).map_err(|e| e.to_string()),
            SlashAction::Team { args, stored } => match self.run_team_inner(args, stored, rp.clone()).await {
                Ok(_) => Ok(String::new()),
                Err(e) => Err(e.to_string()),
            },
        };
        let (stop, error) = match result {
            Ok(_) if answers_here => {
                let mut out = LoopOutcome { text: String::new(), stop: StopReason::EndTurn, error: None, usage: Usage::default() };
                self.settle_stop(&rp, &mut out).await;
                (out.stop, None)
            }
            Ok(m) => {
                if !m.is_empty() {
                    self.notice(&session.id, Some(&rp.run_id), NoticeLevel::Info, m);
                }
                (if rp.cancel.is_cancelled() { StopReason::Cancelled } else { StopReason::EndTurn }, None)
            }
            // stopped by the user (or by a delete or reset of the chat): nothing failed
            Err(_) if rp.cancel.is_cancelled() => (StopReason::Cancelled, None),
            Err(e) => {
                self.notice(&session.id, Some(&rp.run_id), NoticeLevel::Error, e.clone());
                (StopReason::Error, Some(e))
            }
        };
        self.finish_run(&rp, &LoopOutcome { text: String::new(), stop, error, usage: Usage::default() });
    }

    async fn new_task_from(&self, session: &SessionMeta, rp: &RunParams, turkish: bool) -> PmResult<String> {
        let messages = self.deps.store.list_messages(&session.id).await?;
        if messages.is_empty() {
            return Ok("Nothing to carry over yet.".into());
        }
        let summary = crate::compact::load_summary(&self.deps.store, &session.id).await;
        let hist = crate::compact::build_history(&messages, summary.as_ref());
        let mut transcript = String::new();
        if let Some(s) = &summary {
            transcript.push_str(&format!("Earlier summary:\n{}\n\n", s.text));
        }
        for m in hist.iter().rev().take(30).collect::<Vec<_>>().into_iter().rev() {
            let who = match m.role {
                Role::User => "User",
                Role::Assistant => "Assistant",
                _ => "Tool",
            };
            transcript.push_str(&format!("{who}: {}\n", clip(&m.text(), 1500)));
        }
        let prompt = format!(
            "{transcript}\n\nWrite a handoff brief so a fresh agent can continue this work in a new chat: the goal, what is done, what remains, key decisions, relevant files, and the immediate next step. Be concise and concrete."
        );
        let target = self.resolve_target(session, rp, None);
        let r = self.one_shot(&target, Some("You write precise task handoff briefs.".into()), vec![Message::user_text(prompt)], &rp.cancel, "chat", Some(&session.id)).await?;
        // stopped while the last words of the brief came in: no new chat appears after a Stop
        if rp.cancel.is_cancelled() {
            return Err(PmError::Provider(ProviderError::Cancelled));
        }
        let last = messages.last().map(|m| m.id.clone());
        let child = self
            .create_session(crate::CreateSessionArgs {
                project_id: session.project_id.clone(),
                parent_id: Some(session.id.clone()),
                parent_message_id: last,
                title: Some(crate::title::continued_title(&session.title, turkish)),
                kind: Some(SessionKind::SubChat),
                target: Some(session.target.clone()),
                cwd: session.cwd.as_ref().map(|p| p.display().to_string()),
                // the same agent goes on, with its tools and its role
                agent_profile_id: session.agent_profile_id.clone(),
                ..Default::default()
            })
            .await?;
        let m = Message::user_text(format!("{HANDOFF_PREFIX}{}", r.text.trim()));
        self.deps.store.append_message(&child.id, &m).await?;
        self.emit(AgentEvent::MessageCompleted { session_id: child.id.clone(), message: m });
        Ok(format!("New task created: \"{}\". Open it from the sidebar and send a message to continue.", child.title))
    }

    async fn slash_council(self: &Arc<Self>, session: &SessionMeta, rp: &RunParams, question: &str, stored: Option<String>) -> PmResult<()> {
        let question_id = match stored {
            Some(id) => id,
            None => {
                let um = Message::user_text(format!("{COUNCIL_PREFIX}{question}"));
                self.deps.store.append_message(&session.id, &um).await?;
                let id = um.id.clone();
                self.emit(AgentEvent::MessageCompleted { session_id: session.id.clone(), message: um });
                id
            }
        };
        self.title_from_first_message(&session.id).await;
        let members = self.default_council_members().await;
        let mut answers = self.council_answers(question, members, None, &rp.cancel, Some(&session.id)).await;
        if rp.cancel.is_cancelled() {
            // only what was finished before the Stop: a stopped member did not fail
            answers.retain(|a| a.2.is_ok());
            if answers.is_empty() {
                crate::msgmeta::mark_unanswered(&*self.deps.store, &session.id, &question_id).await;
                return Err(PmError::Provider(ProviderError::Cancelled));
            }
        }
        let mut text = format!("## Council answers\n\n{}", crate::orchestrate::format_answers(&answers));
        let ok: Vec<_> = answers.iter().filter(|a| a.2.is_ok()).collect();
        let mut model = None;
        if ok.len() >= 2 && !rp.cancel.is_cancelled() {
            let target = self.resolve_target(session, rp, None);
            let prompt = format!(
                "Question: {question}\n\nSeveral models answered independently:\n\n{}\n\nSynthesize the best final answer: agree where they agree, call out meaningful disagreements, and give your recommended answer.",
                crate::orchestrate::format_answers(&answers)
            );
            if let Ok(r) = self.one_shot(&target, None, vec![Message::user_text(prompt)], &rp.cancel, "chat", Some(&session.id)).await {
                text.push_str(&format!("\n\n## Synthesis\n\n{}", r.text.trim()));
                model = r.model;
            }
        }
        let mut am = Message::assistant_text(text);
        am.model = model;
        // also a Stop during the synthesis
        if rp.cancel.is_cancelled() {
            crate::msgmeta::mark_stopped(&*self.deps.store, &session.id, &am.id).await;
        }
        self.deps.store.append_message(&session.id, &am).await?;
        self.emit(AgentEvent::MessageCompleted { session_id: session.id.clone(), message: am });
        Ok(())
    }
}

fn parse_team(session_id: &str, args: &str) -> Result<RunTeamArgs, String> {
    let usage = TEAM_USAGE;
    let mut rest = args.trim();
    let mut mode = TeamMode::Parallel;
    let first = rest.split_whitespace().next().unwrap_or("").to_lowercase();
    let m = match first.as_str() {
        "parallel" => Some(TeamMode::Parallel),
        "council" => Some(TeamMode::Council),
        "pipeline" => Some(TeamMode::Pipeline),
        "coordinator" => Some(TeamMode::Coordinator),
        _ => None,
    };
    if let Some(m) = m {
        mode = m;
        rest = rest[first.len()..].trim_start();
    }
    let mut members = Vec::new();
    loop {
        rest = rest.trim_start_matches(|c: char| c == ',' || c.is_whitespace());
        if let Some(r) = rest.strip_prefix('@') {
            let end = r.find(|c: char| c.is_whitespace() || c == ',' || c == ':').unwrap_or(r.len());
            members.push(format!("@{}", &r[..end]));
            rest = &r[end..];
        } else {
            break;
        }
    }
    let task = rest.trim_start_matches(|c: char| c == ':' || c == '-' || c.is_whitespace()).trim().to_string();
    if members.is_empty() || task.is_empty() {
        return Err(usage.into());
    }
    Ok(RunTeamArgs { session_id: session_id.into(), task, members, mode, synthesizer: None })
}
