//! Remote build result streaming and verified artifact publication.

use crate::{proto::*, transport};
use anyhow::{Context, Result, bail, ensure};
use crabfarm_compiler::{artifacts::DiagnosticBudget, remote_workspace as ws};
use std::{io::Write, path::Path};

pub(super) async fn receive_build(
    conn: &mut transport::FramedConn<transport::ClientStream>,
    expected: &[String],
    destination: Option<(&Path, &[String], bool)>,
) -> Result<i32> {
    let mut artifacts = Vec::new();
    let mut started = false;
    let mut budget = DiagnosticBudget::default();
    loop {
        match conn
            .recv_remote_build()
            .await?
            .context("coordinator disconnected; no local retry")?
        {
            Message::RemoteStarted { id } if !started => {
                started = true;
                if destination.is_some() {
                    eprintln!("Remote Build: running on coordinator");
                    eprintln!("Remote Build ID: {id:032x}");
                }
            }
            Message::Stderr { line } => {
                budget.admit(line.len())?;
                if let Some((root, paths, _)) = destination {
                    eprintln!("{}", diagnostic(root, paths, &line));
                }
            }
            Message::Stdout { line } => {
                budget.admit(line.len())?;
                if destination.is_some() {
                    println!("{line}");
                }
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
                if code == 0 {
                    ensure!(
                        artifacts.len() == expected.len(),
                        "incomplete output delivery"
                    );
                    if let Some((root, _, release)) = destination
                        && !expected.is_empty()
                    {
                        publish(root, release, artifacts)?;
                    }
                }
                return Ok(code);
            }
            Message::Error { message } => bail!("coordinator: {}", log_safe(&message)),
            _ => bail!("unexpected remote build frame"),
        }
    }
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
