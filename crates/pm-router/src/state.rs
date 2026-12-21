//! In-memory router state (guarded by one `RwLock`) and its pure helpers.

use std::collections::{HashMap, HashSet};

use pm_types::*;

pub(crate) const KEYS_PREFIX: &str = "router/keys/";
pub(crate) const KV_CUSTOM: &str = "router/providers/custom";
pub(crate) const KV_ENABLED: &str = "router/providers/enabled";
pub(crate) const KV_MODELS: &str = "router/models";
pub(crate) const KV_STATS: &str = "router/stats";
pub(crate) const KV_COOLDOWNS: &str = "router/cooldowns";
pub(crate) const PRESET_PREFIX: &str = "router/presets/";

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct PersistedCooldowns {
    #[serde(default)]
    pub models: HashMap<String, i64>,
    #[serde(default)]
    pub providers: HashMap<String, i64>,
}

#[derive(Default)]
pub(crate) struct State {
    pub builtin: Vec<ProviderConfig>,
    pub custom: Vec<ProviderConfig>,
    pub enabled: HashMap<String, bool>,
    pub keys: HashMap<String, Vec<KeyInfo>>,
    /// Cached model lists per provider.
    pub models: HashMap<String, Vec<ModelInfo>>,
    pub health: HashMap<String, (ProviderHealth, Option<String>)>,
    pub local_running: HashSet<String>,
    /// Provider-level cooldown (keyless providers: local / CLI).
    pub provider_cooldown: HashMap<String, i64>,
    /// Cooldown per `provider/model` for keyless providers that rate limit per model (OVH anonymous).
    pub model_cooldown: HashMap<String, i64>,
    /// provider -> (day number, requests, tokens)
    pub usage_today: HashMap<String, (i64, u64, u64)>,
}

pub(crate) fn day_number(ms: i64) -> i64 {
    ms.div_euclid(86_400_000)
}

pub(crate) fn env_key(cfg: &ProviderConfig) -> Option<String> {
    let name = cfg.api_key_env.as_deref()?;
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => Some(v.trim().to_string()),
        _ => None,
    }
}

pub(crate) fn cli_installed(cfg: &ProviderConfig) -> bool {
    match cfg.cli_command.as_deref() {
        Some(c) => which::which(c).is_ok(),
        None => false,
    }
}

pub(crate) fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() < 12 {
        return "••••".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

impl State {
    pub fn config(&self, id: &str) -> Option<ProviderConfig> {
        self.custom
            .iter()
            .find(|c| c.id == id)
            .or_else(|| self.builtin.iter().find(|c| c.id == id))
            .cloned()
    }

    /// Builtins (minus ones overridden by a custom config with the same id) then customs.
    pub fn all_configs(&self) -> Vec<ProviderConfig> {
        let mut out: Vec<ProviderConfig> = self
            .builtin
            .iter()
            .filter(|b| !self.custom.iter().any(|c| c.id == b.id))
            .cloned()
            .collect();
        out.extend(self.custom.iter().cloned());
        out
    }

    pub fn has_key(&self, cfg: &ProviderConfig) -> bool {
        match self.keys.get(&cfg.id) {
            Some(k) if !k.is_empty() => k.iter().any(|k| k.enabled),
            _ => env_key(cfg).is_some(),
        }
    }

    pub fn default_enabled(&self, cfg: &ProviderConfig) -> bool {
        match cfg.auth {
            AuthMethod::ApiKey => self.has_key(cfg),
            AuthMethod::None => {
                if cfg.tier == ProviderTier::Local {
                    self.local_running.contains(&cfg.id)
                } else {
                    // keyless hosted providers (Pollinations) work out of the box
                    true
                }
            }
            AuthMethod::CliLogin => cli_installed(cfg),
        }
    }

    pub fn is_enabled(&self, cfg: &ProviderConfig) -> bool {
        self.enabled.get(&cfg.id).copied().unwrap_or_else(|| self.default_enabled(cfg))
    }

    /// Enabled and able to serve a request right now (credentials / runtime present).
    pub fn is_usable(&self, cfg: &ProviderConfig, now: i64) -> bool {
        if !self.is_enabled(cfg) {
            return false;
        }
        if self.provider_cooldown.get(&cfg.id).is_some_and(|&t| t > now) {
            return false;
        }
        match cfg.auth {
            AuthMethod::ApiKey => self.has_key(cfg),
            AuthMethod::None => cfg.tier != ProviderTier::Local || self.local_running.contains(&cfg.id),
            AuthMethod::CliLogin => cli_installed(cfg),
        }
    }

    /// Models of one provider: cache, else the catalog defaults.
    pub fn provider_models(&self, cfg: &ProviderConfig) -> Vec<ModelInfo> {
        let cached: Vec<ModelInfo> = self.models.get(&cfg.id).map(|m| m.iter().filter(|m| is_chat_model(m)).cloned().collect()).unwrap_or_default();
        if !cached.is_empty() {
            return cached;
        }
        cfg.default_models
            .iter()
            .cloned()
            .map(|mut m| {
                m.provider = cfg.id.clone();
                m
            })
            .collect()
    }

    /// Models of all enabled providers.
    pub fn enabled_models(&self) -> Vec<ModelInfo> {
        self.all_configs()
            .iter()
            .filter(|c| self.is_enabled(c))
            .flat_map(|c| self.provider_models(c))
            .collect()
    }

    pub fn find_model(&self, m: &ModelRef) -> Option<ModelInfo> {
        let cfg = self.config(&m.provider)?;
        self.provider_models(&cfg).into_iter().find(|x| x.id == m.model)
    }

    pub fn bump_usage(&mut self, provider: &str, tokens: u64, now: i64) {
        let day = day_number(now);
        let e = self.usage_today.entry(provider.to_string()).or_insert((day, 0, 0));
        if e.0 != day {
            *e = (day, 0, 0);
        }
        e.1 += 1;
        e.2 += tokens;
    }

    pub fn usage_for(&self, provider: &str, now: i64) -> (u64, u64) {
        match self.usage_today.get(provider) {
            Some((d, r, t)) if *d == day_number(now) => (*r, *t),
            _ => (0, 0),
        }
    }
}

/// Fill in catalog knowledge (tags, caps, free flag) on a model coming from a live listing.
pub(crate) fn enrich_model(cfg: &ProviderConfig, mut mi: ModelInfo) -> ModelInfo {
    mi.provider = cfg.id.clone();
    let default = cfg.default_models.iter().find(|d| d.id == mi.id);
    if let Some(d) = default {
        if mi.tags.is_empty() {
            mi.tags = d.tags.clone();
        }
        if mi.context_window.is_none() {
            mi.context_window = d.context_window;
        }
        let c = &mi.capabilities;
        if !c.tools && !c.vision && !c.reasoning {
            mi.capabilities = d.capabilities.clone();
            mi.input_modalities = d.input_modalities.clone();
        }
        if mi.display_name.is_empty() || mi.display_name == mi.id {
            mi.display_name = d.display_name.clone();
        }
    }
    if mi.tags.is_empty() {
        mi.tags = infer_tags(&mi.id);
    }
    match cfg.tier {
        ProviderTier::Local => {
            mi.free = true;
            mi.pricing = Pricing::Local;
        }
        ProviderTier::Subscription => {
            mi.free = true;
            mi.pricing = Pricing::Subscription;
        }
        ProviderTier::Free => {
            let free = match default {
                Some(d) => d.free,
                None => match cfg.id.as_str() {
                    "openrouter" => mi.id.ends_with(":free") || mi.pricing == Pricing::Free,
                    "together" => mi.id.to_lowercase().contains("free") || mi.pricing == Pricing::Free,
                    // live listing carries a real price (LLM7 "pro" models need a paid token): not free
                    _ => !matches!(mi.pricing, Pricing::PerMillion { .. }),
                },
            };
            mi.free = free;
            if free {
                mi.pricing = Pricing::Free;
            }
        }
        ProviderTier::Paid => {
            let free = mi.pricing == Pricing::Free || default.is_some_and(|d| d.free);
            mi.free = free;
            if free {
                mi.pricing = Pricing::Free;
            }
        }
    }
    mi
}

pub(crate) fn infer_tags(id: &str) -> Vec<String> {
    let l = id.to_lowercase();
    let mut t = Vec::new();
    if l.contains("coder") || l.contains("code") || l.contains("devstral") {
        t.push("coding");
    }
    if l.contains("r1") || l.contains("reason") || l.contains("thinking") || l.contains("qwq") || l.contains("gpt-oss") {
        t.push("reasoning");
    }
    if l.contains("vision") || l.contains("-vl") || l.contains("llava") || l.contains("pixtral") {
        t.push("vision");
    }
    if l.contains("flash") || l.contains("instant") || l.contains("mini") || l.contains("nano") || l.contains("lite") {
        t.push("fast");
    }
    if l.contains("1b") || l.contains("3b") || l.contains("7b") || l.contains("8b") || l.contains("nano") || l.contains("small") {
        t.push("small");
    }
    if t.is_empty() {
        t.push("general");
    }
    t.into_iter().map(String::from).collect()
}

/// Does a model satisfy a tag filter? Pseudo tags: `free`, `local`, `subscription`.
pub(crate) fn model_has_tag(m: &ModelInfo, tier: Option<ProviderTier>, tag: &str) -> bool {
    match tag {
        "free" => m.free,
        "local" => tier == Some(ProviderTier::Local) || m.tags.iter().any(|t| t == "local"),
        "subscription" => tier == Some(ProviderTier::Subscription),
        other => m.tags.iter().any(|t| t == other),
    }
}

/// Heuristic: embedding / rerank / moderation / speech / image models are not chat models.
pub(crate) fn is_chat_model(m: &ModelInfo) -> bool {
    if m.output_modalities.contains(&Modality::Embedding) || m.input_modalities.contains(&Modality::Embedding) {
        return false;
    }
    if !m.output_modalities.is_empty() && !m.output_modalities.contains(&Modality::Text) {
        return false;
    }
    // A model whose answer is audio/image/video (music, image or video generators) is not a chat model even if it also
    // accepts text, and gateways such as Kilo often list them without any modality metadata.
    if m.output_modalities.iter().any(|o| matches!(o, Modality::Audio | Modality::Image | Modality::Video)) {
        return false;
    }
    let l = m.id.to_ascii_lowercase();
    !["embed", "bge-", "bge_", "-e5-", "gte-", "rerank", "moderation", "whisper", "tts", "guard", "stable-diffusion", "dall-e", "transcribe", "lyria", "imagen", "veo-", "sora-", "musicgen"]
        .iter()
        .any(|k| l.contains(k))
}

#[cfg(test)]
mod chat_filter_tests {
    use super::*;

    fn model(id: &str, outputs: serde_json::Value) -> ModelInfo {
        serde_json::from_value(serde_json::json!({
            "id": id, "provider": "p", "displayName": id, "outputModalities": outputs, "pricing": {"type": "free"}, "free": true
        }))
        .unwrap()
    }

    #[test]
    fn media_generators_are_not_chat_models() {
        assert!(is_chat_model(&model("llama-3.3-70b", serde_json::json!(["text"]))));
        // gateways often list generators without metadata: the id decides
        assert!(!is_chat_model(&model("google/lyria-4", serde_json::json!(["text"]))));
        assert!(!is_chat_model(&model("google/imagen-4", serde_json::json!(["text"]))));
        // or with metadata that says the answer is audio/image/video
        assert!(!is_chat_model(&model("x/some-model", serde_json::json!(["text", "audio"]))));
        assert!(!is_chat_model(&model("x/other", serde_json::json!(["image"]))));
    }
}
