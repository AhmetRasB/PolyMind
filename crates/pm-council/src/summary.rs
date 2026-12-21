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
    /// The user stopped the run while this member was working (not a failure of the member).
    Cancelled,
}

impl SummaryStatus {
    /// Localised label from the summary card (rich markup removed).
    pub fn label(self, lang: Lang) -> String {
        match self {
            SummaryStatus::Limited => t(lang, "⚠️ Limit / Auth Needed", "⚠️ Limit / Giriş Bekliyor"),
            SummaryStatus::Completed => t(lang, "✓ Completed", "✓ Başarılı"),
            SummaryStatus::Failed => t(lang, "✗ Failed", "✗ Hata"),
            SummaryStatus::Cancelled => t(lang, "⏹ Stopped", "⏹ Durduruldu"),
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
    /// Short human reason when the member did not deliver (no stack trace, no prompt, no path).
    #[serde(default)]
    pub error: Option<String>,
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
    #[serde(default)]
    pub cancelled: usize,
    /// Enough members delivered a usable answer for the result to serve as a plan.
    #[serde(default)]
    pub ready: bool,
    /// How many members had to succeed (`min(configured minimum, stages that ran)`, at least 1).
    #[serde(default)]
    pub required: usize,
    /// One plain sentence about the state ("ready" or what is missing).
    #[serde(default)]
    pub message: String,
}

/// Members that must have answered for a discussion to count as ready (unless fewer stages ran).
pub const DEFAULT_MIN_STAGES: usize = 2;

/// `min(configured minimum, stages that ran)`, at least 1.
pub fn required_successes(min_stages: usize, ran: usize) -> usize {
    min_stages.min(ran).max(1)
}

/// Is `responses` enough to build a plan from? Cancelled runs never are.
pub fn is_ready(responses: &[AgentResponse], min_stages: usize) -> bool {
    !responses.iter().any(|r| r.cancelled) && responses.iter().filter(|r| r.usable()).count() >= required_successes(min_stages, responses.len())
}

impl CouncilSummary {
    pub fn from_responses(responses: &[AgentResponse], lang: Lang) -> Self {
        Self::from_responses_min(responses, lang, 1)
    }

    pub fn from_responses_min(responses: &[AgentResponse], lang: Lang, min_stages: usize) -> Self {
        let rows: Vec<SummaryRow> = responses
            .iter()
            .map(|r| {
                let status = if r.cancelled {
                    SummaryStatus::Cancelled
                } else if r.is_limited {
                    SummaryStatus::Limited
                } else if r.usable() {
                    SummaryStatus::Completed
                } else {
                    SummaryStatus::Failed
                };
                let role = match crate::agents::agent_role(&r.agent_id, lang) {
                    s if s.is_empty() => crate::roles::localized_role(&r.role, lang),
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
                    error: if status == SummaryStatus::Completed { None } else { r.error.clone() },
                }
            })
            .collect();
        let succeeded = rows.iter().filter(|r| r.status == SummaryStatus::Completed).count();
        let required = required_successes(min_stages, responses.len());
        let cancelled = rows.iter().filter(|r| r.status == SummaryStatus::Cancelled).count();
        let ready = is_ready(responses, min_stages);
        let total = rows.len();
        let message = if ready {
            t(lang, "The council result is ready.", "Konsey sonucu hazır.")
        } else if cancelled > 0 {
            t(lang, "The run was stopped before the council finished.", "Konsey tamamlanmadan durduruldu.")
        } else {
            t(
                lang,
                format!("Not ready: only {succeeded} of {total} members answered ({required} needed). Fix the members that failed and run it again."),
                format!("Hazır değil: {total} üyeden yalnızca {succeeded} tanesi yanıt verdi ({required} gerekli). Hata veren üyeleri düzeltip yeniden çalıştırın."),
            )
        };
        CouncilSummary {
            title: t(lang, "✨ Council Session & Agent Status Summary", "✨ Oturum ve Ajan Durum Özeti"),
            total_seconds: rows.iter().map(|r| r.seconds).sum(),
            succeeded,
            failed: rows.iter().filter(|r| r.status == SummaryStatus::Failed).count(),
            limited: rows.iter().filter(|r| r.status == SummaryStatus::Limited).count(),
            cancelled,
            ready,
            required,
            message,
            rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, ok: bool, lim: bool, secs: f64) -> AgentResponse {
        AgentResponse { agent_id: id.into(), name: id.into(), role: "R".into(), success: ok, content: "c".into(), execution_time_secs: secs, error: None, is_limited: lim, cancelled: false, denied: false }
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

    #[test]
    fn readiness_needs_enough_usable_members() {
        let all_bad = [r("a", false, false, 1.0), r("b", false, false, 1.0), r("c", false, false, 1.0)];
        let s = CouncilSummary::from_responses_min(&all_bad, Lang::En, 2);
        assert!(!s.ready && s.succeeded == 0 && s.required == 2 && s.message.starts_with("Not ready"));
        // one of five is not enough with the default minimum of two ...
        let one = [r("a", true, false, 1.0), r("b", false, false, 1.0), r("c", false, false, 1.0), r("d", false, false, 1.0), r("e", false, false, 1.0)];
        assert!(!CouncilSummary::from_responses_min(&one, Lang::En, 2).ready);
        // ... but a single active stage only needs itself
        assert!(CouncilSummary::from_responses_min(&one[..1], Lang::En, 2).ready);
        let two = [r("a", true, false, 1.0), r("b", true, false, 1.0), r("c", false, false, 1.0)];
        assert!(CouncilSummary::from_responses_min(&two, Lang::En, 2).ready);
        // a stopped run is never ready and is not counted as failed
        let mut stopped = two.to_vec();
        stopped[2].cancelled = true;
        let s = CouncilSummary::from_responses_min(&stopped, Lang::En, 2);
        assert!(!s.ready && s.cancelled == 1 && s.failed == 0);
    }
}
