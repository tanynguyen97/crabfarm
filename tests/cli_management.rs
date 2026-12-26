//! Exercise headless commands without accessing the real farm or startup entry.

use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};

fn cli(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crabfarm"))
        .env("CRABFARM_HOME", home)
        .args(args)
        .output()
        .expect("run crabfarm")
}

fn success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn settings_round_trip_distinguishes_saved_from_active_and_validates_before_writing() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    std::fs::write(
        home.join("config.toml"),
        "# keep this comment\nremote_build = false\n",
    )
    .unwrap();
    let out = success(cli(home, &["settings", "build-mode", "prefer-local"]));
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains("saved for the next node start")
    );
    let config_path = home.join("config.toml");
    let before = std::fs::read_to_string(&config_path).unwrap();
    assert!(before.contains("# keep this comment"));
    assert!(before.contains("remote_build = false"));

    let output = cli(
        home,
        &[
            "settings",
            "capacity",
            "--slots",
            "1",
            "--local-slots",
            "0",
            "--accept-remote",
            "true",
        ],
    );
    assert!(!output.status.success());
    assert_eq!(std::fs::read_to_string(config_path).unwrap(), before);

    let json: Value =
        serde_json::from_slice(&success(cli(home, &["settings", "show", "--json"]))).unwrap();
    assert_eq!(json["saved"]["build_mode"], "prefer_local");
    assert!(json["saved"].get("remote_build").is_none());
    assert!(json["active"].is_null());
    assert!(!cli(home, &["activity", "--json"]).status.success());
}

#[test]
fn retired_commands_refuse_without_creating_or_editing_home() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let commands: &[(&[&str], &str)] = &[
        (&["remote"], "crabfarm cargo build"),
        (
            &["remote", "--peer", "old", "build", "--release"],
            "crabfarm cargo",
        ),
        (
            &["remote", "--peer", "old", "cancel", "123"],
            "crabfarm cargo",
        ),
        (&["settings", "remote-build", "on"], "config.toml"),
        (&["settings", "remote-build", "off"], "config.toml"),
        (
            &["machines", "test-remote-build", "old"],
            "crabfarm machines test",
        ),
        (
            &["machines", "check-coordinator", "old", "--path", "missing"],
            "crabfarm machines test",
        ),
    ];
    let assert_refused = |args, guidance| {
        let output = cli(&home, args);
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {error}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(
            error.contains("retired") && error.contains(guidance),
            "{args:?}: {error}"
        );
    };
    for &(args, guidance) in commands {
        assert_refused(args, guidance);
        assert!(!home.exists());
    }
    std::fs::create_dir(&home).unwrap();
    let path = home.join("config.toml");
    let text = "# legacy config\nremote_build = true\n";
    std::fs::write(&path, text).unwrap();
    for &(args, guidance) in commands {
        assert_refused(args, guidance);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 1);
    }
}

#[test]
fn settings_show_reports_ignored_legacy_keys_without_rewriting() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("config.toml");
    let text = "# preserve me\nremote_build = true\nremote_linking = true\nslots = 3\n[future]\nremote_build = true\n";
    std::fs::write(&path, text).unwrap();
    let output = cli(home.path(), &["settings", "show", "--json"]);
    let error = String::from_utf8_lossy(&output.stderr).into_owned();
    let json: Value = serde_json::from_slice(&success(output)).unwrap();
    assert_eq!(json["saved"]["slots"], 3);
    assert!(json["saved"].get("remote_build").is_none());
    assert!(error.contains("remote_build"), "{error}");
    assert!(error.contains("remote_linking"), "{error}");
    assert!(error.contains("remove"), "{error}");
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
}

#[test]
fn remembering_a_repository_does_not_enable_routing() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    let mut git = Command::new("git");
    git.arg("init").arg(&repo);
    // Hooks can export repository-local Git variables. Initialize only the fixture.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        git.env_remove(name);
    }
    success(git.output().unwrap());
    let path = repo.to_str().unwrap();
    success(cli(&home, &["route", "remember", "--path", path]));
    let rows: Value =
        serde_json::from_slice(&success(cli(&home, &["route", "list", "--json"]))).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["available"], true);
    assert_eq!(rows[0]["enabled"], false);
    assert!(rows[0]["coordinator"].is_null());
}
