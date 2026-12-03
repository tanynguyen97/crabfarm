use super::*;

#[test]
fn capture_preserves_stdout_and_rejects_unsuccessful_children() {
    let rustc = || Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()));
    let mut version = rustc();
    version.arg("--version");
    assert!(
        run_capture(version, Duration::from_secs(30))
            .unwrap()
            .starts_with("rustc ")
    );

    let mut invalid = rustc();
    invalid.arg("--crabfarm-invalid-option");
    assert!(run_capture(invalid, Duration::from_secs(30)).is_err());
}
