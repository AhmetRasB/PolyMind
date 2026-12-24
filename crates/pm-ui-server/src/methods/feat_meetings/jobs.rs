//! Summary jobs, for Studio (S2-155). A transcription is a media job and Studio lists those itself; a summary runs
//! through the chat models, so its job is kept here: which meeting, which model, how it ended. No text of the meeting
//! is in it. `polymind.meetings.jobs` answers with the fields of a media job.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{load, rec};
use crate::ctx::UiCtx;
use crate::wire::{now, p_u64, RpcError, RpcResult};

const KV_JOB: &str = "meetings/summary-job/";
/// Older jobs than these are forgotten.
const MAX_JOBS: usize = 100;
/// The text a media job gets in the same case (Studio knows it).
const INTERRUPTED: &str = "interrupted (the app was closed while this job was running)";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct SummaryJob {
    id: String,
    meeting_id: String,
    /// "running" | "succeeded" | "failed" | "cancelled"
    status: String,
    /// The model the user picked, then the one that answered. None while the automatic choice has not answered.
    model: Option<String>,
    error: Option<String>,
    error_code: Option<String>,
    created_at: i64,
    finished_at: Option<i64>,
}

impl SummaryJob {
    pub(super) async fn start(ctx: &UiCtx, meeting_id: &str, model: Option<&str>) -> Self {
        let model = model.map(str::trim).filter(|m| !m.is_empty() && *m != "auto").map(str::to_string);
        let job = Self { id: pm_types::new_id(), meeting_id: meeting_id.into(), status: "running".into(), model, created_at: now(), ..Default::default() };
        job.save(ctx).await;
        for old in stored(ctx).await.into_iter().skip(MAX_JOBS) {
            old.forget(ctx).await;
        }
        job
    }

    pub(super) async fn succeeded(&mut self, ctx: &UiCtx, model: Option<String>) {
        self.model = model.or(self.model.take());
        self.end(ctx, "succeeded", None).await;
    }

    pub(super) async fn cancelled(&mut self, ctx: &UiCtx) {
        self.end(ctx, "cancelled", None).await;
    }

    pub(super) async fn failed(&mut self, ctx: &UiCtx, e: &RpcError) {
        self.end(ctx, "failed", Some(e)).await;
    }

    async fn end(&mut self, ctx: &UiCtx, status: &str, e: Option<&RpcError>) {
        self.status = status.into();
        self.error = e.map(|e| e.message.clone());
        self.error_code = e.map(|e| e.details.as_ref().and_then(|d| d.get("code")).and_then(Value::as_str).unwrap_or(&e.code).to_string());
        self.finished_at = Some(now());
        self.save(ctx).await;
    }

    fn key(&self) -> String {
        format!("{KV_JOB}{}", self.id)
    }

    /// The list is only for looking: a job that cannot be saved does not stop the summary.
    async fn save(&self, ctx: &UiCtx) {
        let v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Err(e) = ctx.deps.store.kv_set(&self.key(), &v).await {
            tracing::warn!("cannot save a summary job: {e}");
        }
    }

    async fn forget(&self, ctx: &UiCtx) {
        let _ = ctx.deps.store.kv_delete(&self.key()).await;
    }

    /// A job still "running" in the store although no summary of its meeting runs was left by a closed app.
    fn settle(&mut self) {
        self.status = "failed".into();
        self.error = Some(INTERRUPTED.into());
        self.error_code = Some("SUMMARY_INTERRUPTED".into());
    }
}

/// All stored jobs, newest first.
async fn stored(ctx: &UiCtx) -> Vec<SummaryJob> {
    let rows = ctx.deps.store.kv_list(KV_JOB).await.unwrap_or_default();
    let mut jobs: Vec<SummaryJob> = rows.into_iter().filter_map(|(_, v)| serde_json::from_value(v).ok()).collect();
    jobs.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
    jobs
}

/// The jobs of a deleted meeting go with it.
pub(super) async fn forget_meeting(ctx: &UiCtx, meeting_id: &str) {
    for j in stored(ctx).await.into_iter().filter(|j| j.meeting_id == meeting_id) {
        j.forget(ctx).await;
    }
}

/// `polymind.meetings.jobs {limit?}`: the summary jobs, newest first.
pub(super) async fn list(ctx: &UiCtx, p: &Value) -> RpcResult {
    let limit = p_u64(p, "limit").unwrap_or(60).clamp(1, MAX_JOBS as u64) as usize;
    let rec = rec::recorder(ctx);
    // Asked before and after the read, so a summary that starts or ends meanwhile is not called interrupted.
    let before = rec.running_summaries();
    let jobs = stored(ctx).await;
    let mut running = rec.running_summaries();
    running.extend(before);
    let mut titles: HashMap<String, Option<String>> = HashMap::new();
    let mut out = vec![];
    for mut j in jobs {
        if out.len() == limit {
            break;
        }
        if !titles.contains_key(&j.meeting_id) {
            let title = match load(ctx, &j.meeting_id).await {
                Ok(m) => Some(m.title),
                Err(_) => None,
            };
            titles.insert(j.meeting_id.clone(), title);
        }
        // a summary that was still running when its meeting was deleted
        let Some(Some(title)) = titles.get(&j.meeting_id) else {
            j.forget(ctx).await;
            continue;
        };
        // One summary per meeting runs at a time, and it is the newest: an older one was left behind.
        if j.status == "running" && !running.remove(&j.meeting_id) {
            j.settle();
        }
        out.push(json!({
            "id": j.id, "meetingId": j.meeting_id, "kind": "summary", "prompt": title, "model": j.model, "status": j.status,
            "progress": null, "assets": [], "error": j.error, "errorCode": j.error_code, "createdAt": j.created_at, "finishedAt": j.finished_at,
        }));
    }
    Ok(json!({ "jobs": out }))
}
