use super::*;
use core_model::KitAugment;

#[derive(Default)]
pub(crate) struct Board {
    sort: usize,
    rarity: usize,
    stage: u8,
    query: String,
    top: (usize, f32),
    restore: bool,
}

pub(crate) fn balance_lines(raw: &str) -> impl Iterator<Item = &str> + Clone {
    raw.lines()
        .filter(|l| !l.trim().is_empty() && !l.contains("无额外修正") && !l.contains("无修正"))
}

#[test]
fn only_actual_adjustments() {
    assert_eq!(balance_lines("无额外修正\n无修正").next(), None);
    assert_eq!(balance_lines("无额外修正\n伤害 +5%").collect::<Vec<_>>(), ["伤害 +5%"]);
}

impl Comparison {
    pub(crate) fn overview(
        &mut self,
        app: &Dashboard,
        ui: &mut Ui,
        h: &ChampionMeta,
        index: usize,
    ) -> bool {
        let mut trial = false;
        let accent = ui.theme().accent;
        let sheet = app.balance_sheet();
        let raw = if h.games > 0 {
            sheet.get(&h.id).map_or("", String::as_str)
        } else {
            &h.balance
        };
        let adjustments = balance_lines(raw);
        ui.card().w_fill().p(9).gap(5).children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                app.icon(ui, "champion", h.id, 40);
                ui.column().w_fill().gap(1).children(|ui| {
                    ui.text(app.hero_label(h.id))
                        .font_bold()
                        .w_fill()
                        .truncate();
                    if let Some(name) = app.champion_personal_name(h.id) {
                        ui.text(name).muted().text_size(12).w_fill().truncate();
                    }
                });
                if adjustments.clone().next().is_some()
                    && ui
                        .button(if self.balance {
                            "收起调整"
                        } else {
                            "平衡调整"
                        })
                        .clicked()
                {
                    self.balance = !self.balance
                }
                trial = ui.button("试算大法师").clicked();
            });
            ui.row().w_fill().items_center().gap(10).children(|ui| {
                ui.text(format!("#{}", if h.rank > 0 { h.rank } else { index + 1 }))
                    .font_bold()
                    .text_color(accent);
                ui.text(format!("胜率 {:.2}%", h.win_rate)).font_bold();
                if h.games > 0 {
                    ui.text(format!("选取 {:.2}%", h.pick_rate));
                    ui.text(games_label(h.games)).muted();
                }
            });
            if self.balance {
                for line in adjustments {
                    ui.text(line).text_size(13).w_fill();
                }
            }
        });
        tabs(
            ui,
            &mut self.section,
            &[
                (0, "海克斯"),
                (1, "出装"),
                (2, "组合"),
                (3, "我的战绩"),
                (SIMULATION, "模拟选卡"),
            ],
        );
        if self.section != 0 {
            self.board.restore = true;
        }
        trial
    }

    pub(crate) fn builds(&mut self, app: &Dashboard, ui: &mut Ui, h: &ChampionMeta) {
        if !h.spells.is_empty() {
            tabs(
                ui,
                &mut self.spells,
                &[(false, "装备推荐"), (true, "召唤师技能")],
            );
        }
        if self.spells {
            ui.card().w_fill().p(10).gap(6).children(|ui| {
                let mut spells = h.spells.iter().collect::<Vec<_>>();
                spells.sort_by_key(|r| std::cmp::Reverse(r.games));
                for r in spells {
                    app.recommendation(ui, h.id, r, "spell");
                }
            });
            return;
        }
        ui.card()
            .w_fill()
            .p(10)
            .gap(6)
            .children(|ui| self.equipment(app, ui, h));
        if !h.build.is_empty() {
            ui.heading("核心装备");
            for id in &h.build {
                ui.row().gap(6).items_center().children(|ui| {
                    app.icon(ui, "item", *id, 26);
                    ui.text(app.names("item", &[*id]));
                });
            }
        }
    }

    pub(crate) fn combos(&self, app: &Dashboard, ui: &mut Ui, h: &ChampionMeta) {
        let Some(data) = kit(&app.meta, BANDS[app.band], h.id) else {
            return;
        };
        let mut combos = data
            .combos
            .iter()
            .filter(|r| r.games > 0 && r.ids.len() == 2 && (0.0..=100.).contains(&r.win_rate))
            .peekable();
        if combos.peek().is_none() {
            return;
        }
        ui.card().w_fill().p(8).gap(6).children(|ui| {
            ui.heading(format!("双卡组合 · {}", BAND_NAMES[app.band]));
            ui.row().w_fill().gap(5).children(|ui| {
                ui.text("海克斯").w_fill().muted();
                for label in ["胜率", "选取率", "场次"] {
                    ui.text(label).w(58).muted().text_size(12);
                }
            });
            for r in combos {
                ui.row().w_fill().gap(5).items_center().children(|ui| {
                    for &id in &r.ids {
                        let name = title(app.cards(), id)
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("ID {id}"));
                        card(ui, app, h, id, &name, ui.theme().foreground, 24);
                    }

                    ui.text(rate(Some(r.win_rate)))
                        .w(58)
                        .font_bold()
                        .text_size(13);
                    ui.text(rate(r.pick_rate)).w(58).text_size(13);
                    ui.text(games_label(r.games)).w(58).muted().text_size(12);
                });
            }
        });
    }
}

fn rate(value: Option<f64>) -> String {
    value
        .filter(|v| (0.0..=100.).contains(v))
        .map_or_else(|| "—".into(), |v| format!("{v:.2}%"))
}

struct Row<'a> {
    id: i64,
    name: String,
    rarity: usize,
    rank: usize,
    tier: &'a str,
    win: Option<f64>,
    pick: Option<f64>,
    games: u64,
    low: bool,
}

impl Board {
    fn rows<'a>(&self, app: &'a Dashboard, h: &'a ChampionMeta) -> Vec<Row<'a>> {
        let data = kit(&app.meta, BANDS[app.band], h.id);
        let dict = app.cards();
        let query = self.query.trim().to_lowercase();
        let mut rows = Vec::new();
        let mut add = |id: i64, native: Option<&'a KitAugment>, games: u64, win: f64, low: bool| {
            let asset = |s: &'a MetaSnapshot| {
                s.assets
                    .iter()
                    .find(|a| a.id == id && a.icon.starts_with("augment/"))
            };
            let rarity = match asset(&app.meta)
                .or_else(|| asset(dict))
                .and_then(|a| a.rarity.as_deref())
            {
                Some("prismatic") => 1,
                Some("gold") => 2,
                Some("silver") => 3,
                _ => 0,
            };
            if self.rarity != 0 && self.rarity != rarity {
                return;
            }
            let name = title(dict, id)
                .or_else(|| title(&app.meta, id))
                .map(str::to_owned)
                .unwrap_or_else(|| format!("ID {id}"));
            if !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !id.to_string().contains(&query)
            {
                return;
            }
            rows.push(Row {
                id,
                name,
                rarity,
                rank: native.map_or(0, |r| r.rank),
                tier: native.map_or("", |r| &r.tier),
                win: (games > 0 && (0.0..=100.).contains(&win)).then_some(win),
                pick: native
                    .map(|r| r.pick_rate)
                    .filter(|v| (0.0..=100.).contains(v)),
                games,
                low,
            });
        };
        if self.stage == 0 {
            for a in unique_cards(h) {
                let native = data.and_then(|d| native_card(d, a));
                add(
                    a.id,
                    native,
                    if a.games <= h.games { a.games } else { 0 },
                    a.win_rate,
                    a.low_sample,
                );
            }
        } else if let Some(stage) = data.and_then(|d| d.stages.get(&self.stage)) {
            for r in stage.iter().filter(|r| r.id > 0 && r.games > 0) {
                add(r.id, Some(r), r.games, r.win_rate, r.games < 20);
            }
        }
        rows.sort_by_key(|r| {
            let score = match self.sort {
                1 => r.win.map(f64::to_bits),
                2 => r.pick.map(f64::to_bits),
                3 => Some(r.games),
                _ => None,
            };
            (
                std::cmp::Reverse(score),
                r.rank == 0,
                r.rank,
                std::cmp::Reverse(r.games),
                r.id,
            )
        });
        rows
    }

    pub(crate) fn show(&mut self, app: &Dashboard, ui: &mut Ui, h: &ChampionMeta) {
        let prior = (self.sort, self.rarity, self.stage, self.query.clone());
        let t = ui.theme();
        let mut stages = vec![(0, "全部轮次".to_string())];
        if let Some(d) = kit(&app.meta, BANDS[app.band], h.id) {
            stages.extend(
                d.stages
                    .iter()
                    .filter(|(_, rs)| !rs.is_empty())
                    .map(|(&n, _)| (n, format!("第{n}轮"))),
            );
        }
        ui.row().w_fill().items_center().gap(6).children(|ui| {
            ui.text_input(&mut self.query)
                .placeholder("搜索海克斯")
                .clearable()
                .w_fill()
                .response();
            ui.select(
                &mut self.rarity,
                &[(0, "全部品质"), (1, "棱彩"), (2, "黄金"), (3, "白银")],
            )
            .w(120);
            if stages.len() > 1 {
                ui.select(&mut self.stage, &stages).w(120);
            }
        });
        tabs(
            ui,
            &mut self.sort,
            &[(0, "排名 ↑"), (1, "胜率 ↓"), (2, "选取率 ↓"), (3, "场次 ↓")],
        );
        if prior != (self.sort, self.rarity, self.stage, self.query.clone()) {
            self.top = (0, 0.);
            self.restore = true;
        }
        let rows = self.rows(app, h);
        if rows.is_empty() {
            ui.text("暂无匹配的海克斯").muted();
            return;
        }
        ui.column()
            .fill()
            .gap(0)
            .rounded(7)
            .bg(t.surface)
            .children(|ui| {
                ui.row().w_fill().gap(4).p(6).bg(t.muted).children(|ui| {
                    ui.text("海克斯").w_fill().muted().text_size(12);
                    for (label, width) in [
                        ("评级", 30),
                        ("排名", 36),
                        ("胜率", 56),
                        ("选取率", 56),
                        ("场次", 57),
                    ] {
                        ui.text(label).w(width).muted().text_size(12);
                    }
                });
                ui.key(
                    (
                        h.id,
                        app.band,
                        self.sort,
                        self.rarity,
                        self.stage,
                        &self.query,
                    ),
                    |ui| {
                        let list = ui.list(rows.len()).row_height(38).fill().show(|ui, i| {
                            draw_row(ui, app, h, &rows[i], i, None);
                        });
                        if self.restore {
                            ui.set_top_row(&list, self.top.0, self.top.1);
                            self.restore = false;
                        } else {
                            self.top = ui.top_row(&list);
                        }
                    },
                );
            });
    }
}

fn tabs<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, options: &[(T, &str)]) {
    ui.row().gap(3).children(|ui| {
        for &(value, label) in options {
            let button = ui.button(label);
            let button = if *current == value {
                button.primary()
            } else {
                button
            };
            if button.clicked() {
                *current = value;
            }
        }
    });
}

pub(super) fn card(
    ui: &mut Ui,
    app: &Dashboard,
    h: &ChampionMeta,
    id: i64,
    name: &str,
    color: Color,
    size: i32,
) {
    app.scoped_icon(app.band, ui, "augment", id, size, Some(h.id));
    let (_, area) = ui
        .row()
        .w_fill()
        .h(size)
        .items_center()
        .children_with_response(|ui| {
            ui.text(name)
                .w_fill()
                .truncate()
                .text_size(13)
                .text_color(color)
                .font_semibold();
        });
    ui.tooltip(
        &area,
        format!("{name} · {}", app.augment_stat(app.band, Some(h.id), id)),
    );
    if area.clicked() {
        app.detail_band.set(app.band);
        app.detail.set(Some(("augment", id, Some(h.id))));
        ui.open_dialog("asset");
    }
}

impl Comparison {
    pub(crate) fn simulation(
        &mut self,
        app: &Dashboard,
        ui: &mut Ui,
        h: &ChampionMeta,
        rarity: &mut usize,
    ) -> bool {
        let mut trial = false;
        ui.row().w_fill().gap(5).items_center().children(|ui| {
            ui.text_input(&mut self.picks)
                .placeholder("名称或 ID")
                .clearable()
                .w_fill()
                .response();
            ui.select(
                rarity,
                &[(0, "全部品质"), (1, "棱彩"), (2, "黄金"), (3, "白银")],
            )
            .w(116);
            ui.select(&mut self.by_win, &[(false, "按选取率"), (true, "按胜率")])
                .w(116);
            if self.slot.is_none()
                && ui
                    .button(if self.importing {
                        "收起"
                    } else {
                        "粘贴整轮"
                    })
                    .clicked()
            {
                self.importing = !self.importing;
                self.error = None;
            }
        });
        if self.importing {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.text_input(&mut self.paste)
                    .multiline(2)
                    .placeholder("3–4 个全名或 ID，逗号或换行分隔")
                    .w_fill()
                    .response();
                if ui
                    .button(if self.ids.is_empty() {
                        "载入整轮"
                    } else {
                        "覆盖本轮"
                    })
                    .clicked()
                {
                    self.error = parse_round(h, app.cards(), &self.paste)
                        .and_then(|ids| self.set_round(h, app.band, &ids))
                        .err();
                }
            });
        }
        if let Some(e) = self.error {
            ui.text(e).muted();
        }
        if !self.ids.is_empty() {
            ui.row().gap(5).items_center().children(|ui| {
                ui.text(format!("已选 {}/4", self.ids.len())).font_bold();
                if let Some(i) = self.slot {
                    ui.text(format!("替换第 {} 项", i + 1));
                    if ui.button("取消替换").clicked() {
                        self.cancel();
                    }
                } else if ui
                    .button(if self.expanded {
                        "返回选卡"
                    } else {
                        "对比详情"
                    })
                    .clicked()
                {
                    self.expanded = !self.expanded;
                }
                if ui.button("清空本轮").clicked() {
                    self.ids.clear();
                    self.cancel();
                }
                if self.has_mage_candidate(app.cards()) && ui.button("试算大法师").clicked() {
                    trial = true;
                }
            });
            if self.expanded {
                ui.scroll()
                    .fill()
                    .gap(6)
                    .children(|ui| self.summary(app, ui, h));
                return trial;
            }
            self.summary(app, ui, h);
        }
        let filter = Board {
            rarity: *rarity,
            query: self.picks.clone(),
            ..Default::default()
        };
        let mut rows = filter.rows(app, h);
        let mut order = by_pick_rate(&app.meta, app.band, h);
        if self.by_win {
            sort_rates(h, &mut order);
        }
        let positions = order
            .iter()
            .enumerate()
            .map(|(i, a)| (a.id, i))
            .collect::<std::collections::HashMap<_, _>>();
        rows.sort_by_key(|r| positions[&r.id]);
        if rows.is_empty() {
            ui.text("暂无匹配的海克斯").muted();
        }
        let muted = ui.theme().muted;
        ui.row().w_fill().p(5).gap(4).bg(muted).children(|ui| {
            ui.text("海克斯").w_fill().muted().text_size(12);
            for (label, width) in [("评级", 40), ("胜率", 56), ("选取率", 56), ("操作", 88)]
            {
                ui.text(label).w(width).muted().text_size(12);
            }
        });
        ui.key(
            (
                "simulation",
                h.id,
                app.band,
                *rarity,
                self.by_win,
                &filter.query,
            ),
            |ui| {
                ui.list(rows.len())
                    .row_height(38)
                    .fill()
                    .show(|ui, i| draw_row(ui, app, h, &rows[i], i, Some(self)));
            },
        );
        trial
    }
}

fn draw_row(
    ui: &mut Ui,
    app: &Dashboard,
    h: &ChampionMeta,
    r: &Row<'_>,
    i: usize,
    sim: Option<&mut Comparison>,
) {
    let t = ui.theme();
    let color = match (r.rarity, t.is_dark()) {
        (1, false) => Color::hex(0x7938bb),
        (1, true) => Color::hex(0xd8b4fe),
        (2, false) => Color::hex(0x955500),
        (2, true) => Color::hex(0xfbd16b),
        (3, _) => t.muted_foreground,
        _ => t.foreground,
    };
    ui.row()
        .w_fill()
        .h(38)
        .p(5)
        .gap(4)
        .items_center()
        .bg(if i % 2 == 0 {
            t.surface
        } else {
            t.surface.mix(t.muted, 0.48)
        })
        .hover(|s| s.bg(t.muted))
        .children(|ui| {
            card(ui, app, h, r.id, &r.name, color, 28);
            let grade = match r.tier {
                "S" => t.warning,
                "A" => t.success,
                "B" => t.accent,
                _ => t.muted_foreground,
            };
            ui.text(if sim.is_some() && r.low {
                "低样本"
            } else if r.tier.is_empty() {
                "—"
            } else {
                r.tier
            })
            .w(if sim.is_some() { 40 } else { 30 })
            .text_size(12)
            .text_color(grade)
            .font_bold();
            if sim.is_none() {
                ui.text(if r.rank > 0 {
                    format!("#{}", r.rank)
                } else {
                    "—".into()
                })
                .w(36)
                .text_size(13);
            }
            ui.text(rate(r.win)).w(56).text_size(13).font_bold();
            ui.text(rate(r.pick)).w(56).text_size(13);
            if let Some(c) = sim {
                if c.ids.contains(&r.id) {
                    if ui.button("已选 · 取消").w(88).primary().clicked() {
                        c.ids.retain(|id| *id != r.id);
                        c.cancel();
                    }
                } else if c.ids.len() == 4 && c.slot.is_none() {
                    ui.text("已选满").w(88).muted();
                } else if ui
                    .button(if c.slot.is_some() {
                        "换入"
                    } else {
                        "加入本轮"
                    })
                    .w(88)
                    .clicked()
                {
                    c.add(r.id);
                }
                return;
            }
            ui.text(if r.games == 0 {
                "—".into()
            } else if r.low {
                format!("{} 低样本", r.games)
            } else {
                games_label(r.games)
            })
            .w(57)
            .text_size(12)
            .muted()
            .truncate();
        });
}

#[test]
fn board_rank_filter_and_scroll() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    app.page = 0;
    app.hero_detail = true;
    app.meta.source = "aramkit".into();
    app.meta.patch_version = "16.24".into();
    let h = &mut app.meta.champions[0];
    h.games = 1000;
    let records = (1..=120)
        .rev()
        .map(|rank| KitAugment {
            id: 900000 + rank as i64,
            rank,
            games: rank as u64 + 20,
            win_rate: 50. + rank as f64 / 10.,
            pick_rate: rank as f64 / 10.,
            tier: if rank == 1 { "S" } else { "B" }.into(),
        })
        .collect::<Vec<_>>();
    h.augments = records
        .iter()
        .map(|r| AugmentMeta {
            id: r.id,
            games: r.games,
            win_rate: r.win_rate,
            low_sample: false,
        })
        .collect();
    let data = app
        .meta
        .kit
        .bands
        .entry("all".into())
        .or_default()
        .entry(h.id)
        .or_default();
    data.stages.insert(
        1,
        vec![KitAugment {
            rank: 1,
            win_rate: 75.,
            ..records[0].clone()
        }],
    );
    data.augments = records;
    let h = &app.meta.champions[0];
    let mut board = Board::default();
    let rows = board.rows(&app, h);
    assert_eq!((rows[0].tier, rows[0].rank, rows[119].rank), ("S", 1, 120));
    board.query = "900072".into();
    assert_eq!(board.rows(&app, h)[0].rank, 72);
    board.query.clear();
    board.stage = 1;
    let stage = board.rows(&app, h);
    assert_eq!(
        (stage[0].id, stage[0].rank, stage[0].win),
        (900120, 1, Some(75.))
    );
    let mut ctx = cpui::Context::new(palette(false));
    let mut buf = cpui::Offscreen::new(720., 760., 1.)?;
    let mut frame = |ctx: &mut cpui::Context| {
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut app);
        }
        ctx.accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let initial = frame(&mut ctx);
    assert!(initial.contains("900001") && !initial.contains("900120"));
    ctx.input.pointer = Some((440., 560.));
    ctx.input.scroll = 6000.;
    let end = frame(&mut ctx);
    assert!(end.contains("900120") && end.contains("#120"), "{end}");
    let r = ctx
        .accessibility()
        .nodes
        .iter()
        .find(|(_, n)| n.label().or(n.value()) == Some("选取率 ↓"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
    ctx.input.down = true;
    ctx.input.pressed = true;
    frame(&mut ctx);
    ctx.input.down = false;
    ctx.input.released = true;
    let sorted = frame(&mut ctx);
    assert!(sorted.find("900120").unwrap() < sorted.find("900119").unwrap());
    assert_eq!(app.comparison.board.sort, 2);
    Ok(())
}

pub(super) fn recommendation(p: &super::tactics::Pick) -> String {
    p.ranked_caption(true)
}
