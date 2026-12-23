//! HTTPS release discovery and verified asset downloads.

use super::{ApiRelease, MAX_ASSET, Release, UpdateProgress, asset, verify};
use anyhow::Context;
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

const API_RELEASES: &str =
    "https://api.github.com/repos/tanynguyen97/crabfarm/releases?per_page=30";
const MAX_JSON: u64 = 8 << 20;
pub(super) const MAX_SUMS: u64 = 1 << 20;

pub(super) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(600)))
        .user_agent(format!("crabfarm/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

pub(super) fn get(
    agent: &ureq::Agent,
    url: &str,
    accept: &str,
    limit: u64,
) -> anyhow::Result<Vec<u8>> {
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

pub(super) fn download(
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
