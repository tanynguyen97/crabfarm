//! Peer-supplied toolchain and target validation.

use crate::proto::ToolchainId;

// ---- validation of peer-controlled specs ----

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `^\d+\.\d+\.\d+(-beta\.\d+|-nightly)?$`
pub fn valid_release(s: &str) -> bool {
    let (core, suffix) = match s.split_once('-') {
        Some((c, rest)) => (c, Some(rest)),
        None => (s, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 || !parts.iter().all(|p| digits(p)) {
        return false;
    }
    match suffix {
        None | Some("nightly") => true,
        Some(r) => r.strip_prefix("beta.").is_some_and(digits),
    }
}

/// `YYYY-MM-DD` and a date that exists.
pub fn valid_commit_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let (ys, ms, ds) = (&s[0..4], &s[5..7], &s[8..10]);
    if !(digits(ys) && digits(ms) && digits(ds)) {
        return false;
    }
    let (Ok(y), Ok(m), Ok(d)) = (ys.parse::<u32>(), ms.parse::<u32>(), ds.parse::<u32>()) else {
        return false;
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    y >= 2000 && (1..=dim).contains(&d)
}

/// 40 lowercase hex characters.
pub fn valid_commit_hash(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `^[A-Za-z0-9_.-]{1,64}$`, not starting with `-` (it becomes a rustup argument).
pub fn valid_target(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Check everything a peer-supplied id and target contribute to a rustup call.
pub fn validate_request(id: &ToolchainId, target: &str) -> Result<(), &'static str> {
    if !valid_release(&id.release) {
        return Err("invalid release");
    }
    if !valid_commit_date(&id.commit_date) {
        return Err("invalid commit date");
    }
    if !valid_commit_hash(&id.commit_hash) {
        return Err("invalid commit hash");
    }
    if !valid_target(target) {
        return Err("invalid target");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
