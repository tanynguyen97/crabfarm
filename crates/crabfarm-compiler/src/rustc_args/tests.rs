use super::*;
use std::path::PathBuf;

const WIN_HOST: &str = "x86_64-pc-windows-msvc";

#[test]
fn custom_target_specs_are_typed_local_for_all_argument_spellings() {
    for target in [
        "custom.json",
        "./spec/custom.json",
        "/spec/custom.json",
        r"C:\spec\custom.json",
        "spec/custom",
        r"spec\custom",
    ] {
        for attached in [false, true] {
            let mut args = v(
                "--crate-name foo src/lib.rs --crate-type lib --emit=metadata,dep-info --out-dir E:/o",
            );
            if attached {
                args.push(format!("--target={target}"));
            } else {
                args.extend(["--target".into(), target.into()]);
            }
            let rejection =
                classify_typed(&args, &opts(false)).expect_err("spec is not a built-in target");
            assert_eq!(
                rejection.reason,
                crate::proto::LocalReason::CustomTarget,
                "{target}"
            );
        }
    }
}

fn opts(strip: bool) -> ClassifyOptions<'static> {
    ClassifyOptions {
        host_triple: WIN_HOST,
        cwd: Box::leak(Box::new(PathBuf::from(r"E:\w\proj"))),
        style: PathStyle::Windows,
        strip_incremental: strip,
    }
}

fn posix_opts(host: &'static str) -> ClassifyOptions<'static> {
    ClassifyOptions {
        host_triple: host,
        cwd: Box::leak(Box::new(PathBuf::from("/w/proj"))),
        style: PathStyle::Posix,
        strip_incremental: false,
    }
}

/// Split a line as cargo prints it in `cargo build -v` (single-quoted
/// when an argument has special characters), without the program name.
fn cargo_line(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in line.chars() {
        match c {
            '\'' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        args.push(cur);
    }
    args.remove(0);
    args
}

fn v(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

fn remote(args: &[String], o: &ClassifyOptions) -> RemoteCandidate {
    match classify(args, o) {
        Classified::Remote(r) => r,
        Classified::Local { why } => panic!("expected remote, got local: {why}"),
    }
}

fn local(args: &[String], o: &ClassifyOptions) -> String {
    match classify(args, o) {
        Classified::Local { why } => why,
        Classified::Remote(r) => panic!("expected local, got remote: {:?}", r.args),
    }
}

fn cp(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Windows, s).expect("path")
}

/// A minimal remote-eligible library invocation to append flags to.
const BASE: &str = "--crate-name foo --edition=2024 src/lib.rs --crate-type lib --emit=dep-info,metadata,link --out-dir E:/w/tgt/debug/deps";

#[test]
fn semantic_contract_preserves_order_and_peer_policy() {
    let args = v(
        "--crate-name foo src/lib.rs --crate-type=lib,lib --emit=metadata --emit=dep-info,metadata --out-dir out -Cextra-filename=-one --codegen extra-filename=-two --target x86_64-pc-windows-msvc",
    );
    let candidate = remote(&args, &opts(false));
    assert_eq!(candidate.crate_types, ["lib"]);
    assert_eq!(candidate.emits, ["metadata", "dep-info"]);
    assert!(
        candidate
            .artifacts
            .required
            .iter()
            .any(|p| p.path.ends_with("libfoo-two.rmeta"))
    );
    assert_eq!(render_args(&candidate.args, &|p| p.path.clone()), args);
    assert!(crate::guard::validate_args(&candidate.args, true).is_ok());

    let incremental = v(&format!("{BASE} -Cincremental=cache"));
    assert!(matches!(
        classify(&incremental, &opts(false)),
        Classified::Local { .. }
    ));
    let stripped = remote(&incremental, &opts(true));
    assert!(crate::guard::validate_args(&stripped.args, true).is_ok());
    let mut untrusted = stripped.args.clone();
    untrusted.push(Arg::Plain("-Cincremental=cache".into()));
    assert!(crate::guard::validate_args(&untrusted, true).is_err());

    for flag in [
        "--target custom.json",
        "--emit=metadata,",
        "-Ctarget-cpu=native",
        "-Csave-temps",
    ] {
        let args = v(&format!("{BASE} {flag}"));
        assert!(
            matches!(classify(&args, &opts(false)), Classified::Local { .. }),
            "{flag}"
        );
    }
    let pm = v(
        "--crate-name foo src/lib.rs --crate-type proc-macro --emit=link --out-dir E:/w/tgt -Clink-arg=-s",
    );
    let pm = remote(&pm, &opts(false));
    assert!(crate::guard::validate_args(&pm.args, true).is_err());
    assert!(crate::guard::validate_args(&pm.args, false).is_err());
    let pm_path = v(
        "--crate-name foo src/lib.rs --crate-type proc-macro --emit=link --out-dir E:/w/tgt -Clink-arg=/tmp/x",
    );
    assert!(matches!(
        classify(&pm_path, &opts(false)),
        Classified::Local { .. }
    ));
}

// ---- real cargo command lines (cargo 1.100, `cargo build -v`, Windows, shortened target dir) ----

const BUILD_SCRIPT: &str = r"C:\r\rustc.exe --crate-name build_script_build --edition=2024 'app\build.rs' --error-format=json --json=diagnostic-rendered-ansi,artifacts,future-incompat --crate-type bin --emit=dep-info,link -C embed-bitcode=no --check-cfg 'cfg(docsrs,test)' --check-cfg 'cfg(feature, values())' -C metadata=e56bfc6782fc8e77 -C extra-filename=-39678dbd824befe1 --out-dir 'E:/w/tgt\debug\build\app-39678dbd824befe1' -C 'incremental=E:/w/tgt\debug\incremental' -L 'dependency=E:/w/tgt\debug\deps'";
const DEP_LIB: &str = r"C:\r\rustc.exe --crate-name dep --edition=2024 'dep\src\lib.rs' --error-format=json --json=diagnostic-rendered-ansi,artifacts,future-incompat --crate-type lib --emit=dep-info,metadata,link -C embed-bitcode=no -C debuginfo=2 --check-cfg 'cfg(docsrs,test)' --check-cfg 'cfg(feature, values())' -C metadata=07105916f43eead2 -C extra-filename=-509a93a483eb2c07 --out-dir 'E:/w/tgt\debug\deps' -C 'incremental=E:/w/tgt\debug\incremental' -L 'dependency=E:/w/tgt\debug\deps'";
const PM_LIB: &str = r"C:\r\rustc.exe --crate-name pm --edition=2024 'pm\src\lib.rs' --error-format=json --json=diagnostic-rendered-ansi,artifacts,future-incompat --crate-type proc-macro --emit=dep-info,link -C prefer-dynamic -C embed-bitcode=no -C debuginfo=2 --check-cfg 'cfg(docsrs,test)' --check-cfg 'cfg(feature, values())' -C metadata=5dcea8d5015ce7b5 -C extra-filename=-9086cc66bfef8fef --out-dir 'E:/w/tgt\debug\deps' -C 'incremental=E:/w/tgt\debug\incremental' -L 'dependency=E:/w/tgt\debug\deps' --extern proc_macro";
const APP_LIB: &str = r"C:\r\rustc.exe --crate-name app --edition=2024 'app\src\lib.rs' --error-format=json --json=diagnostic-rendered-ansi,artifacts,future-incompat --crate-type lib --emit=dep-info,metadata,link -C embed-bitcode=no -C debuginfo=2 --check-cfg 'cfg(docsrs,test)' --check-cfg 'cfg(feature, values())' -C metadata=05adc2232873e420 -C extra-filename=-c1ffdcf5a17328db --out-dir 'E:/w/tgt\debug\deps' -C 'incremental=E:/w/tgt\debug\incremental' -L 'dependency=E:/w/tgt\debug\deps' --extern 'dep=E:/w/tgt\debug\deps\libdep-509a93a483eb2c07.rmeta' --extern 'pm=E:/w/tgt\debug\deps\pm-9086cc66bfef8fef.dll'";
const APP_BIN: &str = r"C:\r\rustc.exe --crate-name app --edition=2024 'app\src\main.rs' --error-format=json --json=diagnostic-rendered-ansi,artifacts,future-incompat --crate-type bin --emit=dep-info,link -C embed-bitcode=no -C debuginfo=2 --check-cfg 'cfg(docsrs,test)' --check-cfg 'cfg(feature, values())' -C metadata=62a098b037fee4ce --out-dir 'E:/w/tgt\debug\deps' -C 'incremental=E:/w/tgt\debug\incremental' -L 'dependency=E:/w/tgt\debug\deps' --extern 'app=E:/w/tgt\debug\deps\libapp-c1ffdcf5a17328db.rlib' --extern 'dep=E:/w/tgt\debug\deps\libdep-509a93a483eb2c07.rlib' --extern 'pm=E:/w/tgt\debug\deps\pm-9086cc66bfef8fef.dll'";
const APP_TEST: &str = r"C:\r\rustc.exe --crate-name app --edition=2024 'app\src\lib.rs' --error-format=json --json=diagnostic-rendered-ansi,artifacts,future-incompat --emit=dep-info,link -C embed-bitcode=no -C debuginfo=2 --test --check-cfg 'cfg(docsrs,test)' --check-cfg 'cfg(feature, values())' -C metadata=31d1ab6976bd2c86 -C extra-filename=-fa18129c5630e1d7 --out-dir 'E:/w/tgt\debug\deps' -C 'incremental=E:/w/tgt\debug\incremental' -L 'dependency=E:/w/tgt\debug\deps' --extern 'dep=E:/w/tgt\debug\deps\libdep-509a93a483eb2c07.rlib' --extern 'pm=E:/w/tgt\debug\deps\pm-e2e38c5b8475d878.dll'";
const REL_DEP_LIB: &str = r"C:\r\rustc.exe --crate-name dep --edition=2024 'dep\src\lib.rs' --error-format=json --json=diagnostic-rendered-ansi,artifacts,future-incompat --crate-type lib --emit=dep-info,metadata,link -C opt-level=3 -C embed-bitcode=no --check-cfg 'cfg(docsrs,test)' --check-cfg 'cfg(feature, values())' -C metadata=56082762f02d926a -C extra-filename=-2b59048b2ad17840 --out-dir 'E:/w/tgt\release\deps' -C strip=debuginfo -L 'dependency=E:/w/tgt\release\deps'";

#[test]
fn real_line_build_script_is_local() {
    let why = local(&cargo_line(BUILD_SCRIPT), &opts(true));
    assert!(why.contains("bin"), "{why}");
}

#[test]
fn real_line_app_bin_is_local() {
    assert!(local(&cargo_line(APP_BIN), &opts(true)).contains("bin"));
}

#[test]
fn real_line_test_harness_is_local() {
    assert!(local(&cargo_line(APP_TEST), &opts(true)).contains("test"));
}

#[test]
fn real_line_debug_lib_is_local_unless_incremental_is_stripped() {
    assert!(local(&cargo_line(DEP_LIB), &opts(false)).contains("incremental"));
    let r = remote(&cargo_line(DEP_LIB), &opts(true));
    assert_eq!(r.crate_name, "dep");
    assert_eq!(r.crate_types, vec!["lib"]);
    assert_eq!(r.emits, vec!["dep-info", "metadata", "link"]);
    assert!(r.added_target);
    assert_eq!(r.target, WIN_HOST);
    assert_eq!(r.input, cp(r"E:\w\proj\dep\src\lib.rs"));
    assert_eq!(r.out_dir, cp(r"E:\w\tgt\debug\deps"));
    assert_eq!(
        r.search_dirs,
        vec![("dependency".to_string(), cp(r"E:\w\tgt\debug\deps"))]
    );
    assert!(!r.is_proc_macro);
    assert_eq!(
        r.produces,
        vec![
            cp(r"E:\w\tgt\debug\deps\libdep-509a93a483eb2c07.rmeta"),
            cp(r"E:\w\tgt\debug\deps\libdep-509a93a483eb2c07.rlib"),
        ]
    );
    // The incremental flag is gone in both parts, everything else is there.
    let flat = render_args(&r.args, &|p| p.path.clone());
    assert!(!flat.iter().any(|a| a.contains("incremental")), "{flat:?}");
    assert!(flat.windows(2).any(|w| w == ["--target", WIN_HOST]));
    assert!(flat.contains(&"embed-bitcode=no".to_string()));
    // The input stays relative, as cargo passed it.
    assert!(flat.contains(&r"dep\src\lib.rs".to_string()));
    // Absolute paths are structured.
    assert!(r.args.contains(&Arg::PrefixedPath {
        prefix: "dependency=".into(),
        path: cp(r"E:\w\tgt\debug\deps")
    }));
}

#[test]
fn real_line_release_lib_is_remote_without_stripping() {
    let r = remote(&cargo_line(REL_DEP_LIB), &opts(false));
    assert_eq!(r.out_dir, cp(r"E:\w\tgt\release\deps"));
    assert!(r.externs.is_empty());
}

#[test]
fn real_line_proc_macro() {
    let r = remote(&cargo_line(PM_LIB), &opts(true));
    assert!(r.is_proc_macro);
    assert_eq!(r.crate_types, vec!["proc-macro"]);
    // `--extern proc_macro` has no path.
    assert!(r.externs.is_empty());
    assert_eq!(
        r.produces,
        vec![cp(r"E:\w\tgt\debug\deps\pm-9086cc66bfef8fef.dll")]
    );
    assert_eq!(r.emits, vec!["dep-info", "link"]);
}

#[test]
fn real_line_lib_with_externs() {
    let r = remote(&cargo_line(APP_LIB), &opts(true));
    assert_eq!(
        r.externs,
        vec![
            cp(r"E:\w\tgt\debug\deps\libdep-509a93a483eb2c07.rmeta"),
            cp(r"E:\w\tgt\debug\deps\pm-9086cc66bfef8fef.dll"),
        ]
    );
    assert!(r.args.contains(&Arg::PrefixedPath {
        prefix: "dep=".into(),
        path: cp(r"E:\w\tgt\debug\deps\libdep-509a93a483eb2c07.rmeta")
    }));
    // Value of the separate `--extern` is preceded by its own flag argument.
    let flat = render_args(&r.args, &|p| p.path.clone());
    assert!(
        flat.windows(2)
            .any(|w| w[0] == "--extern" && w[1].starts_with("pm=E:")),
        "{flat:?}"
    );
}

// ---- always local ----

#[test]
fn local_version_queries_and_prints() {
    let o = opts(true);
    for a in ["-vV", "--version", "-V", "--help", "-h"] {
        assert!(!local(&v(a), &o).is_empty(), "{a}");
    }
    local(&v("--print cfg"), &o);
    local(&v("--print=cfg"), &o);
    local(
        &v("--crate-name x --print file-names --crate-type lib src/lib.rs"),
        &o,
    );
}

#[test]
fn local_stdin_and_missing_input() {
    let o = opts(true);
    local(&v("--crate-name foo --crate-type lib --out-dir E:/o -"), &o);
    local(&v("--crate-name foo --crate-type lib --out-dir E:/o"), &o);
    local(&[], &o);
}

#[test]
fn local_linking_crate_types() {
    let o = opts(true);
    for t in ["bin", "dylib", "cdylib", "staticlib"] {
        let line = format!("--crate-name foo src/lib.rs --crate-type {t} --out-dir E:/o");
        let why = local(&v(&line), &o);
        assert!(why.contains(t), "{why}");
    }
    // Linking type anywhere in a repeated or comma separated list.
    local(
        &v("--crate-name foo src/lib.rs --crate-type lib --crate-type=cdylib --out-dir E:/o"),
        &o,
    );
    local(
        &v("--crate-name foo src/lib.rs --crate-type=rlib,dylib --out-dir E:/o"),
        &o,
    );
}

#[test]
fn local_test_harness() {
    local(&v(&format!("{BASE} --test")), &opts(true));
}

#[test]
fn local_unsupported_emit() {
    let o = opts(true);
    for e in [
        "asm",
        "llvm-ir",
        "llvm-bc",
        "obj",
        "mir",
        "link,asm",
        "dep-info,obj=E:/o/x.o",
    ] {
        let line =
            format!("--crate-name foo src/lib.rs --crate-type lib --emit={e} --out-dir E:/o");
        local(&v(&line), &o);
    }
}

#[test]
fn local_incremental_all_spellings() {
    let o = opts(false);
    local(&v(&format!("{BASE} -C incremental=E:/i")), &o);
    local(&v(&format!("{BASE} -Cincremental=E:/i")), &o);
    local(&v(&format!("{BASE} --codegen=incremental=E:/i")), &o);
    local(&v(&format!("{BASE} --codegen incremental=E:/i")), &o);
}

#[test]
fn strip_incremental_removes_every_spelling() {
    let o = opts(true);
    for inc in [
        "-C incremental=E:/i",
        "-Cincremental=E:/i",
        "--codegen=incremental=E:/i",
        "--codegen incremental=E:/i",
    ] {
        let r = remote(&v(&format!("{BASE} {inc} -C opt-level=3")), &o);
        let flat = render_args(&r.args, &|p| p.path.clone());
        assert!(
            !flat
                .iter()
                .any(|a| a.contains("incremental") || a.contains("E:/i")),
            "{inc}: {flat:?}"
        );
        assert!(flat.contains(&"opt-level=3".to_string()), "{inc}: {flat:?}");
    }
}

#[test]
fn local_native_cpu_and_pgo() {
    let o = opts(true);
    local(&v(&format!("{BASE} -C target-cpu=native")), &o);
    local(&v(&format!("{BASE} -Ctarget-cpu=native")), &o);
    local(&v(&format!("{BASE} -C profile-generate")), &o);
    local(&v(&format!("{BASE} -C profile-generate=E:/pgo")), &o);
    local(&v(&format!("{BASE} -Cprofile-use=E:/pgo/x.profdata")), &o);
    // Other target-cpu values are fine.
    remote(&v(&format!("{BASE} -C target-cpu=x86-64-v3")), &o);
}

#[test]
fn local_z_flags_and_sysroot() {
    let o = opts(true);
    local(&v(&format!("{BASE} -Z macro-backtrace")), &o);
    local(&v(&format!("{BASE} -Zmacro-backtrace")), &o);
    local(&v(&format!("{BASE} --sysroot E:/sys")), &o);
    local(&v(&format!("{BASE} --sysroot=E:/sys")), &o);
}

#[test]
fn unknown_flags_depend_on_path_like_values() {
    let o = opts(true);
    local(&v(&format!("{BASE} --mystery=E:/x")), &o);
    local(&v(&format!("{BASE} --mystery C:\\x\\y")), &o);
    local(&v(&format!("{BASE} --mystery //srv/share/x")), &o);
    local(&v(&format!("{BASE} --mystery /rooted")), &o);
    let r = remote(&v(&format!("{BASE} --mystery=value --other")), &o);
    assert!(r.args.contains(&Arg::Plain("--mystery=value".into())));
    // Posix client: a leading slash is absolute.
    let p = posix_opts("x86_64-unknown-linux-gnu");
    local(
        &v("--crate-name foo src/lib.rs --crate-type lib --out-dir /o --mystery=/abs"),
        &p,
    );
    remote(
        &v("--crate-name foo src/lib.rs --crate-type lib --out-dir /o --mystery=abs"),
        &p,
    );
}

#[test]
fn local_path_valued_codegen_option() {
    local(&v(&format!("{BASE} -C ar=E:/tools/ar.exe")), &opts(true));
}

#[test]
fn local_missing_pieces() {
    let o = opts(true);
    local(&v("--crate-type lib --out-dir E:/o src/lib.rs"), &o); // no crate name
    local(&v("--crate-name foo --crate-type lib src/lib.rs"), &o); // no out dir
    local(&v("--crate-name foo --out-dir E:/o src/lib.rs"), &o); // no crate type: rustc would build a bin
    local(&v(&format!("{BASE} other.rs")), &o); // two inputs
    local(&v(&format!("{BASE} @leftover.args")), &o);
    local(&v(&format!("{BASE} --target E:/spec/my.json")), &o);
    local(&v(&format!("{BASE} --crate-type")), &o); // flag without value
}

#[test]
fn local_unknown_or_mixed_crate_types() {
    let o = opts(true);
    local(
        &v("--crate-name foo src/lib.rs --crate-type weird --out-dir E:/o"),
        &o,
    );
    local(
        &v("--crate-name foo src/lib.rs --crate-type proc-macro --crate-type lib --out-dir E:/o"),
        &o,
    );
}

#[test]
fn local_drive_relative_and_dotdot_escapes() {
    let o = opts(true);
    local(
        &v("--crate-name foo C:lib.rs --crate-type lib --out-dir E:/o"),
        &o,
    );
    local(
        &v("--crate-name foo ../../../../x.rs --crate-type lib --out-dir E:/o"),
        &o,
    );
}

// ---- accepted spellings ----

#[test]
fn crate_types_repeated_and_comma_separated() {
    let o = opts(true);
    let r = remote(
        &v("--crate-name foo src/lib.rs --crate-type lib --crate-type rlib --out-dir E:/o"),
        &o,
    );
    assert_eq!(r.crate_types, vec!["lib", "rlib"]);
    let r = remote(
        &v("--crate-name foo src/lib.rs --crate-type=lib,rlib --out-dir E:/o"),
        &o,
    );
    assert_eq!(r.crate_types, vec!["lib", "rlib"]);
    // Both produce the same single rlib.
    assert_eq!(r.produces.len(), 1);
}

#[test]
fn emit_spellings() {
    let o = opts(true);
    let b = "--crate-name foo src/lib.rs --crate-type lib --out-dir E:/o";
    assert_eq!(
        remote(&v(&format!("{b} --emit=metadata")), &o).emits,
        vec!["metadata"]
    );
    assert_eq!(
        remote(&v(&format!("{b} --emit metadata,link")), &o).emits,
        vec!["metadata", "link"]
    );
    // Absent: rustc defaults to link.
    let r = remote(&v(b), &o);
    assert_eq!(r.emits, vec!["link"]);
    assert_eq!(r.produces, vec![cp(r"E:\o\libfoo.rlib")]);
    // Explicit output paths are mapped and become the produced file.
    let r = remote(&v(&format!("{b} --emit=link=E:/x/foo.rlib,dep-info")), &o);
    assert_eq!(r.emits, vec!["link", "dep-info"]);
    assert_eq!(r.produces, vec![cp(r"E:\x\foo.rlib")]);
    assert!(r.args.contains(&Arg::PrefixedPath {
        prefix: "--emit=link=".into(),
        path: cp(r"E:\x\foo.rlib")
    }));
    assert!(r.args.contains(&Arg::Plain("--emit=dep-info".into())));
}

#[test]
fn extern_spellings() {
    let o = opts(true);
    let b = "--crate-name foo src/lib.rs --crate-type lib --out-dir E:/o";
    let r = remote(&v(&format!("{b} --extern serde --extern=std2")), &o);
    assert!(r.externs.is_empty());
    let r = remote(
        &v(&format!(
            "{b} --extern a=E:/d/liba.rlib --extern=b=E:/d/libb.rmeta"
        )),
        &o,
    );
    assert_eq!(
        r.externs,
        vec![cp(r"E:\d\liba.rlib"), cp(r"E:\d\libb.rmeta")]
    );
    assert!(r.args.contains(&Arg::PrefixedPath {
        prefix: "--extern=b=".into(),
        path: cp(r"E:\d\libb.rmeta")
    }));
    let r = remote(
        &v(&format!(
            "{b} --extern priv:a=E:/d/liba.rlib --extern noprelude:b=E:/d/libb.rlib"
        )),
        &o,
    );
    assert_eq!(r.externs.len(), 2);
    assert!(r.args.contains(&Arg::PrefixedPath {
        prefix: "priv:a=".into(),
        path: cp(r"E:\d\liba.rlib")
    }));
    // A relative extern path is resolved for the input list but stays relative in the args.
    let r = remote(&v(&format!("{b} --extern a=deps/liba.rlib")), &o);
    assert_eq!(r.externs, vec![cp(r"E:\w\proj\deps\liba.rlib")]);
    assert!(r.args.contains(&Arg::Plain("a=deps/liba.rlib".into())));
}

#[test]
fn search_dir_spellings() {
    let o = opts(true);
    let b = "--crate-name foo src/lib.rs --crate-type lib --out-dir E:/o";
    let r = remote(
        &v(&format!(
            "{b} -L E:/a -LE:/b -L native=E:/c -Ldependency=E:/d -L all=E:/e -L framework=E:/f"
        )),
        &o,
    );
    let got: Vec<(String, String)> = r
        .search_dirs
        .iter()
        .map(|(k, p)| (k.clone(), p.path.clone()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("all".into(), r"E:\a".into()),
            ("all".into(), r"E:\b".into()),
            ("native".into(), r"E:\c".into()),
            ("dependency".into(), r"E:\d".into()),
            ("all".into(), r"E:\e".into()),
            ("framework".into(), r"E:\f".into()),
        ]
    );
    // Spelling is preserved when rendered.
    let flat = render_args(&r.args, &|p| p.path.clone());
    for s in [
        r"E:\a",
        r"-LE:\b",
        r"native=E:\c",
        r"-Ldependency=E:\d",
        r"all=E:\e",
    ] {
        assert!(flat.contains(&s.to_string()), "{s} in {flat:?}");
    }
    // A path that merely contains `=` after a non-kind prefix is a plain path (Posix).
    let p = posix_opts("x86_64-unknown-linux-gnu");
    let r = remote(
        &v("--crate-name foo src/lib.rs --crate-type lib --out-dir /o -L /a=b/c"),
        &p,
    );
    assert_eq!(r.search_dirs[0].0, "all");
    assert_eq!(r.search_dirs[0].1.path, "/a=b/c");
}

#[test]
fn codegen_spellings_keep_form() {
    let o = opts(true);
    let r = remote(
        &v(&format!(
            "{BASE} -C opt-level=3 -Copt-level=2 --codegen opt-level=1 --codegen=lto=thin"
        )),
        &o,
    );
    let flat = render_args(&r.args, &|p| p.path.clone());
    for s in [
        "opt-level=3",
        "-Copt-level=2",
        "opt-level=1",
        "--codegen=lto=thin",
    ] {
        assert!(flat.contains(&s.to_string()), "{s} in {flat:?}");
    }
}

#[test]
fn link_lib_spellings() {
    let o = opts(true);
    let b = "--crate-name foo src/lib.rs --crate-type lib --out-dir E:/o";
    let r = remote(
        &v(&format!(
            "{b} -l z -lm -l static=foo -l static:+bundle=bar -l dylib=baz:renamed -lstatic:-bundle,+whole-archive=q"
        )),
        &o,
    );
    let got: Vec<(&str, &str)> = r
        .link_libs
        .iter()
        .map(|(k, n)| (k.as_str(), n.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("dylib", "z"),
            ("dylib", "m"),
            ("static", "foo"),
            ("static:+bundle", "bar"),
            ("dylib", "baz"),
            ("static:-bundle,+whole-archive", "q"),
        ]
    );
}

#[test]
fn linker_flag() {
    let o = opts(true);
    // Bare name stays plain.
    let r = remote(&v(&format!("{BASE} -C linker=rust-lld")), &o);
    assert!(r.args.contains(&Arg::Plain("linker=rust-lld".into())));
    // Absolute path stays structured for the executor to decide.
    let r = remote(&v(&format!("{BASE} -Clinker=E:/t/lld.exe")), &o);
    assert!(r.args.contains(&Arg::PrefixedPath {
        prefix: "-Clinker=".into(),
        path: cp(r"E:\t\lld.exe")
    }));
    let r = remote(
        &v(&format!(
            "{BASE} -C link-arg=E:/x/y.lib -C link-args=-fuse-ld=lld"
        )),
        &o,
    );
    assert!(r.args.contains(&Arg::Plain("link-arg=E:/x/y.lib".into())));
}

#[test]
fn remap_path_prefix() {
    let o = opts(true);
    let r = remote(&v(&format!("{BASE} --remap-path-prefix E:/w=/src")), &o);
    assert!(
        r.args
            .windows(2)
            .any(|w| w[0] == Arg::Plain("--remap-path-prefix".into())
                && w[1]
                    == Arg::RemapFrom {
                        from: cp(r"E:\w"),
                        to: "/src".into()
                    })
    );
    let r = remote(&v(&format!("{BASE} --remap-path-prefix=E:/w=/src")), &o);
    assert!(r.args.iter().any(|a| matches!(a, Arg::RemapFrom { .. })));
    // A FROM that is not a client path stays verbatim.
    let r = remote(
        &v(&format!("{BASE} --remap-path-prefix=/rustc/abc=/rustc")),
        &o,
    );
    assert!(
        r.args
            .contains(&Arg::Plain("--remap-path-prefix=/rustc/abc=/rustc".into()))
    );
    // Rendering maps FROM only.
    let flat = render_args(
        &remote(&v(&format!("{BASE} --remap-path-prefix E:/w=E:/keep")), &o).args,
        &|p| format!("<{}>", p.path),
    );
    assert!(flat.contains(&r"<E:\w>=E:/keep".to_string()), "{flat:?}");
}

#[test]
fn dash_o_maps_single_output() {
    let o = opts(true);
    let r = remote(
        &v(
            "--crate-name foo src/lib.rs --crate-type rlib --emit=link -o E:/o/libfoo.rlib --out-dir E:/o",
        ),
        &o,
    );
    assert_eq!(r.produces, vec![cp(r"E:\o\libfoo.rlib")]);
    assert!(r.args.contains(&Arg::Path(cp(r"E:\o\libfoo.rlib"))));
    local(
        &v(
            "--crate-name foo src/lib.rs --crate-type rlib --emit=metadata,link -o E:/o/x --out-dir E:/o",
        ),
        &o,
    );
}

#[test]
fn explicit_target_is_kept_not_added() {
    let o = opts(true);
    let r = remote(&v(&format!("{BASE} --target x86_64-unknown-linux-gnu")), &o);
    assert!(!r.added_target);
    assert_eq!(r.target, "x86_64-unknown-linux-gnu");
    let r = remote(&v(&format!("{BASE} --target=aarch64-apple-darwin")), &o);
    assert_eq!(r.target, "aarch64-apple-darwin");
    assert_eq!(
        render_args(&r.args, &|p| p.path.clone())
            .iter()
            .filter(|a| a.contains("--target"))
            .count(),
        1
    );
}

#[test]
fn absolute_input_is_a_structured_path() {
    let o = opts(true);
    let r = remote(
        &v("--crate-name foo E:/w/proj/src/lib.rs --crate-type lib --out-dir E:/o"),
        &o,
    );
    assert_eq!(r.input, cp(r"E:\w\proj\src\lib.rs"));
    assert!(r.args.contains(&Arg::Path(cp(r"E:\w\proj\src\lib.rs"))));
    // Relative input resolves against the cwd.
    let r = remote(
        &v("--crate-name foo src/lib.rs --crate-type lib --out-dir E:/o"),
        &o,
    );
    assert_eq!(r.input, cp(r"E:\w\proj\src\lib.rs"));
}

#[test]
fn unc_paths_are_structured() {
    let o = opts(true);
    let r = remote(
        &v(r"--crate-name foo //srv/share/p/lib.rs --crate-type lib --out-dir \\srv\share\o"),
        &o,
    );
    assert_eq!(r.input, cp(r"\\srv\share\p\lib.rs"));
    assert_eq!(r.out_dir, cp(r"\\srv\share\o"));
}

// ---- produces per host ----

#[test]
fn produces_proc_macro_per_host() {
    let line = "--crate-name pm src/lib.rs --crate-type proc-macro --emit=dep-info,link,metadata -C extra-filename=-abc --out-dir /o";
    for (host, file) in [
        ("x86_64-pc-windows-msvc", "pm-abc.dll"),
        ("aarch64-pc-windows-msvc", "pm-abc.dll"),
        ("aarch64-apple-darwin", "libpm-abc.dylib"),
        ("x86_64-unknown-linux-gnu", "libpm-abc.so"),
        ("x86_64-unknown-freebsd", "libpm-abc.so"),
    ] {
        let r = remote(&v(line), &posix_opts(host));
        let names: Vec<&str> = r
            .produces
            .iter()
            .map(|p| p.path.rsplit('/').next().unwrap_or(""))
            .collect();
        assert_eq!(names, vec![file, "libpm-abc.rmeta"], "{host}");
    }
}

#[test]
fn produces_library_only_not_dep_info() {
    let r = remote(&v(&format!("{BASE} -C extra-filename=-x1")), &opts(true));
    let names: Vec<&str> = r
        .produces
        .iter()
        .map(|p| p.path.rsplit('\\').next().unwrap_or(""))
        .collect();
    assert_eq!(names, vec!["libfoo-x1.rmeta", "libfoo-x1.rlib"]);
    let r = remote(
        &v("--crate-name foo src/lib.rs --crate-type lib --emit=dep-info --out-dir E:/o"),
        &opts(true),
    );
    assert!(r.produces.is_empty());
}

// ---- argfiles ----

#[test]
fn argfile_expansion_lf_and_crlf() {
    let dir = tempfile::tempdir().expect("tempdir");
    let lf = dir.path().join("lf.args");
    let crlf = dir.path().join("crlf.args");
    std::fs::write(&lf, "--crate-name\nfoo\n--cfg\nfeature=\"a b\"\n").expect("write");
    std::fs::write(&crlf, "--edition=2024\r\nsrc/lib.rs\r\n").expect("write");
    let args = vec![
        format!("@{}", lf.display()),
        "--crate-type".to_string(),
        "lib".to_string(),
        format!("@{}", crlf.display()),
    ];
    let out = expand_argfiles(&args).expect("expand");
    assert_eq!(
        out,
        [
            "--crate-name",
            "foo",
            "--cfg",
            "feature=\"a b\"",
            "--crate-type",
            "lib",
            "--edition=2024",
            "src/lib.rs"
        ]
    );
}

#[test]
fn argfile_missing_and_non_utf8_are_errors() {
    assert!(expand_argfiles(&["@does-not-exist.args".to_string()]).is_err());
    let dir = tempfile::tempdir().expect("tempdir");
    let bad = dir.path().join("bad.args");
    std::fs::write(&bad, [0xff, 0xfe, b'\n']).expect("write");
    assert!(expand_argfiles(&[format!("@{}", bad.display())]).is_err());
}

#[test]
fn argfile_plain_args_and_lone_at_pass_through() {
    let a = vec![
        "--crate-name".to_string(),
        "@".to_string(),
        "x@y".to_string(),
    ];
    assert_eq!(expand_argfiles(&a).expect("expand"), a);
}

#[test]
fn argfile_expanded_line_classifies_like_inline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let f = dir.path().join("a.args");
    let body: String = cargo_line(REL_DEP_LIB)
        .into_iter()
        .map(|a| a + "\n")
        .collect();
    std::fs::write(&f, body).expect("write");
    let expanded = expand_argfiles(&[format!("@{}", f.display())]).expect("expand");
    let r = remote(&expanded, &opts(false));
    assert_eq!(r.crate_name, "dep");
}

// ---- render ----

#[test]
fn render_maps_every_path_variant() {
    let p = |s: &str| ClientPath::parse(PathStyle::Windows, s).expect("path");
    let args = vec![
        Arg::Plain("--crate-name".into()),
        Arg::Plain("foo".into()),
        Arg::Path(p(r"C:\a\lib.rs")),
        Arg::PrefixedPath {
            prefix: "--out-dir=".into(),
            path: p(r"C:\a\out"),
        },
        Arg::PrefixedPath {
            prefix: "foo=".into(),
            path: p(r"C:\a\libfoo.rlib"),
        },
        Arg::Plain("--remap-path-prefix".into()),
        Arg::RemapFrom {
            from: p(r"C:\a"),
            to: "/x".into(),
        },
    ];
    let out = render_args(&args, &|c| format!("<{}>", c.path));
    assert_eq!(
        out,
        vec![
            "--crate-name",
            "foo",
            r"<C:\a\lib.rs>",
            r"--out-dir=<C:\a\out>",
            r"foo=<C:\a\libfoo.rlib>",
            "--remap-path-prefix",
            r"<C:\a>=/x",
        ]
    );
}

#[test]
fn identity_render_reproduces_a_local_command_line() {
    // Without strip and with a given target nothing is added or removed, so the
    // rendering is the original line up to path normalization.
    let o = opts(false);
    let line = cargo_line(REL_DEP_LIB);
    let mut with_target = line.clone();
    with_target.extend(["--target".to_string(), WIN_HOST.to_string()]);
    let r = remote(&with_target, &o);
    let rendered = render_args(&r.args, &|p| p.path.clone());
    assert_eq!(rendered.len(), with_target.len());
    let norm = |s: &str| s.replace('/', r"\");
    for (got, want) in rendered.iter().zip(&with_target) {
        assert_eq!(norm(got), norm(want));
    }
}

/// CF-42: build scripts (`anyhow`, `thiserror`, `proc_macro2`, `autocfg`)
/// probe the compiler with `--out-dir` or the source file inside `OUT_DIR`.
/// Real crates with a build script have `--out-dir` outside `OUT_DIR`.
#[test]
fn build_script_probes_inside_out_dir_are_detected() {
    let o = opts(true);
    let out_dir = r"E:\w\tgt\debug\build\anyhow-123456\out";
    // anyhow / thiserror style: package probe source, --out-dir = OUT_DIR.
    let anyhow_probe = remote(
        &v(
            "--crate-name anyhow --edition=2018 build/probe.rs --crate-type lib --emit=dep-info,metadata --out-dir E:/w/tgt/debug/build/anyhow-123456/out",
        ),
        &o,
    );
    assert!(is_build_script_probe(&anyhow_probe, Some(out_dir)));
    assert!(!is_build_script_probe(&anyhow_probe, None));

    // autocfg style: source file inside OUT_DIR too.
    let autocfg_probe = remote(
        &v(
            "--crate-name probe1 E:/w/tgt/debug/build/anyhow-123456/out/probe1.rs --crate-type lib --out-dir E:/w/tgt/debug/deps",
        ),
        &o,
    );
    assert!(is_build_script_probe(&autocfg_probe, Some(out_dir)));

    // Normal crate with a build script: --out-dir is deps (or another unit's out dir).
    let normal = remote(&v(BASE), &o);
    assert!(!is_build_script_probe(&normal, Some(out_dir)));
    let cargo1100 = remote(
        &v(
            "--crate-name util src/lib.rs --crate-type lib --emit=dep-info,metadata,link --out-dir E:/w/tgt/debug/build/util/libhash/out",
        ),
        &o,
    );
    assert!(!is_build_script_probe(
        &cargo1100,
        Some(r"E:\w\tgt\debug\build\util\bshash\out")
    ));
}

#[test]
fn portable_arguments_translate_only_known_path_positions() {
    let mut args = vec![
        "--crate-name",
        "fixture",
        r"src\lib.rs",
        "--crate-type=lib",
        "--out-dir",
        r"build\out",
        r"-Ldependency=build\deps",
        "--extern",
        r"dep=build\deps\libdep.rlib",
        r"--emit=metadata=build\out\fixture.rmeta,dep-info",
        "--cfg",
        r#"label="literal\value""#,
        "--remap-path-prefix",
        r"src\=logical\",
    ]
    .into_iter()
    .map(str::to_string)
    .collect::<Vec<_>>();
    let primary =
        translate_relative_paths(&mut args, PathStyle::Windows, PathStyle::Posix).unwrap();
    assert_eq!(primary, Some((r"src\lib.rs".into(), "src/lib.rs".into())));
    assert!(args.contains(&"build/out".into()));
    assert!(args.contains(&"-Ldependency=build/deps".into()));
    assert!(args.contains(&"dep=build/deps/libdep.rlib".into()));
    assert!(args.contains(&"--emit=metadata=build/out/fixture.rmeta,dep-info".into()));
    assert!(args.contains(&r#"label="literal\value""#.into()));
    assert!(args.contains(&r"src\=logical\".into()));
    let before = args.clone();
    assert!(
        translate_relative_paths(&mut args, PathStyle::Posix, PathStyle::Posix)
            .unwrap()
            .is_none()
    );
    assert_eq!(args, before);
}

#[test]
fn metadata_only_binary_and_test_invocations_plan_outputs_without_extern_products() {
    for (extra, expected_types) in [
        ("--crate-type bin", vec!["bin"]),
        ("", vec!["bin"]),
        ("--test", vec!["bin"]),
        ("--crate-type lib --test", vec!["lib"]),
    ] {
        let args = v(&format!(
            "--crate-name foo src/main.rs {extra} --emit=dep-info,metadata -C extra-filename=-hash --out-dir E:/out"
        ));
        let candidate = remote(&args, &opts(false));
        assert_eq!(candidate.crate_types, expected_types);
        assert!(
            candidate.produces.is_empty(),
            "binary/test metadata is not an extern library"
        );
        assert!(candidate.artifacts.complete);
        assert_eq!(
            candidate.artifacts.required,
            [cp(r"E:\out\libfoo-hash.rmeta"), cp(r"E:\out\foo-hash.d")]
        );
        assert_eq!(crate::guard::validate_args(&candidate.args, true), Ok(()));
    }
}

#[test]
fn metadata_only_outputs_preserve_explicit_paths_and_reject_link_requests() {
    let candidate = remote(
        &v(
            "--crate-name foo src/main.rs --test --emit=metadata=E:/out/custom.rmeta,dep-info=E:/out/custom.d --out-dir E:/out",
        ),
        &opts(false),
    );
    assert_eq!(
        candidate.artifacts.required,
        [cp("E:/out/custom.rmeta"), cp("E:/out/custom.d")]
    );
    assert!(candidate.produces.is_empty());
    assert_eq!(crate::guard::validate_args(&candidate.args, true), Ok(()));
    for kind in ["bin", "lib", "rlib"] {
        for emit in [
            "",
            "--emit=metadata,link",
            "--emit=metadata --emit=link",
            "--emit=metadata --emit=",
            "--emit=metadata,",
        ] {
            let args = v(&format!(
                "--crate-name foo src/main.rs --crate-type {kind} --test {emit} --out-dir E:/out"
            ));
            assert!(classify_typed(&args, &opts(false)).is_err(), "{args:?}");
        }
    }
    for kind in ["staticlib", "cdylib", "dylib", "bin,lib", "proc-macro,bin"] {
        let args = v(&format!(
            "--crate-name foo src/main.rs --crate-type {kind} --emit=metadata --out-dir E:/out"
        ));
        assert!(classify_typed(&args, &opts(false)).is_err(), "{args:?}");
    }
}

#[test]
fn native_staticlib_is_local_and_peer_guard_refuses_it() {
    let base = "--crate-name archive src/lib.rs --crate-type staticlib --target x86_64-pc-windows-msvc --emit=dep-info,link --out-dir E:/o -Clinker=E:/rust/bin/rust-lld.exe -Cdebuginfo=0 -Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE";
    for extra in [
        "",
        " --extern dep=E:/o/libdep.rlib",
        " -Lnative=E:/native",
        " --test",
    ] {
        let args = v(&format!("{base}{extra}"));
        assert!(classify_typed(&args, &opts(false)).is_err(), "{args:?}");
    }
    let mut forged = remote(
        &v(&base
            .replace("staticlib", "lib")
            .replace("dep-info,link", "dep-info,metadata,link")),
        &opts(false),
    );
    for arg in &mut forged.args {
        if let crate::proto::Arg::Plain(value) = arg
            && value == "lib"
        {
            *value = "staticlib".into();
        }
    }
    assert!(crate::guard::validate_args(&forged.args, true).is_err());
}

#[test]
fn native_cdylib_is_local_and_peer_guard_refuses_it() {
    let base = "--crate-name shared src/lib.rs --crate-type cdylib --target x86_64-pc-windows-msvc --emit=dep-info,link --out-dir E:/o -Clinker=E:/rust/bin/rust-lld.exe -Cdebuginfo=0 -Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE";
    for extra in [
        "",
        " --extern dep=E:/o/libdep.rlib",
        " -Lnative=E:/native",
        " -Clink-arg=/IMPLIB:custom.lib",
        " -Clink-arg=/EXPORT:probe_value",
        " --test",
    ] {
        let args = v(&format!("{base}{extra}"));
        assert!(classify_typed(&args, &opts(false)).is_err(), "{args:?}");
    }
    // Structured paths exercise the peer guard independently of plain-path
    // rejection, even when a submitter forges the executable profile.
    let mut candidate = remote(
        &v(&base
            .replace("cdylib", "lib")
            .replace("dep-info,link", "dep-info,metadata,link")),
        &opts(false),
    );
    for arg in &mut candidate.args {
        if let crate::proto::Arg::Plain(value) = arg
            && value == "lib"
        {
            *value = "cdylib".into();
        }
    }
    assert!(
        crate::guard::validate_args(&candidate.args, true).is_err(),
        "peer must reject a mapped cdylib, not accept an executable's artifact plan"
    );
}

#[test]
fn native_dylib_is_local_and_peer_guard_refuses_it() {
    let base = "--crate-name shared src/lib.rs --crate-type dylib --target x86_64-pc-windows-msvc --emit=dep-info,link --out-dir E:/o -Clinker=E:/rust/bin/rust-lld.exe -Cdebuginfo=0 -Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE";
    for extra in [
        "",
        " --extern dep=E:/o/dep.dll",
        " -Cprefer-dynamic=yes",
        " -Cpanic=unwind",
        " -Ldependency=E:/deps",
        " --emit=metadata",
    ] {
        let args = v(&format!("{base}{extra}"));
        assert!(classify_typed(&args, &opts(false)).is_err(), "{args:?}");
    }
    let mut candidate = remote(
        &v(&base
            .replace("dylib", "lib")
            .replace("dep-info,link", "dep-info,metadata,link")),
        &opts(false),
    );
    for arg in &mut candidate.args {
        if let crate::proto::Arg::Plain(value) = arg
            && value == "lib"
        {
            *value = "dylib".into();
        }
    }
    assert!(crate::guard::validate_args(&candidate.args, true).is_err());
}

#[test]
fn msvc_debug_and_export_companions_remain_local() {
    let base = "--crate-name app src/main.rs --crate-type bin --emit=dep-info,link --out-dir E:/o -Clinker=E:/rust/bin/rust-lld.exe -Cdebuginfo=0 -Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE";
    for kind in ["--crate-type bin", "--test"] {
        let base = base.replace("--crate-type bin", kind);
        for unsupported in [
            base.replace("-Clink-arg=/DEBUG:NONE", ""),
            base.replace("/DEBUG:NONE", "/DEBUG:FULL"),
            base.replace("/DEBUG:NONE", "/DEBUG"),
            base.replace("debuginfo=0", "debuginfo=1"),
            base.replace("debuginfo=0", "debuginfo=2"),
            format!("{base} -Clink-arg=/PDB:app.pdb"),
            format!("{base} -Clink-arg=/PDBALTPATH:app.pdb"),
            format!("{base} -Clink-arg=/PDBSTRIPPED:app-stripped.pdb"),
            format!("{base} -Clink-arg=/EXPORT:probe_export"),
            format!("{base} -Clink-arg=/IMPLIB:app.lib"),
            format!("{base} -Csplit-debuginfo=packed"),
            format!("{base} -Csave-temps=yes"),
        ] {
            local(&v(&unsupported), &opts(false));
        }
    }
}

#[test]
fn native_executable_links_are_classified_local() {
    let o = opts(false);
    let base = "--crate-name app --edition=2024 src/main.rs --crate-type bin --emit=dep-info,link --out-dir E:/o -Clinker=E:/rust/bin/rust-lld.exe -Cdebuginfo=0 -Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE -Ldependency=E:/o/deps";
    for args in [
        v(base),
        v(&base.replace("--crate-type bin", "--test")),
        v(&format!("{base} --extern dep=E:/o/libdep.rlib")),
        v(&format!("{base} --extern dep=E:/o/libdep.rmeta")),
    ] {
        local(&args, &o);
    }
    for unsupported in [
        base.replace("-Clink-arg=/DEBUG:NONE", ""),
        base.replace("debuginfo=0", "debuginfo=2"),
        base.replace("rust-lld.exe", "link.exe"),
        format!("{base} -Clink-arg=/DLL"),
        format!("{base} --extern dep=E:/o/dep.dll"),
        format!("{base} --extern dep"),
        format!("{base} -Lnative=E:/native"),
        format!("{base} -lwinhttp"),
        format!("{base} -Cprefer-dynamic=yes"),
        format!("{base} --remap-path-prefix=E:/source=E:/other"),
        base.replace("--crate-type bin", "--crate-type cdylib"),
        base.replace("--emit=dep-info,link", "--emit=dep-info,metadata,link"),
    ] {
        local(&v(&unsupported), &o);
    }
}

#[test]
fn vectorization_switches_preserve_all_spellings_and_require_no_value() {
    for key in ["no-vectorize-loops", "no-vectorize-slp"] {
        for flags in [
            vec!["-C".into(), key.into()],
            vec![format!("-C{key}")],
            vec!["--codegen".into(), key.into()],
            vec![format!("--codegen={key}")],
        ] {
            let mut args = v(BASE);
            args.extend(flags);
            let candidate = remote(&args, &opts(false));
            let mut expected = args.clone();
            let out_index = expected.iter().position(|arg| arg == "--out-dir").unwrap() + 1;
            expected[out_index] = cp(&expected[out_index]).path;
            expected.extend(["--target".into(), WIN_HOST.into()]);
            assert_eq!(render_args(&candidate.args, &|p| p.path.clone()), expected);
            assert!(crate::guard::validate_args(&candidate.args, true).is_ok());
            assert_eq!(candidate.artifacts.required.len(), 3);
        }
        for value in [
            "",
            "true",
            "no",
            "1",
            "@options",
            "/tmp/input",
            r"C:\input",
            "../input",
        ] {
            for flags in [
                vec!["-C".into(), format!("{key}={value}")],
                vec![format!("-C{key}={value}")],
                vec!["--codegen".into(), format!("{key}={value}")],
                vec![format!("--codegen={key}={value}")],
            ] {
                let mut args = v(BASE);
                args.extend(flags);
                assert!(local(&args, &opts(false)).contains(key), "{args:?}");
            }
        }
    }
}

// ---- incremental local library tracking plans ----

#[test]
fn incremental_library_tracks_native_search_and_link_flags() {
    let args = cargo_line(
        r"C:\r\rustc.exe --crate-name foo --edition=2024 'foo\src\lib.rs' --error-format=json --json=diagnostic-rendered-ansi,artifacts,future-incompat --crate-type lib --emit=dep-info,metadata,link -C embed-bitcode=no -C debuginfo=2 -C metadata=abc -C extra-filename=-hash --out-dir 'E:/w/tgt\debug\build\foo\hash\out' -C 'incremental=E:/w/tgt\debug\incremental' -L 'dependency=E:/w/tgt\debug\deps' --extern 'dep=E:/w/tgt\debug\deps\libdep-1.rmeta' -L 'native=E:/w/tgt\debug\build\blake3\out' -L 'native=E:/w/tgt\debug\build\blake3\out' -l static=blake3_sse2",
    );
    let plan = incremental_library(&args, &opts(false))
        .expect("an incremental library with native inputs is trackable");
    assert_eq!(plan.crate_name, "foo");
    assert_eq!(
        plan.externs,
        vec![cp(r"E:\w\tgt\debug\deps\libdep-1.rmeta")]
    );
    assert_eq!(
        plan.produces,
        vec![
            cp(r"E:\w\tgt\debug\build\foo\hash\out\libfoo-hash.rmeta"),
            cp(r"E:\w\tgt\debug\build\foo\hash\out\libfoo-hash.rlib"),
        ]
    );
    assert_eq!(
        plan.search_dirs,
        vec![
            ("dependency".to_string(), cp(r"E:\w\tgt\debug\deps")),
            ("native".to_string(), cp(r"E:\w\tgt\debug\build\blake3\out")),
            ("native".to_string(), cp(r"E:\w\tgt\debug\build\blake3\out")),
        ]
    );
    assert_eq!(
        plan.link_libs,
        vec![("static".into(), "blake3_sse2".into())]
    );
}

#[test]
fn incremental_library_tracks_proc_macro_outputs() {
    let args = cargo_line(PM_LIB);
    let plan = incremental_library(&args, &opts(false))
        .expect("an incremental proc-macro library is trackable");
    assert!(plan.is_proc_macro);
    assert_eq!(
        plan.produces,
        vec![cp(r"E:\w\tgt\debug\deps\pm-9086cc66bfef8fef.dll")]
    );
}

#[test]
fn incremental_library_rejects_untracked_or_oversized_plans() {
    let o = opts(false);
    let base = "--crate-name foo src/lib.rs --crate-type lib --emit=dep-info,metadata,link --out-dir E:/w/tgt -C incremental=E:/i";
    // No JSON artifact notices.
    assert!(
        incremental_library(&v(&format!("{base} --json=diagnostic-rendered-ansi")), &o).is_none()
    );
    // Not an incremental invocation.
    assert!(
        incremental_library(
            &v("--crate-name foo src/lib.rs --crate-type lib --emit=metadata,link --out-dir E:/w/tgt --json=artifacts"),
            &o
        )
        .is_none()
    );
    // Explicit output paths stay untracked.
    assert!(
        incremental_library(
            &v(&format!("{base} --json=artifacts -o E:/w/tgt/libfoo.rlib")),
            &o
        )
        .is_none()
    );
    assert!(
        incremental_library(
            &v(&format!(
                "{base} --json=artifacts --emit=link=E:/w/tgt/libfoo.rlib"
            )),
            &o
        )
        .is_none()
    );
    // No extern-library product to record.
    assert!(
        incremental_library(
            &v("--crate-name foo src/lib.rs --crate-type lib --emit=dep-info --out-dir E:/w/tgt -C incremental=E:/i --json=artifacts"),
            &o
        )
        .is_none()
    );
    assert!(
        incremental_library(
            &v("--crate-name foo src/lib.rs --test --emit=dep-info,metadata --out-dir E:/w/tgt -C incremental=E:/i --json=artifacts"),
            &o
        )
        .is_none()
    );
    // The local tracking plan is bounded.
    let mut oversized = v(&format!("{base} --json=artifacts"));
    for index in 0..=crate::proto::MAX_TRACKED_LOCAL_EXTERNS {
        oversized.push(format!("--extern=dep{index}=E:/d/libdep{index}.rmeta"));
    }
    assert!(incremental_library(&oversized, &o).is_none());
    let long_out = format!("E:/w/{}", "x".repeat(crate::proto::MAX_TRACKED_LOCAL_PATH));
    assert!(
        incremental_library(
            &v(&format!(
                "--crate-name foo src/lib.rs --crate-type lib --emit=metadata --out-dir {long_out} -C incremental=E:/i --json=artifacts"
            )),
            &o
        )
        .is_none()
    );
}
