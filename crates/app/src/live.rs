pub(super) struct RecentMatch {
    pub(super) owner: String,
    pub(super) game: MatchRecord,
    pub(super) snapshot: league_bridge::LiveSnapshot,
    badges: std::collections::HashMap<String, &'static str>,
}

include!("roster_tags.rs");
use league_bridge::{LiveSeat, SeatIdentity};
#[derive(Clone, Copy)]
struct LiveGame<'a> {
    game: &'a MatchRecord,
    temporary: Option<&'a Details>,
}
fn merged_indices<'a>(
    live: &MatchRecord,
    saved: &'a [MatchRecord],
    snapshot: &'a league_bridge::LiveSnapshot,
) -> Vec<usize> {
    let mut seen = std::collections::HashSet::new();
    let mut members = std::collections::HashSet::new();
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
        .enumerate().filter(|(_,row)| {
            let g = row.game;
            core_model::same_platform(&g.platform_id, &live.platform_id)
                && !g.platform_id.eq_ignore_ascii_case("DEMO")
                && !g.source.eq_ignore_ascii_case("demo")
                && g.game_id > 0
                && g.game_creation > 0
                && g.game_id != live.game_id
                && (live.game_creation <= 0 || g.game_creation < live.game_creation)
                && {
                    let mut fresh = seen.insert(g.game_id);
                    for p in &g.participants {
                        fresh |= members.insert((g.game_id, p.puuid.as_str()));
                    }
                    fresh
                }
        })
        .collect();
    games.sort_by_key(|(_,r)| std::cmp::Reverse((r.game.game_creation, r.game.game_id)));
    games.into_iter().map(|(index,_)| index).collect()
}
fn indexed_games<'a>(indices: &[usize], saved: &'a [MatchRecord], snapshot: &'a league_bridge::LiveSnapshot) -> Vec<LiveGame<'a>> {
    indices.iter().map(|&index| {
        if let Some(game) = saved.get(index) {
            LiveGame { game, temporary: None }
        } else {
            let row = &snapshot.games[index - saved.len()];
            LiveGame { game: &row.0, temporary: Some(&row.1) }
        }
    }).collect()
}

#[cfg(test)]
fn merged_games<'a>(live: &MatchRecord, saved: &'a [MatchRecord], snapshot: &'a league_bridge::LiveSnapshot) -> Vec<LiveGame<'a>> {
    indexed_games(&merged_indices(live,saved,snapshot),saved,snapshot)
}

struct Pool {
    live: MatchRecord,
    owner: String,
    saved: usize,
    threshold: usize,
    all_modes: bool,
    count: usize,
    games: std::sync::Weak<Vec<std::sync::Arc<(MatchRecord,Details)>>>,
    evidence: std::sync::Weak<Vec<(String,MatchRecord)>>,
    indices: Vec<usize>,
    labels: std::cell::RefCell<Option<RosterTags>>,
}
fn history_stats(
    hist: &[(LiveGame<'_>, &P)],
    archive: &Records<'_>,
) -> std::cell::RefCell<Details> {
    let mut summary = Details::new();
    for (row, q) in hist {
        let key = participant_key(q);
        if let Some(stats) = row.temporary {
            let mut row = stats.get(&q.puuid).cloned().unwrap_or_default();
            // Older temporary snapshots carry solo kills only on the participant.
            row.entry("soloKills".into()).or_insert(q.solo_kills as f64);
            summary.insert(key, row);
        } else if let Some(stats) = archive.0.get(&key) {
            summary.insert(key, stats.clone());
        }
    }
    std::cell::RefCell::new(summary)
}
fn player_games<'a>(games: &[LiveGame<'a>], id: &str, count: usize) -> Vec<(LiveGame<'a>, &'a P)> {
    let mut seen = Set::new();
    games
        .iter()
        .filter_map(|r| {
            let q = history_player(r.game, id)?;
            seen.insert(r.game.game_id).then_some((*r, q))
        })
        .take(count)
        .collect()
}

#[derive(Default)]
struct CardForm<'a> {
    wins: usize,
    losses: usize,
    summary: (String, String),
    hist: Vec<(LiveGame<'a>, &'a P)>,
    data: std::cell::RefCell<Details>,
    tags: Vec<RosterTag>,
    party: Option<usize>,
    rank: Option<String>,
}
fn saved_target(saved: &[MatchRecord], row: LiveGame<'_>, id: &str) -> Option<usize> {
    if row.temporary.is_some() {
        return None;
    }
    saved.iter().position(|g| {
        core_model::same_platform(&g.platform_id, &row.game.platform_id)
            && g.game_id == row.game.game_id
            && history_player(g, id).is_some()
    })
}
fn history_player<'a>(game: &'a MatchRecord, id: &str) -> Option<&'a P> {
    let mut rows = game.participants.iter().filter(|p| p.puuid == id);
    let p = rows.next()?;
    (rows.next().is_none() && core_model::same_platform(&p.platform_id, &game.platform_id) && p.game_id == game.game_id)
        .then_some(p)
}
fn disclosed(m: &MatchRecord, p: &P) -> bool {
    let id = &p.puuid;
    !m.platform_id.trim().is_empty()
        && !m.platform_id.eq_ignore_ascii_case("DEMO")
        && (p.platform_id.is_empty() || core_model::same_platform(&p.platform_id, &m.platform_id))
        && league_bridge::public_identity(id, id)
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
fn rank_fields_text(fields: Option<&league_bridge::RankFields>, fallback: league_bridge::SoloRank) -> Option<String> {
    let Some(fields) = fields else { return rank_text(fallback) };
    if fields.tier == "UNRANKED" { return Some("未定级".into()); }
    Some(rank_caption(&fields.tier, fields.division.as_deref(), fields.lp))
}

#[test]
fn optional_rank_points() {
    assert_eq!(rank_caption("GOLD", Some("II"), None), "荣耀黄金 II");
    assert_eq!(rank_caption("GOLD", Some("II"), Some(53)), "荣耀黄金 II · 53 胜点");
}

fn rank_text(rank: league_bridge::SoloRank) -> Option<String> {
    use league_bridge::SoloRank::*;
    Some(match rank {
        NotLoaded | Unknown | Failed => return None,
        Unranked => "未定级".into(),
        Ranked { tier, division, lp } => rank_caption(&tier, division.as_deref(), Some(lp)),
    })
}
fn rank_caption(tier: &str, division: Option<&str>, lp: Option<u32>) -> String {
    let tier = match tier {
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
        _ => tier,
    };
    let grade = division.map(|d| format!(" {d}")).unwrap_or_default();
    let points = lp.map(|v| format!(" · {v} 胜点")).unwrap_or_default();
    format!("{tier}{grade}{points}")
}

fn usable_name(p: &league_bridge::InGamePlayer) -> bool {
    !p.display_name.trim().is_empty() && !p.display_name.contains(char::is_control)
}

impl Dashboard {
    fn seat_label(&self, live: &MatchRecord, p: &P, seat: Option<&LiveSeat>,
                  snapshot: &league_bridge::LiveSnapshot) -> String {
        self.resolved_label(live, p, seat, snapshot).unwrap_or_else(|| "获取姓名中…".into())
    }

    fn resolved_label(&self, live: &MatchRecord, p: &P, seat: Option<&LiveSeat>,
                      snapshot: &league_bridge::LiveSnapshot) -> Option<String> {
        if !p.platform_id.is_empty() && !core_model::same_platform(&p.platform_id, &live.platform_id) {
            return Some("匿名玩家".into());
        }
        match seat.map(|s| &s.identity) {
            Some(SeatIdentity::Hidden) => return Some("匿名玩家".into()),
            Some(SeatIdentity::DisplayOnly(n)) => return Some(n.clone()),
            _ => {}
        }
        if disclosed(live, p) && league_bridge::public_identity(&p.puuid, &p.riot_name) {
            return Some(name(p));
        }
        // The game client has no seat indices. Only join unique team/champion pairs.
        if p.team_id > 0 && p.champion_id > 0 && self.sidebar_verified && (self.live_frame != 0
                || self.recent.as_ref().is_some_and(|r| r.owner == self.account
                    && r.game.game_id == live.game_id
                    && core_model::same_platform(&r.game.platform_id, &live.platform_id)))
            && self.connected.is_some() && !self.account.is_empty()
            && live.participants.iter().filter(|q| q.team_id == p.team_id && q.champion_id == p.champion_id).count() == 1
        {
            let hero = self.champion_name(p.champion_id);
            let mut matches = snapshot.game_players.iter().filter(|q| usable_name(q)
                && i64::from(q.team_id) == p.team_id && !q.champion_name.is_empty()
                && Dashboard::localized_title(&q.champion_name) == hero);
            if let Some(q) = matches.next() && matches.next().is_none()
                && seat.is_none_or(|s| s.is_self == q.is_self) {
                return Some(q.display_name.clone());
            }
        }
        None
    }
}

// Keep the game's display data entirely separate from client roster actions.
fn game_names_panel(ui: &mut Ui, players: &[league_bridge::InGamePlayer], width: i32) {
    ui.heading("游戏内公开名单");
    let mut teams: Vec<_> = players
        .iter()
        .filter(|p| usable_name(p))
        .map(|p| p.team_id)
        .collect();
    teams.sort_unstable();
    teams.dedup();
    teams.sort_by_key(|id| !players.iter().any(|p| p.is_self && p.team_id == *id));
    let max = teams
        .iter()
        .map(|id| {
            players
                .iter()
                .filter(|p| usable_name(p) && p.team_id == *id)
                .count()
        })
        .max()
        .unwrap_or(1);
    let layout = live_layout(width, teams.len(), max);
    let card_width = layout.card_width;
    for &team in &teams {
        ui.heading(if players.iter().any(|p| p.is_self && p.team_id == team) {
            "我方".to_owned()
        } else if teams.len() == 2 && players.iter().any(|p| p.is_self) {
            "对手".to_owned()
        } else {
            format!("队伍 {team}")
        });
        let entries: Vec<_> = players
            .iter()
            .filter(|p| usable_name(p) && p.team_id == team)
            .collect();
        for chunk in entries.chunks(layout.cards_per_row) {
            ui.row().items_stretch().gap(CARD_GAP).children(|ui| {
                for p in chunk {
                    ui.card().w(card_width).p(8).gap(4).children(|ui| {
                        ui.text(&p.display_name)
                            .font_bold()
                            .w_fill()
                            .truncate()
                            .tooltip(&p.display_name);
                        ui.row().items_center().gap(6).children(|ui| {
                            if p.is_self {
                                ui.text("本人").font_bold();
                            }
                            let title = Dashboard::localized_title(&p.champion_name);
                            ui.text(title)
                                .w(card_width - 64)
                                .muted()
                                .truncate()
                                .tooltip(title);
                        });
                    });
                }
            });
        }
    }
}

impl Dashboard {
    fn live_card(
        &self,
        ui: &mut Ui,
        live: &MatchRecord,
        badges: &PrivacyBadges,
        seat: Option<&LiveSeat>,
        available: i32,
        p: &P,
        snapshot: &league_bridge::LiveSnapshot,
        archive: &Records<'_>,
        games: &[LiveGame<'_>],
        labels: &RosterTags,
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
        let (_, identity) = ui.row().items_start().gap(8).children_with_response(|ui| {
            if p.champion_id > 0 {
                self.icon(ui, "champion", p.champion_id, 42);
            }
            ui.column()
                .min_h(42)
                .w((width - 42. - 154. - 16.).max(116.))
                .gap(3)
                .children(|ui| {
                    if public {
                        let label = self.seat_label(live, p, seat, snapshot);
                        ui.text(&label)
                            .w_fill()
                            .font_semibold()
                            .truncate()
                            .tooltip(&label);
                    } else if let Some(SeatIdentity::DisplayOnly(label)) = seat.map(|s| &s.identity)
                    {
                        ui.text(label)
                            .w_fill()
                            .font_bold()
                            .truncate()
                            .tooltip(label);
                    }
                    ui.row().items_center().gap(5).children(|ui| {
                        if p.champion_id > 0 {
                            ui.text(self.hero_label(p.champion_id)).muted();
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
                    if let Some(rank) = rank_fields_text(self.worker.as_ref().and_then(|w| w.live_rank_fields(&live, &p.puuid)).as_ref(), snapshot.solo_rank(&p.puuid)) {
                        let label = format!("单/双排 · {rank}");
                        if label.chars().count() > 12 {
                            ui.text("单/双排").muted();
                            ui.text(rank).font_semibold();
                        } else {
                            ui.text(label).muted();
                        }
                    }
                    badges.draw(ui, p);
                });
            }
        });
        if !public {
            return;
        }
        if identity.clicked() { *public_player = Some(p.clone()); }
        let hist = player_games(games, &p.puuid, self.automation.count);
        if !self.automation.history || self.account.is_empty() {
            return;
        }
        let Some(_) = hist.first() else {
            ui.text("暂无同区战绩").muted();
            return;
        };
        let h = hist.iter().map(|(_, q)| *q).collect::<Vec<_>>();
        let cache = history_stats(&hist, archive);
        let records = Records::new(cache.borrow());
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
            .filter_map(|q| records.win(q))
            .take_while(|&win| win)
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
            let mut line = format!("常用 {} · {} 场", self.hero_label(*id), v.len());
            if wins(v) > 0 {
                line.push_str(&format!(" · 胜率 {}（{}）", records.stats(v).0, wins(v)));
            }
            ui.text(line).text_size(13).muted();
        }
        if self.worker.is_none() && hist.iter().any(|(row, _)| row.temporary.is_none())
            && ui.button("玩家档案与战绩").clicked()
        {
            *public_player = Some(p.clone());
        }
        let mut recent = |ui: &mut Ui| {
            for &(i, q) in hist.iter().take(3) {
                let outcome = records.compact_result(q);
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
                    self.result_sheet(ui, key, p, i.game, q, &date, outcome, &records, public_player);
                }
                let label = format!(
                    "#{} · {outcome} · {} · {}",
                    i.game.game_id,
                    self.hero_label(q.champion_id),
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
        let mut related_player = None;
        let mut relations = |ui: &mut Ui| {
            let mut heading = false;
            for other in live
                .participants
                .iter()
                .filter(|r| r.puuid != p.puuid && disclosed(live, r))
            {
                let mut ally = 0;
                let mut vs = 0;
                for &(i, q) in &hist {
                    if let Some(r) = games.iter()
                        .filter(|r| r.game.game_id == i.game.game_id)
                        .find_map(|r| history_player(r.game, &other.puuid))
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
                if let Some(relation) = labels.live_relation(&p.puuid, &other.puuid, ally, vs) {
                    if !heading {
                        ui.text("近期相遇").font_bold();
                        heading = true;
                    }
                    ui.row().items_center().gap(8).children(|ui| {
                        badges.draw(ui, other);
                        ui.text(&relation).w(182).font_semibold();
                        let label = format!("与 {}", name(other));
                        let (_, person) = ui.row().children_with_response(|ui| {
                            ui.text(&label).w(190).truncate().tooltip(&label);
                        });
                        if person.clicked() { related_player = Some(other.clone()); }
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
        if related_player.is_some() { *public_player = related_player; }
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
        target: &mut Option<P>,
    ) {
        ui.sheet(key).title("单场结算").size(400.).children(|ui| {
            if ui.button("返回阵容").clicked() {
                ui.close_dialog(key);
            }
            let (_, person) = ui.column().children_with_response(|ui| {
                ui.text(name(p))
                    .font_bold()
                    .w(336)
                    .truncate()
                    .tooltip(name(p));
                ui.text(format!("#{}  {date}", game.game_id)).muted();
                ui.row().items_center().gap(8).children(|ui| {
                    self.icon(ui, "champion", q.champion_id, 36);
                    ui.text(self.hero_label(q.champion_id));
                    ui.heading(if outcome == "重" { "重开" } else { outcome });
                    ui.text(records.score(q));
                });
            });
            if person.clicked() {
                ui.close_dialog(key);
                *target = Some(p.clone());
            }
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
    pub(super) fn remember_live(&mut self) {
        let Some(worker) = self.worker.as_ref() else { return; };
        if worker.match_stage() == league_bridge::MatchStage::Draft || !self.automation.history {
            self.recent = None;
            return;
        }
        if !worker.match_started() { return; }
        let Some(m) = &self.live else { return; };
        if m.game_id <= 0 || self.verified_player(m).is_none() { return; }
        if let Some(snapshot) = worker.live_snapshot(&self.account, m, self.live_frame) {
            self.save_recent(m.clone(), snapshot);
        }
    }

    pub(super) fn save_recent(&mut self, mut game: MatchRecord, mut snapshot: league_bridge::LiveSnapshot) {
        if self.verified_player(&game).is_none() || game.game_id <= 0
            || game.participants.len() != snapshot.seats.len()
            || !game.participants.iter().zip(&snapshot.seats).any(|(p,s)| {
                s.is_self && s.identity != SeatIdentity::Hidden && p.puuid == self.account && disclosed(&game, p)
            })
        { return; }
        let badges = self.privacy_badges(&game, BadgeView::Live).0.into_iter()
            .map(|(id, label)| (id.to_owned(), label)).collect();
        if let Some(old) = self.recent.as_ref().filter(|r| {
            r.owner == self.account && r.game.game_id == game.game_id
                && core_model::same_platform(&r.game.platform_id, &game.platform_id)
        }) {
            use league_bridge::{CombatGap, SoloRank};
            if old.game.participants.len() > game.participants.len() {
                return;
            }
            for i in 0..game.participants.len() {
                let p = &game.participants[i];
                if snapshot.seats[i].identity == SeatIdentity::Hidden || !disclosed(&game, p) {
                    continue;
                }
                let Some((j, prior)) = old.game.participants.iter().enumerate().find(|(_, q)| q.puuid == p.puuid)
                    else { continue };
                if old.snapshot.seats[j].identity == SeatIdentity::Hidden || !disclosed(&old.game, prior) {
                    continue;
                }
                if !matches!(snapshot.solo_ranks.get(&p.puuid), Some(SoloRank::Ranked { .. } | SoloRank::Unranked))
                    && let Some(rank @ (SoloRank::Ranked { .. } | SoloRank::Unranked)) = old.snapshot.solo_ranks.get(&p.puuid)
                {
                    snapshot.solo_ranks.insert(p.puuid.clone(), rank.clone());
                }
                if let Some(Ok(stats)) = old.snapshot.combat.get(j)
                    && !matches!(snapshot.combat.get(i), Some(Ok(_) | Err(CombatGap::Restricted)))
                {
                    snapshot.combat.resize(game.participants.len(), Err(CombatGap::Unavailable));
                    snapshot.combat[i] = Ok(stats.clone());
                }
                let p = &mut game.participants[i];
                if p.riot_name.trim().is_empty() && !prior.riot_name.trim().is_empty() {
                    p.riot_name.clone_from(&prior.riot_name);
                    p.riot_tag.clone_from(&prior.riot_tag);
                }
            }
        }
        snapshot.fill_history_names(&mut game);
        self.recent = Some(RecentMatch { game, snapshot, badges, owner: self.account.clone() });
    }

    pub(super) fn recent_view(&mut self, ui: &mut Ui) {
        if let Some(r) = &self.recent {
            self.render_live(ui, r.game.clone(), &r.snapshot.clone());
        }
    }

    pub(super) fn live_mode_tabs(&mut self, ui: &mut Ui) {
        ui.segmented(&mut self.automation.all_modes).small().children(|group| {
            group.item(false, "当前模式");
            group.item(true, "全部模式");
        });
    }

    pub(super) fn live_mode_label(&self, ui: &mut Ui) {
        if let Some(live) = &self.live {
            let mut label = match_mode(live);
            if self.automation.history {
                label.push_str(&format!(" · 近 {} 场", self.automation.count));
            }
            let bg = ui.theme().muted;
            ui.row().rounded(10).px(9).h(28).items_center().bg(bg).children(|ui| {
                ui.text(label).muted().text_size(12);
            });
        }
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
        let mut live = live;
        if self.worker.is_some() && snapshot.is_none() {
            self.live_focus = None;
            ui.text("等待阵容更新");
            for p in &mut live.participants {
                p.puuid.clear();
                p.riot_name.clear();
                p.riot_tag.clear();
            }
        }
        let mut snapshot = snapshot.unwrap_or_default();
        if !self.automation.history {
            snapshot.games = Default::default();
        }
        snapshot.fill_history_names(&mut live);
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
        combat_summary(ui,c);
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

    fn roster_card(
        &self,
        ui: &mut Ui,
        live: &MatchRecord,
        p: &P,
        seat: Option<&LiveSeat>,
        index: usize,
        width: i32,
        snapshot: &league_bridge::LiveSnapshot,
        form: &CardForm<'_>,
        visual_rows: usize,
        lines: usize,
        ranked: bool,
        target: &mut Option<P>,
    ) -> bool {
        let public = disclosed(live, p);

        let mine = seat.map_or(public && self.account == p.puuid, |s| {
            s.is_self && s.identity != SeatIdentity::Hidden
        });
        let label = self.seat_label(live, p, seat, snapshot);
        let hero = if p.champion_id > 0 {
            self.hero_label(p.champion_id)
        } else {
            "待选".into()
        };
        let t = ui.theme();
        let compact = width < 194;
        let party = form.party;
        let card = ui
            .column()
            .w(width)
            .min_h(110)
            .p(4)
            .rounded(5)
            .gap(2)
            .bg(t.surface)
            .border(
                1,
                party
                    .map(squad_color)
                    .unwrap_or(if mine { t.accent } else { t.border }),
            );
        let card = if public {
            card.hover(|s| s.bg(t.muted))
        } else {
            card
        };
        let mut preview = None;
        let (_, hit) = card.children_with_response(|ui| {
            let (_, identity) = ui.row().items_center().gap(6).children_with_response(|ui| {
                self.icon(ui, "champion", p.champion_id, 30);
                ui.column().w(width - 54).gap(0).children(|ui| {
                    if !label.is_empty() {
                        ui.text(&label)
                            .w_fill()
                            .font_bold()
                            .text_size(13)
                            .truncate()
                            .tooltip(&label);
                    }
                    ui.row().items_center().gap(4).children(|ui| {
                        if mine {
                            ui.text("我").font_bold().text_size(12).text_color(t.accent);
                        }
                        let text = ui.text(&hero);
                        let text = if label.is_empty() {
                            text.font_bold()
                        } else {
                            text
                        };
                        text.text_size(12)
                            .w(if mine { width - 74 } else { width - 54 })
                            .truncate()
                            .tooltip(&hero);
                    });
                });
            });
            if public && identity.clicked() { *target = Some(p.clone()); }
            if snapshot.combat.len() == live.participants.len() {
                self.combat_line(ui, snapshot, index, false);
            }
            if let Some(rank) = &form.rank {
                let line = format!("单/双排 · {rank}");
                ui.text(if compact { rank } else { &line })
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .truncate()
                    .tooltip(&line);
            } else if ranked {
                ui.row().h(15).children(|_| {});
            }
            let hist = &form.hist;
            if hist.is_empty() {
                if public && self.automation.history && let Some(worker) = &self.worker {
                    use league_bridge::PlayerFetchStatus::*;
                    let status = match worker.player_fetch_status(&p.puuid) {
                        Loading => "加载中", Retrying => "重试中", Failed => "查询失败",
                        Hidden => "战绩受限", Ready => "暂无战绩",
                    };
                    if !form.tags.iter().any(|tag| tag.0 == status) {
                        ui.text(status).muted().text_size(12);
                    }
                }
                compact_tags(ui, &form.tags, width - 10, 0);
                return;
            }
            let data = &form.data;
            let stats = Records::new(data.borrow());
            let (wins, losses) = (form.wins, form.losses);
            let (wr, k) = &form.summary;
            if wins + losses > 0 || k != "—" {
                ui.row().gap(5).items_center().children(|ui| {
                    if wins + losses > 0 {
                        ui.text(wr)
                            .text_size(12)
                            .font_bold()
                            .text_color(if wins >= losses { t.success } else { t.danger });
                        ui.text(format!("{wins}胜 {losses}负"))
                            .text_size(11)
                            .muted();
                    }
                    if k != "—" {
                        ui.text(format!("KDA {k}")).text_size(11).font_semibold();
                    }
                });
            }
            compact_tags(ui, &form.tags, width - 10, lines);
            let mut pool = std::collections::BTreeMap::new();
            for (_, q) in hist {
                if q.champion_id > 0 {
                    *pool.entry(q.champion_id).or_insert(0) += 1;
                }
            }
            let mut pool = pool.into_iter().collect::<Vec<_>>();
            pool.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            if !pool.is_empty() {
                ui.row()
                    .items_center()
                    .gap(if compact { 3 } else { 5 })
                    .children(|ui| {
                        ui.text("常用").muted().text_size(12);
                        for (id, _) in pool.into_iter().take(5) {
                            self.icon(ui, "champion", id, 18);
                        }
                    });
            }
            let scope = ("live", &self.account, &live.platform_id, live.game_id, self.live_frame, &p.puuid);
            ui.key(scope, |ui| {
                // Reserve page chrome, team heading, player summary and actual tag rows.
                let header = 122 + lines as i32 * 16 - if ranked { 0 } else { 17 };
                let height = roster_history_height(ui, 88, header, hist.len(), visual_rows);
                let result_key = |id| (
                    "roster_result", &self.account, &live.platform_id, live.game_id,
                    self.live_frame, &p.puuid, id,
                );
                for (r, q) in hist {
                    let key = result_key(r.game.game_id);
                    if ui.is_dialog_open(key) {
                        let date = start_label(r.game.game_creation, true);
                        let result = stats.compact_result(q);
                        self.result_sheet(ui, key, p, r.game, q, &date, result, &stats, target);
                    }
                }
                ui.list(hist.len())
                    .h(height)
                    .row_height(26)
                    .row_key(|i| hist[i].0.game.game_id)
                    .show(|ui, i| {
                        let (r, q) = hist[i];
                        let key = result_key(r.game.game_id);
                        let color = match stats.win(q) {
                            Some(true) => Color::hex(0x428bff),
                            Some(false) => t.danger,
                            None => t.border,
                        };
                        let date = start_label(r.game.game_creation, true);
                        let (_, row) = ui.row()
                            .w_fill()
                            .px(2)
                            .py(0)
                            .gap(4)
                            .rounded(3)
                            .bg(color.alpha(0.19))
                            .hover(|s| s.bg(color.alpha(0.30)))
                            .items_center()
                            .children_with_response(|ui| {
                                ui.text(stats.compact_result(q)).text_size(10);
                                self.icon(ui, "champion", q.champion_id, 20);
                                ui.column().gap(0).line_height(12).children(|ui| {
                                    ui.text(core_model::queue_short_name(r.game.queue_id, None)).text_size(10).w(63).truncate();
                                    if !date.is_empty() {
                                        ui.text(date).text_size(10).muted();
                                    }
                                });
                                ui.spacer();
                                ui.column().gap(0).line_height(12).children(|ui| {
                                    ui.text(stats.score(q)).text_size(11).font_semibold();
                                    if stats.conversion(q).is_some() {
                                        stats.draw_conversion(ui, q, 0);
                                    }
                                });
                            });
                        if row.clicked() {
                            preview = Some(key);
                        }
                    });
            });
        });
        if let Some(key) = preview {
            ui.open_dialog(key);
            return false;
        }
        public && target.is_none() && hit.clicked()
    }

    fn render_live(
        &mut self,
        ui: &mut Ui,
        live: MatchRecord,
        snapshot: &league_bridge::LiveSnapshot,
    ) {
        let mut live = live;
        let mut seats = snapshot.seats.clone();
        if seats.len() != live.participants.len() && !seats.is_empty() {
            // A partial positional array cannot identify which seat is missing.
            seats.clear();
            self.live_focus = None;
            ui.text("等待阵容更新");
        }
        for (p, seat) in live.participants.iter_mut().zip(&mut seats) {
            if !p.platform_id.is_empty() && !core_model::same_platform(&p.platform_id, &live.platform_id) {
                seat.is_self = false;
                seat.identity = SeatIdentity::Hidden;
            }
            if seat.identity == SeatIdentity::Hidden {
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
                        && (p.platform_id.is_empty() || core_model::same_platform(&p.platform_id, &live.platform_id))
                })
                .map(|(p, _)| p)
        };
        let width = (ui.available_width() as i32 - 20).max(1);
        let show_names = self.automation.history
            && self.connected.is_some()
            && self.live_frame != 0
            && self.sidebar_verified
            && !self.account.is_empty()
            && !live.platform_id.is_empty()
            && snapshot.game_players.iter().any(usable_name)
            && live.participants.iter().enumerate().any(|(i, p)| {
                seats.get(i).is_none_or(|s| s.identity != SeatIdentity::Hidden)
                    && self.resolved_label(&live, p, seats.get(i), snapshot).is_none()
            });
        let mut jump = None;
        let mut public_player = None;
        let scroll = ui.scroll().fill();
        scroll.children(|ui| {
            ui.column().gap(5).children(|ui| {
                let separate = show_names && snapshot.combat.iter().any(|c| c.is_ok());
                if separate
                    && self.live_focus.is_none()
                    && ui
                        .button(if self.roster_names {
                            "返回阵容"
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
                    game_names_panel(ui, &snapshot.game_players, width);
                    return;
                }
                if show_names && self.live_focus.is_none() {
                    game_names_panel(ui, &snapshot.game_players, width);
                }
                if live.participants.is_empty() && snapshot.missing_players.is_empty() {
                    ui.text("暂无实时阵容");
                    return;
                }
                if let Some(worker) = &self.worker {
                    let retry = seats
                        .iter()
                        .enumerate()
                        .filter(|(i, s)| {
                            s.identity == SeatIdentity::Pending
                                && worker.can_retry_pending_name(
                                    &self.account,
                                    self.live_frame,
                                    *i,
                                )
                        })
                        .map(|(i, _)| i)
                        .collect::<Vec<_>>();
                    if !retry.is_empty() && ui.button("重试姓名查询").clicked() {
                        for i in retry {
                            worker.retry_pending_name(&self.account, self.live_frame, i);
                        }
                    }
                }
                let enabled = self.automation.history && !self.account.is_empty();
                let games_version = std::sync::Arc::downgrade(&snapshot.games);
                let evidence_version = std::sync::Arc::downgrade(&snapshot.evidence);
                let old = self.live_details.borrow().pool.clone();
                let cached = old.filter(|p| p.live == live && p.owner == self.account
                    && p.all_modes == self.automation.all_modes && p.threshold == self.min && p.count == self.automation.count
                    && p.saved == self.games.len() && p.games.ptr_eq(&games_version)
                    && p.evidence.ptr_eq(&evidence_version));
                let refresh = cached.is_none();
                let pool = cached.unwrap_or_else(|| {
                    let pool = std::rc::Rc::new(Pool {
                        live: live.clone(), owner: self.account.clone(), threshold: self.min, all_modes: self.automation.all_modes,
                        count: self.automation.count, saved: self.games.len(), games: games_version,
                        evidence: evidence_version, labels: Default::default(),
                        indices: if enabled { merged_indices(&live,&self.games,snapshot) } else { vec![] },
                    });
                    self.live_details.borrow_mut().pool = Some(pool.clone());
                    pool
                });
                let all_games = indexed_games(&pool.indices,&self.games,snapshot);
                let games: Vec<_> = all_games.iter().copied().filter(|r| {
                    pool.all_modes || live.queue_id <= 0 || r.game.queue_id == live.queue_id
                }).collect();
                let records = if self.details.borrow().is_some() {
                    Self::records(&self.db, &self.games, &self.details)
                } else {
                    if refresh { self.prepare_roster(&live, &all_games); }
                    Records::new(std::cell::Ref::map(self.live_details.borrow(), |c| {
                        &c.summary
                    }))
                };
                let mut stored = pool.labels.borrow_mut();
                let labels = stored.get_or_insert_with(|| {
                    let temporary: std::collections::HashMap<_, _> = all_games.iter()
                        .filter_map(|row| row.temporary.map(|data| (row.game, data)))
                        .flat_map(|(game, data)| game.participants.iter().filter(|p| p.puuid == self.account)
                            .map(move |p| (std::ptr::from_ref(p), data)))
                        .collect();
                    let mut labels = RosterTags::build(
                        &live,
                        &self.account,
                        all_games.iter().map(|r| r.game),
                        self.min,
                        true, false,
                        |p| {
                            temporary.get(&std::ptr::from_ref(p)).map_or_else(
                                || records.result_of(p),
                                |data| core_model::participant_result(p, Some(data)),
                            )
                        },
                    );
                    labels.apply_live_party(&live, snapshot.evidence.iter()
                        .filter(|(_,g)| enabled && (pool.all_modes || live.queue_id <= 0 || g.queue_id == live.queue_id))
                        .map(|(_,g)| g), self.min);
                    labels
                });
                if let Some((account, platform, id, who)) = &self.live_focus {
                    if account == &self.account
                        && core_model::same_platform(&platform, &live.platform_id)
                        && *id == live.game_id
                        && let Some((index, p)) = live
                            .participants
                            .iter()
                            .enumerate()
                            .find(|(_, p)| &p.puuid == who && disclosed(&live, p))
                    {
                        let badges = self.privacy_badges(&live, BadgeView::Live);
                        let back = ui.button("返回双方阵容").clicked();
                        if snapshot.combat.len() == live.participants.len() {
                            self.combat_line(ui, snapshot, index, true);
                        }
                        self.live_card(
                            ui,
                            &live,
                            &badges,
                            seats.get(index),
                            width,
                            p,
                            snapshot,
                            &records,
                            &games,
                            labels,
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
                let badges = self.privacy_badges(&live, BadgeView::Live);
                for (index, p) in live.participants.iter().enumerate() {
                    if labels.party.contains_key(&p.puuid) {
                        labels.names.insert(p.puuid.clone(), self.seat_label(&live, p, seats.get(index), snapshot));
                    }
                }
                let mut teams = live
                    .participants
                    .iter()
                    .map(|p| p.team_id)
                    .collect::<Vec<_>>();
                let missing: Vec<_> = snapshot.missing_players.iter().filter(|q|
                    !live.participants.iter().any(|p| (p.team_id,p.champion_id)==(q.team_id,q.champion_id))
                ).collect();
                teams.extend(missing.iter().map(|q| q.team_id));
                teams.sort_unstable();
                teams.dedup();
                let own = me.and_then(known_team);
                if let Some(team) = own {
                    teams.sort_by_key(|t| *t != team);
                }

                let mut selected = None;
                let count = |team| live.participants.iter().filter(|p| p.team_id == team).count()
                    + missing.iter().filter(|p| p.team_id == team).count();
                let max = teams.iter().copied().map(count).max().unwrap_or(1);
                let layout = live_layout(width, teams.len(), max);
                let multi = layout.pod_chrome;
                let card_width = layout.card_width;
                for row in teams.chunks(layout.team_cols) {
                  ui.row().gap(POD_GAP).items_stretch().children(|ui| {
                  for &team in row {
                    let team_width = (card_width + CARD_GAP) * layout.cards_per_row as i32 - CARD_GAP;
                    let t = ui.theme();
                    let group = ui.column().w(team_width + if multi { POD_PAD } else { 0 }).gap(3);
                    let group = if multi {
                        let mine = own == Some(team);
                        group.p(POD_PAD / 2).rounded(8)
                            .border(1, if mine { t.accent } else { t.border })
                            .bg(if mine { t.accent } else { t.muted }.alpha(0.09))
                    } else { group };
                    group.children(|ui| {
                        let relative = !multi && live.source == "relative" && matches!(team, 1 | 2);
                        let ally = if relative {
                            team == 1
                        } else {
                            own == Some(team)
                        };
                        let label = if ally {
                            "我方".to_owned()
                        } else if relative || (own.is_some() && teams.len() == 2 && team > 0) {
                            "对手".to_owned()
                        } else if teams.len() == 1 {
                            "阵容".to_owned()
                        } else if teams.len() == 2 {
                            format!("队伍 {}", if team == teams[0] { 1 } else { 2 })
                        } else {
                            team_label(&live, team)
                        };
                        let roster: Vec<_> = live
                            .participants
                            .iter()
                            .enumerate()
                            .filter(|(_, p)| p.team_id == team)
                            .collect();
                        let t = ui.theme();
                        let mut rates = Vec::new();
                        let mut ratios = Vec::new();
                        let public: Vec<_> = roster
                            .iter()
                            .map(|(_, p)| *p)
                            .filter(|p| disclosed(&live, p))
                            .collect();
                        let forms: Vec<_> = roster
                            .iter()
                            .map(|(_, p)| {
                                if !disclosed(&live, p) {
                                    return CardForm::default();
                                }
                                let hist = player_games(&games, &p.puuid, self.automation.count);
                                let data = history_stats(&hist, &records);
                                let stats = Records::new(data.borrow());
                                let h = hist.iter().map(|(_, q)| *q).collect::<Vec<_>>();
                                let mut wins = 0;
                                let mut losses = 0;
                                for win in h.iter().filter_map(|q| stats.win(q)) {
                                    if win { wins += 1 } else { losses += 1 }
                                }
                                let k = mean(h.iter().filter_map(|q| stats.ratio(q)));
                                let w = (wins + losses > 0).then(|| wins as f64 / (wins + losses) as f64);
                                rates.extend(h.iter().filter_map(|p| stats.win(p)).map(|win| u8::from(win) as f64));
                                ratios.extend(k);
                                let mut tags = Vec::new();
                                if let Some(&badge) = badges.0.get(p.puuid.as_str()) {
                                    tags.push((badge.to_owned(), t.foreground, None));
                                }
                                let party = labels.party.get(&p.puuid).copied();
                                if let Some(i) = party {
                                    tags.push((format!("小队 {}", squad(i)), squad_color(i), Some(labels.party_tip(self, &live, i))));
                                }
                                if let Some(&text) = labels.met.get(&p.puuid) {
                                    tags.push((text.to_owned(), t.warning, Some(labels.encounter_tip(self, &p.puuid, &records))));
                                }
                                tags.extend(flash_tag(!self.automation.hide_flash_tag, hist.iter().map(|(r, q)| (r.game, *q)), &stats));
                                tags.extend(form_tags(self, hist.iter().map(|(r, q)| (r.game, *q)), &stats, &t));
                                drop(stats);
                                let rank = rank_fields_text(self.worker.as_ref().and_then(|w| w.live_rank_fields(&live, &p.puuid)).as_ref(), snapshot.solo_rank(&p.puuid));
                                CardForm {
                                    wins,
                                    losses,
                                    summary: format_rates(w, k),
                                    hist,
                                    data,
                                    tags,
                                    party,
                                    rank,
                                }
                            })
                            .collect();
                        let lines = forms
                            .iter()
                            .map(|f| tag_lines(&f.tags, card_width - 10, |_| {}))
                            .max()
                            .unwrap_or(0);
                        let ranked = forms.iter().any(|f| f.rank.is_some());
                        ui.row().items_center().gap(9).children(|ui| {
                            let label = if !multi && roster.iter().any(|(_,p)| p.placement.is_some()) {
                                team_label(&live,team)
                            } else {label};
                            ui.text(label)
                                .font_bold()
                                .text_size(14)
                                .text_color(if ally { t.accent } else { t.danger });
                            let (w, k) =
                                format_rates(mean(rates.into_iter()), mean(ratios.into_iter()));
                            if w != "—" {
                                ui.text(w).text_size(12).font_bold();
                            }
                            if k != "—" {
                                ui.text(format!("KDA {k}")).text_size(12);
                            }
                            labels.header(self, &live, ui, &public);
                        });
                        enum Entry<'a, 'b> {
                            Seat((usize, &'a P), &'a CardForm<'b>),
                            Gap(&'a league_bridge::MissingLivePlayer),
                        }
                        let entries: Vec<_> = roster
                            .into_iter()
                            .zip(&forms)
                            .map(|(p, f)| Entry::Seat(p, f))
                            .chain(
                                missing
                                    .iter()
                                    .copied()
                                    .filter(|p| p.team_id == team)
                                    .map(Entry::Gap),
                            )
                            .collect();
                        for chunk in entries.chunks(layout.cards_per_row) {
                            ui.row().items_stretch().gap(CARD_GAP).children(|ui| {
                                for entry in chunk {
                                    match *entry {
                                        Entry::Seat((index, p), form) => {
                                            if self.roster_card(
                                                ui,
                                                &live,
                                                p,
                                                seats.get(index),
                                                index,
                                                card_width,
                                                snapshot,
                                                form,
                                                layout.visual_rows,
                                                lines,
                                                ranked,
                                                &mut public_player,
                                            ) {
                                                selected = Some((
                                                    self.account.clone(),
                                                    live.platform_id.clone(),
                                                    live.game_id,
                                                    p.puuid.clone(),
                                                ));
                                            }
                                        }
                                        Entry::Gap(p) => {
                                            ui.card().w(card_width).p(8).gap(5).children(|ui| {
                                                self.icon(ui, "champion", p.champion_id, 42);
                                                if !p.display_name.is_empty() {
                                                    ui.text(&p.display_name).font_bold().truncate();
                                                }
                                                ui.text(&p.champion_name).muted();
                                                if let Some(c) = &p.combat {
                                                    combat_summary(ui, c);
                                                }
                                            });
                                        }
                                    }
                                }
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
            self.open_player(&live, &p);
            ui.request_repaint();
        } else if let Some((i, id)) = jump {
            self.previous_player = None;
            self.show_game(self.game_key(i).unwrap(), id, false);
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
    fn recent_preserves_complete_roster_and_valid_fields() -> Result<()> {
        use league_bridge::{LiveSeat, LiveSnapshot, LiveCombat, SoloRank};
        let mut app = Dashboard::demo_fixture()?;
        let mut game = app.games.remove(0);
        game.platform_id = "HN1".into();
        game.game_id = 421;
        assert_eq!(game.participants.len(), 10);
        for (i, p) in game.participants.iter_mut().enumerate() {
            p.platform_id = "HN1".into();
            p.puuid = format!("test-{i}");
            p.riot_name = format!("队员{i}");
        }
        app.apply_events([BridgeEvent::Account("test-0".into()),
            BridgeEvent::Connected("HN1".into(), "队员0".into())]);
        let mut frame = LiveSnapshot {
            seats: (0..10).map(|i| LiveSeat { identity: SeatIdentity::Public, is_self: i == 0 }).collect(),
            combat: vec![Ok(LiveCombat::default()); 10],
            ..Default::default()
        };
        frame.solo_ranks.insert("test-1".into(), SoloRank::Unranked);
        app.save_recent(game.clone(), frame.clone());
        frame.combat.clear();
        frame.solo_ranks.clear();
        game.participants[1].riot_name.clear();
        game.participants.swap(1, 2);
        app.save_recent(game.clone(), frame.clone());
        game.participants.pop();
        frame.seats.pop();
        app.save_recent(game, frame);
        let r = app.recent.unwrap();
        assert_eq!(r.game.participants.len(), 10);
        assert_eq!(r.game.participants[2].riot_name, "队员1");
        assert!(r.snapshot.combat[2].is_ok());
        assert!(matches!(r.snapshot.solo_ranks["test-1"], SoloRank::Unranked));
        Ok(())
    }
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
    fn dynamic_layout_matrix() {
        for (teams, members, width, cols, cards, rows) in [
            (6, 3, 800, 1, 3, 6),
            (6, 3, 1280, 2, 3, 3),
            (6, 3, 1920, 3, 3, 2),
            (6, 3, 2400, 3, 3, 2),
            (8, 2, 1280, 2, 2, 4),
            (8, 2, 1920, 4, 2, 2),
            (4, 3, 1920, 2, 3, 2),
            (1, 4, 1280, 1, 4, 1),
            (2, 3, 1280, 1, 3, 2),
            (2, 6, 1280, 1, 6, 2),
            (2, 6, 960, 1, 3, 4),
            (2, 5, 1280, 1, 5, 2),
            (2, 5, 720, 1, 3, 4),
        ] {
            let l = live_layout(width, teams, members);
            assert_eq!(
                (l.team_cols, l.cards_per_row, l.visual_rows),
                (cols, cards, rows),
                "{l:?}"
            );
            assert_eq!(l.pod_chrome, teams > 2);
            assert!((172..=300).contains(&l.card_width));
            if teams == 1 {
                assert_eq!(l.card_width, 300);
            }
        }
        for width in 162..=2400 {
            for (teams, members) in [(1, 4), (2, 6), (6, 3), (8, 2), (9, 7)] {
                let l = live_layout(width, teams, members);
                let pod = (l.card_width + CARD_GAP) * l.cards_per_row as i32 - CARD_GAP
                    + if l.pod_chrome { POD_PAD } else { 0 };
                assert!((pod + POD_GAP) * l.team_cols as i32 - POD_GAP <= width);
            }
        }
    }

    #[test]
    fn dynamic_offscreen_positions() -> Result<()> {
        struct Preview(Dashboard, MatchRecord);
        impl App for Preview {
            fn ui(&mut self, ui: &mut Ui) {
                self.0.render_live(ui, self.1.clone(), &Default::default());
            }
        }
        let app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        let mut preview = Preview(
            app,
            MatchRecord {
                platform_id: "TEST".into(),
                ..Default::default()
            },
        );
        for (teams, members, width) in [
            (6, 3, 1280),
            (1, 4, 1280),
            (2, 6, 1280),
            (2, 6, 960),
            (2, 3, 1280),
            (2, 5, 720),
            (6, 3, 380),
        ] {
            let mine = (teams - 1) * members;
            preview.0.account = format!("fixture-{mine}");
            preview.1.participants = (0..teams * members)
                .map(|i| P {
                    team_id: 1 + i / members,
                    champion_id: i + 1,
                    puuid: format!("fixture-{i}"),
                    riot_name: format!("Seat{i:02}"),
                    ..Default::default()
                })
                .collect();
            let mut ctx = cpui::Context::new(palette(false));
            let mut buf = cpui::Offscreen::new(width as f32, 3200., 1.)?;
            for _ in 0..4 {
                ctx.frame(&mut buf, &mut preview);
            }
            let tree = ctx.accessibility();
            let rects: Vec<_> = (0..teams * members)
                .map(|i| {
                    let name = format!("Seat{i:02}");
                    tree.nodes
                        .iter()
                        .find(|(_, n)| n.label().or(n.value()) == Some(name.as_str()))
                        .and_then(|(_, n)| n.bounds())
                        .unwrap_or_else(|| panic!("{width} {name}"))
                })
                .collect();
            let first = rects[mine as usize];
            for (i, r) in rects.iter().enumerate() {
                assert!(
                    r.x1 > r.x0 && r.y1 > r.y0 && r.x0 >= 0. && r.x1 <= width as f64,
                    "{width} {r:?}"
                );
                assert!(r.y0 >= first.y0 && r.x0 >= first.x0);
                for q in &rects[..i] {
                    assert!(r.x1 <= q.x0 || q.x1 <= r.x0 || r.y1 <= q.y0 || q.y1 <= r.y0);
                }
            }
            if members == 6 {
                assert_eq!(rects[0].y0 < rects[3].y0, width == 960);
            }
        }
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
        for (teams,members) in [(8,2),(4,3)] {
            let mut arena=game.clone();
            arena.queue_id=1700;
            arena.participants=(0..teams*members-1).map(|i|P{
                team_id:1+i/members,champion_id:i+1,..Default::default()
            }).collect();
            let mut snap=league_bridge::LiveSnapshot::default();
            snap.missing_players.push(league_bridge::MissingLivePlayer{
                team_id:teams,champion_id:99,champion_name:"光辉女郎".into(),
                display_name:"补位英雄".into(),combat:Some(league_bridge::LiveCombat{
                    level:Some(13),kills:Some(7),deaths:Some(2),assists:Some(9),items:None
                })
            });
            let mut duplicate=snap.missing_players[0].clone();
            duplicate.team_id=1;
            duplicate.champion_id=1;
            duplicate.display_name="重复英雄".into();
            snap.missing_players.push(duplicate);
            let mut preview=Preview(app,arena,snap);
            let text=frame(&mut preview,"arena",1280,false,1.)?;
            assert!(text.contains("补位英雄") && text.contains("7 / 2 / 9") && !text.contains("重复英雄"),"{text}");
            assert_eq!(live_layout(1200,teams as usize,members as usize).team_cols,2);
            assert_eq!(live_layout(650,teams as usize,members as usize).team_cols,1);
            app=preview.0;
        }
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
            assert!(text.contains("黑暗之女") && text.contains("狂战士"), "{text}");
            assert_eq!(text.lines().filter(|l| l.starts_with("模拟队员")).collect::<Set<_>>().len(), 10, "{text}");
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
        let mut partial = fixture();
        partial.game_players.pop();
        partial.game_players[0].display_name.clear();
        let p = &game.participants[1];
        assert_eq!(app.seat_label(&game, p, partial.seats.get(1), &partial), "模拟队员1#TEST");
        partial.game_players.push(partial.game_players[1].clone());
        assert_eq!(app.seat_label(&game, p, partial.seats.get(1), &partial), "获取姓名中…");
        let mut bad = fixture().game_players;
        bad[0].display_name.clear();
        assert_eq!(bad.iter().filter(|p| usable_name(p)).count(), 9);
        GAME_FRAME.set(Some(|| {
            let mut v = fixture();
            v.seats[0].identity = Hidden;
            v
        }));
        assert!(frame(&mut app, "masked", 720, false, 1.)?.contains("游戏内公开名单"));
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
        assert!(!mixed.contains("待同步") && !mixed.contains("单/双排"));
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
        for (i, p) in app.live.as_mut().unwrap().participants.iter_mut().enumerate() {
            p.puuid = format!("fixture-{i}");
            p.riot_name = format!("玩家{i}");
        }
        assert!(!frame(&mut app, "all-named", 1280, false, 1.)?.contains("查看游戏内公开名单"));
        app.live = Some(game.clone());
        GAME_FRAME.set(None);
        app.connected = None;
        app.live_frame = 0;
        for w in [720, 960, 1600] {
            let text = frame(&mut app, &format!("window-{w}"), w, w == 960, 1.)?;
            assert!(!text.contains("身份待确认") && !text.contains("已收到"));
            assert!(text.contains("队伍 1") && text.contains("队伍 2"));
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
        assert_eq!(text.matches("匿名玩家").count(), 10);
        assert!(!text.contains("隐藏") && !text.contains("身份"));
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
        assert_eq!(text.matches("测试队员").count(), 3);
        assert_eq!(text.lines().filter(|l| *l == "我").count(), 1);
        assert!(
            text.contains("合成长姓名")
                && !text.contains("仅显示姓名")
                && !text.contains("身份")
                && !text.contains("可查询")
        );
        assert!(!text.contains("测试队员1") && text.contains("测试队员2"));
        assert!(!text.contains("单/双排"));
        assert!(!text.contains("异区姓名"));
        view.1.participants[3].platform_id.clear();
        for s in &mut view.2.seats {
            s.identity = Public;
        }
        let text = frame(&mut view, "restored", 720, true, 1.)?;
        assert_eq!(text.matches("测试队员").count(), 10);
        assert!(!text.contains("身份") && !text.contains("已收到") && !text.contains("可查询"));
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
        assert_eq!(full.matches("合成玩家").count(), 10);
        for text in ["待同步", "查询失败", "信息未知", "可查询", "已收到"] {
            assert!(!full.contains(text));
        }
        for t in [
            "流光翡翠 III · 73 胜点",
            "超凡大师 · 356 胜点",
            "未定级",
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
        assert!(a.y1 < b.y0 && a.x1 < bounds(&ctx, "合成玩家1").x0);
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
        view.1.participants[1].riot_name.clear();
        view.2.seats = (0..9).map(|i| LiveSeat {
            identity: SeatIdentity::Pending, is_self: i == 0,
        }).collect();
        let hidden = draw!();
        capture(&buf, "partial")?;
        assert_eq!(hidden.matches("合成玩家").count(), 8);
        assert!(
            hidden.contains("未定级") && hidden.contains("获取姓名中…") && !hidden.contains("隐藏") && !hidden.contains("席位信息")
        );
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
                                ui, &self.1, &badges, None, 420, p, &snapshot, &records, &games, &RosterTags::default(),
                                &mut None, &mut None,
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
        for prefix in ["访客", "近 2 场", "常用", "复盘 #12"] {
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
            "英雄比较",
            "首选",
            "55.00%",
            "套路",
            "自动提示",
            "备选席",
            "局内海克斯推荐",
            "重置识别",
            "快捷设置",
            "打开选人窗口",
        ] {
            assert!(!labels.contains(token), "{token}: {labels}");
        }
        for token in ["我方", "2胜 0负", "KDA 4.00"] {
            assert!(labels.contains(token), "{token}: {labels}")
        }
        assert!(
            !labels.contains("访客2") && !labels.contains("复盘 #13") && !labels.contains("身份")
        );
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
        assert!(!labels.contains("复盘 #11"));
        click!("访客0");
        assert_eq!(app.page, 2);
        assert_eq!(app.selected.as_deref(), Some("test-0"));
        assert!(!app.players.home.detail);
        click!("返回");
        assert_eq!(app.page, 1);
        let detail = click!("2胜 0负");
        assert!(!detail.contains("可能开黑"), "{detail}");
        for token in ["2 连胜", "同队 2", "复盘 #11"] {
            assert!(detail.contains(token), "{detail}");
        }
        assert!(click!("预览").contains("返回阵容"));
        assert_eq!(app.page, 1);
        ctx.input.keys.push(cpui::Key::Escape);
        assert!(!draw!().contains("返回阵容"));
        click!("复盘 #11");
        assert_eq!(app.page, 5);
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
        click!("返回");
        assert_eq!(app.page, 1);
        assert_eq!(app.games[app.index].game_id, 13);
        click!("玩家档案与战绩");
        assert_eq!(app.games[app.index].game_id, 12);
        assert_eq!(app.profile.as_ref().unwrap().puuid, "test-0");
        click!("返回");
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
        assert!(!labels.contains("暂无可比样本") && !labels.contains("复盘 #"));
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
    pool: Option<std::rc::Rc<Pool>>,
    platform: String,
    ids: Vec<i64>,
    summary: Details,
}

impl Dashboard {
    fn prepare_roster(&self, live: &MatchRecord, games: &[LiveGame<'_>]) {
        let mut selected = std::collections::BTreeMap::new();
        for p in live.participants.iter().filter(|p| disclosed(live, p)) {
            // Temporary matches count toward the same limit but already carry their stats.
            for (row, _) in player_games(games, &p.puuid, self.automation.count)
                .into_iter()
                .filter(|(r, _)| r.temporary.is_none())
            {
                selected.insert(row.game.game_id, row.game);
            }
        }
        let mut cache = self.live_details.borrow_mut();
        if core_model::same_platform(&cache.platform, &live.platform_id) && cache.ids.iter().eq(selected.keys()) {
            return;
        }
        // A temporary result can displace one saved game without changing the others.
        // Only participant rows are consumed by history_stats.
        let ids = selected.keys().copied().collect();
        let mut retained = Details::new();
        if core_model::same_platform(&cache.platform, &live.platform_id) {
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

const CARD_MIN: i32 = 172;
const CARD_MAX: i32 = 300;
const CARD_GAP: i32 = 8;
const POD_PAD: i32 = 12;
const POD_GAP: i32 = 10;

#[derive(Debug)]
struct LiveLayout {
    team_cols: usize,
    cards_per_row: usize,
    card_width: i32,
    visual_rows: usize,
    pod_chrome: bool,
}

fn live_layout(width: i32, team_count: usize, max_members: usize) -> LiveLayout {
    let width = i64::from(width.max(0));
    let teams = team_count.max(1);
    let members = max_members.max(1);
    let pod_chrome = teams > 2;
    let pad = if pod_chrome { POD_PAD } else { 0 } as i64;
    let gap = i64::from(CARD_GAP);
    let between = i64::from(POD_GAP);
    let step = i64::from(CARD_MIN) + gap;
    let capacity = ((width - pad + gap) / step).max(1) as usize;
    let inner_rows = members.div_ceil(capacity);
    let cards_per_row = members.div_ceil(inner_rows);
    let pod_min = cards_per_row as i64 * step - gap + pad;
    let team_cols = if pod_chrome && inner_rows == 1 {
        let fit = ((width + between) / (pod_min + between)).clamp(1, teams as i64) as usize;
        let cols = teams.div_ceil(teams.div_ceil(fit));
        // Prefer equal rows when one fewer column divides the field evenly.
        if cols > 2 && teams % cols != 0 && teams % (cols - 1) == 0 {
            cols - 1
        } else {
            cols
        }
    } else {
        1
    };
    let cols = team_cols as i64;
    let cards = cards_per_row as i64;
    let overhead = (cols - 1) * between + cols * (pad + (cards - 1) * gap);
    let card_width = ((width - overhead) / (cols * cards)).clamp(150, CARD_MAX.into()) as i32;
    LiveLayout {
        team_cols,
        cards_per_row,
        card_width,
        visual_rows: teams.div_ceil(team_cols) * inner_rows,
        pod_chrome,
    }
}

fn combat_summary(ui:&mut Ui,c:&league_bridge::LiveCombat) {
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
}
