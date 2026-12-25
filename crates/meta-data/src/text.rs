use regex::{Captures, Regex};
use serde_json::Value;
use std::sync::LazyLock;

fn bin_key(key: &str) -> String {
    let id = key.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b.to_ascii_lowercase())).wrapping_mul(16777619)
    });
    format!("{{{id:08x}}}")
}

pub fn resolve(raw: &str, values: &Value) -> String {
    static VAR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"@([^@*]+)(?:\*(-?[0-9.]+))?@").unwrap());
    static UNKNOWN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@[^@]+@").unwrap());
    let resolved = VAR.replace_all(raw, |c: &Captures| {
        let key = c[1].rsplit(':').next().unwrap_or_default();
        match key.to_ascii_lowercase().as_str() {
            "spell1keybind" => return "Q".into(),
            "spell2keybind" => return "W".into(),
            "spell3keybind" => return "E".into(),
            "spell4keybind" => return "R".into(),
            "rangeincrease"
                if values["MeleeRangeIncrease"].is_array()
                    && values["RangedRangeIncrease"].is_array() =>
            {
                return resolve(
                    "近战 @MeleeRangeIncrease@ / 远程 @RangedRangeIncrease@",
                    values,
                );
            }
            _ => {}
        }
        // CommunityDragon encodes unnamed BIN fields with lowercase FNV-1a identifiers.
        let Some(v) = equipment::lookup(values, key) else {
            return "待确认".to_owned();
        };
        if let Some(s) = v.as_str() {
            return s.to_owned();
        }
        let factor = c
            .get(2)
            .and_then(|s| s.as_str().parse::<f64>().ok())
            .unwrap_or(1.);
        let mut nums: Vec<_> = v
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(v))
            .iter()
            .filter_map(Value::as_f64)
            .map(|n| {
                format!("{:.4}", n * factor)
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned()
            })
            .collect();
        nums.dedup();
        if nums.is_empty() {
            "待确认".into()
        } else {
            nums.join("/")
        }
    });
    UNKNOWN.replace_all(&resolved, "待确认").into_owned()
}
pub fn label(r: Option<&str>) -> &'static str {
    match r {
        Some("gold") => "黄金",
        Some("prismatic") => "棱彩",
        Some("silver") => "白银",
        _ => "特殊",
    }
}
pub fn texts(raw: &str, prefix: &str) -> (String, String) {
    static BR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>|</stats>").unwrap());
    let lines = |s: &str| {
        BR.replace_all(s, "\n")
            .lines()
            .map(crate::sync::clean)
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
    };
    let description = lines(raw).join("\n");
    let stats = raw
        .split_once("<stats>")
        .and_then(|(_, r)| r.split_once("</stats>"))
        .map(|(s, _)| lines(s).join(" · "))
        .unwrap_or_default();
    let effect = if stats.is_empty() {
        description.split(['。', '\n', '！']).next().unwrap_or("")
    } else {
        &stats
    };
    let short = if effect.chars().count() > 32 {
        format!("{}…", effect.chars().take(32).collect::<String>())
    } else {
        effect.to_string()
    };
    let summary = if short.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix} · {short}")
    };
    (summary, description)
}
#[test]
fn numeric() {
    assert_eq!(
        resolve(
            "@Var@ @var*100@% @Var*100.0@% @Time@秒",
            &serde_json::json!({"Var":[0.25,0.25],"Time":3})
        ),
        "0.25 25% 25% 3秒"
    );
}
#[test]
fn item() {
    let (s, d) = texts(
        "<stats><attention>70</attention>攻击力<br>25%暴击</stats><passive>额外150伤害</passive><br><active>3秒</active>",
        "3000 金币",
    );
    assert_eq!(s, "3000 金币 · 70攻击力 · 25%暴击");
    assert_ne!(s, d);
    assert!(d.ends_with("额外150伤害\n3秒"));
}

pub(crate) fn spell_values(data: &Value, augment: &Value, values: &mut Value) {
    if let Some(q) = augment["QuestData"]["Quest"].as_str() {
        let quest = data
            .get(q)
            .or_else(|| {
                data.as_object()?
                    .iter()
                    .find(|(path, row)| row["Milestones"].is_array() && bin_key(path) == q)
                    .map(|(_, v)| v)
            })
            .unwrap_or(&Value::Null);
        let milestones: Option<Vec<_>> = quest["Milestones"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| m["{7fec0982}"].as_i64())
            .collect();
        if let Some(milestones) = milestones
            && !milestones.is_empty()
            && values["QuestRequirement"].is_null()
        {
            values["QuestRequirement"] = serde_json::json!(milestones);
            values["QuestTemplates"] = Value::Array(
                quest["Milestones"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| m["MilestoneDescriptionTra"].clone())
                    .collect(),
            );
        }
    }
    for key in std::iter::once(&augment["RootSpell"])
        .chain(augment["AdditionalSpells"].as_array().into_iter().flatten())
    {
        let Some(key) = key.as_str() else { continue };
        let spell = &data[key]["mSpell"];
        for row in spell["DataValues"]
            .as_array()
            .or_else(|| spell["mDataValues"].as_array())
            .into_iter()
            .flatten()
        {
            if let (Some(name), Some(nums)) = (row["name"].as_str(), row["values"].as_array()) {
                if !nums.is_empty() && values[name].is_null() {
                    values[name] = Value::Array(nums.clone());
                }
            }
        }

        expand(&spell["mSpellCalculations"], values);
    }
}

fn constant(part: &Value, values: &Value) -> Option<f64> {
    match part["__type"].as_str()? {
        "NumberCalculationPart" => part["mNumber"].as_f64(),
        "NamedDataValueCalculationPart" => {
            let v = equipment::lookup(values, part["mDataValue"].as_str()?)?;
            if let Some(a) = v.as_array() {
                let first = a.first()?;
                a.iter()
                    .all(|x| x == first)
                    .then(|| first.as_f64())
                    .flatten()
            } else {
                v.as_f64()
            }
        }
        _ => None,
    }
}

fn static_calculation(calc: &Value, values: &Value) -> Option<Value> {
    if !matches!(calc["__type"].as_str()?, "GameCalculation" | "{e9a3c91d}") {
        return None;
    }
    let [part] = calc["mFormulaParts"].as_array()?.as_slice() else {
        return None;
    };
    let mult = if calc["mMultiplier"].is_null() {
        1.
    } else {
        constant(&calc["mMultiplier"], values)?
    };
    let percent = calc["mDisplayAsPercent"] == true;
    let display = |v: f64| {
        let x = v * mult * if percent { 100. } else { 1. };
        format!(
            "{}{}",
            format!("{x:.2}")
                .trim_end_matches('0')
                .trim_end_matches('.'),
            if percent { "%" } else { "" }
        )
    };
    if !calc["mRangedMultiplier"].is_null() {
        let base = constant(part, values)?;
        let ranged = base * constant(&calc["mRangedMultiplier"], values)?;
        return Some(Value::String(format!(
            "近战 {} / 远程 {}",
            display(base),
            display(ranged)
        )));
    }
    match part["__type"].as_str()? {
        "ByCharLevelInterpolationCalculationPart" if part["mStartValue"] == part["mEndValue"] => {
            Some(Value::String(display(part["mStartValue"].as_f64()?)))
        }
        "ByCharLevelInterpolationCalculationPart" => Some(Value::String(format!(
            "{}～{}（随等级）",
            display(part["mStartValue"].as_f64()?),
            display(part["mEndValue"].as_f64()?)
        ))),
        "ByCharLevelBreakpointsCalculationPart"
            if part["mLevel1Value"].is_number() && part["mInitialBonusPerLevel"].is_null() =>
        {
            let [point] = part["mBreakpoints"].as_array()?.as_slice() else {
                return None;
            };
            if point.as_object()?.len() != 3 {
                return None;
            }
            let start = part["mLevel1Value"].as_f64()?;
            Some(Value::String(format!(
                "{}（{}级起 {}）",
                display(start),
                point["mLevel"].as_i64()?,
                display(start + point["mAdditionalBonusAtThisLevel"].as_f64()?)
            )))
        }
        _ => {
            let v = constant(part, values)?;
            Some(if percent {
                Value::String(display(v))
            } else {
                Value::from(v * mult)
            })
        }
    }
}

#[test]
fn augment_level_terms_and_flat_penetration() {
    let mut values = serde_json::json!({"BaseDamage":[60,60,180,270],"PerLevelDamage":[5],"FlatPenConversion":[1.5]});
    expand(
        &serde_json::json!({
        "Damage":{"__type":"GameCalculation","mFormulaParts":[{"__type":"{b22609db}","{91d404a5}":"BaseDamage","{b2cd0eb0}":"PerLevelDamage"},{"__type":"StatByCoefficientCalculationPart","mStat":2,"mStatFormula":2,"mCoefficient":0.8}]},
        "Speed":{"__type":"GameCalculation","mFormulaParts":[{"__type":"StatByNamedDataValueCalculationPart","mStat":22,"mDataValue":"FlatPenConversion"}]}
        }),
        &mut values,
    );
    assert_eq!(
        resolve("@Damage@", &values),
        "（基础60/180/270，每级增加5，起算等级待确认） + 80% 额外攻击力"
    );
    assert_eq!(resolve("@Speed@", &values), "1.5 × 固定法术穿透");
}

#[test]
fn bouncing_bees() {
    let mut values = Value::Null;
    spell_values(
        &serde_json::json!({"bee":{"mSpell":{"DataValues":[{"name":"ADPerMilestone","values":[30.0,30.0,30.0,30.0,30.0,30.0,30.0]}]}}}),
        &serde_json::json!({"RootSpell":"bee"}),
        &mut values,
    );
    assert_eq!(
        resolve("每任务等级获得+@ADPerMilestone@攻击力", &values),
        "每任务等级获得+30攻击力"
    );
}

/// Older snapshots contain plain text with one base stat per line.
pub fn bonuses(desc: &str, item: bool) -> (Vec<String>, &str) {
    static STAT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([+＋−-]?\d+(?:\.\d+)?[%％]?)\s*([\p{Han}· ]{1,18})$").unwrap()
    });
    static AUG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[+＋−-]?\d+(?:\.\d+)?(?:/\d+(?:\.\d+)?)*[%％]?(?:额外)?(?:基础生命回复|基础法力回复|攻击速度|移动速度|攻击力|法术强度|技能急速|装备急速|生命值|暴击几率|暴击伤害|魔法抗性|护甲穿透|法术穿透|护甲|全能吸血|伤害增幅|治疗和护盾强度|伤害|秒|层)?").unwrap()
    });
    let mut chips = vec![];
    let mut body = desc;
    if item {
        for line in desc.lines() {
            let Some(c) = STAT.captures(line.trim()) else {
                break;
            };
            let n = &c[1];
            let sign = if n.starts_with(|c: char| c.is_ascii_digit()) {
                "+"
            } else {
                ""
            };
            chips.push(format!("{sign}{n} {}", &c[2]));
            body = body[line.len()..].trim_start_matches(['\r', '\n']);
        }
    } else {
        for m in AUG.find_iter(desc) {
            let value = m.as_str().to_string();
            if !chips.contains(&value) {
                chips.push(value);
            }
        }
    }
    (chips, body)
}
#[test]
fn equipment_bonus_numbers() {
    let (_, d) = texts(
        "<stats><attention>+70</attention>攻击力<br><attention>25%</attention>暴击几率<br>15技能急速<br>400生命值</stats><passive>被动：提高10%伤害</passive>",
        "",
    );
    let (chips, body) = bonuses(&d, true);
    assert_eq!(
        chips,
        ["+70 攻击力", "+25% 暴击几率", "+15 技能急速", "+400 生命值"]
    );
    assert_eq!(body, "被动：提高10%伤害");
    assert_eq!(bonuses("获得15/20%攻击速度。", false).0, ["15/20%攻击速度"]);
}

fn fmt_num(x: f64) -> String {
    format!("{x:.4}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}
fn part(p: &Value, v: &Value, scale: f64, item: bool) -> Option<String> {
    let n = |k: &str| p[k].as_f64();
    let f = |x: f64| fmt_num(x * scale);
    match p["__type"].as_str()? {
        "ByCharLevelInterpolationCalculationPart" => Some(format!(
            "{}~{}（随等级成长）",
            f(n("mStartValue").unwrap_or_default()),
            f(n("mEndValue")?)
        )),
        "ByCharLevelBreakpointsCalculationPart" => {
            let mut x = n("mLevel1Value")?;
            let start = f(x);
            let mut step = n("mInitialBonusPerLevel").unwrap_or_default();
            for level in 2..=18 {
                for b in p["mBreakpoints"].as_array().into_iter().flatten() {
                    if b["mLevel"] == level {
                        x += b["mAdditionalBonusAtThisLevel"]
                            .as_f64()
                            .unwrap_or_default();
                        step += b["mBonusPerLevelAtAndAfter"].as_f64().unwrap_or_default()
                    }
                }
                x += step
            }
            Some(format!("{start}~{}（随等级成长）", f(x)))
        }
        "{b22609db}" if !item => {
            // Named base and increment are available, but the level offset isn't.
            let read = |field: &str| {
                let key = p[field].as_str()?;
                Some(resolve(&format!("@{key}*{scale}@"), v))
            };
            Some(format!(
                "（基础{}，每级增加{}，起算等级待确认）",
                read("{91d404a5}")?,
                read("{b2cd0eb0}")?
            ))
        }
        "{ee18a47b}" if !item => {
            let endpoint = |k: &str| Some(resolve(&format!("@{}*{scale}@", p[k].as_str()?), v));
            Some(format!(
                "{}~{}（随等级成长）",
                endpoint("StartDataValue")?,
                endpoint("EndDataValue")?
            ))
        }
        "BuffCounterByCoefficientCalculationPart" if !item => {
            Some(format!("{} × 局内层数", f(n("mCoefficient")?)))
        }
        "BuffCounterByNamedDataValueCalculationPart" if !item => Some(format!(
            "{} × 局内层数",
            resolve(&format!("@{}*{scale}@", p["mDataValue"].as_str()?), v)
        )),
        "AbilityResourceByCoefficientCalculationPart" if !item => Some(format!(
            "{}% 法力值",
            fmt_num(n("mCoefficient")? * 100. * scale)
        )),
        "ProductOfSubPartsCalculationPart" => Some(format!(
            "（{} × {}）",
            part(&p["mPart1"], v, scale, item)?,
            part(&p["mPart2"], v, 1., item)?
        )),
        "SumOfSubPartsCalculationPart" => {
            Some(format!("（{}）", parts(&p["mSubparts"], v, scale, item)?))
        }
        "StatByCoefficientCalculationPart"
        | "StatBySubPartCalculationPart"
        | "StatByNamedDataValueCalculationPart" => {
            let stat = match p["mStat"].as_i64().unwrap_or(0) {
                0 => "法术强度",
                1 => "护甲",
                2 => "攻击力",
                4 => "攻速",
                6 => "魔抗",
                7 => "移动速度",
                8 => "暴击几率",
                9 if !item && n("mCoefficient") == Some(1.) => {
                    return Some("局内暴击伤害倍率".into());
                }
                9 if !item => "暴击伤害",
                15 if !item => "已损失生命值",
                id @ (22 | 23) if !item && p["mDataValue"].is_string() => {
                    let key = p["mDataValue"].as_str()?;
                    let stat = match (id, key) {
                        (22, "FlatPenConversion") => "固定法术穿透",
                        (23, "PercentPenConversion") => "百分比穿透（属性含义及单位待确认）",
                        _ => return None,
                    };
                    return Some(format!(
                        "{} × {stat}",
                        resolve(&format!("@{key}*{scale}@"), v)
                    ));
                }
                22 if !item => {
                    return Some(format!(
                        "{} × 属性（编号22，含义待确认）",
                        f(n("mCoefficient")?)
                    ));
                }
                34 => "治疗和护盾强度",
                11 => "技能急速",
                12 => "生命值",
                13 if item => "当前生命值",
                29 => "穿甲",
                _ => return None,
            };
            let prefix = match p["mStatFormula"].as_i64() {
                Some(2) => "额外",
                Some(1) => "基础",
                _ if item && stat == "攻击力" => "总",
                _ if stat == "生命值" => "最大",
                _ => "",
            };
            let lethality = p["mStat"] == 29;
            // A percentage point contributes 0.01 of a fractional stat.
            // Leave the enclosing calculation's display scale intact.
            let fractional =
                matches!(p["mStat"].as_i64(), Some(8 | 34)) || (!item && p["mStat"] == 9);
            let factor = scale
                * if fractional {
                    0.01
                } else if lethality || (!item && scale == 100.) {
                    1.
                } else {
                    100.
                };
            let amount = if let Some(c) = n("mCoefficient") {
                fmt_num(c * factor)
            } else if let Some(key) = p["mDataValue"].as_str() {
                resolve(&format!("@{key}*{factor}@"), v)
            } else {
                part(
                    p.get("mSubpart").or_else(|| p.get("mSubPart"))?,
                    v,
                    factor,
                    item,
                )?
            };
            if fractional {
                let unit = if !item && scale == 100. {
                    "个百分点"
                } else {
                    ""
                };
                return Some(format!("每1%{prefix}{stat}提供{amount}{unit}"));
            }
            if lethality {
                return Some(format!("{amount} × {stat}"));
            }
            if !item && scale == 100. {
                return Some(format!("每点{prefix}{stat}提供{amount}个百分点"));
            }
            Some(format!("{amount}% {prefix}{stat}"))
        }
        "NamedDataValueCalculationPart" if !item => Some(resolve(
            &format!("@{}*{scale}@", p["mDataValue"].as_str()?),
            v,
        )),
        _ => constant(p, v).map(f),
    }
}
fn parts(a: &Value, v: &Value, s: f64, item: bool) -> Option<String> {
    Some(
        a.as_array()?
            .iter()
            .map(|p| part(p, v, s, item))
            .collect::<Option<Vec<_>>>()?
            .join(" + "),
    )
}
pub(crate) fn expand(calcs: &Value, v: &mut Value) {
    for (key, c) in calcs.as_object().into_iter().flatten() {
        if !v[key].is_null() {
            continue;
        }
        if let Some(n) =
            static_calculation(c, v).filter(|n| n.is_number() || c["mDisplayAsPercent"] == true)
        {
            v[key] = n;
            continue;
        }
        let base = c["mModifiedGameCalculation"]
            .as_str()
            .map_or(c, |k| equipment::lookup(calcs, k).unwrap_or(&Value::Null));
        let scale = if base["mDisplayAsPercent"] == true {
            100.
        } else {
            1.
        };
        if base["mFormulaParts"][0]["__type"] == "{2b25a73a}"
            && base["mFormulaParts"][0]["DataValue"] == "ManaPercentDamagePercent"
        {
            let rate = resolve("@ManaPercentDamagePercent*100@%", v);
            if let Some(m) = constant(&base["mRangedMultiplier"], v) {
                v[key] = format!(
                    "近战 {rate} / 远程 {rate} × {}（法力值计算基数待确认）",
                    fmt_num(m)
                )
                .into();
            }
            continue;
        }
        let folded = constant(&c["mMultiplier"], v).filter(|_| scale == 100.);
        let Some(mut formula) = parts(
            &base["mFormulaParts"],
            v,
            scale * folded.unwrap_or(1.),
            false,
        ) else {
            continue;
        };
        if scale == 100. {
            formula = format!("（{formula}）%");
        }
        if folded.is_none() && !c["mMultiplier"].is_null() {
            let linked = c["mMultiplier"]["mSpellCalculationKey"]
                .as_str()
                .and_then(|name| equipment::lookup(calcs, name))
                .and_then(|calc| {
                    let [p] = calc["mFormulaParts"].as_array()?.as_slice() else {
                        return None;
                    };
                    constant(p, v).map(fmt_num)
                });
            let Some(m) = linked.or_else(|| part(&c["mMultiplier"], v, 1., false)) else {
                continue;
            };
            formula = format!("（{formula}） × {m}")
        }
        if let Some(m) = constant(&base["mRangedMultiplier"], v).filter(|x| *x != 1.) {
            formula.push_str(&format!("（远程 × {}）", fmt_num(m)))
        }
        v[key] = formula.into();
    }
}
mod equipment;
pub(crate) fn item_tip(item: &Value, tip: &str) -> String {
    let template = equipment::macros(tip);
    let tip = template.as_str();
    let mut v = equipment::values(item, "");
    // Use the referenced calculation, never unused ratios or cooldown fields.
    let calc = &item["mItemCalculations"];
    let damage = &calc["DamageAmount"];
    if tip.contains("@DamageAmount@")
        && tip.contains("@MaximumDamage@")
        && calc["MaximumDamage"]["mModifiedGameCalculation"] == "DamageAmount"
        && let Some([p]) = damage["mFormulaParts"].as_array().map(Vec::as_slice)
        && p["__type"] == "ByCharLevelBreakpointsCalculationPart"
        && p["mInitialBonusPerLevel"].is_null()
        && let Some([b]) = p["mBreakpoints"].as_array().map(Vec::as_slice)
        && b["mAdditionalBonusAtThisLevel"].is_null()
        && let Some(level @ 2..=18) = b["mLevel"].as_i64()
        && let Some(step) = b["mBonusPerLevelAtAndAfter"].as_f64()
        && let Some(start) = p["mLevel1Value"].as_f64()
        && let Some(max) = constant(&calc["MaximumDamage"]["mMultiplier"], &v)
        && let Some(ranged) = constant(&damage["mRangedMultiplier"], &v)
        && let Some(key) = damage["mRangedMultiplier"]["mDataValue"].as_str()
    {
        let end = start + (19 - level) as f64 * step;
        let range = |m: f64| format!("{}~{}", fmt_num(start * m), fmt_num(end * m));
        let mut modes = format!(
            "默认近战 × 1，远程 × {}（{}）",
            fmt_num(ranged),
            range(ranged)
        );
        for (mode, label) in [("ARAM", "大乱斗"), ("Kiwi", "海克斯大乱斗")] {
            if let Some(m) = item["DataValuesModeOverride"][mode]["DataValues"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|r| r["mName"] == key)
                .and_then(|r| r["mValue"].as_f64())
            {
                modes.push_str(&format!("<br>{label}：近战 × 1，远程 × {}", fmt_num(m)));
            }
        }
        v["DamageAmount"] = format!("{} ", range(1.)).into();
        v["MaximumDamage"] = format!(
            "基础伤害的 {} 倍（最高 +{}%）",
            fmt_num(max),
            fmt_num((max - 1.) * 100.)
        )
        .into();
        return format!(
            "{}<br>额外物理伤害 = 等级基础值 × 远近战倍率 × 已损生命倍率<br>随等级成长：1~{}级 {}，{}级起每级 +{}，18级 {}<br>{modes}",
            resolve(tip, &v).replace("{{ Item_Keyword_OnHit }}", "（攻击特效）"),
            level - 1,
            fmt_num(start),
            level,
            fmt_num(step),
            fmt_num(end)
        );
    }
    // Some tooltips supply the unit for both terms of a linear refund.
    let mut template = std::borrow::Cow::Borrowed(tip);
    for (key, c) in calc.as_object().into_iter().flatten() {
        if let Some([base, stat]) = c["mFormulaParts"].as_array().map(Vec::as_slice)
            && stat["mStat"] == 29
            && stat["__type"] == "StatByCoefficientCalculationPart"
            && c["mMultiplier"].is_null()
            && c["mRangedMultiplier"].is_null()
            && let Some(n) = constant(base, &v)
            && let Some(k) = stat["mCoefficient"].as_f64()
        {
            let token = format!("@{key}@%");
            if template.contains(&token) {
                let formula = format!("{}% + {}% × 穿甲", fmt_num(n), fmt_num(k));
                template = template.replace(&token, &formula).into();
            }
        }
    }
    equipment::render(item, &template, &v)
}
#[test]
fn growth() {
    let mut v = serde_json::json!({});
    expand(
        &serde_json::json!({"D":{"mFormulaParts":[{"__type":"ByCharLevelInterpolationCalculationPart","mStartValue":10,"mEndValue":20},{"__type":"StatByCoefficientCalculationPart","mCoefficient":0.5,"mStat":2,"mStatFormula":2}]}}),
        &mut v,
    );
    assert_eq!(v["D"], "10~20（随等级成长） + 50% 额外攻击力");
}
#[test]
fn nested_growth_and_multiplier() {
    let mut v = serde_json::json!({"ratio":0.02});
    expand(
        &serde_json::json!({"Damage":{"mFormulaParts":[
 {"__type":"ByCharLevelBreakpointsCalculationPart","mLevel1Value":30,"mInitialBonusPerLevel":2},
 {"__type":"StatBySubPartCalculationPart","mStat":12,"mStatFormula":2,"mSubpart":{"__type":"NamedDataValueCalculationPart","mDataValue":"ratio"}}]},
 "Max":{"mModifiedGameCalculation":"Damage","mMultiplier":{"__type":"NumberCalculationPart","mNumber":2}}}),
        &mut v,
    );
    assert_eq!(v["Max"], "（30~64（随等级成长） + 2% 额外生命值） × 2");
}

#[test]
fn lethality_units_3179_and_6696() {
    let item = serde_json::json!({
        "mDataValues":[{"mName":"UltimateRefundBase","mValue":10}],
        "mItemCalculations":{
            "ProcDamage":{"mFormulaParts":[
                {"__type":"NumberCalculationPart","mNumber":50},
                {"__type":"StatByCoefficientCalculationPart","mStat":29,"mCoefficient":1.5}]},
            "UltimateRefund":{"mFormulaParts":[
                {"__type":"NamedDataValueCalculationPart","mDataValue":"UltimateRefundBase"},
                {"__type":"StatByCoefficientCalculationPart","mStat":29,"mCoefficient":0.25}]}
        }
    });
    assert_eq!(
        item_tip(&item, "@ProcDamage@真实伤害"),
        "50 + 1.5 × 穿甲真实伤害"
    );
    assert_eq!(
        item_tip(&item, "@UltimateRefund@%的终极技能总冷却时间"),
        "10% + 0.25% × 穿甲的终极技能总冷却时间"
    );
}

#[test]
fn kraken_6672() {
    let item = serde_json::json!({
        "mDataValues":[{"mName":"MaxAmpNumber","mValue":1.75},{"mName":"RangedDamageMultiplier","mValue":0.8}],
        "mItemCalculations":{
            "DamageAmount":{"mFormulaParts":[{"__type":"ByCharLevelBreakpointsCalculationPart",
                "mLevel1Value":150,"mBreakpoints":[{"mLevel":9,"mBonusPerLevelAtAndAfter":5}]}],
                "mRangedMultiplier":{"__type":"NamedDataValueCalculationPart","mDataValue":"RangedDamageMultiplier"}},
            "MaximumDamage":{"mModifiedGameCalculation":"DamageAmount",
                "mMultiplier":{"__type":"NamedDataValueCalculationPart","mDataValue":"MaxAmpNumber"}}
        },
        "DataValuesModeOverride":{
            "ARAM":{"DataValues":[{"mName":"RangedDamageMultiplier","mValue":1}]},
            "Kiwi":{"DataValues":[{"mName":"RangedDamageMultiplier","mValue":1}]}
        }
    });
    let tip = item_tip(
        &item,
        "每第三次攻击造成@DamageAmount@额外物理伤害，至多提升至@MaximumDamage@。",
    );
    assert_eq!(
        tip,
        concat!(
            "每第三次攻击造成150~200 额外物理伤害，至多提升至基础伤害的 1.75 倍（最高 +75%）。",
            "<br>额外物理伤害 = 等级基础值 × 远近战倍率 × 已损生命倍率",
            "<br>随等级成长：1~8级 150，9级起每级 +5，18级 200",
            "<br>默认近战 × 1，远程 × 0.8（120~160）",
            "<br>大乱斗：近战 × 1，远程 × 1",
            "<br>海克斯大乱斗：近战 × 1，远程 × 1"
        )
    );
}
