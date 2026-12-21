//! "Is some app using the microphone right now?": a strong sign that a call is running, needs no permission.

/// `Some(true)` when another app has the default microphone open, `Some(false)` when nobody does, `None` when this
/// operating system offers no cheap way to tell. Call it while Polymind itself is not recording, or its own use
/// counts as well.
pub fn microphone_in_use() -> Option<bool> {
    imp()
}

#[cfg(target_os = "macos")]
fn imp() -> Option<bool> {
    use cidre::core_audio as ca;
    let dev = ca::System::default_input_device().ok()?;
    let v: u32 = dev.prop(&ca::PropSelector::DEVICE_IS_RUNNING_SOMEWHERE.global_addr()).ok()?;
    Some(v != 0)
}

/// Windows records which apps use the microphone in the registry: an entry whose "LastUsedTimeStop" is 0 is open now.
#[cfg(target_os = "windows")]
fn imp() -> Option<bool> {
    let out = std::process::Command::new("reg")
        .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone", "/s", "/v", "LastUsedTimeStop"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut any = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with("LastUsedTimeStop") && l.split_whitespace().last().map(|v| v == "0x0").unwrap_or(false) {
            any = true;
        }
    }
    Some(any)
}

#[cfg(target_os = "linux")]
fn imp() -> Option<bool> {
    let out = std::process::Command::new("pactl").args(["list", "short", "source-outputs"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(!String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn imp() -> Option<bool> {
    None
}
