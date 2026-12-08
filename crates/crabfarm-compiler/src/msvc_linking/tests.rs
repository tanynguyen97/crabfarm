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
