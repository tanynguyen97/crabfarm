use super::*;

#[test]
fn profile_uses_contents_and_order_but_not_installation_paths() {
    let dir = tempfile::tempdir().unwrap();
    let roots: Vec<_> = ["first", "copy", "sdk"]
        .iter()
        .map(|p| dir.path().join(p))
        .collect();
    for root in &roots {
        std::fs::create_dir(root).unwrap();
        std::fs::write(root.join("runtime.lib"), b"first").unwrap();
    }
    let first = fingerprint(&roots[..1]).unwrap();
    assert_eq!(first, fingerprint(&roots[1..2]).unwrap());
    // Same-size edit must invalidate the profile without relying on timestamps.
    std::fs::write(roots[1].join("runtime.lib"), b"other").unwrap();
    assert_ne!(first, fingerprint(&roots[1..2]).unwrap());
    assert_ne!(
        fingerprint(&roots[..2]).unwrap(),
        fingerprint(&[roots[1].clone(), roots[0].clone()]).unwrap()
    );
    std::fs::remove_file(roots[1].join("runtime.lib")).unwrap();
    assert!(fingerprint(&roots[1..2]).is_err());
}
#[cfg(windows)]
#[test]
fn link_archive_rejects_unverified_native_inputs_and_foreign_objects() {
    let dir = tempfile::tempdir().unwrap();
    let sandbox = dir.path().join("sandbox");
    std::fs::create_dir(&sandbox).unwrap();
    let library = b"verified-library";
    let profile = Profile {
        fingerprint: BlobHash::of(b"profile"),
        linker: dir.path().join("rust-lld.exe"),
        library_dirs: vec![],
        native_hashes: [BlobHash::of(library)].into_iter().collect(),
    };
    let object = format!("repro/{}", sandbox.join("symbols.o").display())
        .replace(':', "")
        .replace('\\', "/");
    let archive = dir.path().join("repro.tar");
    let write = |lib: &[u8], object: &str| {
        let mut builder = tar::Builder::new(std::fs::File::create(&archive).unwrap());
        for (name, bytes) in [
            ("repro/runtime.lib", lib),
            (object, &b"object"[..]),
            ("repro/response.txt", &b"response"[..]),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o600);
            header.set_cksum();
            builder.append_data(&mut header, name, bytes).unwrap();
        }
        builder.finish().unwrap();
    };
    write(library, &object);
    verify_archive(&profile, &archive, &sandbox).unwrap();
    let dependencies = [crate::proto::InputFile {
        path: crate::proto::ClientPath::from_local(&sandbox.join("libdep.rlib"), &sandbox).unwrap(),
        hash: BlobHash::of(b"dependency"),
        size: 10,
        executable: false,
    }];
    // A dependency hash cannot authorize a native .lib, nor a changed rlib.
    write(b"dependency", &object);
    assert!(verify_archive_with_dependencies(&profile, &archive, &sandbox, &dependencies).is_err());
    let write_rlib = |bytes: &[u8]| {
        let mut builder = tar::Builder::new(std::fs::File::create(&archive).unwrap());
        for (name, data) in [("repro/libdep.rlib", bytes), (&object, &b"object"[..])] {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o600);
            header.set_cksum();
            builder.append_data(&mut header, name, data).unwrap();
        }
        builder.finish().unwrap();
    };
    write_rlib(b"dependency");
    verify_archive_with_dependencies(&profile, &archive, &sandbox, &dependencies).unwrap();
    assert!(verify_archive(&profile, &archive, &sandbox).is_err());
    write_rlib(b"changed!!!");
    assert!(verify_archive_with_dependencies(&profile, &archive, &sandbox, &dependencies).is_err());
    write(b"foreign-library!", &object);
    assert!(
        verify_archive(&profile, &archive, &sandbox)
            .unwrap_err()
            .to_string()
            .contains("unverified library")
    );
    write(library, "repro/C/outside/symbols.o");
    assert!(
        verify_archive(&profile, &archive, &sandbox)
            .unwrap_err()
            .to_string()
            .contains("outside its sandbox")
    );
    write(library, "repro/C/outside/unknown.dll");
    assert!(verify_archive(&profile, &archive, &sandbox).is_err());
}

#[test]
fn rust_rlib_rejects_native_members_and_malformed_archives() {
    let make = |member: &str| {
        let mut bytes = b"!<arch>\n".to_vec();
        let object = plain_coff_object();
        for (name, data) in [
            ("lib.rmeta/", &b"xx"[..]),
            ("lib.rmeta-link/", &b"xx"[..]),
            (member, &object[..]),
        ] {
            bytes.extend(
                format!(
                    "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                    0,
                    0,
                    0,
                    0,
                    data.len()
                )
                .as_bytes(),
            );
            bytes.extend(data);
        }
        bytes
    };
    verify_rust_rlib(&make("unit.rcgu.o/")).unwrap();
    for member in ["native.obj/", "native.o/", "native.lib/", "../bad.rcgu.o/"] {
        assert!(verify_rust_rlib(&make(member)).is_err(), "{member}");
    }
    let mut truncated = make("unit.rcgu.o/");
    truncated.pop();
    assert!(verify_rust_rlib(&truncated).is_err());
    assert!(verify_rust_rlib(b"!<thin>\n").is_err());
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn ordinary_rustc_rlib_passes_member_validation() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("lib.rs");
    std::fs::write(
        &source,
        r#"
        #[link(name = "kernel32")]
        unsafe extern "system" { fn GetCurrentProcessId() -> u32; }
        pub static MESSAGE: &str = "ordinary Rust data";
        #[inline(never)] pub fn identity<T: Copy>(value: T) -> T { value }
        pub fn value() -> u32 { identity(42) + MESSAGE.len() as u32 }
        pub fn pid() -> u32 { unsafe { GetCurrentProcessId() } }
    "#,
    )
    .unwrap();
    let output = crabfarm_platform::capture::run(
        std::process::Command::new("rustc")
            .arg(&source)
            .args(["--crate-type=rlib", "--crate-name=probe", "--out-dir"])
            .arg(dir.path()),
        std::time::Duration::from_secs(60),
        65536,
    )
    .unwrap();
    assert!(output.status.success());
    verify_rust_rlib(&std::fs::read(dir.path().join("libprobe.rlib")).unwrap()).unwrap();
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn native_probe_demonstrates_equivalence_and_incomplete_directive_inputs_stay_rejected() {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/probe-msvc-native-inputs.ps1");
    let output = crabfarm_platform::capture::run(
        std::process::Command::new("pwsh")
            .args(["-NoProfile", "-File"])
            .arg(script),
        std::time::Duration::from_secs(120),
        1024 * 1024,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let report = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Evidence retained: "))
        .unwrap();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report.trim()).unwrap()).unwrap();
    let root = Path::new(report["root"].as_str().unwrap());
    for candidate in ["plain-coff", "defaultlib-companion"] {
        for layout in ["local", "worker"] {
            let bytes = std::fs::read(
                root.join(candidate)
                    .join(layout)
                    .join("libnative_probe.rlib"),
            )
            .unwrap();
            let error =
                verify_rust_rlib(&bytes).expect_err("bundled native input must remain local");
            assert!(error.to_string().contains("bundled native"), "{error}");
        }
    }
    let results = report["results"].as_array().unwrap();
    assert_eq!(results.len(), 4);
    for result in results {
        assert_eq!(result["rlibIdentical"], true);
        assert_eq!(result["localExit"], 0);
        if result["candidate"] == "plain-coff" {
            assert_eq!(result["executableEquivalent"], true);
            assert_eq!(result["returnedExecutionPassed"], true);
        } else {
            assert_ne!(result["workerExit"], 0);
        }
    }
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn cdylib_probe_requires_runtime_closure_not_just_equivalent_link_outputs() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/probe-msvc-cdylib.ps1");
    let output = crabfarm_platform::capture::run(
        std::process::Command::new("pwsh")
            .args(["-NoProfile", "-File"])
            .arg(script),
        std::time::Duration::from_secs(120),
        1024 * 1024,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let report = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Evidence retained: "))
        .unwrap();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report.trim()).unwrap()).unwrap();
    assert_eq!(report["ready"], false);
    let results = report["results"].as_array().unwrap();
    assert_eq!(results.len(), 3);
    for result in results {
        for field in [
            "artifactsEquivalent",
            "depInfoEquivalent",
            "diagnosticsEquivalent",
            "consumerExecutableEquivalent",
        ] {
            assert_eq!(result[field], true, "{result}");
        }
        assert_eq!(result["returnedConsumerExit"], 0);
        assert_eq!(result["relocatedLoadExit"], 0);
        assert_eq!(
            result["initialLoadExit"],
            if result["candidate"] == "dynamic-companion" {
                7
            } else {
                0
            }
        );
    }
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn dylib_probe_exposes_rust_runtime_metadata_and_equivalence_blockers() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/probe-msvc-dylib.ps1");
    let output = crabfarm_platform::capture::run(
        std::process::Command::new("pwsh")
            .args(["-NoProfile", "-File"])
            .arg(script),
        std::time::Duration::from_secs(120),
        1024 * 1024,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let report = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Evidence retained: "))
        .unwrap();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report.trim()).unwrap()).unwrap();
    assert_eq!(report["ready"], false);
    let results = report["results"].as_array().unwrap();
    assert_eq!(results.len(), 3);
    for result in results {
        assert_eq!(result["depInfoEquivalent"], true);
        assert_eq!(result["diagnosticsEquivalent"], true);
        assert_eq!(result["artifactEquality"]["probe.dll"], false);
        assert_eq!(result["artifactEquality"]["probe.dll.lib"], true);
        if result["candidate"] == "rust-only" {
            assert_eq!(result["consumerRejected"], true);
            assert_eq!(result["initialLoadExit"], 0);
        } else {
            assert_eq!(result["initialLoadExit"], 7);
            assert_eq!(result["returnedConsumerExit"], 0);
            assert_eq!(result["completeLoadExit"], 0);
            assert_eq!(result["consumerExecutableEquivalent"], true);
            assert_eq!(
                result["metadataRejected"],
                result["candidate"] == "rust-dependency"
            );
        }
    }
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn active_msvc_installation_profile_can_be_discovered() {
    let temp = tempfile::tempdir().unwrap();
    let id = crate::toolchain::query(Path::new("rustc")).unwrap();
    let registry = crate::toolchain::Toolchains::scan(temp.path(), false).unwrap();
    let installed = registry.installed_for(&id, TARGET).unwrap();
    let profile = discover(&installed.rustc).unwrap();
    assert!(profile.matches_linker(profile.linker.to_str().unwrap()));
    assert!(!profile.library_dirs.is_empty());
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn relocated_compiler_installation_links_identical_executables_and_detects_tool_changes() {
    use std::time::Duration;
    let temp = tempfile::tempdir().unwrap();
    let id = crate::toolchain::query(Path::new("rustc")).unwrap();
    let registry = crate::toolchain::Toolchains::scan(temp.path(), false).unwrap();
    let installed = registry.installed_for(&id, TARGET).unwrap();
    let original = installed.rustc.parent().unwrap().parent().unwrap();
    let relocated = temp.path().join("toolchain");
    // Separate installation paths with identical immutable files. Hard links keep
    // this light; a mutation below replaces a link, never changes its source.
    for relative in [
        "bin".to_owned(),
        format!("lib/rustlib/{TARGET}/bin"),
        format!("lib/rustlib/{TARGET}/lib"),
    ] {
        let to = relocated.join(&relative);
        std::fs::create_dir_all(&to).unwrap();
        for entry in std::fs::read_dir(original.join(&relative)).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                std::fs::hard_link(entry.path(), to.join(entry.file_name())).unwrap();
            }
        }
    }
    let other_rustc = relocated.join("bin/rustc.exe");
    let first = discover(&installed.rustc).unwrap();
    let second = discover(&other_rustc).unwrap();
    assert_eq!(first.fingerprint, second.fingerprint);
    let source = temp.path().join("main.rs");
    std::fs::write(&source, "fn main() { println!(\"{}\", file!()); }\n#[test] fn local_test() { assert!(file!().ends_with(\"main.rs\")); }\n").unwrap();
    for test in [false, true] {
        let mut outputs = Vec::new();
        for (index, (rustc, profile)) in [(&installed.rustc, &first), (&other_rustc, &second)]
            .into_iter()
            .enumerate()
        {
            let out = temp.path().join(format!("out-{test}-{index}"));
            std::fs::create_dir(&out).unwrap();
            let mut command = std::process::Command::new(rustc);
            command
                .arg(&source)
                .args([
                    "--crate-name=probe",
                    "--emit=dep-info,link",
                    "-Cdebuginfo=0",
                    "-Clink-arg=/Brepro",
                    "-Clink-arg=/DEBUG:NONE",
                ])
                .arg(format!("--target={TARGET}"))
                .arg(format!("-Clinker={}", profile.linker.display()))
                .arg("--out-dir")
                .arg(&out)
                .args(profile.args());
            if test {
                command.arg("--test");
            }
            profile.configure(&mut command).unwrap();
            let output =
                crabfarm_platform::capture::run(&mut command, Duration::from_secs(60), 1024 * 1024)
                    .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let exe = out.join("probe.exe");
            outputs.push(std::fs::read(&exe).unwrap());
            let output = crabfarm_platform::capture::run(
                &mut std::process::Command::new(exe),
                Duration::from_secs(15),
                65536,
            )
            .unwrap();
            assert!(output.status.success());
        }
        assert_eq!(
            BlobHash::of(&outputs[0]),
            BlobHash::of(&outputs[1]),
            "relocated installation changed executable for test={test}"
        );
    }
    // Replace only the relocated entry. A changed linker must invalidate the
    // profile even if its basename and installation's Rust version are unchanged.
    std::fs::remove_file(&second.linker).unwrap();
    std::fs::write(&second.linker, b"changed linker").unwrap();
    assert_ne!(
        discover(&other_rustc).unwrap().fingerprint,
        first.fingerprint
    );
    std::fs::remove_file(&second.linker).unwrap();
    assert!(discover(&other_rustc).is_err());
}

// A native object can be renamed to rustc's suffix; the contents must be checked.
#[test]
fn rust_codegen_name_cannot_hide_linker_directives_or_invalid_coff() {
    let mut object = vec![0u8; 60];
    object[..2].copy_from_slice(&0x8664u16.to_le_bytes());
    object[2..4].copy_from_slice(&1u16.to_le_bytes());
    object[20..28].copy_from_slice(b".drectve");
    let directives = b" /DEFAULTLIB:companion.lib";
    object[36..40].copy_from_slice(&(directives.len() as u32).to_le_bytes());
    object[40..44].copy_from_slice(&60u32.to_le_bytes());
    object.extend_from_slice(directives);
    let error = verify_rust_rlib(&rlib_with_object(&object)).unwrap_err();
    assert!(error.to_string().contains("linker directives"), "{error}");
    assert!(verify_rust_rlib(&rlib_with_object(b"not COFF")).is_err());
}

fn rlib_with_object(object: &[u8]) -> Vec<u8> {
    let mut bytes = b"!<arch>\n".to_vec();
    for (name, data) in [("lib.rmeta/", &b"metadata"[..]), ("unit.rcgu.o/", object)] {
        bytes.extend_from_slice(
            format!(
                "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                0,
                0,
                0,
                0,
                data.len()
            )
            .as_bytes(),
        );
        bytes.extend_from_slice(data);
        if !data.len().is_multiple_of(2) {
            bytes.push(b'\n');
        }
    }
    bytes
}

fn plain_coff_object() -> Vec<u8> {
    let mut object = vec![0u8; 60];
    object[..2].copy_from_slice(&0x8664u16.to_le_bytes());
    object[2..4].copy_from_slice(&1u16.to_le_bytes());
    object[20..25].copy_from_slice(b".text");
    object
}

#[test]
fn rust_rlib_checks_name_boundaries_duplicates_and_padding() {
    let object = plain_coff_object();
    let append = |bytes: &mut Vec<u8>, name: &str, data: &[u8]| {
        bytes.extend_from_slice(
            format!(
                "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                0,
                0,
                0,
                0,
                data.len()
            )
            .as_bytes(),
        );
        bytes.extend_from_slice(data);
        if !data.len().is_multiple_of(2) {
            bytes.push(b'\n');
        }
    };
    let mut archive = b"!<arch>\n".to_vec();
    append(&mut archive, "//", b"long-unit.rcgu.o/\n");
    append(&mut archive, "lib.rmeta/", b"meta");
    append(&mut archive, "/0", &object);
    verify_rust_rlib(&archive).unwrap();
    let mut duplicate = archive.clone();
    append(&mut duplicate, "/0", &object);
    assert!(verify_rust_rlib(&duplicate).is_err());
    let mut bad_offset = archive.clone();
    let last_header = bad_offset.len() - object.len() - 60;
    bad_offset[last_header + 1] = b'1';
    assert!(verify_rust_rlib(&bad_offset).is_err());
    let mut bad_padding = archive.clone();
    bad_padding[8 + 60 + b"long-unit.rcgu.o/\n".len()] = 0;
    assert!(verify_rust_rlib(&bad_padding).is_err());
    let mut empty_names = b"!<arch>\n".to_vec();
    append(&mut empty_names, "//", b"");
    empty_names.extend_from_slice(&archive[8..]);
    assert!(verify_rust_rlib(&empty_names).is_err());
}
