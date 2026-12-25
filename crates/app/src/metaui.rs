use super::*;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) struct Preferences {
    tone: usize,
    silent: bool,
}
const KEY: &str = "dashboard.visual.v1";
impl Preferences {
    pub(super) fn load(db: &Storage) -> Result<Self> {
        let raw = db.setting(KEY)?.unwrap_or_default();
        let (tone, flag) = raw.split_once(',').unwrap_or_default();
        Ok(Self {
            tone: tone.parse().ok().filter(|n| *n < 3).unwrap_or_default(),
            silent: flag == "1",
        })
    }
    fn save(&self, db: &Storage) -> Result<()> {
        db.save_setting(KEY, &format!("{},{}", self.tone, self.silent as u8))
    }
    pub(super) fn apply(self, ui: &mut Ui) {
        let theme = |dark| {
            let mut t = palette(dark);
            t.accent = match self.tone {
                1 => Color::hex(if dark { 0x24ac95 } else { 0x007566 }),
                2 => Color::hex(if dark { 0xa384ff } else { 0x6940c3 }),
                _ => t.accent,
            };
            t
        };
        ui.set_themes(theme(false), theme(true));
    }
    fn due(self, last: i64, now: i64, busy: bool) -> bool {
        !self.silent && !busy && last > 0 && now.saturating_sub(last) >= 7 * 86400000
    }
}
impl Dashboard {
    pub(super) fn visual_settings(&mut self, ui: &mut Ui) {
        let mut next = self.visual;
        ui.text("强调色");
        ui.tabs(&mut next.tone, &[(0, "蓝色"), (1, "青绿"), (2, "紫色")]);
        ui.text("统计同步提醒（每 7 天）");
        ui.tabs(&mut next.silent, &[(false, "开启提醒"), (true, "关闭提醒")]);
        if next != self.visual {
            self.finish_visual(next, next.save(&self.db));
        }
        if let Some(msg) = &self.visual_error {
            let danger = ui.theme().danger;
            ui.text(msg).text_color(danger);
        }
    }
    fn finish_visual(&mut self, next: Preferences, result: Result<()>) {
        match result {
            Ok(()) => {
                self.visual = next;
                self.visual_error = None;
            }
            Err(e) => self.visual_error = Some(format!("偏好未保存，已保留原设置 · {e}")),
        }
    }
    pub(super) fn data_reminder(&self, ui: &mut Ui) {
        if self.meta.patch_version != "演示"
            && self.visual.due(
                self.meta.updated_at,
                chrono::Utc::now().timestamp_millis(),
                self.live.is_some() || !self.bench.is_empty() || self.sync_rx.is_some(),
            )
        {
            ui.text("统计已满 7 天，可到英雄数据页同步").muted();
        }
    }
    pub(super) fn suggestions(&self, ui: &mut Ui, h: &ChampionMeta) {
        ui.card().w_fill().p(12).gap(6).children(|ui| {
            ui.heading(format!("{} · 海克斯独立推荐", BAND_NAMES[self.band]));
            ui.text("排除低样本 · 暂无双强化联合胜率或平衡数值").muted();
            let mut rows = h.recommended_augments().take(3).peekable();
            if rows.peek().is_none() {
                ui.text("当前分段样本不足").muted();
            }
            for a in rows {
                self.augment_row(ui, h, a);
            }
        });
    }
    pub(super) fn augment_row(&self, ui: &mut Ui, h: &ChampionMeta, a: &AugmentMeta) {
        ui.row().items_center().gap(6).w_fill().children(|ui| {
            self.scoped_icon(self.band, ui, "augment", a.id, 26, Some(h.id));
            ui.text(self.names("augment", &[a.id]));
            ui.spacer();
            if a.low_sample {
                ui.text("低样本").muted();
            }
            if a.games > 0 {
                ui.text(format!("{} 场", a.games)).muted();
            }
            ui.text(format!("胜率 {:.2}%", a.win_rate)).font_bold();
        });
        if let Some(p) = h.augment_hold_pct(a.id) {
            ui.text(format!("结算持有率 {p:.2}%")).text_size(12).muted();
        }
    }
}
pub(super) fn route(r: &Recommendation) -> String {
    let band = match r.core_band.as_deref() {
        Some("high") => "高分段",
        Some("all") => "全分段回退",
        _ => "分段未知，请手动同步最新数据",
    };
    let order = match r.ordered {
        Some(true) => "按推荐顺序展示",
        Some(false) => "无序组合",
        None => "顺序未知",
    };
    format!("{band} · {order}")
}
pub(super) fn differences(r: &Recommendation) -> String {
    let value = |v: Option<f64>| {
        v.map(|x| format!("{x:+.2}"))
            .unwrap_or_else(|| "未知".into())
    };
    format!(
        "胜率差（百分点） · 英雄总体 {} · 对照组 {}",
        value(r.baseline_lift),
        value(r.lift)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn render(app: &mut Dashboard, output: Option<&std::path::Path>) -> Result<String> {
        app.page = 0;
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(1600., 3400., 1.)?;
        for _ in 0..4 {
            ctx.frame(&mut buf, app);
        }
        if let Some(path) = output {
            std::fs::write(
                path,
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                    .collect::<Vec<_>>(),
            )?;
        }
        Ok(ctx
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join("\n"))
    }

    #[test]
    fn preferences() -> Result<()> {
        let db = Storage::open(":memory:")?;
        let prefs = Preferences::load(&db)?;
        assert!(prefs.due(1, 604800001, false));
        assert!(!prefs.due(1, 604800000, false));
        assert!(!prefs.due(1, 604800001, true));
        let next = Preferences {
            tone: 2,
            silent: true,
        };
        next.save(&db)?;
        let mut app = Dashboard::load(db, String::new())?;
        app.finish_visual(prefs, Err("read only".into()));
        assert!(app.visual_error.is_some());
        assert_eq!(app.visual, next);
        assert!(!app.visual.due(1, 604800001, false));
        Ok(())
    }

    #[test]
    fn legacy_view() -> Result<()> {
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.meta.patch_version = "16.1".into();
        let h = &mut app.meta.champions[app.hero];
        h.games = 200;
        h.augments = vec![
            AugmentMeta {
                id: 11,
                games: 1,
                win_rate: 100.,
                low_sample: true,
            },
            AugmentMeta {
                id: 12,
                games: 55,
                win_rate: 50.,
                low_sample: false,
            },
        ];
        app.meta.equipment.insert(
            h.id,
            vec![Recommendation {
                group: "核心三件套".into(),
                ids: vec![1, 2, 3],
                ..Default::default()
            }],
        );
        let text = render(&mut app, None)?;
        assert!(text.contains("分段未知，请手动同步最新数据"));
        assert_eq!(text.matches("结算持有率 27.50%").count(), 2);
        assert_eq!(text.matches("结算持有率 0.50%").count(), 1);
        Ok(())
    }

    // Run with METAUI_SEQ29=1 after building the public replay database.
    #[test]
    fn equipment_benchmarks() -> Result<()> {
        let win = 100. * 11338. / 21657.;
        let row = Recommendation {
            win_rate: win,
            lift: Some(win - 100. * 484267. / 980708.),
            baseline_lift: Some(win - 100. * 706836. / 1420039.),
            ..Default::default()
        };
        assert_eq!(
            differences(&row),
            "胜率差（百分点） · 英雄总体 +2.58 · 对照组 +2.97"
        );

        if std::env::var_os("METAUI_SEQ29").is_none() {
            return Ok(());
        }
        let dir = std::path::Path::new("../../target/phase2-quality/metaui");
        let db = dir.join("public.db");
        assert!(db.is_file());
        let mut app = Dashboard::load(Storage::open(db)?, String::new())?;
        assert_eq!(app.meta.patch_version, "16.24");
        for (band, count) in [("high", 164), ("all", 9)] {
            assert_eq!(
                app.meta
                    .equipment
                    .values()
                    .filter(|rows| rows.iter().any(|r| r.core_band.as_deref() == Some(band)))
                    .count(),
                count
            );
        }
        for (id, label) in [(1, "高分段 ·"), (6, "全分段回退")] {
            app.hero = app.band_rows().iter().position(|h| h.id == id).unwrap();
            let text = render(&mut app, Some(&dir.join(format!("{id}.rgb"))))?;
            std::fs::write(dir.join(format!("{id}.txt")), &text)?;
            assert!(text.contains(label));
            assert!(text.contains("结算持有率"));
            if id == 1 {
                assert!(text.contains("结算持有率 38.04%"));
            }
            if id == 1 {
                let row = app.meta.equipment[&id]
                    .iter()
                    .find(|r| r.ids == [4646] && r.augment == Some(3081))
                    .unwrap();
                assert_eq!(
                    differences(row),
                    "胜率差（百分点） · 英雄总体 +2.58 · 对照组 +2.97"
                );
                assert!(text.contains(&differences(row)));
            }
        }
        Ok(())
    }
}
