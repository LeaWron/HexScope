use super::*;
include!("hero_index.rs");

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
}
impl Hero<'_> {
    fn label(&self) -> String {
        if self.title.is_empty() || self.title == self.name {
            self.name.into()
        } else {
            format!("{} · {}", self.title, self.name)
        }
    }
    fn rank(&self, q: &str) -> Option<u8> {
        if q.is_empty() || (q == "js" && self.id == 11) || self.id.to_string() == q {
            return Some(0);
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

impl Dashboard {
    pub(crate) fn hero_search(id: i64, query: &str) -> bool {
        known(id).is_some_and(|(id, title, name, keys)| {
            Hero {
                id,
                title,
                name,
                keys,
            }
            .rank(&normalize(query))
            .is_some()
        })
    }
}
fn known(id: i64) -> Option<(i64, &'static str, &'static str, &'static str)> {
    INDEX
        .binary_search_by_key(&id, |r| r.0)
        .ok()
        .map(|i| INDEX[i])
}

impl Dashboard {
    pub(crate) fn champion_name(&self, id: i64) -> String {
        let indexed = known(id);
        self.dict
            .assets
            .iter()
            .filter(|a| a.id == id && a.icon.starts_with("champion/"))
            .map(|a| a.name.as_str())
            .find(|name| {
                let s = name.trim();
                s.chars().any(|c| ('一'..='龥').contains(&c))
                    && !s.starts_with("英雄")
                    && !s.starts_with("未知")
                    && !s.starts_with("占位")
                    // Other modes can reuse a champion's name under a different ID.
                    && (indexed.is_some() || !INDEX.iter().any(|&(_, t, n, _)| s == t || s == n))
            })
            .or_else(|| indexed.map(|row| row.2))
            .map(str::to_owned)
            .unwrap_or_else(|| id.to_string())
    }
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
        let (_, title, name, keys) = if let Some(row) = known(id) {
            row
        } else {
            let name = a.name.trim();
            let title = a.description.trim();
            let valid = |s: &str| {
                s.chars().any(|c| ('一'..='龥').contains(&c))
                    && !s.starts_with("英雄")
                    && s != "未知"
            };
            let (name, title) = if valid(name) {
                (name, title)
            } else {
                (title, "")
            };
            if !valid(name)
                || INDEX.iter().any(|&(_, t, n, _)| {
                    [name, title].iter().any(|value| {
                        normalize(value) == normalize(n) || normalize(value) == normalize(t)
                    })
                })
                || heroes.iter().any(|h: &Hero| h.name == name)
            {
                continue;
            }
            (id, if valid(title) { title } else { "" }, name, "")
        };
        if seen.insert(id) {
            heroes.push(Hero {
                id,
                title,
                name,
                keys,
            })
        }
    }
    for &(id, title, name, keys) in INDEX {
        if seen.insert(id) {
            heroes.push(Hero {
                id,
                title,
                name,
                keys,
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
            let label = heroes
                .iter()
                .find(|h| h.id == id)
                .map(Hero::label)
                .unwrap_or_else(|| self.names("champion", &[id]));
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
    assert_eq!(app.names("champion", &[157, 1]), "亚索 · 安妮");
    let mut asset = app.dict.assets[0].clone();
    app.dict.assets.clear();
    assert_eq!(
        app.names("champion", &[11, 63, 64, 429, 39]),
        "易 · 布兰德 · 李青 · 卡莉丝塔 · 艾瑞莉娅"
    );
    asset.id = 1;
    asset.icon = "champion/1.png".into();
    for name in ["", "1", "#1", "英雄 #1", "未知英雄"] {
        asset.name = name.into();
        app.dict.assets = vec![asset.clone()];
        assert_eq!(app.names("champion", &[1]), "安妮");
    }
    asset.name = "黑暗之女".into();
    app.dict.assets.push(asset.clone());
    assert_eq!(app.names("champion", &[1]), "黑暗之女");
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
    Ok(())
}

#[test]
fn hero_lookup() {
    assert!(INDEX.windows(2).all(|w| w[0].0 < w[1].0));
    let mut dict = meta_data::dictionary();
    let mut form = dict
        .assets
        .iter()
        .find(|a| a.id == 157 && a.icon.starts_with("champion"))
        .unwrap()
        .clone();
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
    struct Fixture(Dashboard, Vec<i64>);
    impl App for Fixture {
        fn ui(&mut self, ui: &mut Ui) {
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
        );
        let mut ctx = cpui::Context::new(palette(dark));
        ctx.set_themes(palette(false), palette(true));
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
        locate!("1  炼金男爵 · 烈娜塔·戈拉斯克  #888");
        locate!("铸星龙王 · 奥瑞利安·索尔");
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
    }
    Ok(())
}
