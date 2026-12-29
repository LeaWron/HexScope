use super::{KitCache, Result, ResultBytes};
use std::{
    collections::VecDeque,
    sync::{Mutex, mpsc},
    thread,
};

type Prepare<'a> = dyn FnMut(&str) -> std::result::Result<bool, String> + 'a;
type Fetch<'a> = dyn FnMut(&[String], &mut Prepare<'_>) -> ResultBytes + 'a;
struct Job {
    path: String,
    retry: bool,
    reply: mpsc::Sender<ResultBytes>,
}

// Two shared-client readers overlap network waits. One pair per reader lets
// both start a large single-augment file even when details finish out of order.
pub(super) fn run<T>(
    cache: &KitCache,
    load: impl FnOnce(&mut Fetch<'_>) -> Result<T>,
) -> Result<T> {
    let (tx, rx) = mpsc::channel::<Job>();
    let jobs = Mutex::new(rx);
    let failure = Mutex::new(None::<String>);
    thread::scope(|scope| {
        let tx = tx;
        for _ in 0..2 {
            thread::Builder::new()
                .spawn_scoped(scope, || {
                    loop {
                        let job = jobs.lock().unwrap().recv();
                        let Ok(job) = job else { break };
                        if failure.lock().unwrap().is_some() {
                            break;
                        }
                        let result = cache.read_object(&job.path, job.retry);
                        if let Err(e) = &result
                            && !super::missing_single(&job.path, e)
                        {
                            failure.lock().unwrap().get_or_insert_with(|| e.clone());
                        }
                        let _ = job.reply.send(result);
                    }
                })
                .map_err(|e| format!("启动 ARAMKit 下载线程失败：{e}"))?;
        }
        let mut pending = VecDeque::new();
        let result = load(&mut |remaining, prepare| {
            if let Some(e) = failure.lock().unwrap().clone() {
                return Err(e);
            }
            for p in remaining.iter().take(4).skip(pending.len()) {
                let retry = prepare(p)?;
                let (reply, response) = mpsc::channel();
                let guard = failure.lock().unwrap();
                if let Some(e) = &*guard {
                    return Err(e.clone());
                }
                tx.send(Job {
                    path: p.clone(),
                    retry,
                    reply,
                })
                .map_err(|e| e.to_string())?;
                pending.push_back(response);
            }
            pending.pop_front().unwrap().recv().map_err(|_| {
                failure
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| "ARAMKit 下载线程中断，请重新同步".into())
            })?
        });
        // Parsing or validation can fail while a later job is still queued.
        if let Err(error) = &result {
            failure
                .lock()
                .unwrap()
                .get_or_insert_with(|| error.to_string());
        }
        drop(tx);
        result
    })
}
