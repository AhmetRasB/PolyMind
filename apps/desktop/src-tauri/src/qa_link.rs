//! Opt-in browser access to the running desktop app, for QA (roadmap S0-11).
//!
//! Only in debug builds, only when `POLYMIND_QA_BROWSER=1` is set, and only after the user says yes in a native
//! dialog does the app print its local link (with this run's access token) to the terminal it was started from. The
//! link is printed once and goes to stderr only, never to the log that the in-app Logs page shows. The token is new
//! on every start, so the link stops working when the app quits. Release builds ignore the variable.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::menu::Labels;

/// The environment variable that asks for the link.
pub const ENV: &str = "POLYMIND_QA_BROWSER";

/// Set once the link was printed, so it is never printed twice in one run.
static PRINTED: AtomicBool = AtomicBool::new(false);

/// Whether to offer the link: a debug build and the variable set to an "on" value.
pub fn wanted(debug_build: bool, value: Option<&str>) -> bool {
    debug_build && matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("1" | "true" | "yes" | "on"))
}

/// What goes to the terminal after the user said yes.
pub fn terminal_text(url_with_token: &str) -> String {
    format!(
        "Polymind QA browser link (works until Polymind quits; anyone with it can use this app, do not share it):\n{url_with_token}\n"
    )
}

/// Prints the text at most once per run. Returns whether it printed.
fn print_once(text: &str, out: &mut impl std::io::Write) -> bool {
    if PRINTED.swap(true, Ordering::SeqCst) {
        return false;
    }
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
    true
}

/// Asks the user and, on yes, prints the link to stderr. Does nothing in release builds or without the variable.
pub fn offer(app: &tauri::AppHandle, labels: &Labels, url_with_token: String) {
    if !wanted(cfg!(debug_assertions), std::env::var(ENV).ok().as_deref()) {
        return;
    }
    app.dialog()
        .message(labels.qa_link_ask)
        .title(labels.qa_link_title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(labels.qa_link_yes.into(), labels.qa_link_no.into()))
        .show(move |yes| {
            if yes {
                print_once(&terminal_text(&url_with_token), &mut std::io::stderr());
            } else {
                tracing::info!("QA browser link declined");
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_debug_builds_with_the_variable_on_offer_the_link() {
        for on in ["1", "true", "YES", " on "] {
            assert!(wanted(true, Some(on)), "{on}");
            assert!(!wanted(false, Some(on)), "release builds must ignore {on}");
        }
        for off in [None, Some(""), Some("0"), Some("false"), Some("no")] {
            assert!(!wanted(true, off), "{off:?}");
        }
    }

    #[test]
    fn the_link_is_printed_once_with_its_token() {
        let text = terminal_text("http://127.0.0.1:17890/#token=abc");
        assert!(text.contains("http://127.0.0.1:17890/#token=abc\n"));
        let mut first = Vec::new();
        assert!(print_once(&text, &mut first));
        assert_eq!(String::from_utf8(first).unwrap(), text);
        let mut second = Vec::new();
        assert!(!print_once(&text, &mut second), "a second print in the same run");
        assert!(second.is_empty());
    }
}
