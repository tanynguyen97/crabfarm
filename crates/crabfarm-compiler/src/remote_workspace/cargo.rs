//! A closed argument grammar shared by producer and coordinator. Never a shell command.
use super::*;

fn text(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

fn feature(value: &str) -> bool {
    text(value)
        && value.split([',', ' ']).all(|part| {
            !part.is_empty() && part.split('/').count() <= 2 && part.split('/').all(bin_name)
        })
}

/// Validate before upload and again before any coordinator process is launched.
pub fn verification_args(action: CargoAction, args: &[String], release: bool) -> Result<()> {
    ensure!(
        args.len() <= 128 && args.iter().map(String::len).sum::<usize>() <= 8192,
        "too many Remote Build arguments"
    );
    let nextest = action == CargoAction::Nextest;
    let test = matches!(action, CargoAction::Test | CargoAction::Nextest);
    let mut iter = args.iter();
    let mut workspace = false;
    let mut excluded = false;
    let mut profile = release;
    let mut filter = false;
    while let Some(arg) = iter.next() {
        ensure!(text(arg), "invalid Remote Build argument");
        if arg == "--" {
            let trailing: Vec<_> = iter.cloned().collect();
            return validate_trailing(action, &trailing).and_then(|()| {
                ensure!(!excluded || workspace, "--exclude requires --workspace");
                Ok(())
            });
        }
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
        match flag {
            "--workspace" if inline.is_none() => workspace = true,
            "--lib"
            | "--bins"
            | "--tests"
            | "--examples"
            | "--benches"
            | "--all-targets"
            | "--all-features"
            | "--no-default-features"
            | "--locked"
            | "--offline"
                if inline.is_none() => {}
            "--no-run" | "--no-fail-fast" if test && inline.is_none() => (),
            "--package" | "-p" | "--exclude" | "--test" | "--example" | "--bench"
            | "--features" | "-F" | "--profile" | "--cargo-profile" => {
                let value = inline
                    .or_else(|| iter.next().map(String::as_str))
                    .context("missing Remote Build option value")?;
                match flag {
                    "--features" | "-F" => ensure!(feature(value), "invalid feature selection"),
                    "--profile" if !nextest => {
                        ensure!(
                            !profile && bin_name(value),
                            "conflicting or invalid Cargo profile"
                        );
                        profile = true;
                    }
                    "--cargo-profile" if nextest => {
                        ensure!(
                            !profile && bin_name(value),
                            "conflicting or invalid Cargo profile"
                        );
                        profile = true;
                    }
                    // Nextest's --profile selects its runner configuration, not a Cargo profile.
                    "--profile" if nextest => ensure!(bin_name(value), "invalid Nextest profile"),
                    "--cargo-profile" => anyhow::bail!("--cargo-profile requires nextest run"),
                    _ => {
                        ensure!(
                            bin_name(value),
                            "only literal package and target names are supported"
                        );
                        excluded |= flag == "--exclude";
                    }
                }
            }
            _ if test && !arg.starts_with('-') && !filter => filter = true,
            _ => anyhow::bail!(
                "unsupported Remote Build verification option (see docs/REMOTE-BUILD.md)"
            ),
        }
    }
    ensure!(!excluded || workspace, "--exclude requires --workspace");
    Ok(())
}

fn validate_trailing(action: CargoAction, args: &[String]) -> Result<()> {
    ensure!(
        args.iter().all(|arg| text(arg)),
        "invalid trailing argument"
    );
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match action {
            CargoAction::Clippy => {
                let lint = if matches!(arg.as_str(), "-D" | "-W" | "-A" | "-F") {
                    iter.next().context("missing Clippy lint")?.as_str()
                } else {
                    ["-D", "-W", "-A", "-F"]
                        .iter()
                        .find_map(|prefix| arg.strip_prefix(prefix))
                        .context("only lint levels may follow clippy --")?
                };
                ensure!(lint.split("::").all(bin_name), "invalid Clippy lint name");
            }
            CargoAction::Test => match arg.as_str() {
                "--exact" | "--nocapture" | "--show-output" | "--ignored" | "--include-ignored" => {
                }
                "--skip" => {
                    ensure!(
                        iter.next().is_some_and(|v| text(v)),
                        "missing test skip filter"
                    );
                }
                "--test-threads" => {
                    ensure!(
                        iter.next()
                            .and_then(|v| v.parse::<u8>().ok())
                            .is_some_and(|n| (1..=8).contains(&n)),
                        "test threads must be between 1 and 8"
                    );
                }
                value if value.starts_with("--test-threads=") => {
                    ensure!(
                        value[15..]
                            .parse::<u8>()
                            .ok()
                            .is_some_and(|n| (1..=8).contains(&n)),
                        "test threads must be between 1 and 8"
                    );
                }
                value if !value.starts_with('-') => (),
                _ => anyhow::bail!("unsupported test harness option"),
            },
            // Nextest accepts trailing test name filters, not libtest options.
            CargoAction::Nextest => {
                ensure!(!arg.starts_with('-'), "unsupported Nextest test filter")
            }
            _ => anyhow::bail!("trailing arguments require test, nextest run or clippy"),
        }
    }
    Ok(())
}

/// Apply only validated arguments. Resource/network/output policy remains coordinator-owned.
pub fn cargo_args(request: &CargoRequest) -> Result<Vec<String>> {
    verification_args(request.action, &request.args, request.release)?;
    ensure!(
        request.action != CargoAction::Build || request.args.is_empty(),
        "extended selectors require a verification command"
    );
    ensure!(
        !request.json || request.action != CargoAction::Nextest,
        "Nextest JSON output is unsupported"
    );
    let mut args: Vec<String> = match request.action {
        CargoAction::Build => vec!["build".into()],
        CargoAction::Check => vec!["check".into()],
        CargoAction::Test => vec!["test".into()],
        CargoAction::Clippy => vec!["clippy".into()],
        CargoAction::Nextest => vec!["run".into()],
    };
    for (flag, required) in [
        ("--locked", request.registry),
        ("--offline", !request.registry),
    ] {
        if required
            && !request
                .args
                .iter()
                .take_while(|arg| *arg != "--")
                .any(|arg| arg == flag)
        {
            args.push(flag.into());
        }
    }
    args.push("--color=never".into());
    if request.action != CargoAction::Nextest {
        args.push("-j2".into());
        args.push(
            if request.json {
                "--message-format=json"
            } else {
                "--message-format=short"
            }
            .into(),
        );
    } else {
        args.extend(["--build-jobs=2".into(), "--test-threads=2".into()]);
    }
    if request.release {
        args.push("--release".into());
    }
    if let Some(bin) = &request.bin {
        ensure!(bin_name(bin), "invalid binary name");
        args.extend(["--bin".into(), bin.clone()]);
    }
    args.extend(request.args.iter().cloned());
    Ok(args)
}

#[cfg(test)]
mod tests {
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
}
