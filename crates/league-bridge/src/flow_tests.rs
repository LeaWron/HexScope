use super::*;
use serde_json::json;
use std::cell::{Cell, RefCell};
#[derive(Default)]
struct Mock {
    lobby: Value,
    session: Value,
    queue: Value,
    returns: Cell<usize>,
    searches: Cell<usize>,
    fail_return: Cell<bool>,
    swaps: RefCell<Vec<i64>>,
    patches: RefCell<Vec<Value>>,
}
impl Actions for Mock {
    fn read(&self, path: &str) -> Result<Value> {
        match path {
            "/lol-lobby/v2/lobby" => Ok(self.lobby.clone()),
            "/lol-champ-select/v1/session" => Ok(self.session.clone()),
            "/lol-gameflow/v1/session" => Ok(self.queue.clone()),
            "/lol-honor-v2/v1/ballot/" => Err("ballot unavailable".into()),
            _ => panic!(),
        }
    }
    fn post(&self, path: &str) -> Result<()> {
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
    fn write(&self, _: &str, _: reqwest::Method, body: Value) -> Result<()> {
        self.patches.borrow_mut().push(body);
        Ok(())
    }
    fn accept_ready_check(&self) -> Result<()> {
        panic!()
    }
    fn swap_bench_champion(&self, id: i64, _: &str) -> Result<()> {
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
        meta.kit
            .bands
            .entry(key.into())
            .or_default()
            .insert(hero.id, Default::default());
    }
    assert!(db.save_meta_snapshot(&meta).is_err());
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
    assert!(tick(&c, 3200).is_err());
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
                session: json!({"benchEnabled":enabled,"timer":{"phase":phase},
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
            let blocked = !enabled || phase == "FINALIZATION";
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
        c.session = json!({"gameId":game,"localPlayerCellId":0,"myTeam":[{"cellId":0,"team":team,"championId":1}],"benchChampions":[{"championId":2}]});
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
        tx.send(Command::Swap(2)).unwrap();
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
        tx.send(Command::Swap(2)).unwrap();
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
