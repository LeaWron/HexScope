use league_bridge::older::{Cursor, Error as PageError, Page as Batch, RECENT_SIZE};

fn remember_results(out: &mut ResultsByPlayer, game: &MatchRecord, details: Option<&Details>) {
    let Some(details) = details else { return };
    for p in &game.participants {
        if details.contains_key(&p.puuid) {
            out.insert(participant_key(p), core_model::participant_result(p, Some(details)));
        }
    }
}

#[derive(Default)]
struct Paging {
    results: ResultsByPlayer,
    cursor: Option<Cursor>,
    manual: bool,
    attempted: bool,
    waiting_session: bool,
    retry_after: Option<std::time::Instant>,
    forward: Option<usize>,
    follow: bool,
    #[cfg(test)]
    simulated_secs: u64,
    #[cfg(test)]
    simulated: bool,
    #[cfg(test)]
    delivered: Option<(u64, std::result::Result<Batch, PageError>)>,
    pending: Option<OlderPage>,
    refreshing: bool,
    scope: Option<(String, String, String, bool)>,
    displaced: Vec<MatchRecord>,
    temporary: std::collections::HashSet<GameKey>,
    note: String,
    stopped: bool,
    offset: usize,
}
fn countdown(ui: &mut Ui, secs: u64) -> String {
    ui.request_repaint_after(std::time::Duration::from_secs(1));
    format!("查询频繁，还需等待{secs}秒")
}
fn queue_retry() -> std::time::Instant {
    std::time::Instant::now() + std::time::Duration::from_millis(100)
}
impl Paging {
    fn cancel_forward(&mut self) {
        if self.retry_after.take().is_some() {
            self.note.clear();
        }
        self.follow = false;
        self.forward = None;
    }

    fn error(&mut self, e: PageError) {
        self.waiting_session = e == PageError::SessionMissing && self.offset == 0;
        self.cancel_forward();
        use PageError::*;
        self.stopped = matches!(e, End | Repeated);
        self.note = match e {
            End => "已到末页",
            Repeated => "批次重复，已停止",
            Forbidden => "无权加载更多",
            Hidden => "无法加载该玩家的战绩",
            Unverified => "暂未确认身份",
            ProfileRetrying => "资料加载失败，将自动重试",
            ProfileUnavailable => "无法加载资料",
            ProfileMismatch => "资料身份不一致，已停止",
            ProfileInvalid => "资料内容异常",
            LoginExpired => "登录失效（401），请重新登录客户端",
            Refused => "服务拒绝访问（403）",
            SessionMissing => "战绩会话不可用，请重新登录后重试",
            CrossRegion => "区服不匹配",
            Busy => "正在处理其他请求，请稍后重试",
            RateLimited => "上次查询频繁，可重试",
            Stale => "会话已变更",
            Unavailable => "连接不可用，请检查客户端",
            Storage => "归档失败，请重试",
            Failed | Invalid => "加载失败，请重试",
        }
        .into();
    }
    fn submission_failed(&mut self, e: PageError) {
        self.refreshing = false;
        self.pending = None;
        if e == PageError::Busy {
            self.retry_after = Some(queue_retry());
            self.note = "排队中…".into();
        } else {
            self.error(e);
        }
    }
    fn accept(
        &mut self,
        req: &OlderPage,
        result: std::result::Result<Batch, PageError>,
        archive: bool,
    ) -> Option<Batch> {
        let page = match result {
            Ok(p) => p,
            Err(e) => {
                self.submission_failed(e);
                return None;
            }
        };
        if page.archived != (archive && (!self.manual || req.player == req.account))
            || page.records.iter().any(|m| {
                !core_model::same_platform(&m.platform_id, &req.platform)
                    || !m.participants.iter().any(|p| p.puuid == req.player)
            })
        {
            self.error(PageError::Invalid);
            return None;
        }
        if self.refreshing || self.cursor.as_ref().is_some_and(Cursor::last_refreshed) {
            return Some(page);
        }
        self.stopped = page.end;
        self.note = if page.end {
            "已到末页".into()
        } else {
            String::new()
        };
        Some(page)
    }
    fn available(&self) -> bool {
        #[cfg(test)]
        if self.simulated {
            return true;
        }
        self.cursor.as_ref().is_some_and(Cursor::valid)
    }
    fn invalid(&self, history: bool, archive: bool) -> bool {
        self.scope
            .as_ref()
            .is_some_and(|s| (!history && !self.manual) || archive != s.3 || !self.available())
    }
}
fn linkable(m: &MatchRecord, p: &P) -> bool {
    (if m.platform_id == "DEMO" {
        league_bridge::public_identity(
            if p.puuid == "0" {
                "demo-zero"
            } else {
                &p.puuid
            },
            &p.riot_name,
        )
    } else {
        league_bridge::public_identity(&p.puuid, &p.riot_name)
    }) && m.participants.iter().filter(|q| q.puuid == p.puuid).count() == 1
}
impl Dashboard {
    fn detach(&mut self) -> Vec<MatchRecord> {
        let keys = &self.players.pages.temporary;
        if keys.is_empty() {
            return vec![];
        }
        let current = self.game_key(self.index);
        let origin = self.origin.and_then(|i| self.game_key(i));
        self.idle_latest = None;
        let removed = self
            .games
            .extract_if(.., |m| keys.contains(&(crate::platform_code(&m.platform_id), m.game_id)))
            .collect();
        if !self.players.pages.displaced.is_empty() {
            self.games.append(&mut self.players.pages.displaced);
            self.games.sort_by_key(|m| std::cmp::Reverse(roster_time_ms(m.game_creation)));
        }
        self.index = current
            .as_ref()
            .and_then(|k| self.locate_game(k))
            .or_else(|| {
                self.games.iter().position(|m| {
                    self.selected
                        .as_ref()
                        .is_some_and(|id| m.participants.iter().any(|p| p.puuid == *id))
                        && current.as_ref().is_some_and(|k| core_model::same_platform(&k.0, &m.platform_id))
                })
            })
            .unwrap_or(0);
        self.origin = origin.as_ref().and_then(|k| self.locate_game(k));
        self.details.take();
        self.live_details.take();
        self.chart = None;
        self.analyze();
        removed
    }
    pub(super) fn permanent(&mut self, m: &MatchRecord) {
        for p in &m.participants { self.players.pages.results.remove(&participant_key(p)); }
        self.players.pages.displaced.retain(|g| !core_model::same_platform(&g.platform_id, &m.platform_id) || g.game_id != m.game_id);
        self.players
            .pages
            .temporary
            .remove(&(crate::platform_code(&m.platform_id), m.game_id));
    }
    fn page_scope(&self) -> Option<(String, String, String, bool)> {
        self.history_scope().ok()
    }
    fn history_scope(&self) -> std::result::Result<(String, String, String, bool), String> {
        let label = |raw: &str| {
            let name = region_label(raw);
            if name == raw {
                "大区".to_string()
            } else {
                name.to_string()
            }
        };
        if self.region_pending {
            return Err("未识别登录大区，请进入大厅后重新检测".into());
        }
        let card = self
            .connected
            .as_ref()
            .ok_or("未连接，请登录游戏大厅后重新检测")?;
        let current = label(&card.region);
        let code = platform_code(&card.region);
        let owner = &self.account;
        if !self.sidebar_verified
            || !self
                .login
                .as_ref()
                .is_some_and(|l| l.0 == code && l.1 == *owner)
        {
            return Err(format!("{current}账号待核验，请进入大厅后重新检测"));
        }
        if self.page != 2 {
            return Err("请打开玩家战绩".into());
        }
        if self.waiting_for_self() {
            if !league_bridge::public_identity(owner, &card.name) {
                return Err("本人资料不完整，请重新检测".into());
            }
            return Ok((
                owner.clone(),
                card.region.clone(),
                owner.clone(),
                self.automation.archive,
            ));
        }
        let m = self.games.get(self.index).ok_or("请重新选择对局")?;
        let region = concrete_platform(&m.platform_id)
            .filter(|r| r != "DEMO")
            .ok_or("未识别对局大区，请选择其他对局")?;
        if region != code {
            return Err(format!(
                "当前{current}，请登录对局所在{}",
                label(&m.platform_id)
            ));
        }
        let hint = "身份不完整，请点搜索玩家，用名字#编号查当前区服";
        let id = self.selected.as_ref().ok_or(hint)?;
        let p = m.participants.iter().find(|p| p.puuid == *id).ok_or(hint)?;
        if !league_bridge::public_identity(id, &p.riot_name) {
            return Err(hint.into());
        }
        if !visible_identity(m, p)
            || (!p.platform_id.is_empty()
                && concrete_platform(&p.platform_id).as_ref() != Some(&region))
        {
            return Err("身份冲突，请点搜索玩家，用名字#编号查当前区服".into());
        }
        Ok((
            owner.clone(),
            m.platform_id.clone(),
            id.clone(),
            self.automation.archive,
        ))
    }
    pub(super) fn poll_pages(&mut self) {
        let nav = &mut self.players.nav;
        nav.detached.retain(|&id, _| {
            nav.remote == Some(id) || self.players.home.review_source == Some(id)
                || self.players.parked.iter().any(|v| v.home.review_source == Some(id))
        });
        // A player tab can change the selected match while the same comparison is parked.
        if !self.automation.history
            || self.players.recent.key.as_ref().is_some_and(|(owner, (region, _))| {
                self.region_pending || !self.sidebar_verified || owner != &self.account
                    || !self.login.as_ref().is_some_and(|l| l.0 == platform_code(region) && &l.1 == owner)
            })
        {
            self.players.recent = Default::default();
            self.players.recent_by_game.clear();
        }
        let cfg = &self.automation;
        for v in &mut self.players.parked {
            if v.pages.invalid(cfg.history, cfg.archive) {
                v.pages = Paging::default();
                v.extra.clear();
            }
        }
        if self.players.pages.invalid(cfg.history, cfg.archive)
            || (self.players.pages.scope.is_some() && self.players.pages.scope != self.page_scope())
        {
            let was_owner = self.selected.as_ref() == Some(&self.account)
                && self
                    .games
                    .get(self.index)
                    .is_some_and(|m| self.verified_player(m).is_some());
            let attempted =
                self.players.pages.attempted && self.players.pages.scope == self.page_scope();
            self.detach();
            self.players.pages = Paging {
                attempted,
                ..Default::default()
            };
            if was_owner
                && !self
                    .games
                    .get(self.index)
                    .is_some_and(|m| m.participants.iter().any(|p| self.mine(m, p)))
            {
                self.selected = None;
                self.profile = None;
                self.players.waiting = true;
                self.resolve_landing();
            }
            return;
        }
        if let Some((id, result)) = self.players.pages.cursor.as_mut().and_then(Cursor::poll) {
            self.complete_batch(id, result);
        }
    }
    fn complete_batch(&mut self, id: u64, result: std::result::Result<Batch, PageError>) {
        let Some(req) = self.players.pages.pending.clone() else {
            return;
        };
        if req.serial != id
            || !self.players.pages.available()
            || self.players.pages.scope != self.page_scope()
            || !self.finish_older_page(&req)
        {
            return;
        }
        let refreshing = self.players.pages.refreshing
            || self.players.pages.cursor.as_ref().is_some_and(Cursor::last_refreshed);
        let stopped = self.players.pages.stopped;
        let Some(page) = self
            .players
            .pages
            .accept(&req, result, self.automation.archive)
        else {
            self.players.pages.refreshing = false;
            if refreshing { self.players.pages.stopped = stopped; }
            return;
        };
        let restore = self.archive_navigation();
        self.players.pages.refreshing = false;
        let checked = page.next_offset.saturating_sub(self.players.pages.offset);
        if !refreshing && checked == 0 && !page.end {
            self.players.pages.error(PageError::Repeated);
            return;
        }
        self.players.pages.offset = page.next_offset;
        let mut added = 0;
        let mut seen: std::collections::HashSet<_> = self
            .games
            .iter()
            .map(|m| (crate::platform_code(&m.platform_id), m.game_id))
            .collect();
        for m in page.records {
            let key = (crate::platform_code(&m.platform_id), m.game_id);
            if seen.insert(key.clone()) {
                if !page.archived {
                    remember_results(&mut self.players.pages.results, &m, page.details.get(&m.game_id));
                    self.players.pages.temporary.insert(key);
                }
                self.games.push(m);
                added += 1;
            }
        }
        if refreshing {
            if added > 0 { self.refresh_archive(restore); }
            return;
        }
        self.details.take();
        self.live_details.take();
        self.refresh_archive(restore);
        if let Some(position) = self.players.pages.forward
            && let Some((i, _)) = self
                .games
                .iter()
                .enumerate()
                .filter(|(_, m)| self.focus(m).is_some())
                .nth(position)
        {
            self.index = i;
            self.timeline.take();
            self.analyze();
            self.players.pages.forward = None;
            self.players.pages.follow = false;
        }
        let pages = &mut self.players.pages;
        // Only scan overlapping batches while the requested row is still ahead.
        pages.follow = !page.end
            && checked > 0
            && pages.forward.map_or(pages.follow && added == 0, |target| {
                page.next_offset <= target
            });
        if !pages.follow {
            pages.forward = None;
        }
    }
    fn older_button(&mut self, ui: &mut Ui) -> String {
        if self.selected.is_none() && !self.waiting_for_self() {
            return String::new();
        }
        let result = self.history_scope();
        let reason = result.as_ref().err().cloned();
        let scope = result.ok();
        let secs = self
            .worker
            .as_ref()
            .map_or(0, |w| w.history_cooldown_secs());
        let pages = &mut self.players.pages;
        #[cfg(test)]
        let secs = secs.max(pages.simulated_secs);
        if secs > 0 && pages.pending.is_none() && (pages.retry_after.is_some() || pages.follow) {
            pages.error(PageError::RateLimited);
        }
        if let Some((owner, region, player, _)) = &scope {
            if secs == 0 && pages.scope.is_none() && !pages.available() {
                match self
                    .worker
                    .as_ref()
                    .ok_or(PageError::Unavailable)
                    .and_then(|w| {
                        if owner == player {
                            w.older_history(owner, region, player)
                        } else {
                            w.selected_history(owner, &self.games[self.index], player)
                        }
                    }) {
                    Ok(c) => {
                        pages.manual = true;
                        pages.cursor = Some(c);
                        pages.scope = scope.clone();
                        pages.note.clear();
                    }
                    Err(e) => {
                        if e == PageError::RateLimited {
                            pages.attempted = true;
                        }
                        pages.error(e)
                    }
                }
            }
        }
        let loading = pages.pending.is_some();
        let queued = pages.retry_after.is_some();
        if queued {
            ui.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let disabled = secs > 0
            || queued
            || reason.is_some()
            || loading
            || pages.stopped
            || !pages.available();
        let selected_other = scope.as_ref().is_some_and(|s| s.0 != s.2);
        let auto = selected_other
            && (!pages.attempted
                || (pages.waiting_session
                    && pages.cursor.as_ref().is_some_and(Cursor::session_updated)))
            && pages.manual
            && !disabled
            && self.players.lookup.history.is_none();
        let mut request = false;
        let mut refresh = false;
        let syncing = pages.refreshing || (!selected_other && self.worker.as_ref().is_some_and(|w| w.own_history_syncing()));
        ui.row().gap(8).items_center().children(|ui| {
            request = ui
                .button(if loading && !pages.refreshing {
                    "加载中…"
                } else {
                    "加载更早"
                })
                .disabled(disabled)
                .clicked()
                && !disabled;
            refresh = refresh_control(ui, syncing, reason.is_some() || secs > 0 || self.worker.is_none()
                || selected_other && (loading || queued || !pages.available() || self.players.lookup.history.is_some()), false);
            if syncing { ui.request_repaint_after(std::time::Duration::from_millis(250)); }
            if reason.is_some()
                && (self.connected.is_none() || self.login.is_none())
                && ui
                    .button("重新检测")
                    .disabled(self.worker.is_none())
                    .clicked()
            {
                self.client.detect(self.worker.as_ref());
            }
        });
        let wait = (secs > 0 && !loading && !pages.stopped).then(|| countdown(ui, secs));
        let note = reason.as_deref().or(wait.as_deref()).unwrap_or(&pages.note);
        let note = note.to_owned();
        if refresh {
            if selected_other {
                if let Some(req) = self.begin_older_page() {
                    let pages = &mut self.players.pages;
                    let wake = ui.waker();
                    match pages.cursor.as_mut().unwrap().refresh_with_wake(req.serial, move || wake.wake()) {
                        Ok(()) => pages.refreshing = true,
                        Err(e) => {
                            let stopped = pages.stopped;
                            pages.pending = None;
                            pages.error(e);
                            pages.stopped = stopped;
                        }
                    }
                }
            } else if let Some(w) = &self.worker {
                let wake = ui.waker();
                w.on_history_ready(move || wake.wake());
                w.refresh_own_history();
                ui.request_repaint();
            }
        } else if pages
            .retry_after
            .is_some_and(|t| t <= std::time::Instant::now())
            && reason.is_none()
            && pages.available()
            && !loading
            && secs == 0
        {
            pages.retry_after = None;
            self.request_history_page(ui);
        } else if request || auto || (pages.follow && !disabled) {
            if request {
                pages.follow = pages.offset == 0
                    && pages.scope.as_ref().is_some_and(|(_, region, id, _)| {
                        self.games
                            .iter()
                            .filter(|m| {
                                core_model::same_platform(&m.platform_id, &region)
                                    && m.participants.iter().any(|p| &p.puuid == id)
                            })
                            .take(21)
                            .count()
                            == 20
                    });
            } else if !auto {
                pages.follow = false;
            }
            self.request_history_page(ui);
        }
        note
    }
    fn request_history_page(&mut self, ui: &Ui) {
        let wake = ui.waker();
        self.enqueue_history_page(move || wake.wake());
    }
    #[cfg(test)]
    fn request_page(&mut self) {
        self.enqueue_history_page(|| {});
    }
    fn enqueue_history_page(&mut self, wake: impl FnOnce() + Send + 'static) {
        if self.players.pages.retry_after.is_some() {
            return;
        }
        if let Some(req) = self.begin_older_page() {
            let pages = &mut self.players.pages;
            pages.retry_after = None;
            pages.waiting_session = false;
            pages.attempted = true;
            pages.note.clear();
            #[cfg(test)]
            if pages.simulated {
                return;
            }
            if let Err(e) = pages.cursor.as_mut().unwrap().request_with_wake(req.serial, wake) {
                pages.submission_failed(e);
            }
        }
    }
}

#[test]
fn live_with_history_off() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    app.automation.history = false;
    let game = MatchRecord {
        platform_id: "HN1".into(),
        participants: vec![
            P {
                puuid: "enemy".into(),
                riot_name: "VisibleEnemy".into(),
                team_id: 200,
                ..Default::default()
            },
            P {
                team_id: 100,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    app.apply_events([
        BridgeEvent::Account("owner".into()),
        BridgeEvent::Connected("HN1".into(), "Owner".into()),
        BridgeEvent::Live((game, 17)),
    ]);
    assert_eq!(app.live_frame, 17);
    app.page = 1;
    let mut buf = cpui::Offscreen::new(1280., 900., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut app);
    }
    let tree = ctx.accessibility();
    for token in ["实时阵容", "VisibleEnemy", "自动加载双方战绩"] {
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| { n.label().or(n.value()).is_some_and(|t| t.contains(token)) }),
            "{token}"
        );
    }
    assert!(!app.automation.history);
    app.apply_events([BridgeEvent::Live(Default::default())]);
    assert!(app.live.is_none());
    Ok(())
}

#[test]
fn recent_cutoff() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    app.games.truncate(1);
    app.index = 0;
    app.games[0].game_creation = 100;
    app.games[0].game_id = 1;
    for p in &mut app.games[0].participants { p.game_id = 1; }
    for (id, time) in [(2, 99), (3, 100), (4, 101), (5, 0), (6, 90)] {
        let mut game = app.games[0].clone();
        game.game_id = id;
        for p in &mut game.participants { p.game_id = id; }
        game.game_creation = time;
        if id == 6 {
            game.platform_id = "OTHER".into();
        }
        app.players.recent.games.push(game);
    }
    let rows = app.combined_recent(&app.games[0].participants[0]);
    assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), [0, 1]);
    Ok(())
}

#[cfg(test)]
fn manual_selection_fixture() -> Result<Dashboard> {
    let mut app = Dashboard::demo_fixture()?;
    app.games.truncate(1);
    let g = &mut app.games[0];
    g.platform_id = "HN1".into();
    for (i, p) in g.participants.iter_mut().enumerate() {
        p.platform_id = "HN1".into();
        p.puuid = format!("test-{i}");
    }
    app.apply_events([
        BridgeEvent::Account("test-0".into()),
        BridgeEvent::Connected("HN1".into(), "测试".into()),
    ]);
    app.automation.history = false;
    app.automation.archive = true;
    app.page = 1;
    app.inspect(0, "test-1".into());
    app.players.pages.scope = app.page_scope();
    app.players.pages.simulated = true;

    app.players.pages.manual = true;
    Ok(app)
}
#[test]
fn recent_fifty_survive_tabs_and_reject_other_scopes() -> Result<()> {
    let mut app = manual_selection_fixture()?;
    app.back();
    app.automation.history = true;
    let m = &mut app.games[0];
    m.source = "sgp".into();
    m.game_id = 100;
    m.game_creation = 100;
    for p in &mut m.participants { p.game_id = 100; }
    app.players.recent.key = Some((app.account.clone(), (m.platform_id.clone(), 100)));
    let count = |app: &Dashboard| app.combined_recent(&app.games[0].participants[1]).len();
    for id in (40..=101).rev() {
        let mut g = app.games[0].clone();
        g.participants.retain(|p| p.puuid == "test-1");
        g.participants[0].game_id = id;
        g.game_id = id;
        g.game_creation = id;
        app.players.recent.games.push(g);
        if id == 82 {
            assert_eq!(count(&app), 19);
            let original = app.automation.count;
            for (limit, missing) in [(10, 0), (20, 1), (30, 11), (50, 31), (10, 0)] {
                app.automation.count = limit;
                assert_eq!(app.recent_missing(&app.games[0].participants[1]), missing);
            }
            app.automation.count = original;
        }
    }
    assert_eq!(count(&app), 50);
    for page in [2, 4, 1] {
        app.page = page;
        app.poll_pages();
    }
    assert_eq!(count(&app), 50);
    app.games[0].game_id = 200;
    assert!(count(&app) <= 1);
    app.games[0].game_id = 100;
    app.account.push('x');
    assert_eq!(count(&app), 1);
    app.poll_pages();
    assert!(app.players.recent.games.is_empty());
    Ok(())
}
#[test]
fn busy_page_resumes_once() -> Result<()> {
    let mut app = manual_selection_fixture()?;
    let mut buf = cpui::Offscreen::new(1080., 800., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    ctx.frame(&mut buf, &mut app);
    for offset in [0, 20, 40] {
        app.players.pages.offset = offset;
        app.players.pages.forward = Some(50);
        app.players.pages.submission_failed(PageError::Busy);
        app.request_page();
        assert!(app.players.pages.pending.is_none());
        assert_eq!(app.players.pages.forward, Some(50));
        app.players.pages.retry_after = Some(std::time::Instant::now());
        ctx.frame(&mut buf, &mut app);
    }
    let serial = app.players.pages.pending.as_ref().unwrap().serial;
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut app);
        assert_eq!(app.players.pages.pending.as_ref().unwrap().serial, serial);
    }
    assert!(app.players.pages.retry_after.is_none());
    for e in [
        PageError::LoginExpired,
        PageError::Refused,
        PageError::RateLimited,
        PageError::Hidden,
        PageError::Forbidden,
        PageError::CrossRegion,
    ] {
        app.players.pages.submission_failed(e);
        ctx.frame(&mut buf, &mut app);
        assert!(app.players.pages.pending.is_none());
        assert!(app.players.pages.retry_after.is_none());
    }
    app.players.pages.retry_after = Some(queue_retry());
    app.inspect(0, "test-2".into());
    assert_eq!(app.selected.as_deref(), Some("test-2"));
    app.poll_pages();
    assert!(app.players.pages.retry_after.is_none());
    assert!(!app.players.pages.attempted);
    app.players.pages.scope = app.page_scope();
    app.players.pages.simulated = true;
    app.players.pages.manual = true;
    ctx.frame(&mut buf, &mut app);
    assert!(app.players.pages.pending.is_some());
    app.players.pages.submission_failed(PageError::Busy);
    app.players.pages.retry_after = Some(std::time::Instant::now());
    ctx.frame(&mut buf, &mut app);
    let serial = app.players.pages.pending.as_ref().unwrap().serial;
    app.complete_batch(
        serial,
        Ok(Batch {
            details: Default::default(),
            records: vec![],
            next_offset: 0,
            end: true,
            archived: false,
        }),
    );
    ctx.frame(&mut buf, &mut app);
    assert!(app.players.pages.stopped);
    assert!(app.players.pages.pending.is_none());
    Ok(())
}
#[test]
fn manual_selection_loads_once() -> Result<()> {
    let mut app = manual_selection_fixture()?;
    let mut buf = cpui::Offscreen::new(1080., 800., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    ctx.frame(&mut buf, &mut app);
    let serial = app.players.pages.pending.as_ref().unwrap().serial;
    let records = (1..=20)
        .map(|i| {
            let mut g = app.games[0].clone();
            g.game_id = 100000 + i;
            g
        })
        .collect();
    app.complete_batch(
        serial,
        Ok(Batch {
            details: Default::default(),
            records,
            next_offset: 20,
            end: false,
            archived: false,
        }),
    );
    for _ in 0..4 {
        ctx.frame(&mut buf, &mut app);
    }
    assert_eq!(app.players.pages.temporary.len(), 20);
    assert_eq!(
        app.games.iter().filter(|m| app.focus(m).is_some()).count(),
        21
    );
    assert!(app.players.pages.pending.is_none());
    assert!(!ctx.accessibility().nodes.iter().any(|(_, n)| {
        n.label()
            .or(n.value())
            .is_some_and(|v| v.contains("新增 ") || v.contains("核对 "))
    }));
    app.request_page();
    let serial = app.players.pages.pending.as_ref().unwrap().serial;
    app.complete_batch(
        serial,
        Ok(Batch {
            details: Default::default(),
            records: vec![],
            next_offset: 20,
            end: true,
            archived: false,
        }),
    );
    assert!(app.players.pages.stopped);
    assert_eq!(app.detach().len(), 20);
    assert_eq!(app.games.len(), 1);
    Ok(())
}
#[test]
fn member_page_navigation() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    app.games.truncate(1);
    let g = &mut app.games[0];
    g.platform_id = "HN1".into();
    for (i, p) in g.participants.iter_mut().enumerate() {
        p.platform_id = "HN1".into();
        p.puuid = format!("test-{i}");
    }
    app.apply_events([
        BridgeEvent::Account("test-0".into()),
        BridgeEvent::Connected("HN1".into(), "测试".into()),
    ]);
    app.automation.history = true;
    app.automation.archive = true;
    app.page = 1;
    app.inspect(0, "test-1".into());
    app.players.pages.scope = app.page_scope();
    app.players.pages.simulated = true;
    let req = app.begin_older_page().unwrap();
    let mut newer = app.games[0].clone();
    newer.game_creation += 1;
    newer.game_id = 100;
    app.park();
    app.complete_batch(req.serial, Err(PageError::Repeated));
    assert!(!app.players.pages.stopped);
    app.activate(0);
    app.complete_batch(
        req.serial,
        Ok(Batch {
            details: Default::default(),
            records: vec![newer],
            next_offset: 1,
            end: true,
            archived: true,
        }),
    );
    assert_eq!(app.index, 1);
    assert_eq!(app.origin, Some(1));
    assert_eq!(app.games[0].game_id, 100);
    assert!(app.players.pages.temporary.is_empty());
    let mut buf = cpui::Offscreen::new(1080., 800., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut app);
    }
    let tree = ctx.accessibility();
    for text in [
        "加载更早",
        "已到末页",
        "返回对局",
        "下页",
        "搜索玩家",
    ] {
        let rect = tree
            .nodes
            .iter()
            .find_map(|(_, n)| {
                n.label()
                    .or(n.value())
                    .filter(|v| v.contains(text))
                    .and_then(|_| n.bounds())
            })
            .expect(text);
        assert!(
            rect.x0 >= 0.
                && rect.x1 <= 1080.
                && rect.y0 >= 0.
                && rect.y1 <= 800.
                && rect.x1 > rect.x0
                && rect.y1 > rect.y0,
            "{text}"
        );
    }
    if let Some(dir) = std::env::var_os("TABS_QA") {
        let mut bytes = b"P6\n1080 800\n255\n".to_vec();
        bytes.extend(
            buf.snapshot()
                .pixels
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
        );
        std::fs::write(std::path::Path::new(&dir).join("member.ppm"), bytes)?;
    }
    for (err, label) in [
        (PageError::Hidden, "无法加载该玩家的战绩"),
        (PageError::Unverified, "暂未确认"),
        (PageError::ProfileRetrying, "自动重试"),
        (PageError::ProfileMismatch, "身份不一致"),
        (PageError::ProfileUnavailable, "无法加载资料"),
        (PageError::ProfileInvalid, "内容异常"),
        (PageError::LoginExpired, "401"),
        (PageError::Refused, "403"),
        (PageError::RateLimited, "查询频繁"),
        (PageError::SessionMissing, "战绩会话不可用"),
        (PageError::Unavailable, "连接不可用"),
    ] {
        app.players.pages.error(err);
        ctx.frame(&mut buf, &mut app);
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(label))),
            "{label}"
        );
    }
    app.back();
    assert_eq!((app.page, app.index, app.games.len()), (1, 1, 2));
    Ok(())
}

#[derive(Default)]
struct Recent {
    results: ResultsByPlayer,
    key: Option<(String, GameKey)>,
    more: std::collections::HashSet<String>,
    jobs: std::collections::HashMap<String, Cursor>,
    games: Vec<MatchRecord>,
    errors: std::collections::HashMap<String, PageError>,
    limited: std::collections::HashSet<String>,
    retried: std::collections::HashMap<String, Cursor>,
    pending: std::collections::HashSet<String>,
}
fn recent_target(m: &MatchRecord, p: &P, owner: &str) -> bool {
    p.puuid != owner
        && visible_identity(m, p)
        && (p.platform_id.is_empty()
            || core_model::same_platform(&p.platform_id, &m.platform_id))
}
impl PlayerView {
    fn matches_recent(&self, owner: &str, m: &MatchRecord, id: &str, archive: bool) -> bool {
        self.pages.manual
            && !self.dirty
            && self.player.as_deref() == Some(id)
            && self.pages.scope.as_ref().is_some_and(|s| {
                s.0 == owner && core_model::same_platform(&s.1, &m.platform_id) && s.2 == id && s.3 == archive
            })
            && [
                self.origin.as_ref(),
                self.game.as_ref(),
                self.fallback.as_ref(),
            ]
            .into_iter()
            .flatten()
            .any(|k| core_model::same_platform(&k.0, &m.platform_id) && k.1 == m.game_id)
            && self.pages.available()
    }
    fn lends(&self, owner: &str, m: &MatchRecord, id: &str, archive: bool) -> bool {
        (!self.extra.is_empty() || self.pages.offset > 0 || self.pages.stopped)
            && self.matches_recent(owner, m, id, archive)
    }
    fn awaiting_first(&self, owner: &str, m: &MatchRecord, id: &str, archive: bool) -> bool {
        self.pages.offset == 0
            && self.extra.is_empty()
            && self.pages.pending.as_ref().is_some_and(|req| {
                req.account == owner && core_model::same_platform(&req.platform, &m.platform_id) && req.player == id
            })
            && self.matches_recent(owner, m, id, archive)
    }
    fn poll_first(&mut self) {
        let pages = &mut self.pages;
        let result = pages.cursor.as_mut().and_then(Cursor::poll);
        #[cfg(test)]
        let result = result.or_else(|| pages.delivered.take());
        let Some((serial, result)) = result else {
            return;
        };
        let Some(req) = pages.pending.take() else {
            return;
        };
        if serial != req.serial {
            pages.error(PageError::Stale);
            return;
        }
        // Only non-owner manual pages reach here. activate() restores temporary keys.
        if let Some(page) = pages.accept(&req, result, false) {
            pages.offset = page.next_offset;
            for m in &page.records {
                remember_results(&mut pages.results, m, page.details.get(&m.game_id));
            }
            self.extra = page.records;
        }
    }
}
impl Recent {
    fn transient(e: &PageError) -> bool {
        matches!(
            e,
            PageError::Busy
                | PageError::RateLimited
                | PageError::Unavailable
                | PageError::Failed
                | PageError::SessionMissing
        )
    }
    fn error_label(e: &PageError, secs: u64) -> String {
        match e {
            PageError::Refused => "服务拒绝",
            PageError::LoginExpired => "登录失效",
            PageError::Busy => "查询繁忙",
            PageError::RateLimited if secs > 0 => return format!("还需等待{secs}秒"),
            PageError::RateLimited => "可手动重试",
            _ => "未能加载",
        }
        .into()
    }
    fn fail(&mut self, id: String, error: PageError) {
        if error == PageError::RateLimited && self.limited.insert(id.clone()) {
            return;
        }
        self.errors.insert(id, error);
    }
    fn queued(&self, id: &str) -> bool {
        !self.jobs.contains_key(id) && !self.errors.contains_key(id)
    }
}
impl Dashboard {
    fn recent_owner(&self, m: &MatchRecord) -> Option<&str> {
        let owner = self.verified_player(m)?;
        (self.page == 1
            && self.live.is_none()
            && self.automation.history
            && !self.region_pending
            && m.source == "sgp"
            && m.game_id > 0
            && self
                .login
                .as_ref()
                .is_some_and(|l| l.0 == platform_code(&m.platform_id) && l.1 == owner))
        .then_some(owner)
    }
    fn update_recent(&mut self, ui: &mut Ui) {
        let Some((m, owner)) = self
            .games
            .get(self.index)
            .and_then(|m| Some((m, self.recent_owner(m)?.to_owned())))
        else {
            return;
        };
        // A parked tab can own a delivered reply even after the worker released its flight.
        for v in &mut self.players.parked {
            if let Some(req) = &v.pages.pending
                && v.awaiting_first(&owner, m, &req.player, self.automation.archive)
                && m.participants
                    .iter()
                    .any(|p| p.puuid == req.player && recent_target(m, p, &owner))
            {
                v.poll_first();
                if v.pages.pending.is_some() {
                    ui.request_repaint_after(std::time::Duration::from_millis(250));
                }
            }
        }
        let cache = &mut self.players.recent;
        let key = (owner.clone(), (crate::platform_code(&m.platform_id), m.game_id));
        if cache.key.as_ref() != Some(&key) {
            let parked = &mut self.players.recent_by_game;
            if let Some((_, game)) = &cache.key {
                parked.insert(game.clone(), std::mem::take(cache));
            }
            *cache = parked.remove(&key.1).unwrap_or_else(|| Recent {
                key: Some(key),
                ..Default::default()
            });
        }
        for id in cache.pending.clone() {
            let Some((_, result)) = cache.jobs.get_mut(&id).and_then(Cursor::poll) else {
                continue;
            };
            cache.pending.remove(&id);
            match result {
                Ok(page) => {
                    cache.retried.remove(&id);
                    if !page.end {
                        cache.more.insert(id.clone());
                    }
                    for mut g in page.records {
                        if g.game_id <= 0
                            || g.game_id == m.game_id
                            || roster_time_ms(g.game_creation) >= roster_time_ms(m.game_creation)
                            || !core_model::same_platform(&g.platform_id, &m.platform_id)
                            || g.game_creation <= 0
                        {
                            continue;
                        }
                        g.participants.retain(|q| q.puuid == id);
                        if g.participants.len() == 1 {
                            remember_results(&mut cache.results, &g, page.details.get(&g.game_id));
                            cache.games.push(g);
                        }
                    }
                }
                Err(e) => {
                    if cache.jobs[&id].valid() && Recent::transient(&e) {
                        cache.more.insert(id.clone());
                        cache.fail(id, e);
                        continue;
                    }
                    let job = cache.jobs.remove(&id).unwrap();
                    cache.games.retain(|g| !g.participants.iter().any(|p| p.puuid == id));
                    if e == PageError::Stale
                        && job.can_requeue()
                        && cache.retried.get(&id).is_none_or(|old| !old.same_connection(&job))
                    {
                        cache.retried.insert(id, job);
                    } else {
                        if e == PageError::Stale { cache.retried.insert(id.clone(), job); }
                        cache.fail(id, e);
                    }
                }
            }
        }
        let stale = cache.jobs.extract_if(|id, job| {
            if m.participants
                .iter()
                .any(|p| p.puuid == *id && recent_target(m, p, &owner))
                && (job.valid() || job.resume_recent() || cache.pending.contains(id) && job.can_requeue())
            {
                return false;
            }
            cache
                .games
                .retain(|g| !g.participants.iter().any(|p| p.puuid == *id));
            cache.errors.insert(id.clone(), PageError::Stale);
            cache.pending.remove(id);
            cache.more.remove(id);
            true
        });
        cache.retried.extend(stale);
        let Some(w) = &self.worker else { return };

        if !cache.pending.is_empty() {
            // Completion wakes the UI. Keep a fallback for invalidated cursors.
            ui.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if !w.recent_ready() {
            ui.request_repaint_after(std::time::Duration::from_millis(150));
            return;
        }
        if w.history_cooldown_secs() > 0 {
            ui.request_repaint_after(std::time::Duration::from_secs(1));
            return;
        }
        // A terminal stale error only applies to the connection that produced it.
        cache.errors.retain(|id, error| {
            if *error == PageError::Stale
                && let Some(old) = cache.retried.get(id)
                && let Ok(current) = w.visible_history(&owner, m, id)
                && !old.same_connection(&current)
            {
                cache.retried.remove(id);
                return false;
            }
            true
        });
        // A first page can run before the login token reaches storage.
        // Retry only that missing session, once per newly saved revision.
        cache.errors.retain(|id, error| {
            *error != PageError::SessionMissing
                || !cache.jobs.get(id).is_some_and(|job| job.retryable() && job.session_updated())
        });
        if cache.errors.values().any(Recent::transient) && ui.button("重试未加载的战绩").clicked()
        {
            cache.errors.retain(|_, e| !Recent::transient(e));
        }
        // Count the merged, deduplicated rows after applying the match cutoff.
        let more = cache.more.clone();
        for id in more {
            let missing = m.participants.iter().find(|p| p.puuid == id)
                .map_or(0, |p| self.recent_missing(p));
            let cache = &mut self.players.recent;
            if missing == 0 {
                continue; // Keep the cursor available if the sample increases.
            }
            if !cache.jobs.contains_key(&id) {
                cache.more.remove(&id);
                continue;
            }
            if cache.errors.contains_key(&id) {
                continue;
            }
            let wake = ui.waker();
            match cache.jobs.get_mut(&id).unwrap().request_recent(missing, move || wake.wake()) {
                Ok(()) => {
                    cache.more.remove(&id);
                    cache.pending.insert(id);
                    ui.request_repaint();
                }
                Err(PageError::Busy) => ui.request_repaint_after(std::time::Duration::from_millis(150)),
                Err(e) => cache.fail(id, e),
            }
        }
        let cache = &self.players.recent;
        let mut targets: Vec<_> = m
            .participants
            .iter()
            .filter(|p| recent_target(m, p, &owner) && cache.queued(&p.puuid))
            .filter_map(|p| {
                let missing = self.recent_missing(p);
                (missing > 0).then_some((p, missing))
            })
            .collect();
        targets.sort_by_key(|(p, _)| cache.retried.contains_key(&p.puuid));
        let cache = &mut self.players.recent;
        for (p, missing) in targets {
            if !cache.queued(&p.puuid)
                || self.players.parked.iter().any(|v| {
                    v.awaiting_first(&owner, m, &p.puuid, self.automation.archive)
                })
            {
                continue;
            }
            let id = p.puuid.clone();
            match w.visible_history(&owner, m, &id).and_then(|mut c| {
                if cache.retried.get(&id).is_some_and(|old| !old.same_connection(&c)) {
                    cache.retried.remove(&id);
                }
                if cache.retried.get(&id).is_some_and(|old| !old.can_requeue())
                {
                    return Err(PageError::Stale);
                }
                let wake = ui.waker();
                c.request_recent(missing, move || wake.wake())?;
                Ok(c)
            }) {
                Ok(c) => {
                    cache.jobs.insert(id.clone(), c);
                    cache.pending.insert(id);
                    ui.request_repaint();
                }
                Err(PageError::Busy) => {
                    ui.request_repaint_after(std::time::Duration::from_millis(150))
                }
                Err(e) => {
                    cache.fail(id, e);
                    ui.request_repaint();
                }
            }
        }
    }
    fn recent_label(&self, m: &MatchRecord, p: &P, n: usize) -> String {
        let Some(owner) = self.recent_owner(m).filter(|o| recent_target(m, p, o)) else {
            return String::new();
        };
        let cache = &self.players.recent;
        let id = &p.puuid;
        let status = if n >= self.automation.count.clamp(1, RECENT_SIZE) || self
            .players
            .parked
            .iter()
            .any(|v| v.lends(owner, m, id, self.automation.archive))
        {
            return String::new();
        } else if let Some(e) = cache.errors.get(id) {
            let secs = self
                .worker
                .as_ref()
                .map_or(0, |w| w.history_cooldown_secs());
            return Recent::error_label(e, secs);
        } else if cache.pending.contains(id) {
            "加载中"
        } else if cache.jobs.contains_key(id) {
            return String::new();
        } else if let Some(secs) = self
            .worker
            .as_ref()
            .map(|w| w.history_cooldown_secs())
            .filter(|n| *n > 0)
        {
            return format!("还需等待{secs}秒");
        } else if self.worker.is_none() {
            "未连接"
        } else {
            "排队中"
        };
        status.into()
    }
    fn recent_missing(&self, p: &P) -> usize {
        self.automation.count.clamp(1, RECENT_SIZE)
            .saturating_sub(self.combined_recent(p).len())
    }
    fn combined_recent(&self, p: &P) -> Vec<(usize, &P, &MatchRecord)> {
        let Some(selected) = self.games.get(self.index) else {
            return Vec::new();
        };
        let mut rows: Vec<_> = self
            .history(p)
            .into_iter()
            .map(|(i, q)| (i, q, &self.games[i]))
            .collect();
        let mut seen: std::collections::HashSet<_> = rows.iter().map(|r| r.2.game_id).collect();
        let cache = &self.players.recent;
        let same_match = cache.key.as_ref().is_none_or(|(owner, (region, id))| {
            self.recent_owner(selected) == Some(owner.as_str())
                && core_model::same_platform(&region, &selected.platform_id) && *id == selected.game_id
                && recent_target(selected, p, owner)
        });
        // Borrow directly from the tab so closing it leaves no copied history.
        let borrowed =
            self.recent_owner(selected)
                .filter(|o| recent_target(selected, p, o))
                .into_iter()
                .flat_map(|owner| {
                    self.players.parked.iter().filter(move |v| {
                        v.lends(owner, selected, &p.puuid, self.automation.archive)
                    })
                })
                .flat_map(|v| v.extra.iter());
        let cached = cache.games.iter().take(if same_match { cache.games.len() } else { 0 });
        for (i, g) in cached.chain(borrowed).enumerate() {
            if core_model::same_platform(&g.platform_id, &selected.platform_id)
                && g.game_id > 0
                && g.game_creation > 0
                && roster_time_ms(g.game_creation) < roster_time_ms(selected.game_creation)
                && let Some(q) = g.participants.iter().find(|q| q.puuid == p.puuid)
                && history_visible(g, q)
                && seen.insert(g.game_id)
            {
                rows.push((self.games.len() + i, q, g));
            }
        }
        rows.sort_by_key(|r| std::cmp::Reverse(roster_time_ms(r.2.game_creation)));
        rows.truncate(RECENT_SIZE);
        rows
    }
}

#[test]
fn history_connection_recovery() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    let mut game = Dashboard::demo_fixture()?.games.remove(0);
    game.platform_id = "GZ100".into();
    for (i, p) in game.participants.iter_mut().enumerate() {
        p.platform_id = "GZ100".into();
        p.puuid = format!("test-{i}");
    }
    app.games = vec![game];
    app.page = 1;
    app.inspect(0, "test-1".into());
    let draw = |app: &mut Dashboard, width, expected: &str| -> Result<()> {
        let mut buf = cpui::Offscreen::new(width, 850., 1.)?;
        let mut ctx = cpui::Context::new(Theme::light());
        for _ in 0..3 {
            ctx.frame(&mut buf, app);
        }
        let tree = ctx.accessibility();
        let bounds = |s: &str| {
            tree.nodes
                .iter()
                .find_map(|(_, n)| {
                    n.label()
                        .or(n.value())?
                        .contains(s)
                        .then(|| n.bounds())
                        .flatten()
                })
                .unwrap_or_else(|| panic!("missing {s}"))
        };
        let b = bounds("加载更早");
        let t = bounds(expected);
        assert!(
            t.x1 <= width as f64 && (t.y0 >= b.y1 || t.x0 >= b.x1),
            "{t:?} {b:?}"
        );
        Ok(())
    };
    draw(&mut app, 900., "未连接")?;
    let connect = || BridgeEvent::Connected("TENCENT-GZ100".into(), "合成".into());
    app.apply_events([BridgeEvent::Connected("TENCENT".into(), "合成".into())]);
    draw(&mut app, 900., "未识别登录大区")?;
    app.apply_events([connect()]);
    assert!(app.page_scope().is_none());
    draw(&mut app, 900., "联盟二区账号待核验")?;
    let account = || BridgeEvent::Account("test-0".into());
    app.apply_events([account()]);
    assert_eq!(app.page_scope().unwrap().2, "test-1");
    app.players.pages.scope = app.page_scope();
    app.players.pages.manual = true;
    app.players.pages.simulated = true;
    let mut buf = cpui::Offscreen::new(1280., 850., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    ctx.frame(&mut buf, &mut app);
    let serial = app.players.pages.pending.as_ref().unwrap().serial;
    app.apply_events([account(), connect()]);
    app.complete_batch(serial, Err(PageError::Refused));
    draw(&mut app, 1280., "403")?;
    assert!(app.players.pages.pending.is_none());
    for (error, text) in [
        (PageError::LoginExpired, "401"),
        (PageError::RateLimited, "查询频繁"),
        (PageError::Unavailable, "连接不可用"),
    ] {
        app.players.pages.error(error);
        draw(&mut app, 900., text)?;
        assert!(app.players.pages.pending.is_none());
    }
    app.client.reset_requested = true;
    app.reset_client_view();
    assert!(app.login.is_none() && app.page_scope().is_none());
    app.apply_events([connect()]);
    assert!(app.page_scope().is_none());
    app.apply_events([account()]);
    assert_eq!(app.page_scope().unwrap().2, "test-1");
    assert!(!app.players.pages.attempted);
    app.apply_events([BridgeEvent::Mode(AppMode::Offline)]);
    assert!(app.page_scope().is_none());
    app.apply_events([account(), connect()]);
    assert_eq!(app.page_scope().unwrap().2, "test-1");
    app.leave_players();
    app.resume_players();
    assert_eq!(app.page_scope().unwrap().2, "test-1");
    assert!(concrete_platform("CN-OTHER").is_none());
    app.games[0].participants[1].riot_name.clear();
    assert!(app.page_scope().is_none());
    assert!(app.history_scope().unwrap_err().contains("搜索玩家"));
    app.games[0].participants[1].riot_name = "合成".into();
    app.games[0].participants[2].puuid = "test-1".into();
    assert!(app.page_scope().is_none());
    assert!(app.history_scope().unwrap_err().contains("身份冲突"));
    app.games[0].participants[2].puuid = "test-2".into();
    app.apply_events([BridgeEvent::Connected("NJ100".into(), "合成".into())]);
    assert_ne!(app.selected.as_deref(), Some("test-1"));
    app.inspect(0, "test-1".into());
    draw(&mut app, 900., "当前联盟一区")?;
    Ok(())
}

#[test]
fn parked_first_page_on_return() -> Result<()> {
    let mut app = manual_selection_fixture()?;
    app.games[0].source = "sgp".into();
    app.games[0].game_creation = 100;
    app.games[0].game_id = 100;
    for p in &mut app.games[0].participants { p.game_id = 100; }
    let serial = app.begin_older_page().unwrap().serial;
    app.back();
    app.automation.history = true;
    let mut buf = cpui::Offscreen::new(880., 800., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    ctx.frame(&mut buf, &mut app);
    assert!(app.players.parked[0].pages.pending.is_some());
    let mut g = app.games[0].clone();
    g.game_id = 99;
    g.game_creation = 99;
    app.players.parked[0].pages.delivered = Some((
        serial,
        Ok(Batch {
            details: Default::default(),
            records: vec![g],
            next_offset: 20,
            end: false,
            archived: false,
        }),
    ));
    ctx.frame(&mut buf, &mut app);
    let v = &app.players.parked[0];
    assert!(v.pages.pending.is_none());
    assert!(v.lends("test-0", &app.games[0], "test-1", true));
    assert_eq!(app.games.len(), 1);
    app.page = 2;
    app.resume_players();
    assert_eq!(app.games.len(), 2);
    assert_eq!(app.players.pages.offset, 20);
    assert!(app.begin_older_page().is_some());
    Ok(())
}
#[test]
fn parked_first_page_failure_and_empty() -> Result<()> {
    for failed in [true, false] {
        let mut app = manual_selection_fixture()?;
        app.games[0].source = "sgp".into();
        app.games[0].game_id = 100;
        for p in &mut app.games[0].participants { p.game_id = 100; }
        let serial = app.begin_older_page().unwrap().serial;
        app.back();
        app.automation.history = true;
        let result = if failed {
            Err(PageError::Failed)
        } else {
            Ok(Batch {
            details: Default::default(),
                records: vec![],
                next_offset: 0,
                end: true,
                archived: false,
            })
        };
        app.players.parked[0].pages.delivered = Some((serial, result));
        let mut buf = cpui::Offscreen::new(880., 800., 1.)?;
        let mut ctx = cpui::Context::new(Theme::light());
        ctx.frame(&mut buf, &mut app);
        let v = &app.players.parked[0];
        assert!(v.pages.pending.is_none());
        assert_eq!(v.lends("test-0", &app.games[0], "test-1", true), !failed);
    }
    Ok(())
}
#[test]
fn parked_history_cutoff_and_revocation() -> Result<()> {
    let mut app = manual_selection_fixture()?;
    app.games[0].source = "sgp".into();
    app.games[0].game_creation = 100;
    app.games[0].game_id = 100;
    for p in &mut app.games[0].participants { p.game_id = 100; }
    let mut buf = cpui::Offscreen::new(880., 800., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    ctx.frame(&mut buf, &mut app);
    let serial = app.players.pages.pending.as_ref().unwrap().serial;
    let records = (90..110)
        .map(|i| {
            let mut g = app.games[0].clone();
            g.game_id = i;
            for p in &mut g.participants { p.game_id = i; }
            g.game_creation = i;
            g
        })
        .collect();
    app.complete_batch(
        serial,
        Ok(Batch {
            details: Default::default(),
            records,
            next_offset: 20,
            end: false,
            archived: false,
        }),
    );
    assert_eq!(app.games.len(), 20);
    app.back();
    assert_eq!(app.games.len(), 1);
    let count =
        |app: &Dashboard, i: usize| app.combined_recent(&app.games[0].participants[i]).len();
    assert_eq!(count(&app, 1), 1);
    app.automation.history = true;
    ctx.frame(&mut buf, &mut app);
    assert_eq!(count(&app, 1), 11);
    assert_eq!(count(&app, 2), 1);
    assert!(
        app.recent_label(&app.games[0], &app.games[0].participants[1], 11)
            .is_empty()
    );
    assert!(!ctx.accessibility().nodes.iter().any(|(_, n)| {
        n.label()
            .or(n.value())
            .is_some_and(|s| s.contains("截至本局 11 场") || s.contains("临时显示"))
    }));
    app.games[0].game_id += 1;
    for p in &mut app.games[0].participants { p.game_id += 1; }
    assert_eq!(count(&app, 1), 1);
    app.games[0].game_id -= 1;
    for p in &mut app.games[0].participants { p.game_id -= 1; }
    app.account.push('x');
    assert_eq!(count(&app, 1), 1);
    app.account.pop();
    app.automation.history = false;
    app.poll_pages();
    assert_eq!(count(&app, 1), 1);
    app.automation.history = true;
    assert_eq!(count(&app, 1), 11);
    app.players.parked[0].pages.simulated = false;
    assert_eq!(count(&app, 1), 1);
    app.players.parked.clear();
    assert_eq!(count(&app, 1), 1);
    Ok(())
}

#[test]
fn recent_queue_skips_failures_and_waits_on_limit() -> Result<()> {
    let app = manual_selection_fixture()?;
    let m = &app.games[0];
    let mut cache = Recent::default();
    let mut ids = Vec::new();
    while let Some(p) = m
        .participants
        .iter()
        .find(|p| recent_target(m, p, &app.account) && cache.queued(&p.puuid))
    {
        ids.push(p.puuid.clone());
        cache.fail(
            p.puuid.clone(),
            if ids.len() == 1 {
                PageError::Refused
            } else {
                PageError::Busy
            },
        );
    }
    assert_eq!(ids.len(), 9);
    assert!(!cache.queued(&ids[0]));
    cache.fail("limited".into(), PageError::RateLimited);

    assert!(cache.queued("limited"));
    cache.fail("limited".into(), PageError::RateLimited);
    assert!(!cache.queued("limited"));
    Ok(())
}

#[test]
fn edge_second_limit_requires_manual_retry() {
    let mut cache = Recent::default();
    let id = "limited";
    let mut requests = 0;
    for secs in [0, 5, 1, 0, 4, 1, 0, 0] {
        if secs == 0 && cache.queued(id) {
            requests += 1;
            cache.fail(id.into(), PageError::RateLimited);
        }
        if requests == 2 && secs > 0 {
            assert_eq!(
                Recent::error_label(&cache.errors[id], secs),
                format!("还需等待{secs}秒")
            );
        }
    }
    assert_eq!(requests, 2);
    assert_eq!(Recent::error_label(&cache.errors[id], 0), "可手动重试");
    cache.errors.retain(|_, e| !Recent::transient(e));
    assert!(cache.queued(id));
    requests += 1;
    cache.fail(id.into(), PageError::RateLimited);
    assert!(!cache.queued(id));
    assert_eq!(requests, 3);
}

#[test]
fn temporary_page_remake_is_not_a_defeat() {
    let p = P { puuid: "player".into(), game_id: 11, ..Default::default() };
    let game = MatchRecord { game_id: 11, participants: vec![p.clone()], ..Default::default() };
    let mut details = Details::new();
    core_model::ParticipantResult::Remake.write_to(&mut details, &p.puuid);
    let mut pages = Paging::default();
    remember_results(&mut pages.results, &game, Some(&details));
    let cache = std::cell::RefCell::new(Details::new());
    let rows = Records::new(cache.borrow()).with_pages(&pages);
    assert_eq!(history_result(&rows, &game, &p), (None, true));
    assert_eq!(rows.win(&p), None);
}

#[test]
fn stopped_refresh_preserves_archive_navigation() -> Result<()> {
    let mut app = manual_selection_fixture()?;
    let old = app.games[0].clone();
    let mut new = old.clone();
    new.game_creation += 10000;
    new.game_id += 10000;
    app.players.pages.stopped = true;
    app.players.pages.offset = 40;
    for records in [vec![], vec![new.clone()]] {
        let req = app.begin_older_page().unwrap();
        app.players.pages.refreshing = true;
        app.complete_batch(req.serial, Ok(Batch {
            next_offset: 40 + records.len(),
            details: Default::default(), records, end: false, archived: false,
        }));
        assert!(app.players.pages.stopped && !app.players.pages.refreshing);
        assert_eq!(app.games[app.index].game_id, old.game_id);
    }
    assert_eq!(app.games.len(), 2);
    assert_eq!(app.players.pages.offset, 41);
    assert_eq!(app.games[0].game_id, new.game_id);
    app.selected = Some(app.account.clone());
    app.players.home.cards.expanded = Some(old.game_id);
    let mut rows = Details::new();
    rows.entry("previous".into()).or_default();
    app.details.replace(Some((String::new(),0,rows)));
    let mut own = new.clone();
    own.game_id += 1;
    own.game_creation += 1;
    app.apply_events([BridgeEvent::Archived(own.clone()),BridgeEvent::Archived(own.clone())]);
    assert_eq!(app.games.len(),3);
    assert!(app.details.borrow().as_ref().unwrap().2.contains_key("previous"));
    assert_eq!(app.players.home.cards.expanded,Some(old.game_id));
    assert_eq!(app.games[0].game_id,own.game_id);
    assert_eq!(app.games[app.index].game_id,old.game_id);
    Ok(())
}
