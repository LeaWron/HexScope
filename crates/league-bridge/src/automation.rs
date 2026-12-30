use super::*;
#[path = "ready.rs"]
mod ready;
use ready::Rule;
pub(super) use ready::{queue_id, queue_proof};
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AutomationConfig {
    pub ready: std::collections::BTreeMap<u32, Rule>,
    pub honor: bool,
    pub strategy: usize,
    pub auto_play_again: bool,
    pub again_delay: i32,
    pub search: bool,
    pub leader: bool,
    pub search_delay: i32,
    pub show_draft_side: bool,
    pub bench_quick_swap: bool,
    pub grab: bool,
    pub keep: bool,
    pub pool: Vec<i64>,
    pub delay: i32,
    pub spells: bool,
    pub spell_band: usize,
    pub spell_strategy: usize,
    pub prefer_sgp: bool,
    #[serde(skip)]
    pub all_modes: bool,
    pub history: bool,
    pub hide_flash_tag: bool,
    #[serde(rename = "recent_count", alias = "count")]
    pub count: usize,
    pub archive: bool,
    // Earlier builds serialized an unused "borderless" field. Require an
    // explicit opt-in before the first write to the client's video settings.
    #[serde(rename = "champ_select_borderless")]
    pub borderless: bool,
    pub theme: usize,
    pub size: usize,
    pub threshold: usize,
}
impl Default for AutomationConfig {
    fn default() -> Self {
        Self {
            ready: Default::default(),
            honor: Default::default(),
            strategy: Default::default(),
            auto_play_again: Default::default(),
            again_delay: Default::default(),
            search: Default::default(),
            leader: Default::default(),
            search_delay: Default::default(),
            show_draft_side: Default::default(),
            bench_quick_swap: Default::default(),
            grab: Default::default(),
            keep: Default::default(),
            pool: Default::default(),
            delay: Default::default(),
            spells: Default::default(),
            spell_band: Default::default(),
            spell_strategy: Default::default(),
            prefer_sgp: true,
            all_modes: Default::default(),
            history: Default::default(),
            hide_flash_tag: Default::default(),
            count: Default::default(),
            archive: Default::default(),
            borderless: Default::default(),
            theme: Default::default(),
            size: Default::default(),
            threshold: 3,
        }
    }
}
impl AutomationConfig {
    pub fn load(db: &Storage) -> Result<Self> {
        Ok(match db.setting("automation")? {
            Some(v) => Self::decode(&v)?,
            None => Self {
                size: 1,
                count: older::RECENT_SIZE,
                keep: true,
                leader: true,
                archive: true,
                ..Default::default()
            },
        })
    }
    pub fn save(&self, db: &Storage) -> Result<()> {
        let _guard = history::COMMIT.lock().unwrap();
        db.save_setting("automation", &serde_json::to_string(self)?)
    }
    pub fn enabled(&self) -> usize {
        [
            self.honor,
            self.auto_play_again,
            self.search && self.auto_play_again,
            self.show_draft_side,
            self.bench_quick_swap,
            self.grab,
            self.spells,
            self.borderless,
            self.history,
            self.archive,
        ]
        .into_iter()
        .filter(|b| *b)
        .count()
            + self.ready_count()
    }
    fn target(&self, current: i64, bench: &[i64]) -> Option<i64> {
        let limit = if self.keep {
            self.pool
                .iter()
                .position(|i| *i == current)
                .unwrap_or(self.pool.len())
        } else {
            self.pool.len()
        };
        self.pool[..limit]
            .iter()
            .copied()
            .find(|i| *i > 0 && *i != current && bench.contains(i))
    }
}
#[test]
fn recent_count_migration() -> Result<()> {
    let db = Storage::open(":memory:")?;
    for (legacy, expected) in [(10, 10), (20, 50), (30, 30)] {
        db.save_setting(
            "automation",
            &serde_json::json!({"count":legacy}).to_string(),
        )?;
        let mut cfg = AutomationConfig::load(&db)?;
        assert_eq!(cfg.count, expected);
        cfg.count = 20;
        cfg.save(&db)?;
        assert_eq!(AutomationConfig::load(&db)?.count, 20);
    }
    Ok(())
}
#[test]
fn pool_and_settings() -> Result<()> {
    let path =
        std::env::temp_dir().join(format!("lol-settings-{}-{}.db", std::process::id(), now()));
    let db = Storage::open(&path)?;
    let mut c = AutomationConfig::load(&db)?;
    c.pool = vec![2, 5, 8];
    c.ready.entry(2400).or_default().delay = 7;
    c.grab = true;
    c.theme = 2;
    c.size = 3;
    c.strategy = 1;
    c.threshold = 5;
    c.save(&db)?;
    drop(db);
    let db = Storage::open(&path)?;
    assert!(AutomationConfig::load(&db)? == c);
    drop(db);
    std::fs::remove_file(path)?;
    assert_eq!(c.target(5, &[8]), None);
    assert_eq!(c.target(8, &[5, 2]), Some(2));
    Ok(())
}
impl LcuClient {
    pub(super) fn read(&self, path: &str) -> Result<Value> {
        let kind = match path {
            "/lol-game-data/assets/v1/queues.json" => DiagRequest::Queues,
            "/lol-lobby/v2/lobby" => DiagRequest::Lobby,
            "/lol-gameflow/v1/session" => DiagRequest::Flow,
            "/lol-champ-select/v1/session" => DiagRequest::Draft,
            _ => return Ok(self.request(path, false)?.json()?),
        };
        diag::measure(kind, || Ok(self.request(path, false)?.json()?))
    }
    pub(super) fn write(&self, path: &str, method: reqwest::Method, body: Value) -> Result<()> {
        #[cfg(all(test, not(windows)))]
        let url = worker_tests::endpoint(self.c.port, false, path);
        #[cfg(not(all(test, not(windows))))]
        let url = format!("https://127.0.0.1:{}{path}", self.c.port);
        self.ensure_active()?;
        let response = self.http
            .request(method, url)
            .basic_auth("riot", Some(&self.c.password))
            .json(&body)
            .send()?;
        super::check_write(response)
    }
}
pub(super) trait Actions {
    fn read(&self, path: &str) -> Result<Value>;
    fn post(&self, path: &str) -> Result<()>;
    fn write(&self, path: &str, method: reqwest::Method, body: Value) -> Result<()>;
    fn play_again(&self) -> Result<()>;
    fn accept_ready_check(&self) -> Result<()>;
    fn swap_bench_champion(&self, id: i64, me: &str) -> Result<()>;
    fn selection_unchanged(&self, previous: &Value, target: Option<i64>) -> Result<bool> where Self: Sized {
        let current = self.read("/lol-champ-select/v1/session")?;
        if let Some(id) = target {
            let mine = |s: &Value| {
                let seat = pick::strict_number(&s["localPlayerCellId"])?;
                let mut rows = s["myTeam"].as_array()?.iter().filter(|p| pick::strict_number(&p["cellId"]) == Some(seat));
                let row = rows.next()?;
                if rows.next().is_some() { return None; }
                Some((seat, row["puuid"].clone(), row["championId"].as_i64()?))
            };
            return Ok(current["isSpectating"] != true
                && current["gameId"] == previous["gameId"]
                && super::draft_phase(&current) && super::draft_phase(previous)
                && current["queueId"] == previous["queueId"]
                && current["allowSubsetChampionPicks"] == previous["allowSubsetChampionPicks"]
                && current["timer"]["phase"] == previous["timer"]["phase"]
                && current["benchEnabled"] == previous["benchEnabled"] && current["benchEnabled"] != false
                && mine(previous).is_some_and(|p| Some(p) == mine(&current))
                && swappable(self, &current, &bench_slots(&current), Some(id), &[])?.contains(&id));
        }
        let local = |session: &Value| {
            session["myTeam"]
                .as_array()?
                .iter()
                .find(|row| pick::local_cell(session, row))
                .map(|row| {
                    (
                        row["championId"].clone(),
                        row["spell1Id"].clone(),
                        row["spell2Id"].clone(),
                    )
                })
        };
        Ok(current["isSpectating"] != true
            && super::draft_phase(&current) && super::draft_phase(previous)
            && Selection::from_session(&current) == Selection::from_session(previous)
            && local(&current) == local(previous)
        )
    }
    fn save_game_settings(&self) -> Result<()> {
        self.post("/lol-game-settings/v1/save")
    }
    fn automation_paused(&self) -> bool {
        false
    }
    fn manual_spells(&self, body: Value) -> Result<()> {
        self.write("/lol-champ-select/v1/session/my-selection", reqwest::Method::PATCH, body)
    }
    fn manual_swap(&self, id: i64, me: &str) -> Result<()> {
        self.swap_bench_champion(id, me)
    }
    fn ready_region(&self) -> String {
        resolve_platform(|path| self.read(path).ok())
    }
    fn vote_ally(&self, strategy: usize, party: &[String], me: &str) -> Result<bool> {
        let b = self.read("/lol-honor-v2/v1/ballot/")?;
        if pick::strict_number(&b["gameId"]).unwrap_or_default() == 0 {
            return Err("点赞尚未开始".into());
        }
        let votes = pick::strict_number(&b["votePool"]["votes"]).or_else(|| pick::strict_number(&b["numVotes"]));
        if votes == Some(0) || b["honoredPlayers"].as_array().is_some_and(|p| !p.is_empty()) {
            return Ok(false);
        }
        let mut allies: Vec<_> = b["eligibleAllies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["botPlayer"] != true)
            .filter_map(|p| p["puuid"].as_str())
            .filter(|id| !id.is_empty() && *id != me)
            .collect();
        if allies.is_empty() {
            return Err("无可点赞队友".into());
        }
        match strategy {
            0 => allies.sort_by_key(|id| !party.iter().any(|p| p == id)),
            1 => {
                let stats = self.read("/lol-end-of-game/v1/eog-stats-block")?;
                let players: Vec<_> = stats["teams"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|t| t["players"].as_array().into_iter().flatten())
                    .collect();
                allies.sort_by_cached_key(|id| {
                    let Some(p) = players.iter().find(|p| p["puuid"] == *id) else {
                        return 1;
                    };
                    let s = &p["stats"];
                    -(num(s, "CHAMPIONS_KILLED") + num(s, "ASSISTS")) * 1000
                        / num(s, "NUM_DEATHS").max(1)
                })
            }
            _ => {
                let i = now() as usize % allies.len();
                allies.swap(0, i);
            }
        }
        self.write(
            "/lol-honor/v1/honor",
            reqwest::Method::POST,
            serde_json::json!({"honorType":"HEART","recipientPuuid":allies[0]}),
        )?;

        Ok(true)
    }
}
impl AutomationConfig {
    // Only used for Flow::tick. History continues using the saved configuration.
    pub(super) fn paused_copy(&self) -> Self {
        Self {
            bench_quick_swap: self.bench_quick_swap,
            ..Default::default()
        }
    }
}

pub(super) struct Guarded<'a>(pub &'a LcuClient, pub &'a AtomicU64, pub u64);
impl Guarded<'_> {
    pub(super) fn paused(&self) -> bool {
        self.1.load(Ordering::Acquire) != self.2
    }
    fn checked(&self) -> Result<&LcuClient> {
        if self.paused() {
            return Err("自动化已暂停".into());
        }
        Ok(self.0)
    }
}
impl Actions for Guarded<'_> {
    fn ready_region(&self) -> String {
        // Connection discovery already resolved the platform for this poll.
        // Accept is a local LCU request, independent of account-history routing.
        self.0.c.platform_id.clone()
    }
    fn automation_paused(&self) -> bool {
        self.paused()
    }
    fn read(&self, path: &str) -> Result<Value> {
        self.0.read(path)
    }
    fn post(&self, path: &str) -> Result<()> {
        self.checked()?.request(path, true).map(drop)
    }
    fn write(&self, path: &str, method: reqwest::Method, body: Value) -> Result<()> {
        self.checked()?.write(path, method, body)
    }
    fn save_game_settings(&self) -> Result<()> {
        if self
            .checked()?
            .request("/lol-game-settings/v1/save", true)?
            .json::<bool>()?
        {
            Ok(())
        } else {
            Err("客户端未保存视频设置".into())
        }
    }
    fn play_again(&self) -> Result<()> {
        self.checked()?.play_again()
    }
    fn accept_ready_check(&self) -> Result<()> {
        self.checked()?.accept_ready_check()
    }
    fn swap_bench_champion(&self, id: i64, _me: &str) -> Result<()> {
        self.checked()?.swap_bench_champion(id)
    }
    fn manual_spells(&self, body: Value) -> Result<()> {
        self.0.write("/lol-champ-select/v1/session/my-selection", reqwest::Method::PATCH, body)
    }
    fn manual_swap(&self, id: i64, me: &str) -> Result<()> {
        if self.0.current_summoner()?["puuid"] != me {
            return Err("当前账号已变化".into());
        }
        self.0.swap_bench_champion(id)
    }
}
#[derive(Default)]
pub(super) struct Flow {
    pub(super) request: Option<(i64, i64, DraftAction, mpsc::Sender<DraftResult>)>,
    pub(super) watch_draft: bool,
    pub(super) lobby: Option<Value>,
    pub(super) draft_read_failed: bool,
    pub(super) verify_roster: bool,
    pub(super) verified_session: Option<Value>,
    pub(super) draft_flow: Option<Value>,
    pub(super) draft_session: Option<Value>,
    // Only the first authenticated GET of this tick. Never populated from WS.
    pub(super) initial_draft: Option<Result<Value>>,
    pub(super) selection: Option<Selection>,
    pub(super) blocked: bool,
    ready: Option<ready::Pending>,
    pub(super) ready_sent: bool,
    matching: bool,
    start: i64,
    pending: Option<(i64, i64)>,
    party: Vec<String>,
    honored: bool,
    voted: bool,
    in_gap: bool,
    reached_lobby: bool,
    returned: Option<i64>,
    manual: bool,
    previous: Option<i64>,
    patched: Option<(i64, usize, usize)>,
    grabbed: Option<i64>,
}
#[derive(Clone, PartialEq)]
pub(super) struct Selection {
    game: Value,
    cell: Value,
    team: Vec<(i64, i64, String)>,
}
// Array order only. A zero preserves the entry without making it actionable.
pub(super) fn bench_slots(session: &Value) -> Vec<i64> {
    if session["benchEnabled"] == false {
        return vec![];
    }
    session["benchChampions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| p["championId"].as_i64().unwrap_or_default().max(0))
        .collect()
}

// During subset selection only the local cards are exchangeable. Once
// FINALIZATION starts, LCU exposes the team's full bench instead.
fn swappable(
    c: &impl Actions,
    session: &Value,
    bench: &[i64],
    manual: Option<i64>,
    pool: &[i64],
) -> Result<Vec<i64>> {
    let mut ids =
        if session["allowSubsetChampionPicks"] == true && session["timer"]["phase"] == "BAN_PICK" {
            let inline = &session["inventoryDraft"]["subsetChampionIds"];
            let cards = if inline.is_array() {
                inline.clone()
            } else {
                c.read("/lol-lobby-team-builder/champ-select/v1/subset-champion-list")?
            };
            cards
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect()
        } else {
            bench.to_vec()
        };
    ids.retain(|id| *id > 0 && manual.map_or_else(|| pool.contains(id), |m| m == *id));
    if !ids.is_empty() {
        let pickable = c.read("/lol-champ-select/v1/pickable-champion-ids")?;
        let list = pickable.as_array().ok_or("可选英雄列表不可用")?;
        ids.retain(|id| list.iter().any(|n| n == *id));
    }
    Ok(ids)
}

// None rejects a malformed/conflicting proof. Some(None) is consistent but lacks a positive ID.
pub(super) fn game_id(s: &Value, flow: &Value) -> Option<Option<i64>> {
    let mut game = None;
    for field in [&s["gameId"], &flow["gameData"]["gameId"], &flow["gameId"]] {
        if pick::placeholder(field) {
            continue;
        }
        let id = pick::strict_number(field)?;
        if id > 0 && game.replace(id).is_some_and(|old| old != id) {
            return None;
        }
    }
    Some(game)
}
pub(super) fn same_game(s: &Value, flow: &Value) -> bool {
    game_id(s, flow).is_some()
}

impl Selection {
    pub(super) fn game_id(&self) -> Option<i64> {
        pick::strict_number(&self.game).filter(|id| *id > 0)
    }

    fn from_session(s: &Value) -> Self {
        let mut team: Vec<_> = s["myTeam"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                (
                    pick::strict_number(&p["cellId"]).unwrap_or(-1),
                    p["team"]
                        .as_i64()
                        .or_else(|| p["teamId"].as_i64())
                        .unwrap_or_default(),
                    string(&p["puuid"]),
                )
            })
            .collect();
        team.sort();
        Self {
            game: s["gameId"].clone(),
            cell: pick::strict_number(&s["localPlayerCellId"]).into(),
            team,
        }
    }
}
impl Flow {
    fn refresh_after_swap(&mut self, c: &impl Actions) {
        if self.watch_draft {
            self.draft_session = c.read("/lol-champ-select/v1/session")
                .inspect_err(|e| self.draft_read_failed = temporary_read(e.as_ref())).ok();
        }
    }

    // A pause and resume can both arrive between two ticks.
    pub(super) fn cancel_pending(&mut self, phase: &str, acted: &mut bool) {
        self.ready = None;
        self.pending = None;
        self.returned = None;
        if matches!(phase, "ReadyCheck" | "EndOfGame") {
            *acted = true;
        }
        if matches!(phase, "PreEndOfGame" | "EndOfGame") {
            self.honored = true;
        }
    }

    // A second, optional roster read must not attach another selection's bench.
    pub(super) fn confirm_bench(&self, game: Option<&Value>) -> Vec<i64> {
        game.filter(|g| Some(Selection::from_session(g)) == self.selection)
            .map(bench_slots)
            .unwrap_or_default()
    }

    pub(super) fn enter(&mut self, phase: &str, time: i64) {
        if (self.in_gap && time - self.start > 4000) || self.reached_lobby {
            self.returned = None;
        }
        self.in_gap = phase == "None";
        self.reached_lobby = phase == "Lobby";
        // A ready check can be visible before gameflow leaves Matchmaking.
        if !self.matching || phase != "ReadyCheck" {
            self.ready = None;
            self.ready_sent = false;
        }
        self.matching = phase == "Matchmaking";
        self.start = time;
        self.selection = None;
        self.blocked = false;
        self.pending = None;
        if let Some((_, _, _, reply)) = self.request.take() {
            let _ = reply.send(DraftResult::Stale);
        }
        self.patched = None;
        self.grabbed = None;
        self.manual = false;
        self.previous = None;
        if matches!(phase, "ChampSelect" | "InProgress" | "GameStart") {
            self.honored = false;
            self.voted = false;
        }
        if !matches!(phase, "Lobby" | "EndOfGame" | "None") {
            self.returned = None;
        }
        if phase == "None" {
            self.party.clear();
        }
    }
    pub(super) fn tick(
        &mut self,
        c: &impl Actions,
        time: i64,
        cfg: &AutomationConfig,
        phase: &str,
        me: &str,
        db: &Storage,
        swap: Option<i64>,
        next: &mut Vec<i64>,
        acted: &mut bool,
    ) -> Result<()> {
        let request = self.request.take();
        let key = request.as_ref().map(|(g, h, a, _)| (*g, *h, *a));
        let mut applied = false;
        let result = self.tick_inner(c, time, cfg, phase, me, db, swap, next, acted, key, &mut applied);
        if let Some((_, _, _, reply)) = request {
            let outcome = match &result {
                Ok(()) if applied => DraftResult::Success,
                Ok(()) => DraftResult::Stale,
                Err(e) => {
                    let reason = match e.downcast_ref::<reqwest::Error>() {
                        Some(err) if err.is_timeout() => "客户端响应超时".into(),
                        Some(err) if err.status().is_some() => format!("客户端拒绝请求（{}）", err.status().unwrap().as_u16()),
                        Some(err) if err.is_decode() => "客户端响应格式错误".into(),
                        Some(_) => "客户端连接失败".into(),
                        None => e.to_string(),
                    };
                    DraftResult::Failed(reason)
                }
            };
            let _ = reply.send(outcome);
            return Ok(());
        }
        result
    }
    fn tick_inner(
        &mut self,
        c: &impl Actions,
        time: i64,
        cfg: &AutomationConfig,
        phase: &str,
        me: &str,
        db: &Storage,
        swap: Option<i64>,
        next: &mut Vec<i64>,
        acted: &mut bool,
        request: Option<(i64, i64, DraftAction)>,
        applied: &mut bool,
    ) -> Result<()> {
        if !cfg.search
            || !cfg.auto_play_again
            || self
                .returned
                .is_some_and(|t| !(0..30000).contains(&(time - t)))
            || (phase == "None" && time - self.start > 4000)
        {
            self.returned = None;
        }
        let due = |delay: i32| time - self.start >= i64::from(delay) * 1000;
        match phase {
            // A prompt can open and be cancelled entirely inside Matchmaking.
            // Re-arm only on an explicit end, never on a missing/stale response.
            "Matchmaking" if *acted && self.ready_sent => {
                if let Ok(check) = c.read("/lol-matchmaking/v1/ready-check")
                    && matches!(
                        check["state"].as_str(),
                        Some("Invalid" | "PartyNotReady" | "StrangerNotReady")
                    )
                {
                    self.ready_sent = false;
                    *acted = false;
                }
            }
            "ReadyCheck" | "Matchmaking" if !*acted && !self.ready_sent => {
                self.check_ready(c, time, cfg, me, db, acted, phase == "Matchmaking")?;
            }
            "PreEndOfGame" | "EndOfGame" => {
                let mut honor = Ok(());
                if cfg.honor && !self.honored && time - self.start < 12000 {
                    if !self.voted {
                        match c.vote_ally(cfg.strategy, &self.party, me) {
                            Ok(voted) => self.voted = voted,
                            Err(e) => honor = Err(e),
                        }
                    }
                    if self.voted {
                        honor = c.post("/lol-honor/v1/ballot");
                    }
                    self.honored = honor.is_ok();
                }
                if phase == "EndOfGame"
                    && cfg.auto_play_again
                    && self.returned.is_none()
                    && !*acted
                    && due(cfg.again_delay)
                {
                    c.play_again()?;
                    *acted = true;
                    self.returned = cfg.search.then_some(time);
                }
                honor?;
            }
            "Lobby" if cfg.honor || cfg.search => {
                let lobby = c.read("/lol-lobby/v2/lobby")?;
                self.lobby = Some(lobby.clone());
                self.party = lobby["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|p| p["puuid"].as_str().map(String::from))
                    .collect();
                if lobby["localMember"]["isLeader"] != true
                    || lobby["searchState"]
                        .as_str()
                        .is_some_and(|s| s != "Invalid" && s != "None")
                {
                    self.returned = None;
                }
                if cfg.search
                    && self.returned.is_some()
                    && !*acted
                    && due(cfg.search_delay)
                    && lobby["canStartActivity"] != false
                {
                    self.returned = None;
                    c.post("/lol-lobby/v2/lobby/matchmaking/search")?;
                    *acted = true
                }
            }
            "ChampSelect" => {
                next.clear();
                self.verified_session = None;
                self.draft_read_failed = false;
                self.draft_session = None;
                let mut read = || -> Result<Value> {
                    let s = self.initial_draft.take()
                        .unwrap_or_else(|| c.read("/lol-champ-select/v1/session")).inspect_err(|e| {
                        self.draft_read_failed = temporary_read(e.as_ref());
                    })?;
                    if s["isSpectating"] == true || !super::draft_phase(&s) {
                        return Err("选人阶段已变化".into());
                    }
                    let Some(team) = s["myTeam"].as_array() else {
                        self.draft_read_failed = true;
                        return Err("选人阵容缺失".into());
                    };
                    if team.iter().any(|p| {
                        let local = pick::local_cell(&s, p);
                        (p["puuid"] == me && !local) ||
                            (local && !p["puuid"].is_null() && p["puuid"] != "" && p["puuid"] != me)
                    }) {
                        return Err("选人账号不匹配".into());
                    }
                    Ok(s)
                };
                let checked = read().and_then(|first| {
                    if !self.verify_roster {
                        return Ok(first);
                    }
                    self.verified_session = Some(first.clone());
                    Ok(first)
                });
                let session = checked.inspect_err(|_| {
                    self.pending = None;
                    self.blocked = true;
                })?;
                let selection = Selection::from_session(&session);
                let changed = self.selection.as_ref().is_some_and(|old| old != &selection);
                if changed {
                    self.enter(phase, time);
                }
                self.selection = Some(selection);
                self.draft_session = self.watch_draft.then(|| session.clone());
                let swap = swap.filter(|id| *id > 0 && !changed && !self.blocked);
                let blocked = session["benchEnabled"] == false;
                self.blocked = blocked;
                *next = bench_slots(&session);
                let local = pick::strict_number(&session["localPlayerCellId"]);
                let mut matches = session["myTeam"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| local.is_some() && pick::strict_number(&p["cellId"]) == local);
                let Some(player) = matches.next().filter(|_| matches.next().is_none()) else {
                    self.pending = None;
                    return Ok(());
                };
                let Some(current) = player["championId"].as_i64().filter(|i| *i > 0) else {
                    self.pending = None;
                    return Ok(());
                };
                if self
                    .previous
                    .replace(current)
                    .is_some_and(|old| old != current)
                    && self.grabbed != Some(current)
                {
                    self.manual = true;
                    self.pending = None;
                }
                let mut manual_flow = None;
                let action = if let Some((game, hero, action)) = request {
                    if changed || current != hero {
                        return Ok(());
                    }
                    let flow = c.read("/lol-gameflow/v1/session")?;
                    if game_id(&session, &flow) != Some(Some(game))
                        || flow.get("phase").is_some_and(|v| v != "ChampSelect") {
                        return Ok(());
                    }
                    manual_flow = Some(flow);
                    Some(action)
                } else { None };
                let manual = match action {
                    Some(DraftAction::Swap(id)) => Some(id),
                    _ => swap.filter(|_| cfg.bench_quick_swap),
                };
                if manual.is_some() {
                    self.manual = true;
                    self.pending = None;
                }
                let spells = match action {
                    Some(DraftAction::Spells(ids)) => Some(ids),
                    _ => None,
                };
                let auto = session["benchEnabled"] == true && cfg.grab && !self.manual;
                let candidates = if !blocked && spells.is_none()
                    && (manual.is_some() || (auto && !cfg.pool.is_empty()))
                {
                    swappable(c, &session, next, manual, &cfg.pool)
                } else {
                    Ok(Vec::new())
                };
                let mut swap_error = None;
                let candidates = candidates.unwrap_or_else(|error| {
                    swap_error = Some(error);
                    Vec::new()
                });
                if let Some(id) = manual {
                    if blocked {
                        return Err("当前阶段不可换入".into());
                    }
                    if let Some(error) = swap_error {
                        return Err(error);
                    }
                    if !candidates.contains(&id) {
                        return Err("目标当前不可换入".into());
                    }
                    self.pending = None;
                    if !c.selection_unchanged(&session, Some(id))? {
                        return Ok(());
                    }
                    c.manual_swap(id, me)?;
                    *applied = true;
                    self.refresh_after_swap(c);
                    return Ok(());
                }
                if auto && spells.is_none()
                    && let Some(id) = cfg.target(current, &candidates)
                    && (self.grabbed != Some(current)
                        || cfg.pool.iter().position(|x| *x == id)
                            < cfg.pool.iter().position(|x| *x == current))
                {
                    if self.pending.map(|p| p.0) != Some(id) {
                        self.pending = Some((id, time))
                    }
                    if time - self.pending.unwrap().1 >= cfg.delay as i64 {
                        self.pending = None;
                        let flow = c.read("/lol-gameflow/v1/session")?;
                        if !queue_id(&session, &flow).is_some_and(|q| core_model::is_hex_queue(q.into()))
                            || flow.get("phase").is_some_and(|p| p != "ChampSelect")
                            || !same_game(&session, &flow)
                            || c.read("/lol-summoner/v1/current-summoner")?["puuid"] != me
                            || !c.selection_unchanged(&session, Some(id))?
                        {
                            return Ok(());
                        }
                        c.swap_bench_champion(id, me)?;
                        self.refresh_after_swap(c);
                        self.grabbed = Some(id);
                        self.previous = Some(id);
                        return Ok(());
                    }
                } else {
                    self.pending = None
                }
                let key = (current, cfg.spell_strategy, cfg.spell_band);
                if !cfg.spells && !c.automation_paused() {
                    self.patched = None;
                }
                if spells.is_some() || (cfg.spells && self.patched != Some(key)) {
                    let q = match manual_flow {
                        Some(flow) => flow,
                        None => c.read("/lol-gameflow/v1/session")?,
                    };
                    if self.watch_draft {
                        self.draft_flow = Some(q.clone());
                    }
                    if q.get("phase").is_some_and(|p| p != "ChampSelect")
                        || !same_game(&session, &q)
                    {
                        return Ok(());
                    }
                    let queue = queue_id(&session, &q).ok_or("队列未知")?;
                    if spells.is_none() && !core_model::is_hex_queue(i64::from(queue)) {
                        return Ok(());
                    }
                    let ids = if let Some(ids) = spells { ids.to_vec() } else if cfg.spell_strategy == 1 {
                        vec![4, 32]
                    } else {
                        db.kit_spell_ids(current, cfg.spell_band)?
                            .ok_or("缺少推荐双召")?
                    };
                    if let [a, b] = ids.as_slice()
                        && a != b
                        && *a > 0
                        && *b > 0
                    {
                        if player["spell1Id"] == *a && player["spell2Id"] == *b {
                            *applied = true;
                            self.patched = Some(key);
                            return Ok(());
                        }
                        if c.read("/lol-summoner/v1/current-summoner")?["puuid"] != me
                            || !c.selection_unchanged(&session, None)?
                        {
                            self.patched = Some(key);
                            return Ok(());
                        }
                        let body = serde_json::json!({"spell1Id":a,"spell2Id":b});
                        if spells.is_some() {
                            c.manual_spells(body)?;
                            *applied = true;
                        } else {
                            c.write("/lol-champ-select/v1/session/my-selection", reqwest::Method::PATCH, body)?;
                        }
                        self.patched = Some(key)
                    } else {
                        return Err("双召组合无效".into());
                    }
                }
                if let Some(error) = swap_error {
                    return Err(error);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod flow_tests;

#[test]
fn resume_discards_previous_timers() {
    for phase in ["ReadyCheck", "ChampSelect", "EndOfGame", "Lobby"] {
        let mut flow = Flow::default();
        flow.enter(phase, 0);
        flow.pending = Some((42, 100));
        flow.returned = Some(100);
        flow.manual = true;
        let mut acted = false;
        flow.cancel_pending(phase, &mut acted);
        assert!(flow.pending.is_none() && flow.returned.is_none() && flow.manual);
        assert_eq!(acted, matches!(phase, "ReadyCheck" | "EndOfGame"));
        assert_eq!(flow.honored, phase == "EndOfGame");
        flow.enter("ChampSelect", 200);
        assert!(!flow.manual && !flow.honored);
    }
}

#[test]
fn automation_pause_epoch() -> Result<()> {
    let (sender, rx) = CommandSender::channel();
    let client = LcuClient::new(LcuConfig {
        riot_client: None,
        port: 0,
        password: String::new(),
        platform_id: String::new(),
    })?;
    let action = Guarded(&client, &sender.pause_epoch, 0);
    assert!(action.checked().is_ok());
    assert!(sender.pause_automation(true));
    assert!(action.checked().is_err());
    let mut cfg = AutomationConfig {
        honor: true,
        grab: true,
        spells: true,
        auto_play_again: true,
        search: true,
        bench_quick_swap: true,
        history: true,
        archive: true,
        ..Default::default()
    };
    cfg.ready.entry(450).or_default().accept = true;
    assert_eq!(cfg.paused_copy().enabled(), 1);
    assert!(cfg.paused_copy().bench_quick_swap && cfg.archive && cfg.history);
    cfg.honor = false;
    sender.send(Command::Configure(cfg)).unwrap();
    assert!(sender.pause_automation(false));
    assert!(action.paused());
    let (stamp, cmd) = rx.try_recv()?;
    assert!(matches!(current_command(stamp, 1, cmd), Some(Command::Configure(c)) if !c.honor));
    let (stamp, cmd) = rx.try_recv()?;
    let Some(Command::ResumeAutomation(epoch)) = current_command(stamp, 1, cmd) else {
        panic!()
    };
    let resumed = Guarded(&client, &sender.pause_epoch, epoch);
    assert!(!resumed.paused());
    assert!(sender.pause_automation(true));
    assert!(resumed.paused());
    Ok(())
}

#[test]
fn source_and_party_migration() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let cfg = AutomationConfig::load(&db)?;
    assert!(cfg.prefer_sgp && !cfg.all_modes);
    assert_eq!(cfg.threshold,3);
    db.save_setting("automation",r#"{"threshold":2}"#)?;
    let mut cfg = AutomationConfig::load(&db)?;
    assert!(cfg.prefer_sgp);
    assert_eq!(cfg.threshold,3);
    cfg.prefer_sgp=false;
    for n in [2,5,10] {
        cfg.threshold=n;
        cfg.save(&db)?;
        let saved=AutomationConfig::load(&db)?;
        assert!(!saved.prefer_sgp);
        assert_eq!(saved.threshold,n);
    }
    Ok(())
}
