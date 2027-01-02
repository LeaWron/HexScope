include!("player_search.rs");
include!("older_ui.rs");
include!("history_home.rs");
include!("review.rs");
include!("review_nav.rs");
type GameKey = (String, i64);
#[derive(Default)]
pub(super) struct PlayerTabs {
    previews: SearchPreviews,
    nav: Navigation,
    reviews: std::cell::RefCell<Reviews>,
    recent: Recent,
    recent_by_game: std::collections::HashMap<GameKey, Recent>,
    revealed: Option<(usize, usize, usize)>,
    home: HistoryHome,
    lookup: Lookup,
    live_lookups: std::collections::HashMap<String, Lookup>,
    parked: Vec<PlayerView>,
    active: usize,
    resume: usize,
    size: usize,
    number: usize,
    blank: bool,
    dirty: bool,
    waiting: bool,
    pages: Paging,
}
struct PlayerView {
    id: u64,
    cutoff: Option<GameKey>,
    home: HistoryHome,
    lookup: Lookup,
    waiting: bool,
    pages: Paging,
    extra: Vec<MatchRecord>,
    fallback: Option<GameKey>,
    game: Option<GameKey>,
    player: Option<String>,
    query: String,
    profile: Option<PlayerProfile>,
    origin: Option<GameKey>,
    previous: Option<(GameKey, String)>,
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
    pub(super) fn confirm_login(&mut self) {
        let Some(card) = &self.connected else { return };
        let region = platform_code(&card.region);
        let id = self.account.to_ascii_lowercase();
        if !self.sidebar_verified
            || region == "DEMO"
            || !league_bridge::public_identity(&self.account, &self.account)
            || ["demo", "temp", "temporary"].iter().any(|prefix| {
                id == *prefix
                    || id.starts_with(&format!("{prefix}-"))
                    || id.starts_with(&format!("{prefix}_"))
            })
        {
            return;
        }
        let key = (region, self.account.clone());
        if self.login.as_ref() == Some(&key) {
            return;
        }
        self.login = Some(key);
        self.reset_history_session();
        if self.selected.is_some() {
            return;
        }
        self.page = 2;
        self.open_self_history();
    }

    fn open_self_history(&mut self) {
        self.players.waiting = true;
        self.resolve_landing();
    }

    // Restore only an explicit selection from a permanent match. Never carry
    // a lookup, cursor, temporary result or parked view across login.
    pub(super) fn reset_history_session(&mut self) {
        let target =
            (self.page == 2 && !self.players.dirty && self.players.lookup.history.is_none()
                && self.players.home.review_source.is_none())
                .then(|| self.game_key(self.index).zip(self.selected.clone()))
                .flatten()
                .filter(|(key, _)| !self.players.pages.temporary.contains(key));
        self.reset_players();
        if let Some((key, id)) = target
            && let Some(i) = self.locate_game(&key)
            && self
                .login
                .as_ref()
                .is_none_or(|l| concrete_platform(&key.0).as_ref() == Some(&l.0))
        {
            self.inspect(i, id);
        }
    }

    fn waiting_for_self(&self) -> bool {
        self.players.waiting && self.selected.is_none() && self.queries[1].is_empty()
    }

    pub(super) fn resolve_landing(&mut self) {
        if !self.players.waiting || self.page != 2 {
            return;
        }
        if !self.waiting_for_self() {
            self.players.waiting = false;
            return;
        }
        if let Some((i, _)) = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m.participants
                    .iter()
                    .any(|p| self.mine(m, p) && history_visible(m, p))
            })
            .max_by_key(|(_, m)| m.game_creation)
        {
            self.players.waiting = false;
            self.index = i;
            self.selected = Some(self.account.clone());
            self.analyze();
        }
    }

    fn game_key(&self, i: usize) -> Option<GameKey> {
        self.games
            .get(i)
            .map(|m| (crate::platform_code(&m.platform_id), m.game_id))
    }
    fn locate_game(&self, k: &GameKey) -> Option<usize> {
        self.games
            .iter()
            .position(|m| core_model::same_platform(&m.platform_id, &k.0) && m.game_id == k.1)
    }
    fn park(&mut self) {
        self.players.pages.cancel_forward();
        self.players.lookup.cancel_queue();
        self.timeline.take();
        let game = self.game_key(self.index);
        let previous = self.previous_player.take().and_then(|(i,id)| self.game_key(i).map(|k| (k,id)));
        let extra = self.detach();
        let view = PlayerView {
            id: self.players.nav.current,
            cutoff: self.players.nav.cutoff.take(),
            previous,
            home: std::mem::take(&mut self.players.home),
            lookup: std::mem::take(&mut self.players.lookup),
            waiting: self.waiting_for_self(),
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
        self.new_tab_id();
        self.players.active = self.players.parked.len();
        self.clear_view();
    }
    fn clear_view(&mut self) {
        self.players.home = HistoryHome::default();
        self.players.lookup = Lookup::default();
        self.timeline.take();
        self.players.waiting = false;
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
        self.players.revealed = None;
        let v = self.players.parked.remove(n);
        self.clear_view();
        self.players.active = n;
        self.players.nav.current = v.id;
        self.players.nav.cutoff = v.cutoff;
        self.players.waiting = v.waiting;
        if !v
            .pages
            .invalid(self.automation.history, self.automation.archive)
        {
            self.players.pages = v.pages;
            self.players.pages.temporary.clear();
            if !v.extra.is_empty() {
                self.attach_records(v.extra);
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
        self.players.home = v.home;
        self.players.home.data=None;
        self.players.home.restore=true;
        self.players.lookup = v.lookup;
        self.queries[1] = v.query;
        self.origin = v.origin.as_ref().and_then(|k| self.locate_game(k));
        self.previous_player = v.previous.and_then(|(k,id)| {
            let i = self.locate_game(&k)?;
            self.games[i].participants.iter().any(|q| q.puuid == id && history_visible(&self.games[i],q)).then_some((i,id))
        });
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
        self.resolve_landing();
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
        self.players.waiting = false;
        self.index = 0;
        self.selected = None;
        self.profile = None;
        self.previous_player = None;
        self.status.clear();
    }
    fn existing(&self, i: usize, id: &str) -> Option<usize> {
        self.players.parked.iter().position(|v| {
            v.cutoff.is_none() && v.player.as_deref() == Some(id)
                && v.game
                    .as_ref()
                    .is_some_and(|k| core_model::same_platform(&k.0, &self.games[i].platform_id))
        })
    }
    fn search_visible(&self) -> bool {
        (self.players.blank && self.selected.is_none()) || self.games.is_empty() || !self.queries[1].is_empty()
    }

    fn owner_record(&self, m: &MatchRecord, region: &str) -> bool {
        platform_code(&m.platform_id) == region
            && m.participants.iter().any(|p| p.puuid == self.account && Self::history_sample(m, p))
            && !self.players.pages.temporary.contains(&(crate::platform_code(&m.platform_id), m.game_id))
    }

    fn local_owner_game(&self) -> Option<usize> {
        let region = self.review_region()?;
        self.games.iter().position(|m| self.owner_record(m, &region))
    }

    pub(super) fn open_review(&mut self, index: usize) {
        if let Some(key) = self.game_key(index) {
            self.show_game(key, self.account.clone(), false);
        }
    }

    pub(super) fn recent_controls(&mut self, ui: &mut Ui) {
        let Some(r) = &self.recent else { return; };
        let id = r.game.game_id;
        let region = platform_code(&r.game.platform_id);
        let saved = self.locate_game(&(region.clone(), id))
            .filter(|&i| self.owner_record(&self.games[i], &region));
        let older = self.games.iter().position(|m| m.game_id != id && self.owner_record(m, &region)
            && (r.game.game_creation <= 0 || m.game_creation <= r.game.game_creation));
        ui.text(format!("#{id}"));
        if let Some(i) = older && ui.button("上一场").clicked() {
            self.review_key = self.game_key(i);
            self.live_focus = None;
        }
        if let Some(i) = saved && ui.button("完整复盘").clicked() {
            self.open_review(i);
        }
    }

    pub(super) fn idle_controls(&mut self, ui: &mut Ui, mut i: usize) {
        let region = platform_code(&self.games[i].platform_id);
        let older = (i + 1..self.games.len()).find(|&j| self.owner_record(&self.games[j], &region));
        let newer = (0..i).rev().find(|&j| self.owner_record(&self.games[j], &region));
        if let Some(j) = older && ui.button("上一场").clicked() {
            i = j;
            self.review_key = self.game_key(i);
        }
        if let Some(j) = newer && ui.button("下一场").clicked() {
            i = j;
            self.review_key = self.game_key(i);
        }
        if self.recent.is_some() && ui.button("刚结束的对局").clicked() {
            self.review_key = None;
        }
        if self.index != i {
            self.index = i;
            self.analyze();
        }
        let m = &self.games[i];
        if let Some(p) = m.participants.iter().find(|p| p.puuid == self.account) {
            let records = Self::records(&self.db, &self.games, &self.details);
            ui.text(format!("{} · {} · {} · {}", match_mode(m), start_label(records.start(m), true),
                records.compact_result(p), self.hero_label(p.champion_id)));
        }
        if ui.button("完整复盘").clicked() {
            self.open_review(i);
        }
    }

    pub(super) fn idle_record(&mut self) -> Option<usize> {
        self.login.as_ref()?;
        let region = self.review_region()?;
        if let Some(key) = &self.review_key {
            let current = if self.game_key(self.index).as_ref() == Some(key) {
                Some(self.index)
            } else {
                self.locate_game(key)
            };
            if let Some(i) = current.filter(|&i| self.owner_record(&self.games[i], &region)) {
                return Some(i);
            }
            self.review_key = None;
        }
        if let Some((owner, platform, index)) = &self.idle_latest
            && owner == &self.account && core_model::same_platform(platform, &region)
        {
            return *index;
        }
        #[cfg(test)]
        {
            self.idle_scans += 1;
        }
        let index = self.local_owner_game();
        self.idle_latest = Some((self.account.clone(), region, index));
        index
    }

    fn strip(&mut self, ui: &mut Ui) {
        let back = match self.players.nav.trail.last() {
            Some(Destination::Match) => "返回对局",
            Some(Destination::Review) => "返回复盘",
            _ => "返回",
        };
        if !self.players.nav.trail.is_empty() && self.origin.is_none() && ui.button(back).clicked() {
            self.navigate_back();
            return;
        }
        let compact = ui.available_width() < 700.;
        let mut switch = None;
        let mut close = None;
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            ui.scroll().both_axes().w_fill().h(32).children(|ui| {
                ui.row().gap(5).items_center().children(|ui| {
                    for n in 0..=self.players.parked.len() {
                        let active = n == self.players.active;
                        let (i, id, q, dirty, chosen) =
                            if active {
                                (
                                    Some(self.index),
                                    self.selected.as_ref(),
                                    &self.queries[1],
                                    self.players.dirty,
                                    self.players.lookup.chosen.as_ref(),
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
                                    v.lookup.chosen.as_ref(),
                                )
                            };
                        let waiting = if active {
                            self.players.waiting
                        } else {
                            self.players.parked[n - usize::from(n > self.players.active)].waiting
                        };
                        let (mut label, tip) = i
                            .and_then(|i| self.games.get(i))
                            .and_then(|m| {
                                let p = m.participants.iter().find(|p| Some(&p.puuid) == id)?;
                                Some((
                                    name(p),
                                    format!(
                                        "{} · {}",
                                        name(p),
                                        crate::region_label(&m.platform_id)
                                    ),
                                ))
                            })
                            .or_else(|| chosen.map(|hit| (
                                hit.label.clone(),
                                format!("{} · {}", hit.label, crate::region_label(&hit.region)),
                            )))
                            .unwrap_or_else(|| {
                                (
                                    if waiting {
                                        self.connected
                                            .as_ref()
                                            .map(|c| c.name.clone())
                                            .unwrap_or_default()
                                    } else if q.is_empty() {
                                        "查询玩家".into()
                                    } else {
                                        q.clone()
                                    },
                                    q.clone(),
                                )
                            });
                        let cutoff = if active { &self.players.nav.cutoff } else {
                            &self.players.parked[n - usize::from(n > self.players.active)].cutoff
                        };
                        if let Some((_, game)) = cutoff {
                            label.push_str(&format!(" · 截至 #{game}"));
                        }
                        if dirty { label.push_str(" *"); }
                        let t = ui.theme();
                        ui.row().items_center().gap(0).rounded(7)
                            .bg(if active { t.accent.alpha(0.18) } else { t.muted })
                            .border(1, if active { t.accent } else { t.border })
                            .children(|ui| {
                                if ui.button(label).small().ghost().tooltip(tip).clicked() {
                                    switch = Some(n);
                                }
                                if !dirty && ui.button("×").small().ghost().w(24).tooltip("关闭页签").clicked() {
                                    close = Some(n);
                                }
                            });
                    }
                });
            });
            if self.connected.is_none() && self.selected.as_ref()!=Some(&self.account)
                && let Some(i) = self.local_owner_game()
                && ui.button("本人档案").clicked(){
                    let key = self.game_key(i).unwrap();
                    if !self.begin_player(&key.0, &self.account.clone()) { return; }
                    let Some(i) = self.locate_game(&key) else {return};
                    self.inspect(i,self.account.clone());
                    self.players.home.detail=false;
                }
            self.lookup_controls(ui);
            if self.players.lookup.history.is_none()
                && (self.queries[1].is_empty() || self.selected.is_some()) {
                let note = self.older_button(ui);
                if !note.is_empty() {
                    ui.text(&note).w(if compact { 76 } else { 158 }).truncate().tooltip(&note).muted().text_size(12);
                }
            }
            if !self.search_tab() {
                self.search_button(ui);
            }
        });
        if let Some(n) = switch.filter(|n| *n != self.players.active) {
            self.players.nav.trail.clear();
            self.park();
            self.activate(n)
        } else if let Some(n) = close {
            self.close_player_tab(n);
        }
    }

    pub(super) fn search_button(&mut self, ui: &mut Ui) {
        let mut theme = ui.theme();
        theme.radius = 15.;
        let clicked = ui.with_theme(theme, |ui| {
            ui.button("搜索玩家").icon(I::Search).small().clicked()
        });
        if clicked {
            if self.page != 2 {
                let previous = self.page;
                self.page = 2;
                self.on_page_change(previous);
            }
            self.open_search_tab();
        }
    }

    fn search_tab(&self) -> bool {
        self.selected.is_none() && self.players.lookup.chosen.is_none()
            && !self.players.waiting && !self.players.dirty && self.search_visible()
    }

    fn open_search_tab(&mut self) {
        if self.search_tab() { self.players.lookup.open = true; return; }
        self.remember_player();
        self.park();
        if let Some(n) = self.players.parked.iter().position(|v| {
            v.player.is_none() && v.lookup.chosen.is_none() && !v.waiting && !v.dirty
                && v.query.is_empty() && v.lookup.name.is_empty() && v.lookup.tag.is_empty()
                && (v.blank || self.games.is_empty())
        }) {
            self.activate(n);
        }
        self.players.lookup.open = true;
    }

    fn close_player_tab(&mut self, n: usize) {
        let id = if n == self.players.active { self.players.nav.current } else {
            self.players.parked[n - usize::from(n > self.players.active)].id
        };
        self.players.nav.trail.retain(|d| *d != Destination::Player(id));
        if self.players.nav.remote == Some(id) || self.players.home.review_source == Some(id)
            || self.players.parked.iter().any(|v| v.home.review_source == Some(id))
        {
            let lookup = if n == self.players.active {
                std::mem::take(&mut self.players.lookup)
            } else {
                std::mem::take(&mut self.players.parked[n - usize::from(n > self.players.active)].lookup)
            };
            self.players.nav.detached.insert(id, lookup);
        }
        if n == self.players.active {
            if self.players.parked.is_empty() {
                self.new_tab_id();
                self.clear_view();
                self.players.revealed = None;
                self.index = 0;
                self.players.home.restore = true;
                if self.connected.is_none() {
                    if let Some(i) = self.local_owner_game() {
                        self.inspect(i, self.account.clone());
                        self.players.home.detail = false;
                    }
                } else if self.review_region().is_some() {
                    self.open_self_history();
                }
            } else {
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
    #[cfg(test)]
    pub(super) fn review(&mut self, ui: &mut Ui) {
        if self.page == 5 { self.full_review(ui); return; }
        ui.row().w_fill().h(44).items_center().children(|ui| self.history_title(ui));
        self.history_content(ui);
    }

    pub(super) fn history_title(&mut self, ui: &mut Ui) {
        if let Some((region, owner, _)) = self.players.reviews.get_mut().scope.clone()
            && (owner != self.account || self.review_region().as_deref() != Some(&platform_code(&region)))
        {
            if self.selected.as_ref() == Some(&owner) {
                self.reset_players();
            } else {
                *self.players.reviews.get_mut() = Reviews::default();
            }
        }
        if !self.refresh_remote_review(ui, self.players.home.review_source) {
            self.clear_view();
            self.players.nav.cutoff = None;
        }
        self.players.waiting = self.waiting_for_self();
        while self.players.nav.trail.last() == Some(&Destination::Player(self.players.nav.current)) {
            self.players.nav.trail.pop();
        }
        self.strip(ui);
    }

    pub(super) fn history_content(&mut self, ui: &mut Ui) {
        let tab = self.players.nav.current;
        ui.key(("player-history", tab), |ui| self.player_content(ui));
    }

    fn player_content(&mut self, ui: &mut Ui) {
        if self.players.blank && self.search_tab() {
            self.players.lookup.open = true;
        }
        if self.search_visible() || self.players.lookup.open {
            self.lookup_bar(ui);
        }
        if self.lookup_body(ui) { self.timeline.take(); return; }
        if self.waiting_for_self() {
            self.timeline.take();
            ui.heading("本人暂无战绩");
            return;
        }
        if self.games.is_empty() && !self.players.blank && self.queries[1].trim().is_empty() {
            self.timeline.take();
            let t = ui.theme();
            ui.column().w_fill().items_center().py(48).gap(12).children(|ui| {
                ui.icon(I::Archive).size(36).text_color(t.accent);
                ui.text("暂无本地战绩").font_semibold().text_size(22);
                if self.connected.is_none() {
                    if ui.button("客户端设置").primary().clicked() {
                        self.page = 4;
                        self.on_page_change(2);
                        self.settings_nav.group = 1;
                    }
                } else if self.sidebar_verified && self.login.is_some() {
                    if ui.button("查看本人战绩").primary().clicked() {
                        self.players.waiting = true;
                    }
                } else {
                    ui.text(self.client_hint().1).muted();
                }
            });
            if self.worker.is_some() && ui.button("重新检测").clicked() { self.client.detect(self.worker.as_ref()); }
            return;
        }
        if self.players.blank && self.selected.is_none() && self.queries[1].trim().is_empty() {
            self.timeline.take();
            ui.heading("输入玩家名字或编号");
            return;
        }
        self.timeline.get_mut().visible = false;
        self.review_body(ui);
        if !self.timeline.get_mut().visible {
            self.timeline.take();
        }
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
    let mut app = Dashboard::demo_fixture()?;
    app.page = 2;
    let mut fixture = app.games[0].clone();
    fixture.game_version = "16.24".into();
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
            for p in &mut m.participants { p.game_id = m.game_id; }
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
                        .filter(|s| if $token == "#001" { *s == $token } else { s.contains($token) })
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
    click!("搜索玩家");
    assert!(view.0.search_visible());
    click!("返回");
    click!("添加备注");
    assert!(view.0.players.home.editing);
    click!("收起备注");
    assert!(!view.0.players.home.editing);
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
    click!("搜索玩家");
    view.0.submit_lookup("旅人".into(), String::new());
    draw!();
    click!("#001");
    assert_eq!(view.0.selected.as_deref(), Some("fixture-1"));
    let restore = view.0.archive_navigation();
    fixture.game_id = 46;
    for p in &mut fixture.participants { p.game_id = fixture.game_id; }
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
    click!("搜索玩家");
    view.0.submit_lookup("旅人#001".into(), String::new());
    draw!();
    click!("#001");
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
    click!("加载更早");
    let batch = |records, next_offset| {
        Ok(Batch {
            details: Default::default(),
            records,
            next_offset,
            end: false,
            archived: false,
        })
    };
    let serial = view.0.players.pages.pending.as_ref().unwrap().serial;
    let local = view.0.games[..20].to_vec();
    view.0.complete_batch(serial, batch(local, 20));
    assert!(view.0.players.pages.note.is_empty());
    draw!();
    click!("加载更早");
    let next = view.0.players.pages.pending.as_ref().unwrap().serial;
    view.0.complete_batch(serial, Err(PageError::Repeated));
    assert!(view.0.players.pages.pending.is_some());
    let mut older = view.0.games[0].clone();
    older.game_id = 99;
    for p in &mut older.participants { p.game_id = older.game_id; }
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
            details: Default::default(),
            records: vec![],
            next_offset: 40,
            end: true,
            archived: false,
        }),
    );
    assert!(view.0.players.pages.note.contains("已到末页"));
    draw!();
    click!("加载更早");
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
    // A local first page must support remote navigation with auto sync off.
    view.0.automation.history = false;
    let older = view.0.games[20..40].to_vec();
    view.0.games.truncate(20);
    view.0.index = 0;
    view.0.players.size = 20;
    view.0.players.pages = Paging {
        manual: true,
        simulated: true,
        scope: view.0.page_scope(),
        ..Default::default()
    };
    view.0.poll_pages();
    draw!();
    click!("下页");
    let first = view.0.players.pages.pending.as_ref().unwrap().serial;
    click!("下页");
    assert_eq!(view.0.players.pages.pending.as_ref().unwrap().serial, first);
    view.0.complete_batch(first, Err(PageError::RateLimited));
    for secs in [7, 1] {
        view.0.players.pages.simulated_secs = secs;
        draw!();
        assert!(ctx.accessibility().nodes.iter().any(|(_, n)| {
            n.label()
                .or(n.value())
                .is_some_and(|v| v.contains(&format!("还需等待{secs}秒")))
        }));
        assert!(view.0.players.pages.pending.is_none());
    }
    view.0.players.pages.simulated_secs = 0;
    draw!();
    assert!(view.0.players.pages.pending.is_none());
    assert_eq!(view.0.players.pages.offset, 0);
    click!("下页");
    let first = view.0.players.pages.pending.as_ref().unwrap().serial;
    view.0
        .complete_batch(first, batch(view.0.games.clone(), 20));
    draw!();
    let second = view.0.players.pages.pending.as_ref().unwrap().serial;
    view.0.complete_batch(second, batch(older, 40));
    draw!();
    assert!(view.0.players.pages.pending.is_none());
    assert_eq!((view.0.index, view.0.games.len()), (20, 40));
    assert!(!view.0.automation.history);
    let pending = view.0.begin_older_page().unwrap();
    view.0.apply_events([BridgeEvent::Account("other".into())]);
    assert!(!view.0.finish_older_page(&pending));
    assert!(view.0.profile.is_none() && view.0.selected.is_none());
    view.0.games.clear();
    draw!();
    assert!(view.0.search_tab());
    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| n.label() == Some("搜索")));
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
        let (account, platform, player, _) = if self.waiting_for_self() {
            self.page_scope()?
        } else {
            let selected = self.selected.as_ref().filter(|s| !s.is_empty())?;
            let m = self.games.get(self.index)?;
            (
                self.verified_player(m)?.to_owned(),
                m.platform_id.clone(),
                selected.clone(),
                self.automation.archive,
            )
        };
        let oldest = self.games.iter().rev().find(|g| {
            core_model::same_platform(&g.platform_id, &platform) && g.participants.iter().any(|p| p.puuid == player)
        });
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let page = OlderPage {
            serial: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            account,
            platform,
            player,
            oldest_game: oldest.map_or(0, |m| m.game_id),
            before_ms: oldest.map_or(0, |m| m.game_creation),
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
    let mut app = Dashboard::demo_fixture()?;
    app.page = 2;
    let mut game = app.games[0].clone();
    game.platform_id = "HN1".into();
    for p in &mut game.participants { p.platform_id = game.platform_id.clone(); }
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
    let mut app = Dashboard::demo_fixture()?;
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
                p.game_id = m.game_id;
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

#[test]
fn login_landing() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    let template = app.games[0].clone();
    let game = |region: &str, n: i64, id: &str| {
        let mut g = template.clone();
        g.game_creation = n * 1000;
        g.game_id = n;
        g.platform_id = region.into();
        for (i, p) in g.participants.iter_mut().enumerate() {
            p.game_id = n;
            p.platform_id = region.into();
            p.puuid = if i == 6 {
                id.into()
            } else {
                format!("peer-{i}")
            };
            p.riot_name = "旅人".into();
            p.riot_tag = format!("{i:03}");
        }
        g
    };
    let account = |id: &str| BridgeEvent::Account(id.into());
    let connected = |r: &str| BridgeEvent::Connected(r.into(), "旅人#006".into());
    let mut buf = cpui::Offscreen::new(1280., 900., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    let mut draw = |app: &mut Dashboard, label: &str, file: Option<&str>| -> Result<()> {
        for _ in 0..3 {
            ctx.frame(&mut buf, app);
        }
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()) == Some(label)),
            "{label}"
        );
        if let (Some(dir), Some(file)) = (std::env::var_os("LANDING_PREVIEW"), file) {
            let mut bytes = b"P6\n1280 900\n255\n".to_vec();
            bytes.extend(
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
            );
            std::fs::write(std::path::PathBuf::from(dir).join(file), bytes)?;
        }
        Ok(())
    };
    app.page = 4;
    for (id, region) in [
        ("demo-user", "HN1"),
        ("temp-user", "HN1"),
        ("owner", "DEMO"),
        ("owner", "TENCENT"),
    ] {
        app.apply_events([account(id), connected(region)]);
        assert_eq!(app.page, 4);
    }
    app.games = vec![
        game("HN1", 8, "other"),
        game("HN2", 7, "owner"),
        game("HN1", 6, "owner"),
        game("HN1", 5, "owner"),
    ];
    app.inspect(0, "other".into());
    app.filter = "old".into();
    app.queries[1] = "旅人#000".into();
    app.page = 4;
    app.apply_events([account("owner"), connected("UNKNOWN")]);
    assert_eq!(app.page, 4);
    app.apply_events([connected("HN1")]);
    assert_eq!((app.page, app.index), (2, 2));
    assert!(app.filter.is_empty() && app.queries[1].is_empty());
    draw(&mut app, "最近比赛", Some("self.ppm"))?;
    assert_eq!(app.profile.as_ref().unwrap().puuid, "owner");
    assert_eq!(app.team_order(&app.games[2]), [200, 100]);
    app.inspect(2, "peer-0".into());
    assert_eq!(app.team_order(&app.games[2]), [100, 200]);
    app.apply_events([
        account(""),
        connected(""),
        account("owner"),
        connected("HN1"),
        BridgeEvent::Archived(game("HN1", 9, "owner")),
    ]);
    assert_eq!(app.selected.as_deref(), Some("peer-0"));
    app.page = 4;
    app.apply_events([connected("HN1")]);
    assert_eq!(app.page, 4);
    app.apply_events([connected("HN2")]);
    assert_eq!(app.games[app.index].game_id, 7);
    app.apply_events([BridgeEvent::Mode(AppMode::Offline)]);
    assert!(!app.mine(&app.games[2], &app.games[2].participants[6]));
    app.apply_events([connected("HN1")]);
    assert_eq!(app.games[app.index].game_id, 9);
    app.apply_events([account("new"), connected("HN1")]);
    draw(&mut app, "本人暂无战绩", Some("empty.ppm"))?;
    assert!(app.profile.is_none() && app.selected.is_none());
    app.queries[1] = "旅人#000".into();
    app.edit_search(String::new());
    assert!(!app.players.waiting);
    app.apply_events([BridgeEvent::Archived(game("HN1", 10, "new"))]);
    assert_eq!(app.queries[1], "旅人#000");
    app.games.clear();
    app.apply_events([BridgeEvent::Offline, account("fresh"), connected("HN1")]);
    draw(&mut app, "本人暂无战绩", None)?;
    app.automation.history = true;
    app.automation.archive = false;
    app.players.pages.simulated = true;
    app.players.pages.scope = app.page_scope();
    let req = app.begin_older_page().unwrap();
    assert_eq!(req.player, "fresh");
    app.complete_batch(
        req.serial,
        Ok(Batch {
            details: Default::default(),
            records: vec![game("HN1", 11, "fresh")],
            next_offset: 1,
            end: false,
            archived: false,
        }),
    );
    assert_eq!(app.selected.as_deref(), Some("fresh"));
    assert_eq!(app.games[app.index].game_id, 11);
    draw(&mut app, "最近比赛", Some("first.ppm"))?;
    assert_eq!(app.profile.as_ref().unwrap().puuid, "fresh");
    let late = app.begin_older_page().unwrap();
    app.apply_events([account("another"), connected("HN1")]);
    app.complete_batch(late.serial, Err(PageError::Repeated));
    assert!(app.games.is_empty() && app.players.waiting && !app.players.pages.stopped);
    app.games.push(template.clone());
    app.apply_events([BridgeEvent::Archived(game("HN2", 13, "another"))]);
    assert!(app.players.waiting && app.selected.is_none());
    app.automation.history = true;
    app.players.pages.simulated = true;
    app.players.pages.scope = app.page_scope();
    let req = app.begin_older_page().unwrap();
    app.complete_batch(
        req.serial,
        Ok(Batch {
            details: Default::default(),
            records: vec![game("HN1", 11, "another")],
            next_offset: 1,
            end: false,
            archived: false,
        }),
    );
    assert_eq!(app.games[app.index].platform_id, "HN1");
    app.automation.history = false;
    app.poll_pages();
    assert!(app.players.waiting && app.selected.is_none());
    app.apply_events([BridgeEvent::Archived(game("HN1", 12, "another"))]);
    assert_eq!(app.selected.as_deref(), Some("another"));
    Ok(())
}

#[test]
fn close_last_history_tab() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    app.games.resize(16, app.games[0].clone());
    for (i, m) in app.games.iter_mut().enumerate() {
        m.platform_id = if i == 0 { "HN2" } else { "HN1" }.into();
        m.source = "import".into();
        m.game_id = 100 - i as i64;
        m.game_creation = 1770000000000 - i as i64 * 1800000;
        for (j, p) in m.participants.iter_mut().enumerate() {
            p.game_id = m.game_id;
            p.platform_id = m.platform_id.clone();
            p.puuid = format!("player-{j}");
            p.riot_name = format!("玩家{j}");
            p.riot_tag = "101".into();
        }
    }
    let connected = || BridgeEvent::Connected("HN1".into(), "玩家0#101".into());
    app.apply_events([BridgeEvent::Account("player-0".into()), connected()]);
    let mut ctx = cpui::Context::new(crate::palette(false));
    let mut buf = cpui::Offscreen::new(1080., 640., 1.)?;
    macro_rules! draw {
        () => {
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut app);
            }
        };
    }
    macro_rules! click {
        ($label:expr, $index:expr) => {{
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .filter(|(_, n)| n.label().or(n.value()) == Some($label))
                .filter_map(|(_, n)| n.bounds())
                .filter(|r| $label != "×" || r.x1 < 1040.)
                .nth($index)
                .expect($label);
            ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = false;
            ctx.input.released = true;
            draw!();
        }};
    }
    let shot = |buf: &cpui::Offscreen, file: &str| -> Result<()> {
        if let Some(dir) = std::env::var_os("TAB_PREVIEW") {
            let mut bytes = b"P6\n1080 640\n255\n".to_vec();
            bytes.extend(
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
            );
            std::fs::write(std::path::PathBuf::from(dir).join(file), bytes)?;
        }
        Ok(())
    };
    let home = |a: &Dashboard, id: &str| {
        assert_eq!(a.selected.as_deref(), Some(id));
        assert_eq!(a.profile.as_ref().unwrap().puuid, id);
        assert_eq!(a.games[a.index].game_id, 99);
        assert_eq!(a.players.home.matching.len(), 15);
        assert_eq!(a.players.home.data.as_ref().unwrap().scope.1, id);
        assert!(!a.players.home.detail && a.filter.is_empty() && a.queries[1].is_empty());
        assert!(a.players.parked.is_empty());
    };
    draw!();
    home(&app, "player-0");
    ctx.input.pointer = Some((620., 530.));
    ctx.input.scroll = 280.;
    draw!();
    let offset = app.players.home.offset;
    assert!(offset > 0.);
    click!("搜索玩家", 0);
    assert!(app.selected.is_none() && app.players.blank);
    app.players.lookup.name = "玩家1".into();
    click!("搜索", 0);
    assert_eq!(app.players.lookup.rows.len(), 2);
    let tags = ctx.accessibility().nodes.iter()
        .filter(|(_, n)| n.label().or(n.value()) == Some("#101"))
        .filter_map(|(_, n)| n.bounds()).collect::<Vec<_>>();
    let tags = &tags[tags.len() - 2..];
    assert_eq!(tags[0].y0, tags[1].y0);
    assert!((tags[0].x0 - tags[1].x0).abs() > 350.);
    let region = crate::region_label("HN1");
    let badges = ctx.accessibility().nodes.iter()
        .filter(|(_, n)| n.label().or(n.value()) == Some(region) && n.bounds().is_some()).count();
    click!(region, badges - 1);
    assert_eq!(app.games[app.index].platform_id, "HN1");
    assert_eq!(app.selected.as_deref(), Some("player-1"));
    click!("玩家0#101", 0);
    assert_eq!(app.selected.as_deref(), Some("player-0"));
    assert_eq!(app.players.home.offset, offset);
    click!("玩家1#101", 0);
    click!("×", 0);
    assert_eq!(app.selected.as_deref(), Some("player-1"));
    assert!(app.players.parked.is_empty());
    shot(&buf, "before.ppm")?;
    app.filter = "访客".into();
    let late = app.begin_older_page().unwrap();
    click!("×", 0);
    shot(&buf, "after.ppm")?;
    home(&app, "player-0");
    assert!(!app.finish_older_page(&late));
    assert!(app.players.lookup.rows.is_empty() && app.players.lookup.name.is_empty());
    click!("搜索玩家", 0);
    click!("×", 1);
    home(&app, "player-0");
    ctx.input.pointer = Some((620., 530.));
    ctx.input.scroll = 280.;
    draw!();
    assert_eq!(app.players.home.offset, offset);
    shot(&buf, "scrolled.ppm")?;
    click!("×", 0);
    shot(&buf, "reset.ppm")?;
    home(&app, "player-0");
    assert_eq!(app.players.home.offset, 0.);
    app.players.home.filters.hero = "无匹配英雄".into();
    app.players.home.detail = true;
    draw!();
    click!("×", 0);
    home(&app, "player-0");
    click!("搜索玩家", 0);
    assert_eq!(app.players.parked.len(), 1);
    assert!(!ctx.accessibility().nodes.iter().any(|(_, n)| n.label() == Some("搜索玩家")));
    click!("×", 0);
    assert!(app.players.parked.is_empty() && app.selected.is_none());
    click!("×", 0);
    home(&app, "player-0");
    app.apply_events([BridgeEvent::Account("player-2".into()), connected()]);
    draw!();
    click!("×", 0);
    home(&app, "player-2");
    app.apply_events([BridgeEvent::Account("new-owner".into()), connected()]);
    draw!();
    click!("×", 0);
    assert!(app.players.waiting && app.profile.is_none() && app.selected.is_none());
    let mut first = app.games[1].clone();
    first.participants[0].puuid = "new-owner".into();
    app.apply_events([BridgeEvent::Archived(first)]);
    draw!();
    assert_eq!(app.profile.as_ref().unwrap().puuid, "new-owner");
    assert_eq!(app.players.home.matching.len(), 1);

    let exp = i64::MAX - 60000;
    app.db.save_session_cache(&core_model::SessionCache {
        puuid: "player-1".into(),
        platform_id: "HN1".into(),
        expires_at: exp,
        ..Default::default()
    })?;
    app.apply_events([
        BridgeEvent::Account("player-1".into()),
        BridgeEvent::Offline,
        BridgeEvent::Cached("HN1".into(), exp),
    ]);
    app.inspect(1, "player-2".into());
    draw!();
    click!("×", 0);
    home(&app, "player-1");
    app.apply_events([BridgeEvent::Offline, BridgeEvent::Account(String::new())]);
    draw!();
    click!("×", 0);
    assert!(app.selected.is_none() && app.profile.is_none() && !app.players.waiting);
    assert!(app.search_visible());
    Ok(())
}
