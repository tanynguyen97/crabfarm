//! Shared artifact notification policy and Cargo filename handling.

pub const MAX_DIAGNOSTIC_LINE: usize = 1024 * 1024;
pub const MAX_DIAGNOSTICS: usize = 64 * 1024 * 1024;
/// Maximum number of explicitly planned files in a controlled executable result.
pub const MAX_EXECUTABLE_OUTPUTS: usize = 64;

pub const MAX_OUTPUT_BYTES: u64 = 256 * 1024 * 1024;

/// Exact, bounded destinations for an executable result. This validates the
/// artifact set, not PE/PDB equivalence or eligibility for remote compilation.
#[derive(Debug)]
pub struct ExactOutputContract {
    required: Vec<crate::proto::ClientPath>,
    announced: Vec<bool>,
}

impl ExactOutputContract {
    pub fn new(plan: &crate::rustc_args::ArtifactPlan) -> anyhow::Result<Self> {
        use crate::proto::ClientPath;
        anyhow::ensure!(plan.complete, "incomplete executable output plan");
        anyhow::ensure!(
            !plan.required.is_empty() && plan.required.len() <= MAX_EXECUTABLE_OUTPUTS,
            "executable output plan exceeds file bounds"
        );
        for (index, path) in plan.required.iter().enumerate() {
            anyhow::ensure!(
                ClientPath::parse(path.style, &path.path).as_ref() == Some(path),
                "invalid executable output destination"
            );
            anyhow::ensure!(path != &path.root(), "executable output cannot be a root");
            for previous in &plan.required[..index] {
                anyhow::ensure!(
                    path.style == previous.style,
                    "mixed executable output path styles"
                );
                anyhow::ensure!(
                    !destinations_overlap(path, previous),
                    "colliding executable output destinations"
                );
            }
        }
        anyhow::ensure!(
            plan.dep_info
                .as_ref()
                .is_none_or(|dep| plan.required.contains(dep)),
            "dep-info missing from executable output plan"
        );
        Ok(Self {
            required: plan.required.clone(),
            announced: vec![false; plan.required.len()],
        })
    }

    /// Reconstruct the plan from the invocation at each execution boundary;
    /// no new wire field or peer-supplied output manifest is trusted.
    pub fn for_job(spec: &crate::proto::JobSpec) -> anyhow::Result<Option<Self>> {
        if spec.link_profile.is_none() {
            return Ok(None);
        }
        let args = crate::rustc_args::render_args(&spec.args, &|path| path.path.clone());
        let candidate = crate::rustc_args::classify_typed(
            &args,
            &crate::rustc_args::ClassifyOptions {
                host_triple: &spec.toolchain.host,
                cwd: &spec.cwd.to_local(),
                style: spec.cwd.style,
                strip_incremental: false,
            },
        )
        .map_err(|_| anyhow::anyhow!("invalid executable output plan"))?;
        anyhow::ensure!(
            candidate.links_executable && candidate.out_dir == spec.out_dir,
            "executable output plan disagrees with job"
        );
        let contract = Self::new(&candidate.artifacts)?;
        for output in &contract.required {
            anyhow::ensure!(
                output.starts_with(&spec.out_dir) && !same_destination(output, &spec.out_dir),
                "executable output is not below the output directory"
            );
            anyhow::ensure!(
                !spec
                    .inputs
                    .iter()
                    .any(|input| destinations_overlap(output, &input.path))
                    && !destinations_overlap(output, &candidate.input),
                "executable output collides with an input"
            );
        }
        Ok(Some(contract))
    }

    /// Call before accepting bytes or creating a staging file. Even identical
    /// repeated announcements are refused; each required destination has one owner.
    pub fn announce(&mut self, path: &crate::proto::ClientPath) -> anyhow::Result<()> {
        let index = self
            .required
            .iter()
            .position(|required| required == path)
            .ok_or_else(|| anyhow::anyhow!("unexpected executable companion output"))?;
        anyhow::ensure!(!self.announced[index], "duplicate executable output");
        self.announced[index] = true;
        Ok(())
    }

    /// Call only after every announced transfer has completed successfully,
    /// before publishing any files or relaying their artifact notices.
    pub fn finish(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.announced.iter().all(|seen| *seen),
            "missing executable output"
        );
        Ok(())
    }
}

fn destination_key(path: &crate::proto::ClientPath) -> String {
    crate::guard::collision_key(path, path.style == crate::proto::PathStyle::Windows)
}

fn same_destination(a: &crate::proto::ClientPath, b: &crate::proto::ClientPath) -> bool {
    destination_key(a) == destination_key(b)
}

fn destinations_overlap(a: &crate::proto::ClientPath, b: &crate::proto::ClientPath) -> bool {
    let a = destination_key(a);
    let b = destination_key(b);
    let below = |child: &str, parent: &str| {
        child
            .strip_prefix(parent)
            .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('\0'))
    };
    below(&a, &b) || below(&b, &a)
}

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
#[path = "artifacts/tests.rs"]
mod budget_tests;
