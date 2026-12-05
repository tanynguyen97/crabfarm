//! Read-only project, install, library and authenticated node fact collection.

use super::{Facts, Libs, NodeView, Project};
use crate::cargo_cmd::{self, WrapperSource};
use crate::proto::Message;
use crate::{config, daemon, farm, ipc, service};
use std::path::{Path, PathBuf};

// ------------------------------------------------------------------ gathering

fn first_on_path(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
}

pub(super) fn cargo_home() -> Option<PathBuf> {
    std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join(".cargo")))
}

fn child_dirs(parent: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

fn is_profile_dir(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some("debug" | "release")
    ) || ["deps", "build", "examples", "incremental", ".fingerprint"]
        .iter()
        .any(|name| path.join(name).is_dir())
}

/// Compiler artifact directories in host and cross-target profiles. Also
/// inspect Cargo's example and unit output locations without recursively
/// searching generated files or incremental caches.
fn library_dirs(target: &Path) -> Vec<PathBuf> {
    let mut profiles = Vec::new();
    if is_profile_dir(target) {
        profiles.push(target.to_path_buf());
    } else {
        for root in child_dirs(target) {
            if is_profile_dir(&root) {
                profiles.push(root);
            } else {
                profiles.extend(child_dirs(&root).into_iter().filter(|p| is_profile_dir(p)));
            }
        }
    }

    let mut out = Vec::new();
    for profile in profiles {
        for location in ["", "deps", "examples", "examples/deps"] {
            let artifacts = profile.join(location);
            if artifacts.is_dir() {
                out.push(artifacts);
            }
        }
        for krate in child_dirs(&profile.join("build")) {
            for unit in child_dirs(&krate) {
                // `build/<crate-hash>/out` belongs to a build script. Rustc
                // unit artifacts have the extra `<crate>/<unit-hash>` level.
                if unit.file_name().is_some_and(|name| name == "out") {
                    continue;
                }
                for location in ["", "deps", "out", "out/deps"] {
                    let artifacts = unit.join(location);
                    if artifacts.is_dir() {
                        out.push(artifacts);
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn key(p: &Path) -> String {
    let s = p
        .to_string_lossy()
        .replace('/', std::path::MAIN_SEPARATOR_STR);
    if cfg!(windows) { s.to_lowercase() } else { s }
}

pub fn scan_libs(target: &Path, graph: &crate::depgraph::DepGraph) -> Libs {
    let known: std::collections::HashMap<String, &crate::proto::ClientPath> =
        graph.paths().map(|c| (key(&c.to_local()), c)).collect();
    let mut libs = Libs {
        dir: target.to_path_buf(),
        ..Libs::default()
    };
    for d in library_dirs(target) {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let ext = p.extension().and_then(|x| x.to_str());
            let lib = ext.is_some_and(|x| x == "rlib" || x == "rmeta");
            if !lib || !p.is_file() {
                continue;
            }
            // `cargo clippy --all-targets` leaves 0-byte `.rmeta` placeholders
            // for `--test` targets (CF-44); nothing depends on them.
            if ext == Some("rmeta") && p.metadata().is_ok_and(|m| m.len() == 0) {
                continue;
            }
            libs.total += 1;
            let abs = std::path::absolute(&p).unwrap_or(p);
            match known.get(&key(&abs)).and_then(|c| graph.state_of(c)) {
                None => libs.unrecorded += 1,
                Some(false) => libs.changed += 1,
                Some(true) => {}
            }
        }
    }
    libs
}

/// `build.target-dir` of one cargo config file, relative paths resolved
/// against the folder that holds `.cargo` (cargo's config-relative rule).
fn target_dir_in(file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(file).ok()?;
    let table: toml::Table = toml::from_str(&text).ok()?;
    let v = table
        .get("build")?
        .as_table()?
        .get("target-dir")?
        .as_str()?;
    let p = PathBuf::from(v);
    Some(if p.is_absolute() {
        p
    } else {
        file.parent()?.parent()?.join(p)
    })
}

/// The target directory cargo uses for `root` when run from `cwd`.
fn target_dir(root: &Path, cwd: &Path, cargo_home: Option<&Path>) -> PathBuf {
    for v in ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"] {
        if let Some(d) = std::env::var_os(v).filter(|d| !d.is_empty()) {
            let d = PathBuf::from(d);
            return if d.is_absolute() { d } else { cwd.join(d) };
        }
    }
    let mut dirs: Vec<PathBuf> = cwd.ancestors().map(|d| d.join(".cargo")).collect();
    dirs.extend(cargo_home.map(Path::to_path_buf));
    dirs.iter()
        .find_map(|d| {
            ["config.toml", "config"]
                .iter()
                .find_map(|f| target_dir_in(&d.join(f)))
        })
        .unwrap_or_else(|| root.join("target"))
}

pub fn gather(data_dir: &Path) -> anyhow::Result<Facts> {
    gather_for_project(data_dir, None)
}

pub fn gather_for_project(data_dir: &Path, repository: Option<&Path>) -> anyhow::Result<Facts> {
    let mut exe = std::env::current_exe()?;
    if exe.file_stem().is_some_and(|name| name == "crabfarm-ui") {
        // Compare the terminal CLI with its sibling, not the desktop executable.
        exe = exe.with_file_name(if cfg!(windows) {
            "crabfarm.exe"
        } else {
            "crabfarm"
        });
    }
    let cfg = config::Config::load(data_dir).unwrap_or_default();
    let node = match cargo_cmd::query_status(data_dir) {
        Some(Message::FarmStatus {
            local,
            peers,
            counters,
        }) => Some(NodeView {
            local,
            peers,
            counters,
        }),
        _ => None,
    };
    let autostart =
        if service::autostart_covers_data_dir(std::env::var_os("CRABFARM_HOME").as_deref()) {
            service::current_target()
                .ok()
                .and_then(|t| service::status(&service::RealHost::new(t.data_dir.clone()), &t).ok())
        } else {
            None
        };
    let mut env_wrappers = Vec::new();
    for var in ["RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"] {
        if let Ok(v) = std::env::var(var)
            && !v.is_empty()
            && !cargo_cmd::is_crabfarm(&v, Some(&exe))
        {
            env_wrappers.push((var.to_string(), v));
        }
    }
    let cwd = repository
        .map(Path::to_path_buf)
        .map_or_else(std::env::current_dir, Ok)?;
    let project = crate::enable::find_project_root(&cwd).map(|root| {
        let home = cargo_home();
        let config_wrapper = cargo_cmd::effective_wrapper(&[], &cwd, home.as_deref(), &|_| None)
            .and_then(|(w, src)| match src {
                WrapperSource::File(file) => Some((w, file)),
                _ => None,
            });
        let graph = crate::depgraph::DepGraph::load(&data_dir.join("depgraph.bin"));
        let target = target_dir(&root, &cwd, home.as_deref());
        let libs = target.is_dir().then(|| scan_libs(&target, &graph));
        Project {
            root,
            config_wrapper,
            libs,
        }
    });
    Ok(Facts {
        in_farm: farm::has_identity(data_dir),
        created_farm: farm::holds_ca_key(data_dir),
        node_running: daemon::node_running(data_dir),
        node,
        unresponsive: ipc::unresponsive_until(data_dir).is_some(),
        autostart,
        on_path: first_on_path("crabfarm"),
        routing: Some(crate::route::status(data_dir, &cwd)),
        env_wrappers,
        project,
        listen_port: cfg.listen.rsplit(':').next().and_then(|p| p.parse().ok()),
        log_path: Some(data_dir.join("logs").join("node.log")),
        exe,
    })
}
