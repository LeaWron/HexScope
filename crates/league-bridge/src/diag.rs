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
