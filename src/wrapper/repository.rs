//! Find a display label for the build, not necessarily the crate being compiled.

use crate::proto::sanitize_repo_name;
use crabfarm_platform::repository::{REPO_NAME_ENV, repo_name_for};
use std::path::Path;

pub(super) fn out_dir_arg(args: &[String]) -> Option<&Path> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--out-dir" {
            return args.next().map(Path::new);
        }
        if let Some(dir) = arg.strip_prefix("--out-dir=") {
            return Some(Path::new(dir));
        }
    }
    None
}

pub(super) fn activity_name(cwd: &Path, out_dir: Option<&Path>) -> Option<String> {
    // An explicit label covers shared/external Cargo output directories whose
    // paths cannot identify the build. It is not part of rustc's forwarded env.
    let label = sanitize_repo_name(std::env::var(REPO_NAME_ENV).ok());
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(|path| cwd.join(path))
        .or_else(|| directories::BaseDirs::new().map(|base| base.home_dir().join(".cargo")));
    label.or_else(|| resolve(cwd, out_dir, cargo_home.as_deref()))
}

pub(super) fn resolve(
    cwd: &Path,
    out_dir: Option<&Path>,
    cargo_home: Option<&Path>,
) -> Option<String> {
    // Cargo puts outputs beneath the initiating workspace by default even for
    // rustc invocations whose cwd is a registry, git, or external path dependency.
    if let Some(root) = out_dir
        .filter(|out| out.is_absolute())
        .and_then(|out| out.ancestors().find(|p| p.join("Cargo.toml").is_file()))
    {
        return repo_name_for(root);
    }
    if cargo_home.is_some_and(|home| {
        ["registry", "git"].iter().any(|dir| {
            let path = home.join(dir);
            cwd.starts_with(&path) || path.canonicalize().is_ok_and(|path| cwd.starts_with(path))
        })
    }) {
        return None;
    }
    repo_name_for(cwd)
}
