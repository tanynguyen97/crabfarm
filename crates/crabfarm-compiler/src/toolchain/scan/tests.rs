use super::super::Toolchains;
use super::*;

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
    // Spec edits must never promote a path into built-in cache identity.
    // These queries do not schedule rustup installation.
    let custom = d.path().join("custom.json");
    for contents in [r#"{"arch":"x86_64"}"#, r#"{"arch":"aarch64"}"#] {
        std::fs::write(&custom, contents).unwrap();
        let target = custom.to_str().unwrap();
        assert!(!tc.is_builtin_target(&active, target));
        assert!(tc.installed_for(&active, target).is_none());
        assert!(!super::super::supports_target(
            &hit.id,
            &hit.targets,
            &active,
            target
        ));
    }
    assert!(tc.installed_for(&active, "my-own-target").is_none());
    let mut other = active.clone();
    other.commit_hash = "0".repeat(40);
    assert!(!tc.is_builtin_target(&other, &active.host), "not installed");
    // Second scan is served from the cache file and agrees.
    assert!(d.path().join("toolchains.toml").is_file());
    let again = Toolchains::scan(d.path(), false).unwrap();
    assert_eq!(again.list().len(), list.len());
}

#[test]
fn macos_service_finds_the_users_rustup_without_shell_path() {
    let dir = tempfile::tempdir().unwrap();
    let user_cargo = dir.path().join(".cargo");
    let bin = user_cargo.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("rustup"), b"test executable").unwrap();
    assert_eq!(macos_rustup(Some(&user_cargo)), bin.join("rustup"));
    assert_eq!(macos_rustup(Some(dir.path())), PathBuf::from("rustup"));
}
