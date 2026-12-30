use core_model::OverlayState;
pub const CHOICE_TTL: std::time::Duration = std::time::Duration::from_secs(2);

pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
pub trait Overlay {
    fn recognize(&self, region: Region) -> Vec<i64>;
    fn present(&mut self, state: &OverlayState);
}
#[cfg(target_os = "windows")]
pub struct WindowsOverlay;
#[cfg(target_os = "windows")]
pub use WindowsOverlay as NativeOverlay;
#[cfg(not(target_os = "windows"))]
pub struct NativeOverlay;
impl Overlay for NativeOverlay {
    fn recognize(&self, _: Region) -> Vec<i64> {
        vec![]
    }
    fn present(&mut self, _: &OverlayState) {}
}
pub mod companion;
#[cfg(any(windows, test))]
mod inference;
#[cfg(any(windows, test))]
mod reader;
pub mod screen;
#[cfg(windows)]
pub fn game_active(screen: &screen::Screen, hwnd: usize) -> bool {
    screen.game_active(hwnd)
}

#[cfg(test)]
mod installed_smoke;

#[derive(Clone, Copy, Debug)]
pub enum DiagEvent {
    Window {
        kind: u8, // 0 draft, 1 HUD, 2 choice button
        index: usize,
        total: usize,
        visible: bool,
        topmost: bool,
        width: i32,
        height: i32,
        error: u32,
    },
    Capture {
        width: i32,
        height: i32,
        mean_rgb: Option<[u8; 3]>,
        masks: usize,
        bright: bool,
    },
    Draft {
        blocked_tiles: usize,
    },
    Occlusion {
        skipped: u32,
        blocked: u32,
    },
}

static DIAG: std::sync::OnceLock<fn(DiagEvent)> = std::sync::OnceLock::new();

/// Called synchronously on the observing thread. Returns false if already installed.
pub fn set_diag_hook(hook: fn(DiagEvent)) -> bool {
    DIAG.set(hook).is_ok()
}

#[cfg(any(windows, test))]
fn diagnose(event: DiagEvent) {
    if let Some(hook) = DIAG.get() {
        let _ = std::panic::catch_unwind(|| hook(event));
    }
}

#[cfg(any(windows, test))]
mod capture;

#[cfg(windows)]
static GAME_WINDOWS: std::sync::Mutex<(isize, isize)> = std::sync::Mutex::new((0, 0));
#[cfg(windows)]
pub fn game_foreground() -> isize {
    foreground_target().unwrap_or_default()
}

/// None means Windows has no foreground window. An invalid HUD target is Some(0).
#[cfg(windows)]
pub fn foreground_target() -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let front = GetForegroundWindow() as isize;
        let (hud, game) = *GAME_WINDOWS.lock().unwrap();
        if front == 0 {
            return None;
        }
        if front != hud {
            return Some(front);
        }
        let h = game as _;
        if IsWindow(h) != 0 && IsWindowVisible(h) != 0 && IsIconic(h) == 0 {
            Some(game)
        } else {
            Some(0)
        }
    }
}
