use super::*;

const KEY: &str = "selection_tips_auto";
const POPUP: &str = "selection_tips";
const MIN: u64 = 100;

#[derive(Default)]
pub(super) struct Tips {
    pub(super) auto: bool,
    pub(super) active: bool,
    shown: bool,
    pub(super) current: Option<i64>,
    focus: Option<i64>,
    close: bool,
}
impl Tips {
    pub(super) fn load(db: &Storage) -> Result<Self> {
        Ok(Self {
            auto: db.setting(KEY)?.as_deref() == Some("1"),
            ..Default::default()
        })
    }
}

fn valid(rate: f64) -> bool {
    (0.0..=100.).contains(&rate)
}

impl Dashboard {
    pub(super) fn draft_core(&self, id: i64) -> Option<&core_model::Recommendation> {
        self.meta
            .equipment
            .get(&id)
            .into_iter()
            .flatten()
            .filter(|r| {
                r.group == "核心三件套"
                    && r.ids.len() == 3
                    && matches!(r.core_band.as_deref(), Some("all" | "high"))
                    && !r.low_sample
                    && r.games >= MIN
                    && r.augment.is_none()
                    && valid(r.win_rate)
            })
            .max_by(|a, b| a.win_rate.total_cmp(&b.win_rate))
    }

    pub(super) fn tips_switch(&mut self, ui: &mut Ui) {
        let mut on = self.tips.auto;
        if ui.switch(&mut on, "选人时自动提示").changed() {
            match self.db.save_setting(KEY, if on { "1" } else { "0" }) {
                Ok(()) => {
                    self.tips.auto = on;
                    self.draft.changed();
                }
                Err(e) => self.save_error = Some(format!("选人提示保存失败 · {e}")),
            }
        }
    }
    pub(super) fn reset_tips(&mut self) {
        self.tips = Tips {
            auto: self.tips.auto,
            close: true,
            ..Default::default()
        };
    }
    pub(super) fn open_tip(&mut self, ui: &mut Ui, id: i64) {
        self.tips.focus = Some(id);
        self.tips.shown = true;
        ui.open_dialog(POPUP);
    }
    pub(super) fn prepare_tips(&mut self, ui: &mut Ui) {
        // Live rosters also exist in game. Require a selection-only signal.
        let live = self.live.as_ref().filter(|_| self.automation.history);
        let snapshot = live.and_then(|m| {
            self.worker
                .as_ref()?
                .live_snapshot(&self.account, m, self.live_frame)
        });
        let current = live
            .filter(|_| self.worker.is_none() || snapshot.is_some())
            .and_then(|m| matches::my_player(m, &self.account))
            .map(|p| p.champion_id)
            .filter(|id| *id > 0);
        let bench = self.bench.iter().copied().find(|id| *id > 0);
        let active = !self.account.is_empty()
            && !self.worker.as_ref().is_some_and(|w| w.in_progress())
            && (bench.is_some() || snapshot.is_some_and(|s| s.locked || s.disabled));
        if !active && self.tips.active {
            self.reset_tips();
        }
        if self.tips.close {
            ui.close_dialog(POPUP);
            self.tips.close = false;
        }
        if !active {
            return;
        }
        self.tips.active = true;
        if self.tips.current != current
            || self
                .tips
                .focus
                .is_some_and(|id| Some(id) != current && !self.bench.contains(&id))
        {
            self.tips.focus = current.or(bench);
        }
        self.tips.current = current;
        if !cfg!(windows)
            && self.tips.auto
            && !self.tips.shown
            && let Some(id) = current.or(bench)
        {
            self.open_tip(ui, id);
        }
    }
    pub(super) fn tips_dialog(&mut self, ui: &mut Ui) {
        let Some(id) = self.tips.focus else { return };
        let width = (ui.window_size().0 - 40.).clamp(260., 450.);
        let mut focus = id;
        ui.sheet(POPUP)
            .title("英雄比较")
            .size(width)
            .children(|ui| {
                if ui.button("关闭提示").clicked() {
                    ui.close_dialog(POPUP);
                }
                ui.scroll().fill().gap(8).children(|ui| {
                    let current = self.tips.current;
                    let mut ids = Vec::new();
                    for hero in current
                        .into_iter()
                        .chain(self.bench.iter().copied())
                        .filter(|x| *x > 0)
                    {
                        if !ids.contains(&hero) {
                            ids.push(hero);
                        }
                    }
                    let name = |hero| self.names("champion", &[hero]);
                    let rows = self.band_rows();
                    let hero = |x| rows.iter().find(|h| h.id == x);
                    let summary = |x| match hero(x) {
                        Some(h) if valid(h.win_rate) && h.games >= MIN => {
                            format!("{:.2}% · {} 场", h.win_rate, h.games)
                        }
                        Some(h) if h.games > 0 && h.games < MIN => {
                            format!("样本不足 · {} 场", h.games)
                        }
                        _ => "该分段暂无有效样本".into(),
                    };
                    if self.meta.patch_version == "演示" {
                        let title = name(id);
                        let (short, full) = bench::compact_name(&title);
                        ui.heading(short)
                            .when_some(full, |el, text| el.tooltip(text));
                        ui.text("同步英雄数据后查看统计");
                        return;
                    }
                    ui.text(format!(
                        "{} · 版本 {}",
                        BAND_NAMES[self.band], self.meta.patch_version
                    ))
                    .muted();
                    for x in current.filter(|&x| x != id).into_iter().chain([id]) {
                        ui.row().items_center().gap(8).children(|ui| {
                            self.icon(ui, "champion", x, 24);
                            ui.text(if Some(x) == current {
                                "当前"
                            } else {
                                "备选"
                            })
                            .muted();
                            let title = name(x);
                            let (short, full) = bench::compact_name(&title);
                            ui.text(short)
                                .font_semibold()
                                .when_some(full, |el, text| el.tooltip(text));
                            ui.text(summary(x)).text_size(13);
                        });
                        for line in meta_data::mayhem_balance(&self.meta, &self.dict, x).lines() {
                            ui.text(line).w_fill().text_size(13).muted();
                        }
                    }
                    ui.heading("常见海克斯 · 结算持有场次");
                    let augs = hero(id)
                        .into_iter()
                        .flat_map(metaui::ordered)
                        .filter(|a| {
                            !a.low_sample
                                && a.games >= MIN
                                && hero(id).is_some_and(|h| a.games <= h.games)
                        })
                        .collect::<Vec<_>>();
                    if augs.is_empty() {
                        ui.text("该分段缺数据或强化样本不足");
                    }
                    let augment_ids = augs.iter().take(3).map(|a| a.id).collect::<Vec<_>>();
                    let picks = hero(id)
                        .map(|h| self.choice_advice(h, &augment_ids, false).picks)
                        .unwrap_or_default();
                    for (a, pick) in augs.into_iter().zip(picks) {
                        ui.row().items_center().gap(6).children(|ui| {
                            self.scoped_icon(self.band, ui, "augment", a.id, 24, Some(id));
                            ui.text(self.names("augment", &[a.id]));
                        });
                        ui.text(format!("{} 场 · {}", a.games, pick.label)).muted();
                        if !pick.reason.is_empty() {
                            ui.text(pick.reason).muted();
                        }
                    }
                    ui.heading("核心三件套");
                    let best = self.draft_core(id);
                    if let Some(r) = best {
                        ui.text(format!(
                            "{} · {:.2}% · {} 场",
                            if r.core_band.as_deref() == Some("high") {
                                "高分段"
                            } else {
                                "全分段"
                            },
                            r.win_rate,
                            r.games
                        ));
                        for item in &r.ids {
                            ui.row().items_center().gap(6).children(|ui| {
                                self.icon(ui, "item", *item, 22);
                                ui.text(self.names("item", &[*item]));
                            });
                        }
                    } else {
                        ui.text("出装样本不足或分段未知");
                    }
                    ui.heading("切换英雄");
                    if current.is_none() {
                        ui.text("当前英雄暂不可用");
                    }
                    for x in ids {
                        let role = if Some(x) == current {
                            "当前"
                        } else {
                            "备战席"
                        };
                        ui.row().items_center().gap(8).children(|ui| {
                            let title = name(x);
                            let (short, full) = bench::compact_name(&title);
                            if ui
                                .button(format!("{role} · {}", short))
                                .when_some(full, |el, text| el.tooltip(text))
                                .ghost()
                                .clicked()
                            {
                                focus = x;
                            }
                            ui.text(summary(x)).text_size(12).muted();
                        });
                    }
                });
            });
        self.tips.focus = Some(focus);
    }
}
#[test]
fn selection_sheet_clicks() -> Result<()> {
    for width in [1080, 380] {
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.page = 1;
        app.account = "test-0".into();
        app.automation.history = true;
        app.live = Some(MatchRecord {
            platform_id: "TEST".into(),
            participants: vec![core_model::ParticipantRecord {
                puuid: "test-0".into(),
                riot_name: "合成".into(),
                champion_id: 1,
                ..Default::default()
            }],
            ..Default::default()
        });
        app.bench = vec![2, 2];
        app.meta.patch_version = "16.24".into();
        app.dict.patch_version = "16.24.1".into();
        let mut h = app.meta.champions[0].clone();
        h.id = 1;
        h.games = 3200;
        h.win_rate = 52.;
        h.augments = vec![core_model::AugmentMeta {
            id: 9001,
            games: 250,
            win_rate: 56.,
            low_sample: false,
        }];
        app.meta.champions = vec![h.clone()];
        h.id = 2;
        h.games = 12;
        h.augments.clear();
        app.meta.champions.push(h);
        app.meta.equipment.insert(1,vec![serde_json::from_value(serde_json::json!({"group":"核心三件套","ids":[11,12,13],"games":520,"win_rate":54.3,"low_sample":false,"core_band":"all"}))?]);
        for (kind, id, name) in [
            ("champion", 1, "安妮"),
            ("champion", 2, "奥拉夫"),
            ("augment", 9001, "合成强化"),
            ("item", 11, "装备甲"),
            ("item", 12, "装备乙"),
            ("item", 13, "装备丙"),
        ] {
            app.dict.assets.insert(
                0,
                serde_json::from_value(
                    serde_json::json!({"id":id,"name":name,"icon":format!("{kind}/test"),"description":"技能伤害可以暴击"}),
                )?,
            );
        }
        let mut buf = cpui::Offscreen::new(width as f32, 800., 1.)?;
        let mut ctx = cpui::Context::new(palette(false));
        macro_rules! draw {
            () => {{
                for _ in 0..3 {
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    ctx.frame(&mut buf, &mut app);
                }
                ctx.accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>()
                    .join("\n")
            }};
        }
        macro_rules! click {
            ($token:expr) => {{
                let r = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label().or(n.value()).is_some_and(|v| v.contains($token)))
                    .and_then(|(_, n)| n.bounds())
                    .expect($token);
                ctx.input.pointer =
                    Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = false;
                ctx.input.released = true;
                draw!()
            }};
        }
        assert!(!draw!().contains("关闭提示"));
        app.db.save_setting(KEY, "1")?;
        app.tips = Tips::load(&app.db)?;
        draw!();
        let labels = draw!();
        for token in ["关闭提示", "备战席 · 奥拉夫", "常见海克斯"] {
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.label().or(n.value()).is_some_and(|v| v.contains(token)))
                .and_then(|(_, n)| n.bounds())
                .unwrap_or_else(|| panic!("{token} {labels}"));
            assert!(
                r.x0 >= 0. && r.x1 <= width as f64 && r.y0 >= 0. && r.y1 <= 800.,
                "{token} {r:?}"
            );
        }
        assert!(
            labels.contains("250 场 · 技能暴击")
                && labels.contains("技能伤害可以暴击")
                && !labels.contains("56.00%")
                && labels.contains("54.30%")
                && labels.contains("样本不足"),
            "{labels}"
        );
        if let Ok(dir) = std::env::var("TIPS_PREVIEW") {
            std::fs::write(
                format!("{dir}/{width}.rgb"),
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                    .collect::<Vec<_>>(),
            )?;
        }
        click!("备战席 · 奥拉夫");
        assert_eq!(app.tips.focus, Some(2));
        click!("关闭提示");
        app.apply_events([BridgeEvent::Bench(vec![2])]);
        assert!(!draw!().contains("关闭提示"));
        if width > 500 {
            app.band = 1;
            app.meta.bands.clear();
            draw!();
            assert!(click!("套路").contains("该分段暂无有效样本"));
        }
        app.apply_events([BridgeEvent::Bench(vec![])]);
        assert!(!draw!().contains("关闭提示"));
        assert!(!app.tips.shown);
        app.apply_events([BridgeEvent::Bench(vec![2])]);
        assert!(draw!().contains("关闭提示"));
        app.apply_events([BridgeEvent::Account("test-other".into())]);
        assert!(!draw!().contains("关闭提示"));
        assert!(app.tips.focus.is_none());
    }
    Ok(())
}
