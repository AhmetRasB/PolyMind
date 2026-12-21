//! Tauri commands. One per function of `apps/desktop/src/lib/api.ts`, same snake_case name.

use std::sync::Arc;

use crate::state::AppState;

mod agents;
mod app;
mod gateway;
mod mcp;
mod media;
mod models;
mod projects;
mod sessions;

pub type St<'a> = tauri::State<'a, Arc<AppState>>;
pub type CmdResult<T> = Result<T, String>;

pub(crate) fn s<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

pub fn handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        app::get_settings,
        app::update_settings,
        app::app_info,
        projects::list_projects,
        projects::add_project,
        projects::remove_project,
        projects::list_files,
        sessions::list_sessions,
        sessions::create_session,
        sessions::update_session,
        sessions::delete_session,
        sessions::fork_session,
        sessions::get_messages,
        sessions::search_messages,
        sessions::send_message,
        sessions::edit_and_resend,
        sessions::regenerate,
        sessions::cancel_run,
        sessions::respond_permission,
        sessions::set_mode,
        sessions::run_team,
        sessions::list_slash_commands,
        sessions::list_checkpoints,
        sessions::diff_checkpoint,
        sessions::restore_checkpoint,
        models::list_models,
        models::refresh_models,
        models::model_stats,
        models::list_providers,
        models::set_provider_enabled,
        models::add_provider_key,
        models::remove_provider_key,
        models::set_key_priority,
        models::test_provider,
        models::save_custom_provider,
        models::delete_custom_provider,
        models::list_presets,
        models::save_preset,
        models::delete_preset,
        models::detect_local_runtimes,
        models::pull_local_model,
        models::detect_cli_bridges,
        models::usage_summary,
        models::recent_usage,
        agents::list_agents,
        agents::save_agent,
        agents::delete_agent,
        agents::list_skills,
        mcp::list_mcp_servers,
        mcp::save_mcp_server,
        mcp::delete_mcp_server,
        mcp::set_mcp_server_enabled,
        mcp::restart_mcp_server,
        mcp::mcp_catalog,
        mcp::install_mcp_from_catalog,
        mcp::import_mcp_json,
        media::list_media_models,
        media::generate_media,
        media::list_media_jobs,
        media::cancel_media_job,
        gateway::gateway_status,
        gateway::save_gateway_config,
        gateway::get_gateway_config,
        gateway::list_channels,
        gateway::save_channel,
        gateway::delete_channel,
        gateway::approve_pairing,
        gateway::list_automations,
        gateway::save_automation,
        gateway::delete_automation,
        gateway::run_automation_now,
    ]
}
