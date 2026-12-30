//! DETAILS shares the read-only history queue. Grants are never reconstructed
//! from an archived opponent's participation.
use super::*;
use std::{
    io::Read,
    sync::atomic::{AtomicBool, AtomicI64},
    time::Instant,
};
type Out<T> = std::result::Result<T, TimelineError>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimelineError {
    Unavailable,
    Forbidden,
    Failed,
    Invalid,
    Busy,
}
use TimelineError::*;
#[derive(Default)]
pub(super) struct Gate {
    grants: std::collections::HashSet<(String, i64, String)>,
    searches: std::collections::HashMap<(String, i64, String), (std::sync::Weak<()>, Instant)>,
    pending: std::sync::Weak<Handle>,
    retry: Option<Instant>,
    blocked: bool,
}
impl Gate {
    pub(super) fn reset(&mut self, disconnected: bool) {
        self.grants.clear();
        self.searches.clear();
        if disconnected {
            self.blocked = false;
        }
    }
    pub(super) fn grant_search(&mut self, game: &MatchRecord, id: &str, lease: &Arc<()>, attempt: Instant) {
        self.searches.retain(|_, (lease, _)| lease.strong_count() > 0);
        self.searches.insert((core_model::canonical_platform_key(&game.platform_id), game.game_id, id.into()),
            (Arc::downgrade(lease), attempt));
    }
    fn searched(&self, key: &(String, i64, String), st: &history::State) -> bool {
        self.searches.get(key).is_some_and(|(lease, attempt)| {
            lease.upgrade().is_some() && !st.expired.contains(&key.2)
                && !st.privacy.revoked_since(&key.2, *attempt)
                && st.privacy.manual_access(&key.2).is_ok()
        })
    }
    pub(super) fn grant(&mut self, m: &MatchRecord, player: &str, raw: &[u8]) {
        if let Ok(root) = serde_json::from_slice::<Value>(raw)
            && validate(&root, &m.platform_id, m.game_id).is_ok()
        {
            self.grants.insert((core_model::canonical_platform_key(&m.platform_id), m.game_id, player.into()));
        }
    }
}
fn own_summary(game: &MatchRecord, account: &str) -> bool {
    let mut rows = game.participants.iter().filter(|p| p.puuid == account);
    account.len() <= 128
        && rows.next().is_some_and(|p| {
            public_identity(account, &p.riot_name) && core_model::same_platform(&p.platform_id, &game.platform_id)
        })
        && rows.next().is_none()
}

struct Ticket {
    manual: bool,
    state: history::Shared,
    active: Arc<AtomicBool>,
    generation: u64,
    connection: u64,
    owner: String,
    session_region: String,
    region: String,
    player: String,
    id: i64,
    expires: AtomicI64,
    cancelled: AtomicBool,
}
impl Ticket {
    fn check(&self, st: &history::State) -> Out<()> {
        if self.cancelled.load(Ordering::Acquire)
            || !self.active.load(Ordering::Acquire)
            || self.connection != st.connection
            || self.generation != st.generation
            || now() >= self.expires.load(Ordering::Acquire)
            || !st
                .owner
                .as_ref()
                .is_some_and(|(o, r)| o == &self.owner && core_model::same_platform(r, &self.session_region))
        {
            return Err(Unavailable);
        }
        if st.timeline.blocked
            || st.denied.contains(&self.player)
            || st.denied.contains(&self.owner)
            || (self.player != self.owner
                && !st.timeline.searched(&(core_model::canonical_platform_key(&self.region), self.id, self.player.clone()), st)
                && !st.scope.as_ref().is_some_and(|(o, r, _, ids)| {
                    o == &self.owner && core_model::same_platform(r, &self.session_region) && ids.contains(&self.player)
                }))
        {
            return Err(Forbidden);
        }
        Ok(())
    }
    fn current(&self) -> Out<()> {
        self.check(&self.state.lock().unwrap())
    }
}
/// Clones share a single result. Dropping the last handle cancels delivery.
#[derive(Clone)]
pub struct TimelineQuery(Arc<Handle>, bool);
struct Handle {
    result: std::sync::OnceLock<Out<String>>,
    ticket: Arc<Ticket>,
    rx: std::sync::Mutex<Option<mpsc::Receiver<Out<String>>>>,
}
impl std::fmt::Debug for TimelineQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TimelineQuery").finish_non_exhaustive()
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.ticket.cancelled.store(true, Ordering::Release);
    }
}
impl TimelineQuery {
    pub fn valid(&self) -> bool {
        self.0.ticket.current().is_ok()
    }
    pub fn poll(&mut self) -> Option<Out<String>> {
        if self.1 { return None; }
        let t = &self.0.ticket;
        let st = t.state.try_lock().ok()?;
        let mut rx = self.0.rx.try_lock().ok()?;
        if let Some(result) = self.0.result.get() {
            self.1 = true;
            return Some(t.check(&st).and_then(|_| result.clone()));
        }
        let result = match rx.as_ref()?.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) if t.check(&st).is_ok() => return None,
            _ => Err(Unavailable),
        };
        *rx = None;
        self.1 = true;
        let _ = self.0.result.set(result.clone());
        Some(t.check(&st).and(result))
    }
}
pub(super) struct Request {
    ticket: Arc<Ticket>,
    tx: mpsc::Sender<Out<String>>,
}
impl BridgeWorker {
    pub fn match_timeline(&self, account: &str, game: &MatchRecord) -> Out<TimelineQuery> {
        self.enqueue_timeline(account, game, false)
    }
    /// One explicit click for the connected player's archived game only.
    pub fn load_own_timeline(&self, account: &str, game: &MatchRecord) -> Out<TimelineQuery> {
        if !own_summary(game, account) {
            return Err(Forbidden);
        }
        self.enqueue_timeline(account, game, true)
    }
    fn enqueue_timeline(
        &self,
        account: &str,
        game: &MatchRecord,
        manual: bool,
    ) -> Out<TimelineQuery> {
        let active = self.control.try_lock().map_err(|_| Busy)?.active.clone();
        let mut st = self.state.try_lock().map_err(|_| Busy)?;
        let (owner, region) = st.owner.as_ref().ok_or(Unavailable)?;
        if owner.is_empty() || owner != account || !player_search::reachable(region, &game.platform_id) {
            return Err(Forbidden);
        }
        let target = core_model::cn_region(&game.platform_id).unwrap_or_else(|| region.clone());
        let key = |id: &str| (core_model::canonical_platform_key(&target), game.game_id, id.to_owned());
        if sgp_base_url(&target).is_none() {
            return Err(Unavailable);
        }
        if game.game_id <= 0 || game.source != "sgp" {
            return Err(Invalid);
        }
        let player = if game.participants.iter().any(|p| p.puuid == account) {
            account
        } else {
            game.participants
                .iter()
                .map(|p| p.puuid.as_str())
                .find(|p| {
                    !p.is_empty()
                        && !st.denied.contains(*p)
                        && (st.timeline.grants.contains(&key(p)) || st.timeline.searched(&key(p), &st))
                })
                .ok_or(Forbidden)?
        };
        let ticket = Arc::new(Ticket {
            manual,
            state: self.state.clone(),
            active,
            generation: st.generation,
            connection: st.connection,
            owner: owner.clone(),
            session_region: region.clone(),
            region: target,
            player: player.into(),
            id: game.game_id,
            expires: AtomicI64::new(now() + 15000),
            cancelled: AtomicBool::new(false),
        });
        ticket.check(&st)?;
        if st.timeline.retry.is_some_and(|t| t > Instant::now()) {
            return Err(Busy);
        }
        let previous = st.timeline.pending.upgrade();
        if let Some(h) = &previous {
            let t = &h.ticket;
            if t.check(&st).is_ok() && t.id == ticket.id && t.region == ticket.region
                && t.player == ticket.player && t.manual == manual
                && h.rx.lock().unwrap().is_some()
            {
                return Ok(TimelineQuery(h.clone(), false));
            }
        }
        let (tx, rx) = mpsc::channel();
        self.commands
            .pages
            .as_ref()
            .ok_or(Unavailable)?
            .try_send(older::Work::Timeline(Request {
                ticket: ticket.clone(),
                tx,
            }))
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => Busy,
                _ => Unavailable,
            })?;
        if let Some(old) = previous {
            old.ticket.cancelled.store(true, Ordering::Release);
        }
        let handle = Arc::new(Handle { ticket, result: Default::default(), rx: std::sync::Mutex::new(Some(rx)) });
        st.timeline.pending = Arc::downgrade(&handle);
        Ok(TimelineQuery(handle, false))
    }
}
const LIMIT: u64 = 8 * 1024 * 1024;
impl Request {
    fn run_with(self, db: &Storage, fetch: impl FnOnce(&SgpClient, &str) -> Out<(u16, Vec<u8>)>) {
        let result = self.execute(db, fetch);
        let _ = self.tx.send(result);
    }
    pub(super) fn run_with_storage(self, db: Result<Storage>) {
        match db {
            Ok(db) => {
                let ticket = self.ticket.clone();
                self.run_with(&db, |client, url| Self::get(client, url, &ticket))
            }
            Err(_) => {
                let _ = self.tx.send(Err(Unavailable));
            }
        }
    }
    fn get(client: &SgpClient, url: &str, ticket: &Ticket) -> Out<(u16, Vec<u8>)> {
        let mut response = client
            .http
            .get(url)
            .bearer_auth(&client.session.sgp_token)
            .timeout(Duration::from_secs(6))
            .send()
            .map_err(|_| Failed)?;
        let status = response.status().as_u16();
        if status == 429 {
            let mut state = ticket.state.lock().unwrap();
            if state.connection != ticket.connection { return Err(Unavailable); }
            state.timeline.retry = state.timeline.retry.max(Some(history::retry_at(&response)));
        }
        let mut bytes = Vec::new();
        if status == 200 {
            response
                .by_ref()
                .take(LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| Failed)?;
        }
        Ok((status, bytes))
    }
    fn block(&self) {
        let mut st = self.ticket.state.lock().unwrap();
        if st.connection == self.ticket.connection {
            st.timeline.blocked = true;
        }
    }
    fn execute(
        &self,
        db: &Storage,
        fetch: impl FnOnce(&SgpClient, &str) -> Out<(u16, Vec<u8>)>,
    ) -> Out<String> {
        let t = &self.ticket;
        t.current()?;
        let session = || {
            if !t.manual && !AutomationConfig::load(db).map_err(|_| Unavailable)?.history {
                return Err(Forbidden);
            }
            db.load_valid_session_cache(now())
                .map_err(|_| Unavailable)?
                .filter(|s| {
                    s.puuid == t.owner && core_model::same_platform(&s.platform_id, &t.session_region) && !s.sgp_token.is_empty()
                })
                .ok_or(Unavailable)
        };
        let s = session()?;
        t.expires.store(s.expires_at, Ordering::Release);
        let granted = {
            let st = t.state.lock().unwrap();
            let key = (core_model::canonical_platform_key(&t.region), t.id, t.player.clone());
            st.timeline.grants.contains(&key) || st.timeline.searched(&key, &st)
        };
        if t.manual || !granted {
            if t.owner != t.player {
                return Err(Forbidden);
            }
            let raw = db
                .raw(&t.region, t.id)
                .map_err(|_| Unavailable)?
                .ok_or(Forbidden)?;
            let m = older::checked_match(&t.region, &t.owner, &raw).map_err(|_| Invalid)?;
            if t.manual && !own_summary(&m, &t.owner) {
                return Err(Forbidden);
            }
            if m.game_id != t.id {
                return Err(Invalid);
            }
            validate(
                &serde_json::from_slice(&raw).map_err(|_| Invalid)?,
                &t.region,
                t.id,
            )?;
        }
        let client = SgpClient::new(s).map_err(|_| Unavailable)?;
        let url = format!(
            "{}/match-history-query/v1/products/lol/{}_{}/DETAILS",
            sgp_base_url(&t.region).ok_or(Unavailable)?,
            t.region.to_ascii_uppercase(),
            t.id
        );
        {
            let st = t.state.lock().unwrap();
            t.check(&st)?;
            if st.timeline.retry.is_some_and(|t| t > Instant::now()) {
                return Err(Busy);
            }
        }
        let (status, bytes) = fetch(&client, &url)?;
        if matches!(status, 401 | 403) {
            self.block();
            return Err(Forbidden);
        }
        t.current()?;
        session()?;
        match status {
            200 => (),
            404 => return Err(Unavailable),
            429 => return Err(Busy),
            _ => return Err(Failed),
        }
        if bytes.len() as u64 > LIMIT {
            return Err(Invalid);
        }
        let raw = String::from_utf8(bytes).map_err(|_| Invalid)?;
        let mut root: Value = serde_json::from_str(&raw).map_err(|_| Invalid)?;
        if let Err(e) = validate(&root, &t.region, t.id) {
            if e == Forbidden {
                self.block();
            }
            return Err(e);
        }
        let data = root
            .get("json")
            .or_else(|| root.get("info"))
            .unwrap_or(&root);
        if t.manual
            && data["participants"].as_array().is_some_and(|rows| {
                rows.iter().any(|p| {
                    p["puuid"] == t.owner && (!roster::name_visible(p) || p["private"] == true)
                })
            })
        {
            self.block();
            return Err(Forbidden);
        }
        let frames = data["frames"].as_array().ok_or(Invalid)?;
        if frames.len() > 4096 || !frames.iter().any(|f| f["events"].is_array())
            || frames.iter().filter_map(|f| f["events"].as_array()).map(Vec::len).sum::<usize>() > 20000
        {
            return Err(Invalid);
        }
        let mut changed = false;
        for key in ["metadata", "json", "info", ""] {
            let part = if key.is_empty() { Some(&mut root) } else { root.get_mut(key) };
            if let Some(obj) = part.and_then(Value::as_object_mut) {
                for k in ALIASES {
                    if obj.get(k).is_some_and(empty_alias) {
                        obj.remove(k);
                        changed = true;
                    }
                }
            }
        }
        t.current()?;
        if changed { serde_json::to_string(&root).map_err(|_| Invalid) } else { Ok(raw) }
    }
}
const ALIASES: [&str; 8] = ["region", "platformId", "platformID", "platform_id", "gameId", "game_id", "match_id", "matchId"];
fn empty_alias(v: &Value) -> bool {
    v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())
}
fn validate(root: &Value, region: &str, id: i64) -> Out<()> {
    let digits = id.to_string();
    let mut identified = false;
    for v in [root, &root["metadata"], &root["json"], &root["info"]] {
        if !player_search::disclosed(v) {
            return Err(Forbidden);
        }
        for k in ["region", "platformId", "platformID", "platform_id"] {
            if let Some(x) = v.get(k).filter(|x| !empty_alias(x))
                && !x.as_str().is_some_and(|p| core_model::same_platform(p, region))
            {
                return Err(Invalid);
            }
        }
        for k in ["gameId", "game_id", "match_id", "matchId"] {
            if let Some(x) = v.get(k).filter(|x| !empty_alias(x)) {
                if x.as_i64() != Some(id)
                    && !x
                        .as_str()
                        .is_some_and(|s| s == digits || s.rsplit_once('_').is_some_and(|(prefix, n)| {
                            n == digits && core_model::same_platform(prefix, region)
                        }))
                {
                    return Err(Invalid);
                }
                identified = true;
            }
        }
    }
    identified.then_some(()).ok_or(Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    const RAW: &str = r#"{"gameId":7,"participants":[{"puuid":"me"}]}"#;
    const GOOD: &str =
        r#"{"metadata":{"match_id":"HN1_7"},"json":{"gameId":7,"frames":[{"events":[]}]}}"#;
    fn setup() -> (
        Storage,
        BridgeWorker,
        mpsc::Receiver<older::Work>,
        MatchRecord,
    ) {
        let (w, rx) = older::tests::fixture();
        let mut db = Storage::open(":memory:").unwrap();
        AutomationConfig {
            history: true,
            ..Default::default()
        }
        .save(&db)
        .unwrap();
        db.save_session_cache(&SessionCache {
            platform_id: "HN1".into(),
            puuid: "me".into(),
            expires_at: now() + 60000,
            updated_at: now(),
            sgp_token: "synthetic".into(),
        })
        .unwrap();
        let m = parse_sgp_match_json("HN1", RAW.as_bytes()).unwrap();
        db.upsert_match(&m, Some(RAW.as_bytes())).unwrap();
        (db, w, rx, m)
    }
    fn take(rx: &mpsc::Receiver<older::Work>) -> Request {
        let older::Work::Timeline(req) = rx.try_recv().unwrap() else {
            panic!()
        };
        req
    }
    #[test]
    fn read_only_details() {
        use std::io::Write;
        let (db, w, rx, m) = setup();
        let mut q = w.match_timeline("me", &m).unwrap();
        assert!(q.poll().is_none());
        let mut shared = w.match_timeline("me", &m).unwrap();
        let req = take(&rx);
        let ticket = req.ticket.clone();
        req.run_with(&db, |client, url| {
            let path = "/match-history-query/v1/products/lol/HN1_7/DETAILS";
            assert_eq!(url, format!("https://hn1-k8s-sgp.lol.qq.com:21019{path}"));
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut data = [0; 2048];
                let n = stream.read(&mut data).unwrap();
                assert!(
                    String::from_utf8_lossy(&data[..n])
                        .starts_with(&format!("GET {path} HTTP/1.1"))
                );
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    GOOD.len(),
                    GOOD
                )
                .unwrap();
            });
            let local = SgpClient {
                lcu: None,
                session: client.session.clone(),
                http: Client::builder().no_proxy().build().unwrap(),
            };
            let result = Request::get(&local, &format!("http://{addr}{path}"), &ticket);
            server.join().unwrap();
            result
        });
        assert_eq!(q.poll(), Some(Ok(GOOD.into())));
        assert_eq!(shared.poll(), Some(Ok(GOOD.into())));
        assert!(q.valid() && q.poll().is_none());
        assert!(w.match_timeline("me", &m).is_ok());
    }
    #[test]
    fn changing_games_cancels_previous_and_ignores_summary_cooldown() {
        let (db,w,rx,mut m) = setup();
        w.state.lock().unwrap().summary_retry = Some(Instant::now() + Duration::from_secs(10));
        let old = w.match_timeline("me",&m).unwrap();
        m.game_id = 8;
        let next = w.match_timeline("me",&m).unwrap();
        assert!(!old.valid() && next.valid());
        take(&rx).run_with(&db, |_,_| panic!());
        assert_eq!(take(&rx).ticket.id,8);
    }
    #[test]
    fn empty_aliases_and_bad_frames() {
        let (db,w,rx,m) = setup();
        let mut q = w.match_timeline("me",&m).unwrap();
        let raw = serde_json::json!({"gameId":7,"metadata":{"gameId":null,"region":""},
            "frames":[null,{},{"events":[]}]});
        take(&rx).run_with(&db, |_,_| Ok((200,raw.to_string().into_bytes())));
        let body: Value = serde_json::from_str(&q.poll().unwrap().unwrap()).unwrap();
        assert!(body["metadata"].get("gameId").is_none());
        assert!(validate(&serde_json::json!({"gameId":7,"metadata":{"gameId":8}}),"HN1",7).is_err());
    }
    #[test]
    fn details_share_bounded_cooldown() {
        use std::io::Write;
        let (db, w, rx, m) = setup();
        let mut query = w.match_timeline("me", &m).unwrap();
        let req = take(&rx);
        let ticket = req.ticket.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut data = [0; 2048];
            assert!(stream.read(&mut data).unwrap() > 0);
            stream.write_all(b"HTTP/1.1 429 Limited\r\nRetry-After: 600\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        req.run_with(&db, |client, _| {
            let local = SgpClient {
                lcu: None,
                session: client.session.clone(),
                http: Client::builder().no_proxy().build().unwrap(),
            };
            Request::get(&local, &format!("http://{addr}/"), &ticket)
        });
        server.join().unwrap();
        assert_eq!(query.poll(), Some(Err(Busy)));
        assert!(!w.history_cooling_down());
        assert!(w.state.lock().unwrap().timeline.retry.unwrap() > Instant::now() + Duration::from_secs(598));
        assert!(matches!(w.match_timeline("me", &m), Err(Busy)));
    }
    #[test]
    fn rejects_and_stops() {
        for (code, raw, error) in [
            (401, "", Forbidden),
            (403, "", Forbidden),
            (429, "", Busy),
            (200, "bad", Invalid),
            (200, r#"{"gameId":8,"frames":[{}]}"#, Invalid),
            (
                200,
                r#"{"gameId":7,"platformId":"HN2","frames":[{}]}"#,
                Invalid,
            ),
        ] {
            let (db, w, rx, m) = setup();
            let mut q = w.match_timeline("me", &m).unwrap();
            take(&rx).run_with(&db, |_, _| Ok((code, raw.as_bytes().to_vec())));
            assert_eq!(q.poll(), Some(Err(error)));
            if error == Forbidden {
                assert!(matches!(w.match_timeline("me", &m), Err(Forbidden)))
            }
        }
    }
    #[test]
    fn cn_target_uses_local_session_and_scoped_grant() {
        let (db, w, rx, mut m) = setup();
        m.platform_id = "GZ100".into();
        m.participants[0].puuid = "other".into();
        let lease = Arc::new(());
        w.state.lock().unwrap().timeline.grant_search(&m, "other", &lease, Instant::now());
        m.platform_id = "HN1".into();
        assert!(matches!(w.match_timeline("me", &m), Err(Forbidden)));
        m.platform_id = "GZ100".into();
        let mut query = w.match_timeline("me", &m).unwrap();
        take(&rx).run_with(&db, |client, url| {
            assert_eq!(client.session.platform_id, "HN1");
            assert!(url.ends_with("/GZ100_7/DETAILS"));
            Ok((200, GOOD.replace("HN1","GZ100").into_bytes()))
        });
        assert!(query.poll().unwrap().is_ok());
        drop(lease);
        assert!(!query.valid());
    }
    #[test]
    fn scoped_and_cancelled() {
        let (db, w, rx, mut m) = setup();
        assert!(matches!(w.match_timeline("other", &m), Err(Forbidden)));
        m.platform_id = "KR".into();
        assert!(matches!(w.match_timeline("me", &m), Err(Forbidden)));
        m.platform_id = "HN1".into();
        drop(w.match_timeline("me", &m).unwrap());
        take(&rx).run_with(&db, |_, _| panic!());
        m.participants[0].puuid = "p".into();
        assert!(matches!(w.match_timeline("me", &m), Err(Forbidden)));
        w.state
            .lock()
            .unwrap()
            .timeline
            .grant(&m, "p", RAW.replace("\"me\"", "\"p\"").as_bytes());
        let mut q = w.match_timeline("me", &m).unwrap();
        take(&rx).run_with(&db, |_, _| {
            w.state.lock().unwrap().reset();
            Ok((200, GOOD.as_bytes().to_vec()))
        });
        assert!(!q.valid());
        assert_eq!(q.poll(), Some(Err(Unavailable)));
    }
    #[test]
    fn manual_archive_only() {
        for mode in ["success", "missing", "hidden", "late", "denied", "private"] {
            let (mut db, w, rx, _) = setup();
            AutomationConfig::default().save(&db).unwrap();
            let raw = r#"{"gameId":7,"platformId":"HN1","participants":[{"participantId":1,"puuid":"me","riotIdGameName":"Player"}]}"#;
            let mut m = parse_sgp_match_json("HN1", raw.as_bytes()).unwrap();
            if mode != "missing" {
                let stored = if mode == "hidden" {
                    raw.replace("Player", "anonymous")
                } else {
                    raw.into()
                };
                db.upsert_match(&m, Some(stored.as_bytes())).unwrap();
            }
            m.participants[0].puuid = "other".into();
            assert!(matches!(w.load_own_timeline("me", &m), Err(Forbidden)));
            m.participants[0].puuid = "me".into();
            let mut q = w.load_own_timeline("me", &m).unwrap();
            take(&rx).run_with(&db, |_, _| match mode {
                "late" => {
                    w.state.lock().unwrap().reset();
                    Ok((200, GOOD.as_bytes().to_vec()))
                }
                "success" => Ok((200, GOOD.as_bytes().to_vec())),
                "denied" => Ok((403, vec![])),
                "private" => Ok((200, br#"{"private":true,"gameId":7}"#.to_vec())),
                _ => panic!("invalid archive fetched"),
            });
            match mode {
                "success" => assert_eq!(q.poll(), Some(Ok(GOOD.into()))),
                "late" => assert_eq!(q.poll(), Some(Err(Unavailable))),
                _ => assert_eq!(q.poll(), Some(Err(Forbidden))),
            }
            if matches!(mode, "denied" | "private") {
                assert!(matches!(w.load_own_timeline("me", &m), Err(Forbidden)));
            }
            assert!(!AutomationConfig::load(&db).unwrap().history);
        }
    }
    #[test]
    fn manual_requires_cached_session() {
        let (w, rx) = older::tests::fixture();
        let mut db = Storage::open(":memory:").unwrap();
        let raw = br#"{"gameId":7,"participants":[{"puuid":"me","riotIdGameName":"Player"}]}"#;
        let m = parse_sgp_match_json("HN1", raw).unwrap();
        db.upsert_match(&m, Some(raw)).unwrap();
        let mut q = w.load_own_timeline("me", &m).unwrap();
        take(&rx).run_with(&db, |_, _| panic!());
        assert_eq!(q.poll(), Some(Err(Unavailable)));
    }
    #[test]
    fn disabled() {
        let (db, w, rx, m) = setup();
        AutomationConfig {
            history: false,
            ..Default::default()
        }
        .save(&db)
        .unwrap();
        let mut q = w.match_timeline("me", &m).unwrap();
        take(&rx).run_with(&db, |_, _| panic!());
        assert_eq!(q.poll(), Some(Err(Forbidden)));
    }
}
