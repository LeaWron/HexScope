use super::*;
use crate::companion::{hud_layout::*, hud_pixels::Canvas};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
#[repr(C)]
struct Tracking {
    size: u32,
    flags: u32,
    hwnd: HWND,
    time: u32,
}
#[link(name = "user32")]
unsafe extern "system" {
    fn GetCapture() -> HWND;
    fn GetActiveWindow() -> HWND;
    fn SetActiveWindow(hwnd: HWND) -> HWND;
    fn GetFocus() -> HWND;
    fn SetFocus(hwnd: HWND) -> HWND;
    fn TrackMouseEvent(event: *mut Tracking) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
}
const WM_MOUSELEAVE: u32 = 0x02a3;
struct Input {
    layout: RefCell<Layout>,
    pointer: Cell<Option<(i32, i32)>>,
    drag: Drag,
    target: Cell<Target>,
    focused: Cell<bool>,
    high: Cell<Option<u16>>,
    context: u64,

    events: RefCell<Vec<(u64, Event)>>,
    dirty: Cell<bool>,
}
impl Input {
    fn send(&self, event: Event) {
        self.events.borrow_mut().push((self.context, event))
    }
    fn enable_activation(&self, h: HWND) -> bool {
        unsafe {
            SetWindowLongW(
                h,
                GWL_EXSTYLE,
                GetWindowLongW(h, GWL_EXSTYLE) & !(WS_EX_NOACTIVATE as i32),
            );
            GetWindowLongW(h, GWL_EXSTYLE) & WS_EX_NOACTIVATE as i32 == 0
        }
    }
    fn focus(&self, h: HWND, typing: bool) {
        unsafe {
            if !self.enable_activation(h) {
                return;
            }
            if GetForegroundWindow() != h {
                SetForegroundWindow(h);
            }
            SetFocus(h);
            self.focused.set(typing && GetFocus() == h);
            self.dirty.set(true);
        }
    }
    fn blur(&self, h: HWND, restore: bool) {
        self.focused.set(false);
        self.high.set(None);
        self.dirty.set(true);
        unsafe {
            let style = GetWindowLongW(h, GWL_EXSTYLE);
            if style & WS_EX_NOACTIVATE as i32 == 0 {
                SetWindowLongW(h, GWL_EXSTYLE, style | WS_EX_NOACTIVATE as i32);
            }
            if restore && GetForegroundWindow() == h {
                SetForegroundWindow(self.target.get().win);
            }
            if restore && GetActiveWindow() == h {
                SetActiveWindow(null_mut());
            }
        }
    }
    fn close_menu(&self, h: HWND, release: bool) {
        self.dirty.set(true);
        unsafe {
            if release && GetCapture() == h {
                ReleaseCapture();
            }
        }
        if !self.focused.get() {
            self.blur(h, true)
        }
    }
    fn motion(&self, h: HWND, x: i32, y: i32) {
        let Some(offset) = self.drag.offset() else {
            return;
        };
        let t = self.target.get();
        let mut p = POINT { x, y };
        unsafe {
            if ClientToScreen(h, &mut p) == 0 {
                return;
            }
            let mut r = self.layout.borrow().bounds(t.w, t.h, Hud::game_style());
            let (x, y) = drag_position(offset, (p.x - t.x, p.y - t.y), (t.w - r.w, t.h - r.h));
            r.x = t.x + x;
            r.y = t.y + y;
            if SetWindowPos(h, HWND_TOPMOST, r.x, r.y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE) != 0 {
                crate::capture::drawn::publish(h, r);
            }
        }
    }
    fn finish(&self, h: HWND, release: bool, restore: bool) {
        if !self.drag.finish() {
            return;
        }
        let t = self.target.get();
        unsafe {
            if release && GetCapture() == h {
                ReleaseCapture();
            }
            let mut r = RECT::default();
            if GetWindowRect(h, &mut r) != 0 {
                Hud::set_game_style(
                    Hud::game_style()
                        .moved((r.left - t.x, r.top - t.y), (t.w - (r.right - r.left), t.h)),
                );
                self.send(Event::Moved);
            }
        }
        self.blur(h, restore);
    }
}
unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => return HTCLIENT as _,
            WM_MOUSEACTIVATE => {
                let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Input;
                let mut p = POINT::default();
                if let Some(input) = ptr.as_ref()
                    && GetCursorPos(&mut p) != 0
                    && ScreenToClient(h, &mut p) != 0
                    && input.layout.borrow().needs_activation(p.x, p.y)
                    && input.enable_activation(h)
                {
                    return MA_ACTIVATE as _;
                }
                return MA_NOACTIVATE as _;
            }
            _ => {}
        }
        let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Input;
        if !ptr.is_null() {
            let input = &*ptr;
            let x = l as i16 as i32;
            let y = (l >> 16) as i16 as i32;
            match msg {
                WM_SETCURSOR => {
                    let mut p = zeroed();
                    if GetCursorPos(&mut p) != 0 && ScreenToClient(h, &mut p) != 0 {
                        let layout = input.layout.borrow();
                        let hit = layout.hit(p.x, p.y);
                        let cursor = match hit {
                            _ if layout.search_at(p.x, p.y) => IDC_IBEAM,
                            _ if layout.round_at(p.x, p.y) => IDC_HAND,
                            Some(Event::Moved) => IDC_SIZEALL,
                            Some(_) => IDC_HAND,
                            None => IDC_ARROW,
                        };
                        SetCursor(LoadCursorW(null_mut(), cursor));
                        return 1;
                    }
                }
                WM_LBUTTONDOWN => {
                    if input.layout.borrow().search_at(x, y) {
                        input.focus(h, true);
                        return 0;
                    }
                    let menu = input.layout.borrow().menu_open();
                    let hit = input.layout.borrow_mut().click(x, y);
                    if menu {
                        input.close_menu(h, true)
                    } else if input.layout.borrow().menu_open() {
                        if !input.focused.get() {
                            input.focus(h, false)
                        }
                        SetCapture(h);
                        if GetCapture() != h {
                            input.layout.borrow_mut().dismiss();
                            input.close_menu(h, false);
                        }
                    }
                    input.dirty.set(true);
                    match hit {
                        Some(Event::Moved) => {
                            input.focus(h, false);
                            SetCapture(h);
                            if GetCapture() == h {
                                input.drag.start(x, y);
                            } else {
                                input.blur(h, true);
                            }
                        }

                        Some(e) => {
                            if matches!(e, Event::OpenAddSlot | Event::OpenSlot(_)) {
                                input.focus(h, true)
                            }
                            if matches!(
                                e,
                                Event::SearchBack
                                    | Event::RemoveSlot(_)
                                    | Event::SearchPick(_)
                                    | Event::Hide
                                    | Event::Collapsed(true)
                            ) {
                                input.blur(h, true)
                            }
                            input.send(e)
                        }
                        None => {}
                    }
                    return 0;
                }
                WM_ACTIVATE | WM_KILLFOCUS if msg == WM_KILLFOCUS || w as u16 == 0 => {
                    input.layout.borrow_mut().dismiss();
                    input.finish(h, true, false);
                    input.blur(h, false);
                    if GetCapture() == h {
                        ReleaseCapture();
                    }
                }
                WM_CHAR if input.focused.get() => {
                    let unit = w as u16;
                    if (0xd800..=0xdbff).contains(&unit) {
                        input.high.set(Some(unit))
                    } else {
                        for ch in char::decode_utf16(input.high.take().into_iter().chain([unit]))
                            .flatten()
                        {
                            if !ch.is_control() {
                                input.send(Event::SearchChar(ch))
                            }
                        }
                    }
                    return 0;
                }
                WM_KEYDOWN if w == 27 && input.layout.borrow_mut().dismiss() => {
                    input.close_menu(h, true);
                    return 0;
                }
                WM_KEYDOWN if input.focused.get() => {
                    if matches!(w, 8 | 13 | 27) {
                        input.send(Event::SearchKey(w as u8));
                        if w == 27 {
                            input.blur(h, true)
                        }
                    }
                    return 0;
                }
                WM_CAPTURECHANGED => {
                    if input.layout.borrow_mut().dismiss() {
                        input.close_menu(h, false)
                    }
                    input.finish(h, false, true);
                    return 0;
                }
                WM_LBUTTONUP => {
                    input.motion(h, x, y);
                    input.finish(h, true, true);
                    return 0;
                }
                WM_MOUSEMOVE => {
                    if input.drag.offset().is_some() {
                        if !input.drag.moving(w) {
                            input.finish(h, true, true)
                        } else {
                            input.motion(h, x, y)
                        }
                        return 0;
                    }
                    if input.pointer.replace(Some((x, y))).is_none() {
                        TrackMouseEvent(&mut Tracking {
                            size: size_of::<Tracking>() as _,
                            flags: 2,
                            hwnd: h,
                            time: 0,
                        });
                    }
                    return 0;
                }
                WM_MOUSELEAVE => {
                    input.pointer.set(None);
                    return 0;
                }
                WM_MOUSEWHEEL => {
                    let mut p = POINT { x, y };
                    if ScreenToClient(h, &mut p) != 0 {
                        if input.pointer.get().is_some() {
                            input.pointer.set(Some((p.x, p.y)))
                        }
                    }
                    input
                        .layout
                        .borrow_mut()
                        .route(p.x, p.y, (w >> 16) as i16 as i32);
                    input.dirty.set(true);
                    return 0;
                }
                _ => {}
            }
        }
        DefWindowProcW(h, msg, w, l)
    }
}
pub(super) struct Game {
    // Drop the HWND before its stable GWLP_USERDATA allocation.
    pub hwnd: Window,
    input: Rc<Input>,
    frame: Arc<Frame>,
    target: Target,
    fold: bool,
    tip: Option<(Rect, String)>,
    last: Option<(Rect, i32)>,
}
impl Game {
    pub fn new(t: Target, f: &Arc<Frame>, fold: bool) -> Option<Self> {
        let layout = Layout::new(f.game_hud.as_ref()?, t.w, t.h, t.dpi, fold);
        let input = Rc::new(Input {
            layout: RefCell::new(layout),
            pointer: Cell::new(None),
            drag: Drag::default(),
            target: Cell::new(t),
            focused: Cell::new(false),
            high: Cell::new(None),
            context: f.context,

            events: RefCell::default(),
            dirty: Cell::new(true),
        });
        unsafe {
            let class = w!("HexScopeGameHud");
            let instance = GetModuleHandleW(null_mut());
            static REGISTERED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if !*REGISTERED.get_or_init(|| {
                RegisterClassW(&WNDCLASSW {
                    hInstance: instance,
                    lpszClassName: class,
                    lpfnWndProc: Some(proc),
                    ..zeroed()
                }) != 0
            }) {
                return None;
            }
            let h = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                null_mut(),
                WS_POPUP,
                t.x,
                t.y,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null_mut(),
            );
            if h.is_null() {
                LayerId(1, 0, 1).report(h, GetLastError());
                return None;
            }
            let hwnd = Window(h);
            SetLastError(0);
            if SetWindowLongPtrW(h, GWLP_USERDATA, Rc::as_ptr(&input) as isize) == 0
                && GetLastError() != 0
            {
                return None;
            }
            *crate::GAME_WINDOWS.lock().unwrap() = (h as isize, t.win as isize);
            Some(Self {
                hwnd,
                input,
                target: t,
                frame: f.clone(),
                fold,
                tip: None,
                last: None,
            })
        }
    }
    pub fn dragging(&self) -> bool {
        self.input.drag.offset().is_some()
    }
    pub fn in_context(&self, context: u64) -> bool {
        self.input.context == context
    }
    pub fn belongs_to(&self, t: Target, context: u64) -> bool {
        self.target.win == t.win && self.target.pid == t.pid && self.in_context(context)
    }
    pub fn same_slot(&self, view: &GameHudView, slot: usize) -> bool {
        let id = |v: &GameHudView| v.held.iter().find(|a| a.slot == slot).map(|a| a.id);
        id(view).is_some() && self.frame.game_hud.as_ref().and_then(id) == id(view)
    }
    pub fn drain(&self) -> Vec<(u64, Event)> {
        self.input.events.take()
    }
    pub fn update(&mut self, t: Target, f: &Arc<Frame>, fold: bool) -> Option<()> {
        let v = f.game_hud.as_ref()?;
        let old = self.frame.game_hud.as_ref()?;
        if self.target != t
            || self.fold != fold
            || self.frame.context != f.context
            || (!Arc::ptr_eq(f, &self.frame) && old != v)
        {
            let mut layout = Layout::new(v, t.w, t.h, t.dpi, fold);
            if self.frame.context == f.context {
                layout.restore_scroll(&self.input.layout.borrow(), old, v);
            }
            let closed = self.input.layout.borrow().menu_open() && !layout.menu_open();
            self.input.layout.replace(layout);
            if closed {
                self.input.close_menu(self.hwnd.0, true)
            }
            self.input.dirty.set(true);
            self.target = t;
            self.fold = fold;
        }
        self.input.target.set(t);
        if self.dragging() {
            return Some(());
        }
        let h = self.hwnd.0;
        if (old.search.is_some() && v.search.is_none()) || (fold && self.input.focused.get()) {
            self.input.blur(h, true)
        }
        let opening = !fold && v.search.is_some() && (old.search.is_none() || self.last.is_none());
        self.frame = f.clone();
        if self.input.dirty.get() {
            self.input
                .layout
                .borrow_mut()
                .refresh(v, self.input.focused.get())
        }
        let layout = self.input.layout.borrow();
        let style = Hud::game_style();
        let mut r = layout.bounds(t.w, t.h, style);
        r.x += t.x;
        r.y += t.y;
        let tip = self.input.pointer.get().and_then(|(x, y)| layout.tip(x, y));
        if self.input.dirty.replace(false)
            || self.tip != tip
            || self.last.is_none_or(|(_, a)| a != style.transparency)
        {
            self.tip = tip;
            if !draw(h, r, &layout, style, self.tip.as_ref()) {
                return None;
            }
        } else if self.last.is_some_and(|(prev, _)| prev != r) {
            if unsafe { SetWindowPos(h, HWND_TOPMOST, r.x, r.y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE) }
                == 0
            {
                return None;
            }
            crate::capture::drawn::publish(h, r);
        }
        drop(layout);
        if opening {
            self.input.focus(h, true)
        }
        self.last = Some((r, style.transparency));
        Some(())
    }
}
impl Drop for Game {
    fn drop(&mut self) {
        self.input.finish(self.hwnd.0, true, true);
        self.input.blur(self.hwnd.0, true);
        let mut pair = crate::GAME_WINDOWS.lock().unwrap();
        if pair.0 == self.hwnd.0 as isize {
            *pair = (0, 0)
        }
    }
}
struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    bits: *mut u32,
    fonts: std::collections::HashMap<i32, HFONT>,
}
impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.bmp);
            for font in self.fonts.values() {
                DeleteObject(*font);
            }
        }
    }
}
impl Dib {
    fn new(r: Rect) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = r.w;
            info.bmiHeader.biHeight = -r.h;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = null_mut();
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let dib = Self {
                dc,
                bmp,
                bits: bits.cast(),
                fonts: Default::default(),
            };
            if bits.is_null() || SelectObject(dc, bmp).is_null() {
                return None;
            }
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0xffffff);
            Some(dib)
        }
    }
    // Batch white antialiased glyphs on black, then use coverage as source alpha.
    fn scene(&mut self, c: &mut Canvas, nodes: &[Node], dy: i32) -> bool {
        unsafe {
            let mut ink = Vec::new();
            self.bits.write_bytes(0, c.data.len());
            for n in nodes {
                let r = Rect {
                    y: n.r.y + dy,
                    ..n.r
                };
                let d = c.pixels(r);
                if d.y + d.h <= c.clip.0 || d.y >= c.clip.1 {
                    continue;
                }
                if let Paint::Text(s, size, color, center) = &n.paint {
                    if s.is_empty() {
                        continue;
                    }
                    let mut size = ((*size as f32 * c.scale).round() as i32).max(1);
                    let mut chars: Vec<_> = s.encode_utf16().collect();
                    loop {
                        let font = *self.fonts.entry(size).or_insert_with(|| {
                            CreateFontW(
                                -size,
                                0,
                                0,
                                0,
                                if size >= (14. * c.scale).round() as i32 {
                                    650
                                } else {
                                    450
                                },
                                0,
                                0,
                                0,
                                1,
                                0,
                                0,
                                4,
                                0,
                                w!("Microsoft YaHei UI"),
                            )
                        });
                        if font.is_null() || SelectObject(self.dc, font).is_null() {
                            return false;
                        }
                        let mut extent: SIZE = zeroed();
                        if size <= 1
                            || GetTextExtentPoint32W(
                                self.dc,
                                chars.as_ptr(),
                                chars.len() as i32,
                                &mut extent,
                            ) == 0
                            || extent.cx <= d.w
                        {
                            break;
                        }
                        size = (size * d.w / extent.cx).max(1);
                    }
                    let mut bounds = RECT {
                        left: d.x,
                        top: d.y,
                        right: d.x + d.w,
                        bottom: d.y + d.h,
                    };

                    DrawTextW(
                        self.dc,
                        chars.as_mut_ptr(),
                        chars.len() as i32,
                        &mut bounds,
                        DT_SINGLELINE
                            | DT_VCENTER
                            | DT_NOPREFIX
                            | if *center { DT_CENTER } else { 0 },
                    );
                    ink.push((d, *color))
                } else {
                    c.draw(r, &n.paint)
                }
            }
            if GdiFlush() == 0 {
                return false;
            }
            let mask = std::slice::from_raw_parts_mut(self.bits, c.data.len());
            #[cfg(test)]
            if ink
                .iter()
                .any(|(r, _)| r.y >= c.clip.0 && r.y + r.h <= c.clip.1)
            {
                assert!(mask.iter().any(|p| p & 255 > 0), "GDI text mask is empty");
            }
            for (r, color) in ink {
                c.ink(r, color, mask)
            }
            true
        }
    }
}
fn draw(h: HWND, r: Rect, l: &Layout, style: GameStyle, tip: Option<&(Rect, String)>) -> bool {
    let Some(mut dib) = Dib::new(r) else {
        return false;
    };
    let mut c = Canvas::new(l, style);
    if !dib.scene(&mut c, &l.fixed.nodes, 0) {
        return false;
    }
    c.clip = (l.px(l.top), l.px(l.height - 8));
    if !dib.scene(&mut c, &l.body.nodes, l.top - l.scroll.get()) {
        return false;
    }
    if let Some(bar) = l.thumb() {
        c.alpha = 180;
        c.panel(bar, 0x9eb7d4, 0x9eb7d4, 2, 0, false)
    }
    c.clip = (0, c.h);
    if let Some(menu) = l.popup() {
        c.alpha = 255;
        if !dib.scene(&mut c, &menu.nodes, 0) {
            return false;
        }
    }
    if let Some((r, s)) = tip {
        c.alpha = 255;
        c.panel(*r, 0x091426, 0x091426, 6, 0x7396bf, false);
        if !dib.scene(
            &mut c,
            &[Node {
                r: *r,
                paint: Paint::Text(s.clone(), 13, WHITE, true),
            }],
            0,
        ) {
            return false;
        }
    }
    #[cfg(test)]
    {
        assert!(c.data.iter().any(|p| p & 0xffffff != 0));
        assert!(
            c.data
                .iter()
                .all(|p| [0, 8, 16].iter().all(|s| ((p >> s) & 255) <= p >> 24))
        );
    }
    unsafe {
        dib.bits
            .copy_from_nonoverlapping(c.data.as_ptr(), c.data.len());
        let submit = || {
            UpdateLayeredWindow(
                h,
                null_mut(),
                &POINT { x: r.x, y: r.y },
                &SIZE { cx: r.w, cy: r.h },
                dib.dc,
                &POINT { x: 0, y: 0 },
                0,
                &BLENDFUNCTION {
                    BlendOp: 0,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                },
                ULW_ALPHA,
            ) != 0
        };
        let id = LayerId(1, 0, 1);
        if !submit() {
            id.report(h, GetLastError());
            return false;
        }
        if IsWindowVisible(h) == 0 {
            ShowWindow(h, SW_SHOWNOACTIVATE);
            if !submit() {
                id.report(h, GetLastError());
                return false;
            }
        }
        if id.report(h, 0) != Some(r) {
            return false;
        }
        crate::capture::drawn::publish(h, r);
        true
    }
}
#[cfg(test)]
impl Game {
    pub fn px(&self, x: i32) -> i32 {
        self.input.layout.borrow().px(x)
    }
    pub fn section_scroll(&self, i: usize) -> usize {
        self.input.layout.borrow().offsets[i]
    }
    pub fn scroll(&self) -> i32 {
        self.input.layout.borrow().scroll.get()
    }
}
