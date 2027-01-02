#[path = "choice_loadout.rs"]
mod loadout;
#[path = "choice_session.rs"]
pub(crate) mod session;
#[path = "choice_window.rs"]
mod window;
use super::{
    ChampionMeta, Dashboard, MetaSnapshot, Ui,
    choice_vision::{Choice, Matcher, Rejection, Tracker, hit},
    metaui,
};
use league_bridge::PickLease;
use overlay_ocr::screen::{Hint, OcrLine, Screen};
use session::{Controls, Session};
use std::{
    sync::{Arc, Mutex, Weak, mpsc},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Assist {
    rates: session::rates::Rates,
    shop: loadout::Options,
    style: overlay_ocr::companion::GameStyle,
    // Cleared on either snapshot replacement. Ownership, round and cards
    // remain live inputs and are never cached.
    catalog: std::cell::OnceCell<Arc<MetaSnapshot>>,
    preview: std::cell::RefCell<Option<(i64, usize, metaui::tactics::Context)>>,
    enabled: bool,
    controls: Controls,
    job: Option<Arc<Job>>,
    tx: Option<mpsc::SyncSender<Work>>,
    status: &'static str,
    retry: Option<Instant>,
}
impl Drop for Assist {
    fn drop(&mut self) {
        self.reset()
    }
}
struct Job {
    band: usize,

    me: String,
    patch: String,
    // Serialize our own lease probes: PickLease intentionally fails closed on contention.
    probe: Mutex<()>,
    lease: PickLease,
    session: Arc<Mutex<Session>>,
    stopped: std::sync::atomic::AtomicBool,
    view: Mutex<View>,
}
impl Job {
    fn new(lease: PickLease, me: String, patch: String, band: usize) -> Arc<Self> {
        Arc::new(Self {
            band,

            me,
            patch,
            lease,
            probe: Mutex::new(()),
            session: Default::default(),
            stopped: Default::default(),
            view: Mutex::new(View {
                status: "等待候选",
                ..Default::default()
            }),
        })
    }
    fn cancel(&self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Release);
        self.session.lock().unwrap().close();
    }
    fn current(&self) -> bool {
        let _probe = self.probe.lock().unwrap();
        !self.stopped.load(std::sync::atomic::Ordering::Acquire) && self.lease.current()
    }
}
#[derive(Default, Clone)]
struct View {
    evidence: session::pick::Evidence,
    status: &'static str,
    last_ids: Vec<i64>,
    // Scoped to this job. Alt-Tab hides live choices but should not erase
    // the last useful diagnosis before the user can open settings.
    last_issue: Option<&'static str>,
}
// Only the dashboard holds a strong reference between polls. Closing,
// resetting or refreshing statistics revokes outstanding OCR results.
struct Work {
    icons: crate::icons::HudIconProvider,
    job: Weak<Job>,
    context: metaui::tactics::Context,
    title: String,
    items: std::collections::HashMap<i64, String>,
    session: Arc<Mutex<Session>>,
    dict: MetaSnapshot,
}
const KEY: &str = "choice_assist_enabled";

impl Assist {
    pub(super) fn load(db: &crate::Storage) -> Self {
        let mut assist = Self::default();
        assist.shop = loadout::Options::load(db);
        assist.style = window::load(db);
        #[cfg(windows)]
        overlay_ocr::companion::Hud::set_game_style(assist.style);
        assist.enabled = matches!(db.setting(KEY), Ok(Some(value)) if value == "1");
        assist
    }

    pub(super) fn reset(&mut self) {
        self.catalog.take();
        self.preview.get_mut().take();
        self.clear_choices();
        self.rates.clear();
    }
    fn clear_choices(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel();
        }
        self.controls = Controls::default();
        self.retry = None;
        self.status = "正在同步对局";
    }
    fn start(
        &mut self,
        journal: Option<session::Journal>,
        network: Option<meta_data::DataNetwork>,
        me: String,
        band: usize,
        context: metaui::tactics::Context,
        book: Option<session::rates::RateBook>,
        lease: PickLease,
        h: &ChampionMeta,
        dict: &MetaSnapshot,
        stats: &MetaSnapshot,
        title: String,
        items: std::collections::HashMap<i64, String>,
    ) {
        self.retry = Some(Instant::now() + Duration::from_secs(1));
        let job = Job::new(lease, me, dict.patch_version.clone(), band);
        job.session.lock().unwrap().set_shop(self.shop);
        job.session.lock().unwrap().book = book;
        let mut names = MetaSnapshot::default();
        let belongs = crate::choice_vision::mode_filter(
            stats
                .assets
                .iter()
                .filter(|a| a.id > 0 && a.icon.starts_with("augment/"))
                .map(|a| (a.id, a.name.as_str())),
        );

        names.assets = dict
            .assets
            .iter()
            .filter(|a| a.id > 0 && a.icon.starts_with("augment/") && belongs(a.id, &a.name))
            .cloned()
            .collect();
        if let Some(journal) = journal { job.session.lock().unwrap().restore_track(journal,&names); }
        job.session.lock().unwrap().prepare_search(&names, h);
        if names.assets.is_empty() {
            self.status = "缺少可用词典或统计，请同步数据";
            return;
        }
        if self.tx.is_none() {
            let (tx, rx) = mpsc::sync_channel::<Work>(1);
            if std::thread::Builder::new()
                .name("choice-reader".into())
                .spawn(move || {
                    for work in rx {
                        work.run();
                    }
                })
                .is_err()
            {
                self.status = "识别不可用，请手动补录";
                return;
            }
            self.tx = Some(tx)
        }
        let work = Work {
            icons: crate::icons::HudIconProvider::new(dict, network),
            job: Arc::downgrade(&job),
            context,
            title,
            items,
            session: job.session.clone(),
            dict: names,
        };
        match self.tx.as_ref().unwrap().try_send(work) {
            Ok(()) => {
                self.retry = None;
                self.job = Some(job)
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.tx = None;
                self.status = "识别不可用，请手动补录"
            }
            Err(_) => self.status = "正在重置",
        }
    }
}
#[cfg(test)]
fn hints(h: &ChampionMeta, d: &MetaSnapshot, cards: &[Choice]) -> Vec<Hint> {
    let ids = cards.iter().map(|c| c.id).collect::<Vec<_>>();
    let mut stats = MetaSnapshot::default();
    stats.patch_version = "16.24".into();
    stats.champions.push(h.clone());
    let mut dict = d.clone();
    dict.patch_version = stats.patch_version.clone();
    let ctx = metaui::tactics::Context::new(&stats.champions[0], &dict, &stats);
    Work::format_bars(cards, ctx.advise(&ids, &[], None, None), &ctx, None)
}
struct Reader {
    matcher: Matcher,
    tracker: Tracker,
    view: View,
}
impl Reader {
    #[cfg(test)]
    fn read(&mut self, now: Duration, lines: Result<Vec<OcrLine>, String>) -> Option<&[Choice]> {
        self.read_band(now, lines.map(|v| (v, 1., false)))
    }
    fn read_band(
        &mut self,
        now: Duration,
        lines: Result<(Vec<OcrLine>, f32, bool), String>,
    ) -> Option<&[Choice]> {
        self.view.evidence = Default::default();
        self.view.last_ids.clear();
        let (frame, scale, exact) = match lines {
            Ok((lines, scale, exact)) => {
                let result = self.matcher.classify(&lines, scale);
                let unknown = matches!(result, Err(Rejection::UnknownTitle));
                let cards = result.ok();
                if lines.is_empty() {
                    self.tracker.reset();
                    self.view.evidence = session::pick::Evidence::Empty
                } else if let Some(row) = &cards
                    && row.iter().all(|c| c.id > 0)
                {
                    self.view.evidence =
                        session::pick::Evidence::Candidate(row.iter().map(|c| c.id).collect())
                }
                self.view.status = if cards.is_some() {
                    "正在确认候选"
                } else if lines.is_empty() {
                    "等待候选"
                } else {
                    let issue = if unknown {
                        "卡名未匹配，请同步词典"
                    } else {
                        "未确认选卡布局"
                    };
                    self.view.last_issue = Some(issue);
                    issue
                };
                (cards, scale, exact)
            }
            Err(err) if err == "未读齐卡名" => {
                self.view.status = "已定位选卡，未读齐卡名";
                self.view.last_issue = Some(self.view.status);
                self.view.evidence = session::pick::Evidence::Unread;
                let cards = self.tracker.miss(now)?;
                self.view.last_ids = cards.iter().map(|c| c.id).collect();
                return Some(cards);
            }
            Err(err) => {
                self.tracker.reset();
                self.view.status = match err.as_str() {
                    "未检测到前台游戏窗口" => "游戏不在前台，切回游戏继续识别",
                    "识别结果已过期" => "等待新画面",
                    "客户区截图失败" => "截图失败，请移开遮挡或切换无边框",
                    "游戏画面不可用" => "截图失败，画面过暗，请切换无边框",
                    "游戏窗口尺寸不支持" => "截图失败，请调整游戏分辨率",
                    "缺少识别运行库，请手动修复安装" => {
                        "识别不可用，缺少运行库，请修复安装或手动补录"
                    }
                    "识别运行库校验失败，请手动修复 x64 安装" => {
                        "识别不可用，运行库校验失败，请修复安装或手动补录"
                    }
                    "运行库加载失败，请手动修复 x64 安装及 VC++ 运行库" => {
                        "识别不可用，请检查 VC++ 运行库或手动补录"
                    }
                    "模型输出与字典不匹配" => "识别不可用，模型与字典不匹配，请手动补录",
                    "识别组件异常，请手动修复安装" => {
                        "识别不可用，模型组件异常，请修复安装或手动补录"
                    }
                    _ => "识别不可用，请手动补录",
                };
                if !matches!(err.as_str(), "未检测到前台游戏窗口" | "识别结果已过期")
                {
                    self.view.last_issue = Some(self.view.status);
                }
                return None;
            }
        };
        let incomplete = frame.as_ref().is_none_or(|row| row.iter().any(|c| c.id == 0));
        let cards = self.tracker.update_scaled(now, frame, scale, exact)?;
        self.view.last_ids = cards.iter().map(|c| c.id).collect();
        if incomplete && !self.view.last_ids.contains(&0) {
            return Some(cards);
        }
        self.view.last_issue = None;
        self.view.status = if self.view.last_ids.contains(&0) {
            "部分识别"
        } else {
            self.view.evidence = session::pick::Evidence::Stable(cards.to_vec());
            "已识别"
        };
        Some(cards)
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        if let Some(job) = self.job.upgrade() {
            job.stopped
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }
}
fn matches_patch(build: &str, patch: &str) -> bool {
    crate::pairs::version(build, patch)
}

// Keep the derived catalog local to this snapshot. Never copy Kit statistics
// into the dictionary or persist a merged snapshot as a CDragon download.
fn recognition_catalog(stats: &MetaSnapshot, dict: &MetaSnapshot) -> MetaSnapshot {
    let valid = |a: &core_model::Asset| {
        a.id > 0 && a.icon.starts_with("augment/") && !a.name.trim().is_empty()
    };
    let current =
        dict.source == "cdragon" && matches_patch(&dict.patch_version, &stats.patch_version);
    let base = if current && dict.assets.iter().any(valid) {
        dict
    } else {
        stats
    };
    let mut out = MetaSnapshot {
        patch_version: base.patch_version.clone(),
        source: base.source.clone(),
        ..Default::default()
    };
    if current {
        out.assets.extend(
            dict.assets
                .iter()
                .filter(|a| valid(a) || a.icon.starts_with("item/"))
                .cloned(),
        );
    }
    if stats.source == "aramkit" {
        let present = out
            .assets
            .iter()
            .filter(|a| valid(a))
            .map(|a| a.id)
            .collect::<std::collections::HashSet<_>>();
        out.assets.extend(
            stats
                .assets
                .iter()
                .filter(|a| {
                    (valid(a) && !present.contains(&a.id))
                        || (!current && a.icon.starts_with("item/"))
                })
                .cloned(),
        );
    }
    out
}

impl Dashboard {
    fn recognition_cards(&self) -> Arc<MetaSnapshot> {
        self.assist
            .catalog
            .get_or_init(|| Arc::new(recognition_catalog(&self.meta, &self.dict)))
            .clone()
    }
}

fn local_titles<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    // Keep names containing game punctuation, digits or mixed scripts.
    let mut seen = std::collections::HashSet::new();
    names
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|&s| seen.insert(s))
        .map(str::to_owned)
        .collect()
}

impl Work {
    fn valid(&self) -> bool {
        self.job.upgrade().is_some_and(|j| {
            if j.current() {
                true
            } else {
                j.stopped.store(true, std::sync::atomic::Ordering::Release);
                false
            }
        })
    }
    fn run(self) {
        if !self.valid() {
            return;
        }
        // A context owns its vocabulary and capture target, including across retries.
        let mut screen = Screen::new();
        let entries = self.dict.assets.iter().map(|a| (a.id, a.name.as_str()));
        let titles = local_titles(entries.clone().map(|(_, name)| name));
        let reader = Reader {
            matcher: Matcher::new(entries),
            tracker: Tracker::default(),
            view: Default::default(),
        };
        let sample = std::cell::Cell::new(None);
        let active = std::cell::Cell::new(false);
        std::thread::scope(|scope| {
            #[cfg(windows)]
            {
                let hints = screen.hint_events();
                scope.spawn(|| self.watch_clicks(hints));
            }
            scope.spawn(|| self.heartbeat());
            screen.set_titles(&titles);
            poll(
                &mut screen,
                reader,
                |cards| self.bars(cards),
                || self.valid(),
                |screen| {
                    let observed = session::focus(screen);
                    let win = observed.window();
                    let rev = {
                        let mut session = self.session.lock().unwrap();
                        if win.is_none() {
                            session.observe_shop(None);
                            session.observe_focus(observed);
                            sample.set(None);
                            return Err("未检测到前台游戏窗口".into());
                        }

                        session.transition(win);
                        session.revision
                    };
                    let previous = sample.replace(win.map(|w| (Instant::now(), w, rev)));
                    if let Some((_, old, version)) = previous
                        && (Some(old) != win || rev != version)
                    {
                        self.session.lock().unwrap().observe_shop(None);
                        return Err("识别结果已过期".into());
                    }
                    let lines = screen.capture_band();
                    let mut session = self.session.lock().unwrap();
                    let current = session::focus(screen);
                    if win != current.window() {
                        session.observe_focus(current);
                    }
                    if win != current.window() || rev != session.revision
                        || sample.get().is_none_or(|(at, _, _)| at.elapsed() >= overlay_ocr::CHOICE_TTL)
                    {
                        session.observe_shop(None);
                        return Err("识别结果已过期".into());
                    }
                    session.observe_band(screen.shop_open(), lines, screen.exact_trio())
                },
                |screen, bars| match bars {
                    Some(bars) => {
                        let valid = |screen: &Screen| {
                            sample.get().is_some_and(|(at, w, r)| {
                                at.elapsed() < overlay_ocr::CHOICE_TTL
                                    && session::foreground(screen) == Some(w)
                                    && self.session.lock().unwrap().revision == r
                            })
                        };
                        // Failure to draw an optional per-card bar must not erase
                        // a valid choice from the independent recommendation HUD.
                        let ok = valid(screen)
                            && match screen.present(bars) {
                                Ok(()) => true,
                                Err(e) => e == "浮条显示失败",
                            }
                            && valid(screen);
                        active.set(ok);
                        ok
                    }
                    // Hide pending hints until the next stable frame.
                    None => {
                        active.set(false);
                        screen.present(&[]).is_ok()
                    }
                },
                |view| {
                    if let Some(job) = self.job.upgrade() {
                        let mut session = job.session.lock().unwrap();
                        if !job.current() {
                            return;
                        }
                        let next_offer = sample
                            .get()
                            .filter(|(_, _, r)| active.get() && *r == session.revision)
                            .map(|(t, w, _)| (t, w, view.last_ids.clone()));
                        session.update_offer(next_offer);
                        session.evidence(&self.dict, sample.get(), &view.evidence);
                        if self.context.compatible {
                            session.snapshot(&self.dict);
                            session.remember();
                        }
                        let mut next = view.clone();
                        if session.live.is_none() && !next.last_ids.is_empty() {
                            next = View {
                                status: "等待新画面",
                                ..Default::default()
                            };
                        }
                        let mut view = job.view.lock().unwrap();
                        if view.status != next.status
                            || view.last_issue != next.last_issue
                            || view.last_ids != next.last_ids
                        {
                            session.wake_hud();
                        }
                        *view = next;
                    }
                },
            );
        });
    }
}

// Shop edges still need the normal capture cadence when the OCR engine fails.
fn poll_delay(elapsed: Duration) -> Duration {
    Duration::from_millis(80).saturating_sub(elapsed)
}

#[test]
fn polling_includes_capture_time() {
    assert_eq!(poll_delay(Duration::from_millis(30)).as_millis(), 50);
    assert!(poll_delay(Duration::from_millis(90)).is_zero());
}

fn poll<S>(
    screen: &mut S,
    mut reader: Reader,
    mut labels: impl FnMut(&[Choice]) -> Vec<Hint>,
    valid: impl Fn() -> bool,
    mut capture: impl FnMut(&mut S) -> Result<(Vec<OcrLine>, f32, bool), String>,
    mut render: impl FnMut(&mut S, Option<&[Hint]>) -> bool,
    mut publish: impl FnMut(&View),
) {
    let start = Instant::now();
    'poll: while valid() {
        let at = start.elapsed();
        let lines = capture(screen);
        if !valid() {
            break;
        }
        let bars = reader.read_band(at, lines).map(&mut labels);
        if !valid() {
            break;
        }
        match bars {
            Some(bars) if reader.tracker.visible(start.elapsed()).is_some() => {
                if !render(screen, Some(&bars)) {
                    render(screen, None);
                    reader.tracker.reset();
                    reader.view.last_ids.clear();
                    reader.view.status = "等待新画面";
                }
            }
            _ => {
                render(screen, None);
                reader.view.last_ids.clear();
            }
        }
        if !valid() {
            break;
        }
        publish(&reader.view);
        let mut delay = poll_delay(start.elapsed() - at);
        while !delay.is_zero() {
            let slice = delay.min(Duration::from_millis(40));
            std::thread::sleep(slice);
            delay -= slice;
            if !valid() {
                break 'poll;
            }
        }
    }
    render(screen, None);
    publish(&View::default());
}
impl Dashboard {
    pub(super) fn choice_advice(
        &self,
        h: &ChampionMeta,
        ids: &[i64],
        live: bool,
    ) -> metaui::tactics::Advice {
        let cards = &*self.recognition_cards();
        let band = self.band;
        let mut current = self.assist.preview.borrow_mut();
        if current
            .as_ref()
            .is_none_or(|(id, b, _)| (*id, *b) != (h.id, band))
        {
            *current = Some((
                h.id,
                band,
                metaui::tactics::Context::new(h, cards, &self.meta),
            ));
        }
        let ctx = &current.as_ref().unwrap().2;
        if live
            && self.assist.enabled
            && self.sidebar_verified
            && let Some(j) = self.assist.job.as_ref()
            && self.connected.as_ref().is_some_and(|c| c.name == j.me)
            && j.band == self.band
            && j.patch == cards.patch_version
            && ctx.compatible
            && j.current()
            && j.lease.hero() == h.id
        {
            return j.session.lock().unwrap().advice(ctx, ids);
        }
        ctx.advise(ids, &[], None, None)
    }
    pub(super) fn bound_hero(&self) -> Option<usize> {
        if !self.assist.enabled || !self.sidebar_verified || self.connected.is_none() {
            return None;
        }
        // The verified champion is available even while the OCR dictionary loads.
        let worker = self.worker.as_ref()?;
        let local = worker.local_pick_key(&self.account);
        let (game, frame) = match &local {
            Some(key) => (key, 0),
            None => (self.live.as_ref()?, self.live_frame),
        };
        let lease = worker.pick_lease(&self.account, game, frame)?;
        self.assist_index(lease.hero())
    }

    fn assist_index(&self, hero: i64) -> Option<usize> {
        let mut rows = self
            .band_rows()
            .iter()
            .enumerate()
            .filter(|(_, h)| h.id == hero);
        let (index, _) = rows.next()?;
        rows.next().is_none().then_some(index)
    }

    pub(super) fn tick_assist(&mut self) {
        // The overlay publishes a final position on release. Persist on the
        // UI thread, also while the dashboard is minimized to the tray.
        #[cfg(windows)]
        self.save_game_window(overlay_ocr::companion::Hud::game_style());
        self.tick_choices();
    }
    fn tick_choices(&mut self) {
        if !self.assist.enabled {
            self.assist.clear_choices();
            return;
        }
        if !self.sidebar_verified || self.connected.is_none() {
            self.assist.reset();
            self.assist.status = if self.connected.is_none() {
                "客户端未连接"
            } else {
                "正在核实本人账号"
            };
            return;
        }
        if self
            .assist
            .job
            .as_ref()
            .is_some_and(|j| j.band != self.band)
        {
            self.assist.clear_choices();
        }
        if self.assist.retry.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let cards = &*self.recognition_cards();
        if self.assist.job.as_ref().is_some_and(|j| {
            self.connected.as_ref().is_some_and(|c| c.name == j.me)
                && j.patch == cards.patch_version
                && matches_patch(&j.patch, &self.meta.patch_version)
                && j.current()
        }) {
            return;
        }
        self.assist.clear_choices();
        let Some(w) = &self.worker else {
            self.assist.status = "客户端未连接";
            return;
        };
        self.assist.status = w.pick_status();
        let Some(m) = &self.live else {
            return;
        };
        let Some(lease) = w.pick_lease(&self.account, m, self.live_frame) else {
            return;
        };
        if [&self.meta, cards]
            .iter()
            .any(|m| matches!(m.patch_version.trim(), "" | "演示"))
        {
            self.assist.status = "请先同步英雄统计与词典";
            return;
        }
        if !matches_patch(&cards.patch_version, &self.meta.patch_version) {
            self.assist.status = "词典与英雄统计版本不一致，请同步数据";
            return;
        }
        let Some(index) = self.assist_index(lease.hero()) else {
            self.assist.status = "缺少当前英雄统计，请同步数据";
            return;
        };
        if !cfg!(windows) {
            self.assist.status = "仅 Windows 支持识别";
            return;
        }
        let h = &crate::stats_rows(&self.meta, self.band)[index];
        let context = metaui::tactics::Context::new(h, cards, &self.meta);
        let items = context
            .item_ids()
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .map(|id| (id, self.item_name(id)))
            .collect();
        let book = self.assist.rates.bind(
            &self.account,
            &cards.patch_version,
            m.queue_id,
            h.id,
            m.game_id,
        );
        let journal = if m.game_id > 0 && !self.account.is_empty() && !m.platform_id.is_empty() {
            match session::Journal::open(&self.path,m,&self.account,h.id,self.augment_tracks.clone()) {
                Ok(j) => Some(j),
                Err(e) => { self.status = format!("读取质变记录失败：{e}"); None }
            }
        } else { None };
        self.assist.start(
            journal,
            self.network.saved.clone(),
            self.connected.as_ref().unwrap().name.clone(),
            self.band,
            context,
            book,
            lease,
            h,
            cards,
            &self.meta,
            self.champion_name(h.id),
            items,
        );
    }
    fn edit_choices(&mut self, index: usize, ids: &[i64]) {
        let h = &crate::stats_rows(&self.meta, self.band)[index];
        self.hero = index;
        self.hero_detail = true;
        self.page = 0;
        self.queries[0].clear();
        self.comparison.bind(h.id, self.band);
        self.comparison.section = metaui::SIMULATION;
        if !ids.is_empty() && self.comparison.set_round(h, self.band, ids).is_err() {
            self.status = "候选数据不完整，请手动补录".into();
        }
    }
    pub(super) fn in_progress(&self) -> bool {
        self.worker.as_ref().map_or_else(
            || self.live.is_some() && self.bench.is_empty(),
            |worker| worker.in_progress(),
        )
    }
    pub(super) fn idle_assist_switch(&mut self, ui: &mut Ui) {
        let mut on = self.assist.enabled;
        if ui.switch(&mut on, "局内海克斯推荐").changed() {
            if !on {
                self.assist.enabled = false;
                self.assist.reset();
            }
            match self.db.save_setting(KEY, if on { "1" } else { "0" }) {
                Ok(()) => self.assist.enabled = on,
                Err(e) => self.save_error = Some(format!("局内海克斯推荐保存失败 · {e}")),
            }
        }
    }
    pub(super) fn assist_panel(&mut self, ui: &mut Ui) {
        if !self.assist.enabled {
            return;
        }
        if ui
            .button(if self.settings_nav.ocr {
                "收起识别详情"
            } else {
                "识别详情"
            })
            .ghost()
            .clicked()
        {
            self.settings_nav.ocr ^= true;
        }
        if !self.settings_nav.ocr {
            return;
        }
        if ui.button("重置识别").clicked() {
            self.assist.reset();
        }
        let mage = self
            .assist
            .job
            .as_ref()
            .is_some_and(|j| j.session.lock().unwrap().has_mage());
        let height = if mage {
            (ui.window_size().1 - 270.).max(320.)
        } else {
            320.
        };
        ui.key((mage, self.assist.controls.show), |ui| {
            ui.scroll()
                .both_axes()
                .w_fill()
                .max_h(height)
                .gap(4)
                .children(|ui| self.assist_body(ui));
        });
    }
    fn assist_body(&mut self, ui: &mut Ui) {
        let cards = &*self.recognition_cards();
        let job = self
            .assist
            .job
            .as_ref()
            .filter(|j| j.band == self.band && j.current());
        let mut last = Vec::new();
        let view = job
            .map(|j| {
                let mut session = j.session.lock().unwrap();
                last = session.recalled(cards).to_vec();
                let mut view = j.view.lock().unwrap().clone();
                if !view.last_ids.is_empty()
                    && !session
                        .live
                        .as_ref()
                        .is_some_and(|(t, _, _)| t.elapsed() < overlay_ocr::CHOICE_TTL)
                {
                    view.last_ids.clear();
                    view.status = "等待新画面";
                }
                view
            })
            .unwrap_or_else(|| View {
                status: self.assist.status,
                ..Default::default()
            });
        let hero = job.map(|j| j.lease.hero()).or_else(|| {
            self.worker
                .as_ref()?
                .pick_lease(&self.account, self.live.as_ref()?, self.live_frame)
                .map(|l| l.hero())
        });
        let index = hero.and_then(|id| self.assist_index(id));
        if let Some(id) = hero
            && index.is_none()
        {
            ui.text(format!("{} · {}", self.champion_name(id), view.status));
            return;
        }
        if let Some(j) = job {
            if let Some(issue) = view.last_issue.filter(|&s| s != view.status) {
                ui.text(format!("上次识别 · {issue}")).muted();
            }
            self.assist.controls.panel(ui, j, cards, &last);
        }
        let (edit, import) = self.assist_results(ui, index, &view, &last);
        if let Some(i) = index {
            if edit
                || (import
                    && self.assist.job.as_ref().is_some_and(|j| {
                        j.current()
                            && j.session
                                .lock()
                                .unwrap()
                                .recalled(&self.recognition_cards())
                                == last
                    }))
            {
                self.edit_choices(i, if import { &last } else { &[] })
            }
        }
    }
    fn assist_results(
        &mut self,
        ui: &mut Ui,
        index: Option<usize>,
        view: &View,
        last: &[i64],
    ) -> (bool, bool) {
        let mut edit = false;
        let mut import = false;
        ui.row().items_center().gap(8).children(|ui| {
            ui.text(view.status);
            if let Some(i) = index {
                ui.text(format!(
                    "{} · {}",
                    self.names("champion", &[self.band_rows()[i].id]),
                    crate::BAND_NAMES[self.band]
                ));
                edit = ui.button("手动补录").clicked();
                if !last.is_empty()
                    && last.iter().all(|id| {
                        self.band_rows()[i]
                            .augments
                            .iter()
                            .filter(|a| a.id == *id)
                            .count()
                            == 1
                    })
                {
                    import = ui.button("导入上次候选").clicked();
                }
            } else if ui.button("去英雄页补录").clicked() {
                self.page = 0;
            }
        });
        if view.last_ids.is_empty() && !last.is_empty() {
            ui.text(format!("上次候选 · {}", self.names("augment", last)));
        }
        if let Some(i) = index {
            if !view.last_ids.is_empty() {
                let h = &self.band_rows()[i];
                let scores = self.choice_advice(h, &view.last_ids, true);
                ui.text("当前候选").muted();
                for &n in &scores.order {
                    let s = &scores.picks[n];
                    let id = s.id;
                    if id == 0 {
                        continue;
                    }
                    let label = s.caption();
                    let effect = &s.reason;
                    ui.text(format!(
                        "{}  {}  {label}  {effect}",
                        n + 1,
                        metaui::title(&self.recognition_cards(), id).unwrap_or("未识别")
                    ));
                }
            }
        }
        (edit, import)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn click_switch(app: &mut Dashboard) -> crate::Result<()> {
        app.page = 4;
        let mut ctx = cpui::Context::new(crate::palette(false));
        let mut buf = cpui::Offscreen::new(1100., 800., 1.)?;
        for _ in 0..3 {
            ctx.frame(&mut buf, app);
        }
        let r = ctx
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, n)| {
                (n.label().or(n.value()) == Some("局内海克斯推荐"))
                    .then(|| n.bounds())
                    .flatten()
            })
            .expect("assist switch");
        ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
        ctx.frame(&mut buf, app);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, app);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut buf, app);
        Ok(())
    }

    #[test]
    fn legacy_setting_does_not_enable_assist() -> crate::Result<()> {
        let db = crate::Storage::open(":memory:")?;
        db.save_setting("live_health_meter", "1")?;
        let mut app = Dashboard::load(db, String::new())?;
        app.tick_assist();
        assert!(!app.assist.enabled && app.assist.job.is_none());
        app.db.save_setting(KEY, "1")?;
        assert!(Assist::load(&app.db).enabled);
        Ok(())
    }
    #[test]
    fn assist_preference_restart() -> crate::Result<()> {
        let path = std::env::temp_dir().join(format!(
            "hexscope-assist-{}-{}.sqlite",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let open = || Dashboard::load(crate::Storage::open(&path)?, String::new());
        let key = "choice_assist_enabled";
        {
            let mut app = open()?;
            assert!(!app.assist.enabled);
            assert_eq!(app.db.setting(key)?, None);
            click_switch(&mut app)?;
            assert!(app.assist.enabled);
            app.assist.controls.show = true;
        }
        {
            let mut app = open()?;
            assert!(app.assist.enabled);
            assert!(!app.assist.controls.show);
            app.tick_assist();
            assert!(app.assist.job.is_none() && app.assist.tx.is_none());
            assert_eq!(app.db.setting(key)?.as_deref(), Some("1"));
            app.page = 0;
            app.on_page_change(1);
            assert!(app.assist.enabled);
            app.live = Some(Default::default());
            app.assist.controls.show = true;
            click_switch(&mut app)?;
            assert!(app.live.is_some());
            assert!(!app.assist.enabled && !app.assist.controls.show);
        }
        {
            let app = open()?;
            assert!(!app.assist.enabled);
            assert_eq!(app.db.setting(key)?.as_deref(), Some("0"));
            app.db.save_setting(key, "invalid")?;
        }
        {
            let app = open()?;
            assert!(!app.assist.enabled);
            assert_eq!(app.db.setting(key)?.as_deref(), Some("invalid"));
        }
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn offscreen_and_manual() -> crate::Result<()> {
        let mut app = Dashboard::load(crate::Storage::open(":memory:")?, String::new())?;
        app.page = 1;
        let mut ctx = cpui::Context::new(crate::palette(false));
        let mut buf = cpui::Offscreen::new(960., 720., 1.)?;
        for enabled in [false, true, false] {
            app.assist.enabled = enabled;
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut app);
            }
            assert!(!ctx.accessibility().nodes.iter().any(|(_, n)| {
                n.label()
                    .or(n.value())
                    .is_some_and(|s| s.contains("局内海克斯推荐"))
            }));
            assert!(app.assist.tx.is_none());
        }
        let ids = app.meta.champions[0]
            .augments
            .iter()
            .take(3)
            .map(|a| a.id)
            .collect::<Vec<_>>();
        app.edit_choices(0, &ids);
        assert_eq!(app.page, 0);
        assert!(app.hero_detail);
        Ok(())
    }
    #[test]
    fn recognition_catalog_uses_only_current_assets() {
        let mut kit = meta_data::sample();
        kit.source = "aramkit".into();
        kit.patch_version = "16.24".into();
        kit.kit.resource_path.clear();
        let mut dict = meta_data::dictionary();
        let mut entries = dict
            .assets
            .iter()
            .filter(|a| a.icon.starts_with("augment/"));
        let first = entries.next().unwrap().clone();
        let second = entries.next().unwrap().clone();
        kit.assets = vec![first.clone()];
        dict.assets = vec![second.clone()];
        for patch in ["演示", "16.23", "16.24.test", "16.240"] {
            dict.patch_version = patch.into();
            let out = recognition_catalog(&kit, &dict);
            assert_eq!(out.source, "aramkit");
            assert_eq!(out.assets.len(), 1);
            assert_eq!(out.assets[0].id, first.id);
        }
        dict.patch_version = "16.24.1".into();
        dict.assets.push(first.clone());
        dict.assets[1].name.clear();
        let out = recognition_catalog(&kit, &dict);
        assert_eq!(out.assets.len(), 2);
        for a in [&first, &second] {
            assert_eq!(metaui::title(&out, a.id), Some(a.name.as_str()));
        }
        dict.assets.clear();
        let out = recognition_catalog(&kit, &dict);
        assert_eq!(out.source, "aramkit");
        assert_eq!(out.assets.len(), 1);
        kit.assets.clear();
        assert!(recognition_catalog(&kit, &dict).assets.is_empty());
    }

    #[test]
    fn dictionary_build_matches_current_patch_only() {
        assert!(matches_patch("16.24.8469498", "16.24"));
        assert!(matches_patch("16.24", "16.24"));
        assert!(!matches_patch("16.24.8469498", "16.2"));
        assert!(!matches_patch("16.25", "16.24"));
    }

    #[test]
    fn titles_are_unbounded_and_context_local() {
        assert_eq!(
            local_titles([" 红叶 ", "红叶", "A2", "青云", "雪"].into_iter()),
            ["红叶", "A2", "青云", "雪"]
        );
        assert_eq!(local_titles(["ABC"].into_iter()), ["ABC"]);
        assert_eq!(
            local_titles(["升级：耀光", "属性！", "123，木头人"].into_iter()),
            ["升级：耀光", "属性！", "123，木头人"]
        );
        let names: Vec<_> = ('一'..='鿿').take(1025).map(|c| format!("白{c}")).collect();
        assert_eq!(local_titles(names.iter().map(String::as_str)), names[..]);
    }

    fn check_panels(h: &ChampionMeta, d: &MetaSnapshot, view: &View) -> crate::Result<()> {
        struct Panel(Dashboard, View);
        impl cpui::App for Panel {
            fn ui(&mut self, ui: &mut Ui) {
                assert_eq!(
                    self.0
                        .assist_results(ui, Some(0), &self.1, &self.1.last_ids),
                    (false, false)
                );
            }
        }
        let mut app = Dashboard::load(crate::Storage::open(":memory:")?, String::new())?;
        app.meta.patch_version = "16.24".into();
        app.meta.champions[0] = h.clone();
        app.dict = d.clone();
        app.dict.source = "cdragon".into();
        app.edit_choices(0, &[3, 2, 1]);
        app.dict.patch_version = app.meta.patch_version.clone();
        let mut panel = Panel(app, view.clone());
        let mut ctx = cpui::Context::new(crate::palette(false));
        let mut buf = cpui::Offscreen::new(960., 3000., 1.)?;
        let labels = |ctx: &cpui::Context| {
            ctx.accessibility()
                .nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()))
                .collect::<Vec<_>>()
                .join("\n")
        };
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut panel);
        }
        let text = labels(&ctx);
        for expected in ["导入上次候选", "已识别", "低样本", "白雪", "首选"] {
            assert!(text.contains(expected), "{text}");
        }
        let mut app = panel.0;
        for (ids, expected) in [(&[][..], "第1名 · 首选"), (&view.last_ids[..], "第3名")] {
            app.edit_choices(0, ids);
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut app);
            }
            let text = labels(&ctx);
            assert!(text.contains(expected), "{text}");
        }
        Ok(())
    }
    #[test]
    fn narrow_client_titles_and_rerolls() {
        let mut reader = Reader {
            matcher: Matcher::new([
                (1087, "台风"),
                (1316, "刃下生风"),
                (1206, "魔法转物理"),
                (1071, "更万用的瞄准镜"),
                (2116, "威能之追求"),
            ]),
            tracker: Tracker::default(),
            view: Default::default(),
        };
        let scale = 16. * 1024. / (9. * 1280.);
        let line = |text: &str, left: f32, width: f32| OcrLine {
            text: text.into(),
            x: left / 1280.,
            y: 400. / 1024.,
            width: width / 1280.,
            height: 19. / 1024.,
        };
        // Client pixel boxes from the 1280x1024 public screenshot replay.
        let three = vec![
            line("台风", 284., 39.),
            line("刃下生风", 601., 78.),
            line("魔法转物理", 926., 100.),
        ];
        let mut now = Duration::ZERO;
        let mut frame = |lines: &[OcrLine], factor| {
            now += Duration::from_millis(300);
            let cards = reader
                .read_band(now, Ok((lines.to_vec(), factor, false)))
                .map(|row| row.to_vec());
            (cards, reader.view.status, reader.view.last_issue)
        };
        let bad = frame(&three, 1.);
        assert_eq!(bad.1, "未确认选卡布局");
        assert!(bad.0.is_none());
        assert!(frame(&three, scale).0.is_none());
        assert_eq!(frame(&three, scale).0.unwrap()[0].id, 1087);

        // 368 px pitch at 1080p. Both outer titles extend beyond the old 88% crop.
        let mut four = vec![
            line("更万用的瞄准镜", 47., 140.),
            line("台风", 446., 39.),
            line("刃下生风", 775., 78.),
            line("威能之追求", 1113., 100.),
        ];
        assert!(frame(&four, scale).0.is_none());
        let cards = frame(&four, scale).0.unwrap();
        assert_eq!(cards.len(), 4);
        for i in [0, 3] {
            assert_eq!(cards[i].x, four[i].x);
            assert_eq!(cards[i].width, four[i].width);
        }
        four[1] = line("魔法转物理", 416., 100.);
        assert!(frame(&four, scale).0.is_none());
        assert_eq!(frame(&four, scale).0.unwrap()[1].id, 1206);
        four[1].text = "未知符文".into();
        let missing = frame(&four, scale);
        assert!(missing.0.is_none());
        assert_eq!(missing.1, "卡名未匹配，请同步词典");
        four[0].x = -0.001;
        let clipped = frame(&four, scale);
        assert!(clipped.0.is_none());
        assert_eq!(clipped.1, "未确认选卡布局");
        assert_eq!(clipped.2, Some(clipped.1));
    }

    #[test]
    fn synthetic_rounds() {
        let mut h = meta_data::sample().champions.remove(0);
        h.games = 1000;
        h.win_rate = 50.;
        let mut d = MetaSnapshot::default();
        let names = ["红叶", "青云", "白雪", "紫月"];
        let data = names
            .iter()
            .enumerate()
            .map(|(i, &n)| (i as i64 + 1, n))
            .collect::<Vec<_>>();
        h.augments.clear();
        for &(id, name) in &data {
            d.assets.push(core_model::Asset {
                id,
                name: name.into(),
                description: String::new(),
                icon: format!("augment/{id}"),
                summary: String::new(),
                price: None,
                rarity: None,
            });
            h.augments.push(core_model::AugmentMeta {
                id,
                games: 100,
                low_sample: false,
                win_rate: 50. + id as f64,
            });
        }
        let mut r = Reader {
            matcher: Matcher::new(data),
            tracker: Tracker::default(),
            view: Default::default(),
        };
        for (error, expected) in [
            ("识别结果已过期", "等待新画面"),
            ("游戏画面不可用", "画面过暗"),
            ("客户区截图失败", "请移开遮挡"),
            ("未读齐卡名", "已定位选卡"),
            ("缺少识别运行库，请手动修复安装", "缺少运行库"),
            ("模型输出与字典不匹配", "模型与字典不匹配"),
        ] {
            assert!(r.read(Duration::ZERO, Err(error.into())).is_none());
            assert!(r.view.status.contains(expected));
        }
        let last = r.view.status;
        assert!(
            r.read(Duration::ZERO, Err("未检测到前台游戏窗口".into()))
                .is_none()
        );
        assert_eq!(r.view.last_issue, Some(last));
        assert!(r.view.last_ids.is_empty());
        let mut time = 0;
        let mut tick = || {
            time += 300;
            Duration::from_millis(time)
        };
        for n in [3, 4] {
            let lines = || {
                Ok((0..n)
                    .rev()
                    .map(|i| OcrLine {
                        text: names[i].into(),
                        x: 0.48 + 0.19 * (i as f32 - (n - 1) as f32 / 2.),
                        y: 0.44,
                        width: 0.04,
                        height: 0.03,
                    })
                    .collect())
            };
            if n == 3 {
                h.augments[0].low_sample = true;
                let mut frames = [
                    lines(),
                    lines(),
                    Err("未检测到前台游戏窗口".into()),
                    Err("未检测到前台游戏窗口".into()),
                    Ok(vec![]),
                    lines(),
                    lines(),
                ]
                .into_iter();
                let history = std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            let alive = std::cell::Cell::new(true);
                            let mut shown = Vec::new();
                            let mut history = Vec::new();
                            poll(
                                &mut shown,
                                Reader {
                                    matcher: Matcher::new(
                                        d.assets.iter().map(|a| (a.id, a.name.as_str())),
                                    ),
                                    tracker: Tracker::default(),
                                    view: View::default(),
                                },
                                |cards| hints(&h, &d, cards),
                                || alive.get(),
                                |_| frames.next().unwrap().map(|v| (v, 1., false)),
                                |out, bars| {
                                    out.push(bars.map(|b| {
                                        b.iter().map(|x| x.text.clone()).collect::<Vec<_>>()
                                    }));
                                    true
                                },
                                |view| {
                                    history.push(view.clone());
                                    if history.len() == 7 {
                                        alive.set(false);
                                    }
                                },
                            );
                            assert_eq!(
                                shown.iter().map(Option::is_some).collect::<Vec<_>>(),
                                [false, true, false, false, false, false, true, false]
                            );
                            assert_eq!(history[2].status, "游戏不在前台，切回游戏继续识别");
                            (history, shown)
                        })
                        .join()
                        .unwrap()
                });
                check_panels(&h, &d, &history.0[1]).unwrap();
                assert_eq!(
                    history.1[1].as_ref().unwrap(),
                    &["第3名 · 可选 · 低样本", "第2名 · 次选", "第1名 · 首选"]
                );
                h.augments[0].low_sample = false;
                assert_eq!(history.0.len(), 8);
                assert!(history.0[7].last_ids.is_empty());
                for view in &history.0[2..6] {
                    assert!(view.last_ids.is_empty());
                }
            }
            assert!(r.read(tick(), lines()).is_none());
            let cards = r.read(tick(), lines()).unwrap().to_vec();
            let bars = hints(&h, &d, &cards);
            assert_eq!(bars.len(), n);
            assert!(bars.windows(2).all(|p| p[0].x < p[1].x));
            assert_eq!(bars.iter().filter(|b| b.preferred).count(), 1);
            h.augments[0].low_sample = true;
            let mixed = hints(&h, &d, &cards);
            assert!(mixed[0].text.ends_with("低样本"));
            assert_eq!(mixed.iter().filter(|b| b.preferred).count(), 1);
            let mut uncertain = h.clone();
            for a in &mut uncertain.augments {
                a.win_rate = 100. - a.win_rate;
            }
            uncertain.augments.reverse();
            assert_ne!(
                hints(&uncertain, &d, &cards)
                    .iter()
                    .map(|b| &b.text)
                    .collect::<Vec<_>>(),
                mixed.iter().map(|b| &b.text).collect::<Vec<_>>()
            );
            uncertain.augments.reverse();
            assert_eq!(
                hints(&uncertain, &d, &cards)
                    .iter()
                    .filter(|b| b.preferred)
                    .count(),
                1
            );
            for a in &mut uncertain.augments[1..n] {
                a.low_sample = true;
            }
            for reliable in [false, true] {
                uncertain.augments[0].low_sample = !reliable;
                assert_eq!(
                    hints(&uncertain, &d, &cards)
                        .iter()
                        .filter(|b| b.preferred)
                        .count(),
                    1
                );
            }
            uncertain.augments.remove(0);
            assert_eq!(hints(&uncertain, &d, &cards)[0].text, "暂无数据");
            h.augments[0].low_sample = false;
            assert!(r.read(tick(), Err("未检测到前台游戏窗口".into())).is_none());
            assert!(r.view.last_ids.is_empty());
            assert!(r.read(tick(), lines()).is_none());
            assert!(r.read(tick(), lines()).is_some());
            assert!(r.view.last_issue.is_none());
            for gap in 0..n {
                let mut partial = lines().unwrap();
                partial[n - 1 - gap].text = if n == 3 { "全新强化".into() } else { String::new() };
                assert!(r.read(tick(), Ok(partial.clone())).is_none());
                for _ in 0..2 {
                    let row = r.read(tick(), Ok(partial.clone())).unwrap();
                    assert_eq!(row.len(), n);
                    for (i, card) in row.iter().enumerate() {
                        assert_eq!(card.id, if i == gap { 0 } else { cards[i].id });
                        assert_eq!(card.x, cards[i].x);
                        assert!(hit(row, card.x + 0.02, card.y).is_none());
                    }
                    let bars = hints(&h, &d, row);
                    assert_eq!(bars.len(), n - 1);
                    assert!(bars.iter().all(|b| b.id > 0 && !b.text.is_empty()));
                    if n == 3 {
                        assert!(bars.iter().any(|b| b.text.contains("第1名")));
                        assert!(bars.iter().any(|b| b.text.contains("第2名")));
                    }
                    assert_eq!(bars.iter().filter(|b| b.preferred).count(), 1);
                    assert!(matches!(r.view.evidence, session::pick::Evidence::Invalid));
                }
            }
            assert!(r.read(tick(), Ok(vec![])).is_none());
            assert!(r.view.last_ids.is_empty());
            assert!(r.read(tick(), lines()).is_none());
            assert!(r.read(tick(), lines()).is_some());
            assert!(matches!(
                r.view.evidence,
                session::pick::Evidence::Stable(_)
            ));
            let mut roll = lines().unwrap();
            roll.swap(0, 1);
            let x = roll[0].x;
            roll[0].x = roll[1].x;
            roll[1].x = x;
            assert!(r.read(tick(), Ok(roll.clone())).is_none());
            assert!(r.view.last_ids.is_empty());
            let at = tick();
            assert!(r.read(at, Ok(roll)).is_some());
            assert!(r.read(at + Duration::from_millis(16), Ok(vec![])).is_none());
            assert!(matches!(r.view.evidence, session::pick::Evidence::Empty));
            assert!(r.view.last_ids.is_empty());
        }
        assert!(r.read(tick(), Err("private".into())).is_none());
        assert!(!r.view.status.contains("private"));
        assert!(r.view.status.starts_with("识别不可用"));
        assert!(r.view.last_ids.is_empty());
    }
}

#[test]
#[ignore = "requires the local 16.24 ARAMKit Rumble snapshot"]
fn kit_card_replay() -> crate::Result<()> {
    let path = std::env::var_os("ARAMKIT_REPLAY").unwrap();
    let s: MetaSnapshot = serde_json::from_slice(&std::fs::read(path)?)?;
    let h = &s.champions[0];
    assert_eq!(h.id, 68);
    let d = MetaSnapshot {
        source: "cdragon".into(),
        patch_version: s.patch_version.clone(),
        assets: s.assets.clone(),
        ..Default::default()
    };
    let ctx = metaui::tactics::Context::new(h, &d, &s);
    assert!(ctx.card_stats[&1038].subtitle.starts_with("选取 4.06%"));
    for (hero, overall, first, independent) in [
        (h, "4.1%", "2.4%", "1.6%"),
        (&s.bands["high"][0], "5.6%", "3.3%", "1.6%"),
    ] {
        let context = metaui::tactics::Context::new(hero, &d, &s);
        let ids = [1038, 12317, 1388];
        let cards = ids.map(|id| Choice {
            id,
            x: 0.,
            y: 0.5,
            width: 0.2,
            height: 0.2,
        });
        for round in [1, 3] {
            let bars = Work::format_bars(
                &cards,
                context.advise(&ids, &[], Some(round), None),
                &context,
                Some(round),
            );
            let expected = if round == 1 {
                format!("选{first}")
            } else {
                format!("选{overall}")
            };
            assert!(bars[0].text.contains(&expected), "{}", bars[0].text);
            assert!(bars[1].text.contains("整局"));
            assert!(bars[1].text.contains(&format!("选{independent}")));
            println!(
                "band={} round={round}\n{}\n{}",
                context.band, bars[0].text, bars[1].text
            );
        }
    }
    let mut low = s.clone();
    low.champions[0]
        .augments
        .iter_mut()
        .find(|a| a.id == 1038)
        .unwrap()
        .low_sample = true;
    let low_ctx = metaui::tactics::Context::new(&low.champions[0], &d, &low);
    let pick = &low_ctx.advise(&[1038], &[], None, None).picks[0];
    assert!(low_ctx.card_stats.contains_key(&1038));
    assert_eq!(low_ctx.hud_caption(pick), "首选 · 低样本");
    println!("1038 {}", low_ctx.hud_caption(pick));
    let ids = [1388, 1038, 1030, 2132];
    let cards = ids.map(|id| Choice {
        id,
        x: 0.,
        y: 0.5,
        width: 0.2,
        height: 0.2,
    });
    let advice = ctx.advise(&ids, &[3060], Some(1), None);
    assert!(
        advice.picks[0]
            .reason
            .contains("64.36% · 选取 0.72% · 23086场")
    );
    assert!(!advice.picks[3].reason.contains("组合"));
    println!("{}", advice.picks[0].reason);
    for size in [3, 4] {
        let bars = Work::format_bars(
            &cards[..size],
            ctx.advise(&ids[..size], &[], Some(1), None),
            &ctx,
            Some(1),
        );
        assert_eq!(bars.len(), size);
        assert!(bars[0].text.contains("选2.8%"));
        let lines = bars[0].text.lines().collect::<Vec<_>>();
        assert!(lines[1].contains("胜54.8%(") && lines[1].ends_with("8.8万"));
        assert_eq!(lines.len(), 4);
        assert!(lines[2].starts_with("整局"));
        println!("{}", bars[0].text);
    }
    let gear = ctx.advise(&[], &[2132], None, None).equipment;
    for (ids, games) in [(vec![228002], 23989), (vec![4645, 6653, 3089], 77348)] {
        let g = gear.iter().find(|g| g.row.ids == ids).unwrap();
        assert_eq!(g.row.games, games);
        assert_eq!(g.row.augment, Some(2132));
        println!("{} {:?}", g.reason, g.row);
    }
    let high = metaui::tactics::Context::new(&s.bands["high"][0], &d, &s);
    let gear = high.advise(&[], &[2132], None, None).equipment;
    for (ids, games) in [(vec![228002], 6743), (vec![4645, 6653, 3089], 23438)] {
        let g = gear.iter().find(|g| g.row.ids == ids).unwrap();
        assert_eq!((g.row.augment, g.row.games), (Some(2132), games));
        println!("high {} {:?}", g.reason, g.row);
    }
    let mut app = Dashboard::load(crate::Storage::open(":memory:")?, String::new())?;
    app.dict = d;
    app.meta = s;
    let stats = app.joint_stats(68);
    assert_eq!(stats.public[&(2132, 228002)].1, 23989);
    app.band = 3;
    assert_eq!(app.assist_index(68), Some(0));
    app.edit_choices(0, &[]);
    assert_eq!(app.band, 3);
    let high = app.joint_stats(68);
    assert_eq!(high.public[&(2132, 228002)].1, 6743);
    let lines = high.shop_lines(&app.dict, &[2132], &[]);
    assert!(lines.iter().any(|line| line.contains("56.12%·6743场")));
    assert!(lines.iter().all(|line| line.starts_with("ARAMKit·高分段")));
    println!(
        "single joints all={} high={}",
        stats.public.len(),
        high.public.len()
    );
    Ok(())
}

#[test]
fn shop_recording() {
    let Some(root) = std::env::var_os("HEXSCOPE_SHOP_SAMPLES") else {
        eprintln!("跳过商店录屏测试，未设置 HEXSCOPE_SHOP_SAMPLES");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let mut worst = Duration::ZERO;
    let mut total = Duration::ZERO;
    let mut count = 0;
    let mut hits = 0;
    let frames = (0..75)
        .map(|n| (format!("video3/frames/t_{:04}s.png", 15 * n), false))
        .chain((0..74).map(|n| {
            (
                format!("video4/frames/t_{:04}s.png", 10 * n),
                matches!(n, 26 | 27 | 71),
            )
        }))
        .chain((0..58).map(|n| {
            (format!("video5/frames/t_{:04}s.png", 10 * n), matches!(n, 17 | 24 | 25))
        }))
        .chain([("hud_mock/shop_open.png".into(), true)])
        .chain([80, 90, 95, 150].map(|n| (format!("video6/frames/t_{n:04}s.png"), true)));
    for (path, expected) in frames {
        let file = root.join(path);
        let b = cpui::Bitmap::from_png(&std::fs::read(&file).unwrap()).unwrap();
        let (w, h) = b.size();
        let data = b.rgba();
        let start = Instant::now();
        let open = overlay_ocr::screen::detect_shop_open(w as _, h as _, data);
        let elapsed = start.elapsed();
        worst = worst.max(elapsed);
        total += elapsed;
        count += 1;
        hits += u32::from(open);
        assert_eq!(open, expected, "{}", file.display());
    }
    assert_eq!(count, 212);
    assert_eq!(hits, 11);
    println!(
        "{count} frames, {hits} shops, mean {:?}, max {worst:?}",
        total / count
    );
}
