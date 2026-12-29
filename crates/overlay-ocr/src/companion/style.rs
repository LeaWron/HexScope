use super::Hud;
use std::sync::Mutex;

/// Coordinates are ten-thousandths of horizontal travel and full client height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameStyle {
    pub x: i32,
    pub y: i32,
    pub transparency: i32,
}
const DEFAULT: GameStyle = GameStyle {
    x: 9800,
    y: 580,
    transparency: 25,
};
static GAME: Mutex<GameStyle> = Mutex::new(DEFAULT);

impl Default for GameStyle {
    fn default() -> Self {
        DEFAULT
    }
}
impl GameStyle {
    pub fn checked(self) -> Option<Self> {
        ((0..=10000).contains(&self.x)
            && (0..=10000).contains(&self.y)
            && (0..=100).contains(&self.transparency))
        .then_some(self)
    }

    #[cfg(any(windows, test))]
    pub(super) fn xy(self) -> (f32, f32) {
        (self.x as f32 / 10000., self.y as f32 / 10000.)
    }
    #[cfg(any(windows, test))]
    pub(super) fn moved(self, pixel: (i32, i32), extent: (i32, i32)) -> Self {
        let coordinate =
            |v: i32, max: i32| (v.clamp(0, max.max(0)) * 10000 + max.max(0) / 2) / max.max(1);
        Self {
            x: coordinate(pixel.0, extent.0),
            y: coordinate(pixel.1, extent.1),
            ..self
        }
    }

    /// GDI paints onto an opaque background. Convert its top-down BGRA pixels
    /// to premultiplied alpha once, retaining the brightness of the lettering.
    #[cfg(any(windows, test))]
    pub(super) fn layer(self, pixels: &mut [u8], head: bool) {
        let bg = if head {
            [0x54u8, 0x31, 0x1b]
        } else {
            [0x27, 0x1a, 0x11]
        };
        let base = ((100 - self.transparency.clamp(0, 100)) * 255 + 50) as u32 / 100;
        for px in pixels.chunks_exact_mut(4) {
            let delta = px[..3]
                .iter()
                .zip(bg)
                .map(|(&v, b)| v.abs_diff(b))
                .max()
                .unwrap();
            // A fully transparent header would also lose mouse hit-testing.
            let alpha = (base + (255 - base) * u32::from(delta.saturating_mul(2)) / 255)
                .max(u32::from(head));
            for c in 0..3 {
                px[c] = (u32::from(px[c]).saturating_sub(u32::from(bg[c]) * (255 - alpha) / 255))
                    .min(alpha) as u8;
            }
            px[3] = alpha as u8;
        }
    }
}
impl Hud {
    pub fn game_style() -> GameStyle {
        *GAME.lock().unwrap()
    }
    pub fn set_game_style(style: GameStyle) {
        if let Some(style) = style.checked() {
            *GAME.lock().unwrap() = style;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glass_background_opaque_type() {
        for head in [false, true] {
            let bg = if head {
                [0x54, 0x31, 0x1b, 0]
            } else {
                [0x27, 0x1a, 0x11, 0]
            };
            for (transparency, want) in [(0, 255), (25, 191), (55, 115), (100, u8::from(head))] {
                let mut px = [bg, [0xff, 0xf6, 0xed, 0], [0xb0, 0x6d, 0x39, 0]].concat();
                GameStyle {
                    transparency,
                    ..DEFAULT
                }
                .layer(&mut px, head);
                assert_eq!(px[3], want);
                assert_eq!(&px[4..8], &[0xff, 0xf6, 0xed, 255]);
                assert!(
                    px.chunks_exact(4)
                        .all(|c| c[..3].iter().all(|v| *v <= c[3]))
                );
            }
        }
    }

    #[test]
    fn pointer_tracks_client_space() {
        assert_eq!(DEFAULT.moved((560, 450), (1120, 600)).xy(), (0.5, 0.75));
        assert_eq!(DEFAULT.moved((-150, 1700), (912, 572)).xy(), (0., 1.));
        assert_eq!(DEFAULT.moved((300, 220), (0, 0)).xy(), (0., 0.));
        assert!(
            GameStyle {
                transparency: 101,
                ..DEFAULT
            }
            .checked()
            .is_none()
        );
    }
}
