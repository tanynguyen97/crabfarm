//! Stable compiler paths for sharing of registry dependency results.
//! Physical I/O stays unchanged; only explicitly understood compiler path roles
//! are remapped. Sources remain at the same registry location in this first version.
use crate::paths::cache_path;
use crate::proto::{Arg, ClientPath, EnvValue, JobSpec, PathStyle};
use crate::rewrite::Rewriter;
use crate::rustc_args::RemoteCandidate;

pub type Roots = Vec<(ClientPath, ClientPath)>;

/// The stable remap scopes are supported by the pinned generation of rustc.
pub fn supported(toolchain: &crate::proto::ToolchainId) -> bool {
    if toolchain.host != "x86_64-pc-windows-msvc" {
        return false;
    }
    let mut numbers = toolchain.release.split(['.', '-']);
    matches!((numbers.next().and_then(|n| n.parse::<u32>().ok()), numbers.next().and_then(|n| n.parse::<u32>().ok())), (Some(1), Some(minor)) if minor >= 100)
}

/// Plan stable paths using the original invocation, before any remote-only edits.
pub fn invocation_policy(
    expanded: &[String],
    toolchain: &crate::proto::ToolchainId,
    cwd: &ClientPath,
    env: &[(String, EnvValue)],
) -> Option<(RemoteCandidate, Roots)> {
    if !supported(toolchain) {
        return None;
    }
    let local_cwd = cwd.to_local();
    let candidate = crate::rustc_args::classify_typed(
        expanded,
        &crate::rustc_args::ClassifyOptions {
            host_triple: &toolchain.host,
            cwd: &local_cwd,
            style: cwd.style,
            strip_incremental: false,
        },
    )
    .ok()?;
    let roots = policy(&candidate, cwd, env)?;
    Some((candidate, roots))
}

/// Produce deterministic roots, or decline an invocation we cannot normalize.
pub fn policy(
    candidate: &RemoteCandidate,
    cwd: &ClientPath,
    env: &[(String, EnvValue)],
) -> Option<Roots> {
    let package = env
        .iter()
        .find_map(|(name, value)| match (name.as_str(), value) {
            ("CARGO_MANIFEST_DIR", EnvValue::Path(path)) => Some(path),
            _ => None,
        })?;
    let registry = package.path.replace('\\', "/");
    if !registry.contains("/registry/src/")
        || !candidate.input.starts_with(package)
        || candidate.search_dirs.len() + candidate.externs.len() > 30
        || candidate.is_proc_macro
        || candidate.is_test
        || candidate
            .crate_types
            .iter()
            .any(|kind| !matches!(kind.as_str(), "lib" | "rlib"))
        || !candidate.link_libs.is_empty()
        || env
            .iter()
            .any(|(k, _)| k == "OUT_DIR" || k == "CARGO_PRIMARY_PACKAGE")
        || candidate
            .search_dirs
            .iter()
            .any(|(kind, _)| kind != "dependency") || candidate.args.iter().any(|a| {
        matches!(a, Arg::RemapFrom { .. })
            || matches!(a, Arg::Plain(s) if s.contains("remap-path") || s.contains("incremental"))
    })
        || !candidate
            .args
            .iter()
            .any(|a| matches!(a, Arg::Path(p) if *p == candidate.input))
    {
        return None;
    }
    if cwd.path.len() > 1024
        || candidate.out_dir.path.len() > 1024
        || candidate
            .search_dirs
            .iter()
            .any(|(_, p)| p.path.len() > 1024)
    {
        return None;
    }
    let base = match cwd.style {
        PathStyle::Windows => "C:\\__crabfarm_v1",
        PathStyle::Posix => "/__crabfarm_v1",
    };
    let mut roots = Vec::new();
    if !package.starts_with(cwd) && !cwd.starts_with(package) {
        roots.push((
            cwd.clone(),
            ClientPath::parse(cwd.style, &format!("{base}/cwd"))?,
        ));
    } else if cwd != package {
        return None;
    }
    roots.push((
        candidate.out_dir.clone(),
        ClientPath::parse(cwd.style, &format!("{base}/out"))?,
    ));
    for (index, (_, path)) in candidate.search_dirs.iter().enumerate() {
        if roots.iter().any(|(p, _)| p == path) {
            continue;
        }
        roots.push((
            path.clone(),
            ClientPath::parse(cwd.style, &format!("{base}/deps{index}"))?,
        ));
    }
    // Cargo can pass the same metadata file from a pipelined unit's out-dir
    // or its finished copy in deps. Give each direct extern its own file role;
    // retain its filename (including Cargo's identity hash) and content hash.
    for (index, path) in candidate.externs.iter().enumerate() {
        let filename = path.path.rsplit(['/', '\\']).next()?;
        if !filename.ends_with(".rmeta") && !filename.ends_with(".rlib") {
            return None;
        }
        if path.path.len() > 1024 {
            return None;
        }
        roots.push((
            path.clone(),
            ClientPath::parse(cwd.style, &format!("{base}/extern{index}/{filename}"))?,
        ));
    }
    // Only an explicit extern file may overlap a directory role. Longest
    // prefix wins for the file; the surrounding directory remains independent.
    for (index, (physical, _)) in roots.iter().enumerate() {
        if package.starts_with(physical)
            || physical.starts_with(package)
            || roots[..index].iter().any(|(p, _)| {
                p.starts_with(physical)
                    || (physical.starts_with(p) && !is_extern_role(&roots[index].1))
            })
        {
            return None;
        }
    }
    if roots.iter().any(|(_, logical)| logical.path.len() > 128) {
        return None;
    }
    Some(roots)
}

/// Validate a peer's policy using the same classifier as the wrapper.
pub fn validate(spec: &JobSpec) -> bool {
    if !spec.cache_paths.is_empty() && !supported(&spec.toolchain) {
        return false;
    }
    if spec.cache_paths.len() > 32 {
        return false;
    }
    if spec.cache_paths.is_empty() {
        return !spec.shared_cache;
    }
    let args = crate::rustc_args::render_args(&spec.args, &|p| p.path.clone());
    let cwd = spec.cwd.to_local();
    let crate::rustc_args::Classified::Remote(candidate) = crate::rustc_args::classify(
        &args,
        &crate::rustc_args::ClassifyOptions {
            host_triple: &spec.toolchain.host,
            cwd: &cwd,
            style: spec.cwd.style,
            strip_incremental: false,
        },
    ) else {
        return false;
    };
    policy(&candidate, &spec.cwd, &spec.env).as_ref() == Some(&spec.cache_paths)
        && (!spec.shared_cache
            || (!spec.needs_host
                && spec.target == spec.toolchain.host
                && spec.build_env.is_empty()
                && spec.extra_env.is_empty()))
}

fn is_extern_role(logical: &ClientPath) -> bool {
    let mut parts = logical.path.rsplit(['/', '\\']);
    let Some(filename) = parts.next() else {
        return false;
    };
    let Some(role) = parts.next() else {
        return false;
    };
    (filename.ends_with(".rmeta") || filename.ends_with(".rlib"))
        && role
            .strip_prefix("extern")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Remaps for a local compile, including node-absent and retry paths.
pub fn local_remaps(roots: &[(ClientPath, ClientPath)]) -> Vec<String> {
    let mut args = vec!["--remap-path-scope=all".into()];
    args.extend(roots.iter().flat_map(|(physical, logical)| {
        [
            "--remap-path-prefix".into(),
            format!("{}={}", physical.path, logical.path),
        ]
    }));
    args
}

/// Translate producer paths to the current request, through stable role names.
pub fn relocation(
    producer: &[(ClientPath, ClientPath)],
    requester: &[(ClientPath, ClientPath)],
) -> Option<Rewriter> {
    if producer.len() != requester.len() {
        return None;
    }
    let mut pairs = Vec::new();
    for roots in [producer, requester] {
        for (index, (physical, logical)) in roots.iter().enumerate() {
            if physical.path.len() > 1024
                || logical.path.len() > 128
                || roots[..index].iter().any(|(p, l)| {
                    l == logical
                        || p.starts_with(physical)
                        || (physical.starts_with(p) && !is_extern_role(logical))
                })
            {
                return None;
            }
        }
    }
    for (physical, logical) in producer {
        let (to, _) = requester.iter().find(|(_, role)| role == logical)?;
        if physical.style != to.style {
            return None;
        }
        pairs.push((physical.path.clone(), to.path.clone()));
    }
    Some(Rewriter::new(
        pairs,
        requester
            .first()
            .is_some_and(|(p, _)| p.style == PathStyle::Windows),
    ))
}

pub fn relocate_path(
    path: &ClientPath,
    producer: &[(ClientPath, ClientPath)],
    requester: &[(ClientPath, ClientPath)],
) -> ClientPath {
    cache_path(&cache_path(path, producer, false), requester, true)
}

#[cfg(test)]
mod tests;
