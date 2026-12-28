// Tab identities survive insertion, closing and reordering.
#[derive(Clone, Copy, PartialEq)]
enum Destination {
    Player(u64),
    Match,
    Review,
}

#[derive(Default)]
struct Navigation {
    match_origin: Option<GameKey>,
    serial: u64,
    current: u64,
    trail: Vec<Destination>,
    review: Option<PlayerView>,
    remote: Option<u64>,
    detached: std::collections::HashMap<u64, Lookup>,
    cutoff: Option<GameKey>,
}

impl Dashboard {
    pub(super) fn has_remote_review(&self) -> bool {
        self.players.nav.remote.is_some()
            || self.players.home.review_source.is_some()
            || self
                .players
                .parked
                .iter()
                .any(|v| v.home.review_source.is_some())
    }

    fn remember_match(&mut self) {
        self.players.nav.match_origin = self.game_key(self.index);
        self.players.nav.trail.clear();
        self.players.nav.trail.push(Destination::Match);
    }

    fn remember_player(&mut self) {
        let nav = &mut self.players.nav;
        nav.trail.push(Destination::Player(nav.current));
    }

    fn new_tab_id(&mut self) {
        let nav = &mut self.players.nav;
        nav.serial += 1;
        nav.current = nav.serial;
        nav.cutoff = None;
    }

    fn begin_player(&mut self, region: &str, puuid: &str) -> bool {
        let same = |key: Option<&GameKey>, id: Option<&String>, lookup: &Lookup| {
            if let Some(h) = &lookup.chosen {
                h.id == puuid && platform_code(&h.region) == platform_code(region)
            } else {
                id.is_some_and(|s| s == puuid)
                    && key.is_some_and(|k| platform_code(&k.0) == platform_code(region))
            }
        };
        match self.page {
            2 => {
                if self.players.nav.cutoff.is_none()
                    && same(
                        self.game_key(self.index).as_ref(),
                        self.selected.as_ref(),
                        &self.players.lookup,
                    )
                {
                    return false;
                }
                if self.selected.is_some()
                    || self.players.lookup.chosen.is_some()
                    || self.players.dirty
                    || self.players.waiting
                {
                    self.remember_player();
                    self.park();
                }
            }
            5 => {
                self.leave_review();
                self.players.nav.trail.push(Destination::Review);
            }
            1 => self.remember_match(),
            _ => (),
        }
        self.page = 2;
        if let Some(n) =
            self.players.parked.iter().position(|v| {
                v.cutoff.is_none() && same(v.game.as_ref(), v.player.as_ref(), &v.lookup)
            })
        {
            self.activate(n);
            if self.players.nav.trail.last() == Some(&Destination::Player(self.players.nav.current))
            {
                self.players.nav.trail.pop();
            }
            false
        } else {
            true
        }
    }

    pub(super) fn leave_review(&mut self) {
        if self.players.home.detail {
            let slot = self.players.active;
            self.park();
            self.players.nav.review = Some(self.players.parked.remove(slot));
            self.players.active = self.players.parked.len();
        }
    }

    pub(super) fn resume_review(&mut self) {
        if let Some(view) = self.players.nav.review.take() {
            let n = self.players.parked.len();
            self.players.parked.push(view);
            self.activate(n);
        }
    }

    fn navigate_back(&mut self) -> bool {
        while let Some(target) = self.players.nav.trail.pop() {
            match target {
                Destination::Player(id) => {
                    if self.page == 2 && self.players.nav.current == id {
                        continue;
                    }
                    if !self.players.parked.iter().any(|v| v.id == id) {
                        continue;
                    }
                    if self.page == 5 {
                        self.leave_review();
                    } else if self.selected.is_some()
                        || self.players.lookup.chosen.is_some()
                        || self.players.dirty
                        || self.players.waiting
                        || !self.queries[1].is_empty()
                    {
                        self.park();
                    }
                    self.page = 2;
                    let n = self.players.parked.iter().position(|v| v.id == id).unwrap();
                    self.activate(n);
                }
                Destination::Match => {
                    if self.page == 5 {
                        self.leave_review();
                    } else {
                        self.leave_players();
                    }
                    self.page = 1;
                    if let Some(index) = self
                        .players
                        .nav
                        .match_origin
                        .as_ref()
                        .and_then(|k| self.locate_game(k))
                    {
                        self.index = index;
                        self.analyze();
                    }
                }
                Destination::Review => {
                    if self.page == 5 {
                        continue;
                    }
                    self.leave_players();
                    self.page = 5;
                    self.resume_review();
                }
            }
            return true;
        }
        false
    }

    fn attach_records(&mut self, records: Vec<MatchRecord>) {
        let mut indices: std::collections::HashMap<_, _> = self
            .games
            .iter()
            .enumerate()
            .map(|(i, m)| ((m.platform_id.clone(), m.game_id), i))
            .collect();
        for m in records {
            let key = (m.platform_id.clone(), m.game_id);
            if let Some(&i) = indices.get(&key) {
                // Keep the local summary intact for restoration on tab switch or revocation.
                let local = &mut self.games[i];
                if local.participants.len() == 1
                    && !m.participants.is_empty()
                    && (m.participants.len() > 1
                        || local.participants[0].puuid != m.participants[0].puuid)
                    && self.players.pages.temporary.insert(key)
                {
                    self.players
                        .pages
                        .displaced
                        .push(std::mem::replace(local, m));
                }
            } else {
                indices.insert(key.clone(), self.games.len());
                self.players.pages.temporary.insert(key);
                self.games.push(m);
            }
        }
        self.games
            .sort_by_key(|m| std::cmp::Reverse(m.game_creation));
        self.idle_latest = None;
        self.details.take();
    }

    fn show_game(&mut self, key: GameKey, id: String, remote: bool) {
        let mut records = Vec::new();
        self.players.nav.remote = self.players.home.review_source;
        if self.page == 2 {
            self.remember_player();
            if remote {
                self.players.nav.remote = Some(self.players.nav.current);
                records = self.players.lookup.records.clone();
            }
            self.leave_players();
            if !remote {
                records = self.players.parked[self.players.resume].extra.clone();
            }
        } else if self.page == 1 {
            self.remember_match();
        }
        self.players.nav.review = None;
        self.page = 5;
        if !records.is_empty() {
            self.attach_records(records);
        }
        let Some(i) = self.locate_game(&key) else {
            return;
        };
        self.index = i;
        self.selected = Some(id);
        self.players.home.detail = true;
        self.players.revealed = None;
        self.analyze();
    }

    fn historical_view(&mut self) {
        let Some(key) = self.game_key(self.index) else {
            return;
        };
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.leave_review();
        self.players.nav.trail.push(Destination::Review);
        self.page = 2;
        if let Some(n) = self
            .players
            .parked
            .iter()
            .position(|v| v.cutoff.as_ref() == Some(&key) && v.player.as_ref() == Some(&id))
        {
            self.activate(n);
            return;
        }
        self.attach_records(self.players.nav.review.as_ref().unwrap().extra.clone());
        self.players.home.review_source = self.players.nav.remote;
        self.players.nav.cutoff = Some(key.clone());
        self.index = self.locate_game(&key).unwrap();
        self.selected = Some(id);
        self.analyze();
    }

    fn revoke_review_source(&mut self, source: u64) {
        self.players.nav.detached.remove(&source);
        if self.players.nav.remote == Some(source) {
            self.players.nav.review = None;
            self.players.nav.remote = None;
            self.players.nav.trail.retain(|d| *d != Destination::Review);
        }
        for v in &mut self.players.parked {
            if v.home.review_source == Some(source) {
                v.extra.clear();
                v.home.data = None;
                v.profile = None;
            }
        }
    }

    fn refresh_remote_review(&mut self, ui: &mut Ui, source: Option<u64>) -> bool {
        let Some(source) = source else { return true };
        let Some(key) = self.game_key(self.index) else {
            return false;
        };
        let Some(lookup) = self
            .players
            .parked
            .iter_mut()
            .find(|v| v.id == source)
            .map(|v| &mut v.lookup)
            .or_else(|| self.players.nav.detached.get_mut(&source))
        else {
            return false;
        };
        if let Some(worker) = &self.worker {
            let wake = ui.waker();
            worker.on_history_ready(move || wake.wake());
        }
        if lookup.live_origin.is_some()
            && !lookup
                .history
                .as_ref()
                .zip(lookup.chosen.as_ref())
                .zip(self.worker.as_ref().zip(self.live.as_ref()))
                .is_some_and(|((job, hit), (worker, live))| {
                    job.matches_live(worker, &self.account, live, &hit.id)
                })
        {
            lookup.history_error(lookup::Error::Stale);
            self.revoke_review_source(source);
            return false;
        }
        lookup.poll();
        if lookup.records.is_empty() {
            self.revoke_review_source(source);
            return false;
        }
        // Pruning can remove a participant from any sidebar match, including a parked copy.
        if let Some(job) = &mut lookup.history {
            let temporary = &self.players.pages.temporary;
            job.prune(
                self.games
                    .iter_mut()
                    .filter(|game| temporary.contains(&(game.platform_id.clone(), game.game_id))),
            );
        }
        if !self.players.pages.temporary.contains(&key)
            && self.games[self.index].participants.len() > 1
        {
            return true;
        }
        let Some(m) = lookup
            .records
            .iter()
            .find(|m| m.game_id == key.1 && m.platform_id == key.0)
        else {
            return !self.players.pages.temporary.contains(&key);
        };
        if m.participants.len() == 1 {
            if let Some(job) = &mut lookup.history
                && !lookup.detail_errors.contains_key(&key.1)
                && job.needs_detail(key.1)
                && let Err(e) = job.expand(key.1)
            {
                lookup.detail_errors.insert(key.1, lookup_error(e));
            }
            if let Some(&error) = lookup.detail_errors.get(&key.1) {
                ui.text(error).muted();
            }
        }
        if self.games[self.index].participants.len() != m.participants.len() {
            let old = std::mem::replace(&mut self.games[self.index], m.clone());
            if self.players.pages.temporary.insert(key) {
                self.players.pages.displaced.push(old);
            }
            self.details.take();
            self.analyze();
        }
        true
    }

    pub(super) fn full_review(&mut self, ui: &mut Ui) {
        if self.players.home.detail && self.refresh_remote_review(ui, self.players.nav.remote) {
            self.review_body(ui);
            return;
        }
        if self.players.home.detail {
            self.clear_view();
            self.players.nav.remote = None;
            self.players.nav.trail.clear();
        }
        ui.heading("最近比赛");
        let mut open = None;
        let mut player = None;
        let rows: Vec<_> = self
            .games
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                let p = m
                    .participants
                    .iter()
                    .find(|p| p.puuid == self.account && history_visible(m, p))
                    .or_else(|| m.participants.iter().find(|p| history_visible(m, p)))?;
                Some((i, m, p))
            })
            .collect();
        if rows.is_empty() {
            ui.text("暂无比赛").muted();
            return;
        }
        let t = ui.theme();
        ui.list(rows.len()).row_height(64).fill().show(|ui, row| {
            let (i, m, p) = rows[row];
            let (_, response) = ui
                .row()
                .w_fill()
                .h(58)
                .p(8)
                .items_center()
                .rounded(6)
                .gap(12)
                .bg(t.surface)
                .hover(|s| s.bg(t.muted))
                .children_with_response(|ui| {
                    let (_, portrait) = ui.row().children_with_response(|ui| {
                        self.history_portrait(ui, p, 38);
                    });
                    ui.column().gap(2).children(|ui| {
                        ui.row().items_center().gap(6).children(|ui| {
                            let (_, person) = ui.row().children_with_response(|ui| {
                                ui.text(short_name(p)).font_bold();
                            });
                            if person.clicked() || portrait.clicked() {
                                player = participant_hit(m, p);
                            }
                            ui.text(format!("· {}", self.champion_name(p.champion_id)))
                                .font_bold();
                        });
                        ui.text(match_identity(m)).text_size(12).muted();
                    });
                    ui.spacer();
                    ui.text(format!("{}/{}/{}", p.kills, p.deaths, p.assists))
                        .font_bold();
                    ui.text(start_label(m.game_creation, false)).muted();
                    ui.text("完整复盘").text_color(t.accent);
                });
            if response.clicked() {
                open = Some((i, p.puuid.clone()));
            }
        });
        if let Some(hit) = player {
            self.open_hit(hit);
        } else if let Some((i, id)) = open {
            self.show_game(self.game_key(i).unwrap(), id, false);
        }
    }
}

#[cfg(test)]
fn nav_games() -> Result<Dashboard> {
    let mut app = Dashboard::demo_fixture()?;
    let mut base = app.games[0].clone();
    base.platform_id = "HN1".into();
    base.source = "import".into();
    app.games = (1..=12)
        .rev()
        .map(|game_id| {
            let mut m = base.clone();
            m.game_id = game_id;
            m.game_creation = 1770000000000 + 3600000 * game_id;
            for (j, p) in m.participants.iter_mut().enumerate() {
                p.platform_id = m.platform_id.clone();
                p.puuid = format!("nav-{j}");
                p.riot_name = format!("测试队员{j}");
                p.game_id = game_id;
            }
            m
        })
        .collect();
    app.apply_events([
        BridgeEvent::Account("nav-0".into()),
        BridgeEvent::Connected("HN1".into(), "测试队员0".into()),
    ]);
    Ok(app)
}

#[test]
fn review_chain_and_cutoff() -> Result<()> {
    let mut app = nav_games()?;
    assert_eq!(app.selected.as_deref(), Some("nav-0"));
    app.players.home.filters.hero = "测试英雄".into();
    app.players.home.page = 1;
    app.players.home.offset = 324.;
    app.players.home.cards.expanded = Some(7);
    let game = app.games[5].clone();
    app.open_player(&game, &game.participants[1]);
    assert_eq!(app.index, 0);
    assert_eq!(app.selected.as_deref(), Some("nav-1"));
    app.players.home.cards.expanded = Some(7);
    app.show_game(app.game_key(5).unwrap(), "nav-1".into(), false);
    assert_eq!((app.page, app.index), (5, 5));
    assert_eq!(app.focus(&game), Some(1));
    app.historical_view();
    assert!(app.focus(&app.games[0]).is_none());
    assert_eq!(app.focus(&game), Some(1));
    assert!(app.navigate_back());
    assert_eq!((app.page, app.index), (5, 5));
    assert!(app.navigate_back());
    assert_eq!((app.page, app.index), (2, 0));
    assert_eq!(app.selected.as_deref(), Some("nav-1"));
    assert_eq!(app.players.home.cards.expanded, Some(7));
    assert!(app.navigate_back());
    assert_eq!(app.selected.as_deref(), Some("nav-0"));
    let home = &app.players.home;
    assert_eq!(home.filters.hero, "测试英雄");
    assert_eq!(
        (home.page, home.offset, home.cards.expanded),
        (1, 324., Some(7))
    );
    app.page = 5;
    app.on_page_change(2);
    assert_eq!(app.index, 5);
    assert_eq!(app.selected.as_deref(), Some("nav-1"));
    app.open_player(&game, &game.participants[1]);
    assert_eq!(app.players.parked.len(), 2);
    assert_eq!(app.index, 0);
    assert!(app.players.nav.cutoff.is_none());
    assert!(app.navigate_back());
    assert_eq!((app.page, app.index), (5, 5));
    Ok(())
}

#[test]
fn review_remote_click_and_refresh() -> Result<()> {
    let mut app = nav_games()?;
    let mut game = app.games.remove(0);
    game.participants.remove(0);
    let mut summary = game.clone();
    summary.participants.truncate(1);
    let id = summary.participants[0].puuid.clone();
    assert!(app.begin_player("HN1", &id));
    app.queries[1] = "测试队员1".into();
    app.players.lookup.chosen = participant_hit(&summary, &summary.participants[0]);
    app.players
        .lookup
        .detail_errors
        .insert(11, lookup_error(lookup::Error::NotFound));
    app.players.lookup.records = vec![summary];
    app.players.lookup.expanded = Some(0);
    let mut buf = cpui::Offscreen::new(1440., 980., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    macro_rules! frame {
        () => {
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut app);
            }
        };
    }
    macro_rules! click {
        ($label:expr) => {{
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, n)| {
                    (n.label().or(n.value()) == Some($label))
                        .then(|| n.bounds())
                        .flatten()
                })
                .expect($label);
            assert!(
                r.x0 >= 0. && r.y0 >= 0. && r.x1 <= 1440. && r.y1 <= 980.,
                "{r:?}"
            );
            ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = false;
            ctx.input.released = true;
            frame!();
        }};
    }
    frame!();
    click!("完整复盘");
    assert_eq!(app.page, 5);
    assert_eq!(app.games[app.index].participants.len(), 1);
    assert!(!app.review_game(&app.games[app.index]));
    assert!(!ctx.accessibility().nodes.iter().any(|(_, n)| matches!(
        n.label().or(n.value()),
        Some("事件" | "红队" | "蓝队" | "未找到该玩家或战绩")
    )));
    let source = app.players.nav.remote.unwrap();
    let v = app
        .players
        .parked
        .iter_mut()
        .find(|v| v.id == source)
        .unwrap();
    v.lookup.records[0] = game;
    frame!();
    assert_eq!(app.games[app.index].participants.len(), 9);
    assert!(
        ctx.accessibility()
            .nodes
            .iter()
            .any(|(_, n)| n.label().or(n.value()) == Some("红队"))
    );
    assert_eq!(app.selected.as_deref(), Some(id.as_str()));
    if let Some(dir) = std::env::var_os("NAV_QA") {
        let mut bytes = b"P6\n1440 980\n255\n".to_vec();
        bytes.extend(
            buf.snapshot()
                .pixels
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
        );
        std::fs::write(
            std::path::PathBuf::from(dir).join("remote-review.ppm"),
            bytes,
        )?;
    }
    click!("‹ 返回战绩");
    assert_eq!(app.players.lookup.expanded, Some(0));
    assert_eq!(app.games.len(), 11);
    click!("返回");
    assert_eq!(app.selected.as_deref(), Some("nav-0"));
    Ok(())
}

#[test]
fn review_return_scroll_after_layout() -> Result<()> {
    let mut app = nav_games()?;
    let template = app.games[0].clone();
    app.games = (0..45)
        .map(|i| {
            let mut game = template.clone();
            game.game_id = 900 - i;
            game.game_creation -= i * 3600000;
            for p in &mut game.participants {
                p.game_id = game.game_id;
            }
            game.participants[0].champion_id = if i == 0 { 2 } else { 1 };
            game
        })
        .collect();
    app.players.home.filters.hero = app.champion_name(1);
    app.players.home.page = 1;
    app.players.home.cards.expanded = Some(874);
    let mut buf = cpui::Offscreen::new(1500., 920., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    macro_rules! settle {
        () => {
            for _ in 0..5 {
                ctx.frame(&mut buf, &mut app);
            }
        };
    }
    settle!();
    ctx.input.pointer = Some((950., 560.));
    ctx.input.scroll = 360.;
    settle!();
    let offset = app.players.home.offset;
    assert!(offset > 0.);
    assert_eq!(app.players.home.page, 1);
    let game = app.games[26].clone();
    app.open_player(&game, &game.participants[1]);
    settle!();
    assert_eq!(app.players.home.offset, 0.);
    ctx.input.scroll = 120.;
    settle!();
    let second = app.players.home.offset;
    assert!(second > 0. && second != offset);
    app.show_game(app.game_key(5).unwrap(), "nav-1".into(), false);
    settle!();
    for (label, who, expected) in [("‹ 返回战绩", "nav-1", second), ("返回", "nav-0", offset)]
    {
        let r = ctx
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, n)| {
                (n.label().or(n.value()) == Some(label))
                    .then(|| n.bounds())
                    .flatten()
            })
            .expect(label);
        ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        settle!();
        assert_eq!(app.selected.as_deref(), Some(who));
        assert_eq!(app.players.home.offset, expected);
    }
    assert_eq!(app.players.home.filters.hero, app.champion_name(1));
    assert_eq!(app.players.home.page, 1);
    assert_eq!(app.players.home.cards.expanded, Some(874));
    Ok(())
}

#[test]
fn review_recent_player_and_match_targets() -> Result<()> {
    let mut app = nav_games()?;
    app.games[0].participants.remove(0);
    app.page = 5;
    app.on_page_change(2);
    let mut buf = cpui::Offscreen::new(1440., 980., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    macro_rules! frame {
        () => {
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut app);
            }
        };
    }
    macro_rules! click {
        ($label:expr, $dx:expr) => {{
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, n)| {
                    (n.label().or(n.value()) == Some($label))
                        .then(|| n.bounds())
                        .flatten()
                })
                .expect($label);
            assert!(
                r.x0 >= 0. && r.y0 >= 0. && r.x1 <= 1440. && r.y1 <= 980.,
                "{r:?}"
            );
            ctx.input.pointer = Some((
                ((r.x0 + r.x1) / 2.) as f32 + $dx,
                ((r.y0 + r.y1) / 2.) as f32,
            ));
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = false;
            ctx.input.released = true;
            frame!();
        }};
    }
    let label = short_name(&app.games[0].participants[0]);
    for dx in [0., -75.] {
        frame!();
        click!(label.as_str(), dx);
        assert_eq!(app.page, 2);
        assert_eq!(app.selected.as_deref(), Some("nav-1"));
        assert!(app.navigate_back());
    }
    frame!();
    click!("完整复盘", 0.);
    assert_eq!(app.page, 5);
    assert!(app.players.home.detail);
    assert_eq!(app.games[app.index].game_id, 12);
    Ok(())
}

#[test]
fn review_search_reuses_parked_form() -> Result<()> {
    let mut app = nav_games()?;
    app.open_search_tab();
    let form = app.players.nav.current;
    app.open_search_tab();
    assert_eq!(app.players.parked.len(), 1);
    app.park();
    app.activate(0);
    app.open_search_tab();
    assert_eq!(app.players.nav.current, form);
    assert_eq!(app.players.parked.len(), 1);
    Ok(())
}

#[test]
fn review_remote_collision_close_and_revoke() -> Result<()> {
    for (revoke, delayed) in [(false, false), (true, false), (true, true)] {
        let mut app = nav_games()?;
        let key = app.game_key(5).unwrap();
        let full = app.games[5].clone();
        if delayed {
            app.games[5].participants.remove(0);
        }
        app.games[5].participants.truncate(1);
        let local = app.games[5].clone();
        assert!(app.begin_player("HN1", "nav-1"));
        let source = app.players.nav.current;
        app.players.lookup.chosen = participant_hit(&full, &full.participants[1]);
        app.players.lookup.records = vec![if delayed { local.clone() } else { full.clone() }];
        app.show_game(key.clone(), "nav-1".into(), true);
        let mut buf = cpui::Offscreen::new(1440., 980., 1.)?;
        let mut ctx = cpui::Context::new(Theme::light());
        ctx.frame(&mut buf, &mut app);
        if delayed {
            assert_eq!(app.games[app.index], local);
            app.players.parked[1].lookup.records[0] = full.clone();
            ctx.frame(&mut buf, &mut app);
        }
        assert_eq!(app.games[app.index], full);
        app.historical_view();
        app.close_player_tab(1);
        ctx.frame(&mut buf, &mut app);
        assert_eq!(app.players.nav.cutoff, Some(key.clone()));
        assert_eq!(app.games[app.index], full);
        assert!(app.navigate_back());
        ctx.frame(&mut buf, &mut app);
        assert_eq!(app.games[app.index], full);
        assert_eq!(app.selected.as_deref(), Some("nav-1"));
        if revoke {
            app.players
                .nav
                .detached
                .get_mut(&source)
                .unwrap()
                .history_error(lookup::Error::Forbidden);
            ctx.frame(&mut buf, &mut app);
            assert!(!app.players.home.detail);
            assert!(app.players.nav.detached.is_empty());
            assert!(app.players.parked.iter().all(|v| v.extra.is_empty()));
        } else {
            app.apply_events([BridgeEvent::Account("changed".into())]);
            assert!(app.players.nav.detached.is_empty());
        }
        assert_eq!(app.games[app.locate_game(&key).unwrap()], local);
        assert_eq!(app.games.len(), 12);
    }
    Ok(())
}
