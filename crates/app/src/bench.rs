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

    pub(super) fn bench_panel(&mut self, ui: &mut Ui, width: f32) {
        if self.bench.is_empty() {
            return;
        }
        let columns = ((width / 188.) as usize).max(1);
        // Keep the comparison and lineup viewport below the bench usable.
        let limit = (ui.window_size().1 - 510.).clamp(130., 320.);
        let card_width = ((width - 10.) / columns as f32 - 6.).floor();
        let mut focus = None;
        ui.column().w_fill().gap(5).children(|ui| {
            ui.row().items_center().gap(12).children(|ui| {
                ui.heading("备选席");
                ui.text(BAND_NAMES[self.band]).text_size(13).muted();
                if let Some(id) = self.tips.current {
                    let name = self.champion_name(id);
                    let (short, full) = compact_name(&name);
                    let mut label = format!("当前 · {short}");
                    if let Some(h) = self.band_rows().iter().find(|h| {
                        h.id == id
                            && self.meta.patch_version != "演示"
                            && h.games >= 100
                            && (0.0..=100.).contains(&h.win_rate)
                    }) {
                        label.push_str(&format!("  {:.1}%", h.win_rate));
                    }
                    if ui
                        .button(label)
                        .when_some(full, |el, text| el.tooltip(text))
                        .ghost()
                        .clicked()
                    {
                        focus = Some(id);
                    }
                }
            });
            ui.scroll().w_fill().max_h(limit).gap(5).children(|ui| {
                for (row, chunk) in self.bench.chunks(columns).enumerate() {
                    ui.row().gap(6).items_start().children(|ui| {
                        for (col, &id) in chunk.iter().enumerate() {
                            let number = row * columns + col + 1;
                            let t = ui.theme();
                            ui.column()
                                .bg(if self.pinned == Some(id) {
                                    t.muted
                                } else {
                                    t.surface
                                })
                                .rounded(5)
                                .w(card_width)
                                .h(60)
                                .p(4)
                                .gap(0)
                                .children(|ui| {
                                    if id <= 0 {
                                        ui.text(format!("{number:02}  空位")).muted();

                                        return;
                                    }
                                    let name = self.champion_name(id);
                                    let (label, full) = if name == id.to_string() {
                                        (format!("未知英雄 {id}"), None)
                                    } else {
                                        compact_name(&name)
                                    };
                                    ui.row().items_center().gap(4).children(|ui| {
                                        self.icon(ui, "champion", id, 32);
                                        if ui
                                            .button(format!("{number:02}  {label}"))
                                            .when_some(full, |el, text| el.tooltip(text))
                                            .ghost()
                                            .clicked()
                                        {
                                            focus = Some(id);
                                        }
                                    });
                                    let sample = self.band_rows().iter().find(|h| {
                                        h.id == id
                                            && self.meta.patch_version != "演示"
                                            && h.games > 0
                                            && (0.0..=100.).contains(&h.win_rate)
                                    });
                                    let detail = match sample {
                                        Some(h) if h.games < 100 => {
                                            format!("样本不足 · {} 场", h.games)
                                        }
                                        Some(h) => format!("{:.1}% · {} 场", h.win_rate, h.games),
                                        None => "暂无样本".to_owned(),
                                    };
                                    let label = if sample.is_none() {
                                        format!("#{id}  {detail}")
                                    } else {
                                        detail
                                    };
                                    ui.row().gap(0).children(|ui| {
                                        ui.column().w(36).children(|_| {});
                                        ui.text(&label)
                                            .text_size(12)
                                            .text_color(if self.pinned == Some(id) {
                                                t.accent
                                            } else {
                                                t.muted_foreground
                                            })
                                            .truncate()
                                            .tooltip(&label);
                                    });
                                });
                        }
                    });
                }
            });
        });
        if let Some(id) = focus {
            self.open_tip(ui, id);
        }
    }
}

#[test]
fn bench_offscreen() -> Result<()> {
    for width in [720, 1160] {
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.apply_events([
            BridgeEvent::Account("synthetic".into()),
            BridgeEvent::Connected("HN1".into(), "合成选人".into()),
        ]);
        app.page = 1;
        app.automation.history = false;
        app.automation.bench_quick_swap = false;
        app.meta.patch_version = "合成测试".into();
        let template = app.meta.champions[0].clone();
        let ids = vec![8, 2, 11, 4, 1, 12, 7, 3, 9, 6, 5, 10];
        app.meta.champions = ids
            .iter()
            .enumerate()
            .map(|(i, &id)| {
                let mut h = template.clone();
                h.id = id;
                h.games = if i == 5 { 0 } else { 1200 + i as u64 };
                h.win_rate = 48. + i as f64 * 0.6;
                h
            })
            .collect();
        let mut buf = cpui::Offscreen::new(width as f32, 800., 1.)?;
        let mut ctx = cpui::Context::new(palette(false));
        for count in [10, 12] {
            app.apply_events([BridgeEvent::Bench(ids[..count].to_vec())]);
            for _ in 0..4 {
                ctx.frame(&mut buf, &mut app);
            }
            let nav = ctx
                .accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.label().or(n.value()) == Some("对局"))
                .and_then(|(_, n)| n.bounds())
                .expect("对局导航");
            for (i, &id) in ids[..count].iter().enumerate() {
                let label = format!("{:02}  {}", i + 1, app.champion_name(id));
                let bounds = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label().or(n.value()) == Some(&label))
                    .and_then(|(_, n)| n.bounds())
                    .expect(&label);
                assert!(
                    bounds.x0 >= nav.x1
                        && bounds.x1 <= width as f64
                        && bounds.y0 >= 0.
                        && bounds.y1 <= 800.,
                    "{label} {bounds:?}"
                );
            }
            if let Ok(dir) = std::env::var("BENCH_PREVIEW") {
                let mut ppm = format!("P6\n{width} 800\n255\n").into_bytes();
                ppm.extend(
                    buf.snapshot()
                        .pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                );
                std::fs::write(format!("{dir}/bench-{count}-{width}.ppm"), ppm)?;
            }
        }
        let long = "超长英雄名称".repeat(10);
        app.dict.assets.insert(
            0,
            serde_json::from_value(serde_json::json!({
                "id":8,"name":long,"icon":"champion/test","description":""
            }))?,
        );
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut app);
        }
        let slot = |prefix: &str| {
            ctx.accessibility()
                .nodes
                .iter()
                .find(|(_, n)| {
                    n.label()
                        .or(n.value())
                        .is_some_and(|s| s.starts_with(prefix))
                })
                .and_then(|(_, n)| n.bounds())
                .expect(prefix)
        };
        assert!(slot("01  超长英雄名称…").x1 < slot("02  ").x0);
        for id in [1, 2] {
            let asset =
                serde_json::json!({"id":id,"name":"同名","icon":"champion/test","description":""});
            app.dict.assets.insert(0, serde_json::from_value(asset)?);
        }
        app.apply_events([BridgeEvent::Bench(vec![2, 0, 99999, 1, 2, 12])]);
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut app);
        }
        let text = ctx
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join("\n");
        for token in [
            "01  同名",
            "02  空位",
            "03  未知英雄 99999",
            "04  同名",
            "05  同名",
            "06  阿利斯塔",
            "#12  暂无样本",
        ] {
            assert!(text.contains(token), "{token} {text}");
        }
        assert!(app.live.is_none());
        let last = ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, n)| n.label().or(n.value()) == Some("06  阿利斯塔"))
            .and_then(|(_, n)| n.bounds())
            .unwrap();
        ctx.input.pointer = Some((
            ((last.x0 + last.x1) / 2.) as f32,
            ((last.y0 + last.y1) / 2.) as f32,
        ));
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut app);
        }
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()) == Some("关闭提示"))
        );
        assert!(app.live.is_none());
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
    Ok(())
}
