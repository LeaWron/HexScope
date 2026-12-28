use super::*;

#[derive(Default)]
pub(super) struct Clicks {
    cards: Vec<Choice>,
    watching: bool,
    down: Option<bool>,
    pending: Option<Press>,
}
pub(super) struct Rollback {
    pressed: Instant,
    revision: u64,
    signal: Option<(u8, bool)>,
    row: Vec<i64>,
    history: usize,
    rounds: rounds::Rounds,
    previous: Option<Window>,
    window: Window,
}
impl Rollback {
    fn returned(
        &self,
        cards: &[Choice],
        at: Instant,
        revision: u64,
        signal: Option<(u8, bool, bool)>,
    ) -> bool {
        if self.row.len() != cards.len() {
            return false;
        }
        let changed = self
            .row
            .iter()
            .zip(cards)
            .filter(|(id, c)| **id != c.id)
            .count();
        // An identical row still offers the supposedly held card. A one-slot
        // reroll is weaker evidence: restrict it to the same uninterrupted
        // offer interval as Rounds::estimate, with no live phase change.
        changed == 0
            || (changed == 1
                && revision == self.revision
                && at
                    .checked_duration_since(self.pressed)
                    .is_some_and(|age| age < Duration::from_secs(2))
                && self.signal == signal.map(|(level, dead, _)| (level, dead)))
    }
}
struct Press {
    signal: Option<(u8, bool)>,
    row: Vec<i64>,
    id: i64,
    at: Instant,
    revision: u64,
    empty: bool,
}

#[derive(Default, Clone)]
pub(in super::super) enum Evidence {
    #[default]
    Invalid,
    Empty,
    Candidate(Vec<i64>),
    Stable(Vec<Choice>),
}

fn target(id: i64) -> Option<&'static str> {
    match id {
        1237 => Some("gold"),
        1238 | 12317 => Some("prismatic"),
        _ => None,
    }
}
fn tier(d: &MetaSnapshot, id: i64) -> Option<&str> {
    d.assets
        .iter()
        .find(|a| a.id == id && a.icon.starts_with("augment/"))?
        .rarity
        .as_deref()
}
fn upgrade(d: &MetaSnapshot, source: i64, ids: &[i64]) -> bool {
    target(source).is_some_and(|t| {
        !ids.is_empty() && ids.iter().all(|&id| id != source && tier(d, id) == Some(t))
    })
}

pub(super) fn transformed(d: &MetaSnapshot, old: &[i64], next: &[i64]) -> bool {
    if old.is_empty() || old.len() != next.len() {
        return false;
    }
    let i = old.len() - 1;
    if old[i] == 12317 {
        return upgrade(d, 12317, next) && next.iter().all(|x| !old.contains(x));
    }
    old[..i] == next[..i] && upgrade(d, old[i], &next[i..])
}

impl Session {
    pub(super) fn input(&mut self, input: Option<(bool, f32, f32)>, now: Instant) {
        let Some((down, x, y)) = input else {
            self.clicks = Clicks::default();
            return;
        };
        if self.clicks.down.replace(down) != Some(false) || !down {
            return;
        }
        // Movement can begin before the next OCR frame. A later edge must
        // not steal the first card while its disappearance is in flight.
        if self
            .clicks
            .pending
            .as_ref()
            .is_some_and(|p| now.saturating_duration_since(p.at) < Duration::from_millis(1500))
        {
            return;
        }
        self.clicks.pending = None;
        if let Some((at, w, ids)) = &self.live
            && !self.paused
            && self.window == Some(*w)
            && !self.shop_open(*w)
            && now
                .checked_duration_since(*at)
                .is_some_and(|age| age < Duration::from_millis(640))
            && ids
                .iter()
                .copied()
                .eq(self.clicks.cards.iter().map(|c| c.id))
            && let Some(id) = hit(&self.clicks.cards, x, y)
        {
            self.clicks.pending = Some(Press {
                signal: self
                    .inventory
                    .signal(*w)
                    .map(|(level, dead, _)| (level, dead)),
                row: ids.clone(),
                id,
                at: now,
                revision: self.revision,
                empty: false,
            });
        }
    }

    pub(in super::super) fn evidence(
        &mut self,
        d: &MetaSnapshot,
        sample: Option<(Instant, Window, u64)>,
        frame: &Evidence,
    ) {
        let Some((at, w, r)) = sample.filter(|(t, w, r)| {
            self.window == Some(*w)
                && !self.paused
                && !self.shop_open(*w)
                && self.revision == *r
                && t.elapsed() < Duration::from_millis(640)
        }) else {
            self.clicks = Clicks::default();
            return;
        };
        // Pre-arm on the first detection, before the second frame confirms it.
        // Only an up state observed in this foreground epoch arms a press.
        #[cfg(all(windows, not(test)))]
        if !self.clicks.watching && matches!(frame, Evidence::Candidate(_)) {
            self.clicks.down = overlay_ocr::screen::choice_button(w).map(|input| input.0);
        }
        self.clicks.watching = matches!(frame, Evidence::Candidate(_) | Evidence::Stable(_));
        let cards = match frame {
            Evidence::Invalid => {
                self.clicks = Clicks::default();
                return;
            }
            Evidence::Stable(cards) if self.live.is_some() => cards.clone(),
            Evidence::Stable(_) => {
                self.clicks = Clicks::default();
                return;
            }
            _ => vec![],
        };
        if !cards.is_empty()
            && let Some(saved) = self.rollback.take()
            && saved.window == w
            && self.history.len() == saved.history
            && self.provisional == Some(w)
            && saved.returned(&cards, at, r, self.inventory.signal(w))
            && let Some(change) = self.history.pop()
        {
            if let Some(book) = &self.book {
                book.correct(&self.current.held, &change.before.held);
            }
            if self.current.mage != change.before.mage {
                self.inventory.revoke();
            }
            self.current = change.before;
            self.provisional = saved.previous;
            self.auto = saved.rounds;
        }
        if let Some(mut p) = self
            .clicks
            .pending
            .take()
            .filter(|p| p.revision == r && p.at.elapsed() < Duration::from_millis(1500))
        {
            let mut accept = false;
            let keep = match frame {
                Evidence::Empty if at > p.at => {
                    accept = p.empty;
                    p.empty = true;
                    !accept
                }
                Evidence::Empty => true,
                Evidence::Candidate(ids) => {
                    (!p.empty && ids == &p.row)
                        || (at > p.at && p.id != 12317 && upgrade(d, p.id, ids))
                }
                Evidence::Stable(row) => {
                    let ids = row.iter().map(|c| c.id).collect::<Vec<_>>();
                    if at > p.at && upgrade(d, p.id, &ids) && p.id != 12317 {
                        accept = true;
                        false
                    } else {
                        !p.empty && p.row == ids
                    }
                }
                Evidence::Invalid => false,
            };
            if accept {
                self.record_click(d, w, p)
            } else if keep {
                self.clicks.pending = Some(p)
            }
        }
        self.clicks.cards = cards;
    }

    fn record_click(&mut self, d: &MetaSnapshot, w: Window, press: Press) {
        let id = press.id;
        let backup = Rollback {
            pressed: press.at,
            revision: press.revision,
            signal: press.signal,
            row: press.row,
            history: self.history.len() + 1,
            rounds: self.auto.clone(),
            previous: self.provisional,
            window: w,
        };
        let mut next = self.current.held.clone();
        if let Some(&source) = next.last()
            && matches!(source, 1237 | 1238)
            && upgrade(d, source, &[id])
        {
            next.pop();
        }
        next.push(id);
        if self.apply_from(d, next, false, true) {
            self.rollback = Some(backup);
            self.provisional = Some(w);
            self.board.offer = None;

            self.history.last_mut().unwrap().hint = Some("选卡".into());
        }
    }

    pub(super) fn board_expected(&self, w: Window) -> Vec<i64> {
        let held = &self.current.held;
        // A Tab-confirmed transform can itself be replaced before the next
        // observation. Keep checking the row and the other retained slots.
        if (held.len() == 1
            && (self.provisional == Some(w) || matches!(held[0], 1237 | 1238 | 1243 | 12317)))
            || held.last() == Some(&12317)
        {
            return vec![];
        }
        held.clone()
    }
}

#[cfg(windows)]
impl Work {
    pub(in super::super) fn watch_clicks(&self) {
        while self.valid() {
            {
                let mut s = self.session.lock().unwrap();
                let win = s
                    .window
                    .filter(|_| s.clicks.watching || s.clicks.pending.is_some());
                if let Some(w) = win {
                    s.input(overlay_ocr::screen::choice_button(w), Instant::now());
                } else {
                    s.clicks.down = None
                }
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WIN: Window = (1, 1920, 1080);
    fn pulse(s: &mut Session, seconds: f64, level: u8, dead: bool) {
        s.inventory.finish(
            1,
            Instant::now(),
            Ok(league_bridge::inventory::Snapshot {
                level: Some(level),
                dead: Some(dead),
                seconds,
                skills: Default::default(),
                ids: vec![],
            }),
        );
    }
    fn frame(s: &mut Session, d: &MetaSnapshot, ids: &[i64]) {
        let now = Instant::now();
        let frame = if ids.is_empty() {
            Evidence::Empty
        } else {
            Evidence::Stable(
                ids.iter()
                    .enumerate()
                    .map(|(i, &id)| Choice {
                        id,
                        x: 0.25 + i as f32 * 0.2,
                        y: 0.43,
                        width: 0.1,
                        height: 0.04,
                    })
                    .collect(),
            )
        };
        s.live = (!ids.is_empty()).then(|| (now, WIN, ids.to_vec()));
        s.evidence(d, Some((now, WIN, s.revision)), &frame);
        s.remember();
    }
    fn select(s: &mut Session, d: &MetaSnapshot) {
        s.input(Some((false, 0.3, 0.45)), Instant::now());
        s.input(Some((true, 0.3, 0.45)), Instant::now());
        frame(s, d, &[]);
        frame(s, d, &[]);
    }
    #[test]
    fn two_empty_reroll_retracts_only_unconfirmed_same_offer() {
        let mut d = meta_data::dictionary();
        let asset = d.assets[0].clone();
        d.assets = [10, 11, 3, 4, 5, 6]
            .into_iter()
            .map(|id| core_model::Asset {
                id,
                name: format!("卡{id}"),
                icon: "augment/card".into(),
                ..asset.clone()
            })
            .collect();
        for case in [
            "reroll",
            "four",
            "confirmed",
            "later",
            "next",
            "new-row",
            "manual",
        ] {
            let mut s = Session::default();
            s.transition(Some(WIN));
            pulse(&mut s, 1., 3, false);
            pulse(&mut s, 3., 3, false);
            s.book = rates::Rates::default().bind("test", "16.24", 2400, 157, 12);
            let mut ids = vec![10, 3, 4];
            if case == "four" {
                ids.push(5);
            }
            frame(&mut s, &d, &ids);
            select(&mut s, &d);
            assert_eq!(s.current.held, [10]);
            assert!(s.book.as_ref().unwrap().label(10).is_some());
            ids[0] = 11;
            match case {
                "confirmed" => {
                    s.board.enabled = true;
                    s.board.bound = Some(WIN);
                    s.slots(&d, [Some(10), None, None, None]);
                }
                "later" => s.rollback.as_mut().unwrap().pressed -= Duration::from_secs(3),
                "next" => pulse(&mut s, 60., 7, true),
                "new-row" => ids[1] = 6,
                "manual" => assert!(s.apply(&d, vec![5], true)),
                _ => {}
            }
            frame(&mut s, &d, &ids);
            println!(
                "{case}: held={:?} round={:?} sample={:?}",
                s.current.held,
                s.estimate(WIN, &ids),
                s.book.as_ref().unwrap().label(10)
            );
            if matches!(case, "reroll" | "four") {
                assert!(s.current.held.is_empty() && s.history.is_empty());
                assert_eq!(s.estimate(WIN, &ids), Some(1));
                for id in [10, 3, 4, 5] {
                    assert!(s.book.as_ref().unwrap().label(id).is_none());
                }
                select(&mut s, &d);
                assert_eq!(s.current.held, [11]);
                let book = s.book.as_ref().unwrap();
                assert_eq!(book.label(10).as_deref(), Some("我选 0.0% (0/1)"));
                assert_eq!(book.label(11).as_deref(), Some("我选 100.0% (1/1)"));
                assert_eq!(book.label(3).as_deref(), Some("我选 0.0% (0/1)"));
            } else if case == "manual" {
                assert_eq!(s.current.held, [5]);
                assert!(s.book.as_ref().unwrap().label(10).is_none());
            } else {
                assert_eq!(s.current.held, [10]);
                assert!(s.book.as_ref().unwrap().label(10).is_some());
                if case == "next" {
                    assert_eq!(s.estimate(WIN, &ids), Some(2));
                }
            }
        }
    }
}
