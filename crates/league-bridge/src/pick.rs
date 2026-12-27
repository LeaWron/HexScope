use super::*;

// Strict read-only live metadata. Do not coerce automation inputs.
pub(super) fn number(v: &Value) -> Option<i64> {
    let n = if let Some(s) = v.as_str() {
        if s.len() > 19
            || s.len() > 1 && s.starts_with('0')
            || !s.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        s.parse().ok()?
    } else {
        v.as_i64()?
    };
    (n >= 0).then_some(n)
}
pub(super) fn queue(d: &Value) -> Option<i64> {
    let mut q = None;
    for v in [d.get("queueId"), d["queue"].get("id")]
        .into_iter()
        .flatten()
    {
        let n = number(v)?;
        if q.is_some_and(|old| old != n) {
            return None;
        }
        q = Some(n);
    }
    q.filter(|n| *n > 0)
}
fn sid(r: &Value) -> Option<Option<i64>> {
    if r["summonerId"].is_null() {
        return Some(None);
    }
    Some(Some(number(&r["summonerId"])?).filter(|n| *n > 0))
}
pub(super) fn resolve(game: &Value, me: &Value, id: &str, region: &str) -> Option<i64> {
    let d = &game["gameData"];
    let gid = number(&d["gameId"])?;
    if gid == 0 || queue(d) != Some(2400) || !roster::ordinary_id(id) {
        return None;
    }
    for obj in [game, d] {
        if obj.get("phase").is_some_and(|v| v != "InProgress")
            || obj.get("gameId").is_some_and(|v| number(v) != Some(gid))
            || obj.get("queueId").is_some_and(|v| number(v) != Some(2400))
            || obj["queue"]
                .get("id")
                .is_some_and(|v| number(v) != Some(2400))
        {
            return None;
        }
    }
    let rows = |key: &str| match d.get(key) {
        None | Some(Value::Null) => Some(&[][..]),
        Some(v) => v.as_array().map(Vec::as_slice),
    };
    let team = rows("teamOne")?.iter().chain(rows("teamTwo")?);
    let selections = rows("playerChampionSelections")?;
    let direct = |r: &Value| {
        ["puuid", "summonerPuuid", "playerPuuid", "obfuscatedPuuid"]
            .iter()
            .any(|k| r[*k] == id)
    };
    let mut own = sid(me)?;
    // A direct PUUID can also certify the summoner ID for the other source.
    for r in team.clone().chain(selections).filter(|r| direct(r)) {
        if let Some(n) = sid(r)? {
            if own.is_some_and(|s| s != n) {
                return None;
            }
            own = Some(n);
        }
    }
    let mut hero = None;
    let mut seen = [false; 2];
    for (kind, r) in team
        .map(|r| (0, r))
        .chain(selections.iter().map(|r| (1, r)))
    {
        if !direct(r) && !(own.is_some() && number(&r["summonerId"]) == own) {
            continue;
        }
        if seen[kind]
            || (!direct(r) && !roster::profile_allowed(r))
            || !roster::consistent_ids(r, id)
            || !player_search::same_region(r, region)
            || !matches!(&r["puuid"], Value::Null) && r["puuid"] != "" && r["puuid"] != id
            || r.get("gameId").is_some_and(|v| number(v) != Some(gid))
            || r["queue"]
                .get("id")
                .is_some_and(|v| number(v) != Some(2400))
            || r.get("queueId").is_some_and(|v| number(v) != Some(2400))
            || r.get("phase").is_some_and(|v| v != "InProgress")
        {
            return None;
        }
        seen[kind] = true;
        if r["championId"].is_null() {
            continue;
        }
        let n = number(&r["championId"])?;
        if n == 0 {
            continue;
        }
        if n > i32::MAX as i64 || hero.is_some_and(|h| h != n) {
            return None;
        }
        hero = Some(n);
    }
    hero
}

pub(super) fn status(phase: &str, game: Option<&Value>, bound: bool) -> &'static str {
    match (phase, game) {
        ("InProgress", None) => "对局读取失败，正在重试",
        ("InProgress", Some(g)) => match queue(&g["gameData"]) {
            Some(2400) if !bound => "已进入对局，等待确认本人英雄",
            Some(2400) => "正在同步本局英雄",
            Some(_) => "本局不是海克斯大乱斗",
            None => "正在同步本局模式",
        },
        ("GameStart", _) => "对局加载中",
        _ => "等待进入对局",
    }
}
#[test]
fn selection_binding() {
    use serde_json::json;
    let me = json!({"puuid":"own","summonerId":51});
    let g = json!({"phase":"InProgress","gameData":{"gameId":"12","queue":{"id":"2400"},"teamOne":[],"teamTwo":[{"puuid":"own","championId":0}],"playerChampionSelections":[{"summonerId":"51","championId":"7"}]}});
    assert_eq!(checked_pick("InProgress", &g, &me, "NA1"), Some((7, false)));
}
#[test]
fn current_game_matrix() {
    use serde_json::json;
    let me = json!({"puuid":"own","summonerId":51});
    let check = |g: &Value| checked_pick("InProgress", g, &me, "NA1");
    let mut g = json!({"gameData":{"gameId":12,"queue":{"id":2400},"teamOne":[],"teamTwo":[],"playerChampionSelections":[{"puuid":"own","championId":7}]}});
    assert_eq!(check(&g), Some((7, false)));
    let mut only = g.clone();
    only["gameData"].as_object_mut().unwrap().remove("teamOne");
    only["gameData"].as_object_mut().unwrap().remove("teamTwo");
    assert_eq!(check(&only), Some((7, false)));
    only["gameData"]["playerChampionSelections"][0] =
        json!({"summonerId":51,"championId":7,"isHidden":true});
    assert!(check(&only).is_none());
    assert!(checked_pick("ChampSelect", &g, &me, "NA1").is_none());
    assert!(status("InProgress", None, false).contains("重试"));
    assert!(status("InProgress", Some(&g), false).contains("本人英雄"));
    for (key, value) in [
        ("gameId", json!(13)),
        ("queueId", json!(450)),
        ("phase", json!("ChampSelect")),
        ("summonerId", json!(52)),
        ("playerPuuid", json!("other")),
        ("championId", json!("+7")),
        ("championId", json!("2147483648")),
        ("championId", json!("07")),
        ("championId", json!(7.0)),
    ] {
        let mut bad = g.clone();
        bad["gameData"]["playerChampionSelections"][0][key] = value;
        assert!(check(&bad).is_none(), "{key}");
    }
    g["gameData"]["queueId"] = json!(450);
    assert!(check(&g).is_none());
    g["gameData"]["queue"]["id"] = json!("450");
    assert!(check(&g).is_none());
    assert!(status("InProgress", Some(&g), false).contains("不是"));
    let d = &mut g["gameData"];
    d["queueId"] = json!(2400);
    d["queue"]["id"] = json!("2400");
    d["teamOne"] = json!([{"summonerId":51,"championId":8}]);
    assert!(check(&g).is_none());
    g["gameData"]["teamOne"][0]["championId"] = json!(7);
    g["gameData"]["teamTwo"] = g["gameData"]["teamOne"].clone();
    assert!(check(&g).is_none());
    g["gameData"]["teamTwo"] = json!([]);
    let rows = g["gameData"]["playerChampionSelections"]
        .as_array_mut()
        .unwrap();
    rows.push(rows[0].clone());
    assert!(check(&g).is_none());
}
#[test]
fn roster_binding() {
    use serde_json::json;
    let worker = BridgeWorker {
        control: Arc::new(std::sync::Mutex::new(Control::new(None))),
        state: Default::default(),
        commands: CommandSender::channel().0,
        events: mpsc::channel().1,
    };
    let active = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let me = json!({"puuid":"own","summonerId":51});
    let rows = (0..5)
        .map(|_| json!({"gameName":"同名","championId":9}))
        .collect::<Vec<_>>();
    for side in ["teamOne", "teamTwo"] {
        for q in [json!(2400), json!("2400")] {
            let mut g = json!({"phase":"InProgress","gameData":{"gameId":"12","queue":{"id":q},"teamOne":rows,"teamTwo":rows,"playerChampionSelections":[{"summonerId":"51","championId":"7"}]}});
            g["gameData"][side][2] = json!({"puuid":"own","gameName":"同名","championId":0});
            let (_, game) = poll_live("InProgress", None, |_| Some(g));
            let g = game.unwrap();
            let b = local_pick("InProgress", &g, &me, "NA1").unwrap();
            let (m, seats) = roster::parse_live("NA1", &g, false, Some(&me));
            let mut state = worker.state.lock().unwrap();
            state.owner = Some(("own".into(), "NA1".into()));
            let frame = state.publish_roster(&m, seats);
            let publish = |age, hero| {
                publish_pick(
                    &mut worker.commands.picks.lock().unwrap(),
                    &active,
                    std::time::Instant::now() - Duration::from_secs(age),
                    (0, 0, b.game),
                    frame,
                    Some(&m),
                    hero,
                )
            };
            publish(0, Some(b.hero));
            drop(state);
            let lease = worker.pick_lease("own", &m, frame).unwrap();
            assert_eq!(lease.hero(), 7);
            assert!(!lease.unique_hero());
            let guard = worker.state.lock().unwrap();
            // History contention cannot end an already verified session or grant a new one.
            assert!(lease.current());
            assert!(worker.pick_lease("own", &m, frame).is_none());
            drop(guard);
            assert!(lease.current());
            publish(3, Some(b.hero));
            assert!(worker.pick_status().contains("超时"));
            assert!(!lease.current());
            publish(0, Some(b.hero));
            assert!(!lease.current());
            let next = worker.pick_lease("own", &m, frame).unwrap();
            publish(0, None);
            assert!(!next.current());
        }
    }
}
