//! Contract tests: the JSON shapes the UI mirrors and the small pieces of logic in this crate.

use std::sync::Arc;

use serde_json::json;

use crate::*;

#[test]
fn model_ref_splits_on_first_slash_and_round_trips() {
    let m: ModelRef = "openrouter/deepseek/deepseek-r1:free".parse().unwrap();
    assert_eq!(m.provider, "openrouter");
    assert_eq!(m.model, "deepseek/deepseek-r1:free");
    assert_eq!(serde_json::to_value(&m).unwrap(), json!("openrouter/deepseek/deepseek-r1:free"));
    let back: ModelRef = serde_json::from_value(json!("openrouter/deepseek/deepseek-r1:free")).unwrap();
    assert_eq!(back, m);
}

#[test]
fn model_ref_rejects_malformed() {
    for bad in ["", "groq", "/x", "groq/", "/"] {
        assert!(bad.parse::<ModelRef>().is_err(), "{bad:?} should be rejected");
        assert!(serde_json::from_value::<ModelRef>(json!(bad)).is_err());
    }
}

#[test]
fn usage_add_saturates_instead_of_overflowing() {
    let mut u = Usage { input_tokens: u64::MAX - 1, output_tokens: 5, cached_input_tokens: 0, reasoning_tokens: 1 };
    u.add(&Usage { input_tokens: 10, output_tokens: 7, cached_input_tokens: u64::MAX, reasoning_tokens: 2 });
    assert_eq!(u.input_tokens, u64::MAX);
    assert_eq!(u.output_tokens, 12);
    assert_eq!(u.cached_input_tokens, u64::MAX);
    assert_eq!(u.reasoning_tokens, 3);
}

#[test]
fn auto_approve_partial_json_uses_conservative_defaults() {
    let a: AutoApprove = serde_json::from_value(json!({ "editProject": true })).unwrap();
    assert!(a.edit_project);
    assert!(a.read_project);
    assert!(!a.execute_all && !a.yolo && !a.network && !a.mcp);
    let empty: AutoApprove = serde_json::from_value(json!({})).unwrap();
    assert_eq!(empty, AutoApprove::default());
}

#[test]
fn auto_approve_allows_matrix() {
    let d = AutoApprove::default();
    assert!(d.allows(RiskLevel::ReadOnly));
    assert!(!d.allows(RiskLevel::ReadExternal));
    assert!(!d.allows(RiskLevel::Write));
    assert!(!d.allows(RiskLevel::Dangerous));

    // "all" toggles only widen when the narrower one is on too.
    let a = AutoApprove { read_project: false, read_all: true, execute_all: true, edit_all: true, ..d.clone() };
    assert!(!a.allows(RiskLevel::ReadExternal));
    assert!(!a.allows(RiskLevel::Execute));
    assert!(!a.allows(RiskLevel::WriteExternal));

    let b = AutoApprove { execute_safe: true, execute_all: true, edit_project: true, edit_all: true, ..d.clone() };
    assert!(b.allows(RiskLevel::Execute));
    assert!(b.allows(RiskLevel::WriteExternal));
    assert!(!b.allows(RiskLevel::Dangerous));

    let y = AutoApprove { yolo: true, ..d };
    assert!(y.allows(RiskLevel::Dangerous));
}

#[test]
fn provider_error_wire_shape_and_classification() {
    let e = ProviderError::RateLimited { retry_after_ms: Some(1500), message: "slow".into() };
    assert_eq!(serde_json::to_value(&e).unwrap(), json!({ "type": "rate_limited", "retryAfterMs": 1500, "message": "slow" }));
    assert!(e.should_fallback() && e.is_retryable());
    assert!(!ProviderError::Cancelled.should_fallback());
    assert!(!ProviderError::bad_request("x").is_retryable());
    assert!(!ProviderError::ContextTooLong { message: "x".into() }.should_fallback());
    assert_eq!(serde_json::to_value(ProviderError::Cancelled).unwrap(), json!({ "type": "cancelled" }));
}

#[test]
fn pm_error_serializes_as_message() {
    let e = PmError::NotFound("session abc".into());
    assert_eq!(serde_json::to_value(&e).unwrap(), json!("not found: session abc"));
}

#[test]
fn content_part_and_message_wire_shape() {
    let mut m = Message::new(
        Role::Assistant,
        vec![
            ContentPart::text("a"),
            ContentPart::ToolCall { id: "c1".into(), name: "bash".into(), arguments: json!({ "cmd": "ls" }) },
            ContentPart::text("b"),
        ],
    );
    m.id = "m1".into();
    m.created_at = 7;
    assert_eq!(m.text(), "ab");
    assert_eq!(m.tool_calls(), vec![("c1", "bash", &json!({ "cmd": "ls" }))]);
    let v = serde_json::to_value(&m).unwrap();
    assert_eq!(v["role"], "assistant");
    assert_eq!(v["createdAt"], 7);
    assert_eq!(v["parts"][1]["type"], "tool_call");
    assert!(v.get("model").is_none());
    // Tool results written before `name` existed still load.
    let p: ContentPart =
        serde_json::from_value(json!({ "type": "tool_result", "callId": "c1", "content": "ok", "isError": false })).unwrap();
    assert_eq!(p, ContentPart::ToolResult { call_id: "c1".into(), name: String::new(), content: "ok".into(), is_error: false });
}

#[test]
fn route_target_and_routing_prefs_defaults() {
    let t: RouteTarget = serde_json::from_value(json!({ "type": "model", "model": "groq/llama" })).unwrap();
    assert_eq!(t, RouteTarget::Model { model: ModelRef::new("groq", "llama"), fallbacks: vec![] });
    let p: RoutingPrefs = serde_json::from_value(json!({})).unwrap();
    assert_eq!(p, RoutingPrefs::default());
    assert!(p.allow_fallbacks && p.require_capabilities);
    assert_eq!(serde_json::to_value(RouteSort::FreeFirst).unwrap(), json!("free_first"));
}

#[test]
fn model_info_defaults_text_modalities() {
    let m: ModelInfo =
        serde_json::from_value(json!({ "id": "llama", "provider": "groq", "displayName": "Llama" })).unwrap();
    assert_eq!(m.input_modalities, vec![Modality::Text]);
    assert_eq!(m.output_modalities, vec![Modality::Text]);
    assert_eq!(m.pricing, Pricing::Unknown);
    assert_eq!(m.model_ref().to_string(), "groq/llama");
}

#[test]
fn automation_hides_absent_webhook_secret_and_defaults() {
    let a: Automation = serde_json::from_value(json!({
        "id": "a1", "name": "n", "enabled": true,
        "schedule": { "type": "every", "minutes": 5 },
        "prompt": "p", "delivery": { "type": "none" }
    }))
    .unwrap();
    assert!(a.allow_silent);
    assert!(a.permissions.is_none());
    let v = serde_json::to_value(&a).unwrap();
    assert!(v.get("webhookSecret").is_none());
    assert_eq!(v["schedule"], json!({ "type": "every", "minutes": 5 }));
}

struct Named(&'static str, &'static str);

#[async_trait]
impl Tool for Named {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: self.0.into(), description: self.1.into(), input_schema: json!({}) }
    }
    fn risk(&self, _: &serde_json::Value, _: &std::path::Path) -> RiskLevel {
        RiskLevel::ReadOnly
    }
    async fn call(&self, _: serde_json::Value, _: &ToolContext) -> ToolOutput {
        ToolOutput::ok(self.1)
    }
}

#[test]
fn composite_tools_first_registry_wins() {
    let a: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![Arc::new(Named("read", "builtin"))]));
    let b: Arc<dyn ToolRegistry> =
        Arc::new(StaticTools(vec![Arc::new(Named("read", "shadow")), Arc::new(Named("mcp__x__y", "mcp"))]));
    let c = CompositeTools(vec![a, b]);
    let names: Vec<String> = c.specs().into_iter().map(|s| s.name).collect();
    assert_eq!(names, vec!["read", "mcp__x__y"]);
    assert_eq!(c.get("read").unwrap().spec().description, "builtin");
    assert!(c.get("missing").is_none());
}

#[tokio::test]
async fn usage_scope_outer_context_wins() {
    use crate::usage_ctx::{current, scope, UsageCtx};
    assert!(current().is_none());
    let outer = UsageCtx { session_id: Some("s1".into()), source: "agent".into() };
    let seen = scope(outer.clone(), async {
        scope(UsageCtx { session_id: None, source: "chat".into() }, async { current() }).await
    })
    .await;
    assert_eq!(seen, Some(outer));
    assert!(current().is_none());
}

#[test]
fn ids_are_unique_and_simple() {
    let a = new_id();
    assert_eq!(a.len(), 32);
    assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, new_id());
    assert!(now_ms() > 1_600_000_000_000);
}
