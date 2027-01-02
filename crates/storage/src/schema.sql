-- 1. 对局主表
CREATE TABLE IF NOT EXISTS matches (
    game_id         INTEGER NOT NULL,
    platform_id     TEXT    NOT NULL,
    queue_id        INTEGER NOT NULL,
    game_version    TEXT    NOT NULL,
    game_creation   INTEGER NOT NULL, -- Unix 毫秒时间戳
    game_duration   INTEGER NOT NULL, -- 秒
    winning_team_id INTEGER NOT NULL, -- 原始队伍或子队编号
    source          TEXT    NOT NULL, -- 'sgp' | 'lcu' | 'import'
    archived_at     INTEGER NOT NULL, -- Unix 毫秒时间戳
    raw_zstd        BLOB,             -- 可选：zstd 压缩的原始对局 JSON
    PRIMARY KEY (platform_id, game_id)
);

CREATE INDEX IF NOT EXISTS idx_matches_creation
    ON matches (game_creation DESC);
CREATE INDEX IF NOT EXISTS idx_matches_queue_creation
    ON matches (queue_id, game_creation DESC);

-- 2. 对局参与者明细表（含伤害、承伤与护盾细分）
CREATE TABLE IF NOT EXISTS match_participants (
    platform_id                         TEXT    NOT NULL,
    game_id                             INTEGER NOT NULL,
    puuid                               TEXT    NOT NULL,
    riot_name                           TEXT    NOT NULL DEFAULT '',
    riot_tag                            TEXT    NOT NULL DEFAULT '',
    team_id                             INTEGER NOT NULL, -- 原始队伍或子队编号
    win                                 INTEGER NOT NULL, -- 0 负 / 1 胜
    champion_id                         INTEGER NOT NULL,
    champion_level                      INTEGER NOT NULL DEFAULT 1,

    -- 基础战斗
    kills                               INTEGER NOT NULL DEFAULT 0,
    deaths                              INTEGER NOT NULL DEFAULT 0,
    assists                             INTEGER NOT NULL DEFAULT 0,
    largest_multi_kill                  INTEGER NOT NULL DEFAULT 0,
    largest_killing_spree               INTEGER NOT NULL DEFAULT 0,
    gold_earned                         INTEGER NOT NULL DEFAULT 0,
    total_time_spent_dead               INTEGER NOT NULL DEFAULT 0,
    time_ccing_others                   INTEGER NOT NULL DEFAULT 0,
    damage_dealt_to_turrets             INTEGER NOT NULL DEFAULT 0,

    -- 对英雄伤害细分
    total_damage_dealt_to_champions     INTEGER NOT NULL DEFAULT 0,
    physical_damage_dealt_to_champions  INTEGER NOT NULL DEFAULT 0,
    magic_damage_dealt_to_champions     INTEGER NOT NULL DEFAULT 0,
    true_damage_dealt_to_champions      INTEGER NOT NULL DEFAULT 0,

    -- 承受伤害细分
    total_damage_taken                  INTEGER NOT NULL DEFAULT 0,
    physical_damage_taken               INTEGER NOT NULL DEFAULT 0,
    magic_damage_taken                  INTEGER NOT NULL DEFAULT 0,
    true_damage_taken                   INTEGER NOT NULL DEFAULT 0,
    -- 包含双抗减伤与自身护盾吸收
    damage_self_mitigated               INTEGER NOT NULL DEFAULT 0,

    -- 治疗与护盾细分
    total_heal                          INTEGER NOT NULL DEFAULT 0,
    total_heals_on_teammates            INTEGER NOT NULL DEFAULT 0,
    -- 给队友提供的护盾量
    total_damage_shielded_on_teammates  INTEGER NOT NULL DEFAULT 0,
    total_units_healed                  INTEGER NOT NULL DEFAULT 0,

    -- 装备、海克斯与开黑分组
    items_json                          TEXT    NOT NULL DEFAULT '[]',
    augments_json                       TEXT    NOT NULL DEFAULT '[]', -- 对应 SGP playerAugment1..6
    spells_json                         TEXT    NOT NULL DEFAULT '[]',
    premade_group_id                    TEXT,

    PRIMARY KEY (platform_id, game_id, puuid),
    FOREIGN KEY (platform_id, game_id) REFERENCES matches (platform_id, game_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_participants_puuid_game
    ON match_participants (puuid, game_id DESC);
CREATE INDEX IF NOT EXISTS idx_participants_game_team
    ON match_participants (platform_id, game_id, team_id);
CREATE INDEX IF NOT EXISTS idx_participants_champion
    ON match_participants (champion_id);

-- 3. 玩家档案与标记表
CREATE TABLE IF NOT EXISTS players (
    puuid           TEXT    PRIMARY KEY,
    riot_name       TEXT    NOT NULL DEFAULT '',
    riot_tag        TEXT    NOT NULL DEFAULT '',
    profile_icon_id INTEGER NOT NULL DEFAULT 0,
    note            TEXT    NOT NULL DEFAULT '',
    tag             TEXT    NOT NULL DEFAULT '',
    encounter_count INTEGER NOT NULL DEFAULT 0,
    last_seen_at    INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_players_name_tag
    ON players (riot_name, riot_tag);
CREATE INDEX IF NOT EXISTS idx_players_last_seen
    ON players (last_seen_at DESC);

-- 4. Meta 数据快照表
CREATE TABLE IF NOT EXISTS meta_snapshots (
    patch_version   TEXT    NOT NULL,
    source          TEXT    NOT NULL, -- 'aramhex' | 'aramkit' | 'cdragon'
    payload_zstd    BLOB    NOT NULL,
    updated_at      INTEGER NOT NULL,
    PRIMARY KEY (patch_version, source)
);

-- 5. 会话与 SGP Token 缓存表
CREATE TABLE IF NOT EXISTS session_cache (
    platform_id     TEXT    PRIMARY KEY,
    sgp_token       TEXT    NOT NULL,
    puuid           TEXT    NOT NULL,
    expires_at      INTEGER NOT NULL, -- 由 JWT exp(秒) * 1000 统一转为 Unix 毫秒时间戳
    updated_at      INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS app_settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS match_reviews (
    platform_id TEXT NOT NULL,
    game_id INTEGER NOT NULL,
    owner TEXT NOT NULL,
    starred INTEGER NOT NULL,
    note TEXT NOT NULL,
    bookmark TEXT NOT NULL,
    PRIMARY KEY(platform_id, owner, game_id),
    FOREIGN KEY(platform_id, game_id) REFERENCES matches(platform_id, game_id) ON DELETE CASCADE
);

-- Derived from the latest usable ARAMKit snapshot, including legacy imports.
CREATE TABLE IF NOT EXISTS kit_spells (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    pairs BLOB NOT NULL,
    checksum INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS kit_spells_insert AFTER INSERT ON meta_snapshots
WHEN NEW.source = 'aramkit' BEGIN DELETE FROM kit_spells; END;
CREATE TRIGGER IF NOT EXISTS kit_spells_update AFTER UPDATE ON meta_snapshots
WHEN OLD.source = 'aramkit' OR NEW.source = 'aramkit' BEGIN DELETE FROM kit_spells; END;
CREATE TRIGGER IF NOT EXISTS kit_spells_delete AFTER DELETE ON meta_snapshots
WHEN OLD.source = 'aramkit' BEGIN DELETE FROM kit_spells; END;

-- Keep one previous batch even when both batches share a patch.
CREATE TABLE IF NOT EXISTS kit_previous (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    patch_version TEXT NOT NULL,
    payload_zstd BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS kit_current (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    patch_version TEXT NOT NULL,
    checksum INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS augment_tracks (
    platform_id TEXT NOT NULL,
    game_id INTEGER NOT NULL,
    puuid TEXT NOT NULL,
    champion_id INTEGER NOT NULL DEFAULT 0,
    events_json TEXT NOT NULL DEFAULT '[]',
    updated_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (platform_id, game_id, puuid)
);
