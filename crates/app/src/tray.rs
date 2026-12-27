use super::{Storage, Ui};
#[cfg(windows)]
mod native;
#[cfg(all(windows, test, feature = "draft-ci"))]
pub(crate) use native::probe_menu;
#[cfg(windows)]
pub(super) use native::{allow_draft, install};

#[cfg(windows)]
pub(super) fn quit(app: &mut cpui::AppControl<'_>) {
    native::remove();
    app.quit();
}

const KEY: &str = "main_close_policy";
const DIALOG: &str = "main-close";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Policy {
    Tray,
    Exit,
    Ask,
}

const OPTIONS: [(Policy, &str, &str); 3] = [
    (Policy::Tray, "tray", "最小化到托盘"),
    (Policy::Exit, "exit", "退出应用"),
    (Policy::Ask, "ask", "每次询问"),
];

pub(super) struct State {
    #[cfg(windows)]
    pub(super) open_draft: bool,
    policy: Policy,
    error: &'static str,
    prompt: bool,
    failed: bool,
}

impl State {
    pub(super) fn load(db: &Storage) -> Self {
        let mut state = Self {
            #[cfg(windows)]
            open_draft: false,
            policy: Policy::Ask,
            error: "",
            prompt: false,
            failed: false,
        };
        match db.setting(KEY) {
            Ok(None) => (),
            result => match result
                .ok()
                .flatten()
                .and_then(|value| OPTIONS.iter().find(|x| x.1 == value))
            {
                Some(option) => state.policy = option.0,
                None => state.error = "关闭策略读取失败，已回退到每次询问",
            },
        }
        state
    }

    pub(super) fn settings(&mut self, ui: &mut Ui, db: &Storage) {
        ui.heading("点击主窗口右上角 × 时");
        let mut choice = self.policy;
        ui.segmented(&mut choice)
            .small()
            .aria_label("点击主窗口右上角 × 时")
            .children(|group| {
                for (mode, _, label) in OPTIONS {
                    group.item(mode, label);
                }
            });
        if choice != self.policy {
            let value = OPTIONS.iter().find(|x| x.0 == choice).unwrap().1;
            if db.save_setting(KEY, value).is_ok() {
                self.policy = choice;
                self.error = "";
            } else {
                self.error = "关闭策略保存失败，原设置未更改";
            }
        }
        if !self.error.is_empty() {
            ui.text(self.error);
        }
    }

    fn decision(&self, saved: bool) -> Policy {
        if !saved && self.policy == Policy::Exit {
            Policy::Ask
        } else {
            self.policy
        }
    }

    #[cfg(windows)]
    pub(super) fn close(&mut self, saved: bool) -> bool {
        self.handle_close(saved, native::ending(), native::hide, native::restore)
    }

    fn handle_close(
        &mut self,
        saved: bool,
        ending: bool,
        hide: impl FnOnce() -> bool,
        restore: impl FnOnce(),
    ) -> bool {
        if ending {
            return true;
        }
        match self.decision(saved) {
            Policy::Exit => return true,
            Policy::Tray if hide() => return false,
            mode => {
                self.failed = mode == Policy::Tray;
                self.prompt = true;
                restore();
            }
        }
        false
    }

    #[cfg(windows)]
    pub(super) fn update(&mut self, app: &mut cpui::AppControl<'_>) -> bool {
        use native::Action;
        match native::take(app.waker()) {
            Some(Action::Exit) => {
                quit(app);
                return true;
            }
            Some(Action::Draft) => self.open_draft = true,
            Some(Action::Show) => {
                // Show resumes cpui rendering without winit's forced keyboard focus.
                app.show_window(cpui::Window::MAIN);
                native::foreground_if_visible();
            }
            Some(Action::Hide) => app.hide_window(cpui::Window::MAIN),
            None => (),
        }
        false
    }

    pub(super) fn dialog(&mut self, ui: &mut Ui, saved: bool) {
        if std::mem::take(&mut self.prompt) {
            ui.open_dialog(DIALOG);
        }
        ui.dialog(DIALOG).title("关闭 HexScope").children(|ui| {
            if !saved {
                ui.text("有设置尚未保存，退出后将丢失更改。");
            }
            if self.failed {
                ui.text("托盘不可用，请重试或退出应用。");
            } else {
                ui.text("最小化到托盘后，连接和自动化将继续运行。");
            }
            ui.row().gap(8).children(|ui| {
                if ui.button("最小化到托盘").clicked() {
                    #[cfg(windows)]
                    let ok = native::hide();
                    #[cfg(not(windows))]
                    let ok = false;
                    self.failed = !ok;
                    if ok {
                        ui.close_dialog(DIALOG);
                    }
                }
                if ui.button("退出应用").clicked() {
                    ui.close_window();
                }
                if ui.button("取消").clicked() {
                    ui.close_dialog(DIALOG);
                }
            });
        });
    }
}

#[test]
fn policy_restart() -> crate::Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "hexscope-close-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir(&dir)?;
    let path = dir.join("preferences.db");
    assert_eq!(
        State::load(&Storage::open(&path)?).decision(true),
        Policy::Ask
    );
    for (mode, value, _) in OPTIONS {
        Storage::open(&path)?.save_setting(KEY, value)?;
        let state = State::load(&Storage::open(&path)?);
        assert_eq!(state.decision(true), mode);
        assert_eq!(
            state.decision(false),
            if mode == Policy::Exit {
                Policy::Ask
            } else {
                mode
            }
        );
    }
    Storage::open(&path)?.save_setting(KEY, "invalid")?;
    assert_eq!(
        State::load(&Storage::open(&path)?).decision(true),
        Policy::Ask
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn close_routes() -> crate::Result<()> {
    let db = Storage::open(":memory:")?;
    for (policy, saved, ending, available, exit, prompt, failed) in [
        ("ask", true, false, true, false, true, false),
        ("exit", true, false, true, true, false, false),
        ("exit", false, false, true, false, true, false),
        ("tray", true, false, true, false, false, false),
        ("tray", true, false, false, false, true, true),
        ("tray", false, true, true, true, false, false),
    ] {
        db.save_setting(KEY, policy)?;
        let mut state = State::load(&db);
        let mut tried = false;
        let mut restored = false;
        let result = state.handle_close(
            saved,
            ending,
            || {
                tried = true;
                available
            },
            || restored = true,
        );
        assert_eq!(tried, policy == "tray" && !ending);
        assert_eq!(
            (result, state.prompt, state.failed, restored),
            (exit, prompt, failed, prompt)
        );
    }
    Ok(())
}

#[test]
fn prompt_offscreen() -> crate::Result<()> {
    use crate::{Dashboard, palette};
    for width in [720, 1080] {
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.page = 4;
        app.settings_nav.group = 2;
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(width as f32, 680., 1.)?;
        for label in ["取消", "最小化到托盘", "退出应用"] {
            app.tray.prompt = true;
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut app);
            }
            if label == "取消"
                && let Some(dir) = std::env::var_os("SETTINGS_QA")
            {
                std::thread::sleep(std::time::Duration::from_millis(300));
                ctx.frame(&mut buf, &mut app);
                std::fs::write(
                    std::path::PathBuf::from(dir).join(format!("{width}-close.rgb")),
                    buf.snapshot()
                        .pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                        .collect::<Vec<_>>(),
                )?;
            }
            let rect = ctx
                .accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.label().or(n.value()) == Some(label))
                .and_then(|(_, n)| n.bounds())
                .unwrap_or_else(|| panic!("missing {label}"));
            assert!(rect.x0 >= 0. && rect.x1 <= width as f64 && rect.y0 >= 0. && rect.y1 <= 680.);
            ctx.input.pointer = Some((
                ((rect.x0 + rect.x1) / 2.) as f32,
                ((rect.y0 + rect.y1) / 2.) as f32,
            ));
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = false;
            ctx.input.released = true;
            let out = ctx.frame(&mut buf, &mut app);
            assert!(!out.request_close);
            assert_eq!(out.close_window, label == "退出应用");
            assert_eq!(
                app.tray.failed,
                label == "最小化到托盘" || label == "退出应用"
            );
        }
    }
    Ok(())
}
