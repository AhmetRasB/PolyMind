//! Model id strings (OpenAI / OpenRouter style) -> RouteTarget + RoutingPrefs.

use pm_types::{ModelRef, RouteSort, RouteTarget, RoutingPrefs};
use serde_json::Value;

pub const VIRTUAL_IDS: [&str; 2] = ["polymind/auto", "polymind/free"];

/// Parse one id. Returns `None` for ids that carry no concrete provider/model
/// (callers then fall back to Auto).
pub fn parse_single(id: &str) -> Option<RouteTarget> {
    let id = id.trim();
    match id {
        "polymind/auto" | "auto" => return Some(RouteTarget::Auto { tags: vec![] }),
        "polymind/free" | "free" => return Some(RouteTarget::Auto { tags: vec!["free".into()] }),
        _ => {}
    }
    if let Some(slug) = id.strip_prefix("@preset/") {
        return (!slug.is_empty()).then(|| RouteTarget::Preset { slug: slug.to_string() });
    }
    id.parse::<ModelRef>().ok().map(|m| RouteTarget::Model { model: m, fallbacks: vec![] })
}

/// Build a target from the primary `model` plus optional `models` fallbacks.
/// Bare ids (e.g. "claude-sonnet-4", "gpt-4o") resolve to the router default (Auto).
pub fn target_from(model: &str, models: &[String]) -> RouteTarget {
    let mut list: Vec<String> = Vec::new();
    if !model.trim().is_empty() {
        list.push(model.trim().to_string());
    }
    for m in models {
        if !list.contains(m) {
            list.push(m.clone());
        }
    }
    let mut it = list.iter();
    let primary = it.next().and_then(|m| parse_single(m)).unwrap_or(RouteTarget::Auto { tags: vec![] });
    match primary {
        RouteTarget::Model { model, .. } => {
            let fallbacks: Vec<ModelRef> = it
                .filter_map(|m| match parse_single(m) {
                    Some(RouteTarget::Model { model, .. }) => Some(model),
                    _ => None,
                })
                .collect();
            RouteTarget::Model { model, fallbacks }
        }
        other => other,
    }
}

fn str_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// OpenRouter `provider` object -> RoutingPrefs.
pub fn prefs_from(provider: Option<&Value>, target: &RouteTarget) -> RoutingPrefs {
    let mut p = RoutingPrefs::default();
    if let RouteTarget::Auto { tags } = target {
        if tags.iter().any(|t| t == "free") {
            p.free_only = true;
        }
    }
    let Some(obj) = provider.and_then(|v| v.as_object()) else { return p };
    if let Some(s) = obj.get("sort").and_then(|v| v.as_str()) {
        p.sort = match s {
            "price" => RouteSort::Price,
            "throughput" => RouteSort::Throughput,
            "latency" => RouteSort::Latency,
            "quality" => RouteSort::Quality,
            _ => RouteSort::FreeFirst,
        };
    }
    p.order = str_list(obj.get("order"));
    p.only = str_list(obj.get("only"));
    p.ignore = str_list(obj.get("ignore"));
    if let Some(b) = obj.get("allow_fallbacks").and_then(|v| v.as_bool()) {
        p.allow_fallbacks = b;
    }
    if let Some(mp) = obj.get("max_price").and_then(|v| v.as_object()) {
        p.max_price_input = mp.get("prompt").and_then(num);
        p.max_price_output = mp.get("completion").and_then(num);
    }
    p
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_virtual_ids() {
        assert_eq!(parse_single("polymind/auto"), Some(RouteTarget::Auto { tags: vec![] }));
        assert_eq!(parse_single("polymind/free"), Some(RouteTarget::Auto { tags: vec!["free".into()] }));
        assert_eq!(parse_single("@preset/coding"), Some(RouteTarget::Preset { slug: "coding".into() }));
        assert_eq!(parse_single("@preset/"), None);
    }

    #[test]
    fn parses_model_ids() {
        assert_eq!(
            parse_single("openrouter/deepseek/deepseek-r1:free"),
            Some(RouteTarget::Model { model: ModelRef::new("openrouter", "deepseek/deepseek-r1:free"), fallbacks: vec![] })
        );
        assert_eq!(parse_single("claude-sonnet-4"), None);
    }

    #[test]
    fn bare_ids_go_auto_and_fallbacks_collected() {
        assert_eq!(target_from("claude-sonnet-4-5", &[]), RouteTarget::Auto { tags: vec![] });
        let t = target_from("groq/a", &["groq/a".into(), "nim/b".into(), "junk".into()]);
        assert_eq!(
            t,
            RouteTarget::Model { model: ModelRef::new("groq", "a"), fallbacks: vec![ModelRef::new("nim", "b")] }
        );
        // models-only request
        let t = target_from("", &["nim/b".into(), "groq/c".into()]);
        assert_eq!(
            t,
            RouteTarget::Model { model: ModelRef::new("nim", "b"), fallbacks: vec![ModelRef::new("groq", "c")] }
        );
    }

    #[test]
    fn provider_prefs() {
        let t = RouteTarget::Auto { tags: vec!["free".into()] };
        let p = prefs_from(
            Some(&json!({"sort":"latency","order":["groq"],"only":["groq","nim"],"ignore":["x"],"allow_fallbacks":false,"max_price":{"prompt":"1.5","completion":3}})),
            &t,
        );
        assert_eq!(p.sort, RouteSort::Latency);
        assert_eq!(p.order, vec!["groq"]);
        assert_eq!(p.only.len(), 2);
        assert!(!p.allow_fallbacks);
        assert!(p.free_only);
        assert_eq!(p.max_price_input, Some(1.5));
        assert_eq!(p.max_price_output, Some(3.0));
    }
}
