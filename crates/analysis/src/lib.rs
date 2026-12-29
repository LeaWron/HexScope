use core_model::MatchRecord;
use std::collections::{BTreeMap, BTreeSet};
type Group = BTreeSet<String>;
#[derive(Default)]
pub struct TeamUpGraph(BTreeMap<(String, i64, i64), Group>);
#[derive(Debug)]
pub struct CrossTeamEncounter {
    pub blue: String,
    pub red: String,
    pub games: usize,
}
pub fn remove_subsets(groups: &mut Vec<Group>) {
    let all = groups.clone();
    groups.retain(|g| !all.iter().any(|h| h.len() > g.len() && g.is_subset(h)))
}
struct UnionFind(Vec<usize>);
impl UnionFind {
    fn root(&mut self, i: usize) -> usize {
        if self.0[i] != i {
            self.0[i] = self.root(self.0[i])
        }
        self.0[i]
    }
    fn join(&mut self, i: usize, j: usize) {
        let a = self.root(i);
        self.0[a] = self.root(j)
    }
}
impl TeamUpGraph {
    pub fn add(&mut self, m: &MatchRecord) {
        if m.excluded_from_analysis() {
            return;
        }
        let key = core_model::canonical_platform_key(&m.platform_id);
        for p in m.participants.iter().filter(|p| !p.puuid.is_empty()) {
            self.0
                .entry((key.clone(), m.game_id, p.team_id))
                .or_default()
                .insert(p.puuid.clone());
        }
    }
    fn cluster(&self, key: &str, ids: &Group, min: usize) -> Vec<Group> {
        let ids: Vec<_> = ids.iter().collect();
        let mut uf = UnionFind((0..ids.len()).collect());
        for (i, a) in ids.iter().enumerate() {
            for (j, b) in ids.iter().enumerate().skip(i + 1) {
                let shared = self
                    .0
                    .iter()
                    .filter(|((region, _, _), team)| {
                        region == key && team.contains(*a) && team.contains(*b)
                    })
                    .take(min.max(1))
                    .count();
                if shared >= min.max(1) {
                    uf.join(i, j);
                }
            }
        }
        let mut result = BTreeMap::<usize, Group>::new();
        for (i, s) in ids.into_iter().enumerate() {
            result.entry(uf.root(i)).or_default().insert(s.clone());
        }
        result.into_values().filter(|g| g.len() > 1).collect()
    }
    pub fn infer(&self, m: &mut MatchRecord, min: usize) -> Vec<CrossTeamEncounter> {
        let key = core_model::canonical_platform_key(&m.platform_id);
        let mut teams = BTreeMap::<_, Group>::new();
        for p in &mut m.participants {
            p.premade_group_id = None;
            teams.entry(p.team_id).or_default().insert(p.puuid.clone());
        }
        for (&team, ids) in &teams {
            let side = match team {
                100 => "蓝".to_owned(),
                200 => "红".to_owned(),
                _ => format!("队{team}-"),
            };
            for (i, g) in self.cluster(&key, ids, min).iter().enumerate() {
                for p in &mut m.participants {
                    if p.team_id == team && g.contains(&p.puuid) {
                        p.premade_group_id = Some(format!("{side}{}", i + 1))
                    }
                }
            }
        }
        let mut games = BTreeMap::<_, Group>::new();
        for ((platform, id, _), team) in &self.0 {
            if platform != &key {
                continue;
            }
            games
                .entry((platform, id))
                .or_default()
                .extend(team.iter().cloned())
        }
        let mut cross = vec![];
        for (i, blue) in teams.values().enumerate() {
            for red in teams.values().skip(i + 1) {
                for a in blue {
                    for b in red {
                        if a == b {
                            continue;
                        }
                        let count = games
                            .values()
                            .filter(|g| g.contains(a) && g.contains(b))
                            .count();
                        if count >= min.max(1) {
                            cross.push(CrossTeamEncounter {
                                blue: a.clone(),
                                red: b.clone(),
                                games: count,
                            })
                        }
                    }
                }
            }
        }
        cross
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn game(id: i64, a: &str, b: &str) -> MatchRecord {
        let mut m = MatchRecord {
            game_id: id,
            ..Default::default()
        };
        for (team, s) in [(100, a), (200, b)] {
            for ch in s.chars() {
                m.participants.push(core_model::ParticipantRecord {
                    team_id: team,
                    puuid: ch.to_string(),
                    ..Default::default()
                })
            }
        }
        m
    }
    #[test]
    fn interrupted_game_contributes_no_pairs() {
        let mut g = TeamUpGraph::default();
        let mut m = game(1, "AB", "CD");
        m.participants[0].excluded_from_analysis = true;
        g.add(&m);
        assert!(g.0.is_empty());
    }
    #[test]
    fn both_teams_and_duplicates() {
        let mut g = TeamUpGraph::default();
        for i in 1..=2 {
            for _ in 0..2 {
                g.add(&game(i, "ABC", "DE"))
            }
        }
        let mut m = game(3, "ABCDE", "");
        g.infer(&mut m, 3);
        assert!(m.participants.iter().all(|p| p.premade_group_id.is_none()));
        g.infer(&mut m, 2);
        assert_eq!(
            m.participants
                .iter()
                .map(|p| p.premade_group_id.as_deref().unwrap())
                .collect::<Vec<_>>(),
            ["蓝1", "蓝1", "蓝1", "蓝2", "蓝2"]
        )
    }
    #[test]
    fn large_and_multiple_teams() {
        let mut graph = TeamUpGraph::default();
        let mut m = game(1, "AABCDEF", "GHIIJ");
        for p in &mut m.participants {
            if matches!(p.puuid.as_str(), "I" | "J") {
                p.team_id = 300;
            }
        }
        graph.add(&m);
        assert!(graph.infer(&mut m, 2).is_empty());
        assert!(m.participants.iter().all(|p| p.premade_group_id.is_none()));
        let cross = graph.infer(&mut m, 0);
        assert_eq!(cross.len(), 6 * 2 + 6 * 2 + 2 * 2);
        assert!(cross.iter().all(|c| c.games == 1));
        for p in &m.participants {
            assert_eq!(
                p.premade_group_id.as_deref(),
                Some(match p.team_id {
                    100 => "蓝1",
                    200 => "红1",
                    _ => "队300-1",
                })
            );
        }
    }
    #[test]
    fn overlap() {
        let mut g = TeamUpGraph::default();
        g.add(&game(1, "AB", ""));
        g.add(&game(2, "BC", ""));
        let mut m = game(3, "ABC", "");
        g.infer(&mut m, 1);
        assert!(
            m.participants
                .iter()
                .all(|p| p.premade_group_id.as_deref() == Some("蓝1"))
        )
    }
    #[test]
    fn collision() {
        let mut g = TeamUpGraph::default();
        g.add(&game(1, "AC", ""));
        g.add(&game(2, "A", "C"));
        let mut m = game(3, "AB", "C");
        assert_eq!(g.infer(&mut m, 2)[0].games, 2);
        assert!(m.participants.iter().all(|p| p.premade_group_id.is_none()))
    }

    #[test]
    fn encounters_are_platform_local() {
        let mut graph = TeamUpGraph::default();
        let mut m = game(3, "AB", "C");
        m.platform_id = "CN1".into();
        for region in ["CN1", "CN2", "DEMO"] {
            let mut past = game(1, "ABC", "");
            past.platform_id = region.into();
            graph.add(&past);
        }
        let cross = graph.infer(&mut m, 2);
        assert!(m.participants.iter().all(|p| p.premade_group_id.is_none()));
        assert!(cross.iter().all(|c| c.games <= 1));
        graph.infer(&mut m, 1);
        assert_eq!(m.participants[0].premade_group_id.as_deref(), Some("蓝1"));
    }
}
