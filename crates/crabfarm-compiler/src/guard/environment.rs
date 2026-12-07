//! Environment allow-lists and operator/build-script declaration validation.

use super::Policy;
use crate::proto::{EnvValue, JobSpec};

/// Names `CARGO_PKG_<X>` that cargo sets for every crate it compiles.
const PKG_SUFFIXES: [&str; 14] = [
    "VERSION",
    "VERSION_MAJOR",
    "VERSION_MINOR",
    "VERSION_PATCH",
    "VERSION_PRE",
    "AUTHORS",
    "NAME",
    "DESCRIPTION",
    "HOMEPAGE",
    "REPOSITORY",
    "LICENSE",
    "LICENSE_FILE",
    "RUST_VERSION",
    "README",
];

/// The minimum OS version rustc bakes into the objects of an Apple target is
/// read from these variables (rustc_target `apple::deployment_target`), so the
/// output depends on them: they travel with a job when the submitter has them
/// set, are part of the compile-cache key, and a peer's own value never reaches
/// a job (`exec::is_build_var`). They are harmless numbers; for other targets
/// rustc ignores them.
pub const APPLE_DEPLOYMENT_VARS: [&str; 5] = [
    "MACOSX_DEPLOYMENT_TARGET",
    "IPHONEOS_DEPLOYMENT_TARGET",
    "TVOS_DEPLOYMENT_TARGET",
    "WATCHOS_DEPLOYMENT_TARGET",
    "XROS_DEPLOYMENT_TARGET",
];

/// The variables a job gets from the submitter without anybody listing them
/// (CF-18, DESIGN section 9). Allow-list, matched case-insensitively (Windows
/// environment names are):
///
/// - the Apple deployment-target variables ([`APPLE_DEPLOYMENT_VARS`]);
/// - what cargo sets for the crates it compiles ("Environment variables Cargo
///   sets for crates", doc.rust-lang.org/cargo/reference/environment-variables.html):
///   `CARGO`, `CARGO_MANIFEST_DIR`, `CARGO_MANIFEST_PATH`, `CARGO_MANIFEST_LINKS`,
///   `CARGO_PKG_*` (the fixed set above, not a prefix), `CARGO_CRATE_NAME`,
///   `CARGO_BIN_NAME`, `CARGO_PRIMARY_PACKAGE`, `CARGO_TARGET_TMPDIR`,
///   `CARGO_RUSTC_CURRENT_DIR`, `CARGO_BIN_EXE_<name>`, `OUT_DIR`;
/// - `CARGO_CFG_*`: the cfg values cargo derives from the target; cargo sets
///   them for build scripts only, but they carry no user data and are accepted
///   for a crate whose build script re-exports them with `rustc-env`;
/// - `RUSTC_BOOTSTRAP`: not set by cargo, but the user's own value changes what
///   rustc accepts, so a build that has it set must get it on the peer too.
///
/// Everything else is not forwarded unless the user lists it in `forward_env`
/// (and the peer in `accept_env`): `DEP_*`, `TARGET`, `HOST`, `PROFILE`,
/// `NUM_JOBS`, `OPT_LEVEL` and `DEBUG` are build-script variables that cargo
/// does not pass to rustc, and nothing else with a `CARGO_` prefix goes along:
/// `CARGO_REGISTRY_TOKEN` and `CARGO_REGISTRIES_<name>_TOKEN` are credentials.
/// `CARGO_MAKEFLAGS` is machine-local (jobserver handles) and never sent.
pub fn design_env(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    if APPLE_DEPLOYMENT_VARS.contains(&up.as_str()) {
        return true;
    }
    if matches!(
        up.as_str(),
        "CARGO"
            | "CARGO_MANIFEST_DIR"
            | "CARGO_MANIFEST_PATH"
            | "CARGO_MANIFEST_LINKS"
            | "CARGO_CRATE_NAME"
            | "CARGO_BIN_NAME"
            | "CARGO_PRIMARY_PACKAGE"
            | "CARGO_TARGET_TMPDIR"
            | "CARGO_RUSTC_CURRENT_DIR"
            | "OUT_DIR"
            | "RUSTC_BOOTSTRAP"
    ) {
        return true;
    }
    if let Some(rest) = up.strip_prefix("CARGO_PKG_") {
        return PKG_SUFFIXES.contains(&rest);
    }
    up.strip_prefix("CARGO_CFG_")
        .or_else(|| up.strip_prefix("CARGO_BIN_EXE_"))
        .is_some_and(|rest| !rest.is_empty())
}

/// Whether two names are the same environment variable on the machine this
/// code runs on (CF-25): names are case-insensitive on Windows only. On Unix
/// `Path` and `PATH` are two variables, so listing one in `forward_env` or
/// `accept_env` must not select the other.
pub fn env_name_eq(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// Canonical key under the same platform rules as [`env_name_eq`].
pub fn env_name_key(name: &str) -> std::borrow::Cow<'_, str> {
    if cfg!(windows) && name.bytes().any(|b| b.is_ascii_lowercase()) {
        std::borrow::Cow::Owned(name.to_ascii_uppercase())
    } else {
        std::borrow::Cow::Borrowed(name)
    }
}

/// Build-script data names that only become a string in the crate (`env!`).
/// Every other `GIT_` name is git's own control variable (repository, config,
/// helpers, transport, tracing, and whatever git adds later), so the rule
/// cannot drift: new git variables are blocked by default, and only this exact
/// short list is allowed. `up` is upper-case.
const GIT_DATA_NAMES: &[&str] = &[
    "GIT_HASH",
    "GIT_SHA",
    "GIT_SHORT_HASH",
    "GIT_COMMIT",
    "GIT_COMMIT_HASH",
    "GIT_COMMIT_DATE",
    "GIT_BRANCH",
    "GIT_DESCRIBE",
    "GIT_TAG",
    "GIT_VERSION",
];

fn is_git_control_var(up: &str) -> bool {
    up.starts_with("GIT_") && !GIT_DATA_NAMES.contains(&up)
}

/// True when `name` is a variable the farm must never accept, even when the
/// submitter lists it: it changes which program runs or how it is loaded, or
/// belongs to the machine (search path, loader, wrappers, temp and home dirs).
fn never_forward(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    up.is_empty()
        || up.contains(['=', '\0'])
        || up.starts_with("LD_")
        || up.starts_with("DYLD_")
        || up.starts_with("RUSTC")
        || up.starts_with("RUSTDOC")
        || up.starts_with("RUSTUP")
        || up.starts_with("CARGO_MAKEFLAGS")
        || up.starts_with("CARGO_REGISTR")
        // Tools the compiler or linker starts, or whose search path and
        // network behaviour they change (CF-25). `RUST_LOG` is not here: it only
        // makes rustc print more, which the submitter treats as diagnostics.
        || up.starts_with("SSL_")
        // Every `GIT_` name except the short list of build-script data names
        // (`GIT_HASH`, ...): see `GIT_DATA_NAMES`.
        || is_git_control_var(&up)
        || up.starts_with("SSH_")
        || up.starts_with("PYTHON")
        || up.starts_with("PERL5")
        || up.starts_with("RUBY")
        // C runtime, locale, allocator and Visual Studio / SDK discovery:
        // they change which libraries or tools a compile or link finds (CF-27).
        || up.starts_with("MALLOC_")
        || up.starts_with("VSCMD_")
        || matches!(
            up.as_str(),
            "NODE_OPTIONS"
                | "NODE_PATH"
                | "_LINK_"
                | "LINK"
                | "CL"
                | "_CL_"
                | "COMPILER_PATH"
                | "GCC_EXEC_PREFIX"
                | "LIBRARY_PATH"
                | "CPATH"
                | "C_INCLUDE_PATH"
                | "CPLUS_INCLUDE_PATH"
                | "SDKROOT"
                | "DEVELOPER_DIR"
                | "HTTP_PROXY"
                | "HTTPS_PROXY"
                | "ALL_PROXY"
                | "NO_PROXY"
                | "JAVA_TOOL_OPTIONS"
                | "GLIBC_TUNABLES"
                | "GCONV_PATH"
                | "LOCPATH"
                | "NLSPATH"
                | "VCINSTALLDIR"
                | "VSINSTALLDIR"
                | "VCTOOLSINSTALLDIR"
                | "WINDOWSSDKDIR"
                | "WINDOWSSDKVERSION"
                | "UNIVERSALCRTSDKDIR"
                | "__COMPAT_LAYER"
                | "RUST_TARGET_PATH"
                | "DEPENDENCIES_OUTPUT"
                | "SUNPRO_DEPENDENCIES"
                | "OPENSSL_CONF"
                | "OPENSSL_MODULES"
        )
        || matches!(
            up.as_str(),
            "PATH"
                | "PATHEXT"
                | "CARGO_HOME"
                | "RUSTFLAGS"
                | "MAKEFLAGS"
                | "MFLAGS"
                | "MAKELEVEL"
                | "SYSTEMROOT"
                | "WINDIR"
                | "COMSPEC"
                | "TEMP"
                | "TMP"
                | "TMPDIR"
                | "HOME"
                | "USERPROFILE"
                | "APPDATA"
                | "LOCALAPPDATA"
                | "LIB"
                | "INCLUDE"
                | "LIBPATH"
                | "SHELL"
                | "IFS"
        )
}

/// Names a submitter may put into `forward_env` at all. Also used on the
/// submitter side, so `forward_env = ["PATH"]` is never sent. This is a floor
/// under the executor's own allow-list (`Policy::accept_env`), not a way to
/// accept anything it does not exclude.
pub fn extra_env_name_ok(name: &str) -> bool {
    !never_forward(name)
}

/// Most names a job may declare in `build_env` (CF-21), on both sides.
pub const MAX_BUILD_ENV: usize = 64;
/// Longest `build_env` name.
pub const MAX_BUILD_ENV_NAME: usize = 128;

/// A name the wrapper may declare in `build_env` and the executor accepts:
/// environment-variable syntax (`[A-Za-z_][A-Za-z0-9_]*`, at most
/// [`MAX_BUILD_ENV_NAME`] bytes) and not on the never-list. The same function
/// runs on both sides, so what the wrapper sends is what the executor accepts.
pub fn build_env_name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.len() <= MAX_BUILD_ENV_NAME
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !never_forward(name)
}

/// Check the job environment (CF-8, CF-18, CF-19, CF-21).
///
/// Every variable must be on the allow-list (`design_env`), be declared in
/// `build_env` (names the crate's own build script emitted; accepted without
/// operator listing, subject to the never-list), or be declared in
/// `extra_env` AND listed in the operator's `accept_env`; the hard floor
/// (`never_forward`: `PATH`, loader, wrapper and machine variables) holds even
/// then, and a declared name may not override a variable of the peer's own
/// environment.
///
/// `RUSTC_BOOTSTRAP` is accepted because DESIGN section 9 forwards it and it
/// only reaches the job when the submitter set it itself (the job environment
/// is the submitter's forwarded set); a local build with that variable behaves
/// the same. The peer's own `RUSTC_BOOTSTRAP` never reaches a job
/// (`exec::is_build_var`).
pub fn validate_env(spec: &JobSpec, policy: &Policy) -> Result<(), String> {
    for n in &spec.extra_env {
        let accepted = policy.accept_env.iter().any(|a| env_name_eq(a, n));
        if !extra_env_name_ok(n) || design_env(n) || !accepted || (policy.node_has)(n) {
            return Err("job declares a variable this node does not accept".into());
        }
    }
    if !spec.build_env.is_empty() && !policy.accept_build_env {
        return Err("this node does not accept build-script variables".into());
    }
    if spec.build_env.len() > MAX_BUILD_ENV {
        return Err("job declares too many build-script variables".into());
    }
    for n in &spec.build_env {
        // Same rule as for `extra_env`: a declared name never overrides what
        // the peer itself has set (the job then runs on the submitter).
        if !build_env_name_ok(n) || (policy.node_has)(n) {
            return Err("job declares a build-script variable this node does not accept".into());
        }
    }
    for (k, v) in &spec.env {
        if never_forward(k) && !env_name_eq(k, "RUSTC_BOOTSTRAP") {
            return Err("job sets a variable the farm does not forward".into());
        }
        let declared = spec.extra_env.iter().any(|e| env_name_eq(e, k))
            || spec.build_env.iter().any(|e| env_name_eq(e, k));
        if !design_env(k) && !declared {
            return Err("job sets a variable that is not forwarded".into());
        }
        if let EnvValue::Plain(s) = v
            && s.contains('\0')
        {
            return Err("variable value contains NUL".into());
        }
    }
    Ok(())
}
