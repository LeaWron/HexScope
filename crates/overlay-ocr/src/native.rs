use super::*;
use crate::companion::{Hud, LayerId, Mode};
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
    recognize_band(w, h, data, false)
}

pub(crate) fn recognize_draft_rgba(w: u32, h: u32, data: &[u8]) -> R<Vec<OcrLine>> {
    recognize_band(w, h, data, true)
}

fn recognize_band(w: u32, h: u32, data: &[u8], draft: bool) -> R<Vec<OcrLine>> {
    thread_local! {static PIPE:std::cell::RefCell<Pipeline>=Default::default();}
    PIPE.with(|pipe| {
        let mut pipe = pipe.borrow_mut();
        pipe.reader.draft = draft;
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
    use std::sync::atomic::{AtomicU8, Ordering};
    static STATE: AtomicU8 = AtomicU8::new(0);
    let mut failure = 0;
    let target = query_foreground(&mut failure);
    if STATE.swap(failure, Ordering::Relaxed) != failure {
        eprintln!(
            "前台窗口查询：{}",
            [
                "恢复正常",
                "获取进程 ID 失败",
                "打开进程失败",
                "读取进程路径失败",
                "读取客户区失败",
                "转换屏幕坐标失败"
            ][failure as usize]
        );
    }
    target
}
fn query_foreground(failure: &mut u8) -> Option<Target> {
    unsafe {
        let win = crate::game_foreground() as HWND;
        if win.is_null() || IsWindowVisible(win) == 0 || IsIconic(win) != 0 {
            return None;
        }
        let mut pid = 0;
        if GetWindowThreadProcessId(win, &mut pid) == 0 {
            *failure = 1;
            return None;
        }
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            *failure = 2;
            return None;
        }
        let mut buf = [0; 1024];
        let mut n = 1024;
        let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(p);
        if ok == 0 {
            *failure = 3;
            return None;
        }
        if !game(&buf[..n as usize]) {
            return None;
        }
        let mut rect = zeroed();
        let mut pt = zeroed();
        if GetClientRect(win, &mut rect) == 0 {
            *failure = 4;
            return None;
        }
        if ClientToScreen(win, &mut pt) == 0 {
            *failure = 5;
            return None;
        }
        if crate::game_foreground() as HWND != win {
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
        let band = crate::companion::Rect { x, y, w, h };
        crate::companion::scan_above(
            self.win as HWND,
            (self.x, self.y),
            |_| false,
            |r| !band.intersects(r),
        ) && self.check().is_ok()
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
    fn read(self, screen: &mut Screen) -> R<(R<Vec<OcrLine>>, bool)> {
        let [x, y, w, h] = crop(self.w, self.h).ok_or("游戏窗口尺寸不支持")?;
        let top = super::shop_top(self.h);
        let mut pixels = self.region([0, top, self.w, y + h - top])?;
        let shop = super::shop_strip(self.h, self.w, &pixels);
        // Repack only the original card crop in place for OCR and face sampling.
        let stride = self.w as usize * 4;
        let row = w as usize * 4;
        for i in 0..h as usize {
            let start = ((y - top) as usize + i) * stride + x as usize * 4;
            pixels.copy_within(start..start + row, i * row);
        }
        pixels.truncate(row * h as usize);
        let result = screen.pipe.read(w as _, h as _, &pixels);
        self.uncovered()?;
        let mut lines = match result {
            Ok(lines) => lines,
            Err(error) => return Ok((Err(error), shop)),
        };
        screen.face.update(w as usize, h as usize, &pixels, &lines);
        for l in &mut lines {
            l.x = (x as f32 + l.x * w as f32) / self.w as f32;
            l.y = (y as f32 + l.y * h as f32) / self.h as f32;
            l.width *= w as f32 / self.w as f32;
            l.height *= h as f32 / self.h as f32;
        }
        Ok((Ok(lines), shop))
    }
}

struct Button {
    layer: LayerId,
    hint: Hint,
    offer: Vec<i64>,
    origin: (i32, i32),
    rect: crate::companion::Rect,
    font: i32,
    hover: std::cell::Cell<bool>,
    pressed: std::cell::Cell<bool>,
    send: mpsc::Sender<(i64, Vec<i64>)>,
}
impl Button {
    fn paint(&self, hwnd: HWND) -> bool {
        let h = &self.hint;
        let text = if h.selected {
            format!("✓ 已选  {}", h.text)
        } else {
            h.text.clone()
        };
        crate::companion::badge(
            self.layer,
            hwnd,
            self.origin,
            self.rect,
            self.font,
            text,
            h.preferred || h.selected,
            self.hover.get(),
        )
    }
}
#[repr(C)]
struct Tracking {
    size: u32,
    flags: u32,
    hwnd: HWND,
    time: u32,
}
#[link(name = "user32")]
unsafe extern "system" {
    fn TrackMouseEvent(event: *mut Tracking) -> i32;
}
const WM_MOUSELEAVE: u32 = 0x02a3;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
}
unsafe extern "system" fn hint_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_MOUSEACTIVATE {
            return MA_NOACTIVATE as isize;
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Button;
        if !ptr.is_null() {
            let b = &*ptr;
            match msg {
                WM_MOUSEMOVE if !b.hover.replace(true) => {
                    TrackMouseEvent(&mut Tracking {
                        size: size_of::<Tracking>() as _,
                        flags: 2,
                        hwnd,
                        time: 0,
                    });
                    b.paint(hwnd);
                }
                WM_MOUSELEAVE => {
                    b.hover.set(false);
                    b.pressed.set(false);
                    b.paint(hwnd);
                }
                WM_LBUTTONDOWN => b.pressed.set(true),
                WM_LBUTTONUP if b.pressed.replace(false) && b.hint.id > 0 => {
                    let _ = b.send.send((b.hint.id, b.offer.clone()));
                }
                _ => return DefWindowProcW(hwnd, msg, w, l),
            }
            return 0;
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}
struct Bars {
    buttons: Vec<Box<Button>>,
    windows: Vec<HWND>,
}
impl Drop for Bars {
    fn drop(&mut self) {
        unsafe {
            for w in self.windows.drain(..) {
                DestroyWindow(w);
                crate::capture::drawn::remove(w);
            }
        }
    }
}
impl Bars {
    fn show(
        t: Target,
        hints: &[Hint],
        send: mpsc::Sender<(i64, Vec<i64>)>,
        active: impl Fn() -> bool,
    ) -> R<Self> {
        Self::show_checked(t, hints, send, active, || t.uncovered())
    }

    fn show_checked(
        t: Target,
        hints: &[Hint],
        send: mpsc::Sender<(i64, Vec<i64>)>,
        active: impl Fn() -> bool,
        uncovered: impl Fn() -> R<()>,
    ) -> R<Self> {
        unsafe {
            PeekMessageW(&mut zeroed(), null_mut(), 0, 0, PM_NOREMOVE);
            let row = badge_row(
                t.w,
                t.h,
                hints,
                GetDpiForWindow(t.win as HWND),
                Hud::game_style(),
            )
            .ok_or(DRAW)?;
            let width = row.width;
            let font = row.font;
            let class = windows_sys::core::w!("HexScopeChoiceButton");
            let instance = GetModuleHandleW(null_mut());
            static REGISTERED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if !*REGISTERED.get_or_init(|| {
                RegisterClassW(&WNDCLASSW {
                    lpszClassName: class,
                    hInstance: instance,
                    lpfnWndProc: Some(hint_proc),
                    hCursor: LoadCursorW(null_mut(), IDC_HAND),
                    ..zeroed()
                }) != 0
            }) {
                return Err(DRAW.into());
            }
            let mut bars = Self {
                windows: vec![],
                buttons: vec![],
            };
            for (h, x) in hints.iter().zip(row.left) {
                if !(0.0..=1.0).contains(&h.x)
                    || !(0.0..=1.0).contains(&h.y)
                    || h.text.contains('\0')
                    || h.text.len() > 1024
                {
                    return Err(DRAW.into());
                }
                let (text, font, height) = fit_badge(
                    &h.text,
                    width,
                    (182 * t.h / 1080).min((h.y * t.h as f32).round() as i32),
                    font,
                )
                .ok_or(DRAW)?;
                let y = bar_top(t.h, h.y, height).ok_or(DRAW)?;
                let layer = LayerId(2, bars.windows.len(), hints.len());
                let win = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TOOLWINDOW,
                    class,
                    null_mut(),
                    WS_POPUP,
                    t.x + x,
                    t.y + y,
                    width,
                    height,
                    null_mut(),
                    null_mut(),
                    instance,
                    null_mut(),
                );
                if win.is_null() {
                    layer.report(win, GetLastError());
                    return Err(DRAW.into());
                }
                bars.windows.push(win);
                uncovered()?;
                let rect = crate::companion::Rect {
                    x,
                    y,
                    w: width,
                    h: height,
                };
                let button = Box::new(Button {
                    layer,
                    hint: Hint { text, ..h.clone() },
                    offer: hints.iter().map(|hint| hint.id).collect(),
                    origin: (t.x, t.y),
                    rect,
                    font,
                    hover: Default::default(),
                    pressed: Default::default(),
                    send: send.clone(),
                });
                SetLastError(0);
                if SetWindowLongPtrW(win, GWLP_USERDATA, (&*button as *const Button) as isize) == 0
                {
                    let error = GetLastError();
                    if error != 0 {
                        layer.report(win, error);
                        return Err(DRAW.into());
                    }
                }
                bars.buttons.push(button);
                if !active() || !bars.buttons.last().unwrap().paint(win) {
                    return Err(DRAW.into());
                }
            }
            uncovered()?;
            Ok(bars)
        }
    }
}

enum DisplayCommand {
    Refresh(Instant),
    Replace(Instant, Vec<Hint>, mpsc::Sender<R<()>>),
}

#[derive(Default)]
struct Display {
    refresh: Option<mpsc::Sender<DisplayCommand>>,
    hints: Vec<Hint>,
    style: crate::companion::GameStyle,
    worker: Option<thread::JoinHandle<()>>,
}
impl Display {
    fn stop(&mut self) -> bool {
        self.refresh.take();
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
    clicks: (
        mpsc::Sender<(i64, Vec<i64>)>,
        mpsc::Receiver<(i64, Vec<i64>)>,
    ),
    shop: Option<bool>,
    face: CardFace,
    visibility: usize,
    pipe: Pipeline,
    target: Option<(Target, Instant)>,
    display: Display,
}
impl Screen {
    pub(crate) fn game_active(&self, win: usize) -> bool {
        let Ok(_dpi) = Dpi::enter() else { return false };
        foreground().is_some_and(|t| t.win == win)
    }
    pub fn hint_events(&mut self) -> mpsc::Receiver<(i64, Vec<i64>)> {
        std::mem::replace(&mut self.clicks.1, mpsc::channel().1)
    }
    pub fn take_clicked_hint(&mut self) -> Option<i64> {
        self.clicks.1.try_recv().ok().map(|(id, _)| id)
    }
    pub fn new() -> Self {
        Self {
            clicks: mpsc::channel(),
            target: None,
            visibility: 0,
            shop: None,
            face: Default::default(),
            pipe: Pipeline::default(),
            display: Display::default(),
        }
    }
    pub fn set_titles(&mut self, titles: &[String]) {
        self.clear();
        self.pipe.set_titles(titles);
    }
    pub fn clear(&mut self) {
        self.shop = None;
        self.display.stop();
        self.pipe.reader.reset();
        self.face = Default::default();
        self.target = None;
    }
    pub fn shop_open(&self) -> Option<bool> {
        self.shop
    }
    pub fn capture(&mut self) -> R<Vec<OcrLine>> {
        self.shop = None;
        let visibility = Hud::visibility(Mode::Game);
        if self.visibility != visibility {
            self.visibility = visibility;
            self.clear();
            return Err("识别结果已过期".into());
        }
        let result: R<R<Vec<OcrLine>>> = (|| {
            let _dpi = Dpi::enter()?;
            let t = foreground().ok_or(LOST)?;
            if self
                .target
                .is_some_and(|(old, at)| old != t || remaining(at.elapsed()).is_none())
            {
                return Err("识别结果已过期".into());
            }
            let sampled = Instant::now();
            let (lines, shop) = t.read(self)?;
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
            self.shop = Some(shop);
            Ok(lines)
        })();
        if result.is_err() {
            self.clear()
        }
        result?
    }
    pub fn exact_trio(&self) -> bool {
        self.pipe.reader.exact_trio()
    }
    /// Full-client fractions and the horizontal matching scale from the same
    /// physical client. Pass the scale unchanged to both matcher and tracker.
    pub fn capture_band(&mut self) -> R<(Vec<OcrLine>, f32)> {
        let lines = self.capture()?;
        if self.pipe.reader.missed_titles || (lines.is_empty() && self.face.retained) {
            return Err("未读齐卡名".into());
        }
        let (t, _) = self.target.ok_or(LOST)?;
        let scale = horizontal_scale(t.w, t.h).ok_or(FAIL)?;
        Ok((lines, scale))
    }
    pub fn present(&mut self, hints: &[Hint]) -> R<()> {
        let epoch = self.visibility;
        let visible = move || Hud::bars_visible(epoch);
        let style = Hud::game_style();
        // Keep the same HWND across OCR samples so a press can span frames.
        if visible()
            && self.display.style == style
            && self.display.hints == hints
            && let Some((_, sampled)) = self.target
            && remaining(sampled.elapsed()).is_some()
            && let Some(tx) = &self.display.refresh
            && tx.send(DisplayCommand::Refresh(sampled)).is_ok()
        {
            return Ok(());
        }
        if visible()
            && hints.len() <= 4
            && let Some((_, sampled)) = self.target
            && let Some(budget) = remaining(sampled.elapsed())
            && let Some(tx) = &self.display.refresh
        {
            let (ready, result) = mpsc::channel();
            if tx
                .send(DisplayCommand::Replace(sampled, hints.to_vec(), ready))
                .is_ok()
            {
                let status = result
                    .recv_timeout(budget.min(Duration::from_millis(400)))
                    .unwrap_or_else(|_| Err(DRAW.into()));
                if status.is_ok() {
                    self.display.hints = hints.to_vec();
                    self.display.style = style;
                } else {
                    self.clear();
                }
                return status;
            }
        }
        if !self.display.stop() {
            return Err(DRAW.into());
        }
        if !visible() || hints.is_empty() {
            return Ok(());
        }
        if hints.len() > 4 {
            return Err(DRAW.into());
        }
        let (t, sampled) = self.target.ok_or(LOST)?;
        let budget = remaining(sampled.elapsed()).ok_or("识别结果已过期")?;
        self.display.hints = hints.to_vec();
        let hints = hints.to_vec();
        let send = self.clicks.0.clone();
        let (tx, rx) = mpsc::channel();
        let (ready, result) = mpsc::channel();
        let worker = thread::Builder::new()
            .spawn(move || {
                let init = || {
                    let dpi = Dpi::enter()?;
                    t.uncovered()?;
                    Ok((
                        dpi,
                        Bars::show(t, &hints, send.clone(), || {
                            visible()
                                && remaining(sampled.elapsed()).is_some()
                                && matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty))
                        })?,
                    ))
                };
                let (_dpi, mut bars) = match init() {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                if remaining(sampled.elapsed()).is_none() || ready.send(Ok(())).is_err() {
                    return;
                }
                let mut sampled = sampled;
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
                    match rx.recv_timeout(left.min(Duration::from_millis(20))) {
                        Ok(DisplayCommand::Refresh(newer)) => sampled = newer,
                        Ok(DisplayCommand::Replace(newer, next, ack)) => {
                            sampled = newer;
                            drop(bars);
                            // A reroll hides the old buttons during the confirmation frame.
                            if next.is_empty() {
                                bars = Bars {
                                    windows: vec![],
                                    buttons: vec![],
                                };
                                if ack.send(Ok(())).is_err() {
                                    return;
                                }
                                continue;
                            }
                            let result = Bars::show(t, &next, send.clone(), || {
                                visible()
                                    && remaining(sampled.elapsed()).is_some()
                                    && matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty))
                            });
                            match result {
                                Ok(next) => bars = next,
                                Err(e) => {
                                    let _ = ack.send(Err(e));
                                    return;
                                }
                            }
                            if ack.send(Ok(())).is_err() {
                                return;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    if remaining(sampled.elapsed()).is_none() || t.uncovered().is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| DRAW)?;
        self.display.worker = Some(worker);
        self.display.refresh = Some(tx);
        self.display.style = style;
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
        if x < 0
            || y < 0
            || w <= 0
            || h <= 0
            || x.checked_add(w).ok_or(FAIL)? > self.w
            || y.checked_add(h).ok_or(FAIL)? > self.h
        {
            return Err(FAIL.into());
        }
        let sx = self.x.checked_add(x).ok_or(FAIL)?;
        let sy = self.y.checked_add(y).ok_or(FAIL)?;
        let area = crate::companion::Rect { x: sx, y: sy, w, h };
        let pixels = capture_band_pixels(area, || self.visible_band(x, y, w, h))?;
        self.check()?;
        Ok(pixels)
    }
}

pub(crate) fn capture_band_pixels(
    area: crate::companion::Rect,
    visible: impl Fn() -> bool,
) -> R<Vec<u8>> {
    let _dpi = Dpi::enter()?;
    let crate::companion::Rect { x: sx, y: sy, w, h } = area;
    let len = super::rgba_len(w, h).ok_or(FAIL)?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len).map_err(|_| FAIL)?;
    pixels.resize(len, 0u8);
    let mut drawn = Vec::new();
    unsafe {
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        if sx < left
            || sy < top
            || sx.checked_add(w).ok_or(FAIL)?
                > left
                    .checked_add(GetSystemMetrics(SM_CXVIRTUALSCREEN))
                    .ok_or(FAIL)?
            || sy.checked_add(h).ok_or(FAIL)?
                > top
                    .checked_add(GetSystemMetrics(SM_CYVIRTUALSCREEN))
                    .ok_or(FAIL)?
        {
            return Err(FAIL.into());
        }
        crate::capture::drawn::snapshot(&mut drawn);
        let dc = GetDC(null_mut());
        if dc.is_null() {
            return Err(FAIL.into());
        }
        let mem = CreateCompatibleDC(dc);
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let ok = if !mem.is_null() && !bmp.is_null() && !bits.is_null() {
            let old = SelectObject(mem, bmp);
            let success = !old.is_null()
                && visible()
                && BitBlt(mem, 0, 0, w, h, dc, sx, sy, SRCCOPY) != 0
                && GdiFlush() != 0
                && visible();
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
        ReleaseDC(null_mut(), dc);
        if !ok {
            return Err(FAIL.into());
        }
    }
    crate::capture::drawn::snapshot(&mut drawn);
    if !crate::capture::rgba(&mut pixels, area, &drawn) {
        return Err("游戏画面不可用".into());
    }
    Ok(pixels)
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetAsyncKeyState(key: i32) -> i16;
}

// Sample only while a stable offer is on screen. Never use the unreliable
// low ("pressed since last query") bit or a later cursor position.
pub fn choice_button((win, w, h): (usize, i32, i32)) -> Option<(bool, f32, f32)> {
    let _dpi = Dpi::enter().ok()?;
    unsafe {
        let hwnd = win as HWND;
        if GetForegroundWindow() != hwnd || GetAsyncKeyState(0x12) < 0 {
            return None;
        }
        if GetAsyncKeyState(1) >= 0 {
            return Some((false, 0., 0.));
        }
        let mut point = zeroed();
        if GetCursorPos(&mut point) == 0 || WindowFromPoint(point) != hwnd {
            return None;
        }
        let t = foreground()?;
        if (t.win, t.w, t.h) != (win, w, h) || GetAsyncKeyState(1) >= 0 {
            return None;
        }
        Some((
            true,
            (point.x - t.x) as f32 / w as f32,
            (point.y - t.y) as f32 / h as f32,
        ))
    }
}

#[cfg(test)]
impl Screen {
    pub(crate) fn first_bar_pixels() {
        thread::spawn(|| {
            let _dpi = Dpi::enter().unwrap();
            let t = Target {
                win: unsafe { GetDesktopWindow() } as usize,
                pid: 0,
                x: 0,
                y: 0,
                w: 800,
                h: 600,
            };
            let hints = [0.3, 0.52, 0.74].map(|x| Hint {
                id: 1,
                selected: false,
                x,
                y: 0.4,
                text: "A".into(),
                preferred: true,
            });
            let bars =
                Bars::show_checked(t, &hints, mpsc::channel().0, || true, || Ok(())).unwrap();
            assert_eq!(bars.windows.len(), 3);
            for (i, &hwnd) in bars.windows.iter().enumerate() {
                let b = &bars.buttons[i];
                assert_eq!(
                    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) },
                    (&**b as *const Button) as isize
                );
                b.layer.check_pixel(hwnd, b.rect, 0x97f756, 8);
            }
        })
        .join()
        .unwrap();
    }
}

#[test]
#[ignore = "interactive desktop, also run by synthetic_header_drag"]
fn first_choice_button_pixels() {
    Screen::first_bar_pixels();
}
