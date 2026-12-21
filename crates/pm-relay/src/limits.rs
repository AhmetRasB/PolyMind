//! In-memory sliding-window rate limiter. Counters never touch the database or the logs.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy)]
pub struct Rule<'a> {
    pub key: &'a str,
    pub limit: usize,
    pub window_secs: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Denied {
    /// Index of the first rule that refused.
    pub rule: usize,
    pub retry_after: u64,
}

#[derive(Default)]
pub struct RateLimiter {
    hits: Mutex<HashMap<String, VecDeque<i64>>>,
}

impl RateLimiter {
    /// Atomically check all rules and, only when every one passes, record one hit on each.
    pub fn try_acquire(&self, rules: &[Rule<'_>], now: i64) -> Result<(), Denied> {
        let mut map = self.hits.lock().unwrap_or_else(|p| p.into_inner());
        for (i, r) in rules.iter().enumerate() {
            if let Some(q) = map.get_mut(r.key) {
                while q.front().is_some_and(|t| *t <= now - r.window_secs) {
                    q.pop_front();
                }
                if q.len() >= r.limit {
                    let oldest = q.front().copied().unwrap_or(now);
                    let retry = (oldest + r.window_secs - now).max(1) as u64;
                    return Err(Denied { rule: i, retry_after: retry });
                }
            } else if r.limit == 0 {
                return Err(Denied { rule: i, retry_after: r.window_secs.max(1) as u64 });
            }
        }
        for r in rules {
            map.entry(r.key.to_string()).or_default().push_back(now);
        }
        Ok(())
    }

    /// Hits currently inside the window (for metrics).
    pub fn count(&self, key: &str, window_secs: i64, now: i64) -> usize {
        let map = self.hits.lock().unwrap_or_else(|p| p.into_inner());
        map.get(key).map(|q| q.iter().filter(|t| **t > now - window_secs).count()).unwrap_or(0)
    }

    /// Drop idle keys. Windows never exceed one day.
    pub fn gc(&self, now: i64) {
        let mut map = self.hits.lock().unwrap_or_else(|p| p.into_inner());
        map.retain(|_, q| {
            while q.front().is_some_and(|t| *t <= now - 86_400) {
                q.pop_front();
            }
            !q.is_empty()
        });
    }
}

/// Token bucket for frame rates.
#[derive(Debug, Clone)]
pub struct Bucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    last: std::time::Instant,
}

impl Bucket {
    pub fn new(rate: f64, burst: f64) -> Self {
        Self { rate, burst, tokens: burst, last: std::time::Instant::now() }
    }

    pub fn take(&mut self) -> bool {
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + dt * self.rate).min(self.burst);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_and_atomicity() {
        let l = RateLimiter::default();
        let rules = [Rule { key: "a", limit: 2, window_secs: 100 }, Rule { key: "b", limit: 1, window_secs: 100 }];
        assert!(l.try_acquire(&rules, 0).is_ok());
        // b is full now, so a must not be charged by the refused attempt
        assert_eq!(l.try_acquire(&rules, 1).unwrap_err().rule, 1);
        assert_eq!(l.count("a", 100, 1), 1);
        assert!(l.try_acquire(&[rules[0]], 2).is_ok());
        assert!(l.try_acquire(&[rules[0]], 3).is_err());
        assert!(l.try_acquire(&[rules[0]], 101).is_ok());
    }

    #[test]
    fn bucket_bursts_then_refuses() {
        let mut b = Bucket::new(1.0, 3.0);
        assert!(b.take() && b.take() && b.take());
        assert!(!b.take());
    }
}
