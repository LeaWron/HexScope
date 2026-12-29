pub fn riot_code(code: &str) -> &str {
    match code {
        "EUW" => "EUW1",
        "NA" => "NA1",
        "JP" => "JP1",
        "EUNE" => "EUN1",
        "LAN" => "LA1",
        "LAS" => "LA2",
        "ME" => "ME1",
        "OC" | "OCE" => "OC1",
        "BR" => "BR1",
        "TR" => "TR1",
        "PH" => "PH2",
        "SG" => "SG2",
        "TH" => "TH2",
        "TW" => "TW2",
        "VN" => "VN2",
        _ => code,
    }
}

pub fn cn_region(raw: &str) -> Option<String> {
    let id = raw.trim().to_ascii_uppercase();
    let code = ["TENCENT_", "TENCENT-", "CN_", "CN-"]
        .iter()
        .find_map(|prefix| id.strip_prefix(prefix))
        .unwrap_or(&id);
    match code {
        "NJ100" | "GZ100" | "CQ100" | "TJ100" | "TJ101" | "HN1" | "HN10" | "HN2" | "BGP1"
        | "BGP2" | "PREPBE" => Some(code.to_owned()),
        "PBE" if code != id => Some("TENCENT_PBE".into()),
        _ => None,
    }
}

pub fn canonical_platform_key(raw: &str) -> String {
    let id = raw.trim().to_ascii_uppercase();
    if let Some(code) = cn_region(&id) {
        return if code == "TENCENT_PBE" {
            "TENCENT:PBE".into()
        } else {
            code
        };
    }
    match riot_code(&id) {
        "PBE1" => "RIOT:PBE1".into(),
        code => code.to_owned(),
    }
}

pub fn same_platform(a: &str, b: &str) -> bool {
    let key = canonical_platform_key(a);
    !key.is_empty()
        && key != "TENCENT"
        && (matches!(key.as_str(), "TENCENT:PBE" | "RIOT:PBE1")
            || key.bytes().all(|c| c.is_ascii_alphanumeric()))
        && key == canonical_platform_key(b)
}

#[test]
fn operator_boundaries() {
    for (a, b) in [
        ("NA", "NA1"),
        ("EUNE", "EUN1"),
        ("LAN", "LA1"),
        ("LAS", "LA2"),
        ("ME", "ME1"),
        ("OCE", "OC1"),
        ("CN_PBE", "TENCENT_PBE"),
        ("CN-HN10", "HN10"),
    ] {
        assert!(same_platform(a, b));
    }
    for b in ["PBE", "PBE1"] {
        assert!(!same_platform("TENCENT_PBE", b));
    }
}
