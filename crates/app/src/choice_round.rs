use super::*;

// Only a matched acquisition consumes an offering. Levels cap the queue.
#[derive(Default, Clone)]
pub(super) struct Rounds {
    bound: Option<Window>,
    interrupted: bool,
    consumed: u8,
    blocked: bool,
    active: Option<(Instant, Vec<i64>)>,
    previous: Vec<i64>,
    seen: std::collections::HashSet<i64>,
}
impl Rounds {
    pub(super) fn focus(&mut self, win: Option<Window>) {
        if let Some(w) = win {
            if let Some(old) = self.bound.replace(w)
                && old != w
            {
                if old.0 != w.0 {
                    self.invalidate();
                } else {
                    self.interrupted = true;
                    self.seen.clear();
                }
            }
        } else {
            self.interrupted = true;
            self.seen.clear();
        }
    }
    pub(super) fn invalidate(&mut self) {
        self.blocked = true;
        self.discard_offer();
    }
    pub(super) fn discard_offer(&mut self) {
        self.active = None;
        self.seen.clear();
    }
    pub(super) fn observe(&mut self, at: Instant, ids: &[i64], round: Option<u8>) {
        if round.is_some() {
            if self.active.as_ref().is_some_and(|(prev, _)| {
                at.saturating_duration_since(*prev) >= Duration::from_secs(2)
            }) {
                self.seen.clear();
            }
            self.seen.extend(ids.iter().copied());
            self.interrupted = false;
            self.active = Some((at, ids.to_vec()));
        } else {
            self.seen.clear();
        }
    }
    pub(super) fn acquire(
        &mut self,
        held: &[i64],
        old: usize,
        ambiguous: bool,
    ) -> Option<std::collections::HashSet<i64>> {
        if !ambiguous
            && !self.blocked
            && self.consumed as usize == old
            && !self.interrupted
            && held.len() == old + 1
            && let Some((t, ids)) = self.active.take()
            && t.elapsed() < Duration::from_secs(10)
            && ids.contains(&held[old])
        {
            self.consumed += 1;
            self.previous = ids;
            Some(std::mem::take(&mut self.seen))
        } else {
            self.invalidate();
            None
        }
    }
}
impl Session {
    pub(super) fn estimate(&self, win: Window, ids: &[i64]) -> Option<u8> {
        let a = &self.auto;
        if self.window != Some(win)
            || self.provisional.is_some()
                && self
                    .current
                    .held
                    .last()
                    .is_some_and(|id| matches!(id, 1237 | 1238 | 1243 | 12317))
            || a.blocked
            || a.consumed >= 4
            || ids.contains(&0)
            || !matches!(ids.len(), 3 | 4)
            || ids
                .iter()
                .enumerate()
                .any(|(i, id)| ids[..i].contains(id) || self.current.held.contains(id))
        {
            return None;
        }
        let (level, dead, opening) = self.inventory.signal(win)?;
        let r = a.consumed + 1;
        if level < 3 + 4 * a.consumed || level > 18 || (r > 1 && !dead) {
            return None;
        }
        if let Some((at, last)) = &a.active {
            // Across a missing interval we cannot distinguish a reroll from a new offer.
            if (a.interrupted || at.elapsed() >= Duration::from_secs(2)) && last != ids {
                return None;
            }
        } else if r == 1 {
            if !opening || !self.current.held.is_empty() {
                return None;
            }
        } else if a.previous == ids {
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
        self.live = None;
    }
}

pub(super) fn round_label(n: u8) -> String {
    format!("第{n}轮")
}
