//! PP-OCRv5 mobile line recognition on HUD title crops.
use crate::screen::{OcrLine, title_glyph, title_key};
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
#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Normal,
    Extended,
    Contrast,
    Compact,
}

struct Hit {
    area: Box2,
    pixels: Vec<u8>,
    text: String,
    confirmed: bool,
    exact: bool,
    pass: Pass,
}
#[derive(Default)]
pub(crate) struct Reader {
    titles: Vec<String>,
    size: (usize, usize),
    hits: Vec<Hit>,
    // Only expose whether a candidate row was located, never unverified text.
    pub(crate) missed_titles: bool,
    pub(crate) draft: bool,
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

// Endpoints determine the pitch. The tolerance intervals for interior
// centres are disjoint, so each can independently take its closest match.
fn title_row(boxes: &[Box2], w: usize, dy: usize, draft: bool) -> Option<Vec<Box2>> {
    for n in if draft { [3, 2] } else { [4, 3] } {
        let mut best = None;
        for (i, first) in boxes.iter().enumerate() {
            for j in i + n - 1..boxes.len() {
                let last = &boxes[j];
                let left = first.cx();
                let pitch = (last.cx() - left) / (n - 1);
                let mut error = (left + last.cx()).abs_diff(w);
                if pitch < w / 9 || pitch > w * 30 / 100 || error > pitch / 4 {
                    continue;
                }
                let mut row = Vec::with_capacity(n);
                for k in 0..n {
                    let target = left + k * pitch;
                    let candidates = match k {
                        0 => &boxes[i..=i],
                        _ if k == n - 1 => &boxes[j..=j],
                        _ => &boxes[i + 1..j],
                    };
                    let Some(p) = candidates
                        .iter()
                        .filter(|p| {
                            p.cx().abs_diff(target) <= pitch / 10
                                && (p.r - p.l) * 10 <= 9 * pitch
                                && p.l > dy / 5
                                && p.r + dy / 5 < w
                        })
                        .min_by_key(|p| p.cx().abs_diff(target))
                    else {
                        break;
                    };
                    error += p.cx().abs_diff(target);
                    row.push(*p);
                }
                if row.len() == n && best.as_ref().is_none_or(|(score, _)| error < *score) {
                    best = Some((error, row));
                }
            }
        }
        if let Some((_, row)) = best {
            return Some(row);
        }
    }
    None
}

struct Band<'a> {
    data: &'a [u8],
    w: usize,
    h: usize,
}
impl Band<'_> {
    // Horizontal transitions of either polarity, in original capture coordinates.
    fn locate(&self, start: usize, end: usize, draft: bool) -> Vec<Vec<Box2>> {
        let (w, h) = (self.w, self.h);
        let mut edges = Vec::with_capacity(end - start);
        let mut columns = vec![0usize; w];
        // Stroke edges grow wider in pixels, but their count does not.
        // Vote across one 1080p pixel so density stays relative to the row.
        let step = ((h + 140) / 280).max(1);
        let intensity = |p: &[u8]| p[0] as i32 + 2 * p[1] as i32 + p[2] as i32;
        for y in start..end {
            let row = &self.data[y * w * 4..(y + 1) * w * 4];
            let mut xs = vec![];
            for (x, p) in row.chunks_exact(4).enumerate() {
                let v = intensity(p);
                if x >= step && (v - intensity(&row[(x - step) * 4..])).abs() >= 180 {
                    columns[x] += 1;
                    xs.push(x)
                }
            }
            edges.push(xs);
        }
        // A bordered card contributes several vertical edges on *every*
        // scanline. Remove those before grouping rows, otherwise they join
        // the icon, title and description into one over-height text line.
        // The narrow cache pass covers three title heights.
        let limit = (h / 4).min((end - start) * 2 / 3);
        for line in &mut edges {
            line.retain(|&x| columns[x] <= limit);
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
            // A 360p title can occupy just six scanlines.
            if dy < h.div_ceil(16).clamp(6, 7).max(h / 22) || dy > h / 4 {
                continue;
            }
            let mut counts = vec![0usize; w];
            for line in &edges[a..b] {
                for &x in line {
                    counts[x] += 1
                }
            }
            let mut boxes = vec![];
            // A full-width punctuation mark can leave a gap of almost
            // one glyph (e.g. 升级：耀光) within a single title.
            for (l, r) in runs((0..w).filter(|&x| counts[x] >= 2.max(dy / 10)), dy) {
                if r - l < dy || counts[l..r].iter().sum::<usize>() < (r - l) * dy / 9 {
                    continue;
                }
                boxes.push(Box2 {
                    l,
                    r,
                    t: start + a,
                    b: start + b,
                });
            }
            if let Some(row) = title_row(&boxes, w, dy, draft) {
                rows.push(row);
            }
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r[0].h()));
        rows
    }

    fn crop(&self, p: Box2, pass: Pass) -> (Vec<u8>, usize, usize) {
        let pad = (p.h() / 5).max(4);
        let l = p.l.saturating_sub(pad);
        let r = (p.r - 1 + pad).min(self.w);
        // Scale the retry margin with the glyphs to keep their relative height
        // in the 48-row input similar across display resolutions.
        let extended = pass == Pass::Extended;
        let margin = if pass == Pass::Compact {
            (p.h() + 1) / 3
        } else if pass == Pass::Contrast {
            4
        } else if p.h() < 7 {
            p.h() / 2 + if extended { pad } else { 0 }
        } else if !extended {
            pad
        } else if pad * 2 >= p.h() {
            // At small sizes the four-pixel border already occupies half
            // the tensor. Retry with more pixels per stroke.
            (p.h() + 3) / 6
        } else {
            pad + (p.h() + 3) / 6
        };
        let t = p.t.saturating_sub(margin);
        let b = (p.b + margin).min(self.h);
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
fn tensor(data: &[u8], w: usize, h: usize, pass: Pass) -> Option<(Vec<f32>, usize)> {
    let scaled = if pass == Pass::Compact {
        (48 * w * 65).div_ceil(h * 100)
    } else {
        (48 * w).div_ceil(h)
    };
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
    // On dark panels, suppress interpolation halos around bright strokes
    // in the wider retry crop. Transform the neutral gray padding consistently.
    let sharpen = pass == Pass::Extended && mean < 64;
    let width = scaled.max(320);
    let mut out = vec![
        match pass {
            Pass::Compact => -0.5,
            _ if sharpen => -0.75,
            _ => 0.,
        };
        3 * 48 * width
    ];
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
                let value = (mix(a) * (1. - v) + mix(b) * v) / 127.5;
                let value = if pass == Pass::Contrast {
                    ((value - 1.) * 4.).clamp(-1., 1.) + 1.
                } else if pass == Pass::Compact {
                    value * value * 0.5
                } else if sharpen {
                    value * value * value * 0.25
                } else {
                    value
                };
                out[(c * 48 + y) * width + x] = value - 1.;
            }
        }
    }
    Some((out, width))
}

#[cfg(test)]
fn decode(scores: &[f32], titles: &[String]) -> Result<Option<String>, String> {
    decode_with_evidence(scores, titles, &mut None, &mut false)
}

fn decode_with_evidence(
    scores: &[f32],
    titles: &[String],
    evidence: &mut Option<String>,
    exact: &mut bool,
) -> Result<Option<String>, String> {
    if scores.is_empty() || scores.len() % N != 0 || scores.len() > N * 128 || KEYS.len() != N {
        return Err("invalid PP-OCRv5 output shape".into());
    }
    let (mut prev, mut text, mut sum, mut count) = (0, String::new(), 0., 0);
    let mut options = Vec::new();
    let mut ambiguous = 0;
    let mut strict = true;
    let mut strong_glyphs = true;
    for row in scores.chunks_exact(N) {
        let (mut id, mut best, mut runner, mut second, mut third) = (0, 0., 0, 0., 0.);
        for (i, &v) in row.iter().enumerate() {
            if !(0.0..=1.0001).contains(&v) {
                return Err("invalid OCR probability".into());
            }
            if v > best {
                third = second;
                second = best;
                runner = id;
                best = v;
                id = i
            } else if v > second {
                third = second;
                second = v;
                runner = i;
            } else if v > third {
                third = v;
            }
        }
        if id != 0 && prev != id {
            if !titles.is_empty() {
                if KEYS[id].trim().is_empty() {
                    prev = id;
                    continue;
                }
                // PP-OCR splits one glyph's probability across e.g. 猪 / 豬 and
                // ! / ！. Combine only these identical readings before applying
                // the usual confidence and separation checks.
                if runner != 0
                    && KEYS[id]
                        .chars()
                        .map(title_glyph)
                        .eq(KEYS[runner].chars().map(title_glyph))
                {
                    best = (best + second).min(1.);
                    second = third;
                    runner = 0;
                }
            }
            strong_glyphs &= best >= 0.80;
            strict &= best >= 0.55 && best - second >= 0.22;
            if !titles.is_empty() {
                let alternate = if best >= 0.95 {
                    id
                } else if runner != 0 && second >= 0.1 && best + second >= 0.95 {
                    ambiguous += 1;
                    runner
                } else {
                    0
                };
                if let (Some(a), Some(b)) =
                    (KEYS[id].chars().next(), KEYS[alternate].chars().next())
                    && a.len_utf8() == KEYS[id].len()
                    && b.len_utf8() == KEYS[alternate].len()
                {
                    options.push((a, b));
                }
            }
            text.push_str(KEYS[id]);
            sum += best;
            count += 1;
        }
        prev = id;
    }
    let s = text.trim();
    // A weak reading never substitutes for an exact match. Keep only a
    // unique dictionary path through well-separated top-two CTC emissions.
    if count >= 4 && options.len() == count && (1..=2).contains(&ambiguous) {
        let mut matches = titles.iter().filter(|t| {
            t.chars().count() == count
                && t.chars().zip(&options).all(|(c, &(a, b))| c == a || c == b)
        });
        if let Some(t) = matches.next()
            && matches.next().is_none()
        {
            *evidence = Some(t.clone());
        }
    }
    if !strict || count < 2 || sum < 0.86 * count as f32 || s.chars().count() < 2 {
        return Ok(None);
    }
    if titles.is_empty() {
        return Ok(Some(s.into()));
    }
    let normalized = title_key(s);
    let s = normalized.as_str();
    if titles.iter().any(|t| t == s) {
        *exact = strong_glyphs && sum >= 0.95 * count as f32;
        return Ok(Some(normalized));
    }
    // A trailing mark can be dropped or added by the model. Exact titles
    // win, and a fallback is safe only for a unique dictionary spelling.
    let bare = s.strip_suffix('!').unwrap_or(s);
    let mut variants = titles
        .iter()
        .filter(|t| t.strip_suffix('!').unwrap_or(t) == bare);
    if let Some(title) = variants.next()
        && variants.next().is_none()
    {
        return Ok(Some(title.clone()));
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
                    ["未末", "土士", "己已", "日目", "人入", "戳戮"]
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

fn title_visible(band: &Band<'_>, hit: &Hit, outer_right: Option<bool>) -> bool {
    let (pixels, width, _) = band.crop(hit.area, hit.pass);
    let (a, b) = (&hit.pixels, pixels);
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let mut close = 0usize;
    let mut total = 0usize;
    let mut count = 0;
    for (i, (a, b)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
        if outer_right.is_some_and(|right| (i % width >= width / 2) != right) {
            continue;
        }
        count += 1;
        let delta = (0..3).map(|i| a[i].abs_diff(b[i]) as usize).sum::<usize>();
        total += delta;
        close += usize::from(delta <= 24);
    }
    if outer_right.is_some() {
        // Both outer halves must survive compression at the tooltip edges.
        close * 100 >= count * 88 && total * 2 <= count * 27
    } else {
        close * 100 >= count * 92 && total <= count * 12
    }
}

impl Reader {
    pub(crate) fn exact_trio(&self) -> bool {
        self.hits.len() == 3 && self.hits.iter().all(|h| h.exact)
    }
    pub(crate) fn set_titles(&mut self, titles: &[String]) {
        self.reset();
        self.titles = titles.iter().map(|s| title_key(s)).collect()
    }
    pub(crate) fn reset(&mut self) {
        self.age = 0;
        self.missed_titles = false;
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
        self.missed_titles = false;
        let old = std::mem::take(&mut self.hits);
        if w < 128 || h < 48 || w.checked_mul(h).and_then(|n| n.checked_mul(4)) != Some(rgba.len())
        {
            return Err("invalid HUD RGBA dimensions".into());
        }
        let band = Band { data: rgba, w, h };
        let reuse = self.size == (w, h) && !old.is_empty() && self.age < 12;
        let mut rows = vec![];
        if reuse {
            let p = old[0].area;
            rows = band.locate(p.t.saturating_sub(p.h()), (p.b + p.h()).min(h), self.draft);
        }
        if rows.is_empty() {
            rows = band.locate(0, h, self.draft);
            self.age = 0
        }
        self.missed_titles = !rows.is_empty();
        'row: for boxes in rows.into_iter().take(3) {
            let mut read_title =
                |i: usize, pass: Pass, weak: &mut Option<Hit>| -> Result<Option<Hit>, String> {
                    let p = boxes[i];
                    let (pixels, cw, ch) = band.crop(p, pass);
                    let prior = old.get(i).filter(|o| {
                        reuse
                            && old.len() == boxes.len()
                            && o.area == p
                            && o.pass == pass
                            && o.pixels == pixels
                    });
                    let mut exact = false;
                    let text = if let Some(o) = prior.filter(|o| o.confirmed) {
                        exact = o.exact;
                        o.text.clone()
                    } else {
                        // Six-pixel strokes lose their antialiasing under gamma 3.
                        let filter = if p.h() < 7 { Pass::Normal } else { pass };
                        let Some((input, n)) = tensor(&pixels, cw, ch, filter) else {
                            return Ok(None);
                        };
                        let scores = infer(&input, n)?;
                        if scores.len() != N * ((n + 3) / 8) {
                            return Err("unexpected PP-OCRv5 sequence length".into());
                        }
                        let mut evidence = None;
                        let Some(s) =
                            decode_with_evidence(&scores, &self.titles, &mut evidence, &mut exact)?
                        else {
                            *weak = evidence.map(|text| Hit {
                                area: p,
                                pixels,
                                text,
                                confirmed: false,
                                exact: false,
                                pass,
                            });
                            return Ok(None);
                        };
                        s
                    };
                    let confirmed = exact || prior.is_some_and(|o| o.text == text);
                    Ok(Some(Hit {
                        area: p,
                        pixels,
                        text,
                        confirmed,
                        exact,
                        pass,
                    }))
                };
            let mut hits = Vec::with_capacity(boxes.len());
            let mut missed = Vec::new();
            for (i, p) in boxes.iter().enumerate() {
                let pass = old
                    .get(i)
                    .filter(|o| reuse && boxes.len() == old.len() && o.area == *p)
                    .map_or(Pass::Normal, |o| o.pass);
                let mut weak = None;
                if let Some(hit) = read_title(i, pass, &mut weak)? {
                    hits.push(hit);
                } else if self.draft || !self.titles.is_empty() {
                    missed.push((i, pass, weak));
                } else {
                    continue 'row;
                }
            }
            // Require a dictionary anchor before retrying gaps. Keep only boxes from this frame.
            if hits.is_empty() {
                continue;
            }
            let mut gaps = 0;
            'gap: for (i, first, weak) in missed {
                let mut support = Vec::from_iter(weak);
                // Only spend a third inference on the last gap. Small glyphs
                // benefit from a denser line, larger ones from stronger edges.
                let extra = if boxes[i].h() <= 18 {
                    Pass::Compact
                } else {
                    Pass::Contrast
                };
                for pass in [Pass::Normal, Pass::Extended, extra] {
                    if pass == first
                        || (pass == extra && (hits.len() + 1 != boxes.len() || boxes[i].h() < 7))
                    {
                        continue;
                    }
                    let mut weak = None;
                    if let Some(hit) = read_title(i, pass, &mut weak)? {
                        hits.insert(i, hit);
                        continue 'gap;
                    }
                    support.extend(weak);
                }
                // Only the final missing title may use two independent crops.
                // Recheck both on every frame, including after a reroll.
                if gaps == 0
                    && hits.len() + 1 == boxes.len()
                    && support.len() >= 2
                    && support.iter().all(|h| h.text == support[0].text)
                {
                    hits.insert(i, support.remove(0));
                    continue 'gap;
                }
                // Preserve a located title's geometry without caching a guess.
                gaps += 1;
                hits.insert(
                    i,
                    Hit {
                        area: boxes[i],
                        text: String::new(),
                        pixels: Vec::new(),
                        confirmed: false,
                        exact: false,
                        pass: Pass::Normal,
                    },
                );
            }
            if self.draft && gaps > 1 {
                continue;
            }
            if !self.draft && gaps > 0 {
                let mut known = hits.iter().filter(|h| !h.text.is_empty());
                let first = known.next().unwrap(); // At least one anchor above.
                if !known.any(|h| h.text != first.text) {
                    break 'row;
                }
            }
            self.hits = hits;
            self.missed_titles = false;
            self.size = (w, h);
            self.age += 1;
            break;
        }
        // A tooltip can hide two titles. Always prefer a newly decoded offer.
        if self.hits.is_empty()
            && !self.draft
            && self.size == (w, h)
            && old.len() >= 3
            && old.iter().all(|o| o.confirmed && !o.pixels.is_empty())
            && (old.iter().any(|o| title_visible(&band,o,None))
                // A centered tooltip can also clip the inner ends of both outer titles.
                || (title_visible(&band,&old[0],Some(false))
                    && title_visible(&band,&old[old.len()-1],Some(true))))
        {
            self.hits = old;
            self.missed_titles = false;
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
    #[test]
    fn two_columns_only_in_draft() {
        let boxes = [215, 385].map(|cx| Box2 {
            l: cx - 30,
            r: cx + 30,
            t: 45,
            b: 60,
        });
        assert!(title_row(&boxes, 600, 15, false).is_none());
        assert_eq!(title_row(&boxes, 600, 15, true).unwrap().len(), 2);
    }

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
    fn weak_paths_require_unique_credible_glyphs() {
        let mut scores = prediction("春夏秋冬");
        let index = |key: &str| KEYS.iter().position(|k| *k == key).unwrap();
        let weak = |scores: &[f32], names: &[&str]| {
            let mut evidence = None;
            let titles = names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            decode_with_evidence(scores, &titles, &mut evidence, &mut false).unwrap();
            evidence
        };
        let title = "春夏秋东";
        assert_eq!(weak(&scores, &[title]), None);
        scores[9 * N + index("冬")] = 0.6;
        scores[9 * N + index("东")] = 0.4;
        assert_eq!(weak(&scores, &[title]), Some(title.into()));
        assert_eq!(weak(&scores, &[title, title]), None);
        assert_eq!(weak(&scores, &[title, "春夏秋冬"]), None);
        scores[9 * N + index("东")] = 0.2;
        assert_eq!(weak(&scores, &[title]), None);
    }

    #[test]
    fn weak_glyph_requires_second_frame_even_with_high_mean() {
        let title = "春夏秋冬天";
        for (confidence, expected) in [(0.76, false), (0.80, true)] {
            let mut scores = prediction(title);
            scores[KEYS.iter().position(|k| *k == "春").unwrap()] = confidence;
            let mut exact = false;
            let decoded =
                decode_with_evidence(&scores, &[title.into()], &mut None, &mut exact).unwrap();
            assert_eq!(decoded.as_deref(), Some(title));
            assert_eq!(exact, expected);
        }
    }

    #[test]
    fn fast_path_requires_confident_exact_dictionary_text() {
        for (text, expected) in [("珠光", true), ("珠光!", false), ("未知", false)] {
            let mut exact = false;
            decode_with_evidence(&prediction(text), &["珠光".into()], &mut None, &mut exact)
                .unwrap();
            assert_eq!(exact, expected);
        }
        assert!(!Reader::default().exact_trio());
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
    fn punctuation_and_localized_confidence() {
        let titles = ["邦!", "罪恶快感", "罪恶快感!", "豪猪", "喂呜"].map(String::from);
        for (raw, want) in [
            ("罪恶快感", "罪恶快感"),
            ("罪恶快感！", "罪恶快感!"),
            ("邦！", "邦!"),
            ("豪豬", "豪猪"),
        ] {
            assert_eq!(
                decode(&prediction(raw), &titles).unwrap().as_deref(),
                Some(want)
            );
        }
        let split = |word: &str, first: &str, second: &str| {
            let mut scores = prediction(word);
            for row in scores.chunks_exact_mut(N) {
                let a = KEYS.iter().position(|s| *s == first).unwrap();
                let b = KEYS.iter().position(|s| *s == second).unwrap();
                if row[a] == 1. {
                    row[a] = 0.53;
                    row[b] = 0.47;
                }
            }
            decode(&scores, &titles).unwrap()
        };
        assert_eq!(split("邦！", "！", "!").as_deref(), Some("邦!"));
        assert_eq!(split("豪猪", "猪", "豬").as_deref(), Some("豪猪"));
        assert_eq!(split("喂呜", "呜", "鸣"), None);
        assert!(decode(&prediction("邦"), &titles).unwrap().is_none());
    }

    #[test]
    fn cautious_repair() {
        let names = vec!["杀戮时间到了".into()];
        assert_eq!(
            decode(&prediction("杀戳时间到了"), &names).unwrap(),
            Some(names[0].clone())
        );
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
        let (x, w) = tensor(&[255, 0, 0, 255], 1, 1, Pass::Normal).unwrap();
        assert_eq!(w, 320);
        assert_eq!((x[0], x[48 * w], x[96 * w], x[48]), (-1., -1., 1., 0.));
    }
    #[test]
    fn retry_margin_scales_with_glyph_height() {
        let band = Band {
            data: &[0; 64 * 128 * 4],
            w: 64,
            h: 128,
        };
        for (height, extra) in [(13, 2), (19, 3), (24, 4), (38, 6)] {
            let area = Box2 {
                l: 16,
                r: 48,
                t: 32,
                b: 32 + height,
            };
            let (_, w, h) = band.crop(area, Pass::Normal);
            let (_, rw, rh) = band.crop(area, Pass::Extended);
            assert_eq!((rw, rh), (w, h + 2 * extra));
        }
    }
    #[test]
    fn tiny_titles_keep_six_scanlines_and_reject_shorter_noise() {
        let (w, h) = (564, 93);
        for height in [5, 6] {
            let mut data = vec![0; w * h * 4];
            for center in [164, 282, 400] {
                for y in 37..37 + height {
                    for x in (center - 10..center + 10).step_by(2) {
                        let i = (y * w + x) * 4;
                        data[i..i + 3].fill(255);
                    }
                }
            }
            let band = Band { data: &data, w, h };
            let rows = band.locate(0, h, false);
            if height == 5 {
                assert!(rows.is_empty());
            } else {
                assert_eq!(rows[0].len(), 3);
                let area = rows[0][1];
                assert_eq!(band.crop(area, Pass::Normal).2, 12);
                assert_eq!(band.crop(area, Pass::Extended).2, 20);
            }
        }
    }
    #[test]
    fn dark_retry_suppresses_interpolated_edges() {
        let pixels = [0, 0, 0, 255, 255, 0, 0, 255];
        let (normal, w) = tensor(&pixels, 2, 1, Pass::Normal).unwrap();
        let (retry, _) = tensor(&pixels, 2, 1, Pass::Extended).unwrap();
        let red = 96 * w;
        assert!(retry[red + 48] < normal[red + 48]);
        assert_eq!(
            (retry[red], retry[red + 95], retry[red + 96]),
            (-1., 1., -0.75)
        );
        let light = [192; 4];
        assert_eq!(
            tensor(&light, 1, 1, Pass::Normal),
            tensor(&light, 1, 1, Pass::Extended)
        );
    }
    #[test]
    fn hover_then_reroll_and_close() {
        let mut r = Reader::default();
        r.set_titles(&["利刃华尔兹".into(), "升级耀光".into()]);
        let mut frame = vec![0u8; 1000 * 180 * 4];
        for cx in [280, 500, 720] {
            for y in 66..83 {
                for x in (cx - 22..cx + 22).step_by(2) {
                    let k = (y * 1000 + x) * 4;
                    frame[k..k + 3].fill(255);
                }
            }
        }
        let read = |r: &mut Reader, frame: &[u8], name: &str| {
            r.read(frame, 1000, 180, |_, width| {
                let mut result = prediction(name);
                result.resize(N * ((width + 3) / 8), 0.);
                Ok(result)
            })
            .unwrap()
            .into_iter()
            .map(|l| l.text)
            .collect::<Vec<_>>()
        };
        let first = read(&mut r, &frame, "利刃华尔兹");
        assert_eq!(first.len(), 3);
        for end in [400, 600] {
            let mut covered = frame.clone();
            for row in covered.chunks_exact_mut(4000) {
                row[..end * 4].fill(0);
            }
            assert_eq!(read(&mut r, &covered, "升级耀光"), first);
            assert!(r.exact_trio() && !r.missed_titles);
        }
        let mut tooltip = frame.clone();
        for row in tooltip.chunks_exact_mut(4000) {
            row[280 * 4..720 * 4].fill(0);
        }
        assert_eq!(read(&mut r, &tooltip, "升级耀光"), first);
        frame.iter_mut().for_each(|v| *v ^= 1);
        assert_eq!(read(&mut r, &frame, "升级耀光"), ["升级耀光"; 3]);
        frame.fill(0);
        assert!(read(&mut r, &frame, "升级耀光").is_empty());
        assert!(!r.missed_titles && r.hits.is_empty());
    }

    #[test]
    fn bordered_titles_survive_both_geometry_passes() {
        for n in [3, 4] {
            let (w, h) = (1000, 180);
            let mut pixels = vec![0u8; w * h * 4];
            let mut dot = |x: usize, y: usize| {
                let k = (y * w + x) * 4;
                pixels[k..k + 3].fill(255);
            };
            for i in 0..n {
                let cx = w / 2 - 110 * (n - 1) + 220 * i;
                for y in 0..h {
                    for dx in [91, 99] {
                        dot(cx - dx, y);
                        dot(cx + dx, y);
                    }
                }
                for y in 66..83 {
                    for dx in (0..44).step_by(2) {
                        dot(cx + dx - 22, y);
                    }
                }
            }
            let mut reader = Reader::default();
            reader.set_titles(&["升级：耀光".into(), "利刃华尔兹".into()]);
            let mut calls = 0;
            for _ in 0..3 {
                let out = reader
                    .read(&pixels, w as u32, h as u32, |_, width| {
                        calls += 1;
                        let mut reply = prediction(if (calls - 1) % n % 2 == 0 {
                            "利刃华尔茲"
                        } else {
                            "升级:耀光"
                        });
                        reply.resize(N * ((width + 3) / 8), 0.);
                        Ok(reply)
                    })
                    .unwrap();
                assert_eq!(out.len(), n);
                assert!(
                    out.iter()
                        .all(|x| matches!(x.text.as_str(), "升级耀光" | "利刃华尔兹"))
                );
            }
            assert_eq!(calls, n);
            assert_eq!(reader.exact_trio(), n == 3);
            assert!(!reader.missed_titles);
            reader.reset();
            // One unreadable card, in any position, retries that slot only.
            for gap in 0..n {
                reader.reset();
                let mut count = 0;
                for _ in 0..3 {
                    let recovered = reader
                        .read(&pixels, w as u32, h as u32, |_, width| {
                            let mut reply = if count == gap {
                                vec![]
                            } else if count == n {
                                prediction("升级:耀光")
                            } else {
                                prediction("利刃华尔兹")
                            };
                            reply.resize(N * ((width + 3) / 8), 0.);
                            count += 1;
                            Ok(reply)
                        })
                        .unwrap();
                    assert_eq!(recovered.len(), n);
                    assert_eq!(recovered[gap].text, "升级耀光");
                    assert_eq!(recovered.iter().filter(|x| x.text == "升级耀光").count(), 1);
                }
                assert_eq!(count, n + 1);
            }
            reader.reset();
            // The first two names both need a different crop. Keep the
            // original slot order even though the last title decoded first.
            let mut calls = 0;
            let recovered = reader
                .read(&pixels, w as u32, h as u32, |_, width| {
                    let mut reply = match calls {
                        0 | 1 => vec![],
                        i if i == n => prediction("升级:耀光"),
                        _ => prediction("利刃华尔兹"),
                    };
                    calls += 1;
                    reply.resize(N * ((width + 3) / 8), 0.);
                    Ok(reply)
                })
                .unwrap();
            assert_eq!(calls, n + 2);
            assert_eq!(recovered.len(), n);
            assert_eq!(recovered[0].text, "升级耀光");
            assert_eq!(recovered[1].text, "利刃华尔兹");
            // A difficult middle slot retries twice, then caches only
            // the successful pass. Stable pixels require no more inference.
            reader.reset();
            let mut count = 0;
            for expected in [n + 2; 3] {
                let row = reader
                    .read(&pixels, w as u32, h as u32, |_, width| {
                        let mut reply = match count {
                            1 => vec![],
                            i if i == n => vec![],
                            i if i == n + 1 => prediction("升级:耀光"),
                            _ => prediction("利刃华尔兹"),
                        };
                        count += 1;
                        reply.resize(N * ((width + 3) / 8), 0.);
                        Ok(reply)
                    })
                    .unwrap();
                assert_eq!(row.len(), n);
                assert_eq!(row[1].text, "升级耀光");
                assert_eq!(count, expected);
            }
            // A changed frame cannot borrow the previous titles.
            pixels.iter_mut().for_each(|p| *p ^= 16);
            let mut unmatched = 0;
            let partial = reader
                .read(&pixels, w as u32, h as u32, |_, width| {
                    unmatched += 1;
                    Ok(vec![0.; N * ((width + 3) / 8)])
                })
                .unwrap();
            assert!(partial.is_empty() && reader.missed_titles);
            assert_eq!(unmatched, n);
            // A second aligned row of descriptions must not become a choice.
            for y in 120..132 {
                pixels.copy_within(4 * w * 66..4 * w * 67, 4 * w * y);
            }
            reader.reset();
            let mut reads = 0;
            let incomplete = reader
                .read(&pixels, w as u32, h as u32, |_, width| {
                    reads += 1;
                    let mut reply = if reads >= n {
                        vec![]
                    } else {
                        prediction("利刃华尔兹")
                    };
                    reply.resize(N * ((width + 3) / 8), 0.);
                    Ok(reply)
                })
                .unwrap();
            assert!(incomplete.is_empty() && reader.missed_titles);
            assert_eq!(reads, n + 2);
            pixels.fill(0);
            let empty = reader
                .read(&pixels, w as u32, h as u32, |_, _| panic!())
                .unwrap();
            assert!(empty.is_empty() && !reader.missed_titles);
        }
    }

    #[test]
    fn death_recap_and_dense_ui_leave_only_centered_titles() {
        let (w, h) = (1689, 280);
        for centers in [
            vec![476, 844, 1212],
            vec![292, 660, 1028, 1396],
            vec![292, 660],
        ] {
            for dense in [false, true] {
                let mut data = vec![0; w * h * 4];
                for y in 121..141 {
                    let mut stroke = |x| data[4 * (y * w + x)..4 * (y * w + x + 1)].fill(255);
                    for &c in &centers {
                        for x in (c - 40..c + 40).step_by(2) {
                            stroke(x);
                        }
                    }
                    if dense {
                        for c in [50, 1638] {
                            for x in (c - 30..c + 30).step_by(2) {
                                stroke(x);
                            }
                        }
                    } else if y < 124 {
                        for x in [19, 28, 36, 45] {
                            stroke(x);
                        }
                    }
                }
                let rows = Band { data: &data, w, h }.locate(0, h, false);
                if centers.len() < 3 {
                    assert!(rows.is_empty());
                    continue;
                }
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].iter().map(|p| p.cx()).collect::<Vec<_>>(), centers);
            }
        }
    }

    #[test]
    fn scaled_strokes_keep_three_and_four_title_centres() {
        for scale in [1, 2, 3, 4] {
            let (w, h) = (1689 * scale, 280 * scale);
            for n in [3, 4] {
                let mut data = vec![0; 4 * w * h];
                let center = |i| w / 2 + i * 368 * scale - (n - 1) * 184 * scale;
                for i in 0..n {
                    for y in 121 * scale..141 * scale {
                        for dx in (0..80).step_by(4) {
                            let at = 4 * (y * w + center(i) + dx * scale - 40 * scale);
                            data[at..at + 8 * scale].fill(255);
                        }
                    }
                }
                let band = Band { w, h, data: &data };
                for (start, end) in [(0, h), (101 * scale, 161 * scale)] {
                    let rows = band.locate(start, end, false);
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0].len(), n);
                    for (i, b) in rows[0].iter().enumerate() {
                        assert!(b.cx().abs_diff(center(i)) <= scale);
                        assert_eq!((b.t, b.h()), (121 * scale, 20 * scale));
                    }
                }
            }
        }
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
