//! Configuration (serde, camelCase) with per-provider-tier defaults.

use std::collections::BTreeMap;

use pm_types::ProviderTier;
use serde::{Deserialize, Serialize};

/// How terse the model's own answers should be (system-prompt fragment).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum TerseLevel {
    Off,
    /// No ceremony, full sentences.
    #[default]
    Lite,
    /// Answer first, fragments allowed.
    Full,
    /// Maximum compression, payload only.
    Ultra,
}

/// Language of the terse-mode instructions.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum TerseLang {
    /// Pick from the user's last message (Turkish vs English).
    #[default]
    Auto,
    En,
    Tr,
}

/// How aggressively tool outputs are shrunk before the model reads them.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ToolCompaction {
    Off,
    /// Lossless-ish clean-up only: ANSI, CR redraws, blank runs, repeated lines, JSON/HTML minify.
    #[default]
    Lite,
    /// Lite plus elision of the boring middle, grouping, per-output token budget.
    Full,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct CompactConfig {
    pub terse: TerseLevel,
    pub terse_lang: TerseLang,
    pub tool_compaction: ToolCompaction,
    /// Outputs below this size (estimated tokens) are never touched.
    pub min_output_tokens: u64,
    /// Per-output budget in `full` mode; larger outputs get head/tail + important lines.
    pub max_output_tokens: u64,
    /// A rewrite is kept only if it saves at least this many tokens...
    pub min_savings_tokens: u64,
    /// ...and at least this fraction of the original.
    pub min_savings_ratio: f32,
    /// Replace old tool outputs in long histories by their compact form.
    pub history_compaction: bool,
    /// The most recent N assistant turns keep their tool outputs as they were sent.
    pub history_keep_recent_turns: usize,
    /// Budget for an old tool output once it falls out of the recent window.
    pub history_output_tokens: u64,
    /// Tool names never compacted (recover_output must be here).
    pub skip_tools: Vec<String>,
    /// Soft cap of the in-memory original store.
    pub store_max_bytes: u64,
    /// Where originals are mirrored on disk so they survive restarts (None = memory only).
    pub persist_dir: Option<String>,
}

impl Default for CompactConfig {
    fn default() -> Self {
        Self {
            terse: TerseLevel::Lite,
            terse_lang: TerseLang::Auto,
            tool_compaction: ToolCompaction::Lite,
            min_output_tokens: 500,
            max_output_tokens: 1500,
            min_savings_tokens: 120,
            min_savings_ratio: 0.15,
            history_compaction: true,
            history_keep_recent_turns: 4,
            history_output_tokens: 250,
            skip_tools: vec!["recover_output".into()],
            store_max_bytes: 64 * 1024 * 1024,
            persist_dir: None,
        }
    }
}

impl CompactConfig {
    /// Everything off: requests are sent exactly as built.
    pub fn off() -> Self {
        Self { terse: TerseLevel::Off, tool_compaction: ToolCompaction::Off, history_compaction: false, ..Self::default() }
    }

    /// Free and keyless providers (tiny daily quotas): compact as much as is safe.
    pub fn free_tier() -> Self {
        // Terse is `lite`: the `full` fragment costs ~375 input tokens on EVERY request, which loses against its output savings
        // on short turns (measured); `lite` costs ~150-180. Tool-output compaction stays `full` (that is where the big wins are).
        Self { terse: TerseLevel::Lite, tool_compaction: ToolCompaction::Full, min_output_tokens: 400, max_output_tokens: 1200, ..Self::default() }
    }

    /// Paid APIs, subscriptions and local models: gentle defaults.
    pub fn gentle() -> Self {
        Self::default()
    }

    /// Defaults for a provider tier: Free -> full compaction, Paid/Subscription/Local -> lite.
    pub fn for_tier(tier: ProviderTier) -> Self {
        match tier {
            ProviderTier::Free => Self::free_tier(),
            ProviderTier::Paid | ProviderTier::Local | ProviderTier::Subscription => Self::gentle(),
        }
    }

    pub fn is_noop(&self) -> bool {
        self.terse == TerseLevel::Off && self.tool_compaction == ToolCompaction::Off && !self.history_compaction
    }
}

/// What the settings screen stores: one config per tier plus optional per-provider overrides.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct CompactSettings {
    /// Master switch. `false` = nothing is ever rewritten.
    pub enabled: bool,
    pub free: CompactConfig,
    pub paid: CompactConfig,
    pub local: CompactConfig,
    pub subscription: CompactConfig,
    /// Keyed by provider id (e.g. `groq`, `openrouter`, `ollama`).
    pub per_provider: BTreeMap<String, CompactConfig>,
}

impl Default for CompactSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            free: CompactConfig::for_tier(ProviderTier::Free),
            paid: CompactConfig::for_tier(ProviderTier::Paid),
            local: CompactConfig::for_tier(ProviderTier::Local),
            subscription: CompactConfig::for_tier(ProviderTier::Subscription),
            per_provider: BTreeMap::new(),
        }
    }
}

impl CompactSettings {
    /// Effective config for a request: per-provider override, else the tier default, else off.
    pub fn resolve(&self, provider_id: &str, tier: ProviderTier) -> CompactConfig {
        if !self.enabled {
            return CompactConfig::off();
        }
        if let Some(c) = self.per_provider.get(provider_id) {
            return c.clone();
        }
        match tier {
            ProviderTier::Free => self.free.clone(),
            ProviderTier::Paid => self.paid.clone(),
            ProviderTier::Local => self.local.clone(),
            ProviderTier::Subscription => self.subscription.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_defaults() {
        let s = CompactSettings::default();
        assert_eq!(s.resolve("groq", ProviderTier::Free).tool_compaction, ToolCompaction::Full);
        assert_eq!(s.resolve("groq", ProviderTier::Free).terse, TerseLevel::Lite); // `full` costs ~375 tokens per request
        assert_eq!(s.resolve("openai", ProviderTier::Paid).tool_compaction, ToolCompaction::Lite);
        assert_eq!(s.resolve("ollama", ProviderTier::Local).terse, TerseLevel::Lite);
    }

    #[test]
    fn override_and_master_switch() {
        let mut s = CompactSettings::default();
        s.per_provider.insert("groq".into(), CompactConfig { terse: TerseLevel::Ultra, ..CompactConfig::free_tier() });
        assert_eq!(s.resolve("groq", ProviderTier::Free).terse, TerseLevel::Ultra);
        s.enabled = false;
        assert!(s.resolve("groq", ProviderTier::Free).is_noop());
    }

    #[test]
    fn serde_camel_case_roundtrip_and_partial() {
        let c: CompactConfig = serde_json::from_str(r#"{"toolCompaction":"full","maxOutputTokens":900}"#).unwrap();
        assert_eq!(c.tool_compaction, ToolCompaction::Full);
        assert_eq!(c.max_output_tokens, 900);
        let j = serde_json::to_value(&c).unwrap();
        assert!(j.get("minSavingsTokens").is_some());
        let back: CompactConfig = serde_json::from_value(j).unwrap();
        assert_eq!(back, c);
    }
}
