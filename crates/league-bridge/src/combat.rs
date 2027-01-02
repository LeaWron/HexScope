//! Display-only. Never export identity or use the combat join for profile lookup.
use super::*;
use game_names::{full_id, identity};

// The first token is the champion alias. Never use nicknames or fuzzy matches.
include!("../../app/src/hero_index.rs");

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveCombat {
    pub level: Option<u8>,
    pub kills: Option<u32>,
    pub deaths: Option<u32>,
    pub assists: Option<u32>,
    pub items: Option<Vec<i64>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombatGap {
    Unavailable,
    Restricted,
    MissingChampion,
    Ambiguous,
    NoStats,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingLivePlayer {
    pub team_id: i64,
    pub champion_id: i64,
    pub champion_name: String,
    pub display_name: String,
    pub combat: Option<LiveCombat>,
}

pub(super) struct Row {
    champion_name: String,
    display_name: String,
    team: i64,
    hero: Option<i64>,
    owner: bool,
    stats: std::result::Result<LiveCombat, CombatGap>,
}
fn hero(v: &Value) -> Option<i64> {
    let name = v["championName"].as_str().unwrap_or_default();
    let raw = v["rawChampionName"]
        .as_str()
        .and_then(|s| s.strip_prefix("game_character_displayname_"));
    let mut hits = INDEX.iter().filter(|(_, a, b, keys)| {
        name == *a
            || name == *b
            || raw.is_some_and(|key| {
                keys.split_whitespace()
                    .next()
                    .is_some_and(|id| id.eq_ignore_ascii_case(key))
            })
    });
    let id = hits.next()?.0;
    hits.next().is_none().then_some(id)
}
fn stats(v: &Value) -> std::result::Result<LiveCombat, CombatGap> {
    if game_roster::explicit_restriction(v) || !player_search::disclosed(v) {
        return Err(CombatGap::Restricted);
    }
    if v["isBot"] != false {
        return Err(CombatGap::Unavailable);
    }
    let score = |k: &str| v["scores"][k].as_u64()?.try_into().ok();
    let data = LiveCombat {
        level: v["level"]
            .as_u64()
            .and_then(|x| u8::try_from(x).ok())
            .filter(|x| *x > 0),
        kills: score("kills"),
        deaths: score("deaths"),
        assists: score("assists"),
        items: v["items"].as_array().and_then(|items| {
            let known: Vec<_> = items.iter()
                .filter_map(|x| pick::number(&x["itemID"]).filter(|&n| n > 0))
                .collect();
            (items.is_empty() || !known.is_empty()).then_some(known)
        }),
    };
    if data == LiveCombat::default() {
        Err(CombatGap::NoStats)
    } else {
        Ok(data)
    }
}
pub(super) fn parse(v: &Value, me: &str) -> Option<Vec<Row>> {
    if [v, &v["gameData"], &v["activePlayer"]]
        .into_iter()
        .any(|p| game_roster::explicit_restriction(p) || !player_search::disclosed(p))
    {
        return None;
    }
    let (name, tag) = full_id(me)?;
    let (active, line) = identity(&v["activePlayer"], true)?;
    if active != name || line.is_some_and(|t| t != tag) {
        return None;
    }
    let rows = v["allPlayers"].as_array()?;
    let mut labels = std::collections::HashMap::new();
    if rows
        .iter()
        .filter(|p| game_names::claims_owner(p, me, line.is_none()))
        .count()
        != 1
    {
        return None;
    }
    let mut out = Vec::new();
    for p in rows {
        let team = i64::from(game_names::team_id(p, &mut labels).unwrap_or_default());
        let id = identity(p, false);
        out.push(Row {
            champion_name: p["championName"].as_str().unwrap_or_default().into(),
            display_name: id.map(|(n,t)| riot_id(n,t.unwrap_or_default())).unwrap_or_default(),
            team,
            hero: hero(p),
            owner: id == Some((name, Some(tag))),
            stats: stats(p),
        });
    }
    if out.iter().filter(|p| p.owner).count() != 1
        || out
            .iter()
            .any(|p| p.owner && (p.team == 0 || matches!(p.stats, Err(CombatGap::Restricted))))
    {
        return None;
    }
    Some(out)
}
pub(super) fn join(
    st: &history::State,
    rows: &[Row],
    start: std::time::Instant,
    blocked: &[bool],
) -> Option<Vec<std::result::Result<LiveCombat, CombatGap>>> {
    let (_, m, seats) = st.roster_view.as_ref()?;
    if blocked.len() != m.participants.len() || seats.len() != blocked.len() { return None; }
    let (owner, _) = st.owner.as_ref()?;
    let mine = rows.iter().find(|r| r.owner)?;
    let i = seats.iter().position(|s| s.is_self)?;
    let me = &m.participants[i];
    if me.puuid != *owner
        || (mine.team > 0 && me.team_id != mine.team)
        || mine.hero != Some(me.champion_id)
        || matches!(mine.stats, Err(CombatGap::Restricted))
    {
        return None;
    }
    Some(
        m.participants
            .iter()
            .zip(seats)
            .zip(blocked)
            .enumerate()
            .map(|(i, ((p, s), blocked))| {
                let id = st
                    .privacy
                    .candidates
                    .iter()
                    .find(|(index, _, _)| *index == i)
                    .map_or(&p.puuid, |(_, _, id)| id);
                if *blocked
                    || s.identity == SeatIdentity::Hidden
                    || (!id.is_empty()
                        && (st.privacy.identity_stopped(id) || st.privacy.revoked_since(id, start)))
                {
                    return Err(CombatGap::Restricted);
                }
                if s.is_self {
                    return mine.stats.clone();
                }
                if p.champion_id <= 0 {
                    return Err(CombatGap::MissingChampion);
                }
                let mut hits = rows.iter().filter(|r| {
                    !r.owner
                        && (r.team == p.team_id
                            || (r.team < 0
                                && m.participants
                                    .iter()
                                    .filter(|q| q.champion_id == p.champion_id)
                                    .count()
                                    == 1
                                && rows
                                    .iter()
                                    .filter(|q| q.hero == Some(p.champion_id))
                                    .count()
                                    == 1))
                        && r.hero == Some(p.champion_id)
                });
                let hit = hits.next().ok_or(CombatGap::MissingChampion)?;
                if hits.next().is_some()
                    || m.participants
                        .iter()
                        .filter(|q| q.team_id == p.team_id && q.champion_id == p.champion_id)
                        .count()
                        != 1
                {
                    return Err(CombatGap::Ambiguous);
                }
                hit.stats.clone()
            })
            .collect(),
    )
}

#[test]
fn raw_alias_requires_unique_match() {
    let mut v = serde_json::json!({"championName":"Annie","rawChampionName":"game_character_displayname_Annie"});
    assert_eq!(hero(&v), Some(1));
    v["championName"] = serde_json::json!("奥拉夫");
    assert_eq!(hero(&v), None);
}

#[test]
fn missing_bot_flag_and_invalid_slots_are_local() {
    use serde_json::json;
    let mut v = json!({"activePlayer":{"riotId":"Null#1"},"allPlayers":[
        {"team":"ORDER","riotId":"Null#1"},
        {"team":"CHAOS","isBot":false,"riotId":"Bot#2","items":[null,{"itemID":0},{"itemID":42}]}]});
    let rows = parse(&v,"Null#1").unwrap();
    assert_eq!(rows[0].stats, Err(CombatGap::Unavailable));
    assert_eq!(rows[1].stats.as_ref().unwrap().items, Some(vec![42]));
    v["allPlayers"][0]["isMasked"] = json!(true);
    assert!(parse(&v,"Null#1").is_none());
}

pub(super) fn missing(m: &MatchRecord, rows: &[Row], cap: Option<usize>) -> Vec<MissingLivePlayer> {
    let teams = roster_team_counts(m);
    let mut slots = std::collections::HashMap::new();
    let mut frequency = std::collections::HashMap::new();
    for r in rows {
        if let Some(hero) = r.hero {
            *frequency.entry((r.team, hero)).or_insert(0usize) += 1;
        }
    }
    let valid = |r: &Row| {
        r.team > 0
            && r.hero
                .is_some_and(|h| h > 0 && frequency[&(r.team, h)] == 1)
            && !matches!(r.stats, Err(CombatGap::Restricted | CombatGap::Unavailable))
    };
    for team in &teams {
        let id = team.team_id;
        // An unknown existing champion could be any unmatched public row.
        if m.participants
            .iter()
            .any(|p| p.team_id == id && p.champion_id <= 0)
        {
            continue;
        }
        let limit = cap.unwrap_or_else(|| {
            if teams.len() == 2
                && recovery::dual(m.queue_id)
                && let Some(other) = teams.iter().find(|t| t.seats > team.seats)
            {
                return other.seats;
            }
            rows.iter().filter(|r| r.team == id && valid(r)).count()
        });
        slots.insert(id, limit.saturating_sub(team.seats));
    }
    rows.iter()
        .filter_map(|r| {
            let hero = r.hero?;
            if r.owner
                || !valid(r)
                || m.participants
                    .iter()
                    .any(|p| p.team_id == r.team && p.champion_id == hero)
            {
                return None;
            }
            let left = slots.get_mut(&r.team)?;
            *left = left.checked_sub(1)?;
            Some(MissingLivePlayer {
                team_id: r.team,
                champion_id: hero,
                champion_name: r.champion_name.clone(),
                display_name: r.display_name.clone(),
                combat: r.stats.clone().ok(),
            })
        })
        .collect()
}

#[test]
fn partial_feeds_fill_only_the_sixth_seat() {
    let mut m = MatchRecord {
        queue_id: 2400,
        ..Default::default()
    };
    for (team_id, size) in [(100, 5), (200, 6)] {
        for champion_id in 1..=size {
            m.participants.push(core_model::ParticipantRecord {
                team_id,
                champion_id,
                ..Default::default()
            });
        }
    }
    let row = |id| Row {
        team: 100,
        hero: Some(id),
        owner: id == 1,
        champion_name: String::new(),
        display_name: format!("Player{id}"),
        stats: Ok(LiveCombat::default()),
    };
    for known in [3, 4, 5] {
        let mut rows: Vec<_> = (1..=known).map(row).collect();
        rows.push(row(6));
        for cap in [None, Some(6)] {
            let gaps = missing(&m, &rows, cap);
            assert_eq!(gaps.len(), 1);
            assert_eq!(gaps[0].champion_id, 6);
        }
        assert!(missing(&m, &rows, Some(5)).is_empty());
        rows.push(row(7));
        assert_eq!(missing(&m, &rows, None).len(), 1);
        assert_eq!(missing(&m, &rows, Some(6)).len(), 1);
        rows.push(row(6));
        assert_eq!(missing(&m, &rows, Some(6))[0].champion_id, 7);
    }
}

#[test]
fn invalid_candidates_and_unknown_seats_are_team_local() {
    use serde_json::json;
    let feed = json!({"activePlayer":{"riotId":"Player1#ABC"},"allPlayers":[
        {"team":"ORDER","riotId":"Player1#ABC","championName":"安妮","isBot":false},
        {"team":"ORDER","championName":"奥拉夫","isBot":false},
        {"team":"CHAOS","championName":"加里奥","isBot":true},
        {"team":"CHAOS","championName":"崔斯特"},
        {"team":"CHAOS","championName":"赵信","isMasked":true,"isBot":false},
        {"team":"CHAOS","championName":"厄加特","isBot":false,"level":7}
    ]});
    let rows = parse(&feed, "Player1#ABC").unwrap();
    let mut m = MatchRecord::default();
    for (team_id, champion_id) in [(100, 1), (100, -1), (200, 2)] {
        m.participants.push(core_model::ParticipantRecord {
            team_id,
            champion_id,
            ..Default::default()
        });
    }
    let gaps = missing(&m, &rows, Some(6));
    assert_eq!(gaps.len(), 1);
    assert_eq!((gaps[0].team_id, gaps[0].champion_id), (200, 6));
}
