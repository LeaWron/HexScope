//! Build one gameflow document for seats, identity sources, badges and combat.
use super::*;
use roster::{ordinary_id, plain_number};
use std::borrow::Cow;
const SIDES: [&str; 2] = ["teamOne", "teamTwo"];

const STANDARD_CAP: usize = 5;
pub(super) fn standard_cap(queue: i64) -> Option<usize> {
    matches!(queue, 400 | 420 | 430 | 440 | 450 | 490 | 700).then_some(STANDARD_CAP)
}
pub(super) fn dual(queue: i64) -> bool {
    standard_cap(queue).is_some() || pick::hex_display(queue)
}
fn per_team(v: &Value) -> Option<i64> {
    pick::strict_number(&v["queue"]["numPlayersPerTeam"]).filter(|n| (1..=32).contains(n))
}
fn total_players(v: &Value) -> Option<i64> {
    pick::strict_number(&v["maxNumPlayers"]).filter(|n| (1..=64).contains(n))
}
fn declared_cap(d: &Value, gsm: Option<&Value>, sides: usize) -> Option<usize> {
    let docs = || gsm.into_iter().chain([d]);
    if let Some(n) = docs().find_map(per_team) {
        return Some(n as usize);
    }
    docs()
        .filter_map(total_players)
        .map(|n| n as usize)
        .find(|n| sides > 0 && n % sides == 0 && n / sides <= 32)
        .map(|n| n / sides)
}
pub(super) fn combat_cap(
    st: &history::State,
    s: &SessionCache,
    m: &MatchRecord,
    d: &Value,
) -> Option<usize> {
    let gsm = st
        .gsm
        .game
        .as_ref()
        .filter(|_| st.gsm.matches(st, &s.puuid, &s.platform_id, m.game_id));
    let sides = roster_team_counts(m)
        .len()
        .max(if dual(m.queue_id) || count(d, 1) > 0 {
            2
        } else {
            1
        });
    declared_cap(d, gsm, sides)
}

fn expected_side_cap(d: &Value, gsm: Option<&Value>, queue: i64, sides: usize) -> Option<usize> {
    let docs = || gsm.into_iter().chain([d]);
    if let Some(n) = declared_cap(d, gsm, sides) {
        return Some(n);
    }
    if sides != 2 {
        return None;
    }
    let largest = docs()
        .flat_map(|v| [count(v, 0), count(v, 1)])
        .max()
        .unwrap_or(0);
    for v in docs() {
        let picks = v["playerChampionSelections"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let n = picks
            .iter()
            .filter(|p| {
                (ordinary_id(uid(p)) || plain_number(p).is_some())
                    && !game_roster::restricted(p)
                    && player_search::disclosed(p)
                    && picks.iter().filter(|q| same(p, q)).count() == 1
            })
            .count();
        if n >= 2 && n % 2 == 0 && n / 2 >= largest {
            return Some(n / 2);
        }
    }
    dual(queue).then_some(STANDARD_CAP.max(largest))
}
fn short(m: &MatchRecord, d: &Value) -> bool {
    let teams = roster_team_counts(m);
    let sides = teams.len().max(if dual(m.queue_id) { 2 } else { 1 });
    let cap = expected_side_cap(d, None, m.queue_id, sides);
    teams.len() < sides
        || teams
            .iter()
            .any(|t| t.seats != teams[0].seats || cap.is_some_and(|n| t.seats < n))
}
fn uid(row: &Value) -> &str {
    row["puuid"].as_str().unwrap_or_default()
}
fn allowed(row: &Value, region: &str) -> bool {
    !game_roster::restricted(row)
        && player_search::disclosed(row)
        && profile_source::local_region(row, region)
        && roster::consistent_ids(row, uid(row))
}
fn unpopulated_slot(row: &Value, region: &str) -> bool {
    roster::missing_puuid(&row["puuid"]) && allowed(row, region)
}

fn withheld_champion(group: &[Value], player: &Value, region: &str) -> bool {
    pick::number(&player["championId"]).is_some_and(|champ| champ > 0
        && group.iter().any(|q| pick::number(&q["championId"]) == Some(champ) && !allowed(q, region)))
}

fn fill_slot(group: &mut [Value], player: &Value, region: &str, fallback: bool) -> bool {
    let champ = pick::number(&player["championId"]).filter(|n| *n > 0);
    let mut hits = group.iter().enumerate().filter(|(_, q)| {
        champ.is_some() && pick::number(&q["championId"]) == champ && unpopulated_slot(q, region)
    }).map(|(i, _)| i);
    let index = match hits.next() {
        Some(i) if hits.next().is_none() => i,
        _ if fallback => {
            let Some(i) = group.iter().position(|q| {
                unpopulated_slot(q, region) && plain_number(q).is_none()
            }) else { return false };
            i
        }
        _ => return false,
    };
    let slot = &mut group[index];
    let mut replacement = player.clone();
    if champ.is_none() && slot.get("championId").is_some() {
        replacement["championId"] = slot["championId"].clone();
    }
    *slot = replacement;
    true
}

fn claims(row: &Value, id: &str) -> bool {
    ["puuid", "playerPuuid", "summonerPuuid", "obfuscatedPuuid"]
        .iter()
        .any(|k| row[*k] == id)
}
fn same(a: &Value, b: &Value) -> bool {
    ordinary_id(uid(a)) && claims(b, uid(a))
        || plain_number(a).is_some_and(|n| pick::number(&b["summonerId"]) == Some(n))
}
fn team(i: usize) -> i64 {
    (i as i64 + 1) * 100
}
fn rows(d: &Value) -> impl Iterator<Item = &Value> {
    pick::sides(d)
        .into_iter()
        .flat_map(|k| d[k].as_array().into_iter().flatten())
}
fn valid_candidate(p: &Value, region: &str) -> bool {
    allowed(p, region)
        && (ordinary_id(uid(p))
            || roster::missing_puuid(&p["puuid"]) && plain_number(p).is_some())
}
fn count(d: &Value, i: usize) -> usize {
    d[SIDES[i]].as_array().map_or(0, Vec::len)
}
fn push(d: &mut Value, i: usize, row: Value) {
    let side = &mut d[SIDES[i]];
    if side.is_null() {
        *side = Value::Array(vec![]);
    }
    if let Some(v) = side.as_array_mut() {
        v.push(row);
    }
}
fn selections(d: &mut Value, region: &str, teams: [i64; 2], sides: usize, cap: Option<usize>) {
    let Some(picks) = d["playerChampionSelections"].as_array().cloned() else {
        return;
    };
    let unique_gap = picks
        .iter()
        .filter(|p| {
            valid_candidate(p, region)
                && pick::team_key(p).is_none()
                && !rows(d).any(|q| same(p, q))
        })
        .count()
        == 1;
    for p in &picks {
        if !valid_candidate(p, region) || picks.iter().filter(|q| same(p, q)).count() != 1 {
            continue;
        }
        let hits = rows(d).filter(|q| same(p, q)).count();
        if hits == 1 {
            for (i, key) in SIDES.iter().enumerate() {
                for q in d[*key].as_array_mut().into_iter().flatten() {
                    if same(p, q)
                        && allowed(q, region)
                        && pick::consistent_team(p, teams[i])
                        && (roster::missing_puuid(&p["puuid"]) || roster::missing_puuid(&q["puuid"]) || uid(p) == uid(q))
                    {
                        if roster::missing_puuid(&q["puuid"]) && ordinary_id(uid(p)) {
                            q["puuid"] = p["puuid"].clone();
                        }
                        if pick::number(&q["championId"]).unwrap_or_default() == 0
                            && pick::number(&p["championId"]).is_some_and(|v| v > 0)
                        {
                            q["championId"] = p["championId"].clone();
                        }
                    }
                }
            }
        } else if hits == 0 && sides == 0 {
            // A subteam may share a gameflow array with several other teams.
            let Some(id) = pick::team_key(p) else {
                continue;
            };
            let members = rows(d).filter(|q| pick::team_key(q) == Some(id)).count();
            if members == 0 || cap.is_some_and(|n| members >= n) || !pick::consistent_team(p, id) {
                continue;
            }
            let keys: Vec<_> = pick::sides(d)
                .into_iter()
                .filter(|key| {
                    d[*key]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|q| pick::team_key(q) == Some(id))
                })
                .map(str::to_owned)
                .collect();
            if let [key] = keys.as_slice()
                && let Some(team) = d[key].as_array_mut()
            {
                team.push(p.clone());
            }
        } else if hits == 0 {
            let side = match pick::team_key(p) {
                Some(t) => teams.iter().position(|v| *v == t),
                None if sides == 2 && unique_gap && Some(count(d, 0)) == cap => Some(1),
                None if sides == 2 && unique_gap && Some(count(d, 1)) == cap => Some(0),
                _ => None,
            };
            if let Some(i) = side
                && (sides == 2 || count(d, i) > 0)
                && cap.is_none_or(|c| count(d, i) < c)
                && pick::consistent_team(p, teams[i])
            {
                push(d, i, p.clone());
            }
        }
    }
}
fn merge_gsm(
    d: &mut Value,
    game: &Value,
    region: &str,
    teams: [i64; 2],
    cap: Option<usize>,
    sides: usize,
    privacy: &privacy::Cache,
) {
    let mut gsm = game.clone();
    selections(&mut gsm, region, [100, 200], sides, cap);
    // A complete, unambiguous server roster also corrects stale side assignments.
    // Never replace an anonymous or withheld client slot by elimination.
    let n = count(&gsm, 0);
    if n > 0
        && count(&gsm, 1) == n
        && cap.map_or_else(|| rows(&gsm).count() >= rows(d).count(), |c| n == c)
        && SIDES.iter().enumerate().all(|(i, k)| {
            gsm[*k]
                .as_array()
                .into_iter()
                .flatten()
                .all(|p| pick::consistent_team(p, team(i)))
        })
        && rows(&gsm).all(|p| {
            ordinary_id(uid(p))
                && allowed(p, region)
                && !privacy.identity_stopped(uid(p))
                && rows(&gsm).filter(|q| same(p, q)).count() == 1
        })
        && rows(d).all(|p| {
            unpopulated_slot(p, region)
                || ordinary_id(uid(p)) && allowed(p, region) && rows(d).filter(|q| same(p, q)).count() == 1
        })
    {
        let previous: Vec<_> = rows(d).cloned().collect();
        for (i, key) in SIDES.iter().enumerate() {
            let dest = if teams[i] == 100 {
                "teamOne"
            } else {
                "teamTwo"
            };
            d[*key] = Value::Array(
                gsm[dest]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| {
                        let mut row = previous
                            .iter()
                            .find(|q| same(p, q) && (uid(q) == uid(p) || unpopulated_slot(q, region)))
                            .unwrap_or(p)
                            .clone();
                        row["puuid"] = p["puuid"].clone();
                        row["teamId"] = teams[i].into();
                        row
                    })
                    .collect(),
            );
        }
    }
    for (i, &key) in SIDES.iter().enumerate() {
        let Some(dest) = teams.iter().position(|&t| t == team(i)) else {
            continue;
        };
        for p in gsm[key].as_array().into_iter().flatten() {
            if !valid_candidate(p, region)
                || !ordinary_id(uid(p))
                || privacy.identity_stopped(uid(p))
                || !pick::consistent_team(p, team(i))
                || rows(&gsm).filter(|q| same(p, q)).count() != 1
            {
                continue;
            }
            if rows(d).any(|q| same(p, q)) {
                for q in d[SIDES[dest]].as_array_mut().into_iter().flatten() {
                    if same(p, q) && unpopulated_slot(q, region) {
                        q["puuid"] = p["puuid"].clone();
                    }
                    if uid(q) != uid(p) || !allowed(q, region) {
                        continue;
                    }
                    for k in ["championId", "teamParticipantId"] {
                        if pick::number(&p[k]).is_some_and(|n| n > 0) {
                            q[k] = p[k].clone();
                        }
                    }
                    if roster::checked_name(q, false) == Some(("", ""))
                        && let Some((name, tag)) = roster::checked_name(p, false)
                        && !name.is_empty()
                    {
                        q["gameName"] = name.into();
                        q["tagLine"] = tag.into();
                    }
                }
            } else {
                let full = cap.is_some_and(|c| count(d, dest) >= c);
                if let Some(group) = d[SIDES[dest]].as_array_mut()
                    && (withheld_champion(group, p, region) || fill_slot(group, p, region, full))
                {
                    continue;
                }
                if !full {
                    push(d, dest, p.clone());
                }
            }
        }
    }
}
fn subteam(row: &Value) -> Option<i64> {
    ["playerSubteamId", "subteamId", "subTeamId"]
        .iter()
        .find_map(|k| pick::number(&row[*k]).filter(|n| *n > 0))
}
fn group_id(row: &Value) -> Option<i64> {
    pick::strict_number(&row["teamParticipantId"]).filter(|n| *n > 0)
}
fn group_arena(data: &mut Value, cap: usize) {
    let mut groups = std::collections::HashMap::<i64, Vec<Option<i64>>>::new();
    for p in rows(data) {
        if let Some(id) = group_id(p) {
            groups.entry(id).or_default().push(subteam(p));
        }
    }
    for side in pick::sides(data)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    {
        for row in data[&side].as_array_mut().into_iter().flatten() {
            if subteam(row).is_none()
                && let Some(id) = group_id(row)
                && let Some(members) = groups.get(&id)
                && members.len() == cap
                && members
                    .iter()
                    .flatten()
                    .all(|v| Some(v) == members.iter().flatten().next())
            {
                row["playerSubteamId"] = members
                    .iter()
                    .flatten()
                    .next()
                    .copied()
                    .unwrap_or(id)
                    .into();
            }
        }
    }
}
fn merge_multi(data: &mut Value, gsm: &Value, region: &str, privacy: &privacy::Cache) {
    for side in pick::sides(gsm) {
        for player in gsm[side].as_array().into_iter().flatten() {
            if !ordinary_id(uid(player))
                || !allowed(player, region)
                || privacy.identity_stopped(uid(player))
                || rows(gsm).filter(|q| same(player, q)).count() != 1
            {
                continue;
            }
            if !rows(data).any(|q| same(player, q)) {
                if data[side].is_null() {
                    data[side] = Value::Array(Vec::new());
                }
                if let Some(group) = data[side].as_array_mut()
                    && !withheld_champion(group, player, region)
                    && !fill_slot(group, player, region, false)
                {
                    group.push(player.clone());
                }
            }
            let mut picks = gsm["playerChampionSelections"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| same(player, p));
            let selection = picks
                .next()
                .filter(|p| picks.next().is_none() && allowed(p, region));
            for key in pick::sides(data)
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
            {
                for row in data[&key].as_array_mut().into_iter().flatten() {
                    if same(player, row) && unpopulated_slot(row, region) {
                        row["puuid"] = player["puuid"].clone();
                    }
                    if uid(row) != uid(player) || !allowed(row, region) {
                        continue;
                    }
                    if let Some(team) = subteam(player).or_else(|| selection.and_then(subteam)) {
                        row["playerSubteamId"] = team.into();
                    }
                    for k in ["championId", "teamParticipantId"] {
                        if let Some(n) = std::iter::once(player)
                            .chain(selection)
                            .find_map(|p| pick::number(&p[k]).filter(|n| *n > 0))
                        {
                            row[k] = n.into();
                        }
                    }
                }
            }
        }
    }
}
pub(super) fn prepare<'a>(
    v: &'a Value,
    region: &str,
    context: Option<(&history::State, &str)>,
) -> Cow<'a, Value> {
    let d = &v["gameData"];
    let game = pick::number(&d["gameId"]).unwrap_or_default();
    if !current_game(v) || ![v, d].iter().all(|r| allowed(r, region)) {
        return Cow::Borrowed(v);
    }
    let queue = pick::queue(d).unwrap_or_default();

    let arena = core_model::is_arena_queue(queue);
    if game <= 0 && !arena {
        return Cow::Borrowed(v);
    }
    let mut doc = Cow::Borrowed(v);
    let cached = context.and_then(|(st, id)| {
        st.gsm
            .game
            .as_ref()
            .filter(|_| st.gsm.matches(st, id, region, game))
            .map(|gsm| (gsm, &st.privacy))
    });
    let gsm = cached.map(|(g, _)| g);
    let docs = || gsm.into_iter().chain([d]);
    let mut sides = if dual(queue) { 2 } else { 1 };
    let mut multi = arena;
    let per = docs().find_map(per_team);
    let total = docs().find_map(total_players);
    for v in docs() {
        let explicit = rows(v)
            .filter_map(subteam)
            .collect::<std::collections::HashSet<_>>();
        let arrays = pick::sides(v)
            .into_iter()
            .filter(|k| v[*k].as_array().is_some_and(|a| !a.is_empty()))
            .count();
        sides = sides.max(arrays).max(explicit.len());
        multi |= explicit.len() > 2 || pick::sides(v).len() > 2;
        let mut groups = std::collections::HashMap::new();
        for id in rows(v).filter_map(group_id) {
            *groups.entry(id).or_insert(0i64) += 1;
        }
        // Party IDs alone are ambiguous in a conventional two-side game.
        let partition = groups.len() > 2
            && !dual(queue)
            && match per {
                Some(size) => {
                    total.unwrap_or(rows(v).count() as i64) > size.saturating_mul(2)
                        && groups.values().all(|n| *n <= size)
                }
                None => total.is_some_and(|n| {
                    let size = n / groups.len() as i64;
                    // Without a declared team size, preserve ambiguous 3v3, 5v5 and 6v6 arrays.
                    (arrays != 2 || !matches!(n, 6 | 10 | 12))
                        && n % groups.len() as i64 == 0
                        && groups.values().all(|&count| count <= size)
                        && groups.values().any(|&count| count == size)
                }),
            };
        if groups.len() > 2 && (multi || partition) {
            sides = sides.max(groups.len());
            multi = true;
        }
    }

    let cap = if arena && sides <= 2 && per.is_none() {
        Some(2)
    } else {
        expected_side_cap(d, gsm, queue, sides)
    };
    if multi {
        if let Some((gsm, privacy)) = cached {
            merge_multi(&mut doc.to_mut()["gameData"], gsm, region, privacy);
        }
        let cap = cap.or(arena.then_some(2));
        if let Some(size) = cap {
            group_arena(&mut doc.to_mut()["gameData"], size);
        }
        if d["playerChampionSelections"].is_array() {
            selections(&mut doc.to_mut()["gameData"], region, [100, 200], 0, cap);
        }
        return doc;
    }
    // A stray subteam label would otherwise override the side in pick::team_key.
    if rows(d).any(|p| subteam(p).is_some()) {
        for key in SIDES {
            for p in doc.to_mut()["gameData"][key]
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                if let Some(row) = p.as_object_mut() {
                    for field in ["playerSubteamId", "subteamId", "subTeamId"] {
                        row.remove(field);
                    }
                }
            }
        }
    }
    let mut teams = [100, 200];
    if doc["gameData"]["teamOne"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|p| pick::team_key(p) == Some(200))
        || doc["gameData"]["teamTwo"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| pick::team_key(p) == Some(100))
    {
        teams.reverse();
    }
    if let Some((st, id)) = context {
        if let Some((gsm, privacy)) = cached {
            merge_gsm(
                &mut doc.to_mut()["gameData"],
                gsm,
                region,
                teams,
                cap,
                sides,
                privacy,
            );
        }
        if let Some(allies) = st.privacy.allies(id, region, game)
            && rows(&doc["gameData"]).filter(|r| claims(r, id)).count() == 1
            && let Some(i) = SIDES.iter().position(|k| {
                doc["gameData"][*k]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|r| uid(r) == id && allowed(r, region))
            })
            && doc["gameData"][SIDES[i]]
                .as_array()
                .into_iter()
                .flatten()
                .all(|p| pick::consistent_team(p, teams[i]))
        {
            for a in allies {
                let data = &doc["gameData"];
                if cap.is_some_and(|c| count(data, i) >= c) {
                    break;
                }
                if st.privacy.identity_stopped(&a.puuid) || rows(data).any(|r| claims(r, &a.puuid))
                {
                    continue;
                }
                let mut row = serde_json::json!({"puuid":a.puuid,"championId":a.champion_id});
                let mut picks = data["playerChampionSelections"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| uid(p) == a.puuid);
                if let Some(p) = picks.next() {
                    if !allowed(p, region)
                        || !pick::consistent_team(p, teams[i])
                        || picks.next().is_some()
                    {
                        continue;
                    }
                    if pick::number(&p["championId"]).is_some_and(|n| n > 0) {
                        row["championId"] = p["championId"].clone();
                    }
                }
                if a.identity == SeatIdentity::Public {
                    row["gameName"] = a.riot_name.clone().into();
                    row["tagLine"] = a.riot_tag.clone().into();
                }
                push(&mut doc.to_mut()["gameData"], i, row);
            }
        }
    }
    if d["playerChampionSelections"].is_array() {
        selections(&mut doc.to_mut()["gameData"], region, teams, sides, cap);
    }
    doc
}

#[derive(Default)]
pub(super) struct Gsm {
    key: Option<(u64, u64, String, String, i64)>,
    game: Option<Value>,
    busy: bool,
    unpublished: bool,
    retry_at: i64,
    failures: u32,
    fingerprints: std::collections::hash_map::RandomState,
    rejected: Option<u64>,
}
impl Gsm {
    pub(super) fn awaiting_frame(&mut self) -> bool {
        self.busy || std::mem::take(&mut self.unpublished)
    }
    fn matches(&self, st: &history::State, id: &str, region: &str, game: i64) -> bool {
        self.key.as_ref().is_some_and(|(c, g, o, r, n)| {
            *c == st.connection
                && *g == st.generation
                && o == id
                && core_model::same_platform(r, region)
                && *n == game
        })
    }
}
impl SgpClient {
    fn gsm(&self, game: i64) -> Result<Value> {
        let s = &self.session;
        let base = self.league_base(&s.platform_id)?;
        let sub = Self::sub_id(&s.platform_id);
        let url = format!("{base}/gsm/v1/ledge/region/{sub}/puuid/{}", s.puuid);
        let response = self.http.get(url).bearer_auth(&s.sgp_token).send()?;
        if response.status().as_u16() == 429 {
            return Err(history::RetryAt(history::retry_at(&response)).into());
        }
        let mut v: Value = response.error_for_status()?.json()?;
        let g = &mut v["game"];
        if pick::number(&g["id"]) != Some(game)
            || !allowed(g, &s.platform_id)
            || !rows(g).any(|p| uid(p) == s.puuid)
        {
            return Err("invalid GSM game".into());
        }
        Ok(g.take())
    }
}
pub(super) fn request(
    shared: &history::Shared,
    s: &SessionCache,
    m: &MatchRecord,
    data: &Value,
    wake: impl FnOnce() + Send + 'static,
) {
    if m.game_id <= 0
        || s.expires_at <= now()
        || s.sgp_token.trim().is_empty()
        || sgp_base_url(&s.platform_id).is_none()
        || !ordinary_id(&s.puuid)
    {
        return;
    }
    let mut st = shared.lock().unwrap();
    if !(st.prefer_sgp || short(m, data))
        || !st.scope.as_ref().is_some_and(|(o, r, g, _)| {
            o == &s.puuid && core_model::same_platform(r, &s.platform_id) && *g == m.game_id
        })
    {
        return;
    }
    if !st.gsm.matches(&st, &s.puuid, &s.platform_id, m.game_id) {
        st.gsm = Gsm {
            key: Some((
                st.connection,
                st.generation,
                s.puuid.clone(),
                s.platform_id.clone(),
                m.game_id,
            )),
            ..Default::default()
        };
    }
    if st.gsm.busy || st.gsm.game.is_some() || st.gsm.retry_at > now() {
        return;
    }
    use std::hash::BuildHasher;
    let credential = st.gsm.fingerprints.hash_one(&s.sgp_token);
    if st.gsm.rejected == Some(credential) {
        return;
    }
    st.gsm.rejected = None;
    st.gsm.busy = true;
    let shared = shared.clone();
    let session = s.clone();
    let game = m.game_id;
    let key = st.gsm.key.clone();
    #[cfg(test)]
    let port = SUMMARY_PORT.get();
    thread::spawn(move || {
        #[cfg(test)]
        SUMMARY_PORT.set(port);
        let result = SgpClient::new(session.clone()).and_then(|c| c.gsm(game));
        let mut st = shared.lock().unwrap();
        if !st.owner.as_ref().is_some_and(|(o, r)| {
            *o == session.puuid && core_model::same_platform(r, &session.platform_id)
        }) || !st.scope.as_ref().is_some_and(|(o, r, g, _)| {
            *o == session.puuid && core_model::same_platform(r, &session.platform_id) && *g == game
        }) || st.gsm.key != key
            || !st
                .gsm
                .matches(&st, &session.puuid, &session.platform_id, game)
        {
            return;
        }
        st.gsm.busy = false;
        match result {
            Ok(data) => {
                st.gsm.game = Some(data);
                st.gsm.unpublished = true;
                drop(st);
                wake();
            }
            Err(e) if history::denial(e.as_ref()).is_some() => {
                st.gsm.rejected = Some(credential);
                st.gsm.retry_at = 0;
                st.gsm.failures = 0;
            }
            Err(e) => {
                st.gsm.failures = st.gsm.failures.saturating_add(1);
                let delay = e
                    .downcast_ref::<history::RetryAt>()
                    .map(|t| {
                        t.0.saturating_duration_since(std::time::Instant::now())
                            .as_millis() as i64
                    })
                    .unwrap_or_else(|| 1000i64.saturating_mul(1i64 << st.gsm.failures.min(5)));
                st.gsm.retry_at = now() + delay;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    fn fixture() -> (Value, Value) {
        let row = |i| json!({"puuid":format!("user{i}"),"championId":i,"gameName":format!("Player{i}"),"tagLine":"ABC"});
        let a = (1..=5).map(row).collect::<Vec<_>>();
        let b = (6..=10).map(row).collect::<Vec<_>>();
        (
            json!({"phase":"InProgress","gameData":{"gameId":42,"queueId":2400,"teamOne":a,"teamTwo":b}}),
            row(1),
        )
    }
    const ZERO: &str = "00000000-0000-0000-0000-000000000000";

    #[test]
    fn beta4_loading_roster() {
        let (v, me) = fixture();
        let gsm = &v["gameData"];
        for flags in [json!({}), json!({"isHidden":true}), json!({"nameVisibilityType":"HIDDEN"})] {
            let mut game = v.clone();
            game["gameId"] = 0.into();
            let d = &mut game["gameData"];
            for side in SIDES {
                for row in d[side].as_array_mut().unwrap() {
                    *row = json!({"puuid":ZERO,"championId":row["championId"]});
                }
            }
            let restricted = flags != json!({});
            d["teamOne"][1].as_object_mut().unwrap().extend(flags.as_object().unwrap().clone());
            merge_gsm(d, gsm, "HN1", [100,200], Some(5), 2, &Default::default());
            let (live, seats) = roster::parse_prepared("HN1", &game, false, Some(&me));
            assert_eq!(seats.len(), 10);
            assert!(seats[0].is_self);
            for (i, p) in live.participants.iter().enumerate() {
                if restricted && i == 1 {
                    assert_eq!(game["gameData"]["teamOne"][1]["puuid"], ZERO);
                    assert!(p.puuid.is_empty());
                    assert_eq!(seats[i].identity, roster::SeatIdentity::Hidden);
                } else {
                    assert!(ordinary_id(&p.puuid));
                    assert_eq!(p.puuid, format!("user{}", i+1));
                    assert_eq!(p.team_id, if i < 5 {100} else {200});
                    assert_eq!(seats[i].identity, roster::SeatIdentity::Public);
                }
            }
        }
    }

    #[test]
    fn beta4_loading_numbers_and_selections() {
        let (mut game, mut me) = fixture();
        assert!(!roster::missing_puuid(&json!("000-00")));
        me["summonerId"] = 1.into();
        for i in 0..2 {
            game["gameData"]["teamOne"][i] = json!({"puuid":ZERO,"summonerId":i+1,"championId":i+1});
        }
        for placeholder in [json!(0), json!(""), json!("-1")] {
            game["gameId"] = placeholder;
            let (live, seats) = roster::parse_prepared("HN1", &game, false, Some(&me));
            assert!(seats[0].is_self);
            assert_eq!(roster::sources(&game, &live, &seats, &me).1.slots, vec![(1,100,2)]);
        }
        let d = &mut game["gameData"];
        d["playerChampionSelections"] = json!([{"puuid":"user2","summonerId":2,"championId":2}]);
        selections(d, "HN1", [100,200], 2, Some(5));
        assert_eq!(d["teamOne"][1]["puuid"], "user2");
    }

    #[test]
    fn beta4_multi_slots() {
        let mut data = json!({"teamOne":[{"puuid":ZERO,"summonerId":1},{"puuid":ZERO,"championId":2}]});
        let gsm = json!({"teamOne":[{"puuid":"user1","summonerId":1},{"puuid":"user2","championId":2}]});
        merge_multi(&mut data, &gsm, "HN1", &Default::default());
        assert_eq!(data["teamOne"], gsm["teamOne"]);
        data["teamOne"][1] = json!({"puuid":ZERO,"championId":2,"isHidden":true});
        let before = data.clone();
        merge_multi(&mut data, &gsm, "HN1", &Default::default());
        assert_eq!(data, before);
    }

    #[test]
    fn invalid_capacity_falls_back() {
        for n in [0, 33, i64::MAX] {
            let d = json!({"queue":{"numPlayersPerTeam":n},"maxNumPlayers":12});
            assert_eq!(expected_side_cap(&d, None, 9999, 2), Some(6));
        }
        for n in [0, 11, 66, i64::MAX - 1, i64::MAX] {
            let gsm = json!({"maxNumPlayers":n});
            assert_eq!(expected_side_cap(&json!({}), Some(&gsm), 9999, 2), None);
            assert_eq!(
                expected_side_cap(&json!({"maxNumPlayers":12}), Some(&gsm), 9999, 2),
                Some(6)
            );
        }
    }

    #[test]
    fn stray_subteam_preserves_six_per_side() {
        for queue in [2400, 9999] {
            let mut players = (0..12)
                .map(|i| json!({"puuid":format!("user{i}"),"teamParticipantId":1+i/3}))
                .collect::<Vec<_>>();
            players[0]["subteamId"] = json!(7);
            let v = json!({"gameData":{"gameId":42,"queueId":queue,"maxNumPlayers":12,"teamOne":players[..6],"teamTwo":players[6..]}});
            let m = roster::parse_live("HN1", &v, false, None).0;
            assert_eq!(m.participants.len(), 12);
            for (i, p) in m.participants.iter().enumerate() {
                assert_eq!(p.team_id, if i < 6 { 100 } else { 200 });
            }
        }
    }

    #[test]
    fn dynamic_capacity_sources() {
        let d = json!({"maxNumPlayers":18});
        for (n, sides, expected) in [(12, 2, 6), (6, 2, 3), (4, 1, 4), (18, 6, 3), (16, 8, 2)] {
            assert_eq!(
                expected_side_cap(&json!({"maxNumPlayers":n}), None, 9999, sides),
                Some(expected)
            );
        }
        assert_eq!(
            expected_side_cap(&d, Some(&json!({"queue":{"numPlayersPerTeam":4}})), 9999, 6),
            Some(4)
        );
        assert_eq!(expected_side_cap(&d, None, 9999, 4), None);
        assert_eq!(expected_side_cap(&json!({}), None, 9999, 2), None);
        let picks = (0..6)
            .map(|i| json!({"puuid":format!("user{i}")}))
            .collect::<Vec<_>>();
        assert_eq!(
            expected_side_cap(&json!({"playerChampionSelections":picks}), None, 9999, 2),
            Some(3)
        );
    }

    #[test]
    fn dynamic_recovery_paths() {
        for (size, sides) in [(6, 2), (3, 2), (4, 1)] {
            let row = |i| json!({"puuid":format!("user{i}"),"championId":i,"gameName":format!("Player{i}"),"teamParticipantId":1+(i-1)/2});
            let mut d = json!({"gameId":42,"queueId":9999,"maxNumPlayers":size*sides,
                "teamOne":(1..=size).map(row).collect::<Vec<_>>()});
            if sides == 2 {
                d["teamTwo"] = json!(((size + 1)..=2 * size).map(row).collect::<Vec<_>>());
            }
            if size == 3 {
                d["queue"]["numPlayersPerTeam"] = json!(size);
            }
            let full = d.clone();
            let me = row(1);
            let check = |doc: &Value| {
                let m = roster::parse_prepared("HN1", doc, false, Some(&me)).0;
                let teams = roster_team_counts(&m);
                assert_eq!(teams.len(), sides as usize, "{doc}");
                assert!(teams.iter().all(|t| t.seats == size as usize), "{doc}");
                assert!(!short(&m, &doc["gameData"]));
            };
            d["teamOne"].as_array_mut().unwrap().pop();
            let mut v = json!({"gameData":d});
            assert!(short(&roster::parse_live("HN1", &v, false, None).0, &d));
            let mut st = history::State::default();
            st.gsm.key = Some((0, 0, "user1".into(), "HN1".into(), 42));
            st.gsm.game = Some(full.clone());
            check(&prepare(&v, "HN1", Some((&st, "user1"))));
            st.gsm = Gsm::default();
            let draft = json!({"gameId":42,"queueId":9999,"myTeam":full["teamOne"]});
            let (m, seats) = roster::parse_live("HN1", &draft, true, Some(&me));
            st.privacy.remember_allies(&m, &seats, "user1");
            check(&prepare(&v, "HN1", Some((&st, "user1"))));
            let mut missing = row(size);
            if sides == 1 {
                missing["teamId"] = json!(100);
            }
            v["gameData"]["playerChampionSelections"] = json!([missing]);
            check(&prepare(&v, "HN1", None));
            v["gameData"]["queue"]["numPlayersPerTeam"] = json!(size);
            v["gameData"]["playerChampionSelections"] =
                json!([{"puuid":"extra","teamId":100},{"puuid":"another","teamId":100}]);
            check(&prepare(&v, "HN1", None));
        }
    }

    #[test]
    fn explicit_selections_respect_groups_and_unknown_capacity() {
        let mut v = json!({"gameData":{"gameId":42,"queueId":9999,"teamOne":[{"puuid":"user1"}],"teamTwo":[{"puuid":"user2"}],
            "playerChampionSelections":[{"puuid":"user3","teamId":200},{"puuid":"user4"},{"puuid":"user6"}]}});
        let doc = prepare(&v, "HN1", None);
        assert_eq!(count(&doc["gameData"], 1), 2);
        assert_eq!(doc["gameData"]["teamTwo"][1]["puuid"], "user3");
        let d = &mut v["gameData"];
        d["teamOne"] =
            json!([{"puuid":"user1","playerSubteamId":7},{"puuid":"user2","playerSubteamId":8}]);
        d["teamTwo"] = json!([{"puuid":"user3","playerSubteamId":9}]);
        d["queue"]["numPlayersPerTeam"] = json!(2);
        d["playerChampionSelections"] =
            json!([{"puuid":"user4","playerSubteamId":8},{"puuid":"user5","playerSubteamId":8}]);
        let m = roster::parse_live("HN1", &v, false, None).0;
        assert_eq!(
            roster_team_counts(&m)
                .iter()
                .map(|t| t.seats)
                .collect::<Vec<_>>(),
            [1, 2, 1]
        );
    }

    #[test]
    fn dynamic_groups_and_combat() {
        for key in ["playerSubteamId", "teamParticipantId"] {
            let players = (0..18)
                .map(|i| json!({"puuid":format!("user{i}"),"championId":1+i%3,(key):1+i/3}))
                .collect::<Vec<_>>();
            let v = json!({"gameData":{"gameId":42,"queueId":9999,"maxNumPlayers":18,"teamOne":players[..9],"teamTwo":players[9..]}});
            let m = roster::parse_live("HN1", &v, false, None).0;
            let t = roster_team_counts(&m);
            assert_eq!(t.len(), 6);
            assert!(
                t.iter()
                    .all(|s| s.seats == 3 && (1..=6).contains(&s.team_id))
            );
        }
        for (sides, size) in [(2, 6), (6, 3), (1, 4), (2, 3)] {
            let names = ["安妮", "奥拉夫", "加里奥", "崔斯特", "赵信", "厄加特"];
            let players=(0..sides*size).map(|i|json!({"teamId":if sides==2{(1+i/size)*100}else{1+i/size},
                "isBot":false,"riotId":format!("Player{i}#ABC"),"championName":names[i%size],"level":7})).collect::<Vec<_>>();
            let feed = json!({"activePlayer":{"riotId":"Player0#ABC"},"allPlayers":players});
            let data = combat::parse(&feed, "Player0#ABC").unwrap();
            let mut m = MatchRecord::default();
            for (i, p) in players.iter().enumerate() {
                m.participants.push(core_model::ParticipantRecord {
                    team_id: p["teamId"].as_i64().unwrap(),
                    champion_id: (1 + i % size) as i64,
                    ..Default::default()
                });
            }
            assert!(combat::missing(&m, &data, None).is_empty());
            let removed = m.participants.remove(size - 1);
            assert!(short(&m, &json!({"maxNumPlayers":size*sides})));
            let gaps = combat::missing(&m, &data, None);
            assert_eq!(gaps.len(), 1);
            assert_eq!(
                (gaps[0].team_id, gaps[0].champion_id),
                (removed.team_id, removed.champion_id)
            );
        }
    }

    #[test]
    fn arena_and_multi_side_gsm() {
        for queue in [1700, 1710] {
            let players=(0..16).map(|i|json!({"puuid":format!("user{i}"),"teamId":if i<8{100}else{200},"teamParticipantId":(i/2)+1})).collect::<Vec<_>>();
            let mut doc = json!({"gameData":{"gameId":42,"queueId":queue,"teamOne":players[..8],"teamTwo":players[8..]}});
            let live = roster::parse_live("HN1", &doc, false, None).0;
            assert_eq!(roster_team_counts(&live).len(), 8);
            assert!(
                live.participants
                    .chunks(2)
                    .all(|pair| pair[0].team_id == pair[1].team_id)
            );
            let mut gsm = doc["gameData"].clone();
            gsm["teamOne"][0]["subTeamId"] = json!(31);
            doc["gameData"]["teamTwo"].as_array_mut().unwrap().pop();
            let mut st = history::State::default();
            st.gsm.key = Some((0, 0, "user0".into(), "HN1".into(), 42));
            st.gsm.game = Some(gsm);
            let merged = prepare(&doc, "HN1", Some((&st, "user0")));
            let live = roster::parse_prepared("HN1", &merged, false, None).0;
            assert_eq!(live.participants.len(), 16);
            assert_eq!(roster_team_counts(&live).len(), 8);
            assert_eq!(live.participants[0].team_id, 31);
            assert_eq!(live.participants[1].team_id, 31);
        }
        let mut d = json!({"queueId":9999,"gameId":42});
        for (side, n) in [
            ("teamOne", 1),
            ("teamTwo", 2),
            ("teamThree", 3),
            ("teamFour", 4),
        ] {
            d[side] = json!([{"subteamId":n},{"playerSubteamId":n},{"subTeamId":n}]);
        }
        let live = roster::parse_live("HN1", &json!({"gameData":d}), false, None).0;
        assert_eq!(roster_team_counts(&live).len(), 4);
        assert_eq!(live.participants.len(), 12);
    }
    #[test]
    fn selections_and_handoff() {
        let (mut v, me) = fixture();
        let mut st = history::State::default();
        let d = &mut v["gameData"];
        let draft = json!({"gameId":42,"queueId":2400,"myTeam":d["teamOne"]});
        let (m, seats) = roster::parse_live("HN1", &draft, true, Some(&me));
        st.privacy.remember_allies(&m, &seats, "user1");
        d["teamOne"].as_array_mut().unwrap().pop();
        let doc = prepare(&v, "HN1", Some((&st, "user1")));
        let (m, _) = roster::parse_live("HN1", &doc, false, Some(&me));
        assert_eq!(m.participants.len(), 10);
        assert_eq!(m.participants[4].riot_name, "Player5");
        assert_eq!(m.participants[4].champion_id, 5);
        let d = &mut v["gameData"];
        d["teamOne"][1]["championId"] = 0.into();
        d["playerChampionSelections"] = json!([{"puuid":"user2","championId":2},{"puuid":"user5","championId":11},{"puuid":"hidden-x","isMasked":true}]);
        let (m, seats) = roster::parse_live("HN1", &v, false, Some(&me));
        assert_eq!(m.participants.len(), 10);
        assert_eq!(m.participants[1].champion_id, 2);
        assert_eq!(m.participants[4].champion_id, 11);
        assert_eq!(seats[4].identity, SeatIdentity::Pending);
        let doc = prepare(&v, "HN1", Some((&st, "user1")));
        assert_eq!(doc["gameData"]["teamOne"][4]["championId"], 11);
        st.privacy.retain_game("user1", "HN1", 43);
        assert!(st.privacy.allies("user1", "HN1", 42).is_none());
    }
    #[test]
    fn combat_with_and_without_fifth() {
        let (mut v, me) = fixture();
        let row = v["gameData"]["teamOne"]
            .as_array_mut()
            .unwrap()
            .pop()
            .unwrap();
        let mut st = history::State::default();
        st.owner = Some(("user1".into(), "HN1".into()));
        let feed = json!({"activePlayer":{"riotId":"Player1#ABC"},"allPlayers":[
{"team":"ORDER","riotId":"Player1#ABC","championName":"安妮","level":5,"isBot":false},
{"team":"ORDER","riotId":"Player5#ABC","championName":"赵信","level":7,"isBot":false}]});
        let data = combat::parse(&feed, "Player1#ABC").unwrap();
        let (m, _) = roster::parse_live("HN1", &v, false, Some(&me));
        let gap = combat::missing(&m, &data, None);
        assert_eq!(gap.len(), 1);
        assert_eq!(gap[0].display_name, "Player5#ABC");
        v["gameData"]["playerChampionSelections"] = json!([row]);
        let doc = prepare(&v, "HN1", None);
        let (m, seats) = roster::parse_live("HN1", &doc, false, Some(&me));
        assert!(combat::missing(&m, &data, None).is_empty());
        st.publish_roster(&m, seats);
        let result = combat::join(&st, &data, std::time::Instant::now(), &[false; 10]).unwrap();
        assert_eq!(result[4].as_ref().unwrap().level, Some(7));
    }
    #[test]
    fn gsm_priority_and_fallback() {
        for (prefer, gap, status) in [
            (true, None, 200),
            (false, Some("teamOne"), 200),
            (false, Some("teamTwo"), 200),
            (true, Some("teamOne"), 404),
            (true, None, 401),
            (true, None, 403),
            (true, None, 429),
        ] {
            let (mut v, me) = fixture();
            let mut gsm = v["gameData"].clone();
            gsm["id"] = 42.into();
            gsm["teamOne"][4]["championId"] = 0.into();
            gsm["playerChampionSelections"] = json!([{"puuid":"user5","championId":11}]);
            for i in [0, 4] {
                gsm["teamOne"][i]["teamParticipantId"] = 33.into();
            }
            let shared = history::Shared::default();
            let s = SessionCache {
                puuid: "user1".into(),
                platform_id: "HN1".into(),
                expires_at: now() + 60000,
                sgp_token: "fixture".into(),
                ..Default::default()
            };
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let prev = SUMMARY_PORT.replace(listener.local_addr().unwrap().port());
            let (full, seats) = roster::parse_live("HN1", &v, false, Some(&me));
            {
                let mut st = shared.lock().unwrap();
                st.owner = Some(("user1".into(), "HN1".into()));
                st.scope = Some(scope("user1", &full));
                st.prefer_sgp = prefer;
                if status == 404 {
                    st.privacy.remember_allies(&full, &seats, "user1");
                }
            }
            if !prefer {
                request(&shared, &s, &full, &v["gameData"], || panic!());
                assert!(shared.lock().unwrap().gsm.key.is_none());
            }
            if let Some(k) = gap {
                v["gameData"][k].as_array_mut().unwrap().pop();
            }
            let (m, _) = roster::parse_live("HN1", &v, false, Some(&me));
            let server = thread::spawn(move || {
                for (status, token) in [(status, "fixture")]
                    .into_iter()
                    .chain(matches!(status, 401 | 403).then_some((200, "renewed")))
                {
                    let (mut socket, _) = listener.accept().unwrap();
                    let mut buf = [0; 4096];
                    let n = socket.read(&mut buf).unwrap();
                    let text = String::from_utf8_lossy(&buf[..n]);
                    assert!(text.contains("GET /gsm/v1/ledge/region/HN1/puuid/user1 "));
                    assert!(
                        text.to_lowercase()
                            .contains(&format!("authorization: bearer {token}"))
                    );
                    let body = json!({"game":gsm}).to_string();
                    write!(
                    socket,
                    "HTTP/1.1 {status} Result\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
                }
            });
            let (tx, rx) = mpsc::channel();
            request(&shared, &s, &m, &v["gameData"], move || {
                tx.send(()).unwrap()
            });
            request(&shared, &s, &m, &v["gameData"], || panic!());
            let result = rx.recv_timeout(Duration::from_secs(5));
            assert_eq!(result.is_ok(), status == 200);
            request(&shared, &s, &m, &v["gameData"], || panic!());
            let st = shared.lock().unwrap();
            assert!(!st.gsm.busy);
            let doc = prepare(&v, "HN1", Some((&st, "user1")));
            let (out, _) = roster::parse_live("HN1", &doc, false, Some(&me));
            assert_eq!(out.participants.len(), 10);
            if status == 200 {
                assert_eq!(out.participants[4].champion_id, 11);
                assert!(out.participants[4].premade_group_id.is_some());
            } else if matches!(status, 401 | 403) {
                assert!(st.gsm.rejected.is_some());
                assert_eq!(st.gsm.retry_at, 0);
                drop(st);
                let renewed = SessionCache {
                    sgp_token: "renewed".into(),
                    ..s
                };
                let (tx, rx) = mpsc::channel();
                request(&shared, &renewed, &m, &v["gameData"], move || {
                    tx.send(()).unwrap()
                });
                rx.recv_timeout(Duration::from_secs(5)).unwrap();
                let st = shared.lock().unwrap();
                assert!(st.gsm.rejected.is_none());
                assert!(st.gsm.game.is_some());
            } else {
                assert!(st.gsm.retry_at > now());
            }
            server.join().unwrap();
            SUMMARY_PORT.set(prev);
        }
    }
}
