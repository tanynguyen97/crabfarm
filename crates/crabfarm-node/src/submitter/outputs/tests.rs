use super::*;
use crate::proto::PathStyle;
use std::path::PathBuf;

#[test]
fn relay_rejects_diagnostics_over_the_job_budget() {
    let mut relay = super::Relay::default();
    let line = "x".repeat(1024 * 1024);
    let mut rejected = false;
    for _ in 0..80 {
        if relay
            .offer(
                crate::proto::Message::Stdout { line: line.clone() },
                crate::proto::PathStyle::Posix,
            )
            .is_err()
        {
            rejected = true;
            break;
        }
    }
    assert!(rejected, "unbounded diagnostic stream accepted");
}

fn win(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Windows, s).unwrap()
}

fn posix(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Posix, s).unwrap()
}

#[test]
fn output_inside_out_dir_is_allowed() {
    let out = win(r"C:\proj\target\release\deps");
    assert!(output_allowed(
        &out,
        &[],
        &win(r"C:\proj\target\release\deps\libx-1.rlib")
    ));
    assert!(output_allowed(
        &out,
        &[],
        &win(r"C:\proj\target\release\deps\sub\x.d")
    ));
    // Windows paths compare case-insensitively.
    assert!(output_allowed(
        &out,
        &[],
        &win(r"c:\PROJ\target\release\deps\x.rmeta")
    ));
}

#[test]
fn output_outside_out_dir_is_refused() {
    let out = win(r"C:\proj\target\release\deps");
    assert!(!output_allowed(
        &out,
        &[],
        &win(r"C:\proj\target\release\deps2\x.rlib")
    ));
    assert!(!output_allowed(&out, &[], &win(r"C:\proj\src\lib.rs")));
    assert!(!output_allowed(
        &out,
        &[],
        &win(r"D:\proj\target\release\deps\x.rlib")
    ));
    assert!(!output_allowed(&out, &[], &out));
}

#[test]
fn hand_built_paths_with_dot_dot_are_refused() {
    let out = win(r"C:\proj\target\deps");
    let evil = ClientPath {
        style: PathStyle::Windows,
        path: r"C:\proj\target\deps\..\..\src\lib.rs".into(),
    };
    assert!(!output_allowed(&out, &[], &evil));
    let rel = ClientPath {
        style: PathStyle::Windows,
        path: r"deps\x.rlib".into(),
    };
    assert!(!output_allowed(&out, &[], &rel));
}

#[test]
fn produced_files_outside_out_dir_are_allowed_exactly() {
    let out = posix("/p/target/deps");
    let extra = posix("/p/other/x.rlib");
    assert!(output_allowed(&out, std::slice::from_ref(&extra), &extra));
    assert!(!output_allowed(
        &out,
        std::slice::from_ref(&extra),
        &posix("/p/other/y.rlib")
    ));
}

#[test]
fn path_style_mismatch_is_refused() {
    let out = posix("/p/target/deps");
    assert!(!output_allowed(&out, &[], &win(r"C:\p\target\deps\x.rlib")));
}

#[test]
fn staged_outputs_appear_only_on_commit_and_vanish_when_discarded() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (
        d.path().join("deps").join("liba.rlib"),
        d.path().join("deps").join("liba.rmeta"),
    );
    let names = |dir: &std::path::Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    let client = |path| ClientPath::from_local(path, d.path()).unwrap();
    let mut st = Staged::default();
    st.add(client(&a), write_temp(&a, b"rlib").unwrap());
    st.add(client(&b), write_temp(&b, b"rmeta").unwrap());
    assert!(
        !a.exists() && !b.exists(),
        "staged files must not be at their destination"
    );
    // A tainted job: everything staged is deleted, nothing is written.
    st.discard();
    assert!(
        names(&d.path().join("deps")).is_empty(),
        "{:?}",
        names(&d.path().join("deps"))
    );
    // Dropping staged files (error path) cleans up as well.
    {
        let mut lost = Staged::default();
        lost.add(client(&a), write_temp(&a, b"x").unwrap());
    }
    assert!(names(&d.path().join("deps")).is_empty());
    // A good job: both files are moved into place.
    let mut ok = Staged::default();
    ok.add(client(&a), write_temp(&a, b"rlib").unwrap());
    ok.add(client(&b), write_temp(&b, b"rmeta").unwrap());
    for frame in ok.messages().unwrap() {
        apply(frame);
    }
    assert_eq!(std::fs::read(&a).unwrap(), b"rlib");
    assert_eq!(
        names(&d.path().join("deps")),
        vec!["liba.rlib", "liba.rmeta"]
    );
}

fn notice(path: &str, emit: &str) -> Message {
    let line = serde_json::json!({ "artifact": path, "emit": emit }).to_string();
    Message::Stderr { line }
}

fn stage(r: &mut Relay, dir: &std::path::Path, name: &str, data: &[u8]) -> (PathBuf, String) {
    let dest = dir.join(name);
    let client = ClientPath::from_local(&dest, dir).expect("client path");
    let text = client.path.clone();
    r.staged.add(client, write_temp(&dest, data).unwrap());
    (dest, text)
}

fn style_of(dir: &std::path::Path) -> crate::proto::PathStyle {
    ClientPath::from_local(dir, dir).expect("client path").style
}

/// CF-16: the metadata is in place and its notice goes out while the job
/// is still running; the link artifact and everything after it waits for
/// `Exit`, files first.
#[test]
fn clean_metadata_is_relayed_before_exit_and_the_rest_waits() {
    let d = tempfile::tempdir().unwrap();
    let style = style_of(d.path());
    let mut r = Relay::default();
    let (meta, meta_c) = stage(&mut r, d.path(), "libx.rmeta", b"meta");
    let (rlib, rlib_c) = stage(&mut r, d.path(), "libx.rlib", b"rlib");
    assert!(!meta.exists());

    let out = r
        .offer(notice(&meta_c, "metadata"), style)
        .unwrap()
        .expect("metadata notice goes out at once");
    publish_early(out);
    assert_eq!(std::fs::read(&meta).unwrap(), b"meta");
    assert!(!rlib.exists(), "the link output is still staged");

    // A diagnostic after the metadata keeps its place in line.
    let w = Message::Stderr {
        line: "warning: x".into(),
    };
    assert!(r.offer(w, style).unwrap().is_some());

    // The link notice is not early: it and later frames are held.
    assert!(r.offer(notice(&rlib_c, "link"), style).unwrap().is_none());
    let late = Message::Stderr {
        line: "warning: y".into(),
    };
    assert!(r.offer(late, style).unwrap().is_none());
    assert!(!rlib.exists());

    let (mut held, _files) = r.finish(true).unwrap();
    assert_eq!(held.len(), 3);
    apply(held.remove(0));
    assert_eq!(std::fs::read(&rlib).unwrap(), b"rlib");
}

/// A notice whose file is not staged is never relayed early: cargo must
/// not see a notice before its file exists.
#[test]
fn a_notice_without_its_staged_file_is_held() {
    let d = tempfile::tempdir().unwrap();
    let style = style_of(d.path());
    let mut r = Relay::default();
    let ghost = ClientPath::from_local(&d.path().join("libghost.rmeta"), d.path()).unwrap();
    assert!(
        r.offer(notice(&ghost.path, "metadata"), style)
            .unwrap()
            .is_none()
    );
    assert_eq!(r.held.len(), 1);
}

/// CF-25: a notice a peer repeats is dropped, early or held, so cargo never
/// releases the dependents of a crate twice.
#[test]
fn a_repeated_artifact_notice_is_dropped() {
    let d = tempfile::tempdir().unwrap();
    let style = style_of(d.path());
    let mut r = Relay::default();
    let (_meta, meta_c) = stage(&mut r, d.path(), "libz.rmeta", b"meta");
    let (_rlib, rlib_c) = stage(&mut r, d.path(), "libz.rlib", b"rlib");
    publish_early(
        r.offer(notice(&meta_c, "metadata"), style)
            .unwrap()
            .unwrap(),
    );
    assert!(
        r.offer(notice(&meta_c, "metadata"), style)
            .unwrap()
            .is_none(),
        "the second metadata notice must not reach the wrapper"
    );
    assert!(r.held.is_empty(), "and it is not held for later either");
    // A different kind for the same file is a different notice.
    assert!(r.offer(notice(&rlib_c, "link"), style).unwrap().is_none());
    assert_eq!(r.held.len(), 1);
    assert!(r.offer(notice(&rlib_c, "link"), style).unwrap().is_none());
    assert_eq!(r.held.len(), 1, "a repeated held notice is dropped too");
}

/// CF-25: a notice whose keys use a JSON unicode escape is still a notice:
/// its file is staged and checked like any other, and it is not passed
/// through as ordinary stderr.
#[test]
fn an_escaped_artifact_key_is_still_a_notice() {
    let d = tempfile::tempdir().unwrap();
    let style = style_of(d.path());
    let mut r = Relay::default();
    let (meta, meta_c) = stage(&mut r, d.path(), "libq.rmeta", b"meta");
    let bs = char::from(92u8);
    let line = serde_json::json!({ "emit": "metadata", "artifact": meta_c }).to_string();
    let line = line.replace("\"artifact\"", &format!("\"{bs}u0061rtifact\""));
    assert!(line.contains("u0061rtifact"));
    let out = r
        .offer(Message::Stderr { line }, style)
        .unwrap()
        .expect("an early notice for a staged file goes out");
    publish_early(out);
    assert_eq!(std::fs::read(&meta).unwrap(), b"meta");
}

/// CF-10 with CF-16: after a taint nothing staged is written and nothing
/// held is relayed; only what was committed early stays.
#[test]
fn taint_after_an_early_metadata_keeps_only_the_clean_early_file() {
    let d = tempfile::tempdir().unwrap();
    let style = style_of(d.path());
    let mut r = Relay::default();
    let (meta, meta_c) = stage(&mut r, d.path(), "liby.rmeta", b"meta");
    let (rlib, rlib_c) = stage(&mut r, d.path(), "liby.rlib", b"tainted");
    publish_early(
        r.offer(notice(&meta_c, "metadata"), style)
            .unwrap()
            .unwrap(),
    );
    assert!(r.offer(notice(&rlib_c, "link"), style).unwrap().is_none());
    r.taint();
    assert!(meta.exists());
    assert!(!rlib.exists());
    assert!(r.held.is_empty());
    let names: Vec<_> = std::fs::read_dir(d.path()).unwrap().collect();
    assert_eq!(names.len(), 1, "no temporary file is left");
}

/// CF-19: a job stages at most `MAX_OUTPUT_FILES` files and
/// `MAX_OUTPUT_BYTES` bytes; the first output over a limit ends the job
/// (which then reruns locally and leaves nothing staged behind).
#[test]
fn staged_outputs_are_capped_by_count_and_size() {
    let mut b = OutputBudget::default();
    for _ in 0..MAX_OUTPUT_FILES {
        b.admit(1).unwrap();
    }
    assert!(b.admit(0).is_err(), "file number {}", MAX_OUTPUT_FILES + 1);

    let mut b = OutputBudget::default();
    b.admit(MAX_OUTPUT_BYTES - 10).unwrap();
    b.admit(10).unwrap();
    assert!(b.admit(1).is_err(), "one byte over the total");
    let mut b = OutputBudget::default();
    assert!(b.admit(u64::MAX).is_err(), "no overflow");
    assert!(b.admit(MAX_OUTPUT_BYTES + 1).is_err());
}

fn publish_early(delivery: Delivery) {
    let Delivery::Early {
        publication, _file, ..
    } = delivery
    else {
        panic!("expected early publication")
    };
    assert!(matches!(
        *publication,
        Message::PublishOutput { early: true, .. }
    ));
    apply(*publication);
}

fn apply(frame: Message) {
    let Message::PublishOutput { path, staged, .. } = frame else {
        panic!("expected publication")
    };
    assert!(
        !path.to_local().exists(),
        "node must never publish the staged file"
    );
    std::fs::rename(staged.to_local(), path.to_local()).unwrap();
}

#[test]
fn abandoned_publication_cannot_replace_the_local_output() {
    let d = tempfile::tempdir().unwrap();
    let mut relay = Relay::default();
    let (dest, _) = stage(&mut relay, d.path(), "lib.rlib", b"remote");
    let (frames, files) = relay.finish(true).unwrap();
    assert_eq!(frames.len(), 1);
    std::fs::write(&dest, b"local").unwrap();
    drop(files);
    assert_eq!(std::fs::read(&dest).unwrap(), b"local");
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
}
