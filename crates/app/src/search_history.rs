const RECENT_PLAYER: &str = "最近查看";

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct SearchHistory {
    queries: Vec<RecentQuery>,
    players: Vec<RecentPlayer>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct RecentQuery {
    name: String,
    tag: String,
    target: String,
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct RecentPlayer {
    platform: String,
    puuid: String,
    label: String,
    profile_icon_id: Option<i64>,
    level: Option<u32>,
    private: Option<bool>,
}

impl RecentPlayer {
    fn matches(&self, region: &str, id: &str) -> bool {
        self.puuid == id && platform_code(&self.platform) == platform_code(region)
    }

    fn merge(&mut self, card: &league_bridge::SearchCardPreview) {
        self.profile_icon_id = card
            .profile_icon_id
            .filter(|&v| v > 0)
            .or(self.profile_icon_id);
        self.level = card.level.filter(|&v| v > 0).or(self.level);
        self.private = self.private.max(card.private);
    }

    fn hit(&self, client: Option<&str>) -> Option<Hit> {
        if client.is_some_and(|c| !history_reachable(c, &self.platform)) {
            return None;
        }
        Some(Hit {
            region: self.platform.clone(),
            id: self.puuid.clone(),
            label: self.label.clone(),
            source: RECENT_PLAYER,
            online: client.map(|_| lookup::Player {
                platform: self.platform.clone(),
                puuid: self.puuid.clone(),
                riot_name: self.label.clone(),
                source: lookup::Source::Name,
                profile_icon_id: self.profile_icon_id,
                level: self.level,
                private: self.private,
                last_game_date: None,
            }),
        })
    }
}

impl SearchHistory {
    const KEY: &'static str = "search_history";

    pub(super) fn load(db: &Storage) -> Self {
        let mut history: Self = db
            .setting(Self::KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        history.queries.truncate(10);
        history.players.truncate(16);
        history
    }

    fn save(&self, db: &Storage) {
        if let Err(err) = serde_json::to_string(self)
            .map_err(|e| e.to_string())
            .and_then(|raw| db.save_setting(Self::KEY, &raw).map_err(|e| e.to_string()))
        {
            eprintln!("保存搜索历史失败 {err}");
        }
    }

    fn record_query(&mut self, db: &Storage, q: RecentQuery) {
        let folded = q.name.to_lowercase();
        self.queries.retain(|old| {
            old.name.to_lowercase() != folded
                || !old.tag.eq_ignore_ascii_case(&q.tag)
                || !old.target.eq_ignore_ascii_case(&q.target)
        });
        self.queries.insert(0, q);
        self.queries.truncate(10);
        self.save(db);
    }

    fn record_player(&mut self, db: &Storage, hit: &Hit, card: &league_bridge::SearchCardPreview) {
        if platform_code(&hit.region) == "DEMO"
            || hit.id.trim().is_empty()
            || hit.label.trim().is_empty()
        {
            return;
        }
        let mut player = self
            .players
            .iter()
            .position(|p| p.matches(&hit.region, &hit.id))
            .map(|i| self.players.remove(i))
            .unwrap_or_else(|| RecentPlayer {
                platform: hit.region.clone(),
                puuid: hit.id.clone(),
                label: String::new(),
                profile_icon_id: None,
                level: None,
                private: None,
            });
        player.label.clone_from(&hit.label);
        player.merge(card);
        self.players.insert(0, player);
        self.players.truncate(16);
        self.save(db);
    }

    fn update_preview(&mut self, db: &Storage, card: &league_bridge::SearchCardPreview) {
        if let Some(p) = self
            .players
            .iter_mut()
            .find(|p| p.matches(&card.platform, &card.puuid))
        {
            let old = p.clone();
            p.merge(card);
            if old != *p {
                self.save(db);
            }
        }
    }

    fn remove_query(&mut self, db: &Storage, idx: usize) {
        self.queries.remove(idx);
        self.save(db);
    }
    fn clear_queries(&mut self, db: &Storage) {
        self.queries.clear();
        self.save(db);
    }
    fn remove_player(&mut self, db: &Storage, platform: &str, puuid: &str) {
        self.players.retain(|p| !p.matches(platform, puuid));
        self.save(db);
    }
    fn clear_players(&mut self, db: &Storage) {
        self.players.clear();
        self.save(db);
    }
}

fn recent_heading(ui: &mut Ui, title: &'static str) -> bool {
    let mut clear = false;
    ui.row().w_fill().items_center().children(|ui| {
        ui.text(title).muted().text_size(13);
        ui.spacer();
        clear = ui.button("清空").small().ghost().clicked();
    });
    clear
}

impl Dashboard {
    fn recent_searches(&mut self, ui: &mut Ui) {
        let mut repeat = None;
        let mut remove = None;
        ui.scroll().fill().gap(8).children(|ui| {
            if !self.search_history.queries.is_empty() {
                if recent_heading(ui, "最近搜索") {
                    self.search_history.clear_queries(&self.db);
                }
                ui.flow().w_fill().gap(6).children(|ui| {
                    for (idx, q) in self.search_history.queries.iter().enumerate() {
                        let mut label = String::new();
                        if !q.target.is_empty() {
                            label = format!("{} · ", crate::region_label(&q.target));
                        }
                        label.push_str(&q.name);
                        if !q.tag.is_empty() {
                            label.push('#');
                            label.push_str(&q.tag);
                        }
                        let muted = ui.theme().muted;
                        ui.row()
                            .rounded(16)
                            .bg(muted)
                            .items_center()
                            .gap(0)
                            .children(|ui| {
                                if ui.button(label).ghost().small().clicked() {
                                    repeat = Some(q.clone());
                                }
                                if ui.button("×").ghost().small().w(24).clicked() {
                                    remove = Some(idx);
                                }
                            });
                    }
                });
            }
            let client = self.connected.as_ref().map(|c| c.region.as_str());
            let rows: Vec<_> = self
                .search_history
                .players
                .iter()
                .filter_map(|p| p.hit(client))
                .collect();
            if !rows.is_empty() {
                if recent_heading(ui, "最近查看") {
                    self.search_history.clear_players(&self.db);
                } else {
                    self.search_cards(ui, Some(&rows));
                }
            }
        });
        if let Some(i) = remove {
            self.search_history.remove_query(&self.db, i);
        } else if let Some(q) = repeat {
            self.players.lookup.target = self
                .connected
                .as_ref()
                .and_then(|c| core_model::cn_region(&c.region))
                .and_then(|_| {
                    lookup::CN_SEARCH_REGIONS
                        .iter()
                        .copied()
                        .find(|s| s.eq_ignore_ascii_case(&q.target))
                })
                .unwrap_or("");
            self.submit_lookup(q.name, q.tag);
        }
    }
}

#[cfg(test)]
mod search_history_tests {
    use super::*;

    fn hit(platform: &str, id: &str) -> Hit {
        Hit {
            region: platform.into(),
            id: id.into(),
            label: "小雨#123".into(),
            source: "本地",
            online: None,
        }
    }

    #[test]
    fn search_history_queries() -> Result<()> {
        let db = Storage::open(":memory:")?;
        assert!(SearchHistory::load(&db).queries.is_empty());
        db.save_setting(SearchHistory::KEY, "{broken")?;
        let mut app = Dashboard::load(db, String::new())?;
        assert!(app.search_history.players.is_empty());
        app.submit_lookup("".into(), "".into());
        app.submit_lookup("名字".into(), "?!".into());
        assert!(app.search_history.queries.is_empty());
        let history = &mut app.search_history;
        for i in 0..12 {
            history.record_query(
                &app.db,
                RecentQuery {
                    name: format!("Écho{i}"),
                    tag: "Ab".into(),
                    target: "HN1".into(),
                },
            );
        }
        history.record_query(
            &app.db,
            RecentQuery {
                name: "éCHO4".into(),
                tag: "aB".into(),
                target: "hn1".into(),
            },
        );
        let saved = SearchHistory::load(&app.db);
        assert_eq!(saved.queries.len(), 10);
        assert_eq!(saved.queries[0].name, "éCHO4");
        assert_eq!(saved.queries[1].name, "Écho11");
        assert_eq!(saved.queries[9].name, "Écho2");
        history.remove_query(&app.db, 0);
        assert_eq!(SearchHistory::load(&app.db).queries.len(), 9);
        history.clear_queries(&app.db);
        assert!(SearchHistory::load(&app.db).queries.is_empty());
        Ok(())
    }

    #[test]
    fn search_history_players() -> Result<()> {
        let db = Storage::open(":memory:")?;
        let mut recent = SearchHistory::default();
        let card = Default::default();
        for h in [
            hit("DEMO", "1"),
            hit("HN1", " "),
            Hit {
                label: String::new(),
                ..hit("HN1", "1")
            },
        ] {
            recent.record_player(&db, &h, &card);
        }
        assert!(recent.players.is_empty());
        for i in 0..18 {
            recent.record_player(&db, &hit("HN1", &i.to_string()), &card);
        }
        recent.record_player(&db, &hit("CN_HN1", "4"), &card);
        let mut tabs = PlayerTabs::default();
        tabs.receive_previews(
            &db,
            &mut recent,
            std::iter::once(league_bridge::SearchEvent::SearchPreview(
                league_bridge::SearchCardPreview {
                    platform: "hn1".into(),
                    puuid: "4".into(),
                    private: Some(true),
                    profile_icon_id: Some(42),
                    level: Some(99),
                    last_game_date: Some(1700000000),
                    top_champions: vec![7],
                    ..Default::default()
                },
            )),
        );
        let saved = SearchHistory::load(&db);
        assert_eq!(saved.players.len(), 16);
        assert_eq!(saved.players[15].puuid, "2");
        assert_eq!(saved.players[1].puuid, "17");
        let p = &saved.players[0];
        assert_eq!(p.puuid, "4");
        assert_eq!(
            (p.profile_icon_id, p.level, p.private),
            (Some(42), Some(99), Some(true))
        );
        assert!(p.hit(Some("KR")).is_none());
        assert!(p.hit(None).unwrap().online.is_none());
        let h = p.hit(Some("GZ100")).unwrap();
        assert!(h.online.is_some());
        let hidden = tabs.previews.card(&h);
        assert!(hidden.last_game_date.is_none() && hidden.top_champions.is_empty());
        recent.record_player(&db, &hit("KR", "4"), &card);
        recent.remove_player(&db, "cn_hn1", "4");
        let saved = SearchHistory::load(&db);
        assert_eq!(saved.players.len(), 15);
        assert_eq!(saved.players[0].platform, "KR");
        recent.clear_players(&db);
        assert!(SearchHistory::load(&db).players.is_empty());
        Ok(())
    }

    #[test]
    fn search_history_clicks() -> Result<()> {
        struct View(Dashboard);
        impl App for View {
            fn ui(&mut self, ui: &mut Ui) {
                self.0.review(ui);
            }
        }
        let mut v = View(Dashboard::load(Storage::open(":memory:")?, String::new())?);
        v.0.apply_events([
            BridgeEvent::Account("owner".into()),
            BridgeEvent::Connected("HN1".into(), "本人".into()),
        ]);
        v.0.page = 2;
        v.0.clear_view();
        v.0.open_search_tab();
        let mut ctx = cpui::Context::new(Theme::dark());
        let mut buf = cpui::Offscreen::new(860., 600., 1.)?;
        macro_rules! click {
            ($text:expr) => {{
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut v);
                }
                let r = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| {
                        n.label()
                            .or(n.value())
                            .filter(|s| *s == $text)
                            .and_then(|_| n.bounds())
                    })
                    .last()
                    .expect($text);
                ctx.input.pointer =
                    Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut v);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut v);
                ctx.input.down = false;
                ctx.input.released = true;
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut v);
                }
            }};
        }
        let q = RecentQuery {
            name: "旅人".into(),
            tag: "007".into(),
            target: "GZ100".into(),
        };
        v.0.search_history.record_query(&v.0.db, q.clone());
        click!("×");
        assert!(v.0.queries[1].is_empty() && v.0.search_history.queries.is_empty());
        v.0.search_history.record_query(&v.0.db, q);
        click!("联盟二区 · 旅人#007");
        assert_eq!(v.0.queries[1], "旅人#007");
        assert_eq!(v.0.players.lookup.target, "GZ100");
        assert_eq!(v.0.players.lookup.tag, "007");
        click!("Clear");
        click!("Clear");
        assert!(v.0.queries[1].is_empty());
        v.0.search_history
            .record_player(&v.0.db, &hit("HN1", "peer"), &Default::default());
        click!("×");
        assert!(v.0.search_history.players.is_empty() && v.0.players.lookup.chosen.is_none());
        assert!(v.0.players.parked.is_empty());
        v.0.search_history
            .record_player(&v.0.db, &hit("HN1", "peer"), &Default::default());
        click!("小雨");
        assert_eq!(v.0.players.lookup.chosen.as_ref().unwrap().id, "peer");
        click!("返回");
        assert!(v.0.queries[1].is_empty() && v.0.players.lookup.open);
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()) == Some("最近查看"))
        );
        Ok(())
    }
}
