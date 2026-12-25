use super::*;
use std::{
    cell::Cell,
    fs,
    io::{Read, Write},
    net::TcpListener,
};

const PHASE: &str = "/lol-gameflow/v1/gameflow-phase";
const ME: &str = "/lol-summoner/v1/current-summoner";
const REGION: &str = "/riotclient/region-locale";
const TOKEN: &str = "/lol-league-session/v1/league-session-token";
thread_local! { static PORT: Cell<Option<u16>> = const { Cell::new(None) }; }

pub(super) fn active() -> bool {
    PORT.get().is_some()
}

pub(super) fn endpoint(port: u16, post: bool, path: &str) -> String {
    let bound = PORT.get().expect("unbound test request");
    assert_eq!(port, bound);
    assert!(!post && matches!(path, PHASE | ME | REGION | TOKEN));
    format!("http://127.0.0.1:{bound}{path}")
}

pub(super) struct Driver {
    port: u16,
    done: mpsc::Sender<Duration>,
    next: mpsc::Receiver<()>,
}
impl Driver {
    pub(super) fn install(&self, cfg: &AutomationConfig) {
        assert_eq!(cfg.enabled(), 0);
        assert!(*cfg == AutomationConfig::default());
        PORT.set(Some(self.port));
    }
    pub(super) fn advance(&self, wait: Duration) -> bool {
        self.done.send(wait).is_ok() && self.next.recv().is_ok()
    }
}

#[derive(Clone, Copy)]
enum Identity {
    New,
    Same,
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
                    assert!(header.starts_with(format!("GET {path} HTTP/1.1\r\n").as_bytes()));
                    stream
                        .set_write_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    let status = if stage == Stage::Refused {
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
            if !matches!(identity, Same) {
                assert!(matches!(events.next(),Some(BridgeEvent::Account(a)) if a==id));
            }
            assert!(
                matches!(events.next(),Some(BridgeEvent::Connected(r,n)) if r=="LAB" && n==format!("{id}#00123"))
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
    ready("A", Same);
    let restored = epoch();
    assert_eq!(step(Stage::Identity, &[lobby, (ME, "{}")], None), fast);
    assert!(current_command(restored, epoch(), Command::Swap(1)).is_none());
    assert_eq!(step(Stage::Phase, &[(PHASE, r#"" ""#)], None), normal);
    ready("A", Same);
    assert_eq!(step(Stage::Phase, &[(PHASE, r#"" ""#)], None), normal);
    assert!(current_command(old, epoch(), Command::Swap(1)).is_none());
    ready("B", New);
    assert_eq!(step(Stage::Identity, &[lobby, (ME, "{}")], None), normal);
    worker.set_client_dir(Some(lab.root.clone()));
    ready("B", Reset);
    assert_eq!(step(Stage::Identity, &[lobby, (ME, "{}")], None), fast);
    assert!(current_command(old, epoch(), Command::Swap(1)).is_none());
    Ok(())
}
