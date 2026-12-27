use super::Ui;
use serde::Deserialize;
use std::sync::LazyLock;

include!("hero_index.rs");
const KEYS: [&str; 4] = ["Q", "W", "E", "R"];
#[derive(Deserialize)]
struct Spell {
    name: String,
    cd: Vec<f64>,
    note: String,
}
#[derive(Deserialize)]
struct Hero {
    id: i64,
    key: String,
    name: String,
    title: String,
    spells: [Spell; 4],
}
static HEROES: LazyLock<Vec<Hero>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("archmage.json")).expect("embedded spell table")
});
impl Hero {
    fn matches(&self, q: &str) -> bool {
        self.name.contains(q)
            || self.title.contains(q)
            || self.key.to_lowercase().contains(q)
            || INDEX
                .iter()
                .any(|(id, _, _, aliases)| *id == self.id && aliases.contains(q))
    }
}

// Fixed point for seconds and haste. The input cap keeps every product within u128.
const S: u128 = 1_000_000;
fn parse(s: &str) -> Option<u128> {
    let (whole, frac) = match s.split_once('.') {
        Some((_, "")) => return None,
        Some(pair) => pair,
        None => (s, ""),
    };
    if whole.is_empty()
        || frac.len() > 6
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let n = whole
        .parse::<u128>()
        .ok()?
        .checked_mul(S)?
        .checked_add(format!("{frac:0<6}").parse().ok()?)?;
    (n <= S * S).then_some(n)
}
fn seconds(n: u128, d: u128) -> String {
    let ms = (1000 * n + d / 2) / d;
    if ms == 0 && n > 0 {
        return "<0.001".into();
    }
    format!("{}.{:03}", ms / 1000, ms % 1000)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}
#[derive(Debug)]
struct ResultRow {
    cd: String,
    refund: String,
    left: String,
    need: u128,
    gap: u128,
}
fn threshold(source: u128, target: u128) -> u128 {
    let refund = 3 * source;
    (target * 1000)
        .saturating_sub(100 * refund)
        .div_ceil(refund)
}
// Keep sub-micro haste from the API separate from editable six-place text.
// At the manual limits, even 1000 * rest fits in u128.
const H: u128 = 10_000_000_000_000_000;
fn observed(n: f64) -> u128 {
    // Beyond the largest attainable threshold every direction is ready.
    let n = n.min(threshold(1, S * S) as f64);
    n.trunc() as u128 * H + (n.fract() * H as f64).round() as u128
}
fn display_haste(n: f64) -> String {
    format!("{n:.6}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}
fn remaining(source: u128, target: u128, haste: u128) -> u128 {
    (target * 1000 * H).saturating_sub((3 * source).saturating_mul(100 * H + haste))
}
fn gap(source: u128, target: u128, haste: u128) -> u128 {
    remaining(source, target, haste).div_ceil(3 * source * H)
}
fn direction(source: u128, target: u128, haste: u128) -> ResultRow {
    let den = 100 * H + haste;
    let refund = 3 * source;
    let rest = remaining(source, target, haste);
    ResultRow {
        cd: seconds(target * 100 * (H / S), den),
        refund: seconds(refund, 10 * S),
        left: seconds(rest, 10 * S * den),
        need: threshold(source, target),
        gap: gap(source, target, haste),
    }
}

use league_bridge::inventory::Skills;
#[derive(Default, Clone, PartialEq)]
struct Inputs {
    ranks: [Option<u8>; 4],
    base: [String; 4],
    manual: [bool; 4],
    haste: [String; 3],
    observation: Option<f64>,
}
type Pair = (usize, usize);
const PAIRS: [Pair; 6] = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
struct Outcome {
    pair: Pair,
    rows: Result<[ResultRow; 2], String>,
}
impl Outcome {
    fn gap(&self) -> Option<u128> {
        self.rows.as_ref().ok().map(|[a, b]| a.gap.max(b.gap))
    }
}
impl Inputs {
    fn new(h: &Hero, skills: Skills) -> Self {
        let mut x = Self {
            observation: skills
                .haste
                .filter(|&n| n > S as f64 || (n * S as f64).round() / S as f64 != n),
            haste: [
                skills.haste.map(display_haste).unwrap_or_default(),
                "0".into(),
                "0".into(),
            ],
            ..Default::default()
        };
        for (i, r) in skills.ranks.into_iter().enumerate() {
            x.rank(h, i, r);
        }
        x
    }
    fn rank(&mut self, h: &Hero, i: usize, r: Option<u8>) {
        self.ranks[i] = r;
        self.manual[i] = false;
        self.base[i] = r
            .and_then(|v| v.checked_sub(1))
            .and_then(|v| h.spells[i].cd.get(v as usize))
            .map(ToString::to_string)
            .unwrap_or_default();
    }
    fn cooldown(&self, i: usize) -> Result<u128, String> {
        let k = KEYS[i];
        if self.ranks[i] == Some(0) {
            return Err(format!("{k} 未学习"));
        }
        parse(&self.base[i]).filter(|v| *v > 0).ok_or_else(|| {
            format!(
                "{k} {}",
                if !self.base[i].is_empty() {
                    "基础冷却无效"
                } else if self.ranks[i].is_none() {
                    "等级未知"
                } else {
                    "缺基础冷却"
                }
            )
        })
    }
    fn shared(&self) -> Option<u128> {
        self.observation
            .map(observed)
            .or_else(|| parse(&self.haste[0]).map(|n| n * (H / S)))
    }
    fn extra(&self, i: usize) -> Option<u128> {
        parse(&self.haste[1 + usize::from(i == 3)]).map(|n| n * (H / S))
    }
    fn evaluate(&self, (a, b): Pair) -> Result<[ResultRow; 2], String> {
        let ca = self.cooldown(a)?;
        let cb = self.cooldown(b)?;
        let shared = self.shared().ok_or(if self.haste[0].is_empty() {
            "通用急速未知"
        } else {
            "通用急速无效"
        })?;
        Ok([
            direction(ca, cb, shared + self.extra(b).ok_or("请补额外急速")?),
            direction(cb, ca, shared + self.extra(a).ok_or("请补额外急速")?),
        ])
    }
    // With zero shared haste, the larger directional gap is the common threshold.
    fn required(&self, pair: Pair, ca: u128, cb: u128) -> Option<u128> {
        let (a, b) = pair;
        Some(gap(ca, cb, self.extra(b)?).max(gap(cb, ca, self.extra(a)?)))
    }
    fn optimize(&mut self, h: &Hero, (a, b): Pair, floor: [Option<u8>; 4]) -> bool {
        let candidates = |i: usize| -> Vec<(Option<u8>, u128)> {
            let min = floor[i].unwrap_or(0);
            let table = &h.spells[i].cd;
            if self.manual[i] || table.is_empty() {
                return self
                    .cooldown(i)
                    .ok()
                    .filter(|_| self.ranks[i].unwrap_or(0) >= min)
                    .map(|cd| (self.ranks[i], cd))
                    .into_iter()
                    .collect();
            }
            table
                .iter()
                .enumerate()
                .filter_map(|(index, cd)| {
                    let rank = index as u8 + 1;
                    let cd = parse(&cd.to_string())?;
                    (rank >= min && cd > 0).then_some((Some(rank), cd))
                })
                .collect()
        };
        let left = candidates(a);
        let right = candidates(b);
        // Extras have six decimal places. Cancel H/S before cross multiplication
        // so each product is at most 1000 * S^5, even for manual cooldowns.
        let (Some(ea), Some(eb)) = (self.extra(a), self.extra(b)) else {
            return false;
        };
        let mut best = None;
        for (ra, ca) in left {
            for &(rb, cb) in &right {
                let x = remaining(ca, cb, eb) / (H / S);
                let y = remaining(cb, ca, ea) / (H / S);
                let (num, den) = if x * cb >= y * ca { (x, ca) } else { (y, cb) };
                let changes = u8::from(ra != self.ranks[a]) + u8::from(rb != self.ranks[b]);
                let points = ra.unwrap_or(0) + rb.unwrap_or(0);
                let tie = (changes, points, ra, rb);
                if best.is_none_or(|(n, d, old)| (num * d, tie) < (n * den, old)) {
                    best = Some((num, den, tie));
                }
            }
        }
        let Some((_, _, (_, _, ra, rb))) = best else {
            return false;
        };
        for (i, r) in [(a, ra), (b, rb)] {
            if self.ranks[i] != r {
                self.rank(h, i, r);
            }
        }
        true
    }
    fn pairs(&self) -> [Outcome; 6] {
        let mut rows = PAIRS.map(|pair| Outcome {
            pair,
            rows: self.evaluate(pair),
        });
        rows.sort_by_key(|row| row.gap().unwrap_or(u128::MAX));
        rows
    }
    fn show(
        &mut self,
        ui: &mut Ui,
        h: &Hero,
        open: &mut Option<Pair>,
        editing: bool,
        floor: [Option<u8>; 4],
    ) -> bool {
        let mut optimized = false;
        let t = ui.theme();
        if editing {
            ui.row().items_center().gap(8).children(|ui| {
                for (i, (label, value)) in ["通用急速", "普通额外", "终极额外"]
                    .into_iter()
                    .zip(&mut self.haste)
                    .enumerate()
                {
                    ui.text(label);
                    if ui.text_input(value).placeholder("未知").w(94).changed() && i == 0 {
                        self.observation = None;
                    }
                }
            });
            if self.shared().is_none() || self.haste[1..].iter().any(|v| parse(v).is_none()) {
                ui.text("急速请输入 0 至 1000000，最多 6 位小数")
                    .text_color(t.danger);
            }
        }
        let extra = ((ui.window_size().0 - 1080.) / 5.).clamp(0., 74.);
        for (index, result) in self.pairs().into_iter().enumerate() {
            let (i, j) = result.pair;
            let (a, b) = (KEYS[i], KEYS[j]);
            let expanded = *open == Some(result.pair);
            ui.row().items_center().gap(12).children(|ui| {
                let action = if expanded {
                    "收起"
                } else if editing {
                    "优化"
                } else {
                    "+"
                };
                if ui
                    .button(format!("{a}{b}  {action}"))
                    .w(88)
                    .tooltip(if expanded {
                        "收起详情"
                    } else {
                        "优化等级，降低双向刷新所需通用急速"
                    })
                    .clicked()
                {
                    *open = (!expanded).then_some(result.pair);
                    if !expanded {
                        optimized = self.optimize(h, result.pair, floor);
                    }
                }
                let rank = |k: usize| match self.ranks[k] {
                    Some(0) => "未学".to_owned(),
                    Some(n) => format!("{n}级"),
                    None => "?".to_owned(),
                };
                ui.text(format!("{a} {}    {b} {}", rank(i), rank(j)))
                    .w(120. + extra)
                    .muted();
                match &result.rows {
                    Ok([x, y]) => {
                        let gap = x.gap.max(y.gap);
                        let status = match (x.gap, y.gap) {
                            (0, 0) => "双向可刷新".into(),
                            (0, _) => format!("单向 {a} → {b}"),
                            (_, 0) => format!("单向 {b} → {a}"),
                            _ => "双向未达".into(),
                        };
                        ui.text(status).w(118. + extra).text_color(if gap == 0 {
                            t.accent
                        } else {
                            t.foreground
                        });
                        for (key, need) in [(a, y.need), (b, x.need)] {
                            let label = if need == 0 {
                                format!("{key} 已达标")
                            } else {
                                format!("{key} ≥ {need}")
                            };
                            ui.text(&label).w(92. + extra).truncate().tooltip(&label);
                        }
                        if gap > 0 {
                            let remaining = format!("还差 {gap} 通用急速");
                            ui.text(&remaining)
                                .w(182. + extra)
                                .truncate()
                                .tooltip(&remaining)
                                .font_semibold()
                                .text_color(if index == 0 { t.accent } else { t.foreground });
                            if gap <= S
                                && self.shared().is_some_and(|n| n + gap * H <= S * H)
                                && ui.button(format!("+{gap}")).w(94).clicked()
                            {
                                if let Some(n) = &mut self.observation {
                                    *n += gap as f64;
                                    self.haste[0] = display_haste(*n);
                                } else {
                                    let n = parse(&self.haste[0]).unwrap() + gap * S;
                                    self.haste[0] = display_haste(n as f64 / S as f64);
                                }
                            }
                        }
                    }
                    Err(reason) => {
                        ui.text(reason).muted();
                    }
                }
            });
            if expanded {
                let describe = |k: usize| {
                    let rank = self.ranks[k]
                        .map(|r| format!("{r}级"))
                        .unwrap_or_else(|| "等级未知".into());
                    let cd = if self.base[k].is_empty() {
                        String::new()
                    } else {
                        format!(" · {} 秒", self.base[k])
                    };
                    let kind = if h.spells[k].note.starts_with("按每层充能") {
                        "每层充能"
                    } else {
                        ""
                    };
                    format!("{} {rank} {kind}{cd}", KEYS[k])
                };
                let summary = format!("{}      {}", describe(i), describe(j));
                ui.row().items_center().gap(12).children(|ui| {
                    if ui.button("重新优化").w(88).clicked() {
                        optimized = self.optimize(h, result.pair, floor);
                    }
                    ui.text(summary).muted();
                    if let (Ok(ca), Ok(cb)) = (self.cooldown(i), self.cooldown(j))
                        && let Some(need) = self.required(result.pair, ca, cb)
                    {
                        ui.text(format!("双向通用急速 ≥ {need}"))
                            .text_color(t.accent);
                    }
                });
                if let Ok(rows) = result.rows {
                    for (r, from, to) in [(&rows[0], a, b), (&rows[1], b, a)] {
                        ui.text(format!("{from} → {to}    冷却 {} 秒    返还 {} 秒    余 {} 秒    {to} 总急速 ≥ {}",r.cd,r.refund,r.left,r.need));
                    }
                } else if let (Ok(x), Ok(y)) = (self.cooldown(i), self.cooldown(j)) {
                    for (source, target, from, to) in [(x, y, a, b), (y, x, b, a)] {
                        ui.text(format!(
                            "{from} → {to}    返还 {} 秒    {to} 总急速 ≥ {}",
                            seconds(3 * source, 10 * S),
                            threshold(source, target)
                        ));
                    }
                }
            }
        }
        if !editing {
            return optimized;
        }
        ui.text("随机命中另一技能时，返还施放技能基础冷却的 30%")
            .muted()
            .text_size(12);
        ui.text("技能等级与基础冷却").text_size(16);
        for i in 0..4 {
            self.edit(ui, h, i);
        }
        optimized
    }
    fn edit(&mut self, ui: &mut Ui, h: &Hero, i: usize) {
        let s = &h.spells[i];
        ui.row().items_center().gap(8).children(|ui| {
            ui.text(format!("{}  {}", KEYS[i], s.name)).w(158);
            let mut rank = self.ranks[i].unwrap_or(u8::MAX);
            let levels: Vec<_> = ["未学", "1", "2", "3", "4", "5", "6"]
                .iter()
                .take(if s.cd.is_empty() { 7 } else { s.cd.len() + 1 })
                .enumerate()
                .map(|(i, &v)| (i as u8, v))
                .collect();
            if ui.tabs(&mut rank, &levels).changed() {
                self.rank(h, i, Some(rank));
            }
            ui.text("基础秒数").muted();
            if self.ranks[i] == Some(0) {
                ui.text("未学习").muted();
            } else {
                if ui
                    .text_input(&mut self.base[i])
                    .w(84)
                    .placeholder("手填")
                    .changed()
                {
                    self.manual[i] = true;
                }
            }
        });
        if !self.base[i].is_empty() && !parse(&self.base[i]).is_some_and(|n| n > 0) {
            let danger = ui.theme().danger;
            ui.text("基础冷却请输入 0.000001 至 1000000 秒，最多 6 位小数")
                .text_color(danger);
        }
        if !s.note.is_empty() {
            let note = match s.note.as_str() {
                "按每层充能试算，施放间隔为5秒，返还机制待核对" => {
                    "每层充能时间 · 施放间隔 5 秒"
                }
                "基础形态；进化后充能返还待核" => "基础形态",
                other => other.split('，').next().unwrap(),
            };
            ui.text(format!(
                "{} · {}",
                KEYS[i],
                if note == "按每层充能试算" {
                    "每层充能时间"
                } else {
                    note
                }
            ))
            .muted()
            .text_size(12);
        }
    }
}
pub(crate) fn closest(hero: i64, skills: Skills) -> Option<String> {
    let h = HEROES.iter().find(|h| h.id == hero)?;
    let rows = Inputs::new(h, skills).pairs();
    let (a, b) = rows[0].pair;
    let pair = format!("{}{}", KEYS[a], KEYS[b]);
    Some(match rows[0].gap()? {
        0 => format!("大法师 · {pair} 双向可刷新"),
        n => format!("大法师 · {pair} 还差 {n} 通用急速"),
    })
}

#[derive(Default)]
pub(crate) struct Live {
    open: Option<Pair>,
    trial: Option<Inputs>,
}
impl Live {
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        id: i64,
        review: Option<(f64, Skills)>,
        level: Option<u8>,
        error: Option<&str>,
    ) {
        let fallback;
        let h = if let Some(hero) = HEROES.iter().find(|h| h.id == id) {
            hero
        } else {
            fallback = Hero {
                id,
                key: String::new(),
                name: format!("英雄 #{id}"),
                title: String::new(),
                spells: std::array::from_fn(|_| Spell {
                    name: String::new(),
                    cd: vec![],
                    note: String::new(),
                }),
            };
            &fallback
        };
        let initial = Inputs::new(h, review.map(|v| v.1).unwrap_or_default());
        let theme = ui.theme();
        ui.row().items_center().gap(12).children(|ui| {
            ui.text(format!("大法师 · {}", h.name))
                .font_semibold()
                .text_size(18);
            if let Some(n) = level {
                ui.text(format!("{n} 级"));
            }
            if let Some((time, skills)) = review {
                if let Some(n) = skills.haste {
                    ui.text(format!("本局普通急速 {}", display_haste(n)))
                        .font_semibold();
                }
                let n = time as u64;
                ui.text(format!("游戏 {}:{:02}", n / 60, n % 60)).muted();
            }
            if self.trial.is_some() {
                ui.text("试算中").text_color(theme.accent);
                if ui.button("恢复本局自动").clicked() {
                    self.trial = None;
                }
            } else if ui.button("试算").primary().clicked() {
                self.trial = Some(initial.clone());
            }
        });
        if let Some(reason) = error {
            ui.text(format!("{reason}，切回游戏重试或点试算补录"))
                .text_color(theme.danger);
        } else if self.trial.is_none()
            && review.is_none_or(|(_, s)| s.haste.is_none() || s.ranks.contains(&None))
        {
            ui.text("缺少对局数据，点试算补录急速和技能等级");
        }
        if let Some(trial) = &mut self.trial {
            trial.show(ui, h, &mut self.open, true, initial.ranks);
        } else {
            let mut values = initial.clone();
            if values.show(ui, h, &mut self.open, false, initial.ranks) || values != initial {
                self.trial = Some(values);
            }
        }
    }
}
pub(super) struct Calculator {
    query: String,
    hero: usize,
    values: Inputs,
    open: Option<Pair>,
}
impl Default for Calculator {
    fn default() -> Self {
        let hero = HEROES.iter().position(|h| h.id == 22).unwrap();
        Self {
            query: String::new(),
            hero,
            values: Inputs::new(
                &HEROES[hero],
                Skills {
                    ranks: [1, 1, 4, 3].map(Some),
                    haste: Some(200.),
                },
            ),
            open: None,
        }
    }
}
impl Calculator {
    pub(super) fn select_id(&mut self, id: i64) -> bool {
        let Some(index) = HEROES.iter().position(|h| h.id == id) else {
            return false;
        };
        self.query.clear();
        self.select(index);
        true
    }

    fn select(&mut self, hero: usize) {
        self.hero = hero;
        self.open = None;
        self.values = Inputs {
            haste: self.values.haste.clone(),
            ..Inputs::new(
                &HEROES[hero],
                Skills {
                    ranks: [Some(1); 4],
                    haste: None,
                },
            )
        };
    }
    pub(super) fn show(&mut self, ui: &mut Ui) {
        ui.row().fill().gap(12).children(|ui| {
            ui.column().w(162).h_fill().gap(6).children(|ui| {
                ui.text_input(&mut self.query)
                    .placeholder("搜索英雄 / 别名")
                    .clearable()
                    .w(160)
                    .response();
                let q = self.query.trim().to_lowercase();
                ui.scroll().fill().gap(4).children(|ui| {
                    let mut found = false;
                    for (i, h) in HEROES.iter().enumerate().filter(|(_, h)| h.matches(&q)) {
                        found = true;
                        let mut selected = self.hero;
                        if ui.sidebar_item(&mut selected, i, &h.name).changed() {
                            self.select(i);
                        }
                    }
                    if !found {
                        ui.text("未找到英雄").muted();
                    }
                });
            });
            ui.scroll().both_axes().fill().gap(5).children(|ui| {
                let h = &HEROES[self.hero];
                ui.row().items_center().gap(4).children(|ui| {
                    ui.heading(format!("{} · {}", h.name, h.title));
                    ui.spacer();
                    if ui.button("恢复表值").clicked() {
                        for i in 0..4 {
                            self.values.rank(h, i, self.values.ranks[i]);
                        }
                    }
                    if ui.button("重置为艾希").clicked() {
                        *self = Self::default();
                    }
                });
                self.values
                    .show(ui, &HEROES[self.hero], &mut self.open, true, [None; 4]);
                ui.text("技能表 16.24.1 · 充能时间 16.24")
                    .muted()
                    .text_size(12);
            });
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dashboard, Storage, palette};
    #[test]
    fn table() {
        assert_eq!(HEROES.len(), 173);
        assert_eq!(
            HEROES
                .iter()
                .flat_map(|h| &h.spells)
                .filter(|s| s.cd.is_empty())
                .count(),
            50
        );
        for h in HEROES.iter() {
            for s in &h.spells {
                assert!(s.cd.len() <= 6);
                assert!(
                    s.cd.iter()
                        .all(|n| parse(&n.to_string()).is_some_and(|v| v > 0))
                );
                if s.cd.is_empty() {
                    assert!(!s.note.is_empty());
                }
            }
        }
        let h = &HEROES[Calculator::default().hero];
        assert!(h.matches("寒冰") && h.matches("ashe"));
        assert_eq!(h.spells[2].cd, [90., 80., 70., 60., 50.]);
    }
    #[test]
    fn partial_and_sorted() {
        let h = &HEROES[Calculator::default().hero];
        let mut skills = Skills {
            ranks: [None, Some(1), Some(4), Some(3)],
            haste: None,
        };
        assert_eq!(closest(22, skills), None);
        let mut x = Inputs::new(h, skills);
        assert_eq!(x.evaluate((2, 3)).unwrap_err(), "通用急速未知");
        assert_eq!(x.evaluate((0, 1)).unwrap_err(), "Q 等级未知");
        x.rank(h, 0, Some(1));
        assert_eq!(x.evaluate((0, 1)).unwrap_err(), "Q 缺基础冷却");
        skills.haste = Some(200.25);
        assert_eq!(closest(22, skills).unwrap(), "大法师 · ER 还差 34 通用急速");
        skills.haste = Some(234.);
        assert_eq!(closest(22, skills).unwrap(), "大法师 · ER 双向可刷新");
        let rows = Inputs::new(h, skills).pairs();
        assert!(
            rows.windows(2)
                .all(|r| r[0].gap().unwrap_or(u128::MAX) <= r[1].gap().unwrap_or(u128::MAX))
        );
        assert_eq!(rows[0].pair, (2, 3));
        assert_eq!(closest(-1, skills), None);
    }
    #[test]
    fn manual_and_switch() {
        let mut c = Calculator::default();
        c.values.haste = ["200".into(), "100".into(), "40".into()];
        let mut charges = 0;
        for (i, h) in HEROES.iter().enumerate() {
            c.select(i);
            for (slot, s) in h.spells.iter().enumerate() {
                charges += usize::from(s.note.starts_with("按每层充能"));
                if s.cd.is_empty() {
                    assert!(c.values.cooldown(slot).is_err());
                    c.values.base[slot] = "10".into();
                }
            }
            assert!(c.values.pairs().iter().all(|p| p.gap().is_some()));
        }
        assert_eq!(charges, 17);
        c.select(HEROES.iter().position(|h| h.key == "Jayce").unwrap());
        assert!(c.values.evaluate((0, 1)).is_err());
        c.values.base[0] = "10".into();
        c.values.base[1] = "12".into();
        let [w, q] = c.values.evaluate((0, 1)).unwrap();
        assert_eq!(
            (w.need, w.gap, w.left.as_str(), q.need, q.gap),
            (300, 0, "0", 178, 0)
        );
        c.values.haste[1] = "99.999999".into();
        assert_eq!(c.values.evaluate((0, 1)).unwrap()[0].gap, 1);
        c.select(HEROES.iter().position(|h| h.key == "Ahri").unwrap());
        assert_eq!(c.values.haste, ["200", "99.999999", "40"]);
        let [w, q] = c.values.evaluate((0, 1)).unwrap();
        assert_eq!((w.need, q.need, w.gap, q.gap), (329, 160, 29, 0));
    }
    #[test]
    fn ashe() {
        let mut c = Calculator::default();
        for r in c.values.evaluate((2, 3)).unwrap() {
            assert_eq!(
                (
                    r.cd.as_str(),
                    r.refund.as_str(),
                    r.left.as_str(),
                    r.need,
                    r.gap
                ),
                ("20", "18", "2", 234, 34)
            );
        }
        c.values.haste[2] = "40".into();
        let [r, e] = c.values.evaluate((2, 3)).unwrap();
        assert_eq!(
            (r.gap, e.gap, r.left.as_str(), e.left.as_str()),
            (0, 34, "0", "2")
        );
        c.values.haste[2] = "0".into();
        c.values.haste[0] = "233.333333".into();
        assert!(
            c.values
                .evaluate((2, 3))
                .unwrap()
                .iter()
                .all(|r| r.left == "<0.001" && r.gap == 1)
        );
        c.values.haste[0] = "234".into();
        assert!(
            c.values
                .evaluate((2, 3))
                .unwrap()
                .iter()
                .all(|r| r.left == "0" && r.gap == 0)
        );
        c.values.haste = ["200".into(), "0".into(), "0".into()];
        c.values.rank(&HEROES[c.hero], 2, Some(1));
        let [r, e] = c.values.evaluate((2, 3)).unwrap();
        assert_eq!(
            (r.refund.as_str(), e.refund.as_str(), r.gap, e.gap),
            ("27", "18", 0, 200)
        );
        c.values.base[2] = "100".into();
        let [r, e] = c.values.evaluate((2, 3)).unwrap();
        assert_eq!((r.need, e.need, r.gap, e.gap), (100, 456, 0, 256));
    }
    #[test]
    fn inputs() {
        let mut c = Calculator::default();
        for s in [
            "",
            "0",
            "-1",
            "1e3",
            "NaN",
            "0.0000001",
            "1000000.1",
            "340282366920938463463374607431768211455",
        ] {
            c.values.base[2] = s.into();
            assert!(c.values.evaluate((2, 3)).is_err());
        }
        c.values.base[2] = "60".into();
        c.values.haste[0] = "233.25".into();
        assert_eq!(c.values.evaluate((2, 3)).unwrap()[0].gap, 1);
        for bad in ["", "-1", "1e3", "三", "1.", "0.0000001"] {
            c.values.haste[0] = bad.into();
            assert!(c.values.evaluate((2, 3)).is_err());
        }
        c.values.base[2] = "0.000001".into();
        c.values.base[3] = "1000000".into();
        c.values.haste = std::array::from_fn(|_| "1000000".into());
        assert_eq!(c.values.evaluate((2, 3)).unwrap()[0].need, 333333333333234);
    }
    #[test]
    fn optimize_before_rounding() {
        let h = HEROES.iter().find(|h| h.key == "Blitzcrank").unwrap();
        let mut v = Inputs::new(
            h,
            Skills {
                ranks: [2, 1, 1, 3].map(Some),
                haste: Some(233.5),
            },
        );
        v.haste[2] = "17".into();
        let qr = (0, 3);
        assert!(v.evaluate(qr).unwrap().iter().any(|row| row.gap > 0));
        assert!(v.optimize(h, qr, [None; 4]));
        assert_eq!(v.ranks, [1, 1, 1, 3].map(Some));
        assert!(v.evaluate(qr).unwrap().iter().all(|row| row.gap == 0));
    }

    #[test]
    fn optimize_manual_limits() {
        let mut c = Calculator::default();
        let h = &HEROES[c.hero];
        let v = &mut c.values;
        v.manual = [true; 4];
        v.base = ["10.50", "18", "0.000001", "1000000"].map(String::from);
        v.haste = ["1000000", "1000000", "999999.999999"].map(String::from);
        let before = v.clone();
        assert!(v.optimize(h, (2, 3), [None; 4]));
        assert!(*v == before);
        assert_eq!(v.evaluate((2, 3)).unwrap()[0].gap, 333333331333234);
    }

    #[test]
    fn optimize_ashe() {
        let mut c = Calculator::default();
        let h = &HEROES[c.hero];
        let er = (2, 3);
        let offline = [None; 4];
        assert!(c.values.optimize(h, er, offline));
        assert_eq!(c.values.ranks, [1, 1, 4, 3].map(Some));
        assert!(c.select_id(22));
        let v = &mut c.values;
        v.haste[0] = "9999".into();
        v.base[0] = "10.50".into();
        let haste = v.haste.clone();
        for _ in 0..2 {
            assert!(v.optimize(h, er, offline));
            assert_eq!(v.ranks, [1, 1, 2, 2].map(Some));
            assert_eq!(v.base, ["10.50", "18", "80", "80"]);
            assert_eq!(v.haste, haste);
        }
        v.haste[2] = "100".into();
        assert!(v.optimize(h, er, offline));
        assert_eq!(v.ranks, [1, 1, 3, 2].map(Some));
        assert_eq!(v.required(er, 70 * S, 80 * S), Some(192));
        assert_eq!(v.haste[2], "100");
        v.rank(h, 1, Some(5));
        assert!(v.optimize(h, (1, 2), offline));
        assert_eq!(v.ranks, [1, 1, 5, 2].map(Some));
        assert!(v.optimize(h, (0, 1), offline));
        assert_eq!(v.base[0], "10.50");
        assert_eq!(v.ranks[1], Some(3));
        v.rank(h, 0, Some(1));
        let original = v.clone();
        assert!(!v.optimize(h, (0, 2), offline));
        assert!(*v == original);
        v.manual[2] = true;
        v.base[2] = "60.00".into();
        v.haste[2] = "0".into();
        assert!(v.optimize(h, er, offline));
        assert_eq!(v.base[2], "60.00");
        assert_eq!(v.ranks[2..], [Some(5), Some(3)]);
        v.rank(h, 2, Some(0));
        v.rank(h, 3, None);
        assert!(v.optimize(h, er, offline));
        assert_eq!(v.ranks[2..], [Some(2), Some(2)]);
    }

    #[test]
    fn live_pair_click() -> crate::Result<()> {
        struct Panel(Live, Skills);
        impl cpui::App for Panel {
            fn ui(&mut self, ui: &mut Ui) {
                ui.column()
                    .fill()
                    .children(|ui| self.0.show(ui, 22, Some((60., self.1)), None, None));
            }
        }
        let mut panel = Panel(
            Live::default(),
            Skills {
                ranks: [0, 1, 3, 1].map(Some),
                haste: Some(200.),
            },
        );
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(1080., 640., 1.)?;
        let mut click = |app: &mut Panel, label: &str| {
            for _ in 0..5 {
                ctx.frame(&mut buf, app);
            }
            let b = ctx
                .accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.label().or(n.value()) == Some(label))
                .and_then(|(_, n)| n.bounds())
                .expect(label);
            ctx.input.pointer = Some((((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32));
            ctx.frame(&mut buf, app);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, app);
            ctx.input.down = false;
            ctx.input.released = true;
            for _ in 0..5 {
                ctx.frame(&mut buf, app);
            }
        };
        click(&mut panel, "ER  +");
        let v = panel.0.trial.as_mut().unwrap();
        assert_eq!(v.ranks, [0, 1, 4, 3].map(Some));
        assert_eq!(panel.1.ranks, [0, 1, 3, 1].map(Some));
        v.rank(&HEROES[Calculator::default().hero], 2, Some(5));
        click(&mut panel, "重新优化");
        assert_eq!(panel.0.open, Some((2, 3)));
        assert_eq!(
            panel.0.trial.as_ref().unwrap().ranks,
            [0, 1, 4, 3].map(Some)
        );
        assert_eq!(panel.1.ranks, [0, 1, 3, 1].map(Some));
        let v = panel.0.trial.as_mut().unwrap();
        v.rank(&HEROES[Calculator::default().hero], 2, Some(5));
        click(&mut panel, "ER  收起");
        assert!(panel.0.open.is_none());
        assert_eq!(panel.0.trial.as_ref().unwrap().ranks[2], Some(5));
        panel.1.haste = Some(220.);
        click(&mut panel, "恢复本局自动");
        assert!(panel.0.trial.is_none());
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()) == Some("本局普通急速 220"))
        );
        Ok(())
    }
    #[test]
    fn frames() -> crate::Result<()> {
        for (w, h) in [(1080, 640), (1500, 920)] {
            let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
            assert!(app.games.is_empty() && app.worker.is_none());
            let prev = app.page;
            app.page = 3;
            app.on_page_change(prev);
            let mut buf = cpui::Offscreen::new(w as f32, h as f32, 1.)?;
            for state in [
                "sample", "ultimate", "both", "manual", "jayce", "filled", "yuumi",
            ] {
                match state {
                    "ultimate" => app.mage.values.haste[2] = "40".into(),
                    "both" => app.mage.values.haste = ["234".into(), "0".into(), "0".into()],
                    "manual" => {
                        app.mage.query = "寒冰".into();
                        app.mage.open = Some((0, 1));
                    }
                    "jayce" => {
                        app.mage.query = "Jayce".into();
                        app.mage
                            .select(HEROES.iter().position(|h| h.key == "Jayce").unwrap());
                    }
                    "filled" => {
                        app.mage.values.base[0] = "10".into();
                        app.mage.values.base[1] = "12".into();
                    }
                    "yuumi" => {
                        app.mage.query = "悠米".into();
                        app.mage
                            .select(HEROES.iter().position(|h| h.key == "Yuumi").unwrap());
                        let hero = &HEROES[app.mage.hero];
                        app.mage.values.rank(hero, 0, Some(6));
                    }
                    _ => {}
                }
                let mut ctx = cpui::Context::new(palette(false));
                ctx.set_themes(palette(false), palette(true));
                for _ in 0..30 {
                    ctx.frame(&mut buf, &mut app);
                }
                assert_eq!(app.page, 3);
                assert!(app.worker.is_none());
                if !matches!(state, "sample" | "ultimate") {
                    assert_eq!(app.mage.values.haste[0], "234");
                }
                if state == "sample" && w == 1080 {
                    ctx.input.pointer = Some((520., 380.));
                    ctx.input.scroll = 1200.;
                    for _ in 0..5 {
                        ctx.frame(&mut buf, &mut app);
                    }
                    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| {
                        n.label()
                            .or(n.value())
                            .is_some_and(|v| v.starts_with("R  "))
                            && n.bounds().is_some_and(|b| b.y0 >= 0. && b.y1 <= 640.)
                    }));
                    ctx.input.scroll = -1200.;
                    for _ in 0..5 {
                        ctx.frame(&mut buf, &mut app);
                    }
                }
                let snap = buf.snapshot();
                assert_eq!(snap.pixels.len(), w * h);
                assert!(snap.pixels.iter().any(|p| *p != snap.pixels[0]));
                if let Some(dir) = std::env::var_os("FRAME_DIR") {
                    let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                    ppm.extend(
                        snap.pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                    );
                    std::fs::write(
                        std::path::PathBuf::from(dir).join(format!("{state}-{w}x{h}.ppm")),
                        ppm,
                    )?;
                }
            }
        }
        Ok(())
    }

    #[test]
    fn observed_haste_and_pair_order() {
        let h = HEROES.iter().find(|h| h.id == 1).unwrap();
        for haste in [0., 42.123456789, 200.25, 233.333333] {
            let mut v = Inputs::new(
                h,
                Skills {
                    ranks: [Some(3); 4],
                    haste: Some(haste),
                },
            );
            v.haste[1] = "7.5".into();
            v.haste[2] = "31".into();
            let cd = [4., 7., 10., 100.];
            let mut seen = std::collections::HashSet::new();
            let pairs = v.pairs();
            assert!(pairs.windows(2).all(|w| w[0].gap() <= w[1].gap()));
            for outcome in pairs {
                let (a, b) = outcome.pair;
                for (r, (i, j)) in outcome.rows.unwrap().into_iter().zip([(a, b), (b, a)]) {
                    assert!(seen.insert((i, j)));
                    let want: f64 = 100. * (cd[j] / (0.3 * cd[i]) - 1.);
                    let extra = if j == 3 { 31. } else { 7.5 };
                    assert_eq!(r.need, want.ceil() as u128);
                    assert_eq!(r.gap, (want - haste - extra).ceil() as u128);
                }
            }
            assert_eq!(seen.len(), 12);
        }
        let h = HEROES.iter().find(|h| h.id == 22).unwrap();
        for (n, gap) in [(233.33333332, 1), (233.33333334, 0)] {
            let mut v = Inputs::new(
                h,
                Skills {
                    ranks: [1, 1, 4, 3].map(Some),
                    haste: Some(n),
                },
            );
            assert!(v.evaluate((2, 3)).unwrap().iter().all(|r| r.gap == gap));
            v.rank(h, 2, Some(1));
            assert_eq!(v.evaluate((2, 3)).unwrap()[1].gap, 167);
            v.rank(h, 2, Some(4));
            assert!(v.evaluate((2, 3)).unwrap().iter().all(|r| r.gap == gap));
        }
        assert_eq!(direction(10 * S, 9 * S, observed(199.99999999)).gap, 1);
        assert_eq!(direction(10 * S, 9 * S, observed(200.)).gap, 0);
    }
}
