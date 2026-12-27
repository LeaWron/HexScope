use super::*;
use std::sync::mpsc;

// Bump when the dictionary parser changes independently of the game patch.
const DICTIONARY_REVISION: u32 = 3;

fn stale(dict: &MetaSnapshot) -> bool {
    dict.source == "cdragon"
        && dict.patch_version != "演示"
        && dict.dictionary_revision.unwrap_or_default() < DICTIONARY_REVISION
}

fn scalar_count(line: &str) -> usize {
    line.split('×')
        .skip(1)
        .map(str::trim_start)
        .filter(|s| {
            s.starts_with(|c: char| c.is_ascii_digit())
                && !s
                    .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.')
                    .starts_with('%')
        })
        .count()
}

// The same build's bilingual calculations supersede legacy coefficients.
// Check information retained per effect, without evaluating display text.
fn retains_effect(old: &str, new: &str, upgrade: bool) -> bool {
    if new == old {
        return true;
    }
    if !upgrade {
        return false;
    }
    if let Some((label, _)) = old.split_once(['：', '='])
        && !new.starts_with(label.trim())
    {
        return false;
    }

    // A scalar can be folded into the preceding terms. A ranged scalar
    // still needs a separate result for each attack type.
    let terms = |line: &str| {
        line.split(|c: char| !c.is_ascii_digit() && c != '.')
            .filter(|n| n.starts_with(|c: char| c.is_ascii_digit()))
            .count()
    };
    if terms(old) == 0 || terms(new) == 0 {
        return false;
    }
    let ranged = old.matches("远程 ×").count();
    if terms(new) + scalar_count(old) < terms(old) + ranged || new.matches("近战").count() < ranged
    {
        return false;
    }
    if new.matches('%').count() + new.matches("个百分点").count() + old.matches("%～").count()
        < old.matches('%').count()
    {
        return false;
    }
    [
        "秒",
        "层",
        "次",
        "码",
        "~",
        "+",
        "=",
        "随等级成长",
        "近战",
        "远程",
        "基础攻击力",
        "额外攻击力",
        "攻击力",
        "最大生命值",
        "额外生命值",
        "法术强度",
        "移动速度",
        "穿甲",
        "物理伤害",
        "魔法伤害",
        "真实伤害",
    ]
    .iter()
    .all(|unit| new.matches(unit).count() >= old.matches(unit).count())
}

fn lost_effect(old: &str, new: &str, upgrade: bool) -> bool {
    if old == new {
        return false;
    }
    if upgrade {
        // Legacy tooltips include zero placeholders, translated headings and
        // merged paragraphs. Compare ordinary numeric detail across the body.
        // Count independent terms, excluding scalar factors and standalone
        // parenthetical notes. A sum adds a resolved scaling relationship.
        let density = |text: &str| {
            text.lines()
                .filter(|line| !line.starts_with('(') && !line.is_ascii())
                .map(|line| {
                    let values = line
                        .split(|c: char| !c.is_ascii_digit() && c != '.')
                        .filter(|n| n.bytes().any(|b| b.is_ascii_digit() && b != b'0'))
                        .count();
                    values.saturating_sub(scalar_count(line)) + line.matches(" + ").count()
                })
                .sum::<usize>()
        };
        if density(new) < density(old)
            || ["秒", "层", "码", "%"]
                .iter()
                .any(|unit| old.contains(unit) && !new.contains(unit))
        {
            return true;
        }
    }
    // Match resolved formulas and mode branches in order.
    let resolved = |s: &&str| !s.is_empty() && !s.contains("待确认");
    let mut candidates = new.split(['\n', '。', '·']).map(str::trim).filter(resolved);
    old.split(['\n', '。', '·'])
        .map(str::trim)
        .filter(resolved)
        .filter(|s| {
            !upgrade
                || s.contains(['=', '×', '~'])
                || s.contains("随等级成长")
                || (s.contains("近战") || s.contains("远程"))
                    && s.contains(|c: char| c.is_ascii_digit())
                || s.contains("大乱斗：")
                || s.contains("竞技场：")
        })
        .any(|line| !candidates.any(|candidate| retains_effect(line, candidate, upgrade)))
}

fn refresh_dictionary(
    db: &Storage,
    fetch: impl FnOnce() -> Result<MetaSnapshot>,
) -> Result<MetaSnapshot> {
    let mut dict = fetch()?;
    if dict.source != "cdragon"
        || dict.patch_version.trim().is_empty()
        || dict.patch_version == "演示"
        || ["champion/", "spell/", "item/", "augment/"]
            .iter()
            .any(|kind| {
                !dict.assets.iter().any(|a| {
                    a.icon.starts_with(kind)
                        && !a.name.is_empty()
                        && (*kind == "spell/" || !a.description.is_empty())
                })
            })
    {
        return Err("中文字典数据不完整".into());
    }
    // A truncated response can still contain all four categories.
    if let Some(previous) = db.read_snapshot("cdragon", Some(&dict.patch_version))? {
        // Several Smite variants share the same spell ID.
        let mut index = std::collections::HashMap::new();
        for a in &dict.assets {
            let kind = a.icon.split('/').next().unwrap();
            if index.insert((kind, a.id, &a.icon), a).is_some() {
                return Err(format!("重复条目 {kind} {}", a.id).into());
            }
        }
        for a in &previous.assets {
            let kind = a.icon.split('/').next().unwrap();
            let b = index
                .get(&(kind, a.id, &a.icon))
                .ok_or_else(|| format!("缺少 {kind} {}", a.id))?;
            let lost = |old: &str, new: &str| !old.trim().is_empty() && new.trim().is_empty();
            if (!a.name.is_empty() && a.name != b.name)
                || lost(&a.description, &b.description)
                || lost(&a.summary, &b.summary)
                || (a.price.is_some() && a.price != b.price)
                || (a.rarity.is_some() && a.rarity != b.rarity)
                || lost_effect(&a.description, &b.description, stale(&previous))
                || (kind == "item" && {
                    let (stats, body) = meta_data::text::bonuses(&a.description, true);
                    let (next, effect) = meta_data::text::bonuses(&b.description, true);
                    stats.iter().any(|v| !next.contains(v)) || lost(body, effect)
                })
            {
                return Err(format!("同版条目不完整 {kind} {} {}", a.id, a.name).into());
            }
        }
    }
    dict.dictionary_revision = Some(DICTIONARY_REVISION);
    db.save_meta_snapshot(&dict)?;
    Ok(dict)
}

fn save_statistics(db: &Storage, meta: &MetaSnapshot) -> Result<()> {
    if meta.source != "aramhex"
        || meta.patch_version.trim().is_empty()
        || meta.patch_version == "演示"
    {
        return Err("AramHex 统计版本无效".into());
    }
    let previous = db.read_snapshot("aramhex", Some(&meta.patch_version))?;
    let check = |rows: &[ChampionMeta], old: Option<&Vec<ChampionMeta>>| {
        rows.iter().any(|h| !h.spells.is_empty())
            && rows.iter().any(|h| !h.augments.is_empty())
            && old.into_iter().flatten().all(|h| {
                rows.iter().any(|next| {
                    next.id == h.id
                        && (h.spells.is_empty() || !next.spells.is_empty())
                        && (h.augments.is_empty() || !next.augments.is_empty())
                })
            })
    };
    if !check(&meta.champions, previous.as_ref().map(|m| &m.champions))
        || meta.bands.len() != 3
        || ["casual", "mid", "high"].iter().any(|&band| {
            !meta
                .bands
                .get(band)
                .is_some_and(|rows| check(rows, previous.as_ref().and_then(|m| m.bands.get(band))))
        })
        || !meta
            .champions
            .iter()
            .any(|h| meta.equipment.get(&h.id).is_some_and(|v| !v.is_empty()))
        || previous.is_some_and(|old| {
            old.equipment
                .iter()
                .any(|(id, v)| !v.is_empty() && meta.equipment.get(id).is_none_or(Vec::is_empty))
        })
    {
        return Err("AramHex 统计不完整".into());
    }
    db.save_meta_snapshot(meta)
        .map_err(|_| "AramHex 统计写入缓存失败".into())
}

pub(super) enum Event {
    DictionaryFailed,
    Dictionary(MetaSnapshot, bool),
    Finished(
        Option<String>,
        std::result::Result<Option<MetaSnapshot>, String>,
    ),
}
impl Dashboard {
    pub(super) fn refresh_old_dictionary(&mut self) {
        if !stale(&self.dict) || self.sync_rx.is_some() || self.network.saved.is_none() {
            return;
        }
        if self.reserve_upgrade().unwrap_or(false) {
            self.start_sync(false);
        }
    }

    fn reserve_upgrade(&self) -> Result<bool> {
        self.reserve_upgrade_at(chrono::Utc::now().timestamp())
    }

    fn reserve_upgrade_at(&self, now: i64) -> Result<bool> {
        if !stale(&self.dict) {
            return Ok(false);
        }
        // Startup only. Reserve before spawning so crashes also back off.
        // Old patch:revision markers have no deadline and expire immediately.
        let key = "cdragon_upgrade_attempt";
        let prefix = format!("{}:{DICTIONARY_REVISION}:", self.dict.patch_version);
        let mut delay = 300;
        if let Some(marker) = self.db.setting(key)?
            && let Some((start, seconds)) =
                marker.strip_prefix(&prefix).and_then(|s| s.split_once(':'))
            && let (Ok(start), Ok(seconds)) = (start.parse::<i64>(), seconds.parse::<i64>())
            && (300..=86400).contains(&seconds)
            && start <= now
        {
            if now.saturating_sub(start) < seconds {
                return Ok(false);
            }
            delay = (seconds * 2).min(86400);
        }
        self.db
            .save_setting(key, &format!("{prefix}{now}:{delay}"))?;
        Ok(true)
    }

    fn start_sync(&mut self, full: bool) {
        let Some(network) = self.network.saved.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.sync_rx = Some(rx);
        self.sync_status = "正在更新 CDragon 中文字典…".into();
        let path = self.path.clone();
        std::thread::spawn(move || {
            let mut dictionary_error = None;
            let run = || -> Result<_> {
                let db = Storage::open(path).map_err(|_| "打开本地缓存失败")?;
                let dict = refresh_dictionary(&db, || {
                    if full {
                        return meta_data::sync_cdragon_dictionary_with_network(&network);
                    }
                    let old = db
                        .load_latest_meta_snapshot("cdragon")?
                        .ok_or("缺少旧字典")?;
                    meta_data::upgrade_dictionary_with_network(&old, &network)
                })
                .map_err(|e| format!("字典 · {e}"));
                match dict {
                    Ok(dict) => tx.send(Event::Dictionary(dict, full))?,
                    Err(e) if full => {
                        dictionary_error = Some(if e.contains("://") || e.contains('@') {
                            "字典更新失败".into()
                        } else {
                            e
                        });
                        tx.send(Event::DictionaryFailed)?;
                    }
                    Err(e) => return Err(e.into()),
                }
                if !full {
                    return Ok(None);
                }
                let meta = meta_data::sync_aramhex_meta_with_network(&network)?;
                save_statistics(&db, &meta)?;
                Ok(Some(meta))
            };
            let result = run().map_err(|e| {
                let message = e.to_string();
                if message.contains("://") || message.contains('@') {
                    "资料处理失败，请重新同步".into()
                } else {
                    message
                }
            });
            let _ = tx.send(Event::Finished(dictionary_error, result));
        });
    }

    pub(super) fn sync_button(&mut self, ui: &mut Ui) {
        if self.network.pending() {
            if self.page != 4 {
                ui.text("请先在设置中保存资料网络");
            }
        } else if self.sync_rx.is_none() && ui.button("同步最新数据").clicked() {
            self.start_sync(true);
        }
    }
    pub(super) fn sync_feedback(&self, ui: &mut Ui) {
        if !self.sync_status.is_empty() {
            if let Some(reason) = self.sync_status.strip_prefix("同步失败 · ") {
                ui.text("同步失败，保留原数据");
                ui.text(reason);
            } else {
                ui.text(&self.sync_status).muted();
            }
        }
    }
    pub(super) fn poll_sync(&mut self) {
        while let Some(rx) = &self.sync_rx {
            match rx.try_recv() {
                Ok(Event::DictionaryFailed) => {
                    self.sync_status = "字典更新失败，正在同步统计…".into();
                }
                Ok(Event::Dictionary(dict, full)) => {
                    let status = if full {
                        "中文字典已更新，正在同步 AramHex 统计…"
                    } else {
                        "中文字典已更新"
                    };
                    self.assist.reset();
                    self.dict = dict;
                    self.icons = Default::default();
                    self.details.take();
                    self.live_details.take();
                    self.sync_status = status.into();
                }
                Ok(Event::Finished(dictionary_error, result)) => {
                    self.sync_rx = None;
                    if let Ok((_, bytes)) = self.db.db_stats() {
                        self.bytes = bytes;
                    }
                    match result {
                        Ok(None) => self.sync_status = "中文字典已更新".into(),
                        Ok(Some(meta)) => {
                            let selected = self.band_rows().get(self.hero).map(|h| h.id);
                            self.band = 0;
                            self.hero = meta
                                .champions
                                .iter()
                                .position(|h| Some(h.id) == selected)
                                .unwrap_or(0);
                            self.reset_comparison();
                            self.assist.reset();
                            self.meta = meta;
                            self.sync_status = match dictionary_error {
                                Some(e) => format!("统计已更新，字典沿用原数据 · {e}"),
                                None => format!("已同步 {} 位英雄", self.meta.champions.len()),
                            };
                        }
                        Err(e) => {
                            self.sync_status = match dictionary_error {
                                Some(d) => format!("同步失败 · {d}；{e}（请重试）"),
                                None if self.sync_status.starts_with("中文字典已更新") => {
                                    format!("字典已更新，统计沿用原数据 · {e}（请重试）")
                                }
                                None => format!("同步失败 · {e}（请重试）"),
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => {
                    self.sync_rx = None;
                    self.sync_status = "同步线程已退出，点击“同步最新数据”重试".into();
                }
            }
        }
    }
}

#[test]
#[ignore]
fn live_reload() -> Result<()> {
    let dict = refresh_dictionary(
        &Storage::open(":memory:")?,
        meta_data::sync_cdragon_dictionary,
    )?;
    let meta = meta_data::sync_aramhex_meta()?;
    let path = std::env::temp_dir().join(format!(
        "lolhelper-live-{}-{}.db",
        std::process::id(),
        meta.updated_at
    ));
    Storage::open(&path)?.save_meta_pair(&dict, &meta)?;
    let app = Dashboard::load(Storage::open(&path)?, path.display().to_string())?;
    assert_eq!(app.dict, dict);
    assert_eq!(app.meta.champions.len(), meta.champions.len());
    assert_eq!(app.meta.patch_version, meta.patch_version);
    assert_eq!(app.meta.bands.len(), 3);
    assert_eq!(app.meta.equipment.len(), meta.equipment.len());
    for band in ["casual", "mid", "high"] {
        assert!(!app.meta.bands[band].is_empty());
    }
    println!(
        "{} {} heroes {} stats {} augments with descriptions {}",
        dict.patch_version,
        meta.patch_version,
        meta.champions.len(),
        meta.champions
            .iter()
            .map(|x| x.augments.len())
            .sum::<usize>(),
        dict.assets
            .iter()
            .filter(|x| x.icon.starts_with("augment") && !x.description.is_empty())
            .count()
    );
    drop(app);
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn legacy_dictionary_refresh() -> Result<()> {
    for revision in [None, Some(1), Some(2)] {
        check_refresh(revision)?;
    }
    Ok(())
}

#[cfg(test)]
fn check_refresh(revision: Option<u32>) -> Result<()> {
    let path = std::env::temp_dir().join(format!(
        "lolhelper-upgrade-{}-{}.db",
        std::process::id(),
        chrono::Utc::now().timestamp_micros()
    ));
    let db = Storage::open(&path)?;
    let mut old = meta_data::dictionary();
    assert!(!stale(&old));
    assert!(!stale(&meta_data::sample()));
    old.patch_version = "16.24.8469498".into();
    old.dictionary_revision = revision;
    old.updated_at = 1;
    // None is omitted on the wire, exactly as in the legacy payload.
    db.save_meta_snapshot(&old)?;
    let mut app = Dashboard::load(db, path.display().to_string())?;
    assert!(stale(&app.dict));
    app.db.save_meta_snapshot(&app.dict)?;
    assert!(stale(
        &app.db.load_latest_meta_snapshot("cdragon")?.unwrap()
    ));
    assert!(refresh_dictionary(&app.db, || Err("offline".into())).is_err());
    let mut partial = old.clone();
    partial.assets.pop();
    assert!(refresh_dictionary(&app.db, || Ok(partial)).is_err());
    assert_eq!(
        app.db.load_latest_meta_snapshot("cdragon")?,
        Some(old.clone())
    );

    for field in ["spell", "name", "rarity", "price", "description", "summary"] {
        let mut bad = old.clone();
        let kind = match field {
            "rarity" => "augment/",
            "spell" => "spell/",
            _ => "item/",
        };
        let row = bad
            .assets
            .iter_mut()
            .find(|a| a.icon.starts_with(kind))
            .unwrap();
        match field {
            "spell" => row.id = -1,
            "name" => row.name.clear(),
            "rarity" => row.rarity = None,
            "price" => row.price = Some(-1),
            "description" => row.description.clear(),
            _ => row.summary.clear(),
        }
        assert!(refresh_dictionary(&app.db, || Ok(bad)).is_err(), "{field}");
    }
    assert_eq!(
        app.db.load_latest_meta_snapshot("cdragon")?,
        Some(old.clone())
    );
    let mut with_stats = old.clone();
    let item = with_stats
        .assets
        .iter_mut()
        .find(|a| a.icon.starts_with("item/"))
        .unwrap();
    item.description = "45攻击力\n150~200（随等级成长）".into();
    app.db.save_meta_snapshot(&with_stats)?;
    for desc in [
        "150~200（随等级成长）",
        "45攻击力\n额外伤害",
        "45攻击力\n随等级成长",
    ] {
        let mut bad = with_stats.clone();
        bad.assets
            .iter_mut()
            .find(|a| a.icon.starts_with("item/"))
            .unwrap()
            .description = desc.into();
        assert!(refresh_dictionary(&app.db, || Ok(bad)).is_err());
    }
    assert_eq!(
        app.db.load_latest_meta_snapshot("cdragon")?,
        Some(with_stats.clone())
    );
    let mut fresh = with_stats;
    fresh.updated_at += 1;
    let item = fresh
        .assets
        .iter_mut()
        .find(|a| a.icon.starts_with("item/"))
        .unwrap();
    item.description.push_str("\n局内数值待确认");
    let id = item.id;
    app.detail.set(Some(("item", id, None)));
    let dict = refresh_dictionary(&app.db, || Ok(fresh))?;
    let (tx, rx) = mpsc::channel();
    app.sync_rx = Some(rx);
    app.refresh_old_dictionary(); // Must not replace an active receiver.
    tx.send(Event::Dictionary(dict.clone(), true))?;
    tx.send(Event::Finished(None, Err("AramHex offline".into())))?;
    app.poll_sync();
    assert_eq!(app.detail.get(), Some(("item", id, None)));
    assert_eq!(app.dict, dict);
    assert!(app.sync_status.contains("重试"));
    drop(app);
    let mut restarted = Dashboard::load(Storage::open(&path)?, path.display().to_string())?;
    assert_eq!(restarted.dict, dict);
    assert_eq!(dict.dictionary_revision, Some(3));
    assert!(!stale(&restarted.dict));
    restarted.refresh_old_dictionary();
    assert!(restarted.sync_rx.is_none());
    drop(restarted);
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn parser_upgrade_retains_effects() {
    for (old, new) in [
        ("（35% 最大生命值） × 5", "1.75% 最大生命值"),
        (
            "（5~7（随等级成长）） × 3，至多324%",
            "15~21（随等级成长），至多24%",
        ),
        (
            "（（100% 额外攻速 × 5）） × 100最大生命值",
            "每有10%额外攻击速度，获得50最大生命值",
        ),
        (
            "持续2秒的20（远程 × 0.5）移动速度",
            "持续2秒的近战 20 / 远程 10移动速度",
        ),
    ] {
        assert!(!lost_effect(old, new, true));
        assert!(lost_effect(old, new, false));
    }
    for upgrade in [true, false] {
        for (old, bad) in [
            ("额外伤害 = 200% 基础攻击力", "造成额外伤害"),
            ("持续2秒", "持续2层"),
            ("近战 20 / 远程 10", "近战 20 / 近战 10"),
            (
                "大乱斗：近战 × 1，远程 × 1\n海克斯大乱斗：近战 × 1，远程 × 1",
                "海克斯大乱斗：近战 × 1，远程 × 1",
            ),
            ("10% + 0.25% × 穿甲", "10% + 待确认"),
        ] {
            assert!(lost_effect(old, bad, upgrade));
            assert!(!lost_effect(old, &format!("{old}。其他待确认"), upgrade));
        }
    }
}

#[test]
fn revision_is_independent_of_patch() {
    let mut dict = meta_data::dictionary();
    dict.patch_version = "next".into();
    dict.dictionary_revision = Some(DICTIONARY_REVISION - 1);
    assert!(stale(&dict));
    dict.dictionary_revision = Some(DICTIONARY_REVISION + 1);
    assert!(!stale(&dict));
}

#[test]
#[ignore = "requires CDragon and a sqlite3 insert dump of the legacy cdragon row"]
fn upgrade_live() -> Result<()> {
    use std::process::{Command, Stdio};
    let path = std::env::temp_dir().join(format!(
        "upgrade-{}-{}.db",
        std::process::id(),
        chrono::Utc::now().timestamp_micros()
    ));
    let db = Storage::open(&path)?;
    assert!(
        Command::new("sqlite3")
            .arg("-bail")
            .arg(&path)
            .stdin(Stdio::from(std::fs::File::open(std::env::var(
                "LOLHELPER_OLD_SQL"
            )?)?))
            .status()?
            .success()
    );
    let mut app = Dashboard::load(db, path.display().to_string())?;
    let old = app.dict.clone();
    assert!(matches!(old.dictionary_revision, Some(1 | 2)));
    assert!(stale(&old));
    app.refresh_old_dictionary();
    while app.sync_rx.is_some() {
        app.poll_sync();
        assert!(!app.sync_status.contains("正在同步 AramHex"));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    println!("{}", app.sync_status);
    let new = app.db.load_latest_meta_snapshot("cdragon")?.unwrap();
    assert_eq!(new.dictionary_revision, Some(DICTIONARY_REVISION));
    assert!(!stale(&new));
    assert_eq!(new.patch_version, old.patch_version);
    assert_eq!(new, app.dict);
    for kind in ["champion/", "spell/", "item/", "augment/"] {
        for m in [&old, &new] {
            let rows: Vec<_> = m
                .assets
                .iter()
                .filter(|a| a.icon.starts_with(kind))
                .collect();
            println!(
                "{kind} total={} names={} descriptions={} prices={} rarity={} stats={}",
                rows.len(),
                rows.iter().filter(|a| !a.name.is_empty()).count(),
                rows.iter().filter(|a| !a.description.is_empty()).count(),
                rows.iter().filter(|a| a.price.is_some()).count(),
                rows.iter().filter(|a| a.rarity.is_some()).count(),
                rows.iter()
                    .filter(|a| kind == "item/"
                        && !meta_data::text::bonuses(&a.description, true).0.is_empty())
                    .count()
            );
        }
    }
    for (id, marker) in [
        (3048, "10/40/163"),
        (27, "140~300"),
        (1027, "90~250"),
        (6672, "海克斯大乱斗"),
        (226672, "斗魂竞技场"),
        (6696, "× 穿甲"),
        (226696, "20%"),
    ] {
        let kind = if id < 4000 { "augment/" } else { "item/" };
        let a = new
            .assets
            .iter()
            .find(|a| a.id == id && a.icon.starts_with(kind))
            .unwrap();
        println!("{id} {} {}", a.name, a.description);
        assert!(a.description.contains(marker) && !a.description.contains("待确认"));
    }
    for (id, marker) in [(3078, "200% 基础攻击力"), (3153, "目标当前生命值")] {
        let lookup = |dict: &MetaSnapshot| {
            dict.assets
                .iter()
                .find(|a| a.id == id && a.icon.starts_with("item/"))
                .unwrap()
                .description
                .clone()
        };
        let description = lookup(&new);
        println!("{id} {description}");
        // Revision 2 already includes both formulas.
        assert!(description.contains(marker));
        if old.dictionary_revision == Some(1) {
            assert_ne!(description, lookup(&old));
        }
    }
    drop(app);
    let mut restarted = Dashboard::load(Storage::open(&path)?, path.display().to_string())?;
    assert_eq!(restarted.dict, new);
    restarted.refresh_old_dictionary();
    assert!(restarted.sync_rx.is_none());
    drop(restarted);
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn statistics_survive_partial_failure() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    let dict = app.dict.clone();
    let mut stats = meta_data::sample();
    stats.patch_version = "16.24".into();
    stats.updated_at += 1;
    stats.champions[0].spells.push(Recommendation {
        ids: vec![4, 32],
        ..Default::default()
    });
    for band in ["casual", "mid", "high"] {
        stats.bands.insert(band.into(), stats.champions.clone());
    }
    stats
        .equipment
        .insert(stats.champions[0].id, vec![Default::default()]);
    save_statistics(&app.db, &stats)?;
    let (tx, rx) = mpsc::channel();
    app.sync_rx = Some(rx);
    tx.send(Event::DictionaryFailed)?;
    tx.send(Event::Finished(
        Some("字典超时".into()),
        Ok(Some(stats.clone())),
    ))?;
    app.poll_sync();
    assert_eq!(app.dict, dict);
    assert_eq!(app.meta, stats);
    assert!(app.sync_status.contains("统计已更新"));
    let cached = app.db.load_latest_meta_snapshot("aramhex")?.unwrap();
    let mut partial = stats.clone();
    partial.champions.pop();
    assert!(save_statistics(&app.db, &partial).is_err());
    assert_eq!(app.db.load_latest_meta_snapshot("aramhex")?, Some(cached));
    Ok(())
}

#[test]
fn statistics_guard_reload() -> Result<()> {
    let path = std::env::temp_dir().join(format!(
        "hexscope-guard-{}-{}.db",
        std::process::id(),
        chrono::Utc::now().timestamp_micros()
    ));
    let db = Storage::open(&path)?;
    let mut stats = meta_data::sample();
    stats.patch_version = "16.24".into();
    stats.updated_at = 1;
    for h in &mut stats.champions[..2] {
        h.spells.push(Recommendation {
            ids: vec![4, 32],
            ..Default::default()
        });
        stats.equipment.insert(
            h.id,
            vec![Recommendation {
                ids: vec![3118],
                ..Default::default()
            }],
        );
    }
    for band in ["casual", "mid", "high"] {
        stats.bands.insert(band.into(), stats.champions.clone());
    }
    save_statistics(&db, &stats)?;
    let cached = db.load_latest_meta_snapshot("aramhex")?.unwrap();
    let mut dict = meta_data::dictionary();
    dict.patch_version = "16.25".into();
    dict.updated_at = 2;
    refresh_dictionary(&db, || Ok(dict))?;
    let id = stats.champions[0].id;
    for case in 0..6 {
        let mut partial = stats.clone();
        partial.updated_at += 1;
        let high = partial.bands.get_mut("high").unwrap();
        match case {
            0 => {
                high.pop();
            }
            1 => high[0].spells.clear(),
            2 => partial.champions[0].spells.clear(),
            3 => partial.equipment.get_mut(&id).unwrap().clear(),
            4 => high[0].augments.clear(),
            _ => high.clear(),
        }
        assert!(save_statistics(&db, &partial).is_err());
    }
    drop(db);
    let app = Dashboard::load(Storage::open(&path)?, path.display().to_string())?;
    assert_eq!(app.dict.patch_version, "16.25");
    assert_eq!(app.meta, cached);
    stats.updated_at += 1;
    stats.champions[0].spells[0].ids = vec![4, 6];
    save_statistics(&app.db, &stats)?;
    stats.patch_version = "16.25".into();
    stats.updated_at += 1;
    stats.champions[0].spells.clear();
    stats.equipment.remove(&id);
    save_statistics(&app.db, &stats)?;
    drop(app);
    let saved = Storage::open(&path)?
        .load_latest_meta_snapshot("aramhex")?
        .unwrap();
    assert_eq!(saved.patch_version, stats.patch_version);
    assert!(saved.champions[0].spells.is_empty());
    assert!(!saved.equipment.contains_key(&id));
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn statistics_failure_offscreen() -> Result<()> {
    struct Feedback(Dashboard);
    impl App for Feedback {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.sync_feedback(ui);
        }
    }
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    let old = app.meta.clone();
    let (tx, rx) = mpsc::channel();
    app.sync_rx = Some(rx);
    tx.send(Event::Dictionary(meta_data::dictionary(), true))?;
    tx.send(Event::Finished(
        None,
        Err("AramHex hero_spells.json 双召为空".into()),
    ))?;
    app.poll_sync();
    assert_eq!(app.meta, old);
    assert!(app.sync_status.starts_with("字典已更新，统计沿用原数据"));
    let mut ctx = cpui::Context::new(palette(false));
    let mut buf = cpui::Offscreen::new(400., 160., 1.)?;
    let mut view = Feedback(app);
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut view);
    }
    Ok(())
}

#[test]
#[ignore = "requires isolated public fixture"]
fn offline_public_restart() -> Result<()> {
    let path = std::env::var("HEXSCOPE_PUBLIC_COPY")?;
    for first in [true, false] {
        let mut app = Dashboard::load(Storage::open(&path)?, path.clone())?;
        if first {
            app.db.save_setting("fixture_setting", "kept")?;
            if stale(&app.dict) {
                assert!(app.reserve_upgrade()?);
            }
            assert!(refresh_dictionary(&app.db, || Err("offline".into())).is_err());
            let mut partial = app.meta.clone();
            partial.bands.remove("high");
            assert!(save_statistics(&app.db, &partial).is_err());
        } else {
            assert_eq!(app.db.setting("fixture_setting")?.as_deref(), Some("kept"));
            if stale(&app.dict) {
                assert!(!app.reserve_upgrade()?);
            }
            app.refresh_old_dictionary();
        }
        println!(
            "{} {:?} {} / {} {} {} {}",
            app.dict.patch_version,
            app.dict.dictionary_revision,
            app.dict.assets.len(),
            app.meta.patch_version,
            app.meta.champions.len(),
            app.meta.bands.len(),
            app.meta.equipment.len()
        );
        assert_ne!(app.meta.patch_version, "演示");
        assert_ne!(app.dict.patch_version, "演示");
        assert_eq!(app.meta.bands.len(), 3);
        assert!(!app.meta.equipment.is_empty());
        assert!(app.sync_rx.is_none());
    }
    Ok(())
}

#[test]
fn placeholder_cannot_shadow_cache() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let mut stats = meta_data::sample();
    stats.patch_version = "16.24".into();
    db.save_meta_snapshot(&stats)?;
    let mut demo = meta_data::sample();
    demo.updated_at = 100;
    db.save_meta_snapshot(&demo)?;
    assert_eq!(
        Dashboard::load(db, String::new())?.meta.patch_version,
        "16.24"
    );
    Ok(())
}

#[test]
fn dictionary_only_feedback_and_memory_fallback() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    for source in ["aramhex", "cdragon"] {
        assert!(app.db.load_latest_meta_snapshot(source)?.is_none());
    }
    let (tx, rx) = mpsc::channel();
    app.sync_rx = Some(rx);
    tx.send(Event::Dictionary(app.dict.clone(), false))?;
    app.poll_sync();
    assert_eq!(app.sync_status, "中文字典已更新");
    Ok(())
}

#[test]
fn upgrade_retry_schedule() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    app.dict.patch_version = "1".into();
    app.dict.dictionary_revision = None;
    app.db.save_setting(
        "cdragon_upgrade_attempt",
        &format!("1:{DICTIONARY_REVISION}"),
    )?;
    let mut now = 1000;
    for delay in [
        300, 600, 1200, 2400, 4800, 9600, 19200, 38400, 76800, 86400, 86400,
    ] {
        assert!(app.reserve_upgrade_at(now)?);
        now += delay;
        assert!(!app.reserve_upgrade_at(now - 1)?);
    }
    assert!(app.reserve_upgrade_at(now)?);
    Ok(())
}

#[test]
#[ignore = "requires isolated public fixture"]
fn public_cache_recovery() -> Result<()> {
    let path = std::env::var("HEXSCOPE_PUBLIC_COPY")?;
    let open = || Dashboard::load(Storage::open(&path)?, path.clone());
    let app = open()?;
    assert!(stale(&app.dict));
    assert!(app.reserve_upgrade_at(1000)?);
    assert!(refresh_dictionary(&app.db, || Err("offline".into())).is_err());
    let old = app.dict.clone();
    drop(app);
    let app = open()?;
    assert_eq!(app.dict, old);
    assert!(!app.reserve_upgrade_at(1299)?);
    assert!(app.reserve_upgrade_at(1300)?);
    let upgraded = refresh_dictionary(&app.db, || Ok(old))?;
    drop(app);
    let app = open()?;
    assert_eq!(app.dict, upgraded);
    assert!(!app.reserve_upgrade_at(100000)?);
    for original in [&app.dict, &app.meta] {
        let latest = || app.db.load_latest_meta_snapshot(&original.source);
        let mut next = original.clone();
        next.patch_version = "next".into();
        next.updated_at += 1;
        let mut partial = next.clone();
        partial.bands.clear();
        partial.champions.truncate(1);
        partial.assets.truncate(1);
        app.db.save_meta_snapshot(&partial)?;
        assert_eq!(latest()?.as_ref(), Some(original));
        assert_eq!(
            app.db.read_snapshot(&original.source, Some("next"))?,
            Some(partial)
        );
        next.equipment.clear();
        app.db.save_meta_snapshot(&next)?;
        assert_eq!(latest()?, Some(next));
    }
    Ok(())
}
