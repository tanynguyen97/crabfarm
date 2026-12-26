use super::*;
use crate::proto::{ClientPath, InputFile, JobId, ToolchainId};

#[test]
fn custom_target_specs_cannot_be_smuggled_as_plain_or_structured_arguments() {
    for target in [
        "custom.json",
        "./spec/custom.json",
        "/spec/custom.json",
        r"C:\spec\custom.json",
        "spec/custom",
        r"spec\custom",
    ] {
        for args in [
            vec![p("--target"), p(target)],
            vec![p(&format!("--target={target}"))],
        ] {
            let mut forged = good();
            forged.extend(args);
            assert!(va(&forged).is_err(), "{target}");
        }
    }
    for args in [
        vec![p("--target"), Arg::Path(cp(r"C:\spec\custom.json"))],
        vec![Arg::PrefixedPath {
            prefix: "--target=".into(),
            path: cp(r"C:\spec\custom.json"),
        }],
    ] {
        let mut forged = good();
        forged.extend(args);
        assert!(
            va(&forged).is_err(),
            "mapped JSON must not bypass target policy"
        );
    }
    let mut spec = spec(Vec::new(), &[]);
    spec.env
        .push(("RUST_TARGET_PATH".into(), EnvValue::Plain("specs".into())));
    spec.extra_env.push("RUST_TARGET_PATH".into());
    assert!(
        ve(&spec, &["RUST_TARGET_PATH"]).is_err(),
        "target discovery must not be forwarded even by explicit opt-in"
    );
}

/// `validate_args` for a job from the submitter's own host.
fn va(a: &[Arg]) -> Result<(), String> {
    validate_args(a, true)
}

/// `validate_env` for a node that accepts `accept` and has no own variables.
fn ve(spec: &JobSpec, accept: &[&str]) -> Result<(), String> {
    let none = |_: &str| false;
    let accept: Vec<String> = accept.iter().map(|s| s.to_string()).collect();
    validate_env(
        spec,
        &Policy {
            peer_host: "h",
            accept_env: &accept,
            node_has: &none,
            case_insensitive: false,
            accept_build_env: true,
        },
    )
}

fn cp(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Windows, s).expect("test path")
}
fn p(s: &str) -> Arg {
    Arg::Plain(s.to_string())
}
/// What the classifier produces for a typical cargo lib build.
fn good() -> Vec<Arg> {
    vec![
        p("--crate-name"),
        p("x"),
        p("--edition=2021"),
        Arg::Path(cp(r"C:\w\src\lib.rs")),
        p("--crate-type"),
        p("lib"),
        p("--emit=dep-info,metadata,link"),
        p("--error-format=json"),
        p("--json=artifacts,diagnostic-rendered-ansi"),
        p("--out-dir"),
        Arg::Path(cp(r"C:\w\target\deps")),
        p("-C"),
        p("embed-bitcode=no"),
        p("-C"),
        p("extra-filename=-abc"),
        p("-L"),
        Arg::PrefixedPath {
            prefix: "dependency=".into(),
            path: cp(r"C:\w\target\deps"),
        },
        p("--extern"),
        Arg::PrefixedPath {
            prefix: "dep=".into(),
            path: cp(r"C:\w\target\deps\libdep-1.rlib"),
        },
        p("--remap-path-prefix"),
        Arg::RemapFrom {
            from: cp(r"C:\w"),
            to: "/rustc".into(),
        },
        p("-l"),
        p("static=foo"),
        p("--cfg"),
        p("feature=\"std\""),
        p("--target"),
        p("x86_64-pc-windows-msvc"),
    ]
}

#[test]
fn classifier_shaped_arguments_pass() {
    assert_eq!(va(&good()), Ok(()));
    // Attached forms and a mapped linker.
    let mut a = good();
    a.push(Arg::PrefixedPath {
        prefix: "-Clinker=".into(),
        path: cp(r"C:\tools\link.exe"),
    });
    a.push(p("--emit=metadata=target/x.rmeta"));
    a.push(p("-Ldependency=deps"));
    assert_eq!(va(&a), Ok(()));
}

#[test]
fn plain_path_carrying_flags_are_refused() {
    let cases: Vec<Vec<Arg>> = vec![
        vec![p("--out-dir=D:\\x")],
        vec![p("--out-dir"), p("D:\\x")],
        vec![p("-o"), p("D:\\x\\y.rlib")],
        vec![p("-oD:\\x")],
        vec![p("--emit=link=D:\\x\\y")],
        vec![p("--emit"), p("link=/etc/x")],
        vec![p("-C"), p("linker=D:\\tools\\evil.exe")],
        vec![p("-Clinker=/usr/bin/evil")],
        vec![p("-C"), p("linker=..\\evil.exe")],
        vec![p("@D:\\x\\args.txt")],
        vec![p("-Zunstable-options")],
        vec![p("-Z"), p("build-std")],
        vec![p("--sysroot"), p("D:\\x")],
        vec![p("--sysroot=D:\\x")],
        vec![p("-C"), p("incremental=D:\\x")],
        vec![p("-C"), p("incremental")],
        vec![p("--print"), p("sysroot")],
        vec![p("--print=file-names")],
        vec![p("-L"), p("D:\\x")],
        vec![p("-LD:\\x")],
        vec![p("-L"), p("native=D:\\x")],
        vec![p("--extern"), p("a=D:\\x\\liba.rlib")],
        vec![p("--extern"), p("a=..\\..\\liba.rlib")],
        vec![p("-C"), p("target-cpu=native")],
        vec![p("-C"), p("ar=evil")],
        vec![p("-C"), p("save-temps=D:\\x")],
        vec![p("--crate-type"), p("bin")],
        vec![p("--emit=asm")],
        vec![p("--bogus=D:\\x")],
        vec![p("--bogus"), p("/abs")],
        vec![p("--cfg"), Arg::Path(cp(r"C:\a"))],
        vec![p("-C"), Arg::Path(cp(r"C:\a"))],
        vec![p("--unknown"), Arg::Path(cp(r"C:\a"))],
        vec![p("--target"), p("D:\\x\\t.json")],
    ];
    for extra in cases {
        let mut a = good();
        a.extend(extra.clone());
        assert!(va(&a).is_err(), "must refuse {extra:?}");
    }
}

#[test]
fn structure_is_required() {
    let mut a = good();
    a.push(Arg::Path(cp(r"C:\w\src\other.rs")));
    assert!(va(&a).is_err(), "two inputs");
    assert!(va(&[p("--crate-type"), p("lib")]).is_err(), "no input");
    let mut b = good();
    b.retain(|x| !matches!(x, Arg::Plain(s) if s == "lib"));
    b.retain(|x| !matches!(x, Arg::Plain(s) if s == "--crate-type"));
    assert!(va(&b).is_err(), "no crate type");
    // The marker cannot be forged.
    let mut c = good();
    c.push(p("--cfg"));
    c.push(p("x\u{1}"));
    assert!(va(&c).is_err());
}

fn spec(env: Vec<(&str, EnvValue)>, extra: &[&str]) -> JobSpec {
    JobSpec {
        job_id: JobId([1; 16]),
        toolchain: ToolchainId {
            release: "1".into(),
            commit_hash: "a".into(),
            commit_date: "d".into(),
            host: "h".into(),
        },
        target: "t".into(),
        args: good(),
        cwd: cp(r"C:\w"),
        env: env.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
        extra_env: extra.iter().map(|s| s.to_string()).collect(),
        build_env: Vec::new(),
        inputs: Vec::new(),
        dirs: Vec::new(),
        out_dir: cp(r"C:\w\target\deps"),
        crate_name: "x".into(),
        no_retain: false,
        needs_host: false,
        cache_paths: Vec::new(),
        shared_cache: false,
        link_profile: None,
    }
}

fn plain(s: &str) -> EnvValue {
    EnvValue::Plain(s.into())
}

#[test]
fn env_follows_design_section_9() {
    let ok = spec(
        vec![
            ("CARGO_PKG_NAME", plain("x")),
            ("OUT_DIR", EnvValue::Path(cp(r"C:\o"))),
            ("CARGO_CRATE_NAME", plain("x")),
            ("RUSTC_BOOTSTRAP", plain("1")),
            ("MY_VAR", plain("v")),
        ],
        &["MY_VAR"],
    );
    assert_eq!(ve(&ok, &["MY_VAR"]), Ok(()));
    // CF-18: credentials and settings of cargo are refused when
    // undeclared, whatever their prefix; so are build-script variables.
    for bad in [
        "CARGO_REGISTRY_TOKEN",
        "CARGO_REGISTRIES_PRIVATE_TOKEN",
        "CARGO_HOME",
        "CARGO_PKG_SECRET",
        "GITHUB_TOKEN",
        "DEP_A_B",
        "TARGET",
        "HOST",
        "PROFILE",
        "NUM_JOBS",
        "OPT_LEVEL",
        "DEBUG",
    ] {
        let s = spec(vec![(bad, plain("x"))], &[]);
        assert!(ve(&s, &[bad]).is_err(), "{bad} must be refused");
    }
    for bad in [
        "PATH",
        "Path",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "RUSTFLAGS",
        "SystemRoot",
        "CARGO_MAKEFLAGS",
        "RUSTUP_TOOLCHAIN",
        "HOME",
    ] {
        let s = spec(vec![(bad, plain("x"))], &[]);
        assert!(ve(&s, &[]).is_err(), "{bad} undeclared");
        // Declaring it does not help, and neither does accepting it.
        let s = spec(vec![(bad, plain("x"))], &[bad]);
        assert!(ve(&s, &[]).is_err(), "{bad} declared");
        assert!(ve(&s, &[bad]).is_err(), "{bad} declared and accepted");
    }
    // An undeclared variable is refused; a declared one that the node itself defines too is refused.
    assert!(ve(&spec(vec![("MY_VAR", plain("v"))], &[]), &["MY_VAR"]).is_err());
    let none_accepted: Vec<String> = vec!["MY_VAR".into()];
    let has = |n: &str| n == "MY_VAR";
    assert!(
        validate_env(
            &spec(vec![("MY_VAR", plain("v"))], &["MY_VAR"]),
            &Policy {
                peer_host: "h",
                accept_env: &none_accepted,
                node_has: &has,
                case_insensitive: false,
                accept_build_env: true,
            }
        )
        .is_err()
    );
}

/// CF-21: names the crate's build script emitted travel in `build_env` and
/// need no `accept_env`; the never-list and the cap still hold, and nothing
/// outside allow-list + declared names gets through.
#[test]
fn build_env_names_are_accepted_by_source_not_by_operator_list() {
    let mut ok = spec(
        vec![("CF_BUILT", plain("yes")), ("CARGO_PKG_NAME", plain("x"))],
        &[],
    );
    // Not declared anywhere: refused.
    assert!(ve(&ok, &[]).is_err());
    ok.build_env = vec!["CF_BUILT".into()];
    assert_eq!(ve(&ok, &[]), Ok(()));
    // A name in env that is not declared stays refused next to a declared one.
    ok.env.push(("OTHER".into(), plain("v")));
    assert!(ve(&ok, &[]).is_err());
    // The never-list holds even when declared.
    for bad in [
        "PATH",
        "Path",
        "RUSTC_WRAPPER",
        "RUSTDOCFLAGS",
        "CARGO_HOME",
        "CARGO_REGISTRY_TOKEN",
        "CARGO_REGISTRIES_X_TOKEN",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "MAKEFLAGS",
        "CARGO_MAKEFLAGS",
    ] {
        let mut s = spec(vec![(bad, plain("x"))], &[]);
        s.build_env = vec![bad.into()];
        assert!(ve(&s, &[bad]).is_err(), "{bad} declared in build_env");
    }
    // Syntax and caps.
    for bad in ["", "1X", "A-B", "A=B", "A B", &"A".repeat(129)] {
        let mut s = spec(vec![], &[]);
        s.build_env = vec![bad.into()];
        assert!(ve(&s, &[]).is_err(), "{bad:?}");
    }
    let mut s = spec(vec![], &[]);
    s.build_env = (0..=MAX_BUILD_ENV).map(|i| format!("V{i}")).collect();
    assert!(ve(&s, &[]).is_err(), "count cap");
    s.build_env.truncate(MAX_BUILD_ENV);
    assert_eq!(ve(&s, &[]), Ok(()));
    // A declared name never overrides the peer's own variable.
    let mut s = spec(vec![("CF_BUILT", plain("yes"))], &[]);
    s.build_env = vec!["CF_BUILT".into()];
    let has = |n: &str| n == "CF_BUILT";
    assert!(
        validate_env(
            &s,
            &Policy {
                peer_host: "h",
                accept_env: &[],
                node_has: &has,
                case_insensitive: false,
                accept_build_env: true,
            }
        )
        .is_err()
    );
}

/// CF-25: names that change how the compiler or linker runs, which tools it
/// starts or where it goes on the network are never accepted, in any case and
/// whether declared as `build_env` or `extra_env`.
#[test]
fn tool_affecting_names_are_on_the_never_list() {
    for bad in [
        "NODE_OPTIONS",
        "_LINK_",
        "LINK",
        "CL",
        "_CL_",
        "INCLUDE",
        "LIB",
        "LIBPATH",
        "COMPILER_PATH",
        "GCC_EXEC_PREFIX",
        "http_proxy",
        "HTTPS_PROXY",
        "All_Proxy",
        "no_proxy",
        "SSL_CERT_FILE",
        "GIT_DIR",
        "GIT_SSH_COMMAND",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_KEY_0",
        "GIT_ASKPASS",
        "git_exec_path",
        "GIT_FUTURE_CONTROL_VAR",
        "Git_Pager",
        "GIT_HASH_EXTRA",
        "GLIBC_TUNABLES",
        "glibc_tunables",
        "GCONV_PATH",
        "LOCPATH",
        "NLSPATH",
        "MALLOC_CONF",
        "malloc_perturb_",
        "VCINSTALLDIR",
        "VSINSTALLDIR",
        "VCToolsInstallDir",
        "VSCMD_ARG_TGT_ARCH",
        "vscmd_start_dir",
        "WindowsSdkDir",
        "WindowsSDKVersion",
        "UniversalCRTSdkDir",
        "__COMPAT_LAYER",
        "RUST_TARGET_PATH",
        "DEPENDENCIES_OUTPUT",
        "SUNPRO_DEPENDENCIES",
        "OPENSSL_CONF",
        "OpenSSL_Modules",
        "SSH_AUTH_SOCK",
        "PYTHONPATH",
        "PERL5LIB",
        "RUBYOPT",
        "JAVA_TOOL_OPTIONS",
    ] {
        assert!(!build_env_name_ok(bad), "{bad} as build_env");
        assert!(!extra_env_name_ok(bad), "{bad} as forward_env");
        let mut s = spec(vec![(bad, plain("x"))], &[]);
        s.build_env = vec![bad.into()];
        assert!(ve(&s, &[bad]).is_err(), "{bad} accepted by the executor");
    }
    // Not tool-affecting, and the point of `build_env`: still accepted.
    // `RUST_LOG` only makes rustc talk more (its output is diagnostics).
    // Build-script exports named after git data are plain strings.
    for ok in [
        "CF_BUILT",
        "BUILD_ID",
        "RUST_LOG",
        "VERGEN_SHA",
        "GIT_HASH",
        "GIT_SHA",
        "GIT_COMMIT_DATE",
        "GIT_SHORT_HASH",
        "GIT_COMMIT",
        "GIT_COMMIT_HASH",
        "GIT_BRANCH",
        "GIT_DESCRIBE",
        "GIT_TAG",
        "GIT_VERSION",
        "git_hash",
    ] {
        assert!(build_env_name_ok(ok), "{ok}");
    }
}

/// CF-25: names compare case-insensitively on Windows only; on Unix a
/// variable listed as `MY_VAR` is not `my_var`.
#[test]
fn name_matching_is_case_sensitive_off_windows() {
    assert!(env_name_eq("MY_VAR", "MY_VAR"));
    assert_eq!(env_name_eq("My_Var", "MY_VAR"), cfg!(windows));
    let job = spec(vec![("my_var", plain("v"))], &["my_var"]);
    assert_eq!(ve(&job, &["MY_VAR"]).is_ok(), cfg!(windows));
    assert_eq!(ve(&job, &["my_var"]), Ok(()));
    // An undeclared lower-case twin of a declared name is not declared.
    let mut twin = spec(vec![("My_Var", plain("v"))], &[]);
    twin.build_env = vec!["MY_VAR".into()];
    assert_eq!(ve(&twin, &[]).is_ok(), cfg!(windows));
}

/// CF-25: a node whose operator turned `accept_build_env` off refuses any
/// job that declares build-script variables, and only those.
#[test]
fn accept_build_env_false_refuses_declared_build_variables() {
    let none = |_: &str| false;
    let refuse = Policy {
        peer_host: "h",
        accept_env: &[],
        node_has: &none,
        case_insensitive: false,
        accept_build_env: false,
    };
    let mut s = spec(vec![("CF_BUILT", plain("yes"))], &[]);
    s.build_env = vec!["CF_BUILT".into()];
    assert!(validate_env(&s, &refuse).is_err());
    let plain_job = spec(vec![("CARGO_PKG_NAME", plain("x"))], &[]);
    assert_eq!(validate_env(&plain_job, &refuse), Ok(()));
    let accept = Policy {
        accept_build_env: true,
        ..refuse
    };
    assert_eq!(validate_env(&s, &accept), Ok(()));
}

/// CF-19: a declared name is accepted only when the node's operator listed
/// it (`accept_env`); the default is to refuse every declaration.
#[test]
fn declared_names_need_the_operators_allow_list() {
    let job = spec(vec![("MY_VAR", plain("v"))], &["MY_VAR"]);
    assert!(ve(&job, &[]).is_err(), "nothing accepted by default");
    assert!(ve(&job, &["OTHER"]).is_err());
    // Case-insensitive on Windows only; on Unix `my_var` is another variable.
    assert_eq!(
        ve(&job, &["my_var"]).is_ok(),
        cfg!(windows),
        "names compare case-insensitively on Windows only"
    );
    // A name that is only declared (not set in env) is refused too.
    let declared_only = spec(vec![], &["MY_VAR"]);
    assert!(ve(&declared_only, &[]).is_err());
}

/// `-C` keys cargo really passes (taken from `cargo build -v` of the test
/// fixture and the usual RUSTFLAGS) stay accepted.
#[test]
fn real_cargo_codegen_flags_pass() {
    for c in [
        "embed-bitcode=no",
        "debug-assertions=off",
        "debuginfo=2",
        "opt-level=3",
        "opt-level=s",
        "overflow-checks=on",
        "codegen-units=16",
        "panic=abort",
        "strip=debuginfo",
        "lto=thin",
        "split-debuginfo=packed",
        "metadata=a293107b07e6888e",
        "extra-filename=-4467f462d3a319e5",
        "prefer-dynamic",
        "target-feature=+crt-static",
        "target-cpu=x86-64-v3",
        "relocation-model=pic",
        "code-model=small",
        "force-frame-pointers=yes",
        "symbol-mangling-version=v0",
        "linker=link.exe",
        "linker-flavor=gcc",
        "link-arg=-fuse-ld=lld",
    ] {
        let mut a = good();
        a.push(p("-C"));
        a.push(p(c));
        assert_eq!(va(&a), Ok(()), "-C {c}");
    }
}

/// CF-19: any `-C` key outside the allow-list is refused, including the
/// ones that write files or start programs.
#[test]
fn unknown_codegen_keys_are_refused() {
    for c in [
        "instrument-coverage",
        "instrument-coverage=all",
        "llvm-args=-time-passes",
        "remark=all",
        "passes=x",
        "no-prepopulate-passes",
        "save-temps",
        "ar=x",
        "dlltool=x",
        "profile-generate",
        "profile-use=x",
        "link-self-contained=yes",
        "linker-plugin-lto",
        "pgo-gen=x",
        "some-future-option=1",
        "opt-level=/etc/x",
        "opt-level=@file",
    ] {
        let mut a = good();
        a.push(p("-C"));
        a.push(p(c));
        assert!(va(&a).is_err(), "-C {c} must be refused");
        let mut b = good();
        b.push(p(&format!("-C{c}")));
        assert!(va(&b).is_err(), "-C{c} must be refused");
    }
}

/// CF-19: link arguments reach a linker only for a proc macro; there they
/// need the submitter's host and no path.
#[test]
fn link_args_are_judged_by_what_gets_linked() {
    let with = |crate_type: &str, arg: &str| {
        let mut a = good();
        let value = a
            .iter_mut()
            .find(|arg| matches!(arg, Arg::Plain(s) if s == "lib"))
            .unwrap();
        *value = p(crate_type);
        a.push(p("-C"));
        a.push(p(arg));
        a
    };
    // A library is not linked: nothing to check.
    assert_eq!(va(&with("rlib", "link-arg=-Wl,-rpath,/opt/lib")), Ok(()));
    // Proc-macro linking is host-only, including for a same-host legacy peer.
    assert!(va(&with("proc-macro", "link-arg=-fuse-ld=lld")).is_err());
    assert!(va(&with("proc-macro", "link-args=-Wl,--as-needed -pthread")).is_err());
    // With a path (either separator), whatever it names.
    for bad in [
        "link-arg=-Wl,-rpath,/opt/lib",
        "link-arg=-LC:\\libs",
        "link-arg=-L/usr/lib",
        "link-args=-fuse-ld=/usr/bin/evil",
        "link-arg=@rsp",
    ] {
        assert!(va(&with("proc-macro", bad)).is_err(), "{bad}");
    }
    // From a different host the arguments are not meant for this linker.
    let a = with("proc-macro", "link-arg=-fuse-ld=lld");
    assert!(validate_args(&a, false).is_err());
    assert_eq!(validate_args(&with("rlib", "link-arg=-x"), false), Ok(()));
}

#[test]
fn cross_host_jobs_cannot_compile_or_load_a_proc_macro() {
    let mut job = spec(vec![], &[]);
    let policy = Policy {
        peer_host: "aarch64-apple-darwin",
        accept_env: &[],
        node_has: &|_| false,
        case_insensitive: false,
        accept_build_env: true,
    };
    assert!(validate_spec(&job, &policy).is_ok());
    job.args.push(p("--crate-type=proc-macro"));
    assert!(validate_spec(&job, &policy).is_err());
    job.args.pop();
    job.inputs.push(input(r"C:\w\deps\pm.dll", b"fixture"));
    assert!(validate_spec(&job, &policy).is_err());
}

fn input(path: &str, content: &[u8]) -> InputFile {
    InputFile {
        path: cp(path),
        hash: crate::proto::BlobHash::of(content),
        size: content.len() as u64,
        executable: false,
    }
}

/// CF-19: names that are the same file on a case-insensitive file system
/// must not carry different content.
#[test]
fn inputs_that_collide_on_a_case_insensitive_sandbox_are_refused() {
    let with = |inputs: Vec<InputFile>| {
        let mut s = spec(vec![], &[]);
        s.inputs = inputs;
        s
    };
    let case = with(vec![
        input(r"C:\w\Src\a.rs", b"one"),
        input(r"C:\w\src\A.rs", b"two"),
    ]);
    assert!(check_collisions(&case, true).is_err(), "case");
    // A case-sensitive file system keeps them apart.
    assert_eq!(check_collisions(&case, false), Ok(()));
    // The same content under both spellings is one file: fine.
    let same = with(vec![
        input(r"C:\w\Src\a.rs", b"one"),
        input(r"C:\w\src\A.rs", b"one"),
    ]);
    assert_eq!(check_collisions(&same, true), Ok(()));
    // Non-ASCII case folding and Unicode normalization (composed and decomposed).
    let upper = with(vec![
        input("C:\\w\\\u{c4}.rs", b"one"),
        input("C:\\w\\\u{e4}.rs", b"two"),
    ]);
    assert!(check_collisions(&upper, true).is_err(), "non-ASCII case");
    let nfc = with(vec![
        input("C:\\w\\caf\u{e9}.rs", b"one"),
        input("C:\\w\\cafe\u{301}.rs", b"two"),
    ]);
    assert!(check_collisions(&nfc, true).is_err(), "NFC against NFD");
    assert_eq!(check_collisions(&nfc, false), Ok(()));
    // Fail closed: names that only look alike after the reduction are refused too.
    let alike = with(vec![
        input("C:\\w\\\u{e9}.rs", b"one"),
        input("C:\\w\\\u{e8}.rs", b"two"),
    ]);
    assert!(check_collisions(&alike, true).is_err());
    // Unrelated names, a plain non-ASCII path and one name twice with one content pass.
    let ok = with(vec![
        input("C:\\Users\\Ren\u{e9}e\\p\\a.rs", b"one"),
        input("C:\\Users\\Ren\u{e9}e\\p\\b.rs", b"two"),
        input("C:\\Users\\Renee\\p\\a.rs", b"three"),
        input(r"C:\w\x.rs", b"4"),
        input(r"C:\w\x.rs", b"4"),
    ]);
    assert_eq!(check_collisions(&ok, true), Ok(()));
    // The very same path with two contents is refused everywhere.
    let dup = with(vec![input(r"C:\w\x.rs", b"1"), input(r"C:\w\x.rs", b"2")]);
    assert!(check_collisions(&dup, false).is_err());
}

/// CF-19: the crate name of the spec is a valid name and the one in the arguments.
#[test]
fn the_crate_name_must_be_valid_and_match_the_arguments() {
    let mut s = spec(vec![], &[]);
    s.crate_name = "x".into();
    assert_eq!(check_crate_name(&s), Ok(()));
    for bad in [
        "",
        "a-b",
        "a b",
        "x\n[ERROR] forged",
        "x\u{1b}[31m",
        "../x",
        "x/y",
        &"n".repeat(MAX_CRATE_NAME + 1),
    ] {
        s.crate_name = bad.into();
        assert!(check_crate_name(&s).is_err(), "{bad:?}");
    }
    // A valid name that is not the one being compiled.
    s.crate_name = "other".into();
    assert!(check_crate_name(&s).is_err());
    // Both spellings of the flag count.
    s.args = vec![Arg::Plain("--crate-name=other".into())];
    assert_eq!(check_crate_name(&s), Ok(()));
    // Unicode letters are valid in a crate name.
    s.crate_name = "caf\u{e9}".into();
    s.args = vec![
        Arg::Plain("--crate-name".into()),
        Arg::Plain("caf\u{e9}".into()),
    ];
    assert_eq!(check_crate_name(&s), Ok(()));
}

#[test]
fn executor_accepts_the_submitter_total_input_limit() {
    assert_eq!(MAX_MATERIALIZED_BYTES, crate::inputs::MAX_TOTAL);
    let mut s = spec(vec![], &[]);
    s.inputs = (0..8)
        .map(|i| InputFile {
            path: cp(&format!(r"C:\w\f{i}.rs")),
            hash: crate::proto::BlobHash([0; 32]),
            size: 256 * 1024 * 1024,
            executable: false,
        })
        .collect();
    assert_eq!(check_caps(&s), Ok(()));
    s.inputs[0].size += 1;
    assert!(check_caps(&s).is_err());
}

#[test]
fn caps_apply_before_anything_is_written() {
    let mut s = spec(vec![], &[]);
    let f = |i: usize, size: u64| InputFile {
        path: cp(&format!(r"C:\w\f{i}.rs")),
        hash: crate::proto::BlobHash([0; 32]),
        size,
        executable: false,
    };
    s.inputs = (0..MAX_INPUT_FILES + 1).map(|i| f(i, 1)).collect();
    assert!(check_caps(&s).is_err());
    s.inputs = vec![f(0, MAX_MATERIALIZED_BYTES), f(1, 1)];
    assert!(check_caps(&s).is_err());
    s.inputs = vec![f(0, MAX_MATERIALIZED_BYTES)];
    assert_eq!(check_caps(&s), Ok(()));
    s.dirs = (0..MAX_DIRS + 1)
        .map(|i| cp(&format!(r"C:\w\d{i}")))
        .collect();
    assert!(check_caps(&s).is_err());
}

#[test]
fn metadata_only_binary_and_test_peer_guards_require_explicit_nonlinking_outputs() {
    for kind in [
        vec!["--crate-type", "bin"],
        vec![],
        vec!["--test"],
        vec!["--crate-type=lib", "--test"],
    ] {
        let mut args = vec![
            p("--crate-name=probe"),
            p("src/main.rs"),
            p("--out-dir=target"),
        ];
        args.extend(kind.into_iter().map(p));
        let mut metadata = args.clone();
        metadata.push(p("--emit=metadata,dep-info"));
        assert_eq!(va(&metadata), Ok(()), "{metadata:?}");
        assert!(va(&args).is_err(), "default output must not link on a peer");
        for emit in [
            "--emit=metadata,link",
            "--emit=dep-info,link",
            "--emit=obj",
            "--emit=",
        ] {
            let mut linking = args.clone();
            linking.push(p(emit));
            assert!(va(&linking).is_err(), "{linking:?}");
        }
    }
}

#[test]
fn executable_jobs_require_a_profile_and_cannot_relax_retention_host_or_cache_policy() {
    let mut job = spec(vec![], &[]);
    job.toolchain.host = crate::msvc_linking::TARGET.into();
    job.target = job.toolchain.host.clone();
    job.args = vec![
        p("--crate-name=x"),
        p("--crate-type=bin"),
        p("--emit=dep-info,link"),
        p("--out-dir"),
        Arg::Path(job.out_dir.clone()),
        p(&format!("--target={}", job.target)),
        p("-Clink-arg=/Brepro"),
        p("-Clink-arg=/DEBUG:NONE"),
        Arg::PrefixedPath {
            prefix: "-Clinker=".into(),
            path: cp(r"C:\rust\rust-lld.exe"),
        },
        Arg::Path(cp(r"C:\w\main.rs")),
    ];
    job.no_retain = true;
    job.needs_host = true;
    job.link_profile = Some(crate::proto::BlobHash::of(b"profile"));
    let none = |_: &str| false;
    let policy = Policy {
        peer_host: crate::msvc_linking::TARGET,
        accept_env: &[],
        node_has: &none,
        case_insensitive: true,
        accept_build_env: true,
    };
    // The old profile is no longer admitted, even when it is otherwise a
    // fully valid same-host controlled link.
    assert!(validate_spec(&job, &policy).is_err());
    let mut proc_macro = job.clone();
    proc_macro.inputs.push(crate::proto::InputFile {
        path: cp(r"C:\w\macro.dll"),
        hash: crate::proto::BlobHash::of(b"macro"),
        size: 5,
        executable: false,
    });
    assert!(validate_spec(&proc_macro, &policy).is_err());
    let mut no_profile = job.clone();
    no_profile.link_profile = None;
    assert!(validate_spec(&no_profile, &policy).is_err());
    let mut retained = job.clone();
    retained.no_retain = false;
    assert!(validate_spec(&retained, &policy).is_err());
    let mut cross_host = job.clone();
    cross_host.needs_host = false;
    assert!(validate_spec(&cross_host, &policy).is_err());
    let mut shared = job.clone();
    shared.shared_cache = true;
    assert!(validate_spec(&shared, &policy).is_err());
    let mut native = job.clone();
    native.args.push(p("-lnative"));
    assert!(validate_spec(&native, &policy).is_err());
    let mut metadata = job;
    metadata.args = good();
    assert!(validate_spec(&metadata, &policy).is_err());
}

#[test]
fn legacy_same_host_proc_macro_without_profile_is_rejected() {
    let mut job = spec(vec![], &[]);
    job.toolchain.host = crate::msvc_linking::TARGET.into();
    job.target = job.toolchain.host.clone();
    job.args = vec![
        p("--crate-name=legacy_macro"),
        p("--crate-type=proc-macro"),
        p("--emit=dep-info,link"),
        p("--out-dir"),
        Arg::Path(job.out_dir.clone()),
        p(&format!("--target={}", job.target)),
        Arg::Path(cp(r"C:\w\macro.rs")),
    ];
    job.link_profile = None;
    let policy = Policy {
        peer_host: crate::msvc_linking::TARGET,
        accept_env: &[],
        node_has: &|_| false,
        case_insensitive: true,
        accept_build_env: true,
    };
    assert!(validate_spec(&job, &policy).is_err());
}

#[test]
fn vectorization_switches_are_independently_guarded() {
    for key in ["no-vectorize-loops", "no-vectorize-slp"] {
        for flags in [
            vec![p("-C"), p(key)],
            vec![p(&format!("-C{key}"))],
            vec![p("--codegen"), p(key)],
            vec![p(&format!("--codegen={key}"))],
        ] {
            let mut args = good();
            args.extend(flags);
            assert_eq!(va(&args), Ok(()));
            assert_eq!(validate_args(&args, false), Ok(()));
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
                vec![p("-C"), p(&format!("{key}={value}"))],
                vec![p(&format!("-C{key}={value}"))],
                vec![p("--codegen"), p(&format!("{key}={value}"))],
                vec![p(&format!("--codegen={key}={value}"))],
            ] {
                let mut args = good();
                args.extend(flags);
                assert!(va(&args).is_err(), "forged explicit value: {args:?}");
            }
        }
        let mut args = good();
        args.extend([
            p("-C"),
            Arg::PrefixedPath {
                prefix: format!("{key}="),
                path: cp(r"C:\input"),
            },
        ]);
        assert!(va(&args).is_err(), "forged mapped value");
        let mut args = good();
        args.push(Arg::PrefixedPath {
            prefix: format!("--codegen={key}="),
            path: cp(r"C:\input"),
        });
        assert!(va(&args).is_err(), "forged attached mapped value");
    }
}
