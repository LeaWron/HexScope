//! Worker-owned, opt-in Tab reader. Supply a fresh tracker for each icon version.
//! Geometry reference: github.com/kupakupar/HexKit/blob/main/tabboard.go
//! Manual calibration and explicitly enabled allied portrait matching are separate modes.
#![cfg_attr(not(any(windows, test)), allow(dead_code))]
use std::time::{Duration, Instant};
mod auto;
pub use auto::AlliedColumn;
type Slots = [Option<i64>; 4];
type Key = [i32; 6];
type Point = [i32; 2];
type Grid = [f32; 144];

// Luminance correlation alone cannot distinguish a disabled copy of a colored icon.
fn colored(p: &[u8]) -> bool {
    let pixels = p
        .chunks_exact(4)
        .filter(|c| c[3] > 100 && (c[0].abs_diff(c[1]) > 18 || c[1].abs_diff(c[2]) > 18))
        .count();
    pixels > p.len() / 100
}

fn feature(w: usize, p: &[u8], zoom: f32, dx: f32, dy: f32) -> Option<Grid> {
    let mut g = [0.; 144];
    for (i, v) in g.iter_mut().enumerate() {
        for a in 0..3 {
            for b in 0..3 {
                let pos = |j: usize, k: usize, d: f32| {
                    (((j * 3 + k) as f32 + 0.5 - 18.) / 36. * zoom * w as f32 + w as f32 * 0.5 + d)
                        .clamp(0., (w - 1) as f32) as usize
                };
                let q = &p[4 * (pos(i / 12, a, dy) * w + pos(i % 12, b, dx))..];
                *v += (q[0] as f32 * 0.3 + q[1] as f32 * 0.6 + q[2] as f32 * 0.1) * q[3] as f32
                    / (255. * 9.);
            }
        }
    }
    let mean = g.iter().sum::<f32>() / 144.;
    let norm = g.iter().map(|x| (x - mean).powi(2)).sum::<f32>().sqrt();
    let edge = (0..132).map(|i| (g[i] - g[i + 12]).abs()).sum::<f32>();
    if mean < 14. || norm < 216. || edge < 1200. {
        return None;
    }
    for v in &mut g {
        *v = (*v - mean) / norm
    }
    Some(g)
}
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Disabled,
    Waiting,
    Calibrating,
    Rechecking,
    Confirmed,
    Manual,
}
#[derive(Default)]
pub struct Tracker {
    auto: Option<auto::Auto>,
    phase: Phase,
    expected: Slots,
    icons: Vec<(i64, Grid, bool)>,
    binding: Option<(u64, usize)>,
    key: Option<Key>,
    locating: bool,
    first: Option<Point>,
    dwell: Option<(Point, Instant)>,
    rects: Option<[[i32; 4]; 4]>,
    last: Option<Instant>,
    pending: Slots,
    message: &'static str,
}
impl Tracker {
    /// Square straight-alpha RGBA, from the current patch's complete local catalog.
    pub fn add_icon(&mut self, id: i64, w: u32, h: u32, rgba: &[u8]) -> bool {
        if id <= 0 || w != h || !(16..=1024).contains(&w) || rgba.len() != (w * w * 4) as usize {
            return false;
        }
        let Some(g) = feature(w as usize, rgba, 1., 0., 0.) else {
            return false;
        };
        self.icons.retain(|x| x.0 != id);
        self.icons.push((id, g, colored(rgba)));
        self.suspend();
        true
    }
    fn identify(&self, w: usize, p: &[u8]) -> Option<i64> {
        if self.icons.len() < 2 || p.len() != w * w * 4 {
            return None;
        }
        let mut best = (0., 0);
        let mut next = 0f32;
        let mut scores = vec![0f32; self.icons.len()];
        for z in [0.94, 1., 1.06] {
            for (dx, dy) in [(0., 0.), (-1., 0.), (1., 0.), (0., -1.), (0., 1.)] {
                let Some(g) = feature(w, p, z, dx, dy) else {
                    continue;
                };
                for (s, (_, t, _)) in scores.iter_mut().zip(&self.icons) {
                    let r = g.iter().zip(t).map(|(a, b)| a * b).sum::<f32>();
                    *s = s.max(r);
                }
            }
        }
        for (s, (id, _, _)) in scores.into_iter().zip(&self.icons) {
            if s > best.0 {
                next = best.0;
                best = (s, *id)
            } else {
                next = next.max(s)
            }
        }
        if !colored(p)
            && self
                .icons
                .iter()
                .any(|(id, _, color)| *id == best.1 && *color)
        {
            return None;
        }
        (best.0 >= 0.88 && best.0 - next >= 0.075).then_some(best.1)
    }
    pub fn reset(&mut self) {
        *self = Self {
            icons: std::mem::take(&mut self.icons),
            ..Self::default()
        };
    }
    pub fn cancel(&mut self) {
        self.reset();
        self.message = "已取消，停止读取"
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    /// Temporary focus loss only. For unknown identity, disable or session end use cancel.
    pub fn suspend(&mut self) {
        if !self.active() {
            return;
        }
        self.pending = [None; 4];
        self.last = None;
        if let Some(a) = &mut self.auto {
            a.row = None;
        }
        self.first = None;
        self.dwell = None;
        self.phase = Phase::Waiting;
        self.message = if self.locating {
            "按住 Tab，从本人第一格重新校准"
        } else {
            "回游戏按住 Tab 复核"
        };
    }
    pub fn active(&self) -> bool {
        self.auto.is_some() || self.locating || self.rects.is_some()
    }
    pub fn status(&self) -> &'static str {
        if self.message.is_empty() {
            "请校准本人四格"
        } else {
            self.message
        }
    }
    pub fn begin_calibration(&mut self) {
        let binding = self.binding;
        self.reset();
        self.binding = binding;
        self.locating = true;
        self.phase = Phase::Calibrating;
        self.message = "按住 Tab，在本人第一格中心停留 1 秒"
    }
    fn bind(&mut self, b: Option<(u64, usize)>) -> bool {
        if b.is_none() || self.binding.is_some() && self.binding != b {
            self.reset()
        }
        self.binding = b;
        b.is_some() && (self.auto.is_some() || self.locating || self.rects.is_some())
    }
    fn locate(&mut self, [_, _, w, h, _, _]: Key, p: Point, now: Instant) {
        let scale = (w as f32 / 1600.).min(h as f32 / 1200.);
        let px = |n: f32| (n * scale).round() as i32;
        let side = px(30.);
        let [x, y] = p;
        let left = w / 2 - px(733.);
        let right = w / 2 + px(667.);
        let close = |a: i32, b: i32| a.abs_diff(b) <= px(12.) as u32;
        let row = (0..5).any(|r| close(y, h / 2 + px(-232. + 84. * r as f32)));
        if side < 12
            || !(close(x, left) || close(x, right))
            || !self
                .first
                .map_or(row, |[a, b]| close(x, a) && close(y, b + px(33.)))
        {
            self.dwell = None;
            self.message = if self.first.is_some() {
                "移到第一格正下方的第四格中心"
            } else {
                "请对准本人上排最左格，布局不符请取消"
            };
            return;
        }
        let (q, since) = self.dwell.get_or_insert((p, now));
        if q[0].abs_diff(x) > 2 || q[1].abs_diff(y) > 2 {
            self.dwell = Some((p, now));
            return;
        }
        if now.duration_since(*since) < Duration::from_millis(900) {
            return;
        }
        self.dwell = None;
        let Some([a, b]) = self.first else {
            self.first = Some(p);
            self.message = "第一格已定位，移到正下方第四格中心停留 1 秒";
            return;
        };
        let rects = std::array::from_fn(|i| {
            let (cx, cy) = if i == 3 {
                (x, y)
            } else {
                (a + px(33. * i as f32), b)
            };
            [cx - side / 2, cy - side / 2, side, side]
        });
        if rects
            .iter()
            .any(|[x, y, s, _]| *x < 0 || *y < h * 14 / 100 || x + s > w || y + s > h)
        {
            self.cancel();
            return;
        }
        self.rects = Some(rects);
        self.locating = false;
        self.phase = Phase::Rechecking;
        self.message = "已校准，移开鼠标并按住 Tab"
    }
    // A replacement needs a retained pick in another slot. Never follow a moved ID.
    fn consistent(&self, result: Slots) -> bool {
        let mut retained = false;
        for (i, old) in self.expected.iter().enumerate() {
            if old.is_none() {
                continue;
            }
            if result[i] == *old {
                retained = true
            } else if result[i].is_none() || result.contains(old) {
                return false;
            }
        }
        retained || self.expected == [None; 4]
    }
    fn stable(&mut self, current: Slots) -> Slots {
        let old = std::mem::replace(&mut self.pending, current);
        if current == old { current } else { [None; 4] }
    }
    /// Pass None immediately on disable/unbind. Merge only Some at its original index.
    pub fn poll(&mut self, binding: Option<(u64, usize)>) -> Slots {
        self.poll_with_held(binding, &[])
    }
    /// Supply the session's accepted ordered picks. Never infer identity from a name.
    pub fn poll_with_held(&mut self, binding: Option<(u64, usize)>, held: &[i64]) -> Slots {
        if self.auto.is_some() {
            self.cancel();
            return [None; 4];
        }
        self.poll_bound(binding, held)
    }
    fn poll_bound(&mut self, binding: Option<(u64, usize)>, held: &[i64]) -> Slots {
        if !self.bind(binding) {
            return [None; 4];
        }
        let expected = std::array::from_fn(|i| held.get(i).copied());
        if self.expected != expected {
            self.pending = [None; 4];
            self.expected = expected;
        }
        #[cfg(windows)]
        {
            let win = binding.unwrap().1;
            let input = crate::screen::board_input(win, self.locating || self.auto.is_some());
            let auto = self.auto.is_some();
            let result = self.step(Instant::now(), input, |k, r| {
                if auto && crate::screen::board_input(win, true) != input {
                    return None;
                }
                crate::screen::board_tile(win, k, r)
            });
            if (auto && crate::screen::board_input(win, true) != input)
                || !matches!(crate::screen::board_input(win,false),Some((k,true,_)) if Some(k)==self.key)
            {
                self.suspend();
                return [None; 4];
            }
            result
        }
        #[cfg(not(windows))]
        {
            self.message = "仅支持 Windows";
            [None; 4]
        }
    }
    fn step(
        &mut self,
        now: Instant,
        input: Option<(Key, bool, Option<Point>)>,
        mut read: impl FnMut(Key, [i32; 4]) -> Option<Vec<u8>>,
    ) -> Slots {
        let empty = [None; 4];
        let Some((k, down, point)) = input else {
            self.suspend();
            return empty;
        };
        // Automatic portrait location recomputes every crop from the new
        // client dimensions. Manual coordinates cannot survive a resize.
        if k[5] <= 0
            || self
                .key
                .is_some_and(|old| old[4] != k[4] || (self.auto.is_none() && old[2..] != k[2..]))
        {
            self.reset();
            self.phase = Phase::Manual;
            self.message = "窗口或缩放变化，请重新校准";
            return empty;
        }
        if !down {
            self.suspend();
            return empty;
        }
        if self.key != Some(k) {
            self.suspend();
            self.key = Some(k);
        }
        if let Some(t) = self.last {
            let age = now.duration_since(t);
            if age < Duration::from_millis(200) {
                return empty;
            }
            if age > Duration::from_millis(700) {
                self.pending = empty;
                self.dwell = None;
                if let Some(a) = &mut self.auto {
                    a.row = None;
                }
            }
        }
        self.last = Some(now);
        self.phase = Phase::Rechecking;
        if self.locating {
            self.phase = Phase::Calibrating;
            if let Some(p) = point {
                self.locate(k, p, now)
            }
            return empty;
        }
        let rects = if let Some(a) = &mut self.auto {
            let Some((row, tiles)) = a.find(k, point, &mut read) else {
                a.row = None;
                self.pending = empty;
                self.message = "移开鼠标，保持 Tab 或手动校准";
                return empty;
            };
            if a.row.replace(row) != Some(row) {
                self.pending = empty;
                self.message = "保持 Tab，复核本人行位";
                return empty;
            }
            tiles
        } else if let Some(r) = self.rects {
            r
        } else {
            return empty;
        };
        if self.icons.len() < 2 {
            self.phase = Phase::Manual;
            self.message = "等待本版本强化图标";
            return empty;
        }
        let mut result = empty;
        for (i, r) in rects.into_iter().enumerate() {
            let Some(p) = read(k, r) else {
                if let Some(a) = &mut self.auto {
                    a.row = None;
                }
                self.pending = empty;
                self.message = "请保持 Tab 并移开遮挡";
                return empty;
            };
            result[i] = self.identify(r[2] as usize, &p);
        }
        if let Some(a) = &mut self.auto {
            if a.find(k, point, &mut read).map(|v| v.0) != a.row {
                self.suspend();
                return empty;
            }
        }
        if result == empty
            || result
                .iter()
                .enumerate()
                .any(|(i, id)| id.is_some() && result[..i].contains(id))
        {
            self.pending = empty;
            self.phase = Phase::Manual;
            self.message = "未匹配或重复，请移开遮挡或补录";
            return empty;
        }
        let confirmed = self.stable(result);
        if confirmed == empty {
            self.message = "保持 Tab，正在复核";
            return empty;
        }
        if !self.consistent(result) {
            self.pending = empty;
            self.phase = Phase::Manual;
            self.message = "已选不符，请检查行位或重新校准";
            return empty;
        }
        self.phase = Phase::Confirmed;
        self.message = "两帧一致，缺格请核对";
        confirmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn icon(n: usize, id: usize) -> Vec<u8> {
        (0..n * n)
            .flat_map(|i| {
                let x = i % n * 6 / n;
                let y = i / n * 6 / n;
                let v = if (x * 7 + y * 11 + x * y * id + id * 3) % 13 < 6 {
                    216
                } else {
                    24
                };
                [v, v, v, 255]
            })
            .collect()
    }
    fn setup() -> Tracker {
        let mut t = Tracker::default();
        for i in 1..=4 {
            assert!(t.add_icon(i, 96, 96, &icon(96, i as usize)))
        }
        t
    }
    #[test]
    fn quality() {
        let mut t = setup();
        for n in [18, 24, 30, 36, 54] {
            assert_eq!(t.identify(n, &icon(n, 1)), Some(1))
        }
        for p in [
            vec![],
            vec![0; 3600],
            icon(30, 7),
            icon(30, 1)
                .into_iter()
                .map(|v| if v == 216 { 36 } else { v })
                .collect(),
        ] {
            assert_eq!(t.identify(30, &p), None)
        }
        let src = icon(30, 1);
        let mut blur = src.clone();
        for y in 0..30usize {
            for x in 0..30usize {
                let mut total = 0u32;
                for j in 0..9 {
                    for i in 0..9 {
                        total += src[4
                            * ((y + j).saturating_sub(4).min(29) * 30
                                + (x + i).saturating_sub(4).min(29))]
                            as u32;
                    }
                }
                blur[4 * (y * 30 + x)..][..3].fill((total / 81) as u8);
            }
        }
        assert_eq!(t.identify(30, &blur), None);
        let mut blocked = icon(30, 1);
        blocked[..1800].fill(0);
        assert_eq!(t.identify(30, &blocked), None);
        t.add_icon(5, 96, 96, &icon(96, 1));
        assert_eq!(t.identify(30, &icon(30, 1)), None);
    }
    #[test]
    fn four_slots_and_disabled_copy() {
        let mut t = setup();
        let mut rgba = icon(96, 1);
        for c in rgba.chunks_exact_mut(4) {
            c[2] /= 2
        }
        assert!(t.add_icon(1, 96, 96, &rgba));
        assert_eq!(t.identify(30, &icon(30, 1)), None);
        t.add_icon(1, 96, 96, &icon(96, 1));
        let k = [0, 0, 1600, 1200, 3, 96];
        t.rects = Some(std::array::from_fn(|i| [i as i32 * 30, 100, 30, 30]));
        let now = Instant::now();
        for i in 0..2 {
            let slots = t.step(
                now + Duration::from_millis(i * 240),
                Some((k, true, None)),
                |_, r| Some(icon(30, 1 + r[0] as usize / 30)),
            );
            assert_eq!(
                slots,
                if i == 0 {
                    [None; 4]
                } else {
                    [1, 2, 3, 4].map(Some)
                }
            );
        }
    }
    #[test]
    fn scaled_calibration_and_move() {
        let mut t = setup();
        t.begin_calibration();
        let mut k = [0, 0, 1920, 1080, 7, 144];
        let now = Instant::now();
        for i in 0..10 {
            t.step(
                now + Duration::from_millis(240 * i),
                Some((k, true, Some([300, if i < 5 { 331 } else { 361 }]))),
                |_, _| panic!(),
            );
        }
        assert_eq!(t.rects.unwrap()[0], [287, 318, 27, 27]);
        for i in 10..13 {
            if i == 11 {
                k[0] += 80
            }
            let result = t.step(
                now + Duration::from_millis(240 * i),
                Some((k, true, None)),
                |_, r| {
                    Some(if r[0] == 287 && r[1] == 318 {
                        icon(27, 1)
                    } else {
                        vec![]
                    })
                },
            );
            assert_eq!(result[0], (i == 12).then_some(1));
        }
    }
    #[test]
    fn continuity_and_replacements() {
        let mut t = setup();
        let picks = |a, b| [Some(a), Some(b), None, None];
        t.expected = picks(1, 2);
        assert!(t.consistent(picks(3, 2)));
        assert!(!t.consistent(picks(2, 1)));
        assert!(!t.consistent(picks(3, 4)));
        t.expected = picks(3, 2);
        assert!(t.consistent(picks(3, 4)));
        assert!(!t.consistent([Some(3), None, None, None]));
        assert_eq!(t.poll(Some((1, 2))), [None; 4]);
        assert_eq!(t.phase(), Phase::Disabled);
        t.begin_calibration();
        assert!(t.bind(Some((1, 2))));
        assert!(!t.bind(Some((1, 3))));
        assert!(!t.active());
    }
    #[test]
    fn calibration_and_tracking() {
        let mut t = setup();
        t.begin_calibration();
        assert_eq!(t.status(), "按住 Tab，在本人第一格中心停留 1 秒");
        assert!(t.bind(Some((1, 2))));
        let k = [0, 0, 1600, 1200, 3, 96];
        let start = Instant::now();
        let at = |i: u64| start + Duration::from_millis(i * 250);
        for i in 0..10 {
            t.step(
                at(i),
                Some((k, true, Some([67, if i < 5 { 368 } else { 401 }]))),
                |_, _| panic!(),
            );
        }
        assert_eq!(t.status(), "已校准，移开鼠标并按住 Tab");
        assert_eq!(
            t.rects.unwrap(),
            [
                [52, 353, 30, 30],
                [85, 353, 30, 30],
                [118, 353, 30, 30],
                [52, 386, 30, 30]
            ]
        );
        let frame = |t: &mut Tracker, i, id| {
            t.step(at(i), Some((k, true, None)), |_, [x, y, _, _]| {
                Some(if x != 52 {
                    vec![]
                } else {
                    icon(30, if y == 353 { id } else { 4 })
                })
            })
        };
        let none = [None; 4];
        assert_eq!(frame(&mut t, 10, 1), none);
        assert_eq!(frame(&mut t, 10, 1), none);
        assert_eq!(frame(&mut t, 11, 1), [Some(1), None, None, Some(4)]);
        for (i, id) in [(12, 2), (14, 3)] {
            assert_eq!(frame(&mut t, i, id), none);
            assert_eq!(frame(&mut t, i + 1, id)[0], Some(id as i64));
        }
        assert_eq!(t.step(at(16), Some((k, true, None)), |_, _| None), none);
        assert_eq!(frame(&mut t, 17, 3), none);
        t.step(at(18), Some((k, false, None)), |_, _| panic!());
        assert_eq!(frame(&mut t, 19, 3), none);
        t.step(at(20), None, |_, _| panic!());
        assert_eq!(t.phase(), Phase::Waiting);
        assert!(t.bind(Some((1, 2))));
        assert_eq!(frame(&mut t, 21, 3), none);
        assert_eq!(frame(&mut t, 22, 3)[0], Some(3));
        t.suspend();
        assert_eq!(frame(&mut t, 4000, 3), none);
        assert_eq!(frame(&mut t, 4001, 3)[0], Some(3));
        assert_eq!(t.phase(), Phase::Confirmed);
        t.expected[0] = Some(3);
        for i in 4002..4006 {
            assert_eq!(frame(&mut t, i, if i < 4004 { 2 } else { 4 }), none);
        }
        assert_eq!(t.phase(), Phase::Manual);
        for idx in 2..6 {
            let mut changed = k;
            changed[idx] += 1;
            t.key = Some(k);
            t.rects = Some([[0; 4]; 4]);
            t.step(at(4010), Some((changed, true, None)), |_, _| panic!());
            assert!(!t.active());
        }
        assert!(!t.bind(Some((1, 2))));
        t.begin_calibration();
        assert!(!t.bind(Some((2, 2))));
        t.begin_calibration();
        t.cancel();
        assert!(!t.bind(Some((2, 2))));
        t.begin_calibration();
        assert!(!t.bind(None));
        assert_eq!(t.pending, none);
    }
    #[test]
    fn auto_replay() {
        use AlliedColumn::*;
        let start = Instant::now();
        let mut frames = 0;
        for (w, h) in [
            (1280, 720),
            (1600, 1200),
            (1920, 1080),
            (2560, 1440),
            (3840, 2160),
            (5120, 2880),
            (6016, 3384),
            (7680, 4320),
        ] {
            let k = [0, 0, w, h, 7, 96];
            let s = h as f32 / 1200.;
            for (col, x) in [(Left, 279.), (LeftMirrored, 668.), (Right, 877.)] {
                for row in 0..5 {
                    let mut t = setup();
                    assert!(t.enable_auto((1, 2), 9, col, 120, &icon(120, 1)));
                    let mut calls = 0;
                    for frame in 0..3 {
                        let out = t.step(
                            start + Duration::from_millis(frame * 250),
                            Some((k, true, Some([0, 0]))),
                            |_, [a, b, n, _]| {
                                if n == (55. * s).round() as i32 {
                                    assert_eq!(a, (w as f32 / 2. + (x - 800.) * s).round() as i32);
                                    let i =
                                        (((b - h / 2) as f32 / s + 243.) / 84.).round() as usize;
                                    return Some(icon(
                                        n as usize,
                                        if i == row { 1 } else { 2 + i },
                                    ));
                                }
                                let i = calls % 4;
                                calls += 1;
                                assert_eq!(
                                    b,
                                    (h as f32 / 2.
                                        + (-247.
                                            + 84. * row as f32
                                            + if i == 3 { 33. } else { 0. })
                                            * s)
                                        .round() as i32
                                );
                                Some(icon(n as usize, i + 1))
                            },
                        );
                        if frame == 0 {
                            assert_eq!(calls, 0)
                        }
                        if frame == 2 {
                            assert_eq!(out, [Some(1), Some(2), Some(3), Some(4)], "{w} {row}")
                        } else {
                            assert_eq!(out, [None; 4])
                        }
                        frames += 1;
                    }
                }
            }
        }
        eprintln!(
            "synthetic frames {frames}, including setup and fixture generation {:?}, auto bytes {}",
            start.elapsed(),
            std::mem::size_of::<auto::Auto>()
        );
    }

    #[test]
    fn reject_uncertain_rows() {
        let mut t = setup();
        let col = AlliedColumn::Left;
        assert!(!t.enable_auto((1, 2), 9, col, 120, &[]));
        assert!(!t.active());
        assert!(t.enable_auto((1, 2), 9, col, 120, &icon(120, 1)));
        let k = [0, 0, 1600, 1200, 9, 96];
        let now = Instant::now();
        for (i, rows) in [
            [2; 5],
            [1, 1, 3, 4, 5],
            [0; 5],
            [1, 2, 3, 4, 5],
            [2, 1, 3, 4, 5],
            [1, 2, 3, 4, 5],
        ]
        .into_iter()
        .enumerate()
        {
            t.step(
                now + Duration::from_millis(i as u64 * 250),
                Some((k, true, Some([0, 0]))),
                |_, [_, y, n, _]| {
                    assert_eq!(n, 55);
                    let id = rows[((y - 357) / 84) as usize];
                    Some(if id == 0 {
                        vec![0; 55 * 55 * 4]
                    } else {
                        icon(55, id)
                    })
                },
            );
            if i < 3 {
                assert!(t.auto.as_ref().unwrap().row.is_none())
            }
        }
        t.step(
            now + Duration::from_secs(2),
            Some((k, false, None)),
            |_, _| panic!(),
        );
        assert!(t.auto.as_ref().unwrap().row.is_none());
        t.poll_auto(Some(((1, 2), 10, col)), &[]);
        assert!(!t.active());
    }

    #[test]
    fn auto_resize_and_pid() {
        let mut t = setup();
        assert!(t.enable_auto((1, 2), 777, AlliedColumn::Left, 120, &icon(120, 1)));
        let now = Instant::now();
        for k in [
            [0, 0, 1920, 1080, 7, 96],
            [-2560, 0, 2560, 1440, 7, 144],
            [0, 0, 1280, 720, 7, 96],
        ] {
            t.step(now, Some((k, true, None)), |_, _| None);
            assert!(t.active());
            assert_eq!(t.key, Some(k));
            assert!(t.auto.as_ref().unwrap().row.is_none());
            println!("auto hero=777 client={k:?} reacquiring");
        }
        t.step(
            now,
            Some(([0, 0, 1280, 720, 8, 96], true, None)),
            |_, _| panic!(),
        );
        assert!(!t.active());
    }
    #[test]
    fn auto_interrupted() {
        let mut t = setup();
        let col = AlliedColumn::Right;
        assert!(t.enable_auto((1, 2), 9, col, 120, &icon(120, 1)));
        let now = Instant::now();
        let k = [0, 0, 1600, 1200, 9, 96];
        for frame in 0..6 {
            let mut reads = 0;
            let cursor = if frame == 5 { [900, 380] } else { [0, 0] };
            let out = t.step(
                now + Duration::from_millis(frame * 250),
                Some((k, true, Some(cursor))),
                |_, [_, y, n, _]| {
                    reads += 1;
                    if n == 30 {
                        assert!(frame == 1 || frame == 3);
                        if frame == 3 {
                            return None;
                        }
                        return Some(icon(30, reads - 5));
                    }
                    let moved = frame == 1 && reads > 9;
                    Some(icon(
                        55,
                        if y == if moved { 441 } else { 357 } {
                            1
                        } else {
                            2
                        },
                    ))
                },
            );
            assert_eq!(out, [None; 4]);
            if frame == 1 || frame == 3 || frame == 5 {
                assert!(t.auto.as_ref().unwrap().row.is_none())
            }
            if frame == 5 {
                assert_eq!(reads, 0)
            }
        }
        t.begin_calibration();
        assert!(t.auto.is_none());
        assert!(!t.enable_auto((1, 2), 9, col, 120, &icon(120, 1)));
        assert!(t.locating);
    }
}
