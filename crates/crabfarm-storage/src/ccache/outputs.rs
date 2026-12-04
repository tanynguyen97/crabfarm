//! Collect only artifacts produced by the current local invocation.

use super::MAX_ENTRY_FILES;
use crate::proto::{ClientPath, JobSpec};
use std::path::Path;
use std::time::SystemTime;

// ----------------------------------------------------------- local outputs

/// Files a local run leaves that no later build reads and an entry does not
/// hold (DESIGN section 16): debug symbols and the import library of a
/// proc-macro DLL.
fn is_unreplayed_output(name: &str) -> bool {
    [".pdb", ".dll.lib", ".exp"]
        .iter()
        .any(|ext| name.ends_with(ext))
}

/// Slack for file systems whose timestamps are coarse or whose clock reads a
/// little behind the system clock.
const MTIME_SLACK: std::time::Duration = std::time::Duration::from_secs(2);

/// The files a local rustc run (started at `started`) left in `out_dir` for
/// this invocation: every file named `<crate><extra-filename>.*` or
/// `lib<crate><extra-filename>.*` (rlib, rmeta, `.d`, a proc-macro library),
/// written during THIS run: a file with an older modification time is a
/// leftover of an earlier invocation of the unit (another emit set, say) and
/// is not part of this result. `.pdb`, `.dll.lib` and `.exp` files are left
/// out (nothing reads them from a cache entry). Cargo's `-C extra-filename`
/// carries a hash that is unique to the unit, which is what makes this exact
/// in a directory shared by every crate; without it the set cannot be told
/// apart and `None` is returned. `None` too when a file the invocation
/// announced is missing or the dep-info is.
pub fn local_output_files(
    spec: &JobSpec,
    produces: &[ClientPath],
    extra_filename: &str,
    started: SystemTime,
) -> Option<Vec<ClientPath>> {
    if extra_filename.is_empty() {
        return None;
    }
    let dir = spec.out_dir.to_local();
    let stems = [
        format!("lib{}{}.", spec.crate_name, extra_filename),
        format!("{}{}.", spec.crate_name, extra_filename),
    ];
    let mut found: Vec<ClientPath> = Vec::new();
    for entry in std::fs::read_dir(&dir).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_str()?;
        if !stems.iter().any(|s| name.starts_with(s.as_str()))
            || is_unreplayed_output(name)
            || !entry.file_type().ok()?.is_file()
        {
            continue;
        }
        let written = entry.metadata().ok()?.modified().ok()?;
        if written + MTIME_SLACK < started {
            continue;
        }
        found.push(ClientPath::from_local(&entry.path(), Path::new("."))?);
    }
    found.sort();
    let dep = format!("{}{}.d", spec.crate_name, extra_filename);
    let has_dep = found.iter().any(|p| p.path.ends_with(&dep));
    let has_products = produces.iter().all(|p| found.contains(p));
    (has_dep && has_products && !found.is_empty() && found.len() <= MAX_ENTRY_FILES)
        .then_some(found)
}
