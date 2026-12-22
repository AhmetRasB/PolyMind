//! Permission status and the "ask now" helper.
//!
//! macOS has two separate permissions: Microphone (checked through AVFoundation) and System Audio Recording (the
//! process tap; there is no public query API, so the private TCC preflight call is used when it can be loaded and
//! "undetermined" is reported otherwise). Windows needs none for loopback; the Windows microphone switch cannot
//! be queried. Linux has no such system.

use crate::types::{BackendMode, Permission, PermissionReport, PermissionState, Source};

// Only the macOS code paths show these hints.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const SYSTEM_DENIED_HINT: &str = "Open System Settings > Privacy & Security > Screen & System Audio Recording, turn on Polymind under \"System Audio Recording Only\", then press Check again (restart Polymind if macOS asks).";
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MIC_DENIED_HINT: &str = "Open System Settings > Privacy & Security > Microphone, turn on Polymind, then press Check again.";

fn p(state: PermissionState, hint: Option<&str>, url: Option<&str>) -> Permission {
    Permission { state, hint: hint.map(str::to_string), settings_url: url.map(str::to_string) }
}

#[cfg(target_os = "macos")]
pub(crate) fn macos_system_state() -> Option<PermissionState> {
    use cidre::cf;
    use std::ffi::{c_char, c_int, c_void, CStr};
    type Preflight = unsafe extern "C" fn(*const c_void, *const c_void) -> c_int;
    static F: std::sync::OnceLock<Option<Preflight>> = std::sync::OnceLock::new();
    let f = (*F.get_or_init(|| unsafe {
        let path: &CStr = c"/System/Library/PrivateFrameworks/TCC.framework/TCC";
        let h = libc::dlopen(path.as_ptr() as *const c_char, libc::RTLD_LAZY);
        if h.is_null() {
            return None;
        }
        let s = libc::dlsym(h, c"TCCAccessPreflight".as_ptr() as *const c_char);
        if s.is_null() {
            None
        } else {
            Some(std::mem::transmute::<*mut c_void, Preflight>(s))
        }
    }))?;
    let service = cf::String::from_str("kTCCServiceAudioCapture");
    let code = unsafe { f(&*service as *const cf::String as *const c_void, std::ptr::null()) };
    Some(match code {
        0 => PermissionState::Granted,
        1 => PermissionState::Denied,
        _ => PermissionState::Undetermined,
    })
}

#[cfg(target_os = "macos")]
fn macos_mic_state() -> PermissionState {
    use cidre::av;
    match av::CaptureDevice::authorization_status_for_media_type(av::MediaType::audio()) {
        Ok(av::AuthorizationStatus::Authorized) => PermissionState::Granted,
        Ok(av::AuthorizationStatus::Denied) | Ok(av::AuthorizationStatus::Restricted) => PermissionState::Denied,
        Ok(_) => PermissionState::Undetermined,
        Err(_) => PermissionState::Undetermined,
    }
}

/// Current state of both permissions. Cheap; never shows an OS dialog.
pub fn check(mode: BackendMode) -> PermissionReport {
    let platform = std::env::consts::OS.to_string();
    if mode == BackendMode::Fake {
        return PermissionReport { platform, mic: p(PermissionState::Granted, None, None), system: p(PermissionState::Granted, None, None) };
    }
    #[cfg(target_os = "macos")]
    {
        let mic = match macos_mic_state() {
            PermissionState::Granted => p(PermissionState::Granted, None, None),
            PermissionState::Denied => p(PermissionState::Denied, Some(MIC_DENIED_HINT), Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")),
            _ => p(PermissionState::Undetermined, Some("macOS will ask for the microphone the first time you record. Press Allow when it does."), Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")),
        };
        let info = crate::backend::system::info();
        let system = if !info.supported {
            p(PermissionState::Unsupported, info.reason.as_deref(), None)
        } else {
            match macos_system_state() {
                Some(PermissionState::Granted) => p(PermissionState::Granted, None, None),
                Some(PermissionState::Denied) => p(PermissionState::Denied, Some(SYSTEM_DENIED_HINT), Some(crate::backend::system::SETTINGS_URL)),
                _ => p(PermissionState::Undetermined, Some("macOS asks for System Audio Recording the first time meeting audio is captured. If you pressed Don't Allow, open System Settings > Privacy & Security > Screen & System Audio Recording and turn Polymind on."), Some(crate::backend::system::SETTINGS_URL)),
            }
        };
        PermissionReport { platform, mic, system }
    }
    #[cfg(target_os = "windows")]
    {
        PermissionReport {
            platform,
            mic: p(PermissionState::Undetermined, Some("If no sound is recorded, open Settings > Privacy & security > Microphone and allow desktop apps to use the microphone."), Some("ms-settings:privacy-microphone")),
            system: p(PermissionState::Granted, None, None),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let info = crate::backend::system::info();
        PermissionReport {
            platform,
            mic: p(PermissionState::Granted, None, None),
            system: if info.supported { p(PermissionState::Granted, None, None) } else { p(PermissionState::Unsupported, info.reason.as_deref(), None) },
        }
    }
}

/// Makes the OS show its permission dialog for `source` (macOS) by briefly starting a capture, then returns the new
/// state. Blocking (about a second): call from a blocking task. A no-op where the OS has no dialog.
pub fn request(source: Source, mode: BackendMode) -> PermissionReport {
    if mode == BackendMode::Real {
        let sink: crate::backend::Sink = std::sync::Arc::new(|_, _, _| {});
        let started = match source {
            Source::Mic => crate::backend::mic::start(None, sink),
            Source::System => crate::backend::system::start(sink),
        };
        if let Ok(h) = started {
            std::thread::sleep(std::time::Duration::from_millis(600));
            drop(h);
        }
    }
    check(mode)
}
