//! Explicit Cargo submission. No subprocesses, daemon launch, or local retry.

mod coordinator;
mod result;
mod workspace;

use crate::{
    config::{self, Config},
    proto::*,
    transport,
};
use anyhow::{Context, Result, bail, ensure};
use crabfarm_compiler::remote_workspace::{self as ws, Snapshot};
use std::{path::Path, time::Duration};

use coordinator::{
    connect, connect_with_deadline, environment_matches, negotiate, select_coordinator,
};
use result::receive_build;
pub(crate) use workspace::approval;
use workspace::{cargo_profile, collect, deny_protected, workspace, workspace_check};

pub async fn run(peer: &str, build: bool, release: bool, bin: Option<String>) -> Result<i32> {
    submit(
        peer,
        Options {
            action: if build {
                CargoAction::Build
            } else {
                CargoAction::Check
            },
            release,
            bin,
            json: false,
            symbols: false,
            runtime: vec![],
            args: vec![],
        },
    )
    .await
}

pub struct Options {
    pub action: CargoAction,
    pub release: bool,
    pub bin: Option<String>,
    pub json: bool,
    pub symbols: bool,
    pub runtime: Vec<String>,
    pub args: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CargoProfile {
    Ephemeral,
    Retained,
    Workers,
}

impl CargoProfile {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ephemeral => "Cargo profile 3 (ephemeral)",
            Self::Retained => "Cargo profile 4 (retained)",
            Self::Workers => "Cargo profile 5 (retained with workers)",
        }
    }

    fn wire(self) -> u16 {
        match self {
            Self::Ephemeral => REMOTE_CARGO,
            Self::Retained => REMOTE_CARGO_RETAINED,
            Self::Workers => REMOTE_CARGO_WORKERS,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Approval {
    Approved(CargoProfile),
    NotApproved,
    #[default]
    Unavailable,
}

impl Approval {
    /// Check the default profile even before a workspace has been approved.
    pub fn profile(self) -> Option<CargoProfile> {
        match self {
            Self::Approved(profile) => Some(profile),
            Self::NotApproved => Some(CargoProfile::Ephemeral),
            Self::Unavailable => None,
        }
    }
}

pub const CARGO_TOOLCHAIN: (&str, &str) = (ws::RELEASE, ws::TARGET);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoordinatorCheck {
    Ready(CargoProfile),
    Unreachable,
    /// The coordinator answered but declined admission for this profile.
    NotReady(CargoProfile, String),
    EnvironmentMismatch,
    WorkspaceUnavailable,
    UnsupportedHost,
}

pub fn supported_host() -> bool {
    ws::supported_host()
}

/// Uses the existing admission handshake, then disconnects before uploading
/// anything. A successful check does not reserve the build slot for later.
pub fn check_coordinator(home: &Path, path: &Path, peer: NodeId) -> CoordinatorCheck {
    use CoordinatorCheck::*;
    if !supported_host() {
        return UnsupportedHost;
    }
    let Ok((approval, pin)) = workspace_check(home, path) else {
        return WorkspaceUnavailable;
    };
    let Some(profile) = approval.profile() else {
        return WorkspaceUnavailable;
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Unreachable;
    };
    runtime.block_on(async {
        let Ok(mut conn) = connect_with_deadline(home, &peer.to_hex()).await else {
            return Unreachable;
        };
        match negotiate(&mut conn, profile, false).await {
            Ok(environment) if environment_matches(pin.as_deref(), environment) => Ready(profile),
            Ok(_) => EnvironmentMismatch,
            Err(error) => NotReady(profile, error.to_string()),
        }
    })
}

/// Build only fixed sample files. Never publish or execute the returned binary.
pub fn test_machine(home: &Path, peer: NodeId) -> Result<(), String> {
    if !supported_host() {
        return Err("Requires Windows x64 MSVC.".into());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Could not start the Remote Build test.")?;
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(180), sample_build(home, peer))
            .await
            .map_err(|_| "Timed out after 3 minutes. Check coordinator capacity.")?
    })
}

async fn sample_build(home: &Path, peer: NodeId) -> Result<(), String> {
    let mut conn = connect_with_deadline(home, &peer.to_hex())
        .await
        .map_err(|_| "Could not connect. Check the peer’s connection and version.")?;
    negotiate(&mut conn, CargoProfile::Ephemeral, false)
        .await
        .map_err(|e| e.to_string())?;
    let request = CargoRequest {
        action: CargoAction::Build,
        bin: Some("sample".into()),
        dir: String::new(),
        project: String::new(),
        release: false,
        json: false,
        registry: false,
        symbol_root: None,
        runtime: vec![],
        args: vec![],
    };
    let expected = ws::outputs(&request).map_err(|_| "Invalid sample project.")?;
    for (path, source) in [
        (
            "Cargo.toml",
            "[package]\nname = 'sample'\nversion = '0.1.0'\nedition = '2021'\n",
        ),
        ("src/main.rs", "fn main() {}\n"),
    ] {
        conn.send(&Message::RemoteBuildFile {
            relative: path.into(),
            contents: source.as_bytes().to_vec(),
        })
        .await
        .map_err(|_| "Could not send the sample project.")?;
    }
    conn.send(&Message::RemoteCargo(request))
        .await
        .map_err(|_| "Could not start the sample build.")?;
    match receive_build(&mut conn, &expected, None).await {
        Ok(0) => Ok(()),
        Ok(code) => Err(format!(
            "Cargo exited with code {code}. Check the coordinator’s Rust and MSVC tools."
        )),
        Err(_) => {
            Err("Could not verify the returned executable. Check the coordinator and retry.".into())
        }
    }
}

pub async fn query(peer: &str, id: &str, cancel: bool) -> Result<i32> {
    ensure!(
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid build ID"
    );
    let id = u128::from_str_radix(id, 16)?;
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut conn = connect(&config::data_dir()?, peer).await?;
        conn.send(&Message::RemoteQuery { id, cancel }).await?;
        match conn.recv_max(4096).await? {
            Some(Message::RemoteState { state }) => {
                println!("{id:032x} {state:?}");
                Ok(0)
            }
            _ => bail!("unknown or expired build ID"),
        }
    })
    .await
    .context("build query timed out")?
}

pub async fn submit(peer: &str, options: Options) -> Result<i32> {
    submit_from(&config::data_dir()?, peer, options).await
}

pub(crate) async fn submit_from(home: &Path, peer: &str, options: Options) -> Result<i32> {
    let Options {
        action,
        release,
        bin,
        json,
        symbols,
        runtime,
        args,
    } = options;
    ws::verification_args(action, &args, release)?;
    let build = action == CargoAction::Build;
    ensure!(
        ws::supported_host(),
        "Remote Build profile 1 requires Windows x64 MSVC"
    );
    let cfg = Config::load(home)?;
    let cwd = std::env::current_dir()?.canonicalize()?;
    let (root, policy) = workspace(&cfg, &cwd)?;
    let profile = cargo_profile(&cfg, policy)?;
    deny_protected(&cfg, &root)?;
    let dir = cwd
        .strip_prefix(&root)?
        .to_str()
        .context("invalid cwd")?
        .replace('\\', "/");
    ensure!(
        bin.as_deref().is_none_or(ws::bin_name),
        "invalid binary name"
    );
    let worktree = BlobHash::of(root.as_os_str().as_encoded_bytes());
    let (mut conn, environment) = if peer == "auto" {
        select_coordinator(home, policy, profile, worktree).await?
    } else {
        let mut conn = connect_with_deadline(home, peer).await?;
        let environment = negotiate(&mut conn, profile, true).await?;
        (conn, environment)
    };
    ensure!(
        environment_matches(policy.environment.as_deref(), environment),
        "coordinator fingerprint does not match the approved environment"
    );
    eprintln!(
        "Remote Build: verified profile {} ({})",
        profile.wire(),
        environment.to_hex()
    );
    let project = if policy.external_files.is_empty() {
        String::new()
    } else {
        root.file_name()
            .and_then(|v| v.to_str())
            .context("invalid project directory")?
            .to_owned()
    };
    let snapshot = collect(&cfg, &root, policy, &project)?;
    let default_bin = snapshot.validate_project(&project, &dir, policy.registry)?;
    let bin = if build {
        Some(
            bin.or(default_bin)
                .context("select the binary with --bin")?,
        )
    } else {
        bin
    };
    ensure!(
        bin.as_deref().is_none_or(ws::bin_name),
        "invalid binary name"
    );
    let source = if project.is_empty() {
        root.as_path()
    } else {
        root.parent().unwrap()
    };
    let symbol_root = if symbols {
        Some(
            source
                .to_str()
                .context("invalid symbol source path")?
                .trim_start_matches(r"\\?\")
                .to_owned(),
        )
    } else {
        None
    };
    let request = CargoRequest {
        dir,
        project,
        action,
        release,
        bin,
        json,
        registry: policy.registry,
        symbol_root,
        runtime,
        args,
    };
    let expected = ws::outputs(&request)?;
    let paths: Vec<_> = snapshot
        .files
        .keys()
        .filter_map(|path| {
            if request.project.is_empty() {
                Some(path.clone())
            } else {
                path.strip_prefix(&format!("{}/", request.project))
                    .map(str::to_owned)
            }
        })
        .collect();
    let exchange = async {
        if policy.retain {
            upload_missing(&mut conn, worktree, snapshot).await?;
        } else {
            for (relative, contents) in snapshot.files {
                conn.send(&Message::RemoteBuildFile { relative, contents })
                    .await?;
            }
        }
        conn.send(&Message::RemoteCargo(request)).await?;
        eprintln!("Remote Build: waiting to start");
        receive_build(&mut conn, &expected, Some((&root, &paths, release))).await
    };
    tokio::time::timeout(Duration::from_secs(65 * 60), exchange)
        .await
        .context("remote build connection deadline elapsed")?
}

async fn upload_missing(
    conn: &mut transport::FramedConn<transport::ClientStream>,
    worktree: BlobHash,
    snapshot: Snapshot,
) -> Result<()> {
    let mut blobs = std::collections::HashMap::new();
    let mut files = Vec::with_capacity(snapshot.files.len());
    for (path, bytes) in snapshot.files {
        let hash = BlobHash::of(&bytes);
        files.push((path, hash, bytes.len() as u32));
        blobs.insert(hash, bytes);
    }
    conn.send(&Message::RemoteBuildManifest { worktree, files })
        .await?;
    let hashes = match conn.recv_max(64 << 10).await? {
        Some(Message::RemoteBuildMissing { hashes }) => hashes,
        Some(Message::Error { message }) => bail!("coordinator: {}", log_safe(&message)),
        _ => bail!("coordinator did not request missing contents"),
    };
    let count = hashes.len();
    ensure!(count <= blobs.len(), "invalid missing-content request");
    let mut bytes = 0;
    for hash in hashes {
        let contents = blobs
            .remove(&hash)
            .context("unexpected or duplicate content request")?;
        bytes += contents.len();
        conn.send(&Message::RemoteBuildBlob { hash, contents })
            .await?;
    }
    eprintln!("Remote Build: sent {count} source blobs ({bytes} bytes)");
    Ok(())
}
