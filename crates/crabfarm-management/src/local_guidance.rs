//! Explanations of observed local decisions, shared by CLI reports and UI.

use crate::proto::LocalReason;
use std::fmt::Write as _;

/// Counters only describe work observed by this node.
pub const COVERAGE_NOTE: &str = "Counts cover observed local decisions only. Jobs bypassing this node are not recorded; build scripts run outside the rustc job boundary.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionKind {
    Intentional,
    Blocked,
    Retry,
    Unclassified,
}

impl DecisionKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Intentional => "intentional local work",
            Self::Blocked => "delegation blocked",
            Self::Retry => "local retry",
            Self::Unclassified => "unclassified local decision",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Guidance {
    pub kind: DecisionKind,
    pub explanation: &'static str,
    pub next_step: &'static str,
}

/// Exhaustive over the wire reasons; no compiler arguments or environment values.
pub fn for_reason(reason: LocalReason) -> Guidance {
    use DecisionKind::{Blocked, Intentional, Retry};
    use LocalReason::*;
    let (kind, explanation, next_step) = match reason {
        Incremental => (
            Intentional,
            "Incremental compilation keeps its state on this machine.",
            "Keep local incremental reuse, or explicitly choose [profile.dev] incremental = false (and [profile.test] for tests) in Cargo.toml. The existing remote_incremental = \"strip\" option removes incremental state only for remote attempts; measure the loss of incremental reuse before choosing it.",
        ),
        TestHarness => (
            Intentional,
            "This test-harness invocation is outside the enabled executable linking profile; tests run locally.",
            "cargo check --tests can delegate metadata-only harnesses with incremental compilation off. The optional Windows MSVC executable profile is described in DESIGN section 5.",
        ),
        Linking => (
            Intentional,
            "This invocation requests an unsupported linked output, such as an executable or static/shared library.",
            "cargo check can delegate metadata-only binaries with incremental compilation off. For dependency-free Windows MSVC executables, see the optional linking profile in DESIGN section 5; other linked output types stay local.",
        ),
        NonRustcDriver => (
            Intentional,
            "This compiler driver is unsupported remotely (for example Clippy).",
            "Keep the requested driver local; replacing it with rustc would change diagnostics and behavior.",
        ),
        NativeCpu => (
            Intentional,
            "Native CPU tuning depends on the submitting machine.",
            "Keep this invocation local. Use a portable CPU configuration only if it is appropriate for the intended artifact and independently verified.",
        ),
        CustomTarget => (
            Intentional,
            "Custom target specifications do not yet have a verified remote execution profile.",
            "Keep the intended target local; custom-target verification is planned.",
        ),
        LocalOnlyPath => (
            Intentional,
            "A protected path keeps this job on the submitting machine.",
            "No repair is needed; preserve the configured source boundary.",
        ),
        LocalSlotFree => (
            Intentional,
            "Placement chose local compilation under the active build mode and estimated upload cost.",
            "Compare total build times before explicitly choosing Prefer remote under Settings > Builds; more remote jobs may not be faster.",
        ),
        NoPeer => (
            Blocked,
            "No compatible accepting peer was available; this reason does not identify a specific missing toolchain or target.",
            "Run crabfarm doctor --dump to compare online peers, compiler release/commit, host and installed targets. On the intended peer, install the matching compiler with rustup toolchain install <toolchain> and target with rustup target add <target> --toolchain <toolchain> when missing; restart that peer node if its advertised inventory stays stale, and verify it accepts remote jobs.",
        ),
        PeersBusy => (
            Blocked,
            "Compatible peers had no available remote slots.",
            "Let current jobs finish or explicitly adjust serving capacity under Settings > Builds > Node capacity on the intended peer, leaving resource headroom.",
        ),
        UnknownDependency => (
            Blocked,
            "A dependency artifact has no current dependency record or changed after recording.",
            "Run crabfarm doctor inside the project and check the artifact path in node.log. Records may be absent after eviction, unsupported invocations such as Clippy, or builds that bypassed the node. Rebuild the affected dependencies through crabfarm using fresh Cargo outputs; never adopt a changed artifact as a trusted baseline.",
        ),
        TooLarge => (
            Blocked,
            "Inputs exceed a bounded per-file or total transfer limit.",
            "Check generated inputs and dependency sizes in node.log. Reduce unnecessary generated files where valid, or keep the job local; transfer bounds remain enforced.",
        ),
        NotEligible => (
            Blocked,
            "Input coverage or preparation could not be verified; this aggregate reason can also include strict proc-macro policy decisions.",
            "Check the proc-macro policy count and input setup. Generated files can travel through OUT_DIR or the submitting node’s extra_inputs list. Each declared file must be a readable regular file at its canonical path and pass path policy. Strict proc-macro consumers intentionally stay local.",
        ),
        UnsupportedInvocation => (
            Intentional,
            "Arguments or invocation paths are outside the verified remote subset.",
            "Use CRABFARM_LOG for the wrapper's classification explanation. Keep the invocation local unless its intended behavior fits the documented supported flags and paths.",
        ),
        RemoteFailed => (
            Retry,
            "A remote attempt was unavailable, interrupted or rejected; the local compiler determines the result.",
            "Run crabfarm doctor and inspect node.log for connection, timeout or peer guard failures. Verify toolchain/target compatibility and declared inputs; preserve authentication and equivalence checks.",
        ),
        RemoteCompileErrorRetry => (
            Retry,
            "A remote compiler error was retried locally because remote failure is not authoritative.",
            "Use the local compiler diagnostics. If local compilation succeeds, verify generated/native file coverage and build-script rustc-env declarations; undeclared outside-file reads remain local.",
        ),
        EnvDependency => (
            Blocked,
            "The crate reads a locally set environment variable that was not forwarded; this can be a known local decision or a rejected result.",
            "Prefer cargo:rustc-env declarations for build-script values. For an explicitly approved non-secret variable, configure forward_env on the submitter and accept_env on the peer. Never-list names remain forbidden; never automatically forward learned names or secrets.",
        ),
        SandboxPathInOutput => (
            Retry,
            "A remote output contained a sandbox path and was rejected to preserve local paths.",
            "Check generated source and embedded CARGO_MANIFEST_DIR/OUT_DIR paths. Use runtime or portable relative paths where valid; keep path-dependent artifacts local rather than rewriting binaries or disabling validation.",
        ),
    };
    Guidance {
        kind,
        explanation,
        next_step,
    }
}

#[derive(Debug)]
pub struct LocalDecision {
    pub reason: String,
    pub count: u64,
    pub guidance: Guidance,
}

impl LocalDecision {
    pub fn line(&self) -> String {
        format!(
            "{} {} · {}: {} Next: {}",
            self.reason,
            self.count,
            self.guidance.kind.label(),
            self.guidance.explanation,
            self.guidance.next_step,
        )
    }
}

const REASONS: [LocalReason; 18] = [
    LocalReason::NotEligible,
    LocalReason::NoPeer,
    LocalReason::PeersBusy,
    LocalReason::UnknownDependency,
    LocalReason::TooLarge,
    LocalReason::LocalOnlyPath,
    LocalReason::RemoteFailed,
    LocalReason::RemoteCompileErrorRetry,
    LocalReason::EnvDependency,
    LocalReason::LocalSlotFree,
    LocalReason::SandboxPathInOutput,
    LocalReason::Incremental,
    LocalReason::TestHarness,
    LocalReason::Linking,
    LocalReason::NonRustcDriver,
    LocalReason::NativeCpu,
    LocalReason::CustomTarget,
    LocalReason::UnsupportedInvocation,
];

/// A session breakdown can explain the aggregate, never an individual history row.
fn dependency_guidance(counters: &[(String, u64)], total: u64) -> Guidance {
    let count = |name: &str| {
        counters
            .iter()
            .find(|(k, _)| k == name)
            .map_or(0, |(_, n)| *n)
    };
    match (
        count("unknown_dep.not_recorded"),
        count("unknown_dep.changed"),
    ) {
        (0, n) if n == total => Guidance {
            kind: DecisionKind::Blocked,
            explanation: "A recorded dependency failed validation. The file may have changed, disappeared or become unreadable.",
            next_step: "Check the artifact path in node.log for other builds writing to the same directory. Rebuild through crabfarm with a fresh --target-dir and reuse it for routed builds only.",
        },
        (n, 0) if n == total => Guidance {
            kind: DecisionKind::Blocked,
            explanation: "A dependency has no current record. This can happen after eviction or a build that bypassed the node.",
            next_step: "Run crabfarm doctor in the project, check wrapper routing and rebuild the affected dependencies through crabfarm with fresh Cargo outputs.",
        },
        _ => for_reason(LocalReason::UnknownDependency),
    }
}

/// Rank positive local.* counters by count, then name. Never infer absent history.
/// Unknown future reasons stay visible without inventing a remedy.
pub fn ranked(counters: &[(String, u64)]) -> Vec<LocalDecision> {
    let mut decisions = counters
        .iter()
        .filter_map(|(key, count)| {
            let reason = key.strip_prefix("local.")?;
            if *count == 0 {
                return None;
            }
            let guidance = REASONS
                .iter()
                .find(|r| format!("{r:?}") == reason)
                .map(|r| match r {
                    LocalReason::UnknownDependency => dependency_guidance(counters, *count),
                    _ => for_reason(*r),
                })
                .unwrap_or(Guidance {
                    kind: DecisionKind::Unclassified,
                    explanation: "This node reports a reason this client does not recognize.",
                    next_step: "Use a matching crabfarm client/node version for its explanation.",
                });
            Some(LocalDecision {
                reason: reason
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(64)
                    .collect(),
                count: *count,
                guidance,
            })
        })
        .collect::<Vec<_>>();
    let strict = counters
        .iter()
        .find(|(key, _)| key == "proc_macro_strict_local")
        .map_or(0, |(_, count)| *count);
    if let Some(generic) = decisions
        .iter_mut()
        .find(|d| d.reason == "NotEligible" && d.guidance.kind == DecisionKind::Blocked)
    {
        // Strict decisions are a subset of NotEligible, never additional jobs.
        let count = strict.min(generic.count);
        generic.count -= count;
        if count != 0 {
            decisions.push(LocalDecision {
                reason: "StrictProcMacro".into(),
                count,
                guidance: Guidance {
                    kind: DecisionKind::Intentional,
                    explanation: "Strict proc-macro policy keeps consumers local and disables result reuse because native macro inputs are unverified.",
                    next_step: "Preserve the selected safeguard. Declared macro inputs alone do not prove complete native file-access coverage.",
                },
            });
        }
    }
    decisions.retain(|d| d.count != 0);
    decisions.sort_unstable_by(|a, b| b.count.cmp(&a.count).then_with(|| a.reason.cmp(&b.reason)));
    decisions
}

pub fn format(counters: &[(String, u64)]) -> String {
    let mut text = String::new();
    let decisions = ranked(counters);
    if !decisions.is_empty() {
        text.push_str("Local decisions, largest first:\n");
        for decision in decisions {
            let _ = writeln!(text, "  {}", decision.line());
        }
    }
    let _ = writeln!(text, "{COVERAGE_NOTE}");
    text
}

#[cfg(test)]
mod tests;
