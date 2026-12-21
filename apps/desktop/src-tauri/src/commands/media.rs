use pm_types::*;

use super::{s, CmdResult, St};

#[tauri::command]
pub async fn list_media_models(state: St<'_>) -> CmdResult<Vec<MediaModelInfo>> {
    Ok(state.media.list_models().await)
}

#[tauri::command]
pub async fn generate_media(state: St<'_>, request: MediaRequest) -> CmdResult<Vec<MediaJob>> {
    state.media.generate(request).await.map_err(s)
}

#[tauri::command]
pub async fn list_media_jobs(state: St<'_>, limit: usize) -> CmdResult<Vec<MediaJob>> {
    Ok(state.media.list_jobs(limit).await)
}

#[tauri::command]
pub async fn cancel_media_job(state: St<'_>, job_id: String) -> CmdResult<()> {
    state.media.cancel(&job_id);
    Ok(())
}
