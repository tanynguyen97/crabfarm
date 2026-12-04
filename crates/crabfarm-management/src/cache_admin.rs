//! Local compile-cache relocation while holding the node's exclusive home lock.
use anyhow::{Context, ensure};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeMode {
    Migrate,
    Empty,
}

/// Copy and verify encrypted results before atomically changing the location.
/// The original is retained, and the node is never stopped or started implicitly.
pub fn change_location(home: &Path, destination: &Path, mode: ChangeMode) -> anyhow::Result<()> {
    let _lock = crate::node::NodeLock::acquire(home)?;
    let home = std::fs::canonicalize(home)?;
    let source = resolve(&crate::ccache::try_root_dir(&home)?)?;
    let target = resolve(destination)?;
    ensure!(source != target, "choose a different cache folder");
    ensure!(
        !target.starts_with(&source) && !source.starts_with(&target),
        "cache folders must not overlap"
    );
    ensure!(
        !home.starts_with(&target) && (!target.starts_with(&home) || target == home.join("ccache")),
        "choose a folder outside the node data directory"
    );
    if target.exists() {
        ensure!(
            std::fs::read_dir(&target)?.next().is_none(),
            "choose an empty cache folder"
        );
    } else {
        std::fs::create_dir_all(&target)?;
    }
    let parent = target.parent().context("cache folder has no parent")?;
    let stage = parent.join(format!(".crabfarm-cache-{:016x}", rand::random::<u64>()));
    std::fs::create_dir(&stage).context("create cache staging folder")?;
    let staging = Staging(stage);
    if mode == ChangeMode::Migrate && source.exists() {
        ensure!(
            plain_metadata(&source)?.is_dir(),
            "cache source must be a directory"
        );
        for entry in std::fs::read_dir(&source)? {
            let entry = entry?;
            ensure!(
                entry.file_name() == "entries" || entry.file_name() == "blobs",
                "cache source contains unexpected files"
            );
            copy_verified(&entry.path(), &staging.0.join(entry.file_name()))?;
        }
    }
    for sub in ["entries", "blobs"] {
        std::fs::create_dir_all(staging.0.join(sub))?;
    }
    // Recheck immediately before publishing. Never remove a nonempty target.
    std::fs::remove_dir(&target).context("destination must still be empty")?;
    if let Err(error) = std::fs::rename(&staging.0, &target) {
        let _ = std::fs::create_dir(&target);
        return Err(error).context("publish cache folder");
    }
    let text = target
        .to_str()
        .context("cache path must be valid Unicode")?;
    crate::secfile::write_private(&home.join(crate::ccache::LOCATION_FILE), text.as_bytes())?;
    Ok(())
}

/// Resolve existing ancestors to catch aliases, including junctions, before creating anything.
fn resolve(path: &Path) -> anyhow::Result<PathBuf> {
    ensure!(path.is_absolute(), "cache path must be absolute");
    ensure!(
        !path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir)),
        "cache path must not contain parent traversal"
    );
    let ancestor = path
        .ancestors()
        .find(|path| path.exists())
        .context("cache path has no existing ancestor")?;
    Ok(std::fs::canonicalize(ancestor)?.join(path.strip_prefix(ancestor)?))
}

fn plain_metadata(path: &Path) -> anyhow::Result<std::fs::Metadata> {
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        !metadata.file_type().is_symlink(),
        "cache migration refuses links"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            "cache migration refuses reparse points"
        );
    }
    Ok(metadata)
}

fn copy_verified(source: &Path, target: &Path) -> anyhow::Result<()> {
    let metadata = plain_metadata(source)?;
    if metadata.is_dir() {
        std::fs::create_dir(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_verified(&entry.path(), &target.join(entry.file_name()))?;
        }
    } else {
        ensure!(
            metadata.is_file(),
            "cache migration only copies regular files"
        );
        let mut input = std::fs::File::open(source)?;
        let mut output = crate::secfile::create_new_private(target)?;
        std::io::copy(&mut input, &mut output)?;
        output.sync_all()?;
        drop(output);
        let hash = |path: &Path| -> anyhow::Result<blake3::Hash> {
            let mut hasher = blake3::Hasher::new();
            hasher.update_reader(std::fs::File::open(path)?)?;
            Ok(hasher.finalize())
        };
        ensure!(
            hash(source)? == hash(target)?,
            "cache copy verification failed"
        );
        std::fs::File::options()
            .write(true)
            .open(target)?
            .set_modified(metadata.modified()?)?;
    }
    Ok(())
}

struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) {
        // This exact randomly named directory was exclusively created by this operation.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests;
