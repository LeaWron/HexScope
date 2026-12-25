use super::*;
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
fn fetch(name: &'static str, limit: u64, timeout: Duration) -> Outcome<Vec<u8>> {
    if !matches!(name, "manifest.json" | "manifest.sig" | SETUP) {
        return Err("unsupported");
    }
    let network = |e: reqwest::Error| if e.is_timeout() { "timeout" } else { "network" };
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .timeout(timeout)
        .redirect(Policy::custom(move |a| {
            if a.previous().len() < 6 && allowed(a.url(), name) {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()
        .map_err(network)?;
    let r = client
        .get(format!("{BASE}{name}"))
        .send()
        .map_err(network)?;
    if r.status() != 200 || !allowed(r.url(), name) {
        return Err("network");
    }
    let mut data = Vec::new();
    r.take(limit + 1)
        .read_to_end(&mut data)
        .map_err(|_| "network")?;
    if data.len() as u64 > limit {
        return Err("verify");
    }
    Ok(data)
}

struct Release {
    manifest: Manifest,
    raw: Vec<u8>,
    sig: Vec<u8>,
}
fn check(
    key: [u8; 32],
    request: fn(&'static str, u64, Duration) -> Outcome<Vec<u8>>,
) -> Outcome<Release> {
    let start = std::time::Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    for (name, limit) in [("manifest.json", 4096), ("manifest.sig", 64)] {
        let tx = tx.clone();
        std::thread::Builder::new()
            .spawn(move || {
                let _ = tx.send((name, request(name, limit, STARTUP)));
            })
            .map_err(|_| "busy")?;
    }
    drop(tx);
    let receive = || {
        rx.recv_timeout(STARTUP.saturating_sub(start.elapsed()))
            .map_err(|_| "timeout")
    };
    let (name, first) = receive()?;
    let first = first?;
    let second = receive()?.1?;
    let (raw, sig) = if name == "manifest.json" {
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

fn install_args(args: &[String]) -> Outcome<(u32, &str)> {
    let [flag, id, v] = args else {
        return Err("unsupported");
    };
    let pid = id.parse::<u32>().map_err(|_| "unsupported")?;
    if flag != "--install-update" || pid == 0 || pid.to_string() != *id || version(v).is_none() {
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
fn custom_install(dir: &Path, require_fixed: bool) -> Option<(String, u64)> {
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
    let v = read(key, "DisplayVersion");
    let seq = read(key, "BuildSeq");
    let managed = !require_fixed || read(key, "FixedUpdateSeq") == seq;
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
    .then_some((v?, seq))
}

#[cfg(any(test, windows))]
fn installed(exe: &Path, root: &Path) -> bool {
    #[cfg(test)]
    let custom = |_: &Path| false;
    #[cfg(all(windows, not(test)))]
    let custom = |dir: &Path| custom_install(dir, false).is_some();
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
// The elevated helper already reserves 2 for uncertain termination.
#[cfg(any(windows, test))]
fn apply_error(code: &str) -> i32 {
    match code {
        "pending" => 2,
        "recovery" => 3,
        _ => 1,
    }
}
#[cfg(any(windows, test))]
fn elevated_result(code: u32) -> Outcome<()> {
    match code {
        0 => Ok(()),
        1 => Err("install"),
        3 => Err("recovery"),
        _ => Err("pending"),
    }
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
        fn GetAce(acl: H, index: u32, ace: *mut H) -> i32;
        fn IsWellKnownSid(sid: H, kind: i32) -> i32;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn IsUserAnAdmin() -> i32;
        fn ShellExecuteExW(info: *mut ShellInfo) -> i32;
    }
    // SHELLEXECUTEINFOW (the crate's binding requires an optional Registry feature).
    #[repr(C)]
    struct ShellInfo {
        size: u32,
        mask: u32,
        window: H,
        verb: *const u16,
        file: *const u16,
        args: *const u16,
        dir: *const u16,
        show: i32,
        instance: H,
        list: H,
        class: H,
        key: H,
        hot: u32,
        icon: H,
        process: H,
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
    // The installer grants full control to SYSTEM and Administrators only.
    // Reject null DACLs, unknown ACE formats and untrusted owners.
    fn protected(file: &fs::File) -> bool {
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
            let admin = |sid: H| {
                !sid.is_null() && (IsWellKnownSid(sid, 22) != 0 || IsWellKnownSid(sid, 26) != 0)
            };
            let ok = admin(owner)
                && !acl.is_null()
                && (0..u32::from(*acl.cast::<u16>().add(2))).all(|i| {
                    let mut ace = nil();
                    if GetAce(acl, i, &mut ace) == 0 {
                        return false;
                    }
                    match *ace.cast::<u8>() {
                        1 => true,
                        0 => {
                            *ace.cast::<u32>().add(1) & !0x1200a9 == 0
                                || admin(ace.cast::<u8>().add(8).cast())
                        }
                        _ => false,
                    }
                });
            LocalFree(sd);
            ok
        }
    }
    fn pin(dir: &Path) -> Outcome<Vec<fs::File>> {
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
                || (p == dir && !protected(&f))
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
    fn files(dir: &Path, updater: Option<u64>) -> Outcome<()> {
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
                || !protected(&f)
            {
                return Err("unsupported");
            }
        }
        Ok(())
    }
    fn identity(dir: &Path) -> Outcome<(String, u64)> {
        let pair = custom_install(dir, true).ok_or("unsupported")?;
        files(dir, Some(pair.1))?;
        let seq = pair.1;
        let folder = dir.join(format!("Update-{seq}"));
        let _pins = pin(&folder)?;
        let fixed = format!(r"Update-{seq}\Update.exe");
        let hash = |name: &str| -> Outcome<_> {
            let mut f = fs::File::options()
                .read(true)
                .custom_flags(0x00200000)
                .open(dir.join(name))
                .map_err(|_| "unsupported")?;
            if f.metadata().map_err(|_| "unsupported")?.file_attributes() & 0x410 != 0
                || !single_link(&f)
                || !protected(&f)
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
        Ok(pair)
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
        // A different administrator may answer UAC. Grant SECTION_MAP_READ only.
        let security = Security::new("D:P(A;;GA;;;OW)(A;;0x0004;;;BA)")?;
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
    fn elevate(dir: &Path, id: &str, size: usize, wanted: &str) -> Outcome<()> {
        let verb = wide("runas");
        let path = wide(
            dir.join(format!("Update-{SEQ}"))
                .join("Update.exe")
                .to_str()
                .ok_or("unsupported")?,
        );
        let args = wide(&format!("--apply {id} {size} {wanted}"));
        let cwd = wide(dir.to_str().ok_or("unsupported")?);
        unsafe {
            let mut info: ShellInfo = std::mem::zeroed();
            info.size = std::mem::size_of::<ShellInfo>() as u32;
            info.mask = 0x40 | 0x100 | 0x400;
            info.verb = verb.as_ptr();
            info.file = path.as_ptr();
            info.args = args.as_ptr();
            info.dir = cwd.as_ptr();
            info.show = 1;
            if ShellExecuteExW(&mut info) == 0 {
                return Err(
                    if std::io::Error::last_os_error().raw_os_error() == Some(1223) {
                        "cancel"
                    } else {
                        "install"
                    },
                );
            }
            // A successful shell call may already have started installation.
            let child = handle(info.process).map_err(|_| "pending")?;
            let code = exited(&child, u32::MAX).map_err(|_| "pending")?;
            // Unexpected termination can leave a running installer behind.
            elevated_result(code)
        }
    }
    fn apply(dir: &Path, seq: u64, key: &[u8; 32], args: &[String]) -> Outcome<()> {
        let [_, id, size, wanted] = args else {
            return Err("unsupported");
        };
        let packet = receive(id, size.parse().map_err(|_| "unsupported")?)?;
        let (m, data) = unpack(&packet, key)?;
        confirmed(&m, V, seq, wanted)?;
        current(dir, seq)?;
        let stage = dir.join(format!(".lh-{}", random()?));
        // Set the owner atomically even when the elevated token defaults to a user SID.
        let security = Security::new("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)")?;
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
            let _stage_pins = pin(&stage)?;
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
                .open(&path)
                .map_err(|_| "install")?;
            if !protected(&locked) {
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
        if args == ["--check-update"] {
            let r = check(key, fetch)?;
            return match applicable(&r.manifest, V, seq) {
                Status::Current => line("CURRENT"),
                Status::Skipped => line(&format!("AVAILABLE {}", r.manifest.version)),
                _ => Err("changed"),
            };
        }
        let (pid, wanted) = install_args(args)?;
        let app = parent(dir, pid)?;
        let mutex_name = wide(r"Global\LolHelper.Archive.Update.x64");
        let lock = unsafe { CreateMutexW(nil(), 0, mutex_name.as_ptr()) };
        let exists = std::io::Error::last_os_error().raw_os_error() == Some(183);
        let _lock = handle(lock).map_err(|_| "busy")?;
        if exists {
            return Err("busy");
        }
        let r = check(key, fetch)?;
        confirmed(&r.manifest, V, seq, wanted)?;
        let data = fetch(SETUP, r.manifest.size, TRANSFER)?;
        validate(&r.manifest, &data).map_err(|_| "verify")?;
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
            .and_then(|_| elevate(dir, &id, size, wanted))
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
                    "已取消管理员授权，将重新启动原版本。"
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
        let _pins = pin(dir)?;
        let _helper_pins = fixed.then(|| pin(parent)).transpose()?;
        if args.is_empty() && name.eq_ignore_ascii_case("LolHelper.exe") {
            // Startup still authenticates the installation and both product executables.
            files(dir, None)?;
            if custom_install(dir, false).ok_or("unsupported")? != (V.to_owned(), seq) {
                return Err("changed");
            }
            command(dir, dir, seq, Status::Unchecked)
                .env("LOLHELPER_GH_VERSION", V)
                .env("LOLHELPER_GH_SEQUENCE", SEQ)
                .spawn()
                .map_err(|_| "install")?;
            return Ok(());
        }
        if !fixed || seq == 0 || version(V).is_none() {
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
        let admin = unsafe { IsUserAnAdmin() != 0 };
        if args.first().is_some_and(|s| s == "--apply") {
            if !admin {
                return Err("unsupported");
            }
            return apply(dir, seq, &key, args);
        }
        if admin {
            return Err("unsupported");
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
    use super::*;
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
            assert_eq!(elevated_result(exit as u32), expected);
        }
        assert_eq!(elevated_result(2), Err("pending"));
        assert_eq!(elevated_result(u32::MAX), Err("pending"));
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
        assert!((12..=20).contains(&STARTUP.as_secs()));
        assert!(matches!(
            check([0; 32], |_, _, _| Err("network")),
            Err("network")
        ));
        assert!(matches!(
            check([0; 32], |_, _, _| Ok(vec![])),
            Err("verify")
        ));
    }
    #[test]
    fn strict_arguments() {
        let parse = |s: &str| {
            install_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>()).map(|x| x.0)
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
