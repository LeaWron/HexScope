use super::*;
use cpui::Bitmap;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use storage::AssetCacheDir;
const ITEM_NAMES: &[(i64, &str)] = include!("item_names.rs");

fn item_title(id: i64, current: Option<&str>) -> String {
    if let Some(name) = current
        .map(str::trim)
        .filter(|s| !s.contains('<') && s.chars().any(|c| ('一'..='龥').contains(&c)))
    {
        return name.to_owned();
    }
    match ITEM_NAMES.binary_search_by_key(&id, |row| row.0) {
        Ok(index) => ITEM_NAMES[index].1.to_owned(),
        Err(_) => format!("物品 #{id}"),
    }
}

impl Dashboard {
    pub(super) fn item_name(&self, id: i64) -> String {
        let asset = self
            .dict
            .assets
            .iter()
            .find(|a| a.id == id && a.icon.starts_with("item/"));
        item_title(id, asset.map(|a| a.name.as_str()))
    }
}

const CD: &str =
    "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default";
fn url(kind: &str, id: i64, v: &str) -> Option<String> {
    let dd = format!("https://ddragon.leagueoflegends.com/cdn/{v}/img");
    Some(match kind {
        "champion" => format!("{CD}/v1/champion-icons/{id}.png"),
        "item" => format!("{dd}/item/{id}.png"),
        "spell" => format!(
            "{dd}/spell/{}.png",
            meta_data::SPELLS.iter().find(|x| x.0 == id)?.1
        ),
        "augment" => format!(
            "{CD}/{}",
            meta_data::AUGMENTS
                .iter()
                .find(|x| x.0 == id)?
                .3
                .to_lowercase()
        ),
        _ => return None,
    })
}
fn cached(path: &Path, fetch: impl FnOnce() -> Option<Vec<u8>>) -> Option<Bitmap> {
    if let Some(b) = fs::read(path).ok().and_then(|b| Bitmap::from_png(&b).ok()) {
        return Some(b);
    }
    let bytes = fetch()?;
    let b = Bitmap::from_png(&bytes).ok()?;
    if let Some(dir) = path.parent() {
        let tmp = path.with_extension(format!(
            "{}-{:?}.tmp",
            std::process::id(),
            std::thread::current().id()
        ));
        if let Err(e) = fs::create_dir_all(dir)
            .and_then(|_| fs::write(&tmp, bytes))
            .and_then(|_| fs::rename(&tmp, path))
        {
            eprintln!("图标缓存失败 {e}")
        }
    }
    Some(b)
}
fn latest(http: &reqwest::blocking::Client) -> String {
    http.get("https://ddragon.leagueoflegends.com/api/versions.json")
        .timeout(Duration::from_secs(4))
        .send()
        .and_then(|r| r.json::<Vec<String>>())
        .ok()
        .and_then(|v| v.into_iter().next())
        .unwrap_or_else(|| "15.24.1".into())
}
type Job = (&'static str, i64, String, Option<String>);
#[derive(Default)]
pub(super) struct IconStore {
    lifetime: Arc<()>,
    images: HashMap<String, Bitmap>,
    requested: RefCell<HashSet<String>>,
    tx: Option<mpsc::Sender<Job>>,
    rx: Option<mpsc::Receiver<(String, Option<Bitmap>)>>,
}
impl IconStore {
    pub fn restart(&mut self) {
        *self = Self {
            images: std::mem::take(&mut self.images),
            ..Default::default()
        };
    }

    pub fn poll(&mut self, ui: &mut Ui, patch: &str, network: Option<meta_data::DataNetwork>) {
        if let Some(rx) = &self.rx {
            while let Ok((key, image)) = rx.try_recv() {
                if let Some(b) = image {
                    self.images.insert(key, b);
                }
            }
            return;
        }
        let (tx, queue) = mpsc::channel::<Job>();
        let (done, rx) = mpsc::channel();
        self.tx = Some(tx);
        self.rx = Some(rx);
        let active = Arc::downgrade(&self.lifetime);
        let wake = ui.waker();
        let patch = patch.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
        std::thread::spawn(move || {
            let Some(root) = dirs::cache_dir() else {
                return;
            };
            let client = network.and_then(|n| n.client(Duration::from_secs(8)).ok());
            let version = Arc::new(std::sync::OnceLock::<String>::new());
            let queue = Arc::new(Mutex::new(queue));
            for _ in 0..5 {
                let (queue, done, wake, client, version) = (
                    queue.clone(),
                    done.clone(),
                    wake.clone(),
                    client.clone(),
                    version.clone(),
                );
                let active = active.clone();
                let dir = AssetCacheDir(root.join("lolhelper/icons").join(&patch));
                std::thread::spawn(move || {
                    loop {
                        let job = queue.lock().unwrap().recv();
                        let Ok((kind, id, key, remote)) = job else {
                            break;
                        };
                        if active.upgrade().is_none() {
                            break;
                        }
                        let image = dir.icon(kind, id).and_then(|path| {
                            cached(&path, || {
                                let client = client.as_ref()?;
                                let link = if let Some(link) = remote {
                                    link
                                } else {
                                    let v = if matches!(kind, "item" | "spell") {
                                        version.get_or_init(|| latest(client)).as_str()
                                    } else {
                                        ""
                                    };
                                    url(kind, id, v)?
                                };
                                active.upgrade()?;
                                Some(
                                    client
                                        .get(link)
                                        .send()
                                        .ok()?
                                        .error_for_status()
                                        .ok()?
                                        .bytes()
                                        .ok()?
                                        .to_vec(),
                                )
                            })
                        });
                        if done.send((key, image)).is_err() {
                            break;
                        }
                        wake.wake();
                    }
                });
            }
        });
    }
}
impl Dashboard {
    pub(super) fn icon(&self, ui: &mut Ui, kind: &'static str, id: i64, size: i32) {
        self.scoped_icon(
            self.band,
            ui,
            kind,
            id,
            size,
            self.band_rows().get(self.hero).map(|h| h.id),
        );
    }
    pub(super) fn asset_icon(
        &self,
        ui: &mut Ui,
        kind: &'static str,
        id: i64,
        size: i32,
        hero: Option<i64>,
    ) {
        self.scoped_icon(0, ui, kind, id, size, hero)
    }
    pub(super) fn augment_stat(&self, band: usize, hero: Option<i64>, id: i64) -> String {
        let label = BAND_NAMES[band];
        let Some(hero) = hero else {
            return format!("{label} · 未指定英雄");
        };
        let name = self.names("champion", &[hero]);
        match stats_rows(&self.meta, band)
            .iter()
            .find(|h| h.id == hero)
            .and_then(|h| h.augments.iter().find(|a| a.id == id && a.games > 0))
        {
            Some(a) => format!(
                "{name} · {label} · 胜率 {:.2}% · {} 场{}",
                a.win_rate,
                a.games,
                if a.low_sample { " · 样本少" } else { "" }
            ),
            None => format!("{name} · {label} · 暂无统计"),
        }
    }
    pub(super) fn scoped_icon(
        &self,
        band: usize,
        ui: &mut Ui,
        kind: &'static str,
        id: i64,
        size: i32,
        hero: Option<i64>,
    ) {
        let key = format!("{kind}/{id}");
        let t = ui.theme();
        let a = self
            .dict
            .assets
            .iter()
            .find(|a| a.id == id && a.icon.starts_with(kind));
        let tip = if kind == "item" {
            let title = item_title(id, a.map(|a| a.name.as_str()));
            match a.map(|a| a.summary.trim()).filter(|s| !s.is_empty()) {
                Some(summary) => format!("{title} · {summary} · 点击查看详情"),
                None => format!("{title} · 点击查看详情"),
            }
        } else {
            a.map(|a| format!("{} · {} · 点击查看详情", a.name, a.summary))
                .unwrap_or_else(|| format!("{kind} {id} · 点击查看详情"))
        };
        let dialog = size == 48;
        let (size, pad, bg, rim) = if kind == "augment" {
            let (bg, rim) = match a.and_then(|a| a.rarity.as_deref()) {
                Some("prismatic") => (0x2a124c, 0xc084fc),
                Some("gold") => (0x3d2306, 0xf59e0b),
                _ => (0x1e293b, 0x94a3b8),
            };
            (
                if dialog { 56 } else { size },
                if dialog { 5 } else { 3 },
                Color::hex(bg),
                Some(Color::hex(rim)),
            )
        } else {
            (size, 0, t.muted, None)
        };
        let edge = i32::from(rim.is_some());
        let frame = ui
            .row()
            .w(size)
            .h(size)
            .p(pad)
            .rounded(5)
            .bg(bg)
            .border(edge, rim.unwrap_or(t.border));
        let draw = |ui: &mut Ui| {
            if id <= 0 {
                return;
            }
            if let Some(b) = self.icons.images.get(&key) {
                ui.image(b).size(size - 2 * pad, size - 2 * pad);
            } else if self.icons.requested.borrow_mut().insert(key.clone()) {
                if let Some(tx) = &self.icons.tx {
                    let remote = a
                        .filter(|_| self.dict.patch_version != "演示")
                        .and_then(|a| a.icon.split_once('/'))
                        .filter(|(_, p)| !p.is_empty())
                        .map(|(_, p)| format!("{CD}/{p}"));
                    let _ = tx.send((kind, id, key, remote));
                }
            }
        };
        if matches!(kind, "item" | "augment") && !dialog && id > 0 {
            let (_, r) = frame.children_with_response(draw);
            if r.clicked() {
                self.detail_band.set(band);
                self.detail.set(Some((kind, id, hero)));
                ui.open_dialog("asset");
            }
            let tip = if kind == "augment" {
                format!("{} · {tip}", self.augment_stat(band, hero, id))
            } else {
                tip
            };
            ui.tooltip(&r, tip);
        } else {
            frame.children(draw);
        }
    }
}
#[test]
fn urls_and_cache() {
    assert_eq!(
        url("spell", 4, "15.24.1").unwrap(),
        "https://ddragon.leagueoflegends.com/cdn/15.24.1/img/spell/SummonerFlash.png"
    );
    assert!(
        url("augment", 48, "")
            .unwrap()
            .ends_with("/assets/ux/cherry/augments/icons/jeweledgauntlet_small.png")
    );
    let dir = AssetCacheDir(std::env::temp_dir().join(format!("lol-test-{}", std::process::id())));
    let path = dir.icon("spell", 4).unwrap();
    let png = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5,
        1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    assert!(cached(&path, || Some(png)).is_some());
    assert_eq!(cached(&path, || panic!()).unwrap().size(), (1, 1));
    fs::remove_dir_all(dir.0).unwrap();
}

impl Dashboard {
    pub(super) fn asset_dialog(&self, ui: &mut Ui) {
        let Some((kind, id, hero)) = self.detail.get() else {
            return;
        };
        ui.dialog("asset").title("图鉴详情").children(|ui| {
            let asset = self
                .dict
                .assets
                .iter()
                .find(|a| a.id == id && a.icon.starts_with(kind));
            ui.row().items_center().gap(12).children(|ui| {
                self.icon(ui, kind, id, 48);
                ui.heading(self.names(kind, &[id]));
                if kind == "augment" {
                    ui.badge(meta_data::text::label(
                        asset.and_then(|a| a.rarity.as_deref()),
                    ));
                } else if let Some(p) = asset.and_then(|a| a.price) {
                    ui.badge(format!("{p} 金币"));
                }
            });
            let desc = asset
                .map(|a| a.description.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("暂无详细说明");
            if kind == "augment" {
                ui.text(self.augment_stat(self.detail_band.get(), hero, id));
            }
            let (stats, body) = if kind == "item" {
                meta_data::text::bonuses(desc, true)
            } else {
                (vec![], desc)
            };
            let accent = ui.theme().accent;
            if !stats.is_empty() {
                ui.text(stats.join(" · ")).w_fill().font_bold();
            }
            let body = body.lines().map(detail_line).collect::<Vec<_>>().join("\n");
            // The dialog already scrolls when its content exceeds the window.
            ui.column().w_fill().gap(6).children(|ui| {
                for line in body.lines().map(str::trim).filter(|s| !s.is_empty()) {
                    let title = kind == "item"
                        && line.chars().count() <= 12
                        && line.chars().all(char::is_alphabetic);
                    if title
                        || ["冷却", "大乱斗", "最大", "上限", "至多", "最多", "奖励："]
                            .iter()
                            .any(|k| line.contains(k))
                    {
                        ui.text(line).w_fill().font_bold().text_color(accent);
                    } else if line.contains(['%', '×', '+']) || line.contains("随等级") {
                        ui.text(line).w_fill().font_bold();
                    } else {
                        ui.text(line).w_fill();
                    }
                }
            });
            ui.text(format!("CommunityDragon · {}", self.dict.patch_version))
                .muted();
            if ui.button("关闭").clicked() {
                ui.close_dialog("asset");
            }
        });
    }
}

// Move paired mode overrides out of the middle of a sentence.
fn detail_line(line: &str) -> String {
    if let Some((before, rest)) = line.split_once("（大乱斗 ")
        && let Some((aram, rest)) = rest.split_once("）（海克斯大乱斗 ")
        && let Some((hex, after)) = rest.split_once('）')
        && !aram.contains(['（', '）'])
        && !hex.contains('（')
        && !after.contains("（大乱斗 ")
    {
        return format!("{before}{after}\n大乱斗 {aram}\n海克斯大乱斗 {hex}");
    }
    line.to_owned()
}

#[test]
fn asset_dialog_offscreen() -> Result<()> {
    check_dialog(None)
}

#[test]
#[ignore]
fn asset_dialog_live() -> Result<()> {
    check_dialog(Some(meta_data::sync_cdragon_dictionary()?))
}

#[cfg(test)]
fn check_dialog(live: Option<MetaSnapshot>) -> Result<()> {
    struct Preview(Dashboard);
    impl App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.open_dialog("asset");
            self.0.asset_dialog(ui);
        }
    }
    let mut app = Preview(Dashboard::load(Storage::open(":memory:")?, String::new())?);
    for (kind, id, name, description, expected) in [
        (
            "augment",
            3048,
            "弹跳蜜蜂",
            "施放技能后，你的下一次普攻会弹跳至相距最近的那个敌人，造成60%原伤害。\n任务：将普攻弹跳至敌方英雄10/40/163次\n奖励：每任务等级获得+30攻击力和额外一次弹跳",
            vec!["10/40/163次", "+30攻击力", "额外一次弹跳"],
        ),
        (
            "item",
            6672,
            "海妖杀手",
            "45攻击力\n40%攻击速度\n4%移动速度\n放倒它\n每第三次攻击造成150~200 额外物理伤害（攻击特效），基于目标的已损失生命值至多提升至基础伤害的 1.75 倍（最高 +75%）。\n随等级成长：1~8级 150，9级起每级 +5，18级 200\n默认近战 × 1，远程 × 0.8（120~160）\n大乱斗：近战 × 1，远程 × 1\n海克斯大乱斗：近战 × 1，远程 × 1",
            vec!["每第三次攻击", "1.75", "海克斯大乱斗", "+45 攻击力"],
        ),
        (
            "item",
            3078,
            "三相之力",
            "36攻击力\n30%攻击速度\n333生命值\n15技能急速\n咒刃 冷却：1.5秒\n施放技能后，下一次攻击造成200%基础攻击力的额外物理伤害。\n加快\n攻击提供20移动速度，持续2秒。",
            vec!["咒刃", "基础攻击力", "加快", "移动速度", "+36 攻击力"],
        ),
        (
            "item",
            3153,
            "破败王者之刃",
            "40攻击力\n25%攻击速度\n10%生命偷取\n雾之锋\n攻击造成目标当前生命值的近战9% / 远程6%（大乱斗 近战12% / 远程10%）（海克斯大乱斗 近战9% / 远程6%）额外物理伤害。\n对小兵和野怪伤害上限为100。\n噬影 冷却：15秒\n攻击英雄3次后使其减速30%，持续1秒。",
            vec!["当前生命", "12%", "野怪", "30%", "+40 攻击力"],
        ),
    ] {
        if let Some(dict) = &live {
            app.0.dict = dict.clone();
        } else {
            app.0.dict.assets = vec![Asset {
                id,
                name: name.into(),
                icon: format!("{kind}/test"),
                description: description.into(),
                summary: String::new(),
                price: None,
                rarity: None,
            }];
        }
        app.0.detail.set(Some((kind, id, Some(157))));
        let mut renderer = cpui::Offscreen::new(1024., 768., 1.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        for _ in 0..3 {
            ctx.frame(&mut renderer, &mut app);
        }
        let nodes = ctx.accessibility().nodes;
        let labels = nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join("\n");
        println!("{labels}");
        assert!(!labels.contains("待确认"));
        let compact = labels.replace(char::is_whitespace, "");
        if id == 3153 {
            let modes = labels.replace(' ', "");
            assert!(modes.contains("近战9%/远程6%"));
            assert!(modes.contains("\n大乱斗近战12%/远程10%"));
            assert!(modes.contains("上限") || modes.contains("最大"));
        }
        let required: &[&str] = match id {
            3078 => &["200%", "冷却", "1.5秒", "20移动速度", "2秒"],
            3153 => &[
                "近战",
                "远程",
                "9%",
                "6%",
                "大乱斗",
                "10%",
                "小兵",
                "100",
                "英雄",
                "3次",
                "减速",
                "1秒",
                "冷却",
                "15秒",
            ],
            _ => &[],
        };
        for token in required {
            assert!(compact.contains(token), "缺少 {token}");
        }
        let bounds = |token: &str| {
            nodes
                .iter()
                .find(|(_, n)| n.label().or(n.value()).is_some_and(|v| v.contains(token)))
                .and_then(|(_, n)| n.bounds())
                .unwrap()
        };
        let footer = bounds("CommunityDragon");
        if matches!(id, 3078 | 3153) {
            assert!(footer.y1 <= 720., "{footer:?}");
        }
        for token in &expected {
            let rect = bounds(token);
            assert!(
                rect.y1 <= footer.y0 && rect.y0 >= 0. && rect.x1 <= 1024.,
                "{rect:?} {footer:?}"
            );
        }
        for token in expected {
            assert_eq!(labels.matches(token).count(), 1, "{token}");
        }
    }
    Ok(())
}
#[test]
fn scoped_augment_statistics() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    let mut hero = app.meta.champions[0].clone();
    hero.id = 1;
    for (band, (games, rate)) in [
        (15121, 45.9361),
        (7086, 46.5989),
        (5199, 45.4703),
        (994, 45.8753),
    ]
    .into_iter()
    .enumerate()
    {
        hero.augments = vec![AugmentMeta {
            id: 1002,
            games,
            win_rate: rate,
            low_sample: band == 3,
        }];
        if band == 0 {
            app.meta.champions = vec![hero.clone()]
        } else {
            app.meta
                .bands
                .insert(BANDS[band].into(), vec![hero.clone()]);
        }
    }
    for (band, expected) in [
        "全分段 · 胜率 45.94% · 15121 场",
        "娱乐段 · 胜率 46.60% · 7086 场",
        "中分段 · 胜率 45.47% · 5199 场",
        "高分段 · 胜率 45.88% · 994 场 · 样本少",
    ]
    .into_iter()
    .enumerate()
    {
        app.band = band;
        assert!(app.augment_stat(band, Some(1), 1002).ends_with(expected));
    }
    app.meta.bands.get_mut("high").unwrap()[0].augments.clear();
    assert!(
        app.augment_stat(3, Some(1), 1002)
            .ends_with("高分段 · 暂无统计")
    );
    app.meta.bands.remove("high");
    assert!(app.band_rows().is_empty());
    assert!(app.augment_stat(0, Some(1), 1002).contains("15121 场"));
    Ok(())
}

#[test]
fn match_build_dictionary_refresh() -> Result<()> {
    assert!(ITEM_NAMES.windows(2).all(|w| w[0].0 < w[1].0));
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    app.dict.assets.clear();
    assert_eq!(app.names("item", &[1042, 991042]), "短剑 · 物品 #991042");
    let mut updated = app.dict.clone();
    updated.assets.push(Asset {
        id: 1042,
        name: "同步后的短剑".into(),
        icon: "item/test".into(),
        description: String::new(),
        summary: String::new(),
        price: None,
        rarity: None,
    });
    app.dict = updated;
    assert_eq!(app.item_name(1042), "同步后的短剑");
    app.dict.assets[0].name = "Item 1042".into();
    assert_eq!(app.item_name(1042), "短剑");
    Ok(())
}
