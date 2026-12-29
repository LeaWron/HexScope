use super::*;

// Only a matched acquisition consumes an offering. Levels cap the queue.
#[derive(Default, Clone)]
pub(super) struct Rounds {
    started: bool,
    consumed: u8,
    acquired_at: Option<Instant>,
    active: Option<(Instant, Vec<i64>)>,
    previous: Vec<i64>,
    seen: std::collections::HashSet<i64>,
}
impl Rounds {
    pub(super) fn discard_offer(&mut self) {
        self.active = None;
        self.seen.clear();
    }
    pub(super) fn observe(&mut self, at: Instant, ids: &[i64], round: Option<u8>) {
        if round.is_some() {
            self.started = true;
            if self.active.as_ref().is_some_and(|(prev, _)| {
                at.saturating_duration_since(*prev) >= Duration::from_secs(2)
            }) {
                self.seen.clear();
            }
            self.seen.extend(ids.iter().copied());
            self.active = Some((at, ids.to_vec()));
        } else {
            self.seen.clear();
        }
    }
    pub(super) fn acquire(
        &mut self,
        held: &[i64],
        old: &[i64],
        ambiguous: bool,
    ) -> Option<(i64, std::collections::HashSet<i64>)> {
        if !ambiguous
            && let Some((t, ids)) = self.active.take()
            && t.elapsed() < Duration::from_secs(10)
            && let Some(&picked) = ids.iter().find(|id| held.contains(id) && !old.contains(id))
        {
            self.consumed = self.consumed.saturating_add(1);
            self.acquired_at = Some(Instant::now());
            self.previous = ids;
            Some((picked, std::mem::take(&mut self.seen)))
        } else {
            self.discard_offer();
            None
        }
    }
}
impl Session {
    pub(super) fn estimate(&self, win: Window, ids: &[i64]) -> Option<u8> {
        let a = &self.auto;
        if self.window != Some(win)
            || ids.contains(&0)
            || !matches!(ids.len(), 3 | 4)
            || ids
                .iter()
                .enumerate()
                .any(|(i, id)| ids[..i].contains(id) || self.current.held.contains(id))
        {
            return None;
        }
        let (level, _, opening) = self.inventory.signal(win)?;
        let r = a.consumed.checked_add(1)?;
        // Beyond the level gates, keep the same two-second offer window as observe().
        if self.provisional.is_some() && self.current.transform_pending
            && (r == 1 || r > 4 && a.acquired_at.is_none_or(|t| t.elapsed() < Duration::from_secs(2)))
        {
            return None;
        }
        if r <= 4 && level < 3 + 4 * (r - 1) {
            return None;
        }
        if (!a.started && !opening) || a.previous == ids {
            return None;
        }
        Some(r)
    }
    pub(super) fn progress(&self, win: Option<Window>, ids: &[i64]) -> Progress {
        let mut p = self.current.clone();
        p.round = p.round.or_else(|| win.and_then(|w| self.estimate(w, ids)));
        p
    }
    pub(super) fn lock_round(&mut self, value: Option<u8>) {
        if self.current.round == value {
            return;
        }
        let mut next = self.current.clone();
        next.round = value;
        self.change(
            next,
            value.map_or_else(|| "恢复自动".into(), round_label),
            false,
            false,
        );
        self.revision += 1;
    }
}

pub(super) fn round_label(n: u8) -> String {
    format!("第{n}轮")
}
