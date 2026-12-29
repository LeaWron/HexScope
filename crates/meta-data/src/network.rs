use super::{Client, DeserializeOwned, Duration, Result, Version};
use std::error::Error;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DataNetwork {
    #[default]
    System,
    Direct,
    Http(String),
}

type Config<T> = std::result::Result<T, String>;

fn proxy(raw: &str) -> Config<reqwest::Proxy> {
    let invalid = "HTTP 代理需填写主机名或 IP 和端口，不能包含凭据、路径、查询或片段";
    let authority = match raw.split_once("://") {
        Some((scheme, a)) if scheme.eq_ignore_ascii_case("http") => a,
        Some(_) => return Err(invalid.into()),
        None => raw,
    };
    let (host, port) = authority.rsplit_once(':').ok_or(invalid)?;
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
        || !port.bytes().all(|b| b.is_ascii_digit())
        || port.parse::<u16>().unwrap_or(0) == 0
    {
        return Err(invalid.into());
    }
    let url = reqwest::Url::parse(&format!("http://{authority}")).map_err(|_| invalid)?;
    if !host.starts_with("[")
        && host.trim_end_matches(".").split(".").any(|label| {
            label.is_empty() || label.len() > 63 || label.starts_with("-") || label.ends_with("-")
        })
    {
        return Err(invalid.into());
    }
    reqwest::Proxy::all(url).map_err(|_| invalid.into())
}

impl DataNetwork {
    pub fn validate(&self) -> Config<()> {
        if let Self::Http(a) = self {
            proxy(a)?;
        }
        Ok(())
    }
    pub fn client(&self, timeout: Duration) -> Config<Client> {
        let b = Client::builder()
            .user_agent("HexScope")
            .no_gzip()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(timeout);
        match self {
            Self::System => b,
            Self::Direct => b.no_proxy(),
            Self::Http(a) => b.no_proxy().proxy(proxy(a)?),
        }
        .build()
        .map_err(|_| "公开资料网络客户端初始化失败".into())
    }
    pub(crate) fn request_error(error: reqwest::Error) -> String {
        format!("{}，请检查网络或代理后重试", category(&error))
    }

    pub fn probe(&self) -> String {
        let c = match self.client(Duration::from_secs(15)) {
            Ok(c) => c,
            Err(e) => return e,
        };
        let kit = crate::kit_cache::probe(&c, crate::kit_cache::ORIGINS);
        let cd = version(&c, super::CD)
            .and_then(|build| {
                let items: Vec<super::Entry> = get(
                    &c,
                    &format!(
                        "{}/plugins/rcp-be-lol-game-data/global/zh_cn/v1/items.json",
                        super::CD
                    ),
                )?;
                if !items.iter().any(|i| i.id > 0 && !i.name.trim().is_empty()) {
                    return Err("CDragon items.json 装备为空".into());
                }
                Ok(format!("CDragon {build} · 装备正常"))
            })
            .unwrap_or_else(|e| e.to_string());
        format!("{kit}；{cd}")
    }
}

pub(super) fn version(c: &Client, base: &str) -> Result<String> {
    validate_version(get(c, &format!("{base}/content-metadata.json"))?)
}
fn validate_version(v: Version) -> Result<String> {
    let build = v.version.split('+').next().unwrap();
    if build.trim().is_empty() {
        return Err("CDragon content-metadata.json 校验：版本为空".into());
    }
    Ok(build.into())
}
fn category(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        return "超时";
    }
    let mut cause = e.source();
    while let Some(err) = cause {
        let msg = err.to_string().to_ascii_lowercase();
        if ["tls", "ssl", "certificate", "cert_", "schannel", "证书"]
            .iter()
            .any(|k| msg.contains(k))
        {
            return "TLS 握手或证书错误";
        }
        cause = err.source();
    }
    if e.is_connect() {
        "连接失败"
    } else if e.is_decode() || e.is_body() {
        "响应损坏或中断"
    } else {
        "请求失败"
    }
}

pub(super) fn get<T: DeserializeOwned>(c: &Client, url: &str) -> Result<T> {
    download(c, url, true)
}

// HTTP IMF-fixdate, UTC. Count leap days before the requested year.
fn http_date(raw: &str) -> Option<std::time::SystemTime> {
    let fields: Vec<_> = raw.split_ascii_whitespace().collect();
    let [weekday, day, month, year, time, "GMT"] = fields.as_slice() else {
        return None;
    };
    if !weekday.ends_with(',') || year.len() != 4 {
        return None;
    }
    let y = year.parse::<u32>().ok()?;
    if y < 1970 {
        return None;
    }
    let m = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|x| x == month)?;
    let leaps = |n: u32| n / 4 - n / 100 + n / 400;
    let months = [
        31,
        28 + leaps(y) - leaps(y - 1),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let d = day.parse::<u32>().ok()?;
    let clock: Vec<_> = time
        .split(':')
        .map(str::parse::<u32>)
        .collect::<std::result::Result<_, _>>()
        .ok()?;
    let [h, min, sec] = clock[..] else {
        return None;
    };
    if d == 0 || d > months[m] || h > 23 || min > 59 || sec > 59 {
        return None;
    }
    let days =
        (y - 1970) * 365 + leaps(y - 1) - leaps(1969) + months[..m].iter().sum::<u32>() + d - 1;
    Some(
        std::time::UNIX_EPOCH
            + Duration::from_secs(u64::from(days) * 86400 + u64::from(h * 3600 + min * 60 + sec)),
    )
}

fn retry_delay(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let mut values = headers.get_all(reqwest::header::RETRY_AFTER).iter();
    let raw = values.next()?.to_str().ok()?.trim();
    if values.next().is_some() {
        return None;
    }
    let delay = if raw.bytes().all(|b| b.is_ascii_digit()) {
        Duration::from_secs(raw.parse().ok()?)
    } else {
        http_date(raw)?
            .duration_since(std::time::SystemTime::now())
            .unwrap_or_default()
    };
    Some(delay.clamp(Duration::from_millis(500), Duration::from_secs(30)))
}

pub(super) fn optional_formula(c: &Client, url: &str) -> Result<Option<serde_json::Value>> {
    match get(c, url) {
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        other => other.map(Some),
    }
}

fn download<T: DeserializeOwned>(c: &Client, url: &str, retry: bool) -> Result<T> {
    let source = if url.starts_with("https://data.aramkit.com/") {
        "ARAMKit"
    } else {
        "CDragon"
    };
    let file = url
        .split(['?', '#'])
        .next()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap();
    let resource = format!("{source} {file}");
    use std::io::Read;
    let limit = 64_u64 * 1024 * 1024;
    let mut attempt = 0;
    let bytes = loop {
        let again = retry && attempt < 2;
        let backoff = Duration::from_millis(500 << attempt);
        attempt += 1;
        let response = match c.get(url).send() {
            Ok(r) => r,
            Err(e)
                if again
                    && (e.is_timeout() || e.is_connect() || e.is_request() || e.is_body())
                    && category(&e) != "TLS 握手或证书错误" =>
            {
                std::thread::sleep(backoff);
                continue;
            }
            Err(e) => return Err(format!("{resource} 请求：{}", category(&e)).into()),
        };
        let status = response.status().as_u16();
        if again && matches!(status, 408 | 429 | 500..=599) {
            let delay = retry_delay(response.headers())
                .unwrap_or_default()
                .max(backoff);
            drop(response);
            std::thread::sleep(delay);
            continue;
        }
        if !response.status().is_success() {
            let msg = format!("{resource} 下载：HTTP {status}");
            if matches!(status, 404 | 410) {
                return Err(std::io::Error::new(std::io::ErrorKind::NotFound, msg).into());
            }
            return Err(msg.into());
        }
        if response.content_length().is_some_and(|n| n > limit) {
            return Err(format!("{resource} 超出大小限制").into());
        }
        let mut bytes = Vec::new();
        if response.take(limit + 1).read_to_end(&mut bytes).is_err() {
            if again {
                std::thread::sleep(backoff);
                continue;
            }
            return Err(format!("{resource} 下载中断").into());
        }
        if bytes.len() as u64 > limit {
            return Err(format!("{resource} 超出大小限制").into());
        }
        break bytes;
    };
    serde_json::from_slice(&bytes).map_err(|e| {
        format!(
            "{resource} JSON 解码失败（数据损坏或格式不符，第 {} 行第 {} 列）",
            e.line(),
            e.column()
        )
        .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };
    #[test]
    fn addresses() {
        for a in [
            "localhost:80",
            "http://127.0.0.1:8080",
            "HTTP://proxy.example:8443",
            "[::1]:3128",
        ] {
            DataNetwork::Http(a.into()).validate().unwrap();
        }
        for a in [
            "",
            "http://",
            "localhost",
            "localhost:0",
            "localhost:65536",
            "http://user:secret@localhost:8080",
            "host:80/",
            "host:80?secret",
            "host:80#secret",
            "https://host:80",
            "socks5://host:80",
            "host%40secret:80",
            "bad host:80",
            "-host:80",
            "host:80\\secret",
        ] {
            assert!(
                !DataNetwork::Http(a.into())
                    .validate()
                    .unwrap_err()
                    .contains("secret")
            );
        }
    }
    fn server(status: u16, body: &'static str) -> (String, thread::JoinHandle<String>) {
        sequence(vec![status], body)
    }
    fn sequence(statuses: Vec<u16>, body: &'static str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        (
            addr,
            thread::spawn(move || {
                let mut requests = String::new();
                for status in statuses {
                    let (mut s, _) = listener.accept().unwrap();
                    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let mut lines = BufReader::new(&s).lines();
                    let line = lines.next().unwrap().unwrap();
                    for l in lines {
                        if l.unwrap().is_empty() {
                            break;
                        }
                    }
                    // Simulate a truncated response for the partial-content fixture.
                    let length = body.len() + usize::from(status == 206);
                    write!(s,"HTTP/1.1 {status} secret\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",length).unwrap();
                    requests.push_str(&line);
                }
                requests
            }),
        )
    }
    #[test]
    fn explicit_connect() {
        let (addr, t) = server(502, "secret");
        let c = DataNetwork::Http(addr)
            .client(Duration::from_secs(3))
            .unwrap();
        let e = get::<serde_json::Value>(&c, "https://127.0.0.1:12345/test.json?secret")
            .unwrap_err()
            .to_string();
        assert!(e.contains("test.json") && !e.contains("secret") && !e.contains("127."));
        assert!(t.join().unwrap().starts_with("CONNECT 127.0.0.1:12345 "));
    }
    #[test]
    fn direct_status_and_decode() {
        let c = DataNetwork::Direct.client(Duration::from_secs(3)).unwrap();
        for (status, expected) in [(200, "JSON 解码"), (403, "HTTP 403")] {
            let (addr, t) = server(status, "secret");
            let e = get::<serde_json::Value>(&c, &format!("http://{addr}/test.json?secret"))
                .unwrap_err()
                .to_string();
            assert!(e.contains(expected) && !e.contains("secret") && !e.contains(&addr));
            assert!(t.join().unwrap().starts_with("GET /test.json?secret "));
        }
    }

    #[test]
    fn sync_retry_limit() {
        let c = DataNetwork::Direct.client(Duration::from_secs(3)).unwrap();
        for (statuses, retry, expected) in [
            (vec![206, 200], true, Ok(true)),
            (vec![408, 200], true, Ok(true)),
            (vec![503, 200], true, Ok(true)),
            (vec![429, 200], true, Ok(true)),
            (vec![502, 504, 200], true, Ok(true)),
            (vec![503, 503, 503], true, Err(503)),
            (vec![404], true, Err(404)),
            (vec![503], false, Err(503)),
        ] {
            let count = statuses.len();
            let (addr, t) = sequence(statuses, "true");
            let result = download::<bool>(&c, &format!("http://{addr}/test.json"), retry);
            match expected {
                Ok(value) => assert_eq!(result.unwrap(), value),
                Err(status) => assert_eq!(
                    result.unwrap_err().to_string(),
                    format!("CDragon test.json 下载：HTTP {status}")
                ),
            }
            assert_eq!(t.join().unwrap(), "GET /test.json HTTP/1.1".repeat(count));
        }
    }
    #[test]
    fn missing_formula() {
        let c = DataNetwork::Direct.client(Duration::from_secs(3)).unwrap();
        let (addr, t) = sequence(vec![404, 200, 403], "{}");
        let fetch = |file| optional_formula(&c, &format!("http://{addr}/{file}.bin.json"));
        assert!(fetch("kiwi").unwrap().is_none());
        assert!(fetch("cherry").unwrap().unwrap().is_object());
        assert!(fetch("map30").is_err());
        t.join().unwrap();
    }
    #[test]
    fn retry_after_limits() {
        assert_eq!(
            http_date("Sun, 06 Nov 1994 08:49:37 GMT").unwrap(),
            std::time::UNIX_EPOCH + Duration::from_secs(784111777)
        );
        use reqwest::header::{HeaderMap, RETRY_AFTER};
        let mut headers = HeaderMap::new();
        for (raw, ms) in [
            ("0", Some(500)),
            ("1", Some(1000)),
            ("2", Some(2000)),
            ("60", Some(30000)),
            ("+1", None),
            ("invalid", None),
            ("Sun, 06 Nov 1994 08:49:37 GMT", Some(500)),
        ] {
            headers.insert(RETRY_AFTER, raw.parse().unwrap());
            assert_eq!(retry_delay(&headers), ms.map(Duration::from_millis));
        }
        headers.insert(RETRY_AFTER, "0".parse().unwrap());
        headers.append(RETRY_AFTER, "1".parse().unwrap());
        assert_eq!(retry_delay(&headers), None);
    }
}

#[test]
#[ignore = "public HTTPS"]
fn live_probe() {
    let report = DataNetwork::System.probe();
    println!("{report}");
    assert!(report.contains("ARAMKit") && report.contains("装备正常"));
}
