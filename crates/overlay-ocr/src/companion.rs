//! Refresh timed frames every 250 ms. Draft badges persist until replaced or cleared.
//! Change context on session changes and clear on revocation.
//! Coordinates are physical pixels relative to the foreground client origin.
#[cfg(any(windows, test))]
pub mod draft_cards;
#[cfg(any(windows, test))]
mod hud_layout;

#[cfg(any(windows, test))]
fn card_color(i: usize, s: &str, color: u32) -> u32 {
    if i == 0 {
        color
    } else if s.contains("冲突") || s.contains("(-") {
        0x8080ff
    } else if s.contains("配 ") {
        0xff94db
    } else if s.contains("第") && s.contains("轮") {
        0x56caff
    } else if s.contains("整局") {
        0xffce79
    } else if s.contains("(+") {
        0xade35c
    } else {
        0xfff6ed
    }
}

#[test]
fn whole_game_card_color() {
    assert_eq!(card_color(1, "整局 51.2%", 0), 0xffce79);
    assert_eq!(card_color(0, "整局", 123), 123);
}
#[cfg(any(windows, test))]
mod hud_pixels;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub(crate) use win::{LayerId, badge, scan_above};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Client,
    Game,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    Blue,
    #[default]
    Normal,
    Preferred,
    LowSample,
    Reference,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    pub tone: Tone,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tag {
    pub slot: u16,
    pub name: String,
    /// Formatted percentage including %. None means unavailable.
    pub rate: Option<String>,
    pub preferred: bool,
    /// Verified empty space only, never the portrait itself. Invalidate on resize.
    /// Full group, slot and hero for ordered fallback.
    pub fallback: Option<Row>,
    pub anchor: Option<Rect>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tab {
    pub id: usize,
    pub label: &'static str,
    pub selected: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Bench(usize),
    Team(usize),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftCard {
    pub id: i64,
    pub title: String,
    pub text: String,
    pub preferred: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftBadge {
    pub slot: Slot,
    pub text: String,
    pub me: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub game_hud: Option<GameHudView>,
    pub draft: Vec<DraftBadge>,
    pub draft_cards: Vec<DraftCard>,
    pub mode: Mode,
    pub context: u64,
    pub choice_ids: Vec<i64>,
    pub search_results: Option<Vec<i64>>,
    pub title: String,
    pub rows: Vec<Row>,
    pub tabs: Vec<Tab>,
    pub tags: Vec<Tag>,
    pub reserved: Vec<Rect>,
}
impl Frame {
    pub fn has_draft(&self) -> bool {
        !self.draft.is_empty() || !self.draft_cards.is_empty()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    ToggleExpand,
    SelectHudTab(HudTabKind),
    OpenSlot(usize),
    OpenAddSlot,
    RemoveSlot(usize),
    SearchTier(usize),
    SearchPick(i64),
    SearchBack,
    Moved,
    Hide,
    Collapsed(bool),
    Page(usize),
    Tab(usize),
    SetRound(Option<u8>),
    SearchChar(char),
    SearchKey(u8),
    Replace(i64),
}
use std::sync::Arc;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AugmentRarity {
    Silver,
    Gold,
    Prismatic,
    #[default]
    Unknown,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HudTabKind {
    #[default]
    General,
    Synergy,
    Archmage,
}
#[derive(Debug, Clone, Default)]
pub struct IconPixels {
    pub width: u16,
    pub height: u16,
    pub hash: u64,
    pub rgba: Arc<[u8]>,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudAugmentChip {
    pub id: i64,
    pub name: String,
    pub rarity: AugmentRarity,
    pub icon: Option<IconPixels>,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudAugmentSlot {
    pub slot: usize,
    pub id: i64,
    pub name: String,
    pub rarity: AugmentRarity,
    pub icon: Option<IconPixels>,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudSkillOrder {
    pub order: String,
    pub pick_rate: f64,
    pub win_rate: f64,
    pub games: u64,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudItemChip {
    pub id: i64,
    pub name: String,
    pub owned: bool,
    pub win_rate: Option<f64>,
    pub games: u64,
    pub icon: Option<IconPixels>,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudBuildRow {
    pub items: Vec<HudItemChip>,
    pub win_rate: f64,
    pub games: u64,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudSynergyRow {
    pub item: HudItemChip,
    pub triggers: Vec<HudAugmentChip>,
    pub win_rate: f64,
    pub games: u64,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudArchmagePair {
    pub label: String,
    pub ranks_text: String,
    pub status: String,
    pub threshold_text: String,
    pub tone: u8,
    pub gap: Option<u64>,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudArchmageData {
    pub haste: String,
    pub ranks: [String; 4],
    pub pairs: Vec<HudArchmagePair>,
    pub suggestion: Option<String>,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudSearchCandidate {
    pub tier_rank: String,
    pub id: i64,
    pub name: String,
    pub rarity: AugmentRarity,
    pub icon: Option<IconPixels>,
    pub subtitle: String,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudSearchPanel {
    pub slot: usize,
    pub editing_existing: bool,
    pub locked_tier: bool,
    pub active_tier: usize,
    pub query: String,
    pub candidates: Vec<HudSearchCandidate>,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameHudView {
    pub round_label: String,
    pub round_manual: Option<u8>,
    pub round_max: u8,
    pub hero_name: String,
    pub hero_icon: Option<IconPixels>,
    pub status_pill: Option<(String, u8)>,
    pub expanded: bool,
    pub shop_open: bool,
    pub active_tab: HudTabKind,
    pub show_archmage_tab: bool,
    pub synergy_count: usize,
    pub held: Vec<HudAugmentSlot>,
    pub pick_banner: Option<String>,
    pub skill_orders: Vec<HudSkillOrder>,
    pub starters: Vec<HudBuildRow>,
    pub boots: Vec<HudItemChip>,
    pub cores: Vec<HudBuildRow>,
    pub popular: Vec<HudItemChip>,
    pub synergies: Vec<HudSynergyRow>,
    pub archmage: Option<HudArchmageData>,
    pub search: Option<HudSearchPanel>,
}
impl PartialEq for IconPixels {
    fn eq(&self, o: &Self) -> bool {
        (self.width, self.height, self.hash) == (o.width, o.height, o.hash)
    }
}
mod style;
pub use style::GameStyle;
#[derive(Default)]
pub struct Hud {
    #[cfg(windows)]
    inner: win::Worker,
}
use std::sync::atomic::{AtomicBool, Ordering};
static KEYS: AtomicBool = AtomicBool::new(false);
use std::sync::atomic::AtomicUsize;
static HIDDEN: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static FOLD: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
impl Hud {
    #[cfg(windows)]
    pub fn set_draft_window(&self, hwnd: isize) {
        self.inner.set_draft_window(hwnd);
    }
    pub fn shortcuts() -> bool {
        KEYS.load(Ordering::Relaxed)
    }
    pub fn set_shortcuts(enabled: bool) {
        KEYS.store(enabled, Ordering::Relaxed)
    }
    pub fn hidden(mode: Mode) -> bool {
        Self::visibility(mode) & 1 != 0
    }
    pub(crate) fn visibility(mode: Mode) -> usize {
        HIDDEN[mode as usize].load(Ordering::Acquire)
    }
    #[cfg(any(windows, test))]
    pub(crate) fn bars_visible(epoch: usize) -> bool {
        epoch & 1 == 0 && Self::visibility(Mode::Game) == epoch && !Self::folded(Mode::Game)
    }
    pub fn folded(mode: Mode) -> bool {
        FOLD[mode as usize].load(Ordering::Relaxed)
    }
    pub fn toggle_hidden(mode: Mode) {
        HIDDEN[mode as usize].fetch_add(1, Ordering::AcqRel);
    }
    pub fn unfold(mode: Mode) {
        FOLD[mode as usize].store(false, Ordering::Relaxed);
    }
    #[cfg(windows)]
    pub fn wake_on_event(&self, thread: std::thread::Thread) {
        self.inner.wake_on_event(thread);
    }
    pub fn toggle_fold(mode: Mode) {
        FOLD[mode as usize].fetch_xor(true, Ordering::Relaxed);
    }

    /// Publish the latest overlay view for this session.
    pub fn update(&self, frame: Frame) {
        #[cfg(windows)]
        self.inner.post(Some(frame), None);
        #[cfg(not(windows))]
        drop(frame);
    }
    pub fn update_sized(&self, frame: Frame, size: (i32, i32)) {
        #[cfg(windows)]
        self.inner.post(Some(frame), Some(size));
        #[cfg(not(windows))]
        drop((frame, size));
    }
    pub fn heartbeat(&self) {
        #[cfg(windows)]
        self.inner.heartbeat();
    }
    pub fn docked(&self) -> bool {
        #[cfg(windows)]
        return self.inner.docked();
        #[cfg(not(windows))]
        false
    }
    pub fn clear(&self) {
        #[cfg(windows)]
        self.inner.post(None, None);
    }
    pub fn poll(&self) -> Option<Event> {
        #[cfg(windows)]
        return self.inner.poll();
        #[cfg(not(windows))]
        None
    }
}
#[cfg(test)]
pub(crate) fn hud_font(h: i32, dpi: u32) -> i32 {
    ((dpi.clamp(96, 288) * 15 / 96) as i32)
        .min(h / 40)
        .clamp(12, 34)
}

#[cfg(any(windows, test))]
pub(crate) fn choice_metrics(w: i32, h: i32, dpi: u32, cards: usize) -> (i32, i32, i32) {
    // At 1080p the three-card row leaves 420 px for 28 em.
    // Four cards move the first centre half a pitch further left.
    let inset = if cards == 4 { 724 } else { 540 };
    let available = w / 2 - (i64::from(h) * inset / 1080) as i32;
    let target = (dpi.saturating_mul(15) / 96) as i32;
    let font = target
        .max(h / 72)
        .min(available / 28)
        .max(h / 90)
        .min(h / 40)
        .max(12);
    // Keep room for the header and its three two-em controls.
    let min_em = if i64::from(w) * 4 <= i64::from(h) * 5 {
        15
    } else if i64::from(w) * 3 <= i64::from(h) * 4 {
        16
    } else {
        20
    };
    let panel = available.clamp(min_em * font, 28 * font).min(w - 12);
    (font, font + (font * 2 / 5).max(6), panel)
}
#[cfg(any(windows, test))]
pub(crate) mod layout {
    use super::*;
    #[derive(Default)]
    pub struct Chord(pub bool);
    pub fn shortcut_keys(down: impl Fn(i32) -> bool) -> (bool, bool, bool) {
        (
            down(0x11) && down(0x10) && !down(0x12),
            down(0x78),
            down(0x79),
        )
    }
    impl Chord {
        // Require a neutral sample after activation, focus changes and each press.
        pub fn edge(&mut self, keys: Option<(bool, bool, bool)>) -> Option<bool> {
            let armed = std::mem::take(&mut self.0);
            let (mods, show, fold) = keys?;
            self.0 = !show && !fold;
            (armed && mods && show != fold).then_some(show)
        }
    }
    pub fn live(age: std::time::Duration, revoked: bool) -> bool {
        !revoked && age < crate::CHOICE_TTL
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Space {
        pub outer: Rect,
        pub work: Rect,
        pub monitor: Rect,
        pub dpi: u32,
    }
    impl Rect {
        pub fn contains(self, b: Rect) -> bool {
            self.w > 0
                && self.h > 0
                && b.w > 0
                && b.h > 0
                && self.x <= b.x
                && self.y <= b.y
                && self
                    .x
                    .checked_add(self.w)
                    .zip(b.x.checked_add(b.w))
                    .is_some_and(|(a, b)| a >= b)
                && self
                    .y
                    .checked_add(self.h)
                    .zip(b.y.checked_add(b.h))
                    .is_some_and(|(a, b)| a >= b)
        }
    }
    pub fn dock_changed<T: PartialEq>(cached: &mut Option<T>, next: Option<T>) -> bool {
        if *cached == next {
            return false;
        }
        *cached = next;
        true
    }
    #[test]
    fn dock_workload() {
        let mut cache = None;
        let key = (96, false, 1);
        let layouts = (0..2400)
            .filter(|_| dock_changed(&mut cache, Some(key)))
            .count();
        assert_eq!(layouts, 1);
        assert!(dock_changed(&mut cache, None)); // focus lost
        assert!(!dock_changed(&mut cache, None));
        assert!(dock_changed(&mut cache, Some(key)));
        assert!(dock_changed(&mut cache, Some((144, false, 1))));
        assert!(dock_changed(&mut cache, Some((144, true, 1))));
        assert!(dock_changed(&mut cache, Some((144, true, 2))));
    }
    impl Space {
        pub fn dock(self, fold: bool) -> Option<(Rect, i32)> {
            let a = self.outer;
            if !self.monitor.contains(a) || !self.monitor.contains(self.work) {
                return None;
            }
            let scale = |n: u64| i32::try_from((n * self.dpi as u64).div_ceil(96)).ok();
            let font = scale(15)?;
            if font == 0 {
                return None;
            }
            let gap = scale(6)?;
            let w = scale(256)?;
            let h = scale(if fold { 24 } else { 48 })?;
            let x = a.x.clamp(
                self.work.x,
                (self.work.x + self.work.w).checked_sub(w)?.max(self.work.x),
            );
            let y = a.y.clamp(
                self.work.y,
                (self.work.y + self.work.h).checked_sub(h)?.max(self.work.y),
            );
            [
                (i64::from(a.x) + a.w as i64 + gap as i64, y as i64),
                (a.x as i64 - w as i64 - gap as i64, y as i64),
                (x as i64, a.y as i64 + a.h as i64 + gap as i64),
                (x as i64, a.y as i64 - h as i64 - gap as i64),
            ]
            .into_iter()
            .find_map(|(x, y)| {
                let r = Rect {
                    x: x.try_into().ok()?,
                    y: y.try_into().ok()?,
                    w,
                    h,
                };
                (self.work.contains(r) && !a.intersects(r)).then_some((r, font))
            })
        }
    }
    #[cfg(test)]
    #[test]
    fn dock_edges() {
        let m = Rect {
            x: -1920,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let mut s = Space {
            outer: m,
            monitor: m,
            work: Rect { h: 1040, ..m },
            dpi: 96,
        };
        assert!(s.dock(false).is_none());
        s.outer.w = 1500;
        assert_eq!(s.dock(false).unwrap().0.x, -414);
        s.dpi = 144;
        assert_eq!(s.dock(false).unwrap().0.w, 384);
        s.outer.x = -1500;
        assert_eq!(s.dock(false).unwrap().0.x, -1893);
        s.outer = Rect { h: 950, ..m };
        assert_eq!(s.dock(false).unwrap().0.y, 959);
        s.outer.y = 90;
        assert_eq!(s.dock(false).unwrap().0.y, 9);
        s.outer.x += 1;
        assert!(s.dock(false).is_none());
        s.outer = Rect { h: 970, ..m };
        assert!(s.dock(false).is_none());
        assert!(s.dock(true).is_some());
    }
    #[cfg(test)]
    fn width(s: &str, font: i32) -> i32 {
        s.chars()
            .take(256)
            .map(|c| {
                if c.is_ascii_digit() {
                    (font * 2 + 2) / 3
                } else if c == ' ' {
                    font / 2
                } else {
                    font
                }
            })
            .sum::<i32>()
            + 6
    }
    impl Rect {
        pub fn intersects(self, b: Self) -> bool {
            self.x < b.x.saturating_add(b.w)
                && b.x < self.x.saturating_add(self.w)
                && self.y < b.y.saturating_add(b.h)
                && b.y < self.y.saturating_add(self.h)
        }
    }
    #[cfg(test)]
    #[derive(Default)]
    pub struct Position {
        pub xy: Option<(f32, f32)>,
        pub folded: bool,
        pub page: usize,
    }
    #[derive(PartialEq, Debug)]
    pub struct Tile {
        pub font: Option<i32>,
        pub accent: bool,
        pub rect: Rect,
        pub lines: Vec<Row>,
    }
    pub struct Plan {
        pub tiles: Vec<Tile>,
        pub pages: usize,
        pub tabs: Vec<Tab>,
        pub font: i32,
        pub limits: (i32, i32),
    }
    impl Plan {
        // The lower half of the header contains the active page tabs.
        pub fn tab_rect(&self, index: usize) -> Rect {
            let header = self.tiles[0].rect;
            let edge = |n: usize| (n * header.w as usize / self.tabs.len()) as i32;
            Rect {
                x: edge(index),
                y: header.h / 2,
                w: edge(index + 1) - edge(index),
                h: header.h / 2,
            }
        }
        #[cfg(test)]
        pub fn hit_at(&self, x: i32, y: i32) -> Option<Event> {
            let header = self.tiles[0].rect;
            if y < 0 || y >= header.h {
                return None;
            }
            if !self.tabs.is_empty() && y >= header.h / 2 {
                let i = (0..self.tabs.len()).find(|&i| {
                    let r = self.tab_rect(i);
                    (r.x..r.x + r.w).contains(&x)
                })?;
                return Some(Event::Tab(self.tabs[i].id));
            }
            self.hit(x)
        }
        #[cfg(test)]
        pub fn hit(&self, x: i32) -> Option<Event> {
            let d = self.tiles[0].rect.w - x;
            if d <= 0 || x < 0 {
                return None;
            }
            let unit = self.font * 2;
            self.controls()
                .nth(((d - 1) / unit) as usize)
                .map(|(_, event)| event)
                .or(Some(Event::Moved))
        }

        // Right to left, each button occupies two font widths.
        pub fn controls(&self) -> impl Iterator<Item = (&'static str, Event)> {
            let folded = self.tiles[0].rect.w == self.font * 6;
            let paging = !folded && self.pages > 1;
            [
                Some(("×", Event::Hide)),
                Some((if folded { "+" } else { "−" }, Event::Collapsed(!folded))),
                paging.then_some(("›", Event::Page(1))),
                paging.then_some(("‹", Event::Page(self.pages - 1))),
            ]
            .into_iter()
            .flatten()
        }
    }
    #[test]
    fn game_shop_hit_targets() {
        let frame = Frame {
            mode: Mode::Game,
            tabs: ["出门装", "热门装备", "鞋子", "核心组合"]
                .into_iter()
                .enumerate()
                .map(|(id, label)| Tab {
                    id,
                    label,
                    selected: id == 1,
                })
                .collect(),
            rows: vec![Row::default(); 9],
            ..Default::default()
        };
        for (w, h, dpi) in [
            (640, 480, 96),
            (1280, 720, 120),
            (1920, 1080, 144),
            (3840, 2160, 192),
        ] {
            let normal = plan(&frame, &Position::default(), w, h, dpi).unwrap();
            assert_eq!(normal.tiles.len(), 2);
            let header = normal.tiles[0].rect;
            let mut x = 0;
            for (i, t) in normal.tabs.iter().enumerate() {
                let r = normal.tab_rect(i);
                assert_eq!(r.x, x);
                assert!(r.w >= normal.font * t.label.chars().count() as i32);
                assert_eq!(normal.hit_at(r.x, r.y), Some(Event::Tab(i)));
                assert_eq!(
                    normal.hit_at(r.x + r.w - 1, r.y + r.h - 1),
                    Some(Event::Tab(i))
                );
                x += r.w;
            }
            assert_eq!(x, header.w);
            assert_eq!(normal.hit_at(0, 0), Some(Event::Moved));
            assert_eq!(normal.hit_at(header.w - 1, 0), Some(Event::Hide));
            assert_eq!(
                normal.hit_at(header.w - 5 * normal.font, 0),
                Some(Event::Page(1))
            );
            assert_eq!(normal.hit_at(1, header.h), None);
            let small = plan(
                &frame,
                &Position {
                    folded: true,
                    ..Default::default()
                },
                w,
                h,
                dpi,
            )
            .unwrap();
            assert!(small.tabs.is_empty());
            assert_eq!(small.hit_at(1, 1), Some(Event::Moved));
            assert_eq!(
                small.hit_at(small.tiles[0].rect.w - 1, 1),
                Some(Event::Hide)
            );
        }
    }
    #[test]
    fn shop_keeps_joint_samples_with_names() {
        let f = Frame {
            mode: Mode::Game,
            tabs: vec![Tab {
                id: 1,
                label: "热门装备",
                selected: true,
            }],
            rows: [
                "ARAMKit·全分段 命运之武器×风暴狂涌",
                "  52.35%·21657场",
                "本地 利刃×风暴狂涌 100.0%·1场·样本少",
                "本地 命运之武器×风暴狂涌",
                "  100.0%·1场·样本少",
                "已购未知 · 同步中",
                "已选 利刃、命运之武器",
                " 槽1新增 利刃 · 槽2新增 命运之武器",
                "16.24 · 全分段 · ARAMKit",
            ]
            .map(|text| row(text.into(), Tone::Reference))
            .into(),
            ..Default::default()
        };
        for (w, h, expected_page) in [(1600, 900, 1), (1920, 1080, 0)] {
            let mut pos = Position::default();
            let mut actual = Vec::new();
            loop {
                let p = plan(&f, &pos, w, h, 96).unwrap();
                let lines = &p.tiles[1].lines;
                assert!(!lines[0].text.starts_with("  "));
                if pos.page == expected_page {
                    assert!(lines.windows(2).any(|pair| pair == &f.rows[3..5]));
                }
                actual.extend_from_slice(lines);
                pos.page += 1;
                if pos.page == p.pages {
                    break;
                }
            }
            assert_eq!(actual, f.rows);
        }
    }
    #[test]
    fn all_shop_rows_are_reachable() {
        let f = Frame {
            mode: Mode::Game,
            tabs: vec![Tab {
                id: 1,
                label: "热门装备",
                selected: true,
            }],
            rows: (0..108)
                .map(|i| row(format!("装备 {i}"), Tone::Normal))
                .collect(),
            ..Default::default()
        };
        for (w, h, dpi) in [(720, 480, 96), (1280, 720, 144), (1920, 1080, 96)] {
            let mut pos = Position::default();
            let mut actual = vec![];
            loop {
                let p = plan(&f, &pos, w, h, dpi).unwrap();
                actual.extend_from_slice(&p.tiles[1].lines);
                pos.page += 1;
                if pos.page == p.pages {
                    break;
                }
            }
            assert_eq!(actual, f.rows);
        }
    }
    fn row(text: String, tone: Tone) -> Row {
        Row { text, tone }
    }
    // Physical client coordinates. The ten bench portraits are centred as a group.
    // Leave the history line below each player's name unobstructed.
    pub fn draft_plan(badges: &[DraftBadge], w: i32, h: i32) -> Option<Plan> {
        if w <= 0 || h <= 0 {
            return None;
        }
        let x = |v: i32| (v * w + 1000) / 2000;
        let y = |v: i32| (v * h + 560) / 1121;
        let mut tiles = vec![];
        for b in badges {
            let rect = match b.slot {
                Slot::Bench(i) if i < 10 => Rect {
                    // Ten equal bench cells span 46.1% of the browser.
                    // Inset the inner edges of slots 5 and 6 around the countdown.
                    x: (w * (2952 + 461 * i as i32) + 5000) / 10000 - x(86) / 2
                        + if i == 5 { x(18) } else { 0 },
                    y: y(92),
                    w: x(86)
                        - match i {
                            4 => x(24),
                            5 => x(18),
                            _ => 0,
                        },
                    h: y(24),
                },
                Slot::Team(i) if i < 5 => Rect {
                    x: x(350),
                    y: y(181 + (251 * i as i32 + 1) / 2),
                    w: x(125).max(68),
                    h: y(56),
                },
                _ => continue,
            };
            let lines = b
                .text
                .lines()
                .enumerate()
                .map(|(i, t)| {
                    row(
                        t.into(),
                        if i > 0 {
                            if b.me {
                                Tone::LowSample
                            } else {
                                Tone::Reference
                            }
                        } else {
                            match t.chars().next() {
                                Some('S' | 'A') => Tone::Preferred,
                                Some('B') => Tone::Blue,
                                Some('D') => Tone::LowSample,
                                _ => Tone::Normal,
                            }
                        },
                    )
                })
                .collect();
            tiles.push(Tile {
                font: None,
                accent: false,
                rect,
                lines,
            });
        }
        Some(Plan {
            tiles,
            font: x(18).min(y(19)).max(10),
            pages: 1,
            tabs: vec![],
            limits: (0, 0),
        })
    }
    pub fn trim_draft(plan: &mut Plan, mut on_screen: impl FnMut(Rect) -> bool, above: &[Rect]) {
        let mut blocked_tiles = 0;
        plan.tiles.retain(|tile| {
            if !on_screen(tile.rect) {
                return false;
            }
            let blocked = above.iter().any(|r| tile.rect.intersects(*r));
            blocked_tiles += usize::from(blocked);
            !blocked
        });
        crate::diagnose(crate::DiagEvent::Draft { blocked_tiles });
    }
    #[test]
    fn draft_scale_replay() {
        let mut badges = vec![];
        for i in [0, 2, 3, 4, 5, 9] {
            badges.push(DraftBadge {
                slot: Slot::Bench(i),
                text: "C 47.1%".into(),
                me: false,
            });
        }
        for i in 0..5 {
            badges.push(DraftBadge {
                slot: Slot::Team(i),
                text: "B 50.4%\n英雄榜 #74".into(),
                me: i == 2,
            });
        }
        for (w, h) in [
            (1024, 576),
            (1280, 720),
            (1600, 900),
            (1920, 1080),
            (2000, 1121),
            (2560, 1440),
        ] {
            let plan = draft_plan(&badges, w, h).unwrap();
            assert_eq!(plan.tiles.len(), 11);
            for (i, t) in plan.tiles.iter().enumerate() {
                assert!(t.rect.x + t.rect.w <= w && t.rect.y + t.rect.h <= h);
                assert!(!plan.tiles[..i].iter().any(|a| a.rect.intersects(t.rect)));
                if matches!(badges[i].slot, Slot::Bench(_)) {
                    let bottom = (89 * h + 560) / 1121;
                    assert!((1..=4).contains(&(t.rect.y - bottom)));
                    assert!(t.rect.y + t.rect.h < h * 14 / 100);
                    assert!(t.rect.x + t.rect.w <= w / 2 - w / 100 || t.rect.x >= w / 2 + w / 100);
                    assert_eq!(t.rect.y, plan.tiles[0].rect.y);
                }
                if w == 1920 {
                    println!("slot {:?} {:?}", badges[i].slot, t.rect)
                }
            }
            assert!(plan.tiles[1].rect.x - plan.tiles[0].rect.x > plan.tiles[0].rect.w * 2);
            let mut clipped = plan;
            let covered = clipped.tiles[1].rect;
            let edge = clipped.tiles[0].rect.x;
            trim_draft(&mut clipped, |r| r.x >= edge, &[covered]);
            assert_eq!(clipped.tiles.len(), 5);
            assert!(clipped.tiles.iter().all(|t| !t.rect.intersects(covered)));
        }
        assert!(draft_plan(&badges, 0, 0).is_none());
    }
    #[cfg(test)]
    pub fn plan(f: &Frame, p: &Position, w: i32, h: i32, dpi: u32) -> Option<Plan> {
        if w < 640 || h < 480 || h.checked_mul(14).is_none() || f.reserved.len() > 64 {
            return None;
        }
        let (font, line, panel) = if f.mode == Mode::Game && matches!(f.choice_ids.len(), 3 | 4) {
            choice_metrics(w, h, dpi, f.choice_ids.len())
        } else {
            let font = hud_font(h, dpi);
            (font, font + 6, (28 * font).min(w - 12))
        };
        let n = if f.mode == Mode::Client {
            (h / 4 / line - 2).clamp(1, 6) as usize
        } else {
            // Leave all four pick labels together even at high DPI.
            ((h * 14 / 100 / line - 2).clamp(1, 6) as usize).max(f.choice_ids.len().min(4))
        };
        let mut labels = Vec::new();
        let mut summary = Vec::new();
        for tag in f.tags.iter().take(32) {
            let name = format!(
                "{}{} {}",
                if tag.preferred { "★" } else { "" },
                tag.slot,
                tag.name
            );
            let rate = tag
                .rate
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("暂无");
            let tone = if tag.preferred {
                Tone::Preferred
            } else {
                tag.fallback.as_ref().map_or(Tone::Normal, |v| v.tone)
            };

            if let Some(r) = tag.anchor.filter(|r| {
                f.mode == Mode::Client
                    && r.x >= 0
                    && r.y >= 0
                    && r.w >= width(&name, font).max(width(rate, font))
                    && r.h >= 2 * line
                    && r.x <= w - r.w
                    && r.y <= h - r.h
                    && !f.reserved.iter().any(|a| a.intersects(*r))
                    && !labels.iter().any(|a: &Tile| a.rect.intersects(*r))
            }) {
                labels.push(Tile {
                    font: None,
                    accent: false,
                    rect: Rect { h: line * 2, ..r },
                    lines: vec![row(name, tone), row(rate.into(), tone)],
                });
            } else {
                summary.push(
                    tag.fallback
                        .clone()
                        .unwrap_or_else(|| row(format!("{name}  {rate}"), tone)),
                );
            }
        }
        let shop = f.mode == Mode::Game && !f.tabs.is_empty();
        let mut rows = if shop {
            f.rows.clone()
        } else {
            f.rows.iter().take(64).cloned().collect()
        };
        if !summary.is_empty() {
            rows.push(row(
                if labels.is_empty() {
                    "无法定位 · 按原顺序显示"
                } else {
                    "未定位的格子 · 按原顺序显示"
                }
                .into(),
                Tone::Reference,
            ));
            rows.extend(summary);
        }
        if f.tags.len() > 32 || (!shop && f.rows.len() > 64) {
            rows.push(row("内容过多，已截断".into(), Tone::Reference))
        }
        // choice_session::frame splits numbered reasons into 25-character rows.
        let slot = |r: &Row| match r.text.split_once(' ')? {
            (id @ ("1" | "2" | "3" | "4"), _) if r.tone == Tone::Reference => id.chars().next(),
            _ => None,
        };
        let mut starts = vec![0];
        let mut i = 0;
        while i < rows.len() {
            let mut end = i + 1;
            let reason = (f.mode == Mode::Game).then(|| slot(&rows[i])).flatten();
            if reason.is_some() {
                while end < rows.len()
                    && rows[end - 1].text.chars().count() == 25
                    && rows[end].tone == Tone::Reference
                    && slot(&rows[end]).is_none()
                {
                    end += 1;
                }
            }
            // The shop indents the sample line under its combination. Page
            // the two rows together, independent of language or source.
            if shop && rows[i].tone == Tone::Reference {
                while end < rows.len()
                    && rows[end].tone == Tone::Reference
                    && rows[end].text.starts_with("  ")
                {
                    end += 1;
                }
            }
            let used = i - starts.last().unwrap();
            if used == n || (end - i <= n && used + end - i > n) {
                starts.push(i);
            }
            while end - starts.last().unwrap() > n {
                let next = starts.last().unwrap() + n;
                starts.push(next);
                if let Some(id) = &reason {
                    rows[next].text.insert_str(0, &format!("{id}续"));
                }
            }
            i = end;
        }
        let pages = starts.len();
        starts.push(rows.len());
        let page = p.page % pages;
        let width = if p.folded { 6 * font } else { panel };
        let height = if p.folded {
            2 * line
        } else {
            2 * line + line * n.min(rows.len()) as i32
        };
        let limits = (w - width, h - height);
        let (a, b) = p.xy.unwrap_or(if f.mode == Mode::Game {
            GameStyle::default().xy()
        } else {
            (0.02, 0.05)
        });
        let mut y = (limits.1 as f32 * b.clamp(0., 1.)).round() as i32;
        // At the default anchor, keep the legacy pick list above the cards
        // when the right gutter is too narrow. Preserve arbitrary drag positions.
        let cards = f.choice_ids.len() as i32;
        let x = (limits.0 as f32 * a.clamp(0., 1.)).round() as i32;
        if f.mode == Mode::Game
            && matches!(cards, 3 | 4)
            && (a, b) == GameStyle::default().xy()
            && x <= w / 2 + (cards * 184 + 6) * h / 1080
        {
            let top = if cards == 3 { 192 } else { 180 };
            y = y.min(((top * h + 540) / 1080 - height - 1).max(0));
        }
        let rect = Rect {
            x,
            y,
            w: width,
            h: height,
        };
        // A positioned game HUD is a layered window outside the capture.
        // Never snap it across the screen as the cursor crosses an OCR crop.
        // The Win32 visibility check still guards the crops against other apps.
        let placed = f.mode == Mode::Game && p.xy.is_some();
        let free = |r: Rect| {
            (placed || !f.reserved.iter().any(|v| v.intersects(r)))
                && !labels.iter().any(|v| v.rect.intersects(r))
        };
        let alt = if free(rect) {
            Some(rect)
        } else {
            [0, limits.1 / 2, limits.1]
                .into_iter()
                .flat_map(|y| [0, limits.0 / 2, limits.0].map(|x| Rect { x, y, ..rect }))
                .filter(|r| free(*r))
                .min_by_key(|r| (rect.x - r.x).abs() + (rect.y - r.y).abs())
        };
        let rect = match alt {
            Some(rect) => rect,
            None if !labels.is_empty() => {
                let mut fallback = f.clone();
                let safe = [0, limits.1 / 2, limits.1]
                    .into_iter()
                    .flat_map(|y| [0, limits.0 / 2, limits.0].map(|x| Rect { x, y, ..rect }))
                    .filter(|r| !f.reserved.iter().any(|v| v.intersects(*r)))
                    .min_by_key(|r| labels.iter().filter(|v| v.rect.intersects(*r)).count())?;
                for tag in &mut fallback.tags {
                    if tag.anchor.is_some_and(|a| a.intersects(safe)) {
                        tag.anchor = None;
                    }
                }
                return plan(&fallback, p, w, h, dpi);
            }
            None => return None,
        };
        let mut tiles = vec![Tile {
            font: None,
            accent: false,
            rect: Rect {
                h: line * 2,
                ..rect
            },
            lines: vec![row(
                if p.folded {
                    String::new()
                } else if pages == 1 {
                    f.title.clone()
                } else {
                    format!("{}/{}  {}", page + 1, pages, f.title)
                },
                Tone::Normal,
            )],
        }];

        if !p.folded && height > line * 2 {
            tiles.push(Tile {
                font: None,
                accent: false,
                rect: Rect {
                    y: rect.y + 2 * line,
                    h: height - 2 * line,
                    ..rect
                },
                lines: rows.drain(starts[page]..starts[page + 1]).collect(),
            });
            labels.retain(|l| !l.rect.intersects(rect));
        }
        tiles.extend(labels);
        Some(Plan {
            tiles,
            tabs: if !p.folded && f.mode == Mode::Game {
                f.tabs.clone()
            } else {
                vec![]
            },
            pages,
            font,
            limits,
        })
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn shortcut_modes() {
        let sample = |keys: &[i32]| Some(shortcut_keys(|k| keys.contains(&k)));
        let mut chord = Chord::default();
        for keys in [
            &[][..],
            &[0x11, 0x78],
            &[],
            &[0x10, 0x79],
            &[],
            &[0x10, 0x11, 0x12, 0x78],
            &[],
        ] {
            assert_eq!(chord.edge(sample(keys)), None);
        }
        for key in [0x78, 0x79] {
            let keys = sample(&[0x10, 0x11, key]);
            assert_eq!(chord.edge(keys), Some(key == 0x78));
            assert_eq!(chord.edge(keys), None);
            chord.edge(sample(&[]));
        }
        assert!(!Hud::shortcuts());
        let e = Hud::visibility(Mode::Game);
        let client = Hud::visibility(Mode::Client);
        assert!(Hud::bars_visible(e));
        Hud::toggle_fold(Mode::Game);
        assert!(!Hud::bars_visible(e));
        Hud::toggle_fold(Mode::Game);
        assert!(Hud::bars_visible(e));
        Hud::toggle_hidden(Mode::Game);
        assert!(!Hud::bars_visible(e));
        assert!(Hud::hidden(Mode::Game));
        Hud::toggle_hidden(Mode::Game);
        assert_ne!(Hud::visibility(Mode::Game), e);
        assert!(!Hud::bars_visible(e));
        assert_eq!(Hud::visibility(Mode::Client), client);
    }
    #[test]
    fn key_edges() {
        let mut c = super::layout::Chord::default();
        let show = Some((true, true, false));
        let up = Some((false, false, false));
        for input in [show, up, Some((true, true, true)), show, up, None, show, up] {
            assert_eq!(c.edge(input), None);
        }
        assert_eq!(c.edge(show), Some(true));
        assert_eq!(c.edge(show), None);
        c.edge(up);
        assert_eq!(c.edge(Some((true, false, true))), Some(false));
    }

    use super::{layout::*, *};
    #[test]
    fn game_reason_pages() {
        let head = "1 珠光护手：提高对应伤害的暴击机会 · 获得暴击";
        let mut f = Frame {
            mode: Mode::Game,
            ..Default::default()
        };
        for text in [
            "1 甲",
            "2 乙",
            "3 丙",
            head,
            "几率",
            "2 技能急速",
            "已选 甲",
            "记录",
            "版本",
        ] {
            f.rows.push(Row {
                text: text.into(),
                tone: if f.rows.len() < 3 || text == "已选 甲" {
                    Tone::Normal
                } else {
                    Tone::Reference
                },
            });
        }
        for (w, h, dpi, pages) in [
            (1080, 640, 96, 5),
            (1280, 720, 96, 5),
            (1920, 1080, 144, 3),
            (2560, 1440, 192, 3),
        ] {
            let mut seen = Vec::new();
            let mut pos = Position::default();
            for _ in 0..pages {
                let a = plan(&f, &pos, w, h, dpi).unwrap();
                assert_eq!(a.pages, pages);
                let lines = &a.tiles[1].lines;
                assert!(!lines.is_empty());
                if lines.contains(&f.rows[3]) {
                    assert!(lines.contains(&f.rows[4]));
                }
                seen.extend_from_slice(lines);
                let right = a.tiles[0].rect.w;
                assert_eq!(a.hit(right - 7 * a.font), Some(Event::Page(pages - 1)));
                let Some(Event::Page(step)) = a.hit(right - 5 * a.font) else {
                    panic!()
                };
                pos.page = (pos.page + step) % pages;
            }
            assert_eq!(pos.page, 0);
            assert_eq!(seen, f.rows);
        }
        f.rows[4].text = "甲".repeat(25);
        f.rows.insert(
            5,
            Row {
                text: "几率".into(),
                tone: Tone::Reference,
            },
        );
        for (w, h, dpi, page) in [(640, 480, 192, 5), (1280, 720, 96, 2)] {
            let pos = Position {
                page,
                ..Default::default()
            };
            let a = plan(&f, &pos, w, h, dpi).unwrap();
            assert!(a.tiles[1].lines[0].text.starts_with("1续"));
        }
    }

    #[test]
    fn bounds_and_controls() {
        for (w, h, dpi) in [
            (640, 480, 192),
            (1280, 720, 96),
            (1366, 768, 96),
            (1920, 1080, 96),
            (1920, 1080, 144),
            (3840, 2160, 288),
            (5120, 1440, 192),
        ] {
            let f = Frame {
                mode: Mode::Game,
                rows: vec![Row::default(); 32],
                choice_ids: vec![1, 2, 3, 4],
                ..Default::default()
            };
            let mut p = Position {
                xy: Some((5., 4.)),
                ..Default::default()
            };
            let a = plan(&f, &p, w, h, dpi).unwrap();
            assert!(a.pages > 1);
            assert_eq!(a.tiles[0].rect.x, a.limits.0);
            assert_eq!(a.tiles[0].rect.y, a.limits.1);
            assert_eq!(a.tiles[1].rect.y + a.tiles[1].rect.h, h);
            assert!(a.tiles[1].lines.len() >= 4);
            for tile in &a.tiles {
                let r = tile.rect;
                assert!(r.x >= 0 && r.y >= 0 && r.x + r.w <= w && r.y + r.h <= h)
            }
            let right = a.tiles[0].rect.w;
            assert_eq!(a.hit(right), None);
            assert_eq!(a.hit(1), Some(Event::Moved));
            assert_eq!(a.hit(right - 3 * a.font), Some(Event::Collapsed(true)));
            assert_eq!(a.hit(right - 1), Some(Event::Hide));
            assert_eq!(a.hit(right - 5 * a.font), Some(Event::Page(1)));
            assert_eq!(a.hit(right - 7 * a.font), Some(Event::Page(a.pages - 1)));
            p.folded = true;
            let b = plan(&f, &p, w, h, dpi).unwrap();
            assert_eq!(b.tiles.len(), 1);
            assert_eq!(b.hit(1), Some(Event::Moved));
            assert_eq!(b.hit(3 * b.font), Some(Event::Collapsed(false)));
            assert_eq!(b.hit(b.tiles[0].rect.w - 1), Some(Event::Hide));
        }
    }
    #[test]
    fn ordered_or_summary() {
        for n in [1, 2, 3, 10, 12] {
            let mut f = Frame::default();
            for i in 0..n {
                f.tags.push(Tag {
                    fallback: None,
                    slot: i + 1,
                    name: "亚索".into(),
                    rate: None,
                    preferred: i == 1,
                    anchor: Some(Rect {
                        x: 100 + 110 * i as i32,
                        y: 220,
                        w: 108,
                        h: 44,
                    }),
                });
            }
            let get = |f: &Frame| plan(f, &Position::default(), 1600, 900, 96).unwrap();
            let a = get(&f);
            assert_eq!(a.tiles.len(), 1 + n as usize);
            assert_eq!(a.tiles[1].lines[1].text, "暂无");
            if n > 1 {
                assert_eq!(a.tiles[2].lines[0].tone, Tone::Preferred);
                f.tags[1].anchor = f.tags[0].anchor;
                assert_eq!(get(&f).tiles[1].lines[1].text, "★2 亚索  暂无");
                assert_eq!(get(&f).tiles.len(), n as usize + 1);
            }
            f.tags[0].anchor = None;
            assert_eq!(get(&f).tiles[1].lines[1].text, "1 亚索  暂无");
        }
    }
    #[test]
    fn lifecycle() {
        let hud = Hud::default();
        hud.update(Frame::default());
        hud.clear();
        assert_eq!(hud.poll(), None);
    }
    #[test]
    fn game_drag_across_capture_regions() {
        let f = Frame {
            mode: Mode::Game,
            choice_ids: vec![1, 2, 3, 4],
            rows: (1..=4)
                .map(|i| Row {
                    text: format!("{i} 候选"),
                    tone: Tone::Normal,
                })
                .collect(),
            reserved: vec![Rect {
                x: 312,
                y: 260,
                w: 640,
                h: 95,
            }],
            ..Default::default()
        };
        for (w, h, dpi) in [(1280, 720, 144), (2000, 1125, 120), (3440, 1440, 192)] {
            for i in 0..=100 {
                let xy = (i as f32 / 100., i as f32 / 100.);
                let p = Position {
                    xy: Some(xy),
                    ..Default::default()
                };
                let plan = plan(&f, &p, w, h, dpi).unwrap();
                let r = plan.tiles[0].rect;
                assert_eq!(
                    (r.x, r.y),
                    (
                        (xy.0 * plan.limits.0 as f32).round() as i32,
                        (xy.1 * plan.limits.1 as f32).round() as i32
                    )
                );
                assert_eq!(plan.tiles[1].lines.len(), 4);
                assert!(
                    plan.tiles
                        .iter()
                        .all(|v| v.rect.y + v.rect.h <= h && v.rect.x + v.rect.w <= w)
                );
            }
        }
    }
    #[test]
    fn fail_closed() {
        let mut f = Frame::default();
        let p = Position::default();
        assert!(plan(&f, &p, 639, 900, 96).is_none());
        f.reserved.push(Rect {
            x: 0,
            y: 0,
            w: 1600,
            h: 900,
        });
        assert!(plan(&f, &p, 1600, 900, 96).is_none());
        use std::time::Duration as D;
        assert!(!live(D::ZERO, true));
        assert!(!live(D::from_millis(2000), false));
        assert!(live(D::from_millis(1999), false));
    }
}

// Keep a live client binding for the entire draft, including focus changes.
// The caller supplies only a still-valid (HWND, PID) pair.
#[cfg(any(windows, test))]
fn draft_anchor(
    bound: Option<isize>,
    front: isize,
    owner: isize,
    assistant: isize,
    own_process: bool,
) -> Option<isize> {
    if front == 0 {
        return None;
    }
    if front == assistant {
        return bound.filter(|_| own_process);
    }
    (!own_process && owner != 0 && bound.is_none_or(|client| client == owner)).then_some(owner)
}

#[test]
fn draft_focus_binding() {
    let bound = Some(10);
    assert_eq!(draft_anchor(None, 10, 10, 20, false), bound);
    assert_eq!(draft_anchor(bound, 11, 10, 20, false), bound);
    assert_eq!(draft_anchor(bound, 20, 20, 20, true), bound);
    assert_eq!(draft_anchor(bound, 20, 20, 20, false), None);
    assert_eq!(draft_anchor(bound, 21, 21, 20, true), None);
    assert_eq!(draft_anchor(bound, 30, 30, 20, false), None);
    assert_eq!(draft_anchor(bound, 20, 20, 0, true), None);
    assert_eq!(draft_anchor(None, 20, 20, 20, true), None);
    assert_eq!(draft_anchor(None, 30, 30, 20, false), Some(30));
}

#[cfg(windows)]
pub use win::{DraftKeys, draft_exposed, place_draft, summon_draft};

#[cfg(any(windows, test))]
fn side(work: Rect, client: Rect, width: i32, height: i32) -> Option<(i32, i32)> {
    if height > work.h || width > work.w {
        return None;
    }
    let y = client.y.clamp(work.y, work.y + work.h - height);
    [client.x + client.w + 6, client.x - width - 6]
        .into_iter()
        .find(|x| *x >= work.x && x + width <= work.x + work.w)
        .map(|x| (x, y))
}
#[cfg(any(windows, test))]
fn draft_origin(work: Rect, client: Rect, w: i32, h: i32) -> (i32, i32) {
    side(work, client, w, h).unwrap_or_else(|| {
        // No external strip fits. Use the edge that covers less of the client.
        let right = work.x + (work.w - w).max(0);
        let x = if client.x - work.x > work.x + work.w - client.x - client.w {
            work.x
        } else {
            right
        };
        (x, client.y.clamp(work.y, work.y + (work.h - h).max(0)))
    })
}

#[test]
fn draft_edges() {
    let w = Rect {
        x: -1920,
        y: -200,
        w: 1920,
        h: 1040,
    };
    assert_eq!(side(w, w, 360, 640), None);
    assert_eq!(draft_origin(w, w, 360, 640), (-360, -200));
    assert_eq!(draft_origin(w, w, 540, 1200), (-540, -200));
    let full = Rect {
        x: 0,
        y: 0,
        w: 2000,
        h: 1121,
    };
    for scale in [100, 125, 150, 200] {
        let (x, y) = draft_origin(full, full, 374 * scale / 100, 632 * scale / 100);
        println!("2000x1121 dpi={scale}% draft=({x},{y})");
        assert_eq!((x, y), (2000 - 374 * scale / 100, 0));
    }
    assert_eq!(
        side(
            w,
            Rect {
                x: -1500,
                y: 400,
                w: 1500,
                h: 500
            },
            390,
            720
        ),
        Some((-1896, 120))
    );
    assert_eq!(
        side(
            w,
            Rect {
                x: -1920,
                w: 1200,
                ..w
            },
            540,
            960
        ),
        Some((-714, -200))
    );
}
