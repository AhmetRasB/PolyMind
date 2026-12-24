//! Orchestration: model-facing tools (ask_model, spawn_agent, run_parallel, council, load_skill,
//! switch_mode), sub-agents, compare fan-out and agent teams.

use std::future::Future;
use std::sync::{Arc, Mutex, Weak};

use pm_types::*;
use serde_json::{json, Value};

use crate::agentloop::{EvCtx, LoopOutcome, RunParams};
use crate::context::clip;
use crate::{lock, Engine, RunTeamArgs, TeamMode, MAX_AGENT_DEPTH};

pub(crate) type Answer = (String, Option<ModelRef>, Result<String, String>);

pub(crate) fn format_answers(answers: &[Answer]) -> String {
    answers
        .iter()
        .map(|(label, model, r)| {
            let who = match model {
                Some(m) => format!("{label} ({m})"),
                None => label.clone(),
            };
            match r {
                Ok(t) => format!("### {who}\n{}\n", t.trim()),
                Err(e) => format!("### {who}\n[failed: {e}]\n"),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) struct ChildSpec {
    pub task: String,
    pub target: RouteTarget,
    pub profile: Option<AgentProfile>,
    pub tools: Option<Vec<String>>,
    pub kind: SessionKind,
    pub extra_system: Option<String>,
    pub label: String,
}

/// How a team task is stored in the chat: `[Team: <mode>] <task>`.
const TEAM_PREFIX: &str = "[Team: ";
/// Message fact (see [`crate::msgmeta`]) of a team task: the [`RunTeamArgs`] it was given to, without the task (that is
/// the text of the message), so a retry asks the same team.
const TEAM_FACT: &str = "team";

type BeforeChildRun = Arc<dyn Fn(String) -> futures::future::BoxFuture<'static, PmResult<()>> + Send + Sync>;

/// What each engine's host does before a child chat runs (see [`Engine::set_before_child_run`]).
static BEFORE_CHILD_RUN: Hooks = Mutex::new(Vec::new());
/// The same for a chat that goes on without a window (see [`Engine::set_before_continued_run`]).
static BEFORE_CONTINUED_RUN: Hooks = Mutex::new(Vec::new());
type Hooks = Mutex<Vec<(Weak<Engine>, BeforeChildRun)>>;

struct Member {
    label: String,
    target: RouteTarget,
    profile: Option<AgentProfile>,
}

impl Engine {
    // ------------------------------------------------------------ children

    /// `hook` gets the id of every chat a sub-agent or team member was just given, and is waited for before the first run
    /// there: the place to put a role's rules on it. When it fails the sub-agent does not run. A second call replaces the
    /// first. The hook must not keep the engine alive (hold a `Weak` in it), and must not wait for a run to end.
    pub fn set_before_child_run<F, Fut>(&self, hook: F)
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = PmResult<()>> + Send + 'static,
    {
        self.set_hook(&BEFORE_CHILD_RUN, Arc::new(move |id| Box::pin(hook(id))));
    }

    /// Like [`Engine::set_before_child_run`], for a chat that is already there and that an automation goes on with
    /// ([`Engine::run_headless_outcome_reporting`]). When it fails nothing is added to the chat and nothing runs.
    pub fn set_before_continued_run<F, Fut>(&self, hook: F)
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = PmResult<()>> + Send + 'static,
    {
        self.set_hook(&BEFORE_CONTINUED_RUN, Arc::new(move |id| Box::pin(hook(id))));
    }

    fn set_hook(&self, hooks: &Hooks, hook: BeforeChildRun) {
        let mut all = lock(hooks);
        all.retain(|(e, _)| e.strong_count() > 0 && !e.ptr_eq(&self.me));
        all.push((self.me.clone(), hook));
    }

    fn hook_of(&self, hooks: &Hooks) -> Option<BeforeChildRun> {
        lock(hooks).iter().find(|(e, _)| e.ptr_eq(&self.me)).map(|(_, h)| h.clone())
    }

    pub(crate) async fn before_continued_run(&self, id: &str) -> PmResult<()> {
        match self.hook_of(&BEFORE_CONTINUED_RUN) {
            // (a task of its own: it may be in the middle of a change when the caller goes away)
            Some(hook) => tokio::spawn(hook(id.to_string())).await.unwrap_or_else(|e| Err(PmError::Other(e.to_string()))),
            None => Ok(()),
        }
    }

    /// Wait for the host's hook, if there is one. A Stop ends the wait, not the hook: it may be in the middle of a change.
    async fn before_child_run(&self, child: &str, cancel: &CancellationToken) -> PmResult<()> {
        let Some(hook) = self.hook_of(&BEFORE_CHILD_RUN) else { return Ok(()) };
        let done = tokio::spawn(hook(child.to_string()));
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(PmError::Provider(ProviderError::Cancelled)),
            r = done => r
                .unwrap_or_else(|e| Err(PmError::Other(e.to_string())))
                .map_err(|e| PmError::Other(format!("the sub-agent was not started, the rules of its chat could not be checked: {e}"))),
        }
    }

    /// Run `spec` in a new child session (full agent loop) and wait for it.
    pub(crate) async fn run_child(
        self: &Arc<Self>,
        parent: &SessionMeta,
        parent_run_id: &str,
        parent_depth: u32,
        headless: bool,
        cancel: &CancellationToken,
        spec: ChildSpec,
    ) -> PmResult<(String, LoopOutcome)> {
        if parent_depth >= MAX_AGENT_DEPTH {
            return Err(PmError::Invalid(format!("maximum sub-agent depth ({MAX_AGENT_DEPTH}) reached")));
        }
        let last = self.deps.store.list_messages(&parent.id).await.ok().and_then(|m| m.last().map(|x| x.id.clone()));
        let child = self
            .create_session(crate::CreateSessionArgs {
                project_id: parent.project_id.clone(),
                parent_id: Some(parent.id.clone()),
                parent_message_id: last,
                // a task that shows a sign of a secret is not in the name of the chat
                title: Some(crate::safe_title(&spec.task).map_or_else(|| spec.label.clone(), |t| format!("{}: {t}", spec.label))),
                kind: Some(spec.kind),
                target: Some(spec.target.clone()),
                agent_profile_id: spec.profile.as_ref().map(|p| p.id.clone()),
                cwd: parent.cwd.as_ref().map(|p| p.display().to_string()),
                ..Default::default()
            })
            .await?;
        let um = Message::user_text(spec.task.clone());
        self.deps.store.append_message(&child.id, &um).await?;
        self.emit(AgentEvent::MessageCompleted { session_id: child.id.clone(), message: um });
        self.before_child_run(&child.id, cancel).await?;

        let child_run = new_id();
        let ccancel = cancel.child_token();
        let mut rp = RunParams::new(child_run.clone(), child.id.clone(), ccancel.clone());
        rp.parent_run_id = Some(parent_run_id.to_string());
        rp.depth = parent_depth + 1;
        rp.target_override = Some(spec.target.clone());
        rp.profile = spec.profile.clone();
        rp.tool_allow = spec.tools.clone();
        rp.headless = headless;
        rp.extra_system = spec.extra_system.clone();
        rp.agent_label = Some(spec.label.clone());
        self.register_run(&child_run, &child, rp.depth, &ccancel, headless);
        if headless {
            // sub-agents of a headless run keep the parent's restricted policy
            let p = lock(&self.headless_policy).get(parent_run_id).cloned().unwrap_or_else(crate::headless_default_policy);
            lock(&self.headless_policy).insert(child_run.clone(), p);
        }
        self.emit(AgentEvent::SubAgentSpawned {
            parent_run_id: parent_run_id.to_string(),
            parent_session_id: parent.id.clone(),
            child_session_id: child.id.clone(),
            child_run_id: child_run,
            agent: spec.label.clone(),
            model: match &spec.target {
                RouteTarget::Model { model, .. } => Some(model.clone()),
                _ => None,
            },
            task: clip(&spec.task, 500),
        });
        let child_run_key = rp.run_id.clone();
        let out = self.run_agent(rp).await;
        lock(&self.headless_policy).remove(&child_run_key);
        Ok((child.id, out))
    }

    pub(crate) async fn spawn_sub_agent(
        self: &Arc<Self>,
        ctx: &ToolContext,
        task: &str,
        agent: Option<&str>,
        model: Option<&str>,
        tools: Option<Vec<String>>,
    ) -> ToolOutput {
        let info = lock(&self.runs).get(&ctx.run_id).cloned();
        let Some(info) = info else { return ToolOutput::err("parent run not found") };
        if info.depth >= MAX_AGENT_DEPTH {
            return ToolOutput::err(format!("Maximum sub-agent depth ({MAX_AGENT_DEPTH}) reached; do this task yourself."));
        }
        let parent = match self.load_session(&ctx.session_id).await {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e.to_string()),
        };
        let profile = match agent.filter(|a| !a.trim().is_empty()) {
            Some(a) => match self.find_profile(a).await {
                Some(p) => Some(p),
                None => return ToolOutput::err(format!("unknown agent '{a}'")),
            },
            None => None,
        };
        let target = match model.filter(|m| !m.trim().is_empty()) {
            Some(m) => match self.resolve_target_str(m).await {
                Ok(t) => t,
                Err(e) => return ToolOutput::err(e.to_string()),
            },
            None => profile.as_ref().map(|p| p.target.clone()).unwrap_or(info.target.clone()),
        };
        let label = profile.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| "sub-agent".into());
        let spec = ChildSpec { task: task.to_string(), target, profile, tools, kind: SessionKind::SubAgent, extra_system: None, label };
        match self.run_child(&parent, &ctx.run_id, info.depth, info.headless, &ctx.cancel, spec).await {
            Ok((sid, out)) => {
                let meta = json!({ "childSessionId": sid });
                match out.error {
                    Some(e) if out.text.is_empty() => ToolOutput::err(format!("Sub-agent failed: {e}")).with_meta(meta),
                    Some(e) => ToolOutput::ok(format!("{}\n\n[sub-agent ended with error: {e}]", out.text)).with_meta(meta),
                    None if out.text.is_empty() => ToolOutput::ok("(sub-agent finished without a text answer)").with_meta(meta),
                    None => ToolOutput::ok(out.text).with_meta(meta),
                }
            }
            Err(e) => ToolOutput::err(e.to_string()),
        }
    }

    // ------------------------------------------------------------ council

    pub(crate) async fn default_council_members(&self) -> Vec<(String, RouteTarget)> {
        let cfg = self.config();
        let mut out: Vec<(String, RouteTarget)> = Vec::new();
        let take = |only_models: bool, out: &mut Vec<(String, RouteTarget)>| {
            for a in &cfg.aliases {
                if out.len() >= 4 {
                    break;
                }
                let h = a.handle.trim_start_matches('@').to_string();
                if matches!(h.as_str(), "local" | "free" | "auto") {
                    continue;
                }
                if only_models && !matches!(a.target, RouteTarget::Model { .. }) {
                    continue;
                }
                if !out.iter().any(|(_, t)| t == &a.target) {
                    out.push((h, a.target.clone()));
                }
            }
        };
        take(true, &mut out);
        if out.len() < 2 {
            take(false, &mut out);
        }
        if out.len() < 2 {
            out = vec![
                ("free-a".into(), RouteTarget::Auto { tags: vec!["free".into()] }),
                ("free-b".into(), RouteTarget::Auto { tags: vec!["free".into(), "fast".into()] }),
            ];
        }
        out
    }

    /// Ask each member independently (tool-less, concurrent).
    pub(crate) async fn council_answers(
        &self,
        question: &str,
        members: Vec<(String, RouteTarget)>,
        context: Option<String>,
        cancel: &CancellationToken,
        session_id: Option<&str>,
    ) -> Vec<Answer> {
        let prompt = match context {
            Some(c) => format!("Conversation context:\n{c}\n\nQuestion:\n{question}"),
            None => question.to_string(),
        };
        let futs = members.into_iter().map(|(label, target)| {
            let prompt = prompt.clone();
            async move {
                let sys = Some("You are one member of a panel of AI models answering independently. Give your best, complete answer. Be direct and concrete.".to_string());
                match self.one_shot(&target, sys, vec![Message::user_text(prompt)], cancel, "agent", session_id).await {
                    Ok(r) => (label, r.model, Ok(r.text)),
                    Err(e) => (label, None, Err(e.to_string())),
                }
            }
        });
        futures::future::join_all(futs).await
    }

    async fn context_digest(&self, session_id: &str) -> Option<String> {
        let msgs = self.deps.store.list_messages(session_id).await.ok()?;
        let mut lines = Vec::new();
        for m in msgs.iter().rev().take(20).collect::<Vec<_>>().into_iter().rev() {
            let t = m.text();
            if t.trim().is_empty() {
                continue;
            }
            let who = if m.role == Role::User { "User" } else { "Assistant" };
            lines.push(format!("{who}: {}", clip(&t, 1500)));
        }
        if lines.is_empty() {
            None
        } else {
            Some(lines.join("\n"))
        }
    }

    // ------------------------------------------------------------ compare fan-out

    pub(crate) async fn run_fanout(self: &Arc<Self>, rp: RunParams, session: SessionMeta, targets: Vec<crate::FanTarget>) {
        let first = targets.first().and_then(|t| match &t.0 {
            RouteTarget::Model { model, .. } => Some(model.clone()),
            _ => None,
        });
        self.emit(AgentEvent::RunStarted {
            run_id: rp.run_id.clone(),
            session_id: session.id.clone(),
            model: first,
            parent_run_id: None,
            agent: None,
            mode: session.mode,
        });
        // A new chat that starts with "@a @b ..." gets a title like any other chat.
        self.title_from_first_message(&session.id).await;
        let msgs = self.deps.store.list_messages(&session.id).await.unwrap_or_default();
        let futs = targets.into_iter().map(|(t, p, label)| self.fanout_one(&rp, &session, &msgs, t, p, label));
        let outs = futures::future::join_all(futs).await;
        let ok: Vec<&String> = outs.iter().filter_map(|o| o.as_ref().ok()).collect();
        let mut outcome = if rp.cancel.is_cancelled() {
            LoopOutcome { text: String::new(), stop: StopReason::Cancelled, error: None, usage: Usage::default() }
        } else if ok.is_empty() {
            let e = outs.iter().filter_map(|o| o.as_ref().err()).cloned().collect::<Vec<_>>().join("; ");
            LoopOutcome::error(if e.is_empty() { "no model answered".to_string() } else { e })
        } else {
            LoopOutcome { text: ok.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n\n"), stop: StopReason::EndTurn, error: None, usage: Usage::default() }
        };
        self.settle_stop(&rp, &mut outcome).await;
        self.finish_run(&rp, &outcome);
    }

    async fn fanout_one(
        &self,
        rp: &RunParams,
        session: &SessionMeta,
        msgs: &[Message],
        target: RouteTarget,
        profile: Option<AgentProfile>,
        label: String,
    ) -> Result<String, String> {
        let want = match &target {
            RouteTarget::Model { model, .. } => Some(model.clone()),
            _ => None,
        };
        let mine: Vec<Message> = msgs
            .iter()
            .filter(|m| match m.role {
                Role::User => true,
                Role::Assistant => m.agent.as_deref() == Some(label.as_str()) || (want.is_some() && m.model == want),
                _ => false,
            })
            .map(|m| {
                let mut c = m.clone();
                c.parts.retain(|p| matches!(p, ContentPart::Text { .. } | ContentPart::File { .. } | ContentPart::Image { .. }));
                c
            })
            .filter(|m| !m.parts.is_empty())
            .collect();
        let history = crate::compact::sanitize(&mine);
        let cfg = self.config();
        let mut system = String::from("You are Polymind. Several AI models are answering the same user prompt side by side; answer on your own, concisely and accurately.");
        if let Some(p) = &profile {
            if !p.system_prompt.trim().is_empty() {
                system.push_str(&format!("\n\n{}", p.system_prompt.trim()));
            }
        }
        if !cfg.global_instructions.trim().is_empty() {
            system.push_str(&format!("\n\n# User's global instructions\n{}", cfg.global_instructions.trim()));
        }
        let req = ChatRequest {
            model: want.as_ref().map(|m| m.model.clone()).unwrap_or_default(),
            system: Some(system),
            messages: history,
            ..Default::default()
        };
        let message_id = new_id();
        let prefs = self.routing_for(session);
        let res = self
            .stream_turn(Some(EvCtx { run_id: &rp.run_id, session_id: &session.id, message_id: &message_id }), &target, &prefs, req, &rp.cancel)
            .await;
        let used = res.model.clone().or(want).unwrap_or_else(crate::agentloop::auto_model_ref);
        if res.model.is_some() || res.usage.is_some() {
            let usage = res.usage.unwrap_or(Usage { input_tokens: 0, output_tokens: (res.text.len() as u64).div_ceil(4), ..Default::default() });
            self.record_turn_usage(rp, session, &used, &usage, &res, false).await;
        }
        if !res.text.is_empty() {
            let mut m = Message::new(Role::Assistant, vec![ContentPart::text(res.text.clone())]);
            m.id = message_id;
            m.model = Some(used);
            m.agent = Some(label.clone());
            if res.cancelled {
                crate::msgmeta::mark_stopped(&*self.deps.store, &session.id, &m.id).await;
            }
            if self.deps.store.append_message(&session.id, &m).await.is_ok() {
                self.emit(AgentEvent::MessageCompleted { session_id: session.id.clone(), message: m });
            }
        }
        if res.cancelled {
            return Err("cancelled".into());
        }
        match res.error {
            Some(e) if res.text.is_empty() => {
                self.notice(&session.id, Some(&rp.run_id), NoticeLevel::Warn, format!("{label}: {e}"));
                Err(format!("{label}: {e}"))
            }
            _ => Ok(format!("{label}: {}", res.text)),
        }
    }

    // ------------------------------------------------------------ teams

    pub async fn run_team(self: &Arc<Self>, args: RunTeamArgs) -> PmResult<String> {
        let session = self.load_session(&args.session_id).await?;
        let run_id = new_id();
        let cancel = CancellationToken::new();
        self.register_run(&run_id, &session, 0, &cancel, false);
        let rp = RunParams::new(run_id.clone(), session.id.clone(), cancel);
        let e = self.clone();
        tokio::spawn(async move {
            e.emit(AgentEvent::RunStarted {
                run_id: rp.run_id.clone(),
                session_id: rp.session_id.clone(),
                model: None,
                parent_run_id: None,
                agent: Some("team".into()),
                mode: session.mode,
            });
            let out = match e.run_team_inner(args, None, rp.clone()).await {
                Ok(t) => {
                    let mut out = LoopOutcome { text: t, stop: StopReason::EndTurn, error: None, usage: Usage::default() };
                    e.settle_stop(&rp, &mut out).await;
                    out
                }
                Err(_) if rp.cancel.is_cancelled() => LoopOutcome { text: String::new(), stop: StopReason::Cancelled, error: None, usage: Usage::default() },
                Err(err) => LoopOutcome::error(err.to_string()),
            };
            e.finish_run(&rp, &out);
        });
        Ok(run_id)
    }

    async fn resolve_member(&self, s: &str) -> PmResult<Member> {
        let raw = s.trim();
        if let Some(rest) = raw.strip_prefix("model:") {
            let t = self.resolve_target_str(rest).await?;
            return Ok(Member { label: rest.trim().to_string(), target: t, profile: None });
        }
        if let Some(p) = self.find_profile(raw).await {
            return Ok(Member { label: p.handle.trim_start_matches('@').to_string(), target: p.target.clone(), profile: Some(p) });
        }
        let t = self.resolve_target_str(raw).await.map_err(|_| PmError::Invalid(format!("unknown team member '{raw}'")))?;
        Ok(Member { label: raw.trim_start_matches('@').to_string(), target: t, profile: None })
    }

    /// The team that answers the stored message `m` when it is retried: the members, mode and synthesizer it was first
    /// given to. `None` when it is no team task, or one stored before teams were remembered. An error when a member no
    /// longer exists.
    pub(crate) async fn stored_team(&self, session_id: &str, m: &Message) -> PmResult<Option<RunTeamArgs>> {
        let args = self.stored_team_args(session_id, m).await;
        for member in args.iter().flat_map(|a| &a.members) {
            self.resolve_member(member).await?;
        }
        Ok(args)
    }

    /// The first member of the team of the stored message `m` that no longer exists, as the user typed it. `None` when
    /// everyone can be asked, or when [`Engine::regenerate`] would not ask a team. For callers that remove messages
    /// before they call it.
    pub async fn missing_team_member(&self, session_id: &str, m: &Message) -> PmResult<Option<String>> {
        let args = self.stored_team_args(session_id, m).await;
        for member in args.iter().flat_map(|a| &a.members) {
            match self.resolve_member(member).await {
                Ok(_) => {}
                Err(PmError::Invalid(_)) => return Ok(Some(member.trim().trim_start_matches("model:").to_string())),
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }

    /// True when `m` is a team task without a record of its team (stored before teams were remembered):
    /// [`Engine::regenerate`] asks the chat's own model then, and the user should be told.
    pub async fn team_is_unknown(&self, session_id: &str, m: &Message) -> bool {
        let text = m.text();
        let mode = text.strip_prefix(TEAM_PREFIX).and_then(|t| t.split_once("] ")).map(|(mode, _)| mode);
        let is_task = mode.is_some_and(|mode| serde_json::from_value::<TeamMode>(json!(mode)).is_ok());
        is_task && self.stored_team_args(session_id, m).await.is_none()
    }

    /// The team stored beside the message `m`, whether its members still exist or not.
    async fn stored_team_args(&self, session_id: &str, m: &Message) -> Option<RunTeamArgs> {
        let text = m.text();
        let (_, task) = text.strip_prefix(TEAM_PREFIX).and_then(|t| t.split_once("] "))?;
        let facts = crate::msgmeta::load_session(&*self.deps.store, session_id).await;
        let team = facts.get(&m.id)?.get(TEAM_FACT)?;
        let mut args = serde_json::from_value::<RunTeamArgs>(team.clone()).ok()?;
        // a fork copies the fact of the parent chat
        args.session_id = session_id.to_string();
        args.task = task.to_string();
        Some(args)
    }

    /// `stored`: the id of the task when it is already in the chat (answered again), else it is added.
    pub(crate) async fn run_team_inner(self: &Arc<Self>, args: RunTeamArgs, stored: Option<String>, rp: RunParams) -> PmResult<String> {
        let parent = self.load_session(&args.session_id).await?;
        let mut members = Vec::new();
        for m in &args.members {
            members.push(self.resolve_member(m).await?);
        }
        if members.is_empty() {
            return Err(PmError::Invalid("a team needs at least one member".into()));
        }
        let mode_name = format!("{:?}", args.mode).to_lowercase();
        let task_id = match stored {
            Some(id) => id,
            None => {
                let um = Message::user_text(format!("{TEAM_PREFIX}{mode_name}] {}", args.task));
                let team = RunTeamArgs { task: String::new(), ..args.clone() };
                crate::msgmeta::put(&*self.deps.store, &parent.id, &um.id, TEAM_FACT, json!(team)).await;
                self.deps.store.append_message(&parent.id, &um).await?;
                let id = um.id.clone();
                self.title_from_first_message(&parent.id).await;
                self.emit(AgentEvent::MessageCompleted { session_id: parent.id.clone(), message: um });
                id
            }
        };

        let run_member = |m: &Member, task: String, extra: Option<String>| {
            let spec = ChildSpec {
                task,
                target: m.target.clone(),
                profile: m.profile.clone(),
                tools: None,
                kind: SessionKind::Team,
                extra_system: extra,
                label: m.label.clone(),
            };
            let parent = parent.clone();
            let rp = rp.clone();
            let e = self.clone();
            async move {
                match e.run_child(&parent, &rp.run_id, rp.depth, rp.headless, &rp.cancel, spec).await {
                    Ok((sid, out)) => match out.error {
                        Some(err) if out.text.is_empty() => (sid, Err(err)),
                        _ => (sid, Ok(out.text)),
                    },
                    Err(err) => (String::new(), Err(err.to_string())),
                }
            }
        };

        // after a Stop: only what was finished. A stopped member did not fail, and an empty answer says nothing.
        let drop_stopped = |sections: &mut Vec<Answer>| {
            if rp.cancel.is_cancelled() {
                sections.retain(|s| s.2.as_ref().is_ok_and(|t| !t.trim().is_empty()));
            }
        };
        let mut sections: Vec<Answer> = Vec::new();
        let final_text: String = match args.mode {
            TeamMode::Parallel | TeamMode::Council => {
                let futs = members.iter().map(|m| run_member(m, args.task.clone(), None));
                let outs = futures::future::join_all(futs).await;
                for (m, (_sid, r)) in members.iter().zip(outs) {
                    sections.push((m.label.clone(), None, r));
                }
                drop_stopped(&mut sections);
                let body = format_answers(&sections);
                if args.mode == TeamMode::Council && sections.iter().filter(|s| s.2.is_ok()).count() >= 1 && !rp.cancel.is_cancelled() {
                    let target = args.synthesizer.clone().unwrap_or(parent.target.clone());
                    let prompt = format!(
                        "Task: {}\n\nTeam members answered independently:\n\n{body}\n\nMerge these into one best answer. Note where members disagree and say which view you trust and why.",
                        args.task
                    );
                    match self.one_shot(&target, None, vec![Message::user_text(prompt)], &rp.cancel, "agent", Some(&parent.id)).await {
                        Ok(r) => format!("## Council synthesis\n\n{}\n\n---\n\n## Member answers\n\n{body}", r.text.trim()),
                        // stopped during the synthesis: it did not fail, the finished answers stay
                        Err(_) if rp.cancel.is_cancelled() => format!("## Team results\n\n{body}"),
                        Err(e) => format!("(synthesis failed: {e})\n\n{body}"),
                    }
                } else {
                    format!("## Team results\n\n{body}")
                }
            }
            TeamMode::Pipeline => {
                let mut prev: Option<(String, String)> = None;
                for m in &members {
                    if rp.cancel.is_cancelled() {
                        break;
                    }
                    let task = match &prev {
                        None => args.task.clone(),
                        Some((who, out)) => format!("{}\n\nOutput of the previous step ({who}):\n{out}", args.task),
                    };
                    let (_sid, r) = run_member(m, task, None).await;
                    if let Ok(t) = &r {
                        prev = Some((m.label.clone(), t.clone()));
                    }
                    let failed = r.is_err();
                    sections.push((m.label.clone(), None, r));
                    if failed {
                        break;
                    }
                }
                drop_stopped(&mut sections);
                let last_ok = sections.iter().rev().find_map(|s| s.2.as_ref().ok().cloned()).unwrap_or_default();
                format!("{}\n\n---\n\n## Pipeline steps\n\n{}", last_ok.trim(), format_answers(&sections))
            }
            TeamMode::Coordinator => {
                let (lead, others) = members.split_first().ok_or_else(|| PmError::Invalid("empty team".into()))?;
                let mut extra = String::from(
                    "You are the coordinator of an agent team. Break the task down, delegate parts with the `spawn_agent` tool (several calls in one turn run in parallel), \
check their results, and deliver the final combined answer. Team members you can delegate to:\n",
                );
                for o in others {
                    match &o.profile {
                        Some(p) => extra.push_str(&format!("- agent: \"{}\" ({}) {}\n", p.handle.trim_start_matches('@'), p.name, p.description)),
                        None => extra.push_str(&format!("- model: \"{}\"\n", o.label)),
                    }
                }
                if others.is_empty() {
                    extra.push_str("(none - work alone)\n");
                }
                let (_sid, r) = run_member(lead, args.task.clone(), Some(extra)).await;
                sections.push((lead.label.clone(), None, r.clone()));
                drop_stopped(&mut sections);
                match r {
                    Ok(t) => t,
                    Err(e) => format!("[coordinator failed: {e}]"),
                }
            }
        };

        let stopped = rp.cancel.is_cancelled();
        if stopped && sections.iter().all(|s| s.2.is_err()) {
            crate::msgmeta::mark_unanswered(&*self.deps.store, &parent.id, &task_id).await;
            return Err(PmError::Provider(ProviderError::Cancelled));
        }
        let mut am = Message::assistant_text(final_text.clone());
        am.agent = Some("team".into());
        if stopped {
            crate::msgmeta::mark_stopped(&*self.deps.store, &parent.id, &am.id).await;
        }
        self.deps.store.append_message(&parent.id, &am).await?;
        self.emit(AgentEvent::MessageCompleted { session_id: parent.id.clone(), message: am });
        Ok(final_text)
    }
}

// ---------------------------------------------------------------- tools

pub(crate) fn orchestration_tools(me: Weak<Engine>, can_spawn: bool) -> Vec<Arc<dyn Tool>> {
    let mut v: Vec<Arc<dyn Tool>> = vec![
        Arc::new(AskModel { me: me.clone() }),
        Arc::new(CouncilTool { me: me.clone() }),
        Arc::new(LoadSkill { me: me.clone() }),
        Arc::new(SwitchMode { me: me.clone() }),
    ];
    if can_spawn {
        v.push(Arc::new(SpawnAgent { me: me.clone() }));
        v.push(Arc::new(RunParallel { me }));
    }
    v
}

fn gone() -> ToolOutput {
    ToolOutput::err("engine is shutting down")
}

fn str_arg<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty())
}

struct AskModel {
    me: Weak<Engine>,
}

#[async_trait::async_trait]
impl Tool for AskModel {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "ask_model".into(),
            description: "Ask another AI model a one-shot question and get its answer (no tools). Use it when the user wants a second opinion or says things like 'ask GPT/Gemini/Claude ...'. `model` is an alias (claude, gpt, gemini, free, local...) or provider/model.".into(),
            input_schema: json!({"type":"object","properties":{
                "model":{"type":"string","description":"Alias (e.g. gpt) or provider/model"},
                "prompt":{"type":"string","description":"The complete question; the other model cannot see this chat unless include_context is true"},
                "include_context":{"type":"boolean","description":"Attach a digest of the recent conversation"}
            },"required":["model","prompt"]}),
        }
    }
    fn risk(&self, i: &Value, _: &std::path::Path) -> RiskLevel {
        // Forwarding conversation context to another provider is data leaving the session: treat it like
        // a network call (prompt unless the user approved Network). Auto-approved only without context.
        if i.get("include_context").and_then(|b| b.as_bool()).unwrap_or(false) {
            RiskLevel::Network
        } else {
            RiskLevel::ReadOnly
        }
    }
    fn summarize(&self, i: &Value) -> String {
        if i.get("include_context").and_then(|b| b.as_bool()).unwrap_or(false) {
            return format!("Ask {} (sends a digest of this conversation to that provider)", str_arg(i, "model").unwrap_or("model"));
        }
        format!("Ask {}", str_arg(i, "model").unwrap_or("model"))
    }
    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(e) = self.me.upgrade() else { return gone() };
        let (Some(model), Some(prompt)) = (str_arg(&input, "model"), str_arg(&input, "prompt")) else {
            return ToolOutput::err("`model` and `prompt` are required");
        };
        let target = match e.resolve_target_str(model).await {
            Ok(t) => t,
            Err(err) => return ToolOutput::err(err.to_string()),
        };
        let mut content = prompt.to_string();
        if input.get("include_context").and_then(|b| b.as_bool()).unwrap_or(false) {
            if let Some(d) = e.context_digest(&ctx.session_id).await {
                content = format!("Conversation context:\n{d}\n\nQuestion:\n{prompt}");
            }
        }
        let sys = Some("You are answering a question forwarded by another AI agent on behalf of a user. Answer directly and completely.".to_string());
        match e.one_shot(&target, sys, vec![Message::user_text(content)], &ctx.cancel, "agent", Some(&ctx.session_id)).await {
            Ok(r) => {
                let who = r.model.as_ref().map(|m| m.to_string()).unwrap_or_else(|| model.to_string());
                ToolOutput::ok(format!("[{who} answered]\n{}", r.text.trim())).with_meta(json!({ "model": who }))
            }
            Err(err) => ToolOutput::err(format!("ask_model failed: {err}")),
        }
    }
}

struct SpawnAgent {
    me: Weak<Engine>,
}

#[async_trait::async_trait]
impl Tool for SpawnAgent {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "spawn_agent".into(),
            description: "Delegate a task to a sub-agent that runs in its own sub-chat with full tool access and returns its final answer. Give it a complete, self-contained task. Several spawn_agent calls in one turn run in parallel.".into(),
            input_schema: json!({"type":"object","properties":{
                "task":{"type":"string","description":"Complete, self-contained task description"},
                "agent":{"type":"string","description":"Optional agent profile handle"},
                "model":{"type":"string","description":"Optional model alias or provider/model (default: same as you)"},
                "tools":{"type":"array","items":{"type":"string"},"description":"Optional tool allowlist"}
            },"required":["task"]}),
        }
    }
    fn risk(&self, _: &Value, _: &std::path::Path) -> RiskLevel {
        RiskLevel::ReadOnly
    }
    fn summarize(&self, i: &Value) -> String {
        format!("Spawn sub-agent: {}", clip(str_arg(i, "task").unwrap_or(""), 80))
    }
    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(e) = self.me.upgrade() else { return gone() };
        let Some(task) = str_arg(&input, "task") else { return ToolOutput::err("`task` is required") };
        let tools = input.get("tools").and_then(|t| t.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>());
        e.spawn_sub_agent(ctx, task, str_arg(&input, "agent"), str_arg(&input, "model"), tools).await
    }
}

struct RunParallel {
    me: Weak<Engine>,
}

#[async_trait::async_trait]
impl Tool for RunParallel {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "run_parallel".into(),
            description: "Run several sub-agents concurrently (max 8) and get all their results.".into(),
            input_schema: json!({"type":"object","properties":{"tasks":{"type":"array","maxItems":8,"items":{"type":"object","properties":{
                "task":{"type":"string"},"agent":{"type":"string"},"model":{"type":"string"}},"required":["task"]}}},"required":["tasks"]}),
        }
    }
    fn risk(&self, _: &Value, _: &std::path::Path) -> RiskLevel {
        RiskLevel::ReadOnly
    }
    fn summarize(&self, i: &Value) -> String {
        format!("Run {} sub-agents in parallel", i.get("tasks").and_then(|t| t.as_array()).map(|a| a.len()).unwrap_or(0))
    }
    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(e) = self.me.upgrade() else { return gone() };
        let Some(tasks) = input.get("tasks").and_then(|t| t.as_array()) else { return ToolOutput::err("`tasks` array is required") };
        if tasks.is_empty() {
            return ToolOutput::err("`tasks` is empty");
        }
        if tasks.len() > 8 {
            return ToolOutput::err("at most 8 tasks can run in parallel");
        }
        let futs = tasks.iter().map(|t| {
            let e = e.clone();
            async move {
                match str_arg(t, "task") {
                    Some(task) => e.spawn_sub_agent(ctx, task, str_arg(t, "agent"), str_arg(t, "model"), None).await,
                    None => ToolOutput::err("missing `task`"),
                }
            }
        });
        let outs = futures::future::join_all(futs).await;
        let mut any_ok = false;
        let mut s = String::new();
        for (i, (t, o)) in tasks.iter().zip(outs).enumerate() {
            any_ok |= !o.is_error;
            s.push_str(&format!(
                "### Task {} - {}\n{}{}\n\n",
                i + 1,
                clip(str_arg(t, "task").unwrap_or(""), 80),
                if o.is_error { "[failed] " } else { "" },
                o.content.trim()
            ));
        }
        ToolOutput { content: s, is_error: !any_ok, metadata: None }
    }
}

struct CouncilTool {
    me: Weak<Engine>,
}

#[async_trait::async_trait]
impl Tool for CouncilTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "council".into(),
            description: "Ask several different models the same question independently and receive all their answers so you can compare and synthesize them.".into(),
            input_schema: json!({"type":"object","properties":{
                "question":{"type":"string"},
                "models":{"type":"array","items":{"type":"string"},"description":"Aliases or provider/model; default: the configured aliases"},
                "synthesize":{"type":"boolean","description":"If true (default), you should merge the answers into one final answer"}
            },"required":["question"]}),
        }
    }
    fn risk(&self, _: &Value, _: &std::path::Path) -> RiskLevel {
        // fans the question out to several providers
        RiskLevel::Network
    }
    fn summarize(&self, i: &Value) -> String {
        format!("Council: {}", clip(str_arg(i, "question").unwrap_or(""), 80))
    }
    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(e) = self.me.upgrade() else { return gone() };
        let Some(q) = str_arg(&input, "question") else { return ToolOutput::err("`question` is required") };
        let mut members: Vec<(String, RouteTarget)> = Vec::new();
        if let Some(arr) = input.get("models").and_then(|m| m.as_array()) {
            for m in arr.iter().filter_map(|x| x.as_str()) {
                match e.resolve_target_str(m).await {
                    Ok(t) => members.push((m.trim_start_matches('@').to_string(), t)),
                    Err(err) => return ToolOutput::err(err.to_string()),
                }
            }
        }
        if members.is_empty() {
            members = e.default_council_members().await;
        }
        let answers = e.council_answers(q, members, None, &ctx.cancel, Some(&ctx.session_id)).await;
        if answers.iter().all(|a| a.2.is_err()) {
            return ToolOutput::err(format!("all council members failed:\n{}", format_answers(&answers)));
        }
        let mut s = format_answers(&answers);
        if input.get("synthesize").and_then(|b| b.as_bool()).unwrap_or(true) {
            s.push_str("\n---\nNow synthesize these answers into one final answer for the user: note agreements, disagreements, and your recommendation.");
        }
        ToolOutput::ok(s)
    }
}

struct LoadSkill {
    me: Weak<Engine>,
}

#[async_trait::async_trait]
impl Tool for LoadSkill {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "load_skill".into(),
            description: "Load the full instructions (SKILL.md) of a skill listed in the system prompt. Pass `file` (a path relative to the skill folder, as listed at the end of the instructions) to read a bundled reference/template/script as text; scripts are only read, never run by this tool.".into(),
            input_schema: json!({"type":"object","properties":{"name":{"type":"string"},"file":{"type":"string","description":"optional bundled file, relative path"}},"required":["name"]}),
        }
    }
    fn risk(&self, _: &Value, _: &std::path::Path) -> RiskLevel {
        RiskLevel::ReadOnly
    }
    fn summarize(&self, i: &Value) -> String {
        match str_arg(i, "file") {
            Some(f) => format!("Read {f} of skill {}", str_arg(i, "name").unwrap_or("")),
            None => format!("Load skill {}", str_arg(i, "name").unwrap_or("")),
        }
    }
    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(e) = self.me.upgrade() else { return gone() };
        let Some(name) = str_arg(&input, "name") else { return ToolOutput::err("`name` is required") };
        let file = str_arg(&input, "file").map(String::from);
        let (cwd, home) = (ctx.cwd.clone(), e.home());
        let name = name.to_string();
        let res = tokio::task::spawn_blocking(move || {
            let roots = crate::skills::Roots::new(Some(&cwd), home.as_deref());
            let all = crate::skills::discover_enabled(&roots);
            let Some(rec) = all.iter().find(|s| s.key.eq_ignore_ascii_case(&name) || s.name.eq_ignore_ascii_case(&name)) else {
                let names = all.iter().map(|s| s.key.clone()).collect::<Vec<_>>().join(", ");
                return Err(format!("skill '{name}' not found. Available: {names}"));
            };
            match file {
                Some(f) => crate::skills::read_resource(&rec.dir, &f, 400_000).map_err(|e| e.to_string()),
                None => crate::skills::render_skill_for_model(rec, crate::skills::plugin_root_of(&roots, rec).as_deref()).map_err(|e| format!("could not read the skill file: {e}")),
            }
        })
        .await;
        match res {
            Ok(Ok(c)) => ToolOutput::ok(clip(&c, 60_000)),
            Ok(Err(m)) => ToolOutput::err(m),
            Err(_) => ToolOutput::err("could not read the skill file"),
        }
    }
}

struct SwitchMode {
    me: Weak<Engine>,
}

#[async_trait::async_trait]
impl Tool for SwitchMode {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "switch_mode".into(),
            description: "Ask to switch the session between Plan (read-only) and Act (execute) mode. Requires the user's approval. Use mode=\"act\" after presenting a plan.".into(),
            input_schema: json!({"type":"object","properties":{"mode":{"type":"string","enum":["plan","act"]}},"required":["mode"]}),
        }
    }
    fn risk(&self, _: &Value, _: &std::path::Path) -> RiskLevel {
        RiskLevel::Dangerous
    }
    fn summarize(&self, i: &Value) -> String {
        format!("Switch to {} mode", str_arg(i, "mode").unwrap_or("?"))
    }
    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(e) = self.me.upgrade() else { return gone() };
        let mode = match str_arg(&input, "mode") {
            Some("plan") => AgentMode::Plan,
            Some("act") => AgentMode::Act,
            _ => return ToolOutput::err("`mode` must be \"plan\" or \"act\""),
        };
        match e.set_mode(&ctx.session_id, mode).await {
            Ok(()) => ToolOutput::ok(format!("Mode switched to {}. Continue accordingly.", if mode == AgentMode::Act { "ACT" } else { "PLAN" })),
            Err(err) => ToolOutput::err(err.to_string()),
        }
    }
}
