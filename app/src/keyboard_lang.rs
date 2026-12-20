#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;

    use core_foundation::base::TCFType as _;
    use core_foundation::string::CFString;
    use core_foundation_sys::array::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
    use core_foundation_sys::base::{CFRelease, CFTypeRef};
    use core_foundation_sys::string::CFStringRef;

    type TISInputSourceRef = *mut c_void;
    type CFDictionaryRef = *const c_void;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn TISCopyCurrentKeyboardInputSource() -> TISInputSourceRef;
        fn TISCreateInputSourceList(
            properties: CFDictionaryRef,
            include_all_installed: u8,
        ) -> CFArrayRef;
        fn TISSelectInputSource(source: TISInputSourceRef) -> i32;
        fn TISGetInputSourceProperty(source: TISInputSourceRef, property: CFStringRef)
        -> CFTypeRef;
        static kTISPropertyInputSourceLanguages: CFStringRef;
        static kTISPropertyInputSourceID: CFStringRef;
    }

    pub struct InputSourceGuard {
        previous: TISInputSourceRef,
    }

    impl Drop for InputSourceGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = TISSelectInputSource(self.previous);
                CFRelease(self.previous as CFTypeRef);
            }
        }
    }

    unsafe fn source_languages(source: TISInputSourceRef) -> Vec<String> {
        let value = unsafe { TISGetInputSourceProperty(source, kTISPropertyInputSourceLanguages) };
        if value.is_null() {
            return Vec::new();
        }
        let array = value as CFArrayRef;
        let count = unsafe { CFArrayGetCount(array) };
        let mut languages = Vec::new();
        for index in 0..count {
            let item = unsafe { CFArrayGetValueAtIndex(array, index) } as CFStringRef;
            if item.is_null() {
                continue;
            }
            let value = unsafe { CFString::wrap_under_get_rule(item) };
            languages.push(value.to_string());
        }
        languages
    }

    unsafe fn source_id(source: TISInputSourceRef) -> String {
        let value = unsafe { TISGetInputSourceProperty(source, kTISPropertyInputSourceID) };
        if value.is_null() {
            return String::new();
        }
        unsafe { CFString::wrap_under_get_rule(value as CFStringRef) }.to_string()
    }

    unsafe fn is_english(source: TISInputSourceRef) -> bool {
        unsafe { source_languages(source) }
            .iter()
            .any(|language| language == "en" || language.starts_with("en-"))
    }

    pub fn switch_to_english() -> Option<InputSourceGuard> {
        unsafe {
            let current = TISCopyCurrentKeyboardInputSource();
            if current.is_null() {
                return None;
            }
            if is_english(current) {
                CFRelease(current as CFTypeRef);
                return None;
            }

            let list = TISCreateInputSourceList(std::ptr::null(), 0);
            if list.is_null() {
                CFRelease(current as CFTypeRef);
                return None;
            }

            let count = CFArrayGetCount(list);
            let mut best: Option<TISInputSourceRef> = None;
            for index in 0..count {
                let source = CFArrayGetValueAtIndex(list, index) as TISInputSourceRef;
                if source.is_null() || !is_english(source) {
                    continue;
                }
                let id = source_id(source);
                if id.ends_with("ABC") || id.ends_with(".US") || id.ends_with("US") {
                    best = Some(source);
                    break;
                }
                if best.is_none() {
                    best = Some(source);
                }
            }

            let result = if let Some(source) = best {
                if TISSelectInputSource(source) == 0 {
                    Some(InputSourceGuard { previous: current })
                } else {
                    CFRelease(current as CFTypeRef);
                    None
                }
            } else {
                CFRelease(current as CFTypeRef);
                None
            };

            CFRelease(list as CFTypeRef);
            result
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub struct InputSourceGuard;

    pub fn switch_to_english() -> Option<InputSourceGuard> {
        None
    }
}

pub use imp::InputSourceGuard;

pub fn ensure_english(guard: &mut Option<InputSourceGuard>, should_be_english: bool) {
    if should_be_english {
        if guard.is_none() {
            *guard = imp::switch_to_english();
        }
    } else if guard.is_some() {
        *guard = None;
    }
}
