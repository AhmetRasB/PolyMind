//! The agent loop: one run = repeated (model turn -> tool calls) until done.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use pm_types::*;
use serde_json::Value;

use crate::context::{self, clip, DiskContext};
use crate::prompt::{build_system_prompt, PromptInput};
use crate::{budget, compact, lock, orchestrate, Engine, MAX_AGENT_DEPTH};

#[derive(Clone)]
pub(crate) struct RunParams {
    pub run_id: String,
    pub session_id: String,
    pub parent_run_id: Option<String>,
    pub depth: u32,
    pub target_override: Option<RouteTarget>,
    pub profile: Option<AgentProfile>,
    /// Narrowing allowlist for registry tools (sub-agents).
    pub tool_allow: Option<Vec<String>>,
    pub cancel: CancellationToken,
    pub headless: bool,
    pub extra_system: Option<String>,
    pub agent_label: Option<String>,
}

impl RunParams {
    pub fn new(run_id: String, session_id: String, cancel: CancellationToken) -> Self {
        Self {
            run_id,
            session_id,
            parent_run_id: None,
            depth: 0,
            target_override: None,
            profile: None,
            tool_allow: None,
            cancel,
            headless: false,
            extra_system: None,
            agent_label: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct LoopOutcome {
    pub text: String,
    pub stop: StopReason,
    pub error: Option<String>,
    pub usage: Usage,
}

impl LoopOutcome {
    pub fn error(e: impl Into<String>) -> Self {
        Self { text: String::new(), stop: StopReason::Error, error: Some(e.into()), usage: Usage::default() }
    }
}

pub(crate) struct EvCtx<'a> {
    pub run_id: &'a str,
    pub session_id: &'a str,
    pub message_id: &'a str,
}

pub(crate) struct TurnResult {
    pub text: String,
    pub thinking: Vec<(String, Option<String>)>,
    pub calls: Vec<(String, String, Value)>,
    pub usage: Option<Usage>,
    pub stop: StopReason,
    pub error: Option<ProviderError>,
    pub cancelled: bool,
    pub model: Option<ModelRef>,
    pub ttft_ms: Option<u64>,
    pub duration_ms: u64,
}

#[allow(dead_code)]
pub(crate) struct OneShot {
    pub text: String,
    pub model: Option<ModelRef>,
    pub usage: Usage,
}

struct Prep {
    id: String,
    name: String,
    input: Value,
    tool: Option<Arc<dyn Tool>>,
    risk: RiskLevel,
    immediate: Option<ToolOutput>,
}

const MAX_TOOL_OUTPUT: usize = 100_000;

pub(crate) fn auto_model_ref() -> ModelRef {
    ModelRef::new("auto", "auto")
}

/// What a replacement for a model whose window was too small must offer.
pub(crate) struct WindowNeeds<'a> {
    /// The model that answered "too long" (when known).
    pub failed: Option<&'a ModelRef>,
    /// Its context window (0 = unknown).
    pub failed_window: u64,
    /// Estimated request size in tokens.
    pub estimate: u64,
    pub tools: bool,
    pub vision: bool,
    /// Only models usable for free (the failed model was a free one, or the routing asks for free models).
    pub free_only: bool,
}

/// A model with a larger context window than the one that answered "too long": free models first, then the same
/// provider, then the smallest window that fits (plus up to three more as fallbacks). `None` = nothing larger.
pub(crate) fn larger_window_target(models: &[ModelInfo], prefs: &RoutingPrefs, need: &WindowNeeds<'_>) -> Option<RouteTarget> {
    let floor = need.failed_window.max(need.estimate.saturating_mul(5) / 4);
    let provider_ok = |p: &str| (prefs.only.is_empty() || prefs.only.iter().any(|o| o.eq_ignore_ascii_case(p))) && !prefs.ignore.iter().any(|o| o.eq_ignore_ascii_case(p));
    let mut c: Vec<&ModelInfo> = models
        .iter()
        .filter(|m| {
            Some(&m.model_ref()) != need.failed
                && m.context_window.is_some_and(|w| u64::from(w) > floor)
                && (!need.tools || m.capabilities.tools)
                && (!need.vision || m.capabilities.vision)
                && (!need.free_only || m.free)
                && provider_ok(&m.provider)
        })
        .collect();
    c.sort_by_key(|m| (!m.free, need.failed.is_none_or(|f| f.provider != m.provider), m.context_window.unwrap_or(0)));
    let mut it = c.into_iter().map(ModelInfo::model_ref);
    let model = it.next()?;
    Some(RouteTarget::Model { model, fallbacks: it.take(3).collect() })
}

/// The model an "everything failed" router message names first (`provider/model: ...`), among the known models.
pub(crate) fn model_named_in(models: &[ModelInfo], message: &str) -> Option<ModelRef> {
    models
        .iter()
        .map(ModelInfo::model_ref)
        .filter_map(|r| message.find(&format!("{r}:")).map(|at| (at, r)))
        .min_by_key(|(at, r)| (*at, std::cmp::Reverse(r.to_string().len())))
        .map(|(_, r)| r)
}

impl Engine {
    pub(crate) async fn run_agent(self: &Arc<Self>, rp: RunParams) -> LoopOutcome {
        // A run whose future is dropped (a sub-agent whose tool task was aborted on cancel, a headless caller that
        // gave up) must still leave `runs` and report its end; otherwise the chat stays "busy" forever.
        let mut guard = RunGuard { engine: self, rp: &rp, done: false };
        let out = match self.agent_loop(&rp).await {
            Ok(o) => o,
            Err(e) => LoopOutcome::error(e.to_string()),
        };
        guard.done = true;
        drop(guard);
        self.finish_run(&rp, &out);
        if rp.depth == 0 && out.error.is_none() && out.stop != StopReason::Cancelled {
            let e = self.clone();
            let sid = rp.session_id.clone();
            tokio::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(45), e.maybe_title(&sid)).await;
            });
        }
        out
    }

    pub(crate) fn finish_run(&self, rp: &RunParams, out: &LoopOutcome) {
        lock(&self.runs).remove(&rp.run_id);
        self.emit(AgentEvent::RunFinished {
            run_id: rp.run_id.clone(),
            session_id: rp.session_id.clone(),
            stop_reason: out.stop,
            error: out.error.clone(),
            usage: Some(out.usage),
        });
    }

    pub(crate) fn resolve_target(&self, session: &SessionMeta, rp: &RunParams, profile: Option<&AgentProfile>) -> RouteTarget {
        let cfg = self.config();
        if let Some(t) = &rp.target_override {
            return t.clone();
        }
        if session.mode == AgentMode::Plan {
            if let Some(t) = session.plan_target.clone().or(cfg.default_plan_target.clone()) {
                return t;
            }
        }
        // session.target is always set; the profile target only matters for profile-driven sessions
        if let Some(p) = profile {
            if session.agent_profile_id.as_deref() == Some(p.id.as_str()) && session.target == cfg.default_target {
                return p.target.clone();
            }
        }
        session.target.clone()
    }

    pub(crate) fn routing_for(&self, session: &SessionMeta) -> RoutingPrefs {
        if session.routing == RoutingPrefs::default() {
            self.config().routing
        } else {
            session.routing.clone()
        }
    }

    async fn agent_loop(self: &Arc<Self>, rp: &RunParams) -> PmResult<LoopOutcome> {
        let session0 = self.load_session(&rp.session_id).await?;
        let profile = match &rp.profile {
            Some(p) => Some(p.clone()),
            None => match &session0.agent_profile_id {
                Some(id) => self.find_profile(id).await,
                None => None,
            },
        };
        let agents = self.deps.store.list_agents().await.unwrap_or_default();
        let (cwd_opt, home) = (session0.cwd.clone(), self.home());
        let disk: DiskContext = tokio::task::spawn_blocking(move || context::load_disk_context(cwd_opt, home)).await.unwrap_or_default();

        let max_turns = self.config().max_turns.max(1);
        let mut turn = 0u32;
        let mut started = false;
        let mut total = Usage::default();
        let mut last_text = String::new();
        let mut compactions = 0u32;
        let mut ctx_retries = 0u32;
        // After a "prompt too long" answer: a model with a larger window, used for the rest of the run.
        let mut bigger: Option<RouteTarget> = None;
        let mut bumps = 0u32;
        // whether this run stored an answer (or tool results) yet: a Stop before that leaves a note on the question
        let mut answered = false;

        loop {
            if rp.cancel.is_cancelled() {
                if !answered {
                    self.mark_question_unanswered(rp).await;
                }
                return Ok(LoopOutcome { text: last_text, stop: StopReason::Cancelled, error: None, usage: total });
            }
            if turn >= max_turns {
                let msg = format!("Stopped after {max_turns} turns (limit reached). Send another message to continue.");
                self.notice(&rp.session_id, Some(&rp.run_id), NoticeLevel::Warn, msg.clone());
                return Ok(LoopOutcome { text: last_text, stop: StopReason::Error, error: Some(msg), usage: total });
            }
            turn += 1;

            let session = self.load_session(&rp.session_id).await?;
            let target = bigger.clone().unwrap_or_else(|| self.resolve_target(&session, rp, profile.as_ref()));
            {
                let mut runs = lock(&self.runs);
                if let Some(r) = runs.get_mut(&rp.run_id) {
                    r.target = target.clone();
                }
            }
            let model_ref = match &target {
                RouteTarget::Model { model, .. } => Some(model.clone()),
                _ => None,
            };
            let info = match &model_ref {
                Some(m) => self.deps.router.get_model(m).await,
                None => None,
            };
            let tools_ok = info.as_ref().map(|i| i.capabilities.tools).unwrap_or(true);
            if !started {
                started = true;
                self.emit(AgentEvent::RunStarted {
                    run_id: rp.run_id.clone(),
                    session_id: rp.session_id.clone(),
                    model: model_ref.clone(),
                    parent_run_id: rp.parent_run_id.clone(),
                    agent: rp.agent_label.clone().or(profile.as_ref().map(|p| p.name.clone())),
                    mode: session.mode,
                });
            }

            let tools: Vec<Arc<dyn Tool>> = if tools_ok { self.build_tools(rp, profile.as_ref(), !disk.skills.is_empty()) } else { vec![] };
            // Plan mode: the specs of tools the engine would refuse are not sent (tokens), but the tools stay callable so a
            // model that still asks for one (history from Act mode) gets the explicit "Plan mode is active" refusal.
            let plan_mode = session.mode == AgentMode::Plan;
            let mut specs: Vec<ToolSpec> = tools.iter().filter(|t| !(plan_mode && Self::refused_in_plan(t))).map(|t| t.spec()).collect();
            let window = match &target {
                RouteTarget::Model { .. } => budget::target_window(&target, info.as_ref(), &[]),
                // Auto: the window of the model it will try first (S1-58), else the largest one Auto may pick
                _ => match self.deps.router.first_candidate(&target, &self.routing_for(&session), tools_ok).await {
                    Some(first) => match self.deps.router.get_model(&first).await {
                        Some(i) => budget::target_window(&RouteTarget::Model { model: first, fallbacks: vec![] }, Some(&i), &[]),
                        None => budget::target_window(&target, None, &self.deps.router.list_models().await),
                    },
                    None => budget::target_window(&target, None, &self.deps.router.list_models().await),
                },
            };
            // Small-window models: the fixed part of the request (rules, memory bank, tool specs) is cut to a budget
            // so an ordinary turn stays small (an 8k model gets ~2.5k tokens of it).
            let base = budget::base_budget(window);
            let fitted = budget::fit_disk(&disk, (base as usize).saturating_mul(4) / 2);
            let disk_t: &DiskContext = fitted.as_ref().unwrap_or(&disk);

            // history + summary (+ compaction when close to the window)
            let mut summary = compact::load_summary(&self.deps.store, &session.id).await;
            let mut messages = self.deps.store.list_messages(&session.id).await?;
            let mut system = self.system_for(&session, disk_t, profile.as_ref(), tools_ok, summary.as_ref().map(|s| s.text.as_str()), rp, &agents, &target);
            let mut history = compact::build_history(&messages, summary.as_ref());
            let token_saver = self.compaction_for(&target).await; // POLYMIND: compact
            if let Some((c, ccfg)) = &token_saver {
                (system, history) = apply_token_saver(c, ccfg, system, history);
            }
            drop_unneeded_recover_tool(&mut specs, &history);
            let dropped = budget::fit_specs(&mut specs, compact::estimate_tokens_str(&system), base);
            if !dropped.is_empty() {
                tracing::debug!(window, ?dropped, "tool specs left out to fit a small context window");
            }
            let mut est = compact::estimate_request(&system, &history, &specs);
            if est * 4 > window * 3 && compactions < 3 {
                compactions += 1;
                match self.compact(&session.id, &target, false, &rp.cancel).await {
                    Ok(true) => {
                        summary = compact::load_summary(&self.deps.store, &session.id).await;
                        messages = self.deps.store.list_messages(&session.id).await?;
                        system = self.system_for(&session, disk_t, profile.as_ref(), tools_ok, summary.as_ref().map(|s| s.text.as_str()), rp, &agents, &target);
                        history = compact::build_history(&messages, summary.as_ref());
                        if let Some((c, ccfg)) = &token_saver {
                            (system, history) = apply_token_saver(c, ccfg, system, history);
                        }
                        drop_unneeded_recover_tool(&mut specs, &history);
                        est = compact::estimate_request(&system, &history, &specs);
                        self.notice(&rp.session_id, Some(&rp.run_id), NoticeLevel::Info, "Conversation compacted to fit the context window");
                    }
                    Ok(false) => {}
                    Err(e) => tracing::warn!("compaction failed: {e}"),
                }
            }

            let needs_tools = !specs.is_empty();
            let needs_vision = history.iter().any(|m| m.parts.iter().any(|p| matches!(p, ContentPart::Image { .. })));
            let req = ChatRequest {
                model: model_ref.as_ref().map(|m| m.model.clone()).unwrap_or_default(),
                system: Some(system),
                messages: history,
                tools: specs,
                ..Default::default()
            };
            let message_id = new_id();
            let prefs = self.routing_for(&session);
            let usage_ctx = pm_types::usage_ctx::UsageCtx { session_id: Some(session.id.clone()), source: if rp.headless { "automation" } else { "chat" }.into() };
            // the run id lets the router put it on the fallback events it emits for this call
            let res = pm_types::usage_ctx::run_scope(
                rp.run_id.clone(),
                pm_types::usage_ctx::scope(
                    usage_ctx,
                    self.stream_turn(Some(EvCtx { run_id: &rp.run_id, session_id: &session.id, message_id: &message_id }), &target, &prefs, req, &rp.cancel),
                ),
            )
            .await;

            // context overflow (a 413 or a "too long" 400): first move to a model with a larger window, else compact hard
            // and retry
            if let Some(ProviderError::ContextTooLong { message }) = &res.error {
                if bumps < 2 && res.text.is_empty() && res.calls.is_empty() && !rp.cancel.is_cancelled() {
                    let models = self.deps.router.list_models().await;
                    let failed = model_ref.clone().or_else(|| model_named_in(&models, message));
                    let failed_window = match &failed {
                        Some(f) => models.iter().find(|m| &m.model_ref() == f).and_then(|m| m.context_window).map(u64::from).unwrap_or(0),
                        None => 0,
                    };
                    let free_only = prefs.free_only
                        || matches!(&target, RouteTarget::Auto { tags } if tags.iter().any(|t| t == "free"))
                        || failed.as_ref().is_none_or(|f| models.iter().any(|m| &m.model_ref() == f && m.free));
                    let want = WindowNeeds { failed: failed.as_ref(), failed_window, estimate: est, tools: needs_tools, vision: needs_vision, free_only };
                    if let Some(t) = larger_window_target(&models, &prefs, &want) {
                        bumps += 1;
                        if let RouteTarget::Model { model: to, .. } = &t {
                            self.emit(AgentEvent::ModelFallback {
                                run_id: rp.run_id.clone(),
                                session_id: session.id.clone(),
                                from: failed.clone().unwrap_or_else(auto_model_ref),
                                to: to.clone(),
                                reason: format!("context too long: the request (about {est} tokens) does not fit"),
                            });
                        }
                        bigger = Some(t);
                        turn -= 1;
                        continue;
                    }
                }
                if ctx_retries < 2 && res.text.is_empty() && res.calls.is_empty() {
                    ctx_retries += 1;
                    if matches!(self.compact(&session.id, &target, true, &rp.cancel).await, Ok(true)) {
                        turn -= 1;
                        continue;
                    }
                }
            }

            let used_model = res.model.clone().or(model_ref.clone()).unwrap_or_else(auto_model_ref);
            let usage = res.usage.unwrap_or(Usage { input_tokens: est, output_tokens: (res.text.len() as u64).div_ceil(4), ..Default::default() });
            if res.model.is_some() || res.usage.is_some() {
                total.add(&usage);
                self.record_turn_usage(rp, &session, &used_model, &usage, &res, !tools.is_empty()).await;
            }

            // persist the assistant message
            let mut parts: Vec<ContentPart> = Vec::new();
            for (t, sig) in &res.thinking {
                parts.push(ContentPart::Thinking { text: t.clone(), signature: sig.clone() });
            }
            if !res.text.is_empty() {
                parts.push(ContentPart::text(res.text.clone()));
            }
            let drop_calls = res.cancelled || res.error.is_some();
            if !drop_calls {
                for (id, name, args) in &res.calls {
                    parts.push(ContentPart::ToolCall { id: id.clone(), name: name.clone(), arguments: args.clone() });
                }
            }
            if !parts.is_empty() {
                let mut m = Message::new(Role::Assistant, parts);
                m.id = message_id.clone();
                m.model = Some(used_model.clone());
                m.agent = rp.agent_label.clone().or(profile.as_ref().map(|p| p.name.clone()));
                // A partial answer the user stopped is kept, but marked: it must not read as a finished answer
                // (written before the message, so whoever reads the message also sees the mark).
                if res.cancelled {
                    crate::msgmeta::mark_stopped(&*self.deps.store, &session.id, &message_id).await;
                }
                // tokens, time to first token and duration of this answer, for the message footer
                if res.model.is_some() || res.usage.is_some() {
                    let mut stats = serde_json::json!({ "inputTokens": usage.input_tokens, "outputTokens": usage.output_tokens, "durationMs": res.duration_ms });
                    if let Some(t) = res.ttft_ms {
                        stats["ttftMs"] = serde_json::json!(t);
                    }
                    crate::msgmeta::put(&*self.deps.store, &session.id, &message_id, crate::msgmeta::STATS, stats).await;
                }
                self.deps.store.append_message(&session.id, &m).await?;
                self.emit(AgentEvent::MessageCompleted { session_id: session.id.clone(), message: m });
                answered = true;
            }
            if !res.text.is_empty() {
                last_text = res.text.clone();
            }

            if res.cancelled {
                if !answered {
                    self.mark_question_unanswered(rp).await;
                }
                return Ok(LoopOutcome { text: last_text, stop: StopReason::Cancelled, error: None, usage: total });
            }
            if let Some(e) = &res.error {
                // mid-stream (or open) failure: partial text is already persisted; surface it and end the run
                self.notice(&rp.session_id, Some(&rp.run_id), NoticeLevel::Error, format!("Model error: {e}"));
                return Ok(LoopOutcome { text: last_text, stop: StopReason::Error, error: Some(e.to_string()), usage: total });
            }
            if res.calls.is_empty() {
                let stop = if res.stop == StopReason::ToolUse { StopReason::EndTurn } else { res.stop };
                return Ok(LoopOutcome { text: last_text, stop, error: None, usage: total });
            }

            let results = self.execute_calls(rp, &session.id, &message_id, &res.calls, &tools).await;
            let tm = Message::new(Role::Tool, results);
            self.deps.store.append_message(&session.id, &tm).await?;
            self.emit(AgentEvent::MessageCompleted { session_id: session.id.clone(), message: tm });
        }
    }

    /// A top-level run stopped before any answer: the last user message gets a note, so the chat can show "Stopped"
    /// with a Retry instead of a bare question (also after a reload).
    async fn mark_question_unanswered(&self, rp: &RunParams) {
        if rp.depth > 0 || rp.headless {
            return;
        }
        let Ok(messages) = self.deps.store.list_messages(&rp.session_id).await else { return };
        if let Some(last) = messages.last().filter(|m| m.role == Role::User) {
            crate::msgmeta::mark_unanswered(&*self.deps.store, &rp.session_id, &last.id).await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn system_for(
        &self,
        session: &SessionMeta,
        disk: &DiskContext,
        profile: Option<&AgentProfile>,
        tools_enabled: bool,
        summary: Option<&str>,
        rp: &RunParams,
        agents: &[AgentProfile],
        target: &RouteTarget,
    ) -> String {
        let cfg = self.config();
        let label = match target {
            RouteTarget::Model { model, .. } => model.to_string(),
            _ => String::new(),
        };
        build_system_prompt(&PromptInput {
            cwd: session.cwd.as_deref(),
            mode: session.mode,
            disk,
            global_instructions: &cfg.global_instructions,
            profile,
            tools_enabled,
            summary,
            aliases: &cfg.aliases,
            agents,
            extra: rp.extra_system.as_deref(),
            depth: rp.depth,
            model_label: label,
        })
    }

    /// Tools the engine would refuse in Plan mode anyway; sending their specs only costs tokens (every MCP tool
    /// counts: a server with 40 tools is thousands of tokens per request).
    fn refused_in_plan(t: &Arc<dyn Tool>) -> bool {
        let name = t.spec().name;
        if matches!(name.as_str(), "switch_mode" | "ask_model" | "load_skill" | "recover_output") {
            return false;
        }
        matches!(name.as_str(), "write_file" | "edit_file" | "bash" | "bash_output" | "kill_job")
            || t.risk(&serde_json::Value::Null, std::path::Path::new(".")) > RiskLevel::ReadExternal
    }

    pub(crate) fn build_tools(self: &Arc<Self>, rp: &RunParams, profile: Option<&AgentProfile>, has_skills: bool) -> Vec<Arc<dyn Tool>> {
        let mut allow: Option<Vec<String>> = None;
        if let Some(p) = profile {
            if !p.tools.is_empty() {
                allow = Some(p.tools.clone());
            }
        }
        // An explicit (even empty) sub-agent allow-list is a restriction: `[]` means "no tools", not "all tools".
        if let Some(a) = &rp.tool_allow {
            allow = Some(match allow {
                Some(prev) => a.iter().filter(|x| prev.contains(x)).cloned().collect(),
                None => a.clone(),
            });
        }
        let permitted = |n: &str| allow.as_ref().map(|a| a.iter().any(|x| x == n)).unwrap_or(true);
        let mut out: Vec<Arc<dyn Tool>> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for t in orchestrate::orchestration_tools(self.me.clone(), rp.depth < MAX_AGENT_DEPTH) {
            let n = t.spec().name;
            let always = matches!(n.as_str(), "ask_model" | "load_skill");
            if n == "load_skill" && !has_skills {
                continue; // nothing to load: saves ~120 tokens per request
            }
            if (always || permitted(&n)) && seen.insert(n) {
                out.push(t);
            }
        }
        for t in self.deps.tools.list() {
            let n = t.spec().name;
            if permitted(&n) && seen.insert(n) {
                out.push(t);
            }
        }
        // POLYMIND: compact (lets the model fetch the original of a compacted tool output)
        if let Some((c, _)) = lock(&self.compaction).as_ref() {
            let t = c.recover_tool();
            if seen.insert(t.spec().name) {
                out.push(t);
            }
        }
        out
    }

    /// Open the stream and gather one model turn.
    pub(crate) async fn stream_turn(
        &self,
        ev: Option<EvCtx<'_>>,
        target: &RouteTarget,
        prefs: &RoutingPrefs,
        req: ChatRequest,
        cancel: &CancellationToken,
    ) -> TurnResult {
        let start = Instant::now();
        let mut r = TurnResult {
            text: String::new(),
            thinking: vec![],
            calls: vec![],
            usage: None,
            stop: StopReason::EndTurn,
            error: None,
            cancelled: false,
            model: None,
            ttft_ms: None,
            duration_ms: 0,
        };
        let opened = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            o = self.deps.router.chat_stream(target, prefs, req, cancel.clone()) => Some(o),
        };
        let (model, mut stream) = match opened {
            None | Some(Err(ProviderError::Cancelled)) => {
                r.cancelled = true;
                return r;
            }
            Some(Err(e)) => {
                r.error = Some(e);
                r.duration_ms = start.elapsed().as_millis() as u64;
                return r;
            }
            Some(Ok(x)) => x,
        };
        if let (Some(ev), RouteTarget::Model { model: want, .. }) = (&ev, target) {
            if want != &model {
                self.emit(AgentEvent::ModelFallback {
                    run_id: ev.run_id.to_string(),
                    session_id: ev.session_id.to_string(),
                    from: want.clone(),
                    to: model.clone(),
                    reason: "unavailable: the router answered with another model".into(),
                });
            }
        }
        r.model = Some(model);
        loop {
            let next = tokio::select! {
                biased;
                _ = cancel.cancelled() => { r.cancelled = true; break; }
                n = stream.next() => n,
            };
            let Some(item) = next else { break };
            let event = match item {
                Ok(e) => e,
                Err(ProviderError::Cancelled) => {
                    r.cancelled = true;
                    break;
                }
                Err(e) => {
                    r.error = Some(e);
                    break;
                }
            };
            match event {
                StreamEvent::TextDelta { text } => {
                    if r.ttft_ms.is_none() {
                        r.ttft_ms = Some(start.elapsed().as_millis() as u64);
                    }
                    if let Some(ev) = &ev {
                        self.emit(AgentEvent::TextDelta {
                            run_id: ev.run_id.to_string(),
                            session_id: ev.session_id.to_string(),
                            message_id: ev.message_id.to_string(),
                            text: text.clone(),
                        });
                    }
                    r.text.push_str(&text);
                }
                StreamEvent::ThinkingDelta { text, signature } => {
                    if r.ttft_ms.is_none() {
                        r.ttft_ms = Some(start.elapsed().as_millis() as u64);
                    }
                    if let Some(ev) = &ev {
                        self.emit(AgentEvent::ThinkingDelta {
                            run_id: ev.run_id.to_string(),
                            session_id: ev.session_id.to_string(),
                            message_id: ev.message_id.to_string(),
                            text: text.clone(),
                        });
                    }
                    match r.thinking.last_mut() {
                        Some(last) => {
                            last.0.push_str(&text);
                            if signature.is_some() {
                                last.1 = signature;
                            }
                        }
                        None => r.thinking.push((text, signature)),
                    }
                }
                StreamEvent::ToolCallStart { .. } | StreamEvent::ToolCallDelta { .. } => {
                    if r.ttft_ms.is_none() {
                        r.ttft_ms = Some(start.elapsed().as_millis() as u64);
                    }
                }
                StreamEvent::ToolCallEnd { id, name, arguments } => {
                    r.calls.retain(|c| c.0 != id);
                    r.calls.push((id, name, arguments));
                }
                StreamEvent::Usage { usage } => match &mut r.usage {
                    Some(u) => {
                        u.input_tokens = u.input_tokens.max(usage.input_tokens);
                        u.output_tokens = u.output_tokens.max(usage.output_tokens);
                        u.cached_input_tokens = u.cached_input_tokens.max(usage.cached_input_tokens);
                        u.reasoning_tokens = u.reasoning_tokens.max(usage.reasoning_tokens);
                    }
                    None => r.usage = Some(usage),
                },
                StreamEvent::Done { stop_reason } => {
                    r.stop = stop_reason;
                    break;
                }
            }
        }
        if !r.calls.is_empty() && r.stop == StopReason::EndTurn {
            r.stop = StopReason::ToolUse;
        }
        r.duration_ms = start.elapsed().as_millis() as u64;
        r
    }

    pub(crate) async fn record_turn_usage(
        &self,
        rp: &RunParams,
        session: &SessionMeta,
        model: &ModelRef,
        usage: &Usage,
        _res: &TurnResult,
        _agentic: bool,
    ) {
        self.emit(AgentEvent::UsageUpdated {
            run_id: rp.run_id.clone(),
            session_id: session.id.clone(),
            model: model.clone(),
            usage: *usage,
            cost_usd: Some(0.0),
        });
        // UsageRecords are written by the router (one per attempt, with TTFT): never here.
        let counted = self.update_session(&session.id, |s| {
            s.total_tokens += usage.input_tokens + usage.output_tokens;
            s.updated_at = now_ms();
        });
        let _ = counted.await;
    }

    /// One tool-less model call returning the full text.
    pub(crate) async fn one_shot(
        &self,
        target: &RouteTarget,
        system: Option<String>,
        messages: Vec<Message>,
        cancel: &CancellationToken,
        source: &str,
        session_id: Option<&str>,
    ) -> PmResult<OneShot> {
        let req = ChatRequest {
            model: match target {
                RouteTarget::Model { model, .. } => model.model.clone(),
                _ => String::new(),
            },
            system,
            messages,
            ..Default::default()
        };
        let prefs = self.config().routing;
        let usage_ctx = pm_types::usage_ctx::UsageCtx { session_id: session_id.map(str::to_string), source: source.to_string() };
        let res = match tokio::time::timeout(Duration::from_secs(300), pm_types::usage_ctx::scope(usage_ctx, self.stream_turn(None, target, &prefs, req, cancel))).await {
            Ok(r) => r,
            Err(_) => return Err(PmError::Other("model call timed out".into())),
        };
        if res.cancelled {
            return Err(PmError::Provider(ProviderError::Cancelled));
        }
        let usage = res.usage.unwrap_or(Usage { input_tokens: 0, output_tokens: (res.text.len() as u64).div_ceil(4), ..Default::default() });
        if let Some(e) = res.error {
            return Err(PmError::Provider(e));
        }
        Ok(OneShot { text: res.text, model: res.model, usage })
    }

    // ------------------------------------------------------------ tools

    #[allow(clippy::too_many_arguments)]
    async fn authorize(
        &self,
        rp: &RunParams,
        session: &SessionMeta,
        tool: &Arc<dyn Tool>,
        name: &str,
        input: &Value,
        risk: RiskLevel,
        cwd: &std::path::Path,
    ) -> Result<(), String> {
        let cfg = self.config();
        // Headless runs (channels, webhooks, automations) never inherit the interactive auto-approve
        // settings or YOLO: they use their own restricted policy (read project only unless the automation opted in).
        let (aa, extra_mcp): (AutoApprove, &[String]) = if rp.headless {
            let mut p = lock(&self.headless_policy).get(&rp.run_id).cloned().unwrap_or_else(crate::headless_default_policy);
            p.yolo = false;
            (p, &[])
        } else {
            (session.auto_approve.clone().unwrap_or(cfg.auto_approve.clone()), cfg.extra_auto_approved.as_slice())
        };
        // "Allow always" is scoped to (tool, risk level, tool-specific scope such as the command prefix or the path).
        let grant_key = format!("{name}|{risk:?}|{}", tool.grant_scope(input, cwd));
        let remembered = risk != RiskLevel::Dangerous && !rp.headless && self.has_session_grant(&session.id, &grant_key).await;
        let auto = if risk == RiskLevel::Dangerous && (rp.headless || !aa.yolo) {
            false
        } else {
            let by_policy = aa.allows(risk)
                || (name.starts_with("mcp__") && (aa.mcp_tool_allowlist.iter().any(|t| t == name) || extra_mcp.iter().any(|t| t == name)));
            if !by_policy && remembered {
                // the "Always allow" grant is what let this call through: count it for the grants list
                self.note_grant_use(&session.id, &grant_key).await;
            }
            by_policy || remembered
        };
        if auto {
            return Ok(());
        }
        if rp.headless {
            return Err(format!(
                "Not permitted: this run is headless and the auto-approve settings do not allow `{name}` (risk {risk:?}). Choose another approach or ask the user to enable it."
            ));
        }
        let diff = tool.preview(input, cwd).await;
        let req = PermissionRequest {
            id: new_id(),
            session_id: session.id.clone(),
            run_id: rp.run_id.clone(),
            tool: name.to_string(),
            input: input.clone(),
            risk,
            summary: tool.summarize(input),
            diff,
        };
        let rid = req.id.clone();
        self.emit(AgentEvent::PermissionRequested { request: req.clone() });
        let decision = tokio::select! {
            biased;
            _ = rp.cancel.cancelled() => PermissionDecision::Deny { reason: Some("cancelled".into()) },
            d = self.deps.permission.request(req) => d,
        };
        let allowed = !matches!(decision, PermissionDecision::Deny { .. });
        self.emit(AgentEvent::PermissionResolved { request_id: rid.clone(), allowed });
        match decision {
            PermissionDecision::Allow => Ok(()),
            PermissionDecision::AllowSession => {
                if risk != RiskLevel::Dangerous {
                    self.add_session_grant(SessionGrant {
                        session_id: session.id.clone(),
                        grant_key,
                        tool: name.to_string(),
                        approval_id: Some(rid),
                        created_at: now_ms(),
                    })
                    .await;
                }
                Ok(())
            }
            PermissionDecision::Deny { reason } => Err(format!(
                "The user denied permission to run `{name}`.{}",
                reason.map(|r| format!(" Reason: {r}")).unwrap_or_default()
            )),
        }
    }

    pub(crate) async fn execute_calls(
        self: &Arc<Self>,
        rp: &RunParams,
        session_id: &str,
        message_id: &str,
        calls: &[(String, String, Value)],
        tools: &[Arc<dyn Tool>],
    ) -> Vec<ContentPart> {
        let session = match self.load_session(session_id).await {
            Ok(s) => s,
            Err(e) => {
                return calls
                    .iter()
                    .map(|(id, name, _)| ContentPart::ToolResult { call_id: id.clone(), name: name.clone(), content: e.to_string(), is_error: true })
                    .collect()
            }
        };
        // Runs without a project folder work in a scratch directory, never in the process cwd (the app's
        // install or launch directory, e.g. "/" when started from Finder, must not count as "the project").
        let cwd: PathBuf = session.cwd.clone().unwrap_or_else(crate::headless_scratch_dir);
        let plan = session.mode == AgentMode::Plan;

        // phase 1: lookup + policy + approval (sequential, prompts in order)
        let mut preps: Vec<Prep> = Vec::new();
        for (id, name, input) in calls {
            let tool = tools.iter().find(|t| &t.spec().name == name).cloned();
            let summary = tool.as_ref().map(|t| t.summarize(input)).unwrap_or_else(|| name.clone());
            self.emit(AgentEvent::ToolCallStarted {
                run_id: rp.run_id.clone(),
                session_id: session.id.clone(),
                message_id: message_id.to_string(),
                call_id: id.clone(),
                name: name.clone(),
                input: input.clone(),
                summary,
            });
            let Some(tool) = tool else {
                let avail = tools.iter().map(|t| t.spec().name).collect::<Vec<_>>().join(", ");
                preps.push(Prep {
                    id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                    tool: None,
                    risk: RiskLevel::ReadOnly,
                    immediate: Some(ToolOutput::err(format!("Unknown tool `{name}`. Available tools: {avail}"))),
                });
                continue;
            };
            let risk = tool.risk(input, &cwd);
            let mut immediate = None;
            if rp.cancel.is_cancelled() {
                immediate = Some(ToolOutput::err("Cancelled by user"));
            } else if plan && risk > RiskLevel::ReadExternal && name != "switch_mode" {
                immediate = Some(ToolOutput::err(format!(
                    "Plan mode is active: `{name}` (risk {risk:?}) is not allowed because it could change things. Continue exploring with read-only tools, write the plan, and ask the user to switch to Act mode."
                )));
            } else if let Err(msg) = self.authorize(rp, &session, &tool, name, input, risk, &cwd).await {
                immediate = Some(ToolOutput::err(msg));
            }
            preps.push(Prep { id: id.clone(), name: name.clone(), input: input.clone(), tool: Some(tool), risk, immediate });
        }

        // phase 2: run (consecutive read-only calls concurrently)
        let mut results: Vec<Option<ToolOutput>> = (0..preps.len()).map(|_| None).collect();
        let mut i = 0;
        while i < preps.len() {
            let is_ro = |p: &Prep| p.immediate.is_none() && p.risk <= RiskLevel::ReadExternal;
            if is_ro(&preps[i]) {
                let mut j = i;
                while j < preps.len() && is_ro(&preps[j]) {
                    j += 1;
                }
                let futs = preps[i..j].iter().map(|p| self.run_one(rp, &session, &cwd, plan, p));
                let outs = futures::future::join_all(futs).await;
                for (k, o) in outs.into_iter().enumerate() {
                    results[i + k] = Some(o);
                }
                i = j;
            } else {
                let risk = preps[i].risk;
                let ran = preps[i].immediate.is_none();
                let mutating = matches!(risk, RiskLevel::Write | RiskLevel::WriteExternal | RiskLevel::ExecuteSafe | RiskLevel::Execute | RiskLevel::Dangerous);
                if ran && mutating {
                    // Snapshot BEFORE the change too: the first snapshot of a project is the baseline that makes the
                    // very first edit undoable (unchanged trees are skipped, so this costs nothing later).
                    self.maybe_checkpoint(&session, message_id, &format!("before {}", preps[i].name)).await;
                }
                let o = self.run_one(rp, &session, &cwd, plan, &preps[i]).await;
                results[i] = Some(o);
                if ran && mutating {
                    self.maybe_checkpoint(&session, message_id, &preps[i].name).await;
                }
                i += 1;
            }
        }

        preps
            .iter()
            .zip(results)
            .map(|(p, o)| {
                let o = o.unwrap_or_else(|| ToolOutput::err("no result"));
                ContentPart::ToolResult { call_id: p.id.clone(), name: p.name.clone(), content: o.content, is_error: o.is_error }
            })
            .collect()
    }

    async fn run_one(&self, rp: &RunParams, session: &SessionMeta, cwd: &std::path::Path, plan: bool, p: &Prep) -> ToolOutput {
        let mut out = match (&p.immediate, &p.tool) {
            (Some(o), _) => o.clone(),
            (None, Some(tool)) => {
                let ctx = ToolContext {
                    session_id: session.id.clone(),
                    run_id: rp.run_id.clone(),
                    call_id: p.id.clone(),
                    cwd: cwd.to_path_buf(),
                    cancel: rp.cancel.clone(),
                    events: self.deps.events.clone(),
                    permission: self.deps.permission.clone(),
                    read_only: plan,
                };
                let tool = tool.clone();
                let input = p.input.clone();
                let handle = tokio::spawn(async move { tool.call(input, &ctx).await });
                let abort = handle.abort_handle();
                tokio::select! {
                    biased;
                    _ = rp.cancel.cancelled() => {
                        abort.abort();
                        ToolOutput::err("Cancelled by user")
                    }
                    r = handle => match r {
                        Ok(o) => o,
                        Err(e) => ToolOutput::err(format!("Tool `{}` crashed: {e}", p.name)),
                    },
                }
            }
            (None, None) => ToolOutput::err("tool unavailable"),
        };
        // POLYMIND: compact (the original stays recoverable through `recover_output`)
        if p.immediate.is_none() {
            let target = lock(&self.runs).get(&rp.run_id).map(|r| r.target.clone());
            if let Some((c, ccfg)) = match target {
                Some(t) => self.compaction_for(&t).await,
                None => None,
            } {
                out = c.compact_tool_output(&ccfg, &p.name, out);
            }
        }
        out.content = clip(&out.content, MAX_TOOL_OUTPUT);
        self.emit(AgentEvent::ToolCallFinished {
            run_id: rp.run_id.clone(),
            session_id: session.id.clone(),
            call_id: p.id.clone(),
            output: out.content.clone(),
            is_error: out.is_error,
            metadata: out.metadata.clone(),
        });
        out
    }

    async fn maybe_checkpoint(&self, session: &SessionMeta, message_id: &str, tool: &str) {
        let cfg = self.config();
        let (true, Some(cp), Some(cwd)) = (cfg.checkpoints_enabled, &self.deps.checkpointer, &session.cwd) else { return };
        match cp.snapshot(cwd, &session.id, message_id, Some(tool.to_string())).await {
            Ok(Some(c)) => {
                if let Err(e) = self.deps.store.add_checkpoint(&c).await {
                    tracing::warn!("add_checkpoint failed: {e}");
                }
                self.emit(AgentEvent::CheckpointCreated { session_id: session.id.clone(), checkpoint: c });
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("checkpoint failed: {e}"),
        }
    }

    // ------------------------------------------------------------ titles

    pub(crate) async fn maybe_title(self: &Arc<Self>, session_id: &str) {
        let Ok(s) = self.load_session(session_id).await else { return };
        if !matches!(s.kind, SessionKind::Chat | SessionKind::SubChat) {
            return;
        }
        if !is_placeholder_title(&s.title) {
            return;
        }
        let Ok(msgs) = self.deps.store.list_messages(session_id).await else { return };
        let first_user = msgs.iter().find(|m| m.role == Role::User).map(|m| m.text());
        let first_asst = msgs.iter().find(|m| m.role == Role::Assistant && !m.text().is_empty()).map(|m| m.text());
        let (Some(u), Some(a)) = (first_user, first_asst) else { return };
        let target = self.config().title_model.unwrap_or(RouteTarget::Auto { tags: vec!["free".into(), "fast".into()] });
        let prompt = format!(
            "Write a title of at most 6 words for this conversation. Reply with ONLY the title, no quotes, no punctuation at the end.\n\nUser: {}\n\nAssistant: {}",
            clip(&u, 500),
            clip(&a, 500)
        );
        let sys = Some("You write very short conversation titles.".to_string());
        let r = self.one_shot(&target, sys, vec![Message::user_text(prompt)], &CancellationToken::new(), "chat", Some(session_id)).await;
        let Ok(r) = r else { return };
        let title: String = r
            .text
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
            .trim_matches(|c: char| c == '"' || c == '\'' || c == '*' || c == '`' || c == '.')
            .split_whitespace()
            .take(8)
            .collect::<Vec<_>>()
            .join(" ");
        if title.is_empty() {
            return;
        }
        let named = self
            .update_session(session_id, |s| {
                // the user may have named the chat while the model was thinking about a title
                let free = is_placeholder_title(&s.title);
                if free {
                    s.title = title.chars().take(80).collect();
                    s.updated_at = now_ms();
                }
                free
            })
            .await;
        if let Ok((s, true)) = named {
            self.emit(AgentEvent::SessionUpdated { session: s });
        }
    }
}

/// A chat nobody has named yet.
fn is_placeholder_title(title: &str) -> bool {
    matches!(title.trim(), "" | "New chat" | "New session" | "Untitled")
}

/// Ends a run whose future was dropped before it finished: cancels its token (tool tasks it spawned stop), forgets
/// its headless policy and emits `RunFinished { Cancelled }`.
struct RunGuard<'a> {
    engine: &'a Engine,
    rp: &'a RunParams,
    done: bool,
}

impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        self.rp.cancel.cancel();
        lock(&self.engine.headless_policy).remove(&self.rp.run_id);
        let out = LoopOutcome { text: String::new(), stop: StopReason::Cancelled, error: None, usage: Usage::default() };
        self.engine.finish_run(self.rp, &out);
    }
}

/// Terse-reply prompt fragment and old-tool-output trimming for one request. Never touches user messages.
fn apply_token_saver(c: &pm_compact::Compactor, cfg: &pm_compact::CompactConfig, system: String, history: Vec<Message>) -> (String, Vec<Message>) {
    let sample = history.iter().rev().find(|m| m.role == Role::User).map(|m| m.text()).unwrap_or_default();
    // the terse fragment's own token cost is recorded with the request so the usage page can net it out
    let terse = c.terse_fragment(cfg, &sample);
    let system = match terse {
        Some(f) => format!("{system}\n\n{f}"),
        None => system,
    };
    (system, c.prepare_request_history(cfg, history, terse))
}

/// `recover_output` is only useful once something in the conversation was compacted (its footer is in the history);
/// before that its spec is ~275 tokens of pure overhead on every request.
fn drop_unneeded_recover_tool(specs: &mut Vec<ToolSpec>, history: &[Message]) {
    let has_footer = history.iter().any(|m| {
        m.parts.iter().any(|p| matches!(p, ContentPart::ToolResult { content, .. } if content.contains(pm_compact::FOOTER_PREFIX)))
    });
    if !has_footer {
        specs.retain(|s| s.name != "recover_output");
    }
}
