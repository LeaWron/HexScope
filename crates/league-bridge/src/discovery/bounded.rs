use super::*;
use std::sync::{Arc, atomic::Ordering};
use std::time::Instant;

pub(super) const LIMIT: Duration = Duration::from_secs(16);
type Outcome = std::result::Result<Option<LcuConfig>, Stage>;

pub(super) struct Task {
    pub(super) results: mpsc::Receiver<Outcome>,
    cancel: Arc<AtomicBool>,
    pub(super) complete: Arc<AtomicBool>,
}
impl Drop for Task {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
struct Slot(&'static AtomicBool);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
impl Task {
    #[cfg(test)]
    pub(super) fn mock(results: mpsc::Receiver<Outcome>) -> Self {
        Self {
            results,
            cancel: Default::default(),
            complete: Default::default(),
        }
    }
    fn start(
        busy: &'static AtomicBool,
        limit: Duration,
        run: impl FnOnce(&AtomicBool, Instant) -> Outcome + Send + 'static,
    ) -> std::result::Result<Option<Self>, Stage> {
        if busy.swap(true, Ordering::AcqRel) {
            return Ok(None);
        }
        // Moving the guard into the closure covers failed thread creation too.
        let slot = Slot(busy);
        let deadline = Instant::now() + limit;
        let (tx, results) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let complete = Arc::new(AtomicBool::new(false));
        let signal = complete.clone();
        thread::Builder::new()
            .spawn(move || {
                let outcome = run(&flag, deadline);
                // Stamp validity here, independently of the next consumer poll.
                let outcome = if Instant::now() >= deadline || flag.load(Ordering::Acquire) {
                    Err(Stage::Timeout)
                } else {
                    outcome
                };
                drop(slot);
                let _ = tx.send(outcome);
                signal.store(true, Ordering::Release);
            })
            .map_err(|e| io_stage(&e))?;
        Ok(Some(Self {
            results,
            cancel,
            complete,
        }))
    }
}

fn io_stage(err: &std::io::Error) -> Stage {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        Stage::Access
    } else {
        Stage::DetectionFailed
    }
}

trait Probe {
    fn poll(&mut self) -> std::io::Result<Option<Outcome>>;
    fn stop(&mut self);
}
fn supervise(mut probe: impl Probe, cancel: &AtomicBool, deadline: Instant) -> Outcome {
    loop {
        if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            probe.stop();
            return Err(Stage::Timeout);
        }
        match probe.poll() {
            Ok(Some(result)) => {
                return if Instant::now() >= deadline {
                    Err(Stage::Timeout)
                } else {
                    result
                };
            }
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(err) => {
                probe.stop();
                return Err(io_stage(&err));
            }
        }
    }
}

#[cfg(windows)]
pub(super) fn launch() -> std::result::Result<Option<Task>, Stage> {
    use std::process::Stdio;
    static BUSY: AtomicBool = AtomicBool::new(false);
    Task::start(&BUSY, LIMIT, |cancel, deadline| {
        if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err(Stage::Timeout);
        }
        let child = cim_command()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| io_stage(&e))?;
        supervise(
            Helper {
                child: Some(child),
                bytes: Vec::new(),
            },
            cancel,
            deadline,
        )
    })
}

#[cfg(windows)]
struct Helper {
    child: Option<std::process::Child>,
    bytes: Vec<u8>,
}
#[cfg(windows)]
impl Drop for Helper {
    fn drop(&mut self) {
        self.stop()
    }
}
#[cfg(windows)]
impl Probe for Helper {
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    fn poll(&mut self) -> std::io::Result<Option<Outcome>> {
        use std::{
            ffi::c_void,
            io::{self, Read},
            os::windows::io::AsRawHandle,
            ptr::null_mut,
        };
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn PeekNamedPipe(
                pipe: *mut c_void,
                buf: *mut c_void,
                size: u32,
                read: *mut u32,
                available: *mut u32,
                left: *mut u32,
            ) -> i32;
        }
        let child = self.child.as_mut().unwrap();
        let status = child.try_wait()?;
        let stdout = child.stdout.as_mut().unwrap();
        // Single reader. Never wait for EOF or read more than is already buffered.
        let mut available = 0;
        // SAFETY: stdout owns the live pipe and available is writable for this call.
        if unsafe {
            PeekNamedPipe(
                stdout.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::BrokenPipe {
                return Err(err);
            }
        } else if available > 0 {
            let mut buf = [0; 8192];
            let n = buf.len().min(available as usize);
            stdout.read_exact(&mut buf[..n])?;
            if self.bytes.len() + n > 1024 * 1024 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.bytes.extend_from_slice(&buf[..n]);
            return Ok(None);
        }
        let Some(status) = status else {
            return Ok(None);
        };
        self.child.take();
        if !status.success() {
            return Err(io::ErrorKind::Other.into());
        }
        let text = String::from_utf8_lossy(&self.bytes);
        Ok(Some(unique(&text)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Stalled(mpsc::Sender<()>, bool);
    impl Probe for Stalled {
        fn poll(&mut self) -> std::io::Result<Option<Outcome>> {
            if self.1 {
                Err(std::io::ErrorKind::BrokenPipe.into())
            } else {
                Ok(None)
            }
        }
        fn stop(&mut self) {
            self.0.send(()).unwrap()
        }
    }

    #[test]
    fn timeout_error_and_cancel_reap_before_retry() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        let wait = Duration::from_secs(3);
        for mode in 0..3 {
            let (tx, rx) = mpsc::channel();
            let limit = if mode == 0 {
                Duration::from_millis(50)
            } else {
                wait
            };
            let task = Task::start(&BUSY, limit, move |flag, end| {
                supervise(Stalled(tx, mode == 1), flag, end)
            })
            .unwrap()
            .unwrap();
            if mode == 2 {
                assert!(Task::start(&BUSY, wait, |_, _| panic!()).unwrap().is_none());
                drop(task);
            } else {
                let result = task.results.recv_timeout(wait).unwrap();
                assert_eq!(
                    result.err(),
                    Some(if mode == 0 {
                        Stage::Timeout
                    } else {
                        Stage::DetectionFailed
                    })
                );
            }
            rx.recv_timeout(wait).unwrap();
            assert!(rx.recv_timeout(wait).is_err());
            let until = Instant::now() + wait;
            while BUSY.load(Ordering::Acquire) {
                assert!(Instant::now() < until);
                thread::yield_now();
            }
            let retry = Task::start(&BUSY, wait, |_, _| Ok(config("123", "mock", "")))
                .unwrap()
                .unwrap();
            assert!(retry.results.recv_timeout(wait).unwrap().unwrap().is_some());
        }
    }

    #[test]
    fn stale_receiver_cannot_release_new_slot_or_receive_retry() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        let wait = Duration::from_secs(3);
        let (tx, rx) = mpsc::channel();
        let old = Task::start(&BUSY, wait, move |_, _| {
            rx.recv_timeout(wait).unwrap();
            Ok(config("123", "mock", ""))
        })
        .unwrap()
        .unwrap();
        let flag = old.cancel.clone();
        drop(old);
        assert!(flag.load(Ordering::Acquire));
        tx.send(()).unwrap();
        let until = Instant::now() + wait;
        while BUSY.load(Ordering::Acquire) {
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        let retry = Task::start(&BUSY, wait, |_, _| Ok(config("456", "mock", "")))
            .unwrap()
            .unwrap();
        assert_eq!(
            retry
                .results
                .recv_timeout(wait)
                .unwrap()
                .unwrap()
                .unwrap()
                .port,
            456
        );
    }

    #[test]
    fn late_success_is_expired_and_denial_is_explicit() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        let task = Task::start(&BUSY, Duration::ZERO, |_, _| Ok(config("123", "mock", "")))
            .unwrap()
            .unwrap();
        assert_eq!(
            task.results
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .err(),
            Some(Stage::Timeout)
        );
        assert_eq!(
            io_stage(&std::io::ErrorKind::PermissionDenied.into()),
            Stage::Access
        );
    }
}

fn unique(text: &str) -> Outcome {
    let mut saw_record = false;
    let mut items = text.lines().filter_map(|line| {
        saw_record |= !line.trim().is_empty();
        parse_client_args(line)
    });
    let one = items.next();
    if items.next().is_some() {
        Err(Stage::Ambiguous)
    } else if one.is_none() && saw_record {
        Err(Stage::Rejected)
    } else {
        Ok(one)
    }
}

#[test]
fn completed_records() {
    for text in ["", "  \r\n\t"] {
        assert!(matches!(unique(text), Ok(None)));
    }
    assert!(matches!(unique("invalid\n  "), Err(Stage::Rejected)));
    let valid = "--app-port=4567 --remoting-auth-token=mock";
    assert!(matches!(unique(&format!("invalid\n{valid}")), Ok(Some(_))));
    assert!(matches!(
        unique(&format!("{valid}\n{valid}")),
        Err(Stage::Ambiguous)
    ));
}

#[test]
fn completion_wakes_without_consuming_or_relaunching() {
    static BUSY: AtomicBool = AtomicBool::new(false);
    let mut pending = Pending::default();
    let mut stage = Stage::Running;
    let key = (1, vec![], vec![]);
    let (tx, rx) = mpsc::channel();
    pending.poll(key.clone(), &mut stage, || {
        Task::start(&BUSY, LIMIT, move |_, _| {
            rx.recv().unwrap();
            Ok(None)
        })
    });
    assert!(!pending.completed());
    tx.send(()).unwrap();
    let end = Instant::now() + Duration::from_secs(3);
    while !pending.completed() {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(1));
    }
    pending.poll(key.clone(), &mut stage, || panic!());
    assert_eq!(stage, Stage::NoRecords);
    assert!(!pending.completed());
    pending.poll(key, &mut stage, || panic!());
}
