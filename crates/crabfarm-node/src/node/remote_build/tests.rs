use super::*;

#[test]
fn cargo_paths_only_strip_safe_drive_prefixes() {
    assert_eq!(
        cargo_path(Path::new(r"\\?\O:\Build Space\workspace")).unwrap(),
        Path::new(r"O:\Build Space\workspace")
    );
    for bad in [
        r"\\?\UNC\server\share",
        r"\\?\O:\normal.\workspace",
        r"\\?\O:\normal \workspace",
        r"\\?\O:\NUL.txt\workspace",
        r"O:relative",
    ] {
        assert!(cargo_path(Path::new(bad)).is_err(), "{bad}");
    }
    let long = format!(r"O:\{}\{}", "a".repeat(128), "b".repeat(128));
    assert!(cargo_path(Path::new(&long)).is_err());
}
