use super::*;

#[derive(Default)]
pub(super) struct Navigation {
    about: bool,
    group: usize,
    query: String,
}

const RIOT_NOTICE: &str = "峡谷档案（LolHelper） isn't endorsed by Riot Games and doesn't reflect the views or opinions of Riot Games or anyone officially involved in producing or managing Riot Games properties. Riot Games, and all associated properties are trademarks or registered trademarks of Riot Games, Inc.";

const GROUPS: &[(usize, &str, &str)] = &[
    (
        1,
        "更新",
        "助手升级 github 获取新版 程序版本 检查更新 帮助 许可 关于与致谢 独立产品声明 riot games",
    ),
    (
        2,
        "客户端",
        "选人时自动提示 套路 游戏大厅 连接 重新检测 重检 目录 自动识别 sgp 会话缓存",
    ),
    (
        3,
        "网络",
        "资料网络 系统代理 直连 指定 http proxy 测试连接 图标",
    ),
    (
        4,
        "同步",
        "游戏资料同步 数据更新 资料版本 cdragon aramhex 英雄 装备 海克斯 召唤师技能",
    ),
    (
        5,
        "外观",
        "外观主题 颜色 强调色 蓝色 青绿 紫色 深色 浅色 亮色 暗色 跟随系统 同步提醒",
    ),
    (6, "归档", "本地归档 sqlite 数据库 战绩 场次 体积"),
];

impl Navigation {
    pub(super) fn search(&mut self, ui: &mut Ui) {
        if ui
            .text_input(&mut self.query)
            .icon(I::Search)
            .placeholder("搜索设置")
            .clearable()
            .w(168)
            .changed()
        {
            self.group = 0;
        }
    }
}

impl Dashboard {
    pub(super) fn settings(&mut self, ui: &mut Ui) {
        let nav = &mut self.settings_nav;
        let mut tabs = vec![(0, "全部")];
        tabs.extend(GROUPS.iter().map(|&(id, name, _)| (id, name)));
        let mut selected = if nav.query.trim().is_empty() {
            nav.group
        } else {
            usize::MAX
        };
        if ui.tabs(&mut selected, &tabs).changed() {
            nav.group = selected;
            nav.query.clear();
        }
        let query = nav.query.trim().to_lowercase();
        let visible = GROUPS
            .iter()
            .filter(|&&(id, name, words)| {
                (nav.group == 0 || nav.group == id)
                    && query
                        .split_whitespace()
                        .all(|word| name.contains(word) || words.contains(word))
            })
            .map(|g| g.0)
            .collect::<Vec<_>>();
        ui.key(&visible, |ui| {
            ui.scroll().fill().gap(12).children(|ui| {
                if visible.is_empty() {
                    ui.card().w_fill().p(20).gap(10).children(|ui| {
                        ui.heading("没有找到相关设置");
                        ui.text("试试「代理」「颜色」或「版本」").muted();
                        if ui.button("清空搜索").clicked() {
                            self.settings_nav = Navigation::default();
                        }
                    });
                }
                for &id in &visible {
                    ui.key(id, |ui| {
                        if id == 1 {
                            self.release.show(ui);
                            if ui.button("关于与致谢").clicked() {
                                self.settings_nav.about ^= true;
                            }
                            if !self.settings_nav.about {
                                return;
                            }
                            ui.card().w_fill().p(14).gap(4).children(|ui| {
                                ui.text("峡谷档案是独立产品，未获 Riot Games 背书。")
                                    .muted();
                                ui.text(
                                    "更新后助手会自动重启。连接异常时，请在「客户端」重新检测。",
                                )
                                .w_fill();
                                ui.text(RIOT_NOTICE).w_fill().text_sm().muted().selectable();
                                for line in include_str!("../../../NOTICE.txt")
                                    .lines()
                                    .skip(3)
                                    .filter(|s| !s.is_empty())
                                {
                                    ui.text(line).w_fill().text_sm().muted().selectable();
                                }
                            });
                            return;
                        }
                        ui.card().w_fill().p(14).gap(8).children(|ui| match id {
                            2 => {
                                self.tips_switch(ui);
                                self.client_settings(ui);
                                ui.text(match self.valid_cache() {
                                    Some((r, m)) => format!(
                                        "SGP 会话缓存 · {} · 剩余 {m} 分钟",
                                        region_label(r)
                                    ),
                                    None => "SGP 会话缓存 · 未缓存".into(),
                                });
                            }
                            3 => {
                                self.network_settings(ui);
                                ui.text("资料代理不影响游戏大厅连接").muted();
                            }
                            4 => {
                                ui.heading("游戏资料同步");
                                ui.text("仅刷新游戏数据，不升级助手程序").muted();
                                if self.network.pending() && !visible.contains(&3) {
                                    ui.text("请先在「网络」中保存资料网络设置");
                                }
                                self.sync_button(ui);
                                self.sync_feedback(ui);
                                let count = |k: &str| {
                                    self.dict
                                        .assets
                                        .iter()
                                        .filter(|a| a.icon.starts_with(k))
                                        .count()
                                };
                                ui.text(format!(
                                    "资料版本 · CDragon {} · AramHex {}",
                                    self.dict.patch_version, self.meta.patch_version
                                ));
                                ui.text(format!(
                                    "英雄 {} · 装备 {} · 海克斯 {} · 召唤师技能 {}",
                                    count("champion"),
                                    count("item"),
                                    count("augment"),
                                    count("spell")
                                ));
                            }
                            5 => {
                                ui.heading("外观主题");
                                if ui.tabs(&mut self.mode, &MODES).changed() {
                                    ui.set_appearance(self.mode);
                                }
                                self.visual_settings(ui);
                                // 后续选人提示偏好可在此独立接入。
                            }
                            6 => {
                                ui.heading("SQLite · 本地归档");
                                ui.text(&self.path).muted();
                                ui.row().w_fill().children(|ui| {
                                    metric(ui, "归档场次", self.games.len());
                                    metric(
                                        ui,
                                        "数据库体积",
                                        format!("{:.1} KiB", self.bytes as f64 / 1024.),
                                    );
                                });
                            }
                            _ => unreachable!(),
                        });
                    });
                }
            })
        });
    }
}

#[test]
fn settings_navigation_offscreen() -> Result<()> {
    for (width, dark) in [(720., true), (1080., false)] {
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.page = 4;
        app.mode = if dark {
            Appearance::Dark
        } else {
            Appearance::Light
        };
        let mut ctx = cpui::Context::new(palette(dark));
        let mut buf = cpui::Offscreen::new(width, 680., 1.)?;
        macro_rules! settle {
            () => {
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut app);
                }
            };
        }
        macro_rules! locate {
            ($name:expr) => {{
                let r = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find(|(_, n)| {
                        n.label().or(n.value()) == Some($name) || n.placeholder() == Some($name)
                    })
                    .and_then(|(_, n)| n.bounds())
                    .unwrap_or_else(|| panic!("missing {}", $name));
                assert!(
                    r.x0 >= 194. && r.x1 <= width as f64 && r.y0 >= 0. && r.y1 <= 680.,
                    "{} {r:?}",
                    $name
                );
                r
            }};
        }
        macro_rules! click {
            ($name:expr) => {{
                let r = locate!($name);
                ctx.input.pointer =
                    Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = false;
                ctx.input.released = true;
                settle!();
            }};
        }
        settle!();
        for (group, control) in [
            ("客户端", "重新检测"),
            ("网络", "测试连接"),
            ("同步", "同步最新数据"),
            ("外观", "强调色"),
            ("归档", "归档场次"),
        ] {
            click!(group);
            locate!(control);
            if group == "客户端" {
                click!("选人时自动提示");
                assert_eq!(app.db.setting("selection_tips_auto")?.as_deref(), Some("1"));
            }
        }
        click!("更新");
        assert_eq!(app.settings_nav.group, 1);
        locate!("检查更新");
        click!("关于与致谢");
        locate!("MIT License");
        let heading = locate!("峡谷档案是独立产品，未获 Riot Games 背书。");
        let notice = locate!(RIOT_NOTICE);
        assert!(notice.y0 >= heading.y1 && notice.height() >= 30.);
        click!("搜索设置");
        ctx.input.text = "代理".into();
        settle!();
        locate!("测试连接");
        ctx.input.text = "无匹配".into();
        settle!();
        click!("清空搜索");
        assert!(app.settings_nav.query.is_empty());
        click!("网络");
        click!("指定 HTTP 代理");
        locate!("保存资料网络");
        click!("同步");
        locate!("请先在「网络」中保存资料网络设置");
    }
    Ok(())
}
