use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct History {
    open: Option<Panel>,
}
struct Panel {
    cursor: league_bridge::older::Cursor,
    scope: Scope,
    polls: u8,
    connected: bool,
    last: std::time::Instant,
    result: Option<Pairs>,
}
#[derive(PartialEq, Eq)]
struct Scope {
    owner: String,
    region: String,
    patch: String,
    hero: i64,
    stats: i64,
    dictionary: i64,
    ids: Vec<i64>,
}
#[derive(Default)]
struct Pairs {
    regular: PairCounts,
    custom: PairCounts,
}
#[derive(Default)]
struct PairCounts {
    total: usize,
    counts: HashMap<(i64, i64), usize>,
}
pub(super) fn version(v: &str, patch: &str) -> bool {
    let valid = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let mut parts = patch.split('.');
    let (Some(major), Some(minor)) = (parts.next(), parts.next()) else {
        return false;
    };
    if ![major, minor].into_iter().all(|p| valid(p) && !p.starts_with('0'))
        || parts.next().is_some_and(|p| !valid(p))
        || parts.next().is_some()
    {
        return false;
    }
    // Game builds can append several numeric components.
    let mut build = v.split('.');
    build.next() == Some(major) && build.next() == Some(minor) && build.all(valid)
}

#[test]
fn patch_compatibility() {
    assert!(version("16.24", "16.24.1"));
    assert!(version("16.24.1", "16.24"));
    assert!(version("16.24.2.123", "16.24.1"));
    assert!(!version("16.25", "16.24.1"));
    assert!(!version("16.24", "16.24.x"));
}
fn pair(a: i64, b: i64) -> (i64, i64) {
    (a.min(b), a.max(b))
}
impl Pairs {
    fn build(s: &Scope, games: &[MatchRecord], db: &Storage) -> Option<Self> {
        // Exclude temporary search/page records. Only use already loaded participants.
        let archived: HashSet<_> = db
            .list_matches()
            .ok()?
            .into_iter()
            .filter(|m| {
                m.source == "sgp"
                    && core_model::is_hex_display_queue(m.queue_id)
                    && version(&m.game_version, &s.patch)
                    && concrete_platform(&m.platform_id).as_ref() == Some(&s.region)
            })
            .map(|m| (crate::platform_code(&m.platform_id), m.game_id, m.queue_id, m.archived_at))
            .collect();
        let mut out = Self::default();
        let mut seen = HashMap::new();
        for m in games {
            if m.source != "sgp"
                || m.game_id <= 0
                || m.archived_at <= 0
                || !archived.contains(&(crate::platform_code(&m.platform_id), m.game_id, m.queue_id, m.archived_at))
            {
                continue;
            }
            let mut mine = m.participants.iter().filter(|p| p.puuid == s.owner);
            let Some(p) = mine.next() else { continue };
            let ids = (|| {
                if mine.next().is_some()
                    || p.game_id != m.game_id
                    || !core_model::same_platform(&p.platform_id, &m.platform_id)
                    || p.champion_id != s.hero
                    || !core_model::is_hex_display_queue(m.queue_id)
                    || m.game_duration <= 0
                    || m.game_creation <= 0
                    || m.winning_team_id <= 0 || !m.participants.iter().any(|q| q.team_id == m.winning_team_id)
                    || p.team_id <= 0
                    || !version(&m.game_version, &s.patch)
                    || p.augments.len() > 6
                    || !p.augments.iter().any(|x| *x > 0)
                {
                    return None;
                }
                let mut ids: Vec<_> = p
                    .augments
                    .iter()
                    .copied()
                    .filter(|x| s.ids.contains(x))
                    .collect();
                ids.sort_unstable();
                ids.dedup();
                Some((core_model::is_hex_custom_queue(m.queue_id), ids))
            })();
            seen.entry(m.game_id)
                .and_modify(|old| {
                    if *old != ids {
                        *old = None
                    }
                })
                .or_insert(ids);
        }
        for (custom, ids) in seen.into_values().flatten() {
            let out = if custom { &mut out.custom } else { &mut out.regular };
            out.total += 1;
            for (i, &a) in ids.iter().enumerate() {
                for &b in &ids[..i] {
                    *out.counts.entry((b, a)).or_default() += 1;
                }
            }
        }
        Some(out)
    }
}
impl PairCounts {
    fn together(&self, a: i64, b: i64) -> usize {
        self.counts.get(&pair(a, b)).copied().unwrap_or_default()
    }
}

impl Scope {
    fn allowed(app: &Dashboard) -> Option<&str> {
        let (region, owner) = app.login.as_ref()?;
        let card = app.connected.as_ref()?;
        (app.page == 0
            && app.hero_detail
            && app.live.is_none()
            && app.bench.is_empty()
            && app.sidebar_verified
            && !app.region_pending
            && app.automation.history
            && app.automation.archive
            && app.account == *owner
            && app.owned_cache_region().as_ref() == Some(region)
            && league_bridge::public_identity(owner, &card.name)
            && app.selected.as_ref().is_none_or(|id| id == owner)
            && concrete_platform(&card.region).as_ref() == Some(region)
            && crate::metaui::has_augment_stats(&app.meta)
            && app.dict.source == "cdragon"
            && version(&app.dict.patch_version, &app.meta.patch_version)
            && app.worker.as_ref()?.recent_ready())
        .then_some(region)
    }
    fn matches(&self, app: &Dashboard) -> bool {
        Self::allowed(app) == Some(self.region.as_str())
            && self.owner == app.account
            && self.patch == app.meta.patch_version
            && self.stats == app.meta.updated_at
            && self.dictionary == app.dict.updated_at
    }
}
impl History {
    // Each ChampSelect/InProgress poll emits Live, even when its roster is empty.
    // Wait across two further polls on the same cursor generation before reading.
    pub(super) fn observe(&mut self, event: &BridgeEvent) {
        match event {
            BridgeEvent::Connected(..) => {
                if let Some(p) = &mut self.open {
                    p.connected = true;
                    p.last = std::time::Instant::now();
                }
            }
            // Cached follows roster publication at the end of a connected poll.
            BridgeEvent::Cached(region, _) => {
                if let Some(p) = &mut self.open
                    && std::mem::take(&mut p.connected)
                    && concrete_platform(region).as_ref() == Some(&p.scope.region)
                {
                    p.polls = p.polls.saturating_add(1);
                }
            }
            _ => self.open = None,
        }
    }
    pub(super) fn current(&self, app: &Dashboard) -> bool {
        self.open.as_ref().is_some_and(|p| {
            p.scope.matches(app)
                && p.cursor.valid()
                && p.last.elapsed() < std::time::Duration::from_secs(4)
        })
    }
    pub(super) fn show(&mut self, app: &Dashboard, ui: &mut Ui, hero: i64, ids: &[i64]) {
        if !self.current(app)
            || self
                .open
                .as_ref()
                .is_some_and(|p| p.scope.hero != hero || p.scope.ids != ids)
        {
            self.open = None;
        }
        if self.open.is_none() {
            if hero <= 0 || !(2..=4).contains(&ids.len()) {
                return;
            }
            let Some(region) = Scope::allowed(app) else {
                return;
            };
            if app.games.is_empty()
                || ids
                    .iter()
                    .any(|id| *id <= 0 || metaui::title(&app.dict, *id).is_none())
                || !ui.button("查看本人搭配记录").clicked()
            {
                return;
            }
            let Some(cursor) = app
                .worker
                .as_ref()
                .and_then(|w| w.older_history(&app.account, region, &app.account).ok())
            else {
                return;
            };
            self.open = Some(Panel {
                cursor,
                scope: Scope {
                    owner: app.account.clone(),
                    region: region.into(),
                    patch: app.meta.patch_version.clone(),
                    hero,
                    stats: app.meta.updated_at,
                    dictionary: app.dict.updated_at,
                    ids: ids.to_vec(),
                },
                polls: 0,
                connected: false,
                last: std::time::Instant::now(),
                result: None,
            });
            return;
        }
        let Some(p) = self.open.as_mut() else { return };
        if p.polls < 2 {
            ui.text("正在核对本人记录…").muted();
            return;
        }
        if p.result.is_none() {
            p.result = Pairs::build(&p.scope, &app.games, &app.db);
            if !p.cursor.valid() || !p.scope.matches(app) || p.result.is_none() {
                self.open = None;
                return;
            }
        }
        let Some(data) = &p.result else { return };
        if data.regular.total == 0 && data.custom.total == 0 {
            ui.text("暂无本英雄的有效结算").muted();
        }
        for (label, data) in [("匹配", &data.regular), ("自定义", &data.custom)] {
            if data.total == 0 { continue; }
            ui.text(format!("本人历史 · {label} · 合格结算 {} 场", data.total))
                .font_bold();
            for (i, &a) in ids.iter().enumerate() {
                for (j, &b) in ids.iter().enumerate().skip(i + 1) {
                    let n = data.together(a, b);
                    if n > 0 {
                        ui.text(format!("候选 {} 和 {} · 共同持有 {n} 场", i + 1, j + 1));
                    }
                }
            }
            if data.counts.is_empty() {
                ui.text("所选候选未共同持有").muted();
            }
        }
        let date = |ms| {
            chrono::DateTime::from_timestamp_millis(ms)
                .filter(|_| ms > 0)
                .map(|t| t.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "日期未知".into())
        };
        ui.text(format!(
            "统计 {} · 字典 {}",
            date(p.scope.stats),
            date(p.scope.dictionary)
        ))
        .muted();
        if ui.button("收起记录").clicked() {
            self.open = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archived_owner_only() -> Result<()> {
        let mut db = Storage::open(":memory:")?;
        let mut scope = Scope {
            owner: "own".into(),
            region: "HN1".into(),
            patch: "16.24".into(),
            hero: 9,
            stats: 1,
            dictionary: 1,
            ids: vec![3, 1, 2],
        };
        let mut games = vec![];
        for id in 1..=14 {
            let region = if id == 4 { "HN2" } else { "HN1" };
            let raw = serde_json::json!({"gameId":id,"queueId":2400,"gameCreation":123,"gameDuration":900,"gameVersion":"16.24.3.4","participants":[{"teamId":100,"championId":9,"puuid":"own","riotIdGameName":"测试","playerAugment1":1,"playerAugment2":1,"playerAugment3":3},{"teamId":200,"win":true,"championId":9,"puuid":"other","riotIdGameName":"测试","playerAugment1":2,"playerAugment2":3}]});
            let mut m = league_bridge::parse_sgp_match_json(region, raw.to_string().as_bytes())?;
            let p = m
                .participants
                .iter_mut()
                .find(|p| p.puuid == "own")
                .unwrap();
            match id {
                1 => m.queue_id = 2410,
                2 => { m.queue_id = 2450; p.augments = vec![2]; }
                12 => m.queue_id = 3240,
                13 => m.queue_id = 3270,
                14 => m.queue_id = 3280,
                3 => p.puuid = "same-name".into(),
                5 => m.game_version.clear(),
                6 => m.game_version = "16.240".into(),
                7 => m.queue_id = 450,
                8 => m.winning_team_id = 0,
                9 => p.champion_id = 1,
                10 => p.augments.clear(),
                11 => {
                    games.push(m);
                    continue;
                }
                _ => {}
            }
            db.upsert_match(&m, None)?;
            games.push(db.get_match_detail(region, id)?.unwrap());
        }
        assert_eq!(Pairs::build(&scope, &games[7..8], &db).unwrap().regular.total, 0);
        games.push(games[0].clone());
        assert_eq!(
            Pairs::build(&scope, &games, &Storage::open(":memory:")?)
                .unwrap()
                .regular.total,
            0
        );
        let data = Pairs::build(&scope, &games, &db).unwrap();
        assert_eq!(
            (data.regular.total, data.regular.together(3, 1), data.regular.together(2, 3)),
            (2, 1, 0)
        );
        assert_eq!((data.custom.total, data.custom.together(3, 1)), (3, 3));
        scope.hero = 10;
        assert_eq!(Pairs::build(&scope, &games, &db).unwrap().regular.total, 0);
        scope.hero = 9;
        scope.patch = "16.25".into();
        assert_eq!(Pairs::build(&scope, &games, &db).unwrap().regular.total, 0);
        Ok(())
    }
}
