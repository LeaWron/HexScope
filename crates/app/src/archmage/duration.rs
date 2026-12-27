use super::*;
use window::{Input, Mode, solve};

#[derive(Default, Clone, PartialEq)]
pub(super) struct Span {
    active: bool,
    target: usize,
    duration: String,
    mode: usize,
    pub(super) enabled: u8,
}

// 16.24.1 base durations only. Conditional extensions are excluded.
fn preset(id: i64, target: usize, rank: Option<u8>) -> Option<u8> {
    Some(match (id, target) {
        (23, 3) => 5,
        (75 | 58 | 92, 3) => 15,
        (27, 3) => 25,
        (24, 3) => 8,
        (11, 3) => 7,
        (36 | 266, 3) => 10,
        (15 | 67, 3) => *[8, 10, 12].get(rank?.checked_sub(1)? as usize)?,
        (29, 3) => 6,
        (2, 3) => 3,
        (75, 0) => 10,
        (67, 0) => 3,
        (24, 2) => 2,
        _ => return None,
    })
}
pub(super) fn start(id: i64, i: usize) -> Option<&'static str> {
    Some(match (id, i) {
        (266, 0) => "Q 连段结束后起算",
        (92, 3) => "R 效果结束后起算",
        (24, 2) => "E 效果结束后起算",
        (75 | 67 | 62, 0) => "Q 强化普攻消耗或超时后起算",
        (85, 2) => "E 雷铠结束或取消后起算",
        (34, 3) => "R 关闭后开始完整冷却",
        (34, 0) => "Q 爆炸后起算",
        (29, 0) => "Q 潜行结束后起算",
        (36, 1) => "W 重施或结束后起算",
        (36 | 10, 2) => "E 强化普攻消耗或超时后起算",
        (58 | 24, 1) => "W 强化攻击结束后起算",
        _ => return None,
    })
}
pub(super) fn unsupported(id: i64, i: usize) -> Option<&'static str> {
    Some(match (id, i) {
        (62, 3) => "R 二段不算新一轮冷却",
        (27, 0) => "Q 为开关技能",
        (67 | 240 | 254, 1) => "W 为被动技能",
        (4 | 17, 2) => "E 为被动技能",
        _ => return None,
    })
}
fn delayed(id: i64, i: usize) -> bool {
    start(id, i).is_some()
}
// Default sources and opt-in sources requiring a target.
fn sources(id: i64) -> (u8, u8) {
    match id {
        23 => (7, 0),
        75 => (4, 2),
        58 | 36 => (1, 0),
        27 | 29 => (2, 4),
        24 | 11 => (0, 1),
        15 => (5, 0),
        67 => (0, 4),
        2 => (3, 4),
        266 => (6, 0),
        _ => (0, 15),
    }
}
fn hint(id: i64) -> &'static str {
    match id {
        23 => "W 需附近有敌人 · E 不计暴击返还",
        75 => "W 需目标 · Q 强化结束起算，R 期间冷却减半",
        58 => "W 强化结束起算 · E 可重施",
        27 => "E 需目标 · Q 为开关",
        24 => "R 命中英雄才获得抗性 · Q 需目标 · W 需消耗强化 · E 结束起算",
        11 => "Q 需目标，按起手一次试算 · W 引导暂停 R · E 持续中不能重开",
        36 => "W 重施或结束起算 · E 强化普攻",
        15 => "W 持续生效 · 不计普攻返还与续时",
        67 => "E 需目标 · W 被动 · Q 强化结束起算，R 期间缩短冷却",
        29 => "E 需附近有中毒敌人 · Q 潜行结束起算",
        2 => "E 需目标 · 不计捡斧和续时",
        266 => "Q 连段结束起算 · 不计续时",
        _ => "仅选能连续瞬发的来源",
    }
}
impl Span {
    pub(super) fn new(id: i64) -> Self {
        Self {
            active: id == 23,
            target: 3,
            enabled: sources(id).0,
            mode: if delayed(id, 3) { 2 } else { 0 },
            duration: String::new(),
        }
    }
}
impl Inputs {
    fn time(&self) -> String {
        let s = &self.span;
        if s.duration.is_empty() {
            preset(self.hero, s.target, self.ranks[s.target])
                .map(|n| n.to_string())
                .unwrap_or_default()
        } else {
            s.duration.clone()
        }
    }
    fn allowed(&self, i: usize) -> bool {
        if i == self.span.target
            || delayed(self.hero, i)
            || unsupported(self.hero, i).is_some()
            || !matches!(self.ranks[i], Some(1..))
            || self.cooldown(i).is_err()
        {
            return false;
        }
        let (default, optional) = sources(self.hero);
        if optional != 15 && i != 3 {
            return (default | optional) & (1 << i) != 0;
        }
        HEROES
            .iter()
            .find(|h| h.id == self.hero)
            .map_or(self.manual[i], |h| h.spells[i].note.is_empty())
    }
    fn calculate(&self, x: Input, repeat: bool) -> Option<window::ResultRow> {
        if self.hero == 11 {
            window::solve_limited(x, repeat, 1)
        } else {
            solve(x, repeat)
        }
    }
    fn input(&self) -> Option<Input> {
        let s = &self.span;
        let base = std::array::from_fn(|i| self.cooldown(i).ok());
        Some(Input {
            target: s.target,
            duration: parse(&self.time())?,
            base,
            enabled: (0..4)
                .filter(|&i| self.allowed(i))
                .fold(0, |m, i| m | (s.enabled & (1 << i))),
            haste: self.shared()?,
            basic: self.extra(0)?,
            ult: self.extra(3)?,
            mode: if delayed(self.hero, s.target) {
                Mode::AfterEnd
            } else {
                [Mode::Immediate, Mode::Natural, Mode::AfterEnd][s.mode]
            },
        })
    }
    pub(super) fn summary(&self) -> Option<String> {
        let gap = solve(self.input()?, false)?.gap?;
        let line = format!(
            "大法师 R5秒 假设可减·{}",
            if gap == 0 {
                "本轮可达".into()
            } else {
                format!("差{gap}急速")
            }
        );
        (line.chars().count() <= 25).then_some(line)
    }
    fn tune(&mut self, h: &Hero, floor: [Option<u8>; 4], repeat: bool) {
        // Only enumerate on a button press. Manual and absent slots are fixed.
        let mut options = vec![self.clone()];
        for (i, spell) in h.spells.iter().enumerate() {
            if self.manual[i]
                || self.cooldown(i).is_err()
                || spell.cd.is_empty()
                || (i != self.span.target
                    && (!self.allowed(i)
                        || self.span.mode != 0
                        || self.span.enabled & (1 << i) == 0))
            {
                continue;
            }
            let prev = std::mem::take(&mut options);
            for v in prev {
                for r in floor[i].unwrap_or(1).max(1)..=spell.cd.len() as u8 {
                    let mut x = v.clone();
                    x.rank(h, i, Some(r));
                    options.push(x);
                }
            }
        }
        if let Some((_, v)) = options
            .into_iter()
            .filter_map(|x| {
                let exact = x.calculate(x.input()?, repeat)?.exact?;
                let changes = x
                    .ranks
                    .iter()
                    .zip(self.ranks)
                    .map(|(a, b)| a.unwrap_or_default().abs_diff(b.unwrap_or_default()) as u32);
                Some((
                    (
                        exact,
                        changes.clone().filter(|d| *d != 0).count(),
                        changes.sum::<u32>(),
                    ),
                    x,
                ))
            })
            .min_by_key(|v| v.0)
        {
            *self = v;
        }
    }
    pub(super) fn duration_panel(
        &mut self,
        ui: &mut Ui,
        h: &Hero,
        floor: [Option<u8>; 4],
        optimized: &mut bool,
    ) -> bool {
        let accent = ui.theme().accent;
        let font = ui.theme().font_size;
        let title = if self.hero == 23 && self.span.target == 3 && self.time() == "5" {
            "R 5 秒"
        } else {
            "持续试算"
        };
        ui.row().items_center().gap(8).children(|ui| {
            ui.tabs(&mut self.span.active, &[(false, "即时互刷"), (true, title)])
                .changed();
            if self.span.active {
                if ui
                    .tabs(
                        &mut self.span.target,
                        &[(0, "Q"), (1, "W"), (2, "E"), (3, "R")],
                    )
                    .changed()
                {
                    self.span.duration.clear();
                    self.span.enabled = if self.span.target == 3 {
                        sources(self.hero).0
                    } else {
                        0
                    };
                    self.span.mode = if delayed(self.hero, self.span.target) {
                        2
                    } else {
                        0
                    };
                }
                let placeholder = self.time();
                ui.text_input(&mut self.span.duration)
                    .placeholder(if placeholder.is_empty() {
                        "时长"
                    } else {
                        &placeholder
                    })
                    .w((font * 10.).max(144.))
                    .changed();
                ui.text("秒");
                if ui.button("恢复预设").clicked() {
                    self.span = Span {
                        active: true,
                        ..Span::new(self.hero)
                    };
                }
            }
        });
        if !self.span.active {
            return false;
        }
        let target = self.span.target;
        let key = KEYS[target];
        if let Some(reason) = unsupported(self.hero, target) {
            ui.text(format!("{reason}，请选择其他目标"));
            return true;
        }
        let note = &h.spells[target].note;
        if !delayed(self.hero, target)
            && (self.hero, target) != (50, 3)
            && (note.starts_with("按每层充能")
                || note.contains("开关")
                || note.contains("被动")
                || note.contains("多段"))
        {
            let kind = if note.contains("被动") {
                "被动"
            } else if note.contains("开关") {
                "开关"
            } else if note.contains("多段") {
                "多段"
            } else {
                "充能"
            };
            ui.text(format!("{key} 为{kind}技能，请选择其他目标"));
            return true;
        }
        if !delayed(self.hero, target) {
            self.conditions(ui);
        }
        if delayed(self.hero, target) || self.span.mode == 2 {
            let reason = start(self.hero, target)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{key} 效果结束后起算"));
            ui.text(format!("{reason}，期间无法转好"))
                .text_color(accent);
            return true;
        }

        if self.span.mode == 0 {
            ui.row().items_center().gap(8).children(|ui| {
                ui.text("来源");
                for (i, k) in KEYS.iter().enumerate() {
                    if i == target {
                        continue;
                    }
                    if !self.allowed(i) {
                        ui.text(
                            self.cooldown(i)
                                .err()
                                .unwrap_or_else(|| format!("{k} 不计")),
                        )
                        .muted();
                        continue;
                    }
                    let bit = 1 << i;
                    let mut on = self.span.enabled & bit != 0;
                    ui.text(*k);
                    if ui.tabs(&mut on, &[(false, "关"), (true, "开")]).changed() {
                        self.span.enabled ^= bit;
                    }
                }
            });
            ui.text(if target == 3 {
                hint(self.hero)
            } else {
                hint(0)
            })
            .text_color(accent);
            ui.text(format!(
                "假设施放即起算、持续中可减 · 来源起手就绪并瞬发，每次须抽中 {key}，返还来源基础冷却的 30%"
            ))
            .text_size(12)
            .muted();
        } else {
            ui.text("只计自然冷却").muted();
        }
        if let Err(e) = self.cooldown(target) {
            ui.text(format!("{e} · 试算时补录等级和冷却"));
            return true;
        }
        let Some(input) = self.input().filter(|x| x.duration > 0) else {
            ui.text("请填写有效急速和正数时长");
            return true;
        };
        if input.mode == Mode::Immediate && input.enabled == 0 {
            ui.text("无返还来源 · 仅计自然冷却").text_color(accent);
        }
        for repeat in [false, true] {
            let Some(row) = self.calculate(input, repeat) else {
                ui.text("急速或时长超出计算范围");
                break;
            };
            let Some(gap) = row.gap else { break };
            let plan = if row.current.ready {
                row.current
            } else {
                row.at_need.unwrap()
            };
            let label = if repeat {
                "逐轮接续"
            } else {
                "本轮转好"
            };
            let need = row.need.unwrap().to_string();
            let detail = row
                .current
                .left
                .map(|(n, d)| format!("差 {gap} 点 · 当前余 {} 秒", seconds(n, d)));
            let separate = font > 16. || need.len() > 4;
            ui.row().items_center().gap(10).children(|ui| {
                ui.text(label).w((font * 7.).max(112.)).font_semibold();
                let width = font * (6.5 + 0.7 * need.len() as f32);
                ui.text(format!("通用整数门槛 {need}")).w(width.max(130.));
                if gap == 0 {
                    ui.text("理论可达").text_color(accent);
                } else {
                    if !separate {
                        ui.text(detail.as_deref().unwrap());
                    }
                    if gap <= S
                        && input.haste + gap * H <= S * H
                        && ui.button(format!("+{gap}")).clicked()
                    {
                        if let Some(n) = &mut self.observation {
                            *n += gap as f64;
                            self.haste[0] = display_haste(*n)
                        } else {
                            self.haste[0] = seconds_exact(parse(&self.haste[0]).unwrap() + gap * S)
                        }
                    }
                }
                if ui
                    .button(if repeat {
                        "逐轮最低加点"
                    } else {
                        "本轮最低加点"
                    })
                    .clicked()
                {
                    *optimized = true;
                    self.tune(h, floor, repeat);
                }
            });
            if separate && gap > 0 {
                ui.text(detail.as_deref().unwrap());
            }
            let mut steps = Vec::new();
            for (i, n) in plan.casts.iter().enumerate() {
                if *n > 0 {
                    steps.push(format!("{} × {n}", KEYS[i]))
                }
            }
            if steps.is_empty() {
                steps.push("自然转好".into())
            }
            if let Some(i) = plan.hit {
                steps.push(format!("每轮 {key} 需抽中 {}", KEYS[i]))
            }
            if plan.boundary {
                steps.push(format!("末刻先施放再接 {key}"))
            }
            ui.text(format!(
                "{}    {}",
                if gap == 0 {
                    "当前方案"
                } else {
                    "达标方案"
                },
                steps.join("   ")
            ))
            .muted();
        }
        true
    }
    fn conditions(&mut self, ui: &mut Ui) {
        ui.row().items_center().gap(8).children(|ui| {
            let accent = ui.theme().accent;
            ui.text("冷却假设").text_color(accent);
            ui.tabs(
                &mut self.span.mode,
                &[(0, "可减冷却"), (1, "仅计时"), (2, "结束起算")],
            )
            .changed();
        });
    }
}
fn seconds_exact(n: u128) -> String {
    format!("{}.{:06}", n / S, n % S)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn start_conditions() {
        let mut c = Calculator::default();
        for (id, i) in [
            (62, 0),
            (62, 3),
            (10, 2),
            (85, 2),
            (29, 0),
            (36, 1),
            (58, 1),
            (34, 3),
            (34, 0),
            (266, 0),
            (24, 2),
            (24, 1),
            (36, 2),
            (92, 3),
            (75, 0),
            (67, 0),
            (67, 1),
            (240, 1),
            (254, 1),
            (4, 2),
            (17, 2),
            (27, 0),
        ] {
            assert!(c.select_id(id));
            let v = &mut c.values;
            let j = if i == 3 || id == 62 { 1 } else { 3 };
            let pair = (i, j);
            assert!(v.evaluate(pair).is_err() && v.evaluate((j, i)).is_err());
            assert!(v.required(pair, S, S).is_none());
            assert!(!v.optimize(&HEROES[c.hero], pair, [None; 4]));
            assert!(![v.pairs()[0].pair.0, v.pairs()[0].pair.1].contains(&i));
            let mut skills = Skills::default();
            skills.ranks[i] = Some(1);
            skills.ranks[j] = Some(1);
            skills.haste = Some(9999.);
            assert!(closest(id, skills).is_none());
            v.span.target = j;
            assert!(!v.allowed(i));
        }
        for (id, i) in [(29, 2), (75, 1), (24, 0), (58, 2), (11, 2), (23, 1)] {
            assert!(c.select_id(id));
            assert!(c.values.evaluate((i, 3)).is_ok());
        }
    }
    #[test]
    fn extended_start_timing() {
        let mut c = Calculator::default();
        assert!(c.select_id(62));
        assert!(!delayed(62, 3));
        assert!(c.values.evaluate((1, 3)).is_err());
        for (id, i, name, mode) in [
            (62, 0, "粉碎打击", Mode::AfterEnd),
            (10, 2, "星火符刃", Mode::AfterEnd),
            (85, 2, "奥义！雷铠", Mode::AfterEnd),
            (50, 3, "恶魔升华", Mode::Immediate),
            (9, 1, "五骨丰登", Mode::Immediate),
            (32, 0, "绷带牵引", Mode::Immediate),
            (23, 2, "旋风斩", Mode::Immediate),
        ] {
            assert!(c.select_id(id));
            let spell = &HEROES[c.hero].spells[i];
            assert_eq!(spell.name, name);
            assert!(!spell.note.contains("多段") || mode == Mode::AfterEnd);
            let v = &mut c.values;
            v.span.target = i;
            v.span.duration = "5".into();
            v.span.mode = 0;
            assert_eq!(v.input().unwrap().mode, mode);
            if mode == Mode::Immediate {
                assert!(v.evaluate((i, if i == 2 { 0 } else { 2 })).is_ok());
            }
        }
    }
    #[test]
    fn unknown_manual_source() {
        let mut v = Inputs::default();
        v.hero = -999;
        v.span = Span::new(v.hero);
        v.span.duration = "5".into();
        v.haste = ["200".into(), "0".into(), "0".into()];
        v.base[0] = "10".into();
        v.ranks[0] = Some(1);
        assert!(!v.allowed(0));
        v.manual[0] = true;
        assert_eq!(v.input().unwrap().enabled, 0);
        v.span.enabled = 1;
        assert_eq!(v.input().unwrap().enabled, 1);
        for r in [None, Some(0)] {
            v.ranks[0] = r;
            assert!(!v.allowed(0));
        }
        v.ranks[0] = Some(1);
        for cd in ["", "0", "NaN"] {
            v.base[0] = cd.into();
            assert!(!v.allowed(0));
        }
    }
    #[test]
    fn policy_matrix() {
        let mut c = Calculator::default();
        for (id, d, mask, all) in [
            (23, 5, 7, 7),
            (75, 15, 4, 6),
            (58, 15, 1, 1),
            (27, 25, 2, 6),
            (24, 8, 0, 1),
            (11, 7, 0, 1),
            (36, 10, 1, 1),
            (15, 8, 5, 5),
            (67, 8, 0, 4),
            (29, 6, 2, 6),
            (2, 3, 3, 7),
            (266, 10, 6, 6),
        ] {
            assert!(c.select_id(id));
            let v = &mut c.values;
            let x = v.input().unwrap();
            assert_eq!((x.duration, x.enabled), (d * S, mask), "{id}");
            v.span.enabled = 15;
            let y = v.input().unwrap();
            assert_eq!(y.enabled, all);
            for repeat in [true, false] {
                let r = v.calculate(y, repeat).unwrap();
                assert!(r.at_need.unwrap().ready);
                if id == 11 {
                    assert_eq!(r.at_need.unwrap().casts[0], 1);
                }
            }
            v.ranks = [None, Some(0), None, Some(1)];
            assert_eq!(v.input().unwrap().enabled, 0);
        }
        for id in [92, 34] {
            c.select_id(id);
            let v = &mut c.values;
            v.span.mode = 0;
            v.span.duration = "15".into();
            v.base[3] = "5".into();
            assert!(solve(v.input().unwrap(), false).unwrap().need.is_none());
        }
        c.select_id(22);
        let v = &mut c.values;
        v.span.duration = "5".into();
        v.span.enabled = 15;
        assert_eq!(v.input().unwrap().enabled, 2);
        v.span.target = 1;
        assert_eq!(v.input().unwrap().enabled, 8);
    }
    #[test]
    fn full_rank() {
        let mut c = Calculator::default();
        c.select_id(23);
        let h = &HEROES[c.hero];
        let v = &mut c.values;
        let floor = [5, 5, 5, 3].map(Some);
        for (i, r) in floor.into_iter().enumerate() {
            v.rank(h, i, r)
        }
        v.haste = ["180".into(), "0".into(), "150".into()];
        v.tune(h, floor, false);
        assert_eq!(v.ranks, floor);
        let y = solve(v.input().unwrap(), false).unwrap();
        assert_eq!(y.need, Some(140));
        assert!(y.current.ready && !y.current.boundary);
        assert_eq!(y.current.casts, [2, 1, 1, 0]);
        assert!(y.at_need.unwrap().boundary);
        v.haste = ["139.999999".into(), "0".into(), "150".into()];
        assert_eq!(solve(v.input().unwrap(), false).unwrap().gap, Some(1));
        v.haste[1] = "0.000001".into();
        assert_eq!(solve(v.input().unwrap(), false).unwrap().gap, Some(0));
    }
    #[test]
    fn windows() {
        let mut c = Calculator::default();
        assert!(c.select_id(23));
        let h = &HEROES[c.hero];
        let v = &mut c.values;
        v.rank(h, 2, Some(5));
        v.rank(h, 3, Some(3));
        let row = |v: &Inputs, r| solve(v.input().unwrap(), r).unwrap();
        let mut fractional = v.clone();
        fractional.haste[0] = "214.99".into();
        let r = row(&fractional, false);
        assert_eq!((r.need, r.gap, r.current.ready), (Some(215), Some(0), true));
        assert_eq!(row(v, false).need, Some(215));
        assert_eq!(row(v, false).gap, Some(15));
        assert_eq!(row(v, true).need, Some(267));
        assert_eq!(row(v, true).at_need.unwrap().hit, Some(1));
        assert_eq!(row(v, false).at_need.unwrap().casts, [2, 2, 2, 0]);
        for (repeat, e) in [(false, 1), (true, 4)] {
            let mut x = v.clone();
            x.tune(h, [None; 4], repeat);
            assert_eq!(x.ranks, [1, 1, e, 3].map(Some));
            let before = x.clone();
            x.tune(h, [None; 4], repeat);
            assert!(x == before);
        }
        assert!(delayed(92, 3) && delayed(266, 0) && delayed(34, 3) && delayed(24, 2));
        assert_eq!(preset(15, 3, Some(2)), Some(10));
        assert!(v.summary().unwrap().contains("差15"));
        v.span.enabled = 1;
        assert!(row(v, false).need > Some(215));
        v.span.mode = 1;
        assert_eq!(row(v, false).need, Some(1500));
        v.span.mode = 2;
        assert_eq!(row(v, false).need, None);
        v.span.mode = 0;
        v.rank(h, 0, None);
        assert_eq!(row(v, false).need, Some(1500));
        v.rank(h, 3, Some(0));
        assert!(v.summary().is_none());
        v.rank(h, 3, Some(1));
        v.rank(h, 0, Some(2));
        v.manual[0] = true;
        v.base[0] = "11".into();
        v.tune(h, [None; 4], false);
        assert_eq!(v.ranks, [2, 1, 5, 3].map(Some));
        assert_eq!(v.base[0], "11");
        assert_eq!(v.shared(), Some(200 * H));
        assert!(c.select_id(22));
        assert!(!c.values.span.active);
    }
}

#[cfg(test)]
mod live_input {
    use super::*;
    #[derive(Default)]
    struct Panel(Live, i64, Skills, u32);
    impl cpui::App for Panel {
        fn ui(&mut self, ui: &mut Ui) {
            self.3 += 1;
            self.2.haste = Some(200. + self.3 as f64);
            ui.scroll().both_axes().fill().gap(5).children(|ui| {
                self.0
                    .show(ui, self.1, Some((self.3 as f64, self.2)), Some(16), None)
            });
        }
    }
    #[test]
    fn clicks() -> crate::Result<()> {
        let mut p = Panel::default();
        p.1 = 23;
        p.2.ranks = [1, 1, 5, 3].map(Some);
        let mut ctx = cpui::Context::new(crate::palette(false));
        let mut buf = cpui::Offscreen::new(800., 480., 1.5)?;
        macro_rules! frames {
            () => {
                for _ in 0..6 {
                    ctx.frame(&mut buf, &mut p);
                }
            };
        }
        macro_rules! click {
            ($label:expr,$nth:expr) => {{
                frames!();
                let b = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .filter(|(_, n)| n.label().or(n.value()) == Some($label))
                    .filter_map(|(_, n)| n.bounds())
                    .nth($nth)
                    .expect($label);

                ctx.input.pointer =
                    Some((((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut p);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut p);
                ctx.input.down = false;
                ctx.input.released = true;
                ctx.frame(&mut buf, &mut p);
                frames!();
            }};
        }
        frames!();
        click!("", 0);
        let haste = Some((201 + p.3 as u128) * H);
        for c in ["1", "2"] {
            ctx.input.text = c.into();
            frames!();
        }
        let trial = p.0.trial.as_ref().unwrap();
        assert_eq!(trial.time(), "12");
        assert_eq!(trial.shared(), haste);
        click!("恢复本局自动", 0);
        assert!(p.0.trial.is_none());
        Ok(())
    }
}
