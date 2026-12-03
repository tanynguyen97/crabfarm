use super::*;

#[test]
fn adaptive_prefers_remote_even_with_free_local_slots_and_expensive_upload() {
    assert_eq!(
        choose(
            8,
            crate::config::BuildMode::Adaptive,
            &[cand(1, 50_000_000)]
        ),
        Choice::Peer(0)
    );
    assert_eq!(
        choose(8, crate::config::BuildMode::Adaptive, &[]),
        Choice::Local
    );
}

#[test]
fn prefer_local_uses_local_capacity_then_spills_to_peers() {
    use crate::config::BuildMode;
    assert_eq!(
        choose(1, BuildMode::PreferLocal, &[cand(8, 0)]),
        Choice::Local
    );
    assert_eq!(
        choose(0, BuildMode::PreferLocal, &[cand(8, 0)]),
        Choice::Peer(0)
    );
    assert_eq!(
        choose(0, BuildMode::PreferLocal, &[cand(0, 0)]),
        Choice::Local
    );
}

#[test]
fn explicit_modes_keep_automatic_and_remote_scoring() {
    assert_eq!(
        choose(1, BuildMode::Automatic, &[cand(8, 0)]),
        Choice::Peer(0)
    );
    assert_eq!(
        choose(8, BuildMode::Automatic, &[cand(8, 0)]),
        Choice::Local
    );
    assert_eq!(
        choose(8, BuildMode::PreferRemote, &[cand(1, 50_000_000)]),
        Choice::Peer(0)
    );
}

fn tc(commit: &str) -> ToolchainId {
    ToolchainId {
        release: "1.100.0".into(),
        commit_hash: commit.into(),
        commit_date: "2026-11-09".into(),
        host: "x86_64-pc-windows-msvc".into(),
    }
}

fn status(
    host: &str,
    toolchains: Vec<ToolchainId>,
    targets: Vec<Vec<String>>,
    accepting: bool,
) -> Status {
    Status {
        node_id: crate::proto::NodeId([1; 16]),
        node_name: "p".into(),
        host_triple: host.into(),
        slots_total: 8,
        slots_busy: 0,
        queue_len: 0,
        speed: REFERENCE_SPEED,
        toolchains,
        targets,
        accepting,
    }
}

fn cand(free: u32, upload: u64) -> Candidate {
    Candidate {
        free_slots: free,
        speed: REFERENCE_SPEED,
        upload_bytes: upload,
        bandwidth_bps: DEFAULT_BANDWIDTH_BPS,
    }
}

#[test]
fn peer_with_more_free_slots_beats_a_nearly_full_local() {
    assert_eq!(choose(1, false, &[cand(8, 0)]), Choice::Peer(0));
}

#[test]
fn tie_goes_local() {
    assert_eq!(choose(4, false, &[cand(4, 0)]), Choice::Local);
}

#[test]
fn upload_cost_can_flip_the_choice() {
    // 2 free slots on the peer would win 200 to 100, but 50 MB at 100 Mbit/s
    // is 4 s = 400 points of penalty.
    assert_eq!(choose(1, false, &[cand(2, 0)]), Choice::Peer(0));
    assert_eq!(choose(1, false, &[cand(2, 50_000_000)]), Choice::Local);
}

#[test]
fn full_peers_are_never_chosen_and_local_is_the_fallback() {
    assert_eq!(choose(0, false, &[cand(0, 0)]), Choice::Local);
    assert_eq!(choose(0, true, &[cand(0, 0)]), Choice::Local);
}

#[test]
fn prefer_remote_ignores_free_local_slots() {
    assert_eq!(choose(32, true, &[cand(1, 0)]), Choice::Peer(0));
    assert_eq!(choose(32, false, &[cand(1, 0)]), Choice::Local);
}

#[test]
fn best_peer_wins_and_equal_peers_pick_the_first() {
    assert_eq!(
        choose(0, false, &[cand(2, 0), cand(5, 0), cand(5, 0)]),
        Choice::Peer(1)
    );
}

#[test]
fn penalty_scales_with_bytes_and_bandwidth() {
    assert_eq!(link_penalty(0, DEFAULT_BANDWIDTH_BPS), 0);
    // 12.5 MB = 100 Mbit = 1 s = 100 points.
    assert_eq!(link_penalty(12_500_000, DEFAULT_BANDWIDTH_BPS), 100);
    assert_eq!(link_penalty(12_500_000, 1_000_000_000), 10);
}

#[test]
fn eligibility_checks_toolchain_target_host_and_accepting() {
    let id = tc("abc");
    let needs = JobNeeds {
        toolchain: &id,
        target: "x86_64-pc-windows-msvc",
        needs_host: false,
        local_host: "x86_64-pc-windows-msvc",
    };
    let ok = status(
        "x86_64-pc-windows-msvc",
        vec![tc("abc")],
        vec![vec!["x86_64-pc-windows-msvc".into()]],
        true,
    );
    assert!(eligible(&ok, &needs));
    // Other compiler build.
    assert!(!eligible(
        &status(
            "x86_64-pc-windows-msvc",
            vec![tc("def")],
            vec![vec!["x86_64-pc-windows-msvc".into()]],
            true
        ),
        &needs
    ));
    // Target missing.
    assert!(!eligible(
        &status(
            "x86_64-pc-windows-msvc",
            vec![tc("abc")],
            vec![vec!["aarch64-apple-darwin".into()]],
            true
        ),
        &needs
    ));
    // Not accepting.
    assert!(!eligible(
        &status(
            "x86_64-pc-windows-msvc",
            vec![tc("abc")],
            vec![vec!["x86_64-pc-windows-msvc".into()]],
            false
        ),
        &needs
    ));
    // Same compiler build on another host is fine for ordinary jobs, not for proc macros.
    let other = status(
        "x86_64-unknown-linux-gnu",
        vec![tc("abc")],
        vec![vec!["x86_64-pc-windows-msvc".into()]],
        true,
    );
    assert!(eligible(&other, &needs));
    let pm = JobNeeds {
        needs_host: true,
        ..needs
    };
    assert!(!eligible(&other, &pm));
    assert!(eligible(&ok, &pm));
}
