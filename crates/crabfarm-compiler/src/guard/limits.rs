//! Input size limits and case/Unicode sandbox collision checks.

use crate::proto::{ClientPath, JobSpec};

/// Per-job caps, checked before anything is written (CF-8).
pub const MAX_INPUT_FILES: usize = 100_000;
pub const MAX_DIRS: usize = 10_000;
pub const MAX_MATERIALIZED_BYTES: u64 = crate::inputs::MAX_TOTAL;

/// Unicode combining marks (the blocks canonical decompositions use). Not a
/// complete table on purpose: see [`fold_component`].
fn is_combining(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A
        | 0x064B..=0x065F | 0x0900..=0x0903 | 0x093A..=0x094F | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0x3099..=0x309A | 0xFE20..=0xFE2F)
}

/// What a path component is called on a file system that ignores case and
/// Unicode normalization (Windows, default macOS): two names that can be the
/// same file there have the same result.
///
/// Case is folded with `to_lowercase`. Normalization (NFC/NFD) cannot be
/// computed without the Unicode tables, and no crate that has them is in the
/// tree, so the rule is conservative instead (fail closed): a name with any
/// non-ASCII character or combining mark is reduced to its ASCII skeleton,
/// that is the name without those characters and without an ASCII letter that a
/// combining mark follows. A composed `\u{e9}` and a decomposed `e\u{301}` both
/// reduce to the same thing, as does every other pair of canonically equivalent
/// names; names that merely look alike after that (`\u{e9}.rs` and `\u{e8}.rs`)
/// are reported as colliding too. The price is a refused job (it runs on the
/// submitter) in a rare case, never a silent overwrite. Known gap: the two
/// ASCII punctuation characters that have canonical equivalents outside
/// ASCII (`;` is equivalent to U+037E, `` ` `` to U+1FEF).
fn fold_component(c: &str) -> String {
    let lower = c.to_lowercase();
    if lower.is_ascii() {
        return lower;
    }
    let mut skeleton = String::new();
    for ch in lower.chars() {
        if is_combining(ch) {
            if skeleton.ends_with(|b: char| b.is_ascii_alphabetic()) {
                skeleton.pop();
            }
        } else if ch.is_ascii() {
            skeleton.push(ch);
        }
    }
    // The marker keeps a skeleton apart from an ASCII name with the same text.
    format!("\u{1}{skeleton}")
}

pub(crate) fn collision_key(p: &ClientPath, case_insensitive: bool) -> String {
    let parts = p.path.split(['/', '\\']).filter(|c| !c.is_empty());
    let mut key = format!("{:?}", p.style);
    for c in parts {
        key.push('\0');
        if case_insensitive {
            key.push_str(&fold_component(c));
        } else {
            key.push_str(c);
        }
    }
    key
}

/// Refuse a job in which two inputs with different content would land on the
/// same file in the sandbox (CF-19): the second write would silently replace
/// the first. On a case-insensitive sandbox file system, names that differ only
/// in case or in Unicode normalization count as the same file; two inputs with
/// the same content under such names are harmless and accepted.
pub fn check_collisions(spec: &JobSpec, case_insensitive: bool) -> Result<(), String> {
    let mut seen: std::collections::HashMap<String, &crate::proto::BlobHash> =
        std::collections::HashMap::with_capacity(spec.inputs.len());
    for i in &spec.inputs {
        if let Some(h) = seen.insert(collision_key(&i.path, case_insensitive), &i.hash)
            && *h != i.hash
        {
            return Err("two inputs with different content map to the same file".into());
        }
    }
    Ok(())
}

/// Caps on the declared inputs and directories.
pub fn check_caps(spec: &JobSpec) -> Result<(), String> {
    if spec.inputs.len() > MAX_INPUT_FILES {
        return Err(format!(
            "job has {} input files (limit {MAX_INPUT_FILES})",
            spec.inputs.len()
        ));
    }
    if spec.dirs.len() > MAX_DIRS {
        return Err(format!(
            "job has {} directories (limit {MAX_DIRS})",
            spec.dirs.len()
        ));
    }
    let total = spec
        .inputs
        .iter()
        .fold(0u64, |a, i| a.saturating_add(i.size));
    if total > MAX_MATERIALIZED_BYTES {
        return Err(format!(
            "job inputs are {total} bytes (limit {MAX_MATERIALIZED_BYTES})"
        ));
    }
    Ok(())
}
