#[path = "choice_health.rs"]
mod health;
#[path = "choice_loadout.rs"]
mod loadout;
#[path = "choice_session.rs"]
mod session;
use super::{
    ChampionMeta, Dashboard, MetaSnapshot, Ui,
    choice_vision::{Choice, Matcher, Tracker},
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
    shop: loadout::Options,
    // Cleared on either snapshot replacement. Ownership, round and cards
    // remain live inputs and are never cached.
    preview: std::cell::RefCell<Option<(i64, usize, metaui::tactics::Context)>>,
    measure: bool,
    meter_only: Option<Arc<Job>>,
    handoff: Option<(PickLease, String, health::Totals)>,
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
    unique_hero: bool,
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
    fn new(lease: PickLease, me: String, patch: String) -> Arc<Self> {
        Arc::new(Self {
            unique_hero: lease.unique_hero(),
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
    status: &'static str,
    last_ids: Vec<i64>,
}
// Only the dashboard holds a strong reference between polls. Closing,
// resetting or refreshing statistics revokes outstanding OCR results.
struct Work {
    job: Weak<Job>,
    context: metaui::tactics::Context,
    title: String,
    items: std::collections::HashMap<i64, String>,
    session: Arc<Mutex<Session>>,
    dict: MetaSnapshot,
}
const KEY: &str = "choice_assist_enabled";
const METER: &str = "live_health_meter";

impl Assist {
    pub(super) fn load(db: &crate::Storage) -> Self {
        let mut assist = Self::default();
        assist.shop = loadout::Options::load(db);
        assist.measure = matches!(db.setting(METER),Ok(Some(value)) if value=="1");
        assist.enabled = matches!(db.setting(KEY), Ok(Some(value)) if value == "1");
        assist
    }

    pub(super) fn reset(&mut self) {
        self.preview.get_mut().take();
        self.handoff = None;
        self.stop_meter();
        self.clear_choices();
    }
    fn stop_meter(&mut self) {
        if let Some(job) = self.meter_only.take() {
            job.cancel();
        }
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
        me: String,
        lease: PickLease,
        h: &ChampionMeta,
        dict: &MetaSnapshot,
        stats: &MetaSnapshot,
        title: String,
        items: std::collections::HashMap<i64, String>,
    ) {
        self.retry = Some(Instant::now() + Duration::from_secs(1));
        let job = Job::new(lease, me, dict.patch_version.clone());
        job.session.lock().unwrap().measure(self.measure);
        job.session.lock().unwrap().set_shop(self.shop);
        let mut names = MetaSnapshot::default();
        names.assets = dict
            .assets
            .iter()
            .filter(|a| a.icon.starts_with("augment/"))
            .take(4097)
            .map(|a| core_model::Asset {
                id: a.id,
                name: a.name.clone(),
                icon: "augment/".into(),
                summary: String::new(),
                description: String::new(),
                price: None,
                // Retain tiers only for unambiguous current-hero statistics.
                rarity: a.rarity.clone().filter(|tier| {
                    h.augments.iter().filter(|r| r.id == a.id).count() == 1
                        && stats
                            .assets
                            .iter()
                            .filter(|r| r.icon.starts_with("augment/") && r.id == a.id)
                            .map(|r| (&r.name, r.rarity.as_ref()))
                            .eq([(&a.name, Some(tier))])
                }),
            })
            .collect();
        if names.assets.is_empty() || names.assets.len() > 4096 || h.augments.len() > 4096 {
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
            job: Arc::downgrade(&job),
            context: metaui::tactics::Context::new(h, dict, stats),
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
    Work::format_bars(cards, ctx.advise(&ids, &[], None, None))
}
struct Reader {
    matcher: Matcher,
    tracker: Tracker,
    view: View,
}
impl Reader {
    #[cfg(test)]
    fn read(&mut self, now: Duration, lines: Result<Vec<OcrLine>, String>) -> Option<&[Choice]> {
        self.read_band(now, lines.map(|v| (v, 1.)))
    }
    fn read_band(
        &mut self,
        now: Duration,
        lines: Result<(Vec<OcrLine>, f32), String>,
    ) -> Option<&[Choice]> {
        self.view.last_ids.clear();
        let (frame, scale) = match lines {
            Ok((lines, scale)) => (self.matcher.detect_scaled(&lines, scale), scale),
            Err(err) => {
                self.tracker.reset();
                self.view.status = match err.as_str() {
                    "未检测到前台游戏窗口" => "游戏不在前台，切回游戏继续识别",
                    "识别结果已过期" => "等待新画面",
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
                return None;
            }
        };
        self.view.status = "等待候选";
        let cards = self.tracker.update_scaled(now, frame, scale)?;
        self.view.last_ids = cards.iter().map(|c| c.id).collect();
        self.view.status = "已识别";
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
    build == patch
        || build
            .strip_prefix(patch)
            .is_some_and(|suffix| suffix.starts_with('.'))
}

fn local_titles<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    // Bound the local title vocabulary.
    let mut seen = std::collections::HashSet::new();
    names
        .map(str::trim)
        .filter(|s| (6..=30).contains(&s.len()) && s.chars().all(|c| ('一'..='鿿').contains(&c)))
        .filter(|&s| seen.insert(s))
        .take(1024)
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
        screen.set_titles(&local_titles(entries.clone().map(|(_, name)| name)));
        let reader = Reader {
            matcher: Matcher::new(entries),
            tracker: Tracker::default(),
            view: Default::default(),
        };
        let sample = std::cell::Cell::new(None);
        let active = std::cell::Cell::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| self.observe());
            scope.spawn(|| self.heartbeat());
            poll(
                &mut screen,
                reader,
                |cards| self.bars(cards),
                || self.valid(),
                |screen| {
                    let win = session::foreground(screen);
                    let rev = {
                        let mut session = self.session.lock().unwrap();
                        if win.is_none() {
                            session.transition(None);
                            sample.set(None);
                            return Err("未检测到前台游戏窗口".into());
                        } else if win.is_some_and(|w| session.shop_open(w)) {
                            // The empty frame resets the two-frame tracker and hides bars.
                            sample.set(None);
                            return Ok((Vec::new(), 1.));
                        }
                        session.revision
                    };
                    let previous = sample.replace(win.map(|w| (Instant::now(), w, rev)));
                    if let Some((_, old, version)) = previous
                        && (Some(old) != win || rev != version)
                    {
                        return Err("识别结果已过期".into());
                    }
                    let lines = screen.capture_band();
                    if win != session::foreground(screen)
                        || rev != self.session.lock().unwrap().revision
                    {
                        return Err("识别结果已过期".into());
                    }
                    lines
                },
                |screen, bars| match bars {
                    Some(bars) => {
                        let ok = sample.get().is_some_and(|(at, w, r)| {
                            at.elapsed() < Duration::from_millis(640)
                                && session::foreground(screen) == Some(w)
                                && self.session.lock().unwrap().revision == r
                        }) && screen.present(bars).is_ok();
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
                        session.live = sample
                            .get()
                            .filter(|(_, _, r)| active.get() && *r == session.revision)
                            .map(|(t, w, _)| (t, w, view.last_ids.clone()));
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
                        *job.view.lock().unwrap() = next;
                    }
                },
            );
        });
    }
}

fn poll<S>(
    screen: &mut S,
    mut reader: Reader,
    mut labels: impl FnMut(&[Choice]) -> Vec<Hint>,
    valid: impl Fn() -> bool,
    mut capture: impl FnMut(&mut S) -> Result<(Vec<OcrLine>, f32), String>,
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
                    reader.view.status = "浮条不可用，请手动补录";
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
        let delay = if reader.view.status.starts_with("识别不可用") {
            40
        } else {
            6
        };
        for _ in 0..delay {
            std::thread::sleep(Duration::from_millis(40));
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
        all: bool,
    ) -> metaui::tactics::Advice {
        let band = if all { 0 } else { self.band };
        let mut current = self.assist.preview.borrow_mut();
        if current
            .as_ref()
            .is_none_or(|(id, b, _)| (*id, *b) != (h.id, band))
        {
            *current = Some((
                h.id,
                band,
                metaui::tactics::Context::new(h, &self.dict, &self.meta),
            ));
        }
        let ctx = &current.as_ref().unwrap().2;
        if all
            && self.assist.enabled
            && self.sidebar_verified
            && let Some(j) = self.assist.job.as_ref()
            && self.connected.as_ref().is_some_and(|c| c.name == j.me)
            && j.patch == self.dict.patch_version
            && ctx.compatible
            && j.current()
            && j.lease.hero() == h.id
        {
            return j.session.lock().unwrap().advice(ctx, ids);
        }
        ctx.advise(ids, &[], None, None)
    }
    fn assist_index(&self, hero: i64) -> Option<usize> {
        let mut rows = self
            .meta
            .champions
            .iter()
            .enumerate()
            .filter(|(_, h)| h.id == hero);
        let (index, _) = rows.next()?;
        rows.next().is_none().then_some(index)
    }

    pub(super) fn tick_assist(&mut self) {
        self.tick_choices();
        self.tick_meter();
        if let Some((old, me, counts)) = self.assist.handoff.take()
            && self.assist.measure
            && let Some(job) = self.assist.job.as_ref().or(self.assist.meter_only.as_ref())
            && job.me == me
            && job.lease.same_binding(&old)
        {
            job.session.lock().unwrap().restore_meter(counts);
        }
    }
    fn tick_meter(&mut self) {
        if !self.assist.measure
            || !cfg!(windows)
            || !self.sidebar_verified
            || self.connected.is_none()
            || self.assist.job.is_some()
        {
            self.assist.stop_meter();
            return;
        }
        let me = &self.connected.as_ref().unwrap().name;
        if self
            .assist
            .meter_only
            .as_ref()
            .is_some_and(|j| j.current() && &j.me == me)
        {
            return;
        }
        self.assist.stop_meter();
        if let Some(w) = &self.worker
            && let Some(m) = &self.live
            && let Some(lease) = w.pick_lease(&self.account, m, self.live_frame)
        {
            let title = self.champion_name(lease.hero());
            let job = Job::new(lease, me.clone(), String::new());
            job.session.lock().unwrap().measure(true);
            let weak = Arc::downgrade(&job);
            match std::thread::Builder::new()
                .name("health".into())
                .spawn(move || session::meter_only(weak, title))
            {
                Ok(_) => self.assist.meter_only = Some(job),
                Err(_) => self.assist.status = "生命统计启动失败，请重新开启",
            }
        }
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
        if self.assist.retry.is_some_and(|t| Instant::now() < t) {
            return;
        }
        if self.assist.job.as_ref().is_some_and(|j| {
            self.connected.as_ref().is_some_and(|c| c.name == j.me)
                && j.patch == self.dict.patch_version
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
        if [&self.meta, &self.dict]
            .iter()
            .any(|m| matches!(m.patch_version.trim(), "" | "演示"))
        {
            self.assist.status = "请先同步英雄统计与词典";
            return;
        }
        if !matches_patch(&self.dict.patch_version, &self.meta.patch_version) {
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
        let h = &self.meta.champions[index];
        let items = self
            .meta
            .equipment
            .get(&h.id)
            .into_iter()
            .flatten()
            .flat_map(|r| r.ids.iter())
            .map(|&id| (id, self.item_name(id)))
            .collect();
        self.assist.start(
            self.connected.as_ref().unwrap().name.clone(),
            lease,
            h,
            &self.dict,
            &self.meta,
            self.champion_name(h.id),
            items,
        );
    }
    fn edit_choices(&mut self, index: usize, ids: &[i64]) {
        let h = &self.meta.champions[index];
        self.band = 0;
        self.hero = index;
        self.hero_detail = true;
        self.page = 0;
        self.queries[0].clear();
        self.comparison.bind(h.id, 0);
        if !ids.is_empty() && self.comparison.set_round(h, 0, ids).is_err() {
            self.status = "候选数据不完整，请手动补录".into();
        }
    }
    pub(super) fn in_progress(&self) -> bool {
        self.worker.as_ref().map_or_else(
            || self.live.is_some() && self.bench.is_empty() && !self.tips.active,
            |worker| worker.in_progress(),
        )
    }
    pub(super) fn health_switch(&mut self, ui: &mut Ui) {
        let mut enabled = self.assist.measure;
        if ui.switch(&mut enabled, "实时承伤与回血估算").changed() {
            if let Err(e) = self.db.save_setting(METER, if enabled { "1" } else { "0" }) {
                self.save_error = Some(format!("生命统计保存失败 · {e}"));
                if enabled {
                    return;
                }
            }
            self.assist.measure = enabled;
            if let Some(job) = &self.assist.job {
                job.session.lock().unwrap().measure(enabled);
            }
            if !enabled {
                self.assist.handoff = None;
                self.assist.stop_meter();
            }
        }
    }
    pub(super) fn idle_assist_switch(&mut self, ui: &mut Ui) {
        let mut on = self.assist.enabled;
        if ui.switch(&mut on, "局内海克斯推荐").changed() {
            let carry = self
                .assist
                .job
                .as_ref()
                .or(self.assist.meter_only.as_ref())
                .filter(|j| self.assist.measure && j.current())
                .and_then(|j| {
                    Some((
                        j.lease.clone(),
                        j.me.clone(),
                        j.session.lock().unwrap().carry_meter()?,
                    ))
                });
            if !on {
                self.assist.enabled = false;
                self.assist.reset();
            }
            self.assist.handoff = carry;
            match self.db.save_setting(KEY, if on { "1" } else { "0" }) {
                Ok(()) => self.assist.enabled = on,
                Err(e) => self.save_error = Some(format!("局内海克斯推荐保存失败 · {e}")),
            }
        }
    }
    pub(super) fn live_toolbar(&mut self, ui: &mut Ui, width: f32, playing: bool) -> bool {
        let selecting = !playing;
        let mut enable = false;
        let stage = if selecting {
            "选人中"
        } else if self.live.is_some() {
            "实时阵容"
        } else {
            "对局进行中 · 等待阵容"
        };
        ui.flow().w_fill().items_center().gap(10).children(|ui| {
            ui.text(stage).font_bold().text_size(18);
            if !playing {
                self.draft_launcher(ui);
            }
            for (id, title) in [
                (1, "快捷设置"),
                (
                    2,
                    if self.assist.enabled {
                        "局内海克斯推荐 · 开"
                    } else {
                        "局内海克斯推荐 · 关"
                    },
                ),
            ] {
                if ui
                    .button(if self.live_tools == id {
                        "收起设置"
                    } else {
                        title
                    })
                    .clicked()
                {
                    self.live_tools = if self.live_tools == id { 0 } else { id };
                }
            }
            if self.sidebar_verified {
                let mut history = self.automation.history;
                ui.switch(&mut history, "自动加载双方战绩");
                // Defer enabling until the frame has saved the setting.
                enable = history && !self.automation.history;
                self.automation.history &= history;
            }
        });
        if playing
            && self.assist.measure
            && let Some(job) = self
                .assist
                .job
                .as_ref()
                .or(self.assist.meter_only.as_ref())
                .filter(|j| j.current())
            && let Some(line) = job.session.lock().unwrap().meter_label()
        {
            ui.text(line).font_semibold();
        }
        if self.live_tools == 1 {
            self.health_switch(ui);
            self.draft_panel(ui);
        }
        if selecting && !self.draft.presenting() {
            self.bench_panel(ui, width);
        }
        let active = self.assist.enabled
            && self.assist.job.as_ref().is_some_and(|j| {
                j.current() && {
                    let session = j.session.lock().unwrap();
                    session.has_mage()
                        || session
                            .live
                            .as_ref()
                            .is_some_and(|(at, _, _)| at.elapsed() < Duration::from_millis(640))
                }
            });
        if self.live_tools == 2 || active {
            self.with_pick_key(|app| app.assist_panel(ui));
        }
        enable
    }

    pub(super) fn assist_panel(&mut self, ui: &mut Ui) {
        ui.row().items_center().gap(8).children(|ui| {
            self.idle_assist_switch(ui);
            if self.assist.enabled && ui.button("重置识别").clicked() {
                self.assist.reset()
            }
        });
        if !self.assist.enabled {
            self.assist.clear_choices();
            return;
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
        let job = self.assist.job.as_ref().filter(|j| j.current());
        let mut last = Vec::new();
        let view = job
            .map(|j| {
                let mut session = j.session.lock().unwrap();
                last = session.recalled(&self.dict).to_vec();
                let mut view = j.view.lock().unwrap().clone();
                if !view.last_ids.is_empty()
                    && !session
                        .live
                        .as_ref()
                        .is_some_and(|(t, _, _)| t.elapsed() < Duration::from_millis(640))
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
            self.assist
                .controls
                .panel(ui, j, self.network.saved.clone(), &self.dict, &last);
        }
        let (edit, import) = self.assist_results(ui, index, &view, &last);
        if let Some(i) = index {
            if edit
                || (import
                    && self.assist.job.as_ref().is_some_and(|j| {
                        j.current() && j.session.lock().unwrap().recalled(&self.dict) == last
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
                    "{} · 全分段",
                    self.names("champion", &[self.meta.champions[i].id])
                ));
                edit = ui.button("手动补录").clicked();
                if !last.is_empty()
                    && last.iter().all(|id| {
                        self.meta.champions[i]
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
                let h = &self.meta.champions[i];
                let scores = self.choice_advice(h, &view.last_ids, true).picks;
                ui.text("当前候选").muted();
                for (n, (&id, s)) in view.last_ids.iter().zip(scores).enumerate() {
                    let label = s.caption();
                    let effect = s.reason;
                    ui.text(format!(
                        "{}  {}  {label}  {effect}",
                        n + 1,
                        self.names("augment", &[id])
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
        click_option(app, "局内海克斯推荐")
    }
    fn click_option(app: &mut Dashboard, label: &str) -> crate::Result<()> {
        app.page = 1;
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
                (n.label().or(n.value()) == Some(label))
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
    fn meter_without_ocr() -> crate::Result<()> {
        let mut app = Dashboard::load(crate::Storage::open(":memory:")?, String::new())?;
        app.idle_settings = true;
        click_option(&mut app, "实时承伤与回血估算")?;
        assert!(app.assist.measure && Assist::load(&app.db).measure);
        assert!(!app.assist.enabled && app.assist.tx.is_none());
        app.tick_assist();
        assert!(app.assist.meter_only.is_none());
        click_option(&mut app, "实时承伤与回血估算")?;
        assert!(!app.assist.measure && !Assist::load(&app.db).measure);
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
            app.live_tools = 2;
            app.assist.controls.show = true;
            click_switch(&mut app)?;
            assert!(app.live.is_some() && app.live_tools == 2);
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
            assert!(ctx.accessibility().nodes.iter().any(|(_, n)| {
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
    fn dictionary_build_matches_current_patch_only() {
        assert!(matches_patch("16.24.8469498", "16.24"));
        assert!(matches_patch("16.24", "16.24"));
        assert!(!matches_patch("16.24.8469498", "16.2"));
        assert!(!matches_patch("16.25", "16.24"));
    }

    #[test]
    fn titles_are_bounded_and_context_local() {
        assert_eq!(
            local_titles([" 红叶 ", "红叶", "A2", "青云", "雪"].into_iter()),
            ["红叶", "青云"]
        );
        assert!(local_titles(["ABC"].into_iter()).is_empty());
        let names: Vec<_> = ('一'..='鿿').take(1025).map(|c| format!("白{c}")).collect();
        assert_eq!(
            local_titles(names.iter().map(String::as_str)),
            names[..1024]
        );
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
        for expected in ["导入上次候选", "已识别", "低样本", "白雪  可选"] {
            assert!(text.contains(expected), "{text}");
        }
        let mut app = panel.0;
        for (ids, expected) in [(&[][..], "1 · 可选"), (&view.last_ids[..], "3 · 可选")] {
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
            ("缺少识别运行库，请手动修复安装", "缺少运行库"),
            ("模型输出与字典不匹配", "模型与字典不匹配"),
        ] {
            assert!(r.read(Duration::ZERO, Err(error.into())).is_none());
            assert!(r.view.status.contains(expected));
        }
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
                                |_| frames.next().unwrap().map(|v| (v, 1.)),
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
                assert_eq!(history.1[1].as_ref().unwrap(), &["低样本", "可选", "可选"]);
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
            assert!(bars.iter().all(|b| !b.preferred));
            h.augments[0].low_sample = true;
            let mixed = hints(&h, &d, &cards);
            assert_eq!(mixed[0].text, "低样本");
            assert!(mixed.iter().all(|b| !b.preferred));
            let mut uncertain = h.clone();
            for a in &mut uncertain.augments {
                a.win_rate = 100. - a.win_rate;
            }
            uncertain.augments.reverse();
            assert_eq!(
                hints(&uncertain, &d, &cards)
                    .iter()
                    .map(|b| &b.text)
                    .collect::<Vec<_>>(),
                mixed.iter().map(|b| &b.text).collect::<Vec<_>>()
            );
            uncertain.augments.reverse();
            assert!(hints(&uncertain, &d, &cards).iter().all(|b| !b.preferred));
            for a in &mut uncertain.augments[1..n] {
                a.low_sample = true;
            }
            for reliable in [false, true] {
                uncertain.augments[0].low_sample = !reliable;
                assert!(hints(&uncertain, &d, &cards).iter().all(|b| !b.preferred));
            }
            uncertain.augments.remove(0);
            assert_eq!(hints(&uncertain, &d, &cards)[0].text, "暂无数据");
            h.augments[0].low_sample = false;
            assert!(r.read(tick(), Err("未检测到前台游戏窗口".into())).is_none());
            assert!(r.view.last_ids.is_empty());
            assert!(r.read(tick(), lines()).is_none());
            assert!(r.read(tick(), lines()).is_some());
            let mut roll = lines().unwrap();
            roll.swap(0, 1);
            let x = roll[0].x;
            roll[0].x = roll[1].x;
            roll[1].x = x;
            assert!(r.read(tick(), Ok(roll.clone())).is_none());
            assert!(r.view.last_ids.is_empty());
            assert!(r.read(tick(), Ok(roll)).is_some());
            assert!(r.read(tick(), Ok(vec![])).is_none());
            assert!(r.view.last_ids.is_empty());
        }
        assert!(r.read(tick(), Err("private".into())).is_none());
        assert!(!r.view.status.contains("private"));
        assert!(r.view.status.starts_with("识别不可用"));
        assert!(r.view.last_ids.is_empty());
    }
}
