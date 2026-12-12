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

#[test]
fn input_budget_counts_each_client_path_once() {
    let path = posix("/p/generated/libdep.rlib");
    let mut budget = InputBudget::default();
    assert!(budget.add(&path, inputs::MAX_FILE).unwrap());
    // The same file can be collected from the package/OUT_DIR and the
    // dependency graph. It occupies only one slot in JobSpec::inputs.
    for _ in 0..16 {
        assert!(!budget.add(&path, inputs::MAX_FILE).unwrap());
    }
    assert_eq!(budget.total, inputs::MAX_FILE);
    assert!(matches!(
        budget.add(&path, inputs::MAX_FILE + 1),
        Err(CollectError::FileTooLarge { .. })
    ));
}

#[test]
fn input_budget_keeps_per_file_and_total_limits() {
    let mut budget = InputBudget::default();
    let file = posix("/p/oversized.rlib");
    assert!(matches!(
        budget.add(&file, inputs::MAX_FILE + 1),
        Err(CollectError::FileTooLarge { size, limit })
            if size == inputs::MAX_FILE + 1 && limit == inputs::MAX_FILE
    ));
    assert_eq!(budget.total, 0);
    for i in 0..inputs::MAX_TOTAL / inputs::MAX_FILE {
        assert!(
            budget
                .add(&posix(&format!("/p/{i}.rlib")), inputs::MAX_FILE)
                .unwrap()
        );
    }
    assert_eq!(budget.total, inputs::MAX_TOTAL);
    // A duplicate stays admissible even when the unique inputs fill the budget.
    assert!(!budget.add(&posix("/p/0.rlib"), inputs::MAX_FILE).unwrap());
    assert!(matches!(
        budget.add(&posix("/p/extra.rlib"), 1),
        Err(CollectError::TotalTooLarge { size, limit })
            if size == inputs::MAX_TOTAL + 1 && limit == inputs::MAX_TOTAL
    ));
    // Equal contents at distinct paths still require distinct staged files.
    assert_eq!(budget.total, inputs::MAX_TOTAL);
}
