use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

const KEY: &str = "auto_check_updates";
const DAY: Duration = Duration::from_secs(24 * 3600);
type Failure = &'static str;
const FAILED: Failure = "更新失败，请重试";
const TIMEOUT: Failure = "连接超时，请重试";
const UNSUPPORTED: Failure = "请使用正式版安装包升级";
enum Reply {
    Current,
    Available(String),
    Ready(ChildStdin),
}
type Outcome = Result<Reply, Failure>;

fn parse(input: impl Read, pipe: Option<ChildStdin>) -> Outcome {
    let mut raw = String::new();
    BufReader::new(input.take(128))
        .read_line(&mut raw)
        .map_err(|_| FAILED)?;
    let line = raw.strip_suffix('\n').ok_or(FAILED)?;
    match line.strip_suffix('\r').unwrap_or(line) {
        "CURRENT" if pipe.is_none() => Ok(Reply::Current),
        "READY" => pipe.map(Reply::Ready).ok_or(FAILED),
        "ERROR network" => Err("网络异常，请重试"),
        "ERROR timeout" => Err(TIMEOUT),
        "ERROR verify" => Err("校验失败，请重新检查"),
        "ERROR busy" => Err("正在更新，请稍后重试"),
        "ERROR changed" => Err("版本已变化，请重新检查"),
        "ERROR cancel" => Err("已取消更新"),
        "ERROR install" => Err("安装准备失败，请重试"),
        "ERROR unsupported" => Err(UNSUPPORTED),
        line if pipe.is_none() => {
            let v = line.strip_prefix("AVAILABLE ").ok_or(FAILED)?;
            if v.split('.').count() != 3 || !v.split('.').all(super::release::canonical) {
                return Err(FAILED);
            }
            Ok(Reply::Available(v.into()))
        }
        _ => Err(FAILED),
    }
}
fn run(path: std::path::PathBuf, version: Option<String>) -> Outcome {
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    if let Some(v) = version {
        command
            .arg("--install-update")
            .arg(std::process::id().to_string())
            .arg(v)
            .stdin(Stdio::piped());
    } else {
        command.arg("--check-update").stdin(Stdio::null());
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| UNSUPPORTED)?;
    let result = parse(child.stdout.take().ok_or(FAILED)?, child.stdin.take());
    if !matches!(result, Ok(Reply::Ready(_))) {
        let _ = child.wait();
    }
    result
}

struct Job {
    rx: Receiver<Outcome>,
    deadline: Instant,
    automatic: bool,
    install: bool,
}
#[derive(Default)]
pub(super) struct Updates {
    job: Option<Job>,
    pub(super) available: Option<String>,
    message: Failure,
    notify: bool,
    disabled: bool,
    preference_error: bool,
    schedule: Option<(u64, Instant)>,
}
fn handoff(mut pipe: impl Write, safe: bool) -> Result<(), Failure> {
    if !safe {
        return Err("请先处理未保存的设置，再重试");
    }
    pipe.write_all(b"GO\n").map_err(|_| FAILED)
}
impl Updates {
    pub(super) fn load_preference(&mut self, db: &crate::Storage) {
        match db.setting(KEY) {
            Ok(value) => self.disabled = value.as_deref() == Some("0"),
            Err(_) => {
                self.disabled = true;
                self.preference_error = true;
            }
        }
    }
    fn save_preference(&mut self, db: &crate::Storage, enabled: bool) {
        self.preference_error = db
            .save_setting(KEY, if enabled { "1" } else { "0" })
            .is_err();
        if !self.preference_error {
            self.disabled = !enabled;
        }
    }
    pub(super) fn schedule(&mut self, seq: Option<u64>, skip: bool, now: Instant) {
        self.schedule = seq.map(|n| (n, if skip { now + DAY } else { now }));
        self.tick(now);
    }
    pub(super) fn tick(&mut self, now: Instant) {
        if let Some((seq, due)) = self.schedule
            && !self.disabled
            && now >= due
            && self.job.is_none()
        {
            self.start_at(Some(seq), true, false, now);
        }
    }

    pub(super) fn start(&mut self, seq: Option<u64>, automatic: bool, install: bool) {
        self.start_at(seq, automatic, install, Instant::now());
    }
    fn start_at(&mut self, seq: Option<u64>, automatic: bool, install: bool, now: Instant) {
        if self.job.is_some() || (automatic && (install || self.disabled)) {
            return;
        }
        let version = if install {
            let Some(v) = self.available.clone() else {
                return;
            };
            Some(v)
        } else {
            None
        };
        // Manual checks and failures also defer the next background attempt.
        if let Some((_, due)) = &mut self.schedule {
            *due = now + DAY;
        }
        let (tx, rx) = mpsc::channel();
        self.message = "";
        self.job = Some(Job {
            rx,
            automatic,
            install,
            deadline: now + Duration::from_secs(if install { 600 } else { 60 }),
        });
        let _ = std::thread::Builder::new().spawn(move || {
            let _ = tx.send(
                seq.and_then(super::release::helper)
                    .ok_or(UNSUPPORTED)
                    .and_then(|p| run(p, version)),
            );
        });
    }
    pub(super) fn finish(&mut self, ui: &mut cpui::Ui, safe: bool) {
        if self.job.is_some() {
            ui.request_repaint_after(Duration::from_millis(150));
            if self.poll_exit(safe) {
                ui.close_window();
            }
        }
    }
    pub(super) fn poll_exit(&mut self, safe: bool) -> bool {
        let Some(job) = &self.job else { return false };
        let result = match job.rx.try_recv() {
            _ if Instant::now() >= job.deadline => Err(TIMEOUT),
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(_) => Err(FAILED),
        };
        let automatic = job.automatic;
        self.job = None;
        self.message = "";
        if automatic && self.disabled {
            return false;
        }
        match result {
            Ok(Reply::Current) => {
                self.available = None;
                self.notify = false;
                if !automatic {
                    self.message = "已是最新版本";
                }
            }
            Ok(Reply::Available(v)) => {
                if !automatic || self.available.as_ref() != Some(&v) {
                    self.notify = true;
                }
                self.available = Some(v);
            }
            Ok(Reply::Ready(_)) if automatic => return false,
            Ok(Reply::Ready(pipe)) => match handoff(pipe, safe) {
                Ok(()) => return true,
                Err(msg) => self.message = msg,
            },
            Err(msg) if !automatic => {
                self.message = msg;
                self.available = None;
            }
            Err(_) => (),
        }
        false
    }
    pub(super) fn draw(
        &mut self,
        ui: &mut cpui::Ui,
        seq: Option<u64>,
        db: Option<&crate::Storage>,
    ) {
        let banner = db.is_none();
        if banner && !self.notify {
            return;
        }
        ui.row().gap(10).children(|ui| {
            if let Some(job) = &self.job {
                ui.text(if job.install {
                    "正在下载并校验…"
                } else {
                    "正在检查…"
                });
            } else if let Some(v) = &self.available {
                ui.text(format!("发现新版 v{v}")).truncate();
                if ui.button("立即更新").clicked() {
                    self.start(seq, false, true);
                }
            } else if ui.button("检查更新").clicked() {
                self.start(seq, false, false);
            }
            if let Some(db) = db {
                let mut enabled = !self.disabled;
                if ui.switch(&mut enabled, "自动检查更新").changed() {
                    self.save_preference(db, enabled);
                }
            }
            if banner && self.job.is_none() && ui.button("稍后").clicked() {
                self.notify = false;
            }
        });
        if !self.message.is_empty() {
            ui.text(self.message).muted();
        }
        if !banner && self.preference_error {
            ui.text("无法读写自动检查设置，请重试");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn complete(u: &mut Updates, outcome: Outcome) {
        let (tx, rx) = mpsc::channel();
        u.job.as_mut().unwrap().rx = rx;
        tx.send(outcome).unwrap();
        assert!(!u.poll_exit(true));
        assert!(u.job.is_none());
    }

    #[test]
    fn automatic_schedule() -> crate::Result<()> {
        let db = crate::Storage::open(":memory:")?;
        let mut u = Updates::default();
        u.load_preference(&db);
        let now = Instant::now();
        u.schedule(None, false, now);
        assert!(u.job.is_none());
        u.schedule(Some(7), false, now);
        let first = u.job.as_ref().unwrap();
        assert!(first.automatic && !first.install);
        let deadline = first.deadline;
        u.start(None, false, false);
        u.tick(now);
        assert_eq!(u.job.as_ref().unwrap().deadline, deadline);
        complete(&mut u, parse(&b"ERROR network\n"[..], None));
        assert!(u.message.is_empty() && !u.notify);
        u.save_preference(&db, false);
        u.save_preference(&db, true);
        u.tick(now + DAY - Duration::from_secs(1));
        assert!(u.job.is_none());
        u.tick(now + DAY);
        complete(&mut u, Ok(Reply::Current));
        assert!(u.message.is_empty() && !u.notify);
        u.tick(now + DAY);
        assert!(u.job.is_none());
        u.tick(now + DAY * 2);
        complete(&mut u, Ok(Reply::Available("1.0.0".into())));
        assert!(u.notify);
        u.start(Some(7), true, true);
        assert!(u.job.is_none());
        u.notify = false;
        u.tick(now + DAY * 3);
        complete(&mut u, Ok(Reply::Available("1.0.0".into())));
        assert!(!u.notify);
        Ok(())
    }

    #[test]
    fn restart_and_manual_override() -> crate::Result<()> {
        let db = crate::Storage::open(":memory:")?;
        let now = Instant::now();
        let mut u = Updates::default();
        u.schedule(Some(7), true, now);
        assert!(u.job.is_none());
        u.tick(now + DAY);
        u.save_preference(&db, false);
        complete(&mut u, Ok(Reply::Available("1.0.0".into())));
        assert!(!u.notify && u.available.is_none());
        let mut restarted = Updates::default();
        restarted.load_preference(&db);
        restarted.schedule(Some(7), false, now);
        restarted.tick(now + DAY);
        assert!(restarted.job.is_none());
        restarted.start(Some(7), false, false);
        assert!(!restarted.job.as_ref().unwrap().automatic);
        complete(&mut restarted, Ok(Reply::Current));
        assert_eq!(restarted.message, "已是最新版本");
        restarted.save_preference(&db, true);
        u.load_preference(&db);
        u.schedule(Some(7), false, now);
        assert!(u.job.is_some());
        Ok(())
    }

    #[test]
    fn retry_offscreen() -> crate::Result<()> {
        let mut app = crate::Dashboard::load(crate::Storage::open(":memory:")?, String::new())?;
        let mut ctx = cpui::Context::new(crate::palette(false));
        let mut buf = cpui::Offscreen::new(1080., 680., 1.)?;
        app.page = 4;
        for automatic in [true, false] {
            let updates = &mut app.release.updates;
            updates.start(None, automatic, false);
            let deadline = updates.job.as_ref().unwrap().deadline;
            updates.start(None, false, false);
            assert_eq!(updates.job.as_ref().unwrap().deadline, deadline);
            for _ in 0..10 {
                ctx.frame(&mut buf, &mut app);
                if app.release.updates.job.is_none() {
                    break;
                }
            }
            assert!(app.release.updates.job.is_none());
            assert_eq!(
                app.release.updates.message,
                if automatic { "" } else { UNSUPPORTED }
            );
        }
        let (tx, rx) = mpsc::channel();
        app.release.updates.job = Some(Job {
            rx,
            deadline: Instant::now() + Duration::from_secs(5),
            automatic: false,
            install: false,
        });
        tx.send(parse(&b"AVAILABLE 0.2.3\n"[..], None)).unwrap();
        app.page = 0;
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut app);
        }
        for label in ["立即更新", "稍后"] {
            assert!(
                ctx.accessibility()
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label().or(n.value()) == Some(label))
            );
        }
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn ready_pipe() {
        for safe in [false, true] {
            let mut child = Command::new("/bin/cat")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let Ok(Reply::Ready(pipe)) = parse(&b"READY\n"[..], child.stdin.take()) else {
                panic!()
            };
            assert_eq!(handoff(pipe, safe).is_ok(), safe);
            let result = child.wait_with_output().unwrap();
            assert_eq!(result.stdout, if safe { &b"GO\n"[..] } else { &[] });
        }
    }
    #[cfg(unix)]
    #[test]
    fn tray_ready_without_frame() {
        for safe in [false, true] {
            let mut child = Command::new("/bin/cat")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let (tx, rx) = mpsc::channel();
            let mut updates = Updates::default();
            updates.job = Some(Job {
                rx,
                deadline: Instant::now() + Duration::from_secs(5),
                automatic: false,
                install: true,
            });
            tx.send(parse(&b"READY\n"[..], child.stdin.take())).unwrap();
            assert_eq!(updates.poll_exit(safe), safe);
            assert!(!updates.poll_exit(safe));
            let result = child.wait_with_output().unwrap();
            assert_eq!(result.stdout, if safe { &b"GO\n"[..] } else { &[] });
        }
    }
    #[test]
    fn protocol() {
        assert!(matches!(parse(&b"CURRENT\n"[..], None), Ok(Reply::Current)));
        assert!(
            matches!(parse(&b"AVAILABLE 0.2.3\r\n"[..],None),Ok(Reply::Available(v)) if v=="0.2.3")
        );
        for bad in [
            "READY\n",
            "CURRENT",
            "AVAILABLE 1.02.3\n",
            "AVAILABLE 1.2\n",
            "AVAILABLE 1.2.3 x\n",
            "ERROR changed\n",
            "ERROR install\n",
        ] {
            assert!(parse(bad.as_bytes(), None).is_err());
        }
        let mut bytes = vec![];
        assert!(handoff(&mut bytes, false).is_err());
        assert!(bytes.is_empty());
        assert!(handoff(&mut [][..], true).is_err());
        handoff(&mut bytes, true).unwrap();
        assert_eq!(bytes, b"GO\n");
    }
}
