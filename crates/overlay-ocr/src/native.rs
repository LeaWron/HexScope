use super::*;
use crate::companion::{Hud, Mode};
use std::{
    mem::{size_of, zeroed},
    ptr::null_mut,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::Threading::*,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};
type R<T> = Result<T, String>;
const LOST: &str = "未检测到前台游戏窗口";
const FAIL: &str = "客户区截图失败";
const DRAW: &str = "浮条显示失败";
/// A top-down RGBA card band, with coordinates relative to that band.
pub fn recognize_rgba(w: u32, h: u32, data: &[u8]) -> R<Vec<OcrLine>> {
    thread_local! {static PIPE:std::cell::RefCell<Pipeline>=Default::default();}
    PIPE.with(|pipe| {
        let mut pipe = pipe.borrow_mut();
        let result = pipe.read(w, h, data);
        pipe.reader.reset();
        result
    })
}
#[derive(Copy, Clone, PartialEq)]
struct Target {
    win: usize,
    pid: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
struct Dpi(DPI_AWARENESS_CONTEXT);
impl Dpi {
    fn enter() -> R<Self> {
        let old =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if old.is_null() {
            Err("系统不支持每显示器 DPI V2 缩放".into())
        } else {
            Ok(Self(old))
        }
    }
}
impl Drop for Dpi {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}
fn foreground() -> Option<Target> {
    unsafe {
        let win = GetForegroundWindow();
        if win.is_null() || IsWindowVisible(win) == 0 || IsIconic(win) != 0 {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(win, &mut pid);
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return None;
        }
        let mut buf = [0; 1024];
        let mut n = 1024;
        let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(p);
        if ok == 0 || !game(&buf[..n as usize]) {
            return None;
        }
        let mut rect = zeroed();
        let mut pt = zeroed();
        if GetClientRect(win, &mut rect) == 0
            || ClientToScreen(win, &mut pt) == 0
            || GetForegroundWindow() != win
        {
            return None;
        }
        Some(Target {
            win: win as usize,
            pid,
            x: pt.x,
            y: pt.y,
            w: rect.right,
            h: rect.bottom,
        })
    }
}
impl Target {
    fn check(self) -> R<()> {
        if foreground() == Some(self) {
            Ok(())
        } else {
            Err(LOST.into())
        }
    }
    // Fail closed if a higher window could cover the sampled client band.
    fn visible_band(self, x: i32, y: i32, w: i32, h: i32) -> bool {
        unsafe {
            let mut above = self.win as HWND;
            for _ in 0..256 {
                above = GetWindow(above, GW_HWNDPREV);
                if above.is_null() {
                    return self.check().is_ok();
                }
                if IsWindowVisible(above) == 0 || IsIconic(above) != 0 {
                    continue;
                }
                let mut r = zeroed();
                if GetWindowRect(above, &mut r) == 0 {
                    return false;
                }
                if r.left < self.x + x + w
                    && r.right > self.x + x
                    && r.top < self.y + y + h
                    && r.bottom > self.y + y
                {
                    return false;
                }
            }
            false
        }
    }
    fn uncovered(self) -> R<()> {
        self.check()?;
        let [x, y, w, h] = crop(self.w, self.h).ok_or(FAIL)?;
        if self.visible_band(x, y, w, h) {
            Ok(())
        } else {
            Err(FAIL.into())
        }
    }
    fn read(self, screen: &mut Screen) -> R<Vec<OcrLine>> {
        let [x, y, w, h] = crop(self.w, self.h).ok_or("游戏窗口尺寸不支持")?;
        let pixels = self.region([x, y, w, h])?;
        let mut lines = screen.pipe.read(w as _, h as _, &pixels)?;
        self.uncovered()?;
        for l in &mut lines {
            l.x = (x as f32 + l.x * w as f32) / self.w as f32;
            l.y = (y as f32 + l.y * h as f32) / self.h as f32;
            l.width *= w as f32 / self.w as f32;
            l.height *= h as f32 / self.h as f32;
        }
        Ok(lines)
    }
}

struct Bars {
    windows: Vec<HWND>,
    font: HFONT,
}
impl Drop for Bars {
    fn drop(&mut self) {
        unsafe {
            for w in self.windows.drain(..) {
                DestroyWindow(w);
            }
            DeleteObject(self.font);
        }
    }
}
impl Bars {
    fn show(t: Target, hints: &[Hint], active: impl Fn() -> bool) -> R<Self> {
        unsafe {
            let positions = (0..hints.len())
                .map(|i| layout(t.w, t.h, hints, i))
                .collect::<Option<Vec<_>>>()
                .ok_or(DRAW)?;
            let narrow = positions.iter().map(|p| p.1).min().ok_or(DRAW)?;
            let size = (t.h / 60).clamp(12, 36).min((narrow / 8).max(11));
            let font = CreateFontW(
                -size,
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                windows_sys::core::w!("Microsoft YaHei UI"),
            );
            if font.is_null() {
                return Err(DRAW.into());
            }
            let mut bars = Self {
                windows: vec![],
                font,
            };
            for (h, (x, width)) in hints.iter().zip(positions) {
                if !(0.0..=1.0).contains(&h.x)
                    || !(0.0..=1.0).contains(&h.y)
                    || h.text.contains('\0')
                    || h.text.len() > 1024
                {
                    return Err(DRAW.into());
                }
                let mut text: Vec<u16> =
                    format!("{}{}\0", if h.preferred { "★ " } else { "" }, h.text)
                        .encode_utf16()
                        .collect();

                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: width - 8,
                    bottom: 0,
                };
                let win = CreateWindowExW(
                    WS_EX_TOPMOST
                        | WS_EX_NOACTIVATE
                        | WS_EX_TRANSPARENT
                        | WS_EX_LAYERED
                        | WS_EX_TOOLWINDOW,
                    windows_sys::core::w!("STATIC"),
                    text.as_ptr(),
                    WS_POPUP | 0x81, // SS_CENTER | SS_NOPREFIX
                    0,
                    0,
                    width,
                    size,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                );
                if win.is_null() {
                    return Err(DRAW.into());
                }
                bars.windows.push(win);
                SendMessageW(win, WM_SETFONT, font as usize, 0);
                let dc = GetDC(win);
                if dc.is_null() {
                    return Err(DRAW.into());
                }
                let old = SelectObject(dc, font);
                let height = DrawTextW(
                    dc,
                    text.as_mut_ptr(),
                    -1,
                    &mut rect,
                    DT_CALCRECT | DT_WORDBREAK | DT_CENTER | DT_NOPREFIX,
                );
                SelectObject(dc, old);
                ReleaseDC(win, dc);
                if height <= 0
                    || height + 6 > t.h / 4
                    || rect.right > width
                    || SetLayeredWindowAttributes(win, 0, 232, LWA_ALPHA) == 0
                {
                    return Err(DRAW.into());
                }
                let y = bar_top(t.w, t.h, h.y, height + 6).ok_or(DRAW)?;
                t.uncovered()?;
                if !active() {
                    return Err(DRAW.into());
                }
                if SetWindowPos(
                    win,
                    HWND_TOPMOST,
                    t.x + x,
                    t.y + y,
                    width,
                    height + 6,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                ) == 0
                {
                    return Err(DRAW.into());
                }
            }
            t.uncovered()?;
            Ok(bars)
        }
    }
}

#[derive(Default)]
struct Display {
    stop: Option<mpsc::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Display {
    fn stop(&mut self) -> bool {
        self.stop.take();
        let start = Instant::now();
        if let Some(w) = &self.worker {
            while !w.is_finished() {
                if start.elapsed() >= Duration::from_millis(80) {
                    return false;
                }
                thread::sleep(Duration::from_millis(2));
            }
        }
        self.worker.take();
        true
    }
}
pub struct Screen {
    visibility: usize,
    pipe: Pipeline,
    target: Option<(Target, Instant)>,
    display: Display,
}
impl Screen {
    pub fn new() -> Self {
        Self {
            target: None,
            visibility: 0,
            pipe: Pipeline::default(),
            display: Display::default(),
        }
    }
    pub fn set_titles(&mut self, titles: &[String]) {
        self.clear();
        self.pipe.reader.set_titles(titles);
    }
    pub fn clear(&mut self) {
        self.display.stop();
        self.pipe.reader.reset();
        self.target = None;
    }
    pub fn capture(&mut self) -> R<Vec<OcrLine>> {
        let visibility = Hud::visibility(Mode::Game);
        if self.visibility != visibility {
            self.visibility = visibility;
            self.clear();
            return Err("识别结果已过期".into());
        }
        let result = (|| {
            let _dpi = Dpi::enter()?;
            let t = foreground().ok_or(LOST)?;
            if self
                .target
                .is_some_and(|(old, at)| old != t || remaining(at.elapsed()).is_none())
            {
                return Err("识别结果已过期".into());
            }
            let sampled = Instant::now();
            let lines = t.read(self)?;
            // The bar monitor may have observed a transient loss of focus or
            // occlusion between polls, even if the same target is back now.
            if self
                .display
                .worker
                .as_ref()
                .is_some_and(thread::JoinHandle::is_finished)
                || remaining(sampled.elapsed()).is_none()
            {
                return Err("识别结果已过期".into());
            }
            self.target = Some((t, sampled));
            Ok(lines)
        })();
        if result.is_err() {
            self.clear()
        }
        result
    }
    pub fn capture_band(&mut self) -> R<(Vec<OcrLine>, f32)> {
        let lines = self.capture()?;
        let (t, _) = self.target.ok_or(LOST)?;
        let width = crop(t.w, t.h).ok_or(FAIL)?[2];
        Ok((lines, width as f32 / (t.w * 88 / 100) as f32))
    }
    pub fn present(&mut self, hints: &[Hint]) -> R<()> {
        if !self.display.stop() {
            return Err(DRAW.into());
        }
        let epoch = self.visibility;
        let visible = move || Hud::bars_visible(epoch);
        if !visible() || hints.is_empty() {
            return Ok(());
        }
        if hints.len() > 4 {
            return Err(DRAW.into());
        }
        let (t, sampled) = self.target.ok_or(LOST)?;
        let budget = remaining(sampled.elapsed()).ok_or("识别结果已过期")?;
        let hints = hints.to_vec();
        let (tx, rx) = mpsc::channel();
        let (ready, result) = mpsc::channel();
        let worker = thread::Builder::new()
            .spawn(move || {
                let init = || {
                    let dpi = Dpi::enter()?;
                    t.uncovered()?;
                    Ok((
                        dpi,
                        Bars::show(t, &hints, || {
                            visible()
                                && remaining(sampled.elapsed()).is_some()
                                && matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty))
                        })?,
                    ))
                };
                let (_dpi, _bars) = match init() {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                if remaining(sampled.elapsed()).is_none() || ready.send(Ok(())).is_err() {
                    return;
                }
                while visible() {
                    unsafe {
                        let mut msg = zeroed();
                        for _ in 0..64 {
                            if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                                break;
                            }
                            if msg.message == WM_QUIT {
                                return;
                            }
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                    let Some(left) = remaining(sampled.elapsed()) else {
                        break;
                    };
                    if !matches!(
                        rx.recv_timeout(left.min(Duration::from_millis(20))),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) || remaining(sampled.elapsed()).is_none()
                        || t.uncovered().is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|_| DRAW)?;
        self.display = Display {
            worker: Some(worker),
            stop: Some(tx),
        };
        let status = result
            .recv_timeout(budget.min(Duration::from_millis(400)))
            .unwrap_or_else(|_| Err(DRAW.into()));
        if status.is_err() {
            self.clear()
        }
        status
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Target {
    fn region(self, [x, y, w, h]: [i32; 4]) -> R<Vec<u8>> {
        let (a, b) = (w, h);
        let mut pixels = vec![0u8; (a * b * 4) as usize];
        unsafe {
            let win = self.win as HWND;
            let dc = GetDC(win);
            if dc.is_null() {
                return Err(FAIL.into());
            }
            let mem = CreateCompatibleDC(dc);
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = a;
            info.bmiHeader.biHeight = -b;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = null_mut();
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let ok = if !mem.is_null() && !bmp.is_null() && !bits.is_null() {
                let old = SelectObject(mem, bmp);
                let success = !old.is_null()
                    && self.visible_band(x, y, w, h)
                    && BitBlt(mem, 0, 0, a, b, dc, x, y, SRCCOPY) != 0
                    && GdiFlush() != 0
                    && self.visible_band(x, y, w, h);
                if success {
                    std::ptr::copy_nonoverlapping(bits.cast(), pixels.as_mut_ptr(), pixels.len())
                }
                SelectObject(mem, old);
                success
            } else {
                false
            };
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            if !mem.is_null() {
                DeleteDC(mem);
            }
            ReleaseDC(win, dc);
            if !ok {
                return Err(FAIL.into());
            }
        }
        if !rgba(&mut pixels) {
            return Err("游戏画面不可用".into());
        }
        self.check()?;
        Ok(pixels)
    }
}

impl Screen {
    pub(crate) fn observe_active(&self, win: usize) -> bool {
        let Ok(_dpi) = Dpi::enter() else { return false };
        foreground().is_some_and(|t| t.win == win)
    }
    pub(crate) fn observe_lines(
        &mut self,
        layout: &crate::observe::Layout,
    ) -> Option<(usize, Vec<String>)> {
        let _dpi = Dpi::enter().ok()?;
        let t = foreground()?;
        crop(t.w, t.h)?;
        let start = Instant::now();
        let mut regions = Vec::new();
        let mut read = |r: crate::observe::Rect| -> Option<String> {
            if start.elapsed() > Duration::from_millis(350) {
                return None;
            }
            let rect = r.pixels(t.w, t.h)?;
            regions.push(rect);
            let data = t.region(rect).ok()?;
            crate::observe::line(&data, rect[2] as usize, rect[3] as usize, |input, width| {
                self.pipe.engine.get_or_init(crate::inference::Engine::new);
                self.pipe
                    .engine
                    .get_mut()?
                    .as_mut()
                    .ok()?
                    .infer(input, width)
                    .ok()
            })
        };
        let lines = layout.scan(&mut read);
        if start.elapsed() > Duration::from_millis(400)
            || !regions
                .into_iter()
                .all(|[x, y, w, h]| t.visible_band(x, y, w, h))
        {
            return None;
        }
        Some((t.win, lines))
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetAsyncKeyState(key: i32) -> i16;
}

fn board_down() -> bool {
    unsafe { GetAsyncKeyState(9) < 0 && GetAsyncKeyState(0x12) >= 0 }
}

pub(crate) fn board_input(
    win: usize,
    locating: bool,
) -> Option<([i32; 6], bool, Option<[i32; 2]>)> {
    let _dpi = Dpi::enter().ok()?;
    let t = foreground().filter(|t| t.win == win)?;
    let down = board_down();
    let point = if locating && down {
        let mut p = POINT { x: 0, y: 0 };
        if unsafe { GetCursorPos(&mut p) } == 0 || !t.visible_band(p.x - t.x, p.y - t.y, 1, 1) {
            return None;
        }
        Some([p.x - t.x, p.y - t.y])
    } else {
        None
    };
    t.check().ok()?;
    Some((
        [
            t.x,
            t.y,
            t.w,
            t.h,
            t.pid as i32,
            unsafe { GetDpiForWindow(t.win as HWND) } as i32,
        ],
        down,
        point,
    ))
}

pub(crate) fn board_tile(win: usize, key: [i32; 6], rect: [i32; 4]) -> Option<Vec<u8>> {
    let _dpi = Dpi::enter().ok()?;
    let t = foreground()?;
    let [x, y, w, h] = rect;
    if t.win != win
        || [
            t.x,
            t.y,
            t.w,
            t.h,
            t.pid as i32,
            unsafe { GetDpiForWindow(t.win as HWND) } as i32,
        ] != key
        || x < 0
        || y < 0
        || !(12..=128).contains(&w)
        || h != w
        || x > t.w - w
        || y > t.h - h
        || !board_down()
    {
        return None;
    }
    let bytes = match t.region(rect) {
        Ok(v) => v,
        Err(e) if e == "游戏画面不可用" => Vec::new(), // black empty slot
        Err(_) => return None,
    };
    (board_down() && t.check().is_ok()).then_some(bytes)
}
