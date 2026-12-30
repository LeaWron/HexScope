use std::collections::{BTreeMap as Map, BTreeSet as Set};

#[derive(Default)]
struct RosterTags {
    encounters: Map<String, Vec<RosterEncounter>>,
    together: Map<(String, String), usize>,
    party: Map<String, usize>,
    names: Map<String, String>,
    met: Map<String, &'static str>,
}

struct RosterEncounter {
    game_id: i64,
    game_creation: i64,
    result: core_model::ParticipantResult,
    me: P,
    other: P,
}

impl RosterTags {
    fn collect<'a>(
        current: &MatchRecord,
        account: &str,
        games: impl IntoIterator<Item = &'a MatchRecord>,
        threshold: usize,
        live: bool,
        result: impl Fn(&P) -> core_model::ParticipantResult,
    ) -> Self {
        Self::build(current, account, games, threshold, live, true, result)
    }

    fn build<'a>(
        current: &MatchRecord, account: &str, games: impl IntoIterator<Item = &'a MatchRecord>,
        threshold: usize, live: bool, infer: bool, result: impl Fn(&P) -> core_model::ParticipantResult,
    ) -> Self {
        let mut out = Self::default();
        let mut roster = current.clone();
        roster.participants.retain(|p| {
            p.team_id > 0
                && if live {
                    disclosed(current, p)
                } else {
                    Dashboard::history_sample(current, p)
                }
        });
        let ids: Set<_> = roster
            .participants
            .iter()
            .map(|p| p.puuid.as_str())
            .collect();
        let mut graph = TeamUpGraph::default();
        let mut samples = Map::new();
        let mut latest = Map::new();
        let mut rows = Map::new();
        let cutoff = roster_time_ms(current.game_creation);
        for g in games {
            let created = roster_time_ms(g.game_creation);
            if !core_model::same_platform(&g.platform_id, &current.platform_id)
                || g.game_id <= 0
                || g.game_id == current.game_id
                || g.game_creation <= 0
                || (cutoff > 0 && created >= cutoff)
            {
                continue;
            }
            for p in &g.participants {
                let id = p.puuid.as_str();
                if !ids.contains(id)
                    || p.game_id != g.game_id
                    || (!p.platform_id.is_empty()
                        && !core_model::same_platform(&p.platform_id, &g.platform_id))
                    || g.participants.iter().filter(|q| q.puuid == id).count() != 1
                {
                    continue;
                }
                rows.entry((g.game_id, id)).or_insert(p);
                let key = (created, g.game_id);
                let last = latest.entry(id).or_insert(key);
                *last = (*last).max(key);
                let (time, players) = samples
                    .entry(g.game_id)
                    .or_insert_with(|| (created, Map::new()));
                *time = (*time).max(created);
                players
                    .entry(id)
                    .and_modify(|t| {
                        if *t != p.team_id {
                            *t = 0
                        }
                    })
                    .or_insert(p.team_id);
            }
        }
        for (game_id, (time, players)) in samples {
            if players.len() < 2 {
                continue;
            }
            let mut sample = MatchRecord {
                game_id,
                platform_id: current.platform_id.clone(),
                ..Default::default()
            };
            for (&id, &team_id) in &players {
                if team_id <= 0 {
                    continue;
                }
                if infer {
                    sample.participants.push(P {
                        puuid: id.into(),
                        team_id,
                        ..Default::default()
                    });
                    for (&peer, &side) in &players {
                        if peer > id && side == team_id {
                            *out.together.entry((id.into(), peer.into())).or_default() += 1;
                        }
                    }
                }
                if id != account
                    && let Some(&own) = players.get(account)
                    && own > 0
                {
                    out.encounters
                        .entry(id.into())
                        .or_default()
                        .push(RosterEncounter {
                            game_id,
                            game_creation: time,
                            result: result(rows[&(game_id, account)]),
                            me: rows[&(game_id, account)].clone(),
                            other: rows[&(game_id, id)].clone(),
                        });
                }
            }
            if infer { graph.add(&sample); }
        }
        for (id, games) in &mut out.encounters {
            games.sort_by_key(|e| std::cmp::Reverse((e.game_creation, e.game_id)));
            let last = &games[0];
            let key = (last.game_creation, last.game_id);
            let text = if latest.get(account) == Some(&key) && latest.get(id.as_str()) == Some(&key)
            {
                if last.me.team_id == last.other.team_id {
                    "上局队友"
                } else {
                    "上局对手"
                }
            } else {
                "遇到过"
            };
            out.met.insert(id.clone(), text);
        }
        if infer {
            graph.infer(&mut roster, threshold);
            out.party = roster_groups(current, &roster);
        }
        out
    }
    fn apply_live_party<'a>(&mut self, current: &MatchRecord, evidence: impl Iterator<Item=&'a MatchRecord>, threshold: usize) {
        let tags = Self::collect(current, "", evidence, threshold, true, |_| core_model::ParticipantResult::Unknown);
        self.party = tags.party;
        self.together = tags.together;
    }

    fn live_relation(&self, player: &str, other: &str, ally: usize, vs: usize) -> Option<String> {
        let party = self.party.get(player).is_some_and(|group| self.party.get(other) == Some(group));
        let mut text = match (ally, vs) {
            (0, 0) => return party.then(|| "可能开黑".into()),
            (0, _) => format!("对手 {vs}"),
            (_, 0) => format!("同队 {ally}"),
            _ => format!("同队 {ally} / 对手 {vs}"),
        };
        if party {
            text.push_str(" 可能开黑");
        }
        Some(text)
    }

    fn encounter_tip(&self, app: &Dashboard, id: &str, stats: &Records<'_>) -> TagTip {
        let games = &self.encounters[id];
        let date = |time| {
            start_ms(time)
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_else(|| "—".into())
        };
        let mut summary = format!(
            "最近 {} · 共 {} 次",
            date(games[0].game_creation),
            games.len()
        );
        if games.len() > 5 {
            summary.push_str("，仅显示最近 5 场对局");
        }
        let mut rows = vec![vec![
            "对局 ID".into(),
            "对局日期".into(),
            "结果".into(),
            "关系".into(),
            "自己".into(),
            "该玩家".into(),
        ]];
        let player = |p: &P| format!("{} {}", app.hero_label(p.champion_id), stats.score(p));
        for e in games.iter().take(5) {
            use core_model::ParticipantResult::*;
            let result = match e.result {
                Win => "胜",
                Loss => "负",
                Remake => "重开",
                Abort => "中止",
                Unknown => "—",
            };
            rows.push(vec![
                e.game_id.to_string(),
                date(e.game_creation),
                result.into(),
                if e.me.team_id == e.other.team_id {
                    "友"
                } else {
                    "敌"
                }
                .into(),
                player(&e.me),
                player(&e.other),
            ]);
        }
        TagTip::Table(summary, rows)
    }

    fn party_tip(&self, app: &Dashboard, m: &MatchRecord, i: usize) -> TagTip {
        let members: Vec<_> = m
            .participants
            .iter()
            .filter(|p| self.party.get(&p.puuid) == Some(&i))
            .collect();
        let explicit = members.iter().all(|p| {
            p.premade_group_id
                .as_deref()
                .is_some_and(|v| !v.trim().is_empty() && v != "0")
        });
        let mut rows = Vec::new();
        for p in &members {
            let mut line = format!(
                "{} · {}",
                app.hero_label(p.champion_id),
                self.names.get(&p.puuid).cloned().unwrap_or_else(|| name(p))
            );
            if !explicit {
                let count = members
                    .iter()
                    .filter_map(|q| {
                        let mut pair = [&p.puuid, &q.puuid];
                        pair.sort();
                        self.together.get(&(pair[0].clone(), pair[1].clone()))
                    })
                    .max()
                    .copied()
                    .unwrap_or_default();
                line.push_str(&format!(" · 最多同队 {count} 场"));
            }
            rows.push(vec![line]);
        }
        TagTip::Table(
            if explicit {
                "本局同组"
            } else {
                "近期同队场次"
            }
            .into(),
            rows,
        )
    }

    fn header(&self, app: &Dashboard, m: &MatchRecord, ui: &mut Ui, team: &[&P]) {
        let mut counts = Map::new();
        for p in team {
            if let Some(&i) = self.party.get(&p.puuid) {
                *counts.entry(i).or_insert(0) += 1;
            }
        }
        for (i, n) in counts {
            let (_, anchor) = ui.row().children_with_response(|ui| {
                chip(ui, format!("小队 {} · {n}黑", squad(i)), squad_color(i));
            });
            self.party_tip(app, m, i).show(ui, &anchor);
        }
    }
}

pub(super) fn roster_groups(current: &MatchRecord, roster: &MatchRecord) -> Map<String, usize> {
    let mut party = Map::new();
    let mut groups = Map::<_, Vec<_>>::new();
    for p in &roster.participants {
        let explicit = current
            .participants
            .iter()
            .find(|q| q.puuid == p.puuid)
            .and_then(|q| q.premade_group_id.as_deref())
            .filter(|g| !g.trim().is_empty() && *g != "0");
        if let Some(group) = explicit.or(p.premade_group_id.as_deref()) {
            groups
                .entry((p.team_id, explicit.is_some(), group))
                .or_default()
                .push(&p.puuid);
        }
    }
    for (i, members) in groups.values().filter(|v| v.len() > 1).enumerate() {
        for id in members {
            party.insert((*id).clone(), i);
        }
    }
    party
}

#[derive(Debug, PartialEq)]
enum TagTip {
    Flash([usize; 2]),
    Table(String, Vec<Vec<String>>),
}

impl TagTip {
    fn show(&self, ui: &mut Ui, anchor: &cpui::Response) {
        match self {
            Self::Flash(values) => flash_distribution(ui, anchor, *values),
            Self::Table(title, rows) => {
                ui.tooltip_with(anchor, title.clone()).children(|ui| {
                    ui.text(title).font_semibold();
                    for row in rows {
                        ui.row().gap(8).children(|ui| {
                            for (i, cell) in row.iter().enumerate() {
                                let text = ui.text(cell).text_size(12);
                                if row.len() == 6 {
                                    text.w([101, 139, 32, 32, 144, 144][i]);
                                }
                            }
                        });
                    }
                });
            }
        }
    }
}
type RosterTag = (String, Color, Option<TagTip>);

fn flash_tag<'a>(
    enabled: bool,
    games: impl Iterator<Item = (&'a MatchRecord, &'a P)>,
    stats: &Records<'_>,
) -> Option<RosterTag> {
    let mut d = 0;
    let mut f = 0;
    for (game, p) in games {
        // Akari filters the loaded history before counting the two slots independently.
        if matches!(game.queue_id,
            31..=36 | 52 | 90..=92 | 800 | 801 | 810 | 820 | 830..=832 | 840..=842 |
            850..=852 | 860 | 870 | 880 | 890 | 950 | 951 | 960 | 961 | 981 | 982 | 990 |
            1030..=1032 | 1040 | 1041 | 1050 | 1051 | 1060 | 1061 | 1070 | 1071 |
            1800 | 1810 | 1820 | 1830 | 1840 | 1850 | 1860 | 1870 | 1880 | 1890 |
            2000 | 2010 | 2020
        ) || matches!(
            stats.result_of(p),
            core_model::ParticipantResult::Remake | core_model::ParticipantResult::Abort
        ) || p.excluded_from_analysis
            || stats
                .0
                .get(&participant_key(p))
                .is_some_and(|row| row.contains_key("excludedFromAnalysis"))
        {
            continue;
        }
        d += usize::from(p.spells.first() == Some(&4));
        f += usize::from(p.spells.get(1) == Some(&4));
    }
    if d == 0 || f == 0 || !enabled {
        return None;
    }
    Some((
        "闪现异位".into(),
        Color::hex(0x3a1bb8),
        Some(TagTip::Flash([d, f])),
    ))
}

fn flash_distribution(ui: &mut Ui, anchor: &cpui::Response, [d, f]: [usize; 2]) {
    let total = d + f;
    let fraction = |n: usize| n as f64 / total as f64;
    let blue = Color::hex(0x2563eb);
    let orange = Color::hex(0xf97316);
    let d_text = format!("D 位 {d} 次（{:.1}%）", fraction(d) * 100.);
    let f_text = format!("F 位 {f} 次（{:.1}%）", fraction(f) * 100.);
    let summary = format!("基于最近 {total} 场已分析对局统计");
    ui.tooltip_with(anchor, format!("闪现位置分布 {d_text} {f_text} {summary}"))
        .children(|ui| {
            ui.text("闪现位置分布").font_semibold();
            ui.row().items_center().gap(10).children(|ui| {
                ui.canvas(92, 92).paint(|p| {
                    let split = fraction(d) as f32;
                    for (from, to, color) in [(0., split, blue), (split, 1., orange)] {
                        let mut sector = cpui::Path::new();
                        sector.move_to(46., 46.);
                        for step in 0..=96 {
                            let angle =
                                (from + (to - from) * step as f32 / 96.) * std::f32::consts::TAU;
                            sector.line_to(46. + 45. * angle.sin(), 46. - 45. * angle.cos());
                        }
                        sector.close();
                        p.fill_path(&sector, cpui::FillRule::NonZero, color);
                    }
                });
                ui.column().gap(4).children(|ui| {
                    for (color, text) in [(blue, d_text), (orange, f_text)] {
                        ui.row().items_center().gap(5).children(|ui| {
                            ui.row().w(10).h(10).rounded(2).bg(color).children(|_| {});
                            ui.text(text).text_size(12);
                        });
                    }
                });
            });
            ui.text(summary).text_size(12).muted();
        });
}

fn roster_time_ms(raw: i64) -> i64 {
    start_ms(raw).unwrap_or(raw)
}

fn form_tags<'a>(
    app: &Dashboard,
    games: impl Iterator<Item = (&'a MatchRecord, &'a P)>,
    stats: &Records<'_>,
    t: &Theme,
) -> Vec<RosterTag> {
    let games: Vec<_> = games.collect();
    let line = |g: &MatchRecord, p: &P| {
        let date = start_label(g.game_creation, false);
        let separator = if date.is_empty() { "" } else { " · " };
        format!(
            "{date}{separator}{} · {} · {}",
            match_mode(g),
            app.hero_label(p.champion_id),
            stats.score(p)
        )
    };
    let mut tags = vec![];
    let solo: Vec<_> = games
        .iter()
        .filter_map(|&(g, p)| stats.value(p, "soloKills", p.solo_kills).map(|n| (g, p, n)))
        .collect();
    if let Some(label) = solo_label(mean(solo.iter().map(|r| r.2))) {
        let total: f64 = solo.iter().map(|r| r.2).sum();
        let peak = solo.iter().map(|r| r.2).fold(0., f64::max);
        let title = format!("统计 {} 场 · 总单杀 {total} · 单场最高 {peak}", solo.len());
        let rows = solo
            .iter()
            .filter(|r| r.2 > 0.)
            .take(5)
            .map(|&(g, p, n)| vec![format!("{} · {n} 次单杀", line(g, p))])
            .collect();
        tags.push((label, t.accent, Some(TagTip::Table(title, rows))));
    }
    let mut counted = games
        .iter()
        .filter_map(|&(g, p)| stats.win(p).map(|w| (g, p, w)))
        .peekable();
    if let Some(&(_, _, win)) = counted.peek() {
        let streak: Vec<_> = counted.take_while(|r| r.2 == win).collect();
        let n = streak.len();
        if n >= 3 {
            let label = format!("{n}连{}", if win { "胜" } else { "败" });
            let rows = streak
                .iter()
                .take(8)
                .map(|&(g, p, _)| vec![line(g, p)])
                .collect();
            tags.push((
                label.clone(),
                if win { t.success } else { t.danger },
                Some(TagTip::Table(label, rows)),
            ));
        }
    }
    tags
}

fn tag_lines(tags: &[RosterTag], width: i32, mut draw: impl FnMut(&[RosterTag])) -> usize {
    let mut lines = 0;
    let mut rest = tags;
    while !rest.is_empty() {
        let mut used = 0;
        let count = rest
            .iter()
            .take_while(|(text, _, _)| {
                used += text
                    .chars()
                    .map(|c| if c.is_ascii() { 7 } else { 11 })
                    .sum::<i32>()
                    + 11;
                used <= width
            })
            .count()
            .max(1);
        draw(&rest[..count]);
        rest = &rest[count..];
        lines += 1;
    }
    lines
}

fn compact_tags(ui: &mut Ui, tags: &[RosterTag], width: i32, min_lines: usize) {
    let lines = tag_lines(tags, width, |line| {
        ui.row().gap(3).line_height(14).min_h(14).children(|ui| {
            for (label, c, tip) in line {
                if let Some(TagTip::Flash(tip)) = tip {
                    let (_, anchor) =
                        ui.row()
                            .px(3)
                            .rounded(2)
                            .bg(*c)
                            .children_with_response(|ui| {
                                ui.text(label)
                                    .text_size(11)
                                    .text_color(Color::hex(0xffffff));
                            });
                    flash_distribution(ui, &anchor, *tip);
                    continue;
                }
                let (_, anchor) = ui
                    .row()
                    .px(3)
                    .rounded(3)
                    .bg(c.alpha(0.17))
                    .children_with_response(|ui| {
                        ui.text(label).text_size(11).font_semibold().text_color(*c);
                    });
                if let Some(tip) = tip {
                    tip.show(ui, &anchor);
                }
            }
        });
    });
    for _ in lines..min_lines {
        ui.row().h(14).children(|_| {});
    }
}

#[cfg(test)]
mod roster_tests {
    use super::*;

    fn fixture(game_id: i64, ids: &[(&str, i64)]) -> MatchRecord {
        MatchRecord {
            platform_id: "TEST".into(),
            game_id,
            game_creation: game_id * 100,
            participants: ids
                .iter()
                .map(|&(id, team_id)| P {
                    puuid: id.into(),
                    team_id,
                    game_id,
                    platform_id: "TEST".into(),
                    riot_name: format!("玩家{id}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn archived_encounters_do_not_imply_live_party() {
        let ids = &[("a",100),("b",100)];
        let current = fixture(20, ids);
        let games: Vec<_> = (1..=3).map(|i| fixture(i,ids)).collect();
        let mut tags = RosterTags::collect(&current,"a",&games,3,true,|_|core_model::ParticipantResult::Unknown);
        tags.apply_live_party(&current, std::iter::empty(), 3);
        assert!(tags.party.is_empty());
        assert_eq!(tags.live_relation("a","b",3,0).as_deref(), Some("同队 3"));
    }

    #[test]
    fn third_party_evidence_reaches_detail_without_local_encounters() {
        let ids = &[("a",100),("b",100),("c",200)];
        let current = fixture(20, ids);
        let games: Vec<_> = (1..=3).map(|i| fixture(i,ids)).collect();
        let mut tags = RosterTags::default();
        tags.apply_live_party(&current, games.iter(), 3);
        assert_eq!(tags.party["a"], tags.party["b"]);
        assert_eq!(tags.live_relation("a","b",0,0).as_deref(), Some("可能开黑"));
        assert_eq!(tags.live_relation("a","c",0,0), None);
    }

    #[test]
    fn live_party_uses_only_live_samples_and_keeps_both_sides() {
        let ids = &[("a",100),("b",100),("c",200),("d",200)];
        let current = fixture(20, ids);
        let games: Vec<_> = (1..=5).map(|i| fixture(i,ids)).collect();
        let mut tags = RosterTags::collect(&current,"a",&games,3,true,|_|core_model::ParticipantResult::Unknown);
        for (n, threshold, expected) in [(0,3,0),(2,3,0),(2,2,4),(3,3,4),(4,5,0),(5,5,4)] {
            tags.apply_live_party(&current,games.iter().take(n),threshold);
            assert_eq!(tags.party.len(), expected);
            assert!(tags.met.contains_key("b"));
            if expected > 0 {
                assert_eq!(tags.party["a"],tags.party["b"]);
                assert_eq!(tags.party["c"],tags.party["d"]);
                assert_ne!(tags.party["a"],tags.party["c"]);
                assert_eq!(tags.together[&("a".into(),"b".into())],n);
            }
        }
    }

    #[test]
    fn mixed_encounter_times() {
        let ids = &[("owner", 100), ("peer", 100)];
        let mut games = [1, 2, 3, 4].map(|id| fixture(id, ids));
        for (game, time) in
            games
                .iter_mut()
                .zip([1700000000000, 1700000001, 1700000002, 1700000003000])
        {
            game.game_creation = time;
        }
        let tags = RosterTags::collect(&games[2], "owner", &games, 2, true, |p| {
            core_model::participant_result(p, None)
        });
        assert_eq!(
            tags.encounters["peer"]
                .iter()
                .map(|e| e.game_id)
                .collect::<Vec<_>>(),
            [2, 1]
        );
    }

    #[test]
    fn partial_history_and_latest_encounter() {
        let current = fixture(10, &[("first", 1), ("second", 1), ("self-id", 2)]);
        let a = fixture(1, &[("first", 100)]);
        let b = fixture(1, &[("second", 100)]);
        let both = fixture(2, &[("first", 200), ("second", 200), ("self-id", 100)]);
        let later = fixture(3, &[("first", 100)]);
        let mut wrong = fixture(4, &[("first", 100), ("second", 100)]);
        wrong.platform_id = "OTHER".into();
        let tags = RosterTags::collect(
            &current,
            "self-id",
            [&a, &b, &a, &wrong, &current],
            2,
            true,
            |p| core_model::participant_result(p, None),
        );
        assert!(tags.party.is_empty());
        let tags =
            RosterTags::collect(&current, "self-id", [&a, &both, &later, &b], 2, true, |p| {
                core_model::participant_result(p, None)
            });
        assert_eq!(tags.party.len(), 2);
        assert_eq!(tags.party["first"], tags.party["second"]);
        assert_eq!(tags.met["first"], "遇到过");
        assert_eq!(tags.met["second"], "上局对手");
        let split = fixture(4, &[("first", 100), ("second", 200), ("self-id", 100)]);
        let tags = RosterTags::collect(&current, "self-id", [&a, &b, &split], 2, true, |p| {
            core_model::participant_result(p, None)
        });
        assert_eq!(tags.met["first"], "上局队友");
        assert!(tags.party.is_empty());
    }

    #[test]
    fn encounter_and_form_details() -> Result<()> {
        let app = Dashboard::demo_fixture()?;
        let mut current = fixture(11, &[("owner", 100), ("peer", 100)]);
        current.game_creation = 1800000000000;
        let games: Vec<_> = (1..=9)
            .map(|i| {
                let mut g = fixture(
                    i,
                    &[("owner", 100), ("peer", if i % 2 == 0 { 100 } else { 200 })],
                );
                g.game_creation = 1700000000000 + i * 1000;
                g.participants[0].champion_id = 1;
                g.participants[0].kills = i;
                g.participants[0].win = true;
                g.participants[0].solo_kills = i;
                g.participants[1].champion_id = 2;
                g.participants[1].assists = i;
                g
            })
            .collect();
        let labels = RosterTags::collect(
            &current,
            "owner",
            games.iter().chain(&games),
            2,
            true,
            |p| core_model::participant_result(p, None),
        );
        let events = &labels.encounters["peer"];
        assert_eq!(events.len(), 9);
        assert!(
            events
                .windows(2)
                .all(|w| w[0].game_creation > w[1].game_creation)
        );
        let cache = std::cell::RefCell::new(Details::new());
        let stats = Records::new(cache.borrow());
        let TagTip::Table(title, rows) = labels.encounter_tip(&app, "peer", &stats) else {
            panic!()
        };
        assert!(title.contains("9 次") && title.contains("最近 5 场"));
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[1][0], "9");
        assert_eq!(rows[1][2..4], ["胜", "敌"]);
        assert_eq!(rows[2][3], "友");
        assert_eq!(rows[1][4], format!("{} 9/0/0", app.hero_label(1)));
        assert_eq!(rows[1][5], format!("{} 0/0/9", app.hero_label(2)));
        let TagTip::Table(source, members) =
            labels.party_tip(&app, &current, labels.party["owner"])
        else {
            panic!()
        };
        assert_eq!(source, "近期同队场次");
        assert_eq!(members.len(), 2);
        assert!(members[1][0].contains("玩家peer") && members[1][0].contains("4 场"));
        let mut undated = games[0].clone();
        undated.game_creation = 0;
        let tags = form_tags(
            &app,
            [(&undated, &undated.participants[0])].into_iter(),
            &stats,
            &Theme::light(),
        );
        let Some(TagTip::Table(_, rows)) = &tags[0].2 else {
            panic!()
        };
        assert!(!rows[0][0].starts_with(" · "));
        let tags = form_tags(
            &app,
            games.iter().rev().map(|g| (g, &g.participants[0])),
            &stats,
            &Theme::light(),
        );
        let Some(TagTip::Table(title, rows)) = &tags[0].2 else {
            panic!()
        };
        assert_eq!(title, "统计 9 场 · 总单杀 45 · 单场最高 9");
        assert_eq!(rows.len(), 5);
        assert!(rows[0][0].contains("9 次单杀"));
        let Some(TagTip::Table(title, rows)) = &tags[1].2 else {
            panic!()
        };
        assert_eq!(title, "9连胜");
        assert_eq!(rows.len(), 8);
        assert!(rows[7][0].contains("2/0/0"));
        Ok(())
    }

    #[test]
    fn explicit_groups_are_team_local_and_public() {
        let mut current = fixture(
            8,
            &[
                ("first", 100),
                ("second", 100),
                ("third", 200),
                ("fourth", 200),
            ],
        );
        for p in &mut current.participants {
            p.premade_group_id = Some("group".into());
        }
        let tags = RosterTags::collect(&current, "", [], 5, true, |p| {
            core_model::participant_result(p, None)
        });
        assert_ne!(tags.party["first"], tags.party["third"]);
        current.participants[0].puuid.clear();
        let tags = RosterTags::collect(&current, "", [], 5, true, |p| {
            core_model::participant_result(p, None)
        });
        assert!(!tags.party.contains_key("second"));
    }

    #[test]
    fn flash_setting_reload() -> Result<()> {
        let db = Storage::open(":memory:")?;
        assert!(!AutomationConfig::load(&db)?.hide_flash_tag);
        db.save_setting("automation", r#"{"recent_count":30}"#)?;
        let mut config = AutomationConfig::load(&db)?;
        assert!(!config.hide_flash_tag);
        for hidden in [true, false] {
            config.hide_flash_tag = hidden;
            config.save(&db)?;
            config = AutomationConfig::load(&db)?;
            assert_eq!(config.hide_flash_tag, hidden);
            assert_eq!(config.count, 30);
        }
        Ok(())
    }

    #[test]
    fn flash_history_roundtrip() -> Result<()> {
        let mut db = Storage::open(":memory:")?;
        for (i, (queue, kind, end, remake, spells)) in [
            (420, "MATCHED_GAME", "", false, [4, 7]),
            (450, "MATCHED_GAME", "", false, [32, 4]),
            (2400, "MATCHED_GAME", "", false, [4, 32]),
            (1700, "MATCHED_GAME", "", false, [12, 6]),
            (830, "MATCHED_GAME", "", false, [7, 4]),
            (450, "CUSTOM_GAME", "", false, [7, 4]),
            (450, "MATCHED_GAME", "Abort_Unexpected", false, [7, 4]),
            (450, "MATCHED_GAME", "", true, [7, 4]),
        ]
        .into_iter()
        .enumerate()
        {
            let raw = serde_json::to_vec(&serde_json::json!({"json":{
                "gameId": i+1, "gameCreation": i+1, "queueId": queue, "gameType": kind,
                "endOfGameResult": end, "participants": [{"puuid":"first",
                "spell1Id":spells[0], "spell2Id":spells[1], "gameEndedInEarlySurrender":remake}]
            }}))?;
            let game = league_bridge::parse_sgp_match_json("TEST", &raw)?;
            db.upsert_match(&game, Some(&raw))?;
        }
        let mut games = Vec::new();
        for m in db.list_matches()? {
            games.push(db.get_match_detail(&m.platform_id, m.game_id)?.unwrap());
        }
        let cache = std::cell::RefCell::new(Details::new());
        let records = Records::new(cache.borrow());
        let tag = |rows: &[MatchRecord]| {
            flash_tag(true, rows.iter().map(|g| (g, &g.participants[0])), &records)
        };
        assert_eq!(tag(&games).unwrap().2, Some(TagTip::Flash([2, 1])));
        for game in &games {
            assert!(tag(std::slice::from_ref(game)).is_none());
        }
        let mut one = games.iter().find(|g| g.game_id == 1).unwrap().clone();
        one.participants[0].spells = vec![4, 4];
        assert!(tag(&[one]).is_some());
        Ok(())
    }

    #[test]
    fn temporary_stats_and_shared_game_id() {
        let current = fixture(8, &[("first", 100), ("second", 100)]);
        let mut one = fixture(1, &[("first", 100)]);
        one.participants[0].spells = vec![4, 32];
        let saved = [one];
        let mut two = fixture(2, &[("first", 100)]);
        two.participants[0].spells = vec![32, 4];
        two.participants[0].solo_kills = 1;
        let snapshot = league_bridge::LiveSnapshot {
            games: [two, fixture(1, &[("first", 100), ("second", 100)])]
                .into_iter()
                .map(|g| std::sync::Arc::new((g, Details::new())))
                .collect::<Vec<_>>()
                .into(),
            ..Default::default()
        };
        let rows = merged_games(&current, &saved, &snapshot);
        let hist = player_games(&rows, "first", 50);
        assert_eq!(hist.len(), 2);
        assert_eq!(player_games(&rows, "second", 50).len(), 1);
        let base = std::cell::RefCell::new(Details::new());
        let data = history_stats(&hist, &Records::new(base.borrow()));
        let mut tags: Vec<_> = flash_tag(
            true,
            hist.iter().map(|(r, p)| (r.game, *p)),
            &Records::new(data.borrow()),
        )
        .into_iter()
        .collect();
        tags.extend(form_tags(
            &Dashboard::demo_fixture().unwrap(),
            hist.iter().map(|r| (r.0.game, r.1)),
            &Records::new(data.borrow()),
            &Theme::light(),
        ));
        assert_eq!(
            tags.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(),
            ["闪现异位", "场均单杀 0.5"]
        );
    }
}
