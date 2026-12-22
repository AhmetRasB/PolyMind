//! `polymind doctor providers`: which models of the enabled providers really answer.
//!
//! Without `--send` it only lists what it would check (no request leaves the machine). With `--send` it sends one tiny
//! prompt per model, one at a time with a pause between requests, and prints a table: status, error kind and latency.
//! Error texts are redacted (`pm_types::scrub_account_ids`: account ids, e-mails, key fragments, billing links) and
//! keys are never printed.

use std::time::{Duration, Instant};

use futures::StreamExt;
use pm_types::*;

/// The prompt sent to each model: as small as possible.
pub const PROMPT: &str = "Reply with the single word OK.";

pub struct DoctorOpts {
    /// Really send the prompts (opt-in). Without it the table lists the planned checks only.
    pub send: bool,
    /// Only these providers (ids, any case). Empty = every enabled provider.
    pub providers: Vec<String>,
    /// Only models labelled free.
    pub free_only: bool,
    /// Pause before each request (keeps the run under per-minute limits).
    pub delay: Duration,
    /// At most this many models.
    pub limit: usize,
    /// Time limit for one model's answer.
    pub timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Planned,
    Ok,
    Failed,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Status::Planned => "planned",
            Status::Ok => "ok",
            Status::Failed => "FAIL",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Row {
    pub model: ModelRef,
    pub free: bool,
    pub status: Status,
    /// `ok`, or the error kind (`auth`, `rate_limited`, `quota_exhausted`, `model_not_found`, ...).
    pub kind: String,
    pub latency_ms: Option<u64>,
    /// Redacted, one line.
    pub note: String,
}

/// The models to check: enabled providers' models, filtered, one row per model, sorted.
pub fn pick_models(mut models: Vec<ModelInfo>, opts: &DoctorOpts) -> Vec<ModelInfo> {
    models.retain(|m| {
        (opts.providers.is_empty() || opts.providers.iter().any(|p| p.trim().eq_ignore_ascii_case(&m.provider))) && (!opts.free_only || m.free)
    });
    models.sort_by(|a, b| (&a.provider, &a.id).cmp(&(&b.provider, &b.id)));
    models.dedup_by(|a, b| a.provider == b.provider && a.id == b.id);
    models.truncate(opts.limit);
    models
}

fn flat(s: &str, n: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > n {
        format!("{}...", flat.chars().take(n).collect::<String>())
    } else {
        flat
    }
}

fn error_kind(e: &ProviderError) -> String {
    serde_json::to_value(e).ok().and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string)).unwrap_or_else(|| "error".into())
}

/// One request: the model's first answer text, or its error.
async fn probe(router: &dyn ModelRouter, m: &ModelInfo, timeout: Duration, cancel: &CancellationToken) -> Result<String, ProviderError> {
    let target = RouteTarget::Model { model: m.model_ref(), fallbacks: vec![] };
    // exactly this model: no fallback may hide its answer
    let prefs = RoutingPrefs { allow_fallbacks: false, require_capabilities: false, ..Default::default() };
    let req = ChatRequest {
        model: m.id.clone(),
        messages: vec![Message {
            id: new_id(),
            role: Role::User,
            parts: vec![ContentPart::text(PROMPT)],
            model: None,
            agent: None,
            created_at: now_ms(),
        }],
        max_tokens: Some(16),
        ..Default::default()
    };
    let run = async {
        let (_, mut s) = router.chat_stream(&target, &prefs, req, cancel.clone()).await?;
        let mut text = String::new();
        while let Some(ev) = s.next().await {
            match ev? {
                StreamEvent::TextDelta { text: t } => text.push_str(&t),
                StreamEvent::Done { .. } => break,
                _ => {}
            }
        }
        Ok(text)
    };
    match tokio::time::timeout(timeout, run).await {
        Ok(r) => r,
        Err(_) => Err(ProviderError::network(format!("no answer within {} s", timeout.as_secs()))),
    }
}

/// Checks each model in turn (see the module docs). `on_row` sees every row as soon as it is known.
pub async fn check(router: &dyn ModelRouter, models: &[ModelInfo], opts: &DoctorOpts, cancel: &CancellationToken, mut on_row: impl FnMut(&Row)) -> Vec<Row> {
    let mut rows = Vec::with_capacity(models.len());
    for (i, m) in models.iter().enumerate() {
        if cancel.is_cancelled() {
            break;
        }
        let row = if !opts.send {
            Row { model: m.model_ref(), free: m.free, status: Status::Planned, kind: "-".into(), latency_ms: None, note: String::new() }
        } else {
            if i > 0 && !opts.delay.is_zero() {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(opts.delay) => {}
                }
            }
            let t0 = Instant::now();
            let res = probe(router, m, opts.timeout, cancel).await;
            let ms = t0.elapsed().as_millis() as u64;
            match res {
                Ok(text) => Row { model: m.model_ref(), free: m.free, status: Status::Ok, kind: "ok".into(), latency_ms: Some(ms), note: flat(&scrub_account_ids(&text), 24) },
                Err(e) => Row {
                    model: m.model_ref(),
                    free: m.free,
                    status: Status::Failed,
                    kind: error_kind(&e),
                    latency_ms: Some(ms),
                    note: flat(&scrub_account_ids(&e.to_string()), 90),
                },
            }
        };
        on_row(&row);
        rows.push(row);
    }
    rows
}

pub fn header() -> String {
    format!("{:<52} {:<5} {:<8} {:<18} {:>8}  {}", "MODEL", "FREE", "STATUS", "KIND", "LATENCY", "NOTE")
}

pub fn render_row(r: &Row) -> String {
    format!(
        "{:<52} {:<5} {:<8} {:<18} {:>8}  {}",
        flat(&r.model.to_string(), 52),
        if r.free { "yes" } else { "no" },
        r.status.label(),
        r.kind,
        r.latency_ms.map(|ms| format!("{ms} ms")).unwrap_or_else(|| "-".into()),
        // redacted again on the way out: a note never carries an id or a key fragment
        scrub_account_ids(&r.note)
    )
}

/// Models labelled free that answered "not allowed" or "needs payment": what the S1 exit check forbids.
pub fn free_but_refused(rows: &[Row]) -> Vec<&Row> {
    rows.iter()
        .filter(|r| r.free && r.status == Status::Failed && (r.kind == "auth" || (r.kind == "quota_exhausted" && r.note.contains("402"))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Model, routing prefs and max_tokens of one request.
    type Call = (String, RoutingPrefs, Option<u32>);

    /// A router that answers from a script and records each request (no network).
    struct FakeRouter {
        models: Vec<ModelInfo>,
        calls: Arc<Mutex<Vec<Call>>>,
    }

    fn model(provider: &str, id: &str, free: bool) -> ModelInfo {
        serde_json::from_value(serde_json::json!({
            "id": id, "provider": provider, "displayName": id, "free": free,
            "pricing": if free { serde_json::json!({ "type": "free" }) } else { serde_json::json!({ "type": "unknown" }) },
            "capabilities": { "tools": true, "vision": false, "reasoning": false, "streaming": true, "jsonMode": false },
        }))
        .unwrap()
    }

    #[async_trait]
    impl ModelRouter for FakeRouter {
        async fn chat_stream(&self, target: &RouteTarget, prefs: &RoutingPrefs, req: ChatRequest, _c: CancellationToken) -> Result<(ModelRef, ChatStream), ProviderError> {
            let RouteTarget::Model { model, .. } = target else { panic!("doctor must name the model") };
            self.calls.lock().unwrap().push((model.to_string(), prefs.clone(), req.max_tokens));
            match model.model.as_str() {
                "paid-only" => Err(ProviderError::QuotaExhausted {
                    message: "HTTP 402: payment required for org_01abcdefghij1234 (key sk-proj-abcd1234efgh) see https://example.com/settings/billing".into(),
                }),
                "bad-key" => Err(ProviderError::Auth { message: "HTTP 401: Invalid API Key gsk_ABCdef123456789".into() }),
                "slow" => {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    unreachable!("the doctor gives up first")
                }
                _ => Ok((
                    model.clone(),
                    Box::pin(futures::stream::iter(vec![
                        Ok(StreamEvent::TextDelta { text: "OK".into() }),
                        Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn }),
                    ])),
                )),
            }
        }
        async fn list_models(&self) -> Vec<ModelInfo> {
            self.models.clone()
        }
        async fn get_model(&self, m: &ModelRef) -> Option<ModelInfo> {
            self.models.iter().find(|x| x.model_ref() == *m).cloned()
        }
        async fn refresh(&self) -> Result<(), ProviderError> {
            Ok(())
        }
    }

    fn opts(send: bool) -> DoctorOpts {
        DoctorOpts { send, providers: vec![], free_only: false, delay: Duration::from_millis(1), limit: 100, timeout: Duration::from_millis(300) }
    }

    fn fake() -> FakeRouter {
        FakeRouter {
            models: vec![
                model("groq", "good", true),
                model("groq", "bad-key", true),
                model("sambanova", "paid-only", true),
                model("openai", "slow", false),
                model("groq", "good", true),
            ],
            calls: Arc::default(),
        }
    }

    #[tokio::test]
    async fn without_send_nothing_is_sent() {
        let r = fake();
        let models = pick_models(r.list_models().await, &opts(false));
        assert_eq!(models.len(), 4, "duplicates are checked once");
        let rows = check(&r, &models, &opts(false), &CancellationToken::new(), |_| {}).await;
        assert!(rows.iter().all(|x| x.status == Status::Planned));
        assert!(r.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_send_run_prints_a_redacted_table_with_status_kind_and_latency() {
        let r = fake();
        let o = DoctorOpts { send: true, ..opts(true) };
        let models = pick_models(r.list_models().await, &o);
        let mut seen = 0;
        let rows = check(&r, &models, &o, &CancellationToken::new(), |_| seen += 1).await;
        assert_eq!(seen, 4);
        let calls = r.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 4, "one request per model");
        assert!(calls.iter().all(|(_, p, max)| !p.allow_fallbacks && *max == Some(16)), "{calls:?}");
        let by = |id: &str| rows.iter().find(|x| x.model.model == id).unwrap();
        assert_eq!((by("good").status, by("good").kind.as_str()), (Status::Ok, "ok"));
        assert_eq!(by("bad-key").kind, "auth");
        assert_eq!(by("paid-only").kind, "quota_exhausted");
        assert_eq!((by("slow").status, by("slow").kind.as_str()), (Status::Failed, "network"));
        assert!(rows.iter().all(|x| x.latency_ms.is_some()));
        let table: String = std::iter::once(header()).chain(rows.iter().map(render_row)).collect::<Vec<_>>().join("\n");
        for secret in ["org_01abcdefghij1234", "sk-proj-abcd1234efgh", "gsk_ABCdef123456789", "settings/billing"] {
            assert!(!table.contains(secret), "{secret} leaked:\n{table}");
        }
        assert!(table.contains("STATUS") && table.contains("LATENCY") && table.contains("quota_exhausted"), "{table}");
        let refused: Vec<String> = free_but_refused(&rows).iter().map(|x| x.model.to_string()).collect();
        assert_eq!(refused, vec!["groq/bad-key".to_string(), "sambanova/paid-only".to_string()]);
    }

    #[tokio::test]
    async fn filters_by_provider_free_and_limit() {
        let r = fake();
        let o = DoctorOpts { providers: vec!["GROQ".into()], ..opts(false) };
        assert!(pick_models(r.list_models().await, &o).iter().all(|m| m.provider == "groq"));
        let o = DoctorOpts { free_only: true, ..opts(false) };
        assert!(pick_models(r.list_models().await, &o).iter().all(|m| m.free));
        let o = DoctorOpts { limit: 1, ..opts(false) };
        assert_eq!(pick_models(r.list_models().await, &o).len(), 1);
    }
}
