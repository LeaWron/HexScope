//! Build one gameflow document for seats, identity sources, badges and combat.
use super::*;
use roster::{ordinary_id, plain_number};
use std::borrow::Cow;
const SIDES: [&str; 2] = ["teamOne", "teamTwo"];

pub(super) fn dual(queue: i64) -> bool {
    matches!(queue, 400 | 420 | 430 | 440 | 450 | 490 | 700) || pick::hex_display(queue)
}
pub(super) fn short(m: &MatchRecord) -> bool {
    dual(m.queue_id)
        && [100, 200]
            .iter()
            .any(|&t| m.participants.iter().filter(|p| p.team_id == t).count() < 5)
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
            || (p["puuid"].is_null() || p["puuid"] == "") && plain_number(p).is_some())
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
fn selections(d: &mut Value, region: &str, teams: [i64; 2], fill: bool) {
    let Some(picks) = d["playerChampionSelections"].as_array().cloned() else {
        return;
    };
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
                        && (uid(p).is_empty() || uid(q).is_empty() || uid(p) == uid(q))
                        && pick::number(&q["championId"]).unwrap_or_default() == 0
                        && pick::number(&p["championId"]).is_some_and(|v| v > 0)
                    {
                        q["championId"] = p["championId"].clone();
                    }
                }
            }
        } else if hits == 0 && fill {
            let side = match pick::team_key(p) {
                Some(t) => teams.iter().position(|v| *v == t),
                None if count(d, 0) == 5 => Some(1),
                None if count(d, 1) == 5 => Some(0),
                _ => None,
            };
            if let Some(i) = side
                && count(d, i) < 5
                && pick::consistent_team(p, teams[i])
            {
                push(d, i, p.clone());
            }
        }
    }
}
fn merge_gsm(d: &mut Value, game: &Value, region: &str, teams: [i64; 2], privacy: &privacy::Cache) {
    let mut gsm = game.clone();
    selections(&mut gsm, region, [100, 200], true);
    // A complete, unambiguous server roster also corrects stale side assignments.
    // Never replace an anonymous or withheld client slot by elimination.
    if (0..2).all(|i| count(&gsm, i) == 5)
        && rows(&gsm).all(|p| {
            ordinary_id(uid(p))
                && allowed(p, region)
                && !privacy.identity_stopped(uid(p))
                && rows(&gsm).filter(|q| same(p, q)).count() == 1
        })
        && rows(d).all(|p| {
            ordinary_id(uid(p)) && allowed(p, region) && rows(d).filter(|q| same(p, q)).count() == 1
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
                            .find(|q| uid(q) == uid(p))
                            .unwrap_or(p)
                            .clone();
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
            } else if count(d, dest) < 5 {
                push(d, dest, p.clone());
            }
        }
    }
}
fn subteam(row: &Value) -> Option<i64> {
    ["playerSubteamId", "subteamId", "subTeamId"]
        .iter()
        .find_map(|k| pick::number(&row[*k]).filter(|n| *n > 0))
}
fn group_arena(data: &mut Value) {
    let mut groups = std::collections::HashMap::<i64, Vec<Option<i64>>>::new();
    let group = |row: &Value| pick::strict_number(&row["teamParticipantId"]).filter(|n| *n > 0);
    for p in rows(data) {
        if let Some(id) = group(p) {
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
                && let Some(id) = group(row)
                && let Some(pair) = groups.get(&id)
                && pair.len() == 2
            {
                row["playerSubteamId"] = pair.iter().flatten().next().copied().unwrap_or(id).into();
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
                if let Some(group) = data[side].as_array_mut() {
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
    let dual = dual(queue) && pick::sides(d).len() == 2 && !rows(d).any(|p| subteam(p).is_some());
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
    if !dual
        || cached.is_some_and(|(gsm, _)| {
            pick::sides(gsm).len() > 2 || rows(gsm).any(|p| subteam(p).is_some())
        })
    {
        if let Some((gsm, privacy)) = cached {
            merge_multi(&mut doc.to_mut()["gameData"], gsm, region, privacy);
        }
        if d["playerChampionSelections"].is_array() {
            selections(&mut doc.to_mut()["gameData"], region, [100, 200], false);
        }
        if arena {
            group_arena(&mut doc.to_mut()["gameData"]);
        }
        return doc;
    }
    let mut teams = [100, 200];
    if d["teamOne"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|p| pick::team_key(p) == Some(200))
        || d["teamTwo"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| pick::team_key(p) == Some(100))
    {
        teams.reverse();
    }
    if let Some((st, id)) = context {
        if let Some((gsm, privacy)) = cached {
            merge_gsm(&mut doc.to_mut()["gameData"], gsm, region, teams, privacy);
        }
        if let Some(allies) = st.privacy.allies(id, region, game)
            && let Some(i) = SIDES.iter().position(|k| {
                doc["gameData"][*k]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|r| uid(r) == id && allowed(r, region))
            })
        {
            for a in allies {
                let data = &doc["gameData"];
                if count(data, i) >= 5 {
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
        selections(&mut doc.to_mut()["gameData"], region, teams, dual);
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
        let base = self.base(&s.platform_id)?;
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
    if !(st.prefer_sgp || short(m))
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
        let gap = combat::missing(&m, &data);
        assert_eq!(gap.len(), 1);
        assert_eq!(gap[0].display_name, "Player5#ABC");
        v["gameData"]["playerChampionSelections"] = json!([row]);
        let doc = prepare(&v, "HN1", None);
        let (m, seats) = roster::parse_live("HN1", &doc, false, Some(&me));
        assert!(combat::missing(&m, &data).is_empty());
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
                request(&shared, &s, &full, || panic!());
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
            request(&shared, &s, &m, move || tx.send(()).unwrap());
            request(&shared, &s, &m, || panic!());
            let result = rx.recv_timeout(Duration::from_secs(5));
            assert_eq!(result.is_ok(), status == 200);
            request(&shared, &s, &m, || panic!());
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
                request(&shared, &renewed, &m, move || tx.send(()).unwrap());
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
