//! Cache fetch service, path relocation and result replay.

use super::send_output;
use crate::ccache::{self, CacheKey, Entry};
use crate::link::Link;
use crate::node::Node;
use crate::proto::{BlobHash, Message};
use anyhow::Context;
use std::{sync::Arc, time::Duration};

/// Serve a peer's `CacheFetch` (the first frame of a connection it opened
/// after a `CacheHave` on the control connection, DESIGN section 16): the
/// entry is replayed like a finished job. At most [`SERVE_CACHE_LIMIT`] are
/// served at once, and none when this node keeps no cache (`cache = false` or
/// `retain_blobs = false`); the answer is then an `Error` and the asker runs
/// the job normally.
pub const SERVE_CACHE_LIMIT: usize = 8;
/// The whole replay of one entry.
const REPLAY_TOTAL: Duration = Duration::from_secs(600);

impl Node {
    pub async fn serve_cache(
        self: &Arc<Self>,
        link: Link,
        key: [u8; 32],
        cache_paths: Vec<(crate::proto::ClientPath, crate::proto::ClientPath)>,
    ) {
        let _permit = self.cache_serve_sem.clone().try_acquire_owned().ok();
        let ck = CacheKey(key);
        let node = self.clone();
        let entry = match (&_permit, self.cache_enabled()) {
            (Some(_), true) => self
                .tasks
                .blocking(move || node.active_cache()?.lookup(&ck))
                .await
                .ok()
                .flatten(),
            _ => None,
        };
        let Some(entry) = entry else {
            let _ = link
                .send(Message::Error {
                    message: "no such cache entry".into(),
                })
                .await;
            link.close().await;
            return;
        };
        let node = self.clone();
        let e2 = entry.clone();
        let loaded = self
            .tasks
            .blocking(move || {
                let cc = node.active_cache()?;
                match cc.load(&e2) {
                    Ok(f) => Some(f),
                    Err(err) => {
                        // Tampered or half-evicted: the entry goes, the asker runs normally.
                        tracing::info!("cache entry unusable: {err:#}");
                        cc.forget(&ck, &e2);
                        None
                    }
                }
            })
            .await
            .ok()
            .flatten();
        let Some(files) = loaded else {
            let _ = link
                .send(Message::Error {
                    message: "cache entry unusable".into(),
                })
                .await;
            link.close().await;
            return;
        };
        let relocated = relocate_entry(entry, files, &cache_paths);
        let Ok((entry, files)) = relocated else {
            let _ = link
                .send(Message::Error {
                    message: "cache path bindings refused".into(),
                })
                .await;
            link.close().await;
            return;
        };
        let sent = tokio::time::timeout(REPLAY_TOTAL, replay_entry(&link, &entry, &files)).await;
        if matches!(sent, Ok(Ok(()))) {
            self.count("cache_served", 1);
        }
        link.close().await;
    }
}

/// Authenticate/load before relocating text. Binary artifacts are never edited.
pub(crate) fn relocate_entry(
    mut entry: Entry,
    mut files: Vec<Vec<u8>>,
    roots: &[(crate::proto::ClientPath, crate::proto::ClientPath)],
) -> anyhow::Result<(Entry, Vec<Vec<u8>>)> {
    anyhow::ensure!(
        roots.len() <= 32 && entry.cache_paths.len() <= 32,
        "too many path bindings"
    );
    for (physical, logical) in roots.iter().chain(&entry.cache_paths) {
        anyhow::ensure!(
            crate::proto::ClientPath::parse(physical.style, &physical.path).as_ref()
                == Some(physical)
                && crate::proto::ClientPath::parse(logical.style, &logical.path).as_ref()
                    == Some(logical),
            "invalid path binding"
        );
    }
    let rewrite = crabfarm_compiler::cache_paths::relocation(&entry.cache_paths, roots)
        .context("incompatible cache path roles")?;
    anyhow::ensure!(
        entry.outputs.len() == files.len(),
        "incomplete cache replay"
    );
    let mut total = 0u64;
    for (output, data) in entry.outputs.iter_mut().zip(&mut files) {
        output.path =
            crabfarm_compiler::cache_paths::relocate_path(&output.path, &entry.cache_paths, roots);
        if output.path.path.ends_with(".d") {
            *data = rewrite.dep_info(std::str::from_utf8(data)?).into_bytes();
            output.hash = BlobHash::of(data);
            output.size = data.len() as u64;
        }
        anyhow::ensure!(
            data.len() as u64 <= ccache::MAX_ENTRY_FILE_BYTES,
            "relocated output too large"
        );
        total = total.saturating_add(data.len() as u64);
        anyhow::ensure!(
            total <= ccache::MAX_ENTRY_BYTES,
            "relocated entry too large"
        );
    }
    let mut line_bytes = 0usize;
    for (_, line) in &mut entry.lines {
        *line = rewrite.stderr_line(line);
        line_bytes = line_bytes.saturating_add(line.len() + 1);
        anyhow::ensure!(
            line_bytes <= ccache::MAX_LINES_BYTES
                && line.len() <= crabfarm_compiler::artifacts::MAX_DIAGNOSTIC_LINE,
            "relocated diagnostics too large"
        );
    }
    entry.cache_paths = roots.to_vec();
    Ok((entry, files))
}

/// Send a cache entry the way an executor sends a finished job: `Started`,
/// every output file (`Output` + chunks), the recorded lines, `Exit { 0 }`.
/// The files come first, so the submitter has each one before the line that
/// announces it.
pub(crate) async fn replay_entry(
    link: &Link,
    entry: &Entry,
    files: &[Vec<u8>],
) -> anyhow::Result<()> {
    link.send(Message::Started).await?;
    for (o, data) in entry.outputs.iter().zip(files) {
        send_output(link, o.path.clone(), o.hash, data).await?;
    }
    for (stdout, line) in &entry.lines {
        let line = line.clone();
        link.send(if *stdout {
            Message::Stdout { line }
        } else {
            Message::Stderr { line }
        })
        .await?;
    }
    link.send(Message::Exit { code: 0 }).await
}
