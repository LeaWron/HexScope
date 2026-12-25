use super::*;

pub fn public_identity(id: &str, name: &str) -> bool {
    id.bytes().any(|c| c.is_ascii_alphanumeric() && c != b'0')
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        && known_name(id)
        && known_name(name)
}

pub(super) fn known_name(s: &str) -> bool {
    !matches!(
        s.trim().to_lowercase().as_str(),
        "" | "匿名"
            | "隐藏"
            | "未知"
            | "hidden"
            | "anonymous"
            | "unknown"
            | "summoner"
            | "null"
            | "undefined"
            | "redacted"
            | "-1"
            | "obfuscated"
    )
}

pub(super) fn name_visible(p: &Value) -> bool {
    [
        "nameVisibilityType",
        "visibilityType",
        "summonerNameVisibilityType",
    ]
    .iter()
    .all(|k| p.get(*k).is_none_or(|x| x == "VISIBLE"))
        && ["isAnonymous", "isHidden", "isNameHidden"]
            .iter()
            .all(|k| p.get(*k).is_none_or(|x| x == false))
}

pub(super) fn parse(region: &str, v: &Value, select: bool) -> MatchRecord {
    let data = if select { v } else { &v["gameData"] };
    let mut live = MatchRecord {
        platform_id: region.into(),
        game_id: num(data, "gameId"),
        queue_id: data["queue"]["id"]
            .as_i64()
            .unwrap_or_else(|| num(data, "queueId")),
        ..Default::default()
    };
    let sides = if select {
        ["myTeam", "theirTeam"]
    } else {
        ["teamOne", "teamTwo"]
    };
    let rows = sides.map(|key| {
        data[key]
            .as_array()
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
    });
    let teams = rows.each_ref().map(|side| {
        let mut ids = side
            .iter()
            .flat_map(|p| [num(p, "teamId"), num(p, "team")])
            .filter(|id| matches!(id, 100 | 200));
        let first = ids.next()?;
        ids.all(|id| id == first).then_some(first)
    });
    let relative = select && teams[0] == teams[1];
    if relative {
        live.source = "relative".into();
    }
    for (i, side) in rows.iter().enumerate() {
        let team = if select {
            if relative {
                i as i64 + 1
            } else {
                teams[i].unwrap_or_else(|| 300 - teams[1 - i].unwrap())
            }
        } else {
            (i as i64 + 1) * 100
        };
        for p in side {
            let id = string(&p["puuid"]);
            let name = ["summonerName", "gameName", "riotIdGameName"]
                .iter()
                .find_map(|k| p[*k].as_str().filter(|s| !s.trim().is_empty()))
                .unwrap_or("");
            let (bare, tag) = public_name(p, false);
            let visible = public_identity(&id, riot_id_parts(name, "").0)
                && public_identity(&id, bare)
                && rows.iter().flatten().filter(|q| q["puuid"] == id).count() == 1;
            let mut seat = ParticipantRecord {
                team_id: team,
                platform_id: region.into(),
                game_id: live.game_id,
                champion_id: num(p, "championId"),
                ..Default::default()
            };
            if visible {
                seat.puuid = id;
                seat.riot_name = bare.into();
                seat.riot_tag = tag.into();
            }
            live.participants.push(seat);
        }
    }
    live
}

#[test]
fn visibility_and_side() {
    let v = serde_json::json!({"myTeam":[{"puuid":"a","summonerName":"A","team":200,"nameVisibilityType":"VISIBLE"},{"puuid":"secret","summonerName":"Secret","nameVisibilityType":"HIDDEN","championId":9},{"puuid":"dup","gameName":"D"}],"theirTeam":[{"puuid":"dup","gameName":"D"},{"puuid":"b","gameName":"匿名"}]});
    let m = parse("TEST", &v, true);
    assert_eq!(m.participants[0].team_id, 200);
    assert_eq!(m.participants[0].puuid, "a");
    assert_eq!(m.participants[1].champion_id, 9);
    assert!(
        m.participants[1..]
            .iter()
            .all(|p| p.puuid.is_empty() && p.riot_name.is_empty())
    );
}

#[test]
fn visible_names_keep_paired_tags() {
    let v = serde_json::json!({"myTeam":[
        {"puuid":"a","summonerName":"Old","gameName":"New","tagLine":"#00123"},
        {"puuid":"b","summonerName":"匿名","gameName":"B","tagLine":"TW"},
        {"puuid":"c","gameName":"C","tagLine":"TW","isHidden":true},
        {"puuid":"d","summonerName":"匿名#TW"},
        {"puuid":"e","riotId":"Only#TW"}
    ]});
    let m = parse("TEST", &v, true);
    assert_eq!(m.participants[0].riot_name, "New");
    assert_eq!(m.participants[0].riot_tag, "00123");
    assert!(
        m.participants[1..]
            .iter()
            .all(|p| { p.puuid.is_empty() && p.riot_name.is_empty() && p.riot_tag.is_empty() })
    );
}

#[derive(Debug, PartialEq)]
pub struct SideCount {
    pub team_id: i64,
    pub seats: usize,
    pub visible: usize,
    pub missing: Option<usize>,
}

/// Client rows include anonymous seats. Only pad known five-player queues in the view.
pub fn roster_counts(m: &MatchRecord) -> [SideCount; 2] {
    let ids = if m.source == "relative" {
        [1, 2]
    } else {
        [100, 200]
    };
    let mut sides = ids.map(|team_id| SideCount {
        team_id,
        seats: 0,
        visible: 0,
        missing: None,
    });
    let mut standard = matches!(m.queue_id, 400 | 420 | 430 | 440 | 450 | 490 | 700);
    for p in &m.participants {
        if let Some(side) = sides.iter_mut().find(|s| s.team_id == p.team_id) {
            side.seats += 1;
            side.visible += usize::from(public_identity(&p.puuid, &p.riot_name));
            standard &= side.seats <= 5;
        } else {
            standard = false;
        }
    }
    if standard {
        for side in &mut sides {
            side.missing = Some(5 - side.seats);
        }
    }
    sides
}

#[test]
fn counts_follow_client_rows() {
    use serde_json::json;
    let team = |base: usize| {
        (1..=5).map(|i|json!({"puuid":format!("p{}",base+i),"gameName":"Player","isAnonymous":base==5&&i==3})).collect::<Vec<_>>()
    };
    let mut data = json!({"gameId":22,"queue":{"id":420},"teamOne":team(0),"teamTwo":team(5)});
    let read = |d: &Value| parse("TEST", &json!({"gameData":d}), false);
    let live = read(&data);
    let [a, b] = roster_counts(&live);
    assert_eq!(
        (a.seats, b.seats, a.visible, b.visible, b.missing),
        (5, 5, 5, 4, Some(0))
    );
    assert!(live.participants[7].puuid.is_empty());
    data["teamTwo"] = json!([]);
    let partial = read(&data);
    assert_eq!(partial.participants.len(), 5);
    assert_eq!(roster_counts(&partial)[1].missing, Some(5));
    data["queue"]["id"] = json!(1700);
    assert_eq!(roster_counts(&read(&data))[1].missing, None);
    let select = parse("TEST", &json!({"myTeam":team(0),"theirTeam":team(5)}), true);
    assert_eq!(
        roster_counts(&select)[1],
        SideCount {
            team_id: 2,
            seats: 5,
            visible: 4,
            missing: None
        }
    );
}
