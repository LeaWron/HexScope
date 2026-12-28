const EVENT_TYPES: [(&str, &str); 5] = [
    ("CHAMPION_KILL", "击杀"),
    ("BUILDING_KILL", "建筑"),
    ("CHAMPION_SPECIAL_KILL", "特殊击杀"),
    ("TURRET_PLATE_DESTROYED", "镀层"),
    ("ELITE_MONSTER_KILL", "史诗野怪"),
];
struct EventFilter {
    kinds: [bool; 5],
    period: usize,
    heroes: Vec<i64>,
    expanded: Option<usize>,
}
impl Default for EventFilter {
    fn default() -> Self {
        Self {
            kinds: [true, true, false, false, false],
            period: 0,
            heroes: vec![],
            expanded: None,
        }
    }
}
impl EventFilter {
    fn accepts(&self, e: &BuildEvent) -> bool {
        (self.period == 0 || self.period == 1 + (e.at_ms / 300000).clamp(0, 3) as usize)
            && (self.heroes.is_empty()
                || self.heroes.iter().any(|&id| {
                    e.killer == Some(id) || e.victim == Some(id) || e.assists.contains(&id)
                }))
    }
}
fn event_button(ui: &mut Ui, label: &str, on: bool) -> bool {
    let t = ui.theme();
    ui.row()
        .p(6)
        .rounded(6)
        .bg(if on { t.accent.alpha(0.17) } else { t.muted })
        .hover(|s| s.bg(t.accent.alpha(0.25)))
        .children_with_response(|ui| {
            ui.text(label)
                .text_size(13)
                .text_color(if on { t.accent } else { t.foreground });
        })
        .1
        .clicked()
}
fn event_target(e: &BuildEvent) -> String {
    let lane = match e.lane.as_str() {
        "TOP_LANE" => "上路",
        "MID_LANE" => "中路",
        "BOT_LANE" => "下路",
        s => s,
    };
    let side = match e.team {
        Some(100) => "蓝方",
        Some(200) => "红方",
        _ => "",
    };
    match e.kind.as_str() {
        "CHAMPION_SPECIAL_KILL" => match e.special.as_str() {
            "KILL_FIRST_BLOOD" => "一血".into(),
            "KILL_ACE" => "团灭".into(),
            "KILL_MULTI" => e.multi.map_or("多杀".into(), |n| format!("{n} 连杀")),
            s => s.into(),
        },
        "ELITE_MONSTER_KILL" => format!(
            "{} {}",
            match e.monster.as_str() {
                "DRAGON" => "小龙",
                "BARON_NASHOR" => "男爵",
                "RIFTHERALD" => "峡谷先锋",
                "HORDE" => "虚空巢虫",
                s => s,
            },
            match e.monster_subtype.as_str() {
                "AIR_DRAGON" => "云端",
                "FIRE_DRAGON" => "炼狱",
                "WATER_DRAGON" => "海洋",
                "EARTH_DRAGON" => "山脉",
                "HEXTECH_DRAGON" => "海克斯",
                "CHEMTECH_DRAGON" => "炼金",
                "ELDER_DRAGON" => "远古",
                s => s,
            }
        ),
        _ => format!(
            "{side}{lane} {}",
            match e.building.as_str() {
                "TOWER_BUILDING" => "防御塔",
                "INHIBITOR_BUILDING" => "水晶",
                s => s,
            }
        ),
    }
}
impl Dashboard {
    fn event_actor(
        &self,
        ui: &mut Ui,
        m: &MatchRecord,
        data: &Timeline,
        id: Option<i64>,
        compact: bool,
        player: &mut Option<P>,
    ) {
        let t = ui.theme();
        let Some(p) = id
            .and_then(|i| data.players.get(&i))
            .and_then(|key| m.participants.iter().find(|p| p.puuid == *key))
        else {
            ui.text(match id {
                Some(0) => "非玩家",
                None => "来源未知",
                _ => "匿名",
            })
            .text_size(11)
            .muted();
            return;
        };
        let hero = self.names("champion", &[p.champion_id]);
        let (_, r) = ui.row().gap(4).items_center().children_with_response(|ui| {
            self.icon(ui, "champion", p.champion_id, if compact { 20 } else { 26 });
            if !compact {
                ui.text(hero.chars().take(5).collect::<String>())
                    .text_size(12)
                    .text_color(match p.team_id {
                        100 => t.accent,
                        200 => t.danger,
                        _ => t.foreground,
                    });
            }
        });
        if r.clicked() { *player = Some(p.clone()); }
        ui.tooltip(
            &r,
            format!(
                "{} · {}",
                hero,
                if p.riot_name.trim().is_empty() {
                    "匿名".into()
                } else {
                    name(p)
                }
            ),
        );
    }
    fn match_events(&self, ui: &mut Ui, m: &MatchRecord, state: &mut MatchTimeline, player: &mut Option<P>) {
        let t = ui.theme();
        let width = build_width(ui);
        ui.card().w(width).p(12).gap(8).children(|ui| {
            let Some(data) = &state.data else {
                state.status(ui, self, m);
                return;
            };
            let f = &mut state.event_filter;
            ui.row().items_center().gap(5).children(|ui| {
                ui.text("参与").muted();
                for team in self.team_order(m) {
                    for p in m.participants.iter().filter(|p| p.team_id == team) {
                        let Some(id) = data.player_id(&p.puuid) else {
                            continue;
                        };
                        let active = f.heroes.contains(&id);
                        let (_, r) = ui
                            .column()
                            .items_center()
                            .p(3)
                            .rounded(6)
                            .border(2, if active { t.accent } else { t.border })
                            .bg(if active {
                                t.accent.alpha(0.3)
                            } else {
                                t.surface
                            })
                            .hover(|s| s.bg(t.muted))
                            .children_with_response(|ui| {
                                self.icon(ui, "champion", p.champion_id, 27);
                                ui.text(
                                    self.names("champion", &[p.champion_id])
                                        .chars()
                                        .take(3)
                                        .collect::<String>(),
                                )
                                .text_size(10)
                                .text_color(match team {
                                    100 => t.accent,
                                    200 => t.danger,
                                    _ => t.foreground,
                                });
                            });
                        ui.tooltip(
                            &r,
                            format!(
                                "{} · {} · {}",
                                if team == 100 { "蓝方" } else { "红方" },
                                self.names("champion", &[p.champion_id]),
                                if p.riot_name.trim().is_empty() {
                                    "匿名".into()
                                } else {
                                    name(p)
                                }
                            ),
                        );
                        if r.clicked() {
                            if active {
                                f.heroes.retain(|&a| a != id)
                            } else {
                                f.heroes.push(id)
                            }
                            f.expanded = None;
                        }
                    }
                }
                if event_button(ui, "重置", false) {
                    *f = EventFilter::default()
                }
            });
            ui.row().gap(6).items_center().children(|ui| {
                ui.text("时间").muted();
                for (i, label) in ["全部", "0–5 分", "5–10 分", "10–15 分", "15 分后"]
                    .iter()
                    .enumerate()
                {
                    if event_button(ui, label, f.period == i) {
                        f.period = i;
                        f.expanded = None
                    }
                }
            });
            let mut counts = [0; 5];
            let mut rows = vec![];
            for (idx, e) in data.events.iter().enumerate() {
                if f.accepts(e)
                    && let Some(k) = EVENT_TYPES.iter().position(|a| a.0 == e.kind)
                {
                    counts[k] += 1;
                    rows.push((idx, k, e))
                }
            }
            ui.row().gap(5).items_center().children(|ui| {
                ui.text("类型").muted();
                for (k, (_, label)) in EVENT_TYPES.iter().enumerate() {
                    if event_button(ui, &format!("{label} {}", counts[k]), f.kinds[k]) {
                        f.kinds[k] = !f.kinds[k];
                        f.expanded = None
                    }
                }
                if event_button(ui, "全选", false) {
                    f.kinds.fill(true)
                }
            });
            rows.retain(|r| f.kinds[r.1]);
            rows.sort_by_key(|r| r.2.at_ms);
            if rows.is_empty() {
                ui.text("没有符合条件的事件").muted();
                if event_button(ui, "查看全部事件", false) {
                    *f = EventFilter::default();
                    f.kinds.fill(true)
                }
                return;
            }
            ui.text(format!(
                "{} 条事件  ·  英雄匹配击杀者、受害者或助攻者",
                rows.len()
            ))
            .text_size(12)
            .muted();
            for (idx, k, e) in rows {
                let open = f.expanded == Some(idx);
                let (_, r) = ui
                    .row()
                    .items_center()
                    .gap(8)
                    .rounded(6)
                    .p(6)
                    .bg(if open { t.accent.alpha(0.12) } else { t.muted })
                    .hover(|s| s.bg(t.accent.alpha(0.18)))
                    .children_with_response(|ui| {
                        ui.text(build_time(e.at_ms)).text_size(13);
                        ui.text(EVENT_TYPES[k].1).text_size(12).text_color(t.accent);
                        self.event_actor(ui, m, data, e.killer, false, player);
                        if let Some(id) = e.victim {
                            ui.text("→");
                            self.event_actor(ui, m, data, Some(id), false, player);
                        }
                        if k != 0 {
                            ui.text(event_target(e)).text_size(12);
                        }
                        if !e.assists.is_empty() {
                            ui.text("助攻").text_size(11).muted();
                            for &id in &e.assists {
                                self.event_actor(ui, m, data, Some(id), true, player)
                            }
                        }
                        ui.text(if open { "收起" } else { "详情" })
                            .text_size(11)
                            .muted();
                    });
                if player.is_none() && r.clicked() {
                    f.expanded = (!open).then_some(idx)
                }
                if open {
                    if let Some((x, y)) = e.position {
                        ui.text(format!("位置  ({x}, {y})")).muted();
                    }
                    if e.damage.is_empty() && e.position.is_none() {
                        ui.text("暂无更多详情").muted();
                    }
                    for h in &e.damage {
                        ui.row().gap(6).items_center().children(|ui| {
                            self.event_actor(ui, m, data, h.source, true, player);
                            ui.text(format!("{}  {}", Self::localized_title(&h.name), h.spell)).text_size(12);
                            ui.text(format!(
                                "物理 {}    魔法 {}    真实 {}",
                                h.physical, h.magic, h.true_damage
                            ))
                            .text_size(12);
                        });
                    }
                }
            }
        });
    }
}
#[test]
fn match_events_review() -> Result<()> {
    struct Review(Dashboard);
    impl App for Review {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.review(ui)
        }
    }
    let mut app = Dashboard::demo_fixture()?;
    let id = app.games[0].participants[2].puuid.clone();
    app.inspect(0, id.clone());
    let mut view = Review(app);
    for (width, dark, scale) in [(1440., false, 1.), (960., true, 1.), (960., false, 2.)] {
        let mut buf = cpui::Offscreen::new(width, 1100., scale)?;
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
        click!(bounds!("构筑"), 0.);
        assert_eq!(view.0.tab, 4);
        assert_eq!(view.0.timeline.borrow().focus, 2);
        bounds!("暂无时间线");
        let mut data = build_fixture();
        for (i, p) in view.0.games[0].participants.iter().enumerate() {
            data.players.insert(i as i64 + 1, p.puuid.clone());
        }
        for i in 0..40 {
            data.events.push(BuildEvent {
                kind: if i == 39 {
                    "TURRET_PLATE_DESTROYED"
                } else {
                    "CHAMPION_KILL"
                }
                .into(),
                at_ms: i * 30000,
                killer: Some(1),
                victim: Some(6),
                assists: vec![2, 3],
                position: Some((120, 310)),
                damage: vec![timeline::Hit {
                    source: Some(1),
                    physical: 80,
                    magic: 24,
                    true_damage: 3,
                    ..Default::default()
                }],
                ..Default::default()
            });
        }
        view.0.timeline.borrow_mut().data = Some(data);
        draw!();
        click!(bounds!("事件"), 0.);
        assert_eq!(view.0.tab, 5);
        bounds!("击杀 39");
        click!(bounds!("镀层 1"), 0.);
        assert!(view.0.timeline.borrow().event_filter.kinds[3]);
        click!(bounds!("参与"), 40.);
        assert_eq!(view.0.timeline.borrow().event_filter.heroes.len(), 1);
        click!(bounds!("重置"), 0.);
        click!(bounds!("5–10 分"), 0.);
        bounds!("击杀 10");
        click!(bounds!("05:00"), 0.);
        bounds!("位置  (120, 310)");
        if scale == 1.
            && let Some(dir) = std::env::var_os("EVENT_QA")
        {
            let mut bytes = format!("P6\n{width} 1100\n255\n").into_bytes();
            bytes.extend(
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
            );
            std::fs::write(
                std::path::Path::new(&dir).join(format!("events-{width}-{dark}.ppm")),
                bytes,
            )?;
        }
        click!(bounds!("重置"), 0.);
        let y = bounds!("00:00").y0;
        ctx.input.pointer = Some((600., 800.));
        ctx.input.scroll = 400.;
        draw!();
        assert!(bounds!("00:00").y0 < y);
        click!(bounds!("06:00"), 0.);
        assert_eq!(
            view.0.timeline.borrow().event_filter.expanded,
            Some(build_fixture().events.len() + 12)
        );
        ctx.input.scroll = -1000.;
        draw!();
        click!(bounds!("构筑"), 0.);
        assert_eq!(view.0.tab, 4);
        assert!(view.0.timeline.borrow().data.is_some());
    }
    Ok(())
}
