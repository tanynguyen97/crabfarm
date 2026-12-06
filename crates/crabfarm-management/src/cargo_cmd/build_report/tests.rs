use super::*;

fn snapshot(counters: &[(&str, u64)]) -> StatusReply {
    StatusReply {
        local: crate::proto::Status {
            node_id: crate::proto::NodeId([1; 16]),
            node_name: "fixture".into(),
            host_triple: "fixture".into(),
            slots_total: 1,
            slots_busy: 0,
            queue_len: 0,
            speed: 100,
            toolchains: vec![],
            targets: vec![],
            accepting: true,
        },
        peers: vec![],
        counters: counters
            .iter()
            .map(|(key, count)| ((*key).into(), *count))
            .collect(),
    }
}

#[test]
fn report_guidance_uses_build_deltas_and_preserves_restart_uncertainty() {
    let before = snapshot(&[
        ("timing.instance", 1),
        ("local.NoPeer", 100),
        ("local.Incremental", 1),
        ("local.NotEligible", 10),
        ("proc_macro_strict_local", 10),
    ]);
    let mut after = snapshot(&[
        ("timing.instance", 1),
        ("local.NoPeer", 101),
        ("local.Incremental", 5),
        ("local.NotEligible", 12),
        ("proc_macro_strict_local", 12),
    ]);
    let output = format(Duration::from_secs(2), Some(&before), Some(&after));
    assert!(
        output.contains("Incremental 4 · intentional local work"),
        "{output}"
    );
    assert!(output.contains("NoPeer 1 · delegation blocked"), "{output}");
    assert!(
        output.contains("StrictProcMacro 2 · intentional local work"),
        "{output}"
    );
    assert!(!output.contains("NotEligible 2"), "{output}");
    assert!(output.find("Incremental 4").unwrap() < output.find("NoPeer 1").unwrap());
    assert!(
        output.contains("Jobs bypassing this node are not recorded"),
        "{output}"
    );
    after.counters[0].1 = 2;
    let output = format(Duration::from_secs(2), Some(&before), Some(&after));
    assert!(output.contains("node changed during build"));
    assert!(!output.contains("Local decisions"));
    let output = format(Duration::ZERO, None, Some(&after));
    assert!(output.contains("node timings unavailable"));
    assert!(!output.contains("Local decisions"));
}
