// Some gameflow rows provide only a summonerId. Keep it scoped to that
// observation. Only a matching local profile supplies a usable PUUID.
use super::*;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Lookup {
    source: roster::Numbers,
    started: HashMap<i64, Arc<()>>,
    retryable: HashSet<i64>,
    limited: HashMap<i64, Instant>,
    pub(super) withheld: HashSet<i64>,
}
impl Lookup {
    pub(super) fn reset(&mut self) -> Self {
        Self {
            withheld: std::mem::take(&mut self.withheld),
            ..Self::default()
        }
    }
}
impl Cache {
    pub(crate) fn same_sources(
        &self,
        direct: &[(usize, i64, String)],
        numbers: &roster::Numbers,
    ) -> bool {
        self.numbers.source == *numbers
            && self
                .candidates
                .iter()
                .filter(|(i, _, _)| !numbers.slots.iter().any(|(slot, _, _)| slot == i))
                .eq(direct)
    }
    pub(crate) fn set_sources(
        &mut self,
        direct: Vec<(usize, i64, String)>,
        numbers: roster::Numbers,
    ) {
        if !self.same_sources(&direct, &numbers) {
            // Carry verified identities by unique summoner number, never by seat.
            let old = std::mem::replace(&mut self.candidates, direct);
            let lookup = &mut self.numbers;
            lookup.started.retain(|n, _| {
                let Some(&(slot, team, _)) = numbers.slots.iter().find(|v| v.2 == *n) else {
                    return false;
                };
                let Some(previous) = lookup.source.slots.iter().find(|v| v.2 == *n) else {
                    return false;
                };
                if let Some((_, _, uid)) = old.iter().find(|v| v.0 == previous.0) {
                    if numbers.occupied.contains(uid) || lookup.withheld.contains(n) {
                        return false;
                    }
                    self.candidates.push((slot, team, uid.clone()));
                    return true;
                }
                *previous == (slot, team, *n)
            });
            lookup.retryable.retain(|n| lookup.started.contains_key(n));
            lookup.source = numbers;
            // A badge fetched for a previously named row does not supply a name.
            // Let demand fetch that missing disclosure once on source transition.
            self.names
                .retain(|id, _| self.candidates.iter().any(|v| v.2 == *id));
            for (_, _, id) in &self.candidates {
                if !old.iter().any(|v| v.2 == *id)
                    && !self.names.contains_key(id)
                    && matches!(self.results.get(id), Some((Outcome::Known(_), _)))
                {
                    self.results.remove(id);
                }
            }
        }
        if self.numbers.source.slots.iter().any(|(_, _, n)| {
            !self.numbers.started.contains_key(n) && !self.numbers.withheld.contains(n)
        }) && let Some(signal) = &self.signal
        {
            let _ = signal.try_send(());
        }
    }
    #[cfg(test)]
    pub(crate) fn withheld_number(&self, slot: usize) -> bool {
        self.numbers
            .source
            .slots
            .iter()
            .any(|(i, _, n)| *i == slot && self.numbers.withheld.contains(n))
    }
}

pub(super) struct Request {
    token: Arc<()>,
    client: Arc<LcuClient>,
    owner: (String, String),
    generation: u64,
    connection: u64,
    revision: u64,
    game: i64,
    slot: usize,
    team: i64,
    number: i64,
}
pub(super) fn take(st: &mut history::State) -> Vec<Request> {
    if st.history_paused {
        return vec![];
    }
    let (Some(owner), Some(client), Some((_, live, _))) =
        (&st.owner, st.privacy.current().cloned(), &st.roster_view)
    else {
        return vec![];
    };
    let numbers = &mut st.privacy.numbers;
    let mut out = Vec::new();
    for &(slot, team, number) in &numbers.source.slots {
        if !numbers.withheld.contains(&number)
            && !numbers
                .limited
                .get(&number)
                .is_some_and(|end| *end > Instant::now())
            && let std::collections::hash_map::Entry::Vacant(entry) = numbers.started.entry(number)
        {
            let token = entry.insert(Arc::new(())).clone();
            out.push(Request {
                token,
                client: client.clone(),
                owner: owner.clone(),
                generation: st.generation,
                connection: st.connection,
                revision: st.session_revision,
                game: live.game_id,
                slot,
                team,
                number,
            });
        }
    }
    out
}

struct Profile {
    result: Outcome,
    uid: String,
    name: (String, String),
}

fn decode(data: &[u8], number: i64, region: &str) -> std::result::Result<Profile, Outcome> {
    let invalid = Outcome::Failure(Failure::ProfileInvalid);
    let profile_source::Row(v) = serde_json::from_slice(data).map_err(|_| invalid)?;
    let uid = v["puuid"]
        .as_str()
        .filter(|s| roster::ordinary_id(s))
        .ok_or(invalid)?
        .to_owned();
    if v["summonerId"].is_null() {
        return Err(invalid);
    }
    if roster::plain_number(&v) != Some(number) || game_roster::restricted(&v) {
        return Err(Outcome::Hidden);
    }
    let mut name = None;
    let result = named_row(&uid, region, v, &mut name);
    if !matches!(
        result,
        Outcome::Known(_) | Outcome::Failure(Failure::Unverified)
    ) {
        return Err(result);
    }
    Ok(Profile {
        result,
        uid,
        name: name.ok_or(invalid)?,
    })
}

pub(super) fn status(st: &history::State, index: usize) -> NameResolution {
    use NameResolution::*;
    let lookups = &st.privacy.numbers;
    let Some((_, _, n)) = lookups
        .source
        .slots
        .iter()
        .find(|(slot, _, _)| *slot == index)
    else {
        return NoVerifiedId;
    };
    if lookups.withheld.contains(n) {
        Withheld
    } else if lookups
        .limited
        .get(n)
        .is_some_and(|end| *end > Instant::now())
    {
        Retrying
    } else if lookups.retryable.contains(n) {
        Unavailable
    } else {
        Pending
    }
}

impl Request {
    fn issued(&self, st: &history::State) -> bool {
        st.privacy
            .numbers
            .started
            .get(&self.number)
            .is_some_and(|token| Arc::ptr_eq(token, &self.token))
    }

    fn current(&self, st: &history::State) -> bool {
        st.generation == self.generation
            && self.issued(st)
            && st.connection == self.connection
            && st.session_revision == self.revision
            && st.owner.as_ref() == Some(&self.owner)
            && !st.history_paused
            && st.privacy.current().is_some_and(|c| {
                Arc::ptr_eq(c, &self.client)
                    && core_model::same_platform(&c.c.platform_id, &self.owner.1)
            })
            && st.scope.as_ref().is_some_and(|(owner, region, game, _)| {
                owner == &self.owner.0
                    && core_model::same_platform(&region, &self.owner.1)
                    && *game == self.game
            })
            && st
                .privacy
                .numbers
                .source
                .slots
                .contains(&(self.slot, self.team, self.number))
            && st.roster_view.as_ref().is_some_and(|(_, m, seats)| {
                m.game_id == self.game
                    && m.participants
                        .get(self.slot)
                        .is_some_and(|p| p.puuid.is_empty() && p.team_id == self.team)
                    && seats
                        .get(self.slot)
                        .is_some_and(|s| !s.is_self && s.identity == SeatIdentity::Pending)
            })
    }
    pub(super) fn run(self, state: &history::Shared) {
        {
            let mut st = state.lock().unwrap();
            if !self.current(&st) {
                self.release(&mut st);
                return;
            }
        }
        let path = format!("/lol-summoner/v1/summoners/{}", self.number);
        let result = profile_bytes(&self.client, &path)
            .and_then(|bytes| decode(&bytes, self.number, &self.owner.1));
        self.finish(&mut state.lock().unwrap(), result);
    }
    fn release(&self, st: &mut history::State) {
        if st.generation == self.generation
            && self.issued(st)
            && st
                .privacy
                .current()
                .is_some_and(|c| Arc::ptr_eq(c, &self.client))
        {
            st.privacy.numbers.started.remove(&self.number);
        }
    }
    fn finish(&self, st: &mut history::State, result: std::result::Result<Profile, Outcome>) {
        if !self.current(st) {
            self.release(st);
            return;
        }
        match result {
            Ok(Profile { uid, name, result }) => {
                if st.privacy.numbers.source.occupied.contains(&uid)
                    || st.privacy.identity_stopped(&uid)
                {
                    st.privacy.numbers.withheld.insert(self.number);
                    return;
                }
                if let Some((other, _, _)) =
                    st.privacy.candidates.iter().find(|(_, _, id)| id == &uid)
                {
                    // Two distinct numbers cannot own a single account.
                    if let Some((_, _, other_id)) = st
                        .privacy
                        .numbers
                        .source
                        .slots
                        .iter()
                        .find(|(i, _, _)| i == other)
                    {
                        st.privacy.numbers.withheld.insert(*other_id);
                    }
                    st.privacy.numbers.withheld.insert(self.number);
                    st.privacy.finish(&self.client, uid, Outcome::Hidden);
                } else {
                    st.privacy
                        .candidates
                        .push((self.slot, self.team, uid.clone()));
                    st.privacy
                        .finish_named(&self.client, uid, result, Some(name));
                }
            }
            Err(Outcome::Limited(end)) => {
                st.privacy.numbers.limited.insert(self.number, end);
                self.release(st);
                return;
            }
            Err(Outcome::Failure(Failure::ProfileRetrying | Failure::ProfileUnavailable)) => {
                st.privacy.numbers.retryable.insert(self.number);
                return;
            }
            Err(Outcome::Failure(Failure::ProfileInvalid | Failure::Unverified)) => {
                st.privacy.numbers.retryable.insert(self.number);
                return;
            }
            _ => {
                st.privacy.numbers.withheld.insert(self.number);
                return;
            }
        }
        if !st.profile_pending
            && let Some(tx) = st.profile_tx.upgrade()
        {
            st.profile_pending = true;
            let _ = tx.send((self.generation, Command::ProfileReady));
        }
    }
}

pub(super) fn retry(st: &history::State, account: &str, frame: u64, index: usize) -> Option<i64> {
    let (active, m, seats) = st.roster_view.as_ref()?;
    let (_, _, n) = st
        .privacy
        .numbers
        .source
        .slots
        .iter()
        .find(|(i, _, _)| *i == index)?;
    (*active == frame
        && seats.get(index)?.identity == SeatIdentity::Pending
        && st
            .owner
            .as_ref()
            .is_some_and(|(a, r)| a == account && core_model::same_platform(r, &m.platform_id))
        && core_model::same_platform(&st.privacy.current()?.c.platform_id, &m.platform_id)

        && !st.history_paused

        && st.privacy.numbers.retryable.contains(n)
        && !st.privacy.numbers.withheld.contains(n))
    .then_some(*n)
}
pub(super) fn retry_now(cache: &mut Cache, n: i64) {
    cache.numbers.retryable.remove(&n);
    cache.numbers.started.remove(&n);
    if let Some(signal) = &cache.signal {
        let _ = signal.try_send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn local() -> (Value, Value) {
        let me = json!({"puuid":"local","summonerId":51,"gameName":"Local","tagLine":"ABC"});
        let game = json!({"phase":"InProgress","gameData":{"gameId":"12","queue":{"id":2400},
            "teamOne":[{"summonerId":"13","championId":6},{"summonerId":14,"championId":22}],
            "teamTwo":[{"summonerId":"51","championId":"6"}]}});
        (game, me)
    }

    fn setup() -> (BridgeWorker, SessionCache, MatchRecord, u64, Vec<Request>) {
        let (w, c, _) = super::super::tests::fixture();
        let (game, me) = local();
        let session = SessionCache {
            puuid: "local".into(),
            platform_id: "HN1".into(),
            sgp_token: "synthetic".into(),
            expires_at: now() + 60000,
            updated_at: now(),
        };
        w.state.lock().unwrap().owner = Some(("local".into(), "HN1".into()));
        let (live, _, _, frame, _) = live_tick(
            &w.state,
            &c,
            &session,
            &game,
            &me,
            "InProgress",
            true,
            &w.commands.picks,
            &Arc::new(true.into()),
            Instant::now(),
            local_pick("InProgress", &game, &me, "HN1"),
        );
        let jobs = take(&mut w.state.lock().unwrap());
        assert_eq!(jobs.len(), 2);
        (w, session, live, frame, jobs)
    }
    fn profile(uid: &str) -> Profile {
        Profile {
            result: Outcome::Known(false),
            uid: uid.into(),
            name: (format!("User{uid}"), "ABC".into()),
        }
    }

    #[test]
    fn uses_only_unique_issued_numbers() {
        let (g, me) = local();
        let query = |v: &Value| {
            let (live, seats) = roster::parse_live("HN1", v, false, Some(&me));
            roster::sources(v, &live, &seats, &me).1.slots
        };
        assert_eq!(query(&g), [(0, 100, 13), (1, 100, 14)]);
        for (field, value) in [
            ("summonerId", json!(0)),
            ("summonerId", json!("-1")),
            ("summonerId", json!("abc")),
            ("obfuscatedPuuid", json!("masked")),
            ("obfuscatedSummonerId", json!(13)),
            ("encryptedSummonerId", json!("cipher")),
            ("puuid", json!("hidden")),
            ("isHidden", json!(true)),
            ("statusCode", json!(403)),
            ("nameVisibilityType", json!("UNKNOWN")),
            ("isBot", json!(true)),
            ("gameName", json!("匿名")),
            ("platformId", json!("HN2")),
            ("riotId", json!("Name#ABC")),
            ("teamId", json!(200)),
        ] {
            let mut bad = g.clone();
            bad["gameData"]["teamOne"][0][field] = value;
            assert_eq!(query(&bad), [(1, 100, 14)], "{field}");
        }
        for change in 0..8 {
            let mut x = g.clone();
            match change {
                0 => x["phase"] = json!("ChampSelect"),
                1 => x["gameId"] = json!(16),
                2 => x["queueId"] = json!(450),
                3 => x["gameData"]["teamOne"][0]["summonerId"] = json!(14),
                4 => x["gameData"]["teamOne"][0]["summonerId"] = json!(51),
                5 => x["gameData"]["teamTwo"][0]["isHidden"] = json!(true),
                6 => x["gameData"]["teamTwo"][0]["puuid"] = json!("other"),
                _ => x["gameData"]["teamTwo"][0]["riotId"] = json!("Other#ABC"),
            }
            assert!(query(&x).is_empty(), "{change}");
        }
    }

    #[test]
    fn id_profile_requires_matching_local_row() {
        let good = json!({"puuid":"member","summonerId":"13","privacy":"PUBLIC","platformId":"HN1","gameName":1234,"tagLine":"ABC"});
        let test = |v: &Value| decode(&serde_json::to_vec(v).unwrap(), 13, "HN1");
        for label in [Value::Null, json!("PRIVATE")] {
            let mut v = good.clone();
            v["privacy"] = label.clone();
            let p = test(&v).unwrap();
            assert_eq!(p.name.0, "1234");
            assert_eq!(p.result == Outcome::Known(true), label == "PRIVATE");
        }
        let p = test(&good).unwrap();
        assert_eq!(
            (p.uid, p.name),
            ("member".into(), ("1234".into(), "ABC".into()))
        );
        for (field, value) in [
            ("summonerId", json!(14)),
            ("summonerId", Value::Null),
            ("isMasked", json!(true)),
            ("isAlias", json!(true)),
            ("platformId", json!("HN2")),
            ("puuid", json!("0")),
            ("gameName", json!("匿名")),
            ("playerPuuid", json!("other")),
            ("status", json!(403)),
            ("riotId", json!("Other#ABC")),
            ("gameName", Value::Null),
        ] {
            let mut v = good.clone();
            v[field] = value;
            assert!(test(&v).is_err(), "{field}");
        }
        assert!(
            decode(
                br#"{"puuid":"x","privacy":"PRIVATE","privacy":"PUBLIC","summonerId":13}"#,
                13,
                "HN1"
            )
            .is_err()
        );
    }

    #[test]
    fn incremental_cards_keep_pick_epoch_and_withdraw_conflicts() {
        let (w, session, mut live, frame, jobs) = setup();
        let lease = w.pick_lease("local", &live, frame).unwrap();
        assert_eq!(lease.hero(), 6);
        let picks = &w.commands.picks;
        let captured = picks.lock().unwrap().as_ref().unwrap().at;
        let before = live.clone();
        let mut st = w.state.lock().unwrap();
        assert!(take(&mut st).is_empty());
        jobs[0].finish(&mut st, Ok(profile("one")));
        let a = publish_names(&mut st, &session, &mut live, picks).unwrap();
        assert_ne!(a, frame);
        assert_eq!(live.participants[0].puuid, "one");
        assert!(live.participants[1].puuid.is_empty());
        assert_eq!(live.participants[2].puuid, "local");
        let first = st.privacy.history_lease("one").unwrap();
        assert!(publish_names(&mut st, &session, &mut live, picks).is_none());
        drop(st);
        assert!(w.live_snapshot("local", &before, frame).is_none());
        assert!(lease.same_binding(&w.pick_lease("local", &live, a).unwrap()));
        let mut st = w.state.lock().unwrap();
        jobs[1].finish(&mut st, Ok(profile("two")));
        let b = publish_names(&mut st, &session, &mut live, picks).unwrap();
        assert_ne!(b, a);
        assert_eq!(st.privacy.history_lease("one"), Some(first));
        assert_eq!(live.participants[1].puuid, "two");
        assert_eq!(picks.lock().unwrap().as_ref().unwrap().at, captured);
        drop(st);
        assert!(lease.same_binding(&w.pick_lease("local", &live, b).unwrap()));
        let (w, s, mut m, _, jobs) = setup();
        let mut st = w.state.lock().unwrap();
        jobs[0].finish(&mut st, Ok(profile("one")));
        publish_names(&mut st, &s, &mut m, &w.commands.picks).unwrap();
        jobs[1].finish(&mut st, Ok(profile("one")));
        publish_names(&mut st, &s, &mut m, &w.commands.picks).unwrap();
        assert!(st.privacy.withheld_number(0) && st.privacy.withheld_number(1));
        assert!(m.participants[..2].iter().all(|p| p.puuid.is_empty()));
        assert!(st.privacy.history_lease("one").is_none());
    }

    #[test]
    fn numeric_move_keeps_verified_player_and_rejects_late_slot() {
        let (w, session, mut live, _, jobs) = setup();
        let mut st = w.state.lock().unwrap();
        jobs[0].finish(&mut st, Ok(profile("one")));
        publish_names(&mut st, &session, &mut live, &w.commands.picks).unwrap();
        let lease = st.privacy.history_lease("one").unwrap();
        let client = st.privacy.current().unwrap().clone();
        drop(st);
        let (mut game, me) = local();
        game["gameData"]["teamOne"]
            .as_array_mut()
            .unwrap()
            .swap(0, 1);
        let (next, _, _, _, reset) = live_tick(
            &w.state,
            &client,
            &session,
            &game,
            &me,
            "InProgress",
            true,
            &w.commands.picks,
            &Arc::new(true.into()),
            Instant::now(),
            None,
        );
        assert!(!reset);
        assert_eq!(next.participants[1].puuid, "one");
        let mut st = w.state.lock().unwrap();
        assert_eq!(st.privacy.history_lease("one"), Some(lease));
        let replacement = take(&mut st);
        assert_eq!(replacement.len(), 1);
        assert_eq!(replacement[0].number, 14);
        jobs[1].finish(&mut st, Ok(profile("stale")));
        assert!(replacement[0].current(&st));
        assert!(!st.privacy.names.contains_key("stale"));
    }

    #[test]
    fn late_or_denied_number_is_not_published() {
        for case in 0..13 {
            let (w, s, mut m, _, jobs) = setup();
            let mut st = w.state.lock().unwrap();
            match case {
                0 => st.generation += 1,
                1 => st.connection += 1,
                2 => st.owner.as_mut().unwrap().0 = "other".into(),
                3 => st.owner.as_mut().unwrap().1 = "HN2".into(),
                4 => st.history_paused = true,
                5 => st.summary_retry = Some(Instant::now() + LEASE),
                6 => st.scope.as_mut().unwrap().2 += 1,
                7 => st.session_revision += 1,
                8 => st.roster_view.as_mut().unwrap().2[0].identity = SeatIdentity::Hidden,
                9 => st.deny("one", 403, s.expires_at),
                10 => st.privacy.hide(&jobs[0].client, "one"),
                11 => jobs[0].client.active.store(false, Ordering::Release),
                _ => {}
            }
            jobs[0].finish(
                &mut st,
                Ok(profile(if case == 12 { "local" } else { "one" })),
            );
            if matches!(case, 5 | 9) {
                assert!(publish_names(&mut st, &s, &mut m, &w.commands.picks).is_some());
                assert_eq!(m.participants[0].puuid, "one");
                continue;
            }
            assert!(st.privacy.candidates.is_empty(), "{case}");
            assert!(publish_names(&mut st, &s, &mut m, &w.commands.picks).is_none());
            assert!(m.participants[0].puuid.is_empty());
        }
    }

    #[test]
    fn retry_number_only_on_matching_frame_after_connection_error() {
        let (w, _, _, frame, jobs) = setup();
        {
            let mut st = w.state.lock().unwrap();
            jobs[0].finish(&mut st, Err(Outcome::Denied(403)));
            jobs[1].finish(&mut st, Err(Outcome::Failure(Failure::ProfileRetrying)));
        }
        assert_eq!(
            w.pending_name("local", frame, 0),
            Some(NameResolution::Withheld)
        );
        assert_eq!(
            w.pending_name("local", frame, 1),
            Some(NameResolution::Unavailable)
        );
        assert!(!w.retry_pending_name("local", frame, 0));
        assert!(!w.retry_pending_name("other", frame, 1));
        assert!(!w.retry_pending_name("local", frame + 1, 1));
        assert!(w.retry_pending_name("local", frame, 1));
        assert!(!w.retry_pending_name("local", frame, 1));
        let mut st = w.state.lock().unwrap();
        assert_eq!(
            take(&mut st).iter().map(|q| q.number).collect::<Vec<_>>(),
            [14]
        );
    }
}
