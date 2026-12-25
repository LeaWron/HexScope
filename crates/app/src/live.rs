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

impl Dashboard {
    fn picks(&mut self, ui: &mut Ui, current: Option<i64>, blocked: bool) {
        let mut ids = self.bench.clone();
        ids.extend(current);
        ids.retain(|i| *i > 0);
        ids.sort_unstable();
        ids.dedup();
        self.pinned = self.pinned.filter(|id| ids.contains(id));
        if ids.is_empty() {
            return;
        }
        ui.heading(format!(
            "英雄比较 · 海克斯大乱斗 · {}",
            BAND_NAMES[self.band]
        ));
        ui.text("仅比较有样本的当前和备战席英雄 · 固定仅限助手")
            .muted();
        let mut requested_tip = None;
        let mut pin = self.pinned;
        let rows = self.band_rows();
        let stat = |id: i64| {
            rows.iter().find(|h| {
                h.id == id
                    && self.meta.patch_version != "演示"
                    && h.games > 0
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
        let reference = pin.and_then(stat).map(|h| h.win_rate);
        if let Some(id) = pin {
            let accent = ui.theme().accent;
            ui.text(format!(
                "已固定 {} · 仅比较胜率，不锁英雄",
                self.names("champion", &[id])
            ))
            .text_color(accent);
        }
        let columns = (((ui.window_size().0 - 246.) / 292.) as usize).clamp(1, 4);
        for chunk in ids.chunks(columns) {
            ui.row().items_start().gap(10).children(|ui| {
                for &id in chunk {
                    ui.card().w(282).p(10).gap(6).children(|ui| {
                        ui.row().gap(6).items_center().children(|ui| {
                            self.icon(ui, "champion", id, 36);
                            ui.text(self.names("champion", &[id])).font_bold();
                            ui.badge(if current == Some(id) {
                                "当前"
                            } else {
                                "备战席"
                            });
                            if best.is_some() && stat(id).map(|h| h.win_rate) == best {
                                ui.badge("首选").primary();
                            }
                        });
                        if let Some(h) = stat(id) {
                            if let Some(rate) = reference
                                && pin != Some(id)
                            {
                                ui.text(format!("较固定英雄 {:+.2} 个百分点", h.win_rate - rate))
                                    .muted();
                            }
                            ui.text(format!(
                                "胜率 {:.2}% · 选率 {:.2}%",
                                h.win_rate, h.pick_rate
                            ));
                            ui.text(format!(
                                "{} 场 · {} · {}",
                                h.games,
                                if h.rank == 0 {
                                    "暂无排名".into()
                                } else {
                                    format!("#{}", h.rank)
                                },
                                if h.tier.is_empty() {
                                    "暂无档位"
                                } else {
                                    &h.tier
                                }
                            ))
                            .muted();
                        } else {
                            ui.text("该分段暂无样本").muted();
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
                            if self.tips.active && ui.button("套路").clicked() {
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
        p: &P,
        snapshot: &league_bridge::LiveSnapshot,
        archive: &Records<'_>,
        games: &[LiveGame<'_>],
        jump: &mut Option<(usize, String)>,
    ) {
        let public = disclosed(live, p);
        ui.row().items_center().gap(8).children(|ui| {
            if p.champion_id > 0 {
                self.icon(ui, "champion", p.champion_id, 34);
                ui.text(self.names("champion", &[p.champion_id]));
            } else {
                ui.text("待选");
            }
            if public && p.puuid == self.account {
                ui.badge("我").primary();
            }
        });
        if !public {
            tag_row(ui, |ui| {
                ui.text("身份未公开").font_bold();
            });
            return;
        }
        tag_row(ui, |ui| {
            ui.text(name(p)).w(300).font_bold().truncate().tooltip(name(p));
            badges.draw(ui, p);
        });
        ui.text(format!(
            "单/双排 · {}",
            rank_text(snapshot.solo_rank(&p.puuid))
        ))
        .font_bold();
        let hist: Vec<_> = games
            .iter()
            .copied()
            .filter_map(|row| Some((row, history_player(row.game, &p.puuid)?)))
            .take(self.automation.count)
            .collect();
        let Some(_) = hist.first() else {
            ui.text("暂无同区战绩").muted();
            return;
        };
        let h = hist.iter().map(|(_, q)| *q).collect::<Vec<_>>();
        let mut summary = Details::new();
        let mut count = 0;
        for (row, q) in &hist {
            let key = participant_key(q);
            if let Some(stats) = row.temporary {
                count += 1;
                summary.insert(key, stats.get(&q.puuid).cloned().unwrap_or_default());
            } else if let Some(stats) = archive.0.get(&key) {
                summary.insert(key, stats.clone());
            }
        }
        let cache = std::cell::RefCell::new(summary);
        let records = Records(cache.borrow());
        if count > 0 {
            ui.text(format!("含临时战绩 {count} 场"))
                .muted();
        }
        let (wr, k) = records.stats(&h);
        let wins = |rows: &[&P]| rows.iter().filter(|q| records.win(q).is_some()).count();
        ui.text(format!(
            "近 {} 场 · 胜率 {wr}（{}）· KDA {k}（{}）",
            h.len(),
            wins(&h),
            h.iter().filter(|q| records.ratio(q).is_some()).count()
        ));
        let streak = h
            .iter()
            .take_while(|q| records.win(q) == Some(true))
            .count();
        if streak >= 2 {
            ui.badge(format!("样本内 {streak} 连胜")).primary();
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
            ui.text(format!(
                "常用 {} · {} 场 · 胜率 {}（{}）",
                self.names("champion", &[*id]),
                v.len(),
                records.stats(v).0,
                wins(v)
            ))
            .muted();
        }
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
                tag_row(ui, |ui| {
                    badges.draw(ui, other);
                    let relation = format!(
                        "与 {} · 同队 {ally} / 对手 {vs} {}",
                        name(other),
                        if ally >= self.min && p.team_id > 0 && other.team_id == p.team_id {
                            "可能开黑"
                        } else {
                            ""
                        }
                    );
                    ui.text(&relation).w(300).truncate().tooltip(&relation);
                });
            }
        }
        if let Some((saved, _)) = hist.iter().find(|(row, _)| row.temporary.is_none())
            && ui.button("玩家档案与战绩").clicked()
            && let Some(idx) = saved_target(&self.games, *saved, &p.puuid)
        {
            *jump = Some((idx, p.puuid.clone()))
        }
        for &(i, q) in hist.iter().take(3) {
            let outcome = match records.win(q) {
                Some(true) => "胜",
                Some(false) => "负",
                None => "—",
            };
            let date = start_label(archive.start(i.game), true);
            if !date.is_empty() {
                ui.text(date).text_size(12).muted();
            }
            let label = format!(
                "#{} · {outcome} · {} · {}",
                i.game.game_id,
                self.names("champion", &[q.champion_id]),
                records.score(q)
            );
            ui.row().items_center().gap(6).text_size(12).children(|ui| {
                if i.temporary.is_some() {
                    ui.text(format!("临时 {label}")).muted().truncate().tooltip(&label);
                } else if ui.button(format!("复盘 {label}")).tooltip(&label).clicked()
                    && let Some(idx) = saved_target(&self.games, i, &p.puuid)
                {
                    *jump = Some((idx, p.puuid.clone()))
                }
                records.draw_conversion(ui, q, 0);
            });
        }
    }
    pub(super) fn live_view(&mut self, ui: &mut Ui) {
        let live = self.live.clone().unwrap_or_default();
        let snapshot = self
            .worker
            .as_ref()
            .and_then(|w| w.live_snapshot(&self.account, &live));
        if self.worker.is_some() && !live.participants.is_empty() && snapshot.is_none() {
            ui.text("实时阵容更新中");
            return;
        }
        let mut snapshot = snapshot.unwrap_or_default();
        if !self.automation.history {
            snapshot.games = Default::default();
        }
        self.render_live(ui, live, &snapshot);
    }

    fn render_live(
        &mut self,
        ui: &mut Ui,
        live: MatchRecord,
        snapshot: &league_bridge::LiveSnapshot,
    ) {
        let me = my_player(&live, &self.account);
        let mut jump = None;
        let mut public_player = None;
        ui.scroll().both_axes().fill().children(|ui| {
            ui.column().gap(12).children(|ui| {
                if snapshot.locked {
                    ui.text("选人确认阶段 · 仅供比较");
                }
                if snapshot.disabled {
                    ui.text("备战席已停用");
                }
                self.picks(
                    ui,
                    me.map(|p| p.champion_id),
                    snapshot.locked || snapshot.disabled,
                );
                if live.participants.is_empty() {
                    ui.text("实时阵容不可用 · 等待公开数据");
                    return;
                }
                ui.heading(format!(
                    "实时阵容 · {} · 同区最近 {} 场（所有模式）",
                    crate::region_label(&live.platform_id),
                    self.automation.count
                ));
                ui.text(format!(
                    "公开席位 · 同队 ≥ {} 场仅提示可能开黑",
                    self.min
                ))
                .muted();
                let records = Self::records(&self.db, &self.games, &self.details);
                let games = merged_games(&live, &self.games, snapshot);
                let badges = self.privacy_badges(&live, BadgeView::Live);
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
                if teams.len() == 1 {
                    ui.text("其他队伍未公开").muted();
                }
                let own = me.and_then(known_team);
                if let Some(team) = own {
                    teams.sort_by_key(|t| *t != team);
                }
                let columns = if ui.window_size().0 >= 1056. { 2 } else { 1 };
                for pair in teams.chunks(columns) {
                    ui.row().items_start().gap(12).children(|ui| {
                        for &team in pair {
                            ui.column().w(398).gap(8).children(|ui| {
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
                                if live.source == "relative" && matches!(team, 1 | 2) {
                                    ui.heading(if team == 1 {
                                        "我方 · 选人侧未公开"
                                    } else {
                                        "对手 · 选人侧未公开"
                                    });
                                } else {
                                    ui.heading(format!("{label} · {team}"));
                                }
                                let roster: Vec<_> = live
                                    .participants
                                    .iter()
                                    .filter(|p| p.team_id == team)
                                    .collect();
                                let visible = roster.iter().filter(|p| disclosed(&live, p)).count();
                                let missing = counts
                                    .iter()
                                    .find(|c| c.team_id == team)
                                    .and_then(|c| c.missing)
                                    .unwrap_or_default();
                                ui.text(format!(
                                    "已收到 {} 人 · 身份可见 {visible} 人",
                                    roster.len()
                                ))
                                .muted();
                                for p in roster {
                                    ui.card().w_fill().p(12).gap(6).children(|ui| {
                                        if disclosed(&live,p) && self.worker.is_some()
                                            && ui.button("查询公开战绩").clicked() {
                                            public_player = Some(p.clone());
                                        }
                                        self.live_card(
                                            ui, &live, &badges, p, snapshot, &records, &games, &mut jump,
                                        );
                                    });
                                }
                                for _ in 0..missing {
                                    ui.card().w_fill().p(12).children(|ui| {
                                        ui.text("玩家待同步 · 位置未知").muted();
                                    });
                                }
                            });
                        }
                    });
                }
            });
        });
        if let Some(p) = public_player {
            self.open_live_history(&live,&p);
        } else if let Some((i, id)) = jump {
            self.previous_player = None;
            self.inspect(i, id);
            self.from_live = true;
        }
    }
}

#[cfg(test)]
mod live_tests {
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
        assert_eq!(full.matches("已收到 5 人 · 身份可见 5 人").count(), 2);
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
        assert!(hidden.contains("已收到 5 人 · 身份可见 4 人") && !hidden.contains("未定级"));
        assert_eq!(hidden.matches("玩家待同步").count(), 1);
        let y = bounds(&ctx, "身份未公开").y0;
        view.1.participants[1].riot_name = "合成玩家1".into();
        assert!(draw!().contains("未定级"));
        assert!((bounds(&ctx, "合成玩家1").y0 - y).abs() < 1.);
        view.1.queue_id = 0;
        view.0.account = "sample-5".into();
        view.2 = LiveSnapshot::default();
        buf = cpui::Offscreen::new(380., 640., 1.)?;
        let switched = draw!();
        assert!(
            switched.contains("我方 · 200")
                && !switched.contains("玩家待同步")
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
                let badges = PrivacyBadges::collect(&self.1, Some("test-0"), BadgeView::Live,
                    |_, p| (p.puuid == "test-1", false));
                ui.row().items_start().children(|ui| {
                    for p in &self.1.participants[..2] {
                        ui.card().w(398).p(12).gap(6).children(|ui| {
                            self.0.live_card(ui, &self.1, &badges, p, &snapshot, &records, &games, &mut None);
                        });
                    }
                });
            }
        }
        let mut pair = Pair(app, m.clone());
        pair.1.participants[1].riot_name = "访客长名字".repeat(10);
        let mut buf = cpui::Offscreen::new(840., 520., 1.)?;
        let mut ctx = cpui::Context::new(Theme::dark());
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut pair);
        }
        if let Some(dir) = std::env::var_os("MATCH_STATS_QA") {
            let mut bytes = b"P6\n840 520\n255\n".to_vec();
            bytes.extend(buf.snapshot().pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
            std::fs::write(std::path::Path::new(&dir).join("live.ppm"), bytes)?;
        }
        for prefix in ["访客", "单/双排", "近 2 场", "常用", "复盘 #12"] {
            let ys: Vec<_> = ctx.accessibility().nodes.iter().filter_map(|(_, n)| {
                n.label().or(n.value())?.starts_with(prefix).then(|| n.bounds().unwrap().y0)
            }).collect();
            eprintln!("live {prefix} {ys:?}");
            assert_eq!(ys.len(), 2);
            assert_eq!(ys[0], ys[1]);
        }
        assert!(ctx.accessibility().nodes.iter().any(|(_, n)| n.label().or(n.value()) == Some("生涯隐藏")));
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
            "我方 · 200",
            "暂无同区",
            "近 2 场 · 胜率 100%",
            "KDA 4.00",
            "胜率 —（0）· KDA —（0）",
            "2 连胜",
            "可能开黑",
            "身份未公开",
            "复盘 #11",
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
        assert_eq!(app.pinned, Some(15));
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
