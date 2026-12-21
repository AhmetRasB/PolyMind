use pm_types::*;

use super::{s, CmdResult, St};

#[tauri::command]
pub async fn list_agents(state: St<'_>) -> CmdResult<Vec<AgentProfile>> {
    state.store.list_agents().await.map_err(s)
}

#[tauri::command]
pub async fn save_agent(state: St<'_>, mut agent: AgentProfile) -> CmdResult<AgentProfile> {
    agent.handle = agent.handle.trim().trim_start_matches('@').to_lowercase().replace(char::is_whitespace, "-");
    if agent.handle.is_empty() {
        return Err("agent handle must not be empty".into());
    }
    if agent.id.trim().is_empty() {
        agent.id = new_id();
    }
    let others = state.store.list_agents().await.map_err(s)?;
    if others.iter().any(|a| a.id != agent.id && a.handle == agent.handle) {
        return Err(format!("handle @{} is already used by another agent", agent.handle));
    }
    state.store.upsert_agent(&agent).await.map_err(s)?;
    Ok(agent)
}

#[tauri::command]
pub async fn delete_agent(state: St<'_>, id: String) -> CmdResult<()> {
    state.store.delete_agent(&id).await.map_err(s)
}

#[tauri::command]
pub async fn list_skills(state: St<'_>, project_id: Option<String>) -> CmdResult<Vec<pm_engine::Skill>> {
    let cwd = match project_id {
        Some(id) => state.store.list_projects().await.map_err(s)?.into_iter().find(|p| p.id == id).map(|p| p.path),
        None => None,
    };
    Ok(state.engine.skills(cwd.as_deref()).await)
}
