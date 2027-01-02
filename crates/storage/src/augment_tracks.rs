use super::*;
fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<AugmentTrack> {
    let events = serde_json::from_str(&row.get::<_, String>(4)?).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(AugmentTrack {
        platform_id: row.get(0)?,
        game_id: row.get(1)?,
        puuid: row.get(2)?,
        champion_id: row.get(3)?,
        events,
        updated_at: row.get(5)?,
    })
}
impl Storage {
    pub fn upsert_augment_track(&self, t: &AugmentTrack) -> Result<()> {
        self.0.execute("INSERT INTO augment_tracks(platform_id,game_id,puuid,champion_id,events_json,updated_at)
VALUES(?,?,?,?,?,?) ON CONFLICT(platform_id,game_id,puuid) DO UPDATE SET champion_id=excluded.champion_id,events_json=excluded.events_json,updated_at=excluded.updated_at",
params![canonical_platform_key(&t.platform_id),t.game_id,t.puuid,t.champion_id,serde_json::to_string(&t.events)?,t.updated_at])?;
        Ok(())
    }
    pub fn get_augment_track(
        &self,
        platform_id: &str,
        game_id: i64,
        puuid: &str,
    ) -> Result<Option<AugmentTrack>> {
        Ok(self.0.query_row("SELECT platform_id,game_id,puuid,champion_id,events_json,updated_at FROM augment_tracks WHERE platform_id=? AND game_id=? AND puuid=?",params![canonical_platform_key(platform_id),game_id,puuid],decode).optional()?)
    }
    pub fn list_augment_tracks_for_matches(
        &self,
        keys: &[(String, i64)],
    ) -> Result<Vec<AugmentTrack>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let keys: Vec<_> = keys
            .iter()
            .map(|(p, g)| (canonical_platform_key(p), g))
            .collect();
        let mut stmt=self.0.prepare("SELECT platform_id,game_id,puuid,champion_id,events_json,updated_at FROM augment_tracks WHERE (platform_id,game_id) IN (SELECT json_extract(value,'$[0]'),json_extract(value,'$[1]') FROM json_each(?))")?;
        Ok(stmt
            .query_map([serde_json::to_string(&keys)?], decode)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn delete_augment_track(&self, platform_id: &str, game_id: i64, puuid: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM augment_tracks WHERE platform_id=? AND game_id=? AND puuid=?",
            params![canonical_platform_key(platform_id), game_id, puuid],
        )?;
        Ok(())
    }
}
#[test]
fn round_trip() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let mut t = AugmentTrack {
        platform_id: "HN1".into(),
        game_id: 7,
        puuid: "a".into(),
        ..Default::default()
    };
    db.upsert_augment_track(&t)?;
    t.events.push(Default::default());
    db.upsert_augment_track(&t)?;
    assert_eq!(db.get_augment_track("cn-hn1", 7, "a")?, Some(t.clone()));
    t.puuid = "b".into();
    db.upsert_augment_track(&t)?;
    assert_eq!(
        db.list_augment_tracks_for_matches(&[("Tencent_HN1".into(), 7), ("HN1".into(), 7)])?
            .len(),
        2
    );
    db.delete_augment_track("hn1", 7, "a")?;
    assert!(db.get_augment_track("HN1", 7, "a")?.is_none());
    Ok(())
}
