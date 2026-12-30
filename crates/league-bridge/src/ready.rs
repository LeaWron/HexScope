use super::*;
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Copy, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Rule {
    pub accept: bool,
    pub decline: bool,
    pub pause: bool,
    pub delay: i32,
}

impl Rule {
    fn active(self) -> bool {
        !self.pause && self.accept != self.decline && (0..=9).contains(&self.delay)
    }
}

// Riot queues.json and zh_CN game-data v1/queues.json. Never classify by map.
pub(super) fn mode(queue: u32) -> u32 {
    match queue {
        2401 | 2403 | 2405 => 2400,
        id => id,
    }
}

impl AutomationConfig {
    pub const MODES: &'static [(u32, &'static str)] = &[
        (2400, "海克斯大乱斗"),
        (450, "极地大乱斗"),
        (490, "快速匹配"),
        (400, "匹配 · 征召"),
        (430, "匹配 · 盲选"),
        (420, "单 / 双排"),
        (440, "灵活排位"),
        (2410, "海克斯 · 巅峰赛"),
        (2450, "海克斯 · 经典模式版"),
    ];

    pub(super) fn decode(raw: &str) -> Result<Self> {
        let mut cfg: Self = serde_json::from_str(raw)?;
        let old: Value = serde_json::from_str(raw)?;
        if old.get("prefer_sgp").is_none() && cfg.threshold <= 2 { cfg.threshold = 3; }
        cfg.threshold = cfg.threshold.clamp(2, 10);
        // The old default and an explicit 20 had identical serialized values.
        if old.get("recent_count").is_none() && matches!(cfg.count, 0 | 20) {
            cfg.count = older::RECENT_SIZE;
        }
        if old.get("ready").is_none() {
            // Legacy switches have no queue identity. Only retain inert preferences.
            let rule = Rule {
                pause: old["pause"] == true,
                delay: old["accept_delay"].as_i64().unwrap_or(0).clamp(0, 9) as i32,
                ..Rule::default()
            };
            if rule != Rule::default() {
                cfg.ready.insert(2400, rule);
            }
        }
        Ok(cfg)
    }

    fn active(&self, id: u32) -> Option<Rule> {
        self.ready
            .get(&id)
            .copied()
            .filter(|r| r.active() && Self::MODES.iter().any(|m| m.0 == id))
    }

    pub(super) fn ready_count(&self) -> usize {
        self.ready
            .keys()
            .filter(|&&id| self.active(id).is_some())
            .count()
    }
}

#[derive(PartialEq)]
pub(super) struct Pending {
    queue: u32,
    game: i64,
    lobby: String,
    account: String,
    region: String,
    rule: Rule,
    since: i64,
}

// Only explicit numeric queue IDs (including decimal JSON strings) identify
// a rule. Zero means the client has not populated that copy yet.
pub(crate) fn queue_id(search: &Value, session: &Value) -> Option<u32> {
    queue_proof(search, session).flatten()
}

pub(crate) fn queue_proof(search: &Value, session: &Value) -> Option<Option<u32>> {
    let data = &session["gameData"];
    let mut queue = None;
    for field in [
        &search["queueId"],
        &search["queue"]["id"],
        &data["queue"]["id"],
        &data["queueId"],
        &session["queueId"],
        &session["queue"]["id"],
    ] {
        if pick::placeholder(field) {
            continue;
        }
        let id = u32::try_from(pick::strict_number(field)?).ok()?;
        if id == 0 {
            continue;
        }
        if queue.is_some_and(|q| q != id) {
            return None;
        }
        queue = Some(id);
    }
    Some(queue)
}

fn unanswered(check: &Value) -> bool {
    check["state"] == "InProgress"
        && check["playerResponse"] == "None"
        && check["suppressUx"] != true
        && !check["timer"].as_f64().is_some_and(|t| t < 0.)
}

fn snapshot(
    c: &impl Actions,
    cfg: &AutomationConfig,
    me: &str,
    since: i64,
    matching: bool,
) -> Result<Option<Pending>> {
    let search = match c.read("/lol-matchmaking/v1/search") {
        Ok(value) => value,
        // The search resource may already have been removed by the time
        // gameflow and the dedicated ready-check endpoint expose the prompt.
        Err(e)
            if e.downcast_ref::<reqwest::Error>().and_then(|e| e.status())
                == Some(reqwest::StatusCode::NOT_FOUND) =>
        {
            Value::Null
        }
        Err(e) => return Err(e),
    };
    // During a normal queue poll a search with no prompt is all we need.
    if matching && search["searchState"] != "Found" && !unanswered(&search["readyCheck"]) {
        return Ok(None);
    }
    if (!search["searchState"].is_null()
        && !matches!(search["searchState"].as_str(), Some("Found" | "Searching")))
        || search["readyCheck"]["suppressUx"] == true
        || matches!(
            search["readyCheck"]["playerResponse"].as_str(),
            Some("Accepted" | "Declined")
        )
    {
        return Ok(None);
    }
    let session = c.read("/lol-gameflow/v1/session")?;
    let data = &session["gameData"];
    let Some(queue) = queue_id(&search, &session) else {
        return Ok(None);
    };
    let Some(rule) = cfg.active(mode(queue)) else {
        return Ok(None);
    };
    if rule.accept && !core_model::is_hex_queue(queue.into()) { return Ok(None); }
    if !matches!(
        session["phase"].as_str(),
        Some("ReadyCheck" | "Matchmaking")
    ) || [
        &data["isCustomGame"],
        &session["isCustomGame"],
        &search["isCustomGame"],
    ]
    .into_iter()
    .any(|v| !v.is_null() && v != false)
        || (session["phase"] == "Matchmaking"
            && search["searchState"] != "Found"
            && !unanswered(&search["readyCheck"]))
    {
        return Ok(None);
    }
    // Decline retains its explicit, fully populated match requirements.
    if rule.decline
        && (matching
            || session["phase"] != "ReadyCheck"
            || search["searchState"] != "Found"
            || data["isCustomGame"] != false
            || data["queue"]["id"] != queue
            || search["queueId"] != queue)
    {
        return Ok(None);
    }
    let region = c.ready_region();
    if (rule.decline && (region.is_empty() || region == "TENCENT"))
        || me.trim().is_empty()
        || c.read("/lol-summoner/v1/current-summoner")?["puuid"] != me
    {
        return Ok(None);
    }
    // This local action needs no SGP shard. The same connected client,
    // owner, queue and unanswered prompt must all survive the recheck.
    let check = match c.read("/lol-matchmaking/v1/ready-check") {
        Ok(check) => check,
        Err(e)
            if rule.accept
                && search["searchState"] == "Found"
                && e.downcast_ref::<reqwest::Error>().and_then(|e| e.status())
                    == Some(reqwest::StatusCode::NOT_FOUND) =>
        {
            search["readyCheck"].clone()
        }
        Err(e) => return Err(e),
    };
    if !unanswered(&check) {
        return Ok(None);
    }
    Ok(Some(Pending {
        queue,
        rule,
        since,
        region,
        account: me.to_owned(),
        lobby: string(&search["lobbyId"]),
        game: pick::strict_number(&data["gameId"]).unwrap_or_default(),
    }))
}

impl Flow {
    pub(super) fn check_ready(
        &mut self,
        c: &impl Actions,
        time: i64,
        cfg: &AutomationConfig,
        me: &str,
        db: &Storage,
        acted: &mut bool,
        matching: bool,
    ) -> Result<()> {
        // Only a positive match ID can carry a timer across a failed observation.
        let old = self.ready.take();
        if *acted
            || !cfg
                .ready
                .keys()
                .any(|&id| cfg.active(id).is_some_and(|r| !matching || r.accept))
        {
            return Ok(());
        }
        let started = std::time::Instant::now();
        let mut current = match snapshot(c, cfg, me, time, matching) {
            Ok(Some(p)) => p,
            Ok(None) => return Ok(()),
            Err(e) => {
                if temporary_read(e.as_ref()) {
                    self.ready = old.filter(|p| p.game > 0 && p.rule.accept && p.account == me);
                }
                return Err(e);
            }
        };
        // The queue may have been open for minutes before a ready check.
        // Expire stale timers, not a newly verified prompt.
        const WINDOW_MS: i64 = 12_000;
        let age = if current.rule.decline {
            time - self.start
        } else {
            old.as_ref().map_or(0, |p| time - p.since)
        };
        if !(0..WINDOW_MS).contains(&age) {
            *acted = current.rule.decline;
            return Ok(());
        }
        let rechecked = old.is_some() && current.game > 0 && current.rule.accept;
        if let Some(old) = old {
            current.since = old.since;
            if current != old || time < old.since {
                return Ok(());
            }
        }
        let elapsed = time - current.since;
        if elapsed < i64::from(current.rule.delay) * 1000 {
            self.ready = Some(current);
            return Ok(());
        }
        // A settings change can be committed while the worker is polling.
        if (!rechecked && snapshot(c, cfg, me, current.since, matching)?.as_ref() != Some(&current))
            || AutomationConfig::load(db)?.active(mode(current.queue)) != Some(current.rule)
            || started.elapsed().as_millis() >= (WINDOW_MS - age) as u128
        {
            return Ok(());
        }
        if current.rule.decline {
            *acted = true;
            return c.post("/lol-matchmaking/v1/ready-check/decline");
        }
        match c.accept_ready_check() {
            Ok(()) => {
                self.ready_sent = true;
                *acted = true;
                Ok(())
            }
            Err(error) => {
                // Preserve the user's elapsed delay. A lost response is
                // retried only after a new check still reports None.
                if error
                    .downcast_ref::<reqwest::Error>()
                    .and_then(|e| e.status())
                    .is_some_and(|code| code.is_client_error())
                {
                    *acted = true;
                } else {
                    self.ready = Some(current);
                }
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::Cell;

    #[test]
    fn migration_and_count() -> Result<()> {
        let db = Storage::open(":memory:")?;
        assert!(AutomationConfig::load(&db)?.ready.is_empty());
        db.save_setting(
            "automation",
            r#"{"auto_accept":true,"decline":true,"pause":true,"accept_delay":7,"honor":true}"#,
        )?;
        let mut cfg = AutomationConfig::load(&db)?;
        assert_eq!(cfg.enabled(), 1);
        assert_eq!(
            cfg.ready[&2400],
            Rule {
                pause: true,
                delay: 7,
                ..Default::default()
            }
        );
        for &(id, _) in AutomationConfig::MODES {
            cfg.ready.insert(
                id,
                Rule {
                    accept: true,
                    ..Default::default()
                },
            );
        }
        cfg.ready.get_mut(&420).unwrap().decline = true;
        cfg.ready.get_mut(&440).unwrap().pause = true;
        cfg.ready.insert(
            3140,
            Rule {
                accept: true,
                ..Default::default()
            },
        );
        cfg.save(&db)?;
        assert_eq!(cfg.enabled(), AutomationConfig::MODES.len() - 1);
        assert!(AutomationConfig::load(&db)? == cfg);
        assert!(!db.setting("automation")?.unwrap().contains("auto_accept"));
        Ok(())
    }

    #[derive(Default)]
    struct Client {
        queue: Cell<u32>,
        fault: Cell<&'static str>,
        on_recheck: Cell<&'static str>,
        posts: Cell<i32>,
        fail_post: Cell<bool>,
    }
    impl Actions for Client {
        fn read(&self, path: &str) -> Result<Value> {
            let f = self.fault.get();
            let q = self.queue.get();
            Ok(match path {
                "/lol-matchmaking/v1/search" if f == "strings" => {
                    json!({"queueId":"2400","searchState":"Found"})
                }
                "/lol-matchmaking/v1/search" if f == "sparse" => {
                    json!({"queueId":0,"searchState":"Found"})
                }
                "/lol-matchmaking/v1/search" if f == "searching" => {
                    json!({"queueId":q,"searchState":"Searching"})
                }
                "/lol-matchmaking/v1/search" if f == "unknown" => {
                    json!({"queueId":"24e2","searchState":"Found"})
                }
                "/lol-matchmaking/v1/search" if f == "temporary" =>
                    return Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()),
                "/lol-matchmaking/v1/search" if f == "error" => return Err("mock".into()),
                "/lol-matchmaking/v1/search" => {
                    json!({"queueId":q,"searchState":if f=="cancel"{"Canceled"}else{"Found"}})
                }
                "/lol-gameflow/v1/session" if f == "strings" => {
                    json!({"phase":"ReadyCheck","gameData":{"gameId":"91","queue":{"id":"2400"},"isCustomGame":false}})
                }
                "/lol-gameflow/v1/session" if f == "sparse" => {
                    json!({"phase":"ReadyCheck","gameData":{"queueId":q}})
                }
                "/lol-gameflow/v1/session" if f == "matchmaking" => {
                    json!({"phase":"Matchmaking","gameData":{"queue":{"id":0},"isCustomGame":false}})
                }
                "/lol-gameflow/v1/session" if f == "conflict" => {
                    json!({"phase":"ReadyCheck","gameData":{"queue":{"id":q},"queueId":450,"isCustomGame":false}})
                }
                "/lol-gameflow/v1/session" => {
                    json!({"phase":if f=="phase"{"Lobby"}else{"ReadyCheck"},"gameData":{"isCustomGame":f=="custom","gameId":if f=="game"{2}else{1},"queue":{"id":if f=="stale"{450}else{q}}}})
                }
                "/riotclient/region-locale" if f == "tencent" => json!({"region":"TENCENT"}),
                "/lol-login/v1/session"
                | "/lol-platform-config/v1/namespaces/LoginDataPacket/platformId" => Value::Null,
                "/riotclient/region-locale" => json!({"region":if f=="region"{"HN2"}else{"HN1"}}),
                "/lol-summoner/v1/current-summoner" => {
                    json!({"puuid":if f=="account"{"y"}else{"x"}})
                }
                "/lol-matchmaking/v1/ready-check" if f == "suppressed" => {
                    json!({"state":"InProgress","playerResponse":"None","suppressUx":true})
                }
                "/lol-matchmaking/v1/ready-check" if f == "declined" => {
                    json!({"state":"InProgress","playerResponse":"Declined"})
                }
                "/lol-matchmaking/v1/ready-check" => {
                    if self.on_recheck.get() != "" {
                        self.fault.set(self.on_recheck.replace(""));
                    }
                    json!({"state":if f=="ended"{"Invalid"}else{"InProgress"},"playerResponse":if f=="manual"{"Accepted"}else{"None"}})
                }
                _ => panic!("{path}"),
            })
        }
        fn post(&self, path: &str) -> Result<()> {
            assert_eq!(path, "/lol-matchmaking/v1/ready-check/decline");
            self.posts.set(self.posts.get() - 1);
            Ok(())
        }
        fn accept_ready_check(&self) -> Result<()> {
            if self.fail_post.replace(false) {
                return Err("transient".into());
            }
            self.posts.set(self.posts.get() + 1);
            Ok(())
        }
        fn write(&self, _: &str, _: reqwest::Method, _: Value) -> Result<()> {
            panic!()
        }
        fn play_again(&self) -> Result<()> {
            panic!()
        }
        fn swap_bench_champion(&self, _: i64, _: &str) -> Result<()> {
            panic!()
        }
    }

    #[test]
    fn transient_observation_keeps_verified_timer() -> Result<()> {
        let db = Storage::open(":memory:")?;
        let mut cfg = AutomationConfig::default();
        let rule = cfg.ready.entry(2400).or_default();
        rule.accept = true;
        rule.delay = 2;
        cfg.save(&db)?;
        let c = Client::default();
        c.queue.set(2400);
        let mut flow = Flow::default();
        let mut acted = false;
        flow.enter("ReadyCheck", 0);
        flow.check_ready(&c,0,&cfg,"x",&db,&mut acted,false)?;
        c.fault.set("temporary");
        assert!(flow.check_ready(&c,1000,&cfg,"x",&db,&mut acted,false).is_err());
        c.fault.set("");
        flow.check_ready(&c,2000,&cfg,"x",&db,&mut acted,false)?;
        assert_eq!(c.posts.get(),1);
        Ok(())
    }
    #[test]
    fn pending_acceptance() -> Result<()> {
        let db = Storage::open(":memory:")?;
        let mut cfg = AutomationConfig::default();
        cfg.ready.entry(2400).or_default().accept = true;
        cfg.save(&db)?;
        let c = Client::default();
        c.queue.set(2400);
        let mut misses = Vec::new();
        for (fault, expected) in [
            ("strings", 1),
            ("sparse", 1),
            ("searching", 1),
            ("matchmaking", 1),
            ("tencent", 1),
            ("unknown", 0),
            ("conflict", 0),
            ("manual", 0),
            ("declined", 0),
            ("suppressed", 0),
            ("ended", 0),
            ("custom", 0),
            ("account", 0),
            ("cancel", 0),
            ("phase", 0),
            ("stale", 0),
        ] {
            let phase = if fault == "matchmaking" {
                "Matchmaking"
            } else {
                "ReadyCheck"
            };
            let mut flow = Flow::default();
            flow.enter(phase, 0);
            let mut acted = false;
            c.fault.set(fault);
            c.posts.set(0);
            for t in [0, 750] {
                flow.tick(&c, t, &cfg, phase, "x", &db, None, &mut vec![], &mut acted)?;
            }
            if c.posts.get() != expected {
                misses.push((fault, c.posts.get(), expected));
            }
        }
        assert!(misses.is_empty(), "{misses:?}");
        Ok(())
    }

    #[test]
    fn ready_during_long_queue_keeps_delay_and_does_not_post_twice() -> Result<()> {
        let db = Storage::open(":memory:")?;
        let mut cfg = AutomationConfig::default();
        let rule = cfg.ready.entry(2400).or_default();
        rule.accept = true;
        rule.delay = 1;
        cfg.save(&db)?;
        let c = Client::default();
        c.queue.set(2400);
        for wait in [0, 1500] {
            let mut flow = Flow::default();
            let mut acted = false;
            c.posts.set(0);
            flow.enter("Matchmaking", 0);
            for (phase, time) in [
                ("Matchmaking", 30_000),
                ("Matchmaking", 30_000 + wait),
                ("ReadyCheck", 31_500),
            ] {
                if phase == "ReadyCheck" {
                    flow.enter(phase, time);
                    acted = false;
                }
                flow.tick(
                    &c,
                    time,
                    &cfg,
                    phase,
                    "x",
                    &db,
                    None,
                    &mut vec![],
                    &mut acted,
                )?;
            }
            assert_eq!(c.posts.get(), 1);
            assert!(flow.ready_sent);
            flow.enter("Matchmaking", 33_000);
            assert!(!flow.ready_sent);
        }
        Ok(())
    }

    #[test]
    fn early_ready_resets_after_explicit_cancellation() -> Result<()> {
        let db = Storage::open(":memory:")?;
        let mut cfg = AutomationConfig::default();
        cfg.ready.entry(2400).or_default().accept = true;
        cfg.save(&db)?;
        let c = Client::default();
        c.queue.set(2400);
        let mut flow = Flow::default();
        let mut acted = false;
        flow.enter("Matchmaking", 0);
        for (i, (state, count, sent)) in [
            ("matchmaking", 1, true),
            ("matchmaking", 1, true),
            ("manual", 1, true),
            ("ended", 1, false),
            ("matchmaking", 2, true),
        ]
        .into_iter()
        .enumerate()
        {
            c.fault.set(state);
            flow.tick(
                &c,
                30000 + i as i64 * 750,
                &cfg,
                "Matchmaking",
                "x",
                &db,
                None,
                &mut vec![],
                &mut acted,
            )?;
            assert_eq!(c.posts.get(), count, "{state}");
            assert_eq!(flow.ready_sent, sent, "{state}");
        }
        Ok(())
    }

    #[test]
    fn retry_only_while_unanswered() -> Result<()> {
        let db = Storage::open(":memory:")?;
        let mut cfg = AutomationConfig::default();
        let rule = cfg.ready.entry(2400).or_default();
        rule.accept = true;
        rule.delay = 2;
        cfg.save(&db)?;
        for fault in ["", "manual", "cancel", "account", "stale", "declined"] {
            let c = Client::default();
            c.queue.set(2400);
            c.fail_post.set(true);
            let mut flow = Flow::default();
            let mut acted = false;
            flow.enter("ReadyCheck", 0);
            let mut tick = |t| {
                flow.tick(
                    &c,
                    t,
                    &cfg,
                    "ReadyCheck",
                    "x",
                    &db,
                    None,
                    &mut vec![],
                    &mut acted,
                )
            };
            tick(0)?;
            assert!(tick(2000).is_err());
            c.fault.set(fault);
            tick(2750)?;
            tick(3500)?;
            assert_eq!(c.posts.get(), i32::from(fault.is_empty()), "{fault}");
        }
        Ok(())
    }

    #[test]
    fn checks_and_cancellation() -> Result<()> {
        let db = Storage::open(":memory:")?;
        let mut cfg = AutomationConfig::default();
        cfg.ready.insert(
            2400,
            Rule {
                accept: true,
                delay: 2,
                ..Default::default()
            },
        );
        cfg.ready.insert(
            450,
            Rule {
                decline: true,
                ..Default::default()
            },
        );
        cfg.save(&db)?;
        let c = Client::default();
        let mut flow = Flow::default();
        let mut acted = false;
        macro_rules! tick {
            ($time:expr) => {
                flow.tick(
                    &c,
                    $time,
                    &cfg,
                    "ReadyCheck",
                    "x",
                    &db,
                    None,
                    &mut vec![],
                    &mut acted,
                )
            };
        }
        for q in [2410,2450,420] {
            cfg.ready.entry(q).or_default().accept = true;
        }
        for q in [0, 3140, 3240, 9999, 420, 2410, 2450] {
            c.queue.set(q);
            tick!(0)?;
            tick!(2200)?;
            assert_eq!(c.posts.get(), 0);
        }
        c.queue.set(2400);
        for fault in [
            "error", "cancel", "phase", "custom", "game", "stale", "account", "region", "ended",
            "manual", "queue", "expired", "pause",
        ] {
            flow.enter("ReadyCheck", 0);
            acted = false;
            tick!(0)?;
            if fault == "queue" {
                c.queue.set(2401);
            }
            if fault == "pause" {
                let mut paused = cfg.clone();
                paused.ready.get_mut(&2400).unwrap().pause = true;
                paused.save(&db)?;
            }
            c.fault.set(fault);
            assert_eq!(
                tick!(if fault == "expired" { 13000 } else { 2100 }).is_err(),
                fault == "error"
            );
            c.fault.set("");
            c.queue.set(2400);
            cfg.save(&db)?;
            tick!(2200)?;
            assert_eq!(c.posts.get(), 0, "{fault}");
        }
        flow.enter("ReadyCheck", 0);
        acted = false;
        tick!(0)?;
        c.queue.set(450);
        tick!(2100)?;
        assert_eq!(c.posts.get(), 0);
        for q in [2400, 2401, 2403, 2405, 450] {
            flow.enter("ReadyCheck", 0);
            acted = false;
            c.queue.set(q);
            c.posts.set(0);
            tick!(0)?;
            assert_eq!(c.posts.get(), if q == 450 { -1 } else { 0 });
            tick!(2000)?;
            tick!(3000)?;
            assert_eq!(c.posts.get(), if q == 450 { -1 } else { 1 });
        }
        flow.enter("ReadyCheck", 0);
        acted = false;
        c.posts.set(0);
        c.on_recheck.set("manual");
        tick!(0)?;
        assert_eq!(c.posts.get(), 0);
        Ok(())
    }
}
