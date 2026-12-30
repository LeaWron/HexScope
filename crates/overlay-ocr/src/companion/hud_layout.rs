//! Draw commands and hit regions share 396-wide logical coordinates.
use super::*;
use std::cell::Cell;
pub const WHITE: u32 = 0xf3f7ff;
const MUTED: u32 = 0xb2c5dd;
const BLUE: u32 = 0x79ccff;
pub(super) const GREEN: u32 = 0x5ce3ad;
const PURPLE: u32 = 0xd07dff;
const GOLD: u32 = 0xf0b956;
const CARD: u32 = 0x192940;
fn rarity(r: AugmentRarity) -> u32 {
    match r {
        AugmentRarity::Silver => 0x9bb3cb,
        AugmentRarity::Gold => GOLD,
        AugmentRarity::Prismatic => PURPLE,
        _ => 0x6e85a4,
    }
}
pub fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}
pub enum Paint {
    Box {
        from: u32,
        to: u32,
        radius: i32,
        edge: u32,
        dashed: bool,
    },
    Text(String, i32, u32, bool),
    Icon(IconPixels, i32),
    Check,
    ShopDot,
}
pub struct Node {
    pub r: Rect,
    pub paint: Paint,
}
#[derive(Default)]
pub struct Scene {
    pub nodes: Vec<Node>,
    hits: Vec<(Rect, Event)>,
    zones: [Option<(Rect, usize)>; 4],
    offsets: [usize; 4],
    field: Option<Rect>,
    tips: Vec<(Rect, String)>,
}
impl Scene {
    fn push(&mut self, r: Rect, paint: Paint) {
        self.nodes.push(Node { r, paint })
    }
    fn panel(&mut self, r: Rect, from: u32, to: u32, radius: i32, edge: u32, dashed: bool) {
        self.push(
            r,
            Paint::Box {
                from,
                to,
                radius,
                edge,
                dashed,
            },
        )
    }
    fn card(&mut self, r: Rect) {
        self.panel(r, CARD, CARD, 7, 0, false)
    }
    fn label(&mut self, r: Rect, s: impl Into<String>, size: i32, color: u32, center: bool) {
        self.push(r, Paint::Text(s.into(), size, color, center))
    }
    fn pill(&mut self, r: Rect, s: impl Into<String>, color: u32) {
        self.panel(r, 0x122037, 0x122037, r.h / 2, color, false);
        self.label(r, s, 12, color, true)
    }
    fn icon(&mut self, r: Rect, image: &Option<IconPixels>, name: &str, edge: u32, round: i32) {
        let d = if edge == 0 {
            0
        } else if r.w <= 22 {
            1
        } else {
            2
        };
        for inset in 0..d.max(1) {
            self.panel(
                rect(r.x + inset, r.y + inset, r.w - inset * 2, r.h - inset * 2),
                0x253954,
                0x17263c,
                round - inset,
                edge,
                false,
            );
        }
        if let Some(src) = image {
            self.push(
                rect(r.x + d, r.y + d, r.w - 2 * d, r.h - 2 * d),
                Paint::Icon(src.clone(), round - d),
            )
        } else {
            self.label(
                r,
                name.chars().take(1).collect::<String>(),
                (r.h / 2 + 1).min(16),
                WHITE,
                true,
            )
        }
    }
    fn item(&mut self, r: Rect, item: &HudItemChip, stats: Option<(f64, u64)>) {
        self.icon(r, &item.icon, &item.name, 0, 6);
        let mut tip = item.name.clone();
        if let Some((rate, n)) = stats.or(item.win_rate.map(|v| (v, item.games))) {
            tip += &format!("  {rate:.1}% · {n}场")
        }
        if item.owned {
            self.push(r, Paint::Check);
            tip += "  已购"
        }
        self.tips.push((r, tip))
    }
    fn header(&mut self, v: &GameHudView, fold: bool, focused: bool) -> i32 {
        self.hits.push((rect(0, 0, 396, 36), Event::Moved));
        for x in [10, 15] {
            for y in [12, 17, 22] {
                self.panel(rect(x, y, 2, 2), MUTED, MUTED, 1, MUTED, false)
            }
        }
        self.icon(rect(24, 7, 22, 22), &v.hero_icon, &v.hero_name, 0, 11);
        let end = if fold { 332 } else { 264 };
        let mut right = end - 4;
        if !fold {
            right -= 78;
            self.pill(
                ROUND,
                format!(
                    "{} ▾",
                    if v.round_label.is_empty() {
                        "自动"
                    } else {
                        &v.round_label
                    }
                ),
                GOLD,
            );
        }
        if let Some((s, t)) = &v.status_pill
            && (fold || v.hero_name.chars().count() <= 3)
        {
            right -= 78;
            self.pill(
                rect(right, 8, 78, 20),
                s,
                match t {
                    1 => GREEN,
                    2 => BLUE,
                    _ => PURPLE,
                },
            )
        } else if v.shop_open {
            right -= 16;
            self.push(rect(right, 13, 10, 10), Paint::ShopDot);
        }
        self.label(rect(54, 0, right - 58, 36), &v.hero_name, 16, WHITE, false);
        if !fold {
            let r = rect(264, 0, 68, 36);
            self.hits.push((r, Event::ToggleExpand));
            self.label(
                r,
                if v.expanded {
                    "出装 ▴"
                } else {
                    "出装 ▾"
                },
                14,
                BLUE,
                true,
            )
        }
        for (x, s, e) in [
            (332, if fold { "+" } else { "−" }, Event::Collapsed(!fold)),
            (364, "×", Event::Hide),
        ] {
            let r = rect(x, 0, 32, 36);
            self.hits.push((r, e));
            self.label(r, s, 19, WHITE, true)
        }
        if fold {
            return 36;
        }
        let cells = v.held.len() + usize::from(v.held.len() < 12);
        for i in 0..cells {
            let x = 12 + (i % 6) as i32 * 62;
            let y = 44 + (i / 6) as i32 * 66;
            let cell = rect(x, y, 62, 62);
            if let Some(a) = v.held.get(i) {
                self.icon(
                    rect(x + 11, y, 40, 40),
                    &a.icon,
                    &a.name,
                    rarity(a.rarity),
                    8,
                );
                self.label(rect(x + 2, y + 41, 58, 19), &a.name, 12, WHITE, true);
                self.hits.push((cell, Event::OpenSlot(a.slot)));
                self.tips.push((cell, a.name.clone()))
            } else {
                self.panel(rect(x + 6, y, 50, 54), CARD, CARD, 8, BLUE, true);
                self.label(rect(x, y, 62, 29), "+", 21, BLUE, true);
                self.label(rect(x, y + 26, 62, 22), "补录", 12, BLUE, true);
                self.hits.push((cell, Event::OpenAddSlot));
            }
        }
        let mut y = 44 + cells.div_ceil(6) as i32 * 66;
        if v.expanded || v.search.is_some() || v.pick_banner.is_some() {
            self.panel(rect(12, y - 3, 372, 1), 0x324763, 0x324763, 0, 0, false);
        }
        if let Some(p) = &v.search {
            let field = rect(12, y, if p.editing_existing { 266 } else { 318 }, 32);
            self.panel(field, CARD, CARD, 6, if focused { BLUE } else { 0 }, false);
            self.field = Some(field);
            let empty = p.query.is_empty();
            self.label(
                rect(21, y, if p.editing_existing { 254 } else { 306 }, 32),
                if focused {
                    format!("{}|", p.query)
                } else if empty {
                    "输入中文或拼音".into()
                } else {
                    p.query.clone()
                },
                14,
                if empty { MUTED } else { WHITE },
                false,
            );
            for (x, s, c, e) in [
                (332, "返回", BLUE, Event::SearchBack),
                (280, "移除", 0xff858d, Event::RemoveSlot(p.slot)),
            ]
            .into_iter()
            .take(1 + p.editing_existing as usize)
            {
                let r = rect(x, y, 52, 32);
                self.label(r, s, 14, c, true);
                self.hits.push((r, e))
            }
            y += 37;
            for (i, (s, c)) in [
                ("全部", BLUE),
                ("棱彩", PURPLE),
                ("黄金", GOLD),
                ("白银", MUTED),
            ]
            .into_iter()
            .enumerate()
            {
                let r = rect(12 + i as i32 * 78, y, 72, 25);
                if p.active_tier == i {
                    self.pill(r, s, c)
                } else {
                    self.label(r, s, 13, MUTED, true)
                }
                if !p.locked_tier {
                    self.hits.push((r, Event::SearchTier(i)))
                }
            }
            if p.locked_tier {
                self.label(rect(324, y, 60, 25), "已锁定", 12, MUTED, true)
            }
            return y + 32;
        }
        if let Some(s) = &v.pick_banner {
            self.panel(rect(12, y, 372, 26), 0x213b59, 0x262b50, 6, 0, false);
            self.label(rect(18, y, 360, 26), s, 13, BLUE, true);
            y += 32
        }
        if v.expanded {
            let n = if v.show_archmage_tab { 3 } else { 2 };
            let w = 372 / n;
            for (i, (s, t)) in [
                ("常规出装", HudTabKind::General),
                ("海克斯联动", HudTabKind::Synergy),
                ("大法师", HudTabKind::Archmage),
            ]
            .into_iter()
            .take(n as usize)
            .enumerate()
            {
                let x = 12 + i as i32 * w;
                let r = rect(x, y, w, 34);
                let active = t == v.active_tab;
                self.hits.push((r, Event::SelectHudTab(t)));
                if active {
                    self.card(r);
                    self.panel(rect(x + 8, y + 32, w - 16, 2), BLUE, BLUE, 1, 0, false)
                }
                let badge = match t {
                    HudTabKind::Archmage => Some(("实时".to_string(), PURPLE)),
                    HudTabKind::Synergy if v.synergy_count > 0 => {
                        Some((v.synergy_count.to_string(), BLUE))
                    }
                    _ => None,
                };
                self.label(
                    rect(x, y, w - if badge.is_some() { 36 } else { 0 }, 34),
                    s,
                    14,
                    if active { WHITE } else { MUTED },
                    true,
                );
                if let Some((b, c)) = badge {
                    self.pill(rect(x + w - 39, y + 7, 36, 20), b, c)
                }
            }
            y += 40
        }
        y
    }
    fn stats(&mut self, x: i32, y: i32, w: i32, rate: f64, n: u64) {
        self.label(rect(x, y, w, 19), format!("{rate:.1}%"), 14, GREEN, true);
        self.label(rect(x, y + 19, w, 17), format!("{n}场"), 12, MUTED, true)
    }
    fn chain(&mut self, x: i32, y: i32, w: i32, row: &HudBuildRow, limit: usize) {
        let items = &row.items[..row.items.len().min(limit)];
        let count = items.len().max(1) as i32;
        let step = ((w + 16) / count).min(50);
        let size = 32.min((step - 4).max(1));
        for (i, item) in items.iter().enumerate() {
            let left = x + i as i32 * step;
            if i > 0 && step - size >= 10 {
                self.label(
                    rect(left - step + size, y, step - size, 36),
                    "›",
                    16,
                    MUTED,
                    true,
                )
            }
            self.item(
                rect(left, y + (36 - size) / 2, size, size),
                item,
                Some((row.win_rate, row.games)),
            )
        }
    }
    fn section(&mut self, id: usize, r: Rect, title: &str, n: usize, limit: usize) -> usize {
        let h = n.min(limit) as i32 * r.h;
        let max = n.saturating_sub(limit);
        let offset = self.offsets[id].min(max);
        self.offsets[id] = offset;
        self.zones[id] = Some((rect(r.x, r.y, r.w, h + 26), max));
        self.label(rect(r.x, r.y, 90, 26), title, 14, WHITE, false);
        self.card(rect(r.x, r.y + 26, r.w, h));
        if max > 0 {
            self.bar(r.x + r.w - 5, r.y + 26, h, offset, max, limit);
        }
        offset
    }
    fn bar(&mut self, x: i32, y: i32, h: i32, pos: usize, max: usize, limit: usize) {
        let size = (h * limit as i32 / (max + limit) as i32).max(10);
        self.panel(
            rect(x, y + (h - size) * pos as i32 / max as i32, 3, size),
            MUTED,
            MUTED,
            1,
            0,
            false,
        );
    }
    fn general(&mut self, v: &GameHudView) -> i32 {
        let mut y = 0;
        if let Some(a) = v.skill_orders.first() {
            self.label(rect(14, y, 78, 32), "技能加点", 14, WHITE, false);
            for (i, k) in a
                .order
                .chars()
                .filter(|c| "QWER".contains(*c))
                .take(3)
                .enumerate()
            {
                let x = 92 + i as i32 * 38;
                if i > 0 {
                    self.label(rect(x - 14, y, 14, 32), "›", 14, MUTED, true)
                }
                let color = match k {
                    'Q' => 0x275b9b,
                    'W' => 0x147765,
                    'E' => 0x7844aa,
                    _ => 0x925524,
                };
                self.panel(rect(x, y + 4, 24, 24), color, color, 5, 0, false);
                self.label(rect(x, y + 4, 24, 24), k.to_string(), 15, WHITE, true)
            }
            self.label(
                rect(202, y, 180, 32),
                format!("选用 {:.1}% · 胜率 {:.1}%", a.pick_rate, a.win_rate),
                12,
                MUTED,
                true,
            );
            y += 34;
            if v.skill_orders.len() > 1 {
                for (i, b) in v.skill_orders.iter().skip(1).take(2).enumerate() {
                    self.pill(
                        rect(12 + i as i32 * 188, y, 182, 24),
                        format!("{} · 胜率 {:.1}%", b.order, b.win_rate),
                        MUTED,
                    )
                }
                y += 28
            }
        }
        let mut bottom = y;
        for (id, x, title, n) in [
            (0, 12, "出门装", v.starters.len()),
            (1, 200, "鞋子", v.boots.len()),
        ] {
            if n == 0 {
                continue;
            }
            let start = self.section(id, rect(x, y, 182, 38), title, n, 3);
            for i in 0..n.min(3) {
                let top = y + 27 + i as i32 * 38;
                if id == 0 {
                    let row = &v.starters[start + i];
                    self.chain(16, top, 88, row, 4);
                    self.stats(120, top, 66, row.win_rate, row.games);
                } else {
                    let b = &v.boots[start + i];
                    self.item(rect(212, top + 2, 32, 32), b, None);
                    if let Some(rate) = b.win_rate {
                        self.stats(258, top, 110, rate, b.games)
                    }
                }
            }
            bottom = bottom.max(y + 26 + n.min(3) as i32 * 38);
        }
        y = bottom;
        if !v.cores.is_empty() {
            let start = self.section(2, rect(12, y, 370, 38), "核心组合", v.cores.len(), 3);
            y += 26;
            for row in v.cores.iter().skip(start).take(3) {
                self.chain(18, y + 1, 245, row, row.items.len());
                self.stats(278, y + 1, 94, row.win_rate, row.games);
                y += 38;
            }
        }
        if !v.popular.is_empty() {
            let start = self.section(
                3,
                rect(12, y, 370, 56),
                "热门单件",
                v.popular.len().div_ceil(6),
                2,
            );
            y += 26;
            for row in v.popular.chunks(6).skip(start).take(2) {
                for (i, b) in row.iter().enumerate() {
                    let x = 12 + i as i32 * 61;
                    self.item(rect(x + 15, y, 32, 32), b, None);
                    if let Some(rate) = b.win_rate {
                        self.label(
                            rect(x, y + 33, 61, 19),
                            format!("{rate:.1}%"),
                            12,
                            MUTED,
                            true,
                        )
                    }
                }
                y += 56;
            }
        }
        y
    }
    fn body(&mut self, v: &GameHudView) -> i32 {
        let mut y = 0;
        if let Some(p) = &v.search {
            for a in &p.candidates {
                let lines = wrap(&a.subtitle, 46);
                let height = 54 + 19 * (lines.len() as i32 - 1);
                let r = rect(12, y, 370, height);
                self.card(r);
                self.hits.push((r, Event::SearchPick(a.id)));
                self.icon(
                    rect(18, y + 10, 32, 32),
                    &a.icon,
                    &a.name,
                    rarity(a.rarity),
                    6,
                );
                self.label(rect(58, y, 230, 27), &a.name, 15, WHITE, false);
                self.label(
                    rect(288, y, 90, 27),
                    &a.tier_rank,
                    14,
                    rarity(a.rarity),
                    true,
                );
                for (i, line) in lines.into_iter().enumerate() {
                    self.label(
                        rect(58, y + 26 + 19 * i as i32, 319, 21),
                        line,
                        12,
                        MUTED,
                        false,
                    )
                }
                self.tips.push((r, format!("{}  {}", a.name, a.subtitle)));
                y += height + 4
            }
            if y == 0 {
                self.label(rect(12, 0, 370, 30), "无匹配结果", 13, MUTED, true);
                y = 30
            }
        } else if v.expanded {
            match v.active_tab {
                HudTabKind::General => return self.general(v),
                HudTabKind::Synergy => {
                    if v.synergies.is_empty() {
                        self.label(rect(12, 0, 370, 32), "当前暂无联动装备", 14, MUTED, true);
                        return 32;
                    }
                    // T02 merges by item ID and sorts by win rate and sample size.
                    for row in &v.synergies {
                        let mut names = wrap(&row.item.name, 28);
                        if names.len() > 2 {
                            let rest = names.split_off(1).concat();
                            names.push(rest);
                        }
                        let extra = if names.len() > 1 { 20 } else { 0 };
                        let h =
                            54 + extra + ((row.triggers.len().saturating_sub(1) / 10) as i32) * 22;
                        self.card(rect(12, y, 370, h));
                        self.item(
                            rect(20, y + 10, 34, 34),
                            &row.item,
                            Some((row.win_rate, row.games)),
                        );
                        for (i, name) in names.into_iter().enumerate() {
                            self.label(
                                rect(66, y + 2 + i as i32 * 20, 216, 21),
                                name,
                                15,
                                WHITE,
                                false,
                            )
                        }
                        for (i, a) in row.triggers.iter().enumerate() {
                            let r = rect(
                                66 + i as i32 % 10 * 22,
                                y + extra + 28 + i as i32 / 10 * 22,
                                18,
                                18,
                            );
                            self.icon(r, &a.icon, &a.name, rarity(a.rarity), 4);
                            self.tips.push((r, a.name.clone()))
                        }
                        self.stats(284, y + 9, 94, row.win_rate, row.games);
                        y += h + 5
                    }
                }
                HudTabKind::Archmage => {
                    if let Some(a) = &v.archmage {
                        self.panel(rect(12, 0, 370, 52), 0x533476, 0x203d68, 8, 0, false);
                        self.label(rect(24, 0, 159, 52), &a.haste, 21, WHITE, false);
                        for (i, s) in a.ranks.iter().enumerate() {
                            self.pill(rect(185 + i as i32 * 48, 14, 42, 24), s, WHITE)
                        }
                        y += 59;
                        for p in &a.pairs {
                            let (bg, c) = match p.tone {
                                2 => (0x103b35, GREEN),
                                1 => (0x42301f, GOLD),
                                _ => (CARD, MUTED),
                            };
                            self.panel(rect(12, y, 370, 60), bg, bg, 8, c, false);
                            self.label(rect(24, y + 3, 102, 28), &p.label, 16, WHITE, false);
                            self.pill(rect(135, y + 6, 236, 22), &p.status, c);
                            self.label(rect(24, y + 30, 133, 26), &p.ranks_text, 13, MUTED, false);
                            self.label(
                                rect(159, y + 30, 213, 26),
                                &p.threshold_text,
                                13,
                                WHITE,
                                true,
                            );
                            y += 66
                        }
                        if let Some(s) = &a.suggestion {
                            self.panel(rect(12, y, 370, 30), 0x291f42, 0x291f42, 6, PURPLE, true);
                            self.label(rect(17, y, 360, 30), s, 12, PURPLE, true);
                            y += 34
                        }
                    }
                }
            }
        }
        y
    }
}
#[derive(Default)]
pub struct Drag(Cell<Option<(i32, i32)>>);
impl Drag {
    pub fn start(&self, x: i32, y: i32) {
        self.0.set(Some((x, y)))
    }
    pub fn offset(&self) -> Option<(i32, i32)> {
        self.0.get()
    }
    pub fn moving(&self, flags: usize) -> bool {
        const MK_LBUTTON: usize = 1;
        self.offset().is_some() && flags & MK_LBUTTON != 0
    }
    pub fn finish(&self) -> bool {
        self.0.take().is_some()
    }
}
pub fn drag_position(offset: (i32, i32), cursor: (i32, i32), limits: (i32, i32)) -> (i32, i32) {
    (
        (cursor.0 - offset.0).clamp(0, limits.0.max(0)),
        (cursor.1 - offset.1).clamp(0, limits.1.max(0)),
    )
}
const ROUND: Rect = Rect {
    x: 182,
    y: 7,
    w: 78,
    h: 22,
};
fn wrap(text: &str, max: i32) -> Vec<String> {
    crate::screen::wrap_line(text, max, |ch| if ch.is_ascii() { 1 } else { 2 })
        .into_iter()
        .map(str::to_owned)
        .collect()
}
pub struct Layout {
    menu: Option<usize>,
    rounds: usize,
    selected: usize,
    pub offsets: [usize; 4],
    folded: bool,
    pub fixed: Scene,
    pub body: Scene,
    pub top: i32,
    pub height: i32,
    pub scale: f32,
    pub scroll: Cell<i32>,
    pub max_scroll: i32,
}
impl Layout {
    pub fn new(v: &GameHudView, w: i32, h: i32, dpi: u32, fold: bool) -> Self {
        let mut fixed = Scene::default();
        let mut body = Scene::default();
        let top = fixed.header(v, fold, false);
        let total = if fold { 0 } else { body.body(v) };
        let scale = ((h as f32 / 1080.).powf(0.75) * (dpi as f32 / 96.).powf(0.25))
            .clamp(0.75, 2.5)
            .min((w - 24).max(1) as f32 / 396.)
            .min(h as f32 / (top + total.min(70) + 8) as f32);
        let general = v.expanded && v.search.is_none() && v.active_tab == HudTabKind::General;
        // Skills, two three-row sections and two rows of popular items.
        const GENERAL_HEIGHT: i32 = 34 + 28 + 2 * (26 + 3 * 38) + 26 + 2 * 56;
        let content = total.min(if general { GENERAL_HEIGHT } else { 455 });
        // Leave the lower 40% for portraits and the minimap at the default anchor.
        let scale = if general && !fold {
            let available = 0.60 - GameStyle::default().xy().1;
            scale.min(h as f32 * available / (top + content + 8) as f32)
        } else {
            scale
        };
        let viewport = content.min((h as f32 / scale).floor() as i32 - top - 8).max(0);
        let height = top + viewport + if fold { 0 } else { 8 };
        Self {
            menu: None,
            rounds: v.round_max.max(8) as usize + 1,
            selected: v.round_manual.unwrap_or(0) as usize,
            offsets: [0; 4],
            folded: fold,
            fixed,
            body,
            top,
            height,
            scale,
            scroll: Cell::new(0),
            max_scroll: total - viewport,
        }
    }
    pub fn px(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }
    pub fn bounds(&self, w: i32, h: i32, style: GameStyle) -> Rect {
        let (width, height) = (self.px(396), self.px(self.height));
        let (a, b) = style.xy();
        let default = GameStyle::default();
        let (x, y) = if (style.x, style.y) == (default.x, default.y) {
            (w - width - 12, (h as f32 * b).round() as i32)
        } else {
            (
                ((w - width) as f32 * a).round() as i32,
                (h as f32 * b).round() as i32,
            )
        };
        rect(x.clamp(0, w - width), y.clamp(0, h - height), width, height)
    }
    pub fn restore_scroll(&mut self, previous: &Self, old: &GameHudView, new: &GameHudView) {
        fn search_key(view: &GameHudView) -> Option<(usize, usize, &str)> {
            view.search
                .as_ref()
                .map(|p| (p.slot, p.active_tier, p.query.as_str()))
        }
        if old.hero_name == new.hero_name
            && old.active_tab == new.active_tab
            && search_key(old) == search_key(new)
        {
            self.offsets = previous.offsets;
            if !self.folded {
                self.menu = previous.menu.map(|n| n.min(self.rounds - 5))
            }
            self.refresh(new, false);
            self.scroll.set(previous.scroll.get().min(self.max_scroll));
        }
    }
    pub fn refresh(&mut self, v: &GameHudView, focused: bool) {
        self.fixed = Scene::default();
        self.fixed.header(v, self.folded, focused);
        if !self.folded {
            self.body = Scene {
                offsets: self.offsets,
                ..Default::default()
            };
            self.body.body(v);
            self.offsets = self.body.offsets;
        }
    }
    fn contains(&self, r: Rect, x: i32, y: i32) -> bool {
        (self.px(r.x)..self.px(r.x + r.w)).contains(&x)
            && (self.px(r.y)..self.px(r.y + r.h)).contains(&y)
    }
    fn menu_rect(&self) -> Rect {
        rect(172, 32, 100, 5 * ((self.height - 32) / 5).min(24))
    }
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }
    pub fn dismiss(&mut self) -> bool {
        self.menu.take().is_some()
    }
    pub fn popup(&self) -> Option<Scene> {
        let start = self.menu?;
        let r = self.menu_rect();
        let mut s = Scene::default();
        s.panel(r, CARD, CARD, 5, GOLD, false);
        for i in 0..5 {
            let n = start + i;
            let name = if n == 0 {
                "自动".into()
            } else {
                format!("第 {n} 轮")
            };
            let chosen = n == self.selected;
            s.label(
                rect(r.x, r.y + i as i32 * (r.h / 5), 94, r.h / 5),
                if chosen { format!("✓ {name}") } else { name },
                (r.h / 5 - 2).min(13),
                if chosen { GOLD } else { WHITE },
                true,
            )
        }
        s.bar(266, r.y, r.h, start, self.rounds - 5, 5);
        Some(s)
    }
    pub fn needs_activation(&self, x: i32, y: i32) -> bool {
        self.menu_open()
            || self.round_at(x, y)
            || self.search_at(x, y)
            || matches!(
                self.hit(x, y),
                Some(Event::Moved | Event::OpenSlot(_) | Event::OpenAddSlot)
            )
    }
    pub fn search_at(&self, x: i32, y: i32) -> bool {
        self.menu.is_none() && self.fixed.field.is_some_and(|r| self.contains(r, x, y))
    }
    pub fn round_at(&self, x: i32, y: i32) -> bool {
        !self.folded
            && (self.contains(ROUND, x, y)
                || self.menu.is_some() && self.contains(self.menu_rect(), x, y))
    }
    pub fn click(&mut self, x: i32, y: i32) -> Option<Event> {
        if let Some(start) = self.menu.take() {
            let r = self.menu_rect();
            if self.contains(r, x, y) {
                let i = (1..5).filter(|i| y >= self.px(r.y + i * (r.h / 5))).count();
                let n = (start + i) as u8;
                return Some(Event::SetRound((n != 0).then_some(n)));
            }
            if self.round_at(x, y) {
                return None;
            }
        } else if self.round_at(x, y) {
            self.menu = Some(self.selected.saturating_sub(2).min(self.rounds - 5));
            return None;
        }
        self.hit(x, y)
    }
    pub fn route(&mut self, x: i32, y: i32, delta: i32) {
        let step = -(delta.signum() as isize) * ((delta.abs() / 120).max(1) as isize);
        let advance = |pos: &mut usize, max: usize| {
            let old = *pos;
            *pos = pos.saturating_add_signed(step).min(max);
            old != *pos
        };
        let menu = self.menu_rect();
        if self.contains(menu, x, y)
            && let Some(pos) = &mut self.menu
        {
            if advance(pos, self.rounds - 5) {
                return;
            }
        } else if (self.px(self.top)..self.px(self.height - 8)).contains(&y) {
            for (i, z) in self.body.zones.iter().enumerate() {
                if let Some((mut r, max)) = *z {
                    r.y += self.top - self.scroll.get();
                    if self.contains(r, x, y) && advance(&mut self.offsets[i], max) {
                        return;
                    }
                }
            }
        }
        self.wheel(delta)
    }
    pub fn wheel(&self, delta: i32) {
        self.scroll.set(
            (self.scroll.get() - (delta as f32 * 0.5).round() as i32).clamp(0, self.max_scroll),
        )
    }
    pub fn thumb(&self) -> Option<Rect> {
        if self.max_scroll == 0 {
            return None;
        }
        let h = self.height - self.top - 8;
        let size = (h * h / (h + self.max_scroll)).max(18).min(h);
        Some(rect(
            388,
            self.top
                + ((h - size) as i64 * self.scroll.get() as i64 / self.max_scroll as i64) as i32,
            4,
            size,
        ))
    }
    fn region<T>(
        &self,
        x: i32,
        y: i32,
        get: impl Fn(&Scene) -> &[(Rect, T)],
    ) -> Option<(Rect, &T)> {
        let (s, dy) = if y < self.px(self.top) {
            (&self.fixed, 0)
        } else if y < self.px(self.height - 8) {
            (&self.body, self.top - self.scroll.get())
        } else {
            return None;
        };
        get(s).iter().rev().find_map(|(r, v)| {
            let r = rect(r.x, r.y + dy, r.w, r.h);
            (x >= self.px(r.x)
                && x < self.px(r.x + r.w)
                && y >= self.px(r.y)
                && y < self.px(r.y + r.h))
            .then_some((r, v))
        })
    }
    pub fn hit(&self, x: i32, y: i32) -> Option<Event> {
        self.region(x, y, |s| &s.hits).map(|(_, e)| *e)
    }
    pub fn tip(&self, x: i32, y: i32) -> Option<(Rect, String)> {
        if self.menu.is_some() {
            return None;
        }
        let (r, s) = self.region(x, y, |s| &s.tips)?;
        let w = (s
            .chars()
            .map(|c| if c.is_ascii() { 9 } else { 14 })
            .sum::<i32>()
            + 22)
            .clamp(60, 380);
        let y = if r.y >= 35 { r.y - 34 } else { r.y + r.h + 4 };
        Some((
            rect(
                (r.x + (r.w - w) / 2).clamp(8, 388 - w),
                y.clamp(4, self.height - 34),
                w,
                30,
            ),
            s.clone(),
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn make(v: &GameHudView) -> Layout {
        Layout::new(v, 1920, 1080, 96, false)
    }
    #[test]
    fn full_general_shows_both_popular_rows() {
        let v = GameHudView {
            expanded: true,
            skill_orders: ["QWE", "WEQ", "EQW"]
                .map(|order| HudSkillOrder {
                    order: order.into(),
                    ..Default::default()
                })
                .to_vec(),
            starters: vec![HudBuildRow::default(); 3],
            boots: vec![HudItemChip::default(); 3],
            cores: vec![HudBuildRow::default(); 3],
            popular: vec![
                HudItemChip {
                    win_rate: Some(51.2),
                    ..Default::default()
                };
                18
            ],
            ..Default::default()
        };
        let l = make(&v);
        let (zone, _) = l.body.zones[3].unwrap();
        assert_eq!(l.max_scroll, 0);
        assert_eq!(zone.y + zone.h, 480);
        assert_eq!(l.top + zone.y + zone.h + 8, l.height);
        let second = l
            .body
            .nodes
            .iter()
            .filter(|n| {
                n.r.y >= zone.y + 26 + 56 && matches!(&n.paint,Paint::Text(t,..) if t=="51.2%")
            })
            .collect::<Vec<_>>();
        assert_eq!(second.len(), 6);
        assert!(second.iter().all(|n| l.top + n.r.y + n.r.h <= l.height - 8));
        let bounds = l.bounds(1920, 1080, GameStyle::default());
        assert!(bounds.y + bounds.h <= 648);
        let mut v = v;
        v.held = vec![HudAugmentSlot::default(); 6];
        let low = Layout::new(&v, 854, 480, 96, false);
        assert_eq!(low.top, 216);
        assert_eq!(low.max_scroll, 0);
        assert_eq!(low.height, low.top + 480 + 8);
        let bounds = low.bounds(854, 480, GameStyle::default());
        assert!(bounds.y + bounds.h <= 288);
    }
    #[test]
    fn independent_sections_and_popup() {
        let mut v = GameHudView {
            expanded: true,
            skill_orders: vec![HudSkillOrder::default()],
            starters: vec![HudBuildRow::default(); 11],
            boots: vec![HudItemChip::default(); 6],
            cores: vec![HudBuildRow::default(); 5],
            popular: vec![HudItemChip::default(); 24],
            ..Default::default()
        };
        let mut l = make(&v);
        for i in 0..4 {
            let (r, _) = l.body.zones[i].unwrap();
            l.route(r.x + 5, l.top + r.y + 1, -120);
            assert_eq!(l.offsets[i], 1);
            assert_eq!(l.scroll.get(), 0);
        }
        l.route(30, l.top + 46, -1200);
        assert_eq!(l.offsets, [8, 1, 1, 1]);
        l.route(30, l.top + 46, -120);
        assert_eq!(l.scroll.get(), 0);
        let mut next = make(&v);
        next.restore_scroll(&l, &v, &v);
        assert_eq!(next.offsets, l.offsets);
        let old = v.clone();
        v.hero_name = "新英雄".into();
        let mut reset = make(&v);
        reset.restore_scroll(&l, &old, &v);
        assert_eq!(reset.offsets, [0; 4]);
        let height = l.height;
        assert!(l.needs_activation(200, 15));
        l.click(200, 15);
        assert!(l.needs_activation(200, 140));
        assert!(l.popup().is_some());
        assert!(l.menu_open());
        l.route(200, 48, -600);
        assert_eq!(l.click(200, 140), Some(Event::SetRound(Some(8))));
        assert_eq!(l.height, height);
        l.click(200, 15);
        assert_eq!(l.click(200, 40), Some(Event::SetRound(None)));
        l.click(200, 15);
        assert_eq!(l.click(384, 12), None);
        assert!(l.popup().is_none());
        assert!(!l.dismiss());
    }
    #[test]
    fn subtitle_breaks_between_metrics() {
        let text = "第2轮: C #111 · 选5.4% · 胜44.2%(-1.5%)";
        for width in 23..=32 {
            assert_eq!(
                wrap(text, width),
                ["第2轮: C #111 · 选5.4%", "胜44.2%(-1.5%)"]
            );
        }
        assert_eq!(wrap("黄金·白银", 4), ["黄金", "白银"]);
    }
    #[test]
    fn round_menu_dispatches_outside_clicks() {
        let mut l = make(&GameHudView {
            held: vec![HudAugmentSlot {
                slot: 7,
                ..Default::default()
            }],
            ..Default::default()
        });
        for (x, y, event) in [
            (200, 15, None),
            (200, 55, Some(Event::SetRound(Some(1)))),
            (40, 60, Some(Event::OpenSlot(7))),
            (100, 60, Some(Event::OpenAddSlot)),
            (290, 15, Some(Event::ToggleExpand)),
        ] {
            assert_eq!(l.click(200, 15), None);
            assert!(l.menu_open());
            assert_eq!(l.click(x, y), event);
            assert!(!l.menu_open());
        }
    }
    #[test]
    fn message_drag() {
        let drag = Drag::default();
        assert!(!drag.moving(1));
        drag.start(10, 5);
        assert!(drag.moving(1));
        assert_eq!(drag.offset(), Some((10, 5)));
        assert!(drag.moving(5));
        assert!(!drag.moving(4));
        assert!(drag.finish());
        assert!(!drag.finish());
    }
    #[test]
    fn drag_and_top_anchor() {
        let v = GameHudView {
            expanded: true,
            popular: vec![HudItemChip::default(); 60],
            ..Default::default()
        };
        for (w, h) in [
            (1280, 720),
            (1920, 1080),
            (3440, 1440),
            (3840, 2160),
            (800, 600),
        ] {
            let l = Layout::new(&v, w, h, 96, false);
            let small = Layout::new(&v, w, h, 96, true);
            let limits = (w - l.px(396), h - l.px(l.height));
            let pos = drag_position((10, 5), (210, 65), limits);
            let style = GameStyle::default().moved(pos, (limits.0, h));
            assert_eq!(l.bounds(w, h, style).y, small.bounds(w, h, style).y);
            assert_eq!(drag_position((10, 5), (-20, h + 10), limits), (0, limits.1));
        }
    }
    #[test]
    fn candidate_keeps_statistics() {
        let subtitle = "选取 5.66% · 胜率 53.4% (+2.2%) · 19.4万场".repeat(2);
        let v = GameHudView {
            search: Some(HudSearchPanel {
                candidates: vec![HudSearchCandidate {
                    subtitle: subtitle.clone(),
                    tier_rank: "S #7".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut l = make(&v);
        l.refresh(&v, true);
        assert!(l.search_at(40, 120));
        for i in 0..4 {
            let x = 30 + 78 * i;
            assert!(!l.needs_activation(x, 155));
            assert_eq!(l.click(x, 155), Some(Event::SearchTier(i as usize)));
        }
        assert!(!l.needs_activation(40, l.top + 10));
        assert_eq!(l.click(40, l.top + 10), Some(Event::SearchPick(0)));
        assert!(l.body.hits[0].0.h >= 54);
        let lines: Vec<_> = l
            .body
            .nodes
            .iter()
            .filter_map(|n| match &n.paint {
                Paint::Text(t, 12, _, _) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(lines.join(" · "), subtitle);
    }
    #[test]
    fn long_names_keep_shop_indicator_before_round() {
        for name in ["暗裔剑魔", "灰烬驱魔人"] {
            let mut scene = Scene::default();
            scene.header(&GameHudView {
                hero_name: name.into(),
                shop_open: true,
                status_pill: Some(("商店已开".into(), 1)),
                ..Default::default()
            }, false, false);
            let dot = scene.nodes.iter().find(|n| matches!(n.paint, Paint::ShopDot)).unwrap().r;
            assert!(dot.x >= 54 + 16 * name.chars().count() as i32 && dot.x + dot.w < ROUND.x);
        }
    }
    #[test]
    fn slots_tabs_and_title() {
        let mut v = GameHudView {
            expanded: true,
            held: (0..12)
                .map(|slot| HudAugmentSlot {
                    slot,
                    name: format!("海克斯{slot}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let l = make(&v);
        assert!(l.needs_activation(6, 6));
        assert!(l.needs_activation(28, 111));
        for (x, y) in [(290, 16), (344, 16), (380, 16), (320, l.top - 20)] {
            assert!(!l.needs_activation(x, y));
        }
        assert_eq!(l.hit(263, 35), Some(Event::Moved));
        assert_eq!(l.hit(264, 35), Some(Event::ToggleExpand));
        assert_eq!(l.hit(395, 35), Some(Event::Hide));
        assert_eq!(l.hit(28, 111), Some(Event::OpenSlot(6)));
        assert_eq!(l.tip(28, 111).unwrap().1, "海克斯6");
        assert!(!l.fixed.hits.iter().any(|(_, e)| *e == Event::OpenAddSlot));
        let mut partial = v.clone();
        partial.held.pop();
        let smaller = make(&partial);
        assert_eq!(l.top, smaller.top);
        assert!(
            smaller
                .fixed
                .hits
                .iter()
                .any(|(_, e)| *e == Event::OpenAddSlot)
        );
        assert_eq!(
            l.hit(320, l.top - 20),
            Some(Event::SelectHudTab(HudTabKind::Synergy))
        );
        v.show_archmage_tab = true;
        let l = make(&v);
        assert_eq!(
            l.hit(320, l.top - 20),
            Some(Event::SelectHudTab(HudTabKind::Archmage))
        );
        assert!(l.thumb().is_none());
        for (w, h, d) in [
            (1280, 720, 96),
            (1920, 1080, 96),
            (3440, 1440, 120),
            (3840, 2160, 192),
            (640, 480, 240),
        ] {
            let l = Layout::new(&v, w, h, d, false);
            let r = l.bounds(w, h, GameStyle::default());
            assert_eq!(r.x + r.w, w - 12);
            assert!(r.y + r.h <= h);
            assert!(r.w <= w - 24);
            if h == 1080 {
                assert_eq!(r.w, 396)
            }
        }
    }
    #[test]
    fn scroll_clip_and_search() {
        let mut v = GameHudView {
            search: Some(HudSearchPanel {
                candidates: (0..40)
                    .map(|id| HudSearchCandidate {
                        id,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let l = make(&v);
        assert_eq!(l.hit(30, l.top + 3), Some(Event::SearchPick(0)));
        assert_eq!(l.height - l.top, 463);
        l.wheel(-116);
        assert_eq!(l.hit(30, l.top + 3), Some(Event::SearchPick(1)));
        assert_eq!(l.hit(30, l.top - 15), Some(Event::SearchTier(0)));
        l.wheel(-30000);
        assert_eq!(l.scroll.get(), l.max_scroll);
        assert_eq!(l.hit(30, l.height - 18), Some(Event::SearchPick(39)));
        assert!(l.thumb().is_some());
        l.wheel(30000);
        assert_eq!(l.scroll.get(), 0);
        v.search = None;
        v.expanded = true;
        v.popular.push(HudItemChip {
            name: "长剑".into(),
            owned: true,
            ..Default::default()
        });
        let l = make(&v);
        assert!(l.tip(40, l.top + 30).unwrap().1.contains("长剑  已购"));
        assert_eq!(l.height, l.top + 90);
    }

    #[test]
    fn search_lock_and_scroll_reset() {
        let mut v = GameHudView {
            expanded: true,
            search: Some(HudSearchPanel {
                slot: 3,
                editing_existing: true,
                locked_tier: true,
                candidates: vec![HudSearchCandidate::default(); 20],
                ..Default::default()
            }),
            ..Default::default()
        };
        let old = make(&v);
        assert_eq!(old.hit(300, 120), Some(Event::RemoveSlot(3)));
        assert_eq!(old.hit(360, 120), Some(Event::SearchBack));
        assert_eq!(old.hit(40, 157), None);
        old.wheel(-120);
        let mut new = make(&v);
        new.restore_scroll(&old, &v, &v);
        assert_eq!(new.scroll.get(), 60);
        let prev = v.clone();
        v.search.as_mut().unwrap().query = "wu".into();
        let mut new = make(&v);
        new.restore_scroll(&old, &prev, &v);
        assert_eq!(new.scroll.get(), 0);
        let fold = Layout::new(&v, 1920, 1080, 96, true);
        assert_eq!(fold.height, 36);
        assert_eq!(fold.hit(340, 35), Some(Event::Collapsed(false)));
        assert_eq!(fold.hit(22, 36), None);
    }
    #[test]
    fn synergy_triggers_and_mage() {
        let mut v = GameHudView {
            expanded: true,
            show_archmage_tab: true,
            active_tab: HudTabKind::Synergy,
            synergies: vec![HudSynergyRow {
                triggers: ["一", "二"]
                    .map(|s| HudAugmentChip {
                        name: s.into(),
                        ..Default::default()
                    })
                    .to_vec(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let l = make(&v);
        assert_eq!(l.tip(70, l.top + 30).unwrap().1, "一");
        assert_eq!(l.tip(90, l.top + 30).unwrap().1, "二");
        v.active_tab = HudTabKind::Archmage;
        v.archmage = Some(HudArchmageData {
            pairs: vec![HudArchmagePair::default(); 3],
            suggestion: Some("加点".into()),
            ..Default::default()
        });
        let l = make(&v);
        assert_eq!(l.height - l.top, 59 + 66 * 3 + 34 + 8);
        assert!(l.thumb().is_none());
    }
}
