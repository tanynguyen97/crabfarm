//! Executor-side validation of a `JobSpec` (CF-8, DESIGN section 9).
//!
//! The submitter classifies and maps the command line, but the executing peer
//! must not trust that: a peer that receives `Arg::Plain("--out-dir=D:\x")`
//! would pass the path through unmapped. Everything here mirrors
//! `rustc_args::classify`: the argument list is checked with the same flag
//! parser, and anything the classifier would have refused, or would have
//! turned into a structured path, is refused when it shows up in the wrong
//! shape. A refused job ends in `Message::Error`, and the submitter runs it
//! locally (DESIGN section 10).

use crate::proto::JobSpec;

mod arguments;
mod environment;
mod limits;

use arguments::check_crate_name;
pub use arguments::validate_args;
pub use environment::{
    APPLE_DEPLOYMENT_VARS, MAX_BUILD_ENV, MAX_BUILD_ENV_NAME, build_env_name_ok, design_env,
    env_name_eq, env_name_key, extra_env_name_ok, validate_env,
};
pub(crate) use limits::collision_key;
pub use limits::{MAX_DIRS, MAX_INPUT_FILES, MAX_MATERIALIZED_BYTES, check_caps, check_collisions};

/// What the executing node decides on its own, never what the job says.
pub struct Policy<'a> {
    /// Host triple of the toolchain that would run the job.
    pub peer_host: &'a str,
    /// Names the operator of this node accepts as `extra_env` (config
    /// `accept_env`). Empty by default: a job that declares any other
    /// variable is refused and runs on the submitter.
    pub accept_env: &'a [String],
    /// Whether this node's own environment defines a name.
    pub node_has: &'a dyn Fn(&str) -> bool,
    /// The sandbox file system ignores case and Unicode normalization.
    pub case_insensitive: bool,
    /// Config `accept_build_env` (CF-25): take the names a submitter's build
    /// script declared. A job that declares any is refused when this is false.
    pub accept_build_env: bool,
}

/// Everything that can be decided without touching the file system.
pub fn validate_spec(spec: &JobSpec, policy: &Policy) -> Result<(), String> {
    check_caps(spec)?;
    if spec.link_profile.is_some() != crate::msvc_linking::eligible_args(&spec.args) {
        return Err("executable profile and invocation disagree".into());
    }
    if spec.link_profile.is_some()
        && (spec.target != crate::msvc_linking::TARGET
            || spec.toolchain.host != policy.peer_host
            || spec.target != policy.peer_host
            || !spec.no_retain
            || !spec.needs_host
            || spec.shared_cache
            || spec
                .inputs
                .iter()
                .any(|input| crate::paths::is_proc_macro_lib(&input.path))
            || !spec.cache_paths.is_empty())
    {
        return Err("invalid executable linking policy".into());
    }
    let same_host = spec.toolchain.host == policy.peer_host;
    if !same_host {
        if spec.needs_host
            || spec
                .inputs
                .iter()
                .any(|input| crate::paths::is_proc_macro_lib(&input.path))
        {
            return Err("host-dependent inputs require a matching host".into());
        }
        if !spec.cache_paths.is_empty() {
            return Err("stable compiler paths require the submitter host".into());
        }
    }
    if !crate::cache_paths::validate(spec) {
        return Err("invalid stable compiler path policy".into());
    }
    check_crate_name(spec)?;
    check_collisions(spec, policy.case_insensitive)?;
    validate_args(&spec.args, same_host)?;
    validate_env(spec, policy)
}

#[cfg(test)]
use crate::proto::{Arg, EnvValue, PathStyle};
#[cfg(test)]
use arguments::MAX_CRATE_NAME;
#[cfg(test)]
mod tests;
