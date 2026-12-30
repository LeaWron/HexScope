use super::*;
const MAX_PAGES: u8 = 20;
const PER_PAGE: usize = 50;
const SETUP: &str = "HexScope-Setup-x64.exe";
const BASE: &str = "https://github.com/LeaWron/HexScope/releases/latest/download/";
fn allowed(url: &Url, name: &str) -> bool {
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    match url.host_str() {
        Some("github.com") => {
            let p: Vec<_> = url.path().split('/').collect();
            p.len() == 7
                && p[..5] == ["", "LeaWron", "HexScope", "releases", "download"]
                && !p[5].is_empty()
                && p[5]
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                && p[6] == name
        }
        Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com") => {
            url.path().starts_with("/github-production-release-asset/")
                || url
                    .path()
                    .starts_with("/github-production-release-asset-2e65be/")
        }
        _ => false,
    }
}
type Outcome<T> = Result<T, &'static str>;
const STARTUP: Duration = Duration::from_secs(16);
use std::time::Instant;
const HINT: &str = "https://cnb.cool/leawron/HexScope/-/git/raw/main/crates/app/Cargo.toml";
const JSON: &str = "manifest.json";
const SIG: &str = "manifest.sig";
const HINT_LIMIT: u64 = 4096;

#[derive(Clone, Debug, PartialEq)]
enum Source {
    Hint,
    RcHint,
    Api(u8),
    Cnb(String),
    Latest,
    Github(String),
}
impl Source {
    fn url(&self, name: &str) -> Outcome<String> {
        match self {
            Self::Hint if name == "Cargo.toml" => return Ok(HINT.into()),
            Self::RcHint if name == "Cargo.toml" => return Ok(HINT.replace("/main/", "/rc/")),
            Self::Api(page @ 1..=MAX_PAGES) if name == "releases" => {
                return Ok(format!(
                "https://api.github.com/repos/LeaWron/HexScope/releases?per_page={PER_PAGE}&page={page}"
            ))
            }
            _ => (),
        }
        if !matches!(name, JSON | SIG | SETUP) {
            return Err("unsupported");
        }
        match self {
            Self::Cnb(v) if version(v).is_some() => Ok(format!(
                "https://cnb.cool/leawron/HexScope/-/releases/download/v{v}/{name}"
            )),
            Self::Github(v) if version(v).is_some() && (name == SETUP || is_prerelease(v)) => Ok(
                format!("https://github.com/LeaWron/HexScope/releases/download/v{v}/{name}"),
            ),
            Self::Latest if name != SETUP => Ok(format!("{BASE}{name}")),
            _ => Err("unsupported"),
        }
    }
    fn redirect(&self, url: &Url, name: &str) -> bool {
        match self {
            Self::Hint | Self::RcHint | Self::Api(_) => false,
            Self::Cnb(_) => {
                let parts: Vec<_> = url.path().split('/').collect();
                url.scheme() == "https"
                    && url.host_str() == Some("asset.cnb.cool")
                    && url.port().is_none()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.fragment().is_none()
                    && url.query().is_none()
                    && parts.len() == 4
                    && parts[..2] == ["", "assets"]
                    && parts[2..].iter().all(|s| {
                        !s.is_empty()
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
                    })
            }
            Self::Latest => allowed(url, name),
            Self::Github(_) => allowed(url, name) && url.host_str() != Some("github.com"),
        }
    }
}

fn dependency(val: &str) -> bool {
    fn quoted(s: &str) -> bool {
        s.strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .is_some_and(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"./_=-".contains(&b))
            })
    }
    if quoted(val) {
        return true;
    }
    let Some(fields) = val.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
        return false;
    };
    if let Some(path) = fields.strip_prefix("path=") {
        return quoted(path);
    }
    let Some((v, features)) = fields
        .strip_prefix("version=")
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|s| s.split_once(",features=["))
    else {
        return false;
    };
    quoted(v) && features.split(',').all(quoted)
}
// Accept the release repository's narrow Cargo header syntax only.
fn hint(data: &[u8]) -> Option<String> {
    if data.len() > HINT_LIMIT as usize {
        return None;
    }
    let mut lines = std::str::from_utf8(data)
        .ok()?
        .lines()
        .map(|s| s.trim_matches([' ', '\t']))
        .filter(|s| !s.is_empty());
    if lines.next()? != "[package]" {
        return None;
    }
    let mut app = false;
    let mut v = None;
    let mut edition = false;
    let mut deps = false;
    let mut keys = std::collections::HashSet::new();
    for line in lines {
        if line == "[dependencies]" && !deps {
            deps = true;
            continue;
        }
        let (k, val) = line.split_once('=')?;
        let (k, val) = (
            k.trim_end_matches([' ', '\t']),
            val.trim_start_matches([' ', '\t']),
        );
        if deps {
            if k.is_empty()
                || !keys.insert(k)
                || !k
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                || !dependency(val)
            {
                return None;
            }
            continue;
        }
        match (k, val) {
            ("name", "\"app\"") if !app => app = true,
            ("edition.workspace", "true") if !edition => edition = true,
            ("version", s) if v.is_none() => {
                let s = s.strip_prefix('"')?.strip_suffix('"')?;
                version(s)?;
                v = Some(s.to_owned())
            }
            _ => return None,
        }
    }
    if app {
        v
    } else {
        None
    }
}
fn remaining(end: Instant) -> Outcome<Duration> {
    end.checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or("timeout")
}
#[derive(Clone)]
struct Http;
type Response = (Vec<u8>, bool);
trait Request: Clone + Send + 'static {
    fn fetch(
        &self,
        source: Source,
        name: &'static str,
        limit: u64,
        end: Instant,
    ) -> Outcome<Response>;
}
#[cfg(any(windows, test))]
fn https_proxy(server: &str) -> Option<&str> {
    if !server.contains('=') {
        return server.split_whitespace().next();
    }
    server
        .split(';')
        .filter_map(|s| s.split_once('='))
        .find(|(scheme, _)| scheme.trim().eq_ignore_ascii_case("https"))
        .map(|(_, address)| address.trim())
        .filter(|s| !s.is_empty())
}

// This launcher builds reqwest without its optional system-proxy feature.
#[cfg(windows)]
fn windows_proxy() -> Option<reqwest::Proxy> {
    use windows_sys::Win32::Foundation::GlobalFree;
    if ["HTTPS_PROXY", "ALL_PROXY"]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
    {
        return None;
    }
    #[repr(C)]
    #[derive(Default)]
    struct Config {
        detect: i32,
        pac: *mut u16,
        server: *mut u16,
        bypass: *mut u16,
    }
    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpGetIEProxyConfigForCurrentUser(config: *mut Config) -> i32;
    }
    let mut config = Config::default();
    // WinHTTP returns three independently allocated, nul-terminated strings.
    let (server, bypass) = unsafe {
        if WinHttpGetIEProxyConfigForCurrentUser(&mut config) == 0 {
            return None;
        }
        let [_, server, bypass] = [config.pac, config.server, config.bypass].map(|ptr| {
            if ptr.is_null() {
                return String::new();
            }
            let mut len = 0;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
            GlobalFree(ptr.cast());
            text
        });
        (server, bypass)
    };
    let mut bypass = bypass
        .split(';')
        .map(|s| s.trim().trim_start_matches("*."))
        .collect::<Vec<_>>()
        .join(",");
    if let Ok(extra) = std::env::var("NO_PROXY") {
        bypass.push(',');
        bypass.push_str(&extra);
    }
    Some(
        reqwest::Proxy::https(https_proxy(&server)?)
            .ok()?
            .no_proxy(reqwest::NoProxy::from_string(&bypass)),
    )
}

#[test]
fn system_proxy_selection() {
    assert_eq!(https_proxy("http=a; HTTPS=b:80"), Some("b:80"));
    assert_eq!(https_proxy("http=a"), None);
    assert_eq!(https_proxy("localhost:7890"), Some("localhost:7890"));
}

impl Request for Http {
    fn fetch(
        &self,
        source: Source,
        name: &'static str,
        limit: u64,
        end: Instant,
    ) -> Outcome<Response> {
        let url = source.url(name)?;
        let network = |e: reqwest::Error| if e.is_timeout() { "timeout" } else { "network" };
        let builder = Client::builder();
        #[cfg(windows)]
        let builder = match windows_proxy() {
            Some(proxy) => builder.proxy(proxy),
            None => builder,
        };
        let client = builder
            .https_only(true)
            .user_agent("HexScope-Updater")
            .referer(false)
            .connect_timeout(Duration::from_secs(4).min(remaining(end)?))
            .redirect(Policy::none())
            .build()
            .map_err(network)?;
        let mut url = Url::parse(&url).map_err(|_| "unsupported")?;
        for hop in 0..6 {
            let r = client
                .get(url.clone())
                .timeout(remaining(end)?)
                .send()
                .map_err(network)?;
            if matches!(r.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                let loc = r
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|h| h.to_str().ok())
                    .ok_or("network")?;
                let next = url.join(loc).map_err(|_| "network")?;
                if !source.redirect(&next, name)
                    || (matches!(source, Source::Cnb(_)) && (hop != 0 || next.as_str() != loc))
                {
                    return Err("network");
                }
                url = next;
                continue;
            }
            if r.status() != 200 || (hop == 0 && source == Source::Latest) {
                return Err("network");
            }
            let mut data = Vec::new();
            let mut buf = [0; 16384];
            // Only use Link as a continuation flag. Source::Api builds every URL.
            let next = r
                .headers()
                .get_all(reqwest::header::LINK)
                .iter()
                .filter_map(|h| h.to_str().ok())
                .flat_map(|line| line.split(','))
                .any(|link| link.split(';').skip(1).any(|p| p.trim() == r#"rel="next""#));
            let mut body = r.take(limit + 1);
            loop {
                remaining(end)?;
                let n = body.read(&mut buf).map_err(|_| "network")?;
                if n == 0 {
                    return Ok((data, next));
                }
                data.extend_from_slice(&buf[..n]);
                if data.len() as u64 > limit {
                    return Err("verify");
                }
            }
        }
        Err("network")
    }
}

#[cfg(test)]
impl<F: Fn(Source, &'static str, u64, Instant) -> Outcome<Vec<u8>> + Clone + Send + 'static> Request
    for F
{
    fn fetch(
        &self,
        source: Source,
        name: &'static str,
        limit: u64,
        end: Instant,
    ) -> Outcome<Response> {
        let api = matches!(source, Source::Api(_));
        self(source, name, limit, end).map(|data| {
            let next = api
                && serde_json::from_slice::<Vec<serde_json::Value>>(&data)
                    .is_ok_and(|entries| entries.len() == PER_PAGE);
            (data, next)
        })
    }
}

fn bounded_fetch(
    request: impl Request,
    src: Source,
    name: &'static str,
    limit: u64,
    end: Instant,
) -> Outcome<Response> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(request.fetch(src, name, limit, end));
        })
        .map_err(|_| "busy")?;
    rx.recv_timeout(remaining(end)?).map_err(|_| "timeout")?
}

fn is_prerelease(v: &str) -> bool {
    matches!(version(v), Some((_, stage)) if stage != Stage::Stable)
}

fn github_rc(request: impl Request, end: Instant) -> Outcome<String> {
    #[derive(serde::Deserialize)]
    struct Entry {
        draft: bool,
        prerelease: bool,
        tag_name: String,
    }
    let mut best = None;
    for page in 1..=MAX_PAGES {
        let (data, next) = bounded_fetch(
            request.clone(),
            Source::Api(page),
            "releases",
            2 * 1024 * 1024,
            end,
        )
        .map_err(|e| if page > 1 { "incomplete" } else { e })?;
        let entries: Vec<serde_json::Value> = serde_json::from_slice(&data).map_err(|_| {
            if page > 1 {
                "incomplete"
            } else {
                "verify"
            }
        })?;
        for value in entries {
            if !value.is_object() {
                continue;
            }
            let Ok(entry) = serde_json::from_value::<Entry>(value) else {
                continue;
            };
            if entry.draft || !entry.prerelease {
                continue;
            }
            if let Some(v) = entry
                .tag_name
                .strip_prefix('v')
                .filter(|v| is_prerelease(v))
            {
                if best.as_deref().is_none_or(|old| version(v) > version(old)) {
                    best = Some(v.to_owned())
                }
            }
        }
        if !next {
            return best.ok_or("changed");
        }
    }
    Err("incomplete")
}

fn discover<R: Request>(
    key: [u8; 32],
    v: &str,
    seq: u64,
    wanted: Option<&str>,
    include_rc: bool,
    request: R,
) -> Outcome<Release> {
    let start = Instant::now();
    let end = start + Duration::from_secs(6);
    let deadline = start + STARTUP;
    let channel = move |rc: bool, request: R| -> Outcome<Release> {
        let accept = |r: Release, tag: Option<&str>| {
            let m = &r.manifest;
            if is_prerelease(&m.version) != rc || tag.is_some_and(|t| t != m.version) {
                return Err("verify");
            }
            // A stale CNB release must still trigger the GitHub fallback.
            let status = if wanted.is_none() && tag.is_none() {
                check_status(m, v, seq)
            } else {
                applicable(m, v, seq)
            };
            if status == Status::NoUpdate {
                return Err("changed");
            }
            Ok(r)
        };
        let primary = || {
            let src = if rc { Source::RcHint } else { Source::Hint };
            let (bytes, _) = bounded_fetch(request.clone(), src, "Cargo.toml", HINT_LIMIT, end)?;
            let tag = hint(&bytes)
                .filter(|t| is_prerelease(t) == rc)
                .ok_or("verify")?;
            accept(
                check(key, Source::Cnb(tag.clone()), end, request.clone())?,
                Some(&tag),
            )
        };
        primary().or_else(|_| {
            if rc {
                let tag = github_rc(request.clone(), deadline)?;
                accept(
                    check(key, Source::Github(tag.clone()), deadline, request.clone())?,
                    Some(&tag),
                )
            } else {
                accept(check(key, Source::Latest, deadline, request.clone())?, None)
            }
        })
    };
    let selected = if include_rc {
        let other = request.clone();
        let (stable, candidate) = std::thread::scope(|scope| {
            let worker =
                std::thread::Builder::new().spawn_scoped(scope, move || channel(true, other));
            let stable = channel(false, request);
            let candidate = worker
                .ok()
                .and_then(|w| w.join().ok())
                .unwrap_or(Err("busy"));
            (stable, candidate)
        });
        match (stable, candidate) {
            (_, Err("incomplete")) => return Err("network"),
            (Ok(a), Ok(b)) if version(&b.manifest.version) > version(&a.manifest.version) => b,
            (Err(_), Ok(b)) => b,
            (a, _) => a?,
        }
    } else {
        channel(false, request)?
    };
    if let Some(w) = wanted {
        confirmed(&selected.manifest, v, seq, w)?;
    }
    Ok(selected)
}

fn download(m: &Manifest, request: impl Request) -> Outcome<Vec<u8>> {
    let attempt = |source, budget| {
        let (data, _) = bounded_fetch(
            request.clone(),
            source,
            SETUP,
            m.size,
            Instant::now() + budget,
        )?;
        validate(m, &data).map_err(|_| "verify")?;
        Ok::<_, &'static str>(data)
    };
    attempt(Source::Cnb(m.version.clone()), Duration::from_secs(75))
        .or_else(|_| attempt(Source::Github(m.version.clone()), TRANSFER))
}

struct Release {
    manifest: Manifest,
    raw: Vec<u8>,
    sig: Vec<u8>,
}
fn check(key: [u8; 32], source: Source, end: Instant, request: impl Request) -> Outcome<Release> {
    remaining(end)?;
    let (tx, rx) = std::sync::mpsc::channel();
    for (name, limit) in [(JSON, 4096), (SIG, 64)] {
        let tx = tx.clone();
        let request = request.clone();
        let source = source.clone();
        std::thread::Builder::new()
            .spawn(move || {
                let _ = tx.send((name, request.fetch(source, name, limit, end).map(|r| r.0)));
            })
            .map_err(|_| "busy")?;
    }
    drop(tx);
    let receive = || rx.recv_timeout(remaining(end)?).map_err(|_| "timeout");
    let (name, first) = receive()?;
    let first = first?;
    let second = receive()?.1?;
    let (raw, sig) = if name == JSON {
        (first, second)
    } else {
        (second, first)
    };
    let manifest = verify(&key, &raw, &sig).ok_or("verify")?;
    Ok(Release { manifest, raw, sig })
}

fn confirmed(m: &Manifest, v: &str, seq: u64, wanted: &str) -> Outcome<()> {
    if version(wanted).is_some() && m.version == wanted && applicable(m, v, seq) == Status::Skipped
    {
        Ok(())
    } else {
        Err("changed")
    }
}
fn installation_probe(args: &[String]) -> bool {
    args == ["--check-installation"]
}

fn options(args: &[String]) -> (&[String], bool) {
    match args {
        [rest @ .., last] if last == "--include-rc" => (rest, true),
        _ => (args, false),
    }
}
fn install_args(args: &[String], include_rc: bool) -> Outcome<(u32, &str)> {
    let [flag, id, v] = args else {
        return Err("unsupported");
    };
    let pid = id.parse::<u32>().map_err(|_| "unsupported")?;
    if flag != "--install-update"
        || pid == 0
        || pid.to_string() != *id
        || version(v).is_none()
        || (!include_rc && is_prerelease(v))
    {
        return Err("unsupported");
    }
    Ok((pid, v))
}
fn permission(input: impl Read) -> Outcome<()> {
    // The app closes its writer immediately after the single LF-terminated frame.
    if bounded(input, 3).as_deref() == Some(b"GO\n") {
        Ok(())
    } else {
        Err("cancel")
    }
}
fn unpack<'a>(packet: &'a [u8], key: &[u8; 32]) -> Outcome<(Manifest, &'a [u8])> {
    let len = u32::from_le_bytes(packet.get(..4).ok_or("verify")?.try_into().unwrap()) as usize;
    if len > 4096 || packet.len() < 68 + len {
        return Err("verify");
    }
    let m = verify(key, &packet[68..68 + len], &packet[4..68]).ok_or("verify")?;
    let data = &packet[68 + len..];
    validate(&m, data).map_err(|_| "verify")?;
    Ok((m, data))
}
fn check_status(m: &Manifest, v: &str, seq: u64) -> Status {
    if m.sequence < seq
        && matches!((version(&m.version), version(v)),
            (Some((stable, Stage::Stable)), Some((installed, stage))) if stage != Stage::Stable && stable < installed)
    {
        return Status::Current;
    }
    applicable(m, v, seq)
}

fn applicable(m: &Manifest, v: &str, seq: u64) -> Status {
    if m.sequence == seq && m.version == v {
        Status::Current
    } else if m.sequence > seq
        && matches!((version(&m.version),version(v)),(Some(a),Some(b)) if a>=b)
    {
        Status::Skipped
    } else {
        Status::NoUpdate
    }
}
fn validate(m: &Manifest, data: &[u8]) -> Result<(), &'static str> {
    if data.len() as u64 != m.size {
        return Err("安装包大小不符。");
    }
    if hex(digest::digest(&digest::SHA256, data).as_ref()) != m.sha256 {
        return Err("安装包 SHA256 校验失败。");
    }
    Ok(())
}
fn dedicated(name: &str) -> bool {
    let (base, suffix) = match name.split_once('-') {
        Some((base, suffix)) => (base, Some(suffix)),
        None => (name, None),
    };
    (base.eq_ignore_ascii_case("HexScope") || base.eq_ignore_ascii_case("LolHelper"))
        && suffix.is_none_or(|suffix| {
            (1..=63).contains(&suffix.len())
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
}
#[cfg(any(test, windows))]
fn drive_dir(raw: &str) -> Option<&str> {
    let path = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    let path = path.strip_suffix('\\').unwrap_or(path);
    if !path.as_bytes().first()?.is_ascii_alphabetic() || !path.get(1..)?.starts_with(":\\") {
        return None;
    }
    let parts = path[3..].split('\\');
    if parts.clone().any(|part| {
        part.is_empty()
            || part.ends_with(['.', ' '])
            || part
                .chars()
                .any(|c| c.is_control() || r#"/:*?"<>|"#.contains(c))
    }) {
        return None;
    }
    dedicated(parts.last()?).then_some(path)
}

#[cfg(any(test, windows))]
fn same_path(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CompareStringOrdinal(
                a: *const u16,
                n: i32,
                b: *const u16,
                m: i32,
                ignore_case: i32,
            ) -> i32;
        }
        let a: Vec<_> = a.encode_utf16().collect();
        let b: Vec<_> = b.encode_utf16().collect();
        // CSTR_EQUAL, with Windows ordinal case folding and no locale conversions.
        unsafe {
            CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1) == 2
        }
    }
    #[cfg(not(windows))]
    a.eq_ignore_ascii_case(b)
}

#[cfg(any(test, windows))]
fn registered(actual: &str, owner: &str, location: &str, fixed: bool) -> bool {
    fixed
        && owner == "LolHelper.Archive.1"
        && matches!((drive_dir(actual), drive_dir(location)), (Some(a), Some(b)) if same_path(a,b))
}

#[cfg(windows)]
fn custom_install(dir: &Path, require_fixed: bool) -> Option<(String, u64, bool)> {
    use std::ffi::c_void;
    type Key = *mut c_void;
    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            root: Key,
            name: *const u16,
            options: u32,
            access: u32,
            key: *mut Key,
        ) -> i32;
        fn RegQueryValueExW(
            key: Key,
            name: *const u16,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            size: *mut u32,
        ) -> i32;
        fn RegCloseKey(key: Key) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn read(key: Key, name: &str) -> Option<String> {
        let mut data = vec![0u16; 32768];
        let mut bytes = (data.len() * 2) as u32;
        let mut kind = 0;
        // Require a single terminated REG_SZ, without expansion or embedded NULs.
        if unsafe {
            RegQueryValueExW(
                key,
                wide(name).as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut bytes,
            )
        } != 0
            || kind != 1
            || bytes % 2 != 0
        {
            return None;
        }
        let value = data.get(..bytes as usize / 2)?.strip_suffix(&[0])?;
        if value.contains(&0) {
            return None;
        }
        String::from_utf16(value).ok()
    }
    let actual = drive_dir(dir.to_str()?)?;
    let fixed = unsafe { GetDriveTypeW(wide(&actual[..3]).as_ptr()) } == 3;
    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LolHelper.Archive.x64");
    let mut key = std::ptr::null_mut();
    // Prefer HKCU. Only a missing key permits read-only legacy discovery.
    let user = match unsafe {
        RegOpenKeyExW(-2147483647isize as Key, subkey.as_ptr(), 0, 0x101, &mut key)
    } {
        0 => true,
        2 if unsafe {
            RegOpenKeyExW(-2147483646isize as Key, subkey.as_ptr(), 0, 0x101, &mut key)
        } == 0 =>
        {
            false
        }
        _ => return None,
    };
    let v = read(key, "DisplayVersion");
    let seq = read(key, "BuildSeq");
    let managed = !require_fixed || (user && read(key, "FixedUpdateSeq") == seq);
    let owner = read(key, "Owner");
    let location = read(key, "InstallLocation");
    unsafe {
        RegCloseKey(key);
    }
    let location = location?;
    let raw_seq = seq?;
    let seq = raw_seq.parse::<u64>().ok()?;
    if !managed || seq == 0 || seq.to_string() != raw_seq {
        return None;
    }
    if !registered(actual, &owner?, &location, fixed) {
        return None;
    }
    let resolved = dir.canonicalize().ok()?;
    (resolved == Path::new(&location).canonicalize().ok()?
        && same_path(drive_dir(resolved.to_str()?)?, actual))
    .then_some((v?, seq, user))
}

#[cfg(any(test, windows))]
fn layout(exe: &Path, registered: impl FnOnce(&Path) -> bool) -> bool {
    let Some(dir) = exe.parent() else {
        return false;
    };
    registered(dir)
        && dir
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(dedicated)
        && exe
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("LolHelper.exe"))
        && fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
        && [dir.join("app.exe"), exe.into()]
            .iter()
            .all(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
}
#[test]
fn hexscope_install_paths() {
    let owner = "LolHelper.Archive.1";
    let dir = r"E:\Program Files\HexScope";
    assert!(registered(
        dir,
        owner,
        r"\\?\e:\program files\HEXSCOPE\",
        true
    ));
    assert!(registered(
        r"D:\游戏 工具\HexScope-QA_1-a",
        owner,
        r"d:\游戏 工具\hexscope-qa_1-A",
        true
    ));
    assert!(!registered(dir, owner, r"E:\Program Files\LolHelper", true));
    assert!(!registered(dir, owner, dir, false));
    assert!(!registered(dir, "HexScope.Archive.1", dir, true));
    for bad in [
        r"\\host\share\HexScope",
        r"\\?\UNC\host\share\HexScope",
        r"E:\..\HexScope",
        r"E:\HexScope-",
        r"E:\HexScope2",
        r"E:\HexScope-甲",
        r"E:\HexScope-a.b",
        r"E:\HexScope-foo/bar",
    ] {
        assert!(!registered(bad, owner, bad, true), "{bad}");
    }
    assert!(dedicated("HexScope-x"));
    assert!(dedicated(&format!("HexScope-{}", "x".repeat(63))));
    assert!(!dedicated(&format!("HexScope-{}", "x".repeat(64))));
}

#[test]
fn dedicated_install_names() {
    let owner = "LolHelper.Archive.1";
    let dir = r"\\?\D:\游戏 工具\LolHelper-QA_1";
    let loc = r"d:\游戏 工具\lolhelper-qa_1\";
    assert!(registered(dir, owner, loc, true));
    assert!(registered(r"D:\LolHelper", owner, r"D:\LolHelper", true));
    assert!(!registered(dir, owner, loc, false));
    assert!(!registered(dir, "LolHelper.Archive.10", loc, true));
    for bad in [
        r"\\host\share\LolHelper",
        r"\\?\UNC\host\share\LolHelper",
        r"D:LolHelper",
        r"..\LolHelper",
        r"D:\..\LolHelper",
        r"D:\.\LolHelper",
        r"D:\bad \LolHelper",
        r"D:\\LolHelper",
        r"D:\LolHelper-fake.",
        r"D:\LolHelper-甲",
        r"D:\LolHelper-1:ads",
        "",
    ] {
        assert!(!registered(bad, owner, bad, true));
    }
    for other in [
        r"C:\游戏 工具\LolHelper-QA_1",
        r"D:\游戏工具\LolHelper-QA_1",
        r"D:\游戏 工具\LolHelper-QA_12",
    ] {
        assert!(!registered(dir, owner, other, true));
    }
    assert!(dedicated("LOLHELPER"));
    assert!(dedicated("lolHelper-Test_1-a"));
    assert!(dedicated(&format!("LolHelper-{}", "x".repeat(63))));
    assert!(!dedicated(&format!("LolHelper-{}", "x".repeat(64))));
    for bad in [
        "other",
        "LolHelper-",
        "LolHelper2",
        "LolHelper-a.b",
        "LolHelper-a/b",
        "LolHelper-a ",
    ] {
        assert!(!dedicated(bad));
    }
}
#[cfg(any(windows, test))]
fn installer_result(code: Option<i32>) -> Outcome<()> {
    match code {
        Some(0) => Ok(()),
        Some(1) => Err("install"),
        Some(2) => Err("recovery"),
        _ => Err("pending"),
    }
}
// The apply helper already reserves 2 for uncertain termination.
#[cfg(any(windows, test))]
fn apply_error(code: &str) -> i32 {
    match code {
        "pending" => 2,
        "recovery" => 3,
        _ => 1,
    }
}
#[cfg(any(windows, test))]
fn apply_result(code: u32) -> Outcome<()> {
    match code {
        0 => Ok(()),
        1 => Err("install"),
        3 => Err("recovery"),
        _ => Err("pending"),
    }
}
#[cfg(any(test, windows))]
fn apply_file(dir: &Path, seq: &str) -> std::path::PathBuf {
    dir.join(format!("Update-{seq}")).join("Update.exe")
}
#[cfg(windows)]
pub use update::run;
#[cfg(windows)]
mod update {
    use super::*;
    use ring::rand::{SecureRandom, SystemRandom};
    use std::{
        ffi::c_void,
        os::windows::{
            fs::{MetadataExt, OpenOptionsExt},
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
        process::Command,
        ptr::null_mut as nil,
    };
    type H = *mut c_void;
    const V: &str = env!("LOLHELPER_GH_VERSION");
    const SEQ: &str = env!("LOLHELPER_GH_SEQUENCE");
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> H;
        fn CreateDirectoryW(path: *const u16, sa: *const Security) -> i32;
        fn CreateFileW(
            path: *const u16,
            access: u32,
            share: u32,
            sa: *const Security,
            creation: u32,
            flags: u32,
            template: H,
        ) -> H;
        fn CreateMutexW(sa: H, own: i32, name: *const u16) -> H;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> H;
        fn QueryFullProcessImageNameW(h: H, flags: u32, path: *mut u16, n: *mut u32) -> i32;
        fn WaitForSingleObject(h: H, ms: u32) -> u32;
        fn GetExitCodeProcess(h: H, code: *mut u32) -> i32;
        fn CreateFileMappingW(
            file: H,
            sa: *const Security,
            protect: u32,
            hi: u32,
            lo: u32,
            name: *const u16,
        ) -> H;
        fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> H;
        fn MapViewOfFile(h: H, access: u32, hi: u32, lo: u32, size: usize) -> H;
        fn UnmapViewOfFile(p: H) -> i32;
        fn ReadProcessMemory(h: H, p: H, out: *mut u8, n: usize, read: *mut usize) -> i32;
        fn LocalFree(p: H) -> H;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            s: *const u16,
            revision: u32,
            sd: *mut H,
            size: *mut u32,
        ) -> i32;
        fn GetSecurityInfo(
            h: H,
            kind: u32,
            info: u32,
            owner: *mut H,
            group: H,
            acl: *mut H,
            sacl: H,
            sd: *mut H,
        ) -> u32;
        fn OpenProcessToken(process: H, access: u32, token: *mut H) -> i32;
        fn GetTokenInformation(token: H, class: u32, data: H, size: u32, needed: *mut u32) -> i32;
        fn EqualSid(a: H, b: H) -> i32;
        fn ConvertSidToStringSidW(sid: H, text: *mut H) -> i32;
        fn GetAce(acl: H, index: u32, ace: *mut H) -> i32;
        fn IsWellKnownSid(sid: H, kind: i32) -> i32;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn IsUserAnAdmin() -> i32;
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    fn random() -> Outcome<String> {
        let mut id = [0; 16];
        SystemRandom::new().fill(&mut id).map_err(|_| "install")?;
        Ok(hex(&id))
    }
    fn handle(h: H) -> Outcome<OwnedHandle> {
        if h.is_null() {
            Err("unsupported")
        } else {
            Ok(unsafe { OwnedHandle::from_raw_handle(h) })
        }
    }
    #[repr(C)]
    struct Security {
        length: u32,
        descriptor: H,
        inherit: i32,
    }
    impl Security {
        fn new(sddl: &str) -> Outcome<Self> {
            let mut descriptor = nil();
            if unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide(sddl).as_ptr(),
                    1,
                    &mut descriptor,
                    nil(),
                )
            } == 0
            {
                return Err("unsupported");
            }
            Ok(Self {
                length: std::mem::size_of::<Self>() as u32,
                descriptor,
                inherit: 0,
            })
        }
    }
    impl Drop for Security {
        fn drop(&mut self) {
            unsafe {
                LocalFree(self.descriptor);
            }
        }
    }
    // TOKEN_USER includes the SID in the caller's aligned buffer.
    struct User(Box<[usize; 12]>);
    impl User {
        fn current() -> Outcome<Self> {
            let mut token = nil();
            let mut user = Self(Box::new([0; 12]));
            unsafe {
                if OpenProcessToken(GetCurrentProcess(), 8, &mut token) == 0 {
                    return Err("unsupported");
                }
                let token = handle(token)?;
                let mut size = 0;
                if GetTokenInformation(
                    token.as_raw_handle(),
                    1,
                    user.0.as_mut_ptr().cast(),
                    std::mem::size_of_val(&*user.0) as u32,
                    &mut size,
                ) == 0
                {
                    return Err("unsupported");
                }
            }
            Ok(user)
        }
        fn sid(&self) -> H {
            self.0[0] as H
        }
        fn security(&self) -> Outcome<Security> {
            unsafe {
                let mut raw = nil();
                if ConvertSidToStringSidW(self.sid(), &mut raw) == 0 {
                    return Err("unsupported");
                }
                let mut sid = String::new();
                let mut p = raw.cast::<u16>();
                while *p != 0 {
                    sid.push(*p as u8 as char);
                    p = p.add(1);
                }
                LocalFree(raw);
                Security::new(&format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{sid})"))
            }
        }
    }
    fn protected(file: &fs::File, user: Option<&User>) -> bool {
        unsafe {
            let (mut owner, mut acl, mut sd) = (nil(), nil(), nil());
            if GetSecurityInfo(
                file.as_raw_handle(),
                1,
                5,
                &mut owner,
                nil(),
                &mut acl,
                nil(),
                &mut sd,
            ) != 0
            {
                return false;
            }
            let trusted = |sid: H| {
                !sid.is_null()
                    && (IsWellKnownSid(sid, 22) != 0
                        || IsWellKnownSid(sid, 26) != 0
                        || user.is_some_and(|u| EqualSid(sid, u.sid()) != 0))
            };
            let ok = trusted(owner)
                && !acl.is_null()
                && *acl.cast::<u16>().add(2) != 0
                && (0..u32::from(*acl.cast::<u16>().add(2))).all(|i| {
                    let mut ace = nil();
                    if GetAce(acl, i, &mut ace) == 0 {
                        return false;
                    }
                    match *ace.cast::<u8>() {
                        1 => true,
                        0 => {
                            *ace.cast::<u32>().add(1) & !0x1200a9 == 0
                                || trusted(ace.cast::<u8>().add(8).cast())
                        }
                        _ => false,
                    }
                });
            LocalFree(sd);
            ok
        }
    }
    fn pin(dir: &Path, user: Option<&User>) -> Outcome<Vec<fs::File>> {
        let mut pins = vec![];
        for p in dir
            .ancestors()
            .filter(|p| p.parent().is_some())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            let f = fs::File::options()
                .access_mode(if p == dir { 0x20080 } else { 128 })
                .share_mode(3)
                .custom_flags(0x02200000)
                .open(p)
                .map_err(|_| "unsupported")?;
            if f.metadata().map_err(|_| "unsupported")?.file_attributes() & 0x410 != 16
                || (p == dir && !protected(&f, user))
            {
                return Err("unsupported");
            }
            pins.push(f);
        }
        Ok(pins)
    }
    fn single_link(file: &fs::File) -> bool {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetFileInformationByHandle(file: H, info: *mut u32) -> i32;
        }
        // BY_HANDLE_FILE_INFORMATION.nNumberOfLinks at byte offset 40.
        let mut info = [0u32; 13];
        (unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) != 0 })
            && info[10] == 1
    }
    fn files(dir: &Path, updater: Option<u64>, user: Option<&User>) -> Outcome<()> {
        let update = updater.map(|seq| format!("Update-{seq}.exe"));
        for name in ["LolHelper.exe", "app.exe"]
            .into_iter()
            .chain(update.as_deref())
        {
            let path = dir.join(name);
            let f = fs::File::options()
                .read(true)
                .custom_flags(0x00200000)
                .open(&path)
                .map_err(|_| "unsupported")?;
            if f.metadata().map_err(|_| "unsupported")?.file_attributes() & 0x410 != 0
                || !single_link(&f)
                || !protected(&f, user)
            {
                return Err("unsupported");
            }
        }
        Ok(())
    }
    fn identity(dir: &Path) -> Outcome<(String, u64)> {
        let pair = custom_install(dir, true).ok_or("unsupported")?;
        let user = User::current()?;
        let user = Some(&user);
        files(dir, Some(pair.1), user)?;
        let seq = pair.1;
        let folder = dir.join(format!("Update-{seq}"));
        let _pins = pin(&folder, user)?;
        let fixed = format!(r"Update-{seq}\Update.exe");
        let hash = |name: &str| -> Outcome<_> {
            let mut f = fs::File::options()
                .read(true)
                .custom_flags(0x00200000)
                .open(dir.join(name))
                .map_err(|_| "unsupported")?;
            if f.metadata().map_err(|_| "unsupported")?.file_attributes() & 0x410 != 0
                || !single_link(&f)
                || !protected(&f, user)
            {
                return Err("unsupported");
            }
            let mut ctx = digest::Context::new(&digest::SHA256);
            let mut buf = [0; 16384];
            loop {
                let n = f.read(&mut buf).map_err(|_| "unsupported")?;
                if n == 0 {
                    break;
                }
                ctx.update(&buf[..n]);
            }
            Ok(ctx.finish())
        };
        let launcher = hash("LolHelper.exe")?;
        if launcher.as_ref() != hash(&format!("Update-{seq}.exe"))?.as_ref()
            || launcher.as_ref() != hash(&fixed)?.as_ref()
        {
            return Err("changed");
        }
        Ok((pair.0, pair.1))
    }
    fn current(dir: &Path, seq: u64) -> Outcome<()> {
        if identity(dir)? != (V.to_owned(), seq) {
            return Err("changed");
        }
        Ok(())
    }
    fn parent(dir: &Path, pid: u32) -> Outcome<OwnedHandle> {
        #[link(name = "ntdll")]
        extern "system" {
            fn NtQueryInformationProcess(
                h: H,
                class: u32,
                out: *mut usize,
                len: u32,
                ret: *mut u32,
            ) -> i32;
        }
        let mut basic = [0usize; 6];
        let mut path = [0u16; 32768];
        let mut len = path.len() as u32;
        unsafe {
            if NtQueryInformationProcess(
                -1isize as H,
                0,
                basic.as_mut_ptr(),
                std::mem::size_of_val(&basic) as u32,
                nil(),
            ) != 0
                || basic[5] != pid as usize
            {
                return Err("cancel");
            }
            let h = handle(OpenProcess(0x101000, 0, pid))?;
            if QueryFullProcessImageNameW(h.as_raw_handle(), 0, path.as_mut_ptr(), &mut len) == 0
                || !same_path(
                    &String::from_utf16_lossy(&path[..len as usize]),
                    dir.join("app.exe").to_str().ok_or("unsupported")?,
                )
                || WaitForSingleObject(h.as_raw_handle(), 0) != 258
            {
                return Err("cancel");
            }
            Ok(h)
        }
    }
    fn exited(h: &OwnedHandle, ms: u32) -> Outcome<u32> {
        unsafe {
            let mut code = 0;
            if WaitForSingleObject(h.as_raw_handle(), ms) != 0
                || GetExitCodeProcess(h.as_raw_handle(), &mut code) == 0
            {
                return Err("timeout");
            }
            Ok(code)
        }
    }
    fn mapping(id: &str) -> Vec<u16> {
        wide(&format!("Local\\LolHelper-{id}"))
    }
    fn publish(r: &Release, data: &[u8], id: &str) -> Outcome<(OwnedHandle, usize)> {
        let size = 68 + r.raw.len() + data.len();
        let security = Security::new("D:P(A;;GA;;;OW)")?;
        let name = mapping(id);
        unsafe {
            let raw = CreateFileMappingW(-1isize as H, &security, 4, 0, size as u32, name.as_ptr());
            let exists = std::io::Error::last_os_error().raw_os_error() == Some(183);
            let h = handle(raw)?;
            if exists {
                return Err("busy");
            }
            let p = MapViewOfFile(raw, 2, 0, 0, size);
            if p.is_null() {
                return Err("install");
            }
            let mut out = std::slice::from_raw_parts_mut(p.cast::<u8>(), size);
            for bytes in [
                &(r.raw.len() as u32).to_le_bytes()[..],
                &r.sig,
                &r.raw,
                data,
            ] {
                out.write_all(bytes).unwrap()
            }
            UnmapViewOfFile(p);
            Ok((h, size))
        }
    }
    fn receive(id: &str, size: usize) -> Outcome<Vec<u8>> {
        if id.len() != 32
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || !(69..=MAX as usize + 4164).contains(&size)
        {
            return Err("unsupported");
        }
        unsafe {
            let h = handle(OpenFileMappingW(4, 0, mapping(id).as_ptr()))?;
            let p = MapViewOfFile(h.as_raw_handle(), 4, 0, 0, size);
            if p.is_null() {
                return Err("verify");
            }
            let mut data = vec![0; size];
            let mut read = 0;
            // Copy untrusted shared memory once. Never parse a mutable shared view.
            let ok = ReadProcessMemory(-1isize as H, p, data.as_mut_ptr(), size, &mut read);
            UnmapViewOfFile(p);
            if ok == 0 || read != size {
                return Err("verify");
            }
            Ok(data)
        }
    }
    fn start_apply(dir: &Path, id: &str, size: usize, wanted: &str) -> Outcome<()> {
        let mut child = Command::new(apply_file(dir, SEQ));
        child
            .current_dir(dir)
            .arg("--apply")
            .arg(id)
            .arg(size.to_string())
            .arg(wanted);
        if is_prerelease(wanted) {
            child.arg("--include-rc");
        }
        let mut child = child.spawn().map_err(|_| "install")?;
        let status = child.wait().map_err(|_| "pending")?;
        apply_result(status.code().ok_or("pending")? as u32)
    }
    fn apply(dir: &Path, seq: u64, key: &[u8; 32], args: &[String]) -> Outcome<()> {
        let (args, include_rc) = options(args);
        let [_, id, size, wanted] = args else {
            return Err("unsupported");
        };
        if !include_rc && is_prerelease(wanted) {
            return Err("unsupported");
        }
        let packet = receive(id, size.parse().map_err(|_| "unsupported")?)?;
        let (m, data) = unpack(&packet, key)?;
        confirmed(&m, V, seq, wanted)?;
        current(dir, seq)?;
        let stage = dir.join(format!(".lh-{}", random()?));
        let user = User::current()?;
        let security = user.security()?;
        if unsafe {
            CreateDirectoryW(
                wide(stage.to_str().ok_or("unsupported")?).as_ptr(),
                &security,
            )
        } == 0
        {
            return Err("install");
        }
        let path = stage.join(SETUP);
        let result = (|| {
            let _stage_pins = pin(&stage, Some(&user))?;
            // GENERIC_WRITE, no sharing, CREATE_NEW.
            let raw = unsafe {
                CreateFileW(
                    wide(path.to_str().ok_or("unsupported")?).as_ptr(),
                    0x40000000,
                    0,
                    &security,
                    1,
                    0x80,
                    nil(),
                )
            };
            if raw == -1isize as H {
                return Err("install");
            }
            let mut f = unsafe { fs::File::from_raw_handle(raw) };
            f.write_all(data)
                .and_then(|_| f.sync_all())
                .map_err(|_| "install")?;
            drop(f);
            let locked = fs::File::options()
                .read(true)
                .share_mode(1)
                .custom_flags(0x00200000)
                .open(&path)
                .map_err(|_| "install")?;
            if locked
                .metadata()
                .map_err(|_| "unsupported")?
                .file_attributes()
                & 0x410
                != 0
                || !single_link(&locked)
                || !protected(&locked, Some(&user))
            {
                return Err("unsupported");
            }
            validate(&m, &bounded(&locked, m.size).ok_or("verify")?).map_err(|_| "verify")?;
            current(dir, seq)?;
            let mut child = Command::new(&path)
                .current_dir(&stage)
                .arg("/S")
                .spawn()
                .map_err(|_| "install")?;
            // Keep the file lock and directory pins until NSIS definitely exits.
            let status = child.wait().map_err(|_| "pending")?;
            installer_result(status.code())?;
            if identity(dir)? != (m.version, m.sequence) {
                return Err("install");
            }
            Ok(())
        })();
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir(stage);
        result
    }
    fn line(msg: &str) -> Outcome<()> {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{msg}")
            .and_then(|_| out.flush())
            .map_err(|_| "cancel")
    }
    fn coordinate(dir: &Path, seq: u64, key: [u8; 32], args: &[String]) -> Outcome<()> {
        let (args, include_rc) = options(args);
        if args == ["--check-update"] {
            let r = discover(key, V, seq, None, include_rc, Http)?;
            return match check_status(&r.manifest, V, seq) {
                Status::Current => line("CURRENT"),
                Status::Skipped => line(&format!("AVAILABLE {}", r.manifest.version)),
                _ => Err("changed"),
            };
        }
        let (pid, wanted) = install_args(args, include_rc)?;
        let app = parent(dir, pid)?;
        let mutex_name = wide(r"Global\LolHelper.Archive.Update.x64");
        let lock = unsafe { CreateMutexW(nil(), 0, mutex_name.as_ptr()) };
        let exists = std::io::Error::last_os_error().raw_os_error() == Some(183);
        let _lock = handle(lock).map_err(|_| "busy")?;
        if exists {
            return Err("busy");
        }
        let r = discover(key, V, seq, Some(wanted), include_rc, Http)?;
        let data = download(&r.manifest, Http)?;
        let id = random()?;
        let (_mapping, size) = publish(&r, &data, &id)?;
        drop(data);
        current(dir, seq)?;
        if unsafe { WaitForSingleObject(app.as_raw_handle(), 0) } != 258 {
            return Err("cancel");
        }
        line("READY")?;
        // READY is the only response on this path. The reader may already be gone.
        if !matches!(
            timed(Duration::from_secs(30), || {
                Some(permission(std::io::stdin()))
            }),
            Some(Ok(()))
        ) {
            return Ok(());
        }
        match exited(&app, 30000) {
            Ok(0) => (),
            _ => {
                win::message("应用未正常退出，更新已取消。请稍后重试。", 0);
                return Ok(());
            }
        }
        let result = current(dir, seq)
            .and_then(|_| start_apply(dir, &id, size, wanted))
            .and_then(|_| {
                if identity(dir)? == (r.manifest.version, r.manifest.sequence) {
                    Ok(())
                } else {
                    Err("install")
                }
            });
        if let Err(code) = result {
            if code == "pending" {
                win::message(
                    "无法确认安装程序是否已退出。请等待安装结束后手动启动应用。",
                    0,
                );
                return Ok(());
            }
            if code == "recovery" || (code != "cancel" && current(dir, seq).is_err()) {
                win::message("安装未完整恢复，请从官方发布页下载完整安装包修复。", 0);
                return Ok(());
            }
            win::message(
                if code == "cancel" {
                    "已取消更新，将重新启动原版本。"
                } else {
                    "未能确认更新成功。请关闭其他实例后重试，将尝试启动已安装的版本。"
                },
                0,
            );
        }
        if identity(dir).is_err()
            || Command::new(dir.join("LolHelper.exe"))
                .current_dir(dir)
                .env("LOLHELPER_SKIP_UPDATE_ONCE", "1")
                .spawn()
                .is_err()
        {
            win::message("无法重新启动，请从官方发布页下载完整安装包修复。", 0);
        }
        Ok(())
    }
    fn dispatch(args: &[String]) -> Outcome<()> {
        let exe = std::env::current_exe().map_err(|_| "unsupported")?;
        let seq = SEQ.parse::<u64>().map_err(|_| "unsupported")?;
        let name = exe.file_name().ok_or("unsupported")?;
        let parent = exe.parent().ok_or("unsupported")?;
        let fixed = name.eq_ignore_ascii_case("Update.exe");
        let root = if fixed {
            if parent.file_name() != Some(std::ffi::OsStr::new(&format!("Update-{seq}"))) {
                return Err("unsupported");
            }
            parent.parent().ok_or("unsupported")?
        } else {
            parent
        };
        let dir = Path::new(drive_dir(root.to_str().ok_or("unsupported")?).ok_or("unsupported")?);
        let (_, _, per_user) = custom_install(dir, false).ok_or("unsupported")?;
        let user = per_user.then(User::current).transpose()?;
        let _pins = pin(dir, user.as_ref())?;
        let _helper_pins = fixed.then(|| pin(parent, user.as_ref())).transpose()?;
        if args.is_empty() && name.eq_ignore_ascii_case("LolHelper.exe") {
            // Startup still authenticates the installation and both product executables.
            files(dir, None, user.as_ref())?;
            if !layout(&exe, |path| {
                custom_install(path, false) == Some((V.to_owned(), seq, per_user))
            }) {
                return Err("changed");
            }
            command(dir, dir, seq, Status::Unchecked)
                .env("LOLHELPER_GH_VERSION", V)
                .env("LOLHELPER_GH_SEQUENCE", SEQ)
                .spawn()
                .map_err(|_| "install")?;
            return Ok(());
        }
        if !per_user || !fixed || seq == 0 || version(V).is_none() {
            return Err("unsupported");
        }
        current(dir, seq)?;
        if installation_probe(args) {
            return line("OK");
        }
        let encoded = env!("LOLHELPER_GH_PUBKEY_HEX");
        if encoded.len() != 64 || !encoded.is_ascii() {
            return Err("unsupported");
        }
        let mut key = [0; 32];
        for (i, b) in key.iter_mut().enumerate() {
            *b = u8::from_str_radix(&encoded[i * 2..i * 2 + 2], 16).map_err(|_| "unsupported")?
        }
        if unsafe { IsUserAnAdmin() != 0 } {
            return Err("unsupported");
        }
        if args.first().is_some_and(|s| s == "--apply") {
            return apply(dir, seq, &key, args);
        }
        coordinate(dir, seq, key, args)
    }
    pub fn run() -> Option<()> {
        let args: Vec<_> = std::env::args_os()
            .skip(1)
            .map(|a| a.into_string().unwrap_or_default())
            .collect();
        if let Err(code) = dispatch(&args) {
            if args.is_empty() {
                return None;
            }
            if args[0] == "--apply" {
                std::process::exit(apply_error(code))
            }
            let _ = line(&format!("ERROR {code}"));
            if args[0] == "--check-installation" {
                std::process::exit(1);
            }
        }
        Some(())
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn rc_contract() {
        let ordered = [
            "0.2.4",
            "0.2.5",
            "0.2.6",
            "0.2.7",
            "0.2.8-alpha.1",
            "0.2.8-alpha.65534.65534",
            "0.2.8-beta.1",
            "0.2.8-beta.2",
            "0.2.8-beta.2.1",
            "0.2.8-rc.1",
            "0.2.8-rc.2",
            "0.2.8-rc.10",
            "0.2.8",
            "0.2.9-rc.1",
            "0.3.0-rc.1",
            "0.3.0",
            "0.3.1-beta.1",
            "0.3.1-beta.4",
            "0.3.1-beta.10",
        ];
        for p in ordered.windows(2) {
            assert!(version(p[0]).unwrap() < version(p[1]).unwrap());
        }
        assert!(version("65535.65535.65535-rc.65534").is_some());
        for v in [
            "0.3.1-alpha.01",
            "0.3.1-beta.1.01",
            "0.3.1-alpha.65535",
            "0.3.1-beta.1.65535",
            "65536.0.0",
            "0.65536.0",
            "0.0.65536",
            "0.2.8-rc.65535",
            "0.2.8-rc.0",
            "0.2.8-rc.01",
            "0.2.8-rc.+1",
            "0.2.8-rc.18446744073709551616",
            "0.2.8-RC.1",
            "v0.2.8-rc.1",
            "0.2.8-rc.1.0",
            "0.2.8-rc.8.01",
            "0.2.8-rc.8.65535",
            "0.2.8-rc.8.+1",
            "0.2.8-rc.8.１",
            "0.2.8-rc.8.",
            "0.2.8-rc.8.1.2",
        ] {
            assert!(version(v).is_none());
        }
        let parse = |s: &str| {
            let a = s.split_whitespace().map(String::from).collect::<Vec<_>>();
            let (args, rc) = options(&a);
            install_args(args, rc).is_ok()
        };
        for v in ["0.3.0-rc.10", "0.3.1-beta.1", "0.4.0-alpha.1"] {
            assert!(version(v).unwrap() > version("0.3.0-rc.9").unwrap());
            assert!(!parse(&format!("--install-update 1 {v}")));
            assert!(parse(&format!("--install-update 1 {v} --include-rc")));
        }
        assert!(version("0.2.8-rc.65534.65534").is_some());
        assert!(!parse("--install-update 1 0.2.8-rc.8.1"));
        assert!(parse("--install-update 1 0.2.8-rc.8.1 --include-rc"));
        assert!(!parse("--install-update 1 0.2.8-rc.1"));
        assert!(parse("--install-update 1 0.2.8-rc.1 --include-rc"));
        assert!(!parse(
            "--install-update 1 0.2.8-rc.1 --include-rc --include-rc"
        ));
        assert_eq!(
            Source::RcHint.url("Cargo.toml").unwrap(),
            "https://cnb.cool/leawron/HexScope/-/git/raw/rc/crates/app/Cargo.toml"
        );
        assert!(!Source::Api(1).redirect(&Url::parse(HINT).unwrap(), "releases"));
        assert_eq!(
            github_rc(|_, _, _, _| Ok(vec![]), Instant::now()),
            Err("timeout")
        );
    }
    #[test]
    fn rc_pages() {
        let entry = serde_json::json!({"draft":false,"prerelease":true,"tag_name":"v0.2.8-rc.2"});
        let page = serde_json::to_vec(&vec![entry; PER_PAGE]).unwrap();
        let full = page.clone();
        assert_eq!(
            github_rc(move |_, _, _, _| Ok(full.clone()), Instant::now() + STARTUP),
            Err("incomplete")
        );
        #[derive(Clone)]
        struct Pages(u8);
        impl Request for Pages {
            fn fetch(&self, src: Source, _: &'static str, _: u64, _: Instant) -> Outcome<Response> {
                let Source::Api(index) = src else { panic!() };
                assert!(index <= self.0);
                let mut entries = vec![serde_json::Value::Null; PER_PAGE];
                entries[0] = serde_json::json!({});
                entries[1] = serde_json::json!({"draft":"false","prerelease":true,"tag_name":"v9.0.0-alpha.1"});
                entries[2] = serde_json::json!({"draft":false,"prerelease":true,
                    "tag_name":format!("v0.3.1-beta.{index}.1")});
                Ok((serde_json::to_vec(&entries).unwrap(), index < self.0))
            }
        }
        assert_eq!(
            github_rc(Pages(MAX_PAGES + 1), Instant::now() + STARTUP),
            Err("incomplete")
        );
        let partial = page.clone();
        assert_eq!(
            github_rc(
                move |src, _, _, _| match src {
                    Source::Api(1) => Ok(partial.clone()),
                    _ => Err("network"),
                },
                Instant::now() + STARTUP
            ),
            Err("incomplete")
        );
        for pages in [4, 5, MAX_PAGES] {
            let best = github_rc(Pages(pages), Instant::now() + STARTUP).unwrap();
            assert_eq!(best, format!("0.3.1-beta.{pages}.1"));
        }
        let tag = github_rc(
            move |src, _, _, _| match src {
                Source::Api(1) => Ok(page.clone()),
                Source::Api(2) => Ok(br#"[
{"draft":true,"prerelease":true,"tag_name":"v0.2.8-rc.11"},
{"draft":false,"prerelease":false,"tag_name":"v0.2.8-rc.12"},
{"draft":false,"prerelease":true,"tag_name":"0.2.8-rc.13"},
{"draft":false,"prerelease":true,"tag_name":"v0.2.8-rc.10"}]"#
                    .to_vec()),
                _ => Err("network"),
            },
            Instant::now() + STARTUP,
        );
        assert_eq!(tag.as_deref(), Ok("0.2.8-rc.10"));
    }
    #[test]
    fn rc_selection() {
        use signature::KeyPair;
        let signer = signature::Ed25519KeyPair::from_seed_unchecked(&[18; 32]).unwrap();
        let key = signer.public_key().as_ref().try_into().unwrap();
        let rc = "0.2.8-rc.8.10";
        let old = "0.2.7";
        let stable = "0.2.8";
        let run = |installed: &'static str,
                   main: &'static str,
                   enabled,
                   wanted: Option<&str>,
                   fault: &'static str| {
            let signed = |v, n| {
                let raw=serde_json::to_vec(&serde_json::json!({"schema":1,"product":"lolhelper","target":"windows-x86_64","version":v,"sequence":n,"size":3,"sha256":"0".repeat(64)})).unwrap();
                let sig = signer.sign(&raw).as_ref().to_vec();
                (raw, sig)
            };
            let a = signed(
                if fault == "cross" { rc } else { main },
                if main == old { 7 } else { 10 },
            );
            let newer = signed(stable, 10);
            let b = signed(
                if fault == "tag" { "0.2.8-rc.8.2" } else { rc },
                if fault == "seq" { 7 } else { 9 },
            );
            let hint = |v: &str| format!("[package]\nname=\"app\"\nversion=\"{v}\"").into_bytes();
            discover(
                key,
                installed,
                if installed == "0.2.8-rc.8.2" { 8 } else { 7 },
                wanted,
                enabled,
                move |src, name, _, _| {
                    let pair =
                        match src {
                            Source::Hint if fault == "stable" => return Err("network"),
                            Source::Hint => return Ok(hint(main)),
                            Source::RcHint if fault == "slow" => {
                                std::thread::sleep(Duration::from_millis(40));
                                return Err("timeout");
                            }
                            Source::RcHint if fault == "fallback" => return Err("network"),
                            Source::RcHint => return Ok(hint(rc)),
                            Source::Api(1) if fault == "fallback" => return Ok(
                                br#"[{"draft":false,"prerelease":true,"tag_name":"v0.2.8-rc.8.10"},
                                {"draft":false,"prerelease":true,"tag_name":"v0.2.8-rc.8.2"},
                                {"draft":false,"prerelease":true,"tag_name":"v0.2.8-rc.9.01"}]"#
                                    .to_vec(),
                            ),
                            Source::Cnb(v) if v == main => &a,
                            Source::Github(v) | Source::Cnb(v) if v == rc => &b,
                            Source::Latest if fault == "newer" => &newer,
                            Source::Latest if matches!(fault, "cross" | "older" | "bad") => &a,
                            _ => return Err("network"),
                        };
                    Ok(if name == JSON {
                        pair.0.clone()
                    } else if fault == "bad" || fault == "sig" && pair.0 == b.0 {
                        vec![0; 64]
                    } else {
                        pair.1.clone()
                    })
                },
            )
            .map(|r| r.manifest.version)
        };
        for fault in ["", "stable", "fallback"] {
            assert_eq!(run(old, old, true, Some(rc), fault).as_deref(), Ok(rc));
        }
        assert_eq!(
            run(old, old, true, Some("0.2.8-rc.8.2"), ""),
            Err("changed")
        );
        for fault in ["tag", "seq", "sig", "slow"] {
            assert_eq!(run(old, old, true, None, fault).as_deref(), Ok(old));
        }
        assert_eq!(run(old, old, false, None, "").as_deref(), Ok(old));
        assert!(run(old, old, false, None, "cross").is_err());
        assert_eq!(run(rc, stable, false, None, "").as_deref(), Ok(stable));
        assert_eq!(run(old, stable, true, None, "").as_deref(), Ok(stable));
        assert_eq!(run(old, stable, true, Some(rc), ""), Err("changed"));
        assert!(run(rc, old, false, None, "").is_err());
        let first = "0.2.8-rc.8.2";
        assert_eq!(run(first, old, false, None, "older").as_deref(), Ok(old));
        assert_eq!(run(first, old, true, None, "older").as_deref(), Ok(rc));
        assert_eq!(run(first, old, false, None, "newer").as_deref(), Ok(stable));
        assert_eq!(run(first, old, false, Some(old), "older"), Err("changed"));
        assert_eq!(run(rc, old, false, None, "older"), Err("changed"));
        assert_eq!(run(first, old, false, None, "bad"), Err("verify"));
        assert_eq!(run(first, old, false, None, ""), Err("network"));
    }

    use super::*;
    #[test]
    fn channel_order() {
        use signature::KeyPair;
        use std::sync::{Arc, Mutex};
        let signer = signature::Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap();
        let key = signer.public_key().as_ref().try_into().unwrap();
        let pair = |v: &str, seq: u64| {
            let raw=serde_json::to_vec(&serde_json::json!({"schema":1,"product":"lolhelper","target":"windows-x86_64","version":v,"sequence":seq,"size":3,"sha256":hex(digest::digest(&digest::SHA256,b"abc").as_ref())})).unwrap();
            let sig = signer.sign(&raw).as_ref().to_vec();
            (raw, sig)
        };
        let current = "0.2.7";
        let next = "0.2.8";
        for (tag, v, seq, wanted, fault, expected) in [
            (current, current, 7, None, "", 7),
            (current, current, 8, None, "", 8),
            (next, next, 8, Some(next), "", 8),
            (current, current, 7, None, "offline", 9),
            (current, next, 8, None, "", 9),
            ("0.2.6", "0.2.6", 10, None, "", 9),
            (current, current, 6, None, "", 9),
            ("0.2.9", "0.2.9", 10, Some(next), "", 0),
            (next, next, 8, None, "signature", 9),
            (next, next, 8, None, "split", 0),
            (next, next, 8, Some("0.2.9"), "", 0),
        ] {
            let trace = Arc::new(Mutex::new(Vec::new()));
            let log = trace.clone();
            let c = pair(v, seq);
            let g = pair(next, 9);
            let result = discover(
                key,
                current,
                7,
                wanted,
                false,
                move |src: Source, name, _, end| {
                    log.lock().unwrap().push((src.clone(), name, end));
                    let p = match src {
                        Source::Hint if fault == "offline" => return Err("network"),
                        Source::Hint => {
                            return Ok(
                                format!("[package]\nname=\"app\"\nversion=\"{tag}\"").into_bytes()
                            )
                        }
                        Source::Cnb(_) if name == SIG && matches!(fault, "signature" | "split") => {
                            return Ok(vec![0; 64])
                        }
                        Source::Cnb(_) => &c,
                        Source::Latest if fault == "split" && name == JSON => return Ok(vec![]),
                        Source::Latest if fault == "split" => &c,
                        Source::Latest => &g,
                        _ => return Err("unsupported"),
                    };
                    Ok(if name == JSON {
                        p.0.clone()
                    } else {
                        p.1.clone()
                    })
                },
            );
            assert_eq!(
                result.map(|r| r.manifest.sequence).unwrap_or(0),
                expected,
                "{fault} {v}"
            );
            let log = trace.lock().unwrap();
            assert_eq!(log[0].0, Source::Hint);
            let split = if fault == "offline" { 1 } else { 3 };
            assert_eq!(
                log.len(),
                split
                    + if matches!(expected, 7 | 8) || (wanted.is_some() && expected == 0) {
                        0
                    } else {
                        2
                    }
            );
            for (source, _, deadline) in &log[1..split] {
                assert_eq!(source, &Source::Cnb(tag.into()));
                assert_eq!(*deadline, log[0].2)
            }
            for (source, _, deadline) in &log[split..] {
                assert_eq!(source, &Source::Latest);
                assert_eq!(*deadline - log[0].2, Duration::from_secs(10))
            }
        }
        let m: Manifest = serde_json::from_slice(&pair(next, 8).0).unwrap();
        for (first, last) in [("abc", ""), ("ab", "abc"), ("bad", "abc"), ("bad", "bad")] {
            let trace = Arc::new(Mutex::new(Vec::new()));
            let log = trace.clone();
            let result = download(&m, move |src: Source, name, limit, end: Instant| {
                log.lock()
                    .unwrap()
                    .push((src.url(name)?, limit, end, Instant::now()));
                Ok(if matches!(src, Source::Cnb(_)) {
                    first
                } else {
                    last
                }
                .as_bytes()
                .to_vec())
            });
            assert_eq!(result.is_ok(), last != "bad");
            let log = trace.lock().unwrap();
            assert_eq!(log.len(), if first == "abc" { 1 } else { 2 });
            assert!(log[0].0.starts_with("https://cnb.cool/"));
            if log.len() == 2 {
                assert!(log[1].0.starts_with("https://github.com/"));
                assert!(log[1].2 >= log[0].3 + TRANSFER);
                assert!(log[0].2 <= log[0].3 + Duration::from_secs(75));
            }
            assert!(log.iter().all(|(url, n, ..)| url
                .ends_with("/download/v0.2.8/HexScope-Setup-x64.exe")
                && *n == 3));
        }
    }
    #[test]
    fn app_manifest_hint() {
        let manifest = include_bytes!("../../../crates/app/Cargo.toml");
        let expected = option_env!("LOLHELPER_GH_VERSION").unwrap_or_else(|| {
            std::str::from_utf8(manifest)
                .unwrap()
                .lines()
                .find_map(|line| line.strip_prefix("version=\""))
                .and_then(|v| v.strip_suffix('"'))
                .unwrap()
        });
        assert_eq!(hint(manifest).as_deref(), Some(expected));
    }
    #[test]
    fn channel_boundaries() {
        let header = "[package]\nname=\"app\"\nversion=\"0.2.7\"";
        assert_eq!(hint(header.as_bytes()).as_deref(), Some("0.2.7"));
        for extra in [
            "[package]",
            "version=\"1.2.3\"",
            "name=\"app\"",
            "[dependencies]\n[package]",
            "x=1",
        ] {
            assert!(hint(format!("{header}\n{extra}").as_bytes()).is_none());
        }
        for bad in ["1.2", "01.2.3", "1.2.3/..", "1.2.3?x", "1.2.3-beta"] {
            assert!(hint(header.replace("0.2.7", bad).as_bytes()).is_none());
            assert!(Source::Cnb(bad.into()).url(JSON).is_err());
        }
        let c = Source::Cnb("0.2.7".into());
        assert!(c.url("../manifest.json").is_err());
        assert!(Source::Latest.url(SETUP).is_err());
        let ok = Url::parse("https://asset.cnb.cool/assets/a/b").unwrap();
        assert!(c.redirect(&ok, SIG));
        assert!(!Source::Latest.redirect(&ok, SIG));
        assert!(!Source::Hint.redirect(&ok, SIG));
        for bad in [
            "http://asset.cnb.cool/assets/a/b",
            "https://asset.cnb.cool.evil/assets/a/b",
            "https://asset.cnb.cool/assets/a/b?x",
            "https://asset.cnb.cool/assets/a/b/c",
            "https://asset.cnb.cool/assets/a/%2f",
            "https://asset.cnb.cool/assets//b",
            "https://objects.githubusercontent.com/github-production-release-asset/a/b",
        ] {
            assert!(!c.redirect(&Url::parse(bad).unwrap(), JSON))
        }
        assert_eq!(remaining(Instant::now()), Err("timeout"));
        assert_eq!(
            bounded_fetch(
                |_, _, _, _| {
                    std::thread::sleep(Duration::from_millis(80));
                    Ok(vec![])
                },
                Source::Hint,
                "Cargo.toml",
                HINT_LIMIT,
                Instant::now() + Duration::from_millis(5)
            ),
            Err("timeout")
        );
    }

    #[test]
    fn apply_uses_fixed_filename_in_installed_sequence_directory() {
        let root = Path::new("Program Files").join("测试 HexScope");
        for seq in ["19000001", "20000001"] {
            let file = apply_file(&root, seq);
            assert_eq!(file.file_name().unwrap(), "Update.exe");
            assert_eq!(file, root.join(format!("Update-{seq}")).join("Update.exe"));
            assert_ne!(file, root.join(format!("Update-{seq}.exe")));
        }
    }

    #[test]
    fn installer_exit_propagation() {
        for (status, expected) in [
            (Some(0), Ok(())),
            (Some(1), Err("install")),
            (Some(2), Err("recovery")),
            (Some(-1), Err("pending")),
            (None, Err("pending")),
        ] {
            let exit = installer_result(status).err().map_or(0, apply_error);
            assert_eq!(apply_result(exit as u32), expected);
        }
        assert_eq!(apply_result(2), Err("pending"));
        assert_eq!(apply_result(u32::MAX), Err("pending"));
    }
    #[test]
    fn offline_probe_arguments() {
        let flag = String::from("--check-installation");
        assert!(installation_probe(std::slice::from_ref(&flag)));
        assert!(!installation_probe(&[flag, "C:\\other".into()]));
        assert!(!installation_probe(&["--check-update".into()]));
        assert!(!installation_probe(&[]));
    }
    #[test]
    fn launcher_layout() {
        let root = std::env::temp_dir().join(format!("gh-launch-layout-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("lolhelper-QA_1");
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("LOLHELPER.EXE");
        fs::write(&exe, b"test").unwrap();
        assert!(!layout(&exe, |_| false));
        assert!(!layout(&exe, |candidate| candidate == dir));
        fs::write(dir.join("app.exe"), b"test").unwrap();
        assert!(layout(&exe, |candidate| candidate == dir));
        assert!(!layout(&exe, |candidate| candidate == root));
        assert!(!layout(&exe, |_| false));
        assert!(!layout(&dir.join("other.exe"), |_| true));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn startup_limits() {
        assert!(TRANSFER >= Duration::from_secs(120));
        assert!((12..=20).contains(&STARTUP.as_secs()));
        assert!(matches!(
            check(
                [0; 32],
                Source::Latest,
                Instant::now() + STARTUP,
                |_, _, _, _| Err("network")
            ),
            Err("network")
        ));
        assert!(matches!(
            check(
                [0; 32],
                Source::Latest,
                Instant::now() + STARTUP,
                |_, _, _, _| Ok(vec![])
            ),
            Err("verify")
        ));
    }
    #[test]
    fn strict_arguments() {
        let parse = |s: &str| {
            install_args(
                &s.split_whitespace().map(String::from).collect::<Vec<_>>(),
                false,
            )
            .map(|x| x.0)
        };
        assert_eq!(parse("--install-update 42 0.2.3"), Ok(42));
        for bad in [
            "--install-update 0 0.2.3",
            "--install-update 01 0.2.3",
            "--install-update 1 01.2.3",
            "--install-update 1 0.2.3 /S",
            "--apply 3 1.2.3",
        ] {
            assert!(parse(bad).is_err())
        }
    }
    #[test]
    fn handoff() {
        assert_eq!(permission(&b"GO\n"[..]), Ok(()));
        for bad in ["", "GO", "GO\r\n", "GO\nX", "NO\n"] {
            assert_eq!(permission(bad.as_bytes()), Err("cancel"))
        }
    }
    #[test]
    fn consent() {
        let m:Manifest=serde_json::from_str(r#"{"schema":1,"product":"lolhelper","target":"windows-x86_64","version":"0.2.3","sequence":7,"size":3,"sha256":""}"#).unwrap();
        assert!(confirmed(&m, "0.2.2", 6, "0.2.3").is_ok());
        for (v, seq, want) in [
            ("0.2.2", 6, "0.2.4"),
            ("0.2.4", 6, "0.2.3"),
            ("0.2.2", 7, "0.2.3"),
        ] {
            assert_eq!(confirmed(&m, v, seq, want), Err("changed"))
        }
    }
    #[test]
    fn signed_transfer() {
        use signature::{Ed25519KeyPair, KeyPair};
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let key = pair.public_key().as_ref().try_into().unwrap();
        let raw = format!(
            r#"{{"schema":1,"product":"lolhelper","target":"windows-x86_64","version":"0.2.3","sequence":7,"size":3,"sha256":"{}"}}"#,
            hex(digest::digest(&digest::SHA256, b"abc").as_ref())
        );
        let mut packet = [
            &(raw.len() as u32).to_le_bytes()[..],
            pair.sign(raw.as_bytes()).as_ref(),
            raw.as_bytes(),
            b"abc",
        ]
        .concat();
        assert_eq!(unpack(&packet, key).unwrap().1, b"abc");
        for i in [0, 4, 68, packet.len() - 1] {
            packet[i] ^= 1;
            assert!(unpack(&packet, key).is_err());
            packet[i] ^= 1;
        }
        assert!(unpack(&packet[..3], key).is_err());
    }
    #[test]
    fn redirects() {
        let ok = |s: &str| allowed(&Url::parse(s).unwrap(), SETUP);
        assert!(ok(
            "https://github.com/LeaWron/HexScope/releases/download/v0.2.4/HexScope-Setup-x64.exe"
        ));
        assert!(ok(
            "https://release-assets.githubusercontent.com/github-production-release-asset/1/id?q=x"
        ));
        assert!(ok("https://objects.githubusercontent.com/github-production-release-asset-2e65be/1/id?token=x"));
        assert!(!ok(
            "https://github.com/LeaWron/LolHelper/releases/download/v0.2.4/HexScope-Setup-x64.exe"
        ));
        assert!(!ok(
            "https://github.com/LeaWron/HexScope/releases/download/v0.2.4/LolHelper-Setup-x64.exe"
        ));
        for bad in ["http://release-assets.githubusercontent.com/github-production-release-asset/1/id","https://github.com/LeaWron/HexScope/releases/download/v1/app.exe","https://github.com/other/HexScope/releases/download/v1/HexScope-Setup-x64.exe","https://release-assets.githubusercontent.com.evil.test/github-production-release-asset/1/id"]{assert!(!ok(bad))}
    }
    #[test]
    fn package() {
        let mut m = Manifest {
            schema: 1,
            product: "lolhelper".into(),
            target: "windows-x86_64".into(),
            version: "0.2.0".into(),
            sequence: 2,
            size: 3,
            sha256: hex(digest::digest(&digest::SHA256, b"abc").as_ref()),
        };
        assert!(validate(&m, b"abc").is_ok());
        assert!(validate(&m, b"abd").is_err());
        assert!(validate(&m, b"ab").is_err());
        assert_eq!(applicable(&m, "0.2.0", 1), Status::Skipped);
        assert_eq!(check_status(&m, "0.3.0-rc.1", 3), Status::Current);
        assert_eq!(applicable(&m, "0.3.0-rc.1", 3), Status::NoUpdate);
        assert_eq!(check_status(&m, "0.3.0-rc.1", 1), Status::NoUpdate);
        assert_eq!(applicable(&m, "0.3.0", 1), Status::NoUpdate);
        assert_eq!(applicable(&m, "0.2.0", 2), Status::Current);
        m.version = "0.2.8-rc.8.10".into();
        let data = download(&m, |source: Source, name, _, _| {
            assert!(source
                .url(name)?
                .ends_with("/download/v0.2.8-rc.8.10/HexScope-Setup-x64.exe"));
            Ok(if matches!(source, Source::Cnb(_)) {
                b"bad"
            } else {
                b"abc"
            }
            .to_vec())
        });
        assert_eq!(data, Ok(b"abc".to_vec()));

        let chain = [
            "0.2.8-rc.7",
            "0.2.8-rc.8",
            "0.2.8-rc.8.1",
            "0.2.8-rc.8.2",
            "0.2.8-rc.8.10",
            "0.2.8-rc.9",
            "0.2.8",
        ];
        for pair in chain.windows(2) {
            let (old, new) = (pair[0], pair[1]);
            m.version = new.into();
            assert!(confirmed(&m, old, 1, new).is_ok());
            assert!(confirmed(&m, old, 2, new).is_err());
            assert!(confirmed(&m, old, 3, new).is_err());
            m.version = old.into();
            assert_eq!(applicable(&m, new, 1), Status::NoUpdate);
        }
    }
}
