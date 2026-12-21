//! `PermissionGate` backed by the OpenClaw approval flow.
//!
//! The engine emits `AgentEvent::PermissionRequested` itself (the hub turns it into
//! `exec.approval.requested` / `plugin.approval.requested`) and then awaits [`PermissionGate::request`].
//! `approval.resolve` answers through [`UiPermissionGate::respond`].

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const EARLY_TTL: Duration = Duration::from_secs(30);
const EARLY_MAX: usize = 64;

use pm_types::*;
use tokio::sync::oneshot;

enum Slot {
    Waiting { run_id: String, session_id: String, tx: oneshot::Sender<PermissionDecision> },
    /// The user answered before the engine reached `request` (event-to-await race). Bounded, short-lived.
    Early(PermissionDecision, Instant),
}

/// Decision requested by the UI (`allow-once` | `allow-always` | `deny`).
pub fn decision_from_wire(decision: &str, note: Option<&str>) -> Option<PermissionDecision> {
    match decision {
        "allow-once" => Some(PermissionDecision::Allow),
        "allow-always" => Some(PermissionDecision::AllowSession),
        "deny" => Some(PermissionDecision::Deny { reason: note.map(str::to_string).filter(|s| !s.is_empty()) }),
        _ => None,
    }
}

pub struct UiPermissionGate {
    slots: Mutex<HashMap<String, Slot>>,
    ttl: Duration,
}

impl Default for UiPermissionGate {
    fn default() -> Self {
        Self::new()
    }
}

impl UiPermissionGate {
    pub fn new() -> Self {
        Self::with_ttl(Duration::from_secs(6 * 3600))
    }

    /// Requests not answered within `ttl` are denied ("approval expired").
    pub fn with_ttl(ttl: Duration) -> Self {
        Self { slots: Mutex::new(HashMap::new()), ttl }
    }

    pub fn ttl_ms(&self) -> i64 {
        self.ttl.as_millis() as i64
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Slot>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Resolve a pending request. Returns false when the id is unknown (already resolved / expired / never seen).
    pub fn respond(&self, request_id: &str, decision: PermissionDecision) -> bool {
        let slot = self.lock().remove(request_id);
        match slot {
            Some(Slot::Waiting { tx, .. }) => {
                let _ = tx.send(decision);
                true
            }
            Some(Slot::Early(..)) | None => false,
        }
    }

    /// Like [`respond`], but remembers the decision when the engine has not called `request` yet.
    pub fn respond_or_remember(&self, request_id: &str, decision: PermissionDecision) {
        let mut g = self.lock();
        match g.remove(request_id) {
            Some(Slot::Waiting { tx, .. }) => {
                let _ = tx.send(decision);
            }
            _ => {
                g.retain(|_, s| !matches!(s, Slot::Early(_, t) if t.elapsed() > EARLY_TTL));
                let early = g.values().filter(|s| matches!(s, Slot::Early(..))).count();
                if early < EARLY_MAX {
                    g.insert(request_id.to_string(), Slot::Early(decision, Instant::now()));
                }
            }
        }
    }

    pub fn is_pending(&self, request_id: &str) -> bool {
        matches!(self.lock().get(request_id), Some(Slot::Waiting { .. }))
    }

    pub fn pending_ids(&self) -> Vec<String> {
        self.lock().iter().filter(|(_, s)| matches!(s, Slot::Waiting { .. })).map(|(k, _)| k.clone()).collect()
    }

    /// Deny every request still waiting for `run_id`.
    pub fn cancel_run(&self, run_id: &str) {
        let ids: Vec<String> = self
            .lock()
            .iter()
            .filter(|(_, s)| matches!(s, Slot::Waiting { run_id: r, .. } if r == run_id))
            .map(|(k, _)| k.clone())
            .collect();
        for id in ids {
            self.respond(&id, PermissionDecision::Deny { reason: Some("run cancelled".into()) });
        }
    }

    /// Deny every request still waiting for `session_id`.
    pub fn cancel_all_for_session(&self, session_id: &str) {
        let ids: Vec<String> = self
            .lock()
            .iter()
            .filter(|(_, s)| matches!(s, Slot::Waiting { session_id: r, .. } if r == session_id))
            .map(|(k, _)| k.clone())
            .collect();
        for id in ids {
            self.respond(&id, PermissionDecision::Deny { reason: Some("run cancelled".into()) });
        }
    }

    pub fn cancel_all(&self) {
        for id in self.pending_ids() {
            self.respond(&id, PermissionDecision::Deny { reason: Some("application closing".into()) });
        }
    }
}

#[async_trait::async_trait]
impl PermissionGate for UiPermissionGate {
    async fn request(&self, req: PermissionRequest) -> PermissionDecision {
        let (tx, rx) = oneshot::channel();
        let id = req.id.clone();
        {
            let mut g = self.lock();
            if let Some(Slot::Early(d, t)) = g.remove(&id) {
                if t.elapsed() <= EARLY_TTL {
                    return d;
                }
            }
            g.insert(id.clone(), Slot::Waiting { run_id: req.run_id.clone(), session_id: req.session_id.clone(), tx });
        }
        match tokio::time::timeout(self.ttl, rx).await {
            Ok(Ok(d)) => d,
            Ok(Err(_)) => {
                self.lock().remove(&id);
                PermissionDecision::Deny { reason: Some("permission request dropped".into()) }
            }
            Err(_) => {
                self.lock().remove(&id);
                PermissionDecision::Deny { reason: Some("approval expired".into()) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn req(id: &str, run: &str) -> PermissionRequest {
        PermissionRequest {
            id: id.into(),
            session_id: "s".into(),
            run_id: run.into(),
            tool: "bash".into(),
            input: serde_json::json!({}),
            risk: RiskLevel::Execute,
            summary: "x".into(),
            diff: None,
        }
    }

    #[test]
    fn wire_decisions() {
        assert_eq!(decision_from_wire("allow-once", None), Some(PermissionDecision::Allow));
        assert_eq!(decision_from_wire("allow-always", None), Some(PermissionDecision::AllowSession));
        assert_eq!(decision_from_wire("deny", Some("no")), Some(PermissionDecision::Deny { reason: Some("no".into()) }));
        assert_eq!(decision_from_wire("x", None), None);
    }

    #[tokio::test]
    async fn respond_resolves() {
        let gate = Arc::new(UiPermissionGate::new());
        let g = gate.clone();
        let h = tokio::spawn(async move { g.request(req("a", "r")).await });
        while !gate.is_pending("a") {
            tokio::task::yield_now().await;
        }
        assert!(gate.respond("a", PermissionDecision::AllowSession));
        assert_eq!(h.await.unwrap(), PermissionDecision::AllowSession);
        assert!(!gate.respond("a", PermissionDecision::Allow));
    }

    #[tokio::test]
    async fn early_answer_is_remembered() {
        let gate = UiPermissionGate::new();
        gate.respond_or_remember("b", PermissionDecision::Allow);
        assert_eq!(gate.request(req("b", "r")).await, PermissionDecision::Allow);
    }

    /// A client cannot pre-answer unlimited unknown ids: the memory of early answers is bounded.
    #[test]
    fn early_answers_are_bounded() {
        let gate = UiPermissionGate::new();
        for i in 0..(EARLY_MAX * 4) {
            gate.respond_or_remember(&format!("guess-{i}"), PermissionDecision::Allow);
        }
        let early = gate.lock().values().filter(|s| matches!(s, Slot::Early(..))).count();
        assert!(early <= EARLY_MAX, "{early}");
        // a decision that was never remembered does not authorise a later request with that id
        assert!(!gate.is_pending("guess-1000"));
    }

    #[tokio::test]
    async fn expires_and_cancels() {
        let gate = Arc::new(UiPermissionGate::with_ttl(Duration::from_millis(30)));
        let d = gate.request(req("c", "r")).await;
        assert!(matches!(d, PermissionDecision::Deny { reason: Some(r) } if r.contains("expired")));
        let gate = Arc::new(UiPermissionGate::new());
        let g = gate.clone();
        let h = tokio::spawn(async move { g.request(req("d", "runX")).await });
        while !gate.is_pending("d") {
            tokio::task::yield_now().await;
        }
        gate.cancel_run("runX");
        assert!(matches!(h.await.unwrap(), PermissionDecision::Deny { .. }));
    }
}
