//! Polymind AS an MCP server (streamable HTTP), mounted by the gateway at `/mcp`.
//! Tools: `list_models`, `ask_model`, `council`.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use pm_types::{
    CancellationToken, ChatRequest, Message, ModelInfo, ModelRef, ModelRouter, ProviderError, RouteTarget, RoutingPrefs, StreamEvent,
};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, ListToolsResult, PaginatedRequestParams,
    ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, ServerHandler};
use serde_json::{json, Value};

const ASK_TIMEOUT: Duration = Duration::from_secs(180);

const INSTRUCTIONS: &str = "Polymind gives you access to a pool of free (and locally configured) language models \
from many providers (NVIDIA NIM, Groq, Gemini, OpenRouter :free, Cerebras, local Ollama, ...). \
Use `list_models` to see what is available, `ask_model` to get a second opinion or offload a sub-task to another model \
(model = \"auto\" or \"free\" lets Polymind pick), and `council` to ask several models in parallel and optionally \
synthesize one answer.";

#[derive(Clone)]
struct PolymindServer {
    router: Arc<dyn ModelRouter>,
}

fn default_prefs(free_only: bool) -> RoutingPrefs {
    let mut p: RoutingPrefs = serde_json::from_value(json!({})).unwrap_or_default();
    p.allow_fallbacks = true;
    p.require_capabilities = true;
    p.free_only = free_only;
    p
}

fn obj(v: Value) -> Arc<serde_json::Map<String, Value>> {
    Arc::new(v.as_object().cloned().unwrap_or_default())
}

fn tool_list() -> Vec<Tool> {
    vec![
        Tool::new(
            "list_models",
            "List models available through Polymind (provider/model ids, whether they are free, context window, tags).",
            obj(json!({
                "type": "object",
                "properties": {
                    "free_only": {"type": "boolean", "description": "Only models usable at zero cost"},
                    "tag": {"type": "string", "description": "Only models carrying this tag (e.g. coding, reasoning, fast, vision)"}
                }
            })),
        ),
        Tool::new(
            "ask_model",
            "Ask another model a question and return its answer. `model` is \"provider/model\", or \"auto\" / \"free\" to let Polymind choose a free model.",
            obj(json!({
                "type": "object",
                "properties": {
                    "model": {"type": "string", "description": "\"provider/model\", \"auto\" or \"free\" (default)"},
                    "prompt": {"type": "string", "description": "The question / task"},
                    "system": {"type": "string", "description": "Optional system prompt"}
                },
                "required": ["prompt"]
            })),
        ),
        Tool::new(
            "council",
            "Ask several models the same question in parallel and return every answer, optionally with a synthesized final answer.",
            obj(json!({
                "type": "object",
                "properties": {
                    "prompt": {"type": "string"},
                    "models": {"type": "array", "items": {"type": "string"}, "description": "provider/model ids (default: 3 diverse free models)"},
                    "synthesize": {"type": "boolean", "description": "Have the first model merge the answers into one"}
                },
                "required": ["prompt"]
            })),
        ),
    ]
}

/// Resolve the `model` argument into a routing target.
fn target_for(model: Option<&str>) -> Result<(RouteTarget, bool, String), String> {
    match model.map(str::trim).filter(|m| !m.is_empty()) {
        None => Ok((RouteTarget::Auto { tags: vec![] }, true, String::new())),
        Some(m) if m.eq_ignore_ascii_case("auto") => Ok((RouteTarget::Auto { tags: vec![] }, false, String::new())),
        Some(m) if m.eq_ignore_ascii_case("free") => Ok((RouteTarget::Auto { tags: vec![] }, true, String::new())),
        Some(m) => {
            let r: ModelRef = m.parse()?;
            let id = r.model.clone();
            Ok((RouteTarget::Model { model: r, fallbacks: vec![] }, false, id))
        }
    }
}

async fn ask(
    router: &Arc<dyn ModelRouter>,
    model: Option<&str>,
    system: Option<&str>,
    prompt: &str,
    cancel: CancellationToken,
) -> Result<(ModelRef, String), String> {
    let (target, free_only, model_id) = target_for(model)?;
    let prefs = default_prefs(free_only);
    let req = ChatRequest {
        model: model_id,
        system: system.map(|s| s.to_string()),
        messages: vec![Message::user_text(prompt)],
        ..Default::default()
    };
    let fut = async {
        let (used, mut stream) = router
            .chat_stream(&target, &prefs, req, cancel.clone())
            .await
            .map_err(|e: ProviderError| e.to_string())?;
        let mut text = String::new();
        while let Some(ev) = stream.next().await {
            match ev {
                Ok(StreamEvent::TextDelta { text: t }) => text.push_str(&t),
                Ok(StreamEvent::Done { .. }) => break,
                Ok(_) => {}
                Err(e) => {
                    if text.is_empty() {
                        return Err(e.to_string());
                    }
                    break;
                }
            }
        }
        Ok::<_, String>((used, text))
    };
    // The client cancelling the call (or closing its session) ends the wait at once, even if the provider stream
    // does not notice the token by itself.
    let cancelled = cancel.clone();
    tokio::select! {
        _ = cancelled.cancelled() => Err("cancelled".into()),
        r = tokio::time::timeout(ASK_TIMEOUT, fut) => match r {
            Ok(r) => r,
            Err(_) => {
                cancel.cancel();
                Err(format!("timed out after {}s", ASK_TIMEOUT.as_secs()))
            }
        },
    }
}

fn model_json(m: &ModelInfo) -> Value {
    json!({
        "id": m.model_ref().to_string(),
        "name": m.display_name,
        "free": m.free,
        "contextWindow": m.context_window,
        "tags": m.tags,
        "tools": m.capabilities.tools,
        "vision": m.capabilities.vision,
        "reasoning": m.capabilities.reasoning,
    })
}

/// Pick up to `n` diverse free text models: one per provider first.
fn diverse_free(models: &[ModelInfo], n: usize) -> Vec<String> {
    let mut free: Vec<&ModelInfo> = models
        .iter()
        .filter(|m| m.free && m.output_modalities.contains(&pm_types::Modality::Text) && !m.tags.iter().any(|t| t == "embedding"))
        .collect();
    // prefer bigger contexts / quality-tagged models
    free.sort_by_key(|m| {
        let q = m.tags.iter().any(|t| t == "quality" || t == "large" || t == "reasoning") as u8;
        std::cmp::Reverse((q, m.context_window.unwrap_or(0)))
    });
    let mut out: Vec<String> = Vec::new();
    let mut providers = std::collections::HashSet::new();
    for m in &free {
        if out.len() >= n {
            break;
        }
        if providers.insert(m.provider.clone()) {
            out.push(m.model_ref().to_string());
        }
    }
    for m in &free {
        if out.len() >= n {
            break;
        }
        let r = m.model_ref().to_string();
        if !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

/// Most models one `council` call fans out to: a client must not be able to start hundreds of parallel requests.
const MAX_COUNCIL_MODELS: usize = 8;

/// The `models` argument of `council`: trimmed, non-empty, de-duplicated, at most [`MAX_COUNCIL_MODELS`].
fn council_models(v: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in v.and_then(|v| v.as_array()).into_iter().flatten().filter_map(|x| x.as_str()).map(str::trim) {
        if out.len() >= MAX_COUNCIL_MODELS {
            break;
        }
        if !m.is_empty() && !out.iter().any(|o| o == m) {
            out.push(m.to_string());
        }
    }
    out
}

fn text_result(s: impl Into<String>) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(s)])
}
fn error_result(s: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(s)])
}

impl PolymindServer {
    async fn do_call(&self, name: &str, args: serde_json::Map<String, Value>, cancel: CancellationToken) -> CallToolResult {
        let s = |k: &str| args.get(k).and_then(|v| v.as_str()).map(|v| v.to_string());
        match name {
            "list_models" => {
                let free_only = args.get("free_only").and_then(|v| v.as_bool()).unwrap_or(false);
                let tag = s("tag");
                let models = self.router.list_models().await;
                let list: Vec<Value> = models
                    .iter()
                    .filter(|m| !free_only || m.free)
                    .filter(|m| tag.as_ref().map(|t| m.tags.iter().any(|x| x.eq_ignore_ascii_case(t))).unwrap_or(true))
                    .map(model_json)
                    .collect();
                text_result(serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()))
            }
            "ask_model" => {
                let Some(prompt) = s("prompt").filter(|p| !p.trim().is_empty()) else {
                    return error_result("`prompt` is required");
                };
                match ask(&self.router, s("model").as_deref(), s("system").as_deref(), &prompt, cancel).await {
                    Ok((used, text)) => text_result(format!("[{used}]\n{text}")),
                    Err(e) => error_result(format!("ask_model failed: {e}")),
                }
            }
            "council" => {
                let Some(prompt) = s("prompt").filter(|p| !p.trim().is_empty()) else {
                    return error_result("`prompt` is required");
                };
                let synthesize = args.get("synthesize").and_then(|v| v.as_bool()).unwrap_or(false);
                let mut models = council_models(args.get("models"));
                if models.is_empty() {
                    models = diverse_free(&self.router.list_models().await, 3);
                }
                if models.is_empty() {
                    return error_result("no free models available; pass `models` explicitly");
                }
                let answers = futures::future::join_all(models.iter().map(|m| {
                    let router = self.router.clone();
                    let prompt = prompt.clone();
                    let cancel = cancel.child_token();
                    let m = m.clone();
                    async move {
                        let r = ask(&router, Some(&m), None, &prompt, cancel).await;
                        (m, r)
                    }
                }))
                .await;
                let mut out = String::new();
                let mut ok_answers: Vec<(String, String)> = Vec::new();
                for (m, r) in &answers {
                    match r {
                        Ok((used, text)) => {
                            out.push_str(&format!("## {used}\n{text}\n\n"));
                            ok_answers.push((used.to_string(), text.clone()));
                        }
                        Err(e) => out.push_str(&format!("## {m}\n(failed: {e})\n\n")),
                    }
                }
                if ok_answers.is_empty() {
                    return error_result(format!("all council members failed:\n{out}"));
                }
                if synthesize {
                    let mut p = format!("Question:\n{prompt}\n\nSeveral models answered. Merge them into one best answer; note disagreements briefly.\n\n");
                    for (m, a) in &ok_answers {
                        p.push_str(&format!("### {m}\n{a}\n\n"));
                    }
                    // the first member that actually answered merges (a failed first member would just fail again)
                    let first = ok_answers.first().map(|(m, _)| m.clone());
                    match ask(&self.router, first.as_deref(), Some("You synthesize answers from several AI models."), &p, cancel).await {
                        Ok((used, t)) => out.push_str(&format!("## Synthesis ({used})\n{t}\n")),
                        Err(e) => out.push_str(&format!("## Synthesis\n(failed: {e})\n")),
                    }
                }
                text_result(out)
            }
            other => error_result(format!("unknown tool '{other}'")),
        }
    }
}

impl ServerHandler for PolymindServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("polymind", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tool_list()))
    }

    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let res = self.do_call(request.name.as_ref(), args, context.ct.clone()).await;
        Ok(res.into())
    }
}

/// Polymind as an MCP server over streamable HTTP. Mount it at `/mcp`:
/// `Router::new().nest_service("/mcp", polymind_mcp_service(router))`
/// (the returned router already serves the service at both `/` and any sub path).
/// Only loopback `Host` headers are accepted (DNS-rebinding protection); for a gateway bound to a LAN address use
/// [`polymind_mcp_service_with_hosts`].
pub fn polymind_mcp_service(router: Arc<dyn ModelRouter>) -> axum::Router {
    service_with_config(router, StreamableHttpServerConfig::default())
}

/// Like [`polymind_mcp_service`], but requests may also carry the given `Host` values (`"192.168.1.5"`,
/// `"pc.local:4141"`; without a port any port matches) in addition to localhost / 127.0.0.1 / ::1. Meant for a
/// gateway bound to a LAN address that authenticates `/mcp` with its own API keys. Blank entries are ignored, so an
/// empty list keeps the loopback-only default (it never switches the check off).
pub fn polymind_mcp_service_with_hosts(router: Arc<dyn ModelRouter>, extra_hosts: &[String]) -> axum::Router {
    let cfg = StreamableHttpServerConfig::default();
    let hosts = allowed_hosts(&cfg.allowed_hosts, extra_hosts);
    service_with_config(router, cfg.with_allowed_hosts(hosts))
}

/// Loopback defaults plus the trimmed, non-blank, de-duplicated extra hosts (IPv6 brackets removed).
fn allowed_hosts(defaults: &[String], extra: &[String]) -> Vec<String> {
    let mut out: Vec<String> = defaults.to_vec();
    for h in extra {
        let h = h.trim();
        let h = h.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(h).to_ascii_lowercase();
        if !h.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&h)) {
            out.push(h);
        }
    }
    out
}

fn service_with_config(router: Arc<dyn ModelRouter>, cfg: StreamableHttpServerConfig) -> axum::Router {
    let service =
        StreamableHttpService::new(move || Ok(PolymindServer { router: router.clone() }), Arc::new(LocalSessionManager::default()), cfg);
    axum::Router::new().fallback_service(service)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pm_types::{Capabilities, Modality, Pricing};

    fn m(provider: &str, id: &str, free: bool, ctx: u32) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            provider: provider.into(),
            display_name: id.into(),
            description: None,
            context_window: Some(ctx),
            max_output: None,
            capabilities: Capabilities::default(),
            input_modalities: vec![Modality::Text],
            output_modalities: vec![Modality::Text],
            pricing: Pricing::Free,
            free,
            tags: vec![],
        }
    }

    #[test]
    fn targets() {
        assert!(matches!(target_for(None).unwrap().0, RouteTarget::Auto { .. }));
        assert!(target_for(Some("free")).unwrap().1);
        let (t, _, id) = target_for(Some("groq/llama-3.3-70b")).unwrap();
        assert!(matches!(t, RouteTarget::Model { .. }));
        assert_eq!(id, "llama-3.3-70b");
        assert!(target_for(Some("nonsense")).is_err());
    }

    #[test]
    fn diverse_picks_distinct_providers() {
        let ms = vec![
            m("groq", "a", true, 8000),
            m("groq", "b", true, 128000),
            m("gemini", "c", true, 1000000),
            m("openai", "d", false, 1000000),
            m("nim", "e", true, 32000),
        ];
        let picked = diverse_free(&ms, 3);
        assert_eq!(picked.len(), 3);
        assert!(!picked.iter().any(|p| p.starts_with("openai")));
        let provs: std::collections::HashSet<_> = picked.iter().map(|p| p.split('/').next().unwrap()).collect();
        assert_eq!(provs.len(), 3);
    }

    #[test]
    fn council_models_are_cleaned_and_capped() {
        let v = json!(["groq/a", " groq/a ", "", 3, "nim/b"]);
        assert_eq!(council_models(Some(&v)), vec!["groq/a", "nim/b"]);
        let many: Vec<String> = (0..50).map(|i| format!("p/m{i}")).collect();
        assert_eq!(council_models(Some(&json!(many))).len(), MAX_COUNCIL_MODELS);
        assert!(council_models(None).is_empty());
        assert!(council_models(Some(&json!("groq/a"))).is_empty());
    }

    /// `bad/*` fails to open, `hang/*` never answers, anything else echoes the model id. Every opened target is logged.
    #[derive(Default)]
    struct FakeRouter {
        asked: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl ModelRouter for FakeRouter {
        async fn chat_stream(
            &self,
            target: &RouteTarget,
            _prefs: &RoutingPrefs,
            _req: ChatRequest,
            _cancel: CancellationToken,
        ) -> Result<(ModelRef, pm_types::ChatStream), ProviderError> {
            let RouteTarget::Model { model, .. } = target else {
                return Err(ProviderError::ModelNotFound { message: "auto".into() });
            };
            self.asked.lock().unwrap().push(model.to_string());
            match model.provider.as_str() {
                "bad" => Err(ProviderError::Network { message: "down".into() }),
                // ignores the cancellation token on purpose
                "hang" => Ok((model.clone(), Box::pin(futures::stream::pending()))),
                _ => {
                    let text = format!("answer from {model}");
                    let events = vec![
                        Ok(StreamEvent::TextDelta { text }),
                        Ok(StreamEvent::Done { stop_reason: pm_types::StopReason::EndTurn }),
                    ];
                    Ok((model.clone(), Box::pin(futures::stream::iter(events))))
                }
            }
        }
        async fn list_models(&self) -> Vec<ModelInfo> {
            vec![]
        }
        async fn get_model(&self, _m: &ModelRef) -> Option<ModelInfo> {
            None
        }
        async fn refresh(&self) -> Result<(), ProviderError> {
            Ok(())
        }
    }

    fn args(v: Value) -> serde_json::Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn text_of(r: &CallToolResult) -> String {
        serde_json::to_value(r).unwrap()["content"][0]["text"].as_str().unwrap_or_default().to_string()
    }

    #[tokio::test]
    async fn a_cancelled_call_returns_at_once_even_if_the_provider_ignores_the_token() {
        let router: Arc<dyn ModelRouter> = Arc::new(FakeRouter::default());
        let cancel = CancellationToken::new();
        let c = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            c.cancel();
        });
        let started = std::time::Instant::now();
        let r = ask(&router, Some("hang/x"), None, "hi", cancel).await;
        assert_eq!(r.unwrap_err(), "cancelled");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn council_reports_failures_and_synthesizes_with_a_member_that_answered() {
        let fake = Arc::new(FakeRouter::default());
        let s = PolymindServer { router: fake.clone() };
        let r = s
            .do_call("council", args(json!({"prompt": "q", "models": ["bad/a", "ok/b"], "synthesize": true})), CancellationToken::new())
            .await;
        let out = text_of(&r);
        assert_ne!(r.is_error, Some(true), "{out}");
        assert!(out.contains("## bad/a\n(failed:"), "{out}");
        assert!(out.contains("## ok/b\nanswer from ok/b"), "{out}");
        assert!(out.contains("## Synthesis (ok/b)"), "{out}");
        assert!(!fake.asked.lock().unwrap().iter().skip(2).any(|m| m == "bad/a"));
        // every member failing is an error result
        let r = s.do_call("council", args(json!({"prompt": "q", "models": ["bad/a"]})), CancellationToken::new()).await;
        assert_eq!(r.is_error, Some(true));
        // a blank prompt is refused before any model is asked
        let before = fake.asked.lock().unwrap().len();
        let r = s.do_call("ask_model", args(json!({"prompt": "   "})), CancellationToken::new()).await;
        assert_eq!(r.is_error, Some(true));
        assert_eq!(fake.asked.lock().unwrap().len(), before);
    }

    #[test]
    fn extra_hosts_extend_the_loopback_list() {
        let d = StreamableHttpServerConfig::default().allowed_hosts;
        assert!(d.iter().any(|h| h == "localhost"));
        let h = allowed_hosts(&d, &[" 192.168.1.5 ".into(), "".into(), "[fe80::1]".into(), "LOCALHOST".into(), "PC.local:4141".into()]);
        assert_eq!(h.len(), d.len() + 3, "{h:?}");
        assert!(h.contains(&"192.168.1.5".to_string()) && h.contains(&"fe80::1".to_string()) && h.contains(&"pc.local:4141".to_string()));
        // nothing extra: the loopback default stays, the check is never switched off
        assert_eq!(allowed_hosts(&d, &[]), d);
        assert!(!allowed_hosts(&d, &["  ".into()]).is_empty());
    }

    #[test]
    fn tools_are_declared() {
        let t = tool_list();
        assert_eq!(t.len(), 3);
        assert!(default_prefs(true).free_only && default_prefs(true).allow_fallbacks);
    }
}
