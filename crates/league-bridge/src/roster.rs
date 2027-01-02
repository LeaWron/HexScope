use super::*;

fn valid_id(id: &str) -> bool {
    id.bytes().any(|c| c.is_ascii_alphanumeric() && c != b'0')
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        && known_name(id)
}

pub fn public_identity(id: &str, name: &str) -> bool {
    valid_id(id) && known_name(name)
}

pub(super) fn missing_puuid(v: &Value) -> bool {
    v.is_null() || v == "" || v == "00000000-0000-0000-0000-000000000000"
}

pub(super) fn ordinary_id(id: &str) -> bool {
    id.len() <= 128 && valid_id(id) && !placeholder(id)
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
    !matches!(p["visibility"].as_str(), Some("HIDDEN" | "MASKED" | "ANONYMOUS" | "OBFUSCATED"))
        && visibility_matches(p, |_, _| false)
}

pub(super) fn visibility_matches(p: &Value, unknown: impl Fn(&str, &Value) -> bool) -> bool {
    [
        "nameVisibilityType",
        "visibilityType",
        "summonerNameVisibilityType",
    ]
    .iter()
    .all(|k| p.get(*k).is_none_or(|x| x == "VISIBLE" || unknown(k, x)))
        && [
            "unnamed",
            "isMasked",
            "masked",
            "isNameMasked",
            "isNameObfuscated",
            "isPseudonym",
            "isPseudonymized",
            "isRestricted",
            "isAnonymous",
            "isHidden",
            "isNameHidden",
            "obfuscated",
            "anonymized",
            "isObfuscated",
            "isAnonymized",
            "anonymous",
            "hidden",
        ]
        .iter()
        .all(|k| p.get(*k).is_none_or(|x| x == false
            || *k == "unnamed" && x == true && profile_source::current_riot_id(p)
            || unknown(k, x)))
}

pub(super) fn parse(region: &str, v: &Value, select: bool) -> MatchRecord {
    parse_live(region, v, select, None).0
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SeatIdentity {
    Hidden,
    Pending,
    DisplayOnly(String),
    /// Complete identity. Profile and history permissions still apply independently.
    Public,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSeat {
    pub identity: SeatIdentity,
    pub is_self: bool,
}

fn allowed(p: &Value, region: &str) -> bool {
    profile_source::local_region(p, region) && profile_allowed(p)
}

pub(super) fn profile_allowed(p: &Value) -> bool {
    name_visible(p)
}

fn placeholder(s: &str) -> bool {
    let lower = s.trim().to_lowercase();
    let base = lower.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, ' ' | '_' | '-'));
    !known_name(s)
        || s.chars().any(char::is_control)
        || matches!(
            base,
            "summoner"
                | "召唤师"
                | "召喚師"
                | "隱藏"
                | "已隱藏"
                | "已隐藏"
                | "匿名玩家"
                | "隱名"
                | "anonymous"
                | "匿名"
                | "隐藏"
                | "unknown"
                | "hidden"
                | "obfuscated"
                | "redacted"
                | "private"
                | "anonymized"
        )
        || s.chars()
            .all(|c| c.is_whitespace() || "0-_*?？•＊".contains(c))
}

const LABELS: [&str; 7] = [
    "gameName",
    "summonerName",
    "riotIdGameName",
    "displayName",
    "tagLine",
    "riotIdTagLine",
    "riotIdTagline",
];
pub(super) fn normalized_labels(row: &Value) -> std::borrow::Cow<'_, Value> {
    let mut value = std::borrow::Cow::Borrowed(row);
    if LABELS.iter().any(|k| row[*k].is_u64()) {
        normalize_numbers(value.to_mut());
    }
    value
}
pub(super) fn normalize_numbers(row: &mut Value) {
    for key in LABELS {
        if let Some(n) = row[key].as_u64() {
            row[key] = Value::String(n.to_string());
        }
    }
}

pub(super) fn checked_name(p: &Value, current: bool) -> Option<(&str, &str)> {
    if !name_visible(p) {
        return None;
    }
    let paired = profile_source::modern_pair(p).is_some();
    for key in [
        "gameName",
        "riotIdGameName",
        "summonerName",
        "riotId",
        "displayName",
    ] {
        let Some(v) = p.get(key).filter(|v| !v.is_null()) else {
            continue;
        };
        if paired && matches!(key, "displayName" | "summonerName") {
            if let Some(raw) = v.as_str().filter(|s| !s.trim().is_empty())
                && placeholder(riot_id_parts(raw, "").0)
            {
                return None;
            }
            continue;
        }
        let raw = v.as_str()?;
        if raw.trim().is_empty() {
            continue;
        }
        let (name, tag) = riot_id_parts(raw, "");
        if placeholder(name) || name.chars().any(profile_source::invalid_char)
            || (raw.contains('#') && tag.is_empty())
            || raw.chars().any(char::is_control)
        {
            return None;
        }
    }
    for (key, tag_key) in [
        ("gameName", "tagLine"),
        ("riotIdGameName", "riotIdTagline"),
        ("riotIdGameName", "riotIdTagLine"),
    ] {
        let Some(value) = p.get(tag_key).filter(|v| !v.is_null()) else {
            continue;
        };
        let raw = value.as_str()?.trim();
        let tag = raw.strip_prefix('#').unwrap_or(raw).trim();
        if tag.is_empty() {
            continue;
        }
        let (_, embedded) = riot_id_parts(p[key].as_str().unwrap_or_default(), "");
        if tag.contains('#')
            || tag.chars().any(char::is_control)
            || (!embedded.is_empty() && !embedded.eq_ignore_ascii_case(tag))
        {
            return None;
        }
    }
    let game = riot_id_parts(
        p["gameName"].as_str().unwrap_or_default(),
        p["tagLine"].as_str().unwrap_or_default(),
    );
    let riot = riot_id_parts(
        p["riotIdGameName"].as_str().unwrap_or_default(),
        p["riotIdTagline"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| p["riotIdTagLine"].as_str())
            .unwrap_or_default(),
    );
    let full = riot_id_parts(p["riotId"].as_str().unwrap_or_default(), "");

    let chosen = [game, riot, full]
        .into_iter()
        .find(|(n, t)| !n.is_empty() && !t.is_empty())
        .unwrap_or_else(|| public_name(p, current));
    for (name, tag) in [game, riot, full] {
        if tag.is_empty() && !full.1.is_empty() && game.1.is_empty() && riot.1.is_empty() {
            continue;
        }
        if !name.is_empty()
            && (!name.eq_ignore_ascii_case(chosen.0)
                || (!tag.is_empty() && !tag.eq_ignore_ascii_case(chosen.1)))
        {
            return None;
        }
    }
    if !chosen.0.is_empty()
        && ["tagLine", "riotIdTagLine", "riotIdTagline"]
            .iter()
            .any(|k| {
                let t = p[*k]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .trim_start_matches('#')
                    .trim();
                !t.is_empty() && !t.eq_ignore_ascii_case(chosen.1)
            })
    {
        return None;
    }
    if chosen.1.chars().any(profile_source::invalid_char) {
        return None;
    }
    Some(chosen)
}

pub(super) fn consistent_label(p: &Value, chosen: (&str, &str)) -> bool {
    if !chosen.1.is_empty() && checked_name(p, false) == Some(chosen) {
        return true;
    }
    let (n, t) = riot_id_parts(p["summonerName"].as_str().unwrap_or_default(), "");
    (n.is_empty() || n.eq_ignore_ascii_case(chosen.0))
        && (t.is_empty() || t.eq_ignore_ascii_case(chosen.1))
}

pub(super) fn consistent_ids(p: &Value, id: &str) -> bool {
    ["playerPuuid", "summonerPuuid", "obfuscatedPuuid"]
        .iter()
        .all(|key| {
            let value = &p[*key];
            value.is_null()
                || value.as_str().is_some_and(|v| {
                    v.trim().is_empty()
                        || v == "00000000-0000-0000-0000-000000000000"
                        || v == "0"
                        || (*key != "obfuscatedPuuid" && v == id)
                })
        })
}

pub(super) fn parse_live(
    region: &str,
    v: &Value,
    select: bool,
    me: Option<&Value>,
) -> (MatchRecord, Vec<LiveSeat>) {
    if !select {
        return parse_prepared(region, &recovery::prepare(v, region, None), false, me);
    }
    parse_prepared(region, v, true, me)
}

pub(super) fn parse_prepared(region: &str, v: &Value, select: bool, me: Option<&Value>)
    -> (MatchRecord, Vec<LiveSeat>) {
    let mut seats = Vec::new();
    let data = if select { v } else { &v["gameData"] };
    let mut live = MatchRecord {
        platform_id: region.into(),
        game_id: if select {
            num(data, "gameId")
        } else {
            pick::number(&data["gameId"]).unwrap_or_default()
        },
        queue_id: if !select {
            pick::queue(data).unwrap_or_default()
        } else {
            data["queue"]["id"]
                .as_i64()
                .unwrap_or_else(|| num(data, "queueId"))
        },
        ..Default::default()
    };
    let sides = if select {
        vec!["myTeam", "theirTeam"]
    } else {
        pick::sides(data)
    };
    let rows: Vec<_> = sides
        .into_iter()
        .map(|key| {
            data[key]
                .as_array()
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
        })
        .collect();
    let valid = allowed(v, region)
        && allowed(data, region)
        && (select
            || v.get("gameId")
                .is_none_or(|g| pick::placeholder(g) || pick::number(g) == Some(live.game_id)))
        && v.get("phase")
            .is_none_or(|x| x == if select { "ChampSelect" } else { "InProgress" });
    let valid = valid && me.is_none_or(|m| player_search::same_region(m, region));
    let account = me.filter(|m| allowed(m, region) && m["puuid"].as_str().is_some_and(ordinary_id));
    let local = data["localPlayerCellId"]
        .as_i64()
        .filter(|c| select && *c >= 0);
    let unique_cell = local.is_some()
        && rows
            .iter()
            .flatten()
            .filter(|q| q["cellId"].as_i64() == local)
            .count()
            == 1;
    let owner = account.and_then(|m| m["puuid"].as_str());
    let owner_present =
        owner.is_some() && rows.iter().flatten().any(|q| q["puuid"].as_str() == owner);
    let own_number = account.and_then(plain_number).filter(|n| {
        !select
            && !owner_present
            && v["phase"] == "InProgress"
            && current_game(v)
            && live.game_id > 0
            && live.queue_id > 0
            && v.get("queueId")
                .is_none_or(|q| pick::number(q) == Some(live.queue_id))
            && v["queue"]
                .get("id")
                .is_none_or(|q| pick::number(q) == Some(live.queue_id))
            && rows
                .iter()
                .flatten()
                .filter(|p| pick::number(&p["summonerId"]) == Some(*n))
                .count()
                == 1
            && rows.iter().flatten().all(|p| {
                ["playerPuuid", "summonerPuuid", "obfuscatedPuuid"]
                    .iter()
                    .all(|k| p[*k].as_str() != owner)
            })
    });
    let teams: Vec<_> = rows
        .iter()
        .map(|side| {
            let mut ids = side.iter().filter_map(|p| pick::team_key(p));
            let first = ids.next()?;
            ids.all(|id| id == first).then_some(first)
        })
        .collect();
    let relative = select && rows.iter().flatten().all(|p| pick::team_key(p).is_none());
    if relative {
        live.source = "relative".into();
    }
    let dual = rows.len() == 2 && recovery::dual(live.queue_id);
    // A lone reversed label on a numeric-only seat cannot authorize reassignment.
    let ambiguous_side = dual && !select && rows.iter().enumerate().any(|(i, side)| {
        teams[1-i].is_none() && teams[i] == Some(if i == 0 { 200 } else { 100 })
            && side.iter().any(|p| plain_number(p).is_some() && string(&p["puuid"]).is_empty())
    });
    for (i, side) in rows.iter().enumerate() {
        let fallback = if relative {
            i as i64 + 1
        } else if dual && teams[i].is_none() {
            match teams[1 - i] {
                Some(100) => 200,
                Some(200) => 100,
                _ => (i as i64 + 1) * 100,
            }
        } else {
            (i as i64 + 1) * 100
        };
        let mut parties = std::collections::BTreeMap::<(i64, i64), Vec<usize>>::new();
        for p in side {
            let team = if ambiguous_side { (i as i64 + 1) * 100 }
                else { pick::team_key(p).or(teams[i]).unwrap_or(fallback) };
            let normalized = normalized_labels(p);
            let p = normalized.as_ref();
            let by_number = own_number.is_some()
                && own_number == plain_number(p)
                && missing_puuid(&p["puuid"])
                && !game_roster::restricted(p);
            let id = if by_number {
                owner.unwrap().to_owned()
            } else {
                string(&p["puuid"])
            };
            let mut seat = ParticipantRecord {
                team_id: team,
                platform_id: region.into(),
                game_id: live.game_id,
                champion_id: pick::number(&p["championId"]).unwrap_or_default(),
                ..Default::default()
            };
            let mut view = LiveSeat {
                identity: SeatIdentity::Hidden,
                is_self: false,
            };
            let missing = !by_number && (p.get("puuid").is_none_or(|x| x.is_null() || x == "")
                || !select && missing_puuid(&p["puuid"]) && plain_number(p).is_some());
            let unique = by_number
                || ordinary_id(&id)
                    && rows
                        .iter()
                        .flatten()
                        .filter(|q| {
                            ["puuid", "playerPuuid", "summonerPuuid", "obfuscatedPuuid"]
                                .iter()
                                .any(|key| q[*key] == id)
                        })
                        .count()
                        == 1;
            let explicit = [
                "nameVisibilityType",
                "visibilityType",
                "summonerNameVisibilityType",
            ]
            .iter()
            .any(|k| p[*k] == "VISIBLE");
            let ordinary = ["summonerName", "gameName", "riotIdGameName"]
                .iter()
                .any(|k| p[*k].as_str().is_some_and(|s| !s.trim().is_empty()));
            if valid
                && p.is_object()
                && consistent_ids(p, &id)
                && p.get("visibility").is_none_or(|v| v == "VISIBLE")
                && !game_roster::restricted(p)
                && profile_source::local_region(p, region)
                && (missing || unique)
                && let Some((mut bare, mut tag)) = checked_name(p, false).or_else(|| {
                    // An inconsistent label can be refreshed by PUUID. Never recover a masked row.
                    (unique
                        && [
                            "gameName",
                            "summonerName",
                            "riotId",
                            "riotIdGameName",
                            "displayName",
                        ]
                        .iter()
                        .all(|k| {
                            p[*k].as_str().is_none_or(|raw| {
                                raw.trim().is_empty() || !placeholder(riot_id_parts(raw, "").0)
                            })
                        }))
                    .then_some(("", ""))
                })
            {
                if by_number
                    && !bare.is_empty()
                    && !account
                        .and_then(|m| checked_name(m, true))
                        .is_some_and(|(n, t)| n == bare && (tag.is_empty() || tag == t))
                {
                    seats.push(view);
                    live.participants.push(seat);
                    continue;
                }
                let cell = p["cellId"].as_i64();
                let at_local = unique_cell && cell == local && i == 0;
                let cell_conflict = select
                    && ((local.is_some()
                        && cell.is_some()
                        && local != cell
                        && owner == Some(id.as_str()))
                        || (at_local && unique && owner.is_some() && owner != Some(id.as_str())));
                if cell_conflict {
                    seats.push(view);
                    live.participants.push(seat);
                    continue;
                }
                let matched = unique && owner == Some(id.as_str());
                view.is_self = account.is_some()
                    && if matched {
                        !select || (i == 0 && (local.is_none() || at_local))
                    } else {
                        missing && at_local && !owner_present
                    };
                let fallback = bare.is_empty() && matched && view.is_self;
                if fallback && let Some(pair) = account.and_then(|m| checked_name(m, true)) {
                    (bare, tag) = pair;
                }
                if !select {
                    seat.premade_group_id = p["premadeGroupId"]
                        .as_str()
                        .filter(|id| ordinary_id(id) && *id != "0")
                        .map(str::to_owned);
                    // Keep explicit groups authoritative and separate from numeric IDs.
                    if seat.premade_group_id.is_none()
                        && let Some(group) =
                            pick::strict_number(&p["teamParticipantId"]).filter(|n| *n > 0)
                    {
                        parties
                            .entry((team, group))
                            .or_default()
                            .push(live.participants.len());
                    }
                }
                if unique {
                    seat.puuid = id.clone();
                }
                view.identity = if bare.is_empty() {
                    SeatIdentity::Pending
                } else if missing {
                    if explicit {
                        SeatIdentity::DisplayOnly(riot_id(bare, tag))
                    } else {
                        SeatIdentity::Pending
                    }
                } else if (ordinary
                    || fallback
                    || (!tag.is_empty() && p["riotId"].as_str().is_some_and(|v| v.contains('#')))
                    || (explicit
                        && (p["displayName"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty())
                            || !tag.is_empty())))
                    && public_identity(&id, bare)
                {
                    seat.riot_name = bare.into();
                    seat.riot_tag = tag.into();
                    SeatIdentity::Public
                } else {
                    SeatIdentity::Pending
                };
            }
            seats.push(view);
            live.participants.push(seat);
        }
        for ((team, group), members) in parties {
            if members.len() > 1 {
                for index in members {
                    live.participants[index].premade_group_id =
                        Some(format!("team:{team}:{group}"));
                }
            }
        }
    }
    (live, seats)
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
        m.participants[1..4]
            .iter()
            .all(|p| { p.puuid.is_empty() && p.riot_name.is_empty() && p.riot_tag.is_empty() })
    );
    assert_eq!(m.participants[4].riot_name,"Only");
}

#[derive(Debug, PartialEq)]
pub struct SideCount {
    pub team_id: i64,
    pub seats: usize,
    pub visible: usize,
    pub missing: Option<usize>,
}

/// Count every observed team without fabricating empty Arena seats.
pub fn roster_team_counts(m: &MatchRecord) -> Vec<SideCount> {
    let mut teams = std::collections::BTreeMap::new();
    for p in &m.participants {
        let side = teams.entry(p.team_id).or_insert(SideCount {
            team_id: p.team_id,
            seats: 0,
            visible: 0,
            missing: None,
        });
        side.seats += 1;
        side.visible += usize::from(public_identity(&p.puuid, &p.riot_name));
    }
    teams.into_values().collect()
}

/// Client rows include anonymous seats. Only pad known five-player queues in the view.
pub fn roster_counts(m: &MatchRecord) -> [SideCount; 2] {
    let observed = roster_team_counts(m);
    if observed.iter().any(|s| !matches!(s.team_id, 100 | 200)) && m.source != "relative" {
        let mut observed = observed.into_iter();
        return std::array::from_fn(|_| {
            observed.next().unwrap_or(SideCount {
                team_id: 0,
                seats: 0,
                visible: 0,
                missing: None,
            })
        });
    }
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
    let mut cap = recovery::standard_cap(m.queue_id);
    for p in &m.participants {
        if let Some(side) = sides.iter_mut().find(|s| s.team_id == p.team_id) {
            side.seats += 1;
            side.visible += usize::from(public_identity(&p.puuid, &p.riot_name));
            cap = cap.filter(|&n| side.seats <= n);
        } else {
            cap = None;
        }
    }
    if let Some(cap) = cap {
        for side in &mut sides {
            side.missing = Some(cap - side.seats);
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

#[cfg(test)]
mod live_tests {
    use super::*;
    use SeatIdentity::*;
    use serde_json::json;

    #[test]
    fn loopback_gameflow_recovery() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
        };
        let team = |start| {
            (start..start+5).map(|i|json!({"puuid":format!("uid{i}"),"championId":i,"obfuscatedPuuid":"","platformId":"TENCENT"})).collect::<Vec<_>>()
        };
        let mut game = json!({"phase":"InProgress","gameData":{"gameId":12,"teamOne":team(1),"teamTwo":team(6)}});
        for key in ["teamOne", "teamTwo"] {
            for i in 0..2 {
                game["gameData"][key][i]["teamParticipantId"] = json!(11);
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/lol-gameflow/v1/session",
            listener.local_addr().unwrap()
        );
        let server = std::thread::spawn(move || {
            for complete in [false, true] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = BufReader::new(&stream).lines().map(|line| line.unwrap());
                assert!(
                    request
                        .next()
                        .unwrap()
                        .starts_with("GET /lol-gameflow/v1/session ")
                );
                assert!(request.any(|line| line.is_empty()));
                if complete {
                    for key in ["teamOne", "teamTwo"] {
                        for p in game["gameData"][key].as_array_mut().unwrap() {
                            p["riotIdGameName"] = json!(format!("Test{}", p["championId"]));
                        }
                    }
                }
                let body = game.to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap();
        let read = || client.get(&url).send().unwrap().json::<Value>().unwrap();
        let first = read();
        let (m, seats) = parse_live("HN1", &first, false, None);
        assert_eq!(roster_counts(&m).map(|s| (s.seats, s.visible)), [(5, 0); 2]);
        assert!(seats.iter().all(|s| s.identity == Pending));
        assert!(m.participants[0].premade_group_id.is_some());
        assert!(m.participants.iter().all(|p| !p.puuid.is_empty()));
        let me = json!({"platformId":"HN1","puuid":"uid7","gameName":"Test7","tagLine":"ABC"});
        let (m, seats) = parse_live("HN1", &first, false, Some(&me));
        assert!(seats[6].is_self);
        assert_eq!(m.participants[6].riot_tag, "ABC");
        assert_eq!(roster_counts(&m).map(|s| s.visible), [0, 1]);
        let (m, _) = parse_live("HN1", &read(), false, Some(&me));
        assert_eq!(roster_counts(&m).map(|s| s.visible), [5, 5]);
        let party = |i: usize| m.participants[i].premade_group_id.as_deref();
        assert!(party(0).is_some() && party(0) == party(1));
        assert!(party(5).is_some() && party(5) == party(6));
        assert_ne!(party(0), party(5));
        server.join().unwrap();
    }

    #[test]
    fn explicit_names_and_redaction() {
        let data = json!({"myTeam":[
            {"gameName":"Text","tagLine":"AB","visibilityType":"VISIBLE"},
            {"displayName":"Shown","puuid":"x","nameVisibilityType":"VISIBLE"},
            {"riotId":"Name#123","puuid":"y","visibilityType":"VISIBLE"},
            {"riotId":"No#123","puuid":"z"},
            {"gameName":"Text"},
            {"gameName":"Conflict","riotIdGameName":"Other","puuid":"q"},
            {"puuid":"000-00","gameName":"Invalid"},
            {"puuid":"p","summonerName":"Summoner 2"}
        ]});
        let (m, s) = parse_live("HN1", &data, true, None);
        assert_eq!(s[0].identity, DisplayOnly("Text#AB".into()));
        assert_eq!(s[1].identity, Public);
        assert_eq!(m.participants[2].riot_tag, "123");
        assert_eq!(s[3].identity, Public);
        assert_eq!(s[4].identity, Pending);
        assert_eq!(s[5].identity, Pending);
        assert_eq!(m.participants[5].puuid, "q");
        assert!(s[6..].iter().all(|x| x.identity == Hidden));
        for i in [0, 4, 6, 7] {
            let p = &m.participants[i];
            assert!(p.puuid.is_empty() && p.riot_name.is_empty() && p.riot_tag.is_empty());
        }
    }

    #[test]
    fn local_cell_and_denials() {
        let me = json!({"puuid":"mine","displayName":"Local"});
        let mut v = json!({"localPlayerCellId":0,"myTeam":[{"cellId":0,"championId":5},{"cellId":1,"championId":5}]});
        let modern = json!({"puuid":"mine","gameName":"Local","tagLine":"001","unnamed":true});
        assert!(parse_live("HN1", &v, true, Some(&modern)).1[0].is_self);
        let check = |v: &Value| parse_live("HN1", v, true, Some(&me)).1;
        assert_eq!(
            check(&v)[0],
            LiveSeat {
                identity: Pending,
                is_self: true
            }
        );
        v["myTeam"][1]["cellId"] = json!(0);
        assert!(check(&v).iter().all(|s| !s.is_self));
        v["myTeam"][1] = json!({"cellId":1,"puuid":"mine"});
        assert!(check(&v).iter().all(|s| !s.is_self));
        v["myTeam"][0]["puuid"] = json!("mine");
        assert!(check(&v).iter().all(|s| !s.is_self && s.identity == Hidden));
        v["myTeam"][1] = json!({"cellId":1});
        assert_eq!(
            check(&v)[0],
            LiveSeat {
                identity: Public,
                is_self: true
            }
        );
        for label in ["PRIVATE", "UNKNOWN"] {
            let mut visible = v.clone();
            visible["myTeam"][0]["gameName"] = json!("Local");
            visible["myTeam"][0]["privacy"] = json!(label);
            assert_eq!(check(&visible)[0].identity, Public);
            assert!(profile_allowed(&visible["myTeam"][0]));
        }
        for (key, value) in [
            ("obfuscated", json!(true)),
            ("anonymized", json!(true)),
            ("nameVisibilityType", json!("HIDDEN")),
            ("currentPlatformId", json!("HN2")),
            ("gameName", json!("匿名")),
        ] {
            let mut bad = v.clone();
            bad["myTeam"][0][key] = value;
            assert_eq!(
                check(&bad)[0],
                LiveSeat {
                    identity: Hidden,
                    is_self: false
                }
            );
        }
        v["myTeam"][0] = json!({"cellId":0,"puuid":"other","gameName":"Other"});
        assert_eq!(check(&v)[0].identity, Hidden);
        v["myTeam"][0] = json!({"cellId":0,"puuid":"mine","gameName":"Name#A","tagLine":"B"});
        assert_eq!(check(&v)[0].identity, Public);
        assert_eq!(
            parse_live("HN1", &v, true, Some(&me)).0.participants[0].riot_name,
            "Local"
        );
        v["myTeam"][0] = json!({"cellId":0,"puuid":"mine"});
        v["platformId"] = json!("HN2");
        assert_eq!(check(&v)[0].identity, Hidden);
    }
}

#[test]
fn guard_visible_seats() {
    use serde_json::json;
    let good = json!({"puuid":"alpha","gameName":"Alpha","privacy":"PRIVATE","playerPuuid":null,"summonerPuuid":"","obfuscatedPuuid":"00000000-0000-0000-0000-000000000000"});
    let parse = |row: Value| {
        parse_live(
            "HN1",
            &json!({"platformId":"CN_HN1","myTeam":[row],"theirTeam":[{"puuid":"beta","gameName":"Beta"}]}),
            true,
            None,
        )
    };
    assert!(
        parse(good.clone())
            .1
            .iter()
            .all(|s| s.identity == SeatIdentity::Public)
    );
    for key in ["playerPuuid", "summonerPuuid", "obfuscatedPuuid"] {
        let mut bad = good.clone();
        bad[key] = json!("different");
        let (game, seats) = parse(bad);
        assert_eq!(seats[0].identity, SeatIdentity::Hidden, "{key}");
        assert!(game.participants[0].puuid.is_empty());
        assert_eq!(seats[1].identity, SeatIdentity::Public);
    }
}

// Parallel to the raw frame, never included in the public snapshot.
pub(super) fn candidates(
    game: &Value,
    live: &MatchRecord,
    seats: &[LiveSeat],
    me: &Value,
) -> Vec<(usize, i64, String)> {
    sources(game, live, seats, me).0
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct Numbers {
    pub slots: Vec<(usize, i64, i64)>,
    // A numeric profile may not claim another row's directly supplied ID.
    pub occupied: std::collections::HashSet<String>,
}

pub(super) fn sources(
    game: &Value,
    live: &MatchRecord,
    seats: &[LiveSeat],
    me: &Value,
) -> (Vec<(usize, i64, String)>, Numbers) {
    let d = &game["gameData"];
    let region = &live.platform_id;
    if live.game_id <= 0
        || game
            .get("gameId")
            .is_some_and(|v| !pick::placeholder(v) && pick::number(v) != Some(live.game_id))
        || !consistent_ids(me, me["puuid"].as_str().unwrap_or_default())
        || ![game, d, me].iter().all(|v| {
            profile_source::local_region(v, region)
                && !game_roster::restricted(v)
                && v.get("visibility").is_none_or(|x| x == "VISIBLE")
        })
        || !me["puuid"].as_str().is_some_and(ordinary_id)
    {
        return Default::default();
    }
    let rows: Vec<_> = pick::sides(d)
        .into_iter()
        .flat_map(|key| d[key].as_array().into_iter().flatten())
        .collect();
    let mut direct = vec![];
    let mut numbers = Numbers::default();
    let ids = ["puuid", "playerPuuid", "summonerPuuid", "obfuscatedPuuid"];
    for (i, p) in rows.iter().enumerate() {
        let Some(player) = live.participants.get(i) else {
            continue;
        };
        let team = player.team_id;
        // Resolve only the unique identifier supplied by this match.
        // No matching by name, side, champion or position.
        if !seats
            .get(i)
            .is_some_and(|s| s.identity == SeatIdentity::Pending && !s.is_self)
            || game_roster::restricted(p)
            || !profile_source::local_region(p, region)
            || p.get("visibility").is_some_and(|v| v != "VISIBLE")
            || !pick::consistent_team(p, team)
            || (player.puuid.is_empty()
                && checked_name(p, false).is_none_or(|(name, _)| !name.is_empty()))
        {
            continue;
        }
        if let Some(id) = p["puuid"]
            .as_str()
            .filter(|id| ordinary_id(id) && player.puuid == *id)
        {
            if rows
                .iter()
                .filter(|q| ids.iter().any(|k| q[*k] == id))
                .count()
                == 1
            {
                direct.push((i, team, id.to_owned()));
            }
        } else if seats
            .iter()
            .any(|s| s.is_self && s.identity == SeatIdentity::Public)
            && game["phase"] == "InProgress"
            && current_game(game)
            && pick::queue(d) == Some(live.queue_id)
            && game
                .get("queueId")
                .is_none_or(|q| pick::number(q) == Some(live.queue_id))
            && game["queue"]
                .get("id")
                .is_none_or(|q| pick::number(q) == Some(live.queue_id))
            && missing_puuid(&p["puuid"])
            && consistent_ids(p, "")
            && let Some(number) = plain_number(p)
            && Some(number) != pick::number(&me["summonerId"])
            && rows
                .iter()
                .filter(|q| pick::number(&q["summonerId"]) == Some(number))
                .count()
                == 1
        {
            numbers.slots.push((i, team, number));
        }
    }
    if !numbers.slots.is_empty() {
        for row in rows.into_iter().chain([me]) {
            for key in ids {
                if let Some(id) = row[key].as_str().filter(|s| !s.is_empty()) {
                    numbers.occupied.insert(id.into());
                }
            }
        }
    }
    (direct, numbers)
}

pub(super) fn plain_number(p: &Value) -> Option<i64> {
    let id = pick::strict_number(&p["summonerId"]).filter(|n| *n > 0)?;
    let clear = |v: &Value| v.is_null() || v == "" || pick::strict_number(v) == Some(0);
    (clear(&p["obfuscatedSummonerId"]) && clear(&p["encryptedSummonerId"])).then_some(id)
}

#[test]
fn numeric_labels_and_private_gameflow() {
    let g = serde_json::json!({"gameData":{"teamOne":[{"puuid":"uid1","gameName":1234,"tagLine":5678},{"puuid":"uid2","gameName":"Visible","privacy":"PRIVATE"}]}});
    let (m, s) = parse_live("HN1", &g, false, None);
    assert_eq!(m.participants[0].riot_name, "1234");
    assert_eq!(m.participants[0].riot_tag, "5678");
    assert_eq!(m.participants[1].puuid, "uid2");
    assert_eq!(s[1].identity, SeatIdentity::Public);
}

#[test]
fn live_full_name_and_conflicts() {
    use serde_json::json;
    let mut row = json!({"puuid":"sample-b","riotId":"Synthetic#001"});
    let parse = |r: &Value| {
        parse_live(
            "TEST",
            &json!({"phase":"InProgress","gameData":{"teamTwo":[r]}}),
            false,
            None,
        )
        .0
        .participants
        .remove(0)
    };
    assert_eq!(parse(&row).puuid, "sample-b");
    row["riotIdGameName"] = json!("Synthetic");
    row["riotIdTagLine"] = json!("001");
    assert_eq!(parse(&row).riot_tag, "001");
    row["summonerName"] = json!("Old");
    assert_eq!(parse(&row).riot_name, "Synthetic");
    for (key, value) in [
        ("riotIdGameName", "Other"),
        ("riotIdTagLine", "002"),
        ("summonerName", "隱藏"),
        ("summonerName", "召喚師 3"),
        ("summonerName", "已隐藏"),
    ] {
        let mut r = row.clone();
        r[key] = json!(value);
        let p = parse(&r);
        assert_eq!(p.puuid.is_empty(), key == "summonerName");
        assert!(p.riot_name.is_empty());
    }
}

#[test]
fn numeric_live_champions_and_reversed_sides() {
    let g = serde_json::json!({"gameData":{
        "teamOne":[{"teamId":"200","championId":"6"}],
        "teamTwo":[{"teamId":100,"championId":"1"},{"championId":"01"}]
    }});
    let m = parse("LAB", &g, false);
    let rows: Vec<_> = m
        .participants
        .iter()
        .map(|p| (p.team_id, p.champion_id))
        .collect();
    assert_eq!(rows, [(200, 6), (100, 1), (100, 1)]);
}

#[test]
fn public_group_only() {
    let game = serde_json::json!({"gameData":{"gameId":42,"teamOne":[
{"puuid":"a","gameName":"Alpha","premadeGroupId":"group-a"},
{"puuid":"b","gameName":"Bravo","premadeGroupId":"group-a","isHidden":true},
{"puuid":"c","gameName":"Charlie","premadeGroupId":"0"}],"teamTwo":[]}});
    let (m, _) = parse_live("HN1", &game, false, None);
    assert_eq!(
        m.participants[0].premade_group_id.as_deref(),
        Some("group-a")
    );
    assert!(
        m.participants[1..]
            .iter()
            .all(|p| p.premade_group_id.is_none())
    );
}

#[test]
fn gameflow_team_participant_groups() {
    use serde_json::json;
    let mut game = json!({"phase":"InProgress","gameData":{"gameId":42,"teamOne":[
        {"puuid":"a","gameName":"Alpha","teamParticipantId":7},
        {"puuid":"b","gameName":"Bravo","teamParticipantId":"7"},
        {"puuid":"c","gameName":"Charlie","teamParticipantId":9},
        {"puuid":"d","gameName":"Delta","teamParticipantId":9,"isHidden":true},
        {"puuid":"e","gameName":"Echo","teamParticipantId":7,"premadeGroupId":"prior"}
    ],"teamTwo":[
        {"puuid":"f","gameName":"Foxtrot","teamParticipantId":7},
        {"puuid":"g","gameName":"Golf","teamParticipantId":7},
        {"puuid":"h","gameName":"Hotel","teamParticipantId":0},
        {"puuid":"i","gameName":"India","teamParticipantId":"0"}
    ]}});
    let groups = |game: &Value| {
        parse_live("HN1", game, false, None)
            .0
            .participants
            .into_iter()
            .map(|p| p.premade_group_id)
            .collect::<Vec<_>>()
    };
    let ids = groups(&game);
    assert!(ids[0].is_some() && ids[0] == ids[1]);
    assert!(ids[5].is_some() && ids[5] == ids[6] && ids[5] != ids[0]);
    assert_eq!(ids[4].as_deref(), Some("prior"));
    for i in [2, 3, 7, 8] {
        assert!(ids[i].is_none());
    }
    game["gameData"]["teamOne"][1]["puuid"] = json!("a");
    game["gameData"]["teamTwo"][1]["teamParticipantId"] = json!("07");
    let ids = groups(&game);
    for i in [0, 1, 5, 6] {
        assert!(ids[i].is_none());
    }
}

#[test]
fn eight_subteams() {
    let players: Vec<_> = (1..=8)
        .map(|id| serde_json::json!({"teamId":100,"playerSubteamId":id}))
        .collect();
    let game = serde_json::json!({"gameData":{"queueId":1700,"teamOne":players}});
    let m = parse("KR", &game, false);
    assert!(m.participants.iter().map(|p| p.team_id).eq(1..=8));
    assert_eq!(roster_team_counts(&m).len(), 8);
}

#[test]
fn named_variants_have_two_complementary_sides() {
    use serde_json::json;
    for q in [2410,2450,3240,3270,3280] {
        let g = json!({"gameData":{"queueId":q,"teamOne":[{"teamId":200}],"teamTwo":[{}]}});
        let m = parse("HN1",&g,false);
        assert_eq!((m.participants[0].team_id,m.participants[1].team_id),(200,100));
    }
    let p = json!({"gameName":"Modern","tagLine":"ABC","summonerName":{},"displayName":false});
    assert_eq!(checked_name(&p,false),Some(("Modern","ABC")));
}
