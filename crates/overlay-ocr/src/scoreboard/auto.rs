use super::*;

/// Screen column confirmed for this game. Never infer it from a team number.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AlliedColumn {
    Left,
    LeftMirrored,
    Right,
}

type Face = [f32; 100];
pub(super) struct Auto {
    champion: u32,
    column: AlliedColumn,
    face: Face,
    pub(super) row: Option<usize>,
}

// Average small patches inside the portrait, excluding the lower badges.
fn descriptor(n: usize, rgba: &[u8], zoom: f32) -> Option<Face> {
    if !(20..=512).contains(&n) || rgba.len() != 4 * n * n {
        return None;
    }
    let mut face = [0.; 100];
    let mut sum = 0.;
    let mut count = 0.;
    for (i, v) in face.iter_mut().enumerate() {
        let x = (i % 10) as f32 - 4.5;
        let y = (i / 10) as f32 - 4.5;
        if x * x + y * y > 20. || (y > 2. && x.abs() > 1.) {
            continue;
        }
        for a in [-0.25, 0.25] {
            for b in [-0.25, 0.25] {
                let at = |u: f32| ((0.5 + u * zoom / 10.) * n as f32) as usize;
                let p = &rgba[4 * (at(y + a) * n + at(x + b))..];
                if p[3] < 200 {
                    return None;
                }
                *v += 0.075 * p[0] as f32 + 0.15 * p[1] as f32 + 0.025 * p[2] as f32;
            }
        }
        *v += 1.;
        sum += *v;
        count += 1.;
    }
    for v in &mut face {
        if *v != 0. {
            *v -= sum / count
        }
    }
    let norm = face.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm < 100. {
        return None;
    }
    for v in &mut face {
        *v /= norm
    }
    Some(face)
}

impl Tracker {
    /// Call once after explicit opt-in with a trusted 2400 binding and current square RGBA.
    /// Use a dedicated tracker if retaining a separate manual calibration.
    pub fn enable_auto(
        &mut self,
        binding: (u64, usize),
        champion: u32,
        column: AlliedColumn,
        size: u32,
        rgba: &[u8],
    ) -> bool {
        if self.locating || self.rects.is_some() {
            return false;
        }
        self.reset();
        let Some(face) = descriptor(size as usize, rgba, 1.) else {
            return false;
        };
        if binding.0 == 0 || binding.1 == 0 || champion == 0 {
            return false;
        }
        self.binding = Some(binding);
        self.auto = Some(Auto {
            champion,
            column,
            face,
            row: None,
        });
        self.phase = Phase::Waiting;
        self.message = "按住 Tab 定位本人";
        true
    }

    /// Reassert trusted identity and screen layout each poll. None revokes consent.
    pub fn poll_auto(
        &mut self,
        identity: Option<((u64, usize), u32, AlliedColumn)>,
        held: &[i64],
    ) -> Slots {
        let Some(a) = &self.auto else {
            return [None; 4];
        };
        if identity != self.binding.map(|b| (b, a.champion, a.column)) {
            self.cancel();
            return [None; 4];
        }
        self.poll_bound(self.binding, held)
    }
}

impl Auto {
    pub(super) fn find(
        &self,
        k: Key,
        mouse: Option<Point>,
        read: &mut impl FnMut(Key, [i32; 4]) -> Option<Vec<u8>>,
    ) -> Option<(usize, [[i32; 4]; 4])> {
        let [_, _, w, h, _, _] = k;
        let [mx, my] = mouse?;
        let s = (w as f32 / 1600.).min(h as f32 / 1200.);
        if !(0.55..=2.3).contains(&s) {
            return None;
        }
        let rect = |x: f32, y: f32, side: f32| {
            let d = (side * s).round() as i32;
            [
                (w as f32 * 0.5 + (x - 800.) * s).round() as i32,
                (h as f32 * 0.5 + (y - 600.) * s).round() as i32,
                d,
                d,
            ]
        };
        let clear =
            |[x, y, d, _]: [i32; 4]| mx < x - 4 || mx >= x + d + 4 || my < y - 4 || my >= y + d + 4;
        let x = match self.column {
            AlliedColumn::Left => 279.,
            AlliedColumn::LeftMirrored => 668.,
            AlliedColumn::Right => 877.,
        };
        let mut scores = [0f32; 5];
        for (i, score) in scores.iter_mut().enumerate() {
            let r = rect(x, 357. + 84. * i as f32, 55.);
            if !clear(r) {
                return None;
            }
            let p = read(k, r)?;
            for z in [0.92, 1., 1.08] {
                let f = descriptor(r[2] as usize, &p, z)?;
                *score = score.max(f.iter().zip(self.face.iter()).map(|(a, b)| a * b).sum());
            }
        }
        let row = scores.iter().position(|&v| v >= 0.82)?;
        if scores
            .iter()
            .enumerate()
            .any(|(i, &v)| i != row && v >= 0.54)
        {
            return None;
        }
        let left = if self.column == AlliedColumn::Right {
            1452.
        } else {
            52.
        };
        let tiles = std::array::from_fn(|i| {
            rect(
                left + 33. * (i % 3) as f32,
                353. + 84. * row as f32 + 33. * (i / 3) as f32,
                30.,
            )
        });
        tiles.iter().copied().all(clear).then_some((row, tiles))
    }
}
