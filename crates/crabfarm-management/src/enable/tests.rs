use super::*;

const EXE: &str = if cfg!(windows) {
    r"C:\Users\a\AppData\Local\Programs\crabfarm\crabfarm.exe"
} else {
    "/home/a/.local/bin/crabfarm"
};

fn exe() -> PathBuf {
    PathBuf::from(EXE)
}

fn cfg_in(dir: &Path, text: &str) -> PathBuf {
    let f = dir.join(".cargo/config.toml");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(&f, text).unwrap();
    f
}

fn parsed(f: &Path) -> toml::Table {
    toml::from_str(&std::fs::read_to_string(f).unwrap()).unwrap()
}

#[test]
fn enable_creates_the_file_and_disable_removes_everything() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join(".cargo/config.toml");
    let r = enable_file(&f, &exe(), None, 24, None).unwrap();
    assert_eq!(r.jobs, Some((24, true)));
    let t = parsed(&f);
    assert_eq!(t["build"]["rustc-wrapper"].as_str(), Some(EXE));
    assert_eq!(t["build"]["jobs"].as_integer(), Some(24));
    let r = disable_file(&f).unwrap();
    assert!(r.was_enabled);
    assert_eq!(std::fs::read_to_string(&f).unwrap().trim(), "");
}

#[test]
fn round_trip_keeps_comments_and_other_settings_byte_for_byte() {
    let d = tempfile::tempdir().unwrap();
    let original = "# my project\n[build]\n# keep this\ntarget-dir = \"out\"   # trailing\n\n[net]\nretry = 2\n\n[alias]\nb = \"build\" # short\n";
    let f = cfg_in(d.path(), original);
    enable_file(&f, &exe(), Some(16), 0, None).unwrap();
    let during = std::fs::read_to_string(&f).unwrap();
    for keep in [
        "# my project",
        "# keep this",
        "# trailing",
        "# short",
        "retry = 2",
    ] {
        assert!(during.contains(keep), "lost `{keep}` in:\n{during}");
    }
    assert!(during.contains(EXE));
    disable_file(&f).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), original);
}

/// CF-33: the comment block that closes the last section stays with it.
#[test]
fn closing_comments_stay_above_the_new_tables_and_come_back() {
    let d = tempfile::tempdir().unwrap();
    let original = "[target.x86_64-unknown-linux-gnu]\nlinker = \"clang\"\n\n# Since Rust 1.90, lld is already the default linker.\n# rustflags = [\"-C\", \"link-arg=-fuse-ld=mold\"]\n";
    let f = cfg_in(d.path(), original);
    enable_file(&f, &exe(), Some(8), 0, Some("sccache")).unwrap();
    let during = std::fs::read_to_string(&f).unwrap();
    assert!(
        during.starts_with(original),
        "the old file must come first, unchanged:\n{during}"
    );
    let comment = during.find("# rustflags").unwrap();
    assert!(comment < during.find("[build]").unwrap());
    assert!(comment < during.find("[env]").unwrap());
    assert_eq!(
        parsed(&f)["env"][INNER_WRAPPER_ENV].as_str(),
        Some("sccache")
    );
    disable_file(&f).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), original);
}

#[test]
fn a_new_env_table_also_goes_below_the_closing_comments() {
    let d = tempfile::tempdir().unwrap();
    let original = "[build]\nrustc-wrapper = \"sccache\"\n\n[net]\nretry = 2\n# offline = true\n";
    let f = cfg_in(d.path(), original);
    enable_file(&f, &exe(), Some(8), 0, None).unwrap();
    let during = std::fs::read_to_string(&f).unwrap();
    assert!(
        during.find("# offline").unwrap() < during.find("[env]").unwrap(),
        "{during}"
    );
    disable_file(&f).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), original);
}

#[test]
fn removing_a_table_hands_its_comments_to_the_next_one() {
    let d = tempfile::tempdir().unwrap();
    let text = format!(
        "# about the wrapper\n[build]\nrustc-wrapper = {}\n\n[net]\nretry = 2\n",
        toml_edit::Value::from(EXE)
    );
    let f = cfg_in(d.path(), &text);
    assert!(disable_file(&f).unwrap().was_enabled);
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        "# about the wrapper\n\n[net]\nretry = 2\n"
    );
}

#[test]
fn git_state_tells_tracked_untracked_and_ignored_apart() {
    let git_ok = std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !git_ok {
        eprintln!("git not found; skipped");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let git = |args: &[&str]| {
        let s = git_in(root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=.no-hooks",
            ])
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(s.success(), "git {args:?}");
    };
    let f = root.join(".cargo").join("config.toml");
    assert_eq!(git_state(&f), GitState::NoRepo);
    git(&["init", "-q"]);
    assert_eq!(
        git_state(&f),
        GitState::Untracked,
        "missing file and folder"
    );
    cfg_in(root, "[net]\nretry = 2\n");
    assert_eq!(git_state(&f), GitState::Untracked);
    git(&["add", ".cargo/config.toml"]);
    assert_eq!(git_state(&f), GitState::Tracked, "staged counts");
    git(&["commit", "-q", "-m", "c"]);
    assert_eq!(git_state(&f), GitState::Tracked);
    git(&["rm", "-q", "--cached", ".cargo/config.toml"]);
    std::fs::write(root.join(".gitignore"), "/.cargo/config.toml\n").unwrap();
    assert_eq!(git_state(&f), GitState::Ignored);
}

#[test]
fn existing_sccache_becomes_the_inner_wrapper_and_comes_back_exactly() {
    let d = tempfile::tempdir().unwrap();
    let original = "[build]\nrustc-wrapper = \"sccache\" # shared cache\njobs = 8\n";
    let f = cfg_in(d.path(), original);
    let r = enable_file(&f, &exe(), Some(32), 0, None).unwrap();
    assert_eq!(r.inner.as_deref(), Some("sccache"));
    let t = parsed(&f);
    assert_eq!(t["build"]["rustc-wrapper"].as_str(), Some(EXE));
    assert_eq!(t["env"][INNER_WRAPPER_ENV].as_str(), Some("sccache"));
    assert_eq!(t["build"]["jobs"].as_integer(), Some(32));
    // Enabling again changes nothing and never chains crabfarm to itself.
    let again = std::fs::read_to_string(&f).unwrap();
    enable_file(&f, &exe(), Some(32), 0, None).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), again);
    assert_ne!(
        parsed(&f)["env"][INNER_WRAPPER_ENV].as_str(),
        Some(EXE),
        "crabfarm must never be its own inner wrapper"
    );
    let r = disable_file(&f).unwrap();
    assert_eq!(r.restored.as_deref(), Some("sccache"));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), original);
}

#[test]
fn a_relative_inner_wrapper_keeps_its_meaning_in_env() {
    let d = tempfile::tempdir().unwrap();
    let original = "[build]\nrustc-wrapper = \"tools/wrap.sh\"\n";
    let f = cfg_in(d.path(), original);
    enable_file(&f, &exe(), Some(4), 0, None).unwrap();
    let during = std::fs::read_to_string(&f).unwrap();
    assert!(during.contains("relative = true"), "{during}");
    disable_file(&f).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), original);
}

#[test]
fn a_users_jobs_survive_unless_asked_and_come_back() {
    let d = tempfile::tempdir().unwrap();
    let f = cfg_in(d.path(), "[build]\njobs = 8\n");
    // No --jobs: the user's value stays and disable leaves it.
    let r = enable_file(&f, &exe(), None, 40, None).unwrap();
    assert_eq!(r.jobs, Some((8, false)));
    disable_file(&f).unwrap();
    assert_eq!(parsed(&f)["build"]["jobs"].as_integer(), Some(8));
    // --jobs: replaced, remembered, restored.
    enable_file(&f, &exe(), Some(64), 40, None).unwrap();
    assert_eq!(parsed(&f)["build"]["jobs"].as_integer(), Some(64));
    disable_file(&f).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "[build]\njobs = 8\n");
}

#[test]
fn disable_leaves_a_file_without_crabfarm_alone() {
    let d = tempfile::tempdir().unwrap();
    let original = "[build]\nrustc-wrapper = \"sccache\"\njobs = 3\n";
    let f = cfg_in(d.path(), original);
    let r = disable_file(&f).unwrap();
    assert!(!r.was_enabled);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), original);
    // And a missing file is not an error or created.
    let missing = d.path().join("nope/config.toml");
    assert!(!disable_file(&missing).unwrap().was_enabled);
    assert!(!missing.exists());
}

#[test]
fn a_conflicting_env_entry_is_refused_without_changes() {
    let d = tempfile::tempdir().unwrap();
    let original =
        "[build]\nrustc-wrapper = \"sccache\"\n[env]\nCRABFARM_INNER_WRAPPER = \"other\"\n";
    let f = cfg_in(d.path(), original);
    assert!(enable_file(&f, &exe(), None, 8, None).is_err());
    assert_eq!(std::fs::read_to_string(&f).unwrap(), original);
}

#[test]
fn invalid_toml_is_not_touched() {
    let d = tempfile::tempdir().unwrap();
    let f = cfg_in(d.path(), "[build\n");
    assert!(enable_file(&f, &exe(), None, 8, None).is_err());
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "[build\n");
}

#[test]
fn project_lookup_goes_up_and_refuses_outside_a_project() {
    let d = tempfile::tempdir().unwrap();
    let proj = d.path().join("p");
    let deep = proj.join("src/a/b");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(proj.join("Cargo.toml"), "[package]\n").unwrap();
    let f = target_config(false, &deep, None).unwrap();
    assert_eq!(f, proj.join(".cargo").join("config.toml"));
    // A directory with no Cargo.toml above it (the tempdir is below any
    // real project): refused with the hint.
    let lone = d.path().join("lone");
    std::fs::create_dir_all(&lone).unwrap();
    let e = target_config(false, &lone, None).unwrap_err().to_string();
    assert!(e.contains("--global"), "{e}");
}

#[test]
fn global_targets_cargo_home_and_prefers_the_legacy_file_only_if_alone() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path();
    assert_eq!(
        target_config(true, Path::new("/nowhere"), Some(home)).unwrap(),
        home.join("config.toml")
    );
    std::fs::write(home.join("config"), "").unwrap();
    assert_eq!(config_file_in(home), home.join("config"));
    std::fs::write(home.join("config.toml"), "").unwrap();
    assert_eq!(config_file_in(home), home.join("config.toml"));
}

#[test]
fn default_jobs_uses_the_farm_or_twice_the_local_slots() {
    assert_eq!(default_jobs(16, None), 32);
    assert_eq!(default_jobs(100, None), MAX_JOBS);
    assert_eq!(default_jobs(16, Some(&[])), 16);
}

/// A workspace with a member below it, valid enough for cargo itself.
fn make_workspace(root: &Path) -> PathBuf {
    let member = root.join("crates/foo");
    std::fs::create_dir_all(member.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/foo\"]\nresolver = \"2\"\n",
    )
    .unwrap();
    std::fs::write(
        member.join("Cargo.toml"),
        "[package]\nname = \"foo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(member.join("src/lib.rs"), "").unwrap();
    member
}

/// CF-27 F1: from a member the config goes to the workspace root, which is
/// where cargo looks when it builds from there.
#[test]
fn enable_in_a_workspace_member_targets_the_workspace_root() {
    let d = tempfile::tempdir().unwrap();
    let member = make_workspace(d.path());
    let f = target_config(false, &member, None).unwrap();
    // cargo reports the real path (macOS temp dirs sit behind the `/var`
    // symlink), so compare the resolved directories.
    let real = |p: &Path| p.canonicalize().unwrap();
    assert_eq!(f.file_name().unwrap(), "config.toml");
    assert_eq!(f.parent().unwrap().file_name().unwrap(), ".cargo");
    assert_eq!(real(f.parent().unwrap().parent().unwrap()), real(d.path()));
    // The no-cargo fallback agrees.
    assert_eq!(
        find_project_root_fallback(&member).unwrap(),
        d.path().to_path_buf()
    );
}

#[test]
fn the_fallback_takes_the_topmost_workspace_manifest() {
    let d = tempfile::tempdir().unwrap();
    let member = make_workspace(d.path());
    // A plain package without a workspace stays its own root.
    let lone = d.path().join("lone");
    std::fs::create_dir_all(&lone).unwrap();
    std::fs::write(lone.join("Cargo.toml"), "[package]\nname = \"l\"\n").unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(
        outside.path().join("Cargo.toml"),
        "[package]\nname = \"o\"\n",
    )
    .unwrap();
    assert_eq!(
        find_project_root_fallback(outside.path()).unwrap(),
        outside.path().to_path_buf()
    );
    assert_eq!(
        find_project_root_fallback(&member.join("src")).unwrap(),
        d.path()
    );
}

/// CF-27 F2: a wrapper from OUTSIDE the target file is chained, not lost.
#[test]
fn an_outer_wrapper_is_chained_and_disable_does_not_leave_it_behind() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join(".cargo/config.toml");
    let r = enable_file(&f, &exe(), Some(8), 0, Some("sccache")).unwrap();
    assert_eq!(r.inner.as_deref(), Some("sccache"));
    let t = parsed(&f);
    assert_eq!(t["build"]["rustc-wrapper"].as_str(), Some(EXE));
    assert_eq!(t["env"][INNER_WRAPPER_ENV].as_str(), Some("sccache"));
    // Same result a second time, nothing doubled.
    let first = std::fs::read_to_string(&f).unwrap();
    enable_file(&f, &exe(), Some(8), 0, Some("sccache")).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), first);
    // The wrapper was never in this file, so disable must not write it.
    let r = disable_file(&f).unwrap();
    assert!(r.was_enabled);
    assert_eq!(r.restored, None);
    assert_eq!(std::fs::read_to_string(&f).unwrap().trim(), "");
}

#[test]
fn crabfarm_or_an_empty_outer_wrapper_is_never_chained() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join(".cargo/config.toml");
    let me = exe().to_string_lossy().into_owned();
    for outer in [Some(me.as_str()), Some(""), None] {
        let r = enable_file(&f, &exe(), Some(2), 0, outer).unwrap();
        assert_eq!(r.inner, None);
        assert!(!parsed(&f).contains_key("env"));
        disable_file(&f).unwrap();
    }
}

#[test]
fn a_wrapper_in_the_environment_is_reported_by_name_only() {
    let none = |_: &str| None::<std::ffi::OsString>;
    assert_eq!(env_wrapper_override(&none), None);
    let a = |n: &str| (n == "RUSTC_WRAPPER").then(|| "sccache".into());
    assert_eq!(env_wrapper_override(&a), Some("RUSTC_WRAPPER"));
    let b = |n: &str| (n == "CARGO_BUILD_RUSTC_WRAPPER").then(std::ffi::OsString::new);
    assert_eq!(env_wrapper_override(&b), Some("CARGO_BUILD_RUSTC_WRAPPER"));
}

#[test]
fn an_empty_original_wrapper_is_restored_and_never_used_as_inner() {
    let d = tempfile::tempdir().unwrap();
    let original = "[build]\nrustc-wrapper = \"\"\n";
    let f = cfg_in(d.path(), original);
    let r = enable_file(&f, &exe(), Some(4), 0, Some("sccache")).unwrap();
    assert_eq!(r.inner, None);
    let r = disable_file(&f).unwrap();
    assert_eq!(r.restored, None);
    assert!(r.was_enabled);
    assert_eq!(parsed(&f)["build"]["rustc-wrapper"].as_str(), Some(""));
    assert!(!parsed(&f).contains_key("env"));
}

#[test]
fn this_install_only_leaves_another_installs_entry_alone() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join(".cargo/config.toml");
    let other = if cfg!(windows) {
        PathBuf::from(r"C:\other\crabfarm.exe")
    } else {
        PathBuf::from("/other/crabfarm")
    };
    enable_file(&f, &other, Some(4), 0, None).unwrap();
    let before = std::fs::read_to_string(&f).unwrap();
    let r = disable_file_if(&f, Some(&exe())).unwrap();
    assert!(!r.was_enabled);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), before);
    // And its own entry (even with another slash style) is removed.
    let r = disable_file_if(&f, Some(&other)).unwrap();
    assert!(r.was_enabled);
    assert_eq!(std::fs::read_to_string(&f).unwrap().trim(), "");
}

#[test]
fn crlf_files_stay_crlf_and_come_back_byte_for_byte() {
    let d = tempfile::tempdir().unwrap();
    let original = "# c\r\n[build]\r\ntarget-dir = \"out\"\r\n";
    let f = cfg_in(d.path(), original);
    enable_file(&f, &exe(), Some(4), 0, None).unwrap();
    let during = std::fs::read_to_string(&f).unwrap();
    assert!(!during.replace("\r\n", "").contains('\n'), "{during:?}");
    disable_file(&f).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), original);
}

#[test]
fn the_comment_on_the_jobs_line_survives_enable_and_disable() {
    let d = tempfile::tempdir().unwrap();
    let original = "[build]\njobs = 8 # my choice\n";
    let f = cfg_in(d.path(), original);
    enable_file(&f, &exe(), Some(32), 0, None).unwrap();
    assert!(std::fs::read_to_string(&f).unwrap().contains("# my choice"));
    enable_file(&f, &exe(), Some(48), 0, None).unwrap();
    disable_file(&f).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), original);
}

#[test]
fn no_temp_file_is_left_next_to_the_config() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join(".cargo/config.toml");
    enable_file(&f, &exe(), Some(4), 0, None).unwrap();
    disable_file(&f).unwrap();
    let names: Vec<_> = std::fs::read_dir(f.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["config.toml"]);
}

#[cfg(unix)]
#[test]
fn a_symlinked_config_is_written_through_and_stays_a_link() {
    let d = tempfile::tempdir().unwrap();
    let real = d.path().join("shared.toml");
    std::fs::write(&real, "[net]\nretry = 2\n").unwrap();
    let f = d.path().join(".cargo/config.toml");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&real, &f).unwrap();
    enable_file(&f, &exe(), Some(4), 0, None).unwrap();
    assert!(
        std::fs::symlink_metadata(&f)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(std::fs::read_to_string(&real).unwrap().contains(EXE));
}
