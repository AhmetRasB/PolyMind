use pm_types::Store;
use serde_json::{json, Value};

use super::{s, CmdResult, St};
use crate::settings::AppSettings;

#[tauri::command]
pub async fn get_settings(state: St<'_>) -> CmdResult<AppSettings> {
    Ok(state.settings.read().await.clone())
}

#[tauri::command]
pub async fn update_settings(state: St<'_>, settings: AppSettings) -> CmdResult<AppSettings> {
    let settings = settings.normalized();
    settings.save(state.store.as_ref() as &dyn Store).await.map_err(s)?;
    state.engine.update_config(settings.apply_to(state.engine.config()));
    *state.settings.write().await = settings.clone();
    Ok(settings)
}

#[tauri::command]
pub fn app_info(state: St<'_>) -> Value {
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "dataDir": state.data_dir.display().to_string(),
        "platform": std::env::consts::OS,
    })
}
