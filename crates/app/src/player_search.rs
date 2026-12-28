use league_bridge::player_search as lookup;

#[derive(Default)]
struct Lookup {
    open: bool,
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
    retry_after: Option<std::time::Instant>,
    saved:
        std::collections::HashMap<String, (lookup::History, Vec<MatchRecord>, &'static str, bool)>,
    records: Vec<MatchRecord>,
    expanded: Option<usize>,
    offset: usize,
    message: &'static str,
}
#[derive(Clone)]
struct Hit {
    region: String,
    id: String,
    label: String,
    source: &'static str,
    online: Option<lookup::Player>,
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
impl Lookup {
    fn append_page(&mut self, mut games: Vec<MatchRecord>) {
        let key = |m: &MatchRecord| (m.game_creation, m.game_id);
        if games.is_empty() { return; }
        if self.live_origin.is_some() {
            games.sort_by_key(|m| std::cmp::Reverse(key(m)));
        }
        let newest = key(&games[0]);
        let mut first = self.records.len();
        if self.live_origin.is_some() && self.records.last().is_some_and(|m| key(m) < newest) {
            let expanded = self.expanded.and_then(|i| self.records.get(i)).map(|m| m.game_id);
            self.records.extend(games);
            self.records.sort_by_key(|m| std::cmp::Reverse(key(m)));
            first = self.records.partition_point(|m| key(m) > newest);
            self.expanded = expanded.and_then(|id| self.records.iter().position(|m| m.game_id == id));
        } else {
            self.records.extend(games);
        }
        self.offset = first / 5 * 5;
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
                "查名服务异常，请试完整名字＃编号"
            }
            Some(e) => lookup_error(e),
            None => "",
        };
        for p in result.players.into_iter().rev() {
            use lookup::Source::*;
            let source = match p.source {
                Friend => "好友",
                Current => "本人",
                Name | Alias => "当前区服",
            };
            self.rows.retain(|h| {
                h.id != p.puuid || platform_code(&h.region) != platform_code(&p.platform)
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
        if self.search.as_ref().is_some_and(|s| !s.valid()) {
            self.expire();
            return;
        }
        if let Some(reply) = self.search.as_mut().and_then(lookup::Search::poll) {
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
                    self.retryable = false;
                    let first = self.records.len();
                    self.message = if games.is_empty() && first == 0 {
                        "暂无战绩"
                    } else {
                        ""
                    };
                    self.append_page(games);
                }
            }
        }
        if let Some(job) = &mut self.history {
            while let Some(reply) = job.poll_detail(&mut self.records) {
                match reply {
                    Ok(()) => (),
                    Err(e @ (lookup::Error::IdentityUnavailable | lookup::Error::Stale |
                        lookup::Error::Unauthorized | lookup::Error::Forbidden | lookup::Error::Hidden)) => {
                        self.history_error(e);
                        return;
                    }
                    Err(e) => self.message = lookup_error(e),
                }
            }
            job.prune(&mut self.records);
        }
        // The worker can register a denial just before delivering the exact HTTP error.
        // A pending later page may already have visible records.
        if !self.records.is_empty()
            && let Some(h) = &self.history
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
        self.live_origin = None;
        self.cancel_queue();
        self.retryable = false;
        self.message = "";
        self.expanded = None;
        self.offset = 0;
        self.saved.clear();
        self.search = None;
        self.history = None;
        self.pending = false;
        self.rows.clear();
        self.records.clear();
        self.chosen = None;
        self.note = lookup_error(lookup::Error::Stale);
    }
    fn history_error(&mut self, e: lookup::Error) {
        if e == lookup::Error::Stale {
            self.expire();
            return;
        }

        self.retryable = matches!(e, lookup::Error::RateLimited | lookup::Error::Busy);
        self.retry_after = (e == lookup::Error::Busy).then(queue_retry);
        if self.retry_after.is_some() {
            self.message = "排队中…";
            return;
        }
        if matches!(
            e,
            lookup::Error::Hidden
                | lookup::Error::IdentityUnavailable
                | lookup::Error::Forbidden
                | lookup::Error::Unauthorized
        ) {
            self.records.clear();
            self.expanded = None;
            self.offset = 0;
            if let Some(h) = &self.chosen {
                self.saved.remove(&h.id);
            }
            self.history = None;
        }
        self.message = lookup_error(e);
    }
}
impl Dashboard {
    fn lookup_bar(&mut self, ui: &mut Ui) {
        let l = &mut self.players.lookup;
        let mut submit = false;
        ui.row().w_fill().items_center().gap(8).children(|ui| {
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
            submit = ui.button("搜索").clicked() || a.submitted() || b.submitted();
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
        if self.players.lookup.pending
            && self.players.lookup.chosen.is_none()
            && self.queries[1] == query
        {
            return;
        }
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
            name: n.into(),
            tag: t.into(),
            ..Default::default()
        };
        if !t.bytes().all(|b| b.is_ascii_alphanumeric()) || t.len() > 16 || n.len() > 128 {
            l.note = "请检查名字或字母数字编号";
            return;
        }
        let region = self.connected.as_ref().map(|c| c.region.as_str());
        let mut seen = std::collections::HashSet::new();
        for (m, source) in self
            .live
            .iter()
            .filter(|_| self.sidebar_verified)
            .map(|m| (m, "当前阵容"))
            .chain(self.games.iter().map(|m| (m, "本地")))
        {
            let r = platform_code(&m.platform_id);
            if region.is_some_and(|x| platform_code(x) != r) {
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
                    base.to_lowercase() == n.to_lowercase() && tag.eq_ignore_ascii_case(t)
                } else {
                    base.to_lowercase().contains(&n.to_lowercase())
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
        if let (Some(w), Some(r), true) = (&self.worker, region, self.sidebar_verified) {
            match w.search_players(&self.account, r, n, t) {
                Ok(s) => {
                    l.pending = true;
                    l.search = Some(s);
                }
                Err(e) => l.note = lookup_error(e),
            }
        } else {
            l.note = "客户端未连接 · 搜索本地玩家"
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
                Err(e) => lookup.history_error(e),
            }
        }
        lookup.poll();
        self.clear_view();
        self.page = 2;
        self.from_live = true;
        self.queries[1] = label;
        self.players.lookup = lookup;
    }
    fn open_hit(&mut self, h: Hit) {
        let local = self.games.iter().position(|m| {
            platform_code(&m.platform_id) == platform_code(&h.region)
                && m.participants
                    .iter()
                    .any(|p| p.puuid == h.id && visible_identity(m, p))
        });
        // An online selection must not open a separate cached player page.
        if h.online.is_none() {
            if let Some(game) = self.live.clone()
                && platform_code(&game.platform_id) == platform_code(&h.region)
                && let Some(p) = game
                    .participants
                    .iter()
                    .find(|p| p.puuid == h.id && visible_identity(&game, p) && name(p) == h.label)
            {
                self.open_live_history(&game, p);
                return;
            }
            if let Some(i) = local {
                if let Some(n) = self.existing(i, &h.id) {
                    self.activate(n);
                    return;
                }
                let query = self.queries[1].clone();
                self.inspect(i, h.id.clone());
                self.players.home = HistoryHome::default();
                self.queries[1] = query;
            }
        }
        let l = &mut self.players.lookup;
        l.cancel_queue();
        l.records.clear();
        l.expanded = None;
        l.offset = 0;
        l.history = None;
        l.retryable = false;
        l.message = if h.online.is_none() && local.is_none() {
            "暂无本地战绩"
        } else {
            ""
        };
        if h.online.is_some()
            && let Some((job, records, message, retryable)) = l.saved.remove(&h.id)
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
        self.queries[1] = h.label.clone();
        l.chosen = Some(h);
    }
    fn lookup_body(&mut self, ui: &mut Ui) -> bool {
        if self.queries[1].is_empty() {
            return false;
        }
        let l = &mut self.players.lookup;
        if let Some(worker) = &self.worker {
            let wake = ui.waker();
            worker.on_history_ready(move || wake.wake());
        }
        if let Some((account, game)) = &l.live_origin
            && (account != &self.account || !self.live.as_ref().is_some_and(|m| {
                m.game_id == *game && l.chosen.as_ref().is_some_and(|h| {
                    m.platform_id == h.region && m.participants.iter().any(|p|
                        p.puuid == h.id && p.riot_name == l.name && p.riot_tag == l.tag)
                })
            }))
        {
            l.expire();
        }
        l.poll();
        if l.live_origin.is_some() && let (Some(job), Some(hit)) = (&l.history, &l.chosen)
            && !self.worker.as_ref().zip(self.live.as_ref()).is_some_and(|(w, m)|
                job.matches_live(w, &self.account, m, &hit.id))
        {
            l.expire();
        }
        let secs = self.worker.as_ref().map_or(0, |w| w.search_cooldown_secs());
        if let Some(h) = l.chosen.clone() {
            let mut back = false;
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                if self.from_live && self.selected.is_none() {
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
                } else if !self.players.dirty {
                    back = ui.button("重选玩家").clicked();
                }
                ui.text(format!("{} · {}", h.label, crate::region_label(&h.region)));
                if secs > 0 && l.retry_after.is_some() {
                    l.history_error(lookup::Error::RateLimited);
                }
                let queued = l.retry_after.is_some();
                let pending = l.history.as_ref().is_some_and(|job| job.pending());
                if queued {
                    ui.request_repaint_after(std::time::Duration::from_millis(100));
                }
                if l.history.as_ref().is_some_and(|job| job.ended()) {
                    ui.text("已到末页").muted();
                } else if !pending && !back && (l.history.is_some() || l.retryable) {
                    let clicked = ui
                        .button(if l.message.is_empty() {
                            "加载更早战绩"
                        } else {
                            "重试"
                        })
                        .disabled(queued || secs > 0)
                        .clicked();
                    if secs == 0
                        && (clicked && !queued
                            || l.retry_after
                                .is_some_and(|t| t <= std::time::Instant::now()))
                    {
                        l.cancel_queue();
                        let result = if let Some(job) = &mut l.history {
                            job.more()
                        } else {
                            let start =
                                if let (Some(search), Some(player)) = (&mut l.search, &h.online) {
                                    search.history(player)
                                } else if let (Some(w), Some(game)) = (&self.worker, &self.live)
                                    && self.from_live
                                    && game.platform_id == h.region
                                    && game
                                        .participants
                                        .iter()
                                        .any(|p| p.puuid == h.id && name(p) == h.label)
                                {
                                    w.live_history(&self.account, game, &h.id)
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
                    ui.text(l.message).muted();
                }
            });
            if self.page != 2 {
                return true;
            }
            if back {
                l.cancel_queue();
                if let Some(job) = l.history.take() {
                    l.saved.insert(
                        h.id,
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
                return true;
            }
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
            ui.text("正在查询当前区服…");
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
        let mut pick = None;
        ui.scroll().both_axes().fill().gap(6).children(|ui| {
            for (i, h) in l.rows.iter().enumerate() {
                if ui
                    .button(format!(
                        "{}   {}  ·  {}  ·  {}",
                        i + 1,
                        h.label,
                        crate::region_label(&h.region),
                        h.source
                    ))
                    .clicked()
                {
                    pick = Some(h.clone())
                }
            }
        });
        if let Some(h) = pick {
            self.open_hit(h)
        }
        true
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
        platform_id: "HN2".into(),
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
                        .filter(|x| x.contains($label))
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
    click!("搜索");
    assert_eq!(v.0.queries[1], "#00a");
    assert!(v.0.players.lookup.rows.is_empty());
    v.0.games.clear();
    v.0.players.lookup.name = "测试！＃00A".into();
    click!("搜索");
    assert_eq!(v.0.queries[1], "测试！#00A");
    let p = lookup::Player {
        puuid: "never-met".into(),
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
    click!("好友");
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
    assert!(v.0.players.lookup.chosen.is_none() && v.0.players.lookup.records.is_empty());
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
fn live_page_fills_gap_before_expanded_match() {
    let mut lookup = Lookup { live_origin: Some(("owner".into(), 51)), ..Default::default() };
    let row = |game_id| MatchRecord { game_id, game_creation: game_id * 1000, ..Default::default() };
    lookup.append_page((33..=50).rev().chain([1]).map(row).collect());
    lookup.expanded = Some(18);
    lookup.append_page((2..=32).rev().map(row).collect());
    assert!(lookup.records.iter().map(|m| m.game_id).eq((1..=50).rev()));
    assert_eq!(lookup.expanded, Some(49));
    assert_eq!(lookup.offset, 15);
}
