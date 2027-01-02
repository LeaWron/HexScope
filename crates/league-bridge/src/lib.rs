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
    pub riot_client: Option<(u16, String)>,
    pub port: u16,
    pub password: String,
    pub platform_id: String,
}
fn config(port: &str, password: &str, platform: &str) -> Option<LcuConfig> {
    let port = port.parse().ok()?;
    (port != 0 && !password.is_empty()).then(|| LcuConfig {
        riot_client: None,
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
    let mut rest = args.trim_start();
    while !rest.is_empty() {
        let mut quoted = false;
        let end = rest.char_indices().find_map(|(i, c)| {
            if c == '"' {
                quoted = !quoted;
            }
            (!quoted && c.is_whitespace()).then_some(i)
        }).unwrap_or(rest.len());
        if quoted {
            return None;
        }
        let unquote = |s: &'a str| s.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(s);
        let arg = unquote(&rest[..end]);
        if let Some(len) = match_prefix(arg) {
            let value = unquote(&arg[len..]);
            if !value.is_empty() && value.bytes().all(&valid_char) {
                return Some(value);
            }
        }
        rest = rest[end..].trim_start();
    }
    None
}

#[test]
fn quoted_client_flags() {
    let args = r#""C:\My Games\League Client.exe" "--app-port=123" --remoting-auth-token="abc-123" "--riotclient-app-port=456""#;
    assert_eq!(parse_client_args(args).unwrap().password, "abc-123");
    for token in [r#""abc def""#, r#""abc"#, r#""abc"def"#] {
        assert!(parse_client_args(&format!("--app-port=123 --remoting-auth-token={token}")).is_none());
    }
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
    let mut cfg = config(port, token, platform)?;
    let flag = |prefix: &str| {
        extract_flag(args, |s| s.starts_with(prefix).then_some(prefix.len()),
            |b| b.is_ascii_graphic() && b != b'"')
    };
    cfg.riot_client = flag("--riotclient-app-port=")
        .and_then(|p| p.parse::<u16>().ok())
        .filter(|p| *p != 0)
        .zip(flag("--riotclient-auth-token=").map(str::to_owned));
    Some((pid, cfg))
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

#[derive(Clone)]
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
fn lost_platform(previous: &str, current: &str) -> bool {
    let confirmed = |id: &str| sgp_base_url(id).is_some() || matches!(id, "EUN1" | "ME1");
    previous != current && confirmed(previous) && !confirmed(current)
}

#[test]
fn route_continuity() {
    for id in ["ME", "ME1", "EUN1", "EUNE"] { assert!(sgp_base_url(id).is_none()); }
    for (short, full) in [("EUW","EUW1"),("NA","NA1"),("JP","JP1"),("OC","OC1"),
        ("BR","BR1"),("TR","TR1"),("KR","KR"),("RU","RU")] {
        assert_eq!(connection_platform(short, |_| panic!()), full);
        assert_eq!(sgp_base_url(short), sgp_base_url(full));
        assert!(player_search::same_platform(short, full));
    }
    let missing = connection_platform("TENCENT", |_| None);
    assert!(lost_platform("GZ100", &missing));
    assert!(!lost_platform("GZ100", "HN1"));
}

fn connection_platform(raw: &str, get: impl FnMut(&str) -> Option<Value>) -> String {
    let id = raw.trim().to_ascii_uppercase();
    if id == "TENCENT" {
        let region = resolve_platform(get);
        // A bare PBE from generic login metadata does not identify Tencent PBE.
        if region.eq_ignore_ascii_case("PBE") {
            return id;
        }
        return player_search::cn_region(&region).unwrap_or(id);
    }
    let resolved = if id.is_empty() {
        resolve_platform(get)
    } else {
        id
    };
    player_search::cn_region(&resolved).unwrap_or_else(|| riot_code(&resolved).to_owned())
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

const LCU_TIMEOUT: Duration = Duration::from_secs(15);
mod diag;
pub use diag::*;
fn keep_online(failures: &mut u8, online: bool, stage: Stage) -> bool {
    if !online || matches!(stage, Stage::Ready | Stage::Refused) {
        *failures = 0;
        return false;
    }
    *failures += 1;
    *failures < 3
}

fn queue_names(v: &Value) -> impl Iterator<Item = (i64, &str)> {
    v.as_array()
        .into_iter()
        .flatten()
        .chain(v.as_object().into_iter().flat_map(|o| o.values()))
        .filter_map(|row| {
            Some((
                pick::number(&row["id"]).filter(|id| *id > 0)?,
                row["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty() && *name != "—")?,
            ))
        })
}

impl LcuClient {
    pub fn new(c: LcuConfig) -> Result<Self> {
        Ok(Self {
            http: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .danger_accept_invalid_certs(true)
                .timeout(LCU_TIMEOUT)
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
        let request = (if post {
            self.http.post(url)
        } else {
            self.http.get(url)
        })
        .basic_auth("riot", Some(&self.c.password));
        let request = if path.starts_with("/lol-ranked/") {
            request.timeout(Duration::from_secs(4))
        } else { request };
        Ok(request.send()?)
    }
    pub fn current_summoner(&self) -> Result<Value> {
        Ok(self
            .request("/lol-summoner/v1/current-summoner", false)?
            .json()?)
    }
    pub(crate) fn entitlements_token(&self) -> Result<String> {
        self.request("/entitlements/v1/token", false)?.json::<Value>()?["accessToken"]
            .as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned)
            .ok_or_else(|| "missing accessToken".into())
    }
    pub fn league_session_token(&self) -> Result<String> {
        Ok(self
            .request("/lol-league-session/v1/league-session-token", false)?
            .json()?)
    }
    pub fn gameflow_phase(&self) -> Result<String> {
        let response = self.raw_request("/lol-gameflow/v1/gameflow-phase", false)?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return self.read("/lol-gameflow/v1/session")?["phase"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "阶段未知".into());
        }
        Ok(response.error_for_status()?.json()?)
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
            bench: automation::bench_slots(&v),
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
        if id <= 0 {
            return Err("无效的备选英雄".into());
        }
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
    // Match-history clusters, distinct from the per-platform common API.
    let cluster = match riot_code(&platform_id.trim().to_ascii_uppercase()) {
        "NA1" | "BR1" | "LA1" | "LA2" | "PBE1" => "usw2",
        "EUW1" | "TR1" | "RU" => "euc1",
        "KR" | "JP1" => "apne1",
        "OC1" | "PH2" | "SG2" | "TH2" | "TW2" | "VN2" => "apse1",
        _ => "",
    };
    if !cluster.is_empty() {
        return Some(format!("https://{cluster}-red.pp.sgp.pvp.net"));
    }
    let region = player_search::cn_region(platform_id)?;
    let id = region
        .strip_prefix("TENCENT_")
        .unwrap_or(&region)
        .to_ascii_lowercase();
    let suffix = match id.as_str() {
        "hn1" | "hn10" | "bgp2" => "-k8s",
        "tj100" | "tj101" | "nj100" | "gz100" | "cq100" | "pbe" | "prepbe" => "",
        _ => return None,
    };
    Some(format!("https://{id}{suffix}-sgp.lol.qq.com:21019"))
}
fn num(v: &Value, k: &str) -> i64 {
    v[k].as_i64().unwrap_or_default()
}
pub fn parse_sgp_match_json(platform_id: &str, raw: &[u8]) -> Result<MatchRecord> {
    parse_sgp_match(platform_id, &serde_json::from_slice(raw)?, None, None)
}
fn match_result(game: &Value, root: &Value, p: &Value) -> core_model::ParticipantResult {
    core_model::compute_result(
        game["endOfGameResult"]
            .as_str()
            .or_else(|| root["endOfGameResult"].as_str()),
        p["gameEndedInEarlySurrender"].as_bool(),
        p["teamEarlySurrendered"].as_bool(),
        p["win"].as_bool(),
    )
}
fn parse_sgp_match(
    platform_id: &str,
    root: &Value,
    only: Option<&str>,
    mut details: Option<&mut core_model::Details>,
) -> Result<MatchRecord> {
    let v = root
        .get("json")
        .or_else(|| root.get("info"))
        .unwrap_or(root);
    let game_id = pick::number(&v["gameId"])
        .filter(|i| *i > 0)
        .ok_or("missing gameId")?;
    let mut participants = vec![];
    let mut winners = std::collections::BTreeSet::new();
    for p in v["participants"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("missing participants")?
    {
        let result = match_result(v, root, p);
        let team_id = pick::team_key(p).unwrap_or_default();
        if result == core_model::ParticipantResult::Win {
            winners.insert(team_id);
        }
        let Some(uid) = p["puuid"].as_str().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        if only.is_some_and(|id| id != uid) {
            continue;
        }
        if let Some(rows) = details.as_deref_mut() {
            result.write_to(rows, uid);
        }
        let (name, tag) = if roster::name_visible(p)
            && roster::consistent_ids(p, p["puuid"].as_str().unwrap_or_default())
            && profile_source::local_region(p, platform_id)
        {
            public_name(p, false)
        } else {
            ("", "")
        };
        participants.push(ParticipantRecord {
            excluded_from_analysis: matches!(
                result,
                core_model::ParticipantResult::Abort | core_model::ParticipantResult::Remake
            ) || core_model::excluded_from_analysis(v, p),
            game_id,
            platform_id: platform_id.into(),
            puuid: uid.into(),
            riot_name: name.into(),
            riot_tag: tag.into(),
            win: result.counted_win().unwrap_or_default(),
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
            team_id,
            placement: pick::number(&p["placement"])
                .and_then(|n| u8::try_from(n).ok())
                .filter(|n| *n > 0),
            champion_id: num(p, "championId"),
            champion_level: num(p, "champLevel"),
            kills: num(p, "kills"),
            deaths: num(p, "deaths"),
            assists: num(p, "assists"),
            solo_kills: pick::number(&p["challenges"]["soloKills"])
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
    if participants.is_empty() {
        return Err("missing participants".into());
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
        winning_team_id: if winners.len() == 1 {
            *winners.first().unwrap()
        } else {
            0
        },
        source: "sgp".into(),
        archived_at: now(),
        participants,
    })
}
#[cfg(test)]
thread_local! {static SUMMARY_PORT: std::cell::Cell<u16> = const {std::cell::Cell::new(0)};}
pub struct SgpClient {
    lcu: Option<Arc<LcuClient>>,
    session: SessionCache,
    http: Client,
}
#[derive(Debug)]
struct MissingSummaryRoute;
impl std::fmt::Display for MissingSummaryRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SUMMARY route not found")
    }
}
impl std::error::Error for MissingSummaryRoute {}
impl SgpClient {
    pub fn new(session: SessionCache) -> Result<Self> {
        // Share only transport. Each SUMMARY request supplies its own bearer token.
        static HTTP: std::sync::Mutex<Option<Client>> = std::sync::Mutex::new(None);
        let mut pool = HTTP.lock().unwrap();
        let http = match pool.as_ref() {
            Some(client) => client.clone(),
            None => {
                let client = Client::builder()
                    .timeout(Duration::from_secs(10))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()?;
                *pool = Some(client.clone());
                client
            }
        };
        Ok(Self { session, http, lcu: None })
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
        self.fetch_tagged(puuid, start, count, None)
    }
    fn fetch_tagged(&self, puuid: &str, start: usize, count: usize, queue: Option<i64>)
        -> Result<(Vec<Box<serde_json::value::RawValue>>, bool)> {
        self.fetch_tagged_for(&self.session.platform_id, puuid, start, count, queue)
    }

    fn league_base(&self, platform: &str) -> Result<String> {
        #[cfg(test)]
        return self.base(platform);
        #[cfg(not(test))]
        {
            self.check_platform(platform)?;
            ranks::league_host(platform).ok_or_else(|| "unsupported platform".into())
        }
    }

    fn check_platform(&self, platform: &str) -> Result<()> {
        if now() >= self.session.expires_at || !player_search::reachable(&self.session.platform_id, platform) {
            return Err("invalid session or platform".into());
        }
        Ok(())
    }

    fn base(&self, platform: &str) -> Result<String> {
        self.check_platform(platform)?;
        #[cfg(not(test))]
        return sgp_base_url(platform).ok_or_else(|| "unsupported platform".into());
        #[cfg(test)]
        {
            let port = match SUMMARY_PORT.get() {
                0 => self.lcu.as_ref().map_or(0, |c| c.c.port),
                port => port,
            };
            if port == 0 { return Err("no loopback summary server".into()); }
            Ok(format!("http://127.0.0.1:{port}"))
        }
    }

    fn sub_id(platform: &str) -> String {
        core_model::cn_region(platform)
            .unwrap_or_else(|| riot_code(&platform.trim().to_ascii_uppercase()).to_owned())
            .trim_start_matches("TENCENT_").to_owned()
    }

    pub(crate) fn summoners_by_puuids(&self, target_platform: &str, puuids: &[String]) -> Result<Vec<Value>> {
        let base = self.league_base(target_platform)?;
        let sub = Self::sub_id(target_platform);
        let url = format!("{base}/summoner-ledge/v1/regions/{sub}/summoners/puuids");
        let response = self.http.post(url).bearer_auth(&self.session.sgp_token).json(puuids).send()?;
        if response.status().as_u16() == 429 {
            return Err(history::RetryAt(history::retry_at(&response)).into());
        }
        Ok(response.error_for_status()?.json()?)
    }

    fn summary_request(&self, request: reqwest::blocking::RequestBuilder) -> Result<reqwest::blocking::Response> {
        let mut response = request.try_clone().ok_or("invalid summary request")?
            .bearer_auth(&self.session.sgp_token).send()?;
        if matches!(response.status().as_u16(), 401 | 403)
            && let Some(lcu) = &self.lcu
            && let Ok(token) = lcu.entitlements_token()
        {
            response = request.bearer_auth(token).send()?;
        }
        if response.status().as_u16() == 429 {
            return Err(history::RetryAt(history::retry_at(&response)).into());
        }
        Ok(response)
    }

    fn game_summary(&self, platform: &str, game: i64) -> Result<Box<serde_json::value::RawValue>> {
        let base = self.base(platform)?;
        let sub = Self::sub_id(platform);
        let url = format!("{base}/match-history-query/v1/products/lol/{sub}_{game}/SUMMARY");
        Ok(self.summary_request(self.http.get(url))?.error_for_status()?.json()?)
    }

    pub(crate) fn fetch_range_for(&self, target_platform: &str, puuid: &str, start: usize, count: usize)
        -> Result<(Vec<Box<serde_json::value::RawValue>>, bool)> {
        self.fetch_tagged_for(target_platform, puuid, start, count, None)
    }

    fn fetch_tagged_for(&self, platform: &str, puuid: &str, start: usize, count: usize, queue: Option<i64>)
        -> Result<(Vec<Box<serde_json::value::RawValue>>, bool)> {
        diag::measure(DiagRequest::History, || {
            let s = &self.session;
            if now() >= s.expires_at
                || puuid.is_empty()
                || !puuid
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err("invalid session or puuid".into());
            }
            let base = self.base(platform)?;
            #[derive(serde::Deserialize)]
            struct History {
                #[serde(flatten)]
                meta: PageMeta,
                games: Vec<Box<serde_json::value::RawValue>>,
            }
            let url = format!("{base}/match-history-query/v1/products/lol/player/{puuid}/SUMMARY");
            let mut request = self.http.get(url).query(&older::params(start, count));
            if let Some(id) = queue.filter(|q| *q > 0) {
                request = request.query(&[("tag", format!("q_{id}"))]);
            }
            let response = self.summary_request(request)?;
            if response.status().as_u16() == 404 {
                let status = response.error_for_status_ref().unwrap_err();
                if response
                    .json::<Value>()
                    .is_ok_and(|v| v["errorCode"] == "ROUTE_NOT_FOUND")
                {
                    return Err(MissingSummaryRoute.into());
                }
                return Err(status.into());
            }
            let history: History = history_json(response.error_for_status()?)?;
            if history.games.len() > MAX_HISTORY_ROWS { return Err("战绩数量异常".into()); }
            let end = history.meta.ended(start, history.games.len());
            Ok((history.games, end))
        })
    }
}
mod timeline;
pub use timeline::{TimelineError, TimelineQuery};
mod automation;
mod combat;
mod display_mode;
pub use combat::{CombatGap, LiveCombat};
mod game_names;
mod game_roster;
mod routes;
mod direct;
use direct::check_write;
mod history;
pub mod inventory;
pub mod older;
pub mod player_search;
mod privacy;
pub use privacy::NameResolution;
mod profile_source;
mod ranks;
pub use game_names::InGamePlayer;
mod roster;
mod recovery;
pub use ranks::{RankFields, SoloRank};
pub use combat::MissingLivePlayer;
pub use roster::{
    LiveSeat, SeatIdentity, SideCount, public_identity, roster_counts, roster_team_counts,
};
#[derive(Default, Clone)]
pub struct LiveSnapshot {
    pub missing_players: Vec<MissingLivePlayer>,
    /// Current combat stats in participant order. Never used for history.
    pub combat: Vec<std::result::Result<LiveCombat, CombatGap>>,
    /// Independent game-client list. No positional relationship to seats.
    pub game_players: Vec<InGamePlayer>,
    /// Same order as MatchRecord.participants. Returned only for the current frame.
    pub seats: Vec<LiveSeat>,
    pub solo_ranks: std::collections::HashMap<String, SoloRank>,
    pub evidence: Arc<Vec<(String, MatchRecord)>>,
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
        .filter(|p| roster::ordinary_id(&p.puuid))
        .map(|p| p.puuid.clone())
        .collect();
    ids.sort_unstable();
    (account.into(), m.platform_id.clone(), m.game_id, ids)
}
// Response budget is independent of the requested page size.
const MAX_HISTORY_ROWS: usize = 4096;
fn history_json<T: serde::de::DeserializeOwned>(response: reqwest::blocking::Response) -> Result<T> {
    use std::io::Read;
    const MAX_BYTES: u64 = 32 * 1024 * 1024;
    let mut bytes = Vec::new();
    response.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES { return Err("战绩数据过大".into()); }
    Ok(serde_json::from_slice(&bytes)?)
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
fn finish_sync(shared: &history::Shared, connection: u64) {
    let wake = {
        let mut st = shared.lock().unwrap();
        if st.own_sync != Some(connection) { return; }
        st.own_sync = None;
        st.search.wake.clone()
    };
    if let Some(wake) = wake { wake(); }
    notify_live(shared);
}

impl BridgeWorker {
    pub fn refresh_own_history(&self) -> bool {
        let mut st = self.state.lock().unwrap();
        let Some((owner, _)) = &st.owner else { return false };
        if st.own_sync.is_some() || st.cooling_down() || st.denied.contains(owner)
            || self.commands.send(Command::SyncHistory).is_err() {
            return false;
        }
        st.own_sync = Some(st.connection);
        true
    }
    pub fn own_history_syncing(&self) -> bool {
        self.state.lock().unwrap().own_sync.is_some()
    }
}

fn notify_live(state: &history::Shared) {
    let wake = state.lock().unwrap().live_ready.take();
    if let Some(wake) = wake {
        wake();
    }
}

fn lobby_roster(v: &Value, me: &Value, region: &str) -> Option<MatchRecord> {
    let id = me["puuid"].as_str()?;
    if !roster::name_visible(&v["localMember"])
        || v["localMember"]["puuid"] != id
        || !roster::name_visible(v)
        || !profile_source::local_region(v, region)
        || !profile_source::local_region(me, region)
        || !profile_source::local_region(&v["localMember"], region)
        || !roster::consistent_ids(&v["localMember"], id)
    {
        return None;
    }
    let members = v["members"].as_array()?;
    let data = serde_json::json!({"gameData":{"teamOne":members,"teamTwo":[]}});
    let (mut live, _) = roster::parse_live(region, &data, false, Some(me));
    if live.participants.is_empty() {
        return None;
    }
    live.source = "lobby".into();
    Some(live)
}

fn dispatch_live(ranks: &mut ranks::Loader, jobs: &mpsc::SyncSender<older::Work>,
    shared: &history::Shared, cfg: &AutomationConfig, active: &Arc<std::sync::atomic::AtomicBool>,
    c: &LcuClient, s: &SessionCache, live: &MatchRecord, generation: u64, connection: u64) {
    if live.source != "lobby" {
        ranks.tick(c, s, shared, generation, live);
    }
    for job in live_jobs(shared, cfg, s, live, active, generation, connection) {
        if live.source == "lobby" && job.player == s.puuid {
            continue;
        }
        let uid = (job.player.clone(), job.lease);
        let mut state = shared.lock().unwrap();
        if state.generation != generation || state.live_cooling_down() {
            continue;
        }
        let fetch = state.fetches.entry(uid).or_default();
        if fetch.due(now()) && jobs.try_send(older::Work::Auto(job)).is_ok() {
            fetch.start();
        }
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
    if !cfg.history
        || !active.load(Ordering::Acquire)
    {
        return Vec::new();
    }
    let st = shared.lock().unwrap();
    if ((session.expires_at <= now() || session.sgp_token.trim().is_empty()) && st.privacy.current().is_none()) || st.history_paused
        || st.live_cooling_down()
        || st.generation != generation
        || st.connection != connection
        || st.scope.as_ref() != Some(&scope(&session.puuid, live))
        || !core_model::same_platform(&live.platform_id, &session.platform_id)
        || !st.owner.as_ref().is_some_and(|(o, r)| {
            o == &session.puuid && core_model::same_platform(r, &session.platform_id)
        })
    {
        return Vec::new();
    }
    live.participants
        .iter()
        .filter_map(|p| {
            let uid = &p.puuid;
            let own = uid == &session.puuid;
            if !roster::ordinary_id(uid)
                || st.denied.contains(uid)
                || (!p.platform_id.is_empty()
                    && !core_model::same_platform(&p.platform_id, &live.platform_id))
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
                count: cfg.count.clamp(1, older::RECENT_SIZE),
                connection,
                live: Some(generation),
                persist: cfg.archive && own && (cfg.all_modes || live.queue_id <= 0) && cfg.prefer_sgp && !session.sgp_token.is_empty(),
            })
        })
        .collect()
}

pub use automation::AutomationConfig;
pub mod replay;
#[derive(Debug, PartialEq, Eq)]
pub enum DraftResult {
    Success,
    Stale,
    Failed(String),
}

pub use player_search::{SearchCardPreview, SearchEvent};
pub enum Command {
    SyncHistory,
    #[doc(hidden)]
    GsmReady,
    SearchCardPreview { platform: String, puuid: String },
    DraftAction(i64, i64, DraftAction, mpsc::Sender<DraftResult>),
    Replay(replay::Request, mpsc::Sender<replay::State>),
    Configure(AutomationConfig),
    ResumeAutomation(u64),
    #[cfg(test)]
    Swap(i64),
    #[doc(hidden)]
    ProfileReady,
    #[doc(hidden)]
    RefreshLcu,
}
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftAction {
    Swap(i64),
    Spells([i64; 2]),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftSide {
    Blue,
    Red,
}

#[derive(Debug, PartialEq, Clone)]
pub struct Draft {
    pub side: Option<DraftSide>,
    /// Ordered myTeam slots. No player identifiers leave the bridge.
    pub team: Vec<(i64, bool)>,
    pub game: i64,
    pub current: i64,
    pub bench: Vec<i64>,
    pub cards: Vec<i64>,
}
#[derive(Default, Clone)]
struct DraftContext {
    game: i64,
    owner: String,
    flow: Value,
    extra: std::collections::HashMap<String, Value>,
}
pub type DraftListener = Arc<dyn Fn(Option<Draft>) + Send + Sync>;
type DraftFeed = Arc<std::sync::Mutex<Option<DraftListener>>>;

fn temporary_read(error: &(dyn std::error::Error + 'static)) -> bool {
    error.downcast_ref::<reqwest::Error>().is_some_and(|e| {
        e.status().is_none_or(|s| s.is_server_error() || matches!(s.as_u16(), 408 | 429))
    }) || error.downcast_ref::<std::io::Error>().is_some()
}

fn retain_draft(read_failed: bool, same_scope: bool) -> bool {
    read_failed && same_scope
}

#[test]
fn draft_read_grace() {
    for _ in 0..5 { assert!(retain_draft(true, true)); }
    assert!(!retain_draft(false, true));
    assert!(!retain_draft(true, false));
}

fn draft_phase(s: &Value) -> bool {
    s["phase"].is_null() || matches!(s["phase"].as_str(), Some("" | "ChampSelect"))
}

#[test]
fn session_phase_matrix() {
    use serde_json::json;
    assert!(draft_phase(&json!({})));
    for phase in [Value::Null, json!(""), json!("ChampSelect")] {
        assert!(draft_phase(&json!({"phase":phase})));
    }
    for phase in [json!(1), json!([]), json!({}), json!(false), json!("EndOfGame")] {
        assert!(!draft_phase(&json!({"phase":phase})));
    }
}

fn is_kiwi_mode(flow: &Value) -> bool {
    flow["map"]["gameMode"].as_str().is_some_and(|m| m.eq_ignore_ascii_case("KIWI"))
}

fn verified_draft(cached: Option<Value>, s: &Value, me: &str,
    get: impl FnMut(&str) -> Option<Value>) -> Option<Draft> {
    checked_draft(cached, s, me, get).ok()
}

fn checked_draft(
    cached: Option<Value>, s: &Value, me: &str,
    mut get: impl FnMut(&str) -> Option<Value>,
) -> std::result::Result<Draft, String> {
    if !draft_phase(s) || s["isSpectating"] == true {
        return Err("选人阶段已变化".into());
    }
    let team = s["myTeam"].as_array().ok_or("选人阵容缺失")?;
    let mut players = team.iter().filter(|p| pick::local_cell(s, p));
    let local = players.next().ok_or("未匹配到本地玩家席位")?;
    if me.is_empty() || players.next().is_some()
        || (!local["puuid"].is_null() && local["puuid"] != "" && local["puuid"] != me)
        || team.iter().any(|p| !std::ptr::eq(p, local) && p["puuid"] == me)
    {
        return Err("选人账号不匹配".into());
    }
    let flow = cached.or_else(|| get("/lol-gameflow/v1/session")).ok_or("对局会话读取失败")?;
    if !draft_phase(&flow) { return Err("选人阶段已变化".into()); }
    if let Some(queue) = automation::draft_queue_id(s, &flow) {
        diag::emit(DiagEvent::Queue(queue.into()));
        if !core_model::is_hex_display_queue(queue.into()) && !is_kiwi_mode(&flow) {
            return Err(format!("当前模式（队列 {queue}）非海克斯大乱斗"));
        }
    } else if !is_kiwi_mode(&flow) {
        return Err("未获取到选人队列".into());
    }
    let game = automation::game_id(s, &flow).unwrap_or_default();
    let inline = &s["inventoryDraft"]["subsetChampionIds"];
    let list = if s["allowSubsetChampionPicks"] == false || s["timer"]["phase"] == "FINALIZATION" {
        Value::Null
    } else if inline.is_array() {
        inline.clone()
    } else {
        get("/lol-lobby-team-builder/champ-select/v1/subset-champion-list").unwrap_or_default()
    };
    let cards = list
        .as_array()
        .into_iter()
        .flatten()
        .map(|id| pick::strict_number(id).unwrap_or_default())
        .collect();
    // The independent current-champion resource is display-only. Never
    // infer a swap target or spell write from a partial team snapshot.
    let current = pick::strict_number(&local["championId"])
        .filter(|id| *id > 0)
        .or_else(|| pick::strict_number(&get("/lol-champ-select/v1/current-champion")?))
        .unwrap_or_default();
    let team = team
        .iter()
        .map(|row| {
            if std::ptr::eq(row, local) {
                (current, true)
            } else {
                (pick::strict_number(&row["championId"]).unwrap_or_default(), false)
            }
        })
        .collect();
    let side = match (
        s["benchEnabled"].as_bool(),
        flow["map"]["gameMode"].as_str(),
    ) {
        (Some(true), Some("KIWI" | "ARAM")) => match pick::strict_number(&local["team"]) {
            Some(1) => Some(DraftSide::Blue),
            Some(2) => Some(DraftSide::Red),
            _ => None,
        },
        _ => None,
    };
    Ok(Draft {
        side,
        team,
        game,
        current,
        bench: if s["benchEnabled"] == false {
            vec![]
        } else {
            s["benchChampions"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| pick::strict_number(&p["championId"]).unwrap_or_default())
                .collect()
        },
        cards,
    })
}

#[derive(Clone)]
pub struct CommandSender {
    direct: direct::Lane,
    display: display_mode::Switch,
    pause_epoch: Arc<AtomicU64>,
    draft: DraftFeed,
    bench_at: Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    picks: PickFeed,
    in_progress: Arc<std::sync::atomic::AtomicBool>,
    pick_status: Arc<std::sync::Mutex<&'static str>>,
    preview_state: std::sync::Weak<std::sync::Mutex<history::State>>,
    pages: Option<Arc<mpsc::SyncSender<older::Work>>>,
    ranks: ranks::Shared,
    tx: Arc<mpsc::Sender<(u64, Command)>>,
    published: Arc<AtomicU64>,
}
impl CommandSender {
    // Invalidate in-flight decisions synchronously. Resume follows all queued
    // configuration changes, including actions switched off during the pause.
    pub fn pause_automation(&self, pause: bool) -> bool {
        if pause {
            self.display.clear();
            self.pause_epoch.fetch_add(1, Ordering::AcqRel);
            true
        } else {
            self.send(Command::ResumeAutomation(
                self.pause_epoch.load(Ordering::Acquire),
            ))
            .is_ok()
        }
    }

    pub fn listen_draft(&self, listener: Option<DraftListener>) {
        *self.draft.lock().unwrap() = listener;
    }

    fn channel() -> (Self, mpsc::Receiver<(u64, Command)>) {
        let (tx, rx) = mpsc::channel();
        (
            Self {
                tx: Arc::new(tx),
                direct: Default::default(),
                preview_state: Default::default(),
                pages: None,
                draft: Default::default(),
                bench_at: Default::default(),
                picks: Default::default(),
                in_progress: Default::default(),
                pick_status: Default::default(),
                published: Default::default(),
                pause_epoch: Default::default(),
                display: Default::default(),
                ranks: Default::default(),
            },
            rx,
        )
    }
    pub fn send(&self, cmd: Command) -> std::result::Result<(), mpsc::SendError<Command>> {
        if let Command::SearchCardPreview { platform, puuid } = cmd {
            return self.send_preview(&platform, &puuid)
                .map_err(|_| mpsc::SendError(Command::SearchCardPreview { platform, puuid }));
        }
        if matches!(cmd, Command::DraftAction(..)) {
            self.send_direct(cmd, || {});
            return Ok(());
        }
        if let Command::Configure(c) = &cmd {
            self.display.enable(c.borderless);
        }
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
    if stamp == epoch || matches!(cmd, Command::Configure(_) | Command::ResumeAutomation(_)) {
        return Some(cmd);
    }
    if let Command::DraftAction(_, _, _, reply) = &cmd {
        let _ = reply.send(DraftResult::Stale);
    }
    if let Command::Replay(_, reply) = cmd {
        let _ = reply.send(replay::State::Offline);
    }
    None
}
#[cfg(all(test, not(windows)))]
mod worker_tests;
const BENCH_TTL: Duration = Duration::from_secs(20);

// An expired lease disables actions independently of the last displayed bench.
fn renew_bench(at: &mut Option<std::time::Instant>, read: std::time::Instant, ids: &[i64]) -> bool {
    let resend = at.is_none() && !ids.is_empty();
    *at = (!ids.is_empty()).then_some(read);
    resend
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MatchStage {
    #[default]
    Idle,
    Queue,
    Ready,
    Accepted,
    Draft,
    Playing,
    Ended,
}

impl MatchStage {
    fn from_phase(phase: &str) -> Self {
        match phase {
            "Matchmaking" => Self::Queue,
            "ReadyCheck" => Self::Ready,
            "ChampSelect" => Self::Draft,
            "GameStart" | "InProgress" | "Reconnect" => Self::Playing,
            "WaitingForStats" | "PreEndOfGame" | "EndOfGame" => Self::Ended,
            _ => Self::Idle,
        }
    }
}

#[test]
fn match_stage_transitions() {
    use MatchStage::*;
    for (phase, stage) in [
        ("Lobby", Idle),
        ("Matchmaking", Queue),
        ("ReadyCheck", Ready),
        ("ChampSelect", Draft),
        ("GameStart", Playing),
        ("InProgress", Playing),
        ("Reconnect", Playing),
        ("WaitingForStats", Ended),
        ("PreEndOfGame", Ended),
        ("EndOfGame", Ended),
        ("None", Idle),
    ] {
        assert_eq!(MatchStage::from_phase(phase), stage);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerFetchStatus {
    Loading,
    Retrying,
    Failed,
    Hidden,
    Ready,
}
impl BridgeWorker {
    pub fn draft_issue(&self) -> Option<String> {
        self.state.lock().unwrap().draft_issue.clone()
    }
    pub fn player_fetch_status(&self, puuid: &str) -> PlayerFetchStatus {
        use PlayerFetchStatus::*;
        let st = self.state.lock().unwrap();
        let own = st.owner.as_ref().is_some_and(|o| o.0 == puuid);
        if puuid.is_empty() {
            return Hidden;
        }
        if !own {
            match st.privacy.access(puuid) {
                Err(older::Error::Hidden) => return Hidden,
                Err(older::Error::ProfileRetrying | older::Error::RateLimited) => return Retrying,
                Err(older::Error::Busy | older::Error::Unavailable) | Ok(()) => (),
                Err(_) => return Failed,
            }
        }
        if st.denied.contains(puuid) {
            return Failed;
        }
        let lease = if own {
            None
        } else {
            st.privacy.history_lease(puuid)
        };
        st.fetches
            .get(&(puuid.to_owned(), lease))
            .and_then(|f| f.status)
            .unwrap_or(if st.cooling_down() { Retrying } else { Loading })
    }
}
pub struct BridgeWorker {
    control: SharedControl,
    state: history::Shared,
    pub commands: CommandSender,
    events: mpsc::Receiver<(Arc<std::sync::atomic::AtomicBool>, BridgeEvent)>,
}

// Connection, roster generation, game and own champion. Repeated polls
// renew the lease without retaining player identity in the OCR worker.
type PickKey = (u64, u64, i64, i64, bool);
type PickFeed = Arc<std::sync::Mutex<Option<PickFrame>>>;
struct PickFrame {
    projection: Option<(String, MatchRecord, Arc<AtomicU64>)>,
    // Keep the exact UI projection separate from the verified game ID in key.
    roster_ids: (i64, i64),
    epoch: Arc<()>,
    key: PickKey,
    frame: u64,
    at: std::time::Instant,
    active: Arc<std::sync::atomic::AtomicBool>,
}
#[derive(Clone)]
pub struct PickLease {
    epoch: Arc<()>,
    feed: PickFeed,
    key: PickKey,
    frame: Arc<AtomicU64>,
    state: history::Shared,
}
const SLOW_POLL: Duration = Duration::from_secs(3);
const PICK_TTL: Duration = Duration::from_secs(20);

fn matches_pick_frame(state: &history::State, frame: u64) -> bool {
    match &state.roster_view {
        Some((n, _, _)) => frame != 0 && *n == frame,
        None => frame == 0 && state.scope.is_none(),
    }
}
// Retry short collisions only. Never wait for the history worker or reuse a stale answer.
fn pick_guard<T>(lock: &std::sync::Mutex<T>) -> Option<std::sync::MutexGuard<'_, T>> {
    match lock.try_lock() {
        Ok(guard) => Some(guard),
        Err(std::sync::TryLockError::WouldBlock) => {
            std::thread::sleep(Duration::from_millis(1));
            lock.try_lock().ok()
        }
        Err(_) => None,
    }
}
impl PickLease {
    /// A reader change may reuse an accumulator only within one uninterrupted
    /// publication. A reissued lease with identical visible fields is distinct.
    pub fn same_binding(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.epoch, &other.epoch)
            && self.key == other.key
            && self.current()
            && other.current()
    }
    pub fn unique_hero(&self) -> bool {
        self.key.4
    }
    pub fn hero(&self) -> i64 {
        self.key.3
    }
    pub fn current(&self) -> bool {
        // Only serialize with publication, never with history or participant lookups.
        let Ok(feed) = self.feed.lock() else {
            return false;
        };
        feed.as_ref().is_some_and(|f| {
            Arc::ptr_eq(&self.epoch, &f.epoch)
                && f.key == self.key
                && f.active.load(Ordering::Acquire)
                && f.at.elapsed() < PICK_TTL
                && !self.state.is_poisoned()
                && self.frame.load(Ordering::Acquire) == f.frame
        })
    }
}
fn current_game(game: &Value) -> bool {
    let data = &game["gameData"];
    [game, data]
        .iter()
        .all(|v| v.get("phase").is_none_or(|p| p == "InProgress"))
        && game.get("gameId").is_none_or(|id| {
            pick::placeholder(id) || pick::number(id).is_some_and(|n| n == 0 || Some(n) == pick::number(&data["gameId"]))
        })
}

#[test]
fn consistent_live_envelope() {
    let mut g = serde_json::json!({"gameId":7,"gameData":{"gameId":"7","queue":{"id":"2400"}}});
    assert!(current_game(&g));
    let m = roster::parse_live("HN1", &g, false, None).0;
    assert_eq!((m.game_id, m.queue_id), (7, 2400));
    g["gameData"]["phase"] = "ChampSelect".into();
    assert!(!current_game(&g));
    g["gameData"]["phase"] = "InProgress".into();
    g["gameData"]["teamOne"] = serde_json::json!([{"puuid":"own","championId":7}]);
    for id in [Value::Null, 0.into(), "".into(), "-1".into(), 0.0.into()] {
        g["gameId"] = id;
        assert!(current_game(&g));
        assert_eq!(pick::resolve(&g, &Value::Null, "own", "HN1"), Some(7));
    }
    g["gameId"] = 8.into();
    assert!(!current_game(&g));
}

fn poll_live(
    phase: &str,
    session: Option<SessionCache>,
    read: impl FnOnce(&str) -> Option<Value>,
) -> (Option<SessionCache>, Option<Value>) {
    let game = match phase {
        "InProgress" => read("/lol-gameflow/v1/session").filter(current_game),
        "ChampSelect" => read("/lol-champ-select/v1/session"),
        _ => None,
    };
    (session.filter(|s| s.expires_at > now()), game)
}

fn live_tick(
    shared: &history::Shared,
    c: &LcuClient,
    s: &SessionCache,
    game: &Value,
    me: &Value,
    phase: &str,
    history_enabled: bool,
    picks: &PickFeed,
    active: &Arc<std::sync::atomic::AtomicBool>,
    pick_at: std::time::Instant,
    binding: Option<LocalPick>,
) -> (MatchRecord, u64, u64, u64, bool) {
    let select = phase == "ChampSelect";
    let (id, region) = (&s.puuid, &s.platform_id);
    let mut reset = false;
    let prepared = if phase == "InProgress" && me["puuid"] == *id {
        recovery::prepare(game, region, Some((&shared.lock().unwrap(), id)))
    } else { std::borrow::Cow::Borrowed(game) };
    let game = prepared.as_ref();
    let (mut live, mut seats) = roster::parse_prepared(region, game, select, Some(me));
    let sources = if history_enabled && me["puuid"] == s.puuid && select && live.game_id > 0 {
        let direct = live
            .participants
            .iter()
            .zip(&seats)
            .enumerate()
            .filter(|(_, (p, seat))| {
                seat.identity == SeatIdentity::Pending
                    && !seat.is_self
                    && roster::ordinary_id(&p.puuid)
            })
            .map(|(i, (p, _))| (i, p.team_id, p.puuid.clone()))
            .collect();
        (direct, roster::Numbers::default())
    } else if history_enabled && !select && me["puuid"] == s.puuid {
        roster::sources(game, &live, &seats, me)
    } else {
        Default::default()
    };
    let (generation, connection, frame) = {
        let mut state = shared.lock().unwrap();
        let history_enabled = history_enabled && !state.history_paused;
        let (candidates, numbers) = if history_enabled {
            sources
        } else {
            Default::default()
        };
        // Compare the source slots, not the incrementally enriched output.
        let slots = live
            .participants
            .iter()
            .map(|p| (p.team_id, p.puuid.clone(), p.riot_name.clone()))
            .collect::<Vec<_>>();
        if !state.scope.as_ref().is_some_and(|(owner, platform, g, _)| {
            owner == id && core_model::same_platform(&platform, &region) && *g == live.game_id
        }) || state.privacy.history_enabled != history_enabled
            || state.roster_view.as_ref().is_some_and(|(_,old,_)| old.queue_id != live.queue_id)
            || (live.game_id <= 0 && state.privacy.raw_slots != slots)
            || (state.scope.as_ref().is_some_and(|v| v.3.contains(id))
                && !slots.iter().any(|(_, uid, _)| uid == id))
        {
            let first_roster = state.scope.is_none() && history_enabled;
            state.reset_roster(first_roster);
            reset = true;
        } else if state.privacy.raw_slots != slots
            || !state.privacy.same_sources(&candidates, &numbers)
        {
            // A pending seat can change identity without changing its displayed row.
            state.roster_view = None;
        }
        state.privacy.bind(c);
        state.privacy.history_enabled = history_enabled;
        state.privacy.raw_slots = slots;
        state.privacy.set_sources(candidates, numbers);
        state.privacy.profile_session = (history_enabled && me["puuid"] == *id
            && s.expires_at > now() && !s.sgp_token.is_empty()).then(|| s.clone());
        state.privacy.retain_game(id, region, live.game_id);
        state.privacy.observe_badges(game, select, &live);
        state.privacy.complete(&mut live, &mut seats, false);
        if history_enabled {
            state.prune_games();
            privacy::history_names(&mut live, &seats, &state.games);
        }
        let history::State { privacy, denied, .. } = &mut *state;
        privacy.roster(&live);
        if history_enabled {
            privacy.sustain(&live, denied, false);
        }
        if select && live.game_id > 0 && me["puuid"] == *id {
            state.privacy.remember_allies(&live, &seats, id);
        }
        state.scope = Some(scope(id, &live));
        state.prune_games();
        let mut feed = picks.lock().unwrap();
        let frame = game_roster::publish(&mut state, &live, seats);
        // Publish both under the same state guard so readers never see
        // a newer roster paired with the previous pick frame.
        publish_pick(
            &mut feed,
            active,
            pick_at,
            (
                state.connection,
                state.generation,
                binding.as_ref().map_or(live.game_id, |b| b.game),
            ),
            frame,
            (live.game_id, live.queue_id),
            binding.map(|b| b.hero),
        );
        if let Some(f) = feed.as_mut()
            && state
                .owner
                .as_ref()
                .is_some_and(|(account, platform)| account == id && core_model::same_platform(&platform, &region))
        {
            f.projection = Some((id.clone(), live.clone(), state.pick_frame.clone()));
        }
        drop(feed);
        state.locked = select && game["timer"]["phase"] == "FINALIZATION";
        state.disabled = select && game["benchEnabled"] == false;

        let panel_key = game_roster::feed_key(&state, frame, history_enabled, phase, me, s, game);
        game_roster::tick(shared, &mut state, panel_key);
        (state.generation, state.connection, frame)
    };
    (live, generation, connection, frame, reset)
}

fn publish_pick(
    feed: &mut Option<PickFrame>,
    active: &Arc<std::sync::atomic::AtomicBool>,
    pick_at: std::time::Instant,
    (connection, generation, game_id): (u64, u64, i64),
    frame: u64,
    roster_ids: (i64, i64),
    hero: Option<(i64, bool)>,
) {
    *feed = hero.map(|(hero, unique)| {
        let key = (connection, generation, game_id, hero, unique);
        let epoch = feed
            .as_ref()
            .filter(|old| {
                old.key == key
                    && old.roster_ids == roster_ids
                    && old.at.elapsed() < PICK_TTL
                    && Arc::ptr_eq(&old.active, active)
            })
            .map(|old| old.epoch.clone())
            .unwrap_or_default();
        PickFrame {
            projection: None,
            roster_ids,
            epoch,
            key,
            frame,
            at: pick_at,
            active: active.clone(),
        }
    });
}

struct LocalPick {
    queue: i64,
    region: String,
    game: i64,
    hero: (i64, bool),
}
fn local_pick(phase: &str, game: &Value, me: &Value, region: &str) -> Option<LocalPick> {
    Some(LocalPick {
        queue: automation::queue_id(&Value::Null, game)?.into(),
        hero: checked_pick(phase, game, me, region)?,
        game: pick::number(&game["gameData"]["gameId"])?,
        region: region.into(),
    })
}
fn local_frame(
    state: &mut history::State,
    picks: &PickFeed,
    active: &Arc<std::sync::atomic::AtomicBool>,
    at: std::time::Instant,
    id: &str,
    local: Option<LocalPick>,
) -> (MatchRecord, u64) {
    let local = local.filter(|m| {
        active.load(Ordering::Acquire)
            && at.elapsed() < PICK_TTL
            && state
                .owner
                .as_ref()
                .is_some_and(|(owner, r)| owner == id && core_model::same_platform(r, &m.region))
    });
    if state.scope.is_some() || state.roster_view.is_some() || local.is_none() {
        state.reset();
    }
    if let Some(m) = local {
        publish_pick(
            &mut picks.lock().unwrap(),
            active,
            at,
            (state.connection, state.generation, m.game),
            0,
            (m.game, m.queue),
            Some(m.hero),
        );
    } else {
        picks.lock().unwrap().take();
    }
    // Restore the original empty Live event. Frame zero never grants a roster.
    Default::default()
}
fn checked_pick(phase: &str, game: &Value, me: &Value, region: &str) -> Option<(i64, bool)> {
    let id = me["puuid"].as_str()?;
    if !roster::consistent_ids(me, id)
        || !roster::ordinary_id(region)
        || ![me, game, &game["gameData"]]
            .iter()
            .all(|v| player_search::same_region(v, region))
    {
        return None;
    }
    if phase != "InProgress" {
        return None;
    }
    let hero = pick::resolve(game, me, id, region)?;
    let d = &game["gameData"];
    let mut count = 0;
    let complete = ["teamOne", "teamTwo"].iter().all(|k| {
        d[*k].as_array().is_some_and(|rows| {
            rows.len() == 5
                && rows.iter().all(|r| {
                    let Some(h) = pick::number(&r["championId"])
                        .filter(|h| (1..=i32::MAX as i64).contains(h))
                    else {
                        return false;
                    };
                    count += usize::from(h == hero);
                    true
                })
        })
    });
    Some((hero, complete && count == 1))
}
mod events;
mod pick;
#[cfg(test)]
fn pick_hero(phase: &str, game: &Value, id: &str, region: &str) -> Option<i64> {
    checked_pick(phase, game, &serde_json::json!({"puuid":id}), region).map(|p| p.0)
}
#[test]
fn pick_lease_revocation() {
    let worker = BridgeWorker {
        control: Arc::new(std::sync::Mutex::new(Control::new(None))),
        state: Default::default(),
        commands: CommandSender::channel().0,
        events: mpsc::channel().1,
    };
    let m = MatchRecord {
        game_id: 15,
        platform_id: "HN1".into(),
        queue_id: 2400,
        ..Default::default()
    };
    let frame = {
        let mut state = worker.state.lock().unwrap();
        state.owner = Some(("me".into(), "HN1".into()));
        state.publish_roster(&m, vec![])
    };
    let issue = || {
        *worker.commands.picks.lock().unwrap() = Some(PickFrame {
            projection: None,
            epoch: Default::default(),
            roster_ids: (15, 2400),
            key: (0, 0, 15, 7, false),
            frame,
            at: std::time::Instant::now(),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        });
        worker.pick_lease("me", &m, frame).unwrap()
    };
    let first = issue();
    assert!(first.same_binding(&worker.pick_lease("me", &m, frame).unwrap()));
    assert_eq!(first.hero(), 7);
    assert!(worker.pick_lease("other", &m, frame).is_none());
    assert!(worker.pick_lease("me", &m, frame + 1).is_none());
    worker
        .commands
        .picks
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .key
        .2 += 1;
    assert!(!first.current());
    let second = issue();
    assert!(!first.same_binding(&second));
    assert!(!first.current());
    worker.commands.picks.lock().unwrap().as_mut().unwrap().at -= PICK_TTL;
    assert!(!second.current());
    let third = issue();
    worker
        .commands
        .picks
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .active
        .store(false, Ordering::Release);
    assert!(!third.current());
    let fourth = issue();
    let mut state = worker.state.lock().unwrap();
    state.owner = None;
    state.reset();
    drop(state);
    assert!(!fourth.current());
}
#[test]
fn local_pick_without_session() {
    use serde_json::json;
    let worker = BridgeWorker {
        control: Arc::new(std::sync::Mutex::new(Control::new(None))),
        state: Default::default(),
        commands: CommandSender::channel().0,
        events: mpsc::channel().1,
    };
    let active = Arc::new(std::sync::atomic::AtomicBool::new(true));
    worker.state.lock().unwrap().owner = Some(("me".into(), "NA1".into()));
    let me = json!({"puuid":"me"});
    let mut g = json!({"phase":"InProgress","gameData":{"gameId":12,"queue":{"id":2400},"teamOne":[{"puuid":"me","championId":7}],"teamTwo":[{"puuid":"other","championId":99}]}});
    let emit = |local| {
        local_frame(
            &mut worker.state.lock().unwrap(),
            &worker.commands.picks,
            &active,
            std::time::Instant::now(),
            "me",
            local,
        )
    };
    let pick = |game: &Value| local_pick("InProgress", game, &me, "NA1");
    assert!(!pick(&g).unwrap().hero.1);
    let mut full = g.clone();
    for team in ["teamOne", "teamTwo"] {
        for h in 1..5 {
            full["gameData"][team]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({"championId":h}));
        }
    }
    emit(pick(&full));
    let key = worker.local_pick_key("me").unwrap();
    let proof = worker.pick_lease("me", &key, 0).unwrap();
    assert!(proof.unique_hero() && key.participants.is_empty());
    full["gameData"]["teamTwo"][2]["championId"] = 7.into();
    emit(pick(&full));
    assert!(!proof.current());
    assert!(!worker.pick_lease("me", &key, 0).unwrap().unique_hero());
    full["gameData"]["teamTwo"][2]["championId"] = 0.into();
    assert!(!pick(&full).unwrap().hero.1);
    full["gameData"]["teamOne"][0]["puuid"] = "other".into();
    assert!(pick(&full).is_none());
    full["gameData"]["teamOne"] = serde_json::json!([]);
    assert!(pick(&full).is_none());
    let expired = SessionCache {
        platform_id: "NA1".into(),
        puuid: "me".into(),
        expires_at: now() - 1,
        ..Default::default()
    };
    for history in [false, true] {
        let cfg = AutomationConfig {
            history,
            ..Default::default()
        };
        for cache in [None, Some(expired.clone())] {
            let (session, game) = poll_live("InProgress", cache, |path| {
                assert_eq!(path, "/lol-gameflow/v1/session");
                Some(g.clone())
            });
            assert!(session.is_none());
            let (event, n) = emit(pick(&game.unwrap()));
            assert_eq!(event, MatchRecord::default());
            assert_eq!(n, 0);
            assert!(worker.state.lock().unwrap().roster_view.is_none());
            assert!(worker.local_pick_key("other").is_none());
            let m = worker.local_pick_key("me").unwrap();
            assert_eq!(m.game_id, 12);
            assert!(m.participants.is_empty());
            let lease = worker.pick_lease("me", &m, n).unwrap();
            assert_eq!(lease.hero(), 7);
            assert_eq!(emit(pick(&g)), Default::default());
            assert!(lease.current());
            let (gen_id, conn) = {
                let st = worker.state.lock().unwrap();
                assert!(st.scope.is_none());
                (st.generation, st.connection)
            };
            assert!(live_jobs(&worker.state, &cfg, &expired, &m, &active, gen_id, conn).is_empty());
            emit(None);
            assert!(!lease.current());
        }
    }
    let (_, n) = emit(pick(&g));
    let m = worker.local_pick_key("me").unwrap();
    let last = worker.pick_lease("me", &m, n).unwrap();
    assert_eq!(PICK_TTL, Duration::from_secs(20));
    worker.commands.picks.lock().unwrap().as_mut().unwrap().at -= Duration::from_secs(16);
    assert!(last.current());
    worker.commands.picks.lock().unwrap().as_mut().unwrap().at -= Duration::from_secs(4);
    assert!(!last.current());
    assert!(worker.local_pick_key("me").is_none());
    assert_eq!(worker.pick_status(), "对局同步超时，正在重试");
    emit(pick(&g));
    let old = worker.pick_lease("me", &m, n).unwrap();
    assert_eq!(old.hero(), last.hero());
    assert!(!last.current());
    g["gameData"]["gameId"] = 13.into();
    let (_, k) = emit(pick(&g));
    let next = worker.local_pick_key("me").unwrap();
    assert!(
        !old.current() && next.game_id != m.game_id && worker.pick_lease("me", &m, k).is_none()
    );
    let lease = worker.pick_lease("me", &next, k).unwrap();
    active.store(false, Ordering::Release);
    assert!(!lease.current());
    assert_eq!(emit(pick(&g)), Default::default());
    assert!(worker.local_pick_key("me").is_none());
    assert!(local_pick("EndOfGame", &g, &me, "NA1").is_none());
    assert!(local_pick("InProgress", &g, &me, "TENCENT").is_none());
    assert!(
        local_pick(
            "InProgress",
            &g,
            &json!({"puuid":"me","platformId":"HN1"}),
            "NA1"
        )
        .is_none()
    );
    for (path, value) in [
        ("/phase", json!("Lobby")),
        ("/gameData/queue/id", json!(450)),
        ("/gameData/gameId", json!(0)),
        ("/gameData/teamOne/0/championId", json!(0)),
        ("/gameData/teamTwo/0/puuid", json!("me")),
    ] {
        let mut bad = g.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(pick(&bad).is_none());
    }
    assert!(
        poll_live("ChampSelect", None, |_| Some(Value::Null))
            .1
            .is_some()
    );
}
#[test]
fn own_pick_only() {
    let mut g = serde_json::json!({"gameData":{"gameId":1,"queue":{"id":2400},"teamOne":[{"puuid":"me","championId":7}],"teamTwo":[{"puuid":"other","championId":8}]}});
    assert_eq!(pick_hero("InProgress", &g, "me", "HN1"), Some(7));
    assert_eq!(pick_hero("ChampSelect", &g, "me", "HN1"), None);
    assert_eq!(pick_hero("InProgress", &g, "missing", "HN1"), None);
    g["gameData"]["teamTwo"][0]["playerPuuid"] = "me".into();
    assert_eq!(pick_hero("InProgress", &g, "me", "HN1"), None);
    g["gameData"]["teamTwo"][0]["puuid"] = "me".into();
    assert_eq!(pick_hero("InProgress", &g, "me", "HN1"), None);
}
// Publish the new phase and its client together. A lookup poll treats a missing
// binding as a disconnect and discards the visible page.
fn bind_phase(
    shared: &history::Shared,
    last: &str,
    phase: &str,
    id: &str,
    region: &str,
    client: &LcuClient,
) -> bool {
    let mut state = shared.lock().unwrap();
    let reset = !state.privacy.current().is_some_and(|bound| {
        Arc::ptr_eq(&bound.active, &client.active)
            && bound.c.port == client.c.port
            && bound.c.password == client.c.password
    }) || !state.handoff(last, phase, id, region);
    if reset {
        let keep_lobby = matches!(last, "Lobby" | "Matchmaking" | "ReadyCheck")
            && matches!(
                phase,
                "Matchmaking" | "ReadyCheck" | "ChampSelect" | "InProgress"
            );
        state.reset_roster(keep_lobby);
    }
    state.owner = Some((id.to_owned(), region.to_owned()));
    state.privacy.bind(client);
    reset
}

impl BridgeWorker {
    // Only the assist adapter uses this participant-free lookup key.
    pub fn local_pick_key(&self, account: &str) -> Option<MatchRecord> {
        let state = pick_guard(&self.state)?;
        let (owner, region) = state.owner.as_ref()?;
        let feed = pick_guard(&self.commands.picks)?;
        let f = feed.as_ref()?;
        (owner == account
            && f.frame == 0
            && matches_pick_frame(&state, 0)
            && (state.connection, state.generation) == (f.key.0, f.key.1)
            && f.active.load(Ordering::Acquire)
            && f.at.elapsed() < PICK_TTL)
            .then(|| MatchRecord {
                platform_id: region.clone(),
                game_id: f.key.2,
                queue_id: f.roster_ids.1,
                ..Default::default()
            })
    }
    pub fn in_progress(&self) -> bool {
        self.commands.in_progress.load(Ordering::Acquire)
    }
    pub fn pick_status(&self) -> &'static str {
        if pick_guard(&self.commands.picks)
            .is_some_and(|feed| feed.as_ref().is_some_and(|f| f.at.elapsed() >= PICK_TTL))
        {
            return "对局同步超时，正在重试";
        }
        match pick_guard(&self.commands.pick_status).as_deref().copied() {
            Some(s) if !s.is_empty() => s,
            _ => "正在同步对局",
        }
    }
    pub fn pick_lease(&self, account: &str, m: &MatchRecord, frame: u64) -> Option<PickLease> {
        // The immutable projection and revocation counter are published under the
        // same locks as the roster. History decoding cannot block this path.
        {
            let feed = self.commands.picks.lock().ok()?;
            let f = feed.as_ref()?;
            if let Some((owner, record, counter)) = &f.projection {
                if owner != account
                    || record != m
                    || f.frame != frame
                    || (m.queue_id != 0 && !pick::hex_display(m.queue_id))
                    || (m.game_id != 0 && m.game_id != f.key.2)
                {
                    return None;
                }
                let lease = PickLease {
                    frame: counter.clone(),
                    epoch: f.epoch.clone(),
                    feed: self.commands.picks.clone(),
                    key: f.key,
                    state: self.state.clone(),
                };
                drop(feed);
                return lease.current().then_some(lease);
            }
        }
        let state = pick_guard(&self.state)?;
        let (owner, region) = state.owner.as_ref()?;
        if owner != account || !core_model::same_platform(&region, &m.platform_id) {
            return None;
        }
        let feed = pick_guard(&self.commands.picks)?;
        let f = feed.as_ref()?;
        if (state.connection, state.generation) != (f.key.0, f.key.1)
            || f.frame != frame
            || f.roster_ids != (m.game_id, m.queue_id)
            || (m.queue_id != 0 && !pick::hex_display(m.queue_id))
            || (m.game_id != 0 && m.game_id != f.key.2)
            || !matches_pick_frame(&state, frame)
            || state
                .roster_view
                .as_ref()
                .map_or(!m.participants.is_empty(), |(_, game, _)| game != m)
        {
            return None;
        }
        let lease = PickLease {
            frame: state.pick_frame.clone(),
            epoch: f.epoch.clone(),
            feed: self.commands.picks.clone(),
            key: f.key,
            state: self.state.clone(),
        };
        drop(feed);
        drop(state);
        lease.current().then_some(lease)
    }

    // Only a settings replacement invalidates this token. Ordinary disconnects
    // must leave queued identity changes intact, even across reconnects.
    // Re-arm before draining events and reading the snapshot. Concurrent results
    // share one redraw, and the callback never runs under the history lock.
    pub fn on_live_ready(&self, wake: impl FnOnce() + Send + 'static) {
        self.state.lock().unwrap().live_ready = Some(Box::new(wake));
    }
    pub fn pending_events(&self) -> impl Iterator<Item = BridgeEvent> + '_ {
        self.events
            .try_iter()
            .filter_map(|(active, event)| {
                if let BridgeEvent::Live((_, frame)) = &event {
                    let state = self.state.lock().unwrap();
                    if state.history_paused
                        && *frame != 0
                        && state.roster_view.as_ref().map(|v| v.0) != Some(*frame)
                    {
                        return None;
                    }
                }
                (matches!(event, BridgeEvent::Archived(_)) || active.load(Ordering::Acquire))
                    .then_some(event)
            })
    }
    pub fn bench_fresh(&self) -> bool {
        self.commands.bench_at.lock().unwrap().is_some_and(|t| t.elapsed() < BENCH_TTL)
    }
    pub fn match_state(&self) -> (MatchStage, Option<i64>, bool) {
        let c = self.control.lock().unwrap();
        (c.match_stage, c.match_game, c.in_lobby)
    }
    pub fn match_stage(&self) -> MatchStage {
        self.control.lock().unwrap().match_stage
    }
    pub fn match_started(&self) -> bool {
        self.match_stage() == MatchStage::Playing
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
                .is_some_and(|(id, region)| id == account && core_model::same_platform(&region, &m.platform_id))
            || state.scope.as_ref() != Some(&scope(account, m))
        {
            return None;
        }
        let mut seats = seats.clone();
        for (seat, p) in seats.iter_mut().zip(&record.participants) {
            if state.privacy.identity_stopped(&p.puuid) {
                seat.identity = SeatIdentity::Hidden;
                seat.is_self = false;
            }
        }
        Some(LiveSnapshot {
            missing_players: game_roster::missing(&state),
            combat: game_roster::combat_snapshot(&state),
            game_players: game_roster::snapshot(&state),
            seats,
            evidence: state.evidence.clone(),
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
        let (mut commands, rx) = CommandSender::channel();
        let direct = commands.direct.clone();
        let published = commands.published.clone();
        let pause_epoch = commands.pause_epoch.clone();
        let video = commands.display.clone();
        video.enable(cfg.borderless);
        let mut resumed = 0;
        let mut ranks = ranks::Loader::new(commands.ranks.clone());
        let (tx, events) = mpsc::channel();
        let (jobs, queue) = mpsc::sync_channel::<older::Work>(32);
        let state = history::Shared::default();
        state.lock().unwrap().prefer_sgp = cfg.prefer_sgp;
        state.lock().unwrap().recent = Some(older::Recent::new(&path));
        let cache = state.clone();
        let updates = tx.clone();

        #[cfg(all(test, not(windows)))]
        let simulated = driver.is_some();
        let _archive_thread = thread::spawn(move || {
            for work in queue {
                let cache = cache.clone();

                let updates = updates.clone();
                let path = path.clone();
                thread::spawn(move || {
                    // Keep the dispatcher free while a different user's page,
                    // timeline or SUMMARY is waiting on the network.
                    let db = Storage::open(path);
                    let manual = matches!(work, older::Work::Sync(_));
                    let job = match work {
                        older::Work::Preview(request) => {
                            request.run(db.ok(), &cache);
                            return;
                        }
                        older::Work::Session(tx) => {
                            let result = db.map_err(|_| ReadSource::SessionOpen)
                                .and_then(|db| db.load_valid_session_cache(now()).map_err(|_| ReadSource::SessionRead));
                            let _ = tx.send(result);
                            return;
                        }
                        older::Work::Lookup(request) => {
                            request.run_with_storage(db);
                            return;
                        }
                        older::Work::Timeline(request) => {
                            request.run_with_storage(db);
                            return;
                        }
                        older::Work::Page(page) => {
                            match db {
                                Ok(mut db) => page.run(&mut db, &cache),
                                Err(_) => page.finish(Err(older::Error::Storage), &cache),
                            }
                            return;
                        }
                        older::Work::Auto(job) | older::Work::Sync(job) => job,
                    };
                    #[cfg(all(test, not(windows)))]
                    assert!(!simulated, "archive disabled in unit tests");
                    let result = db.map_err(|_| "无法打开战绩库").and_then(|mut db| {
                        job.run_streaming(&mut db, &cache, manual, |event| {
                            let _ = updates.send((job.active.clone(), event));
                        })
                    });
                    {
                        let mut state = cache.lock().unwrap();
                        if job.active.load(Ordering::Acquire)
                            && state.connection == job.connection
                            && job.live.is_none_or(|g| g == state.generation)
                            && (job.lease.is_none()
                                || state.privacy.history_lease(&job.player) == job.lease)
                        {
                            if let Err(msg) = result {
                                state.warn(msg);
                            }
                            if job.live.is_some() && result.is_ok() {
                                job.remember_lobby(&mut state);
                            }
                            if job.live.is_some()
                                && let Some(fetch) = state.fetches.get_mut(&(job.player, job.lease))
                            {
                                fetch.finish(result.is_ok(), now());
                            }
                        }
                    }
                    if manual { finish_sync(&cache, job.connection); } else { notify_live(&cache); }
                });
            }
        });
        commands.preview_state = Arc::downgrade(&state);
        commands.pages = Some(Arc::new(jobs.clone()));
        let (profile_tx, profiles) = mpsc::channel();
        let profile_tx = Arc::new(profile_tx);
        state.lock().unwrap().profile_tx = Arc::downgrade(&profile_tx);
        {
            let state = state.clone();
            let updates = tx.clone();
            let picks = commands.picks.clone();
            let jobs = jobs.clone();
            let mut ranks = ranks::Loader::new(commands.ranks.clone());
            thread::spawn(move || {
                while let Ok((generation, _)) = profiles.recv() {
                    let mut st = state.lock().unwrap();
                    if generation != st.generation || st.history_paused { continue; }
                    st.profile_pending = false;
                    let Some((s, cfg, active)) = st.pipeline.clone() else { continue };
                    let Some(c) = st.privacy.current().cloned() else { continue };
                    let Some((_,mut live,_)) = st.roster_view.clone() else { continue };
                    if !active.load(Ordering::Acquire) { continue; }
                    let connection = st.connection;
                    let changed = privacy::publish_names(&mut st, &s, &mut live, &picks);
                    if let Some(frame) = changed {
                        let _ = updates.send((active.clone(), BridgeEvent::Live((live.clone(),frame))));
                    }
                    drop(st);
                    if changed.is_some() { notify_live(&state); }
                    dispatch_live(&mut ranks, &jobs, &state, &cfg, &active, &c, &s, &live, generation, connection);
                }
            });
        }
        privacy::start(&state);
        let shared = state.clone();
        let event_tx = Arc::downgrade(&commands.tx);
        let draft = commands.draft.clone();
        let bench_at = commands.bench_at.clone();
        let picks = commands.picks.clone();
        let in_progress = commands.in_progress.clone();
        let pick_status = commands.pick_status.clone();
        let _worker_thread = thread::spawn(move || {
            #[cfg(all(test, not(windows)))]
            if let Some(d) = &driver {
                d.install(&cfg);
            }
            let profile_sender = profile_tx;
            let mut flow = automation::Flow::default();
            let mut client: Option<LcuClient> = None;
            let mut launch_platform = String::new();
            let mut active = settings.lock().unwrap().active.clone();
            let mut last = String::new();
            let mut acted = false;
            let mut account = String::new();
            let mut refresh = 0;
            let mut sync = 0;
            let mut manual_sync = None;
            let mut notified_frame = None;
            let mut gsm_sample = None;
            let mut bench = vec![];
            let mut swap = None;
            let mut context = CommandContext::default();
            let mut platform = String::new();
            let mut replay_job = None;
            let mut events: Option<events::Feed> = None;
            let mut misses = 0;
            let mut reconnect = Reconnect::default();
            loop {
                let emit_for = |token: &Arc<std::sync::atomic::AtomicBool>, event| {
                    let _ = tx.send((token.clone(), event));
                };
                let dir = {
                    let current = settings.lock().unwrap();
                    if !active.load(Ordering::Acquire) {
                        video.clear();
                        if let Some(cb) = draft.lock().unwrap().as_ref() {
                            cb(None);
                        }
                        events = None;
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
                let (pool, initial) = if let Some(c) = client.clone() {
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
                let poll_at = std::time::Instant::now();
                let (mut ready, mut stage, _incomplete) = discovery::probe(pool, initial, |c| {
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
                let mut region = String::new();
                let mut prefetched = None;
                if let Some((c, phase, me)) = &ready {
                    // A resolved login region is valid for this poll, not a launch hint.
                    if !was_ready {
                        launch_platform.clone_from(&c.c.platform_id);
                    }
                    // Both reads are local. Consume the game only after binding the
                    // current account, resolved platform and matching SGP session.
                    let resolve = |client: &LcuClient| {
                        connection_platform(&launch_platform, |path| {
                            client.read(path).ok()
                        })
                    };
                    (region, prefetched) = if phase == "InProgress"
                        && (launch_platform.trim().is_empty()
                            || launch_platform.trim().eq_ignore_ascii_case("TENCENT"))
                    {
                        thread::scope(|scope| {
                            let platform = scope.spawn(|| resolve(c));
                            let game = c.read("/lol-gameflow/v1/session");
                            (platform.join().unwrap(), Some(game))
                        })
                    } else {
                        (resolve(c), None)
                    };
                    if was_ready && account == string(&me["puuid"])
                        && lost_platform(&platform, &region)
                    {
                        ready = None;
                        stage = Stage::Identity;
                    }
                }
                let stale = keep_online(&mut misses, was_ready, stage);
                diag::probe(
                    stage,
                    poll_at.elapsed(),
                    was_ready && ready.is_none() && !stale,
                );
                if stale {
                    direct.lock().unwrap().bind(None);
                    // Keep the read-only projection. No actions or pending writes
                    // are allowed through an unverified poll.
                    swap = None;
                    if let Some((_, Command::Replay(_, reply))) = replay_job.take() {
                        let _ = reply.send(replay::State::Offline);
                    }
                    context.previous = None;
                    context.epoch += 1;
                    published.store(context.epoch, Ordering::Release);
                    let wait = Duration::from_millis(250);
                    #[cfg(all(test, not(windows)))]
                    if let Some(d) = &driver {
                        if d.advance(wait) {
                            continue;
                        }
                        break;
                    }
                    if active.load(Ordering::Acquire) {
                        thread::sleep(wait);
                    }
                    continue;
                }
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
                    current.in_lobby = matches!(&ready, Some((_, phase, _)) if phase == "Lobby");
                    current.match_stage =
                        ready.as_ref().map_or(MatchStage::Idle, |(_, phase, _)| {
                            MatchStage::from_phase(phase)
                        });
                    if !matches!(current.match_stage, MatchStage::Draft | MatchStage::Playing) {
                        current.match_game = None;
                    }
                }
                let mut next = vec![];
                if ready.is_none() {
                    events = None;
                }
                let mut online = false;
                let mut draft_context = DraftContext::default();
                let listener = draft.lock().unwrap().clone();
                if !matches!(&ready,Some((_,phase,_)) if phase=="ChampSelect") {
                    shared.lock().unwrap().draft_issue = None;
                    if let Some(feed) = &events { feed.clear(); }
                    if let Some(cb) = &listener {
                        cb(None);
                    }
                }
                let playing = matches!(&ready, Some((_, phase, _)) if phase == "InProgress");
                in_progress.store(playing, Ordering::Release);
                if !playing {
                    picks.lock().unwrap().take();
                }
                if !matches!(&ready, Some((_, phase, _)) if phase == "ChampSelect") {
                    direct.lock().unwrap().bind(None);
                }
                if let Some((connected, phase, me)) = ready {
                    if phase == "InProgress" && last != phase {
                        *pick_status.lock().unwrap() = "正在同步本局英雄";
                    }
                    discovery::clear_ready();
                    if !was_ready && !cfg!(test) {
                        let source = connected.clone();
                        thread::spawn(move || {
                            if let Ok(v) = source.read("/lol-game-data/assets/v1/queues.json")
                                && source.ensure_active().is_ok()
                            {
                                let names = queue_names(&v).collect::<Vec<_>>();
                                if !names.is_empty() {
                                    core_model::register_dynamic_queues(names);
                                }
                            }
                        });
                    }
                    if !cfg!(test) {
                        events::Feed::refresh(&mut events, &connected.c, event_tx.clone());
                    }
                    client = Some(connected);
                    let c = client.as_mut().unwrap();
                    let id = string(&me["puuid"]);
                    online = true;
                    // Revoke old work before platform discovery can block on LCU.
                    let changed = change_account(&mut account, &id, &mut bench, &mut swap);
                    if changed {
                        diag::emit(DiagEvent::Reset {
                            reason: ResetReason::Account,
                            changed_connection: true,
                        });
                        if let Some(cb) = &listener {
                            cb(None);
                        }
                        picks.lock().unwrap().take();
                        let mut old = shared.lock().unwrap();
                        old.owner = None;
                        old.reset();
                    }
                    if !active.load(Ordering::Acquire) {
                        continue;
                    }
                    #[cfg(windows)]
                    if !was_ready {
                        discovery::remember_connected(&c.c);
                    }
                    c.c.platform_id = region.clone();
                    diag::emit(DiagEvent::Phase(MatchStage::from_phase(&phase)));
                    if changed || !core_model::same_platform(&platform, &region) || !was_ready {
                        direct.lock().unwrap().bind(None);
                        if let Some(feed) = &events { feed.clear(); }
                        picks.lock().unwrap().take();
                        if !changed && !core_model::same_platform(&platform, &region) {
                            diag::emit(DiagEvent::Reset {
                                reason: ResetReason::Region,
                                changed_connection: true,
                            });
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
                        *bench_at.lock().unwrap() = None;
                        picks.lock().unwrap().take();
                        if !bench.is_empty() {
                            bench.clear();
                            emit(BridgeEvent::Bench(vec![]));
                        }
                        swap = None;
                        acted = false;
                        if phase == "EndOfGame" {
                            sync = 0;
                            refresh = 0;
                        }
                        flow.enter(&phase, now());
                        if bind_phase(&shared, &last, &phase, &id, &region, c) {
                            diag::emit(DiagEvent::Reset {
                                reason: ResetReason::Phase,
                                changed_connection: false,
                            });
                            emit(BridgeEvent::Live(Default::default()));
                        }
                        last = phase.clone();
                    } else {
                        shared.lock().unwrap().privacy.bind(c);
                    }

                    let select = phase == "ChampSelect";
                    // Reuse the initial preview for roster loading and automation.
                    flow.initial_draft = None;
                    if select && flow.selection.is_none() && let Some(cb) = &listener {
                        let first = c.read("/lol-champ-select/v1/session");
                        if let Ok(s) = &first
                            && draft_phase(s)
                            && let Some(preview) = verified_draft(None, s, &id, |path| {
                                let v = c.read(path).ok()?;
                                if path == "/lol-gameflow/v1/session" {
                                    draft_context.flow = v.clone();
                                } else if path.ends_with("subset-champion-list") {
                                    draft_context.extra.insert(path.into(), v.clone());
                                }
                                Some(v)
                            })
                            && active.load(Ordering::Acquire)
                            && draft.lock().unwrap().as_ref().is_some_and(|v| Arc::ptr_eq(v, cb))
                        {
                            direct.lock().unwrap().bind(Some(direct::from_draft(c, &preview)));
                            shared.lock().unwrap().draft_issue = None;
                            cb(Some(preview));
                        }
                        flow.initial_draft = Some(first);
                    }
                    let mut refresh_session = || {
                        if now() >= refresh {
                            refresh = now() + 15000;
                            if let Ok(token) = c.league_session_token() {
                                if let Some(exp) = decode_jwt_exp_ms(&token)
                                    .filter(|&e| e > now() && sgp_base_url(&region).is_some())
                                {
                                    let s = SessionCache {
                                        platform_id: region.clone(),
                                        puuid: id.clone(),
                                        expires_at: exp,
                                        updated_at: now(),
                                        sgp_token: token,
                                    };
                                    if active.load(Ordering::Acquire)
                                        && db.save_session_cache(&s).is_ok()
                                    {
                                        shared.lock().unwrap().session_revision += 1;
                                        notify_live(&shared);
                                        refresh = std::cmp::min(exp - 30000, now() + 300000)
                                            .max(now() + 15000);
                                    }
                                }
                            }
                        }
                    };
                    let cached_session = || {
                        db.load_valid_session_cache(now())
                            .inspect_err(|_| diag::report(ReadSource::SessionRead, ReadFailure::Storage))
                            .ok()
                            .flatten()
                            .filter(|s| s.puuid == id && core_model::same_platform(&s.platform_id, &region))
                    };
                    let live_phase = select || phase == "InProgress";
                    let mut session = live_phase.then(cached_session).flatten();
                    // On first login a token obtained this tick must be usable
                    // this tick. A warm roster never waits for a periodic refresh.
                    let cold = live_phase && session.is_none();
                    if cold {
                        refresh_session();
                        session = cached_session();
                    }
                    flow.verify_roster = select && (session.is_some() || cfg.history);
                    let bench_read = std::time::Instant::now();
                    flow.lobby = None;
                    flow.draft_flow = None;
                    flow.draft_read_failed = false;
                    flow.watch_draft = listener.is_some() || cfg.borderless || cfg.bench_quick_swap;
                    flow.draft_session = None;
                    let previous_selection = flow.selection.clone();
                    let actions = automation::Guarded(c, &pause_epoch, resumed);
                    let muted;
                    let effective = if actions.paused() {
                        muted = cfg.paused_copy();
                        &muted
                    } else {
                        &cfg
                    };
                    let result = flow.tick(
                        &actions,
                        now(),
                        effective,
                        &phase,
                        &id,
                        &db,
                        swap.take(),
                        &mut next,
                        &mut acted,
                    );
                    if select && !flow.draft_read_failed && (listener.is_none() || flow.draft_session.is_none()) {
                        direct.lock().unwrap().bind(flow.draft_session.as_ref().and_then(|s| {
                            let player = s["myTeam"].as_array()?.iter().find(|p| pick::local_cell(s, p))?;
                            let mut targets = automation::bench_slots(s);
                            if s["allowSubsetChampionPicks"] != false && s["timer"]["phase"] != "FINALIZATION" {
                                targets.extend(s["inventoryDraft"]["subsetChampionIds"].as_array()
                                    .into_iter().flatten().filter_map(pick::strict_number));
                            }
                            Some((c.clone(), flow.selection.as_ref()?.game_id().unwrap_or_default(),
                                pick::strict_number(&player["championId"])?, targets))
                        }));
                    }
                    const READY_ERROR: &str = "确认请求失败，请在客户端手动确认";
                    if result.is_err() && !actions.paused() {
                        let reason = if matches!(phase.as_str(), "ReadyCheck" | "Matchmaking") {
                            READY_ERROR
                        } else {
                            "自动化请求失败或推荐数据不可用"
                        };
                        shared.lock().unwrap().warn(reason);
                    }
                    if flow.ready_sent {
                        {
                            let mut state = shared.lock().unwrap();
                            if matches!(state.error, Some((READY_ERROR, _))) {
                                state.error = None;
                            }
                        }
                        let mut control = settings.lock().unwrap();
                        if active.load(Ordering::Acquire) {
                            control.match_stage = MatchStage::Accepted;
                        }
                    }
                    if select && effective.borderless && !actions.paused() {
                        video.schedule(
                            flow.draft_session.as_ref(),
                            &id,
                            &shared,
                            &pause_epoch,
                            resumed,
                        );
                    } else {
                        video.clear();
                    }
                    if select && let Some(cb) = &listener {
                        let valid = || {
                            active.load(Ordering::Acquire)
                                && draft
                                    .lock()
                                    .unwrap()
                                    .as_ref()
                                    .is_some_and(|v| Arc::ptr_eq(v, cb))
                        };
                        let mut failed = flow.draft_read_failed;
                        if let Some(latest) = flow.draft_flow.take() {
                            draft_context.flow = latest;
                        }
                        let data = flow.draft_session.take().ok_or_else(|| {
                            let reason = result.as_ref().err().map(ToString::to_string).unwrap_or_default();
                            match reason.as_str() {
                                "选人阶段已变化" | "选人阵容缺失" | "选人账号不匹配" => reason,
                                _ => "选人会话读取失败".into(),
                            }
                        }).and_then(|s| {
                            checked_draft((!draft_context.flow.is_null()).then(|| draft_context.flow.clone()), &s, &id, |path| {
                                if !valid() {
                                    return None;
                                }
                                if let Some(saved) = draft_context.extra.get(path) {
                                    return Some(saved.clone());
                                }
                                let value: Value = c.read(path).inspect_err(|e| failed = temporary_read(e.as_ref())).ok()?;
                                if path == "/lol-gameflow/v1/session" {
                                    draft_context.flow = value.clone();
                                } else if path.ends_with("subset-champion-list") {
                                    draft_context.extra.insert(path.into(), value.clone());
                                }
                                Some(value)
                            })
                        });
                        if valid() {
                            shared.lock().unwrap().draft_issue = data.as_ref().err().cloned();
                        }
                        let data = data.ok().filter(|_| valid());
                        let retain = data.is_none() && retain_draft(failed, valid() && !changed && was_ready && previous_selection == flow.selection);
                        if let Some(d) = &data && !region.is_empty() && region != "TENCENT" {
                            draft_context.game = d.game;
                            draft_context.owner.clone_from(&id);
                        }
                        if let Some(d) = &data {
                            diag::emit(DiagEvent::Draft {
                                team: d.team.len(),
                                bench: d.bench.len(),
                                cards: d.cards.len(),
                            });
                        }
                        if retain {
                            direct.lock().unwrap().bind(None);
                            if let Some(feed) = &events { feed.clear(); }
                        } else {
                            if let Some(feed) = &events && !draft_context.owner.is_empty()
                                && let Some(value) = data.as_ref()
                            {
                                let (callbacks, current, token) = (draft.clone(), cb.clone(), active.clone());
                                let (lane, client) = (direct.clone(), c.clone());
                                feed.bind(draft_context.clone(), Arc::new(move |value| {
                                    if token.load(Ordering::Acquire)
                                        && callbacks.lock().unwrap().as_ref().is_some_and(|cb| Arc::ptr_eq(cb, &current))
                                    {
                                        lane.lock().unwrap().bind(value.as_ref().map(|d| direct::from_draft(&client, d)));
                                        current(value);
                                    }
                                }), value.clone());
                            } else {
                                if let Some(feed) = &events { feed.clear(); }
                                direct.lock().unwrap().bind(data.as_ref().map(|d| direct::from_draft(c, d)));
                                cb(data);
                            }
                        }
                    }
                    flow.draft_session = None;
                    if phase == "Lobby"
                        && cfg.history
                        && !shared.lock().unwrap().history_paused
                        && let Some(s) = cached_session().filter(|s| {
                            !s.sgp_token.trim().is_empty() && sgp_base_url(&s.platform_id).is_some()
                        })
                    {
                        let lobby = flow
                            .lobby
                            .take()
                            .or_else(|| c.read("/lol-lobby/v2/lobby").ok());
                        let live = lobby
                            .as_ref()
                            .and_then(|v| lobby_roster(v, &me, &region))
                            .unwrap_or_default();
                        let mut st = shared.lock().unwrap();
                        let scope = scope(&id, &live);
                        if st.scope.as_ref() != Some(&scope) {
                            st.reset();
                            st.privacy.bind(c);
                            st.scope = Some(scope);
                        }

                        let history::State {
                            privacy, denied, ..
                        } = &mut *st;

                        privacy.history_enabled = true;
                        privacy.roster(&live);
                        privacy.sustain(&live, denied, false);
                        let (generation, connection) = (st.generation, st.connection);
                        drop(st);
                        dispatch_live(&mut ranks, &jobs, &shared, &cfg, &active, c, &s, &live, generation, connection);
                    }
                    if select
                        && previous_selection.is_some()
                        && previous_selection != flow.selection
                    {
                        bench.clear();
                        emit(BridgeEvent::Bench(vec![]));
                    }
                    let reread = flow.verify_roster;
                    let mut temporary = select && flow.draft_read_failed;
                    // LCU identity and rank requests need only the verified local binding.
                    let (mut session, mut game) = poll_live(&phase, session, |path| {
                        if select {
                            return flow.verified_session.take();
                        }
                        prefetched.unwrap_or_else(|| c.read(path))
                            .inspect_err(|e| temporary = temporary_read(e.as_ref())).ok()
                    });
                    if select && let Some(selection) = game.as_mut()
                        && let Some(queue) = automation::draft_queue_id(selection, &draft_context.flow)
                    {
                        selection["queueId"] = queue.into();
                    }
                    let mut pick_at = poll_at;
                    let mut me = me;
                    if phase == "InProgress" && game.is_some() && poll_at.elapsed() >= SLOW_POLL {
                        pick_at = std::time::Instant::now();
                        let fresh = (|| -> Result<Option<Value>> {
                            if c.gameflow_phase()? != phase { return Ok(None); }
                            let identity = c.current_summoner()?;
                            if identity["puuid"] != id || !roster::consistent_ids(&identity, &id)
                                || !player_search::same_region(&identity, &region) {
                                return Ok(None);
                            }
                            let mut failure = None;
                            let platform = connection_platform(&launch_platform, |path| {
                                c.read(path).inspect_err(|e| failure = Some(temporary_read(e.as_ref()))).ok()
                            });
                            if !core_model::same_platform(&platform, &region) {
                                temporary = failure == Some(true) && lost_platform(&region, &platform);
                                return Ok(None);
                            }
                            me = identity;
                            let next = c.read("/lol-gameflow/v1/session")?;
                            Ok(current_game(&next).then_some(next))
                        })();
                        game = fresh.inspect_err(|e| temporary = temporary_read(e.as_ref())).ok().flatten();
                        session = session.filter(|s| s.expires_at > now());
                    }
                    let confirmed = if select {
                        flow.selection.as_ref().and_then(automation::Selection::game_id)
                            .or_else(|| automation::game_id(&Value::Null, &draft_context.flow))
                    } else {
                        game.as_ref().and_then(|g| automation::game_id(&Value::Null, g))
                    };
                    if let Some(game_id) = confirmed {
                        let mut current = settings.lock().unwrap();
                        if active.load(Ordering::Acquire) {
                            current.match_game = Some(game_id);
                        }
                    }
                    if retain_draft(temporary, !changed && was_ready && (!select || previous_selection == flow.selection)) {
                        // Do not publish a replacement frame or renew the pick proof.
                        // Flow blocked writes before returning the failed selection.
                        next.clone_from(&bench);
                        *bench_at.lock().unwrap() = None;
                        direct.lock().unwrap().bind(None);
                    } else {
                        if let Some(q) = game
                            .as_ref()
                            .and_then(|g| automation::queue_id(&Value::Null, g))
                        {
                            diag::emit(DiagEvent::Queue(q.into()));
                        }
                        let binding = game
                            .as_ref()
                            .and_then(|g| local_pick(&phase, g, &me, &region));
                        *pick_status.lock().unwrap() =
                            pick::status(&phase, game.as_ref(), binding.is_some());
                        if reread && !next.is_empty() {
                            next = flow.confirm_bench(game.as_ref());
                        }
                        if let Some(s) = session.or_else(|| {
                            (live_phase && cfg.history).then(|| SessionCache {
                                puuid: id.clone(),
                                platform_id: region.clone(),
                                ..Default::default()
                            })
                        }) && let Some(game) = game.as_ref()
                            && active.load(Ordering::Acquire)
                        {
                            let (live, generation, _connection, frame, reset) = live_tick(
                                &shared,
                                c,
                                &s,
                                game,
                                &me,
                                &phase,
                                cfg.history,
                                &picks,
                                &active,
                                pick_at,
                                binding,
                            );
                            if select && game["benchEnabled"] == false {
                                next.clone_from(&bench);
                            }
                            if reset {
                                diag::emit(DiagEvent::Reset {
                                    reason: ResetReason::Roster,
                                    changed_connection: false,
                                });
                            }
                            {
                                let mut st = shared.lock().unwrap();
                                if st.generation == generation && st.roster_view.as_ref().is_some_and(|v| v.0 == frame) {
                                    st.pipeline = cfg.history.then(|| (s.clone(), cfg.clone(), active.clone()));
                                    emit(BridgeEvent::Live((live.clone(), frame)));
                                    if cfg.history {
                                        let _ = profile_sender.send((generation, Command::ProfileReady));
                                    }
                                }
                            }
                            if phase == "InProgress" && current_game(game) {
                                let sender = event_tx.clone();
                                recovery::request(&shared, &s, &live, &game["gameData"], move || {
                                    if let Some(tx) = sender.upgrade() {
                                        let _ = tx.send((generation, Command::GsmReady));
                                    }
                                });
                                if shared.lock().unwrap().gsm.awaiting_frame() {
                                    gsm_sample = Some((s.clone(), game.clone(), me.clone(), pick_at));
                                }
                            }
                            if notified_frame != Some(frame) {
                                notified_frame = Some(frame);
                                notify_live(&shared);
                            }
                        } else if matches!(phase.as_str(), "ChampSelect" | "InProgress") {
                            let event = local_frame(
                                &mut shared.lock().unwrap(),
                                &picks,
                                &active,
                                pick_at,
                                &id,
                                binding,
                            );
                            shared
                                .lock()
                                .unwrap()
                                .warn("实时阵容暂不可用，请检查连接与缓存状态");
                            emit(BridgeEvent::Live(event));
                        }
                        if select {
                            let mut at = bench_at.lock().unwrap();
                            if bench_read.elapsed() >= BENCH_TTL {
                                direct.lock().unwrap().bind(None);
                                next.clone_from(&bench);
                            }
                            // A stalled worker may have lost its lease even if IDs are unchanged.
                            if renew_bench(&mut at, bench_read, &next) || bench != next {
                                bench.clone_from(&next);
                                emit(BridgeEvent::Bench(bench.clone()));
                            }
                        }
                    }
                    if !cold {
                        refresh_session();
                    }
                }
                if !active.load(Ordering::Acquire) {
                    continue;
                }
                swap = None;
                if !online {
                    video.clear();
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
                let cached = db.load_valid_session_cache(now())
                    .inspect_err(|_| diag::report(ReadSource::SessionRead, ReadFailure::Storage)).ok().flatten();
                shared.lock().unwrap().sgp_until = cached
                    .as_ref()
                    .filter(|s| {
                        online
                            && account == s.puuid
                            && core_model::same_platform(&platform, &s.platform_id)
                            && !s.sgp_token.trim().is_empty()
                    })
                    .map_or(0, |s| s.expires_at);
                let manual = manual_sync.take();
                let connection = shared.lock().unwrap().connection;
                let mut submitted = false;
                if let Some(s) = &cached {
                    emit(BridgeEvent::Cached(s.platform_id.clone(), s.expires_at));
                }
                let manual_request = manual == Some(connection);
                let session = cached.or_else(|| (manual_request && online).then(|| SessionCache {
                    puuid: account.clone(), platform_id: platform.clone(), ..Default::default()
                }));
                if let Some(s) = session {
                    if cfg.archive
                        && online
                        && account == s.puuid
                        && core_model::same_platform(&platform, &s.platform_id)
                        && now() >= sync
                        && !shared.lock().unwrap().cooling_down()
                        && !shared.lock().unwrap().denied.contains(&s.puuid)
                        && jobs
                            .try_send(if manual_request { older::Work::Sync } else { older::Work::Auto }(history::Job {
                                active: active.clone(),
                                session: s.clone(),
                                player: s.puuid.clone(),
                                count: if manual_request { older::SIZE } else { older::RECENT_SIZE },
                                connection,
                                lease: None,
                                live: None,
                                persist: true,
                            }))
                            .is_ok()
                    {
                        submitted = true;
                        sync = now() + 60000;
                    }
                } else if !online {
                    emit(BridgeEvent::Offline);
                }
                if let Some(id) = manual && !submitted { finish_sync(&shared, id); }
                if !online {
                    emit(BridgeEvent::Mode(AppMode::Offline));
                }
                let start = std::time::Instant::now();
                let wait = if online && last == "InProgress" {
                    Duration::from_millis(750).saturating_sub(poll_at.elapsed())
                } else {
                    Duration::from_millis(if online && cfg.grab && last == "ChampSelect" {
                        100
                    } else if online && last == "ChampSelect" {
                        if !draft_context.owner.is_empty() && events.is_some() { 200 } else { 100 }
                    } else if online && matches!(last.as_str(), "ReadyCheck" | "Matchmaking") {
                        200
                    } else if online {
                        750
                    } else {
                        reconnect.delay_ms(start, was_ready, stage, incomplete)
                    })
                };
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
                        // Recheck leases against this poll's roster without advancing
                        // gameflow, automation or the original poll deadline.
                        Ok((generation, Command::GsmReady)) => {
                            if last == "InProgress" && active.load(Ordering::Acquire)
                                && let Some(c) = &client
                                && let Some((s, game, me, at)) = gsm_sample.take()
                                && shared.lock().unwrap().generation == generation
                                && s.puuid == account && core_model::same_platform(&platform, &s.platform_id)
                            {
                                let binding = local_pick(&last, &game, &me, &platform);
                                let (live, g, _, frame, _) = live_tick(&shared, c, &s, &game, &me,
                                    &last, cfg.history, &picks, &active, at, binding);
                                let st = shared.lock().unwrap();
                                if g == generation && st.roster_view.as_ref().is_some_and(|v| v.0 == frame) {
                                    emit(BridgeEvent::Live((live, frame)));
                                    if cfg.history {
                                        let _ = profile_sender.send((g, Command::ProfileReady));
                                    }
                                    drop(st);
                                    notified_frame = Some(frame);
                                    notify_live(&shared);
                                }
                            }
                            if std::time::Instant::now() < deadline { continue; }
                            break Err(mpsc::RecvTimeoutError::Timeout);
                        }
                        Ok((_, Command::RefreshLcu)) => {
                            if let Some(feed) = &events {
                                let update = feed.take();
                                if !draft_context.owner.is_empty() && update.preview(&draft_context).is_some() {
                                    // Keep the original automation deadline even under a burst.
                                    if std::time::Instant::now() < deadline { continue; }
                                }
                            }
                            break Err(mpsc::RecvTimeoutError::Timeout);
                        }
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
                    Ok((_, Command::SyncHistory)) => {
                        let st = shared.lock().unwrap();
                        if st.cooling_down() {
                            let connection = st.connection;
                            drop(st);
                            finish_sync(&shared, connection);
                        } else {
                            manual_sync = st.own_sync;
                            sync = 0;
                        }
                    }
                    Ok((stamp, cmd)) => match current_command(stamp, epoch, cmd) {
                        Some(cmd @ Command::Replay(..)) => replay_job = Some((stamp, cmd)),
                        Some(Command::ResumeAutomation(epoch)) => {
                            if epoch != resumed {
                                flow.cancel_pending(&last, &mut acted);
                                resumed = epoch;
                            }
                        }
                        Some(Command::Configure(v)) => {
                            shared.lock().unwrap().prefer_sgp = v.prefer_sgp;
                            if (cfg.history, cfg.archive) == (v.history, v.archive) {
                                // Resizing the sample does not revoke the roster or the loaded rows.
                                if v.history && v.count > cfg.count {
                                    shared.lock().unwrap().fetches.clear();
                                }
                            } else {
                                let mut state = shared.lock().unwrap();
                                let event = if cfg.history && !v.history && state.history_paused {
                                    state
                                        .roster_view
                                        .as_ref()
                                        .map(|(f, m, _)| (m.clone(), *f))
                                        .unwrap_or_default()
                                } else if cfg.history != v.history
                                    && (cfg.count, cfg.archive) == (v.count, v.archive)
                                {
                                    game_roster::toggle(&mut state, v.history)
                                } else {
                                    state.reset();
                                    Default::default()
                                };
                                state.history_paused = !v.history;
                                drop(state);
                                sync = 0;
                                emit(BridgeEvent::Live(event));
                            }
                            if v.history {
                                shared.lock().unwrap().enabling = false;
                            }
                            cfg = v;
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
    fn phase_reset_preserves_manual_lease_and_rotates_profile_client() {
        let shared = history::Shared::default();
        let client = LcuClient::new(LcuConfig {
            riot_client: None,
            platform_id: "HN1".into(),
            port: 4567,
            password: "fixture".into(),
        })
        .unwrap();
        assert!(bind_phase(&shared, "", "Lobby", "me", "HN1", &client));
        let old = shared.lock().unwrap().privacy.current().unwrap().clone();
        let since = std::time::Instant::now();
        assert!(bind_phase(
            &shared,
            "Lobby",
            "ChampSelect",
            "me",
            "HN1",
            &client
        ));
        let state = shared.lock().unwrap();
        assert!(state.privacy.manual_current(since, &old));
        assert!(!Arc::ptr_eq(&old, state.privacy.current().unwrap()));
    }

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
        for region in [
            "TENCENT_PREPBE",
            "CN_PBE",
            "TJ101",
            "NJ100",
            "GZ100",
            "CQ100",
            "BGP2",
        ] {
            assert!(sgp_base_url(region).is_some());
        }
        assert_eq!(
            sgp_base_url("PBE1").unwrap(),
            "https://usw2-red.pp.sgp.pvp.net"
        );
        assert_eq!(sgp_base_url("CN_PBE"), sgp_base_url("TENCENT_PBE"));
        assert!(!player_search::same_region(
            &serde_json::json!({"platformId":"TENCENT"}),
            "NA1"
        ));
        for id in ["EUN1", "ME1", "PBE", "TENCENT_PBE1", "unknown", "BGP1", "HN2", "TJ102"] {
            assert!(sgp_base_url(id).is_none());
        }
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
    for seconds in [6, 15] {
        *worker.commands.bench_at.lock().unwrap() = Some(std::time::Instant::now() - Duration::from_secs(seconds));
        assert!(worker.pending_events().next().is_none());
    }
    *worker.commands.bench_at.lock().unwrap() = Some(std::time::Instant::now() - BENCH_TTL);
    assert!(
        !worker.bench_fresh()
    );
    assert!(worker.pending_events().next().is_none());
    {
        let mut at = worker.commands.bench_at.lock().unwrap();
        *at = None;
        assert!(renew_bench(&mut at, std::time::Instant::now(), &[7]));
        assert!(!renew_bench(&mut at, std::time::Instant::now(), &[7]));
    }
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
        let modern = !game.1.is_empty() || !riot.1.is_empty();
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
            if modern { "" } else { display.1 },
            if modern { "" } else { legacy.1 },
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
                .any(|(name, _)| !name.is_empty() && !profile_source::visible(name)))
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

#[test]
fn draft_decimal_fields_are_display_only() {
    use serde_json::json;
    let s = json!({"localPlayerCellId":"0","gameId":"91","myTeam":[{"cellId":"0","puuid":"me","championId":"67"}],"benchChampions":[{"championId":"3"},null],"inventoryDraft":{"subsetChampionIds":["7","9"]}});
    let game = json!({"phase":"ChampSelect","gameData":{"gameId":"91","queueId":"2400"}});
    let d = verified_draft(None, &s, "me", |_| Some(game.clone())).unwrap();
    assert_eq!(
        (d.game, d.current, d.bench, d.cards),
        (91, 67, vec![3, 0], vec![7, 9])
    );
    assert_eq!(automation::bench_slots(&s), [0, 0]);
    assert!(verified_draft(None, &s, "other", |_| Some(game.clone())).is_none());
}

#[test]
fn draft_sources_and_revocation() {
    use serde_json::json;
    let mut s = json!({"localPlayerCellId":0,"gameId":91,"myTeam":[{"cellId":0,"puuid":"me","championId":11}],"benchChampions":[{"championId":3},null,{"championId":3}]});
    let flow = json!({"phase":"ChampSelect","gameData":{"gameId":91,"queue":{"id":2400}}});
    let d = verified_draft(None, &s, "me", |p| match p {
        "/lol-gameflow/v1/session" => Some(flow.clone()),
        "/lol-lobby-team-builder/champ-select/v1/subset-champion-list" => Some(json!([8, 9])),
        _ => panic!(),
    })
    .unwrap();
    assert_eq!(
        (d.current, d.bench, d.cards),
        (11, vec![3, 0, 3], vec![8, 9])
    );
    s["inventoryDraft"] = json!({"subsetChampionIds":[5,7,9]});
    assert_eq!(
        verified_draft(None, &s, "me", |p| {
            assert_eq!(p, "/lol-gameflow/v1/session");
            Some(flow.clone())
        })
        .unwrap()
        .cards,
        [5, 7, 9]
    );
    assert!(verified_draft(None, &s, "other", |_| panic!()).is_none());
    for (key, val) in [
        ("/phase", json!("InProgress")),
        ("/gameData/queue/id", json!(450)),
    ] {
        let mut invalid = flow.clone();
        *invalid.pointer_mut(key).unwrap() = val;
        assert!(verified_draft(None, &s, "me", |_| Some(invalid.clone())).is_none());
    }
    assert!(verified_draft(None, &s, "me", |_| None).is_none());
}

#[test]
fn draft_preserves_team_slots_across_swaps() {
    use serde_json::json;
    let mut s = json!({"localPlayerCellId":7,"gameId":19,"myTeam":[{"cellId":5,"championId":9},null,{"cellId":7,"puuid":"me","championId":9},{"cellId":8,"championId":12},{"cellId":9}],"benchChampions":[null,{"championId":14}]});
    let read = |s: &Value| {
        verified_draft(None, s, "me", |_| {
            Some(json!({"phase":"ChampSelect","gameData":{"gameId":19,"queueId":2400}}))
        })
    };
    let d = read(&s).unwrap();
    assert_eq!(
        d.team,
        [(9, false), (0, false), (9, true), (12, false), (0, false)]
    );
    assert_eq!(d.bench, [0, 14]);
    s["myTeam"][2]["championId"] = json!(12);
    s["myTeam"][3]["championId"] = json!(9);
    assert_eq!(read(&s).unwrap().team[2], (12, true));
    s["myTeam"][1] = json!({"cellId":7});
    assert!(read(&s).is_none());
}

#[test]
fn final_draft_local_cell_zero_and_current_champion() {
    use serde_json::json;
    let mut s = json!({"queueId":2400, "gameId":0, "localPlayerCellId":0,
        "timer":{"phase":"FINALIZATION"}, "myTeam":[{"cellId":0,"championId":0}]});
    let get = |path: &str| match path {
        "/lol-gameflow/v1/session" => Some(json!({"phase":"ChampSelect","gameData":{"gameId":91}})),
        "/lol-champ-select/v1/current-champion" => Some(json!(777)),
        _ => panic!("unexpected {path}"),
    };
    let d = verified_draft(None, &s, "me", get).unwrap();
    assert_eq!((d.current, d.team), (777, vec![(777, true)]));
    s["myTeam"][0]["puuid"] = json!("other");
    assert!(verified_draft(None, &s, "me", get).is_none());
}

#[test]
fn draft_side_tracks_local_slot_and_late_fields() {
    use serde_json::json;
    let mut s = json!({"gameId":91,"localPlayerCellId":0,"allowSubsetChampionPicks":false,
        "myTeam":[{"cellId":5,"team":2},{"cellId":0,"puuid":"me","championId":777,"teamId":200}]});
    for (bench, mode, team, expected) in [
        (true, "KIWI", 0, None),
        (true, "KIWI", 1, Some(DraftSide::Blue)),
        (true, "ARAM", 2, Some(DraftSide::Red)),
        (false, "KIWI", 2, None),
        (true, "CLASSIC", 1, None),
        (true, "KIWI", 100, None),
    ] {
        s["benchEnabled"] = json!(bench);
        s["myTeam"][1]["team"] = json!(team);
        let d = verified_draft(None, &s, "me", |path| {
            assert_eq!(path, "/lol-gameflow/v1/session");
            Some(json!({"phase":"ChampSelect","map":{"gameMode":mode},"queueId":2400}))
        })
        .unwrap();
        assert_eq!(d.side, expected);
    }
}

#[test]
fn probe_grace_is_consecutive_and_never_masks_refusal() {
    let mut misses = 0;
    assert!(!keep_online(&mut misses, false, Stage::Timeout));
    for _ in 0..2 {
        assert!(keep_online(&mut misses, true, Stage::Timeout));
    }
    assert!(!keep_online(&mut misses, true, Stage::Ready));
    for _ in 0..2 {
        assert!(keep_online(&mut misses, true, Stage::Timeout));
    }
    assert!(!keep_online(&mut misses, true, Stage::Timeout));
    assert!(!keep_online(&mut misses, true, Stage::Refused));
    assert_eq!(LCU_TIMEOUT, Duration::from_secs(15));
}

#[test]
fn hex_draft_and_local_binding_keep_raw_queue() {
    use serde_json::json;
    for q in [2400, 2401, 2403, 2405, 2402, 2404, 450] {
        let s = json!({"localPlayerCellId":0,"queueId":q,"myTeam":[{"cellId":0,"puuid":"own","championId":7}],"allowSubsetChampionPicks":false});
        let flow = json!({"phase":"ChampSelect","gameId":"91","queueId":q});
        let expected = matches!(q, 2400 | 2401 | 2403 | 2405);
        assert_eq!(
            verified_draft(Some(flow), &s, "own", |_| panic!()).map(|d| d.game),
            expected.then_some(91)
        );
        let conflict =
            json!({"phase":"ChampSelect","gameId":91,"queueId":if q==2400 {2401}else{2400}});
        assert_eq!(verified_draft(Some(conflict), &s, "own", |_| panic!()).is_some(), expected);
        let mut g = json!({"phase":"InProgress","gameData":{"gameId":91,"queueId":q,"teamOne":[{"puuid":"own","championId":7}],"teamTwo":[]}});
        let me = json!({"puuid":"own"});
        assert_eq!(
            local_pick("InProgress", &g, &me, "HN1").map(|b| b.queue),
            expected.then_some(q)
        );
        g["gameData"]["teamOne"][0]["queueId"] = json!(if q == 2400 { 2401 } else { 2400 });
        assert!(local_pick("InProgress", &g, &me, "HN1").is_none());
    }
}

#[test]
fn dictionary_and_private_lobby_members() {
    use serde_json::json;
    let names = json!([{"id":"2405","name":" 模式 "},{"id":0,"name":"x"},{"id":5,"name":" "}]);
    assert_eq!(queue_names(&names).collect::<Vec<_>>(), [(2405, "模式")]);
    let me = json!({"puuid":"own","gameName":"Owner"});
    let mut v = json!({"localMember":me,"members":[me,{"puuid":"peer","summonerName":"Ally"},{"puuid":"secret","gameName":"Hidden","isPrivate":true},{"puuid":"away","gameName":"Away","platformId":"NA1"}]});
    let m = lobby_roster(&v, &me, "HN1").unwrap();
    assert_eq!(scope("own", &m).3, ["own", "peer"]);
    v["members"].as_array_mut().unwrap().remove(0);
    assert_eq!(scope("own", &lobby_roster(&v, &me, "HN1").unwrap()).3, ["peer"]);
    v["localMember"]["platformId"] = json!("NA1");
    assert!(lobby_roster(&v, &me, "HN1").is_none());
    v["localMember"] = me.clone();
    v["localMember"]["puuid"] = json!("peer");
    assert!(lobby_roster(&v, &me, "HN1").is_none());
}

#[test]
fn arena_placement_roundtrip() -> Result<()> {
    let raw = br#"{"gameId":17,"queueId":1700,"participants":[{"puuid":"a","teamId":100,"playerSubteamId":4,"placement":2,"win":true},{"puuid":"b","teamId":100,"playerSubteamId":5,"placement":1,"win":true}]}"#;
    let m = parse_sgp_match_json("KR", raw)?;
    assert_eq!(m.winning_team_id, 0);
    let mut db = Storage::open(":memory:")?;
    db.upsert_match(&m, Some(raw))?;
    let read = db.get_match_detail("KR", 17)?.unwrap();
    assert!(
        read.participants
            .iter()
            .any(|p| p.team_id == 4 && p.placement == Some(2))
    );
    Ok(())
}

#[test]
fn draft_placeholder_ids_and_optional_phase() {
    use serde_json::json;
    for queue in [0, -1] {
        let mut s = json!({"localPlayerCellId":0,"gameId":0,"queueId":-1,"queue":{"id":queue},
            "myTeam":[{"cellId":0,"puuid":"own","championId":7}],"allowSubsetChampionPicks":false});
        let flow = json!({"gameData":{"gameId":0,"queue":{"id":2400}}});
        let check = |s: &Value, flow: Value| {
            verified_draft(Some(flow), s, "own", |_| panic!()).map(|d| d.game)
        };
        assert_eq!(check(&s, flow.clone()), Some(0));
        s.as_object_mut().unwrap().remove("gameId");
        assert_eq!(check(&s, json!({"phase":null,"queueId":2400})), Some(0));
        s["gameId"] = json!(91);
        assert_eq!(check(&s, flow.clone()), Some(91));
        let other = json!({"gameData":{"gameId":92,"queue":{"id":2400}}});
        s["queueId"] = json!(450);
        assert_eq!(check(&s, other.clone()), Some(91));
        for id in [json!(0), json!(""), json!(null), json!("noise")] {
            s["gameId"] = id;
            assert_eq!(check(&s, other.clone()), Some(92));
        }
        s["queueId"] = json!(2400);
        let blocked = json!({"gameData":{"queue":{"id":450}}});
        assert_eq!(checked_draft(Some(blocked), &s, "own", |_| panic!()).err().as_deref(),
            Some("当前模式（队列 450）非海克斯大乱斗"));
        s["gameId"] = json!(91.0);
        s["queue"]["id"] = json!(2401);
        assert_eq!(check(&s, flow.clone()), Some(91));
        s["queue"]["id"] = json!(2400);
        s["gameId"] = json!(true);
        assert_eq!(check(&s, flow), Some(0));
    }
}

#[test]
fn optional_riot_client_credentials() {
    let base = "--app-port=123 --remoting-auth-token=local";
    for extra in ["", "--riotclient-app-port=0 --riotclient-auth-token=rc", "--riotclient-app-port=23"] {
        assert!(parse_client_args(&format!("{base} {extra}")).unwrap().riot_client.is_none());
    }
    let cfg = parse_client_args(&format!(r#"{base} "--riotclient-app-port=456" --riotclient-auth-token="rc=""#)).unwrap();
    assert_eq!(cfg.riot_client, Some((456, "rc=".into())));
}

#[test]
fn display_draft_modes_and_empty_ids() {
    use serde_json::json;
    for q in [0,2410,2450,3240,3270,3280,9999] {
        for empty in [json!(""),json!("-1"),json!("0"),Value::Null] {
            let mut s = json!({"phase":null,"localPlayerCellId":"0","myTeam":[{"cellId":0,"puuid":"me"}],
                "gameId":empty,"queueId":empty});
            let flow = json!({"phase":"","gameId":42,"queueId":q,"map":{"gameMode":if q==9999 || q==0 {"kiwi"}else{"ARAM"}}});
            for phase in [json!(""),Value::Null,json!("EndOfGame")] {
                s["phase"] = phase.clone();
                let d = verified_draft(Some(flow.clone()),&s,"me", |_| None);
                assert_eq!(d.map(|v|v.game), (phase!="EndOfGame").then_some(42));
            }
        }
    }
}
