pub const PREVIEW: bool = match option_env!("HEXSCOPE_LOCAL_PREVIEW") {
    Some(value) => matches!(value.as_bytes(), b"1"),
    None => false,
};

pub const DIRECTORY: &str = if PREVIEW {
    "HexScope-Preview"
} else {
    "lolhelper"
};
pub const TITLE: &str = if PREVIEW {
    "HexScope · 本地开发版"
} else {
    "HexScope · 海克斯大乱斗"
};

#[test]
fn local_profile_paths() {
    let root = std::path::Path::new("mock");
    let expected = if option_env!("HEXSCOPE_LOCAL_PREVIEW") == Some("1") {
        "HexScope-Preview"
    } else {
        "lolhelper"
    };
    assert_eq!(root.join(DIRECTORY), root.join(expected));
    assert_eq!(TITLE.contains("本地开发版"), expected == "HexScope-Preview");
}
