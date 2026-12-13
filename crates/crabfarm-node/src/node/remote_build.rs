//! One explicit Cargo build per admitted coordinator session. No wrapper or cache paths.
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

impl Node {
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
        if profile == REMOTE_BUILD_RETAINED {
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
        let warm = profile == REMOTE_BUILD_RETAINED;
        ensure!(
            compatible && (profile == REMOTE_BUILD_PROFILE || warm) && ws::supported_host(),
            "incompatible platform/protocol; update the Windows x64 MSVC coordinator"
        );
        let _permit = self.admit_remote_build(link).await?;
        ensure!(
            !warm || self.retained_limit() > 0,
            "retained builds require remote_build_retain, retain_blobs, cache_worktrees and a positive cache_max_gb on the coordinator"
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
        let mut snapshot = Snapshot::default();
        let mut received = std::collections::HashMap::new();
        let job;
        let _lease;
        let _cleanup;
        let run = if warm {
            let Message::RemoteBuildManifest { worktree, files } =
                self.frame(link, deadline).await?
            else {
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
                match self.frame(link, deadline).await? {
                    Message::RemoteBuildFile { relative, contents } => {
                        snapshot.insert(relative, contents)?
                    }
                    run => break run,
                }
            }
        };
        let Message::RemoteBuildRun {
            dir,
            build,
            release,
            bin,
        } = run
        else {
            bail!("expected Remote Build run request")
        };
        snapshot.validate(&dir)?;
        ensure!(
            (!build || bin.is_some()) && bin.as_deref().is_none_or(ws::bin_name),
            "invalid requested binary"
        );
        let root = job.join("workspace");
        for parent in job.ancestors() {
            ensure!(
                !parent.join(".cargo/config").exists()
                    && !parent.join(".cargo/config.toml").exists()
                    && !parent.join("Cargo.toml").exists(),
                "coordinator job directory nested in Cargo configuration/workspace; relocate its data home"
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
        if warm {
            cmd.arg("--verbose");
        }
        cmd.current_dir(root.join(&dir))
            .arg(if build { "build" } else { "check" })
            .args([
                "--offline",
                "--message-format=short",
                "--color=never",
                "-j2",
            ]);
        if release {
            cmd.arg("--release");
        }
        if let Some(name) = &bin {
            cmd.arg("--bin").arg(name);
        }
        let code = self.stream_cargo(link, cmd, deadline, &root).await?;
        if code == 0 && build {
            let rel = format!(
                "output/{}/{}.exe",
                if release { "release" } else { "debug" },
                bin.unwrap()
            );
            // Cargo hard-links the public executable to its copy in deps/.
            let bytes = ws::bounded_read(&job, &rel, ws::FileKind::BuiltExecutable)
                .context("requested executable unavailable, aliased or oversized")?;
            timeout_at(
                deadline,
                link.send(Message::RemoteBuildBinary {
                    hash: BlobHash::of(&bytes),
                    contents: bytes,
                }),
            )
            .await??;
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
        root: &Path,
    ) -> Result<i32> {
        let token = self.shutdown.child_token();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let duration = deadline
            .checked_duration_since(Instant::now())
            .context("build deadline elapsed before launch")?;
        let runner = run_cargo(cmd, &token, duration, tx);
        let sender = link.tx.clone();
        let forward = async {
            let root = root.to_string_lossy();
            while let Some((stderr, line)) = rx.recv().await {
                // Cargo can use either a verbatim or ordinary absolute workspace path.
                let line = line
                    .replace(&format!("{}\\", root), "")
                    .replace(&format!("{}\\", root.trim_start_matches(r"\\?\")), "");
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
              _ = self.shutdown.cancelled() => Err(anyhow::anyhow!("coordinator stopping")),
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
            .env("CARGO_HOME", job.join("cargo-home"))
            .env("CARGO_TARGET_DIR", job.join("output"))
            .env("CARGO_INCREMENTAL", if warm { "1" } else { "0" })
            .env(
                "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER",
                &self.profile.linker,
            );
        self.profile.configure(&mut cmd)?;
        Ok(cmd)
    }
}

struct JobDir<'a>(&'a Path, &'a crate::cleanup::Cleanup);
impl Drop for JobDir<'_> {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(self.0).is_err() {
            self.1.request(self.0.to_owned());
        }
    }
}
