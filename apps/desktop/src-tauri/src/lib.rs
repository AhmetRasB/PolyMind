//! Polymind desktop: Tauri shell around the loopback `pm-ui-server` server and the OpenClaw-based UI.
//!
//! The webview loads the UI from `http://127.0.0.1:<port>/#token=...`; there is no Tauri IPC surface for it
//! (the native folder dialog is reached through the `polymind.projects.pickFolder` gateway method).

mod runtime;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::path::BaseDirectory;
use tauri::webview::NewWindowResponse;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

/// Pages of the UI itself (our loopback server). Everything else belongs in the system browser.
fn is_internal(url: &tauri::Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1") | Some("localhost") | Some("[::1]") | Some("::1")) && matches!(url.scheme(), "http" | "https")
}

/// Hand a link to the system browser. Only web and mail links: never file:, javascript: or custom schemes.
fn open_external(app: &tauri::AppHandle, url: &tauri::Url) {
    if matches!(url.scheme(), "http" | "https" | "mailto") {
        if let Err(e) = app.opener().open_url(url.as_str(), None::<&str>) {
            tracing::warn!("could not open {} in the system browser: {e}", url.host_str().unwrap_or("link"));
        }
    }
}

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
            let nav_handle = handle.clone();
            let window_handle = handle.clone();
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.parse()?))
                // The webview shows an external (loopback) URL, so `target="_blank"` and off-site links would
                // otherwise do nothing: send them to the system browser instead.
                .on_navigation(move |u| {
                    if is_internal(u) {
                        true
                    } else {
                        open_external(&nav_handle, u);
                        false
                    }
                })
                .on_new_window(move |u, _features| {
                    if is_internal(&u) {
                        NewWindowResponse::Allow
                    } else {
                        open_external(&window_handle, &u);
                        NewWindowResponse::Deny
                    }
                })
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

#[cfg(test)]
mod tests {
    use super::is_internal;

    #[test]
    fn only_loopback_pages_stay_in_the_window() {
        for ok in ["http://127.0.0.1:17890/#token=x", "http://localhost:5173/chat", "http://[::1]:1/"] {
            assert!(is_internal(&ok.parse().unwrap()), "{ok}");
        }
        for out in ["https://console.groq.com/keys", "http://127.0.0.1.evil.example/", "file:///etc/passwd", "https://localhost.evil.example/"] {
            assert!(!is_internal(&out.parse().unwrap()), "{out}");
        }
    }
}
