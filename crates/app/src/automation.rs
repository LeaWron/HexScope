use super::*;
fn delay(ui: &mut Ui, n: &mut i32, max: i32, unit: &str) {
    ui.row().gap(10).children(|ui| {
        ui.text(format!("延迟 {n} {unit}")).w(130);
        ui.slider(n, 0..=max).w(320);
    });
}
impl Dashboard {
    pub(super) fn controls(&mut self, ui: &mut Ui) {
        let mut c = self.automation.clone();
        ui.scroll().fill().gap(14).children(|ui| {
            ui.card().w_fill().p(20).gap(10).children(|ui| {
                ui.heading("对局流程");
                if let Some(msg) = self.worker.as_ref().and_then(|w| w.automation_warning()) {
                    ui.text(format!("最近 30 秒 · {msg}"));
                }

                if ui.switch(&mut c.auto_accept, "自动接受对局").changed() && c.auto_accept {
                    c.decline = false
                }
                if ui.switch(&mut c.decline, "自动拒绝对局").changed() && c.decline {
                    c.auto_accept = false
                }
                ui.switch(&mut c.pause, "暂停自动接受与拒绝");
                delay(ui, &mut c.accept_delay, 9, "秒");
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
                ui.heading("心仪英雄池 · 从上到下优先");
                let mut edit = None;
                for (i, &id) in c.pool.iter().enumerate() {
                    ui.row().gap(10).children(|ui| {
                        self.icon(ui, "champion", id, 32);
                        ui.text(format!("{}  {}", i + 1, self.names("champion", &[id])))
                            .w(200);
                        if i > 0 && ui.button("上移").clicked() {
                            edit = Some((i, i - 1))
                        }
                        if i + 1 < c.pool.len() && ui.button("下移").clicked() {
                            edit = Some((i, i + 1))
                        }
                        if ui.button("移除").clicked() {
                            edit = Some((i, i))
                        }
                    });
                }
                if let Some((a, b)) = edit {
                    if a == b {
                        c.pool.remove(a);
                    } else {
                        c.pool.swap(a, b)
                    }
                }
                ui.text_input(&mut self.pool_query)
                    .placeholder("搜索英雄名称或编号")
                    .clearable();
                let heroes: Vec<_> = self
                    .dict
                    .assets
                    .iter()
                    .filter(|a| {
                        a.icon.starts_with("champion")
                            && (a.name.contains(self.pool_query.trim())
                                || a.id.to_string() == self.pool_query.trim())
                            && !c.pool.contains(&a.id)
                    })
                    .collect();
                ui.text(format!("可添加 {} 位英雄", heroes.len())).muted();
                for row in heroes.chunks(4).take(if self.pool_query.is_empty() {
                    2
                } else {
                    usize::MAX
                }) {
                    ui.row().gap(8).children(|ui| {
                        for a in row {
                            self.icon(ui, "champion", a.id, 30);
                            if ui.button(format!("+ {}", a.name)).w(135).clicked() {
                                c.pool.push(a.id)
                            }
                        }
                    });
                }
            });
            ui.card().w_fill().p(20).gap(10).children(|ui| {
                ui.heading("客户端与数据联动");
                ui.switch(&mut c.history, "选人和开局同步全员 SGP 战绩并分析开黑");
                ui.tabs(
                    &mut c.count,
                    &[(10, "近 10 场"), (20, "近 20 场"), (30, "近 30 场")],
                );
                ui.text("判定开黑所需同队场次");
                ui.tabs(
                    &mut self.min,
                    &[(2, "2 场"), (3, "3 场"), (4, "4 场"), (5, "5 场")],
                );
                ui.switch(&mut c.archive, "归档本人及全员同步战绩与原始 JSON");
                ui.text("关闭后停止新增归档，保留旧记录。全员同步仅暂存于当前阶段内存。");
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
                ui.text("自动切换无边框 · 尚未开放").muted();
            });
        });
        self.automation = c;
    }
}
