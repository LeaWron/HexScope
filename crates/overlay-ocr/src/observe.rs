//! Poll on the recognition worker only, between choice scans.
use crate::screen::Screen;
use std::time::{Duration, Instant};

/// Client-centred x, top-relative y, width and height in 1080p units.
#[derive(Clone, Copy)]
pub struct Rect(pub i32, pub i32, pub i32, pub i32);
/// Tight single-line crops. Calibrate to the current HUD scale.
/// The header must uniquely identify the local player's owned list.
pub struct Layout {
    pub tabs: [Rect; 2],
    pub header: Rect,
    pub slots: [Rect; 4],
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            tabs: [Rect(-495, 155, 95, 32), Rect(-365, 155, 125, 32)],
            header: Rect(-155, 225, 310, 36),
            slots: std::array::from_fn(|i| Rect(-155, 282 + i as i32 * 64, 310, 36)),
        }
    }
}
#[cfg(any(windows, test))]
impl Rect {
    pub(crate) fn pixels(self, w: i32, h: i32) -> Option<[i32; 4]> {
        let Rect(x, y, a, b) = self;
        if h < 720
            || !(-570..=540).contains(&x)
            || !(72..=650).contains(&y)
            || !(48..=340).contains(&a)
            || !(20..=55).contains(&b)
            || x + a > 570
        {
            return None;
        }
        let scale = |n: i32| (i64::from(n) * i64::from(h) / 1080) as i32;
        let x = w / 2 + scale(x);
        (x >= 0 && x + scale(a) <= w).then_some([x, scale(y), scale(a), scale(b)])
    }
}
#[cfg(any(windows, test))]
impl Layout {
    pub(crate) fn scan(&self, read: &mut impl FnMut(Rect) -> Option<String>) -> Vec<String> {
        if let Some(a) =
            read(self.tabs[0]).filter(|a| matches!(a.as_str(), "推荐" | "推荐装备" | "推荐物品"))
        {
            if let Some(b) = read(self.tabs[1]).filter(|b| {
                matches!(
                    b.as_str(),
                    "所有物品" | "所有装备" | "全部物品" | "全部装备"
                )
            }) {
                return vec![a, b];
            }
        }
        let Some(header) = read(self.header).filter(|s| {
            matches!(
                s.as_str(),
                "我的强化符文" | "我已选择的强化符文" | "我的强化"
            )
        }) else {
            return vec![];
        };
        let mut result = vec![header];
        for &slot in &self.slots {
            result.push(read(slot).unwrap_or_default())
        }
        result
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub shop_open: bool,
    pub held: Vec<String>,
    pub pending: Vec<String>,
    /// Last confirmed one-slot change (zero-based index, old, new).
    /// No effect attribution can be inferred from a slot alone.
    pub replacement: Option<(usize, String, String)>,
}
#[derive(Default)]
pub struct Observer {
    pub layout: Layout,
    key: String,
    state: Snapshot,
    last: Option<(usize, Instant)>,
    shop: bool,
    blocked: Vec<String>,
}
impl Observer {
    /// Replace with the user's latest ordered list, including undo.
    pub fn correct(&mut self, held: &[String]) {
        if held.len() > 4
            || held
                .iter()
                .enumerate()
                .any(|(i, s)| s.trim().is_empty() || held[..i].contains(s))
        {
            return;
        }
        self.blocked = if self.state.pending.is_empty() {
            self.state.held.clone()
        } else {
            self.state.pending.clone()
        };
        self.state = Snapshot {
            held: held.to_vec(),
            ..Default::default()
        };
        self.last = None;
        self.shop = false;
    }
    /// Call every 500–800 ms. Supply a nonempty verified game/self/champion
    /// key only while opted in. None revokes immediately and clears all state.
    pub fn poll(
        &mut self,
        screen: &mut Screen,
        session: Option<&str>,
        titles: &[String],
    ) -> Snapshot {
        let key = session.unwrap_or("").trim();
        if self.key != key || key.is_empty() {
            self.key = key.into();
            self.state = Snapshot::default();
            self.last = None;
            self.shop = false;
            self.blocked.clear();
        }
        if key.is_empty() {
            return self.state.clone();
        }
        #[cfg(windows)]
        if !self.shop
            && self
                .last
                .is_some_and(|(_, t)| t.elapsed() < Duration::from_millis(350))
        {
            if screen.observe_active(self.last.unwrap().0) {
                return self.state.clone();
            }
            return self.update(Instant::now(), None, titles);
        }
        #[cfg(windows)]
        let frame = screen.observe_lines(&self.layout);
        #[cfg(not(windows))]
        let frame = {
            let _ = screen;
            None
        };
        self.update(Instant::now(), frame, titles)
    }
    fn update(
        &mut self,
        now: Instant,
        frame: Option<(usize, Vec<String>)>,
        titles: &[String],
    ) -> Snapshot {
        let (win, mut lines) = frame.unwrap_or_default();
        let continuous = self.last.is_some_and(|(w, t)| {
            w == win
                && (Duration::from_millis(100)..=Duration::from_secs(2))
                    .contains(&now.saturating_duration_since(t))
        });
        self.last = (win != 0).then_some((win, now));
        self.state.shop_open = continuous && self.shop && lines.len() == 2;
        self.shop = lines.len() == 2;
        let prior = std::mem::take(&mut self.state.pending);
        if lines.len() == 5 {
            lines.remove(0);
            while lines.last().is_some_and(String::is_empty) {
                lines.pop();
            }
            let old = &self.state.held;
            if !lines.is_empty()
                && lines != *old
                && lines != self.blocked
                && lines.len() >= old.len()
                && lines.iter().enumerate().all(|(i, s)| {
                    !s.is_empty()
                        && !lines[..i].contains(s)
                        && titles.iter().filter(|v| *v == s).count() == 1
                })
            {
                let changes: Vec<_> = old
                    .iter()
                    .zip(&lines)
                    .enumerate()
                    .filter(|(_, (a, b))| a != b)
                    .collect();
                if continuous
                    && lines == prior
                    && (changes.is_empty() || changes.len() == 1 && old.len() == lines.len())
                {
                    self.state.replacement = changes
                        .first()
                        .map(|(i, (a, b))| (*i, (*a).clone(), (*b).clone()));
                    self.state.held = lines;
                    self.blocked.clear()
                } else {
                    self.state.pending = lines
                }
            }
        }
        self.state.clone()
    }
}

#[cfg(any(windows, test))]
pub(crate) fn line(
    data: &[u8],
    w: usize,
    h: usize,
    infer: impl FnOnce(&[f32], usize) -> Option<Vec<f32>>,
) -> Option<String> {
    if w < 2 || h < 2 || data.len() != 4 * w * h {
        return None;
    }
    let mut left = w;
    let mut right = 0;
    for (i, p) in data.chunks_exact(4).enumerate() {
        if p[0] > 145 && p[1] > 120 && p[2] > 58 {
            left = left.min(i % w);
            right = right.max(i % w)
        }
    }
    if right <= left + h / 2 {
        return None;
    }
    let l = left.saturating_sub(h / 5);
    let r = (right + h / 5 + 1).min(w);
    let crop: Vec<_> = data
        .chunks_exact(4 * w)
        .flat_map(|row| row[4 * l..4 * r].iter().copied())
        .collect();
    let (input, width) = tensor(&crop, r - l, h)?;
    let scores = infer(&input, width)?;
    decode(&scores).ok().flatten()
}
#[cfg(any(windows, test))]
mod strict {
    use std::sync::LazyLock;
    const N: usize = 18385;
    static KEYS: LazyLock<Vec<&str>> = LazyLock::new(|| {
        std::iter::once("")
            .chain(include_str!("ppocr_v5.txt").split('\n'))
            .chain([" "])
            .collect()
    });

    fn axis(i: usize, n: usize, m: usize) -> (usize, usize, f32) {
        let x = ((i as f32 + 0.5) * n as f32 / m as f32 - 0.5).clamp(0., (n - 1) as f32);
        (x as usize, (x as usize + 1).min(n - 1), x.fract())
    }
    pub(super) fn tensor(data: &[u8], w: usize, h: usize) -> Option<(Vec<f32>, usize)> {
        let scaled = (48 * w).div_ceil(h);
        if scaled > 960 {
            return None;
        }
        // Estimate the panel luminance from the padded top and bottom edges.
        // Gamma 2 suppresses midtone backgrounds behind bright strokes. Leave
        // light panels and already dark backgrounds at their original contrast.
        let border = data[..4 * w]
            .chunks_exact(4)
            .chain(data[4 * w * (h - 1)..].chunks_exact(4));
        let mean = border
            .map(|p| p[0] as usize + 2 * p[1] as usize + p[2] as usize)
            .sum::<usize>()
            / (8 * w);
        let enhance = (64..128).contains(&mean);
        let width = scaled.max(320);
        let mut out = vec![0.; 3 * 48 * width];
        for y in 0..48 {
            let (a, b, v) = axis(y, h, 48);
            for x in 0..scaled {
                let (l, r, u) = axis(x, w, scaled);
                for c in 0..3 {
                    let sample = |i, j| {
                        let value = data[(i * w + j) * 4 + 2 - c] as f32;
                        if enhance { value * value / 255. } else { value }
                    };
                    let mix = |i| sample(i, l) * (1. - u) + sample(i, r) * u;
                    out[(c * 48 + y) * width + x] = (mix(a) * (1. - v) + mix(b) * v) / 127.5 - 1.;
                }
            }
        }
        Some((out, width))
    }

    pub(super) fn decode(scores: &[f32]) -> Result<Option<String>, String> {
        if scores.is_empty() || scores.len() % N != 0 || scores.len() > N * 128 || KEYS.len() != N {
            return Err("invalid PP-OCRv5 output shape".into());
        }
        let (mut prev, mut text, mut sum, mut count) = (0, String::new(), 0., 0);
        for row in scores.chunks_exact(N) {
            let (mut id, mut best, mut second) = (0, 0., 0.);
            for (i, &v) in row.iter().enumerate() {
                if !(0.0..=1.0001).contains(&v) {
                    return Err("invalid OCR probability".into());
                }
                if v > best {
                    second = best;
                    best = v;
                    id = i
                } else {
                    second = second.max(v)
                }
            }
            if id != 0 && prev != id {
                if best < 0.55 || best - second < 0.22 {
                    return Ok(None);
                }
                text.push_str(KEYS[id]);
                sum += best;
                count += 1;
            }
            prev = id;
        }
        let s = text.trim();
        if count < 2 || sum < 0.86 * count as f32 || s.chars().count() < 2 {
            return Ok(None);
        }
        Ok(Some(s.into()))
    }
}
#[cfg(any(windows, test))]
use strict::*;
#[test]
fn line_rejects_malformed_inference_output() {
    let mut inferred = false;
    let result = line(&[255; 4 * 8 * 4], 8, 4, |input, width| {
        inferred = true;
        assert_eq!(input.len(), 3 * 48 * width);
        Some(vec![1.0])
    });
    assert!(inferred);
    assert_eq!(result, None);
}

#[cfg(test)]
#[test]
fn transitions() {
    let mut o = Observer::default();
    let mut t = Instant::now();
    let titles = ["风暴之眼", "双重打击", "法力迸发"].map(String::from);
    let mut step = |o: &mut Observer, values: &[&str]| {
        t += Duration::from_millis(500);
        let mut it = values.iter();
        let lines = o
            .layout
            .scan(&mut |_| it.next().filter(|s| !s.is_empty()).map(|s| s.to_string()));
        o.update(t, (!values.is_empty()).then_some((1, lines)), &titles)
    };
    let shop = ["推荐", "所有物品"];
    assert!(!step(&mut o, &shop).shop_open);
    assert!(step(&mut o, &shop).shop_open);
    assert!(!step(&mut o, &["推荐", "未知"]).shop_open);
    step(&mut o, &shop);
    step(&mut o, &shop);
    assert!(!step(&mut o, &[]).shop_open);
    for (i, name) in titles.iter().enumerate() {
        let list = ["", "我的强化符文", name];
        assert_eq!(step(&mut o, &list).pending, [name.clone()]);
        let s = step(&mut o, &list);
        assert_eq!(s.held, [name.clone()]);
        if i > 0 {
            assert_eq!(
                s.replacement,
                Some((0, titles[i - 1].clone(), name.clone()))
            )
        }
        for bad in [
            vec!["", "我的强化符文", "未知"],
            vec!["", "选择强化符文", "双重打击"],
            vec!["", "我的强化符文", "", "双重打击"],
            vec!["", "我的强化符文", "双重打击", "双重打击"],
        ] {
            for _ in 0..2 {
                assert_eq!(step(&mut o, &bad).held, s.held)
            }
        }
    }
    o.correct(&titles[1..2]);
    for _ in 0..2 {
        assert_eq!(
            step(&mut o, &["", "我的强化符文", "法力迸发"]).held,
            titles[1..2]
        )
    }
    let mut screen = Screen::new();
    #[cfg(not(windows))]
    assert_eq!(o.poll(&mut screen, Some("new"), &[]), Snapshot::default());
    o.correct(&titles);
    assert_eq!(o.poll(&mut screen, None, &[]), Snapshot::default());
    assert!(Rect(-800, 0, 600, 300).pixels(1920, 1080).is_none());
}
