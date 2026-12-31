//! Machine-local repository inventory and explicit, bounded Cargo probes.
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    path: PathBuf,
    common: PathBuf,
}

#[derive(Clone)]
pub struct Repository {
    pub path: PathBuf,
    pub enabled: bool,
    pub available: bool,
    pub coordinator: Option<String>,
}

fn saved(home: &Path) -> anyhow::Result<Vec<Saved>> {
    match std::fs::read(home.join("repositories.json")) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(error) => Err(error.into()),
    }
}

pub fn remember(home: &Path, path: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        path.is_absolute() && path.is_dir(),
        "choose an absolute repository directory"
    );
    let common = crate::route::common_dir(path).context("choose a Git repository")?;
    let mut entries = saved(home)?;
    let entry = Saved {
        path: path.canonicalize()?,
        common: common.clone(),
    };
    if let Some(old) = entries.iter_mut().find(|entry| entry.common == common) {
        if old.path == entry.path {
            return Ok(());
        }
        *old = entry;
    } else {
        entries.push(entry);
    }
    save(home, &entries)
}

fn save(home: &Path, entries: &[Saved]) -> anyhow::Result<()> {
    let file = home.join("repositories.json");
    let temporary = home.join(format!("repositories-{:032x}.tmp", rand::random::<u128>()));
    crate::secfile::write_private(&temporary, &serde_json::to_vec(&entries)?)?;
    if let Err(error) = std::fs::rename(&temporary, file) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

pub fn list(home: &Path) -> anyhow::Result<Vec<Repository>> {
    let mut entries = saved(home)?;
    let previous_count = entries.len();
    // Import existing CLI opt-ins, without changing or enabling anything.
    match std::fs::read_dir(home.join("cargo-route-repos")) {
        Ok(files) => {
            for file in files {
                let file = file?;
                if file.path().extension().is_none_or(|ext| ext != "json") {
                    continue;
                }
                // A bad record must not take down the desktop snapshot. Dispatch
                // still refuses it when looking up an identified repository.
                let Ok(record) = std::fs::read(file.path()).and_then(|bytes| {
                    Ok(serde_json::from_slice::<crate::route::Registration>(
                        &bytes,
                    )?)
                }) else {
                    continue;
                };
                let common = record.common().to_path_buf();
                if !entries.iter().any(|entry| entry.common == common) {
                    // A normal Git repository has .git as its common directory.
                    // Bare repositories remain visible but cannot run Cargo probes.
                    let path = if common.file_name().is_some_and(|name| name == ".git") {
                        common.parent().unwrap_or(&common).to_path_buf()
                    } else {
                        common.clone()
                    };
                    entries.push(Saved { path, common });
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    if entries.len() != previous_count {
        save(home, &entries)?;
    }
    let mut result: Vec<_> = entries
        .into_iter()
        .map(|entry| {
            let available = crate::route::common_dir(&entry.path).as_ref() == Some(&entry.common);
            let record = crate::route::registered(home, &entry.common).ok().flatten();
            Repository {
                available,
                enabled: record.is_some(),
                coordinator: record
                    .as_ref()
                    .and_then(crate::route::Registration::coordinator)
                    .map(str::to_owned),
                path: entry.path,
            }
        })
        .collect();
    result.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(result)
}

fn git(path: &Path, args: &[&std::ffi::OsStr]) -> anyhow::Result<()> {
    let mut command = Command::new("git");
    isolate_git(&mut command);
    command.current_dir(path).args(args);
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        command.env_remove(name);
    }
    let output = crabfarm_platform::capture::run(&mut command, Duration::from_secs(30), 65536)?;
    anyhow::ensure!(output.status.success(), "Git probe failed");
    Ok(())
}

fn isolate_git(command: &mut Command) {
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        command.env_remove(name);
    }
}

mod npm;

/// Safe, fixed diagnostics that can be displayed without exposing probe output.
#[derive(Debug)]
pub enum ProbeIssue {
    MissingManifest,
    NpmManifest,
    NpmScript,
    NpmUnavailable,
    NpmFailed,
    NpmCheckFailed,
    NpmTestFailed,
    NpmCleanup,
}

impl ProbeIssue {
    pub fn message(&self) -> &'static str {
        match self {
            Self::MissingManifest => {
                "Repository test skipped: select a root containing Cargo.toml or package.json. No remote test ran."
            }
            Self::NpmManifest => "Could not read a valid package.json for the npm check.",
            Self::NpmScript => {
                "No npm check to run. Declare scripts.check or scripts.test in package.json."
            }
            Self::NpmUnavailable => {
                "Could not run npm. Install Node.js and npm, and make sure npm is on PATH."
            }
            Self::NpmFailed => {
                "Local npm check failed or timed out. Verify your installed dependencies and run the selected npm script in a terminal for details. No remote test ran."
            }
            Self::NpmCheckFailed => {
                "Local npm run check failed or timed out. Verify your installed dependencies and run npm run check in a terminal for details. No remote test ran."
            }
            Self::NpmTestFailed => {
                "Local npm test failed or timed out. Verify your installed dependencies and run npm test in a terminal for details. No remote test ran."
            }
            Self::NpmCleanup => {
                "Could not clean up the temporary npm check directory. No remote test ran."
            }
        }
    }
}

impl std::fmt::Display for ProbeIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for ProbeIssue {}

/// Explicit user action: may execute trusted repository build scripts. Never
/// changes routing, starts a node or installs a compiler. Output is not exposed.
pub fn test(home: &Path, path: &Path, cli: &Path, demo: bool) -> anyhow::Result<&'static str> {
    let route = crate::route::status(home, path);
    anyhow::ensure!(
        route.coordinator.is_none(),
        crate::route::LegacyRouteBlocked::Probe
    );
    anyhow::ensure!(
        route.registered && route.common_dir.is_some(),
        "repository must be enabled"
    );
    if !demo && !path.join("Cargo.toml").is_file() {
        if path.join("package.json").is_file() {
            return npm::test(home, path);
        }
        return Err(ProbeIssue::MissingManifest.into());
    }
    anyhow::ensure!(cli.is_file(), "companion CLI unavailable");
    // Resolve before creating anything: do not automatically download toolchains.
    let output = crabfarm_platform::capture::run(
        Command::new("rustup")
            .current_dir(path)
            .args(["which", "rustc"]),
        Duration::from_secs(10),
        32768,
    )?;
    anyhow::ensure!(output.status.success(), "installed compiler required");
    let compiler = PathBuf::from(String::from_utf8(output.stdout)?.trim());
    let toolchain = compiler
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .context("installed rustup toolchain required")?;
    probe(home, path, demo, |cwd, target| {
        let mut command = Command::new(cli);
        command
            .current_dir(cwd)
            .args(["cargo", "check", "--offline", "--jobs", "2", "--target-dir"])
            .arg(target);
        if !demo {
            command.arg("--locked");
        }
        command
            .env("CRABFARM_HOME", home)
            .env("RUSTUP_TOOLCHAIN", toolchain);
        let output =
            crabfarm_platform::capture::run(&mut command, Duration::from_secs(120), 1024 * 1024)?;
        anyhow::ensure!(output.status.success(), "Cargo probe failed");
        Ok(())
    })
}

fn probe(
    home: &Path,
    path: &Path,
    demo: bool,
    run: impl FnOnce(&Path, &Path) -> anyhow::Result<()>,
) -> anyhow::Result<&'static str> {
    let root = home
        .join("repository-tests")
        .join(format!("{:032x}", rand::random::<u128>()));
    std::fs::create_dir_all(&root)?;
    let worktree = root.join("worktree");
    let mut added = false;
    let result = (|| {
        let cwd = if demo {
            git(
                path,
                &[
                    "-c".as_ref(),
                    "core.hooksPath=".as_ref(),
                    "worktree".as_ref(),
                    "add".as_ref(),
                    "--detach".as_ref(),
                    "--no-checkout".as_ref(),
                    worktree.as_os_str(),
                    "HEAD".as_ref(),
                ],
            )?;
            added = true;
            std::fs::create_dir_all(worktree.join("src"))?;
            std::fs::write(
                worktree.join("Cargo.toml"),
                "[package]\nname = \"crabfarm_repository_demo\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n",
            )?;
            std::fs::write(
                worktree.join("src/lib.rs"),
                "#![no_std]\npub fn crabfarm_demo() -> u32 { 42 }\n",
            )?;
            &worktree
        } else {
            path
        };
        run(cwd, &root.join("target"))?;
        Ok(if demo {
            "Demo check passed in an isolated worktree. This does not prove remote execution; inspect Activity for routing and fallback."
        } else {
            "Repository check passed. This does not prove remote execution; inspect Activity for routing and fallback."
        })
    })();
    // Only our random worktree and output are removed, never the user's tree.
    if added {
        git(
            path,
            &[
                "worktree".as_ref(),
                "remove".as_ref(),
                "--force".as_ref(),
                worktree.as_os_str(),
            ],
        )?;
    }
    std::fs::remove_dir_all(&root)?;
    result
}

#[cfg(test)]
mod tests;
