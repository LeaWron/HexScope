use regex::{Captures, Regex};
use serde_json::Value;
use std::{collections::HashMap, sync::LazyLock};

#[path = "item_sources.rs"]
mod sources;
type Table = HashMap<String, String>;
static REVIEWED: LazyLock<Table> =
    LazyLock::new(|| serde_json::from_str(include_str!("item_translations.json")).unwrap());
static REF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{\s*([^{}]+?)\s*\}\}").unwrap());
static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{[^{}]+\}\}|@[^@]+@").unwrap());

fn tokens(raw: &str) -> Vec<String> {
    let mut result: Vec<_> = TOKEN
        .find_iter(raw)
        .map(|m| m.as_str().replace(' ', "").to_ascii_lowercase())
        .collect();
    result.sort();
    result
}

pub(super) struct Templates<'a> {
    en: &'a Table,
    zh: &'a Table,
    translated: HashMap<&'a str, &'a str>,
}

impl<'a> Templates<'a> {
    pub fn new(en: &'a Table, zh: &'a Table) -> Self {
        let mut translated = HashMap::new();
        let mut ambiguous = std::collections::HashSet::new();
        // Reuse across modes only when the entire English template is identical.
        for (key, source) in en {
            if key.starts_with("item_")
                && key.contains("_tooltip")
                && let Some(local) = zh
                    .get(key)
                    .filter(|s| !s.is_empty() && tokens(s) == tokens(source))
            {
                if let Some(previous) = translated.insert(source.as_str(), local.as_str())
                    && previous != local
                {
                    ambiguous.insert(source.as_str());
                }
            }
        }
        translated.retain(|k, _| !ambiguous.contains(k));
        for &(key, source) in sources::SOURCES {
            if let Some(local) = REVIEWED.get(key).filter(|s| tokens(s) == tokens(source)) {
                translated.insert(source, local);
            }
        }
        Self { en, zh, translated }
    }

    fn expand(&self, key: &str, path: &mut Vec<String>, budget: &mut usize) -> String {
        if path.len() >= 12 || *budget == 0 || path.iter().any(|p| p == key) {
            return String::new();
        }
        *budget -= 1;
        let source = self.en.get(key);
        let local = self.zh.get(key).filter(|s| !s.trim().is_empty());
        let matched = source.and_then(|s| self.translated.get(s.as_str()).copied());
        // Compare values separately so missing cooldown references remain repairable.
        let fields = |s: &str| {
            tokens(s)
                .into_iter()
                .filter(|t| t.starts_with('@'))
                .collect::<Vec<_>>()
        };
        let stale = matched.is_none()
            && source
                .zip(local)
                .is_some_and(|(en, zh)| fields(en) != fields(zh));
        // A missing Chinese wrapper may still contain localized effects.
        let refs;
        let raw = if let Some(raw) = matched.or(local.map(String::as_str)) {
            raw
        } else if let Some(en) = source {
            refs = REF
                .find_iter(en)
                .map(|m| m.as_str())
                .collect::<Vec<_>>()
                .join("<br>");
            &refs
        } else {
            return String::new();
        };
        if raw.len() > 32768 {
            return String::new();
        }
        // Some locales accidentally prefix a scaled placeholder with a digit.
        static PREFIX: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"[0-9]+(@[a-zA-Z_][a-zA-Z_0-9]*\*100@%)").unwrap());
        let mut template = PREFIX
            .replace_all(raw, |c: &Captures| {
                if source.is_some_and(|en| en.contains(&c[1]) && !en.contains(&c[0])) {
                    c[1].to_owned()
                } else {
                    c[0].to_owned()
                }
            })
            .into_owned();
        if let Some(en) = source.filter(|s| s.len() <= 32768) {
            // A missing reference can often be restored on the same effect heading.
            for c in REF.captures_iter(en) {
                let name = c[1].to_ascii_lowercase();
                if !REF
                    .captures_iter(raw)
                    .any(|r| r[1].eq_ignore_ascii_case(&name))
                {
                    let line = en[..c.get(0).unwrap().start()].matches("<br>").count();
                    let mut lines: Vec<_> = template.split("<br>").map(str::to_owned).collect();
                    if line < lines.len() && lines.len() == en.split("<br>").count() {
                        lines[line].push_str(&c[0]);
                        template = lines.join("<br>");
                    } else {
                        template.push_str(&format!("<br>{}", &c[0]));
                    }
                }
            }
        }
        if stale {
            // Do not bind obsolete localized fields to unrelated current data.
            let english = fields(source.unwrap());
            template = TOKEN
                .replace_all(&template, |c: &Captures| {
                    if c[0].starts_with('@')
                        && !english.contains(&c[0].replace(' ', "").to_ascii_lowercase())
                    {
                        "待确认".to_owned()
                    } else {
                        c[0].to_owned()
                    }
                })
                .into_owned();
            template.push_str("<br>该效果的条件或数值与英文模板不一致，待确认。");
        }
        path.push(key.to_owned());
        let out = REF
            .replace_all(&template, |c: &Captures| {
                let k = c[1].to_ascii_lowercase();
                if matches!(
                    k.as_str(),
                    "item_cooldown" | "item_keyword_onhit" | "item_melee_ranged_rules"
                ) || k.starts_with("item_melee_ranged_split")
                    || k.starts_with("item_range_mod_@champrange@")
                {
                    c[0].to_owned()
                } else {
                    self.expand(&k, path, budget)
                }
            })
            .into_owned();
        path.pop();
        out
    }

    fn template(&self, id: i64, item: &Value) -> String {
        let loc = &item["mItemDataClient"]["mTooltipData"]["mLocKeys"];
        let read = |suffix: &str| {
            let field = format!("keyTooltip{suffix}");
            [
                loc[&field].as_str().unwrap_or("").to_ascii_lowercase(),
                format!("item_{id}_tooltip{}", suffix.to_ascii_lowercase()),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(|k| self.expand(&k, &mut vec![], &mut 128))
            .find(|s| !s.trim().is_empty())
            .unwrap_or_default()
        };
        let mut full = read("Extended");
        let base = read("");
        let visible = |s: &str| !crate::sync::clean(s).is_empty();
        let active = loc["keyActive"]
            .as_str()
            .filter(|k| Some(*k) != loc["keyName"].as_str())
            .map(|k| self.expand(&k.to_ascii_lowercase(), &mut vec![], &mut 128))
            .unwrap_or_default();
        static BREAK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br>\s*<br>").unwrap());
        let heading = |s: &str| {
            s.trim()
                .split("<br>")
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        // An explicit nonstandard base can point to a composite item while
        // the extended key still points to just one ingredient.
        let composite = loc["keyTooltip"].as_str().is_some_and(|k| {
            !k.to_ascii_lowercase().starts_with("item_")
                && loc["keyTooltipExtended"]
                    .as_str()
                    .is_some_and(|e| e.to_ascii_lowercase().starts_with("item_"))
        });
        if !visible(&full) || (composite && visible(&base)) {
            full = base;
        } else {
            let mut parts: Vec<_> = BREAK.split(&full).map(str::to_owned).collect();
            let unresolved_rule = parts.iter().position(|p| {
                p.trim().starts_with("<rules>") && crate::text::item_tip(item, p).contains("待确认")
            });
            let mut replaced_rule = false;
            for part in BREAK.split(&base).map(str::trim).filter(|s| !s.is_empty()) {
                if full.contains(part) {
                    continue;
                }
                let title = heading(part);
                if title.starts_with("<passive>")
                    && let Some(old) = parts.iter_mut().find(|p| heading(p) == title)
                {
                    // Compare the same effect, not placeholder spellings across the whole item.
                    // Keep extended targeting conditions when the base supplies
                    // the percent unit for the very same variable.
                    for field in TOKEN.find_iter(part).map(|m| m.as_str()) {
                        if let Some(name) = field.strip_suffix("*100@")
                            && part.contains(&format!("{field}%"))
                            && !old.contains(&format!("{name}@%"))
                        {
                            *old = old.replace(&format!("{name}@"), &format!("{field}%"));
                        }
                    }
                    let fields = tokens(part);
                    let old_fields = tokens(old);
                    let adds_fields = fields.iter().any(|f| !old_fields.contains(f));
                    let adds_percent = fields
                        .iter()
                        .any(|f| f.ends_with("*100@") && !old_fields.contains(f))
                        && fields.len() >= old_fields.len();
                    let stale_rule =
                        unresolved_rule.is_some() && full.matches("<passive>").count() == 1;
                    if adds_fields
                        && (old_fields.is_empty()
                            || adds_percent
                            || stale_rule
                            || crate::text::item_tip(item, old).contains("待确认"))
                        && !crate::text::item_tip(item, part).contains("待确认")
                    {
                        *old = part.to_owned();
                        replaced_rule |= stale_rule;
                    }
                } else if !full.contains(&title)
                    && !parts
                        .iter()
                        .any(|p| !p.trim().is_empty() && part.contains(p.trim()))
                {
                    parts.push(part.to_owned());
                }
            }
            if replaced_rule && let Some(index) = unresolved_rule {
                parts.remove(index);
            }
            full = parts.join("<br><br>");
        }
        if !full.contains("<rules>")
            && (visible(&full) || visible(&active))
            && let Some(k) = loc["keyTooltipExtendedRules"].as_str()
        {
            let rules = self.expand(&k.to_ascii_lowercase(), &mut vec![], &mut 128);
            if visible(&rules) && !crate::text::item_tip(item, &rules).contains("待确认") {
                full.push_str("<br><br>");
                full.push_str(&rules);
            }
        }
        // Keep the documented trigger and cap without promising a stack bonus
        // when both legacy fields are absent. The rules cover both target types.
        const STACK: &str = "使用该效果对英雄或史诗野怪造成伤害后，可获得一层效果，使后续<passive>献祭</passive>的伤害提升@DamageAmpPerStack@%，持续@StackDuration@秒(最多叠加@MaxStacks@层)。";
        if full.contains(STACK)
            && crate::text::item_tip(item, "@DamageAmpPerStack@/@StackDuration@") == "待确认/待确认"
        {
            full = full.replace(STACK, "原说明中，对英雄或史诗野怪造成伤害时可叠加至多@MaxStacks@层。叠层增伤和持续时间缺少数据，待确认。");
            if full.contains("对小兵造成的伤害提升@MinionMod*100@%") {
                full = full.replace("(对小兵提升@MinionMod*100@%)", "");
            }
        }
        // Active effects live outside keyTooltip, even for rules-only tooltips.
        if visible(&active) {
            if !visible(&full)
                || full.contains("<titleLeft>")
                || (full.contains("%i:activeEffect%") && !full.contains("<br>"))
            {
                return active;
            }
            if !full.contains("%i:activeEffect%") && !full.contains(&active) {
                return format!("{active}<br><br>{full}");
            }
        }
        if !visible(&full) {
            return read("External");
        }
        full
    }

    pub fn render(&self, id: i64, item: &Value) -> Option<String> {
        let raw = self.template(id, item);
        if raw.trim().is_empty() {
            return None;
        }
        // Only discard a legacy literal when the macro has a concrete data source.
        static LITERAL_CD: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\([0-9]+(?:\.[0-9]+)?(\{\{\s*item_cooldown\s*\}\})\)").unwrap()
        });
        let raw = if item["mDataValues"].as_array().is_some_and(|values| {
            values
                .iter()
                .any(|v| v["mName"] == "Cooldown" && v["mValue"].as_f64().is_some_and(|n| n > 0.0))
        }) {
            LITERAL_CD.replace_all(&raw, "$1")
        } else {
            std::borrow::Cow::Borrowed(raw.as_str())
        };
        let tip = crate::text::item_tip(item, &raw);
        // Legacy active templates put an explicit duration before the cooldown macro.
        static DOUBLE_CD: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\(([0-9.]+)（冷却时间 (待确认|[0-9.]+) 秒）\)").unwrap());
        let tip = DOUBLE_CD
            .replace_all(&tip, |c: &Captures| {
                if &c[2] == "待确认" || c[1] == c[2] {
                    format!("（冷却时间 {} 秒）", &c[1])
                } else {
                    c[0].to_owned()
                }
            })
            .into_owned();
        crate::sync::clean(&tip)
            .chars()
            .any(is_han)
            .then_some(tip)
    }
}

fn is_han(c: char) -> bool {
    matches!(c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF |
        0x20000..=0x2A6DF | 0x2A700..=0x2EE5F | 0x2F800..=0x2FA1F |
        0x30000..=0x3347F)
}

#[test]
fn extended_han() {
    assert!("㐀龘𠀀𰀀".chars().all(is_han));
    assert!(!is_han('X'));
}

#[test]
fn reviewed_sources() {
    for &(key, en) in sources::SOURCES {
        assert_eq!(tokens(&REVIEWED[key]), tokens(en), "{key}");
    }
}
#[test]
fn fallback() {
    let en = Table::from([(
        "custom".into(),
        "Effect {{ Item_Cooldown }}<br>{{child}}".into(),
    )]);
    let zh = Table::from([
        ("custom".into(), "效果<br>{{child}}".into()),
        ("child".into(), "伤害{{custom}}".into()),
        ("item_1_tooltipextended".into(), "限制".into()),
    ]);
    let item = serde_json::json!({"mItemDataClient":{"mTooltipData":{"mLocKeys":{"keyTooltip":"Custom"}}}});
    assert_eq!(
        Templates::new(&en, &zh).template(1, &item),
        "限制<br><br>效果{{ Item_Cooldown }}<br>伤害"
    );
}

#[test]
fn separate_active_and_rules() {
    let strings = Table::from([
        (
            "item_1_tooltip".into(),
            "{{ Item_Passive_List }}<br>".into(),
        ),
        ("item_passive_list".into(), "<br>".into()),
        ("use".into(), "使用后回复生命值".into()),
        ("limit".into(), "<rules>只能使用一次</rules>".into()),
    ]);
    let item = serde_json::json!({"mItemDataClient":{"mTooltipData":{"mLocKeys":{"keyActive":"Use","keyTooltipExtendedRules":"Limit"}}}});
    let tip = Templates::new(&strings, &strings).render(1, &item).unwrap();
    assert!(tip.contains("使用后回复生命值") && tip.contains("只能使用一次"));
}

#[test]
fn prefer_quantified_passive_once() {
    let strings = Table::from([
        (
            "item_1_tooltip".into(),
            "<passive>加速</passive><br>获得@Speed*100@%移动速度".into(),
        ),
        (
            "item_1_tooltipextended".into(),
            "<passive>加速</passive><br>获得移动速度".into(),
        ),
    ]);
    let item = serde_json::json!({"mDataValues":[{"mName":"Speed","mValue":0.2}]});
    let tip = Templates::new(&strings, &strings).render(1, &item).unwrap();
    assert_eq!(tip.matches("加速").count(), 1);
    assert!(tip.contains("20%"));
}

#[test]
#[ignore = "requires local CDragon audit files"]
fn audit_templates() {
    let read = |name: &str| -> Value {
        serde_json::from_slice(
            &std::fs::read(format!("../../target/en-audit/{name}.json")).unwrap(),
        )
        .unwrap()
    };
    let table = |name| -> Table { serde_json::from_value(read(name)["entries"].take()).unwrap() };
    let (en, zh, items) = (table("en"), table("zh"), read("items"));
    let tips = Templates::new(&en, &zh);
    for &(key, source) in sources::SOURCES {
        assert_eq!(en[key], source);
    }
    let mut count = 0;
    let mut partial = 0;
    for row in read("old")["assets"].as_array().unwrap() {
        if !row["icon"].as_str().unwrap().starts_with("item/") {
            continue;
        }
        let id = row["id"].as_i64().unwrap();
        if let Some(tip) = tips.render(id, &items[format!("Items/{id}")]) {
            count += 1;
            partial += usize::from(tip.contains("待确认"));
            if id == 3068 {
                assert_eq!(tip.matches("小兵").count(), 1);
                let mut restored = items["Items/3068"].clone();
                for row in restored["mDataValues"].as_array_mut().unwrap() {
                    if matches!(
                        row["mName"].as_str(),
                        Some("DamageAmpPerStack" | "StackDuration")
                    ) {
                        row["mValue"] = 7.into();
                    }
                }
                assert!(
                    tips.render(id, &restored)
                        .unwrap()
                        .contains("提升7%，持续7秒")
                );
                for value in [
                    "叠层增伤和持续时间缺少数据",
                    "至多1层",
                    "50%",
                    "80%",
                    "持续3秒",
                ] {
                    assert!(tip.contains(value), "{tip}");
                }
            }
            if id == 3153 {
                assert_eq!(tip.matches("抓挠之影").count(), 1);
                let compact = crate::sync::clean(&tip).replace(char::is_whitespace, "");
                for value in [
                    "近战9%/远程6%",
                    "大乱斗近战12%/远程10%",
                    "海克斯大乱斗近战9%/远程6%",
                    "小兵和野怪的最大伤害为100",
                    "冷却时间15秒",
                    "减速30%，持续1秒",
                ] {
                    assert!(compact.contains(value), "{tip}");
                }
            }
            if id == 6693 {
                assert!(tip.ends_with("（冷却时间 30 秒）。"), "{tip}");
            }
            if id == 3077 {
                assert_eq!(tip.matches("<passive>顺劈</passive><br>").count(), 1);
                assert!(tip.contains("新月") && tip.contains("建筑物"));
            }
            if matches!(
                id,
                3057 | 3100 | 6693 | 3078 | 3153 | 223153 | 6672 | 6696 | 226696
            ) {
                println!("{id} {tip}")
            }
        }
    }
    assert!(count >= 695);
    println!("rendered {count}, partial {partial}");
}

#[test]
fn stale_local_fields() {
    let key = "item_1_tooltip";
    let en = Table::from([(key.into(), "Against champions deal @Damage@".into())]);
    let zh = Table::from([(key.into(), "造成@OldDamage@伤害".into())]);
    let item = serde_json::json!({"mDataValues":[{"mName":"OldDamage","mValue":999}]});
    let tip = Templates::new(&en, &zh).render(1, &item).unwrap();
    assert!(tip.contains("待确认") && !tip.contains("999"), "{tip}");
}
