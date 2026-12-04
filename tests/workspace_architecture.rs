//! Dependency boundaries are part of the nine-crate architecture contract.

fn workspace_root() -> std::path::PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().expect("architecture check working directory"))
}

fn manifest(relative: &str) -> toml::Value {
    let path = workspace_root().join(relative);
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn architecture_checks_use_the_runtime_checkout() {
    // Reused test binaries must inspect the checkout Cargo runs them in, even
    // when the checkout they were compiled in has since been removed.
    let checkout = tempfile::tempdir().unwrap();
    std::fs::create_dir(checkout.path().join("ui")).unwrap();
    std::fs::write(
        checkout.path().join("ui/Cargo.toml"),
        "[dependencies]\ncrabfarm = { package = 'crabfarm-node', path = '../crates/crabfarm-node' }\n",
    )
    .unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "ui_depends_on_management_not_the_application_or_node",
            "--nocapture",
        ])
        .current_dir(checkout.path())
        .env("CARGO_MANIFEST_DIR", checkout.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("architecture check exceeded its 10-second timeout");
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains("crabfarm-node"),
        "the check must reject the runtime checkout's forbidden dependency: {stderr}"
    );
}

#[test]
fn unit_tests_are_external_modules_and_library_integration_tests_have_owners() {
    fn check_sources(directory: &std::path::Path) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                check_sources(&path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                assert!(
                    !source.lines().any(|line| {
                        let line = line.trim();
                        line == "mod tests {"
                            || line == "pub mod tests {"
                            || line == "pub(crate) mod tests {"
                            || line == "mod budget_tests {"
                    }),
                    "inline unit tests in {}",
                    path.display()
                );
            }
        }
    }

    let root = workspace_root();
    for directory in ["src", "crates", "ui/src"] {
        check_sources(&root.join(directory));
    }
    for (package, test) in [
        ("compiler", "cf19_cargo_lines"),
        ("net", "cf19_dacl"),
        ("net", "cf3_transport"),
        ("protocol", "protocol_compat"),
    ] {
        assert!(
            root.join(format!("crates/crabfarm-{package}/tests/{test}.rs"))
                .is_file(),
            "{test} belongs to crabfarm-{package}"
        );
    }
}

#[test]
fn submission_responsibilities_have_focused_module_owners() {
    let root = workspace_root();
    let directory = root.join("crates/crabfarm-node/src/submitter");
    for (module, responsibility) in [
        ("cache", "async fn try_cache("),
        ("connection", "async fn open_job_link("),
        ("preparation", "fn build_inputs("),
        ("planning", "async fn plan("),
        ("outputs", "struct Relay"),
        ("remote", "async fn drive_remote("),
    ] {
        let path = directory.join(format!("{module}.rs"));
        let source = std::fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!("missing submission module {}: {error}", path.display())
        });
        assert!(
            source.contains(responsibility),
            "{module} owns {responsibility}"
        );
    }
    let orchestration = std::fs::read_to_string(directory.with_extension("rs")).unwrap();
    for responsibility in [
        "fn build_inputs(",
        "async fn open_job_link(",
        "struct Relay",
    ] {
        assert!(
            !orchestration.contains(responsibility),
            "submission orchestration must delegate {responsibility}"
        );
    }
}

#[test]
fn diagnostic_dump_separates_collection_from_presentation() {
    let root = workspace_root();
    let directory = root.join("crates/crabfarm-management/src/doctor/dump");
    for (module, responsibility) in [
        ("collect", "pub fn gather_dump("),
        ("render", "pub fn render_dump("),
    ] {
        let source = std::fs::read_to_string(directory.join(format!("{module}.rs"))).unwrap();
        assert!(source.contains(responsibility));
    }
}

#[test]
fn daemon_and_toolchain_responsibilities_have_focused_module_owners() {
    let root = workspace_root();
    for (package, parent, modules) in [
        (
            "node",
            "node",
            &[
                ("admission", "pub struct InboundLimits"),
                ("peers", "pub struct PeerState"),
                ("cache", "async fn ask_over_control("),
                ("status", "pub fn own_status("),
                ("dialing", "async fn dial_peer_loop("),
                ("control", "async fn control_loop("),
                ("listeners", "async fn handle_inbound("),
                ("maintenance", "pub fn persist("),
                ("runtime", "pub async fn run("),
                ("logging", "pub fn init_logging("),
            ][..],
        ),
        (
            "compiler",
            "toolchain",
            &[
                ("validation", "pub fn validate_request("),
                ("process", "fn wait_with_timeout("),
                ("scan", "fn scan_installed("),
                ("auto", "fn write_auto("),
            ][..],
        ),
    ] {
        let directory = root.join(format!("crates/crabfarm-{package}/src/{parent}"));
        let orchestration = std::fs::read_to_string(directory.with_extension("rs")).unwrap();
        for (module, responsibility) in modules {
            let path = directory.join(format!("{module}.rs"));
            let source = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("missing module {}: {error}", path.display()));
            assert!(
                source.contains(responsibility),
                "{module} owns {responsibility}"
            );
            assert!(
                !orchestration.contains(responsibility),
                "{parent} must delegate {responsibility}"
            );
            if matches!(*module, "validation" | "auto" | "scan" | "process") {
                assert!(
                    !source.contains("use super::*"),
                    "{module} uses explicit dependencies"
                );
            }
        }
    }
}

const PACKAGES: &[(&str, &str, &[&str])] = &[
    (
        "crabfarm",
        "Cargo.toml",
        &[
            "protocol",
            "platform",
            "compiler",
            "storage",
            "net",
            "node",
            "management",
        ],
    ),
    ("protocol", "crates/crabfarm-protocol/Cargo.toml", &[]),
    (
        "platform",
        "crates/crabfarm-platform/Cargo.toml",
        &["protocol"],
    ),
    (
        "compiler",
        "crates/crabfarm-compiler/Cargo.toml",
        &["protocol", "platform"],
    ),
    (
        "storage",
        "crates/crabfarm-storage/Cargo.toml",
        &["protocol"],
    ),
    (
        "net",
        "crates/crabfarm-net/Cargo.toml",
        &["protocol", "platform"],
    ),
    (
        "node",
        "crates/crabfarm-node/Cargo.toml",
        &["protocol", "platform", "compiler", "storage", "net"],
    ),
    (
        "management",
        "crates/crabfarm-management/Cargo.toml",
        &["protocol", "platform", "compiler", "storage", "net"],
    ),
    ("ui", "ui/Cargo.toml", &["management"]),
];

fn check_dependencies(value: &toml::Value, allowed: &[&str], version: &str) -> Result<(), String> {
    let Some(table) = value.as_table() else {
        return Ok(());
    };
    for (key, value) in table {
        if matches!(
            key.as_str(),
            "dependencies" | "dev-dependencies" | "build-dependencies"
        ) {
            for (alias, dependency) in value.as_table().ok_or("invalid dependency table")? {
                let package = dependency
                    .get("package")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(alias);
                let internal = if package == "crabfarm" {
                    Some("crabfarm")
                } else {
                    package.strip_prefix("crabfarm-")
                };
                if let Some(internal) = internal {
                    if !allowed.contains(&internal) {
                        return Err(format!("forbidden dependency {package}"));
                    }
                    if dependency.get("version").and_then(toml::Value::as_str)
                        != Some(format!("={version}").as_str())
                    {
                        return Err(format!("{package} does not pin ={version}"));
                    }
                }
            }
        } else if key == "target" {
            for target in value.as_table().ok_or("invalid target table")?.values() {
                check_dependencies(target, allowed, version)?;
            }
        }
    }
    Ok(())
}

#[test]
fn all_dependency_kinds_obey_the_allowed_matrix_and_exact_versions() {
    let root = manifest("Cargo.toml");
    let version = root["package"]["version"].as_str().unwrap();
    for (package, path, allowed) in PACKAGES {
        let manifest = manifest(path);
        assert_eq!(
            manifest["package"]["version"].as_str(),
            Some(version),
            "{package}"
        );
        check_dependencies(&manifest, allowed, version)
            .unwrap_or_else(|error| panic!("{package}: {error}"));
    }
}

#[test]
fn checker_rejects_aliases_target_edges_and_non_exact_requirements() {
    for text in [
        "[dependencies]\nrenamed = { package = 'crabfarm-node', version = '=1.0.1' }",
        "[target.'cfg(windows)'.build-dependencies]\nrenamed = { package = 'crabfarm-node', version = '=1.0.1' }",
        "[dev-dependencies]\ncrabfarm-management = { version = '1.0.1' }",
    ] {
        let value = toml::from_str(text).unwrap();
        assert!(check_dependencies(&value, &["management"], "1.0.1").is_err());
    }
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
fn ui_uses_the_selected_software_only_iced_stack() {
    let ui = manifest("ui/Cargo.toml");
    let dependencies = ui["dependencies"].as_table().unwrap();
    assert!(!dependencies.contains_key("gpui-kit"));
    let iced = &dependencies["iced"];
    assert_eq!(iced["version"].as_str(), Some("=0.14.0"));
    assert_eq!(iced["default-features"].as_bool(), Some(false));
    let features = iced["features"].as_array().unwrap();
    assert!(
        features
            .iter()
            .any(|feature| feature.as_str() == Some("tiny-skia"))
    );
    assert!(!features.iter().any(|feature| {
        feature
            .as_str()
            .is_some_and(|name| name.starts_with("wgpu"))
    }));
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
