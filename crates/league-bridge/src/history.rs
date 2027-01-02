use super::*;
use std::sync::{Arc, Mutex};

#[derive(Debug)]
pub(super) struct RetryAt(pub std::time::Instant);
impl std::fmt::Display for RetryAt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("history rate limited")
    }
}
impl std::error::Error for RetryAt {}
pub(super) fn retry_at(response: &reqwest::blocking::Response) -> std::time::Instant {
    let value = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok());
    std::time::Instant::now() + retry_delay(value)
}
fn retry_delay(value: Option<&str>) -> Duration {
    let seconds = value
        .and_then(|v| {
            v.parse::<u64>().ok().or_else(|| {
                let date = chrono::DateTime::parse_from_rfc2822(v).ok()?;
                Some((date.timestamp() - chrono::Utc::now().timestamp()).max(0) as u64)
            })
        })
        .unwrap_or(5);
    let delay = Duration::from_secs(seconds);
    if std::time::Instant::now().checked_add(delay).is_none() {
        return Duration::from_secs(5);
    }
    delay
}

#[test]
fn retry_limits() {
    for (value, seconds) in [
        ("18446744073709551615", 5),
        ("18446744073709551616", 5),
        ("999999", 999999),
        ("600", 600),
    ] {
        assert_eq!(retry_delay(Some(value)), Duration::from_secs(seconds));
    }
}

fn remaining(end: Option<std::time::Instant>) -> u64 {
    let left = end
        .map(|t| t.saturating_duration_since(std::time::Instant::now()))
        .unwrap_or_default();
    left.as_secs() + u64::from(left.subsec_nanos() != 0)
}

impl BridgeWorker {
    pub fn history_cooldown_secs(&self) -> u64 {
        remaining(self.state.lock().unwrap().retry_deadline())
    }
    pub fn search_cooldown_secs(&self) -> u64 {
        let st = self.state.lock().unwrap();
        remaining(st.search.retry)
    }
}

// Serialize a settings commit with the last permission check and one match transaction.
pub(super) static COMMIT: Mutex<()> = Mutex::new(());
#[derive(Default)]
pub(super) struct State {
    pub gsm: recovery::Gsm,
    pub own_sync: Option<u64>,
    pub pipeline: Option<(SessionCache, AutomationConfig, Arc<std::sync::atomic::AtomicBool>)>,
    pub draft_issue: Option<String>,
    pub prefer_sgp: bool,
    pub all_modes: bool,
    pub evidence: Arc<Vec<(String, MatchRecord)>>,
    pub fetches: std::collections::HashMap<(String, Option<std::time::Instant>), Fetch>,
    pub sgp_until: i64,
    // Never published directly. Only a newly authorized live job may consume these rows.
    lobby_pages: std::collections::HashMap<String, LobbyPage>,
    pub privacy: privacy::Cache,
    pub live_ready: Option<Box<dyn FnOnce() + Send>>,
    pub profile_pending: bool,
    pub profile_tx: std::sync::Weak<mpsc::Sender<(u64, Command)>>,
    pub panel: game_roster::Panel,
    pub search: player_search::Gate,
    pub connection: u64,
    pub denied: std::collections::HashSet<String>,
    pub expired: std::collections::HashSet<String>,
    sources: std::collections::HashMap<String, Option<std::time::Instant>>,
    restricted_until: std::collections::HashMap<String, i64>,
    pub rank_denied: std::collections::HashSet<String>,
    pub timeline: timeline::Gate,
    pub paging: usize,
    pub recent: Option<older::Recent>,
    pub flights: std::collections::HashMap<String, older::Flight>,
    pub loading: std::collections::HashSet<String>,
    pub enabling: bool,
    pub history_paused: bool,
    pub session_revision: u64,
    pub summary_retry: Option<std::time::Instant>,
    // One projection per generation. Reset revokes all issued leases, including frame zero.
    pub(super) pick_frame: Arc<AtomicU64>,
    pub generation: u64,
    pub owner: Option<(String, String)>,
    pub games: Arc<Vec<Arc<(MatchRecord, Details)>>>,
    pub scope: Option<(String, String, i64, Vec<String>)>,
    pub roster_view: Option<(u64, MatchRecord, Vec<LiveSeat>)>,
    pub locked: bool,
    pub disabled: bool,
    pub error: Option<(&'static str, i64)>,
}
struct LobbyPage {
    games: Arc<Vec<Arc<(MatchRecord, Details)>>>,
    connection: u64,
    owner: String,
    region: String,
    updated: i64,
    expires: i64,
    count: usize,
    issued: std::time::Instant,
}
#[derive(Default)]
pub(super) struct Fetch {
    pub status: Option<PlayerFetchStatus>,
    failures: u8,
    retry_at: Option<i64>,
}
impl Fetch {
    pub fn due(&self, t: i64) -> bool {
        self.status.is_none() || self.retry_at.is_some_and(|at| t >= at)
    }
    pub fn start(&mut self) {
        self.retry_at = None;
        self.status = Some(PlayerFetchStatus::Loading);
    }
    pub fn finish(&mut self, success: bool, t: i64) {
        self.status = Some(if success {
            PlayerFetchStatus::Ready
        } else {
            self.failures += 1;
            if self.failures <= 3 {
                self.retry_at = Some(t + [1000, 3000, 5000][self.failures as usize - 1]);
                PlayerFetchStatus::Retrying
            } else {
                PlayerFetchStatus::Failed
            }
        });
    }
}
pub(super) type Shared = Arc<Mutex<State>>;
impl State {
    pub(super) fn publish_roster(&mut self, game: &MatchRecord, seats: Vec<LiveSeat>) -> u64 {
        // Independent of history generation. Never reuse a frame across worker restarts.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if let Some((frame, previous, view)) = &self.roster_view
            && previous == game
            && *view == seats
        {
            return *frame;
        }
        let frame = NEXT.fetch_add(1, Ordering::Relaxed);
        self.panel.clear();
        self.pick_frame.store(frame, Ordering::Release);
        self.roster_view = Some((frame, game.clone(), seats));
        frame
    }

    // Retain the last verified roster during loading, but invalidate pick actions.
    // live_tick resets this generation before merging a different game.
    pub(super) fn handoff(&mut self, last: &str, phase: &str, id: &str, region: &str) -> bool {
        if !matches!(
            (last, phase),
            ("ChampSelect", "GameStart" | "InProgress") | ("GameStart", "InProgress")
        ) || !self
            .scope
            .as_ref()
            .is_some_and(|(o, r, g, _)| o == id && core_model::same_platform(r, &region) && *g > 0)
        {
            return false;
        }
        if last == "ChampSelect"
            && let Some((_, game, seats)) = &self.roster_view
        {
            self.privacy.remember_allies(game, seats, id);
        }
        self.pick_frame.store(u64::MAX, Ordering::Release);
        self.pick_frame = Default::default();
        self.panel.clear();
        self.locked = false;
        self.disabled = false;
        true
    }

    pub fn reset(&mut self) {
        self.reset_roster(false);
    }
    pub(super) fn reset_roster(&mut self, keep_lobby: bool) {
        if !keep_lobby || self.history_paused || self.owner.is_none() {
            self.lobby_pages.clear();
        }
        self.pick_frame.store(u64::MAX, Ordering::Release);
        self.pick_frame = Default::default();
        if self.owner.is_none() {
            self.own_sync = None;
            self.connection += 1;
            self.search.clear_cards();
            self.sgp_until = 0;
            self.privacy.disconnect();
            self.denied.clear();
            self.expired.clear();
            self.rank_denied.clear();
        }
        self.timeline.reset(self.owner.is_none());
        self.privacy.invalidate();
        self.restricted_until.clear();
        self.enabling = false;
        self.gsm = Default::default();
        self.generation += 1;
        self.fetches.clear();
        self.profile_pending = false;
        self.sources.clear();
        self.games = Default::default();
        self.evidence = Default::default();
        self.pipeline = None;
        self.scope = None;
        self.panel.clear();
        self.roster_view = None;
        self.locked = false;
        self.disabled = false;
    }
    // The connection-level stop list outlives the short-lived UI indication.
    pub(super) fn deny(&mut self, player: &str, status: u16, expires: i64) {
        self.lobby_pages.remove(player);
        self.denied.insert(player.to_owned());
        if status == 401 {
            self.expired.insert(player.into());
        }
        let t = now();
        if status == 403
            && expires > t
            && self
                .scope
                .as_ref()
                .is_some_and(|(_, _, _, ids)| ids.iter().any(|id| id == player))
        {
            self.restricted_until
                .insert(player.to_owned(), expires.min(t + 60_000));
        }
    }
    pub(super) fn live_queue(&self) -> Option<i64> {
        self.roster_view.as_ref().map(|(_,m,_)| m.queue_id).filter(|q| !self.all_modes && *q > 0)
    }
    pub fn change_mode(&mut self, all: bool, prefer_sgp: bool) {
        self.prefer_sgp = prefer_sgp;
        self.all_modes = all;
        self.generation += 1;
        self.lobby_pages.clear();
        self.games = Default::default();
        self.evidence = Default::default();
        self.sources.clear();
        self.fetches.clear();
        self.profile_pending = false;
    }
    pub fn prune_games(&mut self) {
        self.fetches
            .retain(|(id, lease), _| lease.is_none() || self.privacy.history_lease(id) == *lease);
        let before = self.sources.len();
        self.sources.retain(|id, lease| {
            !self.denied.contains(id)
                && match lease {
                    Some(start) => self.privacy.history_lease(id) == Some(*start),
                    None => self.owner.as_ref().is_some_and(|(o, _)| o == id),
                }
        });
        if before != self.sources.len() {
            Arc::make_mut(&mut self.evidence).retain(|(uid, _)| self.sources.contains_key(uid));
            Arc::make_mut(&mut self.games).retain_mut(|entry| {
                let (game, stats) = Arc::make_mut(entry);
                game.participants
                    .retain(|p| self.sources.contains_key(&p.puuid));
                stats.retain(|id, _| self.sources.contains_key(id));
                !game.participants.is_empty()
            });
        }
    }
    fn retry_deadline(&self) -> Option<std::time::Instant> {
        self.summary_retry
    }
    pub fn live_cooling_down(&self) -> bool {
        self.cooling_down() && (self.privacy.current().is_none()
            || self.search.retry.is_some_and(|t| t > std::time::Instant::now()))
    }
    pub fn cooling_down(&self) -> bool {
        self.retry_deadline()
            .is_some_and(|end| end > std::time::Instant::now())
    }
    pub fn throttle(&mut self, error: &(dyn std::error::Error + 'static)) -> bool {
        if let Some(RetryAt(end)) = error.downcast_ref::<RetryAt>() {
            self.summary_retry = self.summary_retry.max(Some(*end));
            return true;
        }
        if error
            .downcast_ref::<reqwest::Error>()
            .and_then(|e| e.status())
            .is_some_and(|s| s.as_u16() == 429)
        {
            self.summary_retry = self
                .summary_retry
                .max(Some(std::time::Instant::now() + Duration::from_secs(5)));
            return true;
        }
        false
    }
    pub fn warn(&mut self, msg: &'static str) {
        self.error = Some((msg, now()));
    }
}
impl BridgeWorker {
    /// A recent SUMMARY request was forbidden in this live scope. This says
    /// nothing about the player's privacy settings. False means unknown.
    pub fn history_restricted(
        &self,
        account: &str,
        platform: &str,
        puuid: &str,
        name: &str,
    ) -> bool {
        if account.is_empty() || platform.is_empty() || !public_identity(puuid, name) {
            return false;
        }
        let Ok(st) = self.state.try_lock() else {
            return false;
        };
        st.owner
            .as_ref()
            .is_some_and(|(a, r)| a == account && core_model::same_platform(r, &platform))
            && st.scope.as_ref().is_some_and(|(a, r, _, ids)| {
                a == account && core_model::same_platform(r, &platform) && ids.iter().any(|id| id == puuid)
            })
            && st.privacy.live_current(platform, puuid, name)
            && st
                .restricted_until
                .get(puuid)
                .is_some_and(|until| now() < *until)
    }
}
pub(super) fn denied_status(code: Option<u16>) -> bool {
    matches!(code, Some(401 | 403))
}
pub(super) fn denial(error: &(dyn std::error::Error + 'static)) -> Option<u16> {
    error
        .downcast_ref::<reqwest::Error>()?
        .status()
        .map(|s| s.as_u16())
        .filter(|s| denied_status(Some(*s)))
}
pub(super) struct Job {
    pub connection: u64,
    pub active: Arc<std::sync::atomic::AtomicBool>,
    pub session: SessionCache,
    pub player: String,
    pub count: usize,
    pub live: Option<u64>,
    pub lease: Option<std::time::Instant>,
    pub persist: bool,
}
impl Job {
    fn merge(&self, state: &mut State, record: MatchRecord, stats: Details) -> Result<()> {
        state.sources.insert(self.player.clone(), self.lease);
        let games = Arc::make_mut(&mut state.games);
        if let Some(entry) = games
            .iter_mut()
            .find(|m| m.0.game_id == record.game_id && core_model::same_platform(&m.0.platform_id, &record.platform_id))
        {
            if entry.0.game_creation != record.game_creation {
                return Err("conflicting history match".into());
            }
            if !entry.0.participants.iter().any(|p| p.puuid == self.player) {
                let (game, details) = Arc::make_mut(entry);
                game.participants.extend(record.participants);
                details.extend(stats);
            }
        } else {
            games.push(Arc::new((record, stats)));
        }

        Ok(())
    }
    pub(super) fn remember_lobby(&self, state: &mut State) {
        let Some(issued) = self.lease else { return };
        if state.roster_view.is_some()
            || state.history_paused
            || state.scope.as_ref().is_none_or(|v| v.2 != 0)
            || state.privacy.history_lease(&self.player) != Some(issued)
            || state.denied.contains(&self.player)
        {
            return;
        }
        state.lobby_pages.insert(
            self.player.clone(),
            LobbyPage {
                games: state.games.clone(),
                connection: self.connection,
                owner: self.session.puuid.clone(),
                region: self.session.platform_id.clone(),
                updated: self.session.updated_at,
                expires: self.session.expires_at,
                count: self.count,
                issued,
            },
        );
    }
    // Caller has checked settings, owner, current DB session and the new roster lease.
    fn reuse_lobby(&self, state: &mut State) -> bool {
        if self.lease.is_none() || state.roster_view.is_none() {
            return false;
        }
        let Some(page) = state.lobby_pages.remove(&self.player) else {
            return false;
        };
        if page.connection != self.connection
            || page.owner != self.session.puuid
            || !core_model::same_platform(&page.region, &self.session.platform_id)
            || page.updated != self.session.updated_at
            || page.expires != self.session.expires_at
            || page.count < self.count
            || state.privacy.revoked_since(&self.player, page.issued)
        {
            return false;
        }
        for entry in page.games.iter() {
            let Some(p) = entry.0.participants.iter().find(|p| p.puuid == self.player) else {
                continue;
            };
            let mut record = entry.0.clone();
            record.participants = vec![p.clone()];
            let mut stats = Details::new();
            if let Some(row) = entry.1.get(&self.player) {
                stats.insert(self.player.clone(), row.clone());
            }
            if self.merge(state, record, stats).is_err() {
                return false;
            }
        }
        true
    }
    fn allowed(&self, state: &State, cfg: &AutomationConfig) -> bool {
        if self.connection != state.connection
            || state.denied.contains(&self.player)
            || !self.active.load(Ordering::Acquire)
        {
            return false;
        }
        match self.live {
            Some(g) => {
                !state.history_paused
                    && cfg.history
                    && state.generation == g
                    && state.owner.as_ref().is_some_and(|(id, r)| {
                        id == &self.session.puuid
                            && core_model::same_platform(r, &self.session.platform_id)
                            && (id == &self.player
                                || !self.persist
                                    && (self.session.expires_at > now() || state.privacy.current().is_some())
                                    && self.lease.is_some()
                                    && self.lease == state.privacy.history_lease(&self.player)
                                    && state.scope.as_ref().is_some_and(|(o, p, _, ids)| {
                                        o == id && p == r && ids.contains(&self.player)
                                    }))
                    })
            }
            None => {
                cfg.archive
                    && self.player == self.session.puuid
                    && self.persist
                    && state.owner.as_ref().is_some_and(|(id, region)| {
                        *id == self.session.puuid && core_model::same_platform(&region, &self.session.platform_id)
                    })
            }
        }
    }
    #[cfg(test)]
    fn consume(&self, db: &mut Storage, state: &Shared, raw: &[u8]) -> Result<Option<MatchRecord>> {
        let record = older::checked_match(&self.session.platform_id, &self.player, raw)
            .map_err(|_| "invalid history match")?;
        self.store_record(db, state, raw, record)
    }
    fn store_record(
        &self,
        db: &mut Storage,
        state: &Shared,
        raw: &[u8],
        record: MatchRecord,
    ) -> Result<Option<MatchRecord>> {
        // Read-only live jobs have independent connections. Decode outside both
        // locks, then revalidate settings, session and lease before publication.

        let _guard = self.persist.then(|| COMMIT.lock().unwrap());
        let cfg = AutomationConfig::load(db)?;
        self.check_session(db)?;
        let stats = ((self.live.is_some() && state.lock().unwrap().roster_view.is_some()) || !self.persist || !cfg.archive)
            .then(|| core_model::details(raw))
            .transpose()?;
        let mut state = state.lock().unwrap();
        if !self.allowed(&state, &cfg) {
            return Ok(None);
        }
        if self.live.is_some() && self.player == self.session.puuid {
            state.timeline.grant(&record, &self.player, raw);
        }
        if self.live.is_some() && state.roster_view.is_some() {
            state.prune_games();
            let sample = older::live_evidence(&record, raw, &state);
            state.sources.insert(self.player.clone(), self.lease);
            if let Some(sample) = sample {
                let evidence = Arc::make_mut(&mut state.evidence);
                if !evidence.iter().any(|(id,m)| id == &self.player && m.game_id == sample.game_id) {
                    evidence.push((self.player.clone(), sample));
                }
            }
        }
        if let Some(mut stats) = stats {
            let mut record = record.clone();
            record.participants.retain(|p| p.puuid == self.player);
            if record.participants.len() != 1 {
                return Err("invalid history player".into());
            }

            stats.retain(|id, _| id == &self.player);
            for row in stats.values_mut() {
                row.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        core_model::MATCH_RESULT | "win" | "kills" | "deaths" | "assists" | "kda"
                            | "soloKills" | "goldEarned" | "totalDamageDealtToChampions"
                            | "totalDamageTaken" | "damageGoldEfficiency"
                    )
                });
            }
            state.prune_games();
            let temporary = !self.persist || !cfg.archive || record.source == "lcu";
            self.merge(&mut state, record, stats)?;
            if temporary { return Ok(None); }
        }
        drop(state);
        if db.has_match(&format!("{}_{}", record.platform_id, record.game_id))? {
            return Ok(None);
        }
        db.upsert_match(&record, Some(raw))?;
        Ok(Some(record))
    }
    fn check_session(&self, db: &Storage) -> std::result::Result<(), &'static str> {
        if self.player != self.session.puuid && !self.session.sgp_token.is_empty()
            && db.load_valid_session_cache(now()).ok().flatten().as_ref() != Some(&self.session)
        {
            return Err("登录会话已变更");
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn run(
        &self,
        db: &mut Storage,
        state: &Shared,
        tx: &mpsc::Sender<BridgeEvent>,
    ) -> std::result::Result<(), &'static str> {
        self.run_streaming(db, state, false, |event| {
            let _ = tx.send(event);
        })
    }

    pub(super) fn run_streaming(
        &self,
        db: &mut Storage,
        state: &Shared,
        manual: bool,
        emit: impl Fn(BridgeEvent),
    ) -> std::result::Result<(), &'static str> {
        let mut offset = 0;
        let mut seen = std::collections::HashSet::new();
        let mut valid = 0;
        let mut first_archive = true;
        let mut waiting_for_name = self.lease.is_some();
        let mut result = Ok(());
        let client = SgpClient::new(self.session.clone()).map_err(|_| "战绩请求失败")?;
        loop {
            let cfg = AutomationConfig::load(db).map_err(|_| "无法读取同步设置")?;
            self.check_session(db)?;
            let cutoff = {
                let mut st = state.lock().unwrap();
                if !self.allowed(&st, &cfg) {
                    return Ok(());
                }
                if offset == 0 && st.roster_view.as_ref().is_none_or(|(_,m,_)| m.queue_id <= 0) && self.reuse_lobby(&mut st) {
                    return Ok(());
                }
                if st.cooling_down() && (self.live.is_none() || st.live_cooling_down()) {
                    return Err("战绩查询限频，请稍后重试");
                }
                st.roster_view
                    .as_ref()
                    .map(|(_, m, _)| (m.game_id, m.game_creation))
            };
            let count = self.count - valid;
            let (local, queue) = {
                let st = state.lock().unwrap();
                let queue = st.live_queue();
                (st.privacy.current().cloned(), queue)
            };
            let from_local = std::cell::Cell::new(false);
            let page = if let Some(c) = local.filter(|_| self.live.is_some() || manual) {
                let regional = || {
                    if !self.allowed(&state.lock().unwrap(), &cfg) { return Err("对局已变化".into()); }
                    from_local.set(false);
                    client.fetch_tagged(&self.player, offset, count, if manual { None } else { queue })
                };
                let local = || {
                    if !self.allowed(&state.lock().unwrap(), &cfg) { return Err("对局已变化".into()); }
                    from_local.set(true);
                    if manual {
                        player_search::local_range(&c, &self.player, &self.session.platform_id, 0, count, false)
                    } else {
                        player_search::local_page(&c, &self.player, &self.session.platform_id, offset, count)
                    }
                };
                let (sgp_wait, local_wait) = {
                    let st = state.lock().unwrap();
                    (st.cooling_down(), st.search.retry.is_some_and(|t| t > std::time::Instant::now()))
                };
                if local_wait { regional() }
                else if sgp_wait || self.session.sgp_token.is_empty() || sgp_base_url(&self.session.platform_id).is_none() {
                    local()
                } else { routes::first(cfg.prefer_sgp, regional, local) }
            } else { client.fetch_range(&self.player, offset, count) };
            let (games, end) = match page {
                Ok(page) => page,
                Err(e) => {
                    let mut st = state.lock().unwrap();
                    if !self.allowed(&st, &cfg) {
                        return Ok(());
                    }
                    if from_local.get() && let Some(RetryAt(t)) = e.downcast_ref::<RetryAt>() {
                        st.search.retry = st.search.retry.max(Some(*t));
                        return Err("战绩查询限频，请稍后重试");
                    }
                    if st.throttle(e.as_ref()) {
                        return Err("战绩查询限频，请稍后重试");
                    }
                    return Err(if let Some(status) = denial(e.as_ref()) {
                        let expiry = self.live.map_or(0, |_| self.session.expires_at);
                        st.deny(&self.player, status, expiry);
                        if status == 401 {
                            "登录已失效，请重新登录客户端"
                        } else {
                            "服务拒绝访问战绩（403）"
                        }
                    } else {
                        "战绩请求失败"
                    });
                }
            };
            self.check_session(db)?;
            if games.len() > MAX_HISTORY_ROWS {
                return Err("战绩数量异常");
            }
            offset += games.len();
            let mut dated = false;
            for game in games {
                let raw = game.get().as_bytes();
                let Ok(mut record) = older::checked_rows(
                    &self.session.platform_id,
                    &self.player,
                    raw,
                    !self.persist,
                ) else {
                    result = Err("部分战绩解析或写库失败");
                    continue;
                };
                if from_local.get() { record.source = "lcu".into(); }
                if !seen.insert(record.game_id) {
                    continue;
                }
                let time = record.game_creation;
                dated |= time > 0;
                if self.live.is_some() && !matches_queue(queue, record.queue_id) { continue; }
                let usable = time > 0
                    && cutoff.is_none_or(|(id, start)| {
                        record.game_id != id && (start <= 0 || time < start)
                    });
                let named = waiting_for_name && usable && record.participants.iter().any(|p|
                    p.puuid == self.player && profile_source::visible(&p.riot_name));
                match self.store_record(db, state, raw, record) {
                    Ok(record) => {
                        valid += usize::from(usable);
                        if named {
                            waiting_for_name = false;
                            let mut st = state.lock().unwrap();
                            if self.live == Some(st.generation) && st.connection == self.connection
                                && st.privacy.history_lease(&self.player) == self.lease
                                && st.roster_view.as_ref().is_some_and(|(_, m, _)|
                                    m.participants.iter().any(|p| p.puuid == self.player && p.riot_name.is_empty()))
                                && !st.profile_pending && let Some(tx) = st.profile_tx.upgrade()
                            {
                                st.profile_pending = true;
                                let _ = tx.send((st.generation, Command::ProfileReady));
                            }
                            drop(st);
                            notify_live(state);
                        }
                        if let Some(record) = record {
                            emit(BridgeEvent::Archived(record));
                            if self.live.is_none() && first_archive {
                                first_archive = false;
                                notify_live(state);
                            }
                        }
                    }
                    Err(_) => result = Err("部分战绩解析或写库失败"),
                }
            }
            if self.live.is_none() || end || valid >= self.count || !dated {
                break;
            }
            notify_live(state);
        }
        result
    }
}

#[test]
fn live_fills_fifty_after_current_and_overlapping_pages() -> Result<()> {
    replay_pages(false)?;
    replay_pages(true)
}

#[cfg(test)]
fn replay_pages(persist: bool) -> Result<()> {
    use std::io::{BufRead, BufReader, Write};
    let mut db = Storage::open(":memory:")?;
    AutomationConfig {
        history: true,
        archive: persist,
        ..Default::default()
    }
    .save(&db)?;
    let state = Shared::default();
    let game = parse_sgp_match_json(
        "HN1",
        br#"{"gameId":100,"gameCreation":100,"participants":[{"puuid":"p"}]}"#,
    )?;
    {
        let mut st = state.lock().unwrap();
        st.owner = Some(("p".into(), "HN1".into()));
        st.publish_roster(&game, vec![]);
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let old = SUMMARY_PORT.replace(listener.local_addr()?.port());
    let (ready, first_page) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let weak = Arc::downgrade(&state);
    state.lock().unwrap().live_ready = Some(Box::new(move || {
        let state = weak.upgrade().unwrap();
        let st = state.lock().unwrap();
        let count = if persist {
            rx.try_iter()
                .filter(|e| matches!(e, BridgeEvent::Archived(m) if m.game_id < 100))
                .count()
        } else {
            st.games.iter().filter(|g| g.0.game_id < 100).count()
        };
        ready.send(count).unwrap();
    }));
    let server =
        thread::spawn(move || {
            for (offset, count, range) in [(0, 50, 81..101), (20, 31, 51..82), (51, 1, 50..51)] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&socket).read_line(&mut line).unwrap();
                assert!(line.contains(&format!("/p/SUMMARY?startIndex={offset}&count={count} ")));
                if offset == 20 {
                    assert_eq!(first_page.try_recv().unwrap(), 19);
                    eprintln!(
                        "persist={persist} first page ready: 19 prior games before second response"
                    );
                }
                let games: Vec<_> = range.rev().map(|id| serde_json::json!({
                "gameId":id, "gameCreation":id, "participants":[{"puuid":"p","teamId":100}]
            })).collect();
                let body = serde_json::json!({"games":games, "hasMore":true}).to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
    let job = Job {
        connection: 0,
        active: Arc::new(true.into()),
        session: SessionCache {
            platform_id: "HN1".into(),
            puuid: "p".into(),
            expires_at: now() + 60000,
            sgp_token: "synthetic".into(),
            ..Default::default()
        },
        player: "p".into(),
        count: 50,
        lease: None,
        live: Some(0),
        persist,
    };
    let result = job.run(&mut db, &state, &tx);
    SUMMARY_PORT.set(old);
    result?;
    server.join().unwrap();
    if persist {
        assert_eq!(
            db.list_matches()?
                .iter()
                .filter(|g| g.game_id < 100)
                .count(),
            50
        );
    } else {
        assert_eq!(
            state
                .lock()
                .unwrap()
                .games
                .iter()
                .filter(|g| g.0.game_id < 100)
                .count(),
            50
        );
        assert!(db.list_matches()?.is_empty());
    }
    Ok(())
}

#[test]
fn queued_and_inflight_permissions() -> Result<()> {
    let mut db = Storage::open(":memory:")?;
    let state = Shared::default();
    let mut cfg = AutomationConfig {
        archive: true,
        history: true,
        ..Default::default()
    };
    cfg.save(&db)?;
    let mut job = Job {
        connection: 0,
        active: Arc::new(true.into()),
        session: SessionCache {
            platform_id: "TEST".into(),
            ..Default::default()
        },
        player: "p".into(),
        count: 10,
        lease: None,
        live: Some(0),
        persist: true,
    };
    job.session.puuid = "p".into();
    state.lock().unwrap().owner = Some(("p".into(), "TEST".into()));
    for bad in [
        r#"{"gameId":8,"info":{"platformId":"OTHER","gameId":8,"participants":[{"puuid":"p"}]}}"#,
        r#"{"gameId":8,"participants":[{"puuid":"other"}]}"#,
    ] {
        assert!(job.consume(&mut db, &state, bad.as_bytes()).is_err());
        assert!(db.raw("TEST", 8)?.is_none());
    }
    let raw = |id| {
        serde_json::json!({"gameId":id,"endOfGameResult":"Abort_Test","participants":[{"puuid":"p","teamId":100,
            "challenges":{"soloKills":2.0},"totalDamageDealtToChampions":30500,
            "totalDamageTaken":8000,"goldEarned":10000}]})
            .to_string()
            .into_bytes()
    };
    assert!(job.consume(&mut db, &state, &raw(1))?.is_some());
    cfg.archive = false;
    cfg.save(&db)?;
    assert!(job.consume(&mut db, &state, &raw(2))?.is_none());
    assert_eq!(state.lock().unwrap().games[0].0.game_id, 2);
    assert_eq!(
        state.lock().unwrap().games[0].1["p"][core_model::MATCH_RESULT],
        core_model::ParticipantResult::Abort.code() as f64
    );
    {
        let st = state.lock().unwrap();
        let row = &st.games[0].1["p"];
        assert_eq!(row["soloKills"], 2.);
        assert_eq!(row["totalDamageTaken"], 8000.);
        assert_eq!(row["totalDamageDealtToChampions"] / row["goldEarned"], 3.05);
    }
    job.live = None;
    assert!(job.consume(&mut db, &state, &raw(3))?.is_none());
    assert!(db.raw("TEST", 1)?.is_some());
    assert!(db.raw("TEST", 2)?.is_none() && db.raw("TEST", 3)?.is_none());
    assert_eq!(db.list_matches()?.len(), 1);
    state.lock().unwrap().reset();
    job.live = Some(0);
    cfg.archive = true;
    cfg.save(&db)?;
    assert!(job.consume(&mut db, &state, &raw(4))?.is_none());
    job.live = Some(1);
    job.persist = false;
    assert!(job.consume(&mut db, &state, &raw(5))?.is_none());
    assert_eq!(db.list_matches()?.len(), 1);
    db.save_setting("automation", "bad")?;
    job.persist = true;
    assert!(job.consume(&mut db, &state, &raw(6)).is_err());
    assert!(db.raw("TEST", 6)?.is_none());
    Ok(())
}

#[test]
fn scoped_snapshot() {
    let worker = BridgeWorker {
        control: Arc::new(Mutex::new(Control::new(None))),
        state: Shared::default(),
        commands: CommandSender::channel().0,
        events: mpsc::channel().1,
    };
    let mut m = MatchRecord {
        platform_id: "A".into(),
        game_id: 3,
        ..Default::default()
    };
    let frame = {
        let mut state = worker.state.lock().unwrap();
        state.owner = Some(("local".into(), "A".into()));
        state.scope = Some(scope("local", &m));
        state.publish_roster(&m, vec![])
    };
    let first = worker.live_snapshot("local", &m, frame).unwrap();
    assert!(Arc::ptr_eq(
        &first.games,
        &worker.live_snapshot("local", &m, frame).unwrap().games
    ));
    assert!(worker.live_snapshot("other", &m, frame).is_none());
    m.platform_id = "B".into();
    assert!(worker.live_snapshot("local", &m, frame).is_none());
    m.platform_id = "A".into();
    worker.state.lock().unwrap().owner = None;
    assert!(worker.live_snapshot("local", &m, frame).is_none());
    worker.state.lock().unwrap().reset();
    assert!(worker.live_snapshot("local", &m, frame).is_none());
}

#[test]
fn archive_requires_current_owner_and_directory() {
    let mut state = State::default();
    let cfg = AutomationConfig {
        archive: true,
        ..Default::default()
    };
    let job = Job {
        connection: 0,
        active: Arc::new(true.into()),
        session: SessionCache {
            puuid: "mock".into(),
            platform_id: "TEST".into(),
            ..Default::default()
        },
        player: "mock".into(),
        lease: None,
        live: None,
        persist: true,
        count: 1,
    };
    assert!(!job.allowed(&state, &cfg));
    state.owner = Some(("other".into(), "TEST".into()));
    assert!(!job.allowed(&state, &cfg));
    state.owner = Some(("mock".into(), "TEST".into()));
    assert!(job.allowed(&state, &cfg));
    for status in [401, 403] {
        assert!(denied_status(Some(status)));
    }
    assert!(!denied_status(Some(503)));
    state.denied.insert("other".into());
    assert!(job.allowed(&state, &cfg));
    state.denied.insert("mock".into());
    state.reset();
    assert!(!job.allowed(&state, &cfg));
    state.owner = None;
    state.reset();
    state.owner = Some(("mock".into(), "TEST".into()));
    assert!(state.denied.is_empty());
    assert!(!job.allowed(&state, &cfg));
    let mut job = job;
    job.connection = state.connection;
    assert!(job.allowed(&state, &cfg));
    job.active.store(false, Ordering::Release);
    assert!(!job.allowed(&state, &cfg));
}

#[test]
fn roster_frame_swap_and_withdrawal() {
    let (worker, _) = older::tests::fixture();
    let mut data = serde_json::json!({"myTeam":[
        {"championId":8,"gameName":"Sample","visibilityType":"VISIBLE"},
        {"championId":8,"isAnonymous":true},
        {"championId":9,"puuid":"synthetic-public","gameName":"Visible","visibilityType":"VISIBLE"}
    ]});
    let publish = |data: &serde_json::Value| {
        let (game, seats) = roster::parse_live("HN1", data, true, None);
        let mut st = worker.state.lock().unwrap();
        st.scope = Some(scope("me", &game));
        let frame = st.publish_roster(&game, seats);
        (game, frame)
    };
    let old = publish(&data);
    let first = worker.live_snapshot("me", &old.0, old.1).unwrap();
    assert!(matches!(
        first.seats[0].identity,
        SeatIdentity::DisplayOnly(_)
    ));
    assert_eq!(first.seats[2].identity, SeatIdentity::Public);
    data["myTeam"].as_array_mut().unwrap().swap(0, 1);
    let new = publish(&data);
    assert_eq!(old.0, new.0);
    assert_eq!(new, publish(&data));
    assert_eq!(scope("me", &new.0).3, ["synthetic-public"]);
    assert!(worker.live_snapshot("me", &old.0, old.1).is_none());
    let current = worker.live_snapshot("me", &new.0, new.1).unwrap();
    assert_eq!(current.seats[0].identity, SeatIdentity::Hidden);
    assert_eq!(current.seats[1], first.seats[0]);
    assert!(Arc::ptr_eq(&first.games, &current.games));
    data["myTeam"][1]["isAnonymous"] = true.into();
    let hidden = publish(&data);
    assert!(worker.live_snapshot("me", &new.0, new.1).is_none());
    assert_eq!(
        worker
            .live_snapshot("me", &hidden.0, hidden.1)
            .unwrap()
            .seats[1]
            .identity,
        SeatIdentity::Hidden
    );
    worker.state.lock().unwrap().reset();
    let restored = publish(&data);
    assert_ne!(restored.1, hidden.1);
    assert!(worker.live_snapshot("me", &hidden.0, hidden.1).is_none());
}

#[test]
fn live_roster_delta_replay() -> Result<()> {
    use serde_json::json;
    let (w, _rx) = older::tests::fixture();
    let c = LcuClient::new(config("1", "fixture", "HN1").unwrap()).unwrap();
    let active = Arc::new(true.into());
    let s = SessionCache {
        platform_id: "HN1".into(),
        puuid: "owner".into(),
        expires_at: now() + 60000,
        sgp_token: "synthetic".into(),
        ..Default::default()
    };
    let mut db = Storage::open(":memory:")?;
    db.save_session_cache(&s)?;
    let cfg = AutomationConfig {
        history: true,
        ..Default::default()
    };
    cfg.save(&db)?;
    w.state.lock().unwrap().owner = Some((s.puuid.clone(), s.platform_id.clone()));
    let me = json!({"puuid":"owner","gameName":"Owner"});
    let tick = |game: &Value, phase| {
        let (m, g, conn, _, reset) = live_tick(
            &w.state,
            &c,
            &s,
            game,
            &me,
            phase,
            true,
            &w.commands.picks,
            &active,
            std::time::Instant::now(),
            None,
        );
        let jobs = live_jobs(&w.state, &cfg, &s, &m, &active, g, conn);
        eprintln!(
            "{phase} generation={g} reset={reset} eligible={} cached={}",
            jobs.len(),
            w.state.lock().unwrap().games.len()
        );
        jobs
    };
    let rows = json!([
        {"puuid":"owner","gameName":"Owner","championId":1},
        {"puuid":"stable","gameName":"Stable","championId":2},
        {"puuid":"extra","championId":3}
    ]);
    let draft = json!({"gameId":7,"queueId":420,"myTeam":rows});
    tick(&draft, "ChampSelect");
    w.state.lock().unwrap().privacy.seed_public("stable");
    let jobs = tick(&draft, "ChampSelect");
    let job = jobs.iter().find(|j| j.player == "stable").unwrap();
    let raw = br#"{"gameId":6,"gameCreation":6,"participants":[{"puuid":"stable","riotIdGameName":"Stable","teamId":100}]}"#;
    job.consume(&mut db, &w.state, raw)?;
    assert_eq!(w.state.lock().unwrap().games.len(), 1);
    let mut game =
        json!({"phase":"InProgress","gameData":{"gameId":7,"queueId":420,"teamOne":rows}});
    {
        let mut st = w.state.lock().unwrap();
        assert!(st.handoff("ChampSelect", "GameStart", "owner", "HN1"));
        assert!(st.roster_view.is_some());
        assert!(st.handoff("GameStart", "InProgress", "owner", "HN1"));
    }
    let mut retained = vec![];
    for change in 0..3 {
        let team = &mut game["gameData"]["teamOne"];
        match change {
            1 => team[2]["gameName"] = json!("Extra"),
            2 => team.as_array_mut().unwrap().swap(1, 2),
            _ => {}
        }
        let next = tick(&game, "InProgress");
        retained.push(
            next.iter()
                .any(|j| j.player == job.player && j.live == job.live && j.lease == job.lease)
                && w.state.lock().unwrap().games.len() == 1,
        );
    }
    assert_eq!(retained, [true; 3]);
    game["gameData"]["teamOne"][2]["nameVisibilityType"] = json!("HIDDEN");
    tick(&game, "InProgress");
    job.consume(&mut db, &w.state, raw)?;
    assert!(w.state.lock().unwrap().games.is_empty());
    game["gameData"]["teamOne"][2]["nameVisibilityType"] = json!("VISIBLE");
    assert!(
        tick(&game, "InProgress")
            .iter()
            .any(|j| j.player == "stable")
    );
    w.state.lock().unwrap().privacy.seed_public("stable");
    let rejoined = tick(&game, "InProgress");
    let fresh = rejoined.iter().find(|j| j.player == "stable").unwrap();
    assert_ne!(fresh.lease, job.lease);
    job.consume(&mut db, &w.state, raw)?;
    assert!(w.state.lock().unwrap().games.is_empty());
    fresh.consume(&mut db, &w.state, raw)?;
    assert_eq!(w.state.lock().unwrap().games.len(), 1);
    game["gameData"]["queueId"] = json!(2400);
    let changed = tick(&game, "InProgress");
    assert_ne!(changed[0].live, fresh.live);
    assert!(w.state.lock().unwrap().games.is_empty());
    game["gameData"]["gameId"] = json!(8);
    tick(&game, "InProgress");
    assert_ne!(Some(w.state.lock().unwrap().generation), job.live);
    fresh.consume(&mut db, &w.state, raw)?;
    assert!(w.state.lock().unwrap().games.is_empty());
    Ok(())
}

#[test]
fn due_retry_is_consumed_and_success_is_terminal() {
    let mut f = Fetch::default();
    for t in [0, 1000] {
        assert!(f.due(t));
        f.start();
        assert!(!f.due(t));
        f.finish(false, t);
        assert_eq!(f.status, Some(PlayerFetchStatus::Retrying));
        assert!(!f.due(t + 999));
    }
    assert!(f.due(4000));
    f.start();
    f.finish(true, 4000);
    assert_eq!(f.status, Some(PlayerFetchStatus::Ready));
    assert!(!f.due(i64::MAX));
    let mut f = Fetch::default();
    for _ in 0..4 {
        f.start();
        f.finish(false, 0);
    }
    assert_eq!(f.status, Some(PlayerFetchStatus::Failed));
    assert!(!f.due(i64::MAX));
}

#[test]
fn lobby_warmup_requires_new_public_lease() -> Result<()> {
    use serde_json::json;
    let (w, _) = older::tests::fixture();
    let c = LcuClient::new(config("1", "fixture", "HN1").unwrap())?;
    let s = SessionCache {
        platform_id: "HN1".into(),
        puuid: "owner".into(),
        sgp_token: "synthetic".into(),
        expires_at: now() + 60000,
        ..Default::default()
    };
    let mut db = Storage::open(":memory:")?;
    db.save_session_cache(&s)?;
    let cfg = AutomationConfig {
        history: true,
        ..Default::default()
    };
    cfg.save(&db)?;
    let me = json!({"puuid":"owner","gameName":"Owner"});
    let members = json!([me,{"puuid":"peer","gameName":"Ally"}]);
    let lobby = lobby_roster(&json!({"members":members,"localMember":me}), &me, "HN1").unwrap();
    bind_phase(&w.state, "", "Lobby", "owner", "HN1", &c);
    let (generation, connection) = {
        let mut st = w.state.lock().unwrap();
        st.scope = Some(scope("owner", &lobby));
        st.privacy.roster(&lobby);
        st.privacy.seed_visible("peer");
        st.privacy.seed_public("peer");
        (st.generation, st.connection)
    };
    let jobs = live_jobs(
        &w.state, &cfg, &s, &lobby, &c.active, generation, connection,
    );
    let job = jobs.iter().find(|j| j.player == "peer").unwrap();
    job.consume(&mut db,&w.state,br#"{"gameId":6,"gameCreation":6,"participants":[{"puuid":"peer","riotIdGameName":"Ally","win":true}]}"#)?;
    job.remember_lobby(&mut w.state.lock().unwrap());
    bind_phase(&w.state, "Lobby", "Matchmaking", "owner", "HN1", &c);
    bind_phase(&w.state, "Matchmaking", "ChampSelect", "owner", "HN1", &c);
    let game = json!({"myTeam":members,"gameId":8});
    let (m, g, k, _, _) = live_tick(
        &w.state,
        &c,
        &s,
        &game,
        &me,
        "ChampSelect",
        true,
        &w.commands.picks,
        &c.active,
        std::time::Instant::now(),
        None,
    );
    let eligible = || {
        live_jobs(&w.state, &cfg, &s, &m, &c.active, g, k)
            .into_iter()
            .find(|j| j.player == "peer")
    };
    assert!(eligible().is_some());
    assert!(w.state.lock().unwrap().games.is_empty());
    w.state.lock().unwrap().privacy.seed_public("peer");
    let fresh = eligible().unwrap();
    assert_ne!(fresh.lease, job.lease);
    fresh.run_streaming(&mut db, &w.state, false, |_| panic!())?;
    assert_eq!(w.state.lock().unwrap().games[0].0.game_id, 6);
    assert!(db.list_matches()?.is_empty());
    Ok(())
}

pub(super) fn matches_queue(current: Option<i64>, recorded: i64) -> bool {
    current.is_none_or(|q| recorded == q)
}

#[test]
fn live_queue_rejects_unknown_and_isolates_mode_snapshots() {
    let mut state = State::default();
    assert!(matches_queue(state.live_queue(), 0));
    let live = MatchRecord { game_id: 99, queue_id: 2400, ..Default::default() };
    state.publish_roster(&live, vec![]);
    assert!(!matches_queue(state.live_queue(), 0));
    assert!(!matches_queue(state.live_queue(), 420));
    assert!(matches_queue(state.live_queue(), 2400));
    state.change_mode(true, true);
    assert!(matches_queue(state.live_queue(), 0));
    Arc::make_mut(&mut state.evidence).push(("peer".into(), MatchRecord::default()));
    let old = (state.generation, state.evidence.clone());
    state.change_mode(false, true);
    assert_ne!(old.0, state.generation);
    assert_eq!(old.1.len(), 1);
    assert!(state.evidence.is_empty());
    assert!(!matches_queue(state.live_queue(), 0));
}

#[cfg(all(test,not(windows)))]
#[test]
fn manual_sync_and_cursor_fallback_preserve_archive() -> Result<()> {
    use std::io::{Read, Write};
    let (mut worker, pages) = older::tests::fixture();
    let (commands, rx) = CommandSender::channel();
    worker.commands.tx = commands.tx;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let previous = SUMMARY_PORT.replace(port);
    let c = LcuClient::new(config(&port.to_string(), "fixture", "HN1").unwrap())?;
    {
        let mut st = worker.state.lock().unwrap();
        st.privacy.bind(&c);
        st.prefer_sgp = true;
    }
    let session = SessionCache { puuid:"me".into(), platform_id:"HN1".into(),
        sgp_token:"fixture".into(), expires_at: now()+60000, updated_at:now() };
    let mut db = Storage::open(":memory:")?;
    AutomationConfig { archive:true, prefer_sgp:true,..Default::default() }.save(&db)?;
    db.save_session_cache(&session)?;
    db.upsert_match(&MatchRecord { platform_id:"HN1".into(), game_id:8, ..Default::default() },None)?;
    let server = thread::spawn(move || {
        for status in [404,200,404,200] {
            let (mut stream,_) = listener.accept().unwrap();
            let mut buf = [0;4096];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            let body = if status == 404 {
                assert!(req.contains("/me/SUMMARY?startIndex=0&count=20 "),"{req}");
                "{}".to_string()
            } else {
                assert!(req.contains("/me/matches?begIndex=0&endIndex=19 "),"{req}");
                serde_json::json!({"games":{"games":[{"gameId":9,"gameCreation":1000,"gameDuration":300,
                    "participantIdentities":[{"participantId":1,"player":{"puuid":"me"}}],
                    "participants":[{"participantId":1,"teamId":100,"championId":11,"stats":{"win":true}}]}]}}).to_string()
            };
            write!(stream,"HTTP/1.1 {status} Result\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }
    });
    let (wake, ready) = mpsc::channel();
    worker.on_history_ready(move || wake.send(()).unwrap());
    assert!(worker.refresh_own_history() && worker.own_history_syncing());
    assert!(!worker.refresh_own_history());
    assert!(matches!(rx.try_recv(),Ok((_,Command::SyncHistory))));
    let job = Job { active: Arc::new(true.into()), connection:0, player:"me".into(),
        session, count:older::SIZE, live:None, lease:None, persist:true };
    let (tx, events) = mpsc::channel();
    job.run_streaming(&mut db,&worker.state,true,|e| tx.send(e).unwrap())?;
    finish_sync(&worker.state,0);
    assert!(!worker.own_history_syncing());
    ready.try_recv()?;
    assert!(matches!(events.try_recv(),Ok(BridgeEvent::Archived(m)) if m.game_id==9));
    let mut cursor = worker.older_history("me","HN1","me").unwrap();
    cursor.refresh_with_wake(2, ||{}).unwrap();
    let older::Work::Page(req) = pages.try_recv()? else {panic!()};
    req.run(&mut db,&worker.state);
    assert_eq!(cursor.poll().unwrap().1.unwrap().records[0].game_id,9);
    assert!(db.has_match_key("HN1",8)? && db.has_match_key("HN1",9)?);
    worker.state.lock().unwrap().summary_retry = Some(std::time::Instant::now()+Duration::from_secs(30));
    assert!(!worker.refresh_own_history());
    assert_eq!(cursor.refresh_with_wake(3, ||{}),Err(older::Error::RateLimited));
    server.join().unwrap();
    SUMMARY_PORT.set(previous);
    Ok(())
}
