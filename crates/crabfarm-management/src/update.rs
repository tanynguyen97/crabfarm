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

mod detection;
mod download;
mod install;
mod release;

pub use detection::{InstallKind, host_target, install_kind, setup_location, this_install};
use download::agent;
pub use download::fetch_releases;
use install::{StopPolicy, apply_release, this_update_directory};
pub use release::{
    ApiAsset, ApiRelease, Release, Version, asset, current_version, parse_sums, pick_release,
    verify,
};

pub const REPO: &str = "tanynguyen97/crabfarm";
const DOWNLOAD_PREFIX: &str = "https://github.com/tanynguyen97/crabfarm/releases/download/";
const RELEASES_PAGE: &str = "https://github.com/tanynguyen97/crabfarm/releases";
const MAX_ASSET: u64 = 256 << 20;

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

#[cfg(test)]
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::cmp::Ordering;
#[cfg(test)]
mod tests;
