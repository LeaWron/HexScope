use super::{KitCache, Result, ResultBytes};
use std::{
    collections::VecDeque,
    sync::{Mutex, mpsc},
    thread,
};

type Prepare<'a> = dyn FnMut(&str) -> std::result::Result<bool, String> + 'a;
type Fetch<'a> = dyn FnMut(&[String], &mut Prepare<'_>) -> ResultBytes + 'a;
struct Job {
    index: usize,
    path: String,
    retry: bool,
    reply: mpsc::Sender<(usize, ResultBytes)>,
}

enum Slot {
    Reading,
    Ready(ResultBytes),
    Cached,
}

pub(super) fn run<T>(
    cache: &KitCache,
    load: impl FnOnce(&mut Fetch<'_>) -> Result<T>,
) -> Result<T> {
    run_with(|path, retry| cache.read_object(path, retry), load)
}

fn run_with<T>(
    read: impl Fn(&str, bool) -> ResultBytes + Sync,
    load: impl FnOnce(&mut Fetch<'_>) -> Result<T>,
) -> Result<T> {
    let (tx, rx) = mpsc::channel::<Job>();
    let jobs = Mutex::new(rx);
    thread::scope(|scope| {
        let tx = tx;
        for _ in 0..2 {
            thread::Builder::new()
                .spawn_scoped(scope, || {
                    loop {
                        let job = jobs.lock().unwrap().recv();
                        let Ok(job) = job else { break };
                        let result = read(&job.path, job.retry);
                        let _ = job.reply.send((job.index, result));
                    }
                })
                .map_err(|e| format!("启动 ARAMKit 下载线程失败：{e}"))?;
        }
        let mut pending = VecDeque::<(String, Slot)>::new();
        let (mut reply, mut completed) = mpsc::channel();
        let (mut first, mut reading, mut buffered) = (0, 0, 0);
        let result = load(&mut |remaining, prepare| {
            let path = remaining.first().ok_or("ARAMKit 下载列表不完整")?;
            if pending.front().is_some_and(|(p, _)| p != path) {
                // Abandon replies from a failed band.
                pending.clear();
                (reply, completed) = mpsc::channel();
                (first, reading, buffered) = (0, 0, 0);
            }
            loop {
                if pending
                    .front()
                    .is_some_and(|(_, slot)| !matches!(slot, Slot::Reading))
                {
                    first += 1;
                    return match pending.pop_front().unwrap().1 {
                        Slot::Ready(bytes) => {
                            buffered -= 1;
                            bytes
                        }
                        Slot::Cached => read(path, false),
                        Slot::Reading => unreachable!(),
                    };
                }
                while reading < 2 && pending.len() < remaining.len() {
                    let p = &remaining[pending.len()];
                    let retry = prepare(p)?;
                    tx.send(Job {
                        index: first + pending.len(),
                        path: p.clone(),
                        retry,
                        reply: reply.clone(),
                    })
                    .map_err(|e| e.to_string())?;
                    pending.push_back((p.clone(), Slot::Reading));
                    reading += 1;
                }
                let (index, bytes) = completed
                    .recv()
                    .map_err(|_| "ARAMKit 下载线程中断，请重新同步")?;
                reading -= 1;
                // read_object persists successes before returning. Keep two replies
                // plus two readers in memory, even if the first file stalls.
                pending[index - first].1 = if buffered >= 2 && index != first && bytes.is_ok() {
                    Slot::Cached
                } else {
                    buffered += 1;
                    Slot::Ready(bytes)
                };
            }
        });
        drop(tx);
        result
    })
}

#[test]
fn slow_first_does_not_block_later_files() {
    let (signal, wait) = mpsc::channel();
    let wait = Mutex::new(wait);
    let paths = ["0", "1", "2", "3", "4", "5"].map(String::from);
    run_with(
        |path, _| {
            if path == "0" {
                wait.lock()
                    .unwrap()
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .map_err(|e| e.to_string())?;
            }
            if path == "5" {
                signal.send(()).unwrap();
            }
            Ok(path.as_bytes().to_vec())
        },
        |fetch| {
            for (i, path) in paths.iter().enumerate() {
                assert_eq!(fetch(&paths[i..], &mut |_| Ok(false))?, path.as_bytes());
            }
            Ok(())
        },
    )
    .unwrap();
}
