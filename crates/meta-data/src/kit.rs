use super::{Augment, Map, Result, snapshot};
use crate::kit_cache::KitCache;
use core_model::*;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[path = "kit_pipeline.rs"]
mod pipeline;

pub fn sync_aramkit_meta(root: &Path) -> Result<MetaSnapshot> {
    from_cache(KitCache::open(root)?, None, |_| Ok(()), |_| {})
}

/// Check the current manifest before touching any ranking or detail objects.
pub fn refresh_aramkit_meta(
    root: &Path,
    network: &crate::DataNetwork,
    active: (&str, &str, &str, &str),
    commit: impl FnOnce(&MetaSnapshot) -> Result<()>,
) -> Result<Option<MetaSnapshot>> {
    refresh_aramkit_with_progress(root, network, active, true, commit, |_| {})
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KitProgress {
    Resources,
    Rankings,
    Files { done: usize, total: usize },
    Saving,
    Cleaning,
    CleanupFailed,
}

pub fn refresh_aramkit_with_progress(
    root: &Path,
    network: &crate::DataNetwork,
    active: (&str, &str, &str, &str),
    skills_ready: bool,
    commit: impl FnOnce(&MetaSnapshot) -> Result<()>,
    progress: impl FnMut(KitProgress),
) -> Result<Option<MetaSnapshot>> {
    let cache = match KitCache::open_with_network(root, network) {
        Ok(cache) => cache,
        Err(error) if !skills_ready => KitCache::offline(root, active).map_err(|_| error)?,
        Err(error) => return Err(error.into()),
    };
    if !skills_ready {
        return from_cache(cache, Some((active.2, active.3)), commit, progress).map(Some);
    }
    refresh_with_progress(cache, active, commit, progress)
}

#[cfg(test)]
#[path = "kit_cache/replay.rs"]
mod replay;

fn refresh_with_progress(
    cache: KitCache,
    active: (&str, &str, &str, &str),
    commit: impl FnOnce(&MetaSnapshot) -> Result<()>,
    progress: impl FnMut(KitProgress),
) -> Result<Option<MetaSnapshot>> {
    if active
        == (
            cache.patch(),
            cache.date(),
            cache.data_path(),
            cache.resource_path(),
        )
    {
        return Ok(None);
    }
    from_cache(cache, Some((active.2, active.3)), commit, progress).map(Some)
}

fn from_cache(
    cache: KitCache,
    active: Option<(&str, &str)>,
    commit: impl FnOnce(&MetaSnapshot) -> Result<()>,
    mut progress: impl FnMut(KitProgress),
) -> Result<MetaSnapshot> {
    let kit = KitStats {
        date: cache.date().into(),
        data_path: cache.data_path().into(),
        resource_path: cache.resource_path().into(),
        ..Default::default()
    };
    let mut refresh = cache.begin(active)?;
    let result = pipeline::run(&cache, |fetch| {
        load_planned(
            cache.patch(),
            kit,
            |path, plan| {
                if plan.is_empty() {
                    return refresh.get(path);
                }
                refresh.clear_last();
                let bytes = fetch(plan, &mut |p| refresh.prepare(p))?;
                refresh.accept(path);
                Ok(bytes)
            },
            &mut progress,
        )
    });
    complete(result, commit, |ok| refresh.finish(ok), progress)
}

fn complete(
    result: Result<MetaSnapshot>,
    commit: impl FnOnce(&MetaSnapshot) -> Result<()>,
    finish: impl FnOnce(bool) -> std::result::Result<(), String>,
    mut progress: impl FnMut(KitProgress),
) -> Result<MetaSnapshot> {
    let meta = match result {
        Ok(meta) => meta,
        Err(error) => {
            let _ = finish(false);
            return Err(error);
        }
    };
    progress(KitProgress::Saving);
    commit(&meta)?;
    progress(KitProgress::Cleaning);
    // The committed snapshot is authoritative even if pruning fails.
    if finish(true).is_err() {
        progress(KitProgress::CleanupFailed);
    }
    Ok(meta)
}

fn missing_single(path: &str, error: &str) -> bool {
    path.ends_with("-single-augments.json") && error == "HTTP 404"
}

fn read_next<T: DeserializeOwned>(
    remaining: &mut &[String],
    fetch: &mut impl FnMut(&str, &[String]) -> ResultBytes,
) -> Result<T> {
    let (path, rest) = remaining.split_first().ok_or("ARAMKit 下载列表不完整")?;
    let value = read(&mut |p| fetch(p, remaining), path.clone());
    *remaining = rest;
    value
}

fn read_single(
    remaining: &mut &[String],
    fetch: &mut impl FnMut(&str, &[String]) -> ResultBytes,
) -> Result<Single> {
    let path = remaining.first().ok_or("ARAMKit 下载列表不完整")?;
    match read_next(remaining, fetch) {
        Err(e) if missing_single(path, &e.to_string()) => Ok(Single::default()),
        result => result,
    }
}

fn read<T: DeserializeOwned>(get: &mut impl FnMut(&str) -> ResultBytes, path: String) -> Result<T> {
    let bytes = get(&path)?;
    serde_json::from_slice(&bytes).map_err(|e| {
        let file = path.rsplit('/').next().unwrap();
        let reason = if e.is_data() {
            "字段无效"
        } else {
            "格式错误"
        };
        format!(
            "ARAMKit {file} {reason}（第 {} 行，第 {} 列）",
            e.line(),
            e.column()
        )
        .into()
    })
}
type ResultBytes = std::result::Result<Vec<u8>, String>;

#[cfg(test)]
fn load(
    patch: &str,
    kit: KitStats,
    mut get: impl FnMut(&str) -> ResultBytes,
    mut progress: impl FnMut(KitProgress),
) -> Result<MetaSnapshot> {
    load_planned(patch, kit, |path, _| get(path), &mut progress)
}

fn load_planned(
    patch: &str,
    kit: KitStats,
    mut fetch: impl FnMut(&str, &[String]) -> ResultBytes,
    mut progress: impl FnMut(KitProgress),
) -> Result<MetaSnapshot> {
    let mut out = snapshot("aramkit", patch.into())?;
    progress(KitProgress::Resources);
    let resources: Map<Augment> = read(
        &mut |p| fetch(p, &[]),
        format!("{}/zh-CN/resources/augments.json", kit.resource_path),
    )?;
    for (&id, a) in &resources {
        if id <= 0 || a.name.trim().is_empty() || a.rarity.trim().is_empty() {
            return Err(format!("ARAMKit 海克斯 {id} 名称或品质无效").into());
        }
        out.assets.push(Asset {
            id,
            name: a.name.clone(),
            rarity: Some(a.rarity.clone()),
            icon: format!("augment/{id}.png"),
            description: String::new(),
            summary: String::new(),
            price: None,
        });
    }
    out.kit = kit;
    progress(KitProgress::Rankings);
    let mut done = 1; // resource dictionary
    let mut errors = Vec::new();
    for band in ["all", "high"] {
        let result = (|| -> Result<()> {
            let base = format!("{}/stats/{band}", out.kit.data_path);
            let mut rankings: Rankings = read(
                &mut |p| fetch(p, &[]),
                format!("{base}/champion-rankings.json"),
            )?;
            let mut seen = BTreeSet::new();
            if rankings.rows.is_empty() || rankings.rows.iter().any(|h| !seen.insert(h.id)) {
                return Err(format!("ARAMKit {band} 英雄榜为空或 ID 重复").into());
            }
            // The second ranking supplies the final total for unequal bands.
            let total = if band == "all" {
                3 + 4 * rankings.rows.len()
            } else {
                done + 1 + 2 * rankings.rows.len()
            };
            let mut processed = || {
                done += 1;
                progress(KitProgress::Files { done, total });
            };
            processed();
            rankings.rows.sort_by_key(|h| h.rank);
            let mut equipment = Map::new();
            let mut heroes = Vec::new();
            let mut extras = Map::new();
            let mut paths = Vec::new();
            for row in &rankings.rows {
                let stem = format!("{base}/champion-details/{}", row.id);
                paths.push(format!("{stem}.json"));
                paths.push(format!("{stem}-single-augments.json"));
            }
            let mut remaining = paths.as_slice();
            for row in rankings.rows {
                let id = row.id;
                let detail: Detail = read_next(&mut remaining, &mut fetch)?;
                processed();
                let single = read_single(&mut remaining, &mut fetch)?;
                processed();
                let (hero, mut extra) = assemble(row, detail, single, &resources, band)
                    .map_err(|e| format!("ARAMKit {band} 英雄 {id}：{e}"))?;
                if band == "all" {
                    equipment
                        .insert(id, std::mem::take(&mut extra.equipment));
                }
                heroes.push(hero);
                extras.insert(id, extra);
            }
            if band == "all" {
                out.equipment = equipment;
                out.champions = heroes;
            } else {
                out.bands.insert(band.into(), heroes);
            }
            out.kit.bands.insert(band.into(), extras);
            Ok(())
        })();
        if let Err(e) = result {
            errors.push(e.to_string());
        }
    }
    if out.kit.bands.is_empty() {
        errors.dedup();
        return Err(errors.join("；").into());
    }
    out.kit.skills_ready = true;
    Ok(out)
}

fn percent<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<f64, D::Error> {
    let x = f64::deserialize(d)?;
    if !(0.0..=1.0).contains(&x) {
        return Err(serde::de::Error::custom("比率越界"));
    }
    Ok(x * 100.)
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Stats {
    sample_count: std::num::NonZeroU64,
    #[serde(deserialize_with = "percent")]
    win_rate: f64,
    #[serde(deserialize_with = "percent")]
    pick_rate: f64,
}
impl Stats {
    fn rec(self, group: &str, ids: Vec<i64>, augment: Option<i64>) -> Result<Recommendation> {
        if ids.is_empty() || ids.iter().any(|&id| id <= 0) {
            return Err("推荐 ID 无效".into());
        }
        Ok(Recommendation {
            group: group.into(),
            ids,
            augment,
            games: self.sample_count.get(),
            win_rate: self.win_rate,
            pick_rate: Some(self.pick_rate),
            ..Default::default()
        })
    }
}
#[derive(Deserialize)]
struct Rankings {
    rows: Vec<Row>,
}
#[derive(Deserialize)]
struct Row {
    id: i64,
    rank: usize,
    tier: String,
    #[serde(flatten)]
    stats: Stats,
}
#[derive(Deserialize)]
struct Champion {
    id: i64,
    rank: usize,
    tier: String,
    stats: Stats,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Detail {
    #[serde(default)]
    skills: Vec<SkillOrder>,
    champion: Champion,
    summoners: Vec<Spells>,
    augments: Augments,
    augment_combinations: Vec<Pair>,
    items: Filtered<Items>,
    builds: Filtered<Builds>,
}
#[derive(Deserialize)]
struct SkillOrder {
    rank: usize,
    order: String,
    #[serde(flatten)]
    stats: Stats,
}
fn skill_orders(rows: Vec<SkillOrder>) -> Vec<KitSkillOrder> {
    let mut out: Vec<_> = rows
        .into_iter()
        .filter_map(|r| {
            let mut keys = Vec::new();
            for key in r.order.split('>').map(str::trim) {
                if !matches!(key, "Q" | "W" | "E" | "R") || keys.contains(&key) {
                    return None;
                }
                keys.push(key);
            }
            Some(KitSkillOrder {
                rank: r.rank,
                order: keys.join(">"),
                games: r.stats.sample_count.get(),
                pick_rate: r.stats.pick_rate,
                win_rate: r.stats.win_rate,
            })
        })
        .collect();
    out.sort_by_key(|x| x.rank);
    out
}
#[test]
fn skill_snapshot() {
    let mut rows = vec![];
    for (rank, order) in [(2, "E>W"), (1, " W > E > Q "), (5, "Q>Q"), (3, "Q>>X"), (4, "")] {
        rows.push(serde_json::from_value(serde_json::json!({"rank":rank,"order":order,"sampleCount":348477,"pickRate":0.0562,"winRate":0.5509})).unwrap());
    }
    let s = skill_orders(rows);
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].order, "W>E>Q");
    assert_eq!(s[0].games, 348477);
    assert!((s[0].pick_rate - 5.62).abs() < 1e-9);
    assert!((s[0].win_rate - 55.09).abs() < 1e-9);
    let v = serde_json::to_value(KitChampion::default()).unwrap();
    assert!(v.get("skills").is_none());
    assert!(
        serde_json::from_value::<KitChampion>(v)
            .unwrap()
            .skills
            .is_empty()
    );
}
#[derive(Deserialize)]
struct Augments {
    all: Vec<Row>,
    stages: BTreeMap<u8, Vec<Row>>,
}
#[derive(Deserialize)]
struct Id {
    id: i64,
}
#[derive(Deserialize)]
struct Spells {
    spells: [Id; 2],
    #[serde(flatten)]
    stats: Stats,
}
#[derive(Deserialize)]
struct Pair {
    #[serde(rename = "augmentIds")]
    ids: [i64; 2],
    #[serde(flatten)]
    stats: Stats,
}
#[derive(Deserialize)]
struct Filtered<T> {
    filtered: T,
}
#[derive(Deserialize)]
struct Items {
    all: Vec<Item>,
}
#[derive(Deserialize)]
struct Item {
    id: i64,
    #[serde(default)]
    name: serde_json::Value,
    #[serde(default)]
    tags: serde_json::Value,
    #[serde(flatten)]
    stats: Stats,
}
#[derive(Deserialize)]
struct Builds {
    archetypes: Vec<Archetype<Vec<Route>>>,
}
#[derive(Deserialize)]
struct Archetype<R> {
    profiles: Vec<Profile<R>>,
}
#[derive(Deserialize)]
struct Profile<R> {
    #[serde(rename = "itemSet")]
    items: Vec<Id>,
    routes: R,
    #[serde(flatten)]
    stats: Stats,
}
#[derive(Deserialize)]
struct Route {
    #[serde(rename = "purchaseOrder")]
    order: Vec<Id>,
    starters: Vec<Starter>,
    #[serde(flatten)]
    stats: Stats,
}
#[derive(Deserialize)]
struct Starter {
    items: Vec<Id>,
    #[serde(flatten)]
    stats: Stats,
}
#[derive(Default, Deserialize)]
struct Single {
    items: Vec<SingleItems>,
    builds: Vec<SingleBuilds>,
}
#[derive(Deserialize)]
struct SingleItems {
    #[serde(rename = "augmentId")]
    id: i64,
    all: Vec<Item>,
}
#[derive(Deserialize)]
struct SingleBuilds {
    #[serde(rename = "augmentId")]
    id: i64,
    // Routes and starters are used only in the general equipment table.
    archetypes: Vec<Archetype<Option<serde::de::IgnoredAny>>>,
}

fn cards(mut rows: Vec<Row>, resources: &Map<Augment>) -> Result<Vec<KitAugment>> {
    if rows.is_empty() {
        return Err("海克斯统计为空".into());
    }
    rows.sort_by_key(|r| r.rank);
    let mut seen = BTreeSet::new();
    rows.into_iter()
        .map(|r| {
            if !resources.contains_key(&r.id)
                || !seen.insert(r.id)
                || r.rank == 0
                || r.tier.trim().is_empty()
            {
                return Err(format!("海克斯 {} 无效或重复", r.id).into());
            }
            Ok(KitAugment {
                id: r.id,
                rank: r.rank,
                tier: r.tier,
                games: r.stats.sample_count.get(),
                win_rate: r.stats.win_rate,
                pick_rate: r.stats.pick_rate,
            })
        })
        .collect()
}

fn assemble(
    row: Row,
    d: Detail,
    single: Single,
    resources: &Map<Augment>,
    band: &str,
) -> Result<(ChampionMeta, KitChampion)> {
    let c = d.champion;
    if row.id <= 0
        || row.id != c.id
        || row.rank == 0
        || row.rank != c.rank
        || row.tier.trim().is_empty()
        || row.tier != c.tier
        || row.stats != c.stats
    {
        return Err("英雄榜与详情不一致".into());
    }
    if d.summoners.is_empty()
        || d.augment_combinations.is_empty()
        || !(1..=4).all(|n| d.augments.stages.contains_key(&n))
        || d.augments.stages.contains_key(&0)
    {
        return Err("双召、组合或轮次缺失".into());
    }
    let mut extra = KitChampion {
        skills: skill_orders(d.skills),
        augments: cards(d.augments.all, resources)?,
        ..Default::default()
    };
    for (stage, rows) in d.augments.stages {
        extra.stages.insert(stage, cards(rows, resources)?);
    }
    for pair in d.augment_combinations {
        if pair.ids[0] == pair.ids[1] || pair.ids.iter().any(|id| !resources.contains_key(id)) {
            return Err("组合 ID 无效".into());
        }
        extra
            .combos
            .push(pair.stats.rec("海克斯组合", pair.ids.into(), None)?);
    }
    let mut spells = vec![];
    for s in d.summoners {
        let ids = s.spells.map(|x| x.id);
        if ids[0] == ids[1] {
            return Err("双召重复".into());
        }
        spells.push(s.stats.rec("双召", ids.into(), None)?);
    }
    let equipment = &mut extra.equipment;
    builds(
        equipment,
        d.builds.filtered.archetypes,
        None,
        band,
        |routes| routes,
    )?;
    let core = equipment
        .iter()
        .filter(|r| r.group == "核心三件套")
        .flat_map(|r| r.ids.iter().copied())
        .collect();
    items(equipment, d.items.filtered, None, &core)?;
    {
        let mut item_ids = BTreeSet::new();
        let mut build_ids = BTreeSet::new();
        if single
            .items
            .iter()
            .any(|x| !resources.contains_key(&x.id) || !item_ids.insert(x.id))
            || single
                .builds
                .iter()
                .any(|x| !resources.contains_key(&x.id) || !build_ids.insert(x.id))
        {
            return Err("专属装备或出装 ID 无效".into());
        }
        let mut rows = Vec::with_capacity(single.items.iter().map(|x| x.all.len()).sum());
        for x in single.items {
            for item in x.all {
                if item.id <= 0 {
                    return Err("推荐 ID 无效".into());
                }
                rows.push(KitItem {
                    augment: x.id,
                    item: item.id,
                    games: item.stats.sample_count.get(),
                    win_rate: item.stats.win_rate,
                });
            }
        }
        extra.special_items = Some(rows);
        for x in single.builds {
            for profile in x.archetypes.into_iter().flat_map(|a| a.profiles) {
                let ids = ids(profile.items);
                if ids.is_empty() || ids.iter().any(|&id| id <= 0) {
                    return Err("推荐 ID 无效".into());
                }
                extra.special_builds.push(KitBuild {
                    augment: x.id,
                    ids: ids.into_boxed_slice(),
                    games: profile.stats.sample_count.get(),
                    win_rate: profile.stats.win_rate,
                });
            }
        }
    }
    equipment
        .iter_mut()
        .for_each(Recommendation::normalize_equipment);
    let hero = ChampionMeta {
        id: c.id,
        rank: c.rank,
        tier: c.tier,
        games: c.stats.sample_count.get(),
        win_rate: c.stats.win_rate,
        pick_rate: c.stats.pick_rate,
        balance: String::new(),
        spells,
        build: equipment[0].ids.clone(),
        augments: extra
            .augments
            .iter()
            .map(|a| AugmentMeta {
                id: a.id,
                games: a.games,
                win_rate: a.win_rate,
                low_sample: false,
            })
            .collect(),
        combos: extra
            .combos
            .iter()
            .map(|r| AugmentComboMeta {
                ids: r.ids.clone(),
                win_rate: Some(r.win_rate),
            })
            .collect(),
    };
    Ok((hero, extra))
}

const SPECIAL: &str = "海克斯专属出装";
fn equipment_group(name: &str, tags: &serde_json::Value) -> Option<&'static str> {
    for tag in tags
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .chain(tags.as_str())
    {
        match tag.to_ascii_lowercase().as_str() {
            "boots" | "鞋子" => return Some("鞋子"),
            "starter" | "starting" | "lane" | "出门装" => return Some("出门装"),
            _ => {}
        }
    }
    let name = name.to_lowercase();
    if name.contains(['鞋', '靴']) || name.contains("boots") || name.ends_with(" treads") {
        Some("鞋子")
    } else if name.starts_with("守护者")
        || name.starts_with("guardian's ")
        || name.starts_with("多兰")
        || name.starts_with("doran's ")
    {
        Some("出门装")
    } else {
        None
    }
}

#[test]
fn equipment_metadata() {
    assert_eq!(
        equipment_group("新靴", &serde_json::Value::Null),
        Some("鞋子")
    );
    assert_eq!(
        equipment_group("新靴", &serde_json::json!(["Starter"])),
        Some("出门装")
    );
}

fn items(
    out: &mut Vec<Recommendation>,
    items: Items,
    aug: Option<i64>,
    core: &BTreeSet<i64>,
) -> Result<()> {
    if aug.is_none() && items.all.is_empty() {
        return Err("装备为空".into());
    }
    for item in items.all {
        let group = if aug.is_some() {
            SPECIAL
        } else if let Some(group) =
            equipment_group(item.name.as_str().unwrap_or_default(), &item.tags)
        {
            group
        } else {
            match item.id {
                2051 | 3112 | 3177 | 3184 => "出门装",
                3006 | 3008 | 3009 | 3020 | 3047 | 3111 | 3158 => "鞋子",
                id if core.contains(&id) => "核心装备",
                _ => "热门装备",
            }
        };
        out.push(item.stats.rec(group, vec![item.id], aug)?);
    }
    Ok(())
}
fn ids(items: Vec<Id>) -> Vec<i64> {
    items.into_iter().map(|x| x.id).collect()
}
fn builds<R>(
    out: &mut Vec<Recommendation>,
    archetypes: Vec<Archetype<R>>,
    aug: Option<i64>,
    band: &str,
    routes: impl Fn(R) -> Vec<Route>,
) -> Result<()> {
    let start = out.len();
    for profile in archetypes.into_iter().flat_map(|a| a.profiles) {
        let group = if aug.is_some() {
            SPECIAL
        } else {
            "核心三件套"
        };
        let mut rec = profile.stats.rec(group, ids(profile.items), aug)?;
        rec.core_band = Some(band.into());
        rec.ordered = Some(false);
        out.push(rec);
        for route in routes(profile.routes) {
            let mut rec = route.stats.rec("出装顺序", ids(route.order), None)?;
            rec.ordered = Some(true);
            out.push(rec);
            for s in route.starters {
                out.push(s.stats.rec("出门装", ids(s.items), None)?);
            }
        }
    }
    if aug.is_none() && start == out.len() {
        return Err("出装为空".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sparse_single_tables() -> Result<()> {
        let mut rows = vec![];
        items(&mut rows, Items { all: vec![] }, Some(1), &BTreeSet::new())?;
        builds(&mut rows, vec![], Some(1), "high", |routes| routes)?;
        assert!(rows.is_empty());
        assert!(builds(&mut rows, vec![], None, "high", |routes| routes).is_err());
        let mut kit = KitStats {
            date: "2026-12-25".into(),
            ..Default::default()
        };
        kit.bands
            .entry("high".into())
            .or_default()
            .insert(83, Default::default());
        let legacy = serde_json::to_vec(&kit)?;
        let mut restored: KitStats = serde_json::from_slice(&legacy)?;
        assert_eq!(restored.sync_date(), "");
        restored
            .bands
            .get_mut("high")
            .unwrap()
            .get_mut(&83)
            .unwrap()
            .special_items = Some(vec![]);
        let current: KitStats = serde_json::from_slice(&serde_json::to_vec(&restored)?)?;
        assert_eq!(current.sync_date(), kit.date);
        Ok(())
    }

    #[test]
    fn optional_single_and_future_rarity() {
        let paths = ["1-single-augments.json".to_string(), "2.json".into()];
        assert!(read_single(&mut paths.as_slice(), &mut |_, _| Err("HTTP 503".into())).is_err());
        let mut rest = paths.as_slice();
        let single: Single = read_single(&mut rest, &mut |_, _| Err("HTTP 404".into())).unwrap();
        assert!(single.items.is_empty() && single.builds.is_empty());
        assert!(read_next::<Single>(&mut rest, &mut |_, _| Err("HTTP 404".into())).is_err());
        let err = load(
            "16.25",
            KitStats::default(),
            |p| {
                if p.ends_with("augments.json") {
                    Ok(br#"{"1":{"name":"New","rarity":"diamond"}}"#.to_vec())
                } else {
                    Err("ranking".into())
                }
            },
            |_| {},
        )
        .err()
        .unwrap();
        assert_eq!(err.to_string(), "ranking");
    }

    fn fixture_object(path: &str, skills: bool) -> serde_json::Value {
        let row = json!({"id":1,"rank":1,"tier":"S","sampleCount":10,"winRate":0.5,"pickRate":0.1});
        let with_stats = |mut obj: serde_json::Value| {
            obj.as_object_mut()
                .unwrap()
                .extend(row.as_object().unwrap().clone());
            obj
        };
        let detail = json!({
            "champion":{"id":1,"rank":1,"tier":"S","stats":row},
            "summoners":[with_stats(json!({"spells":[{"id":4},{"id":7}]}))],
            "augments":{"all":[row],"stages":{"1":[row],"2":[row],"3":[row],"4":[row],"5":[row]}},
            "augmentCombinations":[with_stats(json!({"augmentIds":[1,2]}))],
            "items":{"filtered":{"all":[row]}},
            "builds":{"filtered":{"archetypes":[{"profiles":[with_stats(json!({"itemSet":[{"id":1}],"routes":[]}))]}]}}
        });
        if path.ends_with("single-augments.json") {
            json!({"items":[],"builds":[]})
        } else if path.ends_with("augments.json") {
            json!({"1":{"name":"A","rarity":"gold"},"2":{"name":"B","rarity":"gold"}})
        } else if path.ends_with("rankings.json") {
            json!({"rows":[row]})
        } else {
            let mut body = detail;
            if skills {
                body["skills"] = json!([with_stats(json!({"order":"W>E>Q"}))]);
            }
            body
        }
    }

    #[test]
    fn cached_skill_upgrade() -> Result<()> {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            time::Duration,
        };
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let root =
            std::env::temp_dir().join(format!("kit-skills-{}-{}", std::process::id(), addr.port()));
        let server = std::thread::spawn(move || {
            // One manifest, one dictionary and three objects per band.
            for _ in 0..8 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(&stream).lines();
                let request = lines.next().unwrap().unwrap();
                let path = request.split_whitespace().nth(1).unwrap();
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let body=if path.ends_with("versions.json"){
                    json!({"latest":"16.24","versions":[{"version":"16.24","dataDate":"2026-12-25","dataPath":"data/16.24-20261225-abc","resourcePath":"resources/16.24-abc"}]})
                }else{fixture_object(path,true)}.to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let open = || {
            KitCache::connect(
                &root,
                crate::DataNetwork::Direct.client(Duration::from_secs(3))?,
                [format!("http://{addr}"), format!("http://{addr}")],
            )
        };
        let mut old = from_cache(open()?, None, |_| Ok(()), |_| {})?.kit;
        old.bands
            .get_mut("high")
            .unwrap()
            .get_mut(&1)
            .unwrap()
            .skills
            .clear();
        assert_eq!(old.sync_date(), old.date);
        let mut legacy = serde_json::to_value(old)?;
        legacy.as_object_mut().unwrap().remove("skills_ready");
        let old: KitStats = serde_json::from_value(legacy)?;
        assert!(!old.skills_ready);
        server.join().unwrap(); // No origin remains available for any object.
        let mut saved = false;
        let result = refresh_aramkit_with_progress(
            &root,
            &crate::DataNetwork::Http(addr.to_string()),
            (
                "16.24",
                old.sync_date(),
                &old.data_path,
                &old.resource_path,
            ),
            old.skills_ready,
            |m| {
                assert!(m.kit.skills_ready);
                assert!(m.kit.bands["high"][&1].stages.contains_key(&5));
                assert_eq!(m.kit.bands["high"][&1].skills[0].order, "W>E>Q");
                assert_eq!(m.kit.refresh_date(), old.date);
                saved = true;
                Ok(())
            },
            |_| {},
        )?;
        std::fs::remove_dir_all(root)?;
        assert!(saved && result.is_some());
        Ok(())
    }

    #[test]
    fn sync_one_band() -> Result<()> {
        for missing in ["high", "all"] {
            let kit = KitStats {
                date: "2026-12-25".into(),
                ..Default::default()
            };
            let m = load(
                "16.24",
                kit,
                |path| {
                    if path.contains(&format!("/stats/{missing}/")) {
                        return Err("HTTP 404".into());
                    }
                    let body = fixture_object(path, missing == "high");
                    Ok(serde_json::to_vec(&body).unwrap())
                },
                |_| {},
            )?;
            assert_eq!(m.kit.sync_date(), "2026-12-25");
            assert!(!m.kit.bands.contains_key(missing));
            let skills = &m.kit.bands.values().next().unwrap()[&1].skills;
            if missing == "high" {
                assert_eq!(skills[0].order, "W>E>Q");
                assert_eq!(m.kit.refresh_date(), m.kit.date);
                let mut old = m.kit.clone();
                old.bands
                    .get_mut("all")
                    .unwrap()
                    .get_mut(&1)
                    .unwrap()
                    .skills
                    .clear();
                assert_eq!(old.sync_date(), m.kit.date);
                assert_eq!(old.refresh_date(), old.date);
            } else {
                assert!(skills.is_empty());
                assert_eq!(m.kit.refresh_date(), m.kit.date);
            }
        }
        Ok(())
    }

    #[test]
    fn invalid_rows() {
        for v in [
            json!({"sampleCount":5,"winRate":0.5}),
            json!({"sampleCount":5,"winRate":1.1,"pickRate":0.1}),
            json!({"sampleCount":0,"winRate":0.5,"pickRate":0.1}),
        ] {
            assert!(serde_json::from_value::<Stats>(v).is_err());
        }
        let row = json!({"id":1038,"rank":1,"tier":"S","sampleCount":130988,"winRate":0.5432,"pickRate":0.0406});
        let parse = || serde_json::from_value::<Row>(row.clone()).unwrap();
        let resources = Map::from([(
            1038,
            Augment {
                name: "有始有终".into(),
                rarity: "gold".into(),
            },
        )]);
        assert!(cards(vec![parse()], &Map::new()).is_err());
        assert!(cards(vec![parse(), parse()], &resources).is_err());
        let card = cards(vec![parse()], &resources).unwrap().remove(0);
        assert_eq!((card.id, card.games), (1038, 130988));
        assert!((card.pick_rate - 4.06).abs() < 1e-8);
        assert!(
            load(
                "16.24",
                KitStats::default(),
                |_| Err("missing".into()),
                |_| {}
            )
            .is_err()
        );
    }

    #[test]
    #[ignore = "requires local ARAMKIT_FIXTURES directory"]
    fn real_sample() -> Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("ARAMKIT_FIXTURES")?);
        let kit = KitStats {
            date: "2026-12-25".into(),
            data_path: "data/test".into(),
            resource_path: "resources/test".into(),
            ..Default::default()
        };
        let mut get = |path: &str| std::fs::read(dir.join(path)).map_err(|e| format!("{path} {e}"));
        let high: Rankings = read(&mut get, "high-rankings.json".into())?;
        let yorick = high.rows.into_iter().find(|r| r.id == 83).unwrap();
        let resources = read(&mut get, "augments.json".into())?;
        let (_, extra) = assemble(
            yorick,
            read(&mut get, "83.json".into())?,
            Single {
                items: vec![],
                builds: vec![],
            },
            &resources,
            "high",
        )?;
        assert_eq!(extra.augments.len(), 135);
        let core = &extra.equipment[0];
        assert_eq!((core.games, core.pick_rate), (1841, None));
        assert!((core.win_rate - 47.15).abs() < 1e-8);
        assert!(extra.equipment.iter().all(|r| r.pick_rate.is_none()
            && r.low_sample == (r.games < 20)
            && r.augment.is_none()));
        let single: Single = read(&mut get, "83-single-augments.json".into())?;
        assert_eq!((single.items.len(), single.builds.len()), (131, 96));
        let mut counts = Vec::new();
        let m = load("16.24", kit.clone(), get, |p| {
            if let KitProgress::Files { done, total } = p {
                counts.push((done, total));
            }
        })?;
        assert_eq!(counts, (2..=7).map(|n| (n, 7)).collect::<Vec<_>>());
        assert!(
            !m.kit.bands["high"][&68]
                .special_items
                .as_ref()
                .unwrap()
                .is_empty()
        );
        if let Some(path) = std::env::var_os("ARAMKIT_REPLAY_OUT") {
            std::fs::write(path, serde_json::to_vec(&m)?)?;
        }
        let h = &m.champions[0];
        assert_eq!((h.id, h.rank, h.games), (68, 77, 4263324));
        assert_eq!(m.bands["high"][0].games, 1176856);
        assert_eq!(h.spells[0].ids, [4, 32]);
        assert_eq!(h.combos[0].ids, [1388, 3060]);
        assert_eq!(h.augments.len(), 130);
        assert_eq!(m.kit.bands["all"][&68].stages[&1][0].id, 1388);
        assert_eq!(
            m.assets
                .iter()
                .find(|a| a.id == 1038)
                .unwrap()
                .rarity
                .as_deref(),
            Some("gold")
        );
        let rows = &m.equipment[&68];
        let all = &m.kit.bands["all"][&68];
        assert!(
            all.special_items
                .as_ref()
                .unwrap()
                .iter()
                .any(|r| r.augment == 2132 && r.item == 228002 && r.games == 23989)
        );
        assert!(
            all.special_builds
                .iter()
                .any(|r| r.augment == 2132 && *r.ids == [4645, 6653, 3089] && r.games == 77348)
        );
        assert!(
            rows.iter()
                .all(|r| r.pick_rate.is_none() && r.low_sample == (r.games < 20))
        );
        let mut legacy = m.clone();
        for r in [
            &mut legacy.equipment.get_mut(&68).unwrap()[0],
            &mut legacy
                .kit
                .bands
                .get_mut("high")
                .unwrap()
                .get_mut(&68)
                .unwrap()
                .equipment[0],
        ] {
            r.pick_rate = Some(20.5);
            r.games = 19;
            r.low_sample = false;
        }
        let bytes = serde_json::to_vec(&legacy)?;
        let restored: MetaSnapshot = serde_json::from_slice(&bytes)?;
        assert_eq!(restored.champions[0].id, 68);
        for r in [
            &restored.equipment[&68][0],
            &restored.kit.bands["high"][&68].equipment[0],
        ] {
            assert!(r.pick_rate.is_none() && r.low_sample);
        }
        assert_eq!(
            restored.champions[0].spells[0].pick_rate,
            h.spells[0].pick_rate
        );
        println!("equipment={} snapshot_bytes={}", rows.len(), bytes.len());
        for bad in ["missing", "id", "stage", "field"] {
            let result = load(
                "16.24",
                kit.clone(),
                |path| {
                    let bytes = get(path)?;
                    if !path.ends_with("/68.json") {
                        return Ok(bytes);
                    }
                    let mut d: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                    match bad {
                        "missing" => return Err("missing".into()),
                        "id" => d["champion"]["id"] = json!(157),
                        "stage" => {
                            d["augments"]["stages"].as_object_mut().unwrap().remove("4");
                        }
                        _ => {
                            d["summoners"][0]
                                .as_object_mut()
                                .unwrap()
                                .remove("sampleCount");
                        }
                    }
                    Ok(serde_json::to_vec(&d).unwrap())
                },
                |_| {},
            );
            assert!(result.is_err(), "{bad}");
        }
        Ok(())
    }
}

#[test]
fn cleanup_failure_returns_committed_snapshot() -> Result<()> {
    let mut committed = false;
    let mut events = Vec::new();
    let meta = complete(
        Ok(crate::sample()),
        |_| {
            committed = true;
            Ok(())
        },
        |success| {
            assert!(success);
            Err("prune failed".into())
        },
        |p| events.push(p),
    )?;
    assert!(committed);
    assert_eq!(meta, crate::sample());
    assert_eq!(
        events,
        [
            KitProgress::Saving,
            KitProgress::Cleaning,
            KitProgress::CleanupFailed
        ]
    );
    Ok(())
}
