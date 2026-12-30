mod cards;
mod game;
use super::{layout::*, *};
use std::{
    mem::zeroed,
    ptr::null_mut,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Instant,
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
    listener: Option<thread::Thread>,
    message_thread: u32,
    draft_window: isize,
    cards: cards::Cache,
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
        let (tx, rx) = mpsc::channel();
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
    pub fn wake_on_event(&self, thread: thread::Thread) {
        self.mail.lock().unwrap().listener = Some(thread);
    }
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
            && next.has_draft()
            && next == old.as_ref()
        {
            *stamp = Instant::now();
            return;
        }
        let same_session = m
            .latest
            .as_ref()
            .zip(f.as_ref())
            .is_some_and(|((_, old), next)| {
                old.mode == next.mode
                    && old.context == next.context
                    && (next.mode == Mode::Game
                        || (old.tabs == next.tabs
                            && old.choice_ids == next.choice_ids
                            && old.search_results.is_some() == next.search_results.is_some()))
            });
        if !same_session {
            m.epoch += 1;
        }
        if !same_session || f.as_ref().is_none_or(|f| f.draft_cards.is_empty()) {
            m.cards.clear();
        }
        m.revision += 1;
        m.docked = false;
        m.size = size;
        m.latest = f.map(|a| (Instant::now(), Arc::new(a)));
        if m.message_thread != 0 {
            // A posted message wakes MsgWaitForMultipleObjectsEx for a new game frame.
            unsafe { PostThreadMessageW(m.message_thread, WM_NULL, 0, 0) };
        }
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
        window_target(
            mode,
            if mode == Mode::Game {
                crate::game_foreground() as HWND
            } else {
                win
            },
            win,
        )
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
            || (if mode == Mode::Game {
                crate::game_foreground() as HWND != win
            } else {
                GetForegroundWindow() != front
            })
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
        }
        h
    }
}
fn run(mail: Arc<Mutex<Mail>>, tx: mpsc::Sender<(u64, Event)>) {
    unsafe {
        if SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_null() {
            return;
        }
        PeekMessageW(&mut zeroed(), null_mut(), 0, 0, PM_NOREMOVE);
        mail.lock().unwrap().message_thread = GetCurrentThreadId();
        let mut game: Option<game::Game> = None;
        let mut ws: Vec<Window> = vec![];
        let mut prev: Option<(Target, Plan)> = None;
        let mut bound = None;

        let mut closed_epoch = None;
        let mut epoch = 0;
        let mut chord = Chord::default();
        let mut rejected = None;
        let mut cached = None;
        let mut card_reader = cards::Reader::default();
        let mut dock_plan: Option<Plan> = None;
        loop {
            MsgWaitForMultipleObjectsEx(
                0,
                null_mut(),
                if game.is_some() { 12 } else { 25 },
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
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
                if latest.as_ref().is_none_or(|(_, frame)| {
                    frame.mode != Mode::Game
                        || game.as_ref().is_some_and(|g| !g.in_context(frame.context))
                }) {
                    game = None;
                } else if let Some(g) = &game {
                    // Explicit revocation followed by a repost before this tick.
                    g.drain();
                }
                ws.clear();
                prev = None;
            }
            let mut msg: MSG = zeroed();
            for _ in 0..128 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let Some((stamp, f)) = latest.filter(|(s, frame)| {
                // Draft lifetime is controlled by the bridge's explicit revocation.
                frame.has_draft()
                    || live(s.elapsed(), Some(*s) == rejected)
                    || game.as_ref().is_some_and(game::Game::dragging)
            }) else {
                game = None;
                ws.clear();
                prev = None;
                cached = None;
                dock_plan = None;
                mail.lock().unwrap().docked = false;
                chord = Chord::default();
                continue;
            };
            let send = |event| {
                if tx.send((epoch, event)).is_ok()
                    && let Some(listener) = &mail.lock().unwrap().listener
                {
                    listener.unpark();
                }
            };
            let shortcut = |t: Target, folded: bool, chord: &mut Chord, idle: bool| {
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
                        send(Event::Collapsed(!folded));
                    }
                }
            };
            if f.mode == Mode::Client {
                let shown = (|| {
                    if f.has_draft() {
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
                        if !f.draft_cards.is_empty() {
                            plan.tiles.extend(card_reader.tiles(&mail, &f, t, revision));
                        }
                        trim_draft(&mut plan, |r| draft_on_screen(t, r), &above);
                        if prev
                            .as_ref()
                            .is_some_and(|(old, p)| *old == t && p.tiles == plan.tiles)
                        {
                            return Some(!ws.is_empty());
                        }
                        ws.clear();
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
                    shortcut(t, Hud::folded(f.mode), &mut chord, true);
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
                    ws.clear();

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
                        tiles: vec![Tile {
                            font: None,
                            accent: false,
                            rect,
                            lines,
                        }],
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
                    ws.clear();
                }
                mail.lock().unwrap().docked = shown == Some(true);
                continue;
            }
            let next = target(f.mode).and_then(|t| {
                if game.as_ref().is_some_and(|g| !g.belongs_to(t, f.context)) {
                    game = None;
                }
                if game.is_some()
                    && (!live(stamp.elapsed(), false) || size.is_some_and(|s| s != (t.w, t.h)))
                {
                    return Some(());
                }
                if size.is_some_and(|s| s != (t.w, t.h)) {
                    return None;
                }
                if t.w <= 24 || t.h <= 0 {
                    return None;
                }
                if f.game_hud.is_none() {
                    return game.as_ref().filter(|g| g.dragging()).map(|_| ());
                }
                if let Some(g) = &game {
                    for (context, event) in g.drain() {
                        {
                            let m = mail.lock().unwrap();
                            if context != f.context || m.epoch != epoch {
                                continue;
                            }
                            // A post during message dispatch may have replaced this slot.
                            if let Event::OpenSlot(slot) | Event::RemoveSlot(slot) = event
                                && !m
                                    .latest
                                    .as_ref()
                                    .and_then(|(_, latest)| latest.game_hud.as_ref())
                                    .is_some_and(|v| g.same_slot(v, slot))
                            {
                                continue;
                            }
                        }
                        match event {
                            Event::Hide => {
                                let state = &HIDDEN[Mode::Game as usize];
                                let old = state.load(Ordering::Acquire);
                                if old & 1 == 0
                                    && state
                                        .compare_exchange(
                                            old,
                                            old.wrapping_add(1),
                                            Ordering::AcqRel,
                                            Ordering::Acquire,
                                        )
                                        .is_ok()
                                {
                                    closed_epoch = Some(old.wrapping_add(1))
                                }
                            }
                            Event::Collapsed(c) => {
                                FOLD[Mode::Game as usize].store(c, Ordering::Relaxed)
                            }
                            _ => {}
                        }
                        send(event);
                    }
                }
                // A newer frame supersedes painting, not input from the same session.
                if mail.lock().unwrap().revision != revision {
                    return Some(());
                }
                shortcut(
                    t,
                    Hud::folded(f.mode),
                    &mut chord,
                    !game.as_ref().is_some_and(game::Game::dragging),
                );
                if Hud::hidden(f.mode) {
                    game = None;
                    return Some(());
                }
                let fold = Hud::folded(f.mode);
                if game.is_none() {
                    game = Some(game::Game::new(t, &f, fold)?)
                }
                let current = target(f.mode)?;
                if !game.as_ref()?.belongs_to(current, f.context) {
                    return None;
                }
                if current != t || !live(stamp.elapsed(), mail.lock().unwrap().revision != revision)
                {
                    return Some(());
                }
                game.as_mut()?.update(t, &f, fold)
            });
            if next.is_none() {
                game = None;
                chord = Chord::default();
                rejected = Some(stamp);
            }
        }
        ws.clear();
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
        font: None,
        accent: false,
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
                    assert!(
                        dib.chunks_exact(4).any(|pixel| pixel[..3] != [0; 3]),
                        "empty DIB for layer {}",
                        id.1
                    );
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
            if tile.accent {
                let edge = CreateSolidBrush(0x91dc63);
                success &= !edge.is_null() && FrameRect(dc, &bounds, edge) != 0;
                if !edge.is_null() {
                    DeleteObject(edge);
                }
            }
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
                let card_px = tile.font.map(|sz| if i == 0 { sz } else { sz * 78 / 100 });
                let mut accent = if let Some(px) = card_px {
                    make_font(px, if i == 0 { 700 } else { 500 })
                } else if i == 0 && border.is_some() {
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
                    let mut px = if let Some(px) = card_px {
                        px
                    } else if badge && i == 1 {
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
                            } else if i == 0 && (!badge || card_px.is_some()) {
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
                    if let Some(color) = border {
                        card_color(i, &line.text, color)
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
            if !interactive || !composed || DwmFlush() != 0 {
                eprintln!(
                    "screen unavailable: interactive={interactive}, DWM={composed}, hwnd={hwnd:p}"
                );
                return;
            }
            let point = POINT {
                x: expected.x + expected.w / 2,
                y: expected.y,
            };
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
                eprintln!("layer {} off-screen or covered, checked DIB only", self.1);
                return;
            }
            let desktop = GetDC(null_mut());
            if desktop.is_null() {
                eprintln!("no input desktop or screen DC, checked DIB only");
                return;
            }
            let depth = GetDeviceCaps(desktop, BITSPIXEL as i32);
            if depth < 24 {
                ReleaseDC(null_mut(), desktop);
                eprintln!("screen depth={depth}, hwnd={hwnd:p}, checked DIB only");
                return;
            }
            let dc = CreateCompatibleDC(desktop);
            let probe_height = expected.h.min(16);
            let bmp = CreateCompatibleBitmap(desktop, 1, probe_height);
            let old = SelectObject(dc, bmp);
            // Top edge, away from text and rounded corners. CAPTUREBLT
            // includes the compositor's layered windows.
            let ok = BitBlt(
                dc,
                0,
                0,
                1,
                probe_height,
                desktop,
                point.x,
                point.y,
                SRCCOPY | CAPTUREBLT,
            );
            let sample = GetPixel(dc, 0, 0);
            let uniform = (1..probe_height).all(|y| GetPixel(dc, 0, y) == sample);
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
            ReleaseDC(null_mut(), desktop);
            let gray = sample & 255 == (sample >> 8) & 255 && sample & 255 == (sample >> 16) & 255;
            if gray && uniform && sample != u32::MAX && ok != 0 {
                eprintln!(
                    "layer {} gray screen {sample:x}, depth={depth}, hwnd={hwnd:p}, checked DIB only",
                    self.1
                );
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
    fn queued_game_actions_survive_offer_refresh() {
        let (tx, rx) = mpsc::channel();
        let worker = Worker {
            mail: Default::default(),
            events: Mutex::new(rx),
            join: None,
        };
        let mut f = Frame {
            mode: Mode::Game,
            context: 42,
            game_hud: Some(Default::default()),
            ..Default::default()
        };
        worker.post(Some(f.clone()), None);
        let epoch = worker.mail.lock().unwrap().epoch;
        let actions = [
            Event::OpenAddSlot,
            Event::OpenSlot(7),
            Event::SearchTier(2),
            Event::SearchPick(42),
            Event::RemoveSlot(7),
            Event::SearchBack,
            Event::ToggleExpand,
            Event::SelectHudTab(HudTabKind::Synergy),
        ];
        for event in actions {
            tx.send((epoch, event)).unwrap();
        }
        f.choice_ids = vec![1, 2, 3];
        f.tabs.push(Tab::default());
        worker.post(Some(f.clone()), None);
        for event in actions {
            assert_eq!(worker.poll(), Some(event));
        }
        tx.send((epoch, Event::Hide)).unwrap();
        f.context += 1;
        worker.post(Some(f), None);
        assert_eq!(worker.poll(), None);
    }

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
            fn GetFocus() -> HWND;
            fn GetCapture() -> HWND;
            fn GetActiveWindow() -> HWND;
        }
        let frame = Arc::new(Frame {
            mode: Mode::Game,
            game_hud: Some(GameHudView {
                hero_name: "封魔剑魂".into(),
                expanded: true,
                held: vec![HudAugmentSlot {
                    slot: 7,
                    name: "测试".into(),
                    ..Default::default()
                }],
                popular: vec![HudItemChip::default(); 90],
                ..Default::default()
            }),
            ..Default::default()
        });
        unsafe {
            let prior = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            assert!(!prior.is_null());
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

            let foreground = GetForegroundWindow();
            let saved = Hud::game_style();
            for (dpi, transparency) in [(96, 0), (120, 50), (144, 100), (192, 0)] {
                Hud::set_game_style(GameStyle {
                    x: 0,
                    y: 0,
                    transparency,
                });
                let t = Target {
                    win: back.0,
                    pid: 0,
                    x: 40,
                    y: 40,
                    w: 1920,
                    h: 1080,
                    dpi,
                };
                let mut g = game::Game::new(t, &frame, false).unwrap();
                let h = g.hwnd.0;
                let mut name = [0; 32];
                let n = GetClassNameW(h, name.as_mut_ptr(), 32);
                assert_eq!(
                    String::from_utf16_lossy(&name[..n as usize]),
                    "HexScopeGameHud"
                );
                assert!(own_layer(h));
                assert_eq!(GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT, 0);
                g.update(t, &frame, false).unwrap();
                let mut r = RECT::default();
                assert_ne!(GetWindowRect(h, &mut r), 0);
                assert_eq!((r.left, r.top), (40, 40));
                LayerId(1, 0, 1).check_pixel(
                    h,
                    Rect {
                        x: 40,
                        y: 40,
                        w: r.right - 40,
                        h: r.bottom - 40,
                    },
                    0x715740,
                    8,
                );
                // The real desktop cursor can be over either kind of control.
                let activation = SendMessageW(h, WM_MOUSEACTIVATE, 0, 0);
                assert!([MA_ACTIVATE as isize, MA_NOACTIVATE as isize].contains(&activation));
                assert_eq!(SendMessageW(h, WM_NCHITTEST, 0, 0), HTCLIENT as isize);
                let point = |x: i32, y: i32| ((y << 16) | x) as isize;
                SendMessageW(h, WM_LBUTTONDOWN, 1, point(6, 6));
                assert_eq!(GetActiveWindow(), h);
                assert_eq!(GetFocus(), h);
                assert_eq!(GetCapture(), h);
                for (step, ids) in [(1, vec![1, 2, 3]), (2, vec![])] {
                    let mut refreshed = (*frame).clone();
                    refreshed.choice_ids = ids;
                    SendMessageW(h, WM_MOUSEMOVE, 1, point(86, 66));
                    assert_ne!(GetWindowRect(h, &mut r), 0);
                    assert_eq!((r.left, r.top), (40 + 80 * step, 40 + 60 * step));
                    g.update(t, &Arc::new(refreshed), false).unwrap();
                    assert!(g.dragging());
                    assert_eq!(GetCapture(), h);
                    assert_ne!(GetWindowRect(h, &mut r), 0);
                    assert_eq!((r.left, r.top), (40 + 80 * step, 40 + 60 * step));
                }
                SendMessageW(h, WM_LBUTTONUP, 0, point(66, 66));
                assert_eq!(g.drain(), [(frame.context, Event::Moved)]);
                g.update(t, &frame, false).unwrap();
                assert!(GetCapture().is_null());
                assert_ne!(GetWindowRect(h, &mut r), 0);
                assert_eq!((r.left, r.top), (260, 220));
                for (x, y, e) in [
                    (290, 16, Event::ToggleExpand),
                    (300, 125, Event::SelectHudTab(HudTabKind::Synergy)),
                    (40, 60, Event::OpenSlot(7)),
                    (100, 60, Event::OpenAddSlot),
                    (344, 16, Event::Collapsed(true)),
                    (380, 16, Event::Hide),
                ] {
                    let pos = point(g.px(x), g.px(y));
                    SendMessageW(h, WM_LBUTTONDOWN, 1, pos);
                    SendMessageW(h, WM_LBUTTONUP, 0, pos);
                    assert_eq!(g.drain(), [(frame.context, e)]);
                    if e == Event::OpenAddSlot {
                        SendMessageW(h, WM_CHAR, '海' as usize, 0);
                        SendMessageW(h, WM_CHAR, 'Q' as usize, 0);
                        SendMessageW(h, WM_KEYDOWN, 8, 0);
                        SendMessageW(h, WM_KEYDOWN, 27, 0);
                        assert_eq!(
                            g.drain(),
                            [
                                Event::SearchChar('海'),
                                Event::SearchChar('Q'),
                                Event::SearchKey(8),
                                Event::SearchKey(27)
                            ]
                            .map(|e| (frame.context, e))
                        );
                    }
                }
                assert_eq!(
                    SendMessageW(
                        h,
                        WM_MOUSEWHEEL,
                        (-120i16 as u16 as usize) << 16,
                        point(260 + g.px(60), 220 + g.px(176))
                    ),
                    0
                );
                assert!(g.section_scroll(3) > 0);
                SendMessageW(h, WM_LBUTTONDOWN, 1, point(g.px(200), g.px(16)));
                SendMessageW(
                    h,
                    WM_MOUSEWHEEL,
                    (-480i16 as u16 as usize) << 16,
                    point(260 + g.px(200), 220 + g.px(50)),
                );
                SendMessageW(h, WM_LBUTTONDOWN, 1, point(g.px(200), g.px(140)));
                assert_eq!(g.drain(), [(frame.context, Event::SetRound(Some(8)))]);
                SendMessageW(h, WM_LBUTTONDOWN, 1, point(g.px(200), g.px(16)));
                SendMessageW(h, WM_LBUTTONDOWN, 1, point(g.px(40), g.px(60)));
                assert_eq!(g.drain(), [(frame.context, Event::OpenSlot(7))]);
                assert!(GetCapture().is_null());
                assert_eq!(GetFocus(), h);
                let mut search = (*frame).clone();
                search.game_hud.as_mut().unwrap().search = Some(HudSearchPanel {
                    slot: 7,
                    editing_existing: true,
                    candidates: vec![HudSearchCandidate {
                        id: 42,
                        ..Default::default()
                    }],
                    ..Default::default()
                });
                g.update(t, &Arc::new(search), false).unwrap();
                for (x, y, event) in [
                    (180, 155, Event::SearchTier(2)),
                    (40, 190, Event::SearchPick(42)),
                    (300, 120, Event::RemoveSlot(7)),
                    (350, 120, Event::SearchBack),
                ] {
                    SendMessageW(h, WM_LBUTTONDOWN, 1, point(g.px(x), g.px(y)));
                    assert_eq!(g.drain(), [(frame.context, event)]);
                    assert_eq!(GetFocus(), h);
                    assert_eq!(GetWindowLongW(h, GWL_EXSTYLE) & WS_EX_NOACTIVATE as i32, 0);
                }
                g.update(t, &frame, false).unwrap();
                assert_ne!(GetWindowLongW(h, GWL_EXSTYLE) & WS_EX_NOACTIVATE as i32, 0);
                SendMessageW(h, WM_LBUTTONDOWN, 1, point(6, 6));
                ReleaseCapture();
                assert!(!g.dragging());
                assert_eq!(g.drain(), [(frame.context, Event::Moved)]);
                g.update(t, &frame, false).unwrap();
                let mut other = (*frame).clone();
                other.game_hud.as_mut().unwrap().active_tab = HudTabKind::Synergy;
                g.update(t, &Arc::new(other), false).unwrap();
                assert_eq!(g.scroll(), 0);
                for msg in [WM_KILLFOCUS, WM_ACTIVATE] {
                    SendMessageW(h, WM_LBUTTONDOWN, 1, point(6, 6));
                    assert!(g.dragging());
                    SendMessageW(h, msg, 0, 0);
                    assert!(!g.dragging());
                    assert!(GetCapture().is_null());
                    assert_eq!(g.drain(), [(frame.context, Event::Moved)]);
                    assert_ne!(GetWindowLongW(h, GWL_EXSTYLE) & WS_EX_NOACTIVATE as i32, 0);
                }
                // Synthetic loss messages leave the actual thread focus unchanged.
                SendMessageW(h, WM_LBUTTONDOWN, 1, point(6, 6));
                ReleaseCapture();
                assert_ne!(GetActiveWindow(), h);
                assert_ne!(GetFocus(), h);
                assert!(GetCapture().is_null());
                let now = GetForegroundWindow();
                assert_ne!(now, h, "HUD took foreground");
                if now != foreground {
                    eprintln!(
                        "foreground {foreground:p} -> {now:p}, HUD={h:p}, active={:p}, focus={:p}, capture={:p}",
                        GetActiveWindow(),
                        GetFocus(),
                        GetCapture()
                    );
                }
            }
            Hud::set_game_style(saved);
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
                    assert_eq!(bgra[3], 191);
                    assert!(bgra.chunks_exact(4).any(|v| v[3] > 191));
                    assert!(
                        bgra.chunks_exact(4)
                            .all(|v| v[..3].iter().all(|c| *c <= v[3]))
                    );
                    assert!(!render(dc, bmp, tile, &p, head, None, || false));
                    assert_ne!(DeleteObject(bmp), 0);
                    assert_ne!(DeleteDC(dc), 0);
                }
                let handles: Vec<_> = windows.iter().map(|w| w.0).collect();

                assert!(!live(std::time::Duration::ZERO, true));
                windows.clear();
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
