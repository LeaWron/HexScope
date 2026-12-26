use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use core_model::*;
use reqwest::blocking::Client;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};
use storage::{Result, Storage};
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
#[derive(Clone)]
pub struct LcuConfig {
    pub port: u16,
    pub password: String,
    pub platform_id: String,
}
fn config(port: &str, password: &str, platform: &str) -> Option<LcuConfig> {
    let port = port.parse().ok()?;
    (port != 0 && !password.is_empty()).then(|| LcuConfig {
        port,
        password: password.into(),
        platform_id: platform.to_ascii_uppercase(),
    })
}
pub fn parse_lockfile(content: &str) -> Option<LcuConfig> {
    let fields = content.trim().split(':').collect::<Vec<_>>();
    let ["LeagueClient", pid, port, password, "https"] = fields.as_slice() else {
        return None;
    };
    pid.parse::<u32>().ok()?;
    config(port, password, "")
}
fn extract_flag<'a>(
    args: &'a str,
    match_prefix: impl Fn(&str) -> Option<usize>,
    valid_char: impl Fn(u8) -> bool,
) -> Option<&'a str> {
    let bytes = args.as_bytes();
    for (i, _) in args.char_indices() {
        if i > 0 && !matches!(bytes[i - 1], b' ' | b'\t' | b'\r' | b'\n' | b'"') {
            continue;
        }
        let Some(prefix_len) = match_prefix(&args[i..]) else {
            continue;
        };
        let mut start = i + prefix_len;
        if bytes.get(start) == Some(&b'"') {
            start += 1;
        }
        let mut end = start;
        while end < bytes.len() && valid_char(bytes[end]) {
            end += 1;
        }
        if end > start
            && (end == bytes.len() || matches!(bytes[end], b' ' | b'\t' | b'\r' | b'\n' | b'"'))
        {
            return Some(&args[start..end]);
        }
    }
    None
}

fn match_rso_platform_prefix(s: &str) -> Option<usize> {
    const LEN: usize = 18; // "--rso_platform_id=" or "--rso-platform-id="
    let b = s.as_bytes();
    if b.len() < LEN {
        return None;
    }
    if b[..5].eq_ignore_ascii_case(b"--rso")
        && matches!(b[5], b'_' | b'-')
        && b[6..14].eq_ignore_ascii_case(b"platform")
        && matches!(b[14], b'_' | b'-')
        && b[15..18].eq_ignore_ascii_case(b"id=")
    {
        Some(LEN)
    } else {
        None
    }
}

pub(crate) fn parse_client_args_with_pid(args: &str) -> Option<(Option<u32>, LcuConfig)> {
    let port = extract_flag(
        args,
        |s| s.starts_with("--app-port=").then_some("--app-port=".len()),
        |b| b.is_ascii_digit(),
    )?;
    let token = extract_flag(
        args,
        |s| {
            s.starts_with("--remoting-auth-token=")
                .then_some("--remoting-auth-token=".len())
        },
        |b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'='),
    )?;
    let platform = extract_flag(args, match_rso_platform_prefix, |b| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
    })
    .unwrap_or_default();
    let pid = extract_flag(
        args,
        |s| s.starts_with("--app-pid=").then_some("--app-pid=".len()),
        |b| b.is_ascii_digit(),
    )
    .and_then(|s| s.parse::<u32>().ok());
    Some((pid, config(port, token, platform)?))
}

pub fn parse_client_args(args: &str) -> Option<LcuConfig> {
    parse_client_args_with_pid(args).map(|(_, c)| c)
}
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    {
        discovery::is_elevated()
    }
    #[cfg(not(windows))]
    {
        false
    }
}
#[cfg(windows)]
pub fn relaunch_as_administrator() -> std::io::Result<()> {
    discovery::relaunch_as_administrator()
}
mod discovery;
use discovery::{Control, SharedControl, Stage};
pub fn discover_local_client(custom_lockfile: Option<&Path>) -> Option<LcuConfig> {
    discovery::candidates(None, custom_lockfile)
        .0
        .into_iter()
        .next()
}
#[cfg(windows)]
fn cim_command() -> std::process::Command {
    detection_command(
        "(Get-CimInstance Win32_Process -Filter \"Name='LeagueClientUx.exe' AND SessionId=$([System.Diagnostics.Process]::GetCurrentProcess().SessionId)\").CommandLine",
    )
}

#[cfg(windows)]
fn detection_command(script: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let mut command = std::process::Command::new("powershell.exe");
    command
        .creation_flags(0x08000000)
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!(
            "try {{ $ErrorActionPreference = 'Stop'; {script} }} catch {{ exit 1 }}"
        ));
    command
}

#[cfg(windows)]
#[test]
fn detection_command_exit_status() {
    for (script, code, expected) in [
        ("Write-Output 'TEST_OK'", 0, "TEST_OK"),
        ("$null", 0, ""),
        ("Write-Error 'TEST_ERROR'; Write-Output 'TEST_OK'", 1, ""),
    ] {
        let output = detection_command(script)
            .stderr(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code));
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), expected);
    }
}

pub struct LcuClient {
    http: Client,
    c: LcuConfig,
    active: Arc<std::sync::atomic::AtomicBool>,
}
pub struct ChampSelectSession {
    pub puuids: Vec<String>,
    pub bench: Vec<i64>,
}
fn string(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}
fn replay_path(id: i64, watch: bool) -> String {
    format!(
        "/lol-replays/v1/rofls/{id}/{}",
        if watch { "watch" } else { "download" }
    )
}
#[test]
fn replay_routes() {
    assert_eq!(replay_path(42, false), "/lol-replays/v1/rofls/42/download");
    assert_eq!(replay_path(42, true), "/lol-replays/v1/rofls/42/watch");
}
fn connection_platform(raw: &str, get: impl FnMut(&str) -> Option<Value>) -> String {
    let id = raw.trim().to_ascii_uppercase();
    if id == "TENCENT" {
        return player_search::cn_region(&resolve_platform(get)).unwrap_or(id);
    }
    let resolved = if id.is_empty() {
        resolve_platform(get)
    } else {
        id
    };
    player_search::cn_region(&resolved).unwrap_or(resolved)
}

#[test]
fn concrete_connection_route() {
    for alias in ["cn-gz100", "CN_GZ100", "Tencent-GZ100", "tencent_gz100"] {
        assert_eq!(connection_platform(alias, |_| panic!()), "GZ100");
        assert_eq!(sgp_base_url(alias), sgp_base_url("GZ100"));
        assert_eq!(
            connection_platform("TENCENT", |path| path
                .contains("LoginDataPacket")
                .then(|| serde_json::json!(alias))),
            "GZ100"
        );
    }
    for unknown in [
        "TENCENT",
        "CN_CN-GZ100",
        "FAKE_GZ100",
        "UNKNOWN",
        "NA1",
        "PBE",
    ] {
        assert_eq!(
            connection_platform("tencent", |_| Some(serde_json::json!({"region":unknown}))),
            "TENCENT"
        );
    }
    assert_eq!(
        connection_platform("TENCENT", |path| path.ends_with("/session").then(
            || serde_json::json!({"platformId":"GZ100","currentPlatformId":"HN1"})
        )),
        "TENCENT"
    );
    assert_eq!(connection_platform("na1", |_| panic!()), "NA1");
}

fn resolve_platform(mut get: impl FnMut(&str) -> Option<Value>) -> String {
    let normalize = |v: &Value| v.as_str().unwrap_or_default().trim().to_ascii_uppercase();
    let region = normalize(&get("/riotclient/region-locale").unwrap_or_default()["region"]);
    if !region.is_empty() && region != "TENCENT" {
        return region;
    }
    let id = normalize(
        &get("/lol-platform-config/v1/namespaces/LoginDataPacket/platformId").unwrap_or_default(),
    );
    if !id.is_empty() && id != "TENCENT" {
        return id;
    }
    let session = get("/lol-login/v1/session").unwrap_or_default();
    let id = normalize(&session["platformId"]);
    if id.is_empty()
        || !["currentPlatformId", "rsoPlatformId"].iter().all(|field| {
            session.get(*field).is_none_or(|v| {
                v.as_str()
                    .is_some_and(|other| player_search::same_platform(other, &id))
            })
        })
    {
        region
    } else {
        id
    }
}

#[test]
fn platform_fallback_order() {
    use serde_json::json;
    for (region, config, session, expected, count) in [
        ("lab", None, None, "LAB", 1),
        ("Tencent", Some(json!("hn1")), None, "HN1", 2),
        ("", None, Some(json!({"platformId":"tj100"})), "TJ100", 3),
        ("TENCENT", Some(Value::Null), None, "TENCENT", 3),
    ] {
        let mut replies = [
            ("/riotclient/region-locale", Some(json!({"region":region}))),
            (
                "/lol-platform-config/v1/namespaces/LoginDataPacket/platformId",
                config,
            ),
            ("/lol-login/v1/session", session),
        ]
        .into_iter();
        assert_eq!(
            resolve_platform(|path| {
                let (route, reply) = replies.next().unwrap();
                assert_eq!(path, route);
                reply
            }),
            expected
        );
        assert_eq!(replies.len(), 3 - count);
    }
}

impl LcuClient {
    pub fn new(c: LcuConfig) -> Result<Self> {
        Ok(Self {
            http: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .danger_accept_invalid_certs(true)
                .timeout(Duration::from_secs(5))
                .build()?,
            c,
            active: Arc::new(true.into()),
        })
    }
    fn ensure_active(&self) -> Result<()> {
        if !self.active.load(Ordering::Acquire) {
            return Err("连接已切换".into());
        }
        Ok(())
    }
    fn request(&self, path: &str, post: bool) -> Result<reqwest::blocking::Response> {
        Ok(self.raw_request(path, post)?.error_for_status()?)
    }
    fn raw_request(&self, path: &str, post: bool) -> Result<reqwest::blocking::Response> {
        self.ensure_active()?;
        #[cfg(not(all(test, not(windows))))]
        let url = format!("https://127.0.0.1:{}{path}", self.c.port);
        #[cfg(all(test, not(windows)))]
        let url = worker_tests::endpoint(self.c.port, post, path);
        Ok((if post {
            self.http.post(url)
        } else {
            self.http.get(url)
        })
        .basic_auth("riot", Some(&self.c.password))
        .send()?)
    }
    pub fn current_summoner(&self) -> Result<Value> {
        Ok(self
            .request("/lol-summoner/v1/current-summoner", false)?
            .json()?)
    }
    pub fn league_session_token(&self) -> Result<String> {
        Ok(self
            .request("/lol-league-session/v1/league-session-token", false)?
            .json()?)
    }
    pub fn gameflow_phase(&self) -> Result<String> {
        Ok(self
            .request("/lol-gameflow/v1/gameflow-phase", false)?
            .json()?)
    }
    pub fn champ_select_session(&self) -> Result<ChampSelectSession> {
        let v: Value = self
            .request("/lol-champ-select/v1/session", false)?
            .json()?;
        Ok(ChampSelectSession {
            puuids: roster::parse(&self.c.platform_id, &v, true)
                .participants
                .into_iter()
                .take(v["myTeam"].as_array().map_or(0, Vec::len))
                .map(|p| p.puuid)
                .filter(|id| !id.is_empty())
                .collect(),
            bench: v["benchChampions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["championId"].as_i64())
                .collect(),
        })
    }
    pub fn accept_ready_check(&self) -> Result<()> {
        self.request("/lol-matchmaking/v1/ready-check/accept", true)?;
        Ok(())
    }
    pub fn play_again(&self) -> Result<()> {
        self.request("/lol-lobby/v2/play-again", true)?;
        Ok(())
    }
    pub fn swap_bench_champion(&self, id: i64) -> Result<()> {
        self.request(
            &format!("/lol-champ-select/v1/session/bench/swap/{id}"),
            true,
        )?;
        Ok(())
    }
}
pub fn decode_jwt_exp_ms(jwt: &str) -> Option<i64> {
    let mut parts = jwt.split('.');
    let [Some(_), Some(payload), Some(_), None] =
        [parts.next(), parts.next(), parts.next(), parts.next()]
    else {
        return None;
    };
    serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?)
        .ok()?["exp"]
        .as_i64()?
        .checked_mul(1000)
}
pub fn sgp_base_url(platform_id: &str) -> Option<String> {
    let id = player_search::cn_region(platform_id)
        .as_deref()
        .unwrap_or(platform_id)
        .to_ascii_lowercase();
    let suffix = match id.as_str() {
        "hn1" | "hn2" | "hn10" | "bgp2" => "-k8s",
        "tj100" | "tj101" | "nj100" | "gz100" | "cq100" | "pbe" => "",
        _ => return None,
    };
    Some(format!("https://{id}{suffix}-sgp.lol.qq.com:21019"))
}
fn num(v: &Value, k: &str) -> i64 {
    v[k].as_i64().unwrap_or_default()
}
pub fn parse_sgp_match_json(platform_id: &str, raw: &[u8]) -> Result<MatchRecord> {
    let root: Value = serde_json::from_slice(raw)?;
    let v = root
        .get("json")
        .or_else(|| root.get("info"))
        .unwrap_or(&root);
    let game_id = v["gameId"]
        .as_i64()
        .filter(|i| *i > 0)
        .ok_or("missing gameId")?;
    let mut participants = vec![];
    for p in v["participants"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("missing participants")?
    {
        let (name, tag) = if roster::name_visible(p)
            && p["unnamed"] != true
            && roster::consistent_ids(p, p["puuid"].as_str().unwrap_or_default())
            && profile_source::local_region(p, platform_id)
        {
            public_name(p, false)
        } else {
            ("", "")
        };
        participants.push(ParticipantRecord {
            game_id,
            platform_id: platform_id.into(),
            puuid: p["puuid"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("missing puuid")?
                .into(),
            riot_name: name.into(),
            riot_tag: tag.into(),
            win: p["win"].as_bool().unwrap_or_default(),
            premade_group_id: p["premadeGroupId"].as_str().map(str::to_owned),
            items: (0..7).map(|i| num(p, &format!("item{i}"))).collect(),
            augments: (1..=6)
                .map(|i| num(p, &format!("playerAugment{i}")))
                .collect(),
            spells: (1..=2)
                .map(|i| {
                    p[format!("spell{i}Id")]
                        .as_i64()
                        .unwrap_or_else(|| num(p, &format!("summoner{i}Id")))
                })
                .collect(),
            team_id: num(p, "teamId"),
            champion_id: num(p, "championId"),
            champion_level: num(p, "champLevel"),
            kills: num(p, "kills"),
            deaths: num(p, "deaths"),
            assists: num(p, "assists"),
            solo_kills: p["challenges"]["soloKills"]
                .as_i64()
                .unwrap_or_else(|| num(p, "soloKills")),
            double_kills: num(p, "doubleKills"),
            triple_kills: num(p, "tripleKills"),
            quadra_kills: num(p, "quadraKills"),
            penta_kills: num(p, "pentaKills"),
            largest_critical_strike: num(p, "largestCriticalStrike"),
            snowballs_hit: p["challenges"]["snowballsHit"]
                .as_i64()
                .unwrap_or_else(|| num(p, "snowballsHit")),
            turret_kills: num(p, "turretKills"),
            kills_near_enemy_turret: p["challenges"]["killsNearEnemyTurret"]
                .as_i64()
                .unwrap_or_else(|| num(p, "killsNearEnemyTurret")),
            kills_under_own_turret: p["challenges"]["killsUnderOwnTurret"]
                .as_i64()
                .unwrap_or_else(|| num(p, "killsUnderOwnTurret")),
            spell1_casts: num(p, "spell1Casts"),
            spell2_casts: num(p, "spell2Casts"),
            spell3_casts: num(p, "spell3Casts"),
            spell4_casts: num(p, "spell4Casts"),
            effective_heal_and_shielding: p["challenges"]["effectiveHealAndShielding"]
                .as_f64()
                .unwrap_or_default(),
            largest_multi_kill: num(p, "largestMultiKill"),
            largest_killing_spree: num(p, "largestKillingSpree"),
            gold_earned: num(p, "goldEarned"),
            total_time_spent_dead: num(p, "totalTimeSpentDead"),
            time_ccing_others: num(p, "timeCCingOthers"),
            damage_dealt_to_turrets: num(p, "damageDealtToTurrets"),
            total_damage_dealt_to_champions: num(p, "totalDamageDealtToChampions"),
            physical_damage_dealt_to_champions: num(p, "physicalDamageDealtToChampions"),
            magic_damage_dealt_to_champions: num(p, "magicDamageDealtToChampions"),
            true_damage_dealt_to_champions: num(p, "trueDamageDealtToChampions"),
            total_damage_taken: num(p, "totalDamageTaken"),
            physical_damage_taken: num(p, "physicalDamageTaken"),
            magic_damage_taken: num(p, "magicDamageTaken"),
            true_damage_taken: num(p, "trueDamageTaken"),
            damage_self_mitigated: num(p, "damageSelfMitigated"),
            total_heal: num(p, "totalHeal"),
            total_heals_on_teammates: num(p, "totalHealsOnTeammates"),
            total_damage_shielded_on_teammates: num(p, "totalDamageShieldedOnTeammates"),
            total_units_healed: num(p, "totalUnitsHealed"),
        });
    }
    Ok(MatchRecord {
        game_id,
        platform_id: platform_id.into(),
        queue_id: num(v, "queueId"),
        game_creation: num(v, "gameCreation"),
        // SQLite stores whole seconds. Details use the original JSON for rates.
        game_duration: v["gameDuration"]
            .as_f64()
            .filter(|n| *n > 0.)
            .unwrap_or_default() as i64,
        game_version: string(&v["gameVersion"]),
        winning_team_id: participants.iter().find(|p| p.win).map_or(0, |p| p.team_id),
        source: "sgp".into(),
        archived_at: now(),
        participants,
    })
}
#[cfg(test)]
thread_local! {static SUMMARY_PORT: std::cell::Cell<u16> = const {std::cell::Cell::new(0)};}
pub struct SgpClient {
    session: SessionCache,
    http: Client,
}
impl SgpClient {
    pub fn new(session: SessionCache) -> Result<Self> {
        Ok(Self {
            session,
            http: Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }
    pub fn fetch_match_history(
        &self,
        puuid: &str,
        count: usize,
    ) -> Result<Vec<Box<serde_json::value::RawValue>>> {
        self.fetch_range(puuid, 0, count).map(|page| page.0)
    }
    fn fetch_range(
        &self,
        puuid: &str,
        start: usize,
        count: usize,
    ) -> Result<(Vec<Box<serde_json::value::RawValue>>, bool)> {
        let s = &self.session;
        if now() >= s.expires_at
            || puuid.is_empty()
            || !puuid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("invalid session or puuid".into());
        }
        #[cfg(not(test))]
        let base = sgp_base_url(&s.platform_id).ok_or("unsupported platform")?;
        #[cfg(test)]
        let base = {
            let port = SUMMARY_PORT.get();
            if port == 0 {
                return Err("no loopback summary server".into());
            }
            format!("http://127.0.0.1:{port}")
        };
        #[derive(serde::Deserialize)]
        struct History {
            #[serde(flatten)]
            meta: PageMeta,
            games: Vec<Box<serde_json::value::RawValue>>,
        }
        let url = format!("{base}/match-history-query/v1/products/lol/player/{puuid}/SUMMARY");
        let response = self
            .http
            .get(url)
            .query(&older::params(start, count))
            .bearer_auth(&s.sgp_token)
            .send()?;
        if response.status().as_u16() == 429 {
            return Err(history::RetryAt(history::retry_at(&response)).into());
        }
        let history = response.error_for_status()?.json::<History>()?;
        let end = history.meta.ended(start, history.games.len());
        Ok((history.games, end))
    }
}
mod timeline;
pub use timeline::{TimelineError, TimelineQuery};
mod automation;
mod game_names;
mod game_roster;
mod history;
pub mod older;
pub mod player_search;
mod privacy;
mod profile_source;
mod ranks;
pub use game_names::InGamePlayer;
mod roster;
pub use ranks::SoloRank;
pub use roster::{LiveSeat, SeatIdentity, SideCount, public_identity, roster_counts};
#[derive(Default)]
pub struct LiveSnapshot {
    /// Independent game-client list. No positional relationship to seats.
    pub game_players: Vec<InGamePlayer>,
    /// Same order as MatchRecord.participants. Returned only for the current frame.
    pub seats: Vec<LiveSeat>,
    pub solo_ranks: std::collections::HashMap<String, SoloRank>,
    pub games: std::sync::Arc<Vec<std::sync::Arc<(MatchRecord, Details)>>>,
    pub locked: bool,
    pub disabled: bool,
}
fn change_account(
    account: &mut String,
    id: &str,
    bench: &mut Vec<i64>,
    swap: &mut Option<i64>,
) -> bool {
    if account == id {
        return false;
    }
    // The UI clears its bench on Account, so resend even identical candidates.
    bench.clear();
    *swap = None;
    id.clone_into(account);
    true
}

#[test]
fn account_change_discards_swap_and_resends_bench() {
    let mut account = String::from("first");
    let mut bench = vec![7];
    let mut swap = Some(7);
    assert!(!change_account(
        &mut account,
        "first",
        &mut bench,
        &mut swap
    ));
    assert_eq!((&bench, swap), (&vec![7], Some(7)));
    assert!(change_account(
        &mut account,
        "second",
        &mut bench,
        &mut swap
    ));
    assert_eq!(account, "second");
    assert!(bench.is_empty() && swap.is_none());
}

fn scope(account: &str, m: &MatchRecord) -> (String, String, i64, Vec<String>) {
    let mut ids: Vec<_> = m
        .participants
        .iter()
        .filter(|p| public_identity(&p.puuid, &p.riot_name))
        .map(|p| p.puuid.clone())
        .collect();
    ids.sort_unstable();
    (account.into(), m.platform_id.clone(), m.game_id, ids)
}
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PageMeta {
    has_more: Option<bool>,
    #[serde(alias = "total", alias = "totalGames")]
    total_count: Option<usize>,
}
impl PageMeta {
    fn ended(&self, start: usize, count: usize) -> bool {
        count == 0
            || self.has_more == Some(false)
            || self
                .total_count
                .is_some_and(|n| start.saturating_add(count) >= n)
    }
}
fn live_jobs(
    shared: &history::Shared,
    cfg: &AutomationConfig,
    session: &SessionCache,
    live: &MatchRecord,
    active: &Arc<std::sync::atomic::AtomicBool>,
    generation: u64,
    connection: u64,
) -> Vec<history::Job> {
    if !cfg.history || !active.load(Ordering::Acquire) {
        return Vec::new();
    }
    let st = shared.lock().unwrap();
    if st.cooling_down()
        || st.generation != generation
        || st.connection != connection
        || st.scope.as_ref() != Some(&scope(&session.puuid, live))
        || live.platform_id != session.platform_id
        || !st
            .owner
            .as_ref()
            .is_some_and(|(o, r)| o == &session.puuid && r == &session.platform_id)
    {
        return Vec::new();
    }
    live.participants
        .iter()
        .filter_map(|p| {
            let uid = &p.puuid;
            let own = uid == &session.puuid;
            if !public_identity(uid, &p.riot_name)
                || st.denied.contains(uid)
                || (!p.platform_id.is_empty() && p.platform_id != live.platform_id)
                || live.participants.iter().filter(|q| &q.puuid == uid).count() != 1
                || !st
                    .privacy
                    .live_current(&live.platform_id, uid, &p.riot_name)
            {
                return None;
            }
            Some(history::Job {
                lease: if own {
                    None
                } else {
                    Some(st.privacy.history_lease(uid)?)
                },
                active: active.clone(),
                session: session.clone(),
                player: uid.clone(),
                count: cfg.count.clamp(1, if own { 30 } else { 20 }),
                connection,
                live: Some(generation),
                persist: cfg.archive && own,
            })
        })
        .collect()
}

pub use automation::AutomationConfig;
pub mod replay;
pub enum Command {
    Replay(replay::Request, mpsc::Sender<replay::State>),
    Configure(AutomationConfig),
    Swap(i64),
}
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
#[derive(Clone)]
pub struct CommandSender {
    pages: Option<Arc<mpsc::SyncSender<older::Work>>>,
    ranks: ranks::Shared,
    tx: mpsc::Sender<(u64, Command)>,
    published: Arc<AtomicU64>,
}
impl CommandSender {
    fn channel() -> (Self, mpsc::Receiver<(u64, Command)>) {
        let (tx, rx) = mpsc::channel();
        (
            Self {
                tx,
                pages: None,
                published: Default::default(),
                ranks: Default::default(),
            },
            rx,
        )
    }
    pub fn send(&self, cmd: Command) -> std::result::Result<(), mpsc::SendError<Command>> {
        self.tx
            .send((self.published.load(Ordering::Acquire), cmd))
            .map_err(|e| mpsc::SendError(e.0.1))
    }
}
// Publish only complete observations. A queued action cannot survive an observed
// transition away and back, even when all visible identifiers match again.
#[derive(Default)]
struct CommandContext {
    epoch: u64,
    previous: Option<(String, String, String, Option<automation::Selection>, bool)>,
}
impl CommandContext {
    fn observe(
        &mut self,
        online: bool,
        account: &str,
        region: &str,
        phase: &str,
        flow: &automation::Flow,
    ) -> u64 {
        let next = online.then(|| {
            (
                account.into(),
                region.into(),
                phase.into(),
                flow.selection.clone(),
                flow.blocked,
            )
        });
        if self.previous != next {
            self.previous = next;
            self.epoch += 1;
        }
        self.epoch
    }
}
fn current_command(stamp: u64, epoch: u64, cmd: Command) -> Option<Command> {
    if stamp == epoch || matches!(cmd, Command::Configure(_)) {
        return Some(cmd);
    }
    if let Command::Replay(_, reply) = cmd {
        let _ = reply.send(replay::State::Offline);
    }
    None
}
#[cfg(all(test, not(windows)))]
mod worker_tests;
pub struct BridgeWorker {
    control: SharedControl,
    state: history::Shared,
    pub commands: CommandSender,
    events: mpsc::Receiver<(Arc<std::sync::atomic::AtomicBool>, BridgeEvent)>,
}
impl BridgeWorker {
    // Only a settings replacement invalidates this token. Ordinary disconnects
    // must leave queued identity changes intact, even across reconnects.
    pub fn pending_events(&self) -> impl Iterator<Item = BridgeEvent> + '_ {
        self.events.try_iter().filter_map(|(active, event)| {
            (matches!(event, BridgeEvent::Archived(_)) || active.load(Ordering::Acquire))
                .then_some(event)
        })
    }
    pub fn pending_connection_hint(&self) -> (&'static str, &'static str) {
        match self.control.lock().unwrap().stage {
            Stage::Ready => ("正在同步大厅信息", "已取得身份信息，正在同步大厅状态。"),
            stage => stage.hint(),
        }
    }

    pub fn temporary_matches(&self) -> Vec<MatchRecord> {
        let mut state = self.state.lock().unwrap();
        state.prune_games();
        let games = state.games.clone();
        drop(state);
        games.iter().map(|g| g.0.clone()).collect()
    }
    pub fn live_snapshot(
        &self,
        account: &str,
        m: &MatchRecord,
        frame: u64,
    ) -> Option<LiveSnapshot> {
        let mut state = self.state.lock().unwrap();
        state.prune_games();
        let (current, record, seats) = state.roster_view.as_ref()?;
        if *current != frame
            || record != m
            || !state
                .owner
                .as_ref()
                .is_some_and(|(id, region)| id == account && region == &m.platform_id)
            || state.scope.as_ref() != Some(&scope(account, m))
        {
            return None;
        }
        Some(LiveSnapshot {
            game_players: game_roster::snapshot(&state),
            seats: seats.clone(),
            games: state.games.clone(),
            solo_ranks: self.commands.ranks.lock().unwrap().snapshot(&state, m),
            locked: state.locked,
            disabled: state.disabled,
        })
    }
    pub fn automation_warning(&self) -> Option<&'static str> {
        self.state
            .lock()
            .unwrap()
            .error
            .filter(|(_, t)| now() - t < 30000)
            .map(|x| x.0)
    }

    pub fn start(path: PathBuf) -> Result<Self> {
        Self::start_with_client_dir(path, None)
    }
    pub fn set_client_dir(&self, dir: Option<PathBuf>) {
        self.control.lock().unwrap().replace(dir);
        let mut state = self.state.lock().unwrap();
        state.owner = None;
        state.reset();
        state.error = None;
    }
    pub fn connection_hint(&self) -> (&'static str, &'static str) {
        self.control.lock().unwrap().stage.hint()
    }
    pub fn needs_elevation_hint(&self) -> bool {
        #[cfg(windows)]
        {
            matches!(
                self.control.lock().unwrap().stage,
                Stage::Access
                    | Stage::EmptyDenied
                    | Stage::NoRecords
                    | Stage::EmptyNoRecords
                    | Stage::Timeout
                    | Stage::EmptyTimeout
            )
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    pub fn start_with_client_dir(path: PathBuf, dir: Option<PathBuf>) -> Result<Self> {
        Self::start_inner(
            path,
            dir,
            #[cfg(all(test, not(windows)))]
            None,
        )
    }

    fn start_inner(
        path: PathBuf,
        dir: Option<PathBuf>,
        #[cfg(all(test, not(windows)))] test: Option<(
            worker_tests::Driver,
            &mut Vec<thread::JoinHandle<()>>,
        )>,
    ) -> Result<Self> {
        #[cfg(all(test, not(windows)))]
        let (driver, handles) = test.unzip();
        let control = SharedControl::new(std::sync::Mutex::new(Control::new(dir)));
        let settings = control.clone();
        let db = Storage::open(&path)?;
        let mut cfg = AutomationConfig::load(&db)?;
        let mut archive = Storage::open(&path)?;
        let (mut commands, rx) = CommandSender::channel();
        let published = commands.published.clone();
        let mut ranks = ranks::Loader::new(commands.ranks.clone());
        let (tx, events) = mpsc::channel();
        let (jobs, queue) = mpsc::sync_channel::<older::Work>(32);
        let state = history::Shared::default();
        state.lock().unwrap().recent = Some(older::Recent::new(&path));
        let cache = state.clone();
        let updates = tx.clone();
        let (failed, retries) = mpsc::channel();
        #[cfg(all(test, not(windows)))]
        let simulated = driver.is_some();
        let _archive_thread = thread::spawn(move || {
            let (records, archived) = mpsc::channel();
            for work in queue {
                let job = match work {
                    older::Work::Auto(job) => job,
                    older::Work::Lookup(request) => {
                        request.run(&archive);
                        continue;
                    }
                    older::Work::Timeline(request) => {
                        request.run(&archive);
                        continue;
                    }
                    older::Work::Page(page) => {
                        page.run(&mut archive, &cache);
                        continue;
                    }
                };
                #[cfg(all(test, not(windows)))]
                assert!(!simulated, "archive disabled in unit tests");
                let result = job.run(&mut archive, &cache, &records);
                for event in archived.try_iter() {
                    let _ = updates.send((job.active.clone(), event));
                }
                if let Err(msg) = result
                    && job.active.load(Ordering::Acquire)
                {
                    cache.lock().unwrap().warn(msg);
                    if let Some(g) = job.live
                        && !cache.lock().unwrap().denied.contains(&job.player)
                    {
                        let _ = failed.send((g, (job.player, job.lease)));
                    }
                }
            }
        });
        commands.pages = Some(Arc::new(jobs.clone()));
        privacy::start(&state);
        let shared = state.clone();
        let _worker_thread = thread::spawn(move || {
            #[cfg(all(test, not(windows)))]
            if let Some(d) = &driver {
                d.install(&cfg);
            }
            let mut retry_at = std::collections::HashMap::new();
            let mut flow = automation::Flow::default();
            let mut seen = std::collections::HashSet::new();
            let mut client: Option<LcuClient> = None;
            let mut launch_platform = String::new();
            let mut active = settings.lock().unwrap().active.clone();
            let mut last = String::new();
            let mut acted = false;
            let mut account = String::new();
            let mut refresh = 0;
            let mut sync = 0;
            let mut bench = vec![];
            let mut swap = None;
            let mut context = CommandContext::default();
            let mut platform = String::new();
            let mut replay_job = None;
            let mut reconnect = Reconnect::default();
            loop {
                for (g, uid) in retries.try_iter() {
                    if shared.lock().unwrap().generation == g && !retry_at.contains_key(&uid) {
                        seen.remove(&uid);
                        retry_at.insert(uid, now() + 15000);
                    }
                }
                let emit_for = |token: &Arc<std::sync::atomic::AtomicBool>, event| {
                    let _ = tx.send((token.clone(), event));
                };
                let dir = {
                    let current = settings.lock().unwrap();
                    if !active.load(Ordering::Acquire) {
                        discovery::reset_pending();
                        active = current.active.clone();
                        reconnect = Reconnect::default();
                        client = None;
                        account.clear();
                        platform.clear();
                        last.clear();
                        refresh = 0;
                        sync = 0;
                        swap = None;
                        flow = Default::default();
                        seen.clear();
                        retry_at.clear();
                        context.epoch += 1;
                        shared.lock().unwrap().reset();
                        emit_for(&active, BridgeEvent::Mode(AppMode::Offline));
                        emit_for(&active, BridgeEvent::Live(Default::default()));
                        if !bench.is_empty() {
                            bench.clear();
                            emit_for(&active, BridgeEvent::Bench(vec![]));
                        }
                    }
                    current.dir.clone()
                };
                let emit = |event| emit_for(&active, event);
                let was_ready = client.is_some();
                let (pool, initial) = if let Some(c) = client.take() {
                    (vec![c], Stage::Connection)
                } else {
                    let (configs, stage) = discovery::candidates(dir.as_deref(), None);
                    let (pool, stage) = discovery::initialize(configs, stage, LcuClient::new);
                    #[cfg(windows)]
                    let (pool, stage) = if pool.is_empty()
                        && let Some(c) = discovery::take_retry()
                    {
                        (vec![c], Stage::Connection)
                    } else {
                        (pool, stage)
                    };
                    (pool, stage)
                };
                let (ready, stage, _incomplete) = discovery::probe(pool, initial, |c| {
                    c.active = active.clone();
                    let phase = c
                        .gameflow_phase()
                        .map_err(|e| discovery::failure(e, Stage::Phase))?;
                    if phase.trim().is_empty() {
                        return Ok((phase, Value::Null));
                    }
                    let me = c
                        .current_summoner()
                        .map_err(|e| discovery::failure(e, Stage::Identity))?;
                    Ok((phase, me))
                });
                let incomplete = _incomplete.is_some();
                #[cfg(windows)]
                let pending = _incomplete.filter(|_| !was_ready);
                #[cfg(not(windows))]
                drop(_incomplete);
                {
                    let mut current = settings.lock().unwrap();
                    if !active.load(Ordering::Acquire) {
                        continue;
                    }
                    #[cfg(windows)]
                    if !was_ready
                        && matches!(initial, Stage::Connection | Stage::Initialization)
                        && ready.is_none()
                    {
                        discovery::record_probe(stage, pending);
                    }
                    current.stage = stage;
                }
                let mut next = vec![];
                let mut online = false;
                if let Some((connected, phase, me)) = ready {
                    discovery::clear_ready();
                    client = Some(connected);
                    let c = client.as_mut().unwrap();
                    let id = string(&me["puuid"]);
                    online = true;
                    // Revoke old work before platform discovery can block on LCU.
                    let changed = change_account(&mut account, &id, &mut bench, &mut swap);
                    if changed {
                        let mut old = shared.lock().unwrap();
                        old.owner = None;
                        old.reset();
                    }
                    // A resolved login region is valid for this poll, not a launch hint.
                    if !was_ready {
                        launch_platform.clone_from(&c.c.platform_id);
                    }
                    let region = connection_platform(&launch_platform, |path| {
                        c.request(path, false).ok()?.json().ok()
                    });
                    if !active.load(Ordering::Acquire) {
                        continue;
                    }
                    #[cfg(windows)]
                    if !was_ready {
                        discovery::remember_connected(&c.c);
                    }
                    c.c.platform_id = region.clone();
                    if changed || platform != region || !was_ready {
                        if !changed && platform != region {
                            let mut old = shared.lock().unwrap();
                            old.owner = None;
                            old.reset();
                        }
                        platform = region.clone();
                        refresh = 0;
                        sync = 0;
                        last.clear();
                        flow = Default::default();
                        swap = None;
                        bench.clear();
                        emit(BridgeEvent::Account(id.clone()));
                    }
                    let (name, tag) = public_name(&me, true);
                    let display = if name.is_empty() {
                        "未知".to_owned()
                    } else {
                        riot_id(name, tag)
                    };
                    emit(BridgeEvent::Connected(region.clone(), display));
                    if phase != last {
                        swap = None;
                        acted = false;
                        if phase == "EndOfGame" {
                            sync = 0;
                            refresh = 0;
                        }
                        flow.enter(&phase, now());
                        {
                            let mut state = shared.lock().unwrap();
                            state.reset();
                            state.owner = Some((id.clone(), region.clone()));
                        }
                        retry_at.clear();
                        seen.clear();
                        emit(BridgeEvent::Live(Default::default()));
                        last = phase.clone();
                    }

                    shared.lock().unwrap().privacy.bind(c);
                    if flow
                        .tick(
                            &*c,
                            now(),
                            &cfg,
                            &phase,
                            &id,
                            &db,
                            swap.take(),
                            &mut next,
                            &mut acted,
                        )
                        .is_err()
                    {
                        shared
                            .lock()
                            .unwrap()
                            .warn("自动化请求失败或推荐数据不可用");
                    }
                    if matches!(phase.as_str(), "ChampSelect" | "InProgress")
                        && let Ok(Some(s)) = db.load_valid_session_cache(now())
                        && s.puuid == id
                        && s.platform_id == region
                        && let Ok(game) = c.read(if phase == "ChampSelect" {
                            "/lol-champ-select/v1/session"
                        } else {
                            "/lol-gameflow/v1/session"
                        })
                        && s.expires_at > now()
                        && active.load(Ordering::Acquire)
                    {
                        let select = phase == "ChampSelect";
                        let (live, seats) = roster::parse_live(&region, &game, select, Some(&me));
                        let (generation, connection, frame) = {
                            let mut state = shared.lock().unwrap();
                            let key = scope(&id, &live);
                            if state.scope.as_ref() != Some(&key) {
                                state.reset();
                                seen.clear();
                                retry_at.clear();
                                state.scope = Some(key);
                            }
                            state.privacy.bind(c);
                            state.privacy.roster(&live);
                            let frame = state.publish_roster(&live, seats);
                            state.locked = select && game["timer"]["phase"] == "FINALIZATION";
                            state.disabled = select && game["benchEnabled"] == false;
                            if state.disabled {
                                next.clear();
                            }
                            let panel_key = game_roster::eligible(
                                &state,
                                frame,
                                cfg.history,
                                &phase,
                                &me,
                                &s,
                                &game,
                            );
                            game_roster::tick(&shared, &mut state, panel_key);
                            (state.generation, state.connection, frame)
                        };
                        if cfg.history {
                            ranks.tick(c, &shared, generation, &live);
                        }
                        for job in
                            live_jobs(&shared, &cfg, &s, &live, &active, generation, connection)
                        {
                            let uid = (job.player.clone(), job.lease);
                            if !seen.contains(&uid)
                                && retry_at.get(&uid).is_none_or(|t| now() >= *t)
                                && !shared.lock().unwrap().cooling_down()
                                && jobs.try_send(older::Work::Auto(job)).is_ok()
                            {
                                seen.insert(uid);
                            }
                        }
                        emit(BridgeEvent::Live((live, frame)));
                    } else if matches!(phase.as_str(), "ChampSelect" | "InProgress") {
                        shared.lock().unwrap().reset();
                        seen.clear();
                        retry_at.clear();
                        shared
                            .lock()
                            .unwrap()
                            .warn("实时阵容暂不可用，请检查连接与缓存状态");
                        emit(BridgeEvent::Live(Default::default()));
                    }
                    if now() >= refresh {
                        refresh = now() + 15000;
                        if let Ok(token) = c.league_session_token() {
                            if let Some(exp) = decode_jwt_exp_ms(&token)
                                .filter(|&e| e > now() && sgp_base_url(&region).is_some())
                            {
                                let s = SessionCache {
                                    platform_id: region,
                                    puuid: id,
                                    expires_at: exp,
                                    updated_at: now(),
                                    sgp_token: token,
                                };
                                if active.load(Ordering::Acquire)
                                    && db.save_session_cache(&s).is_ok()
                                {
                                    shared.lock().unwrap().session_revision += 1;
                                    refresh = std::cmp::min(exp - 30000, now() + 300000)
                                        .max(now() + 15000);
                                }
                            }
                        }
                    }
                }
                if !active.load(Ordering::Acquire) {
                    continue;
                }
                swap = None;
                if !online {
                    #[cfg(windows)]
                    if stage == Stage::Refused {
                        discovery::clear_resume_cache();
                    }
                    if !last.is_empty() {
                        emit(BridgeEvent::Live(Default::default()));
                        flow = automation::Flow::default();
                        let mut state = shared.lock().unwrap();
                        state.owner = None;
                        state.reset();
                    }
                    client = None;
                    last.clear();
                    refresh = 0;
                }
                let epoch = context.observe(online, &account, &platform, &last, &flow);
                published.store(epoch, Ordering::Release);
                if let Some((stamp, cmd)) = replay_job.take()
                    && let Some(Command::Replay(request, reply)) =
                        current_command(stamp, epoch, cmd)
                {
                    let state = client
                        .as_ref()
                        .filter(|_| online)
                        .map_or(replay::State::Offline, |c| request.run(c, &account));
                    let _ = reply.send(state);
                }
                if bench != next {
                    bench = next;
                    emit(BridgeEvent::Bench(bench.clone()));
                }
                if let Ok(Some(s)) = db.load_valid_session_cache(now()) {
                    emit(BridgeEvent::Cached(s.platform_id.clone(), s.expires_at));
                    if cfg.archive
                        && online
                        && account == s.puuid
                        && platform == s.platform_id
                        && now() >= sync
                        && !shared.lock().unwrap().cooling_down()
                        && !shared.lock().unwrap().denied.contains(&s.puuid)
                        && jobs
                            .try_send(older::Work::Auto(history::Job {
                                active: active.clone(),
                                session: s.clone(),
                                player: s.puuid.clone(),
                                count: 20,
                                connection: shared.lock().unwrap().connection,
                                lease: None,
                                live: None,
                                persist: true,
                            }))
                            .is_ok()
                    {
                        sync = now() + 60000;
                    }
                } else if !online {
                    emit(BridgeEvent::Offline);
                }
                if !online {
                    emit(BridgeEvent::Mode(AppMode::Offline));
                }
                let start = std::time::Instant::now();
                let wait = Duration::from_millis(if online && cfg.grab && last == "ChampSelect" {
                    100
                } else if online {
                    750
                } else {
                    reconnect.delay_ms(start, was_ready, stage, incomplete)
                });
                #[cfg(all(test, not(windows)))]
                if let Some(d) = &driver {
                    if d.advance(wait) {
                        continue;
                    }
                    break;
                }
                let deadline = start + wait;
                let received = loop {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    match rx.recv_timeout(left.min(Duration::from_millis(150))) {
                        Err(mpsc::RecvTimeoutError::Timeout)
                            if !left.is_zero() && active.load(Ordering::Acquire) =>
                        {
                            #[cfg(windows)]
                            if !online && discovery::wake_offline() {
                                break Err(mpsc::RecvTimeoutError::Timeout);
                            }
                            continue;
                        }
                        r => break r,
                    }
                };
                match received {
                    Ok((stamp, cmd)) => match current_command(stamp, epoch, cmd) {
                        Some(cmd @ Command::Replay(..)) => replay_job = Some((stamp, cmd)),
                        Some(Command::Configure(v)) => {
                            if (cfg.history, cfg.count, cfg.archive)
                                != (v.history, v.count, v.archive)
                            {
                                shared.lock().unwrap().reset();
                                seen.clear();
                                retry_at.clear();
                                sync = 0;
                                emit(BridgeEvent::Live(Default::default()));
                            }
                            if v.history {
                                shared.lock().unwrap().enabling = false;
                            }
                            cfg = v;
                        }
                        Some(Command::Swap(id)) if flow.selection.is_some() && !flow.blocked => {
                            swap = Some(id)
                        }
                        _ => {}
                    },
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    _ => {}
                }
            }
        });
        #[cfg(all(test, not(windows)))]
        if let Some(handles) = handles {
            handles.extend([_worker_thread, _archive_thread]);
        }
        Ok(Self {
            control,
            commands,
            events,
            state,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lockfile() {
        let c = parse_lockfile("LeagueClient:13:4567:foo:https\r\n").unwrap();
        assert_eq!((c.port, c.password.as_str()), (4567, "foo"));
        for bad in [
            "LeagueClient:13:0:foo:https",
            "LeagueClient:13:123::https",
            "invalid",
        ] {
            assert!(parse_lockfile(bad).is_none());
        }
    }
    #[test]
    fn args() {
        let c=parse_client_args(r#""League Client" "--app-port=4567" --remoting-auth-token="foo=" --rso_platform_id=hn1"#).unwrap();
        assert_eq!(
            (c.port, c.password.as_str(), c.platform_id.as_str()),
            (4567, "foo=", "HN1")
        );
        let (pid, cn) = parse_client_args_with_pid(
            r#""D:\WeGameApps\英雄联盟\LeagueClient\LeagueClientUx.exe" "--region=TENCENT" "--remoting-auth-token=AbC_123-xyz" "--app-port=54321" "--app-pid=9876" "--rso-platform-id=tj100""#,
        )
        .unwrap();
        assert_eq!(pid, Some(9876));
        assert_eq!(
            (cn.port, cn.password.as_str(), cn.platform_id.as_str()),
            (54321, "AbC_123-xyz", "TJ100")
        );
        let (_, mixed) = parse_client_args_with_pid(
            r#"--app-port=1234 --remoting-auth-token=tok_1 --RSO_Platform-Id=nj100"#,
        )
        .unwrap();
        assert_eq!(mixed.platform_id, "NJ100");
        for bad in [
            "--app-port=42",
            "--app-port=0 --remoting-auth-token=ok",
            "--app-port=4567abc --remoting-auth-token=ok",
            "--foo--app-port=4567 --remoting-auth-token=ok",
            "--app-port=4567 --remoting-auth-token=ok!bad",
        ] {
            assert!(parse_client_args(bad).is_none(), "{bad}");
        }
    }
    #[test]
    fn jwt() {
        let payload = URL_SAFE_NO_PAD.encode(br#"{"exp":1800000000}"#);
        assert_eq!(
            decode_jwt_exp_ms(&format!("h.{payload}.s")),
            Some(1800000000000)
        );
        assert_eq!(decode_jwt_exp_ms("h.bad.s"), None);
    }
    #[test]
    fn gateways() {
        assert_eq!(
            sgp_base_url("hn1").unwrap(),
            "https://hn1-k8s-sgp.lol.qq.com:21019"
        );
        assert_eq!(
            sgp_base_url("TJ100").unwrap(),
            "https://tj100-sgp.lol.qq.com:21019"
        );
        for region in ["HN2", "TJ101", "NJ100", "GZ100", "CQ100", "BGP2"] {
            assert!(sgp_base_url(region).is_some());
        }
        assert!(sgp_base_url("unknown").is_none());
    }
    #[test]
    fn sgp_sqlite_roundtrip() -> Result<()> {
        let raw=br#"{"json":{"gameId":77,"queueId":2400,"participants":[{"puuid":"u","challenges":{"soloKills":3,"snowballsHit":7,"effectiveHealAndShielding":15.5,"killsNearEnemyTurret":2,"killsUnderOwnTurret":1},"spell4Casts":13,"doubleKills":4,"largestCriticalStrike":991,"teamId":100,"win":true,"totalDamageDealtToChampions":60,"physicalDamageDealtToChampions":10,"magicDamageDealtToChampions":20,"trueDamageDealtToChampions":30,"totalDamageTaken":15,"physicalDamageTaken":4,"magicDamageTaken":5,"trueDamageTaken":6,"damageSelfMitigated":7,"totalHeal":8,"totalHealsOnTeammates":9,"totalDamageShieldedOnTeammates":11,"totalUnitsHealed":12,"playerAugment1":1,"playerAugment2":2,"playerAugment3":3,"playerAugment4":4,"playerAugment5":5,"playerAugment6":6,"item0":13,"item6":14,"spell1Id":15,"spell2Id":16}]}}"#;
        let m = parse_sgp_match_json("HN1", raw)?;
        let p = &m.participants[0];
        assert_eq!(
            [
                p.total_damage_dealt_to_champions,
                p.physical_damage_dealt_to_champions,
                p.magic_damage_dealt_to_champions,
                p.true_damage_dealt_to_champions,
                p.total_damage_taken,
                p.physical_damage_taken,
                p.magic_damage_taken,
                p.true_damage_taken,
                p.damage_self_mitigated,
                p.total_heal,
                p.total_heals_on_teammates,
                p.total_damage_shielded_on_teammates,
                p.total_units_healed
            ],
            [60, 10, 20, 30, 15, 4, 5, 6, 7, 8, 9, 11, 12]
        );
        assert_eq!(
            (
                p.solo_kills,
                p.snowballs_hit,
                p.effective_heal_and_shielding,
                p.spell4_casts,
                p.double_kills,
                p.largest_critical_strike,
                p.kills_near_enemy_turret,
                p.kills_under_own_turret
            ),
            (3, 7, 15.5, 13, 4, 991, 2, 1)
        );
        assert_eq!(p.augments, [1, 2, 3, 4, 5, 6]);
        assert_eq!(p.items, [13, 0, 0, 0, 0, 0, 14]);
        assert_eq!(p.spells, [15, 16]);
        let mut db = Storage::open(":memory:")?;
        db.upsert_match(&m, Some(raw))?;
        assert_eq!(db.get_match_detail("HN1", 77)?, Some(m));
        assert_eq!(db.raw("HN1", 77)?.unwrap(), raw);
        Ok(())
    }
}

#[test]
fn queued_events_follow_detection_generation_even_when_ready() {
    let (send, events) = mpsc::channel();
    let worker = BridgeWorker {
        control: Arc::new(std::sync::Mutex::new(Control::new(None))),
        state: history::Shared::default(),
        commands: CommandSender::channel().0,
        events,
    };
    let token = || worker.control.lock().unwrap().active.clone();
    let connected = |name: &str| BridgeEvent::Connected("R".into(), name.into());
    let first = token();
    send.send((first.clone(), BridgeEvent::Account("old".into())))
        .unwrap();
    worker.set_client_dir(None);
    let skipped = token();
    worker.set_client_dir(None);
    let current = token();
    worker.control.lock().unwrap().stage = Stage::Ready;
    assert_ne!(worker.pending_connection_hint().0, Stage::Ready.hint().0);
    // No reset marker is required even if the worker starts after both clicks.
    for (generation, event) in [
        (&skipped, connected("skipped")),
        (&current, BridgeEvent::Account("new".into())),
        (&current, connected("new")),
        (&first, connected("old")),
        (&first, BridgeEvent::Offline),
        (&first, BridgeEvent::Live(Default::default())),
        (&first, BridgeEvent::Bench(vec![42])),
        (&first, BridgeEvent::Archived(Default::default())),
    ] {
        send.send((generation.clone(), event)).unwrap();
    }
    let batch = worker.pending_events().collect::<Vec<_>>();
    assert!(
        matches!(batch.as_slice(), [BridgeEvent::Account(id), BridgeEvent::Connected(_,name),BridgeEvent::Archived(_)] if id=="new" && name=="new")
    );
    for event in [
        BridgeEvent::Account("next".into()),
        connected("next"),
        BridgeEvent::Mode(AppMode::Offline),
    ] {
        send.send((current.clone(), event)).unwrap();
    }
    worker.control.lock().unwrap().stage = Stage::Searching;
    assert!(
        matches!(worker.pending_events().collect::<Vec<_>>().as_slice(), [BridgeEvent::Account(id),BridgeEvent::Connected(_,name),BridgeEvent::Mode(AppMode::Offline)] if id=="next" && name=="next")
    );
}

#[derive(Default)]
struct Reconnect {
    next_allowed: Option<std::time::Instant>,
}

impl Reconnect {
    // Only a previously ready client can shorten one normal discovery interval.
    fn delay_ms(
        &mut self,
        now: std::time::Instant,
        was_ready: bool,
        stage: Stage,
        incomplete: bool,
    ) -> u64 {
        if was_ready
            && (stage == Stage::Timeout
                || (incomplete && matches!(stage, Stage::Phase | Stage::Identity)))
            && self.next_allowed.is_none_or(|at| now >= at)
        {
            self.next_allowed = Some(now + Duration::from_secs(30));
            return 750;
        }
        4000
    }
}

#[test]
fn reconnect_requires_ready_then_transient_loss() {
    let t = std::time::Instant::now();
    let mut schedule = Reconnect::default();
    for stage in [
        Stage::Refused,
        Stage::Phase,
        Stage::Identity,
        Stage::Connection,
        Stage::Timeout,
    ] {
        let (ready, failure, item) = discovery::probe([()], Stage::Connection, |_| Err(stage));
        assert!(ready.is_none());
        assert_eq!(schedule.delay_ms(t, false, failure, item.is_some()), 4000);
        assert_eq!(
            schedule.delay_ms(t, true, failure, item.is_some()),
            if stage == Stage::Timeout { 750 } else { 4000 }
        );
    }
    for phase in [" ", "Lobby"] {
        let mut schedule = Reconnect::default();
        let (ready, stage, item) =
            discovery::probe([()], Stage::Connection, |_| Ok((phase.into(), Value::Null)));
        assert!(ready.is_none());
        assert_eq!(schedule.delay_ms(t, false, stage, item.is_some()), 4000);
        assert_eq!(schedule.delay_ms(t, true, stage, item.is_some()), 750);
        for (ms, prior, expected) in [
            (750, false, 4000),
            (29999, true, 4000),
            (30000, false, 4000),
            (30000, true, 750),
        ] {
            assert_eq!(
                schedule.delay_ms(t + Duration::from_millis(ms), prior, stage, item.is_some()),
                expected
            );
        }
    }
}

fn public_name(p: &Value, current: bool) -> (&str, &str) {
    let field = |key: &str| p[key].as_str().unwrap_or_default();
    let game = riot_id_parts(field("gameName"), field("tagLine"));
    let mut line = "";
    for key in ["riotIdTagline", "riotIdTagLine"] {
        if p[key].is_null() {
            continue;
        }
        let Some(raw) = p[key].as_str() else {
            return ("", "");
        };
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let tag = raw.strip_prefix('#').unwrap_or(raw);
        if tag.is_empty() || tag.contains('#') || (!line.is_empty() && line != tag) {
            return ("", "");
        }
        line = tag;
    }
    let riot = riot_id_parts(field("riotIdGameName"), line);
    let display = riot_id_parts(field("displayName"), "");
    let legacy = riot_id_parts(field("summonerName"), "");
    let full = riot_id_parts(field("riotId"), "");
    if current {
        let mut agreed = "";
        for tag in [
            line,
            field("tagLine")
                .trim()
                .strip_prefix('#')
                .unwrap_or(field("tagLine").trim()),
            riot_id_parts(field("gameName"), "").1,
            riot_id_parts(field("riotIdGameName"), "").1,
            full.1,
            display.1,
            legacy.1,
        ] {
            if !tag.is_empty() {
                if !agreed.is_empty() && agreed != tag {
                    return ("", "");
                }
                agreed = tag;
            }
        }
    }
    if !current
        && (!roster::name_visible(p)
            || [riot, game, full, legacy, display]
                .iter()
                .any(|(name, _)| !name.is_empty() && !roster::known_name(name)))
    {
        return ("", "");
    }
    let candidates = if current {
        [game, riot, full, display, legacy]
    } else {
        [riot, game, full, legacy, display]
    };
    candidates
        .into_iter()
        .find(|(_, tag)| !tag.is_empty())
        .or_else(|| candidates.into_iter().find(|(name, _)| !name.is_empty()))
        .unwrap_or_default()
}

#[test]
fn login_tag_aliases() {
    for key in ["riotIdTagLine", "riotIdTagline"] {
        let mut me =
            serde_json::json!({"riotIdGameName":"青云零","riotIdTagLine":"","riotIdTagline":" "});
        assert_eq!(public_name(&me, true), ("青云零", ""));
        me[key] = Value::from("001AB");
        assert_eq!(public_name(&me, true), ("青云零", "001AB"));
        for conflict in ["tagLine", "riotIdTagLine", "riotIdTagline"] {
            if conflict != key {
                let mut bad = me.clone();
                bad[conflict] = Value::from("001ab");
                assert_eq!(public_name(&bad, true), ("", ""));
            }
        }
        me["riotId"] = Value::from("青云零#1AB");
        assert_eq!(public_name(&me, true), ("", ""));
    }
}

#[test]
fn public_name_fallbacks() {
    let me = serde_json::json!({"displayName":" A B ", "tagLine":"wrong"});
    assert_eq!(public_name(&me, true), ("A B", ""));
    let raw = br#"{"gameId":1,"participants":[
        {"puuid":"a","riotIdGameName":"A","riotIdTagline":"00123"},
        {"puuid":"b","summonerName":"B#EUW","riotIdTagline":"wrong"},
        {"puuid":"c","summonerName":"C"}
    ]}"#;
    let m = parse_sgp_match_json("TEST", raw).unwrap();
    let names: Vec<_> = m
        .participants
        .iter()
        .map(|p| riot_id(&p.riot_name, &p.riot_tag))
        .collect();
    assert_eq!(names, ["A#00123", "B#EUW", "C"]);
}

#[test]
fn history_respects_name_visibility() {
    let raw = r#"{"gameId":1,"participants":[
        {"puuid":"a","nameVisibilityType":"HIDDEN","summonerName":"Secret#001"},
        {"puuid":"b","isAnonymous":true,"riotIdGameName":"B","riotIdTagline":"TW","displayName":"Secret"},
        {"puuid":"c","summonerName":"匿名","riotId":"Secret#TW"},
        {"puuid":"d","gameName":"D","tagLine":"00#001","riotIdTagline":"wrong"},
        {"puuid":"e","gameName":"E","tagLine":"EUW","riotIdGameName":"Other","riotIdTagline":"TW"},
        {"puuid":"f","nameVisibilityType":"VISIBLE","summonerName":"F#001"}
    ]}"#;
    let m = parse_sgp_match_json("TEST", raw.as_bytes()).unwrap();
    let names: Vec<_> = m
        .participants
        .iter()
        .map(|p| (p.riot_name.as_str(), p.riot_tag.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("", ""),
            ("", ""),
            ("", ""),
            ("D", ""),
            ("Other", "TW"),
            ("F", "001")
        ]
    );
}
