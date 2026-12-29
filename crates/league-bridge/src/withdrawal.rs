use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

const A: &str = "withdraw-a";
const B: &str = "withdraw-b";
const C: &str = "withdraw-c";

fn collect(listener: &TcpListener, n: usize) -> HashMap<String, TcpStream> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut requests = HashMap::new();
    while requests.len() < n {
        assert!(
            Instant::now() < deadline,
            "missing request, received {:?}",
            requests.keys()
        );
        let (socket, _) = match listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::yield_now();
                continue;
            }
            Err(e) => panic!("{e}"),
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut lines = BufReader::new(&socket).lines();
        let line = lines.next().unwrap().unwrap();
        for line in lines {
            if line.unwrap().is_empty() {
                break;
            }
        }
        let path = line.split_whitespace().nth(1).unwrap();
        let route = if path.contains("/SUMMARY?") {
            "summary"
        } else if path.starts_with("/lol-ranked/") {
            "rank"
        } else {
            "profile"
        };
        let id = path
            .split('/')
            .find(|id| id.starts_with("withdraw-"))
            .unwrap();
        assert!(
            requests.insert(format!("{route}/{id}"), socket).is_none(),
            "duplicate {path}"
        );
    }
    requests
}
fn reply(mut socket: TcpStream, status: u16, body: Value) {
    let body = body.to_string();
    write!(
        socket,
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}
fn wait_for(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
}

#[test]
fn withdrawal_parallel_names() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let (w, _, _) = fixture();
    let c = LcuClient::new(
        config(&listener.local_addr()?.port().to_string(), "fixture", "HN1").unwrap(),
    )?;
    let prepare = || {
        let mut st = w.state.lock().unwrap();
        st.owner = Some(("me".into(), "HN1".into()));
        st.reset();
        st.privacy.bind(&c);

        for (i, id) in [A, B, C].into_iter().enumerate() {
            st.privacy.candidates.push((i, 100, id.into()));
            st.privacy.demand(id);
            st.privacy.demand(id);
        }
    };
    prepare();
    start(&w.state);
    let mut old = collect(&listener, 3);
    prepare();
    for id in [C, B, A] {
        reply(
            old.remove(&format!("profile/{id}")).unwrap(),
            if id == B { 403 } else { 200 },
            json!({"puuid":id,"gameName":"Old","tagLine":"X","privacy":"PUBLIC"}),
        );
    }
    let mut new = collect(&listener, 3);
    assert!(w.state.lock().unwrap().privacy.names.is_empty());
    for id in [B, C, A] {
        reply(
            new.remove(&format!("profile/{id}")).unwrap(),
            200,
            json!({"puuid":id,"gameName":format!("New{id}"),"tagLine":"X","privacy":if id==C{"PRIVATE"}else{"PUBLIC"}}),
        );
        wait_for(|| w.state.lock().unwrap().privacy.public(id).is_some());
    }
    let st = w.state.lock().unwrap();
    assert!(st.denied.is_empty());
    assert_eq!(st.privacy.names.len(), 3);
    assert_eq!(st.privacy.public(C), Some(false));
    assert!(st.privacy.queue.is_empty());
    for id in [A, B, C] {
        assert_eq!(st.privacy.names[id].0, format!("New{id}"));
    }
    drop(st);
    let state = Arc::downgrade(&w.state);
    drop(w);
    wait_for(|| state.strong_count() == 0);
    Ok(())
}

#[test]
fn withdrawal_parallel_rank_and_summary() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let (w, _, _) = fixture();
    let c = LcuClient::new(config(&port.to_string(), "fixture", "HN1").unwrap())?;
    let cfg = AutomationConfig {
        history: true,
        count: 20,
        ..Default::default()
    };
    let session = SessionCache {
        puuid: "me".into(),
        platform_id: "HN1".into(),
        sgp_token: "synthetic".into(),
        expires_at: now() + 60000,
        updated_at: now(),
    };
    let active = Arc::new(true.into());
    let launch = |game: i64| {
        let (mut m, seats) = roster::parse_live(
            "HN1",
            &json!({"myTeam":[{"puuid":A,"gameName":"Alpha"},{"puuid":B,"gameName":"Bravo"}]}),
            true,
            None,
        );
        m.game_id = game;
        let mut st = w.state.lock().unwrap();
        st.owner = Some(("me".into(), "HN1".into()));
        st.reset();
        st.scope = Some(scope("me", &m));
        st.privacy.bind(&c);
        st.privacy.roster(&m);
        for id in [A, B] {
            st.privacy.seed_visible(id);
        }
        for id in [A, B] {
            st.privacy.seed_public(id);
        }
        let frame = st.publish_roster(&m, seats);
        let g = st.generation;
        let connection = st.connection;
        drop(st);
        let mut loader = ranks::Loader::new(w.commands.ranks.clone());
        loader.dispatch(&c, &w.state, g, &m);
        loader.dispatch(&c, &w.state, g, &m);
        let mut handles = w.commands.ranks.lock().unwrap().take_pending();
        assert_eq!(handles.len(), 2);
        for job in live_jobs(&w.state, &cfg, &session, &m, &active, g, connection) {
            let state = w.state.clone();
            let mut db = Storage::open(":memory:").unwrap();
            cfg.save(&db).unwrap();
            db.save_session_cache(&session).unwrap();
            let key = format!("summary/{}", job.player);
            assert!(
                handles
                    .insert(
                        key,
                        thread::spawn(move || {
                            SUMMARY_PORT.set(port);
                            let (tx, rx) = mpsc::channel();
                            let _ = job.run(&mut db, &state, &tx);
                            assert!(rx.try_recv().is_err());
                            assert!(db.list_matches().unwrap().is_empty());
                        })
                    )
                    .is_none()
            );
        }
        assert_eq!(handles.len(), 4);
        let mut requests = collect(&listener, 4);
        let finish = move |kind: &str, id: &str, status: u16| {
            let key = format!("{kind}/{id}");
            let body = if kind == "summary" {
                json!({"games":[{"gameId":game+100,"participants":[{"puuid":id,"riotIdGameName":"Example"}]}]})
            } else {
                json!({"queueMap":{"RANKED_SOLO_5x5":{"tier":"MASTER","leaguePoints":game}}})
            };
            reply(requests.remove(&key).unwrap(), status, body);
            handles
                .remove(if kind == "summary" { key.as_str() } else { id })
                .unwrap()
                .join()
                .unwrap();
        };
        (m, frame, finish)
    };
    let (before, f, mut switched) = launch(7);
    {
        let mut st = w.state.lock().unwrap();
        st.owner = None;
        st.reset();
        st.owner = Some(("other".into(), "HN1".into()));
    }
    switched("rank", A, 403);
    switched("summary", B, 429);
    switched("rank", B, 200);
    switched("summary", A, 200);
    assert!(w.live_snapshot("me", &before, f).is_none());
    assert!(w.temporary_matches().is_empty());
    assert!(!w.state.lock().unwrap().cooling_down());
    let (before, f, mut disabled) = launch(8);
    {
        let mut st = w.state.lock().unwrap();
        game_roster::toggle(&mut st, false);
        st.history_paused = true;
    }
    disabled("summary", A, 403);
    disabled("rank", B, 403);
    disabled("summary", B, 200);
    disabled("rank", A, 200);
    assert!(w.live_snapshot("me", &before, f).is_none());
    assert!(w.temporary_matches().is_empty());
    w.state.lock().unwrap().history_paused = false;
    let (_, _, mut stale) = launch(9);
    let (old, f, mut late) = launch(1);
    let (m, frame, mut current) = launch(2);
    assert!(w.live_snapshot("me", &old, f).is_none());
    current("summary", B, 200);
    current("rank", A, 200);
    current("summary", A, 200);
    current("rank", B, 200);
    let snapshot = || w.live_snapshot("me", &m, frame).unwrap();
    assert_eq!(snapshot().solo_ranks.len(), 2);
    assert_eq!(w.temporary_matches()[0].participants.len(), 2);
    stale("summary", A, 429);
    stale("summary", B, 401);
    stale("rank", B, 401);
    stale("rank", A, 200);
    late("rank", A, 403);
    late("summary", B, 403);
    late("summary", A, 200);
    late("rank", B, 200);
    let st = w.state.lock().unwrap();
    assert!(
        st.denied.is_empty() && st.rank_denied.is_empty(),
        "summary {:?}, rank {:?}",
        st.denied,
        st.rank_denied
    );
    drop(st);
    assert!(!w.state.lock().unwrap().cooling_down());
    let games = w.temporary_matches();
    assert_eq!(games.len(), 1);
    assert_eq!(games[0].game_id, 102);
    assert_eq!(games[0].participants.len(), 2);
    for id in [A, B] {
        assert!(matches!(
            snapshot().solo_rank(id),
            SoloRank::Ranked { lp: 2, .. }
        ));
    }
    // Losing a visibility lease must prune just that participant, even
    // when both players share the same historical game.
    w.state.lock().unwrap().privacy.visible_live.remove(A);
    let pruned = snapshot();
    assert_eq!(pruned.games.len(), 1);
    assert_eq!(pruned.games[0].0.participants.len(), 1);
    assert_eq!(pruned.games[0].0.participants[0].puuid, B);
    assert!(!pruned.games[0].1.contains_key(A));
    assert!(matches!(pruned.solo_rank(A), SoloRank::Ranked { .. }));
    w.state.lock().unwrap().privacy.seed_visible(A);
    assert_eq!(w.temporary_matches()[0].participants.len(), 1);
    let (m, frame, mut pending) = launch(3);
    pending("rank", B, 403);
    pending("summary", B, 403);
    let mut st = w.state.lock().unwrap();
    assert!(st.rank_denied.contains(B) && st.denied.contains(B));
    let client = st.privacy.current().unwrap().clone();
    st.privacy.hide(&client, A);

    let generation = st.generation;
    let connection = st.connection;
    drop(st);
    pending("summary", A, 200);
    pending("rank", A, 200);
    let mut loader = ranks::Loader::new(w.commands.ranks.clone());
    loader.dispatch(&c, &w.state, generation, &m);
    assert!(w.commands.ranks.lock().unwrap().take_pending().is_empty());
    let view = w.live_snapshot("me", &m, frame).unwrap();
    assert!(view.solo_ranks.is_empty());
    assert_eq!(view.seats[0].identity, SeatIdentity::Hidden);
    assert!(w.temporary_matches().is_empty());
    assert!(
        live_jobs(
            &w.state, &cfg, &session, &m, &active, generation, connection
        )
        .is_empty()
    );
    Ok(())
}

#[test]
fn ten_players_load_before_names_and_keep_draft_allies() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let (w, _, _) = fixture();
    let c = LcuClient::new(config(&port.to_string(), "fixture", "HN1").unwrap())?;
    let cfg = AutomationConfig {
        history: true,
        archive: false,
        count: 20,
        ..Default::default()
    };
    let id = |i| format!("withdraw-{i}");
    let s = SessionCache {
        puuid: id(0),
        platform_id: "HN1".into(),
        sgp_token: "synthetic".into(),
        expires_at: now() + 60000,
        updated_at: now(),
    };
    let me = json!({"puuid":id(0),"gameName":"Local","tagLine":"ABC"});
    let draft = json!({"gameId":71,"localPlayerCellId":0,"myTeam":(0..5).map(|i|json!({"puuid":id(i),"cellId":i,"gameName":format!("Ally{i}"),"tagLine":"ABC"})).collect::<Vec<_>>()});
    let game = json!({"phase":"InProgress","isPrivate":true,"gameData":{"gameId":71,
        "teamOne":(0..5).rev().map(|i|json!({"puuid":id(i)})).collect::<Vec<_>>(),
        "teamTwo":(5..10).map(|i|json!({"puuid":id(i),"teamParticipantId":if i<7{42}else{0},"internalName":"legacy","privacy":if i<9{"PRIVATE"}else{"PUBLIC"}})).collect::<Vec<_>>()}});
    let tick = |phase, v| {
        live_tick(
            &w.state,
            &c,
            &s,
            v,
            &me,
            phase,
            true,
            &w.commands.picks,
            &c.active,
            Instant::now(),
            None,
        )
    };
    bind_phase(&w.state, "", "ChampSelect", &s.puuid, "HN1", &c);
    let (_, g, _, _, _) = tick("ChampSelect", &draft);
    assert!(!bind_phase(
        &w.state,
        "ChampSelect",
        "InProgress",
        &s.puuid,
        "HN1",
        &c
    ));
    let (mut live, generation, connection, _, reset) = tick("InProgress", &game);
    assert!(!reset && g == generation);
    for p in &live.participants[..4] {
        assert_eq!(
            p.riot_name,
            format!("Ally{}", p.puuid.chars().last().unwrap())
        );
    }
    assert!(
        live.participants[5..]
            .iter()
            .all(|p| p.riot_name.is_empty())
    );
    let jobs = live_jobs(&w.state, &cfg, &s, &live, &c.active, g, connection);
    assert_eq!(jobs.len(), 10);
    start(&w.state);
    ranks::Loader::new(w.commands.ranks.clone()).dispatch(&c, &w.state, g, &live);
    let ranks = w.commands.ranks.lock().unwrap().take_pending();
    assert_eq!(ranks.len(), 10);
    let mut summaries = vec![];
    for job in jobs {
        let state = w.state.clone();
        let mut db = Storage::open(":memory:")?;
        cfg.save(&db)?;
        db.save_session_cache(&s)?;
        summaries.push(thread::spawn(move || {
            SUMMARY_PORT.set(port);
            job.run(&mut db, &state, &mpsc::channel().0).unwrap();
            assert!(db.list_matches().unwrap().is_empty());
        }));
    }
    let mut requests = collect(&listener, 30);
    for i in 0..10 {
        let uid = id(i);
        let mut profile = json!({"puuid":uid,"gameName":format!("Player{i}"),"tagLine":"ABC"});
        if i != 9 {
            profile["privacy"] = json!(if i >= 5 { "PRIVATE" } else { "PUBLIC" });
        }
        reply(
            requests.remove(&format!("profile/{uid}")).unwrap(),
            200,
            profile,
        );
    }
    wait_for(|| w.state.lock().unwrap().privacy.names.len() == 9);
    let frame = publish_names(
        &mut w.state.lock().unwrap(),
        &s,
        &mut live,
        &w.commands.picks,
    )
    .unwrap();
    for p in &live.participants {
        assert!(!p.riot_name.is_empty());
        assert_eq!(
            w.profile_hidden(&s.puuid, "HN1", &p.puuid, &p.riot_name),
            (5..9).any(|i| id(i) == p.puuid)
        );
    }
    assert_eq!(
        live.participants[5].premade_group_id.as_deref(),
        Some("team:200:42")
    );
    assert_eq!(
        live.participants[5].premade_group_id,
        live.participants[6].premade_group_id
    );
    for i in 0..10 {
        let uid = id(i);
        reply(
            requests.remove(&format!("summary/{uid}")).unwrap(),
            200,
            json!({"games":[{"gameId":101,"participants":[{"puuid":uid,"kills":3},{"puuid":"unnamed"}]}]}),
        );
        reply(
            requests.remove(&format!("rank/{uid}")).unwrap(),
            200,
            json!({"queueMap":{"RANKED_SOLO_5x5":{"tier":"MASTER","leaguePoints":17}}}),
        );
    }
    for h in summaries.into_iter().chain(ranks.into_values()) {
        h.join().unwrap();
    }
    let snap = w.live_snapshot(&s.puuid, &live, frame).unwrap();
    assert_eq!(snap.solo_ranks.len(), 10);
    assert_eq!(snap.games[0].0.participants.len(), 10);
    for i in 5..9 {
        assert!(matches!(
            snap.solo_rank(&id(i)),
            SoloRank::Ranked { lp: 17, .. }
        ));
    }
    {
        let mut st = w.state.lock().unwrap();
        st.deny(&id(5), 403, s.expires_at);
        st.rank_denied.insert(id(5));
    }
    let snap = w.live_snapshot(&s.puuid, &live, frame).unwrap();
    assert_eq!(snap.solo_ranks.len(), 9);
    assert_eq!(snap.games[0].0.participants.len(), 9);
    assert_eq!(
        live_jobs(&w.state, &cfg, &s, &live, &c.active, g, connection).len(),
        9
    );
    Ok(())
}
