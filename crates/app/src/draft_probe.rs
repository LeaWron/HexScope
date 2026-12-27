pub(crate) fn probe() -> crate::Result<()> {
    use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetActiveWindow() -> isize;
        fn GetWindow(h: isize, cmd: u32) -> isize;
        fn PostMessageW(h: isize, m: u32, w: usize, l: isize) -> i32;
        fn GetParent(h: isize) -> isize;
        fn IsWindowVisible(h: isize) -> i32;
        fn IsWindow(h: isize) -> i32;
        fn GetWindowRect(h: isize, r: *mut [i32; 4]) -> i32;
        fn SetWindowPos(h: isize, z: isize, x: i32, y: i32, w: i32, b: i32, flags: u32) -> i32;
        fn SendMessageW(h: isize, m: u32, w: usize, l: isize) -> isize;
        fn LoadIconW(module: isize, name: *const u16) -> isize;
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
            }
        }
        fn update(&mut self, c: &mut cpui::AppControl<'_>) {
            STEP.store(self.step, Relaxed);
            assert!(!self.app.tray.update(c));
            let id = Window::named("draft");
            let opened = c.windows().contains(&id);
            let h = self.helper;
            let visible = opened && h != 0 && unsafe { IsWindowVisible(h) != 0 };
            let a = &mut self.app.draft;
            let phase = if self.step >= 20 { 5 } else { self.step };
            *a.feed.data.lock().unwrap() = (3..=11).contains(&phase).then(|| {
                (
                    Instant::now(),
                    Draft {
                        game: if phase < 10 { 1 } else { 2 },
                        current: 2,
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
                    // Queue only to our helper, through winit and cpui's real key path.
                    unsafe {
                        assert_ne!(PostMessageW(h, 0x100, 27, 0x10001), 0);
                        assert_ne!(PostMessageW(h, 0x101, 27, 0xc0010001), 0);
                    }
                    self.step = 3;
                }
                3 if !opened && unsafe { IsWindow(h) == 0 } => {
                    self.helper = 0;
                    self.app.tips.auto = true;
                    c.minimize_window(Window::MAIN);
                    self.step = 4;
                }
                4 if visible && c.is_window_minimized(Window::MAIN) => {
                    assert_eq!(unsafe { GetParent(h) }, 0);
                    assert_eq!(unsafe { GetWindow(h, 4) }, 0); // GW_OWNER
                    assert_ne!(unsafe { GetActiveWindow() }, h);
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
                    self.step = 10;
                }
                10 if visible => {
                    a.request = true; // stale command concurrent with match start
                    self.step = 11;
                }
                11 if !opened && unsafe { IsWindow(h) == 0 } => {
                    assert_eq!(a.feed.hwnd.load(Relaxed), 0);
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
            if self.step == 11 {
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
    assert!(!app.tips.auto);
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
            moved: [0; 4],
            shell,
        },
    )?;
    assert!(DONE.load(Relaxed));
    println!("PASS draft_hwnd shell={shell}");
    Ok(())
}
