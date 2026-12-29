#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(all(windows, packed)), allow(dead_code))]
use reqwest::{blocking::Client, redirect::Policy, Url};
use ring::{digest, signature};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, ToSocketAddrs},
    path::{Path, PathBuf},
    time::Duration,
};
mod tailscale;
const TAIL_IP: Option<&str> = option_env!("LOLHELPER_TAILSCALE_IP");
const FEEDS: Option<&str> = option_env!("LOLHELPER_FEED_URLS");

#[cfg(packed)]
fn embedded() -> Bundle {
    Bundle {
        raw: include_bytes!(concat!(env!("LOLHELPER_FEED_DIR"), "/manifest.json")).to_vec(),
        sig: include_bytes!(concat!(env!("LOLHELPER_FEED_DIR"), "/manifest.sig")).to_vec(),
        app: include_bytes!(concat!(env!("LOLHELPER_FEED_DIR"), "/app.exe")).to_vec(),
    }
}

const MAX: u64 = 256 * 1024 * 1024;
#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u8,
    product: String,
    target: String,
    version: String,
    sequence: u64,
    size: u64,
    sha256: String,
}
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Alpha(u16, u16),
    Beta(u16, u16),
    Rc(u16, u16),
    Stable,
}
fn version(s: &str) -> Option<([u64; 3], Stage)> {
    let (s, stage) = match s.split_once('-') {
        Some((base, suffix)) => {
            let (channel, suffix) = suffix.split_once('.')?;
            let number = |part: &str| {
                let n = part.parse::<u16>().ok()?;
                ((1..=65534).contains(&n) && n.to_string() == part).then_some(n)
            };
            let (n, revision) = match suffix.split_once('.') {
                Some((n, m)) => (number(n)?, number(m)?),
                None => (number(suffix)?, 0),
            };
            let stage = match channel {
                "alpha" => Stage::Alpha(n, revision),
                "beta" => Stage::Beta(n, revision),
                "rc" => Stage::Rc(n, revision),
                _ => return None,
            };
            (base, stage)
        }
        None => (s, Stage::Stable),
    };
    let mut parts = s.split('.');
    let mut result = [0; 3];
    for n in &mut result {
        let part = parts.next()?;
        *n = part.parse().ok()?;
        if *n > 65535 || n.to_string() != part {
            return None;
        }
    }
    parts.next().is_none().then_some((result, stage))
}

impl Manifest {
    fn advances(&self, old: &Self) -> bool {
        self.sequence > old.sequence
            && self.sha256 != old.sha256
            && matches!((version(&self.version),version(&old.version)),(Some(a),Some(b)) if a>=b)
    }
}
fn hex(data: &[u8]) -> String {
    data.iter().map(|x| format!("{x:02x}")).collect()
}
fn verify(key: &[u8], raw: &[u8], sig: &[u8]) -> Option<Manifest> {
    if raw.len() > 4096 {
        return None;
    }
    signature::UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(raw, sig)
        .ok()?;
    let m: Manifest = serde_json::from_slice(raw).ok()?;
    (m.schema == 1
        && m.product == "lolhelper"
        && m.target == "windows-x86_64"
        && version(&m.version).is_some()
        && m.sequence > 0
        && (1..=MAX).contains(&m.size)
        && m.sha256.len() == 64
        && m.sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    .then_some(m)
}
struct Bundle {
    raw: Vec<u8>,
    sig: Vec<u8>,
    app: Vec<u8>,
}
impl Bundle {
    fn check(&self, key: &[u8]) -> Option<Manifest> {
        let m = verify(key, &self.raw, &self.sig)?;
        (m.size == self.app.len() as u64
            && hex(digest::digest(&digest::SHA256, &self.app).as_ref()) == m.sha256)
            .then_some(m)
    }
}
fn bounded(r: impl Read, n: u64) -> Option<Vec<u8>> {
    let mut v = vec![];
    r.take(n + 1).read_to_end(&mut v).ok()?;
    (v.len() as u64 <= n).then_some(v)
}
fn launch_status(
    status: Status,
    index: usize,
    highest: u64,
    expected: Option<&Manifest>,
    actual: &Manifest,
) -> Status {
    if index > 0 || actual.sequence < highest {
        Status::Fallback
    } else if expected.is_some_and(|m| m != actual) {
        Status::Unchecked
    } else {
        status
    }
}
fn local(dir: &Path, key: &[u8]) -> Option<Manifest> {
    observed_local(dir, key, |_| {})
}
fn observed_local(dir: &Path, key: &[u8], observe: impl FnOnce(u64)) -> Option<Manifest> {
    let read = |name: &str, n| bounded(fs::File::open(dir.join(name)).ok()?, n);
    let raw = read("manifest.json", 4096)?;
    let sig = read("manifest.sig", 64)?;
    let m = verify(key, &raw, &sig)?;
    observe(m.sequence);
    Bundle {
        raw,
        sig,
        app: read("app.exe", m.size)?,
    }
    .check(key)
}
fn install(root: &Path, key: &[u8], b: &Bundle, old: Option<&Manifest>) -> Option<PathBuf> {
    let m = b.check(key)?;
    if old.is_some_and(|x| !m.advances(x)) {
        return None;
    }
    let dest = root.join(m.sequence.to_string());
    let mut nonce = [0; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce).ok()?;
    let id = hex(&nonce);
    let tmp = root.join(format!(".stage-{id}"));
    fs::create_dir(&tmp).ok()?;
    let result = (|| {
        for (n, data) in [
            ("app.exe", &b.app),
            ("manifest.json", &b.raw),
            ("manifest.sig", &b.sig),
        ] {
            let mut f = fs::File::create_new(tmp.join(n)).ok()?;
            f.write_all(data).ok()?;
            f.sync_all().ok()?;
        }
        local(&tmp, key)?;
        if dest.try_exists().ok()? {
            // Quarantine only a recognizable, damaged copy of this exact release.
            if !repair::safe(&dest) || local(&dest, key).is_some() {
                return None;
            }
            let mut matches = 0;
            for entry in fs::read_dir(&dest).ok()? {
                let e = entry.ok()?;
                if !e.file_type().ok()?.is_file() || !repair::safe(&e.path()) {
                    return None;
                }
                let expected = match e.file_name().to_str()? {
                    "manifest.json" => &b.raw,
                    "manifest.sig" => &b.sig,
                    "app.exe" => &b.app,
                    _ => return None,
                };
                if bounded(fs::File::open(e.path()).ok()?, expected.len() as u64).as_ref()
                    == Some(expected)
                {
                    matches += 1;
                }
            }
            if matches < 2 {
                return None;
            }
            let backup = root.join(format!(".damaged-{}-{id}", m.sequence));
            fs::rename(&dest, &backup).ok()?;
            if fs::rename(&tmp, &dest).is_err() {
                let _ = fs::rename(backup, &dest);
                return None;
            }
        } else {
            fs::rename(&tmp, &dest).ok()?;
        }
        Some(dest)
    })();
    if result.is_none() {
        let _ = fs::remove_dir_all(tmp);
    }
    result
}
fn label(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn direct(builder: reqwest::blocking::ClientBuilder) -> reqwest::blocking::ClientBuilder {
    builder.no_proxy().redirect(Policy::none())
}
fn client(base: &str) -> Option<Client> {
    configured_client(base, TAIL_IP, FEEDS)
}
fn configured_client(base: &str, ip: Option<&str>, feeds: Option<&str>) -> Option<Client> {
    let u = Url::parse(base).ok()?;
    if !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || u.as_str() != base
    {
        return None;
    }
    let host = u.host_str()?;
    let builder = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .connect_timeout(Duration::from_secs(1));
    if let Some(ip) = ip {
        if feeds != Some(base) || !tailscale::valid(ip, base) {
            return None;
        }
        return direct(builder).build().ok();
    }
    if u.scheme() == "https" && host == "github.com" && u.port().is_none() {
        let parts: Vec<_> = u.path().split('/').collect();
        if !matches!(parts.as_slice(),["",owner,repo,"releases","latest","download"] if label(owner)&&label(&repo.replace('.',"-")))
        {
            return None;
        }
        return builder
            .https_only(true)
            .redirect(Policy::custom(|a| {
                let u = a.url();
                if a.previous().len() == 1
                    && u.scheme() == "https"
                    && u.port().is_none()
                    && u.host_str() == Some("release-assets.githubusercontent.com")
                {
                    a.follow()
                } else {
                    a.stop()
                }
            }))
            .build()
            .ok();
    }
    if u.scheme() != "http" || u.port() != Some(18742) || !label(&u.path()[1..]) {
        return None;
    }
    let builder = builder.redirect(Policy::none());
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return ip.is_private().then(|| builder.build().ok())?;
    }
    if !label(host.strip_suffix(".local")?) {
        return None;
    }
    let addr = (host, 18742)
        .to_socket_addrs()
        .ok()?
        .find(|a| matches!(a.ip(),std::net::IpAddr::V4(ip) if ip.is_private()))?;
    builder.resolve(host, addr).build().ok()
}
mod repair;
const PROBE: Duration = Duration::from_secs(5);
const TRANSFER: Duration = Duration::from_secs(120);
struct Offer {
    client: Client,
    base: String,
    raw: Vec<u8>,
    sig: Vec<u8>,
    size: u64,
}
#[derive(Debug, PartialEq)]
enum Failure {
    Download,
    Integrity,
    Storage,
}
impl Failure {
    fn message(&self) -> &'static str {
        match self {
            Self::Download => "更新下载超时或中断。将启动本地版本，下次启动时可重试。",
            Self::Integrity => "更新文件长度或签名校验失败，已拒绝更新。将启动本地版本。",
            Self::Storage => "无法保存更新，请检查磁盘空间和写入权限。将启动本地版本。",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Unchecked,
    Current,
    NoUpdate,
    Skipped,
    CheckFailed,
    InstallFailed,
    Updated,
    Fallback,
}

fn app_command(
    root: &Path,
    dir: &Path,
    actual: &Manifest,
    status: Status,
) -> std::process::Command {
    command(root, dir, actual.sequence, status)
}
fn command(root: &Path, dir: &Path, sequence: u64, status: Status) -> std::process::Command {
    let code = match status {
        Status::Unchecked => "unchecked",
        Status::Current => "current",
        Status::NoUpdate => "no_update",
        Status::Skipped => "skipped",
        Status::CheckFailed => "check_failed",
        Status::InstallFailed => "install_failed",
        Status::Updated => "updated",
        Status::Fallback => "fallback",
    };
    let mut cmd = std::process::Command::new(dir.join("app.exe"));
    cmd.current_dir(root)
        .env("LOLHELPER_UPDATE_STATUS", format!("v1:{sequence}:{code}"));
    cmd
}

enum Probe<T> {
    Available(T),
    Current,
    NoUpdate,
}

fn classify<T>(m: &Manifest, old: &Manifest, offer: impl FnOnce() -> T) -> Probe<T> {
    if m.advances(old) {
        Probe::Available(offer())
    } else if m == old {
        Probe::Current
    } else {
        Probe::NoUpdate
    }
}

// Keep looking for an offer even when an earlier mirror failed or matched.
fn first_offer<T>(results: impl Iterator<Item = Option<Probe<T>>>) -> Option<Probe<T>> {
    let mut result = None;
    let mut failed = false;
    for item in results {
        match item {
            Some(Probe::Available(_)) => return item,
            None => failed = true,
            Some(Probe::NoUpdate) => result = item,
            Some(Probe::Current) if result.is_none() => result = item,
            _ => {}
        }
    }
    if failed {
        None
    } else {
        result
    }
}

fn resolve<T>(
    result: Option<Probe<T>>,
    confirm: impl FnOnce() -> bool,
    install: impl FnOnce(T) -> Option<PathBuf>,
) -> (Option<PathBuf>, Status) {
    match result {
        None => (None, Status::CheckFailed),
        Some(Probe::Current) => (None, Status::Current),
        Some(Probe::NoUpdate) => (None, Status::NoUpdate),
        Some(Probe::Available(_)) if !confirm() => (None, Status::Skipped),
        Some(Probe::Available(offer)) => match install(offer) {
            Some(dir) => (Some(dir), Status::Updated),
            None => (None, Status::InstallFailed),
        },
    }
}
fn probe(base: &str, key: &[u8], old: &Manifest) -> Option<Probe<Offer>> {
    probe_with(client(base)?, base, key, old)
}
fn probe_with(client: Client, base: &str, key: &[u8], old: &Manifest) -> Option<Probe<Offer>> {
    let base = base.trim_end_matches('/');
    let get = |name: &str, n| {
        let r = client.get(format!("{base}/{name}")).send().ok()?;
        (r.status() == 200).then(|| bounded(r, n))?
    };
    let raw = get("manifest.json", 4096)?;
    let sig = get("manifest.sig", 64)?;
    let m = verify(key, &raw, &sig)?;
    Some(classify(&m, old, || Offer {
        client,
        base: base.into(),
        raw,
        sig,
        size: m.size,
    }))
}
impl Offer {
    fn download(self) -> Option<Bundle> {
        let r = self
            .client
            .get(format!("{}/app.exe", self.base))
            .timeout(TRANSFER)
            .send()
            .ok()?;
        if r.status() != 200 {
            return None;
        }
        let mut app = Vec::new();
        r.take(self.size + 1).read_to_end(&mut app).ok()?;
        Some(Bundle {
            raw: self.raw,
            sig: self.sig,
            app,
        })
    }
}
fn apply(root: &Path, key: &[u8], old: &Manifest, b: Option<Bundle>) -> Result<PathBuf, Failure> {
    let b = b.ok_or(Failure::Download)?;
    b.check(key)
        .filter(|m| m.advances(old))
        .ok_or(Failure::Integrity)?;
    install(root, key, &b, Some(old)).ok_or(Failure::Storage)
}
fn timed<T: Send + 'static>(
    limit: Duration,
    job: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(job());
        })
        .ok()?;
    rx.recv_timeout(limit).ok()?
}
#[cfg(feature = "github")]
mod github;
#[cfg(windows)]
mod win;
#[cfg(feature = "github")]
fn main() {
    #[cfg(windows)]
    if github::run().is_none() {
        win::message("无法启动安装目录中的 app.exe，请重新安装。", 0);
    }
}
#[cfg(not(feature = "github"))]
fn main() {
    #[cfg(all(windows, packed))]
    if win::run().is_none() {
        win::message(
            "无法验证或安装 LolHelper，请检查安装包、目录权限及桌面同名文件。",
            0,
        );
    }
    #[cfg(all(windows, not(packed)))]
    win::message("未打包，无法安装或启动。", 0);
    #[cfg(not(windows))]
    eprintln!("仅支持 Windows x64");
}
#[cfg(test)]
mod tests {
    use super::*;
    use signature::{Ed25519KeyPair, KeyPair};
    fn pair() -> Ed25519KeyPair {
        let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap()
    }
    fn sample(k: &Ed25519KeyPair, seq: u64, product: &str, app: &[u8]) -> Bundle {
        let raw=serde_json::to_vec(&serde_json::json!({"schema":1,"product":product,"version":"0.1.0","target":"windows-x86_64","sequence":seq,"size":app.len(),"sha256":hex(digest::digest(&digest::SHA256,app).as_ref())})).unwrap();
        Bundle {
            sig: k.sign(&raw).as_ref().to_vec(),
            raw,
            app: app.to_vec(),
        }
    }
    #[test]
    fn display_results() {
        let k = pair();
        let build = |seq, body: &[u8]| {
            sample(&k, seq, "lolhelper", body)
                .check(k.public_key().as_ref())
                .unwrap()
        };
        let old = build(7, b"old");
        let check = |m: &Manifest| Some(classify(m, &old, || ()));
        let available = || check(&build(8, b"new"));
        let result =
            |probe, yes, ok: bool| resolve(probe, || yes, |_| ok.then(|| PathBuf::from("8"))).1;
        let mut downgrade = build(9, b"other");
        downgrade.version = "0.0.9".into();
        let failed = first_offer([check(&old), None].into_iter());
        let success = first_offer([None, check(&old), available()].into_iter());
        let new = build(8, b"new");
        for (status, actual, fallback, want) in [
            (Status::Unchecked, &old, false, "v1:7:unchecked"),
            (
                result(check(&old), false, false),
                &old,
                false,
                "v1:7:current",
            ),
            (
                result(check(&build(8, b"old")), false, false),
                &old,
                false,
                "v1:7:no_update",
            ),
            (
                result(check(&build(6, b"misc")), false, false),
                &old,
                false,
                "v1:7:no_update",
            ),
            (
                result(check(&downgrade), false, false),
                &old,
                false,
                "v1:7:no_update",
            ),
            (
                result(failed, false, false),
                &old,
                false,
                "v1:7:check_failed",
            ),
            (
                result(available(), false, true),
                &old,
                false,
                "v1:7:skipped",
            ),
            (
                result(available(), true, false),
                &old,
                false,
                "v1:7:install_failed",
            ),
            (result(success, true, true), &new, false, "v1:8:updated"),
            (Status::Updated, &old, true, "v1:7:fallback"),
            (Status::Current, &old, true, "v1:7:fallback"),
        ] {
            let cmd = app_command(
                Path::new("."),
                Path::new("fixture"),
                actual,
                launch_status(status, usize::from(fallback), 0, None, actual),
            );
            assert_eq!(
                cmd.get_envs().collect::<Vec<_>>(),
                vec![(
                    std::ffi::OsStr::new("LOLHELPER_UPDATE_STATUS"),
                    Some(std::ffi::OsStr::new(want))
                )]
            );
        }
    }
    #[test]
    fn tampering() {
        let k = pair();
        let key = k.public_key().as_ref();
        let mut b = sample(&k, 1, "lolhelper", b"test");
        assert!(b.check(key).is_some());
        assert!(b.check(pair().public_key().as_ref()).is_none());
        b.app[0] ^= 1;
        assert!(b.check(key).is_none());
        b.app[0] ^= 1;
        b.sig[0] ^= 1;
        assert!(b.check(key).is_none());
        b.sig[0] ^= 1;
        b.raw.push(b' ');
        assert!(b.check(key).is_none());
    }
    #[test]
    fn invalid() {
        let k = pair();
        let key = k.public_key().as_ref();
        assert!(verify(key, &[], &[]).is_none());
        for b in [
            sample(&k, 1, "other", b"a"),
            sample(&k, 0, "lolhelper", b"a"),
            sample(&k, 2, "lolhelper", b""),
        ] {
            assert!(b.check(key).is_none())
        }
    }
    #[test]
    fn rollback() {
        let k = pair();
        let key = k.public_key().as_ref();
        let root = std::env::temp_dir().canonicalize().unwrap().join(hex(key));
        fs::create_dir(&root).unwrap();
        let old = install(&root, key, &sample(&k, 2, "lolhelper", b"a"), None).unwrap();
        let m = local(&old, key).unwrap();
        let update =
            |n, data: &[u8]| install(&root, key, &sample(&k, n, "lolhelper", data), Some(&m));
        assert!(update(1, b"x").is_none());
        assert!(update(2, b"x").is_none());
        assert!(update(3, b"a").is_none());
        fs::create_dir(root.join("3")).unwrap();
        fs::write(root.join("3/block"), b"x").unwrap();
        assert!(update(3, b"b").is_none());
        let new = update(4, b"b").unwrap();
        fs::write(new.join("app.exe"), b"c").unwrap();
        let mut highest = 0;
        assert!(observed_local(&new, key, |n| highest = n).is_none());
        assert_eq!(highest, 4);
        assert_eq!(
            launch_status(Status::Current, 0, highest, Some(&m), &m),
            Status::Fallback
        );
        assert_eq!(
            launch_status(Status::Updated, 1, 0, None, &m),
            Status::Fallback
        );
        assert_eq!(
            launch_status(Status::Updated, 0, 2, None, &m),
            Status::Updated
        );
        let mut changed = m.clone();
        changed.size += 1;
        assert_eq!(
            launch_status(Status::Current, 0, 2, Some(&changed), &m),
            Status::Unchecked
        );
        fs::create_dir(root.join(format!(".stage-{}", std::process::id()))).unwrap();
        fs::write(new.join("user"), b"keep").unwrap();
        assert!(update(4, b"b").is_none());
        fs::remove_file(new.join("user")).unwrap();
        assert_eq!(update(4, b"b").unwrap(), new);
        assert!(fs::read_dir(&root).unwrap().flatten().any(|e| e
            .file_name()
            .to_string_lossy()
            .starts_with(".damaged-4-")
            && fs::read(e.path().join("app.exe")).unwrap() == b"c"));
        assert!(update(4, b"b").is_none());
        fs::remove_file(new.join("manifest.sig")).unwrap();
        assert!(update(4, b"b").is_some());
        assert_eq!(local(&old, key).unwrap().sequence, 2);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn signed_versions() {
        let k = pair();
        let key = k.public_key().as_ref();
        let root = std::env::temp_dir().canonicalize().unwrap().join(hex(key));
        fs::create_dir(&root).unwrap();
        let bundle = |v: &str, n, data: &[u8]| {
            let mut b = sample(&k, n, "lolhelper", data);
            let mut j: serde_json::Value = serde_json::from_slice(&b.raw).unwrap();
            j["version"] = v.into();
            b.raw = serde_json::to_vec(&j).unwrap();
            b.sig = k.sign(&b.raw).as_ref().to_vec();
            b
        };
        let mut old = sample(&k, 1, "lolhelper", b"a").check(key).unwrap();
        for v in ["0.1", "0.01.1", "0.1.+1", "0.1.1-beta", "1.2.3.4", "0.0.9"] {
            assert!(install(&root, key, &bundle(v, 2, b"b"), Some(&old)).is_none());
        }
        for (v, n) in [
            ("0.1.0", 2),
            ("0.1.1", 3),
            ("0.2.0", 4),
            ("0.10.0", 5),
            ("1.0.0", 6),
        ] {
            let dir = install(&root, key, &bundle(v, n, &[n as u8]), Some(&old)).unwrap();
            old = local(&dir, key).unwrap();
            assert_eq!(old.version, v);
            assert!(install(&root, key, &bundle("2.0.0", n, b"x"), Some(&old)).is_none());
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn update_errors() {
        assert_eq!(PROBE.as_secs(), 5);
        assert_eq!(TRANSFER.as_secs(), 120);
        let k = pair();
        let key = k.public_key().as_ref();
        let old = sample(&k, 1, "lolhelper", b"a").check(key).unwrap();
        let root = std::env::temp_dir()
            .join(format!("missing-{}", std::process::id()))
            .join("absent");
        let check = |b| apply(&root, key, &old, b).unwrap_err();
        assert_eq!(check(None), Failure::Download);
        let mut b = sample(&k, 2, "lolhelper", b"bb");
        b.app.pop();
        assert_eq!(check(Some(b)), Failure::Integrity);
        assert_eq!(
            check(Some(sample(&k, 2, "lolhelper", b"bb"))),
            Failure::Storage
        );
    }
    #[test]
    fn offline_timeout() {
        assert_eq!(timed(Duration::from_secs(1), || None::<u8>), None);
        assert_eq!(
            timed(Duration::from_millis(2), || {
                std::thread::sleep(Duration::from_millis(80));
                Some(1)
            }),
            None
        );
    }
    #[test]
    fn deny_external() {
        for u in [
            "",
            "http://127.0.0.1:18742/a",
            "http://192.0.2.1:18742/a",
            "http://198.51.100.23:18742/a/b",
            "https://github.com:8443/x/y/releases/latest/download",
            "https://github.com/x/y/releases/download",
            "https://example.org/x/y/releases/latest/download",
        ] {
            assert!(client(u).is_none())
        }
    }

    #[cfg(packed)]
    #[test]
    fn embedded_signature() {
        let h = env!("LOLHELPER_PUBKEY_HEX");
        let key: Vec<_> = (0..64)
            .step_by(2)
            .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
            .collect();
        let mut b = embedded();
        assert!(b.check(&key).is_some());
        b.sig[0] ^= 1;
        assert!(b.check(&key).is_none());
    }
    #[test]
    fn direct_policy() {
        // Inspect the locked reqwest builder without making any requests.
        let builder = Client::builder().proxy(reqwest::Proxy::all("http://proxy.invalid").unwrap());
        assert!(format!("{builder:?}").contains("proxies"));
        let config = format!("{:?}", direct(builder));
        assert!(!config.contains("proxies"));
        assert!(config.contains("Policy(None)"));
    }
    #[test]
    fn pinned_feed() {
        // Synthetic CGNAT and RFC 1918 fixtures. No requests are sent.
        let addresses = [1, 2].map(|n| Ipv4Addr::new(100, 64, 0, n).to_string());
        let [ip, other_ip] = addresses.each_ref().map(String::as_str);
        let private = Ipv4Addr::new(192, 168, 255, 254).to_string();
        let url = format!("http://{ip}:18742/{}", "x".repeat(32));
        let pinned = Some(ip);
        assert!(configured_client(&url, pinned, Some(&url)).is_some());
        assert!(configured_client(&url, None, Some(&url)).is_none());
        assert!(configured_client(&url, Some(other_ip), Some(&url)).is_none());
        let lan = &format!("http://{private}:18742/a");
        assert!(configured_client(lan, None, None).is_some());
        for other in [
            lan.to_owned(),
            format!("{url};{lan}"),
            url.replace(ip, other_ip),
            url.replace("http:", "https:"),
            url.replace(ip, "proxy.local"),
            url.replace("18742", "80"),
            format!("{url}?redirect=a"),
            "https://github.com/a/b/releases/latest/download".into(),
        ] {
            assert!(configured_client(&other, pinned, Some(&other)).is_none());
            assert!(configured_client(&other, pinned, Some(&url)).is_none());
        }
        for bad in ["100.63.255.255", "100.128.0.0", private.as_str(), ""] {
            assert!(!tailscale::valid(bad, &url.replace(ip, bad)));
        }
    }
    #[test]
    fn loopback_transfer() {
        use std::net::TcpListener;
        let k = pair();
        let key = k.public_key().as_ref();
        let old = sample(&k, 1, "lolhelper", b"a").check(key).unwrap();
        let client = || {
            direct(Client::builder().no_proxy().timeout(Duration::from_secs(4)))
                .build()
                .unwrap()
        };
        for delay in [0, 5683] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let b = sample(&k, 2, "lolhelper", &vec![42; 23205888]);
            let server = std::thread::spawn(move || {
                for (i, data) in [b.raw, b.sig, b.app].into_iter().enumerate() {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut buf = [0; 1024];
                    assert!(stream.read(&mut buf).unwrap() > 0);
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len()
                    )
                    .unwrap();
                    if i == 2 {
                        std::thread::sleep(Duration::from_millis(delay));
                    }
                    stream.write_all(&data).unwrap();
                }
            });
            let Some(Probe::Available(offer)) = probe_with(client(), &base, key, &old) else {
                panic!()
            };
            let start = std::time::Instant::now();
            let result = timed(TRANSFER, move || offer.download()).unwrap();
            eprintln!("transfer {:?}", start.elapsed());
            assert!(start.elapsed() >= Duration::from_millis(delay));
            assert!(result.check(key).is_some());
            server.join().unwrap();
            assert!(probe_with(client(), &base, key, &old).is_none());
        }
    }
}
