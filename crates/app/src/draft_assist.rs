use super::Dashboard;
use cpui::Ui;
use league_bridge::{Draft, DraftListener};
use overlay_ocr::companion::{Frame, Hud, Rect, Row, Tag, Tone};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
struct Align {
    x: i32,
    step: i32,
    y: i32,
}
const RESET: [Align; 2] = [
    Align {
        x: 0,
        step: 86,
        y: 105,
    },
    Align {
        x: 0,
        step: 224,
        y: 497,
    },
];
#[derive(Default)]
struct Hero {
    name: String,
    stat: Option<(f64, u64)>,
    build: String,
}
struct Book {
    version: String,
    heroes: HashMap<i64, Hero>,
}
type Profile = (usize, usize, i32);
fn profiles(d: &Draft, (w, h): (i32, i32)) -> [Profile; 2] {
    let aspect = (w * 100 + h / 2) / h.max(1);
    [(0, d.bench.len(), aspect), (1, d.cards.len(), aspect)]
}
struct Output {
    layout: Mutex<Option<[Profile; 2]>>,
    hud: Hud,
    last: Mutex<Option<Instant>>,
}
pub(super) struct Assist {
    output: Option<Arc<Output>>,
    listener: Option<DraftListener>,
    saved: HashMap<Profile, Align>,
    tuning: bool,
    key: Option<(String, i64, usize, usize)>,
}
impl Default for Assist {
    fn default() -> Self {
        Self {
            output: None,
            listener: None,
            saved: HashMap::new(),
            tuning: false,
            key: None,
        }
    }
}
impl Drop for Assist {
    fn drop(&mut self) {
        if let Some(o) = self.output.take() {
            o.hud.clear()
        }
    }
}
#[cfg(windows)]
fn size() -> (i32, i32) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetClientRect(w: isize, r: *mut i32) -> i32;
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(w: isize, pid: *mut u32) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn QueryFullProcessImageNameW(handle: isize, flags: u32, buf: *mut u16, n: *mut u32)
        -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    let mut r = [0; 4];
    unsafe {
        let w = GetForegroundWindow();
        let mut pid = 0;
        if w == 0 || GetWindowThreadProcessId(w, &mut pid) == 0 {
            return (0, 0);
        }
        let handle = OpenProcess(0x1000, 0, pid);
        if handle == 0 {
            return (0, 0);
        }
        let mut path = [0u16; 1024];
        let mut n = path.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut n);
        CloseHandle(handle);
        if ok == 0
            || !String::from_utf16_lossy(&path[..n as usize])
                .rsplit('\\')
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("LeagueClientUx.exe"))
        {
            return (0, 0);
        }
        if GetClientRect(w, r.as_mut_ptr()) != 0 && w == GetForegroundWindow() {
            return (r[2], r[3]);
        }
    }
    (0, 0)
}
#[cfg(not(windows))]
fn size() -> (i32, i32) {
    (0, 0)
}

impl Book {
    fn new(app: &Dashboard) -> Self {
        let mut heroes = HashMap::new();
        let patch = app.meta.patch_version.trim();
        for h in app.band_rows() {
            let stat = (!patch.is_empty()
                && patch != "演示"
                && h.games > 0
                && (0.0..=100.).contains(&h.win_rate))
            .then_some((h.win_rate, h.games));
            let build = if stat.is_some() {
                h.build
                    .iter()
                    .take(2)
                    .map(|&id| app.item_name(id))
                    .collect::<Vec<_>>()
                    .join(" → ")
            } else {
                String::new()
            };
            heroes.insert(
                h.id,
                Hero {
                    name: app.champion_name(h.id),
                    stat,
                    build,
                },
            );
        }
        for a in &app.dict.assets {
            if a.icon.starts_with("champion/") {
                heroes.entry(a.id).or_insert_with(|| Hero {
                    name: app.champion_name(a.id),
                    ..Default::default()
                });
            }
        }
        Self {
            heroes,
            version: format!("{} {}", patch, super::BAND_NAMES[app.band]),
        }
    }
    #[cfg(test)]
    fn frame(&self, d: &Draft, align: [Align; 2], (w, h): (i32, i32)) -> Frame {
        self.placed(d, align, (w, h), [false; 2])
    }
    fn placed(
        &self,
        d: &Draft,
        align: [Align; 2],
        (w, h): (i32, i32),
        confirmed: [bool; 2],
    ) -> Frame {
        let mut f = Frame {
            context: d.game as u64,
            title: format!("选人 · {}", self.version),
            ..Default::default()
        };
        let valid = |id: &i64| {
            self.heroes
                .get(id)
                .filter(|v| v.name != id.to_string() && !v.name.is_empty())
        };
        let score = |id: &i64| {
            valid(id)?
                .stat
                .filter(|(_, n)| *n >= 100)
                .map(|(r, _)| (r * 10.).round())
        };
        let mut ranked = d
            .cards
            .iter()
            .chain(&d.bench)
            .filter_map(|id| Some((*id, score(id)?)))
            .collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        let best = ranked
            .first()
            .filter(|v| ranked.iter().filter(|x| x.1 == v.1).count() == 1)
            .map(|v| v.0);
        let detail = |id: i64| {
            let Some(hero) = valid(&id) else {
                return if id <= 0 {
                    "未选择".into()
                } else {
                    format!("#{id} 未同步")
                };
            };
            match hero.stat {
                Some((r, n)) => format!(
                    "{} {r:.1}% {n}场{} {}",
                    hero.name,
                    if n < 100 { " 少样本" } else { "" },
                    hero.build
                ),
                None => format!("{} 暂无数据", hero.name),
            }
        };
        // Keep the draggable title away from the client controls even in list-only mode.
        if w >= 640 && h >= 480 {
            if (w * 9 - h * 16).abs() > 16 && !confirmed[1] {
                f.reserved.push(Rect {
                    x: w / 5,
                    y: h / 4,
                    w: w * 3 / 5,
                    h: h / 2,
                });
            }
            f.reserved.push(Rect {
                x: w * 2 / 5,
                y: h * 9 / 10,
                w: w / 5,
                h: h / 10,
            });
        }
        let mut row = |text, tone| f.rows.push(Row { text, tone });

        if let Some(id) = best {
            let title = if w >= 1120
                && (w * 9 - h * 16).abs() <= 16
                && ((d.bench.contains(&id) && matches!(d.bench.len(), 10 | 12))
                    || (d.cards.contains(&id) && matches!(d.cards.len(), 2 | 3)))
            {
                "首选"
            } else {
                "胜率较高"
            };
            row(format!("{title} {}", detail(id)), Tone::Preferred)
        }
        if d.current != 0 && Some(d.current) != best {
            row(format!("当前 {}", detail(d.current)), Tone::Normal);
        }
        if let Some((id, _)) = ranked
            .iter()
            .find(|(id, _)| d.bench.contains(id) && *id != d.current && Some(*id) != best)
        {
            row(format!("备选 {}", detail(*id)), Tone::Reference)
        }
        let scale = |x: i32| x * w / 1280;
        let vertical = |y: i32| y * h / 720;
        let wide = w >= 1120 && w <= 8192 && (9 * w - 16 * h).abs() <= 16;
        for (group, ids) in [&d.bench, &d.cards].into_iter().enumerate() {
            let top = group == 0;
            let label = if top { "席" } else { "卡" };
            if ids.is_empty() {
                row(format!("{label} · 暂未返回"), Tone::Reference);
                continue;
            }
            let a = align[group];
            let count = ids.len() as i32;
            let place = (confirmed[group] && (1080..=8192).contains(&w) && h >= 600 && count <= 24)
                || wide
                    && (if top {
                        matches!(count, 10 | 12)
                    } else {
                        matches!(count, 2 | 3)
                    });
            for (i, &id) in ids.iter().take(24).enumerate() {
                let preferred = place && Some(id) == best;
                let hero = valid(&id);
                let stat = hero.and_then(|v| v.stat);
                let name = hero.map(|v| v.name.clone()).unwrap_or_else(|| {
                    if id == 0 {
                        "空".into()
                    } else {
                        format!("#{id}")
                    }
                });
                let rate = stat.map(|(r, n)| {
                    if n < 100 {
                        format!("{r:.0}%少")
                    } else {
                        format!("{r:.1}%")
                    }
                });
                let fallback = Row {
                    text: format!(
                        "{}{}{} {name} {}",
                        if preferred { "★" } else { "" },
                        label,
                        i + 1,
                        rate.as_deref().unwrap_or("—")
                    ),
                    tone: if preferred {
                        Tone::Preferred
                    } else if stat.is_some_and(|(_, n)| n < 100) {
                        Tone::LowSample
                    } else {
                        Tone::Normal
                    },
                };
                let center = 640 + a.x + (2 * i as i32 + 1 - count) * a.step / 2;
                let width = if top { a.step } else { 150 };
                let rect = Rect {
                    x: scale(center - width / 2),
                    y: vertical(a.y),
                    w: scale(width),
                    h: vertical(60),
                };
                if place {
                    f.reserved.push(Rect {
                        x: rect.x,
                        y: vertical(a.y - if top { 66 } else { 270 }),
                        w: rect.w,
                        h: vertical(a.y) - vertical(a.y - if top { 66 } else { 270 }),
                    });
                }
                let len = if !top {
                    4
                } else if preferred && i >= 9 {
                    1
                } else {
                    2
                };
                f.tags.push(Tag {
                    slot: i as u16 + 1,
                    name: name.chars().take(len).collect(),
                    rate,
                    preferred,
                    fallback: Some(fallback),
                    anchor: (place && hero.is_some() && id > 0).then_some(rect),
                });
            }
        }
        f
    }
}
impl Dashboard {
    pub(super) fn stop_draft(&mut self) {
        if let Some(w) = &self.worker {
            w.commands.listen_draft(None)
        }
        self.draft = Default::default();
    }
    pub(super) fn tick_draft(&mut self) {
        let Some(out) = &self.draft.output else {
            return;
        };
        let Some(worker) = &self.worker else {
            out.hud.clear();
            return;
        };
        let key = (
            self.meta.patch_version.clone(),
            self.meta.updated_at,
            self.band,
            self.band_rows().len(),
        );
        if self.draft.key.as_ref() != Some(&key) {
            let book = Book::new(self);
            let weak = Arc::downgrade(out);
            let saved = self.draft.saved.clone();
            self.draft.listener = Some(Arc::new(move |data| {
                let Some(o) = weak.upgrade() else { return };
                if let Some(d) = data {
                    let dims = size();
                    if dims == (0, 0) {
                        o.hud.clear()
                    } else {
                        let keys = profiles(&d, dims);
                        *o.layout.lock().unwrap() = Some(keys);
                        let align = keys.map(|k| saved.get(&k).copied().unwrap_or(RESET[k.0]));
                        o.hud.update_sized(
                            book.placed(&d, align, dims, keys.map(|k| saved.contains_key(&k))),
                            dims,
                        );
                    }
                    *o.last.lock().unwrap() = Some(Instant::now());
                } else {
                    o.hud.clear();
                    *o.last.lock().unwrap() = None;
                }
            }));
            self.draft.key = Some(key);
        }
        worker.commands.listen_draft(self.draft.listener.clone());
    }
    pub(super) fn draft_panel(&mut self, ui: &mut Ui) {
        let on = self.draft.output.is_some();
        ui.row().gap(6).children(|ui| {
            if ui
                .button(if on {
                    "关闭选人悬浮推荐"
                } else {
                    "开启选人悬浮推荐"
                })
                .clicked()
            {
                if !cfg!(any(windows, test)) {
                    return;
                }
                if on {
                    self.stop_draft();
                } else {
                    self.draft.output = Some(Arc::new(Output {
                        hud: Hud::default(),
                        layout: Mutex::new(None),
                        last: Mutex::new(None),
                    }));
                    self.tick_draft()
                }
            }
            let fresh = self.draft.output.as_ref().is_some_and(|o| {
                o.last
                    .lock()
                    .unwrap()
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(900))
            });
            ui.text(if !cfg!(windows) {
                "仅 Windows"
            } else if !on {
                "仅本次运行"
            } else if fresh {
                "仅本次 · 已同步，切回客户端"
            } else {
                "仅本次 · 等待海克斯选人同步"
            })
            .muted();
            if on && ui.button("位置校准").clicked() {
                self.draft.tuning = !self.draft.tuning
            }
        });
        if cfg!(windows) {
            use overlay_ocr::companion::Mode;
            ui.row().gap(5).children(|ui| {
                let keys = Hud::shortcuts();
                if ui
                    .button(if keys {
                        "禁用快捷键"
                    } else {
                        "启用快捷键"
                    })
                    .clicked()
                {
                    Hud::set_shortcuts(!keys)
                }
                ui.text("Ctrl + Shift · F9 显隐 · F10 收折 / 展开").muted();
                for (mode, label) in [(Mode::Client, "选人"), (Mode::Game, "局内")] {
                    if ui
                        .button(format!(
                            "{label}{}",
                            if Hud::hidden(mode) {
                                "显示"
                            } else {
                                "隐藏"
                            }
                        ))
                        .clicked()
                    {
                        Hud::toggle_hidden(mode)
                    }
                    if ui
                        .button(if Hud::folded(mode) {
                            "展开"
                        } else {
                            "折叠"
                        })
                        .clicked()
                    {
                        Hud::toggle_fold(mode)
                    }
                }
            });
        }
        if self.draft.tuning {
            ui.text("按头像或卡片下沿校准 · 本次按数量和比例保存 · 少＝不足百场")
                .muted();
            if ui.button("重置全部位置").clicked() {
                self.draft.saved.clear();
                self.draft.key = None;
            }
            let Some(keys) = self
                .draft
                .output
                .as_ref()
                .and_then(|o| *o.layout.lock().unwrap())
            else {
                ui.text("请先切回选人界面");
                return;
            };
            for k in keys {
                let i = k.0;
                if k.1 == 0 {
                    continue;
                }
                let mut value = self.draft.saved.get(&k).copied().unwrap_or(RESET[i]);
                let a = &mut value;
                let mut reset = false;
                let mut apply = false;
                let old = *a;
                ui.row().gap(5).children(|ui| {
                    ui.text(format!("{} {}", if i == 0 { "席" } else { "卡" }, k.1));
                    ui.text(format!("左右 {}", a.x));
                    ui.slider(&mut a.x, -240..=240).w(90);
                    ui.text(format!("间距 {}", a.step));
                    ui.slider(&mut a.step, if i == 0 { 52..=102 } else { 150..=310 })
                        .w(90);
                    ui.text(format!("高度 {}", a.y));
                    ui.slider(&mut a.y, if i == 0 { 70..=210 } else { 350..=640 })
                        .w(90);
                    apply = ui.button("应用").clicked();
                    reset = ui.button("重置").clicked();
                });
                if reset {
                    self.draft.saved.remove(&k);
                    self.draft.key = None;
                } else if apply || *a != old {
                    self.draft.saved.insert(k, *a);
                    self.draft.key = None
                }
            }
        }
    }
}

#[cfg(test)]
fn fixture() -> Book {
    Book {
        version: "合成".into(),
        heroes: (1..=16)
            .map(|id| {
                (
                    id,
                    Hero {
                        name: [
                            "安妮",
                            "奥拉夫",
                            "加里奥",
                            "卡牌",
                            "赵信",
                            "厄加特",
                            "乐芙兰",
                            "弗拉基米尔",
                            "费德提克",
                            "凯尔",
                            "易",
                            "阿利斯塔",
                            "瑞兹",
                            "赛恩",
                            "希维尔",
                            "安妮",
                        ][id as usize - 1]
                            .into(),
                        stat: (id != 4)
                            .then_some((45. + id as f64, if id == 16 { 10 } else { 800 })),
                        build: "装备甲 → 装备乙".into(),
                    },
                )
            })
            .collect(),
    }
}

#[test]
fn draft_positions() {
    let book = fixture();
    for n in [10, 12] {
        for cards in [vec![15, 16], vec![13, 15, 16]] {
            let mut d = Draft {
                game: 10,
                current: 2,
                bench: (1..=n).collect(),
                cards,
            };
            d.bench[1] = 0;
            d.bench[2] = 1;
            let f = book.frame(&d, RESET, (1280, 720));
            assert_eq!(f.tags.len(), n as usize + d.cards.len());
            assert_eq!(f.tags[2].slot, 3);
            assert_eq!(f.tags[3].rate, None);
            assert!(
                f.tags
                    .last()
                    .unwrap()
                    .rate
                    .as_ref()
                    .unwrap()
                    .ends_with('少')
            );
            assert_eq!(f.tags.iter().filter(|t| t.preferred).count(), 1);
            let mut a = RESET;
            a[0].x += 20;
            assert_eq!(
                book.frame(&d, a, (1280, 720)).tags[0].anchor.unwrap().x,
                f.tags[0].anchor.unwrap().x + 20
            );
            assert!(
                book.frame(&d, a, (1280, 800))
                    .tags
                    .iter()
                    .all(|t| t.anchor.is_none())
            );
            d.bench.pop();
            d.cards[0] = 999;
            assert!(
                book.frame(&d, RESET, (1280, 720))
                    .tags
                    .iter()
                    .filter(|t| t.anchor.is_some())
                    .count()
                    == d.cards.len() - 1
            );
        }
    }
}

#[test]
fn calibrated_groups() {
    let b = fixture();
    let mut d = Draft {
        game: 10,
        current: 1,
        bench: vec![1, 0, 3, 4, 5, 6, 7, 8],
        cards: vec![11, 12, 13, 14],
    };
    for dims in [(1080, 640), (1440, 900), (2560, 1080)] {
        let keys = profiles(&d, dims);
        let f = b.frame(&d, RESET, dims);
        assert!(f.tags.iter().all(|t| t.anchor.is_none() && !t.preferred));
        let f = b.placed(&d, RESET, dims, [true, false]);
        assert_eq!(f.tags[2].slot, 3);
        assert!(f.tags[1].anchor.is_none() && f.tags[2].anchor.is_some());
        assert!(f.tags[8..].iter().all(|t| t.anchor.is_none()));
        assert_eq!(f.tags[2].anchor.unwrap().y, 105 * dims.1 / 720);
        d.bench.pop();
        let changed = profiles(&d, dims);
        assert_ne!(keys[0], changed[0]);
        assert_eq!(keys[1], changed[1]);
        d.bench.push(8);
    }
}
#[test]
fn draft_switch_clicks() -> super::Result<()> {
    let mut app = Dashboard::load(super::Storage::open(":memory:")?, String::new())?;
    app.page = 1;
    let mut buf = cpui::Offscreen::new(1160., 800., 1.)?;
    let mut ctx = cpui::Context::new(super::palette(false));
    assert!(app.draft.output.is_none());
    for (label, on) in [
        ("开启选人悬浮推荐", true),
        ("位置校准", true),
        ("关闭选人悬浮推荐", false),
    ] {
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut app);
        }
        let b = ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, n)| n.label().or(n.value()) == Some(label))
            .and_then(|(_, n)| n.bounds())
            .expect(label);
        ctx.input.pointer = Some((((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32));
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut buf, &mut app);
        assert_eq!(app.draft.output.is_some(), on);
        assert_eq!(app.draft.tuning, label == "位置校准");
    }
    Ok(())
}
