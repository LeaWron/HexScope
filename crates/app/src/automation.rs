#[path = "hero_pool.rs"]
mod hero_pool;
use super::*;
fn delay(ui: &mut Ui, n: &mut i32, max: i32, unit: &str) {
    ui.row().gap(8).children(|ui| {
        ui.text(if *n == 0 {
            "立即执行".into()
        } else {
            format!("延迟 {n} {unit}")
        })
        .w(130);
        ui.slider(n, 0..=max).w(270);
    });
}
fn actions(c: &AutomationConfig) -> String {
    let mut names = Vec::new();
    for &(mode, name) in AutomationConfig::MODES {
        if let Some(r) = c.ready.get(&mode)
            && !r.pause
            && r.accept != r.decline
            && (0..=9).contains(&r.delay)
        {
            names.push(format!(
                "{name}{}",
                if r.accept {
                    "自动接受"
                } else {
                    "自动拒绝"
                }
            ));
        }
    }
    for (enabled, name) in [
        (c.grab, "抢选英雄"),
        (c.spells, "同步双召"),
        (c.borderless, "自动无边框"),
        (c.honor, "赛后点赞"),
        (c.auto_play_again, "返回房间"),
        (c.auto_play_again && c.search, "重新匹配"),
    ] {
        if enabled {
            names.push(name.to_owned());
        }
    }
    names.join(" · ")
}

fn action(ui: &mut Ui, paused: bool, value: &mut bool, label: &str) -> bool {
    let locked = paused && !*value;
    ui.switch(value, label).disabled(locked).changed()
}

impl Dashboard {
    pub(super) fn controls(&mut self, ui: &mut Ui) {
        let mut c = self.automation.clone();
        let paused = self.client.paused;
        let active = actions(&c);
        ui.row().w_fill().gap(16).items_center().children(|ui| {
            ui.column().w_fill().gap(4).children(|ui| {
                ui.heading(if paused {
                    "自动化已暂停 · 本次运行"
                } else {
                    "自动化"
                });
                if !active.is_empty() {
                    ui.text(&active).w_fill().muted();
                }
            });
            if ui
                .button(if paused {
                    "恢复自动化"
                } else {
                    "暂停自动化"
                })
                .disabled(!paused && active.is_empty())
                .clicked()
            {
                if self
                    .worker
                    .as_ref()
                    .is_none_or(|w| w.commands.pause_automation(!paused))
                {
                    self.client.paused = !paused;
                } else {
                    self.save_error = Some("自动化服务已停止，请重启应用".into());
                }
            }
        });
        skin::section(ui, I::Clock, "对局流程", |ui| {
            if let Some(msg) = self.worker.as_ref().and_then(|w| w.automation_warning()) {
                ui.text(format!("最近 30 秒 · {msg}"));
            }

            let mode = &mut self.settings_nav.ready_mode;
            if *mode == 0 {
                *mode = AutomationConfig::MODES[0].0;
            }
            ui.row().gap(8).children(|ui| {
                ui.text("对局模式");
                ui.select(mode, AutomationConfig::MODES).w(210);
            });
            let mut rule = c.ready.get(mode).copied().unwrap_or_default();
            ui.row().gap(24).children(|ui| {
                if action(ui, paused, &mut rule.accept, "自动接受对局") && rule.accept {
                    rule.decline = false;
                }
                if action(ui, paused, &mut rule.decline, "自动拒绝对局") && rule.decline {
                    rule.accept = false;
                }
            });
            let lock_pause = paused && rule.pause;
            ui.switch(&mut rule.pause, "暂停自动接受与拒绝")
                .disabled(lock_pause);
            delay(ui, &mut rule.delay, 9, "秒");
            if rule != c.ready.get(mode).copied().unwrap_or_default() {
                c.ready.insert(*mode, rule);
            }
        });
        ui.card().w_fill().p(16).gap(8).children(|ui| {
            ui.flow().w_fill().items_center().gap(8).children(|ui| {
                ui.heading("选人");
                self.tips_switch(ui);
                self.draft_launcher(ui);
                #[cfg(windows)]
                {
                    use overlay_ocr::companion::Hud;
                    let mut keys = Hud::shortcuts();
                    if ui.switch(&mut keys, "浮窗快捷键").changed() {
                        Hud::set_shortcuts(keys);
                    }
                }
            });
            #[cfg(windows)]
            ui.text("Ctrl + Shift + F9  显隐浮窗    Ctrl + Shift + F10  收折或展开")
                .text_sm()
                .muted();
        });
        skin::section(ui, I::Users, "海克斯大乱斗 · 局内浮窗", |ui| {
            if ui.switch(&mut self.auto_open_live_tab, "进入对局时自动切换到对局页").changed()
                && let Err(error) = self.db.save_setting("auto_open_live_tab", if self.auto_open_live_tab { "1" } else { "0" }) {
                self.auto_open_live_tab ^= true;
                self.save_error = Some(format!("设置保存失败，请重试 · {error}"));
            }
            self.idle_assist_switch(ui);
            action(
                ui,
                paused,
                &mut c.borderless,
                "选人时将全屏改为无边框并保存",
            );
            self.game_window_settings(ui);
            self.shop_settings(ui);
            self.with_pick_key(|app| app.assist_panel(ui));
            if self.in_progress() {
                self.game_window_controls(ui);
            }
        });
        skin::section(ui, I::Award, "赛后 · 所有模式", |ui| {
            action(ui, paused, &mut c.honor, "赛后自动点赞");
            ui.tabs(
                &mut c.strategy,
                &[(0, "优先开黑队友"), (1, "最高 KDA 队友"), (2, "随机队友")],
            );
            action(ui, paused, &mut c.auto_play_again, "自动续局 · 返回房间");
            delay(ui, &mut c.again_delay, 10, "秒");
            if c.auto_play_again {
                action(ui, paused, &mut c.search, "自动续局后重新匹配");
                if c.search {
                    ui.text("回房后由房主发起匹配 · 30 秒内一次").muted();
                    delay(ui, &mut c.search_delay, 10, "秒");
                }
            }
        });
        skin::section(
            ui,
            I::Users,
            "海克斯大乱斗 · 选人与备战席",
            |ui| {
                ui.switch(&mut c.show_draft_side, "选人窗口显示己方阵营");
                ui.switch(&mut c.bench_quick_swap, "备战席一键快速换人");
                action(ui, paused, &mut c.grab, "自动抢选心仪英雄");
                if c.grab {
                    ui.text("手动换人后，本次选人暂停自动抢选").muted();
                }
                ui.switch(&mut c.keep, "保留当前优先级更高的英雄");
                delay(ui, &mut c.delay, 2000, "毫秒");
                action(ui, paused, &mut c.spells, "自动同步大乱斗双召");
                ui.tabs(
                    &mut c.spell_strategy,
                    &[(0, "英雄最常用"), (1, "闪现 + 雪球")],
                );
                if c.spell_strategy == 0 {
                    ui.text("推荐分段");
                    ui.tabs(
                        &mut c.spell_band,
                        &[(0, "全分段"), (3, "高分段")],
                    );
                }
                self.hero_pool(ui, &mut c.pool);
            },
        );
        skin::section(ui, I::Archive, "客户端与数据联动", |ui| {
            ui.switch(&mut c.prefer_sgp, "优先使用 SGP");
            ui.switch(&mut c.history, "自动加载双方战绩");
            ui.tabs(
                &mut c.count,
                &[
                    (10, "近 10 场"),
                    (20, "近 20 场"),
                    (30, "近 30 场"),
                    (50, "近 50 场"),
                ],
            );
            let mut show_flash = !c.hide_flash_tag;
            ui.switch(&mut show_flash, "显示闪现异位标签");
            c.hide_flash_tag = !show_flash;
            ui.text("判定开黑所需同队场次");
            ui.tabs(
                &mut self.min,
                &[(2, "2 场"), (3, "3 场"), (4, "4 场"), (5, "5 场"), (6, "6 场"), (7, "7 场"), (8, "8 场"), (9, "9 场"), (10, "10 场")],
            );
            ui.switch(&mut c.archive, "归档本人战绩");
            ui.text("关闭归档后保留旧记录");
            if c.history
                && !c.archive
                && let (Some(worker), Some(mut live)) = (&self.worker, self.live.clone())
            {
                let games = worker.temporary_matches();
                let mut graph = TeamUpGraph::default();
                for game in games {
                    if !core_model::same_platform(&game.platform_id, &live.platform_id)
                        || game.game_id == live.game_id
                        || (live.game_creation > 0 && game.game_creation >= live.game_creation)
                    {
                        continue;
                    }
                    graph.add(&game);
                }
                graph.infer(&mut live, self.min);
                let mut seats: Vec<_> = live.participants.iter().enumerate().collect();
                seats.sort_by_key(|(_, p)| p.team_id);
                for (i, p) in seats {
                    if let Some(group) = &p.premade_group_id {
                        let side = format!("队伍 {}", p.team_id);
                        ui.text(format!(
                            "席位 {} · {} · {side} 疑似组队 {}",
                            i + 1,
                            self.names("champion", &[p.champion_id]),
                            group.rsplit(['蓝', '红', '-']).next().unwrap_or(group)
                        ));
                    }
                }
            }
        });
        self.automation = c;
    }
}
