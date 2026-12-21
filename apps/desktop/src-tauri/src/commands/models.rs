use pm_providers::{detect_cli, ollama_pull};
use pm_types::*;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::{s, CmdResult, St};

#[tauri::command]
pub async fn list_models(state: St<'_>) -> CmdResult<Vec<ModelInfo>> {
    Ok(state.router.list_models().await)
}

#[tauri::command]
pub async fn refresh_models(state: St<'_>) -> CmdResult<Vec<ModelInfo>> {
    state.router.refresh().await.map_err(s)?;
    Ok(state.router.list_models().await)
}

#[tauri::command]
pub async fn model_stats(state: St<'_>) -> CmdResult<Vec<ModelStats>> {
    Ok(state.router.model_stats().await)
}

#[tauri::command]
pub async fn list_providers(state: St<'_>) -> CmdResult<Vec<ProviderStatus>> {
    Ok(state.router.list_providers().await)
}

#[tauri::command]
pub async fn set_provider_enabled(state: St<'_>, provider_id: String, enabled: bool) -> CmdResult<()> {
    state.router.set_provider_enabled(&provider_id, enabled).await.map_err(s)
}

#[tauri::command]
pub async fn add_provider_key(state: St<'_>, provider_id: String, label: String, key: String) -> CmdResult<KeyInfo> {
    state.router.add_key(&provider_id, &label, &key).await.map_err(s)
}

#[tauri::command]
pub async fn remove_provider_key(state: St<'_>, provider_id: String, label: String) -> CmdResult<()> {
    state.router.remove_key(&provider_id, &label).await.map_err(s)
}

#[tauri::command]
pub async fn set_key_priority(state: St<'_>, provider_id: String, label: String, priority: i32) -> CmdResult<()> {
    state.router.set_key_priority(&provider_id, &label, priority).await.map_err(s)
}

#[tauri::command]
pub async fn test_provider(state: St<'_>, provider_id: String) -> CmdResult<ProviderStatus> {
    state.router.test_provider(&provider_id).await.map_err(s)
}

#[tauri::command]
pub async fn save_custom_provider(state: St<'_>, config: ProviderConfig) -> CmdResult<()> {
    state.router.save_custom_provider(config).await.map_err(s)
}

#[tauri::command]
pub async fn delete_custom_provider(state: St<'_>, provider_id: String) -> CmdResult<()> {
    state.router.delete_custom_provider(&provider_id).await.map_err(s)
}

#[tauri::command]
pub async fn list_presets(state: St<'_>) -> CmdResult<Vec<Preset>> {
    state.router.list_presets().await.map_err(s)
}

#[tauri::command]
pub async fn save_preset(state: St<'_>, preset: Preset) -> CmdResult<Preset> {
    state.router.save_preset(preset).await.map_err(s)
}

#[tauri::command]
pub async fn delete_preset(state: St<'_>, slug: String) -> CmdResult<()> {
    state.router.delete_preset(&slug).await.map_err(s)
}

#[tauri::command]
pub async fn detect_local_runtimes(state: St<'_>) -> CmdResult<Vec<pm_router::LocalRuntime>> {
    Ok(state.router.detect_local_runtimes().await)
}

/// Pull a model into a local runtime (Ollama). Progress arrives as
/// `Status { topic: "pull", payload: { model, line } }` events.
#[tauri::command]
pub async fn pull_local_model(state: St<'_>, runtime_id: String, model: String) -> CmdResult<()> {
    if runtime_id != "ollama" {
        return Err(format!("pulling models is only supported for Ollama (got '{runtime_id}')"));
    }
    let runtimes = state.router.detect_local_runtimes().await;
    let base = runtimes
        .into_iter()
        .find(|r| r.id == "ollama")
        .map(|r| r.base_url)
        .unwrap_or_else(|| "http://localhost:11434".to_string());
    let events = state.events.clone();
    let m = model.clone();
    let res = ollama_pull(
        &base,
        &model,
        {
            let events = events.clone();
            move |line| {
                events.emit(AgentEvent::Status { topic: "pull".into(), payload: serde_json::json!({ "model": m, "line": line }) });
            }
        },
        CancellationToken::new(),
    )
    .await;
    // Refresh the model list so the new model shows up.
    let router = state.router.clone();
    tauri::async_runtime::spawn(async move {
        let _ = router.refresh().await;
    });
    res.map_err(s)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliBridge {
    id: String,
    command: String,
    installed: bool,
    logged_in: Option<bool>,
    version: Option<String>,
}

#[tauri::command]
pub async fn detect_cli_bridges() -> CmdResult<Vec<CliBridge>> {
    let mut out = Vec::new();
    for id in ["claude", "codex", "gemini"] {
        let info = detect_cli(id, id).await;
        out.push(CliBridge {
            id: info.id,
            command: info.command,
            installed: info.installed,
            logged_in: info.logged_in,
            version: info.version,
        });
    }
    Ok(out)
}

#[tauri::command]
pub async fn usage_summary(state: St<'_>, query: UsageQuery) -> CmdResult<UsageSummary> {
    state.store.usage_summary(&query).await.map_err(s)
}

#[tauri::command]
pub async fn recent_usage(state: St<'_>, limit: usize) -> CmdResult<Vec<UsageRecord>> {
    state.store.recent_usage(limit.min(1000)).await.map_err(s)
}
