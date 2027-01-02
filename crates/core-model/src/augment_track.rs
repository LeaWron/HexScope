use AugmentEventKind::*;
use AugmentTransformKind::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AugmentTransformKind {
    One,
    Random,
    All,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AugmentEventKind {
    #[default]
    Pick,
    Upgrade,
    TransmuteOne,
    TransmuteChaos,
    PandoraAll,
    LiveApiSync,
    ManualReplace,
    ManualTag,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AugmentEvent {
    pub seq: u32,
    pub game_time_secs: Option<f64>,
    pub recorded_at_ms: i64,
    pub kind: AugmentEventKind,
    pub source_id: Option<i64>,
    pub before: Vec<i64>,
    pub after: Vec<i64>,
    pub note: String,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AugmentTrack {
    pub platform_id: String,
    pub game_id: i64,
    pub puuid: String,
    pub champion_id: i64,
    pub events: Vec<AugmentEvent>,
    pub updated_at: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ResolvedChain {
    pub steps: Vec<i64>,
    pub kind: AugmentEventKind,
    pub inferred_at_settlement: bool,
    pub note: String,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GroupTransform {
    pub trigger_id: i64,
    pub kind: AugmentEventKind,
    pub before: Vec<i64>,
    pub after: Vec<i64>,
    pub note: String,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UnattributedTransform {
    pub trigger_id: Option<i64>,
    pub kind: AugmentEventKind,
    pub before: Vec<i64>,
    pub after: Vec<i64>,
    pub note: String,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReconciledTrack {
    pub chains: Vec<ResolvedChain>,
    pub groups: Vec<GroupTransform>,
    pub unattributed: Vec<UnattributedTransform>,
    pub final_augments: Vec<i64>,
}
impl ReconciledTrack {
    pub fn has_changes(&self) -> bool {
        !self.chains.is_empty() || !self.groups.is_empty() || !self.unattributed.is_empty()
    }
    pub fn chain_for(&self, id: i64) -> Option<&ResolvedChain> {
        self.chains.iter().find(|c| c.steps.last() == Some(&id))
    }
    fn link(&mut self, a: i64, b: i64, e: &AugmentEvent, inferred: bool) {
        if let Some(c) = self.chains.iter_mut().find(|c| c.steps.last() == Some(&a)) {
            c.steps.push(b);
            c.inferred_at_settlement |= inferred;
            if !e.note.is_empty() {
                c.note.clone_from(&e.note);
            }
        } else {
            self.chains.push(ResolvedChain {
                steps: vec![a, b],
                kind: e.kind,
                inferred_at_settlement: inferred,
                note: e.note.clone(),
            });
        }
    }
}
fn difference(a: &[i64], b: &[i64]) -> Vec<i64> {
    a.iter()
        .copied()
        .filter(|x| *x > 0 && !b.contains(x))
        .collect()
}
pub fn reconcile_augment_track(
    track: &AugmentTrack,
    final_augments: &[i64],
    classify: impl Fn(i64) -> Option<AugmentTransformKind>,
) -> ReconciledTrack {
    let mut out = ReconciledTrack {
        final_augments: final_augments.to_vec(),
        ..Default::default()
    };
    let mut events = track.events.clone();
    events.sort_by_key(|e| e.seq);
    let mut held = Vec::new();
    let mut pending: Vec<(i64, AugmentTransformKind, AugmentEvent)> = vec![];
    for mut e in events {
        // A source-only pick is still evidence of a kept card.
        if e.kind == Pick
            && e.after.is_empty()
            && let Some(id) = e.source_id.filter(|id| *id > 0)
        {
            e.after.clone_from(&e.before);
            if !e.after.contains(&id) {
                e.after.push(id);
            }
        }
        let lost = difference(&e.before, &e.after);
        let gained = difference(&e.after, &e.before);
        for &id in &e.before {
            if id > 0 && !held.contains(&id) {
                held.push(id)
            }
        }
        let source = e.source_id.filter(|x| *x > 0).or_else(|| {
            if e.kind == Pick {
                gained.last().copied()
            } else {
                (lost.len() == 1).then(|| lost[0])
            }
        });
        let mode = match e.kind {
            TransmuteChaos => Some(Random),
            PandoraAll => Some(All),
            TransmuteOne => Some(One),
            _ => source.and_then(&classify),
        };
        let trigger = source.zip(mode);
        if e.kind == ManualTag && trigger.is_none() {
            continue;
        }
        if let Some((id, k)) = trigger
            && lost.is_empty()
            && (gained.is_empty() || gained.contains(&id))
        {
            if !pending.iter().any(|t| t.0 == id) {
                if k == All && e.before.is_empty() {
                    e.before = difference(&held, &[id]);
                }
                e.source_id = Some(id);
                if e.kind == Pick {
                    e.kind = match k {
                        One => TransmuteOne,
                        Random => TransmuteChaos,
                        All => PandoraAll,
                    };
                }
                pending.push((id, k, e));
            }
            continue;
        }
        if e.kind == Pick && lost.is_empty() && mode.is_none() {
            for &id in &gained {
                if !held.contains(&id) {
                    held.push(id);
                }
            }
            continue;
        }
        held.retain(|x| !lost.contains(x));
        for &id in &e.after {
            if id > 0 && !held.contains(&id) {
                held.push(id)
            }
        }
        pending.retain(|t| !lost.contains(&t.0) && Some(t.0) != source);
        if let Some(k) = mode {
            let valid = source.is_some_and(|id| match k {
                Random => lost == [id] && (1..=2).contains(&gained.len()),
                One => lost == [id] && gained.len() == 1,
                All => {
                    !gained.is_empty()
                        && !lost.is_empty()
                        && (e.kind == PandoraAll || lost.contains(&id))
                        && lost.iter().all(|&x| x == id || classify(x).is_none())
                }
            });
            let before = if k == All {
                e.before.clone()
            } else {
                lost.clone()
            };
            if !valid {
                out.unattributed.push(UnattributedTransform {
                    trigger_id: source,
                    kind: e.kind,
                    before,
                    after: gained,
                    note: e.note,
                });
                continue;
            }
            if k != One {
                out.groups.push(GroupTransform {
                    trigger_id: source.unwrap(),
                    kind: e.kind,
                    before,
                    after: if k == All { e.after } else { gained },
                    note: e.note,
                });
                continue;
            }
        }
        let mut before = lost;
        if before.is_empty()
            && e.kind != Pick
            && let Some(id) = source
        {
            before.push(id);
        }
        if before.is_empty()
            || (gained.is_empty() && !before.iter().any(|&id| classify(id).is_some()))
        {
            continue;
        }
        if let ([a], [b]) = (before.as_slice(), gained.as_slice()) {
            out.link(*a, *b, &e, false);
            if let Some(k) = classify(*b)
                && !final_augments.contains(b)
                && !pending.iter().any(|t| t.0 == *b)
            {
                let next = AugmentEvent {
                    kind: match k {
                        One => TransmuteOne,
                        Random => TransmuteChaos,
                        All => PandoraAll,
                    },
                    source_id: Some(*b),
                    before: difference(&held, &[*b]),
                    ..Default::default()
                };
                pending.push((*b, k, next));
            }
            continue;
        }
        out.unattributed.push(UnattributedTransform {
            trigger_id: e.source_id,
            kind: e.kind,
            before,
            after: gained,
            note: e.note,
        });
    }
    // Only one outstanding trigger can explain a settlement difference.
    let unique = pending.len() == 1 && out.unattributed.is_empty();
    for (id, k, e) in pending {
        let before = if k == All { e.before.clone() } else { vec![id] };
        let kept = difference(&held, &before);
        let after = difference(final_augments, &kept);
        if unique && difference(&kept, final_augments).is_empty() && !after.contains(&id) {
            match (k, before.as_slice(), after.as_slice()) {
                (One | All, [a], [b]) => {
                    out.link(*a, *b, &e, true);
                    continue;
                }
                (Random, _, [_] | [_, _]) | (All, [_, _, ..], [_, ..])
                    if k != All || before.len() == after.len() =>
                {
                    out.groups.push(GroupTransform {
                        trigger_id: id,
                        kind: e.kind,
                        before,
                        after,
                        note: e.note,
                    });
                    continue;
                }
                _ => {}
            }
        }
        out.unattributed.push(UnattributedTransform {
            trigger_id: Some(id),
            kind: e.kind,
            before,
            after,
            note: e.note,
        });
    }
    if !final_augments.is_empty() {
        // Later replacements may consume a group result before settlement.
        let mut accounted = final_augments.to_vec();
        for c in &out.chains {
            if c.steps.last().is_some_and(|id| final_augments.contains(id)) {
                accounted.extend(&c.steps);
            }
        }
        let mut confirmed = Vec::new();
        for group in out.groups.drain(..).rev() {
            if group.after.iter().all(|id| accounted.contains(id)) {
                accounted.extend(&group.before);
                confirmed.push(group);
            } else {
                out.unattributed.push(UnattributedTransform {
                    trigger_id: Some(group.trigger_id),
                    kind: group.kind,
                    before: group.before,
                    after: group.after,
                    note: group.note,
                });
            }
        }
        out.groups = confirmed.into_iter().rev().collect();
        out.chains.retain(|c| {
            let last = *c.steps.last().unwrap();
            if final_augments.contains(&last) || out.groups.iter().any(|g| g.before.contains(&last))
            {
                return true;
            }
            out.unattributed.push(UnattributedTransform {
                trigger_id: c.steps.first().copied(),
                kind: c.kind,
                before: c.steps.clone(),
                after: vec![],
                note: c.note.clone(),
            });
            false
        });
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    fn run(rows: &[(AugmentEventKind, i64, &[i64], &[i64])], end: &[i64]) -> ReconciledTrack {
        let events = rows
            .iter()
            .map(|&(kind, id, b, a)| AugmentEvent {
                kind,
                source_id: Some(id),
                before: b.to_vec(),
                after: a.to_vec(),
                ..Default::default()
            })
            .collect();
        reconcile_augment_track(
            &AugmentTrack {
                events,
                ..Default::default()
            },
            end,
            |id| match id {
                1..=3 => Some(One),
                4 => Some(Random),
                5 => Some(All),
                _ => None,
            },
        )
    }
    #[test]
    fn single() {
        assert!(
            run(&[(Pick, 1, &[], &[1])], &[9])
                .chain_for(9)
                .unwrap()
                .inferred_at_settlement
        );
    }
    #[test]
    fn hops() {
        assert_eq!(
            run(
                &[
                    (TransmuteOne, 1, &[1], &[2]),
                    (LiveApiSync, 2, &[2], &[3]),
                    (ManualReplace, 3, &[3], &[9])
                ],
                &[9]
            )
            .chain_for(9)
            .unwrap()
            .steps,
            [1, 2, 3, 9]
        );
    }
    #[test]
    fn direct_sync_requires_unique_source_and_valid_count() {
        for after in [&[7, 8][..], &[7, 8, 9]] {
            let r = run(&[(LiveApiSync, 4, &[7, 4], after)], after);
            assert_eq!(r.groups[0].after, after[1..]);
            assert!(r.chains.is_empty() && r.unattributed.is_empty());
        }
        for (id, before, after) in [
            (4, &[7, 4][..], &[7, 8, 9, 10][..]),
            (4, &[1, 4], &[8]),
            (1, &[1, 7], &[8]),
            (1, &[1], &[8, 9]),
            (5, &[5, 4], &[8]),
            (5, &[5, 7], &[]),
        ] {
            let r = run(&[(LiveApiSync, id, before, after)], after);
            assert_eq!(r.unattributed.len(), 1);
            assert!(r.groups.is_empty() && r.chains.is_empty());
        }
    }
    #[test]
    fn chaos() {
        assert_eq!(
            run(&[(Pick, 4, &[7], &[7, 4])], &[7, 8, 9]).groups[0].after,
            [8, 9]
        );
    }
    #[test]
    fn pandora() {
        let r = run(&[(PandoraAll, 5, &[6, 7], &[8, 9])], &[8, 9]);
        assert!(r.chains.is_empty());
        assert_eq!(r.groups[0].before, [6, 7]);
    }
    #[test]
    fn inferred_last_hop_and_kept_pick() {
        let r = run(
            &[(Pick, 7, &[], &[]), (TransmuteOne, 1, &[1], &[2])],
            &[7, 9],
        );
        let c = r.chain_for(9).unwrap();
        assert!(c.inferred_at_settlement);
        assert_eq!(c.steps, [1, 2, 9]);
    }
    #[test]
    fn contradictions() {
        for r in [
            run(&[(Pick, 7, &[], &[]), (Pick, 1, &[], &[])], &[9]),
            run(&[(PandoraAll, 5, &[6, 7], &[8, 9])], &[8, 10]),
            run(&[(ManualReplace, 7, &[7], &[8])], &[9]),
        ] {
            assert!(!r.unattributed.is_empty() && r.groups.is_empty() && r.chains.is_empty());
        }
    }
    #[test]
    fn ambiguous() {
        let r = run(&[(Pick, 1, &[], &[]), (Pick, 4, &[], &[])], &[8, 9]);
        assert_eq!(r.unattributed.len(), 2);
        assert!(r.chains.is_empty() && r.groups.is_empty());
    }
}
