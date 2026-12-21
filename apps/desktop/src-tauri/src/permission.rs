//! UI-backed permission gate: waits for `respond` (the engine emits the permission events).

use std::collections::HashMap;
use std::sync::Mutex;

use pm_types::*;
use tokio::sync::oneshot;

struct Pending {
    run_id: String,
    tx: oneshot::Sender<PermissionDecision>,
}

pub struct UiPermissionGate {
    pending: Mutex<HashMap<String, Pending>>,
}

impl UiPermissionGate {
    pub fn new() -> Self {
        Self { pending: Mutex::new(HashMap::new()) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Pending>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Resolve a pending request with the user's decision. Unknown ids are ignored
    /// (the run may have been cancelled meanwhile).
    pub fn respond(&self, request_id: &str, decision: PermissionDecision) {
        let p = self.lock().remove(request_id);
        if let Some(p) = p {
            let _ = p.tx.send(decision);
        }
    }

    /// Deny every request still waiting for a cancelled run.
    pub fn cancel_run(&self, run_id: &str) {
        let ids: Vec<String> = self.lock().iter().filter(|(_, p)| p.run_id == run_id).map(|(k, _)| k.clone()).collect();
        for id in ids {
            self.respond(&id, PermissionDecision::Deny { reason: Some("run cancelled".into()) });
        }
    }

    pub fn cancel_all(&self) {
        let ids: Vec<String> = self.lock().keys().cloned().collect();
        for id in ids {
            self.respond(&id, PermissionDecision::Deny { reason: Some("application closing".into()) });
        }
    }
}

#[async_trait::async_trait]
impl PermissionGate for UiPermissionGate {
    async fn request(&self, req: PermissionRequest) -> PermissionDecision {
        let (tx, rx) = oneshot::channel();
        let id = req.id.clone();
        self.lock().insert(id.clone(), Pending { run_id: req.run_id.clone(), tx });
        match rx.await {
            Ok(d) => d,
            Err(_) => {
                self.lock().remove(&id);
                PermissionDecision::Deny { reason: Some("permission request dropped".into()) }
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

    #[tokio::test]
    async fn respond_allows() {
        let gate = Arc::new(UiPermissionGate::new());
        let g = gate.clone();
        let h = tokio::spawn(async move { g.request(req("r1", "run")).await });
        while gate.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        gate.respond("r1", PermissionDecision::AllowSession);
        assert_eq!(h.await.unwrap(), PermissionDecision::AllowSession);
    }

    #[tokio::test]
    async fn cancel_run_denies() {
        let gate = Arc::new(UiPermissionGate::new());
        let g = gate.clone();
        let h = tokio::spawn(async move { g.request(req("r2", "runX")).await });
        while gate.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        gate.cancel_run("runX");
        assert!(matches!(h.await.unwrap(), PermissionDecision::Deny { .. }));
    }
}
