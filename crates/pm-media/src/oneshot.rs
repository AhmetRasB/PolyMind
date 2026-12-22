//! One-shot media calls for the voice conversation: a single speech or transcription request that is run right away
//! and returned to the caller. Unlike [`MediaHub::generate`] it creates no job, so nothing a user says or hears is
//! written to the Studio history; the files the provider wrote are removed by the caller (see [`remove_assets`]).

use std::time::Duration;

use pm_types::*;

use crate::{timeout_for, validate_request, MediaHub};

const ONESHOT_RETRY_WAIT: Duration = Duration::from_millis(800);

impl MediaHub {
    /// Runs `req` (one model, speech or transcription) once and returns its assets. One retry on a retryable error.
    pub async fn run_once(&self, req: MediaRequest) -> PmResult<Vec<MediaAsset>> {
        let kind = validate_request(&req)?;
        if !matches!(kind, MediaKind::Speech | MediaKind::Transcription) {
            return Err(PmError::Invalid("only speech and transcription can be run one-shot".into()));
        }
        if req.models.len() != 1 {
            return Err(PmError::Invalid("choose exactly one model".into()));
        }
        let model = req.models[0].clone();
        let provider = self.provider(&model.provider).ok_or_else(|| PmError::Invalid(format!("unknown media provider '{}'", model.provider)))?;
        let dir = self.out_dir.join("voice");
        let limit = timeout_for(kind).min(Duration::from_secs(90));
        // Studio jobs share the per-provider slots; do not wait behind a long video job forever.
        let _permit = match tokio::time::timeout(limit, self.semaphore(provider.id()).acquire_owned()).await {
            Ok(p) => p.map_err(|_| PmError::other("media queue closed"))?,
            Err(_) => return Err(PmError::other(format!("{model} is busy with other media jobs, try again shortly"))),
        };
        let mut attempt = 0;
        loop {
            let cancel = CancellationToken::new();
            let run = tokio::time::timeout(limit, provider.generate(&model.model, &req, &dir, cancel.clone())).await;
            let err = match run {
                Err(_) => {
                    cancel.cancel();
                    return Err(PmError::other(format!("{model} did not answer within {} seconds", limit.as_secs())));
                }
                Ok(Ok(assets)) => return Ok(assets),
                Ok(Err(e)) => e,
            };
            if !err.is_retryable() || attempt >= 1 {
                return Err(err.into());
            }
            attempt += 1;
            tokio::time::sleep(ONESHOT_RETRY_WAIT).await;
        }
    }
}

/// Deletes the files of assets returned by [`MediaHub::run_once`].
pub async fn remove_assets(assets: &[MediaAsset]) {
    for a in assets {
        if !a.path.is_empty() {
            let _ = tokio::fs::remove_file(&a.path).await;
        }
    }
}
