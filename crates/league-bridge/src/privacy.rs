use super::*;
use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    time::Instant,
};

const VISIBLE: Duration = Duration::from_secs(2);
const LEASE: Duration = Duration::from_secs(15);
#[derive(Default)]
pub(super) struct Cache {
    client: Option<(Arc<LcuClient>, Instant)>,
    live: Option<(HashMap<String, String>, Instant)>,
    visible_live: HashMap<String, Instant>,
    queue: VecDeque<(String, Instant)>,
    revoked: HashMap<String, Instant>,
    results: HashMap<String, (Outcome, Instant)>,
    retry: Option<Instant>,
}

impl Cache {
    pub fn invalidate(&mut self) {
        *self = Self {
            retry: self.retry,
            ..Default::default()
        };
    }
    pub fn bind(&mut self, c: &LcuClient) {
        if let Some((old, t)) = &mut self.client
            && old.c.port == c.c.port
            && old.c.password == c.c.password
            && old.c.platform_id == c.c.platform_id
            && Arc::ptr_eq(&old.active, &c.active)
            && t.elapsed() < LEASE
        {
            *t = Instant::now();
            return;
        }
        self.invalidate();
        self.client = Some((
            Arc::new(LcuClient {
                http: c.http.clone(),
                c: c.c.clone(),
                active: c.active.clone(),
            }),
            Instant::now(),
        ));
    }
    pub fn roster(&mut self, m: &MatchRecord) {
        self.live = Some((
            m.participants
                .iter()
                .filter(|p| public_identity(&p.puuid, &p.riot_name))
                .map(|p| (p.puuid.clone(), p.riot_name.clone()))
                .collect(),
            Instant::now(),
        ));
    }
    pub(super) fn current(&self) -> Option<&Arc<LcuClient>> {
        let (c, t) = self.client.as_ref()?;
        (t.elapsed() < LEASE && c.active.load(Ordering::Acquire)).then_some(c)
    }
    pub(super) fn live_current(&self, platform: &str, id: &str, name: &str) -> bool {
        self.current().is_some_and(|c| c.c.platform_id == platform)
            && self.live.as_ref().is_some_and(|(rows, t)| {
                t.elapsed() < LEASE && rows.get(id).is_some_and(|n| n == name)
            })
    }
    pub(super) fn access(&self, id: &str) -> std::result::Result<(), older::Error> {
        use older::Error::*;
        self.current().ok_or(Unavailable)?;
        let now = Instant::now();
        match self.results.get(id).filter(|v| v.1 > now).map(|v| v.0) {
            Some(Outcome::Known(false)) => Ok(()),
            Some(Outcome::Known(true)) => Err(Hidden),
            _ if self.retry.is_some_and(|end| end > now) => Err(RateLimited),
            Some(Outcome::Unknown) => Err(Unverified),
            _ => Err(Busy),
        }
    }
    pub(super) fn public(&self, id: &str) -> Option<bool> {
        match self.access(id) {
            Ok(()) => Some(true),
            Err(older::Error::Hidden) => Some(false),
            _ => None,
        }
    }
    #[cfg(test)]
    pub(super) fn seed_visible(&mut self, id: &str) {
        self.visible_live.insert(id.into(), Instant::now());
    }
    #[cfg(test)]
    pub(super) fn seed_public(&mut self, id: &str) {
        self.results
            .insert(id.into(), (Outcome::Known(false), Instant::now() + LEASE));
    }
    pub(super) fn visible_public(&self, id: &str) -> bool {
        self.visible_live
            .get(id)
            .is_some_and(|t| t.elapsed() < VISIBLE)
            && self.public(id) == Some(true)
    }
    #[cfg(all(test, not(windows)))]
    pub(super) fn expire_unknown(&mut self, id: &str) {
        let entry = self.results.get_mut(id).unwrap();
        assert_eq!(entry.0, Outcome::Unknown);
        entry.1 = Instant::now();
    }
    fn demand(&mut self, id: &str) -> bool {
        let now = Instant::now();
        if let Some(&(result, end)) = self.results.get(id)
            && now < end
            && (result != Outcome::Known(false) || end > now + Duration::from_secs(10))
        {
            return result == Outcome::Known(true);
        }
        if self.retry.is_some_and(|end| now < end) {
            return false;
        }
        self.queue.retain(|(_, t)| t.elapsed() < VISIBLE);
        if let Some((_, t)) = self.queue.iter_mut().find(|(p, _)| p == id) {
            *t = now
        } else if self.queue.len() < 32 {
            self.queue.push_back((id.into(), now))
        }
        false
    }
    fn next(&mut self) -> Option<(Arc<LcuClient>, String)> {
        let c = self.current()?.clone();
        while let Some((id, t)) = self.queue.pop_front() {
            if t.elapsed() < VISIBLE {
                return Some((c, id));
            }
        }
        None
    }
    // Keep old handles revoked even after a later successful verification.
    pub(super) fn revoked_since(&self, id: &str, start: Instant) -> bool {
        self.revoked.get(id).is_some_and(|t| *t >= start)
    }
    pub(super) fn hide(&mut self, c: &Arc<LcuClient>, id: &str) {
        self.finish(c, id.into(), Outcome::Known(true));
    }
    fn finish(&mut self, c: &Arc<LcuClient>, id: String, result: Outcome) {
        if !self.current().is_some_and(|cur| Arc::ptr_eq(cur, c)) {
            return;
        }
        self.queue.retain(|(p, _)| p != &id);
        let now = Instant::now();
        if result == Outcome::Known(true) {
            self.revoked.insert(id.clone(), now);
        } else if self.public(&id) == Some(false) {
            if result == Outcome::Limited {
                self.retry = Some(now + Duration::from_secs(60));
                self.queue.clear();
            }
            return;
        }
        let ttl = match result {
            Outcome::Limited => {
                self.retry = Some(now + Duration::from_secs(60));
                self.queue.clear();
                self.results.remove(&id);
                return;
            }
            Outcome::Denied(_) => {
                self.results.remove(&id);
                return;
            }
            Outcome::Unknown => 5,
            Outcome::Known(_) => 60,
        };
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

impl BridgeWorker {
    /// Each visible row renews its timestamp in place. Keep FIFO order across frames.
    pub fn finish_privacy_frame(&self, started: Instant) {
        if let Ok(mut st) = self.state.try_lock() {
            st.privacy.visible_live.retain(|_, t| *t >= started);
            st.privacy.queue.retain(|(_, seen)| *seen >= started);
        }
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
            .is_some_and(|(a, r)| a == account && r == platform)
            || !st
                .privacy
                .current()
                .is_some_and(|c| c.c.platform_id == platform)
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
            st.privacy.visible_live.insert(id.into(), Instant::now());
        }
        visible && !st.denied.contains(id) && st.privacy.demand(id)
    }
}

#[derive(Debug, PartialEq, Copy, Clone)]
enum Outcome {
    Known(bool),
    Unknown,
    Denied(u16),
    Limited,
}
fn parse(id: &str, v: &Value) -> Outcome {
    if v["puuid"].as_str() != Some(id) {
        return Outcome::Unknown;
    }
    if v["privacy"] == "PRIVATE" || v["profilePrivacy"] == "PRIVATE" || v["isPrivate"] == true {
        return Outcome::Known(true);
    }
    if v["privacy"] == "PUBLIC" && roster::profile_allowed(v) {
        Outcome::Known(false)
    } else {
        Outcome::Unknown
    }
}
fn fetch(c: &LcuClient, id: &str) -> Outcome {
    let path = format!("/lol-summoner/v2/summoners/puuid/{id}");
    let response = match c.request(&path, false) {
        Ok(r) if r.status().as_u16() == 200 && r.url().path() == path => r,
        Err(e) => {
            return match history::denial(e.as_ref()) {
                Some(code) => Outcome::Denied(code),
                None if e
                    .downcast_ref::<reqwest::Error>()
                    .and_then(|e| e.status())
                    .is_some_and(|s| s.as_u16() == 429) =>
                {
                    Outcome::Limited
                }
                _ => Outcome::Unknown,
            };
        }
        _ => return Outcome::Unknown,
    };
    let mut data = Vec::new();
    if response.take(65537).read_to_end(&mut data).is_err() || data.len() > 65536 {
        return Outcome::Unknown;
    }
    serde_json::from_slice(&data)
        .map(|v: Value| {
            if !player_search::same_region(&v, &c.c.platform_id) {
                return Outcome::Unknown;
            }
            parse(id, &v)
        })
        .unwrap_or(Outcome::Unknown)
}

pub(super) fn start(state: &history::Shared) {
    let weak = Arc::downgrade(state);
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_millis(300));
            let Some(state) = weak.upgrade() else { break };
            let started = Instant::now();
            let (job, owner, connection) = {
                let mut st = state.lock().unwrap();
                (st.privacy.next(), st.owner.clone(), st.connection)
            };
            if let Some((client, id)) = job {
                if !owner
                    .as_ref()
                    .is_some_and(|(a, r)| !a.is_empty() && r == &client.c.platform_id)
                {
                    continue;
                }
                let result = fetch(&client, &id);
                let mut st = state.lock().unwrap();
                if st.connection != connection || st.owner != owner {
                    continue;
                }
                if let Outcome::Denied(code) = result
                    && st
                        .privacy
                        .current()
                        .is_some_and(|c| Arc::ptr_eq(c, &client))
                {
                    st.deny(&id, code, 0);
                }
                if !matches!(result, Outcome::Known(false) | Outcome::Unknown)
                    || !st.privacy.revoked_since(&id, started)
                {
                    st.privacy.finish(&client, id, result);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> (BridgeWorker, LcuClient, MatchRecord) {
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
    fn automatic_both_teams_visible_only() -> Result<()> {
        use std::io::Write;
        let (w, _rx) = older::tests::fixture();
        let (_, client, _) = fixture();
        let game = parse_sgp_match_json(
            "HN1",
            br#"{"gameId":42,"participants":[
            {"puuid":"ally","riotIdGameName":"Ally","teamId":100},
            {"puuid":"enemy","riotIdGameName":"Enemy","teamId":200},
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
        let pending = jobs(&cfg);
        assert_eq!(pending.len(), 2);
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        SUMMARY_PORT.set(listener.local_addr()?.port());
        let server = thread::spawn(move || {
            for (n, id) in [(1, "ally"), (2, "enemy")] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0; 2048];
                let len = socket.read(&mut buf).unwrap();
                assert!(
                    std::str::from_utf8(&buf[..len])
                        .unwrap()
                        .contains(&format!("/{id}/SUMMARY?startIndex=0&count=20"))
                );
                let body = json!({"games":[{"gameId":n,"participants":[{"puuid":id,"riotIdGameName":id}]}]}).to_string();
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
        let remaining = w.temporary_matches();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].participants[0].puuid, "ally");
        w.finish_privacy_frame(Instant::now());
        assert!(jobs(&cfg).is_empty());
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
                    Outcome::Unknown,
                    Outcome::Known(true),
                    Outcome::Known(false),
                ] {
                    if outcome == Outcome::Known(false) {
                        st.privacy.results.get_mut("p").unwrap().1 = Instant::now();
                    }
                    st.privacy.finish(&c, "p".into(), outcome);
                    if st.privacy.public("p") != Some(true) {
                        drop(st);
                        assert!(w.visible_history("me", &game, "p").is_err());
                        st = w.state.lock().unwrap();
                    }
                }
            }
            let mut cursor = w.visible_history("me", &game, "p").unwrap();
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
                for (offset, ids) in [(0, 1..21), (20, 20..40), (40, 40..41), (41, 41..43)] {
                    let (mut socket, _) = listener.accept().unwrap();
                    let mut buf = [0; 2048];
                    let n = socket.read(&mut buf).unwrap();
                    assert!(std::str::from_utf8(&buf[..n]).unwrap().starts_with(&format!("GET /match-history-query/v1/products/lol/player/p/SUMMARY?startIndex={offset}&count=20 ")));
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
            for count in [20, 19, 1, 2] {
                cursor.request(1).unwrap();
                let older::Work::Page(req) = rx.recv().unwrap() else {
                    panic!()
                };
                req.run(&mut db, &w.state);
                let page = cursor.poll().unwrap().1.unwrap();
                assert_eq!(page.records.len(), count);
                assert_eq!(page.end, count == 2);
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
        cache.invalidate();
        cache.bind(&c);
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
    fn stale_denial_and_backoff() {
        for v in [
            json!({"puuid":"p"}),
            json!({"puuid":"q","privacy":"PRIVATE"}),
            json!({"puuid":"p","privacy":"private"}),
            json!({"data":{"puuid":"p","privacy":"PRIVATE"}}),
        ] {
            assert_eq!(parse("p", &v), Outcome::Unknown);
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
        for (target, result) in [("q", Outcome::Unknown), ("s", Outcome::Limited)] {
            cache.retry = None;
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
}
