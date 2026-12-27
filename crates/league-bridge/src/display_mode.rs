// Only the LCU video setting is changed. No game files, process or window handles.
use super::*;
use automation::{Actions, Guarded};
use std::sync::{Mutex, Weak};

const SETTINGS: &str = "/lol-game-settings/v1/game-settings";
const FLOW: &str = "/lol-gameflow/v1/session";
const ME: &str = "/lol-summoner/v1/current-summoner";
const ERROR: &str = "未能确认无边框模式，请在游戏视频设置中检查";

fn selected(session: &Value, me: &str) -> Option<i64> {
    let game = session["gameId"].as_i64().filter(|g| *g > 0)?;
    let cell = session["localPlayerCellId"].as_i64().filter(|c| *c >= 0)?;
    let team = session["myTeam"].as_array()?;
    let mut local = team.iter().filter(|r| r["cellId"] == cell);
    if me.is_empty()
        || local.next()?["puuid"] != me
        || local.next().is_some()
        || team.iter().filter(|v| v["puuid"] == me).count() != 1
        || session["timer"]["phase"] == "FINALIZATION"
    {
        return None;
    }
    Some(game)
}
fn current(v: &Value, game: i64) -> bool {
    let d = &v["gameData"];
    v["phase"] == "ChampSelect"
        && d["gameId"] == game
        && d["queue"]["id"] == 2400
        && d.get("queueId").is_none_or(|n| n == 2400)
        && v.get("queueId").is_none_or(|n| n == 2400)
        && v["queue"].get("id").is_none_or(|n| n == 2400)
        && v.get("gameId").is_none_or(|n| n == game)
}
fn mode(v: &Value) -> Result<u8> {
    match &v["General"]["WindowMode"] {
        n if n == 0 || n == "0" => Ok(0),
        n if n == 1 || n == "1" => Ok(1),
        n if n == 2 || n == "2" => Ok(2),
        _ => Err("游戏显示模式未知".into()),
    }
}

fn apply(c: &impl Actions, game: i64, me: &str, valid: impl Fn() -> bool) -> Result<()> {
    let authorized = || valid() && !c.automation_paused();
    if !authorized() || !current(&c.read(FLOW)?, game) || !authorized() {
        return Ok(());
    }
    if mode(&c.read(SETTINGS)?)? != 0 || !authorized() {
        return Ok(());
    }
    // The first two requests can span a dodge, relog or start of the game.
    if c.read(ME)?["puuid"] != me
        || !authorized()
        || !current(&c.read(FLOW)?, game)
        || !authorized()
    {
        return Ok(());
    }
    c.write(
        SETTINGS,
        reqwest::Method::PATCH,
        serde_json::json!({"General":{"WindowMode":2}}),
    )?;
    if !authorized() {
        return Ok(());
    }
    c.save_game_settings()?;
    if authorized() && mode(&c.read(SETTINGS)?)? != 2 {
        return Err(ERROR.into());
    }
    Ok(())
}

#[derive(Default)]
struct State {
    enabled: bool,
    last: Option<(i64, String, String, Arc<()>)>,
}
#[derive(Default, Clone)]
pub(super) struct Switch(Arc<Mutex<State>>);
impl Switch {
    pub(super) fn enable(&self, enabled: bool) {
        let mut state = self.0.lock().unwrap();
        state.enabled = enabled;
        if !enabled {
            state.last = None;
        }
    }
    pub(super) fn clear(&self) {
        self.0.lock().unwrap().last = None;
    }
    fn begin(&self, game: i64, me: &str, region: &str) -> Option<Weak<()>> {
        let mut state = self.0.lock().unwrap();
        if !state.enabled
            || state
                .last
                .as_ref()
                .is_some_and(|(g, m, r, _)| *g == game && m == me && r == region)
        {
            return None;
        }
        let token = Arc::new(());
        let lease = Arc::downgrade(&token);
        state.last = Some((game, me.into(), region.into(), token));
        Some(lease)
    }
    pub(super) fn schedule(
        &self,
        selection: Option<&Value>,
        me: &str,
        shared: &history::Shared,
        paused: &Arc<AtomicU64>,
        resumed: u64,
    ) {
        let Some(game) = selection.and_then(|v| selected(v, me)) else {
            self.clear();
            return;
        };
        let Some(c) = shared.lock().unwrap().privacy.current().cloned() else {
            return;
        };
        let Some(token) = self.begin(game, me, &c.c.platform_id) else {
            return;
        };
        let account = me.to_owned();
        let epoch = paused.clone();
        let state = shared.clone();
        // Keep settings I/O off the polling loop and the independent draft window's deadline.
        if thread::Builder::new()
            .name("game-display".into())
            .spawn(move || {
                let actions = Guarded(&c, &epoch, resumed);
                let valid = || token.strong_count() > 0 && c.active.load(Ordering::Acquire);
                if apply(&actions, game, &account, valid).is_err()
                    && valid()
                    && !actions.automation_paused()
                {
                    state.lock().unwrap().warn(ERROR);
                }
            })
            .is_err()
        {
            shared.lock().unwrap().warn(ERROR);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::{Cell, RefCell};
    struct Fake {
        initial: Value,
        current: RefCell<Value>,
        owner: &'static str,
        flow: Value,
        phase_changed: bool,
        fail_save: bool,
        ignore_patch: bool,
        canceled: Cell<bool>,
        pause_at: usize,
        calls: RefCell<Vec<String>>,
    }
    impl Fake {
        fn video(mode: Value) -> Self {
            let initial = json!({"General":{"WindowMode":mode,"Width":1920,"Height":1080},"Sound":{"Volume":44}});
            Self {
                current: RefCell::new(initial.clone()),
                initial,
                owner: "self",
                flow: json!({"phase":"ChampSelect","gameData":{"gameId":34,"queue":{"id":2400}}}),
                phase_changed: false,
                fail_save: false,
                ignore_patch: false,
                canceled: Cell::new(false),
                pause_at: usize::MAX,
                calls: Default::default(),
            }
        }
        fn record(&self, line: &str) {
            let mut paths = self.calls.borrow_mut();
            paths.push(line.to_owned());
            if paths.len() == self.pause_at {
                self.canceled.set(true);
            }
        }
        fn changes(&self) -> Vec<String> {
            self.calls
                .borrow()
                .iter()
                .filter(|k| !k.starts_with("GET"))
                .cloned()
                .collect()
        }
    }
    impl Actions for Fake {
        fn read(&self, path: &str) -> Result<Value> {
            self.record(&format!("GET {path}"));
            match path {
                SETTINGS => Ok(self.current.borrow().clone()),
                FLOW if self.phase_changed && self.calls.borrow().len() > 1 => {
                    Ok(json!({"phase":"InProgress"}))
                }
                FLOW => Ok(self.flow.clone()),
                ME => Ok(json!({"puuid":self.owner})),
                _ => panic!(),
            }
        }
        fn post(&self, path: &str) -> Result<()> {
            assert_eq!(path, "/lol-game-settings/v1/save");
            self.record("SAVE");
            if self.fail_save {
                return Err("fixture".into());
            }
            Ok(())
        }
        fn write(&self, path: &str, method: reqwest::Method, body: Value) -> Result<()> {
            assert_eq!(path, SETTINGS);
            assert_eq!(method, reqwest::Method::PATCH);
            assert_eq!(body, json!({"General":{"WindowMode":2}}));
            self.record("PATCH");
            if !self.ignore_patch {
                self.current.borrow_mut()["General"]["WindowMode"] = json!(2);
            }
            Ok(())
        }
        fn automation_paused(&self) -> bool {
            self.canceled.get()
        }
        fn play_again(&self) -> Result<()> {
            panic!()
        }
        fn accept_ready_check(&self) -> Result<()> {
            panic!()
        }
        fn swap_bench_champion(&self, _: i64, _: &str) -> Result<()> {
            panic!()
        }
    }
    #[test]
    fn borderless_only_fullscreen() -> Result<()> {
        for n in [
            json!(0),
            json!("0"),
            json!(1),
            json!(2),
            json!("1"),
            json!("2"),
        ] {
            let c = Fake::video(n);
            apply(&c, 34, "self", || true)?;
            if mode(&c.initial)? == 0 {
                assert_eq!(c.changes(), ["PATCH", "SAVE"]);
                let mut expected = c.initial.clone();
                expected["General"]["WindowMode"] = json!(2);
                assert_eq!(*c.current.borrow(), expected);
                assert_eq!(c.calls.borrow().last(), Some(&format!("GET {SETTINGS}")));
            } else {
                assert_eq!(c.initial, *c.current.borrow());
                assert!(c.changes().is_empty());
            }
        }
        for bad in [Value::Null, json!(false), json!("00"), json!(-1), json!(3)] {
            let c = Fake::video(bad);
            assert!(apply(&c, 34, "self", || true).is_err());
            assert!(c.changes().is_empty());
        }
        Ok(())
    }
    #[test]
    fn borderless_never_patches_late_or_mismatched_contexts() -> Result<()> {
        for index in 0..10 {
            let mut c = Fake::video(json!(0));
            match index {
                0 => c.flow["gameData"]["gameId"] = json!(36),
                1 => c.flow["gameData"]["queue"]["id"] = json!(450),
                2 => c.phase_changed = true,
                3 => c.owner = "other",
                4 => c.flow["gameData"]["queueId"] = json!(450),
                5 => c.flow["phase"] = json!("InProgress"),
                _ => c.pause_at = index - 5,
            }
            apply(&c, 34, "self", || true)?;
            assert!(c.changes().is_empty(), "{index}");
        }
        for ignore in [true, false] {
            let mut c = Fake::video(json!(0));
            c.ignore_patch = ignore;
            c.fail_save = !ignore;
            assert!(apply(&c, 34, "self", || true).is_err());
            assert_eq!(c.changes(), ["PATCH", "SAVE"]);
        }
        Ok(())
    }
    #[test]
    fn borderless_needs_new_opt_in_and_cancels_immediately() -> Result<()> {
        let db = Storage::open(":memory:")?;
        db.save_setting("automation", r#"{"borderless":true,"history":true}"#)?;
        let mut config = AutomationConfig::load(&db)?;
        assert!(!config.borderless && config.history);
        config.borderless = true;
        config.save(&db)?;
        assert!(AutomationConfig::load(&db)?.borderless);
        let (tx, _rx) = CommandSender::channel();
        assert!(tx.send(Command::Configure(config.clone())).is_ok());
        let lease = tx.display.begin(3, "account", "region").unwrap();
        assert!(tx.pause_automation(true));
        assert!(lease.upgrade().is_none());
        let second = tx.display.begin(3, "account", "region").unwrap();
        config.borderless = false;
        assert!(tx.send(Command::Configure(config)).is_ok());
        assert!(second.upgrade().is_none());
        Ok(())
    }
    #[test]
    fn borderless_gate() {
        let mut draft = json!({"gameId":34,"localPlayerCellId":0,"myTeam":[{"puuid":"self","cellId":0}],"timer":{"phase":"PLANNING"}});
        assert_eq!(selected(&draft, "self"), Some(34));
        assert_eq!(selected(&draft, "other"), None);
        draft["timer"]["phase"] = json!("FINALIZATION");
        assert_eq!(selected(&draft, "self"), None);
        draft["timer"]["phase"] = json!("PLANNING");
        draft["myTeam"]
            .as_array_mut()
            .unwrap()
            .push(json!({"cellId":0,"puuid":"self"}));
        assert_eq!(selected(&draft, "self"), None);
        draft["myTeam"][1]["cellId"] = json!(1);
        assert_eq!(selected(&draft, "self"), None);
        let gate = Switch::default();
        assert!(gate.begin(34, "self", "foo").is_none());
        gate.enable(true);
        let old = gate.begin(34, "self", "foo").unwrap();
        assert!(gate.begin(34, "self", "foo").is_none());
        let next = gate.begin(34, "self", "bar").unwrap();
        assert_eq!(old.strong_count(), 0);
        gate.enable(false);
        assert_eq!(next.strong_count(), 0);
        assert!(gate.begin(34, "self", "bar").is_none());
        gate.enable(true);
        let third = gate.begin(34, "self", "bar").unwrap();
        gate.clear();
        assert_eq!(third.strong_count(), 0);
    }
}
