//! Explicit player lookups. Retain Search while showing results, discard on
//! !valid(). Poll once per frame until Some. Only call history on user selection.
//! Public match participants are temporary and never archived.
use super::*;
#[path = "history_header.rs"]
mod header;
#[path = "cross_region.rs"]
mod cross_region;
pub use cross_region::{CN_SEARCH_REGIONS, same_cn_cluster};
pub(crate) use cross_region::reachable;
pub use header::{Header, HeaderRequest};
use std::{collections::HashSet, io::Read, time::Instant};
const RC_LOOKUP: &str = "/player-account/aliases/v1/lookup";
const LCU_LOOKUP: &str = "/lol-summoner/v1/alias/lookup";
type Outcome<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    IdentityUnavailable,
    Invalid,
    Stale,
    Busy,
    Unauthorized,
    Forbidden,
    Hidden,
    FriendsUnavailable,
    RateLimited,
    Timeout,
    Unavailable,
    NotFound,
    Malformed,
}
use Error::*;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Current,
    Friend,
    Name,
    Alias,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Player {
    pub puuid: String,
    pub riot_name: String,
    pub platform: String,
    pub source: Source,
    pub profile_icon_id: Option<i64>,
    pub level: Option<u32>,
    pub private: Option<bool>,
    pub last_game_date: Option<i64>,
}
fn merge_players(rows: impl IntoIterator<Item = Player>) -> Vec<Player> {
    let mut players: Vec<Player> = Vec::new();
    let mut indices = std::collections::HashMap::new();
    for mut p in rows {
        p.last_game_date = p.last_game_date.and_then(activity_millis).filter(|_| p.private != Some(true));
        let key = (core_model::canonical_platform_key(&p.platform), p.puuid.clone());
        let i = *indices.entry(key).or_insert(players.len());
        if let Some(old) = players.get_mut(i) {
            old.profile_icon_id = old.profile_icon_id.or(p.profile_icon_id);
            old.level = old.level.or(p.level);
            old.private = old.private.max(p.private);
            old.last_game_date = old.last_game_date.max(p.last_game_date).filter(|_| old.private != Some(true));
        } else {
            players.push(p);
        }
    }
    players
}

fn positive(v: &Value) -> Option<i64> {
    pick::strict_number(v).filter(|n| *n > 0)
}

fn millis(v: &Value) -> Option<i64> {
    positive(v).and_then(activity_millis)
}

pub fn activity_millis(n: i64) -> Option<i64> {
    let date = match n {
        1_230_768_000..10_000_000_000 => n * 1000,
        1_230_768_000_000.. => n,
        _ => return None,
    };
    (date <= now()).then_some(date)
}

#[path = "search_preview.rs"]
mod preview;
pub use preview::{SearchCardPreview, SearchEvent};
pub(super) use preview::Preview;

pub struct Results {
    pub players: Vec<Player>,
    pub warning: Option<Error>,
}
#[derive(Default)]
pub(super) struct Gate {
    previews: preview::Cards,
    region_retry: std::collections::HashMap<String, Instant>,
    #[cfg(test)]
    friend_requests: usize,
    #[cfg(test)]
    history_requests: usize,
    #[cfg(test)]
    profile_requests: usize,
    pub(super) wake: Option<Arc<dyn Fn() + Send + Sync>>,
    pub(super) retry: Option<Instant>,
    owner_retry: Option<Instant>,
    profile_retry: Option<Instant>,
    rank_retry: Option<Instant>,
    // The client is bound to one platform. Never retain credentials here.
    identity_floor: u64,
    serial: u64,
}
impl Gate {
    pub(super) fn clear_cards(&mut self) { self.previews = Default::default(); }
    fn header_retry(&mut self, path: &str) -> Option<&mut Option<Instant>> {
        if path == "/lol-summoner/v1/current-summoner" {
            Some(&mut self.owner_retry)
        } else if path.starts_with("/lol-summoner/v2/summoners/puuid/") {
            Some(&mut self.profile_retry)
        } else if path.starts_with("/lol-ranked/") {
            Some(&mut self.rank_retry)
        } else {
            None
        }
    }
}
#[derive(Clone)]
struct LiveTarget {
    generation: u64,
    game: i64,
    creation: i64,
    id: String,
    name: String,
    tag: String,
    lease: Option<Instant>,
    seeded: bool,
}
#[derive(Clone)]
struct Session {
    // Scoped to one selected player and its subsequent pages.
    missing_lcu_route: Arc<std::sync::atomic::AtomicBool>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    queue: std::sync::Weak<mpsc::SyncSender<older::Work>>,
    state: history::Shared,
    client: Arc<LcuClient>,
    owner: String,
    connection: u64,
    serial: u64,
    live: Option<LiveTarget>,
    // Only transient lookups are superseded by a new query or age out at 90s.
    transient: bool,
    attempt: Instant,
}
struct Job<T> {
    session: Session,
    rx: Option<mpsc::Receiver<Outcome<T>>>,
}
impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.session.cancelled.store(true, Ordering::Release);
    }
}
pub struct Search {
    job: Job<Results>,
    choices: Vec<Player>,
    used: HashSet<(String, String)>,
}
type Metrics = std::collections::BTreeMap<i64, core_model::Details>;

fn metrics(m: &MatchRecord, raw: &Value) -> core_model::Details {
    let mut stats = core_model::history_metrics_from_value(raw, |_| true);
    let game = raw.get("json").or_else(|| raw.get("info")).unwrap_or(raw);
    for p in game["participants"].as_array().into_iter().flatten() {
        if let Some(id) = p["puuid"].as_str() {
            let result = match_result(game, raw, p);
            result.write_to(&mut stats, id);
        }
    }
    stats.retain(|id, row| {
        row.retain(|k, _| {
            matches!(
                k.as_str(),
                "kills"
                    | "deaths"
                    | "assists"
                    | "kda"
                    | "win"
                    | core_model::MATCH_RESULT
                    | "gameEndedInEarlySurrender"
                    | "goldEarned"
                    | "totalDamageDealtToChampions"
                    | "totalDamageTaken"
                    | "totalHeal"
                    | "totalMinionsKilled"
                    | "neutralMinionsKilled"
                    | "killParticipation"
                    | "doubleKills"
                    | "tripleKills"
                    | "quadraKills"
                    | "pentaKills"
                    | "damageDealtToTurrets"
                    | "historyCount"
                    | "mapId"
                    | "playerSubteamId"
                    | "maxCsAdvantageOnLaneOpponent"
                    | "knockEnemyIntoTeamAndKill"
                    | "timeCCingOthers"
            )
        });
        m.participants.iter().any(|p| &p.puuid == id)
    });
    stats
}

struct Batch {
    stats: Metrics,
    rows: Vec<MatchRecord>,
    ids: Vec<i64>,
    end: bool,
}
pub struct History {
    staged: Option<Batch>,
    refreshing: bool,
    refreshed_batch: Option<Batch>,
    last_refreshed: bool,
    timeline_lease: Arc<()>,
    header: Option<HeaderRequest>,
    header_failure: Option<Error>,
    stats: std::cell::RefCell<core_model::Details>,
    details: Vec<(i64, Job<(MatchRecord, Metrics)>)>,
    attempted: HashSet<i64>,
    terminal: Option<Error>,
    batches: HashSet<Vec<i64>>,
    job: Job<Batch>,
    player: Player,
    cached_batch: bool,
    offset: usize,
    ended: bool,
    seen: HashSet<i64>,
    id: String,
}
impl Session {
    fn check(&self, s: &history::State) -> Outcome<()> {
        if self.cancelled.load(Ordering::Acquire)
            || self.transient && s.search.serial != self.serial
        {
            return Err(Stale);
        }
        self.check_scope(s)
    }
    // Dropping a page cancels data delivery, but in-flight denials and limits
    // still apply within the original session.
    fn check_scope(&self, s: &history::State) -> Outcome<()> {
        if self.serial < s.search.identity_floor
            || self.transient && self.attempt.elapsed() >= Duration::from_secs(90)
            || self.live.as_ref().is_some_and(|live| {
                s.generation != live.generation
                    || s.scope.as_ref().is_none_or(|v| v.2 != live.game)
                    || !s
                        .privacy
                        .live_current(&self.client.c.platform_id, &live.id, &live.name)
                    || s.roster_view.as_ref().is_some_and(|(_, m, _)| {
                        !m.participants.iter().any(|p| {
                            p.puuid == live.id && p.riot_name == live.name && p.riot_tag == live.tag
                        })
                    })
                    || live.seeded
                        && (s.history_paused
                            || live.id != self.owner
                                && (live.lease.is_none()
                                    || s.privacy.history_lease(&live.id) != live.lease))
            })
            || s.connection != self.connection
            || !s
                .owner
                .as_ref()
                .is_some_and(|(a, r)| a == &self.owner && core_model::same_platform(r, &self.client.c.platform_id))
            || !s.privacy.current().is_some_and(|c| {
                Arc::ptr_eq(c, &self.client)
                    || self.live.is_none()
                        && !self.transient
                        && s.privacy.manual_current(self.attempt, &self.client)
            })
        {
            return Err(Stale);
        }
        Ok(())
    }
    fn valid(&self) -> bool {
        self.check(&self.state.lock().unwrap()).is_ok()
    }
    fn background<T: Send + 'static>(
        mut self,
        f: impl FnOnce(&Session) -> Outcome<T> + Send + 'static,
    ) -> Outcome<Job<T>> {
        self.cancelled = Default::default();
        let ctx = self.clone();
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("history-extra".into())
            .spawn(move || {
                let result = f(&ctx);
                if tx.send(result).is_ok() {
                    let wake = ctx.state.lock().unwrap().search.wake.clone();
                    if let Some(wake) = wake {
                        wake();
                    }
                }
            })
            .map_err(|_| Unavailable)?;
        Ok(Job {
            session: self,
            rx: Some(rx),
        })
    }
    fn launch<T: Send + 'static>(
        mut self,
        new: bool,
        f: impl FnOnce(&Session) -> Outcome<T> + Send + 'static,
    ) -> Outcome<Job<T>> {
        let mut s = self.state.lock().unwrap();
        self.check(&s)?;
        let g = &mut s.search;
        if g.retry.is_some_and(|t| t > Instant::now()) {
            return Err(RateLimited);
        }
        if new {
            g.serial += 1;
            self.serial = g.serial;
        }
        drop(s);
        // Each page owns its cancellation flag, independent of the previous job.
        self.cancelled = Default::default();
        let ctx = self.clone();
        let (tx, rx) = mpsc::channel();
        if thread::Builder::new()
            .name("player-lookup".into())
            .spawn(move || {
                let result = f(&ctx);
                let state = ctx.state.lock().unwrap();
                // A stale page cannot invalidate unrelated tabs.
                if matches!(result, Err(Stale)) {
                    ctx.cancelled.store(true, Ordering::Release);
                }
                // Publish before reading the listener so registration followed by
                // polling cannot miss a completion between the two operations.
                let delivered = tx.send(result).is_ok();
                let wake = state.search.wake.clone();
                drop(state);
                if delivered && let Some(wake) = wake {
                    wake();
                }
            })
            .is_err()
        {
            return Err(Unavailable);
        }
        Ok(Job {
            session: self,
            rx: Some(rx),
        })
    }
    fn read(&self, path: &str, query: Option<(&str, &str)>) -> Outcome<Value> {
        self.read_route(path, query)?.ok_or(Unavailable)
    }
    // None is reserved for an explicit missing route, never a transport failure.
    fn read_route(&self, path: &str, query: Option<(&str, &str)>) -> Outcome<Option<Value>> {
        {
            let mut state = self.state.lock().unwrap();
            self.check(&state)?;
            if state.search.header_retry(path).is_some_and(|t| t.is_some_and(|end| end > Instant::now())) {
                return Err(RateLimited);
            }
        }
        let c = &self.client;
        let scheme = if cfg!(test) { "http" } else { "https" };
        let (port, password) = if path == RC_LOOKUP {
            let (port, token) = c.c.riot_client.as_ref().ok_or(Unavailable)?;
            (*port, token)
        } else {
            (c.c.port, &c.c.password)
        };
        let url = format!("{scheme}://127.0.0.1:{port}{path}");
        let req = match query {
            Some((name, tag)) if matches!(path, RC_LOOKUP | LCU_LOOKUP) => {
                let req = c.http.get(url).query(&[("gameName", name)]);
                if tag.is_empty() { req } else { req.query(&[("tagLine", tag)]) }
            }
            Some((name, "")) => c.http.get(url).query(&[("name", name)]),
            Some((name, tag)) => c
                .http
                .post(url)
                .json(&serde_json::json!([{"gameName":name,"tagLine":tag}])),
            None => c.http.get(url),
        };
        let response = req
            .basic_auth("riot", Some(password))
            .timeout(Duration::from_secs(4))
            .send()
            .map_err(|e| if e.is_timeout() { Timeout } else { Unavailable })?;
        let status = response.status().as_u16();
        match status {
            200 => (),
            401 => return Err(Unauthorized),
            403 => return Err(Forbidden),
            429 => {
                let mut state = self.state.lock().unwrap();
                self.check_scope(&state)?;
                let end = history::retry_at(&response);
                let retry = if let Some(deadline) = state.search.header_retry(path) {
                    deadline
                } else {
                    &mut state.search.retry
                };
                *retry = (*retry).max(Some(end));
                return Err(RateLimited);
            }
            404 => (),
            _ => return Err(Unavailable),
        }
        let mut bytes = vec![];
        response
            .take(4_194_305)
            .read_to_end(&mut bytes)
            .map_err(|_| Timeout)?;
        if bytes.len() > 4_194_304 {
            return Err(Unavailable);
        }
        let body = if status == 200 && path.starts_with("/lol-summoner/v2/summoners/puuid/") {
            serde_json::from_slice::<profile_source::Row>(&bytes).map(|row| row.0)
        } else {
            serde_json::from_slice::<Value>(&bytes)
        };
        if status == 404 {
            return if body.is_ok_and(|v| {
                v["errorCode"] == "ROUTE_NOT_FOUND"
                    || (query.is_some()
                        && v["message"]
                            .as_str()
                            .is_some_and(|m| m.to_ascii_lowercase().contains("no route")))
            }) {
                Ok(None)
            } else {
                Err(NotFound)
            };
        }
        body.map(Some).map_err(|_| Malformed)
    }
    fn me(&self) -> Outcome<Value> {
        let me = self.read("/lol-summoner/v1/current-summoner", None)
            .map_err(|e| if e == Malformed { IdentityUnavailable } else { e })?;
        if !me["puuid"].as_str().is_some_and(roster::ordinary_id) || me["puuid"] != self.owner
            || !roster::consistent_ids(&me, &self.owner)
            || !same_region(&me, &self.client.c.platform_id)
        {
            let changed = me["puuid"].as_str().is_some_and(|id| roster::ordinary_id(id) && id != self.owner)
                || ["platformId", "currentPlatformId"].iter().any(|k| {
                    me[*k].as_str().is_some_and(|r| sgp_base_url(r).is_some()
                        && !same_platform(r, &self.client.c.platform_id))
                });
            if !changed {
                return Err(IdentityUnavailable);
            }
            // A confirmed owner mismatch invalidates all older selections.
            let mut state = self.state.lock().unwrap();
            if self.check_scope(&state).is_ok() {
                state.search.serial += 1;
                state.search.identity_floor = state.search.serial;
            }
            return Err(Stale);
        }
        Ok(me)
    }
}
impl<T> Job<T> {
    fn poll(&mut self) -> Option<Outcome<T>> {
        let rx = self.rx.as_ref()?;
        let result = if !self.session.valid() {
            Err(Stale)
        } else {
            match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return None,
                _ => Err(Unavailable),
            }
        };
        self.rx = None;
        Some(result)
    }
}
pub(super) use core_model::{cn_region, same_platform};

pub(super) fn same_region(v: &Value, r: &str) -> bool {
    same_platform(r, r)
        && ["platformId", "currentPlatformId"].iter().all(|k| {
            v.get(*k).filter(|x| !x.is_null()).is_none_or(|x| {
                x.as_str().is_some_and(|p| {
                    p.is_empty()
                        || same_platform(p, r)
                        || (p.eq_ignore_ascii_case("TENCENT") && cn_region(r).is_some())
                })
            })
        })
}
fn input(n: &str, t: &str) -> bool {
    (!n.is_empty() || !t.is_empty())
        && (n.is_empty() || !n.trim().is_empty())
        && !n.chars().any(profile_source::invalid_char)
        && n.chars().count() <= 128
        && n.len() <= 128
        && t.len() <= 64 && t.chars().count() <= 16
        && t.chars().all(char::is_alphanumeric)
}
fn summoner_name(v: &Value) -> Option<&str> {
    // Legacy SummonerInfo may carry only displayName. Never infer a tag.
    match v.get("gameName") {
        Some(Value::String(n)) if !n.trim().is_empty() => Some(n.trim()),
        None | Some(Value::String(_)) => v["displayName"]
            .as_str()
            .map(str::trim)
            .filter(|n| !n.is_empty()),
        _ => None,
    }
}
fn summoner_shape(v: &Value) -> bool {
    v["puuid"].as_str().is_some_and(|x| !x.trim().is_empty())
        && (profile_source::modern_pair(v).is_some()
            || summoner_name(v).is_some() && v.get("tagLine").is_none_or(Value::is_string))
}
fn candidate(v: &Value, r: &str, source: Source, n: &str, t: &str) -> Option<Player> {
    let id = v["puuid"].as_str()?;
    let friend = source == Source::Friend;
    let (name, tag) = if friend {
        let name = v.get("gameName").unwrap_or(&v["game_name"]).as_str()?;
        let tag = v.get("gameTag").unwrap_or(&v["game_tag"]).as_str()?;
        (name.trim(), tag.trim())
    } else if profile_source::modern_pair(v).is_some() {
        roster::checked_name(v, false)?
    } else {
        let name = if !t.is_empty() && !n.is_empty() {
            v["gameName"].as_str()?.trim()
        } else {
            summoner_name(v)?
        };
        (name, v.get("tagLine").map_or(Some(""), Value::as_str)?.trim())
    };
    if !same_region(v, r)
        || (friend
            && !v
                .get("platformId")
                .unwrap_or(&v["region"])
                .as_str()
                .is_some_and(|x| same_platform(x, r)))
        || !roster::consistent_ids(v, id)
        || !profile_source::riot_name_visible(v)
        || !profile_source::visible(name)
        || !public_identity(id, name)
        || !input(name, tag)
        || (tag.is_empty() && (friend || !t.is_empty()))
    {
        return None;
    }
    if friend
        && ["platformId", "currentPlatformId"].iter().any(|key| {
            v[*key]
                .as_str()
                .is_some_and(|x| x.eq_ignore_ascii_case("TENCENT"))
        })
    {
        return None;
    }
    if !n.is_empty() && !t.is_empty() {
        if name.to_lowercase() != n.to_lowercase() || !tag.eq_ignore_ascii_case(t) {
            return None;
        }
    } else if !name.to_lowercase().contains(&n.to_lowercase())
        || !tag.to_ascii_lowercase().contains(&t.to_ascii_lowercase())
    {
        return None;
    }
    Some(Player {
        puuid: id.into(),
        riot_name: riot_id(name, tag),
        platform: r.into(),
        source,
        profile_icon_id: positive(&v["profileIconId"]),
        level: positive(&v["summonerLevel"]).and_then(|n| n.try_into().ok()),
        private: match v["privacy"].as_str() {
            Some("PRIVATE") => Some(true),
            Some("PUBLIC") => Some(false),
            _ => None,
        },
        last_game_date: millis(&v["lastGameDate"]).filter(|_| v["privacy"] != "PRIVATE"),
    })
}
impl LiveTarget {
    fn batch(
        &self,
        platform: &str,
        cached: &[Arc<(MatchRecord, Details)>],
        archive: &[MatchRecord],
        seen: &HashSet<i64>,
    ) -> Option<Batch> {
        let mut rows = Vec::new();
        let mut stats = Metrics::new();
        let recent = cached.iter().map(|entry| (&entry.0, entry.1.get(&self.id)));
        let saved = archive
            .iter()
            .filter(|m| m.source == "sgp" && m.archived_at > 0)
            .map(|m| (m, None));
        for (m, values) in recent.chain(saved) {
            if !core_model::same_platform(&m.platform_id, &platform)
                || m.game_id <= 0
                || m.game_id == self.game
                || m.game_creation <= 0
                || self.creation > 0 && m.game_creation >= self.creation
                || m.source.eq_ignore_ascii_case("demo")
                || stats.contains_key(&m.game_id)
                || seen.contains(&m.game_id)
            {
                continue;
            }
            let mut matches = m.participants.iter().filter(|q| q.puuid == self.id);
            let Some(q) = matches.next() else { continue };
            if matches.next().is_some()
                || q.game_id != m.game_id
                || !core_model::same_platform(&q.platform_id, &m.platform_id)
                || !public_identity(&self.id, &q.riot_name)
            {
                continue;
            }
            let mut row = m.clone();
            row.archived_at = 0;
            row.participants.retain(|q| q.puuid == self.id);
            rows.push(row);
            let mut entry = Details::new();
            if let Some(v) = values {
                entry.insert(self.id.clone(), v.clone());
            }
            stats.insert(m.game_id, entry);
        }
        if rows.is_empty() {
            return None;
        }
        rows.sort_by_key(|m| std::cmp::Reverse((m.game_creation, m.game_id)));
        let ids = rows.iter().map(|m| m.game_id).collect();
        Some(Batch {
            rows,
            stats,
            ids,
            end: false,
        })
    }
}

impl Job<Batch> {
    fn ready(mut session: Session, batch: Batch) -> Self {
        session.cancelled = Default::default();
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(batch)).unwrap();
        Self {
            session,
            rx: Some(rx),
        }
    }
}

impl BridgeWorker {
    pub fn on_history_ready(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.state
            .lock()
            .unwrap()
            .search
            .wake
            .get_or_insert_with(|| Arc::new(wake));
    }

    pub fn search_players(
        &self,
        account: &str,
        platform: &str,
        name: &str,
        tag: &str,
    ) -> Outcome<Search> {
        self.search_players_in_region(account, platform, None, name, tag)
    }
    pub fn search_players_in_region(
        &self, account: &str, client_platform: &str, target_region: Option<&str>,
        name: &str, tag: &str,
    ) -> Outcome<Search> {
        if name.chars().chain(tag.chars()).any(profile_source::invalid_char) {
            return Err(Invalid);
        }
        submit_region(&self.state, account, client_platform, name.trim(), tag.trim(),
            target_region, self.commands.pages.as_ref().map(Arc::downgrade).unwrap_or_default())
    }
    pub fn player_connection_ready(&self, account: &str, region: &str) -> bool {
        let s = self.state.lock().unwrap();
        s.privacy.current().is_some_and(|c| {
            reachable(region, &c.c.platform_id)
                && s.owner
                    .as_ref()
                    .is_some_and(|(id, r)| id == account && core_model::same_platform(r, &c.c.platform_id))
        })
    }

    pub fn participant_history(
        &self,
        account: &str,
        region: &str,
        id: &str,
        label: &str,
    ) -> Outcome<History> {
        if !roster::ordinary_id(id) || !public_identity(id, label) || account.is_empty() {
            return Err(Invalid);
        }
        let state = self.state.lock().unwrap();
        let client = state.privacy.current().ok_or(Stale)?.clone();
        if !reachable(region, &client.c.platform_id) {
            return Err(Stale);
        }
        state.privacy.manual_access(id).map_err(|_| Hidden)?;
        let player = Player {
            puuid: id.into(),
            platform: region.into(),
            riot_name: label.into(),
            source: Source::Current,
            profile_icon_id: None,
            level: None,
            private: None,
            last_game_date: None,
        };
        let session = Session {
            missing_lcu_route: Default::default(),
            cancelled: Default::default(),
            state: self.state.clone(),
            client,
            owner: account.into(),
            connection: state.connection,
            serial: state.search.serial,
            live: None,
            transient: false,
            attempt: Instant::now(),
            queue: self
                .commands
                .pages
                .as_ref()
                .map(Arc::downgrade)
                .unwrap_or_default(),
        };
        drop(state);
        session.allowed(id)?;
        History::start(session, &player)
    }

    pub fn live_history(&self, account: &str, game: &MatchRecord, id: &str) -> Outcome<History> {
        self.live_history_with_archive(account, game, id, &[])
    }

    pub fn live_history_with_archive(
        &self,
        account: &str,
        game: &MatchRecord,
        id: &str,
        archive: &[MatchRecord],
    ) -> Outcome<History> {
        let archive = if account == id { archive } else { &[] };
        let mut rows = game.participants.iter().filter(|p| p.puuid == id);
        let p = rows.next().ok_or(Forbidden)?;
        let mut s = self.state.lock().unwrap();
        if rows.next().is_some()
            || !public_identity(id, &p.riot_name)
            || (!p.platform_id.is_empty() && !same_platform(&p.platform_id, &game.platform_id))
            || s.scope.as_ref() != Some(&scope(account, game))
            || !s.privacy.live_current(&game.platform_id, id, &p.riot_name)
        {
            return Err(Forbidden);
        }
        s.prune_games();
        let cached = s.games.clone();
        let lease = s.privacy.history_lease(id);
        let reuse = !s.history_paused && (id == account || lease.is_some());
        let mut session = Session {
            missing_lcu_route: Default::default(),
            cancelled: Default::default(),
            state: self.state.clone(),
            client: s.privacy.current().ok_or(Stale)?.clone(),
            owner: account.into(),
            connection: s.connection,
            serial: s.search.serial,
            live: Some(LiveTarget {
                generation: s.generation,
                game: game.game_id,
                creation: game.game_creation,
                id: id.into(),
                name: p.riot_name.clone(),
                tag: p.riot_tag.clone(),
                lease,
                seeded: false,
            }),
            transient: false,
            attempt: Instant::now(),
            queue: self
                .commands
                .pages
                .as_ref()
                .map(Arc::downgrade)
                .unwrap_or_default(),
        };
        drop(s);
        let player = Player {
            puuid: id.into(),
            platform: game.platform_id.clone(),
            riot_name: riot_id(&p.riot_name, &p.riot_tag),
            source: Source::Current,
            profile_icon_id: None,
            level: None,
            private: None,
            last_game_date: None,
        };
        session.allowed(id)?;
        let seed = session
            .live
            .as_ref()
            .filter(|_| reuse)
            .and_then(|live| live.batch(&game.platform_id, &cached, archive, &HashSet::new()));
        let cached_batch = seed.is_some();
        let job = if let Some(batch) = seed {
            let live = session.live.as_mut().unwrap();
            live.seeded = true;
            session.allowed(id)?;
            Job::ready(session, batch)
        } else {
            let target = player.clone();
            session.launch(false, move |s| s.matches(&target, 0))?
        };
        Ok(History {
            refreshing: false,
            staged: None,
            refreshed_batch: None,
            last_refreshed: false,
            timeline_lease: Default::default(),
            cached_batch,
            job,
            player,
            id: id.into(),
            offset: 0,
            ended: false,
            header: None,
            header_failure: None,
            stats: Default::default(),
            details: Vec::new(),
            attempted: Default::default(),
            terminal: None,
            batches: Default::default(),
            seen: Default::default(),
        })
    }
}
#[cfg(test)]
fn submit(
    state: &history::Shared,
    account: &str,
    platform: &str,
    n: &str,
    t: &str,
) -> Outcome<Search> {
    submit_region(state, account, platform, n, t, None, Default::default())
}
fn submit_region(
    state: &history::Shared, account: &str, platform: &str, n: &str, t: &str,
    target: Option<&str>, queue: std::sync::Weak<mpsc::SyncSender<older::Work>>,
) -> Outcome<Search> {
    let target = match target {
        Some(r) if same_platform(platform, r) => Some(platform.to_owned()),
        Some(r) if same_cn_cluster(platform, r) => cn_region(r),
        Some(_) => return Err(Stale),
        None => None,
    };
    if !input(n, t)
        || account.is_empty()
        || platform.is_empty()
        || platform.eq_ignore_ascii_case("TENCENT")
    {
        return Err(Invalid);
    }
    let s = state.lock().unwrap();
    let client = s.privacy.current().ok_or(Unavailable)?.clone();
    if !core_model::same_platform(&client.c.platform_id, &platform) {
        return Err(Stale);
    }
    let session = Session {
        missing_lcu_route: Default::default(),
        cancelled: Default::default(),
        queue,
        state: state.clone(),
        client,
        owner: account.into(),
        connection: s.connection,
        serial: s.search.serial,
        live: None,
        transient: true,
        attempt: Instant::now(),
    };
    drop(s);
    let (n, t) = (n.to_owned(), t.to_owned());
    let job = session.launch(true, move |ctx| {
        let me = ctx.me()?;
        let r = &ctx.client.c.platform_id;
        if target.as_deref().is_some_and(|v| !same_platform(v, r)) {
            let mut players = ctx.riot_players(&n, &t, target.as_deref())?;
            let mut seen = HashSet::new();
            players.retain(|p| same_platform(&p.platform, target.as_deref().unwrap()) && seen.insert(p.puuid.clone()));
            ctx.me()?;
            return Ok(Results { players, warning: None });
        }
        // A complete Riot ID already verified by current-summoner is unique.
        if !n.is_empty()
            && !t.is_empty()
            && let Some(player) = candidate(&me, r, Source::Current, &n, &t)
        {
            let mut players = vec![player];
            if target.is_none() && cn_region(r).is_some() {
                players.extend(ctx.alias_players(&[me], &n, &t, None, true)?
                    .into_iter().filter(|p| !same_platform(&p.platform, r)));
                ctx.me()?;
            }
            return Ok(Results { players, warning: None });
        }
        let mut players = vec![];
        let mut warning = None;
        if let Some(p) = candidate(&me, r, Source::Current, &n, &t) {
            players.push(p);
        }
        let mut local_aliases = Vec::new();
        let mut hits = vec![];
        if !n.is_empty() {
            hits = ctx.riot_players(&n, &t, target.as_deref())?;
            let paths: &[&str] = if t.is_empty() {
                &["/lol-summoner/v1/summoners"]
            } else {
                &[LCU_LOOKUP, "/lol-summoner/v1/summoners/aliases"]
            };
            for &path in paths {
                if !hits.is_empty() { break; }
                warning = None;
                let rows = match ctx.read(path, Some((&n, &t))) {
                    Ok(Value::Array(rows)) => rows,
                    Ok(row) => vec![row],
                    Err(NotFound) => continue,
                    Err(e @ (Unavailable | Malformed | Timeout)) => {
                        warning = Some(e);
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                let mut aliases = Vec::new();
                for v in rows {
                    if cn_region(r).is_some() && (target.is_none() || path == LCU_LOOKUP)
                        && v["puuid"].is_string() && !summoner_shape(&v)
                    {
                        aliases.push(v);
                        continue;
                    }
                    if !summoner_shape(&v) || !t.is_empty() && profile_source::modern_pair(&v).is_none() {
                        warning = Some(Malformed);
                        continue;
                    }
                    let source = if t.is_empty() { Source::Name } else { Source::Alias };
                    if let Some(p) = candidate(&v, r, source, &n, &t) {
                        if source == Source::Alias && target.is_none() && cn_region(r).is_some() {
                            local_aliases.push(v);
                        }
                        hits.push(p);
                    }
                }
                if !aliases.is_empty() {
                    hits.extend(ctx.alias_players(&aliases, &n, &t, target.as_deref(), false)?);
                }
            }
        }
        if !hits.is_empty() {
            players.extend(hits);
        } else {
            match ctx.read("/lol-chat/v1/friends", None) {
                Ok(Value::Array(rows)) => {
                    // The app merges local matches independently of this lookup.
                    if t.is_empty() && warning == Some(Unavailable) {
                        warning = None;
                    }
                    for v in rows {
                        if let Some(p) = candidate(&v, r, Source::Friend, &n, &t) {
                            players.push(p)
                        }
                    }
                }
                Err(e @ (Unauthorized | Forbidden | RateLimited)) => return Err(e),
                Err(Stale) => return Err(Stale),
                _ if !players.is_empty() || warning.is_some() => (),
                _ => warning = Some(FriendsUnavailable),
            }
        }
        if target.is_none() && cn_region(r).is_some() {
            // Current, name and friend hits may have bypassed the alias service.
            local_aliases.extend(players.iter()
                .filter(|p| p.source != Source::Alias && same_platform(&p.platform, r))
                .map(|p| {
                    let (name, tag) = p.riot_name.split_once('#').unwrap_or((&p.riot_name, ""));
                    serde_json::json!({"puuid":p.puuid,"gameName":name,"tagLine":tag})
                }));
            players.extend(ctx.alias_players(&local_aliases, &n, &t, None, true)?);
        }
        if t.is_empty() && !players.is_empty() {
            warning = None;
        }
        ctx.me()?;
        players.retain(|p| target.as_deref().is_none_or(|r| same_platform(r, &p.platform)));
        let players = merge_players(players);
        Ok(Results { players, warning })
    })?;
    Ok(Search {
        job,
        choices: vec![],
        used: HashSet::new(),
    })
}
impl Search {
    pub fn valid(&self) -> bool {
        self.job.session.valid()
    }
    pub fn poll(&mut self) -> Option<Outcome<Results>> {
        let mut result = self.job.poll()?;
        if let Ok(rows) = &mut result {
            let mut st = self.job.session.state.lock().unwrap();
            if self.job.session.check(&st).is_err() { return Some(Err(Stale)); }
            for p in &mut rows.players { st.search.previews.remember(p); }
            self.choices = rows.players.clone()
        }
        Some(result)
    }
    pub fn history(&mut self, player: &Player) -> Outcome<History> {
        let key = (player.puuid.clone(), core_model::canonical_platform_key(&player.platform));
        if !self.choices.contains(player) || self.used.contains(&key) {
            return Err(Forbidden);
        }
        let p = player.clone();
        let ctx = &self.job.session;
        ctx.allowed(&p.puuid)?;
        let mut session = ctx.clone();
        session.missing_lcu_route = Default::default();
        session.transient = false;
        let history = History::start(session, player)?;
        self.used.insert(key);
        Ok(history)
    }
}

impl History {
    fn start(session: Session, player: &Player) -> Outcome<Self> {
        let p = player.clone();
        let job = session.launch(false, move |s| s.matches(&p, 0))?;
        Ok(History {
            refreshing: false,
            staged: None,
            refreshed_batch: None,
            last_refreshed: false,
            timeline_lease: Default::default(),
            job,
            id: player.puuid.clone(),
            cached_batch: false,
            player: player.clone(),
            offset: 0,
            ended: false,
            header: None,
            header_failure: None,
            stats: Default::default(),
            details: Vec::new(),
            attempted: Default::default(),
            terminal: None,
            batches: Default::default(),
            seen: Default::default(),
        })
    }
}
// Only transport, route and decoding failures may cross a source boundary.
fn preferred<T>(prefer_sgp: bool, regional: impl FnOnce() -> Outcome<T>, local: impl FnOnce() -> Outcome<T>) -> Outcome<T> {
    fn fallback<T>(result: Outcome<T>, other: impl FnOnce() -> Outcome<T>) -> Outcome<T> {
        match result {
            Err(NotFound | Unavailable | Timeout | Malformed) => other(),
            value => value,
        }
    }
    if prefer_sgp { fallback(regional(), local) } else { fallback(local(), regional) }
}

impl Session {
    fn allowed(&self, id: &str) -> Outcome<()> {
        self.resource_allowed(id, true)
    }
    fn resource_allowed(&self, id: &str, history: bool) -> Outcome<()> {
        let s = self.state.lock().unwrap();
        self.check(&s)?;
        if s.expired.contains(id) {
            return Err(Unauthorized);
        }
        if history && s.denied.contains(id) {
            return Err(Forbidden);
        }
        if s.privacy.revoked_since(id, self.attempt) {
            return Err(Hidden);
        }
        if history && s.search.retry.is_some_and(|t| t > Instant::now()) {
            return Err(RateLimited);
        }
        match s.privacy.manual_access(id) {
            Err(older::Error::Hidden) => Err(Hidden),
            Err(older::Error::Refused | older::Error::Forbidden) => Err(Forbidden),
            Err(older::Error::LoginExpired) => Err(Unauthorized),
            Err(older::Error::RateLimited) => Err(RateLimited),
            Err(_) => Err(Stale),
            Ok(()) => Ok(()),
        }
    }
    fn verify_owner(&self) -> Outcome<()> {
        self.me().map(|_| ()).map_err(|e| match e {
            Stale | Unauthorized | Forbidden | RateLimited => e,
            _ => IdentityUnavailable,
        })
    }
    fn summary_error(&self, id: &str, expiry: i64, err: &(dyn std::error::Error + 'static)) -> Error {
        let mut st = self.state.lock().unwrap();
        if self.check_scope(&st).is_err() {
            return Stale;
        }
        if st.throttle(err) {
            return RateLimited;
        }
        if err.is::<MissingSummaryRoute>() {
            return NotFound;
        }
        if let Some(status) = history::denial(err) {
            st.deny(id, status, expiry);
            if status == 401 {
                Unauthorized
            } else {
                Forbidden
            }
        } else {
            Unavailable
        }
    }

    fn matches(&self, p: &Player, start: usize) -> Outcome<Batch> {
        self.allowed(&p.puuid)?;
        let remote = !same_platform(&self.client.c.platform_id, &p.platform);
        if remote && !same_cn_cluster(&self.client.c.platform_id, &p.platform) {
            return Err(Stale);
        }
        let warm = self.state.lock().unwrap().sgp_until > now()
            && same_platform(&self.client.c.platform_id, &p.platform);
        let prefer = self.state.lock().unwrap().prefer_sgp;
        let direct = remote || !self.state.lock().unwrap().cooling_down() && (prefer || (start > 0 && self.missing_lcu_route.load(Ordering::Acquire)))
            && self.queue.upgrade().is_some()
            && sgp_base_url(&p.platform).is_some();
        if !(warm && direct) {
            self.verify_owner()?;
            self.allowed(&p.puuid)?;
        }
        let lcu = || {
            let result = self.read_route(
                &format!(
                    "/lol-match-history/v1/products/lol/{}/matches?begIndex={start}&endIndex={}",
                    p.puuid,
                    start + 19
                ),
                None,
            );
            if matches!(result, Err(Forbidden | Unauthorized)) {
                let mut s = self.state.lock().unwrap();
                self.check_scope(&s)?;
                s.deny(
                    &p.puuid,
                    if matches!(result, Err(Forbidden)) {
                        403
                    } else {
                        401
                    },
                    0,
                );
            }
            result
        };
        let mut result = if direct { Ok(None) } else { lcu() };
        if matches!(result, Ok(None))
            && sgp_base_url(&p.platform).is_some()
            && let Some(queue) = self.queue.upgrade()
        {
            let (tx, rx) = mpsc::channel();
            let deadline = Instant::now() + Duration::from_secs(15);
            let mut work = older::Work::Lookup(Summary {
                region: p.platform.clone(),
                session: self.clone(),
                id: p.puuid.clone(),
                start,
                deadline,
                tx,
            });
            // Retry only the unsent SUMMARY. Returning Busy would replay LCU.
            loop {
                self.allowed(&p.puuid)?;
                if Instant::now() >= deadline {
                    return Err(Timeout);
                }
                match queue.try_send(work) {
                    Ok(()) => break,
                    Err(mpsc::TrySendError::Disconnected(_)) => return Err(Unavailable),
                    Err(mpsc::TrySendError::Full(pending)) => {
                        work = pending;
                        thread::sleep(Duration::from_millis(25));
                    }
                }
            }
            let response = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap_or(Err(Timeout));
            if direct && self.live.is_none() && matches!(response, Err(NotFound | Unavailable)) {
                let state = self.state.lock().unwrap();
                self.check(&state)?;
                self.missing_lcu_route.store(false, Ordering::Release);
            }
            if !remote && direct && matches!(response, Err(NotFound | Unavailable | Timeout | Malformed)) {
                self.allowed(&p.puuid)?;
                result = lcu();
            } else {
                let batch = response.map_err(|e| if e == NotFound { Unavailable } else { e })?;
                self.verify_owner()?;
                self.allowed(&p.puuid)?;
                // Only a missing LCU route in this same paginated lookup permits a shortcut.
                if !direct {
                    self.missing_lcu_route.store(true, Ordering::Release);
                }
                return Ok(batch);
            }
        }
        let data = result?.ok_or(Unavailable)?;
        self.verify_owner()?;
        self.allowed(&p.puuid)?;
        if !page_disclosed(&data) || !page_disclosed(&data["games"]) {
            return Err(Hidden);
        }
        let raw = data["games"]["games"].as_array().ok_or(Malformed)?;
        if raw.len() > MAX_HISTORY_ROWS
            || (raw.is_empty() && data["games"].get("gameCount").is_some_and(|v| v != 0))
        {
            return Err(Malformed);
        }
        let meta: PageMeta =
            serde_json::from_value(data["games"].clone()).map_err(|_| Malformed)?;
        let (rows, stats) = parse_matches(&data, p)?;
        Ok(Batch {
            rows,
            stats,
            ids: raw
                .iter()
                .map(|g| pick::number(&g["gameId"]).unwrap_or_default())
                .collect(),
            end: meta.ended(start, raw.len()),
        })
    }
}
pub(super) struct Summary {
    region: String,
    deadline: Instant,
    session: Session,
    id: String,
    start: usize,
    tx: mpsc::Sender<Outcome<Batch>>,
}
impl Summary {
    pub(super) fn run_with_storage(self, db: Result<Storage>) {
        match db {
            Ok(db) => self.run(&db),
            Err(_) => {
                let _ = self.tx.send(Err(Unavailable));
            }
        }
    }
    pub(super) fn run(self, db: &Storage) {
        let _ = self.tx.send(self.fetch(db));
    }
    fn fetch(&self, db: &Storage) -> Outcome<Batch> {
        let ctx = &self.session;
        ctx.check(&ctx.state.lock().unwrap())?;
        let region = &self.region;
        let cache = db
            .load_valid_session_cache(now())
            .map_err(|_| Unavailable)?
            .ok_or(Unavailable)?;
        if !reachable(&cache.platform_id, region) {
            return Err(Stale);
        }
        let expiry = cache.expires_at;
        ctx.allowed(&self.id)?;
        let client = ctx.sgp(cache)?;
        if now() >= expiry { return Err(Unauthorized); }
        if Instant::now() >= self.deadline {
            return Err(Timeout);
        }
        if ctx.state.lock().unwrap().cooling_down() { return Err(RateLimited); }
        let (games, end) = routes::retry(|| {
            if Instant::now() >= self.deadline { return Err("查询超时".into()); }
            if now() >= expiry { return Err("会话已过期".into()); }
            client.fetch_range_for(region, &self.id, self.start, 20)
        })
        .map_err(|err| {
            let e = ctx.summary_error(&self.id, expiry, err.as_ref());
            if now() >= expiry && !matches!(e, Forbidden | RateLimited | Stale) { Unauthorized } else { e }
        })?;
        ctx.allowed(&self.id)?;
        if now() >= expiry { return Err(Unauthorized); }
        if games.len() > MAX_HISTORY_ROWS {
            return Err(Malformed);
        }
        decode_summary(region, &self.id, games, end)
    }
}

fn decode_summary(region: &str, id: &str, games: Vec<Box<serde_json::value::RawValue>>, end: bool) -> Outcome<Batch> {
    let mut records = Vec::new();
    let mut stats = Metrics::new();
    let mut positions = Vec::with_capacity(games.len());
    'games: for raw in &games {
        let body: Value = serde_json::from_str(raw.get()).map_err(|_| Malformed)?;
        let info = body
            .get("json")
            .or_else(|| body.get("info"))
            .unwrap_or(&body);
        positions.push(pick::number(&info["gameId"]).unwrap_or_default());
        if !disclosed(info) || !disclosed(&body) || !disclosed(&body["metadata"]) {
            continue;
        }
        let published = info["participants"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for row in published.iter().filter(|p| p["puuid"] == id) {
            if !disclosed(row) {
                continue 'games;
            }
            if !same_region(row, region) {
                continue 'games;
            }
        }
        let mut m = match older::checked_match(region, id, raw.get().as_bytes()) {
            Ok(m) => m,
            Err(older::Error::CrossRegion) => continue,
            Err(_) => continue,
        };
        let mut ids = HashSet::new();
        if !m.participants.iter().all(|q| ids.insert(q.puuid.clone())) {
            continue;
        }
        m.participants.retain(|q| {
            q.puuid == id
                || (public_identity(&q.puuid, &q.riot_name)
                    && profile_source::visible(&q.riot_name)
                    && q.champion_id > 0
                    && q.team_id > 0
                    && published
                        .iter()
                        .any(|row| row["puuid"] == q.puuid && participant_visible(row)))
        });
        if !m.participants.iter().any(|q| q.puuid == id) {
            continue;
        }
        m.archived_at = 0;
        if stats.contains_key(&m.game_id) { continue; }
        stats.insert(m.game_id, metrics(&m, &body));
        records.push(m);
    }
    Ok(Batch {
        stats,
        ids: positions,
        rows: records,
        end,
    })
}
impl History {
    // Matches the archive reader's key, but these rows live only in this lookup.
    fn key(&self, game: i64, uid: &str) -> String {
        let region = &self.player.platform;
        format!("{}:{region}:{game}:{uid}", region.len())
    }
    fn save_metrics(&mut self, game: i64, values: core_model::Details) {
        for (id, row) in values {
            let key = self.key(game, &id);
            self.stats.get_mut().insert(key, row);
        }
    }
    pub fn stats(&self) -> std::cell::Ref<'_, core_model::Details> {
        self.stats.borrow()
    }
    pub fn prune<'a>(&mut self, games: impl IntoIterator<Item = &'a mut MatchRecord>) {
        let ctx = &self.job.session;
        let state = ctx.state.lock().unwrap();
        for game in games {
            game.participants.retain(|p| {
                let keep = p.puuid == self.id
                    || (!state.denied.contains(&p.puuid)
                        && !state.expired.contains(&p.puuid)
                        && !state.privacy.revoked_since(&p.puuid, ctx.attempt)
                        && state.privacy.manual_access(&p.puuid).is_ok());
                if !keep {
                    self.stats
                        .borrow_mut()
                        .remove(&self.key(game.game_id, &p.puuid));
                }
                keep
            });
        }
    }
    pub fn needs_detail(&self, game: i64) -> bool {
        game > 0 && self.seen.contains(&game) && !self.attempted.contains(&game)
    }
    pub fn expand(&mut self, game: i64) -> Outcome<()> {
        self.access()?;
        if !self.seen.contains(&game) || game <= 0 {
            return Err(Invalid);
        }
        if self.attempted.contains(&game) {
            return Ok(());
        }
        let p = self.player.clone();
        let job = self.job.session.clone().background(move |ctx| {
            ctx.allowed(&p.puuid)?;
            let remote = !same_platform(&ctx.client.c.platform_id, &p.platform);
            let regional = || {
                ctx.allowed(&p.puuid)?;
                if ctx.state.lock().unwrap().cooling_down() { return Err(RateLimited); }
                let client = ctx.cached_sgp()?;
                if ctx.state.lock().unwrap().cooling_down() { return Err(RateLimited); }
                let raw = client.game_summary(&p.platform, game)
                    .map_err(|err| ctx.summary_error(&p.puuid, client.session.expires_at, err.as_ref()))?;
                ctx.verify_owner()?;
                ctx.allowed(&p.puuid)?;
                let mut batch = decode_summary(&p.platform, &p.puuid, vec![raw], true)?;
                let record = batch.rows.pop().filter(|m| m.game_id == game).ok_or(Malformed)?;
                Ok((record, batch.stats))
            };
            if remote { return regional(); }
            let local = || {
                ctx.allowed(&p.puuid)?;
                let reply = ctx.read(&format!("/lol-match-history/v1/games/{game}"), None);
                if let Err(e @ (Unauthorized | Forbidden)) = reply {
                    let mut state = ctx.state.lock().unwrap();
                    ctx.check_scope(&state)?;
                    state.deny(&p.puuid, if e == Unauthorized { 401 } else { 403 }, 0);
                    return Err(e);
                }
                let raw = reply?;
                ctx.verify_owner()?;
                ctx.allowed(&p.puuid)?;
                if num(&raw, "gameId") != game {
                    return Err(Malformed);
                }
                check_detail_access(&raw, &p.puuid, &p.platform)?;
                let data = serde_json::json!({"games":{"games":[raw]}});
                let (mut matches, stats) = parse_matches(&data, &p)?;
                Ok((matches.pop().ok_or(Malformed)?, stats))
            };
            let (prefer, available) = {
                let st = ctx.state.lock().unwrap();
                (st.prefer_sgp, !st.cooling_down() && sgp_base_url(&p.platform).is_some()
                    && ctx.queue.upgrade().is_some())
            };
            if available { preferred(prefer, regional, local) } else { local() }
        })?;
        self.details.push((game, job));
        self.attempted.insert(game);
        Ok(())
    }
    pub fn poll_detail(&mut self, games: &mut [MatchRecord]) -> Option<Outcome<()>> {
        self.poll_game_detail(games).map(|(_, result)| result)
    }
    pub fn poll_game_detail(&mut self, games: &mut [MatchRecord]) -> Option<(i64, Outcome<()>)> {
        let (i, reply) = self
            .details
            .iter_mut()
            .enumerate()
            .find_map(|(i, (_, job))| job.poll().map(|r| (i, r)))?;
        let (id, _) = self.details.swap_remove(i);
        let access = self.access();
        let result = reply.and_then(|(game, stats)| {
            access?;
            let old = games
                .iter_mut()
                .find(|m| {
                    m.game_id == game.game_id
                        && core_model::same_platform(&m.platform_id, &game.platform_id)
                        && m.game_creation == game.game_creation
                })
                .ok_or(Malformed)?;
            if game.participants.len() <= 1 {
                return Err(Malformed);
            }
            if game.participants.len() > old.participants.len() {
                for (id, values) in stats {
                    self.save_metrics(id, values);
                }
                *old = game;
                self.prune(games);
            }
            Ok(())
        });
        if retry_detail(&result) && (access.is_ok() || retry_detail(&access)) {
            self.attempted.remove(&id);
        }
        Some((id, result))
    }

    // Data errors and confirmed account changes must never cause an automatic replay.
    pub fn binding_changed(&self) -> bool {
        let ctx = &self.job.session;
        let s = ctx.state.lock().unwrap();
        ctx.serial >= s.search.identity_floor
            && s.owner
                .as_ref()
                .is_some_and(|(a, r)| a == &ctx.owner && core_model::same_platform(r, &ctx.client.c.platform_id))
            && (s.connection != ctx.connection
                || !s.privacy.manual_current(ctx.attempt, &ctx.client)
                || ctx.live.as_ref().is_some_and(|live| {
                    s.generation != live.generation
                        || s.privacy.history_lease(&live.id) != live.lease
                }))
    }

    pub fn matches_selection(&self, worker: &BridgeWorker, owner: &str, player: &Player) -> bool {
        let ctx = &self.job.session;
        Arc::ptr_eq(&worker.state, &ctx.state)
            && ctx.owner == owner
            && ctx.live.is_none()
            && &self.player == player
            && self.valid()
    }

    pub fn matches_live(
        &self,
        worker: &BridgeWorker,
        owner: &str,
        game: &MatchRecord,
        id: &str,
    ) -> bool {
        let ctx = &self.job.session;
        let Some(live) = &ctx.live else { return false };
        let mut rows = game.participants.iter().filter(|p| p.puuid == id);
        Arc::ptr_eq(&worker.state, &ctx.state)
            && ctx.owner == owner
            && self.id == id
            && core_model::same_platform(&self.player.platform, &game.platform_id)
            && live.game == game.game_id
            && rows.next().is_some_and(|p| {
                p.riot_name == live.name
                    && p.riot_tag == live.tag
                    && (p.platform_id.is_empty() || core_model::same_platform(&p.platform_id, &game.platform_id))
            })
            && rows.next().is_none()
            && matches!(self.access(), Ok(()) | Err(RateLimited))
    }

    pub fn valid(&self) -> bool {
        self.access().is_ok()
    }
    pub fn access(&self) -> Outcome<()> {
        if let Some(e) = self.terminal {
            return Err(e);
        }
        self.job.session.allowed(&self.id)
    }
    pub fn refresh(&mut self) -> Outcome<()> {
        if self.pending() { return Err(Busy); }
        self.access()?;
        let p = self.player.clone();
        let start = self.staged.as_ref().map_or(0, |b| b.ids.len());
        self.job = self.job.session.clone().launch(false, move |s| s.matches(&p, start))?;
        self.refreshing = true;
        Ok(())
    }
    pub fn refreshing(&self) -> bool { self.refreshing }
    pub fn last_refreshed(&self) -> bool { self.last_refreshed }

    pub fn poll(&mut self) -> Option<Outcome<Vec<MatchRecord>>> {
        let result = match self.refreshed_batch.take() {
            Some(batch) => Ok(batch),
            None => {
                let result = self.job.poll()?;
                match result {
                    Ok(mut batch) if self.refreshing => {
                        let had_prior = !self.seen.is_empty();
                        let more = had_prior && !batch.end && !batch.ids.is_empty()
                            && !batch.ids.iter().any(|id| self.seen.contains(id));
                        if let Some(mut prior) = self.staged.take() {
                            if more && prior.ids.ends_with(&batch.ids) {
                                self.staged = Some(prior);
                                self.refreshing = false;
                                self.last_refreshed = true;
                                return Some(Err(Malformed));
                            }
                            prior.ids.append(&mut batch.ids);
                            prior.rows.append(&mut batch.rows);
                            prior.stats.extend(batch.stats);
                            prior.end = batch.end;
                            batch = prior;
                        }
                        if more {
                            self.staged = Some(batch);
                            self.refreshing = false;
                            self.last_refreshed = true;
                            return self.refresh().err().map(Err);
                        }
                        self.header = None;
                        Ok(batch)
                    }
                    other => other,
                }
            }
        };
        let result = match result {
            Ok(batch) if self.refreshing => {
                self.header();
                if self.header.as_ref().is_some_and(HeaderRequest::pending) {
                    self.refreshed_batch = Some(batch);
                    return None;
                }
                match self.header_error() {
                    Some(Hidden) if self.player.private == Some(true) => Err(Hidden),
                    Some(Stale) => Err(Stale),
                    _ => Ok(batch),
                }
            }
            other => other,
        };
        self.last_refreshed = std::mem::take(&mut self.refreshing);
        if let Err(e @ (Unauthorized | Forbidden | Hidden | Stale)) = result {
            self.terminal = Some(e);
        }
        let cached = std::mem::take(&mut self.cached_batch);
        let page = result.and_then(
            |Batch {
                 mut rows,
                 ids,
                 end,
                 mut stats,
             }| {
                self.job.session.allowed(&self.id)?;
                let overlap = ids.iter().any(|id| self.seen.contains(id));
                rows.retain(|m| self.seen.insert(m.game_id));
                for row in &rows {
                    if let Some(values) = stats.remove(&row.game_id) {
                        self.save_metrics(row.game_id, values);
                    }
                }
                self.prune(&mut rows);
                let ctx = &self.job.session;
                if !cached && !same_platform(&self.player.platform, &ctx.client.c.platform_id) {
                    let mut state = ctx.state.lock().unwrap();
                    ctx.check(&state)?;
                    for game in &rows {
                        state.timeline.grant_search(game, &self.id, &self.timeline_lease, ctx.attempt);
                    }
                }
                // Live and archive rows carry no server positions, even after sorting.
                if self.last_refreshed {
                    if self.offset == 0 || !overlap && end {
                        self.offset = ids.len();
                        self.ended = end;
                    } else {
                        self.offset += rows.len();
                    }
                } else if !cached {
                    self.offset += ids.len();
                    self.ended = ids.is_empty() || end || !self.batches.insert(ids);
                }
                Ok(rows)
            },
        );
        // One click may need to traverse pages already visible from the live snapshot.
        if !self.last_refreshed && !self.ended
            && self.job.session.live.as_ref().is_some_and(|l| l.seeded)
            && matches!(&page, Ok(rows) if rows.is_empty())
        {
            return self.more().err().map(Err);
        }
        Some(page)
    }
    pub fn ended(&self) -> bool {
        self.ended
    }
    pub fn pending(&self) -> bool {
        self.refreshing || self.job.rx.is_some()
    }
    // The live loader may have published more rows since the click.
    pub fn refresh_live(&mut self) -> bool {
        let ctx = &self.job.session;
        let Some(live) = ctx.live.as_ref().filter(|live| live.seeded) else {
            return false;
        };
        if self.pending() || self.ended || self.access().is_err() {
            return false;
        }
        let cached = {
            let mut st = ctx.state.lock().unwrap();
            st.prune_games();
            st.games.clone()
        };
        let Some(batch) = live.batch(&self.player.platform, &cached, &[], &self.seen) else {
            return false;
        };
        self.cached_batch = true;
        self.job = Job::ready(ctx.clone(), batch);
        true
    }

    pub fn more(&mut self) -> Outcome<()> {
        if self.staged.is_some() { return self.refresh(); }
        if self.ended {
            return Err(Invalid);
        }
        if self.pending() {
            return Err(Busy);
        }
        self.access()?;
        if self.refresh_live() {
            return Ok(());
        }
        let session = self.job.session.clone();
        let p = self.player.clone();
        let start = self.offset;
        self.job = session.launch(false, move |s| s.matches(&p, start))?;
        Ok(())
    }
}
fn participant_visible(v: &Value) -> bool { disclosed(v) }
pub(super) fn disclosed(v: &Value) -> bool {
    disclosure_allowed(v, roster::name_visible(v))
}
fn disclosure_allowed(v: &Value, name_visible: bool) -> bool {
    name_visible && v.get("private").is_none_or(|x| x == false)
        && v.get("visibility").is_none_or(|x| x == "VISIBLE")
        && ["privacy", "profilePrivacy"]
            .iter()
            .all(|k| v.get(*k).is_none_or(|x| x.is_null() || x == "PUBLIC"))
        && v.get("isPrivate").is_none_or(|x| x.is_null() || x == false)
}
fn page_disclosed(v: &Value) -> bool {
    // Page envelopes carry no Riot ID to validate the legacy unnamed flag against.
    if v["unnamed"] == true {
        disclosure_allowed(v, roster::visibility_matches(v, |key, _| key == "unnamed"))
    } else {
        disclosed(v)
    }
}
fn valid_result(game: &Value, stats: &Value) -> bool {
    stats["win"].is_boolean()
        || matches!(
            match_result(game, game, stats),
            core_model::ParticipantResult::Abort | core_model::ParticipantResult::Remake
        )
}
fn parse_matches(data: &Value, p: &Player) -> Outcome<(Vec<MatchRecord>, Metrics)> {
    decode_matches(data, p, |_| {})
}
fn decode_matches(data: &Value, p: &Player, mut accept: impl FnMut(&Value)) -> Outcome<(Vec<MatchRecord>, Metrics)> {
    if [data, &data["games"]].into_iter().any(|v| !page_disclosed(v)) {
        return Err(Hidden);
    }
    let mut measured = Metrics::new();
    if !same_region(data, &p.platform)
        || !same_region(&data["games"], &p.platform)
        || [data, &data["games"]]
            .iter()
            .any(|v| v.get("puuid").is_some_and(|x| x != &p.puuid))
    {
        return Err(Stale);
    }
    let rows = data["games"]["games"].as_array().ok_or(Malformed)?;
    let mut out = vec![];
    if rows.len() > MAX_HISTORY_ROWS { return Err(Malformed); }
    for game in rows {
        if !profile_source::local_region(game, &p.platform) || !disclosed(game) {
            continue;
        }
        if game["participantIdentities"].as_array().is_none_or(|ids| {
            ids.iter()
                .filter(|i| i["player"]["puuid"] == p.puuid)
                .count()
                != 1
        }) {
            continue;
        }
        let Some(identity) = game["participantIdentities"]
            .as_array()
            .and_then(|ids| ids.iter().find(|i| i["player"]["puuid"] == p.puuid))
        else {
            continue;
        };
        let player = &identity["player"];
        if !profile_source::local_region(player, &p.platform)
            || !disclosed(player)
            || !roster::consistent_ids(player, &p.puuid)
            || player["gameName"]
                .as_str()
                .is_some_and(|n| !profile_source::visible(n))
            || !disclosed(identity)
        {
            continue;
        }
        let Some(id) = identity["participantId"].as_u64().filter(|i| *i > 0) else {
            continue;
        };
        let Some(row) = game["participants"]
            .as_array()
            .and_then(|rs| rs.iter().find(|v| v["participantId"] == id))
        else {
            continue;
        };
        if row.get("puuid").is_some_and(|id| id != &p.puuid)
            || !same_region(row, &p.platform)
            || !disclosed(row)
            || !roster::consistent_ids(row, &p.puuid)
            || !disclosed(&row["stats"])
            || row["stats"].get("puuid").is_some_and(|x| x != &p.puuid)
            || pick::number(&game["gameId"]).unwrap_or_default() == 0
        {
            continue;
        }
        let mut stats = row["stats"].as_object().cloned().map(Value::Object).unwrap_or_else(|| serde_json::json!({}));
        for key in ["teamId", "championId", "spell1Id", "spell2Id"] {
            stats[key] = row[key].clone()
        }
        for key in ["placement", "playerSubteamId", "subteamId", "subTeamId"] {
            if let Some(value) = row.get(key) {
                stats[key] = value.clone();
            }
        }
        stats["puuid"] = p.puuid.clone().into();
        let (name, tag) = public_name(player, false);
        if profile_source::visible(name) {
            stats["riotIdGameName"] = name.into();
            stats["riotIdTagline"] = tag.into();
        }
        let mut raw = game.clone();
        let ids = game["participantIdentities"].as_array().unwrap();
        let rows = game["participants"].as_array().unwrap();
        if rows.iter().filter(|r| r["participantId"] == id).count() != 1
            || ids.iter().filter(|r| r["participantId"] == id).count() != 1
        {
            continue;
        }
        let mut members = vec![stats];
        for identity in ids {
            let peer = &identity["player"];
            let Some(uid) = peer["puuid"].as_str() else {
                continue;
            };
            let seat = num(identity, "participantId");
            if uid == p.puuid
                || seat <= 0
                || !profile_source::identity(uid)
                || ids
                    .iter()
                    .filter(|i| i["player"]["puuid"] == uid || i["participantId"] == seat)
                    .count()
                    != 1
            {
                continue;
            }
            let mut candidates = rows.iter().filter(|r| r["participantId"] == seat);
            let Some(r) = candidates.next() else { continue };
            let (name, tag) = public_name(peer, false);
            if candidates.next().is_some()
                || !profile_source::visible(name)
                || num(r, "teamId") <= 0
                || num(r, "championId") <= 0
                || !valid_result(game, &r["stats"])
                || [identity, peer, r, &r["stats"]].iter().any(|v| {
                    !participant_visible(v)
                        || !profile_source::local_region(v, &p.platform)
                        || v.get("puuid").is_some_and(|x| x != uid)
                        || !roster::consistent_ids(v, uid)
                })
            {
                continue;
            }
            if !r["stats"].is_object() { continue; }
            let mut member = r["stats"].clone();
            for key in ["teamId", "championId", "spell1Id", "spell2Id"] {
                member[key] = r[key].clone();
            }
            for key in ["placement", "playerSubteamId", "subteamId", "subTeamId"] {
                if let Some(value) = r.get(key) {
                    member[key] = value.clone();
                }
            }
            member["puuid"] = uid.into();
            member["riotIdGameName"] = name.into();
            member["riotIdTagline"] = tag.into();
            members.push(member);
        }
        raw["participants"] = Value::Array(members);
        raw.as_object_mut().unwrap().remove("json");
        raw.as_object_mut().unwrap().remove("info");
        let mut m = parse_sgp_match(&p.platform, &raw, None, None).map_err(|_| Unavailable)?;
        if measured.contains_key(&m.game_id) { continue; }
        accept(&raw);
        measured.entry(m.game_id).or_insert_with(|| {
            let mut values = metrics(&m, &raw);
            for row in values.values_mut() {
                row.insert("historyCount".into(), rows.len() as f64);
            }
            values
        });
        m.source = "lcu".into();
        m.archived_at = 0;
        let (name, tag) = p.riot_name.split_once('#').unwrap_or((&p.riot_name, ""));
        m.participants[0].riot_name = name.into();
        m.participants[0].riot_tag = tag.into();
        out.push(m)
    }
    if out.is_empty()
        && rows.iter().any(|g| {
            num(g, "gameId") <= 0
                || !g["participantIdentities"].is_array()
                || !g["participants"].is_array()
        })
    {
        return Err(Malformed);
    }
    Ok((out, measured))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{io::Write, net::TcpListener};
    const ME: &str = "/lol-summoner/v1/current-summoner";
    const ALIAS: &str = "/lol-summoner/v1/summoners/aliases";
    const FRIENDS: &str = "/lol-chat/v1/friends";
    const PROFILE: &str = "/lol-summoner/v2/summoners/puuid/other";
    const GAMES: &str = "/lol-match-history/v1/products/lol/other/matches?begIndex=0&endIndex=19";
    fn me() -> (&'static str, u16, Value) {
        (
            ME,
            200,
            json!({"puuid":"owner","gameName":"Local","tagLine":"001"}),
        )
    }
    #[test]
    fn archived_header_alias_and_operator_boundary() {
        let mut worker = BridgeWorker {
            control: Arc::new(std::sync::Mutex::new(Control::new(None))),
            state: regional_server("NA1", vec![me(), ("/lol-ranked/v1/ranked-stats/owner", 200, json!({}))]),
            commands: CommandSender::channel().0,
            events: mpsc::channel().1,
        };
        let mut game = MatchRecord {
            platform_id: "NA".into(), game_id: 7,
            participants: vec![core_model::ParticipantRecord {
                puuid: "owner".into(), riot_name: "Local".into(), ..Default::default()
            }], ..Default::default()
        };
        let mut req = worker.archived_header("owner", &game, "owner").unwrap();
        wait(|| req.current().cloned().map(Ok)).unwrap();
        let mut profile = me();
        profile.2["profileIconId"] = json!(29);
        worker.state = regional_server("NA1", vec![
            profile.clone(), ("/lol-ranked/v1/ranked-stats/owner", 403, json!({})),
        ]);
        let mut req = worker.archived_header("owner", &game, "owner").unwrap();
        let header = wait(|| {
            let header = req.current().cloned()?;
            worker.state.lock().unwrap().rank_denied.contains("owner").then_some(Ok(header))
        }).unwrap();
        assert_eq!(header.icon, Some(29));
        worker.state.lock().unwrap().search.serial += 1;
        assert_eq!(req.current().unwrap().icon, Some(29));
        assert!(worker.state.lock().unwrap().rank_denied.contains("owner"));
        profile.2["profileIconId"] = json!("029");
        worker.state = regional_server("NA1", vec![
            profile.clone(), ("/lol-ranked/v1/ranked-stats/owner", 429, json!({})),
        ]);
        let mut req = worker.archived_header("owner", &game, "owner").unwrap();
        wait(|| {
            let icon = req.current()?.icon;
            (req.error() == Some(RateLimited)).then_some(Ok(icon))
        }).map(|icon| assert_eq!(icon, Some(29))).unwrap();
        assert_eq!(req.current().unwrap().solo, SoloRank::NotLoaded);
        worker.state = regional_server("NA1", vec![profile]);
        {
            let mut state = worker.state.lock().unwrap();
            state.denied.insert("owner".into());
            state.rank_denied.insert("owner".into());
        }
        let mut req = worker.archived_header("owner", &game, "owner").unwrap();
        assert_eq!(wait(|| req.current().cloned().map(Ok)).unwrap().icon, Some(29));
        worker.state = regional_server("PBE", vec![]);
        game.platform_id = "TENCENT_PBE".into();
        assert!(matches!(worker.archived_header("owner", &game, "owner"), Err(Hidden)));
    }
    #[test]
    fn concrete_platform_aliases() {
        for code in [
            "NJ100", "GZ100", "CQ100", "TJ100", "TJ101", "HN1", "HN10", "HN2", "BGP1", "BGP2",
        ] {
            for prefix in ["Tencent_", "tencent-", "CN_", "cn-"] {
                let alias = format!("{prefix}{}", code.to_ascii_lowercase());
                assert!(same_platform(code, &alias));
                assert!(same_platform(&alias, code));
            }
        }
        for bad in [
            "OTHER_GZ100",
            "CN_CN-GZ100",
            "Tencent_UNKNOWN",
            "GZ100x",
            "CN-HN1",
            "TENCENT",
        ] {
            assert!(!same_platform(bad, "GZ100"));
        }
        assert!(!same_platform("UNKNOWN", "Tencent_UNKNOWN"));
        assert!(!same_platform("TENCENT", "TENCENT"));
        assert!(same_platform("na1", "NA1"));
        assert!(same_region(&json!({"platformId":""}), "GZ100"));
        assert!(same_region(
            &json!({"platformId":"Tencent_Gz100","currentPlatformId":"cn-GZ100"}),
            "GZ100"
        ));
        assert!(same_region(&json!({"currentPlatformId":null}), "GZ100"));
        for other in [json!("CN-NJ100"), json!("fake_GZ100")] {
            assert!(!same_region(
                &json!({"platformId":"Tencent_Gz100","currentPlatformId":other}),
                "GZ100"
            ));
        }
    }

    fn other() -> Value {
        json!({"puuid":"other","gameName":"New User","tagLine":"00X","privacy":"PUBLIC"})
    }
    fn server(script: Vec<(&'static str, u16, Value)>) -> history::Shared {
        regional_server("LAB", script)
    }
    pub(super) fn regional_server(region: &str, script: Vec<(&'static str, u16, Value)>) -> history::Shared {
        scripted_server(region, script, |_| {})
    }
    fn scripted_server(
        region: &str,
        script: Vec<(&'static str, u16, Value)>,
        on_history: impl Fn(&mut history::State) + Send + 'static,
    ) -> history::Shared {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let c = LcuClient::new(LcuConfig {
            riot_client: script.iter().any(|entry| entry.0.starts_with(RC_LOOKUP))
                .then(|| (listener.local_addr().unwrap().port(), "rc".into())),
            port: listener.local_addr().unwrap().port(),
            password: "synthetic".into(),
            platform_id: region.into(),
        })
        .unwrap();
        let mut s = history::State::default();
        s.owner = Some(("owner".into(), region.into()));
        s.privacy.bind(&c);
        let state = Arc::new(std::sync::Mutex::new(s));
        let counts = state.clone();
        thread::spawn(move || {
            let chinese = script.iter().any(|entry| entry.0.starts_with(LCU_LOOKUP));
            for (path, status, body) in script.into_iter().flat_map(|entry| {
                (entry.0 == ALIAS && !chinese).then_some(("/lol-summoner/v1/alias/lookup?gameName=New+User&tagLine=00X", 404, Value::Null))
                    .into_iter().chain([entry])
            }) {
                let (mut socket, _) = listener.accept().unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut buf = [0; 1024];
                    let n = socket.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend(&buf[..n]);
                    if bytes.windows(4).any(|w| w == b"\r\n\r\n")
                        && (!path.contains("champion-mastery/top") || bytes.ends_with(b"}"))
                        && (path != ALIAS || bytes.ends_with(b"]"))
                    {
                        break;
                    }
                }
                let req = String::from_utf8(bytes).unwrap();
                if req.starts_with("GET /lol-match-history/") {
                    counts.lock().unwrap().search.history_requests += 1;
                }
                if req.starts_with(&format!("GET {PROFILE} ")) {
                    counts.lock().unwrap().search.profile_requests += 1;
                }
                if req.starts_with(&format!("GET {FRIENDS} ")) {
                    counts.lock().unwrap().search.friend_requests += 1;
                }
                if path.starts_with(RC_LOOKUP) {
                    assert!(req.contains("Basic cmlvdDpyYw=="));
                }
                let (path, body) = if path == "regional-profile" {
                    let path = req.split_whitespace().nth(1).unwrap();
                    let id = path.strip_prefix("/lol-summoner/v2/summoners/puuid/").unwrap();
                    (path, body.get(id).unwrap().clone())
                } else {
                    (path, body)
                };
                assert!(req.starts_with(&format!(
                    "{} {path} HTTP/",
                    if path == ALIAS || path.contains("champion-mastery/top") || path.starts_with("/summoner-ledge/") { "POST" } else { "GET" }
                )));
                if path.ends_with("/SUMMARY?startIndex=0&count=5") {
                    assert!(req.contains(if status == 200 { "Bearer alternate" } else { "Bearer league" }));
                }
                if path.contains("champion-mastery/top") {
                    assert!(req.ends_with(r#"{"skipCache":false}"#));
                }
                if path == ALIAS {
                    assert_eq!(
                        serde_json::from_str::<Value>(req.split_once("\r\n\r\n").unwrap().1)
                            .unwrap(),
                        if chinese { json!([{"gameName":"MMP、、、天禄","tagLine":"68717"}]) }
                        else { json!([{"gameName":"New User","tagLine":"00X"}]) }
                    )
                }
                if path == GAMES {
                    on_history(&mut counts.lock().unwrap());
                }
                if status == 408 {
                    thread::sleep(Duration::from_millis(4100));
                    continue;
                }
                let b = body.to_string();
                let retry = match path { FRIENDS => 3, PROFILE => 600, _ => 75 };
                write!(
                    socket,
                    "HTTP/1.1 {status} test\r\nRetry-After: {retry}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                    b.len()
                )
                .unwrap();
            }
        });
        state
    }
    fn wait<T>(mut f: impl FnMut() -> Option<Outcome<T>>) -> Outcome<T> {
        let t = Instant::now();
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(t.elapsed() < Duration::from_secs(6));
            thread::sleep(Duration::from_millis(5))
        }
    }
    #[test]
    fn riot_lookup_filters_region_and_deduplicates() {
        let aliases = json!([
            {"puuid":"other","alias":{"game_name":"大富翁sds","tag_line":"85763"}},
            {"puuid":"other"},
            {"puuid":"away","alias":{"game_name":"大富翁","tag_line":"001"}}
        ]);
        let profiles = json!({
            "other":{"puuid":"other","platformId":"TENCENT","unnamed":true},
            "away":{"puuid":"away","platformId":"HN2"}
        });
        let state = regional_server("HN1", vec![
            me(), ("/player-account/aliases/v1/lookup?gameName=%E5%A4%A7%E5%AF%8C%E7%BF%81", 200, aliases),
            ("regional-profile", 200, profiles.clone()), ("regional-profile", 200, profiles), me()
        ]);
        let mut q = submit(&state, "owner", "HN1", "大富翁", "").unwrap();
        let result = wait(|| q.poll()).unwrap();
        assert_eq!(result.players.len(), 1);
        assert_eq!(result.players[0].riot_name, "大富翁sds#85763");
        assert_eq!(result.warning, None);
    }

    #[test]
    fn modern_exact_lookup_and_fallbacks() {
        let name = "MMP、、、天禄";
        let row = json!({"puuid":"other","platformId":"TENCENT","unnamed":true,"gameName":name,"tagLine":"68717"});
        let rc = "/player-account/aliases/v1/lookup?gameName=MMP%E3%80%81%E3%80%81%E3%80%81%E5%A4%A9%E7%A6%84&tagLine=68717";
        let get = "/lol-summoner/v1/alias/lookup?gameName=MMP%E3%80%81%E3%80%81%E3%80%81%E5%A4%A9%E7%A6%84&tagLine=68717";
        for script in [
            vec![me(), (rc, 200, json!([{"puuid":"other","alias":{"game_name":name,"tag_line":"68717"}}])), (PROFILE, 200, row.clone()), me()],
            vec![me(), (rc, 503, Value::Null), (get, 200, row.clone()), me()],
            vec![me(), (get, 404, Value::Null), (ALIAS, 200, row), me()],
        ] {
            let state = regional_server("HN1", script);
            let mut q = submit(&state, "owner", "HN1", name, "68717").unwrap();
            let result = wait(|| q.poll()).unwrap();
            assert_eq!(result.players[0].riot_name, "MMP、、、天禄#68717");
            assert_eq!(result.warning, None);
        }
    }

    #[test]
    fn archived_profile_retry_preserves_authorized_icon() {
        let (mut worker, _) = older::tests::fixture();
        let profile = json!({"puuid":"other","gameName":"New User","tagLine":"00X","profileIconId":29,"privacy":"PUBLIC"});
        worker.state = regional_server("HN1", vec![
            me(), (PROFILE, 200, profile.clone()), ("/lol-ranked/v1/ranked-stats/other", 503, json!({})),
            me(), (PROFILE, 429, Value::Null), me(), me(), (PROFILE, 200, profile),
            ("/lol-ranked/v1/ranked-stats/other", 200, json!({})),
        ]);
        let game = MatchRecord {
            platform_id: "HN1".into(), game_id: 7,
            participants: vec![core_model::ParticipantRecord {
                puuid: "other".into(), riot_name: "New User".into(), ..Default::default()
            }], ..Default::default()
        };
        let open = || worker.archived_header("owner", &game, "other").unwrap();
        let mut first = open();
        assert_eq!(wait(|| { first.current()?; first.error().map(Ok) }).unwrap(), Unavailable);
        for _ in 0..2 {
            let mut req = open();
            assert_eq!(wait(|| { req.current(); req.error().map(Ok) }).unwrap(), RateLimited);
            assert_eq!(first.current().unwrap().icon, Some(29));
        }
        let mut st = worker.state.lock().unwrap();
        assert_eq!(st.search.profile_requests, 2);
        assert!(st.search.profile_retry.unwrap() > Instant::now() + Duration::from_secs(590));
        assert!(st.search.retry.is_none());
        st.search.profile_retry = Some(Instant::now());
        st.search.retry = Some(Instant::now() + Duration::from_secs(600));
        drop(st);
        let mut resumed = open();
        assert_eq!(wait(|| resumed.current()?.icon.map(Ok)).unwrap(), 29);
        assert_eq!(worker.state.lock().unwrap().search.profile_requests, 3);
    }

    #[test]
    fn modern_archived_header_keeps_icon_on_rank_failure() {
        for status in [200, 503] {
            let worker = BridgeWorker {
                control: Arc::new(std::sync::Mutex::new(Control::new(None))),
                state: regional_server("HN1", vec![me(),
                    (PROFILE, 200, json!({"puuid":"other","gameName":"小魔女","tagLine":"68358","unnamed":true,"platformId":"TENCENT","profileIconId":29})),
                    ("/lol-ranked/v1/ranked-stats/other", status, json!({"gameName":"小魔女","tagLine":"68358","unnamed":true,"queueMap":{
                        "RANKED_SOLO_5x5":{"tier":"GOLD","division":"II","leaguePoints":15},
                        "RANKED_FLEX_SR":{"tier":"DIAMOND","division":"I","leaguePoints":39}
                    }})),
                ]),
                commands: CommandSender::channel().0,
                events: mpsc::channel().1,
            };
            let game = MatchRecord {
                platform_id: "HN1".into(), game_id: 7,
                participants: vec![core_model::ParticipantRecord {
                    puuid: "other".into(), riot_name: "小魔女".into(), ..Default::default()
                }], ..Default::default()
            };
            let mut req = worker.archived_header("owner", &game, "other").unwrap();
            worker.state.lock().unwrap().search.serial += 1;
            let header = wait(|| req.current()
                .filter(|h| status != 200 || h.solo != SoloRank::NotLoaded)
                .cloned().map(Ok)).unwrap();
            assert_eq!(header.icon, Some(29));
            if status == 200 {
                assert!(matches!(header.solo, SoloRank::Ranked { lp: 15, .. }));
                assert!(matches!(header.flex, SoloRank::Ranked { lp: 39, .. }));
            }
        }
    }

    #[test]
    fn fuzzy_friend_hit_suppresses_unavailable_route() {
        let state = server(vec![
            me(), ("/lol-summoner/v1/summoners?name=New", 503, Value::Null),
            (FRIENDS, 200, json!([friend()])), me(),
        ]);
        let mut q = submit(&state, "owner", "LAB", "New", "").unwrap();
        let result = wait(|| q.poll()).unwrap();
        assert_eq!(result.players[0].source, Source::Friend);
        assert_eq!(result.warning, None);
    }

    #[test]
    fn name_without_tag_and_optional_chat() {
        const NAME: &str = "/lol-summoner/v1/summoners?name=%E6%B5%8B%E8%AF%95%EF%BC%81";
        {
            let state = regional_server(
                "HN1",
                vec![
                    me(),
                    (
                        NAME,
                        200,
                        json!({"gameName":"测试！","puuid":"other","platformId":"TENCENT"}),
                    ),
                    me(),
                    me(),
                    (GAMES, 200, json!({"games":{"games":[]}})),
                    me(),
                ],
            );
            let mut search = submit(&state, "owner", "HN1", "测试！", "").unwrap();
            let result = wait(|| search.poll()).unwrap();
            assert_eq!(state.lock().unwrap().search.friend_requests, 0);
            assert_eq!(result.warning, None);
            assert_eq!(result.players[0].riot_name, "测试！");
            let mut history = search.history(&result.players[0]).unwrap();
            assert!(wait(|| history.poll()).unwrap().is_empty());
        }
        for (friends, expected) in [(200, None), (503, Some(Unavailable))] {
            let state = server(vec![
                me(),
                (NAME, 503, Value::Null),
                (FRIENDS, friends, json!([])),
                me(),
            ]);
            let mut search = submit(&state, "owner", "LAB", "测试！", "").unwrap();
            assert_eq!(wait(|| search.poll()).unwrap().warning, expected);
        }
    }
    #[test]
    fn new_search_overtakes_old_work_without_reviving_it() {
        let state = server(vec![me(), me()]);
        let mut initial = submit(&state, "owner", "LAB", "Local", "001").unwrap();
        wait(|| initial.poll()).unwrap();
        let (release, blocked) = mpsc::channel();
        let mut old = initial
            .job
            .session
            .clone()
            .launch(false, move |ctx| {
                blocked.recv_timeout(Duration::from_secs(3)).unwrap();
                ctx.allowed("owner")
            })
            .unwrap();
        let mut next = submit(&state, "owner", "LAB", "Local", "001").unwrap();
        wait(|| next.poll()).unwrap();
        release.send(()).unwrap();
        assert_eq!(old.rx.take().unwrap().recv().unwrap(), Err(Stale));
        assert!(!initial.valid());
        assert!(next.valid());
    }
    #[test]
    fn exact_self_uses_current_identity_only() {
        let state = server(vec![me()]);
        let mut q = submit(&state, "owner", "LAB", "Local", "001").unwrap();
        let rows = wait(|| q.poll()).unwrap();
        assert_eq!(rows.warning, None);
        assert_eq!(rows.players.len(), 1);
        assert_eq!(rows.players[0].source, Source::Current);
    }
    #[test]
    fn partial_self_does_not_suppress_exact_friend() {
        let mut owner = me();
        owner.2["gameName"] = "晨星！".into();
        let path = "/lol-summoner/v1/summoners?name=%E6%98%9F%EF%BC%81";
        for (status, expected) in [
            (200, vec!["晨星！#001", "星！#007"]),
            (500, vec!["晨星！#001"]),
        ] {
            let state = server(vec![
                owner.clone(),
                (path, 404, Value::Null),
                (
                    FRIENDS,
                    status,
                    json!([{"puuid":"other","gameName":"星！","gameTag":"007","platformId":"LAB"}]),
                ),
                owner.clone(),
            ]);
            let mut q = submit(&state, "owner", "LAB", "星！", "").unwrap();
            let rows = wait(|| q.poll()).unwrap().players;
            assert_eq!(
                rows.iter()
                    .map(|p| p.riot_name.as_str())
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(state.lock().unwrap().search.friend_requests, 1);
        }
        let state = server(vec![owner.clone(), (path, 200, owner.2.clone()), owner]);
        let mut q = submit(&state, "owner", "LAB", "星！", "").unwrap();
        assert_eq!(wait(|| q.poll()).unwrap().players.len(), 1);
        assert_eq!(state.lock().unwrap().search.friend_requests, 0);
    }
    #[test]
    fn name_timeout_and_empty_scope() {
        for (status, chat, warning) in [
            (404, 500, Some(FriendsUnavailable)),
            (408, 404, Some(Timeout)),
            (404, 404, Some(FriendsUnavailable)),
            (404, 200, None),
        ] {
            let state = server(vec![
                me(),
                (
                    "/lol-summoner/v1/summoners?name=New+User",
                    status,
                    Value::Null,
                ),
                (FRIENDS, chat, json!([])),
                me(),
            ]);
            let mut search = submit(&state, "owner", "LAB", "New User", "").unwrap();
            let result = wait(|| search.poll()).unwrap();
            assert!(result.players.is_empty());
            assert_eq!(result.warning, warning);
            assert_eq!(state.lock().unwrap().search.friend_requests, 1);
        }
    }
    #[test]
    fn fallback_denials() {
        for (status, error) in [(401, Unauthorized), (403, Forbidden), (429, RateLimited)] {
            let state = server(vec![
                me(),
                (
                    "/lol-summoner/v1/summoners?name=New+User",
                    status,
                    Value::Null,
                ),
            ]);
            let mut q = submit(&state, "owner", "LAB", "New User", "").unwrap();
            assert_eq!(wait(|| q.poll()).err(), Some(error));
            assert_eq!(state.lock().unwrap().search.friend_requests, 0);
            let state = server(vec![me(), (FRIENDS, status, Value::Null)]);
            let mut q = submit(&state, "owner", "LAB", "", "00X").unwrap();
            assert_eq!(wait(|| q.poll()).err(), Some(error));
            assert_eq!(state.lock().unwrap().search.friend_requests, 1);
            if status == 429 {
                let (mut worker, _) = older::tests::fixture();
                worker.state = state;
                assert_eq!(worker.history_cooldown_secs(), 0);
                assert_eq!(worker.search_cooldown_secs(), 3);
                worker.state.lock().unwrap().summary_retry =
                    Some(Instant::now() + Duration::from_secs(8));
                assert_eq!(worker.search_cooldown_secs(), 3);
            }
        }
    }
    #[test]
    fn visible_filters() {
        for (name, tag) in [("New User", ""), ("", "00x")] {
            let mut script = vec![me()];
            if !name.is_empty() {
                script.push(("/lol-summoner/v1/summoners?name=New+User", 200, other()))
            }
            if name.is_empty() {
                script.push((FRIENDS,200,json!([
 {"gameName":"New User","gameTag":"00X","platformId":"LAB","puuid":"other"},
 {"gameName":"New User","gameTag":"00X","platformId":"OTHER","puuid":"foreign"},
 {"gameName":"New User","gameTag":"00X","platformId":"LAB","puuid":"hidden-id","isAnonymous":true}])));
            }
            script.push(me());
            let s = server(script);
            let mut q = submit(&s, "owner", "LAB", name, tag).unwrap();
            let rows = wait(|| q.poll()).unwrap().players;
            assert_eq!(rows.len(), 1);
            assert_eq!(
                rows[0].source,
                if name.is_empty() {
                    Source::Friend
                } else {
                    Source::Name
                }
            );
            s.lock().unwrap().owner = None;
            assert!(!q.valid());
            assert!(matches!(q.history(&rows[0]), Err(Stale)));
        }
        for (key, val) in [
            ("isMasked", json!(true)),
            ("isAnonymous", json!(true)),
            ("nameVisibilityType", json!("HIDDEN")),
            ("summonerPuuid", json!("different")),
            ("platformId", json!("OTHER")),
            ("gameName", json!("Anonymous 123")),
        ] {
            let mut masked = other();
            masked[key] = val;
            assert!(candidate(&masked, "LAB", Source::Name, "", "00X").is_none());
        }
        let legacy = json!({"puuid":"other","gameName":"","displayName":"测试！"});
        assert_eq!(
            candidate(&legacy, "LAB", Source::Name, "测试！", "")
                .unwrap()
                .riot_name,
            "测试！"
        );
        assert!(candidate(&legacy, "LAB", Source::Alias, "测试！", "001").is_none());
        let friend = json!({"puuid":"other","game_name":"测试！","game_tag":"001","region":"LAB"});
        assert!(candidate(&friend, "LAB", Source::Friend, "", "001").is_some());
        assert!(candidate(&friend, "OTHER", Source::Friend, "", "001").is_none());
        for name in ["Null","Unknown123","Bot","Player","匿名"] {
            assert!(input(name, "一区一二三四五六七八九"));
        }
        assert!(!input("Name", &"区".repeat(17)));
        assert!(!input("", ""));
        assert!(candidate(&other(), "LAB", Source::Alias, "New User", "0X").is_none());
    }
    fn friend() -> Value {
        json!({"puuid":"other","gameName":"New User","gameTag":"00X","platformId":"LAB"})
    }
    #[test]
    fn query_responses() {
        for (status, body, warning) in [
            (404, Value::Null, None),
            (
                404,
                json!({"message":"No route for request"}),
                Some(Unavailable),
            ),
            (200, Value::Null, Some(Malformed)),
            (200, json!([{}, other()]), Some(Malformed)),
            (200, json!([]), None),
        ] {
            let mut script = vec![me(), (ALIAS, status, body.clone())];
            if body[1].is_null() {
                script.push((FRIENDS, 200, json!([friend()])))
            }
            script.push(me());
            let s = server(script);
            let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
            let result = wait(|| q.poll()).unwrap();
            assert_eq!(result.warning, warning);
            assert_eq!(result.players.len(), 1);
        }
        let s = server(vec![
            me(),
            (ALIAS, 404, Value::Null),
            (FRIENDS, 200, json!([])),
            me(),
        ]);
        let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
        let result = wait(|| q.poll()).unwrap();
        assert!(result.players.is_empty() && result.warning.is_none());
    }
    #[test]
    fn modern_summary_visibility() {
        let mut player = json!({"puuid":"other","riotIdGameName":"Player","riotIdTagline":"123","unnamed":true});
        let parse = |p: &Value| {
            let raw = json!({"gameId":42,"gameCreation":123,"participants":[p]});
            decode_summary("HN1","other",vec![serde_json::value::to_raw_value(&raw).unwrap()],true).unwrap().rows
        };
        let rows = parse(&player);
        assert_eq!(rows[0].participants[0].riot_name,"Player");
        assert_eq!(rows[0].participants[0].riot_tag,"123");
        assert!(matches!(profile_source::disclosure(&player,"other"),Err(profile_source::Error::MissingPrivacy)));
        player["privacy"] = json!("PUBLIC");
        assert!(profile_source::disclosure(&player,"other").is_ok());
        for (key, value) in [("isMasked",json!(true)),("nameVisibilityType",json!("HIDDEN")),("riotIdGameName",json!(""))] {
            let mut masked = player.clone();
            masked[key] = value;
            assert!(parse(&masked).is_empty());
        }
    }

    #[test]
    fn twenty_visible_games() {
        for source in [Source::Current, Source::Friend, Source::Name] {
            let mut script = vec![me()];
            if source == Source::Name {
                script.push(("/lol-summoner/v1/summoners?name=New+User", 200, other()))
            }
            let (name, tag, history_path, mut profile) = match source {
                Source::Current => (
                    "",
                    "001",
                    "/lol-match-history/v1/products/lol/owner/matches?begIndex=0&endIndex=19",
                    me().2,
                ),
                Source::Name => ("New User", "", GAMES, other()),
                _ => ("", "00x", GAMES, other()),
            };
            profile["privacy"] = "PUBLIC".into();
            let id = profile["puuid"].as_str().unwrap().to_owned();
            let games:Vec<_>=(1..=20).map(|i|json!({"platformId":"LAB","gameId":i,"gameDuration":300,"gameCreation":1000,"participantIdentities":[{"player":{"puuid":id,"platformId":"LAB","currentPlatformId":"LAB","gameName":profile["gameName"],"tagLine":profile["tagLine"],"unnamed":true},"participantId":2}],"participants":[{"participantId":1},{"participantId":2,"championId":11,"stats":{"kills":9,"win":true}}]})).collect();
            if source != Source::Name {
                script.push((FRIENDS, 200, json!([friend()])));
            }
            script.extend([
                me(),
                me(),
                (
                    history_path,
                    200,
                    json!({"platformId":"LAB","games":{"gameCount":20,"games":games}}),
                ),
                me(),
            ]);
            script.extend([me(), (FRIENDS, 200, json!([])), me()]);
            let s = server(script);
            let mut q = submit(&s, "owner", "LAB", name, tag).unwrap();
            let p = wait(|| q.poll()).unwrap().players.remove(0);
            assert_eq!(p.source, source);
            let mut h = q.history(&p).unwrap();
            let rows = wait(|| h.poll()).unwrap();
            assert_eq!(rows.len(), 20);
            assert!(
                rows.iter()
                    .all(|m| m.participants.len() == 1 && m.participants[0].puuid == id)
            );
            let mut next = submit(&s, "owner", "LAB", "", "001").unwrap();
            assert!(wait(|| next.poll()).is_ok());
            assert_eq!(s.lock().unwrap().search.history_requests, 1);
            assert!(h.valid() && !q.valid());
            s.lock().unwrap().owner = None;
            assert!(!h.valid() && !q.valid());
        }
    }
    #[test]
    fn live_seed_is_scoped_and_continues_summary() -> Result<()> {
        let (mut worker, _) = older::tests::fixture();
        let (tx, rx) = mpsc::sync_channel(1);
        worker.commands.pages = Some(Arc::new(tx));
        worker.state = regional_server("HN1", vec![me(), me(), me(), me()]);
        worker.state.lock().unwrap().prefer_sgp = true;
        let game = parse_sgp_match_json("HN1", br#"{"gameId":21,"gameCreation":21000,"participants":[{"puuid":"other","riotIdGameName":"New User","riotIdTagline":"00X"},{"puuid":"rival","riotIdGameName":"Rival"}]}"#)?;
        {
            let mut st = worker.state.lock().unwrap();
            st.scope = Some(scope("owner", &game));
            st.privacy.roster(&game);
            st.privacy.seed_visible("other");
            st.privacy.seed_public("other");
            for i in (1..=22).chain([1]) {
                let raw = json!({"gameId":i,"gameCreation":i*1000,"participants":[
                    {"puuid":"other","riotIdGameName":"New User","kills":8,"win":true},
                    {"puuid":"rival","riotIdGameName":"Rival","kills":3}]})
                .to_string();
                let m = parse_sgp_match_json(if i == 4 { "HN2" } else { "HN1" }, raw.as_bytes())?;
                Arc::make_mut(&mut st.games)
                    .push(Arc::new((m, core_model::details(raw.as_bytes())?)));
            }
        }
        let start = Instant::now();
        let mut h = worker.live_history("owner", &game, "other").unwrap();
        let rows = h.poll().unwrap().unwrap();
        eprintln!("live seed {:?}, {} rows", start.elapsed(), rows.len());
        assert_eq!(rows.len(), 19);
        assert_eq!(rows[0].game_id, 20);
        assert!(
            rows.iter()
                .all(|m| m.participants.len() == 1 && m.participants[0].puuid == "other")
        );
        assert_eq!(h.stats().len(), 19);
        assert!(h.matches_live(&worker, "owner", &game, "other"));
        assert!(!h.matches_live(&worker, "owner", &game, "rival"));
        assert!(!h.matches_live(&worker, "changed", &game, "other"));
        let mut changed = game.clone();
        changed.participants[0].riot_tag = "changed".into();
        assert!(!h.matches_live(&worker, "owner", &changed, "other"));
        changed = game.clone();
        changed.game_id += 1;
        assert!(!h.matches_live(&worker, "owner", &changed, "other"));
        assert!(rx.try_recv().is_err());
        {
            let mut st = worker.state.lock().unwrap();
            let mut extra = (*st.games[0]).clone();
            extra.0.game_id = 4;
            for player in &mut extra.0.participants {
                player.game_id = 4;
            }
            Arc::make_mut(&mut st.games).push(Arc::new(extra));
        }
        h.more().unwrap();
        assert_eq!(h.poll().unwrap().unwrap()[0].game_id, 4);
        assert!(rx.try_recv().is_err());
        h.more().unwrap();
        assert_eq!(h.more(), Err(Busy));
        let older::Work::Lookup(req) = rx.recv_timeout(Duration::from_secs(3))? else {
            panic!()
        };
        assert_eq!(req.start, 0);
        let mut overlap = rows.clone();
        let mut extra = rows[0].clone();
        extra.game_id = 4;
        overlap.push(extra);
        req.tx
            .send(Ok(Batch {
                ids: overlap.iter().map(|m| m.game_id).collect(),
                rows: overlap,
                end: false,
                stats: Default::default(),
            }))
            .unwrap();
        let older::Work::Lookup(req) = wait(|| {
            assert!(h.poll().is_none());
            rx.try_recv().ok().map(Ok)
        })
        .unwrap() else {
            panic!()
        };
        assert_eq!(req.start, 20);
        req.tx
            .send(Ok(Batch {
                rows: vec![],
                ids: vec![],
                end: true,
                stats: Default::default(),
            }))
            .unwrap();
        assert!(wait(|| h.poll()).unwrap().is_empty());
        assert!(h.ended());
        let mut st = worker.state.lock().unwrap();
        assert_eq!(st.search.history_requests, 0);
        let client = st.privacy.current().unwrap().clone();
        st.privacy.hide(&client, "other");
        drop(st);
        assert!(!h.valid());
        assert!(!h.matches_live(&worker, "owner", &game, "other"));
        Ok(())
    }

    #[test]
    fn sparse_live_seed_does_not_skip_server_rows() -> Result<()> {
        let (mut worker, _) = older::tests::fixture();
        let (tx, rx) = mpsc::sync_channel(1);
        worker.commands.pages = Some(Arc::new(tx));
        worker.state = regional_server("HN1", vec![me(); 6]);
        worker.state.lock().unwrap().prefer_sgp = true;
        let row = |id: i64| {
            parse_sgp_match_json("HN1", json!({
            "gameId": id, "gameCreation": id * 1000,
            "participants": [{"puuid":"other","riotIdGameName":"New User","riotIdTagline":"00X"}]
        }).to_string().as_bytes())
        };
        let game = row(51)?;
        {
            let mut st = worker.state.lock().unwrap();
            st.scope = Some(scope("owner", &game));
            st.privacy.roster(&game);
            st.privacy.seed_visible("other");
            st.privacy.seed_public("other");
            for id in (33..=50).chain([1]) {
                Arc::make_mut(&mut st.games).push(Arc::new((row(id)?, Default::default())));
            }
        }
        let mut h = worker.live_history("owner", &game, "other").unwrap();
        let mut records = h.poll().unwrap().unwrap();
        assert_eq!(records.len(), 19);
        for start in [0, 20, 40] {
            h.more().unwrap();
            let older::Work::Lookup(req) = rx.recv_timeout(Duration::from_secs(3))? else {
                panic!()
            };
            assert_eq!(req.start, start);
            let ids: Vec<_> = (1..=50).rev().skip(start).take(20).collect();
            let rows = ids.iter().copied().map(row).collect::<Result<Vec<_>>>()?;
            req.tx
                .send(Ok(Batch {
                    rows,
                    end: ids.len() < 20,
                    ids,
                    stats: Default::default(),
                }))
                .unwrap();
            records.extend(wait(|| h.poll()).unwrap());
        }
        assert!(h.ended());
        records.sort_by_key(|m| m.game_id);
        assert!(records.iter().map(|m| m.game_id).eq(1..=50));
        Ok(())
    }

    #[test]
    fn live_missing_route_probes_once_for_two_pages() -> Result<()> {
        missing_route_pages(true)
    }

    #[test]
    fn selected_missing_route_probes_once_for_two_pages() -> Result<()> {
        missing_route_pages(false)
    }

    fn missing_route_pages(live: bool) -> Result<()> {
        let (mut worker, _) = older::tests::fixture();
        let (tx, rx) = mpsc::sync_channel(1);
        worker.commands.pages = Some(Arc::new(tx));
        let mut script = vec![];
        if !live {
            script.extend([me(), (ALIAS, 200, json!([other()])), me()]);
        }
        script.extend([
            me(),
            (GAMES, 404, json!({"errorCode":"ROUTE_NOT_FOUND"})),
            me(),
            me(),
            me(),
        ]);
        if !live {
            // A previous LCU miss must not redirect a fresh selection.
            script.extend([
                me(), (ALIAS, 200, json!([other()])), me(), me(),
                (GAMES, 200, json!({"games":{"gameCount":0,"games":[]}})), me(),
            ]);
            script.extend([
                me(),
                (ALIAS, 200, json!([other()])),
                me(),
                me(),
                (GAMES, 403, json!({})),
            ]);
        }
        worker.state = regional_server("HN1", script);
        let game = parse_sgp_match_json(
            "HN1",
            br#"{"gameId":100,"participants":[{"puuid":"other","riotIdGameName":"New User"}]}"#,
        )?;
        {
            let mut st = worker.state.lock().unwrap();
            st.scope = Some(scope("owner", &game));
            st.privacy.roster(&game);
            st.privacy.seed_public("other");
        }
        let mut h = if live {
            worker.live_history("owner", &game, "other").unwrap()
        } else {
            let mut search = worker
                .search_players_in_region("owner", "HN1", Some("HN1"), "New User", "00X")
                .unwrap();
            let player = wait(|| search.poll()).unwrap().players.remove(0);
            search.history(&player).unwrap()
        };
        for start in [0, 1] {
            if start > 0 {
                h.more().unwrap();
            }
            let older::Work::Lookup(req) = rx.recv_timeout(Duration::from_secs(3))? else {
                panic!()
            };
            assert_eq!(req.start, start);
            let mut row = game.clone();
            row.game_id = 10 + start as i64;
            req.tx
                .send(Ok(Batch {
                    ids: vec![row.game_id],
                    rows: vec![row],
                    end: start == 1,
                    stats: Default::default(),
                }))
                .unwrap();
            assert_eq!(wait(|| h.poll()).unwrap().len(), 1);
        }
        assert!(h.ended());
        assert_eq!(worker.state.lock().unwrap().search.history_requests, 1);
        if !live {
            let select = || {
                let mut search = worker
                    .search_players_in_region("owner", "HN1", Some("HN1"), "New User", "00X")
                    .unwrap();
                let player = wait(|| search.poll()).unwrap().players.remove(0);
                (search.history(&player).unwrap(), search)
            };
            let (mut again, _search) = select();
            assert!(wait(|| again.poll()).unwrap().is_empty());
            assert_eq!(worker.state.lock().unwrap().search.history_requests, 2);
            assert!(rx.try_recv().is_err());
            worker.state.lock().unwrap().connection += 1;
            let (mut fresh, _search) = select();
            assert!(matches!(wait(|| fresh.poll()), Err(Forbidden)));
            assert_eq!(worker.state.lock().unwrap().search.history_requests, 3);
            assert!(rx.try_recv().is_err());
        }
        Ok(())
    }

    #[test]
    fn manual_live_scope_and_empty_end() {
        let (mut worker, _rx) = older::tests::fixture();
        let row = json!({"gameId":17,"gameDuration":300,"gameCreation":1000,
            "participantIdentities":[{"player":{"puuid":"other","platformId":"HN1"},"participantId":2}],
            "participants":[{"participantId":2,"championId":11,"stats":{"kills":9,"win":true}}]});
        worker.state = regional_server(
            "HN1",
            vec![
                me(),
                (GAMES, 200, json!({"games":{"gameCount":1,"games":[row]}})),
                me(),
                me(),
                me(),
                (
                    "/lol-match-history/v1/products/lol/other/matches?begIndex=1&endIndex=20",
                    200,
                    json!({"games":{"games":[]}}),
                ),
                me(),
            ],
        );
        let game = parse_sgp_match_json("HN1", br#"{"gameId":1,"participants":[{"puuid":"other","riotIdGameName":"New User","riotIdTagline":"00X"}]}"#).unwrap();
        {
            let mut st = worker.state.lock().unwrap();
            st.scope = Some(scope("owner", &game));
            st.privacy.roster(&game);
        }
        assert!(worker.live_history("owner", &game, "hidden").is_err());
        let (tx, rx) = mpsc::channel();
        let state = Arc::downgrade(&worker.state);
        worker.on_history_ready(move || {
            let state = state.upgrade().unwrap();
            drop(state.lock().unwrap());
            tx.send(()).unwrap();
        });
        let mut h = worker.live_history("owner", &game, "other").unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(h.poll().unwrap().unwrap()[0].game_id, 17);
        assert!(!h.ended());
        let mut next = worker
            .search_players_in_region("owner", "HN1", Some("HN1"), "Local", "001")
            .unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(next.poll().unwrap().is_ok());
        assert!(h.matches_live(&worker, "owner", &game, "other"));
        assert_eq!(worker.state.lock().unwrap().search.history_requests, 1);
        h.more().unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(h.poll().unwrap().unwrap().is_empty());
        assert!(h.ended());
        {
            let st = worker.state.lock().unwrap();
            assert_eq!(
                (st.search.history_requests, st.search.profile_requests),
                (2, 0)
            );
            assert_ne!(st.privacy.public("other"), Some(true));
        }
        worker.state.lock().unwrap().reset();
        assert!(!h.valid());
    }
    #[test]
    fn denied_history_never_queues_summary() {
        for (status, error) in [
            (401, Unauthorized),
            (403, Forbidden),
            (429, RateLimited),
            (503, Unavailable),
        ] {
            let (mut worker, rx) = older::tests::fixture();
            worker.state = regional_server(
                "HN1",
                vec![
                    me(),
                    (ALIAS, 200, json!([other()])),
                    me(),
                    me(),
                    (GAMES, status, Value::Null),
                ],
            );
            worker.state.lock().unwrap().privacy.seed_public("other");
            let mut search = worker
                .search_players_in_region("owner", "HN1", Some("HN1"), "New User", "00X")
                .unwrap();
            let player = wait(|| search.poll()).unwrap().players.remove(0);
            let mut job = search.history(&player).unwrap();
            assert_eq!(wait(|| job.poll()).err(), Some(error));
            assert!(rx.try_recv().is_err());
            if status != 503 {
                assert!(!job.valid());
            }
        }
    }
    #[test]
    fn dropped_history_cancels_queued_summary() -> Result<()> {
        let (mut worker, rx) = older::tests::fixture();
        worker.state = regional_server(
            "HN1",
            vec![
                me(),
                (ALIAS, 200, json!([other()])),
                me(),
                me(),
                (GAMES, 404, json!({"errorCode":"ROUTE_NOT_FOUND"})),
                me(),
            ],
        );
        worker.state.lock().unwrap().privacy.seed_public("other");
        let mut search = worker
            .search_players_in_region("owner", "HN1", Some("HN1"), "New User", "00X")
            .unwrap();
        let p = wait(|| search.poll()).unwrap().players.remove(0);
        let job = search.history(&p).unwrap();
        let older::Work::Lookup(req) = rx.recv_timeout(Duration::from_secs(5))? else {
            panic!()
        };
        drop(job);
        assert_eq!(req.fetch(&Storage::open(":memory:")?).err(), Some(Stale));
        assert!(search.valid());
        Ok(())
    }
    #[test]
    fn verified_lcu_to_summary() -> Result<()> {
        let state = regional_server(
            "HN1",
            vec![
                me(),
                (ALIAS, 200, json!([other()])),
                me(),
                me(),
                (GAMES, 404, json!({"errorCode":"ROUTE_NOT_FOUND"})),
                me(),
                me(),
            ],
        );
        let (mut worker, _) = older::tests::fixture();
        // A rendezvous queue stays full until the receiver starts waiting.
        let (tx, rx) = mpsc::sync_channel(0);
        worker.commands.pages = Some(Arc::new(tx));
        state.lock().unwrap().privacy.seed_private("other");
        worker.state = state;
        let mut search = worker
            .search_players_in_region("owner", "HN1", Some("HN1"), "New User", "00X")
            .unwrap();
        let p = wait(|| search.poll()).unwrap().players.remove(0);
        let mut job = search.history(&p).unwrap();
        wait(|| (worker.state.lock().unwrap().search.history_requests == 1).then_some(Ok(())))
            .unwrap();
        for _ in 0..4 {
            thread::sleep(Duration::from_millis(100));
            if let Some(result) = job.poll() {
                panic!("premature completion: {:?}", result.err());
            }
        }
        let older::Work::Lookup(mut req) = rx.recv_timeout(Duration::from_secs(5))? else {
            panic!()
        };
        let db = Storage::open(":memory:")?;
        db.save_session_cache(&SessionCache {
            platform_id: "HN1".into(),
            puuid: "owner".into(),
            sgp_token: "synthetic".into(),
            expires_at: now() + 60000,
            updated_at: now(),
        })?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        SUMMARY_PORT.set(listener.local_addr()?.port());
        let deadline = req.deadline;
        req.deadline = Instant::now();
        listener.set_nonblocking(true)?;
        assert_eq!(req.fetch(&db).err(), Some(Timeout));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        listener.set_nonblocking(false)?;
        req.deadline = deadline;
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buf = [0; 2048];
            let n = socket.read(&mut buf).unwrap();
            assert!(
                std::str::from_utf8(&buf[..n])
                    .unwrap()
                    .contains("/other/SUMMARY?startIndex=0&count=20")
            );
            let body=json!({"hasMore":false,"games":[
                {"gameId":99,"metadata":{"privacy":"PRIVATE"},"participants":[{"puuid":"other","riotIdGameName":"Skipped"}]},
                {"gameId":"bad","participants":[{"puuid":"other"}]},
                {"gameId":101,"participants":[{"puuid":"other","privacy":"PRIVATE","riotIdGameName":"New User"},{"puuid":"anyone"}]},
                {"gameId":102,"participants":[{"puuid":"other","privacy":"PUBLIC","riotIdGameName":"New User"},{"puuid":"anyone"}]}
            ]}).to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        req.run(&db);
        SUMMARY_PORT.set(0);
        server.join().unwrap();
        let records = wait(|| job.poll()).unwrap();
        assert_eq!(worker.state.lock().unwrap().search.history_requests, 1);
        assert!(rx.try_recv().is_err());
        assert_eq!(records[0].participants.len(), 1);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].game_id, 102);
        assert_eq!(job.offset, 4);
        assert!(db.list_matches()?.is_empty() && job.ended());
        Ok(())
    }
    #[test]
    fn beta4_ledge_header() -> Result<()> {
        for (privacy, anonymous) in [("PUBLIC",false), ("PRIVATE",false), ("PUBLIC",true)] {
            let (mut worker, queue) = older::tests::fixture();
            let profile = json!({"puuid":"other","id":123,"accountId":123,"name":"","internalName":"",
                "profileIconId":5432,"level":512,"lastGameDate":1735800000000i64,
                "unnamed":true,"privacy":privacy,"isAnonymous":anonymous});
            let mut script = vec![me(), (GAMES,200,json!({"games":{"games":[]}})), me(), me(),
                ("/summoner-ledge/v1/regions/NA1/summoners/puuids",200,json!([profile]))];
            let public = privacy == "PUBLIC" && !anonymous;
            if public {
                script.push(("/leagues-ledge/v2/rankedStats/puuid/other",200,json!({"puuid":"other",
                    "queues":[{"queueType":"RANKED_SOLO_5x5","tier":"GOLD","division":"II","leaguePoints":17}]})));
            }
            worker.state = regional_server("NA1",script);
            let mut h = worker.participant_history("owner","NA1","other","New User").unwrap();
            wait(|| h.poll()).unwrap();
            worker.state.lock().unwrap().prefer_sgp = true;
            thread::spawn(move || {
                for work in queue {
                    let older::Work::Session(tx) = work else { panic!() };
                    let _ = tx.send(Ok(Some(SessionCache {puuid:"owner".into(),platform_id:"NA1".into(),
                        sgp_token:"fixture".into(),expires_at:now()+60000, updated_at:now()})));
                }
            });
            let result = wait(|| {
                let header = h.header().filter(|v| v.solo != SoloRank::NotLoaded).cloned();
                header.map(Ok).or_else(|| h.header_error().map(Err))
            });
            if public {
                let header = result.unwrap();
                assert_eq!(header.icon, Some(5432));
                assert_eq!(h.header_level(), Some(512));
                assert_ne!(h.profile().private, Some(true));
                assert!(matches!(header.solo,SoloRank::Ranked{lp:17,..}));
            } else {
                assert!(matches!(result, Err(Hidden)));
            }
        }
        Ok(())
    }

    #[test]
    fn same_region_sgp_alias_header_rank_and_detail() -> Result<()> {
        const BATCH: &str = "/summoner-ledge/v1/regions/NA1/summoners/puuids";
        const RANK: &str = "/leagues-ledge/v2/rankedStats/puuid/other";
        const GAME: &str = "/match-history-query/v1/products/lol/NA1_7/SUMMARY";
        for status in [200, 503] {
            let (mut worker, queue) = older::tests::fixture();
            let single = json!({"gameId":7,"gameDuration":300,"gameCreation":1000,
                "participantIdentities":[{"player":{"puuid":"other"},"participantId":1}],
                "participants":[{"participantId":1,"championId":11,"teamId":100,"stats":{"win":true}}]});
            let mut full = single.clone();
            full["participantIdentities"].as_array_mut().unwrap().push(json!({"player":{"puuid":"peer","gameName":"Ally"},"participantId":2}));
            full["participants"].as_array_mut().unwrap().push(json!({"participantId":2,"championId":2,"teamId":100,"stats":{"win":true}}));
            let summary = json!({"gameId":7,"gameCreation":1000,"participants":[
                {"puuid":"other","championId":11,"teamId":100},
                {"puuid":"peer","riotIdGameName":"Ally","teamId":100,"championId":2}]});
            let mut profile = other();
            profile["profileIconId"] = json!(77);
            profile["level"] = json!(33);
            let rank = json!({"puuid":"other","queues":[{"queueType":"RANKED_SOLO_5x5","tier":"GOLD","division":"II","leaguePoints":17}]});
            let mut script = vec![me(), (GAMES,200,json!({"games":{"games":[single]}})), me()];
            for header in [false,true] {
                if header { script.push(me()); }
                script.push((BATCH,status,json!([profile])));
                if status != 200 { script.push((PROFILE,200,profile.clone())); }
            }
            script.push((RANK,status,rank.clone()));
            if status != 200 { script.push(("/lol-ranked/v1/ranked-stats/other",200,rank)); }
            script.push((GAME,status,summary));
            if status != 200 { script.push(("/lol-match-history/v1/games/7",200,full)); }
            script.push(me());
            worker.state = regional_server("NA1",script);
            let mut h = worker.participant_history("owner","NA1","other","New User").unwrap();
            let mut games = wait(|| h.poll()).unwrap();
            worker.state.lock().unwrap().prefer_sgp = true;
            thread::spawn(move || {
                for work in queue {
                    let older::Work::Session(tx) = work else { panic!() };
                    let _ = tx.send(Ok(Some(SessionCache {puuid:"owner".into(),platform_id:"NA1".into(),
                        sgp_token:"fixture".into(),expires_at:now()+60000, updated_at:now()})));
                }
            });
            let found=h.job.session.alias_players(&[other()],"New User","00X",Some("NA1"),false).unwrap();
            assert_eq!(found.len(),1);
            let header=wait(|| h.header().filter(|v|v.solo!=SoloRank::NotLoaded).cloned().map(Ok)).unwrap();
            assert_eq!(header.icon,Some(77));
            assert!(matches!(header.solo,SoloRank::Ranked{lp:17,..}));
            h.expand(7).unwrap();
            wait(|| h.poll_detail(&mut games)).unwrap();
            assert_eq!(games[0].participants.len(),2);
            let st = worker.state.lock().unwrap();
            assert_eq!(st.search.profile_requests,if status==200{0}else{2});
            assert_eq!(st.search.history_requests,if status==200{1}else{2});
        }
        Ok(())
    }
    #[test]
    fn refresh_summary_falls_back_to_local_head() -> Result<()> {
        let (mut worker, rx) = older::tests::fixture();
        let empty = json!({"games":{"gameCount":0,"games":[]}});
        worker.state = regional_server("HN1", vec![
            me(), (ALIAS,200,json!([other()])), me(),
            me(), (GAMES,200,empty.clone()), me(),
            ("/match-history-query/v1/products/lol/player/other/SUMMARY?startIndex=0&count=20",404,json!({})),
            (GAMES,200,empty), me(), me(), (PROFILE,200,other()),
            ("/lol-ranked/v1/ranked-stats/other",200,json!({})),
        ]);
        let mut q = worker.search_players_in_region("owner","HN1",Some("HN1"),"New User","00X").unwrap();
        let p = wait(|| q.poll()).unwrap().players.remove(0);
        let mut h = q.history(&p).unwrap();
        assert!(wait(|| h.poll()).unwrap().is_empty());
        {
            let mut st = worker.state.lock().unwrap();
            st.prefer_sgp = true;
            st.sgp_until = now()+60000;
        }
        h.refresh().unwrap();
        let older::Work::Lookup(request) = rx.recv_timeout(Duration::from_secs(5))? else { panic!() };
        let db = Storage::open(":memory:")?;
        db.save_session_cache(&SessionCache {puuid:"owner".into(), platform_id:"HN1".into(),
            sgp_token:"fixture".into(), expires_at:now()+60000, updated_at:now()})?;
        request.run(&db);
        let mut poll = || {
            let result = h.poll();
            if let Ok(older::Work::Session(tx)) = rx.try_recv() { tx.send(Ok(None)).unwrap(); }
            result
        };
        assert!(wait(&mut poll).unwrap().is_empty());
        assert!(h.ended() && h.last_refreshed());
        assert_eq!(worker.state.lock().unwrap().search.history_requests,2);
        Ok(())
    }
    #[test]
    fn warm_manual_summary_skips_lcu_history_and_rechecks_owner() -> Result<()> {
        let (mut worker, _) = older::tests::fixture();
        let (tx, rx) = mpsc::sync_channel(1);
        worker.commands.pages = Some(Arc::new(tx));
        worker.state = regional_server(
            "HN1",
            vec![me(), (ALIAS, 200, json!([other()])), me(), me(),
                 me(), (ALIAS, 200, json!([other()])), me(), me(),
                 (GAMES, 200, json!({"games":{"gameCount":0,"games":[]}})), me()],
        );
        {
            let mut st = worker.state.lock().unwrap();
            st.sgp_until = now() + 60000;
            st.prefer_sgp = true;
            st.privacy.seed_public("other");
        }
        let mut q = worker
            .search_players_in_region("owner", "HN1", Some("HN1"), "New User", "00X")
            .unwrap();
        let p = wait(|| q.poll()).unwrap().players.remove(0);
        let mut job = q.history(&p).unwrap();
        let older::Work::Lookup(request) = rx.recv_timeout(Duration::from_secs(5))? else {
            panic!()
        };
        assert_eq!(request.id, "other");
        assert_eq!(worker.state.lock().unwrap().search.history_requests, 0);
        assert!(
            request
                .tx
                .send(Ok(Batch {
                    stats: Default::default(),
                    ids: vec![],
                    rows: vec![],
                    end: true
                }))
                .is_ok()
        );
        assert!(wait(|| job.poll()).unwrap().is_empty());
        let (commands, _control) = CommandSender::channel();
        worker.commands.tx = commands.tx;
        let before = AutomationConfig::default();
        assert!(before.prefer_sgp);
        worker.configure_history(&before, AutomationConfig { prefer_sgp: false, ..before.clone() })?;
        let mut next = worker.search_players_in_region("owner", "HN1", Some("HN1"), "New User", "00X").unwrap();
        let player = wait(|| next.poll()).unwrap().players.remove(0);
        let mut local = next.history(&player).unwrap();
        assert!(wait(|| local.poll()).unwrap().is_empty());
        assert_eq!(worker.state.lock().unwrap().search.history_requests, 1);
        assert!(rx.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn page_disclosure_at_both_levels() {
        let p = Player { puuid:"other".into(), riot_name:"New User".into(), platform:"HN1".into(), source:Source::Name, profile_icon_id: None, level: None, private: None, last_game_date: None };
        for root in [true, false] {
            for (key, value) in [("privacy", json!("PRIVATE")), ("profilePrivacy", json!("PRIVATE")),
                ("private", json!(true)), ("visibility", json!("HIDDEN"))] {
                let mut page = json!({"games":{"games":[]},"privacy":"PUBLIC"});
                if key == "private" {
                    page["unnamed"] = json!(true);
                    page["games"]["unnamed"] = json!(true);
                }
                assert!(parse_matches(&page, &p).is_ok());
                let layer = if root { &mut page } else { &mut page["games"] };
                layer[key] = value;
                assert!(matches!(parse_matches(&page, &p), Err(Hidden)));
            }
        }
    }

    #[test]
    fn oversized_lcu_page_preserves_cursor_and_unknown_results() {
        let p = Player { puuid:"other".into(), riot_name:"New User".into(), platform:"HN1".into(), source:Source::Name, profile_icon_id: None, level: None, private: None, last_game_date: None };
        let mut games: Vec<_> = (1..=22).map(|i| json!({"gameId":i,"gameDuration":0,
            "participantIdentities":[{"player":{"puuid":"other"},"participantId":2}],
            "participants":[{"participantId":2,"stats":null}]})).collect();
        games.push(games[0].clone());
        let (rows, stats) = parse_matches(&json!({"games":{"games":games}}), &p).unwrap();
        assert_eq!(rows.len(),22);
        let outcome = core_model::participant_result(&rows[0].participants[0], Some(&stats[&1]));
        assert_eq!(outcome.counted_win(),None);
    }
    #[test]
    fn interrupted_without_win() {
        let p = Player {
            puuid: "other".into(),
            riot_name: "New User".into(),
            platform: "HN1".into(),
            source: Source::Name, profile_icon_id: None, level: None, private: None, last_game_date: None };
        for (end, early, code) in [
            ("Abort_Test", true, 4),
            ("GameComplete", true, 3),
            ("GameComplete", false, 0),
        ] {
            let game = json!({"gameId":7,"platformId":"HN1","gameDuration":300,"gameCreation":1000,"endOfGameResult":end,
            "participantIdentities":[{"player":{"puuid":"other"},"participantId":2}],
            "participants":[{"participantId":2,"championId":11,"teamId":100,"stats":{"gameEndedInEarlySurrender":early}}]});
            let (rows, stats) = parse_matches(&json!({"games":{"games":[game]}}), &p).unwrap();
            assert_eq!(rows.len(), 1);
            {
                assert_eq!(stats[&7]["other"][core_model::MATCH_RESULT], code as f64);
            }
        }
    }
    #[test]
    fn participant_summary_first() -> Result<()> {
        let (mut worker, _) = older::tests::fixture();
        let (tx, rx) = mpsc::sync_channel(1);
        worker.commands.pages = Some(Arc::new(tx));
        worker.state = regional_server("HN1", vec![me()]);
        worker.state.lock().unwrap().privacy.seed_private("other");
        worker.state.lock().unwrap().prefer_sgp = true;
        let mut h = worker
            .participant_history("owner", "CN_HN1", "other", "New User")
            .unwrap();
        let older::Work::Lookup(request) = rx.recv_timeout(Duration::from_secs(5))? else {
            panic!("expected summary")
        };
        assert_eq!(request.id, "other");
        let mut state = worker.state.lock().unwrap();
        assert_eq!(state.search.history_requests, 0);
        let client = state.privacy.current().unwrap().clone();
        state.privacy.hide(&client, "other");
        drop(state);
        assert_eq!(h.access(), Err(Hidden));
        assert!(
            worker
                .participant_history("owner", "HN1", "other", "New User")
                .is_err()
        );
        drop(request);
        assert!(wait(|| h.poll()).is_err());
        Ok(())
    }

    #[test]
    fn participant_direct_loopback() {
        let (mut worker, _) = older::tests::fixture();
        worker.state = server(vec![
            me(),
            (
                GAMES,
                200,
                json!({"platformId":"LAB","games":{
                    "totalCount":1,"gameCount":1,"games":[{"gameId":42,"gameDuration":300,"gameCreation":1000,
                    "participantIdentities":[{"player":{"puuid":"other","platformId":"LAB"},"participantId":2}],
                    "participants":[{"participantId":2,"championId":11,"stats":{"kills":9,"win":true}}]}]
                }}),
            ),
            me(),
        ]);
        for (account, region, id) in [
            ("owner", "NA1", "other"),
            ("wrong", "LAB", "other"),
            ("owner", "LAB", "../other"),
        ] {
            assert!(
                worker
                    .participant_history(account, region, id, "New User")
                    .is_err()
            );
        }
        let mut h = worker
            .participant_history("owner", "LAB", "other", "New User")
            .unwrap();
        let games = wait(|| h.poll()).unwrap();
        assert_eq!(games[0].game_id, 42);
        assert_eq!(games[0].participants[0].puuid, "other");
        // A gameflow transition resets roster privacy, then rebinds the same transport.
        {
            let mut state = worker.state.lock().unwrap();
            let c = state.privacy.current().unwrap().clone();
            state.reset();
            state.privacy.bind(&c);
        }
        assert_eq!(h.access(), Ok(()));
        assert_eq!(worker.state.lock().unwrap().search.history_requests, 1);
        worker.state.lock().unwrap().deny("other", 403, 0);
        assert!(h.access().is_err());
    }

    #[test]
    fn direct_lease_rotation_drops_late_reply() {
        let (mut worker, _) = older::tests::fixture();
        let page = || (GAMES, 200, json!({"games":{"gameCount":0,"games":[]}}));
        worker.state = scripted_server("LAB", vec![me(), page(), me(), page(), me()], |state| {
            let c = state.privacy.current().unwrap().clone();
            if state.search.history_requests == 1 {
                state.privacy.expire_client();
            }
            state.reset();
            state.privacy.bind(&c);
        });
        let open = || {
            worker
                .participant_history("owner", "LAB", "other", "New User")
                .unwrap()
        };
        let mut old = open();
        assert_eq!(wait(|| old.poll()).err(), Some(Stale));
        assert!(old.binding_changed());
        assert!(worker.player_connection_ready("owner", "LAB"));
        assert!(!worker.player_connection_ready("owner", "NA1"));
        assert!(!worker.player_connection_ready("next", "LAB"));
        let mut fresh = open();
        assert!(wait(|| fresh.poll()).unwrap().is_empty());
        assert_eq!(worker.state.lock().unwrap().search.history_requests, 2);
        assert_eq!(old.access(), Err(Stale));
        assert_eq!(fresh.access(), Ok(()));
    }

    #[test]
    fn refresh_pages_resume_at_raw_offset() {
        const NEXT: &str = "/lol-match-history/v1/products/lol/other/matches?begIndex=20&endIndex=39";
        const LAST: &str = "/lol-match-history/v1/products/lol/other/matches?begIndex=40&endIndex=59";
        let page = |high: usize, total: usize| {
            let games: Vec<_> = (high-19..=high).rev().map(|id| json!({
                "gameId":id, "gameDuration":300, "gameCreation":1000,
                "participantIdentities":[{"player":{"puuid":"other","platformId":"LAB"},"participantId":2}],
                "participants":[{"participantId":2,"championId":11,"stats":{"win":true}}]
            })).collect();
            json!({"games":{"totalCount":total,"games":games}})
        };
        for ended in [false, true] {
            for (added, invalidate) in [(0,false), (1,false), (20,false), (21,false), (41,false), (41,true)] {
                let total = if ended { 40 } else { 60 };
                let mut script = vec![me(), (ALIAS, 200, json!([other()])), me(),
                    me(), (GAMES, 200, page(60, total)), me(),
                    me(), (NEXT, 200, page(40, total)), me()];
                for (start, path) in [(0, GAMES), (20, NEXT), (40, LAST)] {
                    if start > added { break; }
                    if added == 41 && start == 20 {
                        script.extend([me(), (path, 429, Value::Null)]);
                        if invalidate { break; }
                    }
                    script.extend([me(), (path, 200, page(60+added-start, total+added)), me()]);
                }
                if !invalidate {
                    script.extend([me(), (PROFILE, 200, other()), ("/lol-ranked/v1/ranked-stats/other",200,json!({}))]);
                }
                let s = server(script);
                let mut search = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
                let player = wait(|| search.poll()).unwrap().players.remove(0);
                let mut h = search.history(&player).unwrap();
                wait(|| h.poll()).unwrap();
                h.more().unwrap();
                wait(|| h.poll()).unwrap();
                assert_eq!((h.offset, h.ended()), (40, ended));
                h.refresh().unwrap();
                if added == 41 {
                    assert_eq!(wait(|| h.poll()).unwrap_err(), RateLimited);
                    assert_eq!((h.offset, h.seen.len()), (40, 40));
                    assert_eq!(h.refresh(), Err(RateLimited));
                    s.lock().unwrap().search.retry = None;
                    if invalidate {
                        if ended {
                            s.lock().unwrap().connection += 1;
                        } else {
                            s.lock().unwrap().owner = Some(("changed".into(), "LAB".into()));
                        }
                        assert_eq!(h.refresh(), Err(Stale));
                        assert_eq!((h.offset, h.seen.len()), (40, 40));
                        continue;
                    }
                    h.refresh().unwrap();
                }
                assert_eq!(wait(|| h.poll()).unwrap().len(), added);
                assert_eq!((h.offset, h.seen.len(), h.ended()), (40+added, 40+added, ended));
                assert!((21..=60+added as i64).all(|id| h.seen.contains(&id)));
                assert!(h.last_refreshed());
            }
        }
    }
    #[test]
    fn incremental_refresh_keeps_tail_and_reloads_header() {
        let mut script = vec![me(), (ALIAS, 200, json!([other()])), me()];
        for n in [2, 4, 4] {
            let games: Vec<_> = (1..=n).rev().map(|i| json!({"gameId":i,"gameDuration":300,"gameCreation":1000,
                "participantIdentities":[{"player":{"puuid":"other","platformId":"LAB"},"participantId":2}],
                "participants":[{"participantId":2,"championId":11,"stats":{"win":true}}]})).collect();
            script.extend([me(), (GAMES, 200, json!({"games":{"totalCount":n,"games":games}})), me()]);
            if n == 4 {
                let mut p = other();
                p["profileIconId"] = json!(29);
                p["summonerLevel"] = json!(66);
                script.extend([me(), (PROFILE, 200, p), ("/lol-ranked/v1/ranked-stats/other",200,json!({}))]);
            }
        }
        let s = server(script);
        let mut search = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
        let player = wait(|| search.poll()).unwrap().players.remove(0);
        let mut h = search.history(&player).unwrap();
        assert_eq!(wait(|| h.poll()).unwrap().len(), 2);
        assert!(h.ended() && !h.last_refreshed());
        for n in [2, 0] {
            h.refresh().unwrap();
            assert!(h.refreshing());
            assert_eq!(h.refresh(), Err(Busy));
            assert_eq!(wait(|| h.poll()).unwrap().len(), n);
            assert!(h.last_refreshed() && h.ended() && !h.refreshing());
            assert_eq!((h.offset, h.seen.len()), (4,4));
            assert_eq!(wait(|| h.header_level().map(Ok)).unwrap(), 66);
            assert_eq!(h.header().unwrap().icon, Some(29));
            assert_eq!(h.profile().level, Some(66));
        }
        s.lock().unwrap().search.retry = Some(Instant::now()+Duration::from_secs(60));
        assert_eq!(h.refresh(), Err(RateLimited));
    }
    #[test]
    fn public_pages_retry_overlap_and_end() {
        let next = "/lol-match-history/v1/products/lol/other/matches?begIndex=20&endIndex=39";
        let last = "/lol-match-history/v1/products/lol/other/matches?begIndex=40&endIndex=59";
        let mut script = vec![me(), (ALIAS, 200, json!([other()])), me()];
        for (path, status, ids) in [
            (GAMES, 200, 1..21),
            (next, 503, 0..0),
            (next, 200, 20..40),
            (last, 200, 40..42),
        ] {
            let games:Vec<_>=ids.map(|i|json!({"gameId":i,"gameDuration":300,"gameCreation":1000,
                "participantIdentities":[{"player":{"puuid":"other","platformId":"LAB"},"participantId":2}],
                "participants":[{"participantId":2,"championId":11,"stats":{"kills":9,"win":true}}]})).collect();
            script.extend([
                me(),
                (
                    path,
                    status,
                    json!({"platformId":"LAB","games":{"totalCount":42,"gameCount":games.len(),"games":games}}),
                ),
            ]);
            if status == 200 {
                script.push(me());
            }
        }
        let s = server(script);
        let mut search = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
        let player = wait(|| search.poll()).unwrap().players.remove(0);
        let mut h = search.history(&player).unwrap();
        assert_eq!(wait(|| h.poll()).unwrap().len(), 20);
        for count in [0, 19, 2] {
            h.more().unwrap();
            assert_eq!(h.more(), Err(Busy));
            let result = wait(|| h.poll());
            if count == 0 {
                assert_eq!(result.err(), Some(Unavailable));
                assert_eq!(h.offset, 20);
            } else {
                assert_eq!(result.unwrap().len(), count);
            }
        }
        assert!(h.ended() && h.seen.len() == 41);
        assert_eq!(h.more(), Err(Invalid));
        s.lock().unwrap().privacy.invalidate();
        assert!(!h.valid());
    }
    #[test]
    fn public_header_and_lazy_roster() {
        let mut game = json!({"gameId":7,"platformId":"LAB","gameDuration":300,"gameCreation":1000,
            "participantIdentities":[{"player":{"puuid":"other"},"participantId":2}],
            "participants":[{"participantId":2,"championId":11,"teamId":100,"stats":{"kills":9,"win":true}}]});
        let mut failed = game.clone();
        failed["gameId"] = json!(9);
        let single = game.clone();
        let page = json!({"games":{"games":[game, failed]}});
        for (seat, uid, visibility) in [(3, "peer", "VISIBLE"), (4, "masked", "HIDDEN")] {
            game["participantIdentities"].as_array_mut().unwrap().push(json!({
                "participantId":seat,"player":{"puuid":uid,"gameName":"Ally","nameVisibilityType":visibility}}));
            game["participants"].as_array_mut().unwrap().push(json!({
                "participantId":seat,"championId":22,"teamId":100,"stats":{"win":true,"totalMinionsKilled":121}}));
        }
        let mut profile = other();
        profile["profileIconId"] = json!(29);
        let ranks = json!({"puuid":"other","queues":[
            {"queueType":"RANKED_SOLO_5x5","tier":"GOLD","division":"II","leaguePoints":15},
            {"queueType":"RANKED_FLEX_SR","tier":"DIAMOND","division":"III","leaguePoints":39}]});
        let s = server(vec![
            me(),
            (ALIAS, 200, json!([other()])),
            me(),
            me(),
            (GAMES, 200, page),
            me(),
            me(),
            (PROFILE, 200, profile),
            ("/lol-ranked/v1/ranked-stats/other", 200, ranks),
            ("/lol-match-history/v1/games/9", 404, json!({})),
            ("/lol-match-history/v1/games/7", 503, json!({})),
            ("/lol-match-history/v1/games/7", 200, single),
            me(),
            ("/lol-match-history/v1/games/7", 200, game.clone()),
            me(),
        ]);
        let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
        let p = wait(|| q.poll()).unwrap().players.remove(0);
        let (full, _) = parse_matches(&json!({"games":{"games":[game]}}), &p).unwrap();
        assert_eq!(full[0].participants.len(), 2);
        let mut h = q.history(&p).unwrap();
        let mut rows = wait(|| h.poll()).unwrap();
        assert_eq!(rows[0].participants.len(), 1);
        let header = wait(|| h.header().filter(|h| h.solo != SoloRank::NotLoaded)
            .cloned().map(Ok)).unwrap();
        assert_eq!(header.icon, Some(29));
        assert!(matches!(header.solo, SoloRank::Ranked { lp: 15, .. }));
        assert!(matches!(header.flex, SoloRank::Ranked { lp: 39, .. }));
        assert_eq!(s.lock().unwrap().search.history_requests, 1);
        h.expand(9).unwrap();
        let (failed_id, failure) = wait(|| h.poll_game_detail(&mut rows).map(Ok)).unwrap();
        assert_eq!((failed_id, failure), (9, Err(NotFound)));
        assert!(h.needs_detail(9));
        assert!(h.needs_detail(7));
        assert!(!h.needs_detail(8));
        assert_eq!(h.expand(8), Err(Invalid));
        h.expand(7).unwrap();
        assert_eq!(wait(|| h.poll_detail(&mut rows)), Err(Unavailable));
        assert!(h.needs_detail(7));
        h.expand(7).unwrap();
        assert_eq!(wait(|| h.poll_detail(&mut rows)), Err(Malformed));
        assert_eq!(rows[0].participants.len(), 1);
        assert!(h.needs_detail(7));
        h.expand(7).unwrap();
        h.expand(7).unwrap();
        let (id, result) = wait(|| h.poll_game_detail(&mut rows).map(Ok)).unwrap();
        assert_eq!(id, 7);
        result.unwrap();
        assert_eq!(rows[0], full[0]);
        assert_eq!(rows[1].participants.len(), 1);
        assert!(!h.needs_detail(7));
        assert_eq!(h.stats()["3:LAB:7:other"]["historyCount"], 3.);
        assert_eq!(h.stats()["3:LAB:7:peer"]["totalMinionsKilled"], 121.);
        assert!(!h.stats()["3:LAB:7:peer"].contains_key("kills"));
        h.expand(7).unwrap();
        assert_eq!(s.lock().unwrap().search.history_requests, 5);
        s.lock().unwrap().denied.insert("peer".into());
        h.prune(&mut rows);
        assert_eq!(rows[0].participants.len(), 1);
        assert!(!h.stats().contains_key("3:LAB:7:peer"));
        s.lock().unwrap().denied.insert("other".into());
        assert_eq!(h.access(), Err(Forbidden));
        assert_eq!(h.header().unwrap().icon, Some(29));
        s.lock().unwrap().rank_denied.insert("other".into());
        let header = h.header().unwrap();
        assert_eq!(header.icon, Some(29));
        assert!(matches!(header.solo, SoloRank::NotLoaded));
    }

    #[test]
    fn owner_mismatch_expires_previous_selection() {
        let s = server(vec![
            me(),
            (ALIAS, 200, json!([other()])),
            me(),
            me(),
            (GAMES, 200, json!({"games":{"games":[]}})),
            me(),
            (ME, 200, other()),
        ]);
        let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
        let p = wait(|| q.poll()).unwrap().players.remove(0);
        let mut h = q.history(&p).unwrap();
        wait(|| h.poll()).unwrap();
        let mut next = submit(&s, "owner", "LAB", "Local", "001").unwrap();
        assert_eq!(wait(|| next.poll()).err(), Some(Stale));
        assert_eq!(h.access(), Err(Stale));
        assert!(!h.binding_changed());
    }
    #[test]
    fn selected_only() {
        let games = json!({"platformId":"LAB","games":{"games":[{"platformId":"LAB","gameId":7,"gameDuration":300,"gameCreation":1000,"participantIdentities":[{"player":{"puuid":"other"},"participantId":2}],"participants":[{"participantId":1},{"participantId":2,"championId":11,"stats":{"kills":9,"win":true}}]}]}});
        let s = server(vec![
            me(),
            (ALIAS, 200, json!([other()])),
            me(),
            me(),
            (GAMES, 200, games),
            me(),
        ]);
        let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
        let p = wait(|| q.poll()).unwrap().players.remove(0);
        let mut fake = p.clone();
        fake.puuid = "fake".into();
        assert!(matches!(q.history(&fake), Err(Forbidden)));
        let mut h = q.history(&p).unwrap();
        assert!(matches!(q.history(&p), Err(Forbidden)));
        let rows = wait(|| h.poll()).unwrap();
        assert_eq!(rows[0].participants.len(), 1);
        assert_eq!(rows[0].participants[0].kills, 9);
        assert!(s.lock().unwrap().scope.is_none());
        q.job.session.attempt -= Duration::from_secs(91);
        assert!(!q.valid());
    }
    #[test]
    fn guard_cross_cooldown() {
        let (mut worker, rx) = older::tests::fixture();
        worker.state = regional_server(
            "HN1",
            vec![
                me(),
                (ALIAS, 200, json!([other()])),
                me(),
                me(),
                (GAMES, 429, Value::Null),
                me(),
                (GAMES, 200, json!({"games":{"games":[]}})),
                me(),
            ],
        );
        let game=parse_sgp_match_json("HN1",br#"{"gameId":1,"participants":[{"puuid":"other","riotIdGameName":"New User","riotIdTagline":"00X"}]}"#).unwrap();
        {
            let mut st = worker.state.lock().unwrap();
            st.scope = Some(scope("owner", &game));
            st.privacy.roster(&game);
        }
        let mut q = worker
            .search_players_in_region("owner", "HN1", Some("HN1"), "New User", "00X")
            .unwrap();
        let p = wait(|| q.poll()).unwrap().players.remove(0);
        let mut existing = worker.selected_history("owner", &game, "other").unwrap();
        let mut h = q.history(&p).unwrap();
        assert_eq!(wait(|| h.poll()).err(), Some(RateLimited));
        assert!(!worker.history_cooling_down());
        assert_eq!(worker.search_cooldown_secs(), 75);
        assert_eq!(h.more(), Err(RateLimited));
        assert!(rx.try_recv().is_err());
        assert!(existing.request(1).is_ok());
        worker.state.lock().unwrap().search.retry = None;
        h.more().unwrap();
        assert!(wait(|| h.poll()).unwrap().is_empty());
        h.job.session.attempt -= Duration::from_secs(91);
        assert_eq!(h.access(), Ok(()));
        let st = worker.state.lock().unwrap();
        assert_eq!(
            (st.search.history_requests, st.search.profile_requests),
            (2, 0)
        );
    }
    #[test]
    fn guard_summary_cooldown() -> Result<()> {
        let (mut worker, rx) = older::tests::fixture();
        worker.state = regional_server("HN1", vec![me(), (ALIAS, 200, json!([other()])), me()]);
        let game=parse_sgp_match_json("HN1",br#"{"gameId":1,"participants":[{"puuid":"other","riotIdGameName":"New User","riotIdTagline":"00X"}]}"#)?;
        {
            let mut st = worker.state.lock().unwrap();
            st.scope = Some(scope("owner", &game));
            st.privacy.roster(&game);
        }
        let mut q = worker
            .search_players_in_region("owner", "HN1", Some("HN1"), "New User", "00X")
            .unwrap();
        let p = wait(|| q.poll()).unwrap().players.remove(0);
        let mut cursor = worker.selected_history("owner", &game, "other").unwrap();
        cursor.request(1).unwrap();
        let older::Work::Page(req) = rx.try_recv()? else {
            panic!()
        };
        let mut db = Storage::open(":memory:")?;
        AutomationConfig::default().save(&db)?;
        db.save_session_cache(&SessionCache {
            platform_id: "HN1".into(),
            puuid: "owner".into(),
            sgp_token: "synthetic".into(),
            expires_at: now() + 60000,
            updated_at: now(),
        })?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        SUMMARY_PORT.set(listener.local_addr()?.port());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buf = [0; 2048];
            let n = socket.read(&mut buf).unwrap();
            assert!(
                std::str::from_utf8(&buf[..n])
                    .unwrap()
                    .contains("/other/SUMMARY?startIndex=0&count=20")
            );
            write!(socket,"HTTP/1.1 429 Limited\r\nRetry-After: 140\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        req.run(&mut db, &worker.state);
        SUMMARY_PORT.set(0);
        assert_eq!(
            cursor.poll().unwrap().1.err(),
            Some(older::Error::RateLimited)
        );
        server.join().unwrap();
        let mut st = worker.state.lock().unwrap();
        let deadline = st.summary_retry.unwrap();
        assert!(deadline > Instant::now() + Duration::from_secs(135));
        st.throttle(&history::RetryAt(Instant::now() + Duration::from_secs(5)));
        assert_eq!(st.summary_retry, Some(deadline));
        drop(st);
        assert_eq!(q.job.session.allowed(&p.puuid), Ok(()));
        assert_eq!(worker.search_cooldown_secs(), 0);
        assert_eq!(cursor.request(2), Err(older::Error::RateLimited));
        assert!(rx.try_recv().is_err());
        assert_eq!(worker.state.lock().unwrap().search.history_requests, 0);
        Ok(())
    }
    #[test]
    fn guard_refresh() {
        let page = json!({"platformId":"LAB","games":{"games":[{"gameId":7,"gameDuration":300,"gameCreation":1000,"participantIdentities":[{"player":{"puuid":"other"},"participantId":2}],"participants":[{"participantId":2,"championId":11,"stats":{"win":true}}]}]}});
        let s = server(vec![
            me(),
            (ALIAS, 200, json!([other()])),
            me(),
            me(),
            (GAMES, 200, page),
            me(),
            (ME, 200, json!({"gameName":"Local"})),
            me(),
        ]);
        let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
        let p = wait(|| q.poll()).unwrap().players.remove(0);
        let mut h = q.history(&p).unwrap();
        assert_eq!(wait(|| h.poll()).unwrap().len(), 1);
        h.more().unwrap();
        assert_eq!(wait(|| h.poll()).err(), Some(IdentityUnavailable));
        assert!(h.valid() && q.valid());
        assert!(h.job.session.me().is_ok());
        assert_eq!(s.lock().unwrap().search.history_requests, 1);
    }
    #[test]
    fn status_and_denial() {
        for (status, error) in [
            (401, Unauthorized),
            (403, Forbidden),
            (404, NotFound),
            (429, RateLimited),
            (500, Unavailable),
        ] {
            let s = server(vec![
                me(),
                (ALIAS, 200, json!([other()])),
                me(),
                me(),
                (GAMES, status, Value::Null),
            ]);
            let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
            let p = wait(|| q.poll()).unwrap().players.remove(0);
            let mut h = q.history(&p).unwrap();
            assert_eq!(wait(|| h.poll()).err(), Some(error));
            assert_eq!(
                s.lock().unwrap().denied.contains("other"),
                matches!(status, 401 | 403)
            );
            if matches!(status, 401 | 403) {
                assert_eq!(h.more(), Err(error));
                assert!(q.history(&p).is_err());
                assert_eq!(s.lock().unwrap().search.history_requests, 1);
                assert!(q.valid() && !h.valid());
                s.lock().unwrap().owner = None;
                assert!(!q.valid());
            }
            if status == 429 {
                assert!(matches!(
                    submit(&s, "owner", "LAB", "New User", "00X"),
                    Err(RateLimited)
                ))
            }
        }
    }

    #[test]
    fn manual_pages_ignore_profile_labels_and_stop_on_repeat() {
        for label in [None, Some("UNKNOWN"), Some("PRIVATE")] {
            let mut hit = other();
            hit.as_object_mut().unwrap().remove("privacy");
            if let Some(label) = label {
                hit["privacy"] = label.into();
            }
            let page = json!({"platformId":"LAB","games":{"games":[{"gameId":7,"gameDuration":300,"gameCreation":1000,"participantIdentities":[{"player":{"puuid":"other"},"participantId":2}],"participants":[{"participantId":2,"championId":11,"stats":{"win":true}}]}]}});
            let mut next = page.clone();
            next["games"]["games"][0]["gameId"] = json!(8);
            let s = server(vec![
                me(),
                (ALIAS, 200, json!([hit])),
                me(),
                me(),
                (GAMES, 200, page),
                me(),
                me(),
                (
                    "/lol-match-history/v1/products/lol/other/matches?begIndex=1&endIndex=20",
                    200,
                    next.clone(),
                ),
                me(),
                me(),
                (
                    "/lol-match-history/v1/products/lol/other/matches?begIndex=2&endIndex=21",
                    200,
                    next,
                ),
                me(),
            ]);
            let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
            let p = wait(|| q.poll()).unwrap().players.remove(0);
            let mut h = q.history(&p).unwrap();
            assert_eq!(wait(|| h.poll()).unwrap().len(), 1);
            h.more().unwrap();
            assert_eq!(wait(|| h.poll()).unwrap()[0].game_id, 8);
            h.more().unwrap();
            assert!(wait(|| h.poll()).unwrap().is_empty());
            assert!(h.ended());
            let st = s.lock().unwrap();
            assert_eq!(st.search.history_requests, 3);
            assert_eq!(st.search.profile_requests, 0);
            assert_ne!(st.privacy.public("other"), Some(true));
        }
    }

    #[test]
    fn local_revocation_blocks_new_selection() {
        let s = server(vec![me(), (ALIAS, 200, json!([other()])), me()]);
        let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
        let p = wait(|| q.poll()).unwrap().players.remove(0);
        {
            let mut st = s.lock().unwrap();
            let client = st.privacy.current().unwrap().clone();
            st.privacy.hide(&client, "other");
        }
        assert!(matches!(q.history(&p), Err(Hidden)));
        assert_eq!(s.lock().unwrap().search.history_requests, 0);
    }
    #[test]
    fn cancelled_history_keeps_only_current_server_limits() {
        let mut observed = Vec::new();
        for (status, switched) in [
            (401, false),
            (403, false),
            (429, false),
            (401, true),
            (403, true),
            (429, true),
            (200, false),
        ] {
            let (sent, received) = mpsc::channel();
            let (resume, paused) = mpsc::channel();
            let s = scripted_server(
                "LAB",
                vec![
                    me(),
                    (ALIAS, 200, json!([other()])),
                    me(),
                    me(),
                    (GAMES, status, json!({"games":{"games":[]}})),
                ],
                move |st| {
                    sent.send(()).unwrap();
                    paused.recv_timeout(Duration::from_secs(3)).unwrap();
                    if switched {
                        st.connection += 1;
                    }
                },
            );
            let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
            let p = wait(|| q.poll()).unwrap().players.remove(0);
            let mut h = q.history(&p).unwrap();
            let result = h.job.rx.take().unwrap();
            received.recv_timeout(Duration::from_secs(5)).unwrap();
            drop(h);
            resume.send(()).unwrap();
            let outcome = result.recv_timeout(Duration::from_secs(5)).unwrap();
            if status == 200 {
                assert!(matches!(outcome, Err(Stale)));
            }
            let st = s.lock().unwrap();
            assert_eq!(st.search.history_requests, 1);
            observed.push((
                st.denied.contains("other"),
                st.expired.contains("other"),
                st.summary_retry.is_some(),
                st.search.retry.is_some(),
            ));
        }
        let clear = (false, false, false, false);
        assert_eq!(
            observed,
            [
                (true, true, false, false),
                (true, false, false, false),
                (false, false, false, true),
                clear,
                clear,
                clear,
                clear
            ]
        );
    }
    #[test]
    fn revoked_or_switched_during_history() {
        for switch in [false, true] {
            let s = scripted_server(
                "LAB",
                vec![
                    me(),
                    (ALIAS, 200, json!([other()])),
                    me(),
                    me(),
                    (GAMES, 200, json!({"games":{"games":[]}})),
                    me(),
                ],
                move |st| {
                    if switch {
                        st.owner = None;
                    } else {
                        st.deny("other", 403, 0);
                    }
                },
            );
            let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
            let p = wait(|| q.poll()).unwrap().players.remove(0);
            let mut h = q.history(&p).unwrap();
            assert_eq!(
                wait(|| h.poll()).err(),
                Some(if switch { Stale } else { Forbidden })
            );
            assert!(!h.valid());
            assert!(h.more().is_err());
        }
    }
}

fn check_detail_access(game: &Value, puuid: &str, platform: &str) -> Outcome<()> {
    let players = game["participantIdentities"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|id| &id["player"])
        .filter(|player| player["puuid"] == puuid);
    for (resource, raw) in std::iter::once((true, game)).chain(players.map(|p| (false, p))) {
        if !same_region(raw, platform)
            && ["platformId", "currentPlatformId"].iter().any(|k| {
                raw[*k]
                    .as_str()
                    .is_some_and(|r| same_platform(r, r) && !same_platform(r, platform))
            })
        {
            return Err(Forbidden);
        }
        if !roster::visibility_matches(raw, |key, v| {
            if key.ends_with("Type") {
                !matches!(v.as_str(), Some("HIDDEN" | "PRIVATE" | "MASKED"))
            } else {
                v != true
            }
        }) || raw["private"] == true
            || raw["visibility"] == "HIDDEN"
            || resource
                && (raw["isPrivate"] == true
                    || raw["privacy"] == "PRIVATE"
                    || raw["profilePrivacy"] == "PRIVATE")
        {
            return Err(Hidden);
        }
    }
    Ok(())
}

#[test]
fn nested_detail_denials_keep_attempt() {
    let mut game = serde_json::json!({"platformId":"NA1","participantIdentities":[
        {"player":{"puuid":"other","platformId":"EUW1","nameVisibilityType":"HIDDEN"}},
        {"player":{"puuid":"target","platformId":"NA1"}}
    ]});
    assert!(check_detail_access(&game, "target", "NA1").is_ok());
    for (key, value, error) in [("platformId", "EUW1", Forbidden), ("nameVisibilityType", "HIDDEN", Hidden)] {
        game["participantIdentities"][1]["player"][key] = value.into();
        let result = check_detail_access(&game, "target", "NA1");
        assert_eq!(result, Err(error));
        assert!(!retry_detail(&result));
        game["participantIdentities"][1]["player"]["platformId"] = "NA1".into();
    }
}

fn retry_detail(result: &Outcome<()>) -> bool {
    !matches!(result, Ok(()) | Err(Unauthorized | Forbidden | Hidden))
}

#[test]
fn detail_retry_policy() {
    for e in [
        NotFound,
        Malformed,
        Timeout,
        Busy,
        Unavailable,
        RateLimited,
        Stale,
        IdentityUnavailable,
    ] {
        assert!(retry_detail(&Err(e)));
    }
    for r in [Ok(()), Err(Unauthorized), Err(Forbidden), Err(Hidden)] {
        assert!(!retry_detail(&r));
    }
}

pub(super) fn local_page(client: &LcuClient, uid: &str, platform: &str, start: usize, count: usize)
    -> Result<(Vec<Box<serde_json::value::RawValue>>, bool)> {
    local_range(client, uid, platform, start, count, true)
}
pub(super) fn local_range(client: &LcuClient, uid: &str, platform: &str, start: usize, count: usize, details: bool)
    -> Result<(Vec<Box<serde_json::value::RawValue>>, bool)> {
    let (games, end, _) = local_range_with_count(client, uid, platform, start, count, details)?;
    let end = end || games.is_empty();
    Ok((games, end))
}
pub(super) fn local_range_with_count(client: &LcuClient, uid: &str, platform: &str, start: usize, count: usize, details: bool)
    -> Result<(Vec<Box<serde_json::value::RawValue>>, bool, usize)> {
    let size = count.min(20);
    let read = |path: &str| -> Result<Value> {
        let response = client.raw_request(path, false)?;
        if response.status().as_u16() == 429 {
            return Err(history::RetryAt(history::retry_at(&response)).into());
        }
        history_json(response.error_for_status()?)
    };
    let data = read(&format!(
        "/lol-match-history/v1/products/lol/{uid}/matches?begIndex={start}&endIndex={}", start + size - 1))?;
    let p = Player { puuid: uid.into(), platform: platform.into(), riot_name: String::new(), source: Source::Current, profile_icon_id: None, level: None, private: None, last_game_date: None };
    let rows = data["games"]["games"].as_array().ok_or("战绩列表格式错误")?;
    let mut games = Vec::new();
    decode_matches(&data, &p, |raw| games.push(raw.clone())).map_err(|_| "战绩列表解析失败")?;
    for game in &mut games {
        if details && game["participants"].as_array().is_some_and(|v| v.len()==1)
            && let Some(id) = pick::number(&game["gameId"]).filter(|v| *v > 0)
        {
            let detail = match read(&format!("/lol-match-history/v1/games/{id}")) {
                Ok(v) if pick::number(&v["gameId"]) == Some(id) => v,
                Err(e) if e.is::<history::RetryAt>() || history::denial(e.as_ref()).is_some() => return Err(e),
                _ => continue,
            };
            let page = serde_json::json!({"games":{"games":[detail]}});
            let _ = decode_matches(&page, &p, |raw| *game = raw.clone());
        }
    }
    let end = rows.len() < size;
    Ok((games.iter().map(serde_json::value::to_raw_value).collect::<std::result::Result<_,_>>()?, end, rows.len()))
}

#[test]
fn renamed_cn_players_and_mayhem_history() {
    use serde_json::json;
    for name in ["你在干嘛？", "真的吗?", "星*辰", "•星辰•", "MMP、、、天禄", "星·辰"] {
        let v = json!({"puuid":"real-user","gameName":name,"tagLine":"一区1",
            "displayName":"旧名","internalName":"旧名","summonerName":"旧名","name":"旧名","unnamed":true});
        assert!(profile_source::current_riot_id(&v));
        let mut conflict = v.clone();
        conflict["riotIdGameName"] = json!("另一人");
        assert!(!profile_source::current_riot_id(&conflict));
        assert!(roster::checked_name(&conflict, false).is_none());
        assert_eq!(roster::checked_name(&v, false), Some((name, "一区1")));
        assert!(roster::consistent_label(&v, (name, "一区1")));
        assert_eq!(game_names::full_id(&format!("{name}#一区1")), Some((name, "一区1")));
        assert!(candidate(&v, "HN10", Source::Name, name, "一区1").is_some());
        let row = json!({"puuid":"real-user","riotIdGameName":name,"riotIdTagline":"一区1",
            "summonerName":"旧名","teamId":100,"championId":51,"win":true});
        assert!(summoner_shape(&row));
        assert!(candidate(&row, "HN10", Source::Name, name, "一区1").is_some());
        let game = json!({"metadata":{"product":"lol","tags":["normal","q_2400"],
            "participants":["real-user"]},"json":{"gameId":8786879262_i64,"queueId":2400,
            "platformId":"HN10","participants":[row]}});
        let m = older::checked_match("HN10", "real-user", &serde_json::to_vec(&game).unwrap()).unwrap();
        assert_eq!(m.queue_id, 2400);
        assert_eq!(m.participants[0].riot_name, name);
    }
    for mask in ["A\u{200b}", "A#B"] {
        assert!(!input(mask, "一区1"));
    }
}

#[test]
fn card_fields_merge_by_platform_and_identity() {
    use serde_json::json;
    let mut v = json!({"puuid":"other","gameName":"New User","tagLine":"00X","unnamed":true,
        "profileIconId":7,"summonerLevel":0,"revisionDate":1700000000000i64,"lastGameDate":1700000000});
    let read = |v: &Value| candidate(v,"HN1",Source::Name,"New User","00X").unwrap();
    let a = read(&v);
    assert_eq!((a.profile_icon_id,a.level,a.private,a.last_game_date),(Some(7),None,None,Some(1700000000000)));
    v["privacy"]=json!("PRIVATE");
    v["profileIconId"]=json!(-1);
    v["summonerLevel"]=json!(54);
    let mut b = read(&v);
    assert_eq!(b.profile_icon_id,None);
    assert_eq!(b.last_game_date,None);
    b.platform="CN_HN1".into();
    b.last_game_date=millis(&json!(1700000000000i64));
    v["privacy"]=json!("PUBLIC");
    let mut c=read(&v);
    assert_eq!(c.private,Some(false));
    c.platform="NJ100".into();
    let out=merge_players([a,b,c]);
    assert_eq!(out.len(),2);
    let p=&out[0];
    assert_eq!((p.profile_icon_id,p.level,p.private,p.last_game_date),(Some(7),Some(54),Some(true),None));
    for bad in [-1, 0, 1_230_767_999, 9_999_999_999, 10_000_000_000, 1_230_767_999_999, now()+86400000] {
        assert_eq!(activity_millis(bad), None);
    }
    for date in [1230768000, 1230768000000] {
        assert_eq!(activity_millis(date), Some(1230768000000));
    }
}
