//! Parse and classify a rustc command line (DESIGN section 5).
//!
//! Principle: when in doubt, `Local`. A flag this module does not know is
//! passed through verbatim, unless it carries something that looks like an
//! absolute path, because such a path would not exist on a peer.

use crate::proto::{Arg, ClientPath, PathStyle};
use std::path::Path;

mod classify;
mod parser;
mod portable;
pub(crate) mod semantic;
use classify::classify_inner;
pub(crate) use parser::{
    ALLOWED_EMIT, SEARCH_KINDS, codegen_key_remote_ok, looks_absolute, output_types_ok, parse_flag,
};
pub use portable::translate_relative_paths;

/// A typed rejection independent of its diagnostic wording.
#[derive(Debug)]
pub struct LocalClassification {
    pub reason: crate::proto::LocalReason,
    pub why: String,
}

impl LocalClassification {
    pub(super) fn new(reason: crate::proto::LocalReason, why: impl Into<String>) -> Self {
        Self {
            reason,
            why: why.into(),
        }
    }
}
impl From<String> for LocalClassification {
    fn from(why: String) -> Self {
        Self::new(crate::proto::LocalReason::UnsupportedInvocation, why)
    }
}
impl From<&str> for LocalClassification {
    fn from(why: &str) -> Self {
        why.to_owned().into()
    }
}

/// Classify without coupling scheduling policy to human-readable wording.
pub fn classify_typed(
    args: &[String],
    opts: &ClassifyOptions,
) -> Result<RemoteCandidate, LocalClassification> {
    classify_inner(args, opts)
}

/// Result of classifying one invocation.
// The candidate is the common large case and is consumed once; boxing it would
// only change the interface the other packages build on.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Classified {
    /// Run locally without contacting the node. `why` is for debug logs.
    Local { why: String },
    /// Candidate for remote execution.
    Remote(RemoteCandidate),
}

#[derive(Debug, Clone)]
pub struct RemoteCandidate {
    /// Structured args after argfile expansion, with `--target` added when
    /// absent (`added_target`) and `-C incremental` removed when
    /// `strip_incremental`. Every absolute path is an `Arg::Path`-like variant.
    /// Relative paths stay `Plain` (rustc runs in the mapped client cwd, so
    /// diagnostics keep showing the same relative paths as a local run).
    /// A `-C linker=<absolute path>` is kept as `PrefixedPath` with prefix
    /// `-Clinker=` (or `linker=` after a separate `-C`): the executor decides
    /// whether the file exists on its host. Controlled executable jobs select
    /// a locally verified bundled linker; other jobs may drop an unavailable flag.
    pub args: Vec<Arg>,
    pub crate_name: String,
    pub crate_types: Vec<String>,
    pub target: String,
    pub added_target: bool,
    /// Primary input `.rs` file.
    pub input: ClientPath,
    pub out_dir: ClientPath,
    /// `--extern` files.
    pub externs: Vec<ClientPath>,
    /// `-L` search dirs with their kind (`dependency`, `native`, `all`, `crate`,
    /// `framework`; `all` when no kind given).
    pub search_dirs: Vec<(String, ClientPath)>,
    /// `-l` libraries: (kind, name), kind `dylib` when none given;
    /// modifiers like `static:+bundle` are kept in kind.
    pub link_libs: Vec<(String, String)>,
    pub emits: Vec<String>,
    pub artifacts: ArtifactPlan,
    pub is_proc_macro: bool,
    /// A test harness; never an extern dependency product.
    pub is_test: bool,
    /// A controlled same-host MSVC final link; never result-cacheable.
    pub links_executable: bool,
    /// Library files usable as extern dependencies, produced in out_dir.
    /// Binary/test metadata outputs belong only to `artifacts.required`.
    /// Library names
    /// (`lib<name><extra-filename>.rlib/.rmeta`, proc-macro library named per
    /// host OS: `<name><extra>.dll`, `lib<name><extra>.so`, `lib<name><extra>.dylib`),
    /// from `--crate-name`, `-C extra-filename`, crate types and emits.
    pub produces: Vec<ClientPath>,
}

/// Compiler output destinations; `produces` separately tracks only extern artifacts.
#[derive(Debug, Clone)]
pub struct ArtifactPlan {
    pub dep_info: Option<ClientPath>,
    /// Outputs whose paths we know and require before accepting a remote success.
    /// Unmodeled output kinds keep the wrapper local.
    pub required: Vec<ClientPath>,
    pub complete: bool,
}

pub struct ClassifyOptions<'a> {
    /// Host triple of the local rustc (`rustc -vV` host).
    pub host_triple: &'a str,
    pub cwd: &'a Path,
    pub style: PathStyle,
    /// `remote_incremental = "strip"`.
    pub strip_incremental: bool,
}

/// Expand `@file` arguments (one arg per line, UTF-8, CRLF tolerated).
/// Reads the files; errors are returned so the caller runs locally.
/// Like rustc, expansion is not recursive.
pub fn expand_argfiles(args: &[String]) -> std::io::Result<Vec<String>> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        match a.strip_prefix('@') {
            Some(file) if !file.is_empty() => {
                let text = std::fs::read_to_string(file)?;
                // `lines()` drops `\r\n` and `\n` alike and the final terminator.
                out.extend(text.lines().map(str::to_string));
            }
            _ => out.push(a.clone()),
        }
    }
    Ok(out)
}

/// Inspect expanded Rust flags using the same tokenizer as classification.
pub fn has_incremental(args: &[String]) -> bool {
    let mut index = 0;
    while index < args.len() {
        match parse_flag(args, index) {
            Ok(Some(flag)) => {
                if flag.name == "-C" && flag.value.split('=').next() == Some("incremental") {
                    return true;
                }
                index += flag.original.len();
            }
            _ => index += 1,
        }
    }
    false
}

/// Classify expanded args (without the rustc path).
pub fn classify(args: &[String], opts: &ClassifyOptions) -> Classified {
    match classify_inner(args, opts) {
        Ok(c) => Classified::Remote(c),
        Err(rejection) => Classified::Local { why: rejection.why },
    }
}

/// Recover the output/extern plan of an incremental plain library without
/// authorizing a remote invocation or changing any arguments of the local run.
/// Only Cargo's ordinary named outputs with JSON artifact notices are tracked.
pub fn incremental_library(
    expanded: &[String],
    opts: &ClassifyOptions<'_>,
) -> Option<RemoteCandidate> {
    if !has_incremental(expanded) {
        return None;
    }
    let mut artifacts = false;
    let mut i = 0;
    while i < expanded.len() {
        if let Some(flag) = parse_flag(expanded, i).ok()? {
            match flag.name {
                "-o" => return None,
                "--emit" if flag.value.contains('=') => return None,
                "--json" => artifacts = flag.value.split(',').any(|kind| kind == "artifacts"),
                _ => {}
            }
            i += flag.original.len();
        } else {
            i += 1;
        }
    }
    if !artifacts {
        return None;
    }
    let candidate = classify_inner(
        expanded,
        &ClassifyOptions {
            strip_incremental: true,
            ..*opts
        },
    )
    .ok()?;
    if candidate.is_proc_macro
        || !candidate.link_libs.is_empty()
        || candidate
            .search_dirs
            .iter()
            .any(|(kind, _)| kind != "dependency")
        || candidate.produces.is_empty()
        || candidate.produces.len() > crate::proto::MAX_TRACKED_LOCAL_OUTPUTS
        || candidate.externs.len() > crate::proto::MAX_TRACKED_LOCAL_EXTERNS
        || candidate
            .produces
            .iter()
            .chain(&candidate.externs)
            .any(|path| path.path.len() > crate::proto::MAX_TRACKED_LOCAL_PATH)
    {
        return None;
    }
    Some(candidate)
}

/// Render structured args to strings, using `map` for each client path
/// (identity rendering for a local run, sandbox mapping on a peer).
///
/// `classify` always emits `--remap-path-prefix` as its own `Plain` argument
/// followed by one `RemapFrom` holding the value, which renders to
/// `<mapped FROM>=<TO>`.
pub fn render_args(args: &[Arg], map: &dyn Fn(&ClientPath) -> String) -> Vec<String> {
    args.iter()
        .map(|a| match a {
            Arg::Plain(s) => s.clone(),
            Arg::Path(p) => map(p),
            Arg::PrefixedPath { prefix, path } => format!("{prefix}{}", map(path)),
            Arg::RemapFrom { from, to } => format!("{}={to}", map(from)),
        })
        .collect()
}

/// True when an invocation is a build-script probe (CF-42): `OUT_DIR` is set
/// and either `--out-dir` or the primary input file lies under `OUT_DIR`.
/// Build scripts (`anyhow`, `thiserror`, `proc_macro2`, `autocfg`, ...) invoke
/// `rustc` through `RUSTC_WRAPPER` on small compiler-feature probes whose
/// failure on stable is expected; keeping them local avoids wasted round trips
/// and false remote-failure counts.
pub fn is_build_script_probe(cand: &RemoteCandidate, out_dir_env: Option<&str>) -> bool {
    let Some(env_out) = out_dir_env.filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(env_cp) = ClientPath::parse(cand.out_dir.style, env_out) else {
        return false;
    };
    cand.out_dir.starts_with(&env_cp) || cand.input.starts_with(&env_cp)
}

#[cfg(test)]
mod tests;
