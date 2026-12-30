// Pushed data is for display only. Writes still require authenticated reads.
use super::*;
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    sync::{Mutex, Weak},
};
use tungstenite::{Message, client::IntoClientRequest};

type Commands = Weak<mpsc::Sender<(u64, Command)>>;

#[derive(Default)]
pub(super) struct Updates {
    queued: bool,
    binding: Option<(DraftContext, DraftListener)>,
    other: bool,
    session: Option<Value>,
    phase: Option<Value>,
    flow: Option<Value>,
}
impl Updates {
    fn put(&mut self, uri: &str, data: Value) -> bool {
        match uri {
            "/lol-champ-select/v1/session" => self.session = Some(data),
            "/lol-gameflow/v1/gameflow-phase" => self.phase = Some(data),
            "/lol-gameflow/v1/session" => self.flow = Some(data),
            "/lol-champ-select/v1/current-champion"
            | "/lol-champ-select/v1/pickable-champion-ids" => (),
            _ => self.other = true,
        }
        if self.other
            || self.phase.as_ref().is_some_and(|v| v != "ChampSelect")
            || self
                .flow
                .as_ref()
                .is_some_and(|v| !draft_phase(v))
            || self.session.as_ref().is_some_and(Value::is_null)
        {
            self.binding = None;
        }
        if uri == "/lol-champ-select/v1/session"
            && let Some((ctx, cb)) = &self.binding
            && let Some(data) = self.preview(ctx)
        {
            cb(Some(data));
        }
        !std::mem::replace(&mut self.queued, true)
    }

    pub(super) fn preview(&self, context: &DraftContext) -> Option<Draft> {
        let s = self.session.as_ref()?;
        if self.other
            || self.phase.as_ref().is_some_and(|p| p != "ChampSelect")
            || !draft_phase(s)
            || context.owner.is_empty()
            || !s["myTeam"]
                .as_array()?
                .iter()
                .any(|p| p["puuid"] == context.owner)
        {
            return None;
        }
        let flow = self.flow.as_ref().unwrap_or(&context.flow);
        let game = automation::game_id(s, flow).unwrap_or_default();
        if game > 0 && context.game > 0 && game != context.game {
            return None;
        }
        let mut d = verified_draft(Some(flow.clone()), s, &context.owner, |path| {
            context.extra.get(path).cloned()
        })?;
        if d.game == 0 {
            d.game = context.game;
        }
        Some(d)
    }
}

pub(super) struct Feed {
    socket: Arc<Mutex<Option<TcpStream>>>,
    reader: thread::JoinHandle<()>,
    pending: Arc<Mutex<Updates>>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.pending.lock().unwrap().binding = None;
        if let Some(socket) = self.socket.lock().unwrap().take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

impl Feed {
    pub(super) fn take(&self) -> Updates {
        let mut pending = self.pending.lock().unwrap();
        let binding = pending.binding.take();
        std::mem::replace(
            &mut *pending,
            Updates {
                binding,
                ..Default::default()
            },
        )
    }

    pub(super) fn clear(&self) {
        self.pending.lock().unwrap().binding = None;
    }

    pub(super) fn bind(&self, context: DraftContext, cb: DraftListener, data: Draft) {
        let mut pending = self.pending.lock().unwrap();
        // A push during HTTP validation supersedes the older GET snapshot.
        cb(Some(pending.preview(&context).unwrap_or(data)));
        if !pending.other
            && pending.phase.as_ref().is_none_or(|p| p == "ChampSelect")
            && pending
                .flow
                .as_ref()
                .is_none_or(|f| draft_phase(f))
        {
            pending.binding = Some((context, cb));
        }
    }

    pub(super) fn refresh(slot: &mut Option<Self>, cfg: &LcuConfig, tx: Commands) {
        if slot.as_ref().is_some_and(|f| !f.reader.is_finished()) {
            return;
        }
        let socket = Arc::new(Mutex::new(None));
        let pending = Arc::new(Mutex::new(Updates::default()));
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
    pending: Arc<Mutex<Updates>>,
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
    pending: &Mutex<Updates>,
) -> Result<()> {
    loop {
        let Message::Text(raw) = ws.read()? else {
            continue;
        };
        #[derive(serde::Deserialize)]
        struct Event<'a> {
            uri: &'a str,
            #[serde(borrow, default)]
            data: Option<&'a serde_json::value::RawValue>,
            #[serde(rename = "eventType", default)]
            kind: &'a str,
        }
        let Ok((8, "OnJsonApiEvent", event)) = serde_json::from_str::<(u8, &str, Event)>(&raw)
        else {
            continue;
        };
        let uri = event.uri.trim_end_matches('/');
        if !matches!(
            uri,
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
        ) {
            continue;
        }
        let data = if event.kind != "Delete"
            && matches!(
                uri,
                "/lol-champ-select/v1/session"
                    | "/lol-gameflow/v1/gameflow-phase"
                    | "/lol-gameflow/v1/session"
            ) {
            event
                .data
                .and_then(|data| serde_json::from_str(data.get()).ok())
                .unwrap_or_default()
        } else {
            Value::Null
        };
        if pending.lock().unwrap().put(uri, data) {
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
    let pending = Mutex::new(Updates::default());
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
            *pending.lock().unwrap() = Updates::default();
            ack.send(()).unwrap();
        }
        reader.join().unwrap();
    });
    server.join().unwrap();
    assert!(matches!(rx.try_recv(), Ok((_, Command::RefreshLcu))));
    assert!(rx.try_recv().is_err());
    Ok(())
}

#[test]
fn newest_swap_is_bound_to_account_and_game() {
    use serde_json::json;
    let ctx = DraftContext {
        owner: "me".into(),
        game: 91,
        flow: json!({"phase":"ChampSelect","gameId":91,"queueId":2400}),
        ..Default::default()
    };
    let mut updates = Updates::default();
    let (tx, rx) = mpsc::channel();
    updates.binding = Some((ctx.clone(), Arc::new(move |d| tx.send(d.unwrap()).unwrap())));
    for hero in [1, 2] {
        assert_eq!(updates.put("/lol-champ-select/v1/session", json!({
            "gameId":91,"localPlayerCellId":"0","phase":if hero==1 {Value::Null}else{json!("")},"allowSubsetChampionPicks":false,
            "myTeam":[{"cellId":0,"puuid":"me","championId":7},{"cellId":1,"championId":hero}]
        })), hero == 1);
    }
    assert_eq!(
        rx.try_iter().map(|d| d.team[1].0).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(updates.preview(&ctx).unwrap().team[1], (2, false));
    for phase in [Value::Null, json!(""), json!(1), json!([]), json!({}), json!("EndOfGame"), json!("ChampSelect")] {
        updates.phase = Some(phase.clone());
        assert_eq!(updates.preview(&ctx).is_some(), phase == "ChampSelect");
    }
    updates.phase = None;
    updates.flow = Some(json!({"gameData":{"gameId":92,"queue":{"id":2400}}}));
    assert_eq!(updates.preview(&ctx).unwrap().game, 91);
    updates.session.as_mut().unwrap()["gameId"] = json!(0);
    assert_eq!(updates.preview(&DraftContext { game: 0, ..ctx.clone() }).unwrap().game, 92);
    updates.flow = None;
    assert_eq!(updates.preview(&ctx).unwrap().game, 91);
    let zero = DraftContext { game: 0, flow: json!({"gameId":0,"queueId":2400}), ..ctx.clone() };
    assert_eq!(updates.preview(&zero).unwrap().game, 0);
    updates.put(
        "/lol-gameflow/v1/session",
        json!({"gameId":92,"phase":"ChampSelect","queueId":2400}),
    );
    assert!(updates.preview(&ctx).is_none());
    updates.put("/lol-gameflow/v1/session", ctx.flow.clone());
    updates.put("/lol-gameflow/v1/gameflow-phase", json!("InProgress"));
    assert!(updates.preview(&ctx).is_none());
}

#[test]
fn pushed_hero_survives_late_http_bind() -> Result<()> {
    use serde_json::json;
    let feed = Feed {
        socket: Default::default(),
        pending: Default::default(),
        reader: thread::spawn(|| {}),
    };
    let ctx = DraftContext {
        owner: "me".into(),
        game: 91,
        flow: json!({"gameId":91,"queueId":2400}),
        ..Default::default()
    };
    let session = |hero| json!({
        "gameId":91,"localPlayerCellId":0,"allowSubsetChampionPicks":false,
        "benchChampions":[{"championId":22}],
        "myTeam":[{"cellId":0,"puuid":"me","championId":hero}]
    });
    let old = verified_draft(Some(ctx.flow.clone()), &session(7), "me", |_| panic!()).unwrap();
    let client = LcuClient::new(config("123", "mock", "HN1").unwrap())?;
    let lane = direct::Lane::default();
    let target = lane.clone();
    let cb: DraftListener = Arc::new(move |value| {
        target.lock().unwrap().bind(value.as_ref().map(|d| direct::from_draft(&client, d)));
    });
    feed.bind(ctx.clone(), cb.clone(), old.clone());
    let push = |hero| feed.pending.lock().unwrap().put("/lol-champ-select/v1/session", session(hero));
    push(8);
    let ticket = lane.lock().unwrap().queue_test_ticket();
    feed.bind(ctx, cb, old);
    assert!(ticket.upgrade().is_some());
    push(9);
    assert!(ticket.upgrade().is_none());
    Ok(())
}
