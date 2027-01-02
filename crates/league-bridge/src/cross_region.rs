use super::*;

pub const CN_SEARCH_REGIONS: &[&str] = &[
    "HN1", "HN10", "NJ100", "GZ100", "CQ100", "TJ100", "TJ101", "BGP2",
];

pub fn same_cn_cluster(client: &str, target: &str) -> bool {
    cn_region(client).is_some() && cn_region(target).is_some()
}

pub(crate) fn reachable(client: &str, target: &str) -> bool {
    same_platform(client, target) || same_cn_cluster(client, target)
}

fn alias_player(mut profile: Value, row: &Value, region: &str, n: &str, t: &str) -> Option<Player> {
    if profile["puuid"] != row["puuid"] || !profile_source::local_region(&profile, region) {
        return None;
    }
    for (field, key) in [("gameName", "game_name"), ("tagLine", "tag_line")] {
        let alias = row["alias"]
            .get(key)
            .or_else(|| row.get(key))
            .or_else(|| row.get(field));
        let fallback = if field == "gameName" { n } else { t };
        if let Some(value) = alias
            .and_then(Value::as_str)
            .or_else(|| (alias.is_none() && !n.is_empty() && !t.is_empty()).then_some(fallback))
        {
            if profile[field].is_null() || profile[field] == "" {
                profile[field] = value.into();
            } else if profile[field]
                .as_str()
                .is_none_or(|s| s.to_lowercase() != value.to_lowercase())
            {
                return None;
            }
        }
    }
    candidate(&profile, region, Source::Alias, n, t)
}

impl Session {
    pub(super) fn regional_profiles(&self, sgp:&SgpClient, r:&str, ids:&[String]) -> Outcome<Vec<Value>> {
        let key = core_model::canonical_platform_key(r);
        if self.state.lock().unwrap().search.region_retry.get(&key).is_some_and(|t| *t > Instant::now()) {
            return Err(RateLimited);
        }
        sgp.summoners_by_puuids(r, ids).map_err(|err| {
            if let Some(history::RetryAt(end)) = err.downcast_ref() {
                let mut st = self.state.lock().unwrap();
                if self.check_scope(&st).is_err() { return Stale; }
                st.search.region_retry.entry(key).and_modify(|t| *t = (*t).max(*end)).or_insert(*end);
            }
            let failure = diag::classify(err.as_ref());
            diag::report(ReadSource::RemoteProfile, failure);
            match failure {
                ReadFailure::Timeout => Timeout,
                ReadFailure::Http(401) => Unauthorized,
                ReadFailure::Http(403) => Forbidden,
                ReadFailure::Http(404) => NotFound,
                ReadFailure::Http(429) => RateLimited,
                ReadFailure::Decode => Malformed,
                _ => Unavailable,
            }
        })
    }

    pub(super) fn sgp(&self, cache: SessionCache) -> Outcome<SgpClient> {
        self.check(&self.state.lock().unwrap())?;
        if cache.puuid != self.owner
            || !same_platform(&cache.platform_id, &self.client.c.platform_id)
        {
            return Err(Stale);
        }
        if cache.sgp_token.trim().is_empty() {
            return Err(Unavailable);
        }
        let mut client = SgpClient::new(cache).map_err(|_| Unavailable)?;
        client.lcu = Some(self.client.clone());
        Ok(client)
    }

    pub(super) fn cached_sgp(&self) -> Outcome<SgpClient> {
        let queue = self.queue.upgrade().ok_or(Unavailable)?;
        let (tx, rx) = mpsc::channel();
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut work = older::Work::Session(tx);
        loop {
            if Instant::now() >= deadline {
                return Err(Timeout);
            }
            match queue.try_send(work) {
                Ok(()) => break,
                Err(mpsc::TrySendError::Disconnected(_)) => return Err(Unavailable),
                Err(mpsc::TrySendError::Full(pending)) => {
                    work = pending;
                    thread::sleep(Duration::from_millis(25));
                }
            }
        }
        let cache = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => Timeout,
                mpsc::RecvTimeoutError::Disconnected => Unavailable,
            })?;
        let session = cache.map_err(|stage| {
            diag::report(stage, ReadFailure::Storage);
            Unavailable
        })?.ok_or_else(|| {
            diag::report(ReadSource::SessionRead, ReadFailure::Missing);
            Unavailable
        })?;
        self.sgp(session)
    }

    pub(super) fn riot_players(
        &self,
        n: &str,
        t: &str,
        target: Option<&str>,
    ) -> Outcome<Vec<Player>> {
        let local = &self.client.c.platform_id;
        let region = target.unwrap_or(local);
        let remote = !same_platform(local, region);
        let rows = match self.read(RC_LOOKUP, Some((n, t))) {
            Ok(Value::Array(rows)) => rows,
            Ok(row) if row.is_object() => vec![row],
            Err(e @ (RateLimited | Stale)) => return Err(e),
            _ if remote && !t.is_empty() => match self.read(LCU_LOOKUP, Some((n, t))) {
                Ok(Value::Array(rows)) => rows,
                Ok(row) => vec![row],
                Err(NotFound) => vec![],
                Err(e) => return Err(e),
            },
            _ => return Ok(vec![]),
        };
        self.alias_players(&rows, n, t, target, false)
    }

    pub(super) fn alias_players(
        &self,
        rows: &[Value],
        n: &str,
        t: &str,
        target: Option<&str>,
        known_local: bool,
    ) -> Outcome<Vec<Player>> {
        let local = &self.client.c.platform_id;
        let region = target.unwrap_or(local);
        let scan = target.is_none() && cn_region(local).is_some();
        let remote = !same_platform(local, region);
        let mut aliases = std::collections::HashMap::new();
        let mut ids = Vec::new();
        for row in rows {
            let Some(id) = row["puuid"].as_str() else {
                continue;
            };
            if profile_source::identity(id)
                && roster::consistent_ids(row, id)
                && profile_source::riot_name_visible(row)
                && profile_source::riot_name_visible(&row["alias"])
                && !aliases.contains_key(id)
            {
                aliases.insert(id, row);
                ids.push(id.to_owned());
            }
        }
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let mut players = Vec::new();
        let lcu = || {
            thread::scope(|scope| {
                let mut found = Vec::new();
                let mut failure = None;
                for chunk in ids.chunks(4) {
                    let jobs: Vec<_> = chunk
                        .iter()
                        .map(|id| {
                            scope.spawn(move || {
                                self.read(&format!("/lol-summoner/v2/summoners/puuid/{id}"), None)
                            })
                        })
                        .collect();
                    for (job, id) in jobs.into_iter().zip(chunk) {
                        match job.join().map_err(|_| Unavailable)? {
                            Ok(profile) => found.extend(alias_player(
                                profile,
                                aliases[id.as_str()],
                                local,
                                n,
                                t,
                            )),
                            Err(e @ (Unauthorized | Forbidden | RateLimited | Stale)) => {
                                return Err(e);
                            }
                            Err(NotFound) if scan && !t.is_empty() => (),
                            Err(e) => failure = Some(e),
                        }
                    }
                }
                if found.is_empty() && let Some(e) = failure { return Err(e); }
                Ok(found)
            })
        };
        let cached = std::sync::OnceLock::new();
        let batch = |r: &str| -> Outcome<Vec<Player>> {
            if !self.valid() { return Err(Stale); }
            let sgp = cached.get_or_init(|| self.cached_sgp()).as_ref().map_err(|e| *e)?;
            if !self.valid() { return Err(Stale); }
            let profiles = self.regional_profiles(sgp,r,&ids)?;
            Ok(profiles
                .into_iter()
                .filter_map(|profile| {
                    let row = aliases.get(profile["puuid"].as_str()?)?;
                    let level = positive(&profile["level"]).and_then(|n| n.try_into().ok());
                    let mut p = alias_player(profile, row, r, n, t)?;
                    p.level = level.or(p.level);
                    Some(p)
                })
                .collect())
        };
        if remote {
            return batch(region).map(merge_players);
        }
        if !known_local {
            let prefer = {
                let st = self.state.lock().unwrap();
                if st.search.profile_retry.is_some_and(|t| t > Instant::now()) { return Err(RateLimited); }
                st.prefer_sgp
            };
            let lookup = || match lcu() {
                Err(NotFound) if prefer => Ok(Vec::new()),
                other => other,
            };
            let result = if sgp_base_url(local).is_some() && self.queue.upgrade().is_some() {
                preferred(prefer, || batch(local), lookup)
            } else { lookup() };
            players = match result {
                Ok(found) => found,
                Err(NotFound) => Vec::new(),
                Err(Unavailable | Timeout) if scan => Vec::new(),
                Err(e) => return Err(e),
            };
        }
        if scan {
            match cached.get_or_init(|| self.cached_sgp()) {
                Err(Stale) => return Err(Stale),
                Err(_) => return Ok(merge_players(players)),
                Ok(_) => (),
            }
            thread::scope(|scope| {
                let jobs: Vec<_> = CN_SEARCH_REGIONS
                    .iter()
                    .filter(|r| !same_platform(local, r))
                    .map(|r| scope.spawn(|| batch(r)))
                    .collect();
                let mut succeeded = false;
                for job in jobs {
                    match job.join().map_err(|_| Unavailable)? {
                        Ok(found) => {
                            succeeded = true;
                            players.extend(found);
                        }
                        Err(Stale) => return Err(Stale),
                        Err(_) => (),
                    }
                }
                if !succeeded && players.is_empty() && !known_local {
                    return Err(Unavailable);
                }
                Ok(())
            })?;
        }
        Ok(merge_players(players))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{io::Write, net::TcpListener};

    fn fixture(riot: bool) -> (BridgeWorker, mpsc::Receiver<String>) {
        fixture_with_scan(riot, false)
    }

    fn fixture_with_scan(riot: bool, fail: bool) -> (BridgeWorker, mpsc::Receiver<String>) {
        let (worker, queue) = older::tests::fixture();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let lcu = LcuClient::new(LcuConfig {
            port,
            password: "test".into(),
            riot_client: riot.then(|| (port, "rc".into())),
            platform_id: "GZ100".into(),
        })
        .unwrap();
        {
            let mut state = worker.state.lock().unwrap();
            *state = history::State::default();
            state.owner = Some(("owner".into(), "GZ100".into()));
            state.privacy.bind(&lcu);
        }
        thread::spawn(move || {
            let db = Storage::open(":memory:").unwrap();
            let cache = SessionCache {
                puuid: "owner".into(),
                platform_id: "GZ100".into(),
                sgp_token: "league".into(),
                expires_at: now() + 60000,
                updated_at: now(),
            };
            db.save_session_cache(&cache).unwrap();
            for work in queue {
                match work {
                    older::Work::Session(tx) => {
                        let _ = tx.send(Ok(Some(cache.clone())));
                    }
                    older::Work::Lookup(req) => req.run(&db),
                    _ => panic!(),
                }
            }
            let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        });
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut buf = [0; 2048];
                    let len = socket.read(&mut buf).unwrap();
                    if len == 0 {
                        return;
                    }
                    bytes.extend(&buf[..len]);
                    if bytes.windows(4).any(|w| w == b"\r\n\r\n")
                        && (!bytes.starts_with(b"POST") || bytes.ends_with(b"]"))
                    {
                        break;
                    }
                }
                let req = String::from_utf8(bytes).unwrap();
                let path = req.split_whitespace().nth(1).unwrap();
                tx.send(path.to_string()).unwrap();
                let mut status = 200;
                let game = |count: usize| {
                    json!({"platformId":"HN1","gameId":101,"gameCreation":123,
                    "participants":(0..count).map(|i|json!({"puuid":if i==0 {"other".into()}else{format!("peer{i}")},
                    "riotIdGameName":format!("Player{i}"),"teamId":100,"championId":1})).collect::<Vec<_>>()})
                };
                let body = match path {
                    "/lol-summoner/v1/current-summoner" => {
                        json!({"puuid":"owner","gameName":"Local","tagLine":"001"})
                    }
                    "/lol-summoner/v2/summoners/puuid/other" => {
                        status = 404;
                        Value::Null
                    }
                    "/entitlements/v1/token" => json!({"accessToken":"alternate"}),
                    p if p.starts_with(LCU_LOOKUP) => json!({"puuid":"other"}),
                    p if p.starts_with(RC_LOOKUP) => {
                        let name = if p.contains("tagLine=68717") {
                            "MMP、、、天禄"
                        } else {
                            "大富翁"
                        };
                        json!([{"puuid":"other","alias":{"game_name":name,"tag_line":"68717"}}])
                    }
                    p if p.starts_with("/summoner-ledge/") => {
                        if req.ends_with(r#"["owner"]"#) {
                            let body = if p.contains("/HN1/") { r#"[{"puuid":"owner"}]"# } else { "[]" };
                            write!(socket,"HTTP/1.1 200 Reply\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
                            continue;
                        }
                        assert!(
                            req.starts_with("POST ")
                                && req.contains("Bearer league")
                                && req.ends_with(r#"["other"]"#)
                        );
                        if fail {
                            status = 503;
                            Value::Null
                        } else if p.contains("/TJ101/") {
                            status = 429;
                            Value::Null
                        } else if p.contains("/HN1/") || p.contains("/NJ100/") {
                            json!([{"puuid":"other","profileIconId":89,"privacy":"PUBLIC","level":23,"lastGameDate":1700000000}])
                        } else {
                            json!([])
                        }
                    }
                    "/match-history-query/v1/products/lol/HN1_101/SUMMARY" => {
                        if req.contains("Bearer alternate") {
                            game(10)
                        } else {
                            assert!(req.contains("Bearer league"));
                            status = 401;
                            Value::Null
                        }
                    }
                    p if p.contains("/player/other/SUMMARY") => {
                        if req.contains("Bearer alternate") {
                            let mut row = game(1);
                            row.as_object_mut().unwrap().remove("platformId");
                            json!({"games":[row]})
                        } else {
                            assert!(req.contains("Bearer league"));
                            status = 403;
                            Value::Null
                        }
                    }
                    p if p.contains("/player/peer1/SUMMARY") => json!({"games":[game(10)]}),
                    _ => panic!("unexpected path {path}"),
                }
                .to_string();
                write!(socket,"HTTP/1.1 {status} Reply\r\nRetry-After: 90\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        (worker, rx)
    }

    fn wait<T>(mut poll: impl FnMut() -> Option<Outcome<T>>) -> T {
        let start = Instant::now();
        loop {
            if let Some(value) = poll() {
                return value.unwrap();
            }
            assert!(start.elapsed() < Duration::from_secs(6));
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn rate_limit_only_cools_the_affected_region() {
        let (w, requests) = fixture(true);
        for _ in 0..2 {
            let mut search = w.search_players("owner","GZ100","MMP、、、天禄","68717").unwrap();
            assert_eq!(wait(||search.poll()).players.len(),2);
        }
        let paths:Vec<_> = requests.try_iter().collect();
        assert_eq!(paths.iter().filter(|p|p.contains("/TJ101/")).count(),1);
        assert_eq!(paths.iter().filter(|p|p.contains("/HN1/")).count(),2);
        assert!(w.state.lock().unwrap().search.region_retry[&canonical_platform_key("TJ101")] > Instant::now()+Duration::from_secs(80));
        assert_eq!(w.search_cooldown_secs(),0);
    }

    #[test]
    fn failed_scan_is_not_empty_success() {
        let (w, requests) = fixture_with_scan(true, true);
        let mut search = w
            .search_players("owner", "GZ100", "MMP、、、天禄", "68717")
            .unwrap();
        let result = wait(|| search.poll().map(Ok));
        assert!(matches!(result, Err(Unavailable)));
        assert!(
            requests
                .try_iter()
                .any(|path| path.starts_with("/summoner-ledge"))
        );
    }

    #[test]
    fn owner_all_or_local() {
        for target in [None, Some("GZ100")] {
            let (w, requests) = fixture(true);
            let mut search = w
                .search_players_in_region("owner", "GZ100", target, "Local", "001")
                .unwrap();
            let players = wait(|| search.poll()).players;
            assert_eq!(players[0].platform, "GZ100");
            assert!(players.iter().all(|p| p.puuid == "owner"));
            if target.is_none() {
                assert_eq!(players[1].platform, "HN1");
            } else {
                assert_eq!(players.len(), 1);
                assert!(
                    !requests
                        .try_iter()
                        .any(|p| p.starts_with("/summoner-ledge"))
                );
            }
        }
    }

    #[test]
    fn exact_search_history_header_and_game() {
        let (w, requests) = fixture(true);
        let mut search = w
            .search_players("owner", "GZ100", "MMP、、、天禄", "68717")
            .unwrap();
        let found = wait(|| search.poll()).players;
        assert_eq!((found[0].profile_icon_id,found[0].level,found[0].private,found[0].last_game_date),
            (Some(89),Some(23),Some(false),Some(1700000000000)));
        assert_eq!(
            found
                .iter()
                .map(|p| p.platform.as_str())
                .collect::<Vec<_>>(),
            ["HN1", "NJ100"]
        );
        let paths = requests.try_iter().collect::<Vec<_>>();
        assert_eq!(
            paths
                .iter()
                .filter(|s| s.starts_with("/summoner-ledge"))
                .count(),
            7
        );
        assert!(paths.iter().any(|s| s.ends_with("/puuid/other")));
        let mut history = search.history(&found[0]).unwrap();
        let mut games = wait(|| history.poll());
        assert_eq!(games[0].platform_id, "HN1");
        assert_eq!(wait(|| history.header().cloned().map(Ok)).icon, Some(89));
        history.expand(101).unwrap();
        wait(|| history.poll_detail(&mut games));
        assert_eq!(games[0].participants.len(), 10);
        let mut archived = w.archived_header("owner", &games[0], "other").unwrap();
        assert_eq!(wait(|| archived.current().cloned().map(Ok)).icon, Some(89));
        assert!(w.player_connection_ready("owner", "HN1"));
        let mut peer = w
            .participant_history("owner", "HN1", "peer1", "Player1")
            .unwrap();
        assert_eq!(wait(|| peer.poll())[0].platform_id, "HN1");
        assert_eq!(
            requests
                .try_iter()
                .filter(|s| s == "/entitlements/v1/token")
                .count(),
            2
        );
        assert!(matches!(search.history(&found[0]), Err(Forbidden)));
        let mut second = search.history(&found[1]).unwrap();
        assert_eq!(wait(|| second.poll())[0].platform_id, "NJ100");
        w.state.lock().unwrap().owner = Some(("changed".into(), "GZ100".into()));
        assert!(!history.valid() && !search.valid() && !peer.valid());
    }

    #[test]
    fn exact_lcu_alias_without_riot_client() {
        let (w, requests) = fixture(false);
        let mut search = w
            .search_players("owner", "GZ100", "MMP、、、天禄", "68717")
            .unwrap();
        let players = wait(|| search.poll()).players;
        assert_eq!(players[0].platform, "HN1");
        assert_eq!(players[0].riot_name, "MMP、、、天禄#68717");
        assert!(requests.try_iter().any(|p| p.starts_with(LCU_LOOKUP)));
    }

    #[test]
    fn fuzzy_region_and_auto() {
        for target in [Some("NJ100"), None] {
            let (w, requests) = fixture(true);
            let mut search = w
                .search_players_in_region("owner", "GZ100", target, "大富翁", "")
                .unwrap();
            let found = wait(|| search.poll()).players;
            assert_eq!(found.last().unwrap().platform, "NJ100");
            assert_eq!(found.len(), if target.is_some() { 1 } else { 2 });
            assert_eq!(
                requests
                    .try_iter()
                    .filter(|s| s.starts_with("/summoner-ledge"))
                    .count(),
                if target.is_some() { 1 } else { 8 }
            );
            w.state.lock().unwrap().connection += 1;
            assert!(!search.valid());
        }
    }

    #[test]
    fn foreign_target_is_stale() {
        for (local, remote) in [("KR", "NA1"), ("KR", "HN1"), ("HN1", "KR")] {
            let (w, _) = older::tests::fixture();
            let lcu = LcuClient::new(LcuConfig {
                port: 1,
                password: String::new(),
                riot_client: None,
                platform_id: local.into(),
            })
            .unwrap();
            let mut st = w.state.lock().unwrap();
            st.owner = Some(("owner".into(), local.into()));
            st.privacy.bind(&lcu);
            drop(st);
            assert!(!w.player_connection_ready("owner", remote));
            assert!(matches!(
                w.participant_history("owner", remote, "other", "Player"),
                Err(Stale)
            ));
            assert!(matches!(
                w.search_players_in_region("owner", local, Some(remote), "Player", ""),
                Err(Stale)
            ));
        }
    }
}
