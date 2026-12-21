//! Polymind desktop: Tauri shell around the loopback `pm-ui-server` server and the OpenClaw-based UI.
//!
//! The webview loads the UI from `http://127.0.0.1:<port>/#token=...`; there is no Tauri IPC surface for it
//! (the native folder dialog is reached through the `polymind.projects.pickFolder` gateway method).

mod runtime;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::path::BaseDirectory;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,polymind_desktop_lib=debug"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

/// Bundled UI (`resources/ui`), or the workspace build output when running from a checkout.
fn ui_dir(app: &tauri::AppHandle) -> PathBuf {
    if let Ok(p) = app.path().resolve("ui", BaseDirectory::Resource) {
        if p.join("index.html").is_file() {
            return p;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ui/dist/control-ui")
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
            let core = tauri::async_runtime::block_on(runtime::start(handle.clone(), &data_dir, ui_dir(&handle)))
                .map_err(|e| Box::<dyn std::error::Error>::from(e.to_string()))?;
            let url = core.server.url_with_token();
            tracing::info!("Polymind UI server on {}", core.server.url());
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.parse()?))
                .title("Polymind")
                .inner_size(1360.0, 880.0)
                .min_inner_size(900.0, 600.0)
                .build()?;
            app.manage(Arc::new(core));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Polymind");

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(core) = handle.try_state::<Arc<runtime::Core>>() {
                let core: Arc<runtime::Core> = core.inner().clone();
                tauri::async_runtime::block_on(async move {
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), core.shutdown()).await;
                });
            }
        }
    });
}
