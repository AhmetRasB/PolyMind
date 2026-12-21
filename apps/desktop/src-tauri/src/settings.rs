//! Persisted app settings (mirror of TS `AppSettings`).

use pm_engine::EngineConfig;
use pm_types::*;
use serde::{Deserialize, Serialize};

pub const SETTINGS_KEY: &str = "app/settings";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub theme: Theme,
    /// "tr" | "en"
    pub language: String,
    pub default_target: RouteTarget,
    pub default_plan_target: Option<RouteTarget>,
    pub routing: RoutingPrefs,
    pub auto_approve: AutoApprove,
    pub checkpoints_enabled: bool,
    pub aliases: Vec<ModelAlias>,
    pub global_instructions: String,
    pub media_output_dir: Option<String>,
    pub send_with_enter: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            language: "tr".into(),
            default_target: RouteTarget::Auto { tags: vec!["free".into()] },
            default_plan_target: None,
            routing: RoutingPrefs::default(),
            auto_approve: AutoApprove::default(),
            checkpoints_enabled: true,
            aliases: pm_router::Router::default_aliases(),
            global_instructions: String::new(),
            media_output_dir: None,
            send_with_enter: true,
        }
    }
}

impl AppSettings {
    pub fn normalized(mut self) -> Self {
        if self.language != "tr" && self.language != "en" {
            self.language = "en".into();
        }
        self.media_output_dir = self.media_output_dir.filter(|s| !s.trim().is_empty());
        self
    }

    /// Apply onto an existing engine config (keeps engine-only knobs such as `max_turns`).
    pub fn apply_to(&self, mut cfg: EngineConfig) -> EngineConfig {
        cfg.default_target = self.default_target.clone();
        cfg.default_plan_target = self.default_plan_target.clone();
        cfg.routing = self.routing.clone();
        cfg.auto_approve = self.auto_approve.clone();
        cfg.aliases = self.aliases.clone();
        cfg.global_instructions = self.global_instructions.clone();
        cfg.checkpoints_enabled = self.checkpoints_enabled;
        cfg
    }

    pub async fn load(store: &dyn Store) -> Self {
        match store.kv_get(SETTINGS_KEY).await {
            Ok(Some(v)) => match serde_json::from_value::<AppSettings>(v) {
                Ok(s) => s.normalized(),
                Err(e) => {
                    tracing::warn!("invalid saved settings, using defaults: {e}");
                    Self::default()
                }
            },
            _ => Self::default(),
        }
    }

    pub async fn save(&self, store: &dyn Store) -> PmResult<()> {
        store.kv_set(SETTINGS_KEY, &serde_json::to_value(self)?).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_serialize_like_ts() {
        let v = serde_json::to_value(AppSettings::default()).unwrap();
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["language"], "tr");
        assert_eq!(v["sendWithEnter"], true);
        assert_eq!(v["checkpointsEnabled"], true);
        assert_eq!(v["defaultTarget"]["type"], "auto");
        assert!(v["aliases"].as_array().unwrap().len() > 3);
    }

    #[test]
    fn partial_json_fills_defaults() {
        let s: AppSettings = serde_json::from_value(serde_json::json!({"theme":"light"})).unwrap();
        assert_eq!(s.theme, Theme::Light);
        assert!(s.send_with_enter);
    }
}
