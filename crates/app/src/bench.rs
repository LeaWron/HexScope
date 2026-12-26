use super::*;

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
        let columns = (((width + 6.) / 162.) as usize).clamp(1, 5);
        // Keep the comparison and lineup viewport below the bench usable.
        let limit = (ui.window_size().1 - 400.).clamp(160., 320.);
        let card_width = ((width - 10.) / columns as f32 - 6.).floor();
        let mut focus = None;
        ui.column().w_fill().gap(5).children(|ui| {
            ui.text(format!(
                "备选席 · 按客户端返回顺序编号 · {} · 点击英雄查看详情",
                BAND_NAMES[self.band]
            ))
            .font_bold();
            ui.scroll().w_fill().max_h(limit).gap(5).children(|ui| {
                for (row, chunk) in self.bench.chunks(columns).enumerate() {
                    ui.row().gap(6).items_start().children(|ui| {
                        for (col, &id) in chunk.iter().enumerate() {
                            let number = row * columns + col + 1;
                            ui.card().w(card_width).p(5).gap(3).children(|ui| {
                                if id <= 0 {
                                    ui.text(format!("{number:02}  空位 / 未返回")).muted();
                                    ui.text("—").muted();
                                    return;
                                }
                                let name = self.champion_name(id);
                                let name = if name == id.to_string() {
                                    format!("未知英雄 {id}")
                                } else {
                                    name
                                };
                                if ui.button(format!("{number:02}  {name}")).w_fill().clicked() {
                                    focus = Some(id);
                                }
                                let sample = self.band_rows().iter().find(|h| {
                                    h.id == id
                                        && self.meta.patch_version != "演示"
                                        && h.games > 0
                                        && (0.0..=100.).contains(&h.win_rate)
                                });
                                let detail = match sample {
                                    Some(h) => format!("{:.1}% · {} 场", h.win_rate, h.games),
                                    None => "暂无样本".to_owned(),
                                };
                                ui.text(format!("#{id}  {detail}")).text_size(12).muted();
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
                    bounds.x0 >= 194.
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
