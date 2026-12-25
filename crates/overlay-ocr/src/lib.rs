use core_model::OverlayState;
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
