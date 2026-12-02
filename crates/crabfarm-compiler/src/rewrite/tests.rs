use super::*;

const SB: &str = r"E:\jobs\j1\root\C";

fn win() -> Rewriter {
    Rewriter::new(vec![(SB.to_string(), r"C:\".to_string())], true)
}

#[test]
fn text_replaces_prefix_and_converts_slashes_in_token() {
    let r = win();
    assert_eq!(
        r.text(r"  --> E:\jobs\j1\root\C\proj/src/lib.rs:2:9"),
        r"  --> C:\proj\src\lib.rs:2:9"
    );
    // Token ends at `:digit`, whitespace, quotes, `)` and `,`; later slashes stay.
    assert_eq!(
        r.text(r"E:\jobs\j1\root\C\a/b.rs:3 and 1/2"),
        r"C:\a\b.rs:3 and 1/2"
    );
    assert_eq!(
        r.text(r#"see "E:\jobs\j1\root\C\a/b" or a/b"#),
        r#"see "C:\a\b" or a/b"#
    );
    assert_eq!(r.text(r"(E:\jobs\j1\root\C\a/b), x/y"), r"(C:\a\b), x/y");
    assert_eq!(r.text(r"E:\jobs\j1\root\C\a/b, x/y"), r"C:\a\b, x/y");
}

#[test]
fn text_respects_boundaries() {
    let r = win();
    // Not a path component boundary.
    assert_eq!(r.text(r"E:\jobs\j1\root\Cx\a"), r"E:\jobs\j1\root\Cx\a");
    assert_eq!(r.text(r"xE:\jobs\j1\root\C\a"), r"xE:\jobs\j1\root\C\a");
    // The bare root alone keeps its separator.
    assert_eq!(r.text(r"in E:\jobs\j1\root\C"), r"in C:\");
    assert_eq!(r.text("nothing here"), "nothing here");
}

#[test]
fn text_handles_verbatim_prefix_and_mixed_separators() {
    let r = win();
    assert_eq!(r.text(r"\\?\E:\jobs\j1\root\C\x\y.rs"), r"C:\x\y.rs");
    assert_eq!(r.text(r"E:/jobs/j1/root/C/x/y.rs"), r"C:\x\y.rs");
}

#[test]
fn longest_prefix_wins() {
    let r = Rewriter::new(
        vec![
            (r"E:\j\root\C".into(), r"C:\".into()),
            (r"E:\j\root\UNC\srv\share".into(), r"\\srv\share".into()),
        ],
        true,
    );
    assert_eq!(
        r.text(r"E:\j\root\UNC\srv\share\a/b.rs"),
        r"\\srv\share\a\b.rs"
    );
    assert_eq!(r.text(r"E:\j\root\C\a/b.rs"), r"C:\a\b.rs");
}

#[test]
fn posix_client_from_posix_peer() {
    let r = Rewriter::new(vec![("/data/jobs/j1/root/_".into(), "/".into())], false);
    assert_eq!(
        r.text("--> /data/jobs/j1/root/_/home/me/src/lib.rs:1:1"),
        "--> /home/me/src/lib.rs:1:1"
    );
}

#[test]
fn posix_client_from_windows_peer_converts_backslashes() {
    let r = Rewriter::new(vec![(r"E:\jobs\j1\root\_".into(), "/".into())], false);
    assert_eq!(
        r.text(r"--> E:\jobs\j1\root\_\home\me\lib.rs:1:1"),
        "--> /home/me/lib.rs:1:1"
    );
}

// Shape of a real `--error-format=json --json=diagnostic-rendered-ansi` line.
fn json_diag() -> String {
    let rendered = "\u{1b}[0m\u{1b}[1m\u{1b}[33mwarning\u{1b}[0m\u{1b}[0m\u{1b}[1m: unused variable: `x`\u{1b}[0m\n\
\u{20}\u{20}\u{1b}[0m\u{1b}[0m\u{1b}[1m\u{1b}[38;5;12m--> \u{1b}[0m\u{1b}[0mE:\\jobs\\j1\\root\\C\\proj/src/lib.rs:2:9\u{1b}[0m\n";
    serde_json::json!({
        "$message_type": "diagnostic",
        "message": "unused variable: `x`",
        "code": {"code": "unused_variables", "explanation": null},
        "level": "warning",
        "spans": [{
            "file_name": r"E:\jobs\j1\root\C\proj\src\lib.rs",
            "byte_start": 10, "byte_end": 11, "line_start": 2, "line_end": 2,
            "column_start": 9, "column_end": 10, "is_primary": true,
            "text": [{"text": "    let x = 1;", "highlight_start": 9, "highlight_end": 10}],
            "label": null, "suggested_replacement": null,
            "expansion": null
        }],
        "children": [{
            "message": "defined in E:\\jobs\\j1\\root\\C\\proj\\src\\lib.rs",
            "code": null, "level": "note",
            "spans": [{"file_name": r"E:\jobs\j1\root\C\dep\src\lib.rs"}],
            "children": [], "rendered": null
        }],
        "rendered": rendered
    })
    .to_string()
}

#[test]
fn json_diagnostic_is_rewritten_recursively() {
    let out = win().stderr_line(&json_diag());
    assert!(!out.contains("jobs"), "sandbox path left in: {out}");
    let v: Value = serde_json::from_str(&out).expect("still json");
    assert_eq!(v["spans"][0]["file_name"], r"C:\proj\src\lib.rs");
    assert_eq!(
        v["children"][0]["spans"][0]["file_name"],
        r"C:\dep\src\lib.rs"
    );
    assert_eq!(
        v["children"][0]["message"],
        r"defined in C:\proj\src\lib.rs"
    );
    let rendered = v["rendered"].as_str().expect("rendered");
    // ANSI escapes survive, the path after one is rewritten, slashes converted.
    assert!(
        rendered.contains("\u{1b}[0mC:\\proj\\src\\lib.rs:2:9\u{1b}[0m"),
        "{rendered:?}"
    );
    // Numbers and nulls untouched.
    assert_eq!(v["spans"][0]["byte_start"], 10);
    assert!(v["code"]["explanation"].is_null());
    assert!(!out.contains('\n'), "compact single line");
}

#[test]
fn json_line_without_sandbox_paths_is_returned_unchanged() {
    let line = r#"{"b": 1,   "a":"x"}"#;
    assert_eq!(win().stderr_line(line), line);
}

#[test]
fn invalid_json_falls_back_to_text() {
    let line = r"{ not json E:\jobs\j1\root\C\a/b.rs";
    assert_eq!(win().stderr_line(line), r"{ not json C:\a\b.rs");
}

#[test]
fn rendered_text_lines() {
    let r = win();
    assert_eq!(
        r.stderr_line(r"error: couldn't read `E:\jobs\j1\root\C\p\x.rs`: nope"),
        r"error: couldn't read `C:\p\x.rs`: nope"
    );
    assert_eq!(r.stderr_line(" 2 |     let x = 1;"), " 2 |     let x = 1;");
}

#[test]
fn artifact_notifications() {
    assert_eq!(
        artifact(r#"{"artifact":"C:\\t\\libfoo-1.rmeta","emit":"metadata"}"#),
        Some((r"C:\t\libfoo-1.rmeta".to_string(), "metadata".to_string()))
    );
    assert_eq!(
        artifact(r#"{"emit":"link","artifact":"/t/libfoo.rlib"}"#),
        Some(("/t/libfoo.rlib".into(), "link".into()))
    );
    // CF-25: a key spelled with a unicode escape is the same key.
    let bs = char::from(92u8);
    let escaped_key = format!(r#"{{"{bs}u0061rtifact":"/t/libfoo.rmeta","emit":"metadata"}}"#);
    assert_eq!(
        artifact(&escaped_key),
        Some(("/t/libfoo.rmeta".into(), "metadata".into()))
    );
    let escaped_emit = format!(r#"{{"artifact":"/t/libfoo.rmeta","{bs}u0065mit":"metadata"}}"#);
    assert_eq!(
        artifact(&escaped_emit),
        Some(("/t/libfoo.rmeta".into(), "metadata".into()))
    );
    assert_eq!(artifact(&json_diag()), None);
    assert_eq!(artifact("warning: x"), None);
    assert_eq!(artifact(r#"{"artifact":"x"}"#), None);
    assert_eq!(artifact(r#"{"artifact":1,"emit":"link"}"#), None);
}

#[test]
fn dep_info_rewrites_paths_keeps_escapes_and_env_lines() {
    let r = win();
    let d = "E:\\jobs\\j1\\root\\C\\t\\libfoo-1.rmeta: E:\\jobs\\j1\\root\\C\\p\\src/lib.rs E:\\jobs\\j1\\root\\C\\my\\ dir/x.rs\r\n\
E:\\jobs\\j1\\root\\C\\p\\src/lib.rs:\n\
\n\
# env-dep:CARGO_PKG_NAME=foo\n\
# env-dep:OUT_DIR=E:\\jobs\\j1\\root\\C\\o\n\
# env-dep:HOME\n";
    let out = r.dep_info(d);
    let want = "C:\\t\\libfoo-1.rmeta: C:\\p\\src\\lib.rs C:\\my\\ dir\\x.rs\r\n\
C:\\p\\src\\lib.rs:\n\
\n\
# env-dep:CARGO_PKG_NAME=foo\n\
# env-dep:OUT_DIR=C:\\o\n\
# env-dep:HOME\n";
    assert_eq!(out, want);
}

#[test]
fn dep_info_matches_prefix_with_escaped_space() {
    let r = Rewriter::new(vec![(r"E:\my data\root\C".into(), r"C:\".into())], true);
    let out = r.dep_info("E:\\my\\ data\\root\\C\\a\\ b/c.rs: x\n");
    assert_eq!(out, "C:\\a\\ b\\c.rs: x\n");
}

#[test]
fn dep_info_posix_client_keeps_escaped_space() {
    let r = Rewriter::new(vec![(r"E:\j\root\_".into(), "/".into())], false);
    let out = r.dep_info("E:\\j\\root\\_\\home\\me\\my\\ dir\\x.rs: y\n");
    assert_eq!(out, "/home/me/my\\ dir/x.rs: y\n");
}

#[test]
fn env_dep_names() {
    let d = "a: b\r\n# env-dep:FOO=bar=baz\r\n# env-dep:BAR\n# env-dep:\n# comment\n";
    assert_eq!(env_deps(d), vec!["FOO".to_string(), "BAR".to_string()]);
    assert!(env_deps("a: b\n").is_empty());
}
