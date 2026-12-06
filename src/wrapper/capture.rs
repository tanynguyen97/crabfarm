//! Local diagnostic capture and duplicate artifact-notice suppression.

use super::local_command_with_policy;
use crate::rewrite;
use std::collections::HashSet;
use std::io::Write;
use std::process::Stdio;

/// Identity of an artifact notice that survives path rewriting: its emit kind
/// and the file name (one file per kind exists per job).
pub(super) fn notice_key(file: &str, emit: &str) -> (String, String) {
    let name = file.rsplit(['\\', '/']).next().unwrap_or(file);
    (name.to_string(), emit.to_string())
}

/// True for a line that announces an artifact in `skip`.
pub(super) fn is_skipped_notice(line: &str, skip: &HashSet<(String, String)>) -> bool {
    rewrite::artifact(line).is_some_and(|(f, e)| skip.contains(&notice_key(&f, &e)))
}

/// Everything rustc printed, kept while it is passed on.
pub(super) struct Tee {
    pub(super) lines: Vec<(bool, String)>,
    pub(super) bytes: usize,
    /// Every line was valid text and the total stayed within the cache's limit.
    pub(super) valid: bool,
}

/// Pass the lines of one of rustc's streams on, byte for byte and one write
/// per line, and keep them in `tee`. Artifact notices in `skip` are dropped.
#[cfg(test)]
pub(super) fn pump(
    reader: impl std::io::BufRead,
    stdout: bool,
    skip: &HashSet<(String, String)>,
    tee: &std::sync::Mutex<Tee>,
) {
    pump_rewriting(reader, stdout, skip, tee, &rewrite::Rewriter::default());
}

fn pump_rewriting(
    mut reader: impl std::io::BufRead,
    stdout: bool,
    skip: &HashSet<(String, String)>,
    tee: &std::sync::Mutex<Tee>,
    rewriter: &rewrite::Rewriter,
) {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let valid_utf8 = std::str::from_utf8(&buf).is_ok();
        let original = String::from_utf8_lossy(&buf);
        let rewritten = rewriter.stderr_line(original.trim_end_matches(['\r', '\n']));
        if rewritten != original.trim_end_matches(['\r', '\n']) {
            buf = rewritten.into_bytes();
            buf.push(b'\n');
        }
        let text = String::from_utf8_lossy(&buf);
        let line = text.trim_end_matches(['\r', '\n']);
        let skipped = !skip.is_empty() && is_skipped_notice(line, skip);
        {
            let mut t = tee.lock().unwrap_or_else(|e| e.into_inner());
            t.bytes += buf.len();
            if t.bytes > crate::ccache::MAX_LINES_BYTES || !valid_utf8 {
                t.valid = false;
            } else if t.valid {
                t.lines.push((stdout, line.to_string()));
            }
        }
        // Kept for the cache either way: a run replayed from it prints every
        // notice, as a whole run does.
        if skipped {
            continue;
        }
        if stdout {
            let mut o = std::io::stdout().lock();
            let _ = o.write_all(&buf);
            let _ = o.flush();
        } else {
            let _ = std::io::stderr().lock().write_all(&buf);
        }
    }
}

/// Run rustc locally and pass its output on as it comes, like inherited
/// stdio would, while keeping it for the compile cache. Artifact notices cargo
/// already got from the remote attempt (`skip`) are dropped: cargo must see
/// each notice once, a repeated metadata notice would release dependents
/// twice; the capture still holds them. The capture is `None` when the output
/// cannot be replayed exactly (not text, too long).
pub(super) fn run_local_capturing_with_policy(
    rustc: &str,
    args: &[String],
    skip: &HashSet<(String, String)>,
    policy: Option<super::LocalCachePolicy>,
) -> (i32, Option<crate::proto::LocalCapture>) {
    let rewriter = rewrite::Rewriter::new(
        policy.as_ref().map_or_else(Vec::new, |(_, roots)| {
            roots
                .iter()
                .map(|(physical, logical)| (logical.path.clone(), physical.path.clone()))
                .collect()
        }),
        cfg!(windows),
    );
    let mut cmd = local_command_with_policy(rustc, args, policy.as_ref());
    let mut child = match cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("crabfarm: could not run {rustc}: {e}");
            return (1, None);
        }
    };
    let tee = std::sync::Mutex::new(Tee {
        lines: Vec::new(),
        bytes: 0,
        valid: true,
    });
    std::thread::scope(|sc| {
        if let Some(out) = child.stdout.take() {
            let tee = &tee;
            let rewriter = &rewriter;
            sc.spawn(move || {
                pump_rewriting(
                    std::io::BufReader::new(out),
                    true,
                    &HashSet::new(),
                    tee,
                    rewriter,
                )
            });
        }
        if let Some(err) = child.stderr.take() {
            pump_rewriting(std::io::BufReader::new(err), false, skip, &tee, &rewriter);
        }
    });
    let code = match child.wait() {
        Ok(s) => s.code().unwrap_or(1),
        Err(_) => 1,
    };
    if let Some((candidate, _)) = policy {
        let expanded = crate::rustc_args::expand_argfiles(args).unwrap_or_default();
        let dep = super::environment::dep_info_file(&candidate, &expanded);
        if let Ok(text) = std::fs::read_to_string(&dep) {
            let rendered = rewriter.dep_info(&text);
            if rendered != text && std::fs::write(&dep, rendered).is_err() {
                return (1, None);
            }
        }
    }
    let t = tee.into_inner().unwrap_or_else(|e| e.into_inner());
    let capture = t
        .valid
        .then_some(crate::proto::LocalCapture { lines: t.lines });
    (code, capture)
}

pub(super) fn write_line(stdout: bool, line: &str) {
    // One write per line so lines of parallel wrappers never interleave inside a line.
    let mut buf = Vec::with_capacity(line.len() + 1);
    buf.extend_from_slice(line.as_bytes());
    buf.push(b'\n');
    if stdout {
        let _ = std::io::stdout().lock().write_all(&buf);
        let _ = std::io::stdout().flush();
    } else {
        let _ = std::io::stderr().lock().write_all(&buf);
    }
}
