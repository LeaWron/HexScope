// Compare overall Kit pick rates for the same card within one band.
use super::{Pick, title};
use core_model::{ChampionMeta, MetaSnapshot};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Cue {
    #[default]
    None,
    First,
    Reroll,
}
#[derive(Default, Clone, Copy)]
pub(super) struct Signals {
    pub phase: i8,
    pub round_delta: Option<f64>,
    pub combo: (f64, u64),
    pub linked: bool,
    pub gear: bool,
    pub conflict: bool,
}
impl Signals {
    fn support(self) -> i8 {
        if self.conflict {
            return -2;
        }
        self.phase + self.linked as i8 + self.gear as i8
    }
}

#[derive(Clone, Copy)]
struct Range {
    tier: u8,
    lower: f64,
    upper: f64,
}
#[derive(Default)]
pub(super) struct Profile(HashMap<i64, Range>);

impl Profile {
    pub(super) fn new(
        hero: &ChampionMeta,
        dict: &MetaSnapshot,
        stats: &MetaSnapshot,
        band: &str,
    ) -> Self {
        let mut profile = Self::default();
        if !crate::metaui::has_augment_stats(stats) || hero.games == 0 {
            return profile;
        }
        let rows = if band.is_empty() {
            &stats.champions
        } else if let Some(rows) = stats.bands.get(band) {
            rows
        } else {
            return profile;
        };
        let mut ids = HashSet::new();
        let duplicates: HashSet<_> = rows.iter().map(|r| r.id).filter(|id| !ids.insert(*id)).collect();
        if hero.id <= 0 || duplicates.contains(&hero.id) {
            return profile;
        }
        let mut totals = HashMap::<i64, (f64, usize)>::new();
        for other in rows {
            if other.id <= 0 || duplicates.contains(&other.id) {
                continue;
            }
            if other.id == hero.id || other.games == 0 {
                continue;
            }
            let Some(data) = super::super::kit(stats, band, other.id) else { continue };
            for a in &other.augments {
                if !a.low_sample && let Some(row) = super::super::native_card(data, a) {
                    let counter = totals.entry(a.id).or_default();
                    counter.0 += row.pick_rate;
                    counter.1 += 1;
                }
            }
        }
        let data = super::super::kit(stats, band, hero.id);
        for a in &hero.augments {
            if a.low_sample {
                continue;
            }
            // Equal weight per hero. Allow for Kit rounding to 0.01 percentage points.
            let relative = data.and_then(|x| super::super::native_card(x, a)).and_then(|row| {
                let &(sum, count) = totals.get(&a.id)?;
                let mean = sum / count as f64;
                (mean > 0.005).then(|| (
                    (row.pick_rate - 0.005) / (mean + 0.005),
                    (row.pick_rate + 0.005) / (mean - 0.005),
                ))
            });
            let (lower, upper) = relative.unwrap_or((0., f64::INFINITY));
            let entry = |s: &MetaSnapshot| {
                let mut it = s
                    .assets
                    .iter()
                    .filter(|x| x.id == a.id && x.icon.starts_with("augment/"));
                let row = it.next()?;
                let tier = match row.rarity.as_deref()? {
                    "silver" => 1,
                    "gold" => 2,
                    "prismatic" => 3,
                    _ => return None,
                };
                (it.next().is_none() && !row.name.trim().is_empty())
                    .then_some((row.name.clone(), tier))
            };
            let Some((name, tier)) = entry(stats) else {
                continue;
            };
            if entry(dict) != Some((name, tier)) || title(dict, a.id).is_none() {
                continue;
            }
            profile.0.insert(
                a.id,
                Range {
                    tier,
                    lower,
                    upper,
                },
            );
        }
        profile
    }
    pub(super) fn mark(&self, picks: &mut [Pick], signals: &[Signals]) {
        if !matches!(picks.len(), 3 | 4) || picks.len() != signals.len() {
            return;
        }
        let mut ids = HashSet::new();
        let ranges = picks
            .iter()
            .map(|p| {
                if p.games == 0 || !ids.insert(p.id) {
                    return None;
                }
                self.0.get(&p.id).copied()
            })
            .collect::<Option<Vec<_>>>();
        let Some(ranges) = ranges else { return };
        if !ranges.iter().all(|x| x.tier == ranges[0].tier) {
            return;
        }
        for (i, p) in picks.iter_mut().enumerate() {
            let others = || (0..ranges.len()).filter(|&j| i != j);
            let support = signals[i].support();
            let stronger = others().all(|j| support > signals[j].support());
            // A tie on mechanics can be resolved only by a clearly stronger
            // affinity than both the peer baseline and each tied alternative.
            let affinity = ranges[i].lower > 1.
                && others().all(|j| {
                    support > signals[j].support()
                        || (support == signals[j].support() && ranges[i].lower > ranges[j].upper)
                });
            let weak_fit = ranges[i].upper < 1.
                && others().all(|j| ranges[i].upper < ranges[j].lower)
                && others().any(|j| signals[j].support() >= 0 && ranges[j].lower > 1.);
            let mut why = None;
            if support >= 0 && ((support > 0 && stronger) || affinity) {
                p.cue = Cue::First;
                if !stronger || support == 0 {
                    why = Some("总选取率高于同分段其他英雄均值");
                }
            } else if support < 0 && others().any(|j| signals[j].support() >= 0) {
                p.cue = Cue::Reroll;
            } else if support == 0 && weak_fit && !signals[i].linked && !signals[i].gear {
                p.cue = Cue::Reroll;
                why = Some("总选取率低于同分段其他英雄均值");
            }
            if let Some(why) = why {
                if p.reason.is_empty() {
                    p.reason = why.into();
                } else {
                    p.reason = format!("{why} · {}", p.reason);
                }
            }
        }
    }
}

// Keep OCR slots intact. The prior contributes 200 games at the hero's mean.
pub(super) fn rank(hero: &ChampionMeta, picks: &mut [Pick], signals: &[Signals]) -> Vec<usize> {
    let mut scores = Vec::new();
    for (i, p) in picks.iter().enumerate() {
        let Some(a) = hero
            .augments
            .iter()
            .find(|a| a.id == p.id && p.games > 0 && (0.0..=100.).contains(&a.win_rate))
        else {
            continue;
        };
        let confidence = a.games as f64 / (a.games as f64 + 200.);
        let signal = signals[i];
        let overall = (a.win_rate - hero.win_rate) * confidence;
        let mut score = signal
            .round_delta
            .map_or(overall, |round| 0.4 * overall + 0.6 * round);
        let (sum, games) = signal.combo;
        if games > 0 {
            let weight = 0.3 * games as f64 / (games as f64 + 200.);
            score += weight * (sum / games as f64 - hero.win_rate - score);
        }
        scores.push((i, score));
    }
    scores.sort_by(|a, b| {
        signals[a.0]
            .conflict
            .cmp(&signals[b.0].conflict)
            .then_with(|| b.1.total_cmp(&a.1))
    });
    let mut order = Vec::new();
    for (r, &(i, score)) in scores.iter().enumerate() {
        order.push(i);
        picks[i].rank = r + 1;
        picks[i].recommendation = match r {
            _ if signals[i].conflict => "建议重随",
            0 => "首选",
            _ if scores[0].1 - score >= 6. => "建议重随",
            1 => "次选",
            _ => "可选",
        };
    }
    order.extend((0..picks.len()).filter(|&i| picks[i].rank == 0));
    order
}

#[cfg(test)]
mod tests {
    use super::super::Context;
    use super::*;
    use core_model::{Asset, AugmentMeta};
    fn data() -> (MetaSnapshot, MetaSnapshot) {
        let mut s = meta_data::sample();
        s.champions.truncate(2);
        s.patch_version = "16.24".into();
        s.assets.clear();
        for h in &mut s.champions {
            h.games = 10_000;
            h.augments.clear();
        }
        for (id, n, desc) in [
            (1388, "无限循环往复", "每次参与击杀获得技能急速"),
            (1004, "回归基本功", "封印终极技能"),
            (3055, "终极循环往复", "终极技能"),
            (1048, "珠光护手", "技能伤害可以暴击"),
            (1047, "关键暴击", "获得暴击几率"),
            (1068, "循环往复", "获得技能急速"),
        ] {
            s.assets.push(Asset {
                id,
                name: n.into(),
                description: desc.into(),
                rarity: Some("gold".into()),
                icon: "augment/test".into(),
                price: None,
                summary: String::new(),
            });
            for h in &mut s.champions {
                h.augments.push(AugmentMeta {
                    id,
                    games: 900,
                    low_sample: false,
                    win_rate: 40.,
                });
            }
        }
        let dict = MetaSnapshot {
            patch_version: "16.24.1".into(),
            assets: s.assets.clone(),
            ..Default::default()
        };
        (s, dict)
    }
    #[test]
    fn t_0300s_second_round_beats_engine_timing_bonus() {
        let (mut s, mut dict) = data();
        s.source = "aramkit".into();
        let h = &mut s.champions[0];
        h.games = 3_000_000;
        h.win_rate = 55.7;
        let kit = s
            .kit
            .bands
            .entry("all".into())
            .or_default()
            .entry(h.id)
            .or_default();
        for (id, name, tier, rank, rate, games, round_rank, round_rate, round_games) in [
            (1373, "缩小引擎", "B", 43, 56., 100_000, 52, 55.2, 21_000),
            (2132, "术士果汁盒", "A", 18, 58., 433_000, 24, 56.6, 91_000),
        ] {
            let mut asset = dict.assets[0].clone();
            asset.id = id;
            asset.name = name.into();
            asset.description = if id == 1373 {
                "参与击杀获得技能急速和移动速度，阵亡时损失".into()
            } else {
                String::new()
            };
            dict.assets.push(asset.clone());
            s.assets.push(asset);
            h.augments.push(AugmentMeta {
                id,
                games,
                win_rate: rate,
                low_sample: false,
            });
            let row = core_model::KitAugment {
                id,
                tier: tier.into(),
                rank,
                games,
                win_rate: rate,
                pick_rate: 5.,
            };
            kit.augments.push(row.clone());
            kit.stages
                .entry(2)
                .or_default()
                .push(core_model::KitAugment {
                    rank: round_rank,
                    games: round_games,
                    win_rate: round_rate,
                    ..row
                });
        }
        let result =
            Context::new(&s.champions[0], &dict, &s).advise(&[1373, 2132, 1068], &[], Some(2), None);
        assert!(result.picks[1].reason.contains("56.6"));
        assert_eq!(result.picks[0].label, "早期成长");
        assert_eq!(result.picks[1].rank, 1);
        assert_eq!(result.order[0], 1);
    }

    fn cues(
        s: &MetaSnapshot,
        d: &MetaSnapshot,
        ids: &[i64],
        held: &[i64],
        round: Option<u8>,
    ) -> Vec<Cue> {
        let c = Context::new(&s.champions[0], d, s);
        let result = c.advise(ids, held, round, None);
        assert_eq!(result.picks.iter().map(|p| p.id).collect::<Vec<_>>(), ids);
        result.picks.iter().map(|p| p.cue).collect()
    }
    #[test]
    fn round_ownership_and_conflict_change_marks() {
        let (s, d) = data();
        let ids = [1388, 1047, 1068];
        assert_eq!(cues(&s, &d, &ids, &[], None), [Cue::None; 3]);
        assert_eq!(
            cues(&s, &d, &ids, &[], Some(1)),
            [Cue::First, Cue::None, Cue::None]
        );
        assert_eq!(
            cues(&s, &d, &ids, &[], Some(4)),
            [Cue::Reroll, Cue::None, Cue::None]
        );
        assert_eq!(
            cues(&s, &d, &[3055, 1047, 1068, 1388], &[1004, 1048], Some(3)),
            [Cue::Reroll, Cue::First, Cue::None, Cue::None]
        );
        assert_eq!(cues(&s, &d, &ids, &[1047], Some(1)), [Cue::None; 3]);
        assert_eq!(
            cues(&s, &d, &[1388, 1047, 1047], &[], Some(1)),
            [Cue::None; 3]
        );
    }
    #[test]
    fn bands_rates_and_uncertainty() {
        let (mut s, d) = data();
        let ids = [1388, 1047, 1068];
        s.bands.insert("high".into(), s.champions.clone());
        let base = || [Cue::First, Cue::Reroll, Cue::None];
        s.champions[0].augments[0].games = 3200;
        s.champions[0].augments[4].games = 125;
        assert_eq!(cues(&s, &d, &ids, &[], None), [Cue::None; 3]);
        for h in &s.champions {
            let data = s.kit.bands.entry("all".into()).or_default().entry(h.id).or_default();
            for a in &h.augments {
                data.augments.push(core_model::KitAugment {
                    id: a.id,
                    games: a.games,
                    pick_rate: match (h.id == s.champions[0].id, a.id) {
                        (true, 1388) => 16.,
                        (true, 1047) => 2.,
                        _ => 9.,
                    },
                    ..Default::default()
                });
            }
        }
        assert_eq!(cues(&s, &d, &ids, &[], None), base());
        let mut partial = s.clone();
        for id in [0, 99999, 99999] {
            let mut extra = s.champions[1].clone();
            extra.id = id;
            partial.champions.push(extra);
        }
        assert_eq!(cues(&partial, &d, &ids, &[], None), base());
        for h in &mut s.champions {
            for a in &mut h.augments {
                a.win_rate = f64::NAN;
            }
            h.augments.reverse();
        }
        assert_eq!(cues(&s, &d, &ids, &[], None), base());
        let high = Context::new(&s.bands["high"][0], &d, &s);
        assert!(
            high.advise(&ids, &[], None, None)
                .picks
                .iter()
                .all(|p| p.cue == Cue::None)
        );
        for k in 0..5 {
            let (mut copy, mut dict) = (s.clone(), d.clone());
            match k {
                0 => dict.patch_version = "16.25".into(),
                1 => dict.assets[0].rarity = Some("silver".into()),
                2 => copy.champions[0].augments[0].low_sample = true,
                3 => dict.assets[0].name = "不同词条".into(),
                _ => copy.assets.clear(),
            }
            assert_eq!(cues(&copy, &dict, &ids, &[], None), [Cue::None; 3]);
        }
    }
}
