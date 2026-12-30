// Owned by Assist, never serialized. Each completed round has at most one
// contribution, even if the reader is restarted during the same game.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(in super::super) struct Rates {
    owner: String,
    patch: String,
    heroes: HashMap<(i64, bool), Arc<Mutex<Samples>>>,
}
type Samples = HashMap<(i64, usize), (HashSet<i64>, i64)>;

pub(in super::super) struct RateBook {
    custom: bool,
    game: i64,
    samples: Arc<Mutex<Samples>>,
}
impl Rates {
    pub(in super::super) fn bind(
        &mut self,
        owner: &str,
        patch: &str,
        queue: i64,
        hero: i64,
        game: i64,
    ) -> Option<RateBook> {
        if owner != self.owner || patch != self.patch {
            self.clear();
            self.owner = owner.to_owned();
            self.patch = patch.to_owned();
        }
        if owner.is_empty()
            || patch.is_empty()
            || !core_model::is_hex_assist_queue(queue)
            || hero <= 0
            || game <= 0
        {
            return None;
        }
        let custom = core_model::is_hex_custom_queue(queue);
        Some(RateBook {
            custom,
            game,
            samples: self.heroes.entry((hero, custom)).or_default().clone(),
        })
    }
    pub(in super::super) fn clear(&mut self) {
        for samples in self.heroes.values() {
            samples.lock().unwrap().clear();
        }
        *self = Self::default();
    }
}
impl RateBook {
    pub(super) fn complete(&self, slot: usize, seen: HashSet<i64>, id: i64) {
        if id > 0 && !seen.contains(&0) && seen.len() >= 3 && seen.contains(&id) {
            self.samples
                .lock()
                .unwrap()
                .entry((self.game, slot))
                .or_insert((seen, id));
        }
    }
    pub(super) fn correct(&self, old: &[i64], new: &[i64]) {
        let mut samples = self.samples.lock().unwrap();
        for (i, id) in old.iter().enumerate() {
            if Some(id) != new.get(i) {
                samples.remove(&(self.game, i));
            }
        }
    }
    pub(super) fn label(&self, id: i64) -> Option<String> {
        let samples = self.samples.lock().unwrap();
        let mut count = 0;
        let mut chosen = 0;
        for (seen, pick) in samples.values() {
            if seen.contains(&id) {
                count += 1;
                chosen += usize::from(*pick == id);
            }
        }
        (count > 0).then(|| {
            format!(
                "{}我选 {:.1}% ({chosen}/{count})",
                if self.custom { "自定义 · " } else { "" },
                chosen as f64 * 100. / count as f64
            )
        })
    }
}

#[test]
fn queue_pools_and_unknown_slots() {
    let mut rates = Rates::default();
    let bind = |rates: &mut Rates, q| rates.bind("owner", "16.24", q, 1, 10).unwrap();
    let regular = bind(&mut rates, 2410);
    regular.complete(0, [0, 1, 2].into(), 1);
    assert!(regular.label(1).is_none());
    regular.complete(0, [1, 2, 3].into(), 1);
    assert!(bind(&mut rates, 2450).label(1).is_some());
    for q in [3240, 3270, 3280] {
        assert!(bind(&mut rates, q).label(1).is_none());
    }
    bind(&mut rates, 3240).complete(0, [4, 5, 6].into(), 4);
    assert!(regular.label(4).is_none());
}
