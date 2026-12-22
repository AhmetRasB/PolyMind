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
    /// Defaults that only name members that can actually run: a role keeps its classic CLI agent when that one is
    /// usable, otherwise it gets another usable CLI agent, otherwise one of `models` (member ids `model:<p>/<m>`,
    /// best first; providers are rotated so the stages are not all answered by one provider). Roles that cannot be
    /// served at all keep the classic default (the preflight then reports them).
    pub fn defaults_for(usable_cli: &[String], models: &[String]) -> Self {
        let mut cfg = Self::default();
        let classic: Vec<String> = ROLE_ORDER.iter().map(|r| cfg.member_for(r).unwrap_or_default().to_string()).collect();
        let order = ["claude", "codex", "cursor", "agy", "grok", "qwen", "muse", "hermes"];
        let usable: Vec<&str> = order.iter().copied().filter(|id| usable_cli.iter().any(|u| u == id)).collect();
        let mut chosen: Vec<Option<String>> = classic.iter().map(|c| usable.contains(&c.as_str()).then(|| c.clone())).collect();
        let mut free: Vec<&str> = usable.iter().copied().filter(|id| !chosen.iter().flatten().any(|c| c == id)).collect();
        free.reverse();
        let models = rotate_providers(models);
        let mut next_model = 0usize;
        for slot in chosen.iter_mut() {
            if slot.is_some() {
                continue;
            }
            if let Some(id) = free.pop() {
                *slot = Some(id.to_string());
            } else if !models.is_empty() {
                *slot = Some(models[next_model % models.len()].clone());
                next_model += 1;
            } else if !usable.is_empty() {
                *slot = Some(usable[next_model % usable.len()].to_string());
                next_model += 1;
            }
        }
        for (role, id) in ROLE_ORDER.iter().zip(chosen) {
            if let Some(id) = id {
                cfg.set_member(role, id);
            }
        }
        cfg
    }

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

/// `model:<provider>/<model>` ids reordered so that consecutive entries come from different providers.
fn rotate_providers(models: &[String]) -> Vec<String> {
    let mut groups: Vec<(String, Vec<String>)> = vec![];
    for m in models {
        let prov = m.strip_prefix("model:").and_then(|x| x.split_once('/')).map(|(p, _)| p.to_string()).unwrap_or_default();
        match groups.iter_mut().find(|(p, _)| *p == prov) {
            Some((_, v)) => v.push(m.clone()),
            None => groups.push((prov, vec![m.clone()])),
        }
    }
    let mut out = vec![];
    let mut i = 0;
    loop {
        let mut any = false;
        for (_, v) in &groups {
            if let Some(m) = v.get(i) {
                out.push(m.clone());
                any = true;
            }
        }
        if !any {
            return out;
        }
        i += 1;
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
/// A saved role (the stage key, or the title a round wrote in either language) in the language of the report, so one
/// report never mixes "Mimar & Sistem Analisti" and "Architect & System Analyst". Unknown text is returned as it is.
pub fn localized_role(raw: &str, lang: Lang) -> String {
    let want = raw.trim();
    // titles older reports were written with
    let legacy = |key: &str| match key {
        "coder" => want == "Geliştirici & Kodlama Uzmanı (Coder)",
        "reviewer" => want == "Kıdemli Kod İnceleyici (Reviewer)",
        _ => false,
    };
    for key in ["analyst", "coder", "reviewer", "security", "tester"] {
        if want.eq_ignore_ascii_case(key) || legacy(key) || [Lang::En, Lang::Tr].iter().any(|l| role_info(key, *l).title == want) {
            return role_info(key, lang).title;
        }
    }
    raw.to_string()
}

pub fn role_info(key: &str, lang: Lang) -> RoleInfo {
    let (title, icon, desc) = match key {
        "analyst" => (
            t(lang, "Architect & System Analyst", "Mimar & Sistem Analisti"),
            "🟣",
            t(lang, "Analyzes project architecture, requirements, and creates the technical roadmap.", "Proje yapısını inceler, ihtiyaçları ve mimari yol haritasını çizer."),
        ),
        "coder" => (
            t(lang, "Lead Developer & Coder", "Geliştirici & Kodlama Uzmanı"),
            "🟢",
            t(lang, "Implements the roadmap into concrete files, functions, and classes.", "Planı dosyalara döker, fonksiyonları ve sınıfları yazar."),
        ),
        "reviewer" => (
            t(lang, "Senior Code Reviewer", "Kıdemli Kod İnceleyici"),
            "🔵",
            t(lang, "Audits code quality, refactoring opportunities, clean code, and performance.", "Kodu denetler; yeniden düzenleme fırsatlarını, temiz kodu ve performans açıklarını inceler."),
        ),
        "security" => (
            t(lang, "Security & Edge-Case Analyst", "Güvenlik & Uç Durum Analisti"),
            "🔴",
            t(lang, "Audits security vulnerabilities, fault tolerance, and critical edge cases.", "Güvenlik açıklarını, hata toleransını ve kritik uç durumları denetler."),
        ),
        "tester" => (
            t(lang, "QA & Synthesis Lead", "Test & Sentez Lideri"),
            "🟡",
            t(lang, "Writes/runs tests, resolves council consensus, and delivers the final action plan.", "Testleri yazar ve çalıştırır, ekip mutabakatını sağlar ve nihai planı sunar."),
        ),
        other => (other.to_string(), "🤖", String::new()),
    };
    RoleInfo { key: key.into(), title, icon: icon.into(), description: desc }
}

/// Step label used by the interactive role customisation (`interactive_configure_roles`).
pub fn role_step_label(key: &str, lang: Lang) -> String {
    match key {
        "analyst" => t(lang, "1. Architect & Analyst (Architecture Planning)", "1. Mimar & Analist (Mimari Planlama)"),
        "coder" => t(lang, "2. Lead Developer / Coder (Implementation)", "2. Geliştirici (Kod Yazımı)"),
        "reviewer" => t(lang, "3. Senior Code Reviewer (Code Review)", "3. Kod İnceleyici (Kod İncelemesi)"),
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
    fn defaults_only_name_members_that_can_run() {
        let cli = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let models: Vec<String> = ["model:groq/a", "model:groq/b", "model:nvidia/c", "model:gemini/d", "model:cerebras/e"].iter().map(|s| s.to_string()).collect();
        // nothing installed: free API models, rotated across providers
        let c = RoleConfig::defaults_for(&[], &models);
        for r in ROLE_ORDER {
            assert!(c.member_for(r).unwrap().starts_with("model:"), "{r}: {c:?}");
        }
        assert_eq!(c.analyst, "model:groq/a");
        assert_eq!(c.coder, "model:nvidia/c");
        assert_ne!(c.coder, c.reviewer);
        // only Claude Code and Codex installed: classic roles stay, the rest are models, never an uninstalled CLI
        let c = RoleConfig::defaults_for(&cli(&["claude", "codex"]), &models);
        assert_eq!((c.analyst.as_str(), c.coder.as_str()), ("claude", "codex"));
        for r in ["reviewer", "security", "tester"] {
            assert!(c.member_for(r).unwrap().starts_with("model:"), "{r}: {c:?}");
        }
        // everything installed: the classic defaults
        let all = cli(&["claude", "codex", "cursor", "agy", "grok"]);
        assert_eq!(RoleConfig::defaults_for(&all, &models), RoleConfig::default());
        // roles whose classic CLI is missing fall back to models when no other CLI is free
        let c = RoleConfig::defaults_for(&cli(&["claude", "grok"]), &models);
        assert_eq!((c.analyst.as_str(), c.security.as_str()), ("claude", "grok"));
        assert!(c.coder.starts_with("model:") && c.reviewer.starts_with("model:") && c.tester.starts_with("model:"), "{c:?}");
        // nothing at all: the classic defaults (the preflight reports them)
        assert_eq!(RoleConfig::defaults_for(&[], &[]), RoleConfig::default());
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

#[cfg(test)]
mod localized_role_tests {
    use super::*;

    #[test]
    fn a_role_is_worded_in_the_language_of_the_report() {
        assert_eq!(localized_role("analyst", Lang::Tr), "Mimar & Sistem Analisti");
        assert_eq!(localized_role("Mimar & Sistem Analisti", Lang::En), "Architect & System Analyst");
        assert_eq!(localized_role("Architect & System Analyst", Lang::Tr), "Mimar & Sistem Analisti");
        assert_eq!(localized_role("Custom Role", Lang::Tr), "Custom Role");
        // Turkish titles carry no English in brackets; reports saved with the old titles still match
        assert_eq!(localized_role("coder", Lang::Tr), "Geliştirici & Kodlama Uzmanı");
        assert_eq!(localized_role("Kıdemli Kod İnceleyici (Reviewer)", Lang::Tr), "Kıdemli Kod İnceleyici");
        for key in ROLE_ORDER {
            let i = role_info(key, Lang::Tr);
            for en in ["(Coder)", "(Reviewer)", "refactoring", "edge-case", "implementasyon", "/koşar"] {
                assert!(!i.title.contains(en) && !i.description.contains(en), "{key}: {i:?}");
            }
        }
    }
}
