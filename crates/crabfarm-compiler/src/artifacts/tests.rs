use super::*;

#[test]
fn oversized_output_is_rejected_before_reading() {
    let file = tempfile::NamedTempFile::new().unwrap();
    file.as_file().set_len(MAX_OUTPUT_BYTES + 1).unwrap();
    assert!(read_output(file.path()).is_err());
}
#[test]
fn diagnostic_budget_rejects_line_and_total_overflow() {
    let mut budget = DiagnosticBudget::default();
    assert!(budget.admit(MAX_DIAGNOSTIC_LINE + 1).is_err());
    for _ in 0..63 {
        budget.admit(MAX_DIAGNOSTIC_LINE).unwrap();
    }
    assert!(budget.admit(MAX_DIAGNOSTIC_LINE).is_err());
}

fn output_plan(paths: &[&str]) -> crate::rustc_args::ArtifactPlan {
    crate::rustc_args::ArtifactPlan {
        dep_info: None,
        required: paths
            .iter()
            .map(|path| {
                crate::proto::ClientPath::parse(crate::proto::PathStyle::Windows, path).unwrap()
            })
            .collect(),
        complete: true,
    }
}

#[test]
fn executable_plan_rejects_colliding_destinations_and_missing_dep_info() {
    for paths in [
        vec![r"C:\out\app.exe", r"C:\out\app.exe"],
        vec![r"C:\out\app.exe", r"C:\OUT\APP.EXE"],
        vec![r"C:\out\app.exe", r"C:\out\app.exe\app.pdb"],
        vec![r"C:\out\app.exe\app.pdb", r"C:\out\app.exe"],
        // Follow the sandbox guard's conservative normalization policy.
        vec!["C:\\out\\caf\u{e9}.exe", "C:\\out\\cafe\u{301}.exe"],
    ] {
        assert!(
            ExactOutputContract::new(&output_plan(&paths)).is_err(),
            "{paths:?}"
        );
    }
    let mut plan = output_plan(&[r"C:\out\app.exe"]);
    plan.dep_info = Some(
        crate::proto::ClientPath::parse(crate::proto::PathStyle::Windows, r"C:\out\app.d").unwrap(),
    );
    assert!(ExactOutputContract::new(&plan).is_err());
}

#[test]
fn executable_plan_bounds_and_exact_announcements() {
    let mut plan = output_plan(&[r"C:\out\app.exe", r"C:\out\app.d"]);
    let mut contract = ExactOutputContract::new(&plan).unwrap();
    assert!(contract.finish().is_err());
    contract.announce(&plan.required[0]).unwrap();
    assert!(contract.announce(&plan.required[0]).is_err());
    assert!(contract.finish().is_err());
    for extra in [
        r"C:\out\app.pdb",
        r"C:\out\app.lib",
        r"C:\out\app.exp",
        r"C:\OUT\APP.D",
    ] {
        assert!(
            contract
                .announce(&output_plan(&[extra]).required[0])
                .is_err()
        );
    }
    contract.announce(&plan.required[1]).unwrap();
    contract.finish().unwrap();
    plan.complete = false;
    assert!(ExactOutputContract::new(&plan).is_err());
    assert!(ExactOutputContract::new(&output_plan(&[])).is_err());
    assert!(ExactOutputContract::new(&output_plan(&[r"C:\"])).is_err());
    plan.complete = true;
    plan.required = (0..=MAX_EXECUTABLE_OUTPUTS)
        .map(|i| {
            output_plan(&[&format!(r"C:\out\file-{i}")])
                .required
                .remove(0)
        })
        .collect();
    assert!(ExactOutputContract::new(&plan).is_err());
    plan = output_plan(&[r"C:\out\app.exe"]);
    plan.required[0].path = r"C:\out\..\app.exe".into();
    assert!(ExactOutputContract::new(&plan).is_err());
    plan = output_plan(&[r"C:\out\app.exe"]);
    plan.required.push(
        crate::proto::ClientPath::parse(crate::proto::PathStyle::Posix, "/out/app.d").unwrap(),
    );
    assert!(ExactOutputContract::new(&plan).is_err());
}

#[test]
fn executable_job_plan_rejects_input_collisions_and_output_directory_disagreement() {
    use crate::proto::{BlobHash, ClientPath, InputFile, JobId, JobSpec, PathStyle, ToolchainId};
    let path = |value| ClientPath::parse(PathStyle::Windows, value).unwrap();
    let args: Vec<String> = "--crate-name app src/main.rs --crate-type bin --emit=dep-info,link --out-dir C:/out -Clinker=C:/rust/bin/rust-lld.exe -Cdebuginfo=0 -Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE"
        .split_whitespace().map(str::to_owned).collect();
    let candidate = crate::rustc_args::classify_typed(
        &args,
        &crate::rustc_args::ClassifyOptions {
            host_triple: crate::msvc_linking::TARGET,
            cwd: std::path::Path::new(r"C:\src"),
            style: PathStyle::Windows,
            strip_incremental: false,
        },
    )
    .unwrap();
    let mut spec = JobSpec {
        job_id: JobId([0; 16]),
        toolchain: ToolchainId {
            release: String::new(),
            commit_hash: String::new(),
            commit_date: String::new(),
            host: crate::msvc_linking::TARGET.into(),
        },
        target: crate::msvc_linking::TARGET.into(),
        args: candidate.args,
        cwd: path(r"C:\src"),
        env: vec![],
        extra_env: vec![],
        build_env: vec![],
        inputs: vec![],
        dirs: vec![],
        out_dir: path(r"C:\out"),
        crate_name: "app".into(),
        no_retain: true,
        needs_host: true,
        cache_paths: vec![],
        shared_cache: false,
        link_profile: Some(BlobHash([0; 32])),
    };
    assert!(ExactOutputContract::for_job(&spec).unwrap().is_some());
    for collision in [
        r"C:\OUT\APP.EXE",
        r"C:\out\app.d",
        r"C:\out\app.exe\input.rlib",
    ] {
        spec.inputs = vec![InputFile {
            path: path(collision),
            hash: BlobHash([0; 32]),
            size: 1,
            executable: false,
        }];
        assert!(ExactOutputContract::for_job(&spec).is_err(), "{collision}");
    }
    spec.inputs.clear();
    spec.out_dir = path(r"C:\other");
    assert!(ExactOutputContract::for_job(&spec).is_err());
    spec.link_profile = None;
    assert!(ExactOutputContract::for_job(&spec).unwrap().is_none());
}
