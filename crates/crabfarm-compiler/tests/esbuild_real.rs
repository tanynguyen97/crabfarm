//! End-to-end checks of the esbuild adapter against a real, pinned esbuild.
//!
//! Set `CRABFARM_TEST_ESBUILD` to an absolute esbuild path. The test takes the
//! identity (version, BLAKE3) from that binary and pins it, then checks every
//! behavior against it. Without the variable each test prints a note and
//! passes, so the absence of real-tool evidence is visible in the output.

use crabfarm_compiler::esbuild::{
    Limits, Loader, Outcome, Target, ToolIdentity, Transform, TrustedTool, identify, transform,
};
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/esbuild")
        .join(name)
}

fn real_tool() -> Option<TrustedTool> {
    let Some(path) = std::env::var_os("CRABFARM_TEST_ESBUILD") else {
        eprintln!("CRABFARM_TEST_ESBUILD not set: real esbuild evidence skipped");
        return None;
    };
    let path = PathBuf::from(path);
    let id = identify(&path).expect("identify esbuild");
    eprintln!("esbuild {} blake3 {}", id.version, id.blake3);
    Some(TrustedTool::new(&path, &id.version, &id.blake3).unwrap())
}

fn run(
    tool: &TrustedTool,
    source: &Path,
    loader: Loader,
    target: Target,
    map: bool,
    out: &Path,
) -> Outcome {
    let request = Transform {
        source,
        loader,
        target,
        inline_sourcemap: map,
        output: out,
    };
    transform(tool, &request, &Limits::default()).unwrap()
}

fn published(outcome: Outcome) -> String {
    match outcome {
        Outcome::Published { diagnostics, .. } => diagnostics,
        other => panic!("expected a published output, got {other:?}"),
    }
}

#[test]
fn typescript_is_stripped_and_matches_a_direct_run() {
    let Some(tool) = real_tool() else { return };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("ok.js");
    published(run(
        &tool,
        &fixture("ok.ts"),
        Loader::Ts,
        Target::es(2020).unwrap(),
        false,
        &out,
    ));
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(!text.contains(": number"), "{text}");
    assert!(text.contains("reduce"), "{text}");

    // Independent invocation of the very same binary with hand-written flags.
    let source = std::fs::read(fixture("ok.ts")).unwrap();
    let direct = direct_run(
        tool.path(),
        &[
            "--loader=ts",
            "--target=es2020",
            "--sourcefile=ok.ts",
            "--color=false",
        ],
        &source,
    );
    assert_eq!(std::fs::read(&out).unwrap(), direct);
}

fn direct_run(tool: &Path, args: &[&str], stdin: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut child = Command::new(tool)
        .env_clear()
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    out.stdout
}

#[test]
fn target_lowers_syntax() {
    let Some(tool) = real_tool() else { return };
    let dir = tempfile::tempdir().unwrap();
    let low = dir.path().join("low.js");
    let high = dir.path().join("high.js");
    published(run(
        &tool,
        &fixture("ok.ts"),
        Loader::Ts,
        Target::es(2019).unwrap(),
        false,
        &low,
    ));
    published(run(
        &tool,
        &fixture("ok.ts"),
        Loader::Ts,
        Target::Esnext,
        false,
        &high,
    ));
    assert!(!std::fs::read_to_string(&low).unwrap().contains("??"));
    assert!(std::fs::read_to_string(&high).unwrap().contains("??"));
}

#[test]
fn jsx_and_tsx_transform_and_ignore_a_tsconfig_next_to_them() {
    let Some(tool) = real_tool() else { return };
    // `tests/fixtures/esbuild/tsconfig.json` asks for `jsx: preserve`. Transform
    // mode must not read it: the JSX is compiled.
    let dir = tempfile::tempdir().unwrap();
    for (name, loader) in [("view.tsx", Loader::Tsx), ("view.jsx", Loader::Jsx)] {
        let out = dir.path().join(format!("{name}.js"));
        published(run(
            &tool,
            &fixture(name),
            loader,
            Target::Esnext,
            false,
            &out,
        ));
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(text.contains("createElement"), "{name}: {text}");
        assert!(
            !text.contains("<div") && !text.contains("<span"),
            "{name}: {text}"
        );
    }
}

#[test]
fn inline_sourcemap_is_one_file_and_plain_output_has_none() {
    let Some(tool) = real_tool() else { return };
    let dir = tempfile::tempdir().unwrap();
    let with = dir.path().join("with.js");
    let without = dir.path().join("without.js");
    published(run(
        &tool,
        &fixture("plain.js"),
        Loader::Js,
        Target::Esnext,
        true,
        &with,
    ));
    published(run(
        &tool,
        &fixture("plain.js"),
        Loader::Js,
        Target::Esnext,
        false,
        &without,
    ));
    assert!(
        std::fs::read_to_string(&with)
            .unwrap()
            .contains("sourceMappingURL=data:application/json;base64,")
    );
    assert!(
        !std::fs::read_to_string(&without)
            .unwrap()
            .contains("sourceMappingURL")
    );
    let files = std::fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(files, 2, "no .map or temporary file may be written");
}

#[test]
fn an_empty_result_is_published_not_failed() {
    let Some(tool) = real_tool() else { return };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("empty.js");
    std::fs::write(&out, "stale").unwrap();
    let outcome = run(
        &tool,
        &fixture("types_only.ts"),
        Loader::Ts,
        Target::Esnext,
        false,
        &out,
    );
    assert!(matches!(outcome, Outcome::Published { .. }), "{outcome:?}");
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(!text.contains("stale"));
    assert!(
        !text.contains("interface") && !text.contains("type Id"),
        "{text}"
    );
}

#[test]
fn a_tool_failure_keeps_the_previous_output_and_reports_diagnostics() {
    let Some(tool) = real_tool() else { return };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.js");
    std::fs::write(&out, "previous good output").unwrap();
    match run(
        &tool,
        &fixture("broken.ts"),
        Loader::Ts,
        Target::Esnext,
        false,
        &out,
    ) {
        Outcome::ToolFailed { code, diagnostics } => {
            assert_eq!(code, Some(1));
            assert!(
                diagnostics.to_lowercase().contains("error"),
                "{diagnostics}"
            );
            assert!(diagnostics.contains("broken.ts"), "{diagnostics}");
        }
        other => panic!("expected a tool failure, got {other:?}"),
    }
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "previous good output"
    );
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "no temporary file"
    );
}

#[test]
fn wrong_pin_stops_before_running_and_keeps_the_output() {
    let Some(good) = real_tool() else { return };
    let ToolIdentity { version, blake3 } = good.expected().clone();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.js");
    std::fs::write(&out, "previous").unwrap();
    let request = |tool: &TrustedTool| {
        let request = Transform {
            source: &fixture("ok.ts"),
            loader: Loader::Ts,
            target: Target::Esnext,
            inline_sourcemap: false,
            output: &out,
        };
        transform(tool, &request, &Limits::default())
    };
    let wrong_version = TrustedTool::new(good.path(), "0.0.1", &blake3).unwrap();
    let error = request(&wrong_version).unwrap_err().to_string();
    assert!(error.contains("version mismatch"), "{error}");
    let wrong_hash = TrustedTool::new(good.path(), &version, &"1".repeat(64)).unwrap();
    let error = request(&wrong_hash).unwrap_err().to_string();
    assert!(error.contains("content hash mismatch"), "{error}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "previous");
}
