use ring::digest;
use std::{fs, io::Read, path::Path};

#[derive(serde::Deserialize)]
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

pub(super) fn canonical(s: &str) -> bool {
    s.parse::<u64>().is_ok_and(|n| n.to_string() == s)
}

pub(super) fn valid_version(v: &str, include_rc: bool) -> bool {
    let valid_rc = |s: &str| {
        s.parse::<u16>()
            .is_ok_and(|n| (1..=65534).contains(&n) && n.to_string() == s)
    };
    let core = match v.split_once('-') {
        Some((core, suffix)) if include_rc => {
            let Some(("alpha" | "beta" | "rc", suffix)) = suffix.split_once('.') else {
                return false;
            };
            let valid = match suffix.split_once('.') {
                Some((n, m)) => valid_rc(n) && valid_rc(m),
                None => valid_rc(suffix),
            };
            if !valid {
                return false;
            }
            core
        }
        Some(_) => return false,
        None => v,
    };
    core.split('.').count() == 3
        && core
            .split('.')
            .all(|p| canonical(p) && p.parse::<u16>().is_ok())
}

#[test]
fn prerelease_channels() {
    for channel in ["alpha", "beta", "rc"] {
        for suffix in ["1", "2.3"] {
            let v = format!("1.2.3-{channel}.{suffix}");
            assert!(valid_version(&v, true));
            assert!(!valid_version(&v, false));
        }
    }
    assert!(valid_version("65535.2.3", true));
    assert!(!valid_version("65536.2.3", true));
    assert!(!valid_version("1.2.3-preview.1", true));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// Local consistency only. Signature verification and update policy belong to the launcher.
fn matched(exe: &Path) -> Option<Manifest> {
    if exe.file_name()? != "app.exe" {
        return None;
    }
    let dir = exe.parent()?;
    let name = dir.file_name()?.to_str()?;
    if !canonical(name) || name == "0" {
        return None;
    }
    let regular = |p: &Path| {
        let meta = fs::symlink_metadata(p).ok()?;
        meta.is_file().then_some(meta.len())
    };
    let path = dir.join("manifest.json");
    if regular(&path)? > 4096 {
        return None;
    }
    let mut raw = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(4097)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() > 4096 {
        return None;
    }
    let m: Manifest = serde_json::from_slice(&raw).ok()?;
    if m.schema != 1
        || m.product != "lolhelper"
        || m.target != "windows-x86_64"
        || m.sequence.to_string() != name
        || !valid_version(&m.version, true)
        || !(1..=256 * 1024 * 1024).contains(&m.size)
        || regular(exe)? != m.size
        || m.sha256.len() != 64
    {
        return None;
    }
    let mut file = fs::File::open(exe).ok()?.take(m.size + 1);
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buf = [0; 32768];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    (file.limit() == 1 && hex(hash.finish().as_ref()) == m.sha256).then_some(m)
}

#[cfg(windows)]
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetFolderPathW(hwnd: isize, id: i32, token: isize, flags: u32, path: *mut u16) -> i32;
}
#[cfg(any(test, windows))]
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

#[cfg(all(windows, not(test)))]
fn custom_install(dir: &Path, helper_seq: Option<u64>) -> Option<()> {
    use std::ffi::c_void;
    type Key = *mut c_void;
    #[link(name = "advapi32")]
    unsafe extern "system" {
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
    unsafe extern "system" {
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
    let managed = helper_seq.is_none_or(|seq| {
        let expected = Some(seq.to_string());
        read(key, "BuildSeq") == expected && read(key, "FixedUpdateSeq") == expected
    });
    unsafe {
        RegCloseKey(key);
    }
    let location = location?;
    if !managed || !registered(actual, &owner?, &location, fixed) {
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
    let custom = |dir: &Path| custom_install(dir, None).is_some();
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
            .is_some_and(|s| s.eq_ignore_ascii_case("app.exe"))
        && fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
        && [dir.join("LolHelper.exe"), exe.into()]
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
fn installed_here() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let mut path = [0u16; 260];
        // CSIDL_PROGRAM_FILES, independent of launcher environment.
        if unsafe { SHGetFolderPathW(0, 0x26, 0, 0, path.as_mut_ptr()) } == 0
            && let Some(end) = path.iter().position(|&c| c == 0)
            && end > 0
            && let Ok(exe) = std::env::current_exe()
        {
            let root = std::path::PathBuf::from(std::ffi::OsString::from_wide(&path[..end]));
            return installed(&exe, &root);
        }
    }
    false
}
pub(super) fn helper(seq: u64) -> Option<std::path::PathBuf> {
    if cfg!(test) || !installed_here() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let root = exe.parent()?;
    #[cfg(all(windows, not(test)))]
    custom_install(root, Some(seq))?;
    fixed_helper(root, seq)
}

fn fixed_helper(root: &Path, seq: u64) -> Option<std::path::PathBuf> {
    let folder = root.join(format!("Update-{seq}"));
    let helper = folder.join("Update.exe");
    let launcher = root.join("LolHelper.exe");
    for path in [&folder, &helper, &launcher] {
        let meta = fs::symlink_metadata(path).ok()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return None;
            }
        }
        let valid = if path == &folder {
            meta.is_dir()
        } else {
            meta.is_file()
        };
        if !valid {
            return None;
        }
    }
    let hash = |path: &Path| {
        let mut file = fs::File::open(path).ok()?;
        let mut ctx = digest::Context::new(&digest::SHA256);
        let mut buf = [0; 16384];
        loop {
            let n = file.read(&mut buf).ok()?;
            if n == 0 {
                return Some(ctx.finish());
            }
            ctx.update(&buf[..n]);
        }
    };
    (hash(&helper)?.as_ref() == hash(&launcher)?.as_ref()).then_some(helper)
}

#[test]
fn fixed_helper_identity() {
    let root = std::env::temp_dir().join(format!("fixed-helper-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let dir = root.join("Update-7");
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("Update.exe");
    fs::write(root.join("LolHelper.exe"), b"real").unwrap();
    fs::write(root.join("Update-7.exe"), b"real").unwrap();
    assert_eq!(fixed_helper(&root, 7), None);
    fs::write(&exe, b"fake").unwrap();
    assert_eq!(fixed_helper(&root, 7), None);
    fs::write(&exe, b"real").unwrap();
    assert_eq!(fixed_helper(&root, 8), None);
    assert_eq!(fixed_helper(&root, 7), Some(exe));
    fs::remove_dir_all(root).unwrap();
}
#[derive(Default)]
pub(super) struct Info {
    version: String,
    sequence: Option<u64>,
    pub(super) updates: super::update_ui::Updates,
}
impl Info {
    pub(super) fn load() -> Self {
        if crate::local_profile::PREVIEW {
            return Self::default();
        }
        Self::github(
            option_env!("LOLHELPER_GH_VERSION"),
            option_env!("LOLHELPER_GH_SEQUENCE"),
        )
        .unwrap_or_else(|| {
            Self::from_manifest(std::env::current_exe().ok().as_deref().and_then(matched))
        })
    }
    fn github(version: Option<&str>, seq: Option<&str>) -> Option<Self> {
        let n = seq?;
        if !valid_version(version?, true)
            || version != Some(env!("CARGO_PKG_VERSION"))
            || !canonical(n)
            || n == "0"
        {
            return None;
        }
        Some(Self {
            version: version?.into(),
            sequence: Some(n.parse().ok()?),
            ..Default::default()
        })
    }
    fn from_manifest(m: Option<Manifest>) -> Self {
        Self {
            version: m.map_or_else(|| env!("CARGO_PKG_VERSION").into(), |m| m.version),
            ..Default::default()
        }
    }
    pub(super) fn startup(&mut self) {
        if crate::local_profile::PREVIEW {
            return;
        }
        let skip = std::env::var_os("LOLHELPER_SKIP_UPDATE_ONCE").as_deref()
            == Some(std::ffi::OsStr::new("1"));
        self.updates
            .schedule(self.sequence, skip, std::time::Instant::now());
    }
    pub(super) fn finish(&mut self, ui: &mut cpui::Ui, safe: bool) {
        self.updates.finish(ui, safe);
    }
    pub(super) fn banner(&mut self, ui: &mut cpui::Ui) {
        if crate::local_profile::PREVIEW {
            return;
        }
        self.updates.draw(ui, self.sequence, None);
    }
    pub(super) fn show(&mut self, ui: &mut cpui::Ui, db: &crate::Storage) {
        ui.card().w_fill().p(14).gap(8).children(|ui| {
            if crate::local_profile::PREVIEW {
                ui.heading("本地开发版");
                return;
            }
            ui.heading(format!("当前版本  v{}", self.version));
            self.updates.draw(ui, self.sequence, Some(db));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dashboard, Storage, palette};

    #[test]
    fn github_identity() {
        let v = Some(env!("CARGO_PKG_VERSION"));
        let seq = Some("7");
        for bad in [None, Some("0"), Some("07"), Some("-1")] {
            assert!(Info::github(v, bad).is_none());
        }
        assert!(Info::github(None, seq).is_none());
        let mut info = Info::github(v, seq).unwrap();
        assert_eq!(info.sequence, Some(7));
        if crate::local_profile::PREVIEW {
            assert!(Info::load().sequence.is_none());
            // Even a valid production identity must not schedule a preview update.
            info.startup();
            info.updates.tick(std::time::Instant::now());
            info.updates.assert_unscheduled();
        }
        let root = std::env::temp_dir().join(format!("gh-layout-{}", std::process::id()));
        let dir = root.join("LolHelper");
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("app.exe");
        fs::write(&exe, b"test").unwrap();
        assert!(!installed(&exe, &root));
        assert!(!layout(&exe, &dir, |candidate| candidate == dir));
        fs::write(dir.join("LolHelper.exe"), b"test").unwrap();
        assert!(layout(&exe, &dir, |candidate| candidate == dir));
        assert!(!layout(&exe, &dir, |candidate| candidate == root));
        assert!(installed(&exe, &root));
        assert!(!installed(&exe, &dir));
        fs::remove_dir_all(root).unwrap();
    }
    fn sample(seq: u64) -> serde_json::Value {
        serde_json::json!({"schema":1,"product":"lolhelper","target":"windows-x86_64","version":"2.3.4","sequence":seq,"size":3,"sha256":hex(digest::digest(&digest::SHA256,b"abc").as_ref())})
    }

    #[test]
    fn local_identity() {
        let root = std::env::temp_dir().join(format!("lolhelper-release-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for seq in [7, 8] {
            let dir = root.join(seq.to_string());
            fs::create_dir(&dir).unwrap();
            let exe = dir.join("app.exe");
            let path = dir.join("manifest.json");
            fs::write(&exe, b"abc").unwrap();
            assert!(matched(&exe).is_none());
            let data = sample(seq);
            fs::write(&path, data.to_string()).unwrap();
            let info = Info::from_manifest(matched(&exe));
            assert_eq!(info.version, "2.3.4");
            assert_eq!(info.sequence, None);
            for (key, value) in [
                ("schema", "2"),
                ("product", r#""other""#),
                ("target", r#""other""#),
                ("version", r#""01.2.3""#),
                ("sequence", "9"),
                ("size", "2"),
                ("extra", "1"),
            ] {
                let mut bad = data.clone();
                bad[key] = serde_json::from_str(value).unwrap();
                fs::write(&path, bad.to_string()).unwrap();
                assert!(matched(&exe).is_none(), "{key}");
            }
            fs::write(&path, format!("{}{}", data, " ".repeat(4096))).unwrap();
            assert!(matched(&exe).is_none());
            fs::write(&path, data.to_string()).unwrap();
            fs::write(&exe, b"abd").unwrap();
            let info = Info::from_manifest(matched(&exe));
            assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
            assert_eq!(info.sequence, None);
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn settings_preview() -> crate::Result<()> {
        for (width, scale) in [(1080, 1.), (720, 1.), (720, 1.5)] {
            for dark in [false, true] {
                let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
                app.page = 4;
                app.mode = if dark {
                    crate::Appearance::Dark
                } else {
                    crate::Appearance::Light
                };
                app.release =
                    Info::github(Some(env!("CARGO_PKG_VERSION")), Some("987654321")).unwrap();
                if dark {
                    app.release.updates.preview_rc();
                }
                let mut ctx = cpui::Context::new(palette(dark));
                let mut buf = cpui::Offscreen::new(width as f32, 680., scale)?;
                macro_rules! settle {
                    () => {
                        for _ in 0..3 {
                            ctx.frame(&mut buf, &mut app);
                        }
                    };
                }
                macro_rules! locate {
                    ($name:expr) => {{
                        let r = ctx
                            .accessibility()
                            .nodes
                            .iter()
                            .find(|(_, n)| {
                                n.label().or(n.value()) == Some($name)
                                    || n.placeholder() == Some($name)
                            })
                            .and_then(|(_, n)| n.bounds())
                            .unwrap_or_else(|| panic!("missing {}", $name));
                        assert!(
                            r.x0 >= 0. && r.x1 <= width as f64 && r.y0 >= 0. && r.y1 <= 680.,
                            "{} {r:?}",
                            $name
                        );
                        r
                    }};
                }
                macro_rules! click {
                    ($name:expr) => {{
                        let r = locate!($name);
                        ctx.input.pointer =
                            Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
                        ctx.frame(&mut buf, &mut app);
                        ctx.input.down = true;
                        ctx.input.pressed = true;
                        ctx.frame(&mut buf, &mut app);
                        ctx.input.down = false;
                        ctx.input.released = true;
                        settle!();
                    }};
                }

                settle!();
                locate!("工具箱");
                locate!("自动接受对局");
                assert_eq!(app.settings_nav.group, 0);
                click!("关于");
                assert_eq!(app.settings_nav.group, 4);
                for delta in [120., -120.] {
                    ctx.input.pointer = Some((width as f32 - 100., 350.));
                    ctx.input.scroll_x = delta;
                    settle!();
                    for name in ["外观主题", "浅色", "深色", "关于与致谢"] {
                        locate!(name);
                    }
                }
                let labels = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>()
                    .join(" ");
                let button = if dark { "立即更新" } else { "检查更新" };
                let version = concat!("当前版本  v", env!("CARGO_PKG_VERSION"));
                if crate::local_profile::PREVIEW {
                    locate!("本地开发版");
                    for hidden in [version, "立即更新", "检查更新", "接收测试版更新"]
                    {
                        assert!(!labels.contains(hidden), "{labels}");
                    }
                    continue;
                }
                locate!(version);
                locate!("接收测试版更新");
                if dark {
                    locate!("发现测试版 v0.2.8-rc.10");
                }
                for label in [version, button, "关于与致谢"] {
                    assert!(labels.contains(label), "{labels}");
                }
                for hidden in [
                    "987654321",
                    "更新渠道",
                    "构建序号",
                    "启动更新状态",
                    "Riot Games",
                ] {
                    assert!(!labels.contains(hidden));
                }
                let r = locate!(button);
                assert!(r.x1 > r.x0 && r.y1 > r.y0);
                if scale == 1. {
                    if let Some(dir) = std::env::var_os("VERSION_INFO_CAPTURE") {
                        // Advance the tab indicator animation before capturing.
                        for _ in 0..25 {
                            std::thread::sleep(std::time::Duration::from_millis(16));
                            ctx.frame(&mut buf, &mut app);
                        }
                        let theme = if dark { "dark" } else { "light" };
                        fs::write(
                            Path::new(&dir).join(format!("{width}-{theme}.rgb")),
                            buf.snapshot()
                                .pixels
                                .iter()
                                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                                .collect::<Vec<_>>(),
                        )?;
                    }
                }
                click!("工具箱");
                click!("搜索设置");
                ctx.input.text = button.into();
                settle!();
                locate!(button);
                click!("对局");
                click!("设置");
                locate!("自动接受对局");
                assert_eq!(app.settings_nav.group, 0);
                assert!(
                    !ctx.accessibility()
                        .nodes
                        .iter()
                        .any(|(_, n)| n.label().or(n.value()) == Some(button))
                );
            }
        }
        Ok(())
    }
}
