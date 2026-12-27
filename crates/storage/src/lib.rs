use core_model::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub struct Storage(Connection);
impl Storage {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let c = Connection::open(path)?;
        c.execute_batch(include_str!("schema.sql"))?;
        if !c.column_exists(None, "match_participants", "deep_json")? {
            c.execute_batch(
                "ALTER TABLE match_participants ADD COLUMN deep_json TEXT NOT NULL DEFAULT '{}'",
            )?;
        }
        Ok(Self(c))
    }

    fn read_match_participants(r: &rusqlite::Row) -> rusqlite::Result<ParticipantRecord> {
        let deep: serde_json::Value = serde_json::from_str(&r.get::<_, String>("deep_json")?)
            .map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    r.as_ref().column_index("deep_json").unwrap_or_default(),
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
        Ok(ParticipantRecord {
            solo_kills: deep["solo_kills"].as_i64().unwrap_or_default(),
            double_kills: deep["double_kills"].as_i64().unwrap_or_default(),
            triple_kills: deep["triple_kills"].as_i64().unwrap_or_default(),
            quadra_kills: deep["quadra_kills"].as_i64().unwrap_or_default(),
            penta_kills: deep["penta_kills"].as_i64().unwrap_or_default(),
            largest_critical_strike: deep["largest_critical_strike"].as_i64().unwrap_or_default(),
            snowballs_hit: deep["snowballs_hit"].as_i64().unwrap_or_default(),
            turret_kills: deep["turret_kills"].as_i64().unwrap_or_default(),
            kills_near_enemy_turret: deep["kills_near_enemy_turret"].as_i64().unwrap_or_default(),
            kills_under_own_turret: deep["kills_under_own_turret"].as_i64().unwrap_or_default(),
            spell1_casts: deep["spell1_casts"].as_i64().unwrap_or_default(),
            spell2_casts: deep["spell2_casts"].as_i64().unwrap_or_default(),
            spell3_casts: deep["spell3_casts"].as_i64().unwrap_or_default(),
            spell4_casts: deep["spell4_casts"].as_i64().unwrap_or_default(),
            effective_heal_and_shielding: deep["effective_heal_and_shielding"]
                .as_f64()
                .unwrap_or_default(),
            platform_id: r.get("platform_id")?,
            game_id: r.get("game_id")?,
            puuid: r.get("puuid")?,
            riot_name: r.get("riot_name")?,
            riot_tag: r.get("riot_tag")?,
            team_id: r.get("team_id")?,
            win: r.get("win")?,
            champion_id: r.get("champion_id")?,
            champion_level: r.get("champion_level")?,
            kills: r.get("kills")?,
            deaths: r.get("deaths")?,
            assists: r.get("assists")?,
            largest_multi_kill: r.get("largest_multi_kill")?,
            largest_killing_spree: r.get("largest_killing_spree")?,
            gold_earned: r.get("gold_earned")?,
            total_time_spent_dead: r.get("total_time_spent_dead")?,
            time_ccing_others: r.get("time_ccing_others")?,
            damage_dealt_to_turrets: r.get("damage_dealt_to_turrets")?,
            total_damage_dealt_to_champions: r.get("total_damage_dealt_to_champions")?,
            physical_damage_dealt_to_champions: r.get("physical_damage_dealt_to_champions")?,
            magic_damage_dealt_to_champions: r.get("magic_damage_dealt_to_champions")?,
            true_damage_dealt_to_champions: r.get("true_damage_dealt_to_champions")?,
            total_damage_taken: r.get("total_damage_taken")?,
            physical_damage_taken: r.get("physical_damage_taken")?,
            magic_damage_taken: r.get("magic_damage_taken")?,
            true_damage_taken: r.get("true_damage_taken")?,
            damage_self_mitigated: r.get("damage_self_mitigated")?,
            total_heal: r.get("total_heal")?,
            total_heals_on_teammates: r.get("total_heals_on_teammates")?,
            total_damage_shielded_on_teammates: r.get("total_damage_shielded_on_teammates")?,
            total_units_healed: r.get("total_units_healed")?,
            items: serde_json::from_str(&r.get::<_, String>("items_json")?).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    r.as_ref().column_index("items_json").unwrap_or_default(),
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            augments: serde_json::from_str(&r.get::<_, String>("augments_json")?).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    r.as_ref().column_index("augments_json").unwrap_or_default(),
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            spells: serde_json::from_str(&r.get::<_, String>("spells_json")?).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    r.as_ref().column_index("spells_json").unwrap_or_default(),
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            premade_group_id: r.get("premade_group_id")?,
        })
    }
    fn read_matches(r: &rusqlite::Row) -> rusqlite::Result<MatchRecord> {
        Ok(MatchRecord {
            game_id: r.get("game_id")?,
            platform_id: r.get("platform_id")?,
            queue_id: r.get("queue_id")?,
            game_version: r.get("game_version")?,
            game_creation: r.get("game_creation")?,
            game_duration: r.get("game_duration")?,
            winning_team_id: r.get("winning_team_id")?,
            source: r.get("source")?,
            archived_at: r.get("archived_at")?,
            participants: vec![],
        })
    }
    pub fn upsert_match(&mut self, v: &MatchRecord, raw: Option<&[u8]>) -> Result<()> {
        let compressed = raw.map(|b| zstd::encode_all(b, 3)).transpose()?;
        let tx = self.0.transaction()?;
        tx.execute("insert into matches(game_id,platform_id,queue_id,game_version,game_creation,game_duration,winning_team_id,source,archived_at,raw_zstd) values(?,?,?,?,?,?,?,?,?,?) on conflict(platform_id,game_id) do update set queue_id=excluded.queue_id,game_version=excluded.game_version,game_creation=excluded.game_creation,game_duration=excluded.game_duration,winning_team_id=excluded.winning_team_id,source=excluded.source,archived_at=excluded.archived_at,raw_zstd=coalesce(excluded.raw_zstd,matches.raw_zstd)",params![v.game_id,v.platform_id,v.queue_id,v.game_version,v.game_creation,v.game_duration,v.winning_team_id,v.source,v.archived_at,compressed])?;
        tx.execute(
            "delete from match_participants where platform_id=? and game_id=?",
            params![v.platform_id, v.game_id],
        )?;
        for p in &v.participants {
            tx.execute("insert or replace into match_participants(platform_id,game_id,puuid,riot_name,riot_tag,team_id,win,champion_id,champion_level,kills,deaths,assists,largest_multi_kill,largest_killing_spree,gold_earned,total_time_spent_dead,time_ccing_others,damage_dealt_to_turrets,total_damage_dealt_to_champions,physical_damage_dealt_to_champions,magic_damage_dealt_to_champions,true_damage_dealt_to_champions,total_damage_taken,physical_damage_taken,magic_damage_taken,true_damage_taken,damage_self_mitigated,total_heal,total_heals_on_teammates,total_damage_shielded_on_teammates,total_units_healed,items_json,augments_json,spells_json,premade_group_id,deep_json) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![v.platform_id,v.game_id,p.puuid,p.riot_name,p.riot_tag,p.team_id,p.win,p.champion_id,p.champion_level,p.kills,p.deaths,p.assists,p.largest_multi_kill,p.largest_killing_spree,p.gold_earned,p.total_time_spent_dead,p.time_ccing_others,p.damage_dealt_to_turrets,p.total_damage_dealt_to_champions,p.physical_damage_dealt_to_champions,p.magic_damage_dealt_to_champions,p.true_damage_dealt_to_champions,p.total_damage_taken,p.physical_damage_taken,p.magic_damage_taken,p.true_damage_taken,p.damage_self_mitigated,p.total_heal,p.total_heals_on_teammates,p.total_damage_shielded_on_teammates,p.total_units_healed,serde_json::to_string(&p.items)?,serde_json::to_string(&p.augments)?,serde_json::to_string(&p.spells)?,p.premade_group_id,serde_json::json!({"solo_kills":p.solo_kills,"double_kills":p.double_kills,"triple_kills":p.triple_kills,"quadra_kills":p.quadra_kills,"penta_kills":p.penta_kills,"largest_critical_strike":p.largest_critical_strike,"snowballs_hit":p.snowballs_hit,"turret_kills":p.turret_kills,"kills_near_enemy_turret":p.kills_near_enemy_turret,"kills_under_own_turret":p.kills_under_own_turret,"spell1_casts":p.spell1_casts,"spell2_casts":p.spell2_casts,"spell3_casts":p.spell3_casts,"spell4_casts":p.spell4_casts,"effective_heal_and_shielding":p.effective_heal_and_shielding}).to_string()])?;
        }
        tx.commit()?;
        Ok(())
    }
    fn read_players(r: &rusqlite::Row) -> rusqlite::Result<PlayerProfile> {
        Ok(PlayerProfile {
            puuid: r.get("puuid")?,
            riot_name: r.get("riot_name")?,
            riot_tag: r.get("riot_tag")?,
            profile_icon_id: r.get("profile_icon_id")?,
            note: r.get("note")?,
            tag: r.get("tag")?,
            encounter_count: r.get("encounter_count")?,
            last_seen_at: r.get("last_seen_at")?,
        })
    }
    pub fn upsert_player(&self, v: &PlayerProfile) -> Result<()> {
        self.0.execute("insert or replace into players(puuid,riot_name,riot_tag,profile_icon_id,note,tag,encounter_count,last_seen_at) values(?,?,?,?,?,?,?,?)",params![v.puuid,v.riot_name,v.riot_tag,v.profile_icon_id,v.note,v.tag,v.encounter_count,v.last_seen_at])?;
        Ok(())
    }
    fn read_session_cache(r: &rusqlite::Row) -> rusqlite::Result<SessionCache> {
        Ok(SessionCache {
            platform_id: r.get("platform_id")?,
            sgp_token: r.get("sgp_token")?,
            puuid: r.get("puuid")?,
            expires_at: r.get("expires_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
    pub fn save_session_cache(&self, v: &SessionCache) -> Result<()> {
        self.0.execute("insert or replace into session_cache(platform_id,sgp_token,puuid,expires_at,updated_at) values(?,?,?,?,?)",params![v.platform_id,v.sgp_token,v.puuid,v.expires_at,v.updated_at])?;
        Ok(())
    }
    pub fn list_matches(&self) -> Result<Vec<MatchRecord>> {
        Ok(self
            .0
            .prepare("select * from matches order by game_creation desc,game_id desc")?
            .query_map([], Self::read_matches)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn get_match_detail(&self, platform: &str, id: i64) -> Result<Option<MatchRecord>> {
        let mut m = self
            .0
            .query_row(
                "select * from matches where platform_id=? and game_id=?",
                (platform, id),
                Self::read_matches,
            )
            .optional()?;
        if let Some(v) = &mut m {
            v.participants=self.0.prepare("select * from match_participants where platform_id=? and game_id=? order by team_id,puuid")?.query_map((platform,id),Self::read_match_participants)?.collect::<rusqlite::Result<_>>()?;
        }
        Ok(m)
    }
    pub fn raw(&self, platform: &str, id: i64) -> Result<Option<Vec<u8>>> {
        let b: Option<Vec<u8>> = self
            .0
            .prepare_cached("select raw_zstd from matches where platform_id=? and game_id=?")?
            .query_row((platform, id), |r| r.get(0))
            .optional()?
            .flatten();
        Ok(b.map(|v| zstd::decode_all(&v[..])).transpose()?)
    }
    pub fn get_player(&self, id: &str) -> Result<Option<PlayerProfile>> {
        Ok(self
            .0
            .query_row(
                "select * from players where puuid=?",
                [id],
                Self::read_players,
            )
            .optional()?)
    }
    pub fn update_player_note_tag(&self, id: &str, note: &str, tag: &str) -> Result<usize> {
        Ok(self.0.execute(
            "update players set note=?,tag=? where puuid=?",
            (note, tag, id),
        )?)
    }
    pub fn save_meta_pair(&self, dict: &MetaSnapshot, stats: &MetaSnapshot) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        self.save_meta_snapshot(dict)?;
        self.save_meta_snapshot(stats)?;
        tx.commit()?;
        Ok(())
    }
    pub fn save_meta_snapshot(&self, m: &MetaSnapshot) -> Result<()> {
        let b = zstd::encode_all(&serde_json::to_vec(m)?[..], 3)?;
        self.0.execute(
            "insert or replace into meta_snapshots values(?,?,?,?)",
            params![m.patch_version, m.source, b, m.updated_at],
        )?;
        Ok(())
    }
    pub fn load_latest_meta_snapshot(&self, source: &str) -> Result<Option<MetaSnapshot>> {
        self.read_snapshot(source, None)
    }

    pub fn read_snapshot(&self, source: &str, patch: Option<&str>) -> Result<Option<MetaSnapshot>> {
        // A broken newer payload must not hide an older usable release.
        let mut stmt = self.0.prepare(
            "SELECT patch_version, payload_zstd FROM meta_snapshots
             WHERE source=?1 AND (?2 IS NULL OR patch_version=?2)
             ORDER BY patch_version='演示', trim(patch_version)='', updated_at DESC, rowid DESC",
        )?;
        let mut rows = stmt.query(params![source, patch])?;
        let mut fallback = None;
        while let Some(row) = rows.next()? {
            let (Ok(version), Ok(blob)) = (row.get::<_, String>(0), row.get_ref(1)?.as_blob())
            else {
                continue;
            };
            let Ok(decoder) = zstd::Decoder::new(blob) else {
                continue;
            };
            let Ok(m) =
                serde_json::from_reader::<_, MetaSnapshot>(std::io::BufReader::new(decoder))
            else {
                continue;
            };
            if m.source == source
                && m.patch_version == version
                && match source {
                    "aramhex" => !m.champions.is_empty(),
                    "cdragon" => !m.assets.is_empty(),
                    _ => true,
                }
            {
                // Never trade a real legacy snapshot for a demo or blank patch.
                if version == "演示" || version.trim().is_empty() {
                    return Ok(fallback.or(Some(m)));
                }
                // Exact reads also protect same-patch refreshes. For latest,
                // prefer structural coverage without requiring optional fields.
                let complete = match source {
                    "aramhex" => ["casual", "mid", "high"]
                        .iter()
                        .all(|&band| m.bands.get(band).is_some_and(|rows| !rows.is_empty())),
                    "cdragon" => ["champion/", "spell/", "item/", "augment/"]
                        .iter()
                        .all(|kind| m.assets.iter().any(|a| a.icon.starts_with(kind))),
                    _ => true,
                };
                if patch.is_some() || complete {
                    return Ok(Some(m));
                }
                fallback.get_or_insert(m);
            }
        }
        Ok(fallback)
    }
    pub fn load_valid_session_cache(&self, now_ms: i64) -> Result<Option<SessionCache>> {
        Ok(self
            .0
            .query_row(
                "select * from session_cache where expires_at>? order by updated_at desc limit 1",
                [now_ms],
                Self::read_session_cache,
            )
            .optional()?)
    }
    pub fn db_stats(&self) -> Result<(i64, i64)> {
        Ok(self.0.query_row("select (select count(*) from matches),page_count*page_size from pragma_page_count,pragma_page_size",[],|r|Ok((r.get(0)?,r.get(1)?)))?)
    }
}
pub struct AssetCacheDir(pub PathBuf);
impl AssetCacheDir {
    pub fn icon(&self, kind: &str, id: i64) -> Option<PathBuf> {
        matches!(kind, "champion" | "item" | "augment" | "spell")
            .then(|| self.0.join(kind).join(format!("{id}.png")))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive() -> Result<()> {
        let mut db = Storage::open(":memory:")?;
        db.0.execute_batch(include_str!("schema.sql"))?;
        let m = MatchRecord {
            participants: vec![ParticipantRecord {
                physical_damage_dealt_to_champions: 123,
                magic_damage_dealt_to_champions: 222,
                true_damage_dealt_to_champions: 333,
                physical_damage_taken: 111,
                magic_damage_taken: 444,
                true_damage_taken: 555,
                damage_self_mitigated: 666,
                total_damage_shielded_on_teammates: 777,
                items: vec![1],
                augments: vec![2],
                spells: vec![3],
                ..Default::default()
            }],
            ..Default::default()
        };
        db.upsert_match(&m, Some(b"{}"))?;
        db.upsert_match(&m, None)?;
        assert_eq!(db.raw("", 0)?.unwrap(), b"{}");
        assert_eq!(db.get_match_detail("", 0)?, Some(m));
        assert_eq!(db.list_matches()?.len(), 1);
        db.0.execute("delete from matches", [])?;
        assert_eq!(
            db.0.query_row("select count(*) from match_participants", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        Ok(())
    }
    #[test]
    fn cache() -> Result<()> {
        let db = Storage::open(":memory:")?;
        db.save_session_cache(&SessionCache {
            expires_at: 100,
            ..Default::default()
        })?;
        assert!(db.load_valid_session_cache(99)?.is_some());
        assert!(db.load_valid_session_cache(100)?.is_none());
        db.upsert_player(&Default::default())?;
        db.update_player_note_tag("", "好友", "A")?;
        assert_eq!(db.get_player("")?.unwrap().note, "好友");
        db.save_meta_snapshot(&Default::default())?;
        assert_eq!(db.load_latest_meta_snapshot("")?, Some(Default::default()));
        Ok(())
    }
}
#[test]
fn disk_wal_and_platform_isolation() -> Result<()> {
    let file = std::env::temp_dir().join(format!(
        "lolhelper-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut db = Storage::open(&file)?;
    assert_eq!(
        db.0.query_row("pragma journal_mode", [], |r| r.get::<_, String>(0))?,
        "wal"
    );
    for platform in ["A", "B"] {
        db.upsert_match(
            &MatchRecord {
                platform_id: platform.into(),
                game_id: 77,
                ..Default::default()
            },
            Some(platform.as_bytes()),
        )?;
    }
    drop(db);
    let db = Storage::open(&file)?;
    assert_eq!(db.db_stats()?.0, 2);
    assert_eq!(db.raw("B", 77)?.unwrap(), b"B");
    drop(db);
    std::fs::remove_file(file)?;
    Ok(())
}
impl Storage {
    pub fn details(&self, m: &MatchRecord) -> Result<Details> {
        Ok(match self.raw(&m.platform_id, m.game_id)? {
            Some(raw) => core_model::details(&raw)?,
            None => Details::new(),
        })
    }
    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT value FROM app_settings WHERE key=?", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }
    pub fn save_setting(&self, key: &str, value: &str) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO app_settings VALUES(?,?)",
            [key, value],
        )?;
        Ok(())
    }
}
#[test]
fn ten_player_details() -> Result<()> {
    let mut db = Storage::open(":memory:")?;
    let m = MatchRecord {
        game_id: 8,
        platform_id: "TEST".into(),
        ..Default::default()
    };
    let players:Vec<_>=(0..10).map(|i|{
 let mut p=serde_json::json!({"puuid":i.to_string(),"kills":i,"challenges":{"snowballsHit":i+1}});
 for j in 0..150{p["challenges"][format!("extra{j}")]=j.into();}
 p}).collect();
    let raw = serde_json::to_vec(&serde_json::json!({"info":{"participants":players}}))?;
    db.upsert_match(&m, Some(&raw))?;
    let rows = db.details(&m)?;
    assert_eq!(rows.len(), 10);
    for i in 0..10 {
        let row = &rows[&i.to_string()];
        assert_eq!(row.len(), 152);
        assert_eq!(row["kills"], i as f64);
        assert_eq!(row["snowballsHit"], (i + 1) as f64);
    }
    Ok(())
}

#[test]
fn recover_older_snapshot_without_deleting_rows() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let old = MetaSnapshot {
        source: "fixture".into(),
        patch_version: "1".into(),
        ..Default::default()
    };
    db.save_meta_snapshot(&old)?;
    db.0.execute_batch("INSERT INTO meta_snapshots VALUES ('2','fixture',X'00',10);
        INSERT INTO meta_snapshots SELECT '3',source,payload_zstd,11 FROM meta_snapshots WHERE patch_version='1'")?;
    assert_eq!(db.load_latest_meta_snapshot("fixture")?, Some(old));
    assert_eq!(
        db.0.query_row("SELECT count(*) FROM meta_snapshots", [], |r| r
            .get::<_, i64>(0))?,
        3
    );
    Ok(())
}

#[derive(Clone, Default, PartialEq)]
pub struct MatchReview {
    pub starred: bool,
    pub note: String,
    pub bookmark: String,
}
impl Storage {
    pub fn cached_owner(&self, region: &str, expires: i64) -> Result<Option<String>> {
        Ok(self
            .0
            .prepare_cached("SELECT puuid FROM session_cache WHERE platform_id=? AND expires_at=?")?
            .query_row(params![region, expires], |r| r.get(0))
            .optional()?)
    }

    pub fn reviews(
        &self,
        region: &str,
        owner: &str,
    ) -> Result<std::collections::HashMap<i64, MatchReview>> {
        let mut stmt = self.0.prepare(
            "SELECT p.game_id, r.starred, r.note, r.bookmark
            FROM match_participants p LEFT JOIN match_reviews r
            ON (p.platform_id,p.game_id,p.puuid)=(r.platform_id,r.game_id,r.owner)
            WHERE p.platform_id=? AND p.puuid=?",
        )?;
        Ok(stmt
            .query_map(params![region, owner], |r| {
                Ok((
                    r.get(0)?,
                    MatchReview {
                        starred: r.get::<_, Option<bool>>(1)?.unwrap_or_default(),
                        note: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        bookmark: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_review(&self, region: &str, owner: &str, game: i64, v: &MatchReview) -> Result<()> {
        if owner.trim().is_empty() || region.trim().is_empty() || game <= 0 {
            return Err("invalid review key".into());
        }
        if v == &MatchReview::default() {
            self.0.execute(
                "DELETE FROM match_reviews WHERE platform_id=? AND owner=? AND game_id=?",
                params![region, owner, game],
            )?;
        } else if self.0.execute(
            "INSERT INTO match_reviews(platform_id,owner,game_id,starred,note,bookmark)
            SELECT platform_id,puuid,game_id,?,?,? FROM match_participants
            WHERE platform_id=? AND puuid=? AND game_id=?
            ON CONFLICT(platform_id,owner,game_id) DO UPDATE SET
            starred=excluded.starred,note=excluded.note,bookmark=excluded.bookmark",
            params![v.starred, v.note, v.bookmark, region, owner, game],
        )? != 1
        {
            return Err("missing archived participant".into());
        }
        Ok(())
    }
}

#[test]
fn review_archive_boundary() -> Result<()> {
    let mut db = Storage::open(":memory:")?;
    let m = MatchRecord {
        platform_id: "HN1".into(),
        game_id: 17,
        participants: vec![ParticipantRecord {
            puuid: "owner".into(),
            platform_id: "HN1".into(),
            game_id: 17,
            ..Default::default()
        }],
        ..Default::default()
    };
    db.upsert_match(&m, None)?;
    let mut v = MatchReview {
        starred: true,
        note: "视野".into(),
        bookmark: String::new(),
    };
    assert!(db.save_review("HN1", "other", 17, &v).is_err());
    db.save_review("HN1", "owner", 17, &v)?;
    db.upsert_match(&m, None)?;
    assert!(db.reviews("HN1", "owner")?[&17] == v);
    v.note = "控龙".into();
    db.0.execute_batch("PRAGMA query_only=ON")?;
    assert!(db.save_review("HN1", "owner", 17, &v).is_err());
    assert_eq!(db.reviews("HN1", "owner")?[&17].note, "视野");
    db.0.execute_batch("PRAGMA query_only=OFF")?;
    db.save_review("HN1", "owner", 17, &v)?;
    assert!(db.reviews("HN1", "owner")?[&17] == v);
    db.0.execute("DELETE FROM matches", [])?;
    db.upsert_match(&m, None)?;
    assert!(db.reviews("HN1", "owner")?[&17] == MatchReview::default());
    db.0.execute_batch("DROP TABLE match_reviews")?;
    assert!(db.reviews("HN1", "owner").is_err());
    db.0.execute_batch(include_str!("schema.sql"))?;
    assert!(db.reviews("HN1", "owner").is_ok());
    Ok(())
}
