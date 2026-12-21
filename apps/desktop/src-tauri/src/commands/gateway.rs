use pm_types::*;

use super::{s, CmdResult, St};

#[tauri::command]
pub async fn gateway_status(state: St<'_>) -> CmdResult<GatewayStatus> {
    Ok(state.gateway.status().await)
}

/// Persist the config and (re)start or stop the HTTP server accordingly.
#[tauri::command]
pub async fn save_gateway_config(state: St<'_>, config: GatewayConfig) -> CmdResult<GatewayStatus> {
    state.gateway.start(config, Some(state.mcp_service())).await.map_err(s)
}

#[tauri::command]
pub async fn get_gateway_config(state: St<'_>) -> CmdResult<GatewayConfig> {
    Ok(state.gateway.config().await)
}

#[tauri::command]
pub async fn list_channels(state: St<'_>) -> CmdResult<Vec<ChannelStatus>> {
    Ok(state.gateway.list_channels().await)
}

#[tauri::command]
pub async fn save_channel(state: St<'_>, config: ChannelConfig, secret: Option<String>) -> CmdResult<ChannelStatus> {
    state.gateway.save_channel(config, secret).await.map_err(s)
}

#[tauri::command]
pub async fn delete_channel(state: St<'_>, id: String) -> CmdResult<()> {
    state.gateway.delete_channel(&id).await.map_err(s)
}

#[tauri::command]
pub async fn approve_pairing(state: St<'_>, channel_id: String, code: String) -> CmdResult<()> {
    state.gateway.approve_pairing(&channel_id, &code).await.map_err(s)
}

#[tauri::command]
pub async fn list_automations(state: St<'_>) -> CmdResult<Vec<Automation>> {
    Ok(state.gateway.list_automations().await)
}

#[tauri::command]
pub async fn save_automation(state: St<'_>, automation: Automation) -> CmdResult<Automation> {
    state.gateway.save_automation(automation).await.map_err(s)
}

#[tauri::command]
pub async fn delete_automation(state: St<'_>, id: String) -> CmdResult<()> {
    state.gateway.delete_automation(&id).await.map_err(s)
}

#[tauri::command]
pub async fn run_automation_now(state: St<'_>, id: String) -> CmdResult<String> {
    state.gateway.run_automation_now(&id).await.map_err(s)
}
