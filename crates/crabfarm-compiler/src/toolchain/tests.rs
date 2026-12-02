use super::*;

#[test]
fn shutdown_joins_workers_and_closes_install_admission() {
    let dir = tempfile::tempdir().unwrap();
    let registry = Toolchains::with_installed(dir.path(), true, Vec::new());
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = done.clone();
    registry
        .inner
        .workers
        .lock()
        .unwrap()
        .push(std::thread::spawn(move || {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }));
    registry.shutdown();
    assert!(done.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        registry
            .resolve(
                &parse_version_verbose(STABLE).unwrap(),
                "x86_64-pc-windows-msvc"
            )
            .is_none()
    );
    assert!(!registry.is_installing());
}

const STABLE: &str = "rustc 1.100.0 (0ef1bc386 2026-11-09)\nbinary: rustc\ncommit-hash: 0ef1bc386059596dada8fb65b50425aab2ea637a\ncommit-date: 2026-11-09\nhost: x86_64-pc-windows-msvc\nrelease: 1.100.0\nLLVM version: 23.1.5\n";
const BETA: &str = "rustc 1.101.0-beta.3 (aaaabbbb1 2026-11-12)\r\nbinary: rustc\r\ncommit-hash: aaaabbbb1111222233334444555566667777888\r\ncommit-date: 2026-11-12\r\nhost: aarch64-apple-darwin\r\nrelease: 1.101.0-beta.3\r\nLLVM version: 23.1.6\r\n";
const NIGHTLY: &str = "rustc 1.102.0-nightly (ccccdddd2 2026-12-31)\nbinary: rustc\ncommit-hash: ccccdddd2222333344445555666677778888999\ncommit-date: 2026-12-31\nhost: x86_64-unknown-linux-gnu\nrelease: 1.102.0-nightly\nLLVM version: 23.1.7\n";

#[test]
fn parses_stable_beta_nightly() {
    let s = parse_version_verbose(STABLE).unwrap();
    assert_eq!(s.release, "1.100.0");
    assert_eq!(s.commit_hash, "0ef1bc386059596dada8fb65b50425aab2ea637a");
    assert_eq!(s.commit_date, "2026-11-09");
    assert_eq!(s.host, "x86_64-pc-windows-msvc");
    let b = parse_version_verbose(BETA).unwrap();
    assert_eq!(b.release, "1.101.0-beta.3");
    assert_eq!(b.host, "aarch64-apple-darwin");
    let n = parse_version_verbose(NIGHTLY).unwrap();
    assert_eq!(n.release, "1.102.0-nightly");
}

#[test]
fn rejects_incomplete_or_unknown_hash() {
    assert!(parse_version_verbose("release: 1.0.0\nhost: x\n").is_err());
    assert!(parse_version_verbose("release: 1.0.0\ncommit-hash: unknown\nhost: x\n").is_err());
    assert!(parse_version_verbose("").is_err());
}

#[test]
fn install_specs() {
    assert_eq!(
        Toolchains::install_spec(&parse_version_verbose(STABLE).unwrap()),
        "1.100.0"
    );
    assert_eq!(
        Toolchains::install_spec(&parse_version_verbose(BETA).unwrap()),
        "1.101.0-beta.3"
    );
    // Year end rolls over: commit date + 1 day.
    assert_eq!(
        Toolchains::install_spec(&parse_version_verbose(NIGHTLY).unwrap()),
        "nightly-2027-01-01"
    );
}

#[test]
fn next_day_edges() {
    assert_eq!(next_day("2026-11-09").as_deref(), Some("2026-11-10"));
    assert_eq!(next_day("2026-11-30").as_deref(), Some("2026-12-01"));
    assert_eq!(next_day("2028-02-28").as_deref(), Some("2028-02-29"));
    assert_eq!(next_day("2028-02-29").as_deref(), Some("2028-03-01"));
    assert_eq!(next_day("2027-02-28").as_deref(), Some("2027-03-01"));
    assert_eq!(next_day("garbage"), None);
    assert_eq!(next_day("2026-13-01"), None);
}

#[test]
fn toolchain_list_parsing() {
    let out = "stable-x86_64-pc-windows-msvc (default)\n1.95.0-x86_64-pc-windows-msvc\nnightly-2026-11-01-x86_64-pc-windows-msvc (active)\n";
    assert_eq!(
        parse_toolchain_list(out),
        vec![
            "stable-x86_64-pc-windows-msvc",
            "1.95.0-x86_64-pc-windows-msvc",
            "nightly-2026-11-01-x86_64-pc-windows-msvc"
        ]
    );
    assert!(parse_toolchain_list("no installed toolchains\n").is_empty());
}

fn fake(release: &str, hash: &str, targets: &[&str]) -> Installed {
    Installed {
        id: ToolchainId {
            release: release.into(),
            commit_hash: hash.into(),
            commit_date: "2026-11-09".into(),
            host: "h".into(),
        },
        name: release.into(),
        rustc: PathBuf::from("rustc"),
        targets: targets.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn resolve_matches_compiler_and_target_without_install() {
    let d = tempfile::tempdir().unwrap();
    let tc = Toolchains::with_installed(d.path(), false, vec![fake("1.100.0", "abc", &["h"])]);
    let want = ToolchainId {
        release: "1.100.0".into(),
        commit_hash: "abc".into(),
        commit_date: String::new(),
        host: "other".into(),
    };
    assert!(
        tc.resolve(&want, "h").is_some(),
        "host of the id may differ"
    );
    assert!(
        tc.resolve(&want, "wasm32").is_none(),
        "missing target, auto_install off"
    );
    let other = ToolchainId {
        commit_hash: "zzz".into(),
        ..want
    };
    assert!(
        tc.resolve(&other, "h").is_none(),
        "same release, other commit"
    );
    assert!(!tc.is_installing());
}

const HASH: &str = "0ef1bc386059596dada8fb65b50425aab2ea637a";

fn wanted(release: &str, hash: &str, date: &str) -> ToolchainId {
    ToolchainId {
        release: release.into(),
        commit_hash: hash.into(),
        commit_date: date.into(),
        host: "h".into(),
    }
}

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

#[test]
fn invalid_request_never_starts_an_install() {
    let d = tempfile::tempdir().unwrap();
    let tc = Toolchains::with_installed(d.path(), true, vec![]);
    // `--bogus-flag` would be a rustup argument on unvalidated code.
    assert!(
        tc.resolve(&wanted("--bogus-flag", HASH, "2026-11-09"), "h")
            .is_none()
    );
    assert!(
        !tc.is_installing(),
        "an invalid release must not start rustup"
    );
    assert!(
        tc.resolve(&wanted("9.99.9", HASH, "2026-11-09"), "--bogus-flag")
            .is_none()
    );
    assert!(
        !tc.is_installing(),
        "an invalid target must not start rustup"
    );
    assert!(
        tc.resolve(&wanted("9.99.9", "deadbeef", "2026-11-09"), "h")
            .is_none()
    );
    assert!(
        !tc.is_installing(),
        "an invalid commit hash must not start rustup"
    );
}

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
fn failed_set_is_bounded_lru() {
    let mut f = FailedSet::default();
    let k = |i: usize| (format!("spec{i}"), "t".to_string());
    for i in 0..FAILED_CAP {
        f.insert(k(i));
    }
    assert!(f.contains(&k(0)), "refreshes entry 0");
    f.insert(k(1000));
    assert_eq!(f.order.len(), FAILED_CAP);
    assert!(f.contains(&k(0)), "recently used survives");
    assert!(!f.contains(&k(1)), "least recently used is evicted");
    for i in 2000..2500 {
        f.insert(k(i));
    }
    assert_eq!(f.order.len(), FAILED_CAP);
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

#[test]
fn scan_lists_active_toolchain() {
    // Read-only against the machine's real rustup.
    let d = tempfile::tempdir().unwrap();
    let tc = Toolchains::scan(d.path(), false).unwrap();
    let active = query(Path::new("rustc")).unwrap();
    let list = tc.list();
    let hit = list
        .iter()
        .find(|t| t.id.same_compiler(&active))
        .expect("active toolchain not listed");
    assert!(hit.rustc.is_file());
    assert!(
        hit.targets.contains(&active.host),
        "host target missing: {:?}",
        hit.targets
    );
    assert!(tc.resolve(&active, &active.host).is_some());
    // CF-28 R2: only built-in target names may use the compile cache.
    assert!(tc.is_builtin_target(&active, &active.host));
    assert!(tc.is_builtin_target(&active, &active.host), "cached ask");
    assert!(!tc.is_builtin_target(&active, "custom-target.json"));
    assert!(!tc.is_builtin_target(&active, "my-own-target"));
    let mut other = active.clone();
    other.commit_hash = "0".repeat(40);
    assert!(!tc.is_builtin_target(&other, &active.host), "not installed");
    // Second scan is served from the cache file and agrees.
    assert!(d.path().join("toolchains.toml").is_file());
    let again = Toolchains::scan(d.path(), false).unwrap();
    assert_eq!(again.list().len(), list.len());
}
