use super::*;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchCardPreview {
    pub platform: String,
    pub puuid: String,
    pub profile_icon_id: Option<i64>,
    pub level: Option<u32>,
    pub private: Option<bool>,
    pub last_game_date: Option<i64>,
    pub top_champions: Vec<i64>,
    pub retry_at: Option<Instant>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchEvent {
    SearchPreview(SearchCardPreview),
}

type Key = (String, String);
fn key(platform: &str, id: &str) -> Key {
    (canonical_platform_key(platform), id.into())
}

#[derive(Default)]
pub(super) struct Cards {
    archive: Arc<std::sync::Mutex<Option<Archive>>>,
    hidden: HashSet<Key>,
    pending: HashSet<(u64, Key)>,
    ready: Vec<(u64, SearchCardPreview)>,
}

impl Cards {
    pub(super) fn remember(&mut self, p: &mut Player) {
        let k = key(&p.platform, &p.puuid);
        if self.hidden.contains(&k) && p.private.is_none() {
            p.private = Some(true);
        }
        match p.private {
            Some(true) => {
                p.last_game_date = None;
                self.hidden.insert(k);
            }
            Some(false) => {
                self.hidden.remove(&k);
            }
            None => (),
        }
    }
}

impl BridgeWorker {
    /// Drain completed cards after on_history_ready. Merge only populated fields.
    pub fn pending_search_events(&self) -> impl Iterator<Item = SearchEvent> {
        let mut st = self.state.lock().unwrap();
        std::mem::take(&mut st.search.previews.ready)
            .into_iter()
            .filter(|(generation, p)| {
                *generation == st.generation
                    && st.owner.is_some()
                    && st.privacy.current().is_some()
                    && (p.private == Some(true) || !hidden(&st, &key(&p.platform, &p.puuid)))
            })
            .map(|(_, p)| SearchEvent::SearchPreview(p))
            .collect::<Vec<_>>()
            .into_iter()
    }
}

fn hidden(st: &history::State, k: &Key) -> bool {
    st.search.previews.hidden.contains(k)
        || st.privacy.public(&k.1) == Some(false)
        || st.privacy.manual_access(&k.1).is_err()
        || st.denied.contains(&k.1)
}

pub(crate) struct Preview {
    generation: u64,
    connection: u64,
    owner: String,
    client: Arc<LcuClient>,
    platform: String,
    key: Key,
}

impl CommandSender {
    pub fn send_preview(&self, platform: &str, puuid: &str) -> Outcome<()> {
        let state = self.preview_state.upgrade().ok_or(Stale)?;
        let queue = self.pages.as_ref().ok_or(Stale)?;
        let mut st = state.lock().unwrap();
        let client = st.privacy.current().cloned().ok_or(Stale)?;
        let (owner, region) = st.owner.clone().ok_or(Stale)?;
        if !same_platform(&region, &client.c.platform_id)
            || !reachable(&region, platform)
            || !profile_source::identity(puuid)
            || !puuid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Invalid);
        }
        let key = key(platform, puuid);
        let generation = st.generation;
        if hidden(&st, &key) || !st.search.previews.pending.insert((generation, key.clone())) {
            return Ok(());
        }
        let request = Preview {
            generation,
            connection: st.connection,
            owner,
            client,
            platform: platform.into(),
            key: key.clone(),
        };
        if let Err(e) = queue.try_send(older::Work::Preview(request)) {
            st.search.previews.pending.remove(&(generation, key));
            return Err(match e {
                mpsc::TrySendError::Full(_) => Busy,
                mpsc::TrySendError::Disconnected(_) => Stale,
            });
        }
        Ok(())
    }
}

impl Preview {
    fn current(&self, st: &history::State) -> bool {
        st.generation == self.generation
            && st.connection == self.connection
            && st.owner.as_ref().is_some_and(|(id, r)| {
                id == &self.owner && same_platform(r, &self.client.c.platform_id)
            })
            && st
                .privacy
                .current()
                .is_some_and(|c| Arc::ptr_eq(c, &self.client))
            && self.client.ensure_active().is_ok()
            && !hidden(st, &self.key)
    }

    pub(crate) fn run(self, db: Option<Storage>, state: &history::Shared) {
        let result = self.load(db, state);
        let mut st = state.lock().unwrap();
        st.search
            .previews
            .pending
            .remove(&(self.generation, self.key.clone()));
        if let Some(p) = result
            && self.current(&st)
        {
            if p.private == Some(true) {
                st.search.previews.hidden.insert(self.key);
            }
            st.search.previews.ready.push((self.generation, p));
            let wake = st.search.wake.clone();
            drop(st);
            if let Some(wake) = wake {
                wake();
            }
        }
    }

    fn check_sgp(&self, st: &history::State) -> Outcome<()> {
        if !self.current(st) {
            Err(Stale)
        } else if st.cooling_down() {
            Err(RateLimited)
        } else {
            Ok(())
        }
    }

    fn fetch_summary(
        &self,
        state: &history::Shared,
        token: &str,
        alternate: impl FnOnce() -> Option<String>,
        mut fetch: impl FnMut(&str) -> Outcome<()>,
    ) -> Outcome<()> {
        self.check_sgp(&state.lock().unwrap())?;
        let result = fetch(token);
        if matches!(result, Err(Unauthorized | Forbidden)) {
            self.check_sgp(&state.lock().unwrap())?;
            if let Some(token) = alternate() {
                self.check_sgp(&state.lock().unwrap())?;
                return fetch(&token);
            }
        }
        result
    }

    fn load(&self, db: Option<Storage>, state: &history::Shared) -> Option<SearchCardPreview> {
        let local = same_platform(&self.platform, &self.client.c.platform_id);
        let (prefer, index) = {
            let st = state.lock().unwrap();
            if !self.current(&st) {
                return None;
            }
            (st.prefer_sgp || !local, st.search.previews.archive.clone())
        };
        let mut card = SearchCardPreview {
            platform: self.platform.clone(),
            puuid: self.key.1.clone(),
            ..Default::default()
        };
        let (mut stats, cache) = {
            let mut slot = index.lock().unwrap();
            if slot.is_none() {
                *slot = db.map(|db| Archive {
                    db,
                    stamp: None,
                    players: HashMap::new(),
                });
            }
            if let Some(index) = slot.as_mut() {
                let stats = index.lookup(&self.key);
                if stats.latest.is_some() && !stats.heroes.is_empty() {
                    return Some(stats.finish(card));
                }
                let cache = prefer
                    .then(|| index.db.load_valid_session_cache(now()).ok().flatten())
                    .flatten();
                (stats, cache)
            } else {
                (Stats::default(), None)
            }
        };
        let cache = cache.filter(|s| {
            s.puuid == self.owner
                && same_platform(&s.platform_id, &self.client.c.platform_id)
                && !s.sgp_token.trim().is_empty()
                && sgp_base_url(&self.platform).is_some()
        });
        if let Some(mut sgp) = cache.and_then(|s| SgpClient::new(s).ok()) {
            sgp.lcu = Some(self.client.clone());
            let url = format!(
                "{}/match-history-query/v1/products/lol/player/{}/SUMMARY",
                sgp.base(&self.platform).ok()?,
                card.puuid
            );
            // Read an explicit privacy denial before retrying a rejected credential.
            let fetch = |token: &str| -> Outcome<()> {
                let response = sgp
                    .http
                    .get(&url)
                    .query(&older::params(0, 5))
                    .bearer_auth(token)
                    .send()
                    .map_err(|_| Unavailable)?;
                if response.status().as_u16() == 429 {
                    let mut st = state.lock().unwrap();
                    if self.current(&st) {
                        st.summary_retry = st.summary_retry.max(Some(history::retry_at(&response)));
                    }
                    return Err(RateLimited);
                }
                decode(response, &card, &mut stats, false)
            };
            let result = self.fetch_summary(
                state, &sgp.session.sgp_token, || self.client.entitlements_token().ok(), fetch,
            );
            match result {
                Ok(()) => return stats.any(card),
                Err(RateLimited) => {
                    card.retry_at = Some(state.lock().unwrap().summary_retry.unwrap_or_else(Instant::now));
                    return Some(stats.finish(card));
                }
                Err(Hidden) => return Some(card.hidden()),
                Err(Forbidden | Unauthorized | Stale) => return None,
                _ => (),
            }
        }
        if local {
            for mastery in [false, true] {
                {
                    let st = state.lock().unwrap();
                    if !self.current(&st) {
                        return None;
                    }
                    if st.search.retry.is_some_and(|t| t > Instant::now()) {
                        card.retry_at = st.search.retry;
                        break;
                    }
                }
                let c = &self.client;
                let scheme = if cfg!(test) { "http" } else { "https" };
                let base = format!("{scheme}://127.0.0.1:{}", c.c.port);
                let req = if mastery {
                    c.http
                        .post(format!(
                            "{base}/lol-champion-mastery/v1/{}/champion-mastery/top?count=3",
                            card.puuid
                        ))
                        .json(&serde_json::json!({"skipCache":false}))
                } else {
                    c.http.get(format!(
                        "{base}/lol-match-history/v1/products/lol/{}/matches?begIndex=0&endIndex=4",
                        card.puuid
                    ))
                };
                let Ok(response) = req.basic_auth("riot", Some(&c.c.password)).send() else {
                    continue;
                };
                if response.status().as_u16() == 429 {
                    let mut st = state.lock().unwrap();
                    if self.current(&st) {
                        st.search.retry = st.search.retry.max(Some(history::retry_at(&response)));
                        card.retry_at = st.search.retry;
                    }
                    break;
                }
                match decode(response, &card, &mut stats, mastery) {
                    Err(Hidden) => return Some(card.hidden()),
                    Err(Forbidden | Unauthorized | Stale) => return None,
                    _ if !stats.heroes.is_empty() => break,
                    _ => (),
                }
            }
        }
        stats.any(card)
    }
}

impl SearchCardPreview {
    fn hidden(mut self) -> Self {
        self.private = Some(true);
        self.last_game_date = None;
        self.top_champions.clear();
        self
    }
}

// Storage exposes participants only via get_match_detail. Share the scan across
// cards, using the same SQLite connection for both data_version observations.
struct Archive {
    db: Storage,
    stamp: Option<(u64, i64)>,
    players: HashMap<Key, Stats>,
}
impl Archive {
    fn lookup(&mut self, target: &Key) -> Stats {
        let stamp = self.db.change_stamp().ok();
        if stamp.is_none() || stamp != self.stamp {
            self.players.clear();
            self.stamp = stamp;
            let Ok(matches) = self.db.list_matches() else {
                self.stamp = None;
                return Stats::default();
            };
            for m in matches {
                let Ok(Some(game)) = self.db.get_match_detail(&m.platform_id, m.game_id) else {
                    self.stamp = None;
                    continue;
                };
                for p in game.participants {
                    if !p.puuid.is_empty()
                        && (p.platform_id.is_empty()
                            || same_platform(&p.platform_id, &m.platform_id))
                    {
                        self.players
                            .entry(key(&m.platform_id, &p.puuid))
                            .or_default()
                            .add(m.game_creation, p.champion_id);
                    }
                }
            }
        }
        self.players.get(target).cloned().unwrap_or_default()
    }
}

#[derive(Default, Clone)]
struct Stats {
    latest: Option<i64>,
    heroes: HashMap<i64, (usize, i64)>,
}
impl Stats {
    fn add(&mut self, date: i64, id: i64) {
        let date = activity_millis(date);
        self.latest = self.latest.max(date);
        if id > 0 {
            let entry = self.heroes.entry(id).or_default();
            entry.0 += 1;
            entry.1 = entry.1.max(date.unwrap_or_default());
        }
    }
    fn any(self, card: SearchCardPreview) -> Option<SearchCardPreview> {
        (card.retry_at.is_some() || self.latest.is_some() || !self.heroes.is_empty()).then(|| self.finish(card))
    }
    fn finish(self, mut card: SearchCardPreview) -> SearchCardPreview {
        let mut rows: Vec<_> = self.heroes.into_iter().collect();
        rows.sort_unstable_by_key(|&(id, rank)| (std::cmp::Reverse(rank), id));
        card.top_champions = rows.into_iter().take(3).map(|r| r.0).collect();
        card.last_game_date = self.latest;
        card
    }
}

fn career_hidden(v: &Value) -> bool {
    v["private"] == true || v["isPrivate"] == true
        || ["privacy", "profilePrivacy", "visibility", "errorCode"].iter().any(|k| {
            matches!(v[*k].as_str(), Some("PRIVATE" | "HIDDEN" | "PROFILE_PRIVATE"))
        })
}

fn decode(
    response: reqwest::blocking::Response,
    card: &SearchCardPreview,
    stats: &mut Stats,
    mastery: bool,
) -> Outcome<()> {
    let status = response.status().as_u16();
    let v: Value = response.json().unwrap_or_default();
    if career_hidden(&v) || career_hidden(&v["games"]) || career_hidden(&v["account"])
    {
        return Err(Hidden);
    }
    match status {
        200 => (),
        401 => return Err(Unauthorized),
        403 => return Err(Forbidden),
        _ => return Err(Unavailable),
    }
    for row in [&v, &v["games"]] {
        if !profile_source::local_region(row, &card.platform)
            || row.get("puuid").is_some_and(|id| id != &card.puuid)
        {
            return Err(Stale);
        }
    }
    if mastery {
        for (i, row) in v.as_array().ok_or(Malformed)?.iter().enumerate() {
            if !profile_source::local_region(row, &card.platform)
                || row.get("puuid").is_some_and(|id| id != &card.puuid)
            {
                return Err(Stale);
            }
            if career_hidden(row) {
                return Err(Hidden);
            }
            if let Some(id) = positive(&row["championId"]) {
                stats.heroes.entry(id).or_insert((1, -(i as i64)));
            }
        }
        return Ok(());
    }
    let rows = v["games"]
        .as_array()
        .or_else(|| v["games"]["games"].as_array())
        .ok_or(Malformed)?;
    for raw in rows {
        let game = raw.get("json").or_else(|| raw.get("info")).unwrap_or(raw);
        if ![raw, game]
            .iter()
            .all(|v| profile_source::local_region(v, &card.platform))
        {
            continue;
        }
        if career_hidden(raw) || career_hidden(game) {
            return Err(Hidden);
        }
        let identity = game["participantIdentities"]
            .as_array()
            .and_then(|ids| ids.iter().find(|i| i["player"]["puuid"] == card.puuid));
        if let Some(i) = identity {
            if career_hidden(i) || career_hidden(&i["player"]) {
                return Err(Hidden);
            }
            if !profile_source::local_region(&i["player"], &card.platform)
                || !roster::consistent_ids(&i["player"], &card.puuid)
            {
                continue;
            }
        }
        let mut participants = game["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| {
                p["puuid"] == card.puuid
                    || (p["puuid"].is_null()
                        && identity.is_some_and(|i| {
                            positive(&i["participantId"])
                                .is_some_and(|n| positive(&p["participantId"]) == Some(n))
                        }))
            });
        let Some(p) = participants.next() else {
            continue;
        };
        if participants.next().is_some()
            || !profile_source::local_region(p, &card.platform)
            || !roster::consistent_ids(p, &card.puuid)
        {
            continue;
        }
        if career_hidden(p) {
            return Err(Hidden);
        }
        stats.add(
            positive(&game["gameCreation"]).unwrap_or_default(),
            positive(&p["championId"]).unwrap_or_default(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const SUMMARY: &str =
        "/match-history-query/v1/products/lol/player/other/SUMMARY?startIndex=0&count=5";
    const LCU: &str = "/lol-match-history/v1/products/lol/other/matches?begIndex=0&endIndex=4";
    const MASTERY: &str = "/lol-champion-mastery/v1/other/champion-mastery/top?count=3";

    fn fixture(
        script: Vec<(&'static str, u16, Value)>,
    ) -> (BridgeWorker, mpsc::Receiver<older::Work>) {
        let (mut w, rx) = older::tests::fixture();
        w.state = super::super::tests::regional_server("HN1", script);
        w.commands.preview_state = Arc::downgrade(&w.state);
        (w, rx)
    }
    fn send(w: &BridgeWorker, r: &str) {
        assert!(
            w.commands
                .send(Command::SearchCardPreview {
                    platform: r.into(),
                    puuid: "other".into()
                })
                .is_ok()
        );
    }
    fn take(rx: &mpsc::Receiver<older::Work>) -> Preview {
        let older::Work::Preview(p) = rx.try_recv().unwrap() else {
            panic!()
        };
        p
    }
    fn db() -> Storage {
        let db = Storage::open(":memory:").unwrap();
        db.save_session_cache(&SessionCache {
            puuid: "owner".into(),
            platform_id: "HN1".into(),
            sgp_token: "league".into(),
            expires_at: now() + 60000,
            updated_at: now(),
        })
        .unwrap();
        db
    }
    #[test]
    fn archive_dedup_wake_and_stale() {
        let (w, rx) = fixture(vec![]);
        let (tx, wakes) = mpsc::channel();
        w.on_history_ready(move || tx.send(()).unwrap());
        let mut db = db();
        for (game_id, champion_id) in [(1, 7), (2, 3), (3, 7), (4, 8), (5, 9)] {
            db.upsert_match(
                &MatchRecord {
                    game_id,
                    game_creation: 1700000000000 + game_id * 1000,
                    platform_id: if game_id == 5 { "HN10" } else { "HN1" }.into(),
                    participants: vec![ParticipantRecord {
                        puuid: "other".into(),
                        champion_id,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        }
        send(&w, "HN1");
        send(&w, "CN_HN1");
        take(&rx).run(Some(db), &w.state);
        assert!(rx.try_recv().is_err());
        wakes.try_recv().unwrap();
        let SearchEvent::SearchPreview(p) = w.pending_search_events().next().unwrap();
        assert_eq!(
            (p.top_champions, p.last_game_date),
            (vec![7, 8, 3], Some(1700000004000))
        );
        send(&w, "HN1");
        let req = take(&rx);
        {
            let mut st = w.state.lock().unwrap();
            st.owner = None;
            st.reset();
        }
        req.run(None, &w.state);
        assert!(w.pending_search_events().next().is_none() && wakes.try_recv().is_err());
    }
    #[cfg(not(windows))]
    #[test]
    fn alternate_token_and_rank() {
        for status in [401, 403] {
            let rows:Vec<_>=[11,22,33,11,22].into_iter().enumerate().map(|(i,id)|json!({"json":{"gameCreation":1700000000+i,"participants":[{"puuid":"peer","championId":9},{"puuid":"other","championId":id}]}})).collect();
            let (w, rx) = fixture(vec![
                (SUMMARY, status, json!({})),
                (
                    "/entitlements/v1/token",
                    200,
                    json!({"accessToken":"alternate"}),
                ),
                (SUMMARY, 200, json!({"games":rows})),
            ]);
            send(&w, "NJ100");
            take(&rx).run(Some(db()), &w.state);
            let SearchEvent::SearchPreview(p) = w.pending_search_events().next().unwrap();
            assert_eq!(
                (p.top_champions, p.last_game_date),
                (vec![22, 11, 33], Some(1700000004000))
            );
        }
    }
    #[test]
    fn explicit_denial_stops_before_token_retry() {
        let (w, rx) = fixture(vec![(SUMMARY, 403, json!({"errorCode":"PRIVATE"}))]);
        send(&w, "HN10");
        take(&rx).run(Some(db()), &w.state);
        let SearchEvent::SearchPreview(p) = w.pending_search_events().next().unwrap();
        assert_eq!(p.private, Some(true));
        assert!(p.top_champions.is_empty() && p.last_game_date.is_none());
    }
    #[test]
    fn full_queue_allows_same_request_after_drain() {
        let (w, rx) = fixture(vec![]);
        send(&w, "HN1");
        send(&w, "NJ100");
        assert_eq!(w.commands.send_preview("HN10", "other"), Err(Busy));
        take(&rx);
        send(&w, "HN10");
        take(&rx);
        assert_eq!(take(&rx).platform, "HN10");
        drop(rx);
        assert_eq!(w.commands.send_preview("HN1", "another"), Err(Stale));
    }
    #[test]
    fn cooldown_and_hidden() {
        let (w, rx) = fixture(vec![
            (SUMMARY, 429, json!({})),
            (SUMMARY, 401, json!({})),
            ("/entitlements/v1/token", 200, json!({"accessToken":"alternate"})),
            (SUMMARY, 200, json!({"games":[{"gameCreation":1700000000,
                "participants":[{"puuid":"other","unnamed":true,"championId":77}]}]})),
        ]);
        send(&w, "NJ100");
        let concurrent = take(&rx);
        let result = concurrent.fetch_summary(&w.state, "league", || {
            // Request B receives 429 while A obtains its alternate token.
            send(&w, "HN10");
            take(&rx).run(Some(db()), &w.state);
            Some("alternate".into())
        }, |token| {
            assert_eq!(token, "league");
            Err(Unauthorized)
        });
        assert_eq!(result, Err(RateLimited));
        assert!(w.history_cooldown_secs() >= 70);
        assert_eq!(concurrent.check_sgp(&w.state.lock().unwrap()), Err(RateLimited));
        let SearchEvent::SearchPreview(p) = w.pending_search_events().next().unwrap();
        assert!(p.retry_at.unwrap() > Instant::now());
        w.state.lock().unwrap().summary_retry = Some(Instant::now());
        send(&w, "HN10");
        take(&rx).run(Some(db()), &w.state);
        let SearchEvent::SearchPreview(p) = w.pending_search_events().next().unwrap();
        assert_eq!((p.private,p.last_game_date,p.top_champions),(None,Some(1700000000000),vec![77]));
        let (w, rx) = fixture(vec![(LCU, 200, json!({"privacy":"PRIVATE"}))]);
        send(&w, "HN1");
        take(&rx).run(Some(db()), &w.state);
        let SearchEvent::SearchPreview(p) = w.pending_search_events().next().unwrap();
        assert_eq!(p.private, Some(true));
        send(&w, "HN1");
        assert!(rx.try_recv().is_err());
        let mut local = Player {
            platform: "CN_HN1".into(), puuid: "other".into(), source: Source::Friend,
            riot_name: String::new(), profile_icon_id: None, level: None,
            private: None, last_game_date: Some(1700000000000),
        };
        w.state.lock().unwrap().search.previews.remember(&mut local);
        assert_eq!((local.private, local.last_game_date), (Some(true), None));
        w.state.lock().unwrap().privacy.seed_private("other");
        send(&w, "NJ100");
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn local_matches_and_mastery() {
        let game = json!({"gameCreation":302,"participantIdentities":[{"player":{"puuid":"other","unnamed":true},"participantId":2}],"participants":[{"participantId":2,"championId":44}]});
        for (script, expected) in [
            (
                vec![(LCU, 200, json!({"games":{"games":[game]}}))],
                vec![44],
            ),
            (
                vec![
                    (LCU, 200, json!({"games":{"games":[]}})),
                    (
                        MASTERY,
                        200,
                        json!([{"championId":66},{"championId":7},{"championId":66}]),
                    ),
                ],
                vec![66, 7],
            ),
        ] {
            let (w, rx) = fixture(script);
            send(&w, "HN1");
            take(&rx).run(Some(db()), &w.state);
            let SearchEvent::SearchPreview(p) = w.pending_search_events().next().unwrap();
            assert_eq!(p.top_champions, expected);
        }
    }
}
