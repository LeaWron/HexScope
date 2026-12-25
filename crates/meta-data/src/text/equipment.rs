use super::*;

pub(super) fn macros(raw: &str) -> String {
    static MAC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{\s*([^{}]+?)\s*\}\}").unwrap());
    let mut out = raw.to_owned();
    for _ in 0..8 {
        let next = MAC
            .replace_all(&out, |c: &Captures| {
                let k = c[1].to_ascii_lowercase();
                match k.as_str() {
                    "item_cooldown" => "（冷却时间 @Cooldown@ 秒）".into(),
                    "item_keyword_onhit" => "（攻击特效）".into(),
                    "item_melee_ranged_rules" => "近战和远程英雄的效果不同。".into(),
                    _ => {
                        let Some(tail) = k
                            .strip_prefix("item_melee_ranged_split")
                            .or_else(|| k.strip_prefix("item_range_mod_@champrange@"))
                        else {
                            return c[0].to_string();
                        };
                        if tail == "_perc" {
                            return "近战 @MeleeValue*100@% / 远程 @RangedValue*100@%".into();
                        }
                        let suffix = tail
                            .strip_prefix("_dynamic")
                            .unwrap_or(tail)
                            .trim_start_matches('_')
                            .to_ascii_uppercase();
                        format!(
                            "近战 @MeleeItemCalcValue{suffix}@ / 远程 @RangedItemCalcValue{suffix}@"
                        )
                    }
                }
            })
            .into_owned();
        if next == out {
            break;
        }
        out = next;
    }
    out
}

pub(super) fn lookup<'a>(obj: &'a Value, key: &str) -> Option<&'a Value> {
    obj.get(key).or_else(|| {
        let hash = bin_key(key);
        obj.as_object()?
            .iter()
            .find(|(k, _)| {
                k.eq_ignore_ascii_case(key)
                    || **k == hash
                    || (key.starts_with('{') && bin_key(k) == key)
            })
            .map(|(_, v)| v)
    })
}

pub(super) fn values(item: &Value, mode: &str) -> Value {
    let mut v = serde_json::json!({});
    for (key, val) in item.as_object().into_iter().flatten() {
        if val.is_number() && key.ends_with("Mod") && !key.starts_with('m') {
            v[key] = val.clone();
        } else if val.is_number() && key.starts_with('m') {
            v[&key[1..]] = val.clone();
        }
    }
    for (i, n) in item["mEffectAmount"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        for key in [format!("Effect{}Amount", i + 1), format!("Effect{}", i + 1)] {
            v[key] = n.clone();
        }
    }
    for rows in [
        &item["mDataValues"],
        &item["DataValuesModeOverride"][mode]["DataValues"],
    ] {
        for r in rows.as_array().into_iter().flatten() {
            if let Some(k) = r["mName"].as_str() {
                v[k] = r["mValue"].clone();
            }
        }
    }
    if v["Cooldown"].is_null() && v["SpellbladeCooldown"].is_number() {
        v["Cooldown"] = v["SpellbladeCooldown"].clone();
    }
    let calcs = &item["mItemCalculations"];
    let mut results = vec![];
    for (key, c) in calcs.as_object().into_iter().flatten() {
        results.push((key, formula(c, calcs, &v, 1., 0)));
    }
    for (key, val) in results {
        if val != "待确认" || v[key].is_null() {
            v[key] = val.into();
        }
    }
    // Legacy extended tooltips sometimes name the same effect differently.
    for (alias, key) in [
        ("DamageBlockCalc", "FlatDR"),
        ("BonusDamageCalc", "ProcDmg"),
        ("MeleeRangedSplit", "OnHitDamageCalc"),
        ("MeleeRangedSplitB", "ConeDamageCalc"),
        ("MovementSpeed", "PercentMovementSpeedMod"),
        ("SpeedBonus", "PercentMovementSpeedMod"),
        ("HealShieldPower", "PercentHealingAmountMod"),
    ] {
        if lookup(&v, alias).is_none()
            && let Some(value) = lookup(&v, key).cloned()
        {
            v[alias] = value;
        }
    }
    for (alias, a, b) in [
        (
            "MeleeRangeSplitRegen",
            "MaxRegenAmount",
            "MaxRangeRegenAmount",
        ),
        (
            "BuffDurationSplit",
            "BuffDurationMelee",
            "BuffDurationRange",
        ),
        (
            "PercentHPMeleeRangedSplit",
            "PercentCurrentHPMelee",
            "PercentCurrentHPRanged",
        ),
        (
            "LethalityBonusModMeleeRangedSplit",
            "LethalityBonusModMelee",
            "LethalityBonusModRanged",
        ),
        (
            "ShieldShredMeleeRangedSplit",
            "ShieldShred",
            "ShieldShredRange",
        ),
        (
            "ShieldWoundMeleeRangedSplit",
            "ShieldWounds",
            "ShieldWoundsRange",
        ),
    ] {
        if lookup(&v, alias).is_none() && v[a].is_number() && v[b].is_number() {
            v[alias] = resolve(&format!("近战 @{a}@ / 远程 @{b}@"), &v).into();
        }
    }
    v
}

fn term(p: &Value, calcs: &Value, v: &Value, s: f64, depth: u8) -> String {
    let sub = |p: &Value, m| term(p, calcs, v, m, depth + 1);
    if depth > 20 {
        return "待确认".into();
    }
    if let Some(key) = p["mSpellCalculationKey"].as_str() {
        return formula(
            lookup(calcs, key).unwrap_or(&Value::Null),
            calcs,
            v,
            s,
            depth + 1,
        );
    }
    let number = |n: Option<f64>| n.map(|x| fmt_num(x * s)).unwrap_or_else(|| "待确认".into());
    let data = || lookup(v, p["mDataValue"].as_str()?)?.as_f64();
    match p["__type"].as_str().unwrap_or_default() {
        "NamedDataValueCalculationPart" => number(data()),
        "EffectValueCalculationPart" => number(v[format!("Effect{}", p["mEffectIndex"])].as_f64()),
        kind if kind == "AbilityResourceByNamedDataValueCalculationPart"
            || kind == bin_key("AbilityResourceByNamedDataValueCalculationPart") =>
        {
            let Some(ratio) = p["DataValue"]
                .as_str()
                .or_else(|| p["mDataValue"].as_str())
                .and_then(|k| lookup(v, k))
                .and_then(Value::as_f64)
            else {
                return "待确认".into();
            };
            format!(
                "{}% {}法力值",
                fmt_num(ratio * s * 100.),
                if p["mStatFormula"] == 2 {
                    "额外"
                } else {
                    "最大"
                }
            )
        }
        "AbilityResourceByCoefficientCalculationPart" => format!(
            "{}% {}法力值",
            number(p["mCoefficient"].as_f64().map(|x| x * 100.)),
            if p["mStatFormula"] == 2 {
                "额外"
            } else {
                "最大"
            }
        ),
        "BuffCounterByCoefficientCalculationPart"
        | "BuffCounterByNamedDataValueCalculationPart" => format!(
            "{} × 层数",
            number(p["mCoefficient"].as_f64().or_else(data))
        ),
        "ByItemEpicnessCountCalculationPart" if p["epicness"] == 5 => {
            format!("{} × 传说装备数", number(p["Coefficient"].as_f64()))
        }
        "ProductOfSubPartsCalculationPart" => {
            format!("（{} × {}）", sub(&p["mPart1"], s), sub(&p["mPart2"], 1.))
        }
        "SumOfSubPartsCalculationPart" | "ClampSubPartsCalculationPart" => {
            let sum = p["mSubparts"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| sub(a, s))
                .collect::<Vec<_>>()
                .join(" + ");
            let mut out = format!("（{sum}）");
            for (k, label) in [("mFloor", "下限"), ("mCeiling", "上限")] {
                if let Some(n) = p[k].as_f64() {
                    out.push_str(&format!("（{label} {}）", number(Some(n))))
                }
            }
            out
        }
        _ => part(p, v, s, true).unwrap_or_else(|| "待确认".into()),
    }
}

fn formula(c: &Value, calcs: &Value, v: &Value, mut scale: f64, depth: u8) -> String {
    if depth > 12 {
        return "待确认".into();
    }
    let recurse = |key: &str, s| {
        formula(
            lookup(calcs, c[key].as_str().unwrap_or_default()).unwrap_or(&Value::Null),
            calcs,
            v,
            s,
            depth + 1,
        )
    };
    if c["mConditionalCalculationRequirements"]["__type"] == "IsRangedCastRequirement" {
        return format!(
            "近战 {} / 远程 {}",
            recurse("mDefaultGameCalculation", scale),
            recurse("mConditionalGameCalculation", scale)
        );
    }
    let mult = &c["mMultiplier"];
    let factor = constant(mult, v);
    scale *= factor.unwrap_or(1.);
    let percent = c["mDisplayAsPercent"] == true;
    if percent {
        scale *= 100.;
    }
    let one = |s| {
        let mut out = if c["mModifiedGameCalculation"].is_string() {
            recurse("mModifiedGameCalculation", s)
        } else if let Some(a) = c["mFormulaParts"].as_array().filter(|a| !a.is_empty()) {
            a.iter()
                .map(|p| term(p, calcs, v, s, depth))
                .collect::<Vec<_>>()
                .join(" + ")
        } else {
            return "待确认".into();
        };
        if !mult.is_null() && factor.is_none() {
            out = format!("（{out}） × （{}）", term(mult, calcs, v, 1., depth))
        }
        if percent {
            if out.contains(" × 穿甲") {
                out = out.replace(" + ", "% + ").replace(" × 穿甲", "% × 穿甲");
            } else if out.contains(" + ") || out.contains(" × ") {
                out = format!("（{out}）%");
            } else {
                out.push('%')
            }
        }
        out
    };
    match constant(&c["mRangedMultiplier"], v) {
        Some(m) if m != 1. => {
            let melee = one(scale);
            let mut ranged = one(scale * m);
            // Some BIN multipliers are rounded (e.g. 0.667). Prefer the
            // explicit ranged amount only when both endpoints corroborate it.
            if let (Ok(a), Ok(b), Some(x), Some(y)) = (
                melee.parse::<f64>(),
                ranged.parse::<f64>(),
                v["MeleeDamage"].as_f64(),
                v["RangedDamage"].as_f64(),
            ) && a == x
                && (b - y).abs() <= a.abs() * 0.0005
            {
                ranged = fmt_num(y);
            }
            format!("近战 {melee} / 远程 {ranged}")
        }
        _ => one(scale),
    }
}

pub(super) fn render(item: &Value, tip: &str, v: &Value) -> String {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"近战 @MeleeItemCalcValue[A-D]?@ / 远程 @RangedItemCalcValue[A-D]?@%?|@([^@*\s]+)(?:\*(-?[0-9.]+))?@%?").unwrap()
    });
    static INLINE_CD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(@(?:\w*cooldown|TimerDuration|OutOfCombatDuration)@)（冷却时间 @Cooldown@ 秒）",
        )
        .unwrap()
    });
    let mut tip = INLINE_CD.replace_all(tip, "冷却时间 $1 秒");
    // The tooltip supplies the percent sign: this coefficient is in
    // percentage points per bonus mana, unlike the separate flat heal.
    if tip.contains("@BonusHSPCalc@%")
        && let Some(calc) = lookup(&item["mItemCalculations"], "BonusHSPCalc")
        && calc["mDisplayAsPercent"] != true
        && calc["mMultiplier"].is_null()
        && calc["mRangedMultiplier"].is_null()
        && let Some([part]) = calc["mFormulaParts"].as_array().map(Vec::as_slice)
        && part["__type"] == "AbilityResourceByCoefficientCalculationPart"
        && part["mStatFormula"] == 2
        && let Some(rate) = part["mCoefficient"].as_f64().filter(|x| *x > 0.)
    {
        let mana = fmt_num(rate.recip());
        tip = tip
            .replace(
                "获得@BonusHSPCalc@%治疗和护盾强度",
                &format!("每 {mana} 额外法力值提供 1% 治疗和护盾强度"),
            )
            .replace(
                "Gain @BonusHSPCalc@% Heal and Shield Power",
                &format!("Gain 1% Heal and Shield Power per {mana} bonus Mana"),
            )
            .into();
    }
    // Both generated inventory variants use the regular bonus-health wording.
    // Never substitute a bonus-health threshold into a max-health difference.
    if item["itemID"] == 3036
        && v["MaxBonusHealth"].is_number()
        && v["MaxBonusDamagePercent"].is_number()
        && v["MaxHealthDifference"].is_null()
    {
        tip = tip.replace("against champions with greater max Health than you.<br><br><rules>Max damage increase reached when Health difference is greater than @MaxHealthDifference@.</rules>",
            "against champions based on their bonus Health. Maximum damage bonus reached at @MaxBonusHealth@ bonus Health.")
            .replace("对最大生命值高于你的敌方英雄至多造成@MaxBonusDamagePercent*100@%额外伤害。<br><br><rules>当最大生命值差异大于@MaxHealthDifference@时，即可达到最大伤害值提升。</rules>",
            "基于敌方英雄的额外生命值，对其至多造成@MaxBonusDamagePercent*100@%额外伤害。最大伤害加成在@MaxBonusHealth@额外生命值时达成。").into();
    }
    // Generated 3131 inventory uses a separate lethality stat and five active
    // slots. Only shift the old six-slot template when cooldown corroborates it.
    if item["itemID"] == 3131
        && tip.contains("@Effect6Amount@")
        && tip.contains("@Effect5Amount*100@")
        && v["LethalityAmount"].is_number()
        && v["Cooldown"].is_number()
        && v["Cooldown"] == v["Effect5Amount"]
        && item["mEffectAmount"]
            .as_array()
            .is_some_and(|a| a.len() == 5)
    {
        let mut active = tip.replace("@Effect1Amount@", "@LethalityAmount@");
        for i in 2..=6 {
            active = active.replace(
                &format!("@Effect{i}Amount"),
                &format!("@Effect{}Amount", i - 1),
            );
        }
        tip = active.into();
    }
    // The current calculations already include the health term and ranged reduction.
    if tip.contains("@MaxStackHPRatioTooltip@")
        && [
            "MaxStackDamage",
            "MaxStackDamageVSStructures",
            "BonusMinionResists",
        ]
        .iter()
        .all(|k| v[*k].is_string())
    {
        static STACK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"近战 @MeleeItemCalcValue@ / 远程 @RangedItemCalcValue@\s*\+\s*@MaxStackHPRatioTooltip@").unwrap()
        });
        tip=STACK.replace_all(&tip,"@MaxStackDamage@").replace("近战 @MeleeItemCalcValueB@ / 远程 @RangedItemCalcValueB@ + @MaxStackHPRatioVSStructruesTooltip@","@MaxStackDamageVSStructures@").replace("近战 @MeleeItemCalcValueC@ / 远程 @RangedItemCalcValueC@","@BonusMinionResists@").into();
    }
    // A truncated positional effect table may put cooldown seconds in a crit slot.
    static EFFECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@Effect(\d+)Amount").unwrap());
    let truncated = item["mEffectAmount"].as_array().is_some_and(|a| {
        EFFECT
            .captures_iter(&tip)
            .any(|c| c[1].parse::<usize>().is_ok_and(|n| n > a.len()))
    });
    let tip = if tip.contains("@AttackSpeedProc*100@")
        && v["AttackSpeedProc"].is_null()
        && v["BonusASMelee"].is_number()
        && v["BonusASRanged"].is_number()
        && v["BonusMSMelee"].is_number()
        && v["BonusMSRanged"].is_number()
    {
        std::borrow::Cow::Owned(
            tip.replace("@MovementSpeedBonus*100@", "@BonusMS@")
                .replace("@AttackSpeedProc*100@", "@BonusAS@"),
        )
    } else {
        tip
    };
    let modes = [("ARAM", "大乱斗"), ("Kiwi", "海克斯大乱斗")]
        .into_iter()
        .filter(|(k, _)| item["DataValuesModeOverride"][k]["DataValues"].is_array())
        .map(|(k, l)| (l, values(item, k)))
        .collect::<Vec<_>>();
    TOKEN
        .replace_all(&tip, |c: &Captures| {
            let show = |vals: &Value| {
                let token = c[0].trim_end_matches('%');
                if truncated && token.starts_with("@Effect") && token.ends_with("Amount*100@") {
                    return "待确认%".to_owned();
                }
                let mut result = resolve(token, vals);
                // FNV keys can encode both halves of a split independently.
                if result == "待确认"
                    && let Some(k) = c.get(1).map(|m| m.as_str())
                    && c.get(2).is_none()
                {
                    let split = resolve(&format!("近战 @{k}Melee@ / 远程 @{k}Ranged@"), vals);
                    if !split.contains("待确认") {
                        result = split;
                    }
                }
                if result.contains("待确认") {
                    let keys: &[&str] = match token {
                        "@Effect1Amount@"
                            if tip.contains("@Effect1Amount@穿甲")
                                || tip.contains("@Effect1Amount@ Lethality") =>
                        {
                            &["@LethalityAmount@"]
                        }
                        "@MeleeRangedSplit@" | "@SlowAmountMeleeRangedSplit@" => {
                            &["近战 @MeleeItemCalcValue@ / 远程 @RangedItemCalcValue@"]
                        }
                        "近战 @MeleeItemCalcValue@ / 远程 @RangedItemCalcValue@" => {
                            // These generic slots have different meanings on each item.
                            match item["itemID"].as_i64() {
                                Some(6692 | 226692) => &["@ShieldSplit@"],
                                Some(6610 | 226610) => &["@HealADSplit@"],
                                Some(3142 | 223142) => &["@OOCMS@"],
                                Some(6695) => &["@ShieldShredMeleeRangedSplit@"],
                                _ => &[],
                            }
                        }
                        "近战 @MeleeItemCalcValueB@ / 远程 @RangedItemCalcValueB@" => {
                            match item["itemID"].as_i64() {
                                Some(6692 | 226692) => &["@MaxHealthDamageCalc@"],
                                Some(6695) => &["@ShieldWoundMeleeRangedSplit@"],
                                _ => &[],
                            }
                        }
                        _ => &[],
                    };
                    for key in keys {
                        let alt = resolve(key, vals);
                        if !alt.contains("待确认") {
                            result = alt;
                            break;
                        }
                    }
                }
                if let Some(m) = c.get(2).and_then(|x| x.as_str().parse::<f64>().ok())
                    && let Some(x) = lookup(vals, &c[1]).and_then(Value::as_str)
                {
                    let suffix = if c[0].ends_with('%') { "%" } else { "" };
                    result = match x.parse::<f64>() {
                        Ok(n) => format!("{}{suffix}", fmt_num(n * m)),
                        Err(_) => format!("（{x}） × {}{suffix}", fmt_num(m)),
                    };
                }
                if c[0].ends_with('%') && !result.ends_with('%') {
                    result = result.replace(" / 远程 ", "% / 远程 ");
                    result.push('%');
                }
                result
            };
            let base = show(v);
            let mut out = base.clone();
            let alternatives = modes.iter().map(|(l, a)| (l, show(a))).collect::<Vec<_>>();
            if alternatives.iter().any(|(_, x)| x != &base) {
                for (l, x) in alternatives {
                    out.push_str(&format!("（{l} {x}）"))
                }
            }
            out
        })
        .into_owned()
}

#[test]
#[ignore = "requires target/en-audit snapshot"]
fn snapshot() {
    let directory = std::env::var_os("EN_AUDIT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "../../target/en-audit".into());
    let read = |name: &str| -> Value {
        serde_json::from_reader(std::io::BufReader::new(
            std::fs::File::open(directory.join(format!("{name}.json"))).unwrap(),
        ))
        .unwrap()
    };
    let items = read("items");
    for language in ["en", "zh"] {
        let dict = read(language);
        let (mut total, mut missing, mut refs) = (0, 0, 0);
        let mut unknown = std::collections::BTreeMap::new();
        for (path, item) in items.as_object().unwrap() {
            let Some(id) = path
                .strip_prefix("Items/")
                .and_then(|s| s.parse::<usize>().ok())
            else {
                continue;
            };
            for suffix in ["tooltip", "tooltipextended"] {
                let Some(t) = dict["entries"][format!("item_{id}_{suffix}")].as_str() else {
                    continue;
                };
                let output = item_tip(item, t);
                assert!(
                    !output.contains("%%") && !output.contains(" /  / "),
                    "{id} {output}"
                );
                if suffix == "tooltip" {
                    let expected: &[&str] = match id {
                        2517 => &["近战 5 + 13% 额外攻击力 / 远程 5 + 10% 额外攻击力"],
                        3032 => &["近战 0.4% / 远程 0.2%"],
                        3073 => &["近战 50% / 远程 25%", "近战 20% / 远程 10%"],
                        4017 => &["7% + 0.05% × 穿甲", "21% + 0.15% × 穿甲", "3000"],
                        6610 => &["近战 90% 基础攻击力 / 远程 45% 基础攻击力", "4%"],
                        6692 => &[
                            "近战 8% / 远程 5%",
                            "近战 150 + 40% 额外攻击力 / 远程 75 + 20% 额外攻击力",
                        ],
                        6695 => &["近战 50% / 远程 35%"],
                        226698 => &["近战 60% 总攻击力 / 远程 30% 总攻击力"],
                        226696 => &["20%"],
                        _ => &[],
                    };
                    for value in expected {
                        assert!(output.contains(value), "{id} {output}");
                    }
                }
                if id == 3036 {
                    assert_eq!(
                        output,
                        item_tip(item, dict["entries"]["item_3036_tooltip"].as_str().unwrap())
                    );
                    assert!(output.contains("1500") && output.contains("15%"));
                }
                if id == 3131 {
                    assert_eq!(output.matches("100%").count(), 2, "{output}");
                    assert!(
                        output.contains("90") && output.matches('3').count() >= 2,
                        "{output}"
                    );
                }
                total += 1;
                if output.contains("待确认") {
                    missing += 1;

                    for (i, key) in macros(t).split('@').enumerate() {
                        if i % 2 == 1
                            && resolve(&format!("@{key}@"), &values(item, "")).contains("待确认")
                        {
                            *unknown.entry(key.to_owned()).or_insert(0) += 1;
                        }
                    }
                }
                refs += usize::from(output.contains("{{"));
                if language == "en" && suffix == "tooltip" {
                    let expected: &[&str] = match id {
                        3078 => &["200% 基础攻击力", "1.5 秒", "20 Move Speed", "2 seconds"],
                        3057 => &["100% 基础攻击力"],
                        3100 => &["75% 基础攻击力 + 45% 法术强度"],
                        3153 => &[
                            "近战 9% / 远程 6%",
                            "大乱斗 近战 12% / 远程 10%",
                            "海克斯大乱斗 近战 9% / 远程 6%",
                            "15 秒",
                            "30%",
                            "3 times",
                        ],
                        223153 => &["近战 8% / 远程 5%", "近战 30% / 远程 15%"],
                        3179 => &["近战 3 / 远程 2", "50 + 1.5 × 穿甲"],
                        6696 => &["10% + 0.25% × 穿甲"],
                        _ => &[],
                    };
                    for value in expected {
                        assert!(output.contains(value), "{id}: {output}");
                    }
                }
                if id == 3153 && language == "en" && suffix == "tooltipextended" {
                    assert!(output.contains("minions and jungle monsters is 100"));
                }
            }
        }
        assert!(total > 700 && missing < 40);
        println!("{language} {total} missing {missing} refs {refs} {unknown:?}");
    }
}

#[test]
fn spellblade_and_partial_formula() {
    let item = serde_json::json!({"mEffectAmount":[60],"mDataValues":[{"mName":"SpellbladeMultiplier","mValue":2},{"mName":"Cooldown","mValue":1.5}],
 "mItemCalculations":{"SpellbladeDamage":{"mFormulaParts":[{"mStat":2,"mStatFormula":1,"mDataValue":"SpellbladeMultiplier","__type":"StatByNamedDataValueCalculationPart"}]},
 "Partial":{"mFormulaParts":[{"mEffectIndex":1,"__type":"EffectValueCalculationPart"},{"__type":"Unknown"}]}}});
    assert_eq!(
        item_tip(&item, "{{ Item_Cooldown }} @SpellbladeDamage@<br>@Partial@"),
        "（冷却时间 1.5 秒） 200% 基础攻击力<br>60 + 待确认"
    );
}

#[test]
fn hashed_ranged_percent_and_mode_override() {
    let item = serde_json::json!({
        "mDataValues":[{"mName":"Ratio","mValue":0.08},{"mName":"Multiplier","mValue":0.5}],
        "DataValuesModeOverride":{"ARAM":{"DataValues":[{"mName":"Ratio","mValue":0.12}]}},
        "mItemCalculations":{"Damage":{"mFormulaParts":[{"__type":"NamedDataValueCalculationPart","mDataValue":bin_key("Ratio")}],
        "mDisplayAsPercent":true,"mRangedMultiplier":{"__type":"NamedDataValueCalculationPart","mDataValue":bin_key("Multiplier")}}}
    });
    assert_eq!(
        item_tip(&item, "@Damage@%"),
        "近战 8% / 远程 4%（大乱斗 近战 12% / 远程 6%）"
    );
}

#[test]
fn unrelated_split_fields() {
    let v = serde_json::json!({"ShieldSplit":11,"HealADSplit":22,"OOCMS":33});
    let slot = "近战 @MeleeItemCalcValue@ / 远程 @RangedItemCalcValue@";
    assert!(render(&Value::Null, slot, &v).contains("待确认"));
    assert_eq!(render(&serde_json::json!({"itemID":6610}), slot, &v), "22");
}

#[test]
fn fractional_stats_in_both_renderers() {
    use serde_json::json;
    let mut values = json!({"CritChanceMultiplier":50});
    let crit = json!({"__type":"StatByNamedDataValueCalculationPart","mStat":8,"mDataValue":"CritChanceMultiplier"});
    let mut heal =
        json!({"__type":"StatByCoefficientCalculationPart","mStat":34,"mCoefficient":750});
    let ad = json!({"__type":"StatByCoefficientCalculationPart","mStat":2,"mCoefficient":0.7});
    // Augments and equipment both use fractional stat inputs.
    expand(
        &json!({
            "wave":{"mFormulaParts":[ad,heal]},
            "missiles":{"mFormulaParts":[crit]},
            "hit":{"mFormulaParts":[ad]}
        }),
        &mut values,
    );
    assert_eq!(values["wave"], "70% 攻击力 + 每1%治疗和护盾强度提供7.5");
    assert_eq!(values["missiles"], "每1%暴击几率提供0.5");
    assert_eq!(values["hit"], "70% 攻击力");
    let render = |c: Value| formula(&c, &Value::Null, &values, 1., 0);
    assert_eq!(
        render(json!({"mFormulaParts":[ad,crit]})),
        "70% 总攻击力 + 每1%暴击几率提供0.5"
    );
    heal["mCoefficient"] = json!(150);
    assert_eq!(
        render(json!({"mFormulaParts":[heal]})),
        "每1%治疗和护盾强度提供1.5"
    );
    heal["mCoefficient"] = json!(1.5);
    assert_eq!(
        render(
            json!({"mDisplayAsPercent":true,"mFormulaParts":[heal,{"__type":"NumberCalculationPart","mNumber":0.5}]})
        ),
        "（每1%治疗和护盾强度提供1.5 + 50）%"
    );
}

#[test]
fn bonus_mana_grants_percentage_points() {
    for (rate, mana) in [(0.004999999888241291, 200), (0.01, 100)] {
        let item = serde_json::json!({"mItemCalculations":{"BonusHSPCalc":{"mFormulaParts":[{
            "__type":"AbilityResourceByCoefficientCalculationPart","mStatFormula":2,"mCoefficient":rate
        }]}}});
        assert_eq!(
            item_tip(&item, "获得@BonusHSPCalc@%治疗和护盾强度"),
            format!("每 {mana} 额外法力值提供 1% 治疗和护盾强度")
        );
        assert_eq!(
            item_tip(&item, "Gain @BonusHSPCalc@% Heal and Shield Power"),
            format!("Gain 1% Heal and Shield Power per {mana} bonus Mana")
        );
        assert_eq!(
            item_tip(&item, "@BonusHSPCalc@"),
            format!("{}% 额外法力值", fmt_num(rate * 100.))
        );
    }
}
