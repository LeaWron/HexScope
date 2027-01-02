include!("search_history.rs");
use league_bridge::player_search as lookup;

type SavedHistories<T> = std::collections::HashMap<(String, String), T>;

#[derive(Default)]
struct SearchPreviews {
    retry: SavedHistories<std::time::Instant>,
    cards: SavedHistories<league_bridge::SearchCardPreview>,
    requested: std::collections::HashSet<(String, String)>,
    query: String,
}

impl PlayerTabs {
    pub(super) fn clear_previews(&mut self) {
        self.previews = Default::default();
    }

    pub(super) fn receive_previews(&mut self, db: &Storage, recent: &mut SearchHistory, events: impl Iterator<Item = league_bridge::SearchEvent>) {
        for league_bridge::SearchEvent::SearchPreview(mut card) in events {
            let key = (core_model::canonical_platform_key(&card.platform), card.puuid.clone());
            let cache = &mut self.previews;
            if let Some(old) = cache.cards.get(&key) {
                card.profile_icon_id = card.profile_icon_id.or(old.profile_icon_id);
                card.level = card.level.or(old.level);
                card.private = old.private.max(card.private);
                card.last_game_date = old.last_game_date.and_then(lookup::activity_millis)
                    .max(card.last_game_date.and_then(lookup::activity_millis));
                if card.top_champions.is_empty() { card.top_champions.clone_from(&old.top_champions); }
            }
            cache.retry.remove(&key);
            if card.private == Some(true) {
                card.last_game_date = None;
                card.top_champions.clear();
            } else if let Some(at) = card.retry_at.take() {
                cache.defer(key.clone(), at);
            }
            recent.update_preview(db, &card);
            cache.cards.insert(key, card);
        }
    }
}

impl SearchPreviews {
    fn begin(&mut self, query: &str) {
        if self.query != query {
            self.query = query.into();
            self.requested.clear();
        }
    }

    fn defer(&mut self, key: (String, String), at: std::time::Instant) {
        self.requested.remove(&key);
        self.retry.insert(key, at);
    }

    fn card(&mut self, h: &Hit) -> league_bridge::SearchCardPreview {
        let key = (core_model::canonical_platform_key(&h.region), h.id.clone());
        let mut card = self.cards.get(&key).cloned().unwrap_or_default();
        card.last_game_date = card.last_game_date.and_then(lookup::activity_millis);
        if let Some(p) = &h.online {
            card.profile_icon_id = card.profile_icon_id.or(p.profile_icon_id);
            card.level = card.level.or(p.level);
            card.private = if p.private == Some(true) { p.private } else { card.private.or(p.private) };
            card.last_game_date = card.last_game_date.max(p.last_game_date.and_then(lookup::activity_millis));
        }
        if card.private == Some(true) {
            card.top_champions.clear();
            card.last_game_date = None;
            self.retry.remove(&key);
            self.cards.insert(key, card.clone());
        }
        card
    }

    fn request(&mut self, h: &Hit, private: Option<bool>) -> Option<(String, String)> {
        let platform = h.region.to_ascii_uppercase();
        let puuid = h.id.clone();
        let key = (core_model::canonical_platform_key(&platform), puuid.clone());
        if self.retry.get(&key).is_some_and(|at| *at > std::time::Instant::now()) {
            return None;
        }
        self.retry.remove(&key);
        (private != Some(true) && self.requested.insert(key))
            .then_some((platform, puuid))
    }
}

fn search_columns(width: f32) -> usize {
    if width >= 720. { 2 } else { 1 }
}

fn last_active(date: i64, now: chrono::DateTime<chrono::Local>) -> Option<String> {
    use chrono::Datelike;
    let date = lookup::activity_millis(date)?;
    if date > now.timestamp_millis() { return None; }
    let at = chrono::DateTime::from_timestamp_millis(date)?.with_timezone(&chrono::Local);
    let age = now - at;
    Some(match age.num_minutes() {
        ..=0 => "刚刚".into(),
        m @ 1..60 => format!("{m}分钟前"),
        60..1440 => format!("{}小时前", age.num_hours()),
        1440..10080 => format!("{}天前", age.num_days()),
        _ if at.year() == now.year() => at.format("%m/%d").to_string(),
        _ => at.format("%Y/%m/%d").to_string(),
    })
}

#[derive(Default)]
struct Lookup {
    open: bool,
    target: &'static str,
    client_region: Option<String>,
    live_origin: Option<(String, i64)>,
    name: String,
    tag: String,
    rows: Vec<Hit>,
    search: Option<lookup::Search>,
    pending: bool,
    note: &'static str,
    chosen: Option<Hit>,
    history: Option<lookup::History>,
    retryable: bool,
    reconnect: bool,
    recovering: bool,
    retry_after: Option<std::time::Instant>,
    saved:
        SavedHistories<(lookup::History, Vec<MatchRecord>, &'static str, bool)>,
    records: Vec<MatchRecord>,
    expanded: Option<usize>,
    offset: usize,
    message: &'static str,
    detail_errors: std::collections::HashMap<i64, &'static str>,
}
#[derive(Clone)]
struct Hit {
    region: String,
    id: String,
    label: String,
    source: &'static str,
    online: Option<lookup::Player>,
}
impl Hit {
    fn cache_key(&self) -> (String, String) {
        (self.id.clone(), core_model::canonical_platform_key(&self.region))
    }
}

fn history_reachable(client: &str, region: &str) -> bool {
    core_model::same_platform(client, region) || lookup::same_cn_cluster(client, region)
}

fn search_regions() -> Vec<(&'static str, &'static str)> {
    std::iter::once(("", "全部国服"))
        .chain(lookup::CN_SEARCH_REGIONS.iter().map(|&code| (code, crate::region_label(code))))
        .collect()
}

impl Lookup {
    fn target_region(&self) -> Option<&'static str> {
        (!self.target.is_empty()).then_some(self.target)
    }
}

fn lookup_error(e: lookup::Error) -> &'static str {
    use lookup::Error::*;
    match e {
        IdentityUnavailable => "暂时无法确认当前账号，请重新搜索",
        Invalid => "请检查玩家名字和编号",
        Stale => "连接已变化，请重新搜索",
        Busy => "查询繁忙，请稍后重试",
        Unauthorized => "未授权，请重新登录客户端",
        NotFound => "未找到该玩家或战绩",
        Malformed => "客户端返回的数据格式异常",
        FriendsUnavailable => "暂无匹配，好友服务不可用",
        Hidden => "玩家已隐藏战绩",
        Forbidden => "访问受限",
        RateLimited => "上次查询频繁，可重试",
        Timeout => "查询超时，请重试",
        Unavailable => "客户端服务不可用，请稍后重试",
    }
}
fn refresh_control(ui:&mut Ui, syncing:bool, blocked:bool, ended:bool) -> bool {
    let clicked = ui.button(if syncing { "刷新中…" } else { "刷新" })
        .disabled(syncing || blocked).clicked();
    if ended { ui.text("已到末页").muted(); }
    clicked
}
impl Lookup {
    fn merge_refresh(&mut self, mut games: Vec<MatchRecord>) {
        let mut seen: std::collections::HashSet<_> = self.records.iter().map(|g| g.game_id).collect();
        games.retain(|g| seen.insert(g.game_id));
        if games.is_empty() { return; }
        let expanded = self.expanded.and_then(|i| self.records.get(i)).map(|g| g.game_id);
        self.records.extend(games);
        self.records.sort_by_key(|g| std::cmp::Reverse((g.game_creation,g.game_id)));
        self.expanded = expanded.and_then(|id| self.records.iter().position(|g| g.game_id == id));
    }
    fn append_page(&mut self, mut games: Vec<MatchRecord>) {
        let key = |m: &MatchRecord| (m.game_creation, m.game_id);
        if games.is_empty() { return; }
        if self.live_origin.is_some() {
            games.sort_by_key(|m| std::cmp::Reverse(key(m)));
        }
        let newest = key(&games[0]);
        if self.live_origin.is_some() && self.records.last().is_some_and(|m| key(m) < newest) {
            let expanded = self.expanded.and_then(|i| self.records.get(i)).map(|m| m.game_id);
            self.records.extend(games);
            self.records.sort_by_key(|m| std::cmp::Reverse(key(m)));
            self.expanded = expanded.and_then(|id| self.records.iter().position(|m| m.game_id == id));
        } else {
            self.records.extend(games);
        }
    }

    fn cancel_queue(&mut self) {
        if self.retry_after.take().is_some() {
            self.message = "";
        }
    }

    fn merge(&mut self, result: lookup::Results) {
        self.note = match result.warning {
            Some(lookup::Error::Unavailable | lookup::Error::Malformed)
                if !self.name.is_empty() && self.tag.is_empty() =>
            {
                "查名失败，请输入名字#编号"
            }
            Some(e) => lookup_error(e),
            None => "",
        };
        for p in result.players.into_iter().rev() {
            use lookup::Source::*;
            let source = match p.source {
                _ if self.client_region.as_ref().is_some_and(|r| !core_model::same_platform(r, &p.platform)) => "跨区",
                Friend => "好友",
                Current => "本人",
                Name | Alias => "当前区服",
            };
            self.rows.retain(|h| {
                h.id != p.puuid || !core_model::same_platform(&h.region, &p.platform)
            });
            self.rows.insert(
                0,
                Hit {
                    region: p.platform.clone(),
                    id: p.puuid.clone(),
                    label: p.riot_name.clone(),
                    source,
                    online: Some(p),
                },
            );
        }
    }

    fn poll(&mut self) {
        if self.chosen.is_none() && self.history.is_none()
            && self.search.as_ref().is_some_and(|s| !s.valid())
        {
            self.expire();
            return;
        }
        if self.chosen.is_none()
            && let Some(reply) = self.search.as_mut().and_then(lookup::Search::poll)
        {
            self.pending = false;
            match reply {
                Err(lookup::Error::Stale) => {
                    self.expire();
                    return;
                }
                Err(e) => self.note = lookup_error(e),
                Ok(result) => {
                    self.merge(result);
                }
            }
        }
        if let Some(reply) = self.history.as_mut().and_then(lookup::History::poll) {
            match reply {
                Err(e) => self.history_error(e),
                Ok(games) => {
                    self.recovering = false;
                    self.retryable = false;
                    let first = self.records.len();
                    self.message = if games.is_empty() && first == 0 && self.history.as_ref().is_some_and(|j| j.ended()) {
                        "暂无战绩"
                    } else {
                        ""
                    };
                    // The visible offset belongs to the filtered list, never the raw batch.
                    if self.history.as_ref().is_some_and(|h| h.last_refreshed()) {
                        self.merge_refresh(games);
                    } else { self.append_page(games); }
                }
            }
        }
        if let Some(job) = &mut self.history {
            if job.last_refreshed() && let Some(hit) = &mut self.chosen {
                let mut profile = job.profile().clone();
                profile.level = job.header_level().and_then(|v| v.try_into().ok()).or(profile.level);
                hit.online = Some(profile);
            }
            while let Some((id, reply)) = job.poll_game_detail(&mut self.records) {
                match reply {
                    Ok(()) => (),
                    Err(e @ (lookup::Error::IdentityUnavailable | lookup::Error::Stale |
                        lookup::Error::Unauthorized | lookup::Error::Forbidden)) => {
                        self.history_error(e);
                        return;
                    }
                    Err(e) => { self.detail_errors.insert(id, lookup_error(e)); }
                }
            }
            job.prune(&mut self.records);
        }
        // The worker can register a denial just before delivering the exact HTTP error.
        // A pending later page may already have visible records.
        if let Some(h) = &self.history
            && (!self.records.is_empty() || !h.pending())
        {
            match h.access() {
                Err(lookup::Error::RateLimited) => (),
                Err(e) => self.history_error(e),
                Ok(()) if h.ended() => self.retryable = false,
                _ => (),
            }
        }
    }
    fn expire(&mut self) {
        self.cancel_queue();
        self.retryable = false;
        self.message = "";
        self.expanded = None;
        self.offset = 0;
        self.detail_errors.clear();
        self.saved.clear();
        self.search = None;
        self.history = None;
        self.pending = false;
        self.rows.clear();
        self.records.clear();
        if self.chosen.is_some() {
            self.retryable = true;
            self.message = "连接已变化";
        } else {
            self.note = lookup_error(lookup::Error::Stale);
        }
    }
    fn history_error(&mut self, e: lookup::Error) {
        if e == lookup::Error::Stale {
            self.reconnect = !self.recovering
                && self.history.as_ref().is_some_and(lookup::History::binding_changed);
            self.expire();
            return;
        }

        self.retryable = e != lookup::Error::Invalid;
        self.retry_after = (e == lookup::Error::Busy && !self.recovering).then(queue_retry);
        if self.retry_after.is_some() {
            self.message = "排队中…";
            return;
        }
        if matches!(
            e,
            lookup::Error::IdentityUnavailable
                | lookup::Error::Forbidden
                | lookup::Error::Unauthorized
        ) {
            self.records.clear();
            self.detail_errors.clear();
            self.expanded = None;
            self.offset = 0;
            if let Some(h) = &self.chosen {
                self.saved.remove(&h.cache_key());
            }
            self.history = None;
            self.reconnect = false;
        }
        self.message = if e == lookup::Error::IdentityUnavailable {
            "暂时无法确认当前账号"
        } else {
            lookup_error(e)
        };
    }
}
fn participant_hit(game: &MatchRecord, p: &P) -> Option<Hit> {
    let region = concrete_platform(&game.platform_id)?;
    if !visible_identity(game, p)
        || !p.platform_id.is_empty() && concrete_platform(&p.platform_id)? != region
        || p.game_id != 0 && p.game_id != game.game_id
    {
        return None;
    }
    Some(Hit {
        region: game.platform_id.clone(),
        id: p.puuid.clone(),
        label: name(p),
        source: "对局",
        online: None,
    })
}

impl Dashboard {
    fn lookup_bar(&mut self, ui: &mut Ui) {
        let l = &mut self.players.lookup;
        if l.chosen.is_some() {
            return;
        }
        let mut submit = false;
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            if self.connected.as_ref().is_some_and(|c| core_model::cn_region(&c.region).is_some()) {
                let old = l.target;
                ui.select(&mut l.target, &search_regions()).w(114);
                if old != l.target {
                    l.search = None;
                    l.pending = false;
                    l.rows.clear();
                    l.saved.clear();
                    l.note = "";
                    self.queries[1].clear();
                    submit = true;
                }
            }
            let previous = l.name.chars().count();
            let a = ui
                .text_input(&mut l.name)
                .placeholder("玩家名字")
                .clearable()
                .w_fill()
                .response();
            if a.changed()
                && l.name.chars().count() > previous + 1
                && let Some((n, t)) = l.name.split_once(['#', '＃'])
                && !t.trim().is_empty()
            {
                l.tag = t.trim().into();
                l.name = n.trim().into();
            }
            ui.text("#").muted();
            let b = ui
                .text_input(&mut l.tag)
                .placeholder("编号")
                .clearable()
                .w(110)
                .response();
            if (a.changed() || b.changed()) && l.name.is_empty() && l.tag.is_empty() {
                self.queries[1].clear();
                *l = Lookup { open: true, target: l.target, ..Default::default() };
            }
            submit |= ui.button("搜索").clicked() || a.submitted() || b.submitted();
        });
        if submit {
            let (n, t) = (l.name.clone(), l.tag.clone());
            self.submit_lookup(n, t);
        }
    }
    fn submit_lookup(&mut self, name_input: String, tag_input: String) {
        let (n, t) = name_input.split_once(['#', '＃']).unwrap_or((
            &name_input,
            tag_input
                .trim()
                .strip_prefix(['#', '＃'])
                .unwrap_or(tag_input.trim()),
        ));
        let (n, t) = (n.trim(), t.trim());
        if n.is_empty() && t.is_empty() {
            return;
        }
        let query: String = if t.is_empty() {
            n.into()
        } else {
            format!("{n}#{t}")
        };
        let current = &self.players.lookup;
        if !n.is_empty() && !t.is_empty()
            && let Some(hit) = &current.chosen
            && let Some(player) = &hit.online
            && player.puuid == hit.id && core_model::same_platform(&player.platform, &hit.region)
            && player.riot_name.eq_ignore_ascii_case(&query)
            && let Some(history) = &current.history
            && (history.pending() || history.ended() || !current.records.is_empty())
            && self.sidebar_verified
            && self.connected.as_ref().is_some_and(|c| history_reachable(&c.region, &player.platform))
            && self.worker.as_ref().is_some_and(|w| history.matches_selection(w, &self.account, player))
        {
            return;
        }
        if self.players.lookup.pending
            && self.players.lookup.chosen.is_none()
            && self.queries[1] == query
        {
            return;
        }
        let target = if self.connected.as_ref().is_some_and(|c| core_model::cn_region(&c.region).is_some()) {
            current.target
        } else {
            ""
        };
        if self.selected.is_some()
            || self.players.waiting
            || self.players.dirty
            || self.players.lookup.chosen.is_some()
        {
            self.park();
        }
        self.edit_search(String::new());
        self.queries[1] = query;
        let l = &mut self.players.lookup;
        *l = Lookup {
            open: true,
            target,
            client_region: self.connected.as_ref().map(|c| c.region.clone()),
            name: n.into(),
            tag: t.into(),
            ..Default::default()
        };
        if !t.bytes().all(|b| b.is_ascii_alphanumeric()) || t.len() > 16 || n.len() > 128 {
            l.note = "请检查名字或字母数字编号";
            return;
        }
        self.search_history.record_query(&self.db, RecentQuery {
            name: n.into(), tag: t.into(), target: target.into(),
        });
        let region = self.connected.as_ref().map(|c| c.region.as_str());
        if let (Some(w), Some(r), true) = (&self.worker, region, self.sidebar_verified) {
            match w.search_players_in_region(&self.account, r, l.target_region(), n, t) {
                Ok(s) => {
                    l.pending = true;
                    l.search = Some(s);
                }
                Err(e) => l.note = lookup_error(e),
            }
        } else {
            l.note = "客户端未连接 · 搜索本地玩家"
        }
        let folded = n.to_lowercase();
        let mut seen = std::collections::HashSet::new();
        for (m, source) in self
            .live
            .iter()
            .filter(|_| self.sidebar_verified)
            .map(|m| (m, "当前阵容"))
            .chain(self.games.iter().map(|m| (m, "本地")))
        {
            let r = platform_code(&m.platform_id);
            if l.target_region().map_or_else(
                || region.is_some_and(|x| !history_reachable(x, &m.platform_id)),
                |target| !core_model::same_platform(target, &m.platform_id),
            ) {
                continue;
            }
            for p in &m.participants {
                if !visible_identity(m, p)
                    || (!p.platform_id.is_empty() && platform_code(&p.platform_id) != r)
                {
                    continue;
                }
                let (base, tag) = core_model::riot_id_parts(&p.riot_name, &p.riot_tag);
                let matches = if !n.is_empty() && !t.is_empty() {
                    base.to_lowercase() == folded && tag.eq_ignore_ascii_case(t)
                } else {
                    base.to_lowercase().contains(&folded)
                        && tag.to_ascii_lowercase().contains(&t.to_ascii_lowercase())
                };
                if matches && seen.insert((r.clone(), &p.puuid)) {
                    l.rows.push(Hit {
                        region: m.platform_id.clone(),
                        id: p.puuid.clone(),
                        label: name(p),
                        source,
                        online: None,
                    });
                }
            }
        }
    }
    fn open_live_history(&mut self, game: &MatchRecord, p: &P) {
        let Some(w) = self.worker.as_ref() else {
            return;
        };
        if self.from_live && self.players.lookup.live_origin.is_some()
            && let Some(h) = &self.players.lookup.chosen
        {
            self.players.live_lookups.insert(h.id.clone(), std::mem::take(&mut self.players.lookup));
        }
        self.players.live_lookups.retain(|id, l| l.history.as_ref()
            .is_some_and(|job| job.matches_live(w, &self.account, game, id)));
        let label = name(p);
        let mut lookup = self.players.live_lookups.remove(&p.puuid).unwrap_or_else(|| Lookup {
            live_origin: Some((self.account.clone(), game.game_id)),
            chosen: Some(Hit {
                label: label.clone(),
                region: game.platform_id.clone(),
                id: p.puuid.clone(),
                source: "当前阵容",
                online: None,
            }),
            name: p.riot_name.clone(),
            tag: p.riot_tag.clone(),
            ..Default::default()
        });
        if let Some(job) = &mut lookup.history {
            job.refresh_live();
        } else {
            let archive = if self.automation.history && self.automation.archive && self.mine(game, p) {
                self.games.as_slice()
            } else {
                &[]
            };
            match w.live_history_with_archive(&self.account, game, &p.puuid, archive) {
                Ok(job) => {
                    lookup.history = Some(job);
                    lookup.message = "正在加载战绩…";
                }
                Err(e) => {
                    lookup.history_error(e);
                    lookup.reconnect = e == lookup::Error::Stale;
                }
            }
        }
        lookup.poll();
        self.clear_view();
        self.page = 2;
        self.from_live = true;
        self.queries[1] = label;
        self.players.lookup = lookup;
    }
    fn open_player(&mut self, game: &MatchRecord, p: &P) {
        if let Some(hit) = participant_hit(game, p) {
            self.open_hit(hit);
        }
    }

    fn open_hit(&mut self, h: Hit) {
        let Some(region) = concrete_platform(&h.region) else { return };
        if self.connected.as_ref().is_some_and(|c| !history_reachable(&c.region, &h.region))
        {
            return;
        }
        let card = self.players.previews.card(&h);
        self.search_history.record_player(&self.db, &h, &card);
        let recent = h.source == RECENT_PLAYER;
        let standalone = recent || h.online.is_none();
        if recent {
            self.remember_player();
            self.park();
        }
        if !self.begin_player(&h.region, &h.id) {
            return;
        }
        let local = self.games.iter().position(|m| {
            concrete_platform(&m.platform_id).as_ref() == Some(&region)
                && m.participants.iter().any(|p| p.puuid == h.id && participant_hit(m, p).is_some())
        });
        let direct = self.sidebar_verified && self.connected.is_some() && self.worker.is_some()
            && region != "DEMO";
        if let Some(i) = local
            && (h.id == self.account && self.connected.as_ref().is_none_or(|c| core_model::same_platform(&c.region, &h.region)) || !direct && standalone)
        {
            self.inspect(i, h.id.clone());
            if self.players.lookup.rows.iter().any(|row| row.id == h.id && core_model::same_platform(&row.region, &h.region)) {
                self.queries[1] = h.label.clone();
                self.players.lookup.chosen = Some(h);
            } else {
                self.players.lookup = Lookup::default();
            }
            self.players.home = HistoryHome::default();
            return;
        }
        if standalone && direct {
            if h.online.is_none() && let Some(game) = self.live.clone()
                && concrete_platform(&game.platform_id).as_ref() == Some(&region)
                && let Some(p) = game.participants.iter().find(|p| p.puuid == h.id && visible_identity(&game, p))
            {
                self.open_live_history(&game, p);
                return;
            }
            let mut lookup = Lookup {
                chosen: Some(h.clone()),
                message: "正在加载战绩…",
                ..Default::default()
            };
            match self.worker.as_ref().unwrap().participant_history(&self.account, &h.region, &h.id, &h.label) {
                Ok(job) => lookup.history = Some(job),
                Err(e) => {
                    lookup.history_error(e);
                    lookup.reconnect = e == lookup::Error::Stale;
                }
            }
            self.queries[1] = h.label;
            self.players.lookup = lookup;
            return;
        }
        let l = &mut self.players.lookup;
        l.cancel_queue();
        l.records.clear();
        l.detail_errors.clear();
        l.expanded = None;
        l.offset = 0;
        l.history = None;
        l.retryable = false;
        l.recovering = false;
        l.reconnect = false;
        l.message = if standalone && local.is_none() {
            "暂无本地战绩"
        } else {
            ""
        };
        l.chosen = Some(h.clone());
        self.queries[1] = h.label.clone();
        if h.online.is_some()
            && let Some((job, records, message, retryable)) = l.saved.remove(&h.cache_key())
        {
            let access = job.access();
            l.history = Some(job);
            l.records = records;
            l.retryable = retryable;
            if let Err(e) = access {
                l.history_error(e);
                if e == lookup::Error::Stale {
                    return;
                }
            } else {
                l.message = message;
            }
        } else if let (Some(s), Some(p)) = (&mut l.search, &h.online) {
            match s.history(p) {
                Ok(job) => {
                    l.history = Some(job);
                    l.message = "正在加载战绩…"
                }
                Err(e) => l.history_error(e),
            }
        }
    }
    fn lookup_controls(&mut self, ui: &mut Ui) {
        if self.queries[1].is_empty() {
            return;
        }
        let l = &mut self.players.lookup;
        if let Some(worker) = &self.worker {
            let wake = ui.waker();
            worker.on_history_ready(move || wake.wake());
        }
        if let Some((account, game)) = &l.live_origin
            && (account != &self.account || !self.live.as_ref().is_some_and(|m| {
                m.game_id == *game && l.chosen.as_ref().is_some_and(|h| {
                    core_model::same_platform(&m.platform_id, &h.region) && m.participants.iter().any(|p|
                        p.puuid == h.id && p.riot_name == l.name && p.riot_tag == l.tag)
                })
            }))
        {
            l.expire();
            l.message = "当前阵容已变化";
            l.retryable = false;
            l.reconnect = false;
        }
        l.poll();
        if l.live_origin.is_some() && let (Some(job), Some(hit)) = (&l.history, &l.chosen)
            && !self.worker.as_ref().zip(self.live.as_ref()).is_some_and(|(w, m)|
                job.matches_live(w, &self.account, m, &hit.id))
        {
            l.history_error(lookup::Error::Stale);
        }
        let secs = self.worker.as_ref().map_or(0, |w| w.search_cooldown_secs());
        if let Some(h) = l.chosen.clone() {
            let mut back = false;
            ui.row().gap(6).items_center().children(|ui| {
                if self.from_live && self.selected.is_none() && self.players.nav.trail.is_empty() {
                    if ui.button("返回对局").clicked() {
                        self.page = 1;
                        self.from_live = false;
                        if l.live_origin.is_some() && l.history.is_some() {
                            self.players.live_lookups.insert(h.id.clone(), std::mem::take(l));
                        } else {
                            *l = Lookup::default();
                        }
                        self.queries[1].clear();
                        return;
                    }
                } else if !self.players.dirty && !l.rows.is_empty() {
                    back = ui.button("重选玩家").clicked();
                }

                ui.text(crate::region_label(&h.region)).muted();
                if secs > 0 && l.retry_after.is_some() {
                    l.history_error(lookup::Error::RateLimited);
                }
                let queued = l.retry_after.is_some();
                let pending = l.history.as_ref().is_some_and(|job| job.pending());
                if queued {
                    ui.request_repaint_after(std::time::Duration::from_millis(100));
                }
                let refreshing = l.history.as_ref().is_some_and(|j| j.refreshing());
                let ended = l.history.as_ref().is_some_and(|job| job.ended());
                let refresh = refresh_control(ui, refreshing,
                    pending || queued || secs > 0 || back || (l.history.is_none() && !l.retryable), ended);
                if refresh && let Some(job) = &mut l.history {
                    if let Err(e) = job.refresh() { l.history_error(e); }
                    ui.request_repaint();
                } else if !ended && !pending && !back && (l.history.is_some() || l.retryable) {
                    let clicked = ui
                        .button(if l.message.is_empty() {
                            "加载更早"
                        } else {
                            "重试"
                        })
                        .disabled(queued || secs > 0)
                        .clicked();
                    if secs == 0
                        && (l.records.is_empty() && l.message.is_empty() && !queued && l.history.is_some()
                            || (clicked || refresh) && !queued
                            || l.reconnect && self.sidebar_verified && self.worker.as_ref()
                                .is_some_and(|w| w.player_connection_ready(&self.account, &h.region))
                            || l.retry_after
                                .is_some_and(|t| t <= std::time::Instant::now()))
                    {
                        l.cancel_queue();
                        let result = if let Some(job) = &mut l.history {
                            job.more()
                        } else {
                            l.recovering = std::mem::take(&mut l.reconnect) && !clicked;
                            let start = if let Some(w) = &self.worker
                                && self.sidebar_verified
                                && self.connected.as_ref().is_some_and(|c| history_reachable(&c.region, &h.region))
                            {
                                if let Some((owner, game_id)) = &l.live_origin {
                                    if let Some(game) = &self.live
                                        && owner == &self.account && game.game_id == *game_id
                                        && core_model::same_platform(&game.platform_id, &h.region)
                                        && game.participants.iter().any(|p| p.puuid == h.id && name(p) == h.label)
                                    {
                                        w.live_history(owner, game, &h.id)
                                    } else {
                                        Err(lookup::Error::Stale)
                                    }
                                } else {
                                    w.participant_history(&self.account, &h.region, &h.id, &h.label)
                                }
                            } else {
                                Err(lookup::Error::Stale)
                            };
                            start.map(|job| l.history = Some(job))
                        };
                        match result {
                            Ok(()) => {
                                l.retryable = false;
                                l.message = "正在加载战绩…";
                                l.poll();
                            }
                            Err(e) => l.history_error(e),
                        }
                    }
                }
                if secs > 0
                    && !pending
                    && (l.retryable || l.history.as_ref().is_some_and(|j| !j.ended()))
                {
                    let wait = countdown(ui, secs);
                    ui.text(wait).muted();
                } else if !l.message.is_empty() {
                    ui.text(l.message).w(180).truncate().tooltip(l.message).muted();
                } else if let Some(&error) = l.expanded.and_then(|i| l.records.get(i))
                    .and_then(|m| l.detail_errors.get(&m.game_id)) {
                    ui.text(error).muted();
                }
            });
            if self.page != 2 {
                return;
            }
            if back {
                l.cancel_queue();
                if let Some(job) = l.history.take() {
                    l.saved.insert(
                        h.cache_key(),
                        (job, std::mem::take(&mut l.records), l.message, l.retryable),
                    );
                }
                self.queries[1] = if l.tag.is_empty() {
                    l.name.clone()
                } else {
                    format!("{}#{}", l.name, l.tag)
                };
                l.chosen = None;
                self.selected = None;
                self.profile = None;
                self.detach();
                self.players.pages = Paging::default();
                return;
            }
        }
    }

    fn lookup_body(&mut self, ui: &mut Ui) -> bool {
        if self.queries[1].is_empty() {
            let l = &self.players.lookup;
            if !l.open || l.chosen.is_some() { return false; }
            if l.name.is_empty() && l.tag.is_empty() { self.recent_searches(ui); }
            return true;
        }
        let secs = self.worker.as_ref().map_or(0, |w| w.search_cooldown_secs());
        let l = &mut self.players.lookup;
        if let Some(h) = l.chosen.clone() {
            if !l.records.is_empty() {
                let header = l.history.as_mut().and_then(lookup::History::header).cloned();
                self.remote_history_panel(ui, &h, header);
            }
            return self.selected.is_none();
        }
        if self.selected.is_some() {
            return false;
        }
        if l.pending {
            ui.text("正在查询…");
            return true;
        }
        if secs > 0 && l.note == lookup_error(lookup::Error::RateLimited) {
            let wait = countdown(ui, secs);
            ui.text(wait).muted();
        } else if !l.note.is_empty() {
            ui.text(l.note).muted();
        }
        if l.rows.is_empty() && !l.pending && l.note.is_empty() {
            ui.heading("未找到匹配玩家");
            if ui.button("清空搜索").clicked() { l.name.clear(); l.tag.clear(); self.queries[1].clear(); }
        }
        if l.rows.is_empty() { return true; }
        ui.text(format!("搜索结果共 {} 个", l.rows.len())).muted().text_size(13);
        ui.scroll().fill().gap(8).children(|ui| self.search_cards(ui, None));
        true
    }

    fn search_cards(&mut self, ui: &mut Ui, recent_rows: Option<&[Hit]>) {
        let recent = recent_rows.is_some();
        let rows = recent_rows.unwrap_or(&self.players.lookup.rows);
        let previews = &mut self.players.previews;
        previews.begin(&self.queries[1]);
        let cards: Vec<_> = rows.iter().map(|h| {
            let mut card = previews.card(h);
            if let Some(p) = self.search_history.players.iter().find(|p| p.matches(&h.region, &h.id)) {
                card.profile_icon_id = card.profile_icon_id.or(p.profile_icon_id);
                card.level = card.level.or(p.level);
                if p.private == Some(true) {
                    card.private = Some(true);
                    card.last_game_date = None;
                    card.top_champions.clear();
                }
            }
            card
        }).collect();
        if let Some(w) = &self.worker {
            for (h, card) in rows.iter().zip(&cards) {
                let key = (core_model::canonical_platform_key(&h.region), h.id.clone());
                let private = card.private;
                if let Some((platform, puuid)) = previews.request(h, private)
                    && let Err(error) = w.commands.send_preview(&platform, &puuid)
                {
                    if error == lookup::Error::Busy {
                        previews.defer(key.clone(), queue_retry());
                    } else {
                        previews.requested.remove(&key);
                    }
                }
                if let Some(at) = previews.retry.get(&key) {
                    ui.request_repaint_after(at.saturating_duration_since(std::time::Instant::now()));
                }
            }
        }
        let client = self.connected.as_ref().map(|c| &c.region);
        let mut remove = None;
        let mut pick = None;
        let width = ui.available_width();
        let columns = search_columns(width);
        let size = ((width - 10. * (columns - 1) as f32) / columns as f32) as i32;
        let now = chrono::Local::now();
        for (row, cards) in rows.chunks(columns).zip(cards.chunks(columns)) {
            ui.row().gap(10).children(|ui| {
                for (h, card) in row.iter().zip(cards) {
                    let current = client.map_or(h.source == "当前区服", |c| {
                        core_model::same_platform(c, &h.region)
                    });
                    let t = ui.theme();
                    let (_, response) = ui.row().w(size).h(58).p(8).gap(7).items_center()
                        .rounded(8).border(1, t.border).bg(t.surface)
                        .hover(|s| s.bg(t.muted).border(1, t.accent))
                        .children_with_response(|ui| {
                            if let Some(id) = card.profile_icon_id.filter(|&id| id > 0) {
                                self.icons.profile_icon(ui, id, 40);
                            } else {
                                ui.row().w(40).h(40).rounded(8).bg(t.muted).children(|_| {});
                            }
                            ui.column().w_fill().gap(3).children(|ui| {
                                ui.row().w_fill().gap(4).items_center().children(|ui| {
                                    let (name, tag) = h.label.split_at(h.label.find(['#','＃']).unwrap_or(h.label.len()));
                                    ui.text(name).font_bold().text_size(14).w_fill().truncate();
                                    if !tag.is_empty() { ui.text(tag).muted().text_size(12); }
                                    ui.row().rounded(4).p(2).bg(if current { t.accent.alpha(0.16) } else { t.muted })
                                        .children(|ui| { ui.text(crate::region_label(&h.region)).text_size(11); });
                                });
                                ui.row().gap(5).items_center().children(|ui| {
                                    if card.private == Some(true) {
                                        ui.row().rounded(4).p(2).bg(t.danger.alpha(0.12)).children(|ui| {
                                            ui.text("生涯隐藏").text_color(t.danger).text_size(11);
                                        });
                                    }
                                    if let Some(level) = card.level.filter(|&v| v > 0) {
                                        ui.text(format!("Lv. {level}")).muted().text_size(12);
                                    }
                                    if let Some(time) = card.last_game_date.and_then(|v| last_active(v, now)) {
                                        ui.text(time).muted().text_size(12);
                                    }
                                });
                            });
                            for &id in card.top_champions.iter().filter(|&&id| id > 0).take(3) {
                                self.icon(ui, "champion", id, 26);
                            }
                            if recent && ui.button("×").small().ghost().w(24).clicked() {
                                remove = Some(h);
                            }
                        });
                    if response.clicked() { pick = Some(h.clone()); }
                }
            });
        }
        if let Some(h) = remove {
            self.search_history.remove_player(&self.db, &h.region, &h.id);
        } else if let Some(h) = pick {
            self.open_hit(h)
        }
    }
}

#[test]
fn player_lookup_remote_view() -> Result<()> {
    struct View(Dashboard, Option<lookup::Header>);
    impl App for View {
        fn ui(&mut self, ui: &mut Ui) {
            if let Some(header) = &self.1 {
                let hit = self.0.players.lookup.chosen.clone().unwrap();
                self.0.remote_history_panel(ui, &hit, Some(header.clone()));
            } else {
                self.0.review(ui)
            }
        }
    }
    let mut v = View(Dashboard::load(Storage::open(":memory:")?, String::new())?, None);
    v.0.games.clear();
    v.0.apply_events([
        BridgeEvent::Account("owner".into()),
        BridgeEvent::Connected("HN1".into(), "本人".into()),
    ]);
    v.0.games.push(MatchRecord {
        platform_id: "KR".into(),
        participants: vec![P {
            puuid: "wrong-region".into(),
            riot_name: "远方".into(),
            riot_tag: "00A".into(),
            ..Default::default()
        }],
        ..Default::default()
    });
    v.0.players.lookup.tag = "00a".into();
    let mut buf = cpui::Offscreen::new(460., 520., 2.)?;
    let mut ctx = cpui::Context::new(Theme::dark());
    macro_rules! draw {
        () => {
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut v);
            }
        };
    }
    macro_rules! click {
        ($label:expr) => {{
            draw!();
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, n)| {
                    n.label()
                        .or(n.value())
                        .filter(|x| if $label == "搜索" { *x == $label } else { x.contains($label) })
                        .and_then(|_| n.bounds())
                })
                .expect($label);
            ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
            ctx.frame(&mut buf, &mut v);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut v);
            ctx.input.down = false;
            ctx.input.released = true;
            draw!();
        }};
    }
    click!("全部国服");
    click!("联盟二区");
    assert_eq!(v.0.players.lookup.target_region(), Some("GZ100"));
    click!("联盟二区");
    click!("全部国服");
    assert_eq!(v.0.players.lookup.target_region(), None);
    click!("搜索");
    assert_eq!(v.0.queries[1], "#00a");
    assert!(v.0.players.lookup.rows.is_empty());
    v.0.games.clear();
    v.0.players.lookup.name = "测试！＃00A".into();
    click!("搜索");
    assert_eq!(v.0.queries[1], "测试！#00A");
    let p = lookup::Player {
        puuid: "never-met".into(),
        profile_icon_id: None, level: Some(32), private: None, last_game_date: None,
        platform: "HN1".into(),
        riot_name: "远方#00A".into(),
        source: lookup::Source::Friend,
    };
    let mut previous = std::mem::take(&mut v.0.players.lookup);
    v.0.submit_lookup("远方".into(), String::new());
    previous.merge(lookup::Results {
        players: vec![p.clone()],
        warning: None,
    });
    assert!(v.0.players.lookup.rows.is_empty());
    let l = &mut v.0.players.lookup;
    l.note = "";
    l.merge(lookup::Results {
        players: vec![p.clone(), p],
        warning: None,
    });
    assert_eq!(l.rows.len(), 1);
    click!("#00A");
    assert_eq!(v.0.players.lookup.chosen.as_ref().unwrap().id, "never-met");
    assert!(v.0.games.is_empty() && v.0.profile.is_none());
    for (error, label) in [
        (lookup::Error::IdentityUnavailable, "无法确认当前账号"),
        (lookup::Error::Hidden, "已隐藏"),
        (lookup::Error::RateLimited, "查询频繁"),
        (lookup::Error::Timeout, "查询超时"),
        (lookup::Error::Unauthorized, "未授权"),
        (lookup::Error::Forbidden, "访问受限"),
        (lookup::Error::NotFound, "未找到该玩家或战绩"),
    ] {
        v.0.players.lookup.history_error(error);
        draw!();
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()).is_some_and(|v| v.contains(label)))
        );
    }
    v.0.players.lookup.records = vec![
        MatchRecord {
            platform_id: "HN1".into(),
            game_creation: 1700000000000,
            game_duration: 1450,
            participants: vec![P {
                puuid: "never-met".into(),
                champion_id: 1,
                kills: 6,
                champion_level: 13,
                gold_earned: 10200,
                double_kills: 1,
                items: vec![1001, 1004, 1006, 1011, 1018, 1026, 3340],
                total_damage_dealt_to_champions: 16580,
                deaths: 2,
                assists: 9,
                win: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        20
    ];
    v.0.players.lookup.history_error(lookup::Error::Hidden);
    assert_eq!(v.0.players.lookup.records.len(), 20);
    v.0.players.lookup.history_error(lookup::Error::Busy);
    assert!(v.0.players.lookup.retry_after.is_some());
    v.0.players.lookup.history_error(lookup::Error::RateLimited);
    assert!(v.0.players.lookup.retry_after.is_none());
    draw!();
    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| {
        n.label()
            .or(n.value())
            .is_some_and(|v| v.contains("下一组"))
    }));
    assert_eq!(v.0.players.lookup.records.len(), 20);
    v.0.players.lookup.retryable = false;
    v.0.players.lookup.message = "";
    click!("下一组");
    assert_eq!(v.0.players.lookup.offset, 5);
    click!("上一组");
    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| n.label().or(n.value()) == Some("双杀")));
    assert!(!ctx.accessibility().nodes.iter().any(|(_, n)| n.label().or(n.value()) == Some("★ 金币")));
    macro_rules! capture {
        ($name:literal) => {
            if let Some(dir) = std::env::var_os("MATCH_STATS_QA") {
                let shot = buf.snapshot();
                let mut bytes = format!("P6\n{} {}\n255\n", shot.width, shot.height).into_bytes();
                bytes.extend(
                    shot.pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                );
                std::fs::write(std::path::Path::new(&dir).join($name), bytes)?;
            }
        };
    }
    draw!();
    capture!("remote-summary.ppm");
    click!("6/2/9");
    assert_eq!(v.0.players.lookup.expanded, Some(0));
    draw!();
    let labels: Vec<_> = ctx.accessibility().nodes.iter()
        .filter_map(|(_, n)| n.label().or(n.value())).map(str::to_owned).collect();
    assert!(labels.iter().any(|s| s.contains("16580")));
    assert!(!labels.iter().any(|s| s.contains("队均对比") || s.starts_with("参团 ")));
    capture!("dark.ppm");
    buf = cpui::Offscreen::new(1500., 920., 1.)?;
    ctx = cpui::Context::new(Theme::light());
    let m = &mut v.0.players.lookup.records[0];
    m.game_id = 101;
    m.winning_team_id = 100;
    let focus = &mut m.participants[0];
    focus.game_id = 101;
    focus.team_id = 100;
    focus.riot_name = "远方".into();
    for i in 1..10 {
        m.participants.push(P {
            game_id: 101, team_id: if i < 5 { 100 } else { 200 },
            puuid: format!("peer-{i}"), riot_name: format!("同局{i}"),
            champion_id: i + 1, kills: i, deaths: 2, assists: 5,
            total_damage_dealt_to_champions: 9000 + 1200 * i,
            total_damage_taken: 11000 + 1000 * i, gold_earned: 8000 + 900 * i,
            ..Default::default()
        });
    }
    draw!();
    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| n.label().or(n.value()) == Some("队均对比")));
    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| n.label().or(n.value()) == Some("伤害")));
    click!("1/2/5");
    assert_eq!(v.0.players.home.remote.compare, Some(1));
    if let Some(path) = std::env::var_os("HISTORY_ICON_QA") {
        v.0.icons.seed_profile_icon(29, &std::fs::read(path)?);
    }
    let rank = |tier: &str, division: &str, lp| league_bridge::SoloRank::Ranked {
        tier: tier.into(), division: Some(division.into()), lp,
    };
    v.1 = Some(lookup::Header {
        icon: Some(29), solo: rank("GOLD", "II", 15), flex: rank("DIAMOND", "III", 39),
    });
    draw!();
    for text in ["荣耀黄金 II · 15 胜点", "璀璨钻石 III · 39 胜点"] {
        assert!(ctx.accessibility().nodes.iter().any(|(_, n)|
            n.label().or(n.value()).is_some_and(|x| x.contains(text))));
    }
    capture!("remote-roster.ppm");
    v.1 = None;
    click!("6/2/9");
    assert_eq!(v.0.players.lookup.expanded, None);
    assert_eq!(v.0.players.home.remote.compare, None);
    draw!();
    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| n.label().or(n.value()) == Some("★ 伤转率")));
    capture!("remote-collapsed.ppm");
    let game = &mut v.0.players.lookup.records[0];
    game.winning_team_id = 200;
    game.game_duration = 835;
    for (i, q) in game.participants.iter_mut().enumerate() {
        q.kills = [6, 15, 8, 5, 5, 15, 8, 7, 6, 5][i];
        q.assists = [22, 20, 5, 5, 5, 20, 5, 5, 5, 5][i];
        q.total_damage_dealt_to_champions = [18687, 40000, 12000][i.min(2)];
        q.gold_earned = if i == 0 { 13960 } else if i == 5 { 16000 } else { 13000 };
        q.time_ccing_others = if i == 0 { 20 } else if i == 5 { 30 } else { 12 };
    }
    game.participants[0].items = vec![3006, 3031, 3032, 3033, 3036, 3020, 2051];
    game.participants[0].deaths = 15;
    game.participants[0].win = false;
    draw!();
    let tree = ctx.accessibility();
    let pills: Vec<_> = tree.nodes.iter()
        .filter_map(|(_, n)| n.label().or(n.value()))
        .filter(|s| matches!(*s, "控制" | "金币" | "双杀")).take(3).collect();
    assert_eq!(pills, ["控制", "金币", "双杀"]);
    capture!("performance.ppm");
    // The summary may arrive before the full roster and the final result.
    let previous = std::mem::take(&mut v.0.players.lookup.records);
    v.0.players.lookup.records = (0..215).map(|i| {
        let mut m = previous[0].clone();
        m.game_id = 500 - i;
        m.game_creation -= i * 1800000;
        m.participants.truncate(1);
        m.participants[0].game_id = m.game_id;
        m.participants[0].team_id = 100;
        m.archived_at = 0;
        m.winning_team_id = if i % 5 == 0 { 100 } else { 200 };
        m
    }).collect();
    v.0.players.home.remote.size = 20;
    v.0.players.home.remote.filters.result = 1;
    click!("筛选");
    assert!(v.0.players.home.remote.filters_open);
    capture!("remote-open.ppm");
    click!("收起筛选");
    assert!(!v.0.players.home.remote.filters_open);
    assert_eq!(v.0.players.home.remote.filters.result, 1);
    for page in 1..=3 {
        if page > 1 { click!("下一组"); }
        assert_eq!(v.0.players.lookup.offset, (page - 1) * 20);
        let text = format!("第 {page} / 3 页 · 43 场");
        assert!(ctx.accessibility().nodes.iter().any(|(_, n)| n.label().or(n.value()) == Some(text.as_str())));
    }
    capture!("remote-end.ppm");
    for m in v.0.players.lookup.records.iter_mut().skip(200) {
        m.winning_team_id = 200;
    }
    draw!();
    assert_eq!(v.0.players.lookup.offset, 20);
    click!("清除筛选");
    assert_eq!(v.0.players.lookup.offset, 0);
    assert_eq!(v.0.players.home.remote.filters.result, 0);
    v.0.players.lookup.records = previous;
    v.0.leave_players();
    v.0.resume_players();
    assert_eq!(v.0.players.lookup.records.len(), 20);
    v.0.players.lookup.history_error(lookup::Error::Timeout);
    assert_eq!(v.0.players.lookup.records.len(), 20);
    v.0.players
        .lookup
        .history_error(lookup::Error::IdentityUnavailable);
    draw!();
    assert!(v.0.players.lookup.records.is_empty() && v.0.players.lookup.expanded.is_none());
    v.0.players.lookup.history_error(lookup::Error::Forbidden);
    assert!(v.0.players.lookup.records.is_empty() && v.0.players.lookup.expanded.is_none());
    v.0.players.lookup.history_error(lookup::Error::Stale);
    draw!();
    assert_eq!(v.0.players.lookup.chosen.as_ref().unwrap().id, "never-met");
    assert!(v.0.players.lookup.records.is_empty());
    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| n.label() == Some("重试")));
    assert!(!ctx.accessibility().nodes.iter().any(|(_, n)| n.label() == Some("玩家名字")));
    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| {
        n.label()
            .or(n.value())
            .is_some_and(|v| v.contains("连接已变化"))
    }));
    v.0.apply_events([BridgeEvent::Offline]);
    assert!(v.0.players.lookup.chosen.is_none() && v.0.players.parked.is_empty());
    Ok(())
}

#[test]
fn edge_duplicate_lookup_keeps_pending_request() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    let mut requests = 0;
    for (name, tag) in [("旅人", "001"), (" 旅人＃001 ", ""), ("旅人", "#001")] {
        app.players.lookup.name = name.into();
        app.players.lookup.tag = tag.into();
        app.submit_lookup(name.into(), tag.into());
        // Simulate an accepted submission when the previous job was replaced.
        if !app.players.lookup.pending {
            requests += 1;
            app.players.lookup.pending = true;
        }
    }
    assert_eq!(requests, 1);
    app.players.lookup.tag = "002".into();
    app.submit_lookup("旅人".into(), "002".into());
    assert!(!app.players.lookup.pending);
    assert_eq!(app.queries[1], "旅人#002");
    Ok(())
}

#[test]
fn refresh_preserves_loaded_pages() {
    let row = |game_id| MatchRecord { game_id, game_creation: game_id * 1000, ..Default::default() };
    let mut l=Lookup{records:(1..=60).rev().map(row).collect(),expanded:Some(42),offset:40,..Default::default()};
    l.records[42].queue_id=1700;
    l.detail_errors.insert(18,"重试");
    l.merge_refresh(vec![]);
    assert_eq!((l.records.len(),l.expanded,l.offset),(60,Some(42),40));
    l.merge_refresh([61,62,61,18].map(row).into());
    assert!(l.records.iter().map(|m|m.game_id).eq((1..=62).rev()));
    assert_eq!((l.expanded,l.offset,l.records[44].queue_id),(Some(44),40,1700));
    assert_eq!(l.detail_errors[&18],"重试");
}

#[test]
fn live_page_fills_gap_before_expanded_match() {
    let mut lookup = Lookup { live_origin: Some(("owner".into(), 51)), ..Default::default() };
    let row = |game_id| MatchRecord { game_id, game_creation: game_id * 1000, ..Default::default() };
    lookup.append_page((33..=50).rev().chain([1]).map(row).collect());
    lookup.expanded = Some(18);
    lookup.offset = 10;
    lookup.append_page((2..=32).rev().map(row).collect());
    assert!(lookup.records.iter().map(|m| m.game_id).eq((1..=50).rev()));
    assert_eq!(lookup.expanded, Some(49));
    assert_eq!(lookup.offset, 10);
}

#[test]
fn participant_identity_scope() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    let mut game = app.games[0].clone();
    game.platform_id = "HN1".into();
    let p = &mut game.participants[0];
    p.platform_id = "CN_HN1".into();
    p.puuid = "fixture-hero".into();
    p.riot_name = "旅人".into();
    let valid = p.clone();
    assert!(participant_hit(&game, &valid).is_some());
    for (id, region) in [("", "HN1"), ("fixture-hero", "HN2"), ("fixture-hero", "TENCENT")] {
        let mut p = valid.clone();
        p.puuid = id.into();
        p.platform_id = region.into();
        assert!(participant_hit(&game, &p).is_none());
    }
    game.participants.push(valid.clone());
    assert!(participant_hit(&game, &valid).is_none());
    game.participants.pop();
    app.apply_events([
        BridgeEvent::Account("owner".into()),
        BridgeEvent::Connected("KR".into(), "本人".into()),
    ]);
    app.page = 1;
    app.open_player(&game, &valid);
    assert_eq!(app.page, 1);
    assert!(app.players.lookup.chosen.is_none());
    Ok(())
}

#[test]
fn cn_search_scope_and_cache() {
    assert_eq!(search_regions(), [
        ("", "全部国服"), ("HN1", "艾欧尼亚"), ("HN10", "黑色玫瑰"),
        ("NJ100", "联盟一区"), ("GZ100", "联盟二区"), ("CQ100", "联盟三区"),
        ("TJ100", "联盟四区"), ("TJ101", "联盟五区"), ("BGP2", "峡谷之巅"),
    ]);
    assert!(history_reachable("CN_HN1", "GZ100"));
    assert!(history_reachable("KR", "kr"));
    assert!(!history_reachable("KR", "GZ100"));
    let mut l = Lookup { client_region: Some("HN1".into()), ..Default::default() };
    l.merge(lookup::Results {
        players: ["HN1", "GZ100", "CN_HN1"].map(|platform| lookup::Player {
            platform: platform.into(),
            profile_icon_id: None, level: None, private: None, last_game_date: None,
            puuid: "shared".into(),
            riot_name: "旅人#001".into(),
            source: lookup::Source::Alias,
        }).into(),
        warning: None,
    });
    assert_eq!(l.rows.len(), 2);
    let mut saved = SavedHistories::new();
    for h in &l.rows {
        assert!(saved.insert(h.cache_key(), h.source).is_none());
    }
    assert_eq!(saved[&("shared".into(), "HN1".into())], "当前区服");
    assert_eq!(saved[&("shared".into(), "GZ100".into())], "跨区");
}

#[test]
fn search_grid_and_previews() -> Result<()> {
    assert_eq!((search_columns(719.), search_columns(720.)), (1, 2));
    let now = chrono::Local::now();
    assert_eq!(last_active(0, now), None);
    assert_eq!(last_active(now.timestamp_millis()+60000, now), None);
    assert_eq!(last_active((now - chrono::Duration::hours(3)).timestamp_millis(), now).as_deref(), Some("3小时前"));
    let mut app = Dashboard::demo_fixture()?;
    app.apply_events([BridgeEvent::Account("owner".into())]);
    let tabs = &mut app.players;
    tabs.lookup.merge(lookup::Results {
        players: vec![lookup::Player {
            platform: "HN1".into(), puuid: "one".into(), riot_name: "昵称#123".into(),
            source: lookup::Source::Name, profile_icon_id: Some(12), level: Some(1),
            private: None, last_game_date: None,
        }],
        warning: None,
    });
    let h = tabs.lookup.rows[0].clone();
    let cache = &mut tabs.previews;
    assert_eq!(cache.card(&h).level, Some(1));
    cache.begin("昵称");
    assert!(cache.request(&h, Some(true)).is_none());
    assert!(cache.request(&h, None).is_some());
    assert!(cache.request(&h, None).is_none());
    let key = (core_model::canonical_platform_key(&h.region),h.id.clone());
    cache.defer(key.clone(), queue_retry());
    assert!(!cache.requested.contains(&key));
    assert!(cache.request(&h, None).is_none());
    cache.defer(key, std::time::Instant::now());
    assert!(cache.request(&h, None).is_some());
    cache.begin("昵称#123");
    assert!(cache.request(&h, None).is_some());
    tabs.receive_previews(&app.db, &mut app.search_history, std::iter::once(league_bridge::SearchEvent::SearchPreview(
        league_bridge::SearchCardPreview {
            platform: "hn1".into(), puuid: "one".into(), level: Some(99),
            last_game_date: Some(1700000000), top_champions: vec![1,2,3], ..Default::default()
        }
    )));
    let card = tabs.previews.card(&h);
    assert_eq!((card.profile_icon_id, card.level, card.top_champions), (Some(12), Some(99), vec![1,2,3]));
    let mut changed = h.clone();
    let player = changed.online.as_mut().unwrap();
    player.last_game_date = Some(1700000001000);
    assert_eq!(tabs.previews.card(&changed).last_game_date, Some(1700000001000));
    changed.online.as_mut().unwrap().private = Some(true);
    for row in [&changed, &h] {
        let hidden = tabs.previews.card(row);
        assert_eq!((hidden.private, hidden.last_game_date), (Some(true), None));
        assert!(hidden.top_champions.is_empty());
    }
    tabs.previews.cards.clear();
    tabs.receive_previews(&app.db, &mut app.search_history, std::iter::once(league_bridge::SearchEvent::SearchPreview(
        league_bridge::SearchCardPreview {
            platform: "HN1".into(), puuid: "one".into(), private: Some(true),
            last_game_date: Some(1700000000), top_champions: vec![7], ..Default::default()
        }
    )));
    let hidden = tabs.previews.cards.values().next().unwrap();
    assert!(hidden.last_game_date.is_none() && hidden.top_champions.is_empty());
    app.apply_events([BridgeEvent::Account("other".into())]);
    assert!(app.players.previews.cards.is_empty() && app.players.previews.requested.is_empty());
    Ok(())
}

#[test]
fn refresh_control_at_end_and_own_sync() -> Result<()> {
    struct Panel { syncing: bool, ended: bool }
    impl App for Panel {
        fn ui(&mut self, ui: &mut Ui) {
            if refresh_control(ui, self.syncing, false, self.ended) {
                self.syncing = true;
            }
        }
    }
    for ended in [true, false] {
        let mut panel = Panel { syncing: false, ended };
        let mut ctx = cpui::Context::new(Theme::light());
        let mut buf = cpui::Offscreen::new(500., 250., 1.)?;
        for _ in 0..3 { ctx.frame(&mut buf, &mut panel); }
        let r = ctx.accessibility().nodes.iter().find_map(|(_, n)|
            n.label().or(n.value()).filter(|&v| v == "刷新").and_then(|_| n.bounds())).unwrap();
        ctx.input.pointer = Some((((r.x0+r.x1)/2.) as f32, ((r.y0+r.y1)/2.) as f32));
        ctx.frame(&mut buf, &mut panel);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, &mut panel);
        ctx.input.down = false;
        ctx.input.released = true;
        for _ in 0..3 { ctx.frame(&mut buf, &mut panel); }
        let tree = ctx.accessibility();
        let has = |text| tree.nodes.iter().any(|(_,n)| n.label().or(n.value()) == Some(text));
        assert!(panel.syncing && has("刷新中…"));
        assert_eq!(has("已到末页"), ended);
    }
    Ok(())
}
