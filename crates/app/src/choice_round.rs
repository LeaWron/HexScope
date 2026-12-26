use super::*;

// Only a matched acquisition consumes an offering. Levels cap the queue.
#[derive(Default)]
pub(super) struct Rounds {
    bound: Option<Window>,
    interrupted: bool,
    consumed: u8,
    blocked: bool,
    active: Option<(Instant, Vec<i64>)>,
    previous: Vec<i64>,
}
impl Rounds {
    pub(super) fn focus(&mut self, win: Option<Window>) {
        if let Some(w) = win {
            if self.bound.replace(w).is_some_and(|old| old != w) {
                self.invalidate();
            }
        } else {
            self.interrupted = true;
        }
    }
    pub(super) fn invalidate(&mut self) {
        self.blocked = true;
        self.active = None;
    }
    pub(super) fn observe(&mut self, at: Instant, ids: &[i64], round: Option<u8>) {
        if round.is_some() {
            self.interrupted = false;
            self.active = Some((at, ids.to_vec()));
        }
    }
    pub(super) fn acquire(&mut self, held: &[i64], old: usize, ambiguous: bool) {
        if !ambiguous
            && !self.interrupted
            && held.len() == old + 1
            && let Some((t, ids)) = self.active.take()
            && t.elapsed() < Duration::from_secs(10)
            && ids.contains(&held[old])
        {
            self.consumed += 1;
            self.previous = ids;
        } else {
            self.invalidate();
        }
    }
}
impl Session {
    pub(super) fn estimate(&self, win: Window, ids: &[i64]) -> Option<u8> {
        let a = &self.auto;
        if self.window != Some(win)
            || a.blocked
            || a.consumed >= 4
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
    pub(super) fn round_label(&self, r: Option<u8>) -> String {
        if let Some(n) = self.current.round {
            format!("锁定第{n}轮")
        } else if let Some(n) = r {
            let evidence = if n == 1 {
                "开局候选"
            } else {
                "已选核对"
            };
            format!("推定第{n}轮 · {evidence}")
        } else if self.auto.blocked {
            "轮次待确认 · 请手选".into()
        } else if self.live.is_some() && !self.board.enabled {
            "轮次待确认 · 可手选".into()
        } else {
            "轮次待确认".into()
        }
    }
    pub(super) fn lock_round(&mut self, value: Option<u8>) {
        if self.current.round == value {
            return;
        }
        let mut next = self.current.clone();
        next.round = value;
        self.change(
            next,
            value.map_or("恢复自动轮次".into(), |n| format!("锁定第{n}轮")),
            false,
            false,
        );
        self.revision += 1;
        self.live = None;
    }
}
