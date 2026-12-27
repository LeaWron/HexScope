use super::{Storage, Ui, region_label};

fn group(raw: &str) -> Option<(&'static str, &'static [&'static str])> {
    match super::platform_code(raw).as_str() {
        "NJ100" => Some((
            "NJ100",
            &[
                "均衡教派",
                "巨神峰",
                "教育网",
                "男爵领域",
                "皮尔特沃夫",
                "守望之海",
                "影流",
                "祖安",
            ],
        )),
        "GZ100" => Some((
            "GZ100",
            &[
                "暗影岛",
                "卡拉曼达",
                "雷瑟守备",
                "诺克萨斯",
                "征服之海",
                "战争学院",
            ],
        )),
        "CQ100" => Some((
            "CQ100",
            &["班德尔城", "裁决之地", "钢铁烈阳", "皮城警备", "水晶之痕"],
        )),
        "TJ100" => Some(("TJ100", &["比尔吉沃特", "弗雷尔卓德", "扭曲丛林"])),
        "TJ101" => Some(("TJ101", &["德玛西亚", "巨龙之巢", "恕瑞玛", "无畏先锋"])),
        _ => None,
    }
}

pub(super) struct Card {
    pub region: String,
    pub name: String,
    key: Option<String>,
    choice: String,
    failed: bool,
}
impl Card {
    pub fn new(db: &Storage, region: String, name: String, account: &str) -> Self {
        let key = group(&region)
            .filter(|_| !account.trim().is_empty())
            .map(|(platform, _)| {
                let hash = ring::digest::digest(&ring::digest::SHA256, account.as_bytes());
                let hex: String = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
                format!("sidebar.region.{platform}.{hex}")
            });
        let mut failed = false;
        let choice = key
            .as_ref()
            .and_then(|k| match db.setting(k) {
                Ok(v) => v,
                Err(_) => {
                    failed = true;
                    None
                }
            })
            .filter(|v| group(&region).is_some_and(|(_, names)| names.contains(&v.as_str())))
            .unwrap_or_default();
        Self {
            region,
            name,
            key,
            choice,
            failed,
        }
    }
    fn choose(&mut self, db: &Storage, value: &str) {
        if value == self.choice
            || !group(&self.region)
                .is_some_and(|(_, names)| value.is_empty() || names.contains(&value))
        {
            return;
        }
        self.failed = self
            .key
            .as_ref()
            .is_some_and(|key| db.save_setting(key, value).is_err());
        value.clone_into(&mut self.choice);
    }
    pub fn show(&mut self, ui: &mut Ui, db: &Storage) {
        let (base, tag) = core_model::riot_id_parts(&self.name, "");
        if !base.is_empty() {
            let full = core_model::riot_id(&self.name, "");
            ui.row().w_fill().gap(4).items_center().children(|ui| {
                ui.text(base)
                    .text_size(14)
                    .font_semibold()
                    .w_fill()
                    .truncate()
                    .tooltip(&full);
                if !tag.is_empty() {
                    ui.text(format!("#{tag}"))
                        .text_size(13)
                        .muted()
                        .tooltip(&full);
                }
            });
        }
        let label = region_label(&self.region);
        if let Some((platform, names)) = group(&self.region) {
            let options: Vec<_> = std::iter::once(("", label))
                .chain(names.iter().map(|&s| (s, s)))
                .collect();
            let mut selected = self.choice.as_str();
            let changed = ui.key((platform, &self.key), |ui| {
                ui.select(&mut selected, &options).w_fill().changed()
            });
            if self.failed {
                ui.text("区服偏好读写失败，请重新选择")
                    .muted()
                    .text_size(12);
            }
            if changed {
                let next = selected.to_owned();
                self.choose(db, &next);
            }
        } else {
            ui.text(label).muted().truncate();
        }
    }
}

#[test]
fn isolated_preferences() -> super::Result<()> {
    let db = Storage::open(":memory:")?;
    let card = |r: &str, id: &str| Card::new(&db, r.into(), String::new(), id);
    let mut a = card("cn-gz100", "one");
    let key = a.key.clone().unwrap();
    assert!(db.setting(&key)?.is_none());
    a.choose(&db, "祖安");
    assert!(db.setting(&key)?.is_none());
    a.choose(&db, "卡拉曼达");
    assert_eq!(card("TENCENT_GZ100", "one").choice, "卡拉曼达");
    assert!(card("GZ100", "two").choice.is_empty());
    assert_ne!(card("NJ100", "one").key, a.key);
    assert!(card("HN1", "one").key.is_none());
    assert!(card("unknown", "one").key.is_none());
    assert!(card("GZ100", "").key.is_none());
    a.choose(&db, "");
    assert!(card("GZ100", "one").choice.is_empty());
    db.save_setting(&key, "祖安")?;
    assert!(card("GZ100", "one").choice.is_empty());
    Ok(())
}
