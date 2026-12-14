//! Resolve ordinary and linked worktrees without starting even Git on the build path.
use super::{Registration, registered};
use crate::{proto::CargoAction, remote_build};
use anyhow::{Context, Result, bail};
use std::{ffi::OsString, fs, path::Path};

fn coordinator(home: &Path, cwd: &Path) -> Result<Option<String>> {
    for dir in cwd.canonicalize()?.ancestors() {
        let marker = dir.join(".git");
        if !marker.try_exists()? {
            continue;
        }
        let git = if marker.is_dir() {
            marker
        } else {
            let text = fs::read_to_string(marker)?;
            dir.join(
                text.trim_end()
                    .strip_prefix("gitdir: ")
                    .context("invalid Git worktree pointer")?,
            )
        };
        let common = match fs::read_to_string(git.join("commondir")) {
            Ok(path) => git.join(path.trim_end()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => git,
            Err(e) => return Err(e.into()),
        };
        return Ok(match registered(home, &common.canonicalize()?)? {
            Some(Registration::Remote { peer, .. }) => Some(peer),
            _ => None,
        });
    }
    Ok(None)
}

fn options(args: &[OsString]) -> Option<remote_build::Options> {
    let mut args = args.iter();
    let action = match args.next()?.to_str()? {
        "build" | "b" => CargoAction::Build,
        "check" | "c" => CargoAction::Check,
        "test" | "t" => CargoAction::Test,
        "clippy" => CargoAction::Clippy,
        _ => return None,
    };
    let mut release = false;
    let mut bin = None;
    let mut json = false;
    while let Some(arg) = args.next() {
        match arg.to_str()? {
            "--release" | "-r" if !release => release = true,
            "--bin" if bin.is_none() => bin = Some(args.next()?.to_str()?.to_owned()),
            flag if flag.starts_with("--bin=") && bin.is_none() => bin = Some(flag[6..].to_owned()),
            "--message-format=json" if !json => json = true,
            "--message-format" if !json && args.next()? == "json" => json = true,
            _ => return None,
        }
    }
    Some(remote_build::Options {
        action,
        release,
        bin,
        json,
        symbols: false,
        runtime: vec![],
    })
}

pub(super) fn dispatch(
    home: &Path,
    cwd: &Path,
    target: Option<&Path>,
    args: &[OsString],
) -> Result<Option<i32>> {
    if !home.join("cargo-route-repos").try_exists()?
        || args.is_empty()
        || matches!(
            args[0].to_str(),
            Some(
                "--version"
                    | "-V"
                    | "-vV"
                    | "--help"
                    | "-h"
                    | "help"
                    | "metadata"
                    | "locate-project"
                    | "tree"
                    | "clean"
                    | "fmt"
                    | "--list"
            )
        )
    {
        return Ok(None);
    }
    let peer = match coordinator(home, cwd)? {
        Some(peer) => peer,
        None if target.is_some_and(|dir| dir != cwd) => match coordinator(home, target.unwrap())? {
            Some(peer) => peer,
            None => return Ok(None),
        },
        None => return Ok(None),
    };
    eprintln!("Remote Build coordinator: {peer} (no local fallback)");
    let Some(options) = options(args) else {
        bail!(
            "unsupported Cargo invocation; use build, check, test or clippy with --release, --bin or --message-format=json from the approved directory"
        );
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime
        .block_on(remote_build::submit_from(home, &peer, options))
        .map(Some)
}
