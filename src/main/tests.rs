use super::*;
use std::time::Duration;

#[test]
fn explicit_remote_is_a_separate_command() {
    assert!(
        Cli::try_parse_from([
            "crabfarm",
            "remote",
            "--peer",
            "worker",
            "build",
            "--release"
        ])
        .is_ok()
    );
    assert!(Cli::try_parse_from(["crabfarm", "remote", "--peer", "worker", "test"]).is_ok());
    // Even an old or unknown action must reach the retirement message.
    let legacy = Cli::try_parse_from(["crabfarm", "remote", "--peer", "worker", "run"]).unwrap();
    assert!(matches!(legacy.cmd, Cmd::Remote { .. }));
}

#[test]
fn status_watch_cli_flags_parse_and_validate() {
    let plain = Cli::try_parse_from(["crabfarm", "status"]).unwrap();
    assert!(matches!(
        plain.cmd,
        Cmd::Status {
            watch: false,
            interval: None,
            ..
        }
    ));

    let watch = Cli::try_parse_from(["crabfarm", "status", "--watch"]).unwrap();
    assert!(matches!(
        watch.cmd,
        Cmd::Status {
            watch: true,
            interval: None,
            ..
        }
    ));

    let short = Cli::try_parse_from(["crabfarm", "status", "-w", "-n", "0.5"]).unwrap();
    assert!(matches!(
        short.cmd,
        Cmd::Status {
            watch: true,
            interval: Some(d), ..
        } if d == Duration::from_millis(500)
    ));

    // `--interval` without `--watch` is rejected.
    assert!(Cli::try_parse_from(["crabfarm", "status", "--interval", "2"]).is_err());
    // Out-of-range intervals are rejected.
    assert!(Cli::try_parse_from(["crabfarm", "status", "--watch", "--interval", "0"]).is_err());
}

#[test]
fn doctor_dump_cli_flags_parse_and_validate() {
    let plain = Cli::try_parse_from(["crabfarm", "doctor"]).unwrap();
    assert!(matches!(
        plain.cmd,
        Cmd::Doctor {
            fix: false,
            dump: false,
            out: None,
            log_lines: None,
            ..
        }
    ));

    let dump = Cli::try_parse_from([
        "crabfarm",
        "doctor",
        "--dump",
        "--out",
        "diag.txt",
        "--log-lines",
        "50",
    ])
    .unwrap();
    assert!(matches!(
        dump.cmd,
        Cmd::Doctor {
            fix: false,
            dump: true,
            out: Some(_),
            log_lines: Some(50),
            ..
        }
    ));

    // `--dump` conflicts with `--fix`, and `--out`/`--log-lines` require `--dump`.
    assert!(Cli::try_parse_from(["crabfarm", "doctor", "--fix", "--dump"]).is_err());
    assert!(Cli::try_parse_from(["crabfarm", "doctor", "--out", "diag.txt"]).is_err());
    assert!(Cli::try_parse_from(["crabfarm", "doctor", "--log-lines", "50"]).is_err());
}

#[test]
fn ui_cli_command_is_available_without_flags() {
    assert!(Cli::try_parse_from(["crabfarm", "ui"]).is_ok());
    assert!(Cli::try_parse_from(["crabfarm", "ui", "--wait"]).is_err());
}

#[test]
fn management_commands_are_discoverable_and_validate_arguments() {
    for args in [
        "settings show --json",
        "settings build-mode prefer-local",
        "settings capacity --slots 4 --local-slots 2 --accept-remote false",
        "activity --destination serving --limit 10 --search demo --json",
        "status --json",
        "machines test worker --reverse",
        "machines check-coordinator worker --path .",
        "route test --demo --path .",
        "cache relocate ./cache --empty",
        "node --restart",
        "doctor --maintain --path .",
        "farm addresses",
    ] {
        assert!(
            Cli::try_parse_from(std::iter::once("crabfarm").chain(args.split_whitespace())).is_ok(),
            "{args}"
        );
    }
    for args in [
        "status --watch --json",
        "node --stop --restart",
        "cache relocate ./cache --empty --migrate",
        "cache relocate ./cache",
        "settings capacity --slots 4",
        "doctor --fix --maintain",
    ] {
        assert!(
            Cli::try_parse_from(std::iter::once("crabfarm").chain(args.split_whitespace()))
                .is_err(),
            "{args}"
        );
    }
}

#[test]
fn js_transform_cli_is_narrow() {
    let base = [
        "crabfarm",
        "js",
        "transform",
        "--esbuild",
        "/e",
        "--esbuild-version",
        "0.25.12",
        "--esbuild-blake3",
        "00",
        "--target",
        "es2020",
        "--out",
        "o.js",
    ];
    let with = |extra: &[&str]| {
        let mut args = base.to_vec();
        args.extend_from_slice(extra);
        Cli::try_parse_from(args)
    };
    assert!(with(&["--loader", "tsx", "a.tsx"]).is_ok());
    assert!(with(&["--loader", "ts", "--sourcemap", "inline", "a.ts"]).is_ok());
    // Only the four loaders, only the inline map, a positive bounded timeout.
    assert!(with(&["--loader", "css", "a.css"]).is_err());
    assert!(with(&["--loader", "ts", "--sourcemap", "external", "a.ts"]).is_err());
    assert!(with(&["--loader", "ts", "--timeout-secs", "0", "a.ts"]).is_err());
    assert!(with(&["--loader", "ts", "--bundle", "a.ts"]).is_err());
    assert!(with(&["--loader", "ts"]).is_err());
    assert!(Cli::try_parse_from(["crabfarm", "js", "pin", "esbuild"]).is_ok());
    assert!(Cli::try_parse_from(["crabfarm", "js", "pin", "--save", "esbuild"]).is_ok());
    assert!(Cli::try_parse_from(["crabfarm", "js", "worker", "add", "esbuild"]).is_ok());
    assert!(Cli::try_parse_from(["crabfarm", "js", "worker", "list"]).is_ok());
    assert!(Cli::try_parse_from(["crabfarm", "js", "worker", "remove", "0.28.2"]).is_ok());
    assert!(
        Cli::try_parse_from([
            "crabfarm",
            "js",
            "transform",
            "--farm",
            "--loader",
            "ts",
            "--target",
            "es2022",
            "--out",
            "o.js",
            "a.ts",
        ])
        .is_ok()
    );
}
