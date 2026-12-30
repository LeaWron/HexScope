use super::{MatchStage, Stage};
use std::sync::{Arc, RwLock};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagFailure {
    Timeout,
    Refused,
    Identity,
    Phase,
    Transport,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagRequest {
    Probe,
    History,
    Queues,
    Draft,
    Lobby,
    Flow,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetReason {
    Disconnect,
    Account,
    Region,
    Phase,
    Roster,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagEvent {
    Phase(MatchStage),
    Queue(i64),
    Request {
        kind: DiagRequest,
        ms: u64,
        failure: Option<DiagFailure>,
    },
    Reset {
        reason: ResetReason,
        changed_connection: bool,
    },
    Draft {
        team: usize,
        bench: usize,
        cards: usize,
    },
}
pub type DiagHook = Arc<dyn Fn(DiagEvent) + Send + Sync>;
static HOOK: RwLock<Option<DiagHook>> = RwLock::new(None);
pub fn set_diag_hook(hook: Option<DiagHook>) {
    *HOOK.write().unwrap() = hook;
}
pub(super) fn emit(event: DiagEvent) {
    let hook = HOOK.read().unwrap().clone();
    if let Some(f) = hook {
        f(event);
    }
}
pub(super) fn probe(stage: Stage, elapsed: Duration, disconnected: bool) {
    let failure = match stage {
        Stage::Ready => None,
        Stage::Timeout => Some(DiagFailure::Timeout),
        Stage::Refused => Some(DiagFailure::Refused),
        Stage::Identity => Some(DiagFailure::Identity),
        Stage::Phase => Some(DiagFailure::Phase),
        _ => Some(DiagFailure::Transport),
    };
    emit(DiagEvent::Request {
        kind: DiagRequest::Probe,
        ms: elapsed.as_millis() as u64,
        failure,
    });
    if disconnected {
        emit(DiagEvent::Reset {
            reason: ResetReason::Disconnect,
            changed_connection: true,
        });
    }
}

pub(super) fn measure<T>(
    kind: DiagRequest,
    f: impl FnOnce() -> super::Result<T>,
) -> super::Result<T> {
    let start = std::time::Instant::now();
    let result = f();
    let failure = result.as_ref().err().map(|e| {
        if let Some(err) = e.downcast_ref::<reqwest::Error>() {
            if err.is_timeout() {
                return DiagFailure::Timeout;
            }
            if err
                .status()
                .is_some_and(|s| matches!(s.as_u16(), 401 | 403))
            {
                return DiagFailure::Refused;
            }
        }
        DiagFailure::Transport
    });
    emit(DiagEvent::Request {
        kind,
        ms: start.elapsed().as_millis() as u64,
        failure,
    });
    result
}

#[test]
fn hook_reports_only_typed_values_and_can_be_detached() {
    let (tx, rx) = std::sync::mpsc::channel();
    set_diag_hook(Some(Arc::new(move |e| {
        let _ = tx.send(e);
    })));
    probe(Stage::Timeout, Duration::from_millis(13579), false);
    set_diag_hook(None);
    let expected = DiagEvent::Request {
        kind: DiagRequest::Probe,
        ms: 13579,
        failure: Some(DiagFailure::Timeout),
    };
    assert!(rx.try_iter().any(|e| e == expected));
    emit(expected);
    assert!(!rx.try_iter().any(|e| e == expected));
}

// A separate hook keeps existing exhaustive DiagEvent consumers compatible.
// Never pass URLs, response bodies, credentials or raw errors to the listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadSource {
    LiveFeed, ReplayOwner, ReplayMetadata, ReplayRoute,
    SessionOpen, SessionRead, RemoteProfile, LocalProfile, Rank, HeaderStart,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFailure {
    Transport, Timeout, Http(u16), Decode, Missing, Budget, Storage, Unavailable,
}
pub type ReadHook = Arc<dyn Fn(ReadSource, ReadFailure) + Send + Sync>;
static READ_HOOK: RwLock<Option<ReadHook>> = RwLock::new(None);
pub fn set_read_hook(hook: Option<ReadHook>) {
    *READ_HOOK.write().unwrap() = hook;
}
pub(super) fn report(source: ReadSource, failure: ReadFailure) {
    let hook = READ_HOOK.read().unwrap().clone();
    if let Some(f) = hook { f(source, failure); }
}
pub(super) fn classify(e: &(dyn std::error::Error + 'static)) -> ReadFailure {
    if let Some(e) = e.downcast_ref::<reqwest::Error>() {
        if e.is_timeout() { return ReadFailure::Timeout; }
        if e.is_decode() { return ReadFailure::Decode; }
        if let Some(status) = e.status() { return ReadFailure::Http(status.as_u16()); }
    }
    if e.is::<serde_json::Error>() { return ReadFailure::Decode; }
    if e.is::<super::history::RetryAt>() { return ReadFailure::Http(429); }
    ReadFailure::Transport
}
