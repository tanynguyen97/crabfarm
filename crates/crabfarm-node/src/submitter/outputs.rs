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

/// Owns a staged file, including when a blocking worker finishes after its caller cancels.
pub(super) struct TempOutput(PathBuf);
impl Drop for TempOutput {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Write `data` next to `dest` into an owned temporary file.
pub(super) fn write_temp(dest: &std::path::Path, data: &[u8]) -> anyhow::Result<TempOutput> {
    use anyhow::Context;
    use std::io::Write;
    let parent = dest.parent().context("output path has no parent")?;
    std::fs::create_dir_all(parent).context("create output directory")?;
    let mut tag = [0u8; 6];
    rand::fill(&mut tag[..]);
    let tmp = parent.join(format!(
        ".crabfarm-{}.tmp",
        data_encoding::HEXLOWER.encode(&tag)
    ));
    let mut file = std::fs::File::create_new(&tmp).context("claim output staging file")?;
    if let Err(e) = file.write_all(data) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(e).context("stage output");
    }
    Ok(TempOutput(tmp))
}

/// Keeps the temporary files alive while the wrapper publishes them. The node
/// never renames a staged file onto a compiler output path.
#[derive(Default)]
pub(super) struct Staged {
    files: Vec<(ClientPath, TempOutput)>,
}

impl Staged {
    pub(super) fn add(&mut self, client: ClientPath, tmp: TempOutput) {
        self.files.push((client, tmp));
    }

    fn publication(path: &ClientPath, temp: &TempOutput, early: bool) -> anyhow::Result<Message> {
        let staged = ClientPath::from_local(&temp.0, std::path::Path::new("."))
            .ok_or_else(|| anyhow::anyhow!("invalid staging path"))?;
        Ok(Message::PublishOutput {
            path: path.clone(),
            staged,
            early,
        })
    }

    fn take(&mut self, client: &ClientPath) -> Option<(ClientPath, TempOutput)> {
        let i = self.files.iter().position(|(path, _)| path == client)?;
        Some(self.files.remove(i))
    }

    pub(super) fn messages(&self) -> anyhow::Result<Vec<Message>> {
        self.files
            .iter()
            .map(|(path, temp)| Self::publication(path, temp, false))
            .collect()
    }

    pub(super) fn discard(&mut self) {
        self.files.clear();
    }
}

/// A notice can be relayed early only alongside its owned staged file.
pub(super) enum Delivery {
    Frame(Message),
    Early {
        publication: Box<Message>,
        notice: Message,
        _file: TempOutput,
    },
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
    /// An early artifact carries its staging lease until the wrapper replies.
    pub(super) fn offer(
        &mut self,
        m: Message,
        style: crate::proto::PathStyle,
    ) -> anyhow::Result<Option<Delivery>> {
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
            if is_early_emit(&emit)
                && let Some(client) = ClientPath::parse(style, &file)
                && let Some((path, temp)) = self.staged.take(&client)
            {
                return Ok(Some(Delivery::Early {
                    publication: Box::new(Staged::publication(&path, &temp, true)?),
                    notice: m,
                    _file: temp,
                }));
            }
            self.holding = true;
            self.held.push(m);
            return Ok(None);
        }
        Ok(Some(Delivery::Frame(m)))
    }

    /// The peer found its sandbox path in an output: use none of the staged
    /// files and relay nothing more. Files committed early stay; the local
    /// rerun overwrites them (DESIGN section 9).
    pub(super) fn taint(&mut self) {
        self.staged.discard();
        self.held.clear();
    }

    /// Hand final publications to the wrapper before any notice about them.
    pub(super) fn finish(mut self, ok: bool) -> anyhow::Result<(Vec<Message>, Staged)> {
        if !ok {
            self.staged.discard();
        }
        let mut frames = self.staged.messages()?;
        frames.append(&mut self.held);
        Ok((frames, self.staged))
    }
}

#[cfg(test)]
mod tests;
