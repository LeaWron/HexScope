use super::{Dashboard, Ui, metaui::tactics::ShopPage};
use overlay_ocr::companion::Tab;

const KEY: &str = "choice_shop_tabs";
const PAGES: [(ShopPage, &str); 4] = [
    (ShopPage::Starter, "出门装"),
    (ShopPage::Popular, "热门装备"),
    (ShopPage::Boots, "鞋子"),
    (ShopPage::Core, "核心组合"),
];

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Options {
    visible: [bool; 4],
    pub(super) home: ShopPage,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            visible: [true; 4],
            home: ShopPage::Popular,
        }
    }
}
impl Options {
    pub(super) fn load(db: &crate::Storage) -> Self {
        let mut value = Self::default();
        let raw = match db.setting(KEY) {
            Ok(None) => return value,
            Ok(Some(raw)) => raw,
            Err(e) => { eprintln!("装备页偏好读取失败 {e}"); return value; }
        };
        let Ok(serde_json::Value::Object(fields)) = serde_json::from_str(&raw) else {
            eprintln!("装备页偏好格式错误");
            return value;
        };
        if let Some(home) = fields.get("home") {
            match serde_json::from_value(home.clone()) {
                Ok(page) => value.home = page,
                Err(_) => eprintln!("装备页首页设置无效"),
            }
        }
        if let Some(visible) = fields.get("visible") {
            if let Some(items) = visible.as_array() {
                for (i, (slot, item)) in value.visible.iter_mut().zip(items).enumerate() {
                    if let Some(on) = item.as_bool() { *slot = on; }
                    else { eprintln!("装备页显示设置第 {} 项无效", i + 1); }
                }
            } else { eprintln!("装备页显示设置格式错误"); }
        }
        value.validate();
        value
    }
    fn validate(&mut self) {
        if !self.visible.contains(&true) {
            self.visible = Self::default().visible;
        } else if !self.visible[self.home as usize] {
            self.home = self.pages().next().unwrap().0;
        }
    }
    fn pages(self) -> impl Iterator<Item = (ShopPage, &'static str)> {
        PAGES
            .into_iter()
            .filter(move |(tab, _)| self.visible[*tab as usize])
    }
    pub(super) fn select(self, id: usize) -> Option<ShopPage> {
        self.pages()
            .find(|(page, _)| *page as usize == id)
            .map(|r| r.0)
    }
    pub(super) fn tabs(self, page: ShopPage) -> Vec<Tab> {
        self.pages()
            .map(|(p, label)| Tab {
                id: p as usize,
                label,
                selected: p == page,
            })
            .collect()
    }
}
impl Dashboard {
    pub(crate) fn tick_joint_assist(&mut self) {
        self.tick_assist();
        let Some(job) = self.assist.job.as_ref() else {
            return;
        };
        let stats = if self.live.as_ref().is_some_and(|m| {
            core_model::is_hex_assist_queue(m.queue_id)
                && (m.game_version.is_empty()
                    || crate::pairs::version(&m.game_version, &self.meta.patch_version))
                && self.login.as_ref().is_some_and(|(region, owner)| {
                    owner == &self.account
                        && crate::concrete_platform(&m.platform_id).as_ref() == Some(region)
                })
        }) && job.band == self.band
            && job.patch == self.dict.patch_version
            && self.sidebar_verified
        {
            self.joint_stats_for(job.lease.hero(), self.live.as_ref().is_some_and(|m| core_model::is_hex_custom_queue(m.queue_id)))
        } else {
            Default::default()
        };
        job.session.lock().unwrap().joint = stats;
    }

    pub(crate) fn shop_settings(&mut self, ui: &mut Ui) {
        let mut options = self.assist.shop;
        ui.flow().w_fill().gap(14).items_center().children(|ui| {
            ui.text("出装页签");
            for (page, label) in PAGES {
                let locked = options.visible[page as usize] && options.pages().count() == 1;
                ui.switch(&mut options.visible[page as usize], label)
                    .disabled(locked);
            }
        });
        options.validate();
        let tabs = options
            .pages()
            .map(|(p, label)| (p as usize, label))
            .collect::<Vec<_>>();
        let mut home = options.home as usize;
        ui.row().items_center().gap(10).children(|ui| {
            ui.text("默认打开");
            ui.select(&mut home, &tabs).w(152);
        });
        options.home = options.select(home).unwrap_or(options.home);
        if self.assist.shop != options {
            let result = serde_json::to_string(&options)
                .map_err(|e| e.to_string())
                .and_then(|s| self.db.save_setting(KEY, &s).map_err(|e| e.to_string()));
            if let Err(e) = result {
                self.save_error = Some(format!("出装设置保存失败 · {e}"));
                return;
            }
            self.assist.shop = options;
            if let Some(job) = &self.assist.job {
                job.session.lock().unwrap().set_shop(options);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_and_restore_tabs() -> crate::Result<()> {
        let db = crate::Storage::open(":memory:")?;
        let mut cfg = Options::load(&db);
        assert_eq!(cfg.tabs(cfg.home).len(), 4);
        db.save_setting(KEY, r#"{"visible":[false,"bad",true,false],"home":"Boots"}"#)?;
        let restored = Options::load(&db);
        assert_eq!(restored.visible, [false,true,true,false]);
        assert_eq!(restored.home, ShopPage::Boots);
        db.save_setting(KEY, r#"{"visible":[false,true,false,true],"home":"FuturePage"}"#)?;
        assert_eq!(Options::load(&db).visible, [false,true,false,true]);
        cfg.visible = [false, false, true, true];
        cfg.validate();
        assert_eq!(cfg.home, ShopPage::Boots);
        assert!(cfg.select(1).is_none() && cfg.select(4).is_none());
        cfg.home = ShopPage::Core;
        db.save_setting(KEY, &serde_json::to_string(&cfg)?)?;
        let loaded = Options::load(&db);
        assert_eq!(loaded, cfg);
        let tabs = loaded.tabs(loaded.home);
        assert_eq!(
            tabs.iter()
                .map(|t| (t.label, t.selected))
                .collect::<Vec<_>>(),
            [("鞋子", false), ("核心组合", true)]
        );
        db.save_setting(KEY, r#"{"visible":[false,false,false,false]}"#)?;
        assert_eq!(Options::load(&db), Options::default());
        Ok(())
    }
}

// Keep public and personal denominators separate. Only compare a candidate
// with cards already held, never with another mutually exclusive offer.
impl crate::joint::Stats {
    pub(crate) fn pair_lines(
        &self,
        dict: &crate::MetaSnapshot,
        held: &[i64],
        candidate: i64,
    ) -> Vec<String> {
        self.cards
            .iter()
            .filter_map(|(&(a, b), n)| {
                let partner = if a == candidate {
                    b
                } else if b == candidate {
                    a
                } else {
                    return None;
                };
                if !held.contains(&partner) || held.contains(&candidate) {
                    return None;
                }
                let name = crate::metaui::title(dict, partner)?;
                Some(format!("本地·与{name} {}", n.label()))
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn shop_lines(
        &self,
        dict: &crate::MetaSnapshot,
        held: &[i64],
        owned: &[i64],
    ) -> Vec<String> {
        self.shop_rows(dict, held, owned)
            .into_iter()
            .map(|(_, text)| text)
            .collect()
    }

    pub(super) fn shop_rows(
        &self,
        dict: &crate::MetaSnapshot,
        held: &[i64],
        owned: &[i64],
    ) -> Vec<(bool, String)> {
        let mut lines = Vec::new();
        let names = |a, i| {
            if !held.contains(&a) || owned.contains(&i) {
                return None;
            }
            let augment = crate::metaui::title(dict, a)?;
            let item = self.items.get(&i)?;
            Some(format!("{augment}×{item}"))
        };
        for (&(a, i), &(rate, games, low)) in &self.public {
            if let Some(name) = names(a, i) {
                lines.push((
                    if low || games < 20 {
                        3
                    } else if rate > 50. + 98. / (games as f64).sqrt() {
                        0
                    } else {
                        2
                    },
                    rate,
                    std::cmp::Reverse(games),
                    format!(
                        "ARAMKit·{} {name} {rate:.2}%·{games}场{}",
                        crate::BAND_NAMES[self.band],
                        if low || games < 20 { "·样本少" } else { "" }
                    ),
                ));
            }
        }
        for (&(a, i), n) in &self.gear {
            if let Some(name) = names(a, i) {
                let tag = if n.strong() { "本地高胜" } else { "本地" };
                lines.push((
                    if n.strong() { 1 } else { 4 },
                    100. * n.wins as f64 / n.games as f64,
                    std::cmp::Reverse(n.games),
                    format!("{tag} {name} {}", n.label()),
                ));
            }
        }
        lines.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| {
                    if a.0 < 2 {
                        b.1.total_cmp(&a.1)
                    } else {
                        a.2.cmp(&b.2)
                    }
                })
                .then(a.2.cmp(&b.2))
        });
        lines
            .into_iter()
            .map(|(rank, _, _, text)| (rank < 2, text))
            .collect()
    }
}
