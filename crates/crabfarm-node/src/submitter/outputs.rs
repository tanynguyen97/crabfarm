//! Output validation, resource budgets and atomic artifact relay.

use crate::proto::{ClientPath, Message};
use anyhow::bail;
use std::collections::HashSet;
use std::path::PathBuf;

/// What one remote job may stage on the submitter (CF-19): a peer that streams
/// endless or enormous outputs must not fill this disk. Beyond either limit
/// the job fails and runs locally.
pub const MAX_OUTPUT_FILES: usize = 10_000;
pub const MAX_OUTPUT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Running total of the outputs a job has announced so far.
#[derive(Default)]
pub(super) struct OutputBudget {
    files: usize,
    bytes: u64,
}

impl OutputBudget {
    /// Count one announced output of `size` bytes; an error when the job goes
    /// over either limit.
    pub(super) fn admit(&mut self, size: u64) -> anyhow::Result<()> {
        if self.files >= MAX_OUTPUT_FILES {
            bail!("peer sent more than {MAX_OUTPUT_FILES} output files");
        }
        let total = self.bytes.saturating_add(size);
        if total > MAX_OUTPUT_BYTES {
            bail!("peer sent more than {MAX_OUTPUT_BYTES} bytes of output");
        }
        self.files += 1;
        self.bytes = total;
        Ok(())
    }
}

/// A job's output may only land in its `--out-dir` (or be one of the files the
/// invocation announced); anything else is a peer trying to place files where
/// the submitter never asked for them.
pub fn output_allowed(out_dir: &ClientPath, produces: &[ClientPath], p: &ClientPath) -> bool {
    // Hand-built paths (`..` components, relative strings) fail this round trip.
    if ClientPath::parse(p.style, &p.path).as_ref() != Some(p) {
        return false;
    }
    if p.style != out_dir.style {
        return false;
    }
    (p != out_dir && p.starts_with(out_dir)) || produces.contains(p)
}

/// Write `data` next to `dest` into a temporary file and return its path.
pub(super) fn write_temp(dest: &std::path::Path, data: &[u8]) -> anyhow::Result<PathBuf> {
    use anyhow::Context;
    let parent = dest.parent().context("output path has no parent")?;
    std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    let mut tag = [0u8; 6];
    rand::fill(&mut tag[..]);
    let tmp = parent.join(format!(
        ".crabfarm-{}.tmp",
        data_encoding::HEXLOWER.encode(&tag)
    ));
    if let Err(e) = std::fs::write(&tmp, data) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("write {}", tmp.display()));
    }
    Ok(tmp)
}

/// Move a temporary file onto its destination.
fn commit_temp(tmp: &std::path::Path, dest: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context;
    if let Err(e) = std::fs::rename(tmp, dest) {
        let _ = std::fs::remove_file(tmp);
        return Err(e).with_context(|| format!("replace {}", dest.display()));
    }
    Ok(())
}

/// Write `data` to `dest` through a temporary file in the same directory.
#[cfg(test)]
fn write_atomic(dest: &std::path::Path, data: &[u8]) -> anyhow::Result<()> {
    commit_temp(&write_temp(dest, data)?, dest)
}

/// Outputs of a remote job that arrived but are not applied yet (CF-10): the
/// job may turn out to be tainted (the peer found its sandbox path in an
/// output), and then none of them may reach the client's target directory.
/// Whatever is still staged when this is dropped is deleted.
#[derive(Default)]
pub(super) struct Staged {
    files: Vec<(ClientPath, PathBuf, PathBuf)>,
}

impl Staged {
    pub(super) fn add(&mut self, client: ClientPath, tmp: PathBuf, dest: PathBuf) {
        self.files.push((client, tmp, dest));
    }

    /// Move every staged file to its destination.
    fn commit(&mut self) -> anyhow::Result<()> {
        while !self.files.is_empty() {
            let (_, tmp, dest) = self.files.remove(0);
            commit_temp(&tmp, &dest)?;
        }
        Ok(())
    }

    /// Move the one staged file for `client` to its destination; false when
    /// nothing is staged for that path.
    fn commit_one(&mut self, client: &ClientPath) -> anyhow::Result<bool> {
        let Some(i) = self.files.iter().position(|(c, _, _)| c == client) else {
            return Ok(false);
        };
        let (_, tmp, dest) = self.files.remove(i);
        commit_temp(&tmp, &dest)?;
        Ok(true)
    }

    fn discard(&mut self) {
        for (_, tmp, _) in self.files.drain(..) {
            let _ = std::fs::remove_file(tmp);
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        self.discard();
    }
}

/// Artifact kinds that are relayed the moment their file is clean (CF-16):
/// the metadata is what lets cargo start the dependents of a crate before its
/// codegen is done, and dep-info lets the wrapper judge env dependencies early.
/// Everything else (`link`, `obj`, ...) waits for `Exit` like the other files.
use crabfarm_compiler::artifacts::is_early_emit;

/// Decides, per frame of a remote job, what the wrapper sees now and what
/// waits for `Exit` (DESIGN section 9, CF-10 and CF-16).
///
/// Files are staged next to their destination. A clean early artifact (the
/// executor scanned it before sending it) is moved into place when its
/// notification line arrives, and the line is relayed at once, so cargo starts
/// dependents early. From the first notice that is not early on (the link
/// artifact), all frames wait for `Exit`, which keeps the order of the
/// diagnostics and keeps cargo from seeing a notice before its file exists.
#[derive(Default)]
pub(super) struct Relay {
    pub(super) diagnostics: crabfarm_compiler::artifacts::DiagnosticBudget,
    pub(super) staged: Staged,
    pub(super) held: Vec<Message>,
    pub(super) holding: bool,
    /// (file, emit) of every artifact notice seen: rustc says each once, and
    /// cargo starts a crate's dependents on the metadata notice, so a peer that
    /// repeats one must not make cargo see it twice (CF-25).
    pub(super) notices: HashSet<(String, String)>,
}

impl Relay {
    /// A frame from the peer for the wrapper: `Some((frame, early))` when it
    /// goes out now (`early` for an artifact notice relayed before `Exit`),
    /// `None` when it was held.
    pub(super) fn offer(
        &mut self,
        m: Message,
        style: crate::proto::PathStyle,
    ) -> anyhow::Result<Option<(Message, bool)>> {
        if let Message::Stderr { line } | Message::Stdout { line } = &m {
            self.diagnostics.admit(line.len())?;
        }
        let notice = match &m {
            Message::Stderr { line } => crate::rewrite::artifact(line),
            _ => None,
        };
        if let Some(key) = &notice
            && !self.notices.insert(key.clone())
        {
            return Ok(None);
        }
        if self.holding {
            self.held.push(m);
            return Ok(None);
        }
        if let Some((file, emit)) = notice {
            let ready = match ClientPath::parse(style, &file) {
                Some(client) if is_early_emit(&emit) => self.staged.commit_one(&client)?,
                _ => false,
            };
            if !ready {
                self.holding = true;
                self.held.push(m);
                return Ok(None);
            }
            return Ok(Some((m, true)));
        }
        Ok(Some((m, false)))
    }

    /// The peer found its sandbox path in an output: use none of the staged
    /// files and relay nothing more. Files committed early stay; the local
    /// rerun overwrites them (DESIGN section 9).
    pub(super) fn taint(&mut self) {
        self.staged.discard();
        self.held.clear();
    }

    /// `Exit` arrived: apply the remaining files (only for a success), then
    /// hand back the held frames, which announce them.
    pub(super) fn finish(&mut self, ok: bool) -> anyhow::Result<Vec<Message>> {
        if ok {
            self.staged.commit()?;
        } else {
            self.staged.discard();
        }
        Ok(std::mem::take(&mut self.held))
    }
}

#[cfg(test)]
mod tests;
