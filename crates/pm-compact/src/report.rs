//! Savings accounting for the usage page.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KindSavings {
    pub outputs: u64,
    pub tokens_before: u64,
    pub tokens_after: u64,
}

/// Snapshot for the UI. All token numbers are estimates (see `estimate_tokens`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavingsReport {
    /// Tool outputs rewritten (counted every time they are sent to a model).
    pub outputs_compacted: u64,
    pub tokens_before: u64,
    pub tokens_after: u64,
    pub tokens_saved: u64,
    /// `saved / before * 100`, 0 when nothing was compacted.
    pub percent_saved: f64,
    /// Requests prepared through the compactor.
    pub requests: u64,
    /// Times the model asked for an original back, and how many tokens those cost.
    pub recoveries: u64,
    pub recovered_tokens: u64,
    /// Input tokens spent on terse-mode instructions (the price of shorter answers).
    pub terse_prompt_tokens: u64,
    /// `tokensSaved - recoveredTokens - tersePromptTokens`, never negative.
    pub net_tokens_saved: u64,
    pub by_kind: BTreeMap<String, KindSavings>,
}

#[derive(Default)]
pub struct SavingsMeter {
    inner: Mutex<SavingsReport>,
}

impl SavingsMeter {
    pub fn record(&self, kind: &str, before: u64, after: u64) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.outputs_compacted += 1;
        g.tokens_before += before;
        g.tokens_after += after;
        let k = g.by_kind.entry(kind.to_string()).or_default();
        k.outputs += 1;
        k.tokens_before += before;
        k.tokens_after += after;
    }
    pub fn record_request(&self, terse_prompt_tokens: u64) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.requests += 1;
        g.terse_prompt_tokens += terse_prompt_tokens;
    }
    pub fn record_recovery(&self, tokens: u64) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.recoveries += 1;
        g.recovered_tokens += tokens;
    }
    pub fn snapshot(&self) -> SavingsReport {
        let mut r = self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone();
        r.tokens_saved = r.tokens_before.saturating_sub(r.tokens_after);
        r.percent_saved = if r.tokens_before == 0 { 0.0 } else { (r.tokens_saved as f64 / r.tokens_before as f64) * 100.0 };
        r.net_tokens_saved = r.tokens_saved.saturating_sub(r.recovered_tokens + r.terse_prompt_tokens);
        r
    }
    pub fn reset(&self) {
        *self.inner.lock().unwrap_or_else(|e| e.into_inner()) = SavingsReport::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_and_camel_case() {
        let m = SavingsMeter::default();
        m.record("log", 1000, 200);
        m.record("json", 500, 100);
        m.record_request(100);
        m.record_recovery(50);
        let r = m.snapshot();
        assert_eq!(r.tokens_saved, 1200);
        assert!((r.percent_saved - 80.0).abs() < 0.01);
        assert_eq!(r.net_tokens_saved, 1050);
        let j = serde_json::to_value(&r).unwrap();
        assert!(j.get("netTokensSaved").is_some() && j["byKind"]["log"]["tokensBefore"] == 1000);
    }
}
