//! Opt-in, machine-local Cargo routing shared by Git worktrees.
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize)]
struct Install {
    cargo: PathBuf,
    crabfarm: PathBuf,
    home: PathBuf,
}

#[derive(Debug, Default, Clone)]
pub struct Status {
    pub installed: bool,
    pub on_path: bool,
    pub registered: bool,
    pub bypassed: bool,
    pub common_dir: Option<PathBuf>,
}

impl Status {
    pub fn summary(&self) -> &'static str {
        if !self.installed {
            "Cargo dispatcher is not installed."
        } else if !self.on_path {
            "Cargo dispatcher installed, but not first on this process's PATH. Open a new terminal; check aliases and IDE Cargo paths."
        } else if self.bypassed {
            "Cargo routing is bypassed by CRABFARM_ROUTE=off."
        } else if self.registered {
            "Cargo routing enabled for this repository and all its worktrees (build, check, test, clippy)."
        } else {
            "Cargo dispatcher active; this repository is not enabled."
        }
    }
}

fn cargo_name() -> &'static str {
    if cfg!(windows) { "cargo.exe" } else { "cargo" }
}
fn shim_dir(home: &Path) -> PathBuf {
    home.join("cargo-route")
}
fn same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Never choose the installed dispatcher as the underlying Cargo.
pub fn real_cargo(home: &Path) -> anyhow::Result<PathBuf> {
    let shim = shim_dir(home).join(cargo_name());
    if let Ok(install) = load_install(home) {
        anyhow::ensure!(
            install.cargo.is_file() && !same(&install.cargo, &shim),
            "underlying Cargo unavailable"
        );
        return Ok(install.cargo);
    }
    path_cargo()
        .into_iter()
        .find(|p| !same(p, &shim) && !p.parent().is_some_and(|d| d.join("install.json").is_file()))
        .context("cannot find real Cargo on PATH")
}

fn path_cargo() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .filter(|d| !d.as_os_str().is_empty())
                .map(|d| d.join(cargo_name()))
                .filter(|p| p.is_file())
                .collect()
        })
        .unwrap_or_default()
}
fn load_install(home: &Path) -> anyhow::Result<Install> {
    Ok(serde_json::from_slice(&std::fs::read(
        shim_dir(home).join("install.json"),
    )?)?)
}

fn write_setting(file: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    // Unique writer paths avoid racing secfile's fixed .tmp name.
    let temporary = file.with_extension(format!("{:032x}.tmp", rand::random::<u128>()));
    crate::secfile::write_private(&temporary, bytes)?;
    if let Err(error) = std::fs::rename(&temporary, file) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

/// Git discovery is bounded, read-only and cannot be redirected by hook variables.
pub fn common_dir(cwd: &Path) -> Option<PathBuf> {
    let mut command = Command::new("git");
    command
        .current_dir(cwd)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        command.env_remove(name);
    }
    crate::proctree::configure(&mut command);
    let mut child = command.spawn().ok()?;
    let mut tree = match crate::proctree::ProcessTree::adopt_std(&child) {
        Ok(tree) => tree,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                tree.finished();
                if !status.success() {
                    return None;
                }
                use std::io::Read;
                let mut text = String::new();
                child
                    .stdout
                    .take()?
                    .take(32768)
                    .read_to_string(&mut text)
                    .ok()?;
                return PathBuf::from(text.trim()).canonicalize().ok();
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                tree.kill();
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn registration(home: &Path, common: &Path) -> PathBuf {
    let text = common.to_string_lossy();
    let key = if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.into_owned()
    };
    home.join("cargo-route-repos")
        .join(format!("{}.json", blake3::hash(key.as_bytes()).to_hex()))
}

pub fn set_enabled(home: &Path, cwd: &Path, enabled: bool) -> anyhow::Result<()> {
    anyhow::ensure!(
        cwd.is_absolute() && cwd.is_dir(),
        "choose an absolute repository directory"
    );
    let common = common_dir(cwd).context("choose a directory inside a Git repository")?;
    let file = registration(home, &common);
    if enabled {
        write_setting(&file, &serde_json::to_vec(&common)?)?;
    } else {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

pub fn status(home: &Path, cwd: &Path) -> Status {
    let common = if cwd.is_absolute() && cwd.is_dir() {
        common_dir(cwd)
    } else {
        None
    };
    Status {
        installed: load_install(home).is_ok_and(|i| {
            i.cargo.is_file()
                && i.crabfarm.is_file()
                && !same(&i.cargo, &shim_dir(home).join(cargo_name()))
        }) && shim_dir(home).join(cargo_name()).is_file(),
        on_path: path_cargo()
            .first()
            .is_some_and(|p| same(p, &shim_dir(home).join(cargo_name()))),
        registered: common.as_ref().is_some_and(|p| {
            std::fs::read(registration(home, p))
                .ok()
                .and_then(|b| serde_json::from_slice::<PathBuf>(&b).ok())
                .is_some_and(|stored| same(&stored, p))
        }),
        bypassed: std::env::var_os("CRABFARM_ROUTE").is_some_and(|v| v == "off"),
        common_dir: common,
    }
}

/// Explicit opt-in only. Uses a copy of the CLI, detected by its Cargo filename.
pub fn install(home: &Path, crabfarm: &Path) -> anyhow::Result<String> {
    let crabfarm = crabfarm.canonicalize()?;
    anyhow::ensure!(crabfarm.is_file(), "Crabfarm executable unavailable");
    // Keep the proxy's filename: on Unix Cargo may be a symlink to rustup,
    // whose dispatch depends on argv[0] being `cargo`, not `rustup`.
    let cargo = std::env::current_dir()?.join(real_cargo(home)?);
    let dir = shim_dir(home);
    let shim = dir.join(cargo_name());
    anyhow::ensure!(
        !shim.is_symlink() && !dir.join("install.json").is_symlink(),
        "refusing symlinked dispatcher files"
    );
    anyhow::ensure!(!same(&cargo, &shim), "refusing recursive Cargo routing");
    std::fs::create_dir_all(&dir)?;
    if shim.exists() {
        anyhow::ensure!(
            load_install(home).is_ok(),
            "unrecognized cargo dispatcher; not overwriting it"
        );
    }
    anyhow::ensure!(
        !same(&crabfarm, &shim),
        "install routing from the Crabfarm CLI, not its dispatcher"
    );
    // Publish a complete executable, never truncate an existing working dispatcher.
    let temporary = dir.join(format!("cargo-{:032x}.tmp", rand::random::<u128>()));
    let publish = (|| -> std::io::Result<()> {
        let mut source = std::fs::File::open(&crabfarm)?;
        let mut dest = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        std::io::copy(&mut source, &mut dest)?;
        dest.sync_all()?;
        drop(dest);
        std::fs::set_permissions(&temporary, std::fs::metadata(&crabfarm)?.permissions())?;
        std::fs::rename(&temporary, &shim)
    })();
    if let Err(error) = publish {
        let _ = std::fs::remove_file(&temporary);
        return Err(error.into());
    }
    write_setting(
        &dir.join("install.json"),
        &serde_json::to_vec(&Install {
            cargo,
            crabfarm,
            home: home.canonicalize()?,
        })?,
    )?;
    #[cfg(windows)]
    {
        crate::pathenv::prepend(&mut crate::pathenv::RegistryEnv, &dir.to_string_lossy())?;
        Ok("Cargo dispatcher installed at the front of user PATH. Open a new terminal and run crabfarm route status. System PATH, aliases and absolute IDE paths may still bypass it.".into())
    }
    #[cfg(not(windows))]
    {
        Ok(format!(
            "Cargo dispatcher installed. Add this line before Cargo in your shell setup (no profile changed):\n{}",
            crate::pathenv::shell_line(&dir)
        ))
    }
}

pub fn uninstall(home: &Path) -> anyhow::Result<String> {
    let dir = shim_dir(home);
    let shim = dir.join(cargo_name());
    if shim.exists() {
        load_install(home).context("unrecognized dispatcher; not removing it")?;
    }
    #[cfg(windows)]
    crate::pathenv::remove(&mut crate::pathenv::RegistryEnv, &dir.to_string_lossy())?;
    for file in [shim, dir.join("install.json")] {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok("Cargo dispatcher removed. Repository registrations retained. On Unix remove its PATH line if you added one.".into())
}

pub fn supported(args: &[OsString]) -> bool {
    let Some(args) = args
        .iter()
        .map(|a| a.to_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    crate::cargo_cmd::subcommand_index(&args).is_some_and(|i| {
        matches!(
            args[i].as_str(),
            "build" | "b" | "check" | "c" | "test" | "t" | "clippy"
        )
    })
}

/// Reject unsupported/ambiguous target selection rather than opting in another repo.
pub fn target_dir(cwd: &Path, args: &[OsString]) -> Option<PathBuf> {
    let mut target = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].to_str()?;
        if a == "--" {
            break;
        }
        if a == "-C" || a.starts_with("-C") {
            return None;
        }
        let manifest = if a == "--manifest-path" {
            i += 1;
            Some(args.get(i)?.as_os_str())
        } else {
            a.strip_prefix("--manifest-path=").map(OsStr::new)
        };
        if let Some(manifest) = manifest {
            if target.is_some() {
                return None;
            }
            let path = cwd.join(manifest).canonicalize().ok()?;
            if !path.is_file() {
                return None;
            }
            target = Some(path.parent()?.to_path_buf());
        }
        i += 1;
    }
    Some(target.unwrap_or_else(|| cwd.to_path_buf()))
}

pub fn dispatch(exe: &Path, args: &[OsString]) -> anyhow::Result<i32> {
    let install: Install = serde_json::from_slice(&std::fs::read(
        exe.parent()
            .context("dispatcher directory")?
            .join("install.json"),
    )?)?;
    anyhow::ensure!(
        install.cargo.is_file() && !same(&install.cargo, exe),
        "underlying Cargo unavailable; reinstall routing"
    );
    let cwd = std::env::current_dir()?;
    let target = target_dir(&cwd, args);
    let routed = supported(args)
        && target.as_ref().is_some_and(|p| {
            let status = status(&install.home, p);
            status.registered && !status.bypassed
        });
    let mut command = if routed && install.crabfarm.is_file() {
        let mut c = Command::new(&install.crabfarm);
        c.arg("cargo")
            .env("CRABFARM_REAL_CARGO", &install.cargo)
            .env("CRABFARM_HOME", &install.home);
        c
    } else {
        if routed {
            eprintln!("crabfarm: routing fallback: crabfarm unavailable; using local Cargo");
        } else if supported(args) && target.is_none() {
            eprintln!("crabfarm: routing fallback: ambiguous target; using ordinary Cargo");
        }
        Command::new(&install.cargo)
    };
    command.args(args);
    wait(&mut command)
}

/// Inherited console/stdin/output, bounded child lifetime. Never kill by name.
pub fn wait(command: &mut Command) -> anyhow::Result<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
    let mut child = tokio::process::Command::from(std::mem::replace(command, Command::new("cargo"))).spawn()?;
    let mut tree = match crate::proctree::ProcessTree::adopt(&child) {
        Ok(tree) => tree,
        Err(e) => { let _ = child.kill().await; let _ = child.wait().await; return Err(e); }
    };
    tokio::select! {
        status = child.wait() => {
            let status = status?;
            tree.finished();
            #[cfg(unix)]
            if let Some(signal) = { use std::os::unix::process::ExitStatusExt; status.signal() } { return Ok(128 + signal); }
            Ok(status.code().unwrap_or(1))
        }
        _ = tokio::signal::ctrl_c() => {
            tree.kill(); let _ = child.kill().await; let _ = child.wait().await;
            Ok(130)
        }
        _ = tokio::time::sleep(Duration::from_secs(24 * 3600)) => {
            tree.kill(); let _ = child.kill().await; let _ = child.wait().await;
            bail!("Cargo child exceeded 24-hour timeout")
        }
    }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_is_not_a_manifest_target() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("nested");
        std::fs::create_dir(&directory).unwrap();
        let args = vec![
            OsString::from("build"),
            OsString::from("--manifest-path"),
            directory.into_os_string(),
        ];
        assert!(target_dir(temp.path(), &args).is_none());
    }

    #[test]
    fn manifest_target_and_ambiguous_directory_are_conservative() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("Cargo.toml"), "[package]").unwrap();
        let args = |s: &[&str]| s.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            target_dir(temp.path(), &args(&["test", "--manifest-path=Cargo.toml"])),
            Some(temp.path().canonicalize().unwrap())
        );
        assert!(target_dir(temp.path(), &args(&["-C", "elsewhere", "build"])).is_none());
        assert!(target_dir(temp.path(), &args(&["build", "--manifest-path", "missing"])).is_none());
        assert_eq!(
            target_dir(
                temp.path(),
                &args(&["test", "--", "--manifest-path=missing"])
            ),
            Some(temp.path().to_path_buf())
        );
    }

    fn git(cwd: &Path, args: &[&str]) {
        let mut command = Command::new("git");
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
        ] {
            command.env_remove(name);
        }
        command
            .current_dir(cwd)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        assert_eq!(wait(&mut command).unwrap(), 0);
    }

    #[test]
    fn registration_covers_current_and_future_external_worktrees_not_clones() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("main");
        let home = temp.path().join("home");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init"]);
        git(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "fixture",
            ],
        );
        set_enabled(&home, &root, true).unwrap();
        let worktree = temp.path().join("external");
        git(
            &root,
            &["worktree", "add", "--detach", worktree.to_str().unwrap()],
        );
        assert_eq!(common_dir(&root), common_dir(&worktree));
        assert!(status(&home, &worktree).registered);
        let clone = temp.path().join("clone");
        git(
            temp.path(),
            &["clone", root.to_str().unwrap(), clone.to_str().unwrap()],
        );
        assert!(!status(&home, &clone).registered);
        set_enabled(&home, &worktree, false).unwrap();
        assert!(!status(&home, &root).registered);
        assert!(
            !home.join("cargo-route").exists(),
            "registration must not install or change PATH"
        );
    }
    #[test]
    fn routes_only_builtin_compile_commands() {
        let args = |s: &[&str]| s.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(supported(&args(&[
            "+nightly",
            "--color",
            "always",
            "test",
            "--",
            "--nocapture"
        ])));
        for command in ["build", "b", "check", "c", "test", "t", "clippy"] {
            assert!(supported(&args(&[command])));
        }
        for command in ["fmt", "metadata", "crabfarm", "my-build", "--version"] {
            assert!(!supported(&args(&[command])));
        }
    }
}
