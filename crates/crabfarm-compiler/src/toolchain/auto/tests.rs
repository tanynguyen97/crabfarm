use super::super::{
    Toolchains,
    tests::{HASH, fake, wanted},
};
use super::*;

#[test]
fn auto_install_cap_blocks_new_toolchains() {
    let d = tempfile::tempdir().unwrap();
    let mut a = fake("1.90.0", "abc", &["h"]);
    a.name = "1.90.0-h".into();
    let mut b = fake("1.91.0", "abd", &["h"]);
    b.name = "1.91.0-h".into();
    write_auto(
        d.path(),
        &[
            "1.90.0-h".to_string(),
            "1.91.0-h".to_string(),
            "gone-h".to_string(),
        ],
    )
    .unwrap();
    let tc = Toolchains::with_installed_cap(d.path(), true, 2, vec![a, b]);
    // The entry for a toolchain that no longer exists does not count.
    assert_eq!(tc.auto_installed(), vec!["1.90.0-h", "1.91.0-h"]);
    let new = wanted("9.99.9", HASH, "2026-11-09");
    assert!(tc.resolve(&new, "h").is_none());
    assert!(
        !tc.is_installing(),
        "cap reached: no new toolchain may be installed"
    );
    // Cap 0 disables toolchain auto installs entirely.
    let tc0 = Toolchains::with_installed_cap(d.path(), true, 0, vec![]);
    assert!(tc0.resolve(&new, "h").is_none());
    assert!(!tc0.is_installing());
}

#[test]
fn only_newly_added_toolchains_are_removable() {
    let before = vec!["stable-h".to_string(), "nightly-2026-11-01-h".to_string()];
    let mut n = fake("1.1.1", "x", &[]);
    n.name = "nightly-2026-11-10-h".into();
    let mut s = fake("1.1.1", "y", &[]);
    s.name = "stable-h".into();
    assert_eq!(newly_added(&before, &[s, n]), vec!["nightly-2026-11-10-h"]);
}
