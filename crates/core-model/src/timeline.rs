use super::MatchRecord;
use serde_json::Value as V;
use std::collections::BTreeMap;
#[derive(Clone, Debug, Default)]
pub struct Timeline {
    pub events: Vec<Event>,
    pub players: BTreeMap<i64, String>,
}
#[derive(Clone, Debug, Default)]
pub struct Event {
    pub at_ms: i64,
    pub kind: String,
    pub participant: Option<i64>,
    pub item: Option<i64>,
    pub skill: Option<i64>,
    pub level_up: String,
    pub killer: Option<i64>,
    pub victim: Option<i64>,
    pub assists: Vec<i64>,
    pub team: Option<i64>,
    pub building: String,
    pub lane: String,
    pub monster: String,
    pub monster_subtype: String,
    pub special: String,
    pub multi: Option<i64>,
    pub position: Option<(i64, i64)>,
    pub damage: Vec<Hit>,
    pub before: Option<i64>,
    pub after: Option<i64>,
}
#[derive(Clone, Debug, Default)]
pub struct Hit {
    pub source: Option<i64>,
    pub name: String,
    pub spell: String,
    pub physical: i64,
    pub magic: i64,
    pub true_damage: i64,
}
impl Timeline {
    pub fn player_id(&self, puuid: &str) -> Option<i64> {
        self.players
            .iter()
            .find_map(|(&id, p)| (p == puuid).then_some(id))
    }
}
/// At least one events array is required. Empty arrays are valid.
pub fn parse(game: &MatchRecord, raw: &str, summary: Option<&str>) -> Option<Timeline> {
    parse_with_coverage(game, raw, summary).map(|(timeline, _)| timeline)
}
/// Towers, inhibitors, dragons, barons, grubs and heralds. None means unknown.
pub fn objectives(summary: &str, team_id: i64) -> [Option<i64>; 6] {
    counts(summary, team_id)
}
pub fn perks(summary: &str, puuid: &str) -> Vec<i64> {
    runes(summary, puuid).unwrap_or_default()
}
fn read(raw: &str) -> Option<V> {
    if !within_limits(raw.as_bytes()) {
        return None;
    }
    serde_json::from_str(raw).ok()
}
fn within_limits(raw: &[u8]) -> bool {
    raw.len() <= 8 * 1024 * 1024
        && raw
            .iter()
            .copied()
            .filter(|b| matches!(b, b',' | b'[' | b'{'))
            .take(500001)
            .count()
            <= 500000
}
fn body(v: &V) -> &V {
    v.get("json").or_else(|| v.get("info")).unwrap_or(v)
}
fn rows(v: &V) -> impl Iterator<Item = &V> {
    v.as_array().into_iter().flatten()
}
fn positive(v: &V) -> Option<i64> {
    v.as_i64().filter(|n| *n > 0)
}
fn identity(p: &V) -> Option<&str> {
    let s = p
        .get("puuid")
        .or_else(|| p.pointer("/player/puuid"))?
        .as_str()?;
    (s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        && s.bytes().any(|c| !matches!(c, b'0' | b'-' | b'_'))
        && !matches!(
            s.to_ascii_lowercase().as_str(),
            "hidden" | "anonymous" | "unknown" | "null" | "redacted"
        ))
    .then_some(s)
}
fn check(v: &V, g: &MatchRecord) -> Option<bool> {
    let mut found = false;
    for part in [v, &v["json"], &v["info"], &v["metadata"]] {
        for key in ["platformId", "platform_id"] {
            if let Some(x) = part.get(key) {
                if !crate::same_platform(x.as_str()?, &g.platform_id) {
                    return None;
                }
            }
        }
        for key in ["gameId", "game_id", "matchId", "match_id"] {
            if let Some(x) = part.get(key) {
                let id = if let Some(s) = x.as_str() {
                    let digits = if let Some((prefix, d)) = s.rsplit_once('_') {
                        if !crate::same_platform(prefix, &g.platform_id) {
                            return None;
                        }
                        d
                    } else {
                        s
                    };
                    digits.parse().ok()?
                } else {
                    x.as_i64()?
                };
                if id != g.game_id {
                    return None;
                }
                found = true;
            }
        }
    }
    Some(found)
}
// An edge is unambiguous only if both endpoints have degree one.
fn mapping(primary: &V, extra: Option<&V>) -> BTreeMap<i64, String> {
    use std::collections::BTreeSet;
    let mut seats = BTreeMap::<i64, BTreeSet<String>>::new();
    let mut owners = BTreeMap::<String, BTreeSet<i64>>::new();
    let mut blocked = BTreeSet::new();
    for (index, source) in std::iter::once(primary).chain(extra).enumerate() {
        for key in ["participants", "participantIdentities"] {
            let mut seen = BTreeSet::new();
            for p in rows(&source[key]) {
                let Some(id) = positive(&p["participantId"]) else {
                    continue;
                };
                let names = seats.entry(id).or_default();
                if id > 128 || !seen.insert(id) {
                    blocked.insert(id);
                }
                if let Some(name) = identity(p) {
                    names.insert(name.into());
                    owners.entry(name.into()).or_default().insert(id);
                } else if p.get("puuid").is_some() || p.pointer("/player/puuid").is_some() {
                    blocked.insert(id);
                }
            }
        }
        if index == 0 {
            blocked.extend(
                seats
                    .iter()
                    .filter(|(_, names)| names.is_empty())
                    .map(|(&id, _)| id),
            );
        }
    }
    seats
        .into_iter()
        .filter_map(|(id, names)| {
            if blocked.contains(&id) || names.len() != 1 {
                return None;
            }
            let name = names.into_iter().next()?;
            (owners[&name].len() == 1).then_some((id, name))
        })
        .collect()
}
/// Returns the timeline and number of unreadable frames.
pub fn parse_with_coverage(
    g: &MatchRecord,
    raw: &str,
    summary: Option<&str>,
) -> Option<(Timeline, usize)> {
    if g.game_id <= 0 || g.platform_id.trim().is_empty() {
        return None;
    }
    let root = read(raw)?;
    let data = body(&root);
    let paired = !check(&root, g)?;
    if paired && (g.source != "lcu" || !root["frames"].is_array()) {
        return None;
    }
    let mut known = std::collections::BTreeSet::new();
    let mut repeated = std::collections::BTreeSet::new();
    for p in &g.participants {
        if !p.puuid.is_empty() && !known.insert(p.puuid.as_str()) {
            repeated.insert(p.puuid.as_str());
        }
    }
    let primary = mapping(data, None);
    let matches = |m: &BTreeMap<i64, String>| m.values().any(|s| known.contains(s.as_str()));
    if !primary.is_empty() && !matches(&primary) {
        return None;
    }
    let extra = match summary {
        Some(s) => {
            let extra = read(s)?;
            if paired
                && (!extra["participantIdentities"].is_array()
                    || !crate::same_platform(extra["platformId"].as_str()?, &g.platform_id))
            {
                return None;
            }
            if !check(&extra, g)? && (paired || primary.is_empty()) {
                return None;
            }
            let other = mapping(body(&extra), None);
            if (paired || !other.is_empty()) && !matches(&other) {
                return None;
            }
            Some(extra)
        }
        None if paired => return None,
        None => None,
    };
    let mut players = match extra.as_ref() {
        Some(v) => mapping(data, Some(body(v))),
        None => primary,
    };
    players.retain(|_, p| known.contains(p.as_str()) && !repeated.contains(p.as_str()));
    if players.is_empty() {
        return None;
    }
    let frames = data["frames"].as_array()?;
    if frames.is_empty() || frames.len() > 4096 {
        return None;
    }
    let mut events = vec![];
    let mut total = 0;
    let mut skipped_frames = 0;
    for f in frames {
        let Some(list) = f["events"].as_array() else {
            skipped_frames += 1;
            continue;
        };
        total += list.len();
        if total > 20000 {
            return None;
        }
        for e in list {
            check(e, g)?;
            if let Some(event) = event(e) {
                events.push(event)
            }
        }
    }
    events.sort_by_key(|e| e.at_ms);
    (skipped_frames < frames.len()).then_some((Timeline { players, events }, skipped_frames))
}
fn string(v: &V) -> String {
    v.as_str()
        .filter(|s| s.len() <= 256)
        .unwrap_or_default()
        .into()
}
fn event(e: &V) -> Option<Event> {
    let kind = string(&e["type"]);
    if kind.is_empty() {
        return None;
    }
    let pos = &e["position"];
    let amount = |x: &V| {
        x.as_i64()
            .filter(|n| (0..=i32::MAX as i64).contains(n))
            .unwrap_or(0)
    };
    Some(Event {
        at_ms: e["timestamp"]
            .as_i64()
            .filter(|t| (0..=86400000).contains(t))?,
        kind,
        participant: positive(&e["participantId"]),
        item: positive(&e["itemId"]),
        skill: positive(&e["skillSlot"]),
        level_up: string(&e["levelUpType"]),
        killer: e["killerId"].as_i64(),
        victim: positive(&e["victimId"]),
        assists: rows(&e["assistingParticipantIds"])
            .filter_map(positive)
            .collect(),
        team: positive(&e["teamId"]).or_else(|| positive(&e["killerTeamId"])),
        building: string(&e["buildingType"]),
        lane: string(&e["laneType"]),
        monster: string(&e["monsterType"]),
        monster_subtype: string(&e["monsterSubType"]),
        special: string(&e["killType"]),
        multi: positive(&e["multiKillLength"]),
        position: pos["x"].as_i64().zip(pos["y"].as_i64()),
        before: e["beforeId"].as_i64(),
        after: e["afterId"].as_i64(),
        damage: rows(&e["victimDamageReceived"])
            .filter(|h| h.is_object())
            .map(|h| Hit {
                source: h["participantId"].as_i64(),
                name: string(&h["name"]),
                spell: string(&h["spellName"]),
                physical: amount(&h["physicalDamage"]),
                magic: amount(&h["magicDamage"]),
                true_damage: amount(&h["trueDamage"]),
            })
            .collect(),
    })
}
fn counts(raw: &str, id: i64) -> [Option<i64>; 6] {
    let Some(v) = read(raw) else { return [None; 6] };
    objective_counts(&v, id)
}

pub fn archive_objectives(raw: &[u8], root: &V) -> [[Option<i64>; 6]; 2] {
    if !within_limits(raw) {
        return [[None; 6]; 2];
    }
    [100, 200].map(|id| objective_counts(root, id))
}

fn objective_counts(v: &V, id: i64) -> [Option<i64>; 6] {
    let mut teams = rows(&body(v)["teams"]).filter(|t| positive(&t["teamId"]) == Some(id));
    let Some(t) = teams.next() else {
        return [None; 6];
    };
    if teams.next().is_some() {
        return [None; 6];
    }
    [
        "tower",
        "inhibitor",
        "dragon",
        "baron",
        "horde",
        "riftHerald",
    ]
    .map(|k| {
        let count = |v: &V| v.as_i64().filter(|n| *n >= 0);
        count(&t["objectives"][k]["kills"]).or_else(|| count(&t[format!("{k}Kills")]))
    })
}
fn runes(raw: &str, s: &str) -> Option<Vec<i64>> {
    let root = read(raw)?;
    let v = body(&root);
    let ids = mapping(v, None);
    let mut ps = rows(&v["participants"]).filter(|p| {
        match positive(&p["participantId"]) {
            Some(id) => ids.get(&id).map(String::as_str) == Some(s),
            None => identity(p) == Some(s),
        }
    });
    let p = ps.next()?;
    if ps.next().is_some() {
        return None;
    }
    let mut out: Vec<_> = rows(&p["perks"]["styles"])
        .flat_map(|style| rows(&style["selections"]))
        .filter_map(|sel| positive(&sel["perk"]))
        .take(12)
        .collect();
    if out.is_empty() {
        let stats = p.get("stats").unwrap_or(p);
        out = (0..6)
            .filter_map(|i| positive(&stats[format!("perk{i}")]))
            .collect();
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn game() -> MatchRecord {
        MatchRecord {
            game_id: 42,
            platform_id: "TENCENT_TJ100".into(),
            participants: vec![crate::ParticipantRecord {
                puuid: "alice".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    #[test]
    fn lcu_frames_require_matching_detail() {
        let mut m = game();
        let raw = r#"{"frames":[{"events":[]}]}"#;
        let mut detail = json!({"gameId":42,"platformId":"TJ100",
            "participantIdentities":[{"participantId":1,"player":{"puuid":"alice"}}]});
        assert!(parse(&m, raw, Some(&detail.to_string())).is_none());
        m.source = "lcu".into();
        assert!(parse(&m, raw, None).is_none());
        assert_eq!(parse(&m, raw, Some(&detail.to_string())).unwrap().player_id("alice"), Some(1));
        for (key, bad) in [("gameId", json!(43)), ("platformId", json!("HN1")),
            ("participantIdentities", json!([{"participantId":1,"player":{"puuid":"other"}}]))] {
            let old = detail[key].take();
            detail[key] = bad;
            assert!(parse(&m, raw, Some(&detail.to_string())).is_none());
            detail[key] = old;
        }
    }

    #[test]
    fn partial_frames_and_conflicts() {
        let mut m = game();
        m.source = "lcu".into();
        let detail = json!({"gameId":42,"platformId":"TJ100","participantIdentities":[
            {"participantId":1,"puuid":"alice"},{"participantId":2,"puuid":"bob"},
            {"participantId":2,"puuid":"carol"},{"participantId":3,"puuid":"carol"}]});
        let mut raw = json!({"version":2,"metadata":{},"frames":[{},null,{"events":[
            {"type":"ITEM_PURCHASED","timestamp":123,"participantId":1,"itemId":1001}]}]});
        assert_eq!(mapping(&detail, None).len(), 1);
        let run = |v: &V| parse_with_coverage(&m, &v.to_string(), Some(&detail.to_string()));
        let (t, skipped) = run(&raw).unwrap();
        assert_eq!(
            (t.player_id("alice"), t.events.len(), skipped),
            (Some(1), 1, 2)
        );
        raw["platformId"] = json!("HN1");
        assert!(run(&raw).is_none());
    }
    #[test]
    fn details() {
        let raw = json!({"metadata":{"match_id":"TJ100_42"},"json":{"gameId":42,"participants":[{"participantId":7,"puuid":"alice"}],"frames":[{"events":[
 {"type":"CHAMPION_KILL","timestamp":5001,"killerId":7,"victimId":4,"assistingParticipantIds":[2],"position":{"x":5,"y":9},"victimDamageReceived":[{"participantId":7,"magicDamage":23,"spellName":"test"}]},
 {"type":"ITEM_PURCHASED","timestamp":123,"participantId":7,"itemId":1001},
 {"type":"ITEM_UNDO","timestamp":123,"beforeId":1001,"afterId":0},
 {"type":"SKILL_LEVEL_UP","timestamp":500,"skillSlot":3,"levelUpType":"NORMAL"},
 {"type":"CHAMPION_SPECIAL_KILL","timestamp":6000,"killType":"KILL_MULTI","multiKillLength":2},
 {"type":"ELITE_MONSTER_KILL","timestamp":7000,"killerTeamId":100,"monsterType":"DRAGON"},
 {"type":"ITEM_SOLD"}]}]}});
        let t = parse(&game(), &raw.to_string(), None).unwrap();
        assert_eq!(t.player_id("alice"), Some(7));
        let e = t.events;
        assert_eq!(e.len(), 6);
        assert_eq!(
            (e[0].item, e[0].at_ms, e[1].after, e[2].skill),
            (Some(1001), 123, Some(0), Some(3))
        );
        assert_eq!(e[3].position, Some((5, 9)));
        assert_eq!(e[3].assists, [2]);
        assert_eq!(e[3].damage[0].magic, 23);
        assert_eq!((e[4].multi, e[5].team), (Some(2), Some(100)));
    }
    #[test]
    fn fallback_and_conflicts() {
        let summary =
            r#"{"info":{"gameId":42,"participants":[{"participantId":7,"puuid":"alice"}]}}"#;
        let mut v = json!({"gameId":42,"frames":[{"events":[]}]});
        let run = |v: &V| parse(&game(), &v.to_string(), Some(summary));
        assert!(run(&v).unwrap().events.is_empty());
        assert!(parse(&game(), &v.to_string(), None).is_none());
        for bad in [
            json!({"gameId":43}),
            json!({"platformId":"HN1"}),
            json!({"metadata":{"matchId":"TJ100_41"}}),
            json!({"frames":[]}),
            json!({"frames":[{}]}),
            json!({"participants":[{"participantId":7,"puuid":""}]}),
            json!({"participants":[{"participantId":2,"puuid":"alice"}]}),
            json!({"participants":[{"participantId":7,"puuid":"alice"},{"participantId":8,"puuid":"alice"}]}),
        ] {
            let mut w = v.clone();
            w.as_object_mut()
                .unwrap()
                .extend(bad.as_object().unwrap().clone());
            assert!(run(&w).is_none(), "{bad}");
        }
        v["frames"] = json!(null);
        assert!(run(&v).is_none());
    }
    #[test]
    fn summary_fields() {
        let s = r#"{"info":{"teams":[{"teamId":100,"towerKills":4,"objectives":{"tower":{"kills":0},"horde":{"kills":3}},"riftHeraldKills":1}],"participants":[{"puuid":"alice","perks":{"styles":[{"selections":[{"perk":8005},{"perk":0}]}]}}]}}"#;
        assert_eq!(
            objectives(s, 100),
            [Some(0), None, None, None, Some(3), Some(1)]
        );
        assert_eq!(objectives(s, 200), [None; 6]);
        assert_eq!(perks(s, "alice"), [8005]);
        assert!(perks(s, "bob").is_empty());
        assert_eq!(
            perks(
                r#"{"participantIdentities":[{"participantId":5,"player":{"puuid":"alice"}}],"participants":[{"participantId":5,"stats":{"perk0":123}}]}"#,
                "alice"
            ),
            [123]
        );
    }
}
