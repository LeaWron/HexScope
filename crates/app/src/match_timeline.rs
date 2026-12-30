use core_model::timeline::{self, Timeline};
use league_bridge::{TimelineError, TimelineQuery};

#[derive(Default, PartialEq)]
struct TimelineScope {
    platform: String,
    game: i64,
    viewer: String,
    source: String,
    roster: Vec<(String, String, String, i64, i64, i64, bool)>,
    account: String,
    region: Option<String>,
    verified: bool,
    history: bool,
}
enum CacheIssue { Database, Encoding }
type PerksById = std::collections::HashMap<String, Vec<i64>>;
#[derive(Default)]
pub(super) struct MatchTimeline {
    cache_issue: Option<CacheIssue>,
    order: Vec<String>,
    skipped_frames: Option<usize>,
    #[cfg(test)]
    synthetic_details: Option<String>,
    event_filter: EventFilter,
    scope: Option<TimelineScope>,
    visible: bool,
    focus: usize,
    summary: Option<std::sync::Arc<str>>,
    perks: PerksById,
    data: Option<Timeline>,
    query: Option<TimelineQuery>,
    parsing: Option<std::sync::mpsc::Receiver<(Option<(Timeline, usize)>, PerksById)>>,
    error: Option<TimelineError>,
}
impl MatchTimeline {
    fn parse(&mut self, m: &MatchRecord, remote: Option<String>) {
        let m = m.clone();
        let summary = self.summary.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.parsing = Some(rx);
        std::thread::spawn(move || {
            let raw = remote.as_deref().or(summary.as_deref()).unwrap_or_default();
            let data = timeline::parse_with_coverage(&m, raw, remote.as_ref().and(summary.as_deref()));
            let perks = if remote.is_none() {
                m.participants
                    .iter()
                    .map(|p| (p.puuid.clone(), timeline::perks(raw, &p.puuid)))
                    .collect()
            } else {
                PerksById::new()
            };
            let _ = tx.send((data, perks));
        });
    }
    fn can_load_own(&self, app: &Dashboard, m: &MatchRecord) -> bool {
        self.summary.is_some()
            && m.source == "sgp"
            && m.game_id > 0
            && app.timeline_account(m).is_some_and(|id| {
                self.scope.as_ref().is_some_and(|s| s.viewer == id)
                    && m.participants
                        .iter()
                        .any(|p| p.puuid == id && core_model::same_platform(&p.platform_id, &m.platform_id) && league_bridge::public_identity(id, &p.riot_name))
            })
    }
    fn request(&mut self, app: &Dashboard, m: &MatchRecord, clicked: bool) {
        if !app.automation.history && !(clicked && self.can_load_own(app, m)) {
            return;
        }
        #[cfg(test)]
        if let Some(raw) = self.synthetic_details.take() {
            self.parse(m, Some(raw));
            return;
        }
        self.error = None;
        self.query = None;
        if let (Some(w), Some(account)) = (&app.worker, app.timeline_account(m)) {
            let query = if app.automation.history {
                w.match_timeline(account, m)
            } else {
                w.load_own_timeline(account, m)
            };
            match query {
                Ok(q) => self.query = Some(q),
                Err(e) => self.error = Some(e),
            }
        }
    }
    fn update(&mut self, app: &Dashboard, m: &MatchRecord, p: &P) {
        let order: Vec<_> = m.participants.iter().map(|q| q.puuid.clone()).collect();
        let mut roster: Vec<_> = m.participants.iter().map(|q| (
            q.puuid.clone(), q.platform_id.clone(), q.riot_name.clone(), q.game_id,
            q.team_id, q.champion_id, q.excluded_from_analysis
        )).collect();
        roster.sort_unstable();
        let key = TimelineScope {
            platform: m.platform_id.clone(),
            game: m.game_id,
            viewer: p.puuid.clone(),
            source: m.source.clone(),
            roster,
            account: app.account.clone(),
            region: app.connected.as_ref().map(|c| c.region.clone()),
            verified: app.sidebar_verified,
            history: app.automation.history,
        };
        if self.scope.as_ref() != Some(&key) {
            *self = Self {
                scope: Some(key),
                focus: m
                    .participants
                    .iter()
                    .position(|a| std::ptr::eq(a, p))
                    .unwrap_or_default(),
                ..Default::default()
            };
            self.summary = match app.db.raw(&m.platform_id, m.game_id) {
                Ok(None) => None,
                Ok(Some(bytes)) => match String::from_utf8(bytes) {
                    Ok(raw) => Some(raw.into()),
                    Err(_) => {
                        self.cache_issue = Some(CacheIssue::Encoding);
                        eprintln!("时间线缓存 UTF-8 编码无效");
                        None
                    }
                },
                Err(e) => {
                    self.cache_issue = Some(CacheIssue::Database);
                    eprintln!("时间线缓存读取或解压失败 {e}");
                    None
                }
            };
            if self.summary.is_some() {
                self.parse(m, None)
            } else {
                self.request(app, m, false)
            }
        } else if self.order != order {
            self.focus = self.order.get(self.focus)
                .and_then(|id| order.iter().position(|v| v == id))
                .or_else(|| order.iter().position(|v| v == &p.puuid))
                .unwrap_or_default();
        }
        self.order = order;
        self.visible = true;
        if self.query.as_ref().is_some_and(|q| !q.valid()) {
            self.query = None;
            self.parsing = None;
            self.data = None;
            self.error = Some(TimelineError::Forbidden);
            return;
        }
        if let Some(rx) = &self.parsing {
            match rx.try_recv() {
                Ok((data, perks)) => {
                    self.parsing = None;
                    (self.data, self.skipped_frames) = data.unzip();
                    if self.query.is_none() {
                        self.perks = perks;
                        if self.data.is_none() {
                            self.request(app, m, false)
                        }
                    } else if self.data.is_none() {
                        self.error = Some(TimelineError::Invalid)
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.parsing = None;
                    self.error = Some(TimelineError::Failed)
                }
                _ => (),
            }
        } else if self.data.is_none()
            && self.error.is_none()
            && let Some(result) = self.query.as_mut().and_then(|q| q.poll())
        {
            match result {
                Ok(raw) => self.parse(m, Some(raw)),
                Err(e) => self.error = Some(e),
            }
        }
    }
    fn status(&mut self, ui: &mut Ui, app: &Dashboard, m: &MatchRecord) {
        if self.data.is_some() {
            if let Some(n) = self.skipped_frames.filter(|&n| n > 0) {
                ui.text(format!("时间线跳过 {n} 个损坏帧")).muted();
            }
            return;
        }
        if self.parsing.is_some() || self.query.is_some() && self.error.is_none() {
            ui.text("正在加载时间线…").muted();
            ui.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        ui.row().items_center().gap(12).children(|ui| {
            if app.page != 5 || self.error.is_some() {
                ui.text(match self.error {
                    Some(TimelineError::Forbidden) => "当前账号无法查看时间线",
                    Some(TimelineError::Busy) => "查询繁忙",
                    Some(TimelineError::Failed) => "时间线加载失败",
                    _ => match self.cache_issue {
                        Some(CacheIssue::Database) => "时间线缓存读取失败，请重新加载",
                        Some(CacheIssue::Encoding) => "时间线缓存编码错误，请重新加载",
                        None => "暂无时间线",
                    },
                })
                .muted();
            }
            let available = app.worker.is_some();
            #[cfg(test)]
            let available = available || self.synthetic_details.is_some();
            if available
                && app.timeline_account(m).is_some()
                && self.error != Some(TimelineError::Forbidden)
                && (app.automation.history || self.can_load_own(app, m))
                && ui
                    .button(if !app.automation.history {
                        "加载本局明细"
                    } else if self.error.is_some() {
                        "重试"
                    } else {
                        "加载时间线"
                    })
                    .clicked()
            {
                self.request(app, m, true);
                ui.request_repaint_after(std::time::Duration::from_millis(50));
            }
        });
    }
}

#[test]
fn timeline_reorder_and_corrupt_cache() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    let mut m = app.games[0].clone();
    m.game_id = 88502;
    m.participants.truncate(3);
    for (i, p) in m.participants.iter_mut().enumerate() {
        p.puuid = format!("fixture-{i}");
        p.game_id = m.game_id;
    }
    app.db.upsert_match(&m, Some(&[0xff]))?;
    let mut state = MatchTimeline::default();
    state.update(&app, &m, &m.participants[0]);
    assert!(matches!(state.cache_issue, Some(CacheIssue::Encoding)));
    assert!(state.parsing.is_none() && state.summary.is_none());
    state.focus = 1;
    state.data = Some(Timeline::default());
    m.participants.swap(1, 2);
    state.update(&app, &m, &m.participants[0]);
    assert_eq!(state.focus, 2);
    assert!(state.data.is_some());
    m.participants[2].team_id += 1;
    state.update(&app, &m, &m.participants[0]);
    assert!(state.data.is_none());
    Ok(())
}

#[test]
fn match_build_archive_scope() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    let mut m = app.games[0].clone();
    m.platform_id = "TEST".into();
    m.game_id = 42;
    m.participants.truncate(1);
    m.participants[0].puuid = "fixture".into();
    let raw=br#"{"json":{"gameId":42,"platformId":"TEST","participants":[{"participantId":7,"puuid":"fixture"}],"frames":[{"events":[{"type":"ITEM_PURCHASED","participantId":7,"timestamp":999,"itemId":1001}]}]}}"#;
    app.db.upsert_match(&m, Some(raw))?;
    let mut state = MatchTimeline::default();
    for _ in 0..100 {
        state.update(&app, &m, &m.participants[0]);
        if state.parsing.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let t = state.data.as_ref().unwrap();
    assert_eq!(t.player_id("fixture"), Some(7));
    assert_eq!(t.events[0].item, Some(1001));
    m.platform_id = "OTHER".into();
    state.update(&app, &m, &m.participants[0]);
    assert!(state.data.is_none() && state.summary.is_none());
    Ok(())
}

#[test]
fn manual_details_click_offscreen() -> Result<()> {
    struct View(Dashboard, MatchRecord, MatchTimeline);
    impl App for View {
        fn ui(&mut self, ui: &mut Ui) {
            self.2.update(&self.0, &self.1, &self.1.participants[0]);
            self.2.status(ui, &self.0, &self.1);
        }
    }
    let mut app = Dashboard::demo_fixture()?;
    assert!(!app.automation.history && app.automation.archive);
    app.account = "fixture".into();
    app.sidebar_verified = true;
    app.connected = Some(crate::sidebar::Card::new(
        &app.db,
        "HN1".into(),
        "Player".into(),
        "fixture",
    ));
    let raw=br#"{"gameId":7,"participants":[{"participantId":1,"puuid":"fixture","riotIdGameName":"Player"}]}"#;
    let m = league_bridge::parse_sgp_match_json("HN1", raw)?;
    app.db.upsert_match(&m, Some(raw))?;
    let mut view = View(app, m, Default::default());
    view.2.update(&view.0, &view.1, &view.1.participants[0]);
    view.2.synthetic_details=Some(r#"{"gameId":7,"frames":[{"events":[{"type":"ITEM_PURCHASED","timestamp":1000,"participantId":1,"itemId":1001}]}]}"#.into());
    let mut buf = cpui::Offscreen::new(640., 240., 1.)?;
    let mut ctx = cpui::Context::new(palette(false));
    for _ in 0..10 {
        ctx.frame(&mut buf, &mut view);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(view.2.synthetic_details.is_some() && view.2.data.is_none());
    let r = ctx
        .accessibility()
        .nodes
        .iter()
        .find_map(|(_, n)| {
            (n.label().or(n.value()) == Some("加载本局明细"))
                .then(|| n.bounds())
                .flatten()
        })
        .unwrap();
    ctx.input.pointer = Some(((r.x0 + r.x1) as f32 / 2., (r.y0 + r.y1) as f32 / 2.));
    ctx.frame(&mut buf, &mut view);
    ctx.input.down = true;
    ctx.input.pressed = true;
    ctx.frame(&mut buf, &mut view);
    ctx.input.down = false;
    ctx.input.released = true;
    for _ in 0..100 {
        ctx.frame(&mut buf, &mut view);
        if view.2.data.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(view.2.data.as_ref().unwrap().player_id("fixture"), Some(1));
    assert!(!view.0.automation.history);
    Ok(())
}
