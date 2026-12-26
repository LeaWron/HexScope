//! Conservative title matching. Coordinates are fractions of the full client area.
use overlay_ocr::screen::OcrLine;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Choice {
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

fn key(s: &str) -> String {
    s.chars()
        .map(|c| {
            if ('！'..='～').contains(&c) {
                char::from_u32(c as u32 - 0xfee0).unwrap()
            } else {
                c
            }
        })
        .filter(|c| {
            !c.is_whitespace() && !"，。、「」『』【】《》…·—–‘’“”!?.,:;()[]-'\"".contains(*c)
        })
        .map(|c| c.to_ascii_lowercase())
        .collect()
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

    // Only horizontal distance limits scale. Boxes remain in client coordinates.
    pub(crate) fn detect_scaled(&self, lines: &[OcrLine], scale: f32) -> Option<Vec<Choice>> {
        if !(scale > 0. && scale <= 1.) {
            return None;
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
                return None;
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
                && !l.text.trim().is_empty()
            {
                parts.push((b, key(&l.text)));
            }
        }
        parts.sort_by(|a, b| a.0.cy().total_cmp(&b.0.cy()));
        let mut hits = Vec::new();
        while let Some((first, _)) = parts.first() {
            let top = first.cy();
            let n = parts.partition_point(|(b, _)| b.cy() - top <= 0.012);
            let mut row = parts.drain(..n).collect::<Vec<_>>();
            row.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
            let mut iter = row.into_iter().peekable();
            let mut unknown = false;
            let before = hits.len();
            while let Some((mut b, mut s)) = iter.next() {
                // Match only the maximal contiguous run, never a prefix of a description.
                while let Some((next, _)) = iter.peek() {
                    let gap = next.x - b.x - b.width;
                    if gap > 0.010 * scale {
                        break;
                    }
                    if gap < -0.003 * scale || (next.cy() - b.cy()).abs() > 0.008 {
                        unknown = true;
                        break;
                    }
                    let (r, t) = iter.next()?;
                    s.push_str(&t);
                    b.width = r.x + r.width - b.x;
                    let bottom = (b.y + b.height).max(r.y + r.height);
                    b.y = b.y.min(r.y);
                    b.height = bottom - b.y;
                }
                if let Some(id) = self.names.get(&s) {
                    b.id = (*id)?;
                    if s.chars().count() < 2 || !(0.009..=0.22).contains(&(b.width / scale)) {
                        return None;
                    }
                    hits.push(b);
                } else {
                    unknown = true;
                }
            }
            if (unknown || before > 0) && hits.len() > before {
                return None;
            }
        }
        if !matches!(hits.len(), 3 | 4) {
            return None;
        }
        hits.sort_by(|a, b| a.x.total_cmp(&b.x));
        let a = hits[0];
        let z = *hits.last()?;
        let pitch = (z.cx() - a.cx()) / (hits.len() - 1) as f32;
        if !(0.115..=0.26).contains(&(pitch / scale))
            || ((z.cx() + a.cx()) / 2. - 0.5).abs() > pitch * 0.18
        {
            return None;
        }
        let mut seen = HashSet::new();
        for (i, b) in hits.iter().enumerate() {
            if !seen.insert(b.id)
                || (b.cy() - a.cy()).abs() > 0.012
                || !(0.66..=1.5).contains(&(b.height / a.height))
                || b.width > pitch * 0.90
                || (b.cx() - a.cx() - pitch * i as f32).abs() > pitch * 0.13
            {
                return None;
            }
        }
        Some(hits)
    }
}

const CONFIRM_GAP: Duration = Duration::from_millis(1500);
const TTL: Duration = Duration::from_millis(900);
#[derive(Default)]
pub(crate) struct Tracker {
    last: Option<(Duration, Vec<Choice>)>,
    confirmed: bool,
    scale: f32,
}
impl Tracker {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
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
        self.update_scaled(now, frame, 1.)
    }
    pub(crate) fn update_scaled(
        &mut self,
        now: Duration,
        frame: Option<Vec<Choice>>,
        scale: f32,
    ) -> Option<&[Choice]> {
        let Some(v) = frame else {
            self.reset();
            return None;
        };
        if self.last.as_ref().is_some_and(|(at, _)| now < *at) {
            self.reset();
            return None;
        }
        self.confirmed = self.last.as_ref().is_some_and(|(at, prev)| {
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
                    t.update_scaled(Duration::from_millis(i as u64 * 300), Some(frame), scale)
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
    fn conflicts() {
        for extra in [(2, "红 叶!"), (9, "金光")] {
            assert!(
                Matcher::new(DATA.into_iter().chain([extra]))
                    .detect(&row(3, 0.2))
                    .is_none()
            );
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
        assert!(t.update(ms(310), None).is_none());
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
        assert!(t.visible(ms(1890)).is_none());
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
        assert!(t.visible(ms(1900)).is_none());
        assert!(t.update(ms(2000), f()).is_some());
        assert!(t.update(ms(3500), f()).is_none());
        assert!(t.update(ms(3400), f()).is_none());
        assert!(t.update(ms(3600), f()).is_none());
    }
}
