use super::*;
use std::{os::windows::ffi::OsStringExt, ptr::null_mut};
use windows_sys::{
    core::GUID,
    Win32::{
        System::Com::CoTaskMemFree,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};
pub fn message(s: &str, flags: u32) -> i32 {
    let title = if cfg!(feature = "github") {
        "HexScope"
    } else {
        "LolHelper"
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    unsafe { MessageBoxW(null_mut(), wide(s).as_ptr(), wide(title).as_ptr(), flags) }
}
pub(super) fn folder(id: GUID) -> Option<PathBuf> {
    unsafe {
        let mut p = null_mut();
        if SHGetKnownFolderPath(&id, 0, null_mut(), &mut p) < 0 {
            return None;
        }
        let mut len = 0;
        while *p.add(len) != 0 {
            len += 1
        }
        let path = std::ffi::OsString::from_wide(std::slice::from_raw_parts(p, len));
        CoTaskMemFree(p.cast());
        Some(path.into())
    }
}
#[cfg(packed)]
pub fn run() -> Option<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let root = folder(FOLDERID_LocalAppData)?.join("LolHelper");
    let ts = TAIL_IP.is_some();
    let desktop = folder(FOLDERID_Desktop)?.join(if ts {
        "LolHelper Tailscale.exe"
    } else {
        "LolHelper.exe"
    });
    let me = std::env::current_exe().ok()?;
    let launcher = root.join(if ts {
        "lolhelper-tailscale-launcher.exe"
    } else {
        "lolhelper-launcher.exe"
    });
    let external = repair::external(&me, &desktop, &launcher);
    let setup = external || (!ts && !launcher.exists());
    if ts
        && setup
        && (!repair::safe(&root.join("launcher.lock"))
            || !repair::safe(&desktop)
            || !repair::safe(&launcher))
    {
        return None;
    }
    let prompt="是否为当前用户安装 LolHelper 到 %LOCALAPPDATA%\\LolHelper 并创建桌面启动器？以后启动时会自动检查签名更新。";
    if setup && !ts && message(prompt, MB_YESNO | MB_DEFBUTTON2) != IDYES {
        return Some(());
    }
    let h = env!("LOLHELPER_PUBKEY_HEX");
    if !h.is_ascii() || h.len() != 64 {
        return None;
    }
    let key: [u8; 32] = (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?
        .try_into()
        .ok()?;
    fs::create_dir_all(&root).ok()?;
    let Some(_lock) = repair::lock(&root).ok()? else {
        message("请先退出正在运行或启动中的 LolHelper，再重试。", 0);
        return Some(());
    };
    let mut dirs = fs::read_dir(&root)
        .ok()?
        .filter_map(|e| {
            let e = e.ok()?;
            if !e.file_type().ok()?.is_dir() {
                return None;
            }
            Some(e.file_name().to_str()?.parse::<u64>().ok()?)
        })
        .collect::<Vec<_>>();
    dirs.sort_unstable();
    let highest = std::cell::Cell::new(0u64);
    let mut versions = dirs.into_iter().rev().filter_map(|n| {
        let dir = root.join(n.to_string());
        // Remember signed releases even if their local executable is damaged.
        let m = observed_local(&dir, &key, |seq| {
            if seq == n {
                highest.set(highest.get().max(seq))
            }
        })?;
        (m.sequence == n).then_some((dir, m))
    });
    let current = versions.next();
    if setup && !ts && current.is_none() {
        for path in [&launcher, &desktop] {
            if path.try_exists().ok()? && fs::read(path).ok()? != fs::read(&me).ok()? {
                return None;
            }
        }
    }
    let mut next = None;
    let mut status = Status::Unchecked;
    if ts && setup {
        let b = embedded();
        let m = b.check(&key)?;
        let old = current.as_ref().map(|x| &x.1);
        let upgrade = old.is_none_or(|x| m.advances(x));
        if upgrade && !repair::safe(&root.join(m.sequence.to_string())) {
            return None;
        }
        match repair::run(
            [&launcher, &desktop],
            &me,
            || {
                message("是否为当前用户安装或修复 LolHelper Tailscale？将备份并替换已识别的旧启动器和桌面入口，仅在内置版本更新时安装，保留原版本和用户数据。",MB_YESNO|MB_DEFBUTTON2)==IDYES
            },
            || {
                if !upgrade {
                    return true;
                }
                next = install(&root, &key, &b, old);
                next.is_some()
            },
        ) {
            Ok(true) => {}
            Ok(false) => return Some(()),
            Err(_) => {
                message("安装或修复未完成。请先退出助手，检查同名文件、写入权限和磁盘空间。若入口未恢复，请保留备份。",MB_ICONWARNING);
                return Some(());
            }
        }
    } else if setup || current.is_none() {
        let b = embedded();
        b.check(&key)?;
        next = install(&root, &key, &b, current.as_ref().map(|x| &x.1));
        if next.is_none() && current.is_none() {
            return None;
        }
        if setup {
            if !launcher.exists() {
                let tmp = root.join(format!("launcher-{}.tmp", std::process::id()));
                let mut out = fs::File::create_new(&tmp).ok()?;
                std::io::copy(&mut fs::File::open(&me).ok()?, &mut out).ok()?;
                out.sync_all().ok()?;
                drop(out);
                let linked = fs::hard_link(&tmp, &launcher);
                let _ = fs::remove_file(tmp);
                linked.ok()?;
            }
            if fs::read(&launcher).ok()? != fs::read(&me).ok()? {
                message("已保留原启动器，后续更新将继续使用原配置。", 0);
            } else if !desktop.exists() {
                if fs::hard_link(&launcher, &desktop).is_err() {
                    let mut out = fs::File::create_new(&desktop).ok()?;
                    let result = std::io::copy(&mut fs::File::open(&launcher).ok()?, &mut out)
                        .and_then(|_| out.sync_all());
                    if result.is_err() {
                        drop(out);
                        let _ = fs::remove_file(&desktop);
                        return None;
                    }
                }
            } else if fs::read(&desktop).ok()? != fs::read(&launcher).ok()? {
                return None;
            }
        }
    } else if let Some((_, m)) = &current {
        let old = m.clone();
        let result = timed(PROBE, move || {
            first_offer(
                FEEDS
                    .unwrap_or("")
                    .split(';')
                    .map(|url| probe(url, &key, &old)),
            )
        });
        (next, status) = resolve(
            result,
            || {
                message("发现已验证的更新。是否现在下载并安装？下载最多等待两分钟。选择“否”将直接启动本地版本。",MB_YESNO)==IDYES
            },
            |offer| match apply(&root, &key, m, timed(TRANSFER, move || offer.download())) {
                Ok(dir) => Some(dir),
                Err(e) => {
                    message(e.message(), MB_ICONWARNING);
                    None
                }
            },
        );
    }

    let expected = if next.is_none() {
        current.as_ref().map(|(_, m)| m.clone())
    } else {
        None
    };
    if let Some(dir) = &next {
        if let Some(n) = dir
            .file_name()
            .and_then(|s| s.to_str()?.parse::<u64>().ok())
        {
            highest.set(highest.get().max(n));
        }
    }
    for (index, dir) in next
        .into_iter()
        .chain(current.into_iter().chain(versions).map(|x| x.0))
        .enumerate()
    {
        let app = dir.join("app.exe");
        let Ok(_guard) = fs::OpenOptions::new().read(true).share_mode(1).open(&app) else {
            continue;
        };
        let Some(actual) = local(&dir, &key) else {
            continue;
        };
        let status = launch_status(status, index, highest.get(), expected.as_ref(), &actual);
        if let Ok(mut child) = app_command(&root, &dir, &actual, status).spawn() {
            let _ = child.wait();
            return Some(());
        }
    }
    None
}
