use league_bridge::{LiveSeat, SeatIdentity};
#[derive(Clone, Copy)]
struct LiveGame<'a> {
    game: &'a MatchRecord,
    temporary: Option<&'a Details>,
}
fn merged_games<'a>(
    live: &MatchRecord,
    saved: &'a [MatchRecord],
    snapshot: &'a league_bridge::LiveSnapshot,
) -> Vec<LiveGame<'a>> {
    let mut seen = std::collections::HashSet::new();
    let mut games: Vec<_> = saved
        .iter()
        .map(|game| LiveGame {
            game,
            temporary: None,
        })
        .chain(snapshot.games.iter().map(|g| LiveGame {
            game: &g.0,
            temporary: Some(&g.1),
        }))
        .filter(|row| {
            let g = row.game;
            g.platform_id == live.platform_id
                && !g.platform_id.eq_ignore_ascii_case("DEMO")
                && !g.source.eq_ignore_ascii_case("demo")
                && g.game_id > 0
                && g.game_creation > 0
                && g.game_id != live.game_id
                && (live.game_creation <= 0 || g.game_creation < live.game_creation)
                && seen.insert(g.game_id)
        })
        .collect();
    games.sort_unstable_by_key(|r| std::cmp::Reverse((r.game.game_creation, r.game.game_id)));
    games
}
fn history_stats(
    hist: &[(LiveGame<'_>, &P)],
    archive: &Records<'_>,
) -> std::cell::RefCell<Details> {
    let mut summary = Details::new();
    for (row, q) in hist {
        let key = participant_key(q);
        if let Some(stats) = row.temporary {
            summary.insert(key, stats.get(&q.puuid).cloned().unwrap_or_default());
        } else if let Some(stats) = archive.0.get(&key) {
            summary.insert(key, stats.clone());
        }
    }
    std::cell::RefCell::new(summary)
}
fn saved_target(saved: &[MatchRecord], row: LiveGame<'_>, id: &str) -> Option<usize> {
    if row.temporary.is_some() {
        return None;
    }
    saved.iter().position(|g| {
        g.platform_id == row.game.platform_id
            && g.game_id == row.game.game_id
            && history_player(g, id).is_some()
    })
}
fn history_player<'a>(game: &'a MatchRecord, id: &str) -> Option<&'a P> {
    let mut rows = game.participants.iter().filter(|p| p.puuid == id);
    let p = rows.next()?;
    (rows.next().is_none() && p.platform_id == game.platform_id && p.game_id == game.game_id)
        .then_some(p)
}
fn disclosed(m: &MatchRecord, p: &P) -> bool {
    let id = &p.puuid;
    !m.platform_id.trim().is_empty()
        && !m.platform_id.eq_ignore_ascii_case("DEMO")
        && (p.platform_id.is_empty() || p.platform_id == m.platform_id)
        && league_bridge::public_identity(id, &p.riot_name)
        && m.participants.iter().filter(|q| q.puuid == *id).count() == 1
}
fn known_team(p: &P) -> Option<i64> {
    (p.team_id > 0).then_some(p.team_id)
}
pub(super) fn my_player<'a>(live: &'a MatchRecord, id: &str) -> Option<&'a P> {
    live.participants
        .iter()
        .find(|p| p.puuid == id && disclosed(live, p))
}
fn rank_text(rank: league_bridge::SoloRank) -> String {
    use league_bridge::SoloRank::*;
    match rank {
        NotLoaded => "待同步".into(),
        Unknown => "信息未知".into(),
        Failed => "查询失败".into(),
        Unranked => "未定级".into(),
        Ranked { tier, division, lp } => {
            let tier = match tier.as_str() {
                "IRON" => "坚韧黑铁",
                "BRONZE" => "英勇黄铜",
                "SILVER" => "不屈白银",
                "GOLD" => "荣耀黄金",
                "PLATINUM" => "华贵铂金",
                "EMERALD" => "流光翡翠",
                "DIAMOND" => "璀璨钻石",
                "MASTER" => "超凡大师",
                "GRANDMASTER" => "傲世宗师",
                "CHALLENGER" => "最强王者",
                _ => return "信息未知".into(),
            };
            let grade = division.map(|d| format!(" {d}")).unwrap_or_default();
            format!("{tier}{grade} · {lp} 胜点")
        }
    }
}

fn complete_game_names(players: &[league_bridge::InGamePlayer]) -> bool {
    let mut names = std::collections::HashSet::new();
    players.len() == 10
        && players.iter().filter(|p| p.is_self).count() == 1
        && [100, 200]
            .iter()
            .all(|id| players.iter().filter(|p| p.team_id == *id).count() == 5)
        && players.iter().all(|p| {
            [&p.display_name, &p.champion_name]
                .iter()
                .all(|s| !s.trim().is_empty() && !s.contains(char::is_control))
                && names.insert(p.display_name.trim().to_lowercase())
        })
}

// Keep the game's display data entirely separate from client roster actions.
fn game_names_panel(
    ui: &mut Ui,
    players: &[league_bridge::InGamePlayer],
    columns: usize,
    width: i32,
) {
    ui.heading("游戏内公开名单");
    let mut teams = [100, 200];
    teams.sort_by_key(|id| !players.iter().any(|p| p.is_self && p.team_id == *id));
    for group in teams.chunks(columns) {
        ui.row().items_start().gap(12).children(|ui| {
            for &team in group {
                ui.card().w(width).p(14).gap(12).children(|ui| {
                    let own = team == teams[0];
                    ui.heading(if own { "我方" } else { "对手" });
                    let champ = (width / 3).min(175);
                    for p in players.iter().filter(|p| p.team_id == team) {
                        ui.row().gap(8).children(|ui| {
                            ui.text(&p.champion_name)
                                .w(champ)
                                .muted()
                                .truncate()
                                .tooltip(&p.champion_name);
                            if p.is_self {
                                ui.text("本人").font_bold();
                            }
                            ui.text(&p.display_name)
                                .w((width - champ - if p.is_self { 92 } else { 44 }).max(1))
                                .font_bold()
                                .truncate()
                                .tooltip(&p.display_name);
                        });
                    }
                });
            }
        });
    }
}

impl Dashboard {
    fn picks(&mut self, ui: &mut Ui, width: i32, current: Option<i64>, blocked: bool) {
        let mut ids = self.bench.clone();
        ids.extend(current);
        ids.retain(|i| *i > 0);
        ids.sort_unstable();
        ids.dedup();
        self.pinned = self.pinned.filter(|id| ids.contains(id));
        if ids.is_empty() || (self.bench.is_empty() && !self.tips.active) {
            return;
        }
        ui.heading("英雄比较");
        let mut requested_tip = None;
        let mut pin = self.pinned;
        let rows = self.band_rows();
        let stat = |id: i64| {
            rows.iter().find(|h| {
                h.id == id
                    && self.meta.patch_version != "演示"
                    && h.games >= 100
                    && h.win_rate.is_finite()
                    && (0.0..=100.).contains(&h.win_rate)
            })
        };
        ids.sort_by(|a, b| {
            stat(*b)
                .map(|h| h.win_rate)
                .partial_cmp(&stat(*a).map(|h| h.win_rate))
                .unwrap()
        });
        let best = stat(ids[0]).map(|h| h.win_rate);
        if best.is_none() {
            ui.text("暂无可比样本 · 请在英雄数据页同步或切换分段");
        } else {
            ui.text(format!("数据版本 {}", self.meta.patch_version))
                .muted();
        }
        let reference = pin.or(current).and_then(stat).map(|h| h.win_rate);
        if let Some(id) = pin {
            let accent = ui.theme().accent;
            let name = self.names("champion", &[id]);
            let (short, full) = bench::compact_name(&name);
            ui.text(format!("已固定 {short}"))
                .when_some(full, |el, text| el.tooltip(text))
                .text_color(accent);
        }
        if let Some(i) = ids
            .iter()
            .position(|&x| Some(x) == current && stat(x).is_some())
        {
            let id = ids.remove(i);
            ids.insert(0, id);
        }
        let columns = ((width + 10) / 292).max(1);
        let card_width = (width + 10) / columns - 10;
        for chunk in ids.chunks(columns as usize) {
            ui.row().items_start().gap(10).children(|ui| {
                for &id in chunk {
                    let t = ui.theme();
                    ui.column()
                        .bg(if Some(id) == current {
                            t.muted
                        } else {
                            t.surface
                        })
                        .rounded(8)
                        .w(card_width)
                        .p(8)
                        .gap(4)
                        .children(|ui| {
                            ui.row().gap(6).items_center().children(|ui| {
                                self.icon(ui, "champion", id, 36);
                                let name = self.names("champion", &[id]);
                                let (short, full) = bench::compact_name(&name);
                                ui.text(short)
                                    .font_bold()
                                    .when_some(full, |el, text| el.tooltip(text));
                                ui.text(if current == Some(id) {
                                    "当前"
                                } else {
                                    "备选"
                                });
                                if best.is_some() && stat(id).map(|h| h.win_rate) == best {
                                    ui.text("首选").text_color(t.accent);
                                }
                            });
                            if let Some(h) = stat(id) {
                                if let Some(rate) = reference
                                    && pin.or(current) != Some(id)
                                {
                                    ui.text(format!(
                                        "较{}英雄 {:+.2} 个百分点",
                                        if pin.is_some() { "固定" } else { "当前" },
                                        h.win_rate - rate
                                    ))
                                    .muted();
                                }
                                ui.text(format!(
                                    "胜率 {:.2}% · 选率 {:.2}%",
                                    h.win_rate, h.pick_rate
                                ));
                                let mut info = vec![format!("{} 场", h.games)];
                                if h.rank > 0 {
                                    info.push(format!("#{}", h.rank));
                                }
                                if !h.tier.is_empty() {
                                    info.push(h.tier.clone());
                                }
                                ui.text(info.join(" · ")).text_size(12).muted();
                                if !h.build.is_empty() {
                                    let build = h
                                        .build
                                        .iter()
                                        .take(2)
                                        .map(|&x| self.item_name(x))
                                        .collect::<Vec<_>>()
                                        .join(" → ");
                                    ui.text(&build)
                                        .w(card_width - 16)
                                        .truncate()
                                        .tooltip(&build);
                                }
                            } else {
                                ui.text(
                                    if rows.iter().any(|h| {
                                        h.id == id
                                            && h.games > 0
                                            && self.meta.patch_version != "演示"
                                    }) {
                                        "样本不足"
                                    } else {
                                        "暂无样本"
                                    },
                                )
                                .muted();
                            }
                            ui.row().gap(6).children(|ui| {
                                if ui
                                    .button(if self.pinned == Some(id) {
                                        "取消固定"
                                    } else {
                                        "应用内固定"
                                    })
                                    .clicked()
                                {
                                    pin = (self.pinned != Some(id)).then_some(id)
                                }
                                if !blocked
                                    && self.automation.bench_quick_swap
                                    && current != Some(id)
                                    && self.bench.contains(&id)
                                    && let Some(w) = &self.worker
                                    && ui.button("换入游戏").clicked()
                                {
                                    let _ = w.commands.send(Command::Swap(id));
                                }
                                if self.tips.active && ui.button("套路").ghost().clicked() {
                                    requested_tip = Some(id);
                                }
                            });
                        });
                }
            });
        }
        self.pinned = pin;
        if let Some(id) = requested_tip {
            self.open_tip(ui, id);
        }
    }
    fn live_card(
        &self,
        ui: &mut Ui,
        live: &MatchRecord,
        badges: &PrivacyBadges,
        seat: Option<&LiveSeat>,
        compact: bool,
        available: i32,
        p: &P,
        snapshot: &league_bridge::LiveSnapshot,
        archive: &Records<'_>,
        games: &[LiveGame<'_>],
        jump: &mut Option<(usize, String)>,
        public_player: &mut Option<P>,
    ) {
        let public = disclosed(live, p);
        let mine = seat.map_or(public && p.puuid == self.account, |s| {
            s.is_self && s.identity != SeatIdentity::Hidden
        });
        if public && self.worker.is_some() && ui.button("查询战绩").clicked() {
            *public_player = Some(p.clone());
        }
        // Portrait, rank and two gaps stay fixed. The player name takes the rest.
        let width = ui.available_width().min(510.);
        ui.row().items_start().gap(8).children(|ui| {
            if p.champion_id > 0 {
                self.icon(ui, "champion", p.champion_id, 42);
            }
            ui.column()
                .min_h(42)
                .w((width - 42. - 154. - 16.).max(116.))
                .gap(3)
                .children(|ui| {
                    if public {
                        let label = name(p);
                        ui.text(&label)
                            .w_fill()
                            .font_semibold()
                            .truncate()
                            .tooltip(&label);
                    } else if !compact {
                        match seat.map(|s| &s.identity) {
                            Some(SeatIdentity::DisplayOnly(label)) => {
                                ui.text(label)
                                    .w_fill()
                                    .font_bold()
                                    .truncate()
                                    .tooltip(label);
                            }
                            Some(SeatIdentity::Hidden) => {
                                ui.text("身份已隐藏").muted();
                            }
                            _ => {
                                ui.text("身份待确认").muted();
                            }
                        }
                    }
                    ui.row().items_center().gap(5).children(|ui| {
                        if p.champion_id > 0 {
                            ui.text(self.names("champion", &[p.champion_id])).muted();
                        } else {
                            ui.text("待选").muted();
                        }
                        if mine {
                            ui.badge("我").primary();
                        }
                    });
                });
            if public {
                ui.column().w(154).min_h(42).gap(3).children(|ui| {
                    let rank = rank_text(snapshot.solo_rank(&p.puuid));
                    let label = format!("单/双排 · {rank}");
                    if label.chars().count() > 12 {
                        ui.text("单/双排").muted();
                        ui.text(rank).font_semibold();
                    } else {
                        ui.text(label).muted();
                    }
                    badges.draw(ui, p);
                });
            }
        });
        if !public {
            return;
        }
        let hist: Vec<_> = games
            .iter()
            .copied()
            .filter_map(|row| Some((row, history_player(row.game, &p.puuid)?)))
            .take(self.automation.count)
            .collect();
        if !self.automation.history || self.account.is_empty() {
            return;
        }
        let Some(_) = hist.first() else {
            ui.text("暂无同区战绩").muted();
            return;
        };
        let h = hist.iter().map(|(_, q)| *q).collect::<Vec<_>>();
        let cache = history_stats(&hist, archive);
        let records = Records(cache.borrow());
        let (wr, k) = records.stats(&h);
        let wins = |rows: &[&P]| rows.iter().filter(|q| records.win(q).is_some()).count();
        let mut summary = vec![format!("近 {} 场", h.len())];
        let known = wins(&h);
        let scores = h.iter().filter(|q| records.ratio(q).is_some()).count();
        if known > 0 {
            summary.push(format!("胜率 {wr}（{known}）"));
        }
        if scores > 0 {
            summary.push(format!("KDA {k}（{scores}）"));
        }
        if known + scores == 0 {
            summary.push("结算不完整".into());
        }
        ui.text(summary.join(" · "));
        let streak = h
            .iter()
            .take_while(|q| records.win(q) == Some(true))
            .count();
        if streak >= 2 {
            ui.text(format!("{streak} 连胜")).font_semibold();
        }
        let mut pool = std::collections::BTreeMap::<i64, Vec<&P>>::new();
        for &q in &h {
            if q.champion_id > 0 {
                pool.entry(q.champion_id).or_default().push(q)
            }
        }
        let mut pool = pool.into_iter().collect::<Vec<_>>();
        pool.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
        for (id, v) in pool.iter().take(2) {
            let mut line = format!("常用 {} · {} 场", self.champion_name(*id), v.len());
            if wins(v) > 0 {
                line.push_str(&format!(" · 胜率 {}（{}）", records.stats(v).0, wins(v)));
            }
            ui.text(line).text_size(13).muted();
        }
        if let Some((saved, _)) = hist.iter().find(|(row, _)| row.temporary.is_none())
            && ui.button("玩家档案与战绩").clicked()
            && let Some(idx) = saved_target(&self.games, *saved, &p.puuid)
        {
            *jump = Some((idx, p.puuid.clone()))
        }
        let mut recent = |ui: &mut Ui| {
            for &(i, q) in hist.iter().take(3) {
                let outcome = match records.win(q) {
                    Some(true) => "胜",
                    Some(false) => "负",
                    None => "—",
                };
                let date = start_label(archive.start(i.game), true);
                let key = (
                    "live_result",
                    &self.account,
                    &live.platform_id,
                    live.game_id,
                    self.live_frame,
                    &p.puuid,
                    i.game.game_id,
                );
                let preview = self.automation.history && !self.account.is_empty();
                if preview && ui.is_dialog_open(key) {
                    self.result_sheet(ui, key, p, i.game, q, &date, outcome, &records);
                }
                let label = format!(
                    "#{} · {outcome} · {} · {}",
                    i.game.game_id,
                    self.names("champion", &[q.champion_id]),
                    records.score(q)
                );
                ui.row().items_center().gap(6).text_size(12).children(|ui| {
                    if preview && ui.button("预览").ghost().tooltip(&date).clicked() {
                        ui.open_dialog(key);
                    }
                    if i.temporary.is_some() {
                        ui.text(&label).muted().truncate().tooltip(&label);
                    } else if ui
                        .button(format!("复盘 {label}"))
                        .ghost()
                        .tooltip(format!("{date} {label}"))
                        .clicked()
                        && let Some(idx) = saved_target(&self.games, i, &p.puuid)
                    {
                        *jump = Some((idx, p.puuid.clone()))
                    }
                    if records.conversion(q).is_some() {
                        records.draw_conversion(ui, q, 0);
                    }
                });
            }
        };
        let relations = |ui: &mut Ui| {
            let mut heading = false;
            for other in live
                .participants
                .iter()
                .filter(|r| r.puuid != p.puuid && disclosed(live, r))
            {
                let mut ally = 0;
                let mut vs = 0;
                for &(i, q) in &hist {
                    if let Some(r) = history_player(i.game, &other.puuid)
                        && known_team(r).is_some()
                        && known_team(q).is_some()
                    {
                        if q.team_id == r.team_id {
                            ally += 1
                        } else {
                            vs += 1
                        }
                    }
                }
                if ally + vs > 0 {
                    if !heading {
                        ui.text("近期相遇").font_bold();
                        heading = true;
                    }
                    ui.row().items_center().gap(8).children(|ui| {
                        badges.draw(ui, other);
                        let relation = format!(
                            "{} {}",
                            match (ally, vs) {
                                (0, _) => format!("对手 {vs}"),
                                (_, 0) => format!("同队 {ally}"),
                                _ => format!("同队 {ally} / 对手 {vs}"),
                            },
                            if ally >= self.min && p.team_id > 0 && other.team_id == p.team_id {
                                "可能开黑"
                            } else {
                                ""
                            }
                        );
                        ui.text(&relation).w(182).font_semibold();
                        let label = format!("与 {}", name(other));
                        ui.text(&label).w(190).truncate().tooltip(&label);
                    });
                }
            }
        };
        if available >= 960 {
            ui.row().items_start().gap(24).children(|ui| {
                ui.column()
                    .w((available as f32 * 0.5).min(620.))
                    .gap(8)
                    .children(recent);
                ui.column().w_fill().gap(10).children(relations);
            });
        } else {
            recent(ui);
            relations(ui);
        }
    }
    fn result_sheet(
        &self,
        ui: &mut Ui,
        key: impl std::hash::Hash + Copy,
        p: &P,
        game: &MatchRecord,
        q: &P,
        date: &str,
        outcome: &str,
        records: &Records<'_>,
    ) {
        ui.sheet(key).title("单场结算").size(400.).children(|ui| {
            if ui.button("返回阵容").clicked() {
                ui.close_dialog(key);
            }
            ui.text(name(p))
                .font_bold()
                .w(336)
                .truncate()
                .tooltip(name(p));
            ui.text(format!("#{}  {date}", game.game_id)).muted();
            ui.row().items_center().gap(8).children(|ui| {
                self.icon(ui, "champion", q.champion_id, 36);
                ui.text(self.champion_name(q.champion_id));
                ui.heading(outcome);
                ui.text(records.score(q));
            });
            ui.scroll().fill().gap(8).children(|ui| {
                if records.ratio(q).is_some() {
                    ui.text(records.kda_label(q));
                }
                if game.game_duration > 0 {
                    ui.text(duration(game));
                }
                for (label, k, v) in [
                    (
                        "英雄伤害",
                        "totalDamageDealtToChampions",
                        q.total_damage_dealt_to_champions,
                    ),
                    ("承受伤害", "totalDamageTaken", q.total_damage_taken),
                    ("金币", "goldEarned", q.gold_earned),
                ] {
                    if let Some(n) = records.value(q, k, v).filter(|n| *n > 0.) {
                        ui.text(format!("{label}  {n:.0}"));
                    }
                }
                for (kind, title, ids) in
                    [("item", "装备", &q.items), ("augment", "强化", &q.augments)]
                {
                    if ids.iter().any(|&x| x > 0) {
                        ui.heading(title);
                        for &x in ids.iter().filter(|&&x| x > 0) {
                            ui.row().items_center().gap(8).children(|ui| {
                                self.scoped_icon(self.band, ui, kind, x, 24, Some(q.champion_id));
                                ui.text(self.names(kind, &[x]));
                            });
                        }
                    }
                }
            });
        });
    }
    pub(super) fn live_view(&mut self, ui: &mut Ui) {
        let live = self.live.clone().unwrap_or_default();
        let snapshot = self
            .worker
            .as_ref()
            .and_then(|w| w.live_snapshot(&self.account, &live, self.live_frame));
        #[cfg(test)]
        let snapshot = snapshot.or_else(|| live_tests::GAME_FRAME.get().map(|make| make()));
        if live.participants.is_empty() {
            self.live_focus = None;
        }
        if self.worker.is_some() && !live.participants.is_empty() && snapshot.is_none() {
            self.live_focus = None;
            ui.text("阵容已失效，等待客户端更新");
            return;
        }
        let mut snapshot = snapshot.unwrap_or_default();
        if !self.automation.history {
            snapshot.games = Default::default();
        }
        self.render_live(ui, live, &snapshot);
    }

    fn combat_line(
        &self,
        ui: &mut Ui,
        snapshot: &league_bridge::LiveSnapshot,
        index: usize,
        detail: bool,
    ) {
        let Some(Ok(c)) = snapshot.combat.get(index) else {
            return;
        };
        let mut parts = Vec::new();
        if let Some(level) = c.level {
            parts.push(format!("{level} 级"));
        }
        if c.kills.is_some() || c.deaths.is_some() || c.assists.is_some() {
            parts.push(
                [c.kills, c.deaths, c.assists]
                    .map(|v| v.map_or_else(|| "—".into(), |n| n.to_string()))
                    .join(" / "),
            );
        }
        if !parts.is_empty() {
            let accent = ui.theme().accent;
            ui.text(format!("本局   {}", parts.join("    ")))
                .text_size(13)
                .font_semibold()
                .text_color(accent);
        }
        if detail
            && let Some(items) = &c.items
            && items.iter().any(|i| *i > 0)
        {
            ui.row().items_center().gap(5).children(|ui| {
                ui.text("当前装备");
                for &id in items.iter().filter(|i| **i > 0) {
                    self.icon(ui, "item", id, 30);
                }
            });
            if items.iter().any(|&id| id > 0 && !self.icons.has_item(id)) {
                ui.text(
                    items
                        .iter()
                        .filter(|&&id| id > 0)
                        .map(|&id| self.item_name(id))
                        .collect::<Vec<_>>()
                        .join(" · "),
                )
                .muted();
            }
        }
    }

    fn roster_row(
        &self,
        ui: &mut Ui,
        live: &MatchRecord,
        p: &P,
        seat: Option<&LiveSeat>,
        hidden: usize,
        index: usize,
        team_width: i32,
        snapshot: &league_bridge::LiveSnapshot,
        games: &[LiveGame<'_>],
        records: &Records<'_>,
    ) -> bool {
        let public = disclosed(live, p);

        let mine = seat.map_or(public && self.account == p.puuid, |s| {
            s.is_self && s.identity != SeatIdentity::Hidden
        });
        let label = if public {
            name(p)
        } else {
            match seat.map(|s| &s.identity) {
                Some(SeatIdentity::DisplayOnly(n)) => n.clone(),
                Some(SeatIdentity::Hidden) if hidden < live.participants.len() => {
                    "身份已隐藏".into()
                }
                _ => String::new(),
            }
        };
        let hero = if p.champion_id > 0 {
            self.champion_name(p.champion_id)
        } else {
            "待选".into()
        };
        let t = ui.theme();
        let height = if ui.window_size().1 > 800. {
            88
        } else if self.live_tools != 0 {
            62
        } else {
            68
        };
        let row = ui
            .row()
            .w_fill()
            .items_center()
            .h(height)
            .rounded(8)
            .bg(t.surface)
            .gap(8)
            .p(if height == 62 { 2 } else { 5 });
        let row = if public {
            row.hover(|s| s.bg(t.muted))
        } else {
            row
        };
        let (_, hit) = row.children_with_response(|ui| {
            let size = if height > 68 { 52 } else { 40 };
            self.icon(ui, "champion", p.champion_id, size);
            ui.column().w(team_width - size - 22).gap(1).children(|ui| {
                ui.row().items_center().gap(6).children(|ui| {
                    ui.text(&hero)
                        .text_size(if height > 68 { 18 } else { 15 })
                        .font_bold()
                        .w(92)
                        .truncate()
                        .tooltip(&hero);
                    if mine {
                        ui.badge("我").primary();
                    }
                    if !label.is_empty() {
                        ui.text(&label)
                            .w((team_width - size - 202).max(52))
                            .truncate()
                            .tooltip(&label);
                    }
                    if public {
                        ui.text("›").font_bold().text_color(t.accent);
                    }
                });
                self.combat_line(ui, snapshot, index, false);
                let mut line = Vec::new();
                if public {
                    let rank = rank_text(snapshot.solo_rank(&p.puuid));
                    line.push(format!("单/双排 · {rank}"));
                    let hist = games
                        .iter()
                        .filter_map(|r| Some((*r, history_player(r.game, &p.puuid)?)))
                        .take(self.automation.count)
                        .collect::<Vec<_>>();
                    if !hist.is_empty() {
                        let data = history_stats(&hist, records);
                        let stats = Records(data.borrow());
                        let h = hist.iter().map(|(_, q)| *q).collect::<Vec<_>>();
                        let wins = h.iter().filter(|q| stats.win(q) == Some(true)).count();
                        let losses = h.iter().filter(|q| stats.win(q) == Some(false)).count();
                        line.push(format!("近{}场", h.len()));
                        if wins + losses > 0 {
                            line.push(format!("{wins}胜 {losses}负"));
                        }
                        let (_, k) = stats.stats(&h);
                        if k != "—" {
                            line.push(format!("KDA {k}"));
                        }
                        let mut pool = std::collections::BTreeMap::new();
                        for q in h {
                            if q.champion_id > 0 {
                                *pool.entry(q.champion_id).or_insert(0) += 1;
                            }
                        }
                        if team_width > 550
                            && let Some((id, _)) = pool.into_iter().max_by_key(|x| x.1)
                        {
                            line.push(format!("常用 {}", self.champion_name(id)));
                        }
                    }
                } else if live.queue_id == 2400
                    && !self.meta.patch_version.is_empty()
                    && self.meta.patch_version != "演示"
                    && let Some(h) = self.band_rows().iter().find(|h| {
                        h.id == p.champion_id
                            && h.id > 0
                            && h.games >= 100
                            && (0.0..=100.).contains(&h.win_rate)
                    })
                {
                    line.push(format!(
                        "英雄统计 · {}   胜率 {:.1}%   {}",
                        BAND_NAMES[self.band],
                        h.win_rate,
                        games_label(h.games)
                    ));
                }
                if !line.is_empty() {
                    let text = line.join("  ");
                    ui.text(&text)
                        .text_size(if height > 68 { 15 } else { 13 })
                        .muted()
                        .w_fill()
                        .truncate()
                        .tooltip(&text);
                }
            });
        });
        public && hit.clicked()
    }

    fn render_live(
        &mut self,
        ui: &mut Ui,
        live: MatchRecord,
        snapshot: &league_bridge::LiveSnapshot,
    ) {
        let seats = &snapshot.seats;
        if (self.worker.is_some() || !seats.is_empty()) && seats.len() != live.participants.len() {
            self.live_focus = None;
            ui.text("阵容已失效，等待客户端更新");
            return;
        }
        let mut live = live;
        let mut seats = seats.clone();
        for (p, seat) in live.participants.iter_mut().zip(&mut seats) {
            if !p.platform_id.is_empty() && p.platform_id != live.platform_id {
                seat.is_self = false;
                seat.identity = SeatIdentity::Hidden;
            }
            if seat.identity != SeatIdentity::Public {
                p.puuid.clear();
                p.riot_name.clear();
                p.riot_tag.clear();
            }
        }
        let me = if seats.is_empty() {
            my_player(&live, &self.account)
        } else {
            live.participants
                .iter()
                .zip(&seats)
                .find(|(p, s)| {
                    s.is_self
                        && s.identity != SeatIdentity::Hidden
                        && (p.platform_id.is_empty() || p.platform_id == live.platform_id)
                })
                .map(|(p, _)| p)
        };
        let width = (ui.available_width() as i32 - 20).max(1);
        let columns = if width >= 700 { 2 } else { 1 };
        let team_width = if columns == 2 {
            (width - 12) / 2
        } else {
            width
        };
        let show_names = self.automation.history
            && self.connected.is_some()
            && self.live_frame != 0
            && self.sidebar_verified
            && !self.account.is_empty()
            && !live.platform_id.is_empty()
            && seats.len() == 10
            && seats.iter().all(|s| s.identity != SeatIdentity::Hidden)
            && seats.iter().any(|s| s.identity == SeatIdentity::Pending)
            && complete_game_names(&snapshot.game_players);
        let mut jump = None;
        let mut public_player = None;
        let scroll = ui.scroll().fill();
        let scroll = if self.live_focus.is_some() {
            scroll
        } else {
            scroll.both_axes()
        };
        scroll.children(|ui| {
            ui.column().gap(12).children(|ui| {
                let separate = show_names && snapshot.combat.iter().any(|c| c.is_ok());
                if separate
                    && self.live_focus.is_none()
                    && ui
                        .button(if self.roster_names {
                            "返回十人阵容"
                        } else {
                            "查看游戏内公开名单"
                        })
                        .clicked()
                {
                    self.roster_names = !self.roster_names;
                }
                if !separate {
                    self.roster_names = false;
                }
                let show_names = show_names && !separate;
                if separate && self.roster_names && self.live_focus.is_none() {
                    game_names_panel(ui, &snapshot.game_players, columns, team_width);
                    return;
                }
                if show_names && self.live_focus.is_none() {
                    game_names_panel(ui, &snapshot.game_players, columns, team_width);
                    if !live.participants.iter().any(|p| disclosed(&live, p)) {
                        return;
                    }
                }
                if !self.in_progress() && !show_names && self.live_focus.is_none() {
                    if snapshot.locked {
                        ui.text("选人确认阶段");
                    }
                    if snapshot.disabled {
                        ui.text("备战席已停用");
                    }
                    self.picks(
                        ui,
                        width,
                        me.map(|p| p.champion_id),
                        snapshot.locked || snapshot.disabled,
                    );
                }
                if live.participants.is_empty() {
                    ui.text("暂无实时阵容");
                    return;
                }
                let hidden = seats
                    .iter()
                    .filter(|s| s.identity == SeatIdentity::Hidden)
                    .count();
                let pending = live
                    .participants
                    .iter()
                    .enumerate()
                    .filter(|(i, p)| {
                        !disclosed(&live, p)
                            && seats.get(*i).is_none_or(|s| {
                                matches!(s.identity, SeatIdentity::Pending | SeatIdentity::Public)
                            })
                    })
                    .count();
                let mut status = vec![match_mode(&live)];
                if self.automation.history {
                    status.push(format!("同区近 {} 场 · 所有模式", self.automation.count));
                } else {
                    status.push("战绩自动加载已关".into());
                }
                if hidden == live.participants.len() {
                    status.push("玩家身份均已隐藏".into());
                }
                if pending > 0 {
                    use league_bridge::NameResolution::*;
                    let mut counts = std::collections::BTreeMap::new();
                    let mut retry = Vec::new();
                    if let Some(w) = &self.worker {
                        for (i, s) in seats.iter().enumerate() {
                            if s.identity != SeatIdentity::Pending {
                                continue;
                            }
                            let Some(state) = w.pending_name(&self.account, self.live_frame, i)
                            else {
                                continue;
                            };
                            let label = match state {
                                NoVerifiedId => "身份未确认",
                                Pending => "正在补齐姓名",
                                Retrying => "等待重试",
                                Withheld => "未公开",
                                Unavailable => "姓名查询失败",
                            };
                            *counts.entry(label).or_insert(0usize) += 1;
                            if w.can_retry_pending_name(&self.account, self.live_frame, i) {
                                retry.push(i);
                            }
                        }
                        if !retry.is_empty() && ui.button("重试姓名查询").clicked() {
                            for i in retry {
                                w.retry_pending_name(&self.account, self.live_frame, i);
                            }
                        }
                    }
                    let other = pending.saturating_sub(counts.values().sum());
                    if other > 0 {
                        status.push(format!("{other} 人身份待确认"));
                    }
                    for (label, n) in counts {
                        status.push(format!("{n} 人{label}"));
                    }
                }
                ui.text(status.join("    /    ")).muted();
                let games = if self.automation.history && !self.account.is_empty() {
                    merged_games(&live, &self.games, snapshot)
                } else {
                    Vec::new()
                };
                let records = if self.details.borrow().is_some() {
                    Self::records(&self.db, &self.games, &self.details)
                } else {
                    self.prepare_roster(&live, &games);
                    Records(std::cell::Ref::map(self.live_details.borrow(), |c| {
                        &c.summary
                    }))
                };
                let badges = self.privacy_badges(&live, BadgeView::Live);
                if let Some((account, platform, id, who)) = &self.live_focus {
                    if account == &self.account
                        && platform == &live.platform_id
                        && *id == live.game_id
                        && let Some((index, p)) = live
                            .participants
                            .iter()
                            .enumerate()
                            .find(|(_, p)| &p.puuid == who && disclosed(&live, p))
                    {
                        let back = ui.button("返回双方阵容").clicked();
                        self.combat_line(ui, snapshot, index, true);
                        self.live_card(
                            ui,
                            &live,
                            &badges,
                            seats.get(index),
                            false,
                            width,
                            p,
                            snapshot,
                            &records,
                            &games,
                            &mut jump,
                            &mut public_player,
                        );
                        if back || ui.key_pressed(cpui::Key::Escape) {
                            self.live_focus = None;
                        }
                        return;
                    }
                    self.live_focus = None;
                }
                let mut teams = live
                    .participants
                    .iter()
                    .map(|p| p.team_id)
                    .collect::<Vec<_>>();
                let counts = league_bridge::roster_counts(&live);
                teams.extend(
                    counts
                        .iter()
                        .filter(|c| c.missing.is_some())
                        .map(|c| c.team_id),
                );
                teams.sort_unstable();
                teams.dedup();
                if show_names {
                    teams.retain(|team| {
                        live.participants
                            .iter()
                            .any(|p| p.team_id == *team && disclosed(&live, p))
                    });
                }
                if !show_names && teams.len() == 1 {
                    ui.text("其他队伍未公开").muted();
                }
                let own = me.and_then(known_team);
                if let Some(team) = own {
                    teams.sort_by_key(|t| *t != team);
                }

                let mut selected = None;
                for pair in teams.chunks(columns) {
                    ui.row().items_start().gap(12).children(|ui| {
                        for &team in pair {
                            let gap = if self.live_tools != 0 && ui.window_size().1 <= 800. {
                                4
                            } else {
                                8
                            };
                            ui.column().w(team_width).gap(gap).children(|ui| {
                                let label = if team <= 0 {
                                    "队伍未知"
                                } else if own == Some(team) {
                                    "我方"
                                } else {
                                    if own.is_some() && teams.len() == 2 && team > 0 {
                                        "对手"
                                    } else {
                                        "队伍"
                                    }
                                };
                                let roster: Vec<_> = live
                                    .participants
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, p)| p.team_id == team)
                                    .collect();
                                let visible =
                                    roster.iter().filter(|(_, p)| disclosed(&live, p)).count();
                                ui.row().items_center().gap(12).children(|ui| {
                                    if live.source == "relative" && matches!(team, 1 | 2) {
                                        ui.heading(if team == 1 {
                                            "我方 · 选人侧未公开"
                                        } else {
                                            "对手 · 选人侧未公开"
                                        });
                                    } else {
                                        let t = ui.theme();
                                        ui.text(if label == "队伍" {
                                            format!(
                                                "队伍 {}",
                                                teams.iter().position(|t| *t == team).unwrap() + 1
                                            )
                                        } else {
                                            label.into()
                                        })
                                        .font_bold()
                                        .text_size(18)
                                        .text_color(
                                            if own == Some(team) {
                                                t.accent
                                            } else {
                                                t.foreground
                                            },
                                        );
                                    }
                                    if !show_names {
                                        let mut line = format!("已收到 {} 人", roster.len());
                                        if visible > 0 {
                                            line.push_str(&format!(" · 可查询 {visible} 人"));
                                        }
                                        ui.text(line).muted();
                                    }
                                });
                                let missing = counts
                                    .iter()
                                    .find(|c| c.team_id == team)
                                    .and_then(|c| c.missing)
                                    .unwrap_or_default();
                                for (index, p) in roster {
                                    if show_names && !disclosed(&live, p) {
                                        continue;
                                    }
                                    if self.roster_row(
                                        ui,
                                        &live,
                                        p,
                                        seats.get(index),
                                        hidden,
                                        index,
                                        team_width,
                                        snapshot,
                                        &games,
                                        &records,
                                    ) {
                                        selected = Some((
                                            self.account.clone(),
                                            live.platform_id.clone(),
                                            live.game_id,
                                            p.puuid.clone(),
                                        ));
                                    }
                                }
                                for _ in 0..missing {
                                    let height = if ui.window_size().1 > 800. {
                                        88
                                    } else if self.live_tools != 0 {
                                        62
                                    } else {
                                        68
                                    };
                                    ui.card().w_fill().h(height).p(12).children(|ui| {
                                        ui.text("尚未收到席位信息").muted();
                                    });
                                }
                            });
                        }
                    });
                }
                self.live_focus = selected;
            });
        });
        if let Some(p) = public_player {
            self.open_live_history(&live, &p);
        } else if let Some((i, id)) = jump {
            self.previous_player = None;
            self.inspect(i, id);
            self.from_live = true;
        }
    }
}

#[cfg(test)]
mod live_tests {
    thread_local! {
        pub(super) static GAME_FRAME: std::cell::Cell<Option<fn()->league_bridge::LiveSnapshot>> = const { std::cell::Cell::new(None) };
    }
    use super::*;
    #[test]
    fn merge_and_resolve() -> Result<()> {
        let game = |platform: &str, id: i64| {
            league_bridge::parse_sgp_match_json(platform,format!(r#"{{"gameId":{id},"gameCreation":{id},"participants":[{{"puuid":"public","teamId":100}}]}}"#).as_bytes())
        };
        let live = game("TEST", 20)?;
        let saved = vec![game("OTHER", 11)?, game("TEST", 11)?, game("TEST", 9)?];
        let snapshot = league_bridge::LiveSnapshot {
            games: [
                game("TEST", 11)?,
                game("TEST", 12)?,
                game("DEMO", 13)?,
                game("OTHER", 12)?,
                live.clone(),
            ]
            .into_iter()
            .map(|g| std::sync::Arc::new((g, Details::new())))
            .collect::<Vec<_>>()
            .into(),
            ..Default::default()
        };
        let rows = merged_games(&live, &saved, &snapshot);
        assert_eq!(
            rows.iter().map(|r| r.game.game_id).collect::<Vec<_>>(),
            [12, 11, 9]
        );
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        let mut roster = live.clone();
        roster.participants[0].riot_name = "合成队员".into();
        app.automation.count = 2;
        app.prepare_roster(&roster, &rows);
        assert_eq!(app.live_details.borrow().ids, [11]);
        assert!(app.details.borrow().is_none());
        // An in-memory marker disappears if an unchanged game is read again.
        let key = participant_key(&saved[1].participants[0]);
        app.live_details
            .borrow_mut()
            .summary
            .entry(key.clone())
            .or_default();
        app.automation.count = 3;
        app.prepare_roster(&roster, &rows);
        assert_eq!(app.live_details.borrow().ids, [9, 11]);
        assert!(app.live_details.borrow().summary.contains_key(&key));
        app.prepare_roster(&roster, &[]);
        assert!(app.live_details.borrow().summary.is_empty());
        assert!(app.live_details.borrow().ids.is_empty());
        assert!(rows[0].temporary.is_some());
        assert_eq!(saved_target(&saved, rows[0], "public"), None);
        assert_eq!(saved_target(&saved, rows[1], "public"), Some(1));
        assert_eq!(saved_target(&saved[1..], rows[1], "public"), Some(0));
        assert_eq!(saved_target(&saved[..1], rows[1], "public"), None);
        assert_eq!(saved_target(&saved, rows[1], "other"), None);
        Ok(())
    }
    #[test]
    fn merge_large_archive() {
        let live = MatchRecord {
            platform_id: "TEST".into(),
            ..Default::default()
        };
        let saved = (1..=10000)
            .rev()
            .map(|id| MatchRecord {
                game_id: id,
                game_creation: id,
                ..live.clone()
            })
            .collect::<Vec<_>>();
        let snapshot = league_bridge::LiveSnapshot::default();
        let start = std::time::Instant::now();
        let rows = merged_games(&live, &saved, &snapshot);
        eprintln!("merge 10000 archive keys: {:?}", start.elapsed());
        assert_eq!(rows.len(), saved.len());
        assert!(std::ptr::eq(rows[0].game, &saved[0]));
    }
    #[test]
    fn rollback() -> Result<()> {
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        let before = app.automation.clone();
        let state = (app.mode, app.paging, app.min);
        app.min = 5;
        app.mode = Appearance::Light;
        app.paging.size_index = 3;
        app.automation.history = !before.history;
        app.finish_settings(before.clone(), state, Err("fixture error".into()));
        assert!(
            app.automation == before
                && app.mode == state.0
                && app.min == state.2
                && app.paging.size_index == state.1.size_index
        );
        assert!(app.save_error.unwrap().contains("fixture error"));
        Ok(())
    }
    #[test]
    fn live_seats() -> Result<()> {
        use SeatIdentity::*;
        struct Preview(Dashboard, MatchRecord, league_bridge::LiveSnapshot);
        impl App for Preview {
            fn ui(&mut self, ui: &mut Ui) {
                self.0.render_live(ui, self.1.clone(), &self.2);
            }
        }
        fn frame(
            app: &mut impl App,
            file: &str,
            w: usize,
            dark: bool,
            scale: f32,
        ) -> Result<String> {
            let mut ctx = cpui::Context::new(palette(dark));
            let mut buf = cpui::Offscreen::new(w as f32, 1000., scale)?;
            for _ in 0..5 {
                ctx.frame(&mut buf, app);
            }
            if let Some(dir) = std::env::var_os("LIVE_SEAT_CAPTURE") {
                let width = (w as f32 * scale) as usize;
                let pixels = &buf.snapshot().pixels;
                let mut rgb = format!("P6\n{width} {}\n255\n", pixels.len() / width).into_bytes();
                rgb.extend(
                    pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                );
                std::fs::write(
                    std::path::PathBuf::from(dir).join(format!("{file}.ppm")),
                    rgb,
                )?;
            }
            Ok(ctx
                .accessibility()
                .nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()))
                .collect::<Vec<_>>()
                .join("\n"))
        }
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.account = "fixture-0".into();
        app.page = 1;
        app.sidebar_verified = true;
        app.automation.history = true;
        let mut game = MatchRecord {
            platform_id: "TEST".into(),
            queue_id: 420,
            participants: (0..10)
                .map(|i| P {
                    team_id: if i < 5 { 100 } else { 200 },
                    champion_id: i + 1,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        app.live = Some(game.clone());
        fn fixture() -> league_bridge::LiveSnapshot {
            league_bridge::LiveSnapshot {
                seats: vec![
                    LiveSeat {
                        identity: Pending,
                        is_self: false
                    };
                    10
                ],
                game_players: (0..10)
                    .map(|i| league_bridge::InGamePlayer {
                        team_id: if i % 2 == 0 { 200 } else { 100 },
                        display_name: if i == 3 {
                            format!("{}#TEST", "合成长名称".repeat(6))
                        } else {
                            format!("模拟队员{i}#TEST")
                        },
                        champion_name: [
                            "安妮",
                            "奥拉夫",
                            "加里奥",
                            "卡牌大师",
                            "赵信",
                            "厄加特",
                            "乐芙兰",
                            "弗拉基米尔",
                            "费德提克",
                            "凯尔",
                        ][i]
                            .into(),
                        is_self: i == 4,
                    })
                    .collect(),
                ..Default::default()
            }
        }
        app.connected = Some(crate::sidebar::Card::new(
            &app.db,
            "TEST".into(),
            "模拟队员4#TEST".into(),
            &app.account,
        ));
        app.live_frame = 42;
        GAME_FRAME.set(Some(fixture));
        for w in [720, 1600] {
            let text = frame(&mut app, &format!("names-{w}"), w, false, 1.)?;
            assert!(
                text.contains("游戏内公开名单") && text.contains("本人") && text.contains("对手"),
                "{text}"
            );
            assert!(
                !text.contains("查询战绩")
                    && !text.contains("已收到")
                    && !text.contains("仅有英雄")
                    && !text.contains("仅展示")
            );
            assert_eq!(text.matches("模拟队员").count(), 10, "{text}");
        }
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(720., 1000., 1.)?;
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut app);
        }
        let name_bounds = |ctx: &cpui::Context| {
            ctx.accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.label().or(n.value()) == Some("模拟队员1#TEST"))
                .and_then(|(_, n)| n.bounds())
        };
        let r = name_bounds(&ctx).unwrap();
        ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut buf, &mut app);
        assert_eq!(app.page, 1);
        assert!(name_bounds(&ctx).is_some());
        GAME_FRAME.set(Some(|| {
            let mut v = fixture();
            v.game_players.clear();
            v
        }));
        ctx.frame(&mut buf, &mut app);
        assert!(name_bounds(&ctx).is_none());
        let mut bad = fixture().game_players;
        bad[0].display_name = bad[1].display_name.clone();
        assert!(!complete_game_names(&bad));
        assert!(!complete_game_names(&bad[1..]));
        GAME_FRAME.set(Some(|| {
            let mut v = fixture();
            v.seats[0].identity = Hidden;
            v
        }));
        assert!(!frame(&mut app, "masked", 720, false, 1.)?.contains("游戏内公开名单"));
        let p = &mut app.live.as_mut().unwrap().participants[2];
        p.puuid = "fixture-public".into();
        p.riot_name = "客户端样例".into();
        GAME_FRAME.set(Some(|| {
            let mut v = fixture();
            v.seats[2].identity = Public;
            v
        }));
        let mixed = frame(&mut app, "mixed", 1600, false, 1.)?;
        assert!(
            mixed.contains("游戏内公开名单") && mixed.contains("客户端样例"),
            "{mixed}"
        );
        assert_eq!(mixed.matches("单/双排").count(), 1);
        app.live = Some(game.clone());
        GAME_FRAME.set(Some(|| {
            let mut snapshot = fixture();
            snapshot.combat = (0..10)
                .map(|i| {
                    Ok(league_bridge::LiveCombat {
                        level: Some(12),
                        kills: Some(i),
                        deaths: Some(1),
                        assists: Some(3),
                        ..Default::default()
                    })
                })
                .collect();
            snapshot
        }));
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(1280., 1000., 1.)?;
        for enabled in [false, true] {
            for _ in 0..4 {
                ctx.frame(&mut buf, &mut app);
            }
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.label().or(n.value()) == Some("自动加载双方战绩"))
                .and_then(|(_, n)| n.bounds())
                .unwrap();
            ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = false;
            ctx.input.released = true;
            ctx.frame(&mut buf, &mut app);
            let text = frame(
                &mut app,
                if enabled { "combat-on" } else { "combat-off" },
                1280,
                false,
                1.,
            )?;
            assert_eq!(app.automation.history, enabled);
            assert_eq!(
                league_bridge::AutomationConfig::load(&app.db)?.history,
                enabled
            );
            assert_eq!(text.matches("本局   12 级").count(), 10, "{text}");
            assert_eq!(text.contains("查看游戏内公开名单"), enabled);
        }
        GAME_FRAME.set(None);
        app.connected = None;
        app.live_frame = 0;
        for w in [720, 960, 1600] {
            let text = frame(&mut app, &format!("window-{w}"), w, w == 960, 1.)?;
            assert_eq!(text.matches("身份待确认").count(), 1);
            assert_eq!(text.matches("已收到 5 人").count(), 2);
        }
        for (i, p) in game.participants.iter_mut().enumerate() {
            p.puuid = format!("fixture-{i}");
            p.riot_name = format!("测试队员{i}");
        }
        let mut view = Preview(app, game, Default::default());
        view.2.seats = vec![
            LiveSeat {
                identity: Hidden,
                is_self: false
            };
            10
        ];
        let text = frame(&mut view, "hidden", 1600, true, 1.25)?;
        assert_eq!(text.matches("身份均已隐藏").count(), 1);
        assert!(!text.contains("测试队员") && !text.contains("单/双排"));
        view.2.seats[0] = LiveSeat {
            identity: Public,
            is_self: true,
        };
        view.2.seats[1].identity = DisplayOnly("合成长姓名".repeat(12));
        view.2.seats[2].identity = Pending;
        view.2.seats[3].identity = DisplayOnly("异区姓名".into());
        view.1.participants[3].platform_id = "OTHER".into();
        view.2.seats[5].identity = Public;
        let text = frame(&mut view, "mixed", 960, false, 1.25)?;
        assert_eq!(text.matches("可查询 1 人").count(), 2);
        assert_eq!(text.lines().filter(|l| *l == "我").count(), 1);
        assert!(
            text.contains("合成长姓名")
                && !text.contains("仅显示姓名")
                && text.contains("身份待确认")
                && text.contains("身份已隐藏")
        );
        assert!(!text.contains("测试队员1") && !text.contains("测试队员2"));
        assert_eq!(text.matches("单/双排").count(), 2);
        assert!(!text.contains("异区姓名"));
        view.1.participants[3].platform_id.clear();
        for s in &mut view.2.seats {
            s.identity = Public;
        }
        let text = frame(&mut view, "restored", 720, true, 1.)?;
        assert_eq!(text.matches("可查询 5 人").count(), 2);
        assert_eq!(text.matches("单/双排").count(), 10);
        assert!(!text.contains("仅显示姓名"));
        // Identical champions on opposite teams must use the original seat index.
        view.1.participants[5].champion_id = view.1.participants[0].champion_id;
        view.2.seats[0].is_self = false;
        view.2.seats[5].is_self = true;
        view.2.combat = (0..10)
            .map(|i| {
                Ok(league_bridge::LiveCombat {
                    level: Some(10 + i as u8),
                    kills: Some(i),
                    deaths: None,
                    assists: Some(0),
                    items: None,
                })
            })
            .collect();
        let text = frame(&mut view, "red-first", 1080, false, 1.)?;
        assert_eq!(text.matches("本局   ").count(), 10);
        for i in 0..10 {
            let label = format!("测试队员{i}");
            let next = text
                .split_once(&label)
                .unwrap()
                .1
                .split("测试队员")
                .next()
                .unwrap();
            assert!(
                next.contains(&format!("{} 级    {i} / — / 0", 10 + i)),
                "{next}"
            );
        }
        Ok(())
    }

    #[test]
    fn live_rank_updates() -> Result<()> {
        use league_bridge::{LiveSnapshot, SoloRank::*};
        struct Preview(Dashboard, MatchRecord, LiveSnapshot);
        impl App for Preview {
            fn ui(&mut self, ui: &mut Ui) {
                self.0.render_live(ui, self.1.clone(), &self.2);
            }
        }
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.account = "sample-0".into();
        let game = MatchRecord {
            platform_id: "TEST".into(),
            queue_id: 420,
            participants: (0..10)
                .map(|i| P {
                    team_id: if i < 5 { 100 } else { 200 },
                    puuid: format!("sample-{i}"),
                    riot_name: format!("合成玩家{i}"),
                    riot_tag: "12345".into(),
                    champion_id: i + 1,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut view = Preview(app, game, LiveSnapshot::default());
        for (i, r) in [
            Ranked {
                tier: "EMERALD".into(),
                division: Some("III".into()),
                lp: 73,
            },
            Unranked,
            Failed,
            Unknown,
            NotLoaded,
            Ranked {
                tier: "MASTER".into(),
                division: None,
                lp: 356,
            },
        ]
        .into_iter()
        .enumerate()
        {
            view.2.solo_ranks.insert(format!("sample-{i}"), r);
        }
        let mut ctx = cpui::Context::new(palette(true));
        let mut buf = cpui::Offscreen::new(1080., 1000., 2.)?;
        macro_rules! draw {
            () => {{
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut view);
                }
                ctx.accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>()
                    .join("\n")
            }};
        }
        let full = draw!();
        assert_eq!(full.matches("已收到 5 人 · 可查询 5 人").count(), 2);
        for t in [
            "流光翡翠 III · 73 胜点",
            "超凡大师 · 356 胜点",
            "未定级",
            "查询失败",
            "信息未知",
            "单/双排 · 待同步",
            "合成玩家0#12345",
            "我",
        ] {
            assert!(
                full.lines()
                    .any(|l| l == t || l == format!("单/双排 · {t}")),
                "{t} {full}"
            );
        }
        let bounds = |ctx: &cpui::Context, token: &str| {
            ctx.accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.label().or(n.value()).is_some_and(|l| l.contains(token)))
                .unwrap()
                .1
                .bounds()
                .unwrap()
        };
        let a = bounds(&ctx, "流光翡翠");
        let b = bounds(&ctx, "超凡大师");
        assert!(a.x1 < b.x0 && a.y1 <= bounds(&ctx, "合成玩家1").y0);
        let capture = |buf: &cpui::Offscreen, file: &str| -> Result<()> {
            if std::env::var_os("LIVE_RANK_CAPTURE").is_some() {
                let pixels = &buf.snapshot().pixels;
                assert_eq!(pixels.len(), 2160 * 2000);
                let mut ppm = b"P6\n2160 2000\n255\n".to_vec();
                ppm.extend(
                    pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                );
                std::fs::write(format!("../../target/ux-next/live/{file}.ppm"), ppm)?;
            }
            Ok(())
        };
        capture(&buf, "ranks")?;
        view.1.participants.pop();
        view.1.participants[1].riot_name = "隐藏".into();
        let hidden = draw!();
        capture(&buf, "partial")?;
        assert!(hidden.contains("已收到 5 人 · 可查询 4 人") && !hidden.contains("未定级"));
        assert_eq!(hidden.matches("尚未收到席位信息").count(), 1);
        let y = bounds(&ctx, "合成玩家2").y0;
        view.1.participants[1].riot_name = "合成玩家1".into();
        assert!(draw!().contains("未定级"));
        assert!((bounds(&ctx, "合成玩家2").y0 - y).abs() < 1.);
        view.1.queue_id = 0;
        view.0.account = "sample-5".into();
        view.2 = LiveSnapshot::default();
        buf = cpui::Offscreen::new(380., 640., 1.)?;
        let switched = draw!();
        assert!(
            switched.contains("我方")
                && !switched.contains("尚未收到席位信息")
                && !switched.contains("胜点")
        );
        view.1.participants[5].platform_id = "OTHER".into();
        assert!(!draw!().lines().any(|l| l == "我"));
        Ok(())
    }

    #[test]
    fn live_cards() -> Result<()> {
        let mut db = Storage::open(":memory:")?;
        let mut m = MatchRecord {
            platform_id: "TEST".into(),
            participants: (0..10)
                .map(|i| P {
                    team_id: if i < 5 { 200 } else { 100 },
                    puuid: format!("test-{i}"),
                    riot_name: format!("访客{i}"),
                    champion_id: i + 1,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        m.participants[2].puuid.clear();
        m.participants[3].riot_name = "隐藏".into();
        for (platform, id) in [("TEST", 11), ("TEST", 12), ("OTHER", 13)] {
            let mut g = MatchRecord {
                platform_id: platform.into(),
                game_id: id,
                game_creation: id * 1000,
                game_duration: 1000,
                source: "import".into(),
                ..Default::default()
            };
            for mut p in m.participants[..2].iter().cloned() {
                p.platform_id = platform.into();
                p.game_id = id;
                p.kills = 5;
                p.assists = 3;
                p.deaths = 2;
                p.win = platform == "TEST";
                g.participants.push(p);
            }
            db.upsert_match(&g, None)?;
        }
        let raw=br#"{"info":{"gameId":10,"gameCreation":10000,"participants":[{"puuid":"test-5","championId":6,"teamId":100,"kills":7}]}}"#;
        let partial = league_bridge::parse_sgp_match_json("TEST", raw)?;
        db.upsert_match(&partial, Some(raw))?;
        let mut app = Dashboard::load(db, String::new())?;
        app.account = "test-0".into();
        struct Pair(Dashboard, MatchRecord);
        impl App for Pair {
            fn ui(&mut self, ui: &mut Ui) {
                let snapshot = league_bridge::LiveSnapshot::default();
                let games = merged_games(&self.1, &self.0.games, &snapshot);
                let records = Dashboard::records(&self.0.db, &self.0.games, &self.0.details);
                let badges =
                    PrivacyBadges::collect(&self.1, Some("test-0"), BadgeView::Live, |_, p| {
                        (p.puuid == "test-1", false)
                    });
                ui.row().items_start().children(|ui| {
                    for p in &self.1.participants[..2] {
                        ui.card().w(398).p(12).gap(6).children(|ui| {
                            self.0.live_card(
                                ui, &self.1, &badges, None, false, 420, p, &snapshot, &records,
                                &games, &mut None, &mut None,
                            );
                        });
                    }
                });
            }
        }
        let mut pair = Pair(app, m.clone());
        pair.0.automation.history = true;
        pair.1.participants[1].riot_name = "访客长名字".repeat(10);
        let mut buf = cpui::Offscreen::new(840., 520., 1.)?;
        let mut ctx = cpui::Context::new(Theme::dark());
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut pair);
        }
        if let Some(dir) = std::env::var_os("MATCH_STATS_QA") {
            let mut bytes = b"P6\n840 520\n255\n".to_vec();
            bytes.extend(
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
            );
            std::fs::write(std::path::Path::new(&dir).join("live.ppm"), bytes)?;
        }
        for prefix in ["访客", "单/双排", "近 2 场", "常用", "复盘 #12"] {
            let ys: Vec<_> = ctx
                .accessibility()
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    n.label()
                        .or(n.value())?
                        .starts_with(prefix)
                        .then(|| n.bounds().unwrap().y0)
                })
                .collect();
            eprintln!("live {prefix} {ys:?}");
            assert_eq!(ys.len(), 2);
            assert_eq!(ys[0], ys[1]);
        }
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()) == Some("生涯隐藏"))
        );
        let mut app = pair.0;
        app.live = Some(m);
        app.automation.history = true;
        app.min = 2;
        app.page = 1;
        app.bench = vec![15, 16, 16];
        let mut hero = app.meta.champions[0].clone();
        hero.id = 15;
        hero.games = 123;
        hero.pick_rate = 3.25;
        hero.win_rate = 55.;
        hero.rank = 2;
        app.meta.patch_version = "合成夹具".into();
        app.meta.champions = vec![hero.clone()];
        hero.id = 16;
        hero.win_rate = 54.;
        app.meta.champions.push(hero);
        let mut buf = cpui::Offscreen::new(1280., 1000., 1.)?;
        let mut ctx = cpui::Context::new(Theme::light());
        macro_rules! draw {
            () => {{
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut app);
                }
                ctx.accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>()
                    .join("\n")
            }};
        }
        macro_rules! click {
            ($token:expr) => {{
                let r = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label().or(n.value()).is_some_and(|v| v.contains($token)))
                    .and_then(|(_, n)| n.bounds())
                    .expect($token);
                ctx.input.pointer =
                    Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = false;
                ctx.input.released = true;
                draw!()
            }};
        }
        let labels = draw!();
        for token in [
            "首选",
            "55.00%",
            "我方",
            "身份待确认",
            "2胜 0负",
            "KDA 4.00",
        ] {
            assert!(labels.contains(token), "{token}: {labels}")
        }
        assert!(!labels.contains("访客2") && !labels.contains("复盘 #13"));
        if std::env::var_os("LIVE_CARDS_CAPTURE").is_some() {
            std::fs::write(
                "../../target/phase2-quality/livecards/cards.rgb",
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                    .collect::<Vec<_>>(),
            )?;
        }
        let pinned = click!("应用内固定");
        assert!(pinned.contains("-1.00 个百分点"));
        assert!(pinned.contains("已固定") && !pinned.contains("不锁英雄"));
        assert_eq!(app.pinned, Some(15));
        assert!(!labels.contains("复盘 #11"));
        let detail = click!("访客0");
        for token in ["2 连胜", "可能开黑", "复盘 #11"] {
            assert!(detail.contains(token), "{detail}");
        }
        assert!(click!("预览").contains("返回阵容"));
        assert_eq!(app.page, 1);
        ctx.input.keys.push(cpui::Key::Escape);
        assert!(!draw!().contains("返回阵容"));
        click!("复盘 #11");
        assert_eq!(app.page, 2);
        assert_eq!(app.games[app.index].game_id, 11);
        assert_eq!(app.selected.as_deref(), Some("test-0"));
        let restore = app.archive_navigation();
        app.games.push(MatchRecord {
            platform_id: "OTHER".into(),
            game_id: 14,
            game_creation: 14000,
            ..Default::default()
        });
        app.refresh_archive(restore);
        assert_eq!(app.games[app.index].game_id, 11);
        click!("返回实时");
        assert_eq!(app.page, 1);
        assert_eq!(app.games[app.index].game_id, 13);
        click!("玩家档案与战绩");
        assert_eq!(app.games[app.index].game_id, 12);
        assert_eq!(app.profile.as_ref().unwrap().puuid, "test-0");
        click!("返回实时");
        ctx = cpui::Context::new(palette(true));
        app.mode = Appearance::Dark;
        app.bench = vec![16];
        app.account.clear();
        let unbound = draw!();
        assert_eq!(app.pinned, None);
        assert!(!unbound.contains("我方 ·") && !unbound.contains("敌方"));
        app.meta.patch_version = "演示".into();
        app.games.clear();
        app.index = 0;
        buf = cpui::Offscreen::new(900., 680., 1.)?;
        let labels = draw!();
        assert!(labels.contains("暂无可比样本") && !labels.contains("复盘 #"));
        if std::env::var_os("LIVE_CARDS_CAPTURE").is_some() {
            std::fs::write(
                "../../target/phase2-quality/livecards/narrow.rgb",
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                    .collect::<Vec<_>>(),
            )?;
        }
        Ok(())
    }
}

// Keep a partial roster summary separate from the full archive used by review.
#[derive(Default)]
pub(super) struct LiveDetails {
    platform: String,
    ids: Vec<i64>,
    summary: Details,
}

impl Dashboard {
    fn prepare_roster(&self, live: &MatchRecord, games: &[LiveGame<'_>]) {
        let mut selected = std::collections::BTreeMap::new();
        for p in live.participants.iter().filter(|p| disclosed(live, p)) {
            // Temporary matches count toward the same limit but already carry their stats.
            for row in games
                .iter()
                .filter(|r| history_player(r.game, &p.puuid).is_some())
                .take(self.automation.count)
                .filter(|r| r.temporary.is_none())
            {
                selected.insert(row.game.game_id, row.game);
            }
        }
        let mut cache = self.live_details.borrow_mut();
        if cache.platform == live.platform_id && cache.ids.iter().eq(selected.keys()) {
            return;
        }
        // A temporary result can displace one saved game without changing the others.
        // Only participant rows are consumed by history_stats.
        let ids = selected.keys().copied().collect();
        let mut retained = Details::new();
        if cache.platform == live.platform_id {
            selected.retain(|id, game| {
                if cache.ids.binary_search(id).is_err() {
                    return true;
                }
                for p in &game.participants {
                    let key = participant_key(p);
                    if let Some(row) = cache.summary.remove(&key) {
                        retained.insert(key, row);
                    }
                }
                false
            });
        }
        cache.platform.clone_from(&live.platform_id);
        cache.ids = ids;
        retained.extend(Self::summarize(&self.db, selected.into_values()));
        cache.summary = retained;
    }
}
