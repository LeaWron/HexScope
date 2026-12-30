use super::*;

// Leave room for the slot number and icon in the narrowest card.
pub(super) fn compact_name(name: &str) -> (String, Option<&str>) {
    match name.char_indices().nth(6) {
        Some((end, _)) => (format!("{}…", &name[..end]), Some(name)),
        None => (name.to_owned(), None),
    }
}

impl Dashboard {
    pub(super) fn clear_bench(&mut self) {
        if !self.bench.is_empty() {
            self.bench.clear();
            self.pinned = None;
            self.reset_tips();
        }
    }

    pub(super) fn draft_comparison(
        &mut self,
        ui: &mut Ui,
        width: i32,
        draft: &league_bridge::Draft,
    ) {
        let current = (draft.current > 0).then_some(draft.current);
        let bench = draft.bench.as_slice();
        let mut ids = bench.to_vec();
        ids.extend(current);
        ids.retain(|i| *i > 0);
        ids.sort_unstable();
        ids.dedup();
        self.pinned = self.pinned.filter(|id| ids.contains(id));
        if ids.is_empty() {
            return;
        }
        ui.text(format!("英雄比较 · {}", BAND_NAMES[self.band]))
            .font_semibold();
        let mut requested_tip = None;
        let mut pin = self.pinned;
        let sheet = self.balance_sheet();
        let rows = self.band_rows();
        let stat = |id: i64| {
            rows.iter().find(|h| {
                h.id == id
                    && self.meta.patch_version != "演示"
                    && h.games >= 100
                    && h.win_rate.is_finite()
                    && (0.0..=100.).contains(&h.win_rate)
            })
        };
        ids.sort_by(|a, b| {
            stat(*b)
                .map(|h| h.win_rate)
                .partial_cmp(&stat(*a).map(|h| h.win_rate))
                .unwrap()
        });
        let best = stat(ids[0]).map(|h| h.win_rate);
        if best.is_none() {
            ui.text("暂无可比样本 · 请在英雄数据页同步或切换分段");
        } else {
            ui.text(format!("数据版本 {}", self.meta.patch_version))
                .muted();
        }
        let reference = pin.or(current).and_then(stat).map(|h| h.win_rate);
        if let Some(id) = pin {
            let accent = ui.theme().accent;
            let name = self.names("champion", &[id]);
            let (short, full) = compact_name(&name);
            ui.text(format!("已固定 {short}"))
                .when_some(full, |el, text| el.tooltip(text))
                .text_color(accent);
        }
        if let Some(i) = ids
            .iter()
            .position(|&x| Some(x) == current && stat(x).is_some())
        {
            let id = ids.remove(i);
            ids.insert(0, id);
        }
        let columns = ((width + 10) / 292).max(1);
        let card_width = (width + 10) / columns - 10;
        for chunk in ids.chunks(columns as usize) {
            ui.row().items_start().gap(10).children(|ui| {
                for &id in chunk {
                    let t = ui.theme();
                    ui.column()
                        .bg(if Some(id) == current {
                            t.muted
                        } else {
                            t.surface
                        })
                        .rounded(8)
                        .w(card_width)
                        .p(8)
                        .gap(4)
                        .children(|ui| {
                            ui.row().gap(6).items_center().children(|ui| {
                                self.icon(ui, "champion", id, 36);
                                let name = self.names("champion", &[id]);
                                let (short, full) = compact_name(&name);
                                ui.text(short)
                                    .w_fill()
                                    .truncate()
                                    .font_bold()
                                    .when_some(full, |el, text| el.tooltip(text));
                                ui.text(if current == Some(id) {
                                    "当前"
                                } else {
                                    "备选"
                                });
                                if best.is_some() && stat(id).map(|h| h.win_rate) == best {
                                    ui.text("首选").text_color(t.accent);
                                }
                            });
                            if let Some(h) = stat(id) {
                                if let Some(rate) = reference
                                    && pin.or(current) != Some(id)
                                {
                                    ui.text(format!(
                                        "较{}英雄 {:+.2} 个百分点",
                                        if pin.is_some() { "固定" } else { "当前" },
                                        h.win_rate - rate
                                    ))
                                    .muted();
                                }
                                ui.text(format!(
                                    "胜率 {:.2}% · 选率 {:.2}%",
                                    h.win_rate, h.pick_rate
                                ));
                                let mut info = vec![format!("{} 场", h.games)];
                                if h.rank > 0 {
                                    info.push(format!("#{}", h.rank));
                                }
                                if !h.tier.is_empty() {
                                    info.push(h.tier.clone());
                                }
                                ui.text(info.join(" · ")).text_size(12).muted();
                                let balance =
                                    sheet.get(&h.id).map_or("", String::as_str);
                                if let Some(summary) = balance.lines().next() {
                                    ui.text(summary)
                                        .w(card_width - 16)
                                        .truncate()
                                        .text_size(12)
                                        .tooltip(balance);
                                }
                                if !h.build.is_empty() {
                                    let build = h
                                        .build
                                        .iter()
                                        .take(2)
                                        .map(|&x| self.item_name(x))
                                        .collect::<Vec<_>>()
                                        .join(" → ");
                                    ui.text(&build)
                                        .w(card_width - 16)
                                        .truncate()
                                        .tooltip(&build);
                                }
                            } else {
                                ui.text(
                                    if rows.iter().any(|h| {
                                        h.id == id
                                            && h.games > 0
                                            && self.meta.patch_version != "演示"
                                    }) {
                                        "样本不足"
                                    } else {
                                        "暂无样本"
                                    },
                                )
                                .muted();
                            }
                            ui.flow().w_fill().gap(6).children(|ui| {
                                if ui
                                    .button(if self.pinned == Some(id) {
                                        "取消固定"
                                    } else {
                                        "应用内固定"
                                    })
                                    .clicked()
                                {
                                    pin = (self.pinned != Some(id)).then_some(id)
                                }
                                if self.automation.bench_quick_swap
                                    && bench.contains(&id)
                                    && current != Some(id)
                                    && self.bench.contains(&id)
                                    && self.worker.is_some()
                                    && ui.button("换入游戏").clicked()
                                {
                                    self.send_draft_action(draft, league_bridge::DraftAction::Swap(id));
                                }
                                if ui.button("套路").ghost().clicked() {
                                    requested_tip = Some(id);
                                }
                            });
                        });
                }
            });
        }
        self.pinned = pin;
        if let Some(id) = requested_tip {
            self.open_tip(ui, id);
        }
    }
}

#[test]
fn bench_offscreen() -> Result<()> {
    for width in [720, 1160] {
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.page = 1;
        app.apply_events([
            BridgeEvent::Account("local".into()),
            BridgeEvent::Connected("HN1".into(), "测试".into()),
        ]);
        app.automation.history = false;
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(width as f32, 800., 1.)?;
        for ids in [(1..=12).collect(), vec![2, 0, 99999, 1, 2, 12]] {
            app.apply_events([BridgeEvent::Bench(ids)]);
            app.page = 1;
            for _ in 0..4 {
                ctx.frame(&mut buf, &mut app);
            }
            let labels = ctx
                .accessibility()
                .nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()))
                .collect::<Vec<_>>()
                .join(" ");
            assert!(labels.contains("选人中"), "{labels}");
            for token in [
                "备选席",
                "局内海克斯",
                "胜率",
                "换入游戏",
                "关闭提示",
                "套路",
                "英雄比较",
                "快捷设置",
            ] {
                assert!(!labels.contains(token), "{token}: {labels}");
            }
            assert!(app.live.is_none());
        }
        for event in [
            BridgeEvent::Bench(vec![]),
            BridgeEvent::Account("new".into()),
            BridgeEvent::Offline,
        ] {
            app.apply_events([
                BridgeEvent::Bench(vec![1, 2]),
                BridgeEvent::Bench(vec![2, 1]),
            ]);
            assert_eq!(app.bench, [2, 1]);
            app.apply_events([event]);
            assert!(app.bench.is_empty());
        }
    }
    assert_eq!(compact_name("一二三四五六七").0, "一二三四五六…");
    Ok(())
}
