use timeline::Event as BuildEvent;

fn build_time(ms: i64) -> String {
    format!("{:02}:{:02}", ms / 60000, ms / 1000 % 60)
}
fn build_order(t: &Timeline, id: i64) -> (Vec<&BuildEvent>, Vec<Vec<&BuildEvent>>) {
    let mut skills = vec![];
    let mut actions: Vec<&BuildEvent> = vec![];
    for e in t.events.iter().filter(|e| e.participant == Some(id)) {
        match e.kind.as_str() {
            "SKILL_LEVEL_UP" if matches!(e.skill, Some(1..=4)) => skills.push(e),
            "ITEM_PURCHASED" | "ITEM_SOLD" if e.item.unwrap_or_default() > 0 => actions.push(e),
            "ITEM_UNDO" => {
                let (kind, item) = if e.before.unwrap_or_default() > 0 {
                    ("ITEM_PURCHASED", e.before)
                } else {
                    ("ITEM_SOLD", e.after)
                };
                if let Some(i) = actions
                    .iter()
                    .rposition(|a| a.kind == kind && a.item == item)
                {
                    actions.remove(i);
                }
            }
            _ => (),
        }
    }
    let mut groups: Vec<Vec<&BuildEvent>> = vec![];
    for e in actions.into_iter().filter(|a| a.kind == "ITEM_PURCHASED") {
        if let Some(g) = groups.last_mut()
            && g.last().is_some_and(|a| e.at_ms - a.at_ms <= 30000)
        {
            g.push(e)
        } else {
            groups.push(vec![e])
        }
    }
    (skills, groups)
}
fn build_width(ui: &Ui) -> i32 {
    (ui.window_size().0 as i32 - 522).clamp(600, 1056)
}
impl Dashboard {
    fn match_build(&self, ui: &mut Ui, m: &MatchRecord, state: &mut MatchTimeline, player: &mut Option<P>) {
        let t = ui.theme();
        let width = build_width(ui);
        ui.card().w(width).p(12).gap(10).children(|ui| {
            ui.row().gap(16).items_center().children(|ui| {
                for team in self.team_order(m) {
                    ui.row().gap(5).items_center().children(|ui| {
                        chip(
                            ui,
                            if team == 100 { "蓝方" } else { "红方" },
                            if team == 100 { t.accent } else { t.danger },
                        );
                        for (i, p) in m
                            .participants
                            .iter()
                            .enumerate()
                            .filter(|(_, q)| q.team_id == team)
                        {
                            let active = state.focus == i;
                            let (_, r) = ui
                                .column()
                                .items_center()
                                .gap(1)
                                .rounded(7)
                                .p(3)
                                .border(2, if active { t.accent } else { t.border })
                                .bg(if active {
                                    t.accent.alpha(0.16)
                                } else {
                                    t.surface
                                })
                                .hover(|s| s.bg(t.muted))
                                .children_with_response(|ui| {
                                    self.icon(ui, "champion", p.champion_id, 30);
                                    let label = self.names("champion", &[p.champion_id]);
                                    ui.text(label.chars().take(3).collect::<String>())
                                        .text_size(10)
                                        .text_color(if active { t.accent } else { t.foreground });
                                });
                            ui.tooltip(
                                &r,
                                format!(
                                    "{} · {}",
                                    self.names("champion", &[p.champion_id]),
                                    name(p)
                                ),
                            );
                            if r.clicked() {
                                state.focus = i
                            }
                        }
                    });
                }
            });
            let Some(p) = m.participants.get(state.focus) else {
                return;
            };
            ui.row().gap(10).items_center().children(|ui| {
                ui.text(self.names("champion", &[p.champion_id]))
                    .font_bold()
                    .text_size(17);
                let (_, person) = ui.row().children_with_response(|ui| {
                    ui.text(short_name(p)).tooltip(name(p));
                });
                if person.clicked() { *player = Some(p.clone()); }
                chip(ui, format!("{} 级", p.champion_level), t.accent);
                for &id in &p.spells {
                    self.icon(ui, "spell", id, 24);
                    ui.text(self.names("spell", &[id])).text_size(12).muted();
                }
            });
            ui.row().gap(5).items_center().children(|ui| {
                ui.text("最终装备").muted();
                for i in 0..7 {
                    self.asset_icon(
                        ui,
                        "item",
                        p.items.get(i).copied().unwrap_or_default(),
                        30,
                        Some(p.champion_id),
                    )
                }
                if p.augments.iter().any(|&id| id > 0) {
                    ui.text("强化").muted();
                    for &id in p.augments.iter().filter(|&&id| id > 0).take(6) {
                        self.asset_icon(ui, "augment", id, 26, Some(p.champion_id))
                    }
                }
            });
            if let Some(ids) = state.perks.get(state.focus).filter(|v| !v.is_empty()) {
                ui.text(format!("符文  {}", self.names("rune", ids)))
                    .muted();
            }
        });
        state.status(ui, self, m);
        let Some(data) = &state.data else { return };
        let p = &m.participants[state.focus];
        let Some(id) = data.player_id(&p.puuid) else {
            ui.text("暂无该玩家的时间线").muted();
            return;
        };
        let (skills, groups) = build_order(data, id);
        ui.card().w(width).p(12).gap(6).children(|ui| {
            ui.text("技能加点").font_bold();
            if skills.is_empty() {
                ui.text("暂无加点记录").muted();
            }
            let mut level = 0;
            for row in skills.chunks(((width - 38) / 32) as usize) {
                ui.row().gap(3).children(|ui| {
                    for e in row {
                        let k = e.skill.unwrap() as usize - 1;
                        let color = [t.accent, t.success, t.danger, t.foreground][k];
                        let evolution = e.level_up == "EVOLVE";
                        if !evolution {
                            level += 1
                        }
                        let (_, r) = ui
                            .column()
                            .w(29)
                            .items_center()
                            .gap(2)
                            .rounded(5)
                            .py(4)
                            .bg(color.alpha(0.11))
                            .children_with_response(|ui| {
                                ui.text(if evolution {
                                    "进化".into()
                                } else {
                                    level.to_string()
                                })
                                .text_size(11)
                                .muted();
                                ui.text(["Q", "W", "E", "R"][k])
                                    .font_bold()
                                    .text_color(color);
                            });
                        ui.tooltip(&r, build_time(e.at_ms));
                    }
                });
            }
        });
        ui.card().w(width).p(12).gap(8).children(|ui| {
            ui.text("购买顺序").font_bold();
            if groups.is_empty() {
                ui.text("暂无购买记录").muted();
            }
            for group in groups {
                let columns = ((width.min(ui.window_size().0 as i32 - 310) - 100) / 164).max(1);
                for (i, row) in group.chunks(columns as usize).enumerate() {
                    ui.row().gap(6).items_center().children(|ui| {
                        ui.text(if i == 0 {
                            build_time(row[0].at_ms)
                        } else {
                            "·".into()
                        })
                        .w(58)
                        .muted();
                        for e in row {
                            let item = e.item.unwrap();
                            self.asset_icon(ui, "item", item, 30, Some(p.champion_id));
                            let label = self.names("item", &[item]);
                            ui.text(&label)
                                .w(122)
                                .truncate()
                                .text_size(12)
                                .tooltip(label.clone());
                        }
                    });
                }
            }
        });
    }
}

#[cfg(test)]
fn build_fixture() -> Timeline {
    let mut data = Timeline::default();
    for i in 0..19 {
        data.events.push(BuildEvent {
            participant: Some(11),
            at_ms: i * 5000,
            kind: "SKILL_LEVEL_UP".into(),
            skill: Some(i % 4 + 1),
            level_up: if i == 9 { "EVOLVE" } else { "NORMAL" }.into(),
            ..Default::default()
        });
    }
    for (kind, ms, item) in [
        ("PURCHASED", 0, 1001),
        ("PURCHASED", 30000, 1002),
        ("PURCHASED", 31000, 1003),
        ("UNDO", 32000, 1003),
        ("SOLD", 33000, 1001),
        ("PURCHASED", 60001, 1004),
    ] {
        data.events.push(BuildEvent {
            participant: Some(11),
            at_ms: ms,
            kind: format!("ITEM_{kind}"),
            item: Some(item),
            before: Some(item),
            ..Default::default()
        });
    }
    data
}
#[test]
fn match_build_sequence() {
    let data = build_fixture();
    let (s, g) = build_order(&data, 11);
    assert_eq!(s.len(), 19);
    assert_eq!(g.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
    assert_eq!(g[1][0].item, Some(1004));
    assert!(build_order(&data, 22).1.is_empty());
}
#[test]
fn match_build_review() -> Result<()> {
    struct Review(Dashboard);
    impl App for Review {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.review(ui);
            self.0.asset_dialog(ui);
        }
    }
    let mut app = Dashboard::demo_fixture()?;
    let id = app.games[0].participants[2].puuid.clone();
    app.inspect(0, id.clone());
    let mut view = Review(app);
    for (width, dark) in [
        (800., true),
        (1440., false),
        (960., true),
        (1440., true),
        (960., false),
    ] {
        let mut buf = cpui::Offscreen::new(width, 1100., 1.)?;
        let mut ctx = cpui::Context::new(palette(dark));
        macro_rules! draw {
            () => {
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut view);
                }
            };
        }
        macro_rules! bounds {
            ($label:expr) => {
                ctx.accessibility()
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        (n.label().or(n.value()) == Some($label))
                            .then(|| n.bounds())
                            .flatten()
                    })
                    .expect($label)
            };
        }
        macro_rules! click {
            ($r:expr,$offset:expr) => {{
                let r = $r;
                ctx.input.pointer = Some((
                    ((r.x0 + r.x1) / 2. + $offset) as f32,
                    ((r.y0 + r.y1) / 2.) as f32,
                ));
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = false;
                ctx.input.released = true;
                draw!();
            }};
        }
        view.0.tab = 0;
        draw!();
        let start = bounds!("构筑").x0;
        if width == 800. {
            ctx.input.pointer = Some((580., 610.));
            ctx.input.scroll_x = 40.;
            draw!();
            assert!(bounds!("构筑").x0 < start);
        }
        click!(bounds!("构筑"), 0.);
        assert_eq!(bounds!("构筑").x0, start);
        assert_eq!(view.0.tab, 4);
        assert_eq!(view.0.timeline.borrow().focus, 2);
        bounds!("暂无时间线");
        let mut data = build_fixture();
        for (index, item) in [3184, 1042, 3144, 123430, 220010, 991042]
            .into_iter()
            .enumerate()
        {
            data.events.push(BuildEvent {
                participant: Some(11),
                at_ms: 95000 + index as i64,
                kind: "ITEM_PURCHASED".into(),
                item: Some(item),
                ..Default::default()
            });
        }
        data.players.insert(11, id.clone());
        let click_data = data.clone();
        view.0.timeline.borrow_mut().data = Some(data);
        draw!();
        bounds!("进化");
        bounds!("购买顺序");
        for title in [
            "鞋子",
            "守护者战锤",
            "短剑",
            "斥候弹弓",
            "毁坏仪式",
            "棱彩阶属性锻造器兑换券",
            "物品 #991042",
        ] {
            let r = bounds!(title);
            assert!(r.x1 <= width as f64 && r.x1 - r.x0 <= 123., "{title} {r:?}");
        }
        if let Some(dir) = std::env::var_os("BUILD_QA") {
            let mut bytes = format!("P6\n{width} 1100\n255\n").into_bytes();
            bytes.extend(
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
            );
            std::fs::write(
                std::path::Path::new(&dir).join(format!("build-{width}-{dark}.ppm")),
                bytes,
            )?;
        }
        if width == 800. {
            ctx.input.pointer = Some((580., 610.));
            ctx.input.scroll_x = 1500.;
            draw!();
            let shift = start - bounds!("构筑").x0;
            assert!(shift > 0. && shift <= 80.);
            click!(bounds!("治疗与护盾"), 0.);
            assert_eq!(view.0.tab, 2);
            click!(bounds!("构筑"), 0.);
            assert_eq!(bounds!("构筑").x0, start);
        }

        if width == 800. {
            view.0.timeline.borrow_mut().data = Some(click_data);
            draw!();
            let r = bounds!("守护者战锤");
            click!(r, (r.x0 - r.x1) / 2. - 21.);
            assert_eq!(view.0.detail.get().unwrap().1, 3184);
            bounds!("图鉴详情");
            view.0.detail.set(None);
        } else {
            click!(bounds!("蓝方"), 46.);
            assert_ne!(view.0.timeline.borrow().focus, 2);
        }
        view.0.account.push('x');
        draw!();
        assert!(view.0.timeline.borrow().data.is_none());
    }
    Ok(())
}
