#[path = "history_tags.rs"]
mod history_tags;

#[derive(Default)]
struct HistoryCards {
    expanded: Option<i64>,
    compare: Option<usize>,
}

fn neutral_colors(t: &cpui::Theme) -> (Color, Color) {
    (t.muted_foreground, t.border_strong)
}

#[test]
fn neutral_history_contrast() {
    fn luminance(c: Color) -> f32 {
        let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }
    for dark in [false, true] {
        let t = crate::skin::palette(dark);
        let (text, stripe) = neutral_colors(&t);
        let bg = luminance(t.muted);
        assert_ne!(text, stripe);
        for (color, minimum) in [(text, 4.5), (stripe, 3.0)] {
            assert_ne!(color, t.muted);
            let fg = luminance(color);
            assert!((fg.max(bg) + 0.05) / (fg.min(bg) + 0.05) >= minimum);
        }
    }
}

#[test]
fn only_explicit_neutral_results_have_labels() {
    use core_model::ParticipantResult::*;
    assert_eq!(neutral_result(Remake), Some("重开"));
    assert_eq!(neutral_result(Abort), Some("中止"));
    for result in [Unknown, Win, Loss] {
        assert_eq!(neutral_result(result), None);
    }
}

fn neutral_result(result: core_model::ParticipantResult) -> Option<&'static str> {
    match result {
        core_model::ParticipantResult::Remake => Some("重开"),
        core_model::ParticipantResult::Abort => Some("中止"),
        _ => None,
    }
}

fn history_result(records: &Records, m: &MatchRecord, q: &P) -> (Option<bool>, bool) {
    let result = records.result_of(q);
    let key = participant_key(q);
    if records.0.contains_key(&key) || records.page_result(&key).is_some() || core_model::is_arena_queue(m.queue_id) {
        return (result.counted_win(), result == core_model::ParticipantResult::Remake);
    }
    if m.participants.len() == 1 && m.archived_at == 0 && matches!(m.winning_team_id, 100 | 200)
        && matches!(q.team_id, 100 | 200) {
        return (core_model::compute_result(None, None, None, Some(m.winning_team_id == q.team_id)).counted_win(), false);
    }
    (records.outcome(m, q.team_id), false)
}

impl Dashboard {
    fn history_rank(&self, region: &str, id: &str) -> Option<String> {
        let live = self.live.as_ref().filter(|m| core_model::same_platform(&m.platform_id, &region))?;
        let snapshot = self
            .worker
            .as_ref()?
            .live_snapshot(&self.account, live, self.live_frame)?;
        rank_fields_text(self.worker.as_ref()?.live_rank_fields(live, id).as_ref(), snapshot.solo_rank(id))
    }

    fn history_portrait(&self, ui: &mut Ui, q: &P, size: i32) {
        self.icons
            .draft_portrait(ui, q.champion_id, &self.champion_name(q.champion_id), size);
    }

    fn history_items(&self, ui: &mut Ui, q: &P, size: i32) {
        ui.row().gap(2).children(|ui| {
            for &id in q.items.iter().filter(|&&id| id > 0) {
                self.asset_icon(ui, "item", id, size, Some(q.champion_id));
            }
        });
    }

    fn history_card(
        &self,
        ui: &mut Ui,
        records: &Records,
        m: &MatchRecord,
        q: &P,
        width: f32,
        marker: &str,
        expanded: bool,
        target: &mut Option<Hit>,
    ) -> bool {
        let t = ui.theme();
        let transformations = self.reconciled_track(m,q);
        let (outcome, remake) = history_result(records, m, q);
        let (neutral, stripe) = neutral_colors(&t);
        let (label, color) = match outcome {
            Some(true) => (Some("胜利"), Color::hex(0x428bff)),
            Some(false) => (Some("失败"), t.danger),
            None if remake => (Some("重开"), neutral),
            None => (neutral_result(records.result_of(q)), neutral),
        };
        let width = width.max(384.);
        let small = width < 580.;
        let roster = if width >= 720. { 196 } else if width >= 560. { 108 } else { 0 };
        let metrics_width = if width >= 955. { 164 } else if width >= 820. { 92 } else { 0 };
        let center = width as i32 - 186 - roster - metrics_width;
        let items = q.items.iter().filter(|&&id| id > 0).count() as i32 * 23;
        let tags = history_tags::tags(&records.0, m, q);
        let inline_width = center - items - 5;
        let stacked = !history_tags::fits_inline(&tags, inline_width);
        let (_, response) = ui
            .row()
            .w_fill()
            .items_center()
            .rounded(6)
            .gap(8)
            .p(6)
            .bg(if outcome.is_some() {
                color.alpha(0.22)
            } else {
                t.muted
            })
            .hover(|s| s.bg(t.muted))
            .children_with_response(|ui| {
                ui.column().w(4).h(74).rounded(2).bg(if outcome.is_none() { stripe } else { color }).children(|_| {});
                ui.column().w(96).gap(1).children(|ui| {
                    let title = label.map(str::to_owned)
                        .or_else(|| team_place(m, q.team_id).map(|n| format!("第 {n} 名")));
                    if let Some(title) = title {
                        ui.text(format!("{title} {marker}")).text_color(color).font_bold();
                    } else if !marker.is_empty() {
                        ui.text(marker.to_owned()).text_color(color).font_bold();
                    }
                    ui.text(match_mode(m)).text_size(12);
                    ui.text(start_label(records.start(m), true))
                        .muted()
                        .text_size(12);
                    ui.text(duration(m).trim_start_matches("时长 "))
                        .text_size(12);
                });
                ui.column().gap(3).children(|ui| {
                    ui.row().gap(5).items_center().children(|ui| {
                        self.history_portrait(ui, q, 38);
                        if !q.spells.is_empty() {
                            ui.column().gap(2).children(|ui| {
                                for &spell in &q.spells {
                                    self.icon(ui, "spell", spell, 18);
                                }
                            });
                        }
                        ui.column().gap(1).children(|ui| {
                            ui.text(records.score(q)).font_bold();
                            ui.text(records.kda_label(q)).text_size(12);
                        });
                        if !small {
                            ui.column().gap(1).children(|ui| {
                                if let Some(pct) = records.participation_pct(m, q) {
                                    ui.text(format!("参团 {pct:.0}%"))
                                        .text_size(12);
                                } else {
                                    ui.text(self.champion_name(q.champion_id)).text_size(12);
                                }
                                records.draw_conversion(ui, q, 0);
                            });
                        }
                    });
                    ui.row().gap(5).items_center().children(|ui| {
                        self.history_items(ui, q, 21);
                        if !stacked {
                            history_tags::draw(ui, &tags, inline_width);
                        }
                    });
                    if stacked {
                        history_tags::draw(ui, &tags, center);
                    }
                    if transformations.is_some() || !small && q.augments.iter().any(|&a| a > 0) {
                        ui.row().gap(3).children(|ui| {
                            for &a in q.augments.iter().filter(|&&a| a > 0) {
                                let path = transformations.as_ref().and_then(|r| r.chain_for(a))
                                    .map(|c|format!("{}\n{}",self.transform_name(a),self.transform_path(&c.steps)));
                                self.icon_with_path(0,ui,"augment",a,18,Some(q.champion_id),path);
                            }
                            if let Some(r) = &transformations {
                                ui.text("质变").text_size(12).font_semibold().tooltip(&self.transform_summary(r));
                            }
                        });
                    }
                });
                if metrics_width > 0 {
                    ui.spacer();
                    let metrics: [(&str, &str, Amount); 3] = [
                        ("伤害", "totalDamageDealtToChampions", |q| {
                            q.total_damage_dealt_to_champions
                        }),
                        ("承伤", "totalDamageTaken", |q| q.total_damage_taken),
                        ("金币", "goldEarned", |q| q.gold_earned),
                    ];
                    ui.column().gap(3).children(|ui| {
                        for (label, key, get) in metrics {
                            if let Some(n) = records.value(q, key, get(q)) {
                                ui.row().items_center().gap(4).children(|ui| {
                                    ui.text(label).text_size(12).muted();
                                    ui.text(format!("{n:.0}")).w(49).text_size(12);
                                    if metrics_width > 100 && m.participants.len() > 1 {
                                        track(ui, n, records.peak(m, key, get), color);
                                    }
                                });
                            }
                        }
                    });
                }
                ui.spacer();
                if !standard_sides(m) && roster > 0 {
                    let mut groups = std::collections::BTreeMap::new();
                    for p in &m.participants {
                        groups.entry(p.team_id).or_insert_with(Vec::new).push(p);
                    }
                    ui.flow().w(roster).gap(4).children(|ui| {
                        for (team, players) in groups {
                            ui.row().items_center().gap(2).children(|ui| {
                                ui.text(format!("队{team}")).text_size(11);
                                for p in players {
                                    let (_, person) = ui.row().children_with_response(|ui| {
                                        self.history_portrait(ui, p, 14);
                                    });
                                    if person.clicked() { *target = participant_hit(m, p); }
                                }
                            });
                        }
                    });
                } else if roster == 196 {
                    for team in [100, 200] {
                        ui.column().w(90).gap(0).children(|ui| {
                            for p in m.participants.iter().filter(|p| p.team_id == team) {
                                let (_, person) = ui.row().items_center().gap(3).children_with_response(|ui| {
                                    self.history_portrait(ui, p, 16);
                                    let label = if history_visible(m, p) {
                                        name(p)
                                    } else {
                                        self.champion_name(p.champion_id)
                                    };
                                    let base =
                                        label.split_once('#').map_or(label.as_str(), |r| r.0);
                                    let mut short = base.chars().take(5).collect::<String>();
                                    if short.len() < base.len() {
                                        short.push('…');
                                    }
                                    let c = if p.puuid == q.puuid {
                                        t.accent
                                    } else {
                                        t.foreground
                                    };
                                    ui.text(short)
                                        .text_color(c)
                                        .text_size(11)
                                        .line_height(16)
                                        .tooltip(label);
                                });
                                if person.clicked() { *target = participant_hit(m, p); }
                            }
                        });
                    }
                } else if roster == 108 {
                    ui.column().gap(2).children(|ui| {
                        for team in [100, 200] {
                            ui.row().gap(2).children(|ui| {
                                for p in m.participants.iter().filter(|p| p.team_id == team) {
                                    let (_, person) = ui.row().children_with_response(|ui| {
                                        self.history_portrait(ui, p, 18);
                                    });
                                    if person.clicked() { *target = participant_hit(m, p); }
                                }
                            });
                        }
                    });
                }
                ui.text(if expanded { "收起" } else { "展开" })
                    .text_size(12);
            });
        target.is_none() && response.clicked()
    }

    fn history_breakdown(
        &self,
        ui: &mut Ui,
        records: &Records,
        m: &MatchRecord,
        focus: usize,
        compare: &mut Option<usize>,
        width: f32,
        local: bool,
        target: &mut Option<Hit>,
    ) -> bool {
        let t = ui.theme();
        let mut open = false;
        if !local && m.participants.len() == 1 {
            let p = &m.participants[focus];
            ui.flow()
                .w_fill()
                .gap(12)
                .p(10)
                .rounded(6)
                .bg(t.surface)
                .children(|ui| {
                    ui.text(self.champion_name(p.champion_id)).font_bold();
                    for (label, v) in [
                        ("等级", p.champion_level),
                        ("金币", p.gold_earned),
                        ("英雄伤害", p.total_damage_dealt_to_champions),
                        ("承伤", p.total_damage_taken),
                        ("治疗", p.total_heal),
                        ("控制秒数", p.time_ccing_others),
                    ] {
                        if v > 0 {
                            ui.text(format!("{label} {v}")).text_size(13);
                        }
                    }
                    for &a in p.augments.iter().filter(|&&a| a > 0) {
                        self.asset_icon(ui, "augment", a, 20, Some(p.champion_id));
                    }
                });
            self.transform_rows(ui,m,p);
            return ui.button("完整复盘").clicked();
        }
        ui.column()
            .w_fill()
            .p(5)
            .gap(2)
            .bg(t.surface)
            .rounded(6)
            .children(|ui| {
                let index = compare
                    .filter(|&i| i < m.participants.len())
                    .unwrap_or(focus);
                let p = &m.participants[index];
                let side = width >= 820.;
                let stacked = width < 1020.;
                let panel = if stacked { 186 } else { 358 };
                let table = width - if side { panel as f32 + 24. } else { 12. };
                let kp = table >= 570.;
                let items = table >= 570.
                    && m.participants.iter().any(|q| q.items.iter().any(|&id| id > 0));
                let taken = table >= 410.;
                let gold = table >= 485.;
                let metric = ((table - 218. - if kp { 52. } else { 0. }
                    - if items { 144. } else { 0. }) / (1 + taken as i32 + gold as i32) as f32) as i32;
                ui.row().w_fill().items_center().gap(5).children(|ui| {
                    self.history_portrait(ui, p, 24);
                    ui.text(self.champion_name(p.champion_id)).font_bold();
                    if side {
                        ui.text("队均对比").muted();
                    } else if ui.button("队均对比").clicked() {
                        ui.open_dialog("history-radar");
                    }
                    ui.spacer();
                    open = ui.button("完整复盘").clicked();
                });
                if !side {
                    ui.dialog("history-radar").title(self.champion_name(p.champion_id).as_str()).children(|ui| {
                        history_radar(ui, records, m, index, false);
                        if ui.button("关闭").clicked() {
                            ui.close_dialog("history-radar");
                        }
                    });
                }
                ui.row().gap(10).w_fill().children(|ui| {
                    ui.column().w_fill().gap(2).children(|ui| {
                        let mut teams = Vec::new();
                        for p in &m.participants {
                            if !teams.contains(&p.team_id) {
                                teams.push(p.team_id);
                            }
                        }
                        let damage_peak = records.peak(m, "totalDamageDealtToChampions", |q| q.total_damage_dealt_to_champions);
                        let taken_peak = records.peak(m, "totalDamageTaken", |q| q.total_damage_taken);
                        let gold_peak = records.peak(m, "goldEarned", |q| q.gold_earned);
                        for team in teams {
                            let color = match team {
                                100 => Color::hex(0x428bff),
                                200 => t.danger,
                                _ => t.accent,
                            };
                            ui.row().w_fill().gap(5).children(|ui| {
                                let label = match team {
                                    100 => "蓝队".into(),
                                    200 => "红队".into(),
                                    _ => format!("队伍 {team}"),
                                };
                                ui.text(label).text_color(color).w(122).font_bold();
                                ui.text("K / D / A").w(66).muted().text_size(12);
                                if kp {
                                    ui.text("参团").w(47).muted().text_size(12);
                                }
                                ui.text("伤害").w(metric).muted().text_size(12);
                                if taken {
                                    ui.text("承伤").w(metric).muted().text_size(12);
                                }
                                if gold {
                                    ui.text("金币").w(metric).muted().text_size(12);
                                }
                                if items {
                                    ui.text("装备").muted().text_size(12);
                                }
                            });
                            for (i, q) in m
                                .participants
                                .iter()
                                .enumerate()
                                .filter(|(_, q)| q.team_id == team)
                            {
                                let (_, r) = ui
                                    .row()
                                    .w_fill()
                                    .gap(5)
                                    .items_center()
                                    .rounded(4)
                                    .bg(outcome_bg(&t, records.outcome(m, team), i == index))
                                    .hover(|s| s.bg(t.muted))
                                    .children_with_response(|ui| {
                                        let (_, person) = ui.row().w(122).gap(2).items_center().children_with_response(|ui| {
                                            self.history_portrait(ui, q, 23);
                                            let label = if history_visible(m, q) {
                                                name(q)
                                            } else {
                                                self.champion_name(q.champion_id)
                                            };
                                            ui.text(label.chars().take(7).collect::<String>())
                                                .text_size(12)
                                                .tooltip(label);
                                        });
                                        if person.clicked() { *target = participant_hit(m, q); }
                                        ui.text(records.score(q)).w(66).text_size(12);
                                        if kp {
                                            ui.text(records.participation(m, q)).w(47).text_size(12);
                                        }
                                        for (key, n, show, peak) in [
                                            (
                                                "totalDamageDealtToChampions",
                                                q.total_damage_dealt_to_champions,
                                                true,
                                                damage_peak,
                                            ),
                                            ("totalDamageTaken", q.total_damage_taken, taken, taken_peak),
                                            ("goldEarned", q.gold_earned, gold, gold_peak),
                                        ] {
                                            if show {
                                                let value = records.value(q, key, n);
                                                ui.row().w(metric).gap(3).items_center().children(|ui| {
                                                    ui.text(value.map_or("—".into(), |v| format!("{v:.0}"))).w(46).text_size(12);
                                                    if metric >= 114 && let Some(v) = value {
                                                        track(ui, v, peak, color);
                                                    }
                                                });
                                            }
                                        }
                                        if items {
                                            self.history_items(
                                                ui,
                                                q,
                                                18,
                                            );
                                        }
                                    });
                                if target.is_none() && r.clicked() {
                                    *compare = Some(i);
                                }
                            }
                        }
                    });
                    if side {
                        ui.column().w(panel).gap(5).children(|ui| {
                            history_radar(ui, records, m, index, stacked);
                            if stacked { return; }
                            ui.row().items_center().gap(2).children(|ui| {
                                for &spell in &p.spells {
                                    self.icon(ui, "spell", spell, 22);
                                }
                                for &id in p.augments.iter().filter(|&&id| id > 0) {
                                    self.asset_icon(ui, "augment", id, 22, Some(p.champion_id));
                                }
                            });
                            self.history_items(ui, p, 28);
                        });
                    }
                });
                self.transform_rows(ui,m,p);
            });
        open
    }
}

fn history_radar(ui: &mut Ui, records: &Records, m: &MatchRecord, index: usize, stacked: bool) {
    let team = m.participants[index].team_id;
    let values: Vec<_> = m
        .participants
        .iter()
        .map(|q| {
            let row = records.0.get(&participant_key(q));
            let cs = row
                .and_then(|r| Some(r.get("totalMinionsKilled")? + r.get("neutralMinionsKilled")?));
            let kp = records.participation_pct(m, q);
            [
                records.value(
                    q,
                    "totalDamageDealtToChampions",
                    q.total_damage_dealt_to_champions,
                ),
                records.value(q, "totalDamageTaken", q.total_damage_taken),
                records.value(q, "goldEarned", q.gold_earned),
                cs,
                records.ratio(q),
                kp,
                records.value(q, "totalHeal", q.total_heal),
            ]
        })
        .collect();
    let mut axes = vec![];
    for (i, label) in ["伤害", "承伤", "金币", "补刀", "KDA", "参团%", "治疗"]
        .into_iter()
        .enumerate()
    {
        let Some(v) = values[index][i] else { continue };
        let Some(avg) = mean(
            values
                .iter()
                .zip(&m.participants)
                .filter(|(_, q)| q.team_id == team)
                .filter_map(|(row, _)| row[i]),
        ) else {
            continue;
        };
        let max = values.iter().filter_map(|row| row[i]).fold(0., f64::max);
        if max > 0. {
            axes.push((label, v, avg, max));
        }
    }
    let t = ui.theme();
    (if stacked { ui.column() } else { ui.row() }).items_center().gap(6).children(|ui| {
        if axes.len() >= 3 {
            ui.canvas(176, 160).paint(|p| {
                let n = axes.len();
                let point = |i: usize, r: f32| {
                    let angle = std::f32::consts::TAU * i as f32 / n as f32;
                    (88. + angle.sin() * r, 80. - angle.cos() * r)
                };
                for (i, axis) in axes.iter().enumerate() {
                    p.line(point(i, 0.), point(i, 58.), 1., t.border);
                    for r in [14., 29., 43., 58.] {
                        p.line(point(i, r), point(i + 1, r), 1., t.border);
                    }
                    let (x, y) = point(i, 71.);
                    let font = cpui::Font::new(cpui::FontKind::Ui, 11.);
                    p.text(
                        font,
                        (x - p.measure(font, axis.0) / 2., y - 6.),
                        axis.0,
                        t.foreground,
                    );
                }
                for (player, c) in [(false, t.accent), (true, t.danger)] {
                    let at = |i: usize| {
                        let (_, v, avg, max) = axes[i % n];
                        point(i, 58. * (if player { v / max } else { avg / max }) as f32)
                    };
                    let mut path = cpui::Path::default();
                    path.move_to(at(0).0, at(0).1);
                    for i in 0..n {
                        let next = at(i + 1);
                        path.line_to(next.0, next.1);
                        p.line(at(i), next, 1.6, c);
                    }
                    path.close();
                    p.fill_path(&path, cpui::FillRule::NonZero, c.alpha(0.14));
                }
            });
        }
        ui.column().gap(1).children(|ui| {
            ui.row().gap(4).children(|ui| {
                ui.text("指标").w(48).muted().text_size(12);
                ui.text("玩家").w(56).text_color(t.danger).text_size(12);
                ui.text("队均").text_color(t.accent).text_size(12);
            });
            for &(label, v, avg, _) in &axes {
                let fmt = |x: f64| {
                    if label == "KDA" {
                        format!("{x:.2}")
                    } else {
                        format!("{x:.0}")
                    }
                };
                ui.row().gap(4).children(|ui| {
                    ui.text(label).w(48).text_size(12);
                    ui.text(fmt(v)).w(56).text_size(12);
                    ui.text(fmt(avg)).text_size(12);
                });
            }
        });
    });
}

impl Dashboard {
    fn history_summary(
        &self,
        ui: &mut Ui,
        records: &Records,
        page: &[(&P, Option<bool>)],
    ) -> Option<String> {
        let mut filter = None;
        let t = ui.theme();
        let mut groups = std::collections::BTreeMap::new();
        for &(p, outcome) in page {
            groups
                .entry(p.champion_id)
                .or_insert_with(Vec::new)
                .push((p, outcome));
        }
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
        let avg = |key: &str, get: fn(&P) -> i64| {
            mean(
                page.iter()
                    .filter_map(|(p, _)| records.value(p, key, get(p))),
            )
        };
        ui.column()
            .w_fill()
            .p(10)
            .gap(4)
            .rounded(6)
            .bg(t.surface)
            .children(|ui| {
                ui.text(format!("本页概览 · {} 场", page.len())).font_bold();
                for (label, n, precision) in [
                    (
                        "平均 KDA",
                        mean(page.iter().filter_map(|(p, _)| records.ratio(p))),
                        2,
                    ),
                    (
                        "场均伤害",
                        avg("totalDamageDealtToChampions", |p| {
                            p.total_damage_dealt_to_champions
                        }),
                        0,
                    ),
                    (
                        "场均承伤",
                        avg("totalDamageTaken", |p| p.total_damage_taken),
                        0,
                    ),
                    ("场均金币", avg("goldEarned", |p| p.gold_earned), 0),
                    ("场均治疗", avg("totalHeal", |p| p.total_heal), 0),
                ] {
                    if let Some(n) = n.filter(|v| *v > 0.) {
                        ui.row().w_fill().children(|ui| {
                            ui.text(label).muted().text_size(13);
                            ui.spacer();
                            ui.text(format!("{n:.precision$}"))
                                .font_semibold()
                                .text_size(13);
                        });
                    }
                }
            });
        ui.column()
            .w_fill()
            .p(10)
            .gap(4)
            .rounded(6)
            .bg(t.surface)
            .children(|ui| {
                ui.text("英雄战绩").font_bold();
                for (id, group) in groups {
                    let name = self.champion_name(id);
                    let rate = mean(
                        group
                            .iter()
                            .filter_map(|(_, w)| w.map(|w| if w { 100. } else { 0. })),
                    );
                    let kda = mean(group.iter().filter_map(|(p, _)| records.ratio(p)));
                    if ui
                        .row()
                        .w_fill()
                        .gap(6)
                        .items_center()
                        .hover(|s| s.bg(t.muted))
                        .children_with_response(|ui| {
                            self.history_portrait(ui, group[0].0, 32);
                            ui.column().gap(0).children(|ui| {
                                ui.text(&name).font_semibold().text_size(13);
                                ui.text(format!(
                                    "{} 场{}",
                                    group.len(),
                                    rate.map_or(String::new(), |r| format!(" · {r:.0}%"))
                                ))
                                .muted()
                                .text_size(11);
                            });
                            ui.spacer();
                            if let Some(k) = kda {
                                ui.text(format!("{k:.2} KDA")).text_size(12);
                            }
                        })
                        .1
                        .clicked()
                    {
                        filter = Some(name);
                    }
                }
            });
        filter
    }
}

#[derive(Default)]
struct RemoteHistory {
    saved_icon: Option<i64>,
    owner: (String, String),
    filters: HistoryFilters,
    filters_open: bool,
    advance: bool,
    compare: Option<usize>,
    compared_id: Option<String>,
    size: usize,
    offset: f32,
}

impl Dashboard {
    fn remote_history_panel(&mut self, ui: &mut Ui, h: &Hit, header: Option<lookup::Header>) {
        let fields = self.players.lookup.history.as_mut().and_then(lookup::History::rank_fields).cloned().unwrap_or_default();
        let mut state = std::mem::take(&mut self.players.home.remote);
        let owner = (h.region.clone(), h.id.clone());
        let width = ui.available_width();
        let wide = width >= 700.;
        if state.owner != owner {
            let saved_icon = self.db.get_player(&profile_key(&h.region, &h.id)).ok().flatten()
                .or_else(|| {
                    if self.games.iter().any(|m| !core_model::same_platform(&m.platform_id, &h.region)
                        && m.participants.iter().any(|p| p.puuid == h.id)) {
                        return None;
                    }
                    self.db.get_player(&h.id).ok().flatten()
                })
                .map(|p| p.profile_icon_id).filter(|&id| id > 0);
            state = RemoteHistory {
                saved_icon,
                owner,
                size: if wide { 20 } else { 5 },
                ..Default::default()
            };
        }
        let l = &self.players.lookup;
        let mut requests = Vec::new();
        let mut offset = l.offset;
        let mut player_target = None;
        let mut expanded = l.expanded;
        let mut review = None;
        let mut restore = self.players.home.restore;
        let empty = std::cell::RefCell::new(Details::new());
        let records = Records::new(l.history.as_ref().map_or_else(|| empty.borrow(), lookup::History::stats));
        let mut heroes = std::collections::BTreeSet::new();
        let mut modes = history_modes();
        let mut days = std::collections::BTreeSet::new();
        let allowed = self.review_region().as_deref() == Some(&platform_code(&h.region));
        let mut reviews = self.players.reviews.borrow_mut();
        if allowed {
            reviews.read(self, &h.region);
        }
        if !allowed || reviews.failed {
            state.filters.stars = false;
        }
        let mut rows = Vec::new();
        for (i, m) in l.records.iter().enumerate() {
            let Some(j) = m.participants.iter().position(|q| q.puuid == h.id) else {
                continue;
            };
            let q = &m.participants[j];
            let hero = self.champion_name(q.champion_id);
            let mode = match_mode(m);
            let (outcome, remake) = history_result(&records, m, q);
            let date = start_label(records.start(m), false);
            if let Some(day) = date.get(..10) {
                days.insert(day.to_string());
            }
            let f = &state.filters;
            let starred = allowed && reviews.saved.get(&m.game_id).is_some_and(|r| r.starred)
                && m.participants.iter().any(|p| p.puuid == self.account && history_visible(m, p));
            let candidate = f.accepts_day(&date)
                && (f.hero.is_empty() || f.hero == hero)
                && (f.mode.is_empty() || f.mode == mode);
            if candidate && (!f.stars || starred) && f.accepts_result(outcome, remake, records.result_of(q) == core_model::ParticipantResult::Abort) {
                rows.push((i, j, q, outcome));
            }
            if candidate && (f.result != 0 && outcome.is_none() && !remake || f.stars && reviews.saved.get(&m.game_id).is_some_and(|r| r.starred))
                && m.participants.len() == 1 && l.history.as_ref().is_some_and(|job| job.needs_detail(m.game_id)) {
                requests.push(m.game_id);
            }
            heroes.insert(hero);
            modes.insert(mode);
        }
        let options = |title: &str, values: std::collections::BTreeSet<String>| {
            std::iter::once((String::new(), title.to_string()))
                .chain(values.into_iter().map(|s| (s.clone(), s)))
                .collect::<Vec<_>>()
        };
        drop(reviews);
        let mut days = options("全部日期", days);
        days[1..].reverse();
        let data = HistoryData {
            days, heroes: options("全部英雄", heroes), modes: options("全部模式", modes),
            ..Default::default()
        };
        let before = (state.filters.clone(), state.size);
        let more = l.history.as_ref().is_some_and(|job| !job.ended());
        let ready = more && l.message.is_empty() && l.retry_after.is_none()
            && !l.history.as_ref().unwrap().pending()
            && self.worker.as_ref().is_none_or(|w| w.search_cooldown_secs() == 0);
        if state.advance && rows.len() > offset + state.size {
            offset += state.size;
            state.advance = false;
        }
        if !more {
            state.advance = false;
        }
        offset = offset.min(rows.len().saturating_sub(1) / state.size * state.size);
        let content = if wide { width - 272. } else { width - 12. };
        let navigation = |ui: &mut Ui, state: &mut RemoteHistory, offset: &mut usize| {
            ui.row().items_center().gap(4).children(|ui| {
                if wide {
                    ui.select(
                        &mut state.size,
                        &[(5, "5 项"), (10, "10 项"), (20, "20 项"), (50, "50 项")],
                    )
                    .w(94);
                }
                if ui.button("上一组").disabled(*offset == 0).clicked() {
                    state.advance = false;
                    *offset = offset.saturating_sub(state.size);
                }
                if ui
                    .button("下一组")
                    .disabled(*offset + state.size >= rows.len() && !ready)
                    .clicked()
                {
                    if *offset + state.size < rows.len() {
                        *offset += state.size;
                    } else {
                        state.advance = true;
                    }
                }
            });
        };
        let icon = history_icon(&self.db, &h.region, &h.id, state.saved_icon,
            header.as_ref().and_then(|r| r.icon).or_else(|| h.online.as_ref()?.profile_icon_id), !self.games.iter().any(|m|
                !core_model::same_platform(&m.platform_id, &h.region)
                && m.participants.iter().any(|p| p.puuid == h.id)));
        state.saved_icon = icon;
        let identity = |ui: &mut Ui| {
            ui.row().items_center().gap(8).children(|ui| {
                if let Some(icon) = icon {
                    self.icons.profile_icon(ui, icon, 42);
                }
                ui.column().gap(2).children(|ui| {
                    if wide { ui.text(&h.label).font_bold(); }
                    if let Some(profile) = &h.online {
                        if let Some(level) = profile.level.filter(|&n| n > 0) {
                            ui.text(format!("{level} 级")).text_size(12);
                        }
                        if profile.private == Some(true) { ui.text("战绩已隐藏").muted(); }
                    }
                    if let Some(rank) = header.as_ref().and_then(|r| rank_fields_text(fields[0].as_ref(), r.solo.clone()))
                        .or_else(|| self.history_rank(&h.region, &h.id)) {
                        ui.text(format!("单 / 双排  {rank}")).text_size(12);
                    }
                    if let Some(rank) = header.as_ref().and_then(|r| rank_fields_text(fields[1].as_ref(), r.flex.clone())) {
                        ui.text(format!("灵活组排  {rank}")).text_size(12);
                    }
                });
            });
        };
        if !wide {
            if header.is_some() || icon.is_some() || h.online.is_some() { identity(ui); }
            self.history_filter_controls(ui, &mut state.filters, &mut state.filters_open, &data, allowed);
            navigation(ui, &mut state, &mut offset);
        }
        ui.row().fill().gap(10).children(|ui| {
            if wide {
                ui.scroll().w(248).h_fill().gap(6).children(|ui| {
                    identity(ui);
                    self.history_filter_controls(ui, &mut state.filters, &mut state.filters_open, &data, allowed);
                    navigation(ui, &mut state, &mut offset);
                    if !rows.is_empty() {
                        let (wins, known) = rows
                            .iter()
                            .filter_map(|r| r.3)
                            .fold((0, 0), |(w, n), v| (w + usize::from(v), n + 1));
                        if known > 0 {
                            ui.text(format!(
                                "胜率 {:.0}% · {wins} 胜 {} 负",
                                wins as f64 * 100. / known as f64,
                                known - wins
                            ))
                            .font_semibold();
                        }
                        let page_no = offset / state.size + 1;
                        ui.text(if more {
                            format!("第 {page_no} 页 · 已加载 {} 场", rows.len())
                        } else {
                            format!("第 {page_no} / {} 页 · {} 场", rows.len().div_ceil(state.size), rows.len())
                        })
                        .muted();
                        let page: Vec<_> = rows
                            .iter()
                            .skip(offset)
                            .take(state.size)
                            .map(|r| (r.2, r.3))
                            .collect();
                        if let Some(hero) = self.history_summary(ui, &records, &page) {
                            state.filters.hero = if state.filters.hero == hero { String::new() } else { hero };
                        }
                    }
                });
            }
            if before.0 != state.filters || before.1 != state.size {
                state.advance = false;
                offset = 0;
                restore = true;
                state.offset = 0.;
            }
            if offset >= rows.len() {
                offset = rows.len().saturating_sub(1) / state.size * state.size;
            }
            if offset != l.offset {
                restore = true;
                state.offset = 0.;
            }
            let (_, area) = ui.scroll().both_axes().fill().children_with_response(|ui| {
                ui.column()
                    .w(content.max(384.) as i32)
                    .gap(5)
                    .children(|ui| {
                        if rows.is_empty() {
                            ui.heading(if !more {
                                "没有符合筛选的战绩"
                            } else if l.message.is_empty() || l.retry_after.is_some()
                                || l.history.as_ref().is_some_and(|job| job.pending()) {
                                "正在筛选…"
                            } else {
                                "已加载的战绩中暂无匹配"
                            });
                        }
                        for &(i, j, q, _) in rows.iter().skip(offset).take(state.size) {
                            let m = &l.records[i];
                            if m.participants.len() == 1 && l.history.as_ref().is_some_and(|job| job.needs_detail(m.game_id)) {
                                requests.push(m.game_id);
                            }
                            if self.history_card(
                                ui,
                                &records,
                                m,
                                q,
                                content,
                                "",
                                expanded == Some(i),
                                &mut player_target,
                            ) {
                                expanded = (expanded != Some(i)).then_some(i);
                                state.compare = None;
                                state.compared_id = None;
                            }
                            if expanded == Some(i) {
                                state.compare = state.compared_id.as_ref().and_then(|id|
                                    m.participants.iter().position(|p| &p.puuid == id));
                                if self.history_breakdown(
                                    ui,
                                    &records,
                                    m,
                                    j,
                                    &mut state.compare,
                                    content,
                                    false,
                                    &mut player_target,
                                ) {
                                    review = Some((crate::platform_code(&m.platform_id), m.game_id));
                                }
                                state.compared_id = state.compare.map(|k| m.participants[k].puuid.clone());
                            }
                        }
                    });
            });
            if restore {
                ui.set_scroll_offset(&area, state.offset);
            } else {
                state.offset = ui.scroll_offset(&area);
            }
        });
        drop(records);
        self.players.home.restore = false;
        let changed = before.0 != state.filters || before.1 != state.size;
        let fill = state.advance || rows.len() < offset + state.size;
        self.players.home.remote = state;
        if changed {
            requests.clear();
            self.players.lookup.cancel_queue();
        } else if fill && ready {
            let l = &mut self.players.lookup;
            if let Err(e) = l.history.as_mut().unwrap().more() {
                l.history_error(e);
            }
        }
        if let Some(job) = &mut self.players.lookup.history {
            requests.sort_unstable();
            requests.dedup();
            for id in requests {
                if let Err(e) = job.expand(id) {
                    self.players.lookup.detail_errors.insert(id, lookup_error(e));
                }
            }
        }
        self.players.lookup.expanded = expanded;
        self.players.lookup.offset = offset;
        if let Some(hit) = player_target { self.open_hit(hit); }
        if let Some(key) = review {
            self.show_game(key, h.id.clone(), true);
        }
    }
}
