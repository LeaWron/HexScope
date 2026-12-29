// Map 12 baseline with the Mayhem overrides applied field by field.
// Sources, attribution and licensing for the data are in NOTICE.txt.
// The sheet is tied to the game data patch, independent of the rank band.
use core_model::MetaSnapshot;
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(serde::Deserialize)]
struct Balance {
    patch: String,
    values: BTreeMap<i64, String>,
}
static TABLE: LazyLock<Balance> = LazyLock::new(|| {
    serde_json::from_str(include_str!("mayhem_16_24.json")).expect("Mayhem balance table")
});

fn patch_key(version: &str) -> Option<String> {
    let parts: Vec<_> = version.split('.').collect();
    if !(2..=4).contains(&parts.len())
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(parts[..2].join("."))
}

/// Read mayhem_MAJOR_MINOR.json from dir. Missing versions return None.
pub fn load_mayhem_balance_for_patch(
    dir: &std::path::Path,
    version: &str,
) -> std::io::Result<Option<BTreeMap<i64, String>>> {
    let Some(key) = patch_key(version) else {
        return Ok(None);
    };
    let path = dir.join(format!("mayhem_{}.json", key.replace('.', "_")));
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((key == TABLE.patch).then(|| TABLE.values.clone()));
        }
        Err(e) => return Err(e),
    };
    let table: Balance = serde_json::from_slice(&bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if table.patch != key {
        return Ok(None);
    }
    if table.values.is_empty()
        || table
            .values
            .iter()
            .any(|(&id, v)| id <= 0 || v.trim().is_empty() || v.contains('@') || v.contains("{{"))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "平衡数据无效",
        ));
    }
    Ok(Some(table.values))
}

pub fn balance_sheet(dir: &std::path::Path, stats: &MetaSnapshot, dict: &MetaSnapshot) -> BTreeMap<i64, String> {
    let build = dict.patch_version.as_str();
    if !matches!(build, "" | "演示") && patch_key(build) != patch_key(&stats.patch_version) {
        return BTreeMap::new();
    }
    load_mayhem_balance_for_patch(dir, &stats.patch_version)
        .ok().flatten().unwrap_or_default()
}

pub fn mayhem_balance(stats: &MetaSnapshot, dict: &MetaSnapshot, hero: i64) -> &'static str {
    let build = dict.patch_version.as_str();
    let matches_patch = |v| patch_key(v).as_deref() == Some(TABLE.patch.as_str());
    if !matches_patch(&stats.patch_version)
        || !(matches!(build, "" | "演示") || matches_patch(build))
    {
        return "";
    }
    TABLE.values.get(&hero).map_or("", String::as_str)
}

#[test]
fn mayhem_overrides_and_cache() {
    assert_eq!(TABLE.values.len(), 149);
    assert!(
        TABLE
            .values
            .iter()
            .all(|(id, text)| *id > 0 && !text.is_empty() && !text.contains('@'))
    );
    assert_eq!(TABLE.values[&245], "输出 +5% · 韧性 +10%");
    assert!(TABLE.values[&115].contains("输出 -10% · 承伤 +10%"));
    assert!(TABLE.values[&412].contains("灵魂叠 3 层"));
    assert!(TABLE.values[&1].contains("承伤、护盾无额外修正"));
    let mut m = crate::sample();
    let mut dict = crate::dictionary();
    for (patch, source) in [
        ("16.23", "aramkit"),
        ("16.240", "aramkit"),
        ("16.25", "aramkit"),
    ] {
        m.patch_version = patch.into();
        m.source = source.into();
        assert!(mayhem_balance(&m, &dict, 245).is_empty());
    }
    m.source = "cdragon".into();
    m.patch_version = format!("{}.1", TABLE.patch);
    assert_eq!(mayhem_balance(&m, &dict, 245), TABLE.values[&245]);
    m.patch_version = TABLE.patch.clone();
    assert_eq!(mayhem_balance(&m, &dict, 245), TABLE.values[&245]);
    assert!(mayhem_balance(&m, &dict, 999999).is_empty());
    dict.patch_version = "16.24.8469498".into();
    assert_eq!(mayhem_balance(&m, &dict, 245), TABLE.values[&245]);
    for version in ["16.25", "16.240", "16.24.bad", "16.24."] {
        dict.patch_version = version.into();
        assert!(mayhem_balance(&m, &dict, 245).is_empty());
    }
}

#[test]
fn external_balance() -> std::io::Result<()> {
    let dir = std::env::temp_dir().join(format!("mayhem-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let load = |v| load_mayhem_balance_for_patch(&dir, v);
    assert_eq!(load("16.24")?.unwrap(), TABLE.values);
    assert!(load("17.1")?.is_none());
    let path = dir.join("mayhem_17_1.json");
    std::fs::write(&path, r#"{"patch":"17.1","values":{"245":"new"}}"#)?;
    assert_eq!(load("17.1.23")?.unwrap()[&245], "new");
    let mut stats = MetaSnapshot::default();
    stats.patch_version = "17.1".into();
    let mut dict = MetaSnapshot::default();
    dict.patch_version = "17.1.23".into();
    assert_eq!(balance_sheet(&dir, &stats, &dict)[&245], "new");
    dict.patch_version = "16.24".into();
    assert!(balance_sheet(&dir, &stats, &dict).is_empty());
    std::fs::write(&path, r#"{"patch":"16.24","values":{"245":"old"}}"#)?;
    assert!(load("17.1")?.is_none());
    std::fs::remove_dir_all(dir)
}
