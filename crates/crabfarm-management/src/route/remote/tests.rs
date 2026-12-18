use super::*;

#[test]
fn ccm_verification_invocations_are_supported() {
    for command in [
        vec!["check", "-p", "ccm-protocols", "--profile", "dev-run"],
        vec!["check", "--all-targets", "--profile", "dev-run"],
        vec![
            "clippy",
            "--all-targets",
            "--profile",
            "dev-run",
            "--",
            "-D",
            "warnings",
        ],
        vec![
            "nextest",
            "run",
            "--test",
            "unit",
            "--cargo-profile",
            "dev-run",
        ],
        vec!["test", "-p", "ccm-routing", "--lib", "--profile", "dev-run"],
    ] {
        let args = command.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(options(&args).is_some(), "{command:?}");
    }
    for command in [
        vec!["check", "--manifest-path", "Cargo.toml"],
        vec!["check", "--config", "foo=bar"],
        vec!["test", "--", "--format", "terse"],
        vec![
            "nextest",
            "run",
            "--cargo-profile",
            "dev-run",
            "--",
            "--nocapture",
        ],
    ] {
        let args = command.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(
            options(&args).is_none(),
            "dangerous or unsupported {command:?}"
        );
    }
}
