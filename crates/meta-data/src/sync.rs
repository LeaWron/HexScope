#[path = "augment.rs"]
mod augment;
use core_model::*;
use reqwest::blocking::Client;
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    sync::LazyLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CD: &str = "https://raw.communitydragon.org/latest";
const AH: &str = "https://raw.githubusercontent.com/czgreat/aramhex-data/main";

#[path = "network.rs"]
mod network;
pub use network::DataNetwork;
use network::{get, latest, version};

fn snapshot(source: &str, patch_version: String) -> Result<MetaSnapshot> {
    if patch_version.is_empty() {
        return Err("版本为空".into());
    }
    Ok(MetaSnapshot {
        source: source.into(),
        patch_version,
        updated_at: SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64,
        ..Default::default()
    })
}
pub(super) fn clean(s: &str) -> String {
    static TAG: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"<[^>]*>|%i:[^%]*%|@[^@]*@|\{\{.*?\}\}").unwrap());
    TAG.replace_all(&s.replace("<br>", " ").replace("&nbsp;", " "), "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
#[derive(Deserialize)]
struct Version {
    version: String,
}
#[derive(Deserialize)]
struct Strings {
    entries: std::collections::HashMap<String, String>,
}
#[derive(Deserialize)]
struct Entry {
    #[serde(default, rename = "priceTotal")]
    price: Option<i64>,
    #[serde(default)]
    rarity: String,
    id: i64,
    #[serde(alias = "nameTRA")]
    name: String,
    #[serde(alias = "summaryDescription")]
    description: String,
    #[serde(
        alias = "squarePortraitPath",
        alias = "augmentLargeIconPath",
        rename = "iconPath"
    )]
    icon: String,
    #[serde(default, rename = "augmentNameId")]
    key: String,
}
pub fn sync_cdragon_dictionary() -> Result<MetaSnapshot> {
    sync_cdragon_dictionary_with_network(&DataNetwork::System)
}
pub fn sync_cdragon_dictionary_with_network(network: &DataNetwork) -> Result<MetaSnapshot> {
    dictionary_from(None, network)
}

pub fn upgrade_dictionary(old: &MetaSnapshot) -> Result<MetaSnapshot> {
    upgrade_dictionary_with_network(old, &DataNetwork::System)
}
pub fn upgrade_dictionary_with_network(
    old: &MetaSnapshot,
    network: &DataNetwork,
) -> Result<MetaSnapshot> {
    dictionary_from(Some(old), network)
}

fn dictionary_from(old: Option<&MetaSnapshot>, network: &DataNetwork) -> Result<MetaSnapshot> {
    let c = network.client(Duration::from_secs(90))?;
    let mut cd = CD.to_owned();
    let mut build = version(&c, &cd);
    if let Some(old) = old {
        let parts = old.patch_version.split('.').collect::<Vec<_>>();
        if old.source != "cdragon"
            || parts.len() != 3
            || parts
                .iter()
                .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("旧字典版本无效".into());
        }
        if build.as_deref().ok() != Some(old.patch_version.as_str()) {
            cd = format!("https://raw.communitydragon.org/{}.{}", parts[0], parts[1]);
            let pinned = version(&c, &cd)?;
            if pinned != old.patch_version {
                return Err(
                    "CDragon content-metadata.json 校验：原构建不可用，请同步最新数据".into(),
                );
            }
            build = Ok(pinned);
        }
    }
    let mut out = snapshot("cdragon", build?)?;
    let strings: Strings = get(
        &c,
        &format!("{cd}/game/zh_cn/data/menu/en_us/lol.stringtable.json"),
    )?;
    let english: Strings = get(
        &c,
        &format!("{cd}/game/en_us/data/menu/en_us/lol.stringtable.json"),
    )?;
    let tips = crate::item_text::Templates::new(&english.entries, &strings.entries);
    let mut names: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (k, v) in &strings.entries {
        if let Some(p) = k.strip_suffix("_name").filter(|p| {
            p.starts_with("kiwi_") || p.contains("augment_") || p.starts_with("cherry_")
        }) {
            let list = names.entry(v).or_default();
            list.push(p.into());
            list.push(p.replace("kiwi_aram_", "kiwi_"));
        }
    }
    for list in names.values_mut() {
        list.sort();
        list.dedup();
    }
    let arena: serde_json::Value = get(&c, &format!("{cd}/cdragon/arena/zh_cn.json"))?;
    let arena = arena["augments"]
        .as_array()
        .ok_or("CDragon arena/zh_cn.json 校验：缺少强化")?;
    let items: serde_json::Value = get(&c, &format!("{cd}/game/items.cdtb.bin.json"))?;
    let mut spells = BTreeMap::new();
    for file in [
        "maps/modespecificdata/kiwi",
        "maps/modespecificdata/kiwi_jade",
        "maps/modespecificdata/cherry",
        "data/maps/shipping/map30/map30",
    ] {
        let data: serde_json::Value = get(&c, &format!("{cd}/game/{file}.bin.json"))?;
        for aug in data
            .as_object()
            .ok_or_else(|| format!("CDragon {file}.bin.json 校验：缺少技能数据"))?
            .values()
        {
            if let Some(id) = aug["AugmentPlatformId"].as_i64() {
                spells
                    .entry(id)
                    .or_insert_with(|| augment::Source::new(&data, aug));
            }
        }
    }
    let (ah, prices) = if let Some(old) = old {
        let mut ah = Map::new();
        let mut prices = Map::new();
        for a in &old.assets {
            if a.icon.starts_with("augment/")
                && let Some(rarity) = &a.rarity
            {
                ah.insert(
                    a.id,
                    Augment {
                        name: a.name.clone(),
                        rarity: rarity.clone(),
                    },
                );
            }
            if a.icon.starts_with("item/") {
                let (_, body) = crate::text::bonuses(&a.description, true);
                let stats = a.description.strip_suffix(body).unwrap().trim();
                let description = if stats.is_empty() {
                    String::new()
                } else {
                    format!("<stats>{}</stats>", stats.replace('\n', "<br>"))
                };
                prices.insert(
                    a.id,
                    serde_json::json!({"name":a.name,"total":a.price,"description":description}),
                );
            }
        }
        (ah, prices)
    } else {
        let latest = latest(&c)?;
        if !out.patch_version.starts_with(&format!("{}.", latest.patch)) {
            return Err("AramHex latest.json 校验：与字典补丁不一致".into());
        }
        let ah: Map<Augment> = latest.get(&c, &format!("{AH}/{}/augments.json", latest.path))?;
        let prices: Map<serde_json::Value> =
            latest.get(&c, &format!("{AH}/{}/item_metadata.json", latest.path))?;
        if ah.is_empty() {
            return Err("AramHex augments.json 校验：数据为空".into());
        }
        if prices.is_empty() {
            return Err("AramHex item_metadata.json 校验：数据为空".into());
        }
        (ah, prices)
    };
    for (kind, file) in [
        ("champion", "champion-summary"),
        ("item", "items"),
        ("spell", "summoner-spells"),
        ("augment", "cherry-augments"),
    ] {
        let rows: Vec<Entry> = get(
            &c,
            &format!("{cd}/plugins/rcp-be-lol-game-data/global/zh_cn/v1/{file}.json"),
        )?;
        if rows.is_empty() {
            return Err(format!("CDragon {file}.json 校验：数据为空").into());
        }
        for mut x in rows {
            if x.id <= 0 {
                continue;
            }
            if kind == "champion" {
                std::mem::swap(&mut x.name, &mut x.description);
            }
            let mut rarity = None;
            let mut price = x.price;
            let mut prefix = String::new();
            if kind == "item" {
                if clean(&x.description).is_empty() {
                    for key in [
                        format!("generatedtip_item_{}_externaldescription", x.id),
                        format!("item_{}_tooltip", x.id),
                    ] {
                        if let Some(raw) =
                            strings.entries.get(&key).filter(|v| !clean(v).is_empty())
                        {
                            x.description = crate::text::resolve(raw, &serde_json::Value::Null);
                            break;
                        }
                    }
                }
                if let Some(row) = prices.get(&x.id) {
                    price = row["total"].as_i64().or(price);
                    if let Some(raw) = row["description"].as_str()
                        && (clean(&x.description).is_empty()
                            || (!x.description.contains("<stats>") && raw.contains("<stats>")))
                    {
                        if old.is_none() && clean(&x.description).is_empty() {
                            x.description = raw.to_owned();
                        } else if let Some((stats, _)) = raw.split_once("</stats>") {
                            x.description = format!("{stats}</stats>{}", x.description);
                        }
                    }
                    if x.name.is_empty() {
                        x.name = row["name"].as_str().unwrap_or("").into();
                    }
                }
                let item = &items[format!("Items/{}", x.id)];
                if let Some(tip) = tips.render(x.id, item) {
                    let stats = x
                        .description
                        .split_once("</stats>")
                        .map(|(s, _)| format!("{s}</stats>"))
                        .unwrap_or_default();
                    let arena = item["mItemGroups"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|g| g == "Items/ItemGroups/ArenaLegendaryItems");
                    let mode = if arena { "斗魂竞技场 · " } else { "" };
                    x.description = format!("{stats}{mode}{tip}");
                }
                prefix = price
                    .map(|p| format!("{p} 金币"))
                    .unwrap_or_else(|| "装备".into());
            }
            if kind == "augment" {
                let key = x.key.to_lowercase();
                let short = key.trim_start_matches("aram_");
                let source = spells.get(&x.id);

                if let Some(a) = ah.get(&x.id) {
                    x.name = a.name.clone();
                    rarity = Some(a.rarity.clone());
                } else {
                    rarity = match x.rarity.as_str() {
                        "kGold" => Some("gold".into()),
                        "kPrismatic" => Some("prismatic".into()),
                        "kSilver" => Some("silver".into()),
                        _ => None,
                    };
                }
                prefix = crate::text::label(rarity.as_deref()).into();
                if let Some(source) = source {
                    let values = &source.values;
                    x.description = source
                        .render(&english.entries, &strings.entries)
                        .ok_or_else(|| {
                            format!(
                                "CDragon cherry-augments.json 校验：缺少同模式强化提示 {}",
                                x.id
                            )
                        })?;
                    if x.description.contains("在1秒后爆炸的轨迹")
                        && values["ExplosionDelayTime"].is_array()
                    {
                        x.description = x.description.replace(
                            "在1秒后爆炸的轨迹",
                            &crate::text::resolve(
                                "在@ExplosionDelayTime@秒后爆炸的轨迹（中文提示写作1秒）",
                                values,
                            ),
                        );
                    }
                } else {
                    // Older platform entries may have no BIN row. Only use parameters
                    // from an arena record with exactly the same platform identifier.
                    let entry = arena.iter().find(|v| v["id"] == x.id);
                    let mut merged = entry
                        .map(|a| a["dataValues"].clone())
                        .unwrap_or_else(|| serde_json::json!({}));
                    if let Some(a) = entry {
                        crate::text::expand(&a["calculations"], &mut merged);
                    }
                    let values = &merged;
                    let mut candidates = vec![];
                    // These localization keys differ from the augment API names.
                    let alias = match short {
                        "recall" => "kiwi_cheating",
                        "dropybara_active" => "kiwi_augment_droppybara",
                        "porocharge_active" => "kiwi_augment_porocharge",
                        "pressurecooker" => "pressurecooker1",
                        k if k.starts_with("goh_pentakillaug_") => "kiwi_goh_pentakillaug_generic",
                        _ => "",
                    };
                    if short == "vengeance" && entry.is_some() {
                        candidates.push("伤害增幅 @DamageAmp*100@% · 全能吸血 @Omnivamp*100@%<br>触发条件及队伍规模修正待确认");
                    }

                    if let Some(v) = entry {
                        for field in ["tooltip", "desc"] {
                            if let Some(t) = v[field].as_str() {
                                candidates.push(t);
                            }
                        }
                    }
                    if !x.description.is_empty() {
                        candidates.push(&x.description);
                    }
                    for p in [
                        format!("kiwi_{key}"),
                        format!("kiwi_aram_{short}"),
                        short.replace("upgrade_", "upgrade"),
                        format!("kiwi_{}", short.replace("upgrade_", "upgrade")),
                        alias.to_owned(),
                        format!("kiwi_{short}"),
                        format!("kiwi_augment_{short}"),
                        format!("augment_{short}"),
                        format!("cherry_{short}"),
                        format!("cherry_augment_{short}"),
                        format!("augment_{key}"),
                        short.to_owned(),
                        format!("aram_augment_{short}"),
                        format!("kiwi_aram_augment_{short}"),
                        short.trim_end_matches("_active").to_owned(),
                    ]
                    .into_iter()
                    .filter(|p| !p.is_empty())
                    .chain(names.get(x.name.as_str()).into_iter().flatten().cloned())
                    {
                        for suffix in [
                            "tooltip",
                            "desc",
                            "summary",
                            "tooltipdescription",
                            "tooltipextended",
                            "description",
                            "quest_desc",
                            "max_summary",
                        ] {
                            if let Some(t) = strings.entries.get(&format!("{p}_{suffix}")) {
                                candidates.push(t);
                            }
                        }
                    }
                    x.description = candidates
                        .into_iter()
                        .map(|t| {
                            crate::text::resolve(
                                t.split("<br><br>这个回合")
                                    .next()
                                    .unwrap_or(t)
                                    .split("<br><br>已造成伤害的总和")
                                    .next()
                                    .unwrap(),
                                values,
                            )
                        })
                        .filter(|s| !clean(s).is_empty())
                        .min_by_key(|s| {
                            (
                                !(s.contains("随等级成长")
                                    || s.contains(" + ")
                                    || (s.contains("每任务等级")
                                        && s.contains("次")
                                        && !s.contains("待确认"))),
                                s.matches("待确认").count() + s.matches("{{").count(),
                                !clean(s).chars().any(|c| c.is_ascii_digit()),
                            )
                        })
                        .unwrap_or_default();
                    if x.description.contains("待确认") {
                        x.description
                            .push_str("<br>待确认原因：缺少同平台技能数据。");
                    }
                }
            }
            let (summary, description) =
                crate::text::texts(&x.description.replace("{{SpellName}}", "指定"), &prefix);
            let path = x.icon.to_lowercase();
            let path = path.strip_prefix("/lol-game-data/assets/").unwrap_or("");
            out.assets.push(Asset {
                id: x.id,
                name: clean(&x.name),
                price,
                summary,
                rarity,
                description,
                icon: format!("{kind}/{path}"),
            });
        }
    }
    if cd == CD && version(&c, &cd)? != out.patch_version {
        return Err("CDragon content-metadata.json 校验：同步期间版本变化".into());
    }
    validate_formulas(&out)?;
    Ok(out)
}

// Transport failures already propagate via get(). Also reject successful but incomplete feeds.
fn validate_formulas(out: &MetaSnapshot) -> Result<()> {
    for kind in ["item/", "augment/"] {
        if !out.assets.iter().any(|a| {
            a.icon.starts_with(kind)
                && a.description.contains("随等级成长")
                && a.description.contains('~')
                && !a.description.contains("待确认")
        }) {
            return Err(format!("CDragon 字典校验：缺少等级公式 {kind}").into());
        }
    }
    Ok(())
}

#[cfg(test)]
fn validate_examples(out: &MetaSnapshot) -> Result<()> {
    let checks: &[(&str, i64, &[&str])] = &[
        (
            "augment",
            3048,
            &["每任务等级", "攻击力", "额外一次弹跳", "原伤害", "/"],
        ),
        ("augment", 27, &["随等级成长", "法术强度", "额外攻击力"]),
        ("augment", 1027, &["随等级成长", "法术强度", "额外攻击力"]),
        (
            "item",
            3078,
            &[
                "额外物理伤害=200%基础攻击力",
                "冷却时间1.5秒",
                "20移动速度，持续2秒",
            ],
        ),
        (
            "item",
            3153,
            &[
                "9%",
                "6%",
                "当前生命",
                "12%",
                "10%",
                "小兵",
                "野怪",
                "100",
                "3次",
                "30%",
                "15",
            ],
        ),
        ("item", 223153, &["8%", "5%", "30%", "15%"]),
        ("item", 6672, &["随等级成长", "远程", "海克斯大乱斗", "倍"]),
        ("item", 226672, &["斗魂竞技场", "随等级成长", "远程", "倍"]),
        ("item", 6696, &["× 穿甲", "冷却时间"]),
        ("item", 226696, &["斗魂竞技场", "终极技能", "%", "伤害"]),
    ];
    for &(kind, id, required) in checks {
        let a = out
            .assets
            .iter()
            .find(|a| a.id == id && a.icon.starts_with(kind))
            .ok_or_else(|| format!("缺少公式条目 {kind} {id}"))?;
        let compact = a.description.replace(char::is_whitespace, "");
        if compact.contains("待确认")
            || required
                .iter()
                .any(|k| !compact.contains(&k.replace(char::is_whitespace, "")))
        {
            return Err(format!("公式数据不完整 {kind} {id}").into());
        }
    }
    Ok(())
}

#[test]
fn incomplete_dictionary() {
    let mut m = MetaSnapshot::default();
    assert!(validate_formulas(&m).is_err());
    m.assets.push(Asset {
        id: 3048,
        name: "弹跳蜜蜂".into(),
        icon: "augment/test".into(),
        description: "每任务等级获得+待确认攻击力".into(),
        summary: String::new(),
        price: None,
        rarity: None,
    });
    assert_eq!(
        validate_examples(&m).unwrap_err().to_string(),
        "公式数据不完整 augment 3048"
    );
}
#[derive(Deserialize)]
struct ManifestFile {
    size: Option<u64>,
    sha256: Option<String>,
}
#[derive(Deserialize)]
struct Latest {
    #[serde(default)]
    files: BTreeMap<String, ManifestFile>,
    patch: String,
    path: String,
}
#[derive(Deserialize)]
struct Hero {
    games: u64,
    pick_rate: f64,
    rank: usize,
    win_rate: f64,
}
#[derive(Deserialize)]
struct Stat {
    #[serde(default)]
    games: u64,
    win_rate: f64,
    low_sample: bool,
}
#[derive(Deserialize, Clone)]
struct Augment {
    name: String,
    rarity: String,
}
type Map<T> = BTreeMap<i64, T>;
#[derive(Deserialize)]
struct Build {
    ordered: Option<bool>,
    items: Vec<String>,
    games: u64,
    win: f64,
    pick: f64,
}
#[derive(Deserialize)]
struct Special {
    baseline: Option<Control>,
    items: Vec<Choice>,
}
#[derive(Deserialize)]
struct Choice {
    item: String,
    games: u64,
    wins: u64,
    low_sample: bool,
    control: Option<Control>,
}
#[derive(Deserialize)]
struct Control {
    games: u64,
    wins: u64,
}
fn spells(rows: BTreeMap<String, Stat>, games: u64) -> Result<Vec<Recommendation>> {
    let mut out = vec![];
    for (key, s) in rows {
        let (a, b) = key.split_once('+').ok_or("双召格式错误")?;
        out.push(Recommendation {
            ids: vec![a.parse()?, b.parse()?],
            games: s.games,
            win_rate: s.win_rate * 100.,
            pick_rate: (games > 0).then(|| 100. * s.games as f64 / games as f64),
            low_sample: s.low_sample,
            ..Default::default()
        });
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.games));
    Ok(out)
}
#[derive(Deserialize)]
struct CoreSource {
    patch: String,
    default_band: String,
    all_fallback_heroes: std::collections::BTreeSet<String>,
}
impl CoreSource {
    fn band(&self, id: i64) -> Option<String> {
        if self.all_fallback_heroes.contains(&id.to_string()) {
            Some("all".into())
        } else {
            match self.default_band.as_str() {
                "all" | "high" => Some(self.default_band.clone()),
                _ => None,
            }
        }
    }
}
fn core_source(meta: &serde_json::Value, patch: &str) -> Option<CoreSource> {
    let source: CoreSource =
        serde_json::from_value(meta.pointer("/components/core")?.clone()).ok()?;
    (source.patch == patch && meta["patch"] == patch).then_some(source)
}
#[derive(Default)]
struct EquipmentContext {
    core_band: Option<String>,
    holdings: Option<u64>,
    recommended: Option<u64>,
}
fn equipment(
    context: EquipmentContext,
    builds: Vec<Build>,
    items: Map<Stat>,
    holdings: Map<Stat>,
    special: Map<Special>,
) -> Result<Vec<Recommendation>> {
    let mut out = vec![];
    let mut core = std::collections::BTreeSet::new();
    for b in builds {
        let ids = b
            .items
            .iter()
            .map(|s| s.parse())
            .collect::<std::result::Result<Vec<i64>, _>>()?;
        if ids.is_empty() || ids.iter().any(|&id| id <= 0) {
            return Err("核心装备无效".into());
        }
        core.extend(ids.iter().copied());
        out.push(Recommendation {
            group: "核心三件套".into(),
            core_band: context.core_band.clone(),
            ordered: b.ordered,
            ids,
            games: b.games,
            win_rate: b.win * 100.,
            pick_rate: Some(b.pick * 100.),
            ..Default::default()
        });
    }
    let core_count = out.len();
    for (id, s, denominator) in holdings
        .into_iter()
        .filter(|(id, _)| {
            matches!(
                id,
                2051 | 3112 | 3177 | 3184 | 3006 | 3008 | 3009 | 3020 | 3047 | 3111 | 3158
            )
        })
        .map(|(id, s)| (id, s, context.holdings))
        .chain(
            items
                .into_iter()
                .map(|(id, s)| (id, s, context.recommended)),
        )
    {
        let group = match id {
            2051 | 3112 | 3177 | 3184 => "出门装",
            3006 | 3008 | 3009 | 3020 | 3047 | 3111 | 3158 => "鞋子",
            _ if core.contains(&id) => "核心装备",
            _ => "热门装备",
        };
        out.push(Recommendation {
            group: group.into(),
            pick_rate: denominator
                .filter(|&n| n > 0 && s.games <= n)
                .map(|n| 100. * s.games as f64 / n as f64),
            ids: vec![id],
            games: s.games,
            win_rate: s.win_rate * 100.,
            low_sample: s.low_sample,
            ..Default::default()
        });
    }
    for (id, group) in special {
        for x in group.items {
            if x.games == 0 || x.wins > x.games {
                continue;
            }
            let rate = 100. * x.wins as f64 / x.games as f64;
            let lift = x
                .control
                .filter(|c| c.games > 0 && c.wins <= c.games)
                .map(|c| rate - 100. * c.wins as f64 / c.games as f64);
            out.push(Recommendation {
                group: "海克斯专属出装".into(),
                ids: vec![x.item.parse()?],
                games: x.games,
                win_rate: rate,
                low_sample: x.low_sample,
                augment: Some(id),
                lift,
                baseline_lift: group
                    .baseline
                    .as_ref()
                    .filter(|c| c.games > 0 && c.wins <= c.games)
                    .map(|c| rate - 100. * c.wins as f64 / c.games as f64),
                ..Default::default()
            });
        }
    }
    // Keep the upstream route ranking (including curated routes).
    out[core_count..].sort_by(|a, b| {
        a.low_sample
            .cmp(&b.low_sample)
            .then_with(|| match (a.augment, b.augment) {
                (Some(_), Some(_)) => b.win_rate.total_cmp(&a.win_rate),
                _ => b.augment.is_some().cmp(&a.augment.is_some()),
            })
            .then(b.games.cmp(&a.games))
    });
    Ok(out)
}
fn heroes(latest: &Latest, c: &Client, path: &str) -> Result<Map<Hero>> {
    let rows: Map<Hero> = latest.get(c, &format!("{path}/heroes.json"))?;
    validate_heroes(rows)
}
fn validate_heroes(rows: Map<Hero>) -> Result<Map<Hero>> {
    if rows.is_empty()
        || rows
            .iter()
            .any(|(&id, h)| id <= 0 || h.rank == 0 || !(0.0..=1.0).contains(&h.win_rate))
    {
        return Err("AramHex heroes.json 英雄统计无效".into());
    }
    Ok(rows)
}

fn core_builds(latest: &Latest, c: &Client, base: &str) -> Result<Map<Vec<Build>>> {
    let builds: Map<Vec<Build>> = latest.get(c, &format!("{base}/core_builds.json"))?;
    validate_builds(builds)
}
fn validate_builds(builds: Map<Vec<Build>>) -> Result<Map<Vec<Build>>> {
    if builds.values().all(Vec::is_empty) {
        return Err("AramHex core_builds.json 构筑为空".into());
    }
    Ok(builds)
}

fn apply_spells(rows: &mut [ChampionMeta], mut pairs: Map<BTreeMap<String, Stat>>) -> Result<()> {
    for h in rows.iter_mut() {
        h.spells = spells(pairs.remove(&h.id).unwrap_or_default(), h.games)
            .map_err(|_| "AramHex hero_spells.json 双召格式错误")?;
    }
    if rows.iter().all(|h| h.spells.is_empty()) {
        return Err("AramHex hero_spells.json 双召为空".into());
    }
    Ok(())
}

pub fn sync_aramhex_meta() -> Result<MetaSnapshot> {
    sync_aramhex_meta_with_network(&DataNetwork::System)
}
pub fn sync_aramhex_meta_with_network(network: &DataNetwork) -> Result<MetaSnapshot> {
    let c = network.client(Duration::from_secs(30))?;
    let latest = latest(&c)?;
    let base = format!("{AH}/{}", latest.path);
    let augments: Map<Augment> = latest.get(&c, &format!("{base}/augments.json"))?;
    let load = |path: &str| -> Result<MetaSnapshot> {
        let heroes = heroes(&latest, &c, path)?;
        let stats = latest.get(&c, &format!("{path}/hero_augments.json"))?;
        let pairs = latest.get(&c, &format!("{path}/hero_spells.json"))?;
        let mut m = assemble(latest.patch.clone(), heroes, augments.clone(), stats)?;
        apply_spells(&mut m.champions, pairs)?;
        Ok(m)
    };
    let mut m = load(&base)?;
    for band in ["casual", "mid", "high"] {
        m.bands.insert(
            band.into(),
            load(&format!("{base}/bands/{band}"))?.champions,
        );
    }
    // Optional additions must not prevent loading legacy releases.
    let source = latest
        .get::<serde_json::Value>(&c, &format!("{base}/meta.json"))
        .ok()
        .and_then(|meta| core_source(&meta, &latest.patch));
    let totals = |file: &str| {
        latest
            .get::<Map<Control>>(&c, &format!("{base}/{file}.json"))
            .unwrap_or_default()
    };
    let held = totals("equipment_heroes");
    let recommended = totals("equipment_recommendation_heroes");
    let mut builds = core_builds(&latest, &c, &base)?;
    let mut items: Map<Map<Stat>> =
        latest.get(&c, &format!("{base}/hero_item_recommendations.json"))?;
    let mut holdings: Map<Map<Stat>> =
        latest.get(&c, &format!("{base}/hero_item_holdings.json"))?;
    let mut custom: Map<Map<Special>> =
        latest.get(&c, &format!("{base}/hero_augment_items.json"))?;
    check_equipment(&m.champions, &builds, &items, &holdings, &custom)?;
    for h in &m.champions {
        m.equipment.insert(
            h.id,
            equipment(
                EquipmentContext {
                    core_band: source.as_ref().and_then(|s| s.band(h.id)),
                    holdings: held.get(&h.id).map(|c| c.games),
                    recommended: recommended.get(&h.id).map(|c| c.games),
                },
                builds.remove(&h.id).unwrap_or_default(),
                items.remove(&h.id).unwrap_or_default(),
                holdings.remove(&h.id).unwrap_or_default(),
                custom.remove(&h.id).unwrap_or_default(),
            )
            .map_err(|_| "AramHex core_builds.json / hero_augment_items.json 校验：装备格式错误")?,
        );
    }
    Ok(m)
}
fn check_equipment(
    heroes: &[ChampionMeta],
    builds: &Map<Vec<Build>>,
    items: &Map<Map<Stat>>,
    holdings: &Map<Map<Stat>>,
    custom: &Map<Map<Special>>,
) -> Result<()> {
    // Check usable rows, since a nonempty file may contain only unrelated IDs.
    let missing = |id: &i64| !heroes.iter().any(|h| h.id == *id);
    if builds.iter().all(|(id, v)| missing(id) || v.is_empty()) {
        return Err("AramHex core_builds.json 构筑为空".into());
    }
    if items.iter().all(|(id, v)| missing(id) || v.is_empty()) {
        return Err("AramHex hero_item_recommendations.json 推荐为空".into());
    }
    if holdings.iter().all(|(id, v)| missing(id) || v.is_empty()) {
        return Err("AramHex hero_item_holdings.json 持有统计为空".into());
    }
    if custom.iter().all(|(id, v)| {
        missing(id)
            || v.values()
                .all(|g| g.items.iter().all(|x| x.games == 0 || x.wins > x.games))
    }) {
        return Err("AramHex hero_augment_items.json 专属出装为空".into());
    }
    Ok(())
}

fn assemble(
    patch: String,
    heroes: Map<Hero>,
    augments: Map<Augment>,
    mut stats: Map<Map<Stat>>,
) -> Result<MetaSnapshot> {
    let mut out = snapshot("aramhex", patch)?;
    let n = heroes.len();
    if n == 0 || augments.is_empty() || stats.is_empty() {
        return Err(
            "AramHex heroes.json / augments.json / hero_augments.json 校验：统计为空".into(),
        );
    }
    out.assets = augments
        .into_iter()
        .map(|(id, a)| Asset {
            id,
            name: a.name,
            description: String::new(),
            summary: String::new(),
            price: None,
            rarity: Some(a.rarity),
            icon: format!("augment/{id}.png"),
        })
        .collect();
    for (id, h) in heroes {
        let mut rows: Vec<_> = stats
            .remove(&id)
            .ok_or("AramHex hero_augments.json 校验：缺少英雄强化统计")?
            .into_iter()
            .collect();
        rows.sort_by(|(_, a), (_, b)| {
            a.low_sample
                .cmp(&b.low_sample)
                .then(b.win_rate.total_cmp(&a.win_rate))
        });
        let tier = match h.rank.saturating_sub(1) * 100 / n {
            0..=9 => "S",
            10..=29 => "A",
            30..=69 => "B",
            70..=89 => "C",
            _ => "D",
        };
        out.champions.push(ChampionMeta {
            rank: h.rank,
            spells: vec![],
            id,
            games: h.games,
            pick_rate: h.pick_rate * 100.,
            win_rate: h.win_rate * 100.,
            tier: tier.into(),
            balance: String::new(),
            build: vec![],
            combos: vec![],
            augments: rows
                .into_iter()
                .map(|(id, s)| AugmentMeta {
                    games: s.games,
                    low_sample: s.low_sample,
                    id,
                    win_rate: s.win_rate * 100.,
                })
                .collect(),
        });
    }
    out.champions.sort_by_key(|a| a.rank);
    Ok(out)
}
#[test]
fn markup() {
    assert_eq!(clean("<b>移动</b><br>@speed@{{value}}速度"), "移动 速度")
}
#[test]
fn decode() {
    let s = assemble(
        "16.24".into(),
        serde_json::from_str(r#"{"1":{"games":44,"rank":1,"pick_rate":0.1,"win_rate":0.5}}"#)
            .unwrap(),
        serde_json::from_str(r#"{"1002":{"name":"尖端","rarity":"gold"}}"#).unwrap(),
        serde_json::from_str(r#"{"1":{"1002":{"win_rate":0.55,"low_sample":false}}}"#).unwrap(),
    )
    .unwrap();
    assert_eq!(s.champions[0].games, 44);
    assert!((s.champions[0].augments[0].win_rate - 55.).abs() < 0.001)
}
#[test]
#[ignore]
fn live() -> Result<()> {
    let m = sync_aramhex_meta()?;
    println!(
        "bands {} spells {} builds {} special {}",
        1 + m.bands.len(),
        m.bands
            .values()
            .flatten()
            .chain(&m.champions)
            .map(|h| h.spells.len())
            .sum::<usize>(),
        m.equipment
            .values()
            .flatten()
            .filter(|r| r.ids.len() == 3)
            .count(),
        m.equipment
            .values()
            .flatten()
            .filter(|r| r.augment.is_some())
            .count()
    );
    for (band, rows) in m.bands.iter() {
        println!(
            "{} heroes {} spells {}",
            band,
            rows.len(),
            rows.iter().map(|h| h.spells.len()).sum::<usize>()
        );
    }
    assert_eq!(m.bands.len(), 3);
    let d = sync_cdragon_dictionary()?;
    println!("{}", d.patch_version);
    for k in ["champion", "spell", "item", "augment"] {
        let a: Vec<_> = d.assets.iter().filter(|a| a.icon.starts_with(k)).collect();
        println!(
            "{k} {} descriptions {} icons {}",
            a.len(),
            a.iter().filter(|a| !a.description.is_empty()).count(),
            a.iter().filter(|a| !a.icon.ends_with('/')).count()
        );
        println!(
            "{} unresolved {} partial {} empty {:?}",
            k,
            a.iter().filter(|x| x.description.contains('@')).count(),
            a.iter()
                .filter(|x| x.description.contains("待确认"))
                .count(),
            a.iter()
                .filter(|x| x.description.is_empty())
                .take(60)
                .map(|x| &x.name)
                .collect::<Vec<_>>()
        );
        if k == "augment" {
            let bee = a.iter().find(|x| x.name == "弹跳蜜蜂").unwrap();
            println!("弹跳蜜蜂 {}", bee.description);
            println!(
                "完整 {}/{}",
                a.iter()
                    .filter(|x| !x.description.contains("待确认"))
                    .count(),
                a.len()
            );
            for x in &a {
                if x.description.contains("待确认") {
                    println!("缺失 {} {}", x.id, x.name);
                }
            }
            assert!(bee.description.contains("+30") && !bee.description.contains("待确认"));
            assert!(a.iter().all(|x| !x.description.is_empty()
                && x.summary != x.description
                && !x.description.contains('@')));
        }
        assert!(!a.is_empty())
    }

    println!(
        "{} heroes {} augments {} pairs {}",
        m.patch_version,
        m.champions.len(),
        m.assets.len(),
        m.champions.iter().map(|h| h.augments.len()).sum::<usize>()
    );
    Ok(())
}

#[test]
fn band_builds_and_spells() -> Result<()> {
    let pairs = spells(
        serde_json::from_str(r#"{"4+32":{"games":32,"win_rate":0.5,"low_sample":false}}"#)?,
        64,
    )?;
    assert_eq!(pairs[0].ids, [4, 32]);
    assert_eq!(pairs[0].pick_rate, Some(50.));
    let rows = equipment(
        EquipmentContext::default(),
        serde_json::from_str(
            r#"[{"items":["3118","3116","6653"],"win":0.5,"games":200,"pick":0.2}]"#,
        )?,
        Map::new(),
        Map::new(),
        serde_json::from_str(
            r#"{"3081":{"items":[{"item":"4646","games":100,"wins":60,"control":{"games":200,"wins":100},"low_sample":false}]}}"#,
        )?,
    )?;
    assert_eq!(rows[1].lift, Some(10.));
    assert_eq!(rows[1].baseline_lift, None);
    assert_eq!(rows[0].ids, [3118, 3116, 6653]);
    let mut m = crate::sample();
    m.champions[0].spells = pairs;
    m.bands.insert("high".into(), m.champions.clone());
    let copy: MetaSnapshot = serde_json::from_str(&serde_json::to_string(&m)?)?;
    assert_eq!(copy.bands["high"][0].spells[0].games, 32);
    Ok(())
}

#[test]
#[ignore]
fn formulas_live() -> Result<()> {
    let m = sync_cdragon_dictionary()?;
    validate_examples(&m)?;
    for (id, name, marker) in [
        (3048, "弹跳蜜蜂", "10/40/163"),
        (226672, "海妖杀手", "150~200"),
        (226696, "公理圆弧", "20%"),
        (27, "大地苏醒", "20/30/40% 法术强度"),
        (1027, "大地苏醒", "额外攻击力"),
        (6672, "海妖杀手", "随等级成长"),
        (6696, "公理圆弧", "× 穿甲"),
    ] {
        let a = m
            .assets
            .iter()
            .find(|a| a.id == id && a.name == name)
            .ok_or(name)?;
        println!("{name} [{id}] {}", a.description);
        assert!(a.description.contains(marker));
        let d = &a.description;
        match id {
            3048 => assert!(d.contains("+30攻击力") && d.contains("60%原伤害")),
            6672 | 226672 => {
                for k in ["150~200", "9级起每级 +5", "1.75", "最高 +75%", "120~160"] {
                    assert!(d.contains(k));
                }
                assert_eq!(d.contains("海克斯大乱斗"), id == 6672);
                assert_eq!(d.contains("斗魂竞技场"), id == 226672);
            }
            226696 => assert!(!d.contains("返还")),
            6696 => assert!(d.contains("3秒") && d.contains("10% + 0.25% × 穿甲")),
            27 => assert!(d.contains("140~300") && d.contains("80/100/120%")),
            1027 => assert!(d.contains("90~250") && d.contains("60% 法术强度 + 125%")),
            _ => unreachable!(),
        }
    }
    Ok(())
}

#[test]
fn provenance_and_legacy() -> Result<()> {
    let mut meta = serde_json::json!({"patch":"16.24","components":{"core":{"patch":"16.24","default_band":"high","all_fallback_heroes":["999"]}}});
    let source = core_source(&meta, "16.24").unwrap();
    assert_eq!(source.band(999).as_deref(), Some("all"));
    assert_eq!(source.band(6).as_deref(), Some("high"));
    assert!(core_source(&meta, "16.23").is_none());
    meta["components"]["core"]["all_fallback_heroes"] = serde_json::Value::Null;
    assert!(core_source(&meta, "16.24").is_none());
    let old: Recommendation = serde_json::from_str(
        r#"{"group":"核心三件套","ids":[1,2,3],"games":20,"win_rate":50,"low_sample":false}"#,
    )?;
    assert_eq!(
        (old.core_band, old.ordered, old.baseline_lift),
        (None, None, None)
    );
    Ok(())
}

#[test]
fn independent_samples() -> Result<()> {
    let rows = equipment(
        EquipmentContext {
            core_band: Some("all".into()),
            holdings: Some(100),
            recommended: Some(50),
        },
        serde_json::from_str(
            r#"[{"items":["1","2","3"],"games":10,"win":0.5,"pick":0.2,"ordered":true},{"items":["1","2","4"],"games":20,"win":0.4,"pick":0.4}]"#,
        )?,
        serde_json::from_str(r#"{"4":{"games":10,"win_rate":0.5,"low_sample":true}}"#)?,
        serde_json::from_str(r#"{"3020":{"games":10,"win_rate":0.5,"low_sample":false}}"#)?,
        serde_json::from_str(
            r#"{"3081":{"baseline":{"games":100,"wins":55},"items":[{"item":"4646","games":10,"wins":6,"control":{"games":50,"wins":25},"low_sample":false}]}}"#,
        )?,
    )?;
    assert_eq!(
        (rows[0].games, rows[0].ordered, rows[0].core_band.as_deref()),
        (10, Some(true), Some("all"))
    );
    assert_eq!((rows[2].lift, rows[2].baseline_lift), (Some(10.), Some(5.)));
    assert_eq!(
        (rows[3].pick_rate, rows[4].pick_rate),
        (Some(10.), Some(20.))
    );
    assert!(rows[4].low_sample && rows[4].core_band.is_none());
    let m = assemble(
        "16.24".into(),
        serde_json::from_str(
            r#"{"1":{"games":110872,"rank":60,"win_rate":0.507197,"pick_rate":0.002308}}"#,
        )?,
        serde_json::from_str(r#"{"1002":{"name":"尖端发明家","rarity":"gold"}}"#)?,
        serde_json::from_str(
            r#"{"1":{"1002":{"games":994,"win_rate":0.458753,"low_sample":true},"2":{"games":4000,"win_rate":0.4,"low_sample":false},"3":{"games":5000,"win_rate":0.42,"low_sample":false}}}"#,
        )?,
    )?;
    let h = &m.champions[0];
    assert_eq!(
        h.recommended_augments().map(|a| a.id).collect::<Vec<_>>(),
        [3, 2]
    );
    assert!(h.combos.is_empty() && h.balance.is_empty() && h.build.is_empty());
    assert!((h.augment_hold_pct(1002).unwrap() - 0.89653).abs() < 0.0001);
    assert!(h.augment_hold_pct(999).is_none());
    Ok(())
}

#[test]
fn sparse_spells_require_one_matching_hero() -> Result<()> {
    let mut rows = crate::sample().champions;
    for payload in [
        "{}",
        r#"{"1":{}}"#,
        r#"{"999999":{"4+32":{"games":1,"win_rate":0.5,"low_sample":false}}}"#,
    ] {
        assert!(apply_spells(&mut rows, serde_json::from_str(payload)?).is_err());
    }
    let pairs = serde_json::from_str(r#"{"4+32":{"games":1,"win_rate":0.5,"low_sample":false}}"#)?;
    let id = rows[0].id;
    apply_spells(&mut rows, Map::from([(id, pairs)]))?;
    assert!(rows[1].spells.is_empty());
    Ok(())
}

#[test]
fn empty_equipment_feeds() -> Result<()> {
    let heroes = crate::sample().champions;
    let id = heroes[0].id;
    let builds = Map::from([(
        id,
        serde_json::from_str(
            r#"[{"items":["3118","3116","6653"],"games":1729,"ordered":true,"pick":0.03,"win":0.55}]"#,
        )?,
    )]);
    let items = Map::from([(
        id,
        serde_json::from_str(r#"{"3118":{"games":1,"win_rate":0.5,"low_sample":false}}"#)?,
    )]);
    let custom = Map::from([(
        id,
        serde_json::from_str(
            r#"{"3081":{"items":[{"item":"4646","games":10,"wins":6,"low_sample":false}]}}"#,
        )?,
    )]);
    check_equipment(&heroes, &builds, &items, &items, &custom)?;
    assert!(check_equipment(&heroes, &Map::new(), &items, &items, &custom).is_err());
    assert!(check_equipment(&heroes, &builds, &Map::new(), &items, &custom).is_err());
    assert!(check_equipment(&heroes, &builds, &items, &Map::new(), &custom).is_err());
    assert!(check_equipment(&heroes, &builds, &items, &items, &Map::new()).is_err());
    Ok(())
}
