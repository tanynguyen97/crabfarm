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

pub(super) fn fake(release: &str, hash: &str, targets: &[&str]) -> Installed {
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
fn resolving_a_target_considers_every_matching_installation() {
    let dir = tempfile::tempdir().unwrap();
    let first = fake("1.0.0", "hash", &["other"]);
    let second = fake("1.0.0", "hash", &["wanted"]);
    let id = first.id.clone();
    let toolchains = Toolchains::with_installed(dir.path(), false, vec![first, second]);
    assert!(toolchains.resolve(&id, "wanted").is_some());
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

#[test]
fn resolve_uses_the_installation_with_the_requested_cross_target() {
    let dir = tempfile::tempdir().unwrap();
    let target = "x86_64-pc-windows-msvc";
    let mut first = fake("1.100.0", "abc", &["aarch64-apple-darwin"]);
    first.name = "first".into();
    let mut second = fake("1.100.0", "abc", &["aarch64-apple-darwin", target]);
    second.name = "second".into();
    let mut want = first.id.clone();
    want.host = target.into();
    let tc = Toolchains::with_installed(dir.path(), false, vec![first, second]);
    assert_eq!(
        tc.resolve(&want, target).map(|t| t.name).as_deref(),
        Some("second")
    );
}

pub(super) const HASH: &str = "0ef1bc386059596dada8fb65b50425aab2ea637a";

pub(super) fn wanted(release: &str, hash: &str, date: &str) -> ToolchainId {
    ToolchainId {
        release: release.into(),
        commit_hash: hash.into(),
        commit_date: date.into(),
        host: "h".into(),
    }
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
