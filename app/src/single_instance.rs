//! One connection manager per profile. Session, tab and editor processes have their own
//! command-line modes and are not limited by this guard.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;

use fs2::FileExt as _;

/// The open file holds the lock until the manager exits; an interrupted process releases it.
pub struct ManagerInstance {
    _file: File,
}

/// Try to become the manager of the data folder. `Ok(None)` means another manager owns it.
pub fn acquire(data_dir: &Path) -> io::Result<Option<ManagerInstance>> {
    fs::create_dir_all(data_dir)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(data_dir.join("manager.lock"))?;
    match file.try_lock_exclusive() {
        Ok(()) => Ok(Some(ManagerInstance { _file: file })),
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Bring the manager that already owns the profile back from the tray/taskbar.
#[cfg(windows)]
pub fn reveal_running_manager() {
    use core::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> *mut c_void;
        fn ShowWindow(window: *mut c_void, command: i32) -> i32;
        fn SetForegroundWindow(window: *mut c_void) -> i32;
    }

    // The manager is the only top-level window with this exact title; session and editor
    // titles carry the connection name before "— Ferrite RDP".
    let title: Vec<u16> = "Ferrite RDP\0".encode_utf16().collect();
    // SAFETY: `title` is a live null-terminated UTF-16 string. The returned HWND is only
    // passed to the window-owning user32 calls and is not dereferenced here.
    let window = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if !window.is_null() {
        // SW_RESTORE also brings a window minimized to the taskbar back to its normal place.
        const SW_RESTORE: i32 = 9;
        // SAFETY: `window` was returned by FindWindowW as a top-level window handle.
        unsafe {
            ShowWindow(window, SW_RESTORE);
            SetForegroundWindow(window);
        }
    }
}

#[cfg(not(windows))]
pub fn reveal_running_manager() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_manager_for_the_same_profile_is_refused_until_the_first_exits() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = acquire(dir.path()).expect("first lock").expect("manager");
        assert!(
            acquire(dir.path()).expect("second attempt").is_none(),
            "a second manager must not start"
        );
        drop(first);
        assert!(
            acquire(dir.path()).expect("after exit").is_some(),
            "the lock is released with the manager"
        );
    }

    #[test]
    fn separate_profiles_do_not_lock_each_other() {
        let first = tempfile::tempdir().expect("first dir");
        let second = tempfile::tempdir().expect("second dir");
        let _guard = acquire(first.path()).expect("first").expect("manager");
        assert!(acquire(second.path()).expect("second").is_some());
    }
}
