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

#[path = "network.rs"]
mod network;
pub use network::DataNetwork;
use network::{get, version};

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
#[derive(Deserialize, Default)]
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
            || !(2..=4).contains(&parts.len())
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
    download_dictionary(c, cd, build?, old)
}

fn download_dictionary(
    c: Client,
    cd: String,
    build: String,
    old: Option<&MetaSnapshot>,
) -> Result<MetaSnapshot> {
    let mut out = snapshot("cdragon", build)?;
    let (strings, english, arena, items, categories, formulas) = std::thread::scope(|scope| {
        let zh = scope
            .spawn(|| fetch::<Strings>(&c, &cd, "game/zh_cn/data/menu/en_us/lol.stringtable.json"));
        let en = scope.spawn(|| {
            optional(fetch::<Strings>(
                &c,
                &cd,
                "game/en_us/data/menu/en_us/lol.stringtable.json",
            ))
        });
        let arena = scope.spawn(|| {
            optional(fetch::<serde_json::Value>(
                &c,
                &cd,
                "cdragon/arena/zh_cn.json",
            ))
        });
        let items = scope.spawn(|| fetch::<serde_json::Value>(&c, &cd, "game/items.cdtb.bin.json"));
        let categories = scope.spawn(|| {
            parallel(
                [
                    ("champion", "champion-summary"),
                    ("item", "items"),
                    ("spell", "summoner-spells"),
                    ("augment", "cherry-augments"),
                ],
                |(kind, file)| {
                    let path = format!("plugins/rcp-be-lol-game-data/global/zh_cn/v1/{file}.json");
                    (kind, optional(fetch::<Vec<Entry>>(&c, &cd, &path)))
                },
            )
        });
        let formulas = parallel(
            [
                "maps/modespecificdata/kiwi",
                "maps/modespecificdata/kiwi_jade",
                "maps/modespecificdata/cherry",
                "data/maps/shipping/map30/map30",
            ],
            |file| formula_sources(&c, &cd, file),
        );
        (
            zh.join().unwrap(),
            en.join().unwrap(),
            arena.join().unwrap(),
            items.join().unwrap(),
            categories.join().unwrap(),
            formulas,
        )
    });
    let strings = strings?;
    let items = items?;
    if english.entries.is_empty() {
        eprintln!("CDragon 英文模板缺失");
    }
    let arena = arena["augments"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if arena.is_empty() {
        eprintln!("CDragon 竞技场强化缺失");
    }
    let mut spells = BTreeMap::new();
    for sources in formulas {
        for (id, source) in sources {
            spells.entry(id).or_insert(source);
        }
    }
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
    let (cached_augments, prices) = if let Some(old) = old {
        let mut cached_augments = Map::new();
        let mut prices = Map::new();
        for a in &old.assets {
            if a.icon.starts_with("augment/")
                && let Some(rarity) = &a.rarity
            {
                cached_augments.insert(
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
        (cached_augments, prices)
    } else {
        (Map::new(), Map::new())
    };
    for (kind, rows) in categories {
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

                if let Some(a) = cached_augments.get(&x.id) {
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
                    x.description = source.render(&english.entries, &strings.entries)
                        .unwrap_or_default();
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
    if version(&c, &cd)? != out.patch_version {
        return Err("CDragon content-metadata.json 校验：同步期间版本变化".into());
    }
    isolate_categories(&mut out, old)?;
    Ok(out)
}

fn parallel<T: Send, U: Send, const N: usize>(
    input: [T; N],
    run: impl Fn(T) -> U + Sync,
) -> [U; N] {
    std::thread::scope(|scope| {
        let run = &run;
        input
            .map(|x| scope.spawn(move || run(x)))
            .map(|job| job.join().unwrap())
    })
}

fn fetch<T: DeserializeOwned>(c: &Client, cd: &str, path: &str) -> std::result::Result<T, String> {
    get(c, &format!("{cd}/{path}")).map_err(|e| format!("{path}：{e}"))
}

fn optional<T: Default>(result: std::result::Result<T, String>) -> T {
    result.unwrap_or_else(|e| {
        eprintln!("CDragon 加载失败：{e}");
        T::default()
    })
}

fn formula_sources(c: &Client, cd: &str, file: &str) -> BTreeMap<i64, augment::Source> {
    let mut sources = BTreeMap::new();
    let data = match network::optional_formula(c, &format!("{cd}/game/{file}.bin.json")) {
        Ok(Some(data)) if data.is_object() => data,
        Ok(_) => {
            eprintln!("CDragon {file}.bin.json 缺失或格式无效");
            return sources;
        }
        Err(error) => {
            eprintln!("CDragon {file}.bin.json 加载失败：{error}");
            return sources;
        }
    };
    for aug in data.as_object().unwrap().values() {
        if let Some(id) = aug["AugmentPlatformId"].as_i64() {
            sources
                .entry(id)
                .or_insert_with(|| augment::Source::new(&data, aug));
        }
    }
    sources
}

fn isolate_categories(out: &mut MetaSnapshot, old: Option<&MetaSnapshot>) -> Result<()> {
    let mut usable = false;
    for kind in ["champion/", "item/", "augment/", "spell/"] {
        if !category_valid(out, kind) {
            eprintln!("CDragon 字典校验：缺少有效条目 {kind}");
            out.assets.retain(|a| !a.icon.starts_with(kind));
            if let Some(previous) =
                old.filter(|m| m.patch_version == out.patch_version && category_valid(m, kind))
            {
                out.assets.extend(
                    previous
                        .assets
                        .iter()
                        .filter(|a| a.icon.starts_with(kind))
                        .cloned(),
                );
            }
        }
        usable |= kind != "spell/" && out.assets.iter().any(|a| a.icon.starts_with(kind));
    }
    if !usable {
        return Err("CDragon 字典缺少可用类别".into());
    }
    Ok(())
}

fn category_valid(out: &MetaSnapshot, kind: &str) -> bool {
    if kind == "spell/" {
        return out.assets.iter().any(|a| a.icon.starts_with(kind));
    }
    let mut total = 0;
    let mut usable = 0;
    for asset in out.assets.iter().filter(|a| a.icon.starts_with(kind)) {
        total += 1;
        let desc = asset.description.trim();
        if asset.id > 0
            && !asset.name.trim().is_empty()
            && !desc.is_empty()
            && !desc.contains("{{")
            && !desc.contains("}}")
            && !desc.contains('@')
        {
            usable += 1;
        }
    }
    // A few incomplete rows are tolerable, but a majority must be usable.
    usable * 2 > total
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
    assert!(!category_valid(&m,"augment/"));
    m.assets.push(Asset {
        id: 3048,
        name: "弹跳蜜蜂".into(),
        icon: "augment/test".into(),
        description: "每任务等级获得+待确认攻击力".into(),
        summary: String::new(),
        price: None,
        rarity: None,
    });
    let mut valid = m.clone();
    valid.assets[0].description = "Damage 待确认".into();
    let mut item = valid.assets[0].clone();
    item.icon = "item/test".into();
    valid.assets.push(item);
    assert!(category_valid(&valid, "item/"));
    valid.assets[1].description = "  ".into();
    assert!(!category_valid(&valid,"item/"));
    valid.assets[1].description = "Damage @Value@".into();
    assert!(!category_valid(&valid,"item/"));
    assert_eq!(
        validate_examples(&m).unwrap_err().to_string(),
        "公式数据不完整 augment 3048"
    );
}
#[derive(Deserialize, Clone)]
struct Augment {
    name: String,
    rarity: String,
}
type Map<T> = BTreeMap<i64, T>;

#[path = "kit.rs"]
mod kit;
pub use kit::{
    KitProgress, refresh_aramkit_meta, refresh_aramkit_with_progress, sync_aramkit_meta,
};
#[test]
fn markup() {
    assert_eq!(clean("<b>移动</b><br>@speed@{{value}}速度"), "移动 速度")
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
fn isolated_categories() {
    let zh = "中文".to_string();
    let mut out = MetaSnapshot::default();
    for kind in ["champion/", "item/", "augment/"] {
        out.assets.push(Asset {
            id: 1,
            icon: kind.into(),
            name: zh.clone(),
            description: "旧".into(),
            summary: String::new(),
            price: None,
            rarity: None,
        });
    }
    let old = out.clone();
    out.assets[0].description = "新".into();
    out.assets[1].description = "@invalid@".into();
    let mut cold = out.clone();
    isolate_categories(&mut cold, None).unwrap();
    assert_eq!(cold.assets.len(), 2);
    isolate_categories(&mut out, Some(&old)).unwrap();
    assert_eq!(out.assets.len(), 3);
    assert_eq!(out.assets[0].description, "新");
    assert_eq!(out.assets.last().unwrap().description, "旧");
}

#[test]
fn parallel_dictionary_without_english_or_arena() -> Result<()> {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let base = format!("http://{}", listener.local_addr()?);
    let server = std::thread::spawn(move || {
        // Hold the first response until a second request is in flight.
        let mut held = None;
        for i in 0..13 {
            let (mut socket, _) = listener.accept().unwrap();
            if i == 0 {
                held = Some(socket);
                continue;
            }
            for mut stream in std::iter::once(&mut socket).chain(held.take().as_mut()) {
                let mut reader = BufReader::new(&mut stream);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                for line in reader.lines() {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let (status, body) = if request.contains("/game/en_us/")
                    || request.contains("/arena/")
                {
                    (404, "{}")
                } else if request.contains("content-metadata") {
                    (200, r#"{"version":"16.1"}"#)
                } else if request.contains("stringtable") {
                    (200, r#"{"entries":{"kiwi_test_tooltip":"强化说明"}}"#)
                } else if request.contains("/plugins/") {
                    (
                        200,
                        r#"[{"id":1,"name":"中文","description":"中文说明","iconPath":"a","augmentNameId":"test"}]"#,
                    )
                } else {
                    (200, "{}")
                };
                write!(stream, "HTTP/1.1 {status} test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        }
    });
    let client = DataNetwork::Direct.client(Duration::from_secs(5))?;
    let out = download_dictionary(client, base, "16.1".into(), None)?;
    server.join().unwrap();
    for kind in ["champion/", "item/", "augment/"] {
        assert!(category_valid(&out, kind), "{kind}");
    }
    Ok(())
}
