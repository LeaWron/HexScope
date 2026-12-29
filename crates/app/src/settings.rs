use super::*;

#[derive(Default)]
pub(super) struct Navigation {
    pub(super) ready_mode: u32,
    pub(super) ocr: bool,
    about: bool,
    details: bool,
    pub(super) group: usize,
    query: String,
}

const GROUPS: &[(usize, &str, &str)] = &[
    (
        0,
        "工具箱",
        "局内浮窗 浮窗位置 背景透明度 拖动 识别详情 补录 全屏 无边框 视频设置 局内海克斯推荐 商店 出门装 热门装备 鞋子 核心组合 默认打开 出装页签 自动化 恢复 快捷键 F9 F10 对局流程 极地大乱斗 快速匹配 征召 盲选 单排 双排 灵活排位 巅峰赛 经典模式版 自动接受对局 自动拒绝对局 暂停 延迟 赛后自动点赞 开黑队友 kda 随机 自动续局 返回房间 重新匹配 海克斯大乱斗 选人时自动打开独立窗口 套路 备战席一键快速换人 自动抢选心仪英雄池 保留 优先级 自动同步大乱斗双召 闪现 雪球 分段 客户端与数据联动 sgp 自动加载双方战绩 显示闪现异位标签 归档 同队 场次",
    ),
    (
        1,
        "客户端",
        "诊断日志 打开日志目录 游戏大厅 连接 重新检测 重检 游戏目录 自动识别 手动粘贴 主窗口关闭策略 关闭行为 点击右上角 标题栏 × 关闭到系统托盘 最小化到托盘 直接退出 退出应用 每次询问",
    ),
    (
        2,
        "网络",
        "资料连接 系统代理 直连 指定 http proxy 测试连接 图标 游戏资料同步 同步最新数据 数据更新 资料版本 cdragon aramkit 英雄 装备 海克斯 召唤师技能 胜率 出装 统计",
    ),
    (
        3,
        "本地缓存",
        "本地档案 本地归档 sqlite 数据库 战绩 场次 体积 sgp 会话缓存",
    ),
    (
        4,
        "关于",
        "外观主题 颜色 强调色 默认 蓝色 青绿 紫色 深色 浅色 亮色 暗色 跟随系统 同步提醒 助手升级 github 获取新版 当前版本 自动检查更新 接收测试版更新 立即更新 帮助 许可 关于与致谢 riot games",
    ),
];

impl Navigation {
    pub(super) fn search(&mut self, ui: &mut Ui) {
        if ui
            .text_input(&mut self.query)
            .icon(I::Search)
            .placeholder("搜索设置")
            .clearable()
            .w(220)
            .changed()
        {
            self.group = 0;
        }
    }
}

impl Dashboard {
    pub(super) fn settings(&mut self, ui: &mut Ui) {
        let nav = &mut self.settings_nav;
        let tabs: Vec<_> = GROUPS.iter().map(|&(id, name, _)| (id, name)).collect();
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
                (!query.is_empty() || nav.group == id)
                    && query.split_whitespace().all(|word| {
                        let word = if word == "x" { "×" } else { word };
                        name.contains(word) || words.contains(word)
                    })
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
                        if id == 0 {
                            self.controls(ui);
                            return;
                        }
                        if id == 4 {
                            ui.card().w_fill().p(16).gap(12).children(|ui| {
                                ui.heading("外观主题");
                                if ui.tabs(&mut self.mode, &MODES).changed() {
                                    ui.set_appearance(self.mode);
                                }
                                self.visual_settings(ui);
                            });
                            self.release.show(ui, &self.db);
                            if ui.button("关于与致谢").clicked() {
                                self.settings_nav.about ^= true;
                            }
                            if !self.settings_nav.about {
                                return;
                            }
                            ui.card().w_fill().p(16).gap(8).children(|ui| {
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
                        if id == 1 {
                            skin::section(ui, I::Zap, "游戏客户端", |ui| {
                                self.client_settings(ui)
                            });
                            #[cfg(any(windows, test))]
                            ui.card().w_fill().p(16).gap(12).children(|ui| {
                                self.tray.settings(ui, &self.db);
                            });
                            return;
                        }
                        ui.card().w_fill().p(16).gap(12).children(|ui| match id {
                            2 => {
                                self.network_settings(ui);
                                ui.heading("游戏资料同步");
                                self.sync_button(ui);
                                self.sync_feedback(ui);
                                for (name, version, date) in [
                                    ("英雄资料", &self.dict.patch_version, ""),
                                    (
                                        "ARAMKit 统计",
                                        &self.meta.patch_version,
                                        self.meta.kit.date.as_str(),
                                    ),
                                ] {
                                    let value = if matches!(version.trim(), "" | "演示") {
                                        "待同步"
                                    } else {
                                        version.as_str()
                                    };
                                    ui.text(
                                        format!("{name}  {value} {date}").trim_end().to_owned(),
                                    )
                                    .muted();
                                }
                            }
                            3 => {
                                ui.heading("本地档案");
                                ui.row().w_fill().gap(24).items_center().children(|ui| {
                                    if self.games.is_empty() {
                                        ui.text("暂无本地战绩").muted();
                                    } else {
                                        metric(ui, "归档场次", self.games.len());
                                    }
                                    if self.games.is_empty() || self.bytes == 0 {
                                        return;
                                    }
                                    metric(
                                        ui,
                                        "数据库体积",
                                        format!("{:.1} KiB", self.bytes as f64 / 1024.),
                                    );
                                });
                                if let Some((region, minutes)) =
                                    self.valid_cache().filter(|(r, _)| !r.trim().is_empty())
                                {
                                    let left = if minutes == 0 {
                                        "不足 1 分钟".into()
                                    } else {
                                        format!("{minutes} 分钟")
                                    };
                                    ui.text(format!("{} · 会话剩余 {left}", region_label(region)));
                                }
                                if !self.path.is_empty() {
                                    ui.row().gap(8).items_center().children(|ui| {
                                        let mut on = crate::diag::enabled();
                                        if ui.switch(&mut on, "诊断日志").changed() {
                                            crate::diag::enable(on);
                                        }
                                        if ui.button("打开日志目录").clicked() {
                                            crate::diag::open(&self.path);
                                        }
                                    });
                                    if ui
                                        .button(if self.settings_nav.details {
                                            "收起数据库路径"
                                        } else {
                                            "查看数据库路径"
                                        })
                                        .clicked()
                                    {
                                        self.settings_nav.details ^= true;
                                    }
                                    if self.settings_nav.details {
                                        ui.text(&self.path).w_fill().selectable();
                                    }
                                }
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
        ctx.set_themes(palette(false), palette(true));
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
                        (n.label().or(n.value()) == Some($name) || n.placeholder() == Some($name))
                            && ($name != "海克斯大乱斗" || n.bounds().is_some_and(|r| r.y0 > 100.))
                    })
                    .and_then(|(_, n)| n.bounds())
                    .unwrap_or_else(|| panic!("missing {}", $name));
                assert!(
                    r.x0 >= 0. && r.x1 <= width as f64 && r.y0 >= 0. && r.y1 <= 680.,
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
        assert_eq!(
            GROUPS.iter().map(|g| g.1).collect::<Vec<_>>(),
            ["工具箱", "客户端", "网络", "本地缓存", "关于"]
        );
        for (group, control) in [
            ("工具箱", "自动接受对局"),
            ("客户端", "重新检测"),
            ("网络", "测试连接"),
            ("本地缓存", "暂无本地战绩"),
            ("关于", "强调色"),
        ] {
            if group != "工具箱" {
                click!(group);
            }
            locate!(control);
            if let Some(dir) = std::env::var_os("SETTINGS_QA") {
                std::fs::write(
                    std::path::PathBuf::from(dir).join(format!("{width}-{group}.rgb")),
                    buf.snapshot()
                        .pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                        .collect::<Vec<_>>(),
                )?;
            }
            if group == "关于" && crate::local_profile::PREVIEW {
                locate!("本地开发版");
                for label in ["自动检查更新", "接收测试版更新", "检查更新", "立即更新"]
                {
                    assert!(
                        !ctx.accessibility()
                            .nodes
                            .iter()
                            .any(|(_, n)| n.label().or(n.value()) == Some(label)),
                        "{label}"
                    );
                }
                assert_eq!(app.db.setting("auto_check_updates")?, None);
                assert_eq!(app.db.setting("include_rc_updates")?, None);
            } else if group == "关于" {
                for value in ["0", "1"] {
                    click!("自动检查更新");
                    assert_eq!(
                        app.db.setting("auto_check_updates")?.as_deref(),
                        Some(value)
                    );
                    if value == "0" {
                        for rc in ["1", "0"] {
                            click!("接收测试版更新");
                            assert_eq!(app.db.setting("include_rc_updates")?.as_deref(), Some(rc));
                            assert_eq!(app.db.setting("auto_check_updates")?.as_deref(), Some("0"));
                        }
                        click!("检查更新");
                        settle!();
                        locate!("请使用正式版安装包升级");
                    }
                }
            }
            if group == "客户端" {
                for (label, value) in [
                    ("最小化到托盘", "tray"),
                    ("退出应用", "exit"),
                    ("每次询问", "ask"),
                ] {
                    click!(label);
                    assert_eq!(app.db.setting("main_close_policy")?.as_deref(), Some(value));
                }
                click!("重新检测");
                locate!("检测服务未启动");
            }
            if group == "工具箱" {
                locate!("背景透明度");
                let slider = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find(|(_, n)| n.numeric_value() == Some(55.))
                    .and_then(|(_, n)| n.bounds())
                    .expect("透明度滑块");
                ctx.input.pointer = Some((
                    (slider.x0 * 0.2 + slider.x1 * 0.8) as f32,
                    ((slider.y0 + slider.y1) / 2.) as f32,
                ));
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = false;
                ctx.input.released = true;
                settle!();
                click!("左上");
                std::thread::sleep(std::time::Duration::from_millis(220));
                settle!();
                click!("右下");
                let stored: [i32; 3] =
                    serde_json::from_str(&app.db.setting("game_window_style")?.expect("浮窗设置"))?;
                assert_eq!(&stored[0..2], &[9800, 9800]);
                assert!(stored[2] > 70 && stored[2] < 90, "{stored:?}");
                click!("自动接受对局");
                assert!(AutomationConfig::load(&app.db)?.ready[&2400].accept);
                let saved = app.db.setting("automation")?;
                click!("暂停自动化");
                assert!(app.client.paused);
                assert_eq!(saved, app.db.setting("automation")?);
                click!("客户端");
                click!("工具箱");
                locate!("自动化已暂停 · 本次运行");
                if let Some(dir) = std::env::var_os("SETTINGS_QA") {
                    std::fs::write(
                        std::path::PathBuf::from(dir).join(format!("{width}-暂停.rgb")),
                        buf.snapshot()
                            .pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                            .collect::<Vec<_>>(),
                    )?;
                }
                click!("自动拒绝对局");
                assert_eq!(saved, app.db.setting("automation")?);
                click!("自动接受对局");
                click!("恢复自动化");
                assert!(!app.client.paused);
                let after = AutomationConfig::load(&app.db)?;
                assert!(!after.ready[&2400].accept && after.archive);
                click!("自动接受对局");
                click!("自动拒绝对局");
                let rule = AutomationConfig::load(&app.db)?.ready[&2400];
                assert!(rule.decline && !rule.accept);
                click!("暂停自动接受与拒绝");
                assert!(AutomationConfig::load(&app.db)?.ready[&2400].pause);
                click!("海克斯大乱斗");
                std::thread::sleep(std::time::Duration::from_millis(220));
                settle!();
                if let Some(dir) = std::env::var_os("SETTINGS_QA") {
                    std::fs::write(
                        std::path::PathBuf::from(dir).join(format!("{width}-工具箱-模式.rgb")),
                        buf.snapshot()
                            .pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                            .collect::<Vec<_>>(),
                    )?;
                }
                click!("极地大乱斗");
                assert_eq!(app.settings_nav.ready_mode, 450);
                click!("自动接受对局");
                let saved = AutomationConfig::load(&app.db)?;
                assert!(saved.ready[&450].accept && !saved.ready[&450].pause);
                assert!(saved.ready[&2400].decline && saved.ready[&2400].pause);
                assert!(app.tips.auto);
                click!("选人时自动打开独立窗口");
                assert_eq!(app.db.setting("selection_tips_auto")?.as_deref(), Some("0"));
                click!("选人时自动打开独立窗口");
                assert_eq!(app.db.setting("selection_tips_auto")?.as_deref(), Some("1"));
            }
            if group == "网络" {
                locate!("同步最新数据");
            }
        }
        click!(if dark { "浅色" } else { "深色" });
        assert_eq!(
            app.mode,
            if dark {
                Appearance::Light
            } else {
                Appearance::Dark
            }
        );
        std::thread::sleep(std::time::Duration::from_millis(300));
        settle!();
        assert_ne!(ctx.theme().is_dark(), dark);
        if crate::local_profile::PREVIEW {
            locate!("本地开发版");
        } else {
            locate!("检查更新");
        }
        click!("青绿");
        click!("关于与致谢");
        locate!("《英雄联盟》游戏文本版权归 Riot Games, Inc. 所有。");
        click!("搜索设置");
        ctx.input.text = "X".into();
        settle!();
        locate!("点击主窗口右上角 × 时");
        locate!("每次询问");
        app.settings_nav.query.clear();
        ctx.input.text = "代理".into();
        settle!();
        locate!("测试连接");
        ctx.input.text = "无匹配".into();
        settle!();
        click!("清空搜索");
        assert!(app.settings_nav.query.is_empty());
        click!("网络");
        click!("指定 HTTP 代理");
        locate!("保存连接设置");
        click!("对局");
        click!("设置");
        locate!("自动接受对局");
        click!("网络");
        locate!("保存连接设置");
        click!("搜索设置");
        ctx.input.text = "自动抢选".into();
        settle!();
        locate!("自动接受对局");
        click!("网络");
        app.automation.honor = true;
        click!("对局");
        let shortcut = format!("自动化 {} 项", app.automation.enabled());
        click!(shortcut.as_str());
        locate!("自动接受对局");
    }
    Ok(())
}
