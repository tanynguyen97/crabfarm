//! Bounded diagnostics, rewritten artifacts and sandbox-path rejection.

use super::portable::Portable;
use super::sandbox::sandbox_path;
use super::{ExecAborted, ExecContext, ExecEvent};
use crate::paths::SandboxMap;
use crate::proto::{BlobHash, ClientPath, JobSpec};
use crate::rewrite::{self, Rewriter};
use anyhow::Context;
use std::collections::HashMap;
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::sync::mpsc;

pub(super) enum Line {
    Out(String),
    Err(String),
    Oversized,
}

pub(super) fn spawn_reader<R: AsyncRead + Unpin + Send + 'static>(
    r: R,
    tx: mpsc::Sender<Line>,
    is_err: bool,
) -> tokio::task::JoinHandle<()> {
    // Own task per pipe: `read_until` is not cancel safe inside `select!`.
    tokio::spawn(async move {
        let mut br = BufReader::new(r);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let limit = crabfarm_compiler::artifacts::MAX_DIAGNOSTIC_LINE;
            let mut bounded = (&mut br).take(limit as u64 + 1);
            match bounded.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if buf.len() > limit {
                        let _ = tx.send(Line::Oversized).await;
                        return;
                    }
                    while matches!(buf.last(), Some(b'\n' | b'\r')) {
                        buf.pop();
                    }
                    let s = String::from_utf8_lossy(&buf).into_owned();
                    let line = if is_err { Line::Err(s) } else { Line::Out(s) };
                    if tx.send(line).await.is_err() {
                        break;
                    }
                }
            }
        }
    })
}

/// The strings under which this job's sandbox root can appear inside an output:
/// the host spelling, the other separator spelling and the `\\?\` prefixed forms
/// (CF-10). UTF-16 is not searched: rustc writes UTF-8.
pub(super) fn sandbox_needles(map: &SandboxMap) -> Vec<Vec<u8>> {
    let host = map.root.to_string_lossy().into_owned();
    let host = if cfg!(windows) {
        host.replace('/', "\\")
    } else {
        host
    };
    let other = if host.contains('\\') {
        host.replace('\\', "/")
    } else {
        host.replace('/', "\\")
    };
    let mut v = vec![host.clone(), other.clone()];
    if cfg!(windows) {
        v.push(format!(r"\\?\{host}"));
        v.push(format!("//?/{other}"));
    }
    v.sort();
    v.dedup();
    v.into_iter().map(String::into_bytes).collect()
}

/// Debug-symbol files list the object and output paths of the link by design
/// (a proc-macro `.pdb` always names the sandbox), and so does the export file
/// `link.exe` leaves next to a proc-macro DLL (`.dll.exp`, CF-29). Nothing loads
/// them at build or run time, so they are the kinds of output the scan skips.
pub(super) fn scan_exempt(path: &ClientPath) -> bool {
    path.path
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdb") || ext.eq_ignore_ascii_case("exp"))
}

pub(super) fn contains_bytes(hay: &[u8], needle: &[u8]) -> bool {
    let Some(last_start) = hay.len().checked_sub(needle.len()) else {
        return false;
    };
    let Some(&first) = needle.first() else {
        return false;
    };
    let mut i = 0;
    while i <= last_start {
        match hay[i..=last_start].iter().position(|b| *b == first) {
            Some(off) if hay[i + off..i + off + needle.len()] == *needle => return true,
            Some(off) => i += off + 1,
            None => return false,
        }
    }
    false
}

/// Sends events and remembers what was already emitted as an output.
pub(super) struct Emitter<'a> {
    pub(super) diagnostics: crabfarm_compiler::artifacts::DiagnosticBudget,
    pub(super) output_bytes: u64,
    pub(super) cancel: &'a tokio_util::sync::CancellationToken,
    pub(super) deadline: tokio::time::Instant,
    pub(super) ctx: &'a ExecContext<'a>,
    pub(super) spec: &'a JobSpec,
    pub(super) map: &'a SandboxMap,
    pub(super) rewriter: &'a Rewriter,
    pub(super) portable: Option<&'a Portable>,
    pub(super) events: &'a mpsc::Sender<ExecEvent>,
    /// Outputs already sent (hash of what was sent).
    pub(super) emitted: HashMap<ClientPath, BlobHash>,
    pub(super) needles: Vec<Vec<u8>>,
    /// Output blobs stored for the owner so far (dropped again when tainted).
    pub(super) stored: Vec<BlobHash>,
}

impl Emitter<'_> {
    pub(super) fn dep_info(&self, data: &[u8]) -> String {
        let mapped = self.rewriter.dep_info(&String::from_utf8_lossy(data));
        match self.portable {
            Some(portable) => portable.dep_info(&mapped),
            None => mapped,
        }
    }

    pub(super) async fn send(&self, ev: ExecEvent) -> anyhow::Result<()> {
        // The receiver is gone: nobody wants this job any more.
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(anyhow::Error::from(ExecAborted::Cancelled)),
            _ = tokio::time::sleep_until(self.deadline) => Err(anyhow::Error::from(ExecAborted::Timeout)),
            result = self.events.send(ev) => result.map_err(|_| anyhow::Error::from(ExecAborted::Cancelled)),
        }
    }

    /// Send one produced file (rewriting `.d` files) and store it.
    pub(super) async fn output(
        &mut self,
        path: ClientPath,
        mut data: Vec<u8>,
    ) -> anyhow::Result<()> {
        if self.spec.link_profile.is_some() {
            let args = crate::rustc_args::render_args(&self.spec.args, &|p| p.path.clone());
            let candidate = crate::rustc_args::classify_typed(
                &args,
                &crate::rustc_args::ClassifyOptions {
                    host_triple: &self.spec.toolchain.host,
                    cwd: &self.spec.cwd.to_local(),
                    style: self.spec.cwd.style,
                    strip_incremental: false,
                },
            )
            .map_err(|_| anyhow::anyhow!("invalid executable output plan"))?;
            anyhow::ensure!(
                candidate.artifacts.required.contains(&path),
                "unexpected executable companion output"
            );
        }
        self.output_bytes = self.output_bytes.saturating_add(data.len() as u64);
        anyhow::ensure!(
            self.output_bytes <= crabfarm_compiler::artifacts::MAX_OUTPUT_BYTES,
            "job outputs exceed budget"
        );
        if path.path.ends_with(".d") {
            data = self.dep_info(&data).into_bytes();
        }
        // Rewriting removed the sandbox path from `.d` files; anything left in a
        // file is a path rustc did not remap and a local build would not contain.
        if !scan_exempt(&path) && self.needles.iter().any(|n| contains_bytes(&data, n)) {
            let file = path.path.rsplit(['\\', '/']).next().unwrap_or("");
            tracing::info!(
                crate_name = crate::proto::log_safe(&self.spec.crate_name).as_str(),
                file,
                "output embeds the sandbox path"
            );
            for h in self.stored.drain(..) {
                if !self.spec.inputs.iter().any(|i| i.hash == h) {
                    let _ = self.ctx.store.remove(self.ctx.owner, &h);
                }
            }
            self.send(ExecEvent::Tainted(path)).await?;
            return Err(anyhow::Error::from(ExecAborted::Tainted));
        }
        if self.spec.shared_cache
            && !path.path.ends_with(".d")
            && !scan_exempt(&path)
            && self.spec.cache_paths.iter().any(|(physical, _)| {
                let p = physical.path.as_bytes();
                contains_bytes(&data, p)
                    || contains_bytes(&data, physical.path.replace('\\', "/").as_bytes())
            })
        {
            self.send(ExecEvent::Tainted(path)).await?;
            return Err(anyhow::Error::from(ExecAborted::Tainted));
        }
        let hash = BlobHash::of(&data);
        if !self.spec.no_retain {
            match super::blocking_io(|| {
                self.ctx
                    .store
                    .put(self.ctx.owner, &self.ctx.key, &hash, &data)
            }) {
                Ok(()) => self.stored.push(hash),
                // The result is still delivered; only the later cache hit is lost.
                Err(e) => tracing::warn!("could not store output {hash:?}: {e:#}"),
            }
        }
        self.emitted.insert(path.clone(), hash);
        self.send(ExecEvent::Output { path, hash, data }).await
    }

    pub(super) async fn stderr_line(&mut self, line: &str) -> anyhow::Result<()> {
        if let Some((file, _emit)) = rewrite::artifact(line) {
            // The submitter must have the file before cargo sees the notice.
            let sandbox_cwd = sandbox_path(self.map, &self.spec.cwd)?;
            let p = Path::new(&file);
            let abs = if p.is_absolute() {
                p.to_path_buf()
            } else {
                sandbox_cwd.join(p)
            };
            let client = self
                .map
                .from_sandbox(&abs, self.spec.cwd.style)
                .context("artifact notification points outside the sandbox")?;
            let data = super::blocking_io(|| crabfarm_compiler::artifacts::read_output(&abs))
                .context("read artifact")?;
            if self.portable.is_some() && !p.is_absolute() {
                // Relative paths in the worker's notice name a file under its
                // sandbox cwd. Announce the same validated client path as the
                // Output so Cargo can still pipeline relative output dirs.
                let mut notice: serde_json::Value = serde_json::from_str(line)?;
                notice["artifact"] = serde_json::Value::String(client.path.clone());
                self.output(client, data).await?;
                return self
                    .send(ExecEvent::Stderr(serde_json::to_string(&notice)?))
                    .await;
            }
            self.output(client, data).await?;
        }
        self.send(ExecEvent::Stderr(self.rewriter.stderr_line(line)))
            .await
    }
}
