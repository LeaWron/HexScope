use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, sync::OnceLock};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> isize;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn LoadImageW(
        module: isize,
        name: *const u16,
        kind: u32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> isize;
    fn GetSystemMetrics(index: i32) -> i32;
    fn SendMessageW(hwnd: isize, message: u32, param: usize, icon: isize) -> isize;
}

pub fn install(ui: &cpui::Ui) {
    thread_local! { static INSTALLED: Cell<isize> = const { Cell::new(0) }; }
    if ui.window() != cpui::Window::MAIN {
        return;
    }
    let Ok(RawWindowHandle::Win32(window)) = ui.window_handle().map(|h| h.as_raw()) else {
        return;
    };
    let hwnd = window.hwnd.get();
    if INSTALLED.replace(hwnd) == hwnd {
        return;
    }

    // WM_SETICON borrows each HICON. Keep both until process exit, without
    // LR_SHARED (which can return the first size for both requests).
    static ICONS: OnceLock<[isize; 2]> = OnceLock::new();
    const WM_SETICON: u32 = 0x80;
    const IMAGE_ICON: u32 = 1;
    // SAFETY: cpui lends its live main HWND on the UI thread. Resource 1
    // belongs to this executable. Never destroy the previous owner's icons.
    unsafe {
        let icons = ICONS.get_or_init(|| {
            let module = GetModuleHandleW(std::ptr::null());
            if module == 0 {
                return [0; 2];
            }
            // SM_CXSMICON / SM_CYSMICON, then SM_CXICON / SM_CYICON.
            [(49, 50), (11, 12)].map(|(x, y)| {
                LoadImageW(
                    module,
                    1usize as *const u16,
                    IMAGE_ICON,
                    GetSystemMetrics(x),
                    GetSystemMetrics(y),
                    0,
                )
            })
        });
        for (kind, &icon) in icons.iter().enumerate() {
            if icon != 0 {
                SendMessageW(hwnd, WM_SETICON, kind, icon);
            }
        }
    }
}
