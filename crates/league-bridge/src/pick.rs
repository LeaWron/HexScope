use super::*;

// Strict read-only live metadata. Do not coerce automation inputs.
pub(super) fn placeholder(v: &Value) -> bool {
    v.is_null() || v == "" || v.as_i64().is_some_and(|n| n <= 0)
        || v.as_str().is_some_and(|s| s.parse::<i64>().is_ok_and(|n| n <= 0))
}

pub(super) fn local_cell(s: &Value, row: &Value) -> bool {
    strict_number(&s["localPlayerCellId"]).is_some_and(|id| strict_number(&row["cellId"]) == Some(id))
}

pub(super) fn strict_number(v: &Value) -> Option<i64> {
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
pub(super) fn number(v: &Value) -> Option<i64> {
    if let Some(s) = v.as_str() {
        return s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse().ok()).flatten();
    }
    if v.is_f64() {
        let n = v.as_f64()?;
        return (n.fract() == 0.0 && (0.0..9007199254740992.0).contains(&n)).then_some(n as i64);
    }
    v.as_i64().filter(|&n| n >= 0)
}

pub(super) fn hex_display(q: i64) -> bool {
    core_model::is_hex_assist_queue(q)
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
    let queue_id = i64::from(automation::queue_id(&Value::Null, game)?);
    if gid == 0 || !hex_display(queue_id) || !roster::ordinary_id(id) {
        return None;
    }
    for obj in [game, d] {
        if obj.get("phase").is_some_and(|v| v != "InProgress")
            || obj.get("gameId").is_some_and(|v| number(v) != Some(gid))
        {
            return None;
        }
    }
    let rows = |key: &str| match d.get(key) {
        None | Some(Value::Null) => Some(&[][..]),
        Some(v) => v.as_array().map(Vec::as_slice),
    };
    let sides = sides(d).into_iter().map(rows).collect::<Option<Vec<_>>>()?;
    let team = sides.iter().flat_map(|side| side.iter());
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
    // Only the signed-in player's complete Riot ID can supplement a missing
    // key. This comparison never populates a roster or grants profile access.
    let me = roster::normalized_labels(me);
    let local = roster::checked_name(&me, true).filter(|(n, t)| {
        !game_roster::restricted(&me) && game_names::full_id(&riot_id(n, t)) == Some((*n, *t))
    });
    let mut hero = None;
    let mut seen = [false; 2];
    for (kind, r) in team
        .map(|r| (0, r))
        .chain(selections.iter().map(|r| (1, r)))
    {
        let keyed = direct(r) || (own.is_some() && number(&r["summonerId"]) == own);
        let normalized = roster::normalized_labels(r);
        let r = normalized.as_ref();
        let label = roster::checked_name(r, false);
        let exact = local.is_some() && label == local;
        // A stable key survives renames. Alias-only matches still need full agreement.
        if exact
            && !keyed
            && (game_roster::restricted(r)
                || sid(r)?.is_some()
                || !roster::consistent_label(r, local?)
                || !["puuid", "playerPuuid", "summonerPuuid", "obfuscatedPuuid"]
                    .iter()
                    .all(|k| r[*k].is_null() || r[*k] == ""))
        {
            return None;
        }
        if !keyed && !exact {
            continue;
        }
        if seen[kind]
            || !player_search::disclosed(r) || game_roster::explicit_restriction(r)
            || !roster::consistent_ids(r, id)
            || !player_search::same_region(r, region)
            || !matches!(&r["puuid"], Value::Null) && r["puuid"] != "" && r["puuid"] != id
            || r.get("gameId").is_some_and(|v| number(v) != Some(gid))
            || r["queue"]
                .get("id")
                .is_some_and(|v| number(v) != Some(queue_id))
            || r.get("queueId")
                .is_some_and(|v| number(v) != Some(queue_id))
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
        ("InProgress", Some(g)) => match automation::queue_id(&Value::Null, g) {
            Some(q) if hex_display(q.into()) && !bound => {
                "已进入对局，等待确认本人英雄"
            }
            Some(q) if hex_display(q.into()) => "正在同步本局英雄",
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
        ("championId", json!(7.1)),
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
                    (m.game_id, m.queue_id),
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
            publish(PICK_TTL.as_secs(), Some(b.hero));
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

#[test]
fn own_full_id_only() {
    use serde_json::json;
    let me = json!({"puuid":"owner","gameName":"Local","tagLine":"TEST"});
    for side in ["teamOne", "teamTwo"] {
        let mut g = json!({"gameData":{"gameId":12,"queueId":2400,"teamOne":[],"teamTwo":[]}});
        g["gameData"][side] = json!([{"riotId":"Local#TEST","championId":7},{"championId":7}]);
        let check = |g: &Value| checked_pick("InProgress", g, &me, "HN1");
        assert_eq!(check(&g), Some((7, false)));
        for (k, v) in [
            ("riotId", json!("Local")),
            ("riotId", json!("Local#OTHER")),
            ("puuid", json!("other")),
            ("isHidden", json!(true)),
            ("summonerId", json!(21)),
        ] {
            let mut bad = g.clone();
            bad["gameData"][side][0][k] = v;
            assert!(check(&bad).is_none(), "{k}");
        }
        g["gameData"][side][1]["riotId"] = json!("Local#TEST");
        assert!(check(&g).is_none());
    }
}

#[test]
fn ekko_in_progress() {
    use serde_json::json;
    let me = json!({"puuid":"owner","gameName":"Local","tagLine":"12345"});
    let check = |g: &Value| checked_pick("InProgress", g, &me, "HN1");
    let rows = vec![json!({"championId":245}); 5];
    let mut g =
        json!({"gameData":{"queue":{"id":"2400"},"gameId":"123","teamOne":rows,"teamTwo":rows}});
    for row in [
        json!({"riotId":"Local#12345"}),
        json!({"riotIdGameName":"Local","riotIdTagLine":12345}),
        json!({"gameName":"Local","tagLine":12345}),
    ] {
        g["gameData"]["teamTwo"][3] = row;
        g["gameData"]["teamTwo"][3]["championId"] = json!("245");
        assert_eq!(check(&g), Some((245, false)));
    }
    g["gameData"]["teamTwo"][3]["riotId"] = json!("Local#012345");
    assert!(check(&g).is_none());
}

#[test]
fn conflicting_own_sources() {
    use serde_json::json;
    let me = json!({"puuid":"owner","riotId":"Local#TEST","summonerId":51});
    let check = |g: &Value| checked_pick("InProgress", g, &me, "HN1");
    let mut g = json!({"gameData":{"gameId":123,"queueId":2400,"teamTwo":[{"puuid":"owner","championId":245}],"playerChampionSelections":[{"riotId":"Local#TEST","championId":7}]}});
    assert!(check(&g).is_none());
    g["gameData"]["playerChampionSelections"] = json!([]);
    g["gameData"]["teamTwo"][0] = json!({"summonerId":51,"riotId":"Other#TEST","championId":245});
    assert_eq!(check(&g), Some((245, false)));
    g["gameData"]["teamTwo"][0] = json!({"puuid":"owner","riotId":"Local#TEST","gameName":"Other","tagLine":"TEST","championId":245});
    assert_eq!(check(&g), Some((245, false)));
    g["gameData"]["teamTwo"][0] = json!({"puuid":"owner","tagLine":"TEST","championId":245});
    assert_eq!(check(&g), Some((245, false)));
    g["gameData"]["teamTwo"] = json!([]);
    g["gameData"]["playerChampionSelections"] =
        json!([{"riotIdGameName":"Local","riotIdTagline":"TEST","championId":245}]);
    assert_eq!(check(&g), Some((245, false)));
}

pub(super) fn team_key(p: &Value) -> Option<i64> {
    [
        "playerSubteamId",
        "subteamId",
        "subTeamId",
        "teamId",
        "team",
    ]
    .into_iter()
    .find_map(|k| number(&p[k]).filter(|n| *n > 0))
}

pub(super) fn sides(d: &Value) -> Vec<&str> {
    let mut keys = vec!["teamOne", "teamTwo"];
    if let Some(obj) = d.as_object() {
        keys.extend(obj.keys().map(String::as_str).filter(|k| {
            k.strip_prefix("team").is_some_and(|suffix| {
                matches!(
                    suffix,
                    "Three" | "Four" | "Five" | "Six" | "Seven" | "Eight"
                ) || suffix.parse::<u32>().is_ok()
            })
        }));
    }
    keys
}
pub(super) fn consistent_team(row: &Value, team: i64) -> bool {
    for fields in [
        &["playerSubteamId", "subteamId", "subTeamId"][..],
        &["teamId", "team"][..],
    ] {
        let mut values = fields
            .iter()
            .filter_map(|key| row.get(*key))
            .filter(|v| !v.is_null() && **v != 0)
            .peekable();
        if values.peek().is_some() {
            return values.all(|v| number(v) == Some(team));
        }
    }
    true
}

#[test]
fn display_only_variants_and_exact_numbers() {
    use serde_json::json;
    for queue in [2400,2401,2403,2405,2410,2450,3240,3270,3280,9999] {
        let g = json!({"gameData":{"gameId":8,"queueId":queue,"teamOne":[{
            "puuid":"mine","summonerName":"Former#ABC","championId":"007"}]}});
        let me = json!({"puuid":"mine","gameName":"Now","tagLine":"001"});
        assert_eq!(resolve(&g, &me, "mine", "NA1"), (queue != 9999).then_some(7));
    }
    for n in [json!(7.0),json!("007")] {
        assert_eq!(number(&n), Some(7));
        assert!(strict_number(&n).is_none());
    }
    for n in [json!(-1),json!("9223372036854775808"),json!(7.1)] {
        assert!(number(&n).is_none());
    }
}
