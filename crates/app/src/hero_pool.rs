use super::*;
include!("hero_index.rs");
include!("history_hero_select.rs");

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '·')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

struct Hero<'a> {
    id: i64,
    title: &'a str,
    name: &'a str,
    keys: &'a str,
    snapshot: Option<&'a Asset>,
}
impl Hero<'_> {
    fn label(&self) -> &str {
        if self.title.is_empty() {
            self.name
        } else {
            self.title
        }
    }
    fn rank(&self, q: &str) -> Option<u8> {
        if q.is_empty() || (q == "js" && self.id == 11) || self.id.to_string() == q {
            return Some(0);
        }
        if let Some(rank) = self.snapshot.and_then(|a| snapshot_rank(a, q)) {
            return Some(rank);
        }
        let name = normalize(self.name);
        let title = normalize(self.title);
        if name == q || title == q {
            return Some(1);
        }
        if self.keys.split_whitespace().any(|k| k == q) {
            return Some(2);
        }
        (title.contains(q)
            || name.contains(q)
            || self.keys.contains(q)
            || format!("{title}{name}").contains(q))
        .then_some(3)
    }
}

fn snapshot_rank(a: &Asset, q: &str) -> Option<u8> {
    [&a.name, &a.description]
        .into_iter()
        .filter(|s| !["英雄", "未知", "占位"].iter().any(|p| s.trim().starts_with(p)))
        .map(|s| normalize(s))
        .filter(|s| s.contains(q))
        .map(|s| if s == q { 0 } else { 3 })
        .min()
}

fn indexed_hero(id: i64) -> Option<Hero<'static>> {
    let (id, title, name, keys) = known(id)?;
    Some(Hero {
        id,
        title,
        name,
        keys,
        snapshot: None,
    })
}

impl Dashboard {
    pub(crate) fn hero_search(assets: &[Asset], id: i64, query: &str) -> bool {
        let q = normalize(query);
        q.is_empty()
            || assets.iter().any(|a| {
                a.id == id && a.icon.starts_with("champion/") && snapshot_rank(a, &q).is_some()
            })
            || indexed_hero(id).is_some_and(|h| h.rank(&q).is_some())
    }

    // The public in-game roster supplies only a localized name, without an ID.
    pub(crate) fn localized_title(label: &str) -> &str {
        let compact = label.split_whitespace().collect::<String>();
        INDEX
            .iter()
            .find(|(_, title, name, keys)| {
                compact == *name
                    || compact == *title
                    || keys
                        .split_whitespace()
                        .next()
                        .is_some_and(|key| key.eq_ignore_ascii_case(&compact))
            })
            .map_or(label, |(_, title, _, _)| title)
    }
}
fn known(id: i64) -> Option<(i64, &'static str, &'static str, &'static str)> {
    INDEX
        .binary_search_by_key(&id, |r| r.0)
        .ok()
        .map(|i| INDEX[i])
}

impl Dashboard {
    pub(crate) fn champion_matches(&self, id: i64, query: &str) -> bool {
        Self::hero_search(&self.dict.assets, id, query)
            || id.to_string() == query
    }

    fn champion(&self, id: i64) -> Option<Hero<'_>> {
        if let Some(h) = indexed_hero(id) {
            return Some(h);
        }
        self.dict
            .assets
            .iter()
            .filter(|a| a.id == id && a.icon.starts_with("champion/"))
            .find_map(asset_hero)
    }

    pub(crate) fn indexed_titles() -> impl Iterator<Item = (i64, &'static str)> {
        INDEX.iter().map(|&(id, title, _, _)| (id, title))
    }

    pub(crate) fn champion_personal_name(&self, id: i64) -> Option<&str> {
        let h = self.champion(id)?;
        (!h.name.is_empty() && h.name != h.label()).then_some(h.name)
    }

    pub(crate) fn champion_name(&self, id: i64) -> String {
        self.champion(id)
            .map(|h| h.label().to_owned())
            .unwrap_or_else(|| id.to_string())
    }
}

// The synchronized CDragon snapshot stores the personal name in name and title in description.
fn asset_hero(a: &Asset) -> Option<Hero<'_>> {
    let valid = |s: &str| {
        s.chars().any(char::is_alphabetic)
            && !["英雄", "未知", "占位"]
                .iter()
                .any(|prefix| s.starts_with(prefix))
    };
    let name = a.name.trim();
    let title = a.description.trim();
    let (name, title) = if valid(name) {
        (name, if valid(title) { title } else { "" })
    } else if valid(title) {
        (title, "")
    } else {
        return None;
    };
    // Other modes reuse existing champions under different IDs.
    let name_key = normalize(name);
    let title_key = normalize(title);
    if INDEX.iter().any(|&(_, t, n, _)| {
        let n = normalize(n);
        name_key == n || name_key == t || title_key == n || title_key == t
    }) {
        return None;
    }
    Some(Hero {
        id: a.id,
        title,
        name,
        keys: "",
        snapshot: None,
    })
}

// Keep snapshot order. Known IDs use canonical Chinese pairs even with swapped or missing fields.
fn roster(assets: &[Asset]) -> Vec<Hero<'_>> {
    let mut heroes = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for a in assets
        .iter()
        .filter(|a| a.id > 0 && a.icon.starts_with("champion"))
    {
        let id = a.id;
        let hero = if let Some(h) = indexed_hero(id) {
            Hero { snapshot: Some(a), ..h }
        } else {
            let Some(h) = asset_hero(a) else { continue };
            // Legacy mode entries can carry an older name (e.g. 努努, ID 60020).
            if heroes.iter().any(|old: &Hero| old.name == h.name)
                || INDEX
                    .iter()
                    .any(|row| row.3.split_whitespace().any(|alias| alias == h.name))
            {
                continue;
            }
            h
        };
        if seen.insert(id) {
            heroes.push(hero);
        }
    }
    for &(id, title, name, keys) in INDEX {
        if seen.insert(id) {
            heroes.push(Hero {
                id,
                title,
                name,
                keys,
                snapshot: None,
            })
        }
    }
    heroes
}

fn matches<'a>(heroes: &'a [Hero], pool: &[i64], q: &str) -> Vec<(u8, &'a Hero<'a>)> {
    let mut hits: Vec<_> = heroes
        .iter()
        .filter(|h| !pool.contains(&h.id))
        .filter_map(|h| Some((h.rank(q)?, h)))
        .collect();
    hits.sort_by_key(|r| r.0);
    hits
}

const SEARCH: &str = "搜称号、名字、别名、首字母或编号";
impl Dashboard {
    pub(super) fn hero_pool(&mut self, ui: &mut Ui, pool: &mut Vec<i64>) {
        let heroes = roster(&self.dict.assets);
        ui.heading("心仪英雄池 · 从上到下优先");
        let mut edit = None;
        for (i, &id) in pool.iter().enumerate() {
            let label = self.champion_name(id);
            ui.row().gap(6).children(|ui| {
                self.icon(ui, "champion", id, 30);
                ui.text(format!("{}  {label}  #{id}", i + 1)).w_fill();
            });
            ui.row().gap(6).children(|ui| {
                if i > 0 && ui.button("上移").clicked() {
                    edit = Some((i, i - 1))
                }
                if i + 1 < pool.len() && ui.button("下移").clicked() {
                    edit = Some((i, i + 1))
                }
                if ui.button("移除").clicked() {
                    edit = Some((i, i))
                }
            });
        }
        if let Some((a, b)) = edit {
            if a == b {
                pool.remove(a);
            } else {
                pool.swap(a, b)
            }
        }
        let changed = ui
            .text_input(&mut self.pool_query)
            .placeholder(SEARCH)
            .clearable()
            .changed();
        let hits = matches(&heroes, pool, &normalize(&self.pool_query));
        const SIZE: usize = 6;
        let pages = hits.len().div_ceil(SIZE).max(1);
        let mut page = ui.local("hero-page", || 0usize).min(pages - 1);
        if changed {
            page = 0
        }
        if hits.is_empty() {
            ui.text("没有可添加的英雄").muted();
            return;
        }
        ui.text(format!("可添加 {} 位英雄", hits.len())).muted();
        if pages > 1 {
            ui.row().gap(6).children(|ui| {
                if ui.button("上一页").clicked() {
                    page = (page + pages - 1) % pages
                }
                ui.text(format!("{} / {pages}", page + 1));
                if ui.button("下一页").clicked() {
                    page = (page + 1) % pages
                }
            });
        }
        ui.local_mut("hero-page", || 0usize, |p| *p = page);
        for (_, h) in hits.iter().skip(page * SIZE).take(SIZE) {
            self.icon_row(ui, h, pool);
        }
    }
    fn icon_row(&self, ui: &mut Ui, h: &Hero, pool: &mut Vec<i64>) {
        ui.row().gap(6).children(|ui| {
            self.icon(ui, "champion", h.id, 30);
            ui.text(h.label()).w_fill();
            ui.text(format!("#{}", h.id)).muted();
            if ui.button("添加").clicked() {
                pool.push(h.id)
            }
        });
    }
}

#[test]
fn hero_display_names() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    assert_eq!(app.names("champion", &[157, 1]), "疾风剑豪 · 黑暗之女");
    assert_eq!(Dashboard::localized_title("易"), "无极剑圣");
    assert_eq!(Dashboard::localized_title("Tryndamere"), "蛮族之王");
    assert_eq!(Dashboard::localized_title("烈娜塔 · 戈拉斯克"), "炼金男爵");
    assert_eq!(Dashboard::localized_title("小兵"), "小兵");
    let mut asset = app.dict.assets[0].clone();
    app.dict.assets.clear();
    assert_eq!(
        app.names("champion", &[11, 63, 64, 429, 39]),
        "无极剑圣 · 复仇焰魂 · 盲僧 · 复仇之矛 · 刀锋舞者"
    );
    asset.id = 1;
    asset.icon = "champion/1.png".into();
    for name in ["", "1", "#1", "英雄 #1", "未知英雄"] {
        asset.name = name.into();
        app.dict.assets = vec![asset.clone()];
        assert_eq!(app.names("champion", &[1]), "黑暗之女");
    }
    asset.name = "新版安妮".into();
    asset.description = "新称号".into();
    app.dict.assets = vec![asset.clone()];
    assert!(app.champion_matches(1, "新版 安妮"));
    assert!(app.champion_matches(1, "新称号"));
    assert!(app.champion_matches(1, "火女"));
    assert_eq!(roster(&app.dict.assets)[0].rank("新版安妮"), Some(0));
    asset.name = "黑暗之女".into();
    app.dict.assets.push(asset.clone());
    assert_eq!(app.names("champion", &[1]), "黑暗之女");
    asset.description.clear();
    asset.id = 9999;
    asset.name = "安妮".into();
    app.dict.assets.push(asset.clone());
    asset.id = 9997;
    asset.name = "新角色".into();
    app.dict.assets.push(asset);
    assert_eq!(
        app.names("champion", &[9999, 9998, 9997]),
        "9999 · 9998 · 新角色"
    );
    app.dict.assets.last_mut().unwrap().description = "新称号".into();
    assert_eq!(app.champion_name(9997), "新称号");
    assert!(app.champion_matches(9997, "新角色"));
    assert!(app.champion_matches(9997, "称号"));
    Ok(())
}

#[test]
fn hero_lookup() {
    for &(id, title, name, keys) in INDEX {
        assert!(Dashboard::hero_search(&[], id, name));
        assert!(Dashboard::hero_search(&[], id, title));
        assert!(
            keys.split_whitespace()
                .all(|q| Dashboard::hero_search(&[], id, q))
        );
    }
    assert!(INDEX.windows(2).all(|w| w[0].0 < w[1].0));
    let mut dict = meta_data::dictionary();
    let mut form = dict
        .assets
        .iter()
        .find(|a| a.id == 157 && a.icon.starts_with("champion"))
        .unwrap()
        .clone();
    for name in ["𠀀", "Aatrox", "아리"] {
        let mut localized = form.clone();
        localized.name = name.into();
        localized.description.clear();
        assert_eq!(asset_hero(&localized).unwrap().name, name);
    }
    let mut swapped = form.clone();
    std::mem::swap(&mut swapped.name, &mut swapped.description);
    dict.assets.insert(0, swapped);
    let mut placeholder = form.clone();
    placeholder.id = 11;
    placeholder.name = "英雄 #11".into();
    placeholder.description.clear();
    dict.assets.push(placeholder);
    form.id = 9999;
    dict.assets.insert(0, form);
    let heroes = roster(&dict.assets);
    assert_eq!(heroes.len(), INDEX.len());
    assert_eq!(heroes[0].id, 157);
    for (q, id) in [
        ("Wu Ji Jian Sheng", 11),
        ("jianSheng", 11),
        ("tai da mi er", 23),
        ("蛮王", 23),
        ("manzuzhiwang", 23),
        ("TDME", 23),
        ("剑圣", 11),
        ("易", 11),
        ("无极剑圣", 11),
        (" J S ", 11),
        ("Wj Js", 11),
        ("Master Yi", 11),
        ("火女", 1),
        ("火男", 63),
        ("风男", 157),
        ("盲僧", 64),
        ("滑板鞋", 429),
        ("刀妹", 39),
        ("888", 888),
        ("fcyh", 63),
    ] {
        assert_eq!(matches(&heroes, &[], &normalize(q))[0].1.id, id, "{q}");
    }
    assert_eq!(matches(&heroes, &[11], "js")[0].1.id, 126);
    assert!(matches(&heroes, &[11], "11").is_empty());
}

#[test]
fn hero_offscreen() -> Result<()> {
    struct Fixture(Dashboard, Vec<i64>, Option<String>);
    impl App for Fixture {
        fn ui(&mut self, ui: &mut Ui) {
            if let Some(selected) = &mut self.2 {
                ui.card().w(260).p(12).children(|ui| {
                    let options = ["全部英雄", "无极剑圣", "蛮族之王", "疾风剑豪"].map(|s| {
                        (
                            if s == "全部英雄" {
                                String::new()
                            } else {
                                s.to_owned()
                            },
                            s.to_owned(),
                        )
                    });
                    self.0.history_hero_select(ui, selected, &options);
                });
                return;
            }
            ui.card()
                .w_fill()
                .p(20)
                .gap(10)
                .children(|ui| self.0.hero_pool(ui, &mut self.1));
        }
    }
    for (width, dark) in [(340., true), (340., false), (740., true), (740., false)] {
        let mut app = Fixture(
            Dashboard::load(Storage::open(":memory:")?, String::new())?,
            vec![],
            None,
        );
        let theme = |dark| {
            let mut t = palette(dark);
            t.motion = 0.;
            t
        };
        let mut ctx = cpui::Context::new(theme(dark));
        ctx.set_themes(theme(false), theme(true));
        ctx.set_appearance(if dark {
            Appearance::Dark
        } else {
            Appearance::Light
        });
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
        click!("下一页");
        locate!(&format!("2 / {}", INDEX.len().div_ceil(6)));
        click!(SEARCH);
        ctx.input.text = "J S".into();
        settle!();
        click!("添加");
        assert_eq!(app.1, [11]);
        app.0.pool_query = "888".into();
        settle!();
        click!("添加");
        assert_eq!(app.1, [11, 888]);
        click!("上移");
        assert_eq!(app.1, [888, 11]);
        app.0.pool_query = "龙王".into();
        settle!();
        locate!("1  炼金男爵  #888");
        locate!("铸星龙王");
        if let Some(dir) = std::env::var_os("HERO_QA") {
            std::fs::write(
                std::path::PathBuf::from(dir).join(format!("{width}-{dark}.rgb")),
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                    .collect::<Vec<_>>(),
            )?;
        }
        click!("下移");
        assert_eq!(app.1, [11, 888]);
        click!("移除");
        assert_eq!(app.1, [888]);
        app.2 = Some(String::new());
        settle!();
        click!("全部英雄");
        locate!("搜索英雄");
        ctx.input.text = "tai da mi er".into();
        settle!();
        locate!("蛮族之王");
        assert!(
            !ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some("疾风剑豪"))
        );
        if let Some(dir) = std::env::var_os("HERO_QA") {
            std::fs::write(
                std::path::PathBuf::from(dir).join(format!("select-{width}-{dark}.rgb")),
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                    .collect::<Vec<_>>(),
            )?;
        }
        click!("蛮族之王");
        assert_eq!(app.2.as_deref(), Some("蛮族之王"));
    }
    Ok(())
}
