//! Who a model call is for. The engine wraps its calls in [`scope`]; the router stamps the context onto the
//! `UsageRecord` it writes for every attempt, so the usage page can group by session and by source.

use std::future::Future;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageCtx {
    pub session_id: Option<String>,
    /// "chat", "agent", "automation", ...
    pub source: String,
}

tokio::task_local! {
    static CURRENT: UsageCtx;
    static RUN_ID: String;
}

/// Run `fut` with `ctx` as the usage context (an outer scope wins: a nested call keeps the caller's context).
pub async fn scope<F: Future>(ctx: UsageCtx, fut: F) -> F::Output {
    if CURRENT.try_with(|_| ()).is_ok() {
        fut.await
    } else {
        CURRENT.scope(ctx, fut).await
    }
}

pub fn current() -> Option<UsageCtx> {
    CURRENT.try_with(|c| c.clone()).ok()
}

/// Run `fut` with `run_id` as the id of the agent run it belongs to (an outer scope wins). The router puts it on the
/// fallback events it emits, so the UI can attach them to the right run.
pub async fn run_scope<F: Future>(run_id: String, fut: F) -> F::Output {
    if RUN_ID.try_with(|_| ()).is_ok() {
        fut.await
    } else {
        RUN_ID.scope(run_id, fut).await
    }
}

pub fn current_run_id() -> Option<String> {
    RUN_ID.try_with(|r| r.clone()).ok()
}
