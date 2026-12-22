//! Rolling per-model performance statistics.

use std::collections::{HashMap, VecDeque};

use pm_types::{ModelRef, ModelStats};
use serde::{Deserialize, Serialize};

const MAX_SAMPLES: usize = 100;
/// A model with this many hard failures (server or network errors, bad answers; not rate limits) ...
pub(crate) const DEMOTE_AFTER_FAILURES: usize = 3;
/// ... within this time is ranked after healthy models until the time has passed or it answers again.
pub(crate) const RECENT_FAILURE_MS: i64 = 15 * 60_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatAcc {
    pub requests: u64,
    pub errors: u64,
    #[serde(default)]
    pub ttft_ms: VecDeque<u64>,
    #[serde(default)]
    pub tps: VecDeque<f64>,
    #[serde(default)]
    pub last_used: Option<i64>,
    /// When the last hard failures happened (unix ms, oldest first; cleared by a success).
    #[serde(default)]
    pub recent_failures: VecDeque<i64>,
}

fn percentile_u64(v: &VecDeque<u64>, p: f64) -> Option<u64> {
    if v.is_empty() {
        return None;
    }
    let mut s: Vec<u64> = v.iter().copied().collect();
    s.sort_unstable();
    Some(s[((s.len() - 1) as f64 * p).round() as usize])
}

fn percentile_f64(v: &VecDeque<f64>, p: f64) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let mut s: Vec<f64> = v.iter().copied().collect();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(s[((s.len() - 1) as f64 * p).round() as usize])
}

impl StatAcc {
    pub fn error_rate(&self) -> f64 {
        if self.requests < 3 {
            0.0
        } else {
            self.errors as f64 / self.requests as f64
        }
    }
    /// Hard failures within [`RECENT_FAILURE_MS`] before `now`.
    pub fn recent_hard_failures(&self, now: i64) -> usize {
        self.recent_failures.iter().filter(|t| now - **t < RECENT_FAILURE_MS).count()
    }
    pub fn p50_ttft(&self) -> Option<u64> {
        percentile_u64(&self.ttft_ms, 0.5)
    }
    pub fn p50_tps(&self) -> Option<f64> {
        percentile_f64(&self.tps, 0.5)
    }
}

#[derive(Default)]
pub(crate) struct StatsBook {
    pub map: HashMap<String, StatAcc>,
    pub last_flush: i64,
    pub dirty: bool,
}

impl StatsBook {
    pub fn get(&self, m: &ModelRef) -> Option<&StatAcc> {
        self.map.get(&m.to_string())
    }

    /// `hard`: the model itself failed (server or network error, bad answer), not a rate limit or a key problem.
    pub fn record_error(&mut self, m: &ModelRef, now: i64, hard: bool) {
        let e = self.map.entry(m.to_string()).or_default();
        e.requests += 1;
        e.errors += 1;
        e.last_used = Some(now);
        if hard {
            e.recent_failures.push_back(now);
            while e.recent_failures.len() > DEMOTE_AFTER_FAILURES * 2 {
                e.recent_failures.pop_front();
            }
        }
        self.dirty = true;
    }

    pub fn record_ok(&mut self, m: &ModelRef, ttft_ms: u64, tps: Option<f64>, now: i64) {
        let e = self.map.entry(m.to_string()).or_default();
        e.requests += 1;
        e.last_used = Some(now);
        e.recent_failures.clear();
        e.ttft_ms.push_back(ttft_ms);
        while e.ttft_ms.len() > MAX_SAMPLES {
            e.ttft_ms.pop_front();
        }
        if let Some(t) = tps {
            e.tps.push_back(t);
            while e.tps.len() > MAX_SAMPLES {
                e.tps.pop_front();
            }
        }
        self.dirty = true;
    }

    /// A stream that started fine but broke later.
    pub fn record_mid_error(&mut self, m: &ModelRef, now: i64) {
        if let Some(e) = self.map.get_mut(&m.to_string()) {
            e.errors += 1;
            e.last_used = Some(now);
            self.dirty = true;
        }
    }

    pub fn to_vec(&self) -> Vec<ModelStats> {
        let mut v: Vec<ModelStats> = self
            .map
            .iter()
            .filter_map(|(k, a)| {
                let model: ModelRef = k.parse().ok()?;
                Some(ModelStats {
                    model: Some(model),
                    requests: a.requests,
                    errors: a.errors,
                    p50_ttft_ms: a.p50_ttft(),
                    p90_ttft_ms: percentile_u64(&a.ttft_ms, 0.9),
                    p50_tokens_per_sec: a.p50_tps(),
                    last_used: a.last_used,
                })
            })
            .collect();
        v.sort_by_key(|b| std::cmp::Reverse(b.requests));
        v
    }
}
