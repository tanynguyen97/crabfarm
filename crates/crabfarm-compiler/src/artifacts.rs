//! Shared artifact notification policy and Cargo filename handling.

pub const MAX_DIAGNOSTIC_LINE: usize = 1024 * 1024;
pub const MAX_DIAGNOSTICS: usize = 64 * 1024 * 1024;
pub const MAX_OUTPUT_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Default)]
pub struct DiagnosticBudget(usize);

impl DiagnosticBudget {
    pub fn admit(&mut self, bytes: usize) -> anyhow::Result<()> {
        anyhow::ensure!(
            bytes <= MAX_DIAGNOSTIC_LINE,
            "diagnostic line exceeds budget"
        );
        // Include per-message overhead, so empty lines cannot grow vectors
        // without consuming any of the byte budget.
        let total = self
            .0
            .checked_add(bytes.saturating_add(64))
            .ok_or_else(|| anyhow::anyhow!("diagnostic budget overflow"))?;
        anyhow::ensure!(total <= MAX_DIAGNOSTICS, "job diagnostics exceed budget");
        self.0 = total;
        Ok(())
    }
}

/// Check metadata before allocating, then cap the read against file growth.
pub fn read_output(path: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    anyhow::ensure!(
        file.metadata()?.len() <= MAX_OUTPUT_BYTES,
        "output exceeds budget"
    );
    let mut data = Vec::new();
    file.take(MAX_OUTPUT_BYTES + 1).read_to_end(&mut data)?;
    anyhow::ensure!(
        data.len() as u64 <= MAX_OUTPUT_BYTES,
        "output exceeds budget"
    );
    Ok(data)
}

/// Metadata and dep-info can be delivered before code generation finishes.
pub fn is_early_emit(emit: &str) -> bool {
    matches!(emit, "metadata" | "dep-info")
}

/// `-C extra-filename=X` in any of the spellings Cargo and users write.
pub fn extra_filename(args: &[String]) -> String {
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let value = if a == "-C" || a == "--codegen" {
            args.get(i + 1).map(|s| s.as_str())
        } else if let Some(v) = a.strip_prefix("--codegen=") {
            Some(v)
        } else {
            a.strip_prefix("-C")
        };
        if let Some(v) = value
            && let Some(x) = v.strip_prefix("extra-filename=")
        {
            return x.to_string();
        }
        i += 1;
    }
    String::new()
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn oversized_output_is_rejected_before_reading() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_OUTPUT_BYTES + 1).unwrap();
        assert!(read_output(file.path()).is_err());
    }
    #[test]
    fn diagnostic_budget_rejects_line_and_total_overflow() {
        let mut budget = DiagnosticBudget::default();
        assert!(budget.admit(MAX_DIAGNOSTIC_LINE + 1).is_err());
        for _ in 0..63 {
            budget.admit(MAX_DIAGNOSTIC_LINE).unwrap();
        }
        assert!(budget.admit(MAX_DIAGNOSTIC_LINE).is_err());
    }
}
