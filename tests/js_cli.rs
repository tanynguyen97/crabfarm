//! Minimal real-tool check of `crabfarm js pin` and `crabfarm js transform`.
//! Set `CRABFARM_TEST_ESBUILD` to an absolute esbuild path; without it the
//! test prints a note and passes, so the missing evidence stays visible.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn crabfarm(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crabfarm"))
        .args(args)
        .env_remove("CRABFARM_LOG")
        .output()
        .expect("run crabfarm")
}

fn s(x: &str) -> &std::ffi::OsStr {
    std::ffi::OsStr::new(x)
}

fn field(out: &Output, key: &str) -> String {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no {key} in pin output"))
        .to_string()
}

#[test]
fn pin_then_transform_through_the_cli() {
    let Some(esbuild) = std::env::var_os("CRABFARM_TEST_ESBUILD").map(PathBuf::from) else {
        eprintln!("CRABFARM_TEST_ESBUILD not set: real esbuild CLI evidence skipped");
        return;
    };
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/crabfarm-compiler/tests/fixtures/esbuild");
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("ok.js");

    let pin = crabfarm(&[s("js"), s("pin"), esbuild.as_os_str()]);
    assert_eq!(
        pin.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&pin.stderr)
    );
    let (version, hash) = (field(&pin, "version"), field(&pin, "blake3"));

    let run = |source: &str, v: &str, h: &str, out: &Path| {
        crabfarm(&[
            s("js"),
            s("transform"),
            s("--esbuild"),
            esbuild.as_os_str(),
            s("--esbuild-version"),
            s(v),
            s("--esbuild-blake3"),
            s(h),
            s("--loader"),
            s("ts"),
            s("--target"),
            s("es2019"),
            s("--out"),
            out.as_os_str(),
            fixtures.join(source).as_os_str(),
        ])
    };

    // Success: status 0, a single published file without type annotations.
    let ok = run("ok.ts", &version, &hash, &out);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(!text.contains(": number") && !text.contains("??"), "{text}");

    // esbuild's own failure: its status, diagnostics, previous output intact.
    let bad = run("broken.ts", &version, &hash, &out);
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("broken.ts"));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), text);

    // A wrong pin is status 2 and runs nothing.
    let wrong = run("ok.ts", "0.0.1", &hash, &out);
    assert_eq!(wrong.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("version mismatch"));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), text);
}
