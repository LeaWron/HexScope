#[derive(Debug, Clone)]
pub struct OcrLine {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
#[derive(Debug, Clone)]
pub struct Hint {
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub preferred: bool,
}

#[cfg(windows)]
#[path = "native.rs"]
mod native;
#[cfg(windows)]
pub use native::{Screen, recognize_rgba};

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
        pub fn capture_band(&mut self) -> Result<(Vec<OcrLine>, f32), String> {
            Err(ERROR.into())
        }
        pub fn present(&mut self, _: &[Hint]) -> Result<(), String> {
            Err(ERROR.into())
        }
        pub fn set_titles(&mut self, _: &[String]) {}
        pub fn clear(&mut self) {}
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
#[cfg(any(windows, test))]
fn crop(w: i32, h: i32) -> Option<[i32; 4]> {
    if !(640..=16384).contains(&w) || !(360..=8640).contains(&h) {
        return None;
    }
    // Center the four-card band even on ultrawide clients.
    let width = (w * 88 / 100).min(h * 16 / 10);
    Some([(w - width) / 2, h * 29 / 100, width, h * 26 / 100])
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
    fn bounded() {
        for (w, h) in [(1280, 720), (3440, 1440), (1024, 768)] {
            let [x, y, a, b] = crop(w, h).unwrap();
            assert!(x > 0 && x + a < w && y > 0 && y + b < h * 6 / 10 && (2 * x + a - w).abs() <= 1)
        }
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
const LIFETIME: std::time::Duration = std::time::Duration::from_millis(850);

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
fn bar_top(w: i32, h: i32, y: f32, height: i32) -> Option<i32> {
    let [_, top, _, span] = crop(w, h)?;
    let bottom = top + span + 4;
    if height > h - bottom {
        return None;
    }
    let requested = ((y * h as f32) as i32).min(h - height);
    Some(if requested + height <= top - 4 {
        requested
    } else {
        requested.max(bottom)
    })
}

#[cfg(test)]
mod placement {
    use super::*;
    #[test]
    fn clear_of_neighbors_and_capture() {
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
                    end = x + width;
                }
                let [_, top, _, span] = crop(w, h).unwrap();
                for y in [0., 0.29, 0.44, 0.55, 1.] {
                    let pos = bar_top(w, h, y, h / 4).unwrap();
                    assert!(pos + h / 4 <= h && (pos + h / 4 < top || pos > top + span));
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
    assert_eq!(remaining(ms(849)), Some(ms(1)));
    assert_eq!(remaining(ms(850)), None);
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
    fn read(&mut self, w: u32, h: u32, pixels: &[u8]) -> Result<Vec<OcrLine>, String> {
        let engine = &mut self.engine;
        self.reader
            .read(pixels, w, h, |input, width| {
                // Only load on a candidate row. Cache failures for this worker too.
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

#[cfg(any(windows, test))]
fn rgba(pixels: &mut [u8]) -> bool {
    let mut bright = false;
    for p in pixels.chunks_exact_mut(4) {
        bright |= (p[0] as u16 + 2 * p[1] as u16 + p[2] as u16) / 4 > 30;
        p.swap(0, 2);
        p[3] = 255;
    }
    bright
}
#[test]
fn original_color_and_order() {
    let mut p = [10, 20, 160, 0, 1, 2, 3, 0];
    assert!(rgba(&mut p));
    assert_eq!(p, [160, 20, 10, 255, 3, 2, 1, 255]);
    let mut pipe = Pipeline::default();
    pipe.reader.set_titles(&[]);
    assert!(pipe.read(128, 48, &[0; 128 * 48 * 4]).unwrap().is_empty());
    assert!(pipe.engine.get().is_none());
}

#[cfg(windows)]
pub(crate) use native::{board_input, board_tile};
