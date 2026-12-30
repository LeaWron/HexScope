use super::*;

pub(super) fn palette(dark: bool) -> Theme {
    let mut t = if dark { Theme::dark() } else { Theme::light() };
    let color = |a, b| Color::hex(if dark { a } else { b });
    t.background = color(0x0e141c, 0xf5f7fa);
    t.surface = color(0x16212d, 0xffffff);
    t.foreground = color(0xeaf1f7, 0x182636);
    t.muted_foreground = color(0xa7b8ca, 0x516479);
    t.muted = color(0x202f40, 0xe9eff5);
    t.secondary = t.muted;
    t.secondary_foreground = t.foreground;
    t.border = color(0x2a3949, 0xd6e0e9);
    t.border_strong = color(0x637e97, 0x73879b);
    t.font_size = 14.;
    t.font_size_sm = 13.;
    t.radius_sm = 6.;
    t.ring = t.foreground.alpha(if dark { 0.62 } else { 0.55 });
    t.font_size_heading = 17.;
    t.font_size_title = 22.;
    t.radius = 7.;
    t.radius_lg = 8.;
    t.control_height = 34.;
    t.with_accent(color(0x52dcc7, 0x08796f))
}

pub(super) fn section(ui: &mut Ui, icon: I, title: &str, body: impl FnOnce(&mut Ui)) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .bg(t.surface)
        .rounded(8)
        .p(16)
        .gap(12)
        .children(|ui| {
            ui.row().items_center().gap(8).children(|ui| {
                ui.icon(icon).size(18).text_color(t.accent);
                ui.heading(title);
            });
            body(ui);
        });
}

impl Dashboard {
    pub(super) fn navigation(&mut self, ui: &mut Ui, width: f32) {
        let t = ui.theme();
        let previous = self.page;
        let mut group = None;
        let mut nav = t;
        nav.row_height = 36.;
        nav.radius_sm = 8.;
        nav.muted = t
            .surface
            .mix(t.accent, if t.is_dark() { 0.14 } else { 0.10 });
        nav.muted_foreground = t.foreground;
        let item = |ui: &mut Ui, page: &mut usize, id, icon, label: &str| {
            let mut theme = nav;
            if *page == id {
                theme.foreground = if t.is_dark() {
                    t.accent
                } else {
                    t.accent_hover
                };
            }
            ui.with_theme(theme, |ui| {
                ui.sidebar_item(page, id, label).icon(icon);
            });
        };
        ui.column()
            .w(width)
            .h_fill()
            .px(10)
            .pb(12)
            .gap(5)
            .bg(if t.is_dark() { t.surface } else { t.background })
            .children(|ui| {
                ui.row().w_fill().h(44).pl(8).gap(8).items_center().drag_window().children(|ui| {
                    title_icon(ui);
                    ui.text(local_profile::TITLE).font_bold().text_size(16);
                });
                for (id, icon, label) in [
                    (2, I::Archive, "战绩"),
                    (1, I::Users, "对局"),
                    (5, I::Clock, "复盘"),
                    (3, I::Clock, "大法师计算器"),
                    (0, I::Award, "英雄数据"),
                ] {
                    item(ui, &mut self.page, id, icon, label);
                }
                ui.spacer();
                item(ui, &mut self.page, 4, I::Settings, "设置");
                ui.separator();
                let state = format!("● {}", self.client_hint().0);
                if let Some(card) = &mut self.connected {
                    ui.column().w_fill().px(6).gap(6).children(|ui| {
                        card.show(ui, &self.db);
                        ui.text(state).text_size(13).text_color(t.accent);
                    });
                } else {
                    ui.sidebar_item(&mut group, Some(1), state);
                }
            });
        if group.is_some() {
            self.page = 4;
        }
        self.on_page_change(previous);
        if let Some(group) = group {
            self.settings_nav = Default::default();
            self.settings_nav.group = group;
        }
    }
}

#[test]
fn shell_frames() -> Result<()> {
    for (w, h, scale) in [(920, 640, 1.), (1080, 640, 1.), (1280, 720, 1.5), (1500, 920, 1.)] {
        for (dark, connected) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
            if connected {
                app.sidebar_verified = true;
                app.connected = Some(sidebar::Card::new(&app.db, "HN1".into(), "超长召唤师昵称测试一二三四五六七八九#12345".into(), "test"));
            }
            app.mode = if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            let mut ctx = cpui::Context::new(palette(dark));
            ctx.set_themes(palette(false), palette(true));
            ctx.set_appearance(app.mode);
            let mut buf = cpui::Offscreen::new(w as f32, h as f32, scale)?;
            let mut now = std::time::Instant::now();
            for (page, title, label) in [
                (2, "战绩", "暂无本地战绩"),
                (4, "设置", "工具箱"),
                (1, "对局", if connected { "等待对局开始" } else { "客户端未连接" }),
                (5, "复盘", "最近比赛"),
                (3, "大法师计算器", "恢复表值"),
                (0, "英雄数据", "英雄榜单"),
            ] {
                if page != 2 {
                    let r = ctx
                        .accessibility()
                        .nodes
                        .iter()
                        .find(|(_, n)| n.label().or(n.value()) == Some(title))
                        .and_then(|(_, n)| n.bounds())
                        .expect(title);
                    ctx.input.pointer =
                        Some(((r.x0 + r.x1) as f32 / 2., (r.y0 + r.y1) as f32 / 2.));
                    ctx.frame(&mut buf, &mut app);
                    ctx.input.down = true;
                    ctx.input.pressed = true;
                    ctx.frame(&mut buf, &mut app);
                    ctx.input.down = false;
                    ctx.input.released = true;
                }
                for _ in 0..4 {
                    now += std::time::Duration::from_millis(100);
                    ctx.input.time = Some(now);
                    ctx.frame(&mut buf, &mut app);
                    ctx.input.pointer = None;
                }
                assert_eq!(app.page, page);
                let tree = ctx.accessibility();
                let node = |name: &str| {
                    tree.nodes
                        .iter()
                        .find(|(_, n)| n.label().or(n.value()) == Some(name))
                        .map(|(_, n)| n)
                        .expect(name)
                };
                let close = tree.nodes.iter().filter(|(_, n)| n.label() == Some("×"))
                    .filter_map(|(_, n)| n.bounds()).find(|r| r.y1 <= 44. && r.x0 > w as f64 - 45.)
                    .expect("window close");
                assert!(close.x1 <= w as f64, "{page} {close:?}");
                let mut edge = 0.;
                for symbol in ["—", "□", "×"] {
                    let r = tree.nodes.iter().filter(|(_, n)| n.label() == Some(symbol))
                        .filter_map(|(_, n)| n.bounds())
                        .find(|r| r.y1 <= 44. && r.x0 > w as f64 - 140.).expect(symbol);
                    assert!(r.x0 >= edge && r.x1 > r.x0 && r.x1 <= w as f64 && r.y0 >= 0. && r.y1 > r.y0, "{page} {symbol} {r:?}");
                    edge = r.x1;
                }
                let first = node("战绩").bounds().unwrap();
                let mut bottom = node("HexScope").bounds().unwrap().y1;
                for name in ["战绩", "对局", "复盘", "大法师计算器", "英雄数据", "设置"] {
                    let entry = node(name);
                    let r = entry.bounds().unwrap();
                    assert_eq!(entry.aria_current().is_some(), name == title, "{name}");
                    assert!(
                        r.x0 == first.x0
                            && r.x1 == first.x1
                            && r.x0 >= 0.
                            && r.y0 >= bottom
                            && r.y1 <= h as f64,
                        "{name} {r:?}"
                    );
                    bottom = r.y1;
                }
                let r = node(label).bounds().unwrap();
                assert!(
                    r.x0 >= first.x1 && r.x1 <= w as f64 && r.y0 >= 0. && r.y1 <= h as f64,
                    "{label} {r:?}"
                );
                // The calculator table scrolls horizontally at minimum width.
                if page == 3 && w >= 1080 {
                    assert!(node("+34").bounds().unwrap().x1 <= w as f64);
                }
                if let Some(dir) = std::env::var_os("SHELL_QA") {
                    let mut data = format!("P6\n{} {}\n255\n", w as f32 * scale, h as f32 * scale)
                        .into_bytes();
                    data.extend(
                        buf.snapshot()
                            .pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                    );
                    std::fs::write(
                        std::path::PathBuf::from(dir).join(format!("{w}-{dark}-{page}.ppm")),
                        data,
                    )?;
                }
            }
        }
    }
    Ok(())
}

#[test]
fn sidebar_keyboard() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    let mut ctx = cpui::Context::new(palette(false));
    let mut buf = cpui::Offscreen::new(1080., 640., 1.25)?;
    ctx.frame(&mut buf, &mut app);
    for (page, key) in [
        (2, cpui::Key::Enter),
        (1, cpui::Key::Space),
        (5, cpui::Key::Enter),
        (3, cpui::Key::Enter),
        (0, cpui::Key::Space),
    ] {
        ctx.input.keys.push(cpui::Key::Tab);
        ctx.frame(&mut buf, &mut app);
        ctx.input.keys.push(key);
        ctx.frame(&mut buf, &mut app);
        assert_eq!(app.page, page);
    }
    Ok(())
}

#[test]
fn titlebar_search_and_controls() -> Result<()> {
    for width in [720., 1080., 1440.] {
        let mut app = Dashboard::demo_fixture()?;
        app.page = 1;
        app.live = Some(app.games[0].clone());
        app.sidebar_verified = true;
        app.connected = Some(sidebar::Card::new(&app.db, "HN1".into(), "测试".into(), "test"));
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(width, 680., 1.)?;
        for _ in 0..3 { ctx.frame(&mut buf, &mut app); }
        let tree = ctx.accessibility();
        let bounds = |label: &str| tree.nodes.iter().find(|(_, n)| n.label() == Some(label))
            .and_then(|(_, n)| n.bounds()).expect(label);
        let search = bounds("搜索玩家");
        let close = bounds("×");
        assert!(search.y1 <= 44. && search.x1 < close.x0 && close.x1 <= f64::from(width)
            && close.x1 >= f64::from(width) - 10., "{width} {search:?} {close:?}");
        assert!(!tree.nodes.iter().any(|(_, n)| n.label().is_some_and(|s| s.starts_with("自动化"))));
        ctx.input.pointer = Some((((search.x0 + search.x1) / 2.) as f32, 22.));
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        for _ in 0..3 { ctx.frame(&mut buf, &mut app); }
        assert_eq!(app.page, 2);
        assert!(ctx.accessibility().nodes.iter().any(|(_, n)| n.placeholder() == Some("玩家名字")));
    }
    Ok(())
}
