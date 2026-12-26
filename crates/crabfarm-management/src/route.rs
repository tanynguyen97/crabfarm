//! Opt-in, machine-local Cargo routing shared by Git worktrees.
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Serialize, Deserialize)]
struct Install {
    cargo: PathBuf,
    crabfarm: PathBuf,
    home: PathBuf,
    #[serde(default)]
    remote_build: bool,
    #[serde(default)]
    blocks_legacy_remote: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Status {
    pub installed: bool,
    pub on_path: bool,
    pub registered: bool,
    pub coordinator: Option<String>,
    /// Legacy JSON compatibility key. Whole-project coordinator approval no
    /// longer exists, so status always reports this as unavailable.
    pub approval: RouteApproval,
    /// Legacy JSON compatibility key. Always false after coordinator retirement.
    pub remote_capable: bool,
    pub bypassed: bool,
    pub common_dir: Option<PathBuf>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum RouteApproval {
    #[default]
    Unavailable,
}

impl RouteApproval {
    pub fn profile(self) -> Option<&'static str> {
        None
    }
}

impl Status {
    pub fn summary(&self) -> &'static str {
        if self.coordinator.is_some() {
            "Remote Build is retired for this repository and all its worktrees. Use `crabfarm route migrate` to preview wrapper routing; refresh an old dispatcher with `crabfarm route install` first."
        } else if !self.installed {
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

pub fn dispatcher_blocks_legacy(home: &Path) -> bool {
    // This capability is written by the installer only after publishing its shim.
    load_install(home)
        .is_ok_and(|install| install.blocks_legacy_remote && same(&install.home, home))
        && shim_dir(home).join(cargo_name()).is_file()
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
    let output =
        crabfarm_platform::capture::run(&mut command, Duration::from_secs(3), 32768).ok()?;
    if !output.status.success() {
        return None;
    }
    PathBuf::from(String::from_utf8(output.stdout).ok()?.trim())
        .canonicalize()
        .ok()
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

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Registration {
    Wrapper(PathBuf),
    Remote { common: PathBuf, peer: String },
}

impl Registration {
    pub(crate) fn common(&self) -> &Path {
        match self {
            Self::Wrapper(path) | Self::Remote { common: path, .. } => path,
        }
    }

    pub(crate) fn coordinator(&self) -> Option<&str> {
        match self {
            Self::Remote { peer, .. } => Some(peer),
            Self::Wrapper(_) => None,
        }
    }
}

pub(crate) fn registered(home: &Path, common: &Path) -> anyhow::Result<Option<Registration>> {
    let bytes = match std::fs::read(registration(home, common)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let record: Registration = serde_json::from_slice(&bytes)?;
    if let Registration::Remote { peer, .. } = &record {
        validate_peer(peer)?;
    }
    anyhow::ensure!(
        same(record.common(), common),
        "repository registration mismatch"
    );
    Ok(Some(record))
}

fn validate_peer(peer: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !peer.trim().is_empty() && peer.len() <= 256 && !peer.chars().any(char::is_control),
        "provide a coordinator name or node ID"
    );
    Ok(())
}

pub fn set_remote(_home: &Path, _cwd: &Path, _peer: &str) -> anyhow::Result<()> {
    bail!(
        "`crabfarm route remote` is retired. Use `crabfarm route migrate` for a saved Remote Build route, or `crabfarm route enable` for a new wrapper route."
    )
}

#[cfg(test)]
pub(crate) fn save_remote(home: &Path, cwd: &Path, peer: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        cwd.is_absolute() && cwd.is_dir(),
        "choose an absolute repository directory"
    );
    let common = common_dir(cwd).context("choose a directory inside a Git repository")?;
    write_setting(
        &registration(home, &common),
        &serde_json::to_vec(&Registration::Remote {
            common,
            peer: peer.into(),
        })?,
    )
}

fn repository_dirs(cwd: &Path) -> anyhow::Result<(PathBuf, PathBuf)> {
    anyhow::ensure!(
        cwd.is_absolute() && cwd.is_dir(),
        "choose an absolute repository directory"
    );
    let repository = cwd.canonicalize()?;
    let common = common_dir(&repository).context("choose a directory inside a Git repository")?;
    Ok((repository, common))
}

/// Read-only snapshot of the exact route the user is being asked to migrate.
#[derive(Clone, Debug)]
pub struct Migration {
    home: PathBuf,
    repository: PathBuf,
    common: PathBuf,
    coordinator: String,
}

impl Migration {
    pub fn repository(&self) -> &Path {
        &self.repository
    }

    pub fn common_dir(&self) -> &Path {
        &self.common
    }

    pub fn coordinator(&self) -> &str {
        &self.coordinator
    }
}

pub fn preview_migration(home: &Path, cwd: &Path) -> anyhow::Result<Migration> {
    let (repository, common) = repository_dirs(cwd)?;
    let Some(Registration::Remote { peer, .. }) = registered(home, &common)? else {
        bail!("this repository has no retired Remote Build route to migrate");
    };
    Ok(Migration {
        home: home.canonicalize()?,
        repository,
        common,
        coordinator: peer,
    })
}

/// Call only after explicit consent to allow local builds in all worktrees.
pub fn migrate_to_wrapper(home: &Path, migration: &Migration) -> anyhow::Result<()> {
    anyhow::ensure!(
        same(home, &migration.home),
        "route home changed; preview again"
    );
    anyhow::ensure!(
        shim_dir(home).is_dir(),
        "refresh the Cargo dispatcher with `crabfarm route install` before migrating"
    );
    let _installer = lock_dispatcher(&shim_dir(home))?;
    anyhow::ensure!(
        dispatcher_blocks_legacy(home),
        "refresh the Cargo dispatcher with `crabfarm route install` before migrating"
    );
    let _routes = lock_registrations(home)?;
    let current = preview_migration(home, &migration.repository)
        .context("route changed or is unavailable; preview again")?;
    anyhow::ensure!(
        current.common == migration.common && current.coordinator == migration.coordinator,
        "route changed; preview again"
    );
    write_setting(
        &registration(home, &current.common),
        &serde_json::to_vec(&current.common)?,
    )
}

fn lock_registrations(home: &Path) -> anyhow::Result<std::fs::File> {
    let dir = home.join("cargo-route-repos");
    std::fs::create_dir_all(&dir)?;
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("registrations.lock"))?;
    lock.try_lock()
        .context("another route update is in progress")?;
    Ok(lock)
}

#[derive(Debug)]
pub enum LegacyRouteBlocked {
    Change,
    Uninstall,
    Probe,
}

impl std::fmt::Display for LegacyRouteBlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Change => "Remote Build is retired; use `crabfarm route migrate` and confirm wrapper routing",
            Self::Uninstall => "cannot uninstall the Cargo dispatcher while a retired Remote Build route remains; run `crabfarm route migrate` first (CRABFARM_ROUTE=off is only a process-local routing bypass)",
            Self::Probe => "repository probes are wrapper-only; migrate the retired route first, then use `crabfarm route test`",
        })
    }
}

impl std::error::Error for LegacyRouteBlocked {}

pub fn set_enabled(home: &Path, cwd: &Path, enabled: bool) -> anyhow::Result<()> {
    let (_, common) = repository_dirs(cwd)?;
    let _lock = lock_registrations(home)?;
    anyhow::ensure!(
        !matches!(
            registered(home, &common)?,
            Some(Registration::Remote { .. })
        ),
        LegacyRouteBlocked::Change
    );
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
    let record = common
        .as_deref()
        .and_then(|p| registered(home, p).ok().flatten());
    Status {
        installed: load_install(home).is_ok_and(|i| {
            i.cargo.is_file()
                && i.crabfarm.is_file()
                && !same(&i.cargo, &shim_dir(home).join(cargo_name()))
        }) && shim_dir(home).join(cargo_name()).is_file(),
        on_path: path_cargo()
            .first()
            .is_some_and(|p| same(p, &shim_dir(home).join(cargo_name()))),
        registered: record.is_some(),
        coordinator: record
            .as_ref()
            .and_then(Registration::coordinator)
            .map(str::to_owned),
        approval: RouteApproval::Unavailable,
        remote_capable: false,
        bypassed: std::env::var_os("CRABFARM_ROUTE").is_some_and(|v| v == "off"),
        common_dir: common,
    }
}

/// Explicit opt-in only. Uses a copy of the CLI, detected by its Cargo filename.
pub fn install(home: &Path, crabfarm: &Path) -> anyhow::Result<String> {
    let crabfarm = crabfarm.canonicalize()?;
    anyhow::ensure!(crabfarm.is_file(), "Crabfarm executable unavailable");
    let dir = shim_dir(home);
    let shim = dir.join(cargo_name());
    anyhow::ensure!(
        !shim.is_symlink() && !dir.join("install.json").is_symlink(),
        "refusing symlinked dispatcher files"
    );
    std::fs::create_dir_all(&dir)?;
    let _lock = lock_dispatcher(&dir)?;
    // Keep the proxy's filename: on Unix Cargo may be a symlink to rustup,
    // whose dispatch depends on argv[0] being `cargo`, not `rustup`.
    let cargo = std::env::current_dir()?.join(real_cargo(home)?);
    anyhow::ensure!(!same(&cargo, &shim), "refusing recursive Cargo routing");
    let old = if shim.exists() {
        let old =
            load_install(home).context("unrecognized cargo dispatcher; not overwriting it")?;
        Some(old)
    } else {
        None
    };
    anyhow::ensure!(
        !same(&crabfarm, &shim),
        "install routing from the Crabfarm CLI, not its dispatcher"
    );
    // Publish a complete executable, never truncate an existing working dispatcher.
    let temporary = dir.join(format!("cargo-{:032x}.tmp", rand::random::<u128>()));
    let publish = (|| -> anyhow::Result<()> {
        let mut source = std::fs::File::open(&crabfarm)?;
        let mut dest = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        std::io::copy(&mut source, &mut dest)?;
        dest.sync_all()?;
        drop(dest);
        std::fs::set_permissions(&temporary, std::fs::metadata(&crabfarm)?.permissions())?;
        publish_dispatcher(
            &temporary,
            &shim,
            old.as_ref()
                .is_some_and(|install| install.remote_build && !install.blocks_legacy_remote),
        )
    })();
    if let Err(error) = publish {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    write_setting(
        &dir.join("install.json"),
        &serde_json::to_vec(&Install {
            cargo,
            crabfarm,
            home: home.canonicalize()?,
            // Keep old installers from treating this shim as safe to displace.
            remote_build: true,
            blocks_legacy_remote: true,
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

/// Safe to display in the UI; do not show the underlying filesystem error there.
#[derive(Debug)]
pub struct DispatcherReplaceBlocked(std::io::Error);

impl std::fmt::Display for DispatcherReplaceBlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Windows could not replace the Cargo dispatcher. Wait for running Cargo commands to finish, then retry. If none are running, check that the dispatcher folder is writable.")
    }
}

impl std::error::Error for DispatcherReplaceBlocked {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

fn lock_dispatcher(dir: &Path) -> anyhow::Result<std::fs::File> {
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("installer.lock"))?;
    lock.try_lock()
        .context("another Cargo dispatcher update is in progress")?;
    Ok(lock)
}

fn publish_dispatcher(staged: &Path, shim: &Path, legacy: bool) -> anyhow::Result<()> {
    match std::fs::rename(staged, shim) {
        Ok(()) => Ok(()),
        Err(error) if cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33)) => {
            if !legacy {
                return Err(DispatcherReplaceBlocked(error).into());
            }
            // Windows can rename a running executable but cannot replace it in one
            // operation. Allow the legacy migration only: a Remote Build-capable
            // shim must never disappear from PATH, even during an update.
            let aside = shim.with_extension(format!("old-{:032x}", rand::random::<u128>()));
            std::fs::rename(shim, &aside).map_err(DispatcherReplaceBlocked)?;
            if let Err(error) = std::fs::rename(staged, shim) {
                std::fs::rename(&aside, shim).with_context(|| {
                    format!("restore original Cargo dispatcher from {}", aside.display())
                })?;
                return Err(DispatcherReplaceBlocked(error).into());
            }
            let _ = std::fs::remove_file(aside);
            Ok(())
        }
        Err(error) => Err(error).context("publish Cargo dispatcher"),
    }
}

pub fn uninstall(home: &Path) -> anyhow::Result<String> {
    let dir = shim_dir(home);
    let _lock = dir.is_dir().then(|| lock_dispatcher(&dir)).transpose()?;
    let shim = dir.join(cargo_name());
    // Never remove the refusal-capable layer while a legacy route still
    // exists.  Otherwise the next Cargo invocation would silently fall back
    // to ordinary local Cargo.  CRABFARM_ROUTE=off remains an explicit
    // process-local bypass; it does not authorize removing the guard.
    anyhow::ensure!(
        !legacy_registration_exists(home),
        LegacyRouteBlocked::Uninstall
    );
    if shim.exists() {
        let install = load_install(home).context("unrecognized dispatcher; not removing it")?;
        anyhow::ensure!(
            !install.remote_build || install.blocks_legacy_remote,
            "refresh this legacy dispatcher with `crabfarm route install` before uninstalling it"
        );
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

fn legacy_registration_exists(home: &Path) -> bool {
    let Ok(files) = std::fs::read_dir(home.join("cargo-route-repos")) else {
        return false;
    };
    files.flatten().any(|entry| {
        entry.path().extension().is_some_and(|ext| ext == "json")
            && std::fs::read(entry.path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Registration>(&bytes).ok())
                .is_some_and(|record| matches!(record, Registration::Remote { .. }))
    })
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

mod remote;

pub fn dispatch(exe: &Path, args: &[OsString]) -> anyhow::Result<i32> {
    let install: Install = serde_json::from_slice(&std::fs::read(
        exe.parent()
            .context("dispatcher directory")?
            .join("install.json"),
    )?)?;
    let cwd = std::env::current_dir()?;
    let target = target_dir(&cwd, args);
    if std::env::var_os("CRABFARM_ROUTE").is_none_or(|v| v != "off")
        && let Err(error) = remote::refuse(&install.home, &cwd, args)
    {
        eprintln!("crabfarm: Remote Build refused: {error:#}; no local retry");
        return Ok(1);
    }
    anyhow::ensure!(
        install.cargo.is_file() && !same(&install.cargo, exe),
        "underlying Cargo unavailable; reinstall routing"
    );
    let routed = supported(args)
        && std::env::var_os("CRABFARM_ROUTE").is_none_or(|v| v != "off")
        && target.as_ref().is_some_and(|p| {
            common_dir(p).is_some_and(|common| {
                matches!(
                    registered(&install.home, &common),
                    Ok(Some(Registration::Wrapper(_)))
                )
            })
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
    #[cfg(windows)]
    crate::proctree::configure(command);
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
mod tests;
