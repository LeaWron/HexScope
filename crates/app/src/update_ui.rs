use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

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
}
fn handoff(mut pipe: impl Write, safe: bool) -> Result<(), Failure> {
    if !safe {
        return Err("请先处理未保存的设置，再重试");
    }
    pipe.write_all(b"GO\n").map_err(|_| FAILED)
}
impl Updates {
    pub(super) fn start(&mut self, seq: Option<u64>, automatic: bool, install: bool) {
        if self.job.is_some() {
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
        let (tx, rx) = mpsc::channel();
        self.message = "";
        self.job = Some(Job {
            rx,
            automatic,
            install,
            deadline: Instant::now() + Duration::from_secs(if install { 600 } else { 60 }),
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
        let Some(job) = &self.job else { return };
        ui.request_repaint_after(Duration::from_millis(150));
        let result = match job.rx.try_recv() {
            _ if Instant::now() >= job.deadline => Err(TIMEOUT),
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(FAILED),
        };
        let automatic = job.automatic;
        self.job = None;
        self.message = "";
        match result {
            Ok(Reply::Current) => {
                self.available = None;
                self.notify = false;
                if !automatic {
                    self.message = "已是最新版本";
                }
            }
            Ok(Reply::Available(v)) => {
                self.available = Some(v);
                self.notify = true;
            }
            Ok(Reply::Ready(pipe)) => match handoff(pipe, safe) {
                Ok(()) => ui.request_close(),
                Err(msg) => self.message = msg,
            },
            Err(msg) if !automatic => {
                self.message = msg;
                self.available = None;
            }
            Err(_) => (),
        }
    }
    pub(super) fn draw(&mut self, ui: &mut cpui::Ui, seq: Option<u64>, banner: bool) {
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
            if !self.message.is_empty() {
                ui.text(self.message).muted();
            }
            if banner && self.job.is_none() && ui.button("稍后").clicked() {
                self.notify = false;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
