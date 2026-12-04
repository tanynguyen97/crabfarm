use super::*;

#[test]
fn lifecycle_records_are_persistent_and_bounded() {
    let path = std::env::temp_dir().join(format!(
        "crabfarm-ui-diagnostics-{}.log",
        std::process::id()
    ));
    append(&path, "startup").unwrap();
    append(&path, "hide_to_tray").unwrap();
    append(&path, "clean_exit exit_code=0").unwrap();
    let contents = fs::read_to_string(&path).unwrap();
    assert!(contents.contains("startup"));
    assert!(contents.contains("hide_to_tray"));
    assert!(contents.contains("clean_exit exit_code=0"));
    for _ in 0..40 {
        append(&path, &"x".repeat(16 * 1024)).unwrap();
    }
    assert!(fs::metadata(&path).unwrap().len() <= LIMIT);
    fs::remove_file(path).unwrap();
}
