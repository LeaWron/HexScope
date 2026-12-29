const CARDS_TAB: usize = 100;
const BUILD_TAB: usize = 101;
use super::*;
use overlay_ocr::scoreboard::AlliedColumn;
use overlay_ocr::{
    companion::{Frame, Hud, Mode, Rect, Row, Tone},
    observe::{Layout, Observer, Rect as Crop, Snapshot},
};
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "choice_inventory.rs"]
mod inventory;
#[path = "choice_pick.rs"]
pub(super) mod pick;
#[path = "choice_rates.rs"]
pub(super) mod rates;
#[path = "choice_round.rs"]
mod rounds;
type Window = (usize, i32, i32);
#[cfg(windows)]
pub(super) fn foreground(screen: &Screen) -> Option<Window> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetClientRect(hwnd: isize, rect: *mut i32) -> i32;
        fn SetThreadDpiAwarenessContext(value: isize) -> isize;
    }
    // Match the physical client coordinates used by both capture and Hud.
    unsafe {
        let old = SetThreadDpiAwarenessContext(-4);
        if old == 0 {
            return None;
        }
        let win = GetForegroundWindow();
        let mut r = [0; 4];
        let valid = win != 0
            && overlay_ocr::game_active(screen, win as usize)
            && GetClientRect(win, r.as_mut_ptr()) != 0
            && r[2] > 0
            && r[3] > 0
            && GetForegroundWindow() == win;
        SetThreadDpiAwarenessContext(old);
        valid.then_some((win as usize, r[2], r[3]))
    }
}
#[cfg(not(windows))]
pub(super) fn foreground(_: &Screen) -> Option<Window> {
    None
}

fn window_exists(win: Window) -> bool {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn IsWindow(hwnd: isize) -> i32;
        }
        unsafe { IsWindow(win.0 as isize) != 0 }
    }
    #[cfg(not(windows))]
    {
        win.0 != 0
    }
}

fn resolve(d: &MetaSnapshot, value: &str) -> Option<i64> {
    let key = value.trim();
    let mut matches = d.assets.iter().filter(|a| {
        a.icon.starts_with("augment/")
            && a.id > 0
            && !a.name.trim().is_empty()
            && (a.name == key || key.parse::<i64>() == Ok(a.id))
    });
    let id = matches.next()?.id;
    (matches.next().is_none()
        && d.assets
            .iter()
            .filter(|a| a.id == id && a.icon.starts_with("augment/"))
            .count()
            == 1)
        .then_some(id)
}
fn name(d: &MetaSnapshot, id: i64) -> String {
    d.assets
        .iter()
        .find(|a| a.id == id && a.icon.starts_with("augment/"))
        .map(|a| a.name.clone())
        .unwrap_or_else(|| format!("#{id}"))
}
fn names(d: &MetaSnapshot, ids: &[i64]) -> Vec<String> {
    ids.iter().map(|&id| name(d, id)).collect()
}
#[derive(Clone, Default)]
struct Progress {
    mage: Option<i64>,
    held: Vec<i64>,
    round: Option<u8>,
}
struct Change {
    before: Progress,
    detail: String,
    cause: &'static str,
    swap: bool,
    hint: Option<String>,
    markable: bool,
}
#[derive(Default)]
pub(super) struct Session {
    clicks: pick::Clicks,
    rollback: Option<pick::Rollback>,
    pub(super) book: Option<rates::RateBook>,
    pub(super) joint: Arc<crate::joint::Stats>,
    provisional: Option<Window>,
    auto: rounds::Rounds,
    current: Progress,
    history: Vec<Change>,
    pub(super) revision: u64,
    window: Option<Window>,
    paused: bool,
    board: Board,
    manual_shop: bool,
    manual_tab: Option<bool>,
    shop_options: loadout::Options,
    selected_tab: Option<metaui::tactics::ShopPage>,
    inventory: inventory::Inventory,
    layout: Layout,
    shop: Option<(Instant, Window)>,
    // Manual input only. Never feed this back into live, rounds or board.offer.
    recall: Option<(Window, Vec<i64>, Vec<String>)>,
    pub(super) live: Option<(Instant, Window, Vec<i64>)>,
}
impl Session {
    pub(super) fn has_mage(&self) -> bool {
        self.current.mage.is_some()
    }
    fn mage_panel(&mut self, ui: &mut Ui, hero: i64) {
        if self.current.mage.is_some() {
            let inv = &mut self.inventory;
            inv.trial.show(ui, hero, inv.review, inv.level, inv.error);
        }
    }

    pub(super) fn advice(
        &self,
        ctx: &metaui::tactics::Context,
        ids: &[i64],
    ) -> metaui::tactics::Advice {
        let p = self.progress(self.window, ids);
        ctx.advise(ids, &p.held, p.round, self.inventory.view(self.window).0)
    }

    fn change(&mut self, next: Progress, detail: String, swap: bool, manual: bool) {
        let markable = swap || next.held.len() > self.current.held.len();
        if self.current.mage.is_some() && self.current.mage != next.mage {
            self.inventory.revoke();
        }
        self.history.push(Change {
            markable,
            before: std::mem::replace(&mut self.current, next),
            detail,
            cause: "",
            hint: None,
            swap,
        });

        if manual {
            self.pause()
        }
    }
    fn pause(&mut self) {
        self.revision += 1;
        self.paused = true;
        self.rollback = None;
        self.provisional = None;
        self.clicks = Default::default();
        self.board.stop("手动纠正优先，恢复自动需重新校准");

        self.live = None
    }
    fn undo(&mut self) {
        if let Some(c) = self.history.pop() {
            let changed = self.current.held != c.before.held;
            if self.current.mage != c.before.mage {
                self.inventory.revoke();
            }
            if let Some(book) = &self.book {
                book.correct(&self.current.held, &c.before.held);
            }
            self.current = c.before;
            if changed {
                self.auto.invalidate();
                self.pause()
            } else {
                self.revision += 1;
                self.live = None;
            }
        }
    }
    fn apply(&mut self, d: &MetaSnapshot, held: Vec<i64>, manual: bool) -> bool {
        self.apply_from(d, held, manual, false)
    }
    fn apply_from(
        &mut self,
        d: &MetaSnapshot,
        held: Vec<i64>,
        manual: bool,
        clicked: bool,
    ) -> bool {
        let old = &self.current.held;
        if held.len() > 4
            || held == *old
            || held
                .iter()
                .enumerate()
                .any(|(i, id)| held[..i].contains(id) || resolve(d, &id.to_string()) != Some(*id))
        {
            return false;
        }
        // A retained ID must stay in its original slot. Never infer a move.
        if (!manual || !held.is_empty())
            && (held.len() < old.len()
                || held
                    .iter()
                    .enumerate()
                    .any(|(i, id)| old.contains(id) && old.get(i) != Some(id)))
        {
            return false;
        }
        let mut parts = Vec::new();
        let mut swap = false;
        for (i, &id) in held.iter().enumerate() {
            match old.get(i) {
                Some(&prev) if prev != id => {
                    swap = true;
                    parts.push(format!("槽{} {}→{}", i + 1, name(d, prev), name(d, id)));
                }
                None => parts.push(format!("槽{}新增 {}", i + 1, name(d, id))),
                _ => {}
            }
        }
        let detail = if held.is_empty() {
            "清空已选".into()
        } else {
            parts.join(" · ")
        };
        let hint = if manual || clicked {
            None
        } else {
            self.board.offer.take().and_then(|(at, ids)| {
                (at.elapsed() < Duration::from_secs(10))
                    .then(|| possible(d, old, &held, &ids))
                    .flatten()
            })
        };
        let verified = (self.board.bound == self.window || clicked)
            && self.window.and_then(|w| self.inventory.signal(w)).is_some();
        if !manual && pick::transformed(d, old, &held) {
            self.board.offer = None;
        } else {
            let seen = self
                .auto
                .acquire(&held, old.len(), manual || swap || !verified);
            if let Some(book) = &self.book {
                book.correct(old, &held);
                if clicked && let Some(seen) = seen {
                    book.complete(old.len(), seen, held[old.len()]);
                }
            }
        }
        if !clicked {
            self.rollback = None;
            self.clicks = Default::default();
        }
        let round = self.current.round.filter(|_| !held.is_empty());
        let mage = resolve(d, "大法师").filter(|id| held.contains(id));
        self.change(Progress { held, round, mage }, detail, swap, manual);
        self.history.last_mut().unwrap().hint = hint;
        true
    }
    pub(super) fn update_offer(&mut self, next: Option<(Instant, Window, Vec<i64>)>) {
        if let Some((_, win, ids)) = &next
            && self.ids(*win) != ids
        {
            self.manual_tab = None;
        }
        self.live = next;
    }
    pub(super) fn set_shop(&mut self, options: loadout::Options) {
        self.shop_options = options;
        self.selected_tab = None;
    }
    fn shop_tab(&mut self, win: Window, id: usize) {
        if self.window != Some(win) {
            return;
        }
        if matches!(id, CARDS_TAB | BUILD_TAB) {
            self.manual_tab = Some(id == BUILD_TAB);
            return;
        }
        if self.gear(win)
            && let Some(tab) = self.shop_options.select(id)
        {
            self.manual_tab = Some(true);
            self.selected_tab = Some(tab);
        }
    }
    fn accept(&mut self, s: Snapshot, at: Instant, win: Window, version: u64) {
        if self.revision == version && at.elapsed() < overlay_ocr::CHOICE_TTL {
            if self.manual_tab.is_none() && !self.manual_shop && s.shop_open && !self.shop_open(win)
            {
                self.selected_tab = None;
            }
            if s.shop_open && !self.shop_open(win) {
                // Invalidate even a capture spanning an entire shop visit.
                self.revision += 1;
                self.live = None;
            }
            self.shop = s.shop_open.then_some((at, win));
        }
    }
    fn gear(&self, win: Window) -> bool {
        self.manual_tab.unwrap_or_else(|| {
            self.manual_shop
                || self.shop_open(win)
                || (self.window == Some(win) && self.ids(win).is_empty())
        })
    }
    pub(super) fn shop_open(&self, win: Window) -> bool {
        self.shop
            .is_some_and(|(t, w)| win == w && t.elapsed() < overlay_ocr::CHOICE_TTL)
    }
    fn ids(&self, win: Window) -> &[i64] {
        self.live
            .as_ref()
            .filter(|(t, w, _)| win == *w && t.elapsed() < overlay_ocr::CHOICE_TTL)
            .map_or(&[], |(_, _, v)| v)
    }
    pub(super) fn snapshot(&mut self, d: &MetaSnapshot) {
        let Some((at, win, ids)) = &self.live else {
            return;
        };
        if ids.contains(&0) {
            self.recall = None;
            return;
        }
        if self.window == Some(*win)
            && at.elapsed() < overlay_ocr::CHOICE_TTL
            && (3..=4).contains(&ids.len())
            && ids
                .iter()
                .enumerate()
                .all(|(i, id)| !ids[..i].contains(id) && resolve(d, &id.to_string()) == Some(*id))
        {
            self.recall = Some((*win, ids.clone(), names(d, ids)));
        }
    }
    pub(super) fn recalled(&mut self, d: &MetaSnapshot) -> &[i64] {
        self.validate_window();
        self.matching_ids(d)
    }
    fn validate_window(&mut self) {
        if self
            .recall
            .as_ref()
            .is_some_and(|(w, _, _)| !window_exists(*w))
        {
            self.recall = None;
        }
    }
    fn matching_ids(&mut self, d: &MetaSnapshot) -> &[i64] {
        if self.recall.as_ref().is_some_and(|(_, ids, titles)| {
            ids.iter().zip(titles).any(|(id, title)| {
                resolve(d, &id.to_string()) != Some(*id) || name(d, *id) != *title
            })
        }) {
            self.recall = None;
        }
        self.recall.as_ref().map_or(&[], |(_, ids, _)| ids)
    }
    pub(super) fn remember(&mut self) {
        let Some((t, w, ids)) = &self.live else {
            return;
        };
        if t.elapsed() >= overlay_ocr::CHOICE_TTL {
            return;
        }
        if ids.contains(&0) {
            self.board.offer = None;
            self.auto.discard_offer();
            return;
        }
        let round = self.estimate(*w, ids);
        self.auto.observe(*t, ids, round);
        let b = &mut self.board;
        if b.enabled
            && !self.paused
            && b.bound == Some(*w)
            && b.baseline.is_some_and(|at| *t > at)
            && t.elapsed() < overlay_ocr::CHOICE_TTL
        {
            b.offer = Some((*t, ids.clone()));
        }
    }
    fn last(&self) -> String {
        self.history
            .last()
            .filter(|c| c.before.held != self.current.held)
            .map(|c| format!("{} {}", c.label(), c.detail))
            .unwrap_or_default()
    }
}
fn regions(l: &Layout) -> [Crop; 7] {
    [
        l.tabs[0], l.tabs[1], l.header, l.slots[0], l.slots[1], l.slots[2], l.slots[3],
    ]
}
fn layout(r: [Crop; 7]) -> Layout {
    Layout {
        tabs: [r[0], r[1]],
        header: r[2],
        slots: [r[3], r[4], r[5], r[6]],
    }
}
fn reserved(l: &Layout, (_, w, h): Window) -> Vec<Rect> {
    regions(l)
        .into_iter()
        .map(|Crop(x, y, a, b)| Rect {
            x: w / 2 + x * h / 1080 - 2,
            y: y * h / 1080 - 2,
            w: a * h / 1080 + 4,
            h: b * h / 1080 + 4,
        })
        .collect()
}
const HEARTBEAT_MS: u64 = 240;

fn wait(work: &Work, start: Instant, ms: u64) {
    while start.elapsed() < Duration::from_millis(ms) && work.valid() {
        std::thread::sleep(Duration::from_millis(40))
    }
}
impl Work {
    pub(super) fn observe(&self) {
        let mut screen = Screen::new();
        let mut o = Observer::default();
        let mut previous = None;

        while self.valid() {
            let start = Instant::now();
            let window = foreground(&screen);
            if window != previous {
                o.poll(&mut screen, None, &[]);
                let mut s = self.session.lock().unwrap();

                s.shop = None;
                previous = window;
            }
            if let Some(win) = window {
                let v = {
                    let s = self.session.lock().unwrap();
                    o.layout.tabs = s.layout.tabs;
                    // Invalid header short-circuits Rect::pixels before any owned-list capture.
                    o.layout.header = Crop(0, 0, 0, 0);
                    s.revision
                };
                if !self.valid() {
                    break;
                }
                let snap = o.poll(&mut screen, Some("current"), &[]);
                if self.valid() && foreground(&screen) == window {
                    self.session.lock().unwrap().accept(snap, start, win, v);
                }
            }
            wait(self, start, 600)
        }
        o.poll(&mut screen, None, &[]);
    }
    pub(super) fn bars(&self, cards: &[Choice]) -> Vec<Hint> {
        let ids = cards.iter().map(|c| c.id).collect::<Vec<_>>();
        let s = self.session.lock().unwrap();
        let result = s.advice(&self.context, &ids);
        let progress = s.progress(s.window, &ids);
        let round = progress.round;
        let joint = s.joint.clone();
        let rates = ids
            .iter()
            .map(|&id| s.book.as_ref().and_then(|book| book.label(id)))
            .collect::<Vec<_>>();
        drop(s);
        let mut bars = Self::format_bars(cards, result, &self.context, round);
        for ((bar, rate), &id) in bars.iter_mut().zip(rates).zip(&ids) {
            if let Some(rate) = rate {
                bar.text.push('\n');
                bar.text.push_str(&rate);
            }
            if self.context.compatible
                && let Some(line) = joint.pair_bar(&progress.held, id)
            {
                bar.text.push('\n');
                bar.text.push_str(&line);
            }
        }
        bars
    }
    pub(super) fn format_bars(
        cards: &[Choice],
        result: metaui::tactics::Advice,
        ctx: &metaui::tactics::Context,
        round: Option<u8>,
    ) -> Vec<Hint> {
        // At 1080p the name begins at 434 and the card at 192. Use the
        // highest name for the row and cap the bottom even on a late OCR box.
        let bottom = cards.iter().fold(182. / 1080., |y: f32, c| {
            y.min(c.y - (434. - 192. + 10.) / 1080.)
        });
        cards
            .iter()
            .zip(result.picks)
            .map(|(c, p)| Hint {
                x: c.x + c.width / 2.,
                y: bottom,
                preferred: p.rank == 1,
                text: if c.id == 0 {
                    "未识别".into()
                } else if p.games > 0
                    && let Some(stats) = ctx.card_stats.get(&c.id)
                {
                    let label = p.ranked_caption(false);
                    if let Some(row) = round.and_then(|n| ctx.stage(n, c.id))
                        && let Some(rate) = ctx.overall_rate(c.id)
                    {
                        format!(
                            "{label}\n{} #{} · 本轮选取{:.2}%\n本轮胜率{:.2}%\n{}场\n总胜率{rate:.2}%",
                            row.tier, row.rank, row.pick_rate, row.win_rate, row.games
                        )
                    } else if round.is_some() {
                        format!("{label}\n总榜 {stats}")
                    } else {
                        format!("{label}\n{stats}")
                    }
                } else {
                    p.ranked_caption(true)
                },
            })
            .collect()
    }
    pub(super) fn heartbeat(&self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let context = NEXT.fetch_add(2, Ordering::Relaxed);
        let hud = Hud::default();
        let mut poll = inventory::Poll::default();
        let screen = Screen::new();
        while self.valid() {
            let start = Instant::now();
            let window = foreground(&screen);
            poll.tick(&self.job, &self.title, window);
            {
                let mut s = self.session.lock().unwrap();
                s.transition(window);
                if window.is_none() {
                    s.validate_window();
                }
                if window.is_none() && s.board.bound.is_some_and(|w| !window_exists(w)) {
                    s.board.stop("游戏窗口已关闭，请重新校准");
                }

                if !s.paused
                    && window.is_some()
                    && s.board.focus(window)
                    && self.valid()
                    && let Some(win) = window
                {
                    let held = s.board_expected(win);
                    let hero = self
                        .job
                        .upgrade()
                        .and_then(|j| u32::try_from(j.lease.hero()).ok());
                    let slots = s.board.poll((context, win.0), hero, &held);
                    let after = foreground(&screen);
                    if !self.valid() {
                        s.board.stop("本局已结束");
                    } else if after != window {
                        s.transition(after);
                        if after.is_some() {
                            s.board.focus(after);
                        }
                        hud.clear();
                        continue;
                    } else {
                        s.review(&self.dict, slots);
                    }
                }
            }
            if let Some(win) = window {
                while let Some(event) = hud.poll() {
                    if let overlay_ocr::companion::Event::Tab(id) = event
                        && self.valid()
                        && foreground(&screen) == Some(win)
                    {
                        self.session.lock().unwrap().shop_tab(win, id);
                    }
                }
                let frame = self.frame(win, context);
                if (!frame.rows.is_empty() || !frame.tabs.is_empty())
                    && self.valid()
                    && foreground(&screen) == Some(win)
                {
                    hud.update_sized(frame, (win.1, win.2))
                } else {
                    hud.clear();
                }
            } else {
                hud.clear();
            }
            wait(self, start, HEARTBEAT_MS)
        }
        hud.clear();
        let mut s = self.session.lock().unwrap();
        s.close();
    }
    fn frame(&self, win: Window, context: u64) -> Frame {
        let s = self.session.lock().unwrap();
        let gear = s.gear(win);
        let shop_page = gear.then_some(s.selected_tab.unwrap_or(s.shop_options.home));
        let ids = s.ids(win).to_vec();
        let p = s.progress(Some(win), &ids);
        let joint = s.joint.clone();
        let (ids_owned, inventory_status) = s.inventory.view(Some(win));
        let owned = ids_owned.map(|v| v.to_vec());
        let last = s.last();
        let skills = p.mage.and_then(|_| s.inventory.current_skills(win));
        let status = s.board.enabled.then(|| s.board.status.clone());
        let mut f = Frame {
            mode: Mode::Game,
            context: context + gear as u64,
            choice_ids: if gear { vec![] } else { ids.clone() },
            tabs: {
                use overlay_ocr::companion::Tab;
                let mut tabs = vec![
                    Tab {
                        id: CARDS_TAB,
                        label: "选卡",
                        selected: !gear,
                    },
                    Tab {
                        id: BUILD_TAB,
                        label: "出装",
                        selected: gear,
                    },
                ];
                if let Some(page) = shop_page {
                    tabs.extend(s.shop_options.tabs(page));
                }
                tabs
            },
            title: {
                let mode = if gear { "出装" } else { "选卡" };
                if let Some(n) = p.round {
                    format!("{} · {mode} · {}", self.title, rounds::round_label(n))
                } else {
                    format!("{} · {mode}", self.title)
                }
            },
            reserved: reserved(&s.layout, win),
            ..Default::default()
        };
        drop(s);
        let a = self
            .context
            .advise_page(&ids, &p.held, p.round, owned.as_deref(), shop_page);
        if crate::diag::enabled() {
            crate::diag::hud(
                gear,
                shop_page.map_or(0, |p| p as usize + 1),
                a.picks.iter().filter(|p| p.rank > 0).count(),
                a.picks
                    .iter()
                    .position(|p| p.rank == 1)
                    .map_or(0, |i| i + 1),
            );
        }
        let owned = owned.unwrap_or_default();
        let mut row = |text: String, tone| {
            // Keep each line within the HUD's 28-em body.
            let chars = text.chars().collect::<Vec<_>>();
            for chunk in chars.chunks(25) {
                f.rows.push(Row {
                    text: chunk.iter().collect(),
                    tone,
                })
            }
        };
        if !self.context.compatible {
            row("版本或分段不符，请同步统计和词典".into(), Tone::LowSample)
        } else if gear {
            let joint_rows = if shop_page == Some(metaui::tactics::ShopPage::Popular) {
                joint.shop_rows(&self.dict, &p.held, &owned)
            } else {
                Vec::new()
            };
            if a.equipment.is_empty() && joint_rows.is_empty() {
                row("暂无适用装备数据或已购齐".into(), Tone::Reference)
            }
            let show_joint = |row: &mut dyn FnMut(String, Tone), text: &str| {
                if text.chars().count() > 25
                    && let Some((pair, stats)) = text.rsplit_once(' ')
                {
                    row(pair.into(), Tone::Reference);
                    row(format!("  {stats}"), Tone::Reference);
                } else {
                    row(text.into(), Tone::Reference);
                }
            };
            for (_, text) in joint_rows.iter().filter(|(strong, _)| *strong) {
                show_joint(&mut row, text);
            }
            let mut group = None;
            let mut line = String::new();
            for g in &a.equipment {
                if shop_page == Some(metaui::tactics::ShopPage::Popular)
                    && let (Some(augment), [item]) = (g.row.augment, g.row.ids.as_slice())
                    && joint.public.contains_key(&(augment, *item))
                    && metaui::title(&self.dict, augment).is_some()
                    && joint.items.contains_key(item)
                {
                    continue;
                }
                let items = g
                    .row
                    .ids
                    .iter()
                    .filter(|id| !owned.contains(id))
                    .map(|id| {
                        self.items
                            .get(id)
                            .cloned()
                            .unwrap_or_else(|| format!("#{id}"))
                    })
                    .collect::<Vec<_>>();
                // Keep adjacent items with the same source and confidence
                // together. Never split an item name or detach its sample note.
                let special = g.row.augment.is_some() && g.row.group == "海克斯专属出装";
                let key = (
                    if special {
                        g.reason.as_str()
                    } else {
                        g.row.group.as_str()
                    },
                    g.row.low_sample,
                );
                let compact = g.row.ids.len() == 1 && (g.reason == "通用" || special);
                if !line.is_empty()
                    && (!compact
                        || group != Some(key)
                        || line.chars().count() + 1 + items[0].chars().count() > 25)
                {
                    row(std::mem::take(&mut line), Tone::Normal);
                }
                if compact {
                    if line.is_empty() {
                        if g.row.low_sample {
                            line.push_str("低样本 · ");
                        }
                        if special {
                            line.push_str(&g.reason);
                            line.push_str("  ");
                        } else if key.0 == "核心装备" {
                            line.push_str("核心 · ");
                        }
                    } else {
                        line.push('、');
                    }
                    group = Some(key);
                    line.push_str(&items[0]);
                    continue;
                }
                row(
                    format!(
                        "{} {}{}",
                        g.row.group,
                        if items.len() < g.row.ids.len() {
                            "套装还缺 "
                        } else {
                            ""
                        },
                        items.join("、")
                    ),
                    Tone::Normal,
                );
                let mut notes = vec![];
                if g.reason != "通用" {
                    notes.push(g.reason.clone());
                }
                if g.row.ids.len() > 1 && (0.0..=100.).contains(&g.row.win_rate) {
                    notes.push(format!("整套 {:.1}% · {}局", g.row.win_rate, g.row.games));
                }
                if g.row.low_sample {
                    notes.push("低样本".into());
                }
                if !notes.is_empty() {
                    row(notes.join(" · "), Tone::Reference)
                }
            }
            if !line.is_empty() {
                row(line, Tone::Normal);
            }
            for (_, text) in joint_rows.iter().filter(|(strong, _)| !*strong) {
                show_joint(&mut row, text);
            }
            row(inventory_status, Tone::Reference);
        } else {
            if ids.is_empty() {
                let summary = skills
                    .and_then(|skills| {
                        crate::archmage::closest(self.job.upgrade()?.lease.hero(), skills)
                    })
                    .filter(|line| line.chars().count() <= 25);
                if let Some(line) = summary {
                    row(line, Tone::Reference);
                } else if let Some(job) = self.job.upgrade() {
                    let status = job.view.lock().unwrap().status;
                    if status.starts_with("识别不可用")
                        || status.starts_with("截图失败")
                        || status.starts_with("卡名未匹配")
                    {
                        row(status.into(), Tone::LowSample);
                    }
                }
            }
            for &i in &a.order {
                let p = &a.picks[i];
                if p.id == 0 {
                    row(format!("{} 未识别", i + 1), Tone::Reference);
                    continue;
                }
                row(
                    format!(
                        "{} {} {}",
                        i + 1,
                        name(&self.dict, p.id),
                        self.context.hud_caption(p)
                    ),
                    match p.recommendation {
                        "首选" => Tone::Preferred,
                        "建议重随" => Tone::LowSample,
                        _ if p.label == "低样本" => Tone::LowSample,
                        _ => Tone::Normal,
                    },
                );
            }
            for &i in &a.order {
                let pick = &a.picks[i];
                for text in joint.pair_lines(&self.dict, &p.held, pick.id) {
                    row(format!("{} {text}", i + 1), Tone::Reference);
                }
            }
            for &i in &a.order {
                let p = &a.picks[i];
                if !p.reason.is_empty() {
                    row(format!("{} {}", i + 1, p.reason), Tone::Reference)
                }
            }
        }
        if let Some(msg) = status {
            row(msg, Tone::Reference)
        }
        if !p.held.is_empty() {
            row(
                format!("已选 {}", names(&self.dict, &p.held).join("、")),
                Tone::Normal,
            );
        }
        if !last.is_empty() {
            row(last, Tone::Reference);
        }
        if gear || !ids.is_empty() {
            row(
                format!(
                    "{} · {} · {}",
                    self.context.patch,
                    match self.context.band.as_str() {
                        "" => "全分段",
                        "high" => "高分段",
                        other => other,
                    },
                    self.context.source
                ),
                Tone::Reference,
            );
        }
        f
    }
}
#[derive(Default)]
pub(super) struct Controls {
    slot: Option<usize>,
    draft: String,
    message: String,
    pub(super) show: bool,
    calibrate: bool,
    area: usize,
    coords: String,
    items: String,
    history: bool,
}
fn parse_crop(text: &str) -> Option<Crop> {
    let nums = text
        .split_whitespace()
        .map(str::parse::<i32>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let [x, y, w, h] = nums.try_into().ok()?;
    ((-570..=540).contains(&x)
        && (72..=650).contains(&y)
        && (48..=340).contains(&w)
        && (20..=55).contains(&h)
        && x + w <= 570)
        .then_some(Crop(x, y, w, h))
}
impl Controls {
    fn round_controls(&mut self, ui: &mut Ui, s: &mut Session, d: &MetaSnapshot) {
        let r = s.window.and_then(|w| s.estimate(w, s.ids(w)));
        if let Some(n) = s.current.round.or(r) {
            ui.text(rounds::round_label(n)).muted();
        }
        ui.row().gap(5).children(|ui| {
            ui.text("选卡轮次");
            for r in 0..=4 {
                let value = (r != 0).then_some(r);
                let label = if r == 0 {
                    "自动".into()
                } else {
                    r.to_string()
                };
                if ui
                    .button(format!(
                        "{}{label}",
                        if s.current.round == value { "✓" } else { "" }
                    ))
                    .clicked()
                {
                    s.lock_round(value);
                }
            }
            if ui.button("撤回").clicked() {
                s.undo();
                self.slot = None
            }
            if ui.button("清除已选").clicked() {
                s.recall = None;
                s.apply(d, vec![], true);
                self.slot = None
            }
        });
    }

    pub(super) fn panel(
        &mut self,
        ui: &mut Ui,
        job: &Arc<Job>,
        network: Option<meta_data::DataNetwork>,
        d: &MetaSnapshot,
        last: &[i64],
    ) {
        let mut s = job.session.lock().unwrap();
        if !self.show
            && s.current.mage.is_none()
            && let Some(id) = resolve(d, "大法师")
            && last.contains(&id)
            && s.recalled(d) == last
            && ui.button("确认已选大法师").primary().clicked()
            && job.current()
        {
            let mut held = s.current.held.clone();
            held.push(id);
            if !s.apply(d, held, true) {
                self.show = true;
                self.message = "请选要替换的槽位".into();
                self.draft = id.to_string();
            }
        }

        ui.row().gap(6).children(|ui| {
            ui.switch(&mut self.show, "补录或纠正");
            if ui.switch(&mut s.manual_shop, "常看出装").changed() {
                s.manual_tab = None;
                s.selected_tab = None;
            }
            if s.paused {
                ui.text("已选自动更新暂停");
            }
        });
        ui.row().items_center().gap(12).children(|ui| {
            if !s.current.held.is_empty() {
                ui.text(format!("已选 {}", names(d, &s.current.held).join("、")))
                    .font_semibold();
            }
            let last = s.last();
            if !last.is_empty() {
                ui.text(last).muted();
            }
        });
        if !self.show {
            s.mage_panel(ui, job.lease.hero());
        }
        s.board_panel(ui, job, d, network);
        if !self.show {
            return;
        }
        self.round_controls(ui, &mut s, d);
        ui.row().gap(6).children(|ui| {
            if ui.button("新增").clicked() {
                self.slot = None
            }
            for (i, id) in s.current.held.iter().enumerate() {
                if ui.button(format!("换{} {}", i + 1, name(d, *id))).clicked() {
                    self.slot = Some(i)
                }
            }
        });
        let mut chosen = None;
        ui.row().gap(6).children(|ui| {
            ui.text(
                self.slot
                    .map_or("确认新增".into(), |i| format!("替换槽{}", i + 1)),
            );
            ui.text_input(&mut self.draft)
                .placeholder("强化全名或 ID")
                .w(150);
            if ui.button("确认").clicked() {
                chosen = resolve(d, &self.draft);
                self.message = "名称缺失或重名，请核对 ID".into()
            }
        });
        if !last.is_empty() && s.recalled(d) == last {
            ui.row().gap(5).children(|ui| {
                ui.text("从上次候选确认");
                for (i, id) in last.iter().enumerate() {
                    if ui.button(format!("{} {}", i + 1, name(d, *id))).clicked() {
                        chosen = Some(*id)
                    }
                }
            });
        }
        if let Some(id) = chosen
            && job.current()
        {
            let mut held = s.current.held.clone();
            if let Some(i) = self.slot {
                if let Some(slot) = held.get_mut(i) {
                    *slot = id
                }
            } else {
                held.push(id)
            }
            self.message = if s.apply(d, held, true) {
                self.slot = None;
                if s.current.mage.is_some() {
                    self.show = false;
                }
                String::new()
            } else {
                "已满、重复或无效，请核对槽位和 ID".into()
            };
        }
        s.mage_panel(ui, job.lease.hero());
        if !self.show {
            return;
        }
        if !self.history
            && let Some(c) = s.history.iter_mut().rev().find(|c| c.markable)
        {
            ui.text(format!("最近变化 {} {}", c.label(), c.detail));
            c.mark(ui);
        }
        ui.row().gap(6).children(|ui| {
            ui.switch(&mut self.history, "变化记录");
            ui.switch(&mut self.calibrate, "商店区域");
            ui.text_input(&mut self.items)
                .w(165)
                .placeholder("已购装备 ID 空格分隔");
            if ui.button("更新已购").clicked() {
                let ids = self
                    .items
                    .split_whitespace()
                    .map(str::parse::<i64>)
                    .collect::<Result<Vec<_>, _>>();
                match ids {
                    Ok(ids)
                        if ids.len() <= 7
                            && ids.iter().all(|id| {
                                *id > 0
                                    && d.assets
                                        .iter()
                                        .any(|a| a.id == *id && a.icon.starts_with("item/"))
                            }) =>
                    {
                        s.inventory.set(Some(ids));
                        self.message = "已更新装备排除列表".into()
                    }
                    _ => self.message = "请核对装备 ID".into(),
                }
            }
        });
        ui.row().gap(6).children(|ui| {
            ui.text(s.inventory.view(s.inventory.window).1);
            if ui.button("恢复自动已购").clicked() {
                s.inventory.set(None);
                self.items.clear();
                self.message.clear();
            }
        });
        if !self.message.is_empty() {
            ui.text(&self.message);
        }
        if self.history {
            for (i, c) in s.history.iter_mut().enumerate().rev() {
                ui.text(format!("{} {} {}", i + 1, c.label(), c.detail));
                if c.markable {
                    c.mark(ui);
                }
            }
        }
        if self.calibrate {
            ui.text(
                "按游戏高度折算至1080。输入左边距（中心为0）、顶距、宽、高，空格分隔。仅本局。",
            );
            let mut r = regions(&s.layout);
            ui.row().gap(5).children(|ui| {
                for (i, label) in ["推荐", "所有物品"].iter().enumerate() {
                    if ui.button(*label).clicked() {
                        self.area = i;
                        self.coords.clear()
                    }
                }
            });
            let Crop(x, y, w, h) = r[self.area];
            ui.row().gap(5).children(|ui| {
                ui.text(format!("区域{} · {x} {y} {w} {h}", self.area + 1));
                ui.text_input(&mut self.coords).w(155);
                if ui.button("应用校准").clicked() {
                    if let Some(c) = parse_crop(&self.coords) {
                        r[self.area] = c;
                        s.layout = layout(r);
                        s.revision += 1;
                        s.shop = None;
                        self.message = "已应用校准".into();
                    } else {
                        self.message = "横向限±570，顶距72–650，宽48–340，高20–55".into()
                    }
                }
            });
        }
    }
}

impl Change {
    fn mark(&mut self, ui: &mut Ui) {
        ui.row().gap(5).children(|ui| {
            ui.text("手动标记");
            for reason in ["质变", "潘朵拉", "更正", "原因未知"] {
                if ui.button(reason).clicked() {
                    self.cause = reason
                }
            }
        });
    }

    fn label(&self) -> String {
        if !self.cause.is_empty() {
            format!("手动标记·{}", self.cause)
        } else if let Some(h) = &self.hint {
            h.clone()
        } else if self.swap {
            "已替换".into()
        } else {
            String::new()
        }
    }
}
// Game IDs, not the shorter Arena IDs. Chaos has no discriminating target tier.
fn possible(d: &MetaSnapshot, old: &[i64], next: &[i64], cards: &[i64]) -> Option<String> {
    let tier = |id: i64| {
        let a = d
            .assets
            .iter()
            .find(|a| a.id == id && a.icon.starts_with("augment/"))?;
        if resolve(d, &a.name) != Some(id) {
            return None;
        }
        a.rarity.as_deref()
    };
    if old.is_empty()
        || !matches!(cards.len(), 3 | 4)
        || cards.iter().enumerate().any(|(i, id)| {
            cards[..i].contains(id) || tier(*id).is_none() || old.contains(id) || next.contains(id)
        })
        || old
            .iter()
            .chain(next)
            .any(|&id| !matches!(tier(id), Some("gold" | "prismatic" | "silver")))
    {
        return None;
    }
    let mut sources = cards
        .iter()
        .copied()
        .filter(|id| matches!(id, 1237 | 1238 | 1243 | 12317));
    let id = sources.next()?;
    if sources.next().is_some() {
        return None;
    }
    let (title, source, target, label) = match id {
        1237 => ("质变：黄金阶", "silver", "gold", "新增黄金"),
        1238 => ("质变：棱彩阶", "gold", "prismatic", "新增棱彩"),
        12317 => ("潘朵拉的盒子", "prismatic", "prismatic", "全槽变棱彩"),
        _ => return None,
    };
    if name(d, id) != title || cards.iter().any(|&x| tier(x) != Some(source)) {
        return None;
    }
    if id == 12317 {
        if next.len() < old.len()
            || next.len() > old.len() + 1
            || next
                .iter()
                .any(|x| old.contains(x) || tier(*x) != Some(target))
        {
            return None;
        }
    } else if !next.starts_with(old)
        || next.len() != old.len() + 1
        || tier(*next.last()?) != Some(target)
    {
        return None;
    }
    Some(format!("可能是{title}（近期候选，{label}）"))
}
#[derive(Default)]
struct Board {
    column: Option<AlliedColumn>,
    portrait: Option<(u32, cpui::Bitmap)>,
    face_error: bool,
    baseline: Option<Instant>,
    offer: Option<(Instant, Vec<i64>)>,
    enabled: bool,
    generation: u64,
    tracker: overlay_ocr::scoreboard::Tracker,
    loading: bool,
    count: usize,
    total: usize,
    armed: bool,
    bound: Option<Window>,
    status: String,
}
impl Board {
    fn poll(&mut self, binding: (u64, usize), hero: Option<u32>, held: &[i64]) -> [Option<i64>; 4] {
        let Some(col) = self.column else {
            return self.tracker.poll_with_held(Some(binding), held);
        };
        if let Some((id, b)) = self.portrait.take() {
            if hero != Some(id)
                || !self
                    .tracker
                    .enable_auto(binding, id, col, b.size().0, b.rgba())
            {
                self.stop("头像不可用，请改用两点校准");
                return [None; 4];
            }
        }
        self.tracker
            .poll_auto(hero.map(|id| (binding, id, col)), held)
    }
    fn locate(&mut self, j: &Arc<Job>, col: AlliedColumn, network: Option<meta_data::DataNetwork>) {
        self.stop(if network.is_some() {
            "正在准备本人头像"
        } else {
            "正在读取本人头像"
        });
        if !j.unique_hero || !j.current() {
            self.status = "本人英雄未确认或重复，请用两点校准".into();
            return;
        }
        let Ok(hero) = u32::try_from(j.lease.hero()) else {
            return;
        };
        self.column = Some(col);

        let token = self.generation;
        let patch = j.patch.clone();
        let weak = Arc::downgrade(j);
        std::thread::spawn(move || {
            let active = || {
                weak.upgrade().is_some_and(|j| {
                    j.current() && j.session.lock().unwrap().board.generation == token
                })
            };
            let face = crate::icons::portrait(&patch, hero, network.clone(), active);
            if let Some(j) = weak.upgrade().filter(|j| j.current()) {
                let mut s = j.session.lock().unwrap();
                let b = &mut s.board;
                if b.generation != token {
                    return;
                }

                b.portrait = face.map(|f| (hero, f));
                b.armed = b.portrait.is_some();
                b.face_error = !b.armed;
                b.status = if b.armed {
                    "切回游戏，按住 Tab 定位本人"
                } else {
                    if network.is_some() {
                        "头像下载或版本校验失败，请重试或用两点校准"
                    } else {
                        "未找到本版头像，请准备头像或用两点校准"
                    }
                }
                .into();
                if b.armed {
                    s.paused = false;
                }
            }
        });
    }

    fn stop(&mut self, reason: &str) {
        self.baseline = None;
        self.offer = None;
        self.armed = false;
        self.bound = None;
        self.generation += 1;
        self.loading = false;
        self.face_error = false;
        self.column = None;
        self.portrait = None;
        self.tracker.cancel();
        self.status = reason.into();
    }
    fn focus(&mut self, win: Option<Window>) -> bool {
        if !self.enabled {
            return false;
        }
        if self.bound.is_some() && win.is_none() {
            self.baseline = None;
            self.offer = None;
            self.tracker.suspend();
            self.status = self.tracker.status().into();
            return false;
        }
        if let (Some(old), Some(next)) = (self.bound, win)
            && old != next
        {
            if old.0 == next.0 && self.column.is_some() {
                self.tracker.suspend();
                self.baseline = None;
                self.offer = None;
                self.bound = Some(next);
            } else {
                self.stop("窗口变化，请重新校准");
            }
        }
        if self.armed && win.is_some() {
            self.armed = false;
            self.bound = win;
            if self.column.is_none() {
                self.tracker.begin_calibration();
            }
        }
        self.bound.is_some()
    }
    fn prepare(
        &mut self,
        job: &Arc<Job>,
        d: &MetaSnapshot,
        network: Option<meta_data::DataNetwork>,
    ) {
        self.stop("正在读取本版图标");
        let token = self.generation;
        let weak = Arc::downgrade(job);
        let patch = d.patch_version.clone();
        let assets = d
            .assets
            .iter()
            .filter(|a| a.icon.starts_with("augment/"))
            .map(|a| (a.id, a.icon.clone()))
            .collect::<Vec<_>>();
        self.total = assets.len();
        self.loading = true;
        let _ = std::thread::spawn(move || {
            let active = || {
                weak.upgrade().is_some_and(|j| {
                    j.current() && j.session.lock().unwrap().board.generation == token
                })
            };
            let (tracker, n) =
                crate::icons::board_icons(&patch, &assets, network, active, |i, n| {
                    if let Some(j) = weak.upgrade() {
                        let mut s = j.session.lock().unwrap();
                        if s.board.generation == token {
                            s.board.status = format!("准备图标 {i}/{} · 可用 {n}", assets.len())
                        }
                    }
                });
            if let Some(j) = weak.upgrade().filter(|j| j.current()) {
                let mut s = j.session.lock().unwrap();
                let b = &mut s.board;
                if b.generation == token {
                    b.tracker = tracker;
                    b.count = n;
                    b.loading = false;
                    b.status = if n < 2 {
                        "图标不足，请联网准备或手动补录"
                    } else {
                        "待校准，缺图请联网准备或手动补录"
                    }
                    .into();
                }
            }
        });
    }
}
impl Session {
    pub(super) fn close(&mut self) {
        self.recall = None;
        self.transition(None);
        self.clicks = Default::default();
        self.auto.invalidate();
        self.current = Progress::default();
        self.inventory.revoke();
        self.history.clear();
        self.book = None;
        self.joint = Default::default();
        self.rollback = None;
        self.provisional = None;
        self.board.stop("本局已结束");
    }
    pub(super) fn transition(&mut self, window: Option<Window>) {
        if self
            .recall
            .as_ref()
            .is_some_and(|(w, _, _)| window.is_some_and(|next| next != *w))
        {
            self.recall = None;
        }
        if self.window != window {
            self.clicks = Default::default();
            self.window = window;
            self.manual_tab = None;
            if window.is_none() {
                self.board.focus(None);
            }
            self.revision += 1;
            self.auto.focus(window);
            self.inventory.focus(window);
            self.selected_tab = None;
            self.live = None;
            self.shop = None;
        }
    }
    fn review(&mut self, d: &MetaSnapshot, slots: [Option<i64>; 4]) {
        use overlay_ocr::scoreboard::Phase;
        let b = &mut self.board;
        if b.bound.is_none() {
            return;
        }
        if !b.tracker.active() {
            let reason = if b.tracker.phase() == Phase::Manual {
                b.tracker.status()
            } else {
                "窗口或校准失效，请重新校准"
            };
            b.stop(reason);
            return;
        }
        b.status = b.tracker.status().into();
        match b.tracker.phase() {
            Phase::Confirmed if slots.iter().any(Option::is_some) => self.slots(d, slots),
            Phase::Manual => {
                b.baseline = None;
                b.offer = None;
            }
            _ => {}
        }
    }
    fn slots(&mut self, d: &MetaSnapshot, slots: [Option<i64>; 4]) {
        if self.paused || !self.board.enabled || self.board.bound.is_none() {
            return;
        }
        let ids = slots.into_iter().map_while(|x| x).collect::<Vec<_>>();
        let old = &self.current.held;
        let full_swap = old.len() > 1 && !old.iter().any(|id| ids.contains(id));
        if full_swap && old.contains(&12317) && !pick::transformed(d, old, &ids) {
            self.board.status = "潘朵拉结果待核对".into();
            return;
        }
        if ids.len() < self.current.held.len() || slots[ids.len()..].iter().any(Option::is_some) {
            self.board.offer = None;
            self.board.baseline = None;
            self.board.status = "缺格或尚未稳定，保留原已选".into();
        } else if !ids.is_empty() {
            let n = ids.len();
            self.board.status = if ids == self.current.held || self.apply(d, ids, false) {
                self.rollback = None;
                self.provisional = None;
                self.board.baseline = Some(Instant::now());
                if n == 4 {
                    "已核对全部四格".into()
                } else {
                    format!("已核对前 {n} 格 · 其余未确认")
                }
            } else {
                self.board.offer = None;
                self.board.baseline = None;
                "槽位冲突，请手动核对".into()
            };
        }
    }
    fn board_panel(
        &mut self,
        ui: &mut Ui,
        j: &Arc<Job>,
        d: &MetaSnapshot,
        net: Option<meta_data::DataNetwork>,
    ) {
        let b = &mut self.board;
        let before = b.enabled;
        ui.switch(&mut b.enabled, "按 Tab 识别我的已选（本局）");
        if !b.enabled {
            if before {
                *b = Board {
                    generation: b.generation + 1,
                    ..Default::default()
                }
            }
            return;
        }
        if !before {
            b.prepare(j, d, None)
        }
        if !b.loading && b.count >= 2 && j.unique_hero {
            ui.text("自动定位 · 请选择我方所在列").muted();
            ui.row().gap(5).children(|ui| {
                for (col, name) in [
                    (AlliedColumn::Left, "左列"),
                    (AlliedColumn::LeftMirrored, "左列（镜像）"),
                    (AlliedColumn::Right, "右列"),
                ] {
                    if b.column == Some(col) {
                        ui.text(format!("我方在{name}"));
                    } else if ui
                        .button(format!(
                            "{}我方在{name}",
                            if self.paused {
                                "恢复并确认"
                            } else {
                                "确认"
                            }
                        ))
                        .clicked()
                    {
                        b.locate(j, col, None);
                    }
                }
            });
            if let Some(col) = b.column
                && b.face_error
            {
                if net.is_none() {
                    ui.text("请先配置数据网络");
                } else if ui.button("联网准备本人头像").clicked() {
                    b.locate(j, col, net.clone())
                }
            }
        }
        if !j.unique_hero {
            ui.text("无法确认唯一头像，请用两点校准。");
        }
        if b.column.is_none() {
            ui.text(
                "两点校准 · 回到游戏按住 Tab，在本人首格和正下方第四格中心各停 1 秒，再移开鼠标。",
            )
            .muted();
        }
        ui.row().gap(5).children(|ui| {
            if !b.loading {
                if net.is_none() && b.count < 2 {
                    ui.text("请先配置数据网络");
                }
                if net.is_some() && ui.button("联网准备强化图标").clicked() {
                    b.prepare(j, d, net)
                } else if ui.button("重读缓存").clicked() {
                    b.prepare(j, d, None)
                } else if b.count >= 2
                    && ui
                        .button(if self.paused {
                            "恢复自动并两点校准"
                        } else {
                            "两点校准"
                        })
                        .clicked()
                {
                    self.paused = false;
                    b.stop("等待切回游戏后开始校准");
                    b.armed = true;
                }
            }
            if ui.button("取消并关闭").clicked() {
                *b = Board {
                    generation: b.generation + 1,
                    ..Default::default()
                }
            }
        });
        if b.enabled {
            ui.text(format!("图标 {}/{} · {}", b.count, b.total, b.status));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WIN: Window = (1, 1920, 1080);
    #[test]
    fn shop_interrupts_only_live_cards() {
        for n in [3, 4] {
            let mut s = Session::default();
            s.transition(Some(WIN));
            s.current.held = vec![1048];
            s.current.round = Some(2);
            s.board.bound = Some(WIN);
            s.manual_shop = true;
            s.live = Some((Instant::now(), WIN, (1..=n).collect()));
            assert!(s.gear(WIN) && !s.shop_open(WIN));
            assert!(!s.ids(WIN).is_empty());
            let old = s.revision;
            let open = Snapshot {
                shop_open: true,
                ..Default::default()
            };
            s.accept(open, Instant::now(), WIN, old);
            assert!(s.live.is_none());
            assert_ne!(old, s.revision);
            s.accept(Snapshot::default(), Instant::now(), WIN, old);
            assert!(s.shop_open(WIN));
            s.accept(Snapshot::default(), Instant::now(), WIN, s.revision);
            assert!(s.gear(WIN) && !s.shop_open(WIN));
            assert!(s.live.is_none() && s.history.is_empty());
            assert_eq!(s.current.held, [1048]);
            assert_eq!(s.current.round, Some(2));
            assert_eq!(s.board.bound, Some(WIN));
        }
    }
    #[test]
    fn recall_is_manual_and_session_local() {
        let mut d = fixture().dict.clone();
        for ids in [vec![1047, 1068, 1388], vec![1047, 1068, 1388, 1048]] {
            let mut s = Session::default();
            s.transition(Some(WIN));
            for invalid in [
                vec![1047, 1068],
                vec![1047, 1047, 1388],
                vec![1047, 1068, 99999],
            ] {
                s.live = Some((Instant::now(), WIN, invalid));
                s.snapshot(&d);
                assert!(s.matching_ids(&d).is_empty());
            }
            s.live = Some((Instant::now(), WIN, ids.clone()));
            s.snapshot(&d);
            s.live = Some((
                Instant::now() - overlay_ocr::CHOICE_TTL,
                WIN,
                vec![1098, 1068, 1047],
            ));
            s.snapshot(&d);
            assert_eq!(s.matching_ids(&d), ids);
            s.accept(
                Snapshot {
                    shop_open: true,
                    ..Default::default()
                },
                Instant::now(),
                WIN,
                s.revision,
            );
            s.transition(None);
            assert_eq!(s.matching_ids(&d), ids);
            assert!(s.ids(WIN).is_empty() && s.board.offer.is_none() && s.history.is_empty());
            assert!(s.current.held.is_empty() && s.current.round.is_none());
            s.lock_round(Some(2));
            assert!(s.apply(&d, vec![1047], true));
            assert!(!s.apply(&d, vec![1047, 1047], true));
            s.undo();
            assert!(s.current.held.is_empty());
            assert_eq!(s.current.round, Some(2));
            s.transition(Some(WIN));
            assert!(s.live.is_none());
            s.transition(Some((2, 1920, 1080)));
            assert!(s.matching_ids(&d).is_empty());
            s.transition(Some(WIN));
            s.live = Some((Instant::now(), WIN, ids));
            s.snapshot(&d);
            d.assets[0].name.push('甲');
            assert!(s.matching_ids(&d).is_empty());
            s.snapshot(&d);
            s.close();
            assert!(s.recall.is_none());
        }
    }
    fn pick_frame(s: &mut Session, d: &MetaSnapshot, ids: &[i64]) {
        let at = Instant::now();
        s.live = (!ids.is_empty()).then(|| (at, WIN, ids.to_vec()));
        let frame = if ids.is_empty() {
            pick::Evidence::Empty
        } else {
            pick::Evidence::Stable(
                ids.iter()
                    .enumerate()
                    .map(|(i, &id)| Choice {
                        id,
                        x: 0.25 + i as f32 * 0.2,
                        y: 0.43,
                        width: 0.1,
                        height: 0.04,
                    })
                    .collect(),
            )
        };
        s.evidence(d, Some((at, WIN, s.revision)), &frame);
        s.remember();
    }
    fn press(s: &mut Session, x: f32, y: f32) {
        s.input(Some((false, x, y)), Instant::now());
        s.input(Some((true, x, y)), Instant::now());
    }
    #[test]
    fn click_replay_rejects_ambiguous_evidence() {
        let d = fixture().dict.clone();
        for case in 0..12 {
            let mut s = Session::default();
            s.transition(Some(WIN));
            let ids = [1047, 1068, 1388];
            pick_frame(&mut s, &d, &ids);
            if case == 5 {
                s.live.as_mut().unwrap().0 -= overlay_ocr::CHOICE_TTL
            }
            match case {
                0 => s.input(Some((true, 0.5, 0.45)), Instant::now()),
                1 => press(&mut s, 0.5, 0.8),
                2 => press(&mut s, 0.4, 0.45),
                _ => press(&mut s, 0.5, 0.45),
            }
            match case {
                3 => pick_frame(&mut s, &d, &[1047, 1098, 1388]),
                4 => s.transition(None),
                6 => s.input(None, Instant::now()),
                7 => s.close(),
                8 => s.evidence(&d, None, &pick::Evidence::Invalid),
                9 => s.revision += 1,
                10 => s.shop = Some((Instant::now(), WIN)),
                11 => {
                    pick_frame(&mut s, &d, &[]);
                    pick_frame(&mut s, &d, &ids)
                }
                _ => {}
            }
            pick_frame(&mut s, &d, &[]);
            pick_frame(&mut s, &d, &[]);
            assert!(s.history.is_empty(), "case {case}");
        }
    }
    #[test]
    fn click_replay_tab_and_manual() {
        let w = fixture();
        pulse(&w, 1, 1., 3, false);
        pulse(&w, 1, 3., 3, false);
        let d = &w.dict;
        let mut s = w.session.lock().unwrap();
        pick_frame(&mut s, d, &[1047, 1068, 1388]);
        press(&mut s, 0.5, 0.45);
        s.input(Some((true, 0.7, 0.45)), Instant::now());
        pick_frame(&mut s, d, &[]);
        assert!(s.history.is_empty());
        pick_frame(&mut s, d, &[]);
        assert_eq!(s.current.held, [1068]);
        assert!(s.board_expected(WIN).is_empty());
        s.board.enabled = true;
        s.board.bound = Some(WIN);
        s.slots(d, [Some(1047), None, None, None]);
        assert_eq!(s.current.held, [1047]);
        assert_eq!(s.board_expected(WIN), [1047]);
        pick_frame(&mut s, d, &[1048, 1068, 1388]);
        press(&mut s, 0.5, 0.45);
        assert!(s.apply(d, vec![1098], true));
        pick_frame(&mut s, d, &[]);
        pick_frame(&mut s, d, &[]);
        s.slots(d, [Some(1047), None, None, None]);
        assert_eq!(s.current.held, [1098]);
        assert_eq!(s.history.len(), 3);
    }
    #[test]
    fn click_replay_rates() {
        let mut assist = Assist::default();
        let cards = [1047, 1068, 1388].map(|id| Choice {
            id,
            x: 0.3,
            y: 0.4,
            width: 0.1,
            height: 0.03,
        });
        for game in [11, 12] {
            let w = fixture();
            pulse(&w, 1, 1., 3, false);
            pulse(&w, 1, 3., 3, false);
            let d = &w.dict;
            let mut s = w.session.lock().unwrap();
            s.book = assist.rates.bind("a", "16.24", 2400, 157, game);
            let label = |s: &Session, id| s.book.as_ref().unwrap().label(id);
            let ids = [1047, 1068, 1388];
            pick_frame(&mut s, d, &ids);
            pick_frame(&mut s, d, &ids);
            pick_frame(&mut s, d, &[1047, 1068, 1098]);
            if game == 11 {
                assert_eq!(label(&s, 1047), None);
            }
            press(&mut s, if game == 11 { 0.3 } else { 0.5 }, 0.45);
            pick_frame(&mut s, d, &[]);
            pick_frame(&mut s, d, &[]);
            if game == 11 {
                assert_eq!(label(&s, 1047).as_deref(), Some("我选 100.0% (1/1)"));
                assert_eq!(label(&s, 1388).as_deref(), Some("我选 0.0% (0/1)"));
                s.close();
            } else {
                drop(s);
                let bars = w.bars(&cards);
                println!("{bars:?}");
                assert!(bars[0].text.ends_with("我选 50.0% (1/2)"));
                assert!(bars[1].text.ends_with("我选 50.0% (1/2)"));
                let mut s = w.session.lock().unwrap();
                assert_eq!(label(&s, 1048), None);
                s.board.enabled = true;
                s.board.bound = Some(WIN);
                s.slots(d, [Some(1098), None, None, None]);
                assert_eq!(label(&s, 1047).as_deref(), Some("我选 100.0% (1/1)"));
                assert_eq!(label(&s, 1098).as_deref(), Some("我选 0.0% (0/1)"));
            }
        }
        assert!(assist.rates.bind("a", "16.24", 0, 157, 13).is_none());
        assert!(
            assist
                .rates
                .bind("a", "16.24", 2400, 99, 13)
                .unwrap()
                .label(1047)
                .is_none()
        );
        let old = assist.rates.bind("a", "16.24", 2400, 157, 13).unwrap();
        assert!(old.label(1047).is_some());
        assist.reset();
        assert!(old.label(1047).is_none());
        for (owner, patch) in [("a", "16.24"), ("a", "16.25"), ("b", "16.25")] {
            let b = assist.rates.bind(owner, patch, 2400, 157, 14).unwrap();
            assert!(b.label(1047).is_none());
            b.complete(0, [1047, 1068, 1388].into(), 1047);
            b.complete(0, [1047, 1068, 1388].into(), 1047);
            assert_eq!(b.label(1047).as_deref(), Some("我选 100.0% (1/1)"));
        }
    }
    #[test]
    fn click_replay_quick_press_walk_jitter_and_return() {
        use pick::Evidence;
        for case in 0..5 {
            let w = fixture();
            pulse(&w, 1, 1., 3, false);
            pulse(&w, 1, 3., 3, false);
            let d = &w.dict;
            let mut s = w.session.lock().unwrap();
            s.book = rates::Rates::default().bind("a", "16.24", 2400, 157, 11);
            let ids = [1047, 1068, 1388];
            let candidate = Evidence::Candidate(ids.to_vec());
            let send = |s: &mut Session, f: &Evidence| {
                s.live = None;
                s.evidence(d, Some((Instant::now(), WIN, s.revision)), f)
            };
            send(&mut s, &candidate);
            s.input(Some((false, 0.5, 0.45)), Instant::now());
            pick_frame(&mut s, d, &ids);
            let before = Instant::now();
            s.input(Some((true, 0.5, 0.45)), Instant::now());
            s.input(Some((false, 0.5, 0.45)), Instant::now());
            if case == 1 {
                send(&mut s, &candidate)
            }
            if case == 2 {
                s.live = None;
                let r = s.revision;
                s.evidence(d, Some((before, WIN, r)), &Evidence::Empty);
            }
            pick_frame(&mut s, d, &[]);
            press(&mut s, 0.9, 0.82);
            pick_frame(&mut s, d, &[]);
            assert_eq!(s.current.held, [1068], "case {case}");
            assert!(s.book.as_ref().unwrap().label(1068).is_some());
            if case == 3 {
                s.board.enabled = true;
                s.board.bound = Some(WIN);
                s.slots(d, [Some(1068), None, None, None]);
            }
            if case == 4 {
                assert!(s.apply(d, vec![1098], true));
            }
            send(&mut s, &candidate);
            pick_frame(&mut s, d, &ids);
            if case == 3 {
                assert_eq!(s.current.held, [1068]);
            } else if case == 4 {
                assert_eq!(s.current.held, [1098]);
            } else {
                assert!(s.current.held.is_empty() && s.history.is_empty());
                assert!(s.book.as_ref().unwrap().label(1068).is_none());
                assert_eq!(s.estimate(WIN, &ids), Some(1));
            }
            println!("quick click {case} after return {:?}", s.current.held);
        }
    }
    #[test]
    fn click_replay_chain() {
        let mut d = fixture().dict.clone();
        for a in &mut d.assets {
            a.rarity = Some("prismatic".into())
        }
        for (id, n, t) in [
            (1237, "质变：黄金阶", "silver"),
            (1238, "质变：棱彩阶", "gold"),
            (12317, "潘朵拉的盒子", "prismatic"),
            (1, "甲甲", "gold"),
            (2, "乙乙", "gold"),
            (3, "丙丙", "silver"),
            (4, "丁丁", "silver"),
        ] {
            d.assets.push(core_model::Asset {
                id,
                name: n.into(),
                rarity: Some(t.into()),
                ..d.assets[0].clone()
            });
        }
        let mut s = Session::default();
        s.transition(Some(WIN));
        s.board.enabled = true;
        s.board.bound = Some(WIN);
        s.slots(&d, [Some(1047), None, None, None]);
        for ids in [[1237, 3, 4], [1238, 1, 2], [12317, 1068, 1388]] {
            s.evidence(
                &d,
                Some((Instant::now(), WIN, s.revision)),
                &pick::Evidence::Candidate(ids.to_vec()),
            );
            pick_frame(&mut s, &d, &ids);
            press(&mut s, 0.3, 0.45);
        }
        pick_frame(&mut s, &d, &[]);
        pick_frame(&mut s, &d, &[]);
        assert_eq!(s.current.held, [1047, 12317]);
        assert!(s.board_expected(WIN).is_empty());
        s.slots(&d, [Some(1048), Some(1098), None, None]);
        for c in &s.history {
            println!("{} {}", c.label(), c.detail)
        }
        assert_eq!(s.history.len(), 5);
        assert_eq!(s.current.held, [1048, 1098]);
        assert_eq!(s.board_expected(WIN), s.current.held);
        s.undo();
        assert_eq!(s.current.held, [1047, 12317]);
        assert!(s.paused);
    }
    fn fixture() -> Work {
        scored_fixture(None)
    }
    fn scored_fixture(rate: Option<f64>) -> Work {
        let mut dict = meta_data::dictionary();
        let mut stats = meta_data::sample();
        dict.patch_version = "16.24.1".into();
        stats.patch_version = "16.24".into();
        let hero = &mut stats.champions[0];
        hero.games = 10000;
        hero.win_rate = 50.;
        hero.augments.clear();
        let template = dict.assets[0].clone();
        dict.assets.clear();
        for (id, title, win_rate) in [
            (1047, "关键暴击", 51.),
            (1068, "循环往复", 51.5),
            (1048, "珠光护手", 44.),
            (1098, "急急小子", 43.),
            (1388, "无限循环往复", rate.unwrap_or(40.)),
        ] {
            dict.assets.push(core_model::Asset {
                id,
                name: title.into(),
                description: match id {
                    1047 => "获得暴击几率",
                    1048 => "技能伤害可以暴击",
                    1068 => "技能急速",
                    1098 => "技能急速提供移动速度",
                    1388 if rate.is_some() => "每次参与击杀获得技能急速",
                    _ => "",
                }
                .into(),
                icon: "augment/test".into(),
                ..template.clone()
            });
            hero.augments.push(core_model::AugmentMeta {
                id,
                games: 900,
                win_rate,
                low_sample: false,
            })
        }
        if let Some(rate) = rate {
            hero.augments[0].win_rate = 100. - rate;
        }
        stats.equipment.insert(
            hero.id,
            [(3031, 1048), (3158, 1098)]
                .map(|(item, id)| core_model::Recommendation {
                    group: "核心".into(),
                    ids: vec![item],
                    augment: Some(id),
                    games: 300,
                    ..Default::default()
                })
                .to_vec(),
        );
        Work {
            job: Weak::new(),
            session: Default::default(),
            title: "测试".into(),
            context: metaui::tactics::Context::new(&stats.champions[0], &dict, &stats),
            dict,
            items: [(3031, "无尽".into()), (3158, "鞋子".into())].into(),
        }
    }
    fn pulse(work: &Work, epoch: u64, seconds: f64, level: u8, dead: bool) {
        let mut s = work.session.lock().unwrap();
        s.transition(Some(WIN));
        s.inventory.finish(
            epoch,
            Instant::now(),
            Ok(league_bridge::inventory::Snapshot {
                skills: Default::default(),
                level: Some(level),
                dead: Some(dead),
                seconds,
                ids: vec![3158],
            }),
        );
    }
    fn present(work: &Work, ids: [i64; 3], expected: Option<u8>) -> Vec<Hint> {
        let cards = ids.map(|id| Choice {
            id,
            x: 0.3,
            y: 0.4,
            width: 0.1,
            height: 0.03,
        });
        let mut tracker = Tracker::default();
        assert!(
            tracker
                .update(Duration::ZERO, Some(cards.to_vec()))
                .is_none()
        );
        let stable = tracker
            .update(Duration::from_millis(240), Some(cards.to_vec()))
            .unwrap();
        let bars = work.bars(stable);
        {
            let mut s = work.session.lock().unwrap();
            assert_eq!(s.progress(Some(WIN), &ids).round, expected);
            s.live = Some((Instant::now(), WIN, ids.to_vec()));
            s.remember();
        }
        let frame = work.frame(WIN, 0);
        println!(
            "{ids:?} {} preferred={:?}",
            frame.title,
            bars.iter().position(|b| b.preferred)
        );
        assert_eq!(
            frame.title,
            expected.map_or_else(
                || "测试 · 选卡".to_owned(),
                |n| format!("测试 · 选卡 · 第{n}轮")
            )
        );
        let known = ids
            .iter()
            .any(|&id| work.context.overall_rate(id).is_some());
        assert_eq!(
            bars.iter().filter(|b| b.preferred).count(),
            usize::from(known)
        );
        bars
    }
    #[test]
    fn above_card_round_and_sample() {
        let mut work = fixture();
        let mut stats = meta_data::sample();
        stats.source = "aramkit".into();
        stats.patch_version = "16.24".into();
        let hero = &mut stats.champions[0];
        hero.games = 1000000;
        hero.augments = vec![core_model::AugmentMeta {
            id: 2116,
            games: 200000,
            win_rate: 46.08,
            low_sample: false,
        }];
        stats
            .kit
            .bands
            .entry("all".into())
            .or_default()
            .entry(hero.id)
            .or_default()
            .stages
            .insert(
                1,
                vec![core_model::KitAugment {
                    id: 2116,
                    tier: "A".into(),
                    rank: 37,
                    pick_rate: 2.42,
                    win_rate: 45.71,
                    games: 159760,
                }],
            );
        work.context = metaui::tactics::Context::new(&stats.champions[0], &work.dict, &stats);
        work.context.card_stats.insert(2116, "总榜数据".into());
        let ids = [1036, 2116, 1071, 1048];
        let mut cards = ids.map(|id| Choice {
            id,
            x: 0.4,
            y: 434. / 1080.,
            width: 0.1,
            height: 18. / 1080.,
        });
        for n in [3, 4] {
            let advice = work.context.advise(&ids[..n], &[], Some(1), None);
            let bars = Work::format_bars(&cards[..n], advice, &work.context, Some(1));
            assert_eq!(
                bars[1].text,
                "第1名 · 首选\nA #37 · 本轮选取2.42%\n本轮胜率45.71%\n159760场\n总胜率46.08%"
            );
            assert!(bars[1].preferred && !bars[2].preferred && !bars[2].text.contains("首选"));
            let bottom = if n == 3 { 182. } else { 170. };
            assert!(bars.iter().all(|b| (b.y * 1080.).round() == bottom));
            cards[0].y = 422. / 1080.;
        }
        let mut s = work.session.lock().unwrap();
        s.transition(Some(WIN));
        s.lock_round(Some(1));
        drop(s);
        assert_eq!(work.frame(WIN, 1).title, "测试 · 出装 · 第1轮");
        let mut s = work.session.lock().unwrap();
        assert!(s.last().is_empty());
        s.manual_shop = true;
        drop(s);
        assert_eq!(work.frame(WIN, 1).title, "测试 · 出装 · 第1轮");
        work.session.lock().unwrap().lock_round(None);
        assert_eq!(work.frame(WIN, 1).title, "测试 · 出装");
    }
    #[test]
    fn partial_offer_never_records_or_reuses_a_click() {
        let work = fixture();
        let d = &work.dict;
        pulse(&work, 1, 1., 3, false);
        pulse(&work, 1, 3., 3, false);
        let mut s = work.session.lock().unwrap();
        let ids = [1047, 1068, 1388];
        s.book = rates::Rates::default().bind("demo", "16.24", 2400, 777, 91);
        pick_frame(&mut s, d, &ids);
        s.snapshot(d);
        assert!(s.recall.is_some());
        s.input(Some((false, 0.3, 0.45)), Instant::now());
        s.input(Some((true, 0.3, 0.45)), Instant::now());
        for _ in 0..2 {
            let at = Instant::now();
            let rev = s.revision;
            s.live = Some((at, WIN, vec![1047, 0, 1388]));
            s.evidence(d, Some((at, WIN, rev)), &pick::Evidence::Invalid);
            s.snapshot(d);
            s.remember();
            assert!(s.recall.is_none() && s.board.offer.is_none());
            assert_eq!(s.estimate(WIN, &[1047, 0, 1388]), None);
            s.input(Some((false, 0.5, 0.45)), Instant::now());
            s.input(Some((true, 0.5, 0.45)), Instant::now());
        }
        pick_frame(&mut s, d, &[]);
        pick_frame(&mut s, d, &[]);
        assert!(s.current.held.is_empty() && s.history.is_empty());
        assert!(
            ids.iter()
                .all(|id| s.book.as_ref().unwrap().label(*id).is_none())
        );
        pick_frame(&mut s, d, &ids);
        assert_eq!(s.estimate(WIN, &ids), Some(1));
        s.close();
        assert!(s.live.is_none() && s.recall.is_none());
    }

    #[test]
    fn round_queue_replay() {
        let mut work = fixture();
        let mut template = work.dict.assets[0].clone();
        for id in 2000..2010 {
            template.id = id;
            template.name = format!("测试{id}");
            work.dict.assets.push(template.clone());
        }
        let first = [1047, 1068, 1388];
        pulse(&work, 1, 1., 3, false);
        present(&work, first, None);
        pulse(&work, 1, 3., 3, false);
        present(&work, first, Some(1));
        present(&work, [1047, 1068, 1048], Some(1));
        present(&work, [2000, 2001, 2002], Some(1));
        present(&work, first, Some(1));
        pulse(&work, 1, 60., 15, true);
        present(&work, first, Some(1));
        let mut slots = [None; 4];
        for (i, id) in [1047, 2000, 2003, 2006].into_iter().enumerate() {
            slots[i] = Some(id);
            {
                let mut s = work.session.lock().unwrap();
                s.board.enabled = true;
                s.board.bound = Some(WIN);
                s.slots(&work.dict, slots);
                s.slots(&work.dict, slots);
                assert_eq!(s.current.held.len(), i + 1);
            }
            let n = 2000 + 3 * i as i64;
            present(&work, [n, n + 1, n + 2], (i < 3).then_some(i as u8 + 2));
        }
        let mut s = work.session.lock().unwrap();
        s.undo();
        assert_eq!(s.estimate(WIN, &[2006, 2007, 2008]), None);
    }
    #[test]
    fn round_delay_and_extras() {
        let w = fixture();
        let ids = [1047, 1068, 1388];
        pulse(&w, 1, 1., 3, false);
        pulse(&w, 1, 3., 3, false);
        present(&w, ids, Some(1));
        {
            let mut s = w.session.lock().unwrap();
            s.board.enabled = true;
            s.board.bound = Some(WIN);
            s.slots(&w.dict, [Some(1047), None, None, None]);
        }
        let next = [1048, 1098, 1388];
        pulse(&w, 1, 4., 6, true);
        present(&w, next, None);
        pulse(&w, 1, 5., 7, false);
        present(&w, next, None);
        pulse(&w, 1, 6., 7, true);
        present(&w, next, Some(2));
        {
            let mut s = w.session.lock().unwrap();
            s.slots(&w.dict, [Some(1098), Some(1048), None, None]);
            s.slots(&w.dict, [Some(1068), Some(1388), None, None]);
            s.slots(&w.dict, [Some(1047), Some(1098), None, None]);
        }
        pulse(&w, 1, 7., 15, true);
        present(&w, [1048, 1068, 1388], None);
        let mut s = w.session.lock().unwrap();
        s.lock_round(Some(3));
        s.close();
        s.undo();
        assert_eq!(s.current.round, None);
        assert!(s.live.is_none());
    }
    #[test]
    fn round_controls_ui() -> crate::Result<()> {
        struct Panel(Controls, Work);
        impl cpui::App for Panel {
            fn ui(&mut self, ui: &mut Ui) {
                self.0
                    .round_controls(ui, &mut self.1.session.lock().unwrap(), &self.1.dict);
            }
        }
        let mut panel = Panel(Controls::default(), fixture());
        let mut ctx = cpui::Context::new(crate::palette(false));
        let mut buf = cpui::Offscreen::new(650., 220., 1.)?;
        for (r, state) in [(None, "✓自动"), (Some(3), "✓3"), (None, "✓自动")] {
            panel.1.session.lock().unwrap().lock_round(r);
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut panel);
            }
            let text = ctx
                .accessibility()
                .nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()))
                .collect::<Vec<_>>()
                .join(" ");
            println!("{text}");
            assert_eq!(text.contains("第3轮"), r.is_some());
            assert!(!text.contains("待确认"));
            for expected in [state, "自动", "撤回", "清除已选"] {
                assert!(text.contains(expected), "{text}");
            }
        }
        Ok(())
    }
    #[test]
    fn worker_band_to_bars() {
        let w = fixture();
        let wide = 2304. / 4505.;
        let mut frames = [
            (1., 4),
            (1., 4),
            (wide, 4),
            (wide, 4),
            (wide, 3),
            (wide, 3),
            (wide, 4),
            (wide, 4),
        ]
        .into_iter();
        let mut shown = vec![];
        let active = std::cell::Cell::new(true);
        let mut count = 0;
        poll(
            &mut shown,
            Reader {
                matcher: Matcher::new(w.dict.assets.iter().map(|a| (a.id, a.name.as_str()))),
                tracker: Tracker::default(),
                view: View::default(),
            },
            |cards| w.bars(cards),
            || active.get(),
            |_| {
                let (scale, n) = frames.next().unwrap();
                let lines = w
                    .dict
                    .assets
                    .iter()
                    .take(n)
                    .enumerate()
                    .map(|(i, a)| OcrLine {
                        text: a.name.clone(),
                        x: 0.48 + 0.19 * scale * (i as f32 - 1.5),
                        y: 0.44,
                        width: 0.04,
                        height: 0.03,
                    })
                    .collect();
                Ok((lines, scale))
            },
            |out, bars| {
                out.push(bars.map(|b| b.iter().map(|h| h.x).collect::<Vec<_>>()));
                true
            },
            |_| {
                count += 1;
                active.set(count < 8);
            },
        );
        assert_eq!(
            shown.iter().map(Option::is_some).collect::<Vec<_>>(),
            [false, true, false, true, false, false, false, true, false]
        );
        for (i, scale) in [(1, 1.), (3, wide), (7, wide)] {
            let bars = shown[i].as_ref().unwrap();
            assert_eq!(bars.len(), 4);
            for (j, x) in bars.iter().enumerate() {
                assert!((x - (0.5 + 0.19 * scale * (j as f32 - 1.5))).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn round_worker() {
        let mut baseline = None;
        for rate in [0.1, 99.9] {
            let w = scored_fixture(Some(rate));
            pulse(&w, 1, 1., 3, false);
            pulse(&w, 1, 3., 3, false);
            std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        let alive = std::cell::Cell::new(true);
                        let mut out = vec![];
                        let mut published = 0;
                        let mut rendered = String::new();
                        poll(
                            &mut out,
                            Reader {
                                matcher: Matcher::new(
                                    w.dict.assets.iter().map(|a| (a.id, a.name.as_str())),
                                ),
                                tracker: Tracker::default(),
                                view: View::default(),
                            },
                            |cards| w.bars(cards),
                            || alive.get(),
                            |_| {
                                Ok((
                                    ["关键暴击", "循环往复", "无限循环往复"]
                                        .into_iter()
                                        .enumerate()
                                        .map(|(i, n)| OcrLine {
                                            text: n.into(),
                                            x: 0.29 + 0.19 * i as f32,
                                            y: 0.44,
                                            width: 0.08,
                                            height: 0.03,
                                        })
                                        .collect(),
                                    1.,
                                ))
                            },
                            |out, bars| {
                                out.push(bars.map(|v| {
                                    assert_eq!(v.iter().filter(|b| b.preferred).count(), 1);
                                    v.iter().map(|b| b.text.clone()).collect::<Vec<_>>()
                                }));
                                true
                            },
                            |v| {
                                published += 1;
                                if !v.last_ids.is_empty() {
                                    let mut s = w.session.lock().unwrap();
                                    s.live = Some((Instant::now(), WIN, v.last_ids.clone()));
                                    s.remember();
                                    drop(s);
                                    let frame = w.frame(WIN, 0);
                                    assert_eq!(frame.title, "测试 · 选卡 · 第1轮");
                                    let rows = frame
                                        .rows
                                        .iter()
                                        .map(|r| r.text.as_str())
                                        .collect::<Vec<_>>()
                                        .join(" ");
                                    assert!(
                                        rows.contains("早期成长")
                                            && rows.contains("首选")
                                            && rows.contains("循环往复")
                                            && !rows.contains('%')
                                            && !rows.contains("胜率"),
                                        "{rows}"
                                    );
                                    rendered = format!("{} {rows}", frame.title);
                                    println!("{rendered}");
                                }
                                if published >= 2 {
                                    alive.set(false);
                                }
                            },
                        );
                        assert_eq!(out.len(), 3);
                        assert!(out[0].is_none() && out[2].is_none());
                        let bars = out[1].as_ref().unwrap();
                        assert_eq!(bars.len(), 3);
                        assert!(bars[2].ends_with("早期成长"));
                        assert_eq!(bars[2].contains("首选"), rate > 50.);
                        assert!(!rendered.is_empty());
                        let output = (out, rendered);
                        if let Some(previous) = baseline.as_ref() {
                            assert_ne!(&output, previous);
                        }
                        baseline = Some(output);
                    })
                    .join()
                    .unwrap()
            });
        }
    }
    #[test]
    fn round_scoring() {
        let w = scored_fixture(Some(51.2));
        let ids = [1047, 1068, 1388];
        pulse(&w, 1, 1., 3, false);
        assert!(present(&w, ids, None)[2].text.ends_with("技能急速"));
        pulse(&w, 1, 3., 3, false);
        assert!(present(&w, ids, Some(1))[2].text.ends_with("早期成长"));
        w.session.lock().unwrap().lock_round(Some(4));
        assert!(present(&w, ids, Some(4))[2].text.ends_with("成长时间短"));
        w.session.lock().unwrap().lock_round(None);
        assert!(present(&w, ids, Some(1))[2].text.ends_with("早期成长"));
        w.session.lock().unwrap().undo();
        assert!(present(&w, ids, Some(4))[2].text.ends_with("成长时间短"));
    }
    #[test]
    fn round_epochs_and_controls() {
        let w = fixture();
        let ids = [1047, 1068, 1388];
        pulse(&w, 1, 2., 11, true);
        present(&w, ids, None);
        {
            let mut s = w.session.lock().unwrap();
            s.lock_round(Some(4));
            s.inventory.set(Some(vec![3031]));
        }
        present(&w, ids, Some(4));
        w.session.lock().unwrap().lock_round(None);
        present(&w, ids, None);
        let w = fixture();
        w.session.lock().unwrap().inventory.set(Some(vec![3031]));
        pulse(&w, 2, 1., 3, false);
        pulse(&w, 2, 3., 3, false);
        present(&w, ids, Some(1));
        w.session.lock().unwrap().transition(None);
        pulse(&w, 2, 4., 3, false);
        present(&w, ids, None);
        pulse(&w, 4, 5., 3, false);
        present(&w, [1048, 1098, 1388], None);
        present(&w, ids, Some(1));
        pulse(&w, 4, 5., 3, false);
        present(&w, ids, None);
        pulse(&w, 4, 6., 3, false);
        present(&w, ids, Some(1));
        let mut s = w.session.lock().unwrap();
        assert!(s.apply(&w.dict, vec![1047], true));
        s.undo();
        assert_eq!(s.estimate(WIN, &ids), None);
    }
    #[test]
    fn joint_work_replay() -> crate::Result<()> {
        use crate::joint::tests::{add, fixture as dashboard};
        let mut app = dashboard()?;
        add(&mut app, 1, Some(true))?;
        let mut work = fixture();
        work.dict = app.dict.clone();
        work.dict.assets.retain(|x| x.icon.starts_with("augment/"));
        let mut h = app.meta.champions[0].clone();
        h.id = 1;
        h.games = 1000;
        h.augments = [11, 12, 3081]
            .map(|id| core_model::AugmentMeta {
                id,
                games: 100,
                win_rate: 55.,
                low_sample: false,
            })
            .to_vec();
        app.meta.champions = vec![h.clone()];
        work.context = metaui::tactics::Context::new(&h, &app.dict, &app.meta);
        work.context.card_stats.insert(
            12,
            "S #1 · 选取率4.06%\n+5pp · 胜率55%\n金色胜率 1/3 · 100场".into(),
        );
        work.items.insert(4646, "风暴狂涌".into());
        let cards = [12, 1047, 1068].map(|id| Choice {
            id,
            x: 0.3,
            y: 0.4,
            width: 0.1,
            height: 0.03,
        });
        {
            let mut s = work.session.lock().unwrap();
            s.transition(Some(WIN));
            assert!(s.apply(&work.dict, vec![11, 3081], true));
            s.joint = app.joint_stats(1);
            s.book = rates::Rates::default().bind("fixture-owner", "16.24", 2400, 1, 1);
            s.book
                .as_ref()
                .unwrap()
                .complete(0, [12, 1047, 1068].into(), 12);
            s.live = Some((Instant::now(), WIN, vec![12, 1047, 1068]));
        }
        let bars = work.bars(&cards);
        let hint = &bars[0].text;
        assert!(
            hint.contains("我选") && hint.contains("本地配") && hint.contains("样本少"),
            "{hint}"
        );
        assert_eq!(hint.lines().count(), 6);
        assert!(!bars[1].text.contains("本地"));
        let frame = || {
            work.frame(WIN, 1)
                .rows
                .into_iter()
                .map(|r| r.text)
                .collect::<Vec<_>>()
                .join("\n")
        };
        let picks = frame();
        assert!(
            picks.contains("1 本地·与利刃") && picks.contains("1场·样本少"),
            "{picks}"
        );
        {
            let mut s = work.session.lock().unwrap();
            let revision = s.revision;
            s.accept(
                Snapshot {
                    shop_open: true,
                    ..Default::default()
                },
                Instant::now(),
                WIN,
                revision,
            );
        }
        let shop = frame();
        assert!(
            shop.contains("ARAMKit") && shop.contains("本地") && shop.contains("风暴狂涌"),
            "{shop}"
        );
        assert!(!shop.contains("本地高胜"));
        app.automation.archive = false;
        work.session.lock().unwrap().joint = app.joint_stats(1);
        let revoked = frame();
        assert!(!revoked.contains("本地") && revoked.contains("ARAMKit"));
        assert!(!work.bars(&cards)[0].text.contains("本地"));
        if let Some(dir) = std::env::var_os("JOINT_PREVIEW") {
            std::fs::write(
                std::path::Path::new(&dir).join("work.txt"),
                format!("逐卡\n{hint}\n选卡\n{picks}\n商店\n{shop}\n撤权\n{revoked}"),
            )?;
        }
        Ok(())
    }
    #[test]
    fn confirmed_slot_drives_bars_and_shop() {
        let work = fixture();
        assert!(!work.session.lock().unwrap().board.enabled);
        assert!(work.frame(WIN, 2).rows.is_empty());
        let cards = [1047, 1068, 1388].map(|id| Choice {
            id,
            x: 0.3,
            y: 0.4,
            width: 0.1,
            height: 0.03,
        });
        let seen = |n: &str, shop_open| Snapshot {
            held: vec![n.into()],
            shop_open,
            ..Default::default()
        };
        let read = |n: &str, shop| {
            let mut s = work.session.lock().unwrap();
            let version = s.revision;
            s.accept(seen(n, shop), Instant::now(), WIN, version);
            s.board.enabled = true;
            s.board.bound = Some(WIN);
            s.slots(&work.dict, [resolve(&work.dict, n), None, None, None]);
        };
        let display = || {
            let frame = work.frame(WIN, 2);
            let text = frame
                .rows
                .into_iter()
                .map(|r| r.text)
                .collect::<Vec<_>>()
                .join(" ");
            println!("{} {text}", frame.title);
            text
        };
        {
            let mut s = work.session.lock().unwrap();
            s.current.round = Some(2);
            s.live = Some((Instant::now(), WIN, vec![1047, 1068, 1388]));
            assert!(s.current.held.is_empty());
        }
        read("珠光护手", false);
        assert!(work.bars(&cards)[0].text.ends_with("已选联动"));
        assert!(work.bars(&cards)[2].text.contains("建议重随"));
        assert!(display().contains("关键暴击 首选 · 已选联动"));
        read("珠光护手", true);
        assert!(display().contains("核心 无尽"));
        assert!(!work.frame((2, 1920, 1080), 2).title.contains("出装"));
        read("急急小子", true);
        assert!(display().contains("核心 鞋子"));
        assert!(work.bars(&cards)[1].text.ends_with("已选联动"));
        let update = |seconds, ids| {
            let mut s = work.session.lock().unwrap();
            s.inventory.focus(Some(WIN));
            s.inventory.finish(
                1,
                Instant::now(),
                Ok(league_bridge::inventory::Snapshot {
                    skills: Default::default(),
                    ids,
                    seconds,
                    level: Some(7),
                    dead: Some(true),
                }),
            );
        };
        assert!(display().contains("等待游戏前台"));
        update(1., vec![3158]);
        assert!(display().contains("已购齐"));
        update(2., vec![]);
        assert!(display().contains("核心 鞋子"));
        update(3., vec![3158]);
        assert!(display().contains("已购齐"));
        update(4., vec![3031]);
        assert!(display().contains("核心 鞋子"));
        work.session.lock().unwrap().inventory.set(Some(vec![3158]));
        assert!(display().contains("已购齐"));
        read("急急小子", false);
        assert!(!work.frame(WIN, 2).title.contains("出装"));
        read("珠光护手", false);
        let mut s = work.session.lock().unwrap();
        assert_eq!(s.history.len(), 3);
        assert_eq!(s.current.round, Some(2));
        assert!(s.last().contains("已替换"));
        s.undo();
        assert_eq!(s.current.held, [1098]);
        s.accept(seen("珠光护手", true), Instant::now(), WIN, 0);
        assert_eq!(s.current.held, [1098]);
        assert!(!s.gear(WIN));
        assert!(!s.apply(&work.dict, vec![1098, 1098], true));
        s.shop = Some((Instant::now() - Duration::from_secs(2), WIN));
        assert!(!s.gear(WIN));
        s.manual_shop = true;
        assert!(s.gear(WIN));
        assert!(Session::default().current.held.is_empty());
    }
    #[test]
    fn foreground_build_and_manual_tabs_without_shop_ocr() {
        let w = fixture();
        let mut s = w.session.lock().unwrap();
        s.transition(Some(WIN));
        assert!(s.gear(WIN));
        s.shop_tab(WIN, CARDS_TAB);
        assert!(!s.gear(WIN));
        s.shop_tab(WIN, BUILD_TAB);
        s.update_offer(Some((Instant::now(), WIN, vec![1047, 1068, 1388])));
        assert!(!s.gear(WIN));
        s.shop_tab(WIN, BUILD_TAB);
        s.update_offer(Some((Instant::now(), WIN, vec![1047, 1068, 1388])));
        assert!(s.gear(WIN));
        s.shop_tab(WIN, CARDS_TAB);
        s.shop = Some((Instant::now() - Duration::from_secs(3), WIN));
        s.update_offer(None);
        assert!(!s.gear(WIN));
    }
    #[test]
    fn shop_keeps_manual_page_and_respects_visibility() {
        use metaui::tactics::ShopPage;
        let w = fixture();
        let accept = |open| {
            let mut s = w.session.lock().unwrap();
            let revision = s.revision;
            s.accept(
                Snapshot {
                    shop_open: open,
                    ..Default::default()
                },
                Instant::now(),
                WIN,
                revision,
            );
        };
        let selected = || {
            w.frame(WIN, 1)
                .tabs
                .into_iter()
                .find(|t| t.selected && t.id < CARDS_TAB)
                .map(|t| t.label)
        };
        w.session.lock().unwrap().transition(Some(WIN));
        assert_eq!(selected(), Some("热门装备"));
        accept(true);
        assert_eq!(selected(), Some("热门装备"));
        w.session
            .lock()
            .unwrap()
            .shop_tab(WIN, ShopPage::Boots as usize);
        accept(true);
        assert_eq!(selected(), Some("鞋子"));
        w.session.lock().unwrap().shop_tab((9, 1920, 1080), 0);
        assert_eq!(selected(), Some("鞋子"));
        accept(false);
        w.session
            .lock()
            .unwrap()
            .shop_tab(WIN, ShopPage::Boots as usize);
        assert_eq!(selected(), Some("鞋子"));
        accept(true);
        assert_eq!(selected(), Some("鞋子"));
        let opts =
            serde_json::from_str(r#"{"home":"Core","visible":[true,false,false,true]}"#).unwrap();
        w.session.lock().unwrap().set_shop(opts);
        w.session
            .lock()
            .unwrap()
            .shop_tab(WIN, ShopPage::Popular as usize);
        assert_eq!(selected(), Some("核心组合"));
        assert_eq!(w.frame(WIN, 1).tabs.len(), 4);
        w.session.lock().unwrap().transition(None);
        assert_eq!(selected(), None);
    }
    #[test]
    fn batch_refreshes_gear_and_recommendation() {
        let w = fixture();
        let cards = [1047, 1068, 1388].map(|id| Choice {
            id,
            x: 0.3,
            y: 0.4,
            width: 0.1,
            height: 0.03,
        });
        let gear = || {
            w.frame(WIN, 1)
                .rows
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>()
        };
        let mut d = w.dict.clone();
        for id in 1..=3 {
            d.assets.push(core_model::Asset {
                id,
                name: format!("强化{id}"),
                ..d.assets[0].clone()
            });
        }
        {
            let mut s = w.session.lock().unwrap();
            s.board.enabled = true;
            s.board.bound = Some(WIN);
            s.manual_shop = true;
            s.slots(&d, [Some(1048), Some(1), None, None]);
        }
        assert!(gear().contains("核心 无尽") && w.bars(&cards)[0].text.ends_with("已选联动"));
        w.session
            .lock()
            .unwrap()
            .slots(&d, [Some(1098), Some(2), Some(3), None]);
        assert!(gear().contains("核心 鞋子") && w.bars(&cards)[1].text.ends_with("已选联动"));
        w.session.lock().unwrap().undo();
        assert!(gear().contains("核心 无尽") && w.bars(&cards)[0].text.ends_with("已选联动"));
    }
    #[test]
    fn atomic_batches_and_undo() {
        let mut d = fixture().dict.clone();
        for id in 1..=12 {
            d.assets.push(core_model::Asset {
                id,
                name: format!("强化{id}"),
                ..d.assets[0].clone()
            });
        }
        let mut s = Session::default();
        s.board.enabled = true;
        s.board.bound = Some(WIN);
        s.current.round = Some(2);
        s.slots(&d, [Some(1), Some(2), None, None]);
        for invalid in [
            [Some(3), None, Some(5), None],
            [Some(2), Some(1), None, None],
            [Some(3), Some(3), None, None],
            [Some(3), Some(88), None, None],
            [Some(3), Some(4), Some(1), None],
        ] {
            s.slots(&d, invalid);
            assert_eq!(s.current.held, [1, 2]);
        }
        s.slots(&d, [Some(3), Some(4), Some(5), None]);
        assert!(s.last().contains("槽3新增"));
        for batch in [[6, 7, 8, 9], [1, 2, 3, 4], [9, 10, 11, 12]] {
            s.slots(&d, batch.map(Some));
            s.slots(&d, batch.map(Some));
            assert_eq!(s.current.held, batch);
            assert_eq!(s.current.round, Some(2));
        }
        assert_eq!(s.history.len(), 5);
        assert_eq!(s.last().matches('→').count(), 4);
        s.undo();
        s.slots(&d, [9, 10, 11, 12].map(Some));
        assert_eq!(s.current.held, [1, 2, 3, 4]);
        assert!(s.apply(&d, vec![], true));
        assert_eq!(s.current.round, None);
        s.undo();
        assert_eq!(s.current.held, [1, 2, 3, 4]);
        assert_eq!(s.current.round, Some(2));
    }
    #[test]
    fn offer_requires_bound_fresh_unique_typed_evidence() {
        let mut d = fixture().dict.clone();
        for a in &mut d.assets {
            a.rarity = Some("prismatic".into())
        }
        for (id, title, tier) in [
            (12317, "潘朵拉的盒子", "prismatic"),
            (1237, "质变：黄金阶", "silver"),
            (1238, "质变：棱彩阶", "gold"),
            (1243, "质变：混沌", "prismatic"),
            (1, "甲甲", "gold"),
            (2, "乙乙", "gold"),
            (3, "丙丙", "silver"),
            (4, "丁丁", "silver"),
        ] {
            d.assets.push(core_model::Asset {
                id,
                name: title.into(),
                rarity: Some(tier.into()),
                ..d.assets[0].clone()
            });
        }
        let cards = [12317, 1047, 1068];
        let orig = [1, 2];
        let after = [1048, 1098, 1388];
        assert!(possible(&d, &orig, &after, &cards).is_some());
        for bad in [[1, 1098, 1388], [1048, 1098, 3], [1047, 1098, 1388]] {
            assert!(possible(&d, &orig, &bad, &cards).is_none());
        }
        assert!(possible(&d, &orig, &after, &[1243, 1047, 1068]).is_none());
        assert!(possible(&d, &[1047], &[1047, 1], &[1237, 3, 4]).is_some());
        assert!(possible(&d, &[1047], &[1047, 1048], &[1238, 1, 2]).is_some());
        assert!(possible(&d, &[1047], &[1047, 1], &[1238, 1, 2]).is_none());
        let mut s = Session::default();
        s.board.enabled = true;
        s.board.bound = Some(WIN);
        s.slots(&d, [Some(1), Some(2), None, None]);
        s.live = Some((
            Instant::now() - Duration::from_secs(12),
            WIN,
            cards.to_vec(),
        ));
        s.remember();
        assert!(s.board.offer.is_none());
        s.live = Some((Instant::now(), WIN, cards.to_vec()));
        s.remember();
        s.slots(&d, [Some(1048), Some(1098), Some(1388), None]);
        assert!(s.last().contains("可能是潘朵拉"));
        assert!(s.board.offer.is_none());
        s.history.last_mut().unwrap().cause = "更正";
        assert!(s.last().contains("手动标记·更正") && !s.last().contains("可能"));
        d.assets[0].rarity = None;
        assert!(possible(&d, &orig, &after, &cards).is_none());
        d.assets[0].rarity = Some("prismatic".into());
        d.assets[0].name = "潘朵拉的盒子".into();
        assert!(possible(&d, &orig, &after, &cards).is_none());
    }
    #[test]
    fn tab_lifecycle() {
        let d = fixture().dict.clone();
        let mut s = Session::default();
        s.accept(
            Snapshot {
                held: vec!["珠光护手".into()],
                ..Default::default()
            },
            Instant::now(),
            WIN,
            0,
        );
        assert!(s.current.held.is_empty());
        s.board.enabled = true;
        s.board.armed = true;
        assert!(!s.board.focus(None));
        assert!(s.board.armed);
        assert!(s.board.focus(Some(WIN)));
        assert!(s.board.tracker.active());
        s.slots(&d, [Some(1047), None, Some(1048), None]);
        assert!(s.current.held.is_empty());
        s.slots(&d, [1047, 1068, 1048, 1098].map(Some));
        assert_eq!(s.current.held.len(), 4);
        s.slots(&d, [Some(1388), None, None, None]);
        assert_eq!(s.current.held, [1047, 1068, 1048, 1098]);
        s.current.round = Some(4);
        s.slots(&d, [1388, 1068, 1048, 1098].map(Some));
        s.slots(&d, [1047, 1068, 1048, 1098].map(Some));
        assert_eq!(s.history.iter().filter(|c| c.swap).count(), 2);
        assert_eq!(s.current.round, Some(4));
        assert!(!s.board.focus(None));
        assert!(s.board.baseline.is_none() && s.board.offer.is_none());
        assert_eq!(
            s.board.tracker.phase(),
            overlay_ocr::scoreboard::Phase::Waiting
        );
        assert!(s.board.focus(Some(WIN)));
        assert!(!s.board.focus(Some((2, WIN.1, WIN.2))));
        assert!(!s.board.focus(Some(WIN)));
        assert!(!s.board.tracker.active());
        assert!(s.apply(&d, vec![1388, 1068, 1048, 1098], true));
        s.slots(&d, [1047, 1068, 1048, 1098].map(Some));
        assert_eq!(s.current.held[0], 1388);
    }
    #[test]
    fn resume_invalidates_transient_evidence() {
        let mut s = Session::default();
        s.transition(Some(WIN));
        let version = s.revision;
        let at = Instant::now();
        s.live = Some((at, WIN, vec![1, 2, 3]));
        s.shop = Some((at, WIN));
        s.board.enabled = true;
        s.board.armed = true;
        assert!(s.board.focus(Some(WIN)));
        s.board.baseline = Some(at);
        s.board.offer = Some((at, vec![1, 2, 3]));
        s.transition(None);
        for _ in 0..50 {
            assert!(!s.board.focus(None));
        }
        assert!(s.live.is_none() && s.shop.is_none());
        assert!(s.board.baseline.is_none() && s.board.offer.is_none());
        s.transition(Some(WIN));
        assert_ne!(s.revision, version);
        assert!(s.board.focus(Some(WIN)));
        assert!(!s.board.focus(Some((WIN.0, 1280, 720))));
        assert!(!s.board.tracker.active());
    }
    #[test]
    fn ambiguous_names_and_layout() {
        let mut w = fixture();
        w.dict.assets[1].name = "关键暴击".into();
        assert_eq!(resolve(&w.dict, "关键暴击"), None);
        assert_eq!(resolve(&w.dict, "1047"), Some(1047));
        let mut l = Layout::default();
        l.header = parse_crop("-155 80 310 36").unwrap();
        assert_eq!(reserved(&l, WIN)[2].y, 78);
        assert!(parse_crop("0 0 1920 1080").is_none());
    }
    #[test]
    fn archmage_live() -> crate::Result<()> {
        use serde_json::json;
        let mut d = fixture().dict.clone();
        for (id, name) in [(2087, "大法师"), (2088, "小法师")] {
            d.assets.push(core_model::Asset {
                id,
                name: name.into(),
                ..d.assets[0].clone()
            });
        }
        let rows=(0..10).map(|i|json!({"riotId":format!("旅人#{i}"),"isBot":false,"championName":"艾希","level":16,"items":[]})).collect::<Vec<_>>();
        let sample = |seconds: f64, hero: &str| {
            let v = json!({"activePlayer":{"riotId":"旅人#1","level":16,"championStats":{"abilityHaste":200.0},"abilities":{"Q":{"abilityLevel":0},"W":{"abilityLevel":5},"E":{"abilityLevel":4},"R":{"abilityLevel":3}}},"gameData":{"gameTime":seconds},"allPlayers":rows});
            league_bridge::inventory::parse(&v, "旅人#1", &[hero])
        };
        struct Panel(Session, i64);
        impl cpui::App for Panel {
            fn ui(&mut self, ui: &mut Ui) {
                ui.scroll()
                    .both_axes()
                    .w_fill()
                    .max_h(320)
                    .gap(6)
                    .children(|ui| self.0.mage_panel(ui, self.1));
            }
        }
        let mut panel = Panel(Session::default(), 22);
        let mut ctx = cpui::Context::new(crate::palette(true));
        let mut buf = cpui::Offscreen::new(1080., 640., 1.)?;
        macro_rules! labels {
            () => {{
                for _ in 0..5 {
                    ctx.frame(&mut buf, &mut panel);
                }
                ctx.accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>()
                    .join(" ")
            }};
        }
        macro_rules! click {
            ($label:expr) => {{
                let b = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label().or(n.value()) == Some($label))
                    .and_then(|(_, n)| n.bounds())
                    .expect($label);
                ctx.input.pointer =
                    Some((((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut panel);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut panel);
                ctx.input.down = false;
                ctx.input.released = true;
                labels!()
            }};
        }
        let s = &mut panel.0;
        s.transition(Some(WIN));
        s.live = Some((Instant::now(), WIN, vec![2087, 1047, 1048]));
        assert!(!labels!().contains("大法师"));
        let s = &mut panel.0;
        s.inventory.set(Some(vec![3158]));
        s.inventory.finish(2, Instant::now(), sample(132.5, "艾希"));
        assert!(s.inventory.current_skills(WIN).is_some());
        s.inventory.focus(None);
        assert!(s.inventory.current_skills(WIN).is_none());
        s.transition(None);
        assert!(!labels!().contains("大法师"));
        assert!(panel.0.apply(&d, vec![2088], true));
        assert!(!labels!().contains("大法师"));
        assert!(panel.0.apply(&d, vec![2087], true));
        let text = labels!();
        for part in [
            "游戏 2:12",
            "16 级",
            "普通急速 200",
            "ER",
            "还差 34 通用急速",
            "Q 未学习",
            "QW",
            "QE",
            "QR",
            "WE",
            "WR",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(click!("试算").contains("恢复本局自动"));
        ctx.input.pointer = Some((340., 180.));
        ctx.input.scroll = 1200.;
        let _ = labels!();
        assert!(ctx.accessibility().nodes.iter().any(|(_, n)| {
            n.label()
                .or(n.value())
                .is_some_and(|v| v.starts_with("R  "))
                && n.bounds().is_some_and(|b| b.y0 >= 0. && b.y1 <= 320.)
        }));
        ctx.input.scroll = -1200.;
        let _ = labels!();
        assert!(click!("恢复本局自动").contains("普通急速 200"));
        assert!(click!("ER  +").contains("返还 18 秒"));
        if let Some(dir) = std::env::var_os("FRAME_DIR") {
            let mut p = b"P6\n1080 640\n255\n".to_vec();
            p.extend(
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|v| [(v >> 16) as u8, (v >> 8) as u8, *v as u8]),
            );
            std::fs::write(std::path::PathBuf::from(dir).join("live-1080x640.ppm"), p)?;
        }
        assert!(click!("+34").contains("双向可刷新"));
        assert!(click!("恢复本局自动").contains("还差 34"));
        assert!(click!("+34").contains("双向可刷新"));
        panel.0.undo();
        assert!(!labels!().contains("大法师"));
        let s = &mut panel.0;
        s.inventory.finish(3, Instant::now(), sample(133., "艾希"));
        assert!(s.inventory.review.is_none());
        s.board.enabled = true;
        s.board.bound = Some(WIN);
        s.paused = false;
        s.slots(&d, [Some(2087), None, None, None]);
        assert_eq!(s.current.mage, Some(2087));
        assert!(!labels!().contains("恢复本局自动"));
        let s = &mut panel.0;
        s.inventory.focus(Some(WIN));
        s.inventory.finish(5, Instant::now(), sample(134., "艾希"));
        assert!(s.inventory.review.is_some());
        s.inventory.finish(5, Instant::now(), sample(135., "安妮"));
        assert!(s.inventory.review.is_none());
        assert!(s.inventory.level.is_none());
        assert!(labels!().contains("切回游戏重试"));
        let s = &mut panel.0;
        s.inventory.finish(6, Instant::now(), sample(136., "艾希"));
        assert!(s.inventory.review.is_some());
        s.inventory.finish(6, Instant::now(), sample(1., "艾希"));
        assert!(s.inventory.review.is_none());
        s.close();
        panel = Panel(Session::default(), 1);
        let rows=(0..10).map(|i|json!({"riotId":format!("旅人#{i}"),"isBot":false,"championName":"安妮","level":16,"items":[]})).collect::<Vec<_>>();
        let sample = |seconds: f64, hero: &str| {
            let v = json!({"activePlayer":{"riotId":"旅人#1","level":16,"championStats":{"abilityHaste":42.123456789},"abilities":{"Q":{"abilityLevel":5},"W":{"abilityLevel":3},"E":{"abilityLevel":4},"R":{"abilityLevel":3}}},"gameData":{"gameTime":seconds},"allPlayers":rows});
            league_bridge::inventory::parse(&v, "旅人#1", &[hero])
        };
        let s = &mut panel.0;
        s.transition(Some(WIN));
        s.live = Some((Instant::now(), WIN, vec![2087, 1047, 1048]));
        assert!(!labels!().contains("大法师"));
        let s = &mut panel.0;
        s.inventory.set(Some(vec![3158]));
        s.inventory.finish(2, Instant::now(), sample(132.5, "安妮"));
        assert!(s.inventory.current_skills(WIN).is_some());
        s.inventory.focus(None);
        assert!(s.inventory.current_skills(WIN).is_none());
        s.transition(None);
        assert!(!labels!().contains("大法师"));
        assert!(panel.0.apply(&d, vec![2088], true));
        assert!(!labels!().contains("大法师"));
        assert!(panel.0.apply(&d, vec![2087], true));
        let text = labels!();

        assert!(text.contains("黑暗之女") && !text.contains("寒冰射手"));
        assert_eq!(text.matches("还差 ").count(), 6, "{text}");
        assert!(crate::archmage::closest(1, panel.0.inventory.review.unwrap().1).is_some());
        assert!(click!("试算").contains("恢复本局自动"));
        panel.0.transition(Some(WIN));
        let mut next = sample(145., "安妮").unwrap();
        next.skills.haste = Some(0.);
        next.skills.ranks[2] = Some(5);
        panel.0.inventory.finish(4, Instant::now(), Ok(next));
        assert!(labels!().contains("42.123457"));
        assert_eq!(panel.0.inventory.review.unwrap().1.ranks[2], Some(5));
        let text = click!("恢复本局自动");
        assert!(
            text.contains("游戏 2:25")
                && text.contains("普通急速 0")
                && !text.contains("42.123457")
        );
        assert!(panel.0.apply(&d, vec![1047], true));
        assert!(!panel.0.has_mage() && panel.0.inventory.review.is_none());
        panel.0.undo();
        assert!(panel.0.has_mage() && panel.0.inventory.review.is_none());
        let mut duplicate = d.assets.iter().find(|a| a.id == 2087).unwrap().clone();
        duplicate.id = 9919;
        d.assets.push(duplicate);
        assert_eq!(resolve(&d, "大法师"), None);
        let s = &mut panel.0;
        s.close();
        d.assets.pop();
        assert!(s.current.mage.is_none());
        d.assets.iter_mut().find(|a| a.id == 2087).unwrap().id = 9999;
        assert!(s.apply(&d, vec![9999], true));
        assert_eq!(s.current.mage, Some(9999));
        Ok(())
    }
}
