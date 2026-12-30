// Only orthographic variants observed in the zh_CN recognition vocabulary.
// Similar-looking but different words (e.g. 鸣/呜) must stay distinct.
pub(crate) fn title_glyph(c: char) -> char {
    match c {
        '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap(),
        '茲' => '兹',
        '豬' => '猪',
        '疊' => '叠',
        '強' => '强',
        '別' => '别',
        '奧' => '奥',
        '黃' => '黄',
        '麵' => '面',
        '弾' | '彈' => '弹',
        '瀕' => '濒',
        '脈' => '脉',
        '呑' => '吞',
        '惡' => '恶',
        '嗚' => '呜',
        _ => c,
    }
}

/// Match the same localized title in the OCR vocabulary and the game dictionary.
/// The mode has both 罪恶快感 and 罪恶快感！ with different IDs.
pub fn title_key(s: &str) -> String {
    s.chars()
        .map(title_glyph)
        .filter(|c| {
            !c.is_whitespace() && !"，。、「」『』【】《》…·—–‘’“”?.,:;()[]-'\"".contains(*c)
        })
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[derive(Debug, Clone)]
pub struct OcrLine {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Hint {
    pub id: i64,
    pub selected: bool,
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub preferred: bool,
}

#[cfg(windows)]
#[path = "native.rs"]
mod native;
#[cfg(windows)]
pub(crate) use native::{capture_band_pixels, recognize_draft_rgba};
#[cfg(windows)]
pub use native::{Screen, choice_button, recognize_rgba};

#[cfg(not(windows))]
mod unavailable {
    use super::*;
    const ERROR: &str = "仅 Windows 支持本地识别和浮条";
    pub struct Screen;
    impl Screen {
        pub fn new() -> Self {
            Self
        }
        pub fn capture(&mut self) -> Result<Vec<OcrLine>, String> {
            Err(ERROR.into())
        }
        pub fn exact_trio(&self) -> bool {
            false
        }
        pub fn shop_open(&self) -> Option<bool> {
            None
        }
        pub fn capture_band(&mut self) -> Result<(Vec<OcrLine>, f32), String> {
            Err(ERROR.into())
        }
        pub fn present(&mut self, _: &[Hint]) -> Result<(), String> {
            Err(ERROR.into())
        }
        pub fn set_titles(&mut self, _: &[String]) {}
        pub fn clear(&mut self) {}
        pub fn take_clicked_hint(&mut self) -> Option<i64> {
            None
        }
    }
    pub fn recognize_rgba(_: u32, _: u32, _: &[u8]) -> Result<Vec<OcrLine>, String> {
        Err(ERROR.into())
    }
}
#[cfg(not(windows))]
pub use unavailable::*;
impl Default for Screen {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(windows, test))]
fn game(path: &[u16]) -> bool {
    let Some(name) = path.rsplit(|c| *c == 92).next() else {
        return false;
    };
    String::from_utf16_lossy(name).eq_ignore_ascii_case("League of Legends.exe")
}
pub(crate) fn rgba_len(w: i32, h: i32) -> Option<usize> {
    usize::try_from(w)
        .ok()?
        .checked_mul(usize::try_from(h).ok()?)?
        .checked_mul(4)
}
fn crop(w: i32, h: i32) -> Option<[i32; 4]> {
    if w <= 0 || h <= 0 {
        return None;
    }
    // Center the four-card band even on ultrawide clients.
    // Preserve both outer titles when four card pitches exceed 88% of a narrow client.
    let cards = (i64::from(h) * 4 * 368 / 1080).min(i64::from(w)) as i32;
    let width = (w.checked_mul(88)? / 100)
        .max(cards)
        .min(h.checked_mul(16)? / 10);
    let height = h.checked_mul(26)? / 100;
    // Reader accepts glyphs up to a quarter-band high. Allow two glyph
    // heights for a padded six-scanline title at each of three centres.
    let pitch = h.checked_mul(368)? / 1080;
    if height / 4 < 12 || pitch < 48 || width - 2 * pitch < 48 {
        return None;
    }
    let y = h.checked_mul(29)? / 100;
    u32::try_from(rgba_len(w, y + height - shop_top(h))?).ok()?;
    Some([(w - width) / 2, y, width, height])
}
#[cfg(any(windows, test))]
fn horizontal_scale(w: i32, h: i32) -> Option<f32> {
    let width = crop(w, h)?[2];
    // Narrow clients keep the height-relative card pitch even if the band
    // reaches the window edges. Ultrawide clients use the centred band.
    Some(if i64::from(w) * 9 < i64::from(h) * 16 {
        h as f32 * 16. / (w as f32 * 9.)
    } else {
        width as f32 / (w * 88 / 100) as f32
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_name() {
        for (p, ok) in [
            (r"C:\Game\League of Legends.EXE", true),
            (r"C:\LeagueClient.exe", false),
            (r"C:\XLeague of Legends.exe", false),
        ] {
            assert_eq!(game(&p.encode_utf16().collect::<Vec<_>>()), ok)
        }
    }
    #[test]
    fn small_titles() {
        assert!(crop(512, 288).is_some());
        for (w, h) in [
            (0, 288),
            (512, 0),
            (512, 160),
            (200, 288),
            (i32::MAX, i32::MAX),
            (100000, 100000),
        ] {
            assert!(crop(w, h).is_none());
        }
    }
    #[test]
    fn bounded() {
        for (w, h) in [(1280, 720), (3440, 1440), (1024, 768)] {
            let [x, y, a, b] = crop(w, h).unwrap();
            assert!(
                x >= 0 && x + a <= w && y > 0 && y + b < h * 6 / 10 && (2 * x + a - w).abs() <= 1
            )
        }
        assert_eq!(crop(1280, 1024).unwrap()[2], 1280);
        assert_eq!(crop(1920, 1440).unwrap()[2], 1920);
        assert_eq!(horizontal_scale(1280, 1024), Some(64. / 45.));
        assert_eq!(horizontal_scale(1920, 1440), Some(4. / 3.));
        assert_eq!(horizontal_scale(1920, 1080), Some(1.));
        assert_eq!(horizontal_scale(5120, 1440), Some(2304. / 4505.));
        assert!(horizontal_scale(0, 0).is_none());
        assert!(crop(0, 0).is_none())
    }
    #[cfg(not(windows))]
    #[test]
    fn unsupported() {
        assert!(Screen::new().capture().is_err());
        assert!(Screen::new().present(&[]).is_err());
        assert!(recognize_rgba(1, 1, &[0; 4]).is_err())
    }
}

#[cfg(any(windows, test))]
const LIFETIME: std::time::Duration = crate::CHOICE_TTL;

#[cfg(any(windows, test))]
fn layout(w: i32, h: i32, hints: &[Hint], i: usize) -> Option<(i32, i32)> {
    let center = |v: &Hint| (v.x * w as f32).round() as i32;
    let x = center(&hints[i]);
    let gap = (h / 120).max(4);
    let mut width = w.min(h * 2) / 5;
    for (j, b) in hints.iter().enumerate() {
        if !(0.0..=1.0).contains(&b.x) {
            return None;
        }
        if i != j {
            width = width.min((center(b) - x).abs() - gap);
        }
    }
    width = width.min(2 * x).min(2 * (w - x));
    (width >= 40).then_some((x - width / 2, width))
}

#[cfg(any(windows, test))]
fn bar_top(h: i32, y: f32, height: i32) -> Option<i32> {
    let bottom = (y * h as f32).round() as i32;
    (bottom >= height && bottom <= h).then_some(bottom - height)
}

#[cfg(any(windows, test))]
struct BadgeRow {
    left: Vec<i32>,
    width: i32,
    font: i32,
}

#[cfg(any(windows, test))]
fn badge_row(
    w: i32,
    h: i32,
    hints: &[Hint],
    dpi: u32,
    style: crate::companion::GameStyle,
) -> Option<BadgeRow> {
    let gap = (h / 120).max(4);
    let mut width = (0..hints.len())
        .map(|i| layout(w, h, hints, i).map(|p| p.1))
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .min()?;
    width = width.min(h * (if hints.len() == 4 { 254 } else { 304 }) / 1080);
    let mut font = (h / 39).min(width / 12);
    let bottom = hints
        .iter()
        .map(|b| (b.y * h as f32).round() as i32)
        .min()?;
    let lines = hints.iter().map(|b| b.text.lines().count() as i32).max()?;
    // Keep the whole row above the cards, including optional personal statistics.
    let margin = if lines > 5 { 1 } else { gap / 2 };
    while font > 0 && badge_height(font, lines) > bottom - margin {
        font -= 1;
    }
    if font == 0 || lines == 0 {
        return None;
    }
    let (_, _, panel) = crate::companion::choice_metrics(w, h, dpi, hints.len());
    let hud_x = ((w - panel) as f32 * (style.x as f32 / 10000.)).round() as i32;
    let hud_y = (h as f32 * (style.y as f32 / 10000.)).round() as i32;
    let (start, end) = if hud_y >= bottom {
        (0, w)
    } else if hud_x <= w - hud_x - panel {
        (hud_x + panel + gap, w)
    } else {
        (0, hud_x - gap)
    };
    let centers: Vec<_> = hints
        .iter()
        .map(|b| (b.x * w as f32).round() as i32)
        .collect();
    let n = centers.len() as i32;
    // Preserve OCR centers unless that would squeeze a line below twelve em.
    let centered = 2 * (centers[0] - start).min(end - centers.last()?);
    // On narrow clients keep three cards centred if the HUD's minimum
    // 12 px type still fits. Otherwise shift only as far as necessary.
    let min_font = if n == 3 { 12.min(font) } else { font - 1 };
    let preferred = if centered >= 12 * min_font {
        centered
    } else {
        12 * font
    };
    width = width.min(preferred).min((end - start + gap) / n - gap);
    // Keep the outer badge on its own side of the midpoint between cards.
    if centers.len() >= 2 {
        let last = centers.len() - 1;
        let left = centers[0] - start + (centers[1] - centers[0]) / 2;
        let right = end - centers[last] + (centers[last] - centers[last - 1]) / 2;
        if left.min(right) > gap {
            width = width.min(2 * (left.min(right) - gap));
        }
    }
    if width < 12 {
        return None;
    }
    font = font.min((width / 12).max(6));
    let mut next = start;
    let left = centers
        .into_iter()
        .enumerate()
        .map(|(i, x)| {
            let last = end + gap - (n - i as i32) * (width + gap);
            let x = (x - width / 2).clamp(next, last);
            next = x + width + gap;
            x
        })
        .collect();
    Some(BadgeRow { left, width, font })
}

#[cfg(any(windows, test))]
pub(crate) fn wrap_line(mut text: &str, limit: i32, cost: impl Fn(char) -> i32) -> Vec<&str> {
    let mut lines = Vec::new();
    let edge = |c: char| c == '·' || c.is_whitespace();
    let separated = text.contains('·');
    if separated {
        text = text.trim_matches(edge);
    }
    while !text.is_empty() {
        let mut used = 0;
        let mut end = text.len();
        for (i, ch) in text.char_indices() {
            used += cost(ch);
            if i > 0 && used > limit {
                end = i;
                break;
            }
        }
        if separated && end < text.len() {
            // Keep the next metric together when the break falls inside it.
            if !text[end..].trim_start().starts_with('·')
                && let Some(dot) = text[..end].rfind('·')
            {
                end = dot;
            }
            lines.push(text[..end].trim_end_matches(edge));
            text = text[end..].trim_start_matches(edge);
        } else {
            lines.push(&text[..end]);
            text = &text[end..];
        }
    }
    if lines.is_empty() {
        lines.push("");
    }
    lines
}

#[cfg(any(windows, test))]
fn fit_badge(text: &str, width: i32, height: i32, font: i32) -> Option<(String, i32, i32)> {
    for px in (1..=font).rev() {
        let mut out = String::new();
        for (i, line) in text.lines().enumerate() {
            if i > 0 {
                out.push('\n')
            }
            let lines = wrap_line(line, (width - 10) * 10, |ch| {
                if ch.is_ascii() { 6 * px } else { 10 * px }
            });
            out.push_str(&lines.join("\n"));
        }
        let size = badge_height(px, out.lines().count() as i32);
        if size <= height {
            return Some((out, px, size));
        }
    }
    None
}

#[cfg(any(windows, test))]
fn badge_height(font: i32, lines: i32) -> i32 {
    // Denser combination rows still accommodate the 1.2 em heading.
    let line = if lines > 5 {
        font * 4 / 3
    } else {
        font * 3 / 2
    };
    line * lines + font / 2
}

#[cfg(test)]
mod placement {
    use super::*;
    #[test]
    fn badge_breaks_between_metrics() {
        let text = "第2轮: C #111 · 选5.4% · 胜44.2%(-1.5%)";
        for width in 230..=310 {
            let (out, _, _) = fit_badge(text, width, 182, 20).unwrap();
            assert!(
                out.lines()
                    .all(|s| !s.is_empty() && s == s.trim_matches([' ', '·']))
            );
            assert_eq!(
                out.split([' ', '·', '\n']).collect::<String>(),
                text.split([' ', '·']).collect::<String>()
            );
        }
        assert_eq!(
            fit_badge(text, 280, 182, 20).unwrap().0,
            "第2轮: C #111 · 选5.4%\n胜44.2%(-1.5%)"
        );
    }
    #[test]
    fn wrapped_card_content() {
        let text = "推荐\n第2轮 胜率 53.4% (+2.2%) 整局 #7 配 长名称海克斯";
        for w in [254, 304] {
            let (out, _, height) = fit_badge(text, w, 182, 24).unwrap();
            assert!(height <= 182 && out.lines().count() > 2);
            assert_eq!(out.replace('\n', ""), text.replace('\n', ""));
        }
    }
    const SIZES: &[(i32, i32)] = &[
        (1280, 720),
        (1280, 800),
        (1280, 1024),
        (1920, 1440),
        (1600, 1200),
        (2560, 2048),
        (1920, 1080),
        (1920, 1200),
        (2560, 1440),
        (2560, 1600),
        (3840, 2160),
        (3440, 1440),
        (5120, 1440),
        (3840, 1600),
        (5120, 2880),
        (6016, 3384),
        (7680, 4320),
        (7680, 4800),
        (15360, 8640),
        (17280, 9720),
    ];

    #[test]
    fn hires_geometry() {
        use crate::companion::{
            Frame, Mode, Row,
            layout::{Position, plan},
        };
        use std::fmt::Write;
        let mut out = "w h scale_pct dpi cards lines slot cx card_top x y width height font panel_x panel_y panel_w panel_h panel_font crop_x crop_y crop_w crop_h".replace(' ',"\t");
        out.push('\n');
        for &(w, h) in SIZES {
            let [ax, ay, aw, ah] = crop(w, h).unwrap();
            let pitch = 368. * h as f32 / (1080. * w as f32);
            assert!((0.115..=0.26).contains(&(pitch / horizontal_scale(w, h).unwrap())));
            assert_eq!(rgba_len(aw, ah), Some(aw as usize * ah as usize * 4));
            assert!(ax >= 0 && ay >= 0 && ax + aw <= w && ay + ah <= h);
            for pct in [100, 125, 150, 175, 200, 250, 300] {
                let dpi = pct * 96 / 100;
                for n in [3, 4] {
                    let f = Frame {
                        mode: Mode::Game,
                        title: "选卡 · 第1轮".into(),
                        choice_ids: vec![1; n],
                        rows: vec![Row::default(); 8],
                        ..Default::default()
                    };
                    let p = plan(&f, &Position::default(), w, h, dpi).unwrap();
                    let r = p.tiles[0].rect;
                    let ph = h - p.limits.1;
                    assert_eq!(r.x, (p.limits.0 as f32 * 0.98).round() as i32);
                    assert!((0..=(p.limits.1 as f32 * 0.058).round() as i32).contains(&r.y));
                    assert!(r.x + r.w <= w && r.y + ph <= h);
                    assert!(p.tiles[0].lines[0].text.contains("第1轮"));
                    let bottom = if n == 3 { 182 } else { 170 };
                    let card_top = ((bottom + 10) * h + 540) / 1080;
                    // Ultrawide HUDs can extend below the card tops in the side gutter.
                    let card_right = w / 2 + (n as i32 * 184 + 6) * h / 1080;
                    assert!(
                        r.y + ph < card_top || r.x > card_right,
                        "{w} {h} {dpi} {n} {r:?} {card_top}"
                    );
                    for lines in [5, 6, 7, 8, 9] {
                        let hints: Vec<_> = (0..n)
                            .map(|i| Hint {
                                id: i as i64,
                                selected: false,
                                x: 0.5
                                    + (6. + (i as f32 - (n - 1) as f32 / 2.) * 368.) * h as f32
                                        / (1080. * w as f32),
                                y: bottom as f32 / 1080.,
                                text: "首选\n本轮选取2.42%\n本轮胜率45.71%\n159760场\n总胜率46.08%"
                                    .to_owned()
                                    + &"\n组合胜率50%".repeat(lines - 5),
                                preferred: i == 1,
                            })
                            .collect();
                        let row = badge_row(w, h, &hints, dpi, Default::default()).unwrap();
                        let height = badge_height(row.font, lines as i32);
                        let y = bar_top(h, hints[0].y, height).unwrap();
                        assert!(y >= 0 && y + height < card_top && row.width >= 12 * row.font);
                        assert!(row.font >= 9);
                        let mut end = -h / 120;
                        for (i, &x) in row.left.iter().enumerate() {
                            let cx = (hints[i].x * w as f32).round() as i32;
                            assert!(x >= end + h / 120 && x + row.width + h / 120 <= r.x);
                            assert!(
                                (x + row.width / 2 - cx).abs() < 184 * h / 1080,
                                "{w} {h} {n} {lines} {x} {} {cx}",
                                row.width
                            );
                            if n == 3 {
                                assert_eq!(x + row.width / 2, cx, "{w} {h} {pct} {lines}");
                            }
                            end = x + row.width;
                            writeln!(out,"{w}\t{h}\t{pct}\t{dpi}\t{n}\t{lines}\t{}\t{cx}\t{card_top}\t{x}\t{y}\t{}\t{height}\t{}\t{}\t{}\t{}\t{ph}\t{}\t{ax}\t{ay}\t{aw}\t{ah}",i+1,row.width,row.font,r.x,r.y,r.w,p.font).unwrap();
                        }
                    }
                }
            }
        }
        if let Some(path) = std::env::var_os("HEXSCOPE_LAYOUT_TSV") {
            std::fs::write(path, out).unwrap();
        }
    }
    #[test]
    fn above_cards() {
        for (w, h) in [
            (640, 480),
            (960, 540),
            (1280, 720),
            (1920, 1080),
            (2560, 1440),
            (3440, 1440),
            (3840, 2160),
        ] {
            for n in [3, 4] {
                for dpi in [96, 144, 192] {
                    for lines in [5, 7] {
                        let hints: Vec<_> = (0..n)
                            .map(|i| Hint {
                                id: i as i64,
                                selected: false,
                                x: 0.5
                                    + (6. + (i as f32 - (n - 1) as f32 / 2.) * 368.) * h as f32
                                        / (1080. * w as f32),
                                y: 182. / 1080.,
                                text: "本轮胜率100.00%\n".repeat(lines),
                                preferred: i == 1,
                            })
                            .collect();
                        let row = badge_row(w, h, &hints, dpi, Default::default()).unwrap();
                        let gap = (h / 120).max(4);
                        let panel = crate::companion::choice_metrics(w, h, dpi, hints.len()).2;
                        let hud_left = ((w - panel) as f32 * 0.98).round() as i32;
                        let mut end = -gap;
                        let height = badge_height(row.font, lines as i32);
                        let top = bar_top(h, hints[0].y, height).unwrap();
                        assert!(top >= 0 && top + height < 192 * h / 1080);
                        for &x in &row.left {
                            assert!(x >= end + gap && x + row.width + gap <= hud_left);
                            end = x + row.width;
                        }
                        if (w, h, dpi, n, lines) == (1920, 1080, 96, 3, 5) {
                            assert_eq!(row.left, [471, 839, 1207]);
                            assert_eq!((row.width, row.font, top, height), (254, 21, 17, 165));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn clear_of_neighbors_and_titles() {
        for (w, h) in [
            (640, 360),
            (800, 600),
            (1920, 1080),
            (3840, 2160),
            (5120, 1440),
        ] {
            for pitch in [0.115, 0.13, 0.19, 0.23, 0.26] {
                let hints: Vec<_> = (0..4)
                    .map(|i| Hint {
                        id: i as i64,
                        selected: false,
                        x: 0.5 + (i as f32 - 1.5) * pitch,
                        y: 0.44,
                        text: String::new(),
                        preferred: false,
                    })
                    .collect();
                let mut end = -4;
                for i in 0..4 {
                    let (x, width) = layout(w, h, &hints, i).unwrap();
                    assert!(x >= end + 4 && x + width <= w);
                    let font = (h / 39).min(width / 13).max(6);
                    for lines in [4, 5] {
                        let height = (font * 3 / 2) * lines + font / 2;
                        assert!(bar_top(h, 0.29, height).is_some());
                    }
                    end = x + width;
                }
                for y in [0.29, 0.44, 0.55, 0.62] {
                    let pos = bar_top(h, y, h / 6).unwrap();
                    assert_eq!(pos + h / 6, (y * h as f32).round() as i32);
                }
            }
        }
    }
}
#[cfg(any(windows, test))]
fn remaining(age: std::time::Duration) -> Option<std::time::Duration> {
    LIFETIME.checked_sub(age).filter(|v| !v.is_zero())
}
#[test]
fn independent_expiry() {
    use std::time::Duration as D;
    let ms = D::from_millis;
    assert_eq!(remaining(ms(1999)), Some(ms(1)));
    assert_eq!(remaining(ms(2000)), None);
    assert_eq!(remaining(ms(3000)), None);
    assert_eq!(remaining(D::ZERO), Some(LIFETIME));
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct Pipeline {
    reader: crate::reader::Reader,
    engine: std::cell::OnceCell<Result<crate::inference::Engine, String>>,
}
#[cfg(any(windows, test))]
impl Pipeline {
    fn set_titles(&mut self, titles: &[String]) {
        self.reader.set_titles(titles);
        // This is the bound hero's worker, before the first frame timestamp.
        // Move library verification and model loading out of the frame budget.
        if !titles.is_empty() {
            self.engine.get_or_init(crate::inference::Engine::new);
        }
    }
    fn read(&mut self, w: u32, h: u32, pixels: &[u8]) -> Result<Vec<OcrLine>, String> {
        let engine = &mut self.engine;
        self.reader
            .read(pixels, w, h, |input, width| {
                // Generic callers without a game vocabulary still load lazily.
                engine.get_or_init(crate::inference::Engine::new);
                engine
                    .get_mut()
                    .unwrap()
                    .as_mut()
                    .map_err(|e| e.clone())?
                    .infer(input, width)
            })
            .map_err(|e| match e.as_str() {
                "invalid PP-OCRv5 output shape" | "unexpected PP-OCRv5 sequence length" => {
                    "模型输出与字典不匹配".into()
                }
                _ => e,
            })
    }
}

#[test]
fn original_color_and_order() {
    let mut p = [10, 20, 160, 0, 1, 2, 3, 0];
    assert!(crate::capture::rgba(
        &mut p,
        crate::companion::Rect {
            w: 2,
            h: 1,
            ..Default::default()
        },
        &[],
    ));
    assert_eq!(p, [160, 20, 10, 255, 3, 2, 1, 255]);
    let mut pipe = Pipeline::default();
    pipe.set_titles(&[]);
    assert!(pipe.read(128, 48, &[0; 128 * 48 * 4]).unwrap().is_empty());
    assert!(pipe.engine.get().is_none());
    pipe.set_titles(&["台风".into()]);
    assert!(pipe.engine.get().is_some());
    pipe.reader.reset();
    assert!(pipe.engine.get().is_some());
}

// A title miss alone does not prove a pick. Compare sparse RGB samples
// above and below each title with the last visible card faces. Never retain
// the screen image, and discard the samples with the capture target.
#[cfg(any(windows, test))]
#[derive(Default)]
struct CardFace {
    patches: Vec<Vec<(usize, [u8; 3])>>,
    retained: bool,
}
#[cfg(any(windows, test))]
impl CardFace {
    fn update(&mut self, w: usize, h: usize, pixels: &[u8], lines: &[OcrLine]) {
        self.retained = false;
        if lines.is_empty() {
            self.retained = self.patches.iter().any(|patch| {
                let matching = patch
                    .iter()
                    .filter(|(at, rgb)| {
                        pixels
                            .get(*at..*at + 3)
                            .is_some_and(|p| p.iter().zip(rgb).all(|(a, b)| a.abs_diff(*b) <= 16))
                    })
                    .count();
                matching * 2 >= patch.len()
            });
            return;
        }
        self.patches.clear();
        if !matches!(lines.len(), 3 | 4) {
            return;
        }
        let center = |l: &OcrLine| l.x + l.width * 0.5;
        let pitch = lines
            .windows(2)
            .map(|p| (center(&p[1]) - center(&p[0])).abs())
            .reduce(f32::min)
            .unwrap();
        for l in lines {
            let mut patch = vec![];
            for y in 1..16 {
                let v = y as f32 / 16.;
                if v >= l.y - 0.06 && v <= l.y + l.height + 0.06 {
                    continue;
                }
                for x in -5..=5 {
                    let u = center(l) + pitch * x as f32 * 0.055;
                    if !(0.0..1.0).contains(&u) {
                        continue;
                    }
                    let at = 4 * ((v * h as f32) as usize * w + (u * w as f32) as usize);
                    patch.push((at, [pixels[at], pixels[at + 1], pixels[at + 2]]));
                }
            }
            self.patches.push(patch);
        }
    }
}
#[test]
fn missing_titles_require_face_change() {
    let mut face = CardFace::default();
    let row = [0.3, 0.5, 0.7].map(|x| OcrLine {
        text: "甲乙".into(),
        x: x - 0.06,
        y: 0.5,
        width: 0.12,
        height: 0.12,
    });
    let mut pixels = vec![30u8; 400 * 100 * 4];
    face.update(400, 100, &pixels, &row);
    pixels[49 * 1600..63 * 1600].fill(230);
    for _ in 0..2 {
        face.update(400, 100, &pixels, &[]);
        assert!(face.retained);
    }
    pixels.fill(140);
    face.update(400, 100, &pixels, &[]);
    assert!(!face.retained);
}

// Capture the title area above the OCR band as well as both outer rails.
fn shop_top(height: i32) -> i32 {
    height / 7
}

pub fn detect_shop_open(width: i32, height: i32, rgba: &[u8]) -> bool {
    if rgba_len(width, height) != Some(rgba.len()) {
        return false;
    }
    let Some([_, y, _, h]) = crop(width, height) else {
        return false;
    };
    let row = width as usize * 4;
    shop_strip(
        height,
        width,
        &rgba[shop_top(height) as usize * row..(y + h) as usize * row],
    )
}

fn shop_strip(height: i32, width: i32, data: &[u8]) -> bool {
    let Some([_, y, _, h]) = crop(width, height) else {
        return false;
    };
    let header = y - shop_top(height);
    if rgba_len(width, header + h) != Some(data.len()) {
        return false;
    }
    let [height, w, header, h] = [height, width, header, h].map(i64::from);
    let pixel = |x: i64, y: i64| {
        let at = (4 * (y * w + x)) as usize;
        (data[at], data[at + 1], data[at + 2])
    };
    let sample = |x, i: i64| pixel(x, header + (i * 2 + 1) * h / 24);
    let teal = |(r, g, b): (u8, u8, u8)| r < 35 && g < 80 && b < 100 && g > r + 8 && b > g;
    let rail = |x| {
        let mut hits = 0;
        for i in 0..12 {
            let (r, g, b) = sample(x, i);
            if (70..=195).contains(&r)
                && r > g
                && g > b.saturating_add(8)
                && r > b.saturating_add(28)
            {
                hits += 1
            } else if i - hits >= 3 {
                return false;
            }
        }
        hits >= 9
    };
    let panel = |x| (0..12).filter(|&i| teal(sample(x, i))).count() >= 8;
    let span = height * 96 / 100;
    let inset = height / 100;
    (0..w - span).any(|left| {
        rail(left)
            && (left + span..w.min(left + height * 106 / 100)).any(|right| {
                if !rail(right) {
                    return false;
                }
                // Vote across both margins and the interior. A build tree or tooltip
                // can cover individual columns, or the title when dragged upwards.
                let col = |k: i64| left + (right - left) * k / 16;
                let margins = [
                    left + inset,
                    left + 2 * inset,
                    right - inset,
                    right - 2 * inset,
                ]
                .into_iter()
                .filter(|&x| panel(x))
                .count();
                if margins < 2 {
                    return false;
                }
                let interior = [1, 4, 6, 10, 12, 14, 15]
                    .into_iter()
                    .filter(|&k| panel(col(k)))
                    .count();
                let title = (0..12).any(|i| {
                    (1..16)
                        .filter(|&k| teal(pixel(col(k), header * i / 12)))
                        .count()
                        >= 10
                });
                interior >= 3 && margins + interior + usize::from(title) >= 7
            })
    })
}

#[test]
fn shop_extreme_height() {
    for height in [22_369_622, i32::MAX] {
        assert!(!shop_strip(height, 640, &[]));
    }
}

#[test]
fn shop_geometry() {
    for (w, h) in [
        (1280, 720),
        (1920, 1080),
        (2560, 1440),
        (3840, 2160),
        (3440, 1440),
    ] {
        for left in [0, (w - h) / 2, w - h - 1] {
            let mut data = vec![0; rgba_len(w, h).unwrap()];

            for y in h / 4..h * 3 / 5 {
                for x in left..=left + h {
                    let at = ((y * w + x) * 4) as usize;
                    data[at..at + 3].copy_from_slice(
                        if x == left + h - h / 100 || (x - left - h * 3 / 4).abs() < h / 30 {
                            &[250, 240, 150]
                        } else if x == left || x == left + h {
                            &[120, 100, 63]
                        } else {
                            &[6, 26, 35]
                        },
                    );
                }
            }
            assert!(detect_shop_open(w, h, &data));
            assert!(!detect_shop_open(w, h, &data[1..]));
        }
    }
}
