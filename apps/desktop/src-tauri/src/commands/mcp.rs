use std::collections::BTreeMap;

use pm_mcp::McpManager;
use pm_types::*;

use super::{s, CmdResult, St};

#[tauri::command]
pub async fn list_mcp_servers(state: St<'_>) -> CmdResult<Vec<McpServerStatus>> {
    Ok(state.mcp.list().await)
}

#[tauri::command]
pub async fn save_mcp_server(state: St<'_>, config: McpServerConfig) -> CmdResult<McpServerStatus> {
    state.mcp.save(config).await.map_err(s)
}

#[tauri::command]
pub async fn delete_mcp_server(state: St<'_>, name: String) -> CmdResult<()> {
    state.mcp.delete(&name).await.map_err(s)
}

#[tauri::command]
pub async fn set_mcp_server_enabled(state: St<'_>, name: String, enabled: bool) -> CmdResult<()> {
    state.mcp.set_enabled(&name, enabled).await.map_err(s)
}

#[tauri::command]
pub async fn restart_mcp_server(state: St<'_>, name: String) -> CmdResult<McpServerStatus> {
    state.mcp.restart(&name).await.map_err(s)
}

#[tauri::command]
pub fn mcp_catalog() -> Vec<McpCatalogEntry> {
    McpManager::catalog()
}

#[tauri::command]
pub async fn install_mcp_from_catalog(state: St<'_>, catalog_id: String, params: BTreeMap<String, String>) -> CmdResult<McpServerStatus> {
    state.mcp.install_from_catalog(&catalog_id, params).await.map_err(s)
}

#[tauri::command]
pub async fn import_mcp_json(state: St<'_>, json: String) -> CmdResult<Vec<McpServerStatus>> {
    state.mcp.import_json(&json).await.map_err(s)
}
