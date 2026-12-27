use super::*;
use league_bridge::inventory::{self, Snapshot};

// championName can be localized as either the title or the personal name.
include!("hero_index.rs");
type Reply = Result<Snapshot, &'static str>;
#[derive(Default)]
pub(super) struct Inventory {
    pub(super) meter: Option<health::Totals>,
    pub(super) level: Option<u8>,
    pub(super) review: Option<(f64, inventory::Skills)>,
    pub(super) trial: crate::archmage::Live,
    manual: Option<Vec<i64>>,
    pub(super) window: Option<Window>,
    epoch: u64,
    observed: Option<(Instant, Snapshot)>,
    opening: bool,
    clock: Option<f64>,
    pub(super) error: Option<&'static str>,
    next: Option<Instant>,
    failures: u32,
}
impl Inventory {
    pub(super) fn measure(&mut self, on: bool) {
        if on != self.meter.is_some() {
            self.meter = on.then(health::Totals::default);
            self.epoch += 1;
            self.next = None;
        }
    }
    fn health(&mut self, epoch: u64, at: Instant, data: Option<inventory::Health>) {
        if self.epoch != epoch {
            return;
        }
        if let Some(meter) = self.meter.as_mut() {
            if data.is_some_and(|v| self.clock.is_some_and(|t| v.time < t)) {
                *meter = health::Totals::default();
            } else {
                meter.observe(data.filter(|_| at.elapsed() <= Duration::from_secs(2)));
            }
        }
    }
    pub(super) fn revoke(&mut self) {
        self.epoch += 1;
        self.review = None;
        self.level = None;
        self.trial = Default::default();
    }
    pub(super) fn set(&mut self, manual: Option<Vec<i64>>) {
        self.manual = manual;
        self.epoch += 1;
        self.observed = None;
        self.error = None;
    }
    pub(super) fn focus(&mut self, w: Option<Window>) {
        if w != self.window {
            self.window = w;
            if let Some(meter) = self.meter.as_mut() {
                meter.observe(None);
            }
            self.epoch += 1;
            self.observed = None;
            self.error = None;
        }
    }
    pub(super) fn current_skills(&self, win: Window) -> Option<inventory::Skills> {
        let (at, _) = self.observed.as_ref()?;
        (self.window == Some(win) && self.error.is_none() && at.elapsed() < Duration::from_secs(4))
            .then_some(self.review?.1)
    }
    pub(super) fn signal(&self, win: Window) -> Option<(u8, bool, bool)> {
        let (at, v) = self.observed.as_ref()?;
        if self.error.is_some()
            || self.window != Some(win)
            || at.elapsed() >= Duration::from_secs(4)
        {
            return None;
        }
        Some((v.level?, v.dead?, self.opening))
    }
    pub(super) fn view(&self, w: Option<Window>) -> (Option<&[i64]>, String) {
        if let Some(ids) = &self.manual {
            return (Some(ids), format!("手动已购 {} 件", ids.len()));
        }
        if w.is_none() || self.window != w {
            return (None, "等待游戏前台".into());
        }
        if let Some((at, v)) = &self.observed
            && at.elapsed() < Duration::from_secs(4)
        {
            return (
                Some(&v.ids),
                format!(
                    "自动已购 {} 件{}",
                    v.ids.len(),
                    if self.error.is_some() {
                        " · 重试中"
                    } else {
                        ""
                    }
                ),
            );
        }
        (
            None,
            format!(
                "已购未知 · {}",
                self.error.unwrap_or(if self.observed.is_some() {
                    "数据过期"
                } else {
                    "同步中"
                })
            ),
        )
    }
    pub(super) fn finish(&mut self, epoch: u64, start: Instant, result: Reply) {
        if self.epoch != epoch {
            return;
        }
        let result = result.and_then(|v| {
            if self.clock.is_some_and(|t| v.seconds < t) {
                return Err("游戏时间回退");
            }
            if start.elapsed() > Duration::from_secs(2)
                || self.clock.is_some_and(|t| v.seconds <= t)
            {
                Err("游戏时间未更新")
            } else {
                Ok(v)
            }
        });
        match result {
            Ok(v) => {
                self.opening = v.level == Some(3)
                    && v.seconds <= 60.
                    && self.observed.as_ref().is_some_and(|(at, old)| {
                        at.elapsed() < Duration::from_secs(4) && old.level == Some(3)
                    });
                self.clock = Some(v.seconds);
                self.level = v.level;
                self.review = Some((v.seconds, v.skills));
                self.observed = Some((start, v));
                self.error = None;
                self.failures = 0;
            }
            Err(e) => {
                if e != "局内连接中断" && e != "游戏时间未更新" {
                    self.observed = None;
                    if matches!(e, "本人身份未核实" | "本人英雄未核实" | "游戏时间回退")
                    {
                        self.revoke();
                    }
                }
                self.error = Some(e);
                self.failures = (self.failures + 1).min(4);
                self.next = Some(Instant::now() + Duration::from_secs(1 << self.failures));
            }
        }
    }
}
#[derive(Default)]
pub(super) struct Poll {
    pending: Option<(u64, Instant, mpsc::Receiver<inventory::Reading>)>,
    reader: Option<inventory::Reader>,
}
impl Poll {
    pub(super) fn tick(&mut self, job: &Weak<Job>, title: &str, w: Option<Window>) {
        let Some(active) = job.upgrade().filter(|j| j.current()) else {
            return;
        };
        let mut s = active.session.lock().unwrap();
        let inv = &mut s.inventory;
        inv.focus(w);
        if let Some((epoch, start, rx)) = &self.pending {
            let (result, health) = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => (Err("局内连接中断"), None),
            };
            if *epoch == inv.epoch
                && matches!(result, Err("本人身份未核实" | "本人英雄未核实"))
                && inv.meter.is_some()
            {
                inv.meter = Some(health::Totals::default());
            }
            inv.health(*epoch, *start, health);
            inv.finish(*epoch, *start, result);
            if health.is_some() && inv.meter.is_some() && *epoch == inv.epoch {
                // A missing item slot has no bearing on a valid HP reading.
                inv.next = None;
            }
            self.pending = None;
        }
        let Some(win) = w else { return };
        if inv.next.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let start = Instant::now();
        // Health uses the existing display heartbeat. Without it, retain
        // the slower inventory-only cadence and the existing failure backoff.
        let vitals = inv.meter.is_some();
        inv.next = (!vitals).then(|| start + Duration::from_millis(1200));
        let (tx, rx) = mpsc::channel();
        let epoch = inv.epoch;
        self.pending = Some((epoch, start, rx));
        let weak = job.clone();
        let hero = title.to_owned();
        drop(s);
        let reader = self
            .reader
            .get_or_insert_with(inventory::Reader::connect)
            .clone();
        let _ = std::thread::Builder::new()
            .name("inventory".into())
            .spawn(move || {
                let Some(job) = weak.upgrade() else { return };
                if start.elapsed() > Duration::from_millis(500)
                    || foreground(&Screen::new()) != Some(win)
                    || job.session.lock().unwrap().inventory.epoch != epoch
                    || !job.current()
                {
                    return;
                }
                let names = INDEX
                    .iter()
                    .find(|r| r.0 == job.lease.hero())
                    .map(|r| [r.1, r.2])
                    .unwrap_or([&hero, &hero]);
                let result = reader.fetch(&job.me, &names, vitals);
                if foreground(&Screen::new()) == Some(win) && job.current() {
                    let _ = tx.send(result);
                }
            });
    }
}

#[test]
fn inventory_lifecycle() {
    let mut i = Inventory::default();
    let w = Some((1, 800, 600));
    let reply = |seconds| {
        Ok(Snapshot {
            skills: Default::default(),
            ids: vec![1],
            seconds,
            level: None,
            dead: None,
        })
    };
    let now = Instant::now();
    i.focus(w);
    i.finish(1, now, reply(2.));
    i.finish(1, now, Err("局内连接中断"));
    assert_eq!(i.view(w).0, Some([1].as_slice()));
    i.observed.as_mut().unwrap().0 -= Duration::from_secs(5);
    assert!(i.view(w).0.is_none());
    i.finish(1, now, reply(1.));
    assert!(i.view(w).0.is_none());
    i.set(Some(vec![]));
    i.finish(1, now, reply(3.));
    assert_eq!(i.view(w).0, Some([].as_slice()));
    i.set(None);
    i.finish(1, now, reply(4.));
    assert!(i.view(w).0.is_none());
    i.finish(4, now, reply(5.));
    assert!(i.view(w).0.is_some());
    i.focus(None);
    i.focus(w);
    i.finish(4, now, reply(6.));
    i.finish(6, now - Duration::from_secs(3), reply(7.));
    assert!(i.view(w).0.is_none());
    assert!(Inventory::default().view(w).0.is_none());
}

#[test]
fn meter_rejects_stale_gaps_and_old_window() {
    let mut inv = Inventory::default();
    let now = Instant::now();
    let w = Some((15, 1920, 1080));
    let sample = |time, hp| {
        Some(inventory::Health {
            time,
            current: hp,
            maximum: 1400.,
            dead: false,
            deaths: Some(2),
        })
    };
    let text = |v: &Inventory| v.meter.as_ref().and_then(health::Totals::label);
    inv.focus(w);
    inv.measure(true);
    let e = inv.epoch;
    inv.health(e, now, sample(5., 1100.));
    inv.health(e, now, sample(5.3, 910.));
    assert_eq!(text(&inv).as_deref(), Some("估算 · 承伤 190"));
    inv.focus(None);
    inv.focus(w);
    assert!(text(&inv).is_none());
    inv.health(e, now, sample(6., 100.));
    assert!(text(&inv).is_none());
    let e = inv.epoch;
    inv.health(e, now, sample(9., 300.));
    inv.health(e, now, sample(9.3, 320.));
    inv.health(e, now - Duration::from_secs(3), sample(9.6, 200.));
    assert!(text(&inv).is_none());
    inv.health(e, now, sample(10., 990.));
    inv.health(e, now, sample(16., 110.));
    assert_eq!(text(&inv).as_deref(), Some("估算 · 承伤 190  回血 20"));
    inv.health(e, now, sample(8., 700.));
    assert!(text(&inv).is_none());
    inv.measure(false);
    inv.health(e, now, sample(8.5, 300.));
    assert!(inv.meter.is_none());
}
