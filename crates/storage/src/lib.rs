use core_model::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub struct Storage(Connection);
use std::sync::atomic::{AtomicUsize, Ordering};
static BAD_ZSTD: AtomicUsize = AtomicUsize::new(0);
static BAD_JSON: AtomicUsize = AtomicUsize::new(0);

/// Process-wide archive recovery failures (decompression, JSON).
pub fn recovery_failures() -> (usize, usize) {
    (BAD_ZSTD.load(Ordering::Relaxed), BAD_JSON.load(Ordering::Relaxed))
}
const RESULT_FIELDS: [&str; 3] = [
    MATCH_RESULT,
    "gameEndedInEarlySurrender",
    "teamEarlySurrendered",
];
fn kit_complete(m: &MetaSnapshot) -> bool {
    let high = m.bands.get("high").map(Vec::as_slice).unwrap_or_default();
    !m.patch_version.trim().is_empty()
        && m.patch_version != "演示"
        && !m.kit.date.trim().is_empty()
        && !m.kit.data_path.trim().is_empty()
        && !m.kit.resource_path.trim().is_empty()
        && [("all", m.champions.as_slice()), ("high", high)]
            .iter()
            .any(|&(key, rows)| {
                !rows.is_empty()
                    && m.kit.bands.get(key).is_some_and(|details| {
                        let ids: std::collections::BTreeSet<_> =
                            rows.iter().map(|h| h.id).collect();
                        ids.len() == rows.len() && ids.into_iter().eq(details.keys().copied())
                    })
            })
}

type SpellPairs = [std::collections::BTreeMap<i64, Vec<i64>>; 2];

fn spell_pairs(m: &MetaSnapshot) -> SpellPairs {
    [
        m.champions.as_slice(),
        m.bands.get("high").map(Vec::as_slice).unwrap_or_default(),
    ]
    .map(|rows| {
        rows.iter()
            .filter_map(|h| {
                let best = h.spells.iter().max_by_key(|r| r.games)?;
                Some((h.id, best.ids.clone()))
            })
            .collect()
    })
}

fn cache_checksum(bytes: &[u8]) -> i64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut hash = DefaultHasher::new();
    hash.write(bytes);
    hash.finish() as i64
}

fn decode_snapshot(blob: &[u8]) -> Option<MetaSnapshot> {
    let decoder = zstd::Decoder::new(blob).ok()?;
    serde_json::from_reader(std::io::BufReader::new(decoder)).ok()
}

impl Storage {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut c = Connection::open(path)?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        c.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL;",
        )?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if !(0..=2).contains(&version) {
            return Err(format!("unsupported database version {version}").into());
        }
        // Check the opened database itself, including imports with a stale version stamp.
        let mut baseline = version >= 1;
        if baseline {
            for table in [
                "matches",
                "match_participants",
                "players",
                "meta_snapshots",
                "session_cache",
                "app_settings",
                "match_reviews",
                "kit_spells",
                "kit_previous",
                "kit_current",
                "augment_tracks",
            ] {
                if !tx.table_exists(None, table)? {
                    baseline = false;
                    break;
                }
            }
        }
        if !baseline {
            tx.execute_batch(include_str!("schema.sql"))?;
            if version == 0 {
                tx.pragma_update(None, "user_version", 1)?;
            }
        }
        if !tx.column_exists(None, "match_participants", "deep_json")? {
            tx.execute_batch(
                "ALTER TABLE match_participants ADD COLUMN deep_json TEXT NOT NULL DEFAULT '{}'",
            )?;
        }
        if version < 2 {
            tx.pragma_update(None, "user_version", 2)?;
        }
        tx.commit()?;
        Ok(Self(c))
    }

    fn read_match_participants(r: &rusqlite::Row, missing: &mut bool) -> rusqlite::Result<ParticipantRecord> {
        let deep: serde_json::Value = serde_json::from_str(&r.get::<_, String>("deep_json")?)
            .map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    r.as_ref().column_index("deep_json").unwrap_or_default(),
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
        *missing |= deep[MATCH_RESULT].is_null();
        Ok(ParticipantRecord {
            placement: deep["placement"]
                .as_u64()
                .and_then(|n| u8::try_from(n).ok()),
            excluded_from_analysis: deep["excluded_from_analysis"].as_bool().unwrap_or_default() || interrupted_result(&deep).is_some(),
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
        self.upsert_match_with_details(v, raw, None)
    }

    pub fn upsert_match_with_details(
        &mut self,
        v: &MatchRecord,
        raw: Option<&[u8]>,
        details: Option<&Details>,
    ) -> Result<()> {
        let compressed = raw.map(|b| zstd::encode_all(b, 3)).transpose()?;
        let tx = self.0.transaction()?;
        tx.execute("insert into matches(game_id,platform_id,queue_id,game_version,game_creation,game_duration,winning_team_id,source,archived_at,raw_zstd) values(?,?,?,?,?,?,?,?,?,?) on conflict(platform_id,game_id) do update set queue_id=excluded.queue_id,game_version=excluded.game_version,game_creation=excluded.game_creation,game_duration=excluded.game_duration,winning_team_id=excluded.winning_team_id,source=excluded.source,archived_at=excluded.archived_at,raw_zstd=coalesce(excluded.raw_zstd,matches.raw_zstd)",params![v.game_id,v.platform_id,v.queue_id,v.game_version,v.game_creation,v.game_duration,v.winning_team_id,v.source,v.archived_at,compressed])?;
        // A summary-only refresh keeps both the original raw blob and its result.
        let mut previous = Details::new();
        if let Some(root) = raw.and_then(|bytes| serde_json::from_slice(bytes).ok()) {
            previous = Self::raw_results(v, &root);
        } else if raw.is_none() {
            if Self::read_results(&tx, v, &mut previous)? {
                Self::recover_results(&tx, v, &mut previous)?;
            }
        }

        tx.execute(
            "delete from match_participants where platform_id=? and game_id=?",
            params![v.platform_id, v.game_id],
        )?;
        for p in &v.participants {
            let mut deep = serde_json::json!({"placement":p.placement,"excluded_from_analysis":p.excluded_from_analysis,"solo_kills":p.solo_kills,"double_kills":p.double_kills,"triple_kills":p.triple_kills,"quadra_kills":p.quadra_kills,"penta_kills":p.penta_kills,"largest_critical_strike":p.largest_critical_strike,"snowballs_hit":p.snowballs_hit,"turret_kills":p.turret_kills,"kills_near_enemy_turret":p.kills_near_enemy_turret,"kills_under_own_turret":p.kills_under_own_turret,"spell1_casts":p.spell1_casts,"spell2_casts":p.spell2_casts,"spell3_casts":p.spell3_casts,"spell4_casts":p.spell4_casts,"effective_heal_and_shielding":p.effective_heal_and_shielding});
            let mut interrupted = None;
            for row in [previous.get(&p.puuid), details.and_then(|d| d.get(&p.puuid))].into_iter().flatten() {
                for key in RESULT_FIELDS {
                    if let Some(value) = row.get(key) {
                        deep[key] = (*value).into();
                    }
                }
                interrupted = [interrupted, interrupted_result(&deep)].into_iter()
                    .flatten().max_by_key(|r| r.code());
            }
            if let Some(result) = interrupted {
                deep[MATCH_RESULT] = result.code().into();
                deep["excluded_from_analysis"] = true.into();
            }
            tx.execute("insert or replace into match_participants(platform_id,game_id,puuid,riot_name,riot_tag,team_id,win,champion_id,champion_level,kills,deaths,assists,largest_multi_kill,largest_killing_spree,gold_earned,total_time_spent_dead,time_ccing_others,damage_dealt_to_turrets,total_damage_dealt_to_champions,physical_damage_dealt_to_champions,magic_damage_dealt_to_champions,true_damage_dealt_to_champions,total_damage_taken,physical_damage_taken,magic_damage_taken,true_damage_taken,damage_self_mitigated,total_heal,total_heals_on_teammates,total_damage_shielded_on_teammates,total_units_healed,items_json,augments_json,spells_json,premade_group_id,deep_json) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![v.platform_id,v.game_id,p.puuid,p.riot_name,p.riot_tag,p.team_id,p.win,p.champion_id,p.champion_level,p.kills,p.deaths,p.assists,p.largest_multi_kill,p.largest_killing_spree,p.gold_earned,p.total_time_spent_dead,p.time_ccing_others,p.damage_dealt_to_turrets,p.total_damage_dealt_to_champions,p.physical_damage_dealt_to_champions,p.magic_damage_dealt_to_champions,p.true_damage_dealt_to_champions,p.total_damage_taken,p.physical_damage_taken,p.magic_damage_taken,p.true_damage_taken,p.damage_self_mitigated,p.total_heal,p.total_heals_on_teammates,p.total_damage_shielded_on_teammates,p.total_units_healed,serde_json::to_string(&p.items)?,serde_json::to_string(&p.augments)?,serde_json::to_string(&p.spells)?,p.premade_group_id,deep.to_string()])?;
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
    pub fn save_profile_icon(&self, key: &str, legacy: Option<&str>, icon: i64) -> Result<()> {
        if icon <= 0 {
            return Ok(());
        }
        if let Some(id) = legacy {
            self.0.execute(
                "INSERT OR IGNORE INTO players(puuid,riot_name,riot_tag,profile_icon_id,note,tag,encounter_count,last_seen_at)
                 SELECT ?,riot_name,riot_tag,?,note,tag,encounter_count,last_seen_at FROM players WHERE puuid=?",
                params![key, icon, id],
            )?;
        }
        self.0.execute(
            "INSERT INTO players(puuid,profile_icon_id) VALUES(?,?)
             ON CONFLICT(puuid) DO UPDATE SET profile_icon_id=excluded.profile_icon_id
             WHERE players.profile_icon_id != excluded.profile_icon_id",
            params![key, icon],
        )?;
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
            let mut missing = false;
            v.participants = self.0.prepare("select * from match_participants where platform_id=? and game_id=? order by team_id,puuid")?
                .query_map((platform, id), |row| Self::read_match_participants(row, &mut missing))?
                .collect::<rusqlite::Result<_>>()?;
            if missing {
                let mut results = Details::new();
                Self::recover_results(&self.0, v, &mut results)?;
                for player in &mut v.participants {
                    player.excluded_from_analysis |= matches!(
                        participant_result(player, Some(&results)),
                        ParticipantResult::Abort | ParticipantResult::Remake
                    );
                }
            }
        }
        Ok(m)
    }
    /// SQLite data_version tracks other connections, total_changes tracks this one.
    pub fn change_stamp(&self) -> Result<(u64, i64)> {
        let version = self.0.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        Ok((self.0.total_changes(), version))
    }
    /// Riot match ID, e.g. HN1_7.
    pub fn has_match(&self, match_id: &str) -> Result<bool> {
        let Some((platform, id)) = match_id.rsplit_once('_') else {
            return Ok(false);
        };
        let Ok(id) = id.parse::<i64>() else {
            return Ok(false);
        };
        self.has_match_key(platform, id)
    }

    pub fn has_match_key(&self, platform: &str, id: i64) -> Result<bool> {
        Ok(self
            .0
            .prepare_cached("SELECT 1 FROM matches WHERE platform_id=?1 AND game_id=?2 LIMIT 1")?
            .exists((platform, id))?)
    }

    pub fn raw(&self, platform: &str, id: i64) -> Result<Option<Vec<u8>>> {
        Ok(Self::compressed_raw(&self.0, platform, id)?
            .map(|v| zstd::decode_all(&v[..])).transpose()?)
    }
    fn compressed_raw(c: &Connection, platform: &str, id: i64) -> Result<Option<Vec<u8>>> {
        let b: Option<Vec<u8>> = c
            .prepare_cached("select raw_zstd from matches where platform_id=? and game_id=?")?
            .query_row((platform, id), |r| r.get(0))
            .optional()?
            .flatten();
        Ok(b)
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
        self.write_snapshot(dict)?;
        self.write_snapshot(stats)?;
        tx.commit()?;
        Ok(())
    }
    pub fn save_meta_snapshot(&self, m: &MetaSnapshot) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        self.write_snapshot(m)?;
        tx.commit()?;
        Ok(())
    }

    fn write_snapshot(&self, m: &MetaSnapshot) -> Result<()> {
        // Cold sync has no previous dictionary. Preserve omitted categories
        // from this exact build before replacing its database row.
        let mut merged = std::borrow::Cow::Borrowed(m);
        if m.source == "cdragon" {
            let missing: Vec<_> = ["champion/", "item/", "augment/", "spell/"]
                .into_iter()
                .filter(|kind| !m.assets.iter().any(|a| a.icon.starts_with(kind)))
                .collect();
            if !missing.is_empty()
                && let Some(old) = self.read_snapshot(&m.source, Some(&m.patch_version))?
            {
                merged.to_mut().assets.extend(old.assets.into_iter().filter(|a| {
                    missing.iter().any(|kind| a.icon.starts_with(kind))
                }));
            }
        }
        let m = merged.as_ref();
        if m.source == "aramkit" && !kit_complete(m) {
            return Err("ARAMKit 统计不完整".into());
        }
        let mut encoder = zstd::Encoder::new(Vec::new(), 3)?;
        {
            use std::io::Write;
            let mut writer = std::io::BufWriter::new(&mut encoder);
            serde_json::to_writer(&mut writer, m)?;
            writer.flush()?;
        }
        let b = encoder.finish()?;
        if m.source == "aramkit" {
            self.rotate_kit(&m.patch_version, &b)?;
        }
        self.0.execute(
            "insert or replace into meta_snapshots values(?,?,?,?)",
            params![m.patch_version, m.source, b, m.updated_at],
        )?;
        if m.source == "aramkit" {
            self.store_spells(&spell_pairs(m))?;
        }
        Ok(())
    }

    fn rotate_kit(&self, patch: &str, incoming: &[u8]) -> Result<()> {
        // Only the current writer records a checksum. Validate legacy rows once,
        // skipping broken imports without displacing a known usable backup.
        let mut stmt = self.0.prepare(
            "SELECT m.patch_version, m.payload_zstd, c.checksum
             FROM meta_snapshots m LEFT JOIN kit_current c ON c.patch_version=m.patch_version
             WHERE m.source='aramkit' ORDER BY m.rowid DESC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let (Ok(version), Ok(blob)) = (row.get::<_, String>(0), row.get_ref(1)?.as_blob())
            else {
                continue;
            };
            if version == patch && blob == incoming {
                break;
            }
            if row.get::<_, i64>(2).ok() == Some(cache_checksum(blob))
                || decode_snapshot(blob).is_some_and(|m| {
                    m.source == "aramkit" && m.patch_version == version && kit_complete(&m)
                })
            {
                self.0.execute(
                    "INSERT OR REPLACE INTO kit_previous VALUES(1, ?, ?)",
                    params![version, blob],
                )?;
                break;
            }
        }
        drop(rows);
        self.0
            .execute("DELETE FROM meta_snapshots WHERE source='aramkit'", [])?;
        self.0.execute(
            "INSERT OR REPLACE INTO kit_current VALUES(1, ?, ?)",
            params![patch, cache_checksum(incoming)],
        )?;
        Ok(())
    }

    fn store_spells(&self, pairs: &SpellPairs) -> Result<()> {
        let bytes = serde_json::to_vec(pairs)?;
        self.0.execute(
            "INSERT OR REPLACE INTO kit_spells VALUES(1, ?, ?)",
            params![bytes, cache_checksum(&bytes)],
        )?;
        Ok(())
    }

    pub fn kit_spell_ids(&self, hero: i64, band: usize) -> Result<Option<Vec<i64>>> {
        let index = match band {
            0..=2 => 0,
            3 => 1,
            _ => return Ok(None),
        };
        let cached = self
            .0
            .query_row(
                "SELECT pairs, checksum FROM kit_spells WHERE singleton=1",
                [],
                |row| {
                    let Ok(bytes) = row.get_ref(0)?.as_blob() else {
                        return Ok(None);
                    };
                    if row.get::<_, i64>(1).ok() != Some(cache_checksum(bytes)) {
                        return Ok(None);
                    }
                    Ok(serde_json::from_slice::<SpellPairs>(bytes).ok())
                },
            )
            .optional()?
            .flatten();
        let mut pairs = if let Some(pairs) = cached {
            pairs
        } else {
            // A concurrent refresh must never be overwritten by a legacy backfill.
            let tx = self.0.unchecked_transaction()?;
            let pairs = self
                .load_latest_meta_snapshot("aramkit")?
                .as_ref()
                .map(spell_pairs)
                .unwrap_or_default();
            self.store_spells(&pairs)?;
            tx.commit()?;
            pairs
        };
        Ok(pairs[index].remove(&hero))
    }
    pub fn load_latest_meta_snapshot(&self, source: &str) -> Result<Option<MetaSnapshot>> {
        self.read_snapshot(source, None)
    }

    pub fn read_snapshot(&self, source: &str, patch: Option<&str>) -> Result<Option<MetaSnapshot>> {
        // A broken newer payload must not hide an older usable release.
        let sql = if source == "aramkit" {
            "SELECT * FROM (
                 SELECT patch_version, payload_zstd FROM meta_snapshots
                 WHERE source=?1 AND (?2 IS NULL OR patch_version=?2) ORDER BY rowid DESC
             ) UNION ALL
             SELECT patch_version, payload_zstd FROM kit_previous
             WHERE ?2 IS NULL OR patch_version=?2"
        } else {
            "SELECT patch_version, payload_zstd FROM meta_snapshots
             WHERE source=?1 AND (?2 IS NULL OR patch_version=?2)
             ORDER BY patch_version='演示', trim(patch_version)='', updated_at DESC, rowid DESC"
        };
        let mut stmt = self.0.prepare(sql)?;
        let mut rows = stmt.query(params![source, patch])?;
        let mut fallback = None;
        while let Some(row) = rows.next()? {
            let (Ok(version), Ok(blob)) = (row.get::<_, String>(0), row.get_ref(1)?.as_blob())
            else {
                continue;
            };
            let Some(m) = decode_snapshot(blob) else {
                continue;
            };
            if m.source == source
                && m.patch_version == version
                && match source {
                    "aramkit" => kit_complete(&m),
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
    assert_eq!(
        db.0.query_row("pragma foreign_keys", [], |r| r.get::<_, i64>(0))?,
        1
    );
    assert!(db.0.query_row("pragma busy_timeout", [], |r| r.get::<_, i64>(0))? > 0);
    assert_eq!(db.db_stats()?.0, 2);
    assert_eq!(db.raw("B", 77)?.unwrap(), b"B");
    drop(db);
    std::fs::remove_file(file)?;
    Ok(())
}
impl Storage {
    pub fn details(&self, m: &MatchRecord) -> Result<Details> {
        let mut details = match self.raw(&m.platform_id, m.game_id)? {
            Some(raw) => core_model::details(&raw)?,
            None => Details::new(),
        };
        Self::read_results(&self.0, m, &mut details)?;
        Ok(details)
    }

    fn raw_results(m: &MatchRecord, root: &serde_json::Value) -> Details {
        let mut previous = history_metrics_from_value(root, |key| RESULT_FIELDS.contains(&key));
        if let Some(result) = [root, &root["info"], &root["json"]].into_iter()
            .filter_map(interrupted_result).max_by_key(|r| r.code()) {
            for player in &m.participants {
                result.write_to(&mut previous, &player.puuid);
            }
        }
        previous
    }

    fn recover_results(c: &Connection, m: &MatchRecord, details: &mut Details) -> Result<()> {
        if let Some(bytes) = Self::compressed_raw(c, &m.platform_id, m.game_id)? {
            let Ok(bytes) = zstd::decode_all(&bytes[..]) else {
                BAD_ZSTD.fetch_add(1, Ordering::Relaxed);
                return Ok(());
            };
            let Ok(root @ serde_json::Value::Object(_)) = serde_json::from_slice(&bytes) else {
                BAD_JSON.fetch_add(1, Ordering::Relaxed);
                return Ok(());
            };
            let raw = Self::raw_results(m, &root);
            for p in &m.participants {
                let result = participant_result(p, Some(&raw));
                if matches!(result, ParticipantResult::Abort | ParticipantResult::Remake)
                    && result.code() > participant_result(p, Some(details)).code()
                {
                    result.write_to(details, &p.puuid);
                }
            }
        }
        Ok(())
    }

    fn read_results(c: &Connection, m: &MatchRecord, details: &mut Details) -> Result<bool> {
        let mut missing = false;
        let mut stmt = c.prepare_cached(
            "SELECT puuid, deep_json FROM match_participants WHERE platform_id=? AND game_id=?",
        )?;
        let mut rows = stmt.query((&m.platform_id, m.game_id))?;
        while let Some(row) = rows.next()? {
            let deep: serde_json::Value = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
            missing |= deep[MATCH_RESULT].is_null();
            for key in RESULT_FIELDS {
                if let Some(n) = deep[key]
                    .as_f64()
                    .or_else(|| deep[key].as_bool().map(u8::from).map(f64::from))
                {
                    details
                        .entry(row.get(0)?)
                        .or_default()
                        .insert(key.into(), n);
                }
            }
            if let Some(result) = interrupted_result(&deep) {
                result.write_to(details, row.get_ref(0)?.as_str()?);
            }
        }
        Ok(missing)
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

#[cfg(test)]
fn kit_fixture() -> Result<MetaSnapshot> {
    let mut m = MetaSnapshot {
        source: "aramkit".into(),
        patch_version: "16.24".into(),
        ..Default::default()
    };
    m.kit.date = "2026-12-25".into();
    m.kit.data_path = "batch-a".into();
    m.kit.resource_path = "resources".into();
    let hero: ChampionMeta = serde_json::from_value(serde_json::json!({
        "id":68,"tier":"A","win_rate":51.5,"balance":"","augments":[],"combos":[],"build":[]
    }))?;
    m.champions.push(hero.clone());
    m.bands.insert("high".into(), vec![hero]);
    for key in ["all", "high"] {
        m.kit
            .bands
            .entry(key.into())
            .or_default()
            .insert(68, Default::default());
    }
    let spell: Recommendation = serde_json::from_value(serde_json::json!({
        "group":"","ids":[4,7],"games":50,"win_rate":0.5,"low_sample":false
    }))?;
    m.champions[0].spells.push(spell.clone());
    let mut high = spell;
    high.ids = vec![4, 32];
    m.bands.get_mut("high").unwrap()[0].spells.push(high);
    Ok(m)
}

#[test]
fn independent_kit_bands() -> Result<()> {
    let mut m = kit_fixture()?;
    m.bands.get_mut("high").unwrap()[0].id = 69;
    let high = m.kit.bands.get_mut("high").unwrap();
    high.clear();
    high.insert(69, Default::default());
    let db = Storage::open(":memory:")?;
    db.save_meta_snapshot(&m)?;
    assert!(kit_complete(&m));
    Ok(())
}

#[test]
fn kit_rotation_preserves_one_valid_batch_and_unrelated_rows() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let mut m = kit_fixture()?;
    db.save_setting("personal", "kept")?;
    let other = MetaSnapshot {
        source: "fixture".into(),
        patch_version: m.patch_version.clone(),
        ..Default::default()
    };
    db.save_meta_snapshot(&other)?;
    db.save_meta_snapshot(&m)?;
    // Simulate a legacy database with a newer unreadable batch.
    db.0.execute_batch(
        "DELETE FROM kit_current;
         INSERT INTO meta_snapshots VALUES ('16.25','aramkit',X'00',99)",
    )?;
    let old = m.clone();
    m.patch_version = "16.26".into();
    db.save_meta_snapshot(&m)?;
    assert_eq!(db.read_snapshot("aramkit", Some("16.24"))?, Some(old));
    for patch in ["16.27", "16.28", "16.29"] {
        m.patch_version = patch.into();
        db.save_meta_snapshot(&m)?;
    }
    assert!(db.read_snapshot("aramkit", Some("16.24"))?.is_none());
    let prior = m.clone();
    m.kit.data_path = "batch-b".into();
    m.champions[0].spells.clear();
    db.save_meta_snapshot(&m)?;
    db.save_meta_snapshot(&m)?;
    assert_eq!(db.kit_spell_ids(68, 0)?, None);
    assert_eq!(
        db.0.query_row(
            "SELECT count(*) FROM meta_snapshots WHERE source='aramkit'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    db.0.execute_batch("UPDATE meta_snapshots SET payload_zstd=X'00' WHERE source='aramkit'")?;
    assert_eq!(db.load_latest_meta_snapshot("aramkit")?, Some(prior));
    assert_eq!(db.kit_spell_ids(68, 0)?, Some(vec![4, 7]));
    assert_eq!(db.load_latest_meta_snapshot("fixture")?, Some(other));
    assert_eq!(db.setting("personal")?.as_deref(), Some("kept"));
    Ok(())
}

#[test]
fn kit_failed_replace_and_corrupt_newer_release() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let m = kit_fixture()?;
    db.save_meta_snapshot(&m)?;
    db.0.execute_batch(
        "CREATE TRIGGER fail_kit AFTER INSERT ON meta_snapshots
         BEGIN SELECT RAISE(ABORT, 'write failed'); END;",
    )?;
    let mut next = m.clone();
    next.kit.data_path = "batch-b".into();
    assert!(db.save_meta_snapshot(&next).is_err());
    assert_eq!(db.load_latest_meta_snapshot("aramkit")?, Some(m));
    db.0.execute_batch("DROP TRIGGER fail_kit")?;
    db.save_meta_snapshot(&next)?;
    db.0.execute_batch("INSERT INTO meta_snapshots VALUES ('16.25','aramkit',X'00',99)")?;
    assert_eq!(db.load_latest_meta_snapshot("aramkit")?, Some(next.clone()));
    for band in 0..=2 {
        assert_eq!(db.kit_spell_ids(68, band)?, Some(vec![4, 7]));
    }
    assert_eq!(db.kit_spell_ids(68, 3)?, Some(vec![4, 32]));
    assert_eq!(db.kit_spell_ids(68, 4)?, None);
    db.0.execute_batch("UPDATE kit_spells SET pairs=X'00'")?;
    assert_eq!(db.kit_spell_ids(68, 3)?, Some(vec![4, 32]));
    db.0.execute_batch(
        "CREATE TRIGGER fail_pairs BEFORE INSERT ON kit_spells
         BEGIN SELECT RAISE(ABORT, 'write failed'); END;",
    )?;
    let mut replacement = next.clone();
    replacement.champions[0].spells.clear();
    assert!(db.save_meta_snapshot(&replacement).is_err());
    assert_eq!(db.load_latest_meta_snapshot("aramkit")?, Some(next));
    assert_eq!(db.kit_spell_ids(68, 0)?, Some(vec![4, 7]));
    db.0.execute_batch("DROP TRIGGER fail_pairs")?;
    db.save_meta_pair(&MetaSnapshot::default(), &replacement)?;
    assert_eq!(db.kit_spell_ids(68, 0)?, None);
    db.0.execute_batch("DELETE FROM kit_spells")?;
    assert_eq!(db.kit_spell_ids(68, 3)?, Some(vec![4, 32]));
    db.0.execute_batch("UPDATE meta_snapshots SET payload_zstd=X'00' WHERE source='aramkit'")?;
    assert_eq!(db.kit_spell_ids(68, 0)?, Some(vec![4, 7]));
    assert_eq!(db.kit_spell_ids(68, 3)?, Some(vec![4, 32]));
    db.0.execute_batch("DELETE FROM kit_previous; DELETE FROM kit_spells")?;
    assert_eq!(db.kit_spell_ids(68, 3)?, None);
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

#[test]
fn stored_results_and_presence() -> Result<()> {
    let mut db = Storage::open(":memory:")?;
    let m = MatchRecord {
        platform_id: "HN1".into(),
        game_id: 7,
        participants: vec![ParticipantRecord {
            puuid: "p".into(),
            win: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(!db.has_match("HN1_7")?);
    db.upsert_match(&m, None)?;
    assert!(db.has_match("HN1_7")?);
    assert!(!db.has_match("HN2_7")?);
    let result = |db: &Storage| -> Result<ParticipantResult> {
        Ok(participant_result(
            &m.participants[0],
            Some(&db.details(&m)?),
        ))
    };
    assert_eq!(result(&db)?, ParticipantResult::Win);
    let mut d = Details::new();
    ParticipantResult::Remake.write_to(&mut d, "p");
    db.upsert_match_with_details(&m, None, Some(&d))?;
    db.upsert_match(&m, None)?;
    assert_eq!(result(&db)?, ParticipantResult::Remake);
    for (status, expected) in [("Abort_Test", ParticipantResult::Abort), ("REMAKE", ParticipantResult::Remake)] {
        let mut old = m.clone();
        let mut peer = old.participants[0].clone();
        peer.puuid = "peer".into();
        old.participants.push(peer);
        let raw = serde_json::json!({"endOfGameResult":status,"participants":[{"puuid":"p","win":true}]});
        db.upsert_match(&old, Some(raw.to_string().as_bytes()))?;
        db.0.execute("UPDATE match_participants SET deep_json='{}'", [])?;
        assert!(db.get_match_detail("HN1", 7)?.unwrap().excluded_from_analysis());
        db.upsert_match(&old, None)?;
        db.0.execute("UPDATE matches SET raw_zstd=NULL", [])?;
        assert!(db.get_match_detail("HN1", 7)?.unwrap().excluded_from_analysis());
        assert_eq!(result(&db)?, expected);
    }
    let raw = br#"{"endOfGameResult":"Abort_Test","participants":[{"puuid":"p","win":true}]}"#;
    db.upsert_match(&m, Some(raw))?;
    db.upsert_match(&m, None)?;
    assert!(db.get_match_detail("HN1", 7)?.unwrap().excluded_from_analysis());
    db.0.execute("UPDATE match_participants SET deep_json=json_remove(deep_json,'$.excluded_from_analysis')", [])?;
    assert!(db.get_match_detail("HN1", 7)?.unwrap().excluded_from_analysis());
    db.0.execute("UPDATE matches SET raw_zstd=NULL", [])?;
    assert_eq!(result(&db)?, ParticipantResult::Abort);
    let before = recovery_failures();
    let mut saved = Details::new();
    ParticipantResult::Abort.write_to(&mut saved, "p");
    let original = saved.clone();
    db.0.execute("UPDATE matches SET raw_zstd=x'01'", [])?;
    assert!(db.has_match("HN1_7")?);
    assert!(db.raw("HN1", 7).is_err());
    Storage::recover_results(&db.0, &m, &mut saved)?;
    assert_eq!(saved, original);
    assert!(recovery_failures().0 > before.0);
    db.0.execute("UPDATE match_participants SET deep_json='{}'", [])?;
    assert!(db.get_match_detail("HN1", 7)?.is_some());
    db.0.execute("UPDATE matches SET raw_zstd=?", [zstd::encode_all(&b"invalid"[..], 1)?])?;
    Storage::recover_results(&db.0, &m, &mut saved)?;
    assert_eq!(saved, original);
    assert!(recovery_failures().1 > before.1);
    assert!(db.get_match_detail("HN1", 7)?.is_some());
    Ok(())
}

#[test]
fn reopen_and_replace_database() -> Result<()> {
    let path = std::env::temp_dir().join(format!(
        "hexscope-reopen-{}-{:?}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    for i in 0..3 {
        if i == 2 {
            std::fs::remove_file(&path)?;
            Connection::open(&path)?
                .execute_batch("CREATE TABLE replacement(id); PRAGMA user_version=2;")?;
        }
        let db = Storage::open(&path)?;
        assert_eq!(
            db.0.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            2
        );
        assert!(db.0.column_exists(None, "match_participants", "deep_json")?);
    }
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn single_band_roundtrip() -> Result<()> {
    for band in ["all", "high"] {
        let db = Storage::open(":memory:")?;
        let mut m = kit_fixture()?;
        if band == "all" {
            m.bands.clear();
        } else {
            m.champions.clear();
        }
        m.kit.bands.retain(|k, _| k == band);
        m.kit
            .bands
            .get_mut(band)
            .unwrap()
            .get_mut(&68)
            .unwrap()
            .special_items = Some(vec![]);
        db.save_meta_snapshot(&m)?;
        let saved = db.load_latest_meta_snapshot("aramkit")?.unwrap();
        assert_eq!(saved.kit.sync_date(), m.kit.date);
    }
    Ok(())
}

#[test]
fn partial_dictionary_preserves_same_build_only() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let mut m = MetaSnapshot {
        source: "cdragon".into(),
        patch_version: "1".into(),
        ..Default::default()
    };
    for kind in ["item/", "augment/"] {
        m.assets.push(Asset {
            id: 1,
            icon: kind.into(),
            name: "旧".into(),
            description: "描述".into(),
            price: None,
            rarity: None,
            summary: String::new(),
        });
    }
    db.save_meta_snapshot(&m)?;
    m.assets.pop();
    m.assets[0].name = "新".into();
    db.save_meta_snapshot(&m)?;
    let saved = db.read_snapshot("cdragon", Some("1"))?.unwrap();
    assert_eq!(saved.assets.len(), 2);
    assert_eq!(saved.assets[0].name, "新");
    m.patch_version = "2".into();
    db.save_meta_snapshot(&m)?;
    assert_eq!(
        db.read_snapshot("cdragon", Some("2"))?
            .unwrap()
            .assets
            .len(),
        1
    );
    Ok(())
}

mod augment_tracks;

#[cfg(test)]
fn migration_path(label: &str) -> Result<PathBuf> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    Ok(std::env::temp_dir().join(format!(
        "hexscope-{label}-{}-{}.db",
        std::process::id(),
        stamp.as_nanos()
    )))
}

#[test]
fn upgrade_v032_preserves_history() -> Result<()> {
    let path = migration_path("v032")?;
    let mut db = Storage::open(&path)?;
    let game = MatchRecord {
        platform_id: "HN1".into(),
        game_id: 7,
        participants: vec![ParticipantRecord {
            platform_id: "HN1".into(),
            game_id: 7,
            puuid: "player".into(),
            champion_id: 22,
            kills: 9,
            ..Default::default()
        }],
        ..Default::default()
    };
    db.upsert_match(&game, None)?;
    db.save_setting("auto_open_live_tab", "0")?;
    let review = MatchReview {
        note: "团战站位".into(),
        ..Default::default()
    };
    db.save_review("HN1", "player", 7, &review)?;
    db.0.execute_batch("DROP TABLE augment_tracks; PRAGMA user_version=2;")?;
    drop(db);

    let old = Storage(Connection::open(&path)?);
    assert_eq!(
        old.0
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
        2
    );
    assert_eq!(
        old.0.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        10
    );
    assert!(!old.0.table_exists(None, "augment_tracks")?);
    assert!(old.list_augment_tracks_for_matches(&[])?.is_empty());
    let games = old.list_matches()?;
    let detail = old.get_match_detail("HN1", 7)?.unwrap();
    assert_eq!(detail.participants[0].kills, 9);
    let reviews = old.reviews("HN1", "player")?;
    assert_eq!(reviews[&7].note, "团战站位");
    drop(old);

    let db = Storage::open(&path)?;
    assert!(db.0.table_exists(None, "augment_tracks")?);
    assert_eq!(db.list_matches()?, games);
    assert_eq!(db.get_match_detail("HN1", 7)?, Some(detail));
    assert_eq!(db.setting("auto_open_live_tab")?.as_deref(), Some("0"));
    assert!(db.reviews("HN1", "player")? == reviews);
    let track = AugmentTrack {
        platform_id: "HN1".into(),
        game_id: 7,
        puuid: "player".into(),
        champion_id: 22,
        events: vec![Default::default()],
        ..Default::default()
    };
    db.upsert_augment_track(&track)?;
    assert_eq!(
        db.list_augment_tracks_for_matches(&[("HN1".into(), 7)])?,
        vec![track]
    );
    drop(db);
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn upgrade_repairs_each_missing_table_at_version_two() -> Result<()> {
    let sql = include_str!("schema.sql");
    let words: Vec<_> = sql
        .split(|c: char| c.is_whitespace() || c == '(')
        .filter(|s| !s.is_empty())
        .collect();
    let mut count = 0;
    for w in words.windows(6) {
        if !w[..5]
            .iter()
            .zip(["CREATE", "TABLE", "IF", "NOT", "EXISTS"])
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            continue;
        }
        let name = w[5];
        let path = migration_path(name)?;
        let db = Storage::open(&path)?;
        db.0.execute_batch(&format!("DROP TABLE {name}; PRAGMA user_version=2;"))?;
        drop(db);
        let db = Storage::open(&path)?;
        assert!(db.0.table_exists(None, name)?, "missing {name}");
        drop(db);
        std::fs::remove_file(path)?;
        count += 1;
    }
    assert!(count >= 11);
    Ok(())
}
