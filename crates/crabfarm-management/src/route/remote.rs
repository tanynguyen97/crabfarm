//! Resolve ordinary and linked worktrees without starting even Git on the build path.
use super::{Registration, registered};
use crate::{proto::CargoAction, remote_build};
use anyhow::{Result, bail};
use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
};

fn git_common(cwd: &Path) -> Option<PathBuf> {
    for dir in cwd.canonicalize().ok()?.ancestors() {
        let marker = dir.join(".git");
        if !marker.try_exists().ok()? {
            continue;
        }
        let git = if marker.is_dir() {
            marker
        } else {
            let text = fs::read_to_string(marker).ok()?;
            dir.join(
                text.trim_end_matches(['\r', '\n'])
                    .strip_prefix("gitdir: ")?,
            )
        };
        let common = match fs::read_to_string(git.join("commondir")) {
            Ok(path) => git.join(path.trim_end_matches(['\r', '\n'])),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => git,
            Err(_) => return None,
        };
        return common
            .is_dir()
            .then(|| common.canonicalize().ok())
            .flatten();
    }
    None
}

fn strip_ascii_prefix<'a>(arg: &'a OsStr, prefix: &str) -> Option<&'a OsStr> {
    debug_assert!(prefix.is_ascii());
    let tail = arg.as_encoded_bytes().strip_prefix(prefix.as_bytes())?;
    // SAFETY: the bytes come from this OsStr, split immediately after ASCII.
    Some(unsafe { OsStr::from_encoded_bytes_unchecked(tail) })
}

// Cargo accepts clusters such as `-vCdir` and `-qC dir`. Only the
// valueless global short flags can precede C within the same token.
fn directory_arg(arg: &OsStr) -> Option<&OsStr> {
    let bytes = arg.as_encoded_bytes();
    let cluster = bytes.strip_prefix(b"-")?;
    let start = 1 + cluster
        .iter()
        .take_while(|b| matches!(b, b'v' | b'q'))
        .count();
    let tail = bytes.get(start..)?.strip_prefix(b"C")?;
    let tail = tail.strip_prefix(b"=").unwrap_or(tail);
    // SAFETY: tail comes from this OsStr, split immediately after ASCII.
    Some(unsafe { OsStr::from_encoded_bytes_unchecked(tail) })
}

/// Policy lookup only: overrides do not become eligible for remote execution.
fn policy_dirs(cwd: &Path, args: &[OsString]) -> Vec<PathBuf> {
    let mut effective = cwd.to_path_buf();
    let mut manifests = Vec::new();
    let mut args = args.iter();
    let mut global = true;
    while let Some(arg) = args.next() {
        let bytes = arg.as_encoded_bytes();
        if arg == "--" {
            break;
        }
        if matches!(arg.to_str(), Some("--config" | "-Z" | "--color")) {
            args.next();
        } else if let Some(path) = global.then(|| directory_arg(arg)).flatten() {
            if !path.is_empty() {
                effective = cwd.join(path);
            } else if let Some(path) = args.next() {
                effective = cwd.join(path);
            }
        } else if arg == "--manifest-path" {
            manifests.extend(args.next().map(|path| path.as_os_str()));
        } else if let Some(path) = strip_ascii_prefix(arg, "--manifest-path=") {
            manifests.push(path);
        } else if !bytes.starts_with(b"-") && !bytes.starts_with(b"+") {
            global = false;
        }
    }
    let mut dirs = vec![cwd.to_path_buf(), effective.clone()];
    if manifests.is_empty() {
        if let Some(dir) = effective
            .ancestors()
            .find(|dir| dir.join("Cargo.toml").is_file())
        {
            dirs.push(dir.to_path_buf());
        }
    } else {
        for manifest in manifests {
            let path = effective.join(manifest);
            dirs.extend(path.parent().map(Path::to_path_buf));
            dirs.extend(
                path.canonicalize()
                    .ok()
                    .and_then(|p| p.parent().map(Path::to_path_buf)),
            );
        }
    }
    dirs.dedup();
    dirs
}

fn local_only(args: &[OsString]) -> bool {
    match args {
        [] => true,
        [arg]
            if matches!(
                arg.to_str(),
                Some("--version" | "-V" | "-vV" | "--help" | "-h" | "help" | "--list" | "version")
            ) =>
        {
            true
        }
        [cmd, flag]
            if matches!(cmd.to_str(), Some("build" | "check" | "test"))
                && (flag == "--help" || flag == "-h") =>
        {
            true
        }
        [cmd, ..] => matches!(
            cmd.to_str(),
            Some("metadata" | "locate-project" | "tree" | "clean")
        ),
    }
}

fn options(args: &[OsString]) -> Option<remote_build::Options> {
    let mut args = args.iter();
    let action = match args.next()?.to_str()? {
        "build" | "b" => CargoAction::Build,
        "check" | "c" => CargoAction::Check,
        "test" | "t" => CargoAction::Test,
        "clippy" => CargoAction::Clippy,
        "nextest" if args.next()? == "run" => CargoAction::Nextest,
        _ => return None,
    };
    let mut release = false;
    let mut bin = None;
    let mut json = false;
    let mut verification = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_str()? {
            "--release" | "-r" if !release => release = true,
            "--bin" if bin.is_none() => bin = Some(args.next()?.to_str()?.to_owned()),
            flag if flag.starts_with("--bin=") && bin.is_none() => bin = Some(flag[6..].to_owned()),
            "--message-format=json" if !json => json = true,
            "--message-format" if !json && args.next()? == "json" => json = true,
            "--" => {
                verification.push("--".into());
                verification.extend(
                    args.map(|arg| arg.to_str().map(str::to_owned))
                        .collect::<Option<Vec<_>>>()?,
                );
                break;
            }
            value => verification.push(value.to_owned()),
        }
    }
    crabfarm_compiler::remote_workspace::verification_args(action, &verification, release).ok()?;
    if action == CargoAction::Build && !verification.is_empty() {
        return None;
    }
    Some(remote_build::Options {
        action,
        release,
        bin,
        json,
        symbols: false,
        runtime: vec![],
        args: verification,
    })
}

pub(super) fn dispatch(home: &Path, cwd: &Path, args: &[OsString]) -> Result<Option<i32>> {
    if local_only(args) || !home.join("cargo-route-repos").try_exists()? {
        return Ok(None);
    }
    for dir in policy_dirs(cwd, args) {
        if let Some(common) = git_common(&dir)
            && let Some(Registration::Remote { peer, .. }) = registered(home, &common)?
        {
            return submit(home, &peer, args).map(Some);
        }
    }
    Ok(None)
}

fn submit(home: &Path, peer: &str, args: &[OsString]) -> Result<i32> {
    eprintln!("Remote Build coordinator: {peer} (no local fallback)");
    let Some(options) = options(args) else {
        bail!(
            "unsupported Cargo invocation for Remote Build; use bounded check, test, clippy or nextest run options (see docs/REMOTE-BUILD.md). Workspace input approval is a separate prerequisite; no local fallback"
        );
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(remote_build::submit_from(home, peer, options))
}

#[cfg(test)]
mod tests {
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
}
