use super::{score_choices, title};
#[path = "priority.rs"]
mod priority;
use core_model::{ChampionMeta, MetaSnapshot, Recommendation};
pub(crate) use priority::Cue;

#[derive(Default, Debug, PartialEq)]
pub(crate) struct CardStats {
    pub tier_rank: String,
    pub subtitle: String,
    pub overall: String,
}

fn compact_games(games: u64) -> String {
    if games >= 10000 {
        format!("{:.1}万", games as f64 / 10000.)
    } else {
        games.to_string()
    }
}

fn win(rate: f64, base: f64) -> String {
    format!("{rate:.1}%({:+.1}%)", rate - base)
}

// Outcome statistics stay outside the mechanics and ownership model.
fn card_stats(
    h: &ChampionMeta,
    d: &MetaSnapshot,
    s: &MetaSnapshot,
    data: &core_model::KitChampion,
) -> std::collections::HashMap<i64, CardStats> {
    let mut out = std::collections::HashMap::new();
    if !crate::metaui::has_augment_stats(s) || h.games == 0 || !(0.0..=100.).contains(&h.win_rate) {
        return out;
    }
    let mut rows = vec![];
    for a in &h.augments {
        if a.id <= 0
            || !(1..=h.games).contains(&a.games)
            || !(0.0..=100.).contains(&a.win_rate)
            || h.augments.iter().filter(|x| x.id == a.id).count() != 1
        {
            continue;
        }
        let mut assets = s
            .assets
            .iter()
            .filter(|x| x.id == a.id && x.icon.starts_with("augment/"));
        let Some(asset) = assets.next() else { continue };
        if assets.next().is_some() {
            continue;
        }
        let quality = match asset.rarity.as_deref() {
            Some("silver") => "银色",
            Some("gold") => "金色",
            Some("prismatic") => "棱彩",
            _ => continue,
        };
        rows.push((a, asset, quality));
    }
    for &(a, asset, quality) in &rows {
        if title(d, a.id) != Some(asset.name.as_str())
            || asset.name.trim().is_empty()
            || d.assets
                .iter()
                .filter(|x| x.id == a.id && x.icon.starts_with("augment/"))
                .any(|x| x.rarity != asset.rarity)
        {
            continue;
        }
        let peers = rows.iter().filter(|x| x.2 == quality);
        let total = peers.clone().count();
        let rank = 1 + peers.filter(|x| x.0.win_rate > a.win_rate).count();
        let Some(native) = super::native_card(data, a) else {
            continue;
        };
        let tier_rank = format!("{} #{}", native.tier, native.rank);
        let games = compact_games(a.games);
        let rate = win(a.win_rate, h.win_rate);
        let subtitle = format!(
            "选取 {:.2}% · 胜率 {:.1}% ({:+.1}%) · {games}场",
            native.pick_rate,
            a.win_rate,
            a.win_rate - h.win_rate
        );
        let overall = format!(
            "整局 {tier_rank} · 选{:.1}% · 胜{rate}\n{quality} {rank}/{total} · {games}场",
            native.pick_rate
        );
        out.insert(
            a.id,
            CardStats {
                tier_rank,
                subtitle,
                overall,
            },
        );
    }
    out
}

pub(crate) struct Context {
    skills: Vec<overlay_ocr::companion::HudSkillOrder>,
    hero: ChampionMeta,
    pub(crate) card_stats: std::collections::HashMap<i64, CardStats>,
    pick_rates: std::collections::HashMap<i64, f64>,
    stages: std::collections::BTreeMap<u8, Vec<core_model::KitAugment>>,
    combos: Vec<Recommendation>,
    profile: priority::Profile,
    dict: MetaSnapshot,
    items: Vec<Recommendation>,
    pub band: String,
    pub source: String,
    pub patch: String,
    pub compatible: bool,
}
pub(crate) struct Advice {
    pub picks: Vec<Pick>,
    pub order: Vec<usize>,
    pub equipment: Vec<Gear>,
}
pub(crate) struct Pick {
    pub id: i64,
    pub label: &'static str,
    pub cue: Cue,
    pub rank: usize,
    pub recommendation: &'static str,
    pub games: u64,
    pub reason: String,
}
impl Pick {
    pub(crate) fn ranked_caption(&self, detail: bool) -> String {
        if self.rank == 0 {
            return self.label.into();
        }
        let text = if detail { self.caption() } else { self.recommendation.into() };
        format!("第{}名 · {text}", self.rank)
    }
    pub(crate) fn caption(&self) -> String {
        if self.rank == 0 {
            self.label.into()
        } else if self.label == "可选" {
            self.recommendation.into()
        } else {
            format!("{} · {}", self.recommendation, self.label)
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) enum ShopPage {
    Starter,
    Popular,
    Boots,
    Core,
}
impl ShopPage {
    fn contains(self, r: &Recommendation) -> bool {
        let section = match r.group.as_str() {
            "出门装" => Self::Starter,
            "鞋子" => Self::Boots,
            "核心三件套" | "出装顺序" => Self::Core,
            "海克斯专属出装" if r.ids.len() > 1 => Self::Core,
            // Single core items, including augment-specific upgrades, belong with popular items.
            _ => Self::Popular,
        };
        self == section
    }
}
pub(crate) struct Gear {
    pub row: Recommendation,
    pub reason: String,
}

// Symmetric pairs from the zh_CN kiwi entries in 海克斯复验.csv.
const RULES: &[(i64, &str)] = &[
    (1047, "关键暴击"), (1068, "循环往复"), (1048, "珠光护手"),
    (1098, "急急小子"), (1388, "无限循环往复"), (1004, "回归基本功"),
    (3055, "终极循环往复"), (1390, "超凡邪恶"),
];
fn rule_name(id: i64, fallback: &str) -> &str {
    RULES.iter().find(|r| r.0 == id).map_or(fallback, |r| r.1)
}
fn supported(id: i64, name: &str, desc: &str) -> bool {
    if desc.is_empty() || desc.contains("待确认") || desc.contains('@') {
        return false;
    }
    let name = rule_name(id, name);
    if RULES.iter().any(|r| r.1 == name && r.0 != id) {
        return false;
    }
    match name {
        "关键暴击" => desc.contains("暴击几率"),
        "珠光护手" | "珠光手镯" | "易损" | "暴击律动" | "灵魂虹吸" | "双发快射" => {
            desc.contains("暴击")
        }
        "循环往复" | "无限循环往复" | "单曲红人" => desc.contains("技能急速"),
        "急急小子" => desc.contains("技能急速") && desc.contains("移动速度"),
        "回归基本功" => desc.contains("封印") && desc.contains("终极"),
        "终极循环往复" | "终极唤醒" | "和我一起困在这里" => {
            desc.contains("终极技能")
        }
        "灵巧" => desc.contains("攻击速度"),
        "纯粹主义者 - 术师" => desc.contains("攻击速度") && desc.contains("技能急速"),
        "伤不过三" => desc.contains("攻击") && desc.contains("3"),
        "超凡邪恶" => desc.contains("法术强度"),
        "尤里卡" => desc.contains("法术强度") && desc.contains("技能急速"),
        "升级：无尽之刃" => desc.contains("无尽之刃"),
        _ => false,
    }
}
fn pair(a: &str, b: &str) -> Option<(i8, &'static str)> {
    for (x, y) in [(a, b), (b, a)] {
        match (x, y) {
            ("回归基本功", "终极循环往复" | "终极唤醒" | "和我一起困在这里") =>
            {
                return Some((-2, "大招被封印，无法发挥大招效果"));
            }
            ("关键暴击", "珠光护手" | "珠光手镯" | "易损") => {
                return Some((1, "提高对应伤害的暴击机会"));
            }
            ("关键暴击", "灵魂虹吸" | "暴击律动" | "双发快射") => {
                return Some((1, "暴击更易触发附加效果"));
            }
            ("循环往复" | "无限循环往复" | "尤里卡", "急急小子") => {
                return Some((1, "技能急速还提供移速"));
            }
            ("循环往复" | "无限循环往复" | "尤里卡", "单曲红人") => {
                return Some((1, "更易达到每百急速增伤门槛"));
            }
            ("灵巧", "纯粹主义者 - 术师") => return Some((1, "攻速可转技能急速")),
            ("灵巧", "伤不过三") => return Some((1, "攻速有助连续三击")),
            ("超凡邪恶", "尤里卡") => return Some((1, "叠加法强还能获得急速")),
            _ => {}
        }
    }
    None
}

// Require the sampled kiwi ID. New rules also require the synced
// tooltip to corroborate the mechanism (海克斯复验.csv, 2026-12-24).
fn timing(d: &MetaSnapshot, id: i64, name: &str, round: Option<u8>) -> (i8, &'static str) {
    let Some(r @ 1..=4) = round else {
        return (0, "");
    };
    let Some(a) = d
        .assets
        .iter()
        .find(|a| a.id == id && a.icon.starts_with("augment/"))
    else {
        return (0, "");
    };
    if a.name.trim() != name || name.is_empty() || a.description.contains('@') || a.description.contains("待确认") {
        return (0, "");
    }
    let desc = &a.description;
    let (early, late) = match id {
        1390
            if desc.contains("永久获得") && desc.contains("法术强度") && desc.contains("技能") =>
        {
            if r == 2 {
                return (0, "");
            }
            (
                "早拿可多次靠技能伤害叠法强",
                "末轮靠技能伤害叠法强的时间较少",
            )
        }
        1388 if desc.contains("每次参与击杀") && desc.contains("技能急速") => {
            ("早拿可多次参与击杀叠急速", "末轮参与击杀叠急速的机会较少")
        }
        1154 if desc.contains("任务：参与击杀") && desc.contains("金铲铲") => {
            (
                "早拿有更多时间参与击杀换金铲铲",
                "末轮参与击杀任务可能来不及完成",
            )
        }
        1353
            if desc.contains("参与击杀")
                && desc.contains("最大生命值")
                && desc.contains("阵亡时损失") =>
        {
            (
                "早拿可参与击杀叠生命，阵亡掉层",
                "末轮叠生命机会少，阵亡还会掉层",
            )
        }
        1373
            if desc.contains("参与击杀")
                && desc.contains("技能急速")
                && desc.contains("移动速度")
                && desc.contains("阵亡时损失") =>
        {
            (
                "早拿可参与击杀叠急速和移速，阵亡掉层",
                "末轮叠急速和移速机会少，阵亡还会掉层",
            )
        }
        3053 if desc.contains("参与击杀") && desc.contains("永久提升") => {
            (
                "早拿可多次参与击杀永久强化技能效果",
                "末轮参与击杀强化技能的机会较少",
            )
        }
        2100 | 2116 | 2055
            if desc.contains("任务：用") && desc.contains("命中敌方英雄") =>
        {
            (
                "早拿可多次用指定技能命中英雄推进任务",
                "末轮指定技能命中任务可能来不及完成",
            )
        }
        _ => return (0, ""),
    };
    match r {
        1 | 2 => (1, early),
        4 => (-1, late),
        _ => (0, ""),
    }
}
fn affinity(name: &str, item: &str, summary: &str) -> Option<&'static str> {
    match name {
        "升级：无尽之刃" if item == "无尽之刃" => Some("装备后触发升级"),
        "珠光护手" | "珠光手镯" | "易损" | "暴击律动" | "灵魂虹吸"
            if summary.contains("暴击几率") =>
        {
            Some("补暴击几率")
        }
        "急急小子" | "单曲红人" if summary.contains("技能急速") => Some("补技能急速"),
        "尤里卡" if summary.contains("法术强度") => Some("法强提供急速"),
        "伤不过三" if summary.contains("攻击速度") => Some("攻速有助连续三击"),
        _ => None,
    }
}
impl Context {
    /// Show a checkable figure when there is no distinct recommendation.
    pub(crate) fn hud_caption(&self, p: &Pick) -> String {
        if p.rank == 0 && p.cue == Cue::None
            && p.label == "可选"
            && self.compatible
            && crate::metaui::stats_source(&self.source)
            && p.games > 0
            && let Some(rate) = self.pick_rates.get(&p.id)
        {
            return format!("总选取率 {rate:.2}%");
        }
        p.caption()
    }
    pub(crate) fn item_ids(&self) -> impl Iterator<Item = i64> + '_ {
        self.items.iter().flat_map(|r| r.ids.iter().copied())
    }

    // Build once per snapshot/hero/band. Only retain this hero and relevant assets.
    pub fn new(h: &ChampionMeta, d: &MetaSnapshot, s: &MetaSnapshot) -> Self {
        let patch = &s.patch_version;
        let bands = std::iter::once(("", &s.champions))
            .chain(s.bands.iter().map(|(k, v)| (k.as_str(), v)))
            .filter(|(_, rows)| {
                let mut matches = rows.iter().filter(|x| x.id == h.id);
                let Some(row) = matches.next() else {
                    return false;
                };
                matches.next().is_none()
                    && (std::ptr::eq(row, h) || {
                        let normalize = |x: &ChampionMeta| {
                            let mut copy = x.clone();
                            for a in &mut copy.augments {
                                a.win_rate = 0.;
                            }
                            copy.augments.sort_by_key(|a| a.id);
                            copy
                        };
                        normalize(row) == normalize(h)
                    })
            });
        let band = bands
            .max_by_key(|(_, rows)| rows.iter().any(|x| std::ptr::eq(x, h)))
            .map(|(k, _)| k);
        let compatible = band.is_some()
            && h.id > 0
            && crate::pairs::version(&d.patch_version, patch);
        let data = band.and_then(|b| super::kit(s, b, h.id));
        let items = band
            .and_then(|b| super::equipment_rows(s, b, h.id))
            .map(|rows| rows.into_owned())
            .unwrap_or_default();
        let mut hero = h.clone();
        hero.augments.sort_by_key(|a| a.id);
        let mut dict = MetaSnapshot {
            patch_version: d.patch_version.clone(),
            source: d.source.clone(),
            dictionary_revision: d.dictionary_revision,
            updated_at: d.updated_at,
            kit: Default::default(),
            bands: Default::default(),
            champions: vec![],
            equipment: Default::default(),
            assets: vec![],
        };
        dict.assets.extend(
            d.assets
                .iter()
                .filter(|a| a.icon.starts_with("augment/") || a.icon.starts_with("item/"))
                .cloned(),
        );
        let profile = if compatible {
            priority::Profile::new(h, d, s, band.unwrap_or(""))
        } else {
            Default::default()
        };
        let data = data.filter(|_| compatible);
        let card_stats = data.map(|x| card_stats(h, d, s, x)).unwrap_or_default();
        Self {
            skills: data
                .map(|d| {
                    let mut rows = d.skills.iter().collect::<Vec<_>>();
                    rows.sort_by(|a, b| {
                        b.pick_rate
                            .total_cmp(&a.pick_rate)
                            .then(b.win_rate.total_cmp(&a.win_rate))
                    });
                    rows.into_iter()
                        .take(3)
                        .map(|r| overlay_ocr::companion::HudSkillOrder {
                            order: r.order.clone(),
                            win_rate: r.win_rate,
                            pick_rate: r.pick_rate,
                            games: r.games,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            pick_rates: h
                .augments
                .iter()
                .filter_map(|a| Some((a.id, super::native_card(data?, a)?.pick_rate)))
                .collect(),
            stages: data.map(|x| x.stages.clone()).unwrap_or_default(),
            combos: data.map(|x| x.combos.clone()).unwrap_or_default(),
            card_stats,
            hero,
            profile,
            dict,
            items,
            band: band.unwrap_or("").into(),
            source: s.source.clone(),
            patch: patch.clone(),
            compatible,
        }
    }
    pub(crate) fn round_max(&self) -> u8 {
        self.stages
            .keys()
            .next_back()
            .copied()
            .unwrap_or_default()
            .max(8)
    }

    pub(crate) fn stage_line(&self, n: u8, id: i64) -> Option<String> {
        let row = self.stage(n, id)?;
        Some(format!(
            "第{n}轮 {} #{} · 选{:.1}% · 胜{} · {}",
            row.tier,
            row.rank,
            row.pick_rate,
            win(row.win_rate, self.hero.win_rate),
            compact_games(row.games)
        ))
    }

    fn combo(&self, id: i64, other: i64) -> Option<&Recommendation> {
        self.combos.iter().find(|r| {
            r.games > 0
                && (0.0..=100.).contains(&r.win_rate)
                && (r.ids == [id, other] || r.ids == [other, id])
        })
    }

    pub(crate) fn pair_hint(
        &self,
        held: &[i64],
        id: i64,
        joint: &crate::joint::Stats,
    ) -> Option<(u8, String)> {
        if !self.compatible || held.contains(&id) || held.is_empty() {
            return None;
        }
        let d = &self.dict;
        let candidate = title(d, id)?;
        let valid = |id, name| {
            d.assets.iter().any(|a| {
                a.id == id && a.icon.starts_with("augment/") && supported(id, name, &a.description)
            })
        };
        if let Some((name, row)) = held
            .iter()
            .filter_map(|&other| Some((title(d, other)?, self.combo(id, other)?)))
            .max_by_key(|(_, r)| r.games)
        {
            return Some((
                0,
                format!(
                    "配 {name} · 胜{} · {}",
                    win(row.win_rate, self.hero.win_rate),
                    compact_games(row.games)
                ),
            ));
        }
        if valid(id, candidate)
            && let Some((name, (weight, reason))) = held
                .iter()
                .filter_map(|&other| {
                    let name = title(d, other)?;
                    if !valid(other, name) {
                        return None;
                    }
                    Some((
                        name,
                        pair(rule_name(id, candidate), rule_name(other, name))?,
                    ))
                })
                .min_by_key(|(_, (weight, _))| *weight)
        {
            return Some((
                1,
                if weight < 0 {
                    format!("与 {name} 冲突 · {reason}")
                } else {
                    format!("配 {name} · {reason}")
                },
            ));
        }
        let (name, n) = held
            .iter()
            .filter_map(|&other| {
                let n = joint.cards.get(&(id.min(other), id.max(other)))?;
                n.strong().then_some((title(d, other)?, n))
            })
            .max_by_key(|(_, n)| n.games)?;
        Some((
            2,
            format!(
                "配 {name} · 个人胜{} · {}场",
                win(100. * n.wins as f64 / n.games as f64, self.hero.win_rate),
                compact_games(n.games)
            ),
        ))
    }

    #[cfg(test)]
    pub(crate) fn overall_rate(&self, id: i64) -> Option<f64> {
        self.hero
            .augments
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.win_rate)
    }
    pub(crate) fn stage(&self, round: u8, id: i64) -> Option<&core_model::KitAugment> {
        self.stages
            .get(&round)?
            .iter()
            .find(|row| row.id == id && row.games > 0)
    }
    pub fn advise(
        &self,
        ids: &[i64],
        held: &[i64],
        round: Option<u8>,
        owned: Option<&[i64]>,
    ) -> Advice {
        self.advise_page(ids, held, round, owned, None)
    }
    pub(crate) fn advise_page(
        &self,
        ids: &[i64],
        held: &[i64],
        round: Option<u8>,
        owned: Option<&[i64]>,
        page: Option<ShopPage>,
    ) -> Advice {
        let d = &self.dict;
        let h = &self.hero;
        let known = held
            .iter()
            .copied()
            .filter_map(|id| Some((id, title(d, id)?)))
            .filter(|&(id, _)| id > 0 && held.iter().filter(|&&x| x == id).count() == 1)
            .collect::<Vec<_>>();
        let active = known
            .iter()
            .copied()
            .filter(|&(id, n)| {
                d.assets.iter().any(|a| {
                    a.id == id && a.icon.starts_with("augment/") && supported(id, n, &a.description)
                })
            })
            .collect::<Vec<_>>();
        let mut picks = Vec::new();
        let mut signals = Vec::new();
        for (&id, score) in ids.iter().zip(score_choices(h, d, ids)) {
            let mut evidence = priority::Signals::default();
            let mut p = Pick {
                id,
                label: score.label,
                cue: Cue::None,
                rank: 0,
                recommendation: "",
                games: 0,

                reason: String::new(),
            };
            if !self.compatible {
                p.label = "版本或分段不符";
            } else if held.contains(&id) {
                p.label = "已持有";
            } else if id > 0 && ids.iter().filter(|&&x| x == id).count() == 1 {
                if score.label != "暂无数据"
                    && let Some(a) = h.augments.iter().find(|a| a.id == id)
                {
                    p.games = a.games;
                }
                if let Some(name) = title(d, id) {
                    let mut reasons = vec![];
                    let (phase, t) = timing(d, id, name, round);
                    evidence.phase = phase;
                    if !t.is_empty() {
                        p.label = if phase > 0 {
                            "早期成长"
                        } else {
                            "成长时间短"
                        };
                        reasons.push(t.to_owned());
                    }
                    if let Some(a) = d
                        .assets
                        .iter()
                        .find(|a| a.id == id && a.icon.starts_with("augment/"))
                    {
                        if !a.description.trim().is_empty()
                            && !a.description.contains("待确认")
                            && !a.description.contains('@')
                            && t.is_empty()
                        {
                            let desc = a.description.trim();
                            if p.label == "可选" {
                                p.label = if desc.contains("下一次普攻")
                                    || desc.contains("普攻命中时")
                                {
                                    "普攻触发"
                                } else if desc.contains("任务：") {
                                    "任务奖励"
                                } else if desc.contains("技能伤害可以暴击") {
                                    "技能暴击"
                                } else if desc.contains("获得暴击几率") {
                                    "提高暴击"
                                } else if desc.contains("获得技能急速") {
                                    "技能急速"
                                } else {
                                    "可选"
                                };
                            }
                            let mut short = desc.chars().take(32).collect::<String>();
                            if desc.chars().count() > 32 {
                                short.push('…');
                            }
                            reasons.push(short);
                        }
                        if supported(id, name, &a.description) {
                            for &(other, b) in &active {
                                if let Some((w, msg)) = pair(rule_name(id,name), rule_name(other,b)) {
                                    if w < 0 {
                                        evidence.conflict = true;
                                        p.label = "机制冲突";
                                        reasons.insert(0, format!("{b}：{msg}"));
                                    } else {
                                        evidence.linked = true;
                                        if p.label != "机制冲突" {
                                            p.label = "已选联动";
                                        }
                                        reasons.insert(0, format!("{b}：{msg}"));
                                    }
                                }
                            }
                            if let Some((item, why)) =
                                owned.unwrap_or_default().iter().find_map(|&item| {
                                    let mut entries = d
                                        .assets
                                        .iter()
                                        .filter(|x| x.id == item && x.icon.starts_with("item/"));
                                    let x = entries.next()?;
                                    if entries.next().is_some() {
                                        return None;
                                    }
                                    Some((&x.name, affinity(name, &x.name, &x.summary)?))
                                })
                            {
                                evidence.gear = true;
                                reasons.insert(0, format!("已有{item}：{why}"));
                                if !matches!(
                                    p.label,
                                    "机制冲突" | "已选联动" | "早期成长" | "成长时间短"
                                ) {
                                    p.label = "装备联动";
                                }
                            }
                        }
                    }
                    if score.label == "低样本" && p.label != "低样本" {
                        reasons.push("低样本".into());
                    }
                    if let Some(n) = round
                        && let Some(row) = self.stage(n, id)
                    {
                        if (0.0..=100.).contains(&row.win_rate) {
                            let confidence = row.games as f64 / (row.games as f64 + 200.);
                            if row.games > 0 { evidence.round_delta = Some((row.win_rate - h.win_rate) * confidence); }
                        }
                        reasons.push(format!("第{n}轮 · {}", super::kit_line(row)));
                    }
                    for &(other, name) in &known {
                        if let Some(row) = self.combo(id, other) {
                            evidence.combo.0 += row.win_rate * row.games as f64;
                            evidence.combo.1 += row.games;
                            reasons.push(format!("与{name}组合 · {}", super::combo_line(row)));
                        }
                    }
                    p.reason = reasons.join(" · ");
                }
            }
            signals.push(evidence);
            picks.push(p);
        }
        if self.compatible {
            self.profile.mark(&mut picks, &signals);
        }
        let equipment = if self.compatible {
            self.gear(&known, &active, owned.unwrap_or_default(), page)
        } else {
            vec![]
        };
        let order = priority::rank(h, &mut picks, &signals);
        Advice { picks, order, equipment }
    }
    fn gear(
        &self,
        known: &[(i64, &str)],
        active: &[(i64, &str)],
        owned: &[i64],
        page: Option<ShopPage>,
    ) -> Vec<Gear> {
        let mut rows = vec![];
        for r in &self.items {
            // Deduplicate within the displayed page. A completed pair must not
            // hide the same single item from the popular equipment page.
            if page.is_some_and(|p| !p.contains(r))
                || r.games == 0
                || (r.augment.is_none() && !(0.0..=100.).contains(&r.win_rate))
                || (r.group == "海克斯专属出装" && r.augment.is_none())
                || r.ids.is_empty()
                || r.ids.iter().any(|id| *id <= 0)
                || r.ids.iter().all(|id| owned.contains(id))
            {
                continue;
            }
            let (priority, reason) = if let Some(id) = r.augment {
                let Some((_, name)) = known.iter().find(|x| x.0 == id) else {
                    continue;
                };
                (0, format!("专属·{name}"))
            } else {
                let affinity = r
                    .ids
                    .iter()
                    .filter(|id| !owned.contains(id))
                    .find_map(|id| {
                        let mut entries = self
                            .dict
                            .assets
                            .iter()
                            .filter(|a| a.id == *id && a.icon.starts_with("item/"));
                        let a = entries.next()?;
                        if entries.next().is_some() {
                            return None;
                        }
                        active.iter().find_map(|(id, name)| {
                            affinity(rule_name(*id, name), &a.name, &a.summary)
                                .map(|why| format!("通用·机制·{name}：{why}"))
                        })
                    });
                affinity.map_or((2, "通用".into()), |s| (1, s))
            };
            rows.push((priority, r, reason));
        }
        // Sort before deduplication so the best supported build survives.
        rows.sort_by(|(ka, a, _), (kb, b, _)| {
            ka.cmp(kb).then_with(|| {
                smoothed(b.win_rate, b.games, self.hero.win_rate)
                    .total_cmp(&smoothed(a.win_rate, a.games, self.hero.win_rate))
            }).then(b.games.cmp(&a.games))
        });
        let mut seen = std::collections::BTreeSet::new();
        let mut depth = std::collections::BTreeMap::new();
        let mut ranked = vec![];
        for (priority, r, reason) in rows {
            let mut key = r
                .ids
                .iter()
                .copied()
                .filter(|id| !owned.contains(id))
                .collect::<Vec<_>>();
            key.sort_unstable();
            if !seen.insert(key) {
                continue;
            }
            // Interleave groups only in the combined main-window overview.
            let n = depth
                .entry((r.augment.is_some(), r.group.as_str()))
                .or_insert(0usize);
            ranked.push((
                (*n, priority),
                Gear {
                    row: r.clone(),
                    reason,
                },
            ));
            *n += 1;
        }
        if page.is_none() {
            ranked.sort_by_key(|x| x.0);
        }
        ranked.into_iter().map(|(_, g)| g).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn simulation_order_preserves_input_slots() {
        let c = context();
        for ids in [&[1098, 1068, 1047][..], &[1098, 1068, 1047, 0][..]] {
            let a = c.advise(ids, &[], None, None);
            assert_eq!(a.picks.iter().map(|p| p.id).collect::<Vec<_>>(), ids);
            assert_eq!(&a.order[..3], &[1, 2, 0]);
            assert!(a.picks[1].caption().starts_with("首选"));
            assert_eq!(a.picks[2].recommendation, "次选");
            assert_eq!(a.picks[0].recommendation, "建议重随");
        }
    }
    fn context() -> Context {
        let mut d = meta_data::dictionary();
        let mut s = meta_data::sample();
        d.patch_version = "16.24.1".into();
        s.patch_version = "16.24".into();
        let h = &mut s.champions[0];
        h.games = 10000;
        h.win_rate = 50.;
        h.augments.clear();
        for (id, name, rate) in [
            (1047, "关键暴击", 51.),
            (1068, "循环往复", 51.5),
            (1048, "珠光护手", 44.),
            (1098, "急急小子", 43.),
            (1388, "无限循环往复", 51.),
            (1004, "回归基本功", 55.),
            (3055, "终极循环往复", 55.),
        ] {
            let mut a = d.assets[0].clone();
            a.description = match id {
                1047 => "获得暴击几率",
                1048 => "技能伤害可以暴击",
                1068 => "技能急速",
                1098 => "技能急速提供移动速度",
                1388 => "每次参与击杀获得技能急速",
                1004 => "封印终极技能",
                _ => "终极技能",
            }
            .into();
            a.id = id;
            a.name = name.into();
            a.icon = "augment/test".into();
            d.assets.push(a);
            h.augments.push(core_model::AugmentMeta {
                id,
                games: 900,
                win_rate: rate,
                low_sample: false,
            });
        }
        let row = |id, augment| Recommendation {
            ids: vec![id],
            games: 300,
            augment,
            ..Default::default()
        };
        s.equipment.insert(
            h.id,
            vec![
                row(3031, None),
                row(3031, Some(1048)),
                row(3158, Some(1098)),
            ],
        );
        Context::new(&s.champions[0], &d, &s)
    }
    #[test]
    fn stable_effects_and_inventory() {
        let mut c = context();
        let mut item = c.dict.assets[0].clone();
        item.icon = "item/test".into();
        item.name = "暴击装备".into();
        item.id = 888888;
        item.summary = "暴击几率".into();
        c.dict.assets.push(item);
        let view = |c: &Context| {
            let a = c.advise(
                &[1048, 1388, 1068, 999999],
                &[1098],
                Some(4),
                Some(&[888888]),
            );
            (
                a.picks
                    .into_iter()
                    .map(|p| (p.id, p.label, p.reason, p.games))
                    .collect::<Vec<_>>(),
                a.equipment
                    .into_iter()
                    .map(|g| (g.row.ids, g.reason))
                    .collect::<Vec<_>>(),
            )
        };
        let before = view(&c);
        assert!(before.0[0].2.contains("已有暴击装备"));
        assert!(before.0[1].2.contains("末轮"));
        assert!(before.0[2].2.contains("急急小子"));
        assert_eq!(before.0[3].1, "暂无数据");
        for v in [0., 100., f64::NAN] {
            for a in &mut c.hero.augments {
                a.win_rate = v;
            }
            c.hero.augments.reverse();
            for r in &mut c.items {
                if r.augment.is_some() {
                    r.win_rate = v;
                }
            }
            assert_eq!(before, view(&c));
        }
        c.dict
            .assets
            .iter_mut()
            .find(|x| x.id == 1048 && x.icon.starts_with("augment/"))
            .unwrap()
            .description = "获得护甲".into();
        assert!(!view(&c).0[0].2.contains("暴击装备"));
    }
    #[test]
    fn swap() {
        let c = context();
        let get = |id| c.advise(&[1047, 1068], &[id], None, None);
        let a = get(1048);
        let b = get(1098);
        assert_eq!(a.picks[0].label, "已选联动");
        assert_eq!(b.picks[1].label, "已选联动");
        assert_eq!(a.equipment.len(), 1);
        assert_eq!(a.equipment[0].row.augment, Some(1048));
        assert_eq!(b.equipment[0].row.ids, [3158]);
        assert!(
            c.advise(&[], &[1048], None, Some(&[3031]))
                .equipment
                .is_empty()
        );
    }
    #[test]
    fn dynamic_stages_and_pair_priority() {
        let mut c = context();
        let mut j = crate::joint::Stats::default();
        j.cards.insert(
            (1047, 1048),
            crate::joint::Count {
                games: 25,
                wins: 25,
            },
        );
        assert_eq!(c.pair_hint(&[1048], 1047, &j).unwrap().0, 1);
        assert!(c.pair_hint(&[1004], 3055, &j).unwrap().1.contains("冲突"));
        c.combos.push(Recommendation {
            ids: vec![1048, 1047],
            games: 195000,
            win_rate: 53.4,
            ..Default::default()
        });
        assert_eq!(
            c.pair_hint(&[1048], 1047, &j).unwrap().1,
            "配 珠光护手 · 胜53.4%(+3.4%) · 19.5万"
        );
        j.cards.insert(
            (1047, 1068),
            crate::joint::Count {
                games: 25,
                wins: 25,
            },
        );
        assert_eq!(
            c.pair_hint(&[1068], 1047, &j).unwrap().1,
            "配 循环往复 · 个人胜100.0%(+50.0%) · 25场"
        );
        let row = core_model::KitAugment {
            id: 1047,
            tier: "A".into(),
            rank: 3,
            games: 9999,
            pick_rate: 1.,
            win_rate: 49.,
        };
        c.stages.insert(4, vec![row.clone()]);
        assert!(c.stage_line(5, 1047).is_none());
        c.stages.insert(5, vec![row.clone()]);
        c.stages.insert(10, vec![row]);
        assert_eq!(c.round_max(), 10);
        assert_eq!(
            c.stage_line(5, 1047).unwrap(),
            "第5轮 A #3 · 选1.0% · 胜49.0%(-1.0%) · 9999"
        );
    }
    #[test]
    fn round_and_conflict() {
        let c = context();
        let get = |r| c.advise(&[1388, 1068], &[], r, None);
        assert_eq!(get(Some(1)).picks[0].label, "早期成长");
        assert_eq!(get(Some(4)).picks[0].label, "成长时间短");
        assert_eq!(get(None).picks[0].label, "技能急速");
        assert_eq!(
            c.advise(&[3055, 1068], &[1004], None, None).picks[0].label,
            "机制冲突"
        );
    }
    #[test]
    fn generic_and_band() {
        let c = context();
        let mut s = meta_data::sample();
        s.patch_version = c.patch.clone();
        s.bands.insert("high".into(), vec![c.hero.clone()]);
        s.champions[0] = c.hero.clone();
        let mut d = c.dict;
        d.assets.retain(|a| !a.icon.starts_with("item/"));
        let mut item = d.assets[0].clone();
        item.id = 3031;
        item.icon = "item/test".into();
        item.summary = "25%暴击几率".into();
        d.assets.push(item);
        s.equipment.insert(
            c.hero.id,
            vec![
                Recommendation {
                    ids: vec![3158],
                    games: 100,
                    ..Default::default()
                },
                c.items[0].clone(),
            ],
        );
        s.kit
            .bands
            .entry("high".into())
            .or_default()
            .entry(c.hero.id)
            .or_default()
            .equipment = s.equipment.remove(&c.hero.id).unwrap();
        let ctx = Context::new(&s.bands["high"][0], &d, &s);
        assert_eq!(ctx.band, "high");
        assert_eq!(ctx.source, s.source);
        let a = ctx.advise(&[1047], &[1048], None, None);
        assert_eq!(a.picks[0].id, 1047);
        assert_eq!(a.equipment[0].row.ids, [3031]);
        assert!(a.equipment[0].reason.contains("机制"));
        assert_eq!(
            ctx.advise(&[], &[], None, None).equipment[0].row.ids,
            [3158]
        );
    }
    #[test]
    fn guardrails() {
        let mut c = context();
        let get = |c: &Context| c.advise(&[1048, 1098], &[], None, None);
        let a = get(&c);
        assert_eq!(a.picks[0].label, "技能暴击");
        c.hero.augments[2].low_sample = true;
        assert_eq!(get(&c).picks[0].games, 900);
        assert_eq!(get(&c).picks[1].label, "可选");
        assert_eq!(
            c.advise(&[1068, 1068], &[], None, None).picks[0].label,
            "暂无数据"
        );
        let mut s = meta_data::sample();
        s.patch_version = "16.2".into();
        s.champions[0] = c.hero.clone();
        let bad = Context::new(&c.hero, &c.dict, &s);
        assert!(!bad.compatible);
        assert!(
            get(&bad)
                .picks
                .iter()
                .all(|p| p.label == "版本或分段不符" && p.reason.is_empty())
        );
    }
    #[test]
    fn mainstream_starter_beats_sparse_outlier() {
        let mut c = context();
        c.hero.win_rate = 55.7;
        c.items.clear();
        for group in ["出门装", "鞋子", "核心三件套", "热门装备"] {
            for (id, games, win_rate) in [(1, 117, 76.1), (2, 13759, 64.3)] {
                c.items.push(Recommendation {
                    group: group.into(),
                    ids: vec![id],
                    games,
                    win_rate,
                    ..Default::default()
                });
            }
        }
        let mut view = Default::default();
        c.hud_loadout(
            &mut view,
            &[],
            &Default::default(),
            &Default::default(),
            &Default::default(),
        );
        assert_eq!(view.starters[0].games, 13759);
        assert_eq!(view.cores[0].games, 13759);
        assert_eq!(view.boots[0].games, 13759);
        assert_eq!(view.popular[0].games, 13759);
        assert_eq!(
            c.gear(&[], &[], &[], Some(ShopPage::Starter))[0].row.games,
            13759
        );
    }

    #[test]
    fn visible_shop() {
        let mut c = context();
        c.items.clear();
        assert!(c.advise(&[], &[], None, None).equipment.is_empty());
        let add = |group: &str, ids: Vec<i64>, augment| Recommendation {
            group: group.into(),
            ids,
            augment,
            games: 501,
            win_rate: 52.,
            ..Default::default()
        };
        for i in 1..10 {
            c.items.push(add("核心三件套", vec![100, 200, i], None));
        }
        for i in 11..20 {
            c.items.push(add("海克斯专属出装", vec![i], Some(1048)));
        }
        for (group, id) in [
            ("出门装", 21),
            ("热门装备", 11),
            ("热门装备", 22),
            ("鞋子", 23),
            ("核心装备", 24),
            ("核心装备", 1),
        ] {
            c.items.push(add(group, vec![id], None));
        }
        c.items.push(add("海克斯专属出装", vec![30], Some(1098)));
        let mut item = c.dict.assets[0].clone();
        item.id = 24;
        item.icon = "item/test".into();
        item.summary = "暴击几率".into();
        c.dict.assets.retain(|a| a.id != 24);
        c.dict.assets.push(item);
        let get = |id| c.advise(&[], &[id], None, Some(&[100, 200])).equipment;
        let a = get(1048);
        assert_eq!(
            a.iter()
                .take(6)
                .map(|g| *g.row.ids.last().unwrap())
                .collect::<Vec<_>>(),
            [11, 24, 1, 21, 22, 23]
        );
        assert!(a[1].reason.contains("机制"));
        assert_eq!(a[2].row.ids, [100, 200, 1]);
        assert_eq!(a[2].row.games, 501);
        assert_eq!(a[2].row.win_rate, 52.);
        let page = |tab| {
            c.advise_page(&[], &[1048], None, Some(&[100, 200]), Some(tab))
                .equipment
        };
        assert_eq!(page(ShopPage::Starter)[0].row.ids, [21]);
        assert_eq!(page(ShopPage::Boots)[0].row.ids, [23]);
        assert_eq!(page(ShopPage::Core).len(), 9);
        assert!(page(ShopPage::Core).iter().all(|g| g.row.ids.len() == 3));
        let popular = page(ShopPage::Popular);
        assert!(popular.iter().any(|g| g.row.ids == [1]));
        assert!(popular.iter().all(|g| g.row.ids.len() == 1));
        assert_eq!(popular[0].row.augment, Some(1048));
        assert_eq!(popular.iter().filter(|g| g.row.ids == [11]).count(), 1);
        assert_eq!(a.iter().filter(|g| g.row.ids.ends_with(&[1])).count(), 1);
        let b = get(1098);
        assert_eq!(b[0].row.ids, [30]);
        assert!(b[1..].iter().all(|g| g.reason == "通用"));
        assert!(
            c.advise(&[], &[1048], None, Some(&[11]))
                .equipment
                .iter()
                .all(|g| g.row.ids != [11])
        );
    }
    #[test]
    fn timing_requires_matching_identity_and_effect() {
        let mut c = context();
        let mut a = c.dict.assets[0].clone();
        a.id = 1154;
        a.name = "海牛阿福的勇士".into();
        a.icon = "augment/test".into();
        a.description = "任务：参与击杀18次。奖励：获得金铲铲。".into();
        c.dict.assets.push(a);
        let mut stat = c.hero.augments[0].clone();
        stat.id = 1154;
        c.hero.augments.push(stat);
        let get = |c: &Context, r| c.advise(&[1154, 1068], &[], r, None).picks;
        for r in [1, 2] {
            assert_eq!(get(&c, Some(r))[0].label, "早期成长");
        }
        for r in [None, Some(3), Some(0), Some(5)] {
            let p = get(&c, r);
            assert_eq!(p[0].label, "任务奖励");
        }
        let late = get(&c, Some(4));
        assert!(late[0].reason.contains("来不及"));

        assert_eq!(timing(&c.dict, 1388, "海牛阿福的勇士", Some(1)), (0, ""));
        c.dict.assets.last_mut().unwrap().name = "新版任务".into();
        assert_eq!(get(&c, Some(1))[0].label, "早期成长");
        c.dict.assets.last_mut().unwrap().description = "参与击杀后获得移速".into();
        assert_eq!(get(&c, Some(1))[0].label, "可选");
    }
}

#[test]
fn displayed_rates_rank_before_rounding() {
    let mut s = meta_data::sample();
    s.source = "aramkit".into();
    s.patch_version = "16.24".into();
    s.assets.clear();
    let h = &mut s.champions[0];
    h.games = 10000;
    h.win_rate = 50.;
    h.augments.clear();
    for (i, rate) in [53., 53., 52.99, 60., 70.].into_iter().enumerate() {
        let id = i as i64 + 1;
        h.augments.push(core_model::AugmentMeta {
            id,
            games: 800,
            low_sample: i == 4,
            win_rate: rate,
        });
        s.assets.push(core_model::Asset {
            id,
            name: id.to_string(),
            icon: "augment/test".into(),
            rarity: Some(if i == 3 { "gold" } else { "silver" }.into()),
            description: String::new(),
            summary: String::new(),
            price: None,
        });
    }
    let data = s
        .kit
        .bands
        .entry("all".into())
        .or_default()
        .entry(h.id)
        .or_default();
    data.augments = h
        .augments
        .iter()
        .map(|a| core_model::KitAugment {
            id: a.id,
            tier: "A".into(),
            rank: 7,
            pick_rate: 3.25,
            win_rate: a.win_rate,
            games: a.games,
        })
        .collect();
    let check = |s: &MetaSnapshot| Context::new(&s.champions[0], s, s).card_stats;
    let m = check(&s);
    assert_eq!(m.len(), 5);
    assert_eq!(m[&1], m[&2]);
    assert_eq!(m[&1].tier_rank, "A #7");
    assert!(m[&1].subtitle.starts_with("选取 3.25%"));
    assert!(m[&1].overall.ends_with("银色 2/4 · 800场"));
    assert!(m[&3].overall.ends_with("银色 4/4 · 800场"));
    assert!(m[&4].overall.ends_with("金色 1/1 · 800场"));
    let mut d = s.clone();
    d.patch_version = "16.23".into();
    assert!(Context::new(&s.champions[0], &d, &s).card_stats.is_empty());
    s.assets.push(s.assets[0].clone());
    assert!(!check(&s).contains_key(&1));
    s.assets.retain(|x| x.id != 3);
    assert!(!check(&s).contains_key(&3));
}

impl Context {
    pub(crate) fn hero_id(&self) -> i64 {
        self.hero.id
    }

    pub(crate) fn hud_loadout(
        &self,
        view: &mut overlay_ocr::companion::GameHudView,
        owned: &[i64],
        joint: &crate::joint::Stats,
        names: &std::collections::HashMap<i64, String>,
        icons: &crate::icons::HudIconProvider,
    ) {
        use overlay_ocr::companion::{HudAugmentChip, HudBuildRow, HudItemChip, HudSynergyRow};
        if !self.compatible {
            return;
        }
        view.skill_orders = self.skills.clone();
        let item = |id, win_rate, games| HudItemChip {
            id,
            name: names
                .get(&id)
                .or_else(|| joint.items.get(&id))
                .cloned()
                .unwrap_or_else(|| format!("#{id}")),
            owned: owned.contains(&id),
            win_rate,
            games,
            icon: icons.get("item", id),
        };
        // The legacy gear list hides owned rows and drops duplicate triggers.
        // Merge the underlying recommendations before either display filter.
        let mut merged = std::collections::BTreeMap::<i64, HudSynergyRow>::new();
        let mut add = |aug, id, rate: f64, games| {
            let Some(a) = view.held.iter().find(|a| a.id == aug) else {
                return;
            };
            if games == 0 || id <= 0 || !(0.0..=100.).contains(&rate) {
                return;
            }
            let row = merged.entry(id).or_insert_with(|| HudSynergyRow {
                item: item(id, None, 0),
                ..Default::default()
            });
            if !row.triggers.iter().any(|t| t.id == aug) {
                row.triggers.push(HudAugmentChip {
                    id: aug,
                    name: a.name.clone(),
                    rarity: a.rarity,
                    icon: a.icon.clone(),
                });
            }
            // Keep the largest single sample, never pool overlapping populations.
            if games > row.games {
                row.games = games;
                row.win_rate = rate;
                row.item.games = games;
                row.item.win_rate = Some(rate)
            }
        };
        for (&(aug, id), &(rate, games, _)) in &joint.public {
            add(aug, id, rate, games)
        }
        for (&(aug, id), n) in &joint.gear {
            if n.games > 0 {
                add(aug, id, 100. * n.wins as f64 / n.games as f64, n.games)
            }
        }
        for r in &self.items {
            if r.games == 0
                || r.ids.is_empty()
                || r.ids.iter().any(|&id| id <= 0)
                || !(0.0..=100.).contains(&r.win_rate)
            {
                continue;
            }
            if let Some(aug) = r.augment {
                for &id in &r.ids {
                    add(aug, id, r.win_rate, r.games)
                }
                continue;
            }
            if r.group == "海克斯专属出装" {
                continue;
            }
            let chips = r
                .ids
                .iter()
                .map(|&id| item(id, (r.ids.len() == 1).then_some(r.win_rate), r.games));
            if ShopPage::Starter.contains(r) || ShopPage::Core.contains(r) {
                let row = HudBuildRow {
                    items: chips.collect(),
                    win_rate: r.win_rate,
                    games: r.games,
                };
                if ShopPage::Starter.contains(r) {
                    view.starters.push(row)
                } else {
                    view.cores.push(row)
                }
            } else if ShopPage::Boots.contains(r) {
                view.boots.extend(chips)
            } else {
                view.popular.extend(chips)
            }
        }
        for rows in [&mut view.starters, &mut view.cores] {
            rows.sort_by(|a,b| smoothed(b.win_rate,b.games,self.hero.win_rate)
                .total_cmp(&smoothed(a.win_rate,a.games,self.hero.win_rate)));
        }
        for rows in [&mut view.boots, &mut view.popular] {
            rows.sort_by(|a,b| smoothed(b.win_rate.unwrap_or(self.hero.win_rate),b.games,self.hero.win_rate)
                .total_cmp(&smoothed(a.win_rate.unwrap_or(self.hero.win_rate),a.games,self.hero.win_rate)));
        }
        view.synergies = merged.into_values().collect();
        view.synergies.sort_by(|a, b| {
            (a.games < 50)
                .cmp(&(b.games < 50))
                .then_with(|| {
                    smoothed(b.win_rate, b.games, self.hero.win_rate).total_cmp(&smoothed(
                        a.win_rate,
                        a.games,
                        self.hero.win_rate,
                    ))
                })
                .then(b.games.cmp(&a.games))
        });
        view.synergy_count = view.synergies.len();
    }
}

pub(crate) fn smoothed(rate: f64, games: u64, base: f64) -> f64 {
    const PRIOR: f64 = 300.;
    (rate * games as f64 + base * PRIOR) / (games as f64 + PRIOR)
}
#[test]
fn core_beats_sparse_synergy() {
    assert!(smoothed(55.5, 10000, 50.) > smoothed(57.1, 56, 50.));
}
