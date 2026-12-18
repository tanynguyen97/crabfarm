//! Admission shared by the snapshot producer and the coordinator. No Cargo metadata subprocess.
use crate::{paths::valid_component, proto::*};
use anyhow::{Context, Result, ensure};
#[cfg(windows)]
use crabfarm_platform::secfile::open_plain;
use std::{collections::BTreeMap, io::Read, path::Path};

mod cargo;
pub use cargo::{cargo_args, verification_args};

pub const TARGET: &str = "x86_64-pc-windows-msvc";
pub const RELEASE: &str = "1.100.0";

pub fn configure_native(
    command: &mut std::process::Command,
    rustc: &Path,
    system: &Path,
) -> Result<()> {
    #[cfg(windows)]
    {
        let tool =
            find_msvc_tools::find_tool(TARGET, "cl.exe").context("install x64 MSVC C++ tools")?;
        let bin = tool.path().parent().context("MSVC bin directory")?;
        ensure!(
            bin.is_absolute() && bin.join("lib.exe").is_file(),
            "missing native tools"
        );
        let includes = tool
            .env()
            .into_iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("INCLUDE"))
            .context("MSVC headers unavailable")?;
        let paths: Vec<_> = std::env::split_paths(&includes.1)
            .filter(|path| path.is_absolute())
            .collect();
        ensure!(!paths.is_empty(), "missing MSVC include directories");
        command.env("INCLUDE", std::env::join_paths(paths)?).env(
            "PATH",
            std::env::join_paths([
                rustc.parent().context("toolchain bin")?,
                bin,
                &system.join("System32"),
            ])?,
        );
    }
    #[cfg(not(windows))]
    let _ = (command, rustc, system);
    Ok(())
}
pub fn supported_host() -> bool {
    cfg!(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc"
    ))
}

pub fn relative(s: &str) -> bool {
    s.len() <= 512
        && s.is_ascii()
        && s.split('/').all(|c| {
            valid_component(c)
                && !c.contains('~')
                && (!c.starts_with('.') || c == ".config")
                && !c.eq_ignore_ascii_case("target")
        })
}

pub fn bin_name(name: &str) -> bool {
    valid_component(name)
        && name.len() <= 100
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn plain(path: &Path) -> Result<std::fs::Metadata> {
    let m = path.symlink_metadata()?;
    ensure!(
        !m.file_type().is_symlink(),
        "linked workspace paths are unsupported"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            m.file_attributes() & 0x400 == 0,
            "reparse points are unsupported"
        );
    }
    Ok(m)
}

pub enum FileKind {
    ApprovedInput,
    BuiltExecutable,
}

pub fn bounded_read(root: &Path, rel: &str, kind: FileKind) -> Result<Vec<u8>> {
    let max = match kind {
        FileKind::ApprovedInput => REMOTE_BUILD_MAX_FILE,
        FileKind::BuiltExecutable => REMOTE_BUILD_MAX_BINARY,
    };
    ensure!(relative(rel), "invalid workspace path");
    let mut path = root.to_owned();
    // Pin directories against rename/replacement, opening the reparse point
    // itself. Check the *opened* file, not an earlier pathname observation.
    #[cfg(windows)]
    let mut guards = Vec::new();
    let mut components = rel.split('/').peekable();
    while let Some(component) = components.next() {
        #[cfg(windows)]
        guards.push(open_plain(&path, true, false)?);
        path.push(component);
        if components.peek().is_some() {
            plain(&path)?;
        }
    }
    #[cfg(windows)]
    let f = open_plain(&path, false, matches!(kind, FileKind::ApprovedInput))?;
    #[cfg(not(windows))]
    let f = {
        plain(&path)?;
        std::fs::File::open(&path)?
    };
    let m = f.metadata()?;
    ensure!(
        m.is_file()
            && m.len() <= max as u64
            && path.canonicalize()?.starts_with(root.canonicalize()?),
        "invalid or oversized file"
    );
    let mut bytes = Vec::new();
    f.take(max as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == m.len(),
        "file size changed while reading"
    );
    Ok(bytes)
}

#[derive(Default)]
pub struct Snapshot {
    pub files: BTreeMap<String, Vec<u8>>,
    bytes: usize,
    names: std::collections::HashSet<String>,
}

impl Snapshot {
    pub fn insert(&mut self, path: String, contents: Vec<u8>) -> Result<()> {
        ensure!(relative(&path), "invalid workspace-relative file name");
        ensure!(
            !path.split('/').any(|part| part.starts_with('.'))
                || path == ".config/nextest.toml"
                || path.ends_with("/.config/nextest.toml"),
            "only .config/nextest.toml is an approved hidden input"
        );
        ensure!(
            contents.len() <= REMOTE_BUILD_MAX_FILE
                && self.files.len() < REMOTE_BUILD_MAX_FILES
                && self.bytes + contents.len() <= REMOTE_BUILD_MAX_BYTES,
            "workspace exceeds snapshot limits"
        );
        ensure!(
            self.names.insert(path.to_ascii_lowercase()),
            "duplicate workspace file"
        );
        self.bytes += contents.len();
        self.files.insert(path, contents);
        Ok(())
    }

    /// The initial profile supports standalone packages and literal workspace members,
    /// with only in-tree path dependencies. Reject unknown Cargo path-bearing syntax.
    pub fn validate(&self, dir: &str) -> Result<Option<String>> {
        self.validate_project("", dir, false)
    }

    pub fn validate_project(
        &self,
        project: &str,
        dir: &str,
        registry: bool,
    ) -> Result<Option<String>> {
        ensure!(dir.is_empty() || relative(dir), "invalid working directory");
        ensure!(
            project.is_empty() || (relative(project) && !project.contains('/')),
            "invalid project root"
        );
        let prefix = if project.is_empty() {
            String::new()
        } else {
            format!("{project}/")
        };
        if registry {
            let lock = self
                .files
                .get(&format!("{prefix}Cargo.lock"))
                .context("registry requires approved Cargo.lock")?;
            let lock: toml::Table = std::str::from_utf8(lock)?.parse()?;
            for package in lock
                .get("package")
                .and_then(|p| p.as_array())
                .context("invalid Cargo.lock")?
            {
                if let Some(source) = package.get("source") {
                    ensure!(
                        source.as_str()
                            == Some("registry+https://github.com/rust-lang/crates.io-index")
                            && package.get("checksum").and_then(|c| c.as_str()).is_some(),
                        "only checksummed crates.io dependencies supported"
                    );
                }
            }
        }
        ensure!(
            self.files.contains_key(&format!("{prefix}Cargo.toml")),
            "approve the root Cargo.toml"
        );
        let requested = if dir.is_empty() {
            format!("{prefix}Cargo.toml")
        } else {
            format!("{prefix}{dir}/Cargo.toml")
        };
        ensure!(
            self.files.contains_key(&requested),
            "run from a workspace package or workspace root"
        );
        let mut default_bin = None;
        for (path, bytes) in &self.files {
            let name = path.rsplit('/').next().unwrap();
            if name.eq_ignore_ascii_case("rust-toolchain") {
                anyhow::bail!(
                    "legacy toolchain overrides are unsupported; Remote Build uses Rust {RELEASE}"
                );
            }
            if name.eq_ignore_ascii_case("rust-toolchain.toml") {
                let value: toml::Table = std::str::from_utf8(bytes)?.parse()?;
                allowed(&value, &["toolchain"])?;
                let toolchain = value
                    .get("toolchain")
                    .and_then(toml::Value::as_table)
                    .context("invalid toolchain file")?;
                allowed(toolchain, &["channel", "profile", "components", "targets"])?;
                ensure!(
                    toolchain.get("channel").and_then(toml::Value::as_str) == Some(RELEASE),
                    "Remote Build requires toolchain {RELEASE}; a different workspace toolchain cannot be silently substituted"
                );
                for (key, supported) in [
                    ("components", &["clippy", "rustfmt"][..]),
                    ("targets", &[TARGET][..]),
                ] {
                    if let Some(values) = toolchain.get(key) {
                        ensure!(
                            values.as_array().is_some_and(|items| items
                                .iter()
                                .all(|v| v.as_str().is_some_and(|v| supported.contains(&v)))),
                            "unsupported Remote Build toolchain component or target"
                        );
                    }
                }
                continue;
            }
            if !name.eq_ignore_ascii_case("Cargo.toml") {
                continue;
            }
            let manifest: toml::Table = std::str::from_utf8(bytes)?.parse()?;
            allowed(
                &manifest,
                &[
                    "package",
                    "workspace",
                    "dependencies",
                    "dev-dependencies",
                    "build-dependencies",
                    "lib",
                    "bin",
                    "features",
                    "lints",
                    "target",
                    "profile",
                    "test",
                    "example",
                    "bench",
                ],
            )?;
            let base = path
                .strip_suffix("Cargo.toml")
                .context("noncanonical Cargo.toml name")?;
            let check_manifest = |p: &str| -> Result<()> {
                let mut parts: Vec<_> = base.split('/').filter(|s| !s.is_empty()).collect();
                for part in p.split('/') {
                    match part {
                        "." => (),
                        ".." => {
                            parts.pop().context("dependency outside workspace")?;
                        }
                        c => {
                            ensure!(relative(c), "unsupported dependency path");
                            parts.push(c);
                        }
                    }
                }
                parts.push("Cargo.toml");
                ensure!(
                    self.files.contains_key(&parts.join("/")),
                    "dependency or member missing from snapshot"
                );
                Ok(())
            };
            if let Some(w) = manifest.get("workspace") {
                let w = w.as_table().context("invalid workspace")?;
                allowed(
                    w,
                    &[
                        "members",
                        "default-members",
                        "resolver",
                        "package",
                        "dependencies",
                        "lints",
                    ],
                )?;
                for field in ["members", "default-members"] {
                    if let Some(values) = w.get(field) {
                        for item in values.as_array().context("invalid members")? {
                            check_manifest(item.as_str().context("invalid member")?)?;
                        }
                    }
                }
                if let Some(deps) = w.get("dependencies") {
                    validate_dependencies(deps, registry, false, &check_manifest)?;
                }
            }
            if let Some(package) = manifest.get("package") {
                let package = package.as_table().context("invalid package")?;
                allowed(
                    package,
                    &[
                        "name",
                        "version",
                        "edition",
                        "rust-version",
                        "authors",
                        "description",
                        "license",
                        "publish",
                        "build",
                        "default-run",
                        "autobins",
                        "autolib",
                        "autoexamples",
                        "autotests",
                        "autobenches",
                        "repository",
                        "homepage",
                        "documentation",
                        "readme",
                        "keywords",
                        "categories",
                        "metadata",
                    ],
                )?;
                if let Some(p) = package.get("build").and_then(|v| v.as_str()) {
                    ensure!(
                        relative(p) && self.files.contains_key(&format!("{base}{p}")),
                        "unapproved build script"
                    );
                }
                if path == &requested {
                    default_bin = package
                        .get("default-run")
                        .or_else(|| package.get("name"))
                        .and_then(|v| v.as_str())
                        .map(str::to_owned);
                }
            }
            for field in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if let Some(deps) = manifest.get(field) {
                    validate_dependencies(deps, registry, true, &check_manifest)?;
                }
            }
            if let Some(targets) = manifest.get("target") {
                for target in targets
                    .as_table()
                    .context("invalid target dependencies")?
                    .values()
                {
                    let target = target.as_table().context("invalid target table")?;
                    allowed(
                        target,
                        &["dependencies", "dev-dependencies", "build-dependencies"],
                    )?;
                    for deps in target.values() {
                        validate_dependencies(deps, registry, true, &check_manifest)?;
                    }
                }
            }
            if let Some(profiles) = manifest.get("profile") {
                for profile in profiles
                    .as_table()
                    .context("invalid Cargo profiles")?
                    .values()
                {
                    validate_profile(profile, true)?;
                }
            }
            let mut targets = Vec::new();
            targets.extend(manifest.get("lib"));
            for kind in ["bin", "test", "example", "bench"] {
                if let Some(values) = manifest.get(kind) {
                    targets.extend(values.as_array().context("invalid Cargo targets")?);
                }
            }
            for target in targets {
                let target = target.as_table().context("invalid target")?;
                allowed(
                    target,
                    &[
                        "name",
                        "path",
                        "proc-macro",
                        "crate-type",
                        "required-features",
                        "test",
                        "bench",
                        "doc",
                        "doctest",
                        "harness",
                        "edition",
                    ],
                )?;
                if let Some(p) = target.get("path") {
                    let p = p.as_str().context("invalid target path")?;
                    ensure!(
                        relative(p) && self.files.contains_key(&format!("{base}{p}")),
                        "unapproved target path"
                    );
                }
            }
        }
        Ok(default_bin)
    }
}

/// Wire order doubles as publication order: dependencies before the executable.
pub fn outputs(req: &CargoRequest) -> Result<Vec<String>> {
    cargo_args(req)?;
    ensure!(
        req.bin.as_deref().is_none_or(bin_name),
        "invalid binary name"
    );
    if req.action != CargoAction::Build {
        ensure!(
            req.runtime.is_empty() && req.symbol_root.is_none(),
            "only build delivers files"
        );
        return Ok(vec![]);
    }
    let bin = req.bin.as_deref().context("select --bin")?;
    ensure!(req.runtime.len() <= 4, "at most four runtime DLLs");
    let mut names = std::collections::HashSet::new();
    for name in &req.runtime {
        ensure!(
            name.strip_suffix(".dll").is_some_and(bin_name)
                && names.insert(name.to_ascii_lowercase()),
            "invalid or duplicate runtime DLL"
        );
    }
    let mut files = req.runtime.clone();
    if let Some(root) = &req.symbol_root {
        ensure!(
            Path::new(root).is_absolute()
                && root.len() <= 1024
                && !root.contains(['=', '\x1f', '\0', '\n', '\r']),
            "invalid symbol root"
        );
        files.push(format!("{}.pdb", bin.replace('-', "_")));
    }
    files.push(format!("{bin}.exe"));
    Ok(files)
}

fn allowed(t: &toml::Table, keys: &[&str]) -> Result<()> {
    ensure!(
        t.keys().all(|key| keys.contains(&key.as_str())),
        "unsupported Cargo manifest field in Remote Build snapshot"
    );
    Ok(())
}

fn validate_dependencies(
    deps: &toml::Value,
    registry: bool,
    inherited: bool,
    check_manifest: &impl Fn(&str) -> Result<()>,
) -> Result<()> {
    for dep in deps.as_table().context("invalid dependencies")?.values() {
        if registry && dep.is_str() {
            continue;
        }
        let dep = dep
            .as_table()
            .context("only approved path or crates.io dependencies supported")?;
        allowed(
            dep,
            &[
                "path",
                "version",
                "package",
                "features",
                "default-features",
                "optional",
                "workspace",
            ],
        )?;
        if inherited && dep.get("workspace").and_then(toml::Value::as_bool) == Some(true) {
            allowed(
                dep,
                &["workspace", "features", "default-features", "optional"],
            )?;
            continue;
        }
        if let Some(path) = dep.get("path") {
            check_manifest(path.as_str().context("invalid dependency path")?)?;
        } else {
            ensure!(
                registry && dep.get("version").is_some_and(toml::Value::is_str),
                "dependency requires an approved path or checksummed registry policy"
            );
        }
    }
    Ok(())
}

fn validate_profile(value: &toml::Value, nested: bool) -> Result<()> {
    let table = value.as_table().context("invalid Cargo profile")?;
    allowed(
        table,
        &[
            "inherits",
            "opt-level",
            "debug",
            "split-debuginfo",
            "strip",
            "debug-assertions",
            "overflow-checks",
            "lto",
            "panic",
            "incremental",
            "codegen-units",
            "rpath",
            "package",
            "build-override",
        ],
    )?;
    for (key, value) in table {
        if matches!(key.as_str(), "package" | "build-override") {
            ensure!(nested, "nested profile overrides unsupported");
            if key == "package" {
                for value in value
                    .as_table()
                    .context("invalid profile package overrides")?
                    .values()
                {
                    validate_profile(value, false)?;
                }
            } else {
                validate_profile(value, false)?;
            }
        } else {
            ensure!(
                value.is_str() || value.is_bool() || value.is_integer(),
                "invalid Cargo profile setting"
            );
        }
    }
    Ok(())
}
