//! Conservative title matching. Coordinates are fractions of the full client area.
use overlay_ocr::screen::OcrLine;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Choice {
    // Zero reserves a located but unread slot, never a selectable ID.
    pub id: i64,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl Choice {
    fn cx(self) -> f32 {
        self.x + self.width / 2.
    }
    fn cy(self) -> f32 {
        self.y + self.height / 2.
    }
}

use overlay_ocr::screen::title_key as key;

// The localized client catalog includes other modes (e.g. Typhoon has
// multiple IDs). Prefer only a unique ID from the same patch's mode list.
// Keep dictionary-only names, so one unranked card does not hide its peers.
pub(crate) fn mode_filter<'a>(
    entries: impl IntoIterator<Item = (i64, &'a str)>,
) -> impl Fn(i64, &str) -> bool {
    let mut ids = HashMap::new();
    for (id, title) in entries {
        let slot = ids.entry(key(title)).or_insert(Some(id));
        if *slot != Some(id) {
            *slot = None;
        }
    }
    move |id, title| ids.get(&key(title)).is_none_or(|v| *v == Some(id))
}

pub(crate) enum Rejection {
    Layout,
    UnknownTitle,
}

pub(crate) struct Matcher {
    names: HashMap<String, Option<i64>>,
}
impl Matcher {
    pub(crate) fn new<'a>(entries: impl IntoIterator<Item = (i64, &'a str)>) -> Self {
        let mut names = HashMap::new();
        let mut ids = HashMap::new();
        let mut conflicts = HashSet::new();
        for (id, name) in entries {
            let k = key(name);
            if k.is_empty() || id <= 0 {
                continue;
            }
            if ids.insert(id, k.clone()).is_some_and(|old| old != k) {
                conflicts.insert(id);
            }
            let slot = names.entry(k).or_insert(Some(id));
            if *slot != Some(id) {
                *slot = None;
            }
        }
        for v in names.values_mut() {
            if v.is_some_and(|id| conflicts.contains(&id)) {
                *v = None;
            }
        }
        Self { names }
    }

    /// Single image, no temporal confirmation. Never retain OCR strings.
    #[cfg(test)]
    pub(crate) fn detect(&self, lines: &[OcrLine]) -> Option<Vec<Choice>> {
        self.detect_scaled(lines, 1.)
    }

    #[cfg(test)]
    pub(crate) fn detect_scaled(&self, lines: &[OcrLine], scale: f32) -> Option<Vec<Choice>> {
        self.classify(lines, scale).ok()
    }

    pub(crate) fn classify(&self, lines: &[OcrLine], scale: f32) -> Result<Vec<Choice>, Rejection> {
        use Rejection::*;
        if !(scale > 0. && scale.is_finite()) {
            return Err(Layout);
        }
        let mut parts = Vec::new();
        for l in lines {
            if !(l.x >= 0.
                && l.y >= 0.
                && l.width > 0.
                && l.height > 0.
                && l.x + l.width <= 1.
                && l.y + l.height <= 1.)
            {
                return Err(Layout);
            }
            let b = Choice {
                id: 0,
                x: l.x,
                y: l.y,
                width: l.width,
                height: l.height,
            };
            // Synthetic layout bounds, allowing narrower horizontal spans on wide displays.
            if (0.25..=0.70).contains(&b.cy())
                && (0.06..=0.94).contains(&b.cx())
                && (0.012..=0.065).contains(&b.height)
            {
                parts.push((b, key(&l.text)));
            }
        }
        parts.sort_by(|a, b| a.0.cy().total_cmp(&b.0.cy()));
        let mut candidate = None;
        let mut missing = false;
        while let Some((first, _)) = parts.first() {
            let top = first.cy();
            let n = parts.partition_point(|(b, _)| b.cy() - top <= 0.012);
            let mut row = parts.drain(..n).collect::<Vec<_>>();
            row.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
            let mut iter = row.into_iter().peekable();
            let mut hits = Vec::new();
            let mut seen = HashSet::new();
            let mut invalid = false;
            let mut gaps = 0;
            while let Some((mut b, mut s)) = iter.next() {
                // Match only the maximal contiguous run, never a prefix of a description.
                while let Some((next, _)) = iter.peek() {
                    let gap = next.x - b.x - b.width;
                    if gap > 0.010 * scale {
                        break;
                    }
                    if gap < -0.003 * scale || (next.cy() - b.cy()).abs() > 0.008 {
                        invalid = true;
                        break;
                    }
                    let (r, t) = iter.next().ok_or(Layout)?;
                    s.push_str(&t);
                    b.width = r.x + r.width - b.x;
                    let bottom = (b.y + b.height).max(r.y + r.height);
                    b.y = b.y.min(r.y);
                    b.height = bottom - b.y;
                }
                // Empty boxes are explicit gaps from the title detector. Do not
                // promote arbitrary nonmatching text to the same kind of evidence.
                match self.names.get(&s)
                    .or_else(|| s.strip_suffix('!').and_then(|bare| self.names.get(bare)))
                {
                    Some(&Some(id)) => {
                        if !seen.insert(id) {
                            return Err(Layout);
                        }
                        b.id = id;
                    }
                    Some(None) => gaps += 1,
                    None if s.is_empty() => gaps += 1,
                    None => {}
                }
                invalid |= (!s.is_empty() && s.chars().count() < 2)
                    || !(0.009..=0.22).contains(&(b.width / scale));
                hits.push(b);
            }
            if seen.is_empty() {
                missing |= !invalid && valid_row(&mut hits, scale);
                continue;
            }
            if invalid || candidate.is_some() || !valid_row(&mut hits, scale) {
                return Err(Layout);
            }
            candidate = Some(if seen.len() >= 2 && hits.len() == seen.len() + gaps {
                Ok(hits)
            } else {
                Err(UnknownTitle)
            });
        }
        candidate.unwrap_or(Err(if missing { UnknownTitle } else { Layout }))
    }
}

fn valid_row(hits: &mut [Choice], scale: f32) -> bool {
    if !matches!(hits.len(), 3 | 4) {
        return false;
    }
    hits.sort_by(|a, b| a.x.total_cmp(&b.x));
    let a = hits[0];
    let z = hits[hits.len() - 1];
    let pitch = (z.cx() - a.cx()) / (hits.len() - 1) as f32;
    if !(0.115..=0.26).contains(&(pitch / scale))
        || ((z.cx() + a.cx()) / 2. - 0.5).abs() > pitch * 0.18
    {
        return false;
    }
    for (i, b) in hits.iter().enumerate() {
        if (b.cy() - a.cy()).abs() > 0.012
            || !(0.66..=1.5).contains(&(b.height / a.height))
            || b.width > pitch * 0.90
            || (b.cx() - a.cx() - pitch * i as f32).abs() > pitch * 0.13
        {
            return false;
        }
    }
    true
}

const CONFIRM_GAP: Duration = Duration::from_millis(2500);
const TTL: Duration = overlay_ocr::CHOICE_TTL;
#[derive(Default)]
pub(crate) struct Tracker {
    last: Option<(Duration, Vec<Choice>)>,
    confirmed: bool,
    missed: bool,
    scale: f32,
}
impl Tracker {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
    pub(crate) fn miss(&mut self, now: Duration) -> Option<&[Choice]> {
        self.update_scaled(now, None, self.scale, false)
    }
    /// Call on timer ticks too. None means clear immediately.
    pub(crate) fn visible(&mut self, now: Duration) -> Option<&[Choice]> {
        let (at, _) = self.last.as_ref()?;
        if now.checked_sub(*at).is_none_or(|d| d >= CONFIRM_GAP) {
            self.reset();
        }
        if self.last.as_ref().is_some_and(|(at, _)| now - *at >= TTL) {
            self.confirmed = false;
        }
        self.last
            .as_ref()
            .filter(|_| self.confirmed)
            .map(|(_, v)| v.as_slice())
    }
    /// Supply one fresh detection per frame, including None on capture failure.
    #[cfg(test)]
    pub(crate) fn update(
        &mut self,
        now: Duration,
        frame: Option<Vec<Choice>>,
    ) -> Option<&[Choice]> {
        self.update_scaled(now, frame, 1., false)
    }
    pub(crate) fn update_scaled(
        &mut self,
        now: Duration,
        frame: Option<Vec<Choice>>,
        scale: f32,
        exact_trio: bool,
    ) -> Option<&[Choice]> {
        // A single obscured frame may retain the last complete row. Never
        // promote it to a fresh observation or extend its timestamp.
        let obscured = self.confirmed && !self.missed && self.scale == scale
            && self.last.as_ref().is_some_and(|(at, old)| {
                now.checked_sub(*at).is_some_and(|d| d < Duration::from_millis(240))
                    && old.iter().all(|c| c.id > 0)
                    && frame.as_ref().is_none_or(|row| {
                        row.len() == old.len() && row.iter().any(|c| c.id == 0)
                            && row.iter().zip(old).all(|(a, b)| {
                                (a.id == 0 || a.id == b.id)
                                    && (a.cx() - b.cx()).abs() <= 0.012 * scale
                                    && (a.cy() - b.cy()).abs() <= 0.010
                            })
                    })
            });
        if obscured {
            self.missed = true;
            return self.visible(now);
        }
        self.missed = false;
        let Some(v) = frame else {
            self.reset();
            return None;
        };
        if self.last.as_ref().is_some_and(|(at, _)| now < *at) {
            self.reset();
            return None;
        }
        let fast = exact_trio && self.last.is_none() && v.len() == 3
            && v.iter().all(|c| c.id > 0)
            && (v[1].cx() - (v[0].cx() + v[2].cx()) / 2.).abs() <= 0.012 * scale
            && v.iter().all(|c| (c.cy() - v[0].cy()).abs() <= 0.010);
        self.confirmed = fast || self.last.as_ref().is_some_and(|(at, prev)| {
            self.scale == scale
                && now > *at
                && now - *at < CONFIRM_GAP
                && prev.len() == v.len()
                && prev.iter().zip(&v).all(|(a, b)| {
                    a.id == b.id
                        && (a.cx() - b.cx()).abs() <= 0.012 * scale
                        && (a.cy() - b.cy()).abs() <= 0.010
                        && (a.width - b.width).abs() <= 0.015 * scale
                        && (a.height - b.height).abs() <= 0.009
                })
        });
        self.scale = scale;
        self.last = Some((now, v));
        self.visible(now)
    }
}

#[test]
fn mode_filter_requires_unambiguous_same_mode_names() {
    let allowed = mode_filter([
        (1087, "台风"),
        (1996, "升级：耀光"),
        (1322, "罪恶快感"),
        (3004, "罪恶快感！"),
        (4, "同名"),
        (5, "同名"),
    ]);
    assert!(allowed(1087, "台风") && !allowed(87, "台风"));
    assert!(allowed(1996, "升级耀光") && !allowed(996, "升级:耀光"));
    assert!(!allowed(4, "同名") && !allowed(5, "同名"));
    assert!(allowed(1316, "刃下生风"));
    assert!(allowed(1322, "罪恶快感") && allowed(3004, "罪恶快感!"));
    assert!(!allowed(1322, "罪恶快感！") && !allowed(3004, "罪恶快感"));
}

#[cfg(test)]
mod tests {
    use super::*;
    const DATA: [(i64, &str); 5] = [
        (9, "红叶"),
        (3, "青云"),
        (7, "白雪"),
        (1, "紫月"),
        (8, "AB星"),
    ];
    fn row(n: usize, p: f32) -> Vec<OcrLine> {
        DATA[..n]
            .iter()
            .enumerate()
            .map(|(i, (_, s))| OcrLine {
                text: s.to_string(),
                x: 0.48 + p * (i as f32 - (n - 1) as f32 / 2.),
                y: 0.44,
                width: 0.04,
                height: 0.03,
            })
            .collect()
    }
    #[test]
    fn centered_band_keeps_client_coordinates() {
        let m = Matcher::new(DATA);
        let scale = 2304. / 4505.;
        for n in [3, 4] {
            let mut lines = row(n, 0.096);
            assert!(m.detect(&lines).is_none());
            let cards = m.detect_scaled(&lines, scale).unwrap();
            assert_eq!(cards[0].x, lines[0].x);
            assert_eq!(cards[0].width, lines[0].width);
            let mut t = Tracker::default();
            for (i, shift) in [0., 0.008, 0.008].into_iter().enumerate() {
                let mut frame = cards.clone();
                for c in &mut frame {
                    c.x += shift;
                }
                assert_eq!(
                    t.update_scaled(Duration::from_millis(i as u64 * 300), Some(frame), scale, false)
                        .is_some(),
                    i == 2
                );
            }
            lines.remove(0);
            assert!(m.detect_scaled(&lines, scale).is_none());
            assert!(m.detect_scaled(&row(n, 0.05), scale).is_none());
            assert!(m.detect_scaled(&row(n, 0.16), scale).is_none());
        }
    }
    #[test]
    fn order_and_width() {
        let m = Matcher::new(DATA);
        for n in [3, 4] {
            for p in [0.13, 0.19, 0.23] {
                let mut r = row(n, p);
                r.reverse();
                let v = m.detect(&r).unwrap();
                assert_eq!(
                    v.iter().map(|b| b.id).collect::<Vec<_>>(),
                    [9, 3, 7, 1][..n]
                );
                assert_eq!(v[0].x, r[n - 1].x);
            }
        }
    }
    #[test]
    fn fragments() {
        let mut r = row(3, 0.2);
        r[1].text = " ａ Ｂ 星！".into();
        r[2].text = "白 雪".into();
        r[0].text = "红".into();
        r[0].width = 0.018;
        let mut c = r[0].clone();
        c.x += 0.022;
        c.text = "叶".into();
        r.push(c);
        let v = Matcher::new(DATA).detect(&r).unwrap();
        assert_eq!(v[1].id, 8);
        assert!((v[0].width - 0.04).abs() < 0.0001);
    }
    #[test]
    fn missing() {
        for n in [3, 4] {
            for (i, p) in (0..n).flat_map(|i| [0.13, 0.18, 0.19, 0.23].map(|p| (i, p))) {
                let mut r = row(n, p);
                r.remove(i);
                assert!(Matcher::new(DATA).detect(&r).is_none());
            }
        }
    }
    #[test]
    fn punctuation_separates_distinct_mode_cards() {
        let lookup = Matcher::new([(1322, "罪恶快感"), (3004, "罪恶快感！"), (2111, "邦！")]);
        let mut r = row(3, 0.2);
        for (line, name) in r.iter_mut().zip(["罪恶快感", "罪恶快感!", "邦！"]) {
            line.text = name.to_string();
        }
        assert_eq!(
            lookup
                .detect(&r)
                .unwrap()
                .iter()
                .map(|c| c.id)
                .collect::<Vec<_>>(),
            [1322, 3004, 2111]
        );
        r[1].text = "罪恶快感".into();
        assert!(lookup.detect(&r).is_none());
        r[1].text = "罪恶快感！".into();
        r[2].text = "邦".into();
        assert!(lookup.detect(&r).is_none());
    }
    #[test]
    fn conflicts() {
        // Whitespace, width and commas still collapse onto one spelling.
        for extra in [(2, "红 叶"), (2, "红 叶，"), (9, "金光")] {
            let cards = Matcher::new(DATA.into_iter().chain([extra]))
                .detect(&row(3, 0.2)).unwrap();
            assert_eq!(cards.iter().map(|c| c.id).collect::<Vec<_>>(), [0, 3, 7]);
            assert!(hit(&cards, cards[0].cx(), cards[0].cy()).is_none());
        }
        for s in ["红", "红夜", "获得红叶", "青云"] {
            let mut r = row(3, 0.2);
            r[0].text = s.into();
            assert!(Matcher::new(DATA).detect(&r).is_none());
        }
    }
    #[test]
    fn geometry() {
        let m = Matcher::new(DATA);
        for x in [f32::NAN, -0.1, 0.39, 0.94] {
            let mut r = row(3, 0.2);
            r[1].x = x;
            assert!(m.detect(&r).is_none());
        }
        let mut r = row(3, 0.2);
        r[0].y += 0.04;
        assert!(m.detect(&r).is_none());
        assert!(m.detect(&row(5, 0.16)).is_none());
        let mut r = row(3, 0.2);
        let mut second = r.clone();
        for l in &mut second {
            l.y += 0.09;
        }
        r.extend(second);
        assert!(m.detect(&r).is_none());
    }
    #[test]
    fn extra_text() {
        let mut r = row(3, 0.2);
        let mut l = r[0].clone();
        l.text = "说明".into();
        l.x += 0.042;
        r.push(l);
        let m = Matcher::new(DATA);
        assert!(m.detect(&r).is_none());
        r[3].y += 0.08;
        assert!(m.detect(&r).is_some());
    }
    #[test]
    fn reroll_still_requires_two_frames_at_fast_cadence() {
        let mut tracker = Tracker::default();
        let matcher = Matcher::new(DATA);
        let mut cards = row(3, 0.2);
        let ms = Duration::from_millis;
        assert!(tracker.update(ms(0), matcher.detect(&cards)).is_none());
        assert_eq!(tracker.update(ms(80), matcher.detect(&cards)).unwrap().len(), 3);
        cards[1].text = "紫月".into();
        assert!(tracker.update(ms(160), matcher.detect(&cards)).is_none());
        assert_eq!(tracker.update(ms(240), matcher.detect(&cards)).unwrap()[1].id, 1);
    }
    #[test]
    fn exact_trio_and_transient_loss() {
        let mut t = Tracker::default();
        let m = Matcher::new(DATA);
        let r = row(3, 0.2);
        let ms = Duration::from_millis;
        assert!(t.update_scaled(ms(0), m.detect(&r), 1., true).is_some());
        assert!(t.miss(ms(80)).is_some());
        assert!(t.update(ms(160), m.detect(&r)).is_some());
        assert!(t.update(ms(240), None).is_some());
        assert!(t.update(ms(320), None).is_none());
    }
    #[test]
    fn refresh() {
        let mut t = Tracker::default();
        let m = Matcher::new(DATA);
        let mut r = row(3, 0.2);
        let ms = Duration::from_millis;
        assert!(t.update(ms(0), m.detect(&r)).is_none());
        r[0].x += 0.003;
        assert!(t.update(ms(100), m.detect(&r)).is_some());
        r[1].text = "紫月".into();
        assert!(t.update(ms(200), m.detect(&r)).is_none());
        assert_eq!(t.update(ms(300), m.detect(&r)).unwrap()[1].id, 1);
        assert!(t.update(ms(310), None).is_some());
        assert!(t.update(ms(390), None).is_none());
        assert!(t.update(ms(400), m.detect(&r)).is_none());
        assert!(t.update(ms(500), m.detect(&r)).is_some());
        t.reset();
        assert!(t.visible(ms(510)).is_none());
    }
    #[test]
    fn expiry_and_motion() {
        let mut t = Tracker::default();
        let m = Matcher::new(DATA);
        let mut r = row(3, 0.2);
        let ms = Duration::from_millis;
        for (at, ok) in [
            (100, false),
            (100, false),
            (200, true),
            (50, false),
            (950, false),
            (990, true),
        ] {
            assert_eq!(t.update(ms(at), m.detect(&r)).is_some(), ok);
        }
        assert!(t.visible(ms(1990)).is_some());
        t.update(ms(2000), m.detect(&r));
        for l in &mut r {
            l.y += 0.02;
        }
        assert!(t.update(ms(2100), m.detect(&r)).is_none());
        assert!(t.update(ms(2200), m.detect(&r)).is_some());
        assert!(t.visible(ms(2100)).is_none());
    }

    #[test]
    fn slow_frames() {
        let mut t = Tracker::default();
        let ms = Duration::from_millis;
        let m = Matcher::new(DATA);
        let f = || m.detect(&row(4, 0.19));
        assert!(t.update(ms(0), f()).is_none());
        assert!(t.visible(ms(920)).is_none());
        assert!(t.update(ms(1000), f()).is_some());
        assert!(t.visible(ms(2999)).is_some());
        assert!(t.visible(ms(3000)).is_none());
        assert!(t.update(ms(3100), f()).is_some());
        assert!(t.update(ms(5600), f()).is_none());
        assert!(t.update(ms(5500), f()).is_none());
        assert!(t.update(ms(5700), f()).is_none());
    }
}

// The row pitch scales with the client band even on ultrawide displays.
// Stay inside the card body, away from the gutters and reroll controls.
pub(crate) fn hit(cards: &[Choice], x: f32, y: f32) -> Option<i64> {
    if !matches!(cards.len(), 3 | 4) || cards.iter().any(|c| c.id == 0) {
        return None;
    }
    let pitch = cards
        .windows(2)
        .map(|p| p[1].cx() - p[0].cx())
        .reduce(f32::min)?;
    cards
        .iter()
        .find(|c| (x - c.cx()).abs() < pitch * 0.40 && (-0.12..0.135).contains(&(y - c.cy())))
        .map(|c| c.id)
}
