//! Polymind desktop: Tauri shell around the loopback `pm-ui-server` server and the OpenClaw-based UI.
//!
//! The webview loads the UI from `http://127.0.0.1:<port>/#token=...`; there is no Tauri IPC surface for it
//! (the native folder dialog is reached through the `polymind.projects.pickFolder` gateway method).

mod instance;
mod menu;
mod power;
mod qa_link;
mod runtime;
mod window_size;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::path::BaseDirectory;
use tauri::webview::NewWindowResponse;
use std::sync::Mutex;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::webview::DownloadEvent;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_opener::OpenerExt;

/// Pages of the UI itself (our loopback server). Everything else belongs in the system browser.
fn is_internal(url: &tauri::Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1") | Some("localhost") | Some("[::1]") | Some("::1")) && matches!(url.scheme(), "http" | "https")
}

/// A popup for the UI itself (same loopback port). Popups are never iframes, so other loopback ports (the local API,
/// a dev server the agent started) go to the system browser like any other site instead of a bare in-app window.
fn is_same_app(url: &tauri::Url, app_url: &tauri::Url) -> bool {
    is_internal(url) && url.port_or_known_default() == app_url.port_or_known_default()
}

/// Where each running download is being written. WebKit (macOS) reports a finished download without its path, so the
/// destination picked when it started is remembered by URL (first in, first out for repeated downloads of one URL).
#[derive(Default)]
struct DownloadPaths(Mutex<HashMap<String, Vec<PathBuf>>>);

impl DownloadPaths {
    fn started(&self, url: &str, destination: &Path) {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        m.entry(url.to_string()).or_default().push(destination.to_path_buf());
    }

    /// The file a finished download was written to: the path the webview reports, else the remembered one.
    fn finished(&self, url: &str, reported: Option<PathBuf>) -> Option<PathBuf> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let remembered = match m.get_mut(url) {
            Some(list) => {
                let first = (!list.is_empty()).then(|| list.remove(0));
                if list.is_empty() {
                    m.remove(url);
                }
                first
            }
            None => None,
        };
        reported.filter(|p| !p.as_os_str().is_empty()).or(remembered)
    }
}

/// The core could not start (database, missing UI bundle...): say why in a native dialog and quit when it is closed,
/// instead of the app vanishing without a word.
fn startup_failed(app: &tauri::AppHandle, labels: &menu::Labels, err: &anyhow::Error) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
    tracing::error!("Polymind could not start: {err:#}");
    let exit_handle = app.clone();
    app.dialog()
        .message(format!("{}\n\n{err:#}", labels.startup_failed))
        .title(app.package_info().name.clone())
        .kind(MessageDialogKind::Error)
        .show(move |_| exit_handle.exit(1));
}

/// In-document loads that never leave the app: `srcdoc` and blank iframes, blob previews (PDF), data images.
/// The navigation handler also sees iframe loads, so refusing these would leave those frames empty.
fn is_in_document(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "about" | "blob" | "data")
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
    let Some(state) = app.try_state::<Mutex<f64>>() else { return };
    // The file is written under the lock too: menu shortcuts and the UI's zoom buttons can race, and the last level
    // shown must be the one remembered.
    let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
    *g = next_zoom(*g, action);
    let z = *g;
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_zoom(z);
    }
    if let Some(p) = zoom_file(app) {
        let _ = std::fs::write(p, z.to_string());
    }
}

/// Bring the main window back (tray "Open", dock click).
fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Tray icon with Open / Quit. Created once; it is harmless when close-to-tray is off.
fn build_tray(app: &tauri::AppHandle, labels: &menu::Labels) -> tauri::Result<()> {
    let menu = Menu::with_items(
        app,
        &[&MenuItem::with_id(app, "tray-open", &labels.tray_open, true, None::<&str>)?, &MenuItem::with_id(app, "tray-quit", &labels.tray_quit, true, None::<&str>)?],
    )?;
    let mut b = TrayIconBuilder::with_id("main").tooltip("Polymind").menu(&menu).show_menu_on_left_click(true).on_menu_event(|app, event| match event.id().as_ref() {
        "tray-open" => show_main(app),
        "tray-quit" => app.exit(0),
        _ => {}
    });
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.build(app)?;
    Ok(())
}

/// Keeps the machine awake while "keep awake" and remote access are both on.
fn spawn_keep_awake(remote: Arc<pm_remote::RemoteLink>) {
    tauri::async_runtime::spawn(async move {
        let mut rx = remote.subscribe_settings();
        let mut guard: Option<power::AwakeGuard> = None;
        loop {
            let want = {
                let s = rx.borrow_and_update();
                s.keep_awake && s.enabled
            };
            if want && guard.is_none() {
                guard = power::AwakeGuard::acquire();
                if guard.is_none() {
                    tracing::warn!("keep-awake is not available on this system");
                }
            } else if !want {
                guard = None;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    });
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
            let data_dir = app.path().app_data_dir()?;
            // One copy per data folder: a second launch brings the running window forward and quits before it opens
            // the database or starts any channel, automation or remote link.
            match instance::claim(&data_dir) {
                instance::Claim::Mine(lock) => {
                    app.manage(lock);
                }
                instance::Claim::Taken => {
                    if instance::wake_running(&data_dir, std::time::Duration::from_secs(5)) {
                        tracing::info!("Polymind is already running; showed its window instead");
                    } else {
                        tracing::warn!("another Polymind holds this data folder but did not answer; not starting a second copy");
                    }
                    std::process::exit(0);
                }
            }
            let show_handle = handle.clone();
            if let Err(e) = instance::listen(&data_dir, move || show_main(&show_handle)) {
                tracing::warn!("could not watch for a second launch: {e}");
            }
            // Menu bar and tray in the system language. Zoom (Cmd/Ctrl + / - / 0) is in the View menu; the level is
            // remembered.
            let labels = menu::labels(menu::system_lang(), &handle.package_info().name);
            app.set_menu(menu::app_menu(&handle, &labels)?)?;
            app.manage(Mutex::new(load_zoom(&handle)));
            app.manage(window_size::Latest::default());
            let (width, height) = window_size::load(&data_dir);
            let core = match tauri::async_runtime::block_on(runtime::start(handle.clone(), &data_dir, ui_dir(&handle))) {
                Ok(core) => core,
                Err(e) => {
                    startup_failed(&handle, &labels, &e);
                    return Ok(());
                }
            };
            let url = core.server.url_with_token();
            let app_url: tauri::Url = url.parse()?;
            let remote = core.remote.clone();
            // A missing tray (e.g. a Linux desktop without an indicator area) must not stop the app; without one the
            // window can only be brought back from the dock, so close-to-tray then stays off outside macOS.
            let has_tray = match build_tray(&handle, &labels) {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!("tray icon unavailable: {e}");
                    false
                }
            };
            let can_hide = has_tray || cfg!(target_os = "macos");
            spawn_keep_awake(remote.clone());
            tracing::info!("Polymind UI server on {}", core.server.url());
            // Debug builds with POLYMIND_QA_BROWSER=1 only: asks first, then prints the link for a browser once.
            qa_link::offer(&handle, &labels, url);
            let nav_handle = handle.clone();
            let window_handle = handle.clone();
            let download_handle = handle.clone();
            let downloads = DownloadPaths::default();
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(app_url.clone()))
                // The webview shows an external (loopback) URL, so `target="_blank"` and off-site links would
                // otherwise do nothing: send them to the system browser instead.
                .on_navigation(move |u| {
                    if is_internal(u) || is_in_document(u) {
                        true
                    } else {
                        open_external(&nav_handle, u);
                        false
                    }
                })
                .on_new_window(move |u, _features| {
                    if is_same_app(&u, &app_url) {
                        NewWindowResponse::Allow
                    } else {
                        open_external(&window_handle, &u);
                        NewWindowResponse::Deny
                    }
                })
                // Exports and `<a download>` links: without a handler WebKit cancels them silently. Files go to the
                // Downloads folder (never overwriting) and are shown in the file manager once written.
                .on_download(move |_webview, event| {
                    match event {
                        DownloadEvent::Requested { url, destination } => downloads.started(url.as_str(), destination),
                        DownloadEvent::Finished { url, path, success } => match (downloads.finished(url.as_str(), path), success) {
                            (Some(path), true) => {
                                if let Err(e) = download_handle.opener().reveal_item_in_dir(&path) {
                                    tracing::warn!("could not show the downloaded file: {e}");
                                }
                            }
                            (_, true) => tracing::info!("download finished"),
                            (_, false) => tracing::warn!("a download failed or was cancelled"),
                        },
                        _ => {}
                    }
                    true
                })
                .title("Polymind")
                .inner_size(width, height)
                .min_inner_size(window_size::MIN.0, window_size::MIN.1)
                .build()?;
            // Closing the window hides it when the user chose "keep running when I close the window" (agents,
            // automations and the phone link keep going); otherwise closing quits as before. The switch works on its
            // own: it used to need the phone link as well, so with the link off the switch showed "on" and closing
            // still quit.
            if let Some(w) = app.get_webview_window("main") {
                let hide_handle = w.clone();
                let size_dir = data_dir.clone();
                w.on_window_event(move |event| match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        hide_handle.state::<window_size::Latest>().save(&size_dir);
                        let s = remote.settings_snapshot();
                        if hide_on_close(can_hide, s.close_to_tray) {
                            api.prevent_close();
                            let _ = hide_handle.hide();
                        }
                    }
                    // Remember the normal size only: not a maximized, full-screen or minimized window.
                    WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                        let maximized = hide_handle.is_maximized().unwrap_or(false) || hide_handle.is_fullscreen().unwrap_or(false);
                        if !maximized {
                            if let Ok(scale) = hide_handle.scale_factor() {
                                let l = size.to_logical::<f64>(scale);
                                hide_handle.state::<window_size::Latest>().set((l.width, l.height));
                            }
                        }
                    }
                    _ => {}
                });
            }
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_zoom(*app.state::<Mutex<f64>>().lock().unwrap_or_else(|e| e.into_inner()));
            }
            app.manage(Arc::new(core));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Polymind");

    app.run(|handle, event| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = event {
            show_main(handle);
            return;
        }
        if let tauri::RunEvent::Exit = event {
            if let (Some(latest), Ok(dir)) = (handle.try_state::<window_size::Latest>(), handle.path().app_data_dir()) {
                latest.save(&dir);
            }
            if let Some(core) = handle.try_state::<Arc<runtime::Core>>() {
                let core: Arc<runtime::Core> = core.inner().clone();
                tauri::async_runtime::block_on(async move {
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), core.shutdown()).await;
                });
            }
        }
    });
}

/// Whether closing the main window only hides it. Needs a way back to the window (a tray icon, or the Dock on macOS).
fn hide_on_close(can_hide: bool, close_to_tray: bool) -> bool {
    can_hide && close_to_tray
}

#[cfg(test)]
mod tests {
    use super::{hide_on_close, is_in_document, is_internal, is_same_app, next_zoom, DownloadPaths};
    use std::path::PathBuf;

    #[test]
    fn close_to_tray_does_not_depend_on_the_phone_link() {
        assert!(hide_on_close(true, true));
        assert!(!hide_on_close(true, false));
        // Without a tray (and not on macOS) a hidden window could not be brought back.
        assert!(!hide_on_close(false, true));
    }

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

    #[test]
    fn popups_stay_in_the_app_only_for_its_own_port() {
        let app: tauri::Url = "http://127.0.0.1:17890/#token=x".parse().unwrap();
        assert!(is_same_app(&"http://127.0.0.1:17890/chat?session=a".parse().unwrap(), &app));
        assert!(is_same_app(&"http://localhost:17890/".parse().unwrap(), &app));
        for out in ["http://127.0.0.1:4141/docs", "http://localhost:3000/", "http://127.0.0.1.evil.example:17890/", "about:blank"] {
            assert!(!is_same_app(&out.parse().unwrap(), &app), "{out}");
        }
    }

    #[test]
    fn finished_downloads_find_their_file() {
        let d = DownloadPaths::default();
        // macOS: the finish event carries no path, the one picked at the start is used.
        d.started("blob:http://127.0.0.1:17890/a", &PathBuf::from("/Downloads/report.pdf"));
        assert_eq!(d.finished("blob:http://127.0.0.1:17890/a", None), Some(PathBuf::from("/Downloads/report.pdf")));
        assert_eq!(d.finished("blob:http://127.0.0.1:17890/a", None), None, "forgotten once finished");
        // Windows/Linux report the path themselves; it wins and the remembered entry is still cleared.
        d.started("http://127.0.0.1:17890/x.csv", &PathBuf::from("/Downloads/x.csv"));
        assert_eq!(d.finished("http://127.0.0.1:17890/x.csv", Some(PathBuf::from("/D/x (1).csv"))), Some(PathBuf::from("/D/x (1).csv")));
        assert!(d.0.lock().unwrap().is_empty());
        // The same URL twice: each finish takes one entry, in order.
        d.started("u", &PathBuf::from("/D/a"));
        d.started("u", &PathBuf::from("/D/a (1)"));
        assert_eq!(d.finished("u", None), Some(PathBuf::from("/D/a")));
        assert_eq!(d.finished("u", Some(PathBuf::new())), Some(PathBuf::from("/D/a (1)")));
        assert_eq!(d.finished("never-started", None), None);
    }

    #[test]
    fn in_document_frames_are_not_sent_to_the_browser() {
        for ok in ["about:srcdoc", "about:blank", "blob:http://127.0.0.1:17890/1b2c", "data:image/png;base64,AAAA"] {
            assert!(is_in_document(&ok.parse().unwrap()), "{ok}");
        }
        for out in ["https://example.com/", "file:///etc/passwd", "javascript:alert(1)", "polymind://x"] {
            assert!(!is_in_document(&out.parse().unwrap()), "{out}");
        }
    }
}
