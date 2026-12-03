use super::super::tests::{HASH, wanted};
use super::*;

#[test]
fn release_validation() {
    for ok in ["1.100.0", "1.101.0-beta.3", "1.102.0-nightly", "0.0.0"] {
        assert!(valid_release(ok), "{ok}");
    }
    for bad in [
        "",
        "-1.0.0",
        "--help",
        "1.100",
        "1.100.0.1",
        "1.100.0-beta",
        "1.100.0-beta.",
        "1.100.0-rc.1",
        "stable",
        "nightly",
        "1.100.0 --x",
        "1.100.0-nightly.1",
        "a.b.c",
        "1.100.0\n",
    ] {
        assert!(!valid_release(bad), "{bad:?}");
    }
}

#[test]
fn date_validation() {
    assert!(valid_commit_date("2026-11-09"));
    assert!(valid_commit_date("2028-02-29"));
    for bad in [
        "",
        "2027-02-29",
        "2026-13-01",
        "2026-00-10",
        "2026-11-31",
        "2026-1-09",
        "26-11-09",
        "-026-11-09",
        "2026-11-09x",
        "2026/11/09",
        "1999-01-01",
    ] {
        assert!(!valid_commit_date(bad), "{bad:?}");
    }
}

#[test]
fn hash_and_target_validation() {
    assert!(valid_commit_hash(HASH));
    assert!(!valid_commit_hash(&HASH.to_uppercase()));
    assert!(!valid_commit_hash(&HASH[..39]));
    assert!(!valid_commit_hash(&format!("{HASH}0")));
    assert!(!valid_commit_hash(&format!("{}g", &HASH[..39])));
    assert!(valid_target("x86_64-pc-windows-msvc"));
    assert!(valid_target("wasm32-unknown-unknown"));
    for bad in ["", "-v", "--help", "a b", "a/b", "a;b", &"x".repeat(65)] {
        assert!(!valid_target(bad), "{bad:?}");
    }
    assert!(validate_request(&wanted("1.100.0", HASH, "2026-11-09"), "h").is_ok());
    assert!(validate_request(&wanted("-v", HASH, "2026-11-09"), "h").is_err());
    assert!(validate_request(&wanted("1.100.0", HASH, "x"), "h").is_err());
    assert!(validate_request(&wanted("1.100.0", "abc", "2026-11-09"), "h").is_err());
    assert!(validate_request(&wanted("1.100.0", HASH, "2026-11-09"), "--bad").is_err());
}
