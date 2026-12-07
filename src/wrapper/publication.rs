//! The wrapper owns output publication, including the transition to local rustc.

use crate::proto::ClientPath;
use crate::rustc_args::RemoteCandidate;
use std::collections::HashSet;

pub(super) struct Publication<'a> {
    candidate: &'a RemoteCandidate,
    published: HashSet<ClientPath>,
}

impl<'a> Publication<'a> {
    pub(super) fn new(candidate: &'a RemoteCandidate) -> Self {
        Self {
            candidate,
            published: HashSet::new(),
        }
    }

    pub(super) fn publish(&mut self, path: &ClientPath, staged: &ClientPath) -> anyhow::Result<()> {
        anyhow::ensure!(
            (!self.candidate.links_executable || self.candidate.artifacts.required.contains(path))
                && crate::submitter::output_allowed(
                    &self.candidate.out_dir,
                    &self.candidate.artifacts.required,
                    path
                ),
            "unexpected output destination"
        );
        anyhow::ensure!(
            staged.style == path.style
                && ClientPath::parse(staged.style, &staged.path).as_ref() == Some(staged),
            "invalid staged path"
        );
        let destination = path.to_local();
        let staged = staged.to_local();
        anyhow::ensure!(
            staged.parent() == destination.parent(),
            "staging must be next to the output"
        );
        anyhow::ensure!(
            staged
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix(".crabfarm-"))
                .and_then(|name| name.strip_suffix(".tmp"))
                .is_some_and(|tag| tag.len() == 12 && tag.bytes().all(|b| b.is_ascii_hexdigit())),
            "invalid staging filename"
        );
        std::fs::rename(staged, destination)?;
        self.published.insert(path.clone());
        Ok(())
    }

    pub(super) fn contains_dep_info(&self) -> bool {
        self.candidate
            .artifacts
            .dep_info
            .as_ref()
            .is_some_and(|dep| self.published.contains(dep))
    }

    pub(super) fn contains_notice(&self, file: &str) -> bool {
        ClientPath::parse(self.candidate.out_dir.style, file)
            .is_some_and(|path| self.published.contains(&path))
    }

    pub(super) fn complete(&self) -> bool {
        self.candidate
            .artifacts
            .required
            .iter()
            .all(|path| self.published.contains(path))
    }
}
