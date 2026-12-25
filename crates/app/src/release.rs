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

fn canonical(s: &str) -> bool {
    s.parse::<u64>().is_ok_and(|n| n.to_string() == s)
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
        || m.version.split('.').count() != 3
        || !m.version.split('.').all(canonical)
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

const UNKNOWN: &str = "启动器未提供更新结果";
fn status(sequence: u64, raw: &str) -> &'static str {
    let mut parts = raw.split(':');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("v1"), Some(id), Some(code), None) if id == sequence.to_string() => match code {
            "unchecked" => "本次未检查",
            "current" => "已核对，与在线版本一致",
            "no_update" => "已检查，无适用更新",
            "skipped" => "已跳过本次更新",
            "check_failed" => "检查失败或超时",
            "install_failed" => "更新失败，仍使用原版本",
            "updated" => "更新成功，已启动新版本",
            "fallback" => "启动失败，已回退至当前版本",
            _ => UNKNOWN,
        },
        _ => UNKNOWN,
    }
}
const LATEST: &str = "https://github.com/LeaWron/LolHelper/releases/latest";
#[cfg(windows)]
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetFolderPathW(hwnd: isize, id: i32, token: isize, flags: u32, path: *mut u16) -> i32;
    fn ShellExecuteW(
        hwnd: isize,
        verb: *const u16,
        file: *const u16,
        args: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}
#[cfg(any(test, windows))]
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
fn installed(exe: &Path, root: &Path) -> bool {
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
    parent.as_os_str().eq_ignore_ascii_case(root.as_os_str())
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
fn dedicated_install_names() {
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
fn open_latest() -> bool {
    #[cfg(windows)]
    {
        let url = LATEST.encode_utf16().chain([0]).collect::<Vec<_>>();
        let open = [111u16, 112, 101, 110, 0];
        return unsafe {
            ShellExecuteW(
                0,
                open.as_ptr(),
                url.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            ) > 32
        };
    }
    #[cfg(not(windows))]
    false
}

#[derive(PartialEq)]
enum Channel {
    Github,
    Legacy,
    Unknown,
}
pub(super) struct Info {
    channel: Channel,
    failed: std::cell::Cell<bool>,
    version: String,
    sequence: Option<u64>,
    result: &'static str,
}
impl Info {
    pub(super) fn load() -> Self {
        if let Some(info) = Self::github(
            option_env!("LOLHELPER_GH_VERSION"),
            option_env!("LOLHELPER_GH_SEQUENCE"),
            installed_here(),
            std::env::var("LOLHELPER_GH_VERSION").as_deref().ok(),
            std::env::var("LOLHELPER_GH_SEQUENCE").as_deref().ok(),
            &std::env::var("LOLHELPER_UPDATE_STATUS").unwrap_or_default(),
        ) {
            return info;
        }
        Self::from_manifest(
            std::env::current_exe().ok().as_deref().and_then(matched),
            std::env::var("LOLHELPER_UPDATE_STATUS")
                .as_deref()
                .unwrap_or_default(),
        )
    }
    fn github(
        version: Option<&str>,
        seq: Option<&str>,
        installed: bool,
        reported: Option<&str>,
        number: Option<&str>,
        raw: &str,
    ) -> Option<Self> {
        let n = seq?;
        if version != Some(env!("CARGO_PKG_VERSION")) || !canonical(n) || n == "0" {
            return None;
        }
        let sequence = n.parse().ok()?;
        Some(Self {
            channel: Channel::Github,
            failed: Default::default(),
            version: version?.into(),
            sequence: Some(sequence),
            result: if installed && reported == version && number == seq {
                status(sequence, raw)
            } else {
                UNKNOWN
            },
        })
    }
    fn from_manifest(m: Option<Manifest>, raw: &str) -> Self {
        match m {
            Some(m) => Self {
                channel: Channel::Legacy,
                failed: Default::default(),
                version: m.version,
                sequence: Some(m.sequence),
                result: status(m.sequence, raw),
            },
            None => Self {
                channel: Channel::Unknown,
                failed: Default::default(),
                version: env!("CARGO_PKG_VERSION").into(),
                sequence: None,
                result: "未获取本次检查结果",
            },
        }
    }
    pub(super) fn show(&self, ui: &mut cpui::Ui) {
        ui.card().w_fill().p(14).gap(4).children(|ui| {
            ui.heading(format!("程序版本  v{}", self.version));
            ui.text(format!(
                "构建序号  {}",
                self.sequence
                    .map_or_else(|| "无法确认".into(), |n| n.to_string())
            ));
            ui.text(match self.channel {
                Channel::Github => "更新渠道  GitHub 正式版",
                Channel::Legacy => "更新渠道  旧版专用渠道",
                Channel::Unknown => "更新渠道  未确认",
            });
            ui.text(format!("本次启动更新状态  {}", self.result));
            if self.channel != Channel::Legacy {
                if ui.button("前往 GitHub 获取新版").clicked() {
                    self.failed.set(!open_latest());
                }
                if self.failed.get() {
                    ui.text("无法打开浏览器，请手动访问");
                    ui.text(LATEST);
                }
            }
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
        let raw = "v1:7:current";
        for bad in [None, Some("0"), Some("07"), Some("-1")] {
            assert!(Info::github(v, bad, true, v, seq, raw).is_none());
        }
        assert!(Info::github(None, seq, true, v, seq, raw).is_none());
        for (ok, r, n) in [(false, v, seq), (true, None, seq), (true, v, Some("8"))] {
            assert_eq!(Info::github(v, seq, ok, r, n, raw).unwrap().result, UNKNOWN);
        }
        assert_eq!(
            Info::github(v, seq, true, v, seq, raw).unwrap().result,
            status(7, raw)
        );
        let root = std::env::temp_dir().join(format!("gh-layout-{}", std::process::id()));
        let dir = root.join("LolHelper");
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("app.exe");
        fs::write(&exe, b"test").unwrap();
        assert!(!installed(&exe, &root));
        fs::write(dir.join("LolHelper.exe"), b"test").unwrap();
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
            let info = Info::from_manifest(matched(&exe), "");
            assert_eq!(info.version, "2.3.4");
            assert_eq!(info.sequence, Some(seq));
            assert_eq!(info.result, UNKNOWN);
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
            let info = Info::from_manifest(matched(&exe), &format!("v1:{seq}:current"));
            assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
            assert_eq!(info.sequence, None);
            assert_eq!(info.result, "未获取本次检查结果");
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn launcher_results() {
        for (code, label) in [
            ("unchecked", "未检查"),
            ("current", "在线版本一致"),
            ("no_update", "无适用更新"),
            ("skipped", "跳过"),
            ("check_failed", "检查失败"),
            ("install_failed", "更新失败"),
            ("updated", "更新成功"),
            ("fallback", "回退"),
        ] {
            assert!(status(7, &format!("v1:7:{code}")).contains(label));
        }
        for raw in [
            "",
            "v1:7:other",
            "v2:7:current",
            "v1:07:current",
            "v1:8:updated",
            "v1:7:updated:",
            "v1:7",
            "v1:+7:updated",
            "v1:7:current ",
        ] {
            assert_eq!(status(7, raw), UNKNOWN);
        }
    }
    #[test]
    fn settings_preview() -> crate::Result<()> {
        for (width, raw) in [(1080, "v1:18446744073709551615:updated"), (720, "")] {
            for dark in [false, true] {
                let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
                app.page = 4;
                app.mode = if dark {
                    crate::Appearance::Dark
                } else {
                    crate::Appearance::Light
                };
                let mut info = Info::from_manifest(
                    Some(serde_json::from_value(sample(u64::MAX)).unwrap()),
                    raw,
                );
                if width == 720 || dark {
                    let v = Some(env!("CARGO_PKG_VERSION"));
                    let seq = Some("18446744073709551615");
                    info = Info::github(v, seq, true, v, seq, raw).unwrap();
                }
                info.version.push_str("（测试数据）");
                let expected = info.result;
                app.release.get_or_init(|| info);
                let mut ctx = cpui::Context::new(palette(dark));
                let mut buf = cpui::Offscreen::new(width as f32, 680., 1.)?;
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut app);
                }
                assert_eq!(ctx.theme().is_dark(), dark);
                let labels = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>()
                    .join(" ");
                for label in [
                    "程序版本",
                    if width == 720 || dark {
                        "前往 GitHub 获取新版"
                    } else {
                        "v2.3.4"
                    },
                    "更新渠道",
                    "18446744073709551615",
                    expected,
                    "游戏客户端",
                    "资料版本",
                ] {
                    assert!(labels.contains(label), "{labels}");
                }
                if width == 720 || dark {
                    let r = ctx
                        .accessibility()
                        .nodes
                        .iter()
                        .find(|(_, n)| n.label().or(n.value()) == Some("前往 GitHub 获取新版"))
                        .and_then(|(_, n)| n.bounds())
                        .unwrap();
                    assert!(
                        r.x0 >= 0.
                            && r.x1 <= width as f64
                            && r.y0 >= 0.
                            && r.y1 <= 680.
                            && r.x1 > r.x0
                            && r.y1 > r.y0,
                        "{r:?}"
                    );
                }
                if let Some(dir) = std::env::var_os("VERSION_INFO_CAPTURE") {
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
        }
        Ok(())
    }
}
