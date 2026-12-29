include!("player_tabs.rs");
include!("match_timeline.rs");
include!("match_build.rs");
include!("match_events.rs");
use super::*;
fn profile_key(platform: &str, id: &str) -> String {
    format!("region:{}:{platform}:{id}", platform.len())
}
fn role_text(value: &str) -> String {
    let mut words = Vec::new();
    for token in value.split(['.', '/']).map(str::trim) {
        let word = match token {
            "TOP" => "上路",
            "JUNGLE" => "打野",
            "MID" | "MIDDLE" => "中路",
            "BOTTOM" | "BOT" => "下路",
            "UTILITY" | "SUPPORT" => "辅助",
            "FILL" => "补位",
            "PRIMARY" => "主选",
            "SECONDARY" => "副选",
            "AUTOFILL" => "系统补位",
            "FILL_PRIMARY" => "主选补位",
            "FILL_SECONDARY" => "副选补位",
            "NONE" | "UNSELECTED" | "" => continue,
            other => other,
        };
        words.push(word);
    }
    if words.is_empty() {
        "—".into()
    } else {
        words.join("/")
    }
}
fn metric_matches(group: &str, label: &str, key: &str, q: &str) -> bool {
    [group, label, key]
        .iter()
        .any(|s| s.to_lowercase().contains(q))
}

use ParticipantRecord as P;
fn kda(p: &P) -> f64 {
    (p.kills + p.assists) as f64 / p.deaths.max(1) as f64
}
// The archive event clears Dashboard.details. Keep only summary columns across frames.
include!("match_team.rs");
type ResultsByPlayer = std::collections::HashMap<String, core_model::ParticipantResult>;
struct Records<'a>(
    std::cell::Ref<'a, Details>,
    Option<&'a ResultsByPlayer>,
    Option<&'a ResultsByPlayer>,
);
impl<'a> Records<'a> {
    fn new(rows: std::cell::Ref<'a, Details>) -> Self {
        Self(rows, None, None)
    }
    fn with_pages(mut self, pages: &'a Paging) -> Self {
        self.1 = Some(&pages.results);
        self
    }
    fn page_result(&self, key: &str) -> Option<core_model::ParticipantResult> {
        self.1
            .and_then(|rows| rows.get(key))
            .or_else(|| self.2.and_then(|rows| rows.get(key)))
            .copied()
    }
}
fn record_key(platform: &str, game: i64, id: &str) -> String {
    format!("{}:{platform}:{game}:{id}", platform.len())
}
fn participant_key(p: &P) -> String {
    record_key(&p.platform_id, p.game_id, &p.puuid)
}
fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, count) = values.fold((0., 0), |(s, c), v| (s + v, c + 1));
    (count > 0).then(|| sum / count as f64)
}
fn solo_label(value: Option<f64>) -> Option<String> {
    let n = value?;
    let shown = format!("{n:.1}");
    (n > 0. && shown != "0.0").then(|| format!("场均单杀 {shown}"))
}
fn archive_metric(k: &str) -> bool {
    matches!(
        k,
        "kills"
            | "deaths"
            | "assists"
            | "win"
            | core_model::MATCH_RESULT
            | "teamEarlySurrendered"
            | "excludedFromAnalysis"
            | "gameEndedInEarlySurrender"
            | "kda"
            | "goldEarned"
            | "goldPerMinute"
            | "totalHeal"
            | "totalMinionsKilled"
            | "neutralMinionsKilled"
            | "totalHealsOnTeammates"
            | "totalUnitsHealed"
            | "doubleKills"
            | "tripleKills"
            | "quadraKills"
            | "pentaKills"
            | "damageDealtToTurrets"
            | "historyCount"
            | "mapId"
            | "playerSubteamId"
            | "maxCsAdvantageOnLaneOpponent"
            | "knockEnemyIntoTeamAndKill"
            | "timeCCingOthers"
            | "totalTimeSpentDead"
            | "damageSelfMitigated"
            | "physicalDamageDealtToChampions"
            | "magicDamageDealtToChampions"
            | "trueDamageDealtToChampions"
            | "physicalDamageTaken"
            | "magicDamageTaken"
            | "trueDamageTaken"
            | "teamDamagePercentage"
            | "damageTakenOnTeamPercentage"
            | "soloKills"
            | "killParticipation"
            | "totalDamageDealtToChampions"
            | "totalDamageTaken"
            | "totalDamageShieldedOnTeammates"
    )
}

fn interrupted(root: &serde_json::Value) -> bool {
    let game = root
        .get("json")
        .or_else(|| root.get("info"))
        .unwrap_or(root);
    game["endOfGameResult"].as_str().is_some_and(|v| {
        v.to_ascii_uppercase().contains("ABORT") || v.to_ascii_uppercase().contains("REMAKE")
    })
}
fn standard_sides(m: &MatchRecord) -> bool {
    [100, 200]
        .iter()
        .all(|&id| m.participants.iter().any(|p| p.team_id == id))
        && m.participants
            .iter()
            .all(|p| matches!(p.team_id, 100 | 200))
}
fn outcome_bg(t: &Theme, win: Option<bool>, mine: bool) -> Color {
    match win {
        Some(true) => t.success,
        Some(false) => t.danger,
        None => t.muted,
    }
    .alpha(if mine { 0.22 } else { 0.12 })
}
impl Records<'_> {
    fn outcome(&self, m: &MatchRecord, team: i64) -> Option<bool> {
        if !standard_sides(m) || !matches!(m.winning_team_id, 100 | 200) {
            return None;
        }
        let mut result = None;
        for p in &m.participants {
            let win = self.win(p)?;
            if win != (p.team_id == m.winning_team_id) {
                return None;
            }
            if p.team_id == team {
                result = Some(win);
            }
        }
        result
    }
    fn value(&self, p: &P, key: &str, fallback: i64) -> Option<f64> {
        match self.0.get(&participant_key(p)) {
            Some(row) => row.get(key).copied(),
            None => Some(fallback as f64),
        }
    }
    fn participation_pct(&self, m: &MatchRecord, p: &P) -> Option<f64> {
        kill_participation(m, p, |q| self.0.get(&participant_key(q)))
    }
    fn participation(&self, m: &MatchRecord, p: &P) -> String {
        self.participation_pct(m, p)
            .map_or_else(|| "—".into(), |v| format!("{v:.0}%"))
    }
    fn gpm(&self, m: &MatchRecord, p: &P) -> String {
        let n = match self.0.get(&participant_key(p)) {
            Some(row) => row.get("goldPerMinute").copied().unwrap_or(f64::NAN),
            None => p.gold_earned as f64 * 60. / valid_duration(m),
        };
        display_value("每分钟金币", n)
    }
    fn result_of(&self, p: &P) -> core_model::ParticipantResult {
        use core_model::ParticipantResult::*;
        let key = participant_key(p);
        let Some(row) = self.0.get(&key) else {
            return self
                .page_result(&key)
                .unwrap_or_else(|| core_model::participant_result(p, None));
        };
        if let Some(code) = row.get(core_model::MATCH_RESULT) {
            return core_model::ParticipantResult::from_code(*code as i64);
        }
        if row.contains_key("interrupted") {
            return Unknown;
        }
        core_model::compute_result(
            None,
            row.get("gameEndedInEarlySurrender").map(|v| *v == 1.),
            row.get("teamEarlySurrendered").map(|v| *v == 1.),
            match row.get("win").copied() {
                Some(1.) => Some(true),
                Some(0.) => Some(false),
                _ => None,
            },
        )
    }
    fn compact_result(&self, p: &P) -> &'static str {
        use core_model::ParticipantResult::*;
        match self.result_of(p) {
            Win => "胜",
            Loss => "负",
            Remake => "重",
            Abort => "中止",
            Unknown => "—",
        }
    }
    fn win(&self, p: &P) -> Option<bool> {
        self.result_of(p).counted_win()
    }
    fn ratio(&self, p: &P) -> Option<f64> {
        if let Some(n) = self.0.get(&participant_key(p)).and_then(|r| r.get("kda")) {
            return Some(*n);
        }
        Some(
            (self.value(p, "kills", p.kills)? + self.value(p, "assists", p.assists)?)
                / self.value(p, "deaths", p.deaths)?.max(1.),
        )
    }
    fn kda_label(&self, p: &P) -> String {
        self.ratio(p)
            .map_or_else(|| "KDA —".into(), |v| format!("KDA {v:.2}"))
    }
    fn score(&self, p: &P) -> String {
        [
            ("kills", p.kills),
            ("deaths", p.deaths),
            ("assists", p.assists),
        ]
        .map(|(k, v)| self.value(p, k, v).map_or("—".into(), |n| n.to_string()))
        .join("/")
    }
    fn rates(&self, h: &[&P]) -> (Option<f64>, Option<f64>) {
        (
            mean(h.iter().filter_map(|p| self.win(p).map(|v| v as u8 as f64))),
            mean(h.iter().filter_map(|p| self.ratio(p))),
        )
    }
    fn stats(&self, h: &[&P]) -> (String, String) {
        let (w, k) = self.rates(h);
        format_rates(w, k)
    }
}
fn format_rates(w: Option<f64>, k: Option<f64>) -> (String, String) {
    (
        w.map_or("—".into(), |v| format!("{:.0}%", 100. * v)),
        k.map_or("—".into(), |v| format!("{v:.2}")),
    )
}
fn start_ms(raw: i64) -> Option<i64> {
    // Match records expose gameCreation. Reject placeholders and implausible units.
    Some(match raw {
        1_230_768_000..=4_102_444_799 => raw * 1000,
        1_230_768_000_000..=4_102_444_799_999 => raw,
        _ => return None,
    })
}

fn archived_start(root: &serde_json::Value) -> Option<i64> {
    let game = root.get("json").unwrap_or(root);
    [game.get("info"), Some(game), root.get("info"), Some(root)]
        .into_iter()
        .flatten()
        .find_map(|v| {
            let t = &v["gameStartTimestamp"];
            start_ms(t.as_i64().or_else(|| t.as_str()?.parse().ok())?)
        })
}

impl Records<'_> {
    fn start(&self, m: &MatchRecord) -> i64 {
        self.0
            .get(&format!(
                "start:{}",
                record_key(&m.platform_id, m.game_id, "")
            ))
            .and_then(|row| row.get("ms"))
            .map_or(m.game_creation, |&v| v as i64)
    }
}

// Two 12px text lines and a 2px gap. Snap each independent list to whole games.
fn roster_history_height(ui: &Ui, chrome: i32, header: i32, count: usize) -> i32 {
    let available = (ui.window_size().1 as i32 - chrome) / 2 - header;
    (available / 26).max(2).min(count as i32) * 26
}

fn start_label(raw: i64, compact: bool) -> String {
    start_ms(raw)
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format(if compact {
                    "%m/%d %H:%M"
                } else {
                    "%Y-%m-%d %H:%M"
                })
                .to_string()
        })
        .unwrap_or_default()
}

fn match_mode(m: &MatchRecord) -> String {
    core_model::queue_name(m.queue_id, None)
}

fn match_identity(m: &MatchRecord) -> String {
    format!(
        "{} · {} #{}",
        match_mode(m),
        crate::region_label(&m.platform_id),
        m.game_id
    )
}

fn match_time(records: &Records<'_>, m: &MatchRecord) -> String {
    let date = start_label(records.start(m), false);
    if date.is_empty() {
        duration(m)
    } else if m.game_duration <= 0 {
        date
    } else {
        format!("{date} · {}", duration(m))
    }
}
fn duration(m: &MatchRecord) -> String {
    if m.game_duration <= 0 {
        return "—".into();
    }
    format!(
        "时长 {:02}:{:02}",
        m.game_duration / 60,
        m.game_duration % 60
    )
}
// Frame-local, keyed by identity so team sorting and account changes cannot move labels.
#[derive(Default)]
struct PrivacyBadges<'a>(std::collections::HashMap<&'a str, &'static str>);

#[derive(Clone, Copy)]
enum BadgeView<'a> {
    Profile(&'a P),
    Teams,
    All,
    Live,
}

impl<'a> PrivacyBadges<'a> {
    fn collect(
        m: &'a MatchRecord,
        account: Option<&str>,
        view: BadgeView<'_>,
        signals: impl Fn(&str, &P) -> (bool, bool),
    ) -> Self {
        let Some(account) = account else {
            return Self::default();
        };
        Self(
            m.participants
                .iter()
                .filter(|p| {
                    (match view {
                        BadgeView::Profile(selected) => std::ptr::eq(*p, selected),
                        BadgeView::Teams => matches!(p.team_id, 100 | 200),
                        BadgeView::All | BadgeView::Live => true,
                    }) && disclosed(m, p)
                        && league_bridge::public_identity(
                            &p.puuid,
                            core_model::riot_id_parts(&p.riot_name, "").0,
                        )
                })
                .filter_map(|p| {
                    let label = match signals(account, p) {
                        (true, _) => "生涯隐藏",
                        (false, true) => "战绩受限",
                        _ => return None,
                    };
                    Some((p.puuid.as_str(), label))
                })
                .collect(),
        )
    }

    fn draw(&self, ui: &mut Ui, p: &P) {
        if let Some(label) = self.0.get(p.puuid.as_str()) {
            chip(ui, label, ui.theme().foreground);
        }
    }
}

impl Dashboard {
    fn privacy_badges<'a>(&self, m: &'a MatchRecord, view: BadgeView<'_>) -> PrivacyBadges<'a> {
        let live = matches!(view, BadgeView::Live);
        let Some(worker) = &self.worker else {
            return PrivacyBadges::default();
        };
        if m.source.eq_ignore_ascii_case("demo") || (!live && (m.source != "sgp" || m.game_id <= 0))
        {
            return PrivacyBadges::default();
        }
        PrivacyBadges::collect(m, self.verified_player(m), view, |account, p| {
            let hidden = if matches!(view, BadgeView::Profile(_)) {
                worker.cached_profile_hidden(account, &m.platform_id, &p.puuid)
            } else if live {
                worker.profile_hidden(account, &m.platform_id, &p.puuid, &p.riot_name)
            } else {
                worker.archived_profile_hidden(account, m, &p.puuid, &p.riot_name)
            };
            let restricted = !hidden
                && worker.history_restricted(account, &m.platform_id, &p.puuid, &p.riot_name);
            (hidden, restricted)
        })
    }
}

fn name(p: &P) -> String {
    core_model::riot_id(&p.riot_name, &p.riot_tag)
}
fn detail_layout(m: &MatchRecord) -> (i32, usize) {
    let longest = m
        .participants
        .iter()
        .map(|p| name(p).chars().count())
        .max()
        .unwrap_or(0);
    let width = longest.clamp(8, 12);
    (width as i32 * 13 + 8, longest.div_ceil(width))
}
fn short_name(p: &P) -> String {
    let (base, tag) = core_model::riot_id_parts(&p.riot_name, &p.riot_tag);
    let limit = 9usize
        .saturating_sub(if tag.is_empty() {
            0
        } else {
            1 + tag.chars().count().div_ceil(2)
        })
        .max(1);
    if base.chars().count() <= limit {
        return name(p);
    }
    let prefix: String = base.chars().take(limit).collect();
    core_model::riot_id(&format!("{prefix}…"), tag)
}

fn kill_participation<'a>(
    m: &MatchRecord,
    p: &P,
    row: impl Fn(&P) -> Option<&'a std::collections::BTreeMap<String, f64>>,
) -> Option<f64> {
    if let Some(&ratio) = row(p).and_then(|r| r.get("killParticipation")) {
        return (0.0..=1.0).contains(&ratio).then_some(100. * ratio);
    }
    // A partial roster cannot supply the team kill denominator.
    let team = m.participants.iter().filter(|q| q.team_id == p.team_id);
    if !matches!(p.team_id, 100 | 200) || team.clone().count() != 5 {
        return None;
    }
    let stat = |q: &P, key: &str, fallback: i64| {
        let v = match row(q) {
            Some(r) => *r.get(key)?,
            None if row(p).is_none() => fallback as f64,
            None => return None,
        };
        (v >= 0. && v.is_finite()).then_some(v)
    };
    let total = team
        .map(|q| stat(q, "kills", q.kills))
        .sum::<Option<f64>>()?;
    let involved = stat(p, "kills", p.kills)? + stat(p, "assists", p.assists)?;
    (total > 0. && involved <= total).then(|| 100. * involved / total)
}

fn percent(m: &MatchRecord, p: &P) -> [i64; 3] {
    shares(m, p).map(|n| n.round() as i64)
}
fn shares(m: &MatchRecord, p: &P) -> [f64; 3] {
    let share = |n: i64, f: fn(&P) -> i64| {
        let total = m
            .participants
            .iter()
            .filter(|q| q.team_id == p.team_id)
            .map(f)
            .sum::<i64>();
        if total > 0 {
            100. * n as f64 / total as f64
        } else {
            0.0
        }
    };
    [
        share(p.total_damage_dealt_to_champions, |q| {
            q.total_damage_dealt_to_champions
        }),
        share(p.total_damage_taken, |q| q.total_damage_taken),
        kill_participation(m, p, |_| None).unwrap_or(f64::NAN),
    ]
}
// Cumulative endpoints keep the final edge independent of component rounding.
fn split_edges(total: f64, peak: f64, parts: [Option<f64>; 3]) -> (f32, Option<[f32; 2]>) {
    let end = if peak > 0. {
        94. * (total / peak).clamp(0., 1.) as f32
    } else {
        0.
    };
    if let [Some(a), Some(b), Some(c)] = parts {
        let sum = a + b + c;
        if a >= 0. && b >= 0. && c >= 0. && sum > 0. && sum.is_finite() {
            return (
                end,
                Some([end * (a / sum) as f32, end * ((a + b) / sum) as f32]),
            );
        }
    }
    (end, None)
}

#[test]
fn overview_damage_edges() {
    let partial = [Some(30.), None, Some(20.)];
    assert_eq!(split_edges(100., 100., partial), (94., None));
    assert_eq!(split_edges(0., 100., partial), (0., None));
    assert_eq!(split_edges(100., 200., [Some(0.); 3]), (47., None));
    assert_eq!(
        split_edges(100., 200., [Some(30.), Some(10.), Some(20.)]),
        (47., Some([23.5, 47. * (40. / 60.)]))
    );
}

fn split(ui: &mut Ui, parts: [Option<f64>; 3], total: Option<f64>, peak: f64, share: String) {
    let t = ui.theme();
    ui.row().items_center().gap(5).children(|ui| {
        ui.canvas(94, 7).paint(|p| {
            let Some(total) = total else { return };
            p.rounded(Rect::new(0., 0., 94., 7.), 2., t.border);
            let (end, edges) = split_edges(total, peak, parts);
            if let Some([a, b]) = edges {
                for (x, right, c) in [(0., a, 0xff855b), (a, b, 0x54bcff), (b, end, 0xffffff)] {
                    if right > x {
                        p.rounded(Rect::new(x, 0., right - x, 7.), 0., Color::hex(c));
                    }
                }
            } else if end > 0. {
                p.rounded(Rect::new(0., 0., end, 7.), 0., t.accent);
            }
        });
        let n = total.map_or("—".into(), |v| v.to_string());
        ui.text(format!("{n} · {share}")).text_size(12);
    });
}
fn result(ui: &mut Ui, win: bool) {
    if win {
        ui.badge("胜利").success();
    } else {
        ui.badge("失败").danger();
    }
}
fn track(ui: &mut Ui, n: f64, peak: f64, c: Color) {
    if !n.is_finite() {
        return;
    }
    ui.canvas(64, 5).paint(|p| {
        p.rounded(Rect::new(0., 0., 64., 5.), 2., c.alpha(0.16));
        if n > 0. && peak > 0. {
            p.rounded(
                Rect::new(0., 0., 64. * (n / peak).min(1.) as f32, 5.),
                2.,
                c,
            );
        }
    });
}
fn amount_row(group: &str, key: &str) -> bool {
    matches!(group, "伤害数据" | "治疗") && key != "totalUnitsHealed"
        || matches!(key, "totalDamageDealtToChampions" | "totalDamageTaken")
}
impl Records<'_> {
    fn amount(&self, p: &P, key: &str, get: fn(&P) -> i64) -> Option<f64> {
        self.value(p, key, get(p)).filter(|n| n.is_finite())
    }
    fn peak(&self, m: &MatchRecord, key: &str, get: fn(&P) -> i64) -> f64 {
        m.participants
            .iter()
            .filter_map(|p| self.amount(p, key, get))
            .fold(0., f64::max)
    }
}
type Amount = fn(&P) -> i64;
struct BarMetric {
    column: usize,
    key: &'static str,
    get: Amount,
    peak: f64,
}
fn bar_metrics(records: &Records, m: &MatchRecord, tab: usize) -> Vec<BarMetric> {
    let columns: &[(usize, &'static str, Amount)] = match tab {
        0 => &[
            (0, "totalDamageDealtToChampions", |p| {
                p.total_damage_dealt_to_champions
            }),
            (1, "totalDamageTaken", |p| p.total_damage_taken),
        ],
        1 => &[
            (0, "physicalDamageDealtToChampions", |q| {
                q.physical_damage_dealt_to_champions
            }),
            (1, "magicDamageDealtToChampions", |q| {
                q.magic_damage_dealt_to_champions
            }),
            (2, "trueDamageDealtToChampions", |q| {
                q.true_damage_dealt_to_champions
            }),
            (3, "totalDamageDealtToChampions", |q| {
                q.total_damage_dealt_to_champions
            }),
            (4, "physicalDamageTaken", |q| q.physical_damage_taken),
            (5, "magicDamageTaken", |q| q.magic_damage_taken),
            (6, "trueDamageTaken", |q| q.true_damage_taken),
            (7, "totalDamageTaken", |q| q.total_damage_taken),
            (8, "damageSelfMitigated", |q| q.damage_self_mitigated),
        ],
        _ => &[
            (0, "totalHeal", |q| q.total_heal),
            (1, "totalHealsOnTeammates", |q| q.total_heals_on_teammates),
            (2, "totalDamageShieldedOnTeammates", |q| {
                q.total_damage_shielded_on_teammates
            }),
            (5, "damageSelfMitigated", |q| q.damage_self_mitigated),
        ],
    };
    columns
        .iter()
        .map(|&(column, key, get)| BarMetric {
            column,
            key,
            get,
            peak: records.peak(m, key, get),
        })
        .collect()
}
impl Dashboard {
    pub(super) fn archive_navigation(&self) -> impl FnOnce(&mut Dashboard) + use<> {
        let key = |i: usize| {
            self.games
                .get(i)
                .map(|m| (m.platform_id.clone(), m.game_id))
        };
        let current = key(self.index);
        let was_ambiguous = self
            .profile
            .as_ref()
            .is_some_and(|x| self.ambiguous_profile(&x.puuid));
        let origin = self.origin.and_then(key);
        let previous = self
            .previous_player
            .as_ref()
            .and_then(|(i, id)| key(*i).map(|k| (k, id.clone())));
        move |app| {
            app.players.home.data = None;
            let locate = |(platform, game): (String, i64)| {
                app.games
                    .iter()
                    .position(|m| m.game_id == game && m.platform_id == platform)
            };
            let found = current.and_then(locate);
            app.index = found.unwrap_or(0);
            if found.is_none() {
                app.selected = None;
                app.profile = None;
                app.chart = None;
                app.previous_player = None;
                app.origin = None;
                return;
            }

            if !app.players.dirty
                && !was_ambiguous
                && app
                    .profile
                    .as_ref()
                    .is_some_and(|x| app.ambiguous_profile(&x.puuid))
            {
                app.profile = None;
            }
            if app.selected.as_ref().is_some_and(|id| {
                !app.games[app.index]
                    .participants
                    .iter()
                    .any(|p| p.puuid == *id)
            }) {
                app.profile = None;
                app.selected = None;
                app.chart = None;
            }
            app.origin = origin.and_then(locate);
            app.previous_player = previous.and_then(|(k, id)| {
                let i = locate(k)?;
                app.games[i]
                    .participants
                    .iter()
                    .any(|p| p.puuid == id)
                    .then_some((i, id))
            });
        }
    }
    fn summarize<'a>(db: &Storage, games: impl IntoIterator<Item = &'a MatchRecord>) -> Details {
        let mut summary = Details::new();
        for g in games.into_iter().filter(|g| g.platform_id != "DEMO") {
            let Ok(Some(bytes)) = db.raw(&g.platform_id, g.game_id) else {
                continue;
            };
            // The time, objectives and player stats share one archive decode.
            let root = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
            if let Some(ms) = archived_start(&root) {
                summary
                    .entry(format!(
                        "start:{}",
                        record_key(&g.platform_id, g.game_id, "")
                    ))
                    .or_default()
                    .insert("ms".into(), ms as f64);
            }
            cache_objectives(&mut summary, g, &bytes, &root);
            let stopped = interrupted(&root);
            let raw = core_model::history_metrics_from_value(&root, archive_metric);
            for p in &g.participants {
                let mut row = raw.get(&p.puuid).cloned().unwrap_or_default();
                row.retain(|k, _| archive_metric(k));
                if stopped {
                    let game = root
                        .get("json")
                        .or_else(|| root.get("info"))
                        .unwrap_or(&root);
                    let abort = game["endOfGameResult"]
                        .as_str()
                        .unwrap_or_default()
                        .to_ascii_uppercase()
                        .contains("ABORT");
                    let result = if abort {
                        core_model::ParticipantResult::Abort
                    } else {
                        core_model::ParticipantResult::Remake
                    };
                    row.insert(core_model::MATCH_RESULT.into(), result.code() as f64);
                    row.insert("interrupted".into(), 1.);
                }
                summary.insert(participant_key(p), row);
            }
        }
        summary
    }
    fn records<'a>(
        db: &Storage,
        games: &[MatchRecord],
        cache: &'a std::cell::RefCell<Option<(String, i64, Details)>>,
    ) -> Records<'a> {
        if cache.borrow().is_none() {
            let summary = Self::summarize(db, games);
            cache.replace(Some((String::new(), 0, summary)));
        }
        Records::new(std::cell::Ref::map(cache.borrow(), |v| {
            &v.as_ref().unwrap().2
        }))
    }
    fn history(&self, p: &P) -> Vec<(usize, &P)> {
        Self::history_at(&self.games, self.index, p)
    }
    fn history_at<'a>(games: &'a [MatchRecord], idx: usize, p: &P) -> Vec<(usize, &'a P)> {
        let Some(m) = games.get(idx) else {
            return Vec::new();
        };
        if !history_visible(m, p) {
            return Vec::new();
        }
        let mut seen = std::collections::HashSet::new();
        games
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                g.platform_id == m.platform_id
                    && (g.game_id == m.game_id
                        || (g.game_creation > 0 && g.game_creation < m.game_creation))
            })
            .filter_map(|(i, g)| {
                g.participants
                    .iter()
                    .find(|q| q.puuid == p.puuid && history_visible(g, q))
                    .filter(|_| seen.insert(g.game_id))
                    .map(|q| (i, q))
            })
            .collect()
    }
    fn focus(&self, m: &MatchRecord) -> Option<usize> {
        if self.players.nav.cutoff.is_some()
            && m.game_creation > self.games.get(self.index)?.game_creation
        {
            return None;
        }
        if let Some(id) = &self.selected {
            if self.games.get(self.index)?.platform_id != m.platform_id {
                return None;
            }
            return m.participants.iter().position(|p| &p.puuid == id);
        }
        m.participants
            .iter()
            .position(|p| self.mine(m, p))
            .or_else(|| (m.platform_id == "DEMO" && !m.participants.is_empty()).then_some(0))
    }
    fn note_toggle(ui: &mut Ui, profile: &Option<PlayerProfile>, dirty: bool, open: &mut bool) {
        let Some(p) = profile.as_ref().filter(|_| !dirty) else {
            return;
        };
        let label = if *open {
            "收起备注"
        } else if p.note.is_empty() && p.tag.is_empty() {
            "添加备注"
        } else {
            "查看备注"
        };
        if ui.button(label).clicked() {
            *open = !*open;
        }
    }
    fn profile_editor(
        ui: &mut Ui,
        dirty: &mut bool,
        profile: &mut Option<PlayerProfile>,
        status: &mut String,
        db: &Storage,
        game: &MatchRecord,
        previous: bool,
        editing: bool,
    ) -> bool {
        let editing = editing || *dirty;
        if !editing && !previous && status.is_empty() {
            return false;
        }
        let mut restore = false;
        let note_width =
            (ui.available_width() - if previous { 350. } else { 250. }).clamp(80., 300.);
        ui.row().gap(8).items_center().children(|ui| {
            if previous {
                restore = ui.button("返回原玩家").clicked();
            }
            if editing && let Some(player) = profile {
                *dirty |= ui
                    .text_input(&mut player.note)
                    .placeholder("备注")
                    .w(note_width)
                    .changed();
                *dirty |= ui
                    .text_input(&mut player.tag)
                    .placeholder("标签")
                    .w(160)
                    .changed();
                if ui.button("保存").clicked() {
                    let mut stored = player.clone();
                    stored.puuid = profile_key(&game.platform_id, &player.puuid);
                    *status = db.upsert_player(&stored).map_or_else(
                        |e| e.to_string(),
                        |_| {
                            *dirty = false;
                            "已保存".into()
                        },
                    );
                }
            }
            ui.text(status.as_str());
        });
        restore
    }
    fn review_body(&mut self, ui: &mut Ui) {
        if !self.players.home.detail {
            self.players.revealed = None;
            self.history_home(ui);
            return;
        }
        let t = ui.theme();
        let rows: Vec<_> = self
            .games
            .iter()
            .enumerate()
            .filter_map(|(i, m)| self.focus(m).map(|j| (i, j)))
            .collect();
        // Identity ambiguity has already been resolved. Prefer the current game, then the newest.
        let Some(pos) = rows
            .iter()
            .position(|r| r.0 == self.index)
            .or_else(|| (!rows.is_empty()).then_some(0))
        else {
            self.profile = None;
            ui.heading("没有匹配的战绩");
            return;
        };
        if self.players.size == 0 {
            self.players.size = 20;
        }
        let size = self.players.size;
        let page = pos / size;
        self.players.number = page;
        let (idx, j) = rows[pos];
        if idx != self.index {
            self.profile = None;
            self.index = idx;
            self.analyze();
        }
        let current = &self.games[idx].participants[j];
        if self
            .profile
            .as_ref()
            .is_none_or(|v| v.puuid != current.puuid)
        {
            self.load_profile(current.clone());
        }
        let mut player = None;
        let mut restore = false;
        let p = &self.games[idx].participants[j];
        let remote = self
            .players
            .nav
            .remote
            .filter(|_| {
                self.page == 5
                    && self
                        .players
                        .pages
                        .temporary
                        .contains(&self.game_key(idx).unwrap())
            })
            .and_then(|id| {
                self.players
                    .parked
                    .iter()
                    .find(|v| v.id == id)
                    .map(|v| &v.lookup)
                    .or_else(|| self.players.nav.detached.get(&id))
            })
            .and_then(|lookup| lookup.history.as_ref());
        let records = if let Some(job) = remote {
            Records::new(job.stats())
        } else {
            Self::records(&self.db, &self.games, &self.details).with_pages(&self.players.pages)
        };
        let hist: Vec<_> = Self::history_at(&self.games, idx, p)
            .into_iter()
            .map(|(_, q)| q)
            .collect();
        let (wr, k) = records.stats(&hist);
        let avg = |key: &str, f: fn(&P) -> i64| {
            mean(hist.iter().filter_map(|p| records.value(p, key, f(p))))
                .map_or("—".into(), |v| format!("{v:.0}"))
        };
        let badges = self.privacy_badges(&self.games[idx], BadgeView::Profile(p));
        let is_me = self.mine(&self.games[idx], p)
            || (p.puuid == self.account && self.review_game(&self.games[idx]));
        ui.card().w_fill().p(14).children(|ui| {
            ui.row().w_fill().items_center().gap(10).children(|ui| {
                if is_me {
                    chip(ui, "我", ui.theme().accent);
                }
                let (_, person) = ui.column().gap(1).children_with_response(|ui| {
                    ui.text(short_name(p)).font_bold().tooltip(name(p));
                    badges.draw(ui, p);
                });
                if person.clicked() {
                    player = Some(p.clone());
                }
                metric(
                    ui,
                    if self.page == 5 {
                        "已统计"
                    } else {
                        "截至本局"
                    },
                    hist.len(),
                );
                metric(ui, "近场胜率", wr);
                metric(ui, "平均 KDA", k);
                metric(
                    ui,
                    "场均伤害",
                    avg("totalDamageDealtToChampions", |p| {
                        p.total_damage_dealt_to_champions
                    }),
                );
                metric(
                    ui,
                    "场均承伤",
                    avg("totalDamageTaken", |p| p.total_damage_taken),
                );
                metric(
                    ui,
                    "场均护盾",
                    avg("totalDamageShieldedOnTeammates", |p| {
                        p.total_damage_shielded_on_teammates
                    }),
                );
                Self::note_toggle(
                    ui,
                    &self.profile,
                    self.players.dirty,
                    &mut self.players.home.editing,
                );
            });
            let editing = self.players.home.editing;
            restore = Self::profile_editor(
                ui,
                &mut self.players.dirty,
                &mut self.profile,
                &mut self.status,
                &self.db,
                &self.games[idx],
                self.previous_player.is_some(),
                editing,
            );
        });
        if restore && let Some((i, id)) = self.previous_player.take() {
            drop(records);
            self.inspect(i, id);
            return;
        }
        let mut next = idx;
        let mut action = None;
        self.replay.poll();
        let mut filter = std::mem::take(&mut self.filter);
        let mut chart = None;
        let mut tab = self.tab;
        let mut new_size = size;
        let selection = (idx, pos, size);
        let reveal = self.players.revealed.replace(selection) != Some(selection);
        let summary_width = (ui.available_width() as i32 - 260 - 12).clamp(720, 1056);
        let mut close_detail = false;
        let mut historical = false;
        let mut roster = false;
        let mut forward = None;
        ui.row().fill().gap(12).children(|ui| {
            ui.column().w(260).h_fill().gap(5).children(|ui| {
                ui.row().gap(6).children(|ui| {
                    let label = if self.page != 5 {
                        "‹ 返回战绩"
                    } else {
                        match self.players.nav.trail.last() {
                            Some(Destination::Match) => "返回对局",
                            Some(_) => "‹ 返回战绩",
                            None => "最近比赛",
                        }
                    };
                    close_detail = ui.button(label).clicked();
                    historical = self.page == 5 && ui.button("截至本局").clicked();
                });
                ui.text(format!("第 {} 页 / 已加载 {} 场", page + 1, rows.len()))
                    .font_bold();
                ui.row().gap(4).children(|ui| {
                    ui.select(
                        &mut new_size,
                        &[(10, "10 项"), (20, "20 项"), (50, "50 项")],
                    )
                    .w(108);
                    if ui.button("上页").disabled(page == 0).clicked() && page > 0 {
                        next = rows[(page - 1) * size].0;
                    }
                    let target = (page + 1) * size;
                    let pages = &self.players.pages;
                    let remote = pages.available()
                        && !pages.stopped
                        && pages.pending.is_none()
                        && pages.retry_after.is_none()
                        && self
                            .worker
                            .as_ref()
                            .is_none_or(|w| w.history_cooldown_secs() == 0);
                    if ui
                        .button("下页")
                        .disabled(target >= rows.len() && !remote)
                        .clicked()
                    {
                        if let Some(row) = rows.get(target) {
                            next = row.0;
                        } else if remote {
                            forward = Some(target);
                        }
                    }
                });
                ui.scroll().w(260).h_fill().gap(8).children(|ui| {
                    for (i, j) in rows.into_iter().skip(page * size).take(size) {
                        let m = &self.games[i];
                        let p = &m.participants[j];
                        let c = match history_result(&records, m, p).0 {
                            Some(true) => t.success,
                            Some(false) => t.danger,
                            None => t.border,
                        };
                        let row = ui
                            .row()
                            .w_fill()
                            .items_center()
                            .rounded(9)
                            .p(9)
                            .gap(7)
                            .border(1, if idx == i { t.accent } else { t.surface })
                            .bg(if idx == i { t.muted } else { t.surface })
                            .hover(|s| s.bg(t.muted))
                            .children_with_response(|ui| {
                                ui.column().w(4).h(58).rounded(2).bg(c).children(|_| {});
                                self.icon(ui, "champion", p.champion_id, 36);
                                ui.column().gap(2).children(|ui| {
                                    let mode = match_mode(m);
                                    let date = start_label(records.start(m), true);
                                    ui.text(if date.is_empty() {
                                        mode
                                    } else {
                                        format!("{mode} · {date}")
                                    })
                                    .text_color(c)
                                    .text_size(12);
                                    ui.row().gap(8).children(|ui| {
                                        ui.text(records.score(p)).font_bold();
                                        records.draw_conversion(ui, p, 0);
                                    });
                                    ui.text(format!(
                                        "参团 {} · {}",
                                        records.participation(m, p),
                                        duration(m)
                                    ))
                                    .text_size(12)
                                    .muted();
                                });
                            })
                            .1;
                        if idx == i && reveal {
                            ui.scroll_into_view(&row);
                        }
                        if row.clicked() {
                            next = i;
                        }
                    }
                });
            });
            let m = &self.games[idx];
            let sheet_width = match tab {
                4 | 5 => build_width(ui),
                3 => (156 + (detail_layout(m).0 + 4) * m.participants.len() as i32 + 12).max(1056),
                _ => 1056,
            };
            let (_, sheet) = ui.scroll().both_axes().fill().children_with_response(|ui| {
                ui.column().w(sheet_width).gap(10).children(|ui| {
                    self.review_editor(ui, m);
                    ui.card()
                        .w(summary_width)
                        .px(14)
                        .py(12)
                        .gap(10)
                        .children(|ui| {
                            ui.row().items_center().gap(12).children(|ui| {
                                if is_me {
                                    chip(ui, "我", t.accent);
                                }
                                ui.text(match history_result(&records, m, p).0 {
                                    Some(true) => "胜利",
                                    Some(false) => "失败",
                                    None => neutral_result(records.result_of(p)),
                                })
                                .font_bold()
                                .text_size(23)
                                .line_height(34)
                                .text_color(match history_result(&records, m, p).0 {
                                    Some(true) => t.success,
                                    Some(false) => t.danger,
                                    None => t.border,
                                });
                                ui.column().gap(3).children(|ui| {
                                    ui.text(match_identity(m)).muted();
                                    let date = start_label(records.start(m), false);
                                    if !date.is_empty() {
                                        ui.text(date).muted();
                                    }
                                    ui.text(duration(m)).muted();
                                });
                                ui.spacer();
                                for id in &p.augments {
                                    self.asset_icon(ui, "augment", *id, 24, Some(p.champion_id));
                                }
                            });
                            ui.row().w_fill().children(|ui| {
                                metric(ui, "K/D/A", records.score(p));
                                metric(ui, "KDA 比率", records.stats(&[p]).1);
                                metric(
                                    ui,
                                    "对英雄伤害",
                                    records
                                        .value(
                                            p,
                                            "totalDamageDealtToChampions",
                                            p.total_damage_dealt_to_champions,
                                        )
                                        .map_or("—".into(), |n| n.to_string()),
                                );
                                metric(
                                    ui,
                                    "承受伤害",
                                    records
                                        .value(p, "totalDamageTaken", p.total_damage_taken)
                                        .map_or("—".into(), |n| n.to_string()),
                                );
                                metric(
                                    ui,
                                    "队友护盾",
                                    records
                                        .value(
                                            p,
                                            "totalDamageShieldedOnTeammates",
                                            p.total_damage_shielded_on_teammates,
                                        )
                                        .map_or("—".into(), |n| n.to_string()),
                                );
                                metric(
                                    ui,
                                    "总经济",
                                    records
                                        .value(p, "goldEarned", p.gold_earned)
                                        .map_or("—".into(), |n| n.to_string()),
                                );
                            });
                        });
                    ui.row().items_center().gap(10).children(|ui| {
                        if self.page == 5
                            && self.login.is_some()
                            && self.review_game(m)
                            && !self
                                .players
                                .pages
                                .temporary
                                .contains(&(m.platform_id.clone(), m.game_id))
                        {
                            roster = ui.button("历史阵容").clicked();
                        }
                        action = self.replay.controls(ui, m);
                    });
                    // A one-player summary cannot establish team totals or shares.
                    if self.page == 5 && m.participants.len() == 1 {
                        ui.row().items_center().gap(10).children(|ui| {
                            let (_, person) =
                                ui.row().items_center().gap(8).children_with_response(|ui| {
                                    self.history_portrait(ui, p, 36);
                                    ui.text(self.champion_name(p.champion_id)).font_bold();
                                    ui.text(short_name(p)).tooltip(name(p));
                                });
                            if person.clicked() {
                                player = Some(p.clone());
                            }
                            if p.champion_level > 0 {
                                ui.text(format!("{}级", p.champion_level));
                            }
                            self.history_items(ui, p, 30);
                        });
                        return;
                    }
                    let available = if self.page == 5 {
                        let mut state = self.timeline.borrow_mut();
                        state.update(self, m, p);
                        if state.parsing.is_some()
                            || state.query.is_some()
                                && state.error.is_none()
                                && state.data.is_none()
                        {
                            ui.request_repaint_after(std::time::Duration::from_millis(100));
                        }
                        state.data.is_some()
                    } else {
                        true
                    };
                    let mut tabs = vec![(0, "总览"), (4, "构筑")];
                    if available {
                        tabs.push((5, "事件"));
                    } else if tab == 5 {
                        tab = 0;
                    }
                    tabs.extend([(3, "详尽表格"), (1, "伤害与承伤"), (2, "治疗与护盾")]);
                    ui.tabs(&mut tab, &tabs).line();
                    if matches!(tab, 4 | 5) {
                        let mut state = self.timeline.borrow_mut();
                        if self.page != 5 {
                            state.update(self, m, p);
                        }
                        if tab == 5 {
                            self.review_event(ui, m, &mut state, &mut player);
                            self.match_events(ui, m, &mut state, &mut player);
                        } else {
                            self.match_build(ui, m, &mut state, &mut player);
                        }
                        return;
                    }
                    let view = if tab == 3 {
                        BadgeView::All
                    } else {
                        BadgeView::Teams
                    };
                    let badges = self.privacy_badges(m, view);
                    if tab == 3 {
                        chart = self.deep_table(&badges, &records, ui, m, &mut filter, &mut player);
                        return;
                    }
                    let metrics = bar_metrics(&records, m, tab);
                    for team in self.team_order(m) {
                        self.table(
                            &badges,
                            |ui, kind, id, size, hero| match hero {
                                Some(_) => self.asset_icon(ui, kind, id, size, hero),
                                None => self.icon(ui, kind, id, size),
                            },
                            &records,
                            &metrics,
                            ui,
                            m,
                            team,
                            tab,
                            &mut player,
                        );
                    }
                });
            });
            if tab != self.tab && matches!(tab, 4 | 5) {
                ui.set_scroll_offset_x(&sheet, 0);
            }
        });
        drop(records);
        if roster {
            self.review_key = self.game_key(idx);
            self.leave_review();
            self.page = 1;
            return;
        }
        if historical {
            self.historical_view();
            return;
        }
        if close_detail {
            if self.page == 5 {
                if !self.navigate_back() {
                    self.clear_view();
                }
            } else {
                self.players.home.detail = false;
                self.players.home.restore = true;
            }
            return;
        }
        if next == idx
            && let Some(action) = action
        {
            self.replay.submit(
                &self.db,
                &self.games[idx],
                action,
                self.worker.as_ref().map(|w| &w.commands),
            );
        }
        if let Some(target) = forward {
            self.filter = filter;
            self.players.pages.forward = Some(target);
            self.players.pages.follow = false;
            self.request_history_page(ui);
            return;
        }
        if new_size != size || next != self.index {
            self.players.pages.cancel_forward();
        }
        self.players.size = new_size;
        self.filter = filter;
        if chart.is_some() {
            self.chart = chart;
            ui.open_dialog("comparison");
        }
        if next != idx {
            self.timeline.take();
        }
        self.tab = tab;
        if let Some(player) = player {
            self.open_player(&self.games[idx].clone(), &player);
            return;
        }
        if next != idx {
            if self.players.dirty && self.selected.is_none() {
                let query = self.queries[1].clone();
                self.selected = Some(p.puuid.clone());
                self.park();
                self.queries[1] = query;
                self.players.blank = false;
                if new_size != size || next != self.index {
                    self.players.pages.cancel_forward();
                }
                self.players.size = new_size;
            }
            if self.games[next].platform_id != self.games[idx].platform_id {
                self.profile = None;
            }
            self.index = next;
            self.analyze();
        }
    }
    fn verified_player(&self, m: &MatchRecord) -> Option<&str> {
        let region = platform_code(&self.connected.as_ref()?.region);
        (self.sidebar_verified
            && !self.account.trim().is_empty()
            && !region.is_empty()
            && region != "DEMO"
            && region == platform_code(&m.platform_id))
        .then_some(self.account.as_str())
    }
    fn mine(&self, m: &MatchRecord, p: &P) -> bool {
        self.verified_player(m) == Some(p.puuid.as_str())
            && (p.platform_id.is_empty()
                || platform_code(&p.platform_id) == platform_code(&m.platform_id))
    }
    fn team_order(&self, m: &MatchRecord) -> [i64; 2] {
        let viewed = match &self.selected {
            Some(id) if !id.trim().is_empty() => self
                .focus(m)
                .and_then(|i| m.participants.get(i))
                .filter(|p| {
                    p.platform_id.is_empty()
                        || platform_code(&p.platform_id) == platform_code(&m.platform_id)
                }),
            _ => m.participants.iter().find(|p| self.mine(m, p)),
        };
        if standard_sides(m) && viewed.is_some_and(|p| p.team_id == 200) {
            [200, 100]
        } else {
            [100, 200]
        }
    }
    fn deep_table(
        &self,
        badges: &PrivacyBadges,
        records: &Records,
        ui: &mut Ui,
        m: &MatchRecord,
        filter: &mut String,
        player: &mut Option<P>,
    ) -> Option<Comparison> {
        let t = ui.theme();
        let mut roster: Vec<_> = m.participants.iter().collect();
        roster.sort_by_key(|p| p.team_id);
        // Keep the original blue-first numbers for charts and demo metrics.
        let mut roster: Vec<_> = roster.into_iter().enumerate().collect();
        if self.team_order(m)[0] == 200 {
            roster.sort_by_key(|(_, p)| p.team_id != 200);
        }
        let (col, lines) = detail_layout(m);
        let width = ((col - 8) / 13) as usize;
        let mut chart = None;
        ui.row().gap(4).children(|ui| {
            ui.text_input(filter).placeholder("筛选").clearable().w(156);
            for &(i, p) in &roster {
                let win = history_result(&records, m, p).0;
                if ui
                    .column()
                    .w(col)
                    .bg(outcome_bg(&t, win, self.mine(m, p)))
                    .children_with_response(|ui| {
                        ui.row().gap(4).items_center().children(|ui| {
                            self.icon(ui, "champion", p.champion_id, 32);
                            ui.text(format!("#{}", i + 1)).font_bold().tooltip(name(p));
                            if self.mine(m, p) {
                                chip(ui, "我", t.accent);
                            }
                        });
                        if standard_sides(m) {
                            ui.row().gap(5).items_center().children(|ui| {
                                let blue = p.team_id == 100;
                                ui.text(if blue { "蓝队" } else { "红队" })
                                    .text_color(if blue { t.accent } else { t.danger });
                                if let Some(w) = win {
                                    result(ui, w);
                                } else {
                                    ui.text(neutral_result(records.result_of(p)));
                                }
                            });
                        }
                        if !badges.0.is_empty() {
                            ui.column().h(21).children(|ui| badges.draw(ui, p));
                        }
                        let full = name(p);
                        ui.column().h(lines as i32 * 18).gap(0).children(|ui| {
                            for line in full.chars().collect::<Vec<_>>().chunks(width) {
                                ui.text(line.iter().collect::<String>())
                                    .text_size(12)
                                    .font_semibold()
                                    .tooltip(full.clone());
                            }
                        });
                        ui.text(records.kda_label(p)).text_size(12).font_bold();
                        ui.text(format!("{}级", p.champion_level)).text_size(11);
                    })
                    .1
                    .clicked()
                {
                    *player = Some((*p).clone());
                }
            }
        });
        let mut last = "";
        let mut all = self.all_metrics.get();
        ui.tabs(
            &mut all,
            &[
                (false, "当前模式优先"),
                (true, "全量指标（含峡谷/视野/野怪）"),
            ],
        );
        self.all_metrics.set(all);
        let (numeric, roles) = match self.db.raw(&m.platform_id, m.game_id) {
            Ok(Some(bytes)) => match core_model::match_details(&bytes) {
                Ok((data, roles)) => (data, roles),
                Err(_) => {
                    ui.text("指标格式异常");
                    return None;
                }
            },
            Ok(None) => {
                let mut data = Details::new();
                for p in &m.participants {
                    if let Some(row) = records.0.get(&participant_key(p)) {
                        data.insert(p.puuid.clone(), row.clone());
                    }
                }
                (data, Default::default())
            }
            Err(_) => {
                ui.text("指标读取失败");
                return None;
            }
        };

        let raw = &numeric;
        let q = filter.trim().to_lowercase();
        let mut rows: Vec<(&str, &str, &str, usize)> = ordered(m.queue_id, all);
        let known: std::collections::BTreeSet<_> = rows.iter().map(|r| r.2).collect();
        let extra: std::collections::BTreeSet<_> = raw
            .values()
            .flat_map(|row| row.keys().map(String::as_str))
            .filter(|k| !is_player_rating(k) && !known.contains(k) && !k.ends_with("Id"))
            .collect();
        rows.extend(extra.into_iter().map(|k| ("其他指标", k, k, 99)));
        for (group, label, key, index) in rows {
            if !metric_matches(group, label, key, &q) {
                continue;
            }
            if matches!(
                key,
                "positionAssignedByMatchmaking" | "selectedRolePreferences"
            ) {
                let cells: Vec<_> = roster
                    .iter()
                    .map(|(_, p)| {
                        roles
                            .get(&p.puuid)
                            .and_then(|r| r.get(key))
                            .map(|v| role_text(v))
                    })
                    .collect();
                if cells.iter().all(|v| v.is_none()) {
                    continue;
                }
                if last != group {
                    ui.heading(group);
                    last = group;
                }
                ui.row().gap(4).children(|ui| {
                    ui.text(label).w(156);
                    for v in cells {
                        ui.text(v.unwrap_or_else(|| "—".into()))
                            .text_size(11)
                            .w(col);
                    }
                });
                continue;
            }
            let values: Vec<_> = roster
                .iter()
                .map(|&(i, p)| detail_value(m, p, raw, key, index, i))
                .collect();
            if !has_values(&values) {
                continue;
            }
            if last != group {
                ui.heading(group);
                last = group;
            }
            let peak = values.iter().copied().fold(0., f64::max);
            if ui
                .row()
                .gap(4)
                .py(3)
                .hover(|s| s.bg(t.muted))
                .children_with_response(|ui| {
                    ui.text(label).w(156);
                    for &n in &values {
                        if amount_row(group, key) {
                            ui.column().w(col).gap(3).children(|ui| {
                                let c = if n == peak && n > 0. {
                                    t.warning
                                } else {
                                    t.accent
                                };
                                ui.text(display_value(label, n)).font_bold().text_color(c);
                                track(ui, n, peak, c);
                            });
                            continue;
                        }
                        let cell = ui.text(display_value(label, n)).w(col);
                        if n == peak && n > 0. {
                            cell.font_bold().text_color(t.warning);
                        }
                    }
                })
                .1
                .clicked()
            {
                chart = Some(comparison(
                    label,
                    roster
                        .iter()
                        .zip(values)
                        .map(|(&(i, p), n)| {
                            (
                                p.team_id,
                                bar_name(i, &self.names("champion", &[p.champion_id])),
                                n,
                            )
                        })
                        .collect(),
                ));
            }
        }
        if last.is_empty() {
            ui.text("没有匹配的指标");
        }
        chart
    }
    pub(super) fn chart_dialog(&self, ui: &mut Ui) {
        let Some(Comparison(label, bars)) = &self.chart else {
            return;
        };
        let t = ui.theme();
        let peak = bars.iter().map(|b| b.2).fold(0., f64::max);
        ui.dialog("comparison")
            .title(label.as_str())
            .children(|ui| {
                for (team, name, n) in bars {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.text(name).w(100);
                        let color = Color::hex(if *team == 100 { 0x398bfa } else { 0xef5264 });
                        ui.canvas(240, 22).paint(|p| {
                            p.rounded(Rect::new(0., 0., 240., 22.), 4., color.alpha(0.09));
                            if *n > 0. {
                                p.rounded(
                                    Rect::new(0., 0., (240. * n / peak) as f32, 22.),
                                    4.,
                                    color,
                                );
                            }
                        });
                        ui.text(display_value(label, *n)).font_semibold();
                    });
                }
                if peak > 0. && !boolean_label(label) {
                    ui.row().gap(8).children(|ui| {
                        ui.text("").w(100);
                        ui.column().children(|ui| {
                            ui.canvas(240, 9).paint(|p| {
                                p.rounded(Rect::new(0., 0., 240., 1.), 0., t.border);
                                for i in 0..=4 {
                                    p.rounded(
                                        Rect::new(i as f32 * 59.75, 0., 1., 8.),
                                        0.,
                                        t.border,
                                    );
                                }
                            });
                            ui.row().gap(0).children(|ui| {
                                for i in 0..=4 {
                                    ui.text(display_value(label, peak * i as f64 / 4.))
                                        .text_size(11)
                                        .w(60);
                                }
                            });
                        });
                    });
                }
                if ui.button("关闭").clicked() {
                    ui.close_dialog("comparison");
                }
            });
    }
    fn table(
        &self,
        badges: &PrivacyBadges,
        icon: impl Fn(&mut Ui, &'static str, i64, i32, Option<i64>),
        records: &Records<'_>,
        metrics: &[BarMetric],
        ui: &mut Ui,
        m: &MatchRecord,
        team: i64,
        tab: usize,
        player: &mut Option<P>,
    ) {
        let t = ui.theme();
        let win = records.outcome(m, team);
        let blue = team == 100;
        let side = if blue { t.accent } else { t.danger };
        let players: Vec<_> = m
            .participants
            .iter()
            .filter(|p| p.team_id == team)
            .collect();

        let cols: &[(&str, i32)] = match tab {
            0 => &[
                ("K/D/A · 参团", 142),
                ("海克斯", 156),
                ("输出 / 承伤 · 占比", 194),
                ("经济", 84),
                ("装备", 180),
            ],
            1 => &[
                ("物伤", 70),
                ("魔伤", 70),
                ("真伤", 70),
                ("总伤", 70),
                ("承物", 70),
                ("承魔", 70),
                ("承真", 70),
                ("总承伤", 70),
                ("减免含自盾", 96),
            ],
            _ => &[
                ("提供的总治疗", 118),
                ("对队友治疗", 118),
                ("队友护盾", 98),
                ("治疗目标数", 110),
                ("控制时长", 106),
                ("自身减免", 98),
            ],
        };
        ui.card().w_fill().p(12).gap(7).children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .gap(12)
                .p(7)
                .rounded(6)
                .bg(side.alpha(0.10))
                .text_size(13)
                .children(|ui| {
                    if let Some(w) = win {
                        result(ui, w);
                    } else {
                        ui.text(
                            m.participants
                                .iter()
                                .find(|p| p.team_id == team)
                                .map_or("未知", |p| neutral_result(records.result_of(p))),
                        )
                        .muted();
                    }
                    ui.text(if blue { "蓝队" } else { "红队" })
                        .font_bold()
                        .text_color(side);
                    let sum = |key: &str, f: fn(&P) -> i64| {
                        players
                            .iter()
                            .map(|p| records.value(p, key, f(p)))
                            .sum::<Option<f64>>()
                            .filter(|_| !players.is_empty())
                    };
                    let count = |v: Option<f64>| v.map_or("—".into(), |n| n.to_string());
                    ui.text(format!(
                        "{} / {} / {}",
                        count(sum("kills", |p| p.kills)),
                        count(sum("deaths", |p| p.deaths)),
                        count(sum("assists", |p| p.assists))
                    ))
                    .font_semibold()
                    .tooltip("团队击杀 / 死亡 / 助攻");
                    let gold = sum("goldEarned", |p| p.gold_earned);
                    ui.text(gold.map_or("—".into(), |n| format!("{:.2}k", n / 1000.)))
                        .font_semibold()
                        .tooltip(format!("团队经济 {}", count(gold)));
                    if let Some(row) = records.0.get(&objective_key(m, team)) {
                        for (i, name) in OBJECTIVE_NAMES.into_iter().enumerate() {
                            ui.row().items_center().gap(3).children(|ui| {
                                objective_icon(ui, i, t.muted_foreground);
                                ui.text(count(row.get(name).copied())).tooltip(name);
                            });
                        }
                    }
                });
            ui.row().gap(7).px(6).text_size(12).muted().children(|ui| {
                ui.text("玩家 / 英雄").w(202);
                for &(l, w) in cols {
                    ui.text(l).w(w);
                }
            });
            for p in players {
                let show = |key: &str, n: i64| {
                    records
                        .value(p, key, n)
                        .map_or("—".into(), |v| v.to_string())
                };
                let share = |key: &str, base: &str, index: usize| {
                    if let Some(n) = records.0.get(&participant_key(p)).and_then(|r| r.get(key)) {
                        return format!("{:.2}%", n * 100.);
                    }
                    if m.participants
                        .iter()
                        .filter(|q| q.team_id == p.team_id)
                        .all(|q| records.value(q, base, 0).is_some())
                    {
                        format!("{}%", percent(m, p)[index])
                    } else {
                        "—".into()
                    }
                };
                let out = share("teamDamagePercentage", "totalDamageDealtToChampions", 0);
                let inc = share("damageTakenOnTeamPercentage", "totalDamageTaken", 1);
                let kp = records.participation(m, p);
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(7)
                    .p(6)
                    .rounded(6)
                    .bg(outcome_bg(&t, win, self.mine(m, p)))
                    .children(|ui| {
                        if ui
                            .row()
                            .items_center()
                            .gap(4)
                            .w(202)
                            .hover(|s| s.bg(t.muted))
                            .children_with_response(|ui| {
                                icon(ui, "champion", p.champion_id, 34, None);
                                ui.column().gap(2).children(|ui| {
                                    for i in 0..2 {
                                        icon(
                                            ui,
                                            "spell",
                                            p.spells.get(i).copied().unwrap_or(0),
                                            16,
                                            None,
                                        );
                                    }
                                });
                                ui.column().w(140).gap(1).children(|ui| {
                                    ui.text(short_name(p))
                                        .text_size(13)
                                        .font_semibold()
                                        .truncate()
                                        .tooltip(name(p));
                                    badges.draw(ui, p);
                                    ui.row().gap(4).items_center().children(|ui| {
                                        if self.mine(m, p) {
                                            chip(ui, "我", t.accent);
                                        }
                                        ui.text(records.kda_label(p)).text_size(12).font_bold();
                                    });
                                    ui.row().gap(2).items_center().children(|ui| {
                                        ui.text(format!("{}级", p.champion_level))
                                            .text_size(11)
                                            .font_semibold()
                                            .muted();
                                        if let Some(&i) = self.archive_groups.get(&p.puuid)
                                            && history_visible(m, p)
                                        {
                                            chip(ui, format!("小队 {}", squad(i)), squad_color(i));
                                        }
                                        if p.largest_multi_kill >= 3 {
                                            chip(
                                                ui,
                                                match p.largest_multi_kill {
                                                    3 => "三杀",
                                                    4 => "四杀",
                                                    _ => "五杀",
                                                },
                                                t.danger,
                                            );
                                        }
                                    });
                                });
                            })
                            .1
                            .clicked()
                        {
                            *player = Some(p.clone());
                        }
                        let bar = |ui: &mut Ui, index: usize, c: Color| {
                            let BarMetric {
                                column: i,
                                key,
                                get,
                                peak,
                            } = metrics[index];
                            ui.column().w(cols[i].1).gap(4).children(|ui| {
                                if let Some(n) = records.amount(p, key, get) {
                                    ui.text(n.to_string()).font_bold().text_color(c);
                                    track(ui, n, peak, c);
                                } else {
                                    ui.text("—");
                                }
                            });
                        };
                        match tab {
                            0 => {
                                ui.column().w(142).children(|ui| {
                                    ui.text(format!("{} ({kp})", records.score(p)))
                                        .font_bold()
                                        .text_size(14);
                                    let d = p.total_time_spent_dead;
                                    ui.text(format!("死亡时间 {}m{:02}s", d / 60, d % 60))
                                        .text_size(12)
                                        .muted();
                                });
                                ui.row().w(156).gap(2).children(|ui| {
                                    for &id in p.augments.iter().take(6) {
                                        icon(ui, "augment", id, 24, Some(p.champion_id));
                                    }
                                });
                                ui.column().w(194).gap(3).children(|ui| {
                                    split(
                                        ui,
                                        [
                                            records.amount(
                                                p,
                                                "physicalDamageDealtToChampions",
                                                |q| q.physical_damage_dealt_to_champions,
                                            ),
                                            records.amount(p, "magicDamageDealtToChampions", |q| {
                                                q.magic_damage_dealt_to_champions
                                            }),
                                            records.amount(p, "trueDamageDealtToChampions", |q| {
                                                q.true_damage_dealt_to_champions
                                            }),
                                        ],
                                        records.amount(p, metrics[0].key, metrics[0].get),
                                        metrics[0].peak,
                                        out,
                                    );
                                    split(
                                        ui,
                                        [
                                            records.amount(p, "physicalDamageTaken", |q| {
                                                q.physical_damage_taken
                                            }),
                                            records.amount(p, "magicDamageTaken", |q| {
                                                q.magic_damage_taken
                                            }),
                                            records.amount(p, "trueDamageTaken", |q| {
                                                q.true_damage_taken
                                            }),
                                        ],
                                        records.amount(p, metrics[1].key, metrics[1].get),
                                        metrics[1].peak,
                                        inc,
                                    );
                                });
                                ui.column().w(84).gap(1).children(|ui| {
                                    ui.text(
                                        records
                                            .value(p, "goldEarned", p.gold_earned)
                                            .map_or("—".into(), |v| format!("{:.1}k", v / 1000.)),
                                    )
                                    .font_bold();
                                    records.draw_conversion(ui, p, 1);
                                    ui.text(format!("{}/分", records.gpm(m, p)))
                                        .text_size(12)
                                        .muted();
                                });
                                ui.row().w(180).gap(2).children(|ui| {
                                    for i in 0..7 {
                                        icon(
                                            ui,
                                            "item",
                                            p.items.get(i).copied().unwrap_or(0),
                                            24,
                                            None,
                                        );
                                    }
                                });
                            }
                            1 => {
                                let colors =
                                    [t.warning, t.accent, t.muted_foreground, t.foreground];
                                for i in 0..metrics.len() {
                                    bar(ui, i, if i == 8 { t.success } else { colors[i % 4] });
                                }
                            }
                            _ => {
                                bar(ui, 0, t.success);
                                bar(ui, 1, t.success);
                                bar(ui, 2, t.success);
                                ui.text(show("totalUnitsHealed", p.total_units_healed))
                                    .w(110);
                                ui.text(format!(
                                    "{} 秒",
                                    show("timeCCingOthers", p.time_ccing_others)
                                ))
                                .w(106);
                                bar(ui, 3, t.accent);
                            }
                        }
                    });
            }
        });
    }
    pub(super) fn versus(&mut self, ui: &mut Ui) {
        self.update_recent(ui);
        self.versus_cards(ui, |app, m| app.privacy_badges(m, BadgeView::Teams));
    }

    fn versus_cards(
        &mut self,
        ui: &mut Ui,
        labels: impl for<'a> FnOnce(&Self, &'a MatchRecord) -> PrivacyBadges<'a>,
    ) {
        let mut player = None;
        let mut records =
            Self::records(&self.db, &self.games, &self.details).with_pages(&self.players.pages);
        records.2 = Some(&self.players.recent.results);
        let mut game = None;
        let t = ui.theme();
        let m = &self.games[self.index];
        let badges = labels(self, m);
        let load_recent = self.recent_owner(m).is_some();
        let width = ((ui.available_width() as i32 - 40) / 5).clamp(166, 232);
        ui.row().gap(8).children(|ui| {
            ui.text(match_identity(m)).muted().text_size(12);
            ui.text(match_time(&records, m)).muted().text_size(12);
        });
        let recent: Vec<_> = m
            .participants
            .iter()
            .map(|p| {
                let mut rows = self.combined_recent(p);
                rows.truncate(self.automation.count);
                rows
            })
            .collect();
        let account = self.verified_player(m).unwrap_or_default();
        let labels = RosterTags::collect(
            m,
            account,
            recent.iter().flatten().map(|r| r.2),
            self.min,
            false,
        );
        ui.scroll().both_axes().fill().children(|ui| {
            ui.column().gap(6).children(|ui| {
                for team in [100, 200] {
                    let side = if team == 100 { t.accent } else { t.danger };
                    let roster: Vec<_> = m
                        .participants
                        .iter()
                        .filter(|p| p.team_id == team)
                        .collect();
                    let mut rate = vec![];
                    let mut ratio = vec![];
                    let mut histories = Vec::with_capacity(roster.len());
                    for (_, recent) in m
                        .participants
                        .iter()
                        .zip(&recent)
                        .filter(|(p, _)| p.team_id == team)
                    {
                        let h: Vec<_> = recent.iter().map(|r| r.1).collect();
                        let (w, k) = records.rates(&h);
                        rate.extend(
                            h.iter()
                                .filter_map(|p| records.win(p))
                                .map(|win| u8::from(win) as f64),
                        );
                        ratio.extend(k);
                        histories.push((recent, h, format_rates(w, k)));
                    }
                    let (w, k) = format_rates(mean(rate.into_iter()), mean(ratio.into_iter()));
                    ui.column().w(width * 5 + 24).gap(3).children(|ui| {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text(if team == 100 { "蓝队" } else { "红队" })
                                .text_size(14)
                                .font_bold()
                                .text_color(side);
                            if w != "—" {
                                ui.text(w).font_bold().text_size(12);
                            }
                            if k != "—" {
                                ui.text(format!("KDA {k}")).text_size(12);
                            }
                            labels.header(ui, &roster);
                        });
                        let mut show_status = false;
                        let mut show_rank = false;
                        let cards: Vec<_> = roster
                            .into_iter()
                            .zip(histories)
                            .map(|(p, (recent, h, summary))| {
                                let party = labels.party.get(&p.puuid).copied();
                                let cross = self
                                    .cross
                                    .iter()
                                    .any(|x| x.blue == p.puuid || x.red == p.puuid);
                                let mut tags = Vec::new();
                                if let Some(&label) = badges.0.get(p.puuid.as_str()) {
                                    tags.push((label.to_owned(), t.foreground, None));
                                }
                                if self.mine(m, p) {
                                    tags.push(("我".into(), t.accent, None));
                                } else if let Some(&text) = labels.met.get(&p.puuid) {
                                    tags.push((text.into(), t.warning, None));
                                }
                                if let Some(i) = party {
                                    tags.push((format!("小队 {}", squad(i)), squad_color(i), None));
                                }
                                if cross {
                                    tags.push(("跨队相遇".into(), t.warning, None));
                                }
                                let status = if load_recent {
                                    self.recent_label(m, p, h.len())
                                } else {
                                    String::new()
                                };
                                tags.extend(flash_tag(
                                    !self.automation.hide_flash_tag,
                                    recent.iter().map(|r| (r.2, r.1)),
                                    &records,
                                ));
                                tags.extend(form_tags(&h, &records, &t));
                                show_status |= !status.is_empty();
                                let rank = if history_visible(m, p) {
                                    self.history_rank(&m.platform_id, &p.puuid)
                                } else {
                                    None
                                };
                                show_rank |= rank.is_some();
                                (p, party, tags, recent, h, status, rank, summary)
                            })
                            .collect();
                        let lines = cards
                            .iter()
                            .map(|c| tag_lines(&c.2, width - 14, |_| {}))
                            .max()
                            .unwrap_or(0);
                        let header = 82
                            + lines as i32 * 16
                            + i32::from(show_rank) * 17
                            + i32::from(show_status) * 18;
                        let height = roster_history_height(ui, 106, header, self.automation.count);
                        ui.row().items_stretch().gap(6).children(|ui| {
                            for (p, party, tags, recent, h, status, rank, summary) in cards {
                                let (w, k) = summary;
                                ui.column()
                                    .bg(t.surface)
                                    .rounded(5)
                                    .w(width)
                                    .p(4)
                                    .gap(2)
                                    .border(1, party.map(squad_color).unwrap_or(t.border))
                                    .children(|ui| {
                                        if ui
                                            .row()
                                            .w_fill()
                                            .gap(6)
                                            .items_center()
                                            .hover(|s| s.bg(t.muted))
                                            .children_with_response(|ui| {
                                                self.icon(ui, "champion", p.champion_id, 30);
                                                ui.column().w(width - 46).gap(0).children(|ui| {
                                                    ui.text(short_name(p))
                                                        .font_bold()
                                                        .text_size(13)
                                                        .truncate()
                                                        .tooltip(name(p));
                                                    if !h.is_empty() {
                                                        ui.text(format!(
                                                            "{w}({}场) · {k}KDA",
                                                            h.len()
                                                        ))
                                                        .text_size(11)
                                                        .truncate();
                                                    }
                                                });
                                            })
                                            .1
                                            .clicked()
                                        {
                                            player = Some(p.clone());
                                        }
                                        if show_rank {
                                            ui.row().min_h(15).children(|ui| {
                                                if let Some(rank) = rank {
                                                    ui.text(rank).text_size(11).muted().truncate();
                                                }
                                            });
                                        }
                                        if show_status {
                                            ui.row().min_h(16).children(|ui| {
                                                if !status.is_empty() {
                                                    ui.text(&status)
                                                        .w_fill()
                                                        .truncate()
                                                        .text_size(12)
                                                        .muted()
                                                        .tooltip(&status);
                                                }
                                            });
                                        }
                                        compact_tags(ui, &tags, width - 14, lines);
                                        ui.row().gap(3).min_h(18).items_center().children(|ui| {
                                            ui.text("常用").muted().text_size(11);
                                            let mut counts = std::collections::BTreeMap::new();
                                            for q in h {
                                                *counts.entry(q.champion_id).or_insert(0) += 1;
                                            }
                                            let mut common: Vec<_> = counts.into_iter().collect();
                                            common.sort_by_key(|x| std::cmp::Reverse(x.1));
                                            for (id, _) in common.into_iter().take(5) {
                                                self.icon(ui, "champion", id, 18);
                                            }
                                        });
                                        if let Some(target) =
                                            self.versus_history(ui, &records, m, p, recent, height)
                                        {
                                            game = Some(target);
                                        }
                                    });
                            }
                        });
                    });
                }
            });
        });
        drop(records);
        if let Some(p) = player {
            self.open_player(&self.games[self.index].clone(), &p);
        }
        if let Some((i, id)) = game {
            self.open_recent(i, id);
        }
    }
    fn versus_history(
        &self,
        ui: &mut Ui,
        records: &Records<'_>,
        m: &MatchRecord,
        p: &P,
        recent: &[(usize, &P, &MatchRecord)],
        height: i32,
    ) -> Option<(RecentDetail, String)> {
        let t = ui.theme();
        let mut game = None;
        if !recent.is_empty() {
            ui.key(
                ("versus", &self.account, &m.platform_id, m.game_id, &p.puuid),
                |ui| {
                    ui.list(recent.len())
                        .h(height.min(recent.len() as i32 * 26))
                        .row_height(26)
                        .row_key(|row| recent[row].2.game_id)
                        .show(|ui, row| {
                            let (i, q, g) = recent[row];
                            let mode = core_model::queue_short_name(g.queue_id, None);
                            let outcome = records.compact_result(q);
                            let color = match records.win(q) {
                                Some(true) => Color::hex(0x428bff),
                                Some(false) => t.danger,
                                None => t.border,
                            };
                            let target = self.recent_detail(i, g, q);
                            let row = ui
                                .row()
                                .w_fill()
                                .px(2)
                                .rounded(3)
                                .items_center()
                                .gap(4)
                                .bg(color.alpha(0.13));
                            let contents = |ui: &mut Ui| {
                                ui.text(outcome).text_size(10);
                                self.icon(ui, "champion", q.champion_id, 20);
                                ui.column().gap(0).line_height(12).children(|ui| {
                                    let date = start_label(records.start(g), true);
                                    if !date.is_empty() {
                                        ui.text(date).text_size(10);
                                    }
                                    ui.text(mode).text_size(10).tooltip(duration(g));
                                });
                                ui.spacer();
                                ui.column().gap(0).line_height(12).children(|ui| {
                                    ui.text(records.score(q)).text_size(11).font_bold();
                                    records.draw_conversion(ui, q, 0);
                                });
                            };
                            if target.is_some() {
                                if row
                                    .hover(|s| s.bg(color.alpha(0.26)))
                                    .children_with_response(contents)
                                    .1
                                    .clicked()
                                {
                                    game = target.map(|detail| (detail, q.puuid.clone()));
                                }
                            } else {
                                row.children(contents);
                            }
                        });
                },
            );
        }
        game
    }
    fn recent_detail(&self, i: usize, g: &MatchRecord, q: &P) -> Option<RecentDetail> {
        if i < self.games.len() {
            return history_visible(g, q).then_some(RecentDetail::Local(i));
        }
        // Automatic rows contain only one participant. A matching manual tab
        // may already hold the full game, even when the summary won deduplication.
        let current = self.games.get(self.index)?;
        let owner = self.recent_owner(current)?;
        let p = current.participants.iter().find(|p| p.puuid == q.puuid)?;
        if !recent_target(current, p, owner) || g.platform_id != current.platform_id {
            return None;
        }
        let key = (g.platform_id.clone(), g.game_id);
        if self.locate_game(&key).is_some() {
            return None;
        }
        let tab = self.players.parked.iter().position(|v| {
            v.lends(owner, current, &q.puuid, self.automation.archive)
                && v.extra
                    .iter()
                    .find(|m| m.game_id == g.game_id && m.platform_id == g.platform_id)
                    .is_some_and(|m| {
                        m.participants.len() > 1
                            && m.participants.iter().any(|p| {
                                p.puuid == q.puuid
                                    && history_visible(m, p)
                                    && (p.platform_id.is_empty() || p.platform_id == m.platform_id)
                            })
                    })
        })?;
        Some(RecentDetail::Parked(tab, key))
    }
    fn open_recent(&mut self, target: RecentDetail, id: String) {
        match target {
            RecentDetail::Local(i) => self.show_game(self.game_key(i).unwrap(), id, false),
            RecentDetail::Parked(tab, key) => {
                let records = self.players.parked[tab].extra.clone();
                let origin = self.game_key(self.index);
                self.attach_records(records);
                self.index = origin
                    .as_ref()
                    .and_then(|k| self.locate_game(k))
                    .unwrap_or(0);
                self.show_game(key, id, false);
            }
        }
    }
    #[cfg(test)]
    fn choose(&mut self, p: P) {
        self.inspect(self.index, p.puuid);
    }
    fn ambiguous_profile(&self, id: &str) -> bool {
        let Some(m) = self.games.get(self.index) else {
            return true;
        };
        self.games
            .iter()
            .any(|g| g.platform_id != m.platform_id && g.participants.iter().any(|q| q.puuid == id))
    }
    fn load_profile(&mut self, p: P) {
        self.status.clear();
        let platform = &self.games[self.index].platform_id;
        let ambiguous = self.ambiguous_profile(&p.puuid);
        let saved = self
            .db
            .get_player(&profile_key(platform, &p.puuid))
            .and_then(|v| {
                if v.is_none() && !ambiguous {
                    self.db.get_player(&p.puuid)
                } else {
                    Ok(v)
                }
            });
        self.profile = match saved.map(|v| {
            v.map(|mut x| {
                x.puuid = p.puuid.clone();
                x
            })
        }) {
            Ok(v) => Some(v.unwrap_or_else(|| PlayerProfile {
                puuid: p.puuid,
                riot_name: p.riot_name,
                riot_tag: p.riot_tag,
                ..Default::default()
            })),
            Err(e) => {
                self.status = e.to_string();
                None
            }
        };
    }
    fn inspect(&mut self, i: usize, id: String) {
        if !self.games.get(i).is_some_and(|g| {
            g.participants
                .iter()
                .any(|p| p.puuid == id && visible_identity(g, p))
        }) {
            return;
        }
        self.players.home.detail = true;
        if self.page == 1 {
            let source = self.game_key(self.index);
            let target = self.game_key(i).unwrap();
            if let Some(n) = self.existing(i, &id) {
                self.activate(n);
                self.origin = source.as_ref().and_then(|k| self.locate_game(k));
                let i = self.locate_game(&target).unwrap();
                self.page = 2;
                self.index = i;
                if !self.players.dirty {
                    let player = self.games[i]
                        .participants
                        .iter()
                        .find(|p| p.puuid == id)
                        .unwrap()
                        .clone();
                    self.load_profile(player);
                }
                self.analyze();
                return;
            }
            self.origin = Some(self.index);
        }
        self.page = 2;
        self.index = i;
        self.profile = None;
        if let Some(p) = self.games[i]
            .participants
            .iter()
            .find(|p| p.puuid == id)
            .cloned()
        {
            self.load_profile(p);
        }
        self.selected = Some(id);
        self.queries[1].clear();
        self.tab = 0;
        self.analyze();
    }
    pub(super) fn back(&mut self) {
        if self.origin.is_none() {
            self.navigate_back();
            return;
        }
        if let Some(i) = self.origin.take().filter(|&i| i < self.games.len()) {
            let key = self.game_key(i).unwrap();
            self.leave_players();
            let i = self.locate_game(&key).unwrap_or(0);
            self.review_key = Some(key);
            self.previous_player = None;
            self.page = 1;
            self.index = i;
            self.profile = None;
            self.selected = None;
            self.analyze();
        }
    }
}
enum RecentDetail {
    Local(usize),
    Parked(usize, GameKey),
}

#[test]
fn versus_recent_detail() -> Result<()> {
    let mut app = manual_selection_fixture()?;
    app.games[0].source = "sgp".into();
    app.games[0].game_creation = 100;
    app.games[0].game_id = 100;
    for p in &mut app.games[0].participants {
        p.game_id = 100;
    }
    let mut older = app.games[0].clone();
    older.game_id = 90;
    for p in &mut older.participants {
        p.game_id = 90;
    }
    older.game_creation = 90;
    let mut summary = older.clone();
    summary.participants.retain(|p| p.puuid == "test-1");
    let mut buf = cpui::Offscreen::new(880., 800., 1.)?;
    cpui::Context::new(Theme::light()).frame(&mut buf, &mut app);
    let serial = app.players.pages.pending.as_ref().unwrap().serial;
    app.complete_batch(
        serial,
        Ok(Batch {
            details: Default::default(),
            records: vec![older.clone()],
            next_offset: 1,
            end: true,
            archived: false,
        }),
    );
    app.back();
    app.automation.history = true;
    app.players.recent.games.push(summary);
    let target = |app: &Dashboard| {
        let rows = app.combined_recent(&app.games[0].participants[1]);
        let &(i, q, g) = rows.iter().find(|r| r.2.game_id == 90).unwrap();
        app.recent_detail(i, g, q)
    };
    app.account.push('x');
    assert!(target(&app).is_none());
    app.account.pop();
    app.open_recent(target(&app).unwrap(), "test-1".into());
    assert_eq!(app.games[app.index].game_id, 90);
    assert_eq!(app.games[app.index].participants.len(), 10);
    assert_eq!(app.selected.as_deref(), Some("test-1"));
    app.back();
    assert_eq!(app.games.len(), 1);
    assert_eq!(app.games[app.index].game_id, 100);
    app.players.parked.clear();
    assert!(target(&app).is_none());
    app.games.push(older);
    assert!(matches!(target(&app), Some(RecentDetail::Local(1))));
    Ok(())
}

#[test]
fn drill_down_and_return() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    app.page = 1;
    let p = app.games[0].participants[2].clone();
    app.choose(p.clone());
    assert_eq!(app.page, 2);
    let mut unrelated = app.games[0].clone();
    unrelated.participants.retain(|q| q.puuid != p.puuid);
    assert_eq!(app.focus(&unrelated), None);
    assert_eq!(app.profile.as_ref().unwrap().puuid, p.puuid);
    let i = app.history(&p)[1].0;
    app.inspect(i, p.puuid.clone());
    assert_eq!((app.page, app.index), (2, i));
    assert_eq!(app.games[i].participants.len(), 10);
    assert_eq!(app.profile.as_ref().unwrap().puuid, p.puuid);
    app.choose(p);
    assert!(app.profile.is_some());
    let original = app.games[0].game_id;
    let selected = app.games[i].game_id;
    let cutoff = app.games[i].game_creation;
    assert!(
        app.history(&app.games[i].participants[0])
            .iter()
            .all(|(j, _)| app.games[*j].game_creation <= cutoff)
    );
    let restore = app.archive_navigation();
    app.games.reverse();
    restore(&mut app);
    assert_eq!(app.games[app.index].game_id, selected);
    app.back();
    assert_eq!((app.page, app.games[app.index].game_id), (1, original));
    assert!(app.origin.is_none());
    Ok(())
}
pub(super) struct Comparison(String, Vec<(i64, String, f64)>);
fn has_values(values: &[f64]) -> bool {
    values.iter().any(|n| n.is_finite())
}
fn bar_name(i: usize, hero: &str) -> String {
    format!("#{} {}", i + 1, hero)
}
fn comparison(label: &str, mut bars: Vec<(i64, String, f64)>) -> Comparison {
    bars.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.2.is_finite().cmp(&a.2.is_finite()))
            .then_with(|| b.2.total_cmp(&a.2))
    });
    Comparison(label.into(), bars)
}
fn valid_duration(m: &MatchRecord) -> f64 {
    if m.game_duration > 0 {
        m.game_duration as f64
    } else {
        f64::NAN
    }
}
fn is_player_rating(key: &str) -> bool {
    matches!(
        key.replace(['_', '-'], "").to_ascii_lowercase().as_str(),
        "akariscore"
            | "computedakari"
            | "reviewscore"
            | "reviewmask"
            | "mvpscore"
            | "svpscore"
            | "playerscore"
            | "playerrating"
            | "mvp"
            | "svp"
    )
}
fn detail_value(m: &MatchRecord, p: &P, raw: &Details, key: &str, index: usize, i: usize) -> f64 {
    let row = raw.get(&p.puuid);
    if key == "killParticipation" {
        if !raw.is_empty() && row.is_none() {
            return f64::NAN;
        }
        return kill_participation(m, p, |q| raw.get(&q.puuid)).unwrap_or(f64::NAN);
    }
    if key == "damageGoldEfficiency"
        && let Some(r) = row
    {
        return match (r.get("totalDamageDealtToChampions"), r.get("goldEarned")) {
            (Some(&damage), Some(&gold)) => efficiency(damage, gold).unwrap_or(f64::NAN),
            _ => f64::NAN,
        };
    }
    if let Some(&n) = row.and_then(|r| r.get(key)) {
        return match key {
            "teamDamagePercentage" | "damageTakenOnTeamPercentage" => n * 100.,
            _ => n,
        };
    }
    if !raw.is_empty() {
        let has = |key: &str| row.is_some_and(|r| r.contains_key(key));
        let team_has = |key: &str| {
            m.participants
                .iter()
                .filter(|q| q.team_id == p.team_id)
                .all(|q| raw.get(&q.puuid).is_some_and(|r| r.contains_key(key)))
        };
        match key {
            "kda" if has("kills") && has("assists") && has("deaths") => kda(p),
            "teamDamagePercentage" if team_has("totalDamageDealtToChampions") => shares(m, p)[0],
            "damageTakenOnTeamPercentage" if team_has("totalDamageTaken") => shares(m, p)[1],
            _ => f64::NAN,
        }
    } else {
        if let Some(metric) = METRICS.get(index) {
            return metric.2(m, p);
        }
        match key {
            "champLevel" => p.champion_level as f64,
            "gameLength" => valid_duration(m),
            "damageGoldEfficiency" => archived_efficiency(p).unwrap_or(f64::NAN),
            _ if m.platform_id == "DEMO" => demo_metric(key, i, m.game_id),
            _ => f64::NAN,
        }
    }
}
fn boolean_label(label: &str) -> bool {
    matches!(
        label,
        "一血"
            | "一血助攻"
            | "最高英雄伤害"
            | "首个防御塔摧毁"
            | "首个防御塔助攻"
            | "首个水晶击杀"
            | "首个水晶助攻"
            | "主水晶暴露"
            | "重开投降"
            | "游戏以客户端内投降结束"
            | "游戏以投降结束"
            | "发起客户端内投降结束"
            | "队伍提前投降"
            | "队伍客户端内投降"
            | "与客户端内投降发起者预组队"
            | "与严重违规者预组队"
            | "严重违规者"
            | "队友挂机"
            | "英雄处于战斗状态"
            | "win"
    )
}
fn display_value(label: &str, n: f64) -> String {
    if !n.is_finite() {
        return "—".into();
    }
    if boolean_label(label) {
        return if n == 0. { "假" } else { "真" }.into();
    }

    if matches!(
        label,
        "首个防御塔时间" | "最早大龙时间" | "最早小龙时间" | "首杀到团灭最短时间" | "游戏总时长"
    ) {
        if n == 0. {
            return "0".into();
        }
        let seconds = n as i64;
        return format!("{:02}:{:02}", seconds / 60, seconds % 60);
    }
    if label.ends_with('%') {
        return format!("{n:.2}%");
    }
    if matches!(label, "KDA" | "对线对手视野得分优势")
        || label.starts_with("每分钟")
        || n.fract() != 0.
    {
        return format!("{n:.2}");
    }
    let s = format!("{n:.0}");
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
type Metric = (&'static str, &'static str, fn(&MatchRecord, &P) -> f64);
include!("catalog.rs");
fn ordered(queue: i64, all: bool) -> Vec<(&'static str, &'static str, &'static str, usize)> {
    let mut rows = CATALOG.to_vec();
    if !all && core_model::is_arena_queue(queue) {
        for row in &mut rows {
            if matches!(
                row.2,
                "kills"
                    | "deaths"
                    | "assists"
                    | "totalDamageDealtToChampions"
                    | "totalDamageTaken"
                    | "damageGoldEfficiency"
            ) {
                row.0 = "竞技场核心"
            }
        }
        rows.sort_by_key(|row| match row.0 {
            "竞技场核心" => 0,
            "统计" => 1,
            "目标" | "视野" | "建筑" => 3,
            _ => 2,
        });
    }
    if !all && (queue == 450 || core_model::is_hex_queue(queue)) {
        for row in &mut rows {
            if matches!(
                row.2,
                "kills" | "deaths" | "assists" | "totalDamageDealtToChampions"
            ) {
                row.0 = "大乱斗核心"
            } else if row.2 == "snowballsHit" {
                row.0 = "雪球趣味"
            }
        }
        let priority = [
            "大乱斗核心",
            "统计",
            "伤害数据",
            "治疗",
            "战斗数据",
            "雪球趣味",
            "技能",
            "战斗进阶",
            "团战",
            "控制",
            "生存技巧",
            "信号",
            "游戏状态",
            "其他",
            "经济",
            "建筑",
            "视野",
            "目标",
        ];
        rows.sort_by_key(|r| {
            priority
                .iter()
                .position(|g| *g == r.0)
                .unwrap_or(usize::MAX)
        });
    }
    rows
}
const METRICS: &[Metric] = &[
    ("综合效率", "KDA", |_, p| kda(p)),
    ("综合效率", "击杀参与率 %", |m, p| shares(m, p)[2]),
    ("综合效率", "每分钟伤害", |m, p| {
        p.total_damage_dealt_to_champions as f64 * 60. / valid_duration(m)
    }),
    ("综合效率", "每分钟金币", |m, p| {
        p.gold_earned as f64 * 60. / valid_duration(m)
    }),
    ("综合效率", "团队伤害占比 %", |m, p| {
        shares(m, p)[0]
    }),
    ("综合效率", "团队承伤占比 %", |m, p| {
        shares(m, p)[1]
    }),
    ("战斗与多杀", "击杀", |_, p| p.kills as f64),
    ("战斗与多杀", "死亡", |_, p| p.deaths as f64),
    ("战斗与多杀", "助攻", |_, p| p.assists as f64),
    ("战斗与多杀", "单杀", |_, p| p.solo_kills as f64),
    ("战斗与多杀", "双杀", |_, p| p.double_kills as f64),
    ("战斗与多杀", "三杀", |_, p| p.triple_kills as f64),
    ("战斗与多杀", "四杀", |_, p| p.quadra_kills as f64),
    ("战斗与多杀", "五杀", |_, p| p.penta_kills as f64),
    ("战斗与多杀", "最高连杀", |_, p| {
        p.largest_killing_spree as f64
    }),
    ("战斗与多杀", "最高多杀", |_, p| {
        p.largest_multi_kill as f64
    }),
    ("战斗与多杀", "最高暴击", |_, p| {
        p.largest_critical_strike as f64
    }),
    ("战斗与多杀", "敌方塔下击杀", |_, p| {
        p.kills_near_enemy_turret as f64
    }),
    ("战斗与多杀", "己方塔下击杀", |_, p| {
        p.kills_under_own_turret as f64
    }),
    ("伤害细分", "对英雄总伤害", |_, p| {
        p.total_damage_dealt_to_champions as f64
    }),
    ("伤害细分", "物理伤害", |_, p| {
        p.physical_damage_dealt_to_champions as f64
    }),
    ("伤害细分", "魔法伤害", |_, p| {
        p.magic_damage_dealt_to_champions as f64
    }),
    ("伤害细分", "真实伤害", |_, p| {
        p.true_damage_dealt_to_champions as f64
    }),
    ("伤害细分", "防御塔伤害", |_, p| {
        p.damage_dealt_to_turrets as f64
    }),
    ("伤害细分", "摧毁防御塔", |_, p| {
        p.turret_kills as f64
    }),
    ("承受与减免", "承受总伤害", |_, p| {
        p.total_damage_taken as f64
    }),
    ("承受与减免", "物理承伤", |_, p| {
        p.physical_damage_taken as f64
    }),
    ("承受与减免", "魔法承伤", |_, p| {
        p.magic_damage_taken as f64
    }),
    ("承受与减免", "真实承伤", |_, p| {
        p.true_damage_taken as f64
    }),
    ("承受与减免", "自身减免含自盾", |_, p| {
        p.damage_self_mitigated as f64
    }),
    ("治疗与护盾", "提供的总治疗", |_, p| {
        p.total_heal as f64
    }),
    ("治疗与护盾", "对队友治疗", |_, p| {
        p.total_heals_on_teammates as f64
    }),
    ("治疗与护盾", "队友护盾", |_, p| {
        p.total_damage_shielded_on_teammates as f64
    }),
    ("治疗与护盾", "有效治疗与护盾", |_, p| {
        p.effective_heal_and_shielding as f64
    }),
    ("治疗与护盾", "治疗目标数", |_, p| {
        p.total_units_healed as f64
    }),
    ("控制与趣味", "雪球命中", |_, p| {
        p.snowballs_hit as f64
    }),
    ("控制与趣味", "阵亡秒数", |_, p| {
        p.total_time_spent_dead as f64
    }),
    ("控制与趣味", "控制秒数", |_, p| {
        p.time_ccing_others as f64
    }),
    ("控制与趣味", "经济", |_, p| p.gold_earned as f64),
    ("控制与趣味", "Q 施放", |_, p| p.spell1_casts as f64),
    ("控制与趣味", "W 施放", |_, p| p.spell2_casts as f64),
    ("控制与趣味", "E 施放", |_, p| p.spell3_casts as f64),
    ("控制与趣味", "R 施放", |_, p| p.spell4_casts as f64),
];
#[test]
fn filter_and_compare() {
    assert_eq!(CATALOG.len(), 232);
    let keys: std::collections::BTreeSet<_> = CATALOG.iter().map(|r| r.2).collect();
    assert_eq!(keys.len(), CATALOG.len());
    let rows = ordered(2400, false);
    assert_eq!(rows.last().unwrap().0, "目标");
    assert!(rows.iter().position(|r| r.0 == "雪球趣味") < rows.iter().position(|r| r.0 == "视野"));
    assert_eq!(ordered(2400, false)[0].0, "大乱斗核心");
    assert_eq!(ordered(450, true), CATALOG);
    assert_eq!(ordered(1700, false)[0].0, "竞技场核心");
    assert_eq!(ordered(1750, false)[0].0, "竞技场核心");
    assert_eq!(ordered(2403, false)[0].0, "大乱斗核心");
    assert_eq!(ordered(420, false), CATALOG);
    let c = comparison(
        "击杀",
        (0..10)
            .map(|i| (if i % 2 == 0 { 100 } else { 200 }, i.to_string(), i as f64))
            .collect(),
    );
    assert_eq!(
        c.1.iter().map(|x| x.2 as i32).collect::<Vec<_>>(),
        [8, 6, 4, 2, 0, 9, 7, 5, 3, 1]
    );
    assert_eq!(display_value("击杀参与率 %", 67.16), "67.16%");
    assert_eq!(display_value("伤害", 43520.), "43,520");
}
fn squad(i: usize) -> char {
    (b'A' + i as u8) as char
}
fn squad_color(i: usize) -> Color {
    Color::hex([0xa174ef, 0xec892e, 0xec68aa, 0x24baaa][i % 4])
}

fn demo_metric(key: &str, player: usize, game: i64) -> f64 {
    let seed = key.bytes().fold(game as u64 * 31 + player as u64, |n, b| {
        n.wrapping_mul(131).wrapping_add(b as u64)
    });
    let limit = match key {
        "firstBloodKill"
        | "firstBloodAssist"
        | "highestChampionDamage"
        | "firstTowerKill"
        | "firstTowerAssist"
        | "firstInhibitorKill"
        | "firstInhibitorAssist"
        | "hadOpenNexus"
        | "gameEndedInEarlySurrender"
        | "gameEndedInIGNBSurrender"
        | "gameEndedInSurrender"
        | "causedEarlySurrender"
        | "causedGameEndFromIGNBSurrender"
        | "earlySurrenderAccomplice"
        | "teamEarlySurrendered"
        | "teamIGNBSurrendered"
        | "wasPremadeWithIGNBGameEndCauser"
        | "wasPremadeWithSevereTransgressor"
        | "wasSevereTransgressor"
        | "hadAfkTeammate"
        | "PlayerBehavior_IsHeroInCombat" => 2,
        "champExperience" => 20000,
        "goldSpent" => 16000,
        "totalMinionsKilled" => 150,
        "longestTimeSpentLiving" => 500,
        k if k.contains("Damage") => 60000,
        k if k.ends_with("Casts") => 20,
        _ => 13,
    };
    (seed % limit) as f64
}

#[test]
fn archive_projection_matches_full_metrics() {
    let root = serde_json::json!({"info":{
        "gameType":"MATCHED_GAME","gameDuration":1200,"mapId":11,
        "participants":[{"puuid":"a","goldEarned":10000,"soloKills":1,
            "PlayerBehavior":{"kills":2},"challenges":{"soloKills":3,"other":99}},
            {"puuid":"b","win":false,"gameEndedInEarlySurrender":true}]
    }});
    let mut full = core_model::history_metrics(&serde_json::to_vec(&root).unwrap()).unwrap();
    let mut projected = core_model::history_metrics_from_value(&root, archive_metric);
    assert!(!projected["a"].contains_key("other"));
    for data in [&mut full, &mut projected] {
        for row in data.values_mut() {
            row.retain(|key, _| archive_metric(key));
        }
    }
    assert_eq!(projected, full);
    assert!((projected["a"]["goldPerMinute"] - 500.).abs() < 1e-9);
}

#[test]
fn archived_metrics() -> Result<()> {
    let mut db = Storage::open(":memory:")?;
    for (duration, dpm, gpm) in [
        ("1200.5", "999.58", "499.79"),
        ("1200", "1000.00", "500.00"),
        ("0", "—", "—"),
        ("-1", "—", "—"),
        ("null", "—", "—"),
        ("", "—", "—"),
    ] {
        let json=r#"{"json":{"gameId":7,DURATION"participants":[{"puuid":"a","teamId":100,"totalDamageDealtToChampions":20000,"goldEarned":10000,"soloKills":9,"positionAssignedByMatchmaking":"TOP","selectedRolePreferences":["TOP","JUNGLE"],"PlayerBehavior":{"PlayerBehavior_IsHeroInCombat":true},"challenges":{"soloKills":3,"damageGoldEfficiency":99,"damageTakenOnTeamPercentage":0.125,"teamDamagePercentage":0.25,"earliestBaron":125}},{"puuid":"b","teamId":100,"kills":0,"win":false,"challenges":{"snowballsHit":0,"damagePerMinute":123.45,"goldPerMinute":0}}]}}"#.replace("DURATION",&if duration.is_empty(){String::new()}else{format!("\"gameDuration\":{duration},")});
        let m = league_bridge::parse_sgp_match_json("TEST", json.as_bytes())?;
        assert_eq!(m.participants[0].solo_kills, 3);
        db.upsert_match(&m, Some(json.as_bytes()))?;
        let m = db.get_match_detail("TEST", 7)?.unwrap();
        let raw = db.details(&m)?;
        let cache = Default::default();
        let records = Dashboard::records(&db, std::slice::from_ref(&m), &cache);
        assert_eq!(
            records.stats(&[m.participants.iter().find(|p| p.puuid == "a").unwrap()]),
            ("—".into(), "—".into())
        );
        let roles = core_model::match_details(&db.raw("TEST", 7)?.unwrap())?.1;
        assert_eq!(
            role_text(&roles["a"]["positionAssignedByMatchmaking"]),
            "上路"
        );
        assert_eq!(
            role_text(&roles["a"]["selectedRolePreferences"]),
            "上路/打野"
        );
        assert_eq!(roles["a"]["selectedRolePreferences"], "TOP/JUNGLE");
        for p in &m.participants {
            assert_eq!(
                records.gpm(&m, p),
                if p.puuid == "a" { gpm } else { "0.00" }
            );
            assert_eq!(records.win(p), (p.puuid == "b").then_some(false));
        }

        let show = |id: &str, key: &str| {
            let p = m.participants.iter().find(|p| p.puuid == id).unwrap();
            let (_, label, _, index) = CATALOG.iter().find(|r| r.2 == key).unwrap();
            display_value(label, detail_value(&m, p, &raw, key, *index, 0))
        };
        for (key, value) in [
            ("damagePerMinute", dpm),
            ("goldPerMinute", gpm),
            ("damageGoldEfficiency", "200.00%"),
            ("soloKills", "3"),
            ("kills", "—"),
            ("snowballsHit", "—"),
            ("PlayerBehavior_IsHeroInCombat", "真"),
            ("teamDamagePercentage", "25.00%"),
            ("damageTakenOnTeamPercentage", "12.50%"),
            ("earliestBaron", "02:05"),
        ] {
            assert_eq!(show("a", key), value, "{key} {duration}")
        }
        assert_eq!(show("b", "damagePerMinute"), "123.45");
        assert_eq!(show("b", "goldPerMinute"), "0.00");
        assert_eq!(show("b", "kills"), "0");
        assert_eq!(show("b", "snowballsHit"), "0");
    }
    Ok(())
}

#[test]
fn history_participation_requires_valid_evidence() {
    let mut m = MatchRecord::default();
    for (i, kills) in [16, 7, 2, 10, 1].into_iter().enumerate() {
        m.participants.push(P {
            puuid: i.to_string(),
            team_id: 100,
            kills,
            ..Default::default()
        });
    }
    let pct = |m: &MatchRecord| kill_participation(m, &m.participants[0], |_| None);
    m.participants[0].assists = 22;
    assert_eq!(pct(&m), None);
    m.participants[0].assists = 20;
    assert_eq!(pct(&m), Some(100.));
    m.participants[0].assists = 2;
    assert_eq!(pct(&m), Some(50.));
    for q in &mut m.participants {
        q.assists = 0;
        q.kills = 0;
    }
    assert_eq!(pct(&m), None);
    m.participants[0].kills = 1;
    m.participants.pop();
    assert_eq!(pct(&m), None);
    let mut raw = Details::new();
    for (v, expected) in [
        (1.06, None),
        (-0.1, None),
        (0., Some(0.)),
        (0.75, Some(75.)),
    ] {
        raw.entry("0".into())
            .or_default()
            .insert("killParticipation".into(), v);
        let actual = detail_value(&m, &m.participants[0], &raw, "killParticipation", 0, 0);
        assert_eq!(actual.is_finite().then_some(actual), expected);
    }
}

#[test]
fn catalog_visibility() -> Result<()> {
    assert!(!has_values(&[f64::NAN, f64::NAN]));
    assert!(has_values(&[0., f64::NAN]));
    let fields = CATALOG
        .iter()
        .filter(|r| {
            !matches!(
                r.2,
                "positionAssignedByMatchmaking" | "selectedRolePreferences"
            )
        })
        .map(|r| {
            let value = match r.2 {
                "killParticipation" | "teamDamagePercentage" | "damageTakenOnTeamPercentage" => {
                    "0.625"
                }
                _ => "125",
            };
            format!("\"{}\":{value}", r.2)
        })
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(r#"{{"gameId":1,"participants":[{{"puuid":"u",{fields}}}]}}"#);
    let m = league_bridge::parse_sgp_match_json("TEST", json.as_bytes())?;
    let raw = core_model::details(json.as_bytes())?;
    let mut counts = (0, 0, 0, 0);
    for &(_, label, key, index) in CATALOG {
        if matches!(
            key,
            "positionAssignedByMatchmaking" | "selectedRolePreferences"
        ) {
            continue;
        }
        let value = detail_value(&m, &m.participants[0], &raw, key, index, 0);
        let shown = display_value(label, value);
        assert_ne!(shown, "—", "{key}");
        println!("METRIC\t{key}\t{shown}");
        if shown == "真" {
            counts.0 += 1;
            assert_eq!(display_value(label, 0.), "假");
        }
        if shown == "02:05" {
            assert_eq!(display_value(label, 0.), "0");
            counts.1 += 1;
        }
        if shown == "62.50%" {
            counts.2 += 1;
        }
        counts.3 += 1;
    }
    assert_eq!(counts, (19, 5, 3, 230));
    Ok(())
}
#[test]
fn regional_navigation() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    let mut game = app.games[0].clone();
    let region = |m: &mut MatchRecord, key: &str| {
        m.platform_id = key.into();
        for p in &mut m.participants {
            p.platform_id = key.into()
        }
    };
    region(&mut game, "A");
    game.participants[0].puuid = "fixture-owner".into();
    let mut other = game.clone();
    region(&mut other, "B");
    app.games = vec![game];
    app.index = 0;
    app.page = 1;
    let p = app.games[0].participants[0].clone();
    let id = p.puuid.clone();
    app.db.upsert_player(&PlayerProfile {
        puuid: id.clone(),
        note: "legacy".into(),
        ..Default::default()
    })?;
    app.choose(p.clone());
    assert_eq!(app.profile.as_ref().unwrap().note, "legacy");
    app.previous_player = Some((0, id.clone()));
    let restore = app.archive_navigation();
    other.game_creation += 1;
    app.games.insert(0, other);
    app.refresh_archive(restore);
    assert_eq!(app.index, 1);
    assert!(app.profile.is_none());
    assert_eq!(app.previous_player, Some((1, id.clone())));
    assert_eq!(app.focus(&app.games[0]), None);
    assert_eq!(app.focus(&app.games[1]), Some(0));
    assert_eq!(app.history(&p).len(), 1);
    app.back();
    assert_eq!((app.page, app.index), (1, 1));
    app.db.upsert_player(&PlayerProfile {
        puuid: profile_key("A", &id),
        note: "A only".into(),
        ..Default::default()
    })?;
    app.inspect(1, id.clone());
    assert_eq!(app.profile.as_ref().unwrap().note, "A only");
    app.inspect(0, id);
    assert_eq!(app.profile.as_ref().unwrap().note, "");
    let restore = app.archive_navigation();
    app.games.clear();
    restore(&mut app);
    assert!(
        app.history(&p).is_empty()
            && app.selected.is_none()
            && app.profile.is_none()
            && app.origin.is_none()
    );
    Ok(())
}
#[test]
fn zero_gold_efficiency() -> Result<()> {
    let data=br#"{"json":{"gameId":17,"gameDuration":600,"queueId":420,"participants":[
 {"puuid":"a","teamId":100,"kills":6,"assists":7,"deaths":4,"win":true,"totalHeal":80,"totalMinionsKilled":70,"neutralMinionsKilled":5,"totalDamageTaken":150,"totalDamageDealtToChampions":150,"goldEarned":125,"visionScore":15,"akariScore":999},
 {"puuid":"b","teamId":100,"kills":14,"totalDamageTaken":50,"totalDamageDealtToChampions":50,"goldEarned":75,"visionScore":5},
 {"puuid":"c","teamId":200,"kills":99}]}}"#;
    let m = league_bridge::parse_sgp_match_json("TEST", data)?;
    let mut db = Storage::open(":memory:")?;
    db.upsert_match(&m, Some(data))?;
    let mut zero = db.details(&m)?;
    for key in [
        "kills",
        "assists",
        "win",
        "totalHeal",
        "totalMinionsKilled",
        "neutralMinionsKilled",
        "totalDamageTaken",
        "totalDamageDealtToChampions",
        "goldEarned",
        "visionScore",
    ] {
        zero.get_mut("a").unwrap().insert(key.into(), 0.);
    }
    assert!(detail_value(&m, &m.participants[0], &zero, "damageGoldEfficiency", 99, 0).is_nan());
    Ok(())
}
#[test]
fn roles_filters_and_chart() {
    assert_eq!(
        role_text("TOP.PRIMARY.TOP.JUNGLE.NONE"),
        "上路/主选/上路/打野"
    );
    assert_eq!(role_text("NONE.NONE.NONE.UNSELECTED"), "—");
    assert_eq!(role_text("TOP/JUNGLE"), "上路/打野");
    for queue in [420, 450, 2400, 1700, 1710] {
        for all in [false, true] {
            let rows = ordered(queue, all);
            assert_eq!(rows.len(), CATALOG.len());
            assert!(
                rows.iter()
                    .all(|r| !is_player_rating(r.2) && !metric_matches(r.0, r.1, r.2, "评分"))
            );
            assert!(rows.iter().any(|r| metric_matches(r.0, r.1, r.2, "伤转率")));
        }
        assert!(!is_player_rating("visionScore"));
    }
    let c = comparison(
        "团队伤害占比 %",
        (0..10)
            .map(|i| {
                (
                    if i < 5 { 100 } else { 200 },
                    bar_name(i, "同英雄"),
                    [f64::NAN, 0., 25., 12., 5.][i % 5],
                )
            })
            .collect(),
    );
    assert_eq!(c.1.len(), 10);
    for team in c.1.chunks(5) {
        assert_eq!(
            team.iter()
                .map(|b| display_value(&c.0, b.2))
                .collect::<Vec<_>>(),
            ["25.00%", "12.00%", "5.00%", "0.00%", "—"]
        );
    }
    assert_ne!(c.1[0].1, c.1[5].1);
}

#[test]
fn solo_label_precision() {
    assert_eq!(solo_label(None), None);
    assert_eq!(solo_label(Some(0.)), None);
    assert_eq!(solo_label(Some(0.049)), None);
    assert_eq!(solo_label(Some(0.06)).as_deref(), Some("场均单杀 0.1"));
    assert_eq!(solo_label(Some(1. / 3.)).as_deref(), Some("场均单杀 0.3"));
}

#[test]
fn roster_scroll_and_last_result() -> Result<()> {
    struct View(Dashboard, Option<MatchRecord>);
    impl App for View {
        fn ui(&mut self, ui: &mut Ui) {
            if let Some(game) = &self.1 {
                self.0.render_live(ui, game.clone(), &Default::default());
            } else {
                self.0.versus(ui);
            }
        }
    }
    for live in [false, true] {
        let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
        app.account = "test-0".into();
        app.automation.history = true;
        app.automation.count = 50;
        app.page = 2;
        let game = |id: i64| MatchRecord {
            platform_id: "TEST".into(),
            game_id: id,
            game_creation: 1_700_000_000_000 + id * 1000,
            queue_id: 450,
            participants: (0..10)
                .map(|i| P {
                    platform_id: "TEST".into(),
                    game_id: id,
                    team_id: if i < 5 { 100 } else { 200 },
                    puuid: format!("test-{i}"),
                    riot_name: format!("玩家{i}"),
                    champion_id: i + 1,
                    spells: if i == 0 && id == 50 {
                        vec![32, 4]
                    } else {
                        vec![4, 32]
                    },
                    kills: id,
                    deaths: 1,
                    assists: i,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        app.games = (1..=50).rev().map(game).collect();
        let mut view = View(app, live.then(|| game(51)));
        let mut buf = cpui::Offscreen::new(1080., 900., 1.)?;
        let mut ctx = cpui::Context::new(Theme::light());
        let at = |ctx: &cpui::Context, label: &str| {
            ctx.accessibility().nodes.iter().find_map(|(_, n)| {
                (n.label().or(n.value())? == label).then(|| {
                    let r = n.bounds().unwrap();
                    (((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32)
                })
            })
        };
        let start = std::time::Instant::now();
        ctx.frame(&mut buf, &mut view);
        eprintln!("live={live} cold={:?}", start.elapsed());
        assert!(at(&ctx, "闪现异位").is_some());
        for hidden in [true, false] {
            view.0.automation.hide_flash_tag = hidden;
            view.0.automation.save(&view.0.db)?;
            view.0.automation = AutomationConfig::load(&view.0.db)?;
            ctx.frame(&mut buf, &mut view);
            assert_eq!(at(&ctx, "闪现异位").is_none(), hidden);
        }
        let badge = at(&ctx, "闪现异位").unwrap();
        assert_eq!(
            ctx.accessibility()
                .nodes
                .iter()
                .filter(|(_, n)| n.label().or(n.value()) == Some("闪现异位"))
                .count(),
            1
        );
        if let Some(dir) = std::env::var_os("FLASH_CAPTURE") {
            ctx.input.pointer = Some(badge);
            ctx.frame(&mut buf, &mut view);
            std::thread::sleep(std::time::Duration::from_millis(110));
            ctx.frame(&mut buf, &mut view);
            std::thread::sleep(std::time::Duration::from_millis(160));
            ctx.frame(&mut buf, &mut view);
            let mut bytes = b"P6\n1080 900\n255\n".to_vec();
            bytes.extend(
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
            );
            std::fs::write(
                std::path::Path::new(&dir).join(if live { "live.ppm" } else { "archive.ppm" }),
                bytes,
            )?;
        }
        let first = at(&ctx, "50/1/0").unwrap();
        for i in 0..10 {
            assert!(at(&ctx, &format!("50/1/{i}")).is_some());
        }
        assert!(at(&ctx, "1/1/0").is_none());
        let start = std::time::Instant::now();
        ctx.frame(&mut buf, &mut view);
        eprintln!("live={live} warm={:?}", start.elapsed());
        ctx.input.pointer = Some(first);
        ctx.input.scroll = 26.;
        ctx.frame(&mut buf, &mut view);
        assert_eq!(at(&ctx, "49/1/0").unwrap().1, first.1);
        ctx.input.scroll = 2000.;
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut view);
        }
        let last = at(&ctx, "1/1/0").unwrap();
        assert!(at(&ctx, "50/1/0").is_none());
        assert_eq!(last.1 - at(&ctx, "2/1/0").unwrap().1, 26.);
        for i in 1..10 {
            assert!(at(&ctx, &format!("50/1/{i}")).is_some());
            assert!(at(&ctx, &format!("1/1/{i}")).is_none());
        }
        ctx.input.pointer = Some(last);
        ctx.frame(&mut buf, &mut view);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, &mut view);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut buf, &mut view);
        if live {
            ctx.frame(&mut buf, &mut view);
            assert!(at(&ctx, "单场结算").is_some());
            assert!(ctx.accessibility().nodes.iter().any(|(_, n)| {
                n.label()
                    .or(n.value())
                    .is_some_and(|s| s.starts_with("#1  "))
            }));
        } else {
            assert_eq!(view.0.games[view.0.index].game_id, 1);
            assert_eq!(view.0.selected.as_deref(), Some("test-0"));
        }
    }
    Ok(())
}

#[test]
fn versus_alignment() -> Result<()> {
    struct View(Dashboard);
    impl App for View {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.versus_cards(ui, |app, m| {
                PrivacyBadges::collect(m, app.verified_player(m), BadgeView::Teams, |_, p| {
                    (matches!(p.puuid.as_str(), "1" | "3" | "7"), p.puuid == "4")
                })
            });
        }
    }
    let mut app = View(Dashboard::demo_fixture()?);
    app.0.apply_events([
        BridgeEvent::Account("test-0".into()),
        BridgeEvent::Connected("TEST".into(), "旅人".into()),
    ]);
    app.0.games = (0..3)
        .map(|i| MatchRecord {
            platform_id: "TEST".into(),
            game_id: 3 - i,
            game_creation: 3000 - i * 1000,
            queue_id: 450,
            participants: (0..10)
                .filter(|n| i == 0 || n % 5 < 2)
                .map(|n| P {
                    team_id: if n < 5 { 100 } else { 200 },
                    game_id: 3 - i,
                    puuid: if n == 0 {
                        "test-0".into()
                    } else {
                        n.to_string()
                    },
                    riot_name: format!("旅人{n}{}", "长".repeat(if n == 4 { 30 } else { 0 })),
                    champion_id: n + 1,
                    solo_kills: i64::from(i == 0 && n % 5 == 1),
                    gold_earned: 12000,
                    total_damage_dealt_to_champions: 15000,
                    premade_group_id: (n % 5 < 2).then(|| "party".into()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
        .collect();
    app.0.index = 0;
    app.0.cross.clear();
    for (width, scale, theme) in [(660., 1.5, Theme::dark()), (1280., 1., Theme::light())] {
        let mut buf = cpui::Offscreen::new(width, 1000., scale)?;
        let mut ctx = cpui::Context::new(theme);
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut app);
        }
        if let Some(dir) = std::env::var_os("MATCH_STATS_QA") {
            let mut bytes = format!("P6\n{} {}\n255\n", width * scale, 1000. * scale).into_bytes();
            bytes.extend(
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
            );
            std::fs::write(
                std::path::Path::new(&dir).join(if width < 700. {
                    "narrow.ppm"
                } else {
                    "versus.ppm"
                }),
                bytes,
            )?;
        }
        // Archive history includes the selected game, even with no earlier matches.
        let team_gap = |ctx: &cpui::Context| {
            let titles: Vec<_> = ctx
                .accessibility()
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    n.label()
                        .or(n.value())?
                        .starts_with("旅人")
                        .then(|| n.bounds().unwrap().y0)
                })
                .collect();
            titles[5] - titles[0]
        };
        let mixed_gap = team_gap(&ctx);
        for label in ["生涯隐藏", "战绩受限", "上局队友"] {
            assert!(
                ctx.accessibility()
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label().or(n.value()) == Some(label)),
                "{label}"
            );
        }
        let tree = ctx.accessibility();
        let labels: Vec<_> = tree
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect();
        for text in ["截至本局", "临时显示", "只读摘要", "暂无整局详情"] {
            assert!(!labels.iter().any(|l| l.contains(text)), "{text}");
        }
        assert_eq!(
            labels
                .iter()
                .copied()
                .filter(|l| l.starts_with("场均单杀"))
                .collect::<Vec<_>>(),
            ["场均单杀 0.3"; 2]
        );
        for prefix in ["旅人", "场) ·", "常用", "大乱斗"] {
            let rows: Vec<_> = ctx
                .accessibility()
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    let label = n.label().or(n.value())?;
                    let matched = if prefix == "大乱斗" {
                        label == prefix
                    } else {
                        label.contains(prefix)
                    };
                    matched.then(|| n.bounds().unwrap().y0)
                })
                .collect();
            eprintln!("{prefix} {rows:?}");
            let stride = if prefix == "大乱斗" { 9 } else { 5 };
            assert_eq!(rows.len(), 2 * stride);
            for side in rows.chunks(stride) {
                for i in if stride == 9 {
                    [0, 3, 6, 7, 8]
                } else {
                    [0, 1, 2, 3, 4]
                } {
                    assert_eq!(side[i], side[0]);
                }
            }
        }
        if width < 700. {
            let left = |ctx: &cpui::Context| {
                ctx.accessibility()
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label().or(n.value()) == Some("常用"))
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap()
                    .x0
            };
            let before = left(&ctx);
            ctx.input.pointer = Some((400., 180.));
            ctx.input.scroll_x = 350.;
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut app);
            }
            assert!(left(&ctx) < before);
            continue;
        }
        fn click(
            ctx: &mut cpui::Context,
            buf: &mut cpui::Offscreen,
            app: &mut View,
            label: &str,
            index: usize,
        ) {
            let target = ctx
                .accessibility()
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    (node.label().or(node.value()) == Some(label)).then(|| node.bounds().unwrap())
                })
                .nth(index)
                .unwrap();
            ctx.input.pointer = Some((target.x0 as f32 + 4., target.y0 as f32 + 4.));
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(buf, app);
            ctx.input.down = false;
            ctx.input.released = true;
            ctx.frame(buf, app);
        }
        // Invalid IDs have neither recent rows nor a clickable profile.
        app.0.account = "0".into();
        for g in &mut app.0.games {
            g.participants[0].puuid = "0".into();
        }
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut app);
        }
        assert!(app.0.history(&app.0.games[0].participants[0]).is_empty());
        let before = app.0.selected.clone();
        click(&mut ctx, &mut buf, &mut app, "旅人0", 0);
        assert_eq!(app.0.selected, before);
        assert_eq!(app.0.index, 0);
        app.0.games.truncate(1);
        app.0.games[0].participants[0].puuid = "test-0".into();
        app.0.account.clear();
        for p in &mut app.0.games[0].participants {
            p.premade_group_id = None;
        }
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut app);
        }
        assert!(team_gap(&ctx) < mixed_gap);
        click(&mut ctx, &mut buf, &mut app, "伤转 125%", 1);
        assert_eq!(app.0.selected.as_deref(), Some("1"));
    }
    Ok(())
}

#[test]
fn archived_health_by_game_and_player() {
    let raw = core_model::history_metrics(
        br#"{"info":{"gameId":77,"participants":[
        {"puuid":"other","totalDamageTaken":300,"totalHeal":100},
        {"puuid":"me","totalDamageTaken":123,"totalHeal":80,"totalHealsOnTeammates":60}
    ]}}"#,
    )
    .unwrap();
    let mut p = P {
        platform_id: "TEST".into(),
        game_id: 77,
        puuid: "me".into(),
        ..Default::default()
    };
    let mut rows = Details::new();
    rows.insert(participant_key(&p), raw["me"].clone());
    p.puuid = "other".into();
    rows.insert(participant_key(&p), raw["other"].clone());
    p.puuid = "me".into();
    p.game_id = 78;
    rows.insert(participant_key(&p), Default::default());
    let data = std::cell::RefCell::new(rows);
    let r = Records::new(data.borrow());
    assert_eq!(r.value(&p, "totalHeal", 0), None);
    p.game_id = 77;
    assert_eq!(r.value(&p, "totalDamageTaken", 0), Some(123.));
    assert_eq!(r.value(&p, "totalHeal", 0), Some(80.));
    assert_eq!(r.value(&p, "totalHealsOnTeammates", 0), Some(60.));
    p.puuid = "other".into();
    assert_eq!(r.value(&p, "totalHealsOnTeammates", 0), None);
}

#[test]
fn match_stats_peaks() {
    let mut m = MatchRecord::default();
    let mut raw = Details::new();
    for (i, team_id) in [100, 200, 200].into_iter().enumerate() {
        let p = P {
            puuid: i.to_string(),
            team_id,
            total_heal: 999,
            ..Default::default()
        };
        let row = raw.entry(participant_key(&p)).or_default();
        row.insert("magicDamageTaken".into(), [5.25, 2., 1.][i]);
        row.insert("totalDamageDealtToChampions".into(), [1., 3., 9.75][i]);
        if i < 2 {
            row.insert("totalHeal".into(), [0., 80.][i]);
        }
        row.insert("totalDamageTaken".into(), [120., 20., 0.][i]);
        m.participants.push(p);
    }
    let data = std::cell::RefCell::new(raw);
    let r = Records::new(data.borrow());
    let damage = bar_metrics(&r, &m, 1);
    assert_eq!(damage[3].peak, 9.75);
    assert_eq!(damage[5].peak, 5.25);
    assert_eq!(damage[7].peak, 120.);
    let heal = |p: &P| p.total_heal;
    assert_eq!(r.peak(&m, "totalHeal", heal), 80.);
    assert_eq!(
        r.peak(&m, "totalDamageTaken", |p| p.total_damage_taken),
        120.
    );
    assert_eq!(r.amount(&m.participants[0], "totalHeal", heal), Some(0.));
    assert_eq!(r.amount(&m.participants[2], "totalHeal", heal), None);
    assert!(amount_row("治疗", "totalHealsOnTeammates"));
    assert!(!amount_row("治疗", "totalUnitsHealed"));
    assert!(!amount_row("控制", "timeCCingOthers"));
}

#[test]
fn privacy_tracks_verified_identity() {
    let mut m = MatchRecord {
        platform_id: "TEST".into(),
        participants: ["a", "b", "c", "d", "e", "f", "g", "g"]
            .into_iter()
            .map(|id| P {
                puuid: id.into(),
                riot_name: if id == "e" { "匿名" } else { "同名" }.into(),
                platform_id: if id == "f" { "OTHER" } else { "TEST" }.into(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let selected = &m.participants[1];
    let profile = PrivacyBadges::collect(&m, Some("a"), BadgeView::Profile(selected), |_, p| {
        assert_eq!(p.puuid, "b");
        (true, false)
    });
    assert_eq!(profile.0.len(), 1);
    let signals = |owner: &str, p: &P| match (owner, p.puuid.as_str()) {
        ("a", "a") => (true, true),
        ("a", "b") => (false, true),
        ("a", "c") => (true, false),
        (_, "a" | "b" | "c" | "d") => (false, false),
        _ => panic!("unverified participant"),
    };
    for _ in 0..2 {
        let badges = PrivacyBadges::collect(&m, Some("a"), BadgeView::All, signals);
        assert_eq!(badges.0.len(), 3);
        assert_eq!(badges.0["a"], "生涯隐藏");
        assert_eq!(badges.0["b"], "战绩受限");
        assert_eq!(badges.0["c"], "生涯隐藏");
        assert!(
            PrivacyBadges::collect(&m, None, BadgeView::All, |_, _| unreachable!())
                .0
                .is_empty()
        );
        assert!(
            PrivacyBadges::collect(&m, Some("b"), BadgeView::All, signals)
                .0
                .is_empty()
        );
        m.participants.reverse();
    }
}

#[test]
fn match_stats_render() -> Result<()> {
    struct View(MatchRecord, usize, Dashboard);
    impl App for View {
        fn ui(&mut self, ui: &mut Ui) {
            let data = std::cell::RefCell::new(Details::new());
            let records = Records::new(data.borrow());
            let metrics = bar_metrics(&records, &self.0, self.1);
            let badges = PrivacyBadges::collect(
                &self.0,
                self.2.verified_player(&self.0),
                BadgeView::All,
                |_, p| match p.puuid.as_str() {
                    "1" => (true, true),
                    "2" => (false, true),
                    "4" => (true, false),
                    _ => (false, false),
                },
            );
            for team in [100, 200] {
                self.2.table(
                    &badges,
                    |ui, _, _, size, _| {
                        ui.canvas(size, size).paint(|p| {
                            p.rounded(
                                Rect::new(0., 0., size as f32, size as f32),
                                1.,
                                Color::hex(0x445566),
                            )
                        });
                    },
                    &records,
                    &metrics,
                    ui,
                    &self.0,
                    team,
                    self.1,
                    &mut None,
                );
            }
        }
    }
    let mut view = View(
        MatchRecord {
            platform_id: "TEST".into(),
            winning_team_id: 100,
            participants: (1..=4)
                .map(|i| P {
                    puuid: i.to_string(),
                    riot_name: format!("测试玩家{i}"),
                    team_id: if i < 3 { 100 } else { 200 },
                    champion_level: 18,
                    premade_group_id: Some("蓝1".into()),
                    largest_multi_kill: 3,
                    win: i < 3,
                    kills: i,
                    total_heal: 10000 * i,
                    total_heals_on_teammates: 1000 * (i - 1),
                    total_damage_taken: i * 9999,
                    physical_damage_taken: i * 9999,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        },
        0,
        Dashboard::demo_fixture()?,
    );
    view.2.apply_events([
        BridgeEvent::Account("1".into()),
        BridgeEvent::Connected("TEST".into(), "测试玩家1".into()),
    ]);
    for tab in 0..=2 {
        view.1 = tab;
        let w = if tab == 0 { 1080 } else { 960 };
        let mut buf = cpui::Offscreen::new(w as f32, 500., 1.)?;
        let mut ctx = cpui::Context::new(if tab == 1 {
            Theme::dark()
        } else {
            Theme::light()
        });
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut view);
        }
        if let Some(dir) = std::env::var_os("MATCH_STATS_QA") {
            let mut bytes = format!("P6\n{w} 500\n255\n").into_bytes();
            bytes.extend(
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
            );
            std::fs::write(
                std::path::Path::new(&dir).join(format!("tab-{tab}.ppm")),
                bytes,
            )?;
        }
        let tree = ctx.accessibility();
        let labels: Vec<_> = tree
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .filter(|v| matches!(*v, "生涯隐藏" | "战绩受限" | "我") || v.starts_with("测试玩家"))
            .collect();
        assert_eq!(
            labels,
            [
                "测试玩家1",
                "生涯隐藏",
                "我",
                "测试玩家2",
                "战绩受限",
                "测试玩家3",
                "测试玩家4",
                "生涯隐藏"
            ]
        );
        let mut levels = 0;
        for (_, n) in &ctx.accessibility().nodes {
            let Some(label) = n.label().or(n.value()) else {
                continue;
            };
            if label == "18级" {
                levels += 1;
                assert!(n.bounds().unwrap().x0 > 55.);
            }
            if label.contains("队友护盾 ") {
                assert!(n.bounds().unwrap().x1 <= w as f64 - 20.);
            }
        }
        assert_eq!(levels, 4);
    }
    Ok(())
}

#[test]
fn match_review_scroll() -> Result<()> {
    struct Review(Dashboard);
    impl App for Review {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.review(ui);
        }
    }
    let mut view = Review(Dashboard::demo_fixture()?);
    view.0.games = vec![MatchRecord {
        platform_id: "TEST".into(),
        game_id: 71,
        queue_id: 450,
        winning_team_id: 100,
        game_duration: 600,
        participants: (1..=10)
            .map(|i| P {
                game_id: 71,
                puuid: i.to_string(),
                riot_name: match i {
                    1 => "蓬渔宴".into(),
                    10 => "GloriousPlayerLong".into(),
                    _ => format!("玩家{i}"),
                },
                riot_tag: "00123".into(),
                team_id: if i <= 5 { 100 } else { 200 },
                win: i <= 5,
                kills: if i == 2 { 30 } else { i },
                champion_level: 18,
                largest_multi_kill: if i == 10 { 3 } else { 0 },
                total_heal: 12345,
                damage_self_mitigated: 90000 + i,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }];
    let rows: Vec<_> = view.0.games[0].participants.iter().map(|p| serde_json::json!({
        "puuid":p.puuid,"teamId":p.team_id,"win":p.win,"kills":p.kills,"deaths":0,
        "assists":0,"totalHeal":12345,"totalDamageTaken":p.puuid.parse::<i64>().unwrap()*100,
        "damageSelfMitigated":p.damage_self_mitigated,
        "totalDamageDealtToChampions":15000,"totalMinionsKilled":70,"neutralMinionsKilled":0,
        "goldEarned":12000,"visionScore":15,"akariScore":999,"computedAkari":998,"reviewScore":997,"reviewMask":6
    })).collect();
    let bytes = serde_json::to_vec(
        &serde_json::json!({"gameDuration":600,"participants":rows,"teams":[{"teamId":100,"towerKills":4,"inhibitorKills":2,"dragonKills":3,"baronKills":0,"hordeKills":5,"riftHeraldKills":1},{"teamId":200,"towerKills":0}]}),
    )?;
    view.0.db.upsert_match(&view.0.games[0], Some(&bytes))?;
    view.0.apply_events([
        BridgeEvent::Account("10".into()),
        BridgeEvent::Connected("TEST".into(), "GloriousPlayerLong".into()),
    ]);
    view.0.inspect(0, "1".into());
    for width in [800, 960, 1080] {
        for tab in 0..=3 {
            view.0.tab = tab;
            let scale = if width == 960 { 2 } else { 1 };
            let mut buf = cpui::Offscreen::new(width as f32, 760., scale as f32)?;
            let mut ctx = cpui::Context::new(Theme::light());
            for (x, y) in [(0., 0.), (2000., 0.), (0., 2000.)] {
                ctx.input.pointer = Some((600., 500.));
                ctx.input.scroll_x = x;
                ctx.input.scroll = y;
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut view);
                }
                if let Some(dir) = std::env::var_os("MATCH_STATS_QA") {
                    let mut bytes =
                        format!("P6\n{} {}\n255\n", width * scale, 760 * scale).into_bytes();
                    bytes.extend(
                        buf.snapshot()
                            .pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                    );
                    let position = if y > 0. {
                        "bottom"
                    } else if x > 0. {
                        "right"
                    } else {
                        "start"
                    };
                    std::fs::write(
                        std::path::Path::new(&dir)
                            .join(format!("review-{width}-{tab}-{position}.ppm")),
                        bytes,
                    )?;
                }
                for (_, node) in &ctx.accessibility().nodes {
                    for label in [node.label(), node.value()].into_iter().flatten() {
                        assert!(
                            !is_player_rating(label)
                                && !["MVP", "SVP", "综合 ", "简评", "评分", "评奖"]
                                    .iter()
                                    .any(|s| label.contains(s)),
                            "{label}"
                        );
                    }
                }
                let bounds = |label: &str| {
                    ctx.accessibility()
                        .nodes
                        .iter()
                        .find_map(|(_, n)| {
                            (n.label().or(n.value()) == Some(label)).then(|| n.bounds().unwrap())
                        })
                        .unwrap()
                };
                if y == 0. {
                    if tab == 0 {
                        bounds("三杀");
                        bounds("我");
                    }
                    let last = bounds(["装备", "减免含自盾", "自身减免", "#10"][tab]);
                    if x == 0. {
                        assert!(last.x1 > width as f64);
                    } else {
                        assert!(last.x0 >= 272. && last.x1 <= width as f64 && last.y1 <= 760.);
                        if tab == 3 {
                            let first = bounds("GloriousPlay");
                            let second = bounds("erLong#00123");
                            let score = bounds("KDA 10.00");
                            let value = bounds("10");
                            assert!(first.x0 >= 272. && second.x1 <= width as f64);
                            assert!(first.y1 <= second.y0 && second.y1 <= score.y0);
                            assert!((first.x0 - value.x0).abs() < 1.);
                            assert!(bounds("我").x0 >= last.x1 && bounds("我").x1 <= width as f64);
                        }
                    }
                    if x == 0. && tab != 3 {
                        let summary = bounds("60.00k");
                        assert!(summary.x0 >= 272. && summary.x1 <= width as f64);
                        assert!(bounds("伤转 125%").x1 < 272.);
                        if tab == 0 {
                            assert!(bounds("伤转 125.0%").x1 <= bounds("装备").x0);
                        }
                    }
                } else if tab == 2 {
                    let last = bounds("90010");
                    assert!(
                        last.x0 >= 272.
                            && last.x1 <= width as f64
                            && last.y0 > 0.
                            && last.y1 <= 760.
                    );
                }
            }
        }
    }
    view.0.selected = None;
    assert_eq!(view.0.team_order(&view.0.games[0]), [200, 100]);
    assert_eq!(view.0.focus(&view.0.games[0]), Some(9));
    let mut foreign = view.0.games[0].clone();
    foreign.platform_id = "OTHER".into();
    assert_eq!(view.0.team_order(&foreign), [100, 200]);
    view.0.sidebar_verified = false;
    assert_eq!(view.0.team_order(&view.0.games[0]), [100, 200]);
    view.0.sidebar_verified = true;
    for winner in [100, 200] {
        let m = &mut view.0.games[0];
        m.winning_team_id = winner;
        let mut data: serde_json::Value = serde_json::from_slice(&bytes)?;
        for (i, p) in m.participants.iter_mut().enumerate() {
            p.win = p.team_id == winner;
            data["participants"][i]["win"] = p.win.into();
        }
        view.0
            .db
            .upsert_match(m, Some(&serde_json::to_vec(&data)?))?;
        view.0.details.replace(None);
        for account in ["1", "10"] {
            view.0.account = account.into();
            for (id, first) in [("1", 100), ("10", 200), ("6", 200)] {
                view.0.inspect(0, id.into());
                let m = &view.0.games[0];
                assert_eq!(view.0.team_order(m)[0], first);
                assert_eq!(
                    view.0.mine(m, &m.participants[view.0.focus(m).unwrap()]),
                    id == account
                );
            }
        }
        for tab in [0, 1, 2, 3] {
            view.0.tab = tab;
            let dark = winner == 200;
            let w = if tab == 3 { 2300 } else { 1440 };
            let mut buf = cpui::Offscreen::new(w as f32, 1550., 1.)?;
            let mut ctx = cpui::Context::new(crate::palette(dark));
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut view);
            }
            let bounds = |label: &str| {
                ctx.accessibility()
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        (n.label().or(n.value()) == Some(label)).then(|| n.bounds().unwrap())
                    })
                    .unwrap_or_else(|| panic!("missing {label}"))
            };
            if tab == 3 {
                assert!(bounds("#6").x0 < bounds("#1").x0);
                assert!((bounds("GloriousPlay").x0 - bounds("10").x0).abs() < 1.);
            } else {
                assert!(bounds("红队").y0 < bounds("蓝队").y0);
            }
            if let Some(dir) = std::env::var_os("TEAM_QA") {
                let mut ppm = format!("P6\n{w} 1550\n255\n").into_bytes();
                ppm.extend(
                    buf.snapshot()
                        .pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                );
                let case = if dark {
                    "red-win-dark"
                } else {
                    "red-loss-light"
                };
                std::fs::write(
                    std::path::Path::new(&dir).join(format!("{case}-{tab}.ppm")),
                    ppm,
                )?;
            }
            if tab == 3 {
                let target = bounds("#1");
                ctx.input.pointer = Some((target.x0 as f32 + 5., target.y0 as f32 + 5.));
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = false;
                ctx.input.released = true;
                ctx.frame(&mut buf, &mut view);
                assert_eq!(view.0.selected.as_deref(), Some("1"));
            }
        }
    }
    assert!(interrupted(
        &serde_json::from_slice(br#"{"json":{"endOfGameResult":"ABORT_ANTICHEAT"}}"#).unwrap()
    ));
    assert!(!interrupted(
        &serde_json::from_slice(br#"{"endOfGameResult":"GameComplete"}"#).unwrap()
    ));
    let mut m = view.0.games[0].clone();
    let mut data = Details::new();
    data.entry(participant_key(&m.participants[0]))
        .or_default()
        .insert("gameEndedInEarlySurrender".into(), 1.);
    let data = std::cell::RefCell::new(data);
    assert_eq!(Records::new(data.borrow()).outcome(&m, 100), None);
    data.borrow_mut().clear();
    let records = Records::new(data.borrow());
    assert_eq!(records.outcome(&m, 100), Some(false));
    assert_eq!(records.outcome(&m, 200), Some(true));
    m.winning_team_id = 0;
    assert_eq!(records.outcome(&m, 100), None);
    m.winning_team_id = 100;
    m.participants[0].team_id = 300;
    assert_eq!(records.outcome(&m, 100), None);
    Ok(())
}

#[test]
fn local_player_search() -> Result<()> {
    struct Review(Dashboard);
    impl App for Review {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.review(ui)
        }
    }
    let mut app = Dashboard::demo_fixture()?;
    app.page = 2;
    let game = |region: &str, id: &str, tag: &str, game_id: i64| MatchRecord {
        platform_id: region.into(),
        game_id,
        game_creation: game_id,
        participants: vec![P {
            puuid: id.into(),
            riot_name: "旅人".into(),
            riot_tag: tag.into(),
            champion_id: 987654,
            team_id: 100,
            ..Default::default()
        }],
        ..Default::default()
    };
    app.games = vec![
        game("HN1", "private-a", "001A", 5),
        game("HN2", "private-a", "001A", 4),
        game("HN1", "private-b", "001A", 3),
        game("HN1", "private-c", "01A", 2),
        game("HN1", "private-a", "001A", 1),
        game("HN1", "private-d", "", 0),
    ];
    for (n, t, count) in [
        ("旅", "", 5),
        ("", "#001A", 3),
        ("＃001a", "", 3),
        ("旅人", "01a", 1),
        ("987654", "", 0),
        ("旅人##001A", "", 0),
        (" 旅人 ＃ 001a ", "", 3),
    ] {
        app.submit_lookup(n.into(), t.into());
        assert_eq!(app.players.lookup.rows.len(), count);
    }
    let mut view = Review(app);
    let mut buf = cpui::Offscreen::new(1080., 760., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut view);
    }
    if let Some(dir) = std::env::var_os("MATCH_STATS_QA") {
        let mut bytes = b"P6\n1080 760\n255\n".to_vec();
        bytes.extend(
            buf.snapshot()
                .pixels
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
        );
        std::fs::write(std::path::Path::new(&dir).join("player-search.ppm"), bytes)?;
    }
    for token in ["祖安", "重选玩家"] {
        let r = ctx
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, n)| {
                n.label()
                    .or(n.value())
                    .filter(|s| s.contains(token))
                    .and_then(|_| n.bounds())
            })
            .expect(token);
        ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
        ctx.frame(&mut buf, &mut view);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, &mut view);
        ctx.input.down = false;
        ctx.input.released = true;
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut view);
        }
        if token == "祖安" {
            assert_eq!(view.0.index, 1);
        }
    }
    assert!(view.0.selected.is_none() && view.0.profile.is_none());
    Ok(())
}

#[test]
fn identity_and_kda_cases() -> Result<()> {
    let mut app = Dashboard::demo_fixture()?;
    let mut m = MatchRecord {
        platform_id: "TEST".into(),
        participants: (0..4)
            .map(|i| P {
                puuid: i.to_string(),
                riot_name: "同名".into(),
                team_id: if i < 2 { 100 } else { 200 },
                win: i < 2,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let p = &m.participants;
    app.account = "0".into();
    assert!(!app.mine(&m, &p[0]));
    app.apply_events([
        BridgeEvent::Account("0".into()),
        BridgeEvent::Connected("TEST".into(), "同名".into()),
    ]);
    assert!(app.mine(&m, &p[0]) && !app.mine(&m, &p[1]));
    m.platform_id = "OTHER".into();
    assert!(!app.mine(&m, &p[0]));
    m.platform_id = "DEMO".into();
    app.apply_events([BridgeEvent::Connected("DEMO".into(), "同名".into())]);
    assert!(!app.mine(&m, &p[0]));
    m.platform_id = "TEST".into();
    app.apply_events([BridgeEvent::Account("1".into())]);
    assert!(!app.mine(&m, &p[1]));
    app.apply_events([BridgeEvent::Connected("TEST".into(), "同名".into())]);
    assert!(app.mine(&m, &p[1]) && !app.mine(&m, &p[0]));
    let data = std::cell::RefCell::new(Details::new());
    {
        let r = Records::new(data.borrow());
        assert_eq!(r.kda_label(&p[0]), "KDA 0.00");
    }
    data.borrow_mut().insert(
        participant_key(&p[0]),
        [("kda".into(), 0.004), ("win".into(), 1.)].into(),
    );
    data.borrow_mut()
        .insert(participant_key(&p[3]), Default::default());
    let r = Records::new(data.borrow());
    assert_eq!(r.kda_label(&p[0]), "KDA 0.00");
    assert_eq!(r.kda_label(&p[3]), "KDA —");
    Ok(())
}

#[test]
fn ui_preview() -> Result<()> {
    for (width, scale) in [(720, 1.), (960, 1.25), (1440, 1.)] {
        for dark in [false, true] {
            let mut app = Dashboard::demo_fixture()?;
            app.mode = if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            app.apply_events([
                BridgeEvent::Account("fixture".into()),
                BridgeEvent::Connected("GZ100".into(), "测试玩家#1234".into()),
            ]);
            let mut ctx = cpui::Context::new(palette(dark));
            ctx.set_themes(palette(false), palette(true));
            let mut buf = cpui::Offscreen::new(width as f32, 680., scale)?;
            for page in 0..3 {
                app.page = page;
                if page == 2 {
                    app.inspect(0, app.games[0].participants[0].puuid.clone());
                }
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut app);
                }
                let tree = ctx.accessibility();
                let labels = tree
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()))
                    .collect::<Vec<_>>();
                assert!(!labels.contains(&"已连接"));
                assert!(labels.contains(&"● 已连接"));
                if page == 0 {
                    assert!(labels.contains(&"暂无英雄数据"));
                } else if page == 1 {
                    assert!(labels.contains(&"等待对局开始"));
                    assert!(!labels.contains(&"查看上局"));
                    assert!(!labels.iter().any(|s| s.contains("2026-")));
                } else {
                    assert!(labels.iter().any(|s| s.contains("2026-")), "{labels:?}");
                }
                if let Some(dir) = std::env::var_os("UI_QA") {
                    std::fs::write(
                        std::path::PathBuf::from(dir).join(format!("{width}-{dark}-{page}.rgb")),
                        buf.snapshot()
                            .pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                            .collect::<Vec<_>>(),
                    )?;
                }
            }
            let shortcut = format!("自动化 {} 项", app.automation.enabled());
            let bounds = ctx
                .accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.label().or(n.value()) == Some(&shortcut))
                .and_then(|(_, n)| n.bounds())
                .unwrap();
            let settings = ctx
                .accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some("设置"))
                .and_then(|(_, n)| n.bounds())
                .unwrap();
            assert!(bounds.x0 == settings.x0 && bounds.x1 == settings.x1);
            assert!(settings.x1 < width as f64 && settings.y1 <= 680.);
            assert!(bounds.y0 >= 0. && bounds.y1 <= settings.y0);
            assert!(bounds.width() > 32. && bounds.height() >= 32.);
            ctx.input.pointer = Some((
                (bounds.x0 + bounds.x1) as f32 / 2.,
                (bounds.y0 + bounds.y1) as f32 / 2.,
            ));
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut app);
            ctx.input.down = false;
            ctx.input.released = true;
            ctx.frame(&mut buf, &mut app);
            assert_eq!(app.page, 4);
            assert_eq!(app.settings_nav.group, 0);
        }
    }
    Ok(())
}

#[test]
fn ui_time() {
    let seconds = 1_704_038_400;
    assert_eq!(
        archived_start(
            &serde_json::from_slice(br#"{"json":{"info":{"gameStartTimestamp":"1704038400"}}}"#)
                .unwrap()
        ),
        Some(seconds * 1000)
    );
    assert_eq!(
        archived_start(&serde_json::from_slice(br#"{"gameStartTimestamp":1}"#).unwrap()),
        None
    );
    for bad in [-1, 0, 1000, 1_704_038_400_000_000, i64::MAX] {
        assert!(start_label(bad, false).is_empty());
    }
    assert_eq!(
        start_label(seconds, false),
        start_label(seconds * 1000, false)
    );
    if std::env::var("TZ").as_deref() == Ok("Asia/Taipei") {
        assert_eq!(start_label(seconds - 1, true), "12/31 23:59");
        assert_eq!(start_label(seconds, false), "2024-01-01 00:00");
    }
}

#[test]
fn arena_names_and_counted_results() {
    for (queue_id, name) in [
        (1700, "斗魂竞技场"),
        (1710, "斗魂竞技场"),
        (1750, "斗魂竞技场 3x6"),
    ] {
        assert_eq!(
            match_mode(&MatchRecord {
                queue_id,
                ..Default::default()
            }),
            name
        );
    }
    use core_model::ParticipantResult::*;
    let mut data = Details::new();
    let rows = [Win, Remake, Loss, Abort].map(|result| {
        let p = P {
            game_id: result.code(),
            ..Default::default()
        };
        result.write_to(&mut data, &participant_key(&p));
        p
    });
    let cache = std::cell::RefCell::new(data);
    let stats = Records::new(cache.borrow());
    assert_eq!(stats.stats(&rows[..3].iter().collect::<Vec<_>>()).0, "50%");
    assert_eq!(stats.compact_result(&rows[1]), "重");
    assert_eq!(stats.compact_result(&rows[3]), "中止");
    assert_eq!(stats.win(&rows[3]), None);
}
