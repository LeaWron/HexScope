use super::*;
use std::{
    cell::Cell,
    fs,
    io::{Read, Write},
    net::TcpListener,
};

const SEARCH: &str = "/lol-matchmaking/v1/search";
const CHECK: &str = "/lol-matchmaking/v1/ready-check";
const ACCEPT: &str = "/lol-matchmaking/v1/ready-check/accept";
const SELECT: &str = "/lol-champ-select/v1/session";
const SPELLS: &str = "/lol-champ-select/v1/session/my-selection";
const FLOW: &str = "/lol-gameflow/v1/session";
const PHASE: &str = "/lol-gameflow/v1/gameflow-phase";
const ME: &str = "/lol-summoner/v1/current-summoner";
const REGION: &str = "/riotclient/region-locale";
const CONFIG: &str = "/lol-platform-config/v1/namespaces/LoginDataPacket/platformId";
const SESSION: &str = "/lol-login/v1/session";
const TOKEN: &str = "/lol-league-session/v1/league-session-token";
// Privacy requests run on a separate thread without the polling driver's PORT.
const PROFILE: &str = "/lol-summoner/v2/summoners/puuid/p";
const CONTROL_PROFILE: &str = "/lol-summoner/v2/summoners/puuid/q";
static PROFILE_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
thread_local! { static PORT: Cell<Option<u16>> = const { Cell::new(None) }; }

static KIWI_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

pub(super) fn endpoint(port: u16, post: bool, path: &str) -> String {
    if [
        "/lol-ranked/v1/ranked-stats/",
        "/lol-summoner/v2/summoners/puuid/",
    ]
    .iter()
    .any(|prefix| {
        matches!(
            path.strip_prefix(prefix),
            Some(
                "withdraw-a"
                    | "withdraw-b"
                    | "withdraw-c"
                    | "withdraw-0"
                    | "withdraw-1"
                    | "withdraw-2"
                    | "withdraw-3"
                    | "withdraw-4"
                    | "withdraw-5"
                    | "withdraw-6"
                    | "withdraw-7"
                    | "withdraw-8"
                    | "withdraw-9"
            )
        )
    }) {
        assert!(!post && port != 0);
        return format!("http://127.0.0.1:{port}{path}");
    }
    if matches!(path, PROFILE | CONTROL_PROFILE) {
        assert!(!post && port != 0 && PORT.get().is_none());
        assert_eq!(port, PROFILE_PORT.load(Ordering::Acquire));
        return format!("http://127.0.0.1:{port}{path}");
    }
    if path == REGION && !post && port != 0 && port == KIWI_PORT.load(Ordering::Acquire) {
        return format!("http://127.0.0.1:{port}{path}");
    }
    if path == "/entitlements/v1/token" || path.starts_with("/lol-champ-select/v1/session/bench/swap/") || path == SPELLS || path.starts_with("/lol-match-history/") {
        return format!("http://127.0.0.1:{port}{path}");
    }
    let bound = PORT.get().expect("unbound test request");
    assert_eq!(port, bound);
    assert!(matches!(
        path,
        PHASE | ME | REGION | TOKEN | CONFIG | SESSION | SEARCH | CHECK | ACCEPT | FLOW | SELECT | SPELLS | "/lol-lobby-team-builder/champ-select/v1/subset-champion-list"
    ));
    assert_eq!(post, path == ACCEPT);
    format!("http://127.0.0.1:{bound}{path}")
}

pub(super) struct Driver {
    port: u16,
    done: mpsc::Sender<Duration>,
    next: mpsc::Receiver<()>,
}
impl Driver {
    pub(super) fn install(&self, cfg: &AutomationConfig) {
        let mut allowed = AutomationConfig::default();
        if !cfg.ready.is_empty() {
            allowed.ready.entry(2400).or_default().accept = true;
        }
        if cfg.spells {
            allowed.spells = true;
            allowed.spell_strategy = 1;
        }
        assert!(*cfg == allowed);
        PORT.set(Some(self.port));
    }
    pub(super) fn advance(&self, wait: Duration) -> bool {
        self.done.send(wait).is_ok() && self.next.recv().is_ok()
    }
}

#[derive(Clone, Copy)]
enum Identity {
    New,
    Generic,
    Concrete,
    Unchanged,
    Switched,
    Reset,
}
use Identity::*;

struct Lab {
    root: PathBuf,
    listener: TcpListener,
    next: Option<mpsc::Sender<()>>,
    threads: Vec<thread::JoinHandle<()>>,
}
impl Drop for Lab {
    fn drop(&mut self) {
        self.next.take();
        let ok = self.threads.drain(..).map(|t| t.join()).collect::<Vec<_>>();
        let removed = fs::remove_dir_all(&self.root);
        if !thread::panicking() {
            removed.unwrap();
            for result in ok {
                result.unwrap();
            }
        }
    }
}

fn assert_request(stream: &mut std::net::TcpStream, path: &str, deadline: std::time::Instant) {
    let mut header = Vec::new();
    let until = deadline.min(std::time::Instant::now() + Duration::from_secs(2));
    while !header.ends_with(b"\r\n\r\n") {
        assert!(header.len() < 8192);
        let left = until
            .checked_duration_since(std::time::Instant::now())
            .unwrap();
        stream.set_read_timeout(Some(left)).unwrap();
        let mut chunk = [0; 512];
        let n = stream.read(&mut chunk).unwrap();
        assert!(n > 0 && header.len() + n <= 8192);
        header.extend_from_slice(&chunk[..n]);
    }
    let method = if path == ACCEPT { "POST" } else { "GET" };
    assert!(header.starts_with(format!("{method} {path} HTTP/1.1\r\n").as_bytes()));
}

impl Lab {
    // Serve on the test thread until the worker acknowledges this exact poll.
    fn poll(
        &self,
        done: &mpsc::Receiver<Duration>,
        worker: &BridgeWorker,
        stage: Stage,
        script: &[(&str, &str)],
        who: Option<(&str, Identity)>,
    ) -> Duration {
        let mut expected = script.iter();
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        let wait = loop {
            assert!(std::time::Instant::now() < deadline);
            match self.listener.accept() {
                Ok((mut stream, peer)) => {
                    assert!(peer.ip().is_loopback());
                    stream.set_nonblocking(false).unwrap();
                    let &(path, body) = expected.next().expect("unexpected request");
                    assert_request(&mut stream, path, deadline);
                    stream
                        .set_write_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    let status = if matches!(path, ACCEPT | CONFIG) && body == "503" {
                        "503 Service Unavailable"
                    } else if stage == Stage::Refused {
                        "403 Forbidden"
                    } else {
                        "200 OK"
                    };
                    write!(stream,"HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    match done.recv_timeout(Duration::from_millis(2)) {
                        Ok(wait) => break wait,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(_) => panic!("worker stopped"),
                    }
                }
                Err(e) => panic!("{e}"),
            }
        };
        assert!(expected.next().is_none());
        if matches!(stage, Stage::Phase | Stage::Identity) && wait == Duration::from_millis(250) {
            assert_eq!(worker.control.lock().unwrap().stage, Stage::Ready);
            assert!(worker.pending_events().next().is_none());
            return wait;
        }
        assert_eq!(worker.control.lock().unwrap().stage, stage);
        let mut events = worker
            .pending_events()
            .filter(|e| !matches!(e, BridgeEvent::Live(_)));
        if let Some((id, identity)) = who {
            if matches!(identity, Reset) {
                assert!(matches!(
                    events.next(),
                    Some(BridgeEvent::Mode(AppMode::Offline))
                ));
            }
            if !matches!(identity, Unchanged) {
                assert!(matches!(events.next(),Some(BridgeEvent::Account(a)) if a==id));
            }
            let expected_region = match identity {
                New | Reset => "LAB",
                Generic => "TENCENT",
                Concrete | Unchanged => "GZ100",
                Switched => "HN1",
            };
            assert!(
                matches!(events.next(),Some(BridgeEvent::Connected(r,n)) if r==expected_region && n==format!("{id}#00123"))
            );
        } else {
            assert!(matches!(events.next(), Some(BridgeEvent::Offline)));
            assert!(matches!(
                events.next(),
                Some(BridgeEvent::Mode(AppMode::Offline))
            ));
        }
        assert!(events.next().is_none());
        wait
    }
}

#[test]
fn ready_post_loopback() -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let root = std::env::temp_dir()
        .canonicalize()?
        .join(format!("ready-lab-{}-{port}", std::process::id()));
    fs::create_dir(&root)?;
    let (tx, next) = mpsc::channel();
    let mut lab = Lab {
        root,
        listener,
        next: Some(tx),
        threads: vec![],
    };
    let db = lab.root.join("test.sqlite");
    let mut cfg = AutomationConfig::default();
    cfg.ready.entry(2400).or_default().accept = true;
    cfg.save(&Storage::open(&db)?)?;
    fs::write(
        lab.root.join("lockfile"),
        format!("LeagueClient:1:{port}:synthetic:https"),
    )?;
    let (done, rx) = mpsc::channel();
    let worker = BridgeWorker::start_inner(
        db,
        Some(lab.root.clone()),
        Some((Driver { port, done, next }, &mut lab.threads)),
    )?;
    let me = (
        ME,
        r#"{"puuid":"demo","gameName":"demo","tagLine":"00123"}"#,
    );
    let region = (REGION, r#"{"region":"GZ100"}"#);
    let phase = (PHASE, r#""ReadyCheck""#);
    let check = [
        (SEARCH, r#"{"queueId":"2400","searchState":"Searching"}"#),
        (
            FLOW,
            r#"{"phase":"ReadyCheck","gameData":{"queue":{"id":2400},"isCustomGame":false}}"#,
        ),
        me,
        (
            CHECK,
            r#"{"state":"InProgress","playerResponse":"None","timer":6.0}"#,
        ),
    ];
    let head = [phase, me, region];
    let mut script = head.to_vec();
    script.extend(check);
    script.extend(check);
    script.push((ACCEPT, "503"));
    script.push((TOKEN, r#""""#));
    lab.poll(
        &rx,
        &worker,
        Stage::Ready,
        &script,
        Some(("demo", Concrete)),
    );
    assert_eq!(worker.match_stage(), MatchStage::Ready);
    assert!(worker.automation_warning().is_some());
    script.pop();
    script.last_mut().unwrap().1 = "";
    lab.next.as_ref().unwrap().send(())?;
    lab.poll(
        &rx,
        &worker,
        Stage::Ready,
        &script,
        Some(("demo", Unchanged)),
    );
    assert_eq!(worker.match_stage(), MatchStage::Accepted);
    assert!(worker.automation_warning().is_none());
    lab.next.as_ref().unwrap().send(())?;
    lab.poll(&rx, &worker, Stage::Ready, &head, Some(("demo", Unchanged)));
    assert_eq!(worker.match_stage(), MatchStage::Accepted);
    Ok(())
}

#[test]
fn worker_loopback_lifecycle() -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let root = std::env::temp_dir()
        .canonicalize()?
        .join(format!("bridge-lab-{}-{port}", std::process::id()));
    fs::create_dir(&root)?;
    let (tx, next) = mpsc::channel();
    let mut lab = Lab {
        root,
        listener,
        next: Some(tx),
        threads: vec![],
    };
    let db = lab.root.join("test.sqlite");
    AutomationConfig {
        history: false,
        archive: false,
        ..Default::default()
    }
    .save(&Storage::open(&db)?)?;
    let file = lab.root.join("lockfile");
    fs::write(&file, "")?;
    let (done, rx) = mpsc::channel();
    let worker = BridgeWorker::start_inner(
        db,
        Some(lab.root.clone()),
        Some((Driver { port, done, next }, &mut lab.threads)),
    )?;
    lab.poll(&rx, &worker, Stage::SelectedEmpty, &[], None);
    let replacement = lab.root.join("lockfile.tmp");
    fs::write(
        &replacement,
        format!("LeagueClient:1:{port}:synthetic:https"),
    )?;
    fs::rename(replacement, file)?;
    let step = |stage, script: &[(&str, &str)], who: Option<(&str, Identity)>| {
        lab.next.as_ref().unwrap().send(()).unwrap();
        lab.poll(&rx, &worker, stage, script, who)
    };
    let lobby = (PHASE, r#""Lobby""#);
    step(Stage::Phase, &[(PHASE, r#"" ""#)], None);
    step(Stage::Identity, &[lobby, (ME, "{}")], None);
    let ready = |id: &str, identity: Identity| {
        let me = serde_json::json!({"puuid":id,"gameName":id,"tagLine":"00123"}).to_string();
        step(
            Stage::Ready,
            &[
                lobby,
                (ME, &me),
                (REGION, r#"{"region":"LAB"}"#),
                (TOKEN, r#""""#),
            ],
            Some((id, identity)),
        );
    };
    ready("A", New);
    let epoch = || worker.commands.published.load(Ordering::Acquire);
    let old = epoch();
    let normal = Duration::from_secs(4);
    let fast = Duration::from_millis(750);
    assert_eq!(step(Stage::Refused, &[(PHASE, "{}")], None), normal);
    assert!(current_command(old, epoch(), Command::Swap(1)).is_none());
    ready("A", New);
    let restored = epoch();
    let stale = Duration::from_millis(250);
    let before = worker.state.lock().unwrap().connection;
    assert_eq!(step(Stage::Identity, &[lobby, (ME, "{}")], None), stale);
    assert!(current_command(restored, epoch(), Command::Swap(1)).is_none());
    assert_eq!(step(Stage::Phase, &[(PHASE, r#"" ""#)], None), stale);
    assert_eq!(worker.state.lock().unwrap().connection, before);
    assert_eq!(step(Stage::Phase, &[(PHASE, r#"" ""#)], None), fast);
    assert_eq!(worker.state.lock().unwrap().connection, before + 1);
    ready("A", New);
    assert_eq!(step(Stage::Phase, &[(PHASE, r#"" ""#)], None), stale);
    assert!(current_command(old, epoch(), Command::Swap(1)).is_none());
    ready("B", New);
    assert_eq!(step(Stage::Identity, &[lobby, (ME, "{}")], None), stale);
    worker.set_client_dir(Some(lab.root.clone()));
    ready("B", Reset);
    assert_eq!(step(Stage::Identity, &[lobby, (ME, "{}")], None), stale);
    let me = (ME, r#"{"puuid":"B","gameName":"B","tagLine":"00123"}"#);
    let generic = (REGION, r#"{"region":"TENCENT"}"#);
    let token = (TOKEN, r#""""#);
    step(
        Stage::Ready,
        &[lobby, me, generic, (CONFIG, "null"), (SESSION, "{}"), token],
        Some(("B", Generic)),
    );
    step(
        Stage::Ready,
        &[lobby, me, generic, (CONFIG, r#""CN-GZ100""#), token],
        Some(("B", Concrete)),
    );
    assert_eq!(
        worker.state.lock().unwrap().owner,
        Some(("B".into(), "GZ100".into()))
    );
    let gz = epoch();
    let connection = || worker.state.lock().unwrap().connection;
    let first = connection();
    step(
        Stage::Ready,
        &[lobby, me, (REGION, r#"{"region":"Tencent_GZ100"}"#)],
        Some(("B", Unchanged)),
    );
    assert_eq!((epoch(), connection()), (gz, first));
    step(
        Stage::Ready,
        &[lobby, me, (REGION, r#"{"region":"Tencent_HN1"}"#), token],
        Some(("B", Switched)),
    );
    assert_eq!(
        worker.state.lock().unwrap().owner,
        Some(("B".into(), "HN1".into()))
    );
    assert_ne!(connection(), first);
    assert!(current_command(gz, epoch(), Command::Swap(1)).is_none());
    let hn = epoch();
    let generation = connection();
    assert_eq!(step(
        Stage::Identity,
        &[lobby, me, generic, (CONFIG, "503"), (SESSION, "{}")],
        None,
    ), stale);
    assert_ne!(epoch(), hn);
    assert_eq!(connection(), generation);
    assert_eq!(
        worker.state.lock().unwrap().owner,
        Some(("B".into(), "HN1".into()))
    );
    step(Stage::Identity, &[lobby, (ME, "{}")], None);
    step(
        Stage::Ready,
        &[lobby, me, (REGION, r#"{"region":"Tencent_GZ100"}"#), token],
        Some(("B", Concrete)),
    );
    assert!(current_command(old, epoch(), Command::Swap(1)).is_none());
    Ok(())
}

#[test]
fn live_profile_requires_explicit_signal_and_active_connection() -> Result<()> {
    use ProfileCase::*;
    for case in [
        Public,
        DeniedBefore,
        Allowed,
        Reset,
        Disconnect,
        DeniedDuring,
        Cross,
        Response(200),
        Response(401),
        Response(403),
        Response(429),
        Response(404),
        Response(503),
    ] {
        check_live_profile(case)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum ProfileCase {
    Public,
    Cross,
    Response(u16),
    DeniedBefore,
    Allowed,
    Reset,
    Disconnect,
    DeniedDuring,
}

fn check_live_profile(case: ProfileCase) -> Result<()> {
    use ProfileCase::*;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    struct Registration;
    impl Drop for Registration {
        fn drop(&mut self) {
            PROFILE_PORT.store(0, Ordering::Release);
        }
    }
    PROFILE_PORT.store(port, Ordering::Release);
    let _registration = Registration;
    let (worker, rx) = older::tests::fixture();
    let client = LcuClient::new(config(&port.to_string(), "synthetic", "HN1").unwrap())?;
    let game = parse_sgp_match_json(
        "HN1",
        br#"{"gameId":42,"participants":[{"puuid":"p","riotIdGameName":"Player"},{"puuid":"q","riotIdGameName":"Control"}]}"#,
    )?;
    let hidden = || worker.profile_hidden("me", "HN1", "p", "Player");
    let restricted = || worker.history_restricted("me", "HN1", "p", "Player");
    {
        let mut st = worker.state.lock().unwrap();
        st.owner = Some(("me".into(), "HN1".into()));
        st.scope = Some(scope("me", &game));
        st.privacy.bind(&client);
        st.privacy.roster(&game);
        if matches!(case, DeniedBefore) {
            st.deny("p", 403, now() + 30000);
            assert!(!restricted());
        }
    }
    assert_eq!(restricted(), matches!(case, DeniedBefore));
    assert!(!worker.profile_hidden("me", "HN1", "p", "匿名"));
    assert!(!hidden());
    // FIFO: if denied p was queued, its GET would precede the control GET.
    let (path, id) = if matches!(case, DeniedBefore) {
        assert!(!worker.profile_hidden("me", "HN1", "q", "Control"));
        (CONTROL_PROFILE, "q")
    } else {
        (PROFILE, "p")
    };
    let (commands, ready) = CommandSender::channel();
    if matches!(case, Public) {
        let mut st = worker.state.lock().unwrap();
        st.profile_tx = Arc::downgrade(&commands.tx);
        st.privacy.sustain(&game, &["q".to_string()].into(), false);
    }
    privacy::start(&worker.state);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut stream = loop {
        assert!(std::time::Instant::now() < deadline);
        match listener.accept() {
            Ok((stream, peer)) => {
                assert!(peer.ip().is_loopback());
                break stream;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(e) => return Err(e.into()),
        }
    };
    stream.set_nonblocking(false)?;
    assert_request(&mut stream, path, deadline);
    assert!(!hidden());
    let page = || worker.visible_history("me", &game, "p");
    match case {
        Response(code) => {
            use older::Error::*;
            let initial = if code == 200 { r#"{"puuid":"p"}"# } else { "" };
            write!(
                stream,
                "HTTP/1.1 {code} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{initial}",
                initial.len()
            )?;
            while Arc::strong_count(&worker.state) > 1 {
                assert!(std::time::Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
            let expected = match code {
                200 => Unverified,
                401 => LoginExpired,
                403 => Refused,
                429 => RateLimited,
                503 => ProfileRetrying,
                _ => ProfileUnavailable,
            };
            for _ in 0..40 {
                if matches!(code, 401 | 403) {
                    assert_eq!(
                        worker.selected_history("me", &game, "p").err(),
                        Some(expected)
                    );
                }
                assert_eq!(page().err(), matches!(code, 401 | 403).then_some(expected));
                assert_eq!(
                    worker.older_history("me", "HN1", "p").err(),
                    matches!(code, 401 | 403).then_some(expected)
                );
            }
            assert!(rx.try_recv().is_err());
            if code == 503 {
                worker.state.lock().unwrap().privacy.expire_unknown("p");
                assert!(page().is_ok());
                let mut retry = loop {
                    assert!(std::time::Instant::now() < deadline);
                    if let Ok((socket, _)) = listener.accept() {
                        break socket;
                    }
                    thread::sleep(Duration::from_millis(5));
                };
                retry.set_nonblocking(false)?;
                assert_request(&mut retry, PROFILE, deadline);
                let body = r#"{"puuid":"p","privacy":"PUBLIC","platformId":"TENCENT","profilePrivacy":null,"isPrivate":null}"#;
                write!(
                    retry,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )?;
                while Arc::strong_count(&worker.state) > 1 {
                    assert!(std::time::Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(5));
                }
                let mut cursor = page().unwrap();
                cursor.request(1).unwrap();
                let Ok(older::Work::Page(req)) = rx.try_recv() else {
                    panic!()
                };
                let mut db = super::Storage::open(":memory:")?;
                AutomationConfig {
                    history: true,
                    ..Default::default()
                }
                .save(&db)?;
                db.save_session_cache(&SessionCache {
                    platform_id: "HN1".into(),
                    puuid: "me".into(),
                    sgp_token: "synthetic".into(),
                    expires_at: now() + 60000,
                    updated_at: now(),
                })?;
                SUMMARY_PORT.set(port);
                let server = thread::spawn(move || {
                    let mut socket = loop {
                        assert!(std::time::Instant::now() < deadline);
                        if let Ok((s, _)) = listener.accept() {
                            break s;
                        }
                        thread::sleep(Duration::from_millis(5));
                    };
                    socket.set_nonblocking(false).unwrap();
                    assert_request(
                        &mut socket,
                        "/match-history-query/v1/products/lol/player/p/SUMMARY?startIndex=0&count=50",
                        deadline,
                    );
                    let games:Vec<_>=(1..=20).map(|i|serde_json::json!({"json":{"gameId":i,"platformId":"HN1","participants":[{"puuid":"p","riotIdGameName":"Player"}]}})).collect();
                    let body = serde_json::json!({"totalCount":20,"games":games}).to_string();
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                });
                req.run(&mut db, &worker.state);
                server.join().unwrap();
                SUMMARY_PORT.set(0);
                assert_eq!(cursor.poll().unwrap().1.unwrap().records.len(), 20);
            } else if code != 404 {
                if matches!(code, 401 | 403) {
                    assert_eq!(
                        worker.selected_history("me", &game, "p").err(),
                        Some(expected)
                    );
                }
                assert_eq!(
                    page().err(),
                    matches!(code, 401 | 403).then_some(expected)
                );
                assert!(listener.accept().is_err());
            }
            client.active.store(false, Ordering::Release);
            return Ok(());
        }
        Reset => {
            let mut st = worker.state.lock().unwrap();
            st.reset();
            st.privacy.bind(&client);
            st.privacy.roster(&game);
        }
        Disconnect => client.active.store(false, Ordering::Release),
        DeniedDuring => worker.state.lock().unwrap().deny("p", 403, now() + 30000),
        Public | Cross | Allowed | DeniedBefore => {}
    }
    let body = if matches!(case, Public) {
        r#"{"puuid":"p","privacy":"PUBLIC","platformId":"HN1"}"#.into()
    } else if matches!(case, Cross) {
        r#"{"puuid":"p","privacy":"PUBLIC","platformId":"HN2"}"#.into()
    } else {
        format!(r#"{{"puuid":"{id}","privacy":"PRIVATE","currentPlatformId":"TENCENT"}}"#)
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )?;
    if matches!(case, Public) {
        let (generation, command) = ready.recv_timeout(Duration::from_secs(5))?;
        assert!(matches!(command, Command::ProfileReady));
        let st = worker.state.lock().unwrap();
        assert_eq!(st.generation, generation);
        assert!(st.privacy.history_lease("p").is_some());
        assert!(ready.try_recv().is_err());
    }
    // start holds the only other strong state reference from dequeue through finish.
    while Arc::strong_count(&worker.state) > 1 {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    if matches!(case, Cross) {
        assert_eq!(
            worker.selected_history("me", &game, "p").err(),
            Some(older::Error::CrossRegion)
        );
        assert_eq!(page().err(), Some(older::Error::CrossRegion));
        assert!(rx.try_recv().is_err());
    }
    if matches!(case, Allowed) {
        assert!(worker.selected_history("me", &game, "p").is_ok());
        assert!(page().is_ok());
        assert_eq!(worker.older_history("me", "HN1", "p").err(), None);
        assert!(rx.try_recv().is_err());
    }
    assert_eq!(hidden(), matches!(case, Allowed | DeniedDuring), "{case:?}");
    assert_eq!(restricted(), matches!(case, DeniedBefore | DeniedDuring));
    if matches!(case, DeniedBefore) {
        assert!(worker.profile_hidden("me", "HN1", "q", "Control"));
    }
    if matches!(case, Reset) {
        assert_eq!(worker.state.lock().unwrap().privacy.public("p"), None);
    }
    assert!(!worker.profile_hidden("me", "HN1", "p", "匿名"));
    assert!(!worker.profile_hidden("other", "HN1", "p", "Player"));
    assert!(!worker.history_restricted("me", "HN1", "p", "Other"));
    client.active.store(false, Ordering::Release);
    assert!(!hidden() && !restricted());
    Ok(())
}

// Shape from Akari's champ-select-handoff fixture + LCU schema. All identities synthetic.
#[test]
fn kiwi_loopback() -> Result<()> {
    kiwi_polls(false, false)
}

#[test]
fn slow_session_loopback() -> Result<()> {
    kiwi_polls(true, false)
}

#[test]
fn selection_timeout_keeps_roster_and_bench() -> Result<()> {
    kiwi_polls(false, true)
}

fn kiwi_polls(slow: bool, verify: bool) -> Result<()> {
    // The platform resolver's test endpoint is registered process-wide.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    use serde_json::json;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let root = std::env::temp_dir()
        .canonicalize()?
        .join(format!("kiwi-{}-{port}", std::process::id()));
    fs::create_dir(&root)?;
    let (tx, next) = mpsc::channel();
    let mut lab = Lab {
        root,
        listener,
        next: Some(tx),
        threads: vec![],
    };
    let db = lab.root.join("test.sqlite");
    let mut cfg = AutomationConfig {
        spells: true,
        spell_strategy: 1,
        ..Default::default()
    };
    cfg.ready.entry(2400).or_default().accept = true;
    cfg.save(&Storage::open(&db)?)?;
    fs::write(
        lab.root.join("lockfile"),
        format!("LeagueClient:1:{port}:synthetic:https"),
    )?;
    if verify {
        Storage::open(&db)?.save_session_cache(&SessionCache {
            platform_id: "GZ100".into(), puuid: "demo6".into(),
            expires_at: now() + 60000, ..Default::default()
        })?;
    }
    let (done, rx) = mpsc::channel();
    let worker = BridgeWorker::start_inner(
        db,
        Some(lab.root.clone()),
        Some((Driver { port, done, next }, &mut lab.threads)),
    )?;
    let (draft, drafts) = mpsc::channel();
    worker.commands.listen_draft(Some(Arc::new(move |d| {
        let _ = draft.send(d);
    })));
    let team =
        |start: usize| {
            (start..start+5).map(|i| json!({
        "cellId":i,"team":if i<5 {1} else {2},"puuid":format!("demo{i}"),
        "championId":([11,12,13,15,16,516,777,110,26,8][i]),"spell1Id":4,"spell2Id":6
    })).collect::<Vec<_>>()
        };
    struct ResetPort;
    impl Drop for ResetPort {
        fn drop(&mut self) {
            KIWI_PORT.store(0, Ordering::Release);
        }
    }
    let _reset = ResetPort;
    KIWI_PORT.store(port, Ordering::Release);
    let mut observed = Vec::new();
    let mut posts = 0;
    let mut patches = 0;
    for (index, phase) in [
        "Matchmaking",
        "ReadyCheck",
        "ChampSelect",
        "ChampSelect",
        "",
        "ChampSelect",
        "GameStart",
        "InProgress",
        "",
        "InProgress",
        "InProgress",
        "InProgress",
        "Lobby",
        "ChampSelect",
        "ChampSelect",
        "Lobby",
    ]
    .into_iter()
    .enumerate()
    {
        if index > 0 {
            lab.next.as_ref().unwrap().send(())?;
        }
        let mut selections = 0;
        let mut phases = 0;
        let mut reads = 0;
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        loop {
            assert!(std::time::Instant::now() < deadline);
            let (mut stream, peer) = match lab.listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    match rx.recv_timeout(Duration::from_millis(2)) {
                        Ok(_) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(_) => panic!("worker stopped"),
                    }
                }
                Err(e) => return Err(e.into()),
            };
            assert!(peer.ip().is_loopback());
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                stream.read_exact(&mut b)?;
                header.push(b[0]);
            }
            let header = String::from_utf8(header)?;
            assert!(header.lines().any(|line| {
                line.split_once(": ").is_some_and(|(k, v)| {
                    k.eq_ignore_ascii_case("Authorization") && v == "Basic cmlvdDpzeW50aGV0aWM="
                })
            }));
            let mut parts = header.split_whitespace();
            let method = parts.next().unwrap();
            let path = parts.next().unwrap();
            let check =
                json!({"playerResponse":"None","state":"InProgress","timer":6,"suppressUx":false});
            let mut status = "200 OK";
            let body=match (method,path) {
                ("GET",PHASE)=>{
                    phases += 1;
                    if slow && index == 7 && phases == 2 { json!("Lobby") } else { json!(phase) }
                },
                ("GET",ME) if slow && index == 11 && phases == 2 => json!({"puuid":"other"}),
                ("GET",ME)=>json!({"puuid":"demo6","gameName":"demo","tagLine":"00123"}),
                ("GET",REGION)=>json!({"region":"GZ100"}),
                ("GET",TOKEN)=>{

                    json!("")
                },
                ("GET",SEARCH) if index==0=>json!({"queueId":2400,"searchState":"Searching"}),
                ("GET",SEARCH)=>json!({"queueId":2400,"searchState":"Found","readyCheck":check}),
                ("GET",CHECK)=>{status="404 Not Found";Value::Null},
                ("POST",ACCEPT)=>{assert_eq!(index,1);posts+=1;Value::Null},
                ("GET",SELECT) if index == 3 && !slow && !verify => { status="503 Service Unavailable"; Value::Null },
                ("GET",FLOW) if index == 3 && slow => { status="503 Service Unavailable"; Value::Null },
                ("GET",SELECT) if verify && index == 3 && selections == 0 => {
                    selections += 1;
                    status = "408 Request Timeout";
                    Value::Null
                },
                ("GET","/lol-lobby-team-builder/champ-select/v1/subset-champion-list") => {
                    assert_eq!(index,5);
                    status="503 Service Unavailable";
                    Value::Null
                },
                ("GET",SELECT)=>{
                    selections += 1;
                    let mut allies=team(5);
                    if index==5 {
                        allies[1]["spell2Id"]=json!(32);
                        allies[1]["puuid"]=json!("");
                    }
                    if index == 5 { allies[1]["cellId"]=json!("6"); }
                    json!({"gameId":"","phase":if index==5 {json!("")} else {Value::Null},"queueId":"","myTeam":allies,"theirTeam":vec![json!({"championId":0});5],
                    "localPlayerCellId":6,"benchEnabled":true,"benchChampions":[{"championId":1},{"championId":14},{"championId":497},{"championId":950},{"championId":107},{"championId":201}],
                    "timer":{"phase":if index==5 {"PICK"}else{"FINALIZATION"}},"allowSubsetChampionPicks":index==5})},
                ("GET",FLOW)=>{
                    reads += 1;
                    if slow && matches!(index,7|9|10|11) && reads == 1 {
                        thread::sleep(SLOW_POLL);
                    }
                    if slow && index == 10 && reads == 2 { status = "408 Request Timeout"; }
                    json!({"phase":phase,"map":{"gameMode":if index==13 {"ARAM"}else{"KIWI"}},"queueId":if index==13 {450}else if index==14 {3240}else{2400},
                    "gameData":{"gameId":91,"isCustomGame":false,"teamOne":team(0),"teamTwo":team(5),
                    "playerChampionSelections":[{"championId":777,"puuid":"demo6"}]}})},
                ("PATCH",SPELLS)=>{
                    assert_eq!(index,2);
                    let n=header.lines().find_map(|s|s.to_ascii_lowercase().strip_prefix("content-length: ").map(|v|v.parse::<usize>().unwrap())).unwrap();
                    let mut buf=vec![0;n];
                    stream.read_exact(&mut buf)?;
                    assert_eq!(serde_json::from_slice::<Value>(&buf)?,json!({"spell1Id":4,"spell2Id":32}));
                    patches+=1;
                    Value::Null
                },
                _=>panic!("unexpected {method} {path}"),
            }.to_string();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )?;
        }
        if phase == "InProgress" {
            assert_eq!(phases, if slow { 2 } else { 1 });
            assert_eq!(reads, if slow && matches!(index, 9 | 10) { 2 } else { 1 });
            eprintln!("slow={slow} index={index} phases={phases} games={reads}");
        }
        if verify {
            let events: Vec<_> = worker.pending_events().collect();
            if index == 2 {
                assert!(events.iter().any(|e| matches!(e, BridgeEvent::Bench(v) if !v.is_empty())));
                assert!(worker.state.lock().unwrap().roster_view.is_some());
            }
            if index == 3 {
                assert_eq!(selections, 1);
                assert!(!events.iter().any(|e| matches!(e, BridgeEvent::Live(_) | BridgeEvent::Bench(_))));
                assert!(worker.state.lock().unwrap().roster_view.is_some());
                assert!(drafts.try_iter().next().is_none());
                return Ok(());
            }
        }
        if index == 13 {
            assert_eq!(worker.draft_issue().as_deref(), Some("当前模式（队列 450）非海克斯大乱斗"));
        } else if index != 3 && !phase.is_empty() {
            assert_eq!(worker.draft_issue(), None, "tick {index}");
        }
        let updates: Vec<_> = drafts.try_iter().collect();
        if phase.is_empty() || index == 3 {
            assert!(updates.is_empty(), "temporary read must not clear the listener");
        }
        let draft = updates.into_iter().last().flatten();
        let hero = worker
            .local_pick_key("demo6")
            .and_then(|m| worker.pick_lease("demo6", &m, 0))
            .map(|l| l.hero());
        eprintln!(
            "{index} {phase:?} accepted={posts} patches={patches} draft={:?} hero={hero:?}",
            draft.as_ref().map(|d| d.current)
        );
        observed.push((phase, draft, hero));
    }
    assert_eq!((posts, patches), (1, 1));
    for (index, (phase, draft, hero)) in observed.into_iter().enumerate() {
        if phase == "ChampSelect" && !matches!(index,3|13) {
            let d = draft.expect("missing draft");
            assert_eq!(d.side, Some(DraftSide::Red));
            assert_eq!(
                (d.game, d.team.len(), d.team[1], d.current, d.bench),
                (91, 5, (777, true), 777, vec![1, 14, 497, 950, 107, 201])
            );
        } else {
            assert!(draft.is_none());
        }
        assert_eq!(
            hero,
            ((phase == "InProgress" || index == 8) && !(slow && matches!(index, 7 | 8 | 11)))
                .then_some(777)
        );
    }
    Ok(())
}
