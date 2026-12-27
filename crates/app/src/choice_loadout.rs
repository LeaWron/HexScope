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
        let mut value: Self = db
            .setting(KEY)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        value.validate();
        value
    }
    fn validate(&mut self) {
        if !self.visible.contains(&true) {
            *self = Self::default();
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
