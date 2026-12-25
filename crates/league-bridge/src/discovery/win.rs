use super::*;
use std::{
    ffi::{OsString, c_void},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Prefix},
    ptr::null_mut,
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::GetDriveTypeW,
    System::{
        Diagnostics::ToolHelp::*, Registry::*, RemoteDesktop::ProcessIdToSessionId, Threading::*,
    },
};

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

type NtQueryInformationProcessFn = unsafe extern "system" fn(
    process_handle: HANDLE,
    process_information_class: u32,
    process_information: *mut c_void,
    process_information_length: u32,
    return_length: *mut u32,
) -> i32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, proc_name: *const u8) -> *const c_void;
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(
        process_handle: HANDLE,
        desired_access: u32,
        token_handle: *mut HANDLE,
    ) -> i32;
    fn GetTokenInformation(
        token_handle: HANDLE,
        token_information_class: u32,
        token_information: *mut c_void,
        token_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        hwnd: *mut c_void,
        operation: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show_cmd: i32,
    ) -> isize;
}

fn nt_query_information_process() -> Option<NtQueryInformationProcessFn> {
    static FN: OnceLock<Option<NtQueryInformationProcessFn>> = OnceLock::new();
    *FN.get_or_init(|| unsafe {
        let module = GetModuleHandleW(wide("ntdll.dll").as_ptr());
        if module.is_null() {
            return None;
        }
        let proc = GetProcAddress(module, b"NtQueryInformationProcess\0".as_ptr());
        if proc.is_null() {
            return None;
        }
        Some(std::mem::transmute::<
            *const c_void,
            NtQueryInformationProcessFn,
        >(proc))
    })
}

pub(super) fn process_command_line(pid: u32) -> NativeCmdOutcome {
    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
    const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005u32 as i32;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
    const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023u32 as i32;
    const STATUS_ACCESS_DENIED: i32 = 0xC000_0022u32 as i32;

    let Some(query) = nt_query_information_process() else {
        return NativeCmdOutcome::Failed;
    };
    let raw_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw_handle.is_null() {
        return if unsafe { GetLastError() } == ERROR_ACCESS_DENIED {
            NativeCmdOutcome::Denied
        } else {
            NativeCmdOutcome::Failed
        };
    }
    let handle = OwnedHandle(raw_handle);
    let mut needed = 0u32;
    let status = unsafe {
        query(
            handle.0,
            PROCESS_COMMAND_LINE_INFORMATION,
            null_mut(),
            0,
            &mut needed,
        )
    };
    if status == STATUS_ACCESS_DENIED {
        return NativeCmdOutcome::Denied;
    }
    if !matches!(
        status,
        STATUS_BUFFER_OVERFLOW | STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_TOO_SMALL
    ) {
        return NativeCmdOutcome::Failed;
    }
    let min_bytes = std::mem::size_of::<UnicodeString>();
    if (needed as usize) < min_bytes || needed > 1024 * 1024 {
        return NativeCmdOutcome::Failed;
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(8) + 8];
    let mut ret_len = 0u32;
    let status = unsafe {
        query(
            handle.0,
            PROCESS_COMMAND_LINE_INFORMATION,
            buf.as_mut_ptr().cast(),
            (buf.len() * std::mem::size_of::<u64>()) as u32,
            &mut ret_len,
        )
    };
    if status == STATUS_ACCESS_DENIED {
        return NativeCmdOutcome::Denied;
    }
    if status < 0 {
        return NativeCmdOutcome::Failed;
    }
    decode_unicode_string(&buf).map_or(NativeCmdOutcome::Failed, NativeCmdOutcome::Ok)
}

pub(super) fn process_image_dir(pid: u32, expected_name: &str) -> Option<PathBuf> {
    let raw_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw_handle.is_null() {
        return None;
    }
    let handle = OwnedHandle(raw_handle);
    let mut buf = vec![0u16; 32768];
    let mut n = buf.len() as u32;
    if unsafe { QueryFullProcessImageNameW(handle.0, 0, buf.as_mut_ptr(), &mut n) } == 0 {
        return None;
    }
    let image = PathBuf::from(OsString::from_wide(&buf[..n as usize]));
    image
        .file_name()
        .is_some_and(|f| f.eq_ignore_ascii_case(std::ffi::OsStr::new(expected_name)))
        .then(|| image.parent().map(Path::to_path_buf))
        .flatten()
}

pub(super) fn is_elevated() -> bool {
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION_CLASS: u32 = 20;
    #[repr(C)]
    struct TokenElevation {
        token_is_elevated: u32,
    }
    let mut token: HANDLE = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let handle = OwnedHandle(token);
    let mut info = TokenElevation {
        token_is_elevated: 0,
    };
    let mut ret_len = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            handle.0,
            TOKEN_ELEVATION_CLASS,
            (&mut info as *mut TokenElevation).cast(),
            std::mem::size_of::<TokenElevation>() as u32,
            &mut ret_len,
        )
    };
    ok != 0 && info.token_is_elevated != 0
}

pub(super) fn relaunch_as_administrator() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let exe_w: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    if exe_w[..exe_w.len() - 1].contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid executable path",
        ));
    }
    let verb = wide("runas");
    let rc = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            exe_w.as_ptr(),
            null_mut(),
            null_mut(),
            1, // SW_SHOWNORMAL
        )
    };
    if rc > 32 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
pub(super) fn fixed(p: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = p.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    for part in p.components() {
        if let Component::Normal(n) = part {
            let name = n.to_string_lossy();
            if unsafe_windows_name(&name) {
                return false;
            }
        }
    }
    unsafe { GetDriveTypeW([letter as u16, 58, 92, 0].as_ptr()) == 3 }
}
pub(super) fn running(images: &mut Images, auto: bool, stage: &mut Stage) -> (Vec<u32>, Vec<u32>) {
    let mut ux = vec![];
    let mut ids = vec![];
    // Toolhelp snapshots contain executable names and PIDs. Only open matching
    // processes in this interactive session, with limited query rights.
    unsafe {
        let mut session = 0;
        if ProcessIdToSessionId(std::process::id(), &mut session) == 0 {
            if GetLastError() == ERROR_ACCESS_DENIED {
                *stage = Stage::Access;
            } else {
                *stage = Stage::Searching;
            }
            return (ids, ux);
        }
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            if GetLastError() == ERROR_ACCESS_DENIED {
                *stage = Stage::Access;
            } else {
                *stage = Stage::Searching;
            }
            return (ids, ux);
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut ok = Process32FirstW(snap, &mut entry);
        while ok != 0 {
            let pid = entry.th32ProcessID;
            let name = String::from_utf16_lossy(
                &entry.szExeFile[..entry.szExeFile.iter().position(|&x| x == 0).unwrap_or(260)],
            );
            let mut sid = 0;
            if (name.eq_ignore_ascii_case("LeagueClient.exe")
                || name.eq_ignore_ascii_case("LeagueClientUx.exe"))
                && ProcessIdToSessionId(pid, &mut sid) != 0
                && sid == session
            {
                if name.eq_ignore_ascii_case("LeagueClient.exe") {
                    ids.push(pid)
                } else {
                    ux.push(pid)
                }
                if auto {
                    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                    let mut buf = vec![0u16; 32768];
                    let mut n = buf.len() as u32;
                    if !h.is_null()
                        && QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) != 0
                    {
                        let image = PathBuf::from(OsString::from_wide(&buf[..n as usize]));
                        if image
                            .file_name()
                            .is_some_and(|n| n.eq_ignore_ascii_case(std::ffi::OsStr::new(&name)))
                            && let Some(dir) = image.parent()
                        {
                            if name.eq_ignore_ascii_case("LeagueClient.exe") {
                                images.main = Some(dir.to_owned());
                            } else {
                                images.ux.push(dir.to_owned());
                            }
                        }
                    }
                    if !h.is_null() {
                        CloseHandle(h);
                    }
                }
            }
            ok = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
    }
    ux.sort_unstable();
    (ids, ux)
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub(super) fn installed(files: &mut Vec<PathBuf>) -> (std::collections::HashSet<PathBuf>, usize) {
    let mut found = std::collections::HashSet::new();
    if let Some(root) = std::env::var_os("ProgramData") {
        let manifest = PathBuf::from(root).join("Riot Games/RiotClientInstalls.json");
        if checked(&manifest)
            .ok()
            .flatten()
            .is_some_and(|m| m.is_file() && m.len() <= 262144)
            && let Ok(data) = std::fs::read(&manifest)
        {
            manifest_candidates(&data, files, |dir| {
                if !game_dir(dir) {
                    return false;
                }
                found.insert(dir.join("lockfile"));
                true
            });
        }
    }
    for (key, value) in [
        (r"SOFTWARE\Tencent\LOL", "InstallPath"),
        (
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\LeagueClient.exe",
            "",
        ),
        (
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Riot Game league_of_legends.live",
            "InstallLocation",
        ),
    ] {
        for view in [RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY] {
            let mut buf = vec![0u16; 32768];
            let mut bytes = (buf.len() * 2) as u32;
            let status = unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    wide(key).as_ptr(),
                    wide(value).as_ptr(),
                    view | RRF_RT_REG_SZ,
                    null_mut(),
                    buf.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            if status == 0 && bytes >= 2 {
                let mut p = PathBuf::from(OsString::from_wide(&buf[..bytes as usize / 2 - 1]));
                if value.is_empty() {
                    p.pop();
                }
                files.extend(paths(&p));
            }
        }
    }
    let direct = files.len();
    for drive in 'A'..='Z' {
        let root = PathBuf::from(format!("{drive}:/"));
        if fixed(&root) {
            add_wegame(&root, files, &mut found);
            for name in [
                "Riot Games/League of Legends",
                "WeGameApps/英雄联盟",
                "英雄联盟",
                "Program Files (x86)/腾讯游戏/英雄联盟",
                "腾讯游戏/英雄联盟",
                "WeGameApps/英雄联盟(国服)",
            ] {
                files.extend(paths(&root.join(name)))
            }
        }
    }
    (found, direct)
}

#[cfg(test)]
#[test]
fn manifest_windows_path_components() {
    let dir = manifest_directory("D:/游戏 安装/Launcher/../LeagueClient/").unwrap();
    let path = Path::new(&dir);
    assert!(path.is_absolute());
    assert_eq!(path, Path::new(r"D:\游戏 安装\LeagueClient"));
    assert!(!local(Path::new("D:/游戏 安装/Launcher/../LeagueClient/")));
    assert!(!fixed(Path::new("D:/NUL.txt/LeagueClient")));
}
