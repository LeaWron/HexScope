use super::*;
use crate::{bench::compact_name, palette};
use cpui::Options;
use league_bridge::{DraftAction, DraftResult};
use std::sync::mpsc;

#[derive(Default)]
struct ManualActions {
    scope: Option<(i64, i64)>,
    pending: Vec<(DraftAction, mpsc::Receiver<DraftResult>)>,
    failure: Option<(DraftAction, String)>,
}

impl ManualActions {
    fn poll(&mut self, scope: Option<(i64, i64)>) {
        if self.scope != scope {
            *self = Self { scope, ..Default::default() };
        }
        self.pending.retain(|(action, rx)| {
            let message = match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => "客户端连接已断开".into(),
                Ok(DraftResult::Stale) => "选人已变化，请重新选择".into(),
                Ok(DraftResult::Failed(reason)) => reason,
                Ok(DraftResult::Success) => return false,
            };
            self.failure = Some((*action, message));
            false
        });
    }

    fn submit(&mut self, scope: (i64, i64), action: DraftAction, send: impl FnOnce(league_bridge::Command) -> bool) {
        self.poll(Some(scope));
        if self.pending.iter().any(|(a, _)| *a == action) {
            return;
        }
        self.pending.retain(|(a, _)| std::mem::discriminant(a) != std::mem::discriminant(&action));
        self.failure = None;
        let (tx, rx) = mpsc::channel();
        if send(league_bridge::Command::DraftAction(scope.0, scope.1, action, tx)) {
            self.pending.push((action, rx));
        } else {
            self.failure = Some((action, "客户端连接已断开".into()));
        }
    }
}

#[test]
fn manual_clicks_retry_and_change_game() {
    let mut state = ManualActions::default();
    let mut replies = Vec::new();
    let scope = (1, 77);
    for action in [DraftAction::Swap(2), DraftAction::Swap(3), DraftAction::Spells([4, 7])] {
        state.submit(scope, action, |cmd| {
            let league_bridge::Command::DraftAction(_, _, _, tx) = cmd else { panic!() };
            replies.push(tx);
            true
        });
        state.submit(scope, action, |_| panic!("重复发送"));
    }
    assert_eq!(replies.len(), 3);
    replies[1].send(DraftResult::Failed("拒绝换入".into())).unwrap();
    assert!(replies[0].send(DraftResult::Stale).is_err());
    state.poll(Some(scope));
    assert_eq!(state.failure.as_ref().unwrap().1, "拒绝换入");
    state.submit(scope, DraftAction::Swap(2), |_| false);
    assert_eq!(state.failure.as_ref().unwrap().1, "客户端连接已断开");
    state.poll(Some((2, 77)));
    assert!(state.pending.is_empty() && state.failure.is_none());
    assert!(replies[2].send(DraftResult::Stale).is_err());
    state.submit(scope, DraftAction::Swap(3), |cmd| {
        let league_bridge::Command::DraftAction(1, 77, _, tx) = cmd else { panic!() };
        tx.send(DraftResult::Stale).unwrap();
        true
    });
    state.poll(Some(scope));
    assert_eq!(state.failure.unwrap().1, "选人已变化，请重新选择");
}
#[cfg(windows)]
use cpui::Window;

#[derive(Default)]
struct Feed {
    data: Mutex<Option<Draft>>,
    wake: Mutex<Option<cpui::Waker>>,
    #[cfg(windows)]
    hwnd: std::sync::atomic::AtomicIsize,
    #[cfg(windows)]
    shortcut: Mutex<Option<bool>>,
}
impl Feed {
    fn read(&self) -> Option<Draft> {
        self.data.lock().unwrap().clone()
    }
    fn listener(self: &Arc<Self>) -> DraftListener {
        let weak = Arc::downgrade(self);
        Arc::new(move |data| {
            if let Some(feed) = weak.upgrade() {
                *feed.data.lock().unwrap() = data;
                feed.notify();
            }
        })
    }
    fn notify(&self) {
        if let Some(w) = self.wake.lock().unwrap().as_ref() {
            w.wake()
        }
    }
}
#[derive(Default)]
pub(crate) struct Assist {
    #[cfg(windows)]
    attached: Option<Hud>,
    feed: Arc<Feed>,
    listener: Option<DraftListener>,
    auto: bool,
    game: Option<i64>,
    dismissed: Option<i64>,
    visible: bool,
    comparison: bool,
    request: bool,
    folded: bool,
    manual: std::cell::RefCell<ManualActions>,
    expanded: Option<(f32, f32)>,
    focus: Option<i64>,
    balance: Option<i64>,
    #[cfg(windows)]
    polling: bool,
    #[cfg(windows)]
    position: Option<(i32, i32)>,
    #[cfg(windows)]
    place: Option<bool>,
    cache: Option<((String, i64, usize, usize, usize), Book)>,
}
impl Assist {
    pub(crate) fn changed(&self) {
        self.feed.notify()
    }
    pub(crate) fn dismiss(&mut self) {
        self.dismissed = self.game;
        self.visible = false;
        self.expanded = None;
        self.request = false;
        self.focus = None;
        self.comparison = false;
        self.balance = None;
    }
    fn advance(&mut self, game: Option<i64>, auto: bool) {
        if self.game == Some(0) {
            if game.is_some_and(|id| id > 0) {
                self.game = game;
            }
            if self.dismissed == Some(0) {
                self.dismissed = game;
            }
        }
        let changed = self.game != game;
        if changed {
            self.balance = None;
            self.focus = None;
            self.comparison = false;
            self.folded = false;
            self.visible = game.is_some()
                && (auto || self.game.is_none() && self.visible)
                && game != self.dismissed;
            self.game = game;
        }
        if auto != self.auto {
            self.auto = auto;
            self.visible = auto && game.is_some();
            self.dismissed = None;
        }
        if self.request {
            self.visible = true;
            self.dismissed = None;
            self.folded = false;
        }
    }
    fn route(
        &mut self,
        game: Option<i64>,
        auto: bool,
        started: bool,
        key: Option<bool>,
        exposed: impl FnOnce() -> bool,
    ) {
        if started {
            self.advance(None, auto);
            self.dismiss();
            return;
        }
        if game.is_some() && !self.request {
            match key {
                Some(true) if self.visible && exposed() => self.dismiss(),
                Some(true) => self.request = true,
                Some(false) if self.visible => self.folded = !self.folded,
                _ => {}
            }
        }
        self.advance(game, auto);
    }
    fn options() -> Options {
        Options::new("选人").decorations(false)
            .themes(palette(false), palette(true))
            .size(374, 632)
            .min_size(320, 172)
            .focused(false)
    }
}
fn lookup_order(heroes: &HashMap<i64, Hero>) -> Vec<i64> {
    let mut rows: Vec<_> = heroes.iter()
        .filter_map(|(&id, h)| Some((id, h.rank, h.stat?.0)))
        .collect();
    rows.sort_by(|a, b| {
        (a.1.is_none(), a.1).cmp(&(b.1.is_none(), b.1))
            .then_with(|| b.2.total_cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    rows.into_iter().map(|row| row.0).collect()
}

#[test]
fn lookup_prefers_rank_then_unranked_win_rate() {
    let heroes = [(1, Some(29), 52.79), (2, None, 61.), (3, Some(27), 52.75),
        (4, Some(26), 52.8), (5, None, 61.01)]
        .into_iter().map(|(id, rank, rate)| (id, Hero {
            rank, stat: Some((rate, 100)), ..Default::default()
        })).collect();
    assert_eq!(lookup_order(&heroes), [4, 3, 1, 5, 2]);
}

fn top_spells(hero: &core_model::ChampionMeta) -> Vec<([i64; 2], &core_model::Recommendation)> {
    let mut rows = hero
        .spells
        .iter()
        .filter_map(|r| {
            let &[a, b] = r.ids.as_slice() else {
                return None;
            };
            (a > 0 && b > 0 && a != b && r.games > 0 && (0.0..=100.).contains(&r.win_rate))
                .then_some((
                    [a, b],
                    r,
                    crate::metaui::tactics::smoothed(r.win_rate, r.games, hero.win_rate),
                ))
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| b.2.total_cmp(&a.2));
    let mut seen = std::collections::HashSet::new();
    rows.retain(|&([a, b], _, _)| seen.insert((a.min(b), a.max(b))));
    rows.into_iter()
        .take(3)
        .map(|(ids, row, _)| (ids, row))
        .collect()
}

#[test]
fn draft_spell_top_three() {
    let mut hero = meta_data::sample().champions.remove(0);
    hero.win_rate = 50.;
    hero.spells = [
        ([4, 7], 1, 100.),
        ([4, 32], 10000, 60.),
        ([32, 4], 10000, 59.),
        ([6, 4], 10000, 55.),
        ([4, 3], 10000, 52.),
        ([4, 4], 10000, 80.),
    ]
    .into_iter()
    .map(|(ids, games, win_rate)| core_model::Recommendation {
        ids: ids.into(),
        games,
        win_rate,
        ..Default::default()
    })
    .collect();
    assert_eq!(
        top_spells(&hero)
            .into_iter()
            .map(|(ids, _)| ids)
            .collect::<Vec<_>>(),
        [[4, 32], [6, 4], [4, 3]]
    );
}

impl Dashboard {
    #[cfg(windows)]
    pub(crate) fn stop_draft(&mut self) {
        if let Some(w) = &self.worker {
            w.commands.listen_draft(None)
        }
        self.draft = Assist {
            dismissed: self.draft.dismissed,
            position: self.draft.position,
            auto: self.tips.auto,
            ..Default::default()
        };
    }
    fn ensure_draft_book(&mut self) {
        let key = (
            self.meta.patch_version.clone(),
            self.meta.updated_at,
            self.band,
            self.band_rows().len(),
            self.dict.assets.len(),
        );
        if self.draft.cache.as_ref().is_none_or(|(k, _)| *k != key) {
            self.draft.cache = Some((key, Book::new(self)));
        }
    }
    pub(crate) fn tick_draft(&mut self) {
        if !cfg!(windows) {
            return;
        }
        let a = &mut self.draft;
        let Some(worker) = &self.worker else {
            *a.feed.data.lock().unwrap() = None;
            return;
        };
        // Tray and attached badges share the session even when the popup is disabled.
        let listener = a.listener.get_or_insert_with(|| a.feed.listener());
        worker.commands.listen_draft(Some(listener.clone()));
    }
    #[cfg(any(windows, test))]
    fn attached_frame(&mut self, draft: &Draft) -> overlay_ocr::companion::Frame {
        self.ensure_draft_book();
        self.draft.cache.as_ref().unwrap().1.attached(draft)
    }
    #[cfg(windows)]
    pub(crate) fn manage_draft(&mut self, app: &mut cpui::AppControl<'_>) {
        let started = self.worker.as_ref().is_some_and(|w| w.match_started());
        self.manage_draft_phase(app, started);
        if let Some(game) = self.draft.game {
            self.retry_draft_statistics(game, app.waker());
        }
    }
    #[cfg(windows)]
    fn manage_draft_phase(&mut self, app: &mut cpui::AppControl<'_>, started: bool) {
        use std::sync::atomic::Ordering::Relaxed;
        if started {
            *self.draft.feed.data.lock().unwrap() = None;
        }
        let data = self.draft.feed.read();
        if let Some(d) = &data {
            let frame = self.attached_frame(d);
            let hud = self.draft.attached.get_or_insert_with(Hud::default);
            hud.set_draft_window(self.draft.feed.hwnd.load(Relaxed));
            if frame.draft.is_empty() {
                hud.clear()
            } else {
                hud.update(frame)
            }
        } else {
            self.draft.attached = None;
        }
        let a = &mut self.draft;
        let id = Window::named("draft");
        crate::tray::allow_draft(!started);
        a.request |= std::mem::take(&mut self.tray.open_draft);
        let game = data.map(|d| d.game);
        if a.feed.wake.lock().unwrap().is_none() {
            *a.feed.wake.lock().unwrap() = Some(app.waker());
        }
        if game.is_some() && !a.polling {
            a.polling = true;
            let weak = Arc::downgrade(&a.feed);
            std::thread::spawn(move || {
                let mut keys = overlay_ocr::companion::DraftKeys::default();
                while let Some(feed) = weak.upgrade() {
                    // The bridge revokes the draft on phase/account changes.
                    let active = feed.data.lock().unwrap().is_some();
                    if active && Hud::shortcuts() {
                        if let Some(key) = keys.poll(feed.hwnd.load(Relaxed)) {
                            *feed.shortcut.lock().unwrap() = Some(key);
                            feed.notify();
                        }
                    } else {
                        keys = Default::default()
                    }
                    drop(feed);
                    std::thread::sleep(Duration::from_millis(if active && Hud::shortcuts() {
                        24
                    } else {
                        150
                    }));
                }
            });
        }
        let key = a.feed.shortcut.lock().unwrap().take();
        let hwnd = a.feed.hwnd.load(Relaxed);
        a.route(game, self.tips.auto, started, key, || {
            app.windows().contains(&id)
                && !app.is_window_minimized(id)
                && overlay_ocr::companion::draft_exposed(hwnd)
        });
        if !a.visible {
            a.expanded = None;
            if app.windows().contains(&id) {
                app.close_window(id)
            }
            a.feed.hwnd.store(0, Relaxed);
            if let Some(hud) = &a.attached {
                hud.set_draft_window(0);
            }
        } else if !app.windows().contains(&id) {
            a.place = Some(!a.request);
            app.open_window(id, Assist::options().focused(a.request));
        } else if a.request {
            a.place = None;
            overlay_ocr::companion::summon_draft(hwnd)
        }
        a.request = false;
    }

    pub(crate) fn draft_launcher(&mut self, ui: &mut Ui) {
        ui.row().items_center().gap(8).children(|ui| {
            if ui.button("打开选人窗口").clicked() {
                if cfg!(windows) {
                    self.draft.request = true;
                    self.draft.feed.notify();
                } else {
                    ui.open_window(cpui::Window::named("draft"), Assist::options());
                }
            }
        });
    }
    pub(crate) fn game_window_controls(&mut self, ui: &mut Ui) {
        ui.row().items_center().gap(8).children(|ui| {
            if cfg!(windows) {
                use overlay_ocr::companion::Mode::Game;
                if ui
                    .button(if Hud::hidden(Game) {
                        "局内显示"
                    } else {
                        "局内隐藏"
                    })
                    .ghost()
                    .clicked()
                {
                    Hud::toggle_hidden(Game)
                }
                if ui
                    .button(if Hud::folded(Game) {
                        "展开"
                    } else {
                        "折叠"
                    })
                    .ghost()
                    .clicked()
                {
                    Hud::toggle_fold(Game)
                }
            }
        });
    }
    pub(crate) fn draft_window(&mut self, ui: &mut Ui) {
        #[cfg(windows)]
        {
            use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(RawWindowHandle::Win32(w)) = ui.window_handle().map(|h| h.as_raw()) {
                let hwnd = w.hwnd.get();
                self.draft
                    .feed
                    .hwnd
                    .store(hwnd, std::sync::atomic::Ordering::Relaxed);
                if let Some(hud) = &self.draft.attached {
                    hud.set_draft_window(hwnd);
                }
                let place = self.draft.place;
                let p = overlay_ocr::companion::place_draft(
                    hwnd,
                    place == Some(true),
                    place.and(self.draft.position),
                );
                if p.is_some() {
                    self.draft.position = p;
                    self.draft.place = None
                }
            }
        }
        if ui.key_pressed(cpui::Key::Escape) {
            self.draft.dismiss();
            ui.request_close();
            return;
        }
        if self.draft.folded && ui.window_maximized() {
            ui.set_window_maximized(false);
        } else if self.draft.folded && self.draft.expanded.is_none() {
            let size = ui.window_size();
            self.draft.expanded = Some(size);
            ui.set_window_size(size.0, 172);
        } else if !self.draft.folded
            && let Some((w, h)) = self.draft.expanded.take()
        {
            ui.set_window_size(w, h);
        }
        if !cfg!(test) {
            self.icons
                .poll(ui, &self.dict.patch_version, self.network.saved.clone());
        }
        ui.request_repaint_after(Duration::from_millis(200));
        self.ensure_draft_book();
        let cache = self.draft.cache.take().unwrap();
        let data = self.draft.feed.read();
        self.render_draft(ui, &cache.1, data.as_ref());
        self.draft.cache = Some(cache);
    }
    pub(crate) fn send_draft_action(&self, draft: &Draft, action: league_bridge::DraftAction) {
        self.draft.manual.borrow_mut().submit((draft.game, draft.current), action, |cmd| {
            self.worker.as_ref().is_some_and(|w| {
                let feed = self.draft.feed.clone();
                w.commands.send_direct(cmd, move || feed.notify());
                true
            })
        });
    }

    fn draft_spells(&self, ui: &mut Ui, draft: &Draft) {
        let Some(hero) = self.band_rows().iter().find(|h| h.id == draft.current) else {
            return;
        };
        let rows = top_spells(hero);
        if rows.is_empty() {
            return;
        }
        ui.text("召唤师技能").text_size(12).muted();
        let t = ui.theme();
        ui.row().w_fill().gap(4).children(|ui| {
            for (ids, r) in rows {
                let (_, response) = ui
                    .column()
                    .w_fill()
                    .items_center()
                    .rounded(6)
                    .p(3)
                    .gap(2)
                    .bg(t.background)
                    .hover(|s| s.bg(t.border))
                    .children_with_response(|ui| {
                        ui.row().gap(3).children(|ui| {
                            for id in ids {
                                self.icon(ui, "spell", id, 22);
                            }
                        });
                        ui.text(format!("胜 {:.1}%", r.win_rate))
                            .text_size(12)
                            .font_semibold();
                        if let Some(rate) = r.pick_rate {
                            ui.text(format!("选 {rate:.1}%")).text_size(11).muted();
                        }
                    });
                if response.clicked() {
                    self.send_draft_action(draft, league_bridge::DraftAction::Spells(ids));
                }
            }
        });
    }

    fn render_draft(&mut self, ui: &mut Ui, book: &Book, live: Option<&Draft>) {
        self.draft.manual.borrow_mut().poll(live.map(|d| (d.game, d.current)));
        let sheet = self.balance_sheet();
        let adjustments = |id| {
            crate::metaui::balance_lines(sheet.get(&id).map_or("", String::as_str))
                .collect::<Vec<_>>().join("\n")
        };
        ui.set_appearance(self.mode);
        let t = ui.theme();
        let preview;
        let d = if let Some(d) = live {
            d
        } else {
            let bench = lookup_order(&book.heroes);
            preview = Draft {
                side: None,
                team: vec![],
                game: 0,
                current: 0,
                bench,
                cards: vec![],
            };
            &preview
        };
        let preferred = live.and_then(|_| book.preferred(d));
        if self
            .draft
            .focus
            .is_some_and(|id| !d.bench.contains(&id) && !d.cards.contains(&id))
        {
            self.draft.focus = None;
        }
        let mut focus = self.draft.focus;
        ui.column()
            .fill()
            .bg(t.background)
            .p(12)
            .gap(8)
            .children(|ui| {
                ui.row().w_fill().h(36).drag_window().items_center().gap(4).children(|ui| {
                    crate::title_icon(ui);
                    ui.text("选人").font_semibold();
                    use league_bridge::DraftSide;
                    let side = live.filter(|_| self.automation.show_draft_side).and_then(|d| d.side);
                    if ui.window_size().0 >= 370. {
                        match side {
                            Some(DraftSide::Blue) => ui.text("蓝方 · 左下").text_color(t.accent),
                            Some(DraftSide::Red) => ui.text("红方 · 右上").text_color(t.danger),
                            None => ui.text(if live.is_some() { "海克斯大乱斗" } else { "英雄速查" }),
                        }
                        .font_bold()
                        .text_size(12);
                    }
                    if live.is_some() && !self.draft.folded && !d.bench.is_empty() {
                        if ui
                            .button(if self.draft.comparison {
                                "返回"
                            } else {
                                "比较"
                            })
                            .ghost()
                            .clicked()
                        {
                            self.draft.comparison ^= true;
                        }
                    }
                    if ui.window_size().0 >= 460. {
                        ui.text(crate::BAND_NAMES[self.band]).muted().text_size(12);
                    }
                    ui.spacer();
                    if ui
                        .button(if self.draft.folded {
                            "+"
                        } else {
                            "−"
                        })
                        .ghost().w(27)
                        .clicked()
                    {
                        self.draft.folded = !self.draft.folded
                    }
                    if ui.button("—").ghost().w(27).clicked() {
                        ui.minimize_window();
                    }
                    let maximized = ui.window_maximized();
                    if ui.button(if maximized { "❐" } else { "□" }).ghost().w(27).clicked() {
                        self.draft.folded = false;
                        if let Some((w, h)) = self.draft.expanded.take() {
                            ui.set_window_size(w, h);
                        }
                        ui.set_window_maximized(!maximized);
                    }
                    if ui.button("×").ghost().w(27).clicked() {
                        self.draft.dismiss();
                        ui.request_close();
                    }
                });
                if let Some((action, reason)) = &self.draft.manual.borrow().failure {
                    let label = match action {
                        DraftAction::Swap(id) => format!("换入{}", self.hero_label(*id)),
                        DraftAction::Spells(_) => "同步双召".into(),
                    };
                    ui.text(format!("{label}失败，{reason}")).text_size(12).text_color(t.danger);
                }
                if self.draft.comparison
                    && !self.draft.folded
                    && live.is_some()
                    && !d.bench.is_empty()
                {
                    ui.scroll().fill().pr(10).gap(8).children(|ui| {
                        let width = ui.available_width() as i32;
                        self.draft_comparison(ui, width, d);
                    });
                    return;
                }
                let current_name = self.champion_personal_name(d.current).map(str::to_owned);
                let folded = self.draft.folded;
                let issue = self.worker.as_ref().filter(|_| live.is_none()).and_then(|w| {
                    draft_issue(w.match_stage(), || w.draft_issue())
                });
                let mut detail = |ui: &mut Ui, id, label: &str, current: bool| {
                    let h = book.heroes.get(&id);
                    ui.column()
                        .w_fill()
                        .p(10)
                        .rounded(9)
                        .border(1, if current { t.accent } else { t.border })
                        .bg(t.surface)
                        .gap(5)
                        .children(|ui| {
                            ui.row().w_fill().items_center().gap(7).children(|ui| {
                                self.icons
                                    .draft_portrait(ui, id, h.map_or("?", |h| &h.name), 42);
                                ui.column().gap(2).children(|ui| {
                                    ui.text(h.and_then(|h| h.rank).map_or_else(
                                        || label.to_string(),
                                        |rank| format!("{label} · #{rank}"),
                                    ))
                                    .text_size(12)
                                    .muted();
                                    ui.text(
                                        compact_name(h.map_or(
                                            if id > 0 {
                                                "英雄待同步"
                                            } else {
                                                "等待选择"
                                            },
                                            |h| &h.name,
                                        ))
                                        .0,
                                    )
                                    .font_bold()
                                    .text_size(17);
                                });
                                ui.spacer();
                                if let Some((rate, n)) = h.and_then(|h| h.stat) {
                                    ui.column().gap(1).children(|ui| {
                                        ui.text(format!("{rate:.1}%"))
                                            .text_size(18)
                                            .font_bold()
                                            .text_color(t.accent);
                                        ui.text(crate::games_label(n))
                                            .tooltip(format!("{n} 场"))
                                            .muted()
                                            .text_size(12);
                                    });
                                }
                            });
                            if let Some(h) = h
                                && !self.draft.folded
                            {
                                let balance = adjustments(id);
                                if let Some(summary) = balance.lines().next() {
                                    ui.row().w_fill().items_center().gap(5).children(|ui| {
                                        let mut compact = t;
                                        compact.control_height = 24.;
                                        if ui.with_theme(compact, |ui| {
                                            ui.button("平衡 ›").ghost().clicked()
                                        }) {
                                            self.draft.balance = Some(id);
                                            ui.open_dialog("draft-balance");
                                        }
                                        ui.flow().w_fill().items_center().gap(7).children(|ui| {
                                            for part in summary.split(" · ") {
                                                ui.text(part).text_size(12).tooltip(balance.as_str());
                                            }
                                        });
                                    });
                                }
                                if !h.build.is_empty() {
                                    ui.row().items_center().gap(5).children(|ui| {
                                        ui.text("出装").muted().text_size(12);
                                        for (index, (key, name)) in h.build.iter().enumerate() {
                                            if index > 0 {
                                                ui.text("→").muted().text_size(12);
                                            }
                                            if (ui.window_size().0 >= 360.0
                                                || name.chars().count() <= 5)
                                                && let Some(image) =
                                                    self.icons.cached_draft_item(*key)
                                            {
                                                ui.image(image).size(20, 20);
                                            }
                                            ui.text(compact_name(name).0)
                                                .text_size(13)
                                                .tooltip(name);
                                        }
                                    });
                                }
                                if let Some(name) = &h.augment {
                                    ui.row().items_center().gap(5).children(|ui| {
                                        ui.text("常见强化").muted().text_size(12);
                                        ui.text(name).text_size(13);
                                    });
                                }
                            }
                            if current && !self.draft.folded {
                                self.draft_spells(ui,d);
                            }
                        });
                };
                if live.is_some() {
                    detail(ui, d.current, current_name.as_deref().unwrap_or("当前英雄"), true);
                } else {
                    ui.text(issue.as_deref().unwrap_or("进入海克斯大乱斗选人后同步备选席"))
                        .muted()
                        .text_size(13);
                }
                if folded {
                    return;
                }
                if let Some(id) = focus {
                    detail(
                        ui,
                        id,
                        if live.is_some() {
                            "对比英雄"
                        } else {
                            "英雄详情"
                        },
                        false,
                    );
                }
                if live.is_some() && d.bench.is_empty() && d.cards.is_empty() {
                    ui.text("在客户端抽取英雄卡或等待队友换下英雄")
                        .muted()
                        .text_size(12);
                }
                if book.heroes.values().all(|h| h.stat.is_none()) {
                    ui.text("在主窗同步英雄数据，查看胜率和出装").muted();
                }
                ui.scroll().fill().pr(10).gap(5).children(|ui| {
                    for (label, list) in [
                        (
                            if live.is_some() {
                                "备选席"
                            } else {
                                "英雄胜率"
                            },
                            &d.bench,
                        ),
                        ("英雄卡", &d.cards),
                    ] {
                        if list.is_empty() {
                            continue;
                        }
                        ui.text(format!("{label}  ·  {}", list.len()))
                            .font_semibold();
                        for (index, &id) in list.iter().enumerate() {
                            let selected = focus == Some(id);
                            ui.row()
                                .items_center()
                                .w_fill()
                                .p(5)
                                .gap(6)
                                .rounded(7)
                                .bg(t.surface)
                                .border(1, if selected { t.accent } else { t.border })
                                .children(|ui| {
                                    if id <= 0 {
                                        ui.text(format!("{:02}  空位", index + 1)).muted();
                                        return;
                                    }
                                    let hero = book.heroes.get(&id);
                                    if let Some(rank) = hero.and_then(|h| h.rank) {
                                        ui.text(format!("#{rank}"))
                                            .text_color(t.accent)
                                            .text_size(12);
                                    }
                                    let title = hero.map_or("待同步", |h| &h.name);
                                    self.icons.draft_portrait(ui, id, title, 30);
                                    let (name, full) = compact_name(title);
                                    if ui
                                        .button(name)
                                        .ghost()
                                        .when_some(full, |el, s| el.tooltip(s))
                                        .clicked()
                                    {
                                        focus = (!selected).then_some(id)
                                    }
                                    ui.spacer();
                                    if let Some((r, n)) = hero.and_then(|h| h.stat) {
                                        ui.text(if n < 100 {
                                            format!("{r:.0}% 少样本")
                                        } else {
                                            format!("{r:.1}%")
                                        })
                                        .font_semibold()
                                        .text_size(13)
                                        .tooltip(format!("{n} 场"));
                                    }
                                    if self.automation.pool.contains(&id) {
                                        ui.text("本命").text_color(t.accent).text_size(12);
                                    }
                                    if live.is_some() && id != d.current && ui.button("换").ghost().clicked() {
                                        self.send_draft_action(d, league_bridge::DraftAction::Swap(id));
                                    }
                                    if preferred == Some(id) {
                                        ui.text("优选").text_color(t.accent).text_size(12);
                                    }
                                });
                        }
                    }
                });
            });
        self.draft.focus = focus;
        self.draft_tips(
            ui,
            live.map(|d| d.current).filter(|&v| v > 0),
            live.map_or(&[], |d| d.bench.as_slice()),
        );
        if let Some(id) = self.draft.balance {
            let balance = adjustments(id);
            if !self.draft.folded
                && (d.current == id || focus == Some(id))
                && !balance.is_empty()
                && let Some(hero) = book.heroes.get(&id)
            {
                let width = (ui.window_size().0 - 20.).clamp(260., 410.);
                ui.sheet("draft-balance")
                    .title(format!("{} · 平衡调整", hero.name))
                    .size(width)
                    .children(|ui| {
                        ui.row().w_fill().items_center().children(|ui| {
                            ui.text(format!("海克斯大乱斗 · {}", self.meta.patch_version))
                                .muted();
                            ui.spacer();
                            if ui.button("返回").clicked() {
                                ui.close_dialog("draft-balance");
                            }
                        });
                        ui.scroll().fill().gap(9).children(|ui| {
                            for line in balance.lines() {
                                ui.text(line).w_fill().text_size(13);
                            }
                        });
                    });
            } else {
                ui.close_dialog("draft-balance");
                self.draft.balance = None;
            }
        }
    }
}

#[test]
fn draft_attached_without_popup() -> crate::Result<()> {
    use overlay_ocr::companion::Slot;
    let mut app = Dashboard::load(crate::Storage::open(":memory:")?, String::new())?;
    app.tips.auto = false;
    app.meta = Default::default();
    let cb = app.draft.feed.listener();
    cb(Some(Draft {
        side: None,
        game: 0,
        current: 777,
        team: vec![(0, false), (777, true)],
        bench: vec![0, 777],
        cards: vec![],
    }));
    let data = app.draft.feed.read().unwrap();
    assert!(app.attached_frame(&data).draft.is_empty());
    let mut hero = meta_data::sample().champions.remove(0);
    hero.id = data.current;
    hero.games = 100;
    hero.tier = "A".into();
    hero.win_rate = 51.;
    app.meta.patch_version = "16.24".into();
    app.meta.champions.push(hero);
    for (auto, visible) in [(false, false), (true, true), (true, false)] {
        app.tips.auto = auto;
        app.draft.route(Some(data.game), auto, false, None, || panic!());
        assert_eq!(app.draft.visible, visible);
        let frame = app.attached_frame(&app.draft.feed.read().unwrap());
        assert_eq!(frame.draft.len(), 2);
        assert_eq!(frame.draft[0].slot, Slot::Bench(1));
        assert_eq!(frame.draft[1].slot, Slot::Team(1));
        assert!(frame.draft[1].me);
        if visible {
            app.draft.dismiss();
        }
    }
    cb(None);
    assert!(app.draft.feed.read().is_none());
    Ok(())
}

#[test]
fn draft_session_number() {
    let mut a = Assist::default();
    a.advance(Some(0), false);
    a.visible = true;
    a.folded = true;
    a.comparison = true;
    a.focus = Some(7);
    a.advance(Some(12345), false);
    assert!(a.visible && a.folded && a.comparison && a.focus == Some(7));
    for next in [None, Some(12345)] {
        let mut a = Assist::default();
        a.advance(Some(0), true);
        a.dismiss();
        a.advance(next, true);
        assert!(!a.visible);
        assert_eq!(a.dismissed, next);
        if next.is_none() {
            a.advance(Some(0), true);
            assert!(a.visible);
        }
    }
}

#[test]
fn draft_lifecycle() {
    let mut a = Assist::default();
    assert!(!Assist::options().focused);
    a.advance(Some(1), true);
    assert!(a.visible);
    a.folded = true;
    a.advance(Some(1), true);
    assert!(a.visible && a.folded);
    a.dismiss();
    for game in [Some(1), None, Some(1)] {
        a.advance(game, true);
        assert!(!a.visible);
    }
    a.request = true;
    a.advance(Some(1), true);
    a.request = false;
    assert!(a.visible && !a.folded);
    a.dismiss();
    a.advance(Some(2), true);
    assert!(a.visible);
    a.advance(None, true);
    assert!(!a.visible);
    a.advance(Some(3), false);
    assert!(!a.visible);
}
#[test]
fn draft_content_clicks() -> crate::Result<()> {
    struct Preview(Dashboard, Book, Draft);
    impl cpui::App for Preview {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.render_draft(ui, &self.1, Some(&self.2))
        }
    }
    for (n, w, h, dark) in [
        (10, 374, 632, false),
        (12, 320, 520, true),
        (42, 420, 710, true),
    ] {
        let mut app = Preview(
            Dashboard::load(crate::Storage::open(":memory:")?, String::new())?,
            fixture(),
            Draft {
                side: None,
                team: vec![],
                game: 1,
                current: 2,
                bench: (1..=n).collect(),
                cards: vec![15, 16],
            },
        );
        app.0.mode = if dark {
            cpui::Appearance::Dark
        } else {
            cpui::Appearance::Light
        };
        app.0.automation.pool = vec![1];
        app.1.heroes.get_mut(&3).unwrap().name = "非常长的英雄名称用来验证".into();
        let mut buf = cpui::Offscreen::new(w as f32, h as f32, 1.)?;
        let mut ctx = cpui::Context::new(palette(dark));
        ctx.set_themes(palette(false), palette(true));
        for label in [app.1.heroes[&1].name.as_str(), "−", "+"].map(String::from) {
            for _ in 0..4 {
                ctx.frame(&mut buf, &mut app);
            }
            if label == "−" {
                let tree = ctx.accessibility();
                for button in ["−", "—", "□", "×"] {
                    let bounds = tree.nodes.iter()
                        .find(|(_, n)| n.label().or(n.value()) == Some(button))
                        .and_then(|(_, n)| n.bounds()).expect(button);
                    assert!(bounds.x0 >= 0. && bounds.x1 <= w as f64, "{button} {bounds:?}");
                }
            }
            if label == "−"
                && let Ok(dir) = std::env::var("DRAFT_PREVIEW")
            {
                let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                ppm.extend(
                    buf.snapshot()
                        .pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                );
                std::fs::write(format!("{dir}/draft-{n}.ppm"), ppm)?;
            }
            let b = ctx
                .accessibility()
                .nodes
                .iter()
                .find(|(_, node)| node.label().or(node.value()) == Some(&label))
                .and_then(|(_, node)| node.bounds())
                .expect(&label);
            ctx.input.pointer = Some((((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32));
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = false;
            ctx.input.released = true;
            ctx.frame(&mut buf, &mut app);
            assert_eq!(app.0.draft.focus, Some(1));
            assert_eq!(app.0.draft.folded, label == "−");
        }
    }
    Ok(())
}

#[cfg(all(test, windows, feature = "draft-ci"))]
include!("draft_probe.rs");

#[test]
fn draft_summon_routes() {
    let mut a = Assist::default();
    a.route(Some(1), true, false, None, || panic!());
    assert!(a.visible && !a.request);
    a.route(Some(1), true, false, Some(false), || panic!());
    assert!(a.folded);
    a.route(Some(1), true, false, Some(true), || false);
    assert!(a.visible && a.request && !a.folded);
    a.request = false;
    a.route(Some(1), true, false, Some(true), || true);
    assert!(!a.visible && a.dismissed == Some(1));
    a.request = true;
    a.route(Some(1), true, false, None, || panic!());
    assert!(a.visible && a.dismissed.is_none());
    a.route(Some(1), true, true, Some(true), || panic!());
    assert!(!a.visible && !a.request && a.game.is_none());
    a.request = true;
    a.route(None, false, false, None, || panic!());
    assert!(a.visible && a.game.is_none());
}

#[test]
fn draft_feed_yone_offscreen() -> crate::Result<()> {
    struct Preview(Dashboard);
    impl cpui::App for Preview {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.draft_window(ui);
        }
    }
    let mut app = Preview(Dashboard::load(crate::Storage::open(":memory:")?, String::new())?);
    let cb = app.0.draft.feed.listener();
    let mut ctx = cpui::Context::new(palette(false));
    let mut buf = cpui::Offscreen::new(374., 632., 1.)?;
    for (game, auto, started, expected) in [
        (1, false, false, false),
        (1, true, false, true),
        (1, true, false, false),
        (0, true, false, false),
        (1, true, false, false),
        (2, true, false, true),
        (2, true, true, false),
    ] {
        cb((game != 0).then(|| Draft {
            side: Some(if game == 1 { league_bridge::DraftSide::Red } else { league_bridge::DraftSide::Blue }),
            game,
            current: 777,
            team: vec![(54, false), (777, true), (110, false), (26, false), (236, false)],
            bench: vec![1, 7, 22, 99, 157, 64],
            cards: vec![],
        }));
        let a = &mut app.0.draft;
        a.route(a.feed.read().map(|d| d.game), auto, started, None, || panic!());
        println!("draft game={game} auto={auto} started={started} visible={}", a.visible);
        assert_eq!(a.visible, expected);
        if expected {
            for enabled in [true, false, true] {
                app.0.automation.show_draft_side = enabled;
                for _ in 0..3 { ctx.frame(&mut buf, &mut app); }
                let tree = ctx.accessibility();
                for (g, label) in [(1, "红方 · 右上"), (2, "蓝方 · 左下")] {
                    let count = tree.nodes.iter().filter(|(_, n)| n.label().or(n.value()) == Some(label)).count();
                    assert_eq!(count, usize::from(enabled && game == g));
                }
            }
            for _ in 0..3 { ctx.frame(&mut buf, &mut app); }
            let tree = ctx.accessibility();
            for label in ["永恩", "封魔剑魂"] {
                assert!(tree.nodes.iter().any(|(_, n)| n.label().or(n.value()) == Some(label)));
            }
            if game == 1 {
                if let Ok(dir) = std::env::var("DRAFT_PREVIEW") {
                    let mut ppm = b"P6\n374 632\n255\n".to_vec();
                    ppm.extend(buf.snapshot().pixels.iter().flat_map(|p| {
                        [(p >> 16) as u8, (p >> 8) as u8, *p as u8]
                    }));
                    std::fs::write(format!("{dir}/yone.ppm"), ppm)?;
                }
                app.0.draft.dismiss();
            }
        }
    }
    Ok(())
}

fn draft_issue(stage: league_bridge::MatchStage, read: impl FnOnce() -> Option<String>) -> Option<String> {
    (stage == league_bridge::MatchStage::Draft).then(read).flatten()
}

#[test]
fn draft_issue_only_in_draft() {
    use league_bridge::MatchStage::*;
    let reason = "当前模式（队列 450）非海克斯大乱斗";
    assert_eq!(draft_issue(Draft, || Some(reason.into())).as_deref(), Some(reason));
    assert_eq!(draft_issue(Draft, || None), None);
    assert_eq!(draft_issue(Idle, || panic!()), None);
}
