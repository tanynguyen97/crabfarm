//! `crabfarm js`: the local, pinned esbuild transform (DESIGN section 17).

use super::cli::JsCmd;
use crabfarm_compiler::esbuild::{
    Limits, Loader, Outcome, Target, TimedOut, Transform, TrustedTool, identify, transform,
};
use std::path::Path;
use std::time::Duration;

/// Exit status of a usage, identity, input or I/O error.
const EXIT_ERROR: i32 = 2;
/// Exit status of a tool that did not finish in time and was killed.
const EXIT_TIMEOUT: i32 = 3;

pub(super) fn run(cmd: JsCmd) -> anyhow::Result<i32> {
    // Every failure of this command family is reported here, with a status of
    // its own: 1 is left to esbuild's own failure.
    Ok(match run_inner(cmd) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("crabfarm: {e:#}");
            if e.downcast_ref::<TimedOut>().is_some() {
                EXIT_TIMEOUT
            } else {
                EXIT_ERROR
            }
        }
    })
}

fn run_inner(cmd: JsCmd) -> anyhow::Result<i32> {
    match cmd {
        JsCmd::Pin { esbuild } => {
            let id = identify(&std::path::absolute(esbuild)?)?;
            println!("version={}", id.version);
            println!("blake3={}", id.blake3);
            eprintln!(
                "crabfarm: this records the binary as it is on disk now; pin only a binary you already trust"
            );
            Ok(0)
        }
        JsCmd::Transform {
            esbuild,
            esbuild_version,
            esbuild_blake3,
            loader,
            target,
            sourcemap,
            out,
            timeout_secs,
            source,
        } => {
            let tool = TrustedTool::new(
                &std::path::absolute(esbuild)?,
                &esbuild_version,
                &esbuild_blake3,
            )?;
            let request = Transform {
                source: &source,
                loader: Loader::parse(&loader).expect("clap restricts the loader"),
                target: Target::parse(&target)?,
                inline_sourcemap: sourcemap.is_some(),
                output: &out,
            };
            let limits = Limits {
                timeout: Duration::from_secs(timeout_secs),
                ..Limits::default()
            };
            Ok(report(transform(&tool, &request, &limits)?, &out))
        }
    }
}

fn report(outcome: Outcome, out: &Path) -> i32 {
    match outcome {
        Outcome::Published { bytes, diagnostics } => {
            eprint!("{diagnostics}");
            println!("published {} ({bytes} bytes)", out.display());
            0
        }
        Outcome::ToolFailed { code, diagnostics } => {
            eprint!("{diagnostics}");
            // esbuild's own status; a signal death or an impossible 0 becomes 1.
            code.filter(|c| *c != 0).unwrap_or(1)
        }
    }
}
