use super::checked;
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
        FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    },
    System::Threading::WaitForSingleObject,
};

pub(super) struct Notification(HANDLE);
impl Notification {
    pub(super) fn open(dir: &Path) -> Option<Self> {
        if !checked(dir).ok().flatten()?.is_dir() {
            return None;
        }
        let name: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
        if name[..name.len() - 1].contains(&0) {
            return None;
        }
        // The terminated buffer lives through this synchronous, nonrecursive call.
        let h = unsafe {
            FindFirstChangeNotificationW(
                name.as_ptr(),
                0,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE,
            )
        };
        (h != INVALID_HANDLE_VALUE && !h.is_null()).then(|| Self(h))
    }
    pub(super) fn poll(&mut self) -> Option<bool> {
        // This worker owns the live handle. Rearm before sampling any targets.
        match unsafe { WaitForSingleObject(self.0, 0) } {
            WAIT_TIMEOUT => Some(false),
            WAIT_OBJECT_0 if unsafe { FindNextChangeNotification(self.0) } != 0 => Some(true),
            _ => None,
        }
    }
}
impl Drop for Notification {
    fn drop(&mut self) {
        unsafe {
            FindCloseChangeNotification(self.0);
        }
    }
}
