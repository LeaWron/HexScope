//! PP-OCRv5 mobile line recognition on HUD title crops.
use crate::screen::OcrLine;
use std::sync::LazyLock;
const N: usize = 18385;
static KEYS: LazyLock<Vec<&str>> = LazyLock::new(|| {
    std::iter::once("")
        .chain(include_str!("ppocr_v5.txt").split('\n'))
        .chain([" "])
        .collect()
});

#[derive(Clone, Copy, PartialEq)]
struct Box2 {
    l: usize,
    r: usize,
    t: usize,
    b: usize,
}
impl Box2 {
    fn cx(self) -> usize {
        (self.l + self.r) / 2
    }
    fn h(self) -> usize {
        self.b - self.t
    }
}
struct Hit {
    area: Box2,
    pixels: Vec<u8>,
    text: String,
    confirmed: bool,
}
#[derive(Default)]
pub(crate) struct Reader {
    titles: Vec<String>,
    size: (usize, usize),
    hits: Vec<Hit>,
    age: u8,
}

fn runs(it: impl Iterator<Item = usize>, gap: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = vec![];
    for i in it {
        if let Some(last) = out.last_mut().filter(|p| i <= p.1 + gap) {
            last.1 = i + 1
        } else {
            out.push((i, i + 1))
        }
    }
    out
}

struct Band<'a> {
    data: &'a [u8],
    w: usize,
    h: usize,
}
impl Band<'_> {
    // Horizontal transitions of either polarity. A vertical border contributes
    // only one vote per scan line and is discarded during column grouping.
    fn locate(&self, start: usize, end: usize) -> Vec<Vec<Box2>> {
        let (w, h) = (self.w, self.h);
        let mut edges = Vec::with_capacity(end - start);
        for y in start..end {
            let row = &self.data[y * w * 4..(y + 1) * w * 4];
            let mut prev = 0;
            let mut xs = vec![];
            for (x, p) in row.chunks_exact(4).enumerate() {
                let v = p[0] as i32 + 2 * p[1] as i32 + p[2] as i32;
                if x > 0 && (v - prev).abs() >= 180 {
                    xs.push(x)
                }
                prev = v;
            }
            edges.push(xs);
        }
        let mut rows = vec![];
        for (a, b) in runs(
            (0..edges.len()).filter(|&i| edges[i].len() >= 12.max(w / 110)),
            h / 200 + 1,
        ) {
            let dy = b - a;
            if (a == 0 && start > 0) || (b == edges.len() && end < h) {
                continue;
            }
            if dy < 7.max(h / 22) || dy > h / 4 {
                continue;
            }
            let mut counts = vec![0usize; w];
            for line in &edges[a..b] {
                for &x in line {
                    counts[x] += 1
                }
            }
            let mut boxes = vec![];
            for (l, r) in runs((0..w).filter(|&x| counts[x] >= 2.max(dy / 10)), dy * 3 / 5) {
                if r - l < dy / 2 {
                    continue;
                }
                if r - l < dy || counts[l..r].iter().sum::<usize>() < (r - l) * dy / 9 {
                    boxes.clear();
                    break;
                }
                boxes.push(Box2 {
                    l,
                    r,
                    t: start + a,
                    b: start + b,
                });
            }
            if !matches!(boxes.len(), 3 | 4) {
                continue;
            }
            let left = boxes[0].cx();
            let right = boxes.last().unwrap().cx();
            let pitch = (right - left) / (boxes.len() - 1);
            if pitch < w / 9 || pitch > w * 30 / 100 || (left + right).abs_diff(w) > pitch / 4 {
                continue;
            }
            if boxes.iter().enumerate().all(|(i, p)| {
                p.cx().abs_diff(left + i * pitch) <= pitch / 10
                    && (p.r - p.l) * 10 <= 9 * pitch
                    && p.l > dy / 5
                    && p.r + dy / 5 < w
            }) {
                rows.push(boxes)
            }
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r[0].h()));
        rows
    }

    fn crop(&self, p: Box2) -> (Vec<u8>, usize, usize) {
        let pad = (p.h() / 5).max(4);
        let l = p.l.saturating_sub(pad);
        let r = (p.r - 1 + pad).min(self.w);
        let t = p.t.saturating_sub(pad);
        let b = (p.b + pad).min(self.h);
        let mut data = Vec::with_capacity((r - l) * (b - t) * 4);
        for y in t..b {
            data.extend_from_slice(&self.data[(y * self.w + l) * 4..(y * self.w + r) * 4])
        }
        (data, r - l, b - t)
    }
}

fn axis(i: usize, n: usize, m: usize) -> (usize, usize, f32) {
    let x = ((i as f32 + 0.5) * n as f32 / m as f32 - 0.5).clamp(0., (n - 1) as f32);
    (x as usize, (x as usize + 1).min(n - 1), x.fract())
}
fn tensor(data: &[u8], w: usize, h: usize) -> Option<(Vec<f32>, usize)> {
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

fn decode(scores: &[f32], titles: &[String]) -> Result<Option<String>, String> {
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
    if titles.is_empty() || titles.iter().any(|t| t == s) {
        return Ok(Some(s.into()));
    }
    // Only recover a single known visual confusion in a long name. Any
    // other nearby spelling (including duplicate IDs) vetoes correction.
    let len = s.chars().count();
    if len >= 5 && sum >= 0.94 * count as f32 {
        let mut near = titles.iter().filter(|t| {
            t.chars().count() == len
                && t.chars().zip(s.chars()).filter(|(a, b)| a != b).count() <= 2
        });
        if let Some(t) = near.next() {
            let mut diff = t.chars().zip(s.chars()).filter(|(a, b)| a != b);
            if near.next().is_none()
                && diff.next().is_some_and(|(a, b)| {
                    ["未末", "土士", "己已", "日目", "人入"]
                        .iter()
                        .any(|p| p.contains(a) && p.contains(b))
                })
                && diff.next().is_none()
            {
                return Ok(Some(t.clone()));
            }
        }
    }
    Ok(None)
}

impl Reader {
    pub(crate) fn set_titles(&mut self, titles: &[String]) {
        self.reset();
        self.titles = titles.to_vec()
    }
    pub(crate) fn reset(&mut self) {
        self.age = 0;
        self.hits.clear();
        self.size = (0, 0)
    }
    pub(crate) fn read(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        mut infer: impl FnMut(&[f32], usize) -> Result<Vec<f32>, String>,
    ) -> Result<Vec<OcrLine>, String> {
        let (w, h) = (width as usize, height as usize);
        let old = std::mem::take(&mut self.hits);
        if !(128..=14418).contains(&w) || !(48..=2247).contains(&h) || rgba.len() != 4 * w * h {
            return Err("invalid HUD RGBA dimensions".into());
        }
        let band = Band { data: rgba, w, h };
        let reuse = self.size == (w, h) && !old.is_empty() && self.age < 12;
        let mut rows = vec![];
        if reuse {
            let p = old[0].area;
            rows = band.locate(p.t.saturating_sub(p.h()), (p.b + p.h()).min(h));
        }
        if rows.is_empty() {
            rows = band.locate(0, h);
            self.age = 0
        }
        'row: for boxes in rows.into_iter().take(3) {
            let mut hits = vec![];
            for (i, p) in boxes.iter().copied().enumerate() {
                let (pixels, cw, ch) = band.crop(p);
                let prior = old.get(i).filter(|o| {
                    reuse && old.len() == boxes.len() && o.area == p && o.pixels == pixels
                });
                let text = if let Some(o) = prior.filter(|o| o.confirmed) {
                    o.text.clone()
                } else {
                    let Some((input, n)) = tensor(&pixels, cw, ch) else {
                        continue 'row;
                    };
                    let scores = infer(&input, n)?;
                    if scores.len() != N * ((n + 3) / 8) {
                        return Err("unexpected PP-OCRv5 sequence length".into());
                    }
                    let Some(s) = decode(&scores, &self.titles)? else {
                        continue 'row;
                    };
                    s
                };
                let confirmed = prior.is_some_and(|o| o.text == text);
                hits.push(Hit {
                    area: p,
                    pixels,
                    text,
                    confirmed,
                });
            }
            self.hits = hits;
            self.size = (w, h);
            self.age += 1;
            break;
        }
        Ok(self
            .hits
            .iter()
            .map(|o| {
                let p = o.area;
                OcrLine {
                    text: o.text.clone(),
                    x: p.l as f32 / w as f32,
                    y: p.t as f32 / h as f32,
                    width: (p.r - p.l) as f32 / w as f32,
                    height: p.h() as f32 / h as f32,
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn prediction(s: &str) -> Vec<f32> {
        let mut v = vec![];
        for c in s.chars() {
            let mut row = vec![0.; N];
            row[KEYS.iter().position(|k| *k == c.to_string()).unwrap()] = 1.;
            v.extend_from_slice(&row);
            v.extend(row);
            v.resize(v.len() + N, 0.);
        }
        v
    }
    #[test]
    fn dictionary_and_ctc() {
        assert_eq!(KEYS.len(), N);
        assert_eq!(KEYS[0], "");
        assert_eq!(KEYS[N - 1], " ");
        assert_eq!(
            decode(&prediction("疾疾风 "), &[]).unwrap().as_deref(),
            Some("疾疾风")
        );
        assert!(decode(&[0.], &[]).is_err());
        assert!(decode(&vec![f32::NAN; N], &[]).is_err());
    }
    #[test]
    fn cautious_repair() {
        let a = prediction("末来的星辰");
        let mut names = vec!["未来的星辰".into()];
        assert_eq!(decode(&a, &names).unwrap(), Some(names[0].clone()));
        names.push("未来的星空".into());
        assert_eq!(decode(&a, &names).unwrap(), None);
        assert_eq!(decode(&prediction("末日"), &["未日".into()]).unwrap(), None);
        assert_eq!(decode(&prediction("未来的星"), &names).unwrap(), None);
    }
    #[test]
    fn bgr_padding() {
        let (x, w) = tensor(&[255, 0, 0, 255], 1, 1).unwrap();
        assert_eq!(w, 320);
        assert_eq!((x[0], x[48 * w], x[96 * w], x[48]), (-1., -1., 1., 0.));
    }
    #[test]
    fn reject_bad_frames() {
        let mut reader = Reader::default();
        reader.set_titles(&["疾风".into()]);
        assert!(reader.read(&[], u32::MAX, 100, |_, _| panic!()).is_err());
        for centers in [[120, 300, 480], [120, 410, 600], [90, 300, 510]] {
            let mut data = vec![0; 720 * 120 * 4];
            for x in centers {
                for y in 50..64 {
                    for i in (x - 16..x + 16).step_by(2) {
                        let k = (720 * y + i) * 4;
                        data[k..k + 3].fill(255)
                    }
                }
            }
            assert!(
                reader
                    .read(&data, 720, 120, |_, _| panic!())
                    .unwrap()
                    .is_empty()
            );
        }
    }
}
