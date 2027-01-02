use super::*;
use older::Error as Failure;
use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    time::Instant,
};

mod numeric;
const VISIBLE: Duration = Duration::from_secs(2);
const LEASE: Duration = Duration::from_secs(90);
pub(super) struct DraftAlly {
    pub puuid: String,
    pub champion_id: i64,
    pub riot_name: String,
    pub riot_tag: String,
    pub identity: SeatIdentity,
}
#[derive(Default)]
pub(super) struct Cache {
    draft: Option<(String, String, i64, Vec<DraftAlly>)>,
    pub(super) history_enabled: bool,
    pub(super) profile_session: Option<SessionCache>,
    pub(super) raw_slots: Vec<(i64, String, String)>,
    raw_private: std::collections::HashSet<String>,
    pub(super) candidates: Vec<(usize, i64, String)>,
    numbers: numeric::Lookup,
    draft_names: HashMap<String, (String, String)>,
    names: HashMap<String, (String, String)>,
    automatic: HashMap<String, Instant>,
    client: Option<(Arc<LcuClient>, Instant)>,
    // A phase reset rotates profile callbacks, but need not end a manual page.
    manual_since: Option<Instant>,
    last_binding: Option<Instant>,
    live: Option<(HashMap<String, String>, Instant)>,
    visible_live: HashMap<String, (Instant, Instant)>,
    signal: Option<mpsc::SyncSender<()>>,
    queue: VecDeque<(String, Instant)>,
    // A roster re-entry issues a different lease even for the same PUUID.
    fetching: HashMap<String, (Option<Instant>, std::sync::Weak<()>)>,
    revoked: HashMap<String, Instant>,
    results: HashMap<String, (Outcome, Instant)>,

    // Connection-scoped stops survive phase changes, unlike badge results.
    retryable: std::collections::HashSet<String>,
    failures: HashMap<String, (Failure, u8, Option<Instant>)>,
}

impl Cache {
    pub(super) fn reset_history(st: &mut history::State) {
        let client = st.privacy.client.clone();
        let mut restricted = std::mem::take(&mut st.privacy.results);
        restricted.retain(|_, (result, _)| *result == Outcome::Known(true));
        st.reset();
        // Rotate the Arc so old profile callbacks cannot publish into the new generation.
        if let Some((c, observed)) = client {
            st.privacy.bind(&c);
            st.privacy.client.as_mut().unwrap().1 = observed;
            st.privacy.results = restricted;
        }
    }
    pub fn invalidate(&mut self) {
        *self = Self {
            draft: self.draft.take(),
            manual_since: self.manual_since,
            last_binding: self.client.as_ref().map(|(_, t)| *t).or(self.last_binding),
            signal: self.signal.take(),
            numbers: self.numbers.reset(),

            revoked: std::mem::take(&mut self.revoked),
            retryable: std::mem::take(&mut self.retryable),
            failures: std::mem::take(&mut self.failures),
            ..Default::default()
        };
    }
    pub(super) fn disconnect(&mut self) {
        self.draft = None;
        self.revoked.clear();
        self.numbers.withheld.clear();
        self.failures.clear();
        self.retryable.clear();
    }
    fn failure(&self, id: &str, now: Instant) -> Option<Failure> {
        let &(error, _, until) = self.failures.get(id)?;
        until.is_none_or(|end| now < end).then_some(error)
    }
    pub fn bind(&mut self, c: &LcuClient) {
        if let Some((old, t)) = &mut self.client
            && old.c.port == c.c.port
            && old.c.password == c.c.password
            && core_model::same_platform(&old.c.platform_id, &c.c.platform_id)
            && Arc::ptr_eq(&old.active, &c.active)
            && t.elapsed() < LEASE
        {
            *t = Instant::now();
            return;
        }
        let replaced = self.client.is_some();
        self.invalidate();
        let previous = self.last_binding.take();
        if replaced || previous.is_none_or(|observed| observed.elapsed() >= LEASE) {
            self.manual_since = Some(Instant::now());
        }
        self.client = Some((
            Arc::new(LcuClient {
                http: c.http.clone(),
                c: c.c.clone(),
                active: c.active.clone(),
            }),
            Instant::now(),
        ));
    }
    pub(super) fn observe_badges(&mut self, game: &Value, select: bool, live: &MatchRecord) {
        let data = if select { game } else { &game["gameData"] };
        let sides = if select {
            vec!["myTeam", "theirTeam"]
        } else {
            pick::sides(data)
        };
        self.raw_private = sides
            .into_iter()
            .flat_map(|side| data[side].as_array().into_iter().flatten())
            .zip(&live.participants)
            .filter(|(raw, p)| {
                !p.puuid.is_empty() && raw["puuid"] == p.puuid && profile_source::private(raw)
            })
            .map(|(_, p)| p.puuid.clone())
            .collect();
    }

    pub(super) fn allies(&self, owner: &str, region: &str, game: i64) -> Option<&[DraftAlly]> {
        let (o, r, g, rows) = self.draft.as_ref()?;
        (o == owner && core_model::same_platform(r, region) && *g == game).then_some(rows)
    }
    pub(super) fn retain_game(&mut self, owner: &str, region: &str, game: i64) {
        if self.draft.as_ref().is_some_and(|(o,r,g,_)| o != owner || !core_model::same_platform(r,region) || game > 0 && *g != game) {
            self.draft = None;
            self.draft_names.clear();
        }
    }
    pub(super) fn remember_allies(&mut self, game: &MatchRecord, seats: &[LiveSeat], owner: &str) {
        let Some((me, _)) = game
            .participants
            .iter()
            .zip(seats)
            .find(|(p, s)| s.is_self && p.puuid == owner)
        else {
            return;
        };
        self.draft_names.clear();
        let mut allies = Vec::new();
        for (p, s) in game.participants.iter().zip(seats) {
            if p.team_id == me.team_id && !s.is_self && self.authorized(&p.puuid)
                && matches!(s.identity, SeatIdentity::Public | SeatIdentity::Pending) {
                allies.push(DraftAlly { puuid: p.puuid.clone(), champion_id: p.champion_id,
                    riot_name: p.riot_name.clone(), riot_tag: p.riot_tag.clone(), identity: s.identity.clone() });
            }
            if p.team_id == me.team_id && !s.is_self && s.identity == SeatIdentity::Public {
                self.draft_names
                    .insert(p.puuid.clone(), (p.riot_name.clone(), p.riot_tag.clone()));
            }
        }
        self.draft = Some((owner.into(), game.platform_id.clone(), game.game_id, allies));
    }

    fn authorized(&self, id: &str) -> bool {
        roster::ordinary_id(id) && !self.identity_stopped(id)
    }

    pub(super) fn complete(&mut self, m: &mut MatchRecord, seats: &mut [LiveSeat], cooling: bool) {
        // Invalidate outstanding lookups when a player leaves the roster.
        self.automatic.retain(|id, _| {
            if m.participants.iter().any(|p| p.puuid == *id)
                || self.candidates.iter().any(|v| v.2 == *id)
            {
                return true;
            }
            self.queue.retain(|(uid, _)| uid != id);
            self.names.remove(id);
            self.results.remove(id);
            false
        });
        for (p, seat) in m.participants.iter_mut().zip(seats.iter_mut()) {
            if self.identity_stopped(&p.puuid) {
                p.premade_group_id = None;
                p.puuid.clear();
                p.riot_name.clear();
                p.riot_tag.clear();
                seat.identity = SeatIdentity::Hidden;
                seat.is_self = false;
            }
        }
        let own_team = m
            .participants
            .iter()
            .zip(seats.iter())
            .find(|(_, s)| s.is_self)
            .map(|(p, _)| p.team_id);
        for (i, team, id) in self.candidates.clone() {
            if !self.authorized(&id)
                || !m
                    .participants
                    .get(i)
                    .is_some_and(|p| p.team_id == team && (p.puuid.is_empty() || p.puuid == id))
                || !seats.get(i).is_some_and(|seat| {
                    matches!(seat.identity, SeatIdentity::Pending | SeatIdentity::Public)
                })
            {
                continue;
            }
            self.automatic
                .entry(id.clone())
                .or_insert_with(Instant::now);
            if !cooling {
                self.demand(&id);
            }
            if Some(team) == own_team
                && m.participants[i].puuid == id
                && let Some(pair) = self.draft_names.remove(&id)
            {
                self.names.entry(id.clone()).or_insert(pair);
            }
            if let Some((name, tag)) = self.names.get(&id) {
                let p = &mut m.participants[i];
                p.puuid = id;
                p.riot_name = name.clone();
                p.riot_tag = tag.clone();
                seats[i].identity = SeatIdentity::Public;
            }
        }
    }
    pub(super) fn sustain(
        &mut self,
        m: &MatchRecord,
        denied: &std::collections::HashSet<String>,
        cooling: bool,
    ) {
        for p in &m.participants {
            let id = &p.puuid;
            if !denied.contains(id) && self.live_current(&m.platform_id, id, &p.riot_name) {
                self.automatic
                    .entry(id.clone())
                    .or_insert_with(Instant::now);
                self.renew(id);
                if !cooling {
                    self.demand(id);
                }
            }
        }
    }
    pub fn roster(&mut self, m: &MatchRecord) {
        let rows: HashMap<_, _> = m
            .participants
            .iter()
            .filter(|p| {
                roster::ordinary_id(&p.puuid)
                    && (p.riot_name.is_empty()
                        || profile_source::visible(riot_id_parts(&p.riot_name, "").0))
                    && (p.platform_id.is_empty()
                        || core_model::same_platform(&p.platform_id, &m.platform_id))
                    && m.participants.iter().filter(|q| q.puuid == p.puuid).count() == 1
            })
            .map(|p| (p.puuid.clone(), p.riot_name.clone()))
            .collect();
        self.visible_live.retain(|id, _| {
            self.live.as_ref().is_some_and(|(old, t)| {
                t.elapsed() < LEASE && old.contains_key(id) && rows.contains_key(id)
            })
        });
        for id in rows.keys() {
            self.renew(id);
        }
        self.live = Some((rows, Instant::now()));
    }
    #[cfg(test)]
    pub(super) fn expire_client(&mut self) {
        self.client.as_mut().unwrap().1 -= LEASE;
    }
    pub(super) fn manual_current(&self, since: Instant, old: &LcuClient) -> bool {
        self.manual_since.is_some_and(|start| start <= since)
            && self.current().is_some_and(|c| {
                old.c.port == c.c.port
                    && old.c.password == c.c.password
                    && core_model::same_platform(&old.c.platform_id, &c.c.platform_id)
                    && Arc::ptr_eq(&old.active, &c.active)
            })
    }
    pub(super) fn current(&self) -> Option<&Arc<LcuClient>> {
        let (c, t) = self.client.as_ref()?;
        (t.elapsed() < LEASE && c.active.load(Ordering::Acquire)).then_some(c)
    }
    pub(super) fn live_current(&self, platform: &str, id: &str, name: &str) -> bool {
        self.current()
            .is_some_and(|c| core_model::same_platform(&c.c.platform_id, &platform))
            && self.live.as_ref().is_some_and(|(rows, t)| {
                t.elapsed() < LEASE && rows.get(id).is_some_and(|n| n == name)
            })
    }
    // Badge refreshes do not rotate a live history lease.
    // A profile badge never grants history access. The selected request must
    // still pass the caller's owner, region, session and denial checks.
    pub(super) fn identity_stopped(&self, id: &str) -> bool {
        self.revoked.contains_key(id)
            || matches!(
                self.failure(id, Instant::now()),
                Some(Failure::CrossRegion | Failure::ProfileMismatch)
            )
    }
    pub(super) fn manual_access(&self, id: &str) -> std::result::Result<(), older::Error> {
        self.current().ok_or(Failure::Unavailable)?;
        if !profile_source::identity(id) || self.revoked.contains_key(id) {
            return Err(Failure::Hidden);
        }
        let now = Instant::now();
        if let Some(e @ (Failure::CrossRegion | Failure::ProfileMismatch)) = self.failure(id, now) {
            return Err(e);
        }
        Ok(())
    }
    pub(super) fn access(&self, id: &str) -> std::result::Result<(), older::Error> {
        self.manual_access(id)
    }
    pub(super) fn public(&self, id: &str) -> Option<bool> {
        self.current()?;
        if self.revoked.contains_key(id) {
            return Some(false);
        }
        match self.results.get(id).filter(|v| v.1 > Instant::now())?.0 {
            Outcome::Known(hidden) => Some(!hidden),
            _ => None,
        }
    }
    #[cfg(test)]
    pub(super) fn seed_visible(&mut self, id: &str) {
        self.renew(id);
    }
    #[cfg(test)]
    pub(super) fn seed_private(&mut self, id: &str) {
        self.results
            .insert(id.into(), (Outcome::Known(true), Instant::now() + LEASE));
    }
    #[cfg(test)]
    pub(super) fn seed_public(&mut self, id: &str) {
        self.results
            .insert(id.into(), (Outcome::Known(false), Instant::now() + LEASE));
    }
    fn renew(&mut self, id: &str) {
        let now = Instant::now();
        let lease = self.visible_live.entry(id.into()).or_insert((now, now));
        lease.1 = now;
    }
    pub(super) fn history_lease(&self, id: &str) -> Option<Instant> {
        let &(start, _) = self.visible_live.get(id)?;
        let (rows, t) = self.live.as_ref()?;
        (t.elapsed() < LEASE && rows.contains_key(id) && self.access(id).is_ok()).then_some(start)
    }
    #[cfg(all(test, not(windows)))]
    pub(super) fn expire_unknown(&mut self, id: &str) {
        let entry = self.failures.get_mut(id).unwrap();
        assert_eq!(entry.0, Failure::ProfileRetrying);
        entry.2 = Some(Instant::now());
    }
    fn private_badge(&self, id: &str) -> bool {
        self.current().is_some()
            && (self.raw_private.contains(id)
                || self.results.get(id).is_some_and(|&(result, end)| {
                    result == Outcome::Known(true) && end > Instant::now()
                }))
    }
    fn demand(&mut self, id: &str) -> bool {
        let now = Instant::now();
        if self.revoked.contains_key(id) {
            return self.private_badge(id);
        }
        if self.failure(id, now).is_some() {
            return self.private_badge(id);
        }
        if let Some(&(result, end)) = self.results.get(id)
            && now < end
            && (result != Outcome::Known(false) || end > now + Duration::from_secs(10))
        {
            return result == Outcome::Known(true);
        }

        if self.fetching.get(id).is_some_and(|(lease, token)| {
            *lease == self.automatic.get(id).copied() && token.strong_count() != 0
        }) {
            return false;
        }
        self.queue
            .retain(|(uid, t)| self.automatic.contains_key(uid) || t.elapsed() < VISIBLE);
        if let Some((_, t)) = self.queue.iter_mut().find(|(p, _)| p == id) {
            *t = now
        } else if self.queue.len() < 32 {
            self.queue.push_back((id.into(), now));
            if let Some(signal) = &self.signal {
                let _ = signal.try_send(());
            }
        }
        false
    }
    fn next(&mut self) -> Option<(Arc<LcuClient>, String)> {
        let c = self.current()?.clone();
        while let Some((id, t)) = self.queue.pop_front() {
            if (self.automatic.contains_key(&id) || t.elapsed() < VISIBLE) && self.authorized(&id) {
                return Some((c, id));
            }
        }
        None
    }
    // Keep old handles revoked even after a later successful verification.
    pub(super) fn revoked_since(&self, id: &str, start: Instant) -> bool {
        self.revoked.get(id).is_some_and(|t| *t >= start)
    }
    #[cfg(test)]
    pub(super) fn hide(&mut self, c: &Arc<LcuClient>, id: &str) {
        self.finish(c, id.into(), Outcome::Hidden);
    }
    fn finish_named(
        &mut self,
        c: &Arc<LcuClient>,
        id: String,
        result: Outcome,
        name: Option<(String, String)>,
    ) {
        if !self.authorized(&id) || !self.current().is_some_and(|cur| Arc::ptr_eq(cur, c)) {
            return;
        }
        if self.candidates.iter().any(|(_, _, uid)| uid == &id)
            && let Some(pair) = name
        {
            self.names.insert(id.clone(), pair);
        }
        self.finish(c, id, result);
    }
    fn finish(&mut self, c: &Arc<LcuClient>, id: String, result: Outcome) {
        if !self.current().is_some_and(|cur| Arc::ptr_eq(cur, c)) {
            return;
        }
        self.queue.retain(|(p, _)| p != &id);
        let now = Instant::now();
        if result == Outcome::Hidden {
            self.revoked.insert(id.clone(), now);
            if !self.private_badge(&id) {
                self.results.remove(&id);
            }
            return;
        }
        // A later badge response must not clear a connection-scoped identity stop.
        if matches!(
            self.failure(&id, now),
            Some(Failure::CrossRegion | Failure::ProfileMismatch)
        ) {
            return;
        }
        if result != Outcome::Known(true)
            && self.public(&id) == Some(false)
            && !matches!(
                result,
                Outcome::Failure(Failure::CrossRegion | Failure::ProfileMismatch)
            )
        {
            if let Outcome::Limited(end) = result {
                self.failures
                    .insert(id.clone(), (Failure::RateLimited, 1, Some(end)));
            }
            return;
        }
        self.retryable.remove(&id);
        let ttl = match result {
            Outcome::Hidden => unreachable!(),
            Outcome::Limited(end) => {
                self.failures
                    .insert(id.clone(), (Failure::RateLimited, 1, Some(end)));

                self.results.remove(&id);
                return;
            }
            Outcome::Denied(_) => {
                self.results.remove(&id);
                return;
            }
            Outcome::Failure(mut error) => {
                self.results.remove(&id);
                let count = self.failures.get(&id).map_or(1, |v| v.1.saturating_add(1));
                let until = if error == Failure::ProfileRetrying && count <= 2 {
                    Some(now + Duration::from_secs(if count == 1 { 1 } else { 3 }))
                } else {
                    if error == Failure::ProfileRetrying {
                        self.retryable.insert(id.clone());
                        error = Failure::ProfileUnavailable;
                    }
                    None
                };
                self.failures.insert(id, (error, count, until));
                return;
            }
            Outcome::Known(_) => 60,
        };
        self.failures.remove(&id);
        self.results.retain(|_, (_, end)| *end > now);
        if self.results.len() >= 128
            && let Some(key) = self
                .results
                .iter()
                .find(|(_, v)| v.0 != Outcome::Known(true))
                .map(|(k, _)| k.clone())
        {
            self.results.remove(&key);
        }
        self.results
            .insert(id, (result, now + Duration::from_secs(ttl)));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameResolution {
    NoVerifiedId,
    Pending,
    Retrying,
    Withheld,
    Unavailable,
}

impl BridgeWorker {
    /// Resolve a Pending seat without exposing its provisional identifier.
    pub fn pending_name(&self, account: &str, frame: u64, index: usize) -> Option<NameResolution> {
        use NameResolution::*;
        let st = self.state.lock().ok()?;
        let (current, m, seats) = st.roster_view.as_ref()?;
        if *current != frame
            || !st
                .owner
                .as_ref()
                .is_some_and(|(a, r)| a == account && core_model::same_platform(r, &m.platform_id))
            || seats.get(index)?.identity != SeatIdentity::Pending
        {
            return None;
        }
        let cache = &st.privacy;
        cache.current()?;
        let Some((_, _, id)) = cache.candidates.iter().find(|(i, _, _)| *i == index) else {
            return Some(numeric::status(&st, index));
        };
        Some(
            if !cache.authorized(id) || st.denied.contains(id) || cache.revoked.contains_key(id) {
                Withheld
            } else if matches!(
                cache.failure(id, Instant::now()),
                Some(Failure::ProfileRetrying | Failure::RateLimited)
            ) {
                Retrying
            } else if cache.failure(id, Instant::now()).is_some()
                || cache.public(id).is_some() && !cache.names.contains_key(id)
            {
                Unavailable
            } else {
                Pending
            },
        )
    }

    fn retry_target(
        st: &history::State,
        account: &str,
        frame: u64,
        index: usize,
    ) -> Option<String> {
        let (current, m, seats) = st.roster_view.as_ref()?;
        let cache = &st.privacy;
        let (_, _, id) = cache.candidates.iter().find(|(i, _, _)| *i == index)?;
        (*current == frame
            && seats.get(index)?.identity == SeatIdentity::Pending
            && st
                .owner
                .as_ref()
                .is_some_and(|(a, r)| a == account && core_model::same_platform(r, &m.platform_id))
            && core_model::same_platform(&cache.current()?.c.platform_id, &m.platform_id)
            && !st.denied.contains(id)
            && !cache.revoked.contains_key(id)
            && cache.authorized(id)
            && cache.retryable.contains(id)
            && cache.failure(id, Instant::now()) == Some(Failure::ProfileUnavailable))
        .then(|| id.clone())
    }

    pub fn can_retry_pending_name(&self, account: &str, frame: u64, index: usize) -> bool {
        self.state.lock().is_ok_and(|st| {
            Self::retry_target(&st, account, frame, index).is_some()
                || numeric::retry(&st, account, frame, index).is_some()
        })
    }

    pub fn retry_pending_name(&self, account: &str, frame: u64, index: usize) -> bool {
        let Ok(mut st) = self.state.lock() else {
            return false;
        };
        if let Some(n) = numeric::retry(&st, account, frame, index) {
            numeric::retry_now(&mut st.privacy, n);
            return true;
        }
        let Some(id) = Self::retry_target(&st, account, frame, index) else {
            return false;
        };
        st.privacy.retryable.remove(&id);
        st.privacy.failures.remove(&id);
        st.privacy.demand(&id);
        true
    }

    /// Each visible row renews its timestamp in place. Keep FIFO order across frames.
    pub fn finish_privacy_frame(&self, started: Instant) {
        if let Ok(mut st) = self.state.try_lock() {
            st.prune_games();
            let cache = &mut st.privacy;
            cache
                .queue
                .retain(|(id, seen)| cache.automatic.contains_key(id) || *seen >= started);
        }
    }

    /// Read the badge without scheduling profile work from the selected tab.
    pub fn cached_profile_hidden(&self, account: &str, platform: &str, id: &str) -> bool {
        let st = self.state.lock().unwrap();
        st.owner
            .as_ref()
            .is_some_and(|(a, r)| a == account && core_model::same_platform(r, &platform))
            && st.privacy.private_badge(id)
    }
    /// Call only for visible live rows. False includes unknown and pending.
    pub fn profile_hidden(
        &self,
        account: &str,
        platform: &str,
        puuid: &str,
        riot_name: &str,
    ) -> bool {
        self.visible_profile(account, platform, puuid, riot_name, None)
    }
    /// Pass only the currently displayed SGP record, never the archive list.
    pub fn archived_profile_hidden(
        &self,
        account: &str,
        m: &MatchRecord,
        puuid: &str,
        riot_name: &str,
    ) -> bool {
        self.visible_profile(account, &m.platform_id, puuid, riot_name, Some(m))
    }
    fn visible_profile(
        &self,
        account: &str,
        platform: &str,
        id: &str,
        name: &str,
        game: Option<&MatchRecord>,
    ) -> bool {
        if id.len() > 128
            || !public_identity(id, riot_id_parts(name, "").0)
            || !public_identity(account, name)
            || sgp_base_url(platform).is_none()
        {
            return false;
        }
        let Ok(mut st) = self.state.try_lock() else {
            return false;
        };
        if !st
            .owner
            .as_ref()
            .is_some_and(|(a, r)| a == account && core_model::same_platform(r, &platform))
            || !st
                .privacy
                .current()
                .is_some_and(|c| core_model::same_platform(&c.c.platform_id, &platform))
        {
            return false;
        }
        let visible = match game {
            Some(m) => {
                m.game_id > 0
                    && m.source == "sgp"
                    && m.participants
                        .iter()
                        .any(|p| p.puuid == id && p.riot_name == name)
            }
            None => st.privacy.live_current(platform, id, name),
        };
        if visible && game.is_none() {
            st.privacy.renew(id);
        }
        if visible && !st.denied.contains(id) {
            st.privacy.demand(id);
        }
        visible && st.privacy.private_badge(id)
    }
}

#[derive(Debug, PartialEq, Copy, Clone)]
enum Outcome {
    Known(bool),
    Hidden,
    Failure(Failure),
    Denied(u16),
    Limited(Instant),
}
fn parse(id: &str, v: &Value) -> Outcome {
    profile_outcome(profile_source::disclosure(v, id))
}
fn profile_outcome(check: std::result::Result<(), profile_source::Error>) -> Outcome {
    use profile_source::Error::*;
    match check {
        Ok(()) => Outcome::Known(false),
        Err(Private) => Outcome::Known(true),
        Err(Hidden) => Outcome::Hidden,
        Err(Ambiguous) => Outcome::Failure(Failure::ProfileMismatch),
        Err(MissingPrivacy) => Outcome::Failure(Failure::Unverified),
        Err(_) => Outcome::Failure(Failure::ProfileInvalid),
    }
}
fn fetch(client: &Arc<LcuClient>, id: &str, name: &mut Option<(String, String)>,
         session: Option<&SessionCache>, prefer: bool, need_name: bool, current: impl Fn() -> bool) -> Outcome {
    let platform = &client.c.platform_id;
    let Some(session) = session.filter(|s| s.expires_at > now() && !s.sgp_token.trim().is_empty()
        && core_model::same_platform(platform, &s.platform_id) && sgp_base_url(platform).is_some()
        && roster::ordinary_id(id)) else { return fetch_local(client, id, name); };
    let regional = |name: &mut Option<(String, String)>| {
        let Ok(mut sgp) = SgpClient::new(session.clone()) else { return Outcome::Failure(Failure::ProfileUnavailable); };
        sgp.lcu = Some(client.clone());
        match sgp.summoners_by_puuids(platform, &[id.to_owned()]) {
            Ok(mut rows) if rows.len() == 1 => named_sgp_row(id, platform, rows.pop().unwrap(), name),
            Ok(_) => Outcome::Failure(Failure::ProfileUnavailable),
            Err(e) => {
                if let Some(history::RetryAt(t)) = e.downcast_ref() { return Outcome::Limited(*t); }
                if let Some(code) = history::denial(e.as_ref()) { return Outcome::Denied(code); }
                Outcome::Failure(Failure::ProfileRetrying)
            }
        }
    };
    let first = if prefer { regional(name) } else { fetch_local(client, id, name) };
    if prefer && let Outcome::Known(private) = first {
        if !need_name || name.is_some() || !current() {
            return first;
        }
        return match fetch_local(client, id, name) {
            stop @ (Outcome::Hidden | Outcome::Failure(Failure::CrossRegion | Failure::ProfileMismatch)) => {
                *name = None;
                stop
            }
            Outcome::Known(local) => Outcome::Known(private || local),
            retry @ (Outcome::Failure(Failure::ProfileRetrying) | Outcome::Limited(_))
                if name.is_none() => retry,
            denied @ Outcome::Denied(_) => {
                *name = None;
                if private { first } else { denied }
            }
            _ => first,
        };
    }
    if !prefer && first == Outcome::Failure(Failure::Unverified) && name.is_some() {
        return first;
    }
    if !matches!(first, Outcome::Failure(Failure::Unverified | Failure::ProfileRetrying
        | Failure::ProfileUnavailable | Failure::ProfileInvalid)) || !current() {
        return first;
    }
    *name = None;
    if prefer { fetch_local(client, id, name) } else { regional(name) }
}
fn fetch_local(c: &LcuClient, id: &str, name: &mut Option<(String, String)>) -> Outcome {
    let path = format!("/lol-summoner/v2/summoners/puuid/{id}");
    let data = match profile_bytes(c, &path) {
        Ok(data) => data,
        Err(err) => return err,
    };
    decode_named(id, &c.c.platform_id, &data, name)
}
fn profile_bytes(c: &LcuClient, path: &str) -> std::result::Result<Vec<u8>, Outcome> {
    let response = match c.raw_request(path, false) {
        Ok(r) if r.status().as_u16() == 429 => return Err(Outcome::Limited(history::retry_at(&r))),
        other => other.and_then(|r| Ok(r.error_for_status()?)),
    };
    let response = match response {
        Ok(r) if r.status().as_u16() == 200 && r.url().path() == path => r,
        Err(e) => {
            return Err(match history::denial(e.as_ref()) {
                Some(code) => Outcome::Denied(code),
                _ => match e.downcast_ref::<reqwest::Error>() {
                    Some(err)
                        if err.is_connect()
                            || err.is_timeout()
                            || err
                                .status()
                                .is_some_and(|s| s.is_server_error() || s.as_u16() == 408) =>
                    {
                        Outcome::Failure(Failure::ProfileRetrying)
                    }
                    _ => Outcome::Failure(Failure::ProfileUnavailable),
                },
            });
        }
        _ => return Err(Outcome::Failure(Failure::ProfileInvalid)),
    };
    let mut data = Vec::new();
    if response.take(65537).read_to_end(&mut data).is_err() {
        return Err(Outcome::Failure(Failure::ProfileRetrying));
    }
    if data.len() > 65536 {
        return Err(Outcome::Failure(Failure::ProfileInvalid));
    }
    Ok(data)
}

#[cfg(test)]
fn decode_profile(id: &str, platform: &str, data: &[u8]) -> Outcome {
    decode_named(id, platform, data, &mut None)
}
fn decode_named(
    id: &str,
    platform: &str,
    data: &[u8],
    name: &mut Option<(String, String)>,
) -> Outcome {
    match serde_json::from_slice::<profile_source::Row>(data) {
        Ok(profile_source::Row(v)) => named_row(id, platform, v, name),
        Err(_) => Outcome::Failure(Failure::ProfileInvalid),
    }
}

fn named_sgp_row(id: &str, platform: &str, v: Value, name: &mut Option<(String, String)>) -> Outcome {
    read_named_row(id, platform, v, name, |id, row| {
        profile_outcome(profile_source::sgp_summoner_disclosure(row, id))
    })
}

fn named_row(id: &str, platform: &str, v: Value, name: &mut Option<(String, String)>) -> Outcome {
    read_named_row(id, platform, v, name, parse)
}

fn read_named_row(
    id: &str,
    platform: &str,
    mut v: Value,
    name: &mut Option<(String, String)>,
    validate: impl FnOnce(&str, &Value) -> Outcome,
) -> Outcome {
    if !profile_source::local_region(&v, platform) {
        return Outcome::Failure(Failure::CrossRegion);
    }
    // Normalize numeric labels before validating the profile, as in gameflow.
    roster::normalize_numbers(&mut v);
    let result = validate(id, &v);
    if matches!(
        result,
        Outcome::Known(_) | Outcome::Failure(Failure::Unverified)
    ) && let Some((n, t)) = roster::checked_name(&v, true)
        && profile_source::visible(n)
        && v.get("visibility").is_none_or(|x| x == "VISIBLE")
        && public_identity(id, n)
    {
        *name = Some((n.into(), t.into()));
    }
    result
}

/// A newly verified name changes the UI frame, not the observed game.
/// Rebuild only the supplemented slots, without polling LCU or renewing OCR.
pub(super) fn publish_names(
    st: &mut history::State,
    session: &SessionCache,
    live: &mut MatchRecord,
    picks: &PickFeed,
) -> Option<u64> {
    let (previous, registered, seats) = st.roster_view.as_ref()?;
    if st.history_paused
        || st.privacy.candidates.is_empty()
        || live != registered
        || !st.owner.as_ref().is_some_and(|(a, r)| {
            a == &session.puuid && core_model::same_platform(r, &session.platform_id)
        })
        || st.scope.as_ref() != Some(&scope(&session.puuid, live))
        || !core_model::same_platform(&st.privacy.current()?.c.platform_id, &session.platform_id)
    {
        return None;
    }
    let previous = *previous;
    let mut next = registered.clone();
    let mut view = seats.clone();
    for (i, _, id) in &st.privacy.candidates {
        let p = next.participants.get_mut(*i)?;
        let seat = view.get_mut(*i)?;
        if !p.puuid.is_empty() {
            if p.puuid != *id || seat.identity == SeatIdentity::Hidden {
                return None;
            }
            if !st
                .privacy
                .raw_slots
                .get(*i)
                .is_some_and(|slot| slot.1 == *id)
            {
                p.puuid.clear();
            }
            p.riot_name.clear();
            p.riot_tag.clear();
            seat.identity = SeatIdentity::Pending;
        }
    }
    // New requests are already queued by the gameflow tick. Only consume
    // results here so one completion cannot schedule the other requests twice.
    st.privacy.complete(&mut next, &mut view, true);
    history_names(&mut next, &view, &st.games);
    st.privacy.roster(&next);
    st.privacy.sustain(&next, &st.denied, true);
    if next == *registered && &view == seats {
        return None;
    }
    st.scope = Some(scope(&session.puuid, &next));
    st.prune_games();
    let mut feed = picks.lock().unwrap();
    let frame = game_roster::publish(st, &next, view);
    if let Some(f) = feed.as_mut()
        && f.frame == previous
        && (f.key.0, f.key.1) == (st.connection, st.generation)
        && let Some((id, projected, token)) = &mut f.projection
        && id == &session.puuid
        && projected == live
        && Arc::ptr_eq(token, &st.pick_frame)
    {
        *projected = next.clone();
        f.frame = frame;
    }
    *live = next;
    Some(frame)
}

pub(super) fn start(state: &history::Shared) {
    let (signal, ready) = mpsc::sync_channel(1);
    // Include requests queued before startup. One token drains the entire queue.
    signal.try_send(()).unwrap();
    state.lock().unwrap().privacy.signal = Some(signal);
    let weak = Arc::downgrade(state);
    thread::spawn(move || {
        while ready.recv().is_ok() {
            let Some(state) = weak.upgrade() else { break };
            let started = Instant::now();
            let (jobs, numbers, owner, connection, generation) = {
                let mut st = state.lock().unwrap();

                let mut jobs = Vec::new();
                st.privacy
                    .fetching
                    .retain(|_, (_, token)| token.strong_count() != 0);
                while let Some((client, id)) = st.privacy.next() {
                    let issued = st.privacy.automatic.get(&id).copied();
                    let token = Arc::new(());
                    st.privacy
                        .fetching
                        .insert(id.clone(), (issued, Arc::downgrade(&token)));
                    jobs.push((client, id, issued, token));
                }
                let numbers = numeric::take(&mut st);
                (
                    jobs,
                    numbers,
                    st.owner.clone(),
                    st.connection,
                    st.generation,
                )
            };
            for number in numbers {
                let state = state.clone();
                thread::spawn(move || number.run(&state));
            }
            for (client, id, issued, token) in jobs {
                let owner = owner.clone();
                let state = state.clone();
                thread::spawn(move || {
                    let _flight = token;
                    if !owner
                        .as_ref()
                        .is_some_and(|(a, r)| !a.is_empty() && core_model::same_platform(r, &client.c.platform_id))
                    {
                        return;
                    }
                    let current = |st: &history::State| {
                        st.generation == generation && st.connection == connection
                            && st.owner == owner && !st.denied.contains(&id)
                            && st.privacy.automatic.get(&id).copied() == issued
                            && st.privacy.current().is_some_and(|c| Arc::ptr_eq(c, &client))
                    };
                    let (session, prefer, need_name) = {
                        let st = state.lock().unwrap();
                        if !current(&st) { return; }
                        let session = st.privacy.profile_session.as_ref()
                            .or_else(|| st.pipeline.as_ref().map(|v| &v.0))
                            .filter(|s| owner.as_ref().is_some_and(|(o,_)| s.puuid == *o)).cloned();
                        let need_name = st.privacy.candidates.iter().any(|(_, _, uid)| uid == &id)
                            && !st.privacy.names.contains_key(&id);
                        (session, st.prefer_sgp, need_name)
                    };
                    let mut name = None;
                    let result = fetch(&client, &id, &mut name, session.as_ref(), prefer, need_name,
                        || current(&state.lock().unwrap()));
                    let mut st = state.lock().unwrap();
                    if st.generation != generation
                        || st.privacy.automatic.get(&id).copied() != issued
                        || st.connection != connection
                        || st.owner != owner
                    {
                        return;
                    }
                    if !st
                        .privacy
                        .current()
                        .is_some_and(|c| Arc::ptr_eq(c, &client))
                    {
                        return;
                    }
                    if let Outcome::Denied(code) = result {
                        st.deny(&id, code, 0);
                    }
                    if !matches!(result, Outcome::Known(false) | Outcome::Failure(_))
                        || !st.privacy.revoked_since(&id, started)
                    {
                        let public = (name.is_some() || matches!(result, Outcome::Known(_)))
                            && st.privacy.automatic.contains_key(&id);
                        st.privacy.finish_named(&client, id, result, name);
                        if public
                            && !st.profile_pending
                            && let Some(tx) = st.profile_tx.upgrade()
                        {
                            st.profile_pending = true;
                            drop(st);
                            let _ = tx.send((generation, Command::ProfileReady));
                            notify_live(&state);
                        } else if !public {
                            drop(st);
                            notify_live(&state);
                        }
                    }
                });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ledge_fetch(extra: Value, need_name: bool, local: Option<Value>) -> Result<(Outcome, Option<(String, String)>)> {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let client = Arc::new(LcuClient::new(config(&port.to_string(), "fixture", "HN1").unwrap())?);
        let session = SessionCache { puuid: "owner".into(), platform_id: "HN1".into(),
            sgp_token: "fixture".into(), expires_at: now()+60000, updated_at: now() };
        let mut row = json!({"id":123,"puuid":"withdraw-0","accountId":123,"name":"","internalName":"",
            "profileIconId":5432,"level":512,"lastGameDate":1735800000000i64,
            "nameChangeFlag":false,"unnamed":true,"privacy":"PUBLIC"});
        row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let server = thread::spawn(move || {
            for (i, body) in std::iter::once(json!([row])).chain(local).enumerate() {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0;4096];
                let n = socket.read(&mut buf).unwrap();
                let path = if i == 0 { "POST /summoner-ledge/" } else { "GET /lol-summoner/v2/summoners/puuid/withdraw-0 " };
                assert!(String::from_utf8_lossy(&buf[..n]).starts_with(path));
                let body = body.to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
            listener
        });
        let mut name = None;
        let result = fetch(&client, "withdraw-0", &mut name, Some(&session), true, need_name, || true);
        let listener = server.join().unwrap();
        listener.set_nonblocking(true)?;
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        Ok((result, name))
    }

    #[test]
    fn beta4_ledge_badges_and_names() -> Result<()> {
        for private in [false, true] {
            let flags = json!({"privacy":if private {"PRIVATE"} else {"PUBLIC"}});
            assert_eq!(ledge_fetch(flags.clone(), false, None)?, (Outcome::Known(private), None));
            for local in ["PUBLIC", "PRIVATE", ""] {
                let mut row = json!({"puuid":"withdraw-0","gameName":"New User","tagLine":"00X"});
                if !local.is_empty() { row["privacy"] = local.into(); }
                assert_eq!(ledge_fetch(flags.clone(), true, Some(row))?,
                    (Outcome::Known(private || local == "PRIVATE"), Some(("New User".into(), "00X".into()))));
            }
        }
        Ok(())
    }

    #[test]
    fn beta4_ledge_identity_stops() -> Result<()> {
        for flags in [json!({"name":"***"}), json!({"isAnonymous":true}), json!({"visibility":"HIDDEN"}),
            json!({"unnamed":"true"}), json!({"unnamed":1}), json!({"tagLine":"XX"}), json!({"riotId":"Partial"})] {
            assert_eq!(ledge_fetch(flags, true, None)?, (Outcome::Hidden, None));
        }
        let hidden = json!({"puuid":"withdraw-0","isHidden":true,"privacy":"PUBLIC"});
        assert_eq!(ledge_fetch(json!({}), true, Some(hidden))?, (Outcome::Hidden, None));
        Ok(())
    }

    #[test]
    fn sgp_live_name_fallback_and_denial() -> Result<()> {
        use std::io::Write;
        for status in [200, 204, 503, 403, 429] {
            let listener=std::net::TcpListener::bind("127.0.0.1:0")?;
            let port=listener.local_addr()?.port();
            let c=Arc::new(LcuClient::new(config(&port.to_string(),"fixture","HN1").unwrap())?);
            let s=SessionCache{puuid:"owner".into(),platform_id:"HN1".into(),sgp_token:"fixture".into(),expires_at:now()+60000,updated_at:now()};
            let fallback = matches!(status,204|503);
            let server=thread::spawn(move||{
                for local in [false,true].into_iter().take(if fallback {2}else{1}) {
                    let (mut socket,_) = listener.accept().unwrap();
                    let mut buf=[0;4096];
                    let n=socket.read(&mut buf).unwrap();
                    let req=String::from_utf8_lossy(&buf[..n]);
                    let mut p=json!({"puuid":"withdraw-0","gameName":if local {"Local"}else{"Regional"},"tagLine":"AB","privacy":"PUBLIC"});
                    let body=if local {
                        assert!(req.starts_with("GET /lol-summoner/v2/summoners/puuid/withdraw-0 "));
                        p.to_string()
                    } else {
                        assert!(req.starts_with("POST /summoner-ledge/v1/regions/HN1/summoners/puuids "));
                        if status==204 { p.as_object_mut().unwrap().remove("privacy"); }
                        json!([p]).to_string()
                    };
                    let code=if local || status==204 {200}else{status};
                    write!(socket,"HTTP/1.1 {code} Reply\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                }
            });
            let mut name=None;
            let result=fetch(&c,"withdraw-0",&mut name,Some(&s),true,true,||true);
            match status {
                429=>assert!(matches!(result,Outcome::Limited(_))),
                403=>assert_eq!(result,Outcome::Denied(403)),
                _=>{assert_eq!(result,Outcome::Known(false));assert_eq!(name.unwrap().0,if fallback {"Local"}else{"Regional"});}
            }
            server.join().unwrap();
        }
        Ok(())
    }
    #[test]
    fn profile_demand_joins_only_the_same_roster_lease() {
        let mut cache = Cache::default();
        let token = Arc::new(());
        cache.fetching.insert("p".into(), (None, Arc::downgrade(&token)));
        cache.demand("p");
        assert!(cache.queue.is_empty());
        cache.automatic.insert("p".into(), Instant::now());
        cache.demand("p");
        assert_eq!(cache.queue.len(), 1);
        cache.queue.clear();
        cache.automatic.clear();
        drop(token);
        cache.demand("p");
        assert_eq!(cache.queue.len(), 1);
    }

    #[test]
    fn public_numeric_labels_and_absent_identifier_aliases() {
        for label in [
            json!({"gameName":1234, "tagLine":5678}),
            json!({"gameName":"1234", "tagLine":"5678", "playerPuuid":null}),
            json!({"gameName":"1234", "tagLine":"5678", "summonerPuuid":""}),
            json!({"gameName":"1234", "tagLine":"5678", "obfuscatedPuuid":"00000000-0000-0000-0000-000000000000"}),
        ] {
            let mut row = json!({"puuid":"lab","privacy":"PUBLIC","platformId":"HN1"});
            row.as_object_mut()
                .unwrap()
                .extend(label.as_object().unwrap().clone());
            let check = |value: &Value| {
                let mut name = None;
                let result =
                    decode_named("lab", "HN1", &serde_json::to_vec(value).unwrap(), &mut name);
                (result, name)
            };
            assert_eq!(
                check(&row),
                (Outcome::Known(false), Some(("1234".into(), "5678".into()))),
                "{label}"
            );
            for (key, conflict) in [
                ("puuid", json!("other")),
                ("isHidden", json!(true)),
                ("platformId", json!("HN2")),
                ("obfuscatedPuuid", json!("non-empty")),
                ("playerPuuid", json!("other")),
                ("summonerPuuid", json!(false)),
                ("gameName", json!(0)),
            ] {
                let mut bad = row.clone();
                bad[key] = conflict;
                let (status, name) = check(&bad);

                assert!(
                    status != Outcome::Known(false) && name.is_none(),
                    "{key} {status:?}"
                );
            }
        }
    }

    #[test]
    fn incomplete_and_conflicting_disclosures() {
        let (_, c, _) = fixture();
        let me = json!({"puuid":"local","gameName":"Local"});
        let g = json!({"phase":"InProgress","gameData":{"gameId":7,"teamOne":[{"puuid":"local"},{"puuid":"first"},{"puuid":"second"},{"puuid":"third"}]}});
        for bad in [
            json!({"puuid":"first","gameName":"One"}),
            json!({"puuid":"first","privacy":"PRIVATE","gameName":"One"}),
            json!({"puuid":"first","privacy":"PUBLIC","gameName":"匿名"}),
            json!({"puuid":"first","privacy":"PUBLIC","riotId":"Two#ABC"}),
            json!({"puuid":"first","privacy":"PUBLIC","gameName":"One","region":"EUW1"}),
            json!({"puuid":"wrong","privacy":"PUBLIC","gameName":"One"}),
            json!({"puuid":"first","privacy":"PUBLIC","riotId":"One#ABC","riotIdGameName":"Other"}),
        ] {
            let (mut m, mut seats) = roster::parse_live("HN1", &g, false, Some(&me));
            let mut cache = Cache::default();
            cache.bind(&c);
            cache.candidates = roster::candidates(&g, &m, &seats, &me);
            let client = cache.current().unwrap().clone();
            for row in [
                bad.clone(),
                json!({"puuid":"second","gameName":"Two","tagLine":"ABC","privacy":"PUBLIC"}),
                json!({"puuid":"third","summonerName":"Three","privacy":"PUBLIC"}),
            ] {
                let id = if row["puuid"] == "wrong" {
                    "first"
                } else {
                    row["puuid"].as_str().unwrap()
                };
                let mut name = None;
                let result = decode_named(id, "HN1", &serde_json::to_vec(&row).unwrap(), &mut name);
                cache.finish_named(&client, id.into(), result, name);
            }
            cache.complete(&mut m, &mut seats, false);
            let usable = !bad["riotId"].is_null()
                || (bad["gameName"] == "One" && bad["puuid"] == "first" && bad["region"].is_null());
            assert_eq!(seats[1].identity == SeatIdentity::Public, usable, "{bad}");
            assert_eq!(m.participants[2].puuid, "second");
            assert_eq!(m.participants[3].puuid, "third");
        }
    }

    #[test]
    fn public_missing_names_to_cards_and_jobs() -> Result<()> {
        let (worker, c, _) = fixture();
        let me = json!({"puuid":"sample-a","gameName":"Orchid"});
        let mut g = json!({"gameData":{"gameId":7,"queueId":2400,"teamOne":[],"teamTwo":[]}});
        for i in 0..10 {
            g["gameData"][if i<5{"teamOne"}else{"teamTwo"}].as_array_mut().unwrap().push(json!({"puuid":format!("sample-{}",(97+i as u8) as char),"championId":i+1,"nameVisibilityType":"VISIBLE"}));
        }
        let parse = |v: &Value| roster::parse_live("HN1", v, false, Some(&me));
        let ids = |v: &Value| {
            let (m, seats) = parse(v);
            roster::candidates(v, &m, &seats, &me)
        };
        for (k, v) in [
            ("nameVisibilityType", json!("HIDDEN")),
            ("privacy", json!("PRIVATE")),
            ("puuid", Value::Null),
            ("platformId", json!("EUW1")),
            ("playerPuuid", json!("conflict")),
            ("anonymous", json!(true)),
        ] {
            let mut x = g.clone();
            x["gameData"]["teamTwo"][0][k] = v;
            assert_eq!(ids(&x).len(), if k == "privacy" { 9 } else { 8 }, "{k}");
        }
        let mut x = g.clone();
        for side in ["teamOne", "teamTwo"] {
            for row in x["gameData"][side].as_array_mut().unwrap() {
                row.as_object_mut().unwrap().remove("nameVisibilityType");
            }
        }
        assert_eq!(ids(&x).len(), 9);
        g = x;
        let mut x = g.clone();
        x["gameData"]["teamTwo"][0]["puuid"] = json!("sample-b");
        assert_eq!(ids(&x).len(), 7);
        for row in x["gameData"]["teamTwo"].as_array_mut().unwrap() {
            *row = json!({"championId":10});
        }
        assert_eq!(ids(&x).len(), 4);
        assert_eq!(scope("sample-a", &parse(&g).0).3.len(), 10);
        g["phase"] = json!("InProgress");
        g["gameData"]["teamOne"][0]["puuid"] = json!("sample-f");
        g["gameData"]["teamTwo"][0]["puuid"] = json!("sample-a");
        let (mut m, mut seats) = parse(&g);
        assert!(seats[5].is_self);
        assert_eq!(m.participants[5].team_id, 200);
        assert_eq!(scope("sample-a", &m).3.len(), 10);
        let mut st = worker.state.lock().unwrap();
        st.owner = Some(("sample-a".into(), "HN1".into()));
        drop(st);
        let session = SessionCache {
            puuid: "sample-a".into(),
            platform_id: "HN1".into(),
            sgp_token: "synthetic".into(),
            updated_at: now(),
            expires_at: now() + 60000,
        };
        let mut cfg = AutomationConfig::load(&Storage::open(":memory:")?)?;
        let active = Arc::new(true.into());
        let tick = |enabled| {
            let at = Instant::now();
            let binding = local_pick("InProgress", &g, &me, "HN1");
            live_tick(
                &worker.state,
                &c,
                &session,
                &g,
                &me,
                "InProgress",
                enabled,
                &worker.commands.picks,
                &active,
                at,
                binding,
            )
        };
        let (on, _, _, old, _) = tick(true);
        assert_eq!(worker.state.lock().unwrap().privacy.queue.len(), 10);
        let (off, gen_off, conn_off, off_frame, _) = tick(false);
        assert!(worker.live_snapshot("sample-a", &on, old).is_none());
        assert!(worker.state.lock().unwrap().privacy.queue.is_empty());
        assert!(worker.state.lock().unwrap().privacy.candidates.is_empty());
        assert!(
            live_jobs(
                &worker.state,
                &cfg,
                &session,
                &off,
                &active,
                gen_off,
                conn_off
            )
            .is_empty()
        );
        assert_eq!(
            worker
                .pick_lease("sample-a", &off, off_frame)
                .unwrap()
                .hero(),
            6
        );
        assert!(
            worker
                .live_snapshot("sample-a", &off, off_frame)
                .unwrap()
                .game_players
                .is_empty()
        );
        let (raw, generation, connection, first, _) = tick(true);
        assert!(worker.live_snapshot("sample-a", &off, off_frame).is_none());
        assert_eq!(
            worker.pick_lease("sample-a", &raw, first).unwrap().hero(),
            6
        );
        assert_eq!(worker.state.lock().unwrap().privacy.queue.len(), 10);
        let denied = Default::default();
        assert_eq!(
            worker.pending_name("sample-a", first, 1),
            Some(NameResolution::Pending)
        );
        assert_eq!(worker.pending_name("other", first, 1), None);
        {
            let mut st = worker.state.lock().unwrap();
            let cache = &mut st.privacy;
            let client = cache.current().unwrap().clone();
            for _ in 0..3 {
                cache.finish(
                    &client,
                    "sample-b".into(),
                    Outcome::Failure(Failure::ProfileRetrying),
                );
            }
        }
        assert!(worker.can_retry_pending_name("sample-a", first, 1));
        assert!(!worker.retry_pending_name("other", first, 1));
        assert!(!worker.retry_pending_name("sample-a", first + 1, 1));
        assert!(worker.retry_pending_name("sample-a", first, 1));
        assert!(!worker.retry_pending_name("sample-a", first, 1));
        let mut st = worker.state.lock().unwrap();
        let cache = &mut st.privacy;
        while let Some((client, id)) = cache.next() {
            let bytes = serde_json::to_vec(
                &json!({"puuid":id,"gameName":"12345","tagLine":id,"privacy":"PUBLIC"}),
            )?;
            let mut name = None;
            let result = decode_named(&id, "HN1", &bytes, &mut name);
            cache.finish_named(&client, id, result, name);
            cache.complete(&mut m, &mut seats, false);
            assert_eq!(
                seats.iter().filter(|s|s.identity==SeatIdentity::Public).count()
                    + cache
                        .queue
                        .iter()
                        .filter(|id| id.0.as_str() != "sample-a")
                        .count(),
                10
            );
        }
        cache.roster(&m);
        cache.sustain(&m, &denied, false);
        st.scope = Some(scope("sample-a", &m));
        let frame = st.publish_roster(&m, seats);
        drop(st);
        worker.finish_privacy_frame(Instant::now());
        let snapshot = worker.live_snapshot("sample-a", &m, frame).unwrap();
        assert_eq!(
            snapshot
                .seats
                .iter()
                .filter(|s| s.identity == SeatIdentity::Public)
                .count(),
            10
        );
        let jobs = |cfg: &AutomationConfig| {
            live_jobs(
                &worker.state,
                cfg,
                &session,
                &m,
                &active,
                generation,
                connection,
            )
        };
        assert!(jobs(&cfg).is_empty());
        cfg.history = true;
        let batch = jobs(&cfg);
        assert_eq!(batch.len(), 10);
        let mut db = Storage::open(":memory:")?;
        cfg.archive = false;
        cfg.save(&db)?;
        db.save_session_cache(&session)?;
        use std::io::Write;
        for job in batch {
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            SUMMARY_PORT.set(listener.local_addr()?.port());
            let id = job.player.clone();
            let server = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0; 2048];
                let n = socket.read(&mut buf).unwrap();
                assert!(
                    String::from_utf8_lossy(&buf[..n]).contains(&format!("/player/{id}/SUMMARY"))
                );
                let body=json!({"games":[{"gameId":55,"queueId":2400,"participants":[{"puuid":id,"riotIdGameName":"Synthetic","kills":7,"deaths":2,"assists":11,"win":true}]}]}).to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            });
            job.run(&mut db, &worker.state, &mpsc::channel().0).unwrap();
            server.join().unwrap();
        }
        SUMMARY_PORT.set(0);
        for _ in 0..3 {
            let (again, gen_id, conn, next, reset) = tick(true);
            assert!(!reset);
            assert_eq!((gen_id, conn, next), (generation, connection, frame));
            assert_eq!(again, m);
            let snap = worker.live_snapshot("sample-a", &again, next).unwrap();
            assert_eq!(snap.games.len(), 1);
            assert_eq!(jobs(&cfg).len(), 10);
            assert!(
                worker
                    .pick_lease("sample-a", &again, next)
                    .unwrap()
                    .current()
            );
        }
        {
            let st = worker.state.lock().unwrap();
            let (game, stats) = st.games[0].as_ref();
            assert_eq!(game.participants.len(), 10);
            assert_eq!(stats.len(), 10);
            for row in stats.values() {
                assert_eq!((row["kills"], row["deaths"], row["assists"]), (7., 2., 11.));
            }
        }
        worker
            .state
            .lock()
            .unwrap()
            .privacy
            .visible_live
            .get_mut("sample-b")
            .unwrap()
            .1 -= VISIBLE;
        assert_eq!(jobs(&cfg).len(), 10);
        let mut st = worker.state.lock().unwrap();
        let stale = st.privacy.current().unwrap().clone();
        st.privacy
            .finish_named(&stale, "sample-b".into(), Outcome::Known(true), None);
        drop(st);
        assert_eq!(jobs(&cfg).len(), 10);
        let mut st = worker.state.lock().unwrap();
        st.reset();
        st.privacy.bind(&c);
        st.privacy.candidates = ids(&g);
        st.privacy.finish_named(
            &stale,
            "sample-b".into(),
            Outcome::Known(false),
            Some(("stale".into(), "".into())),
        );
        assert!(st.privacy.names.is_empty());
        drop(st);
        assert!(jobs(&cfg).is_empty());
        Ok(())
    }

    #[cfg(not(windows))]
    mod withdrawal {
        include!("withdrawal.rs");
    }

    pub(super) fn fixture() -> (BridgeWorker, LcuClient, MatchRecord) {
        let w = BridgeWorker {
            commands: CommandSender::channel().0,
            state: Default::default(),
            control: Arc::new(std::sync::Mutex::new(Control::new(None))),
            events: mpsc::channel().1,
        };
        let c = LcuClient::new(config("1", "fixture", "HN1").unwrap()).unwrap();
        let m = parse_sgp_match_json(
            "HN1",
            br#"{"gameId":42,"participants":[{"puuid":"p","riotIdGameName":"Player"}]}"#,
        )
        .unwrap();
        (w, c, m)
    }
    #[test]
    fn live_notifications_are_coalesced_and_rearmed_outside_lock() {
        let (w, _, _) = fixture();
        let (tx, rx) = mpsc::channel();
        for i in 0..2 {
            let weak = Arc::downgrade(&w.state);
            let tx = tx.clone();
            w.on_live_ready(move || {
                assert!(weak.upgrade().unwrap().try_lock().is_ok());
                tx.send(i).unwrap();
            });
            notify_live(&w.state);
            notify_live(&w.state);
            assert_eq!(rx.try_iter().collect::<Vec<_>>(), [i]);
        }
    }

    #[test]
    fn profile_queue_signals_after_invalidation_without_polling() {
        let (mut cache, (tx, rx)) = (Cache::default(), mpsc::sync_channel(1));
        cache.signal = Some(tx);
        cache.invalidate();
        cache.demand("one");
        cache.demand("two");
        assert_eq!(rx.try_iter().count(), 1);
        assert_eq!(cache.queue.len(), 2);
    }

    #[test]
    fn hidden_profile_withdraws_complete_live_seat_in_same_frame() {
        let (w, c, m) = fixture();
        let mut st = w.state.lock().unwrap();
        st.owner = Some(("owner".into(), m.platform_id.clone()));
        st.scope = Some(scope("owner", &m));
        st.privacy.bind(&c);
        let client = st.privacy.current().unwrap().clone();
        let frame = st.publish_roster(
            &m,
            vec![LiveSeat {
                identity: SeatIdentity::Public,
                is_self: false,
            }],
        );
        drop(st);
        let seat = || {
            w.live_snapshot("owner", &m, frame).unwrap().seats[0]
                .identity
                .clone()
        };
        assert_eq!(seat(), SeatIdentity::Public);
        w.state.lock().unwrap().privacy.hide(&client, "p");
        assert_eq!(seat(), SeatIdentity::Hidden);
    }
    #[test]
    fn live_summary_drops_late_responses() -> Result<()> {
        use std::io::Write;
        for change in ["disable", "switch", "revoke", "leave", "account"] {
            let (w, c, m) = fixture();
            let mut db = Storage::open(":memory:")?;
            let cfg = AutomationConfig {
                history: true,
                archive: true,
                ..Default::default()
            };
            cfg.save(&db)?;
            let session = SessionCache {
                puuid: "me".into(),
                platform_id: "HN1".into(),
                sgp_token: "synthetic".into(),
                expires_at: now() + 60000,
                updated_at: now(),
            };
            db.save_session_cache(&session)?;
            {
                let mut st = w.state.lock().unwrap();
                st.owner = Some(("me".into(), "HN1".into()));
                st.scope = Some(scope("me", &m));
                st.privacy.bind(&c);
                st.privacy.roster(&m);
                st.privacy.seed_public("p");
            }
            w.profile_hidden("me", "HN1", "p", "Player");
            let active = Arc::new(true.into());
            let job = live_jobs(&w.state, &cfg, &session, &m, &active, 0, 0)
                .pop()
                .unwrap();
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            SUMMARY_PORT.set(listener.local_addr()?.port());
            let state = w.state.clone();
            let server = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                assert!(socket.read(&mut [0; 2048]).unwrap() > 0);
                {
                    let mut st = state.lock().unwrap();
                    match change {
                        "disable" => active.store(false, Ordering::Release),
                        "switch" => st.reset(),
                        "account" => st.owner = Some(("other".into(), "HN1".into())),
                        "revoke" => {
                            let client = st.privacy.current().unwrap().clone();
                            st.privacy.hide(&client, "p");
                        }
                        _ => {
                            st.privacy.visible_live.clear();
                            st.privacy.renew("p");
                        }
                    }
                }
                let body=json!({"games":[{"gameId":5,"participants":[{"puuid":"p","riotIdGameName":"Player"}]}]}).to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            });
            job.run(&mut db, &w.state, &mpsc::channel().0).unwrap();
            server.join().unwrap();
            SUMMARY_PORT.set(0);
            assert!(w.state.lock().unwrap().games.is_empty(), "{change}");
            assert!(db.list_matches()?.is_empty());
        }
        Ok(())
    }

    #[test]
    fn automatic_both_teams_visible_only() -> Result<()> {
        use std::io::Write;
        let (w, _rx) = older::tests::fixture();
        let (_, client, _) = fixture();
        let game = parse_sgp_match_json(
            "HN1",
            br#"{"gameId":42,"participants":[
            {"puuid":"ally","riotIdGameName":"Ally","teamId":100},
            {"puuid":"enemy","riotIdGameName":"Enemy","teamId":200},
            {"puuid":"third","riotIdGameName":"Third","teamId":200},
            {"puuid":"private","riotIdGameName":"Private","teamId":200},
            {"puuid":"unknown","teamId":200}]}"#,
        )?;
        let mut db = Storage::open(":memory:")?;
        let mut cfg = AutomationConfig::load(&db)?;
        assert!(!cfg.history);
        cfg.save(&db)?;
        let session = SessionCache {
            puuid: "me".into(),
            platform_id: "HN1".into(),
            sgp_token: "synthetic".into(),
            expires_at: now() + 60000,
            updated_at: now(),
        };
        let active = Arc::new(true.into());
        let jobs =
            |cfg: &AutomationConfig| live_jobs(&w.state, cfg, &session, &game, &active, 0, 0);
        {
            let mut st = w.state.lock().unwrap();
            st.scope = Some(scope("me", &game));
            st.privacy.bind(&client);
            st.privacy.roster(&game);
            let c = st.privacy.current().unwrap().clone();
            for p in &game.participants {
                if p.puuid == "enemy" {
                    continue;
                }
                st.privacy
                    .finish(&c, p.puuid.clone(), Outcome::Known(p.puuid == "private"));
            }
        }
        for p in &game.participants {
            w.profile_hidden("me", "HN1", &p.puuid, &p.riot_name);
        }
        assert!(jobs(&AutomationConfig::load(&db)?).is_empty());
        cfg.history = true;
        cfg.save(&db)?;
        let eligible = jobs(&cfg);
        assert_eq!(eligible.len(), 3);
        assert_eq!(eligible[1].player, "enemy");
        assert_eq!(eligible[0].player, "ally");
        {
            let mut st = w.state.lock().unwrap();
            let c = st.privacy.current().unwrap().clone();
            st.privacy.finish(&c, "enemy".into(), Outcome::Known(false));
        }
        let pending = jobs(&cfg);
        db.save_session_cache(&session)?;
        assert_eq!(pending.len(), 3);
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        SUMMARY_PORT.set(listener.local_addr()?.port());
        let server = thread::spawn(move || {
            for (n, id) in [(1, "ally"), (2, "enemy"), (1, "third")] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0; 2048];
                let len = socket.read(&mut buf).unwrap();
                assert!(
                    std::str::from_utf8(&buf[..len])
                        .unwrap()
                        .contains(&format!("/{id}/SUMMARY?startIndex=0&count=50"))
                );
                let body = json!({"games":[{"gameId":n,"participants":[{"puuid":id,"riotIdGameName":id},{"puuid":"stranger","riotIdGameName":"Other"}]}]}).to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let tx = mpsc::channel().0;
        for job in &pending {
            if job.player == "enemy" {
                {
                    let mut st = w.state.lock().unwrap();
                    let c = st.privacy.current().unwrap().clone();
                    st.privacy
                        .finish(&c, "enemy".into(), Outcome::Limited(Instant::now() + LEASE));
                }
                let frame = Instant::now();
                for p in &game.participants {
                    w.profile_hidden("me", "HN1", &p.puuid, &p.riot_name);
                }
                w.finish_privacy_frame(frame);
                assert_eq!(jobs(&cfg).len(), 3);
                assert_eq!(w.temporary_matches().len(), 1);
                assert_eq!(jobs(&cfg)[0].lease, pending[0].lease);
            }
            job.run(&mut db, &w.state, &tx).unwrap();
        }
        server.join().unwrap();
        SUMMARY_PORT.set(0);
        assert_eq!(w.temporary_matches().len(), 2);
        assert!(db.list_matches()?.is_empty());
        {
            let mut st = w.state.lock().unwrap();
            let c = st.privacy.current().unwrap().clone();
            st.privacy.finish(&c, "enemy".into(), Outcome::Known(true));
        }
        let all = w.temporary_matches();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|m| m.participants.len() == 2));
        {
            let mut st = w.state.lock().unwrap();
            st.deny("enemy", 403, session.expires_at);
            st.deny("third", 401, session.expires_at);
        }
        let remaining = w.temporary_matches();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].participants[0].puuid, "ally");
        w.finish_privacy_frame(Instant::now());
        assert_eq!(jobs(&cfg)[0].lease, pending[0].lease);
        assert_eq!(w.temporary_matches().len(), 1);
        cfg.history = false;
        cfg.save(&db)?;
        assert!(!AutomationConfig::load(&db)?.history);
        pending[0].run(&mut db, &w.state, &tx).unwrap();
        w.state.lock().unwrap().reset();
        assert!(w.temporary_matches().is_empty());
        Ok(())
    }

    #[test]
    fn summary_public_enemy_and_archived_only() -> Result<()> {
        use std::io::Write;
        for live in [true, false] {
            let (w, rx) = older::tests::fixture();
            let (_, client, game) = fixture();
            {
                let mut st = w.state.lock().unwrap();
                if !live {
                    st.scope = None;
                }
                st.privacy.bind(&client);
                let c = st.privacy.current().unwrap().clone();
                for outcome in [
                    Outcome::Failure(Failure::Unverified),
                    Outcome::Known(true),
                    Outcome::Known(false),
                ] {
                    if outcome == Outcome::Known(false) {
                        st.privacy.results.get_mut("p").unwrap().1 = Instant::now();
                    }
                    st.privacy.finish(&c, "p".into(), outcome);
                    if st.privacy.public("p") != Some(true) {
                        drop(st);
                        assert!(w.visible_history("me", &game, "p").is_ok());
                        st = w.state.lock().unwrap();
                    }
                }
            }
            let mut cursor = w.selected_history("me", &game, "p").unwrap();
            let mut db = Storage::open(":memory:")?;
            AutomationConfig {
                history: false,
                archive: true,
                ..Default::default()
            }
            .save(&db)?;
            db.save_session_cache(&SessionCache {
                platform_id: "HN1".into(),
                puuid: "me".into(),
                sgp_token: "synthetic".into(),
                expires_at: now() + 60000,
                updated_at: now(),
            })?;
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            SUMMARY_PORT.set(listener.local_addr()?.port());
            let server = thread::spawn(move || {
                for (offset, size, ids) in [
                    (0, 50, 1..21),
                    (0, 20, 1..21),
                    (20, 20, 20..40),
                    (40, 20, 40..41),
                    (41, 20, 41..43),
                ] {
                    let (mut socket, _) = listener.accept().unwrap();
                    let mut buf = [0; 2048];
                    let n = socket.read(&mut buf).unwrap();
                    assert!(std::str::from_utf8(&buf[..n]).unwrap().starts_with(&format!("GET /match-history-query/v1/products/lol/player/p/SUMMARY?startIndex={offset}&count={size} ")));
                    let games:Vec<_>=ids.map(|id|json!({"json":{"gameId":id,"platformId":"HN1","participants":[{"puuid":"p","riotIdGameName":"Player","teamId":200}]}})).collect();
                    let body = json!({"totalCount":43,"games":games}).to_string();
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                }
            });
            let mut auto = w.visible_history("me", &game, "p").unwrap();
            for enabled in [false, true] {
                AutomationConfig {
                    history: enabled,
                    archive: true,
                    ..Default::default()
                }
                .save(&db)?;
                auto.request(0).unwrap();
                let older::Work::Page(req) = rx.recv().unwrap() else {
                    panic!()
                };
                req.run(&mut db, &w.state);
                let result = auto.poll().unwrap().1;
                if enabled {
                    let page = result.unwrap();
                    assert_eq!(page.records.len(), 20);
                    assert!(!page.archived);
                    assert!(!page.end);
                } else {
                    assert_eq!(result.err(), Some(Failure::Forbidden));
                }
            }
            AutomationConfig {
                history: false,
                archive: true,
                ..Default::default()
            }
            .save(&db)?;
            for count in [20, 19, 1, 2] {
                cursor.request(1).unwrap();
                let older::Work::Page(req) = rx.recv().unwrap() else {
                    panic!()
                };
                req.run(&mut db, &w.state);
                let page = cursor.poll().unwrap().1.unwrap();
                assert_eq!(page.records.len(), count);
                assert_eq!(page.end, count == 2);
                if count == 20 {
                    let mut st = w.state.lock().unwrap();
                    let c = st.privacy.current().unwrap().clone();
                    st.privacy
                        .finish(&c, "other".into(), Outcome::Limited(Instant::now() + LEASE));
                    st.summary_retry = Some(Instant::now()+LEASE);
                    drop(st);
                    assert!(auto.valid() && cursor.valid());
                    assert_eq!(cursor.request(2), Err(Failure::RateLimited));
                    assert!(rx.try_recv().is_err());
                    w.state.lock().unwrap().summary_retry = None;
                }
                assert!(!page.archived);
            }
            server.join().unwrap();
            SUMMARY_PORT.set(0);
            assert!(db.list_matches()?.is_empty());
            w.state.lock().unwrap().reset();
            assert!(!cursor.valid());
        }
        Ok(())
    }
    #[test]
    fn live_requires_both_leases() {
        let (_, c, m) = fixture();
        let mut cache = Cache::default();
        cache.bind(&c);
        cache.roster(&m);
        assert!(cache.live_current("HN1", "p", "Player"));
        assert!(!cache.live_current("HN2", "p", "Player"));
        assert!(!cache.live_current("HN1", "p", "Other"));
        cache.live.as_mut().unwrap().1 -= LEASE;
        assert!(!cache.live_current("HN1", "p", "Player"));
        cache.roster(&m);
        cache.client.as_mut().unwrap().1 -= LEASE;
        assert!(!cache.live_current("HN1", "p", "Player"));
    }

    #[test]
    fn switch_view_then_leave() {
        let (w, c, _) = fixture();
        {
            let mut st = w.state.lock().unwrap();
            st.privacy.bind(&c);
            st.privacy.demand("a");
            st.privacy.demand("b");
            for (_, seen) in &mut st.privacy.queue {
                *seen -= Duration::from_millis(1);
            }
        }
        let start = Instant::now();
        {
            let mut st = w.state.lock().unwrap();
            st.privacy.demand("c");
            st.privacy.demand("b");
        }
        w.finish_privacy_frame(start);
        {
            let mut st = w.state.lock().unwrap();
            assert_eq!(st.privacy.next().unwrap().1, "b");
            assert_eq!(st.privacy.queue.len(), 1);
            assert_eq!(st.privacy.queue[0].0, "c");
            st.privacy.queue[0].1 -= Duration::from_millis(1);
        }
        w.finish_privacy_frame(Instant::now());
        assert!(w.state.lock().unwrap().privacy.next().is_none());
    }

    #[test]
    fn live_and_archive() {
        let (w, c, mut m) = fixture();
        let live = || w.profile_hidden("me", "HN1", "p", "Player");
        let archive = |m: &MatchRecord| w.archived_profile_hidden("me", m, "p", "Player");
        assert!(!live() && !archive(&m));
        {
            let mut st = w.state.lock().unwrap();
            st.owner = Some(("me".into(), "HN1".into()));
            st.privacy.bind(&c);
        }
        assert!(!live());
        for (a, r, p, n) in [
            ("other", "HN1", "p", "Player"),
            ("me", "HN2", "p", "Player"),
            ("me", "HN1", "q", "Player"),
            ("me", "HN1", "p", "匿名#001"),
        ] {
            assert!(!w.profile_hidden(a, r, p, n));
            let mut other = m.clone();
            other.platform_id = r.into();
            assert!(!w.archived_profile_hidden(a, &other, p, n));
        }
        m.source = "demo".into();
        assert!(!archive(&m));
        m.source = "sgp".into();
        assert!(w.state.lock().unwrap().privacy.queue.is_empty());
        assert!(!archive(&m) && !archive(&m));
        {
            let mut st = w.state.lock().unwrap();
            let cache = &mut st.privacy;
            assert_eq!(cache.queue.len(), 1);
            let (client, id) = cache.next().unwrap();
            cache.finish(
                &client,
                id,
                parse("p", &json!({"puuid":"p","privacy":"PRIVATE"})),
            );
        }
        assert!(archive(&m) && !live());
        w.state.lock().unwrap().privacy.roster(&m);
        assert!(live());
        w.state
            .lock()
            .unwrap()
            .privacy
            .results
            .get_mut("p")
            .unwrap()
            .1 = Instant::now();
        assert!(!live());
        {
            let mut st = w.state.lock().unwrap();
            let cache = &mut st.privacy;
            let (client, id) = cache.next().unwrap();
            cache.finish(
                &client,
                id,
                parse("p", &json!({"puuid":"p","privacy":"PUBLIC"})),
            );
        }
        assert!(!live() && !archive(&m));
        assert!(w.state.lock().unwrap().privacy.queue.is_empty());
    }
    #[test]
    fn private_wins_over_late_public() {
        let (_, c, _) = fixture();
        let mut cache = Cache::default();
        cache.bind(&c);
        cache.demand("p");
        let (client, id) = cache.next().unwrap();
        cache.hide(&client, &id);
        cache.finish(&client, id.clone(), Outcome::Known(false));
        assert_eq!(cache.public(&id), Some(false));
        assert!(!cache.private_badge(&id));
        assert!(!cache.demand(&id));
        assert!(cache.next().is_none());
        cache.invalidate();
        cache.bind(&c);
        assert_eq!(cache.manual_access(&id), Err(Failure::Hidden));
        cache.disconnect();
        cache.hide(&client, &id);
        assert_eq!(cache.public(&id), None);
        let generic = json!({"platformId":"TENCENT"});
        for region in ["", "TENCENT", "LAB"] {
            assert!(!player_search::same_region(&generic, region));
        }
        assert!(!player_search::same_region(
            &json!({"platformId":"TENCENT","currentPlatformId":"HN2"}),
            "HN1"
        ));
    }
    #[test]
    fn conflicting_public_flags() {
        let mut v = json!({"puuid":"p","privacy":"PUBLIC"});
        assert_eq!(parse("p", &v), Outcome::Known(false));
        assert_eq!(
            parse(
                "p",
                &json!({"puuid":"p","privacy":"PUBLIC","profilePrivacy":null,"isPrivate":null})
            ),
            Outcome::Known(false)
        );
        for (key, value) in [
            ("isPrivate", json!(true)),
            ("profilePrivacy", json!("PRIVATE")),
            ("isAnonymous", json!(true)),
            ("unnamed", json!(null)),
            ("profilePrivacy", json!("UNKNOWN")),
        ] {
            v[key] = value;
            assert_ne!(parse("p", &v), Outcome::Known(false));
            v.as_object_mut().unwrap().remove(key);
        }
    }
    #[test]
    fn bounded_profile_attempts() {
        let (w, c, _) = fixture();
        let mut st = w.state.lock().unwrap();
        st.owner = Some(("me".into(), "HN1".into()));
        for delay in [1, 3, 0] {
            st.reset();
            let cache = &mut st.privacy;
            cache.bind(&c);
            cache.demand("p");
            let (client, id) = cache.next().unwrap();
            let before = Instant::now();
            cache.finish(&client, id, Outcome::Failure(Failure::ProfileRetrying));
            for _ in 0..100 {
                cache.demand("p");
            }
            assert!(cache.next().is_none());
            if delay > 0 {
                let end = cache.failures["p"].2.unwrap();
                assert!((before..=Instant::now()).contains(&(end - Duration::from_secs(delay))));
                cache.failures.get_mut("p").unwrap().2 = Some(Instant::now());
            }
        }
        st.reset();
        st.privacy.bind(&c);
        assert_eq!(st.privacy.access("p"),Ok(()));
        st.privacy.demand("p");
        assert!(st.privacy.next().is_none());
        st.owner = None;
        st.reset();
        assert!(st.privacy.failures.is_empty());
    }
    #[test]
    fn stale_denial_and_backoff() {
        for v in [
            json!({"puuid":"q","privacy":"PRIVATE"}),
            json!({"puuid":"p","privacy":"private"}),
            json!({"data":{"puuid":"p","privacy":"PRIVATE"}}),
        ] {
            assert_eq!(
                parse("p", &v),
                Outcome::Failure(if v["puuid"] == "p" {
                    Failure::ProfileInvalid
                } else {
                    Failure::ProfileMismatch
                })
            );
        }
        let (w, c, _) = fixture();
        let mut st = w.state.lock().unwrap();
        st.privacy.bind(&c);
        st.privacy.demand("p");
        let (old, id) = st.privacy.next().unwrap();
        st.owner = None;
        st.reset();
        st.owner = Some(("other".into(), "HN1".into()));
        let cache = &mut st.privacy;
        cache.bind(&c);
        cache.finish(&old, id, Outcome::Known(true));
        assert!(cache.results.is_empty());
        for i in 0..100 {
            cache.demand(&i.to_string());
        }
        assert_eq!(cache.queue.len(), 32);
        for (_, time) in &mut cache.queue {
            *time -= VISIBLE;
        }
        assert!(cache.next().is_none());
        for (target, result) in [
            ("q", Outcome::Failure(Failure::Unverified)),
            ("s", Outcome::Limited(Instant::now() + LEASE)),
        ] {
            cache.demand(target);
            let (client, id) = cache.next().unwrap();
            cache.finish(&client, id, result);
            cache.demand(target);
            assert!(cache.next().is_none());
        }
        assert_eq!(cache.public("q"), None);
        c.active.store(false, Ordering::Release);
        assert!(cache.current().is_none());
    }
    fn selected_fixture() -> Result<(
        BridgeWorker,
        mpsc::Receiver<older::Work>,
        MatchRecord,
        Storage,
    )> {
        let (w, rx) = older::tests::fixture();
        let (_, client, m) = fixture();
        let db = Storage::open(":memory:")?;
        db.save_session_cache(&SessionCache {
            puuid: "me".into(),
            platform_id: "HN1".into(),
            sgp_token: "synthetic".into(),
            updated_at: now(),
            expires_at: now() + 120000,
        })?;
        w.state.lock().unwrap().privacy.bind(&client);
        Ok((w, rx, m, db))
    }
    #[test]
    fn summary_pause_only_blocks_queued_pages() -> Result<()> {
        let (w, rx, m, mut db) = selected_fixture()?;
        let mut cursor = w.selected_history("me", &m, "p").unwrap();
        cursor.request(1).unwrap();
        let older::Work::Page(req) = rx.try_recv()? else {
            panic!()
        };
        w.state.lock().unwrap().summary_retry = Some(Instant::now() + LEASE);
        assert_eq!(
            w.visible_history("me", &m, "p").err(),
            Some(Failure::RateLimited)
        );
        assert_eq!(w.state.lock().unwrap().privacy.queue.len(), 1);
        req.run(&mut db, &w.state);
        assert_eq!(cursor.poll().unwrap().1.err(), Some(Failure::RateLimited));
        assert!(cursor.valid());
        {
            let mut st = w.state.lock().unwrap();
            let c = st.privacy.current().unwrap().clone();
            st.privacy.hide(&c, "p");
        }
        assert!(!cursor.valid());
        assert_eq!(cursor.request(2), Err(Failure::Hidden));
        Ok(())
    }

    #[test]
    fn profile_identity_stops_survive_late_success() -> Result<()> {
        for (patch, error) in [
            (json!({"unnamed":true}), Failure::Hidden),
            (json!({"name":"null"}), Failure::Hidden),
            (json!({"internalName":"***"}), Failure::Hidden),
            (json!({"isAnonymous":true}), Failure::Hidden),
            (json!({"visibilityType":"HIDDEN"}), Failure::Hidden),
            (json!({"visibility":"HIDDEN"}), Failure::Hidden),
            (json!({"playerPuuid":"other"}), Failure::ProfileMismatch),
            (json!({"platformId":"HN2"}), Failure::CrossRegion),
        ] {
            let (w, rx, m, _) = selected_fixture()?;
            let mut v = json!({"puuid":"p","displayName":null,"isObfuscated":null});
            v.as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            primary(&w, v);
            primary(&w, json!({"puuid":"p","privacy":"PUBLIC"}));
            assert_eq!(w.selected_history("me", &m, "p").err(), Some(error));
            assert!(!w.cached_profile_hidden("me", "HN1", "p"));
            assert!(w.visible_history("me", &m, "p").is_err());
            assert!(rx.try_recv().is_err());
        }
        Ok(())
    }

    #[test]
    fn uncertain_profile_is_not_public() -> Result<()> {
        for key in [
            "name",
            "displayName",
            "internalName",
            "unnamed",
            "visibilityType",
            "isObfuscated",
        ] {
            for value in [Value::Null, json!("   ")] {
                let (w, _, m, _) = selected_fixture()?;
                primary(&w, json!({"puuid":"p","privacy":"PUBLIC",(key):value}));
                assert!(w.selected_history("me", &m, "p").is_ok());
                assert_eq!(w.state.lock().unwrap().privacy.public("p"), None);
                assert!(!w.archived_profile_hidden("me", &m, "p", "Player"));
                assert!(w.state.lock().unwrap().privacy.queue.is_empty());
            }
        }
        Ok(())
    }

    fn primary(w: &BridgeWorker, v: Value) {
        let mut st = w.state.lock().unwrap();
        let c = st.privacy.current().unwrap().clone();
        st.privacy.finish(
            &c,
            "p".into(),
            decode_profile("p", "HN1", &serde_json::to_vec(&v).unwrap()),
        );
    }
    fn modern_profile() -> Value {
        json!({"puuid":"p","platformId":"HN1","gameName":"Player","tagLine":"00123",
            "displayName":"","internalName":"","unnamed":true,"privacy":"PUBLIC"})
    }

    #[test]
    fn modern_name_edges() -> Result<()> {
        for name in ["小明·七", "Cafe\u{301}", "A. 2!", "Player", "123", "A*", "A•", "A？"] {
            for legacy in [json!(""), Value::Null, json!("   ")] {
                let (w, _, m, _) = selected_fixture()?;
                let mut v = modern_profile();
                v["gameName"] = json!(name);
                v["displayName"] = legacy.clone();
                v["internalName"] = legacy;
                primary(&w, v);
                assert!(w.selected_history("me", &m, "p").is_ok());
                assert!(w.visible_history("me", &m, "p").is_ok());
            }
        }
        Ok(())
    }

    #[test]
    fn modern_invalid_edges() -> Result<()> {
        for name in [
            "...",
            "＊*？",
            "•0_",
            "？？",
            "A#",
            " A",
            "A ",
            "A\u{200b}",
            "A\n",
            "Hidden01",
        ] {
            let (w, _, m, _) = selected_fixture()?;
            let mut v = modern_profile();
            v["gameName"] = json!(name);
            primary(&w, v);
            assert!(w.selected_history("me", &m, "p").is_err());
        }
        Ok(())
    }

    #[test]
    fn modern_unnamed_respects_identity_stops() -> Result<()> {
        let profile = modern_profile();
        assert!(roster::name_visible(&profile));
        assert_eq!(
            decode_profile("p", "HN1", &serde_json::to_vec(&profile)?),
            Outcome::Known(false)
        );
        for (key, value) in [
            ("isAnonymous", json!(true)),
            ("tagLine", json!("***")),
            ("riotId", json!("Player#OTHER")),
            ("masked", json!(true)),
            ("visibilityType", json!("HIDDEN")),
            ("displayName", json!("P***")),
            ("gameName", json!("Hidden")),
            ("tagLine", json!("")),
            ("riotIdGameName", json!("Different")),
            ("riotIdTagline", json!("EUW")),
            ("obfuscatedPuuid", json!("p")),
            ("playerPuuid", json!("different")),
            ("platformId", json!("HN2")),
            ("unnamed", json!("true")),
        ] {
            let (w, rx, m, _) = selected_fixture()?;
            let mut bad = modern_profile();
            bad[key] = value;
            primary(&w, bad);
            primary(&w, modern_profile());
            assert!(w.selected_history("me", &m, "p").is_err(), "{key}");
            assert!(rx.try_recv().is_err());
        }
        let (w, _, m, _) = selected_fixture()?;
        let c = w.selected_history("me", &m, "p").unwrap();
        primary(&w, modern_profile());
        assert!(c.valid());
        primary(&w, json!({"puuid":"p","isAnonymous":true}));
        assert!(!c.valid());
        Ok(())
    }

    #[test]
    fn manual_pages_without_disclosure() -> Result<()> {
        use std::io::Write;
        let mut private_profile = modern_profile();
        private_profile["privacy"] = json!("PRIVATE");
        for (profile, late_privacy) in [
            Some(modern_profile()),
            Some(private_profile),
            None,
            Some(Value::Null),
            Some(json!({"puuid":"p"})),
            Some(json!({"puuid":"p","privacy":"UNKNOWN"})),
            Some(
                json!({"puuid":"p","privacy":"PRIVATE","name":null,"internalName":" ","displayName":""}),
            ),
            Some(json!({"puuid":"p","unnamed":null,"isObfuscated":null,"visibilityType":null})),
            Some(json!({"puuid":"p","privacy":"PRIVATE"})),
        ].into_iter().map(|v| (v, None)).chain([(None, Some("PUBLIC")), (None, Some("PRIVATE"))]) {
            let (w, rx, m, mut db) = selected_fixture()?;
            let private = profile.as_ref().is_some_and(|v| v["privacy"] == "PRIVATE");
            if let Some(v) = profile {
                if v.is_null() {
                    let mut st = w.state.lock().unwrap();
                    let c = st.privacy.current().unwrap().clone();
                    st.privacy
                        .finish(&c, "p".into(), Outcome::Failure(Failure::ProfileRetrying));
                } else {
                    primary(&w, v)
                }
            }
            let mut cursor = w.selected_history("me", &m, "p").unwrap();
            let badge = w.cached_profile_hidden("me", "HN1", "p");
            assert_eq!(badge, private);
            assert_eq!(
                badge,
                w.state.lock().unwrap().privacy.public("p") == Some(false)
            );
            assert!(w.state.lock().unwrap().privacy.queue.is_empty());
            for offset in [0, 20, 40] {
                cursor.request(1).unwrap();
                let older::Work::Page(req) = rx.try_recv()? else {
                    panic!()
                };
                assert!(rx.try_recv().is_err());
                let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
                SUMMARY_PORT.set(listener.local_addr()?.port());
                let state = w.state.clone();
                let server = thread::spawn(move || {
                    let (mut socket, _) = listener.accept().unwrap();
                    let mut buf = [0; 2048];
                    let n = socket.read(&mut buf).unwrap();
                    if let (Some(privacy), 0) = (late_privacy, offset) {
                        let mut st = state.lock().unwrap();
                        let c = st.privacy.current().unwrap().clone();
                        let mut v = modern_profile();
                        v["privacy"] = json!(privacy);
                        if privacy == "PRIVATE" {
                            v["gameName"] = json!("新·名字");
                        }
                        let bytes = serde_json::to_vec(&v).unwrap();
                        st.privacy
                            .finish(&c, "p".into(), decode_profile("p", "HN1", &bytes));
                    }
                    if offset == 20 {
                        let mut st = state.lock().unwrap();
                        let c = st.privacy.current().unwrap().clone();
                        st.privacy.finish(
                            &c,
                            "p".into(),
                            decode_profile(
                                "p",
                                "HN1",
                                br#"{"puuid":"p","name":null,"unnamed":null}"#,
                            ),
                        );
                    }
                    assert!(
                        std::str::from_utf8(&buf[..n])
                            .unwrap()
                            .contains(&format!("/p/SUMMARY?startIndex={offset}&count=20 "))
                    );
                    let games:Vec<_>=(offset+1..=40.min(offset+20)).map(|i|json!({"gameId":i,"participants":[{"puuid":"p","riotIdGameName":"Player"}]})).collect();
                    let body = json!({"games":games}).to_string();
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                });
                req.run(&mut db, &w.state);
                SUMMARY_PORT.set(0);
                let page = cursor.poll().unwrap().1.unwrap();
                assert!(!page.archived);
                assert_eq!(page.records.len(), if offset == 40 { 0 } else { 20 });
                assert_eq!(page.end, offset == 40);
                server.join().unwrap();
                if offset == 0 {
                    if let Some(privacy) = late_privacy {
                        assert_eq!(w.cached_profile_hidden("me", "HN1", "p"), privacy == "PRIVATE");
                    }
                }
                assert!(db.list_matches()?.is_empty());
                assert!(w.visible_history("me", &m, "p").is_ok());
            }
            if late_privacy.is_some() {
                primary(&w, json!({"puuid":"p","isAnonymous":true}));
                assert!(!cursor.valid());
            }
        }
        Ok(())
    }

    #[test]
    fn selected_waits_for_session_revision() -> Result<()> {
        let (w, rx, m, _) = selected_fixture()?;
        let mut db = Storage::open(":memory:")?;
        let mut cursor = w.selected_history("me", &m, "p").unwrap();
        cursor.request(1).unwrap();
        let older::Work::Page(req) = rx.try_recv()? else {
            panic!()
        };
        req.run(&mut db, &w.state);
        assert_eq!(
            cursor.poll().unwrap().1.err(),
            Some(Failure::SessionMissing)
        );
        assert!(!cursor.session_updated());
        w.state.lock().unwrap().session_revision += 1;
        assert!(cursor.session_updated());
        cursor.request(2).unwrap();
        assert!(!cursor.session_updated());
        assert!(matches!(rx.try_recv(), Ok(older::Work::Page(_))));
        assert!(rx.try_recv().is_err());
        Ok(())
    }
    #[test]
    fn selected_denial_is_terminal() -> Result<()> {
        use std::io::Write;
        for (code, error) in [
            (401, Failure::LoginExpired),
            (403, Failure::Refused),
            (429, Failure::RateLimited),
        ] {
            let (w, rx, m, mut db) = selected_fixture()?;
            primary(&w, json!({"puuid":"p","privacy":"PRIVATE"}));
            let mut cursor = w.selected_history("me", &m, "p").unwrap();
            cursor.request(1).unwrap();
            let older::Work::Page(req) = rx.try_recv()? else {
                panic!()
            };
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            SUMMARY_PORT.set(listener.local_addr()?.port());
            let server = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0; 2048];
                let n = socket.read(&mut buf).unwrap();
                assert!(
                    std::str::from_utf8(&buf[..n])
                        .unwrap()
                        .contains("/p/SUMMARY?startIndex=0&count=20 ")
                );
                write!(
                    socket,
                    "HTTP/1.1 {code} Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                listener
            });
            req.run(&mut db, &w.state);
            let listener = server.join().unwrap();
            listener.set_nonblocking(true)?;
            assert_eq!(cursor.poll().unwrap().1.err(), Some(error));
            assert_eq!(w.history_cooldown_secs(), if code == 429 { 5 } else { 0 });
            for _ in 0..20 {
                assert_eq!(cursor.request(2), Err(error));
                assert_eq!(w.selected_history("me", &m, "p").err(), Some(error));
            }
            assert!(listener.accept().is_err());
            assert!(rx.try_recv().is_err());
            assert!(db.list_matches()?.is_empty());
            SUMMARY_PORT.set(0);
        }
        Ok(())
    }
    #[test]
    fn selected_identity_revoked() -> Result<()> {
        for flag in [
            json!({"puuid":"p","privacy":"PRIVATE","isAnonymous":true}),
            json!({"puuid":"different"}),
        ] {
            let (w, rx, m, _) = selected_fixture()?;
            let mut c = w.selected_history("me", &m, "p").unwrap();
            primary(&w, flag);
            assert!(!c.valid());
            assert!(c.request(1).is_err());
            assert!(w.selected_history("me", &m, "p").is_err());
            assert!(rx.try_recv().is_err());
        }
        Ok(())
    }
}

// Display fallback only. It cannot create a lease, resolve a hidden seat,
// or suppress a pending authoritative profile lookup.
pub(super) fn history_names(
    live: &mut MatchRecord,
    seats: &[LiveSeat],
    games: &[Arc<(MatchRecord, core_model::Details)>],
) {
    if seats.len() != live.participants.len() { return; }
    for (i, seat) in seats.iter().enumerate() {
        let p = &live.participants[i];
        let id = &p.puuid;
        if !matches!(seat.identity, SeatIdentity::Pending | SeatIdentity::Public)
            || !p.riot_name.is_empty() || !roster::ordinary_id(id)
            || (!p.platform_id.is_empty() && !core_model::same_platform(&p.platform_id, &live.platform_id))
            || live.participants.iter().filter(|q| q.puuid == *id).count() != 1
        { continue; }
        let latest = games.iter().filter_map(|entry| {
            let game = &entry.0;
            if game.game_id == live.game_id || game.game_creation <= 0
                || (live.game_creation > 0 && game.game_creation >= live.game_creation)
                || !core_model::same_platform(&game.platform_id, &live.platform_id)
            { return None; }
            let mut rows = game.participants.iter().filter(|q| q.puuid == *id);
            let q = rows.next()?;
            (rows.next().is_none() && q.game_id == game.game_id
                && core_model::same_platform(&q.platform_id, &live.platform_id)
                && profile_source::visible(&q.riot_name)
                && !q.riot_tag.contains(char::is_control))
                .then_some(((game.game_creation, game.game_id), q))
        }).max_by_key(|(key, _)| *key);
        if let Some((_, q)) = latest {
            let p = &mut live.participants[i];
            p.riot_name.clone_from(&q.riot_name);
            p.riot_tag.clone_from(&q.riot_tag);
        }
    }
}

impl LiveSnapshot {
    pub fn fill_history_names(&self, live: &mut MatchRecord) {
        history_names(live, &self.seats, &self.games);
    }
}

#[test]
fn history_names_use_latest_unique_same_region_seat() -> Result<()> {
    let mut live = parse_sgp_match_json("HN1", br#"{"gameId":4,"participants":[{"puuid":"abc"},{"puuid":"def"}]}"#)?;
    let seats = [LiveSeat{identity:SeatIdentity::Pending,is_self:false}, LiveSeat{identity:SeatIdentity::Hidden,is_self:false}];
    let mut games = vec![];
    for (id, region) in [(2,"HN1"),(1,"HN1"),(3,"HN2")] {
        let raw = serde_json::json!({"gameId":id,"gameCreation":id,"participants":[
            {"puuid":"abc","riotIdGameName":"Known","riotIdTagline":id.to_string()},
            {"puuid":"def","riotIdGameName":"Other"}]});
        games.push(Arc::new((parse_sgp_match_json(region, &serde_json::to_vec(&raw)?)?, Default::default())));
    }
    history_names(&mut live, &seats, &games);
    assert_eq!(live.participants[0].riot_tag, "2");
    assert!(live.participants[1].riot_name.is_empty());
    live.participants[0].riot_name = "Current".into();
    history_names(&mut live, &seats, &games);
    assert_eq!(live.participants[0].riot_name, "Current");
    live.participants[0].riot_name.clear();
    live.participants[1].puuid = "abc".into();
    history_names(&mut live, &seats, &games);
    assert!(live.participants[0].riot_name.is_empty());
    Ok(())
}
