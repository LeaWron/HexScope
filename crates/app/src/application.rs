mod diag;
mod sidebar;
mod skin;
use skin::palette;
#[cfg(any(windows, test))]
mod tray;
#[cfg(windows)]
mod window_icon;
use core_model::canonical_platform_key as platform_code;

fn concrete_platform(raw: &str) -> Option<String> {
    let code = platform_code(raw);
    (core_model::same_platform(raw, raw)
        && !matches!(code.as_str(), "UNKNOWN" | "0" | "NULL" | "NONE" | "UNDEFINED"))
        .then_some(code)
}

#[test]
fn platform_aliases_respect_operator() {
    assert_eq!(concrete_platform("NA"), Some("NA1".into()));
    let cn = concrete_platform("TENCENT_PBE").unwrap();
    for riot in ["PBE", "PBE1"] {
        assert_ne!(cn, concrete_platform(riot).unwrap());
    }
    assert!(concrete_platform("CN_UNKNOWN").is_none());
}
fn region_label(raw: &str) -> &str {
    match platform_code(raw).as_str() {
        "NJ100" => "联盟一区",
        "GZ100" => "联盟二区",
        "CQ100" => "联盟三区",
        "TJ100" => "联盟四区",
        "TJ101" => "联盟五区",
        "HN1" => "艾欧尼亚",
        "HN10" => "黑色玫瑰",
        "HN2" => "祖安",
        "BGP1" => "男爵领域",
        "BGP2" => "峡谷之巅",
        _ => raw,
    }
}

#[test]
fn region_labels() {
    for (id, label) in [
        ("nj100", "联盟一区"),
        ("Tencent_Gz100", "联盟二区"),
        ("CN-CQ100", "联盟三区"),
        ("tj100", "联盟四区"),
        ("TJ101", "联盟五区"),
        ("cn_hn1", "艾欧尼亚"),
        ("HN10", "黑色玫瑰"),
        ("HN2", "祖安"),
        ("bgp1", "男爵领域"),
        ("TENCENT-BGP2", "峡谷之巅"),
    ] {
        assert_eq!(region_label(id), label);
    }
    for raw in [
        "",
        "联盟二区",
        " CN_unknown ",
        "OTHER_GZ100",
        "DEMO",
        "GZ1001",
    ] {
        assert_eq!(region_label(raw), raw);
    }
}

mod archmage;
mod bench;
mod draft_assist;
mod hero_form;
mod local_profile;
mod release;
mod selection_tips;
mod settings;
mod update_ui;
use analysis::TeamUpGraph;
use core_model::*;
use cpui::{App, Options, Ui};
use league_bridge::{AutomationConfig, BridgeWorker, Command};
use overlay_ocr::Overlay;
use storage::{Result, Storage};
#[cfg(test)]
fn seed(db: &mut Storage) -> Result<()> {
    let empty = db.db_stats()?.0 == 0;
    for game_id in 1..=8 {
        if !empty
            && !db.get_match_detail("DEMO", game_id)?.is_some_and(|m| {
                m.game_version == "演示"
                    && m.participants
                        .iter()
                        .any(|p| p.augments.iter().any(|id| (9001..=9004).contains(id)))
            })
        {
            continue;
        }
        let mut m = MatchRecord {
            game_id,
            platform_id: "DEMO".into(),
            source: "import".into(),
            game_version: "演示".into(),
            queue_id: 2400,
            game_creation: 1770000000000 + game_id * 1800000,
            game_duration: 1020 + game_id * 67,
            winning_team_id: 100 * (1 + game_id % 2),
            ..Default::default()
        };
        for (i, h) in meta_data::sample()
            .champions
            .into_iter()
            .cycle()
            .skip((8 - game_id) as usize)
            .take(10)
            .enumerate()
        {
            let i = i as i64;
            let team_id = if i < 5 { 100 } else { 200 };
            let key = if game_id < 3 && i >= 3 {
                if i < 5 {
                    i + 2
                } else if i < 7 {
                    i - 2
                } else {
                    i + game_id * 10
                }
            } else {
                i
            };
            let x = 1000 + ((i * 739 + game_id * 327) % 1900);
            m.participants.push(ParticipantRecord {
                platform_id: m.platform_id.clone(),
                game_id,
                team_id,
                win: team_id == m.winning_team_id,
                puuid: key.to_string(),
                riot_tag: "CN1".into(),
                total_time_spent_dead: (x % 9 + 3) * 16,
                largest_multi_kill: (x % 17).min(if i == 0 { 5 } else { 2 + i % 3 }),
                riot_name: format!("峡谷旅人{key:02}"),
                champion_id: h.id,
                champion_level: 18,
                gold_earned: x * 7,
                time_ccing_others: x % 40,
                kills: x % 17,
                deaths: x % 9 + 3,
                assists: x % 23 + 8,
                items: h.build,
                augments: h.combos[0].ids.clone(),
                spells: vec![4, meta_data::SPELLS[1 + i as usize % 7].0],
                physical_damage_dealt_to_champions: x * 6,
                magic_damage_dealt_to_champions: x * 9,
                true_damage_dealt_to_champions: x,
                total_damage_dealt_to_champions: x * 16,
                physical_damage_taken: x * 7,
                magic_damage_taken: x * 5,
                true_damage_taken: x,
                total_damage_taken: x * 13,
                damage_self_mitigated: x * 8,
                total_heal: x * 3,
                total_heals_on_teammates: x,
                total_damage_shielded_on_teammates: x * 2,
                total_units_healed: 4,
                solo_kills: x % 4,
                double_kills: x % 3,
                triple_kills: x % 2,
                quadra_kills: i % 2,
                penta_kills: (i == 0 && x % 17 >= 5) as i64,
                largest_critical_strike: x / 2,
                snowballs_hit: x % 19,
                turret_kills: i % 3,
                kills_near_enemy_turret: x % 4,
                kills_under_own_turret: x % 2,
                spell1_casts: x / 20,
                spell2_casts: x / 27,
                spell3_casts: x / 31,
                spell4_casts: x / 150,
                effective_heal_and_shielding: (x * 3) as f64,
                ..Default::default()
            })
        }
        db.upsert_match(&m, None)?
    }
    Ok(())
}
mod icons;
use cpui::Appearance;
const MODES: [(Appearance, &str); 3] = [
    (Appearance::System, "跟随系统"),
    (Appearance::Dark, "深色"),
    (Appearance::Light, "浅色"),
];
mod client {
    include!("client.rs");
    impl Settings {
        pub(super) fn pending(&self) -> bool {
            #[cfg(windows)]
            if self.picker.is_some() {
                return true;
            }
            self.manual && !self.draft.is_empty()
        }
    }
}
mod choice_assist;
mod choice_vision;
mod joint;
mod metaui;
mod network;
mod pairs;
mod sync;
const BAND_NAMES: [&str; 4] = ["全分段", "娱乐段", "中分段", "高分段"];
fn available_band(meta: &MetaSnapshot, selected: usize) -> usize {
    if !stats_rows(meta, selected).is_empty() {
        selected
    } else if meta.champions.is_empty() && !stats_rows(meta, 3).is_empty() {
        3
    } else {
        0
    }
}

fn stats_rows(meta: &MetaSnapshot, band: usize) -> &[ChampionMeta] {
    if band == 0 {
        &meta.champions
    } else {
        meta.bands
            .get(BANDS[band])
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}
const BANDS: [&str; 4] = ["", "casual", "mid", "high"];
fn games_label(n: u64) -> String {
    if n >= 10000 {
        format!("{:.1}万场", n as f64 / 10000.)
    } else {
        format!("{n}场")
    }
}
#[derive(Clone, Copy, Default)]
struct AugmentPager {
    filter: Option<(i64, usize, usize, usize)>,
    page: usize,
    size_index: usize,
}
#[cfg(test)]
impl AugmentPager {
    fn update(&mut self, hero: i64, band: usize, rarity: usize, size: usize) {
        let key = Some((hero, band, rarity, size));
        if self.filter != key {
            self.filter = key;
            self.page = 0;
            self.size_index = size;
        }
    }
}
mod automation;
type TrackCache = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<(String,i64,String),core_model::AugmentTrack>>>;
fn load_tracks(db:&Storage, games:&[MatchRecord])->Result<TrackCache> {
    let keys: Vec<_> = games.iter().map(|m|(m.platform_id.clone(),m.game_id)).collect();
    let cache = TrackCache::default();
    for t in db.list_augment_tracks_for_matches(&keys)? {
        cache.lock().unwrap().insert((t.platform_id.clone(),t.game_id,t.puuid.clone()),t);
    }
    Ok(cache)
}
struct Dashboard {
    augment_tracks: TrackCache,
    joint: joint::Cache,
    tips: selection_tips::Tips,
    settings_nav: settings::Navigation,
    release: release::Info,
    pinned: Option<i64>,
    save_error: Option<String>,
    #[cfg(test)]
    idle_scans: usize,
    idle_latest: Option<(String, String, Option<usize>)>,
    review_key: Option<(String, i64)>,
    roster_names: bool,
    live_focus: Option<(String, String, i64, String)>,
    from_live: bool,
    details: std::cell::RefCell<Option<(String, i64, Details)>>,
    live_details: std::cell::RefCell<matches::LiveDetails>,
    timeline: std::cell::RefCell<matches::MatchTimeline>,
    all_metrics: std::cell::Cell<bool>,
    pool_query: String,
    live: Option<MatchRecord>,
    live_frame: u64,
    recent: Option<matches::RecentMatch>,
    worker: Option<BridgeWorker>,
    automation: AutomationConfig,
    connected: Option<sidebar::Card>,
    region_pending: bool,
    sidebar_verified: bool,
    login: Option<(String, String)>,
    cache: Option<(String, i64)>,
    bench: Vec<i64>,
    statistics_failed: bool,
    draft_sync_game: Option<i64>,
    sync_rx: Option<std::sync::mpsc::Receiver<sync::Event>>,
    #[cfg(any(windows, test))]
    tray: tray::State,
    auto_open_live_tab: bool,
    #[cfg(any(windows, test))]
    live_tab_seen: Option<i64>,
    client: client::Settings,
    network: network::Settings,
    sync_status: String,
    icons: icons::IconStore,
    visual: metaui::Preferences,
    visual_error: Option<String>,
    mode: Appearance,
    db: Storage,
    players: matches::PlayerTabs,
    search_history: matches::SearchHistory,
    previous_player: Option<(usize, String)>,
    filter: String,
    chart: Option<Comparison>,
    profile: Option<PlayerProfile>,
    status: String,
    selected: Option<String>,
    origin: Option<usize>,
    detail_band: std::cell::Cell<usize>,
    detail: std::cell::Cell<Option<(&'static str, i64, Option<i64>)>>,
    tab: usize,
    replay: replay::Panel,
    account: String,
    draft: draft_assist::Assist,
    assist: choice_assist::Assist,
    comparison: metaui::Comparison,
    paging: AugmentPager,
    mage: archmage::Calculator,
    queries: [String; 2],
    page: usize,
    index: usize,
    hero: usize,
    hero_detail: bool,
    band: usize,
    rarity: usize,
    min: usize,
    games: Vec<MatchRecord>,
    meta: MetaSnapshot,
    dict: MetaSnapshot,
    path: String,
    bytes: i64,
    archive_groups: std::collections::BTreeMap<String, usize>,
    cross: Vec<analysis::CrossTeamEncounter>,
}
fn is_sample(g: &MatchRecord) -> bool {
    g.source.eq_ignore_ascii_case("demo")
        || (g.platform_id == "DEMO"
            && g.game_version == "演示"
            && (1..=8).contains(&g.game_id)
            && matches!(g.source.as_str(), "import" | ""))
}

impl Dashboard {
    #[cfg(test)]
    fn demo_fixture() -> Result<Self> {
        let mut app = Self::load(Storage::open(":memory:")?, String::new())?;
        seed(&mut app.db)?;
        for m in app.db.list_matches()? {
            app.games
                .push(app.db.get_match_detail(&m.platform_id, m.game_id)?.unwrap());
        }
        app.analyze();
        Ok(app)
    }

    fn balance_sheet(&self) -> std::collections::BTreeMap<i64, String> {
        let dir = std::path::Path::new(&self.path).parent().unwrap_or_else(|| std::path::Path::new(""));
        meta_data::balance_sheet(dir, &self.meta, &self.dict)
    }

    fn load(db: Storage, path: String) -> Result<Self> {
        let mut snapshots = vec![];
        #[cfg(test)]
        let empty = meta_data::sample();
        #[cfg(not(test))]
        let empty = MetaSnapshot {
            source: "aramkit".into(),
            ..Default::default()
        };
        for fallback in [meta_data::dictionary(), empty] {
            snapshots.push(
                db.load_latest_meta_snapshot(&fallback.source)?
                    .filter(|m| !m.patch_version.is_empty() && m.patch_version != "演示")
                    .unwrap_or(fallback),
            );
        }
        let mut games = vec![];
        for m in db.list_matches()? {
            if let Some(v) = db.get_match_detail(&m.platform_id, m.game_id)? {
                games.push(v)
            }
        }
        games.retain(|g| !is_sample(g));
        let mut meta = snapshots.pop().unwrap();
        if meta.champions.iter().all(|h| h.rank == 0) {
            meta.champions
                .sort_by(|a, b| b.win_rate.total_cmp(&a.win_rate));
        }
        let session = db.load_valid_session_cache(chrono::Utc::now().timestamp_millis())?;
        let mut cfg = AutomationConfig::load(&db)?;
        if matches!(cfg.spell_band, 1 | 2) {
            cfg.spell_band = 0;
        }
        let mut app = Self {
            joint: Default::default(),
            tips: selection_tips::Tips::load(&db)?,
            settings_nav: Default::default(),
            release: {
                let mut info = release::Info::load();
                info.updates.load_preference(&db);
                info
            },
            pinned: None,
            save_error: None,
            #[cfg(test)]
            idle_scans: 0,
            idle_latest: None,
            review_key: None,
            roster_names: false,
            live_focus: None,
            from_live: false,
            timeline: Default::default(),
            details: Default::default(),
            live_details: Default::default(),
            all_metrics: Default::default(),
            pool_query: String::new(),
            live: None,
            live_frame: 0,
            recent: None,
            worker: None,
            automation: cfg.clone(),
            connected: None,
            region_pending: false,
            sidebar_verified: false,
            login: None,
            bench: vec![],
            cache: session
                .as_ref()
                .map(|s| (s.platform_id.clone(), s.expires_at)),
            #[cfg(any(windows, test))]
            tray: tray::State::load(&db),
            auto_open_live_tab: db.setting("auto_open_live_tab")?.as_deref() != Some("0"),
            #[cfg(any(windows, test))]
            live_tab_seen: None,
            client: client::Settings::load(&db),
            network: network::Settings::load(&db),
            statistics_failed: false,
            draft_sync_game: None,
            sync_rx: None,
            sync_status: String::new(),
            icons: Default::default(),
            augment_tracks: load_tracks(&db,&games)?,
            games,
            path,
            meta,
            dict: snapshots.pop().unwrap(),
            bytes: db.db_stats()?.1,
            visual: metaui::Preferences::load(&db)?,
            visual_error: None,
            mode: MODES[cfg.theme.min(2)].0,
            assist: choice_assist::Assist::load(&db),
            search_history: matches::SearchHistory::load(&db),
            db,
            players: Default::default(),
            previous_player: None,
            filter: String::new(),
            chart: None,
            profile: None,
            status: String::new(),
            selected: None,
            origin: None,
            detail_band: Default::default(),
            detail: Default::default(),
            tab: 0,
            replay: Default::default(),
            account: session.map(|s| s.puuid).unwrap_or_default(),
            draft: Default::default(),
            comparison: Default::default(),
            paging: AugmentPager {
                size_index: cfg.size.min(3),
                ..Default::default()
            },
            mage: Default::default(),
            queries: Default::default(),
            page: 2,
            index: 0,
            hero: 0,
            hero_detail: false,
            band: 0,
            rarity: 0,
            min: cfg.threshold.clamp(2, 10),
            archive_groups: Default::default(),
            cross: vec![],
        };
        app.analyze();
        Ok(app)
    }
    fn refresh_archive(&mut self, restore: impl FnOnce(&mut Self)) {
        self.idle_latest = None;
        self.comparison.history = Default::default();
        let leaving_demo =
            self.games.iter().any(is_sample) && self.games.iter().any(|g| !is_sample(g));
        self.games.retain(|g| !is_sample(g));
        if leaving_demo && self.login.is_none() {
            self.reset_players();
            self.index = 0;
            self.selected = None;
            self.profile = None;
            self.origin = None;
            self.previous_player = None;
            self.queries[1].clear();
            self.chart = None;
            self.filter.clear();
        }
        self.games
            .sort_by_key(|g| std::cmp::Reverse((g.game_creation,g.game_id)));
        match load_tracks(&self.db,&self.games) {
            Ok(cache) => self.augment_tracks.lock().unwrap().extend(cache.lock().unwrap().drain()),
            Err(e) => self.status = format!("读取质变记录失败：{e}"),
        }
        restore(self);
        self.resolve_landing();
        self.bytes = self.db.db_stats().map_or(self.bytes, |s| s.1);
        self.analyze();
    }
    fn analyze(&mut self) {
        let mut graph = TeamUpGraph::default();
        if self.games.is_empty() {
            return;
        }
        let time = self.games[self.index].game_creation;
        for m in &self.games {
            if core_model::same_platform(&m.platform_id, &self.games[self.index].platform_id) && m.game_creation < time {
                graph.add(m)
            }
        }
        // Inference rewrites group IDs. Keep the client record intact.
        let mut roster = self.games[self.index].clone();
        self.cross = graph.infer(&mut roster, self.min);
        self.archive_groups = matches::roster_groups(&self.games[self.index], &roster);
    }
    fn names(&self, kind: &str, ids: &[i64]) -> String {
        ids.iter()
            .map(|id| {
                if kind == "item" {
                    return self.item_name(*id);
                }
                if kind == "champion" {
                    return self.champion_name(*id);
                }
                if kind == "augment" {
                    return metaui::title(self.cards(), *id)
                        .map(str::to_owned)
                        .unwrap_or_else(|| id.to_string());
                }
                self.dict
                    .assets
                    .iter()
                    .find(|a| a.id == *id && a.icon.starts_with(kind))
                    .map(|a| a.name.clone())
                    .unwrap_or_else(|| id.to_string())
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
}
#[cfg(not(all(test, feature = "draft-ci")))]
fn main() {
    if let Err(e) = launch() {
        #[cfg(windows)]
        show_startup_error(&format!("启动失败：{e}\n请重试。若仍失败，请将此错误信息反馈给开发者。"));
        #[cfg(not(windows))]
        eprintln!("启动失败：{e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn show_startup_error(message: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(hwnd: *mut std::ffi::c_void, text: *const u16, title: *const u16, flags: u32) -> i32;
    }
    let text: Vec<_> = message.encode_utf16().chain([0]).collect();
    let title: Vec<_> = "HexScope".encode_utf16().chain([0]).collect();
    const MB_ICONERROR: u32 = 0x10;
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR);
    }
}

fn launch() -> Result<()> {
    let dir = dirs::data_local_dir()
        .ok_or("无法定位数据目录")?
        .join(local_profile::DIRECTORY);
    std::fs::create_dir_all(&dir)?;
    diag::install(&dir);
    let path = dir.join("history.db");
    let mut app = Dashboard::load(Storage::open(&path)?, path.display().to_string())?;
    app.release.startup();
    app.startup_sync();
    app.worker = Some(BridgeWorker::start_with_client_dir(
        path,
        app.client.saved.clone(),
    )?);
    overlay_ocr::NativeOverlay.present(&Default::default());
    cpui::run(
        Options::new(local_profile::TITLE).decorations(false)
            .themes(palette(false), palette(true))
            .size(1500, 920)
            .min_size(920, 600),
        app,
    )?;
    Ok(())
}
#[test]
fn dashboard_loads_persisted_history() -> Result<()> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let path = std::env::temp_dir().join(format!(
        "hexscope-dashboard-{}-{}.db", std::process::id(), stamp.as_nanos()
    ));
    let mut db = Storage::open(&path)?;
    let game = MatchRecord {
        platform_id: "HN1".into(),
        game_id: 7,
        participants: vec![ParticipantRecord {
            platform_id: "HN1".into(),
            game_id: 7,
            puuid: "player".into(),
            champion_id: 22,
            kills: 9,
            ..Default::default()
        }],
        ..Default::default()
    };
    db.upsert_match(&game, None)?;
    db.save_setting("auto_open_live_tab", "0")?;
    let detail = db.get_match_detail("HN1", 7)?.unwrap();
    let review = storage::MatchReview {
        note: "团战站位".into(),
        ..Default::default()
    };
    db.save_review("HN1", "player", 7, &review)?;
    drop(db);

    let app = Dashboard::load(Storage::open(&path)?, path.display().to_string())?;
    assert_eq!(app.games, vec![detail]);
    assert!(app.db.reviews("HN1", "player")?[&7] == review);
    assert!(!app.auto_open_live_tab);
    assert!(app.augment_tracks.lock().unwrap().is_empty());
    drop(app);
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn offline() -> Result<()> {
    let app = Dashboard::demo_fixture()?;
    assert_eq!(app.games.len(), 8);
    assert!(app.games[0].participants.iter().all(|p| p.spell1_casts > 0));
    assert_eq!(app.games[0].participants.len(), 10);
    assert!(app.archive_groups.contains_key(&app.games[0].participants[0].puuid));
    assert_eq!(app.meta.champions.len(), 12);
    Ok(())
}
mod idle;
mod replay;
mod matches {
    include!("matches.rs");
    // Share the archive's missing-value handling and drill-down navigation.
    include!("live.rs");
}
use cpui::{Color, IconName as I, Rect, Theme};
use matches::Comparison;
fn chip(ui: &mut Ui, label: impl std::fmt::Display, c: Color) {
    ui.row()
        .rounded(9)
        .px(6)
        .py(2)
        .bg(c.alpha(0.14))
        .children(|ui| {
            ui.text(label).text_size(12).font_semibold().text_color(c);
        });
}
fn metric(ui: &mut Ui, label: &str, value: impl std::fmt::Display) {
    ui.column().w_fill().gap(3).children(|ui| {
        ui.text(label).muted().text_size(12);
        ui.text(value).font_bold().text_size(18);
    });
}
impl Dashboard {
    fn revoke_live(&mut self) {
        self.players.clear_previews();
        self.live_details.take();
        self.recent = None;
        self.joint = Default::default();
        self.review_key = None;
        self.live_frame = 0;
        self.roster_names = false;
        self.live_focus = None;
        self.live = None;
        self.pinned = None;
        self.assist.reset();
        self.reset_tips();
        self.bench.clear();
        #[cfg(windows)]
        self.stop_draft();
    }

    fn apply_events(&mut self, events: impl IntoIterator<Item = BridgeEvent>) {
        let mut restore = None;
        for event in events {
            self.comparison.history.observe(&event);
            match event {
                BridgeEvent::Account(id) => {
                    if id.trim().is_empty() {
                        self.live_focus = None;
                        self.clear_bench();
                        if !self.sidebar_verified {
                            continue;
                        }
                        self.revoke_live();
                        self.sidebar_verified = false;
                        self.login = None;
                        self.reset_history_session();
                        continue;
                    }
                    if !self.sidebar_verified || id != self.account {
                        self.login = None;
                    }
                    let first = !self.sidebar_verified;
                    if id != self.account {
                        if !self.account.is_empty() {
                            self.revoke_live();
                        } else {
                            self.reset_tips();
                        }
                        if !first || !self.account.is_empty() || self.has_remote_review() {
                            self.reset_players();
                        }
                        self.replay.clear();
                        if !first {
                            self.connected = None;
                        }
                        self.live = None;
                        self.pinned = None;
                        self.bench.clear();
                    }
                    self.sidebar_verified = true;
                    self.account = id;
                    if first && let Some(c) = self.connected.take() {
                        self.connected = Some(sidebar::Card::new(
                            &self.db,
                            c.region,
                            c.name,
                            &self.account,
                        ));
                    }
                }
                BridgeEvent::Connected(region, name) => {
                    let Some(code) = concrete_platform(&region) else {
                        if self.connected.is_some() {
                            self.reset_history_session();
                            self.revoke_live();
                            self.replay.connect("");
                        }
                        self.region_pending = true;
                        self.connected = None;
                        self.login = None;
                        continue;
                    };
                    self.region_pending = false;
                    if self
                        .connected
                        .as_ref()
                        .is_some_and(|c| platform_code(&c.region) != code)
                    {
                        self.login = None;
                        self.revoke_live();
                        self.reset_players();
                    }
                    self.replay.connect(&region);
                    if let Some(card) = &mut self.connected
                        && core_model::same_platform(&card.region, &region)
                    {
                        card.name = name;
                    } else {
                        self.connected = Some(sidebar::Card::new(
                            &self.db,
                            region,
                            name,
                            if self.sidebar_verified {
                                &self.account
                            } else {
                                ""
                            },
                        ));
                    }
                }
                BridgeEvent::Mode(AppMode::Offline) | BridgeEvent::Offline => {
                    // With a valid cache the worker only sends Mode. Reconnecting
                    // the same account may then send Connected without Account.
                    self.login = None;
                    self.region_pending = false;
                    if matches!(event, BridgeEvent::Offline) {
                        self.cache = None;
                    }
                    self.clear_bench();
                    if self.connected.is_none() && self.live.is_none() {
                        continue;
                    }
                    self.revoke_live();
                    self.reset_history_session();
                    self.replay.connect("");
                    self.connected = None;
                }
                BridgeEvent::Cached(region, exp) => self.cache = Some((region, exp)),
                BridgeEvent::Bench(ids) => {
                    if ids.is_empty() || self.region_pending || self.account.is_empty() {
                        self.clear_bench();
                    } else {
                        self.bench = ids;
                    }
                }
                BridgeEvent::Live((m, frame)) => {
                    if !m.participants.is_empty() {
                        self.review_key = None;
                        if self.recent.as_ref().is_some_and(|r| r.game.game_id != m.game_id
                            || !core_model::same_platform(&r.game.platform_id, &m.platform_id)) {
                            self.recent = None;
                        }
                    }
                    self.live_frame = frame;
                    if m.participants.is_empty() {
                        self.live_focus = None;
                        self.pinned = None;
                    }
                    self.live = (!m.participants.is_empty()).then_some(m)
                }
                BridgeEvent::Archived(m) => {
                    self.permanent(&m);
                    restore.get_or_insert_with(|| self.archive_navigation());
                    self.update_archived_details(&m);
                    self.games
                        .retain(|g| !core_model::same_platform(&g.platform_id, &m.platform_id) || g.game_id != m.game_id);
                    self.games.push(m);
                }
                _ => {}
            }
        }
        if let Some(f) = restore {
            self.refresh_archive(f);
        }
        self.confirm_login();
    }
}
impl Dashboard {
    // The existing assist callbacks accept their lookup key via live. Scope the
    // empty key to those calls only, never to navigation, events or roster rendering.
    fn with_pick_key(&mut self, run: impl FnOnce(&mut Self)) {
        // A reconnect can publish a local binding before the old roster's
        // removal reaches the UI. Only the bridge can certify frame zero.
        let Some(key) = self.worker.as_ref().and_then(|w| w.local_pick_key(&self.account)) else {
            run(self);
            return;
        };
        let live = self.live.replace(key);
        let frame = std::mem::take(&mut self.live_frame);
        run(self);
        self.live = live;
        self.live_frame = frame;
    }
    fn settings_saved(&self) -> bool {
        !self.client.pending()
            && !self.network.pending()
            && self.save_error.is_none()
            && self.visual_error.is_none()
    }
}
fn title_icon(ui: &mut Ui) {
    static ICON: std::sync::OnceLock<cpui::Bitmap> = std::sync::OnceLock::new();
    let bitmap = ICON.get_or_init(|| {
        // The installer ICO stores bottom-up 32-bit BGRA DIBs.
        let ico = include_bytes!("../../../tools/installer/windows/LolHelper.ico");
        let entry = ico[6..]
            .chunks_exact(16)
            .take(ico[4] as usize)
            .find(|e| e[0] == 24 && e[7] == 0 && e[6] == 32)
            .unwrap();
        let start = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize + 40;
        let rgba = ico[start..start + 24 * 24 * 4]
            .chunks_exact(96)
            .rev()
            .flat_map(|row| row.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]))
            .collect::<Vec<_>>();
        cpui::Bitmap::from_rgba(24, 24, rgba).unwrap()
    });
    ui.image(bitmap).size(24, 24);
}

#[cfg(any(windows, test))]
impl Dashboard {
    fn follow_match(&mut self, (stage, game, lobby): (league_bridge::MatchStage, Option<i64>, bool)) {
        use league_bridge::MatchStage::*;
        if lobby || matches!(stage, Ended | Queue | Ready | Accepted) {
            self.live_tab_seen = None;
        } else if matches!(stage, Draft | Playing) {
            // Zero marks a draft seen before the client assigns its game ID.
            let first = self.live_tab_seen.is_none_or(|old| old > 0 && game.is_some_and(|id| id != old));
            self.live_tab_seen = game.or(self.live_tab_seen).or(Some(0));
            if first && self.auto_open_live_tab {
                let previous = self.page;
                self.page = 1;
                self.on_page_change(previous);
            }
        }
    }
}

#[test]
fn auto_live_once_per_game() -> Result<()> {
    use league_bridge::MatchStage::*;
    let mut app = Dashboard::demo_fixture()?;
    app.page = 0;
    app.follow_match((Draft, None, false));
    assert_eq!(app.page, 1);
    app.page = 0;
    app.follow_match((Draft, None, false));
    app.follow_match((Playing, Some(10), false));
    assert_eq!(app.page, 0);
    app.follow_match((Idle, None, false));
    app.follow_match((Playing, Some(10), false));
    assert_eq!(app.page, 0);
    app.follow_match((Playing, Some(11), false));
    assert_eq!(app.page, 1);
    app.page = 0;
    app.follow_match((Draft, Some(12), false));
    assert_eq!(app.page, 1);
    app.page = 0;
    app.follow_match((Draft, Some(13), false));
    assert_eq!(app.page, 1);
    for reset in [Ended, Idle] {
        app.page = 0;
        app.follow_match((reset, None, reset == Idle));
        app.follow_match((Draft, None, false));
        assert_eq!(app.page, 1);
    }
    app.auto_open_live_tab = false;
    app.page = 0;
    app.follow_match((Ended, None, false));
    app.follow_match((Draft, None, false));
    app.follow_match((Playing, Some(14), false));
    assert_eq!(app.page, 0);
    Ok(())
}

impl App for Dashboard {
    #[cfg(windows)]
    fn close_requested(&mut self, window: cpui::Window) -> bool {
        if window != cpui::Window::MAIN {
            self.draft.dismiss();
            return true;
        }
        self.tray.close(self.settings_saved())
    }

    #[cfg(windows)]
    fn update(&mut self, app: &mut cpui::AppControl<'_>) {
        if !app.windows().contains(&cpui::Window::MAIN) {
            self.stop_draft();
            self.assist.reset();
            app.quit();
            return;
        }
        if self.tray.update(app) {
            self.stop_draft();
            self.assist.reset();
            return;
        }
        if let Some(worker) = &self.worker {
            self.follow_match(worker.match_state());
        }
        self.manage_draft(app);
        self.release.updates.tick(std::time::Instant::now());
        if !app.is_window_visible(cpui::Window::MAIN) || app.is_window_minimized(cpui::Window::MAIN)
        {
            self.comparison.history = Default::default();
            self.reset_client_view();
            self.poll_sync();
            self.poll_picker();
            if let Some(worker) = &self.worker {
                worker.finish_privacy_frame(std::time::Instant::now());
                self.players.receive_previews(&self.db, &mut self.search_history, worker.pending_search_events());
                let events = worker.pending_events().collect::<Vec<_>>();
                self.apply_events(events);
            }
            self.tick_draft();
            self.with_pick_key(Self::tick_joint_assist);
            if self.release.updates.poll_exit(self.settings_saved()) {
                self.stop_draft();
                self.assist.reset();
                tray::quit(app);
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui) {
        if ui.window() != cpui::Window::MAIN {
            self.draft_window(ui);
            return;
        }
        #[cfg(windows)]
        {
            window_icon::install(ui);
            tray::install(ui);
        }
        let privacy_frame = std::time::Instant::now();
        self.visual.apply(ui);
        ui.set_appearance(self.mode);
        let t = ui.theme();
        let before = self.automation.clone();
        let previous_ui = (self.mode, self.paging, self.min);

        self.reset_client_view();
        self.poll_sync();
        #[cfg(windows)]
        self.poll_picker();
        ui.request_repaint_after(std::time::Duration::from_secs(1));

        if let Some(w) = &self.worker {
            let wake = ui.waker();
            w.on_live_ready(move || wake.wake());
            self.players.receive_previews(&self.db, &mut self.search_history, w.pending_search_events());
            let events = w.pending_events().collect::<Vec<_>>();
            self.apply_events(events);
            self.remember_live();
        }
        self.tick_draft();
        self.with_pick_key(Self::tick_joint_assist);
        self.poll_pages();
        if !self.hero_detail || self.page != 0 || !self.comparison.history.current(self) {
            self.comparison.history = Default::default();
        }
        if !cfg!(test) {
            self.icons
                .poll(ui, &self.dict.patch_version, self.network.saved.clone());
        }
        let width = ui.available_width();
        let nav_width = (width * 0.165).clamp(176., 188.);
        let content_width = width - nav_width - 1.;
        let mut enable = false;
        ui.row().fill().bg(t.background).children(|ui| {
            self.navigation(ui, nav_width);
            ui.column().w(1).h_fill().bg(t.border).children(|_| {});
            ui.column().fill().max_w(content_width).bg(if t.is_dark() { t.background } else { t.surface }).children(|ui| {
                ui.row().w_fill().h(44).drag_window().items_center().pl(12).gap(8).children(|ui| {
                    if self.origin.is_some() && ui.button(if self.from_live { "返回实时" } else { "返回对局" }).small().clicked() {
                        self.from_live = false;
                        self.back();
                    }
                    match self.page {
                        2 => self.history_title(ui),
                        1 if content_width < 830. => {
                            ui.scroll().both_axes().w_fill().h(36).children(|ui| {
                                ui.row().items_center().gap(8).children(|ui| enable = self.match_title(ui));
                            });
                        }
                        1 => enable = self.match_title(ui),
                        4 => {
                            ui.heading("偏好设置");
                            if content_width >= 850. { self.settings_tabs(ui); }
                            self.settings_nav.search(ui);
                        }
                        0 => {
                            ui.heading("英雄榜单");
                            ui.text_input(&mut self.queries[0]).icon(I::Search).placeholder("搜索英雄").clearable().w(220).response();
                        }
                        3 => { ui.heading("大法师计算器"); }
                        _ => { ui.heading("复盘"); }
                    }
                    if self.page != 2 {
                        if self.page != 1 || content_width >= 830. { ui.spacer(); }
                        self.search_button(ui);
                    }
                    ui.column().w(1).h(18).bg(t.border).children(|_| {});
                    if ui.button("—").ghost().w(32).clicked() {
                        ui.minimize_window();
                    }
                    let maximized = ui.window_maximized();
                    if ui
                        .button(if maximized { "❐" } else { "□" })
                        .ghost().w(32)
                        .clicked()
                    {
                        ui.set_window_maximized(!maximized);
                    }
                    if ui.button("×").ghost().w(32).clicked() {
                        ui.request_close();
                    }
                });
                ui.row().w_fill().h(1).bg(t.border).children(|_| {});
                let inset = if self.page == 4 {
                    ((content_width - 960.) / 2.).max(16.)
                } else {
                    14.
                };
                ui.column()
                    .fill()
                    .max_w(content_width)
                    .gap(12)
                    .px(inset)
                    .py(12)
                    .children(|ui| {
                        if let Some(msg) = &self.save_error {
                            ui.text(msg).text_color(t.danger);
                        }
                        self.data_reminder(ui);
                        if self.live.is_none() && self.bench.is_empty() && self.page != 4 {
                            self.release.banner(ui);
                        }
                        match self.page {
                            0 => self.heroes(ui, content_width - 28.),
                            3 => self.mage.show(ui, &self.dict.assets),
                            4 => {
                                if content_width < 850. { self.settings_tabs(ui); }
                                self.settings(ui);
                            }
                            1 => self.match_page(ui),
                            5 => self.full_review(ui),
                            _ => self.history_content(ui),
                        }
                        self.automation.history |= enable;
                    });
            });
        });
        if let Some(worker) = &self.worker {
            worker.finish_privacy_frame(privacy_frame);
        }
        if !matches!(self.page, 2 | 5) {
            self.timeline.take();
        }
        self.automation.theme = MODES
            .iter()
            .position(|a| a.0 == self.mode)
            .unwrap_or_default();
        self.automation.size = self.paging.size_index;
        self.automation.threshold = self.min;
        if before != self.automation {
            let result = self.automation.save(&self.db);
            self.finish_settings(before, previous_ui, result);
            ui.set_appearance(self.mode);
        }
        self.asset_dialog(ui);
        self.chart_dialog(ui);
        let safe = self.settings_saved();
        #[cfg(any(windows, test))]
        self.tray.dialog(ui, safe);
        self.release.finish(ui, safe);
    }
}
impl Dashboard {
    fn on_page_change(&mut self, previous: usize) {
        if previous != self.page {
            if self.page == 4 {
                self.settings_nav = settings::Navigation::default();
            }
            if previous == 5 { self.leave_review(); }
            if previous == 2 {
                self.leave_players();
            }
            self.from_live = false;
            self.profile = None;
            self.origin = None;
            self.previous_player = None;
            self.selected = None;
        }
        if previous != 5 && self.page == 5 { self.resume_review(); }
        if previous != 2 && self.page == 2 {
            self.resume_players();
        }
    }
    fn finish_settings(
        &mut self,
        before: AutomationConfig,
        previous: (Appearance, AugmentPager, usize),
        result: Result<()>,
    ) {
        if let Err(e) = result {
            self.automation = before;
            (self.mode, self.paging, self.min) = previous;
            self.save_error = Some(format!("设置保存失败，已恢复原设置 · {e}"));
            return;
        }
        self.save_error = None;
        if previous.2 != self.min {
            self.analyze()
        }
        if let Some(w) = &self.worker {
            match w.configure_history(&before, self.automation.clone()) {
                Ok(Some(event)) => {
                    self.live_focus = None;
                    self.roster_names = false;
                    self.apply_events([BridgeEvent::Live(event)]);
                }
                Ok(None) => {}
                Err(e) => self.save_error = Some(e.to_string()),
            }
        }
    }
    fn valid_cache(&self) -> Option<(&str, i64)> {
        let (region, exp) = self.cache.as_ref()?;
        let left = exp.saturating_sub(chrono::Utc::now().timestamp_millis());
        (left > 0).then(|| (region.as_str(), (left + 59999) / 60000))
    }
    fn recommendation(&self, ui: &mut Ui, hero: i64, r: &Recommendation, kind: &'static str) {
        let special = r.augment.is_some() || r.group == "海克斯专属出装" || kind == "augment";
        if let Some(id) = r.augment {
            ui.row().items_center().gap(6).children(|ui| {
                self.scoped_icon(self.band, ui, "augment", id, 28, Some(hero));
                metaui::name(ui, &self.names("augment", &[id]));
            });
        }
        ui.row().items_center().gap(6).w_fill().children(|ui| {
            for &id in &r.ids {
                self.icon(ui, kind, id, 28);
            }
            ui.spacer();
            if r.low_sample || (joint::public_row(self, r) && r.games < 20) {
                ui.text("样本少").muted();
            }
            if special && !joint::public_row(self, r) {
                return;
            }
            if r.games > 0 && (0.0..=100.).contains(&r.win_rate) {
                ui.text(format!("胜率 {:.2}%", r.win_rate)).font_bold();
            }
        });
        let names = self.names(kind, &r.ids);
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            let (_, label) = ui.row().w_fill().items_center().children_with_response(|ui| {
                ui.text(&names).w_fill().truncate().font_semibold().text_size(13);
            });
            ui.tooltip(&label, &names);
            if r.games > 0 {
                ui.text(games_label(r.games)).muted();
            } else {
                ui.text("暂无样本").muted();
            }
            if special && !joint::public_row(self, r) {
                return;
            }
            if let Some(p) = r.pick_rate.filter(|v| r.games > 0 && (0.0..=100.).contains(v)) {
                ui.text(format!("选取率 {p:.2}%")).muted();
            }
            if special {
                ui.text("ARAMKit").muted();
            }
        });
    }
    fn band_rows(&self) -> &[ChampionMeta] {
        stats_rows(&self.meta, self.band)
    }
    fn heroes(&mut self, ui: &mut Ui, width: f32) {
        let t = ui.theme();
        self.band = available_band(&self.meta, self.band);
        let version = self.meta.patch_version.trim().to_owned();
        let mut parts = version.trim_start_matches('v').split('.');
        let valid = parts
            .next()
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| n > 0)
            && parts.next().is_some_and(|n| n.parse::<u32>().is_ok())
            && !self.band_rows().is_empty();
        ui.row().gap(8).children(|ui| {
            self.sync_button(ui);
            ui.text("海克斯大乱斗").font_semibold();
            if let Some(i) = self.bound_hero() {
                let name = self.champion_name(self.band_rows()[i].id);
                if ui.button(format!("本局 · {name}")).clicked() {
                    self.hero = i;
                    self.hero_detail = true;
                    self.queries[0].clear();
                }
            }
            if valid {
                ui.text(format!("ARAMKit · {version} {}", self.meta.kit.date)).muted();
            }
        });
        self.sync_feedback(ui);
        if !valid {
            ui.heading("暂无英雄数据");
            ui.text("同步后可查看英雄胜率和出装。").muted();
            return;
        }
        let selected = self.band_rows().get(self.hero).map(|h| h.id);
        if !self.meta.champions.is_empty() && !stats_rows(&self.meta, 3).is_empty() {
            let previous = self.band;
            ui.row().gap(4).children(|ui| {
                for (band, label) in [(0, "全分段"), (3, "高分段")] {
                    let button = ui.button(label).small();
                    let button = if self.band == band { button.primary() } else { button };
                    if button.clicked() {
                        self.band = band;
                    }
                }
            });
            if previous != self.band {
                self.reset_comparison();
                self.hero = self
                    .band_rows()
                    .iter()
                    .position(|h| Some(h.id) == selected)
                    .unwrap_or(0);
            }
        }
        let query = self.queries[0].trim();
        let champions = stats_rows(&self.meta, self.band);
        if champions.is_empty() {
            ui.heading("当前分段暂无数据");
            return;
        }
        let rows: Vec<_> = champions
            .iter()
            .enumerate()
            .filter(|(_, h)| {
                query.is_empty() || self.champion_matches(h.id, query)
            })
            .map(|(i, _)| i)
            .collect();
        if !rows.contains(&self.hero) {
            let Some(i) = rows.first() else {
                ui.heading("未找到英雄");
                return;
            };
            self.hero = *i;
        }
        let mut hero = self.hero;
        let mut comparison = std::mem::take(&mut self.comparison);
        let mut paging = self.paging;
        let mut rarity = self.rarity;
        let mut trial = None;
        let compact = width < 1040.;
        let list_width = if compact { width } else { 620. };
        let detail = compact && self.hero_detail;
        let mut next_detail = detail;
        if detail && ui.button("返回英雄列表").clicked() {
            next_detail = false;
        }
        ui.row().fill().gap(16).children(|ui| {
            if !detail {
                ui.scroll().w(list_width).h_fill().gap(2).children(|ui| {
                    let sampled = champions.iter().any(|h| h.games > 0);
                    ui.row().p(8).gap(10).children(|ui| {
                        for (l, w) in [
                            ("排名", 50),
                            ("英雄", 120),
                            ("档位", 55),
                            ("胜率", 140),
                            ("选取率", 65),
                            ("场次", 90),
                        ] {
                            if width < 620. && matches!(l, "选取率" | "场次") {
                                continue;
                            }
                            if !sampled && l == "场次" {
                                continue;
                            }
                            let label = if !sampled && l == "选取率" {
                                "平衡调整"
                            } else {
                                l
                            };
                            ui.text(label).w(w).muted();
                        }
                    });
                    for i in rows {
                        let h = &champions[i];
                        let active = i == hero;
                        if ui
                            .row()
                            .w_fill()
                            .items_center()
                            .gap(10)
                            .p(8)
                            .rounded(6)
                            .bg(if active { t.muted } else { t.surface })
                            .border(1, if active { t.accent } else { t.surface })
                            .hover(|s| s.bg(t.muted))
                            .children_with_response(|ui| {
                                ui.column().w(50).children(|ui| {
                                    let rank = if h.rank > 0 { h.rank } else { i + 1 };
                                    if rank <= 3 {
                                        ui.text(rank).text_color(t.accent).font_bold();
                                    } else {
                                        ui.text(rank).muted();
                                    }
                                });
                                ui.row().w(120).gap(6).items_center().children(|ui| {
                                    self.icon(ui, "champion", h.id, 32);
                                    ui.column().children(|ui| {
                                        ui.text(self.names("champion", &[h.id])).font_bold();
                                        if let Some(name) = self.champion_personal_name(h.id) {
                                            ui.text(name).muted().text_size(12);
                                        }
                                    });
                                });
                                ui.column().w(55).children(|ui| {
                                    chip(
                                        ui,
                                        &h.tier,
                                        match h.tier.as_str() {
                                            "S" => t.warning,
                                            "A" => t.success,
                                            "B" => t.accent,
                                            _ => t.muted_foreground,
                                        },
                                    )
                                });
                                ui.column().w(140).gap(4).children(|ui| {
                                    ui.text(format!("{:.1}%", h.win_rate)).font_bold();
                                    ui.progress(h.win_rate / 100.).w(125);
                                });
                                if width < 620. {
                                    return;
                                }
                                if h.games > 0 {
                                    ui.text(format!("{:.2}%", h.pick_rate)).w(65);
                                    ui.text(games_label(h.games));
                                } else {
                                    ui.text(&h.balance).muted();
                                }
                            })
                            .1
                            .clicked()
                        {
                            hero = i;
                            next_detail = compact;
                        }
                    }
                });
            }
            let h = &champions[hero];
            if comparison.bind(h.id, self.band) {
                rarity = 0;
                paging.page = 0;
            }
            if compact && !detail {
                return;
            }
            ui.column().fill().gap(8).children(|ui| {
                if comparison.overview(self, ui, h, hero) {
                    trial = Some(h.id);
                }
                let section = comparison.section;
                if section == 0 {
                    comparison.board.show(self, ui, h);
                    return;
                }
                if section == metaui::SIMULATION {
                    if comparison.simulation(self, ui, h, &mut rarity) {
                        trial = Some(h.id);
                    }
                    return;
                }
                ui.key(("hero-section", h.id, self.band, section), |ui| {
                    ui.scroll().fill().gap(8).children(|ui| match section {
                        1 => comparison.builds(self, ui, h),
                        2 => {
                            self.joint_panel(ui, h.id);
                            comparison.combos(self, ui, h);
                        }
                        3 => {
                            if self.selected.as_ref().is_none_or(|id| id == &self.account) {
                                self.hero_form(ui, h.id);
                            }
                            self.personal_panel(ui, h.id);
                        }
                        _ => (),
                    });
                });
            });
        });
        if let Some(id) = trial {
            if self.mage.select_id(id) {
                self.page = 3;
            } else {
                self.save_error = Some("缺少该英雄技能数据，请选择其他英雄".into());
            }
        }
        self.hero = hero;
        self.hero_detail = next_detail;
        self.comparison = comparison;
        self.paging = paging;
        self.rarity = rarity;
    }
}

#[test]
fn migrate_only_legacy_demo() -> Result<()> {
    let mut db = Storage::open(":memory:")?;
    for (platform, version, id) in [("DEMO", "演示", 1), ("CN1", "演示", 1), ("DEMO", "16.1", 2)]
    {
        let m = MatchRecord {
            platform_id: platform.into(),
            game_version: version.into(),
            game_id: id,
            participants: vec![ParticipantRecord {
                puuid: "existing".into(),
                augments: vec![9001],
                ..Default::default()
            }],
            ..Default::default()
        };
        db.upsert_match(&m, None)?;
    }
    seed(&mut db)?;
    assert_eq!(db.db_stats()?.0, 3);
    assert_eq!(
        db.get_match_detail("DEMO", 1)?.unwrap().participants.len(),
        10
    );
    for (platform, id) in [("CN1", 1), ("DEMO", 2)] {
        assert_eq!(
            db.get_match_detail(platform, id)?.unwrap().participants[0].augments,
            vec![9001]
        );
    }
    Ok(())
}
#[test]
fn system_appearance() {
    let mut ctx = cpui::Context::new(palette(false));
    ctx.set_themes(palette(false), palette(true));
    for (mode, _) in MODES {
        ctx.set_appearance(mode);
        for dark in [true, false] {
            ctx.set_system_dark(dark);
            let expected =
                palette(mode == Appearance::Dark || (mode == Appearance::System && dark));
            assert_eq!(ctx.theme().background, expected.background);
            assert_eq!(ctx.theme().surface, expected.surface);
            assert_eq!(ctx.theme().accent, expected.accent);
        }
    }
}
fn page_bounds(total: usize, page: usize, count: usize) -> (usize, usize) {
    let pages = total.div_ceil(count).max(1);
    (page.min(pages - 1), pages)
}
#[test]
fn pagination() {
    let mut pager = AugmentPager::default();
    for (id, band, r, size) in [
        (1, 0, 0, 1),
        (2, 0, 0, 1),
        (2, 1, 0, 1),
        (2, 1, 2, 1),
        (2, 1, 2, 3),
    ] {
        pager.update(id, band, r, size);
        assert_eq!(pager.page, 0);
        pager.page = 2;
        pager.update(id, band, r, size);
        assert_eq!(pager.page, 2);
    }

    assert_eq!(page_bounds(0, 1, 20), (0, 1));
    assert_eq!(page_bounds(40, 2, 20), (1, 2));
    assert_eq!(page_bounds(41, 2, 20), (2, 3));
}

#[test]
fn ordinary_archive_replaces_demo_view() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    app.index = 7;
    let mut m = app.games[0].clone();
    m.platform_id = "TEST".into();
    m.game_creation = 1;
    for p in &mut m.participants {
        p.platform_id = m.platform_id.clone();
    }
    app.db.upsert_match(&m, None)?;
    app.games.push(m);
    app.refresh_archive(app.archive_navigation());
    let check = |view: &Dashboard| -> Result<()> {
        assert_eq!(view.index, 0);
        assert_eq!(view.games.len(), 1);
        assert_eq!(view.games[0].platform_id, "TEST");
        assert_eq!(view.db.db_stats()?.0, 9);
        Ok(())
    };
    check(&app)?;
    check(&Dashboard::load(app.db, String::new())?)?;
    Ok(())
}

#[test]
fn region_sidebar() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    app.page = 1;
    app.apply_events([BridgeEvent::Account("fixture-a".into())]);
    app.apply_events([BridgeEvent::Connected(
        "GZ100".into(),
        "长昵称测试玩家一二三四五六七八九#00123".into(),
    )]);
    let mut buf = cpui::Offscreen::new(900., 680., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut app);
    }
    // The active history tab can repeat the account name outside the sidebar.
    let sidebar_has = |ctx: &cpui::Context, label: &str| {
        ctx.accessibility().nodes.iter().any(|(_, n)| {
            n.label().or(n.value()) == Some(label)
                && n.bounds().is_some_and(|r| r.x0 < 174.)
        })
    };
    let tree = ctx.accessibility();
    let labels = tree
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label().or(n.value()))
        .collect::<Vec<_>>();
    assert!(sidebar_has(&ctx, "#00123"));
    let tag = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label().or(n.value()) == Some("#00123"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert!(tag.x1 <= 174. && tag.x1 - tag.x0 > 32., "{tag:?}");
    assert!(labels.contains(&"● 已连接"));
    assert!(sidebar_has(&ctx, "联盟二区"));
    assert!(!labels.iter().any(|label| label.contains("不影响匹配")));
    assert!(labels.iter().any(|s| s.starts_with("长昵称")));
    let mut click = |label: &str| {
        let r = ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, n)| n.label().or(n.value()) == Some(label))
            .and_then(|(_, n)| n.bounds())
            .expect(label);
        ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut app);
        }
        let open = ctx
            .accessibility()
            .nodes
            .iter()
            .any(|(_, n)| n.label().or(n.value()) == Some("暗影岛"));
        (app.page, open)
    };
    assert_eq!(click("联盟二区"), (2, true));
    assert_eq!(click("卡拉曼达"), (2, false));
    assert_eq!(click("设置"), (4, false));
    assert_eq!(click("对局"), (1, false));
    assert!(sidebar_has(&ctx, "卡拉曼达"));
    assert!(sidebar_has(&ctx, "#00123"));
    if let Some(path) = std::env::var_os("REGION_QA_PPM") {
        let mut bytes = b"P6\n900 680\n255\n".to_vec();
        bytes.extend(
            buf.snapshot()
                .pixels
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
        );
        std::fs::write(path, bytes)?;
    }
    let connected = || BridgeEvent::Connected("GZ100".into(), "#00123".into());
    app.apply_events([
        BridgeEvent::Offline,
        BridgeEvent::Account("fixture-b".into()),
        connected(),
    ]);
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut app);
    }
    assert!(sidebar_has(&ctx, "联盟二区"));
    assert!(!sidebar_has(&ctx, "卡拉曼达"));
    assert!(!sidebar_has(&ctx, "#00123"));
    app.apply_events([BridgeEvent::Connected("GZ100".into(), "未知".into())]);
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut app);
    }
    assert!(sidebar_has(&ctx, "未知"));
    assert!(sidebar_has(&ctx, "联盟二区"));
    assert!(!sidebar_has(&ctx, "卡拉曼达"));
    assert!(!sidebar_has(&ctx, "#00123"));
    app.apply_events([
        BridgeEvent::Account("fixture-a".into()),
        connected(),
        BridgeEvent::Offline,
        connected(),
    ]);
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut app);
    }
    assert!(sidebar_has(&ctx, "卡拉曼达"));
    assert!(!sidebar_has(&ctx, "联盟二区"));
    assert!(!sidebar_has(&ctx, "#00123"));
    Ok(())
}

#[test]
fn clean_archive_start() -> Result<()> {
    let app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    assert!(app.games.is_empty());
    assert_eq!(app.db.db_stats()?.0, 0);
    let mut db = app.db;
    seed(&mut db)?;
    let mut old = db.get_match_detail("DEMO", 1)?.unwrap();
    old.participants[0].augments = vec![9001];
    db.upsert_match(&old, None)?;
    let app = Dashboard::load(db, String::new())?;
    assert!(app.games.is_empty());
    assert_eq!(app.db.db_stats()?.0, 8);
    assert_eq!(
        app.db.get_match_detail("DEMO", 1)?.unwrap().participants[0].augments,
        [9001]
    );
    let mut db = app.db;
    old.platform_id = "HN1".into();
    old.source = "sgp".into();
    for p in &mut old.participants {
        p.platform_id = old.platform_id.clone();
    }
    db.upsert_match(&old, None)?;
    let app = Dashboard::load(db, String::new())?;
    assert_eq!(app.games.len(), 1);
    assert_eq!(app.games[0].platform_id, "HN1");
    assert_eq!(app.db.db_stats()?.0, 9);
    Ok(())
}

#[test]
fn clean_first_frame() -> Result<()> {
    let db = Storage::open(":memory:")?;
    if let Some(path) = std::env::var_os("CLEAN_UI_META") {
        let public = Storage::open(path)?;
        for source in ["aramkit", "cdragon"] {
            db.save_meta_snapshot(&public.load_latest_meta_snapshot(source)?.unwrap())?;
        }
    } else {
        let meta = sync::fixture();
        db.save_meta_snapshot(&meta)?;
    }
    let mut app = Dashboard::load(db, String::new())?;
    assert!(app.games.is_empty());
    for width in [720, 960] {
        for dark in [false, true] {
            app.page = 2;
            app.hero = 0;
            app.mode = if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            let mut ctx = cpui::Context::new(palette(dark));
            ctx.set_themes(palette(false), palette(true));
            ctx.set_appearance(app.mode);
            let mut buf = cpui::Offscreen::new(width as f32, 680., 1.25)?;
            for stage in ["empty", "list", "detail", "back"] {
                if stage == "list" {
                    app.page = 0;
                }
                for _ in 0..if stage == "empty" { 1 } else { 3 } {
                    ctx.frame(&mut buf, &mut app);
                }
                let tree = ctx.accessibility();
                let labels: Vec<_> = tree
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect();
                assert!(
                    !labels
                        .iter()
                        .any(|l| l.contains("演示") || l.contains("近场胜率"))
                );
                if let Some(dir) = std::env::var_os("CLEAN_UI_QA") {
                    std::fs::write(
                        std::path::Path::new(&dir).join(format!("{width}-{dark}-{stage}.rgb")),
                        buf.snapshot()
                            .pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                            .collect::<Vec<_>>(),
                    )?;
                }
                if stage == "empty" {
                    assert!(labels.contains(&"暂无本地战绩"), "{labels:?}");
                    continue;
                }
                if stage == "back" {
                    assert!(!app.hero_detail && app.hero == 1 && labels.contains(&"排名"));
                    continue;
                }
                let target = if stage == "detail" {
                    assert!(app.hero_detail && app.hero == 1);
                    "返回英雄列表".to_string()
                } else {
                    app.names("champion", &[app.band_rows()[1].id])
                };
                let r = tree
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        (n.label().or(n.value()) == Some(&target))
                            .then(|| n.bounds())
                            .flatten()
                    })
                    .expect(&target);
                assert!(r.x1 <= width as f64 && r.y1 <= 680.);
                ctx.input.pointer =
                    Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut app);
                ctx.input.down = false;
                ctx.input.released = true;
                ctx.frame(&mut buf, &mut app);
            }
        }
    }
    assert_eq!(app.db.db_stats()?.0, 0);
    Ok(())
}

#[test]
fn pick_context_does_not_open_archive() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    app.page = 1;
    let roster = app.games[0].clone();
    let mut old = MatchRecord::default();
    old.participants.push(ParticipantRecord {
        champion_id: 7,
        ..Default::default()
    });
    app.apply_events([BridgeEvent::Live((old, 1))]);
    assert!(app.live.is_some());
    app.apply_events([BridgeEvent::Live(Default::default())]);
    app.with_pick_key(Dashboard::tick_assist);
    assert!(app.live.is_none() && app.bench.is_empty());
    let mut ctx = cpui::Context::new(palette(false));
    let mut buf = cpui::Offscreen::new(960., 720., 1.)?;
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut app);
    }
    let id = format!("#{}", app.games[app.index].game_id);
    assert!(
        !ctx.accessibility()
            .nodes
            .iter()
            .any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(&id)))
    );
    app.apply_events([BridgeEvent::Live((roster.clone(), 2))]);
    app.with_pick_key(Dashboard::tick_assist);
    assert_eq!(app.live, Some(roster));
    assert_eq!(app.live_frame, 2);
    Ok(())
}

#[test]
fn revoke_live_on_account_change() -> Result<()> {
    for next in ["", "other"] {
        let mut app = Dashboard::demo_fixture()?;
        app.apply_events([
            BridgeEvent::Account("owner".into()),
            BridgeEvent::Live((app.games[0].clone(), 7)),
        ]);
        app.live_focus = Some(("owner".into(), "TEST".into(), 1, "public".into()));
        app.roster_names = true;
        app.bench.push(1);
        app.pinned = Some(1);
        app.apply_events([BridgeEvent::Account(next.into())]);
        assert!(app.live.is_none() && app.live_focus.is_none());
        assert!(app.bench.is_empty() && app.pinned.is_none());
        assert!(!app.roster_names && app.live_frame == 0);
    }
    Ok(())
}
