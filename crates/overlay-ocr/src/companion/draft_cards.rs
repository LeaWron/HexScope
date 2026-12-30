use super::{DraftCard, Rect, Row, Tone, layout::Tile};
use crate::screen::{OcrLine, title_key};

// Bench pitch gives a browser width of ~1736 px in the cropped reference.
// Title centers sit at 34%, 51%, 68% across and ~61% down the browser.
pub fn card_band(w: i32, h: i32) -> Rect {
    Rect {
        x: w * 21 / 100,
        y: h * 51 / 100,
        w: w * 60 / 100,
        h: h * 19 / 100,
    }
}

// A single substitution, insertion or deletion after title normalization.
fn near(a: &str, b: &str) -> bool {
    let a: Vec<_> = a.chars().collect();
    let b: Vec<_> = b.chars().collect();
    let (a, b) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    if b.len() < 2 || a.len() > b.len() + 1 {
        return false;
    }
    let i = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    i == b.len() || a[i + 1..] == b[i + usize::from(a.len() == b.len())..]
}

pub fn match_cards(
    cards: &[DraftCard],
    lines: &[OcrLine],
    band: Rect,
    w: i32,
    h: i32,
) -> Option<Vec<(usize, Rect)>> {
    if !(2..=3).contains(&cards.len()) || lines.len() != cards.len() || w <= 0 || h <= 0 {
        return None;
    }
    let titles: Vec<_> = cards.iter().map(|c| title_key(&c.title)).collect();
    for (i, c) in cards.iter().enumerate() {
        if cards[..i].iter().any(|p| p.id == c.id) || titles[..i].contains(&titles[i]) {
            return None;
        }
    }
    let mut row = vec![];
    let mut used = vec![false; cards.len()];
    let mut exact = 0;
    for l in lines {
        if !(l.x >= 0.
            && l.y >= 0.
            && l.width > 0.
            && l.height > 0.
            && l.x + l.width <= 1.001
            && l.y + l.height <= 1.001)
        {
            return None;
        }
        let cx = band.x + ((l.x + l.width / 2.) * band.w as f32).round() as i32;
        let bottom = band.y + ((l.y + l.height) * band.h as f32).round() as i32;
        let key = title_key(&l.text);
        let index = if let Some(i) = titles.iter().position(|s| !s.is_empty() && *s == key) {
            exact += 1;
            Some(i)
        } else {
            let mut hits = titles.iter().enumerate().filter(|(_, s)| near(s, &key));
            let hit = hits.next().map(|(i, _)| i);
            if hits.next().is_some() {
                return None;
            }
            hit
        };
        if let Some(i) = index {
            if used[i] {
                return None;
            }
            used[i] = true;
        }
        row.push((cx, bottom, index));
    }
    row.sort_by_key(|r| r.0);
    let mut missing = used
        .iter()
        .enumerate()
        .filter(|(_, v)| !**v)
        .map(|(i, _)| i);
    let fallback = missing.next();
    if fallback.is_some() {
        // Only infer an intact, centered row with all other names exact.
        if missing.next().is_some()
            || exact + 1 != cards.len()
            || (row[0].0 + row.last()?.0 - w).abs() > w / 16
            || row.iter().any(|r| (r.1 - row[0].1).abs() > h / 35)
            || row
                .windows(2)
                .any(|p| !(w * 14 / 100..=w * 20 / 100).contains(&(p[1].0 - p[0].0)))
            || (row.len() == 3 && (row[0].0 + row[2].0 - 2 * row[1].0).abs() > w / 40)
        {
            return None;
        }
    }
    let width = (w * 172 / 1000)
        .clamp(148, 260)
        .min(row.windows(2).map(|p| p[1].0 - p[0].0 - 8).min()?);
    let height = (h * 66 / 1000).clamp(50, 82);
    let y = (row.iter().map(|r| r.1).max()? + h * 62 / 1000).max(h * 682 / 1000);
    if width <= 0 || y + height > h {
        return None;
    }
    row.into_iter()
        .map(|(cx, _, index)| {
            let x = cx - width / 2;
            if x < 0 || x + width > w {
                return None;
            }
            Some((
                index.or(fallback)?,
                Rect {
                    x,
                    y,
                    w: width,
                    h: height,
                },
            ))
        })
        .collect()
}

// The hovered frame can extend below its neighbours. Find the horizontal
// rim in the existing title capture, sampling the middle half of each card.
pub fn align_rims(placements: &mut [(usize, Rect)], band: Rect, pixels: &[u8], h: i32) {
    for (_, rect) in placements {
        let left = rect.x + rect.w / 4 - band.x;
        let span = rect.w / 2;
        if left < 0 || span == 0 || left + span > band.w {
            continue;
        }
        let estimate = rect.y - band.y;
        let rows = (estimate - h * 40 / 1000).max(0)..estimate.min(band.h);
        let peak = rows
            .filter_map(|y| {
                let start = ((y * band.w + left) * 4) as usize;
                let row = pixels.get(start..start + span as usize * 4)?;
                let sum = row
                    .chunks_exact(4)
                    .map(|p| i32::from(p[0]) + i32::from(p[1]) + i32::from(p[2]))
                    .sum::<i32>();
                Some((sum, y))
            })
            .max();
        if let Some((sum, y)) = peak
            && sum >= span * 3 * 90
        {
            // The bright hover outline has no dark outer bevel.
            let offset = if sum >= span * 3 * 150 { 12 } else { 16 };
            rect.y = band.y + y + (h * offset + 500) / 1000;
        }
    }
}

pub fn card_tiles(cards: &[DraftCard], placements: &[(usize, Rect)], h: i32) -> Vec<Tile> {
    placements
        .iter()
        .filter_map(|&(i, rect)| {
            let card = cards.get(i)?;
            if card.text.is_empty() {
                return None;
            }
            let lines = card
                .text
                .lines()
                .enumerate()
                .map(|(i, text)| Row {
                    tone: if i > 0 {
                        Tone::Reference
                    } else if card.preferred {
                        Tone::Preferred
                    } else {
                        match text.chars().next() {
                            Some('S' | 'A') => Tone::Preferred,
                            Some('B') => Tone::Blue,
                            Some('D') => Tone::LowSample,
                            _ => Tone::Normal,
                        }
                    },
                    text: text.into(),
                })
                .collect();
            Some(Tile {
                rect,
                lines,
                font: Some((h * 26 / 1000).clamp(16, 30)),
                accent: card.preferred,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cards() -> [DraftCard; 3] {
        [(41, "海洋之灾"), (120, "战争之影"), (126, "未来守护者")].map(|(id, title)| DraftCard {
            id,
            title: title.into(),
            preferred: id == 126,
            text: if id == 126 {
                "推荐 · C 48.2%\n#108/173"
            } else {
                "C 47.7%"
            }
            .into(),
        })
    }
    fn line(cx: f32, text: &str) -> OcrLine {
        OcrLine {
            text: text.into(),
            x: cx - 0.05,
            y: 0.44,
            width: 0.1,
            height: 0.2,
        }
    }
    fn three() -> [OcrLine; 3] {
        [
            line(0.78, "战争之影"),
            line(0.21, "海洋之灾"),
            line(0.5, "未来守护者"),
        ]
    }
    #[test]
    fn staggered_rims() {
        let band = card_band(1760, 986);
        let mut pixels = vec![0; (band.w * band.h * 4) as usize];
        let mut placements = [
            (
                0,
                Rect {
                    x: 450,
                    y: 672,
                    w: 260,
                    h: 65,
                },
            ),
            (
                1,
                Rect {
                    x: 750,
                    y: 672,
                    w: 260,
                    h: 65,
                },
            ),
        ];
        for (x, y, value) in [(580, 655, 116), (880, 660, 176)] {
            let start = ((y - band.y) * band.w + x - band.x - 65) as usize * 4;
            pixels[start..start + 130 * 4].fill(value);
        }
        align_rims(&mut placements, band, &pixels, 986);
        assert_eq!(placements[0].1.y, 671);
        assert_eq!(placements[1].1.y, 672);
    }
    #[test]
    fn visual_order_and_bounds() {
        let cards = cards();
        for (w, h) in [(1024, 576), (1280, 720), (1600, 900), (1920, 1080)] {
            let band = card_band(w, h);
            let p = match_cards(&cards, &three(), band, w, h).unwrap();
            assert_eq!(p.iter().map(|r| r.0).collect::<Vec<_>>(), [0, 2, 1]);
            let tiles = card_tiles(&cards, &p, h);
            assert_eq!(
                tiles.iter().map(|t| t.accent).collect::<Vec<_>>(),
                [false, true, false]
            );
            assert!(
                tiles
                    .iter()
                    .all(|t| t.font == Some((h * 26 / 1000).clamp(16, 30)))
            );
            assert!(p.windows(2).all(|r| r[1].1.x - r[0].1.x - r[0].1.w >= 8));
            assert_eq!(
                p[0].1.y,
                band.y + (0.64 * band.h as f32).round() as i32 + h * 62 / 1000
            );
            assert_eq!(tiles[1].lines[0].tone, Tone::Preferred);
            assert_eq!(tiles[1].lines[1].tone, Tone::Reference);
            let two = match_cards(
                &cards[..2],
                &[line(0.36, "战争之影"), line(0.64, "海洋之灾")],
                band,
                w,
                h,
            )
            .unwrap();
            assert_eq!((two[0].0, two[1].0), (1, 0));
            for result in [p, two] {
                assert!(
                    result
                        .windows(2)
                        .all(|pair| pair[0].1.x + pair[0].1.w < pair[1].1.x)
                );
                for (_, r) in result {
                    assert!(
                        r.x >= 0
                            && r.x + r.w <= w
                            && r.y > band.y + (band.h as f32 * 0.64).round() as i32
                            && r.y + r.h <= h
                    );
                }
            }
        }
    }
    #[test]
    fn correction_and_inference() {
        let cards = cards();
        let check = |lines: &[OcrLine]| match_cards(&cards, lines, card_band(1280, 720), 1280, 720);
        let mut lines = three();
        lines[2].text = "未耒守护者".into();
        assert_eq!(check(&lines).unwrap()[1].0, 2);
        lines[2].text = "未识别".into();
        assert_eq!(check(&lines).unwrap()[1].0, 2);
        assert!(check(&lines[..2]).is_none());
        lines[2].y = 0.05;
        assert!(check(&lines).is_none());
        lines[2] = line(0.4, "未识别");
        assert!(check(&lines).is_none());
        lines[2] = line(0.5, "战争之影");
        assert!(check(&lines).is_none());
        lines[2] = line(0.5, "战争之景");
        assert!(check(&lines).is_none());
    }
}
