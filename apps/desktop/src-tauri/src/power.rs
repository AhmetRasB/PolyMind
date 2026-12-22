//! Keep-awake: while the user asks for it (and remote access is on) the machine is kept from idle sleep so the phone can
//! still reach it. Each system has its own mechanism, none needs extra rights:
//! - macOS: an IOKit power assertion.
//! - Windows: `SetThreadExecutionState` held by a small thread that lives as long as the guard.
//! - Linux and other Unix desktops: a `systemd-inhibit` child that holds an idle/sleep lock. Where systemd-logind is
//!   missing (or refuses) the guard cannot be taken and the caller logs that keep-awake is unavailable.

const REASON: &str = "Polymind remote access is on";

/// Holds the keep-awake request while alive; dropping it releases it.
pub struct AwakeGuard(#[allow(dead_code)] imp::Held);

impl AwakeGuard {
    pub fn acquire() -> Option<AwakeGuard> {
        imp::create(REASON).map(AwakeGuard)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, c_void, CString};

    type CFStringRef = *const c_void;
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_IOPM_ASSERTION_LEVEL_ON: u32 = 255;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(alloc: *const c_void, c_str: *const c_char, encoding: u32) -> CFStringRef;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOPMAssertionCreateWithName(assertion_type: CFStringRef, level: u32, name: CFStringRef, id: *mut u32) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }

    pub struct Held(u32);

    pub fn create(reason: &str) -> Option<Held> {
        let ty = CString::new("PreventUserIdleSystemSleep").ok()?;
        let name = CString::new(reason).ok()?;
        // SAFETY: plain CoreFoundation/IOKit calls with valid, NUL-terminated strings; the CFStrings are released after use.
        unsafe {
            let ty_cf = CFStringCreateWithCString(std::ptr::null(), ty.as_ptr(), K_CF_STRING_ENCODING_UTF8);
            let name_cf = CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), K_CF_STRING_ENCODING_UTF8);
            if ty_cf.is_null() || name_cf.is_null() {
                if !ty_cf.is_null() {
                    CFRelease(ty_cf);
                }
                if !name_cf.is_null() {
                    CFRelease(name_cf);
                }
                return None;
            }
            let mut id = 0u32;
            let rc = IOPMAssertionCreateWithName(ty_cf, K_IOPM_ASSERTION_LEVEL_ON, name_cf, &mut id);
            CFRelease(ty_cf);
            CFRelease(name_cf);
            (rc == 0).then_some(Held(id))
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            // SAFETY: the id came from a successful `IOPMAssertionCreateWithName` and is released once.
            unsafe {
                IOPMAssertionRelease(self.0);
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::sync::mpsc;
    use std::thread::JoinHandle;

    const ES_CONTINUOUS: u32 = 0x8000_0000;
    const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

    #[link(name = "kernel32")]
    extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
    }

    /// The execution state belongs to the thread that set it, so a dedicated thread holds it until the guard drops.
    pub struct Held {
        stop: Option<mpsc::Sender<()>>,
        thread: Option<JoinHandle<()>>,
    }

    pub fn create(_reason: &str) -> Option<Held> {
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let (ok_tx, ok_rx) = mpsc::channel::<bool>();
        let thread = std::thread::Builder::new()
            .name("polymind-keep-awake".into())
            .spawn(move || {
                // SAFETY: plain Win32 call with documented flag values; it returns 0 on failure.
                let ok = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) } != 0;
                let _ = ok_tx.send(ok);
                if ok {
                    // Wait until the guard is dropped (its sender goes away), then clear the request.
                    let _ = stop_rx.recv();
                    // SAFETY: as above; ES_CONTINUOUS alone clears this thread's request.
                    unsafe {
                        SetThreadExecutionState(ES_CONTINUOUS);
                    }
                }
            })
            .ok()?;
        if ok_rx.recv().unwrap_or(false) {
            Some(Held { stop: Some(stop_tx), thread: Some(thread) })
        } else {
            let _ = thread.join();
            None
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            drop(self.stop.take());
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

/// `systemd-inhibit` holder, used on Linux and the BSDs. Compiled on every Unix so its command line is checked and
/// tested on macOS too.
#[cfg(unix)]
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod inhibit {
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    /// The lock lives as long as the child, and the child (`cat`) lives until its stdin closes. Our end of that pipe
    /// closes when the guard drops, and also when Polymind crashes or is killed (the OS closes it), so the machine is
    /// never kept awake by a lock nobody holds.
    pub fn command(program: &str, reason: &str) -> Command {
        let mut c = Command::new(program);
        c.arg("--what=idle:sleep")
            .arg("--who=Polymind")
            .arg(format!("--why={reason}"))
            .arg("--mode=block")
            .arg("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    }

    pub struct Held(pub(super) Child);

    pub fn create_with(program: &str, reason: &str) -> Option<Held> {
        let mut child = command(program, reason).spawn().ok()?;
        // systemd-inhibit exits at once when it cannot take the lock (no logind, not allowed): give it a moment.
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            if !matches!(child.try_wait(), Ok(None)) {
                let _ = child.wait();
                return None;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Some(Held(child))
    }

    impl Drop for Held {
        fn drop(&mut self) {
            // Closing stdin ends `cat`, then systemd-inhibit releases the lock and exits; kill it if it hangs.
            drop(self.0.stdin.take());
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until {
                if !matches!(self.0.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    pub use super::inhibit::Held;

    pub fn create(reason: &str) -> Option<Held> {
        super::inhibit::create_with("systemd-inhibit", reason)
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    pub struct Held;

    pub fn create(_reason: &str) -> Option<Held> {
        None
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn inhibitor_command_line() {
        let c = super::inhibit::command("systemd-inhibit", "Polymind remote access is on");
        let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(c.get_program(), "systemd-inhibit");
        assert_eq!(args, ["--what=idle:sleep", "--who=Polymind", "--why=Polymind remote access is on", "--mode=block", "cat"]);
    }

    #[cfg(unix)]
    #[test]
    fn missing_or_refusing_inhibitor_gives_no_guard() {
        assert!(super::inhibit::create_with("polymind-no-such-program", "x").is_none());
        // A program that exits at once (as systemd-inhibit does when logind refuses) is not taken for a lock.
        assert!(super::inhibit::create_with("false", "x").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn inhibitor_child_ends_with_the_guard() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("polymind-inhibit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Stands in for systemd-inhibit: drops its four flags and runs the rest, like the real one.
        let fake = dir.join("fake-inhibit");
        std::fs::write(&fake, "#!/bin/sh\nshift 4\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut held = super::inhibit::create_with(fake.to_str().unwrap(), "x").expect("the holder keeps running");
        let pid = held.0.id();
        assert!(matches!(held.0.try_wait(), Ok(None)), "still holding");
        let started = std::time::Instant::now();
        drop(held);
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "closing stdin ends it without the kill fallback");
        let alive = std::process::Command::new("kill").args(["-0", &pid.to_string()]).status().map(|s| s.success()).unwrap_or(false);
        assert!(!alive, "child {pid} survived the guard");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn assertion_is_taken_and_released() {
        let g = super::AwakeGuard::acquire();
        assert!(g.is_some(), "IOKit refused the assertion");
        drop(g);
    }
}
