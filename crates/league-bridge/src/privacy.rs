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
    queue: VecDeque<(String, Instant)>,
    results: HashMap<String, (bool, Instant)>,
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
    fn demand(&mut self, id: &str) -> bool {
        let now = Instant::now();
        if let Some(&(hidden, end)) = self.results.get(id)
            && now < end
        {
            return hidden;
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
    fn finish(&mut self, c: &Arc<LcuClient>, id: String, result: Outcome) {
        if !self.current().is_some_and(|cur| Arc::ptr_eq(cur, c)) {
            return;
        }
        self.queue.retain(|(p, _)| p != &id);
        let now = Instant::now();
        let (hidden, ttl) = match result {
            Outcome::Denied => {
                self.results.clear();
                self.queue.clear();
                self.retry = Some(now + Duration::from_secs(60));
                return;
            }
            Outcome::Unknown => {
                self.retry = Some(now + Duration::from_secs(2));
                self.queue.clear();
                (false, 20)
            }
            Outcome::Known(v) => (v, 60),
        };
        self.results.retain(|_, (_, end)| *end > now);
        if self.results.len() >= 128
            && let Some(key) = self.results.keys().next().cloned()
        {
            self.results.remove(&key);
        }
        self.results
            .insert(id, (hidden, now + Duration::from_secs(ttl)));
    }
}

impl BridgeWorker {
    /// Each visible row renews its timestamp in place. Keep FIFO order across frames.
    pub fn finish_privacy_frame(&self, started: Instant) {
        if let Ok(mut st) = self.state.try_lock() {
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
        visible && st.privacy.demand(id)
    }
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Known(bool),
    Unknown,
    Denied,
}
fn parse(id: &str, v: &Value) -> Outcome {
    match (v["puuid"].as_str(), v["privacy"].as_str()) {
        (Some(p), Some("PRIVATE" | "PUBLIC")) if p == id => {
            Outcome::Known(v["privacy"] == "PRIVATE")
        }
        _ => Outcome::Unknown,
    }
}
fn fetch(c: &LcuClient, id: &str) -> Outcome {
    let path = format!("/lol-summoner/v2/summoners/puuid/{id}");
    let response = match c.request(&path, false) {
        Ok(r) if r.status().as_u16() == 200 && r.url().path() == path => r,
        Err(e) if history::denial(e.as_ref()).is_some() => return Outcome::Denied,
        _ => return Outcome::Unknown,
    };
    let mut data = Vec::new();
    if response.take(65537).read_to_end(&mut data).is_err() || data.len() > 65536 {
        return Outcome::Unknown;
    }
    serde_json::from_slice(&data)
        .map(|v| parse(id, &v))
        .unwrap_or(Outcome::Unknown)
}

pub(super) fn start(state: &history::Shared) {
    let weak = Arc::downgrade(state);
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_millis(300));
            let Some(state) = weak.upgrade() else { break };
            let job = state.lock().unwrap().privacy.next();
            if let Some((client, id)) = job {
                let result = fetch(&client, &id);
                state.lock().unwrap().privacy.finish(&client, id, result);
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
        for (target, result) in [("q", Outcome::Unknown), ("s", Outcome::Denied)] {
            cache.retry = None;
            cache.demand(target);
            let (client, id) = cache.next().unwrap();
            cache.finish(&client, id, result);
            cache.demand("r");
            assert!(cache.next().is_none());
        }
        assert!(cache.results.is_empty());
        c.active.store(false, Ordering::Release);
        assert!(cache.current().is_none());
    }
}
