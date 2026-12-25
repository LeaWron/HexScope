include!("older_ui.rs");
type GameKey = (String, i64);
#[derive(Default)]
pub(super) struct PlayerTabs {
    parked: Vec<PlayerView>,
    active: usize,
    resume: usize,
    size: usize,
    number: usize,
    blank: bool,
    dirty: bool,
    initialized: bool,
    pages: Paging,
}
struct PlayerView {
    pages: Paging,
    extra: Vec<MatchRecord>,
    fallback: Option<GameKey>,
    game: Option<GameKey>,
    player: Option<String>,
    query: String,
    profile: Option<PlayerProfile>,
    origin: Option<GameKey>,
    live: bool,
    filter: String,
    dimension: usize,
    band: usize,
    all: bool,
    size: usize,
    blank: bool,
    dirty: bool,
    status: String,
}
impl Dashboard {
    fn game_key(&self, i: usize) -> Option<GameKey> {
        self.games
            .get(i)
            .map(|m| (m.platform_id.clone(), m.game_id))
    }
    fn locate_game(&self, k: &GameKey) -> Option<usize> {
        self.games
            .iter()
            .position(|m| m.platform_id == k.0 && m.game_id == k.1)
    }
    fn park(&mut self) {
        let game = self.game_key(self.index);
        let extra = self.detach();
        let view = PlayerView {
            game,
            extra,
            fallback: self.game_key(self.index),
            pages: std::mem::take(&mut self.players.pages),
            player: self.selected.take(),
            query: std::mem::take(&mut self.queries[1]),
            profile: self.profile.take(),
            origin: self.origin.take().and_then(|i| self.game_key(i)),
            live: std::mem::take(&mut self.from_live),
            filter: std::mem::take(&mut self.filter),
            dimension: std::mem::take(&mut self.tab),
            band: self.detail_band.replace(0),
            all: self.all_metrics.replace(false),
            size: self.players.size,
            blank: self.players.blank,
            dirty: self.players.dirty,
            status: std::mem::take(&mut self.status),
        };
        self.players.parked.insert(self.players.active, view);
        self.players.active = self.players.parked.len();
        self.clear_view();
    }
    fn clear_view(&mut self) {
        self.detach();
        self.players.pages = Paging::default();
        self.profile = None;
        self.selected = None;
        self.chart = None;
        self.origin = None;
        self.previous_player = None;
        self.from_live = false;
        self.filter.clear();
        self.queries[1].clear();
        self.status.clear();
        self.tab = 0;
        self.detail_band.set(0);
        self.all_metrics.set(false);
        self.players.size = 20;
        self.players.number = 0;
        self.players.blank = true;
        self.players.dirty = false;
    }
    pub(super) fn reset_players(&mut self) {
        self.detach();
        self.players = PlayerTabs::default();
        self.clear_view();
        self.players.blank = true;
        self.index = 0;
        self.analyze();
    }
    fn activate(&mut self, n: usize) {
        let v = self.players.parked.remove(n);
        self.clear_view();
        self.players.active = n;
        if !v
            .pages
            .invalid(self.automation.history, self.automation.archive)
        {
            self.players.pages = v.pages;
            self.players.pages.temporary.clear();
            for m in v.extra {
                let key = (m.platform_id.clone(), m.game_id);
                if self.locate_game(&key).is_none() {
                    self.players.pages.temporary.insert(key);
                    self.games.push(m);
                }
            }
            if !self.players.pages.temporary.is_empty() {
                self.games
                    .sort_by_key(|m| std::cmp::Reverse(m.game_creation));
            }
        }
        let found = v
            .game
            .as_ref()
            .and_then(|k| self.locate_game(k))
            .or_else(|| v.fallback.as_ref().and_then(|k| self.locate_game(k)));
        let valid = found.filter(|&i| {
            v.player
                .as_ref()
                .is_none_or(|id| self.games[i].participants.iter().any(|p| p.puuid == *id))
        });
        if valid.is_none() && v.player.is_some() {
            self.clear_view();
            return;
        }
        self.index = valid.unwrap_or(0);
        self.selected = v.player;
        self.queries[1] = v.query;
        self.origin = v.origin.as_ref().and_then(|k| self.locate_game(k));
        self.from_live = v.live;
        self.filter = v.filter;
        self.tab = v.dimension;
        self.detail_band.set(v.band);
        self.all_metrics.set(v.all);
        self.players.size = v.size;
        self.players.blank = v.blank;
        self.players.dirty = v.dirty;
        if v.dirty {
            self.profile = v.profile;
            self.status = v.status;
        }
        self.analyze();
    }
    pub(super) fn leave_players(&mut self) {
        self.players.resume = self.players.active;
        self.park();
    }
    pub(super) fn resume_players(&mut self) {
        if !self.players.parked.is_empty() {
            self.activate(self.players.resume.min(self.players.parked.len() - 1));
        }
    }
    pub(super) fn edit_search(&mut self, old: String) {
        if self.players.dirty {
            let new = std::mem::replace(&mut self.queries[1], old);
            self.park();
            self.queries[1] = new;
        }
        self.detach();
        self.players.pages = Paging::default();
        self.players.blank = true;
        self.index = 0;
        self.selected = None;
        self.profile = None;
        self.previous_player = None;
        self.status.clear();
    }
    fn existing(&self, i: usize, id: &str) -> Option<usize> {
        self.players.parked.iter().position(|v| {
            v.player.as_deref() == Some(id)
                && v.game
                    .as_ref()
                    .is_some_and(|k| k.0 == self.games[i].platform_id)
        })
    }
    fn strip(&mut self, ui: &mut Ui) {
        let mut switch = None;
        let mut close = None;
        let mut add = false;
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            ui.scroll().both_axes().w_fill().h(42).children(|ui| {
                ui.row().gap(5).items_center().children(|ui| {
                    for n in 0..=self.players.parked.len() {
                        let active = n == self.players.active;
                        let (i, id, q, dirty) =
                            if active {
                                (
                                    Some(self.index),
                                    self.selected.as_ref(),
                                    &self.queries[1],
                                    self.players.dirty,
                                )
                            } else {
                                let v =
                                    &self.players.parked[n - usize::from(n > self.players.active)];
                                (
                                    v.game.as_ref().and_then(|k| self.locate_game(k)).or_else(
                                        || v.fallback.as_ref().and_then(|k| self.locate_game(k)),
                                    ),
                                    v.player.as_ref(),
                                    &v.query,
                                    v.dirty,
                                )
                            };
                        let (label, tip) = i
                            .and_then(|i| self.games.get(i))
                            .and_then(|m| {
                                let p = m.participants.iter().find(|p| Some(&p.puuid) == id)?;
                                Some((
                                    short_name(p),
                                    format!(
                                        "{} · {}",
                                        name(p),
                                        crate::region_label(&m.platform_id)
                                    ),
                                ))
                            })
                            .unwrap_or_else(|| {
                                (
                                    if q.is_empty() {
                                        "查询玩家".into()
                                    } else {
                                        q.chars().take(16).collect()
                                    },
                                    q.clone(),
                                )
                            });
                        if ui
                            .button(format!(
                                "{}{}{}",
                                if active { "● " } else { "" },
                                label,
                                if dirty { " *" } else { "" }
                            ))
                            .tooltip(tip)
                            .clicked()
                        {
                            switch = Some(n)
                        }
                        if !dirty && ui.button("×").tooltip("关闭页签").clicked() {
                            close = Some(n)
                        }
                    }
                });
            });
            add = ui.button("＋ 查询玩家").clicked();
        });
        if add {
            self.park()
        } else if let Some(n) = switch.filter(|n| *n != self.players.active) {
            self.park();
            self.activate(n)
        } else if let Some(n) = close {
            if n == self.players.active {
                self.clear_view();
                if n > 0 || !self.players.parked.is_empty() {
                    self.activate(n.saturating_sub(1))
                }
            } else {
                self.players
                    .parked
                    .remove(n - usize::from(n > self.players.active));
                if n < self.players.active {
                    self.players.active -= 1
                }
            }
        }
    }
    pub(super) fn review(&mut self, ui: &mut Ui) {
        if !self.players.initialized {
            self.players.initialized = true;
            if self.selected.is_none()
                && self.queries[1].is_empty()
                && (!self.players.blank || self.connected.is_some())
                && let Some(i) = self
                    .games
                    .iter()
                    .position(|m| m.participants.iter().any(|p| self.mine(m, p)))
            {
                self.index = i;
                self.selected = Some(self.account.clone());
            }
        }
        self.strip(ui);
        if self.players.blank && self.selected.is_none() && self.queries[1].trim().is_empty() {
            ui.heading("输入昵称#编号或英雄查询战绩");
            return;
        }
        self.review_body(ui);
    }
}
#[test]
fn player_paging_clicks() -> Result<()> {
    struct Review(Dashboard);
    impl App for Review {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.review(ui)
        }
    }
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    app.page = 2;
    let mut fixture = app.games[0].clone();
    for (i, p) in fixture.participants.iter_mut().enumerate() {
        p.riot_name = if i < 2 {
            "旅人".into()
        } else {
            format!("队员{i}")
        };
        p.riot_tag = format!("00{i}");
        p.puuid = format!("fixture-{i}");
    }
    app.games = (1..=45)
        .rev()
        .map(|id| {
            let mut m = fixture.clone();
            m.game_id = id;
            m.game_creation = id * 1000;
            m
        })
        .collect();
    app.inspect(0, "fixture-0".into());
    let mut view = Review(app);
    let mut buf = cpui::Offscreen::new(960., 720., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    macro_rules! draw {
        () => {
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut view);
            }
        };
    }
    macro_rules! click {
        ($token:expr) => {{
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    n.label()
                        .or(n.value())
                        .filter(|s| s.contains($token))
                        .and_then(|_| n.bounds())
                })
                .nth(
                    if $token == "×"
                        && !view.0.players.dirty
                        && view.0.players.parked.iter().all(|v| !v.dirty)
                    {
                        1
                    } else {
                        0
                    },
                )
                .expect($token);
            ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
            ctx.frame(&mut buf, &mut view);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut view);
            ctx.input.down = false;
            ctx.input.released = true;
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut view);
            }
        }};
    }
    draw!();
    click!("旅人#001");
    assert_eq!(view.0.selected.as_deref(), Some("fixture-1"));
    click!("旅人#000");
    assert_eq!(view.0.selected.as_deref(), Some("fixture-0"));
    click!("旅人#001");
    assert_eq!(view.0.players.parked.len(), 1);
    click!("×");
    assert_eq!(view.0.players.parked.len(), 0);
    assert_eq!(view.0.selected.as_deref(), Some("fixture-0"));
    click!("20 项");
    click!("10 项");
    assert_eq!(view.0.players.size, 10);
    click!("10 项");
    click!("50 项");
    assert_eq!(view.0.players.size, 50);
    click!("50 项");
    click!("20 项");
    click!("上页");
    assert_eq!(view.0.index, 0);
    click!("下页");
    assert_eq!(view.0.index, 20);
    click!("下页");
    assert_eq!(view.0.index, 40);
    click!("下页");
    assert_eq!(view.0.index, 40);
    click!("上页");
    assert_eq!(view.0.index, 20);
    view.0.profile.as_mut().unwrap().note = "draft".into();
    view.0.players.dirty = true;
    click!("＋ 查询玩家");
    view.0.queries[1] = "旅人".into();
    draw!();
    click!("旅人#001");
    assert_eq!(view.0.selected.as_deref(), Some("fixture-1"));
    let restore = view.0.archive_navigation();
    fixture.game_id = 46;
    fixture.game_creation = 46000;
    view.0.games.insert(0, fixture);
    view.0.refresh_archive(restore);
    draw!();
    click!("旅人#000");
    assert_eq!(view.0.index, 21);
    assert_eq!(view.0.players.number, 1);
    assert_eq!(view.0.profile.as_ref().unwrap().note, "draft");
    if let Some(dir) = std::env::var_os("TABS_QA") {
        let mut bytes = b"P6\n960 720\n255\n".to_vec();
        bytes.extend(
            buf.snapshot()
                .pixels
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
        );
        std::fs::write(std::path::Path::new(&dir).join("tabs.ppm"), bytes)?;
    }
    click!("旅人#001");
    assert_eq!(view.0.selected.as_deref(), Some("fixture-1"));
    click!("旅人#000");
    click!("＋ 查询玩家");
    view.0.queries[1] = "旅人#001".into();
    draw!();
    assert_eq!(view.0.players.parked.len(), 1);
    click!("×");
    assert_eq!(view.0.selected.as_deref(), Some("fixture-0"));
    assert!(view.0.players.parked.is_empty());
    view.0.apply_events([
        BridgeEvent::Account("fixture-0".into()),
        BridgeEvent::Connected("HN1".into(), "合成".into()),
    ]);
    for g in &mut view.0.games {
        g.platform_id = "HN1".into();
        for p in &mut g.participants {
            p.platform_id = "HN1".into();
        }
    }
    view.0.automation.history = true;
    view.0.automation.archive = false;
    view.0.inspect(1, "fixture-0".into());
    view.0.players.pages.scope = view.0.page_scope();
    view.0.players.pages.simulated = true;
    draw!();
    click!("加载更早战绩");
    let batch = |records, next_offset| {
        Ok(Batch {
            records,
            next_offset,
            end: false,
            archived: false,
        })
    };
    let serial = view.0.players.pages.pending.as_ref().unwrap().serial;
    let local = view.0.games[..20].to_vec();
    view.0.complete_batch(serial, batch(local, 20));
    assert!(view.0.players.pages.note.contains("新增 0"));
    draw!();
    click!("加载更早战绩");
    let next = view.0.players.pages.pending.as_ref().unwrap().serial;
    view.0.complete_batch(serial, Err(PageError::Repeated));
    assert!(view.0.players.pages.pending.is_some());
    let mut older = view.0.games[0].clone();
    older.game_id = 99;
    older.game_creation = 1;
    let mut records = view.0.games[20..38].to_vec();
    records.extend([older.clone(), older]);
    view.0.complete_batch(next, batch(records, 40));
    assert_eq!(view.0.games.len(), 47);
    assert_eq!(view.0.games[46].game_id, 99);
    assert_eq!(view.0.index, 1);
    assert!(view.0.db.get_match_detail("HN1", 99)?.is_none());
    draw!();
    if let Some(dir) = std::env::var_os("TABS_QA") {
        let mut bytes = b"P6\n960 720\n255\n".to_vec();
        bytes.extend(
            buf.snapshot()
                .pixels
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
        );
        std::fs::write(std::path::Path::new(&dir).join("older.ppm"), bytes)?;
    }
    let req = view.0.begin_older_page().unwrap();
    view.0.complete_batch(req.serial, Err(PageError::Failed));
    assert_eq!(view.0.games.len(), 47);
    assert!(!view.0.players.pages.stopped);
    let req = view.0.begin_older_page().unwrap();
    view.0.complete_batch(
        req.serial,
        Ok(Batch {
            records: vec![],
            next_offset: 40,
            end: true,
            archived: false,
        }),
    );
    assert!(view.0.players.pages.note.contains("已到末页"));
    draw!();
    click!("加载更早战绩");
    assert!(view.0.players.pages.pending.is_none());
    view.0.index = 46;
    view.0.park();
    assert_eq!(view.0.games.len(), 46);
    view.0.activate(0);
    assert_eq!(view.0.index, 46);
    view.0.players.pages.error(PageError::Repeated);
    assert!(view.0.players.pages.stopped);
    view.0.players.pages.simulated = false;
    view.0.poll_pages();
    assert_eq!(view.0.games.len(), 46);
    assert!(view.0.index < 46);
    view.0.players.pages.error(PageError::Forbidden);
    assert!(view.0.players.pages.note.contains("无权"));
    view.0.games[0].participants[1].riot_name = "隐藏".into();
    assert!(!linkable(
        &view.0.games[0],
        &view.0.games[0].participants[1]
    ));
    let pending = view.0.begin_older_page().unwrap();
    view.0.apply_events([BridgeEvent::Account("other".into())]);
    assert!(!view.0.finish_older_page(&pending));
    assert!(view.0.profile.is_none() && view.0.selected.is_none());
    view.0.games.clear();
    draw!();
    click!("＋ 查询玩家");
    assert!(view.0.players.blank);
    assert!(view.0.begin_older_page().is_none());
    Ok(())
}

// An explicit request reserves one page. Only the matching completion
// may release it. Account and region resets drop any pending context.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct OlderPage {
    serial: u64,
    pub account: String,
    pub platform: String,
    pub player: String,
    pub oldest_game: i64,
    pub before_ms: i64,
    pub limit: usize,
}
impl Dashboard {
    pub(super) fn begin_older_page(&mut self) -> Option<OlderPage> {
        if self.page != 2 || self.players.pages.pending.is_some() {
            return None;
        }
        let selected = self.selected.as_ref().filter(|s| !s.is_empty())?;
        let m = self.games.get(self.index)?;
        let account = self.verified_player(m)?;
        let oldest = self.games.iter().rev().find(|g| {
            g.platform_id == m.platform_id && g.participants.iter().any(|p| p.puuid == *selected)
        })?;
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let page = OlderPage {
            serial: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            account: account.into(),
            platform: m.platform_id.clone(),
            player: selected.clone(),
            oldest_game: oldest.game_id,
            before_ms: oldest.game_creation,
            limit: self.players.size.max(10),
        };
        self.players.pages.pending = Some(page.clone());
        Some(page)
    }
    pub(super) fn finish_older_page(&mut self, request: &OlderPage) -> bool {
        if self.players.pages.pending.as_ref() != Some(request) {
            return false;
        }
        self.players.pages.pending = None;
        true
    }
}

#[test]
fn older_page_scope() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    app.page = 2;
    let mut game = app.games[0].clone();
    game.platform_id = "HN1".into();
    let id = game.participants[1].puuid.clone();
    app.games = vec![game];
    app.apply_events([
        BridgeEvent::Account("fixture".into()),
        BridgeEvent::Connected("HN1".into(), "测试".into()),
    ]);
    app.inspect(0, id.clone());
    let request = app.begin_older_page().unwrap();
    assert_eq!(request.player, id);
    assert_eq!(request.limit, 20);
    assert!(app.begin_older_page().is_none());
    assert!(app.finish_older_page(&request));
    let pending = app.begin_older_page().unwrap();
    app.apply_events([BridgeEvent::Connected("HN2".into(), "测试".into())]);
    assert!(!app.finish_older_page(&pending));
    assert!(app.profile.is_none() && app.players.parked.is_empty());
    Ok(())
}

#[test]
fn review_identity_labels() -> Result<()> {
    struct Review(Dashboard);
    impl App for Review {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.review(ui)
        }
    }
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    let mut game = app.games[0].clone();
    game.platform_id = "TEST".into();
    game.queue_id = 2400;
    for (i, p) in game.participants.iter_mut().enumerate() {
        p.platform_id = "TEST".into();
        p.puuid = format!("fixture-{i}");
        p.riot_name = if i < 2 {
            "旅人".into()
        } else {
            format!("玩家{i}")
        };
        p.riot_tag = format!("00{i}");
    }
    app.games = (0..6)
        .map(|i| {
            let mut m = game.clone();
            m.game_id = 100 - i;
            m.game_creation = 1766232000000 - i * 86400000;
            for p in &mut m.participants {
                p.win = (p.team_id == 100) == (i % 2 == 0);
                p.kills = 9 + i;
                p.assists = 12 + i;
            }
            m
        })
        .collect();
    app.apply_events([
        BridgeEvent::Account("fixture-0".into()),
        BridgeEvent::Connected("TEST".into(), "旅人".into()),
    ]);
    let mut view = Review(app);
    let mut buf = cpui::Offscreen::new(1440., 1040., 1.)?;
    for (region, id, expected) in [("TEST", 0, 3), ("TEST", 1, 1), ("OTHER", 1, 0)] {
        view.0
            .apply_events([BridgeEvent::Connected(region.into(), "旅人".into())]);
        view.0.inspect(0, format!("fixture-{id}"));
        for tab in 0..=3 {
            view.0.tab = tab;
            let mut ctx = cpui::Context::new(Theme::light());
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut view);
            }
            let mut marks = 0;
            let mut titles = 0;
            for (_, node) in &ctx.accessibility().nodes {
                let Some(label) = node.label().or(node.value()) else {
                    continue;
                };
                if label.contains("海克斯大乱斗") && node.bounds().unwrap().x0 < 260. {
                    assert!(
                        label.starts_with("海克斯大乱斗 · ") && label.matches('·').count() == 1,
                        "{label}"
                    );
                    titles += 1;
                }
                if label == "我" {
                    marks += 1;
                }
            }
            assert_eq!(titles, 6, "{region} {id} {tab}");
            assert_eq!(marks, expected, "{region} {id} {tab}");
            if id == 0
                && tab == 0
                && let Some(dir) = std::env::var_os("MATCH_STATS_QA")
            {
                let mut bytes = b"P6\n1440 1040\n255\n".to_vec();
                bytes.extend(
                    buf.snapshot()
                        .pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                );
                std::fs::write(std::path::Path::new(&dir).join("preview.ppm"), bytes)?;
            }
        }
    }
    Ok(())
}
