use super::{Dashboard, I, Ui, skin};

impl Dashboard {
    pub(super) fn match_page(&mut self, ui: &mut Ui) -> bool {
        use league_bridge::MatchStage;
        let phase = self
            .worker
            .as_ref()
            .map(|w| w.match_stage())
            .unwrap_or_default();
        let playing = self.in_progress() || phase == MatchStage::Playing;
        let roster = self.live.is_some() || !self.bench.is_empty();
        if roster || playing || phase == MatchStage::Draft {
            if self.live.is_none() {
                return self.match_status(
                    ui,
                    if playing {
                        "对局进行中 · 等待阵容"
                    } else {
                        "选人中"
                    },
                    None,
                );
            }
            let mut enable = false;
            ui.flow().w_fill().items_center().gap(14).children(|ui| {
                ui.heading(if playing { "实时阵容" } else { "选人中" });
                enable = self.match_history_switch(ui);
            });
            self.live_view(ui);
            return enable;
        }
        let stage = if self.connected.is_none() {
            "客户端未连接"
        } else if !self.sidebar_verified {
            "等待账号信息"
        } else {
            match phase {
                MatchStage::Queue => "匹配中",
                MatchStage::Ready => "等待确认对局",
                MatchStage::Accepted => "已自动接受，等待其他玩家",
                MatchStage::Ended => "对局已结束",
                _ => "等待对局开始",
            }
        };
        self.idle_page(ui, stage)
    }

    fn match_history_switch(&mut self, ui: &mut Ui) -> bool {
        if !self.sidebar_verified || self.connected.is_none() {
            return false;
        }
        let mut history = self.automation.history;
        ui.switch(&mut history, "自动加载双方战绩");
        // Enabling takes effect once the current frame has saved the setting.
        let enable = history && !self.automation.history;
        self.automation.history &= history;
        enable
    }

    fn idle_page(&mut self, ui: &mut Ui, stage: &str) -> bool {
        let latest = self.idle_record();
        if latest.is_none() {
            self.review_key = None;
        }
        if self.review_key.is_some() {
            ui.row().items_center().gap(16).children(|ui| {
                ui.heading("历史对局");
                if ui.button("返回对局").clicked() {
                    self.review_key = None;
                }
            });
            if self.review_key.is_some() {
                self.versus(ui);
            }
            return false;
        }
        self.match_status(ui, stage, latest)
    }
    fn match_status(&mut self, ui: &mut Ui, stage: &str, latest: Option<usize>) -> bool {
        let mut enable = false;
        let inset = ((ui.available_width() - 720.) / 2.).max(0.);
        ui.column().fill().px(inset).gap(16).children(|ui| {
            ui.spacer();
            skin::section(ui, I::Users, stage, |ui| {
                ui.row().w_fill().items_center().gap(12).children(|ui| {
                    enable = self.match_history_switch(ui);
                    ui.spacer();
                    if let Some(i) = latest
                        && ui.button("查看上局").ghost().clicked()
                    {
                        self.open_review(i);
                    }
                });
            });
            ui.spacer();
        });
        enable
    }
}

#[test]
fn idle_review_clicks() -> crate::Result<()> {
    use crate::{BridgeEvent, palette};
    let mut app = Dashboard::demo_fixture()?;
    app.page = 1;
    let mut ctx = cpui::Context::new(palette(false));
    let mut buf = cpui::Offscreen::new(1080., 640., 1.)?;
    macro_rules! draw {
        () => {{
            for _ in 0..3 {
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
            ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = false;
            ctx.input.released = true;
            draw!()
        }};
    }
    let offline = draw!();
    assert!(offline.contains("客户端未连接") && !offline.contains("查看上局"));
    let mut game = app.games.remove(0);
    game.source = "import".into();
    game.platform_id = "HN1".into();
    game.game_id = 421;
    for (i, p) in game.participants.iter_mut().enumerate() {
        p.game_id = 421;
        p.platform_id = "HN1".into();
        p.puuid = format!("test-{i}");
        p.riot_name = format!("合成队员{i}");
        p.riot_tag.clear();
        p.premade_group_id = (i < 2).then(|| "explicit-party".into());
    }
    app.games = vec![game.clone()];
    app.apply_events([
        BridgeEvent::Account("test-0".into()),
        BridgeEvent::Connected("HN1".into(), "合成队员0".into()),
    ]);
    app.page = 1;
    let mut foreign = game.clone();
    foreign.platform_id = "NA1".into();
    app.games = vec![foreign; 1500];
    assert!(!draw!().contains("查看上局"));
    let scans = app.idle_scans;
    assert_eq!(scans, 1);
    assert_eq!(app.idle_record(), None);
    assert_eq!(app.idle_scans, scans);
    app.games.clear();
    app.apply_events([BridgeEvent::Archived(game.clone())]);
    let idle = draw!();
    assert!(
        idle.contains("等待对局开始") && idle.contains("查看上局"),
        "{idle}"
    );
    for token in [
        "#421",
        "蓝队",
        "红队",
        "合成队员1",
        "未能加载",
        "重置识别",
        "补录",
        "快捷设置",
        "局内海克斯推荐",
        "选人时自动打开独立窗口",
        "打开选人窗口",
    ] {
        assert!(!idle.contains(token), "{token}");
    }
    let before = app.automation.history;
    assert!(idle.contains("自动加载双方战绩"));
    click!("自动加载双方战绩");
    assert_ne!(before, app.automation.history);
    assert_eq!(
        crate::AutomationConfig::load(&app.db)?.history,
        app.automation.history
    );
    let recent = click!("复盘");
    assert!(recent.contains("最近比赛") && recent.contains("#421"), "{recent}");
    assert!(click!("完整复盘").contains("总览"));
    let roster = click!("历史阵容");
    assert!(roster.contains("历史对局") && roster.contains("小队") && !roster.contains("explicit-party"),"{roster}");
    assert!(click!("合成队员1").contains("返回对局"));
    assert!(click!("返回对局").contains("历史对局"));
    assert!(click!("返回对局").contains("查看上局"));
    let review = click!("查看上局");
    assert!(
        review.contains("总览") && review.contains("#421"),
        "{review}"
    );
    assert_eq!(app.page, 5);
    assert_eq!(app.games[app.index].participants[0].premade_group_id.as_deref(), Some("explicit-party"));
    click!("设置");
    assert_eq!(app.page, 4);
    assert!(click!("对局").contains("查看上局"));
    assert!(click!("复盘").contains("#421"));
    assert!(click!("返回对局").contains("查看上局"));
    assert!(click!("复盘").contains("#421"));
    let mut newer = game.clone();
    newer.game_creation += 1;
    newer.game_id = 422;
    for p in &mut newer.participants {
        p.game_id = 422;
    }
    app.apply_events([BridgeEvent::Archived(newer)]);
    assert!(draw!().contains("#421"));
    click!("战绩");
    assert_eq!(app.page, 2);
    app.index = 0;
    assert!(click!("对局").contains("查看上局"));
    click!("设置");
    assert!(!click!("对局").contains("历史对局"));
    assert!(click!("查看上局").contains("#422"));
    app.apply_events([BridgeEvent::Live((game, 1))]);
    assert!(!draw!().contains("历史对局"));
    app.apply_events([BridgeEvent::Live(Default::default())]);
    assert!(draw!().contains("#422"));
    app.apply_events([BridgeEvent::Connected("NJ100".into(), "合成队员0".into())]);
    app.page = 1;
    let changed = draw!();
    assert!(!changed.contains("查看上局") && !changed.contains("#422"));
    app.apply_events([BridgeEvent::Connected("HN1".into(), "合成队员0".into())]);
    app.page = 1;
    assert!(draw!().contains("查看上局"));
    click!("查看上局");
    app.apply_events([BridgeEvent::Account("another-owner".into())]);
    app.page = 1;
    assert!(!draw!().contains("查看上局") && app.review_key.is_none());
    Ok(())
}
