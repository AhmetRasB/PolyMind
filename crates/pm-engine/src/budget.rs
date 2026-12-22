//! Request size per model window: on a small-window model the fixed part of every request (system prompt and tool
//! specs) is cut so an ordinary chat turn stays small. Large-window models are not affected.

use pm_types::*;

use crate::context::{clip, DiskContext};

/// Window assumed when nothing is known about the model.
pub(crate) const UNKNOWN_WINDOW: u64 = 128_000;

/// Tokens the fixed part of a request (system prompt + tool specs) may use on a model with `window` tokens.
/// 8k window -> 2,500, 32k -> 6,553, 128k and more -> 24,000.
pub(crate) fn base_budget(window: u64) -> u64 {
    (window / 5).clamp(2_500, 24_000)
}

/// Tools that are never dropped to save tokens: without them the agent cannot do ordinary work.
const CORE_TOOLS: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "list_dir",
    "glob",
    "grep",
    "bash",
    "web_search",
    "web_fetch",
    "ask_model",
    "switch_mode",
    "load_skill",
    "recover_output",
];

pub(crate) fn spec_tokens(t: &ToolSpec) -> u64 {
    crate::compact::estimate_tokens_str(&t.description) + crate::compact::estimate_tokens_str(&t.input_schema.to_string()) + 8
}

/// Drops tool specs until `system_tokens` plus the specs fit `budget`. Non-core tools go first, last listed first
/// (MCP and studio tools come after the built-ins, the orchestration tools before them). Core tools always stay.
/// Returns the names that were dropped. The tools stay callable; only their specs are not sent.
pub(crate) fn fit_specs(specs: &mut Vec<ToolSpec>, system_tokens: u64, budget: u64) -> Vec<String> {
    let mut total = system_tokens + specs.iter().map(spec_tokens).sum::<u64>();
    let mut dropped = Vec::new();
    let mut i = specs.len();
    while total > budget && i > 0 {
        i -= 1;
        if CORE_TOOLS.contains(&specs[i].name.as_str()) {
            continue;
        }
        let t = specs.remove(i);
        total = total.saturating_sub(spec_tokens(&t));
        dropped.push(t.name);
    }
    dropped
}

/// Rules files and the memory bank clipped to `max_chars` together (rules first, most specific last, so the cut
/// falls on the global ones first). `None` when nothing had to be cut.
pub(crate) fn fit_disk(disk: &DiskContext, max_chars: usize) -> Option<DiskContext> {
    let size: usize = disk.rules.iter().map(|r| r.content.len()).sum::<usize>() + disk.memory_bank.as_ref().map_or(0, String::len);
    if size <= max_chars {
        return None;
    }
    let mut out = disk.clone();
    let mut left = max_chars;
    // most specific (project) rules are listed last; keep them first
    for r in out.rules.iter_mut().rev() {
        r.content = if left == 0 { String::new() } else { clip(&r.content, left) };
        left = left.saturating_sub(r.content.len());
    }
    out.rules.retain(|r| !r.content.is_empty());
    out.memory_bank = match out.memory_bank.take() {
        Some(_) if left < 200 => None,
        Some(m) => Some(clip(&m, left)),
        None => None,
    };
    Some(out)
}

/// Whether Auto leaves `m` out unless the user allowed its kind or asked for it by tag: signed-in subscription apps,
/// trial providers and experimental models.
fn auto_skips(m: &ModelInfo, tags: &[String]) -> bool {
    [model_label::SUBSCRIPTION, model_label::TRIAL, model_label::EXPERIMENTAL]
        .iter()
        .any(|l| m.tags.iter().any(|t| t == l) && !tags.iter().any(|t| t == l))
}

/// The window a request must fit for `target`: the model's own window, or for Auto (when the router cannot say which
/// model it tries first) the largest window among the tool-capable chat models the tags allow, leaving out the ones
/// Auto skips (if even the largest is small, every candidate is small).
pub(crate) fn target_window(target: &RouteTarget, info: Option<&ModelInfo>, models: &[ModelInfo]) -> u64 {
    match target {
        RouteTarget::Model { .. } => info.and_then(|i| i.context_window).map(u64::from).unwrap_or(UNKNOWN_WINDOW),
        RouteTarget::Auto { tags } => models
            .iter()
            .filter(|m| !auto_skips(m, tags))
            .filter(|m| m.capabilities.tools && tags.iter().all(|t| if t == "free" { m.free } else { m.tags.iter().any(|x| x == t) }))
            .filter_map(|m| m.context_window.map(u64::from))
            .max()
            .unwrap_or(UNKNOWN_WINDOW),
        RouteTarget::Preset { .. } => UNKNOWN_WINDOW,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(name: &str, desc_len: usize) -> ToolSpec {
        ToolSpec { name: name.into(), description: "x".repeat(desc_len), input_schema: json!({"type": "object"}) }
    }

    fn model(id: &str, window: u32, tags: &[&str]) -> ModelInfo {
        ModelInfo {
            id: id.into(), provider: "p".into(), display_name: id.into(), description: None, context_window: Some(window), max_output: None,
            capabilities: Capabilities { tools: true, vision: false, reasoning: false, streaming: true, json_mode: false },
            input_modalities: vec![Modality::Text], output_modalities: vec![Modality::Text], pricing: Pricing::Free, free: true,
            tags: tags.iter().map(|t| t.to_string()).collect(),
        }
    }

    /// S1-58: without a known first candidate Auto assumes the largest window of the models it may pick, not of the
    /// subscription, trial or experimental ones it skips unless asked for by tag.
    #[test]
    fn auto_window_leaves_out_the_models_auto_skips() {
        let models = vec![
            model("small", 8_000, &[]),
            model("cli", 1_000_000, &[model_label::SUBSCRIPTION]),
            model("trial", 500_000, &[model_label::TRIAL]),
            model("exp", 400_000, &[model_label::EXPERIMENTAL]),
        ];
        assert_eq!(target_window(&RouteTarget::Auto { tags: vec![] }, None, &models), 8_000);
        assert_eq!(target_window(&RouteTarget::Auto { tags: vec![model_label::TRIAL.into()] }, None, &models), 500_000);
    }

    #[test]
    fn budget_grows_with_the_window() {
        assert_eq!(base_budget(8_192), 2_500);
        assert!(base_budget(32_768) < 8_000);
        assert_eq!(base_budget(1_000_000), 24_000);
    }

    #[test]
    fn non_core_tools_go_first_and_core_tools_stay() {
        let mut specs = vec![spec("spawn_agent", 2_000), spec("read_file", 2_000), spec("bash", 2_000), spec("mcp__big", 8_000), spec("open_url", 400)];
        let dropped = fit_specs(&mut specs, 100, 1_500);
        assert_eq!(dropped, vec!["open_url", "mcp__big", "spawn_agent"]);
        let names: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["read_file", "bash"]);
        // fits already: nothing dropped
        let mut specs = vec![spec("open_url", 40)];
        assert!(fit_specs(&mut specs, 10, 1_000).is_empty());
    }

    #[test]
    fn rules_are_clipped_keeping_the_project_ones() {
        let disk = DiskContext {
            rules: vec![
                crate::context::RuleFile { label: "global".into(), content: "g".repeat(5_000) },
                crate::context::RuleFile { label: "project".into(), content: "p".repeat(3_000) },
            ],
            memory_bank: Some("m".repeat(5_000)),
            ..Default::default()
        };
        assert!(fit_disk(&disk, 20_000).is_none());
        let cut = fit_disk(&disk, 4_000).unwrap();
        assert_eq!(cut.rules.last().unwrap().label, "project");
        assert_eq!(cut.rules.last().unwrap().content.len(), 3_000);
        let total: usize = cut.rules.iter().map(|r| r.content.len()).sum::<usize>() + cut.memory_bank.as_ref().map_or(0, String::len);
        assert!(total < 4_100, "{total}");
        assert!(cut.memory_bank.is_none(), "no room left for the memory bank");
    }
}
