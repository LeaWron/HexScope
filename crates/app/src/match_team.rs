const OBJECTIVE_NAMES: [&str; 6] = ["防御塔", "召唤水晶", "小龙", "男爵", "虚空巢虫", "峡谷先锋"];

fn objective_key(m: &MatchRecord, team: i64) -> String {
    format!("team:{team}:{}", record_key(&m.platform_id, m.game_id, ""))
}

fn cache_objectives(
    summary: &mut Details,
    m: &MatchRecord,
    bytes: &[u8],
    root: &serde_json::Value,
) {
    // Preserve the archive parser's input limits for arbitrary team IDs.
    if bytes.len() > 8 * 1024 * 1024
        || bytes
            .iter()
            .filter(|&&b| matches!(b, b',' | b'[' | b'{'))
            .take(500001)
            .count()
            > 500000
    {
        return;
    }
    let body = root
        .get("json")
        .or_else(|| root.get("info"))
        .unwrap_or(root);
    let mut teams = std::collections::BTreeMap::new();
    for row in body["teams"].as_array().into_iter().flatten() {
        if let Some(id) = row["teamId"].as_i64().filter(|&id| id > 0) {
            teams
                .entry(id)
                .and_modify(|v| *v = None)
                .or_insert(Some(row));
        }
    }
    for (team, row) in teams {
        let Some(row) = row else { continue };
        let values = [
            "tower",
            "inhibitor",
            "dragon",
            "baron",
            "horde",
            "riftHerald",
        ]
        .map(|k| {
            let count = |v: &serde_json::Value| v.as_i64().filter(|&n| n >= 0);
            count(&row["objectives"][k]["kills"]).or_else(|| count(&row[format!("{k}Kills")]))
        });
        for (name, n) in OBJECTIVE_NAMES.into_iter().zip(values) {
            if let Some(n) = n {
                summary
                    .entry(objective_key(m, team))
                    .or_default()
                    .insert(name.into(), n as f64);
            }
        }
    }
}

fn efficiency(d: f64, g: f64) -> Option<f64> {
    (d >= 0. && g > 0. && g.is_finite())
        .then(|| d / g * 100.)
        .filter(|n| n.is_finite())
}

// Without raw stats a default integer zero cannot establish that damage was recorded.
fn archived_efficiency(p: &P) -> Option<f64> {
    if p.total_damage_dealt_to_champions == 0 && p.platform_id != "DEMO" {
        return None;
    }
    efficiency(
        p.total_damage_dealt_to_champions as f64,
        p.gold_earned as f64,
    )
}

impl Records<'_> {
    fn conversion(&self, p: &P) -> Option<f64> {
        match self.0.get(&participant_key(p)) {
            Some(row) => efficiency(
                *row.get("totalDamageDealtToChampions")?,
                *row.get("goldEarned")?,
            ),
            None => archived_efficiency(p),
        }
    }
    fn draw_conversion(&self, ui: &mut Ui, p: &P, precision: usize) {
        let n = self.conversion(p);
        let s = n.map_or("—".into(), |v| format!("{v:.precision$}%"));
        let exact = n.map_or("数据不足".into(), |v| format!("{v:.2}%"));
        ui.text(format!("伤转 {s}"))
            .text_size(11)
            .tooltip(format!("对英雄伤害 ÷ 获得金币 × 100% · {exact}"));
    }
}

// Strokes in a 16 × 16 logical canvas. Separate paths leave the eyes and facets open.
fn objective_icon(ui: &mut Ui, index: usize, c: Color) {
    let paths: &[&[(u8, u8)]] = match index {
        0 => &[
            &[
                (2, 2),
                (2, 6),
                (5, 8),
                (4, 14),
                (12, 14),
                (11, 8),
                (14, 6),
                (14, 2),
                (11, 2),
                (11, 4),
                (9, 4),
                (9, 2),
                (7, 2),
                (7, 4),
                (5, 4),
                (5, 2),
                (2, 2),
            ],
            &[(8, 11), (8, 14)],
        ],
        1 => &[
            &[(8, 1), (13, 6), (8, 12), (3, 6), (8, 1), (8, 9)],
            &[(2, 10), (4, 14), (12, 14), (14, 10)],
        ],
        2 => &[&[
            (4, 14),
            (8, 10),
            (3, 9),
            (1, 3),
            (7, 6),
            (10, 1),
            (10, 5),
            (15, 8),
            (14, 10),
            (11, 9),
            (9, 14),
        ]],
        3 => &[
            &[
                (1, 2),
                (3, 10),
                (8, 15),
                (13, 10),
                (15, 2),
                (11, 6),
                (8, 1),
                (5, 6),
                (1, 2),
            ],
            &[(5, 8), (6, 9)],
            &[(10, 9), (11, 8)],
        ],
        4 => &[
            &[(5, 5), (8, 3), (11, 5), (12, 10), (8, 14), (4, 10), (5, 5)],
            &[(2, 3), (4, 7), (1, 10)],
            &[(14, 3), (12, 7), (15, 10)],
            &[(7, 8), (9, 8)],
        ],
        _ => &[
            &[(1, 2), (2, 8), (5, 13), (8, 15), (11, 13), (14, 8), (15, 2)],
            &[(3, 8), (8, 4), (13, 8), (8, 12), (3, 8)],
            &[(8, 7), (8, 9)],
        ],
    };
    let icon = ui.canvas(16, 16).paint(|p| {
        for path in paths {
            for pair in path.windows(2) {
                let point = |(x, y): (u8, u8)| (x as f32, y as f32);
                p.line(point(pair[0]), point(pair[1]), 1.55, c);
            }
        }
    });
    ui.tooltip(&icon, OBJECTIVE_NAMES[index]);
}

#[test]
fn team_summary_cases() {
    assert_eq!(efficiency(0., 1.), Some(0.));
    assert_eq!(efficiency(15000., 12000.), Some(125.));
    assert_eq!(efficiency(1., 0.), None);
    assert_eq!(efficiency(1., -1.), None);
    let m = MatchRecord::default();
    let mut data = Details::new();
    let raw = br#"{"info":{"teams":[{"teamId":7,"towerKills":3},{"teamId":200,"towerKills":0},{"teamId":100,"towerKills":1,"inhibitorKills":2,"dragonKills":3,"baronKills":4,"hordeKills":5,"riftHeraldKills":6}]}}"#;
    cache_objectives(&mut data, &m, raw, &serde_json::from_slice(raw).unwrap());
    assert_eq!(
        OBJECTIVE_NAMES.map(|k| data[&objective_key(&m, 100)][k]),
        [1., 2., 3., 4., 5., 6.]
    );
    assert_eq!(data[&objective_key(&m, 7)]["防御塔"], 3.);
    let red = &data[&objective_key(&m, 200)];
    assert_eq!(red["防御塔"], 0.);
    assert!(!red.contains_key("男爵"));
    let p = P {
        gold_earned: 1,
        ..Default::default()
    };
    data.entry(participant_key(&p))
        .or_default()
        .insert("goldEarned".into(), 1.);
    let cell = std::cell::RefCell::new(data);
    assert_eq!(Records::new(cell.borrow()).conversion(&p), None);
    cell.borrow_mut()
        .get_mut(&participant_key(&p))
        .unwrap()
        .insert("totalDamageDealtToChampions".into(), 0.);
    assert_eq!(Records::new(cell.borrow()).conversion(&p), Some(0.));
}
