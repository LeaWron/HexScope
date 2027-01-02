use super::*;
use std::time::Instant;

const LEASE: Duration = Duration::from_secs(20);
const REFRESH: Duration = Duration::from_secs(3);
const MAX_RETRY: Duration = Duration::from_secs(20);

#[derive(PartialEq)]
pub(super) struct Key {
    raw: (MatchRecord, Vec<LiveSeat>),
    candidates: Vec<(usize, i64, String)>,
    source_ids: Vec<(Option<String>, Option<i64>)>,
    names: bool,
    blocked: Vec<bool>,
    cap: Option<usize>,
    frame: u64,
    connection: u64,
    generation: u64,
    owner: String,
    region: String,
    game: i64,
    me: String,
}

struct View {
    key: Key,
    client: std::sync::Weak<LcuClient>,
    observed: Instant,
    started: Instant,
    stamp: Arc<()>,
    result: Option<(Instant, Vec<InGamePlayer>)>,
    combat: Vec<combat::Row>,
    clock: Option<f64>,
    retry: Duration,
}

#[derive(Default)]
pub(super) struct Panel {
    view: Option<View>,
    busy: bool,
    next: Option<Instant>,
}

impl Panel {
    pub(super) fn clear(&mut self) {
        // Keep the single flight and throttle across frame changes.
        self.view = None;
    }
}

fn current(st: &history::State, v: &View) -> bool {
    let k = &v.key;
    v.observed.elapsed() < LEASE
        && st.connection == k.connection
        && st.generation == k.generation
        && st
            .owner
            .as_ref()
            .is_some_and(|(id, r)| id == &k.owner && core_model::same_platform(r, &k.region))
        && st
            .scope
            .as_ref()
            .is_some_and(|(id, r, g, _)| id == &k.owner && core_model::same_platform(r, &k.region) && *g == k.game)
        && st
            .roster_view
            .as_ref()
            .is_some_and(|(f, _, _)| *f == k.frame)
        && st
            .privacy
            .current()
            .is_some_and(|c| core_model::same_platform(&c.c.platform_id, &k.region) && v.client.ptr_eq(&Arc::downgrade(c)))
        && !st.privacy.identity_stopped(&k.owner)
        && !st.privacy.revoked_since(&k.owner, v.started)
}

fn names_allowed(st: &history::State, v: &View) -> bool {
    v.key.names && st.roster_view.is_some()
}

pub(super) fn snapshot(st: &history::State) -> Vec<InGamePlayer> {
    st.panel
        .view
        .as_ref()
        .filter(|v| current(st, v) && names_allowed(st, v))
        .and_then(|v| v.result.as_ref())
        .filter(|(t, _)| t.elapsed() < LEASE)
        .map(|(_, rows)| rows.clone())
        .unwrap_or_default()
}

pub(super) fn missing(st: &history::State) -> Vec<MissingLivePlayer> {
    let Some(v) = st.panel.view.as_ref().filter(|v| current(st, v)
        && v.result.as_ref().is_some_and(|(t,_)| t.elapsed() < LEASE)) else { return Vec::new() };
    let Some((_,m,_)) = &st.roster_view else { return Vec::new() };
    if combat::join(st, &v.combat, v.started, &v.key.blocked).is_none() {
        return Vec::new();
    }
    combat::missing(m, &v.combat, v.key.cap)
}

pub(super) fn combat_snapshot(
    st: &history::State,
) -> Vec<std::result::Result<LiveCombat, CombatGap>> {
    st.panel
        .view
        .as_ref()
        .filter(|v| current(st, v) && v.result.as_ref().is_some_and(|(t, _)| t.elapsed() < LEASE))
        .and_then(|v| combat::join(st, &v.combat, v.started, &v.key.blocked))
        .unwrap_or_else(|| {
            vec![
                Err(CombatGap::Unavailable);
                st.roster_view
                    .as_ref()
                    .map_or(0, |(_, m, _)| m.participants.len())
            ]
        })
}

pub(super) fn restricted(p: &Value) -> bool {
    explicit_restriction(p) || ["gameName","summonerName","riotIdGameName","displayName","riotId"]
        .iter().any(|key| p[*key].as_str().is_some_and(|name| {
            matches!(riot_id_parts(name, "").0.to_ascii_lowercase()
                .trim_end_matches(|c: char| c.is_ascii_digit() || c == ' '),
                "masked" | "alias" | "pseudonym" | "restricted" | "化名")
        }))
}

pub(super) fn explicit_restriction(p: &Value) -> bool {
    !roster::profile_allowed(p)
        || [
            "isBot",
            "bot",
            "isPseudonymized",
            "isMasked",
            "isPseudonym",
            "isAlias",
            "isRestricted",
            "masked",
            "isNameObfuscated",
            "isNameMasked",
            "isDisguised",
        ]
        .iter()
        .any(|key| p.get(*key).is_some_and(|x| x != false))
        || ["alias", "pseudonym", "maskedName", "obfuscatedName"]
            .iter()
            .any(|key| p.get(*key).is_some_and(|v| !v.is_null() && v != ""))
        || ["status", "statusCode", "errorCode"].iter().any(|key| {
            p.get(*key).is_some_and(|x| {
                matches!(x.as_i64(), Some(401 | 403))
                    || matches!(
                        x.as_str(),
                        Some("401" | "403" | "PRIVATE" | "FORBIDDEN" | "UNAUTHORIZED")
                    )
            })
        })
}

pub(super) fn feed_key(
    st: &history::State,
    frame: u64,
    history_enabled: bool,
    phase: &str,
    me: &Value,
    s: &SessionCache,
    game: &Value,
) -> Option<Key> {
    let (f, m, seats) = st.roster_view.as_ref()?;
    let (name, tag) = public_name(me, true);
    let prepared;
    let game = if ["teamOne", "teamTwo"].iter().map(|k|
        game["gameData"][*k].as_array().map_or(0, Vec::len)
    ).sum::<usize>() < m.participants.len() {
        prepared = recovery::prepare(game, &s.platform_id, Some((st, &s.puuid)));
        prepared.as_ref()
    } else { game };
    let data = &game["gameData"];
    if phase != "InProgress"
        || *f != frame
        || m.game_id <= 0
        || pick::number(&data["gameId"]) != Some(m.game_id)
        || !current_game(game)
        || !core_model::same_platform(&s.platform_id, &m.platform_id)
        || me["puuid"] != s.puuid
        || !roster::ordinary_id(&s.puuid)
        || game_names::full_id(&riot_id(name, tag)).is_none()
        || name.contains('#')
        || !tag.chars().all(char::is_alphanumeric)
        || ["gameName", "riotIdGameName", "riotId"].iter().any(|k| {
            let raw = me[*k].as_str().unwrap_or_default().trim();
            let (n, t) = riot_id_parts(raw, "");
            !raw.is_empty() && (n != name || (raw.contains('#') && t != tag))
        })
        || ["tagLine", "riotIdTagline", "riotIdTagLine"]
            .iter()
            .any(|k| {
                let raw = me[*k].as_str().unwrap_or_default().trim();
                !raw.is_empty() && raw.strip_prefix('#').unwrap_or(raw) != tag
            })
        || name.chars().chain(tag.chars()).any(char::is_control)
        || !roster::profile_allowed(me)
        || !player_search::same_region(me, &s.platform_id)
        || seats.len() != m.participants.len()
    {
        return None;
    }
    if [me, game, data].into_iter().any(explicit_restriction) {
        return None;
    }
    let blocked: Vec<_> = pick::sides(data)
        .into_iter()
        .flat_map(|side| data[side].as_array().into_iter().flatten())
        .enumerate()
        .map(|(i, p)| {
            restricted(p)
                || m.participants
                    .get(i)
                    .is_none_or(|q| !pick::consistent_team(p, q.team_id))
        })
        .collect();
    if blocked.len() != seats.len() || seats.iter().zip(&blocked).any(|(p, b)| p.is_self && *b) {
        return None;
    }
    let names = history_enabled && seats.iter().any(|p| p.identity == SeatIdentity::Pending);
    if !names
        && !seats.iter().zip(&m.participants).any(|(seat, p)| {
            seat.is_self
                && seat.identity != SeatIdentity::Hidden
                && p.puuid == s.puuid
                && p.champion_id > 0
        })
    {
        return None;
    }
    let raw = roster::parse_prepared(&s.platform_id, game, false, Some(me));
    Some(Key {
        candidates: roster::candidates(game, &raw.0, &raw.1, me),
        raw,
        source_ids: pick::sides(data)
            .into_iter()
            .flat_map(|side| data[side].as_array().into_iter().flatten())
            .map(|p| {
                (
                    p["puuid"].as_str().map(str::to_owned),
                    pick::number(&p["summonerId"]),
                )
            })
            .collect(),
        blocked,
        cap: recovery::combat_cap(st, s, m, data),
        names,
        frame,
        connection: st.connection,
        generation: st.generation,
        owner: s.puuid.clone(),
        region: s.platform_id.clone(),
        game: m.game_id,
        me: riot_id(name, tag),
    })
}

// Drop history and every name supplement, including in-flight responses.
// Rejoin the original observations against the source roster without renewing either lease.
pub(super) fn toggle(st: &mut history::State, enabled: bool) -> (MatchRecord, u64) {
    let valid = combat_snapshot(st);
    if !valid.iter().any(|r| r.is_ok()) {
        st.reset();
        return Default::default();
    }
    let mut v = st.panel.view.take().unwrap();
    let slots = std::mem::take(&mut st.privacy.raw_slots);
    privacy::Cache::reset_history(st);
    let Some(client) = st.privacy.current() else {
        return Default::default();
    };
    v.client = Arc::downgrade(client);
    st.privacy.raw_slots = slots;
    if enabled {
        st.privacy.candidates = v.key.candidates.clone();
    }
    let (m, seats) = &v.key.raw;
    st.privacy.roster(m);
    st.scope = Some(scope(&v.key.owner, m));
    let frame = st.publish_roster(m, seats.clone());
    let event = (m.clone(), frame);
    v.key.generation = st.generation;
    v.key.frame = frame;
    v.key.names = false;
    v.stamp = Arc::new(());
    v.result.as_mut().unwrap().1.clear();
    st.panel.view = Some(v);
    event
}

// Profile completion can change the published frame while the source stays identical.
// begin compares the entire source key and current client before reusing the observation.
pub(super) fn publish(st: &mut history::State, m: &MatchRecord, seats: Vec<LiveSeat>) -> u64 {
    let view = st.panel.view.take();
    let frame = st.publish_roster(m, seats);
    if let Some(mut v) = view {
        if v.key.frame != frame {
            v.key.frame = frame;
            v.stamp = Arc::new(());
            if let Some((_, names)) = &mut v.result {
                names.clear();
            }
        }
        st.panel.view = Some(v);
    }
    frame
}

fn begin(st: &mut history::State, key: Option<Key>) -> Option<(Arc<()>, String)> {
    let Some(key) = key else {
        st.panel.clear();
        return None;
    };
    if let Some(v) = &mut st.panel.view
        && v.key.names != key.names
    {
        v.key.names = key.names;
        v.stamp = Arc::new(());
        if let Some((_, names)) = &mut v.result {
            names.clear();
        }
    }
    let t = Instant::now();
    if !st
        .panel
        .view
        .as_ref()
        .is_some_and(|v| v.key == key && current(st, v))
    {
        st.panel.clear();
        let v = View {
            key,
            client: Arc::downgrade(st.privacy.current()?),
            observed: t,
            started: t,
            stamp: Arc::new(()),
            result: None,
            clock: None,
            combat: Vec::new(),
            retry: REFRESH,
        };
        if !current(st, &v) {
            return None;
        }
        st.panel.view = Some(v);
    }
    let v = st.panel.view.as_mut()?;
    v.observed = t;
    if st.panel.busy || st.panel.next.is_some_and(|n| n > t) {
        return None;
    }
    st.panel.busy = true;
    st.panel.next = Some(t + v.retry);
    Some((v.stamp.clone(), v.key.me.clone()))
}

fn finish(
    st: &mut history::State,
    stamp: Arc<()>,
    sent: Instant,
    result: Option<game_names::GameNames>,
) {
    st.panel.busy = false;
    let Some(v) = st
        .panel
        .view
        .as_ref()
        .filter(|v| Arc::ptr_eq(&v.stamp, &stamp))
    else {
        return;
    };
    if !current(st, v) {
        st.panel.clear();
        return;
    }
    let v = st.panel.view.as_mut().unwrap();
    let wrong_game = result
        .as_ref()
        .is_some_and(|r| r.game_id.is_some_and(|id| id != v.key.game));
    let fresh = result.filter(|r| {
        sent.elapsed() < LEASE
            && r.game_time.is_finite()
            && r.game_time >= 0.
            && r.game_id.is_none_or(|id| id == v.key.game)
    });
    // Discard the discontinuity. The next sample must pass current() again.
    let rollback = fresh
        .as_ref()
        .is_some_and(|r| v.clock.is_some_and(|last| r.game_time < last));
    if rollback || wrong_game {
        v.result = None;
        v.combat.clear();
        v.clock = None;
    }
    if let Some(rows) = fresh.filter(|_| !rollback) {
        v.retry = REFRESH;
        v.clock = Some(rows.game_time);
        v.combat = rows.combat;
        v.result = Some((
            sent,
            if v.key.names {
                rows.players
            } else {
                Vec::new()
            },
        ));
        st.panel.next = Some(Instant::now() + REFRESH);
    } else {
        st.panel.next = Some(Instant::now() + v.retry);
        v.retry = (v.retry * 2).min(MAX_RETRY);
    }
}

pub(super) fn tick(shared: &history::Shared, st: &mut history::State, key: Option<Key>) {
    let Some((stamp, id)) = begin(st, key) else {
        return;
    };
    let names = st.panel.view.as_ref().is_some_and(|v| names_allowed(st, v));
    let sent = Instant::now();
    let state = shared.clone();
    if thread::Builder::new()
        .spawn(move || {
            let valid = {
                let st = state.lock().unwrap();
                st.panel
                    .view
                    .as_ref()
                    .is_some_and(|v| Arc::ptr_eq(&v.stamp, &stamp) && current(&st, v))
            };
            #[cfg(not(test))]
            let result = valid.then(|| game_names::fetch(&id, names)).flatten();
            #[cfg(test)]
            let result = {
                let _ = (valid, id, names);
                None
            };
            finish(&mut state.lock().unwrap(), stamp, sent, result);
        })
        .is_err()
    {
        st.panel.busy = false;
        st.panel.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fixture() -> (history::State, Value, SessionCache, Value) {
        let mut st = history::State::default();
        let c = LcuClient::new(config("1", "fixture", "HN1").unwrap()).unwrap();
        st.privacy.bind(&c);
        let me = json!({"puuid":"owner","gameName":"Example","tagLine":"TEST"});
        let s = SessionCache {
            platform_id: "HN1".into(),
            puuid: "owner".into(),
            expires_at: now() + 60000,
            updated_at: now(),
            sgp_token: "synthetic".into(),
        };
        let mut side = vec![json!({"championId":1}); 5];
        let other = side.clone();
        side[0]["puuid"] = json!("owner");
        let game =
            json!({"phase":"InProgress","gameData":{"gameId":42,"teamOne":side,"teamTwo":other}});
        let (m, seats) = roster::parse_live("HN1", &game, false, Some(&me));
        st.owner = Some((s.puuid.clone(), s.platform_id.clone()));
        st.scope = Some(scope(&s.puuid, &m));
        st.publish_roster(&m, seats);
        (st, me, s, game)
    }
    fn rows(time: f64) -> Option<game_names::GameNames> {
        Some(game_names::GameNames {
            game_id: None,
            combat: Vec::new(),
            game_time: time,
            players: (0..10)
                .map(|i| InGamePlayer {
                    team_id: if i < 5 { 100 } else { 200 },
                    display_name: format!("Synthetic{i}"),
                    champion_name: "Example".into(),
                    is_self: i == 7,
                })
                .collect(),
        })
    }
    #[test]
    fn all_pending_and_bounded_retries() {
        let (mut st, mut me, s, mut game) = fixture();
        game["gameData"]["teamOne"][0] = json!({"championId":1});
        let (m, seats) = roster::parse_live("HN1", &game, false, Some(&me));
        st.scope = Some(scope(&s.puuid, &m));
        let f = st.publish_roster(&m, seats);
        // Advance the scheduler relative to a fixed origin without sleeping.
        let poll = |st: &mut history::State| {
            let key = feed_key(st, f, true, "InProgress", &me, &s, &game);
            begin(st, key)
        };
        for i in 0..302 {
            let (stamp, _) = poll(&mut st).unwrap();
            let success = i == 300;
            let delay = Duration::from_secs(match i {
                0 | 300 | 301 => 3,
                1 => 6,
                2 => 12,
                _ => 20,
            });
            let sent = Instant::now();
            finish(
                &mut st,
                stamp,
                sent,
                if success { rows(42.0) } else { None },
            );
            assert_eq!(snapshot(&st).len(), if i >= 300 { 10 } else { 0 });
            let deadline = st.panel.next.unwrap();
            assert!(deadline >= sent + delay && deadline <= Instant::now() + delay);
            for elapsed in 0..delay.as_secs() {
                st.panel.next = Some(deadline - Duration::from_secs(elapsed));
                assert!(poll(&mut st).is_none());
                assert_eq!(st.panel.next, Some(deadline - Duration::from_secs(elapsed)));
            }
            st.panel.next = Some(deadline - delay);
        }
        me["riotId"] = json!("Other#TEST");
        assert!(feed_key(&st, f, true, "InProgress", &me, &s, &game).is_none());
        me["riotId"] = Value::Null;
        me["tagLine"] = Value::Null;
        assert!(feed_key(&st, f, true, "InProgress", &me, &s, &game).is_none());
    }
    #[test]
    fn unknown_existing_champion_blocks_public_reappearance() {
        for state in ["hidden", "revoked", "public"] {
            for champion in [0, 2] {
                for reverse in [false, true] {
                    let (mut st, me, s, mut game) = fixture();
                    let d = &mut game["gameData"];
                    d["queueId"] = json!(2400);
                    d["maxNumPlayers"] = json!(6);
                    d["teamOne"] = json!([{"puuid":"owner","championId":1},
                        {"puuid":"user2","gameName":"Player2","tagLine":"ABC","championId":champion}]);
                    d["teamTwo"] = json!([{"championId":4},{"championId":5},{"championId":6}]);
                    let (m, mut seats) = roster::parse_live("HN1", &game, false, Some(&me));
                    seats[1].identity = if state == "hidden" {
                        SeatIdentity::Hidden
                    } else {
                        SeatIdentity::Public
                    };
                    st.scope = Some(scope(&s.puuid, &m));
                    let frame = st.publish_roster(&m, seats);
                    let key = feed_key(&st, frame, true, "InProgress", &me, &s, &game).unwrap();
                    assert_eq!(key.cap, Some(3));
                    let (stamp, _) = begin(&mut st, Some(key)).unwrap();
                    let mut feed = json!({"gameData":{"gameTime":42},"activePlayer":{"riotId":"Example#TEST"},
                        "allPlayers":[{"team":"ORDER","riotId":"Example#TEST","championName":"安妮","level":4,"isBot":false},
                        {"team":"ORDER","riotId":"Player2#ABC","championName":"奥拉夫","level":7,"isBot":false},
                        {"team":"ORDER","riotId":"Player3#ABC","championName":"加里奥","level":7,"isBot":false}]});
                    if reverse {
                        feed["allPlayers"].as_array_mut().unwrap().swap(1, 2);
                    }
                    let parsed =
                        game_names::decode_feed(feed.to_string().as_bytes(), "Example#TEST", false);
                    finish(&mut st, stamp, Instant::now(), parsed);
                    if state == "revoked" {
                        let client = st.privacy.current().unwrap().clone();
                        st.privacy.hide(&client, "user2");
                    }
                    if state != "public" {
                        assert_eq!(combat_snapshot(&st)[1], Err(CombatGap::Restricted));
                    }
                    let gaps = missing(&st);
                    if champion == 0 {
                        assert!(gaps.is_empty());
                    } else {
                        assert_eq!(gaps.len(), 1);
                        assert_eq!(gaps[0].display_name, "Player3#ABC");
                    }
                }
            }
        }
    }

    #[test]
    fn missing_player_feed_and_recovered_combat() {
        let (mut st, me, s, mut game) = fixture();
        let d = &mut game["gameData"];
        d["queueId"] = json!(2400);
        d["teamOne"].as_array_mut().unwrap().pop();
        for (i,key) in ["teamOne","teamTwo"].iter().enumerate() {
            for (j,p) in d[*key].as_array_mut().unwrap().iter_mut().enumerate() {
                let n = i*5+j+1;
                if n != 1 { *p = json!({"puuid":format!("user{n}"),"gameName":format!("Player{n}"),"championId":n}); }
            }
        }
        let feed = json!({"gameData":{"gameTime":42},"activePlayer":{"riotId":"Example#TEST"},
            "allPlayers":[{"team":"ORDER","riotId":"Example#TEST","championName":"安妮","level":4,"isBot":false},
            {"team":"ORDER","riotId":"Player5#ABC","championName":"赵信","level":7,"isBot":false}]});
        for size in [9,10] {
            if size == 10 {
                game["gameData"]["playerChampionSelections"] = json!([{"puuid":"user5","championId":5}]);
            }
            let (m,seats) = roster::parse_live("HN1",&game,false,Some(&me));
            assert_eq!(m.participants.len(),size);
            st.scope = Some(scope(&s.puuid,&m));
            let frame = st.publish_roster(&m,seats);
            let key = feed_key(&st,frame,true,"InProgress",&me,&s,&game).unwrap();
            assert_eq!(key.blocked,vec![false;size]);
            if size == 9 { assert!(!key.names); }
            st.panel.next = None;
            let (stamp,_) = begin(&mut st,Some(key)).unwrap();
            let parsed = game_names::decode_feed(feed.to_string().as_bytes(),"Example#TEST",false);
            finish(&mut st,stamp,Instant::now(),parsed);
            if size == 9 { assert_eq!(missing(&st)[0].champion_id,5); }
            else {
                assert!(missing(&st).is_empty());
                assert_eq!(combat_snapshot(&st)[4].as_ref().unwrap().level,Some(7));
            }
        }
    }
    #[test]
    fn panel_gate() {
        let (mut st, me, s, game) = fixture();
        let f = st.roster_view.as_ref().unwrap().0;
        for phase in ["Matchmaking", "GameStart", "ChampSelect", "EndOfGame"] {
            assert!(feed_key(&st, f, false, phase, &me, &s, &game).is_none());
            assert!(feed_key(&st, f, true, phase, &me, &s, &game).is_none());
        }
        let combat_only = feed_key(&st, f, false, "InProgress", &me, &s, &game).unwrap();
        assert!(!combat_only.names);
        let (stamp, _) = begin(&mut st, Some(combat_only)).unwrap();
        finish(&mut st, stamp, Instant::now(), rows(1.));
        assert!(snapshot(&st).is_empty());
        assert!(
            st.panel
                .view
                .as_ref()
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .1
                .is_empty()
        );
        for flag in [
            json!({"nameVisibilityType":"HIDDEN"}),
            json!({"privacy":"PRIVATE"}),
            json!({"statusCode":403}),
            json!({"isPseudonym":true}),
            json!({"isAnonymous":true}),
        ] {
            let mut g = game.clone();
            g["gameData"]["teamTwo"][1] = flag;
            g["gameData"]["teamTwo"][1]["championId"] = json!(2);
            let (m, seats) = roster::parse_live("HN1", &g, false, Some(&me));
            let f = st.publish_roster(&m, seats);
            assert!(
                feed_key(&st, f, true, "InProgress", &me, &s, &g)
                    .unwrap()
                    .names
            );
        }
    }
    #[test]
    fn same_frame_refresh_failure_and_rollback() {
        let (mut st, me, s, game) = fixture();
        let f = st.roster_view.as_ref().unwrap().0;
        let key = |st: &history::State| feed_key(st, f, true, "InProgress", &me, &s, &game);
        let before = st.roster_view.clone();
        for (result, n) in [
            (rows(20.), 10),
            (rows(2.), 0),
            (rows(3.), 10),
            (rows(21.), 10),
            (None, 10),
        ] {
            st.panel.next = None;
            let k = key(&st);
            let (stamp, id) = begin(&mut st, k).unwrap();
            assert_eq!(id, "Example#TEST");
            let k = key(&st);
            assert!(begin(&mut st, k).is_none());
            finish(&mut st, stamp, Instant::now(), result);
            assert_eq!(snapshot(&st).len(), n);
            let k = key(&st);
            assert!(begin(&mut st, k).is_none());
            assert_eq!(before, st.roster_view);
        }
    }
    #[test]
    fn stale_requests_are_discarded() {
        for case in 0..10 {
            let (mut st, me, s, game) = fixture();
            let f = st.roster_view.as_ref().unwrap().0;
            let key = feed_key(&st, f, true, "InProgress", &me, &s, &game);
            let (stamp, _) = begin(&mut st, key).unwrap();
            let mut sent = Instant::now();
            match case {
                0 => st.owner = None,
                1 => st.owner.as_mut().unwrap().0 = "other".into(),
                2 => st.owner.as_mut().unwrap().1 = "HN2".into(),
                3 => st.generation += 1,
                4 => st.connection += 1,
                5 => st.roster_view.as_mut().unwrap().0 += 1,
                6 => st.panel.view.as_mut().unwrap().observed -= LEASE,
                7 => st.deny("owner", 401, 0),
                8 => sent -= LEASE,
                _ => st.privacy.invalidate(),
            }
            finish(&mut st, stamp, sent, rows(12.));
            assert_eq!(
                st.panel.view.as_ref().is_some_and(|v| v.result.is_some()),
                case == 7
            );
        }
    }
    #[test]
    fn combat_http_red_owner_and_partial_rows() {
        use reqwest::blocking::Client;
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        for (mode, history) in [(0, true), (1, true), (2, true), (1, false), (2, false)] {
            let (mut st, me, s, mut game) = fixture();
            game["gameData"]["queueId"] = json!("2400");
            let mut rows = Vec::new();
            for (i, hero) in [
                "安妮",
                "奥拉夫",
                "加里奥",
                "崔斯特",
                "赵信",
                "厄加特",
                "乐芙兰",
                "弗拉基米尔",
                "费德提克",
                "凯尔",
            ]
            .iter()
            .enumerate()
            {
                let name = if i == 5 {
                    "Example".to_string()
                } else {
                    format!("青云{i}")
                };
                let mut p = json!({"championId":i+1});
                if i == 5 || mode != 0 {
                    p["puuid"] = if i == 5 {
                        json!("owner")
                    } else {
                        json!(format!("test-{i}"))
                    };
                }
                if mode == 2 || i == 5 {
                    p["gameName"] = json!(name);
                    p["tagLine"] = json!("TEST");
                }
                game["gameData"][if i < 5 { "teamOne" } else { "teamTwo" }][i % 5] = p;
                rows.push(json!({"team":if i<5{"ORDER"}else{"CHAOS"},"isBot":false,"championName":hero,"level":i+1,"scores":{"kills":i,"deaths":0,"assists":2},"items":[{"itemID":1001}],"riotIdGameName":name,"riotIdTagLine":"TEST","summonerName":name}));
            }
            let (m, seats) = roster::parse_live("HN1", &game, false, Some(&me));
            assert_eq!(m.participants[5].team_id, 200);
            assert!(seats[5].is_self);
            if mode == 2 {
                assert!(seats.iter().all(|p| p.identity == SeatIdentity::Public))
            }
            let (worker, _rx) = older::tests::fixture();
            // Hold the flight while live_tick publishes the actual poll key.
            st.panel.busy = true;
            *worker.state.lock().unwrap() = st;
            let client = LcuClient::new(config("1", "fixture", "HN1").unwrap()).unwrap();
            let (live, _, _, f, _) = live_tick(
                &worker.state,
                &client,
                &s,
                &game,
                &me,
                "InProgress",
                history,
                &worker.commands.picks,
                &Arc::new(true.into()),
                Instant::now(),
                local_pick("InProgress", &game, &me, "HN1"),
            );
            let (stamp, id, names) = {
                let state = worker.state.lock().unwrap();
                let view = state.panel.view.as_ref().unwrap();
                assert!(history || !view.key.names);
                (
                    view.stamp.clone(),
                    view.key.me.clone(),
                    names_allowed(&state, view),
                )
            };
            rows.reverse();
            let mut v = json!({"gameData":{"gameTime":20.5},"activePlayer":{"riotId":"Example#TEST"},"allPlayers":rows});
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            let body = v.to_string();
            let server = std::thread::spawn(move || {
                let (mut conn, _) = listener.accept().unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut buf = [0; 2048];
                let n = conn.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                assert!(req.starts_with("get /liveclientdata/allgamedata "));
                assert!(!req.contains("authorization"));
                write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            });
            let response = Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap()
                .get(format!("http://{addr}/liveclientdata/allgamedata"))
                .send()
                .unwrap();
            let result = game_names::decode_feed(response, &id, names);
            if !history {
                assert!(result.as_ref().unwrap().players.is_empty());
            }
            server.join().unwrap();
            finish(
                &mut worker.state.lock().unwrap(),
                stamp,
                Instant::now(),
                result,
            );
            assert!(worker.live_snapshot("other", &live, f).is_none());
            let snap = worker.live_snapshot("owner", &live, f).unwrap();
            assert!(history || snap.game_players.is_empty());
            let mut st = worker.state.lock().unwrap();
            // Concurrent history writes hold this mutex. New readers still
            // need to start OCR on the current frame and reject other owners.
            let lease = worker.pick_lease("owner", &live, f).unwrap();
            assert_eq!(lease.hero(), 6);
            assert!(lease.current());
            assert!(worker.pick_lease("other", &live, f).is_none());
            assert!(worker.pick_lease("owner", &live, f + 1).is_none());
            assert_eq!(snap.combat.len(), 10);
            for (i, r) in snap.combat.iter().enumerate() {
                let p = r.as_ref().unwrap();
                assert_eq!(
                    (p.level, p.kills, p.deaths, p.assists),
                    (Some(i as u8 + 1), Some(i as u32), Some(0), Some(2))
                );
                assert_eq!(p.items, Some(vec![1001]));
            }
            if mode == 1 {
                let candidate = "test-0".to_owned();
                st.privacy.candidates.push((0, 100, candidate.clone()));
                st.privacy.seed_private(&candidate);
                st.denied.insert(candidate.clone());
                assert!(combat_snapshot(&st)[0].is_ok());
                assert_eq!(snapshot(&st), snap.game_players);
                st.denied.remove(&candidate);
                st.privacy.candidates.clear();
            }
            let update = |st: &mut history::State, v: &Value| {
                st.panel.next = None;
                let key = feed_key(st, f, history, "InProgress", &me, &s, &game);
                let (stamp, id) = begin(st, key).unwrap();
                finish(
                    st,
                    stamp,
                    Instant::now(),
                    game_names::decode_feed(v.to_string().as_bytes(), &id, history),
                );
                combat_snapshot(st)
            };
            let mut partial = v.clone();
            partial["allPlayers"][9] = json!({});
            let available = update(&mut st, &partial);
            assert_eq!(available.iter().flatten().count(), 9);
            assert_eq!(available[5].as_ref().unwrap().kills, Some(5));
            v["allPlayers"][9]["privacy"] = json!("PRIVATE");
            v["allPlayers"][8]["scores"] = json!({"kills":-1});
            v["allPlayers"][8]["level"] = json!(0);
            v["allPlayers"][7]["championName"] = json!("崔斯特");
            v["allPlayers"][5]["riotIdTagLine"] = Value::Null;
            let out = update(&mut st, &v);
            assert_eq!(out[0], Err(CombatGap::Restricted));
            assert_eq!(out[1].as_ref().unwrap().kills, None);
            assert_eq!(out[1].as_ref().unwrap().level, None);
            assert_eq!(out[2], Err(CombatGap::MissingChampion));
            assert_eq!(out[3], Err(CombatGap::Ambiguous));
            assert!(out[4..].iter().all(|r| r.is_ok()));
            let names = snapshot(&st);
            assert!(!names.iter().any(|p| p.display_name.starts_with("青云0#")));
            assert_eq!(names.len(), if st.panel.view.as_ref().unwrap().key.names { 8 } else { 0 });
            st.panel.view.as_mut().unwrap().result.as_mut().unwrap().0 -= LEASE;
            assert!(combat_snapshot(&st).iter().all(|r| r.is_err()));
            v["gameData"]["gameTime"] = json!(1);
            assert!(update(&mut st, &v).iter().all(|r| r.is_err()));
            v["gameData"]["gameTime"] = json!(22);
            v["activePlayer"] = json!({"summonerName":"Example"});
            v["allPlayers"][9] = json!({"team":"ORDER","riotId":"Example#ALT","isBot":false});
            assert!(update(&mut st, &v).iter().all(|r| r.is_err()));
            v["activePlayer"] = json!({"riotId":"Example#TEST"});
            assert!(update(&mut st, &v)[5].is_ok());
            st.scope.as_mut().unwrap().2 += 1;
            assert!(combat_snapshot(&st).iter().all(|r| r.is_err()));
            st.reset();
            assert!(!lease.current());
        }
    }
}
