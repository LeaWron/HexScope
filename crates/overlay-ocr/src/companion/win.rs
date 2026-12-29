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
    draft_window: isize,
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
    pub fn set_draft_window(&self, hwnd: isize) {
        self.mail.lock().unwrap().draft_window = hwnd;
    }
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
        if let (Some(next), Some((stamp, old))) = (&f, &mut m.latest)
            && !next.draft.is_empty()
            && next == old.as_ref()
        {
            *stamp = Instant::now();
            return;
        }
        if f.is_none()
            || m.latest.as_ref().map(|(_, a)| {
                (
                    a.mode,
                    a.context,
                    &a.tabs,
                    &a.choice_ids,
                    a.search_results.is_some(),
                )
            }) != f.as_ref().map(|a| {
                (
                    a.mode,
                    a.context,
                    &a.tabs,
                    &a.choice_ids,
                    a.search_results.is_some(),
                )
            })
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
        window_target(mode, win, win)
    }
}
fn draft_target(bound: Option<Target>, draft: isize) -> Option<Target> {
    unsafe {
        let front = GetForegroundWindow();
        if front.is_null() {
            return None;
        }
        // An owned popup can be foreground. Anchor to its verified RCLIENT owner,
        // never to an unrelated client found by title elsewhere on the desktop.
        // The assistant can take focus without changing the client binding.
        // Re-read the browser bounds and DPI even while the client is behind it.
        let bound = bound.filter(|t| {
            let mut pid = 0;
            GetWindowThreadProcessId(t.win, &mut pid) != 0 && pid == t.pid
        });
        let mut pid = 0;
        GetWindowThreadProcessId(front, &mut pid);
        if IsWindowVisible(front) == 0 || IsIconic(front) != 0 {
            return None;
        }
        let root = draft_anchor(
            bound.map(|t| t.win as isize),
            front as isize,
            GetAncestor(front, GA_ROOTOWNER) as isize,
            draft,
            pid == GetCurrentProcessId(),
        )? as HWND;
        let mut class = [0; 64];
        let len = GetClassNameW(root, class.as_mut_ptr(), class.len() as i32);
        if len > 0
            && class[..len as usize]
                .iter()
                .copied()
                .eq("RCLIENT".encode_utf16())
        {
            let mut client = window_target(Mode::Client, root, front)?;
            if bound.is_some_and(|t| client.pid != t.pid) {
                return None;
            }
            struct Candidate {
                root: HWND,
                parent: Rect,
                best: Option<Rect>,
                area: i64,
            }
            unsafe extern "system" fn find_browser(hwnd: HWND, data: LPARAM) -> i32 {
                unsafe {
                    let candidate = &mut *(data as *mut Candidate);
                    let mut class = [0; 64];
                    let mut r = zeroed();
                    let mut pt = zeroed();
                    let n = GetClassNameW(hwnd, class.as_mut_ptr(), 64);
                    if IsWindowVisible(hwnd) != 0
                        && class[..n as usize]
                            .iter()
                            .copied()
                            .eq("CefBrowserWindow".encode_utf16())
                        && GetClientRect(hwnd, &mut r) != 0
                        && ClientToScreen(hwnd, &mut pt) != 0
                    {
                        let mut p = candidate.parent;
                        let mut ancestor = GetParent(hwnd);
                        let mut seen = std::collections::HashSet::new();
                        while ancestor != candidate.root {
                            let mut bounds = zeroed();
                            let mut origin = zeroed();
                            if ancestor.is_null()
                                || !seen.insert(ancestor)
                                || IsWindowVisible(ancestor) == 0
                                || GetClientRect(ancestor, &mut bounds) == 0
                                || ClientToScreen(ancestor, &mut origin) == 0
                            {
                                return 1;
                            }
                            let x = p.x.max(origin.x);
                            let y = p.y.max(origin.y);
                            let w = (p.x + p.w).min(origin.x + bounds.right) - x;
                            let h = (p.y + p.h).min(origin.y + bounds.bottom) - y;
                            if w <= 0 || h <= 0 {
                                return 1;
                            }
                            p = Rect { x, y, w, h };
                            ancestor = GetParent(ancestor);
                        }
                        let x = p.x.max(pt.x);
                        let y = p.y.max(pt.y);
                        let w = (p.x + p.w).min(pt.x + r.right) - x;
                        let h = (p.y + p.h).min(pt.y + r.bottom) - y;
                        let area = i64::from(w) * i64::from(h);
                        if w > 0 && h > 0 && area > candidate.area {
                            candidate.best = Some(Rect { x, y, w, h });
                            candidate.area = area;
                        }
                    }
                    1
                }
            }
            let mut candidate = Candidate {
                root,
                parent: Rect {
                    x: client.x,
                    y: client.y,
                    w: client.w,
                    h: client.h,
                },
                best: None,
                area: 0,
            };
            EnumChildWindows(
                root,
                Some(find_browser),
                (&mut candidate as *mut Candidate) as LPARAM,
            );
            if let Some(r) = candidate.best {
                client.x = r.x;
                client.y = r.y;
                client.w = r.w;
                client.h = r.h;
            }
            return Some(client);
        }
        None
    }
}
fn window_target(mode: Mode, win: HWND, front: HWND) -> Option<Target> {
    unsafe {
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
            || GetForegroundWindow() != front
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
            crate::capture::drawn::remove(self.0);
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
pub(crate) fn own_layer(hwnd: HWND) -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let flags = WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TOOLWINDOW;
        pid == GetCurrentProcessId() && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & flags == flags
    }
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
        unobstructed(t, ws, |b| {
            !plan.tiles.iter().any(|a| a.rect.intersects(b))
                && !protected.iter().any(|a| a.intersects(b))
        }) && GetForegroundWindow() == t.win
    }
}
#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmGetWindowAttribute(hwnd: HWND, attr: u32, value: *mut u32, size: u32) -> i32;
}

fn layer_properties(hwnd: HWND) -> crate::capture::Layer {
    unsafe {
        const DWMWA_CLOAKED: u32 = 14;
        let mut cloak = 0;
        let cloaked = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloak, 4) >= 0 && cloak != 0;
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let layered = style & WS_EX_LAYERED != 0;
        let mut alpha = 0;
        let mut flags = 0;
        let known = layered
            && GetLayeredWindowAttributes(hwnd, null_mut(), &mut alpha, &mut flags) != 0
            && flags & LWA_ALPHA != 0;
        crate::capture::Layer {
            cloaked,
            alpha: known.then_some(alpha),
            layered,
            transparent: style & WS_EX_TRANSPARENT != 0,
            tool_or_noactivate: style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0,
        }
    }
}

pub(crate) fn scan_above(
    win: HWND,
    origin: (i32, i32),
    own: impl Fn(HWND) -> bool,
    mut accept: impl FnMut(Rect) -> bool,
) -> bool {
    let mut skipped = 0;
    let mut clear = false;
    unsafe {
        let mut above = win;
        let mut seen = std::collections::HashSet::new();
        while seen.insert(above) {
            above = GetWindow(above, GW_HWNDPREV);
            if above.is_null() {
                clear = true;
                break;
            }
            if IsWindowVisible(above) == 0
                || IsIconic(above) != 0
                || own(above)
                || own_layer(above)
                || !layer_properties(above).blocks()
            {
                skipped += 1;
                continue;
            }
            let mut r = zeroed();
            if GetWindowRect(above, &mut r) == 0 {
                break;
            }
            if r.right <= r.left || r.bottom <= r.top {
                skipped += 1;
                continue;
            }
            if !accept(Rect {
                x: r.left - origin.0,
                y: r.top - origin.1,
                w: r.right - r.left,
                h: r.bottom - r.top,
            }) {
                break;
            }
        }
    }
    crate::diagnose(crate::DiagEvent::Occlusion {
        skipped,
        blocked: u32::from(!clear),
    });
    clear
}

fn unobstructed(t: Target, ws: &[Window], accept: impl FnMut(Rect) -> bool) -> bool {
    scan_above(
        t.win,
        (t.x, t.y),
        |hwnd| ws.iter().any(|w| w.0 == hwnd),
        accept,
    )
}
fn draft_on_screen(t: Target, r: Rect) -> bool {
    unsafe {
        let rect = RECT {
            left: t.x + r.x,
            top: t.y + r.y,
            right: t.x + r.x + r.w,
            bottom: t.y + r.y + r.h,
        };
        let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONULL);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = std::mem::size_of_val(&info) as u32;
        !monitor.is_null()
            && GetMonitorInfoW(monitor, &mut info) != 0
            && rect.left >= info.rcMonitor.left
            && rect.top >= info.rcMonitor.top
            && rect.right <= info.rcMonitor.right
            && rect.bottom <= info.rcMonitor.bottom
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
// A passive STATIC can defer hit tests to its owner. Make the header
// explicitly interactive without transferring activation away from the game.
unsafe extern "system" fn header_proc(
    h: HWND,
    msg: u32,
    w: usize,
    l: isize,
    id: usize,
    _: usize,
) -> isize {
    unsafe {
        match msg {
            WM_NCHITTEST => return HTCLIENT as isize,
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL));
                return 1;
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(h, header_proc, id);
            }
            _ => {}
        }
        DefSubclassProc(h, msg, w, l)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LayerId(pub u8, pub usize, pub usize);

impl LayerId {
    pub(crate) fn report(self, hwnd: HWND, mut error: u32) -> Option<Rect> {
        unsafe {
            let mut r: RECT = zeroed();
            let measured = !hwnd.is_null() && GetWindowRect(hwnd, &mut r) != 0;
            if !measured && !hwnd.is_null() && error == 0 {
                error = GetLastError();
            }
            let visible = !hwnd.is_null() && IsWindowVisible(hwnd) != 0;
            let topmost =
                !hwnd.is_null() && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
            let width = r.right - r.left;
            let height = r.bottom - r.top;
            crate::diagnose(crate::DiagEvent::Window {
                kind: self.0,
                index: self.1,
                total: self.2,
                visible,
                topmost,
                width,
                height,
                error,
            });
            (measured && visible && topmost).then_some(Rect {
                x: r.left,
                y: r.top,
                w: width,
                h: height,
            })
        }
    }
}

fn create_tile(head: bool, origin: (i32, i32), r: Rect, id: LayerId) -> HWND {
    unsafe {
        let h = CreateWindowExW(
            WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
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
            origin.0 + r.x,
            origin.1 + r.y,
            r.w,
            r.h,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        );
        if h.is_null() {
            id.report(h, GetLastError());
        } else if head && SetWindowSubclass(h, header_proc, 1, 0) == 0 {
            id.report(h, GetLastError());
            DestroyWindow(h);
            return null_mut();
        }
        h
    }
}
// A foreground game with capture may own the initial mouse message.
// Accept a fresh press only when the topmost hit really is our drag strip.
fn header_anchor(h: HWND, plan: &Plan, point: POINT) -> Option<(i32, i32)> {
    unsafe {
        if WindowFromPoint(point) != h {
            return None;
        }
        let mut local = point;
        if ScreenToClient(h, &mut local) == 0 {
            return None;
        }
        (plan.hit_at(local.x, local.y) == Some(Event::Moved)).then_some((local.x, local.y))
    }
}

fn run(mail: Arc<Mutex<Mail>>, tx: mpsc::SyncSender<(u64, Event)>) {
    unsafe {
        if SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_null() {
            return;
        }
        PeekMessageW(&mut zeroed(), null_mut(), 0, 0, PM_NOREMOVE);
        let mut positions = [Position::default(), Position::default()];
        let mut ws: Vec<Window> = vec![];
        let mut prev: Option<(Target, Plan)> = None;
        let mut bound = None;
        let mut drag = None;
        let mut primary_down = false;
        let mut typing = [false; 128];
        let mut drag_context = None;
        let mut last_style = Hud::game_style();
        let mut closed_epoch = None;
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
                bound = None;
                cached = None;
                dock_plan = None;
                epoch = e;
                chord = Chord::default();
                // A card refresh invalidates click actions, but must not
                // destroy the captured title bar during the same drag.
                let context = latest.as_ref().map(|(_, f)| (f.mode, f.context));
                if drag.is_none() || context != drag_context {
                    clear(&mut ws, &mut drag);
                    prev = None;
                }
                drag_context = context;
                for p in &mut positions {
                    p.page = 0;
                }
            }
            let primary = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
                2
            } else {
                1
            };
            let down = GetAsyncKeyState(primary) < 0;
            let pressed = down && !primary_down;
            primary_down = down;
            let mut released = false;
            let mut handled = false;
            let mut msg: MSG = zeroed();
            for _ in 0..128 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if let (Some((_, f)), Some((t, plan))) = (&latest, &prev) {
                    if msg.message == WM_LBUTTONDOWN
                        && GetForegroundWindow() == t.win
                        && ws.get(1).is_some_and(|v| v.0 == msg.hwnd)
                        && let Some(results) = &f.search_results
                        && let Some(tile) = plan.tiles.get(1)
                    {
                        let y = (msg.lParam >> 16) as i16 as i32;
                        let i = (y * tile.lines.len() as i32 / tile.rect.h) as usize;
                        if let Some(line) = tile.lines.get(i)
                            && let Some(idx) = f.rows.iter().position(|row| row == line)
                            && let Some(&id) = results.get(idx)
                        {
                            let _ = tx.try_send((epoch, Event::Replace(id)));
                        }
                        continue;
                    }
                    if ws.first().is_some_and(|v| v.0 == msg.hwnd) && GetForegroundWindow() == t.win
                    {
                        let p = &mut positions[f.mode as usize];
                        let x = msg.lParam as i16 as i32;
                        let y = (msg.lParam >> 16) as i16 as i32;
                        match msg.message {
                            WM_LBUTTONDOWN => {
                                handled = true;
                                if let Some(mut event) = plan.hit_at(x, y) {
                                    match event {
                                        Event::Hide => {
                                            let state = &HIDDEN[Mode::Game as usize];
                                            let epoch = state.load(Ordering::Acquire);
                                            let next = epoch.wrapping_add(1);
                                            if epoch & 1 == 0
                                                && state.compare_exchange(
                                                    epoch, next, Ordering::AcqRel, Ordering::Acquire,
                                                ).is_ok()
                                            {
                                                closed_epoch = Some(next);
                                            }
                                            continue;
                                        }
                                        Event::Collapsed(c) => {
                                            p.folded = c;
                                            FOLD[f.mode as usize].store(c, Ordering::Relaxed)
                                        }
                                        Event::Page(d) => {
                                            p.page = (p.page + d) % plan.pages;
                                            event = Event::Page(p.page)
                                        }
                                        Event::Tab(_) | Event::SearchKey(_) | Event::Replace(_) => {
                                        }
                                        Event::Moved => {
                                            SetCapture(msg.hwnd);
                                            drag = Some((x, y));
                                            continue;
                                        }
                                    }
                                    let _ = tx.try_send((epoch, event));
                                }
                            }
                            WM_LBUTTONUP if drag.is_some() => {
                                released = true;
                                continue;
                            }
                            _ => {}
                        }
                    }
                }
                DispatchMessageW(&msg);
            }
            let Some((stamp, f)) = latest.filter(|(s, frame)| {
                // Draft lifetime is controlled by the bridge's explicit revocation.
                !frame.draft.is_empty() || live(s.elapsed(), Some(*s) == rejected)
            }) else {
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
                    if !f.draft.is_empty() {
                        if Hud::hidden(f.mode) {
                            return None;
                        }
                        let resolve = |binding| {
                            let hwnd = mail.lock().unwrap().draft_window;
                            draft_target(binding, hwnd)
                        };
                        let t = resolve(bound)?;
                        bound = Some(t);
                        let mut plan = draft_plan(&f.draft, t.w, t.h)?;
                        let mut above = Vec::new();
                        if !unobstructed(t, &ws, |r| {
                            above.push(r);
                            true
                        }) || resolve(bound) != Some(t)
                        {
                            return None;
                        }
                        trim_draft(&mut plan, |r| draft_on_screen(t, r), &above);
                        if prev
                            .as_ref()
                            .is_some_and(|(old, p)| *old == t && p.tiles == plan.tiles)
                        {
                            return Some(!ws.is_empty());
                        }
                        clear(&mut ws, &mut drag);
                        for tile in &plan.tiles {
                            if resolve(bound) != Some(t)
                                || mail.lock().unwrap().revision != revision
                            {
                                return None;
                            }
                            let id = LayerId(0, ws.len(), plan.tiles.len());
                            let hwnd = create_tile(false, (t.x, t.y), tile.rect, id);
                            if hwnd.is_null() {
                                return None;
                            }
                            ws.push(Window(hwnd));
                            if !paint(id, hwnd, (t.x, t.y), tile, &plan, false, None, None) {
                                return None;
                            }
                        }
                        prev = Some((t, plan));
                        return Some(!ws.is_empty());
                    }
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
                    let id = LayerId(0, 0, 1);
                    let hwnd = create_tile(false, (t.x, t.y), rect, id);
                    if hwnd.is_null() {
                        return None;
                    }
                    ws.push(Window(hwnd));
                    let valid = || {
                        target(Mode::Client) == Some(t)
                            && space(t) == Some(area)
                            && live(stamp.elapsed(), mail.lock().unwrap().revision != revision)
                    };
                    if !valid()
                        || !paint(
                            id,
                            hwnd,
                            (t.x, t.y),
                            &plan.tiles[0],
                            &plan,
                            false,
                            None,
                            None,
                        )
                        || !valid()
                    {
                        return None;
                    }
                    dock_plan = Some(plan);
                    Some(true)
                })();
                if shown.is_none() {
                    prev = None;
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
                let mut style = Hud::game_style();
                if pressed
                    && !handled
                    && drag.is_none()
                    && !Hud::hidden(f.mode)
                    && let (Some(header), Some((_, old))) = (ws.first(), &prev)
                {
                    let mut cursor = zeroed();
                    if GetCursorPos(&mut cursor) != 0
                        && let Some(anchor) = header_anchor(header.0, old, cursor)
                    {
                        SetCapture(header.0);
                        drag = Some(anchor);
                    }
                }
                // WS_EX_NOACTIVATE leaves the game in the foreground.
                // Background SetCapture does not guarantee mouse messages
                // outside the header. Sample the screen pointer for this drag.
                if let Some((ax, ay)) = drag {
                    let mut cursor: POINT = zeroed();
                    if GetCursorPos(&mut cursor) == 0 || GetForegroundWindow() != t.win {
                        return None;
                    }
                    let limits = plan(&f, p, t.w, t.h, t.dpi)?.limits;
                    style = style.moved((cursor.x - t.x - ax, cursor.y - t.y - ay), limits);
                    if released || GetAsyncKeyState(primary) >= 0 {
                        drag = None;
                        ReleaseCapture();
                        Hud::set_game_style(style);
                        let _ = tx.try_send((epoch, Event::Moved));
                    }
                }
                p.xy = Some(style.xy());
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
                if f.search_results.is_some()
                    && !p.folded
                    && sample(t).is_some()
                    && GetAsyncKeyState(17) >= 0
                    && GetAsyncKeyState(18) >= 0
                {
                    for k in (65u8..=90).chain([8, 27, 13]) {
                        let down = GetAsyncKeyState(k.into()) < 0;
                        if !std::mem::replace(&mut typing[k as usize], down) && down {
                            let _ = tx.try_send((epoch, Event::SearchKey(k)));
                        }
                    }
                } else {
                    typing.fill(false);
                }
                if ws.is_empty()
                    || style.transparency != last_style.transparency
                    || prev.as_ref().is_none_or(|(o, p)| {
                        *o != t || p.tiles != plan.tiles || p.pages != plan.pages
                    })
                {
                    if target(f.mode) != Some(t) || mail.lock().unwrap().epoch != epoch {
                        return None;
                    }
                    ws.truncate(plan.tiles.len());
                    for (i, tile) in plan.tiles.iter().enumerate() {
                        let id = LayerId(1, i, plan.tiles.len());
                        if i == ws.len() {
                            let hwnd = create_tile(
                                i == 0 || (i == 1 && f.search_results.is_some()),
                                (t.x, t.y),
                                tile.rect,
                                id,
                            );
                            if hwnd.is_null() {
                                return None;
                            }
                            ws.push(Window(hwnd));
                        }
                        if GetForegroundWindow() != t.win
                            || !live(stamp.elapsed(), mail.lock().unwrap().epoch != epoch)
                            || !paint(
                                id,
                                ws[i].0,
                                (t.x, t.y),
                                tile,
                                &plan,
                                i == 0,
                                Some(style),
                                None,
                            )
                        {
                            return None;
                        }
                    }
                }
                last_style = style;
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
        // Only undo this worker's close action, never a subsequent shortcut.
        if let Some(epoch) = closed_epoch {
            let _ = HIDDEN[Mode::Game as usize].compare_exchange(
                epoch,
                epoch.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }
}
pub(crate) fn badge(
    id: LayerId,
    hwnd: HWND,
    origin: (i32, i32),
    rect: Rect,
    font: i32,
    text: String,
    preferred: bool,
    hover: bool,
) -> bool {
    let tile = Tile {
        rect,
        lines: text
            .lines()
            .enumerate()
            .map(|(i, line)| Row {
                text: line.into(),
                tone: if i > 0 {
                    Tone::Normal
                } else if preferred {
                    Tone::Preferred
                } else {
                    Tone::Reference
                },
            })
            .collect(),
    };
    let p = Plan {
        tiles: vec![tile],
        pages: 1,
        tabs: vec![],
        font,
        limits: (0, 0),
    };
    paint(
        id,
        hwnd,
        origin,
        &p.tiles[0],
        &p,
        false,
        Some(Hud::game_style()),
        Some(if hover {
            0xffffff
        } else if preferred {
            0x97f756
        } else {
            0xffac77
        }),
    )
}

fn paint(
    id: LayerId,
    hwnd: HWND,
    origin: (i32, i32),
    tile: &Tile,
    p: &Plan,
    head: bool,
    style: Option<GameStyle>,
    border: Option<u32>,
) -> bool {
    unsafe {
        let r = tile.rect;
        let Some(len) = crate::screen::rgba_len(r.w, r.h).filter(|&n| n <= isize::MAX as usize)
        else {
            return false;
        };
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return false;
        }
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = r.w;
        info.bmiHeader.biHeight = -r.h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let first = IsWindowVisible(hwnd) == 0;
        let mut error = 0;
        let ok = !bits.is_null()
            && render(dc, bmp, tile, p, head, border, || {
                if let Some(style) = style {
                    if GdiFlush() == 0 {
                        return false;
                    }
                    let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), len);
                    style.layer(pixels, head);
                    if let Some(color) = border {
                        round_badge(pixels, r.w, r.h, p.font, color);
                    }
                }
                #[cfg(test)]
                {
                    assert_ne!(GdiFlush(), 0);
                    let dib = std::slice::from_raw_parts(bits.cast::<u8>(), len);
                    assert!(dib.chunks_exact(4).any(|pixel| pixel[..3] != [0; 3]),
                        "empty DIB for layer {}", id.1);
                }
                let submit = || {
                    UpdateLayeredWindow(
                        hwnd,
                        null_mut(),
                        &POINT {
                            x: origin.0 + r.x,
                            y: origin.1 + r.y,
                        },
                        &SIZE { cx: r.w, cy: r.h },
                        dc,
                        &POINT { x: 0, y: 0 },
                        0,
                        &BLENDFUNCTION {
                            BlendOp: 0,
                            BlendFlags: 0,
                            SourceConstantAlpha: if style.is_some() { 255 } else { 242 },
                            AlphaFormat: if style.is_some() {
                                AC_SRC_ALPHA as u8
                            } else {
                                0
                            },
                        },
                        ULW_ALPHA,
                    ) != 0
                };
                if !submit() {
                    error = GetLastError();
                    return false;
                }
                if first {
                    // ShowWindow returns prior visibility, not success. Re-submit
                    // the same premultiplied DIB after the visibility transition.
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    if !submit() {
                        error = GetLastError();
                        return false;
                    }
                }
                true
            });
        DeleteDC(dc);
        DeleteObject(bmp);
        if !ok {
            id.report(hwnd, error);
            return false;
        }
        if SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        ) == 0
        {
            id.report(hwnd, GetLastError());
            return false;
        }
        let rect = Rect {
            x: origin.0 + r.x,
            y: origin.1 + r.y,
            ..r
        };
        if id.report(hwnd, 0) != Some(rect) {
            return false;
        }
        crate::capture::drawn::publish(hwnd, rect);
        true
    }
}

fn round_badge(pixels: &mut [u8], w: i32, h: i32, font: i32, color: u32) {
    let radius = (font / 2).max(2);
    let stroke = (font / 10).max(1);
    for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
        let x = i as i32 % w;
        let y = i as i32 / w;
        let dx = (radius - x.min(w - 1 - x)).max(0);
        let dy = (radius - y.min(h - 1 - y)).max(0);
        let dist = dx * dx + dy * dy;
        if dist > radius * radius {
            px.fill(0)
        } else if dist > (radius - stroke).pow(2) {
            px.copy_from_slice(&[(color >> 16) as u8, (color >> 8) as u8, color as u8, 255]);
        }
    }
}
fn render(
    dc: HDC,
    bmp: HBITMAP,
    tile: &Tile,
    p: &Plan,
    head: bool,
    border: Option<u32>,
    present: impl FnOnce() -> bool,
) -> bool {
    unsafe {
        let r = tile.rect;
        let make_font = |size: i32, weight| {
            CreateFontW(
                -size,
                0,
                0,
                0,
                weight,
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
        };
        let font = make_font(p.font, if head { 650 } else { 500 });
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
            if head {
                // Six visible grip dots, including on the collapsed tile.
                let unit = (p.font / 7).max(2);
                let mid = bounds.bottom / 2;
                SetDCBrushColor(dc, 0xdac8a0);
                for x in [unit * 2, unit * 4] {
                    for y in [mid - 3 * unit, mid, mid + 3 * unit] {
                        FillRect(
                            dc,
                            &RECT {
                                left: x,
                                top: y,
                                right: x + unit,
                                bottom: y + unit,
                            },
                            GetStockObject(DC_BRUSH) as HBRUSH,
                        );
                    }
                }
                bounds.left = p.font + 3;
            }
            if head {
                for (i, (c, _)) in p.controls().enumerate() {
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
                let mut accent = if i == 0 && border.is_some() {
                    make_font(p.font * 6 / 5, 700)
                } else if i + 1 == tile.lines.len() && border.is_some() {
                    // Leave room for both ranks, including three-digit denominators.
                    make_font(p.font * 5 / 6, 500)
                } else if i == 1 && p.limits == (0, 0) && border.is_none() && !head {
                    make_font((p.font * 4 / 5).max(9), 500)
                } else {
                    null_mut()
                };
                if !accent.is_null() {
                    SelectObject(dc, accent);
                }
                // Fit each badge line to its actual GDI glyphs before DrawText
                // can truncate a rate or the global rank on four-card rows.
                let narrow_body = !head && p.limits != (0, 0) && r.w < 28 * p.font;
                let badge = !head && border.is_none() && p.limits == (0, 0);
                if badge
                    || border.is_some()
                    || narrow_body
                    || (head && !compact && p.tabs.is_empty())
                {
                    let text: Vec<_> = line.text.encode_utf16().collect();
                    let mut size: SIZE = zeroed();
                    let available = bounds.right - bounds.left - if badge { 2 } else { 6 };
                    let mut px = if badge && i == 1 {
                        (p.font * 4 / 5).max(9)
                    } else if badge || head || narrow_body {
                        p.font
                    } else if i == 0 {
                        p.font * 6 / 5
                    } else if i + 1 == tile.lines.len() {
                        p.font * 5 / 6
                    } else {
                        p.font
                    };
                    while px > 1
                        && GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size)
                            != 0
                        && size.cx > available
                    {
                        px = (px * available / size.cx).max(1);
                        let smaller = make_font(
                            px,
                            if head {
                                650
                            } else if i == 0 && !badge {
                                700
                            } else {
                                500
                            },
                        );
                        if smaller.is_null() {
                            break;
                        }
                        SelectObject(dc, smaller);
                        if !accent.is_null() {
                            DeleteObject(accent);
                        }
                        accent = smaller;
                    }
                }
                draw(
                    &line.text,
                    RECT {
                        left: bounds.left + 3,
                        right: bounds.right - 3,
                        top: y,
                        bottom: y + h,
                    },
                    if i == 0
                        && let Some(color) = border
                    {
                        color
                    } else {
                        match line.tone {
                            Tone::Blue => 0xffac77,
                            Tone::Normal => 0xfff6ed,
                            Tone::Preferred => 0x97f756,
                            Tone::LowSample => 0x70beff,
                            Tone::Reference => 0xdab8a0,
                        }
                    },
                    if compact
                        || (!head && p.limits == (0, 0))
                        || r.w != p.tiles[0].rect.w
                        || (!head && p.tiles.len() == 1)
                    {
                        DT_CENTER
                    } else {
                        DT_LEFT
                    },
                );
                if !accent.is_null() {
                    SelectObject(dc, font);
                    DeleteObject(accent);
                }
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

#[cfg(test)]
impl LayerId {
    pub(crate) fn check_pixel(self, hwnd: HWND, expected: Rect, color: u32, tolerance: u8) {
        #[link(name = "dwmapi")]
        unsafe extern "system" {
            fn DwmFlush() -> i32;
            fn DwmIsCompositionEnabled(enabled: *mut i32) -> i32;
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> HANDLE;
            fn CloseDesktop(desktop: HANDLE) -> i32;
        }
        unsafe {
            assert_eq!(self.report(hwnd, 0), Some(expected), "layer {}", self.1);
            let mut enabled = 0;
            let composed = DwmIsCompositionEnabled(&mut enabled) >= 0 && enabled != 0;
            let input = OpenInputDesktop(0, 0, 1); // DESKTOP_READOBJECTS
            let interactive = !input.is_null();
            if interactive {
                CloseDesktop(input);
            }
            if composed && interactive {
                assert_eq!(DwmFlush(), 0);
            }
            let point = POINT { x: expected.x + expected.w / 2, y: expected.y };
            // WindowFromPoint can skip click-through layered windows.
            let mut above = GetWindow(hwnd, GW_HWNDPREV);
            let mut seen = std::collections::HashSet::new();
            let mut clear = !MonitorFromPoint(point, MONITOR_DEFAULTTONULL).is_null();
            while clear && !above.is_null() {
                assert!(seen.insert(above));
                if IsWindowVisible(above) != 0 && IsIconic(above) == 0 {
                    let layer = layer_properties(above);
                    if layer.cloaked || layer.alpha == Some(0) {
                        above = GetWindow(above, GW_HWNDPREV);
                        continue;
                    }
                    let mut rect = zeroed();
                    clear = GetWindowRect(above, &mut rect) != 0 && PtInRect(&rect, point) == 0;
                }
                above = GetWindow(above, GW_HWNDPREV);
            }
            if !clear {
                assert!(self.1 != 0 || !interactive, "first layer sample off-screen or covered");
                eprintln!("layer {} off-screen or covered, checked DIB only", self.1);
                return;
            }
            let desktop = GetDC(null_mut());
            if desktop.is_null() && !interactive {
                eprintln!("no input desktop or screen DC, checked DIB only");
                return;
            }
            assert!(!desktop.is_null());
            let dc = CreateCompatibleDC(desktop);
            let bmp = CreateCompatibleBitmap(desktop, 1, 1);
            let old = SelectObject(dc, bmp);
            // Top edge, away from text and rounded corners. CAPTUREBLT
            // includes the compositor's layered windows.
            let ok = BitBlt(
                dc,
                0,
                0,
                1,
                1,
                desktop,
                point.x,
                point.y,
                SRCCOPY | CAPTUREBLT,
            );
            let sample = GetPixel(dc, 0, 0);
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
            ReleaseDC(null_mut(), desktop);
            if (ok == 0 || sample == u32::MAX || sample == 0) && (!interactive || !composed) {
                eprintln!("layer {} empty screen capture (interactive={interactive}, DWM={composed}), checked DIB only", self.1);
                return;
            }
            assert_ne!(ok, 0);
            assert_ne!(sample, u32::MAX);
            for shift in [0, 8, 16] {
                assert!(
                    ((sample >> shift) as u8).abs_diff((color >> shift) as u8) <= tolerance,
                    "layer {} pixel {sample:x}, expected {color:x}",
                    self.1
                );
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "interactive desktop, also run by synthetic_header_drag"]
    fn first_tile_pixels() {
        for draft in [false, true] {
            thread::spawn(move || unsafe {
                assert!(
                    !SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
                        .is_null()
                );
                PeekMessageW(&mut zeroed(), null_mut(), 0, 0, PM_NOREMOVE);
                let p = if draft {
                    let badges = [0, 1].map(|i| DraftBadge {
                        slot: Slot::Bench(i),
                        text: "D 45.6%".into(),
                        me: false,
                    });
                    draft_plan(&badges, 1280, 720).unwrap()
                } else {
                    let f = Frame {
                        mode: Mode::Game,
                        title: "HUD".into(),
                        rows: vec![Row {
                            text: "Body".into(),
                            tone: Tone::Normal,
                        }],
                        ..Default::default()
                    };
                    plan(&f, &Position::default(), 1280, 720, 96).unwrap()
                };
                assert_eq!(p.tiles.len(), 2);
                let mut windows = vec![];
                for (i, tile) in p.tiles.iter().enumerate() {
                    let id = LayerId(u8::from(!draft), i, 2);
                    let head = !draft && i == 0;
                    let win = Window(create_tile(head, (0, 0), tile.rect, id));
                    assert!(!win.0.is_null());
                    let style = (!draft).then_some(GameStyle {
                        transparency: 0,
                        ..Default::default()
                    });
                    assert!(paint(id, win.0, (0, 0), tile, &p, head, style, None));
                    windows.push((id, win, tile.rect, head));
                }
                for (id, win, r, head) in &windows {
                    id.check_pixel(
                        win.0,
                        *r,
                        if *head { 0x54311b } else { 0x271a11 },
                        if draft { 14 } else { 8 },
                    );
                }
            })
            .join()
            .unwrap();
        }
    }

    #[test]
    #[ignore = "run separately from other native window tests"]
    fn synthetic_header_drag() {
        // CI selects this exact test. Exercise clean threads before creating back.
        first_tile_pixels();
        crate::screen::Screen::first_bar_pixels();
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetCapture() -> HWND;
            fn GetActiveWindow() -> HWND;
        }
        let frame = Frame {
            mode: Mode::Game,
            title: "封魔剑魂".into(),
            rows: vec![Row {
                text: "选卡".into(),
                tone: Tone::Normal,
            }],
            ..Default::default()
        };
        unsafe {
            let prior = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            assert!(!prior.is_null());
            // Use our own hit target behind both layered windows. SS_NOTIFY
            // prevents STATIC from forwarding hits through the backing window.
            let back = Window(CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("Synthetic game"),
                WS_POPUP | 0x100,
                40,
                40,
                720,
                420,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            ));
            assert!(!back.0.is_null());
            ShowWindow(back.0, SW_SHOWNOACTIVATE);
            let active = GetActiveWindow();
            let foreground = GetForegroundWindow();
            let initial = plan(&frame, &Position::default(), 1280, 720, 96).unwrap();
            let ws = [0, 1].map(|i| {
                Window(create_tile(
                    i == 0,
                    (40, 40),
                    initial.tiles[i].rect,
                    LayerId(1, i, 2),
                ))
            });
            let head = ws[0].0;
            for (dpi, transparency) in [(96, 0), (120, 50), (144, 100), (192, 0)] {
                let mut style = GameStyle {
                    transparency,
                    ..Default::default()
                };
                let mut pos = Position {
                    xy: Some((0., 0.)),
                    ..Default::default()
                };
                let mut anchor = None;
                for (x, y) in [(0, 0), (160, 140), (220, 180)] {
                    let p = plan(&frame, &pos, 1280, 720, dpi).unwrap();
                    assert_eq!(p.tiles.len(), 2);
                    for (i, tile) in p.tiles.iter().enumerate() {
                        let h = ws[i].0;
                        assert!(paint(
                            LayerId(1, i, 2),
                            h,
                            (40, 40),
                            tile,
                            &p,
                            i == 0,
                            Some(style),
                            None
                        ));
                        let mut r = zeroed();
                        assert_ne!(GetWindowRect(h, &mut r), 0);
                        assert_eq!(
                            (r.left, r.top),
                            (40 + x, 40 + y + i as i32 * p.tiles[0].rect.h)
                        );
                        assert_ne!(IsWindowVisible(h), 0);
                        assert_eq!(
                            GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0,
                            i == 1
                        );
                    }
                    let point = POINT {
                        x: x + 46,
                        y: y + 46,
                    };
                    let body = POINT {
                        x: point.x,
                        y: point.y + p.tiles[0].rect.h,
                    };
                    assert_eq!(WindowFromPoint(body), back.0);
                    assert_eq!(header_anchor(head, &p, body), None);
                    assert_eq!(header_anchor(head, &p, point), Some((6, 6)));
                    assert_eq!(GetActiveWindow(), active);
                    assert_eq!(GetForegroundWindow(), foreground);
                    if x == 0 {
                        assert!(GetCapture().is_null());
                        anchor = header_anchor(head, &p, point);
                        SetCapture(head);
                    }
                    assert_eq!(GetCapture(), head);
                    if x == 220 {
                        assert_ne!(ReleaseCapture(), 0);
                        assert!(GetCapture().is_null());
                        assert_eq!(WindowFromPoint(body), back.0);
                        break;
                    }
                    let (ax, ay) = anchor.unwrap();
                    let (cx, cy) = if x == 0 { (206, 186) } else { (266, 226) };
                    if x == 0 {
                        assert!(cy > 40 + p.tiles[0].rect.h);
                        assert_eq!(header_anchor(head, &p, POINT { x: cx, y: cy }), None);
                    }
                    style = style.moved((cx - 40 - ax, cy - 40 - ay), p.limits);
                    pos.xy = Some(style.xy());
                }
            }
            drop(ws);
            drop(back);
            SetThreadDpiAwarenessContext(prior);
        }
    }

    #[test]
    fn hidden_hud() {
        let frame = Frame {
            mode: Mode::Game,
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
            assert_eq!(p.tiles.len(), 2);
            let r = p.tiles[0].rect;
            assert_eq!(p.hit_at(r.w * 3 / 8, r.h - 1), Some(Event::Tab(1)));
            assert_eq!((r.x, r.y), if edge < 0. { (0, 0) } else { p.limits });
            assert!(p.pages > 1);
            assert_eq!(p.hit(-1), None);
            assert_eq!(p.hit(0), Some(Event::Moved));
            assert_eq!(p.hit(r.w - 5 * p.font), Some(Event::Page(1)));
            assert_eq!(p.hit(r.w - 3 * p.font), Some(Event::Collapsed(true)));
            assert_eq!(p.hit(r.w - 1), Some(Event::Hide));
            assert_eq!(p.hit(r.w), None);

            let mut windows = Vec::new();
            unsafe {
                for (i, tile) in p.tiles.iter().enumerate() {
                    let head = i == 0;
                    let hwnd = create_tile(head, (0, 0), tile.rect, LayerId(1, i, 2));
                    if head {
                        assert_eq!(SendMessageW(hwnd, WM_NCHITTEST, 0, 0), HTCLIENT as isize);
                        assert_eq!(
                            SendMessageW(hwnd, WM_MOUSEACTIVATE, 0, 0),
                            MA_NOACTIVATE as isize
                        );
                    }
                    assert!(!hwnd.is_null());
                    windows.push(Window(hwnd));
                    let mut name = [0u16; 32];
                    let n = GetClassNameW(hwnd, name.as_mut_ptr(), 32);
                    assert_eq!(
                        String::from_utf16_lossy(&name[..n as usize]).to_ascii_uppercase(),
                        "STATIC"
                    );
                    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    assert!(own_layer(hwnd));
                    let required = WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
                    assert_eq!(ex & required, required);
                    assert_eq!(ex & WS_EX_TRANSPARENT != 0, !head);
                    assert_eq!(GetWindowLongW(hwnd, GWL_STYLE) & 0x100 != 0, head);
                    let r = tile.rect;
                    assert!(r.x >= 0 && r.y >= 0 && r.x + r.w <= 1280 && r.y + r.h <= 720);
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
                    assert!(render(dc, bmp, tile, &p, head, None, || {
                        sampled = Some(GetPixel(dc, 0, 0));
                        true
                    }));
                    assert_eq!(sampled, Some(if head { 0x54311b } else { 0x271a11 }));
                    assert_ne!(GdiFlush(), 0);
                    // Check for ink without assuming a font or glyph position.
                    let pixels =
                        std::slice::from_raw_parts(bits.cast::<u32>(), (r.w * r.h) as usize);
                    assert!(pixels.iter().any(|v| (v ^ pixels[0]) & 0xffffff != 0));
                    let bgra =
                        std::slice::from_raw_parts_mut(bits.cast::<u8>(), (r.w * r.h * 4) as usize);
                    GameStyle::default().layer(bgra, head);
                    assert_eq!(bgra[3], 115);
                    assert!(bgra.chunks_exact(4).any(|v| v[3] > 115));
                    assert!(
                        bgra.chunks_exact(4)
                            .all(|v| v[..3].iter().all(|c| *c <= v[3]))
                    );
                    assert!(!render(dc, bmp, tile, &p, head, None, || false));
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
        let client = target(Mode::Client).and_then(space);
        let front = client.is_some();
        let pinned = GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
        let mut pos = remembered.filter(|&(x, y)| {
            let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = std::mem::size_of_val(&info) as u32;
            !m.is_null()
                && GetMonitorInfoW(m, &mut info) != 0
                && x >= info.rcWork.left
                && y >= info.rcWork.top
                && x + w <= info.rcWork.right
                && y + b <= info.rcWork.bottom
        });
        if automatic
            && pos.is_none()
            && let Some(a) = client
        {
            let dpi = GetDpiForWindow(h).max(1);
            let scale = |v: i32| (v as f64 * a.dpi as f64 / dpi as f64).ceil() as i32;
            pos = Some(draft_origin(a.work, a.outer, scale(w), scale(b)));
        }
        // Move only on opening. A later repaint must not fight a native drag.
        if automatic || pos.is_some() || front != pinned {
            let z = if front {
                HWND_TOPMOST
            } else if pinned {
                HWND_NOTOPMOST
            } else {
                HWND_TOP
            };
            let (x, y) = pos.unwrap_or((r.left, r.top));
            let flags = SWP_NOSIZE | SWP_NOACTIVATE | if pos.is_some() { 0 } else { SWP_NOMOVE };
            if SetWindowPos(h, z, x, y, 0, 0, flags) == 0 || GetWindowRect(h, &mut r) == 0 {
                return None;
            }
        }
        Some((r.left, r.top))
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
        assert_eq!(GetActiveWindow(), anchor);
        let draft = create();
        // Other desktop windows can separate the two HWNDs. Require an
        // actual transition from below the anchor to above it.
        let above = |lower: HWND, upper: HWND, stage: &str| {
            let mut seen = std::collections::HashSet::new();
            let mut current = lower;
            while current != upper {
                assert!(
                    !current.is_null() && seen.insert(current),
                    "{stage}: expected {upper:p} above {lower:p}, visited {seen:?}"
                );
                current = GetWindow(current, GW_HWNDPREV);
            }
            println!("{stage}: intervening windows={}", seen.len() - 1);
        };
        assert_ne!(
            SetWindowPos(
                draft,
                anchor,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE
            ),
            0
        );
        above(draft, anchor, "initial");
        assert_eq!(GetActiveWindow(), anchor);
        assert!(place_draft(draft as isize, true, Some((40, 40))).is_some());
        assert_eq!(IsWindowVisible(draft), 0);
        above(anchor, draft, "placed");
        ShowWindow(draft, SW_SHOWNOACTIVATE);
        assert_ne!(IsWindowVisible(draft), 0);
        assert_eq!(GetActiveWindow(), anchor);
        above(anchor, draft, "shown");
        // Feed the same origin calculation to the HWND placement path without
        // requiring a foreground LeagueClientUx process.
        let monitor = MonitorFromWindow(anchor, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        assert_ne!(GetMonitorInfoW(monitor, &mut info), 0);
        let r = info.rcWork;
        let work = Rect {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        };
        for dpi in [96, 120, 144, 192] {
            let w = (374 * dpi / 96).min((work.w - 12) / 2);
            let h = (632 * dpi / 96).min(work.h);
            let flags = SWP_NOACTIVATE | SWP_NOZORDER;
            assert_ne!(
                SetWindowPos(draft, null_mut(), 0, 0, w, h, flags | SWP_NOMOVE),
                0
            );
            for client in [
                Rect {
                    w: work.w - w - 12,
                    ..work
                },
                work,
            ] {
                assert_ne!(
                    SetWindowPos(
                        anchor,
                        null_mut(),
                        client.x,
                        client.y,
                        client.w,
                        client.h,
                        flags
                    ),
                    0
                );
                let origin = draft_origin(work, client, w, h);
                let x = if client.w == work.w {
                    r.right - w
                } else {
                    r.right - w - 6
                };
                assert_eq!(origin, (x, r.top));
                assert_eq!(
                    place_draft(draft as isize, true, Some(origin)),
                    Some(origin)
                );
                let mut actual = zeroed();
                assert_ne!(GetWindowRect(draft, &mut actual), 0);
                assert_eq!(
                    (actual.left, actual.top, actual.right, actual.bottom),
                    (x, r.top, x + w, r.top + h)
                );
                assert_ne!(IsWindowVisible(draft), 0);
                above(anchor, draft, "positioned");
                assert_eq!(GetActiveWindow(), anchor);
                assert_eq!(place_draft(draft as isize, false, None), Some(origin));
            }
        }
        summon_draft(draft as isize);
        above(anchor, draft, "summoned");
        DestroyWindow(draft);
        DestroyWindow(anchor);
    }
}
