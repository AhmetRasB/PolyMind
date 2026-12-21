//! Polymind desktop: Tauri composition root.

mod commands;
mod permission;
mod settings;
mod state;

use std::sync::Arc;

use pm_types::EventSink;
use tauri::{Emitter, Manager};

pub use state::AppState;

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,polymind_desktop_lib=debug"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_tracing();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let data_dir = app.path().app_data_dir()?;
            let events = EventSink::new(move |e| {
                let _ = handle.emit("agent-event", e);
            });
            let state = tauri::async_runtime::block_on(AppState::build(data_dir, events))
                .map_err(|e| Box::<dyn std::error::Error>::from(e.to_string()))?;
            state.start_background();
            app.manage(state);
            Ok(())
        })
        .invoke_handler(commands::handler())
        .build(tauri::generate_context!())
        .expect("error while building Polymind");

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(state) = handle.try_state::<Arc<AppState>>() {
                let state: Arc<AppState> = state.inner().clone();
                tauri::async_runtime::block_on(async move {
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), state.shutdown()).await;
                });
            }
        }
    });
}
