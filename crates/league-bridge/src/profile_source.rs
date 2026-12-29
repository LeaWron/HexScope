//! Static validation shared by badge and identity lookups.
use super::{player_search, roster};
use serde_json::Value;
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Error {
    Private,
    Hidden,
    Ambiguous,
    Content,
    MissingPrivacy,
}
use Error::*;
type Check<T = ()> = Result<T, Error>;

pub(super) fn identity(id: &str) -> bool {
    id.len() <= 128 && roster::public_identity(id, id) && visible(id)
}
pub(super) fn visible(s: &str) -> bool {
    let base = s
        .trim()
        .trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, ' ' | '-' | '_'));
    roster::known_name(s)
        && !s.chars().any(char::is_control)
        && !matches!(
            base.to_lowercase().as_str(),
            "召唤师"
                | "private"
                | "anonymized"
                | "匿名"
                | "隐藏"
                | "unknown"
                | "anonymous"
                | "obfuscated"
                | "redacted"
                | "hidden"
                | "summoner"
        )
        && !s
            .chars()
            .all(|c| c.is_whitespace() || "0-_*?？•".contains(c))
}

// Reject duplicate top-level fields before serde_json can overwrite a denial.
pub(super) struct Row(pub(super) Value);
impl<'de> serde::Deserialize<'de> for Row {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Row;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("profile")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Row, A::Error> {
                let mut fields = serde_json::Map::new();
                while let Some((k, v)) = map.next_entry::<String, Value>()? {
                    if fields.insert(k, v).is_some() {
                        return Err(serde::de::Error::custom("duplicate field"));
                    }
                }
                Ok(Row(Value::Object(fields)))
            }
        }
        d.deserialize_map(Visitor)
    }
}

pub(super) fn local_region(v: &Value, region: &str) -> bool {
    player_search::same_region(v, region)
        && !["region", "rsoPlatformId"].iter().any(|k| {
            v.get(*k).filter(|x| !x.is_null()).is_some_and(|x| {
                !x.as_str().is_some_and(|r| {
                    r.is_empty()
                        || player_search::same_platform(r, region)
                        || (["CN", "TENCENT"].iter().any(|v| r.eq_ignore_ascii_case(v))
                            && player_search::cn_region(region).is_some())
                })
            })
        })
}

// Only supplement an independently identified participant. Never infer a
// current Riot ID from legacy names or accept conflicting aliases.
fn current_riot_id(v: &Value) -> bool {
    let (Some(name), Some(tag)) = (v["gameName"].as_str(), v["tagLine"].as_str()) else {
        return false;
    };
    visible(name)
        && name == name.trim()
        && name.len() <= 128
        && name.chars().any(char::is_alphanumeric)
        // Match game_names::label's mask and invisible-character checks.
        && !name.chars().any(|c| matches!(c, '#' | '*' | '?' | '？' | '•' | '＊'
            | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        && visible(tag)
        && tag.len() <= 16
        && tag.chars().all(char::is_alphanumeric)
        && ["riotIdGameName", "game_name"]
            .iter()
            .all(|k| v.get(*k).is_none_or(|x| x == name))
        && [
            "riotIdTagLine",
            "riotIdTagline",
            "gameTag",
            "game_tag",
            "tagline",
        ]
        .iter()
        .all(|k| v.get(*k).is_none_or(|x| x == tag))
        && v.get("riotId")
            .is_none_or(|x| x == &format!("{name}#{tag}"))
        && ["displayName", "internalName"].iter().all(|k| {
            v.get(*k).is_none_or(|x| x.is_null() || x == name || x.as_str().is_some_and(|s| s.trim().is_empty()))
        })
        && ["name", "summonerName"]
            .iter()
            .all(|k| v.get(*k).is_none_or(|x| x == "" || x == name))
}

pub(super) fn private(v: &Value) -> bool {
    v["privacy"] == "PRIVATE" || v["profilePrivacy"] == "PRIVATE" || v["isPrivate"] == true
}
pub(super) fn disclosure(v: &Value, id: &str) -> Check {
    if !identity(id) {
        return Err(Ambiguous);
    }
    if v["puuid"] != id || !roster::consistent_ids(v, id) {
        return Err(Ambiguous);
    }
    // Missing optional profile fields cannot establish PUBLIC or revoke
    // an independently identified participant. Scan all fields for masks first.
    let mut uncertain = !roster::name_visible(v);
    if matches!(
        v["visibility"].as_str(),
        Some("HIDDEN" | "MASKED" | "ANONYMOUS" | "OBFUSCATED")
    ) || !roster::visibility_matches(v, |key, x| {
        // Strict name_visible above still makes this uncertain, never PUBLIC.
        (key == "unnamed" && x == true && current_riot_id(v))
            || x.is_null()
            || x.as_str()
                .is_some_and(|s| s.trim().is_empty() || s == "UNKNOWN")
    }) {
        return Err(Hidden);
    }
    for key in [
        "name",
        "displayName",
        "gameName",
        "internalName",
        "summonerName",
        "riotIdGameName",
    ] {
        match v.get(key) {
            None => (),
            Some(Value::String(s)) if s.is_empty() => (),
            Some(Value::String(s)) if s.trim().is_empty() => uncertain = true,
            Some(Value::String(s)) if !visible(s) => return Err(Hidden),
            Some(Value::String(_)) => (),
            Some(_) => uncertain = true,
        }
    }
    if private(v) {
        return Err(Private);
    }
    if uncertain
        || !v["profilePrivacy"].is_null() && v["profilePrivacy"] != "PUBLIC"
        || !v["isPrivate"].is_null() && v["isPrivate"] != false
    {
        return Err(Content);
    }
    if v["privacy"].is_null() {
        return Err(MissingPrivacy);
    }
    if v["privacy"] != "PUBLIC" {
        return Err(Content);
    }
    Ok(())
}
