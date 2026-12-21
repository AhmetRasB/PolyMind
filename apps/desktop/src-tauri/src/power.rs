//! Keep-awake: while the user asks for it (and remote access is on) the machine is kept from idle sleep so the phone can
//! still reach it. macOS uses an IOKit power assertion (no helper process); other systems are not implemented yet and the
//! setting is stored but has no effect there.

/// Holds the assertion while alive; dropping it releases the assertion.
pub struct AwakeGuard(#[cfg_attr(not(target_os = "macos"), allow(dead_code))] u32);

#[cfg(target_os = "macos")]
mod mac {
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
        pub fn IOPMAssertionRelease(id: u32) -> i32;
    }

    pub fn create(reason: &str) -> Option<u32> {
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
            (rc == 0).then_some(id)
        }
    }

    pub fn release(id: u32) {
        // SAFETY: `id` came from a successful `IOPMAssertionCreateWithName`.
        unsafe {
            IOPMAssertionRelease(id);
        }
    }
}

impl AwakeGuard {
    pub fn acquire() -> Option<AwakeGuard> {
        #[cfg(target_os = "macos")]
        {
            mac::create("Polymind remote access is on").map(AwakeGuard)
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }
}

impl Drop for AwakeGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        mac::release(self.0);
    }
}
