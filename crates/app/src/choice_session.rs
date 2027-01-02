const CARDS_TAB: usize = 100;
const BUILD_TAB: usize = 101;
use super::*;
use overlay_ocr::companion::{Frame, Hud, Mode, Row, Tone};
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "choice_inventory.rs"]
mod inventory;
#[path = "augment_search.rs"]
mod search;
use search::Quality;
#[path = "choice_pick.rs"]
pub(crate) mod pick;
include!("choice_track.rs");
#[path = "choice_rates.rs"]
pub(super) mod rates;
#[path = "choice_round.rs"]
mod rounds;
type Window = (usize, i32, i32);
#[derive(Clone, Copy)]
pub(super) enum Focus {
    Game(Window),
    TransientNull,
    OtherWindow,
}

impl Focus {
    pub(super) fn window(self) -> Option<Window> {
        if let Self::Game(win) = self { Some(win) } else { None }
    }
}

pub(super) fn foreground(screen: &Screen) -> Option<Window> {
    focus(screen).window()
}

#[cfg(windows)]
pub(super) fn focus(screen: &Screen) -> Focus {
    let Some(win) = overlay_ocr::foreground_target() else {
        return Focus::TransientNull;
    };
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetClientRect(hwnd: isize, rect: *mut i32) -> i32;
        fn SetThreadDpiAwarenessContext(value: isize) -> isize;
    }
    // Match the physical client coordinates used by both capture and Hud.
    unsafe {
        let old = SetThreadDpiAwarenessContext(-4);
        if old == 0 {
            return Focus::OtherWindow;
        }
        let mut r = [0; 4];
        let valid = win != 0
            && overlay_ocr::game_active(screen, win as usize)
            && GetClientRect(win, r.as_mut_ptr()) != 0
            && r[2] > 0
            && r[3] > 0
            && overlay_ocr::game_foreground() == win;
        SetThreadDpiAwarenessContext(old);
        if valid { Focus::Game((win as usize, r[2], r[3])) } else { Focus::OtherWindow }
    }
}
#[cfg(not(windows))]
pub(super) fn focus(_: &Screen) -> Focus {
    Focus::TransientNull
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
    transform_pending: bool,
    mage: Option<i64>,
    held: Vec<i64>,
    round: Option<u8>,
}
struct Change {
    event_start: usize,
    before: Progress,
    detail: String,
    cause: &'static str,
    swap: bool,
    hint: Option<String>,
    markable: bool,
}
struct Editor {
    slot: usize,
    original: Option<i64>,
    tier: Quality,
    query: String,
}
use overlay_ocr::companion::{
    AugmentRarity, GameHudView, HudAugmentSlot, HudSearchCandidate, HudSearchPanel, HudTabKind,
};
const MAX_HELD: usize = 12;
static SLOT_LABELS: std::sync::LazyLock<[String; MAX_HELD]> =
    std::sync::LazyLock::new(|| std::array::from_fn(|i| format!("槽{}", i + 1)));
const SLOT: usize = 200;
const FILTER: usize = SLOT + MAX_HELD;
const DELETE: usize = 220;
const BACK: usize = 221;
#[derive(Default)]
pub(super) struct Session {
    journal: Option<Journal>,
    hud_thread: Option<std::thread::Thread>,
    shop_open: bool,
    shop_pending: bool,
    expanded: bool,
    active_tab: HudTabKind,
    index: search::Index,
    editor: Option<Editor>,
    editor_blur_since: Option<Instant>,

    mark: Option<pick::Mark>,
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
    manual_tab: Option<bool>,
    shop_options: loadout::Options,
    selected_tab: Option<metaui::tactics::ShopPage>,
    inventory: inventory::Inventory,
    recall: Option<(Window, Vec<i64>, Vec<String>)>,
    pub(super) live: Option<(Instant, Window, Vec<i64>)>,
}
impl Session {
    pub(super) fn wake_hud(&self) {
        if let Some(thread) = &self.hud_thread {
            thread.unpark();
        }
    }
    pub(super) fn observe_band(
        &mut self,
        shop: Option<bool>,
        lines: Result<(Vec<OcrLine>, f32), String>,
        exact: bool,
    ) -> Result<(Vec<OcrLine>, f32, bool), String> {
        self.observe_shop(shop);
        lines.map(|(lines, scale)| (lines, scale, exact))
    }
    pub(super) fn observe_shop(&mut self, open: Option<bool>) {
        let Some(open) = open else {
            self.shop_pending = false;
            return;
        };
        if self.shop_open == open {
            self.shop_pending = false
        } else if self.shop_pending {
            self.shop_pending = false;
            self.shop_open = open;
            if self.editor.is_none() {
                self.expanded = open;
                if open {
                    Hud::unfold(Mode::Game);
                    self.active_tab = HudTabKind::General;
                    self.manual_tab = None;
                    self.selected_tab = None;
                }
            }
            self.wake_hud();
        } else {
            self.shop_pending = true
        }
    }
    fn normalize_tab(&mut self) {
        if !self.has_mage() && self.active_tab == HudTabKind::Archmage {
            self.active_tab = HudTabKind::General
        }
    }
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
        self.mark = None;
        self.editor = None;
        self.history.push(Change {
            event_start: self.journal.as_ref().map_or(0, |j| j.track.events.len()),
            markable,
            before: std::mem::replace(&mut self.current, next),
            detail,
            cause: "",
            hint: None,
            swap,
        });

        self.normalize_tab();
        self.wake_hud();
        if manual {
            self.pause()
        }
    }
    fn pause(&mut self) {
        self.mark = None;
        self.revision += 1;
        self.rollback = None;
        self.provisional = None;
        self.clicks = Default::default();

        self.live = None
    }
    fn undo(&mut self) {
        self.editor = None;
        self.mark = None;
        if let Some(c) = self.history.pop() {
            let changed = self.current.held != c.before.held;
            if self.current.mage != c.before.mage {
                self.inventory.revoke();
            }
            if let Some(book) = &self.book {
                book.correct(&self.current.held, &c.before.held);
            }
            self.rollback_track(c.event_start);
            self.current = c.before;
            self.normalize_tab();
            if changed {
                self.auto.discard_offer();
                self.pause()
            } else {
                self.revision += 1;
                self.live = None;
            }
        }
    }
    fn remove_slot(&mut self, d: &MetaSnapshot, i: usize) {
        let mut held = self.current.held.clone();
        if i < held.len() {
            held.remove(i);
            self.apply(d, held, true);
        }
    }
    pub(super) fn prepare_search(&mut self, d: &MetaSnapshot, h: &ChampionMeta) {
        self.index = search::Index::new(d, h);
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
        if held.len() > MAX_HELD
            || held == *old
            || held
                .iter()
                .enumerate()
                .any(|(i, id)| held[..i].contains(id) || resolve(d, &id.to_string()) != Some(*id))
        {
            return false;
        }
        // A retained ID must stay in its original slot. Never infer a move.
        if !manual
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
        let detail = if held.len() + 1 == old.len() && !held.is_empty() {
            format!(
                "删除 {}",
                name(d, *old.iter().find(|id| !held.contains(id)).unwrap())
            )
        } else if held.is_empty() {
            "清空已选".into()
        } else {
            parts.join(" · ")
        };
        let verified = clicked && self.window.and_then(|w| self.inventory.signal(w)).is_some();
        if manual || !pick::transformed(d, old, &held) {
            let seen = self.auto.acquire(&held, old, manual || !verified);
            if let Some(book) = &self.book {
                book.correct(old, &held);
                if clicked && let Some((picked, seen)) = seen {
                    book.complete(old.len(), seen, picked);
                }
            }
        }
        if !clicked {
            if self.current.transform_pending && old.last().is_some_and(|id| !held.contains(id)) {
                self.provisional = None;
            }
            self.rollback = None;
            self.clicks = Default::default();
        }
        let transform_pending = held.last().is_some_and(|&id| pick::kind(d, id).is_some());
        let round = self.current.round;
        let mage = resolve(d, "大法师").filter(|id| held.contains(id));
        self.change(
            Progress {
                transform_pending,
                held,
                round,
                mage,
            },
            detail,
            swap,
            manual,
        );
        self.record_change(d, manual, clicked);
        true
    }
    pub(super) fn update_offer(&mut self, next: Option<(Instant, Window, Vec<i64>)>) {
        if let Some((_, win, ids)) = &next
            && self.ids(*win) != ids
        {
            self.manual_tab = None;
        }
        if self.live.as_ref().map(|(_, w, ids)| (w, ids))
            != next.as_ref().map(|(_, w, ids)| (w, ids))
        {
            self.wake_hud();
        }
        self.live = next;
    }
    pub(super) fn set_shop(&mut self, options: loadout::Options) {
        self.shop_options = options;
        self.selected_tab = None;
    }
    fn drain_editor_events(
        &mut self,
        d: &MetaSnapshot,
        win: Window,
        mut poll: impl FnMut() -> Option<overlay_ocr::companion::Event>,
        valid: impl Fn() -> bool,
    ) {
        while self.window == Some(win) {
            let Some(event) = poll() else { break };
            if !valid() { break; }
            self.edit_event(d, win, event);
        }
    }

    fn edit_event(&mut self, d: &MetaSnapshot, win: Window, event: overlay_ocr::companion::Event) {
        use overlay_ocr::companion::Event::*;
        if self.window != Some(win) {
            return;
        }
        let held = &self.current.held;
        let event = match event {
            SetRound(value) => {
                if value != Some(0) {
                    self.lock_round(value);
                }
                return;
            }
            ToggleExpand => {
                self.expanded = !self.expanded;
                return;
            }
            SelectHudTab(tab) => {
                self.active_tab = tab;
                self.normalize_tab();
                return;
            }
            RemoveSlot(slot) if slot < held.len() => {
                self.remove_slot(d, slot);
                return;
            }
            OpenSlot(i) if i < held.len() => {
                self.editor = None;
                Tab(SLOT + i)
            }
            OpenAddSlot if held.len() < MAX_HELD => {
                self.editor = None;
                Tab(SLOT + held.len())
            }
            SearchBack => Tab(BACK),
            SearchPick(id) => Replace(id),
            SearchTier(i) if i < Quality::OPTIONS.len() => Tab(FILTER + i),
            other => other,
        };
        if let Some(mut e) = self.editor.take() {
            if e.slot >= MAX_HELD || e.slot > held.len() || held.get(e.slot).copied() != e.original {
                return;
            }
            match event {
                Tab(BACK) | SearchKey(27) => return,
                Tab(DELETE) => {
                    self.remove_slot(d, e.slot);
                    return;
                }
                Tab(i) if (FILTER..FILTER + 4).contains(&i) => {
                    e.tier = Quality::OPTIONS[i - FILTER].0;
                }
                SearchChar(ch) if !ch.is_control() => e.query.push(ch.to_ascii_lowercase()),
                SearchKey(8) => {
                    e.query.pop();
                }
                SearchKey(k) if k.is_ascii_alphanumeric() => {
                    e.query.push((k as char).to_ascii_lowercase())
                }
                Replace(_) | SearchKey(13) => {
                    let results = self.index.results(&e.query, e.tier, held, Some(e.slot));
                    let chosen = match event {
                        Replace(id) => Some(id),
                        _ => results.first().copied(),
                    };
                    if let Some(id) = chosen.filter(|id| results.contains(id)) {
                        let mut next = held.clone();
                        if e.slot == next.len() {
                            next.push(id)
                        } else {
                            next[e.slot] = id
                        }
                        if self.apply(d, next, true) {
                            return;
                        }
                    }
                }
                _ => {}
            }
            self.editor = Some(e);
        } else if let Tab(i) = event {
            if (SLOT..SLOT + MAX_HELD).contains(&i) && i - SLOT <= held.len() {
                let slot = i - SLOT;
                let original = held.get(slot).copied();
                self.editor_blur_since = None;
                self.editor = Some(Editor {
                    slot,
                    original,
                    tier: original.map_or(Quality::All, |id| self.index.target(id)),
                    query: String::new(),
                });
            } else {
                self.shop_tab(win, i);
            }
        }
    }
    fn edit_frame(&self, d: &MetaSnapshot, e: &Editor, context: u64) -> Frame {
        use overlay_ocr::companion::Tab;
        let results = self
            .index
            .results(&e.query, e.tier, &self.current.held, Some(e.slot));
        let mut tabs = Quality::OPTIONS
            .into_iter()
            .enumerate()
            .map(|(i, (t, label))| Tab {
                id: FILTER + i,
                label,
                selected: e.tier == t,
            })
            .collect::<Vec<_>>();
        if e.original.is_some() {
            tabs.push(Tab {
                id: DELETE,
                label: "删除",
                selected: false,
            });
        }
        tabs.push(Tab {
            id: BACK,
            label: "返回",
            selected: false,
        });
        let mut rows = results
            .iter()
            .enumerate()
            .map(|(i, &id)| Row {
                text: format!("{}  {}", i + 1, name(d, id)),
                tone: Tone::Normal,
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            rows.push(Row {
                text: "无匹配".into(),
                tone: Tone::Reference,
            });
        }
        Frame {
            mode: Mode::Game,
            context,
            tabs,
            rows,
            search_results: Some(results),
            title: format!(
                "槽{} · {}",
                e.slot + 1,
                if e.query.is_empty() {
                    "拼音搜索"
                } else {
                    &e.query
                }
            ),
            ..Default::default()
        }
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
    fn gear(&self, win: Window) -> bool {
        self.manual_tab
            .unwrap_or_else(|| self.window == Some(win) && self.ids(win).is_empty())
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
            self.auto.discard_offer();
            return;
        }
        let round = self.estimate(*w, ids);
        if round.is_some() && self.current.transform_pending && self.provisional == Some(*w) {
            self.current.transform_pending = false;
            self.provisional = None;
            self.rollback = None;
            self.mark = None;
        }
        self.auto.observe(*t, ids, round);
    }
    fn last(&self) -> String {
        self.history
            .last()
            .filter(|c| c.before.held != self.current.held)
            .map(|c| format!("{} {}", c.label(), c.detail))
            .unwrap_or_default()
    }
}
const HEARTBEAT_MS: u64 = 240;

fn wait_for_hud(start: Instant) {
    std::thread::park_timeout(Duration::from_millis(HEARTBEAT_MS).saturating_sub(start.elapsed()));
}
impl Work {
    pub(super) fn bars(&self, cards: &[Choice]) -> Vec<Hint> {
        let ids = cards.iter().map(|c| c.id).collect::<Vec<_>>();
        let s = self.session.lock().unwrap();
        let selected = s.mark.as_ref().map(|m| m.id);
        let result = s.advice(&self.context, &ids);
        let progress = s.progress(s.window, &ids);
        let round = progress.round;
        let joint = s.joint.clone();
        let rates = ids
            .iter().filter(|&&id| id > 0)
            .map(|&id| s.book.as_ref().and_then(|book| book.label(id)))
            .collect::<Vec<_>>();
        drop(s);
        let mut bars = Self::format_bars(cards, result, &self.context, round);
        for (bar, rate) in bars.iter_mut().zip(rates) {
            let id = bar.id;
            bar.selected = selected == Some(id);
            if let Some((_, line)) = self.context.pair_hint(&progress.held, id, &joint) {
                bar.text.push('\n');
                bar.text.push_str(&line);
            }
            if let Some(rate) = rate {
                bar.text.push('\n');
                bar.text.push_str(&rate);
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
            .filter(|(c, _)| c.id > 0)
            .map(|(c, p)| Hint {
                id: c.id,
                selected: false,
                x: c.x + c.width / 2.,
                y: bottom,
                preferred: p.rank == 1,
                text: {
                    let stats = ctx.card_stats.get(&c.id);
                    let mut text = p.ranked_caption(stats.is_none());
                    if let Some(n) = round
                        && let Some(line) = ctx.stage_line(n, c.id)
                    {
                        text.push('\n');
                        text.push_str(&line);
                    }
                    if let Some(stats) = stats {
                        text.push('\n');
                        text.push_str(&stats.overall);
                    }
                    text
                },
            })
            .collect()
    }
    pub(super) fn heartbeat(&self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let context = NEXT.fetch_add(1, Ordering::Relaxed);
        let hud = Hud::default();
        let listener = std::thread::current();
        #[cfg(windows)]
        hud.wake_on_event(listener.clone());
        self.session.lock().unwrap().hud_thread = Some(listener);
        let mut poll = inventory::Poll::default();
        let screen = Screen::new();
        while self.valid() {
            let start = Instant::now();
            let observed = focus(&screen);
            let window = observed.window();
            poll.tick(&self.job, &self.title, window, &self.dict);
            let target = {
                let mut s = self.session.lock().unwrap();
                s.observe_focus(observed);
                if window.is_none() {
                    s.validate_window();
                }
                s.window
            };
            if let Some(win) = target {
                self.session.lock().unwrap().drain_editor_events(
                    &self.dict, win, || hud.poll(), || self.valid(),
                );
                if window.is_none() {
                    wait_for_hud(start);
                    continue;
                }
                let frame = self.frame(win, context);
                if (frame.game_hud.is_some() || !frame.rows.is_empty() || !frame.tabs.is_empty())
                    && self.valid()
                    && self.session.lock().unwrap().window == Some(win)
                {
                    hud.update_sized(frame, (win.1, win.2))
                } else {
                    hud.clear();
                }
            } else {
                hud.clear();
                while hud.poll().is_some() {}
            }
            wait_for_hud(start)
        }
        hud.clear();
        let mut s = self.session.lock().unwrap();
        s.close();
    }
    fn frame(&self, win: Window, context: u64) -> Frame {
        let s = self.session.lock().unwrap();
        let editing = s
            .editor
            .as_ref()
            .map(|e| s.edit_frame(&self.dict, e, context));
        let gear = s.gear(win);
        let shop_page = gear.then_some(s.selected_tab.unwrap_or(s.shop_options.home));
        let ids = s.ids(win).to_vec();
        let p = s.progress(Some(win), &ids);
        let joint = s.joint.clone();
        let (ids_owned, inventory_status) = s.inventory.view(Some(win));
        let owned = ids_owned.map(|v| v.to_vec());
        let last = s.last();
        let skills = p.mage.and_then(|_| s.inventory.current_skills(win));
        let mut f = Frame {
            mode: Mode::Game,
            context,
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
                for (i, label) in SLOT_LABELS.iter().enumerate().take(p.held.len()) {
                    tabs.push(Tab {
                        id: SLOT + i,
                        label,
                        selected: false,
                    });
                }
                if p.held.len() < MAX_HELD {
                    tabs.push(Tab {
                        id: SLOT + p.held.len(),
                        label: "+",
                        selected: false,
                    });
                }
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
            ..Default::default()
        };
        let rarity = |id| match self
            .dict
            .assets
            .iter()
            .find(|a| a.id == id && a.icon.starts_with("augment/"))
            .and_then(|a| a.rarity.as_deref())
        {
            Some("silver" | "白银") => AugmentRarity::Silver,
            Some("gold" | "黄金") => AugmentRarity::Gold,
            Some("prismatic" | "棱彩") => AugmentRarity::Prismatic,
            _ => AugmentRarity::Unknown,
        };
        let search = s
            .editor
            .as_ref()
            .zip(editing.as_ref())
            .map(|(e, frame)| HudSearchPanel {
                slot: e.slot,
                editing_existing: e.original.is_some(),
                locked_tier: false,
                active_tier: e.tier as usize,
                query: e.query.clone(),
                candidates: frame
                    .search_results
                    .iter()
                    .flatten()
                    .map(|&id| HudSearchCandidate {
                        id,
                        name: name(&self.dict, id),
                        rarity: rarity(id),
                        tier_rank: self
                            .context
                            .card_stats
                            .get(&id)
                            .map(|v| v.tier_rank.clone())
                            .unwrap_or_default(),
                        subtitle: self
                            .context
                            .card_stats
                            .get(&id)
                            .map(|v| v.subtitle.clone())
                            .unwrap_or_default(),
                        icon: self.icons.get("augment", id),
                    })
                    .collect(),
            });
        let mut view = GameHudView {
            round_label: p.round.map_or_else(|| "自动".into(), rounds::round_label),
            round_manual: s.current.round,
            round_max: self.context.round_max(),
            hero_name: self.title.clone(),
            hero_icon: self.icons.get("champion", self.context.hero_id()),
            expanded: s.expanded || search.is_some(),
            shop_open: s.shop_open,
            active_tab: s.active_tab,
            show_archmage_tab: p.mage.is_some(),
            search,
            status_pill: if s.shop_open {
                Some(("商店已开".into(), 1))
            } else if !ids.is_empty() {
                Some(("选卡中".into(), 2))
            } else {
                p.mage.map(|_| ("大法师生效".into(), 3))
            },
            ..Default::default()
        };
        drop(s);
        view.held = p
            .held
            .iter()
            .enumerate()
            .map(|(slot, &id)| HudAugmentSlot {
                slot,
                id,
                name: name(&self.dict, id),
                rarity: rarity(id),
                icon: self.icons.get("augment", id),
            })
            .collect();
        view.archmage = p
            .mage
            .and_then(|_| crate::archmage::hud_summary(self.context.hero_id(), skills));
        self.context.hud_loadout(
            &mut view,
            owned.as_deref().unwrap_or_default(),
            &joint,
            &self.items,
            &self.icons,
        );
        view.pick_banner = ids
            .iter()
            .filter_map(|&id| {
                let (priority, line) = self.context.pair_hint(&p.held, id, &joint)?;
                Some((priority, format!("{} · {line}", name(&self.dict, id))))
            })
            .min_by_key(|x| x.0)
            .map(|x| x.1);
        if let Some(mut editor) = editing {
            editor.game_hud = Some(view);
            return editor;
        }
        let a = self
            .context
            .advise_page(&ids, &p.held, p.round, owned.as_deref(), shop_page);
        if view.pick_banner.is_none() {
            view.pick_banner = a.picks.iter()
                .find(|pick| pick.rank == 1 && pick.label == "已选联动")
                .map(|pick| format!("{} · 已选联动", name(&self.dict, pick.id)));
        }
        f.game_hud = Some(view);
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
    tier: Quality,
    page: usize,
    message: String,
    pub(super) show: bool,
    items: String,
    history: bool,
}
impl Controls {
    fn round_controls(&mut self, ui: &mut Ui, s: &mut Session, d: &MetaSnapshot) {
        let r = s.window.and_then(|w| s.estimate(w, s.ids(w)));
        if let Some(n) = s.current.round.or(r) {
            ui.text(rounds::round_label(n)).muted();
        }
        ui.row().gap(5).children(|ui| {
            ui.text("选卡轮次");
            for r in 0..=8 {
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

    pub(super) fn panel(&mut self, ui: &mut Ui, job: &Arc<Job>, d: &MetaSnapshot, last: &[i64]) {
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
        });
        ui.row().items_center().gap(12).children(|ui| {
            if !s.current.held.is_empty() {
                for (i, &id) in s.current.held.iter().enumerate() {
                    if ui.button(format!("{} {}", i + 1, name(d, id))).clicked() {
                        self.slot = Some(i);
                        self.tier = s.index.target(id);
                        self.draft.clear();
                        self.page = 0;
                        self.show = true;
                        self.message.clear();
                    }
                }
            }
            let last = s.last();
            if !last.is_empty() {
                ui.text(last).muted();
            }
        });
        if !self.show {
            s.mage_panel(ui, job.lease.hero());
        }
        if !self.show {
            return;
        }
        self.round_controls(ui, &mut s, d);
        let mut chosen = None;
        ui.row().gap(5).children(|ui| {
            if ui.button("新增").clicked() {
                self.slot = None;
                self.tier = Quality::All;
                self.draft.clear();
                self.page = 0;
            }
            if let Some(i) = self.slot
                && ui.button(format!("删除槽{}", i + 1)).clicked()
                && job.current()
            {
                s.remove_slot(d, i);
                self.slot = None;
                self.show = false;
            }
            for (t, label) in Quality::OPTIONS {
                if ui
                    .button(format!("{}{label}", if self.tier == t { "✓" } else { "" }))
                    .clicked()
                {
                    self.tier = t;
                    self.page = 0;
                }
            }
        });
        if !self.show {
            return;
        }
        let mut results = Vec::new();
        ui.row().gap(5).children(|ui| {
            if ui
                .text_input(&mut self.draft)
                .placeholder("拼音 / 名称 / ID")
                .w(165)
                .changed()
            {
                self.page = 0;
            }
            results = s
                .index
                .results(&self.draft, self.tier, &s.current.held, self.slot);
            self.page = self.page.min(results.len().saturating_sub(1) / 6);
            if self.page > 0 && ui.button("上一页").clicked() {
                self.page -= 1;
            }
            if (self.page + 1) * 6 < results.len() && ui.button("下一页").clicked() {
                self.page += 1;
            }
            if results.is_empty() {
                ui.text("无匹配");
            }
        });
        for row in results
            .chunks(6)
            .nth(self.page)
            .unwrap_or_default()
            .chunks(3)
        {
            ui.row().gap(5).children(|ui| {
                for &id in row {
                    if ui.button(name(d, id)).clicked() {
                        chosen = Some(id);
                    }
                }
            });
        }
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
                self.show = false;
                self.draft.clear();
                self.tier = Quality::All;
                self.page = 0;
                String::new()
            } else {
                "已满、重复或无效，请核对槽位和 ID".into()
            };
        }
        s.mage_panel(ui, job.lease.hero());
        if !self.show {
            return;
        }
        let mut tag = None;
        if !self.history
            && let Some(c) = s.history.iter_mut().rev().find(|c| c.markable)
        {
            ui.text(format!("最近变化 {} {}", c.label(), c.detail));
            if c.mark(ui) { tag = Some((c.event_start,c.cause)); }
        }
        ui.row().gap(6).children(|ui| {
            ui.switch(&mut self.history, "变化记录");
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
                    if c.mark(ui) { tag = Some((c.event_start,c.cause)); }
                }
            }
        }
        if let Some((index,note)) = tag { s.tag_track(index,note); }
    }
}

impl Change {
    fn mark(&mut self, ui: &mut Ui) -> bool {
        let previous = self.cause;
        ui.row().gap(5).children(|ui| {
            ui.text("手动标记");
            for reason in ["质变", "潘朵拉", "更正", "原因未知"] {
                if ui.button(reason).clicked() {
                    self.cause = reason
                }
            }
        });
        previous != self.cause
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
impl Session {
    pub(super) fn close(&mut self) {
        self.wake_hud();
        self.mark = None;
        self.recall = None;
        self.editor = None;
        self.transition(None);
        self.clicks = Default::default();
        self.auto = Default::default();
        self.current = Progress::default();
        self.active_tab = Default::default();
        self.shop_open = false;
        self.expanded = false;
        self.inventory.revoke();
        self.history.clear();
        self.book = None;
        self.joint = Default::default();
        self.rollback = None;
        self.provisional = None;
    }
    pub(super) fn transition(&mut self, window: Option<Window>) {
        self.observe_focus(window.map_or(Focus::OtherWindow, Focus::Game));
    }
    pub(super) fn observe_focus(&mut self, focus: Focus) {
        self.transition_at(focus, Instant::now());
    }
    fn transition_at(&mut self, focus: Focus, now: Instant) {
        let window = focus.window();
        if matches!(focus, Focus::TransientNull) && self.editor.is_some() && self.window.is_some() {
            let since = *self.editor_blur_since.get_or_insert(now);
            if now.saturating_duration_since(since) <= Duration::from_millis(450) {
                return;
            }
        }
        self.editor_blur_since = None;
        if self
            .recall
            .as_ref()
            .is_some_and(|(w, _, _)| window.is_some_and(|next| next != *w))
        {
            self.recall = None;
        }
        if self.window != window {
            if self.shop_open {
                self.expanded = false;
                self.shop_open = false;
            }
            self.wake_hud();
            self.shop_pending = false;
            self.editor = None;
            self.mark = None;
            self.clicks = Default::default();
            self.rollback = None;
            self.provisional = None;
            self.window = window;
            self.manual_tab = None;
            self.revision += 1;
            self.auto.discard_offer();
            self.inventory.focus(window);
            self.selected_tab = None;
            self.live = None;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const WIN: Window = (1, 1920, 1080);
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
            s.transition(None);
            assert_eq!(s.matching_ids(&d), ids);
            assert!(s.ids(WIN).is_empty() && s.history.is_empty());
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
    fn editor_focus_and_polled_events() {
        use overlay_ocr::companion::Event::*;
        let work = fixture();
        let mut s = Session::default();
        let now = Instant::now();
        s.transition(Some(WIN));
        s.edit_event(&work.dict, WIN, OpenAddSlot);
        s.transition_at(Focus::TransientNull, now);
        for (i, (tier, _)) in Quality::OPTIONS.into_iter().enumerate() {
            s.transition_at(Focus::TransientNull, now + Duration::from_millis(450));
            s.edit_event(&work.dict, WIN, SearchTier(i));
            assert_eq!(s.editor.as_ref().unwrap().tier, tier);
        }
        s.transition_at(Focus::Game(WIN), now + Duration::from_secs(1));
        s.transition_at(Focus::TransientNull, now + Duration::from_secs(2));
        let mut events = [SearchChar('A'), SearchChar('B'), SearchKey(8)].into_iter();
        s.drain_editor_events(&work.dict, WIN, || events.next(), || true);
        assert!(events.next().is_none());
        assert_eq!(s.editor.as_ref().unwrap().query, "a");
        s.transition_at(Focus::TransientNull, now + Duration::from_millis(2451));
        assert!(s.window.is_none() && s.editor.is_none());
        s.transition(Some(WIN));
        s.edit_event(&work.dict, WIN, OpenAddSlot);
        s.observe_focus(Focus::Game(WIN));
        assert!(s.editor.is_some());
        s.observe_focus(Focus::TransientNull);
        s.observe_focus(Focus::OtherWindow);
        s.edit_event(&work.dict, WIN, OpenAddSlot);
        assert!(s.editor.is_none() && s.window.is_none());
        s.transition(Some(WIN));
        s.edit_event(&work.dict, WIN, OpenAddSlot);
        s.close();
        assert!(s.editor.is_none() && s.window.is_none());
        s.transition(Some(WIN));
        s.edit_event(&work.dict, WIN, OpenAddSlot);
        s.transition(Some((2, 1920, 1080)));
        assert!(s.editor.is_none());
    }

    #[test]
    fn click_survives_disappearing_titles() {
        let mut work = fixture();
        let mut asset = work.dict.assets[0].clone();
        for id in 2000..2012 {
            asset.id = id;
            asset.name = format!("测试{id}");
            work.dict.assets.push(asset.clone());
        }
        pulse(&work, 1, 1., 3, false);
        pulse(&work, 1, 3., 3, false);
        let d = &work.dict;
        for round in 1..=4u8 {
            if round > 1 {
                pulse(&work, 1, round as f64 * 60., 3 + 4 * (round - 1), false);
            }
            let mut s = work.session.lock().unwrap();
            let id = 2000 + 3 * i64::from(round - 1);
            let ids = [id, id + 1, id + 2];
            assert_eq!(s.estimate(WIN, &ids), Some(round));
            pick_frame(&mut s, d, &ids);
            press(&mut s, 0.5, 0.64);
            s.update_offer(None);
            let sample = Some((Instant::now(), WIN, s.revision));
            s.evidence(d, sample, &pick::Evidence::Unread);
            pick_frame(&mut s, d, &[]);
            assert!(!s.current.held.contains(&ids[1]));
            pick_frame(&mut s, d, &[]);
            assert_eq!(s.current.held.last(), Some(&ids[1]));
        }
        assert_eq!(work.session.lock().unwrap().current.held, [2001, 2004, 2007, 2010]);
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
                10 => s.transition(Some((2, 1920, 1080))),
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
    fn click_replay_manual() {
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
        s.apply_from(d, vec![1047], false, true);
        assert_eq!(s.current.held, [1047]);
        pick_frame(&mut s, d, &[1048, 1068, 1388]);
        press(&mut s, 0.5, 0.45);
        assert!(s.apply(d, vec![1098], true));
        pick_frame(&mut s, d, &[]);
        pick_frame(&mut s, d, &[]);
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
                s.apply_from(d, vec![1098], false, true);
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
                s.rollback = None;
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
        s.apply_from(&d, vec![1047], false, true);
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
        s.apply_from(&d, vec![1048, 1098], false, true);
        for c in &s.history {
            println!("{} {}", c.label(), c.detail)
        }
        assert_eq!(s.history.len(), 5);
        assert_eq!(s.current.held, [1048, 1098]);
        s.undo();
        assert_eq!(s.current.held, [1047, 12317]);
    }
    #[test]
    fn consecutive_rerolls_keep_the_mark() {
        let d = &fixture().dict;
        let mut s = Session::default();
        s.transition(Some(WIN));
        let row = [1047, 1068, 1388];
        pick_frame(&mut s, d, &row);
        s.click_hint(d, 1047, &row);
        pick_frame(&mut s, d, &[1047, 1068, 1048]);
        let last = [1047, 1098, 1048];
        pick_frame(&mut s, d, &last);
        assert_eq!(s.mark.as_ref().unwrap().id, 1047);
        s.click_hint(d, 1047, &last);
        assert!(s.history.is_empty());
    }
    #[test]
    fn refocus_cannot_undo_a_previous_offer() {
        let d = &fixture().dict;
        let mut s = Session::default();
        s.transition(Some(WIN));
        let row = [1047, 1068, 1388];
        pick_frame(&mut s, d, &row);
        s.click_hint(d, 1047, &row);
        s.transition(None);
        s.transition(Some(WIN));
        pick_frame(&mut s, d, &row);
        s.click_hint(d, 1047, &row);
        assert_eq!(s.current.held, [1047]);
        assert_eq!(s.history.len(), 1);
    }
    #[test]
    fn overlapping_next_offer_keeps_previous_pick() {
        let w = fixture();
        let mut s = w.session.lock().unwrap();
        let d = &w.dict;
        s.transition(Some(WIN));
        let old = [1047, 1068, 1388];
        pick_frame(&mut s, d, &old);
        s.click_hint(d, 1047, &old);
        let next = [1068, 1048, 1098];
        pick_frame(&mut s, d, &next);
        assert!(s.mark.is_none());
        s.click_hint(d, 1068, &old);
        assert_eq!(s.current.held, [1047]);
        s.click_hint(d, 1048, &next);
        assert_eq!(s.current.held, [1047, 1048]);
        assert_eq!(s.history.len(), 2);
    }
    #[test]
    fn explicit_pick_replaces_cancels_and_overrides_face() {
        let w = fixture();
        let mut s = w.session.lock().unwrap();
        let d = &w.dict;
        s.transition(Some(WIN));
        let row = [1047, 1068, 1388];
        pick_frame(&mut s, d, &row);
        press(&mut s, 0.5, 0.45);
        s.click_hint(d, 1047, &row);
        assert_eq!(s.current.held, [1047]);
        let cards = row.map(|id| Choice {
            id,
            x: 0.3,
            y: 0.4,
            width: 0.1,
            height: 0.03,
        });
        drop(s);
        let selected = w
            .bars(&cards)
            .into_iter()
            .filter(|b| b.selected)
            .map(|b| b.id)
            .collect::<Vec<_>>();
        assert_eq!(selected, [1047]);
        let mut s = w.session.lock().unwrap();
        s.click_hint(d, 1068, &row);
        assert_eq!(s.current.held, [1068]);
        assert_eq!(s.history.len(), 1);
        s.click_hint(d, 1068, &row);
        assert!(s.history.is_empty() && s.current.held.is_empty());
        s.click_hint(d, 1388, &row);
        press(&mut s, 0.5, 0.45);
        pick_frame(&mut s, d, &[]);
        pick_frame(&mut s, d, &[]);
        assert_eq!(s.current.held, [1388]);
        assert_eq!(s.history.len(), 1);
        pick_frame(&mut s, d, &[1048, 1098, 1068]);
        s.click_hint(d, 1048, &[1048, 1098, 1068]);
        assert_eq!(s.current.held, [1388, 1048]);
        s.click_hint(d, 1048, &[1048, 1098, 1068]);
        press(&mut s, 0.5, 0.45);
        pick_frame(&mut s, d, &[]);
        pick_frame(&mut s, d, &[]);
        assert_eq!(s.current.held, [1388, 1098]);
    }
    #[test]
    fn ordinary_rewards_do_not_transform_augments() {
        let mut a = fixture().dict.assets[0].clone();
        a.id = 99999;
        a.name = "奖励".into();
        a.summary.clear();
        for description in [
            "随机获得与你拥有的黄金强化符文数量相同的棱彩装备。",
            "随机获得与你拥有的黄金强化符文数量相同的金币。",
            "随机获得与你拥有的黄金强化符文数量相同的铁砧。",
            "随机获得黄金强化符文数量相同的金币。",
            "获得金币并统计黄金强化符文。",
            "将此强化符文升级为黄金阶强化符文数量相同的金币。",
            "随机获得与你拥有的强化符文数量相同的棱彩装备。",
            "获得此强化符文时，随机获得一件棱彩装备。",
            "此强化符文随机获得黄金铁砧",
            "This augment grants a random prismatic item",
            "gain a random amount of gold",
            "升级为黄金装备",
            "This augment grants a random amount of gold",
        ] {
            a.description = description.into();
            assert_eq!(pick::transform(&a), None);
        }
        use pick::Transform::{All, One, Random};
        a.description.clear();
        for (id, expected) in [(1237, One("gold")), (1238, One("prismatic")), (1243, Random), (12317, All)] {
            a.id = id;
            assert_eq!(pick::transform(&a), Some(expected));
        }
        a.id = 99999;
        for (description, expected) in [
            ("将此强化符文升级为黄金阶强化符文", One("gold")),
            ("随机获得一个黄金强化符文", One("gold")),
            ("获得一个随机的白银强化符文", One("silver")),
            ("随机获得混沌强化符文", Random),
            ("Gain a random prismatic augment", One("prismatic")),
            ("Gain a random chaos augment", Random),
        ] {
            a.description = description.into();
            assert_eq!(pick::transform(&a), Some(expected));
        }
        a.description = "Upgrade your augment to prismatic".into();
        assert_eq!(pick::transform(&a), Some(One("prismatic")));
        a.description = "gain a random gold augment".into();
        assert_eq!(pick::transform(&a), Some(pick::Transform::One("gold")));
    }
    #[test]
    fn transform_metadata_precedes_fallback() {
        let mut a = fixture().dict.assets[0].clone();
        a.id = 1237;
        a.summary.clear();
        a.description = "获得1个随机棱彩阶强化符文。".into();
        assert_eq!(pick::transform(&a), Some(pick::Transform::One("prismatic")));
        a.description.clear();
        assert_eq!(pick::transform(&a), Some(pick::Transform::One("gold")));
        a.id = 99999;
        a.description = "将你的所有强化符文变为随机的棱彩阶强化符文。".into();
        assert_eq!(pick::transform(&a), Some(pick::Transform::All));
    }
    #[test]
    fn search_and_edit_slots() {
        use overlay_ocr::companion::Event::*;
        let mut d = fixture().dict.clone();
        for (id, title, tier) in [
            (8001, "大法师", "gold"),
            (8002, "质变：黄金阶", "silver"),
            (8003, "棱彩盒", "gold"),
            (8004, "Quick Draw", "prismatic"),
        ] {
            d.assets.push(core_model::Asset {
                id,
                name: title.into(),
                rarity: Some(tier.into()),
                ..d.assets[0].clone()
            });
        }
        let mut hero = meta_data::sample().champions.remove(0);
        hero.augments = vec![core_model::AugmentMeta {
            id: 8001,
            games: 900,
            win_rate: 55.,
            low_sample: false,
        }];
        hero.combos.clear();
        let mut s = Session::default();
        s.transition(Some(WIN));
        s.prepare_search(&d, &hero);
        for (q, id) in [
            ("zghs", 1048),
            ("zhuguang", 1048),
            ("光护", 1048),
            ("gauntlet", 1048),
            ("df", 8001),
            ("zb", 8002),
            ("gj", 1047),
            ("draw", 8004),
            ("", 8001),
        ] {
            assert_eq!(s.index.results(q, Quality::All, &[], None)[0], id, "{q}");
        }
        assert_eq!(s.index.target(8003), Quality::Prismatic);
        assert!(s.apply(&d, vec![8002, 1047], true));
        s.edit_event(&d, WIN, Tab(SLOT));
        assert_eq!(s.editor.as_ref().unwrap().tier, Quality::Gold);
        for k in b"DF" {
            s.edit_event(&d, WIN, SearchKey(*k));
        }
        assert_eq!(
            s.edit_frame(&d, s.editor.as_ref().unwrap(), 1)
                .search_results,
            Some(vec![8001])
        );
        s.edit_event(&d, WIN, Replace(8001));
        assert_eq!(s.current.held, [8001, 1047]);
        s.edit_event(&d, WIN, Tab(SLOT));
        s.edit_event(&d, WIN, SelectHudTab(HudTabKind::Archmage));
        assert_eq!(s.active_tab, HudTabKind::Archmage);
        s.edit_event(&d, WIN, Tab(DELETE));
        assert_eq!(s.active_tab, HudTabKind::General);
        assert_eq!(s.current.held, [1047]);
        s.undo();
        assert_eq!(s.current.held, [8001, 1047]);
        s.edit_event(&d, WIN, OpenSlot(0));
        let tier = Quality::OPTIONS.iter().position(|(q, _)| *q == Quality::Prismatic).unwrap();
        s.edit_event(&d, WIN, SearchTier(tier));
        s.edit_event(&d, WIN, SearchPick(8004));
        assert_eq!(s.current.held, [8004, 1047]);
    }
    #[test]
    fn choice_refresh_keeps_game_context() {
        let work = fixture();
        work.session.lock().unwrap().transition(Some(WIN));
        for ids in [&[][..], &[1047, 1068, 1388], &[]] {
            pick_frame(&mut work.session.lock().unwrap(), &work.dict, ids);
            let f = work.frame(WIN, 42);
            assert_eq!(f.context, 42);
            assert_eq!(f.choice_ids, ids);
        }
    }
    #[test]
    fn shop_survives_empty_and_failed_card_reads() {
        let mut s = Session::default();
        for open in [true, false] {
            let empty = s.observe_band(Some(open), Ok((vec![], 1.)), false).unwrap();
            assert!(empty.0.is_empty());
            assert!(s.observe_band(Some(open), Err("未读齐卡名".into()), false).is_err());
            assert_eq!(s.shop_open, open);
            assert_eq!(s.expanded, open);
        }
    }
    #[test]
    fn shop_edges_respect_manual_changes_and_reset_on_refocus() {
        let mut s = Session::default();
        s.transition(Some(WIN));
        let edge = |s: &mut Session, open| {
            s.observe_shop(Some(open));
            s.observe_shop(Some(open));
        };
        for tab in [HudTabKind::Synergy, HudTabKind::Archmage] {
            s.active_tab = tab;
            if !Hud::folded(Mode::Game) {
                Hud::toggle_fold(Mode::Game);
            }
            edge(&mut s, true);
            assert!(s.expanded && !Hud::folded(Mode::Game));
            assert_eq!(s.active_tab, HudTabKind::General);
            s.active_tab = HudTabKind::Synergy;
            s.expanded = false;
            edge(&mut s, true);
            assert!(!s.expanded);
            assert_eq!(s.active_tab, HudTabKind::Synergy);
            s.expanded = true;
            edge(&mut s, false);
            assert!(!s.expanded && !s.shop_open);
        }
        edge(&mut s, true);
        s.transition(None);
        assert!(!s.shop_open && !s.expanded);
        s.transition(Some(WIN));
        edge(&mut s, true);
        assert!(s.shop_open && s.expanded);
    }
    #[test]
    fn shop_edge_wakes_hud() {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            tx.send(std::thread::current()).unwrap();
            wait_for_hud(Instant::now());
            Instant::now()
        });
        let mut s = Session { hud_thread: Some(rx.recv().unwrap()), ..Default::default() };
        s.observe_shop(Some(true));
        let start = Instant::now();
        s.observe_shop(Some(true));
        let elapsed = worker.join().unwrap().duration_since(start);
        println!("HUD wake {elapsed:?}");
        assert!(elapsed < Duration::from_millis(30));
    }
    #[test]
    fn invalid_capture_breaks_shop_streak() {
        let mut s = Session::default();
        for observation in [Some(true), None, Some(true)] {
            s.observe_shop(observation);
            assert!(!s.shop_open && !s.expanded);
        }
        s.observe_shop(Some(true));
        assert!(s.shop_open && s.expanded);
    }
    #[test]
    fn hud_slots_shop_and_search() {
        use overlay_ocr::companion::Event::*;
        let work = fixture();
        let d = &work.dict;
        let mut s = work.session.lock().unwrap();
        s.transition(Some(WIN));
        s.prepare_search(d, &meta_data::sample().champions[0]);
        s.observe_shop(Some(true));
        assert!(!s.expanded);
        s.observe_shop(Some(false));
        s.observe_shop(Some(true));
        assert!(!s.shop_open);
        s.observe_shop(Some(true));
        assert!(s.expanded);
        s.edit_event(d, WIN, ToggleExpand);
        s.observe_shop(Some(true));
        assert!(!s.expanded);
        s.observe_shop(Some(false));
        s.observe_shop(Some(false));
        s.edit_event(d, WIN, ToggleExpand);
        s.observe_shop(Some(false));
        assert!(s.expanded);
        s.observe_shop(Some(true));
        s.observe_shop(Some(true));
        assert!(s.apply(d, vec![1047, 1068, 1098, 1388], true));
        s.edit_event(d, WIN, OpenAddSlot);
        s.edit_event(d, WIN, SearchTier(0));
        for ch in "珠光".chars() {
            s.edit_event(d, WIN, SearchChar(ch))
        }
        s.observe_shop(Some(false));
        s.observe_shop(Some(false));
        drop(s);
        let view = work.frame(WIN, 1).game_hud.unwrap();
        assert!(view.expanded && !view.shop_open);
        let panel = view.search.unwrap();
        assert_eq!(panel.slot, 4);
        assert_eq!(panel.candidates[0].id, 1048);
        let mut s = work.session.lock().unwrap();
        s.edit_event(d, WIN, SearchPick(1048));
        s.edit_event(d, WIN, SelectHudTab(HudTabKind::Archmage));
        assert_eq!(s.active_tab, HudTabKind::General);
        s.edit_event(d, WIN, SelectHudTab(HudTabKind::Synergy));
        Arc::get_mut(&mut s.joint)
            .unwrap()
            .public
            .insert((1047, 3031), (65., 1000, false));
        drop(s);
        let view = work.frame(WIN, 1).game_hud.unwrap();
        // Closing while editing preserves the user's previous expansion.
        assert!(view.expanded);
        assert_eq!(view.held.len(), 5);
        assert_eq!(view.active_tab, HudTabKind::Synergy);
        assert_eq!(view.synergy_count, 2);
        assert_eq!(view.synergies[0].triggers.len(), 2);
        let mut s = work.session.lock().unwrap();
        let stats = Arc::get_mut(&mut s.joint).unwrap();
        stats.public.insert((1047, 4001), (57.1, 56, false));
        stats.public.insert((1047, 4002), (55.5, 10000, false));
        stats.public.insert((1047, 4003), (100., 1, false));
        drop(s);
        let view = work.frame(WIN, 1).game_hud.unwrap();
        let position = |id| view.synergies.iter().position(|r| r.item.id == id).unwrap();
        assert!(position(4002) < position(4001) && position(4001) < position(4003));
        let mut s = work.session.lock().unwrap();
        s.edit_event(d, WIN, OpenSlot(4));
        assert!(s.editor.is_some());
        s.edit_event(d, WIN, SearchBack);
        assert!(s.editor.is_none());
        s.edit_event(d, WIN, RemoveSlot(4));
        s.edit_event(d, WIN, RemoveSlot(4));
        s.edit_event(d, WIN, OpenSlot(4));
        assert!(s.editor.is_none());
        s.edit_event(d, WIN, OpenAddSlot);
        s.current.held.pop();
        s.edit_event(d, WIN, SearchPick(1048));
        assert!(s.editor.is_none());
        assert_eq!(s.current.held.len(), 3);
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
            icons: Default::default(),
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
        work.context.card_stats.insert(
            2116,
            metaui::tactics::CardStats {
                overall: "整局数据".into(),
                ..Default::default()
            },
        );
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
            assert!(
                bars[1]
                    .text
                    .starts_with("第1名 · 首选\n第1轮 A #37 · 选2.4% · 胜45.7%(")
            );
            assert!(bars[1].text.ends_with(" · 16.0万\n整局数据"));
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
        s.shop_tab(WIN, BUILD_TAB);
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
            assert!(s.recall.is_none());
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
                s.apply_from(
                    &work.dict,
                    slots.into_iter().flatten().collect(),
                    false,
                    true,
                );
                s.apply_from(
                    &work.dict,
                    slots.into_iter().flatten().collect(),
                    false,
                    true,
                );
                assert_eq!(s.current.held.len(), i + 1);
            }
            let n = 2000 + 3 * i as i64;
            if i == 3 {
                pulse(&work, 1, 61., 21, true);
            }
            present(&work, [n, n + 1, n + 2], Some(i as u8 + 2));
        }
        let mut s = work.session.lock().unwrap();
        s.undo();
        assert_eq!(s.estimate(WIN, &[2006, 2007, 2008]), None);
    }
    fn chaos_next(replacement: &[i64]) {
        let mut w = fixture();
        let dict = &mut w.dict;
        dict.assets.push(core_model::Asset {
            id: 1243,
            name: "质变：混沌".into(),
            ..dict.assets[0].clone()
        });
        pulse(&w, 1, 1., 3, false);
        pulse(&w, 1, 2., 3, false);
        let offer = [1243, 1068, 1388];
        present(&w, offer, Some(1));
        let next = [1048, 1068, 1388];
        {
            let mut s = w.session.lock().unwrap();
            s.click_hint(&w.dict, 1243, &offer);
            assert!(s.current.transform_pending && s.provisional == Some(WIN));
            assert_eq!(s.estimate(WIN, &next), None);
            if !replacement.is_empty() {
                assert!(s.apply(&w.dict, replacement.to_vec(), replacement.len() == 1));
            }
        }
        pulse(&w, 1, 3., 7, false);
        present(&w, next, Some(2));
        let s = w.session.lock().unwrap();
        assert!(!s.current.transform_pending && s.provisional.is_none());
    }
    #[test]
    fn chaos_untouched() {
        chaos_next(&[]);
    }
    #[test]
    fn chaos_two_grants() {
        chaos_next(&[1047, 1098]);
    }
    #[test]
    fn chaos_manual_swap() {
        chaos_next(&[1047]);
    }
    #[test]
    fn multi_grant_and_manual_round() {
        use overlay_ocr::companion::Event::SetRound;
        let w = fixture();
        pulse(&w, 1, 1., 3, false);
        pulse(&w, 1, 2., 3, false);
        present(&w, [1047, 1068, 1388], Some(1));
        {
            let mut s = w.session.lock().unwrap();
            assert!(s.apply_from(&w.dict, vec![1047, 1048], false, true));
            assert!(s.apply(&w.dict, vec![1098], true));
            s.remove_slot(&w.dict, 0);
        }
        pulse(&w, 1, 3., 7, false);
        present(&w, [1048, 1098, 1388], Some(2));
        for value in [Some(8), None] {
            w.session
                .lock()
                .unwrap()
                .edit_event(&w.dict, WIN, SetRound(value));
            let v = w.frame(WIN, 1).game_hud.unwrap();
            assert_eq!(v.round_manual, value);
            assert_eq!(v.round_label, rounds::round_label(value.unwrap_or(2)));
            assert_eq!(v.round_max, 8);
        }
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
            s.apply_from(&w.dict, vec![1047], false, true);
        }
        let next = [1048, 1098, 1388];
        pulse(&w, 1, 4., 6, true);
        present(&w, next, None);
        pulse(&w, 1, 5., 7, false);
        present(&w, next, Some(2));
        pulse(&w, 1, 6., 7, true);
        present(&w, next, Some(2));
        {
            let mut s = w.session.lock().unwrap();
            s.apply_from(&w.dict, vec![1098, 1048], false, true);
            s.apply_from(&w.dict, vec![1068, 1388], false, true);
            s.apply_from(&w.dict, vec![1047, 1098], false, true);
        }
        pulse(&w, 1, 7., 15, true);
        present(&w, [1048, 1068, 1388], Some(3));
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
                Ok((lines, scale, false))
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
            [false, true, false, true, true, false, false, true, false]
        );
        assert_eq!(shown[4], shown[3]); // First malformed row keeps the last bars.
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
                                    false,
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
        present(&w, [1048, 1098, 1388], Some(1));
        present(&w, ids, Some(1));
        pulse(&w, 4, 5., 3, false);
        present(&w, ids, None);
        pulse(&w, 4, 6., 3, false);
        present(&w, ids, Some(1));
        let mut s = w.session.lock().unwrap();
        assert!(s.apply(&w.dict, vec![1047], true));
        s.undo();
        assert_eq!(s.estimate(WIN, &ids), Some(1));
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
            metaui::tactics::CardStats {
                overall: "整局 S #1 · 选4.1% · 胜55.0%(+5.0%)\n金色 1/3 · 100场".into(),
                ..Default::default()
            },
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
        assert!(hint.contains("我选") && !hint.contains("个人胜"), "{hint}");
        assert_eq!(hint.lines().count(), 4);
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
            s.shop_tab(WIN, BUILD_TAB);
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
                format!("逐卡\n{hint}\n选卡\n{picks}\n出装\n{shop}\n撤权\n{revoked}"),
            )?;
        }
        Ok(())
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
        s.update_offer(None);
        assert!(!s.gear(WIN));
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
            s.transition(Some(WIN));
            s.shop_tab(WIN, BUILD_TAB);
            s.apply_from(&d, vec![1048, 1], false, true);
        }
        assert!(gear().contains("核心 无尽") && w.bars(&cards)[0].text.contains("配 "));
        w.session
            .lock()
            .unwrap()
            .apply_from(&d, vec![1098, 2, 3], false, true);
        assert!(gear().contains("核心 鞋子") && w.bars(&cards)[1].text.contains("配 "));
        w.session.lock().unwrap().undo();
        assert!(gear().contains("核心 无尽") && w.bars(&cards)[0].text.contains("配 "));
    }
    #[test]
    fn ambiguous_names() {
        let mut w = fixture();
        w.dict.assets[1].name = "关键暴击".into();
        assert_eq!(resolve(&w.dict, "关键暴击"), None);
        assert_eq!(resolve(&w.dict, "1047"), Some(1047));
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
                .map_err(inventory::Failure::Invalid)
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
        s.apply_from(&d, vec![2087], false, true);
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
                .map_err(inventory::Failure::Invalid)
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
