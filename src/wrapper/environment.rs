//! Forwarding policy, build-script declarations and learned environment dependencies.

use crate::paths::host_style;
use crate::proto::{ClientPath, EnvValue};
use crate::rewrite;
use crate::rustc_args::RemoteCandidate;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

// -------------------------------------------------------------- environment

const PATH_ENV: [&str; 5] = [
    "OUT_DIR",
    "CARGO_MANIFEST_DIR",
    "CARGO_MANIFEST_PATH",
    "CARGO_TARGET_TMPDIR",
    "CARGO_RUSTC_CURRENT_DIR",
];

/// DESIGN section 9: the variables a job gets from the submitter: the
/// allow-list of what cargo sets for rustc (`guard::design_env`) and the names
/// the user listed in `forward_env`. Nothing is added automatically (CF-18).
pub fn is_forwarded(name: &str, extra: &[String]) -> bool {
    crate::guard::design_env(name) || extra.iter().any(|e| crate::guard::env_name_eq(e, name))
}

fn is_path_env(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    PATH_ENV.contains(&up.as_str()) || up.starts_with("CARGO_BIN_EXE_")
}

/// Forwarded variables of `vars`; values of the path variables become client paths.
pub fn forwarded_env(
    vars: impl Iterator<Item = (String, String)>,
    extra: &[String],
) -> Vec<(String, EnvValue)> {
    let mut out: Vec<(String, EnvValue)> = vars
        .filter(|(k, _)| {
            is_forwarded(k, extra) && (crate::guard::extra_env_name_ok(k) || is_forwarded(k, &[]))
        })
        .map(|(k, v)| {
            let value = if is_path_env(&k) {
                match ClientPath::parse(host_style(), &v) {
                    Some(p) => EnvValue::Path(p),
                    None => EnvValue::Plain(v),
                }
            } else {
                EnvValue::Plain(v)
            };
            (k, value)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

// ------------------------------------------------------ build-script output

/// Names a build script asked cargo to set for rustc (CF-21).
///
/// Syntax, from the cargo book, "Build Scripts" > "Outputs of the Build Script"
/// (doc.rust-lang.org/cargo/reference/build-scripts.html#outputs-of-the-build-script):
/// `cargo::rustc-env=VAR=VALUE` (and the older single-colon spelling
/// `cargo:rustc-env=VAR=VALUE`) sets `VAR` to `VALUE` for the crate's rustc and
/// `env!`. Only the NAME is taken: the value is whatever cargo put into this
/// wrapper's own environment, so nothing read from the file is ever sent.
///
/// The text comes from a file in the user's target directory, so it is capped
/// (names, count) and every name is validated like the executor does
/// (`guard::build_env_name_ok`); malformed lines are ignored.
pub fn parse_build_env_names(stdout: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in stdout.lines() {
        let rest = line
            .strip_prefix("cargo::rustc-env=")
            .or_else(|| line.strip_prefix("cargo:rustc-env="));
        let Some((name, _value)) = rest.and_then(|r| r.split_once('=')) else {
            continue;
        };
        if crate::guard::build_env_name_ok(name) && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
            if out.len() == crate::guard::MAX_BUILD_ENV {
                break;
            }
        }
    }
    out
}

/// The output file cargo wrote for the build script run of the package whose
/// `OUT_DIR` is `out_dir`, or `None` when it is not there. Layouts:
/// - current: `<build>/<pkg>/<hash>/out`, output in `<build>/<pkg>/<hash>/run/stdout`;
/// - older: `<build>/<pkg>-<hash>/out`, output in `<build>/<pkg>-<hash>/output`.
///
/// Both files are written by cargo from the build script's stdout. Nothing is
/// guessed: any other shape of `OUT_DIR` yields `None`.
pub fn build_script_output_file(out_dir: &Path) -> Option<PathBuf> {
    if out_dir.file_name()? != "out" {
        return None;
    }
    let unit = out_dir.parent()?;
    [unit.join("run").join("stdout"), unit.join("output")]
        .into_iter()
        .find(|p| p.is_file())
}

/// Largest build-script output read; anything bigger is ignored.
const MAX_BUILD_OUTPUT_BYTES: u64 = 8 * 1024 * 1024;

/// Names the local build-script output declares with `rustc-env`. `None` when
/// the file cannot be found or read while `OUT_DIR` is set.
pub(super) fn build_env_names_from_out_dir(out_dir: &Path) -> Option<Vec<String>> {
    let file = build_script_output_file(out_dir)?;
    if std::fs::metadata(&file).ok()?.len() > MAX_BUILD_OUTPUT_BYTES {
        return None;
    }
    let bytes = std::fs::read(&file).ok()?;
    Some(parse_build_env_names(&String::from_utf8_lossy(&bytes)))
}

/// `-C extra-filename=X` in any of the spellings cargo and users write.
pub use crabfarm_compiler::artifacts::extra_filename;

/// Where rustc wrote the dep-info of this invocation.
pub(super) fn dep_info_file(cand: &RemoteCandidate, args: &[String]) -> PathBuf {
    cand.out_dir
        .to_local()
        .join(format!("{}{}.d", cand.crate_name, extra_filename(args)))
}

/// Names recorded for `crate_name` that are set now and are not part of the
/// forwarded environment: the crate cannot be built on a peer.
pub(super) fn blocked_env(
    data_dir: &Path,
    crate_name: &str,
    forwarded: &HashSet<String>,
    is_set: impl Fn(&str) -> bool,
) -> Vec<String> {
    crate::envlearn::recorded(data_dir, crate_name)
        .into_iter()
        .filter(|n| is_set(n) && !forwarded.contains(&n.to_ascii_uppercase()))
        .collect()
}

/// Record the env dependencies of the `.d` file the LOCAL rustc just wrote
/// (never one that came from a peer) so the crate stays local while they are
/// set (CF-18). Recording does not forward anything.
/// True when the dep-info was read and lists no such variable.
pub(super) fn learn_env_deps(
    data_dir: &Path,
    crate_name: &str,
    dep_file: &Path,
    forwarded: &HashSet<String>,
) -> bool {
    learn_env_deps_with(data_dir, crate_name, dep_file, forwarded, |n| {
        std::env::var_os(n).is_some()
    })
}

pub(super) fn learn_env_deps_with(
    data_dir: &Path,
    crate_name: &str,
    dep_file: &Path,
    forwarded: &HashSet<String>,
    is_set: impl Fn(&str) -> bool,
) -> bool {
    let Ok(text) = std::fs::read_to_string(dep_file) else {
        return false;
    };
    let missing = missing_env_deps(&text, forwarded, is_set);
    if !missing.is_empty() {
        let _ = crate::envlearn::remember(data_dir, crate_name, &missing);
    }
    missing.is_empty()
}

/// Names a freshly written `.d` file lists as env dependencies that are set
/// here but were not part of the job's environment.
pub fn missing_env_deps(
    dep_info: &str,
    forwarded: &HashSet<String>,
    is_set: impl Fn(&str) -> bool,
) -> Vec<String> {
    rewrite::env_deps(dep_info)
        .into_iter()
        .filter(|n| is_set(n) && !forwarded.contains(&n.to_ascii_uppercase()))
        .collect()
}
