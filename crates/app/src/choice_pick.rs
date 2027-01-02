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
        changed <= 1
            && revision == self.revision
            && at
                .checked_duration_since(self.pressed)
                .is_some_and(|age| age < Duration::from_secs(2))
            && self.signal == signal.map(|(level, dead, _)| (level, dead))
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
    Unread,
    Empty,
    Candidate(Vec<i64>),
    Stable(Vec<Choice>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Transform {
    One(&'static str),
    All,
    Random,
}
pub(super) fn transform(a: &core_model::Asset) -> Option<Transform> {
    use Transform::*;
    let summary = a
        .summary
        .split_once('·')
        .map_or(a.summary.as_str(), |(_, s)| s);
    let name = a.name.trim().to_lowercase().replace(['：', ':'], "");
    if matches!(name.as_str(), "潘朵拉的盒子" | "潘多拉的盒子" | "pandora's box") {
        return Some(All);
    }
    // Keep the effect and its target together. A separate mention of an
    // augment must not turn a random currency reward into a tier change.
    for field in [&a.description[..], summary, &a.name] {
        let lower = field.to_lowercase();
        for text in lower.split(['，', ',', '。', '.', ';', '；', '\n']) {
            let has_augment = |s: &str| {
                s.contains("强化符文")
                    || s.trim_end().ends_with("强化")
                    || s.split(|c: char| !c.is_alphabetic())
                        .any(|word| matches!(word, "augment" | "augments"))
            };
            if !has_augment(text) {
                continue;
            }
            if text.contains("所有强化符文变为") || text.contains("pandora") {
                return Some(All);
            }
            if text.contains("金→彩") {
                return Some(One("prismatic"));
            }
            if text.contains("银→金") {
                return Some(One("gold"));
            }
            if text.contains("高一阶的随机强化符文") {
                return match a.rarity.as_deref() {
                    Some("silver") => Some(One("gold")),
                    Some("gold") => Some(One("prismatic")),
                    _ => fallback(a.id).or(Some(Random)),
                };
            }
            for (zh, en, effect) in [
                ("混沌", "chaos", Random),
                ("棱彩", "prismatic", One("prismatic")),
                ("黄金", "gold", One("gold")),
                ("白银", "silver", One("silver")),
            ] {
                let granted = text.match_indices(zh).any(|(i, _)| {
                    let mut before = text[..i].trim_end();
                    while let Some(rest) = ["的", "随机", "1个", "一个", "一枚", "一张", "个"]
                        .iter()
                        .find_map(|suffix| before.strip_suffix(suffix))
                    {
                        before = rest.trim_end();
                    }
                    let noun = text[i + zh.len()..]
                        .trim_start_matches('阶')
                        .trim_start_matches('的');
                    let action = [
                        "随机获得", "获得", "质变为", "质变", "升级为", "变为", "替换为", "转化为", "换成",
                    ]
                    .iter()
                    .any(|verb| before.ends_with(verb));
                    action && noun
                        .strip_prefix("强化符文")
                        .or_else(|| noun.strip_prefix("强化"))
                        .is_some_and(|tail| tail.trim().is_empty())
                });
                let english = text.match_indices(en).any(|(i, _)| {
                    let before = &text[..i];
                    let after = &text[i + en.len()..];
                    if before.ends_with("augment to ") && after.trim().is_empty() {
                        return before.contains("upgrade ") || before.contains("transmute ");
                    }
                    (before.ends_with("random ") || before.ends_with("transmute ")
                        || before.ends_with("upgrade to ") || before.ends_with("augment to "))
                        && [" augment", " tier augment", "-tier augment"].iter().any(|noun| {
                            after.strip_prefix(noun).is_some_and(|tail| {
                                !tail.trim_start_matches('s').starts_with(char::is_alphabetic)
                            })
                        })
                });
                if granted || english || text.trim_end().ends_with(&format!("强化符文升级为{zh}阶")) {
                    return Some(effect);
                }
            }
        }
    }
    match name.as_str() {
        "质变黄金阶" | "transmute gold" => Some(One("gold")),
        "质变棱彩阶" | "棱彩盒" | "transmute prismatic" => Some(One("prismatic")),
        "质变混沌" | "transmute chaos" => Some(Random),
        _ => fallback(a.id),
    }
}
fn fallback(id: i64) -> Option<Transform> {
    use Transform::*;
    match id {
        1237 => Some(One("gold")),
        1238 => Some(One("prismatic")),
        12317 => Some(All),
        1243 => Some(Random),
        _ => None,
    }
}
pub(crate) fn kind(d: &MetaSnapshot, id: i64) -> Option<Transform> {
    d.assets
        .iter()
        .find(|a| a.id == id && a.icon.starts_with("augment/"))
        .and_then(transform)
        .or_else(|| fallback(id))
}
pub(super) struct Mark {
    window: Window,
    offer_epoch: u64,
    pub(super) id: i64,
    row: Vec<i64>,
    rounds: rounds::Rounds,
    previous: Option<Window>,
    empty: bool,
}
fn tier(d: &MetaSnapshot, id: i64) -> Option<&str> {
    d.assets
        .iter()
        .find(|a| a.id == id && a.icon.starts_with("augment/"))?
        .rarity
        .as_deref()
}
fn upgrade(d: &MetaSnapshot, source: i64, ids: &[i64]) -> bool {
    let t = match kind(d, source) {
        Some(Transform::One(t)) => t,
        Some(Transform::All) => "prismatic",
        _ => return false,
    };
    !ids.is_empty() && ids.iter().all(|&id| id != source && tier(d, id) == Some(t))
}

pub(super) fn transformed(d: &MetaSnapshot, old: &[i64], next: &[i64]) -> bool {
    if old.is_empty() || old.len() != next.len() {
        return false;
    }
    let i = old.len() - 1;
    if kind(d, old[i]) == Some(Transform::All) {
        return upgrade(d, old[i], next) && next.iter().all(|x| !old.contains(x));
    }
    old[..i] == next[..i] && upgrade(d, old[i], &next[i..])
}

impl Mark {
    fn follow_offer(&mut self, w: Window, revision: u64, ids: &[i64]) -> bool {
        if self.window != w || self.offer_epoch != revision || !ids.contains(&self.id)
            || ids.len() != self.row.len()
            || ids.iter().zip(&self.row).filter(|(a, b)| a != b).count() > 1
        {
            return false;
        }
        self.row.copy_from_slice(ids);
        self.empty = false;
        true
    }
}

impl Session {
    pub(in super::super) fn click_hint(&mut self, d: &MetaSnapshot, id: i64, shown: &[i64]) {
        let Some((_, w, row)) = self.live.clone().filter(|(at, w, row)| {
            self.window == Some(*w)
                && at.elapsed() < overlay_ocr::CHOICE_TTL
                && id > 0
                && row == shown && row.contains(&id)
        }) else {
            return;
        };
        if resolve(d, &id.to_string()) != Some(id) {
            return;
        }
        self.clicks.pending = None;
        self.rollback = None;
        if self.mark.as_mut().is_some_and(|m| !m.follow_offer(w, self.revision, &row)) {
            self.mark = None;
        }
        if self.current.held.contains(&id) && !self.mark.as_ref().is_some_and(|m| m.id == id) {
            return;
        }
        if let Some(m) = self.mark.take() {
            if let Some(c) = self.history.pop() {
                if let Some(book) = &self.book {
                    book.correct(&self.current.held, &c.before.held)
                }
                if self.current.mage != c.before.mage {
                    self.inventory.revoke();
                }
                self.rollback_track(c.event_start);
                self.current = c.before;
                self.auto = m.rounds;
                self.provisional = m.previous;
            }
            if m.id == id {
                return;
            }
        }
        let mark = Mark {
            offer_epoch: self.revision,
            window: w,
            id,
            row,
            rounds: self.auto.clone(),
            previous: self.provisional,
            empty: false,
        };
        let mut held = self.current.held.clone();
        if held.last().is_some_and(|&src| {
            matches!(kind(d, src), Some(Transform::One(_))) && upgrade(d, src, &[id])
        }) {
            held.pop();
        }
        held.push(id);
        if self.apply_from(d, held, false, true) {
            self.mark = Some(mark);
            self.provisional = Some(w);
            self.history.last_mut().unwrap().hint = Some("选卡".into());
        }
    }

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
            .is_some_and(|p| now.saturating_duration_since(p.at) < overlay_ocr::CHOICE_TTL)
        {
            return;
        }
        self.clicks.pending = None;
        if self.mark.is_none()
            && let Some((at, w, ids)) = &self.live
            && self.window == Some(*w)
            && now
                .checked_duration_since(*at)
                .is_some_and(|age| age < overlay_ocr::CHOICE_TTL)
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
            self.window == Some(*w) && self.revision == *r && t.elapsed() < overlay_ocr::CHOICE_TTL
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
            // The title detector can lose the text during the closing animation.
            // This is neither confirmation nor a different offer.
            Evidence::Unread => {
                self.clicks.cards.clear();
                self.clicks.pending = self.clicks.pending.take().filter(|p| {
                    p.revision == r && p.at.elapsed() < overlay_ocr::CHOICE_TTL
                });
                return;
            }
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
        if let Some(m) = &mut self.mark {
            let end = match frame {
                Evidence::Empty => std::mem::replace(&mut m.empty, true),
                Evidence::Stable(_) => {
                    let ids = cards.iter().map(|c| c.id).collect::<Vec<_>>();
                    !m.follow_offer(w, r, &ids)
                }
                _ => false,
            };
            if end {
                self.mark = None;
            }
        }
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
            self.rollback_track(change.event_start);
            self.current = change.before;
            self.provisional = saved.previous;
            self.auto = saved.rounds;
        }
        if let Some(mut p) = self
            .clicks
            .pending
            .take()
            .filter(|p| p.revision == r && p.at.elapsed() < overlay_ocr::CHOICE_TTL)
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
                        || (at > p.at
                            && kind(d, p.id) != Some(Transform::All)
                            && upgrade(d, p.id, ids))
                }
                Evidence::Stable(row) => {
                    let ids = row.iter().map(|c| c.id).collect::<Vec<_>>();
                    if at > p.at && upgrade(d, p.id, &ids) && kind(d, p.id) != Some(Transform::All)
                    {
                        accept = true;
                        false
                    } else {
                        !p.empty && p.row == ids
                    }
                }
                Evidence::Invalid | Evidence::Unread => false,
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
            && matches!(kind(d, source), Some(Transform::One(_)))
            && upgrade(d, source, &[id])
        {
            next.pop();
        }
        next.push(id);
        if self.apply_from(d, next, false, true) {
            self.rollback = Some(backup);
            self.provisional = Some(w);

            self.history.last_mut().unwrap().hint = Some("选卡".into());
        }
    }
}

#[cfg(windows)]
impl Work {
    pub(in super::super) fn watch_clicks(&self, hints: mpsc::Receiver<(i64, Vec<i64>)>) {
        let screen = Screen::new();
        while self.valid() {
            {
                let mut s = self.session.lock().unwrap();
                while let Ok((id, row)) = hints.try_recv() {
                    if s.window.is_some() && s.window == foreground(&screen) {
                        s.click_hint(&self.dict, id, &row);
                    }
                }
                let win = s.window.filter(|_| {
                    self.context.compatible && (s.clicks.watching || s.clicks.pending.is_some())
                });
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
            "focus",
            "expired-identical",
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
            if !matches!(case, "focus" | "expired-identical") {
                ids[0] = 11;
            }
            match case {
                "focus" => {
                    assert!(s.rollback.is_some() && s.provisional.is_some());
                    s.transition(None);
                    assert!(s.rollback.is_none() && s.provisional.is_none());
                    s.transition(Some(WIN));
                }
                "confirmed" => {
                    s.rollback = None;
                }
                "later" | "expired-identical" => s.rollback.as_mut().unwrap().pressed -= Duration::from_secs(3),
                "next" => pulse(&mut s, 60., 7, true),
                "new-row" => ids[1] = 6,
                "manual" => assert!(s.apply(&d, vec![5], true)),
                _ => {}
            }
            frame(&mut s, &d, &ids);
            if matches!(case, "focus" | "expired-identical") {
                assert_eq!(s.history.len(), 1);
            }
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
