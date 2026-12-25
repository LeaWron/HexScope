use super::{Details, MatchRecord, P};

// LeagueAkari v1.5.1 (14557723), analysis/player/{constants,scoring,single/summary}.
// Only score archived rows with explicit inputs. Never substitute normalized zeroes.
pub(super) fn score(m: &MatchRecord, p: &P, raw: &Details) -> Option<f64> {
    let row = raw.get(&p.puuid)?;
    let read = |id: &str, key: &str| {
        raw.get(id)?
            .get(key)
            .copied()
            .filter(|x| x.is_finite() && *x >= 0.)
    };
    let own = |key: &str| read(&p.puuid, key);
    let group = if matches!(m.queue_id, 1700 | 1710) {
        "playerSubteamId"
    } else {
        "teamId"
    };
    let id = own(group)?;
    if id <= 0. || raw.len() != m.participants.len() {
        return None;
    }
    let mut size = 0.;
    let mut sums = [0.; 5];
    for q in &m.participants {
        if read(&q.puuid, group)? != id {
            continue;
        }
        size += 1.;
        for (slot, key) in sums.iter_mut().zip([
            "totalDamageDealtToChampions",
            "totalDamageTaken",
            "goldEarned",
            "visionScore",
            "kills",
        ]) {
            *slot += read(&q.puuid, key)?;
        }
    }
    let seconds = own("gameLength")?;
    if seconds <= 0. || seconds as i64 != m.game_duration || size == 0. {
        return None;
    }
    let divisor = |n: f64| if n == 0. { 1. } else { n };
    let ramp = |x: f64, lo: f64, hi: f64| ((x - lo) / (hi - lo)).clamp(0., 1.);
    let relative = |key: &str, i: usize, limit: f64| -> Option<f64> {
        let ratio = own(key)? / divisor(sums[i]) * size;
        Some(if size == 1. {
            0.
        } else {
            ramp(ratio, 1., limit)
        })
    };
    let ka = own("kills")? + own("assists")?;
    let kda = ka / divisor(own("deaths")?);
    let cs = own("totalMinionsKilled")? + own("neutralMinionsKilled")?;
    let win = own("win")?;
    if win > 1. {
        return None;
    }
    let victory = if ["gameEndedInEarlySurrender", "teamEarlySurrendered"]
        .iter()
        .any(|k| row.get(*k) == Some(&1.))
    {
        0.
    } else {
        win
    };
    Some(
        ((kda - 2.).max(0.).sqrt() * 3. / 7.).min(1.)
            + victory
            + 3. * relative("totalDamageDealtToChampions", 0, 2.)?
            + 2. * relative("totalDamageTaken", 1, 2.)?
            + 2. * ramp(
                own("totalHeal")? / divisor(sums[1] / size),
                0.2,
                if size == 1. { 1. } else { 1.4 },
            )
            + 2. * ramp(cs * 60. / seconds, 5., 10.)
            + 2. * relative("goldEarned", 2, 1.5)?
            + 2. * ramp(ka / divisor(sums[4]), 0.3, 1.)
            + 2. * relative("visionScore", 3, 2.)?,
    )
}

// Each included column must be observed for every teammate.
const DIMENSIONS: [(&str, &str); 5] = [
    ("totalDamageDealtToChampions", "伤害"),
    ("totalDamageTaken", "承伤"),
    ("totalHeal", "治疗"),
    ("totalDamageShieldedOnTeammates", "队友护盾"),
    ("assists", "助攻"),
];

pub(super) fn explanation(mask: u32) -> String {
    if mask == 0 {
        return "Akari 满分17 · 伤害3，承伤、治疗、参团、经济、补刀、视野各2，胜利与KDA各1".into();
    }
    let names = DIMENSIONS
        .iter()
        .enumerate()
        .filter(|(i, _)| mask & (1 << i) != 0)
        .map(|(_, d)| d.1)
        .collect::<Vec<_>>()
        .join("、");
    format!("简评满分10 · {names}各自除以队内最高值，等权平均 × 10")
}

pub(super) fn comparable(m: &MatchRecord, p: &P, raw: &Details) -> Option<(f64, u32)> {
    let team: Vec<_> = m
        .participants
        .iter()
        .filter(|q| q.team_id == p.team_id)
        .collect();
    if team.len() < 2
        || p.team_id <= 0
        || matches!(m.queue_id, 1700 | 1710)
        || raw.len() != m.participants.len()
        || m.participants.iter().any(|q| {
            q.puuid.is_empty()
                || raw.get(&q.puuid).and_then(|r| r.get("teamId")) != Some(&(q.team_id as f64))
        })
    {
        return None;
    }
    if team
        .iter()
        .all(|q| score(m, q, raw).is_some_and(f64::is_finite))
    {
        // A victory flag alone is not evidence of play.
        if !team.iter().any(|q| {
            [
                "totalDamageDealtToChampions",
                "totalDamageTaken",
                "totalHeal",
                "kills",
                "assists",
                "visionScore",
                "totalMinionsKilled",
                "neutralMinionsKilled",
            ]
            .iter()
            .any(|key| raw[&q.puuid][*key] > 0.)
        }) {
            return None;
        }
        return Some((score(m, p, raw)?, 0));
    }
    let mut sum = 0.;
    let mut mask = 0u32;
    for (i, (key, _)) in DIMENSIONS.iter().enumerate() {
        let peak = team.iter().try_fold(0f64, |peak, q| {
            let n = raw[&q.puuid].get(*key)?;
            (n.is_finite() && *n >= 0.).then(|| peak.max(*n))
        });
        if let Some(max) = peak.filter(|n| *n > 0.) {
            mask |= 1 << i;
            sum += raw[&p.puuid][*key] / max;
        }
    }
    (mask.count_ones() >= 2).then(|| (sum * 10. / mask.count_ones() as f64, mask))
}
