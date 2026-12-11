use super::*;

mod input_cost;

#[tokio::test]
async fn newline_free_diagnostic_is_bounded_and_rejected() {
    let (write, read) = tokio::io::duplex(4096);
    let (tx, mut rx) = mpsc::channel(1);
    let reader = spawn_reader(read, tx, false);
    let writer = tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let mut write = write;
        let _ = write
            .write_all(&vec![
                b'x';
                crabfarm_compiler::artifacts::MAX_DIAGNOSTIC_LINE + 1
            ])
            .await;
    });
    assert!(matches!(rx.recv().await, Some(Line::Oversized)));
    reader.await.unwrap();
    writer.await.unwrap();
}
use crate::proto::{InputFile, PathStyle};
use crate::toolchain::{self, Toolchains};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const KEY: [u8; 32] = [42; 32];
const OWNER: NodeId = NodeId([9; 16]);

fn cp(p: &Path) -> ClientPath {
    ClientPath::from_local(p, Path::new(".")).expect("absolute test path")
}

fn active_toolchain(data: &Path) -> Installed {
    let id = toolchain::query(Path::new("rustc")).unwrap();
    let tc = Toolchains::scan(data, false).unwrap();
    tc.list()
        .into_iter()
        .find(|t| t.id.same_compiler(&id))
        .expect("active toolchain")
}

struct Fixture {
    cleanup: crate::cleanup::Cleanup,
    _tmp: tempfile::TempDir,
    root: PathBuf,
    jobs: PathBuf,
    store: BlobStore,
    js: NodeJobserver,
    tc: Installed,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    // Everything under one temp dir; the "client" tree is `proj`.
    let root = tmp.path().join("proj");
    std::fs::create_dir_all(&root).unwrap();
    let store = BlobStore::open(&tmp.path().join("cache"), u64::MAX).unwrap();
    let tc = active_toolchain(tmp.path());
    let jobs = tmp.path().join("jobs");
    Fixture {
        cleanup: crate::cleanup::Cleanup::new().unwrap(),
        root,
        jobs,
        store,
        js: NodeJobserver::new(2).unwrap(),
        tc,
        _tmp: tmp,
    }
}

/// A one-file lib crate job with a warning in its source.
fn lib_spec(f: &Fixture, src: &str, no_retain: bool) -> JobSpec {
    let lib = f.root.join("src").join("lib.rs");
    let out = f.root.join("out");
    let data = src.as_bytes();
    let hash = BlobHash::of(data);
    f.store.put(OWNER, &KEY, &hash, data).unwrap();
    let arg = |s: &str| Arg::Plain(s.to_string());
    JobSpec {
        job_id: JobId([1; 16]),
        toolchain: f.tc.id.clone(),
        target: f.tc.id.host.clone(),
        args: vec![
            arg("--crate-name"),
            arg("fixture"),
            arg("--edition=2021"),
            Arg::Path(cp(&lib)),
            arg("--crate-type"),
            arg("lib"),
            arg("--emit=dep-info,metadata,link"),
            arg("--error-format=json"),
            arg("--json=artifacts,diagnostic-rendered-ansi"),
            arg("--out-dir"),
            Arg::Path(cp(&out)),
            arg("--target"),
            arg(&f.tc.id.host),
            arg("-C"),
            arg("extra-filename=-abc"),
        ],
        cwd: cp(&f.root),
        env: vec![("CARGO_MANIFEST_DIR".into(), EnvValue::Path(cp(&f.root)))],
        inputs: vec![InputFile {
            path: cp(&lib),
            hash,
            size: data.len() as u64,
            executable: false,
        }],
        extra_env: Vec::new(),
        build_env: Vec::new(),
        dirs: vec![cp(&out)],
        out_dir: cp(&out),
        crate_name: "fixture".into(),
        no_retain,
        needs_host: false,
        cache_paths: Vec::new(),
        shared_cache: false,
        link_profile: None,
    }
}

fn ctx<'a>(f: &'a Fixture, timeout: Duration) -> ExecContext<'a> {
    ExecContext {
        cleanup: &f.cleanup,
        jobs_dir: f.jobs.clone(),
        store: &f.store,
        jobserver: &f.js,
        owner: OWNER,
        key: KEY,
        timeout,
        accept_env: &[],
        accept_build_env: true,
    }
}

async fn collect(
    c: &ExecContext<'_>,
    spec: &JobSpec,
    tc: &Installed,
    cancel: CancellationToken,
) -> (anyhow::Result<()>, Vec<ExecEvent>) {
    let (tx, mut rx) = mpsc::channel(1024);
    let res = run(c, spec, tc, tx, cancel).await;
    let mut evs = Vec::new();
    while let Some(e) = rx.recv().await {
        evs.push(e);
    }
    (res, evs)
}

const SRC: &str = "pub fn answer() -> u32 {\n    let unused = 1;\n    42\n}\n";

/// Sandbox paths can push a large workspace invocation beyond CreateProcessW's
/// 32,767 UTF-16 code-unit limit even when Cargo's original command fits.
#[cfg(windows)]
#[tokio::test]
async fn builds_lib_with_long_windows_command_line() {
    let f = fixture();
    let src = r#"#[cfg(not(cf_check = "spaces Ω \"quoted\" \\ tail"))]
compile_error!("cfg argument changed");
pub fn answer() -> u32 { 42 }
"#;
    let mut spec = lib_spec(&f, src, false);
    spec.args.push(Arg::Plain(
        r#"--cfg=cf_check="spaces Ω \"quoted\" \\ tail""#.into(),
    ));
    let padding: Vec<_> = (0..500)
        .map(|i| format!("--cfg=cf_padding=\"{i}_{}\"", "x".repeat(64)))
        .collect();
    // Even without quoting, paths or remaps, these exceed the OS limit.
    assert!(
        padding
            .iter()
            .map(|arg| arg.encode_utf16().count())
            .sum::<usize>()
            > 32_767
    );
    spec.args.extend(padding.into_iter().map(Arg::Plain));
    let c = ctx(&f, Duration::from_secs(120));
    let (res, evs) = collect(&c, &spec, &f.tc, CancellationToken::new()).await;
    res.unwrap();
    assert!(matches!(evs.last(), Some(ExecEvent::Exit(0))), "{evs:?}");
    assert!(evs.iter().any(|event| matches!(
        event, ExecEvent::Output { path, .. } if path.path.ends_with(".rlib")
    )));
    assert!(std::fs::read_dir(&f.jobs).unwrap().next().is_none());
}

#[tokio::test]
async fn builds_lib_end_to_end() {
    let f = fixture();
    let spec = lib_spec(&f, SRC, false);
    let c = ctx(&f, Duration::from_secs(120));
    let (res, evs) = collect(&c, &spec, &f.tc, CancellationToken::new()).await;
    res.unwrap();

    assert!(matches!(evs.first(), Some(ExecEvent::Started)));
    assert!(
        matches!(evs.last(), Some(ExecEvent::Exit(0))),
        "events: {evs:?}"
    );
    let names: Vec<String> = evs
        .iter()
        .filter_map(|e| match e {
            ExecEvent::Output { path, .. } => {
                Some(path.path.rsplit(['\\', '/']).next().unwrap().to_string())
            }
            _ => None,
        })
        .collect();
    assert!(
        names.contains(&"libfixture-abc.rmeta".to_string()),
        "{names:?}"
    );
    assert!(
        names.contains(&"libfixture-abc.rlib".to_string()),
        "{names:?}"
    );
    assert!(names.contains(&"fixture-abc.d".to_string()), "{names:?}");
    // Each file exactly once: a file already sent with its final content is not repeated.
    let mut sorted = names.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "duplicate outputs: {names:?}");

    // The rmeta Output precedes the stderr line announcing it.
    let rmeta_out = evs
        .iter()
        .position(|e| matches!(e, ExecEvent::Output { path, .. } if path.path.ends_with(".rmeta")))
        .unwrap();
    let rmeta_note = evs
            .iter()
            .position(|e| matches!(e, ExecEvent::Stderr(l) if l.contains("\"artifact\"") && l.contains("rmeta")))
            .expect("rmeta artifact line");
    assert!(
        rmeta_out < rmeta_note,
        "Output must come before its notification"
    );

    // Paths: client paths only.
    let sandbox_root = f.jobs.to_string_lossy().replace('/', "\\");
    let client_root = cp(&f.root).path;
    let mut saw_warning = false;
    for e in &evs {
        match e {
            ExecEvent::Stderr(l) => {
                assert!(!l.contains(&sandbox_root), "sandbox path leaked: {l}");
                if l.contains("unused variable") {
                    saw_warning = true;
                    // JSON-escaped backslashes are fine: compare on the unescaped text.
                    let v: serde_json::Value = serde_json::from_str(l).unwrap();
                    let rendered = v["rendered"].as_str().unwrap();
                    assert!(rendered.contains("lib.rs"), "{rendered}");
                    assert!(
                        v["spans"][0]["file_name"]
                            .as_str()
                            .unwrap()
                            .starts_with(&client_root),
                        "{l}"
                    );
                }
            }
            ExecEvent::Output { path, data, hash } if path.path.ends_with(".d") => {
                let text = String::from_utf8(data.clone()).unwrap();
                assert!(
                    !text.contains(&sandbox_root),
                    "dep-info leaked the sandbox: {text}"
                );
                assert!(text.contains("lib.rs"));
                assert_eq!(*hash, BlobHash::of(data));
            }
            _ => {}
        }
    }
    assert!(saw_warning, "no warning diagnostic in {evs:?}");

    // Outputs were stored for the owner; the sandbox is gone.
    for e in &evs {
        if let ExecEvent::Output { hash, data, .. } = e {
            assert_eq!(f.store.get(OWNER, &KEY, hash).unwrap(), *data);
        }
    }
    assert!(
        !f.jobs.join(job_hex(OWNER, &spec.job_id)).exists(),
        "sandbox not deleted"
    );
}

/// macOS CI installs the Windows target explicitly. An ordinary library should
/// generate Windows code on the Mac without invoking a Windows linker.
#[cfg(any(windows, unix))]
#[tokio::test]
#[ignore = "requires the x86_64-pc-windows-msvc rustup target"]
async fn executor_compiles_windows_client_library() {
    portable_client_library(PathStyle::Windows, "x86_64-pc-windows-msvc").await;
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires the aarch64-apple-darwin rustup target"]
async fn executor_compiles_macos_client_library() {
    portable_client_library(PathStyle::Posix, "aarch64-apple-darwin").await;
}

#[cfg(any(unix, windows))]
async fn portable_client_library(style: PathStyle, target: &str) {
    let f = fixture();
    assert!(f.tc.targets.iter().any(|t| t == target), "install {target}");
    let (root, separator, arch, os) = if style == PathStyle::Windows {
        (r"C:\crabfarm ci", '\\', "x86_64", "windows")
    } else {
        ("/crabfarm ci", '/', "aarch64", "macos")
    };
    let source = format!(
        "#[cfg(not(all(target_arch = \"{arch}\", target_os = \"{os}\")))]\n\
         compile_error!(\"wrong target\");\nmod helper;\n\
         pub fn names() -> (&'static str, &'static str) {{ (file!(), helper::name()) }}\n{SRC}"
    );
    let mut spec = lib_spec(&f, &source, true);
    let client_path = |path: &str| ClientPath::parse(style, &format!("{root}/{path}")).unwrap();
    let primary = format!("src{separator}lib.rs");
    let child_name = format!("src{separator}helper.rs");
    let input = client_path(&primary);
    spec.cwd = ClientPath::parse(style, root).unwrap();
    let relative_out = format!("build{separator}out");
    spec.out_dir = client_path(&relative_out);
    spec.toolchain.host = target.into();
    spec.target = target.into();
    spec.inputs[0].path = input;
    let child = b"// include native APIs, as ring and httparse document.\ninclude!(\"included.rs\");\n#[cfg(feature = \"bindgen\")] include!(concat!(env!(\"OUT_DIR\"), \"/bindings.rs\"));";
    let hash = BlobHash::of(child);
    f.store.put(OWNER, &KEY, &hash, child).unwrap();
    spec.inputs.push(InputFile {
        path: client_path(&child_name),
        hash,
        size: child.len() as u64,
        executable: false,
    });
    let included_name = format!("src{separator}included.rs");
    let included = b"pub fn name() -> &'static str { file!() }";
    let hash = BlobHash::of(included);
    f.store.put(OWNER, &KEY, &hash, included).unwrap();
    spec.inputs.push(InputFile {
        path: client_path(&included_name),
        hash,
        size: included.len() as u64,
        executable: false,
    });
    // Package collection also ships unused Rust source. This exceeds the old
    // remap budget and Windows' command-line limit, exercising response files.
    let unused = b"// include native APIs";
    let hash = BlobHash::of(unused);
    f.store.put(OWNER, &KEY, &hash, unused).unwrap();
    for index in 0..168 {
        spec.inputs.push(InputFile {
            path: client_path(&format!(
                "unused/long_module_name/nested_module/source_{index}.rs"
            )),
            hash,
            size: unused.len() as u64,
            executable: false,
        });
    }
    spec.dirs = vec![spec.out_dir.clone()];
    spec.env.clear();
    spec.args = vec![
        Arg::Plain("--crate-name=fixture".into()),
        Arg::Plain("--crate-type=lib".into()),
        Arg::Plain("--emit=dep-info,metadata,link".into()),
        Arg::Plain("--error-format=json".into()),
        Arg::Plain("--json=artifacts".into()),
        Arg::Plain(primary.clone()),
        Arg::Plain("--out-dir".into()),
        Arg::Plain(relative_out.clone()),
        Arg::Plain(format!("--target={target}")),
    ];
    let (result, events) = collect(
        &ctx(&f, Duration::from_secs(30)),
        &spec,
        &f.tc,
        CancellationToken::new(),
    )
    .await;
    result.unwrap();
    assert!(
        matches!(events.last(), Some(ExecEvent::Exit(0))),
        "{events:?}"
    );
    for name in ["libfixture.rmeta", "libfixture.rlib", "fixture.d"] {
        let expected = client_path(&format!("{relative_out}/{name}"));
        let data = events
            .iter()
            .find_map(|event| match event {
                ExecEvent::Output { path, data, hash } if path == &expected => {
                    assert_eq!(BlobHash::of(data), *hash);
                    Some(data)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {name}"));
        if name.ends_with(".d") {
            let dep_info = std::str::from_utf8(data).unwrap();
            assert!(
                dep_info.contains(&format!("{relative_out}{separator}fixture.d:")),
                "{dep_info}"
            );
            for source in [&primary, &child_name, &included_name] {
                assert!(
                    dep_info
                        .lines()
                        .any(|line| line.strip_suffix(':') == Some(source)),
                    "{dep_info}"
                );
            }
        } else if name.ends_with(".rlib") {
            for source in [&primary, &included_name] {
                assert!(
                    data.windows(source.len())
                        .any(|bytes| bytes == source.as_bytes()),
                    "missing file!() path {source}"
                );
            }
        }
    }

    if style != crate::paths::host_style() {
        assert!(events.iter().any(|e| matches!(e, ExecEvent::Stderr(line)
            if crate::rewrite::artifact(line).is_some_and(|(path, emit)|
                emit == "metadata" && path == client_path(&format!("{relative_out}/libfixture.rmeta")).path))));
        // An include! path can have different observable spelling on the two
        // hosts. Refuse it before starting rustc or sending any artifacts.
        let source = b"include!(\"nested/file.rs\");";
        let hash = BlobHash::of(source);
        f.store.put(OWNER, &KEY, &hash, source).unwrap();
        spec.inputs[0].hash = hash;
        spec.inputs[0].size = source.len() as u64;
        let (result, events) = collect(
            &ctx(&f, Duration::from_secs(30)),
            &spec,
            &f.tc,
            CancellationToken::new(),
        )
        .await;
        assert!(result.unwrap_err().to_string().contains("source inclusion"));
        assert!(events.is_empty(), "{events:?}");
    }
}

#[tokio::test]
async fn outputs_are_collected_without_artifact_notifications() {
    // Human error format, no --json=artifacts: only the exit-time scan finds the files.
    let f = fixture();
    let mut spec = lib_spec(&f, SRC, false);
    spec.args.retain(|a| !matches!(a, Arg::Plain(s) if s.starts_with("--json=") || s.starts_with("--error-format=")));
    let c = ctx(&f, Duration::from_secs(120));
    let (res, evs) = collect(&c, &spec, &f.tc, CancellationToken::new()).await;
    res.unwrap();
    let mut names: Vec<String> = evs
        .iter()
        .filter_map(|e| match e {
            ExecEvent::Output { path, .. } => {
                Some(path.path.rsplit(['\\', '/']).next().unwrap().to_string())
            }
            _ => None,
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            "fixture-abc.d",
            "libfixture-abc.rlib",
            "libfixture-abc.rmeta"
        ]
    );
    let n = evs.len();
    assert!(matches!(evs[n - 1], ExecEvent::Exit(0)));
    assert!(
        matches!(evs[n - 2], ExecEvent::Output { .. }),
        "outputs come right before Exit"
    );
    // Human diagnostics carry the client path too.
    let client_root = cp(&f.root).path;
    assert!(
        evs.iter()
            .any(|e| matches!(e, ExecEvent::Stderr(l) if l.contains(&client_root))),
        "{evs:?}"
    );
    let sandbox_root = f.jobs.to_string_lossy().replace('/', "\\");
    assert!(
        !evs.iter()
            .any(|e| matches!(e, ExecEvent::Stderr(l) if l.contains(&sandbox_root)))
    );
}

#[tokio::test]
async fn no_retain_deletes_input_blobs_and_stores_no_outputs() {
    let f = fixture();
    let spec = lib_spec(&f, SRC, true);
    let c = ctx(&f, Duration::from_secs(120));
    let (res, evs) = collect(&c, &spec, &f.tc, CancellationToken::new()).await;
    res.unwrap();
    assert!(matches!(evs.last(), Some(ExecEvent::Exit(0))));
    assert!(!f.store.has(OWNER, &spec.inputs[0].hash), "input blob kept");
    for e in &evs {
        if let ExecEvent::Output { hash, .. } = e {
            assert!(!f.store.has(OWNER, hash), "output stored despite no_retain");
        }
    }
}

#[tokio::test]
async fn compile_error_yields_exit_code_and_cleans_up() {
    let f = fixture();
    let spec = lib_spec(&f, "pub fn broken( {\n", false);
    let c = ctx(&f, Duration::from_secs(120));
    let (res, evs) = collect(&c, &spec, &f.tc, CancellationToken::new()).await;
    res.unwrap();
    assert!(
        matches!(evs.last(), Some(ExecEvent::Exit(code)) if *code != 0),
        "{evs:?}"
    );
    assert!(
        evs.iter()
            .any(|e| matches!(e, ExecEvent::Stderr(l) if l.contains("error")))
    );
    assert!(
        !evs.iter().any(|e| matches!(e, ExecEvent::Output { .. })),
        "outputs after a failed compile"
    );
    assert!(!f.jobs.join(job_hex(OWNER, &spec.job_id)).exists());
}

/// A stand-in "rustc" that just sleeps: a tiny program compiled with the
/// real rustc, so the kill path is exercised without any CPU load.
fn fake_sleeper(f: &Fixture) -> Installed {
    let dir = f._tmp.path().join("fake");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("sleeper.rs");
    std::fs::write(
        &src,
        "fn main() { std::thread::sleep(std::time::Duration::from_secs(120)); }",
    )
    .unwrap();
    let exe = dir.join(if cfg!(windows) {
        "sleeper.exe"
    } else {
        "sleeper"
    });
    let st = std::process::Command::new(&f.tc.rustc)
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
    Installed {
        rustc: exe,
        ..f.tc.clone()
    }
}

/// A stand-in "rustc" that starts a sleeping grandchild (like rustc starting
/// a linker) and records its pid in the file named by CRABFARM_TEST_PIDFILE.
fn fake_with_grandchild(f: &Fixture) -> Installed {
    let dir = f._tmp.path().join("fakegc");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("parent.rs");
    std::fs::write(
            &src,
            r#"
use std::process::{Command, Stdio};
fn main() {
    if std::env::args().any(|a| a == "--grandchild") {
        std::thread::sleep(std::time::Duration::from_secs(120));
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let child = Command::new(exe).arg("--grandchild").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    std::fs::write(std::env::var("CRABFARM_TEST_PIDFILE").unwrap(), child.id().to_string()).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(120));
}
"#,
        )
        .unwrap();
    let exe = dir.join(if cfg!(windows) {
        "parent.exe"
    } else {
        "parent"
    });
    let st = std::process::Command::new(&f.tc.rustc)
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
    Installed {
        rustc: exe,
        ..f.tc.clone()
    }
}

#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain Win32 queries on a handle opened and closed here.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        ok != 0 && code == 259 // STILL_ACTIVE
    }
}

#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks existence.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

/// CF-9: on timeout the whole process tree ends, not only rustc, and the
/// sandbox is removed.
/// CF-10: a crate that embeds its manifest dir (`env!`) carries the sandbox
/// path; the job reports it instead of sending any output.
#[tokio::test]
async fn output_with_the_sandbox_path_is_reported_not_sent() {
    let f = fixture();
    let src = "pub const DIR: &str = env!(\"CARGO_MANIFEST_DIR\");\n";
    let spec = lib_spec(&f, src, false);
    let c = ctx(&f, Duration::from_secs(120));
    let (res, evs) = collect(&c, &spec, &f.tc, CancellationToken::new()).await;
    let err = res.unwrap_err();
    assert_eq!(
        err.downcast_ref::<ExecAborted>(),
        Some(&ExecAborted::Tainted),
        "{err:#}"
    );
    assert!(
        evs.iter().any(|e| matches!(e, ExecEvent::Tainted(_))),
        "{evs:?}"
    );
    assert!(
        !evs.iter().any(|e| matches!(e, ExecEvent::Exit(_))),
        "{evs:?}"
    );
    // Nothing after the report, and nothing of this job stays in the store.
    let n = evs
        .iter()
        .position(|e| matches!(e, ExecEvent::Tainted(_)))
        .unwrap();
    assert!(
        !evs[n + 1..]
            .iter()
            .any(|e| matches!(e, ExecEvent::Output { .. })),
        "{evs:?}"
    );
    for e in &evs {
        if let ExecEvent::Output { hash, .. } = e {
            assert!(!f.store.has(OWNER, hash), "tainted job left an output blob");
        }
    }
    assert!(!f.jobs.join(job_hex(OWNER, &spec.job_id)).exists());
}

/// CF-29: a proc-macro built for macOS gets a neutral install name; other
/// crate types and targets get nothing.
#[test]
fn mac_proc_macros_get_a_neutral_install_name() {
    let f = fixture();
    let mut spec = lib_spec(&f, SRC, false);
    assert!(dylib_install_name_args(&spec).is_empty(), "plain lib");
    for a in &mut spec.args {
        if matches!(a, Arg::Plain(s) if s == "lib") {
            *a = Arg::Plain("proc-macro".into());
        }
    }
    spec.target = "aarch64-apple-darwin".into();
    assert_eq!(
        dylib_install_name_args(&spec),
        vec![
            "-C".to_string(),
            "link-arg=-Wl,-install_name,@rpath/libfixture-abc.dylib".to_string()
        ]
    );
    spec.target = "x86_64-pc-windows-msvc".into();
    assert!(dylib_install_name_args(&spec).is_empty(), "other target");

    // A comma in extra-filename would start another linker argument inside
    // the one `-Wl,` value: such a job gets no install-name flag at all.
    spec.target = "aarch64-apple-darwin".into();
    for a in &mut spec.args {
        if let Arg::Plain(s) = a
            && s.starts_with("extra-filename=")
        {
            *s = "extra-filename=-x,-sectcreate,a,b,f".into();
        }
    }
    assert!(
        dylib_install_name_args(&spec).is_empty(),
        "unsafe extra-filename must not reach the linker"
    );
}

#[test]
fn only_debug_symbol_files_skip_the_scan() {
    let p = |s: &str| ClientPath {
        style: PathStyle::Windows,
        path: s.into(),
    };
    assert!(scan_exempt(&p(r"C:\t\derive_mac-1.PDB")));
    assert!(scan_exempt(&p(r"C:\t\derive_mac-1.dll.exp")));
    for s in [
        r"C:\t\libx-1.rlib",
        r"C:\t\libx-1.rmeta",
        r"C:\t\x-1.d",
        r"C:\t\x.dll",
        r"C:\t\pdb",
        r"C:\t\x.pdb.rlib",
    ] {
        assert!(!scan_exempt(&p(s)), "{s}");
    }
}

#[test]
fn needles_cover_both_separators_and_the_prefixed_form() {
    let map = SandboxMap::new(PathBuf::from("E:/data/jobs/aa-bb/root"));
    let n: Vec<String> = sandbox_needles(&map)
        .into_iter()
        .map(|b| String::from_utf8(b).unwrap())
        .collect();
    if cfg!(windows) {
        assert!(n.contains(&r"E:\data\jobs\aa-bb\root".to_string()), "{n:?}");
        assert!(n.contains(&"E:/data/jobs/aa-bb/root".to_string()), "{n:?}");
        assert!(
            n.contains(&r"\\?\E:\data\jobs\aa-bb\root".to_string()),
            "{n:?}"
        );
    } else {
        assert!(n.contains(&"E:/data/jobs/aa-bb/root".to_string()), "{n:?}");
    }
    assert!(contains_bytes(
        b"xx\0E:/data/jobs/aa-bb/root/C/a\0",
        b"E:/data/jobs/aa-bb/root"
    ));
    assert!(!contains_bytes(
        b"E:/data/jobs/aa-bb/roo",
        b"E:/data/jobs/aa-bb/root"
    ));
    assert!(!contains_bytes(b"", b"x"));
    assert!(
        contains_bytes(b"EEE:/x", b"E:/x"),
        "a false start must not hide the match"
    );
}

/// CF-10 (from CF-14): the inputs of a running job survive the `no_retain`
/// cleanup of another job that shares the blob.
#[tokio::test]
async fn running_job_keeps_its_inputs_when_another_job_cleans_up() {
    let f = fixture();
    let fake = fake_sleeper(&f);
    let spec = lib_spec(&f, SRC, false);
    let hash = spec.inputs[0].hash;
    let cancel = CancellationToken::new();
    let c = ctx(&f, Duration::from_secs(120));
    let running = {
        let (spec, fake, cancel) = (spec.clone(), fake.clone(), cancel.clone());
        let c = ctx(&f, Duration::from_secs(120));
        async move {
            // The receiver must live as long as the job: a closed channel cancels it.
            let (tx, _rx) = mpsc::channel(1024);
            run(&c, &spec, &fake, tx, cancel).await
        }
    };
    let other = async {
        let dir = f.jobs.join(job_hex(OWNER, &spec.job_id));
        for _ in 0..100 {
            if dir.join("r").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // A second job (another id, `no_retain`) shares the blob and finishes.
        let mut second = lib_spec(&f, SRC, true);
        second.job_id = JobId([2; 16]);
        let (res, _) = collect(&c, &second, &f.tc, CancellationToken::new()).await;
        res.unwrap();
        assert!(
            f.store.has(OWNER, &hash),
            "the running job's input was deleted"
        );
        cancel.cancel();
    };
    let (res, ()) = tokio::join!(running, other);
    assert!(res.is_err());
    // The cleanup the second job asked for happens once nobody needs the blob.
    assert!(
        !f.store.has(OWNER, &hash),
        "deferred removal never happened"
    );
}

#[tokio::test]
async fn timeout_kills_grandchildren_and_removes_the_sandbox() {
    let f = fixture();
    let fake = fake_with_grandchild(&f);
    let pidfile = f._tmp.path().join("grandchild.pid");
    let mut spec = lib_spec(&f, SRC, false);
    spec.extra_env.push("CRABFARM_TEST_PIDFILE".into());
    spec.env.push((
        "CRABFARM_TEST_PIDFILE".into(),
        EnvValue::Plain(pidfile.to_string_lossy().into_owned()),
    ));
    let accept = vec!["CRABFARM_TEST_PIDFILE".to_string()];
    let mut c = ctx(&f, Duration::from_millis(3000));
    c.accept_env = &accept;
    let (res, _evs) = collect(&c, &spec, &fake, CancellationToken::new()).await;
    let err = res.unwrap_err();
    assert_eq!(
        err.downcast_ref::<ExecAborted>(),
        Some(&ExecAborted::Timeout),
        "{err:#}"
    );
    let pid: u32 = std::fs::read_to_string(&pidfile)
        .expect("the fake rustc started its grandchild")
        .trim()
        .parse()
        .unwrap();
    let mut alive = true;
    for _ in 0..50 {
        alive = pid_alive(pid);
        if !alive {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if alive {
        // Clean up our own recorded grandchild before failing the test.
        #[cfg(windows)]
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        #[cfg(unix)]
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    assert!(!alive, "the grandchild survived the timeout");
    assert!(
        !f.jobs.join(job_hex(OWNER, &spec.job_id)).exists(),
        "sandbox not deleted"
    );
}

/// CF-9: a second request with the same (owner, job id) is refused and must
/// not wipe the running job's sandbox; another owner with the same id is fine.
#[tokio::test]
async fn duplicate_job_is_refused_without_touching_the_running_one() {
    let f = fixture();
    let fake = fake_sleeper(&f);
    let spec = lib_spec(&f, SRC, false);
    let dir = f.jobs.join(job_hex(OWNER, &spec.job_id));
    assert_ne!(
        job_hex(OWNER, &spec.job_id),
        job_hex(NodeId([8; 16]), &spec.job_id)
    );

    let cancel = CancellationToken::new();
    let first = {
        let c = ctx(&f, Duration::from_secs(120));
        let (spec, fake, cancel) = (spec.clone(), fake.clone(), cancel.clone());
        async move {
            // The receiver must live as long as the job: a closed channel cancels it.
            let (tx, _rx) = mpsc::channel(1024);
            run(&c, &spec, &fake, tx, cancel).await
        }
    };
    let canceller = async {
        // Wait until the first job has its sandbox, then try the duplicate.
        for _ in 0..100 {
            if dir.join("r").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(dir.join("r").exists(), "first job never started");
        let marker = dir.join("r").join("marker");
        std::fs::write(&marker, b"alive").unwrap();
        let c = ctx(&f, Duration::from_secs(120));
        let (res, evs) = collect(&c, &spec, &fake, CancellationToken::new()).await;
        let msg = format!("{:#}", res.expect_err("duplicate must be refused"));
        assert!(msg.contains("already running"), "{msg}");
        assert!(evs.is_empty());
        assert!(
            marker.exists(),
            "the duplicate wiped the running job's sandbox"
        );
        cancel.cancel();
    };
    let (res, ()) = tokio::join!(first, canceller);
    assert_eq!(
        res.unwrap_err().downcast_ref::<ExecAborted>(),
        Some(&ExecAborted::Cancelled)
    );
    assert!(!dir.exists());
}

/// CF-9: a directory that cannot be removed at once is retried until it can.
#[cfg(windows)]
#[test]
fn locked_directory_is_removed_once_the_lock_goes() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("job");
    std::fs::create_dir_all(&dir).unwrap();
    // share_mode(0): nobody may delete or open the file while this handle lives.
    let held = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(dir.join("locked.rs"))
        .unwrap();
    assert!(
        std::fs::remove_dir_all(&dir).is_err(),
        "the lock must block the removal"
    );
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        drop(held);
    });
    assert!(retry_remove(
        &dir,
        20,
        Duration::from_millis(100),
        Duration::from_millis(200)
    ));
    assert!(!dir.exists());
    releaser.join().unwrap();
    // And it gives up (returns false) while the lock stays.
    let dir2 = d.path().join("job2");
    std::fs::create_dir_all(&dir2).unwrap();
    let _held = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(dir2.join("locked.rs"))
        .unwrap();
    assert!(!retry_remove(
        &dir2,
        3,
        Duration::from_millis(10),
        Duration::from_millis(10)
    ));
    assert!(dir2.exists());
}

#[test]
fn sweep_removes_leftover_sandboxes() {
    let d = tempfile::tempdir().unwrap();
    let jobs = d.path().join("jobs");
    std::fs::create_dir_all(jobs.join("aa-bb").join("root").join("C")).unwrap();
    std::fs::write(
        jobs.join("aa-bb").join("root").join("C").join("secret.rs"),
        b"plaintext",
    )
    .unwrap();
    std::fs::write(jobs.join("stray-file"), b"x").unwrap();
    sweep_jobs(&jobs);
    assert_eq!(std::fs::read_dir(&jobs).unwrap().count(), 0);
}

#[tokio::test]
async fn timeout_kills_child_and_cleans_up() {
    let f = fixture();
    let fake = fake_sleeper(&f);
    let spec = lib_spec(&f, SRC, false);
    let c = ctx(&f, Duration::from_millis(600));
    let started = std::time::Instant::now();
    let (res, evs) = collect(&c, &spec, &fake, CancellationToken::new()).await;
    let err = res.unwrap_err();
    assert_eq!(
        err.downcast_ref::<ExecAborted>(),
        Some(&ExecAborted::Timeout),
        "{err:#}"
    );
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(matches!(evs.first(), Some(ExecEvent::Started)));
    assert!(!evs.iter().any(|e| matches!(e, ExecEvent::Exit(_))));
    assert!(
        !f.jobs.join(job_hex(OWNER, &spec.job_id)).exists(),
        "sandbox not deleted after timeout"
    );
}

#[tokio::test]
async fn cancel_kills_child_and_cleans_up() {
    let f = fixture();
    let fake = fake_sleeper(&f);
    let spec = lib_spec(&f, SRC, false);
    let c = ctx(&f, Duration::from_secs(120));
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        c2.cancel();
    });
    let (res, _evs) = collect(&c, &spec, &fake, cancel).await;
    let err = res.unwrap_err();
    assert_eq!(
        err.downcast_ref::<ExecAborted>(),
        Some(&ExecAborted::Cancelled)
    );
    assert!(!f.jobs.join(job_hex(OWNER, &spec.job_id)).exists());
}

#[test]
fn missing_inputs_lists_absent_blobs_once() {
    let f = fixture();
    let mut spec = lib_spec(&f, SRC, false);
    let ghost = BlobHash::of(b"never stored");
    for n in ["a.rs", "b.rs"] {
        spec.inputs.push(InputFile {
            path: cp(&f.root.join(n)),
            hash: ghost,
            size: 12,
            executable: false,
        });
    }
    let c = ctx(&f, Duration::from_secs(1));
    assert_eq!(missing_inputs(&c, &spec), vec![ghost]);
}

#[test]
fn build_vars_are_filtered_system_vars_kept() {
    for n in [
        "CARGO_HOME",
        "cargo_pkg_name",
        "RUSTFLAGS",
        "RUSTC_WRAPPER",
        "RUSTDOCFLAGS",
        "OUT_DIR",
        "DEP_X_Y",
        "TARGET",
        "HOST",
        "PROFILE",
        "NUM_JOBS",
        "OPT_LEVEL",
        "DEBUG",
        "MAKEFLAGS",
        "MFLAGS",
        "CARGO_MAKEFLAGS",
        // CF-28: the peer's own deployment target must not reach a job.
        "MACOSX_DEPLOYMENT_TARGET",
        "iphoneos_deployment_target",
    ] {
        assert!(is_build_var(n), "{n}");
    }
    for n in [
        "PATH",
        "SystemRoot",
        "LIB",
        "INCLUDE",
        "RUSTUP_HOME",
        "TEMP",
        "HOME",
    ] {
        assert!(!is_build_var(n), "{n}");
    }
}

/// CF-8: a hostile spec is refused before rustc starts or anything is written.
#[tokio::test]
async fn hostile_specs_are_refused_before_anything_runs() {
    let f = fixture();
    let escape = f._tmp.path().join("escaped");
    let escape_arg = escape.to_string_lossy().into_owned();
    let c = ctx(&f, Duration::from_secs(120));
    type Mutate = Box<dyn Fn(&mut JobSpec)>;
    let hostile: Vec<Mutate> = vec![
        Box::new({
            let e = escape_arg.clone();
            move |s| s.args.push(Arg::Plain(format!("--out-dir={e}")))
        }),
        Box::new({
            let e = escape_arg.clone();
            move |s| {
                s.args
                    .extend([Arg::Plain("-o".into()), Arg::Plain(e.clone())])
            }
        }),
        Box::new({
            let e = escape_arg.clone();
            move |s| s.args.push(Arg::Plain(format!("--emit=link={e}")))
        }),
        Box::new(|s| {
            s.args.extend([
                Arg::Plain("-C".into()),
                Arg::Plain("linker=evil-linker".into()),
                Arg::Plain("-C".into()),
                Arg::Plain("incremental=x".into()),
            ])
        }),
        Box::new(|s| s.args.push(Arg::Plain("@argfile.txt".into()))),
        Box::new(|s| s.args.push(Arg::Plain("-Zunstable-options".into()))),
        Box::new(|s| {
            s.env
                .push(("PATH".into(), EnvValue::Plain("C:\\evil".into())))
        }),
        Box::new(|s| {
            s.env
                .push(("RUSTC_WRAPPER".into(), EnvValue::Plain("evil".into())))
        }),
        Box::new(|s| {
            s.env
                .push(("LD_PRELOAD".into(), EnvValue::Plain("evil.so".into())))
        }),
        Box::new(|s| {
            s.env
                .push(("UNDECLARED_NAME".into(), EnvValue::Plain("x".into())))
        }),
    ];
    for (n, mutate) in hostile.iter().enumerate() {
        let mut spec = lib_spec(&f, SRC, false);
        mutate(&mut spec);
        let (res, evs) = collect(&c, &spec, &f.tc, CancellationToken::new()).await;
        let err = res.expect_err(&format!("case {n} must be refused"));
        assert!(
            format!("{err:#}").contains("job refused"),
            "case {n}: {err:#}"
        );
        assert!(evs.is_empty(), "case {n}: events {evs:?}");
        assert!(
            !escape.exists(),
            "case {n}: rustc wrote outside the sandbox"
        );
    }
}

/// CF-19: two inputs whose names are one file on this sandbox file system
/// must not both be written; the job is refused before anything is.
#[tokio::test]
async fn colliding_inputs_are_refused_on_a_case_insensitive_sandbox() {
    let f = fixture();
    if !sandbox_case_insensitive(&f.jobs) {
        return; // a case-sensitive file system keeps them apart
    }
    let c = ctx(&f, Duration::from_secs(120));
    let mut spec = lib_spec(&f, SRC, false);
    let mut twin = spec.inputs[0].clone();
    twin.path = ClientPath::parse(twin.path.style, &twin.path.path.to_uppercase())
        .expect("upper-case twin");
    twin.hash = BlobHash::of(b"different content");
    assert_ne!(twin.path, spec.inputs[0].path);
    spec.inputs.push(twin);
    let (res, evs) = collect(&c, &spec, &f.tc, CancellationToken::new()).await;
    let err = res.expect_err("a collision must be refused");
    assert!(format!("{err:#}").contains("job refused"), "{err:#}");
    assert!(evs.is_empty(), "{evs:?}");
}

#[test]
fn linker_path_is_dropped_unless_this_peer_has_it() {
    let f = fixture();
    let map = SandboxMap::new(f.jobs.join("x").join("root"));
    let exe_dir = f._tmp.path().join("tools");
    std::fs::create_dir_all(&exe_dir).unwrap();
    let link = exe_dir.join(if cfg!(windows) { "link.exe" } else { "link" });
    std::fs::write(&link, b"x").unwrap();
    let other = exe_dir.join(if cfg!(windows) { "evil.exe" } else { "evil" });
    std::fs::write(&other, b"x").unwrap();

    let render = |path: &Path, host: &str| {
        let mut spec = lib_spec(&f, SRC, false);
        spec.toolchain.host = host.to_string();
        spec.args.push(Arg::Plain("-C".into()));
        spec.args.push(Arg::PrefixedPath {
            prefix: "linker=".into(),
            path: cp(path),
        });
        spec.args.push(Arg::PrefixedPath {
            prefix: "-Clinker=".into(),
            path: cp(path),
        });
        render_job_args(&spec, &map, &f.tc, &f.jobs)
    };
    let same = f.tc.id.host.clone();
    let count = |args: &[String]| args.iter().filter(|a| a.contains("linker=")).count();
    // Same host, known linker that exists: kept as the native path.
    let kept = render(&link, &same);
    assert_eq!(count(&kept), 2, "{kept:?}");
    assert!(
        kept.iter()
            .any(|a| a == &format!("-Clinker={}", cp(&link).path))
    );
    // The argument after a dropped `-C` must not be left dangling.
    // Different host, missing file, unknown program, file inside the job sandboxes: dropped.
    assert_eq!(count(&render(&link, "other-host-triple")), 0);
    assert_eq!(count(&render(&exe_dir.join("missing.exe"), &same)), 0);
    assert_eq!(count(&render(&other, &same)), 0);
    let inside = f.jobs.join("x").join("root").join("cc");
    std::fs::create_dir_all(inside.parent().unwrap()).unwrap();
    std::fs::write(&inside, b"x").unwrap();
    assert_eq!(count(&render(&inside, &same)), 0);
    let dropped = render(&other, &same);
    for (i, a) in dropped.iter().enumerate() {
        if a == "-C" {
            assert!(
                dropped.get(i + 1).is_some_and(|n| !n.starts_with('-')),
                "dangling -C: {dropped:?}"
            );
        }
    }
}

#[test]
fn rejects_escaping_paths() {
    let f = fixture();
    let mut spec = lib_spec(&f, SRC, false);
    spec.inputs[0].path = ClientPath {
        style: PathStyle::Posix,
        path: "/a/../../etc/x".into(),
    };
    let map = SandboxMap::new(f.jobs.join("x").join("root"));
    assert!(validate_paths(&spec, &map).is_err());
}

#[tokio::test]
async fn job_env_excludes_node_build_vars() {
    // Set in this process: if it leaked into rustc, `env!` in the source would see it.
    // SAFETY-free approach: use a variable name unique to this test and check via option_env!.
    let f = fixture();
    unsafe { std::env::set_var("CARGO_CRABFARM_LEAK_PROBE", "leaked") };
    let src = "pub const P: Option<&str> = option_env!(\"CARGO_CRABFARM_LEAK_PROBE\");\npub const Q: Option<&str> = option_env!(\"CARGO_PKG_DESCRIPTION\");\n";
    let mut spec = lib_spec(&f, src, false);
    spec.env.push((
        "CARGO_PKG_DESCRIPTION".into(),
        EnvValue::Plain("yes".into()),
    ));
    let c = ctx(&f, Duration::from_secs(120));
    let (res, evs) = collect(&c, &spec, &f.tc, CancellationToken::new()).await;
    res.unwrap();
    // option_env! reads are recorded as env-dep lines in the .d file.
    let dep = evs
        .iter()
        .find_map(|e| match e {
            ExecEvent::Output { path, data, .. } if path.path.ends_with(".d") => {
                Some(String::from_utf8(data.clone()).unwrap())
            }
            _ => None,
        })
        .unwrap();
    assert!(
        dep.contains("# env-dep:CARGO_CRABFARM_LEAK_PROBE\n")
            || dep.contains("# env-dep:CARGO_CRABFARM_LEAK_PROBE\r\n"),
        "{dep}"
    );
    assert!(
        !dep.contains("CARGO_CRABFARM_LEAK_PROBE=leaked"),
        "node variable leaked: {dep}"
    );
    assert!(dep.contains("CARGO_PKG_DESCRIPTION=yes"), "{dep}");
    unsafe { std::env::remove_var("CARGO_CRABFARM_LEAK_PROBE") };
}

#[test]
fn jobserver_resize_keeps_existing_generation_alive() {
    let server = NodeJobserver::new(2).unwrap();
    let old = server.snapshot();
    let held = old.acquire().unwrap();
    server.resize(4).unwrap();
    assert_eq!(server.snapshot().available().unwrap(), 4);
    assert_eq!(old.available().unwrap(), 1);
    drop(held);
    assert_eq!(old.available().unwrap(), 2);
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[tokio::test]
async fn executable_profile_mismatch_is_refused_before_running_rustc() {
    let f = fixture();
    let linker =
        f.tc.rustc
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe");
    let mut spec = lib_spec(&f, "fn main() {}", true);
    spec.args = vec![
        Arg::Plain("--crate-name=fixture".into()),
        Arg::Plain("--crate-type=bin".into()),
        Arg::Plain("--emit=dep-info,link".into()),
        Arg::Plain("--out-dir".into()),
        Arg::Path(spec.out_dir.clone()),
        Arg::Plain(format!("--target={}", f.tc.id.host)),
        Arg::Plain("-Clink-arg=/Brepro".into()),
        Arg::Plain("-Clink-arg=/DEBUG:NONE".into()),
        Arg::PrefixedPath {
            prefix: "-Clinker=".into(),
            path: cp(&linker),
        },
        Arg::Path(spec.inputs[0].path.clone()),
    ];
    spec.needs_host = true;
    spec.link_profile = Some(BlobHash::of(
        b"different compiler or native library installation",
    ));
    let (result, events) = collect(
        &ctx(&f, Duration::from_secs(120)),
        &spec,
        &f.tc,
        CancellationToken::new(),
    )
    .await;
    assert!(format!("{:#}", result.unwrap_err()).contains("link profile changed"));
    assert!(
        events.is_empty(),
        "a mismatched profile must not run rustc or publish artifacts"
    );
    spec.link_profile = None;
    assert!(validate_spec(&spec, &[], true, &f.tc.id.host, &f.jobs).is_err());
    spec.link_profile = Some(BlobHash::of(b"profile"));
    spec.args.iter_mut().for_each(|arg| {
        if let Arg::PrefixedPath { path, .. } = arg {
            *path = cp(&f.root.join("rust-lld.exe"));
        }
    });
    let map = SandboxMap::new(f.jobs.join("checked-linker"));
    assert!(super::command::checked_link_args(&spec, &map, &f.tc, &f.jobs).is_err());
}

#[test]
fn cross_style_source_remaps_support_registry_sized_packages() {
    let f = fixture();
    let mut spec = lib_spec(&f, SRC, true);
    let style = if crate::paths::host_style() == PathStyle::Windows {
        PathStyle::Posix
    } else {
        PathStyle::Windows
    };
    let root = if style == PathStyle::Windows {
        r"C:\registry\src\index\large-package"
    } else {
        "/registry/src/index/large-package"
    };
    spec.cwd = ClientPath::parse(style, root).unwrap();
    spec.inputs = (0..168)
        .map(|index| InputFile {
            path: ClientPath::parse(
                style,
                &format!("{root}/src/long_module_name/nested_module/source_{index}.rs"),
            )
            .unwrap(),
            hash: BlobHash::of(b""),
            size: 0,
            executable: false,
        })
        .collect();
    let map = SandboxMap::new(f.jobs.join("r"));
    let mut remaps = Vec::new();
    let mut args = vec![map.render(&spec.inputs[0].path)];
    super::portable::Portable::prepare(&spec, &map, &mut args, &mut remaps).unwrap();
    assert!(
        remaps
            .iter()
            .map(|(from, to)| from.len() + to.len() + 25)
            .sum::<usize>()
            > 16 * 1024
    );
}
