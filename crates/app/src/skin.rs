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

fn destination(ui: &mut Ui, label: &str, icon: Option<I>, active: bool) -> bool {
    let mut t = ui.theme();
    t.secondary = t
        .surface
        .mix(t.accent, if t.is_dark() { 0.14 } else { 0.10 });
    t.secondary_foreground = if t.is_dark() {
        t.accent
    } else {
        t.accent_hover
    };
    ui.with_theme(t, |ui| {
        let button = ui.button(label);
        let button = if let Some(icon) = icon {
            button.icon(icon)
        } else {
            button
        };
        (if active { button } else { button.ghost() }).clicked()
    })
}

impl Dashboard {
    pub(super) fn navigation(&mut self, ui: &mut Ui) {
        let t = ui.theme();
        let compact = ui.available_width() < 960.;
        let previous = self.page;
        let mut group = None;
        ui.row()
            .w_fill()
            .h(56)
            .px(if compact { 8 } else { 16 })
            .gap(if compact { 4 } else { 8 })
            .items_center()
            .bg(t.surface)
            .children(|ui| {
                ui.row()
                    .items_center()
                    .gap(6)
                    .px(if compact { 0 } else { 8 })
                    .children(|ui| {
                        ui.icon(I::Layers).size(24).text_color(t.accent);
                        ui.text("HexScope").font_bold().text_size(18);
                    });
                for (id, icon, label) in [
                    (2, I::Archive, "战绩"),
                    (1, I::Users, "对局"),
                    (3, I::Clock, "大法师计算器"),
                    (0, I::Award, "英雄数据"),
                ] {
                    if destination(ui, label, (!compact).then_some(icon), self.page == id) {
                        self.page = id;
                    }
                }
                ui.spacer();
                if !compact
                    && self.connected.is_none()
                    && ui
                        .button(format!("● {}", self.client_hint().0))
                        .ghost()
                        .clicked()
                {
                    group = Some(1);
                }
                let shortcut = match self.automation.enabled() {
                    _ if self.client.paused => "自动化已暂停".to_owned(),
                    0 => "自动化".to_owned(),
                    n => format!("自动化 {n} 项"),
                };
                let action = ui.button(shortcut).ghost();
                if (if compact { action } else { action.icon(I::Zap) }).clicked() {
                    group = Some(0);
                }
                if destination(ui, "设置", Some(I::Settings), self.page == 4) {
                    self.page = 4;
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
        let state = self.client_hint().0;
        if let Some(card) = &mut self.connected {
            ui.row()
                .w_fill()
                .px(16)
                .gap(12)
                .items_center()
                .bg(t.surface)
                .children(|ui| {
                    card.show(ui, &self.db);
                    ui.text(format!("● {state}")).text_color(t.accent);
                });
        }
    }
}

#[test]
fn shell_frames() -> Result<()> {
    for (w, h) in [(1080, 640), (1500, 920)] {
        for dark in [false, true] {
            let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
            app.mode = if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            let mut ctx = cpui::Context::new(palette(dark));
            ctx.set_themes(palette(false), palette(true));
            ctx.set_appearance(app.mode);
            let mut buf = cpui::Offscreen::new(w as f32, h as f32, 1.)?;
            for (page, label) in [
                (2, "暂无本地战绩"),
                (4, "工具箱"),
                (1, "开启选人悬浮推荐"),
                (3, "恢复表值"),
            ] {
                if page != 2 {
                    let title = match page {
                        4 => "设置",
                        1 => "对局",
                        _ => "大法师计算器",
                    };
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
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut app);
                }
                assert_eq!(app.page, page);
                let tree = ctx.accessibility();
                for name in ["战绩", "设置", "对局", "英雄数据", "大法师计算器", label]
                {
                    let r = tree
                        .nodes
                        .iter()
                        .find(|(_, n)| n.label().or(n.value()) == Some(name))
                        .and_then(|(_, n)| n.bounds())
                        .expect(name);
                    assert!(
                        r.x0 >= 0. && r.x1 <= w as f64 && r.y1 <= h as f64,
                        "{name} {r:?}"
                    );
                }
                if let Some(dir) = std::env::var_os("SHELL_QA") {
                    let mut data = format!("P6\n{w} {h}\n255\n").into_bytes();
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
