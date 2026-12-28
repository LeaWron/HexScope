impl Dashboard {
    pub(crate) fn history_hero_select(
        &self,
        ui: &mut Ui,
        hero: &mut String,
        heroes: &[(String, String)],
    ) {
        let label = heroes
            .iter()
            .find(|(key, _)| key == hero)
            .map_or(hero.as_str(), |(_, label)| label.as_str());
        let trigger = ui
            .button(label)
            .outline()
            .icon_end(cpui::IconName::ChevronDown)
            .w_fill()
            .response();
        ui.popover(&trigger).w(224).children(|ui| {
            let mut query = ui.local("history-hero-query", String::new);
            if trigger.clicked() {
                query.clear();
            }
            let input = ui
                .text_input(&mut query)
                .placeholder("搜索英雄")
                .clearable()
                .w_fill()
                .response();
            if trigger.clicked() {
                ui.focus(&input);
            }
            let q = normalize(&query);
            ui.local_mut("history-hero-query", String::new, |s| *s = query);
            let candidates = roster(&self.dict.assets);
            let mut hits = Vec::new();
            if q.is_empty() {
                hits.push((0, "", "全部英雄"));
            }
            for h in &candidates {
                if let Some(rank) = h.rank(&q) {
                    hits.push((rank, h.label(), h.label()));
                }
            }
            // Keep IDs from records that predate or extend the current roster.
            for (key, label) in heroes {
                if !key.is_empty() && !candidates.iter().any(|h| h.label() == key)
                    && normalize(label).contains(&q)
                {
                    hits.push((3, key.as_str(), label.as_str()));
                }
            }
            hits.sort_by_key(|row| row.0);
            if hits.is_empty() {
                ui.text("未找到英雄").muted();
            } else {
                ui.scroll()
                    .w_fill()
                    .h(32 * hits.len().min(7) as i32)
                    .children(|ui| {
                        for (_, key, label) in hits {
                            if ui.menu_item(label).clicked() {
                                *hero = key.to_owned();
                                ui.close_popover();
                            }
                        }
                    });
            }
        });
    }
}
