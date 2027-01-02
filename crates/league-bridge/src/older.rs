//! Manual pages share the archive queue, never the automation command path.
use super::*;
use std::collections::HashSet;
type Outcome<T> = std::result::Result<T, Error>;
pub(super) const SIZE: usize = 20;
pub const RECENT_SIZE: usize = 50;
#[derive(Clone)]
pub(super) struct Recent {
    path: std::path::PathBuf,
    #[cfg(test)]
    port: u16,
}

impl Recent {
    pub(super) fn new(path: &std::path::Path) -> Self {
        Self {
            path: path.to_owned(),
            #[cfg(test)]
            port: SUMMARY_PORT.get(),
        }
    }

    fn spawn(self, request: Request, state: history::Shared) -> Outcome<()> {
        thread::Builder::new()
            .spawn(move || {
                #[cfg(test)]
                SUMMARY_PORT.set(self.port);
                match Storage::open(self.path) {
                    Ok(mut db) => request.run(&mut db, &state),
                    Err(_) => request.finish(Err(Error::Storage), &state),
                }
            })
            .map_err(|_| Error::Unavailable)?;
        Ok(())
    }
}

pub(super) fn params(start: usize, count: usize) -> [(&'static str, usize); 2] {
    [("startIndex", start), ("count", count)]
}
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Error {
    Stale,
    CrossRegion,
    Forbidden,
    Hidden,
    Unverified,
    ProfileMismatch,
    ProfileInvalid,
    ProfileUnavailable,
    ProfileRetrying,
    LoginExpired,
    Refused,
    SessionMissing,
    Unavailable,
    Busy,
    RateLimited,
    End,
    Invalid,
    Repeated,
    Failed,
    Storage,
}
#[derive(Debug)]
pub struct Page {
    pub details: std::collections::BTreeMap<i64, core_model::Details>,
    pub records: Vec<MatchRecord>,
    pub next_offset: usize,
    pub end: bool,
    pub archived: bool,
}
pub(super) enum Work {
    Preview(player_search::Preview),
    Session(mpsc::Sender<std::result::Result<Option<SessionCache>, ReadSource>>),
    Auto(history::Job),
    Sync(history::Job),
    Lookup(player_search::Summary),
    Page(Request),
    Timeline(timeline::Request),
}
#[derive(Clone)]
struct Target {
    started: std::time::Instant,
    selected: Arc<std::sync::atomic::AtomicBool>,
    manual: bool,
    visible: bool,
    client: Option<std::sync::Weak<LcuClient>>,
    owner: String,
    region: String,
    player: String,
    generation: u64,
    connection: u64,
    dispatched: Arc<std::sync::atomic::AtomicBool>,
    active: Arc<std::sync::atomic::AtomicBool>,
}
impl Target {
    fn same_client(&self, state: &history::State) -> bool {
        self.client
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .is_some_and(|previous| {
                state
                    .privacy
                    .current()
                    .is_some_and(|current| Arc::ptr_eq(current, &previous))
            })
    }
    fn deny(&self, state: &history::Shared, status: u16, expires: i64) {
        let mut st = state.lock().unwrap();
        if (self.owner == self.player || self.same_client(&st))
            && self.generation == st.generation
            && self.active.load(Ordering::Acquire)
            && st.owner.as_ref().is_some_and(|(o, r)| {
                o == &self.owner && player_search::same_platform(r, &self.region)
            })
        {
            st.deny(&self.player, status, expires);
        }
    }
    fn check(&self, state: &history::State) -> Outcome<()> {
        if !self.selected.load(Ordering::Acquire)
            || !self.active.load(Ordering::Acquire)
            || state.generation != self.generation
        {
            return Err(Error::Stale);
        }
        let Some((owner, region)) = &state.owner else {
            return Err(Error::Unavailable);
        };
        if owner != &self.owner || owner.is_empty() {
            return Err(Error::Stale);
        }
        if !player_search::same_platform(region, &self.region) {
            return Err(Error::CrossRegion);
        }
        if sgp_base_url(region).is_none() {
            return Err(Error::Unavailable);
        }
        if self.player.is_empty()
            || (!self.visible
                && self.player != *owner
                && !state.scope.as_ref().is_some_and(|(o, r, _, ids)| {
                    o == owner
                        && player_search::same_platform(r, region)
                        && ids.contains(&self.player)
                }))
        {
            return Err(Error::Forbidden);
        }
        if state.denied.contains(&self.player) {
            return Err(if state.expired.contains(&self.player) {
                Error::LoginExpired
            } else {
                Error::Refused
            });
        }
        if self.player != *owner || self.visible {
            if self.visible {
                if state
                    .privacy
                    .current()
                    .is_some_and(|c| !player_search::same_platform(&c.c.platform_id, &self.region))
                {
                    return Err(Error::CrossRegion);
                }
                state.privacy.manual_access(&self.player)?;
            } else {
                state.privacy.access(&self.player)?;
            }
            if state.privacy.revoked_since(&self.player, self.started) {
                return Err(Error::Hidden);
            }
            if !self.same_client(state) {
                return Err(Error::Stale);
            }
        }
        Ok(())
    }
}
pub struct Cursor {
    // Keep successful pages separate from the committed cursor until overlap.
    staged: Option<Page>,
    refresh_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    refreshing: bool,
    last_refreshed: bool,
    target: Target,
    state: history::Shared,
    queue: std::sync::Weak<mpsc::SyncSender<Work>>,
    pending: Option<(u64, mpsc::Receiver<Outcome<Page>>)>,
    revision: u64,
    offset: usize,
    end: bool,
    repeated: bool,
    seen: HashSet<i64>,
    batches: HashSet<Vec<i64>>,
}
impl BridgeWorker {
    pub fn configure_history(
        &self,
        before: &AutomationConfig,
        next: AutomationConfig,
    ) -> Result<Option<(MatchRecord, u64)>> {
        let mut state = self.state.lock().unwrap();
        let enabled = next.history;
        if next.all_modes != before.all_modes || next.prefer_sgp != before.prefer_sgp {
            state.change_mode(next.all_modes, next.prefer_sgp);
            if let Some((_,cfg,_)) = &mut state.pipeline {
                *cfg = next.clone();
                if let Some(tx) = state.profile_tx.upgrade() {
                    let _ = tx.send((state.generation, Command::ProfileReady));
                }
            }
        }
        self.commands.send(Command::Configure(next))
            .map_err(|_| "设置已保存，自动化服务已停止，请重启应用")?;
        if !before.history && enabled {
            state.enabling = true;
        }
        let event = (before.history && !enabled && state.scope.is_some()).then(|| {
            state.history_paused = true;
            game_roster::toggle(&mut state, false)
        });
        Ok(event)
    }
    pub fn recent_ready(&self) -> bool {
        let state = self.state.lock().unwrap();
        !state.enabling
            && (state.recent.is_some() || state.paging == 0)
            && state.privacy.current().is_some()
    }
    pub fn history_cooling_down(&self) -> bool {
        self.state.lock().unwrap().cooling_down()
    }

    pub fn older_history(&self, account: &str, platform: &str, puuid: &str) -> Outcome<Cursor> {
        self.cursor(account, platform, puuid, false, false)
    }
    pub fn visible_history(&self, account: &str, m: &MatchRecord, id: &str) -> Outcome<Cursor> {
        self.participant(account, m, id, false)
    }
    pub fn selected_history(&self, account: &str, m: &MatchRecord, id: &str) -> Outcome<Cursor> {
        self.participant(account, m, id, true)
    }
    fn participant(
        &self,
        account: &str,
        m: &MatchRecord,
        id: &str,
        selected: bool,
    ) -> Outcome<Cursor> {
        let mut rows = m.participants.iter().filter(|p| p.puuid == id);
        let p = rows.next().ok_or(Error::Forbidden)?;
        if rows.next().is_some()
            || m.source != "sgp"
            || m.game_id <= 0
            || id.len() > 128
            || !public_identity(id, &p.riot_name)
            || (!p.platform_id.is_empty()
                && !player_search::same_platform(&p.platform_id, &m.platform_id))
        {
            return Err(Error::Forbidden);
        }
        if account == id {
            return Err(Error::Forbidden);
        }
        if !profile_source::visible(riot_id_parts(&p.riot_name, "").0) {
            return Err(Error::Forbidden);
        }
        if !selected {
            self.archived_profile_hidden(account, m, id, &p.riot_name);
        }
        self.cursor(account, &m.platform_id, id, true, selected)
    }
    fn cursor(
        &self,
        account: &str,
        platform: &str,
        puuid: &str,
        visible: bool,
        selected: bool,
    ) -> Outcome<Cursor> {
        let active = self.control.lock().unwrap().active.clone();
        let state = self.state.lock().unwrap();
        let target = Target {
            manual: selected,
            started: std::time::Instant::now(),
            selected: Arc::new(true.into()),
            visible,
            client: state.privacy.current().map(Arc::downgrade),
            owner: account.into(),
            region: platform.into(),
            player: puuid.into(),
            generation: state.generation,
            connection: state.connection,
            dispatched: Default::default(),
            active,
        };
        if visible && state.cooling_down() {
            return Err(Error::RateLimited);
        }
        target.check(&state)?;
        Ok(Cursor {
            staged: None,
            refresh_wake: None,
            refreshing: false,
            last_refreshed: false,
            target,
            state: self.state.clone(),
            queue: Arc::downgrade(self.commands.pages.as_ref().ok_or(Error::Unavailable)?),
            pending: None,
            revision: state.session_revision,
            offset: 0,
            end: false,
            repeated: false,
            batches: Default::default(),
            seen: Default::default(),
        })
    }
}
impl Drop for Cursor {
    fn drop(&mut self) {
        self.target.selected.store(false, Ordering::Release);
    }
}
impl Cursor {
    pub fn same_connection(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state) && self.target.connection == other.target.connection
    }
    // Only an unsent automatic page may rejoin the queue after a reset.
    pub fn can_requeue(&self) -> bool {
        let st = self.state.lock().unwrap();
        let t = &self.target;
        t.visible
            && !t.manual
            && t.active.load(Ordering::Acquire)
            && t.generation != st.generation
            && t.connection == st.connection
            && !t.dispatched.load(Ordering::Acquire)
            && !st.denied.contains(&t.player)
            && !st.privacy.revoked_since(&t.player, t.started)
            && st
                .owner
                .as_ref()
                .is_some_and(|(o, r)| o == &t.owner && player_search::same_platform(r, &t.region))
    }
    pub fn session_updated(&self) -> bool {
        self.state.lock().unwrap().session_revision != self.revision
    }
    pub fn retryable(&self) -> bool {
        self.pending.is_none() && self.offset == 0 && !self.end && !self.repeated
    }
    // A phase change replaces the roster and privacy client. Revalidate only
    // delivered automatic pages, never an outstanding request or manual tab.
    pub fn resume_recent(&mut self) -> bool {
        if self.pending.is_some()
            || self.offset == 0
            || !self.target.visible
            || self.target.manual
            || self.queue.strong_count() == 0
        {
            return false;
        }
        let state = self.state.lock().unwrap();
        if self.target.connection != state.connection || self.target.generation == state.generation
        {
            return false;
        }
        let mut next = self.target.clone();
        next.generation = state.generation;
        next.client = state.privacy.current().map(Arc::downgrade);
        if next.check(&state).is_err() {
            return false;
        }
        self.target = next;
        true
    }
    pub fn valid(&self) -> bool {
        self.queue.strong_count() > 0 && self.target.check(&self.state.lock().unwrap()).is_ok()
    }
    pub fn request(&mut self, id: u64) -> Outcome<()> {
        self.enqueue(false, id, RECENT_SIZE, None)
    }
    pub fn request_with_wake(
        &mut self,
        id: u64,
        wake: impl FnOnce() + Send + 'static,
    ) -> Outcome<()> {
        self.enqueue(false, id, RECENT_SIZE, Some(Box::new(wake)))
    }
    pub fn request_recent(
        &mut self,
        missing: usize,
        wake: impl FnOnce() + Send + 'static,
    ) -> Outcome<()> {
        if missing == 0 || !self.target.visible || self.target.manual {
            return Err(Error::Invalid);
        }
        self.enqueue(false, 0, missing.min(RECENT_SIZE), Some(Box::new(wake)))
    }
    pub fn last_refreshed(&self) -> bool { self.last_refreshed }
    pub fn refresh_with_wake(&mut self, serial: u64, wake: impl Fn() + Send + Sync + 'static) -> Outcome<()> {
        let wake = Arc::new(wake);
        let callback = wake.clone();
        self.enqueue(true, serial, SIZE, Some(Box::new(move || callback())))?;
        self.refresh_wake = Some(wake);
        Ok(())
    }
    fn enqueue(
        &mut self,
        refresh: bool,
        id: u64,
        count: usize,
        wake: Option<Box<dyn FnOnce() + Send>>,
    ) -> Outcome<()> {
        let mut state = self.state.lock().unwrap();
        self.target.check(&state)?;
        if state.cooling_down() {
            return Err(Error::RateLimited);
        }
        let auto = self.target.visible && !self.target.manual;
        let recent = state.recent.as_ref().filter(|_| auto);
        let parallel = recent.is_some();
        if self.pending.is_some()
            || (auto && ((!parallel && state.paging > 0) || state.enabling))
            || (parallel && state.loading.contains(&self.target.player))
        {
            return Err(Error::Busy);
        }
        let refresh = refresh || self.staged.is_some();
        if refresh && self.target.connection != state.connection {
            return Err(Error::Stale);
        }
        if !refresh && self.repeated {
            return Err(Error::Repeated);
        }
        if !refresh && self.end {
            return Err(Error::End);
        }
        let (tx, rx) = mpsc::channel();
        let pages = self.queue.upgrade().ok_or(Error::Unavailable)?;
        let request = Request {
            refresh,
            count: if auto { count } else { SIZE },
            target: self.target.clone(),
            offset: if refresh { self.staged.as_ref().map_or(0, |p| p.next_offset) } else { self.offset },
            parallel,
            wake,
            tx,
        };
        let t = &self.target;
        if t.visible
            && t.manual
            && !refresh && self.offset == 0
            && let Some(flight) = state.flights.get(&t.player)
            && flight.matches(t, &state)
        {
            // The auto cursor can disappear when the detail panel opens.
            // Only the HTTP operation is shared, never the cursor or its permissions.
            let flight = state.flights.get_mut(&t.player).unwrap();
            flight
                .details
                .retain(|r| r.target.selected.load(Ordering::Acquire));
            t.dispatched.store(true, Ordering::Release);
            flight.details.push(request);
        } else if let Some(recent) = recent {
            recent.clone().spawn(request, self.state.clone())?;
            state.loading.insert(self.target.player.clone());
        } else {
            pages.try_send(Work::Page(request)).map_err(|e| match e {
                mpsc::TrySendError::Full(_) => Error::Busy,
                _ => Error::Unavailable,
            })?;
            state.paging += 1;
        }
        self.revision = state.session_revision;
        self.refreshing = refresh;
        self.pending = Some((id, rx));
        Ok(())
    }
    pub fn poll(&mut self) -> Option<(u64, Outcome<Page>)> {
        let (id, rx) = self.pending.as_ref()?;
        let id = *id;
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) if self.valid() => return None,
            _ => Err(Error::Unavailable),
        };
        self.pending = None;
        self.last_refreshed = self.refreshing;
        let check = {
            let state = self.state.lock().unwrap();
            if self.refreshing && self.target.connection != state.connection {
                Err(Error::Stale)
            } else {
                self.target.check(&state)
            }
        };
        let mut page = match check.and(result) {
            Ok(page) => page,
            Err(e) => return Some((id, Err(e))),
        };
        let ids: Vec<_> = page.records.iter().map(|m| m.game_id).collect();
        if self.refreshing {
            let had_prior = !self.seen.is_empty();
            let start = self.staged.as_ref().map_or(0, |p| p.next_offset);
            let overlap = ids.iter().any(|id| self.seen.contains(id));
            if let Some(mut prior) = self.staged.take() {
                if prior.archived != page.archived {
                    return Some((id, Err(Error::Stale)));
                }
                if !ids.is_empty() && ids.iter().all(|id| prior.details.contains_key(id)) {
                    self.staged = Some(prior);
                    return Some((id, Err(Error::Repeated)));
                }
                prior.records.append(&mut page.records);
                prior.details.append(&mut page.details);
                prior.next_offset = page.next_offset;
                prior.end = page.end;
                page = prior;
            }
            if had_prior && !overlap && !page.end && page.next_offset > start {
                self.staged = Some(page);
                let wake = self.refresh_wake.clone();
                return self.enqueue(true, id, SIZE, Some(Box::new(move || {
                    if let Some(wake) = wake { wake(); }
                }))).err().map(|e| (id, Err(e)));
            }
            self.refresh_wake = None;
            page.records.retain(|m| self.seen.insert(m.game_id));
            if !had_prior || !overlap && page.end {
                self.offset = page.next_offset;
                self.end = page.end;
            } else {
                self.offset += page.records.len();
            }
            page.next_offset = self.offset;
            page.end = self.end;
            return Some((id, Ok(page)));
        }
        if !ids.is_empty() && !self.batches.insert(ids) {
            self.repeated = true;
            return Some((id, Err(Error::Repeated)));
        }
        page.records.retain(|m| self.seen.insert(m.game_id));
        self.offset = page.next_offset;
        self.end = page.end;
        Some((id, Ok(page)))
    }
}
pub(super) fn checked_match(region: &str, player: &str, raw: &[u8]) -> Outcome<MatchRecord> {
    checked_rows(region, player, raw, false)
}
pub(super) fn checked_rows(
    region: &str,
    player: &str,
    raw: &[u8],
    summary: bool,
) -> Outcome<MatchRecord> {
    checked_rows_with_results(region, player, raw, summary, None)
}
fn checked_rows_with_results(
    region: &str,
    player: &str,
    raw: &[u8],
    summary: bool,
    details: Option<&mut core_model::Details>,
) -> Outcome<MatchRecord> {
    let v: Value = serde_json::from_slice(raw).map_err(|_| Error::Invalid)?;
    for info in [&v, &v["json"], &v["info"], &v["metadata"]] {
        if !player_search::disclosed(info) {
            return Err(Error::Invalid);
        }
        for field in [
            "platformId",
            "platformID",
            "platform_id",
            "currentPlatformId",
            "rsoPlatformId",
        ] {
            if let Some(p) = info.get(field).filter(|v| !v.is_null() && *v != "")
                && !p.as_str().is_some_and(|id| {
                    player_search::same_platform(id, region)
                        || (player_search::cn_region(region).is_some()
                            && ["CN", "TENCENT"].iter().any(|r| id.eq_ignore_ascii_case(r)))
                })
            {
                return Err(Error::CrossRegion);
            }
        }
    }
    let info = v.get("json").or_else(|| v.get("info")).unwrap_or(&v);
    for p in info["participants"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["puuid"] == player)
    {
        if !profile_source::local_region(p, region) {
            return Err(Error::CrossRegion);
        }
        if !roster::consistent_ids(p, player)
            || !roster::name_visible(p)
            || p["visibility"] == "HIDDEN"
            || p["private"] == true
        {
            return Err(Error::Invalid);
        }
    }
    let m = parse_sgp_match(region, &v, summary.then_some(player), details)
        .map_err(|_| Error::Invalid)?;
    if m.participants.iter().filter(|p| p.puuid == player).count() != 1 {
        return Err(Error::Invalid);
    }
    Ok(m)
}
type Raw = Box<serde_json::value::RawValue>;
pub(super) struct Flight {
    source: Target,
    revision: u64,
    details: Vec<Request>,
}
impl Flight {
    fn matches(&self, t: &Target, st: &history::State) -> bool {
        let a = &self.source;
        self.revision == st.session_revision
            && a.connection == t.connection
            && t.connection == st.connection
            && a.generation == t.generation
            && a.owner == t.owner
            && core_model::same_platform(&a.region, &t.region)
            && a.player == t.player
            && Arc::ptr_eq(&a.active, &t.active)
            && a.same_client(st)
            && !st.privacy.revoked_since(&a.player, a.started)
    }
}
pub(super) struct Request {
    refresh: bool,
    count: usize,
    parallel: bool,
    wake: Option<Box<dyn FnOnce() + Send>>,
    target: Target,
    offset: usize,
    tx: mpsc::Sender<Outcome<Page>>,
}
impl Request {
    fn session(&self, db: &Storage, state: &history::Shared) -> Outcome<(SessionCache, bool)> {
        let cfg = AutomationConfig::load(db).map_err(|_| Error::Storage)?;
        if !cfg.history && !self.target.manual && self.target.owner != self.target.player {
            return Err(Error::Forbidden);
        }
        let s = db
            .load_valid_session_cache(now())
            .map_err(|_| Error::Storage)?
            .or_else(|| (self.refresh && state.lock().unwrap().privacy.current().is_some()).then(|| SessionCache {
                puuid: self.target.owner.clone(), platform_id: self.target.region.clone(),
                expires_at: i64::MAX, ..Default::default()
            }))
            .ok_or(Error::SessionMissing)?;
        if s.puuid != self.target.owner
            || !player_search::same_platform(&s.platform_id, &self.target.region)
        {
            return Err(Error::Stale);
        }
        self.target.check(&state.lock().unwrap())?;
        Ok((s, cfg.archive && self.target.owner == self.target.player))
    }
    fn decode(&self, games: &[Raw], archived: bool, end: bool) -> Outcome<Page> {
        self.decode_with_raw(games, archived, end)
            .map(|(page, _)| page)
    }
    fn decode_with_raw<'a>(
        &self,
        games: &'a [Raw],
        archived: bool,
        end: bool,
    ) -> Outcome<(Page, Vec<&'a Raw>)> {
        let mut accepted = Vec::new();
        if games.len() > MAX_HISTORY_ROWS {
            return Err(Error::Invalid);
        }
        let mut records = Vec::new();
        let mut details = std::collections::BTreeMap::new();
        for game in games {
            let raw = game.get().as_bytes();
            let mut results = core_model::Details::new();
            let m = match checked_rows_with_results(
                &self.target.region,
                &self.target.player,
                raw,
                self.target.visible && !self.target.manual,
                Some(&mut results),
            ) {
                Ok(m) => m,
                Err(Error::Invalid | Error::CrossRegion) => continue,
                Err(e) => return Err(e),
            };
            if self.target.visible {
                let mut rows = m
                    .participants
                    .iter()
                    .filter(|p| p.puuid == self.target.player);
                if !rows.next().is_some_and(|p| {
                    public_identity(&p.puuid, &p.riot_name)
                        && profile_source::visible(riot_id_parts(&p.riot_name, "").0)
                }) || rows.next().is_some()
                {
                    continue;
                }
            }
            if details.contains_key(&m.game_id) { continue; }
            details.insert(m.game_id, results);
            records.push(m);
            accepted.push(game);
        }
        Ok((
            Page {
                details,
                records,
                next_offset: self.offset.checked_add(games.len()).ok_or(Error::Invalid)?,
                end,
                archived,
            },
            accepted,
        ))
    }
    fn execute(&self, db: &mut Storage, state: &history::Shared) -> Outcome<Page> {
        let (s, archive) = self.session(db, state)?;
        let mut expires = s.expires_at;
        let mut client = SgpClient::new(s).map_err(|_| Error::Unavailable)?;
        {
            let mut st = state.lock().unwrap();
            self.target.check(&st)?;
            if st.cooling_down() {
                return Err(Error::RateLimited);
            }
            if self.parallel && self.offset == 0 {
                let revision = st.session_revision;
                st.flights.insert(
                    self.target.player.clone(),
                    Flight {
                        source: self.target.clone(),
                        revision,
                        details: Vec::new(),
                    },
                );
            }
            self.target.dispatched.store(true, Ordering::Release);
        }
        let local_count = std::cell::Cell::new(None);
        let fetch = |client: &SgpClient| {
            let regional = || {
                local_count.set(None);
                if client.session.sgp_token.is_empty() { return Err("missing session".into()); }
                client.fetch_range(&self.target.player, self.offset, self.count)
            };
            let (local, prefer) = {
                let st = state.lock().unwrap();
                (st.privacy.current().cloned(), st.prefer_sgp)
            };
            if self.refresh && let Some(c) = local {
                return routes::first(prefer, regional, || {
                    let st = state.lock().unwrap();
                    if self.target.check(&st).is_err() || st.cooling_down()
                        || st.search.retry.is_some_and(|t| t > std::time::Instant::now()) {
                        return Err("战绩暂不可用".into());
                    }
                    drop(st);
                    let (games, end, count) = player_search::local_range_with_count(
                        &c, &self.target.player, &self.target.region, self.offset, SIZE, false,
                    )?;
                    local_count.set(Some(count));
                    Ok((games, end))
                });
            }
            regional()
        };
        let mut response = fetch(&client);
        if self.target.visible && response.is_ok()
            && let Ok((fresh, _)) = self.session(db, state)
            && fresh.sgp_token != client.session.sgp_token
        {
            expires = fresh.expires_at;
            response = match SgpClient::new(fresh) {
                Ok(renewed) => {
                    client = renewed;
                    if state.lock().unwrap().cooling_down() {
                        Err(history::RetryAt(std::time::Instant::now()).into())
                    } else {
                        fetch(&client)
                    }
                }
                Err(e) => Err(e),
            };
        }
        let response = response
            .map_err(|e| match history::denial(e.as_ref()) {
                Some(status) => {
                    self.target.deny(state, status, expires);
                    if status == 401 {
                        Error::LoginExpired
                    } else {
                        Error::Refused
                    }
                }
                _ if state.lock().unwrap().throttle(e.as_ref()) => Error::RateLimited,
                _ if e
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(|e| e.is_decode()) =>
                {
                    Error::Invalid
                }
                _ => Error::Failed,
            });
        if self.parallel && self.offset == 0 {
            let flight = state.lock().unwrap().flights.remove(&self.target.player);
            if let Some(flight) = flight {
                for detail in flight.details {
                    let result = (|| {
                        let (current, archive) = detail.session(db, state)?;
                        if current.sgp_token != client.session.sgp_token || now() >= expires || archive {
                            return Err(Error::Stale);
                        }
                        let (games, end) = response.as_ref().map_err(|e| *e)?;
                        let n = games.len().min(SIZE);
                        let page = detail.decode(&games[..n], false, *end && n == games.len())?;
                        if detail.session(db, state)?.0.sgp_token != client.session.sgp_token || now() >= expires {
                            return Err(Error::Stale);
                        }
                        Ok(page)
                    })();
                    if detail.tx.send(result).is_ok()
                        && let Some(wake) = detail.wake
                    {
                        wake();
                    }
                }
            }
        }
        let (games, end) = response?;
        let (mut page, accepted) = self.decode_with_raw(&games, archive, end)?;
        if let Some(count) = local_count.get() {
            page.next_offset = self.offset.checked_add(count).ok_or(Error::Invalid)?;
            for game in &mut page.records { game.source = "lcu".into(); }
        }
        let (current, archive_now) = self.session(db, state)?;
        if now() >= expires { return Err(Error::LoginExpired); }
        if archive_now != archive || current.sgp_token != client.session.sgp_token {
            return Err(Error::Stale);
        }
        if archive {
            for (m, raw) in page.records.iter().zip(&accepted) {
                let _guard = history::COMMIT.lock().unwrap();
                if !self.session(db, state)?.1 {
                    return Err(Error::Stale);
                }
                let lock = state.lock().unwrap();
                self.target.check(&lock)?;
                drop(lock);
                if !db
                    .has_match(&format!("{}_{}", m.platform_id, m.game_id))
                    .map_err(|_| Error::Storage)?
                {
                    db.upsert_match(m, Some(raw.get().as_bytes()))
                        .map_err(|_| Error::Storage)?;
                }
            }
        }
        let mut st = state.lock().unwrap();
        self.target.check(&st)?;
        if !self.target.visible {
            for (game, raw) in page.records.iter().zip(&accepted) {
                st.timeline
                    .grant(game, &self.target.player, raw.get().as_bytes());
            }
        }
        Ok(page)
    }
    pub(super) fn run(self, db: &mut Storage, state: &history::Shared) {
        let result = self.execute(db, state);
        self.finish(result, state);
    }
    pub(super) fn finish(self, result: Outcome<Page>, state: &history::Shared) {
        let mut lock = state.lock().unwrap();
        if self.parallel {
            lock.loading.remove(&self.target.player);
        } else {
            lock.paging -= 1;
        }
        let delivered = self.tx.send(result).is_ok();
        drop(lock);
        if delivered && let Some(wake) = self.wake {
            wake();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn selected_joins_recent_then_pages() -> Result<()> {
        for count in [10, 20, 30, 50] {
            check_shared_recent(count)?;
        }
        Ok(())
    }

    fn check_shared_recent(count: usize) -> Result<()> {
        use std::io::{BufRead, BufReader, Write};
        let (w, manual) = fixture();
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let path = std::env::temp_dir().join(format!("recent-{}-{port}.db", std::process::id()));
        let mut db = Storage::open(&path)?;
        AutomationConfig {
            history: true,
            ..Default::default()
        }
        .save(&db)?;
        db.save_session_cache(&SessionCache {
            puuid: "me".into(),
            platform_id: "HN1".into(),
            sgp_token: "synthetic".into(),
            expires_at: now() + 60000,
            updated_at: now(),
        })?;
        let old = SUMMARY_PORT.replace(port);
        w.state.lock().unwrap().recent = Some(Recent::new(&path));
        SUMMARY_PORT.set(old);
        let cursor = |id| w.cursor("me", "HN1", id, true, false).unwrap();
        let (tx, rx) = mpsc::channel();
        let submit = |c: &mut Cursor, id| {
            let tx = tx.clone();
            c.request_with_wake(id, move || {
                let _ = tx.send(id);
            })
            .unwrap();
        };
        let mut a = cursor("a");
        assert_eq!(a.request_recent(0, || {}), Err(Error::Invalid));
        let done = tx.clone();
        a.request_recent(count, move || {
            let _ = done.send(1);
        })
        .unwrap();
        let (send, streams) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let Ok(stream) = stream else { break };
                if send.send(stream).is_err() {
                    break;
                }
            }
        });
        let wait = Duration::from_secs(4);
        let accept = || {
            let stream = streams.recv_timeout(wait).unwrap();
            stream.set_read_timeout(Some(wait)).unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            (line, stream)
        };
        let (line, mut first) = accept();
        assert!(line.contains(&format!("/a/SUMMARY?startIndex=0&count={count} ")));
        let mut cancelled = w.cursor("me", "HN1", "a", true, true).unwrap();
        submit(&mut cancelled, 4);
        drop(cancelled);
        drop(a);
        let mut selected = w.cursor("me", "HN1", "a", true, true).unwrap();
        submit(&mut selected, 2);
        assert!(manual.try_recv().is_err(), "duplicate first page queued");
        let body = r#"{"games":[{"json":{"gameId":7,"participants":[{"puuid":"a","riotIdGameName":"Player"},{"puuid":"other","riotIdGameName":"Other"}]}}]}"#;
        write!(
            first,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
        assert_eq!(rx.recv_timeout(wait)?, 2);
        let page = selected.poll().unwrap().1.unwrap();
        assert_eq!(page.records[0].participants.len(), 2);
        assert!(!page.archived && !page.end);
        assert_eq!(page.next_offset, 1);
        submit(&mut selected, 3);
        let Work::Page(page) = manual.try_recv()? else {
            panic!()
        };
        let state = w.state.clone();
        let worker = thread::spawn(move || {
            SUMMARY_PORT.set(port);
            page.run(&mut db, &state);
        });
        let (line, mut second) = accept();
        assert!(line.contains("/a/SUMMARY?startIndex=1&count=20 "));
        write!(
            second,
            "HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\n{{\"games\":[]}}"
        )?;
        worker.join().unwrap();
        assert_eq!(rx.recv_timeout(wait)?, 3);
        assert!(selected.poll().unwrap().1.unwrap().end);
        let _ = std::fs::remove_file(path);
        Ok(())
    }
    #[test]
    fn nine_recent_requests_before_first_reply_and_cooldown() -> Result<()> {
        use std::io::{BufRead, BufReader, Write};
        let (w, manual) = fixture();
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let path = std::env::temp_dir().join(format!("recent-{}-{port}.db", std::process::id()));
        let db = Storage::open(&path)?;
        AutomationConfig {
            history: true,
            ..Default::default()
        }
        .save(&db)?;
        db.save_session_cache(&SessionCache {
            puuid: "me".into(),
            platform_id: "HN1".into(),
            sgp_token: "synthetic".into(),
            expires_at: now() + 60000,
            updated_at: now(),
        })?;
        let old = SUMMARY_PORT.replace(port);
        w.state.lock().unwrap().recent = Some(Recent::new(&path));
        SUMMARY_PORT.set(old);
        let cursor = |id| w.cursor("me", "HN1", id, true, false).unwrap();
        let (tx, rx) = mpsc::channel();
        let submit = |c: &mut Cursor, id| {
            let tx = tx.clone();
            c.request_with_wake(id, move || {
                let _ = tx.send(id);
            })
            .unwrap();
        };
        let mut a = cursor("a");
        let mut b = cursor("b");
        let c = cursor("c");
        let mut d = cursor("d");
        submit(&mut a, 1);
        assert_eq!(cursor("a").request(9), Err(Error::Busy));
        submit(&mut b, 2);
        let mut c = c;
        submit(&mut c, 3);
        let mut others = ["e", "f", "g", "h", "i", "j"].map(cursor);
        for (i, other) in others.iter_mut().enumerate() {
            submit(other, 10 + i as u64);
        }
        let mut own = w.older_history("me", "HN1", "me").unwrap();
        own.request(5).unwrap();
        assert!(matches!(manual.try_recv(), Ok(Work::Page(_))));
        w.state.lock().unwrap().paging -= 1;
        let (send, streams) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming().take(11) {
                let Ok(stream) = stream else { break };
                if send.send(stream).is_err() {
                    break;
                }
            }
        });
        let wait = Duration::from_secs(4);
        let accept = || {
            let stream = streams.recv_timeout(wait).unwrap();
            stream.set_read_timeout(Some(wait)).unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            (
                line.split("/player/")
                    .nth(1)
                    .unwrap()
                    .chars()
                    .next()
                    .unwrap(),
                stream,
            )
        };
        let mut open: std::collections::HashMap<_, _> = (0..9).map(|_| accept()).collect();
        assert_eq!(open.len(), 9);
        assert!("abcefghij".chars().all(|id| open.contains_key(&id)));
        let reply = |mut stream: std::net::TcpStream, code| {
            let body = r#"{"games":[]}"#;
            write!(stream,"HTTP/1.1 {code} Test\r\nRetry-After: 60\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        };
        let mut detail = w.cursor("me", "HN1", "b", true, true).unwrap();
        detail.request(6).unwrap();
        assert!(manual.try_recv().is_err());
        let mut full = w.cursor("me", "HN1", "a", true, true).unwrap();
        full.request(7).unwrap();
        reply(open.remove(&'b').unwrap(), 429);
        assert_eq!(rx.recv_timeout(wait)?, 2);
        assert_eq!(b.poll().unwrap().1.unwrap_err(), Error::RateLimited);
        assert_eq!(detail.poll().unwrap().1.unwrap_err(), Error::RateLimited);
        assert_eq!(d.request(4), Err(Error::RateLimited));
        assert!(a.poll().is_none());
        drop(c);
        reply(open.remove(&'c').unwrap(), 200);
        let mut stream = open.remove(&'a').unwrap();
        let games: Vec<_> = (1..=50)
            .map(|id| {
                serde_json::json!({
                    "gameId": id, "participants": [
                        {"puuid":"a","riotIdGameName":"Player"},
                        {"puuid":"other","riotIdGameName":"Other"}
                    ]
                })
            })
            .collect();
        let body = serde_json::json!({"games":games,"hasMore":true}).to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
        assert_eq!(rx.recv_timeout(wait)?, 1);
        let summary = a.poll().unwrap().1.unwrap();
        assert_eq!(summary.records[0].participants.len(), 1);
        assert_eq!(summary.records[0].participants[0].puuid, "a");
        assert_eq!(summary.records.len(), 50);
        let detail = full.poll().unwrap().1.unwrap();
        assert_eq!(detail.records[0].participants.len(), 2);
        assert_eq!(
            (detail.records.len(), detail.next_offset, detail.end),
            (20, 20, false)
        );
        assert!(!w.state.lock().unwrap().flights.contains_key("a"));
        w.state.lock().unwrap().summary_retry = Some(std::time::Instant::now());
        let mut page = w.older_history("me", "HN1", "me").unwrap();
        page.request(22).unwrap();
        assert!(w.recent_ready());
        let done = tx.clone();
        a.request_recent(1, move || {
            let _ = done.send(21);
        })
        .unwrap();
        let next = streams.recv_timeout(wait)?;
        let mut line = String::new();
        BufReader::new(&next).read_line(&mut line)?;
        assert!(line.contains("/a/SUMMARY?startIndex=50&count=1 "));
        reply(next, 200);
        assert_eq!(rx.recv_timeout(wait)?, 21);
        assert!(a.poll().unwrap().1.unwrap().end);
        assert!(matches!(manual.try_recv(), Ok(Work::Page(_))));
        w.state.lock().unwrap().paging -= 1;
        submit(&mut d, 4);
        let (id, stream) = accept();
        assert_eq!(id, 'd');
        reply(stream, 403);
        assert_eq!(rx.recv_timeout(wait)?, 4);
        assert_eq!(d.poll().unwrap().1.unwrap_err(), Error::Refused);
        assert!(w.state.lock().unwrap().denied.contains("d"));
        for (i, other) in others.iter_mut().enumerate() {
            reply(open.remove(&char::from(b'e' + i as u8)).unwrap(), 200);
            assert_eq!(rx.recv_timeout(wait)?, 10 + i as u64);
            other.poll().unwrap().1.unwrap();
        }
        drop(db);
        let _ = std::fs::remove_file(path);
        Ok(())
    }
    use super::*;
    fn bind_live(st: &mut history::State) {
        let client = LcuClient::new(config("1", "synthetic", "HN1").unwrap()).unwrap();
        let game = parse_sgp_match_json(
            "HN1",
            br#"{"gameId":1,"participants":[{"puuid":"p","riotIdGameName":"Player"}]}"#,
        )
        .unwrap();
        st.privacy.bind(&client);
        st.privacy.roster(&game);
        st.privacy.seed_public("p");
    }
    pub(crate) fn fixture() -> (BridgeWorker, mpsc::Receiver<Work>) {
        let (tx, rx) = mpsc::sync_channel(2);
        let mut commands = CommandSender::channel().0;
        commands.pages = Some(Arc::new(tx));
        let state = history::Shared::default();
        state.lock().unwrap().owner = Some(("me".into(), "HN1".into()));
        state.lock().unwrap().scope = Some((
            "me".into(),
            "HN1".into(),
            1,
            vec!["p".into(), String::new()],
        ));
        bind_live(&mut state.lock().unwrap());
        (
            BridgeWorker {
                commands,
                state,
                control: Arc::new(std::sync::Mutex::new(Control::new(None))),
                events: mpsc::channel().1,
            },
            rx,
        )
    }
    #[test]
    fn recent_missing_session_retries_once_per_revision() {
        let (w, rx) = fixture();
        let mut cursor = w.cursor("me", "HN1", "p", true, false).unwrap();
        let missing = |cursor: &mut Cursor| {
            cursor.request_recent(10, || {}).unwrap();
            assert!(!cursor.retryable());
            let Work::Page(req) = rx.try_recv().unwrap() else { panic!() };
            req.finish(Err(Error::SessionMissing), &w.state);
            assert!(matches!(cursor.poll(), Some((_, Err(Error::SessionMissing)))));
        };
        missing(&mut cursor);
        assert!(cursor.retryable() && !cursor.session_updated());
        w.state.lock().unwrap().session_revision += 1;
        assert!(cursor.retryable() && cursor.session_updated());
        missing(&mut cursor);
        assert!(cursor.retryable() && !cursor.session_updated());
        w.state.lock().unwrap().session_revision += 1;
        cursor.offset = 10;
        assert!(cursor.session_updated() && !cursor.retryable());
    }

    #[test]
    fn history_access_is_scoped_and_temporary() {
        for (code, expiry, expected) in [
            (401, now() + 30000, false),
            (403, now() - 1, false),
            (403, now() + 30000, true),
        ] {
            let (w, _rx) = fixture();
            bind_live(&mut w.state.lock().unwrap());
            let cursor = w.older_history("me", "HN1", "p").unwrap();
            let badge = || w.history_restricted("me", "HN1", "p", "Player");
            assert!(!badge());
            cursor.target.deny(&w.state, code, expiry);
            assert_eq!(badge(), expected);
            assert!(matches!(
                w.older_history("me", "HN1", "p"),
                Err(e) if e == if code==401 {Error::LoginExpired}else{Error::Refused}
            ));
            for (a, r, p, n) in [
                ("other", "HN1", "p", "Player"),
                ("me", "HN2", "p", "Player"),
                ("me", "HN1", "q", "Player"),
                ("me", "HN1", "", "Player"),
                ("me", "HN1", "p", "匿名"),
            ] {
                assert!(!w.history_restricted(a, r, p, n));
            }
            {
                let mut st = w.state.lock().unwrap();
                let scope = st.scope.clone();
                let owner = st.owner.take();
                st.reset();
                st.owner = owner;
                st.scope = scope;
                bind_live(&mut st);
            }
            cursor.target.deny(&w.state, 403, now() + 30000);
            assert!(!badge());
            assert!(w.older_history("me", "HN1", "p").is_ok());
        }
    }
    #[test]
    fn summary_http_failures() -> Result<()> {
        use std::io::{Read, Write};
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()?;
        for code in [401, 403, 404, 429, 503] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            let url = format!("http://{}/SUMMARY", listener.local_addr()?);
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0; 1024];
                assert!(stream.read(&mut buf).unwrap() > 0);
                write!(
                    stream,
                    "HTTP/1.1 {code} Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            });
            let err = client.get(url).send()?.error_for_status().unwrap_err();
            server.join().unwrap();
            let (w, _rx) = fixture();
            bind_live(&mut w.state.lock().unwrap());
            let cursor = w.older_history("me", "HN1", "p").unwrap();
            assert_eq!(w.state.lock().unwrap().throttle(&err), code == 429);
            if code == 429 {
                assert!(w.history_cooling_down());
                let mut owner = w.older_history("me", "HN1", "me").unwrap();
                assert_eq!(owner.request(1), Err(Error::RateLimited));
                let mut member = w.older_history("me", "HN1", "p").unwrap();
                for _ in 0..20 {
                    assert_eq!(member.request(2), Err(Error::RateLimited));
                }
                assert!(_rx.try_recv().is_err());
                w.state.lock().unwrap().summary_retry = Some(std::time::Instant::now());
                assert!(!w.history_cooling_down());
                member.request(3).unwrap();
                assert!(matches!(_rx.try_recv(), Ok(Work::Page(_))));
            }
            if let Some(status) = history::denial(&err) {
                cursor.target.deny(&w.state, status, now() + 30000);
            }
            assert_eq!(
                w.history_restricted("me", "HN1", "p", "Player"),
                code == 403
            );
            assert_eq!(
                w.state.lock().unwrap().denied.contains("p"),
                matches!(code, 401 | 403)
            );
        }
        Ok(())
    }
    fn reply(
        worker: &BridgeWorker,
        rx: &mpsc::Receiver<Work>,
        offset: usize,
        ids: std::ops::Range<i64>,
        total_count: Option<usize>,
    ) {
        let Work::Page(req) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(
            params(req.offset, SIZE),
            [("startIndex", offset), ("count", 20)]
        );
        let rows = ids
            .map(|id| {
                serde_json::value::to_raw_value(
                    &serde_json::json!({"gameId":id,"participants":[{"puuid":req.target.player}]}),
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        worker.state.lock().unwrap().paging -= 1;
        req.tx
            .send(
                req.decode(
                    &rows,
                    false,
                    PageMeta {
                        total_count,
                        ..Default::default()
                    }
                    .ended(offset, rows.len()),
                ),
            )
            .unwrap();
    }
    #[test]
    fn recent_wakes_with_result_and_next_slot_ready_without_timer() {
        let (w, rx) = fixture();
        let mut c = w.cursor("me", "HN1", "p", true, false).unwrap();
        let state = w.state.clone();
        let (tx, woke) = mpsc::channel();
        c.request_with_wake(0, move || {
            tx.send(state.try_lock().unwrap().paging).unwrap();
        })
        .unwrap();
        let Work::Page(req) = rx.try_recv().unwrap() else {
            panic!()
        };
        let mut next = w.cursor("me", "HN1", "q", true, false).unwrap();
        assert_eq!(next.request(0), Err(Error::Busy));
        req.run(&mut Storage::open(":memory:").unwrap(), &w.state);
        assert_eq!(woke.try_recv().unwrap(), 0);
        assert!(c.poll().is_some());
        assert!(w.recent_ready());
        next.request(0).unwrap();
    }

    #[test]
    fn refresh_bridges_all_new_pages() {
        for ended in [false, true] {
            for added in [0usize, 1, 20, 21, 41] {
                let (w, rx) = fixture();
                let mut c = w.older_history("me", "HN1", "p").unwrap();
                c.seen.extend(21..=60);
                c.offset = 40;
                c.end = ended;
                c.refresh_with_wake(13, || {}).unwrap();
                for start in (0..=added).step_by(20) {
                    let high = (60 + added - start) as i64;
                    reply(&w, &rx, start, high-19..high+1, None);
                    if start + 20 <= added {
                        assert!(c.poll().is_none());
                    }
                }
                let page = c.poll().unwrap().1.unwrap();
                assert_eq!((page.records.len(), page.next_offset, page.end), (added, 40+added, ended));
                assert!((21..=60+added as i64).all(|id| c.seen.contains(&id)));
                if !ended {
                    c.request(14).unwrap();
                    reply(&w, &rx, 40+added, 1..21, Some(60+added));
                    assert_eq!(c.poll().unwrap().1.unwrap().records.len(), 20);
                }
            }
        }
    }
    #[test]
    fn gap_retry_and_scope_loss() {
        for case in 0..3 {
            let (w, rx) = fixture();
            let mut c = w.older_history("me", "HN1", "p").unwrap();
            c.seen.extend(1..=40);
            c.offset = 40;
            c.end = true;
            c.refresh_with_wake(13, || {}).unwrap();
            reply(&w, &rx, 0, 42..62, None);
            assert!(c.poll().is_none());
            if case == 0 {
                let Work::Page(req) = rx.try_recv().unwrap() else { panic!() };
                w.state.lock().unwrap().summary_retry = Some(std::time::Instant::now()+std::time::Duration::from_secs(60));
                req.finish(Err(Error::RateLimited), &w.state);
                assert_eq!(c.poll().unwrap().1.unwrap_err(), Error::RateLimited);
                assert_eq!(c.refresh_with_wake(14, || {}), Err(Error::RateLimited));
                assert_eq!((c.offset, c.seen.len()), (40, 40));
                w.state.lock().unwrap().summary_retry = None;
                c.refresh_with_wake(15, || {}).unwrap();
                reply(&w, &rx, 20, 22..42, None);
                assert_eq!(c.poll().unwrap().1.unwrap().records.len(), 21);
                assert_eq!((c.offset, c.seen.len()), (61, 61));
            } else {
                w.state.lock().unwrap().owner = (case == 1).then(|| ("other".into(), "HN1".into()));
                reply(&w, &rx, 20, 22..42, None);
                assert!(c.poll().unwrap().1.is_err());
                assert_eq!((c.offset, c.seen.len()), (40, 40));
            }
        }
    }
    #[test]
    fn offsets_and_overlap() {
        let (w, rx) = fixture();
        let mut c = w.older_history("me", "HN1", "p").unwrap();
        c.request(10).unwrap();
        assert_eq!(c.request(11), Err(Error::Busy));
        let mut other = w.older_history("me", "HN1", "me").unwrap();
        other.request(12).unwrap();
        reply(&w, &rx, 0, 1..21, None);
        assert!(!w.recent_ready());
        reply(&w, &rx, 0, 1..3, None);
        let (id, page) = other.poll().unwrap();
        assert_eq!(id, 12);
        assert_eq!(page.unwrap().next_offset, 2);
        assert!(w.recent_ready());
        let (id, result) = c.poll().unwrap();
        assert_eq!(id, 10);
        assert!(!result.unwrap().end);
        c.request(11).unwrap();
        reply(&w, &rx, 20, 20..23, Some(23));
        let page = c.poll().unwrap().1.unwrap();
        assert_eq!(
            (page.records.len(), page.next_offset, page.end),
            (2, 23, true)
        );
        assert_eq!(c.request(12), Err(Error::End));
        for added in [2, 0] {
            c.refresh_with_wake(13, || {}).unwrap();
            reply(&w, &rx, 0, 5..25, None);
            let page = c.poll().unwrap().1.unwrap();
            assert!(c.last_refreshed() && page.end);
            assert_eq!((page.records.len(), page.next_offset, c.seen.len()), (added, 25, 24));
            assert_eq!(c.batches.len(), 2);
        }
    }
    #[test]
    fn selected_alias_requires_matching_session_and_owner() -> Result<()> {
        let (w, rx) = fixture();
        let mut m = parse_sgp_match_json(
            "Tencent-HN1",
            br#"{"gameId":1,"participants":[{"puuid":"p","riotIdGameName":"Player"}]}"#,
        )?;
        m.participants[0].platform_id = "cn_hn1".into();
        let mut c = w.selected_history("me", &m, "p").unwrap();
        c.request(1).unwrap();
        let Work::Page(req) = rx.try_recv()? else {
            panic!()
        };
        for platform in ["CN-HN1", "TENCENT", "CN-HN2", "fake-HN1", "UNKNOWN"] {
            let db = Storage::open(":memory:")?;
            db.save_session_cache(&SessionCache {
                puuid: "me".into(),
                platform_id: platform.into(),
                sgp_token: "synthetic".into(),
                expires_at: now() + 60000,
                updated_at: now(),
            })?;
            assert_eq!(req.session(&db, &w.state).is_ok(), platform == "CN-HN1");
            if platform == "CN-HN1" {
                let (mut fresh, _) = req.session(&db, &w.state).unwrap();
                fresh.expires_at += 60000;
                fresh.sgp_token = "renewed".into();
                db.save_session_cache(&fresh)?;
                assert_eq!(req.session(&db, &w.state).unwrap().0.expires_at, fresh.expires_at);
            }
        }
        w.state.lock().unwrap().owner = Some(("me".into(), "HN2".into()));
        assert!(!c.valid());
        Ok(())
    }
    #[test]
    fn rejects_unknown_and_stale() {
        let (w, rx) = fixture();
        for (owner, region, p, e) in [
            ("me", "HN2", "p", Error::CrossRegion),
            ("me", "HN1", "hidden", Error::Forbidden),
            ("me", "HN1", "", Error::Forbidden),
            ("other", "HN1", "p", Error::Stale),
        ] {
            assert_eq!(w.older_history(owner, region, p).err(), Some(e));
        }
        let mut c = w.older_history("me", "HN1", "p").unwrap();
        c.request(3).unwrap();
        reply(&w, &rx, 0, 1..3, None);
        w.state.lock().unwrap().owner = Some(("other".into(), "HN1".into()));
        assert_eq!(c.poll().unwrap().1.err(), Some(Error::Stale));
        assert!(!c.valid());
    }
    #[test]
    fn stopped_worker_rejects_settings_without_leaving_history_pending() {
        let (mut w, _) = fixture();
        let (commands, rx) = CommandSender::channel();
        w.commands = commands;
        drop(rx);
        let before = AutomationConfig::default();
        let next = AutomationConfig { history: true, ..before.clone() };
        assert!(w.configure_history(&before, next).is_err());
        assert!(w.recent_ready());
    }
    #[test]
    fn recent_enable_waits_for_reset_and_rebind() {
        let (mut w, _) = fixture();
        let (commands, rx) = CommandSender::channel();
        w.commands = commands;
        let mut cfg = AutomationConfig::default();
        cfg.history = false;
        let mut next = cfg.clone();
        next.history = true;
        assert!(w.recent_ready());
        w.configure_history(&cfg, next).unwrap();
        assert!(!w.recent_ready());
        assert!(matches!(rx.try_recv(), Ok((_, Command::Configure(_)))));
        {
            let mut st = w.state.lock().unwrap();
            st.deny("blocked", 403, now() + 60000);
            st.deny("expired", 401, now() + 60000);
            st.summary_retry = Some(std::time::Instant::now() + Duration::from_secs(60));
            st.reset();
            assert!(st.denied.contains("blocked") && st.expired.contains("expired"));
        }
        assert!(!w.recent_ready());
        bind_live(&mut w.state.lock().unwrap());
        assert!(w.recent_ready() && w.history_cooling_down());
    }
    #[test]
    fn completed_recent_rechecks_access_on_phase_change() {
        let (w, rx) = fixture();
        let mut c = w.cursor("me", "HN1", "p", true, false).unwrap();
        c.request(0).unwrap();
        assert!(!c.resume_recent());
        let Work::Page(req) = rx.try_recv().unwrap() else {
            panic!()
        };
        let row = serde_json::value::to_raw_value(&serde_json::json!({
            "gameId": 3, "participants": [{"puuid": "p", "riotIdGameName": "Player"}]
        }))
        .unwrap();
        req.tx.send(req.decode(&[row], false, true)).unwrap();
        c.poll().unwrap().1.unwrap();
        let reset = || {
            let mut state = w.state.lock().unwrap();
            state.reset();
            bind_live(&mut state);
        };
        reset();
        assert!(!c.valid());
        assert!(c.resume_recent() && c.valid());
        reset();
        w.state.lock().unwrap().denied.insert("p".into());
        assert!(!c.resume_recent());
        {
            let mut state = w.state.lock().unwrap();
            state.owner = None;
            state.reset();
            state.owner = Some(("me".into(), "HN1".into()));
            bind_live(&mut state);
        }
        assert!(!c.resume_recent());
    }
    #[test]
    fn recent_only_requeues_unsent_same_connection() {
        let (w, rx) = fixture();
        let mut c = w.cursor("me", "HN1", "p", true, false).unwrap();
        c.request(0).unwrap();
        let Work::Page(r) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert!(!c.can_requeue());
        w.state.lock().unwrap().reset();
        assert_eq!(c.poll().unwrap().1.unwrap_err(), Error::Stale);
        assert!(c.can_requeue());
        r.target.dispatched.store(true, Ordering::Release);
        assert!(!c.can_requeue());
        let (w, _) = fixture();
        let c = w.cursor("me", "HN1", "p", true, false).unwrap();
        {
            let mut st = w.state.lock().unwrap();
            st.owner = None;
            st.reset();
            st.owner = Some(("me".into(), "HN1".into()));
        }
        assert!(!c.can_requeue());
    }
    #[test]
    fn rebind_discards_pending_page() {
        let (w, rx) = fixture();
        let mut c = w.older_history("me", "HN1", "p").unwrap();
        c.request(1).unwrap();
        reply(&w, &rx, 0, 1..3, None);
        bind_live(&mut w.state.lock().unwrap());
        assert_eq!(c.poll().unwrap().1.err(), Some(Error::Stale));
        c.target.deny(&w.state, 403, now() + 30000);
        assert!(w.older_history("me", "HN1", "p").is_ok());
    }
    #[test]
    fn repeated_and_empty() {
        let (w, rx) = fixture();
        let mut c = w.older_history("me", "HN1", "p").unwrap();
        for i in 0..2 {
            c.request(i).unwrap();
            reply(&w, &rx, i as usize * 20, 1..21, None);
            let r = c.poll().unwrap().1;
            if i == 1 {
                assert_eq!(r.err(), Some(Error::Repeated))
            } else {
                r.unwrap();
            }
        }
        assert_eq!(c.request(3), Err(Error::Repeated));
        let mut c = w.older_history("me", "HN1", "p").unwrap();
        c.request(4).unwrap();
        reply(&w, &rx, 0, 1..1, None);
        assert!(c.poll().unwrap().1.unwrap().end);
        w.state.lock().unwrap().reset();
        assert_eq!(c.request(5), Err(Error::Stale));
    }

    #[test]
    fn selected_survives_badge_ttl() {
        let (w, _rx) = fixture();
        let m = parse_sgp_match_json(
            "HN1",
            br#"{"gameId":1,"participants":[{"puuid":"p","riotIdGameName":"Player"}]}"#,
        )
        .unwrap();
        let mut c = w.selected_history("me", &m, "p").unwrap();
        c.target.started -= Duration::from_secs(61);
        assert!(c.valid());
        w.state.lock().unwrap().reset();
        assert!(!c.valid());
    }
    #[test]
    fn expired_self_session() -> Result<()> {
        let (w, rx) = fixture();
        let mut cursor = w.older_history("me", "HN1", "me").unwrap();
        let mut db = Storage::open(":memory:")?;
        db.save_session_cache(&SessionCache {
            puuid: "me".into(),
            platform_id: "HN1".into(),
            sgp_token: "synthetic".into(),
            expires_at: now() - 1,
            updated_at: now(),
        })?;
        cursor.request(7).unwrap();
        let Work::Page(req) = rx.try_recv().unwrap() else {
            panic!()
        };
        req.run(&mut db, &w.state);
        assert_eq!(cursor.poll().unwrap().1.err(), Some(Error::SessionMissing));
        assert!(w.state.lock().unwrap().denied.is_empty());
        Ok(())
    }
    #[test]
    fn permission_and_malformed() -> Result<()> {
        let (w, rx) = fixture();
        let mut c = w.older_history("me", "HN1", "p").unwrap();
        c.request(1).unwrap();
        let Work::Page(req) = rx.try_recv().unwrap() else {
            panic!()
        };
        let db = Storage::open(":memory:")?;
        let mut cfg = AutomationConfig {
            history: false,
            ..Default::default()
        };
        cfg.save(&db)?;
        assert_eq!(req.session(&db, &w.state).err(), Some(Error::Forbidden));
        cfg.history = true;
        cfg.save(&db)?;
        assert_eq!(
            req.session(&db, &w.state).err(),
            Some(Error::SessionMissing)
        );
        let alias = serde_json::json!({"platformId":"Tencent_HN1","gameId":2,"participants":[{"puuid":"p"}]});
        assert_eq!(
            req.decode(&[serde_json::value::to_raw_value(&alias)?], false, false)
                .unwrap()
                .records
                .len(),
            1
        );
        let mixed = serde_json::json!([alias, {"gameId":"bad"}, {"gameId":"3","participants":[{},{"puuid":"p"}]}]);
        let raw: Vec<Raw> = serde_json::from_value(mixed)?;
        let (page, accepted) = req.decode_with_raw(&raw, false, false).unwrap();
        assert_eq!(accepted[1].get(), raw[2].get());
        assert_eq!(page.records.len(), 2);
        assert_eq!(page.next_offset, req.offset + 3);
        let mut mixed: Vec<Raw> = (0..24).map(|i| serde_json::value::to_raw_value(
            &serde_json::json!({"gameId": i+1,"participants":[{"puuid":"p"}]})
        )).collect::<serde_json::Result<_>>()?;
        mixed.push(mixed[0].clone());
        mixed.push(serde_json::value::to_raw_value(&serde_json::json!(
            {"platformId":"CN_HN2","gameId":88,"participants":[{"puuid":"p"}]}
        ))?);
        let (page, accepted) = req.decode_with_raw(&mixed, false, false).unwrap();
        assert_eq!((page.records.len(), accepted.len(), page.next_offset), (24,24,req.offset + 26));
        assert!(page.records.iter().all(|m| m.game_id != 88));
        Ok(())
    }
}

#[test]
fn summary_keeps_only_requested_result() {
    let raw=br#"{"json":{"gameId":5,"participants":[{"puuid":"p","teamId":100,"gameEndedInEarlySurrender":true,"win":true},{"puuid":"other","win":false}]}}"#;
    let mut results = core_model::Details::new();
    let m = checked_rows_with_results("HN1", "p", raw, true, Some(&mut results)).unwrap();
    assert_eq!(m.winning_team_id, 0);
    assert_eq!(results.len(), 1);
    assert_eq!(results["p"][core_model::MATCH_RESULT], 3.);
}

// Only seat identity and team survive from a third party's summary.
pub(super) fn live_evidence(record: &MatchRecord, raw: &[u8], state: &history::State) -> Option<MatchRecord> {
    let (_, live, _) = state.roster_view.as_ref()?;
    if !history::matches_queue(state.live_queue(), record.queue_id) {
        return None;
    }
    let data: Value = serde_json::from_slice(raw).ok()?;
    let info = data.get("json").or_else(|| data.get("info")).unwrap_or(&data);
    let mut sample = MatchRecord {
        platform_id: record.platform_id.clone(), game_id: record.game_id,
        game_creation: record.game_creation, queue_id: record.queue_id, ..Default::default()
    };
    for p in info["participants"].as_array()? {
        let Some(uid) = p["puuid"].as_str() else { continue };
        if !live.participants.iter().any(|r| r.puuid == uid)
            || state.denied.contains(uid) || state.privacy.identity_stopped(uid)
            || !roster::ordinary_id(uid) || !roster::consistent_ids(p, uid)
            || !profile_source::local_region(p, &live.platform_id) || !player_search::disclosed(p)
        { continue; }
        let Some(team_id) = pick::team_key(p).filter(|v| *v > 0) else { continue };
        sample.participants.push(ParticipantRecord {
            puuid: uid.into(), team_id, game_id: record.game_id, ..Default::default()
        });
    }
    (sample.participants.len() >= 2).then_some(sample)
}

#[test]
fn third_player_proves_both_teams_and_mode_change_revokes_page() {
    let mut state = history::State::default();
    let mut live = MatchRecord { game_id:99,platform_id:"HN1".into(),..Default::default() };
    for uid in ["a","b","c","d"] {
        live.participants.push(ParticipantRecord{puuid:uid.into(),..Default::default()});
    }
    state.publish_roster(&live,vec![]);
    let raw=br#"{"gameId":17,"participants":[{"puuid":"a","teamId":100},{"puuid":"b","teamId":100},{"puuid":"c","teamId":200},{"puuid":"d","teamId":200},{"puuid":"other","teamId":200}]}"#;
    let record=checked_rows("HN1","c",raw,true).unwrap();
    live.queue_id = 2400;
    state.publish_roster(&live, vec![]);
    assert_eq!(record.queue_id, 0);
    assert!(live_evidence(&record,raw,&state).is_none());
    state.change_mode(true, true);
    let sample=live_evidence(&record,raw,&state).unwrap();
    assert_eq!(sample.participants.iter().map(|p| (p.puuid.as_str(),p.team_id)).collect::<Vec<_>>(),[("a",100),("b",100),("c",200),("d",200)]);
    Arc::make_mut(&mut state.evidence).push(("c".into(),sample));
    state.fetches.entry(("c".into(),None)).or_default().start();
    let prior=state.generation;
    state.change_mode(false, true);
    assert!(state.generation!=prior && state.fetches.is_empty() && state.evidence.is_empty() && state.roster_view.is_some());
}
