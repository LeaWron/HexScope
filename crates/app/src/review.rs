use storage::MatchReview;

#[derive(Default)]
struct Reviews {
    scope: Option<(String, String, usize)>,
    saved: std::collections::HashMap<i64, MatchReview>,
    drafts: std::collections::HashMap<(String, String, i64), String>,
    failed: bool,
    revision: usize,
    write_error: Option<i64>,
}
impl Reviews {
    fn read(&mut self, app: &Dashboard, platform: &str) {
        let key = (platform.to_owned(), app.account.clone(), app.games.len());
        if self.scope.as_ref() == Some(&key) {
            return;
        }
        self.scope = Some(key);
        self.write_error = None;
        self.revision += 1;
        self.saved.clear();
        self.failed = match app.db.reviews(platform, &app.account) {
            Ok(rows) => {
                self.saved = rows;
                false
            }
            Err(_) => true,
        };
    }
    fn retry(&mut self, ui: &mut Ui) {
        let theme = ui.theme();
        ui.text("无法读取本地复盘").text_color(theme.danger);
        if ui.button("重新读取").clicked() {
            self.scope = None;
        }
    }
    fn write(&mut self, app: &Dashboard, m: &MatchRecord, v: MatchReview) -> bool {
        if !app.review_game(m) {
            return false;
        }
        if app
            .db
            .save_review(&m.platform_id, &app.account, m.game_id, &v)
            .is_err()
        {
            self.write_error = Some(m.game_id);
            return false;
        }
        self.saved.insert(m.game_id, v);
        self.write_error = None;
        self.revision += 1;
        true
    }
}
impl Dashboard {
    fn review_region(&self) -> Option<String> {
        if self.region_pending || !league_bridge::public_identity(&self.account, &self.account) {
            return None;
        }
        if let Some((region, id)) = &self.login {
            return (self.sidebar_verified
                && id == &self.account
                && self
                    .connected
                    .as_ref()
                    .is_some_and(|c| platform_code(&c.region) == *region))
            .then(|| region.clone());
        }
        if self.connected.is_some() {
            return None;
        }
        self.owned_cache_region()
    }
    pub(super) fn owned_cache_region(&self) -> Option<String> {
        self.valid_cache()?;
        let (region, exp) = self.cache.as_ref()?;
        let owner = self.db.cached_owner(region, *exp).ok()??;
        (owner == self.account)
            .then(|| concrete_platform(region))
            .flatten()
            .filter(|s| s != "DEMO")
    }
    fn review_game(&self, m: &MatchRecord) -> bool {
        m.game_id > 0
            && self.review_region().as_deref() == Some(&platform_code(&m.platform_id))
            && m.participants
                .iter()
                .any(|q| q.puuid == self.account && history_visible(m, q))
    }
    fn review_editor(&self, ui: &mut Ui, m: &MatchRecord) {
        let theme = ui.theme();
        if !self.review_game(m) {
            return;
        }
        let mut r = self.players.reviews.borrow_mut();
        r.read(self, &m.platform_id);
        ui.row().gap(8).items_center().children(|ui| {
            if r.failed {
                r.retry(ui);
                return;
            }
            let Some(mut v) = r.saved.get(&m.game_id).cloned() else {
                return;
            };
            let key = (m.platform_id.clone(), self.account.clone(), m.game_id);
            if ui
                .button(if v.starred {
                    "取消收藏"
                } else {
                    "收藏本局"
                })
                .clicked()
            {
                v.starred = !v.starred;
                if !r.write(self, m, v.clone()) {
                    v.starred = !v.starred;
                }
            }
            let draft = r
                .drafts
                .entry(key.clone())
                .or_insert_with(|| v.note.clone());
            ui.text_input(draft).placeholder("本局复盘笔记").w(280);
            let dirty = *draft != v.note;
            let save = dirty && ui.button("保存笔记").primary().clicked();
            let clear = !draft.is_empty() && ui.button("清除笔记").clicked();
            if !dirty && !v.note.is_empty() {
                ui.text("已保存").text_color(theme.accent);
            }
            if save || clear {
                v.note = if clear { String::new() } else { draft.clone() };
                if r.write(self, m, v) {
                    r.drafts.remove(&key);
                }
            } else if !dirty {
                r.drafts.remove(&key);
            }
            if r.write_error == Some(m.game_id) {
                ui.text("本地写入失败，请重试").text_color(theme.danger);
            }
        });
    }
    fn review_event(&self, ui: &mut Ui, m: &MatchRecord, state: &mut MatchTimeline, player: &mut Option<P>) {
        let Some(data) = &state.data else { return };
        if !self.review_game(m) {
            return;
        }
        let mut r = self.players.reviews.borrow_mut();
        let Some(mut v) = r.saved.get(&m.game_id).cloned() else {
            return;
        };
        let key = |e: &BuildEvent| {
            format!(
                "{}:{}:{:?}:{:?}:{}",
                e.at_ms,
                e.kind,
                e.killer,
                e.victim,
                event_target(e)
            )
        };
        let f = &mut state.event_filter;
        ui.row().gap(8).items_center().children(|ui| {
            if !v.bookmark.is_empty() {
                if let Some((i, e)) = data
                    .events
                    .iter()
                    .enumerate()
                    .find(|(_, e)| key(e) == v.bookmark)
                {
                    if ui.button(format!("定位 {}", build_time(e.at_ms))).clicked() {
                        *f = EventFilter::default();
                        f.kinds.fill(true);
                        f.expanded = Some(i);
                    }
                    if f.expanded == Some(i) {
                        self.event_actor(ui, m, data, e.killer, false, player);
                        ui.text(
                            EVENT_TYPES
                                .iter()
                                .find(|k| k.0 == e.kind)
                                .map_or("事件", |k| k.1),
                        );
                        if e.victim.is_some() {
                            self.event_actor(ui, m, data, e.victim, false, player);
                        }
                        if let Some((x, y)) = e.position {
                            ui.text(format!("位置 ({x}, {y})")).muted();
                        }
                    }
                }
                if ui.button("移除书签").clicked() {
                    v.bookmark.clear();
                    r.write(self, m, v.clone());
                }
            }
            if let Some(e) = f.expanded.and_then(|i| data.events.get(i))
                && key(e) != v.bookmark
                && ui
                    .button(format!(
                        "{} {}",
                        if v.bookmark.is_empty() {
                            "标记"
                        } else {
                            "移动书签到"
                        },
                        build_time(e.at_ms)
                    ))
                    .clicked()
            {
                v.bookmark = key(e);
                r.write(self, m, v);
            }
        });
    }
}

#[test]
fn review_roundtrip() -> Result<()> {
    struct View(Dashboard);
    impl App for View {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.review(ui);
        }
    }
    for (w, h, dark) in [(1080, 640, true), (1500, 920, false)] {
        let path = std::env::temp_dir().join(format!(
            "review-{w}-{}.sqlite",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let mut db = Storage::open(&path)?;
        let mut m = Dashboard::demo_fixture()?.games.remove(0);
        m.source = "import".into();
        m.game_id = 301;
        for region in ["HN2", "HN1"] {
            m.platform_id = region.into();
            for (i, p) in m.participants.iter_mut().enumerate() {
                p.platform_id = region.into();
                p.game_id = m.game_id;
                p.puuid = format!("review-{i}");
                p.riot_name = format!("玩家{i}");
            }
            db.upsert_match(&m, None)?;
        }
        db.save_session_cache(&core_model::SessionCache {
            puuid: "review-0".into(),
            platform_id: "HN1".into(),
            expires_at: i64::MAX - 60000,
            ..Default::default()
        })?;
        let mut view = View(Dashboard::load(db, String::new())?);
        view.0.page = 2;
        let mut ctx = cpui::Context::new(crate::palette(dark));
        let mut buf = cpui::Offscreen::new(w as f32, h as f32, 1.)?;
        macro_rules! draw {
            () => {
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut view);
                }
            };
        }
        macro_rules! shot {
            ($name:expr) => {
                if let Some(dir) = std::env::var_os("REVIEW_QA") {
                    let mut b = format!("P6\n{w} {h}\n255\n").into_bytes();
                    b.extend(
                        buf.snapshot()
                            .pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                    );
                    std::fs::write(
                        std::path::Path::new(&dir).join(format!("{}-{w}.ppm", $name)),
                        b,
                    )?;
                }
            };
        }
        macro_rules! click {
            ($name:expr) => {{
                draw!();
                let b = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        (n.label().or(n.value()) == Some($name) || n.placeholder() == Some($name))
                            .then(|| n.bounds())
                            .flatten()
                    })
                    .expect($name);
                assert!(
                    b.x0 >= 0. && b.x1 <= w as f64 && b.y0 >= 0. && b.y1 <= h as f64,
                    "{} {:?}",
                    $name,
                    b
                );
                ctx.input.pointer = Some(((b.x0 + b.x1) as f32 / 2., (b.y0 + b.y1) as f32 / 2.));
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = false;
                ctx.input.released = true;
                ctx.frame(&mut buf, &mut view);
                draw!();
            }};
        }
        click!("本人档案");
        assert_eq!(view.0.selected.as_deref(), Some("review-0"));
        let i = view.0.index;
        view.0.inspect(i, "review-0".into());
        click!("收藏本局");
        shot!("start");
        click!("本局复盘笔记");
        ctx.input.text = "团战前留好闪现".into();
        draw!();
        click!("‹ 返回战绩");
        click!("筛选");
        click!("只看收藏");
        view.0.inspect(i, "review-0".into());
        let db = std::mem::replace(&mut view.0.db, Storage::open(":memory:")?);
        view.0
            .db
            .save_session_cache(&db.load_valid_session_cache(0)?.unwrap())?;
        click!("保存笔记");
        assert_eq!(view.0.players.reviews.borrow().write_error, Some(301));
        shot!("retry");
        view.0.db = db;
        click!("保存笔记");
        shot!("saved");
        click!("事件");
        let timeline = Timeline {
            events: vec![BuildEvent {
                at_ms: 93000,
                kind: "CHAMPION_KILL".into(),
                killer: Some(1),
                victim: Some(2),
                position: Some((230, 450)),
                ..Default::default()
            }],
            players: [(1, "review-0".into()), (2, "review-1".into())]
                .into_iter()
                .collect(),
        };
        view.0.timeline.get_mut().data = Some(timeline.clone());
        view.0.timeline.get_mut().event_filter.expanded = Some(0);
        click!("标记 01:33");
        assert!(
            !view.0.db.reviews("HN1", "review-0")?[&301]
                .bookmark
                .is_empty()
        );
        view.0.inspect(i, "review-1".into());
        draw!();
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()) == Some("取消收藏"))
        );
        drop(view);
        view = View(Dashboard::load(Storage::open(&path)?, String::new())?);
        view.0.page = 2;
        for (region, id, star) in [
            ("HN1", "review-0", true),
            ("HN2", "review-0", false),
            ("HN1", "review-1", false),
        ] {
            let v = view.0.db.reviews(region, id)?;
            assert_eq!(v[&301].starred, star);
            assert_eq!(v[&301].note, if star { "团战前留好闪现" } else { "" });
        }
        click!("本人档案");
        click!("筛选");
        click!("只看收藏");
        shot!("stars");
        assert_eq!(view.0.players.home.matching.len(), 1);
        view.0.inspect(view.0.index, "review-0".into());
        click!("事件");
        view.0.timeline.get_mut().data = Some(timeline);
        click!("定位 01:33");
        assert_eq!(view.0.timeline.get_mut().event_filter.expanded, Some(0));
        shot!("bookmark");
        click!("移除书签");
        click!("清除笔记");
        click!("取消收藏");
        click!("‹ 返回战绩");
        assert!(view.0.players.home.filters.stars && view.0.players.home.matching.is_empty());
        assert!(view.0.db.reviews("HN1", "review-0")?[&301] == MatchReview::default());
        let a = &mut view.0;
        let saved = MatchReview {
            note: "保留笔记".into(),
            ..Default::default()
        };
        a.db.save_review("HN1", "review-0", 301, &saved)?;
        let key = ("HN1".into(), "review-0".into(), 301);
        a.players
            .reviews
            .get_mut()
            .drafts
            .insert(key, "草稿".into());
        let mut session = core_model::SessionCache {
            platform_id: "HN1".into(),
            puuid: "review-1".into(),
            expires_at: i64::MAX - 60000,
            ..Default::default()
        };
        assert_eq!(a.review_region().as_deref(), Some("HN1"));
        a.db.save_session_cache(&session)?;
        assert!(a.review_region().is_none());
        assert!(
            !a.players
                .reviews
                .borrow_mut()
                .write(a, &m, MatchReview::default())
        );
        draw!();
        assert!(view.0.players.reviews.borrow().scope.is_none());
        assert!(view.0.players.reviews.borrow().drafts.is_empty());
        assert!(view.0.db.reviews("HN1", "review-0")?[&301] == saved);
        session.puuid = "review-0".into();
        view.0.db.save_session_cache(&session)?;
        assert_eq!(view.0.review_region().as_deref(), Some("HN1"));
        view.0.account = "review-1".into();
        assert!(view.0.review_region().is_none());
        view.0.account.clear();
        draw!();
        assert!(!view.0.players.home.filters.stars);
        view.0.account = "review-0".into();
        view.0.cache = Some(("HN1".into(), 1));
        assert!(view.0.review_region().is_none());
        drop(view);
        std::fs::remove_file(path)?;
    }
    Ok(())
}
