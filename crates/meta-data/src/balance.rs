// Map 12 baseline with the Mayhem overrides applied field by field.
// Sources, attribution and licensing for the data are in NOTICE.txt.
// The sheet is tied to the game data patch, independent of the rank band.
use core_model::MetaSnapshot;
use std::{collections::BTreeMap, sync::LazyLock};

const PATCH: &str = "16.24";
static VALUES: LazyLock<BTreeMap<i64, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("mayhem_16_24.json")).expect("Mayhem balance table")
});

/// Resolve at display time. A cached statistics row and its hash must survive
/// a reload unchanged, including when only the dictionary has been updated.
pub fn mayhem_balance(stats: &MetaSnapshot, dict: &MetaSnapshot, hero: i64) -> &'static str {
    let build = dict.patch_version.as_str();
    let compatible = matches!(build, "" | "演示")
        || build == PATCH
        || build
            .strip_prefix(PATCH)
            .and_then(|s| s.strip_prefix('.'))
            .is_some_and(|s| {
                s.split('.')
                    .all(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            });
    if stats.source != "aramkit" || stats.patch_version != PATCH || !compatible {
        return "";
    }
    VALUES.get(&hero).map_or("", String::as_str)
}

#[test]
fn mayhem_overrides_and_cache() {
    assert_eq!(VALUES.len(), 149);
    assert!(
        VALUES
            .iter()
            .all(|(id, text)| *id > 0 && !text.is_empty() && !text.contains('@'))
    );
    assert_eq!(VALUES[&245], "输出 +5% · 韧性 +10%");
    assert!(VALUES[&115].contains("输出 -10% · 承伤 +10%"));
    assert!(VALUES[&412].contains("灵魂叠 3 层"));
    assert!(VALUES[&1].contains("承伤、护盾无额外修正"));
    let mut m = crate::sample();
    let mut dict = crate::dictionary();
    for (patch, source) in [
        ("16.23", "aramkit"),
        ("16.240", "aramkit"),
        ("16.24", "cdragon"),
        ("16.25", "aramkit"),
    ] {
        m.patch_version = patch.into();
        m.source = source.into();
        assert!(mayhem_balance(&m, &dict, 245).is_empty());
    }
    m.patch_version = PATCH.into();
    assert_eq!(mayhem_balance(&m, &dict, 245), VALUES[&245]);
    assert!(mayhem_balance(&m, &dict, 999999).is_empty());
    dict.patch_version = "16.24.8469498".into();
    assert_eq!(mayhem_balance(&m, &dict, 245), VALUES[&245]);
    for version in ["16.25", "16.240", "16.24.bad", "16.24."] {
        dict.patch_version = version.into();
        assert!(mayhem_balance(&m, &dict, 245).is_empty());
    }
}
