use super::{hud_layout::*, *};

pub struct Canvas {
    pub data: Vec<u32>,
    pub w: i32,
    pub h: i32,
    pub scale: f32,
    pub clip: (i32, i32),
    pub alpha: u32,
}
fn blend(dst: &mut u32, color: u32, a: u32) {
    if a == 255 {
        *dst = 0xff000000 | color;
        return;
    }
    let inv = 255 - a;
    let ch = |s: u32| ((((color >> s) & 255) * a + ((*dst >> s) & 255) * inv + 127) / 255) << s;
    *dst = ((a + ((*dst >> 24) * inv + 127) / 255) << 24) | ch(16) | ch(8) | ch(0)
}
fn lerp(a: u32, b: u32, t: u32) -> u32 {
    let part = |mask: u32| (((a & mask) * (256 - t) + (b & mask) * t) >> 8) & mask;
    part(0xff00ff) | part(0xff00)
}
// Interpolate premultiplied samples so transparent texels contribute no fringe.
fn sample(icon: &IconPixels, x: i32, y: i32, w: i32, h: i32) -> u32 {
    let axis = |x: i32, n: i32, m: u16| {
        let v = (((2 * x + 1) as i64 * m as i64 * 128 / n as i64) as i32 - 128)
            .clamp(0, (m as i32 - 1) * 256);
        (
            (v >> 8) as usize,
            ((v >> 8) + 1).min(m as i32 - 1) as usize,
            (v & 255) as u32,
        )
    };
    let (x, x1, fx) = axis(x, w, icon.width);
    let (y, y1, fy) = axis(y, h, icon.height);
    let pixel = |x, y| {
        let i: usize = (y * icon.width as usize + x) * 4usize;
        let p = &icon.rgba[i..i + 4];
        let a = p[3] as u32;
        let c = |i: usize| p[i] as u32 * a / 255;
        (a << 24) | (c(0) << 16) | (c(1) << 8) | c(2)
    };
    let mix = |a: u32, b: u32, t: u32| {
        lerp(a, b, t) | ((((a >> 24) * (256 - t) + (b >> 24) * t) >> 8) << 24)
    };
    mix(
        mix(pixel(x, y), pixel(x1, y), fx),
        mix(pixel(x, y1), pixel(x1, y1), fx),
        fy,
    )
}
fn inside(x: i32, y: i32, w: i32, h: i32, r: i32) -> bool {
    let r = r.min(w / 2).min(h / 2).max(0);
    let dx = (r - x.min(w - 1 - x)).max(0);
    let dy = (r - y.min(h - 1 - y)).max(0);
    dx * dx + dy * dy <= r * r + r
}
impl Canvas {
    pub fn new(l: &Layout, style: GameStyle) -> Self {
        let (w, h) = (l.px(396), l.px(l.height));
        let mut c = Self {
            w,
            h,
            scale: l.scale,
            data: vec![0x01000000; (w * h) as usize],
            clip: (0, h),
            alpha: (((100 - style.transparency) * 255 + 50) / 100).max(1) as u32,
        };
        c.panel(
            rect(0, 0, 396, l.height),
            0x101929,
            0x101929,
            12,
            0x405771,
            false,
        );
        c.panel(rect(1, 1, 394, 34), 0x253e60, 0x202940, 10, 0, false);
        c
    }
    pub fn pixels(&self, r: Rect) -> Rect {
        let px = |v: i32| (v as f32 * self.scale).round() as i32;
        rect(
            px(r.x),
            px(r.y),
            px(r.x + r.w) - px(r.x),
            px(r.y + r.h) - px(r.y),
        )
    }
    pub fn each(&mut self, r: Rect, mut f: impl FnMut(usize, &mut u32, i32, i32)) {
        for y in r.y.max(self.clip.0)..(r.y + r.h).min(self.clip.1) {
            for x in r.x.max(0)..(r.x + r.w).min(self.w) {
                let i = (y * self.w + x) as usize;
                f(i, &mut self.data[i], x - r.x, y - r.y)
            }
        }
    }
    pub fn panel(&mut self, r: Rect, from: u32, to: u32, radius: i32, edge: u32, dashed: bool) {
        let d = self.pixels(r);
        let rad = (radius as f32 * self.scale).round() as i32;
        let b = self.scale.round().max(1.) as i32;
        let alpha = self.alpha;
        self.each(d, |_, p, x, y| {
            if !inside(x, y, d.w, d.h, rad) {
                return;
            }
            if edge != 0
                && (!dashed || ((x + y) / (4 * b)) % 2 == 0)
                && (x < b
                    || y < b
                    || x >= d.w - b
                    || y >= d.h - b
                    || !inside(x - b, y - b, d.w - 2 * b, d.h - 2 * b, rad - b))
            {
                blend(p, edge, 255)
            } else {
                blend(
                    p,
                    if from == to {
                        from
                    } else {
                        lerp(from, to, (x * 256 / d.w) as u32)
                    },
                    alpha,
                )
            }
        })
    }
    pub fn draw(&mut self, r: Rect, paint: &Paint) {
        let d = self.pixels(r);
        match paint {
            Paint::Box {
                from,
                to,
                radius,
                edge,
                dashed,
            } => self.panel(r, *from, *to, *radius, *edge, *dashed),
            Paint::Icon(icon, rad) => {
                if icon.width == 0
                    || icon.height == 0
                    || icon.rgba.len() != icon.width as usize * icon.height as usize * 4
                {
                    return;
                }
                let radius = (*rad as f32 * self.scale).round() as i32;
                self.each(d, |_, p, x, y| {
                    if inside(x, y, d.w, d.h, radius) {
                        let src = sample(icon, x, y, d.w, d.h);
                        let inv = 255 - (src >> 24);
                        let ch = |s: u32| ((((*p >> s) & 255) * inv + 127) / 255) << s;
                        *p = src + ch(24) + ch(16) + ch(8) + ch(0)
                    }
                })
            }
            Paint::ShopDot => {
                let color = super::hud_layout::GREEN;
                self.panel(r, color, color, r.w / 2, color, false);
            }
            Paint::Check => {
                let badge = self.pixels(rect(r.x + r.w - 10, r.y + r.h - 10, 12, 12));
                self.each(badge, |_, p, x, y| {
                    if inside(x, y, badge.w, badge.h, badge.w / 2) {
                        let (x, y) = (x * 15 / badge.w, y * 15 / badge.h);
                        blend(
                            p,
                            if (3..=11).contains(&x) && (y - 10 + (x - 6).abs()).abs() <= 1 {
                                WHITE
                            } else {
                                0x0cad73
                            },
                            255,
                        )
                    }
                })
            }
            Paint::Text(..) => {}
        }
    }
    pub fn ink(&mut self, r: Rect, color: u32, mask: &mut [u32]) {
        self.each(r, |i, p, _, _| {
            let a = mask[i] & 255;
            if a > 0 {
                blend(p, color, a);
                mask[i] = 0
            }
        })
    }
}
#[test]
fn shop_dot_is_painted_for_long_names() {
    for name in ["暗裔剑魔", "灰烬驱魔人"] {
        let view = GameHudView {
            hero_name: name.into(),
            shop_open: true,
            status_pill: Some(("商店已开".into(), 1)),
            ..Default::default()
        };
        let layout = Layout::new(&view, 1920, 1080, 96, false);
        let mut canvas = Canvas::new(&layout, GameStyle::default());
        let dot = layout.fixed.nodes.iter().find(|n| matches!(n.paint, Paint::ShopDot)).unwrap();
        let d = canvas.pixels(dot.r);
        let center = ((d.y + d.h / 2) * canvas.w + d.x + d.w / 2) as usize;
        let before = canvas.data[center];
        canvas.draw(dot.r, &dot.paint);
        assert_ne!(canvas.data[center], before);
    }
}

#[test]
fn premultiplied_graphics() {
    let icon = IconPixels {
        width: 2,
        height: 1,
        rgba: vec![255, 0, 0, 255, 0, 255, 0, 0].into(),
        hash: 1,
    };
    assert_eq!(sample(&icon, 0, 0, 1, 1), 0x7f7f0000);
    let view = GameHudView {
        hero_icon: Some(icon),
        expanded: true,
        popular: vec![HudItemChip {
            owned: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let l = Layout::new(&view, 1920, 1080, 96, false);
    for transparency in [0, 25, 55, 100] {
        let mut c = Canvas::new(
            &l,
            GameStyle {
                transparency,
                ..Default::default()
            },
        );
        let mut mask = vec![255; c.data.len()];
        for (scene, dy) in [(&l.fixed, 0), (&l.body, l.top)] {
            for n in &scene.nodes {
                let r = Rect {
                    y: n.r.y + dy,
                    ..n.r
                };
                match &n.paint {
                    Paint::Text(s, size, color, center) => {
                        assert!(*size > 0);
                        let _ = (s, center);
                        c.ink(c.pixels(r), *color, &mut mask)
                    }
                    p => c.draw(r, p),
                }
            }
        }
        assert!(
            c.data
                .iter()
                .all(|p| p >> 24 > 0 && [0, 8, 16].iter().all(|s| ((p >> s) & 255) <= p >> 24))
        );
        assert!(c.data.contains(&0xffff0000));
        assert!(c.data.contains(&0xff0cad73));
        assert_eq!(c.h, l.height)
    }
}
