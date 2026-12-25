use super::{AH, Client, DeserializeOwned, Duration, Latest, Result, Version};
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
    pub fn probe(&self) -> String {
        let c = match self.client(Duration::from_secs(15)) {
            Ok(c) => c,
            Err(e) => return e,
        };
        let ah = latest(&c)
            .and_then(|v| {
                let base = format!("{AH}/{}", v.path);
                let heroes = super::heroes(&v, &c, &base)?;
                super::core_builds(&v, &c, &base)?;
                Ok(format!(
                    "AramHex {} · {} 位英雄，构筑正常",
                    v.patch,
                    heroes.len()
                ))
            })
            .unwrap_or_else(|e| e.to_string());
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
        format!("{ah}；{cd}")
    }
}

pub(super) fn latest(c: &Client) -> Result<Latest> {
    validate_latest(get(c, &format!("{AH}/latest.json"))?)
}
fn validate_latest(v: Latest) -> Result<Latest> {
    if !valid_patch(&v.patch) || v.path != format!("patches/{}/normal", v.patch) {
        return Err("AramHex latest.json 校验：版本或目录无效".into());
    }
    Ok(v)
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

fn retry_delay(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let mut values = headers.get_all(reqwest::header::RETRY_AFTER).iter();
    let Some(value) = values.next() else {
        return Some(Duration::from_millis(500));
    };
    // Only accept a single delta-seconds value within the one-second budget.
    let raw = value.to_str().ok()?;
    if values.next().is_some() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match raw.parse::<u64>().ok()? {
        0 => Some(Duration::from_millis(500)),
        1 => Some(Duration::from_secs(1)),
        _ => None,
    }
}

fn download<T: DeserializeOwned>(c: &Client, url: &str, retry: bool) -> Result<T> {
    fetch(url, retry, None, |request| c.execute(request), c)
}

impl Latest {
    pub(super) fn get<T: DeserializeOwned>(&self, c: &Client, url: &str) -> Result<T> {
        let prefix = format!("{AH}/{}/", self.path);
        let file = url.strip_prefix(&prefix).ok_or("AramHex 路径无效")?;
        fetch(
            url,
            true,
            self.files.get(file),
            |request| c.execute(request),
            c,
        )
    }
}

fn valid_patch(p: &str) -> bool {
    p.split_once('.').is_some_and(|(a, b)| {
        [a, b]
            .iter()
            .all(|v| (1..=3).contains(&v.len()) && v.bytes().all(|x| x.is_ascii_digit()))
    })
}

fn contents(url: &str) -> Option<String> {
    let path = url.strip_prefix(AH)?.strip_prefix('/')?;
    let parts = path.split('/').collect::<Vec<_>>();
    match parts.as_slice() {
        ["latest.json"] => {}
        [
            "patches",
            p,
            "normal",
            "heroes.json"
            | "hero_spells.json"
            | "hero_augments.json"
            | "augments.json"
            | "meta.json"
            | "equipment_heroes.json"
            | "equipment_recommendation_heroes.json"
            | "core_builds.json"
            | "hero_item_recommendations.json"
            | "hero_item_holdings.json"
            | "hero_augment_items.json"
            | "item_metadata.json",
        ] if valid_patch(p) => {}
        [
            "patches",
            p,
            "normal",
            "bands",
            "casual" | "mid" | "high",
            "heroes.json" | "hero_spells.json" | "hero_augments.json",
        ] if valid_patch(p) => {}
        _ => return None,
    }
    Some(format!(
        "https://api.github.com/repos/czgreat/aramhex-data/contents/{path}?ref=main"
    ))
}

use std::sync::atomic::{AtomicU64, Ordering};
static PAUSED_UNTIL: AtomicU64 = AtomicU64::new(0);
fn now() -> u64 {
    super::SystemTime::now()
        .duration_since(super::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn observe_limit(status: u16, h: &reqwest::header::HeaderMap, paused: &AtomicU64) {
    let number = |key: &str| h.get(key)?.to_str().ok()?.parse::<u64>().ok();
    if matches!(status, 403 | 429)
        || number("x-ratelimit-remaining") == Some(0)
        || h.contains_key("retry-after")
    {
        let t = now();
        let until = number("x-ratelimit-reset")
            .unwrap_or(t + 3600)
            .max(t + 60)
            .max(t.saturating_add(number("retry-after").unwrap_or_default()));
        paused.fetch_max(until, Ordering::Relaxed);
    }
}

fn fetch<T: DeserializeOwned>(
    url: &str,
    retry: bool,
    expected: Option<&super::ManifestFile>,
    send: impl Fn(reqwest::blocking::Request) -> reqwest::Result<reqwest::blocking::Response>,
    c: &Client,
) -> Result<T> {
    let source = if url.starts_with(AH) {
        "AramHex"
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
    let api = contents(url);
    let mut attempt = 0;
    let response = loop {
        let fallback = attempt == 2 && api.is_some();
        let use_api = fallback && now() >= PAUSED_UNTIL.load(Ordering::Relaxed);
        let request = if use_api {
            c.get(api.as_ref().unwrap())
                .header("Accept", "application/vnd.github.raw+json")
                .header("User-Agent", "HexScope")
        } else if fallback {
            c.get(url.replacen("/main/", "/refs/heads/main/", 1))
        } else {
            c.get(url)
        };
        let response = match request.build().and_then(&send) {
            Ok(r) => r,
            Err(e)
                if retry
                    && api.is_some()
                    && attempt < 2
                    && (e.is_timeout() || (e.is_connect() && category(&e) == "连接失败")) =>
            {
                std::thread::sleep(Duration::from_millis(500 << attempt));
                attempt += 1;
                continue;
            }
            Err(e) => return Err(format!("{resource} 请求：{}", category(&e)).into()),
        };
        if use_api {
            observe_limit(
                response.status().as_u16(),
                response.headers(),
                &PAUSED_UNTIL,
            );
        }
        if api.is_some() && response.status().as_u16() == 429 {
            break response;
        }
        #[cfg(test)]
        if !response.status().is_success() {
            eprintln!(
                "{resource} attempt {} status {} delay {:?}",
                attempt + 1,
                response.status().as_u16(),
                retry_delay(response.headers())
            );
        }
        if !retry
            || attempt == 2
            || !matches!(
                response.status().as_u16(),
                408 | 429 | 500 | 502 | 503 | 504
            )
        {
            break response;
        }
        let Some(delay) = retry_delay(response.headers()) else {
            break response;
        };
        drop(response);
        std::thread::sleep(delay.max(Duration::from_millis(500 << attempt)));
        attempt += 1;
    };
    if !response.status().is_success() {
        return Err(format!("{resource} 下载：HTTP {}", response.status().as_u16()).into());
    }
    use std::io::Read;
    let limit = if url.starts_with(AH) { 16_u64 } else { 64 } * 1024 * 1024;
    if response.content_length().is_some_and(|n| n > limit) {
        return Err(format!("{resource} 超出大小限制").into());
    }
    let mut bytes = Vec::new();
    response
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| format!("{resource} 下载中断"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{resource} 超出大小限制").into());
    }
    if let Some(entry) = expected {
        if entry.size.is_some_and(|n| n != bytes.len() as u64)
            || entry.sha256.as_ref().is_some_and(|hash| {
                use ring::digest;
                let actual = digest::digest(&digest::SHA256, &bytes);
                let hex: String = actual.as_ref().iter().map(|b| format!("{b:02x}")).collect();
                !hex.eq_ignore_ascii_case(hash)
            })
        {
            return Err(format!("{resource} 清单校验失败").into());
        }
    }
    if api.is_some() {
        // Check only top-level keys without allocating a second copy of the payload.
        let keys: std::collections::BTreeMap<String, serde::de::IgnoredAny> =
            serde_json::from_slice(&bytes).map_err(|_| format!("{resource} JSON 格式无效"))?;
        if [
            "message",
            "error",
            "errors",
            "download_url",
            "encoding",
            "content",
            "_links",
        ]
        .iter()
        .any(|key| keys.contains_key(*key))
        {
            return Err(format!("{resource} 非原始数据").into());
        }
    }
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
    fn restricted_routes() {
        for path in [
            "../latest.json",
            "latest.json?ref=dev",
            "latest.json#x",
            "patches/16.24/normal/%2e%2e/heroes.json",
            "patches/16.24/normal/bands/top/heroes.json",
            "patches/16.24/normal/extra.json",
            "patches/a.b/normal/heroes.json",
        ] {
            assert!(contents(&format!("{AH}/{path}")).is_none());
        }
        assert!(contents(&format!("{AH}.invalid/latest.json")).is_none());
        assert!(contents(&format!("{}/latest.json", super::super::CD)).is_none());
        assert!(contents(&format!("{AH}/patches/16.24/normal/bands/high/heroes.json")).is_some());
        let mixed =
            serde_json::from_str(r#"{"patch":"16.24","path":"patches/16.23/normal"}"#).unwrap();
        assert!(validate_latest(mixed).is_err());
    }

    #[test]
    fn raw_then_contents() {
        let c = DataNetwork::Direct.client(Duration::from_secs(3)).unwrap();
        let raw = format!("{AH}/patches/16.24/normal/heroes.json");
        let expected = super::super::ManifestFile {
            size: Some(7),
            sha256: Some("002110d1d9da8da95128c8ade4ab33f62ab5a02b247bbc4a8d229a820d9a4b88".into()),
        };
        let (addr, t) = sequence(vec![503, 503, 200], r#"{"1":1}"#);
        let count = std::cell::Cell::new(0);
        let value:serde_json::Value=fetch(&raw,true,Some(&expected),|mut req|{
            count.set(count.get()+1);
            if count.get()==3{
                assert_eq!(req.url().as_str(),"https://api.github.com/repos/czgreat/aramhex-data/contents/patches/16.24/normal/heroes.json?ref=main");
                assert_eq!(req.headers()["accept"],"application/vnd.github.raw+json");
                assert_eq!(req.headers()["user-agent"],"HexScope");
                assert!(!req.headers().contains_key("authorization"));
            }else{assert_eq!(req.url().as_str(),raw);}
            *req.url_mut()=format!("http://{addr}/").parse().unwrap();
            c.execute(req)
        },&c).unwrap();
        assert_eq!(value["1"], 1);
        assert_eq!(t.join().unwrap(), "GET / HTTP/1.1".repeat(3));
        for (status, body) in [
            (429, "{}"),
            (403, "{}"),
            (401, "{}"),
            (200, "<html>"),
            (200, r#"{"message":"error"}"#),
            (200, r#"{"content":"abc","encoding":"base64"}"#),
            (200, r#"{"1":2}"#),
        ] {
            let (addr, t) = server(status, body);
            let check = (body == r#"{"1":2}"#).then_some(&expected);
            let err = fetch::<serde_json::Value>(
                &raw,
                true,
                check,
                |mut req| {
                    assert_eq!(req.url().as_str(), raw);
                    *req.url_mut() = format!("http://{addr}/").parse().unwrap();
                    c.execute(req)
                },
                &c,
            )
            .unwrap_err()
            .to_string();
            if status != 200 {
                assert!(err.contains(&status.to_string()));
            }
            if check.is_some() {
                assert!(err.contains("清单"));
            }
            t.join().unwrap();
        }
    }
    #[test]
    fn shared_quota() {
        let paused = AtomicU64::new(0);
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-ratelimit-remaining", "0".parse().unwrap());
        observe_limit(200, &h, &paused);
        assert!(paused.load(Ordering::Relaxed) > now());
        h.clear();
        h.insert("retry-after", "7200".parse().unwrap());
        let start = now();
        observe_limit(429, &h, &paused);
        assert!(paused.load(Ordering::Relaxed) >= start + 7200);
    }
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
                    write!(s,"HTTP/1.1 {status} secret\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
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
    fn content_probe_rejects_bad_feeds() {
        let c = DataNetwork::Direct.client(Duration::from_secs(3)).unwrap();
        for body in [
            "{}",
            "not json",
            r#"{"1":{"rank":1,"games":1,"win_rate":2,"pick_rate":0.1}}"#,
        ] {
            let (addr, t) = server(200, body);
            assert!(
                get(&c, &format!("http://{addr}/heroes.json"))
                    .and_then(super::super::validate_heroes)
                    .is_err()
            );
            assert!(t.join().unwrap().starts_with("GET /heroes.json "));
        }
        let (addr, t) = server(200, "{}");
        assert!(
            get(&c, &format!("http://{addr}/core_builds.json"))
                .and_then(super::super::validate_builds)
                .is_err()
        );
        assert!(t.join().unwrap().starts_with("GET /core_builds.json "));
    }

    #[test]
    fn retry_after_limits() {
        use reqwest::header::{HeaderMap, RETRY_AFTER};
        let mut headers = HeaderMap::new();
        for (raw, ms) in [
            ("0", Some(500)),
            ("1", Some(1000)),
            ("2", None),
            ("+1", None),
            ("invalid", None),
            ("Wed, 21 Oct 2037 07:28:00 GMT", None),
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
    assert!(report.contains("位英雄") && report.contains("装备正常"));
}
