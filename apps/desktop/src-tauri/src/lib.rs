//! Polymind desktop: Tauri shell around the loopback `pm-ui-server` server and the OpenClaw-based UI.
//!
//! The webview loads the UI from `http://127.0.0.1:<port>/#token=...`; there is no Tauri IPC surface for it
//! (the native folder dialog is reached through the `polymind.projects.pickFolder` gateway method).

mod runtime;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::path::BaseDirectory;
use tauri::webview::NewWindowResponse;
use std::sync::Mutex;

use tauri::menu::{Menu, MenuItem, Submenu};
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
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,polymind_desktop_lib=debug"));
    // The log layer feeds the in-app Logs and Debug pages (secrets are scrubbed before storage).
    let _ = tracing_subscriber::registry().with(filter).with(tracing_subscriber::fmt::layer()).with(pm_ui_server::log_layer()).try_init();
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

const ZOOM_MIN: f64 = 0.5;
const ZOOM_MAX: f64 = 3.0;

/// Next zoom level for a menu action ("in", "out", "reset"): steps of 10 %, clamped, rounded so repeated steps do not drift.
fn next_zoom(current: f64, action: &str) -> f64 {
    let v = match action {
        "in" => current + 0.1,
        "out" => current - 0.1,
        _ => 1.0,
    };
    ((v.clamp(ZOOM_MIN, ZOOM_MAX)) * 100.0).round() / 100.0
}

fn zoom_file(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("zoom"))
}

fn load_zoom(app: &tauri::AppHandle) -> f64 {
    zoom_file(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| t.trim().parse::<f64>().ok())
        .map(|z| z.clamp(ZOOM_MIN, ZOOM_MAX))
        .unwrap_or(1.0)
}

pub(crate) fn apply_zoom(app: &tauri::AppHandle, action: &str) {
    let state = app.state::<Mutex<f64>>();
    let z = {
        let mut g = state.lock().unwrap();
        *g = next_zoom(*g, action);
        *g
    };
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_zoom(z);
    }
    if let Some(p) = zoom_file(app) {
        let _ = std::fs::write(p, z.to_string());
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_tracing();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .on_menu_event(|app, event| match event.id().as_ref() {
            "zoom-in" => apply_zoom(app, "in"),
            "zoom-out" => apply_zoom(app, "out"),
            "zoom-reset" => apply_zoom(app, "reset"),
            _ => {}
        })
        .setup(|app| {
            let handle = app.handle().clone();
            // Zoom (Cmd/Ctrl + / - / 0): an extra menu next to the standard ones; the level is remembered.
            let zoom_menu = Submenu::with_items(
                &handle,
                "Zoom",
                true,
                &[
                    &MenuItem::with_id(&handle, "zoom-in", "Zoom In", true, Some("CmdOrCtrl+="))?,
                    &MenuItem::with_id(&handle, "zoom-out", "Zoom Out", true, Some("CmdOrCtrl+-"))?,
                    &MenuItem::with_id(&handle, "zoom-reset", "Actual Size", true, Some("CmdOrCtrl+0"))?,
                ],
            )?;
            let menu = Menu::default(&handle)?;
            menu.append(&zoom_menu)?;
            app.set_menu(menu)?;
            app.manage(Mutex::new(load_zoom(&handle)));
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
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_zoom(*app.state::<Mutex<f64>>().lock().unwrap());
            }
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
    use super::{is_internal, next_zoom};

    #[test]
    fn zoom_steps_are_clamped_and_do_not_drift() {
        let mut z = 1.0;
        for _ in 0..3 {
            z = next_zoom(z, "in");
        }
        assert_eq!(z, 1.3);
        for _ in 0..3 {
            z = next_zoom(z, "out");
        }
        assert_eq!(z, 1.0);
        assert_eq!(next_zoom(0.5, "out"), 0.5);
        assert_eq!(next_zoom(3.0, "in"), 3.0);
        assert_eq!(next_zoom(2.2, "reset"), 1.0);
    }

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
