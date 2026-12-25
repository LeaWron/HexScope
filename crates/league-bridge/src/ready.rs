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
fn mode(queue: u32) -> u32 {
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
    game: u64,
    lobby: String,
    account: String,
    region: String,
    rule: Rule,
    since: i64,
}

fn snapshot(
    c: &impl Actions,
    cfg: &AutomationConfig,
    me: &str,
    since: i64,
) -> Result<Option<Pending>> {
    let search = c.read("/lol-matchmaking/v1/search")?;
    let Some(queue) = search["queueId"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
    else {
        return Ok(None);
    };
    let Some(rule) = cfg.active(mode(queue)) else {
        return Ok(None);
    };
    let session = c.read("/lol-gameflow/v1/session")?;
    let data = &session["gameData"];
    if search["searchState"] != "Found"
        || session["phase"] != "ReadyCheck"
        || data["isCustomGame"] != false
        || data["queue"]["id"] != queue
    {
        return Ok(None);
    }
    let region = c.ready_region();
    if region.is_empty()
        || region == "TENCENT"
        || me.trim().is_empty()
        || c.read("/lol-summoner/v1/current-summoner")?["puuid"] != me
    {
        return Ok(None);
    }
    let check = c.read("/lol-matchmaking/v1/ready-check")?;
    if check["state"] != "InProgress"
        || check["playerResponse"] != "None"
        || check["suppressUx"] == true
        || check["timer"].as_f64().is_some_and(|t| t < 0.)
    {
        return Ok(None);
    }
    Ok(Some(Pending {
        queue,
        rule,
        since,
        region,
        account: me.to_owned(),
        lobby: string(&search["lobbyId"]),
        game: data["gameId"].as_u64().unwrap_or_default(),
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
    ) -> Result<()> {
        // Taking the old timer first also invalidates it on every read error.
        let old = self.ready.take();
        if cfg.ready_count() == 0 || *acted {
            return Ok(());
        }
        // Bound the lifetime even if a client keeps reporting the same stale phase.
        let started = std::time::Instant::now();
        let age = time - self.start;
        const WINDOW_MS: i64 = 12_000;
        if !(0..WINDOW_MS).contains(&age) {
            *acted = true;
            return Ok(());
        }
        let Some(mut current) = snapshot(c, cfg, me, time)? else {
            return Ok(());
        };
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
        if snapshot(c, cfg, me, current.since)?.as_ref() != Some(&current)
            || AutomationConfig::load(db)?.active(mode(current.queue)) != Some(current.rule)
            || started.elapsed().as_millis() >= (WINDOW_MS - age) as u128
        {
            return Ok(());
        }
        *acted = true;
        if current.rule.decline {
            c.post("/lol-matchmaking/v1/ready-check/decline")
        } else {
            c.accept_ready_check()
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
    }
    impl Actions for Client {
        fn read(&self, path: &str) -> Result<Value> {
            let f = self.fault.get();
            let q = self.queue.get();
            Ok(match path {
                "/lol-matchmaking/v1/search" if f == "error" => return Err("mock".into()),
                "/lol-matchmaking/v1/search" => {
                    json!({"queueId":q,"searchState":if f=="cancel"{"Canceled"}else{"Found"}})
                }
                "/lol-gameflow/v1/session" => {
                    json!({"phase":if f=="phase"{"Lobby"}else{"ReadyCheck"},"gameData":{"isCustomGame":f=="custom","gameId":if f=="game"{2}else{1},"queue":{"id":if f=="stale"{450}else{q}}}})
                }
                "/riotclient/region-locale" => json!({"region":if f=="region"{"HN2"}else{"HN1"}}),
                "/lol-summoner/v1/current-summoner" => {
                    json!({"puuid":if f=="account"{"y"}else{"x"}})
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
        for q in [0, 3140, 3240, 9999, 420, 2450] {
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
