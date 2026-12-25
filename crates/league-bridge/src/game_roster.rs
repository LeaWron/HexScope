use super::*;
use std::time::Instant;

const LEASE: Duration = Duration::from_secs(5);
const REFRESH: Duration = Duration::from_secs(3);
const MAX_RETRY: Duration = Duration::from_secs(20);

#[derive(PartialEq, Eq)]
pub(super) struct Key {
    frame: u64,
    connection: u64,
    generation: u64,
    owner: String,
    region: String,
    game: i64,
    me: String,
    expires: i64,
    updated: i64,
}

struct View {
    key: Key,
    client: std::sync::Weak<LcuClient>,
    observed: Instant,
    started: Instant,
    stamp: Arc<()>,
    result: Option<(Instant, Vec<InGamePlayer>)>,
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
        && now() < k.expires
        && st.connection == k.connection
        && st.generation == k.generation
        && st
            .owner
            .as_ref()
            .is_some_and(|(id, r)| id == &k.owner && r == &k.region)
        && st
            .scope
            .as_ref()
            .is_some_and(|(id, r, g, _)| id == &k.owner && r == &k.region && *g == k.game)
        && st
            .roster_view
            .as_ref()
            .is_some_and(|(f, _, _)| *f == k.frame)
        && st
            .privacy
            .current()
            .is_some_and(|c| c.c.platform_id == k.region && v.client.ptr_eq(&Arc::downgrade(c)))
        && st.denied.is_empty()
        && st.expired.is_empty()
        && st.rank_denied.is_empty()
        && st.roster_view.as_ref().is_some_and(|(_, m, _)| {
            m.participants
                .iter()
                .map(|p| p.puuid.as_str())
                .chain([k.owner.as_str()])
                .all(|id| {
                    id.is_empty()
                        || (st.privacy.public(id) != Some(false)
                            && !st.privacy.revoked_since(id, v.started))
                })
        })
}

pub(super) fn snapshot(st: &history::State) -> Vec<InGamePlayer> {
    st.panel
        .view
        .as_ref()
        .filter(|v| current(st, v))
        .and_then(|v| v.result.as_ref())
        .filter(|(t, _)| t.elapsed() < LEASE)
        .map(|(_, rows)| rows.clone())
        .unwrap_or_default()
}

pub(super) fn eligible(
    st: &history::State,
    frame: u64,
    enabled: bool,
    phase: &str,
    me: &Value,
    s: &SessionCache,
    game: &Value,
) -> Option<Key> {
    let (f, m, seats) = st.roster_view.as_ref()?;
    let (name, tag) = public_name(me, true);
    let data = &game["gameData"];
    if !enabled
        || phase != "InProgress"
        || *f != frame
        || m.game_id <= 0
        || num(data, "gameId") != m.game_id
        || s.platform_id != m.platform_id
        || me["puuid"] != s.puuid
        || !public_identity(&s.puuid, name)
        || !roster::known_name(tag)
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
        || s.expires_at <= now()
        || s.sgp_token.trim().is_empty()
        || seats.len() != 10
        || !seats.iter().any(|p| p.identity == SeatIdentity::Pending)
        || seats.iter().any(|p| p.identity == SeatIdentity::Hidden)
        || m.participants.len() != 10
        || m.participants.iter().any(|p| p.champion_id <= 0)
        || [100, 200]
            .iter()
            .any(|team| m.participants.iter().filter(|p| p.team_id == *team).count() != 5)
        || [me, game, data]
            .into_iter()
            .chain(
                ["teamOne", "teamTwo"]
                    .into_iter()
                    .flat_map(|side| data[side].as_array().into_iter().flatten()),
            )
            .any(|p| {
                [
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
                    || [
                        "gameName",
                        "summonerName",
                        "riotIdGameName",
                        "displayName",
                        "riotId",
                    ]
                    .iter()
                    .any(|key| {
                        p[*key].as_str().is_some_and(|name| {
                            matches!(
                                riot_id_parts(name, "")
                                    .0
                                    .to_ascii_lowercase()
                                    .trim_end_matches(|c: char| c.is_ascii_digit() || c == ' '),
                                "masked" | "alias" | "pseudonym" | "restricted" | "化名"
                            )
                        })
                    })
                    || ["status", "statusCode", "errorCode"].iter().any(|key| {
                        p.get(*key).is_some_and(|x| {
                            matches!(x.as_i64(), Some(401 | 403))
                                || matches!(
                                    x.as_str(),
                                    Some("401" | "403" | "PRIVATE" | "FORBIDDEN" | "UNAUTHORIZED")
                                )
                        })
                    })
            })
    {
        return None;
    }
    Some(Key {
        frame,
        connection: st.connection,
        generation: st.generation,
        owner: s.puuid.clone(),
        region: s.platform_id.clone(),
        game: m.game_id,
        me: riot_id(name, tag),
        expires: s.expires_at,
        updated: s.updated_at,
    })
}

fn begin(st: &mut history::State, key: Option<Key>) -> Option<(Arc<()>, String)> {
    let Some(key) = key else {
        st.panel.clear();
        return None;
    };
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
    v.result = None;
    if let Some(rows) = result.filter(|r| {
        sent.elapsed() < LEASE && r.game_time.is_finite() && r.game_time >= v.clock.unwrap_or(0.0)
    }) {
        v.retry = REFRESH;
        v.clock = Some(rows.game_time);
        v.result = Some((Instant::now(), rows.players));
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
            let result = valid.then(|| game_names::fetch(&id)).flatten();
            #[cfg(test)]
            let result = {
                let _ = (valid, id);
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
            let key = eligible(st, f, true, "InProgress", &me, &s, &game);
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
            assert_eq!(snapshot(&st).len(), if success { 10 } else { 0 });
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
        assert!(eligible(&st, f, true, "InProgress", &me, &s, &game).is_none());
        me["riotId"] = Value::Null;
        me["tagLine"] = Value::Null;
        assert!(eligible(&st, f, true, "InProgress", &me, &s, &game).is_none());
    }
    #[test]
    fn panel_gate() {
        let (mut st, me, s, game) = fixture();
        let f = st.roster_view.as_ref().unwrap().0;
        for phase in ["GameStart", "ChampSelect", "EndOfGame"] {
            assert!(eligible(&st, f, true, phase, &me, &s, &game).is_none());
        }
        assert!(eligible(&st, f, false, "InProgress", &me, &s, &game).is_none());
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
            assert!(eligible(&st, f, true, "InProgress", &me, &s, &g).is_none());
        }
    }
    #[test]
    fn same_frame_refresh_failure_and_rollback() {
        let (mut st, me, s, game) = fixture();
        let f = st.roster_view.as_ref().unwrap().0;
        let key = |st: &history::State| eligible(st, f, true, "InProgress", &me, &s, &game);
        let before = st.roster_view.clone();
        for (result, n) in [(rows(20.), 10), (rows(19.), 0), (rows(21.), 10), (None, 0)] {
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
            let key = eligible(&st, f, true, "InProgress", &me, &s, &game);
            let (stamp, _) = begin(&mut st, key).unwrap();
            let mut sent = Instant::now();
            match case {
                0 => st.owner = None,
                1 => st.owner.as_mut().unwrap().0 = "other".into(),
                2 => st.owner.as_mut().unwrap().1 = "HN2".into(),
                3 => st.generation += 1,
                4 => st.connection += 1,
                5 => st.roster_view.as_mut().unwrap().0 += 1,
                6 => st.panel.view.as_mut().unwrap().key.expires = 0,
                7 => st.deny("owner", 401, 0),
                8 => sent -= LEASE,
                _ => st.privacy.invalidate(),
            }
            finish(&mut st, stamp, sent, rows(12.));
            assert!(st.panel.view.as_ref().is_none_or(|v| v.result.is_none()));
        }
    }
}
