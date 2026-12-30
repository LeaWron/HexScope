use super::*;
use core_model::ParticipantRecord;

type Game<'a> = (&'a MatchRecord, &'a ParticipantRecord);

impl Dashboard {
    fn form_games(&self, hero: i64, custom: bool) -> Vec<Game<'_>> {
        let Some(region) = self.owned_cache_region() else {
            return vec![];
        };
        let owner = &self.account;
        if self.region_pending
            || !self.automation.history
            || !self.automation.archive
            || !league_bridge::public_identity(owner, owner)
            || owner
                .to_ascii_lowercase()
                .split(['-', '_'])
                .next()
                .is_some_and(|id| matches!(id, "demo" | "temp" | "temporary"))
            || self
                .connected
                .as_ref()
                .is_some_and(|card| concrete_platform(&card.region).as_ref() != Some(&region))
            || self.connected.is_some()
                && (!self.sidebar_verified
                    || self.login.as_ref() != Some(&(region.clone(), owner.clone())))
            || self
                .login
                .as_ref()
                .is_some_and(|(r, id)| r != &region || id != owner)
        {
            return vec![];
        }
        let mut games: Vec<_> = self
            .games
            .iter()
            .filter_map(|m| {
                if !core_model::is_hex_display_queue(m.queue_id)
                    || core_model::is_hex_custom_queue(m.queue_id) != custom
                    || m.source != "sgp"
                    || m.game_id <= 0
                    || m.game_creation <= 0
                    || m.archived_at <= 0
                    || m.game_duration <= 0
                    || m.game_version == "演示"
                    || m.winning_team_id <= 0
                {
                    return None;
                }
                let mut mine = m.participants.iter().filter(|p| p.puuid == *owner);
                let p = mine.next()?;
                (mine.next().is_none()
                    && p.game_id == m.game_id
                    && core_model::same_platform(&p.platform_id, &m.platform_id)
                    && p.champion_id == hero
                    && concrete_platform(&m.platform_id).as_ref() == Some(&region)
                    && p.team_id > 0
                    && p.win == (p.team_id == m.winning_team_id)
                    && [
                        p.kills,
                        p.deaths,
                        p.assists,
                        p.total_damage_dealt_to_champions,
                    ]
                    .iter()
                    .all(|v| *v >= 0))
                .then_some((m, p))
            })
            .collect();
        games.sort_unstable_by_key(|(m, _)| {
            std::cmp::Reverse((m.game_creation, m.game_id, m.archived_at))
        });
        let mut seen = std::collections::HashSet::new();
        games.retain(|(m, _)| seen.insert(m.game_id));
        games.truncate(20);
        games
    }
    pub(super) fn hero_form(&self, ui: &mut Ui, hero: i64) {
        let regular = self.form_games(hero, false);
        let custom = self.form_games(hero, true);
        if regular.is_empty() && custom.is_empty() {
            ui.text("暂无该英雄的近期战绩").muted();
            return;
        }
        let mut open = ui.local("hero-form", || None::<(String, String, i64, i64)>);
        let t = ui.theme();
        for (label, games) in [("海克斯大乱斗", regular), ("自定义海克斯", custom)] {
            if games.is_empty() {
                continue;
            }
            ui.card().w_fill().p(12).gap(8).children(|ui| {
                ui.text(format!("我的表现 · {label}"))
                    .text_size(16)
                    .font_semibold();
                for (i, group) in games.chunks(10).enumerate() {
                    let (m, p) = group[0];
                    let wins = group.iter().filter(|(_, p)| p.win).count();
                    let title = if i == 0 { "最近" } else { "此前" };
                    let date = |g: &MatchRecord| {
                        chrono::DateTime::from_timestamp_millis(g.game_creation)
                            .map(|v| v.with_timezone(&chrono::Local).format("%m/%d").to_string())
                            .unwrap_or_default()
                    };
                    let key = (self.account.clone(), m.platform_id.clone(), hero, m.game_id);
                    let active = open.as_ref() == Some(&key);
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.text(format!("{title} {} 局", group.len()))
                            .font_semibold()
                            .w(78);
                        ui.text(format!("{}胜 {}负", wins, group.len() - wins))
                            .text_color(t.accent);
                        ui.spacer();
                        ui.text(format!("{} – {}", date(group.last().unwrap().0), date(m)))
                            .muted()
                            .text_size(12);
                    });
                    let (kda, dpm) = metrics(group);
                    ui.row().w_fill().items_center().gap(12).children(|ui| {
                        ui.text(format!("KDA  {kda:.2}")).w(94);
                        ui.text(format!("每分伤害  {dpm:.0}"));
                        ui.spacer();
                        if ui
                            .button(if active {
                                "收起"
                            } else if i == 0 {
                                "回看最近一局"
                            } else {
                                "回看第 11 局"
                            })
                            .clicked()
                        {
                            open = (!active).then_some(key);
                        }
                    });
                    if active {
                        ui.text(format!(
                            "{}  {}  {:02}:{:02}    {} / {} / {}    伤害 {}",
                            date(m),
                            if p.win { "胜" } else { "负" },
                            m.game_duration / 60,
                            m.game_duration % 60,
                            p.kills,
                            p.deaths,
                            p.assists,
                            p.total_damage_dealt_to_champions
                        ))
                        .font_semibold();
                        for (kind, ids) in [("item", &p.items), ("augment", &p.augments)] {
                            let ids: Vec<_> = ids.iter().copied().filter(|id| *id > 0).collect();
                            if !ids.is_empty() {
                                metaui::name(ui, &self.names(kind, &ids));
                            }
                        }
                    }
                }
            });
        }
        ui.local_mut("hero-form", || None, |v| *v = open);
    }
}
fn metrics(group: &[Game<'_>]) -> (f64, f64) {
    let (mut ka, mut deaths, mut damage, mut seconds) = (0., 0_f64, 0., 0.);
    for (m, p) in group {
        ka += p.kills as f64 + p.assists as f64;
        deaths += p.deaths as f64;
        damage += p.total_damage_dealt_to_champions as f64;
        seconds += m.game_duration as f64;
    }
    (ka / deaths.max(1.), damage * 60. / seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Result<Dashboard> {
        let mut a = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        a.page = 0;
        a.meta.patch_version = "16.24".into();
        for (index, h) in a.meta.champions.iter_mut().enumerate() {
            h.games = 12500 + index as u64 * 115;
            h.pick_rate = 3.8 + index as f64 / 10.;
        }
        a.meta
            .bands
            .insert("casual".into(), a.meta.champions.clone());
        a.cache = Some(("HN1".into(), 2_000_000_000_000));
        a.account = "fixture-owner".into();
        a.db.save_session_cache(&core_model::SessionCache {
            puuid: a.account.clone(),
            platform_id: "HN1".into(),
            expires_at: 2_000_000_000_000,
            ..Default::default()
        })?;
        a.automation.history = true;
        a.automation.archive = true;
        let hero = a.band_rows()[1].id;
        a.games = (1..=21)
            .map(|id| MatchRecord {
                platform_id: "HN1".into(),
                game_id: id,
                game_creation: 1770000000000 + id * 86400000,
                game_duration: 1200,
                archived_at: 1773000000000,
                queue_id: 2400,
                source: "sgp".into(),
                winning_team_id: if id % 3 == 0 { 200 } else { 100 },
                participants: vec![ParticipantRecord {
                    game_id: id,
                    platform_id: "HN1".into(),
                    puuid: a.account.clone(),
                    team_id: 100,
                    win: id % 3 != 0,
                    champion_id: hero,
                    kills: id,
                    deaths: 4,
                    assists: 8,
                    total_damage_dealt_to_champions: id * 1000,
                    ..Default::default()
                }],
                ..Default::default()
            })
            .collect();
        Ok(a)
    }
    #[test]
    fn hero_windows() -> Result<()> {
        let mut a = fixture()?;
        let id = a.band_rows()[1].id;
        a.games.push(a.games[20].clone());
        let g = a.form_games(id, false);
        assert_eq!(
            (g.len(), g[0].0.game_id, g[10].0.game_id, g[19].0.game_id),
            (20, 21, 11, 2)
        );
        assert_eq!(metrics(&g[..10]), (6.125, 825.));
        assert_eq!(metrics(&g[10..]), (3.625, 325.));
        a.games.truncate(8);
        a.games[6].queue_id = 2410;
        a.games[7].queue_id = 2450;
        a.games[0].queue_id = 3240;
        assert_eq!(a.form_games(id, true).len(), 1);
        assert_eq!(a.form_games(id, false).len(), 7);
        a.games[0].queue_id = 450;
        a.games[1].participants[0].puuid = "other".into();
        a.games[2].winning_team_id = 0;
        a.games[3].source = "demo".into();
        a.games[4].participants[0].champion_id = 999;
        a.games[5].platform_id = "HN2".into();
        assert_eq!(a.form_games(id, false).len(), 2);
        a.cache.as_mut().unwrap().0 = "HN3".into();
        assert!(a.form_games(id, false).is_empty());
        a.cache.as_mut().unwrap().0 = "HN1".into();
        let mut session = core_model::SessionCache {
            puuid: "other-owner".into(),
            platform_id: "HN1".into(),
            expires_at: 2_000_000_000_000,
            ..Default::default()
        };
        a.db.save_session_cache(&session)?;
        assert!(a.form_games(id, false).is_empty());
        session.puuid = a.account.clone();
        a.db.save_session_cache(&session)?;
        assert_eq!(a.form_games(id, false).len(), 2);
        a.account = "switched".into();
        assert!(a.form_games(id, false).is_empty());
        Ok(())
    }
    #[test]
    fn hero_actions() -> Result<()> {
        for (w, h, dark) in [(1080, 640, true), (1500, 920, false)] {
            let mut a = fixture()?;
            a.mode = if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            let mut ctx = cpui::Context::new(palette(dark));
            ctx.set_themes(palette(false), palette(true));
            ctx.set_appearance(a.mode);
            let mut buf = cpui::Offscreen::new(w as f32, h as f32, 1.)?;
            let name = a.names("champion", &[a.band_rows()[1].id]);
            for (stage, target) in [
                ("list", name.as_str()),
                ("overview", "我的战绩"),
                ("form", "回看最近一局"),
                ("open", "收起"),
                ("trial", "试算大法师"),
            ] {
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut a);
                }
                if let Some(dir) = std::env::var_os("HERO_OUT") {
                    std::fs::write(
                        std::path::PathBuf::from(dir).join(format!("{w}-{stage}.rgb")),
                        buf.snapshot()
                            .pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                            .collect::<Vec<_>>(),
                    )?;
                }
                let tree = ctx.accessibility();
                let r = tree
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        (n.label().or(n.value()) == Some(target))
                            .then(|| n.bounds())
                            .flatten()
                    })
                    .expect(target);
                assert!(r.x1 <= w as f64 && r.y1 <= h as f64, "{target} {r:?}");
                ctx.input.pointer =
                    Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut a);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut a);
                ctx.input.down = false;
                ctx.input.released = true;
                ctx.frame(&mut buf, &mut a);
            }
            assert_eq!((a.page, a.hero), (3, 1));
            assert!(a.live.is_none());
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut a);
            }
            assert!(
                ctx.accessibility()
                    .nodes
                    .iter()
                    .any(|(_, n)| { n.label().or(n.value()).is_some_and(|s| s == name) })
            );
        }
        Ok(())
    }
}
