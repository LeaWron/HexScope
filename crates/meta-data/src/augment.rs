use crate::text::{resolve, spell_values};
use regex::{Captures, Regex};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::LazyLock};
type Table = HashMap<String, String>;

pub(super) struct Source {
    pub values: Value,
    keys: Vec<String>,
}
impl Source {
    pub fn new(data: &Value, row: &Value) -> Self {
        let mut values = json!({});
        spell_values(data, row, &mut values);
        let mut keys: Vec<String> = ["AugmentTooltipTra", "{bdb2465b}", "DescriptionTra"]
            .iter()
            .filter_map(|k| row[*k].as_str().map(str::to_lowercase))
            .collect();
        // ARAM stat anvils reuse the Arena key, but have their own odds tooltip.
        if row["RootSpell"]
            .as_str()
            .is_some_and(|k| k.ends_with("/Augment_ARAM_Stats"))
            && keys.first().is_some_and(|k| k == "cherry_stats_tooltip")
        {
            keys.insert(0, "kiwi_aram_stats_tooltip".into());
        }
        Self { values, keys }
    }
    pub fn render(&self, en: &Table, zh: &Table) -> Option<String> {
        static REF: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\{\{\s*([^{}]+?)\s*\}\}").unwrap());
        static LIVE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)@(f\d+(?:\.\d+)?|QuestProgress|QuestTier)(?:\*100)?@").unwrap()
        });
        let v = &self.values;
        let mut tips = vec![];
        for key in self.keys.iter().chain(
            v["QuestTemplates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
                .iter(),
        ) {
            let english = en.get(key).map(String::as_str).unwrap_or_default();
            let Some(raw) = zh.get(key) else { continue };
            let mut t = raw.clone();
            if key == "cherry_shrinkray_tooltip"
                && v["MediumBonusDamage"].is_array()
                && v["XXSmallBonusDamage"].is_array()
                && let Some(max) = zh.get("cherry_shrinkray_max_summary")
                && !t.contains("@MediumBonusDamage")
            {
                t.push_str("<br>");
                t.push_str(max);
            }
            // MaxStacks counts stacks. Some full tips multiply it by 100
            // even though the bilingual summary already treats it as points.
            if t.contains("@MaxStacks*100@%")
                && english.contains("@MaxStacks*100@%")
                && v["DamagePerStack"].is_array()
                && v["MaxStacks"].is_array()
                && let Some(stem) = key.strip_suffix("_tooltip")
                && let Some(summary) = zh.get(&format!("{stem}_summary"))
                && summary.contains("@MaxStacks@%")
                && en
                    .get(&format!("{stem}_summary"))
                    .is_some_and(|x| x.contains("@MaxStacks@%"))
            {
                t = t.replace("至多至@MaxStacks*100@%", "摘要标注上限@MaxStacks@%");
                if t.contains("@MaxStacks*100@%") {
                    t = t.replace("@MaxStacks*100@%", "@MaxStacks@%");
                }
                t.push_str("<br>每层提升@DamagePerStack*100@%，层数上限@MaxStacks@。长提示对层数另乘100，实际上限待确认。");
                if let Some(spell) = zh.get(&format!("{stem}_summonerspell_tooltip")) {
                    t.push_str("<br>召唤师技能提示：");
                    t.push_str(spell);
                }
            }
            // The overview carries the cap or recipe. Preserve the associated
            // milestone's per-tier grant and progress lines as well.
            if (t.contains("即刻：") && t.contains("合成")) || t.contains("@MaxAbilityHasteReward@")
            {
                if let Some(milestone) = v["QuestTemplates"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter_map(|k| zh.get(&k.to_lowercase()))
                    .filter(|m| m.contains("@QuestProgress@"))
                    .max_by_key(|m| m.len())
                {
                    if t.contains("@MaxAbilityHasteReward@")
                        && milestone.contains("@AbilityHasteReward@")
                        && v["AbilityHasteReward"].is_array()
                    {
                        t = t.replace(
                            "至多至@MaxAbilityHasteReward@",
                            "上限为@MaxAbilityHasteReward@",
                        );
                        t.push_str("<br>每级任务永久提供@AbilityHasteReward@技能急速。");
                    }
                    if !t.contains("@QuestProgress@")
                        && let Some(start) = milestone
                            .split("<br>")
                            .find(|l| l.contains("@QuestProgress@"))
                    {
                        t.push_str("<br>");
                        t.push_str(&milestone[milestone.find(start).unwrap()..]);
                    }
                }
            }
            for _ in 0..6 {
                if !t.contains("{{") || t.len() > 16384 {
                    break;
                }
                t = REF
                    .replace_all(&t, |c: &Captures| match c[1].to_lowercase().as_str() {
                        "spellname" | "spellnameonly" => "指定".into(),
                        "item_keyword_onhit" => "攻击特效".into(),
                        "cherry_curseshared" => {
                            "每个附近的敌方英雄提供层数，提升诅咒层数上限。".into()
                        }
                        "kiwi_augment_getjinxed_tracker" => "伤害记录：（局内统计）".into(),
                        k if k.contains("@teamsize@") => c[0].to_owned(),
                        k => zh
                            .get(k)
                            .cloned()
                            .unwrap_or_else(|| "待确认（缺少本地化引用）".into()),
                    })
                    .into_owned();
            }
            t = t.replace("@SpellName@", "指定").replace("之后之后", "之后");
            if t.contains("@ConversionRate@") && v["APAmp"].is_array() {
                t = t
                    .replace("@f2@", "@APAmp*100@%")
                    .replace("@ConversionRate@", "约@ConversionRate@");
            }
            if t.contains("@CritDamage*100@%额外伤害")
                && v["CritDamage"][0].as_f64().is_some_and(|x| x > 1.)
            {
                t = t.replace("额外伤害", "伤害（提示称额外伤害，总量或增量待确认）");
            }
            if t.contains("@APAmpCalcTooltip@") {
                t = t.replace(" = (<scaleBonus>@APAmpCalcTooltip@</scaleBonus>)", "");
            }
            t = t.replace("@ADAmpCalcTooltip@", "@ADAmp*100@%");
            // Some builds encode the total as a formatted calculation, others as a ratio.
            if v["CritDamage"].is_array() {
                t = t.replace(
                    "@CritDamageTooltip@%额外伤害",
                    "@CritDamageTooltip@%额外伤害（总计@CritDamage*100@%）",
                );
            }
            if v["SlowAmount"].is_array() && v["SlowDuration"].is_array() {
                t=t.replace("@ExplosiveDamage@伤害和<status>减速",
                    "@ExplosiveDamage@伤害（旧提示标为魔法伤害）和持续@SlowDuration@秒的@SlowAmount*100@%<status>减速");
            }
            if t.contains("@TeamSize@") && v["DamageAmp"].is_array() {
                t="伤害增幅 @DamageAmp*100@% · 全能吸血 @Omnivamp*100@%<br>触发条件及队伍规模修正待确认".into()
            }
            if t.contains("@StartingBees@") && v["ASReduction"].is_array() {
                t.push_str("<br>在最大等级时，降低你的目标的@ASReduction*100@%攻击速度。")
            }
            if t.contains("@MinionDamageIncrease*100@%体型提升、生命值和伤害")
                && v["MinionSizeIncrease"].is_array()
                && v["MinionHealthIncrease"].is_array()
            {
                t=t.replace("@MinionDamageIncrease*100@%体型提升、生命值和伤害","@MinionSizeIncrease*100@%体型提升、@MinionHealthIncrease*100@%生命值提升和@MinionDamageIncrease*100@%伤害提升");
            }
            t = t.replace(
                "获得<scaleHealth>@ManaToHealthCalc@生命值</scaleHealth>。",
                "最大生命值提升，数额相当于@ManaToHealthCalc@。",
            );
            let mut s = resolve(&LIVE.replace_all(&t, "（局内统计）"), v).replace("）%%", "）%");
            if t.contains("@Calc_Damage_Per_Shot@") && english.contains("enemy champions") {
                s = s.replace("对敌人造成伤害时", "对敌方英雄造成伤害时");
            }
            if s.contains("待确认")
                && !s.contains("实际上限")
                && !s.contains("起算等级")
                && !s.contains("基数")
                && !s.contains("含义")
                && !s.contains("总量")
                && !s.contains("触发条件")
                && !s.contains("本地化")
            {
                s.push_str("<br>待确认原因：同模式参数缺失或公式尚未解析。");
            }
            if t.contains("@AdditionalMis@") {
                s.push_str("<br>额外飞弹的取整规则待确认。")
            }
            if t.contains("@DamageMaxHP") {
                s.push_str("<br>参数名指向最大生命值，双语提示未明确计算基数。")
            }
            if t.contains("额外发射1个飞弹") && t.contains("@QuestRequirement@") {
                s = s.replace("额外发射1个飞弹", "每任务等级额外发射1个飞弹")
            }
            let body = crate::sync::clean(&s);
            if body.is_empty() {
                continue;
            }
            let count = body
                .split(|c: char| !c.is_ascii_digit() && c != '.')
                .filter(|x| x.contains(|c: char| c.is_ascii_digit()))
                .count();
            // Prefer the full tooltip over a summary when both carry data.
            let full = self.keys.first() == Some(key)
                || key.ends_with("tooltipextended")
                || v["QuestTemplates"].as_array().is_some_and(|a| {
                    a.iter()
                        .any(|x| x.as_str().is_some_and(|x| x.eq_ignore_ascii_case(key)))
                });
            // A milestone can describe just one tier. Keep initial grants and
            // tier caps even when a progress tracker contains more numbers.
            let overview = !s.contains("待确认")
                && ((t.contains("即刻：") && t.contains("合成"))
                    || t.contains("@MaxAbilityHasteReward@")
                    || (key.ends_with("_summary")
                        && t.contains("获得召唤师技能")
                        && self
                            .keys
                            .first()
                            .is_some_and(|k| k.ends_with("_summonerspell_tooltip"))));
            let score = (
                !english.is_empty(),
                overview,
                count > 0,
                full && !s.contains("待确认") && !t.contains("@CritToHasteConversion"),
                count,
                english.matches('@').count(),
                body.chars().count(),
            );
            tips.push((score, s));
        }
        tips.into_iter().max_by_key(|x| x.0).map(|x| x.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overview_keeps_grants_and_caps_over_milestone_counts() {
        for overview in [
            "即刻：获得1个装备。任务：合成装备。",
            "任务：命中@QuestRequirement@次，至多@MaxAbilityHasteReward@",
        ] {
            let source = Source {
                values: json!({"QuestRequirement":[12,24],"MaxAbilityHasteReward":180,"QuestTemplates":["tier"]}),
                keys: vec!["overview".into()],
            };
            let table = Table::from([
                ("overview".into(), overview.into()),
                ("tier".into(), "进度：1/2，奖励90，层数1".into()),
            ]);
            let result = source.render(&table, &table).unwrap();
            assert!(result.contains("即刻") || result.contains("12/24次，至多180"));
        }
    }
    #[test]
    fn stack_count_is_not_a_fraction() {
        let source = Source {
            values: json!({"DamagePerStack":[0.01],"MaxStacks":[15,30]}),
            keys: vec!["warm_tooltip".into(), "warm_summary".into()],
        };
        let table = Table::from([
            ("warm_tooltip".into(), "至多至@MaxStacks*100@%".into()),
            ("warm_summary".into(), "至多至@MaxStacks@%".into()),
            ("warm_summonerspell_tooltip".into(), "上限24%".into()),
        ]);
        let result = source.render(&table, &table).unwrap();
        assert!(
            result.contains("15/30%")
                && result.contains("每层提升1%")
                && result.contains("上限24%")
                && !result.contains("3000%"),
            "{result}"
        );
    }
    #[test]
    fn tier_cap_and_progress_survive_together() {
        let source = Source {
            values: json!({"QuestTemplates":["tier"],"AbilityHasteReward":[70],"MaxAbilityHasteReward":140,"QuestRequirement":[11,33]}),
            keys: vec!["overview".into()],
        };
        let table = Table::from([
            (
                "overview".into(),
                "任务@QuestRequirement@次，至多至@MaxAbilityHasteReward@".into(),
            ),
            (
                "tier".into(),
                "获得@AbilityHasteReward@技能急速<br>进度：@QuestProgress@/@QuestRequirement@"
                    .into(),
            ),
        ]);
        let result = source.render(&table, &table).unwrap();
        for term in ["上限为140", "永久提供70", "进度：（局内统计）/11/33"] {
            assert!(result.contains(term), "{result}");
        }
    }
    #[test]
    fn quest_overview_does_not_hide_individual_requirements() {
        let source = Source {
            values: json!({"QuestTemplates":["tier"]}),
            keys: vec!["overview".into()],
        };
        let table = Table::from([
            ("overview".into(), "即刻：获得一双靴子。".into()),
            ("tier".into(), "攻击25次，移动300步，施放20次技能".into()),
        ]);
        assert!(source.render(&table, &table).unwrap().contains("300步"));
    }
    #[test]
    fn referenced_tooltip_keeps_duration_and_level_scale() {
        let row = json!({"RootSpell":"kiwi","AugmentTooltipTra":"Haste","DescriptionTra":"Short"});
        let data = json!({"kiwi":{"mSpell":{"DataValues":[{"name":"Buff_Duration","values":[4]}],
 "mSpellCalculations":{"Calc_Attack_Speed":{"__type":"GameCalculation","mDisplayAsPercent":true,"mFormulaParts":[{"__type":"ByCharLevelInterpolationCalculationPart","mStartValue":0.6,"mEndValue":1.2}]}}}},
 "other":{"mSpell":{"DataValues":[{"name":"Buff_Duration","values":[9]}]}}});
        let en = Table::from([
            ("haste".into(), "{{Full}}".into()),
            (
                "full".into(),
                "@Calc_Attack_Speed@ for @Buff_Duration@ seconds".into(),
            ),
            ("short".into(), "Gain attack speed".into()),
        ]);
        let zh = Table::from([
            ("haste".into(), "{{Full}}".into()),
            (
                "full".into(),
                "获得@Calc_Attack_Speed@攻速，持续@Buff_Duration@秒。攻击次数：@f2@".into(),
            ),
            ("short".into(), "获得攻速。".into()),
        ]);
        assert_eq!(
            Source::new(&data, &row).render(&en, &zh).unwrap(),
            "获得60%～120%（随等级）攻速，持续4秒。攻击次数：（局内统计）"
        );
    }
    #[test]
    fn crit_and_percent_modifiers_use_distinct_units() {
        let mut v = json!({"HealthPercentBase":[0.025],"HSPercent":[0.2]});
        crate::text::expand(
            &json!({
            "Hit":{"mFormulaParts":[{"__type":"StatByCoefficientCalculationPart","mStat":2,"mCoefficient":0.4}]},
            "Crit":{"mModifiedGameCalculation":"Hit","mMultiplier":{"__type":"StatByCoefficientCalculationPart","mStat":9,"mCoefficient":1}},
            "MaxHealthDamage":{"mDisplayAsPercent":true,"mFormulaParts":[{"__type":"NamedDataValueCalculationPart","mDataValue":"HealthPercentBase"},{"__type":"StatByNamedDataValueCalculationPart","mStat":34,"mDataValue":"HSPercent"}]},
            "Repeat":{"mFormulaParts":[{"__type":"NumberCalculationPart","mNumber":0.75}],"mDisplayAsPercent":true,"__type":"GameCalculation"},
            "Next":{"mModifiedGameCalculation":"Hit","mMultiplier":{"mSpellCalculationKey":"Repeat"}}
            }),
            &mut v,
        );
        assert_eq!(v["Crit"], "（40% 攻击力） × 局内暴击伤害倍率");
        assert_eq!(
            v["MaxHealthDamage"],
            "（2.5 + 每1%治疗和护盾强度提供0.2个百分点）%"
        );
        assert_eq!(v["Next"], "（40% 攻击力） × 0.75");
    }
}
