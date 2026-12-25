use super::*;
use std::sync::{Arc, Mutex};

// Serialize a settings commit with the last permission check and one match transaction.
pub(super) static COMMIT: Mutex<()> = Mutex::new(());
#[derive(Default)]
pub(super) struct State {
    pub privacy: privacy::Cache,
    pub search: player_search::Gate,
    pub connection: u64,
    pub denied: std::collections::HashSet<String>,
    restricted_until: std::collections::HashMap<String, i64>,
    pub rank_denied: std::collections::HashSet<String>,
    pub timeline: timeline::Gate,
    pub paging: bool,
    pub summary_retry: Option<std::time::Instant>,
    pub generation: u64,
    pub owner: Option<(String, String)>,
    pub games: Arc<Vec<Arc<(MatchRecord, Details)>>>,
    pub scope: Option<(String, String, i64, Vec<String>)>,
    pub locked: bool,
    pub disabled: bool,
    pub error: Option<(&'static str, i64)>,
}
pub(super) type Shared = Arc<Mutex<State>>;
impl State {
    pub fn reset(&mut self) {
        if self.owner.is_none() {
            self.connection += 1;
            self.denied.clear();
            self.rank_denied.clear();
        }
        self.timeline.reset(self.owner.is_none());
        self.privacy.invalidate();
        self.restricted_until.clear();
        self.generation += 1;
        self.games = Default::default();
        self.scope = None;
        self.locked = false;
        self.disabled = false;
    }
    // The connection-level stop list outlives the short-lived UI indication.
    pub(super) fn deny(&mut self, player: &str, status: u16, expires: i64) {
        self.denied.insert(player.to_owned());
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
    pub fn cooling_down(&self) -> bool {
        self.summary_retry
            .is_some_and(|end| end > std::time::Instant::now())
    }
    pub fn throttle(&mut self, error: &(dyn std::error::Error + 'static)) -> bool {
        if error
            .downcast_ref::<reqwest::Error>()
            .and_then(|e| e.status())
            .is_some_and(|s| s.as_u16() == 429)
        {
            self.summary_retry = Some(std::time::Instant::now() + Duration::from_secs(60));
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
            .is_some_and(|(a, r)| a == account && r == platform)
            && st.scope.as_ref().is_some_and(|(a, r, _, ids)| {
                a == account && r == platform && ids.iter().any(|id| id == puuid)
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
    pub persist: bool,
}
impl Job {
    fn allowed(&self, state: &State, cfg: &AutomationConfig) -> bool {
        if self.connection != state.connection
            || state.denied.contains(&self.player)
            || !self.active.load(Ordering::Acquire)
        {
            return false;
        }
        match self.live {
            Some(g) => {
                cfg.history
                    && state.generation == g
                    && state.owner.as_ref().is_some_and(|(id, r)| {
                        id == &self.session.puuid
                            && r == &self.session.platform_id
                            && (id == &self.player
                                || state.privacy.public(&self.player) == Some(true)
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
                        *id == self.session.puuid && *region == self.session.platform_id
                    })
            }
        }
    }
    fn consume(&self, db: &mut Storage, state: &Shared, raw: &[u8]) -> Result<Option<MatchRecord>> {
        let record = older::checked_match(&self.session.platform_id, &self.player, raw)
            .map_err(|_| "invalid history match")?;
        let _guard = COMMIT.lock().unwrap();
        let cfg = AutomationConfig::load(db)?;
        let mut state = state.lock().unwrap();
        if !self.allowed(&state, &cfg) {
            return Ok(None);
        }
        if self.live.is_some() {
            state.timeline.grant(&record, &self.player, raw);
        }
        if !self.persist || !cfg.archive {
            if !state
                .games
                .iter()
                .any(|m| m.0.platform_id == record.platform_id && m.0.game_id == record.game_id)
            {
                let mut stats = core_model::details(raw)?;
                for row in stats.values_mut() {
                    row.retain(|k, _| {
                        matches!(k.as_str(), "win" | "kills" | "deaths" | "assists" | "kda")
                    });
                }
                Arc::make_mut(&mut state.games).push(Arc::new((record, stats)));
            }
            return Ok(None);
        }
        if db.raw(&record.platform_id, record.game_id)?.is_some() {
            return Ok(None);
        }
        db.upsert_match(&record, Some(raw))?;
        Ok(Some(record))
    }
    pub fn run(
        &self,
        db: &mut Storage,
        state: &Shared,
        tx: &mpsc::Sender<BridgeEvent>,
    ) -> std::result::Result<(), &'static str> {
        let cfg = AutomationConfig::load(db).map_err(|_| "无法读取同步设置")?;
        {
            let st = state.lock().unwrap();
            if !self.allowed(&st, &cfg) {
                return Ok(());
            }
            if self.live.is_some()
                && self.player != self.session.puuid
                && !st.privacy.visible_public(&self.player)
            {
                return Err("已离开实时阵容");
            }
        }
        if state.lock().unwrap().cooling_down() {
            return Err("战绩查询限频，请稍后重试");
        }
        let games = SgpClient::new(self.session.clone())
            .and_then(|c| c.fetch_match_history(&self.player, self.count))
            .map_err(|e| {
                if state.lock().unwrap().throttle(e.as_ref()) {
                    return "战绩查询限频，请稍后重试";
                }
                if let Some(status) = denial(e.as_ref()) {
                    let mut st = state.lock().unwrap();
                    if self.connection == st.connection && self.active.load(Ordering::Acquire) {
                        if self.live == Some(st.generation) && self.allowed(&st, &cfg) {
                            st.deny(&self.player, status, self.session.expires_at);
                        } else {
                            st.denied.insert(self.player.clone());
                        }
                    }
                    "无权读取战绩"
                } else {
                    "战绩请求失败"
                }
            })?;
        let mut result = Ok(());
        for game in games {
            match self.consume(db, state, game.get().as_bytes()) {
                Ok(Some(record)) => {
                    let _ = tx.send(BridgeEvent::Archived(record));
                }
                Ok(None) => (),
                Err(_) => result = Err("部分战绩解析或写库失败"),
            }
        }
        result
    }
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
        serde_json::json!({"gameId":id,"participants":[{"puuid":"p","teamId":100}]})
            .to_string()
            .into_bytes()
    };
    assert!(job.consume(&mut db, &state, &raw(1))?.is_some());
    cfg.archive = false;
    cfg.save(&db)?;
    assert!(job.consume(&mut db, &state, &raw(2))?.is_none());
    assert_eq!(state.lock().unwrap().games[0].0.game_id, 2);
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
    worker.state.lock().unwrap().scope = Some(scope("local", &m));
    let first = worker.live_snapshot("local", &m).unwrap();
    assert!(Arc::ptr_eq(
        &first.games,
        &worker.live_snapshot("local", &m).unwrap().games
    ));
    assert!(worker.live_snapshot("other", &m).is_none());
    m.platform_id = "B".into();
    assert!(worker.live_snapshot("local", &m).is_none());
    m.platform_id = "A".into();
    worker.state.lock().unwrap().reset();
    assert!(worker.live_snapshot("local", &m).is_none());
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
