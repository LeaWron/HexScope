use super::{layout::*, *};
use std::{
    mem::zeroed,
    ptr::null_mut,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::Threading::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};
#[link(name = "user32")]
unsafe extern "system" {
    fn SetCapture(hwnd: HWND) -> HWND;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn ReleaseCapture() -> i32;
}
#[derive(Default)]
struct Mail {
    size: Option<(i32, i32)>,
    latest: Option<(Instant, Arc<Frame>)>,
    epoch: u64,
    stop: bool,
    docked: bool,
    revision: u64,
}
pub(super) struct Worker {
    mail: Arc<Mutex<Mail>>,
    events: Mutex<mpsc::Receiver<(u64, Event)>>,
    join: Option<thread::JoinHandle<()>>,
}
impl Default for Worker {
    fn default() -> Self {
        let mail = Arc::<Mutex<Mail>>::default();
        let slot = mail.clone();
        let (tx, rx) = mpsc::sync_channel(32);
        let join = thread::Builder::new()
            .name("HexScope HUD".into())
            .spawn(move || run(slot, tx))
            .ok();
        Self {
            mail,
            events: Mutex::new(rx),
            join,
        }
    }
}
impl Worker {
    pub fn heartbeat(&self) {
        if let Some((stamp, _)) = &mut self.mail.lock().unwrap().latest {
            *stamp = Instant::now()
        }
    }
    pub fn docked(&self) -> bool {
        self.mail.lock().unwrap().docked
    }
    pub fn post(&self, f: Option<Frame>, size: Option<(i32, i32)>) {
        let mut m = self.mail.lock().unwrap();
        if f.is_none()
            || m.latest.as_ref().map(|(_, a)| (a.mode, a.context, &a.tabs))
                != f.as_ref().map(|a| (a.mode, a.context, &a.tabs))
        {
            m.epoch += 1;
        }
        m.revision += 1;
        m.docked = false;
        m.size = size;
        m.latest = f.map(|a| (Instant::now(), Arc::new(a)));
    }
    pub fn poll(&self) -> Option<Event> {
        let m = self.mail.lock().unwrap();
        let (_, _) = m
            .latest
            .as_ref()
            .filter(|(stamp, _)| live(stamp.elapsed(), false))?;
        self.events
            .lock()
            .unwrap()
            .try_iter()
            .find(|(e, _)| *e == m.epoch)
            .map(|(_, event)| event)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.mail.lock().unwrap().stop = true;
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
#[derive(PartialEq, Copy, Clone)]
struct Target {
    win: HWND,
    pid: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    dpi: u32,
}
fn target(mode: Mode) -> Option<Target> {
    unsafe {
        let win = GetForegroundWindow();
        if win.is_null() || IsIconic(win) != 0 || IsWindowVisible(win) == 0 {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(win, &mut pid);
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return None;
        }
        let mut buf = [0; 1024];
        let mut n = 1024;
        let ok = QueryFullProcessImageNameW(proc, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(proc);
        if ok == 0 {
            return None;
        }
        let name = String::from_utf16_lossy(buf[..n as usize].rsplit(|v| *v == 92).next()?);
        if !name.eq_ignore_ascii_case(match mode {
            Mode::Client => "LeagueClientUx.exe",
            Mode::Game => "League of Legends.exe",
        }) {
            return None;
        }
        let mut r = zeroed();
        let mut pt = zeroed();
        let dpi = GetDpiForWindow(win);
        if dpi == 0
            || GetClientRect(win, &mut r) == 0
            || ClientToScreen(win, &mut pt) == 0
            || GetForegroundWindow() != win
        {
            return None;
        }
        Some(Target {
            win,
            pid,
            x: pt.x,
            y: pt.y,
            w: r.right,
            h: r.bottom,
            dpi,
        })
    }
}

fn space(t: Target) -> Option<Space> {
    fn rect(r: RECT) -> Option<Rect> {
        Some(Rect {
            x: r.left,
            y: r.top,
            w: r.right.checked_sub(r.left)?,
            h: r.bottom.checked_sub(r.top)?,
        })
    }
    unsafe {
        let monitor = MonitorFromWindow(t.win, MONITOR_DEFAULTTONULL);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = std::mem::size_of_val(&info) as u32;
        let mut r = zeroed();
        if monitor.is_null()
            || GetMonitorInfoW(monitor, &mut info) == 0
            || GetWindowRect(t.win, &mut r) == 0
            || GetForegroundWindow() != t.win
            || IsIconic(t.win) != 0
        {
            return None;
        }
        let outer = rect(r)?;
        if !outer.contains(Rect {
            x: t.x,
            y: t.y,
            w: t.w,
            h: t.h,
        }) {
            return None;
        }
        Some(Space {
            outer,
            monitor: rect(info.rcMonitor)?,
            work: rect(info.rcWork)?,
            dpi: t.dpi,
        })
    }
}
struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
fn clear(ws: &mut Vec<Window>, drag: &mut Option<(i32, i32)>) {
    if drag.take().is_some() {
        unsafe {
            ReleaseCapture();
        }
    }
    ws.clear();
}
fn visible(t: Target, plan: &Plan, ws: &[Window], protected: &[Rect]) -> bool {
    unsafe {
        // Keep every tile on the target monitor when crossing DPI boundaries.
        let monitor = MonitorFromWindow(t.win, MONITOR_DEFAULTTONULL);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = std::mem::size_of_val(&info) as u32;
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return false;
        }
        let m = info.rcMonitor;
        if plan.tiles.iter().any(|tile| {
            let r = tile.rect;
            t.x + r.x < m.left
                || t.y + r.y < m.top
                || t.x + r.x + r.w > m.right
                || t.y + r.y + r.h > m.bottom
        }) {
            return false;
        }
        let mut above = t.win;
        for _ in 0..256 {
            above = GetWindow(above, GW_HWNDPREV);
            if above.is_null() {
                return GetForegroundWindow() == t.win;
            }
            if ws.iter().any(|w| w.0 == above)
                || IsIconic(above) != 0
                || IsWindowVisible(above) == 0
            {
                continue;
            }
            let mut r = zeroed();
            if GetWindowRect(above, &mut r) == 0 {
                return false;
            }
            let b = Rect {
                x: r.left - t.x,
                y: r.top - t.y,
                w: r.right - r.left,
                h: r.bottom - r.top,
            };
            if plan.tiles.iter().any(|a| a.rect.intersects(b))
                || protected.iter().any(|a| a.intersects(b))
            {
                return false;
            }
        }
        false
    }
}
fn sample(t: Target) -> Option<(bool, bool, bool)> {
    unsafe {
        let mut info: GUITHREADINFO = zeroed();
        info.cbSize = std::mem::size_of_val(&info) as u32;
        if GetGUIThreadInfo(0, &mut info) == 0
            || info.hwndActive != t.win
            || (info.hwndFocus != t.win && IsChild(t.win, info.hwndFocus) == 0)
            || !info.hwndCaret.is_null()
            || !info.hwndCapture.is_null()
            || info.flags != 0
            || GetForegroundWindow() != t.win
        {
            return None;
        }
        let down = |vk| GetAsyncKeyState(vk) < 0;
        let keys = shortcut_keys(down);
        (GetForegroundWindow() == t.win).then_some(keys)
    }
}
fn create_tile(head: bool) -> HWND {
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_LAYERED
                | if !head { WS_EX_TRANSPARENT } else { 0 },
            w!("STATIC"),
            null_mut(),
            WS_POPUP
                | if head {
                    0x100 /* SS_NOTIFY */
                } else {
                    0
                },
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        )
    }
}
fn run(mail: Arc<Mutex<Mail>>, tx: mpsc::SyncSender<(u64, Event)>) {
    unsafe {
        if SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_null() {
            return;
        }
        let mut positions = [Position::default(), Position::default()];
        let mut ws: Vec<Window> = vec![];
        let mut prev: Option<(Target, Plan)> = None;
        let mut drag = None;
        let mut epoch = 0;
        let mut chord = Chord::default();
        let mut rejected = None;
        let mut cached = None;
        let mut dock_plan: Option<Plan> = None;
        loop {
            thread::sleep(Duration::from_millis(25));
            let (latest, e, size, revision) = {
                let m = mail.lock().unwrap();
                if m.stop {
                    break;
                }
                (m.latest.clone(), m.epoch, m.size, m.revision)
            };
            if e != epoch {
                cached = None;
                dock_plan = None;
                epoch = e;
                chord = Chord::default();
                clear(&mut ws, &mut drag);
                prev = None;
                for p in &mut positions {
                    p.page = 0;
                }
            }
            let mut msg: MSG = zeroed();
            for _ in 0..128 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if let (Some((_, f)), Some((t, plan))) = (&latest, &prev) {
                    if ws.first().is_some_and(|v| v.0 == msg.hwnd) && GetForegroundWindow() == t.win
                    {
                        let p = &mut positions[f.mode as usize];
                        let x = msg.lParam as i16 as i32;
                        let y = (msg.lParam >> 16) as i16 as i32;
                        match msg.message {
                            WM_LBUTTONDOWN => {
                                if let Some(mut event) = plan.hit_at(x, y) {
                                    match event {
                                        Event::Collapsed(c) => {
                                            p.folded = c;
                                            FOLD[f.mode as usize].store(c, Ordering::Relaxed)
                                        }
                                        Event::Page(d) => {
                                            p.page = (p.page + d) % plan.pages;
                                            event = Event::Page(p.page)
                                        }
                                        Event::Tab(_) => {}
                                        Event::Moved => {
                                            SetCapture(msg.hwnd);
                                            drag = Some((x, y));
                                            continue;
                                        }
                                    }
                                    let _ = tx.try_send((epoch, event));
                                }
                            }
                            WM_MOUSEMOVE if msg.wParam & 1 != 0 => {
                                if let Some((a, b)) = drag {
                                    let r = plan.tiles[0].rect;
                                    p.xy = Some((
                                        (r.x + x - a) as f32 / plan.limits.0.max(1) as f32,
                                        (r.y + y - b) as f32 / plan.limits.1.max(1) as f32,
                                    ));
                                }
                            }
                            WM_LBUTTONUP | WM_CAPTURECHANGED => {
                                if drag.take().is_some() {
                                    ReleaseCapture();
                                    let _ = tx.try_send((epoch, Event::Moved));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                DispatchMessageW(&msg);
            }
            let Some((stamp, f)) = latest.filter(|(s, _)| live(s.elapsed(), Some(*s) == rejected))
            else {
                clear(&mut ws, &mut drag);
                prev = None;
                cached = None;
                dock_plan = None;
                mail.lock().unwrap().docked = false;
                chord = Chord::default();
                continue;
            };
            let shortcut = |t: Target, p: &Position, chord: &mut Chord, idle: bool| {
                let keys = if Hud::shortcuts()
                    && f.context != 0
                    && idle
                    && live(stamp.elapsed(), mail.lock().unwrap().epoch != epoch)
                {
                    sample(t)
                } else {
                    None
                };
                if let Some(show) = chord.edge(keys) {
                    if show {
                        Hud::toggle_hidden(f.mode)
                    } else if !Hud::hidden(f.mode) {
                        Hud::toggle_fold(f.mode);
                        let _ = tx.try_send((epoch, Event::Collapsed(!p.folded)));
                    }
                }
            };
            if f.mode == Mode::Client {
                let shown = (|| {
                    let Some(t) = target(f.mode) else {
                        chord = Chord::default();
                        return None;
                    };
                    if size.is_some_and(|s| s != (t.w, t.h)) {
                        return None;
                    }
                    let p = &mut positions[f.mode as usize];
                    p.folded = Hud::folded(f.mode);
                    shortcut(t, p, &mut chord, drag.is_none());

                    if Hud::hidden(f.mode) {
                        return None;
                    }
                    let area = space(t)?;
                    let fold = Hud::folded(f.mode);
                    let key = (t, area, fold, revision);
                    if !dock_changed(&mut cached, Some(key)) {
                        if ws.is_empty() {
                            return Some(false);
                        }
                        return visible(t, dock_plan.as_ref()?, &ws, &[]).then_some(true);
                    }
                    dock_plan = None;
                    clear(&mut ws, &mut drag);

                    let Some((mut rect, font)) = area.dock(fold) else {
                        return Some(false);
                    };
                    rect.x = rect.x.checked_sub(t.x)?;
                    rect.y = rect.y.checked_sub(t.y)?;
                    let lines: Vec<_> = f
                        .rows
                        .iter()
                        .take(if fold { 1 } else { 2 })
                        .cloned()
                        .collect();
                    if lines.is_empty() {
                        return None;
                    }
                    let plan = Plan {
                        tiles: vec![Tile { rect, lines }],
                        font,
                        pages: 1,
                        tabs: vec![],
                        limits: (0, 0),
                    };
                    if !visible(t, &plan, &ws, &[]) {
                        return None;
                    }
                    let hwnd = create_tile(false);
                    if hwnd.is_null() {
                        return None;
                    }
                    ws.push(Window(hwnd));
                    let valid = || {
                        target(Mode::Client) == Some(t)
                            && space(t) == Some(area)
                            && live(stamp.elapsed(), mail.lock().unwrap().revision != revision)
                    };
                    if !valid() || !paint(hwnd, t, &plan.tiles[0], &plan, false) || !valid() {
                        return None;
                    }
                    dock_plan = Some(plan);
                    Some(true)
                })();
                if shown.is_none() {
                    dock_changed(&mut cached, None);
                    dock_plan = None;
                    clear(&mut ws, &mut drag);
                }
                mail.lock().unwrap().docked = shown == Some(true);
                continue;
            }
            let next = target(f.mode).and_then(|t| {
                if size.is_some_and(|s| s != (t.w, t.h)) {
                    return None;
                }
                if prev.as_ref().is_some_and(|(old, _)| {
                    (old.win, old.pid, old.w, old.h, old.dpi) != (t.win, t.pid, t.w, t.h, t.dpi)
                }) {
                    return None;
                }
                let p = &mut positions[f.mode as usize];
                p.folded = Hud::folded(f.mode);
                let plan = plan(&f, p, t.w, t.h, t.dpi)?;
                if !visible(t, &plan, &ws, &f.reserved) {
                    return None;
                }
                shortcut(t, p, &mut chord, drag.is_none());
                if Hud::hidden(f.mode) {
                    clear(&mut ws, &mut drag);
                    return Some((t, plan));
                }
                if ws.is_empty()
                    || prev.as_ref().is_none_or(|(o, p)| {
                        *o != t || p.tiles != plan.tiles || p.pages != plan.pages
                    })
                {
                    if target(f.mode) != Some(t) || mail.lock().unwrap().epoch != epoch {
                        return None;
                    }
                    ws.truncate(plan.tiles.len());
                    for (i, tile) in plan.tiles.iter().enumerate() {
                        if i == ws.len() {
                            let hwnd = create_tile(i == 0);
                            if hwnd.is_null() {
                                return None;
                            }
                            ws.push(Window(hwnd));
                        }
                        if GetForegroundWindow() != t.win
                            || !live(stamp.elapsed(), mail.lock().unwrap().epoch != epoch)
                            || !paint(ws[i].0, t, tile, &plan, i == 0)
                        {
                            return None;
                        }
                    }
                }
                Some((t, plan))
            });
            if next.is_none() {
                chord = Chord::default();
                rejected = Some(stamp);
                clear(&mut ws, &mut drag)
            }
            prev = next;
        }
        clear(&mut ws, &mut drag);
    }
}
fn paint(hwnd: HWND, t: Target, tile: &Tile, p: &Plan, head: bool) -> bool {
    unsafe {
        let r = tile.rect;
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return false;
        }
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, r.w, r.h);
        ReleaseDC(null_mut(), screen);
        let ok = render(dc, bmp, tile, p, head, || {
            UpdateLayeredWindow(
                hwnd,
                null_mut(),
                &POINT {
                    x: t.x + r.x,
                    y: t.y + r.y,
                },
                &SIZE { cx: r.w, cy: r.h },
                dc,
                &POINT { x: 0, y: 0 },
                0,
                &BLENDFUNCTION {
                    BlendOp: 0,
                    BlendFlags: 0,
                    SourceConstantAlpha: 242,
                    AlphaFormat: 0,
                },
                ULW_ALPHA,
            ) != 0
        });
        DeleteDC(dc);
        DeleteObject(bmp);
        ok && SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        ) != 0
    }
}

fn render(
    dc: HDC,
    bmp: HBITMAP,
    tile: &Tile,
    p: &Plan,
    head: bool,
    present: impl FnOnce() -> bool,
) -> bool {
    unsafe {
        let r = tile.rect;
        let font = CreateFontW(
            -p.font,
            0,
            0,
            0,
            if head { 650 } else { 500 },
            0,
            0,
            0,
            1,
            0,
            0,
            4,
            0,
            w!("Microsoft YaHei UI"),
        );
        let brush = CreateSolidBrush(if head { 0x54311b } else { 0x271a11 });
        let ok = !dc.is_null() && !bmp.is_null() && !font.is_null() && !brush.is_null() && {
            let old = SelectObject(dc, bmp);
            let prev = SelectObject(dc, font);
            let mut bounds = RECT {
                left: 0,
                top: 0,
                right: r.w,
                bottom: r.h,
            };
            let mut success =
                !old.is_null() && !prev.is_null() && FillRect(dc, &bounds, brush) != 0;
            SetBkMode(dc, TRANSPARENT as i32);
            let draw = |s: &str, mut b: RECT, color, align| {
                SetTextColor(dc, color);
                let mut text: Vec<_> = s.encode_utf16().take(256).collect();
                if !text.is_empty() {
                    DrawTextW(
                        dc,
                        text.as_mut_ptr(),
                        text.len() as i32,
                        &mut b,
                        DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | align,
                    );
                }
            };
            let compact = head && r.w == 6 * p.font;
            if head && !p.tabs.is_empty() {
                bounds.bottom /= 2;
                for (i, tab) in p.tabs.iter().enumerate() {
                    let b = p.tab_rect(i);
                    let area = RECT {
                        left: b.x,
                        top: b.y,
                        right: b.x + b.w,
                        bottom: b.y + b.h,
                    };
                    if tab.selected {
                        SetDCBrushColor(dc, 0x55432a);
                        FillRect(dc, &area, GetStockObject(DC_BRUSH) as HBRUSH);
                    }
                    draw(
                        tab.label,
                        area,
                        if tab.selected { 0xdbef71 } else { 0xdab8a0 },
                        DT_CENTER,
                    );
                }
            }
            if head && !compact {
                for (i, c) in ["−", "›", "‹"]
                    .iter()
                    .take(if p.pages > 1 { 3 } else { 1 })
                    .enumerate()
                {
                    let right = r.w - i as i32 * 2 * p.font;
                    bounds.right = right - 2 * p.font;
                    draw(
                        c,
                        RECT {
                            left: bounds.right,
                            right,
                            ..bounds
                        },
                        0xffedaa,
                        DT_CENTER,
                    );
                }
            }
            let h = bounds.bottom / tile.lines.len() as i32;
            for (i, line) in tile.lines.iter().enumerate() {
                let y = i as i32 * h;
                draw(
                    &line.text,
                    RECT {
                        left: 3,
                        right: bounds.right - 3,
                        top: y,
                        bottom: y + h,
                    },
                    match line.tone {
                        Tone::Normal => 0xfff6ed,
                        Tone::Preferred => 0x97f756,
                        Tone::LowSample => 0x70beff,
                        Tone::Reference => 0xdab8a0,
                    },
                    if compact || r.w != p.tiles[0].rect.w {
                        DT_CENTER
                    } else {
                        DT_LEFT
                    },
                );
            }
            success &= present();
            SelectObject(dc, prev);
            SelectObject(dc, old);
            success
        };
        DeleteObject(font);
        DeleteObject(brush);
        ok
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn hidden_hud() {
        let frame = Frame {
            mode: Mode::Game,
            meter: Some("估算 · 承伤 300  回血 100".into()),
            tabs: ["出门装", "热门装备", "鞋子", "核心组合"]
                .into_iter()
                .enumerate()
                .map(|(id, label)| Tab {
                    id,
                    label,
                    selected: id == 1,
                })
                .collect(),
            rows: vec![
                Row {
                    text: "HUD".into(),
                    tone: Tone::Normal
                };
                32
            ],
            ..Default::default()
        };
        for edge in [-1., 2.] {
            let pos = Position {
                xy: Some((edge, edge)),
                ..Default::default()
            };
            let p = plan(&frame, &pos, 1280, 720, 96).unwrap();
            assert_eq!(p.tiles.len(), 3);
            let r = p.tiles[0].rect;
            assert_eq!(p.hit_at(r.w * 3 / 8, r.h - 1), Some(Event::Tab(1)));
            assert_eq!((r.x, r.y), if edge < 0. { (0, 0) } else { p.limits });
            assert!(p.pages > 1);
            assert_eq!(p.hit(-1), None);
            assert_eq!(p.hit(0), Some(Event::Moved));
            assert_eq!(p.hit(r.w - 3 * p.font), Some(Event::Page(1)));
            assert_eq!(p.hit(r.w - 1), Some(Event::Collapsed(true)));
            assert_eq!(p.hit(r.w), None);

            let mut windows = Vec::new();
            unsafe {
                for (i, tile) in p.tiles.iter().enumerate() {
                    let head = i == 0;
                    let hwnd = create_tile(head);
                    assert!(!hwnd.is_null());
                    windows.push(Window(hwnd));
                    let mut name = [0u16; 32];
                    let n = GetClassNameW(hwnd, name.as_mut_ptr(), 32);
                    assert_eq!(
                        String::from_utf16_lossy(&name[..n as usize]).to_ascii_uppercase(),
                        "STATIC"
                    );
                    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    let required = WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
                    assert_eq!(ex & required, required);
                    assert_eq!(ex & WS_EX_TRANSPARENT != 0, !head);
                    assert_eq!(GetWindowLongW(hwnd, GWL_STYLE) & 0x100 != 0, head);
                    let r = tile.rect;
                    assert!(r.x >= 0 && r.y >= 0 && r.x + r.w <= 1280 && r.y + r.h <= 100);
                    assert_ne!(
                        SetWindowPos(
                            hwnd,
                            null_mut(),
                            0,
                            0,
                            r.w,
                            r.h,
                            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE
                        ),
                        0
                    );
                    let mut client: RECT = zeroed();
                    assert_ne!(GetClientRect(hwnd, &mut client), 0);
                    assert_eq!((client.right, client.bottom), (r.w, r.h));
                    assert_eq!(IsWindowVisible(hwnd), 0);

                    let dc = CreateCompatibleDC(null_mut());
                    assert!(!dc.is_null());
                    let mut info: BITMAPINFO = zeroed();
                    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                    info.bmiHeader.biWidth = r.w;
                    info.bmiHeader.biHeight = -r.h;
                    info.bmiHeader.biPlanes = 1;
                    info.bmiHeader.biBitCount = 32;
                    let mut bits = null_mut();
                    let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                    assert!(!bmp.is_null());
                    assert!(!bits.is_null());
                    let mut sampled = None;
                    assert!(render(dc, bmp, tile, &p, head, || {
                        sampled = Some(GetPixel(dc, 0, 0));
                        true
                    }));
                    assert_eq!(sampled, Some(if head { 0x54311b } else { 0x271a11 }));
                    assert_ne!(GdiFlush(), 0);
                    // Check for ink without assuming a font or glyph position.
                    let pixels =
                        std::slice::from_raw_parts(bits.cast::<u32>(), (r.w * r.h) as usize);
                    assert!(pixels.iter().any(|v| (v ^ pixels[0]) & 0xffffff != 0));
                    assert!(!render(dc, bmp, tile, &p, head, || false));
                    assert_ne!(DeleteObject(bmp), 0);
                    assert_ne!(DeleteDC(dc), 0);
                }
                let handles: Vec<_> = windows.iter().map(|w| w.0).collect();
                let mut drag = None;
                assert!(!live(Duration::ZERO, true));
                clear(&mut windows, &mut drag);
                assert!(windows.is_empty());
                for hwnd in handles {
                    assert_eq!(IsWindow(hwnd), 0);
                }
            }
        }
    }
}

#[derive(Default)]
pub struct DraftKeys(Chord);
impl DraftKeys {
    pub fn poll(&mut self, window: isize) -> Option<bool> {
        self.0.edge(if !Hud::shortcuts() {
            None
        } else if window != 0 && unsafe { GetForegroundWindow() } as isize == window {
            sample(Target {
                win: window as HWND,
                pid: 0,
                x: 0,
                y: 0,
                w: 0,
                h: 0,
                dpi: 0,
            })
        } else {
            target(Mode::Client).and_then(sample)
        })
    }
}
// winit's focus_window synthesizes Alt. Keep explicit draft activation key-free.
pub fn summon_draft(hwnd: isize) {
    unsafe {
        let h = hwnd as HWND;
        let mut pid = 0;
        if GetWindowThreadProcessId(h, &mut pid) != GetCurrentThreadId()
            || pid != GetCurrentProcessId()
        {
            return;
        }
        if IsIconic(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
        if SetForegroundWindow(h) == 0 {
            SetWindowPos(
                h,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

// Called only on the toggle edge. Check the actual foreground overlap,
// including partial coverage, without activating or moving either window.
pub fn draft_exposed(hwnd: isize) -> bool {
    unsafe {
        let h = hwnd as HWND;
        let front = GetForegroundWindow();
        let mut r = zeroed();
        if IsWindowVisible(h) == 0 || IsIconic(h) != 0 || GetWindowRect(h, &mut r) == 0 {
            return false;
        }
        if front == h {
            return true;
        }
        let mut f = zeroed();
        let mut overlap = zeroed();
        let area = if GetWindowRect(front, &mut f) != 0 && IntersectRect(&mut overlap, &r, &f) != 0
        {
            overlap
        } else {
            r
        };
        let hit = WindowFromPoint(POINT {
            x: area.left + (area.right - area.left) / 2,
            y: area.top + (area.bottom - area.top) / 2,
        });
        GetAncestor(hit, GA_ROOT) == h
    }
}

type DraftProc = unsafe extern "system" fn(HWND, u32, usize, isize, usize, usize) -> isize;
#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(h: HWND, proc: DraftProc, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(h: HWND, proc: DraftProc, id: usize) -> i32;
    fn DefSubclassProc(h: HWND, msg: u32, w: usize, l: isize) -> isize;
}

// SW_SHOWNOACTIVATE can still raise the window. Keep the hidden placement
// through the first show only, leaving later clicks and summons unrestricted.
unsafe extern "system" fn first_show(
    h: HWND,
    msg: u32,
    w: usize,
    l: isize,
    id: usize,
    _: usize,
) -> isize {
    unsafe {
        if msg == WM_WINDOWPOSCHANGING && l != 0 {
            let pos = &mut *(l as *mut WINDOWPOS);
            if pos.flags & SWP_SHOWWINDOW != 0 {
                pos.flags |= SWP_NOACTIVATE | SWP_NOZORDER;
                RemoveWindowSubclass(h, first_show, id);
            }
        } else if msg == WM_NCDESTROY {
            RemoveWindowSubclass(h, first_show, id);
        }
        DefSubclassProc(h, msg, w, l)
    }
}

/// The caller supplies the helper's own HWND from the current UI frame.
pub fn place_draft(
    hwnd: isize,
    automatic: bool,
    remembered: Option<(i32, i32)>,
) -> Option<(i32, i32)> {
    unsafe {
        let h = hwnd as HWND;
        let mut pid = 0;
        if GetWindowThreadProcessId(h, &mut pid) != GetCurrentThreadId()
            || pid != GetCurrentProcessId()
        {
            return None;
        }
        let mut r = zeroed();
        if GetWindowRect(h, &mut r) == 0 || IsIconic(h) != 0 || IsZoomed(h) != 0 {
            return None;
        }
        let (w, b) = (r.right - r.left, r.bottom - r.top);
        let client = automatic
            .then(|| target(Mode::Client))
            .flatten()
            .and_then(|t| Some((t, space(t)?)));
        let saved = remembered.filter(|&(x, y)| {
            let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = std::mem::size_of_val(&info) as u32;
            !m.is_null()
                && GetMonitorInfoW(m, &mut info) != 0
                && x >= info.rcWork.left
                && y >= info.rcWork.top
                && x + w <= info.rcWork.right
                && y + b <= info.rcWork.bottom
                && client.as_ref().is_none_or(|(_, a)| {
                    x + w <= a.outer.x
                        || x >= a.outer.x + a.outer.w
                        || y + b <= a.outer.y
                        || y >= a.outer.y + a.outer.h
                })
        });
        let pos = saved.or_else(|| {
            client.as_ref().and_then(|(_, a)| {
                let dpi = GetDpiForWindow(h).max(1);
                let scale = |v: i32| (v as f64 * a.dpi as f64 / dpi as f64).ceil() as i32;
                side(a.work, a.outer, scale(w), scale(b))
            })
        });
        if let Some((x, y)) = pos {
            SetWindowPos(
                h,
                null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
            return Some((x, y));
        }
        if automatic && !place_behind(h, client.map_or(HWND_BOTTOM, |(t, _)| t.win)) {
            return None;
        }
        Some((r.left, r.top))
    }
}

unsafe fn place_behind(h: HWND, after: HWND) -> bool {
    unsafe {
        SetWindowPos(
            h,
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        ) != 0
            && (IsWindowVisible(h) != 0 || SetWindowSubclass(h, first_show, 1, 0) != 0)
    }
}

#[test]
fn draft_first_show_order() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetActiveWindow() -> HWND;
    }
    unsafe {
        let create = || {
            let h = CreateWindowExW(
                0,
                w!("STATIC"),
                w!("Synthetic"),
                WS_POPUP,
                20,
                20,
                64,
                64,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            );
            assert!(!h.is_null());
            h
        };
        let anchor = create();
        ShowWindow(anchor, SW_SHOW);
        let draft = create();
        assert!(place_behind(draft, anchor));
        assert_eq!(IsWindowVisible(draft), 0);
        assert_eq!(GetWindow(draft, GW_HWNDPREV), anchor);
        ShowWindow(draft, SW_SHOWNOACTIVATE);
        assert_ne!(IsWindowVisible(draft), 0);
        assert_eq!(GetActiveWindow(), anchor);
        assert_eq!(GetWindow(draft, GW_HWNDPREV), anchor);
        summon_draft(draft as isize);
        assert_eq!(GetWindow(anchor, GW_HWNDPREV), draft);
        DestroyWindow(draft);
        DestroyWindow(anchor);
    }
}
