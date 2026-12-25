//! Explicit LCU lookups only. Retain Search while showing results, discard on
//! !valid(). Poll once per frame until Some. Only call history on user selection.
//! History contains the selected participant only, never a full lobby or archive.
use super::*;
use std::{collections::HashSet, io::Read, time::Instant};
type Outcome<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Stale,
    Busy,
    Unauthorized,
    Forbidden,
    RateLimited,
    Timeout,
    Unavailable,
    NotFound,
    Malformed,
}
use Error::*;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Current,
    Friend,
    Name,
    Alias,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Player {
    pub puuid: String,
    pub riot_name: String,
    pub platform: String,
    pub source: Source,
}
pub struct Results {
    pub players: Vec<Player>,
    pub warning: Option<Error>,
}
#[derive(Default)]
pub(super) struct Gate {
    busy: bool,
    retry: Option<Instant>,
    last: Option<(Instant, bool)>,
    serial: u64,
}
#[derive(Clone)]
struct Session {
    state: history::Shared,
    client: Arc<LcuClient>,
    owner: String,
    connection: u64,
    serial: u64,
    start: Instant,
}
struct Job<T> {
    session: Session,
    rx: Option<mpsc::Receiver<Outcome<T>>>,
}
pub struct Search {
    job: Job<Results>,
    choices: Vec<Player>,
    used: HashSet<String>,
}
pub struct History {
    job: Job<Vec<MatchRecord>>,
    id: String,
}
impl Session {
    fn check(&self, s: &history::State) -> Outcome<()> {
        if self.start.elapsed() >= Duration::from_secs(90)
            || s.search.serial != self.serial
            || s.connection != self.connection
            || !s
                .owner
                .as_ref()
                .is_some_and(|(a, r)| a == &self.owner && r == &self.client.c.platform_id)
            || !s
                .privacy
                .current()
                .is_some_and(|c| Arc::ptr_eq(c, &self.client))
        {
            return Err(Stale);
        }
        Ok(())
    }
    fn valid(&self) -> bool {
        self.check(&self.state.lock().unwrap()).is_ok()
    }
    fn launch<T: Send + 'static>(
        mut self,
        new: bool,
        f: impl FnOnce(&Session) -> Outcome<T> + Send + 'static,
    ) -> Outcome<Job<T>> {
        let mut s = self.state.lock().unwrap();
        self.check(&s)?;
        let g = &mut s.search;
        if g.retry.is_some_and(|t| t > Instant::now()) {
            return Err(RateLimited);
        }
        if g.busy
            || g.last.is_some_and(|(t, previous)| {
                (new || !previous) && t.elapsed() < Duration::from_secs(2)
            })
        {
            return Err(Busy);
        }
        if new {
            g.serial += 1;
            self.serial = g.serial;
            g.last = Some((Instant::now(), true))
        } else {
            g.last = None
        }
        g.busy = true;
        drop(s);
        let ctx = self.clone();
        let (tx, rx) = mpsc::channel();
        if thread::Builder::new()
            .name("player-lookup".into())
            .spawn(move || {
                let result = f(&ctx);
                let mut state = ctx.state.lock().unwrap();
                if matches!(result, Err(Stale)) && state.search.serial == ctx.serial {
                    state.search.serial += 1;
                }
                state.search.busy = false;
                if !new {
                    state.search.last = Some((Instant::now(), false))
                }
                drop(state);
                let _ = tx.send(result);
            })
            .is_err()
        {
            self.state.lock().unwrap().search.busy = false;
            return Err(Unavailable);
        }
        Ok(Job {
            session: self,
            rx: Some(rx),
        })
    }
    fn read(&self, path: &str, query: Option<(&str, &str)>) -> Outcome<Value> {
        if !self.valid() {
            return Err(Stale);
        }
        let c = &self.client;
        let scheme = if cfg!(test) { "http" } else { "https" };
        let url = format!("{scheme}://127.0.0.1:{}{path}", c.c.port);
        let req = match query {
            Some((name, "")) => c.http.get(url).query(&[("name", name)]),
            Some((name, tag)) => c
                .http
                .post(url)
                .json(&serde_json::json!([{"gameName":name,"tagLine":tag}])),
            None => c.http.get(url),
        };
        let response = req
            .basic_auth("riot", Some(&c.c.password))
            .timeout(Duration::from_secs(4))
            .send()
            .map_err(|e| if e.is_timeout() { Timeout } else { Unavailable })?;
        let status = response.status().as_u16();
        match status {
            200 => (),
            401 => return Err(Unauthorized),
            403 => return Err(Forbidden),
            429 => {
                let seconds = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                    .unwrap_or(60)
                    .clamp(30, 86400);
                self.state.lock().unwrap().search.retry =
                    Some(Instant::now() + Duration::from_secs(seconds));
                return Err(RateLimited);
            }
            404 => (),
            _ => return Err(Unavailable),
        }
        let mut bytes = vec![];
        response
            .take(4_194_305)
            .read_to_end(&mut bytes)
            .map_err(|_| Timeout)?;
        if bytes.len() > 4_194_304 {
            return Err(Unavailable);
        }
        let body = serde_json::from_slice::<Value>(&bytes);
        if status == 404 {
            let route_missing = body.as_ref().is_ok_and(|v| {
                v["errorCode"] == "ROUTE_NOT_FOUND"
                    || v["message"]
                        .as_str()
                        .is_some_and(|m| m.to_ascii_lowercase().contains("no route"))
            });
            return Err(if route_missing { Unavailable } else { NotFound });
        }
        body.map_err(|_| Malformed)
    }
    fn me(&self) -> Outcome<Value> {
        let me = self.read("/lol-summoner/v1/current-summoner", None)?;
        if me["puuid"] != self.owner || !same_region(&me, &self.client.c.platform_id) {
            return Err(Stale);
        }
        Ok(me)
    }
}
impl<T> Job<T> {
    fn poll(&mut self) -> Option<Outcome<T>> {
        let rx = self.rx.as_ref()?;
        let result = if !self.session.valid() {
            Err(Stale)
        } else {
            match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return None,
                _ => Err(Unavailable),
            }
        };
        self.rx = None;
        Some(result)
    }
}
fn same_region(v: &Value, r: &str) -> bool {
    ["platformId", "currentPlatformId"].iter().all(|k| {
        v.get(*k)
            .is_none_or(|x| x.as_str().is_some_and(|p| p.eq_ignore_ascii_case(r)))
    })
}
fn input(n: &str, t: &str) -> bool {
    (!n.is_empty() || !t.is_empty())
        && (n.is_empty() || roster::known_name(n))
        && n.len() <= 128
        && !n.contains('#')
        && !n.chars().any(char::is_control)
        && t.len() <= 16
        && t.bytes().all(|b| b.is_ascii_alphanumeric())
}
fn summoner_shape(v: &Value) -> bool {
    ["puuid", "gameName", "tagLine"]
        .iter()
        .all(|k| v[*k].is_string())
}
fn candidate(v: &Value, r: &str, source: Source, n: &str, t: &str) -> Option<Player> {
    let id = v["puuid"].as_str()?;
    let name = v["gameName"].as_str()?.trim();
    let tag = v[if source == Source::Friend {
        "gameTag"
    } else {
        "tagLine"
    }]
    .as_str()?;
    if !same_region(v, r)
        || (source == Source::Friend && v.get("platformId").is_none())
        || v["unnamed"] == true
        || !roster::name_visible(v)
        || !public_identity(id, name)
        || !input(name, tag)
        || tag.is_empty()
    {
        return None;
    }
    if !n.is_empty() && !t.is_empty() {
        if name.to_lowercase() != n.to_lowercase() || !tag.eq_ignore_ascii_case(t) {
            return None;
        }
    } else if !name.to_lowercase().contains(&n.to_lowercase())
        || !tag.to_ascii_lowercase().contains(&t.to_ascii_lowercase())
    {
        return None;
    }
    Some(Player {
        puuid: id.into(),
        riot_name: format!("{name}#{tag}"),
        platform: r.into(),
        source,
    })
}
impl BridgeWorker {
    pub fn search_players(
        &self,
        account: &str,
        platform: &str,
        name: &str,
        tag: &str,
    ) -> Outcome<Search> {
        submit(&self.state, account, platform, name.trim(), tag.trim())
    }
}
fn submit(
    state: &history::Shared,
    account: &str,
    platform: &str,
    n: &str,
    t: &str,
) -> Outcome<Search> {
    if !input(n, t) || account.is_empty() || platform.is_empty() || platform == "TENCENT" {
        return Err(Invalid);
    }
    let s = state.lock().unwrap();
    let client = s.privacy.current().ok_or(Unavailable)?.clone();
    if client.c.platform_id != platform {
        return Err(Stale);
    }
    let session = Session {
        state: state.clone(),
        client,
        owner: account.into(),
        connection: s.connection,
        serial: s.search.serial,
        start: Instant::now(),
    };
    drop(s);
    let (n, t) = (n.to_owned(), t.to_owned());
    let job = session.launch(true, move |ctx| {
        let me = ctx.me()?;
        let r = &ctx.client.c.platform_id;
        let mut players = vec![];
        let mut warning = None;
        let mut add = |v: &Value, source| {
            if let Some(p) = candidate(v, r, source, &n, &t)
                && !players.iter().any(|q: &Player| q.puuid == p.puuid)
            {
                players.push(p)
            }
        };
        add(&me, Source::Current);
        if !n.is_empty() {
            let path = if t.is_empty() {
                "/lol-summoner/v1/summoners"
            } else {
                "/lol-summoner/v1/summoners/aliases"
            };
            match ctx.read(path, Some((&n, &t))) {
                Err(NotFound) => (),
                Ok(v) if t.is_empty() && summoner_shape(&v) => add(&v, Source::Name),
                Ok(Value::Array(rows)) => {
                    for v in rows {
                        if summoner_shape(&v) {
                            add(&v, Source::Alias)
                        } else {
                            warning = Some(Malformed)
                        }
                    }
                }
                Ok(_) => warning = Some(Malformed),
                Err(e @ (Unavailable | Malformed)) => warning = Some(e),
                Err(e) => return Err(e),
            }
        }
        if n.is_empty() || t.is_empty() || players.is_empty() {
            match ctx.read("/lol-chat/v1/friends", None) {
                Ok(Value::Array(rows)) => {
                    for v in rows {
                        if let Some(p) = candidate(&v, r, Source::Friend, &n, &t)
                            && !players.iter().any(|q| q.puuid == p.puuid)
                        {
                            players.push(p)
                        }
                    }
                }
                Err(e @ (Unauthorized | RateLimited)) => return Err(e),
                Err(NotFound) => warning = Some(Unavailable),
                Err(e) => warning = Some(e),
                _ => warning = Some(Malformed),
            }
        }
        ctx.me()?;
        Ok(Results { players, warning })
    })?;
    Ok(Search {
        job,
        choices: vec![],
        used: HashSet::new(),
    })
}
impl Search {
    pub fn valid(&self) -> bool {
        self.job.session.valid()
    }
    pub fn poll(&mut self) -> Option<Outcome<Results>> {
        let result = self.job.poll()?;
        if let Ok(rows) = &result {
            self.choices = rows.players.clone()
        }
        Some(result)
    }
    pub fn history(&mut self, player: &Player) -> Outcome<History> {
        if !self.choices.contains(player) || self.used.contains(&player.puuid) {
            return Err(Forbidden);
        }
        let p = player.clone();
        let ctx = &self.job.session;
        ctx.allowed(&p.puuid)?;
        let job = ctx.clone().launch(false, move |s| s.matches(&p))?;
        self.used.insert(player.puuid.clone());
        Ok(History {
            job,
            id: player.puuid.clone(),
        })
    }
}
impl Session {
    fn allowed(&self, id: &str) -> Outcome<()> {
        let s = self.state.lock().unwrap();
        self.check(&s)?;
        if s.denied.contains(id) {
            return Err(Forbidden);
        }
        Ok(())
    }
    fn matches(&self, p: &Player) -> Outcome<Vec<MatchRecord>> {
        self.me()?;
        self.allowed(&p.puuid)?;
        let profile = self.read(
            &format!("/lol-summoner/v2/summoners/puuid/{}", p.puuid),
            None,
        )?;
        // PUUID lookup always returns a Summoner, even for a Chat friend.
        let mut verified = candidate(&profile, &p.platform, Source::Name, "", "").ok_or(Stale)?;
        verified.source = p.source;
        if &verified != p {
            return Err(Stale);
        }
        match profile["privacy"].as_str() {
            Some("PUBLIC") => (),
            Some("PRIVATE") => return Err(Forbidden),
            _ => return Err(Unavailable),
        }
        self.me()?;
        self.allowed(&p.puuid)?;
        let result = self.read(
            &format!(
                "/lol-match-history/v1/products/lol/{}/matches?begIndex=0&endIndex=19",
                p.puuid
            ),
            None,
        );
        if matches!(result, Err(Forbidden | Unauthorized)) {
            let mut s = self.state.lock().unwrap();
            self.check(&s)?;
            s.deny(
                &p.puuid,
                if matches!(result, Err(Forbidden)) {
                    403
                } else {
                    401
                },
                0,
            );
        }
        let data = result?;
        self.me()?;
        self.allowed(&p.puuid)?;
        parse_matches(&data, p)
    }
}
impl History {
    pub fn valid(&self) -> bool {
        self.job.session.allowed(&self.id).is_ok()
    }
    pub fn poll(&mut self) -> Option<Outcome<Vec<MatchRecord>>> {
        let result = self.job.poll()?;
        Some(result.and_then(|rows| self.job.session.allowed(&self.id).map(|_| rows)))
    }
}
fn parse_matches(data: &Value, p: &Player) -> Outcome<Vec<MatchRecord>> {
    if !same_region(data, &p.platform) {
        return Err(Stale);
    }
    let rows = data["games"]["games"].as_array().ok_or(Malformed)?;
    if rows.is_empty() && data["games"]["gameCount"] != 0 {
        return Err(Malformed);
    }
    let mut out = vec![];
    for game in rows.iter().take(20) {
        if game["platformId"] != p.platform {
            continue;
        }
        let Some(identity) = game["participantIdentities"]
            .as_array()
            .and_then(|ids| ids.iter().find(|i| i["player"]["puuid"] == p.puuid))
        else {
            continue;
        };
        let player = &identity["player"];
        if !same_region(player, &p.platform)
            || !roster::name_visible(player)
            || player["gameName"]
                .as_str()
                .is_some_and(|n| !roster::known_name(n))
            || !roster::name_visible(identity)
        {
            continue;
        }
        let Some(id) = identity["participantId"].as_u64().filter(|i| *i > 0) else {
            continue;
        };
        let Some(row) = game["participants"]
            .as_array()
            .and_then(|rs| rs.iter().find(|v| v["participantId"] == id))
        else {
            continue;
        };
        if row.get("puuid").is_some_and(|id| id != &p.puuid)
            || !roster::name_visible(row)
            || !row["stats"]["win"].is_boolean()
            || num(row, "championId") <= 0
            || num(game, "gameCreation") <= 0
            || num(game, "gameDuration") <= 0
        {
            continue;
        }
        let mut stats = row["stats"].clone();
        for key in ["teamId", "championId", "spell1Id", "spell2Id"] {
            stats[key] = row[key].clone()
        }
        stats["puuid"] = p.puuid.clone().into();
        let mut raw = game.clone();
        raw["participants"] = Value::Array(vec![stats]);
        let mut m = parse_sgp_match_json(
            &p.platform,
            &serde_json::to_vec(&raw).map_err(|_| Unavailable)?,
        )
        .map_err(|_| Unavailable)?;
        m.source = "lcu".into();
        m.archived_at = 0;
        let (name, tag) = p.riot_name.split_once('#').ok_or(Invalid)?;
        m.participants[0].riot_name = name.into();
        m.participants[0].riot_tag = tag.into();
        out.push(m)
    }
    if out.is_empty() && !rows.is_empty() {
        return Err(Unavailable);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{io::Write, net::TcpListener};
    const ME: &str = "/lol-summoner/v1/current-summoner";
    const ALIAS: &str = "/lol-summoner/v1/summoners/aliases";
    const FRIENDS: &str = "/lol-chat/v1/friends";
    const PROFILE: &str = "/lol-summoner/v2/summoners/puuid/other";
    const GAMES: &str = "/lol-match-history/v1/products/lol/other/matches?begIndex=0&endIndex=19";
    fn me() -> (&'static str, u16, Value) {
        (
            ME,
            200,
            json!({"puuid":"owner","gameName":"Local","tagLine":"001"}),
        )
    }
    fn other() -> Value {
        json!({"puuid":"other","gameName":"New User","tagLine":"00X","privacy":"PUBLIC"})
    }
    fn server(script: Vec<(&'static str, u16, Value)>) -> history::Shared {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let c = LcuClient::new(LcuConfig {
            port: listener.local_addr().unwrap().port(),
            password: "synthetic".into(),
            platform_id: "LAB".into(),
        })
        .unwrap();
        let mut s = history::State::default();
        s.owner = Some(("owner".into(), "LAB".into()));
        s.privacy.bind(&c);
        thread::spawn(move || {
            for (path, status, body) in script {
                let (mut socket, _) = listener.accept().unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut buf = [0; 1024];
                    let n = socket.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend(&buf[..n]);
                    if bytes.windows(4).any(|w| w == b"\r\n\r\n")
                        && (path != ALIAS || bytes.ends_with(b"]"))
                    {
                        break;
                    }
                }
                let req = String::from_utf8(bytes).unwrap();
                assert!(req.starts_with(&format!(
                    "{} {path} HTTP/",
                    if path == ALIAS { "POST" } else { "GET" }
                )));
                if path == ALIAS {
                    assert_eq!(
                        serde_json::from_str::<Value>(req.split_once("\r\n\r\n").unwrap().1)
                            .unwrap(),
                        json!([{"gameName":"New User","tagLine":"00X"}])
                    )
                }
                let b = body.to_string();
                write!(
                    socket,
                    "HTTP/1.1 {status} test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                    b.len()
                )
                .unwrap();
            }
        });
        Arc::new(std::sync::Mutex::new(s))
    }
    fn wait<T>(mut f: impl FnMut() -> Option<Outcome<T>>) -> Outcome<T> {
        let t = Instant::now();
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(t.elapsed() < Duration::from_secs(6));
            thread::sleep(Duration::from_millis(5))
        }
    }
    #[test]
    fn visible_filters() {
        for (name, tag) in [("New User", ""), ("", "00x")] {
            let mut script = vec![me()];
            if !name.is_empty() {
                script.push(("/lol-summoner/v1/summoners?name=New+User", 200, other()))
            }
            script.extend([(FRIENDS,200,json!([
 {"gameName":"New User","gameTag":"00X","platformId":"LAB","puuid":"other"},
 {"gameName":"New User","gameTag":"00X","platformId":"OTHER","puuid":"foreign"},
 {"gameName":"New User","gameTag":"00X","platformId":"LAB","puuid":"hidden-id","isAnonymous":true}])),me()]);
            let s = server(script);
            let mut q = submit(&s, "owner", "LAB", name, tag).unwrap();
            let rows = wait(|| q.poll()).unwrap().players;
            assert_eq!(rows.len(), 1);
            assert_eq!(
                rows[0].source,
                if name.is_empty() {
                    Source::Friend
                } else {
                    Source::Name
                }
            );
            s.lock().unwrap().owner = None;
            assert!(!q.valid());
            assert!(matches!(q.history(&rows[0]), Err(Stale)));
        }
        assert!(!input("匿名", "001"));
        assert!(!input("", ""));
        assert!(candidate(&other(), "LAB", Source::Alias, "New User", "0X").is_none());
    }
    fn friend() -> Value {
        json!({"puuid":"other","gameName":"New User","gameTag":"00X","platformId":"LAB"})
    }
    #[test]
    fn query_responses() {
        for (status, body, warning) in [
            (404, Value::Null, None),
            (
                404,
                json!({"message":"No route for request"}),
                Some(Unavailable),
            ),
            (200, Value::Null, Some(Malformed)),
            (200, json!([{}, other()]), Some(Malformed)),
            (200, json!([]), None),
        ] {
            let mut script = vec![me(), (ALIAS, status, body.clone())];
            if body[1].is_null() {
                script.push((FRIENDS, 200, json!([friend()])))
            }
            script.push(me());
            let s = server(script);
            let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
            let result = wait(|| q.poll()).unwrap();
            assert_eq!(result.warning, warning);
            assert_eq!(result.players.len(), 1);
        }
        let s = server(vec![
            me(),
            (ALIAS, 404, Value::Null),
            (FRIENDS, 200, json!([])),
            me(),
        ]);
        let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
        let result = wait(|| q.poll()).unwrap();
        assert!(result.players.is_empty() && result.warning.is_none());
    }
    #[test]
    fn twenty_visible_games() {
        for source in [Source::Current, Source::Friend, Source::Name] {
            let mut script = vec![me()];
            if source == Source::Name {
                script.push(("/lol-summoner/v1/summoners?name=New+User", 200, other()))
            }
            let (name, tag, profile_path, history_path, mut profile) = match source {
                Source::Current => (
                    "",
                    "001",
                    "/lol-summoner/v2/summoners/puuid/owner",
                    "/lol-match-history/v1/products/lol/owner/matches?begIndex=0&endIndex=19",
                    me().2,
                ),
                Source::Name => ("New User", "", PROFILE, GAMES, other()),
                _ => ("", "00x", PROFILE, GAMES, other()),
            };
            profile["privacy"] = "PUBLIC".into();
            let id = profile["puuid"].as_str().unwrap().to_owned();
            let games:Vec<_>=(1..=20).map(|i|json!({"platformId":"LAB","gameId":i,"gameDuration":300,"gameCreation":1000,"participantIdentities":[{"player":{"puuid":id,"platformId":"LAB","currentPlatformId":"LAB","gameName":profile["gameName"],"tagLine":profile["tagLine"]},"participantId":2}],"participants":[{"participantId":1},{"participantId":2,"championId":11,"stats":{"kills":9,"win":true}}]})).collect();
            script.extend([
                (FRIENDS, 200, json!([friend()])),
                me(),
                me(),
                (profile_path, 200, profile),
                me(),
                (
                    history_path,
                    200,
                    json!({"platformId":"LAB","games":{"gameCount":20,"games":games}}),
                ),
                me(),
            ]);
            let s = server(script);
            let mut q = submit(&s, "owner", "LAB", name, tag).unwrap();
            let p = wait(|| q.poll()).unwrap().players.remove(0);
            assert_eq!(p.source, source);
            let mut h = q.history(&p).unwrap();
            let rows = wait(|| h.poll()).unwrap();
            assert_eq!(rows.len(), 20);
            assert!(
                rows.iter()
                    .all(|m| m.participants.len() == 1 && m.participants[0].puuid == id)
            );
            s.lock().unwrap().owner = None;
            assert!(!h.valid() && !q.valid());
        }
    }
    #[test]
    fn selected_only() {
        let games = json!({"platformId":"LAB","games":{"games":[{"platformId":"LAB","gameId":7,"gameDuration":300,"gameCreation":1000,"participantIdentities":[{"player":{"puuid":"other"},"participantId":2}],"participants":[{"participantId":1},{"participantId":2,"championId":11,"stats":{"kills":9,"win":true}}]}]}});
        let s = server(vec![
            me(),
            (ALIAS, 200, json!([other()])),
            me(),
            me(),
            (PROFILE, 200, other()),
            me(),
            (GAMES, 200, games),
            me(),
        ]);
        let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
        let p = wait(|| q.poll()).unwrap().players.remove(0);
        let mut fake = p.clone();
        fake.puuid = "fake".into();
        assert!(matches!(q.history(&fake), Err(Forbidden)));
        let mut h = q.history(&p).unwrap();
        assert!(matches!(q.history(&p), Err(Forbidden)));
        let rows = wait(|| h.poll()).unwrap();
        assert_eq!(rows[0].participants.len(), 1);
        assert_eq!(rows[0].participants[0].kills, 9);
        assert!(s.lock().unwrap().scope.is_none());
        q.job.session.start -= Duration::from_secs(91);
        assert!(!q.valid());
    }
    #[test]
    fn status_and_denial() {
        for (status, error) in [
            (401, Unauthorized),
            (403, Forbidden),
            (404, NotFound),
            (429, RateLimited),
            (500, Unavailable),
        ] {
            let s = server(vec![
                me(),
                (ALIAS, 200, json!([other()])),
                me(),
                me(),
                (PROFILE, 200, other()),
                me(),
                (GAMES, status, Value::Null),
            ]);
            let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
            let p = wait(|| q.poll()).unwrap().players.remove(0);
            let mut h = q.history(&p).unwrap();
            assert_eq!(wait(|| h.poll()).err(), Some(error));
            assert_eq!(
                s.lock().unwrap().denied.contains("other"),
                matches!(status, 401 | 403)
            );
            if matches!(status, 401 | 403) {
                assert!(q.valid() && !h.valid());
                s.lock().unwrap().owner = None;
                assert!(!q.valid());
            }
            if status == 429 {
                assert!(matches!(
                    submit(&s, "owner", "LAB", "New User", "00X"),
                    Err(RateLimited)
                ))
            }
        }
    }

    #[test]
    fn fail_closed() {
        for (field, value, error) in [
            ("privacy", "PRIVATE", Forbidden),
            ("privacy", "UNKNOWN", Unavailable),
            ("platformId", "OTHER", Stale),
            ("puuid", "different", Stale),
            ("gameName", "Different", Stale),
            ("tagLine", "XX", Stale),
        ] {
            let mut profile = other();
            profile[field] = value.into();
            let s = server(vec![
                me(),
                (ALIAS, 200, json!([other()])),
                me(),
                me(),
                (PROFILE, 200, profile),
            ]);
            let mut q = submit(&s, "owner", "LAB", "New User", "00X").unwrap();
            assert!(matches!(
                submit(&s, "owner", "LAB", "New User", "00X"),
                Err(Busy)
            ));
            let p = wait(|| q.poll()).unwrap().players.remove(0);
            let mut h = q.history(&p).unwrap();
            assert_eq!(wait(|| h.poll()).err(), Some(error));
            s.lock().unwrap().privacy.invalidate();
            assert!(!q.valid());
        }
    }
}
