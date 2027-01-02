mod platform;
pub use platform::*;
pub mod queues;
pub use queues::*;
mod outcome;
pub use outcome::*;
use serde::{Deserialize, Serialize};
#[derive(Clone, Default, PartialEq, Serialize, Deserialize, Debug)]
pub struct MatchRecord {
    pub game_id: i64,
    pub platform_id: String,
    pub queue_id: i64,
    pub game_version: String,
    pub game_creation: i64,
    pub game_duration: i64,
    pub winning_team_id: i64,
    pub source: String,
    pub archived_at: i64,
    pub participants: Vec<ParticipantRecord>,
}
impl MatchRecord {
    pub fn excluded_from_analysis(&self) -> bool {
        self.participants.iter().any(|p| p.excluded_from_analysis)
    }
}
#[derive(Clone, Default, PartialEq, Serialize, Deserialize, Debug)]
pub struct ParticipantRecord {
    #[serde(default)]
    pub excluded_from_analysis: bool,
    #[serde(default)]
    pub solo_kills: i64,
    #[serde(default)]
    pub double_kills: i64,
    #[serde(default)]
    pub triple_kills: i64,
    #[serde(default)]
    pub quadra_kills: i64,
    #[serde(default)]
    pub penta_kills: i64,
    #[serde(default)]
    pub largest_critical_strike: i64,
    #[serde(default)]
    pub snowballs_hit: i64,
    #[serde(default)]
    pub turret_kills: i64,
    #[serde(default)]
    pub kills_near_enemy_turret: i64,
    #[serde(default)]
    pub kills_under_own_turret: i64,
    #[serde(default)]
    pub spell1_casts: i64,
    #[serde(default)]
    pub spell2_casts: i64,
    #[serde(default)]
    pub spell3_casts: i64,
    #[serde(default)]
    pub spell4_casts: i64,
    #[serde(default)]
    pub effective_heal_and_shielding: f64,
    pub platform_id: String,
    pub game_id: i64,
    pub puuid: String,
    pub riot_name: String,
    pub riot_tag: String,
    pub team_id: i64,
    pub win: bool,
    #[serde(default)]
    pub placement: Option<u8>,
    pub champion_id: i64,
    pub champion_level: i64,
    pub kills: i64,
    pub deaths: i64,
    pub assists: i64,
    pub largest_multi_kill: i64,
    pub largest_killing_spree: i64,
    pub gold_earned: i64,
    pub total_time_spent_dead: i64,
    pub time_ccing_others: i64,
    pub damage_dealt_to_turrets: i64,
    pub total_damage_dealt_to_champions: i64,
    pub physical_damage_dealt_to_champions: i64,
    pub magic_damage_dealt_to_champions: i64,
    pub true_damage_dealt_to_champions: i64,
    pub total_damage_taken: i64,
    pub physical_damage_taken: i64,
    pub magic_damage_taken: i64,
    pub true_damage_taken: i64,
    pub damage_self_mitigated: i64,
    pub total_heal: i64,
    pub total_heals_on_teammates: i64,
    pub total_damage_shielded_on_teammates: i64,
    pub total_units_healed: i64,
    pub items: Vec<i64>,
    pub augments: Vec<i64>,
    pub spells: Vec<i64>,
    pub premade_group_id: Option<String>,
}
#[derive(Clone, Default, PartialEq, Serialize, Deserialize, Debug)]
pub struct PlayerProfile {
    pub puuid: String,
    pub riot_name: String,
    pub riot_tag: String,
    pub profile_icon_id: i64,
    pub note: String,
    pub tag: String,
    pub encounter_count: i64,
    pub last_seen_at: i64,
}
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionCache {
    pub platform_id: String,
    pub sgp_token: String,
    pub puuid: String,
    pub expires_at: i64,
    pub updated_at: i64,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KitStats {
    #[serde(default)]
    pub skills_ready: bool,
    pub date: String,
    pub data_path: String,
    pub resource_path: String,
    pub bands: std::collections::BTreeMap<String, std::collections::BTreeMap<i64, KitChampion>>,
}
impl KitStats {
    /// Preserve cache paths but force a parse of pre-skill snapshots.
    pub fn refresh_date(&self) -> &str {
        if !self.skills_ready {
            return "";
        }
        self.sync_date()
    }

    pub fn sync_date(&self) -> &str {
        if ["high", "all"].iter().any(|&band| {
            self.bands.get(band).is_some_and(|rows| {
                !rows.is_empty() && rows.values().all(|h| h.special_items.is_some())
            })
        }) {
            &self.date
        } else {
            ""
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KitSkillOrder {
    pub rank: usize,
    pub order: String,
    pub games: u64,
    pub win_rate: f64,
    pub pick_rate: f64,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KitChampion {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<KitSkillOrder>,
    pub augments: Vec<KitAugment>,
    pub stages: std::collections::BTreeMap<u8, Vec<KitAugment>>,
    pub combos: Vec<Recommendation>,
    // None distinguishes pre-upgrade snapshots from a published empty table.
    // Retain the original wire key for snapshots with compact high singles.
    #[serde(
        default,
        rename = "high_items",
        skip_serializing_if = "Option::is_none"
    )]
    pub special_items: Option<Vec<KitItem>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub special_builds: Vec<KitBuild>,
    /// General all-band equipment remains on MetaSnapshot.
    #[serde(deserialize_with = "read_equipment")]
    pub equipment: Vec<Recommendation>,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KitBuild {
    pub augment: i64,
    pub ids: Box<[i64]>,
    pub games: u64,
    pub win_rate: f64,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KitItem {
    pub augment: i64,
    pub item: i64,
    pub games: u64,
    pub win_rate: f64,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KitAugment {
    pub id: i64,
    pub rank: usize,
    pub tier: String,
    pub games: u64,
    pub win_rate: f64,
    pub pick_rate: f64,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MetaSnapshot {
    #[serde(default)]
    pub kit: KitStats,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dictionary_revision: Option<u32>,
    #[serde(default)]
    pub bands: std::collections::BTreeMap<String, Vec<ChampionMeta>>,
    #[serde(default, deserialize_with = "read_equipment_map")]
    pub equipment: std::collections::BTreeMap<i64, Vec<Recommendation>>,
    pub patch_version: String,
    pub source: String,
    pub updated_at: i64,
    pub champions: Vec<ChampionMeta>,
    pub assets: Vec<Asset>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChampionMeta {
    #[serde(default)]
    pub rank: usize,
    #[serde(default)]
    pub spells: Vec<Recommendation>,
    #[serde(default)]
    pub games: u64,
    #[serde(default)]
    pub pick_rate: f64,
    pub id: i64,
    pub win_rate: f64,
    pub tier: String,
    pub balance: String,
    pub augments: Vec<AugmentMeta>,
    pub combos: Vec<AugmentComboMeta>,
    pub build: Vec<i64>,
}
impl ChampionMeta {
    /// Individual observations in source ranking order, never joint probabilities.
    pub fn recommended_augments(&self) -> impl Iterator<Item = &AugmentMeta> {
        self.augments
            .iter()
            .filter(|a| !a.low_sample && a.games > 0)
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AugmentMeta {
    #[serde(default)]
    pub games: u64,
    #[serde(default)]
    pub low_sample: bool,
    pub id: i64,
    pub win_rate: f64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AugmentComboMeta {
    pub ids: Vec<i64>,
    #[serde(default)]
    pub win_rate: Option<f64>,
}
pub enum AppMode {
    Offline,
    Client,
    InGame,
}
pub enum GameState {
    Idle,
    ChampionSelect,
    Playing,
    Finished,
}
pub enum BridgeEvent {
    Replay(String),
    Account(String),
    Offline,
    Cached(String, i64),
    Connected(String, String),
    Bench(Vec<i64>),
    Mode(AppMode),
    State(GameState),
    Archived(MatchRecord),
    Live((MatchRecord, u64)),
}
#[derive(Default)]
pub struct OverlayState {
    pub visible: bool,
    pub choices: Vec<i64>,
    pub selected: Vec<i64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub price: Option<i64>,
    #[serde(default)]
    pub rarity: Option<String>,
    pub id: i64,
    pub name: String,
    pub description: String,
    pub icon: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Recommendation {
    pub group: String,
    pub ids: Vec<i64>,
    pub games: u64,
    pub win_rate: f64,
    pub pick_rate: Option<f64>,
    pub augment: Option<i64>,
    /// Difference in percentage points against the equipment control group.
    pub lift: Option<f64>,
    /// Difference against this hero's all-player baseline, in percentage points.
    #[serde(default)]
    pub baseline_lift: Option<f64>,
    #[serde(default)]
    pub core_band: Option<String>,
    /// Upstream display order flag. Does not prove purchase-order statistics.
    #[serde(default)]
    pub ordered: Option<bool>,
    pub low_sample: bool,
}
impl Recommendation {
    /// Filtered items, archetypes, profiles and routes have different denominators.
    /// A flattened equipment row only carries its own sample and win rate.
    pub fn normalize_equipment(&mut self) {
        self.pick_rate = None;
        self.low_sample |= self.games < 20;
    }
}

// Upgrade both locations in previously saved snapshots even on a manifest hit.
fn read_equipment<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Recommendation>, D::Error> {
    let mut rows = Vec::<Recommendation>::deserialize(d)?;
    rows.iter_mut()
        .for_each(Recommendation::normalize_equipment);
    Ok(rows)
}

fn read_equipment_map<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<std::collections::BTreeMap<i64, Vec<Recommendation>>, D::Error> {
    let mut rows = std::collections::BTreeMap::<i64, Vec<Recommendation>>::deserialize(d)?;
    rows.values_mut()
        .flatten()
        .for_each(Recommendation::normalize_equipment);
    Ok(rows)
}

pub type Details = std::collections::BTreeMap<String, std::collections::BTreeMap<String, f64>>;
pub type RoleDetails =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>;
pub fn interrupted_result(value: &serde_json::Value) -> Option<ParticipantResult> {
    let mut remake = false;
    for key in [
        MATCH_RESULT,
        "result",
        "endOfGameResult",
        "end_of_game_result",
    ] {
        let field = &value[key];
        if field.as_str().is_some_and(is_abort)
            || field.as_f64() == Some(ParticipantResult::Abort.code() as f64)
        {
            return Some(ParticipantResult::Abort);
        }
        remake |= field.as_str().is_some_and(is_remake)
            || field.as_f64() == Some(ParticipantResult::Remake.code() as f64);
    }
    (remake
        || ["gameEndedInEarlySurrender", "game_ended_in_early_surrender"]
            .iter()
            .any(|&key| value[key] == true || value[key].as_f64() == Some(1.0)))
    .then_some(ParticipantResult::Remake)
}

pub fn excluded_from_analysis(game: &serde_json::Value, player: &serde_json::Value) -> bool {
    game["gameType"].as_str() != Some("MATCHED_GAME")
        || [game, player, &player["stats"]]
            .into_iter()
            .any(|v| interrupted_result(v).is_some())
}

pub fn details(raw: &[u8]) -> serde_json::Result<Details> {
    match_details(raw).map(|v| v.0)
}
pub fn match_details(raw: &[u8]) -> serde_json::Result<(Details, RoleDetails)> {
    extract_match(raw, false)
}

pub fn history_metrics(raw: &[u8]) -> serde_json::Result<Details> {
    extract_match(raw, true).map(|v| v.0)
}

fn extract_match(raw: &[u8], history: bool) -> serde_json::Result<(Details, RoleDetails)> {
    let root: serde_json::Value = serde_json::from_slice(raw)?;
    Ok(extract_value(&root, history, |_| true))
}

/// Reuse the parsed archive and avoid allocating unused challenge fields.
/// Keep the inputs of derived metrics even when the caller drops them later.
pub fn history_metrics_from_value(root: &serde_json::Value, keep: fn(&str) -> bool) -> Details {
    extract_value(root, true, keep).0
}

fn extract_value(
    root: &serde_json::Value,
    history: bool,
    keep: fn(&str) -> bool,
) -> (Details, RoleDetails) {
    let game = root
        .get("json")
        .or_else(|| root.get("info"))
        .unwrap_or(root);
    let mut out = Details::new();
    let mut roles = RoleDetails::new();
    for p in game["participants"].as_array().into_iter().flatten() {
        let Some(id) = p["puuid"].as_str() else {
            continue;
        };
        let row = out.entry(id.into()).or_default();
        for key in ["positionAssignedByMatchmaking", "selectedRolePreferences"] {
            let value = match &p[key] {
                serde_json::Value::String(v) => v.clone(),
                serde_json::Value::Array(v) if key == "selectedRolePreferences" => v
                    .iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join("/"),
                _ => continue,
            };
            if !value.trim().is_empty() {
                roles
                    .entry(id.into())
                    .or_default()
                    .insert(key.into(), value);
            }
        }
        if history && excluded_from_analysis(game, p) {
            row.insert("excludedFromAnalysis".into(), 1.);
        }
        // SGP challenge fields override the corresponding base statistics.
        for src in [p, &p["PlayerBehavior"], &p["challenges"]] {
            for (k, v) in src.as_object().into_iter().flatten() {
                if !keep(k)
                    && !matches!(
                        k.as_str(),
                        "goldEarned"
                            | "totalDamageDealtToChampions"
                            | "gameLength"
                            | "damagePerMinute"
                            | "goldPerMinute"
                            | "damageGoldEfficiency"
                    )
                {
                    continue;
                }
                if let Some(n) = v.as_f64().or_else(|| v.as_bool().map(|b| b as u8 as f64)) {
                    row.insert(k.clone(), n);
                }
            }
        }
        if keep(MATCH_RESULT) {
            let stats = p.get("stats").unwrap_or(p);
            let interrupted = [root, game, p, stats].into_iter()
                .filter_map(interrupted_result).max_by_key(|r| r.code());
            if let Some(result) = interrupted {
                row.insert(MATCH_RESULT.into(), result.code() as f64);
            }
            let result = compute_result(
                game["endOfGameResult"]
                    .as_str()
                    .or_else(|| root["endOfGameResult"].as_str()),
                stats["gameEndedInEarlySurrender"].as_bool(),
                stats["teamEarlySurrendered"].as_bool(),
                stats["win"].as_bool(),
            );
            if result != ParticipantResult::Unknown && !row.contains_key(MATCH_RESULT) {
                row.insert(MATCH_RESULT.into(), result.code() as f64);
            }
        }
        if let Some(seconds) = game["gameDuration"].as_f64().filter(|n| *n > 0.) {
            row.entry("gameLength".into()).or_insert(seconds);
        }
        for (key, numerator, denominator, scale) in [
            (
                "damagePerMinute",
                "totalDamageDealtToChampions",
                "gameLength",
                60.,
            ),
            ("goldPerMinute", "goldEarned", "gameLength", 60.),
            (
                "damageGoldEfficiency",
                "totalDamageDealtToChampions",
                "goldEarned",
                1.,
            ),
        ] {
            if row.get(key).is_some_and(|v| *v >= 0.) {
                continue;
            }
            row.remove(key);
            let divisor = if denominator == "gameLength" {
                game["gameDuration"].as_f64()
            } else {
                row.get(denominator).copied()
            };
            if let (Some(&n), Some(d)) = (row.get(numerator), divisor) {
                if d > 0. && n >= 0. {
                    row.insert(key.into(), n / d * scale);
                }
            }
        }
    }
    if history {
        let count = game["participants"].as_array().map_or(0, Vec::len);
        for row in out.values_mut() {
            row.insert("historyCount".into(), count as f64);
            row.insert("mapId".into(), game["mapId"].as_f64().unwrap_or_default());
            if game["gameMode"] != "CHERRY" {
                row.remove("playerSubteamId");
            }
        }
    }
    (out, roles)
}
#[test]
fn extract_details() {
    let mut p = serde_json::json!({"puuid":"p","challenges":{"soloKills":3}});
    for i in 0..150 {
        p[format!("key{i}")] = i.into()
    }
    let d = details(
        serde_json::json!({"json":{"participants":[p]}})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    assert_eq!(d["p"].len(), 151);
    assert_eq!(d["p"]["soloKills"], 3.);
}

pub fn riot_id_parts<'a>(name: &'a str, tag: &'a str) -> (&'a str, &'a str) {
    let (name, embedded) = name.trim().split_once('#').unwrap_or((name, ""));
    let name = name.trim();
    if name.is_empty() {
        return ("", "");
    }
    let tag = tag.trim().trim_start_matches('#').trim_start();
    if embedded.contains('#') || tag.contains('#') {
        return (name, "");
    }
    (name, if tag.is_empty() { embedded.trim() } else { tag })
}

pub fn riot_id(name: &str, tag: &str) -> String {
    let (name, tag) = riot_id_parts(name, tag);
    if tag.is_empty() {
        name.to_owned()
    } else {
        format!("{name}#{tag}")
    }
}

#[test]
fn public_name_formats() {
    assert_eq!(riot_id(" A B ", " ##00123 "), "A B#00123");
    assert_eq!(riot_id("A#00123", "#00123"), "A#00123");
    assert_eq!(riot_id("A#old", "TW2"), "A#TW2");
    assert_eq!(riot_id("A#TW2", "#"), "A#TW2");
    assert_eq!(riot_id("A", "00#001"), "A");
    assert_eq!(riot_id("A#00#001", ""), "A");
    assert_eq!(riot_id("A##001", "TW"), "A");
    assert_eq!(riot_id(" A # EUW ", ""), "A#EUW");
    assert_eq!(riot_id(" A ", ""), "A");
    assert_eq!(riot_id(" ", "00123"), "");
}
pub mod timeline;

mod augment_track;
pub use augment_track::*;
