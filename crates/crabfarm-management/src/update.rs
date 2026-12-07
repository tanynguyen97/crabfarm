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
//!   archive, into the same folder. Any other install (cargo install, an
//!   unpacked zip, a build tree) is told what to do and nothing changes.

use anyhow::{Context, bail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

mod detection;
mod release;
pub use detection::{InstallKind, host_target, install_kind, setup_location, this_install};
pub use release::{
    ApiAsset, ApiRelease, Release, Version, asset, current_version, parse_sums, pick_release,
    verify,
};

pub const REPO: &str = "rennerdo30/crabfarm";
const API_RELEASES: &str = "https://api.github.com/repos/rennerdo30/crabfarm/releases?per_page=30";
const DOWNLOAD_PREFIX: &str = "https://github.com/rennerdo30/crabfarm/releases/download/";
const RELEASES_PAGE: &str = "https://github.com/rennerdo30/crabfarm/releases";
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
) -> anyhow::Result<PathBuf> {
    let a = asset(r, name)?;
    println!("Downloading {name} ...");
    let data = get(
        agent,
        &a.browser_download_url,
        "application/octet-stream",
        MAX_ASSET,
    )?;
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
    let dir = match &kind {
        InstallKind::WindowsSetup(d) | InstallKind::Script(d) => d.clone(),
        InstallKind::Cargo => {
            println!(
                "This crabfarm was installed with cargo. Update it with:\n  cargo install crabfarm --locked --version {}",
                rel.version
            );
            return Ok(1);
        }
        InstallKind::Other(d) => {
            println!(
                "{} is not a folder the crabfarm setup or install.sh installed, so `crabfarm update` changes nothing here.\n\
                 Download crabfarm {} from {RELEASES_PAGE}/tag/{} instead.",
                d.display(),
                rel.version,
                rel.tag
            );
            return Ok(1);
        }
    };
    println!(
        "Updating crabfarm {current} -> {} in {}",
        rel.version,
        dir.display()
    );

    let data_dir = crate::config::data_dir()?;
    let work = data_dir
        .join("updates")
        .join(format!("{}-{:08x}", rel.tag, rand::random::<u32>()));
    std::fs::create_dir_all(&work).with_context(|| format!("create {}", work.display()))?;
    let result = install(&agent, &rel, &kind, &dir, &data_dir, &work);
    let _ = std::fs::remove_dir_all(&work);
    result?;
    println!(
        "crabfarm {} is installed. Update every machine of the farm: nodes that speak another protocol version cannot work together.",
        rel.version
    );
    Ok(0)
}

fn install(
    agent: &ureq::Agent,
    rel: &Release,
    kind: &InstallKind,
    dir: &Path,
    data_dir: &Path,
    work: &Path,
) -> anyhow::Result<()> {
    let sums_raw = get(
        agent,
        &asset(rel, "SHA256SUMS.txt")?.browser_download_url,
        "application/octet-stream",
        MAX_SUMS,
    )?;
    let sums_text = String::from_utf8(sums_raw).context("SHA256SUMS.txt is not text")?;
    let sums = parse_sums(&sums_text);
    let was_running = crate::daemon::node_running(data_dir);
    let daemon = dir.join(format!("crabfarmd{}", std::env::consts::EXE_SUFFIX));
    match kind {
        InstallKind::WindowsSetup(_) => {
            let setup = download(
                agent,
                rel,
                &sums,
                &format!("crabfarm-{}-setup.exe", rel.version),
                work,
            )?;
            let mut cmd = Command::new(&setup);
            cmd.arg("/S");
            for flag in setup_flags(dir) {
                cmd.arg(flag);
            }
            println!(
                "Running the setup (no windows; it stops the node while it replaces the files) ..."
            );
            let st = run_bounded(cmd, INSTALL_TIMEOUT)?;
            if !st.success() {
                bail!(
                    "the setup failed ({st}). Usually a crabfarm program was still in use: close cargo and rust-analyzer, then run `crabfarm update` again. \
                     The setup's details are in its log only when run by hand: {}",
                    setup.display()
                );
            }
        }
        InstallKind::Script(_) => {
            let target = host_target().context("no release archive is built for this platform")?;
            let script = download(agent, rel, &sums, "install.sh", work)?;
            let archive = download(
                agent,
                rel,
                &sums,
                &format!("crabfarm-{}-{target}.tar.gz", rel.version),
                work,
            )?;
            // install.sh checks the archive again against the sums next to it.
            std::fs::write(work.join("SHA256SUMS.txt"), &sums_text)?;
            if was_running {
                crate::daemon::stop_node(data_dir, crate::daemon::STOP_TIMEOUT)?;
            }
            let mut cmd = Command::new("sh");
            cmd.arg(&script).arg(&archive).env("CRABFARM_BIN_DIR", dir);
            for v in [
                "CRABFARM_SKIP_VERIFY",
                "CRABFARM_BASE_URL",
                "CRABFARM_TARGET",
                "CRABFARM_VERSION",
            ] {
                cmd.env_remove(v);
            }
            let st = run_bounded(cmd, INSTALL_TIMEOUT)?;
            if !st.success() {
                bail!("install.sh failed ({st})");
            }
        }
        InstallKind::Cargo | InstallKind::Other(_) => unreachable!("handled by run"),
    }
    // Autostart (when on) starts the new node itself; otherwise start it when
    // it ran before the update.
    if was_running {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !crate::daemon::node_running(data_dir) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(250));
        }
        if !crate::daemon::node_running(data_dir) {
            crate::daemon::request_start(data_dir, &daemon)?;
        }
        match crate::daemon::wait_for_readiness(data_dir, Duration::from_secs(5)) {
            crate::daemon::Readiness::Ready => println!("The updated node is ready."),
            crate::daemon::Readiness::OwnedWithoutStatus => println!(
                "The node owns its data directory; authenticated status is not available yet."
            ),
            crate::daemon::Readiness::Stopped => println!(
                "The update completed, but node startup was not confirmed. Check node status or run crabfarm doctor."
            ),
        }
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
