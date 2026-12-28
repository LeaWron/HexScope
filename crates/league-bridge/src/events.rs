// Events invalidate the snapshot. Decisions always use authenticated GETs.
use super::*;
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    sync::{Mutex, Weak, atomic::AtomicBool},
};
use tungstenite::{Message, client::IntoClientRequest};

type Commands = Weak<mpsc::Sender<(u64, Command)>>;

pub(super) struct Feed {
    socket: Arc<Mutex<Option<TcpStream>>>,
    reader: thread::JoinHandle<()>,
    pending: Arc<AtomicBool>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        if let Some(socket) = self.socket.lock().unwrap().take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

impl Feed {
    pub(super) fn acknowledge(&self) {
        self.pending.store(false, Ordering::Release);
    }

    pub(super) fn refresh(slot: &mut Option<Self>, cfg: &LcuConfig, tx: Commands) {
        if slot.as_ref().is_some_and(|f| !f.reader.is_finished()) {
            return;
        }
        let socket = Arc::new(Mutex::new(None));
        let pending = Arc::new(AtomicBool::new(false));
        let weak = Arc::downgrade(&socket);
        let flag = pending.clone();
        let cfg = cfg.clone();
        let reader = thread::spawn(move || {
            let _ = connect(cfg, weak, tx, flag);
        });
        *slot = Some(Self {
            socket,
            reader,
            pending,
        });
    }
}

fn connect(
    cfg: LcuConfig,
    socket: Weak<Mutex<Option<TcpStream>>>,
    tx: Commands,
    pending: Arc<AtomicBool>,
) -> Result<()> {
    let stream = TcpStream::connect(("127.0.0.1", cfg.port))?;
    if let Some(handle) = socket.upgrade() {
        *handle.lock().unwrap() = Some(stream.try_clone()?);
    } else {
        return Ok(());
    }
    stream.set_read_timeout(Some(super::LCU_TIMEOUT))?;
    stream.set_write_timeout(Some(super::LCU_TIMEOUT))?;
    let tls = native_tls::TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .danger_accept_invalid_hostnames(true)
        .build()?
        .connect("127.0.0.1", stream)?;
    let mut ws = handshake(&cfg, tls)?;
    ws.get_ref().get_ref().set_read_timeout(None)?;
    listen(&mut ws, tx, &pending)
}

fn handshake<S: Read + Write>(cfg: &LcuConfig, stream: S) -> Result<tungstenite::WebSocket<S>> {
    let mut req = format!("wss://127.0.0.1:{}/", cfg.port).into_client_request()?;
    let token = base64::engine::general_purpose::STANDARD.encode(format!("riot:{}", cfg.password));
    req.headers_mut()
        .insert("Authorization", format!("Basic {token}").parse()?);
    let (mut ws, _) = tungstenite::client(req, stream).map_err(|_| "LCU WebSocket 握手失败")?;
    ws.send(Message::text(r#"[5,"OnJsonApiEvent"]"#))?;
    Ok(ws)
}

fn listen<S: Read + Write>(
    ws: &mut tungstenite::WebSocket<S>,
    tx: Commands,
    pending: &AtomicBool,
) -> Result<()> {
    loop {
        let Message::Text(raw) = ws.read()? else {
            continue;
        };
        #[derive(serde::Deserialize)]
        struct Event<'a> {
            uri: &'a str,
        }
        let Ok((8, "OnJsonApiEvent", event)) = serde_json::from_str::<(u8, &str, Event)>(&raw)
        else {
            continue;
        };
        if matches!(
            event.uri.trim_end_matches('/'),
            "/lol-gameflow/v1/gameflow-phase"
                | "/lol-gameflow/v1/session"
                | "/lol-matchmaking/v1/ready-check"
                | "/lol-matchmaking/v1/search"
                | "/lol-champ-select/v1/current-champion"
                | "/lol-champ-select/v1/pickable-champion-ids"
                | "/lol-lobby-team-builder/champ-select/v1/subset-champion-list"
                | "/lol-champ-select/v1/session"
                | "/lol-summoner/v1/current-summoner"
                | "/lol-lobby/v2/lobby"
                | "/lol-honor-v2/v1/ballot"
        ) && !pending.swap(true, Ordering::AcqRel)
        {
            let Some(tx) = tx.upgrade() else {
                return Ok(());
            };
            tx.send((0, Command::RefreshLcu))
                .map_err(|_| "LCU 已关闭")?;
        }
    }
}

#[test]
fn subscription_loopback() -> Result<()> {
    use std::net::TcpListener;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let routes = [
        "/lol-matchmaking/v1/ready-check",
        "/lol-matchmaking/v1/search",
        "/lol-gameflow/v1/session",
        "/lol-champ-select/v1/current-champion",
        "/lol-champ-select/v1/session",
        "/lol-champ-select/v1/pickable-champion-ids",
        "/lol-lobby-team-builder/champ-select/v1/subset-champion-list",
        "/lol-honor-v2/v1/ballot/",
    ];
    let (ack, acknowledged) = mpsc::channel();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(LCU_TIMEOUT)).unwrap();
        let mut ws = tungstenite::accept_hdr(
            stream,
            |req: &tungstenite::handshake::server::Request, response| {
                assert_eq!(req.headers()["authorization"], "Basic cmlvdDpzeW50aGV0aWM=");
                Ok(response)
            },
        )
        .unwrap();
        assert_eq!(
            ws.read().unwrap().to_text().unwrap(),
            r#"[5,"OnJsonApiEvent"]"#
        );
        for uri in routes {
            ws.send(Message::text(
                serde_json::json!([8, "OnJsonApiEvent", {"uri":uri,"eventType":"Update","data":{}}])
                    .to_string(),
            )).unwrap();
            acknowledged.recv_timeout(LCU_TIMEOUT).unwrap();
        }
        for uri in [
            "/lol-chat/v1/me",
            "/lol-champ-select/v1/session",
            "/lol-gameflow/v1/session",
        ] {
            ws.send(Message::text(
                serde_json::json!([8,"OnJsonApiEvent",{"uri":uri,"eventType":"Update"}])
                    .to_string(),
            ))
            .unwrap();
        }
        ws.close(None).unwrap();
    });
    let cfg = config(&port.to_string(), "synthetic", "GZ100").unwrap();
    let stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(LCU_TIMEOUT))?;
    let mut ws = handshake(&cfg, stream)?;
    let (tx, rx) = CommandSender::channel();
    let pending = AtomicBool::new(false);
    thread::scope(|scope| {
        let commands = Arc::downgrade(&tx.tx);
        let reader = scope.spawn(|| {
            let _ = listen(&mut ws, commands, &pending);
        });
        for uri in routes {
            assert!(
                matches!(rx.recv_timeout(LCU_TIMEOUT), Ok((_, Command::RefreshLcu))),
                "{uri}"
            );
            pending.store(false, Ordering::Release);
            ack.send(()).unwrap();
        }
        reader.join().unwrap();
    });
    server.join().unwrap();
    assert!(matches!(rx.try_recv(), Ok((_, Command::RefreshLcu))));
    assert!(rx.try_recv().is_err());
    Ok(())
}
