use super::*;

pub(super) type Lane = Arc<std::sync::Mutex<Direct>>;
pub(super) type Binding = (LcuClient, i64, i64, Vec<i64>);

pub(super) fn from_draft(client: &LcuClient, draft: &Draft) -> Binding {
    let targets = draft.bench.iter().chain(&draft.cards).copied().collect();
    (client.clone(), draft.game, draft.current, targets)
}

fn eligible(action: DraftAction, targets: &[i64]) -> bool {
    match action {
        DraftAction::Swap(id) => id > 0 && targets.contains(&id),
        DraftAction::Spells(_) => true,
    }
}

#[derive(Default)]
pub(super) struct Direct {
    observed: Option<std::time::Instant>,
    binding: Option<Binding>,
    pending: Vec<(DraftAction, Arc<()>)>,
}

fn same_connection(a: &LcuClient, b: &LcuClient) -> bool {
    Arc::ptr_eq(&a.active, &b.active)
        && a.c.port == b.c.port
        && a.c.password == b.c.password
        && a.c.platform_id == b.c.platform_id
}

impl Direct {
    pub(super) fn bind(&mut self, next: Option<Binding>) {
        // Invalidate even if a later observation restores the same game and hero.
        if !matches!((&self.binding, &next), (Some((a,g,h,_)), Some((b,i,j,_)))
            if (g,h) == (i,j) && same_connection(a,b))
        {
            self.pending.clear();
        } else if let Some((_, _, _, targets)) = &next {
            self.pending.retain(|(action, _)| eligible(*action, targets));
        }
        self.observed = next.as_ref().map(|_| std::time::Instant::now());
        self.binding = next;
    }
}

pub(super) fn check_write(response: reqwest::blocking::Response) -> Result<()> {
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body = response.text().unwrap_or_default();
    let json = serde_json::from_str::<Value>(&body).unwrap_or_default();
    let message = json["message"].as_str().unwrap_or(&body);
    Err(format!("{status} {message}").into())
}

impl CommandSender {
    pub fn send_direct(&self, cmd: Command, wake: impl FnOnce() + Send + 'static) {
        self.dispatch(cmd, wake, || {});
    }

    fn dispatch(
        &self,
        cmd: Command,
        wake: impl FnOnce() + Send + 'static,
        before_send: impl FnOnce() + Send + 'static,
    ) {
        let Command::DraftAction(game, hero, action, reply) = cmd else {
            return;
        };
        let finish = move |result| {
            let _ = reply.send(result);
            wake();
        };
        let lane = self.direct.clone();
        let mut state = lane.lock().unwrap();
        let Some((client, g, h, targets)) = &state.binding else {
            drop(state);
            return finish(DraftResult::Stale);
        };
        if (game, hero) != (*g, *h) || !eligible(action, targets)
            || state.pending.iter().any(|(a, _)| *a == action) {
            drop(state);
            return finish(DraftResult::Stale);
        }
        let client = client.clone();
        let ticket = Arc::new(());
        state
            .pending
            .retain(|(a, _)| std::mem::discriminant(a) != std::mem::discriminant(&action));
        state.pending.push((action, ticket.clone()));
        drop(state);
        thread::spawn(move || {
            before_send();
            let mut state = lane.lock().unwrap();
            let pending = state
                .pending
                .iter()
                .position(|(_, t)| Arc::ptr_eq(t, &ticket));
            let current = state.binding.as_ref().is_some_and(|(bound, g, h, targets)| {
                state.observed.is_some_and(|at| at.elapsed() < BENCH_TTL)
                    && (*g, *h) == (game, hero)
                    && eligible(action, targets)
                    && same_connection(&client, bound)
                    && client.active.load(Ordering::Acquire)
            });
            if let Some(index) = pending {
                state.pending.swap_remove(index);
            }
            drop(state);
            if !current || pending.is_none() {
                return finish(DraftResult::Stale);
            }
            let result = match action {
                DraftAction::Swap(id) if id > 0 => client
                    .raw_request(
                        &format!("/lol-champ-select/v1/session/bench/swap/{id}"),
                        true,
                    )
                    .and_then(check_write),
                DraftAction::Spells([a, b]) if a > 0 && b > 0 && a != b => client.write(
                    "/lol-champ-select/v1/session/my-selection",
                    reqwest::Method::PATCH,
                    serde_json::json!({"spell1Id":a,"spell2Id":b}),
                ),
                _ => Err("选人参数无效".into()),
            };
            finish(match result {
                Ok(()) => DraftResult::Success,
                Err(e) => DraftResult::Failed(
                    if e.downcast_ref::<reqwest::Error>()
                        .is_some_and(|e| e.is_timeout())
                    {
                        "请求超时，请重试".into()
                    } else {
                        e.to_string()
                    },
                ),
            });
        });
    }
}

#[cfg(all(test, not(windows)))]
#[test]
fn single_write_wakes_without_polling_and_retains_binding() -> Result<()> {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let (commands, poll) = CommandSender::channel();
    let client = LcuClient::new(LcuConfig {
        riot_client: None,
        port: listener.local_addr()?.port(),
        password: "synthetic".into(),
        platform_id: "HN1".into(),
    })?;
    commands.direct.lock().unwrap().bind(Some((client.clone(), 91, 77, vec![22, 33])));
    for status in [200, 400, 404, 500, 200] {
        let (tx, rx) = mpsc::channel();
        let (wake, notified) = mpsc::channel();
        let action = if status == 404 {
            DraftAction::Spells([4, 32])
        } else {
            DraftAction::Swap(22)
        };
        let lane = commands.direct.clone();
        let bound = client.clone();
        commands.dispatch(Command::DraftAction(91, 77, action, tx), move || {
            wake.send(()).unwrap()
        }, move || lane.lock().unwrap().bind(Some((bound, 91, 77, vec![22]))));
        let (mut socket, _) = listener.accept()?;
        let mut buf = [0; 4096];
        let n = socket.read(&mut buf)?;
        let expected = if status == 404 {
            "PATCH /lol-champ-select/v1/session/my-selection "
        } else {
            "POST /lol-champ-select/v1/session/bench/swap/22 "
        };
        assert!(String::from_utf8_lossy(&buf[..n]).starts_with(expected));
        let body = r#"{"message":"locked"}"#;
        write!(
            socket,
            "HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
        notified.recv_timeout(Duration::from_secs(2))?;
        let result = rx.try_recv()?;
        if status == 200 {
            assert_eq!(result, DraftResult::Success);
        } else {
            assert!(
                matches!(result,DraftResult::Failed(ref e) if e.contains("locked") && e.contains(&status.to_string()))
            );
        }
        assert!(poll.try_recv().is_err());
        assert!(commands.direct.lock().unwrap().binding.is_some());
    }
    Ok(())
}

#[cfg(all(test, not(windows)))]
#[test]
fn stale_dispatch_never_reaches_the_socket() -> Result<()> {
    use std::io::{Read, Write};
    use std::sync::Barrier;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let (commands, _) = CommandSender::channel();
    let client = LcuClient::new(LcuConfig {
        riot_client: None,
        port: listener.local_addr()?.port(),
        password: "synthetic".into(),
        platform_id: "HN1".into(),
    })?;
    for change in 0..8 {
        commands
            .direct
            .lock()
            .unwrap()
            .bind(Some((client.clone(), 91, 77, vec![22, 33])));
        let barrier = Arc::new(Barrier::new(2));
        let gate = barrier.clone();
        let (tx, rx) = mpsc::channel();
        commands.dispatch(
            Command::DraftAction(91, 77, DraftAction::Swap(22), tx),
            || {},
            move || {
                gate.wait();
            },
        );
        match change {
            0 => commands
                .direct
                .lock()
                .unwrap()
                .bind(Some((client.clone(), 92, 77, vec![22, 33]))),
            1 => commands
                .direct
                .lock()
                .unwrap()
                .bind(Some((client.clone(), 91, 78, vec![22, 33]))),
            2 => {
                let mut state = commands.direct.lock().unwrap();
                state.bind(None);
                state.bind(Some((client.clone(), 91, 77, vec![22, 33])));
            }
            6 | 7 => {
                let mut state = commands.direct.lock().unwrap();
                state.bind(Some((client.clone(), 91, 77, vec![33])));
                if change == 7 {
                    state.bind(Some((client.clone(), 91, 77, vec![22, 33])));
                }
            }
            5 => commands.direct.lock().unwrap().observed = Some(std::time::Instant::now() - BENCH_TTL),
            3 => commands.direct.lock().unwrap().bind(Some((
                LcuClient::new(client.c.clone())?,
                91,
                77,
                vec![22],
            ))),
            _ => {
                let (new_tx, new_rx) = mpsc::channel();
                commands.send_direct(
                    Command::DraftAction(91, 77, DraftAction::Swap(33), new_tx),
                    || {},
                );
                listener.set_nonblocking(false)?;
                let (mut socket, _) = listener.accept()?;
                listener.set_nonblocking(true)?;
                let mut buf = [0; 2048];
                let n = socket.read(&mut buf)?;
                assert!(String::from_utf8_lossy(&buf[..n]).contains("/bench/swap/33 "));
                socket.write_all(
                    b"HTTP/1.1 409 Conflict\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )?;
                assert!(matches!(
                    new_rx.recv_timeout(Duration::from_secs(2))?,
                    DraftResult::Failed(e) if e.contains("409")
                ));
            }
        }
        barrier.wait();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2))?, DraftResult::Stale);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    Ok(())
}

#[cfg(test)]
impl Direct {
    pub(super) fn queue_test_ticket(&mut self) -> std::sync::Weak<()> {
        let ticket = Arc::new(());
        let weak = Arc::downgrade(&ticket);
        self.pending.push((DraftAction::Swap(22), ticket));
        weak
    }
}
