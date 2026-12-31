use super::*;

#[test]
fn prefers_check_and_falls_back_to_test_only_when_check_is_absent() {
    let dir = tempfile::tempdir().unwrap();
    for (manifest, expected) in [
        (
            r#"{"scripts":{"test":"node test.js","check":"node check.js"}}"#,
            Script::Check,
        ),
        (r#"{"scripts":{"test":"node test.js"}}"#, Script::Test),
    ] {
        std::fs::write(dir.path().join("package.json"), manifest).unwrap();
        assert_eq!(script(dir.path()).unwrap(), expected);
    }
    std::fs::write(dir.path().join("package.json"), "{").unwrap();
    assert!(matches!(script(dir.path()), Err(ProbeIssue::NpmManifest)));
}

#[test]
fn npm_command_uses_only_selected_script_and_separate_scratch() {
    let root = Path::new("checkout");
    let scratch = Path::new("scratch");
    let command = command(root, scratch, Script::Check);
    assert_eq!(command.get_current_dir(), Some(root));
    assert!(command.get_args().eq([
        "--offline",
        "--ignore-scripts",
        "--no-update-notifier",
        "run",
        "check",
    ]));
    assert!(command.get_envs().any(|(key, value)| {
        key == "npm_config_cache" && value == Some(scratch.join("npm-cache").as_os_str())
    }));
}

#[test]
fn failure_diagnostics_name_the_selected_npm_script() {
    assert!(matches!(Script::Check.failed(), ProbeIssue::NpmCheckFailed));
    assert!(Script::Check.failed().message().contains("npm run check"));
    assert!(matches!(Script::Test.failed(), ProbeIssue::NpmTestFailed));
    assert!(Script::Test.failed().message().contains("npm test"));
}
