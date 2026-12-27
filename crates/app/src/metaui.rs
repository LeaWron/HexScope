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
            tone: tone.parse().ok().filter(|n| *n < 4).unwrap_or_default(),
            silent: flag == "1",
        })
    }
    fn save(&self, db: &Storage) -> Result<()> {
        db.save_setting(KEY, &format!("{},{}", self.tone, self.silent as u8))
    }
    pub(super) fn apply(self, ui: &mut Ui) {
        let theme = |dark| {
            let t = palette(dark);
            let accent = match self.tone {
                1 => Color::hex(if dark { 0x24ac95 } else { 0x007566 }),
                2 => Color::hex(if dark { 0xa384ff } else { 0x6940c3 }),
                3 => Color::hex(if dark { 0x508cff } else { 0x225eca }),
                _ => t.accent,
            };
            t.with_accent(accent)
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
        ui.tabs(
            &mut next.tone,
            &[(0, "默认"), (1, "青绿"), (2, "紫色"), (3, "蓝色")],
        );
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
            ui.heading(format!("{} · 常见海克斯", BAND_NAMES[self.band]));
            ui.text("按结算持有场次 · 不含低样本").muted();
            let mut rows = ordered(h)
                .into_iter()
                .filter(|a| !a.low_sample && a.games > 0 && a.games <= h.games)
                .take(3)
                .peekable();
            if rows.peek().is_none() {
                ui.text("当前分段样本不足").muted();
            }
            for a in rows {
                self.augment_row(ui, h, a);
            }
        });
    }
    pub(super) fn reset_comparison(&mut self) {
        self.comparison = Default::default();
        self.rarity = 0;
        self.paging.page = 0;
        self.paging.filter = None;
    }
    fn augment_row(&self, ui: &mut Ui, h: &ChampionMeta, a: &AugmentMeta) {
        Comparison::default().row(self, ui, h, a, true);
    }
}
const GROUPS: [&str; 6] = [
    "核心三件套",
    "出门装",
    "鞋子",
    "核心装备",
    "热门装备",
    "海克斯专属出装",
];
#[derive(Default)]
pub(super) struct Comparison {
    pub(super) history: pairs::History,
    scope: Option<(i64, usize)>,
    ids: Vec<i64>,
    group: Option<&'static str>,
    query: String,
    picks: String,
    slot: Option<usize>,
    error: Option<&'static str>,
}
pub(super) fn ordered(h: &ChampionMeta) -> Vec<&AugmentMeta> {
    let mut counts = std::collections::BTreeMap::new();
    for a in &h.augments {
        *counts.entry(a.id).or_insert(0usize) += 1;
    }
    let mut rows = h
        .augments
        .iter()
        .filter(|a| a.id > 0 && counts[&a.id] == 1)
        .collect::<Vec<_>>();
    rows.sort_by_key(|a| {
        (
            std::cmp::Reverse(if a.games <= h.games { a.games } else { 0 }),
            a.id,
        )
    });
    rows
}
pub(super) fn name(ui: &mut Ui, label: &str) {
    wrapped_name(ui, label, 16);
}
fn wrapped_name(ui: &mut Ui, label: &str, width: usize) {
    for part in label.chars().collect::<Vec<_>>().chunks(width) {
        ui.text(part.iter().collect::<String>()).font_bold();
    }
}

pub(super) fn title(dict: &MetaSnapshot, id: i64) -> Option<&str> {
    let mut entries = dict
        .assets
        .iter()
        .filter(|x| x.id == id && x.icon.starts_with("augment/"));
    let name = entries.next()?.name.trim();
    (!name.is_empty() && entries.next().is_none()).then_some(name)
}

#[derive(Debug, PartialEq)]
pub(crate) struct PickScore {
    pub label: &'static str,
}
pub(crate) mod tactics;
pub(crate) fn score_choices(h: &ChampionMeta, dict: &MetaSnapshot, ids: &[i64]) -> Vec<PickScore> {
    ids.iter()
        .map(|&id| {
            let mut rows = h.augments.iter().filter(|a| a.id == id);
            let label = match rows.next() {
                Some(a)
                    if id > 0
                        && rows.next().is_none()
                        && ids.iter().filter(|&&x| x == id).count() == 1
                        && a.games > 0
                        && a.games <= h.games =>
                {
                    if a.low_sample {
                        "低样本"
                    } else if title(dict, id).is_none() {
                        "缺少词条"
                    } else {
                        "可选"
                    }
                }
                _ => "暂无数据",
            };
            PickScore { label }
        })
        .collect()
}
const SEP: [char; 7] = [',', '，', '、', ';', '；', '\n', '\t'];
fn parse_round(
    h: &ChampionMeta,
    dict: &MetaSnapshot,
    text: &str,
) -> std::result::Result<Vec<i64>, &'static str> {
    let clean = text.replace("\r\n", "\n");
    let parts = clean.trim().split(SEP).map(str::trim).collect::<Vec<_>>();
    if !(3..=4).contains(&parts.len()) || parts.contains(&"") {
        return Err("请输入 3 或 4 个非空全名或 ID");
    }
    parts
        .into_iter()
        .map(|key| {
            let mut matches = h
                .augments
                .iter()
                .filter(|a| a.id.to_string() == key || title(dict, a.id) == Some(key));
            let id = matches
                .next()
                .ok_or("未找到完整名称或 ID，请核对本分段")?
                .id;
            if matches.next().is_some()
                || (id.to_string() != key
                    && dict.assets.iter().any(|x| {
                        x.id != id && x.icon.starts_with("augment/") && x.name.trim() == key
                    }))
            {
                return Err("名称有歧义，请改用唯一 ID");
            }
            Ok(id)
        })
        .collect()
}
impl Comparison {
    pub(super) fn bind(&mut self, id: i64, band: usize) -> bool {
        let scope = Some((id, band));
        if self.scope == scope {
            return false;
        }
        *self = Self {
            scope,
            ..Default::default()
        };
        true
    }

    fn cancel(&mut self) {
        self.slot = None;
        self.error = None;
        self.picks.clear();
    }
    fn add(&mut self, id: i64) {
        if self.ids.contains(&id) {
            self.error = Some("该候选已在本轮中");
            return;
        }
        if let Some(i) = self.slot {
            self.ids[i] = id
        } else if self.ids.len() < 4 {
            self.ids.push(id)
        } else {
            self.error = Some("已选满，请先指定替换位置");
            return;
        }
        self.cancel();
    }
    pub(crate) fn set_round(
        &mut self,
        h: &ChampionMeta,
        band: usize,
        ids: &[i64],
    ) -> std::result::Result<(), &'static str> {
        if self.scope != Some((h.id, band)) {
            return Err("英雄或分段已变化");
        }
        if !(3..=4).contains(&ids.len()) {
            return Err("整轮需要 3 或 4 项");
        }
        for (i, &id) in ids.iter().enumerate() {
            if ids[..i].contains(&id) {
                return Err("候选重复，请检查输入");
            }
            if id <= 0 || h.augments.iter().filter(|a| a.id == id).count() != 1 {
                return Err("本分段缺少唯一条目");
            }
        }
        self.ids = ids.to_vec();
        self.cancel();
        Ok(())
    }
    fn quick(&mut self, app: &Dashboard, ui: &mut Ui, h: &ChampionMeta) {
        if let Some(i) = self.slot {
            ui.row().gap(8).children(|ui| {
                ui.text(format!("替换第 {} 项 · 点选新候选", i + 1));
                if ui.button("取消替换").clicked() {
                    self.cancel()
                }
            });
        } else {
            ui.text("按原序点选，或粘贴 3–4 个全名或 ID").muted();
            ui.text("逗号或换行分隔 · 载入整轮会覆盖当前候选").muted();
        }
        ui.row().gap(6).items_center().children(|ui| {
            let old = self.picks.clone();
            ui.text_input(&mut self.picks)
                .multiline(2)
                .placeholder("搜名称片段或 ID")
                .clearable()
                .w(202)
                .response();
            if old != self.picks {
                self.error = None
            }
            if self.slot.is_none() && ui.button("载入整轮").clicked() {
                self.error = parse_round(h, &app.dict, &self.picks)
                    .and_then(|ids| self.set_round(h, app.band, &ids))
                    .err();
            }
        });
        if let Some(e) = self.error {
            ui.text(e).muted();
        }
        let key = self.picks.trim();
        if key.is_empty() {
            return;
        }
        if key.contains(SEP) {
            if self.slot.is_some() {
                ui.text("替换时请只查一项");
            }
            return;
        }
        let mut hits = ordered(h)
            .into_iter()
            .filter(|a| {
                a.id.to_string().contains(key)
                    || title(&app.dict, a.id).is_some_and(|n| n.contains(key))
            })
            .collect::<Vec<_>>();
        hits.sort_by_key(|a| a.id.to_string() != key && title(&app.dict, a.id) != Some(key));
        if hits.is_empty() {
            ui.text("无匹配，请核对名称或 ID").muted();
        }
        if hits.len() > 1 {
            ui.text(format!(
                "匹配 {} 项，按 ID 核对 · 最多显示 5 项",
                hits.len()
            ))
            .muted();
        }
        for a in hits.into_iter().take(5) {
            let mut clicked = false;
            ui.row().gap(6).items_center().children(|ui| {
                ui.column().children(|ui| {
                    wrapped_name(ui, title(&app.dict, a.id).unwrap_or("缺少词条"), 12);
                    ui.text(format!("ID {}", a.id)).muted();
                });
                if self.ids.contains(&a.id) {
                    ui.text("已选");
                } else if self.slot.is_some() || self.ids.len() < 4 {
                    clicked = ui
                        .button(if self.slot.is_some() {
                            "换入"
                        } else {
                            "加入"
                        })
                        .clicked();
                } else {
                    ui.text("已选满");
                }
            });
            if clicked {
                self.add(a.id);
                break;
            }
        }
    }
    pub(super) fn has_mage_candidate(&self, dict: &MetaSnapshot) -> bool {
        self.ids.iter().any(|&id| title(dict, id) == Some("大法师"))
    }

    pub(super) fn summary(&mut self, app: &Dashboard, ui: &mut Ui, h: &ChampionMeta) {
        ui.row().items_center().gap(10).children(|ui| {
            if self.ids.is_empty() {
                ui.heading("本轮候选");
            } else {
                ui.heading(format!("本轮候选 · {}/4", self.ids.len()));
            }
            if !self.ids.is_empty() && ui.button("清空本轮").clicked() {
                self.ids.clear();
                self.cancel();
            }
        });
        self.quick(app, ui, h);
        if !self.ids.is_empty() {
            if self.ids.len() == 4 {
                ui.text("已选满 · 点替换可换入新候选").muted();
            }
            let scores = app.choice_advice(h, &self.ids, app.band == 0).picks;
            for (i, (id, score)) in self.ids.clone().into_iter().zip(scores).enumerate() {
                if let Some(a) = h.augments.iter().find(|a| a.id == id) {
                    ui.row().items_center().gap(6).children(|ui| {
                        ui.text(format!("{} · {}", i + 1, score.caption()))
                            .font_bold();
                        app.scoped_icon(app.band, ui, "augment", id, 24, Some(h.id));
                        let label = title(&app.dict, id)
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("ID {id}"));
                        ui.column().children(|ui| wrapped_name(ui, &label, 9));
                        ui.spacer();
                        if self.slot == Some(i) {
                            ui.text("待替换");
                        } else if ui.button("替换").clicked() {
                            self.cancel();
                            self.slot = Some(i);
                        }
                        if ui.button("移除").clicked() {
                            self.cancel();
                            self.ids.remove(i);
                        }
                    });
                    if !score.reason.is_empty() {
                        wrapped_name(ui, &score.reason, 18);
                    }
                    if let Some(pct) = h.augment_hold_pct(id) {
                        ui.text(format!("结算持有 {} 场 · {pct:.2}%", a.games))
                            .muted();
                    }
                    if self.ids.len() <= i || self.ids[i] != id {
                        break;
                    }
                    if let Some(r) = app
                        .meta
                        .equipment
                        .get(&h.id)
                        .into_iter()
                        .flatten()
                        .filter(|r| {
                            r.group == GROUPS[5]
                                && r.augment == Some(id)
                                && !r.ids.is_empty()
                                && r.games > 0
                        })
                        .min_by_key(|r| (std::cmp::Reverse(r.games), &r.ids))
                    {
                        wrapped_name(
                            ui,
                            &format!(
                                "专属搭配 · {}{}",
                                app.names("item", &r.ids),
                                if r.low_sample { " · 低样本" } else { "" }
                            ),
                            20,
                        );
                    }
                }
            }
        }
        self.history.show(app, ui, h.id, &self.ids);
        ui.heading("本页海克斯");
    }
    pub(super) fn row(
        &mut self,
        app: &Dashboard,
        ui: &mut Ui,
        h: &ChampionMeta,
        a: &AugmentMeta,
        summary: bool,
    ) {
        let selected = self.ids.contains(&a.id);
        let asset = app
            .dict
            .assets
            .iter()
            .find(|x| x.id == a.id && x.icon.starts_with("augment/"));
        let label = asset
            .map(|x| x.name.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("ID {}", a.id));
        let rarity = match asset.and_then(|x| x.rarity.as_deref()) {
            Some("prismatic") => "棱彩",
            Some("gold") => "黄金",
            Some("silver") => "白银",
            _ => "未知",
        };
        ui.row().items_center().w_fill().gap(6).children(|ui| {
            app.scoped_icon(app.band, ui, "augment", a.id, 26, Some(h.id));
            ui.column().children(|ui| {
                wrapped_name(ui, &label, 12);
            });
            ui.spacer();
            if selected {
                if ui
                    .button(if summary {
                        "移除"
                    } else {
                        "已选 · 取消"
                    })
                    .clicked()
                {
                    self.cancel();
                    self.ids.retain(|id| *id != a.id);
                }
            } else if !summary {
                if self.ids.len() == 4 && self.slot.is_none() {
                    ui.text("已选满").muted();
                } else if ui
                    .button(if self.slot.is_some() {
                        "换入"
                    } else {
                        "加入本轮"
                    })
                    .clicked()
                {
                    self.add(a.id);
                }
            }
        });

        let hold = h
            .augment_hold_pct(a.id)
            .map(|v| format!("{v:.2}%"))
            .unwrap_or_else(|| "—".into());
        ui.row().gap(8).items_center().children(|ui| {
            ui.text(format!("结算持有率 {hold}")).text_size(13);
        });
        ui.row().gap(8).children(|ui| {
            ui.text(rarity).muted();
            if a.games == 0 || a.games > h.games {
                ui.text("暂无样本").muted();
            } else {
                ui.text(format!("结算持有 {} 场", a.games)).muted();
                if a.low_sample {
                    ui.text("低样本").muted();
                }
            }
        });
    }
    fn matches<'a>(
        &'a self,
        app: &'a Dashboard,
        rows: &'a [Recommendation],
        group: &'static str,
    ) -> impl Iterator<Item = &'a Recommendation> + Clone {
        let key = self.query.trim();
        rows.iter().filter(move |r| {
            r.group == group
                && self.group.is_none_or(|g| g == group)
                && (key.is_empty()
                    || r.ids
                        .iter()
                        .any(|id| id.to_string().contains(key) || app.item_name(*id).contains(key)))
        })
    }
    pub(super) fn equipment(&mut self, app: &Dashboard, ui: &mut Ui, h: &ChampionMeta) {
        ui.heading("装备推荐");
        let Some(rows) = app
            .meta
            .equipment
            .get(&h.id)
            .filter(|rows| !rows.is_empty())
        else {
            ui.text("暂无装备推荐数据").muted();
            return;
        };
        ui.text("单件 · 全分段   三件套 · 结算组合").muted();
        ui.row().gap(6).items_center().children(|ui| {
            ui.text_input(&mut self.query)
                .placeholder("装备名称或 ID")
                .clearable()
                .w(202)
                .response();
            if ui.button("清除筛选").clicked() {
                self.query.clear();
                self.group = None;
            }
        });
        for groups in GROUPS.chunks(3) {
            ui.row().gap(4).children(|ui| {
                if groups[0] == GROUPS[0] && ui.button("全部").clicked() {
                    self.group = None;
                }
                for &g in groups {
                    if ui.button(g).clicked() {
                        self.group = Some(g);
                    }
                }
            });
        }
        ui.text(format!(
            "{} · 每组最多展示 3 条",
            self.group.unwrap_or("全部装备")
        ))
        .muted();
        if rows
            .iter()
            .any(|r| r.group == "核心三件套" && r.core_band.is_none())
        {
            ui.text("旧快照统计不完整，请手动同步最新数据").muted();
        }
        let mut found = false;
        for group in GROUPS {
            let mut list = self.matches(app, rows, group).collect::<Vec<_>>();
            if group == GROUPS[5] || list.iter().any(|r| r.augment.is_some()) {
                list.sort_by_key(|r| (std::cmp::Reverse(r.games), r.augment, &r.ids));
            }
            let mut group_rows = list.into_iter().peekable();
            if group_rows.peek().is_some() {
                found = true;
                ui.card().w_fill().p(12).gap(6).children(|ui| {
                    ui.heading(group);
                    if group == "核心三件套" {
                        if let Some(r) = group_rows.peek() {
                            ui.text(metaui::route(r)).muted();
                        }
                    }
                    if group == GROUPS[5] {
                        ui.text("按搭配场次").muted();
                    }
                    for r in group_rows.take(3) {
                        app.recommendation(ui, h.id, r, "item");
                    }
                });
            }
        }
        if !found {
            ui.text("没有匹配的装备，试试清除筛选").muted();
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
            assert!(!text.contains("胜率差"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod comparison_tests {
    use super::*;
    fn fixture() -> Result<Dashboard> {
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.page = 0;
        app.hero_detail = true;
        app.paging.size_index = 0;
        app.meta.patch_version = "16.24".into();
        app.dict.patch_version = app.meta.patch_version.clone();
        let h = &mut app.meta.champions[0];
        h.games = 100;
        h.augments = (1..=11)
            .map(|id| AugmentMeta {
                id: 900000 + id,
                games: if id == 2 { 0 } else { 1 },
                low_sample: true,
                win_rate: if id == 2 { f64::NAN } else { 55.55 },
            })
            .collect();
        app.dict.assets.push(core_model::Asset {
            id: 900011,
            name: "超长测试名称用于检查窄栏换行与按钮是否可见".into(),
            icon: "augment/test".into(),
            rarity: Some("gold".into()),
            description: String::new(),
            summary: String::new(),
            price: None,
        });
        for (id, label) in [
            (900001, "测试甲"),
            (900003, "测试乙"),
            (900004, "同名"),
            (900005, "同名"),
        ] {
            let mut asset = app.dict.assets.last().unwrap().clone();
            asset.id = id;
            asset.name = label.into();
            asset.rarity = (id == 900004).then(|| "gold".into());
            app.dict.assets.push(asset);
        }
        h.win_rate = 50.;
        for idx in [0, 2] {
            h.augments[idx].games = 100;
            h.augments[idx].low_sample = false;
        }
        h.augments[0].win_rate = 60.;
        let mut rows = vec![
            Recommendation {
                group: GROUPS[0].into(),
                ids: vec![1001],
                ..Default::default()
            };
            3
        ];
        for g in [GROUPS[0], GROUPS[4]] {
            rows.push(Recommendation {
                group: g.into(),
                ids: vec![1001, 1011, 999999],
                games: 100,
                win_rate: 55.,
                ..Default::default()
            });
        }
        app.meta.equipment.insert(h.id, rows);
        app.meta
            .bands
            .insert("casual".into(), app.meta.champions.clone());
        Ok(app)
    }
    #[test]
    fn rounds_and_scores() -> Result<()> {
        let mut app = fixture()?;
        let h = &mut app.meta.champions[0];
        let c = &mut app.comparison;
        c.bind(h.id, 0);
        let ids = parse_round(h, &app.dict, "测试乙，900002\n测试甲")?;
        c.set_round(h, 0, &ids)?;
        for bad in [
            "",
            "同名,900002,900003",
            "测试,900002,900003",
            "测试乙,,测试甲",
        ] {
            assert!(parse_round(h, &app.dict, bad).is_err());
        }
        for bad in [&ids[..2], &[900001, 900002, 900001], &[900001, 900002, -1]] {
            assert!(c.set_round(h, 0, bad).is_err());
        }
        assert!(c.set_round(h, 1, &ids).is_err());
        assert_eq!(c.ids, ids);
        let scores = score_choices(h, &app.dict, &ids);
        assert_eq!(scores[2].label, "可选");
        assert_eq!(scores[1].label, "暂无数据");
        assert_eq!(scores[0].label, "可选");
        h.augments[2].win_rate = 60.001;
        assert_eq!(scores, score_choices(h, &app.dict, &ids));
        h.augments[2].low_sample = true;
        let scores = score_choices(h, &app.dict, &ids);
        assert_eq!(scores[0].label, "低样本");
        assert_eq!(scores[2].label, "可选");
        h.augments[2].low_sample = false;
        h.augments[2].games = h.games + 1;
        assert_eq!(score_choices(h, &app.dict, &ids)[0].label, "暂无数据");
        h.augments[2].games = 100;
        app.dict.assets.retain(|a| a.id != 900003);
        assert_eq!(score_choices(h, &app.dict, &ids)[0].label, "缺少词条");

        Ok(())
    }
    #[test]
    fn comparison_scope() -> Result<()> {
        let mut app = fixture()?;
        let c = &mut app.comparison;
        c.bind(1, 0);
        for id in [4, 4, 3, 2, 1, 5] {
            c.add(id);
        }
        assert_eq!(c.ids, [4, 3, 2, 1]);
        assert!(!c.bind(1, 0));
        c.query = "旧".into();
        assert!(c.bind(2, 0));
        assert!(c.ids.is_empty() && c.query.is_empty());
        c.add(4);
        assert!(c.bind(2, 1) && c.ids.is_empty());
        c.add(3);
        c.group = Some(GROUPS[0]);
        app.paging.page = 3;
        app.rarity = 1;
        let (tx, rx) = std::sync::mpsc::channel();
        app.sync_rx = Some(rx);
        tx.send(sync::Event::Dictionary(app.dict.clone(), false))?;
        app.poll_sync();
        assert_eq!(app.comparison.ids, [3]);
        tx.send(sync::Event::Finished(None, Ok(Some(app.meta.clone()))))?;
        app.poll_sync();
        assert!(app.comparison.ids.is_empty() && app.comparison.group.is_none());
        assert_eq!((app.paging.page, app.rarity), (0, 0));
        let h = &mut app.meta.champions[0];
        h.games = 0;
        assert_eq!(h.augment_hold_pct(900001), None);

        Ok(())
    }
    #[test]
    fn choice_preview() -> Result<()> {
        struct Preview(Dashboard, Comparison);
        impl cpui::App for Preview {
            fn ui(&mut self, ui: &mut Ui) {
                let h = &self.0.meta.champions[0];
                ui.scroll().fill().gap(8).children(|ui| {
                    ui.card()
                        .w_fill()
                        .p(12)
                        .gap(6)
                        .children(|ui| self.1.summary(&self.0, ui, h));
                    self.0.suggestions(ui, h);
                    self.1.equipment(&self.0, ui, h);
                });
            }
        }
        let mut app = fixture()?;
        let hero = &mut app.meta.champions[0];
        hero.games = 50000;
        hero.augments[0].games = 3650;
        hero.augments[2].games = 4200;
        hero.augments[3].games = 835;
        for (id, n, t) in [
            (900001, "关键暴击", "获得暴击几率。"),
            (900003, "循环往复", "获得技能急速。"),
            (900004, "珠光护手", "技能伤害可以暴击。"),
        ] {
            let a = app
                .dict
                .assets
                .iter_mut()
                .find(|a| a.id == id && a.icon.starts_with("augment/"))
                .unwrap();
            a.name = n.into();
            a.description = t.into();
        }
        let h = &app.meta.champions[0];
        app.meta
            .equipment
            .get_mut(&h.id)
            .unwrap()
            .push(Recommendation {
                group: GROUPS[5].into(),
                ids: vec![3031],
                augment: Some(900004),
                games: 50,
                win_rate: 99.97,
                baseline_lift: Some(37.),
                ..Default::default()
            });
        let mut c = Comparison::default();
        c.bind(h.id, 0);
        c.set_round(h, 0, &[900003, 900004, 900001, 900002])?;
        let mut panel = Preview(app, c);
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(1080., 640., 1.)?;
        let render = |ctx: &mut cpui::Context, buf: &mut cpui::Offscreen, panel: &mut Preview| {
            for _ in 0..4 {
                ctx.frame(buf, panel);
            }
            ctx.accessibility()
                .nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let before = render(&mut ctx, &mut buf, &mut panel);
        for t in ["技能伤害可以暴击", "低样本", "暂无数据", "海克斯专属出装"]
        {
            assert!(before.contains(t), "{before}");
        }
        assert!(!before.contains("99.97") && !before.contains("胜率差"));
        if let Some(dir) = std::env::var_os("MECHANICS_RGB") {
            let dir = std::path::Path::new(&dir);
            std::fs::write(
                dir.join("preview.rgb"),
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                    .collect::<Vec<_>>(),
            )?;
            std::fs::write(dir.join("preview.txt"), &before)?;
        }
        let h = &mut panel.0.meta.champions[0];
        h.augments.reverse();
        for a in &mut h.augments {
            a.win_rate = 100. - a.win_rate;
        }
        panel
            .0
            .meta
            .equipment
            .get_mut(&h.id)
            .unwrap()
            .last_mut()
            .unwrap()
            .win_rate = f64::NAN;
        assert_eq!(before, render(&mut ctx, &mut buf, &mut panel));
        Ok(())
    }
    #[test]
    fn comparison_clicks() -> Result<()> {
        let mut app = fixture()?;
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(720., 3400., 1.)?;
        macro_rules! draw {
            () => {{
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut app);
                }
            }};
        }
        macro_rules! click {
            ($s:expr) => {
                click!($s, 0.)
            };
            ($s:expr,$dx:expr) => {{
                let r = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        n.label()
                            .or(n.value())
                            .filter(|v| *v == $s)
                            .and_then(|_| n.bounds())
                    })
                    .expect($s);
                ctx.input.pointer = Some((
                    ((r.x0 + r.x1) / 2.) as f32 + $dx,
                    ((r.y0 + r.y1) / 2.) as f32,
                ));
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = false;
                ctx.input.released = true;
                draw!();
            }};
        }
        macro_rules! labels {
            () => {
                ctx.accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
        }
        draw!();
        assert!(labels!().contains("低样本") && !labels!().contains("NaN"));
        click!("核心三件套");
        assert_eq!(app.comparison.group, Some(GROUPS[0]));
        click!("清除筛选", -140.);
        ctx.input.text = "腰带".into();
        draw!();
        assert_eq!(app.comparison.query, "腰带");
        assert!(app.queries[0].is_empty());
        assert_eq!(labels!().matches("巨人腰带").count(), 1);
        app.comparison.query = "999999".into();
        draw!();
        assert!(labels!().contains("巨人腰带"));
        app.comparison.query = "无匹配".into();
        draw!();
        assert!(labels!().contains("没有匹配"));
        click!("清除筛选");
        assert!(app.comparison.group.is_none() && app.comparison.query.is_empty());
        click!("载入整轮", -130.);
        ctx.input.text = "试甲".into();
        draw!();
        assert_eq!(app.comparison.picks, "试甲");
        click!("加入");
        assert_eq!(app.comparison.ids, [900001]);
        click!("载入整轮", -130.);
        ctx.input.text = "测试乙,900002,测试甲".into();
        draw!();
        click!("载入整轮");
        assert_eq!(app.comparison.ids, [900003, 900002, 900001]);
        assert!(labels!().contains("3 · 可选"));
        app.comparison.picks = "900003，900002，测试甲，900004".into();
        draw!();
        click!("载入整轮");
        click!("替换");
        click!("取消替换");
        assert_eq!(app.comparison.ids, [900003, 900002, 900001, 900004]);
        click!("替换");
        app.comparison.picks = "900011".into();
        draw!();
        click!("换入");
        assert_eq!(app.comparison.ids, [900011, 900002, 900001, 900004]);
        click!("清空本轮");
        for _ in 0..3 {
            click!("加入本轮");
        }
        assert_eq!(app.comparison.ids, [900001, 900003, 900004]);
        click!("下一页");
        click!("加入本轮");
        assert_eq!(app.comparison.ids, [900001, 900003, 900004, 900002]);
        assert!(labels!().contains("已选满"));
        if let Some(dir) = std::env::var_os("COMPARE_RGB") {
            for width in [720, 1250, 1262, 1600] {
                app.hero_detail = true;
                app.mode = if width == 1600 {
                    Appearance::Dark
                } else {
                    Appearance::Light
                };
                let mut ctx = cpui::Context::new(palette(width == 1600));
                let mut image = cpui::Offscreen::new(width as f32, 3400., 1.)?;
                for _ in 0..4 {
                    ctx.frame(&mut image, &mut app);
                }
                std::fs::write(
                    std::path::Path::new(&dir).join(format!("{width}.rgb")),
                    image
                        .snapshot()
                        .pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                        .collect::<Vec<_>>(),
                )?;
            }
            app.hero_detail = true;
            draw!();
        }

        click!("黄金");
        assert_eq!(app.rarity, 2);
        click!("20");
        assert_eq!(app.paging.size_index, 1);
        click!("移除");
        assert_eq!(app.comparison.ids, [900003, 900004, 900002]);
        click!("已选 · 取消");
        assert_eq!(app.comparison.ids, [900003, 900002]);
        click!("清空本轮");
        assert!(app.comparison.ids.is_empty());
        click!("加入本轮");
        click!("返回英雄列表");
        let other = app.names("champion", &[app.meta.champions[1].id]);
        click!(&other);
        assert!(app.comparison.ids.is_empty() && app.hero == 1);
        assert!(labels!().contains("暂无装备推荐数据"));
        click!("返回英雄列表");
        let first = app.names("champion", &[app.meta.champions[0].id]);
        click!(&first);
        click!("加入本轮");
        click!("娱乐段");
        assert!(app.comparison.ids.is_empty() && app.rarity == 0 && app.band == 1);
        Ok(())
    }
}
