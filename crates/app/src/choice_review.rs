impl Dashboard {
    fn reconciled_track(&self, m: &MatchRecord, p: &P) -> Option<core_model::ReconciledTrack> {
        use choice_assist::session::pick::{Transform, kind};
        use core_model::AugmentTransformKind as K;
        let key = (
            core_model::canonical_platform_key(&m.platform_id),
            m.game_id,
            p.puuid.clone(),
        );
        let t = self.augment_tracks.lock().unwrap().get(&key).cloned()?;
        if t.champion_id != p.champion_id {
            return None;
        }
        let r = core_model::reconcile_augment_track(&t, &p.augments, |id| {
            kind(&self.meta, id).map(|k| match k {
                Transform::One(_) => K::One,
                Transform::Random => K::Random,
                Transform::All => K::All,
            })
        });
        r.has_changes().then_some(r)
    }
    fn transform_name(&self, id: i64) -> String {
        self.dict
            .assets
            .iter()
            .chain(&self.meta.assets)
            .find(|a| a.id == id && a.icon.starts_with("augment/"))
            .map(|a| a.name.clone())
            .unwrap_or_else(|| format!("#{id}"))
    }
    fn transform_path(&self, steps: &[i64]) -> String {
        steps
            .iter()
            .map(|&id| self.transform_name(id))
            .collect::<Vec<_>>()
            .join(" → ")
    }
    fn transform_summary(&self, r: &core_model::ReconciledTrack) -> String {
        let mut lines: Vec<_> = r
            .chains
            .iter()
            .map(|c| self.transform_path(&c.steps))
            .collect();
        let group = |ids: &[i64]| {
            ids.iter()
                .map(|&id| self.transform_name(id))
                .collect::<Vec<_>>()
                .join("、")
        };
        for g in &r.groups {
            lines.push(format!(
                "{}  {} → {}",
                self.transform_name(g.trigger_id),
                group(&g.before),
                group(&g.after)
            ));
        }
        for u in &r.unattributed {
            lines.push(format!(
                "{} 未归因",
                u.trigger_id
                    .map(|id| self.transform_name(id))
                    .unwrap_or_default()
            ));
        }
        lines.join("\n")
    }
    fn transform_rows(&self, ui: &mut Ui, m: &MatchRecord, p: &P) {
        let Some(r) = self.reconciled_track(m, p) else {
            return;
        };
        let icon = |ui: &mut Ui, id| self.asset_icon(ui, "augment", id, 20, Some(p.champion_id));
        ui.column().gap(3).children(|ui| {
            ui.text("质变链").text_size(12).muted();
            for chain in r.chains {
                ui.row().gap(3).items_center().children(|ui| {
                    for (i, id) in chain.steps.into_iter().enumerate() {
                        if i > 0 {
                            ui.text("→");
                        }
                        icon(ui, id);
                    }
                });
            }
            for g in r.groups {
                ui.flow().gap(3).children(|ui| {
                    icon(ui, g.trigger_id);
                    for id in g.before.into_iter().filter(|&id| id != g.trigger_id) {
                        icon(ui, id);
                    }
                    ui.text("→");
                    for id in g.after {
                        icon(ui, id);
                    }
                });
            }
            for u in r.unattributed {
                ui.row().items_center().gap(4).children(|ui| {
                    if let Some(id) = u.trigger_id {
                        icon(ui, id);
                    }
                    ui.text("未归因").muted();
                });
            }
        });
    }
}

#[test]
fn arena_and_transform_review() -> Result<()> {
    struct View(Dashboard, MatchRecord);
    impl App for View {
        fn ui(&mut self, ui: &mut Ui) {
            let data = std::cell::RefCell::new(Details::new());
            let records = Records::new(data.borrow());
            let m = &self.1;
            let p = &m.participants[0];
            self.0
                .history_card(ui, &records, m, p, 1200., "", true, &mut None);
            self.0
                .history_breakdown(ui, &records, m, 0, &mut None, 1200., true, &mut None);
            let metrics = bar_metrics(&records, m, 0);
            let badges = PrivacyBadges::collect(m, None, BadgeView::All, |_, _| (false, false));
            for team in self.0.team_order(m) {
                assert_eq!(
                    records.outcome(m, team),
                    Some(team > m.participants.iter().map(|q| q.team_id).max().unwrap() / 2)
                );
                self.0.table(
                    &badges,
                    |_, _, _, _, _| {},
                    &records,
                    &metrics,
                    ui,
                    m,
                    team,
                    0,
                    &mut None,
                );
            }
        }
    }
    let mut v = View(
        Dashboard::demo_fixture()?,
        MatchRecord {
            platform_id: "HN1".into(),
            game_id: 71,
            queue_id: 1700,
            ..Default::default()
        },
    );
    let mut buf = cpui::Offscreen::new(1500., 2400., 1.)?;
    for (n, size) in [(8, 2), (4, 3)] {
        v.1.participants = (0..n * size)
            .map(|i| {
                let team_id = i / size + 1;
                P {
                    team_id,
                    champion_id: i + 1,
                    puuid: format!("member-{i}"),
                    placement: Some((n + 1 - team_id) as _),
                    win: team_id > n / 2,
                    ..Default::default()
                }
            })
            .collect();
        v.0.games = vec![v.1.clone()];
        v.0.index = 0;
        v.0.selected = Some("member-0".into());
        assert!(
            v.0.team_order(&v.1)
                .into_iter()
                .eq([1].into_iter().chain((2..=n).rev()))
        );
        for mode in [991, 1237, 1243, 12317, 1238] {
            v.1.participants[0].augments = match mode {
                991 => vec![991],
                1237 => vec![992],
                _ => vec![991, 992],
            };
            let db = choice_assist::session::recorded_fixture(&v.1, mode)?;
            v.0.augment_tracks = load_tracks(&db, std::slice::from_ref(&v.1))?;
            let r = v.0.reconciled_track(&v.1, &v.1.participants[0]);
            match mode {
                991 => assert!(r.is_none()),
                1237 => assert_eq!(r.unwrap().chains[0].steps, [1237, 1238, 991, 992]),
                1238 => assert_eq!(r.unwrap().unattributed.len(), 2),
                _ => assert_eq!(r.unwrap().groups.len(), 1),
            }
            let mut ctx = cpui::Context::new(Theme::light());
            for _ in 0..2 {
                ctx.frame(&mut buf, &mut v);
            }
            let tree = ctx.accessibility();
            let labels: Vec<_> = tree
                .nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()))
                .collect();
            assert!(!labels.contains(&"未知"));
            assert_eq!(labels.contains(&"质变"), mode != 991);
            assert_eq!(
                labels.iter().filter(|&&s| s == "质变链").count(),
                if mode == 991 { 0 } else { 2 }
            );
            assert_eq!(labels.contains(&"未归因"), mode == 1238);
        }
    }
    Ok(())
}
