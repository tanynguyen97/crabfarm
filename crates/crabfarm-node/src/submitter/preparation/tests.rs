use super::*;
use crate::proto::{JobId, PathStyle};

#[test]
fn is_proc_macro_crate_matches_split_and_equals_forms() {
    let make = |args: &[&str]| JobSpec {
        job_id: JobId([1; 16]),
        toolchain: crate::proto::ToolchainId {
            release: "1.99.0".into(),
            commit_hash: "0".repeat(40),
            commit_date: "2026-10-13".into(),
            host: "x86_64-pc-windows-msvc".into(),
        },
        target: "x86_64-pc-windows-msvc".into(),
        crate_name: "m".into(),
        args: args
            .iter()
            .map(|s| crate::proto::Arg::Plain((*s).into()))
            .collect(),
        env: Vec::new(),
        extra_env: Vec::new(),
        build_env: Vec::new(),
        cwd: posix("/p"),
        out_dir: posix("/p/target/deps"),
        inputs: Vec::new(),
        dirs: Vec::new(),
        no_retain: false,
        needs_host: false,
        cache_paths: Vec::new(),
        shared_cache: false,
        link_profile: None,
    };
    assert!(is_proc_macro_crate(&make(&["--crate-type", "proc-macro"])));
    assert!(is_proc_macro_crate(&make(&["--crate-type=proc-macro"])));
    assert!(is_proc_macro_crate(&make(&["--crate-type=lib,proc-macro"])));
    assert!(!is_proc_macro_crate(&make(&["--crate-type", "lib"])));
    assert!(!is_proc_macro_crate(&make(&["--crate-type=rlib"])));
}

fn posix(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Posix, s).unwrap()
}
