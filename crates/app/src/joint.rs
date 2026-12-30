use super::*;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(crate) struct Count {
    pub games: u64,
    pub wins: u64,
}
impl Count {
    fn add(&mut self, win: bool) {
        self.games += 1;
        self.wins += u64::from(win);
    }
    fn rate(self) -> f64 {
        100. * self.wins as f64 / self.games as f64
    }
    // Lower endpoint of the 95% Wilson interval must exceed 50%.
    pub fn strong(self) -> bool {
        self.games >= 20
            && self.wins as f64 > self.games as f64 / 2. + 0.98 * (self.games as f64).sqrt()
    }
    pub fn label(self) -> String {
        format!(
            "{:.1}%·{}场{}",
            self.rate(),
            self.games,
            if self.games < 20 { "·样本少" } else { "" }
        )
    }
}
#[derive(Default)]
pub(crate) struct Stats {
    records: Vec<Settlement>,
    pub band: usize,
    pub items: BTreeMap<i64, String>,
    pub gear: BTreeMap<(i64, i64), Count>,
    pub cards: BTreeMap<(i64, i64), Count>,
    pub public: BTreeMap<(i64, i64), (f64, u64, bool)>,
}
fn matching_title(app: &Dashboard, id: i64) -> bool {
    metaui::title(&app.dict, id).is_some_and(|name| metaui::title(&app.meta, id) == Some(name))
}

fn valid_row(r: &Recommendation) -> bool {
    r.group == "海克斯专属出装"
        && !r.ids.is_empty()
        && r.ids.iter().all(|id| *id > 0)
        && r.games > 0
        && (0.0..=100.).contains(&r.win_rate)
}

pub(crate) fn public_row(app: &Dashboard, r: &Recommendation) -> bool {
    let Some(id) = r.augment.filter(|id| *id > 0) else {
        return false;
    };
    crate::metaui::has_augment_stats(&app.meta)
        && app.dict.source == "cdragon"
        && pairs::version(&app.dict.patch_version, &app.meta.patch_version)
        && matching_title(app, id)
        && valid_row(r)
}
#[derive(PartialEq)]
struct Key {
    custom: bool,
    owner: String,
    region: String,
    patch: String,
    hero: i64,
    band: usize,
    stats: i64,
    dict: i64,
    stamp: Option<(u64, i64)>,
    games: Vec<(i64, i64)>,
}
#[derive(Default)]
pub(super) struct Cache(RefCell<Option<(Key, Arc<Stats>)>>, RefCell<Browser>);

struct Settlement {
    time: i64,
    win: bool,
    cards: Vec<i64>,
    items: Vec<i64>,
}

#[derive(Default)]
struct Browser {
    source: std::sync::Weak<Stats>,
    options: Vec<(i64, String)>,
    query: String,
    selected: Option<i64>,
    expanded: bool,
    personal: bool,
}

impl Browser {
    fn bind(&mut self, app: &Dashboard, stats: &Arc<Stats>) {
        if self.source.as_ptr() == Arc::as_ptr(stats) {
            return;
        }
        // Item samples overlap. Rank cards by their most played pairing, never by a sum.
        let mut best = BTreeMap::new();
        for (&(card, _), &(_, games, low)) in &stats.public {
            let score = (!low, games);
            let top = best.entry(card).or_insert(score);
            *top = (*top).max(score);
        }
        let mut ranked: Vec<_> = best.into_iter().collect();
        ranked.sort_by_key(|r| std::cmp::Reverse(r.1));
        *self = Self {
            source: Arc::downgrade(stats),
            options: ranked
                .into_iter()
                .filter_map(|(id, _)| Some((id, metaui::title(&app.dict, id)?.to_owned())))
                .collect(),
            ..Default::default()
        };
    }

    fn matches(&self) -> impl Iterator<Item = &(i64, String)> {
        let query = self.query.trim();
        self.options.iter().filter(move |(id, name)| {
            query.is_empty() || name.contains(query) || id.to_string() == query
        })
    }
}

impl Dashboard {
    fn joint_owner(&self) -> Option<&str> {
        let (region, owner) = self.login.as_ref()?;
        let card = self.connected.as_ref()?;
        (self.sidebar_verified
            && !self.region_pending
            && self.automation.history
            && self.automation.archive
            && owner == &self.account
            && league_bridge::public_identity(owner, &card.name)
            && concrete_platform(&card.region).as_ref() == Some(region)
            && self.owned_cache_region().as_ref() == Some(region))
        .then_some(region)
    }
    pub(crate) fn joint_stats(&self, hero: i64) -> Arc<Stats> {
        self.joint_stats_for(hero, false)
    }
    pub(crate) fn joint_stats_for(&self, hero: i64, custom: bool) -> Arc<Stats> {
        let mut cache = self.joint.0.borrow_mut();
        if hero <= 0
            || !crate::metaui::has_augment_stats(&self.meta)
            || self.dict.source != "cdragon"
            || !pairs::version(&self.dict.patch_version, &self.meta.patch_version)
        {
            *cache = None;
            return Default::default();
        }
        let region = self
            .joint_owner()
            .filter(|_| self.selected.as_ref().is_none_or(|id| id == &self.account))
            .unwrap_or_default();
        let mut loaded = BTreeMap::new();
        if !region.is_empty() {
            for m in &self.games {
                if m.source != "sgp"
                    || !core_model::is_hex_display_queue(m.queue_id)
                    || core_model::is_hex_custom_queue(m.queue_id) != custom
                    || m.game_id <= 0
                    || m.archived_at <= 0
                    || m.game_creation <= 0
                    || m.game_duration <= 0
                    || !pairs::version(&m.game_version, &self.meta.patch_version)
                    || concrete_platform(&m.platform_id).as_deref() != Some(region)
                {
                    continue;
                }
                let mut mine = m.participants.iter().filter(|p| p.puuid == self.account);
                let Some(p) = mine.next() else { continue };
                let row = (mine.next().is_none()
                    && !p.excluded_from_analysis
                    && p.champion_id == hero
                    && core_model::same_platform(&p.platform_id, &m.platform_id)
                    && p.game_id == m.game_id
                    && m.winning_team_id > 0
                    && p.team_id > 0
                    && core_model::participant_result(p, None).counted_win() == Some(p.team_id == m.winning_team_id)
                    && league_bridge::public_identity(&p.puuid, &p.riot_name))
                .then_some((m, p));
                loaded
                    .entry(m.game_id)
                    .and_modify(|old| {
                        if *old != row {
                            *old = None
                        }
                    })
                    .or_insert(row);
            }
        }
        let key = Key {
            custom,
            owner: if region.is_empty() {
                String::new()
            } else {
                self.account.clone()
            },
            region: region.into(),
            hero,
            patch: self.meta.patch_version.clone(),
            band: self.band,
            stats: self.meta.updated_at,
            dict: self.dict.updated_at,
            stamp: self.db.change_stamp().ok(),
            games: loaded
                .values()
                .flatten()
                .map(|(m, _)| (m.game_id, m.archived_at))
                .collect(),
        };
        if let Some((k, v)) = &*cache
            && key.stamp.is_some()
            && k == &key
        {
            return v.clone();
        }
        let mut stats = Stats {
            band: self.band,
            ..Default::default()
        };
        let rows = metaui::equipment_rows(&self.meta, BANDS[self.band], hero);
        let mut titles = BTreeMap::new();
        for r in rows
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|r| r.ids.len() == 1 && valid_row(r))
        {
            let Some(id) = r.augment.filter(|id| *id > 0) else {
                continue;
            };
            if !*titles.entry(id).or_insert_with(|| matching_title(self, id)) {
                continue;
            }
            stats
                .public
                .insert((id, r.ids[0]), (r.win_rate, r.games, r.low_sample));
        }
        for (m, p) in loaded.into_values().flatten() {
            if let Ok(Some(raw)) = self.db.raw(&m.platform_id, m.game_id) {
                stats.observe(m, p, &raw, &self.dict);
            }
        }
        if !region.is_empty()
            && (self.joint_owner() != Some(region) || key.stamp != self.db.change_stamp().ok())
        {
            stats.records.clear();
            stats.cards.clear();
            stats.gear.clear();
            *cache = None;
            return Arc::new(stats);
        }
        // OCR workers intentionally retain augment names only.
        for &(_, item) in stats.public.keys().chain(stats.gear.keys()) {
            stats
                .items
                .entry(item)
                .or_insert_with(|| self.item_name(item));
        }
        stats.records.sort_by_key(|r| std::cmp::Reverse(r.time));
        let stats = Arc::new(stats);
        *cache = Some((key, stats.clone()));
        stats
    }
    pub(super) fn joint_panel(&self, ui: &mut Ui, hero: i64) {
        let stats = self.joint_stats(hero);
        let mut view = self.joint.1.borrow_mut();
        view.bind(self, &stats);
        if view.options.is_empty() {
            ui.text("暂无海克斯配装数据").muted();
            return;
        }
        ui.card().w_fill().p(12).gap(8).children(|ui| {
            ui.heading(format!("海克斯配装 · ARAMKit · {}", BAND_NAMES[stats.band]));
            if ui
                .text_input(&mut view.query)
                .placeholder("搜索海克斯名称或 ID")
                .clearable()
                .w_fill()
                .changed()
            {
                view.selected = None;
                view.expanded = false;
            }
            let Some((first, _)) = view
                .matches()
                .find(|(_, name)| name == view.query.trim())
                .or_else(|| view.matches().next())
            else {
                ui.text("未找到对应配装").muted();
                return;
            };
            let mut card = view.selected.unwrap_or(*first);
            if !view.query.trim().is_empty() {
                for (id, name) in view
                    .matches()
                    .filter(|(id, _)| *id != card)
                    .take(4)
                    .cloned()
                    .collect::<Vec<_>>()
                {
                    if ui.button(name).clicked() {
                        card = id;
                        view.selected = Some(id);
                        view.expanded = false;
                    }
                }
            }
            ui.row().items_center().w_fill().gap(6).children(|ui| {
                self.scoped_icon(self.band, ui, "augment", card, 28, Some(hero));
                ui.text(metaui::title(&self.dict, card).unwrap_or_default())
                    .w_fill()
                    .font_semibold();
                ui.text("胜率").w(68).muted();
                ui.text("场次").w(78).muted();
            });
            let mut rows: Vec<_> = stats
                .public
                .range((card, i64::MIN)..=(card, i64::MAX))
                .collect();
            rows.sort_by_key(|(_, (_, games, low))| (*low, std::cmp::Reverse(*games)));
            let total = rows.len();
            for (&(_, item), &(rate, games, low)) in
                rows.into_iter().take(if view.expanded { total } else { 6 })
            {
                ui.row().items_center().w_fill().gap(6).children(|ui| {
                    self.icon(ui, "item", item, 28);
                    ui.text(&stats.items[&item]).w_fill();
                    if low {
                        ui.text("样本少").w(68).muted();
                    } else {
                        ui.text(format!("{rate:.2}%")).w(68).font_semibold();
                    }
                    ui.text(games_label(games)).w(78).muted();
                });
            }
            if total > 6
                && ui
                    .button(if view.expanded {
                        "收起装备".into()
                    } else {
                        format!("全部装备（{total}）")
                    })
                    .clicked()
            {
                view.expanded = !view.expanded;
            }
        });
    }

    pub(super) fn personal_panel(&self, ui: &mut Ui, hero: i64) {
        let stats = self.joint_stats(hero);
        if stats.records.is_empty() {
            return;
        }
        let mut view = self.joint.1.borrow_mut();
        view.bind(self, &stats);
        ui.card().w_fill().p(12).gap(8).children(|ui| {
            let wins = stats.records.iter().filter(|r| r.win).count();
            let losses = stats.records.len() - wins;
            ui.heading(format!("我的搭配 · {}", self.meta.patch_version));
            ui.row().items_center().gap(8).children(|ui| {
                if wins > 0 {
                    ui.text(format!("{wins}胜"));
                }
                if losses > 0 {
                    ui.text(format!("{losses}负"));
                }
                if ui
                    .button(if view.personal {
                        "收起"
                    } else {
                        "逐局查看"
                    })
                    .clicked()
                {
                    view.personal = !view.personal;
                }
            });
            if view.personal {
                for r in &stats.records {
                    ui.row().items_center().gap(5).children(|ui| {
                        if let Some(t) = chrono::DateTime::from_timestamp_millis(r.time) {
                            ui.text(
                                t.with_timezone(&chrono::Local)
                                    .format("%m/%d %H:%M")
                                    .to_string(),
                            )
                            .muted();
                        }
                        ui.text(if r.win { "胜" } else { "负" }).font_semibold();
                    });
                    for (kind, ids) in [("augment", &r.cards), ("item", &r.items)] {
                        if !ids.is_empty() {
                            ui.row().w_fill().gap(4).items_center().children(|ui| {
                                for &id in ids {
                                    self.scoped_icon(self.band, ui, kind, id, 24, Some(hero));
                                }
                                ui.text(self.names(kind, ids)).text_size(13).w_fill();
                            });
                        }
                    }
                }
            }
        });
    }
}

impl Stats {
    fn observe(
        &mut self,
        m: &MatchRecord,
        p: &core_model::ParticipantRecord,
        raw: &[u8],
        dict: &MetaSnapshot,
    ) -> Option<()> {
        let root: serde_json::Value = serde_json::from_slice(raw).ok()?;
        let g = root
            .get("json")
            .or_else(|| root.get("info"))
            .unwrap_or(&root);
        // Check consistency only. Never derive the owner's result from a teammate.
        let mut sides = BTreeSet::new();
        for row in g["participants"].as_array()? {
            let team = row["teamId"].as_i64()?;
            if team <= 0
                || row["win"]
                    .as_bool()
                    .is_some_and(|win| win != (team == m.winning_team_id))
            {
                return None;
            }
            sides.insert(team);
        }
        if sides.len() < 2 || !sides.contains(&m.winning_team_id) {
            return None;
        }
        if let Some(teams) = g["teams"].as_array() {
            for team in teams {
                if let Some(win) = team["win"].as_bool()
                    && win != (team["teamId"].as_i64()? == m.winning_team_id)
                {
                    return None;
                }
            }
        }
        let mut mine = g["participants"]
            .as_array()?
            .iter()
            .filter(|v| v["puuid"] == p.puuid);
        let v = mine.next()?;
        let details = core_model::history_metrics_from_value(&root, |k| k == core_model::MATCH_RESULT);
        let win = core_model::participant_result(p, Some(&details)).counted_win()?;
        if mine.next().is_some()
            || g["gameId"] != m.game_id
            || g["gameCreation"] != m.game_creation
            || g["queueId"] != m.queue_id
            || g["gameVersion"] != m.game_version
            || v["championId"] != p.champion_id
            || v["teamId"] != p.team_id
            || v["win"].as_bool()? != win
            || core_model::excluded_from_analysis(g, v)
        {
            return None;
        }
        let cards: BTreeSet<_> = (1..=6)
            .filter_map(|i| v[format!("playerAugment{i}")].as_i64())
            .filter(|&id| id > 0 && p.augments.contains(&id) && metaui::title(dict, id).is_some())
            .collect();
        let items: BTreeSet<_> = (0..6)
            .filter_map(|i| v[format!("item{i}")].as_i64())
            .filter(|&id| {
                id > 0
                    && p.items.contains(&id)
                    && dict
                        .assets
                        .iter()
                        .any(|x| x.id == id && x.icon.starts_with("item/"))
            })
            .collect();
        if !cards.is_empty() && (cards.len() > 1 || !items.is_empty()) {
            let mut seen = BTreeSet::new();
            self.records.push(Settlement {
                time: m.game_creation,
                win,
                cards: p
                    .augments
                    .iter()
                    .copied()
                    .filter(|id| cards.contains(id) && seen.insert(*id))
                    .collect(),
                items: p
                    .items
                    .iter()
                    .copied()
                    .take(6)
                    .filter(|id| items.contains(id))
                    .collect(),
            });
        }
        for &a in &cards {
            for &item in &items {
                self.gear.entry((a, item)).or_default().add(win);
            }
            for &b in cards.range(..a) {
                self.cards.entry((b, a)).or_default().add(win)
            }
        }
        Some(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    pub(crate) fn fixture() -> Result<Dashboard> {
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.meta.source = "aramkit".into();
        app.meta.patch_version = "16.24".into();
        app.dict.source = "cdragon".into();
        app.dict.patch_version = "16.24.1".into();
        app.dict.assets = [
            (11, "利刃", "augment"),
            (12, "回响", "augment"),
            (3081, "命运之武器", "augment"),
            (4646, "风暴狂涌", "item"),
        ]
        .into_iter()
        .map(|(id, name, kind)| core_model::Asset {
            id,
            name: name.into(),
            icon: format!("{kind}/{id}"),
            rarity: None,
            description: String::new(),
            summary: String::new(),
            price: None,
        })
        .collect();
        app.meta.assets = app.dict.assets.clone();
        app.account = "fixture-owner".into();
        app.cache = Some(("HN1".into(), 2_000_000_000_000));
        app.db.save_session_cache(&core_model::SessionCache {
            puuid: app.account.clone(),
            platform_id: "HN1".into(),
            expires_at: 2_000_000_000_000,
            ..Default::default()
        })?;
        app.sidebar_verified = true;
        app.automation.archive = true;
        app.automation.history = true;
        app.login = Some(("HN1".into(), app.account.clone()));
        app.connected = Some(sidebar::Card::new(
            &app.db,
            "HN1".into(),
            "本地样例".into(),
            &app.account,
        ));
        app.meta.equipment.insert(
            1,
            vec![Recommendation {
                group: "海克斯专属出装".into(),
                augment: Some(3081),
                ids: vec![4646],
                games: 21657,
                win_rate: 52.35,
                ..Default::default()
            }],
        );
        Ok(app)
    }
    pub(crate) fn add(app: &mut Dashboard, id: i64, win: Option<bool>) -> Result<()> {
        let mut game = json!({"gameId":id,"gameVersion":"16.24.123","queueId":2400,"gameType":"MATCHED_GAME","gameCreation":1770000000000_i64,"gameDuration":1200,"participants":[
            {"puuid":"fixture-owner","riotIdGameName":"本地样例","championId":1,"teamId":100,"playerAugment1":11,"playerAugment2":12,"playerAugment3":12,"playerAugment4":3081,"item0":4646,"item1":4646},
            {"puuid":"other","teamId":200,"championId":2,"win":win!=Some(true),"playerAugment1":11,"playerAugment2":12,"item0":4646}
        ]});
        if let Some(value) = win {
            game["participants"][0]["win"] = json!(value)
        }
        let raw = serde_json::to_vec(&json!({"json":game}))?;
        let m = league_bridge::parse_sgp_match_json("HN1", &raw)?;
        app.db.upsert_match(&m, Some(&raw))?;
        app.games.push(app.db.get_match_detail("HN1", id)?.unwrap());
        Ok(())
    }
    #[test]
    fn joint_scope() -> Result<()> {
        let mut app = fixture()?;
        add(&mut app, 1, Some(true))?;
        add(&mut app, 2, Some(false))?;
        add(&mut app, 3, None)?;
        app.games.push(app.games[0].clone());
        let stats = app.joint_stats(1);
        let expected = Count { wins: 1, games: 2 };
        assert_eq!(stats.gear[&(11, 4646)], expected);
        assert!(app.joint_stats_for(1, true).gear.is_empty());
        assert_eq!(stats.cards[&(11, 12)], expected);
        assert_eq!(stats.public[&(3081, 4646)], (52.35, 21657, false));
        assert_eq!(stats.gear[&(3081, 4646)], expected);
        app.band = 3;
        let high = app.joint_stats(1);
        assert!(high.public.is_empty());
        assert_eq!(high.gear, stats.gear);
        assert_eq!(high.cards, stats.cards);
        app.band = 0;
        assert!(app.joint_stats(2).cards.is_empty());
        for change in [
            (|a: &mut Dashboard| a.automation.history = false) as fn(&mut Dashboard),
            |a| a.automation.archive = false,
            |a| a.sidebar_verified = false,
            |a| a.region_pending = true,
            |a| a.account = "other".into(),
            |a| a.login = None,
            |a| a.cache = None,
            |a| a.connected.as_mut().unwrap().region = "HN2".into(),
            |a| a.dict.patch_version = "16.240".into(),
            |a| a.games[0].queue_id = 450,
            |a| a.games[0].game_version = "16.23".into(),
            |a| a.games[0].participants[0].riot_name.clear(),
            |a| a.games[0].participants[0].excluded_from_analysis = true,
            |a| a.games[0].source = "temporary".into(),
        ] {
            let mut app = fixture()?;
            add(&mut app, 1, Some(true))?;
            assert!(!app.joint_stats(1).cards.is_empty());
            change(&mut app);
            assert!(app.joint_stats(1).cards.is_empty());
        }
        Ok(())
    }

    #[test]
    fn joint_archive_replacement() -> Result<()> {
        let mut app = fixture()?;
        add(&mut app, 1, Some(true))?;
        let m = &app.games[0];
        let raw = app.db.raw("HN1", 1)?.unwrap();
        let mut game: serde_json::Value = serde_json::from_slice(&raw)?;
        assert_eq!(app.joint_stats(1).cards[&(11, 12)].games, 1);
        game["json"]["participants"][1]["win"] = json!(true);
        app.db.upsert_match(m, Some(&serde_json::to_vec(&game)?))?;
        assert!(app.joint_stats(1).cards.is_empty());
        app.db.upsert_match(m, Some(&raw))?;
        assert_eq!(app.joint_stats(1).cards[&(11, 12)].games, 1);
        app.db.upsert_match(m, Some(b"{}"))?;
        assert!(app.joint_stats(1).gear.is_empty());
        Ok(())
    }
    #[test]
    fn joint_ranked_shop() -> Result<()> {
        // The highest rate ranks
        // third by games. All three rows must remain accessible.
        let mut app = fixture()?;
        let r = app.meta.equipment[&1][0].clone();
        app.meta.equipment.insert(
            145,
            [
                (4645, 41888, 89263),
                (4646, 28459, 60500),
                (3153, 11129, 21325),
                (99, 1, 1),
            ]
            .into_iter()
            .map(|(item, wins, games)| Recommendation {
                ids: vec![item],
                games,
                win_rate: 100. * wins as f64 / games as f64,
                ..r.clone()
            })
            .collect(),
        );
        let stats = app.joint_stats(145);
        let lines = stats.shop_lines(&app.dict, &[3081], &[]);
        assert_eq!(lines.len(), 4);
        assert!(lines.iter().all(|line| line.starts_with("ARAMKit·全分段")));
        assert!(lines[0].contains("52.19%·21325场"), "{lines:?}");
        assert!(lines.last().unwrap().contains("1场·样本少"));
        assert_eq!(stats.shop_lines(&app.dict, &[3081], &[3153]).len(), 3);
        app.band = 3;
        assert!(app.joint_stats(145).public.is_empty());
        app.meta
            .kit
            .bands
            .entry("high".into())
            .or_default()
            .entry(145)
            .or_default()
            .special_items = Some(vec![core_model::KitItem {
            augment: 3081,
            item: 3153,
            games: 17,
            win_rate: 58.82,
        }]);
        app.meta.updated_at += 1;
        let lines = app.joint_stats(145).shop_lines(&app.dict, &[3081], &[]);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("ARAMKit·高分段") && lines[0].contains("17场·样本少"));
        app.band = 0;
        assert_eq!(app.joint_stats(145).public.len(), 4);
        Ok(())
    }
    #[test]
    fn joint_public_provenance() -> Result<()> {
        let mut app = fixture()?;
        let r = app.meta.equipment[&1][0].clone();
        assert!(public_row(&app, &r));
        assert!(public_row(
            &app,
            &Recommendation {
                augment: Some(11),
                ids: vec![4646, 3031],
                ..r.clone()
            }
        ));
        for bad in [
            Recommendation {
                augment: Some(900004),
                ..r.clone()
            },
            Recommendation {
                group: "热门装备".into(),
                ..r.clone()
            },
            Recommendation {
                games: 0,
                ..r.clone()
            },
            Recommendation {
                win_rate: f64::NAN,
                ..r.clone()
            },
            Recommendation {
                ids: vec![],
                ..r.clone()
            },
        ] {
            assert!(!public_row(&app, &bad));
        }
        app.meta.source = "sample".into();
        assert!(!public_row(&app, &r));
        assert!(app.joint_stats(1).public.is_empty());
        app.meta.source = "aramkit".into();
        app.dict.patch_version = "16.23".into();
        assert!(!public_row(&app, &r));
        app.dict.patch_version = "16.24".into();
        app.meta.assets.clear();
        assert!(!public_row(&app, &r));
        Ok(())
    }
    #[test]
    fn joint_detail_bands_and_complete_rank() -> Result<()> {
        struct Detail(Dashboard, f32);
        impl cpui::App for Detail {
            fn ui(&mut self, ui: &mut Ui) {
                ui.column().fill().children(|ui| self.0.heroes(ui, self.1));
            }
        }
        let mut app = fixture()?;
        app.hero_detail = true;
        app.hero = 0;
        app.selected = Some("other".into());
        add(&mut app, 1, Some(true))?;
        let mut h = app.meta.champions[0].clone();
        h.id = 1;
        h.games = 10000;
        h.win_rate = 51.23;
        h.augments = vec![
            AugmentMeta {
                id: 11,
                games: 100,
                win_rate: 57.12,
                low_sample: false,
            },
            AugmentMeta {
                id: 12,
                games: 1,
                win_rate: 100.,
                low_sample: true,
            },
        ];
        app.meta.champions = vec![h.clone()];
        h.win_rate = 62.34;
        h.augments[0].win_rate = 61.11;
        app.meta.bands.insert("high".into(), vec![h]);
        let r = app.meta.equipment[&1][0].clone();
        app.meta.equipment.insert(
            1,
            (1..=4)
                .map(|id| Recommendation {
                    ids: vec![id],
                    games: 100,
                    win_rate: 90. - id as f64,
                    ..r.clone()
                })
                .collect(),
        );

        let mut detail = Detail(app, 480.);
        for width in [480., 1100.] {
            let mut ctx = cpui::Context::new(palette(false));
            let mut buf = cpui::Offscreen::new(width, 3400., 1.)?;
            detail.1 = width;
            for (band, hero, card) in [
                (0, "51.23%", "57.12%"),
                (
                    BANDS.iter().position(|b| *b == "high").unwrap(),
                    "62.34%",
                    "61.11%",
                ),
            ] {
                detail.0.hero_detail = true;
                detail.0.band = band;
                for _ in 0..4 {
                    ctx.frame(&mut buf, &mut detail);
                }
                let text = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(
                    text.contains(hero) && text.contains(card) && text.contains("100.00%"),
                    "{text}"
                );
                assert!(
                    !text.contains("海克斯配装")
                        && !text.contains("本人本地结算")
                        && !text.contains("我的表现"),
                    "{text}"
                );
                detail.0.comparison.section = 1;
                for _ in 0..4 {
                    ctx.frame(&mut buf, &mut detail);
                }
                let builds = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>()
                    .join("\n");
                assert_eq!(builds.contains("胜率 87.00%"), band == 0, "{builds}");
                detail.0.comparison.section = 2;
                for _ in 0..4 {
                    ctx.frame(&mut buf, &mut detail);
                }
                let combinations = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>()
                    .join("\n");
                assert_eq!(combinations.contains("86.00%"), band == 0, "{combinations}");
                assert!(!combinations.contains("我的搭配"));
                if let Some(dir) = std::env::var_os("JOINT_PREVIEW") {
                    std::fs::write(
                        std::path::Path::new(&dir).join(format!("detail-{width}-{band}.txt")),
                        text,
                    )?;
                }
            }
        }
        Ok(())
    }
    struct Panels(Dashboard, i64);
    impl cpui::App for Panels {
        fn ui(&mut self, ui: &mut Ui) {
            ui.column().w_fill().p(12).gap(8).children(|ui| {
                if self.1 == 1 {
                    self.0.personal_panel(ui, 1);
                } else {
                    self.0.joint_panel(ui, self.1);
                    let h = self.0.band_rows().iter().find(|h| h.id == self.1).unwrap();
                    self.0.comparison.combos(&self.0, ui, h);
                }
            });
        }
    }

    fn capture(panel: &mut Panels, name: &str) -> Result<String> {
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(640., 960., 1.)?;
        for _ in 0..4 {
            ctx.frame(&mut buf, panel);
        }
        let text = ctx
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(dir) = std::env::var_os("JOINT_PREVIEW") {
            let dir = std::path::Path::new(&dir);
            std::fs::write(dir.join(format!("{name}.txt")), &text)?;
            let mut ppm = b"P6\n640 960\n255\n".to_vec();
            ppm.extend(
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
            );
            std::fs::write(dir.join(format!("{name}.ppm")), ppm)?;
        }
        Ok(text)
    }

    #[test]
    fn personal_small_sample() -> Result<()> {
        let mut app = fixture()?;
        for id in 1..=2 {
            add(&mut app, id, Some(true))?;
        }
        app.games.push(app.games[0].clone());
        let mut panel = Panels(app, 1);
        let text = capture(&mut panel, "personal")?;
        assert!(text.contains("2胜") && text.contains("逐局查看"), "{text}");
        assert!(!text.contains('%') && !text.contains("样本少"));
        panel.0.joint.1.borrow_mut().personal = true;
        assert_eq!(
            capture(&mut panel, "expanded")?
                .lines()
                .filter(|s| *s == "胜")
                .count(),
            2
        );
        panel.0.selected = Some("other".into());
        assert!(!capture(&mut panel, "other")?.contains("我的搭配"));
        Ok(())
    }

    #[test]
    #[ignore = "requires PAIR_REPLAY pointing to a disposable 16.24 kit database"]
    fn yasuo_replay() -> Result<()> {
        let mut app = fixture()?;
        let db = Storage::open(std::env::var("PAIR_REPLAY")?)?;
        app.meta = db.load_latest_meta_snapshot("aramkit")?.unwrap();
        app.dict.assets = app.meta.assets.clone();
        let mut panel = Panels(app, 157);
        for band in [0, 3] {
            panel.0.band = band;
            let text = capture(&mut panel, &format!("yasuo-{band}"))?;
            assert!(
                text.contains(BAND_NAMES[band]) && text.contains("双卡组合"),
                "{text}"
            );
            assert!(!text.contains("下一组") && !text.contains("上一组"));
            let stats = panel.0.joint_stats(157);
            let (&(card, item), &(_, games, _)) = stats
                .public
                .iter()
                .filter(|(_, (_, _, low))| !low)
                .max_by_key(|(_, (_, games, _))| games)
                .unwrap();
            assert!(
                text.contains(&games_label(games)) && text.contains(&stats.items[&item]),
                "{text}"
            );
            let mut view = panel.0.joint.1.borrow_mut();
            assert!(view.query.is_empty());
            let next = view
                .options
                .iter()
                .find(|(id, _)| *id != card)
                .unwrap()
                .clone();
            println!(
                "band={band} cards={} rows={} top={card}/{item} games={games}",
                view.options.len(),
                stats.public.len()
            );
            view.query = next.0.to_string();
            drop(view);
            let filtered = capture(&mut panel, &format!("filtered-{band}"))?;
            assert!(filtered.contains(&next.1), "{filtered}");
            assert!(Arc::ptr_eq(&stats, &panel.0.joint_stats(157)));
            let best = stats
                .public
                .range((next.0, i64::MIN)..=(next.0, i64::MAX))
                .max_by_key(|(_, (_, n, low))| (!*low, *n))
                .unwrap();
            assert!(filtered.contains(&games_label(best.1.1)), "{filtered}");
        }
        Ok(())
    }

    #[test]
    fn joint_preview() -> Result<()> {
        struct Preview(Dashboard);
        impl cpui::App for Preview {
            fn ui(&mut self, ui: &mut Ui) {
                ui.column().w_fill().p(16).gap(8).children(|ui| {
                    ui.heading("英雄详情 · 脱敏测试");
                    self.0.joint_panel(ui, 1);
                    let stats = self.0.joint_stats(1);
                    ui.heading("商店 · 热门装备");
                    for line in stats.shop_lines(&self.0.dict, &[11, 3081], &[]) {
                        ui.text(line);
                    }
                    ui.heading("候选 · 回响");
                    for line in stats.pair_lines(&self.0.dict, &[11], 12) {
                        ui.text(line);
                    }
                });
            }
        }
        let mut app = fixture()?;
        for id in 1..=20 {
            add(&mut app, id, Some(id <= 16))?;
        }
        let stats = app.joint_stats(1);
        assert!(stats.cards[&(11, 12)].strong());
        assert!(!Count { games: 2, wins: 2 }.strong());
        assert!(stats.shop_lines(&app.dict, &[11], &[4646]).is_empty());
        assert!(stats.pair_lines(&app.dict, &[], 12).is_empty());
        let mut panel = Preview(app);
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(640., 560., 1.)?;
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut panel);
        }
        let text = ctx
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join("\n");
        for part in [
            "海克斯配装 · ARAMKit",
            "52.35%",
            "2.2万场",
            "本地·与利刃",
            "80.0%·20场",
            "ARAMKit",
            "52.35%·21657场",
            "本地高胜",
        ] {
            assert!(text.contains(part), "{text}");
        }
        panel.0.selected = Some("other".into());
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut panel);
        }
        let other = ctx
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            other.contains("海克斯配装 · ARAMKit")
                && !other.contains("本地")
                && !other.contains("20场")
        );
        panel.0.selected = None;
        panel.0.meta.source = "sample".into();
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut panel);
        }
        assert!(
            !ctx.accessibility()
                .nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()))
                .any(|s| s.contains("ARAMKit") || s.contains("21657场"))
        );
        panel.0.meta.source = "aramkit".into();
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut panel);
        }
        if let Some(dir) = std::env::var_os("JOINT_PREVIEW") {
            let dir = std::path::Path::new(&dir);
            std::fs::write(dir.join("preview.txt"), text)?;
            std::fs::write(
                dir.join("preview.rgb"),
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                    .collect::<Vec<_>>(),
            )?;
        }
        Ok(())
    }
}
