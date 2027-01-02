use super::*;
use std::time::Instant;
use std::{collections::HashMap, sync::Mutex};

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub enum SoloRank {
    #[default]
    NotLoaded,
    Unknown,
    Failed,
    Unranked,
    Ranked {
        tier: String,
        division: Option<String>,
        lp: u32,
    },
}
impl LiveSnapshot {
    pub fn solo_rank(&self, uid: &str) -> SoloRank {
        self.solo_ranks.get(uid).cloned().unwrap_or_default()
    }
}
fn fetch(uid: &str, read: impl FnOnce(&str) -> Result<Value>) -> (SoloRank, bool) {
    match read(&format!("/lol-ranked/v1/ranked-stats/{uid}")) {
        Ok(v) if v.get("puuid").is_some_and(|id| !id.is_null() && id != "" && id != uid) => (SoloRank::Failed,false),
        Ok(v) => (parse(&v), false),
        Err(e) => (
            SoloRank::Failed,
            history::denied_status(
                e.downcast_ref::<reqwest::Error>()
                    .and_then(|e| e.status())
                    .map(|s| s.as_u16()),
            ),
        ),
    }
}

fn parse(v: &Value) -> SoloRank {
    queue_rank(v, "RANKED_SOLO_5x5")
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankFields {
    pub tier: String,
    pub division: Option<String>,
    pub lp: Option<u32>,
}
impl RankFields {
    // The existing Ranked variant requires a measured LP value.
    pub(super) fn legacy(&self) -> SoloRank {
        if self.tier == "UNRANKED" { return SoloRank::Unranked; }
        let Some(lp) = self.lp else { return SoloRank::Unknown; };
        SoloRank::Ranked { tier: self.tier.clone(), division: self.division.clone(), lp }
    }
}
pub(super) fn fields(v: &Value, key: &str) -> Option<RankFields> {
    v["queueMap"].get(key).into_iter()
        .chain(v["queues"].as_array().into_iter().flatten().filter(|q| q["queueType"] == key))
        .filter(|q| q.get("queueType").is_none_or(|t| t == key))
        .filter_map(parse_entry)
        .reduce(|a,b| if a.lp.is_none() && a.tier == b.tier && b.lp.is_some() { b } else { a })
}
pub(super) fn queue_rank(v: &Value, key: &str) -> SoloRank {
    fields(v, key).map_or(SoloRank::Unknown, |r| r.legacy())
}
fn parse_entry(q: &Value) -> Option<RankFields> {
    let tier = string(&q["tier"]).to_ascii_uppercase();
    let apex = match tier.as_str() {
        "UNRANKED" => return Some(RankFields { tier, division: None, lp: None }),
        "MASTER" | "GRANDMASTER" | "CHALLENGER" => true,
        "IRON" | "BRONZE" | "SILVER" | "GOLD" | "PLATINUM" | "EMERALD" | "DIAMOND" => false,
        _ => return None,
    };
    let division = [q["division"].as_str(), q["rank"].as_str()].into_iter().flatten()
        .map(str::to_ascii_uppercase)
        .find(|s| !apex && matches!(s.as_str(), "I" | "II" | "III" | "IV"));
    let lp = pick::number(&q["leaguePoints"]).and_then(|n| n.try_into().ok());
    Some(RankFields { tier, division, lp })
}

pub(super) type Shared = Arc<Mutex<Cache>>;
#[derive(Default)]
pub(super) struct Cache {
    generation: u64,
    frame: u64,
    retry: HashMap<String, (u8, Instant)>,
    pending: HashMap<String, thread::JoinHandle<()>>,
    values: HashMap<String, SoloRank>,
    fields: HashMap<String, RankFields>,
}
fn allowed(st: &history::State, g: u64, m: &MatchRecord, id: &str) -> bool {
    let Some((owner, region)) = &st.owner else {
        return false;
    };
    let Some((_, frame, seats)) = &st.roster_view else {
        return false;
    };
    if st.history_paused
        || st.generation != g
        || !core_model::same_platform(&region, &m.platform_id)
        || owner.is_empty()
        || frame.game_id != m.game_id
        || !core_model::same_platform(&frame.platform_id, &m.platform_id)
        || m.participants.iter().filter(|p| p.puuid == id).count() != 1
        || seats.len() != frame.participants.len()
        || st.rank_denied.contains(id)
        || !st.scope.as_ref().is_some_and(|(account, platform, game, ids)| {
            account == owner && core_model::same_platform(platform, region)
                && *game == frame.game_id && ids.iter().filter(|p| *p == id).count() == 1
        })
    {
        return false;
    }
    let mut rows = frame
        .participants
        .iter()
        .zip(seats)
        .filter(|(p, _)| p.puuid == id);
    let Some((p, seat)) = rows.next() else {
        return false;
    };
    rows.next().is_none()
        && matches!(seat.identity, SeatIdentity::Public | SeatIdentity::Pending)
        && roster::ordinary_id(id)
        && (p.platform_id.is_empty() || core_model::same_platform(&p.platform_id, &region))
        && st.privacy.live_current(region, id, &p.riot_name)
        && st.privacy.access(id).is_ok()
}
impl BridgeWorker {
    pub fn live_rank_fields(&self, game: &MatchRecord, id: &str) -> Option<RankFields> {
        let st = self.state.lock().unwrap();
        let ranks = self.commands.ranks.lock().unwrap();
        allowed(&st, ranks.generation, game, id).then(|| ranks.fields.get(id).cloned()).flatten()
    }
}
impl Cache {
    #[cfg(all(test, not(windows)))]
    pub(super) fn take_pending(&mut self) -> HashMap<String, thread::JoinHandle<()>> {
        std::mem::take(&mut self.pending)
    }

    pub(super) fn snapshot(
        &self,
        st: &history::State,
        m: &MatchRecord,
    ) -> HashMap<String, SoloRank> {
        if st.generation != self.generation {
            return HashMap::new();
        }
        self.values
            .iter()
            .filter(|(id, _)| allowed(st, self.generation, m, id))
            .map(|(id, r)| (id.clone(), r.clone()))
            .collect()
    }
    fn record(&mut self, uid: String, result: SoloRank, denied: bool, now: Instant) {
        if !denied && matches!(result, SoloRank::Unknown | SoloRank::Failed) {
            let attempt = self.retry.remove(&uid).map_or(0, |(n, _)| n);
            if let Some(delay) = [15, 60, 180].get(attempt as usize) {
                self.retry.insert(
                    uid.clone(),
                    (attempt + 1, now + Duration::from_secs(*delay)),
                );
            }
        } else {
            self.retry.remove(&uid);
        }
        self.values.insert(uid, result);
    }
    fn next(
        &mut self,
        g: u64,
        m: &MatchRecord,
        now: Instant,
        st: &history::State,
    ) -> Option<String> {
        if st.generation != g {
            return None;
        }
        let frame = st.roster_view.as_ref()?.0;
        if self.generation != g {
            self.frame = frame;
            self.generation = g;
            self.pending.clear();
            self.values.clear();
            self.fields.clear();
            self.retry.clear();
        } else if self.frame != frame {
            self.frame = frame;
            self.values.retain(|id, _| allowed(st, g, m, id));
            self.fields.retain(|id, _| self.values.contains_key(id));
            self.retry.retain(|id, _| self.values.contains_key(id));
        }
        self.pending.retain(|_, h| !h.is_finished());
        if m.platform_id.trim().is_empty()
            || m.platform_id.eq_ignore_ascii_case("DEMO")
            || m.participants.len() > 32
        {
            return None;
        }
        let uid = m
            .participants
            .iter()
            .filter(|p| !self.pending.contains_key(&p.puuid) && allowed(st, g, m, &p.puuid))
            .filter(|p| {
                !self.values.contains_key(&p.puuid)
                    || self.retry.get(&p.puuid).is_some_and(|(_, t)| now >= *t)
            })
            .min_by_key(|p| self.values.contains_key(&p.puuid))?
            .puuid
            .clone();

        Some(uid)
    }
}
// League endpoints use the platform host. SUMMARY uses a regional cluster.
pub(super) fn league_host(platform: &str) -> Option<String> {
    let code = platform.trim().to_ascii_uppercase();
    let shard = match riot_code(&code) {
        "NA1" => "na", "BR1" => "br", "LA1" => "lan", "LA2" => "las",
        "OC1" => "oce", "EUW1" => "euw", "TR1" => "tr", "JP1" => "jp",
        "PBE1" => "pbe",
        "KR" | "RU" | "PH2" | "SG2" | "TH2" | "TW2" | "VN2" => &code,
        _ => return sgp_base_url(platform),
    };
    Some(format!("https://{}-red.lol.sgp.pvp.net",shard.to_ascii_lowercase()))
}

#[test]
fn rank_uses_platform_route() {
    assert_eq!(league_host("HN1"),sgp_base_url("HN1"));
    assert_eq!(league_host("NA1").as_deref(),Some("https://na-red.lol.sgp.pvp.net"));
    assert_eq!(league_host("TW2").as_deref(),Some("https://tw2-red.lol.sgp.pvp.net"));
    assert_eq!(league_host("unknown"),None);
}
pub(super) fn regional_rank(client: &SgpClient, uid: &str) -> Result<Value> {
    let s = &client.session;
    if s.expires_at <= now() || s.sgp_token.is_empty()
        || !roster::ordinary_id(uid)
    { return Err("段位会话不可用".into()); }
    #[cfg(not(test))]
    let host = league_host(&s.platform_id).ok_or("未知区服")?;
    #[cfg(test)]
    let host = client.base(&s.platform_id)?;
    let response = client.http.get(format!("{host}/leagues-ledge/v2/rankedStats/puuid/{uid}"))
        .timeout(Duration::from_secs(3)).bearer_auth(&s.sgp_token).send()?;
    if response.status().as_u16() == 429 {
        return Err(history::RetryAt(history::retry_at(&response)).into());
    }
    let v: Value = response.error_for_status()?.json()?;
    if !profile_source::local_region(&v, &s.platform_id) { return Err("段位区服不匹配".into()); }
    Ok(v)
}

pub(super) struct Loader {
    cache: Shared,
}
impl Loader {
    pub(super) fn new(cache: Shared) -> Self {
        Self { cache }
    }
    pub(super) fn tick(&mut self, c: &LcuClient, s: &SessionCache, state: &history::Shared, g: u64, m: &MatchRecord) {
        if cfg!(test) {
            return;
        }
        self.dispatch_with_session(c, state, g, m, Some(s));
    }
    #[cfg(all(test, not(windows)))]
    pub(super) fn dispatch(&mut self, c: &LcuClient, state: &history::Shared, g: u64, m: &MatchRecord) {
        self.dispatch_with_session(c, state, g, m, None);
    }
    fn dispatch_with_session(
        &mut self,
        c: &LcuClient,
        state: &history::Shared,
        g: u64,
        m: &MatchRecord,
        regional: Option<&SessionCache>,
    ) {
        loop {
            let guard = state.lock().unwrap();
            if guard.generation != g {
                return;
            }
            let Some(uid) = self
                .cache
                .lock()
                .unwrap()
                .next(g, m, Instant::now(), &guard)
            else {
                return;
            };
            let prefer = guard.prefer_sgp;
            let connection = guard.connection;
            let owner = guard.owner.clone();
            let own = owner.as_ref().is_some_and(|(id, _)| id == &uid);
            let lease = guard.privacy.history_lease(&uid);
            let Some(session) = guard
                .privacy
                .current()
                .filter(|s| Arc::ptr_eq(&s.active, &c.active))
                .cloned()
            else {
                return;
            };
            let regional = regional.filter(|s| owner.as_ref().is_some_and(|(id, region)|
                id == &s.puuid && core_model::same_platform(region, &s.platform_id))).cloned();
            let m = m.clone();
            let started = Instant::now();
            drop(guard);
            let cache = self.cache.clone();
            let state = state.clone();
            self.cache.lock().unwrap().pending.insert(
                uid.clone(),
                thread::spawn(move || {
                    let current = |st: &history::State| {
                        st.connection == connection
                            && st.owner == owner
                            && (own || st.privacy.history_lease(&uid) == lease)
                            && st
                                .privacy
                                .current()
                                .is_some_and(|c| Arc::ptr_eq(c, &session))
                            && !st.privacy.revoked_since(&uid, started)
                            // A name arriving for a different participant must
                            // not discard this player's in-flight rank.
                            && st.roster_view.as_ref().is_some_and(|(_, live, _)| {
                                live.game_id == m.game_id
                                    && core_model::same_platform(&live.platform_id, &m.platform_id)
                                    && allowed(st, g, live, &uid)
                            })
                    };
                    if !current(&state.lock().unwrap()) {
                        return;
                    }
                    let mut known = None;
                    let read = |path: &str| {
                        let local = || -> Result<Value> {
                            if !current(&state.lock().unwrap()) { return Err("对局已变化".into()); }
                            let row = session.read(path)?;
                            if !profile_source::local_region(&row, &session.c.platform_id) {
                                return Err("段位区服不匹配".into());
                            }
                            if prefer || fields(&row, "RANKED_SOLO_5x5").is_some() { Ok(row) }
                            else { Err("缺少段位".into()) }
                        };
                        let Some(s) = regional.as_ref().filter(|s| s.expires_at > now()
                            && !s.sgp_token.is_empty() && sgp_base_url(&s.platform_id).is_some()) else { return local() };
                        routes::first(prefer, || {
                            if !current(&state.lock().unwrap()) { return Err("对局已变化".into()); }
                            let row = regional_rank(&SgpClient::new(s.clone())?, &uid)?;
                            if prefer && fields(&row, "RANKED_SOLO_5x5").is_none() { return Err("缺少段位".into()); }
                            Ok(row)
                        }, local)
                    };
                    let (result, denied) = fetch(&uid, |path| {
                        let row = read(path)?;
                        if roster::consistent_ids(&row, &uid) && player_search::disclosed(&row)
                            && row.get("puuid").is_none_or(|p| p.is_null() || p == "" || p == &uid)
                        {
                            known = fields(&row, "RANKED_SOLO_5x5");
                        } else { return Err("段位身份不匹配".into()); }
                        Ok(row)
                    });
                    let mut guard = state.lock().unwrap();
                    if !current(&guard) {
                        return;
                    }
                    if denied {
                        guard.rank_denied.insert(uid.clone());
                    } else {
                        let mut ranks = cache.lock().unwrap();
                        if let Some(fields) = known { ranks.fields.insert(uid.clone(), fields); }
                        ranks.record(uid, result, denied, Instant::now());
                        drop(ranks);
                        drop(guard);
                        notify_live(&state);
                    }
                }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn alternate_rank_fields_and_pending_roster() {
        let payload = json!({"queueMap":{"RANKED_SOLO_5x5":{}},
            "queues":[{"queueType":"RANKED_SOLO_5x5","tier":"GOLD","rank":"II","leaguePoints":"53"}]});
        let rank = parse(&payload);
        assert!(matches!(rank, SoloRank::Ranked { lp: 53, .. }));
        let players: Vec<_> = (0..10).map(|i|json!({"puuid":format!("player-{i}"),"gameName":"Visible"})).collect();
        let m = roster::parse("HN1", &json!({"gameId":1,"myTeam":players}), true);
        let mut st = ready(&m, 1);
        for seat in &mut st.roster_view.as_mut().unwrap().2 { seat.identity = SeatIdentity::Pending; }
        let mut cache = Cache::default();
        while let Some(id) = cache.next(1, &m, Instant::now(), &st) {
            cache.record(id, rank.clone(), false, Instant::now());
        }
        assert_eq!(cache.snapshot(&st, &m).len(), 10);
    }
    #[test]
    fn solo_only() {
        let rank = |q: Value| parse(&json!({"queueMap":{"RANKED_SOLO_5x5":q}}));
        assert_eq!(
            rank(json!({"tier":"GOLD","division":"III","leaguePoints":0})),
            SoloRank::Ranked {
                tier: "GOLD".into(),
                division: Some("III".into()),
                lp: 0
            }
        );
        assert_eq!(
            rank(json!({"tier":"MASTER","leaguePoints":420})),
            SoloRank::Ranked {
                tier: "MASTER".into(),
                division: None,
                lp: 420
            }
        );
        assert_eq!(rank(json!({"tier":"UNRANKED"})), SoloRank::Unranked);
        assert_eq!(
            rank(json!({"tier":"GOLD","division":"I"})),
            SoloRank::Unknown
        );
        assert_eq!(
            parse(&json!({"queueMap":{"RANKED_FLEX_SR":{"tier":"UNRANKED"}}})),
            SoloRank::Unknown
        );
        assert_eq!(LiveSnapshot::default().solo_rank("p"), SoloRank::NotLoaded);
    }
    fn ready(m: &MatchRecord, g: u64) -> history::State {
        let c = LcuClient::new(config("1", "fixture", "HN1").unwrap()).unwrap();
        let mut st = history::State::default();
        st.owner = Some(("me".into(), "HN1".into()));
        st.generation = g;
        st.scope = Some(scope("me", m));
        st.privacy.bind(&c);
        st.privacy.roster(m);
        st.roster_view = Some((
            1,
            m.clone(),
            m.participants
                .iter()
                .map(|_| LiveSeat {
                    identity: SeatIdentity::Public,
                    is_self: false,
                })
                .collect(),
        ));
        for p in &m.participants {
            st.privacy.seed_public(&p.puuid);
            st.privacy.seed_visible(&p.puuid);
        }
        st
    }
    #[test]
    fn confirmed_rank_survives_another_seat_refresh() {
        let (m, _) = roster::parse_live(
            "HN1",
            &json!({"myTeam":[{"puuid":"p","gameName":"Player"}]}),
            true,
            None,
        );
        let mut st = ready(&m, 1);
        let mut cache = Cache::default();
        let now = Instant::now();
        assert_eq!(cache.next(1, &m, now, &st).as_deref(), Some("p"));
        cache.record("p".into(), SoloRank::Unranked, false, now);
        st.roster_view.as_mut().unwrap().0 = 2;
        st.roster_view.as_mut().unwrap().1.participants[0].champion_id = 99;
        let later = now + Duration::from_secs(2);
        assert!(cache.next(1, &m, later, &st).is_none());
        assert_eq!(cache.snapshot(&st, &m).len(), 1);
        st.rank_denied.insert("p".into());
        st.roster_view.as_mut().unwrap().0 = 3;
        assert!(cache.next(1, &m, later, &st).is_none());
        assert!(cache.values.is_empty());
    }
    #[test]
    fn revoke_before_fetch_and_snapshot() {
        let (m, seats) = roster::parse_live(
            "HN1",
            &json!({"myTeam":[{"puuid":"p","gameName":"Player"}]}),
            true,
            None,
        );
        let mut st = ready(&m, 1);
        st.roster_view = Some((1, m.clone(), seats));
        let mut cache = Cache::default();
        let now = Instant::now();
        assert_eq!(cache.next(1, &m, now, &st).as_deref(), Some("p"));
        cache.record("p".into(), SoloRank::Unranked, false, now);
        assert_eq!(cache.snapshot(&st, &m).len(), 1);
        let blocked = |st: &history::State| {
            assert!(cache.snapshot(st, &m).is_empty());
            assert!(Cache::default().next(1, &m, now, st).is_none());
        };
        st.roster_view.as_mut().unwrap().0 = 2;
        assert_eq!(cache.snapshot(&st, &m).len(), 1);
        st.roster_view.as_mut().unwrap().0 = 1;
        st.rank_denied.insert("p".into());
        blocked(&st);
        st.rank_denied.clear();
        st.history_paused = true;
        blocked(&st);
        st.history_paused = false;
        st.roster_view.as_mut().unwrap().2[0].identity = SeatIdentity::Hidden;
        blocked(&st);
        st = ready(&m, 1);
        st.owner.as_mut().unwrap().1 = "HN2".into();
        blocked(&st);
        for code in [401, 403] {
            st = ready(&m, 1);
            st.deny("p", code, 0);
            assert!(allowed(&st, 1, &m, "p"));
        }
        st = ready(&m, 2);
        blocked(&st);
        st = ready(&m, 1);
        st.privacy.invalidate();
        blocked(&st);
        let c = LcuClient::new(config("1", "fixture", "HN1").unwrap()).unwrap();
        st.privacy.bind(&c);
        st.privacy.roster(&m);
        assert!(allowed(&st, 1, &m, "p"));
        st.privacy.seed_public("p");
        assert!(allowed(&st, 1, &m, "p"));
        st.owner.as_mut().unwrap().0 = "p".into();
        st.scope = Some(scope("p", &m));
        assert!(allowed(&st, 1, &m, "p"));
    }
    #[test]
    fn reveal_denial_and_owner_change() {
        let mut data = json!({"gameId":52,"myTeam":[],"theirTeam":[{"puuid":"p","gameName":"Player","nameVisibilityType":"HIDDEN"}]});
        let mut cache = Cache::default();
        let t = Instant::now();
        let st = history::State::default();
        let hidden = roster::parse("HN1", &data, true);
        assert!(cache.next(1, &hidden, t, &st).is_none());
        data["theirTeam"][0]["nameVisibilityType"] = json!("VISIBLE");
        let shown = roster::parse("HN1", &data, true);
        assert_ne!(scope("one", &hidden), scope("one", &shown));
        let st = ready(&shown, 2);
        let uid = cache.next(2, &shown, t, &st).unwrap();
        let (denied, _) = fetch(&uid, |path| {
            assert_eq!(path, "/lol-ranked/v1/ranked-stats/p");
            Err("403".into())
        });
        assert_eq!(denied, SoloRank::Failed);
        cache.record(uid, denied, true, t);
        assert!(
            cache
                .next(2, &shown, t + Duration::from_secs(999), &st)
                .is_none()
        );
        assert_ne!(scope("one", &shown), scope("two", &shown));
        assert!(cache.snapshot(&st, &hidden).is_empty());
        let st = ready(&hidden, 3);
        assert!(cache.next(3, &hidden, t, &st).is_none());
        assert!(cache.values.is_empty());
    }

    #[test]
    fn retry_order() {
        let mut m = roster::parse(
            "HN1",
            &json!({"myTeam":[{"puuid":"a","gameName":"Alpha"},{"puuid":"b","gameName":"Bravo"}]}),
            true,
        );
        let key = scope("me", &m);
        m.participants.reverse();
        assert_eq!(scope("me", &m), key);
        let mut c = Cache::default();
        let t = Instant::now();
        let st = ready(&m, 1);
        for (secs, id) in [
            (0, "b"),
            (0, "a"),
            (14, ""),
            (15, "b"),
            (75, "b"),
            (255, "b"),
            (999, ""),
        ] {
            let now = t + Duration::from_secs(secs);
            let uid = c.next(1, &m, now, &st).unwrap_or_default();
            assert_eq!(uid, id);
            if !uid.is_empty() {
                c.record(
                    uid,
                    if id == "a" {
                        SoloRank::Unranked
                    } else if secs == 0 {
                        SoloRank::Failed
                    } else {
                        SoloRank::Unknown
                    },
                    false,
                    now,
                );
            }
        }
        assert!(matches!(
            parse(
                &json!({"queues":[{"queueType":"RANKED_SOLO_5x5","tier":"Gold","division":"ii","leaguePoints":10}]})
            ),
            SoloRank::Ranked { .. }
        ));
    }
}

#[test]
fn incomplete_rank() {
    use serde_json::json;
    let partial = parse_entry(&json!({"tier":"GOLD"})).unwrap();
    assert_eq!((partial.tier.as_str(),partial.division,partial.lp), ("GOLD",None,None));
    assert_eq!(parse_entry(&json!({"tier":"DIAMOND","leaguePoints":"007"})).unwrap().lp, Some(7));
}
