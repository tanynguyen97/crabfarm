//! Read-only macOS worker and Windows cross-link setup diagnostics.

use super::{Facts, Finding, Level, f};
use crate::toolchain;

const TARGET: &str = "x86_64-pc-windows-msvc";
const GUIDE: &str = "https://github.com/tanynguyen97/crabfarm/blob/main/docs/MACOS.md";

/// Executables discoverable on the current process's PATH, not a build guarantee.
#[derive(Default)]
pub struct MacSetup {
    pub clang_cl: bool,
    pub lld_link: bool,
    pub llvm_rc: bool,
    pub cargo_xwin: bool,
}

impl MacSetup {
    pub(super) fn gather(found: impl Fn(&str) -> bool) -> Self {
        Self {
            clang_cl: found("clang-cl"),
            lld_link: found("lld-link"),
            llvm_rc: found("llvm-rc"),
            cargo_xwin: found("cargo-xwin"),
        }
    }
}

fn worker(facts: &Facts) -> Finding {
    let Some(node) = &facts.node else {
        return f(Level::Note, "Cannot check advertised Rust compilers and targets while the node does not answer.")
            .hint("Start the node and run Doctor again. A Mac worker serving Windows jobs needs the same Rust release and commit plus the requested target on its native compiler.");
    };
    let mut saw_windows_compiler = false;
    let mut needs_target = None;
    for (_, peer) in &node.peers {
        let Some(peer) = peer.as_ref().filter(|peer| peer.host_triple == TARGET) else {
            continue;
        };
        for (requested, targets) in peer.toolchains.iter().zip(&peer.targets) {
            if requested.host != peer.host_triple
                || !targets.iter().any(|target| target == TARGET)
                || toolchain::validate_request(requested, TARGET).is_err()
            {
                continue;
            }
            saw_windows_compiler = true;
            for (local, targets) in node.local.toolchains.iter().zip(&node.local.targets) {
                if local.host != node.local.host_triple || !local.same_compiler(requested) {
                    continue;
                }
                if toolchain::supports_target(local, targets, requested, TARGET) {
                    return f(Level::Ok, format!("This Mac's advertised compiler can serve {TARGET} Rust libraries/metadata for a Windows peer."))
                        .hint("Mixed-OS delegation is experimental; other eligibility rules still apply. Use Machines > Test remote to verify a compile.");
                }
                needs_target = Some(local);
            }
        }
    }
    if let Some(compiler) = needs_target {
        // Stable releases have unambiguous rustup names. Custom/beta/nightly
        // installation names cannot be recovered from the advertised identity.
        let install = if toolchain::valid_release(&compiler.release)
            && !compiler.release.contains('-')
            && toolchain::valid_target(&compiler.host)
        {
            format!(
                "rustup target add --toolchain {}-{} {TARGET}",
                compiler.release, compiler.host
            )
        } else {
            format!("rustup target add --toolchain <matching-native-toolchain> {TARGET}")
        };
        return f(Level::Note, format!("A matching Rust compiler is advertised, but its {TARGET} target is missing."))
            .hint(format!("For Windows work, run `{install}`, restart the Mac node, then run Doctor again. This is optional for native Mac builds."));
    }
    if saw_windows_compiler {
        f(Level::Note, "No matching Rust release and commit is advertised on this Mac for the online Windows peers.")
            .hint("For Windows work, compare rustc -vV and Doctor's toolchain dump on both machines; install the matching native Mac compiler and Windows target, then restart the node.")
    } else {
        f(Level::Note, "No online Windows x64 peer advertises a compiler/target pair to compare with this Mac.")
            .hint("For Windows work, bring the Windows node online and run Doctor again; compare the same Rust release, commit and requested target on both machines.")
    }
}

pub(super) fn diagnose(facts: &Facts, tools: &MacSetup) -> Vec<Finding> {
    let mut out = vec![
        f(Level::Note, "Mac worker setup: LLVM, LLD and cargo-xwin are not required for serving Windows Rust library/metadata jobs.")
            .hint(format!("The matching native Rust compiler needs the Windows target. Final linking and test execution stay on the submitting machine. Guide: {GUIDE}")),
        worker(facts),
    ];
    let missing: Vec<_> = [
        ("clang-cl", tools.clang_cl),
        ("lld-link", tools.lld_link),
        ("llvm-rc", tools.llvm_rc),
        ("cargo-xwin", tools.cargo_xwin),
    ]
    .into_iter()
    .filter_map(|(name, found)| (!found).then_some(name))
    .collect();
    if missing.is_empty() {
        out.push(f(Level::Ok, "Optional Mac-to-Windows build tools found on PATH: clang-cl, lld-link, llvm-rc, cargo-xwin.")
            .hint(format!("Discovery does not verify a build or the CRT/SDK. To submit a Windows build here: `crabfarm cargo xwin build --release --target {TARGET}`. cargo-xwin downloads the CRT/SDK on first use. The Mac performs the final link; running Windows tests needs Wine or Windows.")));
    } else {
        let mut steps = Vec::new();
        if !tools.clang_cl || !tools.lld_link || !tools.llvm_rc {
            steps.push("`brew install llvm lld` (LLVM 23 supplies lld-link through the separate lld formula); in your build shell: export PATH=\"$(brew --prefix llvm)/bin:$(brew --prefix lld)/bin:$PATH\"");
        }
        if !tools.cargo_xwin {
            steps.push("`cargo install cargo-xwin --locked`");
        }
        out.push(f(Level::Note, format!("Optional Mac-to-Windows build tools missing from PATH: {}.", missing.join(", ")))
            .hint(format!("Only needed to submit Windows builds from this Mac. Install manually: {}. Then follow {GUIDE} for target setup and a local link check. Doctor only inspects this process's PATH; terminals and the companion may see different tools.", steps.join("; "))));
    }
    out
}
