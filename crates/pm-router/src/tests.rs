use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use pm_types::*;

use crate::{MemorySecrets, Router};

// ---------------------------------------------------------------- fakes

#[derive(Default)]
struct MemStore {
    kv: Mutex<HashMap<String, serde_json::Value>>,
    usage: Arc<Mutex<Vec<UsageRecord>>>,
}

fn unsupported<T>() -> PmResult<T> {
    Err(PmError::other("not supported by MemStore"))
}

#[async_trait]
impl Store for MemStore {
    async fn list_projects(&self) -> PmResult<Vec<Project>> {
        Ok(vec![])
    }
    async fn upsert_project(&self, _: &Project) -> PmResult<()> {
        unsupported()
    }
    async fn delete_project(&self, _: &str) -> PmResult<()> {
        unsupported()
    }
    async fn list_sessions(&self, _: Option<&str>, _: bool) -> PmResult<Vec<SessionMeta>> {
        Ok(vec![])
    }
    async fn get_session(&self, _: &str) -> PmResult<Option<SessionMeta>> {
        Ok(None)
    }
    async fn upsert_session(&self, _: &SessionMeta) -> PmResult<()> {
        unsupported()
    }
    async fn delete_session(&self, _: &str) -> PmResult<()> {
        unsupported()
    }
    async fn child_sessions(&self, _: &str) -> PmResult<Vec<SessionMeta>> {
        Ok(vec![])
    }
    async fn list_messages(&self, _: &str) -> PmResult<Vec<Message>> {
        Ok(vec![])
    }
    async fn append_message(&self, _: &str, _: &Message) -> PmResult<()> {
        unsupported()
    }
    async fn update_message(&self, _: &str, _: &Message) -> PmResult<()> {
        unsupported()
    }
    async fn truncate_after(&self, _: &str, _: &str) -> PmResult<()> {
        unsupported()
    }
    async fn search_messages(&self, _: &str, _: usize) -> PmResult<Vec<(SessionMeta, Message)>> {
        Ok(vec![])
    }
    async fn list_agents(&self) -> PmResult<Vec<AgentProfile>> {
        Ok(vec![])
    }
    async fn upsert_agent(&self, _: &AgentProfile) -> PmResult<()> {
        unsupported()
    }
    async fn delete_agent(&self, _: &str) -> PmResult<()> {
        unsupported()
    }
    async fn list_checkpoints(&self, _: &str) -> PmResult<Vec<Checkpoint>> {
        Ok(vec![])
    }
    async fn add_checkpoint(&self, _: &Checkpoint) -> PmResult<()> {
        unsupported()
    }
    async fn record_usage(&self, r: &UsageRecord) -> PmResult<()> {
        self.usage.lock().unwrap().push(r.clone());
        Ok(())
    }
    async fn usage_summary(&self, _: &UsageQuery) -> PmResult<UsageSummary> {
        Ok(UsageSummary::default())
    }
    async fn recent_usage(&self, _: usize) -> PmResult<Vec<UsageRecord>> {
        Ok(vec![])
    }
    async fn kv_get(&self, key: &str) -> PmResult<Option<serde_json::Value>> {
        Ok(self.kv.lock().unwrap().get(key).cloned())
    }
    async fn kv_set(&self, key: &str, value: &serde_json::Value) -> PmResult<()> {
        self.kv.lock().unwrap().insert(key.to_string(), value.clone());
        Ok(())
    }
    async fn kv_delete(&self, key: &str) -> PmResult<()> {
        self.kv.lock().unwrap().remove(key);
        Ok(())
    }
    async fn kv_list(&self, prefix: &str) -> PmResult<Vec<(String, serde_json::Value)>> {
        Ok(self.kv.lock().unwrap().iter().filter(|(k, _)| k.starts_with(prefix)).map(|(k, v)| (k.clone(), v.clone())).collect())
    }
}

#[derive(Clone)]
enum Behavior {
    Ok(&'static str),
    Err(ProviderError),
    FirstErr(ProviderError),
}

type Script = Arc<dyn Fn(&str, Option<&str>, &str) -> Behavior + Send + Sync>;

#[derive(Default)]
struct Calls {
    /// "provider|key|model"
    log: Mutex<Vec<String>>,
    systems: Mutex<Vec<Option<String>>>,
}

struct FakeProvider {
    cfg: ProviderConfig,
    key: Option<String>,
    script: Script,
    calls: Arc<Calls>,
}

#[async_trait]
impl Provider for FakeProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, req: ChatRequest, _c: CancellationToken) -> Result<ChatStream, ProviderError> {
        self.calls.log.lock().unwrap().push(format!("{}|{}|{}", self.cfg.id, self.key.clone().unwrap_or_default(), req.model));
        self.calls.systems.lock().unwrap().push(req.system.clone());
        match (self.script)(&self.cfg.id, self.key.as_deref(), &req.model) {
            Behavior::Err(e) => Err(e),
            Behavior::FirstErr(e) => Ok(Box::pin(futures::stream::iter(vec![Err(e)]))),
            Behavior::Ok(t) => Ok(Box::pin(futures::stream::iter(vec![
                Ok(StreamEvent::TextDelta { text: t.to_string() }),
                Ok(StreamEvent::Usage { usage: Usage { input_tokens: 3, output_tokens: 10, ..Default::default() } }),
                Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn }),
            ]))),
        }
    }
}

struct FakeFactory {
    script: Script,
    calls: Arc<Calls>,
}

impl ProviderFactory for FakeFactory {
    fn build(&self, cfg: &ProviderConfig, api_key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(FakeProvider { cfg: cfg.clone(), key: api_key, script: self.script.clone(), calls: self.calls.clone() })
    }
}

async fn setup(script: impl Fn(&str, Option<&str>, &str) -> Behavior + Send + Sync + 'static) -> (Arc<Router>, Arc<Calls>) {
    let calls = Arc::new(Calls::default());
    let factory = Arc::new(FakeFactory { script: Arc::new(script), calls: calls.clone() });
    let r = Router::build(Arc::new(MemStore::default()), Arc::new(MemorySecrets::new()), factory, Router::builtin_catalog(), false)
        .await
        .unwrap();
    // Hermetic: CLI bridges may be installed on the dev machine.
    for id in ["claude-cli", "codex-cli", "gemini-cli"] {
        r.set_provider_enabled(id, false).await.unwrap();
    }
    (r, calls)
}

fn req(text: &str) -> ChatRequest {
    ChatRequest {
        model: String::new(),
        messages: vec![Message {
            id: "m1".into(),
            role: Role::User,
            parts: vec![ContentPart::text(text)],
            model: None,
            agent: None,
            created_at: 0,
        }],
        ..Default::default()
    }
}

fn model_target(m: &str, fb: &[&str]) -> RouteTarget {
    RouteTarget::Model { model: m.parse().unwrap(), fallbacks: fb.iter().map(|f| f.parse().unwrap()).collect() }
}

async fn drain(mut s: ChatStream) -> String {
    let mut out = String::new();
    while let Some(ev) = s.next().await {
        if let Ok(StreamEvent::TextDelta { text }) = ev {
            out.push_str(&text);
        }
    }
    out
}

fn rate_limited(ms: Option<u64>) -> ProviderError {
    ProviderError::RateLimited { retry_after_ms: ms, message: "slow down".into() }
}

fn calls_of(c: &Calls) -> Vec<String> {
    c.log.lock().unwrap().clone()
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn catalog_is_valid() {
    let cfgs: Vec<ProviderConfig> = serde_json::from_str(Router::builtin_catalog()).unwrap();
    assert!(cfgs.len() >= 30);
    let mut ids: Vec<&str> = cfgs.iter().map(|c| c.id.as_str()).collect();
    ids.sort();
    let n = ids.len();
    ids.dedup();
    assert_eq!(n, ids.len(), "duplicate provider ids");
    for c in &cfgs {
        assert!(c.builtin, "{} not builtin", c.id);
        assert!(c.description.is_some() && c.docs_url.is_some(), "{} lacks metadata", c.id);
        if c.auth == AuthMethod::ApiKey {
            assert!(c.api_key_env.is_some() && c.signup_url.is_some() && c.base_url.is_some(), "{}", c.id);
        }
        if c.tier == ProviderTier::Free && !MEDIA_ONLY.contains(&c.id.as_str()) {
            assert!(c.default_models.iter().any(|m| m.free), "{} has no free models", c.id);
        }
        for m in &c.default_models {
            assert_eq!(m.provider, c.id);
        }
    }
    let or = cfgs.iter().find(|c| c.id == "openrouter").unwrap();
    assert_eq!(or.extra_headers.get("X-Title").map(String::as_str), Some("Polymind"));
    for a in Router::default_aliases() {
        if let RouteTarget::Model { model, fallbacks } = a.target {
            for m in std::iter::once(model).chain(fallbacks) {
                assert!(cfgs.iter().any(|c| c.id == m.provider), "alias {} references unknown provider {}", a.handle, m.provider);
            }
        }
    }
}

/// True when `text` says a card is needed ("asks for a card", "card required"), not "no card".
fn needs_card(text: &str) -> bool {
    let t = text.to_lowercase();
    t.match_indices("card").any(|(i, _)| !t[..i].ends_with("no ") && !t[..i].ends_with("without a "))
}

#[test]
fn card_gated_catalog_entries_are_not_shown_as_free() {
    assert!(needs_card("Brave now asks for a card at sign-up") && !needs_card("free tier, no card"));
    let mcp: Vec<serde_json::Value> = serde_json::from_str(include_str!("../../../catalog/mcp.json")).unwrap();
    let brave = mcp.iter().find(|e| e["id"] == "brave-search").unwrap();
    assert_eq!(brave["free"], false, "Brave Search needs a card now");
    for e in &mcp {
        if needs_card(e["description"].as_str().unwrap_or_default()) {
            assert_eq!(e["free"], false, "{}", e["id"]);
        }
    }
    let providers: Vec<serde_json::Value> = serde_json::from_str(Router::builtin_catalog()).unwrap();
    for p in &providers {
        let text = format!("{} {}", p["description"].as_str().unwrap_or_default(), p["freeTierNotes"].as_str().unwrap_or_default());
        if needs_card(&text) {
            let shown_free = p["tier"] == "free" && !matches!(p["allowance"].as_str(), Some("trial" | "paid"));
            assert!(!shown_free, "{} needs a card but is shown as free", p["id"]);
        }
    }
}

#[test]
fn media_models_with_a_shutdown_date_carry_retires_and_a_known_successor() {
    let media: Vec<serde_json::Value> = serde_json::from_str(include_str!("../../../catalog/media.json")).unwrap();
    let ids: Vec<&str> = media.iter().filter_map(|e| e["model"].as_str()).collect();
    let mut dated = 0;
    for e in &media {
        let desc = e["description"].as_str().unwrap_or_default();
        let retires = e["retires"].as_str();
        if let Some(date) = desc.strip_prefix("Scheduled to shut down ") {
            assert_eq!(retires, Some(date), "{}", e["model"]);
        }
        if let Some(d) = retires {
            dated += 1;
            assert!(d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-', "{}: {d}", e["model"]);
            // `successor` is present (null when there is no drop-in model on the same endpoint)
            assert!(e.get("successor").is_some(), "{}", e["model"]);
        }
        if let Some(s) = e["successor"].as_str() {
            assert!(ids.contains(&s), "{} names unknown successor {s}", e["model"]);
            let next = media.iter().find(|x| x["model"] == s).unwrap();
            assert!(next["retires"].is_null() && next["kind"] == e["kind"], "{s}");
        }
    }
    assert!(dated >= 3);
    let whisper = media.iter().find(|e| e["model"] == "openai/whisper-1").unwrap();
    assert_eq!(whisper["successor"], "openai/gpt-transcribe");
}

#[tokio::test]
async fn key_rotation_and_cooldown() {
    let (r, calls) = setup(|_, key, _| match key {
        Some("k1") => Behavior::Err(rate_limited(Some(5000))),
        _ => Behavior::Ok("hi"),
    })
    .await;
    r.add_key("groq", "a", "k1").await.unwrap();
    r.add_key("groq", "b", "k2").await.unwrap();
    let t = model_target("groq/openai/gpt-oss-120b", &[]);
    let (m, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(m.to_string(), "groq/openai/gpt-oss-120b");
    assert_eq!(drain(s).await, "hi");
    assert_eq!(calls_of(&calls), vec!["groq|k1|openai/gpt-oss-120b", "groq|k2|openai/gpt-oss-120b"]);

    // Second request skips the cooling key.
    calls.log.lock().unwrap().clear();
    let (_, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    drain(s).await;
    assert_eq!(calls_of(&calls), vec!["groq|k2|openai/gpt-oss-120b"]);

    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap();
    let a = st.keys.iter().find(|k| k.label == "a").unwrap();
    assert!(a.cooldown_until.is_some());
    assert_eq!(a.masked, "••••");
}

#[tokio::test]
async fn auth_error_disables_key() {
    let (r, calls) = setup(|_, key, _| match key {
        Some("bad") => Behavior::Err(ProviderError::Auth { message: "invalid key".into() }),
        _ => Behavior::Ok("ok"),
    })
    .await;
    r.add_key("groq", "a", "bad").await.unwrap();
    r.add_key("groq", "b", "good").await.unwrap();
    let t = model_target("groq/openai/gpt-oss-120b", &[]);
    let (_, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    drain(s).await;
    assert_eq!(calls_of(&calls).len(), 2);
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap();
    let a = st.keys.iter().find(|k| k.label == "a").unwrap();
    assert!(!a.enabled);
    assert!(a.last_error.as_deref().unwrap().contains("invalid key"));
}

#[tokio::test]
async fn fallback_before_first_token_emits_event() {
    let (r, calls) = setup(|p, _, _| match p {
        "groq" => Behavior::FirstErr(ProviderError::Server { status: 503, message: "down".into() }),
        _ => Behavior::Ok("from cerebras"),
    })
    .await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev = events.clone();
    r.set_event_sink(EventSink::new(move |e| ev.lock().unwrap().push(e)));
    let t = model_target("groq/openai/gpt-oss-120b", &["cerebras/gpt-oss-120b"]);
    let (m, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(m.to_string(), "cerebras/gpt-oss-120b");
    assert_eq!(drain(s).await, "from cerebras");
    assert_eq!(calls_of(&calls).len(), 2);
    let evs = events.lock().unwrap();
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ModelFallback { from, to, .. }
        if from.provider == "groq" && to.provider == "cerebras")));
}

#[tokio::test]
async fn equivalent_models_are_tried_when_allowed() {
    let (r, calls) = setup(|p, _, _| match p {
        "openai" => Behavior::Err(ProviderError::QuotaExhausted { message: "no quota".into() }),
        _ => Behavior::Ok("free alt"),
    })
    .await;
    r.add_key("openai", "a", "o").await.unwrap();
    r.add_key("groq", "a", "g").await.unwrap();
    let t = model_target("openai/gpt-6.3-astra", &[]);
    let (m, _s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    assert_ne!(m.provider, "openai", "{:?}", calls_of(&calls));

    // allow_fallbacks=false -> error surfaces
    let prefs = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    let e = r.chat_stream(&t, &prefs, req("x"), CancellationToken::new()).await.err().unwrap();
    // the openai key is cooling down after the quota error above
    assert!(matches!(e, ProviderError::RateLimited { .. }), "{e:?}");
    assert!(e.to_string().contains("Skipped 1 model(s)"), "{e}");
}

#[tokio::test]
async fn non_fallbackable_error_returns_immediately() {
    let (r, calls) = setup(|_, _, _| Behavior::Err(ProviderError::bad_request("nope"))).await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    let t = model_target("groq/openai/gpt-oss-120b", &["cerebras/gpt-oss-120b"]);
    let e = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(matches!(e, ProviderError::BadRequest { .. }));
    assert_eq!(calls_of(&calls).len(), 1);
}

#[tokio::test]
async fn auto_skips_a_candidate_that_answers_400_but_an_explicit_model_does_not() {
    let (r, calls) = setup(|p, _, _| if p == "groq" { Behavior::Err(ProviderError::bad_request("Provider returned error")) } else { Behavior::Ok("served") }).await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    // auto: a bad candidate is parked and the next one answers
    let (m, s) = r.chat_stream(&RouteTarget::Auto { tags: vec![] }, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "served");
    assert_ne!(m.provider, "groq", "{:?}", calls_of(&calls));
    // an explicit model keeps surfacing the 400 immediately (see non_fallbackable_error_returns_immediately)
    let t = model_target("groq/explicit-only-model", &["cerebras/gpt-oss-120b"]);
    let e = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(matches!(e, ProviderError::BadRequest { .. }), "{e:?}");
}

#[tokio::test]
async fn auto_free_first_and_filters() {
    let (r, _calls) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.add_key("openai", "a", "o").await.unwrap();
    r.add_key("groq", "a", "g").await.unwrap();
    let cands = r.auto_candidates(&[], &prefs(), &crate::routing::Needs::default());
    assert!(!cands.is_empty());
    assert!(cands[0].provider != "openai", "free provider must come first: {cands:?}");
    assert!(cands.iter().position(|m| m.provider == "openai").unwrap() > cands.iter().rposition(|m| m.provider == "groq").unwrap());

    // tag filter + free-only
    let coding = r.auto_candidates(&["coding".into(), "free".into()], &prefs(), &crate::routing::Needs::default());
    assert!(coding.iter().all(|m| ["groq", "pollinations", "ovh", "llm7", "kilo"].contains(&m.provider.as_str())));
    // keyless hosted providers are on by default, keyed ones only with a key
    assert!(ModelRouter::list_models(&*r).await.iter().any(|m| m.provider == "pollinations"));
    assert!(!coding.is_empty());

    // only / ignore
    let only = r.auto_candidates(&[], &RoutingPrefs { only: vec!["openai".into()], ..prefs() }, &crate::routing::Needs::default());
    assert!(only.iter().all(|m| m.provider == "openai"));
    let ign = r.auto_candidates(&[], &RoutingPrefs { ignore: vec!["groq".into()], ..prefs() }, &crate::routing::Needs::default());
    assert!(ign.iter().all(|m| m.provider != "groq"));

    // order puts listed providers first
    let ord = r.auto_candidates(&[], &RoutingPrefs { order: vec!["openai".into()], ..prefs() }, &crate::routing::Needs::default());
    assert_eq!(ord[0].provider, "openai");

    // free_only drops paid
    let fo = r.auto_candidates(&[], &RoutingPrefs { free_only: true, ..prefs() }, &crate::routing::Needs::default());
    assert!(fo.iter().all(|m| m.provider != "openai"));
}

#[tokio::test]
async fn auto_prefers_measured_fast_models() {
    let (r, _calls) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.add_key("groq", "a", "g").await.unwrap();
    let base = r.auto_candidates(&["coding".into()], &prefs(), &crate::routing::Needs::default());
    assert!(base.len() >= 2);
    // Make the currently-last model look very fast and reliable, the first one slow/erroring.
    let last = base.last().unwrap().clone();
    {
        let mut b = r.stats.lock().unwrap();
        for _ in 0..5 {
            b.record_ok(&last, 100, Some(500.0), now_ms());
            b.record_error(&base[0], now_ms(), false);
        }
    }
    let after = r.auto_candidates(&["coding".into()], &prefs(), &crate::routing::Needs::default());
    assert_eq!(after[0], last);
    assert_eq!(r.model_stats().await.len(), 2);
}

#[tokio::test]
async fn capability_filtering() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.add_key("groq", "a", "g").await.unwrap();
    let mut rq = req("look");
    rq.messages[0].parts.push(ContentPart::Image { media_type: "image/png".into(), data_base64: "AAAA".into() });
    let (m, _s) = r.chat_stream(&RouteTarget::Auto { tags: vec![] }, &prefs(), rq, CancellationToken::new()).await.unwrap();
    let info = r.get_model(&m).await.unwrap();
    assert!(info.capabilities.vision, "{m}");

    // An explicit non-vision model is skipped in favour of a vision fallback.
    let mut rq = req("look");
    rq.messages[0].parts.push(ContentPart::Image { media_type: "image/png".into(), data_base64: "AAAA".into() });
    let t = model_target("groq/openai/gpt-oss-120b", &["groq/meta-llama/llama-4-scout-17b-16e-instruct"]);
    let (m, _s) = r.chat_stream(&t, &prefs(), rq, CancellationToken::new()).await.unwrap();
    assert_eq!(m.model, "meta-llama/llama-4-scout-17b-16e-instruct");

    // Nothing matches: clear error.
    let e = r
        .chat_stream(&RouteTarget::Auto { tags: vec!["local".into()] }, &prefs(), req("x"), CancellationToken::new())
        .await
        .err()
        .unwrap();
    assert!(matches!(e, ProviderError::ModelNotFound { .. }));
}

#[tokio::test]
async fn preset_resolution() {
    let (r, calls) = setup(|p, _, _| match p {
        "groq" => Behavior::Err(rate_limited(None)),
        _ => Behavior::Ok("preset"),
    })
    .await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    let p = Preset {
        slug: "my-coder".into(),
        name: "My coder".into(),
        description: None,
        models: vec!["groq/openai/gpt-oss-120b".parse().unwrap(), "cerebras/gpt-oss-120b".parse().unwrap()],
        routing: prefs(),
        system_prompt: Some("You are terse.".into()),
        temperature: Some(0.1),
        max_tokens: Some(512),
        version: 0,
        updated_at: 0,
    };
    let saved = r.save_preset(p.clone()).await.unwrap();
    assert_eq!(saved.version, 1);
    assert!(saved.updated_at > 0);
    assert_eq!(r.save_preset(p).await.unwrap().version, 2);
    assert_eq!(r.list_presets().await.unwrap().len(), 1);

    let (m, s) = r
        .chat_stream(&RouteTarget::Preset { slug: "my-coder".into() }, &prefs(), req("x"), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(m.provider, "cerebras");
    drain(s).await;
    assert!(calls.systems.lock().unwrap().iter().all(|s| s.as_deref() == Some("You are terse.")));

    let e = r
        .chat_stream(&RouteTarget::Preset { slug: "nope".into() }, &prefs(), req("x"), CancellationToken::new())
        .await
        .err()
        .unwrap();
    assert!(matches!(e, ProviderError::ModelNotFound { .. }));

    r.delete_preset("my-coder").await.unwrap();
    assert!(r.list_presets().await.unwrap().is_empty());
}

#[tokio::test]
async fn alias_resolution() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    let aliases = Router::default_aliases();
    // nothing configured: model aliases do not resolve (CLI bridge not installed in tests)
    assert!(r.resolve_alias("gpt", &aliases).await.is_none());
    // auto aliases always resolve
    assert!(matches!(r.resolve_alias("@free", &aliases).await, Some(RouteTarget::Auto { .. })));
    // only an OpenRouter key: falls through to the openrouter fallback
    r.add_key("openrouter", "a", "or").await.unwrap();
    match r.resolve_alias("claude", &aliases).await.unwrap() {
        RouteTarget::Model { model, fallbacks } => {
            assert_eq!(model.provider, "openrouter");
            assert!(fallbacks.is_empty());
        }
        t => panic!("unexpected {t:?}"),
    }
    // with an Anthropic key the primary wins and keeps the remaining fallbacks
    r.add_key("anthropic", "a", "an").await.unwrap();
    match r.resolve_alias("claude", &aliases).await.unwrap() {
        RouteTarget::Model { model, fallbacks } => {
            assert_eq!(model.provider, "anthropic");
            assert_eq!(fallbacks.len(), 2);
        }
        t => panic!("unexpected {t:?}"),
    }
    assert!(r.resolve_alias("unknown", &aliases).await.is_none());
}

#[tokio::test]
async fn key_management_and_persistence() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    let k = r.add_key("groq", "work", "gsk_abcdefghijklmnop1234").await.unwrap();
    assert_eq!(k.masked, "gsk_…1234");
    assert!(r.add_key("groq", "", "x").await.is_err());
    assert!(r.add_key("nope", "a", "x").await.is_err());
    r.add_key("groq", "home", "k2").await.unwrap();
    r.set_key_priority("groq", "home", -1).await.unwrap();
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap();
    assert!(st.enabled && st.keys.len() == 2);
    r.remove_key("groq", "work").await.unwrap();
    assert!(r.remove_key("groq", "work").await.is_err());

    // custom provider round trip
    let mut cfg: ProviderConfig = serde_json::from_str(Router::builtin_catalog()).map(|v: Vec<ProviderConfig>| v[0].clone()).unwrap();
    cfg.id = "mine".into();
    r.save_custom_provider(cfg).await.unwrap();
    assert!(r.list_providers().await.iter().any(|p| p.config.id == "mine" && !p.config.builtin));
    r.delete_custom_provider("mine").await.unwrap();
    assert!(r.delete_custom_provider("mine").await.is_err());
}

#[tokio::test]
async fn test_provider_and_refresh_cache_models() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    let s = r.test_provider("groq").await.unwrap();
    assert_eq!(s.health, ProviderHealth::NoKey);
    r.add_key("groq", "a", "g").await.unwrap();
    let s = r.test_provider("groq").await.unwrap();
    assert_eq!(s.health, ProviderHealth::Ok);
    assert!(s.model_count > 0);
    assert!(r.get_model(&ModelRef::new("groq", "openai/gpt-oss-120b")).await.is_some());
    assert!(ModelRouter::list_models(&*r).await.iter().all(|m| ["groq", "pollinations", "ovh", "llm7", "kilo"].contains(&m.provider.as_str())));
    // keyless hosted providers are on by default, keyed ones only with a key
    assert!(ModelRouter::list_models(&*r).await.iter().any(|m| m.provider == "pollinations"));
}

/// Routing prefs that let Auto use signed-in subscription CLIs (off by default, S1-02).
fn subs() -> RoutingPrefs {
    RoutingPrefs { auto_subscriptions: true, ..prefs() }
}

/// NOTE: `RoutingPrefs::default()` (derive) has `allow_fallbacks == false`; the serde default is `true`.
fn prefs() -> RoutingPrefs {
    serde_json::from_str("{}").unwrap()
}

#[tokio::test]
async fn keyless_cooldown_survives_restart() {
    let store = Arc::new(MemStore::default());
    let calls = Arc::new(Calls::default());
    let mk = |calls: Arc<Calls>| Arc::new(FakeFactory { script: Arc::new(|_, _, _| Behavior::Err(rate_limited(Some(600_000)))), calls });
    let r1 = Router::build(store.clone(), Arc::new(MemorySecrets::new()), mk(calls.clone()), Router::builtin_catalog(), false).await.unwrap();
    let t = model_target("ovh/gpt-oss-20b", &[]);
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    let _ = r1.chat_stream(&t, &p, req("x"), CancellationToken::new()).await;
    assert_eq!(calls_of(&calls).len(), 1);

    // New process: the model must still be cooling down, no second request.
    let calls2 = Arc::new(Calls::default());
    let r2 = Router::build(store, Arc::new(MemorySecrets::new()), mk(calls2.clone()), Router::builtin_catalog(), false).await.unwrap();
    let e = r2.chat_stream(&t, &p, req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(matches!(e, ProviderError::RateLimited { .. }), "{e:?}");
    assert!(calls_of(&calls2).is_empty());
}

#[tokio::test]
async fn embedding_models_are_not_listed_as_chat() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    {
        let mut st = r.st.write().unwrap();
        let mut m = crate::state::enrich_model(&st.config("ovh").unwrap(), st.config("ovh").unwrap().default_models[0].clone());
        m.id = "bge-m3".into();
        st.models.entry("ovh".into()).or_default().push(m);
    }
    let ids: Vec<String> = ModelRouter::list_models(&*r).await.into_iter().filter(|m| m.provider == "ovh").map(|m| m.id).collect();
    assert!(!ids.is_empty() && !ids.iter().any(|i| i == "bge-m3"), "{ids:?}");
}

#[tokio::test]
async fn keyless_provider_uses_optional_key() {
    let (r, calls) = setup(|_, _, _| Behavior::Ok("x")).await;
    let t = model_target("llm7/fast", &[]);
    let (_, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    drain(s).await;
    r.add_key("llm7", "default", "tok123").await.unwrap();
    let (_, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    drain(s).await;
    assert_eq!(calls_of(&calls), vec!["llm7||fast", "llm7|tok123|fast"]);
}

#[tokio::test]
async fn keyless_auth_error_skips_model_not_provider() {
    // Kilo is anonymous, but some of its models need sign-in: a 401 on one model must not
    // lock out the provider's free models.
    let (r, calls) = setup(|_, _, model| match model {
        "openrouter/auto-code" => {
            Behavior::Err(ProviderError::Auth { message: "You need to sign in to use this model".into() })
        }
        _ => Behavior::Ok("merhaba"),
    })
    .await;
    let t = model_target("kilo/openrouter/auto-code", &["kilo/kilo-auto/free"]);
    let (m, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "merhaba");
    assert_eq!(m.to_string(), "kilo/kilo-auto/free");
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "kilo").unwrap();
    assert_ne!(st.health, ProviderHealth::AuthError);

    // Next request goes straight to the free model.
    calls.log.lock().unwrap().clear();
    let (_, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    drain(s).await;
    assert_eq!(calls_of(&calls), vec!["kilo||kilo-auto/free"]);
}

#[tokio::test]
async fn missing_key_is_reported_as_missing_not_cooling() {
    let (r, calls) = setup(|_, _, _| Behavior::Ok("x")).await;
    let t = model_target("openai/gpt-6.3-astra", &[]);
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    let e = r.chat_stream(&t, &p, req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(matches!(e, ProviderError::Auth { .. }), "{e:?}");
    let s = e.to_string();
    assert!(s.contains("no usable key (missing or disabled)") && !s.contains("cooling"), "{s}");
    assert!(calls_of(&calls).is_empty());
}

#[tokio::test]
async fn endpoint_errors_do_not_burn_every_key_of_the_same_model() {
    let (r, calls) = setup(|p, _, _| match p {
        "groq" => Behavior::Err(ProviderError::network("connection reset")),
        _ => Behavior::Ok("cerebras"),
    })
    .await;
    r.add_key("groq", "a", "g1").await.unwrap();
    r.add_key("groq", "b", "g2").await.unwrap();
    r.add_key("groq", "c", "g3").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    let t = model_target("groq/openai/gpt-oss-120b", &["cerebras/gpt-oss-120b"]);
    let (m, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "cerebras");
    assert_eq!(m.provider, "cerebras");
    let log = calls_of(&calls);
    assert_eq!(log.iter().filter(|c| c.starts_with("groq|")).count(), 1, "{log:?}");
}

#[tokio::test]
async fn auto_bad_request_moves_to_the_next_model_not_the_next_key() {
    let (r, calls) = setup(|p, _, _| if p == "groq" { Behavior::Err(ProviderError::bad_request("Provider returned error")) } else { Behavior::Ok("ok") }).await;
    r.add_key("groq", "a", "g1").await.unwrap();
    r.add_key("groq", "b", "g2").await.unwrap();
    let p = RoutingPrefs { only: vec!["groq".into()], ..prefs() };
    let _ = r.chat_stream(&RouteTarget::Auto { tags: vec![] }, &p, req("x"), CancellationToken::new()).await;
    let log = calls_of(&calls);
    let mut models: Vec<&str> = log.iter().map(|c| c.rsplit('|').next().unwrap()).collect();
    let n = models.len();
    models.dedup();
    assert_eq!(models.len(), n, "same model retried with another key: {log:?}");
}

#[tokio::test]
async fn reverting_a_builtin_override_keeps_its_keys_across_restart() {
    let store = Arc::new(MemStore::default());
    let secrets = Arc::new(MemorySecrets::new());
    let calls = Arc::new(Calls::default());
    let factory = Arc::new(FakeFactory { script: Arc::new(|_, _, _| Behavior::Ok("x")), calls });
    let r = Router::build(store.clone(), secrets.clone(), factory.clone(), Router::builtin_catalog(), false).await.unwrap();
    r.add_key("groq", "a", "gsk_abcdefghijklmnop").await.unwrap();
    let mut cfg = r.require_config("groq").unwrap();
    cfg.base_url = Some("http://localhost:9/v1".into());
    r.save_custom_provider(cfg).await.unwrap();
    r.delete_custom_provider("groq").await.unwrap();

    let r2 = Router::build(store, secrets, factory, Router::builtin_catalog(), false).await.unwrap();
    let st = r2.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap();
    assert!(st.config.builtin);
    assert_eq!(st.keys.iter().map(|k| k.label.as_str()).collect::<Vec<_>>(), vec!["a"]);
}

#[tokio::test]
async fn remove_key_trims_the_label_and_keeps_the_key_when_the_keychain_refuses() {
    /// Keychain that refuses deletes (locked keychain, denied access).
    #[derive(Default)]
    struct NoDelete(MemorySecrets);
    #[async_trait]
    impl SecretStore for NoDelete {
        async fn get(&self, p: &str, l: &str) -> Option<String> {
            self.0.get(p, l).await
        }
        async fn set(&self, p: &str, l: &str, s: &str) -> Result<(), String> {
            self.0.set(p, l, s).await
        }
        async fn delete(&self, _: &str, _: &str) -> Result<(), String> {
            Err("keychain locked".into())
        }
    }

    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.add_key("groq", "  work ", "gsk_abcdefghijklmnop1234").await.unwrap();
    r.set_key_priority("groq", " work", 5).await.unwrap();
    r.remove_key("groq", "work  ").await.unwrap();
    assert!(r.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap().keys.is_empty());

    let store = Arc::new(MemStore::default());
    let factory = Arc::new(FakeFactory { script: Arc::new(|_, _, _| Behavior::Ok("x")), calls: Arc::new(Calls::default()) });
    let r = Router::build(store.clone(), Arc::new(NoDelete::default()), factory, Router::builtin_catalog(), false).await.unwrap();
    r.add_key("groq", "a", "gsk_abcdefghijklmnop").await.unwrap();
    assert!(r.remove_key("groq", "a").await.is_err());
    // Nothing changed: still listed and still persisted.
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap();
    assert_eq!(st.keys.len(), 1);
    let saved = store.kv_get("router/keys/groq").await.unwrap().unwrap();
    assert_eq!(saved.as_array().map(|a| a.len()), Some(1));
}

#[tokio::test]
async fn testing_a_provider_brings_back_a_key_parked_after_an_auth_error() {
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let f = fail.clone();
    let (r, _c) = setup(move |_, _, _| {
        if f.load(std::sync::atomic::Ordering::SeqCst) {
            Behavior::Err(ProviderError::Auth { message: "invalid key".into() })
        } else {
            Behavior::Ok("ok")
        }
    })
    .await;
    r.add_key("groq", "a", "gsk_abcdefghijklmnop").await.unwrap();
    let t = model_target("groq/openai/gpt-oss-120b", &[]);
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    assert!(r.chat_stream(&t, &p, req("x"), CancellationToken::new()).await.is_err());
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap();
    assert!(!st.keys[0].enabled);

    // The provider accepts the key again: "Test" must re-check it, not report "no key".
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    let s = r.test_provider("groq").await.unwrap();
    assert_eq!(s.health, ProviderHealth::Ok);
    assert!(s.keys[0].enabled && s.keys[0].last_error.is_none(), "{:?}", s.keys);
    let (_, s) = r.chat_stream(&t, &p, req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "ok");
}

#[tokio::test]
async fn changing_a_providers_endpoint_drops_its_cached_models() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.test_provider("groq").await.unwrap();
    {
        let mut st = r.st.write().unwrap();
        let mut m = st.models.get("groq").unwrap()[0].clone();
        m.id = "only-on-the-old-server".into();
        st.models.get_mut("groq").unwrap().push(m);
    }
    let mut cfg = r.require_config("groq").unwrap();
    // same endpoint: cache kept
    r.save_custom_provider(cfg.clone()).await.unwrap();
    assert!(r.get_model(&ModelRef::new("groq", "only-on-the-old-server")).await.is_some());
    cfg.base_url = Some("http://localhost:9/v1".into());
    r.save_custom_provider(cfg).await.unwrap();
    assert!(r.get_model(&ModelRef::new("groq", "only-on-the-old-server")).await.is_none());
}

#[tokio::test]
async fn cooling_estimate_only_counts_the_requested_providers() {
    let (r, _c) = setup(|_, _, _| Behavior::Err(rate_limited(Some(120_000)))).await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    // groq's key cools for 2 minutes
    let g = model_target("groq/openai/gpt-oss-120b", &[]);
    let _ = r.chat_stream(&g, &p, req("x"), CancellationToken::new()).await;
    // an unrelated provider whose key frees up in 5 seconds must not shorten groq's estimate
    {
        let mut st = r.st.write().unwrap();
        st.keys.get_mut("cerebras").unwrap()[0].cooldown_until = Some(now_ms() + 5_000);
    }
    let e = r.chat_stream(&g, &p, req("x"), CancellationToken::new()).await.err().unwrap();
    match e {
        ProviderError::RateLimited { retry_after_ms: Some(ms), ref message } => {
            assert!(ms > 60_000, "{ms} {message}");
            assert!(message.contains("2 minutes"), "{message}");
        }
        e => panic!("unexpected {e:?}"),
    }
}

// ---------------------------------------------------------------- truthful routing (re6 QA)

fn live(provider: &str, id: &str, pricing: Pricing) -> ModelInfo {
    serde_json::from_value(serde_json::json!({ "id": id, "provider": provider, "displayName": id })).map(|mut m: ModelInfo| {
        m.pricing = pricing;
        m
    })
    .unwrap()
}

#[tokio::test]
async fn only_models_that_are_really_free_are_flagged_free() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    let cfg = |id: &str| r.require_config(id).unwrap();
    let enrich = |id: &str, m: ModelInfo| crate::state::enrich_model(&cfg(id), m);
    // a gateway that needs a funded account: nothing is free, whatever the listing says (or does not say)
    assert_eq!(cfg("requesty").tier, ProviderTier::Paid);
    assert!(!enrich("requesty", live("requesty", "deepseek/deepseek-reasoner", Pricing::Unknown)).free);
    assert!(cfg("requesty").default_models.iter().all(|m| !m.free));
    // gateways with free variants: only the variant (or a real zero price) is free
    assert!(enrich("openrouter", live("openrouter", "vendor/model:free", Pricing::Unknown)).free);
    assert!(!enrich("openrouter", live("openrouter", "vendor/model", Pricing::Unknown)).free);
    assert!(!enrich("kilo", live("kilo", "kilo-auto/balanced", Pricing::Unknown)).free);
    assert!(enrich("kilo", live("kilo", "kilo-auto/free", Pricing::Unknown)).free);
    assert!(!enrich("zhipu", live("zhipu", "glm-9-pro", Pricing::Unknown)).free);
    // a provider whose free tier covers its whole list
    assert!(enrich("groq", live("groq", "openai/gpt-oss-20b", Pricing::Unknown)).free);
    // Gemini's Pro / agent models are not in its free tier
    assert!(!enrich("gemini", live("gemini", "gemini-9-pro-preview", Pricing::Unknown)).free);
    assert!(!crate::state::is_chat_model(&live("gemini", "deep-research-max-preview-04-2026", Pricing::Unknown)));
    // a priced listing is never free
    assert!(!enrich("groq", live("groq", "x", Pricing::PerMillion { input: 1.0, output: 1.0 })).free);
    // subscription CLIs need a paid plan
    for id in ["claude-cli", "codex-cli", "gemini-cli"] {
        assert!(cfg(id).default_models.iter().all(|m| !m.free), "{id}");
        assert!(!enrich(id, live(id, "opus", Pricing::Unknown)).free, "{id}");
    }
    // payment-required and retired defaults are gone from the free catalog
    assert!(cfg("sambanova").default_models.iter().any(|m| m.id == "gemma-4-31B-it" && !m.free));
    assert!(!cfg("groq").default_models.iter().any(|m| m.id.starts_with("llama-3")));
}

#[tokio::test]
async fn a_stale_model_cache_cannot_keep_paid_models_free() {
    let store = Arc::new(MemStore::default());
    let mut m = live("requesty", "deepseek/deepseek-reasoner", Pricing::Free);
    m.free = true;
    store.kv_set("router/models", &serde_json::to_value(vec![m.clone()]).unwrap()).await.unwrap();
    m.provider = "claude-cli".into();
    m.id = "opus".into();
    store.kv_set("router/models.v2", &serde_json::to_value(vec![m]).unwrap()).await.unwrap();
    let factory = Arc::new(FakeFactory { script: Arc::new(|_, _, _| Behavior::Ok("x")), calls: Arc::new(Calls::default()) });
    let r = Router::build(store.clone(), Arc::new(MemorySecrets::new()), factory, Router::builtin_catalog(), false).await.unwrap();
    assert!(store.kv_get("router/models").await.unwrap().is_none(), "the v1 cache is dropped");
    assert!(!r.st.read().unwrap().models.contains_key("requesty"));
    let cached = r.st.read().unwrap().models.get("claude-cli").cloned().unwrap();
    assert!(!cached[0].free, "re-enriched on load");
}

#[tokio::test]
async fn auto_free_never_picks_a_paid_gateway_or_a_subscription() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.add_key("requesty", "a", "rq").await.unwrap();
    r.add_key("groq", "a", "g").await.unwrap();
    {
        let mut st = r.st.write().unwrap();
        let cfg = st.config("requesty").unwrap();
        st.models.insert("requesty".into(), vec![crate::state::enrich_model(&cfg, live("requesty", "deepseek/deepseek-reasoner", Pricing::Unknown))]);
    }
    let free = r.auto_candidates(&["free".into()], &prefs(), &crate::routing::Needs::default());
    assert!(!free.is_empty());
    assert!(free.iter().all(|m| m.provider != "requesty" && !m.provider.ends_with("-cli")), "{free:?}");
    let fo = r.auto_candidates(&[], &RoutingPrefs { free_only: true, ..prefs() }, &crate::routing::Needs::default());
    assert!(fo.iter().all(|m| m.provider != "requesty"), "{fo:?}");
}

#[tokio::test]
async fn a_retired_model_is_marked_unavailable_and_not_retried() {
    let (r, calls) = setup(|_, _, model| match model {
        "old-model" => Behavior::Err(ProviderError::ModelNotFound { message: "HTTP 410: end of life".into() }),
        _ => Behavior::Ok("new"),
    })
    .await;
    r.add_key("groq", "a", "g").await.unwrap();
    let t = model_target("groq/old-model", &["groq/openai/gpt-oss-20b"]);
    let (m, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "new");
    assert_eq!(m.model, "openai/gpt-oss-20b");
    assert_eq!(r.unavailable_models().into_iter().map(|x| x.0).collect::<Vec<_>>(), vec!["groq/old-model".to_string()]);
    // next time it is skipped without a call
    calls.log.lock().unwrap().clear();
    let (_, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    drain(s).await;
    assert_eq!(calls_of(&calls), vec!["groq|g|openai/gpt-oss-20b"]);
    // alone, it says so (not "add a key")
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    let e = r.chat_stream(&model_target("groq/old-model", &[]), &p, req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(matches!(e, ProviderError::ModelNotFound { .. }), "{e:?}");
    // a manual test gives it another chance
    r.test_provider("groq").await.unwrap();
    assert!(r.unavailable_models().is_empty());
}

#[tokio::test]
async fn a_402_parks_the_model_not_the_key() {
    let (r, calls) = setup(|_, _, model| match model {
        "gemma-4-31B-it" => Behavior::Err(ProviderError::QuotaExhausted { message: "HTTP 402: payment method required".into() }),
        _ => Behavior::Ok("free answer"),
    })
    .await;
    r.add_key("sambanova", "a", "s").await.unwrap();
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    assert!(r.chat_stream(&model_target("sambanova/gemma-4-31B-it", &[]), &p, req("x"), CancellationToken::new()).await.is_err());
    // the key still serves the provider's free model at once
    let (_, s) = r.chat_stream(&model_target("sambanova/gpt-oss-120b", &[]), &p, req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "free answer");
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "sambanova").unwrap();
    assert!(st.keys[0].cooldown_until.is_none(), "{:?}", st.keys);
    // and the paid model is not called again
    calls.log.lock().unwrap().clear();
    let _ = r.chat_stream(&model_target("sambanova/gemma-4-31B-it", &[]), &p, req("x"), CancellationToken::new()).await;
    assert!(calls_of(&calls).is_empty());
}

#[tokio::test]
async fn a_per_minute_limit_cools_the_key_for_seconds_and_errors_are_scrubbed() {
    let (r, _c) = setup(|_, _, _| {
        Behavior::Err(ProviderError::RateLimited { retry_after_ms: Some(10_860), message: "HTTP 429: limit in organization org_01abcdefghijk123".into() })
    })
    .await;
    r.add_key("groq", "a", "g").await.unwrap();
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    let e = r.chat_stream(&model_target("groq/openai/gpt-oss-120b", &[]), &p, req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(!e.to_string().contains("org_01"), "{e}");
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap();
    let until = st.keys[0].cooldown_until.unwrap();
    assert!(until - now_ms() <= 11_000, "a per-minute limit must not park the key for long");
    assert!(!st.keys[0].last_error.as_deref().unwrap().contains("org_01"));
    assert!(!st.last_error.as_deref().unwrap_or("").contains("org_01"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_signed_out_cli_is_not_ready_and_not_routed() {
    let (r, calls) = setup(|_, _, _| Behavior::Err(ProviderError::Auth { message: "Your login reached its time limit".into() })).await;
    // a sign-in CLI whose command exists on every unix machine
    let mut cfg = r.require_config("claude-cli").unwrap();
    cfg.id = "test-cli".into();
    cfg.cli_command = Some("sh".into());
    r.save_custom_provider(cfg).await.unwrap();
    r.set_provider_enabled("test-cli", true).await.unwrap();
    let t = model_target("test-cli/opus", &[]);
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    assert!(r.chat_stream(&t, &p, req("x"), CancellationToken::new()).await.is_err());
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "test-cli").unwrap();
    assert_eq!(st.health, ProviderHealth::AuthError);
    assert!(!ModelRouter::list_models(&*r).await.iter().any(|m| m.provider == "test-cli" && m.free));
    // not offered by Auto any more
    assert!(!r.auto_candidates(&[], &subs(), &crate::routing::Needs::default()).iter().any(|m| m.provider == "test-cli"));
    // the Accounts check finds it signed in again: ready
    r.set_cli_readiness("test-cli", Some(true), Some(true));
    assert!(r.auto_candidates(&[], &subs(), &crate::routing::Needs::default()).iter().any(|m| m.provider == "test-cli"));
    // a check that finds it not installed: not ready, shown as such
    r.set_cli_readiness("test-cli", Some(false), None);
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "test-cli").unwrap();
    assert_eq!(st.health, ProviderHealth::NotInstalled);
    assert_eq!(calls_of(&calls).len(), 1);
}

/// qa9 B 4: the switch and "not installed" count for a model named in a chat, an alias or a preset too.
#[tokio::test]
async fn a_provider_that_is_off_or_not_installed_is_not_run() {
    let (r, calls) = setup(|_, _, _| Behavior::Ok("answered")).await;
    r.add_key("groq", "a", "g").await.unwrap();
    let t = model_target("claude-cli/sonnet", &["groq/openai/gpt-oss-120b"]);
    let mut cfg = r.require_config("claude-cli").unwrap();
    cfg.id = "gone-cli".into();
    cfg.cli_command = Some("/polymind-test/no-such-cli".into());
    r.save_custom_provider(cfg).await.unwrap();
    r.set_provider_enabled("gone-cli", true).await.unwrap();
    for t in [t, model_target("gone-cli/sonnet", &["groq/openai/gpt-oss-120b"])] {
        let (m, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
        drain(s).await;
        assert_eq!(m.provider, "groq");
    }
    // the tokens of today are what the Usage page counts: input and output
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap();
    assert_eq!((st.requests_today, st.tokens_today), (2, 26));

    r.set_provider_enabled("groq", false).await.unwrap();
    let e = r.chat_stream(&model_target("groq/openai/gpt-oss-120b", &[]), &prefs(), req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(matches!(&e, ProviderError::ModelNotFound { message } if message.contains("switched off")), "{e}");
    assert_eq!(calls_of(&calls).len(), 2);
}

#[tokio::test]
async fn a_preset_can_turn_fallbacks_back_on() {
    let (r, _c) = setup(|p, _, _| if p == "groq" { Behavior::Err(rate_limited(None)) } else { Behavior::Ok("fallback answered") }).await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    let p = Preset {
        slug: "loose".into(),
        name: "Loose".into(),
        description: None,
        models: vec!["groq/openai/gpt-oss-120b".parse().unwrap(), "cerebras/gpt-oss-120b".parse().unwrap()],
        routing: prefs(),
        system_prompt: None,
        temperature: None,
        max_tokens: None,
        version: 0,
        updated_at: 0,
    };
    r.save_preset(p).await.unwrap();
    // the global setting forbids fallbacks, the preset allows them: the preset wins
    let global = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    let (m, s) = r.chat_stream(&RouteTarget::Preset { slug: "loose".into() }, &global, req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "fallback answered");
    assert_eq!(m.provider, "cerebras");
}

const MEDIA_ONLY: [&str; 4] = ["fal", "replicate", "runway", "elevenlabs"];

/// fal, Replicate, Runway and ElevenLabs are listed so their keys can be added in Accounts (media reads them), but
/// they have no chat endpoint: never probed, refreshed or routed to, so a media key is never sent to a chat API.
#[tokio::test]
async fn media_key_holders_are_listed_but_never_probed_or_routed() {
    let raw: Vec<serde_json::Value> = serde_json::from_str(Router::builtin_catalog()).unwrap();
    for id in MEDIA_ONLY {
        let e = raw.iter().find(|p| p["id"] == id).unwrap_or_else(|| panic!("{id} missing from the catalog"));
        assert_eq!(e["mediaOnly"], true, "{id}");
        assert_eq!(e["defaultModels"].as_array().map(Vec::len), Some(0), "{id}");
    }
    struct Recording(FakeFactory, Mutex<Vec<String>>);
    impl ProviderFactory for Recording {
        fn build(&self, cfg: &ProviderConfig, api_key: Option<String>) -> Arc<dyn Provider> {
            self.1.lock().unwrap().push(cfg.id.clone());
            self.0.build(cfg, api_key)
        }
    }
    let calls = Arc::new(Calls::default());
    let factory = Arc::new(Recording(FakeFactory { script: Arc::new(|_, _, _| Behavior::Ok("x")), calls: calls.clone() }, Mutex::default()));
    let r = Router::build(Arc::new(MemStore::default()), Arc::new(MemorySecrets::new()), factory.clone(), Router::builtin_catalog(), false).await.unwrap();
    let listed: Vec<String> = r.list_providers().await.into_iter().map(|p| p.config.id).collect();
    assert!(MEDIA_ONLY.iter().all(|id| listed.iter().any(|l| l == id)), "{listed:?}");
    assert_eq!(r.test_provider("fal").await.unwrap().health, ProviderHealth::NoKey);
    r.add_key("fal", "my studio key", "secret-fal").await.unwrap();
    // the Accounts key list is where media finds the key
    let store_keys = r.store.kv_get(&format!("{}fal", crate::KEYS_PREFIX)).await.unwrap().unwrap();
    assert_eq!(store_keys[0]["label"], "my studio key");
    let s = r.test_provider("fal").await.unwrap();
    assert_eq!((s.health, s.model_count), (ProviderHealth::Ok, 0));
    ModelRouter::refresh(&*r).await.unwrap();
    assert!(ModelRouter::list_models(&*r).await.iter().all(|m| !MEDIA_ONLY.contains(&m.provider.as_str())));
    let auto = r.chat_stream(&RouteTarget::Auto { tags: vec![] }, &prefs(), req("x"), CancellationToken::new()).await;
    assert!(auto.is_err() || calls_of(&calls).iter().all(|c| !MEDIA_ONLY.iter().any(|id| c.starts_with(&format!("{id}|")))));
    calls.log.lock().unwrap().clear();
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    let e = r.chat_stream(&model_target("fal/fal-ai/flux/schnell", &[]), &p, req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(e.to_string().contains("no chat models"), "{e}");
    assert!(calls_of(&calls).is_empty(), "{:?}", calls_of(&calls));
    let built = factory.1.lock().unwrap().clone();
    assert!(built.iter().all(|id| !MEDIA_ONLY.contains(&id.as_str())), "{built:?}");
}

/// S1-09: a free tier whose tokens-per-minute limit is below the prompt would refuse it whatever the key.
#[tokio::test]
async fn a_prompt_over_the_free_tpm_limit_never_picks_that_model() {
    let (r, calls) = setup(|_, _, _| Behavior::Ok("served")).await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    let groq_tpm = r.require_config("groq").unwrap().free_tier.and_then(|f| f.tpm).unwrap();
    assert_eq!(groq_tpm, 8_000);
    // a 46k-token prompt (about 4 characters per token)
    let big = req(&"word ".repeat(46_000 * 4 / 5));
    let needs = crate::routing::Needs { prompt_tokens: crate::routing::estimate_prompt_tokens(&big), ..Default::default() };
    assert!((45_000..48_000).contains(&needs.prompt_tokens), "{}", needs.prompt_tokens);
    let small = r.auto_candidates(&[], &prefs(), &crate::routing::Needs { prompt_tokens: 50, ..Default::default() });
    assert!(small.iter().any(|m| m.provider == "groq"), "{small:?}");
    let cands = r.auto_candidates(&[], &prefs(), &needs);
    assert!(!cands.is_empty());
    assert!(cands.iter().all(|m| m.provider != "groq"), "{cands:?}");
    let (m, s) = r.chat_stream(&RouteTarget::Auto { tags: vec![] }, &prefs(), big.clone(), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "served");
    assert_ne!(m.provider, "groq");
    assert!(calls_of(&calls).iter().all(|c| !c.starts_with("groq|")), "{:?}", calls_of(&calls));
    // an explicit model with that limit is skipped without a call, and the error says why
    calls.log.lock().unwrap().clear();
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    let e = r.chat_stream(&model_target("groq/openai/gpt-oss-120b", &[]), &p, big, CancellationToken::new()).await.err().unwrap();
    assert!(matches!(e, ProviderError::ContextTooLong { .. }), "{e:?}");
    assert!(e.to_string().contains("tokens per minute"), "{e}");
    assert!(calls_of(&calls).is_empty());
}

/// S1-51: skipped candidates (cooling down, no key) and failed ones are each reported as a fallback, with the run's
/// session and run id.
#[tokio::test]
async fn skipped_and_failed_candidates_emit_fallbacks_with_the_session_id() {
    let (r, calls) = setup(|p, _, _| match p {
        "cerebras" => Behavior::Err(ProviderError::Server { status: 503, message: "down".into() }),
        _ => Behavior::Ok("served"),
    })
    .await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    r.add_key("sambanova", "a", "s").await.unwrap();
    r.st.write().unwrap().model_cooldown.insert("groq/openai/gpt-oss-120b".into(), now_ms() + 60_000);
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev = events.clone();
    r.set_event_sink(EventSink::new(move |e| ev.lock().unwrap().push(e)));
    let t = model_target("groq/openai/gpt-oss-120b", &["openai/gpt-6.3-astra", "cerebras/gpt-oss-120b", "sambanova/gpt-oss-120b"]);
    let ctx = pm_types::usage_ctx::UsageCtx { session_id: Some("sess-1".into()), source: "chat".into() };
    let (m, s) = pm_types::usage_ctx::run_scope(
        "run-1".into(),
        pm_types::usage_ctx::scope(ctx, r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new())),
    )
    .await
    .unwrap();
    assert_eq!(drain(s).await, "served");
    assert_eq!(m.provider, "sambanova");
    assert_eq!(calls_of(&calls).len(), 2, "{:?}", calls_of(&calls));
    let evs = events.lock().unwrap();
    let fallbacks: Vec<(String, String, String, String, String)> = evs
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ModelFallback { run_id, session_id, from, to, reason } => {
                Some((run_id.clone(), session_id.clone(), from.provider.clone(), to.provider.clone(), reason.clone()))
            }
            _ => None,
        })
        .collect();
    let find = |p: &str| fallbacks.iter().find(|f| f.2 == p).unwrap_or_else(|| panic!("no fallback from {p}: {fallbacks:?}"));
    assert!(find("groq").4.contains("cooling down"), "{fallbacks:?}");
    assert!(find("openai").4.contains("no usable key"), "{fallbacks:?}");
    assert_eq!(find("cerebras").3, "sambanova");
    assert!(fallbacks.iter().all(|f| f.0 == "run-1" && f.1 == "sess-1"), "{fallbacks:?}");
}

/// S2-303: the state of a sign-in CLI and the reason for it are of one moment, also while a check changes both.
#[cfg(unix)]
#[tokio::test]
async fn the_state_of_a_cli_never_comes_without_its_reason() {
    let (r, _calls) = setup(|_, _, _| Behavior::Err(ProviderError::network("x"))).await;
    let mut cfg = r.require_config("claude-cli").unwrap();
    cfg.id = "test-cli".into();
    cfg.cli_command = Some("sh".into());
    r.save_custom_provider(cfg).await.unwrap();
    r.note_cli_detection("test-cli", Some(true), Some(true), None, None);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let checks = {
        let (r, stop) = (r.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                r.note_cli_detection("test-cli", Some(true), Some(false), Some(CLI_SIGN_IN_AGAIN), None);
                r.note_cli_detection("test-cli", Some(true), Some(true), None, None);
            }
        })
    };
    for _ in 0..300 {
        let (st, problem) = r.providers_with_problems().into_iter().find(|(s, _)| s.config.id == "test-cli").unwrap();
        assert_eq!(st.health == ProviderHealth::AuthError, problem.is_some(), "{:?} {problem:?}", st.health);
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    checks.join().unwrap();
}

/// S1-23a: an expired login seen in a real run says "sign in again" and is not routed, even while the old sign-in file
/// is still there; signing in again (a newer file) makes the CLI ready. An ineligible account is told apart.
#[cfg(unix)]
#[tokio::test]
async fn an_expired_cli_login_stays_not_ready_until_the_user_signs_in_again() {
    let (r, _calls) = setup(|_, _, model| match model {
        "tier" => Behavior::Err(ProviderError::Auth { message: "ineligibleTier: this account is not eligible".into() }),
        _ => Behavior::Err(ProviderError::Auth { message: "Your login reached its time limit. Please run /login".into() }),
    })
    .await;
    let mut cfg = r.require_config("claude-cli").unwrap();
    cfg.id = "test-cli".into();
    cfg.cli_command = Some("sh".into());
    r.save_custom_provider(cfg).await.unwrap();
    r.set_provider_enabled("test-cli", true).await.unwrap();
    let old_file = now_ms() - 60_000;
    r.note_cli_detection("test-cli", Some(true), Some(true), None, Some(old_file));
    assert!(r.auto_candidates(&[], &subs(), &crate::routing::Needs::default()).iter().any(|m| m.provider == "test-cli"));
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    assert!(r.chat_stream(&model_target("test-cli/opus", &[]), &p, req("x"), CancellationToken::new()).await.is_err());
    assert_eq!(r.cli_problem("test-cli"), Some(CLI_SIGN_IN_AGAIN));
    // the Accounts check still finds the old sign-in file: not ready, not offered
    r.note_cli_detection("test-cli", Some(true), Some(true), None, Some(old_file));
    assert_eq!(r.cli_problem("test-cli"), Some(CLI_SIGN_IN_AGAIN));
    assert!(!r.auto_candidates(&[], &subs(), &crate::routing::Needs::default()).iter().any(|m| m.provider == "test-cli"));
    // a check that did not finish learns nothing
    r.note_cli_detection("test-cli", None, None, None, None);
    assert_eq!(r.cli_problem("test-cli"), Some(CLI_SIGN_IN_AGAIN));
    // the user signed in again: a newer file
    r.note_cli_detection("test-cli", Some(true), Some(true), None, Some(now_ms() + 1));
    assert_eq!(r.cli_problem("test-cli"), None);
    assert!(r.auto_candidates(&[], &subs(), &crate::routing::Needs::default()).iter().any(|m| m.provider == "test-cli"));
    // an account the service does not serve
    assert!(r.chat_stream(&model_target("test-cli/tier", &[]), &p, req("x"), CancellationToken::new()).await.is_err());
    assert_eq!(r.cli_problem("test-cli"), Some(CLI_NOT_ELIGIBLE));
    // the CLI's own check can say so as well; a missing binary clears the reason (it shows "Not installed")
    r.note_cli_detection("test-cli", Some(true), Some(false), Some("sign_in_again"), None);
    assert_eq!(r.cli_problem("test-cli"), Some(CLI_SIGN_IN_AGAIN));
    r.note_cli_detection("test-cli", Some(false), None, None, None);
    assert_eq!(r.cli_problem("test-cli"), None);
    let st = r.list_providers().await.into_iter().find(|p| p.config.id == "test-cli").unwrap();
    assert_eq!(st.health, ProviderHealth::NotInstalled);
}

/// S1-11: a model with 3 recent hard failures is ranked after healthy models for a while; a success or time ends it.
#[tokio::test]
async fn a_model_that_failed_hard_three_times_is_ranked_last_for_a_while() {
    let (r, _calls) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    let needs = crate::routing::Needs::default();
    let base = r.auto_candidates(&[], &prefs(), &needs);
    assert!(base.len() >= 3, "{base:?}");
    let first = base[0].clone();
    let now = now_ms();
    // two failures and rate limits do not move it
    {
        let mut b = r.stats.lock().unwrap();
        b.record_error(&first, now, true);
        b.record_error(&first, now, true);
        for _ in 0..5 {
            b.record_error(&first, now, false);
        }
        b.map.get_mut(&first.to_string()).unwrap().requests = 2; // keep the long-run error rate out of the picture
        b.map.get_mut(&first.to_string()).unwrap().errors = 0;
    }
    assert_eq!(r.auto_candidates(&[], &prefs(), &needs)[0], first);
    // the third hard failure: after every healthy model
    {
        let mut b = r.stats.lock().unwrap();
        b.record_error(&first, now, true);
        let a = b.map.get_mut(&first.to_string()).unwrap();
        a.requests = 2;
        a.errors = 0;
    }
    let after = r.auto_candidates(&[], &prefs(), &needs);
    assert_eq!(after.last(), Some(&first), "{after:?}");
    // the window passes: back in its place
    {
        let mut b = r.stats.lock().unwrap();
        for t in b.map.get_mut(&first.to_string()).unwrap().recent_failures.iter_mut() {
            *t -= crate::stats::RECENT_FAILURE_MS + 1;
        }
    }
    assert_eq!(r.auto_candidates(&[], &prefs(), &needs)[0], first);
    // a success clears it at once
    {
        let mut b = r.stats.lock().unwrap();
        for _ in 0..3 {
            b.record_error(&first, now_ms(), true);
        }
        b.record_ok(&first, 100, None, now_ms());
        let a = b.map.get_mut(&first.to_string()).unwrap();
        a.requests = 2;
        a.errors = 0;
        a.ttft_ms.clear();
    }
    assert_eq!(r.auto_candidates(&[], &prefs(), &needs)[0], first);
}

/// S1-13: a scripted set (402, 429 with a retry hint, 404, ok). The first run reaches the ok model and calls the
/// 402 and 404 models once each (not once per key); the next run goes straight to the ok model.
#[tokio::test]
async fn scripted_failures_pick_the_working_model_first_after_one_round() {
    let (r, calls) = setup(|p, _, model| match (p, model) {
        ("sambanova", _) => Behavior::Err(ProviderError::QuotaExhausted { message: "HTTP 402: payment method required".into() }),
        ("groq", _) => Behavior::Err(ProviderError::RateLimited { retry_after_ms: Some(30_000), message: "HTTP 429: try again in 30s".into() }),
        ("cerebras", "retired-model") => Behavior::Err(ProviderError::ModelNotFound { message: "HTTP 404: model does not exist".into() }),
        _ => Behavior::Ok("ok model"),
    })
    .await;
    for (p, k) in [("sambanova", "s1"), ("sambanova", "s2"), ("groq", "g1"), ("cerebras", "c1"), ("cerebras", "c2")] {
        r.add_key(p, k, k).await.unwrap();
    }
    let t = model_target("sambanova/gemma-4-31B-it", &["groq/openai/gpt-oss-120b", "cerebras/retired-model", "cerebras/gpt-oss-120b"]);
    let p = RoutingPrefs { allow_fallbacks: true, ..prefs() };
    let (m, s) = r.chat_stream(&t, &p, req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "ok model");
    assert_eq!(m.to_string(), "cerebras/gpt-oss-120b");
    let first = calls_of(&calls);
    let count = |model: &str| first.iter().filter(|c| c.ends_with(&format!("|{model}"))).count();
    assert_eq!(count("gemma-4-31B-it"), 1, "402 model retried with another key: {first:?}");
    assert_eq!(count("retired-model"), 1, "404 model retried: {first:?}");
    // round two: straight to the model that answered
    calls.log.lock().unwrap().clear();
    let (m, s) = r.chat_stream(&t, &p, req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "ok model");
    assert_eq!(m.to_string(), "cerebras/gpt-oss-120b");
    let second = calls_of(&calls);
    assert_eq!(second.len(), 1, "{second:?}");
    assert!(second[0].ends_with("|gpt-oss-120b") && second[0].starts_with("cerebras|"), "{second:?}");
}

/// S1-17: a generic 400 from a gateway shows the (redacted) upstream detail and parks the model only briefly.
#[tokio::test]
async fn a_generic_400_shows_the_upstream_detail_and_parks_the_model_briefly() {
    let (r, _calls) = setup(|_, _, _| {
        Behavior::Err(ProviderError::bad_request("HTTP 400: Provider returned error (upstream: tools are not supported for key sk-abcdef123456)"))
    })
    .await;
    r.add_key("groq", "a", "g").await.unwrap();
    let p = RoutingPrefs { only: vec!["groq".into()], allow_fallbacks: false, ..prefs() };
    let e = r.chat_stream(&RouteTarget::Auto { tags: vec![] }, &p, req("x"), CancellationToken::new()).await.err().unwrap();
    let text = e.to_string();
    assert!(text.contains("tools are not supported"), "{text}");
    assert!(!text.contains("sk-abcdef123456"), "{text}");
    let st = r.st.read().unwrap();
    let parked: Vec<i64> = st.model_cooldown.iter().filter(|(k, _)| k.starts_with("groq/")).map(|(_, v)| *v).collect();
    assert!(!parked.is_empty());
    assert!(parked.iter().all(|t| *t <= now_ms() + crate::routing::AUTO_BAD_REQUEST_COOLDOWN_MS), "{parked:?}");
    const { assert!(crate::routing::AUTO_BAD_REQUEST_COOLDOWN_MS <= 5 * 60_000) };
}

// ---------------------------------------------------------------- catalog honesty and picker labels (S1-02, S1-03, S1-08, S1-12, S1-22, S1-26)

/// The builtin catalog with some entries changed (`edit` gets each provider entry).
fn catalog_with(edit: impl Fn(&mut serde_json::Value)) -> String {
    let mut v: serde_json::Value = serde_json::from_str(Router::builtin_catalog()).unwrap();
    for p in v.as_array_mut().unwrap() {
        edit(p);
    }
    v.to_string()
}

async fn setup_catalog(catalog: &str) -> Arc<Router> {
    let factory = Arc::new(FakeFactory { script: Arc::new(|_, _, _| Behavior::Ok("x")), calls: Arc::new(Calls::default()) });
    let r = Router::build(Arc::new(MemStore::default()), Arc::new(MemorySecrets::new()), factory, catalog, false).await.unwrap();
    for id in ["claude-cli", "codex-cli", "gemini-cli", "antigravity-cli", "grok-cli", "qwen-code", "copilot-cli"] {
        r.set_provider_enabled(id, false).await.unwrap();
    }
    r
}

fn models_of(r: &Router, provider: &str) -> Vec<ModelInfo> {
    let st = r.st.read().unwrap();
    let cfg = st.config(provider).unwrap();
    st.provider_models(&cfg)
}

fn tagged(m: &ModelInfo, t: &str) -> bool {
    m.tags.iter().any(|x| x == t)
}

#[tokio::test]
async fn subscription_cli_models_are_labelled_and_never_free() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    for id in ["claude-cli", "codex-cli", "gemini-cli"] {
        let ms = models_of(&r, id);
        assert!(!ms.is_empty(), "{id}");
        assert!(ms.iter().all(|m| tagged(m, model_label::SUBSCRIPTION) && !m.free), "{id}");
        assert!(ms.iter().all(|m| !tagged(m, model_label::UNVERIFIED)), "only free models carry a verified label");
    }
    assert!(models_of(&r, "groq").iter().all(|m| !tagged(m, model_label::SUBSCRIPTION)));
}

/// S1-02: Auto (free first, no tags) skips a signed-in subscription CLI unless the user allows it for Auto.
#[cfg(unix)]
#[tokio::test]
async fn auto_skips_subscription_clis_unless_the_user_allows_them() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    let mut cfg = r.require_config("claude-cli").unwrap();
    cfg.id = "test-cli".into();
    cfg.cli_command = Some("sh".into());
    r.save_custom_provider(cfg).await.unwrap();
    r.set_provider_enabled("test-cli", true).await.unwrap();
    r.set_cli_readiness("test-cli", Some(true), Some(true));
    let needs = crate::routing::Needs::default();
    let is_cli = |m: &ModelRef| m.provider == "test-cli";
    assert!(!r.auto_candidates(&[], &prefs(), &needs).iter().any(is_cli), "off by default");
    assert!(r.auto_candidates(&[], &subs(), &needs).iter().any(is_cli), "allowed for Auto");
    assert!(r.auto_candidates(&["subscription".into()], &prefs(), &needs).iter().any(is_cli), "asked for by tag");
    // still never in a free-only route, and a pick by hand works without the opt-in
    assert!(!r.auto_candidates(&["free".into()], &subs(), &needs).iter().any(is_cli));
    let (m, _s) = r.chat_stream(&model_target("test-cli/opus", &[]), &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(m.provider, "test-cli");
    // with only the CLI usable, Auto says how to allow it
    let p = RoutingPrefs { only: vec!["test-cli".into()], ..prefs() };
    let e = r.chat_stream(&RouteTarget::Auto { tags: vec![] }, &p, req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(e.to_string().contains("allow them under Routing"), "{e}");
}

/// S1-03: a provider can be free, trial or paid; Auto (free first) never uses a trial unless the user allows it.
#[tokio::test]
async fn a_trial_provider_is_not_free_and_auto_uses_it_only_when_allowed() {
    let catalog = catalog_with(|p| {
        if p["id"] == "cerebras" {
            p["allowance"] = serde_json::json!("trial");
        }
    });
    let r = setup_catalog(&catalog).await;
    for id in ["groq", "cerebras", "openai"] {
        r.add_key(id, "a", "k").await.unwrap();
    }
    let st_allowance = |id: &str| {
        let st = r.st.read().unwrap();
        st.allowance(&st.config(id).unwrap())
    };
    assert_eq!(st_allowance("groq"), Allowance::Free);
    assert_eq!(st_allowance("cerebras"), Allowance::Trial);
    assert_eq!(st_allowance("openai"), Allowance::Paid);
    // the public getter Accounts reads gives the same answer, also for a provider with no listed models
    let terms = |id: &str| r.provider_terms(id).map(|t| (t.allowance, t.experimental, t.media_only));
    assert_eq!(terms("cerebras"), Some((Allowance::Trial, false, false)));
    assert_eq!(terms("groq"), Some((Allowance::Free, false, false)));
    assert_eq!(terms("no-such-provider"), None);
    assert_eq!(terms("grok-cli").map(|t| t.1), Some(true), "experimental CLI bridge");
    assert_eq!(terms("fal").map(|t| t.2), Some(true), "media-only provider");
    // trial models are labelled and never free; free and paid ones keep their flags
    assert!(models_of(&r, "cerebras").iter().all(|m| tagged(m, model_label::TRIAL) && !m.free));
    assert!(models_of(&r, "groq").iter().any(|m| m.free && !tagged(m, model_label::TRIAL)));
    assert!(models_of(&r, "openai").iter().all(|m| !m.free && !tagged(m, model_label::TRIAL)));
    let needs = crate::routing::Needs::default();
    let providers = |v: Vec<ModelRef>| v.into_iter().map(|m| m.provider).collect::<Vec<_>>();
    let auto = providers(r.auto_candidates(&[], &prefs(), &needs));
    assert!(!auto.contains(&"cerebras".to_string()), "{auto:?}");
    assert!(auto.contains(&"groq".to_string()) && auto.contains(&"openai".to_string()), "{auto:?}");
    // free-only and the free tag never use a trial, even when allowed
    let allowed = RoutingPrefs { auto_trial: true, ..prefs() };
    assert!(!providers(r.auto_candidates(&["free".into()], &allowed, &needs)).contains(&"cerebras".to_string()));
    assert!(!providers(r.auto_candidates(&[], &RoutingPrefs { free_only: true, ..allowed.clone() }, &needs)).contains(&"cerebras".to_string()));
    // allowed: after the free models, before the paid ones
    let auto = providers(r.auto_candidates(&[], &allowed, &needs));
    let first = |id: &str| auto.iter().position(|p| p == id).unwrap();
    let last = |id: &str| auto.iter().rposition(|p| p == id).unwrap();
    assert!(last("groq") < first("cerebras") && last("cerebras") < first("openai"), "{auto:?}");
    // asked for by tag
    assert!(providers(r.auto_candidates(&["trial".into()], &prefs(), &needs)).iter().all(|p| p == "cerebras"));
}

/// S1-26: CLI bridges other than claude, codex and gemini are experimental: labelled, never used by Auto.
#[cfg(unix)]
#[tokio::test]
async fn experimental_cli_bridges_are_labelled_and_never_used_by_auto() {
    let catalog = catalog_with(|p| {
        if p["id"] == "copilot-cli" || p["id"] == "claude-cli" {
            p["cliCommand"] = serde_json::json!("sh");
        }
    });
    let r = setup_catalog(&catalog).await;
    for id in ["copilot-cli", "claude-cli"] {
        r.set_provider_enabled(id, true).await.unwrap();
        r.set_cli_readiness(id, Some(true), Some(true));
    }
    {
        let st = r.st.read().unwrap();
        for id in ["copilot-cli", "grok-cli", "antigravity-cli", "qwen-code"] {
            assert!(st.is_experimental(&st.config(id).unwrap()), "{id}");
        }
        for id in ["claude-cli", "codex-cli", "gemini-cli", "groq"] {
            assert!(!st.is_experimental(&st.config(id).unwrap()), "{id}");
        }
    }
    assert!(models_of(&r, "copilot-cli").iter().all(|m| tagged(m, model_label::EXPERIMENTAL)));
    let needs = crate::routing::Needs::default();
    for tags in [vec![], vec!["subscription".to_string()], vec!["experimental".to_string()]] {
        let c = r.auto_candidates(&tags, &subs(), &needs);
        assert!(!c.iter().any(|m| m.provider == "copilot-cli"), "{tags:?} {c:?}");
    }
    assert!(r.auto_candidates(&[], &subs(), &needs).iter().any(|m| m.provider == "claude-cli"));
}

/// S1-12: keyless hosted models are labelled best effort and come after keyed free models, whatever the sort.
#[tokio::test]
async fn keyless_models_are_best_effort_and_ranked_after_keyed_free_models() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.add_key("groq", "a", "g").await.unwrap();
    assert!(models_of(&r, "pollinations").iter().all(|m| tagged(m, model_label::BEST_EFFORT)));
    assert!(models_of(&r, "groq").iter().all(|m| !tagged(m, model_label::BEST_EFFORT)));
    let keyless = |m: &ModelRef| ["pollinations", "llm7", "ovh", "kilo"].contains(&m.provider.as_str());
    let needs = crate::routing::Needs::default();
    for sort in [RouteSort::FreeFirst, RouteSort::Price, RouteSort::Throughput, RouteSort::Latency, RouteSort::Quality] {
        let c = r.auto_candidates(&["free".into()], &RoutingPrefs { sort, ..prefs() }, &needs);
        let first_keyless = c.iter().position(keyless).expect("keyless models are still candidates");
        assert!(c[..first_keyless].iter().any(|m| m.provider == "groq"), "{sort:?} {c:?}");
        assert!(c[first_keyless..].iter().all(keyless), "{sort:?} {c:?}");
    }
    // a key on a provider that also works without one: no longer best effort
    r.add_key("ovh", "a", "o").await.unwrap();
    assert!(models_of(&r, "ovh").iter().all(|m| !tagged(m, model_label::BEST_EFFORT)));
}

/// S1-08: a free model shows the date it was checked, or "unverified"; Auto prefers checked ones.
#[tokio::test]
async fn free_models_carry_a_verified_date_or_unverified_and_auto_prefers_verified() {
    let catalog = catalog_with(|p| {
        if p["id"] == "cerebras" {
            p["defaultModels"][0]["verified"] = serde_json::json!("2026-12-20");
        }
    });
    let r = setup_catalog(&catalog).await;
    r.add_key("groq", "a", "g").await.unwrap();
    r.add_key("cerebras", "a", "c").await.unwrap();
    let verified_id = models_of(&r, "cerebras")[0].id.clone();
    for m in models_of(&r, "groq").iter().chain(models_of(&r, "cerebras").iter()).filter(|m| m.free) {
        let dated = m.tags.iter().any(|t| t == "verified:2026-12-20");
        assert_eq!(dated, m.provider == "cerebras" && m.id == verified_id, "{m:?}");
        assert_eq!(tagged(m, model_label::UNVERIFIED), !dated, "{m:?}");
    }
    let c = r.auto_candidates(&["free".into()], &prefs(), &crate::routing::Needs::default());
    assert_eq!(c[0], ModelRef::new("cerebras", &verified_id), "{c:?}");
}

/// S1-22: a new key lists the provider's models; a model the listing stops showing is flagged.
#[tokio::test]
async fn a_new_key_lists_models_and_removed_models_are_flagged() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.list_on_key_add.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(!r.st.read().unwrap().models.contains_key("groq"));
    r.add_key("groq", "a", "g").await.unwrap();
    let mut listed = false;
    for _ in 0..100 {
        if r.st.read().unwrap().models.get("groq").is_some_and(|m| !m.is_empty()) {
            listed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(listed, "adding a key lists the models");
    // the cache knew a model the provider no longer lists (fake listing = the catalog defaults)
    {
        let mut st = r.st.write().unwrap();
        let cfg = st.config("groq").unwrap();
        let mut old = cfg.default_models[0].clone();
        old.id = "retired-model".into();
        st.models.get_mut("groq").unwrap().push(crate::state::enrich_model(&cfg, old));
    }
    let diff = r.refresh_provider("groq").await.unwrap();
    assert_eq!(diff.removed, vec!["retired-model".to_string()]);
    assert!(diff.added.is_empty() && diff.catalog_missing.is_empty() && diff.not_in_catalog == 0, "{diff:?}");
    assert_eq!(r.delisted_models().into_iter().map(|x| x.0).collect::<Vec<_>>(), vec!["groq/retired-model".to_string()]);
    assert!(!models_of(&r, "groq").iter().any(|m| m.id == "retired-model"));
    // listed again: the flag goes away
    {
        let mut st = r.st.write().unwrap();
        let cfg = st.config("groq").unwrap();
        st.builtin.iter_mut().find(|c| c.id == "groq").unwrap().default_models.push({
            let mut m = cfg.default_models[0].clone();
            m.id = "retired-model".into();
            m
        });
    }
    let diff = r.refresh_provider("groq").await.unwrap();
    assert_eq!(diff.added, vec!["retired-model".to_string()]);
    assert!(r.delisted_models().is_empty());
    // no key: nothing is listed
    assert!(r.refresh_provider("openai").await.is_err());
}

/// S2-103: a stream the caller drops before the model finished is recorded as stopped (ok, with its own marker), a
/// finished one as a plain success, so the Usage page can count stopped requests apart from errors.
#[tokio::test]
async fn a_stopped_stream_is_recorded_as_stopped_not_as_a_plain_success() {
    let calls = Arc::new(Calls::default());
    let factory = Arc::new(FakeFactory { script: Arc::new(|_: &str, _: Option<&str>, _: &str| Behavior::Ok("hi")), calls });
    let store = Arc::new(MemStore::default());
    let usage = store.usage.clone();
    let r = Router::build(store, Arc::new(MemorySecrets::new()), factory, Router::builtin_catalog(), false).await.unwrap();
    for id in ["claude-cli", "codex-cli", "gemini-cli"] {
        r.set_provider_enabled(id, false).await.unwrap();
    }
    r.add_key("groq", "a", "k1").await.unwrap();
    let t = model_target("groq/openai/gpt-oss-120b", &[]);
    let wait = |n: usize| {
        let usage = usage.clone();
        async move {
            // the record is written by a spawned task: wait for it, not for a fixed time
            for _ in 0..500 {
                if usage.lock().unwrap().len() >= n {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("no usage record");
        }
    };

    let (_, s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    assert_eq!(drain(s).await, "hi");
    wait(1).await;
    let (_, mut s) = r.chat_stream(&t, &prefs(), req("x"), CancellationToken::new()).await.unwrap();
    assert!(matches!(s.next().await, Some(Ok(StreamEvent::TextDelta { .. }))));
    drop(s); // Stop: the rest is never read
    wait(2).await;

    let recs = usage.lock().unwrap().clone();
    assert!(recs[0].ok && recs[0].error.is_none(), "{:?}", recs[0]);
    assert!(recs[1].ok, "a stop is not an error");
    assert_eq!(recs[1].error.as_deref(), Some(crate::USAGE_STOPPED));
}

/// S1-58: the engine sizes an Auto request for the model Auto tries first; that is the head of the real candidate list.
#[tokio::test]
async fn first_candidate_is_the_head_of_the_auto_candidates() {
    let (r, _) = setup(|_, _, _| Behavior::Ok("hi")).await;
    r.add_key("groq", "a", "k1").await.unwrap();
    let auto = RouteTarget::Auto { tags: vec![] };
    let head = r.auto_candidates(&[], &prefs(), &crate::routing::Needs { tools: true, ..Default::default() }).into_iter().next();
    assert!(head.is_some());
    assert_eq!(r.first_candidate(&auto, &prefs(), true).await, head);
    let fixed = model_target("groq/openai/gpt-oss-120b", &[]);
    assert_eq!(r.first_candidate(&fixed, &prefs(), true).await, Some("groq/openai/gpt-oss-120b".parse().unwrap()));
    assert_eq!(r.first_candidate(&RouteTarget::Preset { slug: "x".into() }, &prefs(), true).await, None);
}

/// S2-148: a short key shows only its last few characters; a long one its first and last four.
#[test]
fn short_keys_show_only_their_last_characters() {
    use crate::state::mask_key;
    assert_eq!(mask_key("abc"), "••••");
    assert_eq!(mask_key("abcdefgh"), "••••fgh");
    assert_eq!(mask_key("sk-0123456789abcdef"), "••••def");
    assert_eq!(mask_key("gsk_abcdefghijklmnop1234"), "gsk_…1234");
}

/// S2-94: when routing filters remove every candidate, the error names the filter to turn off.
#[tokio::test]
async fn a_routing_dead_end_names_the_blocking_filter() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.add_key("groq", "a", "k").await.unwrap();
    r.add_key("openai", "a", "k").await.unwrap();
    let err = |t: RouteTarget, p: RoutingPrefs| {
        let r = r.clone();
        async move { r.chat_stream(&t, &p, req("x"), CancellationToken::new()).await.err().unwrap().to_string() }
    };
    let auto = RouteTarget::Auto { tags: vec![] };
    // an "only" list naming a provider that has nothing usable
    let e = err(auto.clone(), RoutingPrefs { only: vec!["no-such-provider".into()], ..prefs() }).await;
    assert!(e.contains("no usable model matches") && e.contains("Blocking routing filter: only."), "{e}");
    // free-only with a paid model picked
    let e = err(model_target("openai/gpt-6.3-astra", &[]), RoutingPrefs { free_only: true, ..prefs() }).await;
    assert!(e.contains("passed the routing filters") && e.contains("Blocking routing filter: free-only."), "{e}");
    // two filters that each block alone are both named
    let p = RoutingPrefs { free_only: true, ignore: vec!["openai".into()], ..prefs() };
    let e = err(model_target("openai/gpt-6.3-astra", &[]), p).await;
    assert!(e.contains("Blocking routing filter: free-only, ignore.") || e.contains("Blocking routing filter: ignore, free-only."), "{e}");
    // no filter is to blame: a tag no model has
    let e = err(RouteTarget::Auto { tags: vec!["no-such-tag".into()] }, RoutingPrefs { only: vec!["groq".into()], ..prefs() }).await;
    assert!(!e.contains("Blocking routing filter"), "{e}");
}

/// S1-30: a saved key the keychain does not give back is "could not be read", never "add a key".
#[tokio::test]
async fn a_saved_key_the_keychain_cannot_read_is_not_reported_as_missing() {
    #[derive(Default)]
    struct Lockable(MemorySecrets, std::sync::atomic::AtomicBool);
    #[async_trait]
    impl SecretStore for Lockable {
        async fn get(&self, p: &str, l: &str) -> Option<String> {
            if self.1.load(std::sync::atomic::Ordering::SeqCst) {
                return None;
            }
            self.0.get(p, l).await
        }
        async fn set(&self, p: &str, l: &str, s: &str) -> Result<(), String> {
            self.0.set(p, l, s).await
        }
        async fn delete(&self, p: &str, l: &str) -> Result<(), String> {
            self.0.delete(p, l).await
        }
    }
    let secrets = Arc::new(Lockable::default());
    let factory = Arc::new(FakeFactory { script: Arc::new(|_, _, _| Behavior::Ok("x")), calls: Arc::new(Calls::default()) });
    let r = Router::build(Arc::new(MemStore::default()), secrets.clone(), factory, Router::builtin_catalog(), false).await.unwrap();
    r.add_key("groq", "a", "gsk_abcdefghijklmnop").await.unwrap();
    secrets.1.store(true, std::sync::atomic::Ordering::SeqCst);
    let p = RoutingPrefs { only: vec!["groq".into()], ..prefs() };
    let e = r.chat_stream(&model_target("groq/openai/gpt-oss-120b", &[]), &p, req("x"), CancellationToken::new()).await.err().unwrap();
    let text = e.to_string();
    assert!(matches!(e, ProviderError::Auth { .. }), "{e:?}");
    assert!(text.contains("could not be read from the system keychain"), "{text}");
    assert!(!text.contains("Add an API key"), "{text}");
    // the Accounts test says the same (health detail with a stable code)
    let st = r.test_provider("groq").await.unwrap();
    assert_eq!(st.health, ProviderHealth::NoKey);
    assert_eq!(st.last_error.as_deref(), Some(crate::KEY_UNREADABLE));
    // with no key at all the old advice stays
    let (r2, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    let e = r2.chat_stream(&model_target("openai/gpt-6.3-astra", &[]), &RoutingPrefs { only: vec!["openai".into()], ..prefs() }, req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(!e.to_string().contains("keychain"), "{e}");
}

/// QA7: "GEMİNİ" typed on a Turkish keyboard is `gemini`, also in lists an older version saved with a combining dot.
#[tokio::test]
async fn provider_lists_understand_turkish_capitals() {
    assert_eq!(crate::fold_provider_id(" GEMİNİ "), "gemini");
    assert_eq!(crate::fold_provider_id("NVIDIA"), "nvidia");
    assert_eq!(crate::fold_provider_id("nvıdıa"), "nvidia");
    assert_eq!(crate::fold_provider_id(&"GEMİNİ".to_lowercase()), "gemini");
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    r.add_key("gemini", "a", "k").await.unwrap();
    r.add_key("groq", "a", "k").await.unwrap();
    let auto = RouteTarget::Auto { tags: vec!["free".into()] };
    for typed in ["GEMİNİ".to_string(), "GEMİNİ".to_lowercase()] {
        let only = RoutingPrefs { only: vec![typed.clone()], ..prefs() };
        let (m, _s) = r.chat_stream(&auto, &only, req("x"), CancellationToken::new()).await.unwrap_or_else(|e| panic!("{typed:?}: {e}"));
        assert_eq!(m.provider, "gemini");
        let order = RoutingPrefs { order: vec![typed.clone()], ..prefs() };
        assert_eq!(r.first_candidate(&auto, &order, false).await.unwrap().provider, "gemini");
        let ignore = RoutingPrefs { only: vec!["gemini".into()], ignore: vec![typed], ..prefs() };
        assert_eq!(r.first_candidate(&auto, &ignore, false).await, None);
    }
}

/// QA7: the label check and the save are one step, so of several windows adding one label only one succeeds, and
/// unnamed keys added at once all get their own label.
#[tokio::test]
async fn keys_added_at_the_same_time_do_not_replace_each_other() {
    /// A keychain that lets other tasks run in the middle of a write.
    #[derive(Default)]
    struct Slow(MemorySecrets);
    #[async_trait]
    impl SecretStore for Slow {
        async fn get(&self, p: &str, l: &str) -> Option<String> {
            self.0.get(p, l).await
        }
        async fn set(&self, p: &str, l: &str, s: &str) -> Result<(), String> {
            for _ in 0..5 {
                tokio::task::yield_now().await;
            }
            self.0.set(p, l, s).await
        }
        async fn delete(&self, p: &str, l: &str) -> Result<(), String> {
            self.0.delete(p, l).await
        }
    }
    let secrets = Arc::new(Slow::default());
    let factory = Arc::new(FakeFactory { script: Arc::new(|_, _, _| Behavior::Ok("x")), calls: Arc::new(Calls::default()) });
    let r = Router::build(Arc::new(MemStore::default()), secrets.clone(), factory, Router::builtin_catalog(), false).await.unwrap();
    let (a, b) = tokio::join!(r.save_key("groq", crate::KeySlot::New("dbl"), "first-key"), r.save_key("groq", crate::KeySlot::New("dbl"), "second-key"));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(a.is_ok());
    assert_eq!(b.unwrap_err(), crate::KeySlotError::Taken);
    assert_eq!(secrets.get("groq", "dbl").await.as_deref(), Some("first-key"));

    let six = futures::future::join_all((0..6).map(|i| {
        let r = r.clone();
        async move { r.save_key("mistral", crate::KeySlot::Next, &format!("key-value-{i}")).await.unwrap().unwrap().label }
    }))
    .await;
    let distinct: std::collections::HashSet<&String> = six.iter().collect();
    assert_eq!(distinct.len(), 6, "{six:?}");

    assert_eq!(r.save_key("groq", crate::KeySlot::Existing("ghost"), "k").await.unwrap().unwrap_err(), crate::KeySlotError::Missing);
    assert!(r.save_key("groq", crate::KeySlot::Existing("dbl"), "third-key").await.unwrap().is_ok());
}

/// S2-229: whoever saves a key, a label that looks like a saved one is that one.
#[tokio::test]
async fn a_label_in_another_spelling_is_the_saved_one() {
    use crate::{KeySlot, KeySlotError};
    let factory = Arc::new(FakeFactory { script: Arc::new(|_, _, _| Behavior::Ok("x")), calls: Arc::new(Calls::default()) });
    let secrets = Arc::new(MemorySecrets::new());
    let r = Router::build(Arc::new(MemStore::default()), secrets.clone(), factory, Router::builtin_catalog(), false).await.unwrap();
    let (one, two) = ("ki\u{15F}isel", "kis\u{327}isel");
    r.add_key("groq", one, "fake-one").await.unwrap();
    assert_eq!(r.save_key("groq", KeySlot::New(two), "fake-two").await.unwrap().unwrap_err(), KeySlotError::Taken);
    assert_eq!(secrets.get("groq", one).await.as_deref(), Some("fake-one"));
    assert_eq!(r.add_key("groq", two, "fake-three").await.unwrap().label, one);
    assert_eq!(r.save_key("groq", KeySlot::Existing(two), "fake-four").await.unwrap().unwrap().label, one);
    assert_eq!(secrets.get("groq", one).await.as_deref(), Some("fake-four"));
    assert_eq!(secrets.get("groq", two).await, None);
    assert_eq!(r.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap().keys.len(), 1);
}

/// QA7: a partial order puts the keys it leaves out after the named ones, each with its own priority.
#[tokio::test]
async fn a_partial_key_order_leaves_no_equal_priorities() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    for l in ["a", "b", "c"] {
        r.add_key("groq", l, "k").await.unwrap();
    }
    r.set_key_order("groq", &["c".to_string()]).await.unwrap();
    let mut keys = r.list_providers().await.into_iter().find(|s| s.config.id == "groq").unwrap().keys;
    keys.sort_by_key(|k| k.priority);
    assert_eq!(keys.iter().map(|k| (k.label.as_str(), k.priority)).collect::<Vec<_>>(), [("c", 0), ("a", 10), ("b", 20)]);
    assert!(r.set_key_order("groq", &["a".into(), "ghost".into()]).await.is_err());
    assert!(r.set_key_order("groq", &["a".into(), "a".into()]).await.is_err());
}

/// QA7: a model of a provider that does not exist is "model not found", not "authentication failed, add a key".
#[tokio::test]
async fn an_unknown_provider_is_not_an_authentication_error() {
    let (r, _c) = setup(|_, _, _| Behavior::Ok("x")).await;
    let p = RoutingPrefs { allow_fallbacks: false, ..prefs() };
    let e = r.chat_stream(&model_target("nope/nope", &[]), &p, req("x"), CancellationToken::new()).await.err().unwrap();
    assert!(matches!(e, ProviderError::ModelNotFound { .. }), "{e:?}");
    assert!(!e.to_string().contains("API key"), "{e}");
}
