// LeagueAkari 14557723, match-card/utils/tags.tsx and zh-CN (MIT, see NOTICE.txt).
use super::*;

#[derive(Debug)]
pub(super) struct Tag {
    label: String,
    colors: [u32; 2],
    tip: String,
    priority: f64,
}

fn grouped(n: f64) -> String {
    let s = format!("{n:.0}");
    let mut result = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            result.push(',');
        }
        result.push(c);
    }
    result
}

fn count(name: &str, n: f64, colors: [u32; 2], priority: f64, tip: String) -> Tag {
    Tag {
        label: if n == 1. {
            name.into()
        } else {
            format!("{name}×{}", n.round())
        },
        colors,
        priority,
        tip,
    }
}

pub(super) fn tags(data: &Details, m: &MatchRecord, p: &P) -> Vec<Tag> {
    tags_with(data, m, Some(p), |_| None)
}

fn tags_with(
    data: &Details,
    m: &MatchRecord,
    focus: Option<&P>,
    precomputed_participation: impl Fn(&P) -> Option<f64>,
) -> Vec<Tag> {
    let Some(p) = focus else { return Vec::new() };
    let mut result = Vec::new();
    let row = |q: &P| data.get(&participant_key(q));
    let stat = |key: &str| row(p).and_then(|r| r.get(key)).copied().unwrap_or_default();
    // Only raw history rows distinguish absent numbers from explicit zeros.
    let missing = |q: &P, key: &str| row(q).is_some_and(|r| {
        r.contains_key("historyCount") && !r.contains_key(key)
    });
    // Riot's counters include each lower tier in a higher multikill.
    let triple = p.triple_kills - p.quadra_kills;
    let double = p.double_kills - p.triple_kills;
    let tiers = ["pentaKills", "quadraKills", "tripleKills", "doubleKills"];
    for ((name, n, priority), key) in [
        ("五杀", p.penta_kills, 20000),
        ("四杀", p.quadra_kills - p.penta_kills, 1300),
        ("三杀", triple, 300 + 15 * triple),
        ("双杀", double, 100 + 10 * double),
    ].into_iter().zip(tiers) {
        if missing(p, key) {
            break;
        }
        if n > 0 {
            result.push(count(
                name,
                n as f64,
                [0xc70036, 0xa50036],
                priority as f64,
                String::new(),
            ));
        }
    }
    let sgp = m.source != "lcu";
    let map = stat("mapId") as i64;
    if sgp && matches!(map, 11 | 12) {
        for (label, side, n, interval, colors, priority) in [
            (
                "越塔",
                "敌",
                p.kills_near_enemy_turret,
                5.,
                [0xec003f, 0xc70036],
                1660.,
            ),
            (
                "塔之子",
                "己",
                p.kills_under_own_turret,
                6.,
                [0x79716b, 0x57534d],
                1640.,
            ),
        ] {
            if n > 0
                && n as f64 >= m.game_duration as f64 / 60. / if map == 11 { interval } else { 1.5 }
            {
                result.push(count(
                    label,
                    n as f64,
                    colors,
                    priority,
                    format!("在{side}方塔下击杀 {n} 次"),
                ));
            }
        }
    }
    // Do not award rankings to a single-player summary or a pruned roster.
    let team = |q: &P| {
        row(q)
            .and_then(|r| r.get("playerSubteamId"))
            .map_or(q.team_id, |v| *v as i64)
    };
    let own = team(p);
    let full = own > 0
        && m.participants.iter().any(|q| team(q) > 0 && team(q) != own)
        && stat("historyCount") <= m.participants.len() as f64;
    let mut scores = Vec::new();
    if full {
        let mut kills = std::collections::HashMap::new();
        for q in &m.participants {
            let total = kills.entry(team(q)).or_insert(0.);
            *total += if missing(q, "kills") { f64::NAN } else { q.kills as f64 };
        }
        for q in &m.participants {
            let side = team(q);
            let cs = row(q).map_or(0., |r| {
                r.get("neutralMinionsKilled").copied().unwrap_or_default()
                    + r.get("totalMinionsKilled").copied().unwrap_or_default()
            });
            let dmg = q.total_damage_dealt_to_champions as f64;
            let mut values = [
                dmg,
                q.total_damage_taken as f64,
                q.total_heal as f64,
                q.damage_dealt_to_turrets as f64,
                if sgp {
                    q.total_damage_shielded_on_teammates as f64
                } else {
                    0.
                },
                q.gold_earned as f64,
                dmg / q.gold_earned.max(1) as f64,
                cs,
                q.kills as f64,
                precomputed_participation(q).unwrap_or_else(|| {
                    let total = kills[&side];
                    if missing(q, "assists") || !total.is_finite() {
                        return f64::NAN;
                    }
                    (q.kills + q.assists) as f64 / total.max(1.)
                }),
                q.time_ccing_others as f64,
            ];
            // Akari uses Math.max; an undefined operand invalidates that maximum.
            for (index, key) in [
                (0, "totalDamageDealtToChampions"), (1, "totalDamageTaken"),
                (2, "totalHeal"), (3, "damageDealtToTurrets"), (5, "goldEarned"),
                (6, "totalDamageDealtToChampions"), (6, "goldEarned"),
                (7, "neutralMinionsKilled"), (7, "totalMinionsKilled"),
                (8, "kills"), (10, "timeCCingOthers"),
            ] {
                if missing(q, key) {
                    values[index] = f64::NAN;
                }
            }
            scores.push((side, std::ptr::eq(q, p), values));
        }
    }
    // Stable insertion order matters for ties, especially damage, efficiency and CC.
    let metrics = [
        ("伤害", "伤害", [1800, 1750], [[0x9f0712; 2], [0xc10007; 2]]),
        ("承伤", "承伤", [1400, 1350], [[0x314158; 2], [0x45556c; 2]]),
        (
            "治疗",
            "治疗",
            [1600, 1550],
            [[0x007a55, 0x006045], [0x009966, 0x007a55]],
        ),
        (
            "拆塔",
            "对塔伤害",
            [900, 850],
            [[0x44403b, 0x57534d], [0x57534d, 0x79716b]],
        ),
        (
            "护盾",
            "护盾",
            [1500, 1450],
            [[0x0069a8, 0x00598a], [0x0084d1, 0x0069a8]],
        ),
        (
            "金币",
            "经济",
            [700, 650],
            [[0xbb4d00, 0x973c00], [0xe17100, 0xbb4d00]],
        ),
        (
            "伤转率",
            "伤转率",
            [1800, 930],
            [[0x497d00, 0x3c6300], [0x5ea500, 0x497d00]],
        ),
        ("补兵", "补兵", [600, 0], [[0xca3500, 0x9f2d00]; 2]),
        (
            "击杀",
            "击杀",
            [1200, 1150],
            [[0x7008e7, 0x5d0ec0], [0x7f22fe, 0x7008e7]],
        ),
        (
            "参团",
            "参团率",
            [1100, 1050],
            [[0x007595, 0x005f78], [0x0092b8, 0x007595]],
        ),
        (
            "控制",
            "控制",
            [1750, 1700],
            [[0xa800b7, 0x8a0194], [0xc800de, 0xa800b7]],
        ),
    ];
    for (i, (name, metric, priorities, palette)) in metrics.into_iter().enumerate() {
        match name {
            "金币" if sgp && p.solo_kills >= 2 => result.push(count(
                "单杀",
                p.solo_kills as f64,
                [0x432dd7, 0x372aac],
                1700.,
                format!("造成了 {} 次单杀", p.solo_kills),
            )),
            "击杀" if sgp => {
                let n = stat("maxCsAdvantageOnLaneOpponent");
                if n >= 40. {
                    result.push(count(
                        "压刀",
                        n,
                        [0xe17100, 0xbb4d00],
                        750. + n * 10.,
                        format!("同路补刀压制对手最多 {} 个", grouped(n.round())),
                    ));
                }
            }
            "控制" if sgp => {
                let n = stat("knockEnemyIntoTeamAndKill");
                if n >= 6. {
                    result.push(count(
                        "好钩",
                        n,
                        [0x8200db, 0x6e11b0],
                        660.,
                        format!("将敌方英雄击飞或拉入我方并击杀 {} 次", grouped(n)),
                    ));
                }
            }
            _ => (),
        }
        let Some((_, _, values)) = scores.iter().find(|s| s.1) else {
            continue;
        };
        let v = values[i];
        let outranks = |value: f64| !value.is_finite() || value > v;
        if v <= 0. || scores.iter().any(|s| s.0 == own && outranks(s.2[i])) {
            continue;
        }
        let rank = usize::from(scores.iter().any(|s| outranks(s.2[i])));
        if priorities[rank] == 0 {
            continue;
        }
        let scope = ["全场", "队伍"][rank];
        let total: f64 = scores.iter().filter(|s| s.0 == own).map(|s| s.2[i]).sum();
        let n = grouped(v);
        let tip = match name {
            "伤转率" => format!("{}最高伤转率：{:.2}%", ["", "队内"][rank], v * 100.),
            "参团" => format!("{scope}最高参团率：{:.2}%", v * 100.),
            "击杀" => format!("{scope}最多击杀：{n}"),
            "控制" => format!("{scope}最久控制，控制了敌方英雄 {n} 秒"),
            "补兵" => format!("全场最高补兵：{n}"),
            _ => format!(
                "{scope}最高{metric}：{n}，占队伍{metric}的 {:.2}%",
                v / total * 100.
            ),
        };
        result.push(Tag {
            label: format!("{}{name}", ["★ ", ""][rank]),
            colors: palette[rank],
            priority: priorities[rank] as f64,
            tip,
        });
    }
    result.sort_by(|a, b| b.priority.total_cmp(&a.priority));
    result
}

fn pill(ui: &mut Ui, tag: &Tag) {
    let color = Color::hex(tag.colors[ui.theme().is_dark() as usize]);
    let (_, trigger) = ui
        .row()
        .px(8)
        .py(2)
        .rounded(12)
        .bg(color)
        .children_with_response(|ui| {
            ui.text(&tag.label)
                .text_size(12)
                .line_height(16)
                .text_color(Color::hex(0xffffff));
        });
    if !tag.tip.is_empty() {
        ui.hover_card(&trigger).children(|ui| {
            ui.text(&tag.tip).text_size(12);
        });
    }
}

fn width_of(tag: &Tag) -> i32 {
    20 + tag
        .label
        .chars()
        .map(|c| if c.is_ascii() { 7 } else { 12 })
        .sum::<i32>()
}

pub(super) fn fits_inline(list: &[Tag], width: i32) -> bool {
    list.is_empty()
        || list.iter().map(width_of).sum::<i32>() <= width
        || width_of(&list[0]) + 40 <= width
}

pub(super) fn draw(ui: &mut Ui, list: &[Tag], width: i32) {
    if list.is_empty() {
        return;
    }
    let mut left = width;
    let overflow = list.iter().map(width_of).sum::<i32>() > width;
    ui.row().gap(4).items_center().children(|ui| {
        for (i, tag) in list.iter().enumerate() {
            if i > 0 && overflow && left < width_of(tag) + 40 {
                let bg = ui.theme().foreground.alpha(0.1);
                let (_, trigger) = ui
                    .row()
                    .px(8)
                    .py(2)
                    .rounded(12)
                    .bg(bg)
                    .children_with_response(|ui| {
                        ui.text(format!("+{}", list.len() - i))
                            .text_size(12)
                            .line_height(16);
                    });
                ui.hover_card(&trigger).children(|ui| {
                    ui.flow().w(280).gap(4).children(|ui| {
                        for t in &list[i..] {
                            pill(ui, t);
                        }
                    });
                });
                break;
            }
            pill(ui, tag);
            left -= width_of(tag);
        }
    });
}

#[test]
fn history_tag_rankings() {
    let mut game = MatchRecord::default();
    game.participants.push(P {
        team_id: 100,
        double_kills: 1,
        time_ccing_others: 14,
        gold_earned: 13960,
        ..Default::default()
    });
    let labels = |g: &MatchRecord| {
        tags(&Details::new(), g, &g.participants[0])
            .into_iter()
            .map(|t| t.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(labels(&game), ["双杀"]);
    game.participants.push(P {
        team_id: 200,
        puuid: "peer".into(),
        time_ccing_others: 15,
        gold_earned: 14000,
        ..Default::default()
    });
    assert_eq!(labels(&game), ["控制", "金币", "双杀"]);
    game.participants[1].time_ccing_others = 14;
    assert_eq!(labels(&game), ["★ 控制", "金币", "双杀"]);
    game.participants[0].double_kills = 0;
    game.participants[0].triple_kills = 1;
    assert_eq!(labels(&game), ["★ 控制", "金币", "三杀"]);
    let mut data = Details::new();
    data.entry(participant_key(&game.participants[1])).or_default()
        .insert("historyCount".into(), 2.);
    let tags = tags(&data, &game, &game.participants[0]);
    assert_eq!(tags.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["控制", "金币", "三杀"]);
}

#[test]
#[ignore = "requires HIST_TAG_CASES generated from LeagueAkari"]
fn history_tag_oracle() -> Result<()> {
    let cases: Vec<(serde_json::Value, Vec<(String, f64, String)>)> =
        serde_json::from_slice(&std::fs::read(std::env::var("HIST_TAG_CASES")?)?)?;
    assert!(!cases.is_empty());
    for (raw, expected) in cases {
        let bytes = serde_json::to_vec(&raw)?;
        let game = league_bridge::parse_sgp_match_json("TEST", &bytes)?;
        let mut data = core_model::history_metrics(&bytes)?;
        let rows = game
            .participants
            .iter()
            .map(|q| (participant_key(q), data.remove(&q.puuid).unwrap()))
            .collect();
        let actual = tags(&rows, &game, &game.participants[0])
            .into_iter()
            .map(|t| (t.label, t.priority, t.tip))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "game {}", game.game_id);
    }
    Ok(())
}
