//! Dependency boundaries are part of the nine-crate architecture contract.

fn manifest(relative: &str) -> toml::Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn ui_depends_on_management_not_the_application_or_node() {
    let ui = manifest("ui/Cargo.toml");
    let dependency = &ui["dependencies"]["crabfarm"];
    assert_eq!(dependency["package"].as_str(), Some("crabfarm-management"));
    assert_eq!(
        dependency["path"].as_str(),
        Some("../crates/crabfarm-management")
    );
}

#[test]
fn backend_libraries_never_depend_on_the_application() {
    for package in [
        "protocol",
        "platform",
        "compiler",
        "storage",
        "net",
        "node",
        "management",
    ] {
        let m = manifest(&format!("crates/crabfarm-{package}/Cargo.toml"));
        let deps = m["dependencies"].as_table().unwrap();
        assert!(
            !deps.contains_key("crabfarm"),
            "{package} depends on facade"
        );
        for dependency in deps.values() {
            assert_ne!(
                dependency.get("package").and_then(toml::Value::as_str),
                Some("crabfarm")
            );
        }
    }
    let management = manifest("crates/crabfarm-management/Cargo.toml");
    assert!(
        !management["dependencies"]
            .as_table()
            .unwrap()
            .contains_key("crabfarm-node")
    );
    let node = manifest("crates/crabfarm-node/Cargo.toml");
    assert!(
        !node["dependencies"]
            .as_table()
            .unwrap()
            .contains_key("crabfarm-management")
    );
}

#[test]
fn ui_is_non_default_and_release_versions_are_synchronized() {
    let root = manifest("Cargo.toml");
    let workspace = &root["workspace"];
    assert!(
        workspace["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some("ui"))
    );
    assert!(
        !workspace["default-members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some("ui"))
    );
    for package in [
        "protocol",
        "platform",
        "compiler",
        "storage",
        "net",
        "node",
        "management",
    ] {
        let m = manifest(&format!("crates/crabfarm-{package}/Cargo.toml"));
        assert_eq!(m["package"]["version"], root["package"]["version"]);
    }
}
