// Main window subclass runs on the cpui thread. Never borrow Dashboard or
// hold a TLS borrow across Win32 calls (the popup runs a nested message loop).
use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::{Cell, RefCell};

const ID: usize = 0x485343;
const CALLBACK: u32 = 0x8000 + 0x483;
const WM_TIMER: u32 = 0x113;
const WM_NCDESTROY: u32 = 0x82;
const WM_ENDSESSION: u32 = 0x16;
const WM_GETICON: u32 = 0x7f;
const ADD: u32 = 0;
const DELETE: u32 = 2;

// NOTIFYICONDATAW V1 ends immediately after the first 64 WCHARs of szTip.
#[repr(C)]
struct Icon {
    size: u32,
    hwnd: isize,
    id: u32,
    flags: u32,
    message: u32,
    icon: isize,
    tip: [u16; 64],
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn Shell_NotifyIconW(command: u32, data: *const Icon) -> i32;
}
type Proc = unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize;
#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(hwnd: isize, proc: Proc, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(hwnd: isize, proc: Proc, id: usize) -> i32;
    fn DefSubclassProc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterWindowMessageW(s: *const u16) -> u32;
    fn SendMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    fn PostMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> i32;
    fn SetForegroundWindow(hwnd: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
    fn SetTimer(hwnd: isize, id: usize, ms: u32, proc: usize) -> usize;
    fn KillTimer(hwnd: isize, id: usize) -> i32;
    fn GetCursorPos(point: *mut [i32; 2]) -> i32;
    fn CreatePopupMenu() -> isize;
    fn AppendMenuW(menu: isize, flags: u32, id: usize, text: *const u16) -> i32;
    fn TrackPopupMenu(
        menu: isize,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        hwnd: isize,
        rect: usize,
    ) -> i32;
    fn DestroyMenu(menu: isize) -> i32;
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Hide,
    Show,
    Draft,
    Exit,
}
thread_local! {
    static HWND:Cell<isize>=const{Cell::new(0)};
    static ACTIVE:Cell<bool>=const{Cell::new(false)};
    static ENDING:Cell<bool>=const{Cell::new(false)};
    static DRAFT:Cell<bool>=const{Cell::new(true)};
    static NEXT:Cell<Option<Action>>=const{Cell::new(None)};
    static WAKE:RefCell<Option<cpui::Waker>>=const{RefCell::new(None)};
}
pub(super) fn ending() -> bool {
    ENDING.get()
}
fn wake() {
    let waker = WAKE.with_borrow(Clone::clone);
    if let Some(w) = waker {
        w.wake();
    }
}
fn queue(action: Action) {
    if NEXT.get() != Some(Action::Exit) {
        NEXT.set(Some(action));
    }
    wake();
}
pub(super) fn take(waker: cpui::Waker) -> Option<Action> {
    WAKE.with_borrow_mut(|w| *w = Some(waker));
    NEXT.take()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub(crate) fn install(ui: &cpui::Ui) {
    if ui.window() != cpui::Window::MAIN {
        return;
    }
    if let Ok(RawWindowHandle::Win32(h)) = ui.window_handle().map(|h| h.as_raw()) {
        attach(h.hwnd.get());
    }
}
fn attach(hwnd: isize) {
    if HWND.get() == hwnd {
        return;
    }
    // SAFETY: the handle is borrowed from this thread's live main window.
    unsafe {
        let restart = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        if restart != 0 && SetWindowSubclass(hwnd, subclass, ID, restart as usize) != 0 {
            if SetTimer(hwnd, ID, 750, 0) != 0 {
                HWND.set(hwnd);
            } else {
                RemoveWindowSubclass(hwnd, subclass, ID);
            }
        }
    }
}
fn notify(hwnd: isize, command: u32) -> bool {
    let mut data = Icon {
        size: size_of::<Icon>() as u32,
        hwnd,
        id: ID as u32,
        flags: 7,
        message: CALLBACK,
        icon: 0,
        tip: [0; 64],
    };
    // SAFETY: WM_GETICON borrows the resource installed by window_icon;
    // the shell copies the V1 structure synchronously.
    unsafe {
        if command == ADD {
            data.icon = SendMessageW(hwnd, WM_GETICON, 0, 0);
            if data.icon == 0 {
                return false;
            }
            for (to, c) in data.tip.iter_mut().zip("HexScope".encode_utf16()) {
                *to = c;
            }
        }
        Shell_NotifyIconW(command, &data) != 0
    }
}
pub(super) fn remove() {
    if ACTIVE.replace(false) {
        notify(HWND.get(), DELETE);
    }
}
pub(super) fn hide() -> bool {
    let hwnd = HWND.get();
    if hwnd == 0 || ending() {
        return false;
    }
    if !ACTIVE.get() {
        if !notify(hwnd, ADD) {
            return false;
        }
        ACTIVE.set(true);
    }
    queue(Action::Hide);
    true
}
// Hidden windows get SW_SHOW from cpui after their first resumed frame.
pub(super) fn foreground_if_visible() {
    let hwnd = HWND.get();
    unsafe {
        if hwnd != 0 && IsWindowVisible(hwnd) != 0 {
            SetForegroundWindow(hwnd);
        }
    }
}
pub(super) fn restore() {
    remove();
    let hwnd = HWND.get();
    // Restore an iconic window before asking cpui to resume drawing.
    unsafe {
        if hwnd != 0 && IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, 9);
        }
    }
    queue(Action::Show);
}
pub(crate) fn allow_draft(allowed: bool) {
    DRAFT.set(allowed);
}
#[cfg(all(test, feature = "draft-ci"))]
pub(crate) fn probe_menu(shell: bool, allowed: bool) {
    assert_eq!(ACTIVE.get(), shell);
    assert_eq!(DRAFT.get(), allowed);
    if shell {
        unsafe { SendMessageW(HWND.get(), CALLBACK, ID, 0x205) };
    } else {
        menu(HWND.get());
    }
    assert_eq!(NEXT.get(), allowed.then_some(Action::Draft));
}

fn menu(hwnd: isize) {
    // SAFETY: menu and POINT live until TrackPopupMenu returns; TPM_RETURNCMD
    // routes only the private commands below.
    unsafe {
        #[cfg(not(all(test, feature = "draft-ci")))]
        let mut point = [0; 2];
        #[cfg(not(all(test, feature = "draft-ci")))]
        if GetCursorPos(&mut point) == 0 {
            return;
        }
        let menu = CreatePopupMenu();
        if menu == 0 {
            return;
        }
        let command = if AppendMenuW(menu, 0, 1, wide("打开 HexScope").as_ptr()) != 0
            && (!DRAFT.get() || AppendMenuW(menu, 0, 3, wide("打开选人窗口").as_ptr()) != 0)
            && AppendMenuW(menu, 0, 2, wide("退出应用").as_ptr()) != 0
        {
            #[cfg(not(all(test, feature = "draft-ci")))]
            {
                SetForegroundWindow(hwnd);
                TrackPopupMenu(menu, 0x102, point[0], point[1], 0, hwnd, 0)
            }
            // Select from the actual HMENU without driving the desktop pointer.
            #[cfg(all(test, feature = "draft-ci"))]
            {
                unsafe extern "system" {
                    fn GetMenuItemID(menu: isize, pos: i32) -> u32;
                    fn GetMenuItemCount(menu: isize) -> i32;
                }
                let ids: Vec<_> = (0..GetMenuItemCount(menu))
                    .map(|i| GetMenuItemID(menu, i))
                    .collect();
                match ids.as_slice() {
                    [1, 3, 2] => 3,
                    [1, 2] => 0,
                    _ => 1,
                }
            }
        } else {
            1
        };
        DestroyMenu(menu);
        PostMessageW(hwnd, 0, 0, 0);
        match command {
            1 => restore(),
            3 => queue(Action::Draft),
            2 => queue(Action::Exit),
            _ => (),
        }
    }
}
unsafe extern "system" fn subclass(
    hwnd: isize,
    msg: u32,
    w: usize,
    l: isize,
    _: usize,
    restart: usize,
) -> isize {
    match msg {
        CALLBACK if w == ID && ACTIVE.get() => {
            match l {
                0x202 | 0x203 => restore(), // left up or double click
                0x205 => menu(hwnd),
                _ => (),
            }
            return 0;
        }
        WM_TIMER if w == ID => {
            if ACTIVE.get() || unsafe { IsIconic(hwnd) != 0 } {
                wake();
            }
            return 0;
        }
        WM_ENDSESSION if w != 0 => {
            ENDING.set(true);
            remove();
            queue(Action::Exit);
        }
        WM_NCDESTROY => {
            remove();
            HWND.set(0);
            WAKE.with_borrow_mut(|w| *w = None);
            unsafe {
                KillTimer(hwnd, ID);
                RemoveWindowSubclass(hwnd, subclass, ID);
            }
        }
        _ if msg as usize == restart && ACTIVE.get() => {
            if !notify(hwnd, ADD) {
                restore();
            }
        }
        _ => (),
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExW(
            ex: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: isize,
            menu: isize,
            module: isize,
            param: usize,
        ) -> isize;
        fn DestroyWindow(hwnd: isize) -> i32;
        fn LoadIconW(module: isize, name: *const u16) -> isize;
    }

    fn test_window() -> isize {
        // Dedicated top-level window, no Dashboard, user data or game.
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("HexScope tray test").as_ptr(),
                0x80000000,
                0,
                0,
                64,
                64,
                0,
                0,
                0,
                0,
            );
            assert_ne!(hwnd, 0);
            attach(hwnd);
            assert_eq!(HWND.get(), hwnd);
            hwnd
        }
    }

    #[test]
    #[ignore = "requires Windows window messaging"]
    fn window_recovery() {
        unsafe {
            let hwnd = test_window();
            assert!(!hide());
            assert_eq!(NEXT.take(), None);
            // Simulate a lost registration. Missing WM_GETICON forces ADD failure.
            ACTIVE.set(true);
            let restart = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            assert_ne!(restart, 0);
            SendMessageW(hwnd, restart, 0, 0);
            assert_eq!(NEXT.take(), Some(Action::Show));
            assert!(!ACTIVE.get());
            SendMessageW(hwnd, WM_ENDSESSION, 1, 0);
            assert!(ending());
            assert_eq!(NEXT.take(), Some(Action::Exit));
            assert_ne!(DestroyWindow(hwnd), 0);
            assert_eq!(HWND.get(), 0);
        }
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop with Explorer"]
    fn shell_roundtrip() {
        unsafe {
            let hwnd = test_window();
            ShowWindow(hwnd, 4);
            let icon = LoadIconW(0, 32512usize as *const u16);
            assert_ne!(icon, 0);
            SendMessageW(hwnd, 0x80, 0, icon);
            let restart = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            for click in [0x202, 0x203] {
                assert!(hide() && hide());
                assert_eq!(NEXT.take(), Some(Action::Hide));
                assert_ne!(IsWindowVisible(hwnd), 0);
                ShowWindow(hwnd, 0);
                assert_eq!(IsWindowVisible(hwnd), 0);
                assert!(notify(hwnd, DELETE));
                SendMessageW(hwnd, restart, 0, 0);
                assert!(ACTIVE.get());
                SendMessageW(hwnd, CALLBACK, ID, click);
                assert_eq!(NEXT.take(), Some(Action::Show));
                assert!(!ACTIVE.get());
                ShowWindow(hwnd, 4);
                assert_ne!(IsWindowVisible(hwnd), 0);
            }
            assert!(hide());
            SendMessageW(hwnd, 0x80, 0, 0);
            SendMessageW(hwnd, restart, 0, 0);
            assert_eq!(NEXT.take(), Some(Action::Show));
            assert!(!hide());
            SendMessageW(hwnd, 0x80, 0, icon);
            assert!(hide());
            SendMessageW(hwnd, WM_ENDSESSION, 1, 0);
            assert!(ending() && !ACTIVE.get());
            assert_eq!(NEXT.take(), Some(Action::Exit));
            assert_ne!(DestroyWindow(hwnd), 0);
            assert_eq!(HWND.get(), 0);
        }
    }
}
