use std::path::PathBuf;

use pm_engine::{CreateSessionArgs, RunTeamArgs, SendArgs, SlashCommand};
use pm_types::*;

use super::{s, CmdResult, St};

async fn project_path(state: &St<'_>, project_id: Option<&str>) -> Option<PathBuf> {
    let id = project_id?;
    state.store.list_projects().await.ok()?.into_iter().find(|p| p.id == id).map(|p| p.path)
}

/// Working directory of a session: its own cwd, else its project folder.
async fn session_root(state: &St<'_>, session: &SessionMeta) -> Option<PathBuf> {
    if let Some(c) = &session.cwd {
        return Some(c.clone());
    }
    project_path(state, session.project_id.as_deref()).await
}

#[tauri::command]
pub async fn list_sessions(state: St<'_>, project_id: Option<String>, include_archived: bool) -> CmdResult<Vec<SessionMeta>> {
    state.store.list_sessions(project_id.as_deref(), include_archived).await.map_err(s)
}

#[tauri::command]
pub async fn create_session(state: St<'_>, mut args: CreateSessionArgs) -> CmdResult<SessionMeta> {
    if args.cwd.is_none() {
        args.cwd = project_path(&state, args.project_id.as_deref()).await.map(|p| p.display().to_string());
    }
    state.engine.create_session(args).await.map_err(s)
}

#[tauri::command]
pub async fn update_session(state: St<'_>, mut session: SessionMeta) -> CmdResult<SessionMeta> {
    session.updated_at = now_ms();
    state.store.upsert_session(&session).await.map_err(s)?;
    Ok(session)
}

#[tauri::command]
pub async fn delete_session(state: St<'_>, id: String) -> CmdResult<()> {
    state.engine.cancel_session(&id);
    state.store.delete_session(&id).await.map_err(s)
}

#[tauri::command]
pub async fn fork_session(state: St<'_>, session_id: String, message_id: String) -> CmdResult<SessionMeta> {
    state.engine.fork(&session_id, &message_id).await.map_err(s)
}

#[tauri::command]
pub async fn get_messages(state: St<'_>, session_id: String) -> CmdResult<Vec<Message>> {
    state.store.list_messages(&session_id).await.map_err(s)
}

#[tauri::command]
pub async fn search_messages(state: St<'_>, query: String) -> CmdResult<Vec<(SessionMeta, Message)>> {
    state.store.search_messages(&query, 50).await.map_err(s)
}

#[tauri::command]
pub async fn send_message(state: St<'_>, args: SendArgs) -> CmdResult<String> {
    state.engine.send(args).await.map_err(s)
}

#[tauri::command]
pub async fn edit_and_resend(state: St<'_>, session_id: String, message_id: String, text: String) -> CmdResult<String> {
    state.engine.edit_and_resend(&session_id, &message_id, &text).await.map_err(s)
}

#[tauri::command]
pub async fn regenerate(state: St<'_>, session_id: String, target: Option<RouteTarget>) -> CmdResult<String> {
    state.engine.regenerate(&session_id, target).await.map_err(s)
}

#[tauri::command]
pub async fn cancel_run(state: St<'_>, run_id: String) -> CmdResult<()> {
    state.engine.cancel(&run_id);
    state.permission.cancel_run(&run_id);
    Ok(())
}

#[tauri::command]
pub async fn respond_permission(state: St<'_>, request_id: String, decision: PermissionDecision) -> CmdResult<()> {
    state.permission.respond(&request_id, decision);
    Ok(())
}

#[tauri::command]
pub async fn set_mode(state: St<'_>, session_id: String, mode: AgentMode) -> CmdResult<()> {
    state.engine.set_mode(&session_id, mode).await.map_err(s)
}

#[tauri::command]
pub async fn run_team(state: St<'_>, args: RunTeamArgs) -> CmdResult<String> {
    state.engine.run_team(args).await.map_err(s)
}

#[tauri::command]
pub async fn list_slash_commands(state: St<'_>, project_id: Option<String>) -> CmdResult<Vec<SlashCommand>> {
    let cwd = project_path(&state, project_id.as_deref()).await;
    Ok(state.engine.slash_commands(cwd.as_deref()).await)
}

#[tauri::command]
pub async fn list_checkpoints(state: St<'_>, session_id: String) -> CmdResult<Vec<Checkpoint>> {
    state.store.list_checkpoints(&session_id).await.map_err(s)
}

async fn checkpoint_with_root(state: &St<'_>, checkpoint_id: &str) -> CmdResult<(Checkpoint, PathBuf)> {
    let cp = state
        .store
        .find_checkpoint(checkpoint_id)
        .await
        .map_err(s)?
        .ok_or_else(|| format!("checkpoint not found: {checkpoint_id}"))?;
    let session = state
        .store
        .get_session(&cp.session_id)
        .await
        .map_err(s)?
        .ok_or_else(|| format!("session not found: {}", cp.session_id))?;
    let root = session_root(state, &session).await.ok_or_else(|| "this session has no project folder".to_string())?;
    Ok((cp, root))
}

#[tauri::command]
pub async fn diff_checkpoint(state: St<'_>, checkpoint_id: String) -> CmdResult<CheckpointDiff> {
    let (cp, root) = checkpoint_with_root(&state, &checkpoint_id).await?;
    state.checkpointer.diff(&root, &cp).await.map_err(s)
}

#[tauri::command]
pub async fn restore_checkpoint(state: St<'_>, checkpoint_id: String, mode: RestoreMode) -> CmdResult<()> {
    let cp = state
        .store
        .find_checkpoint(&checkpoint_id)
        .await
        .map_err(s)?
        .ok_or_else(|| format!("checkpoint not found: {checkpoint_id}"))?;
    state.engine.restore_checkpoint(&checkpoint_id, &cp.session_id, mode).await.map_err(s)
}
