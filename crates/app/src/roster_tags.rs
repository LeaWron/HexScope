use std::collections::{BTreeMap as Map, BTreeSet as Set};

#[derive(Default)]
struct RosterTags {
    party: Map<String, usize>,
    met: Map<String, &'static str>,
}

impl RosterTags {
    fn collect<'a>(
        current: &MatchRecord,
        account: &str,
        games: impl IntoIterator<Item = &'a MatchRecord>,
        threshold: usize,
        live: bool,
    ) -> Self {
        let mut out = Self::default();
        let mut roster = current.clone();
        roster.participants.retain(|p| {
            p.team_id > 0
                && if live {
                    disclosed(current, p)
                } else {
                    history_visible(current, p)
                }
        });
        // The bridge also supplies relative sides 1/2. The graph expects 100/200.
        for p in &mut roster.participants {
            if matches!(p.team_id, 1 | 2) {
                p.team_id *= 100;
            }
        }
        let ids: Set<_> = roster
            .participants
            .iter()
            .map(|p| p.puuid.as_str())
            .collect();
        let mut graph = TeamUpGraph::default();
        let mut samples = Map::new();
        let mut latest = Map::new();
        let mut met = Map::new();
        for g in games {
            if g.platform_id != current.platform_id
                || g.game_id <= 0
                || g.game_id == current.game_id
                || g.game_creation <= 0
                || (current.game_creation > 0 && g.game_creation >= current.game_creation)
            {
                continue;
            }
            for p in &g.participants {
                let id = p.puuid.as_str();
                if !ids.contains(id)
                    || p.game_id != g.game_id
                    || (!p.platform_id.is_empty() && p.platform_id != g.platform_id)
                    || g.participants.iter().filter(|q| q.puuid == id).count() != 1
                {
                    continue;
                }
                let key = (g.game_creation, g.game_id);
                let last = latest.entry(id).or_insert(key);
                *last = (*last).max(key);
                let (time, players) = samples
                    .entry(g.game_id)
                    .or_insert_with(|| (g.game_creation, Map::new()));
                *time = (*time).max(g.game_creation);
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
                if team_id > 0 {
                    sample.participants.push(P {
                        puuid: id.into(),
                        team_id,
                        ..Default::default()
                    });
                }
                if id != account
                    && let Some(&own) = players.get(account)
                {
                    let entry = ((time, game_id), own, team_id);
                    let prev = met.entry(id.to_owned()).or_insert(entry);
                    *prev = (*prev).max(entry);
                }
            }
            graph.add(&sample);
        }
        for (id, (key, a, b)) in met {
            let text = if a > 0
                && b > 0
                && latest.get(account) == Some(&key)
                && latest.get(id.as_str()) == Some(&key)
            {
                if a == b {
                    "上局队友"
                } else {
                    "上局对手"
                }
            } else {
                "遇到过"
            };
            out.met.insert(id, text);
        }
        graph.infer(&mut roster, threshold);
        out.party = roster_groups(current, &roster);
        out
    }
    fn header(&self, ui: &mut Ui, team: &[&P]) {
        let mut counts = Map::new();
        for p in team {
            if let Some(&i) = self.party.get(&p.puuid) {
                *counts.entry(i).or_insert(0) += 1;
            }
        }
        for (i, n) in counts {
            chip(ui, format!("小队 {} · {n}黑", squad(i)), squad_color(i));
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

type RosterTag = (String, Color, Option<[usize; 2]>);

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
    Some(("闪现异位".into(), Color::hex(0x3a1bb8), Some([d, f])))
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

fn form_tags(h: &[&P], stats: &Records<'_>, t: &Theme) -> Vec<RosterTag> {
    let mut tags = vec![];
    if let Some(label) = solo_label(mean(
        h.iter()
            .filter_map(|q| stats.value(q, "soloKills", q.solo_kills)),
    )) {
        tags.push((label, t.accent, None));
    }
    if let Some(win) = h.iter().find_map(|p| stats.win(p)) {
        let n = h
            .iter()
            .filter_map(|p| stats.win(p))
            .take_while(|&v| v == win)
            .count();
        if n >= 3 {
            tags.push((
                format!("{n}连{}", if win { "胜" } else { "败" }),
                if win { t.success } else { t.danger },
                None,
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
                if let Some(tip) = tip {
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
                ui.row().px(3).rounded(3).bg(c.alpha(0.17)).children(|ui| {
                    ui.text(label).text_size(11).font_semibold().text_color(*c);
                });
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
    fn partial_history_and_latest_encounter() {
        let current = fixture(10, &[("first", 1), ("second", 1), ("self-id", 2)]);
        let a = fixture(1, &[("first", 100)]);
        let b = fixture(1, &[("second", 100)]);
        let both = fixture(2, &[("first", 200), ("second", 200), ("self-id", 100)]);
        let later = fixture(3, &[("first", 100)]);
        let mut wrong = fixture(4, &[("first", 100), ("second", 100)]);
        wrong.platform_id = "OTHER".into();
        let tags =
            RosterTags::collect(&current, "self-id", [&a, &b, &a, &wrong, &current], 2, true);
        assert!(tags.party.is_empty());
        let tags = RosterTags::collect(&current, "self-id", [&a, &both, &later, &b], 2, true);
        assert_eq!(tags.party.len(), 2);
        assert_eq!(tags.party["first"], tags.party["second"]);
        assert_eq!(tags.met["first"], "遇到过");
        assert_eq!(tags.met["second"], "上局对手");
        let split = fixture(4, &[("first", 100), ("second", 200), ("self-id", 100)]);
        let tags = RosterTags::collect(&current, "self-id", [&a, &b, &split], 2, true);
        assert_eq!(tags.met["first"], "上局队友");
        assert!(tags.party.is_empty());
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
        let tags = RosterTags::collect(&current, "", [], 5, true);
        assert_ne!(tags.party["first"], tags.party["third"]);
        current.participants[0].puuid.clear();
        let tags = RosterTags::collect(&current, "", [], 5, true);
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
        assert_eq!(tag(&games).unwrap().2, Some([2, 1]));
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
            &hist.iter().map(|r| r.1).collect::<Vec<_>>(),
            &Records::new(data.borrow()),
            &Theme::light(),
        ));
        assert_eq!(
            tags.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(),
            ["闪现异位", "场均单杀 0.5"]
        );
    }
}
