use super::*;
use serde_json::json;
use std::cell::{Cell, RefCell};
#[derive(Default)]
struct Mock {
    lobby: Value,
    ballot: Value,
    submitted: Cell<usize>,
    session: Value,
    first_session: RefCell<Option<Value>>,
    timeout: bool,
    queue: Value,
    returns: Cell<usize>,
    searches: Cell<usize>,
    fail_return: Cell<bool>,
    reject_swap: bool,
    swaps: RefCell<Vec<i64>>,
    patches: RefCell<Vec<Value>>,
}
impl Actions for Mock {
    fn read(&self, path: &str) -> Result<Value> {
        match path {
            "/lol-summoner/v1/current-summoner" => Ok(json!({"puuid":"me"})),
            "/lol-champ-select/v1/pickable-champion-ids" => Ok(json!([2,3,67,245])),
            "/lol-lobby/v2/lobby" => Ok(self.lobby.clone()),
            "/lol-champ-select/v1/session" if self.timeout && self.first_session.borrow().is_none() =>
                Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()),
            "/lol-champ-select/v1/session" => Ok(self.first_session.take().unwrap_or_else(|| self.session.clone())),
            "/lol-gameflow/v1/session" => Ok(self.queue.clone()),
            "/lol-honor-v2/v1/ballot/" if !self.ballot.is_null() => Ok(self.ballot.clone()),
            "/lol-honor-v2/v1/ballot/" => Err("ballot unavailable".into()),
            _ => panic!(),
        }
    }
    fn post(&self, path: &str) -> Result<()> {
        if path == "/lol-honor/v1/ballot" {
            self.submitted.set(self.submitted.get() + 1);
            return Ok(());
        }
        assert!(path.ends_with("/search"));
        self.searches.set(self.searches.get() + 1);
        Ok(())
    }
    fn play_again(&self) -> Result<()> {
        self.returns.set(self.returns.get() + 1);
        if self.fail_return.replace(false) {
            return Err("failed".into());
        }
        Ok(())
    }
    fn write(&self, path: &str, method: reqwest::Method, body: Value) -> Result<()> {
        if path == "/lol-honor/v1/honor" {
            assert_eq!(method, reqwest::Method::POST);
        } else {
            assert_eq!(path, "/lol-champ-select/v1/session/my-selection");
            assert_eq!(method, reqwest::Method::PATCH);
        }
        self.patches.borrow_mut().push(body);
        Ok(())
    }
    fn accept_ready_check(&self) -> Result<()> {
        panic!()
    }
    fn swap_bench_champion(&self, id: i64, _: &str) -> Result<()> {
        if self.reject_swap {
            return Err("客户端拒绝换入".into());
        }
        self.swaps.borrow_mut().push(id);
        Ok(())
    }
}
#[test]
fn return_and_search() -> Result<()> {
    let db = Storage::open(":memory:")?;
    for route in [
        "direct",
        "None",
        "Matchmaking",
        "expired",
        "cancel",
        "member",
        "busy",
        "GameStart",
        "long_none",
    ] {
        let mut c = Mock::default();
        c.fail_return.set(true);
        let mut cfg = AutomationConfig {
            honor: true,
            auto_play_again: true,
            search: true,
            search_delay: 2,
            ..Default::default()
        };
        let mut f = Flow::default();
        let mut acted = false;
        f.enter("EndOfGame", 0);
        for t in [0, 100, 200] {
            assert!(
                f.tick(
                    &c,
                    t,
                    &cfg,
                    "EndOfGame",
                    "me",
                    &db,
                    None,
                    &mut vec![],
                    &mut acted
                )
                .is_err()
            );
        }
        assert_eq!(c.returns.get(), 2);
        assert!(acted);
        if matches!(route, "None" | "Matchmaking" | "GameStart" | "long_none") {
            let phase = if route == "long_none" { "None" } else { route };
            f.enter(phase, 300);
            f.tick(
                &c,
                if route == "long_none" { 4500 } else { 300 },
                &cfg,
                phase,
                "me",
                &db,
                None,
                &mut vec![],
                &mut false,
            )?;
        }
        let start = if route == "expired" {
            31000
        } else if route == "None" {
            1000
        } else {
            5000
        };
        f.enter("Lobby", start);
        acted = false;
        cfg.search = route != "cancel";
        c.lobby = json!({"localMember":{"isLeader":route!="member"},"searchState":if route=="busy"{"Searching"}else{"None"}});
        f.tick(
            &c,
            start,
            &cfg,
            "Lobby",
            "me",
            &db,
            None,
            &mut vec![],
            &mut acted,
        )?;
        assert_eq!(c.searches.get(), 0);
        cfg.search = true;
        c.lobby = json!({"localMember":{"isLeader":true}});
        for t in [2000, 3000] {
            f.tick(
                &c,
                start + t,
                &cfg,
                "Lobby",
                "me",
                &db,
                None,
                &mut vec![],
                &mut acted,
            )?;
        }
        assert_eq!(
            c.searches.get(),
            usize::from(matches!(route, "direct" | "None")),
            "{route}"
        );
    }
    Ok(())
}
#[test]
fn manual_override_and_spells() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let mut c = Mock::default();
    let mut f = Flow::default();
    let mut cfg = AutomationConfig {
        bench_quick_swap: true,
        grab: true,
        pool: vec![2],
        delay: 500,
        ..Default::default()
    };
    f.enter("ChampSelect", 0);
    for (t, id, swap) in [
        (0, 1, None),
        (400, 0, None),
        (600, 1, None),
        (700, 1, Some(3)),
        (2000, 3, None),
        (3000, 3, None),
    ] {
        c.session = json!({"benchChampions":[{"championId":2},{"championId":3}],"localPlayerCellId":0,"myTeam":[{"cellId":0,"championId":id}]});
        f.tick(
            &c,
            t,
            &cfg,
            "ChampSelect",
            "me",
            &db,
            swap,
            &mut vec![],
            &mut false,
        )?;
    }
    assert_eq!(*c.swaps.borrow(), [3]);
    cfg.spells = true;
    cfg.spell_band = 3;
    let mut meta = MetaSnapshot {
        source: "aramkit".into(),
        patch_version: "16.24".into(),
        ..Default::default()
    };
    let hero: ChampionMeta = serde_json::from_value(
        json!({"id":3,"tier":"A","win_rate":0.5,"balance":"","augments":[],"combos":[],"build":[],"spells":[{"group":"","ids":[4,7],"games":50,"win_rate":0.5,"low_sample":false}]}),
    )?;
    meta.champions.push(hero.clone());
    meta.kit.date = "2026-12-25".into();
    meta.kit.data_path = "batch".into();
    meta.kit.resource_path = "assets".into();
    for key in ["all", "high"] {
        meta.kit.bands.entry(key.into()).or_default().insert(hero.id, Default::default());
    }
    db.save_meta_snapshot(&meta)?;
    assert_eq!(db.kit_spell_ids(3, 0)?, Some(vec![4, 7]));
    assert_eq!(db.kit_spell_ids(3, 3)?, None);
    let mut tick = |c: &Mock, t| {
        f.tick(
            c,
            t,
            &cfg,
            "ChampSelect",
            "me",
            &db,
            None,
            &mut vec![],
            &mut false,
        )
    };
    assert!(tick(&c, 3100).is_err());
    c.queue = json!({"gameData":{"queue":{"id":450}}});
    tick(&c, 3200)?;
    c.queue = json!({"gameData":{"queue":{"id":2400}}});
    assert!(c.patches.borrow().is_empty());
    meta.bands.insert("high".into(), vec![hero]);
    db.save_meta_snapshot(&meta)?;
    tick(&c, 3300)?;
    tick(&c, 3400)?;
    assert_eq!(*c.patches.borrow(), [json!({"spell1Id":4,"spell2Id":7})]);
    assert_eq!(
        AutomationConfig {
            borderless: true,
            ..Default::default()
        }
        .enabled(),
        1
    );
    Ok(())
}

#[test]
fn blocked_bench_rechecks_manual_and_auto() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let cfg = AutomationConfig {
        grab: true,
        bench_quick_swap: true,
        pool: vec![2],
        delay: 0,
        ..Default::default()
    };
    for (enabled, phase) in [
        (false, "PLANNING"),
        (true, "FINALIZATION"),
        (true, "PLANNING"),
    ] {
        for swap in [None, Some(2)] {
            let c = Mock {
                session: json!({"queueId":2400,"benchEnabled":enabled,"timer":{"phase":phase},
                    "benchChampions":[{"championId":2}],"localPlayerCellId":0,
                    "myTeam":[{"cellId":0,"championId":1}]}),
                ..Default::default()
            };
            let mut flow = Flow::default();
            flow.enter("ChampSelect", 0);
            let result = flow.tick(
                &c,
                1,
                &cfg,
                "ChampSelect",
                "me",
                &db,
                swap,
                &mut vec![],
                &mut false,
            );
            let blocked = !enabled;
            assert_eq!(c.swaps.borrow().is_empty(), blocked);
            assert_eq!(result.is_err(), blocked && swap.is_some());
        }
    }
    Ok(())
}

#[test]
fn delayed_swap_restarts_on_new_selection() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let cfg = AutomationConfig {
        grab: true,
        pool: vec![2],
        delay: 500,
        ..Default::default()
    };
    let mut flow = Flow::default();
    let mut c = Mock::default();
    for (t, game, team, count) in [
        (0, 1, 100, 0),
        (500, 2, 100, 0),
        (1000, 2, 200, 0),
        (1500, 2, 200, 1),
    ] {
        c.session = json!({"queueId":2400,"benchEnabled":true,"gameId":game,"localPlayerCellId":0,"myTeam":[{"cellId":0,"team":team,"championId":1}],"benchChampions":[{"championId":2}]});
        flow.tick(
            &c,
            t,
            &cfg,
            "ChampSelect",
            "me",
            &db,
            None,
            &mut vec![],
            &mut false,
        )?;
        assert_eq!(c.swaps.borrow().len(), count, "t={t}");
    }
    Ok(())
}

#[test]
fn queued_actions_follow_observed_context() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let cfg = AutomationConfig {
        bench_quick_swap: true,
        ..Default::default()
    };
    let (tx, rx) = CommandSender::channel();
    let mut ctx = CommandContext::default();
    let mut flow = Flow::default();
    let mut c = Mock::default();
    let mut tick = |flow: &mut Flow, game, team, phase: &str, swap| {
        c.session = json!({"gameId":game,"timer":{"phase":phase},"localPlayerCellId":0,"myTeam":[{"cellId":0,"team":team,"championId":1}],"benchChampions":[{"championId":2}]});
        flow.tick(
            &c,
            0,
            &cfg,
            "ChampSelect",
            "me",
            &db,
            swap,
            &mut vec![],
            &mut false,
        )
    };
    let select = "ChampSelect";
    tick(&mut flow, 1, 100, "PLANNING", None)?;
    let initial = ctx.observe(true, "me", "HN1", select, &flow);
    tx.published.store(initial, Ordering::Release);
    for _ in 0..3 {
        tx.tx.send((tx.published.load(Ordering::Acquire), Command::Swap(2))).unwrap();
    }
    let take = |epoch| {
        let (stamp, cmd) = rx.try_recv().unwrap();
        match current_command(stamp, epoch, cmd) {
            Some(Command::Swap(id)) => Some(id),
            _ => None,
        }
    };
    let valid = take(ctx.observe(true, "me", "HN1", select, &flow));
    assert_eq!(valid, Some(2));
    tick(&mut flow, 1, 100, "PLANNING", valid)?;
    tick(&mut flow, 2, 100, "PLANNING", take(initial))?;
    assert!(take(ctx.observe(true, "me", "HN1", select, &flow)).is_none());
    tick(&mut flow, 2, 200, "PLANNING", Some(2))?;
    for (online, id, r, p) in [
        (true, "other", "HN1", select),
        (true, "me", "HN2", select),
        (false, "me", "HN1", select),
        (true, "me", "HN1", "Lobby"),
    ] {
        let stamp = ctx.observe(true, "me", "HN1", select, &flow);
        tx.published.store(stamp, Ordering::Release);
        tx.tx.send((tx.published.load(Ordering::Acquire), Command::Swap(2))).unwrap();
        ctx.observe(online, id, r, p, &flow);
        assert!(take(ctx.observe(true, "me", "HN1", select, &flow)).is_none());
    }
    assert_eq!(*c.swaps.borrow(), [2]);
    Ok(())
}

#[test]
fn bench_preserves_slots_without_expanding_actions() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let cfg = AutomationConfig {
        bench_quick_swap: true,
        grab: true,
        pool: vec![0, -1],
        ..Default::default()
    };
    let mut flow = Flow::default();
    let mut c = Mock::default();
    let mut next = vec![];
    let ids = [8, 2, 11, 4, 1, 12, 7, 3, 9, 6, 5, 10];
    for count in [10, 12] {
        c.session = json!({"gameId":1,"localPlayerCellId":0,"myTeam":[{"cellId":0,"championId":31}],"benchChampions":ids[..count].iter().map(|id| json!({"championId":id,"isPriority":id%2==0})).collect::<Vec<_>>()});
        flow.tick(
            &c,
            0,
            &cfg,
            "ChampSelect",
            "me",
            &db,
            None,
            &mut next,
            &mut false,
        )?;
        assert_eq!(next, ids[..count]);
    }
    assert!(flow.confirm_bench(None).is_empty());
    let mut latest = c.session.clone();
    latest["benchChampions"] = json!([{"championId":12},null,{"championId":8}]);
    assert_eq!(flow.confirm_bench(Some(&latest)), [12, 0, 8]);
    latest["gameId"] = json!(2);
    assert!(flow.confirm_bench(Some(&latest)).is_empty());
    c.session["benchChampions"] = json!([{"championId":8},null,{},{"championId":0},{"championId":-1},{"championId":"1"},{"championId":8},{"championId":99999}]);
    for swap in [None, Some(0), Some(-1)] {
        flow.tick(
            &c,
            1,
            &cfg,
            "ChampSelect",
            "me",
            &db,
            swap,
            &mut next,
            &mut false,
        )?;
        assert_eq!(next, [8, 0, 0, 0, 0, 0, 8, 99999]);
    }
    c.session = json!({"myTeam":[{"championId":8}],"benchChampions":[{"championId":2}]});
    for _ in 0..2 {
        flow.tick(
            &c,
            2,
            &cfg,
            "ChampSelect",
            "me",
            &db,
            Some(2),
            &mut next,
            &mut false,
        )?;
    }
    assert!(c.swaps.borrow().is_empty());
    c.session["benchEnabled"] = json!(false);
    flow.tick(
        &c,
        3,
        &cfg,
        "ChampSelect",
        "me",
        &db,
        None,
        &mut next,
        &mut false,
    )?;
    assert!(next.is_empty());
    assert!(bench_slots(&json!({"championIds":[1,2]})).is_empty());
    Ok(())
}

#[test]
fn draft_actions_without_automation() -> Result<()> {
    let db = Storage::open(":memory:")?;
    for (phase, expected) in [("BAN_PICK", 245), ("FINALIZATION", 67)] {
        let mut c = Mock {
            queue: json!({"phase":"ChampSelect","gameData":{"gameId":92,"queueId":2400}}),
            session: json!({"gameId":91,"benchEnabled":true,"timer":{"phase":phase},
                "allowSubsetChampionPicks":true,"inventoryDraft":{"subsetChampionIds":[245]},
                "benchChampions":[{"championId":67}],
                "localPlayerCellId":0,"myTeam":[{"cellId":0,"puuid":"me","championId":777}]}),
            ..Default::default()
        };
        let mut flow = Flow::default();
        for request in [
            None,
            Some((90, 777, DraftAction::Swap(expected))),
            Some((91, 67, DraftAction::Spells([4, 7]))),
            Some((91, 777, DraftAction::Spells([4, 32]))),
            Some((91, 777, DraftAction::Swap(expected))),
        ] {
            let (tx, rx) = mpsc::channel();
            flow.request = request.map(|(g, h, a)| (g, h, a, tx));
            flow.tick(
                &c,
                0,
                &Default::default(),
                "ChampSelect",
                "me",
                &db,
                None,
                &mut vec![],
                &mut false,
            )?;
            if let Some((g, h, _)) = request {
                assert_eq!(rx.try_recv().unwrap(), if (g,h) == (91,777) { DraftResult::Success } else { DraftResult::Stale });
            }
        }
        c.reject_swap = true;
        let (tx, rx) = mpsc::channel();
        flow.request = Some((91, 777, DraftAction::Swap(expected), tx));
        flow.tick(&c, 0, &Default::default(), "ChampSelect", "me", &db, None, &mut vec![], &mut false)?;
        assert_eq!(rx.try_recv().unwrap(), DraftResult::Failed("客户端拒绝换入".into()));
        assert_eq!(*c.swaps.borrow(), [expected]);
        assert_eq!(*c.patches.borrow(), [json!({"spell1Id":4,"spell2Id":32})]);
    }
    Ok(())
}

#[test]
fn subset_then_final_bench() -> Result<()> {
    let db = Storage::open(":memory:")?;
    for (phase, expected) in [("BAN_PICK", 245), ("FINALIZATION", 67)] {
        let c = Mock {
            session: json!({"queueId":2400,"benchEnabled":true,"timer":{"phase":phase},
                "allowSubsetChampionPicks":true,"inventoryDraft":{"subsetChampionIds":[245]},
                "benchChampions":[{"championId":99},{"championId":67}],
                "localPlayerCellId":0,"myTeam":[{"cellId":0,"puuid":"me","championId":777}]}),
            ..Default::default()
        };
        let cfg = AutomationConfig {
            grab: true,
            pool: vec![99, 67, 245],
            ..Default::default()
        };
        let mut flow = Flow::default();
        flow.tick(
            &c,
            0,
            &cfg,
            "ChampSelect",
            "me",
            &db,
            None,
            &mut vec![],
            &mut false,
        )?;
        assert_eq!(*c.swaps.borrow(), [expected]);
    }
    Ok(())
}

#[test]
fn changed_local_selection_cancels_writes() -> Result<()> {
    let before = json!({"gameId":9,"localPlayerCellId":0,"benchEnabled":true,
        "myTeam":[{"cellId":0,"puuid":"me","championId":777,"spell1Id":4,"spell2Id":6}],
        "benchChampions":[{"championId":67}]});
    let mut c = Mock {
        session: before.clone(),
        ..Default::default()
    };
    assert!(c.selection_unchanged(&before, Some(67))?);
    c.session["benchChampions"] = json!([]);
    assert!(!c.selection_unchanged(&before, Some(67))?);
    assert!(c.selection_unchanged(&before, None)?);
    c.session["myTeam"][0]["spell2Id"] = json!(7);
    assert!(!c.selection_unchanged(&before, None)?);
    Ok(())
}

#[test]
fn honor_once_unless_manual_or_empty() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let cfg = AutomationConfig { honor: true, ..Default::default() };
    for (votes, manual, expected) in [(1, false, 1), (0, false, 0), (2, true, 0)] {
        let mut c = Mock::default();
        c.ballot = json!({"gameId":91, "votePool":{"votes":votes},
            "eligibleAllies":[{"puuid":"me"},{"puuid":"bot","botPlayer":true},
                {"puuid":"ally"},{"puuid":"party"}],
            "honoredPlayers":[]});
        if manual {
            c.ballot["honoredPlayers"] = json!([{"recipientPuuid":"ally","honorType":"COOL"}]);
        }
        let mut flow = Flow::default();
        flow.party.push("party".into());
        for phase in ["PreEndOfGame", "EndOfGame"] {
            flow.enter(phase, 0);
            flow.tick(&c, 1, &cfg, phase, "me", &db, None, &mut vec![], &mut false)?;
        }
        assert_eq!(c.submitted.get(), expected);
        assert_eq!(c.patches.borrow().len(), expected);
        if expected == 1 {
            assert_eq!(c.patches.borrow()[0], json!({"recipientPuuid":"party","honorType":"HEART"}));
        }
    }
    Ok(())
}

#[test]
fn spell_queue_and_hero_changes() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let mut f = Flow::default();
    let mut c = Mock::default();
    for (enabled, queue, hero, writes) in [
        (false, 2400, 777, 0),
        (true, 2400, 777, 1),
        (true, 2400, 777, 1),
        (true, 420, 67, 1),
        (true, 450, 67, 1),
        (false, 450, 67, 1),
        (true, 2400, 67, 2),
    ] {
        let cfg = AutomationConfig { spells: enabled, spell_strategy: 1, ..Default::default() };
        c.queue = json!({"phase":"ChampSelect","gameData":{"gameId":92,"queueId":queue}});
        c.session = json!({"gameId":91,"queueId":450,"localPlayerCellId":0,
            "myTeam":[{"cellId":0,"puuid":"me","championId":hero,"spell1Id":4,"spell2Id":6}]});
        f.tick(&c, 0, &cfg, "ChampSelect", "me", &db, None, &mut vec![], &mut false)?;
        assert_eq!(c.patches.borrow().len(), writes);
    }
    Ok(())
}

#[test]
fn switch_round_trip_and_disabled_actions() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let mut cfg = AutomationConfig::load(&db)?;
    assert!(!cfg.show_draft_side);
    for enabled in [true, false] {
        cfg.show_draft_side = enabled;
        cfg.bench_quick_swap = enabled;
        cfg.grab = enabled;
        cfg.keep = enabled;
        cfg.spells = enabled;
        cfg.honor = enabled;
        cfg.auto_play_again = enabled;
        cfg.search = enabled;
        cfg.borderless = enabled;
        cfg.history = enabled;
        cfg.archive = enabled;
        cfg.hide_flash_tag = enabled;
        cfg.ready.entry(2400).or_default().accept = enabled;
        cfg.ready.entry(450).or_default().decline = enabled;
        cfg.pool = vec![67];
        cfg.save(&db)?;
        assert!(AutomationConfig::load(&db)? == cfg);
    }
    let c = Mock {
        session: json!({"benchEnabled":true,"localPlayerCellId":0,
            "myTeam":[{"cellId":0,"puuid":"me","championId":777}],
            "benchChampions":[{"championId":67}]}),
        lobby: json!({"localMember":{"isLeader":true}}),
        ..Default::default()
    };
    let mut f = Flow::default();
    for phase in ["ReadyCheck", "ChampSelect", "PreEndOfGame", "EndOfGame", "Lobby"] {
        f.enter(phase, 0);
        f.tick(&c, 100, &cfg, phase, "me", &db, Some(67), &mut vec![], &mut false)?;
    }
    assert!(c.swaps.borrow().is_empty() && c.patches.borrow().is_empty());
    assert_eq!((c.returns.get(), c.searches.get(), c.submitted.get()), (0, 0, 0));
    Ok(())
}

#[test]
fn automatic_swap_uses_current_observation() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let cfg = AutomationConfig {
        grab: true,
        pool: vec![67, 245],
        ..Default::default()
    };
    for (phase, target) in [("BAN_PICK", 245), ("FINALIZATION", 67)] {
        let session = |flag: Option<bool>| {
            let mut s = json!({"queueId":450,"gameId":91,"timer":{"phase":phase},"localPlayerCellId":0,
                "myTeam":[{"cellId":0,"puuid":"me","championId":777}],
                "allowSubsetChampionPicks":true,"inventoryDraft":{"subsetChampionIds":[245]},
                "benchChampions":[{"championId":67}]});
            if let Some(enabled) = flag {
                s["benchEnabled"] = json!(enabled);
            }
            s
        };
        for (first, second) in [
            (None, None),
            (Some(false), Some(false)),
            (Some(true), None),
            (Some(true), Some(false)),
            (Some(true), Some(true)),
        ] {
            let c = Mock {
                queue: json!({"gameData":{"gameId":92,"queue":{"id":2400}}}),
                first_session: RefCell::new(Some(session(first))),
                session: session(second),
                ..Default::default()
            };
            let mut flow = Flow::default();
            flow.watch_draft = true;
            let mut slots = vec![];
            for t in 0..2 {
                flow.tick(&c, t, &cfg, "ChampSelect", "me", &db, None, &mut slots, &mut false)?;
                if t == 0 && first.is_none() {
                    assert_eq!(slots, [67]);
                    assert_eq!(flow.draft_session.as_ref(), Some(&c.session));
                }
            }
            let expected = if first == Some(true) && second == Some(true) { vec![target] } else { vec![] };
            assert_eq!(*c.swaps.borrow(), expected, "{phase} {first:?} {second:?}");
        }
    }
    Ok(())
}

#[test]
fn session_timeout_blocks_writes_and_retains_selection() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let session = json!({"localPlayerCellId":1,"myTeam":[{"cellId":1,"puuid":"me","championId":7}],
        "benchEnabled":true,"benchChampions":[{"championId":2}]});
    let mut c = Mock {
        session: session.clone(),
        ..Default::default()
    };
    let mut flow = Flow {
        verify_roster: true,
        watch_draft: true,
        ..Default::default()
    };
    let mut bench = vec![];
    let cfg = AutomationConfig {
        bench_quick_swap: true,
        ..Default::default()
    };
    flow.tick(
        &c,
        0,
        &cfg,
        "ChampSelect",
        "me",
        &db,
        None,
        &mut bench,
        &mut false,
    )?;
    assert_eq!(bench, [2]);
    let old = flow.selection.clone();
    for n in 1..=4 {
        c.timeout = n <= 3;
        c.session["myTeam"][0]["puuid"] = json!("other");
        assert!(
            flow.tick(
                &c,
                n,
                &cfg,
                "ChampSelect",
                "me",
                &db,
                Some(2),
                &mut vec![],
                &mut false
            )
            .is_err()
        );
        assert!(flow.blocked && c.swaps.borrow().is_empty() && flow.selection == old);
        assert_eq!(retain_draft(flow.draft_read_failed, true), n <= 3);
        assert_eq!(flow.draft_read_failed, n <= 3);
    }
    Ok(())
}

#[test]
fn swap_rechecks_only_target_and_local_selection() -> Result<()> {
    let prior = json!({"localPlayerCellId":0,"gameId":1,"myTeam":[{"cellId":0,"puuid":"me","championId":7,"spell1Id":1}],
        "benchChampions":[{"championId":2},{"championId":3}],"benchEnabled":true,"timer":{"phase":"FINALIZATION"}});
    let mut c = Mock { session: prior.clone(), ..Default::default() };
    c.session["myTeam"][0]["spell1Id"] = json!(4);
    c.session["benchChampions"][1]["championId"] = json!(67);
    assert!(c.selection_unchanged(&prior, Some(2))?);
    assert!(!c.selection_unchanged(&prior, Some(3))?);
    assert!(!c.selection_unchanged(&prior, None)?);
    Ok(())
}

#[test]
fn unknown_or_display_only_queue_never_grabs() -> Result<()> {
    let db = Storage::open(":memory:")?;
    for q in [0,2410,2450,3240,3270,3280,9999] {
        let cfg = AutomationConfig { grab:true, pool:vec![2], ..Default::default() };
        let c = Mock { session:json!({"queueId":q,"benchEnabled":true,"localPlayerCellId":0,
            "myTeam":[{"cellId":0,"puuid":"me","championId":7}],"benchChampions":[{"championId":2}]}),
            ..Default::default() };
        Flow::default().tick(&c,0,&cfg,"ChampSelect","me",&db,None,&mut vec![],&mut false)?;
        assert!(c.swaps.borrow().is_empty());
    }
    Ok(())
}
