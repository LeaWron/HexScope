pub(crate) fn probe() -> crate::Result<()> {
    use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetActiveWindow() -> isize;
        fn GetFocus() -> isize;
        fn SetFocus(h: isize) -> isize;
        fn SetActiveWindow(h: isize) -> isize;
        fn CreateWindowExW(
            ex: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: isize,
            menu: isize,
            instance: isize,
            param: usize,
        ) -> isize;
        fn DestroyWindow(h: isize) -> i32;
        fn GetWindow(h: isize, cmd: u32) -> isize;
        fn PostMessageW(h: isize, m: u32, w: usize, l: isize) -> i32;
        fn GetWindowLongW(h: isize, index: i32) -> i32;
        fn GetParent(h: isize) -> isize;
        fn IsWindowVisible(h: isize) -> i32;
        fn IsWindow(h: isize) -> i32;
        fn GetWindowRect(h: isize, r: *mut [i32; 4]) -> i32;
        fn SetWindowPos(h: isize, z: isize, x: i32, y: i32, w: i32, b: i32, flags: u32) -> i32;
        fn SendMessageW(h: isize, m: u32, w: usize, l: isize) -> isize;
        fn LoadIconW(module: isize, name: *const u16) -> isize;
    }
    // A snapshot at update time would miss a loss followed by immediate restore.
    static LOST: AtomicBool = AtomicBool::new(false);
    type Observer = unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize;
    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(h: isize, proc: Observer, id: usize, data: usize) -> i32;
        fn DefSubclassProc(h: isize, msg: u32, w: usize, l: isize) -> isize;
    }
    unsafe extern "system" fn observe(
        h: isize,
        msg: u32,
        w: usize,
        l: isize,
        _: usize,
        _: usize,
    ) -> isize {
        // WM_KILLFOCUS or WM_ACTIVATE with WA_INACTIVE.
        if msg == 8 || (msg == 6 && w & 0xffff == 0) {
            LOST.store(true, Relaxed);
        }
        unsafe { DefSubclassProc(h, msg, w, l) }
    }
    // A real, editable selection field on this UI thread. Observe its own input
    // queue without requesting global foreground rights on the hosted desktop.
    fn selection() -> isize {
        let class: Vec<_> = "EDIT\0".encode_utf16().collect();
        let text: Vec<_> = "Synthetic selection\0".encode_utf16().collect();
        unsafe {
            let h = CreateWindowExW(
                0,
                class.as_ptr(),
                text.as_ptr(),
                0x10cf0000, // WS_VISIBLE | WS_OVERLAPPEDWINDOW
                10,
                10,
                280,
                100,
                0,
                0,
                0,
                0,
            );
            assert_ne!(h, 0);
            SetActiveWindow(h);
            SetFocus(h);
            LOST.store(false, Relaxed);
            assert_ne!(SetWindowSubclass(h, observe, 1, 0), 0);
            check_selection(h);
            h
        }
    }
    fn check_selection(h: isize) {
        assert_ne!(unsafe { IsWindowVisible(h) }, 0);
        assert_eq!(unsafe { GetActiveWindow() }, h);
        assert_eq!(unsafe { GetFocus() }, h);
        assert!(!LOST.load(Relaxed), "selection lost activation or focus");
    }
    fn rect(h: isize) -> [i32; 4] {
        let mut r = [0; 4];
        assert_ne!(unsafe { GetWindowRect(h, &mut r) }, 0);
        r
    }
    static STEP: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    static DONE: AtomicBool = AtomicBool::new(false);
    struct Probe {
        app: Dashboard,
        step: u8,
        ticking: bool,
        main: isize,
        helper: isize,
        original: isize,
        client: isize,
        refreshed: bool,
        moved: [i32; 4],
        shell: bool,
    }
    impl cpui::App for Probe {
        fn close_requested(&mut self, id: Window) -> bool {
            cpui::App::close_requested(&mut self.app, id)
        }
        fn ui(&mut self, ui: &mut Ui) {
            let RawWindowHandle::Win32(w) = ui.window_handle().unwrap().as_raw() else {
                panic!()
            };
            let h = w.hwnd.get();
            if ui.window() == Window::MAIN {
                if self.main == 0 {
                    crate::tray::install(ui);
                    unsafe {
                        let icon = LoadIconW(0, 32512usize as *const u16);
                        assert_ne!(icon, 0);
                        SendMessageW(h, 0x80, 0, icon);
                    }
                }
                self.main = h;
                ui.text("Synthetic");
            } else {
                assert_eq!(ui.window(), Window::named("draft"));
                self.helper = h;
                // Never discover an external client in the CI process.
                if self.app.draft.place.is_some() {
                    self.app.draft.place = Some(false);
                }
                self.app.draft_window(ui);
                if self.step == 26 {
                    check_selection(self.client);
                    self.refreshed |= self.app.draft.feed.read().is_some_and(|d| d.current == 3);
                }
            }
        }
        fn update(&mut self, c: &mut cpui::AppControl<'_>) {
            STEP.store(self.step, Relaxed);
            assert!(!self.app.tray.update(c));
            let id = Window::named("draft");
            let opened = c.windows().contains(&id);
            let h = self.helper;
            let visible = opened && h != 0 && unsafe { IsWindowVisible(h) != 0 };
            if matches!(self.step, 2 | 26 | 5 | 20 | 6..=8 | 21 | 22) {
                assert!(opened && h == self.original);
                assert_eq!(self.app.draft.feed.hwnd.load(Relaxed), h);
            }
            let a = &mut self.app.draft;
            if matches!(self.step, 4 | 26 | 10) {
                check_selection(self.client);
                assert!(!a.request);
            }
            let phase = if self.step >= 20 { 5 } else { self.step };
            *a.feed.data.lock().unwrap() = (3..=11).contains(&phase).then(|| {
                (
                    Instant::now(),
                    Draft {
                        team: vec![],
                        game: if phase < 10 { 1 } else { 2 },
                        current: if self.step == 26 { 3 } else { 2 },
                        bench: (1..=12).collect(),
                        cards: vec![],
                    },
                )
            });
            match self.step {
                0 if self.main != 0 => {
                    assert!(!opened);
                    a.request = true;
                    self.step = 1;
                }
                1 if visible => {
                    self.original = h;
                    assert_eq!(unsafe { GetWindowLongW(h, -16) } & 0x40000000, 0); // WS_CHILD
                    assert_ne!(self.main, h);
                    assert_eq!(unsafe { GetParent(h) }, 0);
                    assert_eq!(unsafe { GetWindow(h, 4) }, 0); // GW_OWNER
                    assert_eq!(a.feed.hwnd.load(Relaxed), h);
                    let before = rect(self.main);
                    let [x, y, ..] = rect(h);
                    assert_ne!(unsafe { SetWindowPos(h, 0, x + 13, y + 7, 0, 0, 0x15) }, 0);
                    self.moved = rect(h);
                    assert_eq!(&self.moved[..2], &[x + 13, y + 7]);
                    assert_eq!(before, rect(self.main));
                    a.request = true;
                    self.step = 2;
                }
                2 if visible => {
                    assert_eq!(c.windows().len(), 2);
                    assert_eq!(rect(h), self.moved);
                    assert_eq!(unsafe { GetActiveWindow() }, h);
                    assert_eq!(unsafe { GetFocus() }, h);
                    // Queue only to our helper, through winit and cpui's real key path.
                    unsafe {
                        assert_ne!(PostMessageW(h, 0x100, 27, 0x10001), 0);
                        assert_ne!(PostMessageW(h, 0x101, 27, 0xc0010001), 0);
                    }
                    self.step = 3;
                }
                3 if !opened && unsafe { IsWindow(h) == 0 } => {
                    self.helper = 0;
                    // SW_MINIMIZE can activate the next top-level window. Finish
                    // it before enabling auto-open in a separate update.
                    c.minimize_window(Window::MAIN);
                    self.step = 25;
                }
                25 if c.is_window_minimized(Window::MAIN) => {
                    assert!(!opened);
                    self.client = selection();
                    self.app.tips.auto = true;
                    self.step = 4;
                }
                4 if visible && c.is_window_minimized(Window::MAIN) => {
                    self.original = h;
                    assert_eq!(unsafe { GetWindowLongW(h, -16) } & 0x40000000, 0); // WS_CHILD
                    assert_eq!(unsafe { GetParent(h) }, 0);
                    assert_eq!(unsafe { GetWindow(h, 4) }, 0); // GW_OWNER
                    assert_ne!(unsafe { GetActiveWindow() }, h);
                    self.moved = rect(h);
                    self.step = 26;
                }
                26 if self.refreshed => {
                    assert!(visible && c.is_window_minimized(Window::MAIN));
                    assert_eq!(rect(h), self.moved);
                    // A permanently non-activating helper would defeat manual use.
                    assert_eq!(unsafe { GetWindowLongW(h, -20) } & 0x08000000, 0);
                    check_selection(self.client);
                    assert_ne!(unsafe { DestroyWindow(self.client) }, 0);
                    overlay_ocr::companion::summon_draft(self.main);
                    self.step = 5;
                }
                5 if !c.is_window_minimized(Window::MAIN) => {
                    assert!(visible);
                    let [x, y, ..] = rect(h);
                    // Cover the helper with our own top-level window.
                    assert_ne!(unsafe { SetWindowPos(self.main, 0, x, y, 0, 0, 1) }, 0);
                    assert!(!overlay_ocr::companion::draft_exposed(h));
                    *a.feed.shortcut.lock().unwrap() = Some(true);
                    self.step = 20;
                }
                20 if visible && overlay_ocr::companion::draft_exposed(h) => {
                    assert_eq!(c.windows().len(), 2);
                    if self.shell {
                        c.request_close(Window::MAIN)
                    } else {
                        c.hide_window(Window::MAIN)
                    }
                    self.step = 6;
                }
                6 if unsafe { IsWindowVisible(self.main) == 0 } => {
                    assert!(visible);
                    c.minimize_window(id);
                    self.step = 7;
                }
                7 if c.is_window_minimized(id) => {
                    crate::tray::probe_menu(self.shell, true);
                    self.step = 8;
                }
                8 if visible && !c.is_window_minimized(id) => {
                    assert_eq!(unsafe { IsWindowVisible(self.main) }, 0);
                    self.moved = rect(h);
                    *a.feed.shortcut.lock().unwrap() = Some(false);
                    self.step = 21;
                }
                21 if visible && rect(h)[3] - rect(h)[1] < self.moved[3] - self.moved[1] => {
                    *a.feed.shortcut.lock().unwrap() = Some(false);
                    self.step = 22;
                }
                22 if visible && rect(h)[3] - rect(h)[1] == self.moved[3] - self.moved[1] => {
                    assert!(overlay_ocr::companion::draft_exposed(h));
                    *a.feed.shortcut.lock().unwrap() = Some(true);
                    self.step = 9;
                }
                9 if !opened && unsafe { IsWindow(h) == 0 } => {
                    self.helper = 0;
                    crate::tray::probe_menu(self.shell, true);
                    self.step = 23;
                }
                23 if visible => {
                    assert_eq!(unsafe { IsWindowVisible(self.main) }, 0);
                    assert_eq!(c.windows().len(), 2);
                    c.request_close(id);
                    self.step = 24;
                }
                24 if !opened && unsafe { IsWindow(h) == 0 } => {
                    self.helper = 0;
                    assert_eq!(unsafe { IsWindowVisible(self.main) }, 0);
                    self.client = selection();
                    self.step = 10;
                }
                10 if visible => {
                    assert_eq!(unsafe { IsWindowVisible(self.main) }, 0);
                    // A permanently non-activating helper would defeat manual use.
                    assert_eq!(unsafe { GetWindowLongW(h, -20) } & 0x08000000, 0);
                    check_selection(self.client);
                    assert_ne!(unsafe { DestroyWindow(self.client) }, 0);
                    a.request = true; // stale command concurrent with match start
                    self.step = 11;
                }
                11 if !opened && unsafe { IsWindow(h) == 0 } => {
                    assert_eq!(a.feed.hwnd.load(Relaxed), 0);
                    self.helper = 0;
                    crate::tray::probe_menu(self.shell, false);
                    if self.shell {
                        unsafe {
                            SendMessageW(self.main, 0x8483, 0x485343, 0x202);
                        }
                    } else {
                        c.show_window(Window::MAIN)
                    }
                    self.step = 12;
                }
                12 if unsafe { IsWindowVisible(self.main) != 0 } => {
                    assert!(!opened && !a.visible && !a.request);
                    assert!(a.feed.read().is_none());
                    a.request = true;
                    self.step = 13;
                }
                13 if visible => {
                    self.app.stop_draft();
                    self.step = 14;
                }
                14 if !opened && unsafe { IsWindow(h) == 0 } => {
                    c.close_window(Window::MAIN);
                    self.step = 15;
                }
                15 if c.windows().is_empty() && unsafe { IsWindow(self.main) == 0 } => {
                    DONE.store(true, Relaxed);
                    c.quit();
                    return;
                }
                _ => {}
            }
            // Keep the match active through the transition carrying game 2.
            // Step 12 clears the feed before the next manual request.
            if self.step == 11 || (self.step == 12 && phase == 11) {
                self.app.manage_draft_phase(c, true);
            } else {
                self.app.manage_draft(c);
            }
            if !self.ticking {
                self.ticking = true;
                let wake = c.waker();
                std::thread::spawn(move || {
                    while !DONE.load(Relaxed) {
                        std::thread::sleep(Duration::from_millis(40));
                        wake.wake();
                    }
                });
            }
        }
    }
    let db = crate::Storage::open(":memory:")?;
    db.save_setting("main_close_policy", "tray")?;
    let mut app = Dashboard::load(db, String::new())?;
    assert!(app.tips.auto);
    app.tips.auto = false; // The manual-open path is exercised before switching back to auto.
    app.draft.polling = true;
    let shell = std::env::args().any(|x| x == "--shell");
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(30));
        if !DONE.load(Relaxed) {
            eprintln!("draft_hwnd timeout at step {}", STEP.load(Relaxed));
            std::process::exit(2)
        }
    });
    cpui::run(
        Options::new("Synthetic main"),
        Probe {
            app,
            step: 0,
            ticking: false,
            main: 0,
            helper: 0,
            original: 0,
            client: 0,
            refreshed: false,
            moved: [0; 4],
            shell,
        },
    )?;
    assert!(DONE.load(Relaxed));
    println!("PASS draft_hwnd shell={shell}");
    Ok(())
}
