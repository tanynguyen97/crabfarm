//! Workspace approval and bounded collection of explicitly approved inputs.

use super::{Approval, CargoProfile};
use crate::config::{Config, RemoteWorkspace};
use crate::proto::{ClientPath, REMOTE_BUILD_MAX_FILES};
use anyhow::{Context, Result, ensure};
use crabfarm_compiler::remote_workspace::{self as ws, Snapshot};
use std::path::{Path, PathBuf};

pub(crate) fn approval(home: &Path, path: &Path) -> Approval {
    workspace_check(home, path).map_or(Approval::Unavailable, |(approval, _)| approval)
}

pub(super) fn workspace_check(home: &Path, path: &Path) -> Result<(Approval, Option<String>)> {
    let cfg = Config::load(home)?;
    let cwd = path.canonicalize()?;
    let Some((root, policy)) = workspace_policy(&cfg, &cwd)? else {
        return Ok((Approval::NotApproved, None));
    };
    deny_protected(&cfg, &root)?;
    Ok((
        Approval::Approved(cargo_profile(&cfg, policy)?),
        policy.environment.clone(),
    ))
}

pub(super) fn cargo_profile(cfg: &Config, policy: &RemoteWorkspace) -> Result<CargoProfile> {
    if policy.retain {
        ensure!(
            cfg.retain_blobs && cfg.cache_worktrees,
            "retained Remote Build requires retain_blobs and cache_worktrees"
        );
        Ok(if policy.workers {
            CargoProfile::Workers
        } else {
            CargoProfile::Retained
        })
    } else {
        ensure!(!policy.workers, "workers require a retained workspace");
        Ok(CargoProfile::Ephemeral)
    }
}

pub(super) fn workspace<'a>(cfg: &'a Config, cwd: &Path) -> Result<(PathBuf, &'a RemoteWorkspace)> {
    workspace_policy(cfg, cwd)?.context(
        "workspace not approved; configure [[remote_workspaces]] with root and explicit files",
    )
}

fn workspace_policy<'a>(
    cfg: &'a Config,
    cwd: &Path,
) -> Result<Option<(PathBuf, &'a RemoteWorkspace)>> {
    let mut found = None;
    for policy in &cfg.remote_workspaces {
        ensure!(
            policy.root.is_absolute(),
            "remote workspace approval requires absolute root"
        );
        if let Ok(root) = policy.root.canonicalize()
            && cwd.starts_with(&root)
        {
            ensure!(found.is_none(), "overlapping remote workspace approvals");
            ensure!(
                root.parent().is_some(),
                "filesystem root may not be approved"
            );
            found = Some((root, policy));
        }
    }
    Ok(found)
}

pub(super) fn deny_protected(cfg: &Config, path: &Path) -> Result<()> {
    let p = ClientPath::from_local(path, path).context("unsupported workspace path")?;
    for value in cfg.local_only.iter().chain(&cfg.sensitive) {
        let prefix = ClientPath::parse(p.style, value).context("invalid protected path policy")?;
        let physical = Path::new(value)
            .canonicalize()
            .ok()
            .and_then(|canonical| ClientPath::from_local(&canonical, &canonical));
        ensure!(
            !p.starts_with(&prefix) && !physical.is_some_and(|alias| p.starts_with(&alias)),
            "local_only/sensitive path: remote build denied"
        );
    }
    Ok(())
}

pub(super) fn collect(
    cfg: &Config,
    root: &Path,
    policy: &RemoteWorkspace,
    project: &str,
) -> Result<Snapshot> {
    ensure!(
        policy.files.len() + policy.external_files.len() <= REMOTE_BUILD_MAX_FILES,
        "too many approved files"
    );
    let mut snapshot = Snapshot::default();
    for path in &policy.files {
        ensure!(ws::relative(path), "invalid approved path");
        deny_protected(cfg, &root.join(path))?;
        snapshot.insert(
            if project.is_empty() {
                path.clone()
            } else {
                format!("{project}/{path}")
            },
            ws::bounded_read(root, path, ws::FileKind::ApprovedInput)?,
        )?;
    }
    for path in &policy.external_files {
        ensure!(
            ws::relative(path)
                && path
                    .split_once('/')
                    .is_some_and(|(s, _)| !s.eq_ignore_ascii_case(project)),
            "expected sibling file"
        );
        let parent = root.parent().context("missing project parent")?;
        deny_protected(cfg, &parent.join(path))?;
        snapshot.insert(
            path.clone(),
            ws::bounded_read(parent, path, ws::FileKind::ApprovedInput)?,
        )?;
    }
    Ok(snapshot)
}
