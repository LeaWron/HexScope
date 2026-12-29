mod retention;
use crate::DataNetwork;
use reqwest::{StatusCode, blocking::Client, header};
use ring::digest::{SHA256, digest};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

pub(crate) const ORIGINS: [&str; 2] = ["https://data.aramkit.cn", "https://data.aramkit.com"];
const MANIFEST: &str = "data/versions.json";

#[derive(Deserialize)]
struct Manifest {
    latest: String,
    versions: Vec<Release>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    version: String,
    data_path: String,
    resource_path: String,
    data_date: String,
}

fn parse_manifest(bytes: &[u8]) -> Result<Release, String> {
    let m: Manifest =
        serde_json::from_slice(bytes).map_err(|e| format!("清单格式错误（第 {} 行）", e.line()))?;
    let mut current = m.versions.into_iter().filter(|r| r.version == m.latest);
    let r = current.next().ok_or("清单缺少最新版本")?;
    if current.next().is_some() {
        return Err("清单版本重复".into());
    }
    validate_release(r)
}

fn validate_release(r: Release) -> Result<Release, String> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let build = |s: &str| {
        !s.is_empty()
            && !s.ends_with('.')
            && !s.contains("..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
    };
    let parts: Vec<_> = r.version.split('.').collect();
    let date = r.data_date.replace('-', "");
    let data = format!("data/{}-{date}-", r.version);
    let resources = format!("resources/{}-", r.version);
    if !(2..=3).contains(&parts.len())
        || !parts.iter().all(|p| digits(p))
        || date.len() != 8
        || !digits(&date)
        || r.data_date != format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..])
        || !r.data_path.strip_prefix(&data).is_some_and(build)
        || !r.resource_path.strip_prefix(&resources).is_some_and(build)
    {
        return Err("清单版本、日期或目录无效".into());
    }
    Ok(r)
}

struct Mirrors {
    client: Client,
    origins: [String; 2],
    preferred: AtomicUsize,
}

impl Mirrors {
    fn fetch<T>(
        &self,
        path: &str,
        mut read: impl FnMut(&str) -> Result<T, String>,
    ) -> Result<T, String> {
        let first = self.preferred.load(Relaxed);
        let mut errors = Vec::new();
        let mut missing = true;
        for i in [first, 1 - first] {
            let url = format!("{}/{path}", self.origins[i]);
            match read(&url) {
                Ok(value) => {
                    self.preferred.store(i, Relaxed);
                    return Ok(value);
                }
                Err(e) => {
                    missing &= e == "HTTP 404";
                    errors.push(format!("{}：{e}", SIDES[i]));
                }
            }
        }
        if missing && path.ends_with("-single-augments.json") {
            return Err("HTTP 404".into());
        }
        Err(format!(
            "ARAMKit {} {}，请重新同步",
            path.rsplit('/').next().unwrap(),
            errors.join("；")
        ))
    }
}

pub(crate) struct KitCache {
    root: PathBuf,
    release: Release,
    mirrors: Option<Mirrors>,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl KitCache {
    pub(crate) fn open(root: &Path) -> Result<Self, String> {
        Self::open_with_network(root, &DataNetwork::System)
    }

    pub(crate) fn open_with_network(root: &Path, network: &DataNetwork) -> Result<Self, String> {
        Self::connect(
            root,
            network.client(Duration::from_secs(120))?,
            ORIGINS.map(str::to_owned),
        )
    }

    pub(crate) fn connect(
        root: &Path,
        client: Client,
        origins: [String; 2],
    ) -> Result<Self, String> {
        let mirrors = Mirrors {
            client,
            origins,
            preferred: AtomicUsize::new(0),
        };
        let release = mirrors.fetch(MANIFEST, |url| fetch_manifest(&mirrors.client, url))?;
        let root = root.join("objects-v1");
        fs::create_dir_all(&root)
            .map_err(|e| format!("创建 ARAMKit 缓存 {} 失败：{e}", root.display()))?;
        Ok(Self {
            root,
            release,
            mirrors: Some(mirrors),
            locks: Mutex::default(),
        })
    }

    pub(crate) fn offline(root: &Path, active: (&str, &str, &str, &str)) -> Result<Self, String> {
        let release = validate_release(Release {
            version: active.0.into(),
            data_date: active.1.into(),
            data_path: active.2.into(),
            resource_path: active.3.into(),
        })?;
        Ok(Self {
            root: root.join("objects-v1"),
            release,
            mirrors: None,
            locks: Mutex::default(),
        })
    }

    pub(crate) fn patch(&self) -> &str {
        &self.release.version
    }
    pub(crate) fn data_path(&self) -> &str {
        &self.release.data_path
    }
    pub(crate) fn resource_path(&self) -> &str {
        &self.release.resource_path
    }
    pub(crate) fn date(&self) -> &str {
        &self.release.data_date
    }

    #[cfg(test)]
    pub(crate) fn get(&self, relative: &str) -> Result<Vec<u8>, String> {
        self.read_object(relative, false)
    }

    pub(crate) fn read_object(&self, relative: &str, retry: bool) -> Result<Vec<u8>, String> {
        let in_release = [self.data_path(), self.resource_path()].iter().any(|p| {
            relative
                .strip_prefix(*p)
                .is_some_and(|tail| tail.starts_with('/'))
        });
        if !in_release
            || !relative.ends_with(".json")
            || relative.split('/').any(|s| {
                s.is_empty()
                    || s.starts_with('.')
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
        {
            return Err("ARAMKit 文件路径无效，请重新同步".into());
        }
        let key = cache_key(relative);
        let lock = self
            .locks
            .lock()
            .map_err(|_| "缓存索引锁异常")?
            .entry(key.clone())
            .or_default()
            .clone();
        let _guard = lock.lock().map_err(|_| "缓存文件锁异常")?;
        let path = self.root.join(key);
        if !retry && let Some(bytes) = cached(&path)? {
            return Ok(bytes);
        }
        let part = path.with_extension("part");
        let mirrors = self.mirrors.as_ref().ok_or_else(|| format!("本地缓存缺失或损坏：{relative}"))?;
        let (bytes, compressed) = mirrors.fetch(relative, |url| download(&mirrors.client, url, &part))?;
        save(&path, &compressed).map_err(|e| format!("写入缓存 {relative} 失败：{e}"))?;
        let _ = fs::remove_file(part);
        Ok(bytes)
    }
}

// Use the full immutable path as identity, without exposing OS path semantics.
fn cache_key(relative: &str) -> String {
    use std::fmt::Write;
    let mut key = String::with_capacity(64);
    for byte in digest(&SHA256, relative.as_bytes()).as_ref() {
        write!(key, "{byte:02x}").unwrap();
    }
    key
}

const SIDES: [&str; 2] = ["CN", "COM"];

pub(crate) fn probe(client: &Client, origins: [&str; 2]) -> String {
    let results = origins.map(|origin| {
        fetch_manifest(client, &format!("{origin}/{MANIFEST}"))
            .map(|r| r.version)
            .unwrap_or_else(|e| format!("versions.json {e}，请重试"))
    });
    format!("ARAMKit CN {}；COM {}", results[0], results[1])
}

fn fetch_manifest(client: &Client, url: &str) -> Result<Release, String> {
    let response = client
        .get(url)
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::ACCEPT_ENCODING, "gzip")
        .send()
        .map_err(DataNetwork::request_error)?;
    if response.status() != StatusCode::OK {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let mut bytes = Vec::new();
    read_body(response, &mut bytes, false, None).map_err(|(_, e)| format!("HTTP 200 {e}"))?;
    parse_manifest(&bytes).map_err(|e| format!("HTTP 200 {e}"))
}

// Keep the wire representation while validating gzip in one pass.
// Range offsets and partial files always refer to decoded JSON.
struct Capture<'a, R> {
    reader: R,
    output: Option<&'a mut Vec<u8>>,
}

impl<R: Read> Read for Capture<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.reader.read(buf)?;
        if let Some(output) = &mut self.output {
            output.extend_from_slice(&buf[..n]);
        }
        Ok(n)
    }
}

fn read_body(
    response: reqwest::blocking::Response,
    bytes: &mut Vec<u8>,
    range: bool,
    capture: Option<&mut Vec<u8>>,
) -> Result<(), (bool, &'static str)> {
    let mut encodings = response.headers().get_all(header::CONTENT_ENCODING).iter();
    let encoding = match encodings.next() {
        None => "identity",
        Some(h) => h.to_str().unwrap_or_default(),
    };
    let gzip = encoding.eq_ignore_ascii_case("gzip");
    if encodings.next().is_some() || !(encoding.eq_ignore_ascii_case("identity") || gzip && !range)
    {
        return Err((false, "响应编码与请求不符"));
    }
    let length = response.content_length();
    let mut wire = response.take(u64::MAX);
    let result = if gzip {
        let reader = Capture {
            reader: &mut wire,
            output: capture,
        };
        flate2::read::MultiGzDecoder::new(reader).read_to_end(bytes)
    } else {
        wire.read_to_end(bytes)
    };
    if let Err(e) = result {
        if e.get_ref()
            .and_then(|cause| cause.downcast_ref::<reqwest::Error>())
            .is_some_and(reqwest::Error::is_timeout)
        {
            return Err((true, "下载超时"));
        }
        return Err(match e.kind() {
            io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => (false, "响应数据损坏"),
            io::ErrorKind::TimedOut => (true, "下载超时"),
            _ => (true, "下载中断"),
        });
    }
    #[cfg(test)]
    println!(
        "gzip={gzip} wire={} decoded_total={}",
        u64::MAX - wire.limit(),
        bytes.len()
    );
    if length.is_some_and(|n| n != u64::MAX - wire.limit()) {
        return Err((true, "下载长度不符"));
    }
    Ok(())
}

fn download(client: &Client, url: &str, part: &Path) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut bytes = cached(part)?.unwrap_or_default();
    let start = bytes.len();
    let request = client.get(url);
    let request = if start > 0 {
        request
            .header(header::ACCEPT_ENCODING, "identity")
            .header(header::RANGE, format!("bytes={start}-"))
    } else {
        request.header(header::ACCEPT_ENCODING, "gzip")
    };
    let response = request.send().map_err(DataNetwork::request_error)?;
    let status = response.status().as_u16();
    let total = match response.status() {
        StatusCode::OK => {
            bytes.clear();
            None
        }
        StatusCode::PARTIAL_CONTENT if start > 0 => {
            let range = response
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|h| h.to_str().ok())
                .unwrap_or("");
            let total = range
                .split_once('/')
                .and_then(|(_, n)| n.parse::<u64>().ok())
                .unwrap_or(0);
            if total <= start as u64
                || range != format!("bytes {start}-{}/{total}", total - 1)
                || response
                    .content_length()
                    .is_some_and(|n| n != total - start as u64)
            {
                let _ = fs::remove_file(part);
                return Err("HTTP 206 续传范围无效".into());
            }
            Some(total)
        }
        other => {
            if other == StatusCode::RANGE_NOT_SATISFIABLE {
                let _ = fs::remove_file(part);
            }
            return Err(format!("HTTP {status}"));
        }
    };
    let mut compressed = Vec::new();
    let result =
        read_body(response, &mut bytes, total.is_some(), Some(&mut compressed)).and_then(|()| {
            if total.is_some_and(|n| n != bytes.len() as u64) {
                Err((false, "续传长度不符"))
            } else {
                Ok(())
            }
        });
    if let Err((interrupted, reason)) = result {
        if interrupted
            && bytes.len() > start
            && matches!(bytes.iter().find(|b| !b.is_ascii_whitespace()), Some(b'{'))
            && serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_err_and(|e| e.is_eof())
        {
            save(part, &bytes).map_err(|e| format!("写入续传文件失败：{e}"))?;
        } else if !interrupted && total.is_some() {
            let _ = fs::remove_file(part);
        }
        return Err(format!("HTTP {status} {reason}"));
    }
    // Check the response envelope without materializing multi-MB detail trees.
    let valid = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|body| serde_json::from_str::<HashMap<String, serde::de::IgnoredAny>>(body).ok())
        .is_some_and(|fields| {
            !fields.is_empty()
                && !fields.contains_key("versions")
                && !fields.contains_key("error")
                && !fields.contains_key("errors")
        });
    if !valid {
        let _ = fs::remove_file(part);
        return Err(format!("HTTP {status} 返回内容不是有效的 JSON 数据"));
    }
    // Identity responses (including resumed downloads) have no reusable stream.
    if compressed.is_empty() {
        let mut encoder =
            flate2::write::GzEncoder::new(&mut compressed, flate2::Compression::fast());
        encoder
            .write_all(&bytes)
            .and_then(|_| encoder.finish())
            .map_err(|e| format!("压缩缓存失败：{e}"))?;
    }
    Ok((bytes, compressed))
}

// Publish checksum and payload together so interruption cannot split the pair.
fn cached(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let mut bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("读取 ARAMKit 缓存 {} 失败：{e}", path.display())),
    };
    let Some(len) = bytes.len().checked_sub(SHA256.output_len()) else {
        return Ok(None);
    };
    if digest(&SHA256, &bytes[..len]).as_ref() != &bytes[len..] {
        return Ok(None);
    }
    bytes.truncate(len);
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut decoded = Vec::new();
        return Ok(flate2::read::MultiGzDecoder::new(bytes.as_slice())
            .read_to_end(&mut decoded)
            .ok()
            .map(|_| decoded));
    }
    Ok(Some(bytes))
}

fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    // Only retry a temporary name collision left by a reused PID.
    let (tmp, mut file) = loop {
        let tmp = path.with_extension(format!(
            "{}.{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Relaxed)
        ));
        match File::create_new(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("创建临时文件 {} 失败：{e}", tmp.display())),
        }
    };
    let result = (|| {
        file.write_all(bytes)
            .and_then(|_| file.write_all(digest(&SHA256, bytes).as_ref()))
            .map_err(|e| format!("写入临时文件 {} 失败：{e}", tmp.display()))?;
        drop(file);
        fs::rename(&tmp, path)
            .map_err(|e| format!("替换 {} → {} 失败：{e}", tmp.display(), path.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
#[path = "kit_cache/tests.rs"]
mod tests;
