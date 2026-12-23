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
    assert_eq!(json["saved"]["remote_build"], false);
    assert!(json["active"].is_null());
    assert!(!cli(home, &["activity", "--json"]).status.success());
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
