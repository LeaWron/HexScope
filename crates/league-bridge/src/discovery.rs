use super::*;
use std::sync::{Mutex, atomic::AtomicBool};
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Stage {
    Searching,
    #[cfg(windows)]
    Multiple,
    Missing,
    #[cfg(any(windows, test))]
    Installed,
    #[cfg(any(windows, test))]
    Running,
    #[cfg(any(windows, test))]
    NoRecords,
    #[cfg(any(windows, test))]
    Rejected,
    #[cfg(any(windows, test))]
    DetectionFailed,
    Timeout,
    Invalid,
    Waiting,
    Access,
    FileDenied,
    FileBusy,
    FileRead,
    FileEmpty,
    SelectedEmpty,
    #[cfg(any(windows, test))]
    EmptyDenied,
    #[cfg(any(windows, test))]
    EmptyTimeout,
    #[cfg(any(windows, test))]
    EmptyFailed,
    #[cfg(any(windows, test))]
    Queued,
    #[cfg(any(windows, test))]
    Ambiguous,
    #[cfg(any(windows, test))]
    EmptyQueued,
    #[cfg(any(windows, test))]
    EmptyAmbiguous,
    #[cfg(any(windows, test))]
    EmptyNoRecords,
    #[cfg(any(windows, test))]
    EmptyRejected,
    #[cfg(any(windows, test))]
    EmptyChecking,
    FileInvalid,
    #[cfg(any(windows, test))]
    Mismatch,
    Initialization,
    Connection,
    Refused,
    Phase,
    Identity,
    Ready,
}
impl Stage {
    pub fn hint(self) -> (&'static str, &'static str) {
        use Stage::*;
        match self {
            Searching => ("正在检测客户端", "正在检查本机游戏客户端。"),
            #[cfg(windows)]
            Multiple => (
                "检测到多个客户端",
                "无法唯一确定客户端，请选择对应的本机游戏目录。",
            ),
            #[cfg(any(windows, test))]
            Installed => (
                "安装目录缺少连接文件",
                "已找到游戏安装目录，未找到连接文件，将自动重试。",
            ),
            #[cfg(any(windows, test))]
            Running => ("正在检测连接", "客户端已运行，正在后台检测本地连接。"),
            #[cfg(any(windows, test))]
            NoRecords => (
                "检测未返回记录",
                "客户端已运行，助手尚未连接大厅。自动检测未返回记录，将自动重试。",
            ),
            #[cfg(any(windows, test))]
            Rejected => (
                "检测信息未通过检查",
                "客户端已运行，助手尚未连接大厅。自动检测返回的信息未通过检查，将自动重试。",
            ),
            #[cfg(any(windows, test))]
            DetectionFailed => ("客户端检测失败", "后台检测任务失败，将自动重试。"),
            Timeout => ("连接初始化超时", "本地连接初始化超时，将自动重试。"),
            Missing => (
                "未找到客户端",
                "自动发现暂无可用客户端，可选择游戏根目录或 LeagueClient 目录。",
            ),
            Invalid => (
                "请检查游戏目录",
                "请选择本机有效的游戏根目录或 LeagueClient 目录，或恢复自动识别。",
            ),
            Waiting => (
                "指定目录未就绪",
                "所选目录中尚未发现就绪的客户端，请核对安装位置或恢复自动识别。",
            ),
            Access => ("本机访问被拒绝", "本机拒绝了检测所需的访问，将自动重试。"),
            FileDenied => ("连接文件访问被拒绝", "访问连接文件时被拒绝，将自动重试。"),
            FileBusy => (
                "连接文件共享冲突",
                "连接文件存在共享或锁定冲突，将自动重试。",
            ),
            #[cfg(any(windows, test))]
            Queued => ("等待后台检测", "上次检测尚未退出，正在排队等待自动检测。"),
            #[cfg(any(windows, test))]
            Ambiguous => (
                "检测结果不唯一",
                "自动检测发现多个候选，无法唯一确定连接，将自动重试。",
            ),
            #[cfg(any(windows, test))]
            EmptyQueued => (
                "连接文件为空",
                "连接文件为空，上次检测尚未退出，正在排队等待自动检测。",
            ),
            #[cfg(any(windows, test))]
            EmptyAmbiguous => (
                "连接文件为空",
                "连接文件为空，自动检测发现多个候选，无法唯一确定连接，将自动重试。",
            ),
            #[cfg(any(windows, test))]
            EmptyNoRecords => (
                "连接文件为空",
                "客户端已运行，助手尚未连接大厅。连接文件为空，自动检测未返回记录，将自动重试。",
            ),
            #[cfg(any(windows, test))]
            EmptyRejected => (
                "连接文件为空",
                "客户端已运行，助手尚未连接大厅。连接文件为空，自动检测返回的信息未通过检查，将自动重试。",
            ),
            #[cfg(any(windows, test))]
            EmptyChecking => ("连接文件为空", "连接文件为空，正在后台检测本地连接。"),
            #[cfg(any(windows, test))]
            EmptyFailed => ("连接文件为空", "连接文件为空，后台检测失败，将自动重试。"),
            #[cfg(any(windows, test))]
            EmptyTimeout => ("连接文件为空", "连接文件为空，后台检测超时，将自动重试。"),
            #[cfg(any(windows, test))]
            EmptyDenied => (
                "连接文件为空",
                "连接文件为空，后台检测访问被拒绝，将自动重试。",
            ),
            FileEmpty => ("连接文件为空", "连接文件为空，将自动重试。"),
            SelectedEmpty => (
                "连接文件为空",
                "所选目录的连接文件为空。可点击「恢复自动识别」，或等待自动重试。",
            ),
            FileRead => ("连接文件读取失败", "无法读取连接文件，将自动重试。"),
            FileInvalid => (
                "连接文件检查未通过",
                "连接文件未通过安全、类型、大小或格式检查，将自动重试。",
            ),
            #[cfg(any(windows, test))]
            Mismatch => (
                "客户端进程不匹配",
                "连接文件与当前会话的客户端进程不符，将自动重试。",
            ),
            Initialization => ("本地连接初始化失败", "本地连接初始化失败，将自动重试。"),
            Connection => (
                "本地接口连接失败",
                "暂时无法连接客户端本地接口，将自动重试。",
            ),
            Refused => ("本地接口拒绝访问", "客户端本地接口拒绝了请求，将重新检测。"),
            Phase => ("等待游戏阶段", "客户端尚未返回有效的游戏阶段，将自动重试。"),
            Identity => ("等待身份信息", "游戏阶段已获取，客户端身份信息尚未就绪。"),
            Ready => (
                "客户端已连接",
                "本地客户端已连接，游戏阶段和身份信息已就绪。",
            ),
        }
    }
}
pub(super) struct Control {
    pub dir: Option<PathBuf>,
    pub active: Arc<AtomicBool>,
    pub stage: Stage,
}
impl Control {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            active: Arc::new(AtomicBool::new(true)),
            stage: Stage::Searching,
        }
    }
    pub fn replace(&mut self, dir: Option<PathBuf>) {
        self.active.store(false, Ordering::Release);
        *self = Self::new(dir);
    }
}
pub(super) type SharedControl = Arc<Mutex<Control>>;
fn paths(dir: &Path) -> Vec<PathBuf> {
    let name = dir.file_name().and_then(|v| v.to_str()).unwrap_or("");
    let root = if name.eq_ignore_ascii_case("game") {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
    if name.eq_ignore_ascii_case("leagueclient") {
        vec![dir.join("lockfile")]
    } else {
        vec![root.join("LeagueClient/lockfile"), root.join("lockfile")]
    }
}
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub(super) fn is_elevated() -> bool {
    win::is_elevated()
}
#[cfg(windows)]
pub(super) fn relaunch_as_administrator() -> std::io::Result<()> {
    win::relaunch_as_administrator()
}

#[cfg(any(windows, test))]
#[repr(C)]
pub(super) struct UnicodeString {
    pub length: u16,
    pub maximum_length: u16,
    pub buffer: *const u16,
}

#[cfg(any(windows, test))]
pub(super) fn decode_unicode_string(buf: &[u64]) -> Option<String> {
    let byte_cap = buf.len().checked_mul(std::mem::size_of::<u64>())?;
    if byte_cap < std::mem::size_of::<UnicodeString>() {
        return None;
    }
    let base = buf.as_ptr() as usize;
    let end = base.checked_add(byte_cap)?;
    // SAFETY: buf is 8-byte aligned and at least size_of::<UnicodeString>() bytes long.
    let us = unsafe { std::ptr::read(buf.as_ptr().cast::<UnicodeString>()) };
    let len = us.length as usize;
    if len == 0 || len % 2 != 0 || us.buffer.is_null() {
        return None;
    }
    let ptr = us.buffer as usize;
    if ptr % std::mem::align_of::<u16>() != 0
        || ptr < base
        || ptr.checked_add(len).is_none_or(|e| e > end)
    {
        return None;
    }
    // SAFETY: ptr is 2-byte aligned and [ptr, ptr + len) lies strictly within buf.
    let units = unsafe { std::slice::from_raw_parts(us.buffer, len / 2) };
    Some(String::from_utf16_lossy(units))
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NativeCmdOutcome {
    Ok(String),
    Denied,
    Failed,
}

#[cfg(any(windows, test))]
enum UxDiscovery {
    Unique(LcuConfig),
    Multiple,
    None { saw_record: bool, saw_denied: bool },
}

#[cfg(any(windows, test))]
fn resolve_ux_configs(
    ux: &[u32],
    ids: &[u32],
    mut read_cmd: impl FnMut(u32) -> NativeCmdOutcome,
) -> UxDiscovery {
    let mut matched: Vec<(Option<u32>, LcuConfig)> = Vec::new();
    let mut saw_record = false;
    let mut saw_denied = false;
    for &pid in ux {
        match read_cmd(pid) {
            NativeCmdOutcome::Ok(cmd) => {
                if !cmd.trim().is_empty() {
                    saw_record = true;
                }
                if let Some((app_pid, cfg)) = parse_client_args_with_pid(&cmd) {
                    if let Some(existing) = matched
                        .iter_mut()
                        .find(|(_, c)| c.port == cfg.port && c.password == cfg.password)
                    {
                        if existing.1.platform_id.is_empty() && !cfg.platform_id.is_empty() {
                            existing.1.platform_id = cfg.platform_id;
                        }
                        if existing.0.is_none() {
                            existing.0 = app_pid;
                        }
                    } else {
                        matched.push((app_pid, cfg));
                    }
                }
            }
            NativeCmdOutcome::Denied => saw_denied = true,
            NativeCmdOutcome::Failed => {}
        }
    }
    if matched.len() > 1 && !ids.is_empty() {
        let filtered: Vec<_> = matched
            .iter()
            .filter(|(app_pid, _)| app_pid.is_some_and(|p| ids.contains(&p)))
            .cloned()
            .collect();
        if !filtered.is_empty() {
            matched = filtered;
        }
    }
    match matched.len() {
        0 => UxDiscovery::None {
            saw_record,
            saw_denied,
        },
        1 => UxDiscovery::Unique(matched.pop().unwrap().1),
        _ => UxDiscovery::Multiple,
    }
}

#[cfg(any(windows, test))]
fn normalize_dir_key(p: &Path) -> String {
    p.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

#[cfg(any(windows, test))]
fn dir_matches_client(selected: &Path, exe_dir: &Path) -> bool {
    let target = normalize_dir_key(exe_dir);
    let sel = normalize_dir_key(selected);
    if target.is_empty() || sel.is_empty() {
        return false;
    }
    let last = sel.rsplit('\\').next().unwrap_or("");
    let root = if last == "game" {
        sel.rsplit_once('\\').map_or(sel.as_str(), |(p, _)| p)
    } else {
        sel.as_str()
    };
    if last == "leagueclient" {
        target == sel
    } else {
        target == root || target == format!("{root}\\leagueclient")
    }
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct ResumeCache {
    active_pid: Option<u32>,
    saved: Option<(u32, LcuConfig)>,
}
#[cfg(any(windows, test))]
impl ResumeCache {
    fn observe_pids(&mut self, ids: &[u32]) {
        if ids.len() == 1 {
            let pid = ids[0];
            self.active_pid = Some(pid);
            if self.saved.as_ref().is_some_and(|(p, _)| *p != pid) {
                self.saved = None;
            }
        } else {
            self.active_pid = None;
            if ids.is_empty() {
                self.saved = None;
            }
        }
    }
    fn remember(&mut self, cfg: &LcuConfig) {
        if let Some(pid) = self.active_pid {
            self.saved = Some((pid, cfg.clone()));
        }
    }
    fn get(&self, pid: u32) -> Option<LcuConfig> {
        self.saved
            .as_ref()
            .filter(|(p, _)| *p == pid)
            .map(|(_, c)| c.clone())
    }
    fn clear(&mut self) {
        self.saved = None;
    }
}
#[cfg(any(windows, test))]
thread_local! {
    static RESUME: std::cell::RefCell<ResumeCache> = Default::default();
}
#[cfg(windows)]
pub(super) fn remember_connected(cfg: &LcuConfig) {
    RESUME.with_borrow_mut(|r| r.remember(cfg));
}
#[cfg(windows)]
pub(super) fn clear_resume_cache() {
    RESUME.with_borrow_mut(ResumeCache::clear);
}
fn local(p: &Path) -> bool {
    if !p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    #[cfg(windows)]
    if !win::fixed(p) {
        return false;
    }
    #[cfg(not(windows))]
    if p.to_string_lossy().starts_with("//") {
        return false;
    }
    true
}
fn checked(path: &Path) -> std::io::Result<Option<std::fs::Metadata>> {
    if !local(path) {
        return Ok(None);
    }
    for component in path
        .ancestors()
        .filter(|p| p.parent().is_some())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let m = std::fs::symlink_metadata(component)?;
        if m.is_symlink() {
            return Ok(None);
        }
        #[cfg(windows)]
        if std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0 {
            return Ok(None);
        }
        if component == path {
            return Ok(Some(m));
        }
    }
    Ok(None)
}
fn file_error(e: std::io::Error) -> Stage {
    use std::io::ErrorKind::*;
    match e.kind() {
        NotFound => Stage::Waiting,
        _ if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) => Stage::FileBusy,
        PermissionDenied => Stage::FileDenied,
        InvalidData => Stage::FileInvalid,
        _ => Stage::FileRead,
    }
}
#[cfg(test)]
#[cfg(not(windows))]
fn read(path: &Path) -> std::result::Result<(u32, LcuConfig), Stage> {
    let m = checked(path)
        .map_err(file_error)?
        .ok_or(Stage::FileInvalid)?;
    read_checked(path, &m)
}
fn regular(file: &std::fs::File) -> std::result::Result<(), Stage> {
    let meta = file.metadata().map_err(file_error)?;
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
        return Err(Stage::FileInvalid);
    }
    if !meta.is_file() || meta.len() > 4096 {
        return Err(Stage::FileInvalid);
    }
    Ok(())
}
fn open_regular(path: &Path) -> std::result::Result<std::fs::File, Stage> {
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(file_error)?;
    regular(&file)?;
    if !checked(path)
        .map_err(file_error)?
        .is_some_and(|m| m.is_file())
    {
        return Err(Stage::FileInvalid);
    }
    Ok(file)
}

fn read_checked(
    path: &Path,
    m: &std::fs::Metadata,
) -> std::result::Result<(u32, LcuConfig), Stage> {
    if !m.is_file() || m.len() > 4096 {
        return Err(Stage::FileInvalid);
    }
    use std::io::Read;
    let mut file = open_regular(path)?;
    let mut raw = String::new();
    (&mut file)
        .take(4096)
        .read_to_string(&mut raw)
        .map_err(file_error)?;
    regular(&file)?;
    if raw.is_empty() {
        return Err(Stage::FileEmpty);
    }
    parse_lockfile(&raw)
        .and_then(|c| Some((raw.trim().split(':').nth(1)?.parse().ok()?, c)))
        .ok_or(Stage::FileInvalid)
}
fn retain_reason(stage: &mut Stage, reason: Stage, relevant: bool) {
    use Stage::*;
    let rank = |s| match s {
        #[cfg(any(windows, test))]
        Mismatch => 8,
        FileBusy | FileDenied => 7,
        FileEmpty => 6,
        FileInvalid => 5,
        FileRead => 3,
        Access => 2,
        #[cfg(any(windows, test))]
        Installed => 1,
        _ => 0,
    };
    if !relevant {
        return;
    }
    if rank(reason) > rank(*stage) {
        *stage = reason;
    }
}
#[cfg(any(windows, test))]
fn before_detection(primary: Stage, secondary: Stage) -> Stage {
    if primary == Stage::Running && secondary == Stage::FileEmpty {
        secondary
    } else {
        primary
    }
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct Images {
    main: Option<PathBuf>,
    ux: Vec<PathBuf>,
}

#[cfg(any(windows, test))]
impl Images {
    // Keep existing layout probes, but promote only the exact executable directory.
    fn append(self, files: &mut Vec<PathBuf>) -> (Option<PathBuf>, Vec<PathBuf>) {
        let active = self
            .main
            .as_deref()
            .filter(|d| game_dir(d))
            .map(|d| d.join("lockfile"));
        if let Some(path) = &active {
            files.insert(0, path.clone());
        }
        let mut verified: Vec<_> = active.iter().cloned().collect();
        if let Some(dir) = &self.main {
            files.extend(paths(dir));
        }
        for dir in self.ux {
            let probes = paths(&dir);
            // A matching UX already shares the main path. Without a visible
            // main image, a UX can verify an existing probe but cannot identify the instance.
            let file = dir.join("lockfile");
            if self.main.is_none() && probes.contains(&file) && game_dir(&dir) {
                verified.push(file);
            }
            files.extend(probes);
        }
        (active, verified)
    }
}

#[cfg(any(windows, test))]
fn wake_order<T>(samples: &mut Vec<(PathBuf, Option<T>)>, active: Option<&Path>) {
    samples.sort_by_key(|(path, state)| (Some(path.as_path()) != active, state.is_none()));
    let mut seen = std::collections::HashSet::new();
    samples.retain(|(path, _)| seen.insert(PathBuf::from(path.as_os_str().to_ascii_lowercase())));
    samples.truncate(wake::MAX);
}

#[cfg(any(windows, test))]
fn current_reason(current: Stage, other: Stage) -> Stage {
    if current == Stage::Running {
        other
    } else {
        current
    }
}

#[cfg(all(test, unix))]
#[test]
fn image_priority_and_bounded_replacement() {
    use std::fs;
    let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "bridge-images-{}-{}",
        std::process::id(),
        now()
    ));
    let dir = root.join("custom");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("lockfile");
    let stale = root.join("PBE");
    let images = || Images {
        main: Some(dir.clone()),
        ux: vec![stale.clone(), dir.clone()],
    };
    fs::write(dir.join("LeagueClient.exe"), []).unwrap();
    assert!(images().append(&mut vec![]).1.is_empty());
    fs::write(dir.join("LeagueClientUx.exe"), []).unwrap();
    let mut files = vec![stale.join("lockfile")];
    let (active, verified) = images().append(&mut files);
    assert_eq!(verified, [file.clone()]);
    assert_eq!(files[0], file);
    assert!(files.contains(&stale.join("lockfile")));
    let old = files.clone();
    assert_eq!(Images::default().append(&mut files), (None, vec![]));
    assert_eq!(files, old);
    assert_eq!(
        Images {
            main: None,
            ux: vec![dir.clone()]
        }
        .append(&mut vec![]),
        (None, vec![file.clone()])
    );
    for reverse in [false, true] {
        let mut samples: Vec<_> = (0..wake::MAX)
            .map(|i| (root.join(i.to_string()), None))
            .collect();
        samples.push((stale.clone(), Some(())));
        samples.push((file.clone(), None));
        samples.push((root.join("pbe"), Some(())));
        if reverse {
            samples.reverse();
        }
        wake_order(&mut samples, active.as_deref());
        assert_eq!(samples.len(), wake::MAX);
        assert_eq!(samples[0].0, file);
        assert!(
            samples[1]
                .0
                .as_os_str()
                .eq_ignore_ascii_case(stale.as_os_str())
        );
        assert!(samples[2].1.is_none());
    }
    fs::write(&file, []).unwrap();
    let zero = checked(&file).unwrap().unwrap();
    fs::remove_file(&file).unwrap();
    let mut data = b"LeagueClient:101:202:fixture:https".to_vec();
    data.resize(4096, b' ');
    fs::write(&file, &data).unwrap();
    assert!(read_checked(&file, &zero).is_ok());
    data.push(b' ');
    fs::write(&file, &data).unwrap();
    assert!(matches!(
        read_checked(&file, &zero),
        Err(Stage::FileInvalid)
    ));
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(dir.join("LeagueClient.exe"), &file).unwrap();
    assert!(matches!(
        read_checked(&file, &zero),
        Err(Stage::FileInvalid)
    ));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(test)]
#[test]
fn instance_diagnostic_precedes_other_installs() {
    for other in [Stage::Mismatch, Stage::FileEmpty] {
        assert_eq!(current_reason(Stage::FileDenied, other), Stage::FileDenied);
        assert_eq!(current_reason(Stage::Running, other), other);
    }
}

pub(super) fn candidates(dir: Option<&Path>, custom: Option<&Path>) -> (Vec<LcuConfig>, Stage) {
    #[cfg(windows)]
    let mut samples = Vec::new();
    let mut files = Vec::new();
    let mut stage = Stage::Missing;
    if let Some(d) = dir {
        reset_pending();
        if !local(d) {
            return (vec![], Stage::Invalid);
        }
        stage = match checked(d) {
            Ok(Some(m)) if m.is_dir() => Stage::Waiting,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Stage::Access,
            _ => return (vec![], Stage::Invalid),
        };
        files.extend(paths(d));
    } else {
        files.extend(custom.map(PathBuf::from));
        files.extend(std::env::var_os("LOL_LOCKFILE").map(PathBuf::from));
    }
    #[cfg(windows)]
    let mut images = Images::default();
    #[cfg(windows)]
    let (ids, ux) = win::running(&mut images, dir.is_none(), &mut stage);
    #[cfg(windows)]
    RESUME.with_borrow_mut(|r| r.observe_pids(&ids));
    #[cfg(windows)]
    let (verified, direct, active) = if dir.is_none() {
        if ids.len() != 1 {
            if ids.is_empty() && ux.is_empty() && !matches!(stage, Stage::Access | Stage::Searching)
            {
                reset_pending();
            } else {
                WATCH.with_borrow_mut(wake::Watch::disarm);
                PENDING.with_borrow_mut(Pending::invalidate);
            }
        }
        if ids.len() > 1 {
            return (vec![], Stage::Multiple);
        }
        if ids.is_empty() && ux.is_empty() {
            return (vec![], stage);
        }
        let (active, image_files) = images.append(&mut files);
        let (mut found, direct) = win::installed(&mut files);
        found.extend(image_files);
        stage = if !found.is_empty() {
            Stage::Installed
        } else {
            Stage::Running
        };
        (found, direct, active)
    } else {
        (Default::default(), files.len(), None)
    };
    let mut result = vec![];
    let mut seen = std::collections::HashSet::new();
    #[cfg(windows)]
    let mut fallback = Stage::Running;
    #[cfg(windows)]
    let mut current = Stage::Running;
    for (_index, file) in files.into_iter().enumerate() {
        if !seen.insert(file.clone()) {
            continue;
        }
        #[cfg(not(windows))]
        let (diagnostic, primary) = (&mut stage, true);
        #[cfg(windows)]
        // Default paths can supply candidates, but their errors are secondary.
        let (diagnostic, primary) = if active.as_ref() == Some(&file) {
            (&mut current, true)
        } else if _index < direct || verified.contains(&file) {
            (&mut stage, true)
        } else {
            (&mut fallback, false)
        };
        let metadata = checked(&file).map_err(file_error);
        let outcome = match &metadata {
            Ok(Some(m)) => read_checked(&file, m),
            Ok(None) => Err(Stage::FileInvalid),
            Err(reason) => Err(*reason),
        };
        #[cfg(windows)]
        if verified.contains(&file)
            && matches!(
                outcome,
                Err(Stage::Waiting | Stage::FileEmpty | Stage::FileBusy)
            )
        {
            if let Some(state) = wake::baseline(metadata, matches!(outcome, Err(Stage::FileBusy))) {
                samples.push((file.clone(), state));
            }
        }
        match outcome {
            #[cfg(windows)]
            Ok((pid, _)) if !ids.contains(&pid) => retain_reason(diagnostic, Stage::Mismatch, true),
            Ok((_, c)) => result.push(c),
            // Secondary access errors must not hide an empty fallback.
            Err(reason) => retain_reason(
                diagnostic,
                reason,
                primary || !matches!(reason, Stage::FileDenied | Stage::FileBusy),
            ),
        }
    }
    // Secondary errors must never replace a pending or completed detection.
    #[cfg(windows)]
    {
        stage = current_reason(current, before_detection(stage, fallback));
        wake_order(&mut samples, active.as_deref());
        if dir.is_none() && ids.len() == 1 {
            WATCH.with_borrow_mut(|w| {
                w.observe(std::time::Instant::now(), ids[0], ux.len(), samples)
            });
        }
    }
    // Primary Akari-style native command-line detection (NtQueryInformationProcess).
    #[cfg(windows)]
    let (native_resolved, native_denied, native_rejected) = if dir.is_none() && !ux.is_empty() {
        match resolve_ux_configs(&ux, &ids, win::process_command_line) {
            UxDiscovery::Unique(c) => {
                if let Some(file) = result
                    .iter_mut()
                    .find(|f| f.port == c.port && f.password == c.password)
                {
                    if !c.platform_id.is_empty() {
                        file.platform_id = c.platform_id;
                    }
                } else {
                    result.push(c);
                }
                (true, false, false)
            }
            UxDiscovery::Multiple => return (vec![], Stage::Multiple),
            UxDiscovery::None {
                saw_record,
                saw_denied,
            } => (false, saw_denied, saw_record),
        }
    } else if let Some(d) = dir
        && result.is_empty()
        && !ux.is_empty()
    {
        let matching_ux: Vec<u32> = ux
            .iter()
            .copied()
            .filter(|&pid| {
                win::process_image_dir(pid, "LeagueClientUx.exe")
                    .is_some_and(|exe_dir| dir_matches_client(d, &exe_dir))
            })
            .collect();
        if matching_ux.is_empty() {
            (false, false, false)
        } else {
            match resolve_ux_configs(&matching_ux, &ids, win::process_command_line) {
                UxDiscovery::Unique(c) => {
                    result.push(c);
                    (true, false, false)
                }
                UxDiscovery::Multiple => return (vec![], Stage::Multiple),
                UxDiscovery::None {
                    saw_record,
                    saw_denied,
                } => {
                    if saw_denied {
                        retain_reason(&mut stage, Stage::Access, true);
                    }
                    (false, saw_denied, saw_record)
                }
            }
        }
    } else {
        (false, false, false)
    };
    // Low-spec mode resume: UX closed during match while LeagueClient.exe remains alive.
    #[cfg(windows)]
    let resumed = if dir.is_none()
        && !native_resolved
        && result.is_empty()
        && ids.len() == 1
        && ux.is_empty()
        && let Some(cached) = RESUME.with_borrow(|r| r.get(ids[0]))
    {
        result.push(cached);
        true
    } else {
        false
    };
    #[cfg(windows)]
    if dir.is_none() && !native_resolved && !resumed {
        if ids.len() == 1 {
            if let Some(c) = pending_config(
                (ids[0], ux, result.iter().map(|c| c.port).collect()),
                &mut stage,
            ) {
                // Preserve platform metadata only for the same endpoint. A stale
                // file must not suppress the pre-existing process fallback.
                if let Some(file) = result
                    .iter_mut()
                    .find(|f| f.port == c.port && f.password == c.password)
                {
                    file.platform_id = c.platform_id;
                } else {
                    result.push(c)
                }
            } else if native_denied {
                stage = match stage {
                    Stage::FileEmpty | Stage::EmptyNoRecords => Stage::EmptyDenied,
                    Stage::Running | Stage::Installed | Stage::NoRecords => Stage::Access,
                    other => other,
                };
            }
        } else if native_denied {
            stage = if stage == Stage::FileEmpty {
                Stage::EmptyDenied
            } else {
                Stage::Access
            };
        } else if native_rejected {
            stage = if stage == Stage::FileEmpty {
                Stage::EmptyRejected
            } else {
                Stage::Rejected
            };
        }
    }
    if dir.is_some() && stage == Stage::FileEmpty {
        stage = Stage::SelectedEmpty;
    }
    (result, stage)
}
pub(super) fn initialize<T, E>(
    configs: Vec<LcuConfig>,
    mut stage: Stage,
    mut build: impl FnMut(LcuConfig) -> std::result::Result<T, E>,
) -> (Vec<T>, Stage) {
    let mut pool = Vec::new();
    for cfg in configs {
        match build(cfg) {
            Ok(client) => pool.push(client),
            Err(_) => stage = Stage::Initialization,
        }
    }
    if !pool.is_empty() {
        stage = Stage::Connection;
    }
    (pool, stage)
}

pub(super) fn probe<T>(
    items: impl IntoIterator<Item = T>,
    mut stage: Stage,
    mut check: impl FnMut(&mut T) -> std::result::Result<(String, Value), Stage>,
) -> (Option<(T, String, Value)>, Stage, Option<T>) {
    let depth = |s| match s {
        Stage::Identity => 4,
        Stage::Phase => 3,
        Stage::Refused => 2,
        _ => 1,
    };
    let mut incomplete = None;
    for mut item in items {
        let failure = match check(&mut item) {
            Ok((phase, _)) if phase.trim().is_empty() => {
                incomplete = Some(item);
                Stage::Phase
            }
            Ok((_, me)) if string(&me["puuid"]).trim().is_empty() => {
                incomplete = Some(item);
                Stage::Identity
            }
            Ok((phase, me)) => return (Some((item, phase, me)), Stage::Ready, None),
            Err(s) => s,
        };
        if depth(failure) >= depth(stage) {
            stage = failure;
        }
    }
    (None, stage, incomplete)
}
pub(super) fn failure(e: Box<dyn std::error::Error>, fallback: Stage) -> Stage {
    if let Some(e) = e.downcast_ref::<reqwest::Error>() {
        if e.is_timeout() {
            return Stage::Timeout;
        }
        if e.is_connect() {
            return Stage::Connection;
        }
        if e.status().is_some_and(|s| matches!(s.as_u16(), 401 | 403)) {
            return Stage::Refused;
        }
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn install_layout() {
        let root = Path::new("自定义/腾讯游戏/英雄联盟");
        let client = root.join("LeagueClient");
        assert_eq!(paths(root), paths(&root.join("Game")));
        assert_eq!(paths(root)[0], client.join("lockfile"));
        assert_eq!(paths(&client), [client.join("lockfile")]);
        assert!(!local(Path::new("//server/share")));
        assert!(!local(Path::new(r"\\?\C:\test")));
        assert!(!local(Path::new("relative")));
    }
    #[cfg(not(windows))]
    #[test]
    fn explicit_tree_and_stale_candidate() {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "bridge-虚构-{}-{}",
            std::process::id(),
            now()
        ));
        std::fs::create_dir(&root).unwrap();
        let client = root.join("LeagueClient");
        std::fs::create_dir(&client).unwrap();
        let stale = client.join("lockfile");
        std::fs::write(&stale, "").unwrap();
        let zero = checked(&stale).unwrap().unwrap();
        assert!(matches!(read(&stale), Err(Stage::FileEmpty)));
        std::fs::write(&stale, "LeagueClient:101:202:fixture:https").unwrap();
        assert_eq!(zero.len(), 0);
        assert!(read_checked(&stale, &zero).is_ok());
        std::fs::write(&stale, " ").unwrap();
        assert!(matches!(read(&stale), Err(Stage::FileInvalid)));
        std::fs::write(&stale, "unavailable").unwrap();
        let file = root.join("lockfile");
        std::fs::write(&file, "LeagueClient:101:202:fixture:https").unwrap();
        let (none, stage) = candidates(Some(&client), Some(&file));
        assert!(none.is_empty());
        assert_eq!(stage, Stage::FileInvalid);
        std::fs::write(&stale, "").unwrap();
        let (list, status) = candidates(Some(&root), None);
        assert_eq!(status, Stage::SelectedEmpty);
        assert_eq!(list.len(), 1);
        std::fs::remove_file(&stale).unwrap();
        assert_eq!(candidates(Some(&client), Some(&file)).1, Stage::Waiting);
        assert_eq!(candidates(Some(&root), None).0.len(), 1);
        std::fs::write(&stale, "LeagueClient:102:203:mock:https").unwrap();
        let (list, stage) = candidates(Some(&root), None);
        assert_eq!(list.len(), 2);
        let (ready, status, _) = probe(list, stage, |c| {
            if c.port == 203 {
                return Err(Stage::Connection);
            }
            Ok(("Lobby".into(), json!({"puuid":"fixture"})))
        });
        assert_eq!(status, Stage::Ready);
        assert_eq!(ready.unwrap().0.port, 202);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(candidates(Some(&root), None).1, Stage::Invalid);
    }
    #[test]
    fn initialization_preserves_absence_and_tries_later_candidates() {
        use Stage::*;
        let cfg = || config("123", "mock", "test").unwrap();
        let fail = |_| Err::<(), _>("synthetic");
        let (_, stage) = initialize(vec![], EmptyNoRecords, fail);
        assert_eq!(stage, EmptyNoRecords);
        let (pool, stage) = initialize(vec![cfg(), cfg()], EmptyNoRecords, fail);
        let (ready, stage, _) = probe(pool, stage, |_| unreachable!());
        assert!(ready.is_none());
        assert_eq!(stage, Initialization);
        assert_eq!(stage.hint().0, "本地连接初始化失败");

        let (pool, stage) = initialize(
            vec![cfg(), config("456", "mock", "test").unwrap()],
            EmptyNoRecords,
            |c| {
                if c.port == 123 {
                    return Err("synthetic".into());
                }
                LcuClient::new(c)
            },
        );
        assert_eq!(stage, Connection);
        let (ready, stage, _) = probe(pool, stage, |client| {
            assert!(client.ensure_active().is_ok());
            assert_eq!(client.c.port, 456);
            assert_eq!(client.c.platform_id, "TEST");
            Ok(("Lobby".into(), json!({"puuid":"fixture"})))
        });
        assert!(ready.is_some());
        assert_eq!(stage, Ready);
    }
    #[test]
    fn incomplete_observations_stay_offline() {
        for (phase, id, expected) in [("", "mock", Stage::Phase), ("Lobby", " ", Stage::Identity)] {
            let (ready, stage, _) = probe([()], Stage::Missing, |_| {
                Ok((phase.into(), json!({"puuid":id})))
            });
            assert!(ready.is_none());
            assert_eq!(stage, expected);
        }
        assert_eq!(
            probe(Vec::<()>::new(), Stage::Missing, |_| unreachable!()).1,
            Stage::Missing
        );
    }
    #[test]
    fn retry_and_auto_clear_old_generation() {
        let dir = Some(PathBuf::from("虚构用户"));
        let worker = BridgeWorker {
            control: Arc::new(Mutex::new(Control::new(dir.clone()))),
            state: history::Shared::default(),
            commands: CommandSender::channel().0,
            events: mpsc::channel().1,
        };
        for target in [dir, None] {
            let old = worker.control.lock().unwrap().active.clone();
            worker.control.lock().unwrap().stage = Stage::Ready;
            worker.set_client_dir(target.clone());
            assert!(!old.load(Ordering::Acquire));
            assert_eq!(worker.control.lock().unwrap().dir, target);
            assert_eq!(worker.connection_hint(), Stage::Searching.hint());
        }
    }
    #[test]
    fn hints_are_static_and_short() {
        use Stage::*;
        for stage in [
            Searching,
            Installed,
            Running,
            NoRecords,
            Rejected,
            EmptyNoRecords,
            EmptyRejected,
            DetectionFailed,
            Timeout,
            Missing,
            Invalid,
            Waiting,
            Access,
            FileDenied,
            FileBusy,
            FileRead,
            FileEmpty,
            EmptyChecking,
            EmptyDenied,
            EmptyFailed,
            EmptyTimeout,
            FileInvalid,
            Mismatch,
            Initialization,
            Connection,
            Refused,
            Phase,
            Identity,
            Ready,
        ] {
            let (short, long) = stage.hint();
            assert!(short.chars().count() <= 11);
            for term in [
                "虚构用户",
                "fixture",
                "未登录",
                "管理员",
                "SGP",
                "DEMO",
                "http",
                "/",
                "\\",
            ] {
                assert!(!short.contains(term) && !long.contains(term))
            }
        }
    }
}

#[cfg(any(windows, test))]
fn unsafe_windows_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    name.contains(':')
        || name.ends_with([' ', '.'])
        || matches!(
            base.as_str(),
            "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
        )
        || ["LPT", "COM"].iter().any(|prefix| {
            base.strip_prefix(prefix)
                .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
        })
}

// Only Riot's public directory keys may contain parent references.
// Validate even discarded segments. No filesystem lookup until game_dir.
#[cfg(any(windows, test))]
fn manifest_directory(key: &str) -> Option<String> {
    let b = key.as_bytes();
    if b.len() < 4
        || !b[0].is_ascii_alphabetic()
        || b[1] != b':'
        || !matches!(b[2], b'/' | b'\\')
        || key.encode_utf16().count() >= 32767
    {
        return None;
    }
    let tail = &key[3..];
    let mut parts = Vec::new();
    for part in tail
        .strip_suffix(['/', '\\'])
        .unwrap_or(tail)
        .split(['/', '\\'])
    {
        if part == ".." {
            parts.pop()?;
        } else {
            if part.is_empty()
                || part.encode_utf16().count() > 255
                || part.contains(['*', '?', '<', '>', '|', '"'])
                || part.chars().any(char::is_control)
                || unsafe_windows_name(part)
            {
                return None;
            }
            parts.push(part);
        }
    }
    parts.last()?;
    Some(format!("{}/{}", &key[..2], parts.join("/")))
}

#[cfg(test)]
#[test]
fn riot_public_parent_paths() {
    let data = serde_json::to_vec(&serde_json::json!({"associated_client":{
        "D:/Game Library/国服/Launcher/../LeagueClient/":null,
        "d:/game library/国服/leagueclient":null,
        r"E:\游戏 安装\a/b/../../自定义目录\":null
    }}))
    .unwrap();
    assert_eq!(
        installation_keys(&data),
        [
            "D:/Game Library/国服/LeagueClient",
            "E:/游戏 安装/自定义目录"
        ]
    );
    for bad in [
        "D:/a/..",
        "D:/a/../../game",
        "//host/share/game",
        r"\\?\D:\game",
        r"\\.\C:\game",
        "a/../game",
        "D:game",
        "D:/./game",
        "D:/a//game",
        "D:/game//",
        "D:/E:/game",
        "D:/aux.txt/../game",
        "D:/COM¹/../game",
        "D:/a:stream/../game",
        "D:/x ./../game",
        "D:/a?/../game",
        "D:/a\0/../game",
    ] {
        assert!(manifest_directory(bad).is_none(), "{bad:?}");
    }
    assert!(manifest_directory(&format!("D:/{}/../game", "x".repeat(256))).is_none());
    assert!(manifest_directory(&format!("D:/{}game", "a/../".repeat(7000))).is_none());
    assert!(!local(&std::env::temp_dir().join("launcher/../game")));
}

#[cfg(any(windows, test))]
fn installation_keys(data: &[u8]) -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Manifest {
        associated_client: std::collections::BTreeMap<String, serde::de::IgnoredAny>,
    }
    let Ok(m) =
        serde_json::from_slice::<Manifest>(data.strip_prefix(&[239, 187, 191]).unwrap_or(data))
    else {
        return vec![];
    };
    let mut seen = std::collections::HashSet::new();
    m.associated_client
        .into_keys()
        .filter_map(|key| manifest_directory(&key))
        .filter(|dir| seen.insert(dir.to_ascii_lowercase()))
        .take(32)
        .collect()
}
#[cfg(any(windows, test))]
fn manifest_candidates(
    data: &[u8],
    files: &mut Vec<PathBuf>,
    mut verify: impl FnMut(&Path) -> bool,
) -> bool {
    let mut found = false;
    for key in installation_keys(data) {
        // The product is identified by both executables, not the folder label.
        let dir = Path::new(&key);
        if verify(dir) {
            found = true;
            let file = dir.join("lockfile");
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    found
}

#[cfg(any(windows, test))]
fn game_dir(dir: &Path) -> bool {
    ["LeagueClient.exe", "LeagueClientUx.exe"]
        .iter()
        .all(|exe| {
            checked(&dir.join(exe))
                .ok()
                .flatten()
                .is_some_and(|m| m.is_file())
        })
}

#[cfg(any(windows, test))]
mod bounded;
#[cfg(any(windows, test))]
mod wake;
#[cfg(any(windows, test))]
fn add_wegame(
    root: &Path,
    files: &mut Vec<PathBuf>,
    verified: &mut std::collections::HashSet<PathBuf>,
) {
    let dir = root.join("WeGameApps/LOL/LeagueClient");
    if game_dir(&dir) {
        let path = dir.join("lockfile");
        verified.insert(path.clone());
        if !files.contains(&path) {
            files.push(path);
        }
    }
}
#[cfg(any(windows, test))]
thread_local! {static WATCH:std::cell::RefCell<wake::Watch>=Default::default();}
#[cfg(windows)]
pub(super) fn wake_offline() -> bool {
    PENDING.with_borrow(|p| p.completed())
        || WATCH.with_borrow_mut(|w| w.changed(std::time::Instant::now()))
}
#[cfg(any(windows, test))]
#[derive(Default)]
struct Pending {
    seen_ux: bool,
    key: Option<(u32, Vec<u32>, Vec<u16>)>,
    start: Option<std::time::Instant>,
    rx: Option<bounded::Task>,
    last: Option<Stage>,
    probe_origin: Option<Stage>,
    probe_failure: Option<Stage>,
    retry: Option<(std::time::Instant, LcuClient)>,
}
#[cfg(any(windows, test))]
impl Pending {
    fn invalidate(&mut self) {
        *self = Self {
            key: self.key.as_ref().map(|k| (k.0, vec![], vec![])),
            seen_ux: self.seen_ux,
            start: self.start,
            ..Default::default()
        };
    }

    fn completed(&self) -> bool {
        self.rx
            .as_ref()
            .is_some_and(|task| task.complete.load(Ordering::Acquire))
    }

    fn take_retry(&mut self, now: std::time::Instant) -> Option<LcuClient> {
        let (deadline, client) = self.retry.take()?;
        (now < deadline && client.active.load(Ordering::Acquire)).then_some(client)
    }

    fn record_probe(
        &mut self,
        stage: Stage,
        incomplete: Option<LcuClient>,
        now: std::time::Instant,
    ) {
        // Only the first response to a sole fallback can arm one offline poll.
        if self.last == Some(Stage::Connection)
            && self.probe_failure.is_none()
            && self
                .key
                .as_ref()
                .is_some_and(|(_, ux, ports)| ux.len() == 1 && ports.is_empty())
            && matches!(stage, Stage::Phase | Stage::Identity)
            && let Some(client) = incomplete
        {
            self.retry = Some((now + Duration::from_secs(8), client));
        }
        if self.last == Some(Stage::Connection) {
            self.probe_failure = Some(stage);
        }
    }

    fn poll(
        &mut self,
        key: (u32, Vec<u32>, Vec<u16>),
        stage: &mut Stage,
        launch: impl FnOnce() -> std::result::Result<Option<bounded::Task>, Stage>,
    ) -> Option<LcuConfig> {
        if self.key.as_ref() != Some(&key) {
            // A pre-UX lookup must not delay the first unambiguous UX.
            let same_pid = self.key.as_ref().is_some_and(|old| old.0 == key.0);
            let seen = same_pid && self.seen_ux;
            let ready = key.1.len() == 1 && key.1[0] != 0;
            *self = Self {
                seen_ux: seen || ready,
                start: if same_pid && (seen || !ready) {
                    self.start
                } else {
                    None
                },
                key: Some(key),
                ..Default::default()
            };
        }
        let now = std::time::Instant::now();
        if let Some(start) = self.start {
            let age = now.duration_since(start);
            if let Some(rx) = &self.rx {
                // Only an empty queue needs a consumer-side watchdog.
                let status = match rx.results.try_recv() {
                    Ok(Ok(Some(config))) => {
                        self.rx = None;
                        self.probe_origin = Some(*stage);
                        self.last = Some(Stage::Connection);
                        *stage = Stage::Connection;
                        return Some(config);
                    }
                    Ok(Ok(None)) => Stage::NoRecords,
                    Ok(Err(reason)) => reason,
                    Err(mpsc::TryRecvError::Disconnected) => Stage::DetectionFailed,
                    Err(mpsc::TryRecvError::Empty) if age >= bounded::LIMIT => Stage::Timeout,
                    Err(mpsc::TryRecvError::Empty) => {
                        if *stage == Stage::FileEmpty {
                            *stage = Stage::EmptyChecking;
                        }
                        if matches!(*stage, Stage::Running | Stage::NoRecords) {
                            *stage = Stage::Running;
                        }
                        return None;
                    }
                };
                self.rx = None;
                self.last = Some(status);
            } else if age >= Duration::from_secs(20) {
                self.start = None;
                self.retry = None;
            }
        }
        if self.start.is_none() {
            self.probe_origin = None;
            self.probe_failure = None;
            match launch() {
                Ok(None) => self.last = Some(Stage::Queued),
                Ok(Some(task)) => {
                    self.rx = Some(task);
                    self.start = Some(std::time::Instant::now());
                    self.last = None;
                }
                Err(reason) => {
                    self.start = Some(now);
                    self.last = Some(reason);
                }
            }
        }
        if let Some(reason) = self.probe_failure
            && (self
                .key
                .as_ref()
                .is_some_and(|(_, _, ports)| !ports.is_empty())
                || self.probe_origin == Some(*stage)
                || !matches!(
                    *stage,
                    Stage::Mismatch
                        | Stage::FileDenied
                        | Stage::FileBusy
                        | Stage::FileInvalid
                        | Stage::FileRead
                        | Stage::FileEmpty
                ))
        {
            *stage = reason;
        } else if matches!(*stage, Stage::Running | Stage::NoRecords) {
            *stage = self.last.unwrap_or(Stage::Running);
        } else if *stage == Stage::FileEmpty {
            *stage = match self.last {
                Some(Stage::Queued) => Stage::EmptyQueued,
                Some(Stage::Ambiguous) => Stage::EmptyAmbiguous,
                Some(Stage::Rejected) => Stage::EmptyRejected,
                Some(Stage::NoRecords) => Stage::EmptyNoRecords,
                Some(Stage::Connection) => Stage::Connection,
                Some(Stage::Timeout) => Stage::EmptyTimeout,
                Some(Stage::Access) => Stage::EmptyDenied,
                Some(Stage::DetectionFailed) => Stage::EmptyFailed,
                None if self.rx.is_some() => Stage::EmptyChecking,
                _ => Stage::FileEmpty,
            };
        } else if *stage == Stage::Installed
            && let Some(
                reason @ (Stage::NoRecords
                | Stage::Rejected
                | Stage::Connection
                | Stage::Queued
                | Stage::Ambiguous
                | Stage::Timeout
                | Stage::Access
                | Stage::DetectionFailed),
            ) = self.last
        {
            *stage = reason;
        }
        None
    }
}
#[cfg(any(windows, test))]
thread_local! {static PENDING:std::cell::RefCell<Pending>=Default::default();}
#[cfg(windows)]
pub(super) fn take_retry() -> Option<LcuClient> {
    PENDING.with(|p| p.borrow_mut().take_retry(std::time::Instant::now()))
}
#[cfg(windows)]
pub(super) fn record_probe(stage: Stage, incomplete: Option<LcuClient>) {
    PENDING.with(|p| {
        p.borrow_mut()
            .record_probe(stage, incomplete, std::time::Instant::now())
    });
}
pub(super) fn reset_pending() {
    #[cfg(any(windows, test))]
    WATCH.with_borrow_mut(|w| *w = Default::default());
    #[cfg(any(windows, test))]
    RESUME.with_borrow_mut(|r| *r = ResumeCache::default());
    clear_ready();
}

pub(super) fn clear_ready() {
    #[cfg(any(windows, test))]
    WATCH.with_borrow_mut(wake::Watch::disarm);
    #[cfg(any(windows, test))]
    PENDING.with(|p| *p.borrow_mut() = Pending::default());
}
#[cfg(windows)]
fn pending_config(key: (u32, Vec<u32>, Vec<u16>), stage: &mut Stage) -> Option<LcuConfig> {
    PENDING.with(|p| p.borrow_mut().poll(key, stage, bounded::launch))
}

#[cfg(test)]
#[test]
fn manifest_keys_only() {
    let input = serde_json::json!({"associated_client":{
 "D:\\游戏 安装\\LeagueClient\\":null,
 "E:/Riot Games/League of Legends/":{"ignored":1},
 "C:/":"", "D:/a//LeagueClient":"", "//server/LeagueClient":"", "D:/../LeagueClient":"", "C:/Other":"D:/LeagueClient", "C:/a:stream/LeagueClient":"", "C:LeagueClient":""
 },"other":{"F:/LeagueClient":true}});
    assert_eq!(
        installation_keys(&serde_json::to_vec(&input).unwrap()),
        [
            "C:/Other",
            "D:/游戏 安装/LeagueClient",
            "E:/Riot Games/League of Legends"
        ]
    );
    assert!(installation_keys(b"{").is_empty());
}
#[cfg(all(test, not(windows)))]
#[test]
fn require_both_programs_without_links() {
    let d = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "mock-install-{}-{}",
        std::process::id(),
        now()
    ));
    std::fs::create_dir(&d).unwrap();
    let a = d.join("LeagueClient.exe");
    let b = d.join("LeagueClientUx.exe");
    std::fs::write(&a, []).unwrap();
    assert!(!game_dir(&d));
    std::os::unix::fs::symlink(&a, &b).unwrap();
    assert!(!game_dir(&d));
    std::fs::remove_file(&b).unwrap();
    std::fs::write(b, []).unwrap();
    assert!(game_dir(&d));
    let link = d.join("linked");
    std::os::unix::fs::symlink(&d, &link).unwrap();
    let key = manifest_directory("D:/Launcher/../linked/").unwrap();
    assert!(!game_dir(&d.join(&key[3..])));
    std::fs::remove_file(link).unwrap();
    std::fs::remove_dir_all(d).unwrap();
}
#[cfg(test)]
#[test]
fn delayed_result_is_single_use_and_context_bound() {
    let mut stage = Stage::Running;
    for change in 0..6 {
        let mut p = Pending::default();
        let (tx, rx) = mpsc::channel();
        let key = (1, vec![2], vec![]);
        assert!(
            p.poll(key.clone(), &mut stage, || Ok(Some(bounded::Task::mock(
                rx
            ))))
            .is_none()
        );
        assert!(p.poll(key.clone(), &mut stage, || panic!()).is_none());
        tx.send(Ok(config("123", "mock", ""))).unwrap();
        if change == 2 {
            p.start = Some(std::time::Instant::now() - Duration::from_secs(17));
        }
        if change == 5 {
            p = Pending::default();
        }
        let next = if change == 1 {
            (1, vec![3], vec![])
        } else if change == 4 {
            (7, vec![2], vec![])
        } else if change == 3 {
            (1, vec![2], vec![456])
        } else {
            key
        };
        let got = p.poll(next.clone(), &mut stage, || Ok(None));
        assert_eq!(got.is_some(), matches!(change, 0 | 2));

        assert!(p.poll(next, &mut stage, || Ok(None)).is_none());
    }
}

#[cfg(test)]
#[test]
fn detection_status_persists_until_retry() {
    for expected in [
        Stage::NoRecords,
        Stage::Rejected,
        Stage::Access,
        Stage::DetectionFailed,
        Stage::Timeout,
    ] {
        let mut p = Pending::default();
        let key = (1, vec![2], vec![]);
        let mut stage = before_detection(Stage::Running, Stage::FileInvalid);
        let (tx, rx) = mpsc::channel();
        p.poll(key.clone(), &mut stage, || {
            Ok(Some(bounded::Task::mock(rx)))
        });
        assert_eq!(stage, Stage::Running);
        match expected {
            Stage::NoRecords => tx.send(Ok(None)).unwrap(),
            Stage::DetectionFailed => drop(tx),
            Stage::Timeout => p.start = Some(std::time::Instant::now() - bounded::LIMIT),
            _ => tx.send(Err(expected)).unwrap(),
        }
        for base in [
            before_detection(Stage::Running, Stage::FileDenied),
            Stage::Installed,
            Stage::Installed,
        ] {
            stage = base;
            assert!(p.poll(key.clone(), &mut stage, || panic!()).is_none());
            assert_eq!(stage, expected);
        }
        p.start = Some(std::time::Instant::now() - Duration::from_secs(20));
        stage = Stage::Running;
        let (_tx, rx) = mpsc::channel();
        p.poll(key, &mut stage, || Ok(Some(bounded::Task::mock(rx))));
        assert_eq!(stage, Stage::Running);
    }
}

#[cfg(test)]
#[test]
fn manifest_matches_exact_pair_even_with_stale_entries_and_duplicate_candidate() {
    let data = serde_json::to_vec(&serde_json::json!({"associated_client":{
        "C:/old/LeagueClient/":null, "D:/old/LeagueClient/":null,
        "E:/old/Launcher/../LeagueClient/":null, "F:/游戏 安装/自定义目录/":null,
        "G:/Other/":null
    }}))
    .unwrap();
    for live in ["E:/old/LeagueClient", "F:/游戏 安装/自定义目录"] {
        let verify = |dir: &Path| dir == Path::new(live);
        let mut files = vec![];
        for _ in 0..2 {
            assert!(manifest_candidates(&data, &mut files, verify));
            assert_eq!(files, [Path::new(live).join("lockfile")]);
        }
        assert!(!manifest_candidates(&data, &mut files, |_| false));
    }
}

#[cfg(test)]
#[test]
fn confirmed_file_reason_survives_empty_retries() {
    use Stage::*;
    for reasons in [[Waiting, FileDenied], [FileDenied, Waiting]] {
        let mut stage = Installed;
        for reason in reasons {
            retain_reason(&mut stage, reason, true);
        }
        retain_reason(&mut stage, FileInvalid, false);
        assert_eq!(stage, FileDenied);
        let mut p = Pending::default();
        let key = (1, vec![], vec![]);
        for _ in 0..2 {
            let (tx, rx) = mpsc::channel();
            p.poll(key.clone(), &mut stage, || {
                Ok(Some(bounded::Task::mock(rx)))
            });
            tx.send(Ok(None)).unwrap();
            p.poll(key.clone(), &mut stage, || panic!());
            assert_eq!(stage, FileDenied);
            p.start = Some(std::time::Instant::now() - Duration::from_secs(21));
        }
        for reason in [FileInvalid, Mismatch, FileRead, Waiting] {
            retain_reason(&mut stage, reason, true);
        }
        assert_eq!(stage, Mismatch);
        assert_eq!(
            probe([Identity, Connection], stage, |s| Err(*s)).1,
            Identity
        );
        assert_eq!(
            probe([()], stage, |_| Ok((
                "Lobby".into(),
                serde_json::json!({"puuid":"fixture"})
            )))
            .1,
            Ready
        );
    }
}

#[cfg(test)]
#[test]
fn empty_file_background_results() {
    use Stage::*;
    for order in [[Waiting, FileEmpty], [FileEmpty, Waiting]] {
        let mut stage = Installed;
        for reason in order {
            retain_reason(&mut stage, reason, true);
        }
        retain_reason(&mut stage, Mismatch, false);
        assert_eq!(stage, FileEmpty);
    }
    for expected in [
        EmptyNoRecords,
        EmptyRejected,
        EmptyAmbiguous,
        EmptyDenied,
        EmptyFailed,
        EmptyTimeout,
        Connection,
    ] {
        let mut p = Pending::default();
        let key = (1, vec![], vec![]);
        let (tx, rx) = mpsc::channel();
        let mut stage = before_detection(Running, FileEmpty);
        p.poll(key.clone(), &mut stage, || {
            Ok(Some(bounded::Task::mock(rx)))
        });
        assert_eq!(stage, EmptyChecking);
        tx.send(match expected {
            EmptyNoRecords => Ok(None),
            EmptyRejected => Err(Rejected),
            EmptyAmbiguous => Err(Ambiguous),
            EmptyDenied => Err(Access),
            EmptyFailed => Err(DetectionFailed),
            EmptyTimeout => Err(Timeout),
            _ => Ok(config("123", "mock", "")),
        })
        .unwrap();
        stage = FileEmpty;
        let got = p.poll(key.clone(), &mut stage, || panic!());
        assert_eq!(got.is_some(), expected == Connection);
        assert_eq!(stage, expected);
        stage = FileEmpty;
        assert!(p.poll(key, &mut stage, || panic!()).is_none());
        assert_eq!(stage, expected);
        assert!(!stage.hint().1.contains("恢复自动识别"));
    }
}

#[test]
fn empty_queue_and_probe_cooldown() {
    use Stage::*;
    assert!(SelectedEmpty.hint().1.contains("恢复自动识别"));
    for failure in [
        Initialization,
        Connection,
        Refused,
        Timeout,
        Phase,
        Identity,
    ] {
        let mut p = Pending::default();
        let key = (1, vec![], vec![]);
        let mut stage = before_detection(Running, FileEmpty);
        p.poll(key.clone(), &mut stage, || Ok(None));
        assert_eq!(stage, EmptyQueued);
        let (tx, rx) = mpsc::channel();
        stage = FileEmpty;
        p.poll(key.clone(), &mut stage, || {
            Ok(Some(bounded::Task::mock(rx)))
        });
        assert_eq!(stage, EmptyChecking);
        tx.send(Ok(config("123", "mock", ""))).unwrap();
        stage = FileEmpty;
        assert!(p.poll(key.clone(), &mut stage, || panic!()).is_some());
        p.record_probe(failure, None, std::time::Instant::now());
        stage = FileEmpty;
        assert!(p.poll(key.clone(), &mut stage, || panic!()).is_none());
        assert_eq!(stage, failure);
        p.start = Some(std::time::Instant::now() - Duration::from_secs(21));
        stage = FileEmpty;
        let (_tx, rx) = mpsc::channel();
        p.poll(key, &mut stage, || Ok(Some(bounded::Task::mock(rx))));
        assert_eq!(stage, EmptyChecking);
        stage = FileEmpty;
        p.poll((2, vec![], vec![]), &mut stage, || Ok(None));
        assert_eq!(stage, EmptyQueued);
    }
}

#[cfg(test)]
#[test]
fn fallback_rechecks_only_once_on_next_offline_poll() {
    use Stage::*;
    use std::time::Instant;
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let key = (1, vec![2], vec![]);
    let mut empty = Pending::default();
    let mut stage = FileEmpty;
    empty.poll(key.clone(), &mut stage, || Err(NoRecords));
    for second in [4, 8, 12, 16] {
        stage = FileEmpty;
        assert!(empty.poll(key.clone(), &mut stage, || panic!()).is_none());
        assert!(empty.take_retry(at(second)).is_none());
    }
    let pending = || {
        let mut p = Pending::default();
        let (tx, rx) = mpsc::channel();
        p.poll(key.clone(), &mut { FileEmpty }, || {
            Ok(Some(bounded::Task::mock(rx)))
        });
        tx.send(Ok(config("123", "mock", ""))).unwrap();
        let cfg = p
            .poll(key.clone(), &mut { FileEmpty }, || panic!())
            .unwrap();
        (p, LcuClient::new(cfg).unwrap())
    };
    let waiting = || {
        let (mut p, c) = pending();
        let (ready, stage, item) = probe([c], Connection, |_| Ok(("Lobby".into(), Value::Null)));
        assert!(ready.is_none());
        assert_eq!(stage, Identity);
        p.record_probe(stage, item, at(4));
        p
    };
    for available in [5, 30] {
        let mut p = waiting();
        assert!(
            p.poll(key.clone(), &mut { FileEmpty }, || panic!())
                .is_none()
        );
        let c = p.take_retry(at(8)).unwrap();
        let (ready, stage, item) = probe([c], Connection, |_| {
            let me = if available <= 8 {
                serde_json::json!({"puuid":"mock"})
            } else {
                Value::Null
            };
            Ok(("Lobby".into(), me))
        });
        assert_eq!(ready.is_some(), available == 5);
        p.record_probe(stage, item, at(8));
        assert!(p.take_retry(at(12)).is_none());
        assert!(p.retry.is_none());
    }
    for next in [
        (3, vec![2], vec![]),
        (1, vec![3], vec![]),
        (1, vec![], vec![]),
        (1, vec![2, 3], vec![]),
        (1, vec![2], vec![123]),
    ] {
        let mut p = waiting();
        p.poll(next, &mut { FileEmpty }, || Ok(None));
        assert!(p.retry.is_none());
    }
    let mut p = waiting();
    p.retry
        .as_ref()
        .unwrap()
        .1
        .active
        .store(false, Ordering::Release);
    assert!(p.take_retry(at(8)).is_none());
    let mut p = waiting();
    assert!(p.take_retry(at(12)).is_none());
    assert!(p.retry.is_none());
    for failure in [Refused, Connection, Timeout, Phase, Identity, Ambiguous] {
        let (mut p, c) = pending();
        let (_, stage, item) = probe([c], Connection, |_| Err(failure));
        p.record_probe(stage, item, at(4));
        assert!(p.retry.is_none());
    }
}

#[cfg(test)]
#[test]
fn confirmed_access_errors_outrank_empty_in_either_order() {
    use Stage::*;
    for error in [FileDenied, FileBusy] {
        for order in [[error, FileEmpty], [FileEmpty, error]] {
            let mut stage = Running;
            for reason in order {
                retain_reason(&mut stage, reason, true);
            }
            assert_eq!(stage, error);
            assert_eq!(before_detection(FileEmpty, stage), FileEmpty);
            let mut secondary = FileEmpty;
            retain_reason(&mut secondary, error, false);
            assert_eq!(before_detection(Running, secondary), FileEmpty);
        }
    }
}

#[cfg(test)]
#[test]
fn current_file_error_during_probe_cooldown() {
    use Stage::*;
    let mut p = Pending::default();
    let key = (1, vec![], vec![]);
    let (tx, rx) = mpsc::channel();
    p.poll(key.clone(), &mut { FileEmpty }, || {
        Ok(Some(bounded::Task::mock(rx)))
    });
    tx.send(Ok(config("123", "mock", ""))).unwrap();
    let mut stage = FileEmpty;
    assert!(p.poll(key.clone(), &mut stage, || panic!()).is_some());
    assert_eq!(stage, Connection);
    p.record_probe(Initialization, None, std::time::Instant::now());
    for current in [Mismatch, FileDenied, FileBusy, FileRead, FileInvalid] {
        stage = current;
        assert!(p.poll(key.clone(), &mut stage, || panic!()).is_none());
        assert_eq!(stage, current);
    }
    stage = FileEmpty;
    p.poll(key.clone(), &mut stage, || panic!());
    assert_eq!(stage, Initialization);
    p.start = Some(std::time::Instant::now() - Duration::from_secs(20));
    stage = Mismatch;
    p.poll(key, &mut stage, || Ok(None));
    assert_eq!(stage, Mismatch);
    assert_eq!(p.last, Some(Queued));
    assert!(p.probe_failure.is_none());
    assert!(p.probe_origin.is_none());
}

#[cfg(test)]
#[test]
fn churn_keeps_only_launch_time() {
    let mut p = Pending::default();
    let (tx, rx) = mpsc::channel();
    let key = (1, vec![2], vec![]);
    p.poll(key.clone(), &mut { Stage::Running }, || {
        Ok(Some(bounded::Task::mock(rx)))
    });
    for i in 0..8 {
        let mut stage = Stage::FileEmpty;
        assert!(
            p.poll((1, vec![3 - i % 2], vec![]), &mut stage, || panic!())
                .is_none()
        );
        assert_eq!(stage, Stage::FileEmpty);
    }
    assert!(tx.send(Ok(None)).is_err());
    p.start = Some(std::time::Instant::now() - Duration::from_secs(20));
    p.poll(key.clone(), &mut { Stage::Running }, || Err(Stage::Access));
    assert_eq!(p.last, Some(Stage::Access));
    p.poll(key, &mut { Stage::Running }, || panic!());
    p.poll(
        (1, vec![2], vec![123]),
        &mut { Stage::Installed },
        || panic!(),
    );
    assert!(p.last.is_none());
    p.invalidate();
    p.poll((1, vec![], vec![]), &mut { Stage::Installed }, || panic!());
    p.poll((2, vec![], vec![]), &mut { Stage::Installed }, || {
        Err(Stage::Rejected)
    });
    assert_eq!(p.last, Some(Stage::Rejected));
    PENDING.with_borrow_mut(|slot| *slot = p);
    reset_pending();
    PENDING.with_borrow_mut(|slot| {
        slot.poll((2, vec![], vec![]), &mut { Stage::Running }, || {
            Err(Stage::Access)
        });
        assert_eq!(slot.last, Some(Stage::Access));
    });
    clear_ready();
    PENDING.with_borrow(|slot| assert!(slot.start.is_none() && slot.key.is_none()));
}

#[cfg(test)]
#[test]
fn first_ux_bypasses_pre_ux_empty_once() {
    let mut p = Pending::default();
    let (tx, rx) = mpsc::channel();
    let pre = (1, vec![], vec![]);
    let mut stage = Stage::Running;
    p.poll(pre.clone(), &mut stage, || {
        Ok(Some(bounded::Task::mock(rx)))
    });
    tx.send(Ok(None)).unwrap();
    p.poll(pre.clone(), &mut stage, || panic!());
    assert_eq!(p.last, Some(Stage::NoRecords));
    p.start = Some(std::time::Instant::now() - Duration::from_secs(1));
    p.poll((1, vec![2], vec![]), &mut stage, || Err(Stage::Access));
    assert_eq!(p.last, Some(Stage::Access));
    p.invalidate();
    for pid in 3..10 {
        p.poll(pre.clone(), &mut stage, || panic!());
        p.poll((1, vec![pid], vec![]), &mut stage, || panic!());
        assert!(p.last.is_none());
    }
    p.start = Some(std::time::Instant::now() - Duration::from_secs(20));
    p.poll(pre, &mut stage, || Err(Stage::Rejected));
    assert_eq!(p.last, Some(Stage::Rejected));
}

#[cfg(test)]
#[test]
fn unicode_string_decoder_bounds() {
    let sample: Vec<u16> = "LeagueClientUx.exe --app-port=54321"
        .encode_utf16()
        .collect();
    let header_u64s = std::mem::size_of::<UnicodeString>().div_ceil(8);
    let data_u64s = (sample.len() * 2).div_ceil(8);
    let mut buf = vec![0u64; header_u64s + data_u64s];
    let data_ptr = unsafe { buf.as_mut_ptr().add(header_u64s).cast::<u16>() };
    unsafe {
        std::ptr::copy_nonoverlapping(sample.as_ptr(), data_ptr, sample.len());
        let us = UnicodeString {
            length: (sample.len() * 2) as u16,
            maximum_length: (sample.len() * 2) as u16,
            buffer: data_ptr,
        };
        std::ptr::write(buf.as_mut_ptr().cast::<UnicodeString>(), us);
    }
    assert_eq!(
        decode_unicode_string(&buf).as_deref(),
        Some("LeagueClientUx.exe --app-port=54321")
    );
    // Odd byte length rejected
    unsafe {
        let mut us = std::ptr::read(buf.as_ptr().cast::<UnicodeString>());
        us.length = 5;
        std::ptr::write(buf.as_mut_ptr().cast::<UnicodeString>(), us);
    }
    assert!(decode_unicode_string(&buf).is_none());
    // Out-of-bounds length rejected
    unsafe {
        let mut us = std::ptr::read(buf.as_ptr().cast::<UnicodeString>());
        us.length = (buf.len() * 8) as u16;
        std::ptr::write(buf.as_mut_ptr().cast::<UnicodeString>(), us);
    }
    assert!(decode_unicode_string(&buf).is_none());
    // Null buffer pointer rejected
    unsafe {
        let mut us = std::ptr::read(buf.as_ptr().cast::<UnicodeString>());
        us.length = 4;
        us.buffer = std::ptr::null();
        std::ptr::write(buf.as_mut_ptr().cast::<UnicodeString>(), us);
    }
    assert!(decode_unicode_string(&buf).is_none());
    // Too-small buffer rejected
    assert!(decode_unicode_string(&[]).is_none());
}

#[cfg(test)]
#[test]
fn akari_ux_resolution_and_resume_cache() {
    // 1. Unique UX even when LeagueClient.exe PIDs are empty
    let ok = resolve_ux_configs(&[201, 202], &[], |pid| {
        match pid {
        201 => NativeCmdOutcome::Ok("helper --type=renderer".into()),
        202 => NativeCmdOutcome::Ok(
            r#""D:\WeGameApps\英雄联盟\LeagueClient\LeagueClientUx.exe" "--app-port=54321" "--remoting-auth-token=tok_1" "--rso-platform-id=hn1" "--app-pid=100""#
                .into(),
        ),
        _ => NativeCmdOutcome::Failed,
    }
    });
    let UxDiscovery::Unique(cfg) = ok else {
        panic!("expected unique");
    };
    assert_eq!(
        (cfg.port, cfg.password.as_str(), cfg.platform_id.as_str()),
        (54321, "tok_1", "HN1")
    );

    // 2. Deduplicate same endpoint & preserve non-empty platform_id
    let dedup = resolve_ux_configs(&[1, 2], &[100], |pid| match pid {
        1 => NativeCmdOutcome::Ok("--app-port=54321 --remoting-auth-token=tok_1".into()),
        2 => NativeCmdOutcome::Ok(
            "--app-port=54321 --remoting-auth-token=tok_1 --rso_platform_id=tj100".into(),
        ),
        _ => NativeCmdOutcome::Failed,
    });
    let UxDiscovery::Unique(cfg) = dedup else {
        panic!("expected deduplicated unique");
    };
    assert_eq!(cfg.platform_id, "TJ100");

    // 3. Disambiguate stale UX using live LeagueClient.exe PID
    let disambig = resolve_ux_configs(&[1, 2], &[100], |pid| match pid {
        1 => {
            NativeCmdOutcome::Ok("--app-port=11111 --remoting-auth-token=stale --app-pid=99".into())
        }
        2 => {
            NativeCmdOutcome::Ok("--app-port=22222 --remoting-auth-token=live --app-pid=100".into())
        }
        _ => NativeCmdOutcome::Failed,
    });
    let UxDiscovery::Unique(cfg) = disambig else {
        panic!("expected live disambiguated unique");
    };
    assert_eq!(cfg.port, 22222);

    // 4. Genuine multiple clients
    let multi = resolve_ux_configs(&[1, 2], &[], |pid| match pid {
        1 => NativeCmdOutcome::Ok("--app-port=11111 --remoting-auth-token=a".into()),
        2 => NativeCmdOutcome::Ok("--app-port=22222 --remoting-auth-token=b".into()),
        _ => NativeCmdOutcome::Failed,
    });
    assert!(matches!(multi, UxDiscovery::Multiple));

    // 5. Access denied reported explicitly
    let denied = resolve_ux_configs(&[1], &[100], |_| NativeCmdOutcome::Denied);
    assert!(matches!(
        denied,
        UxDiscovery::None {
            saw_record: false,
            saw_denied: true
        }
    ));

    // 6. Low-spec UX-closed resume cache
    let mut cache = ResumeCache::default();
    cache.observe_pids(&[100]);
    cache.remember(&cfg);
    assert_eq!(cache.get(100).unwrap().port, 22222);
    cache.observe_pids(&[101]);
    assert!(cache.get(100).is_none() && cache.get(101).is_none());
    cache.remember(&cfg);
    assert_eq!(cache.get(101).unwrap().port, 22222);
    cache.clear();
    assert!(cache.get(101).is_none());

    // 7. Manual directory matching across root / LeagueClient / Game
    let exe = Path::new(r"D:\WeGameApps\英雄联盟\LeagueClient");
    assert!(dir_matches_client(
        Path::new(r"D:\WeGameApps\英雄联盟"),
        exe
    ));
    assert!(dir_matches_client(
        Path::new(r"D:/WeGameApps/英雄联盟/LeagueClient/"),
        exe
    ));
    assert!(dir_matches_client(
        Path::new(r"D:\WeGameApps\英雄联盟\Game"),
        exe
    ));
    assert!(!dir_matches_client(Path::new(r"D:\Other\英雄联盟"), exe));
}
