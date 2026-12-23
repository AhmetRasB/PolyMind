//! Native menu bar and tray labels in the system language (English or Turkish), the same language the UI picks
//! by default from `navigator.languages`.

use tauri::menu::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu, HELP_SUBMENU_ID, WINDOW_SUBMENU_ID};
use tauri::{AppHandle, Runtime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Tr,
}

/// First preferred language that is English or Turkish wins (other languages are skipped); English otherwise.
pub fn pick_lang<I, S>(preferred: I) -> Lang
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    for l in preferred {
        let l = l.as_ref().trim().to_ascii_lowercase();
        let base = l.split(['-', '_', '.', '@']).next().unwrap_or("");
        match base {
            "tr" => return Lang::Tr,
            "en" => return Lang::En,
            _ => {}
        }
    }
    Lang::En
}

/// The user's preferred languages, most preferred first.
fn preferred_languages() -> Vec<String> {
    let mut out = Vec::new();
    #[cfg(target_os = "macos")]
    out.extend(mac::preferred_languages());
    #[cfg(windows)]
    out.extend(win::user_locale());
    for key in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        if let Ok(v) = std::env::var(key) {
            // LANGUAGE is a colon-separated list; "C"/"POSIX" say nothing about the language.
            out.extend(v.split(':').filter(|s| !s.is_empty() && *s != "C" && *s != "POSIX").map(str::to_string));
        }
    }
    out
}

pub fn system_lang() -> Lang {
    pick_lang(preferred_languages())
}

/// Every label the shell shows itself.
#[derive(Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // some labels (Services, Hide, Full Screen ...) are only used by the macOS app menu
pub struct Labels {
    pub tray_open: String,
    pub tray_quit: String,
    pub zoom_in: &'static str,
    pub zoom_out: &'static str,
    pub zoom_reset: &'static str,
    pub about: String,
    pub services: &'static str,
    pub hide: String,
    pub hide_others: &'static str,
    pub show_all: &'static str,
    pub quit: String,
    pub file: &'static str,
    pub close_window: &'static str,
    pub edit: &'static str,
    pub undo: &'static str,
    pub redo: &'static str,
    pub cut: &'static str,
    pub copy: &'static str,
    pub paste: &'static str,
    pub select_all: &'static str,
    pub view: &'static str,
    pub fullscreen: &'static str,
    pub window: &'static str,
    pub minimize: &'static str,
    pub maximize: &'static str,
    pub help: &'static str,
    /// First line of the dialog shown when the app cannot start; the technical reason follows it.
    pub startup_failed: &'static str,
    /// Debug builds only: the dialog that asks before the QA browser link is printed (see `qa_link.rs`).
    pub qa_link_title: &'static str,
    pub qa_link_ask: &'static str,
    pub qa_link_yes: &'static str,
    pub qa_link_no: &'static str,
}

pub fn labels(lang: Lang, app: &str) -> Labels {
    match lang {
        Lang::En => Labels {
            tray_open: format!("Open {app}"),
            tray_quit: format!("Quit {app}"),
            zoom_in: "Zoom In",
            zoom_out: "Zoom Out",
            zoom_reset: "Actual Size",
            about: format!("About {app}"),
            services: "Services",
            hide: format!("Hide {app}"),
            hide_others: "Hide Others",
            show_all: "Show All",
            quit: format!("Quit {app}"),
            file: "File",
            close_window: "Close Window",
            edit: "Edit",
            undo: "Undo",
            redo: "Redo",
            cut: "Cut",
            copy: "Copy",
            paste: "Paste",
            select_all: "Select All",
            view: "View",
            fullscreen: "Toggle Full Screen",
            window: "Window",
            minimize: "Minimize",
            maximize: "Zoom",
            help: "Help",
            startup_failed: "Polymind could not start. The reason is below; after fixing it, open the app again.",
            qa_link_title: "Browser access for testing",
            qa_link_ask: "POLYMIND_QA_BROWSER is set. Print a link to the terminal that lets a browser on this computer use this Polymind until it quits? Anyone who sees the link can use the app.",
            qa_link_yes: "Print the link",
            qa_link_no: "Don't print",
        },
        Lang::Tr => Labels {
            // macOS wording ("Safari'yi Gizle", "Safari'den Çık"); "Polymind" takes front-vowel suffixes like the UI.
            tray_open: format!("{app}'i Aç"),
            tray_quit: format!("{app}'den Çık"),
            zoom_in: "Yakınlaştır",
            zoom_out: "Uzaklaştır",
            zoom_reset: "Gerçek Boyut",
            about: format!("{app} Hakkında"),
            services: "Hizmetler",
            hide: format!("{app}'i Gizle"),
            hide_others: "Diğerlerini Gizle",
            show_all: "Tümünü Göster",
            quit: format!("{app}'den Çık"),
            file: "Dosya",
            close_window: "Pencereyi Kapat",
            edit: "Düzen",
            undo: "Geri Al",
            redo: "Yinele",
            cut: "Kes",
            copy: "Kopyala",
            paste: "Yapıştır",
            select_all: "Tümünü Seç",
            view: "Görüntü",
            fullscreen: "Tam Ekranı Aç/Kapat",
            window: "Pencere",
            minimize: "Küçült",
            maximize: "Büyüt",
            help: "Yardım",
            startup_failed: "Polymind başlatılamadı. Nedeni aşağıda; sorunu giderdikten sonra uygulamayı yeniden açın.",
            qa_link_title: "Test için tarayıcı erişimi",
            qa_link_ask: "POLYMIND_QA_BROWSER ayarlı. Bu bilgisayardaki bir tarayıcının, Polymind kapanana kadar onu kullanabilmesini sağlayan bağlantı terminale yazdırılsın mı? Bağlantıyı gören herkes uygulamayı kullanabilir.",
            qa_link_yes: "Bağlantıyı yazdır",
            qa_link_no: "Yazdırma",
        },
    }
}

/// The standard menu bar (same layout as Tauri's default menu) with translated labels. Page zoom lives in the View
/// menu (as in other Mac apps), not in an extra menu after Help.
pub fn app_menu<R: Runtime>(app: &AppHandle<R>, l: &Labels) -> tauri::Result<Menu<R>> {
    let pkg = app.package_info();
    let config = app.config();
    let about_metadata = AboutMetadata {
        name: Some(pkg.name.clone()),
        version: Some(pkg.version.to_string()),
        copyright: config.bundle.copyright.clone(),
        authors: config.bundle.publisher.clone().map(|p| vec![p]),
        ..Default::default()
    };

    let window_menu = Submenu::with_id_and_items(
        app,
        WINDOW_SUBMENU_ID,
        l.window,
        true,
        &[
            &PredefinedMenuItem::minimize(app, Some(l.minimize))?,
            &PredefinedMenuItem::maximize(app, Some(l.maximize))?,
            #[cfg(target_os = "macos")]
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, Some(l.close_window))?,
        ],
    )?;
    let help_menu = Submenu::with_id_and_items(
        app,
        HELP_SUBMENU_ID,
        l.help,
        true,
        &[
            #[cfg(not(target_os = "macos"))]
            &PredefinedMenuItem::about(app, Some(&l.about), Some(about_metadata.clone()))?,
        ],
    )?;
    let view_menu = Submenu::with_items(
        app,
        l.view,
        true,
        &[
            &MenuItem::with_id(app, "zoom-in", l.zoom_in, true, Some("CmdOrCtrl+="))?,
            &MenuItem::with_id(app, "zoom-out", l.zoom_out, true, Some("CmdOrCtrl+-"))?,
            &MenuItem::with_id(app, "zoom-reset", l.zoom_reset, true, Some("CmdOrCtrl+0"))?,
            #[cfg(target_os = "macos")]
            &PredefinedMenuItem::separator(app)?,
            #[cfg(target_os = "macos")]
            &PredefinedMenuItem::fullscreen(app, Some(l.fullscreen))?,
        ],
    )?;

    Menu::with_items(
        app,
        &[
            #[cfg(target_os = "macos")]
            &Submenu::with_items(
                app,
                pkg.name.clone(),
                true,
                &[
                    &PredefinedMenuItem::about(app, Some(&l.about), Some(about_metadata))?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::services(app, Some(l.services))?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::hide(app, Some(&l.hide))?,
                    &PredefinedMenuItem::hide_others(app, Some(l.hide_others))?,
                    &PredefinedMenuItem::show_all(app, Some(l.show_all))?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::quit(app, Some(&l.quit))?,
                ],
            )?,
            #[cfg(not(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd")))]
            &Submenu::with_items(
                app,
                l.file,
                true,
                &[
                    &PredefinedMenuItem::close_window(app, Some(l.close_window))?,
                    #[cfg(not(target_os = "macos"))]
                    &PredefinedMenuItem::quit(app, Some(&l.quit))?,
                ],
            )?,
            &Submenu::with_items(
                app,
                l.edit,
                true,
                &[
                    &PredefinedMenuItem::undo(app, Some(l.undo))?,
                    &PredefinedMenuItem::redo(app, Some(l.redo))?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::cut(app, Some(l.cut))?,
                    &PredefinedMenuItem::copy(app, Some(l.copy))?,
                    &PredefinedMenuItem::paste(app, Some(l.paste))?,
                    &PredefinedMenuItem::select_all(app, Some(l.select_all))?,
                ],
            )?,
            &view_menu,
            &window_menu,
            &help_menu,
        ],
    )
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_void, CStr};

    type CFIndex = isize;
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> *const c_void;
        fn CFArrayGetCount(array: *const c_void) -> CFIndex;
        fn CFArrayGetValueAtIndex(array: *const c_void, idx: CFIndex) -> *const c_void;
        fn CFStringGetCString(s: *const c_void, buf: *mut c_char, size: CFIndex, encoding: u32) -> u8;
        fn CFRelease(cf: *const c_void);
    }

    /// macOS "Preferred languages" (System Settings > General > Language & Region), e.g. ["tr-TR", "en-US"].
    pub fn preferred_languages() -> Vec<String> {
        let mut out = Vec::new();
        // SAFETY: CoreFoundation "Copy" rule: we own the array and release it; its items are borrowed CFStrings
        // read into a fixed, NUL-terminated buffer.
        unsafe {
            let arr = CFLocaleCopyPreferredLanguages();
            if arr.is_null() {
                return out;
            }
            for i in 0..CFArrayGetCount(arr) {
                let s = CFArrayGetValueAtIndex(arr, i);
                if s.is_null() {
                    continue;
                }
                let mut buf = [0 as c_char; 64];
                if CFStringGetCString(s, buf.as_mut_ptr(), buf.len() as CFIndex, K_CF_STRING_ENCODING_UTF8) != 0 {
                    out.push(CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned());
                }
            }
            CFRelease(arr);
        }
        out
    }
}

#[cfg(windows)]
mod win {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
    }

    /// The user's locale name, e.g. "tr-TR".
    pub fn user_locale() -> Option<String> {
        let mut buf = [0u16; 85];
        // SAFETY: the buffer is LOCALE_NAME_MAX_LENGTH (85) wide chars as the API requires; it returns the length
        // including the terminating NUL, or 0 on failure.
        let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        (n > 1).then(|| String::from_utf16_lossy(&buf[..(n - 1) as usize]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_english_or_turkish_language_wins() {
        assert_eq!(pick_lang(["tr-TR", "en-US"]), Lang::Tr);
        assert_eq!(pick_lang(["en-GB", "tr-TR"]), Lang::En);
        assert_eq!(pick_lang(["de-DE", "tr"]), Lang::Tr);
        assert_eq!(pick_lang(["tr_TR.UTF-8"]), Lang::Tr);
        assert_eq!(pick_lang(["TR"]), Lang::Tr);
        assert_eq!(pick_lang(["trk", "fr"]), Lang::En);
        assert_eq!(pick_lang(Vec::<String>::new()), Lang::En);
    }

    #[test]
    fn turkish_labels_are_translated() {
        let en = format!("{:?}", labels(Lang::En, "Polymind"));
        let tr = format!("{:?}", labels(Lang::Tr, "Polymind"));
        // Every English label word must be gone in Turkish (only the product name may repeat).
        for word in ["Open", "Quit", "Zoom", "About", "Hide", "Window", "Edit", "Help", "Select", "Paste", "Close", "Minimize", "Size", "could not start", "Browser access", "Print the link", "Don't print"] {
            assert!(en.contains(word), "{word}");
            assert!(!tr.contains(word), "{word} left in Turkish: {tr}");
        }
        assert!(tr.contains("Polymind Hakkında"));
        // macOS terms, not Windows ones.
        assert!(tr.contains("Hizmetler") && !tr.contains("Servisler"));
        assert!(tr.contains("\"Küçült\"") && !tr.contains("Simge Durumuna"));
        assert!(tr.contains("Polymind'den Çık") && !tr.contains("Uygulamasından"));
    }

    #[test]
    fn system_languages_can_be_read() {
        // Smoke test of the native lookup: it must not crash and every entry must be a plain language tag.
        for l in preferred_languages() {
            assert!(!l.is_empty() && !l.contains('\0'), "{l:?}");
        }
        let _ = system_lang();
    }
}
