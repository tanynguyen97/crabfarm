//! Display-only repository identification without invoking Git.

use crate::proto::sanitize_repo_name;
use std::path::Path;

pub const REPO_NAME_ENV: &str = "CRABFARM_REPO_NAME";

pub fn repo_name_for(start: &Path) -> Option<String> {
    if let Some(root) = start.ancestors().find(|p| p.join(".git").exists()) {
        // Linked worktrees share the primary checkout's .git directory.
        // Submodules and other gitfiles without commondir keep their own name.
        return primary_checkout_name(root).or_else(|| basename(root));
    }
    let package = start.ancestors().find(|p| p.join("Cargo.toml").is_file());
    basename(package.unwrap_or(start))
}

fn primary_checkout_name(root: &Path) -> Option<String> {
    let pointer = std::fs::read_to_string(root.join(".git")).ok()?;
    let gitdir = root.join(pointer.trim_end().strip_prefix("gitdir: ")?);
    let common = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    let common = gitdir.join(common.trim_end()).canonicalize().ok()?;
    if common.file_name()? != ".git" {
        return None;
    }
    basename(common.parent()?)
}

fn basename(path: &Path) -> Option<String> {
    sanitize_repo_name(
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned()),
    )
}
