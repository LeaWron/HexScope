use super::*;
const SETUP: &str = "LolHelper-Setup-x64.exe";
const BASE: &str = "https://github.com/LeaWron/LolHelper/releases/latest/download/";
const INVALID: &str = "更新清单签名或格式无效，已拒绝更新。";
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
                && p[..5] == ["", "LeaWron", "LolHelper", "releases", "download"]
                && !p[5].is_empty()
                && p[5]
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                && p[6] == name
        }
        Some("release-assets.githubusercontent.com") => {
            url.path().starts_with("/github-production-release-asset/")
        }
        _ => false,
    }
}
fn fetch(name: &'static str, limit: u64, timeout: Duration) -> Option<Vec<u8>> {
    if !matches!(name, "manifest.json" | "manifest.sig" | SETUP) {
        return None;
    }
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .timeout(timeout)
        .redirect(Policy::custom(move |a| {
            if a.previous().len() < 5 && allowed(a.url(), name) {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()
        .ok()?;
    let r = client.get(format!("{BASE}{name}")).send().ok()?;
    if r.status() != 200 || !allowed(r.url(), name) {
        return None;
    }
    bounded(r, limit)
}
const STARTUP: Duration = Duration::from_secs(3);
fn check(
    key: [u8; 32],
    request: fn(&'static str, u64, Duration) -> Option<Vec<u8>>,
) -> Option<Result<Manifest, &'static str>> {
    let (tx, rx) = std::sync::mpsc::channel();
    for (name, limit) in [("manifest.json", 4096), ("manifest.sig", 64)] {
        let tx = tx.clone();
        std::thread::Builder::new()
            .spawn(move || {
                let _ = tx.send((name, request(name, limit, STARTUP)));
            })
            .ok()?;
    }
    drop(tx);
    let (name, first) = rx.recv().ok()?;
    let first = first?;
    let second = rx.recv().ok()?.1?;
    let (raw, sig) = if name == "manifest.json" {
        (first, second)
    } else {
        (second, first)
    };
    Some(verify(&key, &raw, &sig).ok_or(INVALID))
}
fn applicable(m: &Manifest, v: &str, seq: u64) -> Status {
    if m.sequence == seq && m.version == v {
        Status::Current
    } else if m.sequence > seq && version(&m.version) >= version(v) {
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
#[cfg(windows)]
fn save(m: &Manifest) -> Result<(), &'static str> {
    use ring::rand::{SecureRandom, SystemRandom};
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, FOLDERID_Windows};
    let data = fetch(SETUP, MAX, TRANSFER).ok_or("安装包下载失败或超出大小限制。")?;
    validate(m, &data)?;
    let err = "无法保存安装包，请检查下载目录和磁盘空间。";
    let mut random = [0; 16];
    SystemRandom::new().fill(&mut random).map_err(|_| err)?;
    let dir = win::folder(FOLDERID_Downloads)
        .ok_or(err)?
        .join(format!("LolHelper-{}", hex(&random)));
    fs::create_dir(&dir).map_err(|_| err)?;
    let path = dir.join(SETUP);
    let mut file = fs::File::create_new(&path).map_err(|_| err)?;
    file.write_all(&data)
        .and_then(|_| file.sync_all())
        .map_err(|_| err)?;
    drop(file);
    validate(
        m,
        &bounded(fs::File::open(&path).map_err(|_| err)?, m.size).ok_or(err)?,
    )?;
    std::process::Command::new(
        win::folder(FOLDERID_Windows)
            .ok_or(err)?
            .join("explorer.exe"),
    )
    .arg(&dir)
    .spawn()
    .map_err(|_| "无法打开下载目录。")?;
    win::message(
        "安装包已验证。点击确定退出启动器后，请在打开的文件夹中运行 LolHelper-Setup-x64.exe。",
        0,
    );
    Ok(())
}
fn dedicated(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "lolhelper"
        || lower.strip_prefix("lolhelper-").is_some_and(|suffix| {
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

#[cfg(all(windows, not(test)))]
fn custom_install(dir: &Path) -> Option<()> {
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
    // HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE | KEY_WOW64_64KEY.
    if unsafe { RegOpenKeyExW(-2147483646isize as Key, subkey.as_ptr(), 0, 0x101, &mut key) } != 0 {
        return None;
    }
    let owner = read(key, "Owner");
    let location = read(key, "InstallLocation");
    unsafe {
        RegCloseKey(key);
    }
    let location = location?;
    if !registered(actual, &owner?, &location, fixed) {
        return None;
    }
    let resolved = dir.canonicalize().ok()?;
    (resolved == Path::new(&location).canonicalize().ok()?
        && same_path(drive_dir(resolved.to_str()?)?, actual))
    .then_some(())
}

#[cfg(any(test, windows))]
fn installed(exe: &Path, root: &Path) -> bool {
    #[cfg(test)]
    let custom = |_: &Path| false;
    #[cfg(all(windows, not(test)))]
    let custom = |dir: &Path| custom_install(dir).is_some();
    layout(exe, root, custom)
}

#[cfg(any(test, windows))]
fn layout(exe: &Path, root: &Path, custom: impl FnOnce(&Path) -> bool) -> bool {
    let Some(dir) = exe.parent() else {
        return false;
    };
    let Some(parent) = dir.parent() else {
        return false;
    };
    // Canonicalize both parents so Win32 and verbatim drive paths compare alike.
    let (Ok(parent), Ok(root)) = (parent.canonicalize(), root.canonicalize()) else {
        return false;
    };
    let trusted = parent.as_os_str().eq_ignore_ascii_case(root.as_os_str());
    (trusted || custom(dir))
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
#[cfg(windows)]
pub fn run() -> Option<()> {
    use windows_sys::Win32::UI::{
        Shell::FOLDERID_ProgramFiles,
        WindowsAndMessaging::{IDYES, MB_DEFBUTTON2, MB_YESNO},
    };
    let current = std::env::current_exe().ok()?;
    if !installed(&current, &win::folder(FOLDERID_ProgramFiles)?) {
        return None;
    }
    let exe = current.canonicalize().ok()?;
    let dir = exe.parent()?;
    if !exe.file_name()?.eq_ignore_ascii_case("LolHelper.exe")
        || current.parent()?.canonicalize().ok()? != dir
    {
        return None;
    }
    let v = env!("LOLHELPER_GH_VERSION");
    let seq = env!("LOLHELPER_GH_SEQUENCE").parse::<u64>().ok()?;
    let encoded = env!("LOLHELPER_GH_PUBKEY_HEX");
    let mut key = [0; 32];
    if encoded.len() != 64 || !encoded.is_ascii() || seq == 0 || version(v).is_none() {
        return None;
    }
    for (i, b) in key.iter_mut().enumerate() {
        *b = u8::from_str_radix(&encoded[i * 2..i * 2 + 2], 16).ok()?
    }
    let mut status = Status::CheckFailed;
    match timed(STARTUP, move || check(key, fetch)) {
        None => (),
        Some(Err(reason)) => {
            win::message(reason, 0);
        }
        Some(Ok(m)) => {
            status = applicable(&m, v, seq);
            if status == Status::Skipped
                && win::message(
                    &format!(
                        "发现新版 v{}（构建 {}），下载完整安装包？",
                        m.version, m.sequence
                    ),
                    MB_YESNO | MB_DEFBUTTON2,
                ) == IDYES
            {
                match save(&m) {
                    Ok(()) => return Some(()),
                    Err(reason) => {
                        win::message(reason, 0);
                        status = Status::InstallFailed;
                    }
                }
            }
        }
    }
    command(dir, dir, seq, status)
        .env("LOLHELPER_GH_VERSION", v)
        .env("LOLHELPER_GH_SEQUENCE", seq.to_string())
        .spawn()
        .ok()?;
    Some(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launcher_layout() {
        let root = std::env::temp_dir().join(format!("gh-launch-layout-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("lolhelper-QA_1");
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("LOLHELPER.EXE");
        fs::write(&exe, b"test").unwrap();
        assert!(!installed(&exe, &root));
        assert!(!layout(&exe, &dir, |candidate| candidate == dir));
        fs::write(dir.join("app.exe"), b"test").unwrap();
        assert!(layout(&exe, &dir, |candidate| candidate == dir));
        assert!(!layout(&exe, &dir, |candidate| candidate == root));
        assert!(installed(&exe, &root.canonicalize().unwrap()));
        assert!(!installed(&exe, root.parent().unwrap()));
        assert!(!installed(&dir.join("app.exe"), &root));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn startup_limits() {
        assert!(TRANSFER >= Duration::from_secs(120));
        assert!(STARTUP <= Duration::from_secs(3));
        assert!(check([0; 32], |_, _, _| None).is_none());
        assert!(matches!(
            timed(STARTUP, || check([0; 32], |_, _, timeout| (timeout
                == STARTUP)
                .then(Vec::new))),
            Some(Err(INVALID))
        ));
    }
    #[test]
    fn redirects() {
        let ok = |s: &str| allowed(&Url::parse(s).unwrap(), SETUP);
        assert!(ok(
            "https://github.com/LeaWron/LolHelper/releases/download/v0.2.0/LolHelper-Setup-x64.exe"
        ));
        assert!(ok(
            "https://release-assets.githubusercontent.com/github-production-release-asset/1/id?q=x"
        ));
        for bad in ["http://release-assets.githubusercontent.com/github-production-release-asset/1/id","https://github.com/LeaWron/LolHelper/releases/download/v1/app.exe","https://github.com/other/LolHelper/releases/download/v1/LolHelper-Setup-x64.exe","https://release-assets.githubusercontent.com.evil.test/github-production-release-asset/1/id"]{assert!(!ok(bad))}
    }
    #[test]
    fn package() {
        let m = Manifest {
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
        assert_eq!(applicable(&m, "0.3.0", 1), Status::NoUpdate);
        assert_eq!(applicable(&m, "0.2.0", 2), Status::Current);
    }
}
