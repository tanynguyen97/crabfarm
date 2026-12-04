//! Semantic versions, release selection and authenticated asset checksums.

use super::{DOWNLOAD_PREFIX, MAX_ASSET};
use anyhow::{Context, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::HashMap;

// ------------------------------------------------------------------ versions

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ident {
    Num(u64),
    Text(String),
}

impl Ord for Ident {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Ident::Num(a), Ident::Num(b)) => a.cmp(b),
            (Ident::Num(_), Ident::Text(_)) => Ordering::Less,
            (Ident::Text(_), Ident::Num(_)) => Ordering::Greater,
            (Ident::Text(a), Ident::Text(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for Ident {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A semantic version, ordered by the SemVer 2.0 precedence rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<Ident>,
    text: String,
}

impl Version {
    /// `1.2.3` or `1.2.3-rc.1` (a leading `v` is accepted, build metadata
    /// after `+` is ignored). Anything else is `None`.
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.strip_prefix('v').unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let nums: Vec<&str> = core.split('.').collect();
        if nums.len() != 3 {
            return None;
        }
        let mut c = [0u64; 3];
        for (i, n) in nums.iter().enumerate() {
            if n.is_empty()
                || !n.bytes().all(|b| b.is_ascii_digit())
                || (n.len() > 1 && n.starts_with('0'))
            {
                return None;
            }
            c[i] = n.parse().ok()?;
        }
        let mut idents = Vec::new();
        if let Some(p) = pre {
            for part in p.split('.') {
                if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return None;
                }
                let numeric = part.bytes().all(|b| b.is_ascii_digit());
                if numeric && part.len() > 1 && part.starts_with('0') {
                    return None;
                }
                idents.push(if numeric {
                    Ident::Num(part.parse().ok()?)
                } else {
                    Ident::Text(part.to_string())
                });
            }
        }
        Some(Version {
            core: c,
            pre: idents,
            text: s.to_string(),
        })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the package version is a semantic version")
}

// ------------------------------------------------------------------ releases

#[derive(Clone, Debug, Deserialize)]
pub struct ApiAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ApiRelease {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<ApiAsset>,
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: Version,
    pub tag: String,
    pub assets: Vec<ApiAsset>,
}

/// The newest published release: never a draft, a prerelease only with `pre`,
/// and only tags of the form `v<semver>`.
pub fn pick_release(list: &[ApiRelease], pre: bool) -> Option<Release> {
    list.iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let v = Version::parse(r.tag_name.strip_prefix('v')?)?;
            // A tag with `-` is published as a prerelease (release.yml); trust
            // neither flag alone.
            if (r.prerelease || v.is_prerelease()) && !pre {
                return None;
            }
            Some(Release {
                version: v,
                tag: r.tag_name.clone(),
                assets: r.assets.clone(),
            })
        })
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// Asset names crabfarm releases use: letters, digits, `.`, `-`, `_`.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// The asset `name` of `r`, if its download URL is exactly this repository's
/// release download URL for it (fail closed: no other host, path or query).
pub fn asset<'a>(r: &'a Release, name: &str) -> anyhow::Result<&'a ApiAsset> {
    let a = r
        .assets
        .iter()
        .find(|a| a.name == name)
        .with_context(|| format!("release {} has no file {name}", r.tag))?;
    let want = format!("{DOWNLOAD_PREFIX}{}/{name}", r.tag);
    if !plain_name(name) || !plain_name(&r.tag) || a.browser_download_url != want {
        bail!(
            "release {} lists {name} at an unexpected address ({}); refusing to download it",
            r.tag,
            a.browser_download_url
        );
    }
    if a.size > MAX_ASSET {
        bail!("{name} is {} bytes, more than crabfarm downloads", a.size);
    }
    Ok(a)
}

/// `sha256sum` output: `<64 hex>  <name>` (or ` *<name>`) per line.
pub fn parse_sums(text: &str) -> HashMap<String, [u8; 32]> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let Some((hex, rest)) = line.split_once(' ') else {
            continue;
        };
        let name = rest
            .trim_start_matches(' ')
            .trim_start_matches('*')
            .trim_end();
        let Ok(bytes) = data_encoding::HEXLOWER_PERMISSIVE.decode(hex.as_bytes()) else {
            continue;
        };
        let Ok(hash) = <[u8; 32]>::try_from(bytes.as_slice()) else {
            continue;
        };
        if plain_name(name) {
            out.insert(name.to_string(), hash);
        }
    }
    out
}

/// Fail unless `data` is exactly what SHA256SUMS lists for `name`.
pub fn verify(sums: &HashMap<String, [u8; 32]>, name: &str, data: &[u8]) -> anyhow::Result<()> {
    let want = sums
        .get(name)
        .with_context(|| format!("{name} is not listed in SHA256SUMS.txt; refusing to use it"))?;
    let got: [u8; 32] = Sha256::digest(data).into();
    if &got != want {
        bail!("checksum mismatch for {name}; the download is not used");
    }
    Ok(())
}
