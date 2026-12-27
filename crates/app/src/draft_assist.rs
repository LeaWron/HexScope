use super::Dashboard;
use cpui::Ui;
use league_bridge::{Draft, DraftListener};
use overlay_ocr::companion::{Frame, Hud, Row, Tag, Tone};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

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
struct Output {
    hud: Hud,
    last: Mutex<Option<(Instant, Draft, Frame)>>,
}
pub(super) struct Assist {
    output: Option<Arc<Output>>,
    listener: Option<DraftListener>,
    key: Option<(String, i64, usize, usize)>,
}
impl Default for Assist {
    fn default() -> Self {
        Self {
            output: None,
            listener: None,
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
    fn frame(&self, d: &Draft) -> Frame {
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
        let mut row = |text, tone| f.rows.push(Row { text, tone });
        row(format!("当前 {}", detail(d.current)), Tone::Normal);
        if let Some(id) = ranked
            .iter()
            .map(|v| v.0)
            .find(|id| *id != d.current)
            .or_else(|| {
                d.cards
                    .iter()
                    .chain(&d.bench)
                    .copied()
                    .find(|id| *id > 0 && *id != d.current && valid(id).is_some())
            })
        {
            let first = Some(id) == best;
            row(
                format!("{} {}", if first { "首选" } else { "备选" }, detail(id)),
                if first {
                    Tone::Preferred
                } else {
                    Tone::Reference
                },
            );
        }
        for (group, ids) in [&d.bench, &d.cards].into_iter().enumerate() {
            let top = group == 0;
            let label = if top { "席" } else { "卡" };
            for (i, &id) in ids.iter().enumerate() {
                let preferred = Some(id) == best;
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
                f.tags.push(Tag {
                    slot: i as u16 + 1,
                    name: name,
                    rate,
                    preferred,
                    fallback: Some(fallback),
                    anchor: None,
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
            *out.last.lock().unwrap() = None;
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
            *out.last.lock().unwrap() = None;
            out.hud.clear();
            self.draft.listener = Some(Arc::new(move |data| {
                let Some(o) = weak.upgrade() else { return };
                if let Some(d) = data {
                    let mut last = o.last.lock().unwrap();
                    if let Some((stamp, old, _)) = last.as_mut()
                        && *old == d
                    {
                        *stamp = Instant::now();
                        o.hud.heartbeat();
                    } else {
                        let f = book.frame(&d);
                        o.hud.update(f.clone());

                        *last = Some((Instant::now(), d, f));
                    }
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

                        last: Mutex::new(None),
                    }));
                    self.tick_draft()
                }
            }
            if let Some(o) = &self.draft.output {
                let last = o.last.lock().unwrap();
                if let Some((_, _, f)) = last
                    .as_ref()
                    .filter(|(t, _, _)| t.elapsed() < Duration::from_millis(900))
                {
                    ui.text(if o.hud.docked() {
                        "已停靠"
                    } else {
                        "主窗显示"
                    })
                    .muted();
                    ui.text(&f.title);
                } else {
                    ui.text("等待选人同步").muted();
                }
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
        if let Some(o) = &self.draft.output {
            let last = o.last.lock().unwrap();
            if let Some((_, _, f)) = last
                .as_ref()
                .filter(|(t, _, _)| t.elapsed() < Duration::from_millis(900))
            {
                for r in &f.rows {
                    ui.text(&r.text);
                }
                for group in f.tags.chunks(4) {
                    ui.row().gap(8).children(|ui| {
                        for t in group {
                            if let Some(r) = &t.fallback {
                                ui.text(&r.text);
                            }
                        }
                    });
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
            let f = book.frame(&d);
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
            assert!(f.tags.iter().all(|t| t.anchor.is_none()));
            assert!(f.rows[0].text.starts_with("当前"));
            d.cards[0] = 999;
            assert_eq!(book.frame(&d).tags[n as usize].name, "#999");
        }
    }
}
#[test]
fn draft_switch_clicks() -> super::Result<()> {
    let mut app = Dashboard::load(super::Storage::open(":memory:")?, String::new())?;
    app.page = 1;
    let mut buf = cpui::Offscreen::new(1160., 800., 1.)?;
    let mut ctx = cpui::Context::new(super::palette(false));
    assert!(app.draft.output.is_none());
    for (label, on) in [("开启选人悬浮推荐", true), ("关闭选人悬浮推荐", false)] {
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
    }
    Ok(())
}
