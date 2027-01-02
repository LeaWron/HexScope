use core_model::{AugmentEvent, AugmentEventKind as EventKind, AugmentTrack};
pub(super) struct Journal {
    db: storage::Storage,
    track: AugmentTrack,
    cache: crate::TrackCache,
}
impl Journal {
    pub(super) fn open(
        path: &str,
        m: &core_model::MatchRecord,
        owner: &str,
        hero: i64,
        cache: crate::TrackCache,
    ) -> storage::Result<Self> {
        let db = storage::Storage::open(path)?;
        let platform_id = core_model::canonical_platform_key(&m.platform_id);
        let track = db
            .get_augment_track(&platform_id, m.game_id, owner)?
            .filter(|t| t.champion_id == hero)
            .unwrap_or_else(|| AugmentTrack {
                platform_id,
                game_id: m.game_id,
                puuid: owner.into(),
                champion_id: hero,
                ..Default::default()
            });
        Ok(Self { db, track, cache })
    }
    fn save(&mut self) {
        let t = &mut self.track;
        t.updated_at = chrono::Utc::now().timestamp_millis();
        if let Err(e) = self.db.upsert_augment_track(t) {
            eprintln!("保存质变记录失败：{e}");
        }
        self.cache.lock().unwrap().insert(
            (t.platform_id.clone(), t.game_id, t.puuid.clone()),
            t.clone(),
        );
    }
}
impl Session {
    pub(super) fn restore_track(&mut self, j: Journal, d: &MetaSnapshot) {
        if let Some(last) = j
            .track
            .events
            .iter()
            .rev()
            .find(|e| e.kind != EventKind::ManualTag)
        {
            self.current.held = last.after.clone();
            self.current.transform_pending = self
                .current
                .held
                .last()
                .is_some_and(|&id| pick::kind(d, id).is_some());
            self.current.mage = resolve(d, "大法师").filter(|id| self.current.held.contains(id));
        }
        self.journal = Some(j);
    }
    fn rollback_track(&mut self, index: usize) {
        if let Some(j) = &mut self.journal {
            j.track.events.truncate(index);
            j.save();
        }
    }
    fn tag_track(&mut self, index: usize, note: &str) {
        if let Some(j) = &mut self.journal
            && let Some(event) = j.track.events.get_mut(index)
        {
            event.note = note.into();
            let mut tag = event.clone();
            tag.kind = EventKind::ManualTag;
            tag.source_id = None;
            tag.before.clear();
            tag.after.clear();
            tag.seq = j.track.events.len() as u32 + 1;
            tag.recorded_at_ms = chrono::Utc::now().timestamp_millis();
            j.track.events.push(tag);
            j.save();
        }
    }
    fn sync_held(&mut self, d: &MetaSnapshot, ids: Vec<i64>) {
        if ids == self.current.held {
            return;
        }
        let mut next = self.current.clone();
        next.transform_pending = ids.last().is_some_and(|&id| pick::kind(d, id).is_some());
        next.mage = resolve(d, "大法师").filter(|id| ids.contains(id));
        next.held = ids;
        self.rollback = None;
        self.provisional = None;
        self.clicks = Default::default();
        self.change(next, "本局强化同步".into(), true, false);
        self.record_change(d, false, false);
    }
    fn record_change(&mut self, d: &MetaSnapshot, manual: bool, clicked: bool) {
        use EventKind::*;
        let Some(j) = &mut self.journal else { return };
        let before = self.history.last().unwrap().before.held.clone();
        let after = self.current.held.clone();
        let lost: Vec<_> = before
            .iter()
            .copied()
            .filter(|id| !after.contains(id))
            .collect();
        let source_id = match lost.as_slice() {
            [] if clicked => after.iter().copied().find(|id| !before.contains(id)),
            [id] => Some(*id),
            _ => {
                let mut triggers = lost
                    .iter()
                    .copied()
                    .filter(|&id| pick::kind(d, id).is_some());
                triggers.next().filter(|_| triggers.next().is_none())
            }
        };
        let kind = if manual {
            ManualReplace
        } else if !clicked {
            LiveApiSync
        } else {
            match source_id.and_then(|id| pick::kind(d, id)) {
                Some(pick::Transform::One(_)) => TransmuteOne,
                Some(pick::Transform::Random) => TransmuteChaos,
                Some(pick::Transform::All) => PandoraAll,
                None if lost.is_empty() => Pick,
                None => Upgrade,
            }
        };
        j.track.events.push(AugmentEvent {
            seq: j.track.events.len() as u32 + 1,
            recorded_at_ms: chrono::Utc::now().timestamp_millis(),
            game_time_secs: self.inventory.review.map(|v| v.0),
            kind,
            source_id,
            before,
            after,
            note: String::new(),
        });
        j.save();
    }
}

#[cfg(test)]
pub(crate) fn recorded_fixture(
    m: &core_model::MatchRecord,
    mode: i64,
) -> storage::Result<storage::Storage> {
    let p = &m.participants[0];
    let mut d = meta_data::dictionary();
    let base = d.assets[0].clone();
    d.assets = [1237, 1238, 1243, 12317, 991, 992, 993]
        .map(|id| core_model::Asset {
            id,
            icon: format!("augment/{id}"),
            name: format!("卡{id}"),
            summary: String::new(),
            ..base.clone()
        })
        .into();
    let j = Journal::open(":memory:", m, &p.puuid, p.champion_id, Default::default())?;
    let mut s = Session::default();
    s.restore_track(j, &d);
    assert!(s.apply_from(&d, vec![mode], false, true));
    let mut j = s.journal.take().unwrap();
    j.track =
        j.db.get_augment_track(&m.platform_id, m.game_id, &p.puuid)?
            .unwrap();
    let mut s = Session::default();
    s.restore_track(j, &d);
    assert_eq!(s.current.held, [mode]);
    match mode {
        1237 => {
            assert!(s.apply_from(&d, vec![1238], false, true));
            s.sync_held(&d, vec![991]);
            assert!(s.apply(&d, vec![993], true));
            s.undo();
            assert!(s.apply(&d, vec![992], true));
            s.tag_track(3, "质变");
        }
        1243 | 12317 => s.sync_held(&d, vec![991, 992]),
        1238 => assert!(s.apply_from(&d, vec![1238, 1243], false, true)),
        _ => {}
    }
    let j = s.journal.unwrap();
    assert_eq!(
        j.db.get_augment_track(&m.platform_id, m.game_id, &p.puuid)?
            .unwrap(),
        j.track
    );
    Ok(j.db)
}
