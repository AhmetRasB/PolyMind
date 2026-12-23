//! Candidate selection, key rotation, cooldowns, fallback and stream instrumentation.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::Ordering as AtomicOrdering;
use std::time::{Duration, Instant};

use futures::StreamExt;
use pm_types::*;

use crate::state::*;
use crate::Router;

pub(crate) const MAX_ATTEMPTS: usize = 6;
const FIRST_EVENT_TIMEOUT: Duration = Duration::from_secs(120);
const QUOTA_COOLDOWN_MS: i64 = 3_600_000;
/// How long `auto` routing avoids a candidate that answered 400 (it will not serve this kind of request).
pub(crate) const AUTO_BAD_REQUEST_COOLDOWN_MS: i64 = 2 * 60 * 1000;
const DEFAULT_RATE_COOLDOWN_MS: u64 = 60_000;
const MAX_COOLDOWN_MS: u64 = 86_400_000;
const AUTH_PROVIDER_COOLDOWN_MS: i64 = 300_000;
/// A keyless provider refusing one model with 401: skip that model for a day.
const KEYLESS_MODEL_AUTH_COOLDOWN_MS: i64 = 86_400_000;
/// A model that answered 404 / 410 (retired, unknown id) is not offered or tried for this long (a manual
/// "Test" of the provider clears it sooner).
pub(crate) const GONE_MODEL_MS: i64 = 3 * 86_400_000;
/// A model that answered 402 (needs payment on this account) is skipped for a day; the key keeps serving the
/// provider's free models.
const PAYMENT_MODEL_COOLDOWN_MS: i64 = 86_400_000;
const STATS_FLUSH_MS: i64 = 30_000;

/// A resolved credential for one attempt.
#[derive(Debug, Clone)]
pub(crate) struct Cred {
    /// `None` for keyless providers (local / CLI), `Some("env")` for the env-var fallback.
    pub label: Option<String>,
    pub secret: Option<String>,
}

pub(crate) struct PlanItem {
    pub label: Option<String>,
    pub env_secret: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Needs {
    pub tools: bool,
    pub vision: bool,
    /// Rough size of the prompt in tokens (0 = unknown). A free tier whose tokens-per-minute limit is below it
    /// cannot serve the request at all.
    pub prompt_tokens: u64,
}

impl Needs {
    fn of(req: &ChatRequest) -> Self {
        Needs {
            tools: !req.tools.is_empty(),
            vision: req
                .messages
                .iter()
                .any(|m| m.parts.iter().any(|p| matches!(p, ContentPart::Image { .. }))),
            prompt_tokens: estimate_prompt_tokens(req),
        }
    }
}

fn estimate_str(s: &str) -> u64 {
    (s.chars().count() as u64).div_ceil(4)
}

/// About 4 characters per token, the same rule the engine uses for its context budget.
pub(crate) fn estimate_prompt_tokens(req: &ChatRequest) -> u64 {
    let parts: u64 = req
        .messages
        .iter()
        .map(|m| {
            4 + m
                .parts
                .iter()
                .map(|p| match p {
                    ContentPart::Text { text } | ContentPart::Thinking { text, .. } | ContentPart::File { text, .. } => estimate_str(text),
                    ContentPart::Image { .. } => 800,
                    ContentPart::ToolCall { name, arguments, .. } => estimate_str(name) + estimate_str(&arguments.to_string()),
                    ContentPart::ToolResult { content, .. } => estimate_str(content),
                })
                .sum::<u64>()
        })
        .sum();
    let tools: u64 = req.tools.iter().map(|t| estimate_str(&t.description) + estimate_str(&t.input_schema.to_string()) + 8).sum();
    req.system.as_deref().map(estimate_str).unwrap_or(0) + parts + tools
}

/// At most this many skipped candidates are reported as fallback events before one attempt.
const MAX_SKIP_EVENTS: usize = 8;

/// Run and session id of the call being routed, from the caller's usage context (empty when there is none).
fn run_ids() -> (String, String) {
    let session = pm_types::usage_ctx::current().and_then(|c| c.session_id).unwrap_or_default();
    (pm_types::usage_ctx::current_run_id().unwrap_or_default(), session)
}

fn rewrap(e: &ProviderError, msg: String) -> ProviderError {
    use ProviderError::*;
    match e {
        Auth { .. } => Auth { message: msg },
        RateLimited { retry_after_ms, .. } => RateLimited { retry_after_ms: *retry_after_ms, message: msg },
        QuotaExhausted { .. } => QuotaExhausted { message: msg },
        ContextTooLong { .. } => ContextTooLong { message: msg },
        BadRequest { .. } => BadRequest { message: msg },
        ModelNotFound { .. } => ModelNotFound { message: msg },
        Network { .. } => Network { message: msg },
        Server { status, .. } => Server { status: *status, message: msg },
        Unsupported { .. } => Unsupported { message: msg },
        Cancelled => Cancelled,
        Other { .. } => Other { message: msg },
    }
}

/// 402 Payment Required: this model needs a funded account. The text comes from `map_http_error` ("HTTP 402: ...").
fn payment_required(e: &ProviderError) -> bool {
    matches!(e, ProviderError::QuotaExhausted { message } if message.starts_with("HTTP 402"))
}

fn short(e: &ProviderError) -> String {
    let s = scrub_account_ids(&e.to_string());
    if s.chars().count() > 160 {
        format!("{}…", s.chars().take(160).collect::<String>())
    } else {
        s
    }
}

/// A provider id typed by hand, as an id: lower case, with every Turkish i (`İ`, `I`, `ı`) as a plain `i`. Rust lowers
/// `İ` to `i` + a combining dot, which matches no id ("GEMİNİ" typed on a Turkish keyboard means `gemini`).
pub fn fold_provider_id(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.trim().chars() {
        match c {
            'İ' | 'I' | 'ı' => out.push('i'),
            // left behind by a plain lower-casing of `İ` (lists saved by older versions)
            '\u{307}' => {}
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

fn same_provider(typed: &str, id: &str) -> bool {
    typed.trim().eq_ignore_ascii_case(id) || (!typed.is_ascii() && fold_provider_id(typed).eq_ignore_ascii_case(id))
}

/// Provider lists typed by hand ("Groq") match the id case-insensitively.
fn has_provider(list: &[String], id: &str) -> bool {
    list.iter().any(|p| same_provider(p, id))
}

fn passes(m: &ModelInfo, prefs: &RoutingPrefs, needs: &Needs) -> bool {
    if !prefs.only.is_empty() && !has_provider(&prefs.only, &m.provider) {
        return false;
    }
    if has_provider(&prefs.ignore, &m.provider) {
        return false;
    }
    if prefs.free_only && !m.free {
        return false;
    }
    if let Pricing::PerMillion { input, output } = &m.pricing {
        if prefs.max_price_input.is_some_and(|c| *input > c) || prefs.max_price_output.is_some_and(|c| *output > c) {
            return false;
        }
    }
    if prefs.require_capabilities {
        if needs.tools && !m.capabilities.tools {
            return false;
        }
        if needs.vision && !m.capabilities.vision {
            return false;
        }
    }
    true
}

/// Names the routing filters that removed every candidate (S2-94): each active filter that, turned off alone,
/// leaves a candidate; else all active filters when only turning them all off does. `found(prefs)` says whether
/// routing with those prefs has a candidate. Empty when no filter is to blame (no provider, no key, no model).
/// Names: `only`, `ignore`, `free-only`, `capabilities`. A cost cap is not named (no money wording in the app).
pub(crate) fn blocking_filters(prefs: &RoutingPrefs, needs: &Needs, found: impl Fn(&RoutingPrefs) -> bool) -> Vec<&'static str> {
    type Relax = fn(&mut RoutingPrefs);
    let mut active: Vec<(&'static str, Relax)> = Vec::new();
    if !prefs.only.is_empty() {
        active.push(("only", |p| p.only.clear()));
    }
    if !prefs.ignore.is_empty() {
        active.push(("ignore", |p| p.ignore.clear()));
    }
    if prefs.free_only {
        active.push(("free-only", |p| p.free_only = false));
    }
    if prefs.require_capabilities && (needs.tools || needs.vision) {
        active.push(("capabilities", |p| p.require_capabilities = false));
    }
    let alone: Vec<&'static str> = active
        .iter()
        .filter(|(_, relax)| {
            let mut p = prefs.clone();
            relax(&mut p);
            found(&p)
        })
        .map(|(name, _)| *name)
        .collect();
    if !alone.is_empty() || active.len() < 2 {
        return alone;
    }
    let mut p = prefs.clone();
    for (_, relax) in &active {
        relax(&mut p);
    }
    if found(&p) {
        active.iter().map(|(name, _)| *name).collect()
    } else {
        Vec::new()
    }
}

/// `" Blocking routing filter: only, free-only."`, or empty (see [`blocking_filters`]).
fn blocking_filter_note(prefs: &RoutingPrefs, needs: &Needs, found: impl Fn(&RoutingPrefs) -> bool) -> String {
    let names = blocking_filters(prefs, needs, found);
    if names.is_empty() {
        String::new()
    } else {
        format!(" Blocking routing filter: {}.", names.join(", "))
    }
}

fn has_tag(m: &ModelInfo, tag: &str) -> bool {
    m.tags.iter().any(|t| t == tag)
}

/// May Auto (or an automatic fallback) pick this model? Experimental CLI bridges never; subscription CLIs and trial
/// allowances only when the user allowed them for Auto or asked for that tag (`tags` of an Auto target).
pub(crate) fn auto_allowed(m: &ModelInfo, tier: ProviderTier, prefs: &RoutingPrefs, tags: &[String]) -> bool {
    let asked = |t: &str| tags.iter().any(|x| x == t);
    if has_tag(m, model_label::EXPERIMENTAL) {
        return false;
    }
    if tier == ProviderTier::Subscription && !prefs.auto_subscriptions && !asked(model_label::SUBSCRIPTION) {
        return false;
    }
    if has_tag(m, model_label::TRIAL) && !prefs.auto_trial && !asked(model_label::TRIAL) {
        return false;
    }
    true
}

/// A tag the router adds for the picker (`pm_types::model_label`), not one that describes what the model is good at.
fn is_label_tag(t: &str) -> bool {
    [model_label::SUBSCRIPTION, model_label::TRIAL, model_label::EXPERIMENTAL, model_label::BEST_EFFORT, model_label::UNVERIFIED].contains(&t)
        || t.starts_with(model_label::VERIFIED_PREFIX)
}

fn quality(m: &ModelInfo, tier: ProviderTier) -> f64 {
    let has = |t: &str| m.tags.iter().any(|x| x == t);
    let mut q = 0.0;
    if has("reasoning") {
        q += 3.0;
    }
    if has("coding") {
        q += 1.0;
    }
    if has("large-context") {
        q += 1.0;
    }
    if has("small") {
        q -= 3.0;
    }
    if has("fast") {
        q -= 0.5;
    }
    if tier == ProviderTier::Subscription || tier == ProviderTier::Paid {
        q += 1.0;
    }
    q += (m.context_window.unwrap_or(8_000) as f64 / 200_000.0).min(3.0);
    q
}

struct Scored {
    mref: ModelRef,
    /// Failed hard several times recently: ranked after every healthy candidate for a while.
    demoted: bool,
    free_rank: u8,
    /// Keyless hosted gateway (tiny per-IP limits, may log prompts): after providers the user added a key for.
    anonymous: bool,
    /// A free model nobody has checked yet: after verified ones.
    unverified: bool,
    small: bool,
    price: f64,
    err_bucket: u32,
    ttft_bin: u32,
    ttft: f64,
    tps: f64,
    quality: f64,
}

fn cmp_f(a: f64, b: f64) -> Ordering {
    a.total_cmp(&b)
}

fn cmp_scored(sort: RouteSort, a: &Scored, b: &Scored) -> Ordering {
    let by_stats = |a: &Scored, b: &Scored| {
        a.err_bucket
            .cmp(&b.err_bucket)
            .then(a.ttft_bin.cmp(&b.ttft_bin))
            .then(cmp_f(b.tps, a.tps))
            .then(cmp_f(b.quality, a.quality))
    };
    let ord = match sort {
        RouteSort::FreeFirst => a
            .free_rank
            .cmp(&b.free_rank)
            .then(a.anonymous.cmp(&b.anonymous))
            .then(a.unverified.cmp(&b.unverified))
            .then(a.small.cmp(&b.small))
            .then_with(|| by_stats(a, b)),
        RouteSort::Price => cmp_f(a.price, b.price).then_with(|| by_stats(a, b)),
        RouteSort::Throughput => cmp_f(b.tps, a.tps).then(a.free_rank.cmp(&b.free_rank)).then(cmp_f(b.quality, a.quality)),
        RouteSort::Latency => cmp_f(a.ttft, b.ttft).then(a.free_rank.cmp(&b.free_rank)).then(cmp_f(b.quality, a.quality)),
        RouteSort::Quality => cmp_f(b.quality, a.quality).then(a.free_rank.cmp(&b.free_rank)).then(a.err_bucket.cmp(&b.err_bucket)),
    };
    // a keyless (best effort) model only when no keyed model is healthy, whatever the sort
    a.demoted.cmp(&b.demoted).then(a.anonymous.cmp(&b.anonymous)).then(ord).then_with(|| a.mref.cmp(&b.mref))
}

/// Observes a stream to record TTFT / throughput / errors when it ends or is dropped.
struct Tracker {
    router: std::sync::Weak<Router>,
    mref: ModelRef,
    started: Instant,
    ttft_ms: u64,
    first_at: Instant,
    last_at: Instant,
    chars: u64,
    out_tokens: u64,
    in_tokens: u64,
    error: Option<String>,
    ctx: Option<pm_types::usage_ctx::UsageCtx>,
    /// The stream said it was done (`StreamEvent::Done`).
    done: bool,
    /// The stream ran to its end (set by the marker chained after it).
    ended: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// `UsageRecord::error` of a request the caller stopped before the model finished (Stop, a cancelled run): `ok` stays
/// true (nothing failed), and the Usage page counts these on their own (S2-103).
pub const USAGE_STOPPED: &str = "stopped";

impl Tracker {
    fn observe(&mut self, item: &Result<StreamEvent, ProviderError>) {
        self.last_at = Instant::now();
        match item {
            Ok(StreamEvent::TextDelta { text }) | Ok(StreamEvent::ThinkingDelta { text, .. }) => {
                self.chars += text.chars().count() as u64;
            }
            Ok(StreamEvent::ToolCallDelta { arguments_delta, .. }) => {
                self.chars += arguments_delta.chars().count() as u64;
            }
            Ok(StreamEvent::Usage { usage }) => {
                self.out_tokens = usage.output_tokens;
                self.in_tokens = usage.input_tokens;
            }
            Ok(StreamEvent::Done { .. }) => self.done = true,
            Ok(_) => {}
            Err(e) => self.error = Some(scrub_account_ids(&e.to_string())),
        }
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        let Some(router) = self.router.upgrade() else { return };
        let now = now_ms();
        let tokens = if self.out_tokens > 0 { self.out_tokens } else { self.chars / 4 };
        let gen = self.last_at.duration_since(self.first_at).as_secs_f64();
        let tps = if tokens >= 8 && gen > 0.05 { Some(tokens as f64 / gen) } else { None };
        // Never panic in Drop (a poisoned lock while unwinding would abort the process).
        let flush = match router.stats.lock() {
            Ok(mut b) => {
                b.record_ok(&self.mref, self.ttft_ms, tps, now);
                if self.error.is_some() {
                    b.record_mid_error(&self.mref, now);
                }
                b.dirty && now - b.last_flush > STATS_FLUSH_MS
            }
            Err(_) => false,
        };
        if let Ok(mut st) = router.st.write() {
            // the same tokens the Usage page counts: what was sent and what came back
            st.bump_usage(&self.mref.provider, self.in_tokens + tokens, now);
        }
        // dropped before the model finished and without an error: the caller stopped it
        let stopped = self.error.is_none() && !self.done && !self.ended.load(std::sync::atomic::Ordering::SeqCst);
        let rec = UsageRecord {
            id: new_id(),
            session_id: self.ctx.as_ref().and_then(|c| c.session_id.clone()),
            model: self.mref.clone(),
            input_tokens: self.in_tokens,
            output_tokens: tokens,
            cost_usd: 0.0,
            ttft_ms: Some(self.ttft_ms),
            duration_ms: self.started.elapsed().as_millis() as u64,
            ok: self.error.is_none(),
            error: if stopped { Some(USAGE_STOPPED.to_string()) } else { self.error.clone() },
            source: self.ctx.as_ref().map(|c| c.source.clone()).unwrap_or_else(|| "chat".into()),
            created_at: now,
        };
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            let r = router.clone();
            h.spawn(async move {
                let _ = r.store.record_usage(&rec).await;
                if flush {
                    r.flush_stats().await;
                }
            });
        }
    }
}

impl Router {
    // ------------------------------------------------------------ credentials

    pub(crate) fn key_plan(&self, cfg: &ProviderConfig, now: i64, honor_cooldown: bool) -> Vec<PlanItem> {
        self.key_plan_rot(cfg, now, honor_cooldown, 0)
    }

    pub(crate) fn key_plan_rot(&self, cfg: &ProviderConfig, now: i64, honor_cooldown: bool, rot: usize) -> Vec<PlanItem> {
        let st = self.st.read().unwrap();
        if honor_cooldown && st.provider_cooldown.get(&cfg.id).is_some_and(|&t| t > now) {
            return Vec::new();
        }
        // Keyless providers that declare an `api_key_env` accept an OPTIONAL key (stored or env)
        // that lifts anonymous limits (LLM7, OVH); without one they stay anonymous.
        let optional_key = cfg.auth == AuthMethod::None
            && cfg.tier != ProviderTier::Local
            && cfg.api_key_env.is_some()
            && (st.keys.get(&cfg.id).is_some_and(|k| k.iter().any(|k| k.enabled)) || env_key(cfg).is_some());
        match cfg.auth {
            AuthMethod::ApiKey | AuthMethod::None if cfg.auth == AuthMethod::ApiKey || optional_key => {
                let stored = st.keys.get(&cfg.id).cloned().unwrap_or_default();
                if stored.is_empty() {
                    return match env_key(cfg) {
                        Some(k) => vec![PlanItem { label: Some("env".into()), env_secret: Some(k) }],
                        None => Vec::new(),
                    };
                }
                let mut v: Vec<KeyInfo> = stored
                    .into_iter()
                    .filter(|k| k.enabled && (!honor_cooldown || k.cooldown_until.is_none_or(|t| t <= now)))
                    .collect();
                v.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.label.cmp(&b.label)));
                // Spread load over keys that share the same priority.
                let mut i = 0;
                while i < v.len() {
                    let mut j = i + 1;
                    while j < v.len() && v[j].priority == v[i].priority {
                        j += 1;
                    }
                    let n = j - i;
                    if n > 1 {
                        v[i..j].rotate_left(rot % n);
                    }
                    i = j;
                }
                v.into_iter().map(|k| PlanItem { label: Some(k.label), env_secret: None }).collect()
            }
            _ => vec![PlanItem { label: None, env_secret: None }],
        }
    }

    /// When a provider whose keys are all parked becomes usable again: the provider-level cooldown if one
    /// is running, else the earliest enabled key that leaves its cooldown.
    fn provider_wake(&self, provider_id: &str, now: i64) -> Option<i64> {
        let st = self.st.read().unwrap();
        if let Some(&t) = st.provider_cooldown.get(provider_id).filter(|&&t| t > now) {
            return Some(t);
        }
        st.keys
            .get(provider_id)?
            .iter()
            .filter(|k| k.enabled)
            .filter_map(|k| k.cooldown_until)
            .filter(|&t| t > now)
            .min()
    }

    pub(crate) async fn resolve_cred(
        &self,
        cfg: &ProviderConfig,
        item: PlanItem,
        cache: &mut HashMap<(String, String), Option<String>>,
    ) -> Option<Cred> {
        let Some(label) = item.label else {
            return Some(Cred { label: None, secret: None });
        };
        if let Some(s) = item.env_secret {
            return Some(Cred { label: Some(label), secret: Some(s) });
        }
        let ck = (cfg.id.clone(), label.clone());
        let secret = match cache.get(&ck) {
            Some(s) => s.clone(),
            None => {
                let s = self.secrets.get(&cfg.id, &label).await;
                cache.insert(ck, s.clone());
                s
            }
        };
        secret.map(|s| Cred { label: Some(label), secret: Some(s) })
    }

    // ------------------------------------------------------------ candidates

    /// The free tokens-per-minute limit of a free model when the prompt is larger than it (the provider would refuse
    /// the request whatever the key), else `None`.
    pub(crate) fn tpm_too_small(&self, m: &ModelInfo, needs: &Needs) -> Option<u32> {
        if needs.prompt_tokens == 0 || !m.free {
            return None;
        }
        let tpm = self.st.read().unwrap().config(&m.provider)?.free_tier?.tpm?;
        (needs.prompt_tokens > u64::from(tpm)).then_some(tpm)
    }

    /// Models of providers that can serve a request right now, with their tier.
    fn usable_models(&self, now: i64) -> Vec<(ModelInfo, ProviderTier)> {
        let st = self.st.read().unwrap();
        st.all_configs()
            .iter()
            .filter(|c| st.is_usable(c, now))
            .flat_map(|c| st.provider_models(c).into_iter().map(move |m| (m, c.tier)))
            .filter(|(m, _)| !st.is_gone(&m.model_ref().to_string(), now))
            .collect()
    }

    fn score(&self, m: &ModelInfo, tier: ProviderTier) -> Scored {
        let mref = m.model_ref();
        let (err_rate, ttft, tps, recent) = {
            let b = self.stats.lock().unwrap();
            match b.get(&mref) {
                Some(a) => (a.error_rate(), a.p50_ttft().map(|v| v as f64), a.p50_tps(), a.recent_hard_failures(now_ms())),
                None => (0.0, None, None, 0),
            }
        };
        let ttft = ttft.unwrap_or(1500.0);
        let price = match &m.pricing {
            _ if m.free => 0.0,
            Pricing::PerMillion { input, output } => input + output,
            _ => 1e9,
        };
        let anonymous = {
            let st = self.st.read().unwrap();
            st.config(&m.provider).is_some_and(|c| st.is_anonymous(&c))
        };
        Scored {
            demoted: recent >= crate::stats::DEMOTE_AFTER_FAILURES,
            // free, then a trial allowance (only here when allowed), then paid
            free_rank: if m.free { 0 } else if has_tag(m, model_label::TRIAL) { 1 } else { 2 },
            anonymous,
            unverified: has_tag(m, model_label::UNVERIFIED),
            small: m.tags.iter().any(|t| t == "small"),
            price,
            err_bucket: (err_rate * 10.0).floor() as u32,
            ttft_bin: (ttft / 500.0).floor() as u32,
            ttft,
            tps: tps.unwrap_or(50.0),
            quality: quality(m, tier),
            mref,
        }
    }

    pub(crate) fn auto_candidates(&self, tags: &[String], prefs: &RoutingPrefs, needs: &Needs) -> Vec<ModelRef> {
        let now = now_ms();
        let mut scored: Vec<Scored> = self
            .usable_models(now)
            .iter()
            .filter(|(m, tier)| {
                auto_allowed(m, *tier, prefs, tags)
                    && passes(m, prefs, needs)
                    && tags.iter().all(|t| model_has_tag(m, Some(*tier), t))
                    && self.tpm_too_small(m, needs).is_none()
            })
            .map(|(m, tier)| self.score(m, *tier))
            .collect();
        scored.sort_by(|a, b| cmp_scored(prefs.sort, a, b));
        let mut out: Vec<ModelRef> = Vec::new();
        for s in scored {
            if !out.contains(&s.mref) {
                out.push(s.mref);
            }
        }
        if !prefs.order.is_empty() {
            let pos = |m: &ModelRef| prefs.order.iter().position(|p| same_provider(p, &m.provider)).unwrap_or(usize::MAX);
            out.sort_by_key(|m| pos(m)); // stable
        }
        out
    }

    /// When Auto found nothing but a usable subscription CLI or trial model was left out: say how to allow it.
    fn auto_left_out_hint(&self, tags: &[String], prefs: &RoutingPrefs) -> &'static str {
        let models = self.usable_models(now_ms());
        let left_out = |t: &str| models.iter().any(|(m, tier)| has_tag(m, t) && !has_tag(m, model_label::EXPERIMENTAL) && !auto_allowed(m, *tier, prefs, tags));
        if left_out(model_label::SUBSCRIPTION) {
            " Signed-in subscription apps are used by Auto only when you allow them under Routing, or pick one of their models."
        } else if left_out(model_label::TRIAL) {
            " Trial providers are used by Auto only when you allow them under Routing, or pick one of their models."
        } else {
            ""
        }
    }

    /// Similar models (same capability needs, shared tags, prefer free) to try after the
    /// explicitly requested ones failed.
    fn equivalents(&self, primary: &ModelRef, prefs: &RoutingPrefs, needs: &Needs, exclude: &HashSet<ModelRef>) -> Vec<ModelRef> {
        let now = now_ms();
        let info = self.st.read().unwrap().find_model(primary);
        let ptags: Vec<String> = info
            .as_ref()
            .map(|i| i.tags.iter().filter(|t| *t != "general" && !is_label_tag(t)).cloned().collect())
            .unwrap_or_default();
        // a fallback stays in the primary's own kind: a picked subscription or trial model may fall back to another
        let allowed_by_primary: Vec<String> = info.as_ref().map(|i| i.tags.clone()).unwrap_or_default();
        let pctx = info.as_ref().and_then(|i| i.context_window).unwrap_or(0) as i64;
        let mut cands: Vec<(Scored, usize, i64)> = self
            .usable_models(now)
            .iter()
            .filter(|(m, tier)| {
                !exclude.contains(&m.model_ref())
                    && auto_allowed(m, *tier, prefs, &allowed_by_primary)
                    && passes(m, prefs, needs)
                    && self.tpm_too_small(m, needs).is_none()
            })
            .filter_map(|(m, tier)| {
                let overlap = m.tags.iter().filter(|t| ptags.contains(t)).count();
                if !ptags.is_empty() && overlap == 0 {
                    return None;
                }
                let cdiff = (m.context_window.unwrap_or(0) as i64 - pctx).abs();
                Some((self.score(m, *tier), overlap, cdiff))
            })
            .collect();
        cands.sort_by(|a, b| {
            a.0.demoted
                .cmp(&b.0.demoted)
                .then(a.0.free_rank.cmp(&b.0.free_rank))
                .then(b.1.cmp(&a.1))
                .then(a.0.err_bucket.cmp(&b.0.err_bucket))
                .then(a.2.cmp(&b.2))
                .then(cmp_f(b.0.quality, a.0.quality))
                .then(a.0.mref.cmp(&b.0.mref))
        });
        cands.into_iter().map(|c| c.0.mref).take(3).collect()
    }

    /// Filters an explicit list (Model / Preset target) by prefs and capabilities.
    fn filter_explicit(&self, list: Vec<ModelRef>, prefs: &RoutingPrefs, needs: &Needs) -> Vec<ModelRef> {
        let st = self.st.read().unwrap();
        let mut out: Vec<ModelRef> = Vec::new();
        for m in list {
            if out.contains(&m) {
                continue;
            }
            if !prefs.only.is_empty() && !has_provider(&prefs.only, &m.provider) {
                continue;
            }
            if has_provider(&prefs.ignore, &m.provider) {
                continue;
            }
            match st.find_model(&m) {
                Some(info) => {
                    if !passes(&info, prefs, needs) {
                        continue;
                    }
                }
                None => {
                    // Unknown model (live-only id): cannot verify, but honour free_only.
                    if prefs.free_only {
                        let free_tier = st.config(&m.provider).is_some_and(|c| {
                            c.tier == ProviderTier::Local || m.model.ends_with(":free") || m.model.ends_with("-free")
                        });
                        if !free_tier {
                            continue;
                        }
                    }
                }
            }
            out.push(m);
        }
        out
    }

    // ------------------------------------------------------------ failure handling

    async fn on_failure(&self, mref: &ModelRef, cred: &Cred, err: &ProviderError, started: Instant) {
        let now = now_ms();
        let hard = !matches!(
            err,
            ProviderError::RateLimited { .. } | ProviderError::QuotaExhausted { .. } | ProviderError::Auth { .. } | ProviderError::ContextTooLong { .. } | ProviderError::Cancelled
        );
        self.stats.lock().unwrap().record_error(mref, now, hard);
        // provider texts carry account / organisation / project ids: never store or show them
        let msg = scrub_account_ids(&err.to_string());
        let mut persist_key = false;
        let mut persist_cd = false;
        {
            let mut st = self.st.write().unwrap();
            let model_key = mref.to_string();
            // About the model, not the key: a retired / unknown model, or one this account has to pay for.
            if matches!(err, ProviderError::ModelNotFound { .. }) {
                st.model_gone.insert(model_key.clone(), now + GONE_MODEL_MS);
                persist_cd = true;
            }
            let payment = payment_required(err);
            if payment {
                st.model_cooldown.insert(model_key.clone(), now + PAYMENT_MODEL_COOLDOWN_MS);
                persist_cd = true;
            }
            // A sign-in CLI that cannot start or whose login expired is not ready until a later check finds it ready.
            if st.config(&mref.provider).is_some_and(|c| c.auth == AuthMethod::CliLogin) {
                let r = st.cli_ready.entry(mref.provider.clone()).or_default();
                let problem = cli_sign_in_problem(&msg);
                match err {
                    ProviderError::Unsupported { .. } => r.installed = Some(false),
                    ProviderError::Auth { .. } => r.logged_in = Some(false),
                    _ if problem.is_some() => r.logged_in = Some(false),
                    _ => {}
                }
                if r.logged_in == Some(false) && problem.is_some() {
                    r.problem = problem;
                    r.problem_at = now;
                }
            }
            let until = match err {
                ProviderError::RateLimited { retry_after_ms, .. } => {
                    Some(now + retry_after_ms.unwrap_or(DEFAULT_RATE_COOLDOWN_MS).min(MAX_COOLDOWN_MS) as i64)
                }
                // only a daily / account-wide quota parks the key for long
                ProviderError::QuotaExhausted { .. } if !payment => Some(now + QUOTA_COOLDOWN_MS),
                _ => None,
            };
            let is_auth = matches!(err, ProviderError::Auth { .. });
            let key_label = cred.label.as_deref().filter(|l| *l != "env");
            match key_label {
                Some(label) => {
                    if let Some(k) = st.keys.get_mut(&mref.provider).and_then(|l| l.iter_mut().find(|k| k.label == label)) {
                        if let Some(u) = until {
                            k.cooldown_until = Some(u);
                            k.last_error = Some(msg.clone());
                            persist_key = true;
                        }
                        if is_auth {
                            k.enabled = false;
                            k.last_error = Some(msg.clone());
                            persist_key = true;
                        }
                    }
                }
                None => {
                    // keyless provider or env key: provider-level cooldown
                    if let Some(u) = until {
                        // anonymous endpoints limit per model: do not lock out the whole provider
                        st.model_cooldown.insert(mref.to_string(), u);
                        persist_cd = true;
                    } else if is_auth {
                        let keyless = st.config(&mref.provider).is_some_and(|c| c.auth == AuthMethod::None);
                        if keyless {
                            // Anonymous gateways (Kilo, OVH...) serve some models only to signed-in
                            // users: a 401 means "this model needs sign-in", not "provider broken".
                            st.model_cooldown.insert(mref.to_string(), now + KEYLESS_MODEL_AUTH_COOLDOWN_MS);
                        } else {
                            st.provider_cooldown.insert(mref.provider.clone(), now + AUTH_PROVIDER_COOLDOWN_MS);
                        }
                        persist_cd = true;
                    }
                }
            }
            let keyless_model_auth = is_auth
                && key_label.is_none()
                && st.config(&mref.provider).is_some_and(|c| c.auth == AuthMethod::None);
            if is_auth && !keyless_model_auth {
                st.health.insert(mref.provider.clone(), (ProviderHealth::AuthError, Some(msg.clone())));
            } else if until.is_some() {
                st.health.insert(mref.provider.clone(), (ProviderHealth::RateLimited, Some(msg.clone())));
            } else if matches!(err, ProviderError::Network { .. } | ProviderError::Server { .. }) {
                st.health.insert(mref.provider.clone(), (ProviderHealth::Down, Some(msg.clone())));
            }
        }
        if persist_key {
            self.persist_keys(&mref.provider).await;
        }
        if persist_cd {
            self.persist_cooldowns().await;
        }
        let uctx = pm_types::usage_ctx::current();
        let rec = UsageRecord {
            id: new_id(),
            session_id: uctx.as_ref().and_then(|c| c.session_id.clone()),
            model: mref.clone(),
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: 0.0,
            ttft_ms: None,
            duration_ms: started.elapsed().as_millis() as u64,
            ok: false,
            error: Some(msg),
            source: uctx.map(|c| c.source).unwrap_or_else(|| "chat".into()),
            created_at: now,
        };
        let store = self.store.clone();
        tokio::spawn(async move {
            let _ = store.record_usage(&rec).await;
        });
    }

    async fn on_success(&self, mref: &ModelRef, cred: &Cred) {
        let mut changed = false;
        let cd_changed: bool;
        {
            let mut st = self.st.write().unwrap();
            if let Some(label) = cred.label.as_deref() {
                if let Some(k) = st.keys.get_mut(&mref.provider).and_then(|l| l.iter_mut().find(|k| k.label == label)) {
                    if k.last_error.is_some() {
                        k.last_error = None;
                        changed = true;
                    }
                }
            }
            cd_changed = st.provider_cooldown.remove(&mref.provider).is_some() | st.model_cooldown.remove(&mref.to_string()).is_some();
            // a sign-in CLI that just answered is signed in, whatever an earlier run said
            if let Some(r) = st.cli_ready.get_mut(&mref.provider) {
                *r = crate::state::CliReadiness { installed: Some(true), logged_in: Some(true), ..Default::default() };
            }
            let h = st.health.entry(mref.provider.clone()).or_insert((ProviderHealth::Unknown, None));
            if h.0 != ProviderHealth::Ok {
                *h = (ProviderHealth::Ok, None);
            }
        }
        if changed {
            self.persist_keys(&mref.provider).await;
        }
        if cd_changed {
            self.persist_cooldowns().await;
        }
    }

    // ------------------------------------------------------------ main entry

    pub(crate) async fn route_chat(
        &self,
        target: &RouteTarget,
        prefs: &RoutingPrefs,
        mut req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<(ModelRef, ChatStream), ProviderError> {
        let needs = Needs::of(&req);
        let mut prefs = prefs.clone();

        // the requested models before the routing filters, to name the filter that removed them all
        let mut requested: Vec<ModelRef> = Vec::new();
        let (list, explicit): (Vec<ModelRef>, bool) = match target {
            RouteTarget::Model { model, fallbacks } => {
                let chain: Vec<ModelRef> = std::iter::once(model.clone()).chain(fallbacks.iter().cloned()).collect();
                requested = chain.clone();
                (self.filter_explicit(chain, &prefs, &needs), true)
            }
            RouteTarget::Auto { tags } => (self.auto_candidates(tags, &prefs, &needs), false),
            RouteTarget::Preset { slug } => {
                let preset = self
                    .load_preset(slug)
                    .await
                    .map_err(|e| ProviderError::other(format!("loading preset '{slug}' failed: {e}")))?
                    .ok_or_else(|| ProviderError::ModelNotFound { message: format!("preset '{slug}' not found") })?;
                // The preset editor shows a complete routing form: what it says applies, in both directions (it can
                // turn fallbacks back on or clear an ignore list), instead of only being able to tighten the global one.
                prefs = preset.routing.clone();
                if req.system.is_none() {
                    req.system = preset.system_prompt.clone();
                }
                if req.temperature.is_none() {
                    req.temperature = preset.temperature;
                }
                if req.max_tokens.is_none() {
                    req.max_tokens = preset.max_tokens;
                }
                requested = preset.models.clone();
                (self.filter_explicit(preset.models.clone(), &prefs, &needs), true)
            }
        };
        let primary = match target {
            RouteTarget::Model { model, .. } => Some(model.clone()),
            RouteTarget::Preset { .. } => list.first().cloned(),
            RouteTarget::Auto { .. } => None,
        };
        let mut list = list;
        if !prefs.allow_fallbacks {
            list.truncate(1);
        }
        if list.is_empty() {
            let why = match target {
                RouteTarget::Auto { tags } => format!(
                    "no usable model matches tags {tags:?}{}{}. Enable a provider and add a key (or start a local runtime) in Settings.{}{}",
                    if needs.tools { " + tool support" } else { "" },
                    if needs.vision { " + vision" } else { "" },
                    self.auto_left_out_hint(tags, &prefs),
                    blocking_filter_note(&prefs, &needs, |p| !self.auto_candidates(tags, p, &needs).is_empty()),
                ),
                _ => format!(
                    "none of the requested models passed the routing filters (only/ignore/free-only/capabilities){}",
                    blocking_filter_note(&prefs, &needs, |p| !self.filter_explicit(requested.clone(), p, &needs).is_empty()),
                ),
            };
            return Err(ProviderError::ModelNotFound { message: why });
        }

        let rot = self.rr.fetch_add(1, AtomicOrdering::Relaxed);
        let mut queue: VecDeque<ModelRef> = list.into();
        let mut seen: HashSet<ModelRef> = queue.iter().cloned().collect();
        let mut skip: HashSet<(String, String)> = HashSet::new();
        let mut secret_cache: HashMap<(String, String), Option<String>> = HashMap::new();
        let mut tried: Vec<String> = Vec::new();
        let mut attempts = 0usize;
        let mut last_err: Option<ProviderError> = None;
        let mut prev_failed: Option<(ModelRef, String)> = None;
        // Candidates passed over without a call (cooling down, no key, retired...): reported as fallbacks to the next
        // model that is really tried, so the run shows why its first choices were not used.
        let mut skipped: Vec<(ModelRef, String)> = Vec::new();
        let note_skip = |skipped: &mut Vec<(ModelRef, String)>, tried: &mut Vec<String>, mref: &ModelRef, why: String| {
            tried.push(format!("{mref}: {why}"));
            if skipped.len() < MAX_SKIP_EVENTS && !skipped.iter().any(|(m, _)| m == mref) {
                skipped.push((mref.clone(), why));
            }
        };
        // Earliest moment one of the candidates skipped as "cooling down" frees up (not some unrelated provider).
        let mut wake: Option<i64> = None;
        let mut extended = !(explicit && prefs.allow_fallbacks && primary.is_some());

        'outer: loop {
            let Some(mref) = queue.pop_front() else {
                if !extended && last_err.as_ref().is_some_and(|e| e.should_fallback()) {
                    extended = true;
                    if let Some(p) = &primary {
                        for e in self.equivalents(p, &prefs, &needs, &seen) {
                            seen.insert(e.clone());
                            queue.push_back(e);
                        }
                    }
                    continue;
                }
                break;
            };
            if skip.contains(&(mref.provider.clone(), mref.model.clone())) {
                continue;
            }
            let Some(cfg) = self.st.read().unwrap().config(&mref.provider) else {
                note_skip(&mut skipped, &mut tried, &mref, "unknown provider".into());
                continue;
            };
            if self.st.read().unwrap().is_media_only(&cfg) {
                note_skip(&mut skipped, &mut tried, &mref, "image, video and speech provider (no chat models)".into());
                continue;
            }
            // The user's switch counts for a named model too, and a sign-in CLI that is not on this machine cannot run:
            // the same rule the alias list resolves by.
            let off = {
                let st = self.st.read().unwrap();
                if st.enabled.get(&cfg.id) == Some(&false) {
                    Some(SWITCHED_OFF)
                } else if cfg.auth == AuthMethod::CliLogin && !cli_installed(&cfg) {
                    Some(NOT_INSTALLED)
                } else {
                    None
                }
            };
            if let Some(why) = off {
                note_skip(&mut skipped, &mut tried, &mref, why.into());
                continue;
            }
            let now = now_ms();
            if self.st.read().unwrap().is_gone(&mref.to_string(), now) {
                note_skip(&mut skipped, &mut tried, &mref, "no longer available (the provider answered 404/410)".into());
                continue;
            }
            let info = self.st.read().unwrap().find_model(&mref);
            if let Some(tpm) = info.as_ref().and_then(|m| self.tpm_too_small(m, &needs)) {
                let why = format!("the prompt (about {} tokens) is over its free limit of {tpm} tokens per minute", needs.prompt_tokens);
                note_skip(&mut skipped, &mut tried, &mref, why);
                continue;
            }
            let model_cd = self.st.read().unwrap().model_cooldown.get(&mref.to_string()).copied().filter(|&t| t > now);
            if let Some(t) = model_cd {
                wake = Some(wake.map_or(t, |w| w.min(t)));
                note_skip(&mut skipped, &mut tried, &mref, "cooling down after a rate limit".into());
                continue;
            }
            let plan = self.key_plan_rot(&cfg, now, true, rot);
            if plan.is_empty() {
                // Keys that exist but are parked after a rate limit are a "wait", not a "add a key": the
                // final error (and the UI) must tell the two apart.
                let cooling = !self.key_plan(&cfg, now, false).is_empty();
                if cooling {
                    if let Some(t) = self.provider_wake(&cfg.id, now) {
                        wake = Some(wake.map_or(t, |w| w.min(t)));
                    }
                }
                let why = if cooling { "key(s) cooling down after an earlier error" } else { "no usable key (missing or disabled)" };
                note_skip(&mut skipped, &mut tried, &mref, why.into());
                continue;
            }
            for item in plan {
                let Some(cred) = self.resolve_cred(&cfg, item, &mut secret_cache).await else {
                    tried.push(format!("{mref}: stored key secret missing"));
                    continue;
                };
                if attempts >= MAX_ATTEMPTS {
                    break 'outer;
                }
                if cancel.is_cancelled() {
                    return Err(ProviderError::Cancelled);
                }
                attempts += 1;
                let (run_id, session_id) = run_ids();
                for (from, reason) in skipped.drain(..).chain(prev_failed.take()) {
                    if from != mref {
                        self.emit(AgentEvent::ModelFallback { run_id: run_id.clone(), session_id: session_id.clone(), from, to: mref.clone(), reason });
                    }
                }
                let provider = self.factory.build(&cfg, cred.secret.clone());
                let mut r = req.clone();
                r.model = mref.model.clone();
                let started = Instant::now();
                let open = async {
                    let mut s = provider.chat_stream(r, cancel.clone()).await?;
                    match s.next().await {
                        Some(Ok(ev)) => Ok((ev, s)),
                        Some(Err(e)) => Err(e),
                        None => Err(ProviderError::Server { status: 0, message: "provider closed the stream without any event".into() }),
                    }
                };
                let outcome = tokio::select! {
                    _ = cancel.cancelled() => Err(ProviderError::Cancelled),
                    r = tokio::time::timeout(FIRST_EVENT_TIMEOUT, open) => match r {
                        Ok(x) => x,
                        Err(_) => Err(ProviderError::network("timed out waiting for the first token")),
                    },
                };
                match outcome {
                    Ok((first, rest)) => {
                        let first_at = Instant::now();
                        let ttft_ms = started.elapsed().as_millis() as u64;
                        self.on_success(&mref, &cred).await;
                        let mut tracker = Tracker {
                            router: self.me.clone(),
                            mref: mref.clone(),
                            started,
                            ttft_ms,
                            first_at,
                            last_at: first_at,
                            chars: 0,
                            out_tokens: 0,
                            in_tokens: 0,
                            error: None,
                            ctx: pm_types::usage_ctx::current(),
                            done: false,
                            ended: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                        };
                        let ended = tracker.ended.clone();
                        // polled only once the provider's stream is exhausted
                        let end_marker = futures::stream::once(async move {
                            ended.store(true, std::sync::atomic::Ordering::SeqCst);
                        })
                        .filter_map(|_| async { None });
                        let stream = futures::stream::once(async move { Ok(first) })
                            .chain(rest)
                            .map(move |item| {
                                tracker.observe(&item);
                                item
                            })
                            .chain(end_marker);
                        return Ok((mref, Box::pin(stream)));
                    }
                    Err(ProviderError::Cancelled) => return Err(ProviderError::Cancelled),
                    Err(e) => {
                        if matches!(e, ProviderError::Cancelled) {
                            return Err(e);
                        }
                        tried.push(format!(
                            "{mref}{}: {}",
                            cred.label.as_deref().map(|l| format!(" [key {l}]")).unwrap_or_default(),
                            short(&e)
                        ));
                        self.on_failure(&mref, &cred, &e, started).await;
                        // With a specific model a 400 is the caller's mistake and surfaces at once. With `auto` it just
                        // means THIS candidate cannot serve the request (odd model, provider-side "returned error"):
                        // park it for a while and try the next one.
                        let auto_bad_request = matches!(target, RouteTarget::Auto { .. }) && matches!(e, ProviderError::BadRequest { .. });
                        if auto_bad_request {
                            self.st.write().unwrap().model_cooldown.insert(mref.to_string(), now_ms() + AUTO_BAD_REQUEST_COOLDOWN_MS);
                            self.persist_cooldowns().await;
                        } else if !e.should_fallback() {
                            return Err(e);
                        }
                        // Errors that are about the model or the endpoint, not the key: another key of the same
                        // model would fail the same way (and a first-token timeout would cost minutes per key).
                        // A 402 is about the model on this account (another key of the same account type would be asked
                        // to pay as well), so it is not retried with the next key either.
                        if auto_bad_request
                            || payment_required(&e)
                            || matches!(
                                e,
                                ProviderError::ModelNotFound { .. }
                                    | ProviderError::Unsupported { .. }
                                    | ProviderError::Network { .. }
                                    | ProviderError::Server { .. }
                            )
                        {
                            skip.insert((mref.provider.clone(), mref.model.clone()));
                        }
                        prev_failed = Some((mref.clone(), scrub_account_ids(&e.to_string())));
                        last_err = Some(e);
                        if skip.contains(&(mref.provider.clone(), mref.model.clone())) {
                            continue 'outer;
                        }
                    }
                }
            }
        }

        let summary = summarize_attempts(attempts, &tried);
        Err(match last_err {
            Some(e) => rewrap(&e, scrub_account_ids(&summary)),
            None if tried.iter().any(|t| t.contains("cooling down")) => {
                // tell the user WHEN something frees up instead of "retry shortly"
                let now = now_ms();
                let (retry_after_ms, when) = match wake.filter(|&t| t > now) {
                    Some(t) => (Some((t - now) as u64), format!("the first one is usable again in about {}", human_wait((t - now) as u64))),
                    None => (None, "retry shortly".to_string()),
                };
                ProviderError::RateLimited {
                    retry_after_ms,
                    message: format!("{summary}. Keys are cooling down after earlier rate limits; {when}."),
                }
            }
            None if tried.iter().any(|t| t.contains("tokens per minute")) && !tried.iter().any(|t| t.contains("no usable key")) => {
                ProviderError::ContextTooLong {
                    message: format!("{summary}. The prompt is larger than these free per-minute limits; shorten it or pick a model with a larger limit."),
                }
            }
            None if tried.iter().any(|t| t.contains("no longer available")) && !tried.iter().any(|t| t.contains("no usable key")) => {
                ProviderError::ModelNotFound { message: format!("{summary}. Pick another model.") }
            }
            None if tried.iter().any(|t| t.contains(SWITCHED_OFF) || t.contains(NOT_INSTALLED)) && !tried.iter().any(|t| t.contains("no usable key")) => {
                ProviderError::ModelNotFound {
                    message: format!("{summary}. That provider is switched off or its app is not installed; turn it on in Settings or pick another model."),
                }
            }
            // Nothing to add a key for: the provider itself is not known (deleted, or a typo in a saved target).
            None if !tried.is_empty() && tried.iter().all(|t| t.ends_with(": unknown provider")) => {
                ProviderError::ModelNotFound { message: format!("{summary}. That provider is not set up in Polymind; pick another model.") }
            }
            // S1-30: a key is saved but the keychain did not give it back (locked, access denied). "Add a key" would be
            // wrong: the user has one.
            None if tried.iter().any(|t| t.contains("stored key secret missing")) && !tried.iter().any(|t| t.contains("no usable key")) => {
                ProviderError::Auth {
                    message: format!(
                        "{summary}. The saved key could not be read from the system keychain; unlock the keychain or allow Polymind to read it, or add the key again in Settings."
                    ),
                }
            }
            None => ProviderError::Auth {
                message: format!("{summary}. Add an API key for one of these providers in Settings."),
            },
        })
    }
}

/// Why a model was passed over without a call (see `route_chat`).
const SWITCHED_OFF: &str = "the provider is switched off";
const NOT_INSTALLED: &str = "the app of this provider is not installed";

/// Compact "everything failed" message: the real attempt errors (first few), then the
/// models that were skipped without a call, counted by reason. A free-tier Auto route can
/// walk 30+ models; listing each one buries the useful line.
fn summarize_attempts(attempts: usize, tried: &[String]) -> String {
    const SKIP_REASONS: &[(&str, &str)] = &[
        ("no usable key", "no usable key (missing or disabled)"),
        ("cooling down", "cooling down"),
        ("stored key secret missing", "key secret missing"),
        ("unknown provider", "unknown provider"),
        ("no longer available", "no longer available"),
        (SWITCHED_OFF, SWITCHED_OFF),
        (NOT_INSTALLED, NOT_INSTALLED),
    ];
    let mut errors: Vec<&str> = Vec::new();
    let mut skipped: Vec<(&str, usize)> = Vec::new();
    for t in tried {
        match SKIP_REASONS.iter().find(|(pat, _)| t.contains(pat)) {
            Some((_, label)) => match skipped.iter_mut().find(|(l, _)| l == label) {
                Some(e) => e.1 += 1,
                None => skipped.push((label, 1)),
            },
            None => errors.push(t),
        }
    }
    if tried.is_empty() {
        return "no model could be tried (no provider had usable credentials)".to_string();
    }
    let mut out = format!("all {attempts} attempt(s) failed");
    if !errors.is_empty() {
        const SHOWN: usize = 3;
        out.push_str(": ");
        out.push_str(&errors.iter().take(SHOWN).copied().collect::<Vec<_>>().join("; "));
        if errors.len() > SHOWN {
            out.push_str(&format!("; +{} more", errors.len() - SHOWN));
        }
    }
    if !skipped.is_empty() {
        let total: usize = skipped.iter().map(|s| s.1).sum();
        let parts: Vec<String> = skipped.iter().map(|(l, n)| format!("{l}: {n}")).collect();
        out.push_str(&format!(". Skipped {total} model(s) ({})", parts.join(", ")));
    }
    out
}

/// "45 seconds", "12 minutes", "3 hours": rough, for messages.
fn human_wait(ms: u64) -> String {
    let secs = ms.div_ceil(1000);
    if secs < 90 {
        format!("{secs} seconds")
    } else if secs < 90 * 60 {
        format!("{} minutes", secs.div_ceil(60))
    } else {
        format!("{} hours", secs.div_ceil(3600))
    }
}
