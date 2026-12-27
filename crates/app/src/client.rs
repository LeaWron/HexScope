use super::*;
use std::path::PathBuf;

const KEY: &str = "local_client_dir";
const INVALID: &str = "目录无效，请选择本机磁盘上的游戏文件夹";

fn directory(value: &str) -> Option<PathBuf> {
    let path = value.trim().replace('/', "\\");
    let path = path.trim_end_matches('\\');
    let bytes = path.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":\\" {
        return None;
    }
    for part in path[3..].split('\\') {
        let stem = part.split('.').next()?.trim_end().to_ascii_uppercase();
        if part.is_empty()
            || part.ends_with([' ', '.'])
            || part.contains([':', '*', '?', '"', '<', '>', '|'])
            || part.chars().any(char::is_control)
            || matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || (stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(
                    &stem[3..],
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        {
            return None;
        }
    }
    let last = path.rsplit('\\').next()?.to_ascii_lowercase();
    if last == "lockfile"
        || [
            ".exe", ".lnk", ".dll", ".txt", ".json", ".bat", ".cmd", ".log", ".yaml", ".ini",
            ".url",
        ]
        .iter()
        .any(|ext| last.ends_with(ext))
    {
        return None;
    }
    let dir = PathBuf::from(path);
    #[cfg(all(windows, not(test)))]
    if !native::local(bytes[0]) || !dir.is_dir() {
        return None;
    }
    Some(dir)
}

#[derive(Default)]
pub(super) struct Settings {
    pub(super) paused: bool,
    pub saved: Option<PathBuf>,
    pub(super) reset_requested: bool,
    manual: bool,
    draft: String,
    message: &'static str,
    #[cfg(windows)]
    picker: Option<std::sync::mpsc::Receiver<std::result::Result<Option<String>, ()>>>,
}

impl Settings {
    pub fn load(db: &Storage) -> Self {
        let mut state = Self::default();
        match db.setting(KEY) {
            Ok(None) => (),
            Ok(Some(s)) if s.is_empty() => (),
            Ok(Some(s)) => {
                state.saved = directory(&s);
                if state.saved.is_none() {
                    state.message = "目录无效，已回退到自动识别";
                }
            }
            _ => state.message = "无法读取有效目录，已回退到自动识别",
        }
        state
    }

    pub(super) fn detect(&mut self, worker: Option<&BridgeWorker>) {
        if let Some(w) = worker {
            w.set_client_dir(self.saved.clone());
            self.reset_requested = true;
        }
    }

    fn save(&mut self, input: Option<String>, db: &Storage, worker: Option<&BridgeWorker>) {
        let next = match input {
            None => None,
            Some(value) => match directory(&value) {
                Some(dir) => Some(dir),
                None => {
                    self.message = INVALID;
                    return;
                }
            },
        };
        let value = next.as_ref().and_then(|d| d.to_str()).unwrap_or_default();
        if db.save_setting(KEY, value).is_err() {
            self.message = "目录保存失败，原设置未更改";
            return;
        }
        self.saved = next;
        self.draft.clear();
        self.manual = false;
        self.detect(worker);
        self.message = if worker.is_none() {
            "设置已保存，检测服务未启动"
        } else if self.saved.is_some() {
            "目录已保存，已请求重新检测"
        } else {
            "已恢复自动识别，已请求重新检测"
        };
    }
}

impl Dashboard {
    pub(super) fn reset_client_view(&mut self) {
        if !std::mem::take(&mut self.client.reset_requested) {
            return;
        }
        self.replay.connect("");
        self.connected = None;
        self.sidebar_verified = false;
        self.region_pending = false;
        self.login = None;
        self.reset_history_session();
        self.live = None;
        self.pinned = None;
        self.bench.clear();
    }

    #[cfg(windows)]
    pub(super) fn poll_picker(&mut self) {
        let worker = self.worker.as_ref();
        let state = &mut self.client;
        if let Some(rx) = &state.picker {
            use std::sync::mpsc::TryRecvError;
            match rx.try_recv() {
                Err(TryRecvError::Empty) => (),
                result => {
                    state.picker = None;
                    match result {
                        Ok(Ok(Some(path))) => {
                            state.save(Some(path), &self.db, worker);
                            self.reset_client_view();
                        }
                        Ok(Ok(None)) => state.message = "未选择目录，可手动粘贴",
                        _ => {
                            state.manual = true;
                            state.message = "无法打开目录选择器，请手动粘贴";
                        }
                    }
                }
            }
        }
    }
    pub(super) fn client_hint(&self) -> (&'static str, &'static str) {
        if self.region_pending {
            return ("待识别大区", "未识别登录大区，请进入游戏大厅");
        }
        if self.connected.is_some() && self.login.is_none() {
            return ("待核验账号", "已连接游戏大厅，账号待核验");
        }
        if self.connected.is_some() {
            return ("已连接", "已连接游戏大厅");
        }
        self.worker
            .as_ref()
            .map(BridgeWorker::pending_connection_hint)
            .unwrap_or(("等待检测", "等待检测游戏大厅"))
    }
    pub(super) fn client_settings(&mut self, ui: &mut Ui) {
        let hint = self.client_hint().1;
        ui.row().w_fill().items_center().children(|ui| {
            ui.text(hint);
            ui.spacer();
            if ui.button("重新检测").clicked() {
                self.client.detect(self.worker.as_ref());
                self.client.message = if self.worker.is_some() {
                    "已请求重新检测"
                } else {
                    "检测服务未启动"
                };
            }
        });
        #[cfg(windows)]
        let disconnected = self.connected.is_none();
        let worker = self.worker.as_ref();
        let state = &mut self.client;
        ui.text(if state.saved.is_some() {
            "已指定游戏目录"
        } else {
            "自动识别"
        })
        .muted();
        ui.row().gap(8).children(|ui| {
            #[cfg(windows)]
            if state.picker.is_some() {
                ui.text("正在选择目录…");
                return;
            }
            #[cfg(windows)]
            if ui.button("选择游戏目录").clicked() {
                let (tx, rx) = std::sync::mpsc::channel();
                state.picker = Some(rx);
                state.manual = false;
                state.draft.clear();
                state.message = "";
                let _ = std::thread::Builder::new().spawn(move || {
                    let _ = tx.send(native::pick());
                });
                return;
            }
            if ui
                .button(if state.manual {
                    "取消填写"
                } else {
                    "手动粘贴目录"
                })
                .clicked()
            {
                state.manual = !state.manual;
                state.draft.clear();
                state.message = "";
            }
        });
        ui.row().gap(8).children(|ui| {
            if ui.button("恢复自动识别").clicked() {
                state.save(None, &self.db, worker);
            }
            #[cfg(windows)]
            if disconnected
                && !league_bridge::is_elevated()
                && worker.is_some_and(BridgeWorker::needs_elevation_hint)
                && ui.button("以管理员身份重启").clicked()
            {
                match league_bridge::relaunch_as_administrator() {
                    Ok(()) => std::process::exit(0),
                    Err(_) => state.message = "未授予权限或重启失败",
                }
            }
        });
        if state.manual {
            ui.row().gap(8).children(|ui| {
                if ui
                    .text_input(&mut state.draft)
                    .password()
                    .placeholder("游戏目录完整路径")
                    .w(310)
                    .changed()
                {
                    state.message = "目录尚未保存";
                }
                if ui.button("保存目录").clicked() {
                    state.save(Some(state.draft.clone()), &self.db, worker);
                }
            });
        }
        if !state.message.is_empty() {
            ui.text(state.message);
        }
        self.reset_client_view();
    }
}

#[test]
fn restart_preserves_queued_identity_across_disconnect() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    app.connected = Some(crate::sidebar::Card::new(
        &app.db,
        "R".into(),
        "old".into(),
        "",
    ));
    app.live = Some(Default::default());
    app.pinned = Some(42);
    app.bench.push(42);
    app.client.save(Some("bad".into()), &app.db, None);
    app.reset_client_view();
    assert_eq!(app.connected.as_ref().map(|c| c.name.as_str()), Some("old"));
    assert!(app.live.is_some());

    app.client.reset_requested = true;
    app.reset_client_view();
    assert!(app.connected.is_none() && app.live.is_none());
    assert!(app.pinned.is_none() && app.bench.is_empty());
    app.account = "old".into();
    app.apply_events([
        BridgeEvent::Account("new".into()),
        BridgeEvent::Connected("R".into(), "new".into()),
        BridgeEvent::Mode(AppMode::Offline),
    ]);
    assert_eq!(app.account, "new");
    assert!(app.connected.is_none());
    app.apply_events([BridgeEvent::Connected("R".into(), "new".into())]);
    app.reset_client_view();
    assert_eq!(app.account, "new");
    assert_eq!(app.connected.as_ref().map(|c| c.name.as_str()), Some("new"));
    app.apply_events([BridgeEvent::Account("next".into())]);
    assert!(app.connected.is_none());
    Ok(())
}

#[test]
fn local_preferences() -> Result<()> {
    #[cfg(windows)]
    assert_eq!(native::pick(), Ok(None));

    let db = Storage::open(":memory:")?;
    let mut state = Settings::load(&db);
    assert!(state.saved.is_none());
    state.save(Some("D:/游戏/英雄联盟/LeagueClient/".into()), &db, None);
    let expected = Some(PathBuf::from(r"D:\游戏\英雄联盟\LeagueClient"));
    assert_eq!(Settings::load(&db).saved, expected);
    for bad in [
        r"\\host\game",
        r"\\?\D:\game",
        r"\\.\C:",
        r"C:game",
        r"game",
        r"C:\..\game",
        r"D:\game\LeagueClient.exe",
        r"D:\lockfile",
        r"D:\NUL.txt",
        r"D:\game:other",
    ] {
        state.save(Some(bad.into()), &db, None);
        assert_eq!(state.message, INVALID);
        assert_eq!(Settings::load(&db).saved, expected);
    }
    state.save(None, &db, None);
    assert!(Settings::load(&db).saved.is_none());
    db.save_setting(KEY, "bad")?;
    assert!(!Settings::load(&db).message.is_empty());
    Ok(())
}

#[cfg(all(windows, test))]
mod native {
    pub fn pick() -> Result<Option<String>, ()> {
        Ok(None)
    }
}

#[cfg(all(windows, not(test)))]
mod native {
    use std::{ffi::c_void, ptr::null_mut};

    #[repr(C)]
    struct BrowseInfo {
        owner: *mut c_void,
        root: *const c_void,
        display: *mut u16,
        title: *const u16,
        flags: u32,
        callback: *const c_void,
        param: isize,
        image: i32,
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, mode: u32) -> i32;
        fn CoUninitialize();
        fn CoTaskMemFree(ptr: *mut c_void);
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHBrowseForFolderW(info: *mut BrowseInfo) -> *mut c_void;
        fn SHGetPathFromIDListW(item: *const c_void, path: *mut u16) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }

    pub fn local(letter: u8) -> bool {
        let root = [letter as u16, 58, 92, 0];
        // Removable or fixed local disk only, excluding mapped network drives.
        matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3)
    }

    pub fn pick() -> Result<Option<String>, ()> {
        let title: Vec<u16> = "选择英雄联盟安装目录或 LeagueClient 文件夹"
            .encode_utf16()
            .chain([0])
            .collect();
        let mut display = [0u16; 260];
        let mut path = [0u16; 260];
        let mut info = BrowseInfo {
            owner: null_mut(),
            root: null_mut(),
            display: display.as_mut_ptr(),
            title: title.as_ptr(),
            flags: 0x01 | 0x40 | 0x200, // filesystem folders, new dialog, no create-folder button
            callback: null_mut(),
            param: 0,
            image: 0,
        };
        // Dedicated STA thread. Both MAX_PATH buffers live through the synchronous calls.
        unsafe {
            if CoInitializeEx(null_mut(), 2) < 0 {
                return Err(());
            }
            let item = SHBrowseForFolderW(&mut info);
            let ok = !item.is_null() && SHGetPathFromIDListW(item, path.as_mut_ptr()) != 0;
            CoTaskMemFree(item);
            CoUninitialize();
            if item.is_null() {
                return Ok(None);
            }
            if !ok {
                return Err(());
            }
        }
        let end = path.iter().position(|c| *c == 0).ok_or(())?;
        String::from_utf16(&path[..end]).map(Some).map_err(|_| ())
    }
}
