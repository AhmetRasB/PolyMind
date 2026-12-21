//! `role_manager.py`: role assignment, role info, pipeline table (the interactive prompts live in the UI).

use serde::{Deserialize, Serialize};

use crate::agents::agent_meta;
use crate::i18n::{t, Lang};
use crate::member::MemberRef;

/// Pipeline order of the 5 stages.
pub const ROLE_ORDER: [&str; 5] = ["analyst", "coder", "reviewer", "security", "tester"];

/// Who handles which stage. Members are referenced by id: a CLI agent id (`"claude"`),
/// `"model:<provider>/<model>"` or `"alias:<handle>"` for Polymind models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RoleConfig {
    pub analyst: String,
    pub coder: String,
    pub reviewer: String,
    pub security: String,
    pub tester: String,
    pub active_steps: Vec<String>,
}

impl Default for RoleConfig {
    fn default() -> Self {
        Self {
            analyst: "claude".into(),
            coder: "codex".into(),
            reviewer: "cursor".into(),
            security: "grok".into(),
            tester: "agy".into(),
            active_steps: ROLE_ORDER.iter().map(|s| s.to_string()).collect(),
        }
    }
}

impl RoleConfig {
    /// `getattr(cfg, role_key)`
    pub fn member_for(&self, role: &str) -> Option<&str> {
        match role {
            "analyst" => Some(&self.analyst),
            "coder" => Some(&self.coder),
            "reviewer" => Some(&self.reviewer),
            "security" => Some(&self.security),
            "tester" => Some(&self.tester),
            _ => None,
        }
    }

    /// `setattr(cfg, role_key, id)`; returns false for an unknown role.
    pub fn set_member(&mut self, role: &str, id: impl Into<String>) -> bool {
        let id = id.into();
        match role {
            "analyst" => self.analyst = id,
            "coder" => self.coder = id,
            "reviewer" => self.reviewer = id,
            "security" => self.security = id,
            "tester" => self.tester = id,
            _ => return false,
        }
        true
    }

    pub fn is_active(&self, role: &str) -> bool {
        self.active_steps.iter().any(|s| s == role)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleInfo {
    pub key: String,
    pub title: String,
    pub icon: String,
    pub description: String,
}

/// `get_role_info(role_key)`
pub fn role_info(key: &str, lang: Lang) -> RoleInfo {
    let (title, icon, desc) = match key {
        "analyst" => (
            t(lang, "Architect & System Analyst", "Mimar & Sistem Analisti"),
            "🟣",
            t(lang, "Analyzes project architecture, requirements, and creates the technical roadmap.", "Proje yapısını inceler, ihtiyaçları ve mimari yol haritasını çizer."),
        ),
        "coder" => (
            t(lang, "Lead Developer & Coder", "Geliştirici & Kodlama Uzmanı (Coder)"),
            "🟢",
            t(lang, "Implements the roadmap into concrete files, functions, and classes.", "Planı dosyalara kodlar, fonksiyon/sınıf implementasyonlarını yazar."),
        ),
        "reviewer" => (
            t(lang, "Senior Code Reviewer", "Kıdemli Kod İnceleyici (Reviewer)"),
            "🔵",
            t(lang, "Audits code quality, refactoring opportunities, clean code, and performance.", "Kodu denetler, refactoring, temiz kod ve performans açıklarını inceler."),
        ),
        "security" => (
            t(lang, "Security & Edge-Case Analyst", "Güvenlik & Uç Durum Analisti"),
            "🔴",
            t(lang, "Audits security vulnerabilities, fault tolerance, and critical edge cases.", "Güvenlik açıkları, hata toleransı ve kritik edge-case'leri denetler."),
        ),
        "tester" => (
            t(lang, "QA & Synthesis Lead", "Test & Sentez Lideri"),
            "🟡",
            t(lang, "Writes/runs tests, resolves council consensus, and delivers the final action plan.", "Test kodlarını yazar/koşar, ekip mutabakatını sağlar ve nihai planı sunar."),
        ),
        other => (other.to_string(), "🤖", String::new()),
    };
    RoleInfo { key: key.into(), title, icon: icon.into(), description: desc }
}

/// Step label used by the interactive role customisation (`interactive_configure_roles`).
pub fn role_step_label(key: &str, lang: Lang) -> String {
    match key {
        "analyst" => t(lang, "1. Architect & Analyst (Architecture Planning)", "1. Mimar & Analist (Mimari Planlama)"),
        "coder" => t(lang, "2. Lead Developer / Coder (Implementation)", "2. Geliştirici / Coder (Kod Yazımı)"),
        "reviewer" => t(lang, "3. Senior Code Reviewer (Code Review)", "3. Kod İnceleyici / Reviewer (Code Review)"),
        "security" => t(lang, "4. Security & Edge-Case Analyst (Security Audit)", "4. Güvenlik & Uç Durum Analisti (Güvenlik Denetimi)"),
        "tester" => t(lang, "5. QA & Synthesis Lead (Testing & Final Consensus)", "5. Test & Sentez Lideri (Test ve Nihai Konsensüs)"),
        other => other.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleRow {
    pub step: usize,
    pub role: String,
    pub role_title: String,
    pub role_icon: String,
    pub description: String,
    pub member_id: String,
    pub member_name: String,
    pub member_icon: String,
    pub provider: String,
    pub active: bool,
}

/// `display_roles_table(config)` as data.
pub fn roles_table(config: &RoleConfig, lang: Lang) -> Vec<RoleRow> {
    ROLE_ORDER
        .iter()
        .enumerate()
        .map(|(i, key)| {
            let id = config.member_for(key).unwrap_or_default().to_string();
            let info = role_info(key, lang);
            let (name, icon, provider) = match MemberRef::parse(&id) {
                MemberRef::Cli(cid) => match agent_meta(&cid) {
                    Some(m) => (m.name.to_string(), m.icon.to_string(), m.provider.to_string()),
                    None => (cid, "🤖".to_string(), "-".to_string()),
                },
                MemberRef::Model(m) => (m, "🤖".to_string(), "Polymind".to_string()),
                MemberRef::Alias(a) => (format!("@{a}"), "🤖".to_string(), "Polymind".to_string()),
            };
            RoleRow {
                step: i + 1,
                role: key.to_string(),
                role_title: info.title,
                role_icon: info.icon,
                description: info.description,
                member_id: id,
                member_name: name,
                member_icon: icon,
                provider,
                active: config.is_active(key),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_python() {
        let c = RoleConfig::default();
        assert_eq!((c.analyst.as_str(), c.coder.as_str(), c.reviewer.as_str(), c.security.as_str(), c.tester.as_str()), ("claude", "codex", "cursor", "grok", "agy"));
        assert_eq!(c.active_steps, ROLE_ORDER);
    }

    #[test]
    fn table_and_info() {
        let mut c = RoleConfig::default();
        c.set_member("coder", "model:openai/gpt-x");
        let rows = roles_table(&c, Lang::En);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].member_name, "Claude Code");
        assert_eq!(rows[1].provider, "Polymind");
        assert_eq!(role_info("tester", Lang::Tr).title, "Test & Sentez Lideri");
        assert_eq!(role_info("x", Lang::En).icon, "🤖");
        let j = serde_json::to_value(&c).unwrap();
        assert!(j.get("activeSteps").is_some());
    }
}
