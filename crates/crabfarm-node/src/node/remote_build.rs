//! One explicit Cargo build per admitted coordinator session.
use super::{Node, retained};
use crate::{link::Link, proto::*, remote_coordinator::run_cargo};
use anyhow::{Context, Result, bail, ensure};
use crabfarm_compiler::{
    msvc_linking,
    remote_workspace::{self as ws, Snapshot},
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use tokio::time::{Instant, timeout_at};
use tokio_util::sync::CancellationToken;

pub(super) struct Record {
    owner: NodeId,
    id: u128,
    cancel: CancellationToken,
    state: BuildState,
    workers: bool,
}

impl Node {
    pub(crate) fn coordinator_client(&self, id: u128) -> Option<NodeId> {
        super::lock(&self.build_history)
            .iter()
            .find(|r| {
                r.id == id
                    && r.workers
                    && r.state == BuildState::Running
                    && !r.cancel.is_cancelled()
            })
            .map(|r| r.owner)
    }

    pub(super) fn build_query(&self, owner: NodeId, id: u128, cancel: bool) -> Message {
        let history = super::lock(&self.build_history);
        let Some(record) = history.iter().find(|r| r.id == id && r.owner == owner) else {
            return Message::Error {
                message: "unknown build ID".into(),
            };
        };
        if cancel && record.state == BuildState::Running {
            record.cancel.cancel();
        }
        Message::RemoteState {
            state: record.state,
        }
    }

    pub(super) async fn serve_remote_build(
        &self,
        mut link: Link,
        profile: u16,
        compatible: bool,
        client: NodeId,
    ) {
        let result = self
            .remote_session(&mut link, profile, compatible, client)
            .await;
        if matches!(
            profile,
            REMOTE_BUILD_RETAINED | REMOTE_CARGO_RETAINED | REMOTE_CARGO_WORKERS
        ) {
            self.cache_maintenance.notify_one();
        }
        if let Err(error) = result {
            let _ = link
                .send_flushed(
                    Message::Error {
                        message: error.to_string(),
                    },
                    Duration::from_secs(3),
                )
                .await;
        }
        link.close().await;
    }

    async fn remote_session(
        &self,
        link: &mut Link,
        profile: u16,
        compatible: bool,
        client: NodeId,
    ) -> Result<()> {
        let workers = profile == REMOTE_CARGO_WORKERS;
        let warm = workers || matches!(profile, REMOTE_BUILD_RETAINED | REMOTE_CARGO_RETAINED);
        let modern = workers || matches!(profile, REMOTE_CARGO | REMOTE_CARGO_RETAINED);
        ensure!(
            compatible
                && (profile == REMOTE_BUILD_PROFILE || warm || modern)
                && ws::supported_host(),
            "incompatible platform/protocol; update the Windows x64 MSVC coordinator"
        );
        let _permit = self.admit_remote_build(link).await?;
        let wrapper = if workers {
            let path = std::env::current_exe()?.with_file_name("crabfarm.exe");
            ensure!(path.is_file(), "install crabfarm.exe beside the node");
            Some(path)
        } else {
            None
        };
        ensure!(
            !warm || self.retained_limit() > 0,
            "retained builds require hosting, retain_blobs, cache_worktrees and a positive cache_max_gb on the coordinator"
        );
        let limit = Duration::from_secs(60 * self.cfg.job_timeout_min.clamp(1, 60));
        let deadline = Instant::now() + limit;
        let installed = self
            .toolchains
            .list()
            .into_iter()
            .find(|i| {
                i.id.host == ws::TARGET
                    && i.id.release == ws::RELEASE
                    && i.targets.iter().any(|t| t == ws::TARGET)
            })
            .context("install Rust 1.100.0 for x86_64-pc-windows-msvc on the coordinator")?;
        let verified = self
            .tasks
            .blocking(move || Environment::verify(installed.rustc));
        let env = timeout_at(deadline, verified).await.context("environment verification timed out")??.context("coordinator requires direct Cargo, bundled rust-lld, MSVC libraries and Windows SDK")?;
        ensure!(!self.shutdown.is_cancelled(), "coordinator stopping");
        link.set_idle(None);
        link.send(Message::RemoteBuildReady {
            profile,
            environment: env.profile.fingerprint,
        })
        .await?;
        let home = self.data_dir.canonicalize()?;
        let mut first = self.frame(link, deadline).await?;
        if let Message::RemoteAffinity { worktree, registry } = first {
            ensure!(
                !registry || self.settings().remote_build,
                "coordinator hosting disabled during setup"
            );
            let path = retained::workspace(&home, client, worktree, env.profile.fingerprint);
            link.send(Message::RemoteAffinityReply {
                warm: warm && path.join("output").is_dir(),
            })
            .await?;
            first = self.frame(link, deadline).await?;
        }
        let mut snapshot = Snapshot::default();
        let mut received = std::collections::HashMap::new();
        let job;
        let _lease;
        let _cleanup;
        let run = if warm {
            let Message::RemoteBuildManifest { worktree, files } = first else {
                bail!("expected workspace manifest")
            };
            let sizes = retained::sizes(&files)?;
            job = retained::workspace(&home, client, worktree, env.profile.fingerprint);
            _lease = tokio::select! {
                _ = self.shutdown.cancelled() => bail!("coordinator stopping"),
                _ = link.recv() => bail!("client disconnected or sent data before missing-content request"),
                guard = tokio::time::timeout(Duration::from_secs(30), self.workspace_leases.get(&job).lock_owned()) => guard.context("workspace busy; retry later")?,
            };
            let job_path = job.clone();
            let (known, sizes) = self
                .tasks
                .blocking(move || retained::cached(&job_path, &sizes).map(|known| (known, sizes)))
                .await??;
            let hashes: Vec<_> = sizes
                .keys()
                .filter(|hash| !known.contains_key(hash))
                .copied()
                .collect();
            link.send(Message::RemoteBuildMissing {
                hashes: hashes.clone(),
            })
            .await?;
            for expected in hashes {
                let Message::RemoteBuildBlob { hash, contents } =
                    self.frame(link, deadline).await?
                else {
                    bail!("expected requested blob")
                };
                ensure!(
                    hash == expected
                        && contents.len() == sizes[&hash] as usize
                        && BlobHash::of(&contents) == hash,
                    "invalid source blob"
                );
                received.insert(hash, contents);
            }
            for (path, hash, _) in files {
                snapshot.insert(
                    path,
                    known
                        .get(&hash)
                        .or_else(|| received.get(&hash))
                        .context("missing content")?
                        .clone(),
                )?;
            }
            self.frame(link, deadline).await?
        } else {
            let jobs = home.join("jobs");
            std::fs::create_dir_all(&jobs)?;
            job = jobs.join(format!("rb-{:032x}", rand::random::<u128>()));
            crate::secfile::create_private_dir(&job)?;
            _cleanup = JobDir(&job, &self.cleanup);
            loop {
                match first {
                    Message::RemoteBuildFile { relative, contents } => {
                        snapshot.insert(relative, contents)?
                    }
                    run => break run,
                }
                first = self.frame(link, deadline).await?;
            }
        };
        let request = match run {
            Message::RemoteCargo(req) if modern => req,
            Message::RemoteBuildRun {
                dir,
                build,
                release,
                bin,
            } if !modern => CargoRequest {
                dir,
                project: String::new(),
                action: if build {
                    CargoAction::Build
                } else {
                    CargoAction::Check
                },
                release,
                bin,
                json: false,
                registry: false,
                symbol_root: None,
                runtime: vec![],
                args: vec![],
            },
            _ => bail!("expected Remote Build run request"),
        };
        ensure!(
            self.settings().remote_build,
            "coordinator hosting disabled during upload"
        );
        snapshot.validate_project(&request.project, &request.dir, request.registry)?;
        let outputs = ws::outputs(&request)?;
        let nextest = if request.action == CargoAction::Nextest {
            let path = std::env::current_exe()?.with_file_name("cargo-nextest.exe");
            ensure!(
                path.is_file(),
                "install cargo-nextest.exe beside the coordinator executable; Remote Build never substitutes cargo test"
            );
            Some(path)
        } else {
            None
        };
        let root = job.join("workspace");
        for parent in job.ancestors() {
            ensure!(
                !parent.join(".cargo/config").exists()
                    && !parent.join(".cargo/config.toml").exists()
                    && !parent.join("Cargo.toml").exists(),
                "coordinator data home is inside a Cargo workspace/configuration; move it"
            );
        }
        if warm {
            ensure!(
                self.retained_limit() > 0,
                "coordinator retention disabled during upload"
            );
            let path = job.clone();
            self.tasks
                .blocking(move || retained::apply(&path, snapshot, received))
                .await??;
        } else {
            for (rel, bytes) in snapshot.files {
                let dest = root.join(rel);
                std::fs::create_dir_all(dest.parent().context("workspace destination")?)?;
                crate::secfile::create_new_private(&dest)?.write_all(&bytes)?;
            }
        }
        let mut cmd = env.command(&job, warm)?;
        if modern {
            ws::configure_native(&mut cmd, &env.rustc, &env.system)?;
        }
        if warm && !request.json && nextest.is_none() {
            cmd.arg("--verbose");
        }
        let project = root.join(&request.project);
        // Project and cwd are validated slash-separated protocol paths.
        let cwd = [&request.project, &request.dir]
            .into_iter()
            .flat_map(|p| p.split('/'))
            .filter(|p| !p.is_empty())
            .fold(root.clone(), |base, p| base.join(p));
        if request.action == CargoAction::Clippy {
            ensure!(
                env.rustc.with_file_name("cargo-clippy.exe").is_file()
                    && env.rustc.with_file_name("clippy-driver.exe").is_file(),
                "install Clippy on the coordinator"
            );
        }
        if let Some(nextest) = nextest {
            // Execute the exact operator-installed binary, not a Cargo plugin
            // found in the workspace, private Cargo home or ambient PATH.
            let mut direct = Command::new(nextest);
            direct
                .env_clear()
                .envs(cmd.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))));
            direct.env("CARGO", cmd.get_program());
            cmd = direct;
        }
        cmd.current_dir(cargo_path(&cwd)?)
            .args(ws::cargo_args(&request)?);
        if let Some(local) = &request.symbol_root {
            let remote = root.to_str().context("invalid debug source path")?;
            let ordinary = remote.trim_start_matches(r"\\?\");
            cmd.env("CARGO_ENCODED_RUSTFLAGS",format!("-Cdebuginfo=2\x1f--remap-path-prefix={remote}={local}\x1f--remap-path-prefix={ordinary}={local}"));
        }
        let id: u128 = rand::random();
        if let Some(wrapper) = wrapper {
            cmd.env("RUSTC_WRAPPER", wrapper)
                .env("CARGO_INCREMENTAL", "0")
                .env("CRABFARM_HOME", &self.data_dir)
                .env("CRABFARM_COORDINATOR_BUILD", id.to_string());
        }
        let token = self.shutdown.child_token();
        if modern {
            let mut history = super::lock(&self.build_history);
            if history.len() >= 256 {
                let pos = history
                    .iter()
                    .position(|r| r.state != BuildState::Running)
                    .context("build history full")?;
                history.remove(pos);
            }
            history.push_back(Record {
                owner: client,
                id,
                cancel: token.clone(),
                state: BuildState::Running,
                workers,
            });
        }
        let result = async {
            if modern {
                timeout_at(deadline, link.send(Message::RemoteStarted { id })).await??;
            }
            self.stream_cargo(
                link,
                cmd,
                deadline,
                (!request.json).then_some(project.as_path()),
                &token,
            )
            .await
        }
        .await;
        if modern
            && let Some(record) = super::lock(&self.build_history)
                .iter_mut()
                .find(|r| r.id == id)
        {
            record.state = match result {
                Ok(code) => BuildState::Finished(code),
                Err(_) if token.is_cancelled() => BuildState::Cancelled,
                Err(_) => BuildState::Interrupted,
            };
        }
        let code = result?;
        if code == 0 {
            for name in outputs {
                let rel = format!(
                    "output/{}/{name}",
                    if request.release { "release" } else { "debug" }
                );
                // Cargo hard-links the public executable to its copy in deps/.
                let bytes = ws::bounded_read(&job, &rel, ws::FileKind::BuiltExecutable)
                    .context("requested executable unavailable, aliased or oversized")?;
                let hash = BlobHash::of(&bytes);
                let message = if modern {
                    Message::RemoteOutput {
                        name,
                        hash,
                        contents: bytes,
                    }
                } else {
                    Message::RemoteBuildBinary {
                        hash,
                        contents: bytes,
                    }
                };
                timeout_at(deadline, link.send(message)).await??;
            }
        }
        timeout_at(
            deadline,
            link.send_flushed(Message::Exit { code }, Duration::from_secs(10)),
        )
        .await??;
        Ok(())
    }

    async fn frame(&self, link: &mut Link, deadline: Instant) -> Result<Message> {
        tokio::select! {
            _ = self.shutdown.cancelled() => bail!("coordinator stopping"),
            frame = timeout_at(deadline,link.recv()) => frame.context("workspace upload timed out")?.context("client disconnected"),
        }
    }

    async fn stream_cargo(
        &self,
        link: &mut Link,
        cmd: Command,
        deadline: Instant,
        root: Option<&Path>,
        cancel: &CancellationToken,
    ) -> Result<i32> {
        let token = cancel.child_token();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let duration = deadline
            .checked_duration_since(Instant::now())
            .context("build deadline elapsed before launch")?;
        let runner = run_cargo(cmd, &token, duration, tx);
        let sender = link.tx.clone();
        let forward = async {
            while let Some((stderr, line)) = rx.recv().await {
                // Cargo can use either a verbatim or ordinary absolute workspace path.
                let line = if let Some(root) = root {
                    let root = root.to_string_lossy();
                    line.replace(&format!("{}\\", root), "")
                        .replace(&format!("{}\\", root.trim_start_matches(r"\\?\")), "")
                } else {
                    line
                };
                sender
                    .send(if stderr {
                        Message::Stderr { line }
                    } else {
                        Message::Stdout { line }
                    })
                    .await
                    .context("client disconnected")?;
            }
            Ok::<_, anyhow::Error>(())
        };
        // Keep draining diagnostics through normal process exit, including queued final lines.
        let monitor = async {
            let result = tokio::select! {
              biased;
              _ = link.recv() => Err(anyhow::anyhow!("client disconnected or cancelled build")),
              _ = cancel.cancelled() => Err(anyhow::anyhow!("remote build cancelled")),
              _ = tokio::time::sleep_until(deadline) => Err(anyhow::anyhow!("coordinator build deadline elapsed")),
              result = forward => result,
            };
            if result.is_err() {
                token.cancel();
            }
            result
        };
        let (sent, code) = tokio::join!(biased; monitor, runner);
        sent?;
        code
    }
}

struct Environment {
    rustc: PathBuf,
    cargo: PathBuf,
    profile: msvc_linking::Profile,
    system: PathBuf,
}

impl Environment {
    fn verify(rustc: PathBuf) -> Result<Self> {
        let cargo = rustc.with_file_name("cargo.exe");
        ensure!(
            cargo.is_file() && cargo.is_absolute(),
            "missing direct Cargo"
        );
        let profile = msvc_linking::discover(&rustc)?;
        let system =
            PathBuf::from(std::env::var_os("SystemRoot").context("Windows SystemRoot required")?);
        ensure!(
            system.is_absolute() && system.join("System32").is_dir(),
            "invalid Windows environment"
        );
        Ok(Self {
            rustc,
            cargo,
            profile,
            system,
        })
    }
    fn command(&self, job: &Path, warm: bool) -> Result<Command> {
        let tmp = job.join("tmp");
        std::fs::create_dir_all(&tmp)?;
        let tmp = cargo_path(&tmp)?;
        let mut cmd = Command::new(&self.cargo);
        cmd.env_clear()
            .env("SystemRoot", &self.system)
            .env("TEMP", &tmp)
            .env("TMP", &tmp)
            .env(
                "PATH",
                std::env::join_paths([
                    self.rustc.parent().context("toolchain bin")?,
                    &self.system.join("System32"),
                ])?,
            )
            .env("RUSTC", &self.rustc)
            .env("CARGO_HOME", cargo_path(&job.join("cargo-home"))?)
            .env("CARGO_TARGET_DIR", cargo_path(&job.join("output"))?)
            .env("CARGO_INCREMENTAL", if warm { "1" } else { "0" })
            .env(
                "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER",
                &self.profile.linker,
            );
        self.profile.configure(&mut cmd)?;
        Ok(cmd)
    }
}

// Keep verbatim paths for internal filesystem operations, but MSVC's command
// line handling cannot reliably open verbatim source or include paths. Only
// convert ordinary drive paths whose interpretation does not depend on that
// prefix. The input is rooted in the coordinator's canonical data directory.
#[cfg(windows)]
fn cargo_path(path: &Path) -> Result<PathBuf> {
    let text = path.to_str().context("non-Unicode Cargo path")?;
    let text = text.strip_prefix(r"\\?\").unwrap_or(text);
    let bytes = text.as_bytes();
    ensure!(
        bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && &bytes[1..3] == b":\\"
            && (bytes.len() == 3
                || text[3..]
                    .split('\\')
                    .all(crabfarm_compiler::paths::valid_component)),
        "Remote Build requires ordinary drive paths for Cargo and MSVC"
    );
    ensure!(
        text.encode_utf16().count() < 260,
        "Cargo path exceeds the Windows native tool limit; use a shorter coordinator data directory"
    );
    Ok(PathBuf::from(text))
}

#[cfg(not(windows))]
fn cargo_path(path: &Path) -> Result<PathBuf> {
    Ok(path.to_owned())
}

#[cfg(all(test, windows))]
mod tests;

struct JobDir<'a>(&'a Path, &'a crate::cleanup::Cleanup);
impl Drop for JobDir<'_> {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(self.0).is_err() {
            self.1.request(self.0.to_owned());
        }
    }
}
