use super::*;

pub(super) fn retry<T>(mut read: impl FnMut() -> Result<T>) -> Result<T> {
    for ms in [70, 140] {
        match read() {
            Err(e) if transient(e.as_ref()) => thread::sleep(Duration::from_millis(ms)),
            result => return result,
        }
    }
    read()
}

fn transient(e: &(dyn std::error::Error + 'static)) -> bool {
    e.downcast_ref::<reqwest::Error>().is_some_and(|e| {
        !e.is_decode() && (e.is_timeout() || e.is_connect() || e.is_body()
            || e.status().is_some_and(|s| s.is_server_error()))
    })
}

pub(super) fn first<T>(
    prefer: bool,
    regional: impl FnMut() -> Result<T>,
    local: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let fallback = |e: &(dyn std::error::Error + 'static)| {
        history::denial(e).is_none()
            && !e.is::<history::RetryAt>()
            && !e
                .downcast_ref::<reqwest::Error>()
                .is_some_and(|e| e.status().is_some_and(|s| s.as_u16() == 429))
    };
    if prefer {
        match retry(regional) {
            Err(e) if fallback(e.as_ref()) => local(),
            value => value,
        }
    } else {
        match local() {
            Err(e) if fallback(e.as_ref()) => retry(regional),
            value => value,
        }
    }
}

#[test]
fn source_priority_and_retry() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    let sgp = || -> Result<i32> {
        calls.set(calls.get() + 1);
        Err("missing route".into())
    };
    assert_eq!(first(false, sgp, || Ok(1)).unwrap(), 1);
    assert_eq!(calls.get(), 0);
    assert_eq!(first(true, sgp, || Ok(2)).unwrap(), 2);
    assert_eq!(calls.get(), 1);
    assert_eq!(first(true, || Ok(3), || panic!()).unwrap(), 3);
}

#[test]
fn server_failure_retries_then_falls_back() -> Result<()> {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/", listener.local_addr()?);
    let server = thread::spawn(move || {
        for _ in 0..3 {
            let (mut socket, _) = listener.accept().unwrap();
            socket.read(&mut [0; 1024]).unwrap();
            socket
                .write_all(b"HTTP/1.1 500 Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
        }
    });
    let http = Client::builder().no_proxy().build()?;
    assert_eq!(
        first(
            true,
            || {
                http.get(&url).send()?.error_for_status()?;
                Ok(0)
            },
            || Ok(1)
        )?,
        1
    );
    server.join().unwrap();
    Ok(())
}

#[test]
fn current_queue_tag_and_all_modes() -> Result<()> {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let old = SUMMARY_PORT.replace(listener.local_addr()?.port());
    let server = thread::spawn(move || {
        for tag in ["&tag=q_2400", "", "", ""] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut data = [0; 2048];
            let n = stream.read(&mut data).unwrap();
            assert!(
                String::from_utf8_lossy(&data[..n])
                    .contains(&format!("/SUMMARY?startIndex=0&count=10{tag} "))
            );
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\n{\"games\":[]}").unwrap();
        }
    });
    let client = SgpClient::new(SessionCache {
        puuid: "me".into(),
        platform_id: "HN1".into(),
        sgp_token: "synthetic".into(),
        expires_at: now() + 60000,
        ..Default::default()
    })?;
    for q in [Some(2400), None, Some(0), Some(-1)] {
        client.fetch_tagged("peer", 0, 10, q)?;
    }
    SUMMARY_PORT.set(old);
    server.join().unwrap();
    Ok(())
}

#[cfg(all(test, not(windows)))]
#[test]
fn live_local_list_and_full_detail() -> Result<()> {
    use serde_json::json;
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let c = LcuClient::new(LcuConfig {
        riot_client: None,
        port: listener.local_addr()?.port(),
        password: "synthetic".into(),
        platform_id: "HN1".into(),
    })?;
    let server = thread::spawn(move || {
        let mut game = json!({"gameId":19,"queueId":2400,"gameCreation":10000,"gameDuration":900,
            "participantIdentities":[{"participantId":1,"player":{"puuid":"owner","gameName":"Owner"}}],
            "participants":[{"participantId":1,"championId":33,"teamId":100,"stats":{"win":true}}]});
        let list = json!({"games":{"games":[game.clone()]}});
        game["participantIdentities"]
            .as_array_mut()
            .unwrap()
            .push(json!({"participantId":2,"player":{"puuid":"ally","gameName":"Ally"}}));
        game["participants"]
            .as_array_mut()
            .unwrap()
            .push(json!({"participantId":2,"championId":34,"teamId":100,"stats":{"win":true}}));
        for (path, body) in [
            ("/products/lol/owner/matches?begIndex=0&endIndex=19", list),
            ("/games/19", game),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buf = [0; 2048];
            let n = socket.read(&mut buf).unwrap();
            assert!(String::from_utf8_lossy(&buf[..n]).contains(path));
            let body = body.to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let (page, end) = first(
        true,
        || Err("missing route".into()),
        || player_search::local_page(&c, "owner", "HN1", 0, 20),
    )?;
    assert!(end);
    assert_eq!(page.len(), 1);
    let m = parse_sgp_match_json("HN1", page[0].get().as_bytes())?;
    assert_eq!(m.participants.len(), 2);
    server.join().unwrap();
    Ok(())
}

#[test]
fn stalled_response_falls_back_after_transient_retries() -> Result<()> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/", listener.local_addr()?);
    let http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(100))
        .build()?;
    let mut attempts = 0;
    // The listener queues the TCP connection but never sends headers.
    let value = first(
        true,
        || {
            attempts += 1;
            http.get(&url)
                .send()
                .inspect_err(|e| assert!(e.is_timeout()))?;
            Ok("sgp")
        },
        || Ok("lcu"),
    )?;
    assert_eq!((value, attempts), ("lcu", 3));
    Ok(())
}

#[test]
fn decode_falls_back_once_and_denials_never_fall_back() -> Result<()> {
    use std::io::{Read, Write};
    for status in [200,401,403,404,429] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/", listener.local_addr()?);
        let server = thread::spawn(move || {
            let (mut socket,_) = listener.accept().unwrap();
            let mut buf = [0;2048];
            assert!(socket.read(&mut buf).unwrap() > 0);
            write!(socket,"HTTP/1.1 {status} Test\r\nContent-Length: 1\r\nConnection: close\r\n\r\n!").unwrap();
        });
        let mut attempts = 0;
        let result = first(true, || {
            attempts += 1;
            Ok(Client::builder().no_proxy().build()?.get(&url).send()?.error_for_status()?.json::<Value>()?)
        }, || Ok(Value::Null));
        server.join().unwrap();
        assert_eq!(attempts,1);
        assert_eq!(result.is_ok(),matches!(status,200 | 404));
    }
    Ok(())
}
