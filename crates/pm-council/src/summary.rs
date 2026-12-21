//! `ui.py print_summary_card` as data.

use serde::{Deserialize, Serialize};

use crate::agents::AgentResponse;
use crate::i18n::{t, Lang};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryStatus {
    Completed,
    Failed,
    Limited,
}

impl SummaryStatus {
    /// Localised label from the summary card (rich markup removed).
    pub fn label(self, lang: Lang) -> String {
        match self {
            SummaryStatus::Limited => t(lang, "⚠️ Limit / Auth Needed", "⚠️ Limit / Giriş Bekliyor"),
            SummaryStatus::Completed => t(lang, "✓ Completed", "✓ Başarılı"),
            SummaryStatus::Failed => t(lang, "✗ Failed", "✗ Hata"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryRow {
    pub agent_id: String,
    pub name: String,
    pub role: String,
    pub status: SummaryStatus,
    pub status_label: String,
    pub success: bool,
    pub is_limited: bool,
    pub seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CouncilSummary {
    pub title: String,
    pub rows: Vec<SummaryRow>,
    pub total_seconds: f64,
    pub succeeded: usize,
    pub failed: usize,
    pub limited: usize,
}

impl CouncilSummary {
    pub fn from_responses(responses: &[AgentResponse], lang: Lang) -> Self {
        let rows: Vec<SummaryRow> = responses
            .iter()
            .map(|r| {
                let status = if r.is_limited {
                    SummaryStatus::Limited
                } else if r.success {
                    SummaryStatus::Completed
                } else {
                    SummaryStatus::Failed
                };
                let role = match crate::agents::agent_role(&r.agent_id, lang) {
                    s if s.is_empty() => r.role.clone(),
                    s => s,
                };
                SummaryRow {
                    agent_id: r.agent_id.clone(),
                    name: r.name.clone(),
                    role,
                    status,
                    status_label: status.label(lang),
                    success: r.success,
                    is_limited: r.is_limited,
                    seconds: r.execution_time_secs,
                }
            })
            .collect();
        CouncilSummary {
            title: t(lang, "✨ Council Session & Agent Status Summary", "✨ Oturum ve Ajan Durum Özeti"),
            total_seconds: rows.iter().map(|r| r.seconds).sum(),
            succeeded: rows.iter().filter(|r| r.status == SummaryStatus::Completed).count(),
            failed: rows.iter().filter(|r| r.status == SummaryStatus::Failed).count(),
            limited: rows.iter().filter(|r| r.status == SummaryStatus::Limited).count(),
            rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, ok: bool, lim: bool, secs: f64) -> AgentResponse {
        AgentResponse { agent_id: id.into(), name: id.into(), role: "R".into(), success: ok, content: "c".into(), execution_time_secs: secs, error: None, is_limited: lim }
    }

    #[test]
    fn counts_and_labels() {
        let s = CouncilSummary::from_responses(&[r("claude", true, false, 1.5), r("codex", false, false, 2.0), r("model:x/y", false, true, 0.5)], Lang::Tr);
        assert_eq!((s.succeeded, s.failed, s.limited), (1, 1, 1));
        assert!((s.total_seconds - 4.0).abs() < 1e-9);
        assert_eq!(s.rows[0].status_label, "✓ Başarılı");
        assert_eq!(s.rows[0].role, "Mimar & Sistem Analisti");
        assert_eq!(s.rows[2].role, "R");
    }
}
