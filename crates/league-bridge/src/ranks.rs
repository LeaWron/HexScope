use super::*;
use std::time::Instant;
use std::{collections::HashMap, sync::Mutex};

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub enum SoloRank {
    #[default]
    NotLoaded,
    Unknown,
    Failed,
    Unranked,
    Ranked {
        tier: String,
        division: Option<String>,
        lp: u32,
    },
}
impl LiveSnapshot {
    pub fn solo_rank(&self, uid: &str) -> SoloRank {
        self.solo_ranks.get(uid).cloned().unwrap_or_default()
    }
}
fn fetch(uid: &str, read: impl FnOnce(&str) -> Result<Value>) -> (SoloRank, bool) {
    match read(&format!("/lol-ranked/v1/ranked-stats/{uid}")) {
        Ok(v) => (parse(&v), false),
        Err(e) => (
            SoloRank::Failed,
            history::denied_status(
                e.downcast_ref::<reqwest::Error>()
                    .and_then(|e| e.status())
                    .map(|s| s.as_u16()),
            ),
        ),
    }
}

fn parse(v: &Value) -> SoloRank {
    let key = "RANKED_SOLO_5x5";
    let q = v["queueMap"]
        .get(key)
        .or_else(|| {
            v["queues"]
                .as_array()?
                .iter()
                .find(|q| q["queueType"] == key)
        })
        .unwrap_or(&Value::Null);
    if q.get("queueType").is_some_and(|t| t != key) {
        return SoloRank::Unknown;
    }
    let tier = string(&q["tier"]).to_ascii_uppercase();
    let apex = match tier.as_str() {
        "UNRANKED" => return SoloRank::Unranked,
        "MASTER" | "GRANDMASTER" | "CHALLENGER" => true,
        "IRON" | "BRONZE" | "SILVER" | "GOLD" | "PLATINUM" | "EMERALD" | "DIAMOND" => false,
        _ => return SoloRank::Unknown,
    };
    let division = string(&q["division"]).to_ascii_uppercase();
    if !apex && !matches!(division.as_str(), "I" | "II" | "III" | "IV") {
        return SoloRank::Unknown;
    }
    let Some(lp) = q["leaguePoints"].as_u64().and_then(|n| n.try_into().ok()) else {
        return SoloRank::Unknown;
    };
    SoloRank::Ranked {
        tier,
        division: (!apex).then_some(division),
        lp,
    }
}
pub(super) type Shared = Arc<Mutex<Cache>>;
#[derive(Default)]
pub(super) struct Cache {
    generation: u64,
    retry: HashMap<String, (u8, Instant)>,
    next_start: Option<Instant>,
    values: HashMap<String, SoloRank>,
}
impl Cache {
    pub(super) fn snapshot(&self, g: u64) -> HashMap<String, SoloRank> {
        if g == self.generation {
            self.values.clone()
        } else {
            Default::default()
        }
    }
    fn record(&mut self, uid: String, result: SoloRank, denied: bool, now: Instant) {
        if !denied && matches!(result, SoloRank::Unknown | SoloRank::Failed) {
            let attempt = self.retry.remove(&uid).map_or(0, |(n, _)| n);
            if let Some(delay) = [15, 60, 180].get(attempt as usize) {
                self.retry.insert(
                    uid.clone(),
                    (attempt + 1, now + Duration::from_secs(*delay)),
                );
            }
        } else {
            self.retry.remove(&uid);
        }
        self.values.insert(uid, result);
    }
    fn next(
        &mut self,
        g: u64,
        m: &MatchRecord,
        now: Instant,
        st: &history::State,
    ) -> Option<String> {
        if self.generation != g {
            self.generation = g;
            self.values.clear();
            self.retry.clear();
        }
        if self.next_start.is_some_and(|t| now < t)
            || m.platform_id.trim().is_empty()
            || m.platform_id.eq_ignore_ascii_case("DEMO")
            || m.participants.len() > 32
        {
            return None;
        }
        let uid = m
            .participants
            .iter()
            .filter(|p| {
                public_identity(&p.puuid, &p.riot_name) && !st.rank_denied.contains(&p.puuid)
            })
            .filter(|p| {
                !self.values.contains_key(&p.puuid)
                    || self.retry.get(&p.puuid).is_some_and(|(_, t)| now >= *t)
            })
            .min_by_key(|p| self.values.contains_key(&p.puuid))?
            .puuid
            .clone();
        self.next_start = Some(now + Duration::from_secs(1));
        Some(uid)
    }
}
pub(super) struct Loader {
    cache: Shared,
    pending: Option<thread::JoinHandle<()>>,
}
impl Loader {
    pub(super) fn new(cache: Shared) -> Self {
        Self {
            cache,
            pending: None,
        }
    }
    pub(super) fn tick(&mut self, c: &LcuClient, state: &history::Shared, g: u64, m: &MatchRecord) {
        if cfg!(test) || self.pending.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        let guard = state.lock().unwrap();
        if guard.generation != g {
            return;
        }
        let Some(uid) = self
            .cache
            .lock()
            .unwrap()
            .next(g, m, Instant::now(), &guard)
        else {
            return;
        };
        let connection = guard.connection;
        drop(guard);
        let cache = self.cache.clone();
        let state = state.clone();
        let client = LcuClient {
            http: c.http.clone(),
            c: c.c.clone(),
            active: c.active.clone(),
        };
        self.pending = Some(thread::spawn(move || {
            if state.lock().unwrap().generation != g {
                return;
            }
            let (result, denied) = fetch(&uid, |path| client.read(path));
            let mut guard = state.lock().unwrap();
            if !client.active.load(Ordering::Acquire) || guard.connection != connection {
                return;
            }
            if denied {
                guard.rank_denied.insert(uid.clone());
            }
            if guard.generation == g {
                cache
                    .lock()
                    .unwrap()
                    .record(uid, result, denied, Instant::now());
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn solo_only() {
        let rank = |q: Value| parse(&json!({"queueMap":{"RANKED_SOLO_5x5":q}}));
        assert_eq!(
            rank(json!({"tier":"GOLD","division":"III","leaguePoints":0})),
            SoloRank::Ranked {
                tier: "GOLD".into(),
                division: Some("III".into()),
                lp: 0
            }
        );
        assert_eq!(
            rank(json!({"tier":"MASTER","leaguePoints":420})),
            SoloRank::Ranked {
                tier: "MASTER".into(),
                division: None,
                lp: 420
            }
        );
        assert_eq!(rank(json!({"tier":"UNRANKED"})), SoloRank::Unranked);
        assert_eq!(
            rank(json!({"tier":"GOLD","division":"I"})),
            SoloRank::Unknown
        );
        assert_eq!(
            parse(&json!({"queueMap":{"RANKED_FLEX_SR":{"tier":"UNRANKED"}}})),
            SoloRank::Unknown
        );
        assert_eq!(LiveSnapshot::default().solo_rank("p"), SoloRank::NotLoaded);
    }
    #[test]
    fn reveal_denial_and_owner_change() {
        let mut data = json!({"gameId":52,"myTeam":[],"theirTeam":[{"puuid":"p","gameName":"Player","nameVisibilityType":"HIDDEN"}]});
        let mut cache = Cache::default();
        let t = Instant::now();
        let st = history::State::default();
        let hidden = roster::parse("TEST", &data, true);
        assert!(cache.next(1, &hidden, t, &st).is_none());
        data["theirTeam"][0]["nameVisibilityType"] = json!("VISIBLE");
        let shown = roster::parse("TEST", &data, true);
        assert_ne!(scope("one", &hidden), scope("one", &shown));
        let uid = cache.next(2, &shown, t, &st).unwrap();
        let (denied, _) = fetch(&uid, |path| {
            assert_eq!(path, "/lol-ranked/v1/ranked-stats/p");
            Err("403".into())
        });
        assert_eq!(denied, SoloRank::Failed);
        cache.record(uid, denied, true, t);
        assert!(
            cache
                .next(2, &shown, t + Duration::from_secs(999), &st)
                .is_none()
        );
        assert_ne!(scope("one", &shown), scope("two", &shown));
        assert!(cache.snapshot(3).is_empty());
        assert!(cache.next(3, &hidden, t, &st).is_none());
        assert!(cache.values.is_empty());
    }

    #[test]
    fn retry_order() {
        let mut m = roster::parse(
            "TEST",
            &json!({"myTeam":[{"puuid":"a","gameName":"Alpha"},{"puuid":"b","gameName":"Bravo"}]}),
            true,
        );
        let key = scope("me", &m);
        m.participants.reverse();
        assert_eq!(scope("me", &m), key);
        let mut c = Cache::default();
        let t = Instant::now();
        let st = history::State::default();
        for (secs, id) in [
            (0, "b"),
            (0, ""),
            (1, "a"),
            (14, ""),
            (15, "b"),
            (75, "b"),
            (255, "b"),
            (999, ""),
        ] {
            let now = t + Duration::from_secs(secs);
            let uid = c.next(1, &m, now, &st).unwrap_or_default();
            assert_eq!(uid, id);
            if !uid.is_empty() {
                c.record(
                    uid,
                    if id == "a" {
                        SoloRank::Unranked
                    } else if secs == 0 {
                        SoloRank::Failed
                    } else {
                        SoloRank::Unknown
                    },
                    false,
                    now,
                );
            }
        }
        assert!(matches!(
            parse(
                &json!({"queues":[{"queueType":"RANKED_SOLO_5x5","tier":"Gold","division":"ii","leaguePoints":10}]})
            ),
            SoloRank::Ranked { .. }
        ));
    }
}
