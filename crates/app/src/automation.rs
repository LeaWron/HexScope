#[path = "hero_pool.rs"]
mod hero_pool;
use super::*;
fn delay(ui: &mut Ui, n: &mut i32, max: i32, unit: &str) {
    ui.row().gap(10).children(|ui| {
        ui.text(format!("延迟 {n} {unit}")).w(130);
        ui.slider(n, 0..=max).w(270);
    });
}
impl Dashboard {
    pub(super) fn controls(&mut self, ui: &mut Ui) {
        let mut c = self.automation.clone();
        ui.card().w_fill().p(16).gap(8).children(|ui| {
            ui.heading("选人套路");
            self.tips_switch(ui);
        });
        ui.card().w_fill().p(16).gap(8).children(|ui| {
            ui.heading("对局流程");
            if let Some(msg) = self.worker.as_ref().and_then(|w| w.automation_warning()) {
                ui.text(format!("最近 30 秒 · {msg}"));
            }

            let mode = &mut self.settings_nav.ready_mode;
            if *mode == 0 {
                *mode = AutomationConfig::MODES[0].0;
            }
            ui.row().gap(10).children(|ui| {
                ui.text("仅设置此模式");
                ui.select(mode, AutomationConfig::MODES).w(210);
            });
            let mut rule = c.ready.get(mode).copied().unwrap_or_default();
            if ui.switch(&mut rule.accept, "自动接受对局").changed() && rule.accept {
                rule.decline = false;
            }
            if ui.switch(&mut rule.decline, "自动拒绝对局").changed() && rule.decline {
                rule.accept = false;
            }
            ui.switch(&mut rule.pause, "暂停自动接受与拒绝");
            delay(ui, &mut rule.delay, 9, "秒");
            if rule != c.ready.get(mode).copied().unwrap_or_default() {
                c.ready.insert(*mode, rule);
            }
        });
        ui.card().w_fill().p(16).gap(8).children(|ui| {
            ui.heading("赛后 · 所有模式");
            ui.switch(&mut c.honor, "赛后自动点赞");
            ui.tabs(
                &mut c.strategy,
                &[(0, "优先开黑队友"), (1, "最高 KDA 队友"), (2, "随机队友")],
            );
            ui.switch(&mut c.auto_play_again, "自动续局 · 返回房间");
            delay(ui, &mut c.again_delay, 10, "秒");
            ui.switch(&mut c.search, "自动续局后重新匹配");
            ui.text("需自动回房且本人为房主，30 秒内仅发起一次");
            delay(ui, &mut c.search_delay, 10, "秒");
        });
        ui.card().w_fill().p(20).gap(10).children(|ui| {
            ui.heading("海克斯大乱斗 · 选人与备战席");
            ui.switch(&mut c.bench_quick_swap, "备战席一键快速换人");
            ui.switch(&mut c.grab, "自动抢选心仪英雄");
            ui.text("手动换人后，本次选人暂停自动抢选");
            ui.switch(&mut c.keep, "保留当前优先级更高的英雄");
            delay(ui, &mut c.delay, 2000, "毫秒");
            ui.switch(&mut c.spells, "自动同步大乱斗双召");
            ui.tabs(
                &mut c.spell_strategy,
                &[(0, "英雄最常用"), (1, "闪现 + 雪球")],
            );
            if c.spell_strategy == 0 {
                ui.text("推荐分段 · 缺少数据时不修改双召");
                ui.tabs(
                    &mut c.spell_band,
                    &[(0, "全分段"), (1, "娱乐段"), (2, "中分段"), (3, "高分段")],
                );
            }
            self.hero_pool(ui, &mut c.pool);
        });
        ui.card().w_fill().p(20).gap(10).children(|ui| {
            ui.heading("客户端与数据联动");
            ui.switch(
                &mut c.history,
                "自动补充当前对局双方近况及选人和开局全员同步",
            );
            ui.tabs(
                &mut c.count,
                &[(10, "近 10 场"), (20, "近 20 场"), (30, "近 30 场")],
            );
            ui.text("判定开黑所需同队场次");
            ui.tabs(
                &mut self.min,
                &[(2, "2 场"), (3, "3 场"), (4, "4 场"), (5, "5 场")],
            );
            ui.switch(&mut c.archive, "归档本人战绩与原始 JSON（他人查询仅暂存）");
            ui.text("关闭后保留旧记录，停止归档。全员同步仅本阶段暂存。");
            if c.history
                && !c.archive
                && let (Some(worker), Some(mut live)) = (&self.worker, self.live.clone())
            {
                let games = worker.temporary_matches();
                let mut graph = TeamUpGraph::default();
                let mut count = 0;
                for mut game in games {
                    if game.platform_id != live.platform_id
                        || game.game_id == live.game_id
                        || (live.game_creation > 0 && game.game_creation >= live.game_creation)
                    {
                        continue;
                    }
                    game.participants
                        .retain(|p| !p.puuid.is_empty() && matches!(p.team_id, 100 | 200));
                    graph.add(&game);
                    count += 1;
                }
                graph.infer(&mut live, self.min);
                ui.text(format!("本阶段暂存 {count} 场 · 同组仅表示可能组队"));
                for (i, p) in live.participants.iter().enumerate() {
                    if let Some(group) = &p.premade_group_id {
                        let side = if p.team_id == 100 {
                            "队伍一"
                        } else {
                            "队伍二"
                        };
                        ui.text(format!(
                            "席位 {} · {} · {side} 组 {}",
                            i + 1,
                            self.names("champion", &[p.champion_id]),
                            group.chars().skip(1).collect::<String>()
                        ));
                    }
                }
            }
        });
        self.automation = c;
    }
}
