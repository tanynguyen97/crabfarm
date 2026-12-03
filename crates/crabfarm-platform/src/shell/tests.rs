use super::*;

#[test]
fn missing_directory_is_refused_before_any_launch() {
    let mut launched = false;
    let result = open_with(Path::new("definitely-not-a-real-directory"), |_, _| {
        launched = true;
        Ok(())
    });
    assert!(result.is_err());
    assert!(!launched, "no file manager may start for a missing target");
}

#[test]
fn existing_directory_is_handed_to_the_platform_command() {
    let dir = tempfile::tempdir().unwrap();
    let mut seen: Option<(String, std::path::PathBuf)> = None;
    open_with(dir.path(), |program, path| {
        seen = Some((program.to_string(), path.to_path_buf()));
        Ok(())
    })
    .unwrap();
    let (program, path) = seen.unwrap();
    assert_eq!(program, super::program());
    assert_eq!(path, dir.path());
    assert!(
        ["explorer.exe", "open", "xdg-open"].contains(&program.as_str()),
        "unexpected file manager {program}"
    );
}
