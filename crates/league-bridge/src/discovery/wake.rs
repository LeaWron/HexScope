use super::*;
use std::time::{Instant, SystemTime};

pub(super) const MAX: usize = 3;
type Signature = (u64, SystemTime);
#[derive(Clone, Copy, PartialEq)]
pub(super) enum State {
    Stable(Signature),
    Busy,
}
// None denotes a missing target. Outer None excludes unsafe targets.
type Stamp = Option<State>;
pub(super) fn baseline(
    metadata: std::result::Result<Option<std::fs::Metadata>, Stage>,
    busy: bool,
) -> Option<Stamp> {
    if busy && matches!(metadata, Err(Stage::FileBusy)) {
        return Some(Some(State::Busy));
    }
    let state = stamp(metadata)?;
    match state {
        Some(State::Stable(_)) if busy => Some(Some(State::Busy)),
        _ => Some(state),
    }
}

pub(super) fn stamp(
    metadata: std::result::Result<Option<std::fs::Metadata>, Stage>,
) -> Option<Stamp> {
    match metadata {
        Err(Stage::Waiting) => Some(None),
        Ok(Some(m)) if m.is_file() && m.len() <= 4096 => {
            Some(Some(State::Stable((m.len(), m.modified().ok()?))))
        }
        _ => None,
    }
}

#[cfg(windows)]
mod notify;

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

#[derive(Default)]
pub(super) struct Watch {
    pid: Option<u32>,
    until: Option<Instant>,
    next: Option<Instant>,
    files: Vec<(PathBuf, Stamp)>,
    initial: Vec<PathBuf>,
    extended: bool,
    seen_unique: bool,
    pending: bool,
    remaining: u8,
    #[cfg(test)]
    signal: bool,
    #[cfg(windows)]
    notifications: Vec<(PathBuf, notify::Notification)>,
}
impl Watch {
    pub(super) fn disarm(&mut self) {
        self.pending = false;
        self.files.clear();
        self.next = None;
        #[cfg(windows)]
        self.notifications.clear();
    }

    pub(super) fn observe(
        &mut self,
        now: Instant,
        pid: u32,
        ux_count: usize,
        files: Vec<(PathBuf, Stamp)>,
    ) {
        self.disarm();
        if self.pid != Some(pid) {
            *self = Self {
                pid: Some(pid),
                remaining: 4,
                ..Default::default()
            };
        }
        if self.remaining == 0 {
            return;
        }
        for (path, state) in files {
            if !self.files.iter().any(|(p, _)| same(p, &path)) {
                self.files.push((path, state));
                if self.files.len() == MAX {
                    break;
                }
            }
        }
        let first_unique = ux_count == 1 && !self.seen_unique;
        self.seen_unique |= first_unique;
        if self.files.is_empty() {
            return;
        }
        // Keep the original set across Ready, removals and empty refreshes.
        let end = now + Duration::from_secs(10);
        if self.initial.is_empty() {
            self.initial = self.files.iter().map(|(p, _)| p.clone()).collect();
            self.until = Some(end);
        } else if !self.extended
            && self
                .files
                .iter()
                .any(|(p, _)| !self.initial.iter().any(|q| same(p, q)))
        {
            self.extended = true;
            self.until = Some(end);
        }
        // Independent one-shot triggers share the same deadline and PID budget.
        if first_unique {
            self.until = Some(end);
        }
        if self.until.is_some_and(|end| now >= end) {
            self.disarm();
            return;
        }
        self.next = Some(now + Duration::from_millis(400));
        #[cfg(windows)]
        {
            for dir in self.files.iter().filter_map(|(p, _)| p.parent()) {
                if !self.notifications.iter().any(|(p, _)| same(p, dir))
                    && let Some(h) = notify::Notification::open(dir)
                {
                    self.notifications.push((dir.to_owned(), h));
                }
            }
            self.registered();
        }
    }
    #[cfg(any(windows, test))]
    fn registered(&mut self) {
        self.pending = self.scan(false, |_| false);
    }
    pub(super) fn changed(&mut self, now: Instant) -> bool {
        self.changed_with(now, |path| open_regular(path).is_ok())
    }
    fn changed_with(&mut self, now: Instant, probe: impl Fn(&Path) -> bool) -> bool {
        if self.remaining == 0 || !self.until.is_some_and(|end| now < end) {
            self.disarm();
            return false;
        }
        let Some(next) = self.next else {
            return false;
        };
        let mut due = now >= next;
        #[cfg(windows)]
        self.notifications.retain_mut(|(_, h)| {
            let signal = h.poll();
            due |= signal != Some(false);
            signal.is_some()
        });
        #[cfg(test)]
        {
            due |= std::mem::take(&mut self.signal);
        }
        if !due && !self.pending {
            return false;
        }
        // Directory noise must never postpone the independent periodic check.
        if now >= next {
            self.next = Some(now + Duration::from_millis(400));
        }
        if self.pending || self.scan(now >= next, probe) {
            self.remaining -= 1;
            self.disarm();
            return true;
        }
        false
    }
    fn scan(&mut self, periodic: bool, probe: impl Fn(&Path) -> bool) -> bool {
        let mut changed = false;
        self.files.retain_mut(|(path, old)| {
            let metadata = checked(path).map_err(file_error);
            if matches!(metadata, Err(Stage::FileBusy)) {
                return true;
            }
            let Some(current) = stamp(metadata) else {
                return false;
            };
            if let (Some(State::Busy), Some(State::Stable(_))) = (*old, current) {
                // Metadata can change while locked. Only the periodic open confirms recovery.
                changed |= periodic && probe(path);
            } else {
                changed |= current.is_some() && current != *old;
                *old = current;
            }
            true
        });
        #[cfg(windows)]
        self.notifications.retain(|(dir, _)| {
            self.files
                .iter()
                .any(|(p, _)| p.parent().is_some_and(|d| same(d, dir)))
        });
        if self.files.is_empty() {
            self.disarm();
        }
        changed
    }
}

#[cfg(all(test, unix))]
#[test]
fn precise_install_and_bounded_wake() {
    use std::fs;
    let root = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("bridge-watch-{}", std::process::id()));
    let dir = root.join("WeGameApps/LOL/LeagueClient");
    fs::create_dir_all(&dir).unwrap();
    let pbe = root.join("PBE/lockfile");
    let mut files = vec![pbe.clone()];
    let mut verified = std::collections::HashSet::from([pbe.clone()]);
    for exe in ["LeagueClient.exe", "LeagueClientUx.exe"] {
        add_wegame(&root, &mut files, &mut verified);
        assert_eq!(files, [pbe.clone()]);
        fs::write(dir.join(exe), []).unwrap();
    }
    let path = dir.join("lockfile");
    for _ in 0..2 {
        add_wegame(&root, &mut files, &mut verified);
    }
    assert_eq!(files, [pbe, path.clone()]);
    assert!(verified.contains(&path));
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let sample = || {
        vec![(
            path.clone(),
            stamp(checked(&path).map_err(file_error)).unwrap(),
        )]
    };
    let mut w = Watch::default();
    w.observe(start, 1, 0, sample());
    // Creation before the first wait must still be seen.
    fs::write(&path, []).unwrap();
    assert!(!w.changed(at(300)));
    assert!(w.changed(at(450)));
    assert!(!w.changed(at(900)));
    w.observe(at(900), 1, 0, sample());
    assert!(!w.changed(at(1350)));
    fs::write(&path, b"x").unwrap();
    assert!(w.changed(at(1800)));
    fs::write(&path, []).unwrap();
    w.observe(at(1800), 1, 0, sample());
    let tmp = dir.join("replacement");
    fs::write(&tmp, b"xx").unwrap();
    fs::rename(tmp, &path).unwrap();
    assert!(w.changed(at(2250)));
    w.observe(at(2300), 1, 0, vec![]);
    fs::write(&path, []).unwrap();
    assert!(!w.changed(at(3000)));
    w.observe(at(9500), 1, 0, sample());
    fs::write(&path, b"x").unwrap();
    assert!(!w.changed(at(10000)));
    w.observe(at(10000), 2, 0, sample());
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(dir.join("LeagueClient.exe"), &path).unwrap();
    assert!(!w.changed(at(10500)));
    assert!(w.files.is_empty());
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    add_wegame(&alias, &mut files, &mut verified);
    assert_eq!(files.len(), 2);
    assert_eq!(verified.len(), 2);
    assert_eq!(MAX, 3);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(all(test, unix))]
#[test]
fn ready_does_not_refill_startup_window() {
    let path = std::env::temp_dir().join(format!("wake-budget-{}", std::process::id()));
    std::fs::File::create_new(&path).unwrap();
    let start = Instant::now();
    let path = path.canonicalize().unwrap();
    let observe = |pid, ms| {
        WATCH.with_borrow_mut(|w| {
            let now = start + Duration::from_millis(ms);
            w.observe(now, pid, 0, vec![(path.clone(), None)]);
            w.changed(now + Duration::from_millis(400))
        })
    };
    for i in 0..8 {
        assert_eq!(observe(1, i * 500), i < 4);
        clear_ready();
        WATCH.with_borrow(|w| assert!(w.files.is_empty() && w.next.is_none()));
    }
    assert!(observe(2, 4000));
    clear_ready();
    assert!(!observe(2, 13600));
    reset_pending();
    assert!(observe(2, 14000));
    std::fs::remove_file(path).unwrap();
}

#[cfg(test)]
#[test]
fn late_set_and_directory_noise() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("wake-late-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    #[cfg(unix)]
    let dir = dir.canonicalize().unwrap();
    let a = dir.join("old");
    let b = dir.join("second");
    let late = dir.join("late");
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut w = Watch::default();
    w.observe(
        start,
        1,
        0,
        vec![
            (a.clone(), None),
            (b.clone(), None),
            (dir.join("OLD"), None),
        ],
    );
    assert_eq!(w.files.len(), 2);
    fs::write(dir.join("noise"), []).unwrap();
    w.signal = true;
    assert!(!w.changed(at(150)));
    assert_eq!(w.next, Some(at(400)));
    fs::write(&a, []).unwrap();
    assert!(w.changed(at(400)));
    w.observe(at(11000), 1, 0, vec![(b, None), (dir.join("OLD"), None)]);
    assert!(w.files.is_empty());
    w.observe(at(12000), 1, 0, vec![(late.clone(), None)]);
    fs::write(&late, []).unwrap();
    w.signal = true;
    assert!(w.changed(at(12150)));
    assert_eq!(w.remaining, 2);
    w.observe(at(13000), 1, 0, vec![]);
    w.observe(at(22000), 1, 0, vec![(dir.join("another"), None)]);
    assert!(w.files.is_empty());
    assert_eq!(w.remaining, 2);
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(test, windows))]
#[test]
fn native_directory_wake() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("wake-native-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("target");
    let mut w = Watch::default();
    let start = Instant::now();
    let tick = start + Duration::from_millis(150);
    let sample = || vec![(path.clone(), None)];
    w.observe(start, 1, 0, sample());
    assert_eq!(w.notifications.len(), 1);
    fs::write(dir.join("noise"), []).unwrap();
    assert!(!w.changed(tick));
    assert_eq!(w.remaining, 4);
    fs::write(&path, []).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !w.changed(tick) {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(w.notifications.is_empty());
    // Already created between baseline and registration.
    w.observe(tick, 1, 0, sample());
    assert!(w.changed(tick));
    fs::remove_file(&path).unwrap();
    w.observe(tick, 1, 0, sample());
    fs::create_dir(&path).unwrap();
    assert!(!w.changed(start + Duration::from_secs(1)));
    assert!(w.notifications.is_empty());
    assert_eq!(w.remaining, 2);
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(test)]
#[test]
fn unique_ux_after_replacement_uses_remaining_budget_once() {
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let mut w = Watch::default();
    let dir = std::env::temp_dir().join(format!("ux-replace-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    #[cfg(unix)]
    let dir = dir.canonicalize().unwrap();
    let old = vec![(dir.join("old"), None)];
    let new = vec![(dir.join("new"), None)];
    w.observe(start, 7, 0, old.clone());
    w.remaining = 2;
    w.observe(at(11), 7, 2, new.clone());
    assert_eq!(w.until, Some(at(21)));
    w.observe(at(22), 7, 1, new.clone());
    assert_eq!(w.until, Some(at(32)));
    for (t, n) in [(23, 0), (24, 2), (25, 1), (33, 1)] {
        w.disarm();
        w.observe(at(t), 7, n, new.clone());
        assert_eq!(w.until, Some(at(32)));
        assert_eq!(w.remaining, 2);
    }
    w.observe(at(34), 8, 1, old.clone());
    w.observe(at(35), 8, 0, old.clone());
    w.observe(at(45), 8, 1, old);
    assert_eq!(w.until, Some(at(44)));
    std::fs::remove_dir(dir).unwrap();
}

#[cfg(all(test, unix))]
#[test]
fn busy_open_and_registration_gap() {
    use std::fs;
    let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "busy-open-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let path = root.join("sample");
    fs::write(&path, []).unwrap();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut w = Watch::default();
    let sample = |busy| {
        vec![(
            path.clone(),
            baseline(checked(&path).map_err(file_error), busy).unwrap(),
        )]
    };
    w.observe(start, 7, 0, sample(true));
    fs::write(&path, [0]).unwrap();
    w.registered();
    let opens = std::cell::Cell::new(0);
    for n in 1..=4 {
        fs::write(&path, vec![0; n as usize + 1]).unwrap();
        w.signal = true;
        assert!(!w.changed_with(at(n * 400 - 1), |_| panic!("noise opened target")));
        fs::write(&path, []).unwrap();
        assert!(!w.changed_with(at(n * 400), |_| {
            opens.set(opens.get() + 1);
            false
        }));
        assert_eq!(opens.get(), n);
        assert_eq!(w.remaining, 4);
    }
    assert!(w.changed(at(2000)));
    assert!(!w.changed_with(at(2050), |_| panic!("duplicate open")));
    assert_eq!(w.remaining, 3);
    w.observe(at(2100), 7, 0, sample(false));
    fs::write(&path, b"x").unwrap();
    w.registered();
    fs::remove_file(&path).unwrap();
    fs::remove_dir(root).unwrap();
    assert!(w.changed(at(2150)));
    assert_eq!(w.remaining, 2);
}

#[cfg(test)]
#[test]
fn invisible_images_empty_live_missing_pbe_late_ux() {
    use std::fs;
    let tmp = std::env::temp_dir();
    #[cfg(unix)]
    let tmp = tmp.canonicalize().unwrap();
    let root = tmp.join(format!("no-image-{}", std::process::id()));
    let dir = root.join("WeGameApps/LOL/LeagueClient");
    fs::create_dir_all(&dir).unwrap();
    for name in ["LeagueClient.exe", "LeagueClientUx.exe", "lockfile"] {
        fs::write(dir.join(name), []).unwrap();
    }
    let pbe = root.join("PBE/lockfile");
    let live = dir.join("lockfile");
    let mut files = vec![pbe.clone()];
    let (active, images) = Images::default().append(&mut files);
    assert!(active.is_none() && images.is_empty());
    let mut verified = std::collections::HashSet::from([pbe]);
    add_wegame(&root, &mut files, &mut verified);
    let mut stage = Stage::Installed;
    let mut samples = vec![];
    for path in files {
        assert!(verified.contains(&path));
        let reason = match checked(&path).map_err(file_error) {
            Ok(Some(m)) => read_checked(&path, &m).err().unwrap(),
            Err(reason) => reason,
            Ok(None) => panic!("unsafe fixture"),
        };
        retain_reason(&mut stage, reason, true);
        samples.push((
            path.clone(),
            baseline(checked(&path).map_err(file_error), false).unwrap(),
        ));
    }
    wake_order(&mut samples, active.as_deref());
    assert_eq!(samples[0].0, live);
    assert_eq!(stage, Stage::FileEmpty);
    assert_eq!(stage.hint().0, "连接文件为空");
    let mut w = Watch::default();
    let now = Instant::now();
    w.observe(now, 7, 0, samples.clone());
    let late = now + Duration::from_secs(12);
    assert!(!w.changed(late));
    w.observe(late, 7, 1, samples);
    fs::write(live, b"x").unwrap();
    assert!(w.changed(late + Duration::from_millis(450)));
    fs::remove_dir_all(root).unwrap();
}
