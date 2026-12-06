//! Per-attempt input transfer accounting, published only after rustc starts.
use crate::proto::{BlobHash, InputFile};
use std::collections::{HashMap, HashSet};

pub(super) struct InputReuse {
    sizes: HashMap<BlobHash, u64>,
    requested: HashSet<BlobHash>,
}

impl InputReuse {
    pub(super) fn new(inputs: &[InputFile]) -> anyhow::Result<Self> {
        let mut sizes = HashMap::new();
        for input in inputs {
            if let Some(size) = sizes.insert(input.hash, input.size) {
                anyhow::ensure!(size == input.size, "inconsistent input sizes for one hash");
            }
        }
        Ok(Self {
            sizes,
            requested: HashSet::new(),
        })
    }

    pub(super) fn requested(&mut self, hashes: &[BlobHash]) -> anyhow::Result<()> {
        for hash in hashes {
            anyhow::ensure!(
                self.sizes.contains_key(hash),
                "peer requested an unknown input"
            );
            self.requested.insert(*hash);
        }
        Ok(())
    }

    pub(super) fn counters(&self) -> [(&'static str, u64); 6] {
        let reused = self.sizes.len() - self.requested.len();
        let reused_bytes = self
            .sizes
            .iter()
            .filter(|(h, _)| !self.requested.contains(h))
            .map(|(_, n)| *n)
            .sum();
        let requested_bytes = self.requested.iter().map(|h| self.sizes[h]).sum();
        [
            ("input_jobs_started", 1),
            ("input_jobs_reused", u64::from(reused > 0)),
            ("input_blobs_reused", reused as u64),
            ("input_bytes_reused", reused_bytes),
            ("input_blobs_requested", self.requested.len() as u64),
            ("input_bytes_requested", requested_bytes),
        ]
    }
}

#[cfg(test)]
mod tests;
