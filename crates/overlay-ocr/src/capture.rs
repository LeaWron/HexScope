use crate::companion::Rect;

#[cfg(windows)]
pub(crate) mod drawn {
    use super::Rect;
    use std::{collections::BTreeMap, sync::Mutex};
    use windows_sys::Win32::Foundation::HWND;

    static WINDOWS: Mutex<BTreeMap<usize, Rect>> = Mutex::new(BTreeMap::new());

    pub fn publish(hwnd: HWND, rect: Rect) {
        WINDOWS.lock().unwrap().insert(hwnd as usize, rect);
    }

    pub fn remove(hwnd: HWND) {
        WINDOWS.lock().unwrap().remove(&(hwnd as usize));
    }

    pub fn snapshot(rects: &mut Vec<Rect>) {
        for &r in WINDOWS.lock().unwrap().values() {
            if !rects.contains(&r) {
                rects.push(r);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Layer {
    pub cloaked: bool,
    pub alpha: Option<u8>,
    pub layered: bool,
    pub transparent: bool,
    pub tool_or_noactivate: bool,
}

impl Layer {
    pub fn blocks(&self) -> bool {
        !(self.cloaked
            || self.alpha == Some(0)
            || (self.layered && self.transparent && self.tool_or_noactivate))
    }
}

// BGRX has no defined alpha. Mark real samples opaque before clearing intersections.
fn mask_drawn(pixels: &mut [u8], area: Rect, drawn: &[Rect]) -> usize {
    for p in pixels.chunks_exact_mut(4) {
        p[3] = 255;
    }
    let mut count = 0;
    for r in drawn {
        let x = i64::from(r.x) - i64::from(area.x);
        let y = i64::from(r.y) - i64::from(area.y);
        let right = (x + i64::from(r.w)).min(i64::from(area.w));
        let bottom = (y + i64::from(r.h)).min(i64::from(area.h));
        let (left, top) = (x.max(0), y.max(0));
        if left >= right || top >= bottom {
            continue;
        }
        for row in top..bottom {
            let offset = row as usize * area.w as usize;
            pixels[(offset + left as usize) * 4..(offset + right as usize) * 4].fill(0);
        }
        count += 1;
    }
    count
}

pub(crate) fn rgba(pixels: &mut [u8], area: Rect, drawn: &[Rect]) -> bool {
    let masks = mask_drawn(pixels, area, drawn);
    let mut bright = false;
    let diagnostics = crate::DIAG.get().is_some();
    let mut sums = [0u64; 3];
    let mut n = 0u64;
    for p in pixels.chunks_exact_mut(4) {
        if p[3] == 0 {
            continue;
        }
        bright |= (p[0] as u16 + 2 * p[1] as u16 + p[2] as u16) / 4 > 30;
        p.swap(0, 2);
        if diagnostics {
            n += 1;
            for i in 0..3 {
                sums[i] += u64::from(p[i]);
            }
        }
    }
    crate::diagnose(crate::DiagEvent::Capture {
        width: area.w,
        height: area.h,
        masks,
        bright,
        mean_rgb: (n != 0).then(|| sums.map(|s| (s / n) as u8)),
    });
    bright
}

#[cfg(test)]
mod tests {
    use super::*;
    const AREA: Rect = Rect {
        x: -3840,
        y: -10,
        w: 2,
        h: 2,
    };
    const EDGE: Rect = Rect {
        x: -3841,
        y: -11,
        ..AREA
    };

    #[test]
    fn negative_monitor_intersections() {
        let mut pixels = [255; 16];
        assert_eq!(mask_drawn(&mut pixels, AREA, &[Rect { x: 0, ..AREA }]), 0);
        assert_eq!(pixels, [255; 16]);
        assert_eq!(mask_drawn(&mut pixels, AREA, &[EDGE]), 1);
        assert_eq!(&pixels[..4], &[0; 4]);
        assert_eq!(&pixels[4..], &[255; 12]);
        assert_eq!(mask_drawn(&mut pixels, AREA, &[AREA]), 1);
        assert_eq!(pixels, [0; 16]);
    }

    #[test]
    fn only_unmasked_light_counts() {
        let mut p = [0; 16];
        assert!(!rgba(&mut p, AREA, &[]));
        p[..4].fill(255);
        assert!(!rgba(&mut p, AREA, &[EDGE]));
        p[12..].fill(100);
        assert!(rgba(&mut p, AREA, &[EDGE]));
        assert!(!rgba(&mut p, AREA, &[AREA]));
    }

    #[test]
    fn layer_visibility() {
        assert!(Layer::default().blocks());
        assert!(
            !Layer {
                cloaked: true,
                ..Default::default()
            }
            .blocks()
        );
        assert!(
            !Layer {
                layered: true,
                alpha: Some(0),
                ..Default::default()
            }
            .blocks()
        );
        let mut layer = Layer {
            layered: true,
            transparent: true,
            tool_or_noactivate: true,
            ..Default::default()
        };
        assert!(!layer.blocks());
        layer.transparent = false;
        layer.alpha = Some(150);
        assert!(layer.blocks());
    }
}
