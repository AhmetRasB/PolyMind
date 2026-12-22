//! Model listing helpers shared by providers.

use pm_types::{Capabilities, ModelInfo, Pricing, ProviderConfig};

/// Merge a live listing with the catalog's `default_models`.
/// Catalog values win for capabilities / tags / metadata the listing lacks;
/// catalog models absent from the listing are appended.
pub fn merge_with_defaults(mut listed: Vec<ModelInfo>, cfg: &ProviderConfig) -> Vec<ModelInfo> {
    for m in listed.iter_mut() {
        if let Some(d) = cfg.default_models.iter().find(|d| d.id == m.id) {
            m.capabilities = d.capabilities.clone();
            if m.display_name.is_empty() || m.display_name == m.id {
                m.display_name = d.display_name.clone();
            }
            if m.description.is_none() {
                m.description = d.description.clone();
            }
            if m.context_window.is_none() {
                m.context_window = d.context_window;
            }
            if m.max_output.is_none() {
                m.max_output = d.max_output;
            }
            if matches!(m.pricing, Pricing::Unknown) {
                m.pricing = d.pricing.clone();
            }
            if d.input_modalities.len() > m.input_modalities.len() {
                m.input_modalities = d.input_modalities.clone();
            }
            if d.output_modalities.len() > m.output_modalities.len() {
                m.output_modalities = d.output_modalities.clone();
            }
            m.free = m.free || d.free;
            for t in &d.tags {
                if !m.tags.contains(t) {
                    m.tags.push(t.clone());
                }
            }
        }
    }
    for d in &cfg.default_models {
        if !listed.iter().any(|m| m.id == d.id) {
            let mut d = d.clone();
            d.provider = cfg.id.clone();
            listed.push(d);
        }
    }
    listed
}

/// Catalog models (provider id forced to this provider).
pub fn defaults_only(cfg: &ProviderConfig) -> Vec<ModelInfo> {
    cfg.default_models
        .iter()
        .cloned()
        .map(|mut m| {
            m.provider = cfg.id.clone();
            m
        })
        .collect()
}

pub fn base_info(provider: &str, id: &str) -> ModelInfo {
    ModelInfo {
        id: id.to_string(),
        provider: provider.to_string(),
        display_name: id.to_string(),
        description: None,
        context_window: None,
        max_output: None,
        capabilities: Capabilities { tools: true, vision: false, reasoning: false, streaming: true, json_mode: true },
        input_modalities: vec![pm_types::Modality::Text],
        output_modalities: vec![pm_types::Modality::Text],
        pricing: Pricing::Unknown,
        free: false,
        tags: vec![],
    }
}

pub fn looks_like_reasoning(id: &str) -> bool {
    let l = id.to_ascii_lowercase();
    ["r1", "o1", "o3", "o4", "reasoner", "reasoning", "thinking", "qwq", "gpt-oss", "magistral", "deepseek-v3.1", "-think"].iter().any(|k| l.contains(k))
}

pub fn looks_non_chat(id: &str) -> bool {
    let l = id.to_ascii_lowercase();
    [
        "embed", "bge-", "bge_", "-e5-", "gte-", "whisper", "tts", "moderation", "rerank", "dall-e", "stable-diffusion", "guard",
        "transcribe", "speech", "image-gen", "imagen",
    ]
        .iter()
        .any(|k| l.contains(k))
}

pub fn push_tag(tags: &mut Vec<String>, t: &str) {
    if !tags.iter().any(|x| x == t) {
        tags.push(t.to_string());
    }
}

/// Add derived tags from capabilities.
pub fn derive_tags(m: &mut ModelInfo) {
    if m.free {
        push_tag(&mut m.tags, "free");
    }
    if m.capabilities.reasoning {
        push_tag(&mut m.tags, "reasoning");
    }
    if m.capabilities.vision {
        push_tag(&mut m.tags, "vision");
    }
    if m.context_window.map(|c| c >= 200_000).unwrap_or(false) {
        push_tag(&mut m.tags, "large-context");
    }
    let l = m.id.to_ascii_lowercase();
    if l.contains("coder") || l.contains("code") || l.contains("devstral") {
        push_tag(&mut m.tags, "coding");
    }
}
