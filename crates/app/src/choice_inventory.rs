use super::*;
const INVENTORY_TTL: Duration = Duration::from_secs(12);
use league_bridge::inventory::{self, Snapshot};

// championName can be localized as either the title or the personal name.
include!("hero_index.rs");
// The first search token is the canonical game alias. Nicknames and
// initials are useful for search but cannot certify the current champion.
fn live_names(id: i64, fallback: &str) -> Vec<&str> {
    let Some(&(_, title, name, keys)) = INDEX.iter().find(|r| r.0 == id) else {
        return vec![fallback];
    };
    let mut names = vec![title, name];
    names.extend(keys.split_ascii_whitespace().next());
    names
}

#[derive(Debug)]
pub(super) enum Failure {
    Offline,
    Stalled,
    Rewind,
    Invalid(&'static str),
}
type Reply = Result<inventory::TrackedSnapshot, Failure>;
// The bridge exposes transport errors only as display strings. Keep the
// transport boundary typed here and delegate identity and equipment to parse.
use reqwest::{Certificate, blocking::Client, redirect::Policy};
use std::io::Read;
const URL: &str = "https://127.0.0.1:2999/liveclientdata/allgamedata";
const LIMIT: u64 = 2 * 1024 * 1024;

fn client() -> Option<Client> {
    let ca = Certificate::from_pem(include_bytes!("../../league-bridge/src/riotgames.pem")).ok()?;
    Client::builder()
        .https_only(true)
        .tls_built_in_root_certs(false)
        .add_root_certificate(ca)
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_millis(500))
        .timeout(Duration::from_millis(1500))
        .build()
        .ok()
}

fn fetch(http: Option<&Client>, me: &str, names: &[&str]) -> Reply {
    let mut r = http
        .ok_or(Failure::Offline)?
        .get(URL)
        .send()
        .map_err(|_| Failure::Offline)?;
    if r.status() != reqwest::StatusCode::OK {
        return Err(Failure::Offline);
    }
    let mut bytes = Vec::new();
    (&mut r)
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Offline)?;
    if bytes.len() as u64 > LIMIT {
        return Err(Failure::Invalid("装备数据不完整"));
    }
    let value = serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid("装备数据不完整"))?;
    inventory::parse_with_augments(&value, me, names).map_err(Failure::Invalid)
}

#[derive(Default)]
pub(super) struct Inventory {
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
            self.next = None;
            self.failures = 0;
            self.epoch += 1;
            self.observed = None;
            self.error = None;
        }
    }
    pub(super) fn current_skills(&self, win: Window) -> Option<inventory::Skills> {
        let (at, _) = self.observed.as_ref()?;
        (self.window == Some(win) && self.error.is_none() && at.elapsed() < INVENTORY_TTL)
            .then_some(self.review?.1)
    }
    pub(super) fn signal(&self, win: Window) -> Option<(u8, bool, bool)> {
        let (at, v) = self.observed.as_ref()?;
        if self.error.is_some() || self.window != Some(win) || at.elapsed() >= INVENTORY_TTL {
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
            && at.elapsed() < INVENTORY_TTL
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
    pub(super) fn finish(&mut self, epoch: u64, start: Instant, result: Result<Snapshot, Failure>) {
        if self.epoch != epoch {
            return;
        }
        let result = result.and_then(|v| {
            if self.clock.is_some_and(|t| v.seconds < t) {
                return Err(Failure::Rewind);
            }
            if start.elapsed() > Duration::from_secs(2)
                || self.clock.is_some_and(|t| v.seconds <= t)
            {
                Err(Failure::Stalled)
            } else {
                Ok(v)
            }
        });
        match result {
            Ok(v) => {
                self.opening = v.level == Some(3)
                    && v.seconds <= 60.
                    && self.observed.as_ref().is_some_and(|(at, old)| {
                        at.elapsed() < INVENTORY_TTL && old.level == Some(3)
                    });
                self.clock = Some(v.seconds);
                self.level = v.level;
                self.review = Some((v.seconds, v.skills));
                self.observed = Some((start, v));
                self.error = None;
                self.failures = 0;
            }
            Err(e) => {
                if matches!(e, Failure::Rewind | Failure::Invalid(_)) {
                    self.observed = None;
                    self.revoke();
                }
                self.error = Some(match e {
                    Failure::Offline => "局内连接中断",
                    Failure::Rewind => "游戏时间回退",
                    Failure::Stalled => "游戏时间未更新",
                    Failure::Invalid(msg) => msg,
                });
                self.failures = (self.failures + 1).min(2);
                self.next = Some(Instant::now() + Duration::from_secs(1 << self.failures));
            }
        }
    }
}
#[derive(Default)]
pub(super) struct Poll {
    pending: Option<(u64, Instant, mpsc::Receiver<Reply>)>,
    reader: Option<Client>,
}
impl Poll {
    pub(super) fn tick(&mut self, job: &Weak<Job>, title: &str, w: Option<Window>, d: &MetaSnapshot) {
        let Some(active) = job.upgrade().filter(|j| j.current()) else {
            return;
        };
        let mut s = active.session.lock().unwrap();
        let inv = &mut s.inventory;
        inv.focus(w);
        if let Some((epoch, start, rx)) = &self.pending {
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(Failure::Offline),
            };
            let mut ids = None;
            inv.finish(*epoch, *start, result.map(|v| { ids = v.augments; v.snapshot }));
            if inv.observed.as_ref().is_some_and(|(at,_)| at == start)
                && let Some(ids) = ids {
                s.sync_held(d,ids);
            }
            self.pending = None;
        }
        let inv = &mut s.inventory;
        let Some(win) = w else { return };
        if inv.next.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let start = Instant::now();
        inv.next = Some(start + Duration::from_millis(1200));
        let (tx, rx) = mpsc::channel();
        let epoch = inv.epoch;
        self.pending = Some((epoch, start, rx));
        let weak = job.clone();
        let hero = title.to_owned();
        drop(s);
        if self.reader.is_none() {
            self.reader = client();
        }
        let reader = self.reader.clone();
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
                let names = live_names(job.lease.hero(), &hero);
                let result = fetch(reader.as_ref(), &job.me, &names);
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
    i.finish(1, now, Err(Failure::Offline));
    assert_eq!(i.view(w).0, Some([1].as_slice()));
    i.observed.as_mut().unwrap().0 -= Duration::from_secs(5);
    for _ in 0..3 {
        i.finish(1, now, Err(Failure::Offline));
        assert!(i.next.unwrap() <= Instant::now() + Duration::from_secs(4));
        assert_eq!(i.view(w).0, Some([1].as_slice()));
    }
    i.observed.as_mut().unwrap().0 -= Duration::from_secs(7);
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
fn yone_inventory_binding() {
    use serde_json::json;
    let names = live_names(777, "永恩");
    let rows = (0..10)
        .map(|i| {
            json!({
                "riotId":format!("旅人#{i}"),"isBot":false,"championName":"永恩","items":[]
            })
        })
        .collect::<Vec<_>>();
    let mut data =
        json!({"activePlayer":{"riotId":"旅人#1"},"gameData":{"gameTime":812.0},"allPlayers":rows});
    for label in ["永恩", "封魔剑魂", "Yone", "YONE", "亚索", "风哥", "ye"] {
        data["allPlayers"][1]["championName"] = json!(label);
        let ok = inventory::parse(&data, "旅人#1", &names).is_ok();
        println!("gameTime=812 hero=777 label={label} accepted={ok}");
        assert_eq!(ok, matches!(label, "永恩" | "封魔剑魂" | "Yone" | "YONE"));
    }
    assert!(inventory::parse(&data, "旅人#2", &names).is_err());
}
