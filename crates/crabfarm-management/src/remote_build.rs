//! Explicit Cargo submission. No subprocesses, daemon launch, or local retry.
use crate::{
    config::{self, Config, RemoteWorkspace},
    discovery, farm,
    proto::*,
    transport,
};
use anyhow::{Context, Result, bail, ensure};
use crabfarm_compiler::{
    artifacts::DiagnosticBudget,
    remote_workspace::{self as ws, Snapshot},
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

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
    } = options;
    let build = action == CargoAction::Build;
    ensure!(
        ws::supported_host(),
        "Remote Build profile 1 requires Windows x64 MSVC"
    );
    let cfg = Config::load(home)?;
    let cwd = std::env::current_dir()?.canonicalize()?;
    let (root, policy) = workspace(&cfg, &cwd)?;
    let profile = if policy.retain {
        ensure!(
            cfg.retain_blobs && cfg.cache_worktrees,
            "retained Remote Build requires retain_blobs and cache_worktrees"
        );
        REMOTE_CARGO_RETAINED
    } else {
        REMOTE_CARGO
    };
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
    let mut conn = tokio::time::timeout(Duration::from_secs(30), connect(home, peer))
        .await
        .context("coordinator connection timed out")??;
    conn.send(&Message::RemoteBuildProbe { profile }).await?;
    eprintln!("Remote Build: waiting for coordinator admission (120s deadline)");
    let ready = tokio::time::timeout(Duration::from_secs(120), conn.recv_max(4096))
        .await
        .context("coordinator did not admit build before deadline")?
        .context("peer closed or rejected Remote Build negotiation; update the coordinator")?;
    match ready {
        Some(Message::RemoteBuildReady {
            profile: accepted,
            environment,
        }) if profile == accepted => {
            ensure!(
                policy
                    .environment
                    .as_ref()
                    .is_none_or(|pin| *pin == environment.to_hex()),
                "coordinator installation fingerprint differs from the approved environment"
            );
            eprintln!(
                "Remote Build: verified profile {profile} ({})",
                environment.to_hex()
            );
        }
        Some(Message::Error { message }) => bail!("coordinator refused: {}", log_safe(&message)),
        _ => bail!("peer does not support Remote Build profile {profile}; update the coordinator"),
    }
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
            let worktree = BlobHash::of(root.as_os_str().as_encoded_bytes());
            upload_missing(&mut conn, worktree, snapshot).await?;
        } else {
            for (relative, contents) in snapshot.files {
                conn.send(&Message::RemoteBuildFile { relative, contents })
                    .await?;
            }
        }
        conn.send(&Message::RemoteCargo(request)).await?;
        eprintln!("Remote Build: waiting for execution");
        let mut artifacts = Vec::new();
        let mut started = false;
        let mut budget = DiagnosticBudget::default();
        loop {
            match conn
                .recv()
                .await?
                .context("coordinator disconnected; no local retry")?
            {
                Message::RemoteStarted { id } if !started => {
                    started = true;
                    eprintln!("Remote Build: running on coordinator");
                    eprintln!("Remote Build ID: {id:032x}");
                }
                Message::Stderr { line } => {
                    budget.admit(line.len())?;
                    eprintln!("{}", diagnostic(&root, &paths, &line));
                }
                Message::Stdout { line } => {
                    budget.admit(line.len())?;
                    println!("{line}");
                }
                Message::RemoteOutput {
                    name,
                    hash,
                    contents,
                } => {
                    ensure!(
                        started
                            && expected.get(artifacts.len()) == Some(&name)
                            && !contents.is_empty()
                            && contents.len() <= REMOTE_BUILD_MAX_BINARY
                            && BlobHash::of(&contents) == hash,
                        "invalid binary delivery"
                    );
                    artifacts.push((name, contents));
                }
                Message::Exit { code } => {
                    ensure!(started, "missing build ID");
                    if code == 0 && build {
                        ensure!(
                            artifacts.len() == expected.len(),
                            "incomplete output delivery"
                        );
                        publish(&root, release, artifacts)?;
                    }
                    return Ok(code);
                }
                Message::Error { message } => bail!("coordinator: {}", log_safe(&message)),
                _ => bail!("unexpected remote build frame"),
            }
        }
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

async fn connect(
    home: &Path,
    peer: &str,
) -> Result<transport::FramedConn<transport::ClientStream>> {
    let id = farm::load(home)?.context("join the coordinator's farm first")?;
    let book = discovery::PeerBook::load(home)?;
    let mut matches = book
        .peers
        .iter()
        .filter(|p| p.node_name == peer || p.node_id.to_hex() == peer);
    let selected = matches
        .next()
        .context("unknown coordinator; check crabfarm status and peer name")?;
    ensure!(
        matches.next().is_none(),
        "ambiguous coordinator name; use its full node ID"
    );
    ensure!(
        selected.node_id != id.node_id,
        "cannot select this machine as coordinator"
    );
    let mut tls = transport::TlsContext::new(&id)?;
    tls.host_triple = ws::TARGET.into();
    for addr in selected.addrs.iter().take(16) {
        if !discovery::gossip_addr_ok(addr, true) {
            continue;
        }
        if let Ok((
            cert_id,
            Message::Hello {
                proto, host_triple, ..
            },
            conn,
        )) = transport::connect(&tls, &id, addr).await
        {
            ensure!(
                cert_id == selected.node_id,
                "coordinator certificate identity mismatch"
            );
            let cert = conn
                .stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|v| v.first())
                .context("missing coordinator certificate")?;
            ensure!(
                peer == cert_id.to_hex() || peer == farm::node_name_from_cert(cert)?,
                "coordinator certificate name mismatch"
            );
            ensure!(
                proto == PROTO_VERSION && host_triple == ws::TARGET,
                "incompatible coordinator; update the node and install Windows x64 MSVC toolchain"
            );
            return Ok(conn);
        }
    }
    bail!("coordinator unavailable; check that its node is online and directly reachable")
}

fn workspace<'a>(cfg: &'a Config, cwd: &Path) -> Result<(PathBuf, &'a RemoteWorkspace)> {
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
    found.context(
        "workspace not approved; configure [[remote_workspaces]] with root and explicit files",
    )
}

fn deny_protected(cfg: &Config, path: &Path) -> Result<()> {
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

fn collect(cfg: &Config, root: &Path, policy: &RemoteWorkspace, project: &str) -> Result<Snapshot> {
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

// Cargo --message-format=short uses workspace-relative source locations (including member prefix).
fn diagnostic(root: &Path, paths: &[String], line: &str) -> String {
    let Some((location, rest)) = line.split_once(':') else {
        return line.into();
    };
    let normalized = location.replace('\\', "/");
    if paths.binary_search(&normalized).is_ok() {
        return format!("{}:{rest}", root.join(location).display());
    }
    line.into()
}

fn publish(root: &Path, release: bool, artifacts: Vec<(String, Vec<u8>)>) -> Result<()> {
    let mut dir = root.to_owned();
    for part in ["target", if release { "release" } else { "debug" }] {
        dir.push(part);
        match std::fs::create_dir(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            result => result?,
        }
        ensure!(ws::plain(&dir)?.is_dir(), "invalid output directory");
    }
    let stage = dir.join(format!("crabfarm-{:032x}", rand::random::<u128>()));
    crate::secfile::create_private_dir(&stage)?;
    let result = (|| {
        for (name, bytes) in &artifacts {
            let mut f = crate::secfile::create_new_private(&stage.join(name))?;
            f.write_all(bytes)?;
            f.sync_all()?;
            drop(f);
            ensure!(
                ws::bounded_read(&stage, name, ws::FileKind::BuiltExecutable)? == *bytes,
                "output verification failed"
            );
        }
        for (name, _) in artifacts {
            let dest = dir.join(&name);
            std::fs::rename(stage.join(name), &dest)?;
            eprintln!("Remote Build: {}", dest.display());
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(stage);
    result
}
