//! `crabfarm update` (CF-37): install the newest published GitHub release over
//! the install this executable belongs to.
//!
//! - Only `https://` is used, for every hop (the API, the download and its
//!   redirects); certificates are checked with rustls against the Mozilla
//!   roots. A download URL must be exactly the release download URL of this
//!   repository for the asset's name; anything else is refused.
//! - Every download is checked against the `SHA256SUMS.txt` of the same
//!   release before it is used; a file not listed there is refused.
//! - Windows installs made by the setup run the new setup silently, with the
//!   PATH and autostart choices kept as they are now. macOS and Linux installs
//!   made by `install.sh` run the release's `install.sh` on the downloaded
//!   archive, into the same folder. Desktop updates stage the host payload
//!   and replace a complete bundle in its current folder, including portable
//!   and Cargo locations, without changing PATH or sign-in startup.

use anyhow::{Context, bail};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

mod detection;
mod release;
pub use detection::{InstallKind, host_target, install_kind, setup_location, this_install};
pub use release::{
    ApiAsset, ApiRelease, Release, Version, asset, current_version, parse_sums, pick_release,
    verify,
};

pub const REPO: &str = "tanynguyen97/crabfarm";
const API_RELEASES: &str =
    "https://api.github.com/repos/tanynguyen97/crabfarm/releases?per_page=30";
const DOWNLOAD_PREFIX: &str = "https://github.com/tanynguyen97/crabfarm/releases/download/";
const RELEASES_PAGE: &str = "https://github.com/tanynguyen97/crabfarm/releases";
const MAX_JSON: u64 = 8 << 20;
const MAX_SUMS: u64 = 1 << 20;
const MAX_ASSET: u64 = 256 << 20;
/// The whole install step (the setup stops the node first: up to 40 s).
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(600)))
        .user_agent(format!("crabfarm/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn get(agent: &ureq::Agent, url: &str, accept: &str, limit: u64) -> anyhow::Result<Vec<u8>> {
    let mut resp = agent
        .get(url)
        .header("Accept", accept)
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(403 | 429) => anyhow::anyhow!(
                "GitHub refused the request ({e}); its limit for anonymous requests is 60 per hour, try again later"
            ),
            e => anyhow::anyhow!("{url}: {e}"),
        })?;
    resp.body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .with_context(|| format!("read {url}"))
}

pub fn fetch_releases(agent: &ureq::Agent) -> anyhow::Result<Vec<ApiRelease>> {
    let body = get(agent, API_RELEASES, "application/vnd.github+json", MAX_JSON)?;
    serde_json::from_slice(&body).context("GitHub sent a release list crabfarm cannot read")
}

fn download(
    agent: &ureq::Agent,
    r: &Release,
    sums: &HashMap<String, [u8; 32]>,
    name: &str,
    dir: &Path,
    progress: &mut impl FnMut(UpdateProgress),
) -> anyhow::Result<PathBuf> {
    let a = asset(r, name)?;
    let mut response = agent
        .get(&a.browser_download_url)
        .header("Accept", "application/octet-stream")
        .call()?;
    let mut reader = response.body_mut().with_config().limit(MAX_ASSET).reader();
    let mut data = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..n]);
        progress(UpdateProgress::Downloading {
            received: data.len() as u64,
            total: (a.size != 0).then_some(a.size),
        });
    }
    progress(UpdateProgress::Verifying);
    verify(sums, name, &data)?;
    let path = dir.join(name);
    std::fs::write(&path, &data).with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

/// Run `cmd` to its end, or kill it (this child only) after `timeout`.
fn run_bounded(mut cmd: Command, timeout: Duration) -> anyhow::Result<ExitStatus> {
    let mut child = cmd.spawn().context("start the installer")?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(st) = child.try_wait()? {
            return Ok(st);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "the installer did not finish within {} s and was stopped",
                timeout.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

// ------------------------------------------------------------------ command

pub struct Options {
    pub check: bool,
    pub pre: bool,
    pub force: bool,
}

/// Presentation-independent update events, shared by the CLI and desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateProgress {
    Downloading { received: u64, total: Option<u64> },
    Verifying,
    Installing,
    Restarting,
}

/// Newer stable release with a desktop-capable installer. Older releases had
/// desktop archives but a backend-only Windows setup.
pub fn desktop_release(list: &[ApiRelease], current: &Version) -> Option<Release> {
    let release = pick_release(list, false)?;
    if release.version <= *current {
        return None;
    }
    desktop_assets(&release).ok()?;
    Some(release)
}

fn desktop_assets(release: &Release) -> anyhow::Result<()> {
    asset(release, "SHA256SUMS.txt")?;
    asset(
        release,
        &format!("crabfarm-{}-desktop.txt", release.version),
    )?;
    if cfg!(windows) {
        asset(release, &format!("crabfarm-{}-setup.exe", release.version))?;
    } else {
        let target = host_target().context("no release archive is built for this platform")?;
        asset(release, "install.sh")?;
        asset(
            release,
            &format!("crabfarm-{}-{target}.tar.gz", release.version),
        )?;
    }
    Ok(())
}

pub fn desktop_supported() -> bool {
    if cfg!(all(windows, not(target_arch = "x86_64"))) {
        return false;
    }
    crate::service::autostart_covers_data_dir(std::env::var_os("CRABFARM_HOME").as_deref())
        && this_update_directory().is_ok()
}

/// Read-only release discovery, available to every build and installation kind.
/// Installation eligibility is checked separately by `apply_desktop`.
pub fn check_desktop() -> anyhow::Result<Option<Release>> {
    Ok(desktop_release(
        &fetch_releases(&agent())?,
        &current_version(),
    ))
}

/// Never silently report a failed daemon restart as a successful UI update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    Installed,
    NodeNotReady,
    /// Work arrived during staging; retry once the node is idle again.
    Deferred,
}

pub fn apply_desktop(
    release: &Release,
    stop_running_node: bool,
    progress: impl FnMut(UpdateProgress),
) -> anyhow::Result<UpdateOutcome> {
    if !desktop_supported()
        || release.version <= current_version()
        || release.version.is_prerelease()
    {
        bail!("desktop update is not supported");
    }
    desktop_assets(release)?;
    apply_release(
        release,
        &this_install()?,
        true,
        if stop_running_node {
            StopPolicy::Confirmed
        } else {
            StopPolicy::Stopped
        },
        progress,
    )
}

/// Automatic updates may stop the node only after a verified idle interval.
pub fn apply_desktop_automatic(
    release: &Release,
    progress: impl FnMut(UpdateProgress),
) -> anyhow::Result<UpdateOutcome> {
    if !desktop_supported()
        || release.version <= current_version()
        || release.version.is_prerelease()
    {
        bail!("desktop update is not supported");
    }
    desktop_assets(release)?;
    apply_release(release, &this_install()?, true, StopPolicy::Idle, progress)
}

#[derive(Clone, Copy)]
enum StopPolicy {
    Stopped,
    Confirmed,
    Idle,
}

fn this_update_directory() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("cannot find my own executable")?;
    let dir = exe.parent().context("crabfarm has no parent directory")?;
    update_directory(dir)
}

fn update_directory(exe_dir: &Path) -> anyhow::Result<PathBuf> {
    // The current executable selects the destination, independently of
    // stale registration for a different installation on this machine.
    for name in binary_names() {
        anyhow::ensure!(
            exe_dir.join(&name).is_file(),
            "installation is missing {name}"
        );
    }
    // The running executable is the installation being updated. Registration
    // may describe a different, older copy on the same machine.
    Ok(exe_dir.to_path_buf())
}

fn apply_release(
    release: &Release,
    kind: &InstallKind,
    desktop: bool,
    stop_policy: StopPolicy,
    mut progress: impl FnMut(UpdateProgress),
) -> anyhow::Result<UpdateOutcome> {
    let dir = this_update_directory()?;
    // One update per installation, even when invoked from different data homes.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".crabfarm-update.lock"))?;
    lock.try_lock()
        .map_err(|_| anyhow::anyhow!("another update is in progress"))?;
    let data_dir = crate::config::data_dir()?;
    let work =
        data_dir
            .join("updates")
            .join(format!("{}-{:016x}", release.tag, rand::random::<u64>()));
    std::fs::create_dir_all(&work)?;
    let result = install(
        &agent(),
        release,
        kind,
        &dir,
        &data_dir,
        &work,
        desktop,
        stop_policy,
        &mut progress,
    );
    // Preserve recovery files if installation failed.
    if result.is_ok() || !work.join("backup").exists() {
        let _ = std::fs::remove_dir_all(&work);
    }
    result
}

pub fn run(opts: Options) -> anyhow::Result<i32> {
    let current = current_version();
    let agent = agent();
    let list = fetch_releases(&agent)?;
    let Some(rel) = pick_release(&list, opts.pre) else {
        if !opts.pre && pick_release(&list, true).is_some() {
            println!(
                "No stable crabfarm release yet; `crabfarm update --pre` takes prereleases too."
            );
        } else {
            println!("No published crabfarm release on GitHub yet ({RELEASES_PAGE}).");
        }
        return Ok(0);
    };
    let newer = rel.version > current;
    if !newer && !opts.force {
        println!(
            "crabfarm {current} is up to date (newest {}release: {}).",
            if opts.pre { "" } else { "stable " },
            rel.version
        );
        return Ok(0);
    }
    if opts.check {
        if newer {
            println!(
                "Update available: {current} -> {}. Run `crabfarm update`{}.",
                rel.version,
                if opts.pre { " --pre" } else { "" }
            );
        }
        return Ok(0);
    }
    let kind = this_install()?;
    let dir = this_update_directory()?;
    println!(
        "Updating crabfarm {current} -> {} in {}",
        rel.version,
        dir.display()
    );

    let outcome = apply_release(
        &rel,
        &kind,
        true,
        StopPolicy::Stopped,
        |stage| match stage {
            UpdateProgress::Installing => println!("Installing update ..."),
            UpdateProgress::Restarting => println!("Restarting node ..."),
            _ => {}
        },
    )?;
    if outcome == UpdateOutcome::NodeNotReady {
        println!(
            "The update completed, but node startup was not confirmed. Check node status or run crabfarm doctor."
        );
    }
    println!(
        "crabfarm {} is installed in {}. Supported older peer protocols can interoperate; update all farm machines for the latest features. Local wrappers and their node must use matching protocols.",
        rel.version,
        dir.display()
    );
    Ok(0)
}

#[allow(clippy::too_many_arguments)]
fn install(
    agent: &ureq::Agent,
    rel: &Release,
    kind: &InstallKind,
    dir: &Path,
    data_dir: &Path,
    work: &Path,
    desktop: bool,
    stop_policy: StopPolicy,
    progress: &mut impl FnMut(UpdateProgress),
) -> anyhow::Result<UpdateOutcome> {
    let sums_raw = get(
        agent,
        &asset(rel, "SHA256SUMS.txt")?.browser_download_url,
        "application/octet-stream",
        MAX_SUMS,
    )?;
    let sums_text = String::from_utf8(sums_raw).context("SHA256SUMS.txt is not text")?;
    let sums = parse_sums(&sums_text);
    let daemon = dir.join(format!("crabfarmd{}", std::env::consts::EXE_SUFFIX));
    let staged = work.join("staged");
    if desktop {
        let marker = download(
            agent,
            rel,
            &sums,
            &format!("crabfarm-{}-desktop.txt", rel.version),
            work,
            progress,
        )?;
        if std::fs::read(marker)? != b"crabfarm desktop installer v1\n" {
            bail!("unsupported desktop installer format");
        }
    }
    // Desktop payload selection follows the host, not installer registration.
    // Only managed_names/record_version use ownership to update setup metadata.
    let cmd = match (kind, desktop, cfg!(windows)) {
        (InstallKind::WindowsSetup(_), _, _) | (_, true, true) => {
            let setup = download(
                agent,
                rel,
                &sums,
                &format!("crabfarm-{}-setup.exe", rel.version),
                work,
                progress,
            )?;
            let mut cmd = Command::new(&setup);
            cmd.arg("/S");
            if desktop {
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let mut destination = std::ffi::OsString::from("/D=");
                    destination.push(&staged);
                    cmd.args(["/STAGEDESKTOP", "/NOPATH", "/NOAUTOSTART"])
                        .raw_arg(destination);
                }
                #[cfg(not(windows))]
                bail!("Windows setup is not supported on this platform");
            } else {
                cmd.args(setup_flags(dir));
            }
            cmd
        }
        (InstallKind::Script(_), _, _) | (_, true, false) => {
            let target = host_target().context("no release archive is built for this platform")?;
            let script = download(agent, rel, &sums, "install.sh", work, progress)?;
            let archive = download(
                agent,
                rel,
                &sums,
                &format!("crabfarm-{}-{target}.tar.gz", rel.version),
                work,
                progress,
            )?;
            // install.sh checks the archive again against the sums next to it.
            std::fs::write(work.join("SHA256SUMS.txt"), &sums_text)?;
            let mut cmd = Command::new("sh");
            cmd.arg(&script).arg(&archive).env(
                "CRABFARM_BIN_DIR",
                if desktop { staged.as_path() } else { dir },
            );
            for v in [
                "CRABFARM_SKIP_VERIFY",
                "CRABFARM_BASE_URL",
                "CRABFARM_TARGET",
                "CRABFARM_VERSION",
            ] {
                cmd.env_remove(v);
            }
            cmd
        }
        _ => unreachable!("non-desktop installs were checked by update_directory"),
    };
    #[cfg(windows)]
    let cmd = {
        use std::os::windows::process::CommandExt;
        let mut cmd = cmd;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        cmd
    };
    if desktop {
        progress(UpdateProgress::Verifying);
        if !run_bounded(cmd, INSTALL_TIMEOUT)?.success() {
            bail!("installer could not stage the update");
        }
        let names = managed_names(kind);
        for name in &names {
            if !staged.join(name).is_file() {
                bail!("staged update is missing {name}");
            }
        }
        let old = cli_version(dir, work)?;
        if old != current_version() || rel.version <= old {
            bail!("the installation changed; restart the UI before updating");
        }
        if cli_version(&staged, work)? != rel.version {
            bail!("staged CLI version does not match the release");
        }
        let was_running = crate::daemon::node_running(data_dir);
        if was_running {
            match stop_policy {
                StopPolicy::Confirmed => {
                    crate::daemon::stop_node(data_dir, crate::daemon::STOP_TIMEOUT)?;
                }
                StopPolicy::Idle => {
                    if !crate::daemon::stop_node_if_idle(data_dir, crate::daemon::STOP_TIMEOUT)? {
                        return Ok(UpdateOutcome::Deferred);
                    }
                }
                StopPolicy::Stopped => {}
            }
        }
        let result = (|| {
            let _idle_guard =
                match crabfarm_platform::node_lock::NodeLock::acquire(data_dir) {
                    Ok(guard) => guard,
                    Err(_) if matches!(stop_policy, StopPolicy::Idle) => {
                        return Ok(UpdateOutcome::Deferred);
                    }
                    Err(error) => return Err(error).context(
                        "stop the node after current builds finish before installing the update",
                    ),
                };
            progress(UpdateProgress::Installing);
            let backup = backup_files(dir, work, &names)?;
            install_files(dir, &staged, &backup, &names, || {
                record_version(kind, &rel.version)
            })?;
            Ok(UpdateOutcome::Installed)
        })();
        if matches!(result, Ok(UpdateOutcome::Deferred)) {
            return result;
        }
        if result.is_err() {
            if was_running && !matches!(stop_policy, StopPolicy::Stopped) {
                progress(UpdateProgress::Restarting);
                let _ = crate::daemon::request_start(data_dir, &daemon);
            }
            result?;
        }
        // The node is part of the desktop installation's usable state. Start it
        // after every successful update, including when it was stopped before
        // the update began.
        progress(UpdateProgress::Restarting);
        let ready = crate::daemon::request_start(data_dir, &daemon).is_ok()
            && crate::daemon::wait_for_readiness(data_dir, Duration::from_secs(5))
                == crate::daemon::Readiness::Ready;
        return Ok(if ready {
            UpdateOutcome::Installed
        } else {
            UpdateOutcome::NodeNotReady
        });
    }
    let was_running = crate::daemon::node_running(data_dir);
    progress(UpdateProgress::Installing);
    if was_running && matches!(kind, InstallKind::Script(_)) {
        crate::daemon::stop_node(data_dir, crate::daemon::STOP_TIMEOUT)?;
    }
    let st = run_bounded(cmd, INSTALL_TIMEOUT)?;
    if !st.success() {
        bail!("installer failed ({st}); close programs using crabfarm and retry");
    }
    // The node is part of the installation's usable state. Start it after
    // every successful update, including when it was stopped beforehand.
    progress(UpdateProgress::Restarting);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !crate::daemon::node_running(data_dir) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
    }
    if !crate::daemon::node_running(data_dir) {
        crate::daemon::request_start(data_dir, &daemon)?;
    }
    if crate::daemon::wait_for_readiness(data_dir, Duration::from_secs(5))
        != crate::daemon::Readiness::Ready
    {
        return Ok(UpdateOutcome::NodeNotReady);
    }
    Ok(UpdateOutcome::Installed)
}

fn binary_names() -> [String; 4] {
    ["crabfarm", "crabfarmd", "cargo-crabfarm", "crabfarm-ui"]
        .map(|name| format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn managed_names(kind: &InstallKind) -> Vec<String> {
    let mut names = binary_names().to_vec();
    if matches!(kind, InstallKind::WindowsSetup(_)) {
        names.extend(
            [
                "crabfarm.ico",
                "LICENSE.txt",
                "GETTING-STARTED.md",
                "uninstall.exe",
            ]
            .map(String::from),
        );
    }
    names
}

fn cli_version(dir: &Path, work: &Path) -> anyhow::Result<Version> {
    let output = work.join("version.txt");
    let file = std::fs::File::create(&output)?;
    let mut cmd = Command::new(dir.join(format!("crabfarm{}", std::env::consts::EXE_SUFFIX)));
    cmd.arg("--version")
        .stdout(file)
        .stderr(Stdio::null())
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    if !run_bounded(cmd, Duration::from_secs(15))?.success() {
        bail!("cannot read installed CLI version");
    }
    let version = std::fs::read_to_string(output)?;
    version
        .trim()
        .strip_prefix("crabfarm ")
        .and_then(Version::parse)
        .context("invalid CLI version")
}

fn record_version(kind: &InstallKind, version: &Version) -> anyhow::Result<()> {
    #[cfg(windows)]
    if matches!(kind, InstallKind::WindowsSetup(_)) {
        crate::winreg::write_str(
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\crabfarm",
            "DisplayVersion",
            &crate::winreg::StrValue {
                value: version.to_string(),
                expand: false,
            },
        )?;
    }
    #[cfg(not(windows))]
    let _ = (kind, version);
    Ok(())
}

fn backup_files(dir: &Path, work: &Path, names: &[String]) -> anyhow::Result<PathBuf> {
    let backup = work.join("backup");
    std::fs::create_dir(&backup)?;
    for name in names {
        std::fs::copy(dir.join(name), backup.join(name))
            .with_context(|| format!("back up {name}"))?;
    }
    Ok(backup)
}

fn replace_file(dir: &Path, source: &Path, name: &str) -> anyhow::Result<()> {
    // Copy beside the original first; never consume the recovery copy.
    let target = dir.join(name);
    let staged = dir.join(format!(".{name}.update-{:016x}", rand::random::<u64>()));
    let result = (|| {
        std::fs::copy(source.join(name), &staged)?;
        #[cfg(windows)]
        if target.exists() {
            let aside = dir.join(format!("{name}.old-{:016x}", rand::random::<u64>()));
            std::fs::rename(&target, &aside)?;
            if let Err(error) = std::fs::rename(&staged, &target) {
                std::fs::rename(&aside, &target).context("restore original file")?;
                return Err(error.into());
            }
            let _ = std::fs::remove_file(aside);
            return Ok(());
        }
        std::fs::rename(&staged, &target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(staged);
    }
    result
}

fn install_files(
    dir: &Path,
    staged: &Path,
    backup: &Path,
    names: &[String],
    commit: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut changed = Vec::new();
    let result = (|| {
        for name in names {
            if let Err(error) = replace_file(dir, staged, name) {
                if !dir.join(name).is_file() {
                    changed.push(name);
                }
                return Err(error);
            }
            changed.push(name);
        }
        commit()
    })();
    if let Err(error) = result {
        let mut failed = false;
        for name in changed.into_iter().rev() {
            failed |= replace_file(dir, backup, name).is_err();
        }
        if failed {
            return Err(error).context("update and rollback failed; recovery copies retained");
        }
        return Err(error).context("update failed; previous files restored");
    }
    Ok(())
}

/// Keep what the user chose at the first install: a PATH entry and autostart
/// are only (re)made when they exist now.
#[cfg(windows)]
fn setup_flags(dir: &Path) -> Vec<&'static str> {
    let mut flags = Vec::new();
    let on_path = crate::pathenv::contains(&crate::pathenv::RegistryEnv, &dir.to_string_lossy())
        .unwrap_or(true);
    if !on_path {
        flags.push("/NOPATH");
    }
    let daemon = dir.join("crabfarmd.exe");
    let autostart =
        crate::winreg::read_str(crate::service::RUN_SUBKEY, crate::service::RUN_VALUE_NAME)
            .ok()
            .flatten()
            .is_some_and(|v| v.value == crate::service::run_value(&daemon));
    if !autostart {
        flags.push("/NOAUTOSTART");
    }
    flags
}

#[cfg(not(windows))]
fn setup_flags(_dir: &Path) -> Vec<&'static str> {
    Vec::new()
}

#[cfg(test)]
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::cmp::Ordering;
#[cfg(test)]
mod tests;
