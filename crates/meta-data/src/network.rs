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
        let ah = download(&c, &format!("{AH}/latest.json"), false)
            .and_then(validate_latest)
            .map(|_| "AramHex latest.json 正常".to_owned())
            .unwrap_or_else(|e| e.to_string());
        let cd = download(&c, &format!("{}/content-metadata.json", super::CD), false)
            .and_then(validate_version)
            .map(|_| "CDragon content-metadata.json 正常".to_owned())
            .unwrap_or_else(|e| e.to_string());
        format!("仅检查入口：{ah}；{cd}")
    }
}

pub(super) fn latest(c: &Client) -> Result<Latest> {
    validate_latest(get(c, &format!("{AH}/latest.json"))?)
}
fn validate_latest(v: Latest) -> Result<Latest> {
    if v.patch.trim().is_empty()
        || v.path.split('/').any(|p| {
            matches!(p, "" | "." | "..")
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        })
    {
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
    let send = || {
        c.get(url)
            .send()
            .map_err(|e| format!("{resource} 请求：{}", category(&e)))
    };
    let mut response = send()?;
    if retry
        && response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE
        && let Some(delay) = retry_delay(response.headers())
    {
        drop(response);
        std::thread::sleep(delay);
        response = send()?;
    }
    if !response.status().is_success() {
        return Err(format!("{resource} 下载：HTTP {}", response.status().as_u16()).into());
    }
    let bytes = response
        .bytes()
        .map_err(|e| format!("{resource} 下载：{}", category(&e)))?;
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
            (vec![503, 503], true, Err(503)),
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
