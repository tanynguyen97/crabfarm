use super::*;

fn args(action: CargoAction, values: &[&str]) -> Vec<String> {
    let result = values.iter().map(|v| (*v).into()).collect::<Vec<_>>();
    verification_args(action, &result, false).unwrap();
    result
}

#[test]
fn accepts_ccm_arguments_and_preserves_them() {
    let values = args(
        CargoAction::Clippy,
        &[
            "-p",
            "ccm-routing",
            "--all-targets",
            "--profile",
            "dev-run",
            "--",
            "-D",
            "warnings",
        ],
    );
    assert_eq!(values[0], "-p");
    assert!(
        verification_args(
            CargoAction::Nextest,
            &args(
                CargoAction::Nextest,
                &["--test", "unit", "--cargo-profile", "dev-run"]
            ),
            false
        )
        .is_ok()
    );
}

#[test]
fn rejects_shell_and_unbounded_options() {
    assert!(
        verification_args(
            CargoAction::Check,
            &["--manifest-path".into(), "x".into()],
            false
        )
        .is_err()
    );
    assert!(
        verification_args(
            CargoAction::Clippy,
            &["--".into(), "--config".into(), "x".into()],
            false
        )
        .is_err()
    );
    assert!(
        verification_args(
            CargoAction::Nextest,
            &[
                "--cargo-profile".into(),
                "dev-run".into(),
                "--".into(),
                "--nocapture".into()
            ],
            false
        )
        .is_err()
    );
}
