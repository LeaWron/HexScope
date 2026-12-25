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
        for p in &m.participants {
            self.0
                .entry((m.platform_id.clone(), m.game_id, p.team_id))
                .or_default()
                .insert(p.puuid.clone());
        }
    }
    fn cluster(&self, platform: &str, ids: &[String], min: usize) -> Vec<Group> {
        if ids.len() > 5 {
            return vec![];
        }
        let mut groups = vec![];
        for mask in 0usize..1 << ids.len() {
            if mask.count_ones() < 2 {
                continue;
            }
            let g: Group = ids
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, s)| s.clone())
                .collect();
            if self
                .0
                .iter()
                .filter(|((region, _, _), team)| region == platform && g.is_subset(team))
                .count()
                >= min.max(1)
            {
                groups.push(g)
            }
        }
        remove_subsets(&mut groups);
        let mut uf = UnionFind((0..ids.len()).collect());
        for g in groups {
            let mut indices = (0..ids.len()).filter(|&i| g.contains(&ids[i]));
            if let Some(first) = indices.next() {
                for i in indices {
                    uf.join(first, i)
                }
            }
        }
        let mut result = BTreeMap::<usize, Group>::new();
        for (i, s) in ids.iter().enumerate() {
            result.entry(uf.root(i)).or_default().insert(s.clone());
        }
        result.into_values().filter(|g| g.len() > 1).collect()
    }
    pub fn infer(&self, m: &mut MatchRecord, min: usize) -> Vec<CrossTeamEncounter> {
        for p in &mut m.participants {
            p.premade_group_id = None
        }
        let [blue, red] = [100, 200].map(|team| {
            m.participants
                .iter()
                .filter(|p| p.team_id == team)
                .map(|p| p.puuid.clone())
                .collect::<Vec<_>>()
        });
        for (side, ids) in [("蓝", &blue), ("红", &red)] {
            for (i, g) in self.cluster(&m.platform_id, ids, min).iter().enumerate() {
                for p in &mut m.participants {
                    if g.contains(&p.puuid) {
                        p.premade_group_id = Some(format!("{side}{}", i + 1))
                    }
                }
            }
        }
        let mut games = BTreeMap::<_, Group>::new();
        for ((platform, id, _), team) in &self.0 {
            if platform != &m.platform_id {
                continue;
            }
            games
                .entry((platform, id))
                .or_default()
                .extend(team.iter().cloned())
        }
        let mut cross = vec![];
        for a in &blue {
            for b in &red {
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
