//! Display-only snapshot from Riot's Live Client Data API. No LCU seat keys.
use reqwest::{Certificate, StatusCode, blocking::Client, redirect::Policy};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InGamePlayer {
    pub team_id: i32,
    pub display_name: String,
    pub champion_name: String,
    pub is_self: bool,
}

pub(crate) struct GameNames {
    pub(super) combat: Vec<super::combat::Row>,
    pub(crate) players: Vec<InGamePlayer>,
    pub(super) game_id: Option<i64>,
    pub(crate) game_time: f64,
}

const URL: &str = "https://127.0.0.1:2999/liveclientdata/allgamedata";
const LIMIT: u64 = 2 * 1024 * 1024;

fn client() -> Option<Client> {
    let ca = Certificate::from_pem(include_bytes!("riotgames.pem")).ok()?;
    Client::builder()
        .https_only(true)
        .tls_built_in_root_certs(false)
        .add_root_certificate(ca)
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_millis(500))
        .timeout(Duration::from_millis(1500))
        .build()
        .ok()
}

pub(crate) fn fetch(me: &str, include_names: bool) -> Option<GameNames> {
    full_id(me)?;
    let response = client()?.get(URL).send().ok()?;
    if response.status() != StatusCode::OK || response.content_length().is_some_and(|n| n > LIMIT) {
        return None;
    }
    decode_feed(response, me, include_names)
}

#[cfg(test)]
fn decode(input: impl Read, me: &str) -> Option<GameNames> {
    parse(&read_frame(input)?, me)
}

pub(super) fn decode_feed(input: impl Read, me: &str, include_names: bool) -> Option<GameNames> {
    let v = read_frame(input)?;
    let game_time = v["gameData"]["gameTime"].as_f64()?;
    let combat = super::combat::parse(&v, me);
    let names = include_names.then(|| parse(&v, me)).flatten();
    if names.is_none() && combat.is_none() {
        return None;
    }
    let mut game_id = None;
    for value in [v.get("gameId"), v["gameData"].get("gameId")]
        .into_iter()
        .flatten()
    {
        let id = super::pick::number(value)?;
        if game_id.replace(id).is_some_and(|prev| prev != id) {
            return None;
        }
    }
    Some(GameNames {
        game_id,
        game_time,
        combat: combat.unwrap_or_default(),
        players: names.map(|x| x.players).unwrap_or_default(),
    })
}

fn read_frame(input: impl Read) -> Option<Value> {
    let mut bytes = Vec::new();
    input.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn label(s: &str) -> Option<&str> {
    let lower = s.to_lowercase();
    let base = lower.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, ' ' | '_' | '-'));
    const PLACEHOLDERS: &[&str] = &[
        "anonymous",
        "anon",
        "anonymized",
        "hidden",
        "masked",
        "obfuscated",
        "redacted",
        "private",
        "restricted",
        "unknown",
        "unauthorized",
        "forbidden",
        "null",
        "none",
        "unnamed",
        "player",
        "summoner",
        "bot",
        "alias",
        "pseudonym",
        "匿名",
        "匿名玩家",
        "匿名召唤师",
        "召唤师",
        "玩家",
        "未知",
        "未知玩家",
        "隐藏",
        "已隐藏",
        "化名",
        "未公开",
        "身份未公开",
        "机器人",
        "电脑",
        "未授权",
        "未命名",
    ];
    if s.trim() != s
        || s.len() > 128
        || !s.chars().any(char::is_alphanumeric)
        || !super::profile_source::visible(s)
        || PLACEHOLDERS.contains(&base)
    {
        return None;
    }
    Some(s)
}

pub(super) fn full_id(s: &str) -> Option<(&str, &str)> {
    let (name, tag) = s.split_once('#')?;
    if !tag.chars().all(char::is_alphanumeric) {
        return None;
    }
    Some((label(name)?, label(tag)?))
}

// Nonstandard labels are local to this frame and must never match an LCU team by accident.
pub(super) fn team_id<'a>(row: &'a Value, labels: &mut HashMap<&'a str, i32>) -> Option<i32> {
    if let Some(key) = super::pick::team_key(row) {
        if let Some(id) = super::pick::number(&row["teamId"]) {
            let label = match row["team"].as_str() {
                Some("ORDER") => Some(100),
                Some("CHAOS") => Some(200),
                _ => super::pick::number(&row["team"]),
            };
            if label.is_some_and(|n| n != id) {
                return None;
            }
        }
        return i32::try_from(key).ok();
    }
    let team = &row["team"];
    if let Some(id) = super::pick::number(team) {
        return i32::try_from(id).ok().filter(|n| *n > 0);
    }
    match team.as_str()? {
        "ORDER" => Some(100),
        "CHAOS" => Some(200),
        other => {
            let next = -1 - i32::try_from(labels.len()).ok()?;
            Some(*labels.entry(label(other)?).or_insert(next))
        }
    }
}

// A malformed or masked duplicate must not silently disambiguate the owner.
pub(super) fn claims_owner(row: &Value, me: &str, name_only: bool) -> bool {
    let Some((name, tag)) = me.split_once('#') else {
        return false;
    };
    let name = name.to_lowercase();
    let full = me.to_lowercase();
    let tag = tag.to_lowercase();
    [
        "riotId",
        "summonerName",
        "riotIdGameName",
        "gameName",
        "displayName",
    ]
    .iter()
    .any(|k| {
        let Some(value) = row[*k].as_str() else {
            return false;
        };
        let value = value.to_lowercase();
        value == full
            || (name_only && value.split('#').next() == Some(name.as_str()))
            || (value == name
                && ["riotIdTagLine", "riotIdTagline", "tagLine"]
                    .iter()
                    .any(|field| {
                        row[*field]
                            .as_str()
                            .is_some_and(|t| t.to_lowercase() == tag)
                    }))
    })
}

pub(super) fn identity(v: &Value, _active: bool) -> Option<(&str, Option<&str>)> {
    if super::game_roster::restricted(v) {
        return None;
    }
    let mut name = None;
    let mut tag = None;
    let modern = super::profile_source::current_riot_id(v);
    let mut empty_legacy_name = false;
    for (key, value) in v.as_object()? {
        let (n, t) = match key.as_str() {
            "riotId" => {
                let (n, t) = full_id(value.as_str()?)?;
                (Some(n), Some(t))
            }
            "displayName" if modern && (value.is_null() || value == "") => continue,
            "summonerName" if value.is_null() || value.as_str() == Some("") => {
                empty_legacy_name = true;
                continue;
            }
            "summonerName" | "gameName" | "displayName" if value.as_str()?.contains('#') => {
                let (n, t) = full_id(value.as_str()?)?;
                (Some(n), Some(t))
            }
            "summonerName" | "riotIdGameName" | "gameName" | "displayName" => {
                (Some(label(value.as_str()?)?), None)
            }
            "riotIdTagLine" | "riotIdTagline" | "tagLine" => {
                if value.is_null() || value.as_str()?.trim().is_empty() {
                    continue;
                }
                let t = label(value.as_str()?)?;
                if !t.chars().all(char::is_alphanumeric) {
                    return None;
                }
                (None, Some(t))
            }
            _ => continue,
        };
        if modern && matches!(key.as_str(), "summonerName" | "displayName") {
            continue;
        }
        if let Some(n) = n
            && name.replace(n).is_some_and(|old| old != n)
        {
            return None;
        }
        if let Some(t) = t
            && tag.replace(t).is_some_and(|old| old != t)
        {
            return None;
        }
    }
    // An explicitly empty legacy field requires a complete public Riot ID.
    if empty_legacy_name && tag.is_none() {
        return None;
    }
    Some((name?, tag))
}

fn parse(frame: &Value, me: &str) -> Option<GameNames> {
    let game = &frame["gameData"];
    if super::game_roster::restricted(frame) || super::game_roster::restricted(game) {
        return None;
    }
    let game_time = game["gameTime"].as_f64()?;
    let (my_name, my_tag) = full_id(me)?;
    let (active, tag) = identity(&frame["activePlayer"], true)?;
    let rows = frame["allPlayers"].as_array()?;
    if !game_time.is_finite()
        || game_time < 0.0
        || active != my_name
        || tag.is_some_and(|t| t != my_tag)
    {
        return None;
    }
    let mut seen = HashSet::new();
    let mut players = Vec::with_capacity(rows.len());
    let mut labels = HashMap::new();
    if rows
        .iter()
        .filter(|row| claims_owner(row, me, tag.is_none()))
        .count()
        != 1
    {
        return None;
    }
    for row in rows {
        let Some((name, line)) = identity(row, false) else {
            continue;
        };
        let Some(line) = line else { continue };
        let display_name = format!("{name}#{line}");
        if row["isBot"] != false {
            continue;
        }
        let Some(team_id) = team_id(row, &mut labels) else {
            continue;
        };
        let Some(champion_name) = row["championName"].as_str().and_then(label) else {
            continue;
        };
        if !seen.insert(display_name.to_lowercase()) {
            continue;
        }
        players.push(InGamePlayer {
            team_id,
            is_self: display_name == me,
            display_name,
            champion_name: champion_name.to_owned(),
        });
    }
    if !players.iter().any(|p| p.is_self) {
        return None;
    }
    Some(GameNames {
        game_id: None,
        players,
        game_time,
        combat: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const ME: &str = "青云零#一区1";
    fn frame() -> Value {
        let rows=(0..10).map(|i|{
            let name=if i==0 {"青云零".to_owned()} else {format!("青云{i}")};
            json!({"team":if i<5 {"CHAOS"}else{"ORDER"},"championName":"九尾妖狐","isBot":false,"riotIdGameName":name,"riotIdTagLine":"一区1","summonerName":name,"riotId":format!("{name}#一区1")})
        }).collect::<Vec<_>>();
        json!({"gameData":{"gameTime":32.25},"activePlayer":{"summonerName":"青云零"},"allPlayers":rows})
    }

    #[test]
    fn optional_legacy_name_with_complete_id() {
        let me = "青云零#00123";
        for spelling in ["riotIdTagLine", "riotIdTagline"] {
            let mut v = frame();
            v["activePlayer"] = json!({"riotIdGameName":"青云零"});
            v["activePlayer"][spelling] = json!("00123");
            v["allPlayers"][0]["riotId"] = json!(me);
            v["allPlayers"][0]["riotIdTagLine"] = json!("00123");
            for row in v["allPlayers"].as_array_mut().unwrap() {
                row.as_object_mut().unwrap().remove("summonerName");
            }
            for legacy in [
                None,
                Some(json!("")),
                Some(Value::Null),
                Some(json!("青云零")),
            ] {
                if let Some(value) = legacy {
                    v["activePlayer"]["summonerName"] = value.clone();
                    v["allPlayers"][0]["summonerName"] = value;
                }
                let list = decode(v.to_string().as_bytes(), me).unwrap().players;
                assert_eq!(list.len(), 10);
                assert_eq!(list.iter().filter(|p| p.is_self).count(), 1);
                assert_eq!(list[0].display_name, me);
                assert!(parse(&v, "青云零#123").is_none());
            }
        }
    }

    #[test]
    fn legacy_name_does_not_relax_identity_checks() {
        let mut renamed = frame();
        renamed["allPlayers"][0]["summonerName"] = json!("其他名字");
        renamed["allPlayers"][2]["displayName"] = json!("旧名");
        assert_eq!(parse(&renamed, ME).unwrap().players.len(), 10);
        for path in ["/activePlayer", "/allPlayers/0"] {
            for (key, value) in [
                ("isAnonymous", json!(true)),
                ("summonerName", json!(false)),
                ("summonerName", json!("匿名")),
                ("gameName", json!("其他名字")),
                ("riotIdTagline", json!("冲突")),
            ] {
                let mut v = frame();
                v["activePlayer"]["riotId"] = json!(ME);
                let row = v.pointer_mut(path).unwrap();
                row["summonerName"] = Value::Null;
                row[key] = value;
                assert!(parse(&v, ME).is_none(), "{path} {key}");
            }
            let mut v = frame();
            let row = v.pointer_mut(path).unwrap();
            row["riotIdGameName"] = row["summonerName"].clone();
            row["summonerName"] = json!("");
            row.as_object_mut().unwrap().remove("riotId");
            row.as_object_mut().unwrap().remove("riotIdTagLine");
            assert!(parse(&v, ME).is_none());
        }
    }

    #[test]
    fn builds_tls_without_sending() {
        assert!(client().is_some());
        let _: fn(&str, bool) -> Option<GameNames> = fetch;
    }

    #[test]
    fn login_to_game_list_with_opposite_tag_spellings() {
        for (login, game) in [
            ("riotIdTagLine", "riotIdTagline"),
            ("riotIdTagline", "riotIdTagLine"),
        ] {
            let mut account = json!({"riotIdGameName":"青云零"});
            account[login] = json!("001AB");
            let (name, tag) = crate::public_name(&account, true);
            let me = crate::riot_id(name, tag);
            let mut v = frame();
            for row in v["allPlayers"].as_array_mut().unwrap() {
                let obj = row.as_object_mut().unwrap();
                obj.remove("riotId");
                obj.remove("riotIdTagLine");
                row[game] = json!("001AB");
            }
            let list = decode(v.to_string().as_bytes(), &me).unwrap().players;
            assert_eq!(list.iter().filter(|p| p.is_self).count(), 1);
            assert!(list[0].is_self);
            for team in [100, 200] {
                assert_eq!(list.iter().filter(|p| p.team_id == team).count(), 5);
            }
        }
    }

    #[test]
    fn split_tags_require_exact_agreement() {
        for key in ["riotIdTagLine", "riotIdTagline", "tagLine"] {
            let mut v = frame();
            let row = &mut v["allPlayers"][0];
            row.as_object_mut().unwrap().remove("riotId");
            row["riotIdTagLine"] = json!("");
            row["riotIdTagline"] = Value::Null;
            let me = "青云零#001AB";
            assert!(parse(&v, me).is_none());
            v["allPlayers"][0][key] = json!("001AB");
            v["activePlayer"][key] = json!("001AB");
            assert!(parse(&v, me).unwrap().players[0].is_self);
            assert!(parse(&v, "青云零#1AB").is_none());
            v["allPlayers"][0]["riotIdTagline"] = json!("其他");
            assert!(parse(&v, me).is_none());
        }
    }

    #[test]
    fn complete_snapshot() {
        let v = frame();
        let snapshot = decode(v.to_string().as_bytes(), ME).unwrap();
        assert_eq!(snapshot.game_time, 32.25);
        assert_eq!(snapshot.players.len(), 10);
        for (i, p) in snapshot.players.iter().enumerate() {
            assert_eq!(p.is_self, i == 0);
            assert_eq!(p.team_id, if i < 5 { 200 } else { 100 });
            assert_eq!(p.display_name, v["allPlayers"][i]["riotId"]);
            assert_eq!(p.champion_name, "九尾妖狐");
        }
    }

    #[test]
    fn requires_unique_self_or_full_active_id() {
        let mut v = frame();
        for wrong in [
            "",
            "青云零",
            "青云零#二区1",
            "青云1#一区1",
            "青云零#一区1#x",
        ] {
            assert!(parse(&v, wrong).is_none());
        }
        v["allPlayers"][1] =
            json!({"team":"CHAOS","isBot":false,"championName":"冰晶凤凰","riotId":"青云零#二区2"});
        assert!(parse(&v, ME).is_none());
        v["activePlayer"]["riotId"] = json!(ME);
        assert!(parse(&v, ME).is_some());
        v["activePlayer"]["riotIdTagLine"] = json!("二区2");
        assert!(parse(&v, ME).is_none());
    }

    #[test]
    fn isolates_masks_conflicts_and_bots() {
        for (key, value) in [
            ("isAnonymous", json!(true)),
            ("isBot", json!(true)),
            ("nameVisibilityType", json!("HIDDEN")),
            ("isPseudonym", json!(true)),
            ("riotIdGameName", json!("其他名字")),
            ("riotIdTagLine", json!("其他")),
            ("team", json!("NONE")),
            ("championName", Value::Null),
        ] {
            let mut v = frame();
            v["allPlayers"][2][key] = value;
            assert_eq!(parse(&v, ME).unwrap().players.len(), 9, "{key}");
        }
        for id in [
            "匿名#123",
            "Hidden 2#ABC",
            "召唤师1#123",
            "***#123",
            "青云零#一区1",
            "青云零",
            "青云零#",
            "青云零#A B",
        ] {
            let mut v = frame();
            v["allPlayers"][2] =
                json!({"team":"CHAOS","isBot":false,"championName":"冰晶凤凰","riotId":id});
            if id.starts_with("青云零") {
                assert!(parse(&v, ME).is_none());
            } else {
                assert_eq!(parse(&v, ME).unwrap().players.len(), 9);
            }
        }
    }

    #[test]
    fn arena_with_bot() {
        let mut v = frame();
        v["future"] = json!({});
        v["activePlayer"]["future"] = json!({"field":1});
        v["allPlayers"][0]["future"] = json!(42);
        v["gameData"]["future"] = json!(1);
        for i in 10..16 {
            v["allPlayers"].as_array_mut().unwrap().push(json!({"riotId":format!("旅人{i}#A"),"isBot":false,"championName":"安妮","team":format!("TEAM{i}")}));
        }
        v["allPlayers"][1]["isBot"] = json!(true);
        assert_eq!(parse(&v, ME).unwrap().players.len(), 15);
        assert!(super::super::combat::parse(&v, ME).is_some());
        v["allPlayers"][1] = json!({"riotId":ME,"privacy":"PRIVATE"});
        assert!(parse(&v, ME).is_none());
        assert!(super::super::combat::parse(&v, ME).is_none());
    }

    #[test]
    fn invalid_envelopes() {
        let mut v = frame();
        v["activePlayer"]["privacy"] = json!("PRIVATE");
        assert!(parse(&v, ME).is_some());
        let mut v = frame();
        v["allPlayers"].as_array_mut().unwrap().pop();
        assert_eq!(parse(&v, ME).unwrap().players.len(), 9);
        for time in ["-1", "null", "1e999", "NaN"] {
            assert!(decode(frame().to_string().replace("32.25", time).as_bytes(), ME).is_none());
        }
        let mut bytes = frame().to_string().into_bytes();
        bytes.resize(LIMIT as usize + 1, b' ');
        assert!(decode(bytes.as_slice(), ME).is_none());
    }
}
