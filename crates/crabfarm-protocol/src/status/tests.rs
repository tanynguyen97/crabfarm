use super::*;

#[test]
fn node_versions_preserve_suffixes_and_reject_invalid_or_ambiguous_metadata() {
    let peer = Some(NodeId([7; 16]));
    let mut counters = vec![];
    assert_eq!(node_version(&counters, None), None);
    append_node_version(&mut counters, None, "1.2.3");
    append_node_version(&mut counters, peer, "2.0.0-rc.1+build");
    assert_eq!(node_version(&counters, None), Some("1.2.3"));
    assert_eq!(node_version(&counters, peer), Some("2.0.0-rc.1+build"));
    append_node_version(&mut counters, peer, "2.0.0\nConnected");
    append_node_version(&mut counters, peer, &"0".repeat(97));
    assert_eq!(counters.len(), 2);
    append_node_version(&mut counters, peer, "2.0.0");
    assert_eq!(node_version(&counters, peer), None);
    for (name, value) in [
        ("node_version.local.1.2.3", 0),
        ("node_version.local.", 1),
        ("node_version.local.1.2.3\nConnected", 1),
    ] {
        assert_eq!(node_version(&[(name.into(), value)], None), None);
    }
}

fn local() -> Status {
    Status {
        node_id: NodeId([1; 16]),
        node_name: "local".into(),
        host_triple: "host".into(),
        slots_total: 4,
        slots_busy: 0,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    }
}

#[test]
fn settings_and_capabilities_round_trip_without_metric_interference() {
    let settings = ReportedSettings {
        slots: 4,
        accepting: true,
        local_slots: Some(2),
        build_mode: Some(BuildMode::Adaptive),
        proc_macro_policy: Some(ProcMacroPolicy::Strict),
        cache: Some(false),
        retain_blobs: Some(true),
        cache_worktrees: Some(true),
        cache_max_gb: Some(3),
        cache_entries_max_gb: Some(10),
        cache_max_age_days: Some(3),
        remote_build: Some(true),
    };
    let capabilities = Capabilities {
        input_reuse: Some(true),
        cache_available: Some(false),
        farm_host: Some(false),
    };
    let mut counters = vec![("remote_ok".into(), 11), ("cache_configured".into(), 99)];
    settings.append_counters(&mut counters);
    capabilities.append_counters(&mut counters);
    assert_eq!(ReportedSettings::from_status(&local(), &counters), settings);
    assert_eq!(Capabilities::from_counters(&counters), capabilities);
    assert_eq!(
        counters
            .iter()
            .filter(|(key, _)| key == "cache_configured")
            .count(),
        1
    );
    assert!(counters.contains(&("remote_ok".into(), 11)));
}

#[test]
fn absent_invalid_and_duplicate_values_stay_unknown() {
    let counters = vec![
        ("cache_configured".into(), 1),
        ("cache_configured".into(), 1),
        ("retain_blobs".into(), 2),
        ("build_mode".into(), 99),
        ("local_slots".into(), u64::MAX),
        ("farm_host".into(), 2),
        ("remote_build".into(), 2),
    ];
    let decoded = ReportedSettings::from_status(&local(), &counters);
    assert_eq!(decoded.cache, None);
    assert_eq!(decoded.retain_blobs, None);
    assert_eq!(decoded.build_mode, None);
    assert_eq!(decoded.local_slots, None);
    assert_eq!(decoded.proc_macro_policy, None);
    assert_eq!(decoded.remote_build, None);
    assert_eq!(Capabilities::from_counters(&counters).farm_host, None);
}

#[test]
fn older_observations_keep_reported_zero_and_missing_distinct() {
    let counters = vec![
        ("local_slots".into(), 1),
        ("build_mode".into(), 0),
        ("cache_configured".into(), 0),
    ];
    let decoded = ReportedSettings::from_status(&local(), &counters);
    assert_eq!(decoded.build_mode, Some(BuildMode::Automatic));
    assert_eq!(decoded.cache, Some(false));
    assert_eq!(decoded.cache_worktrees, None);
    let mut encoded = vec![];
    decoded.append_counters(&mut encoded);
    assert_eq!(ReportedSettings::from_status(&local(), &encoded), decoded);
}

#[test]
fn peer_role_is_scoped_to_the_named_peer() {
    let peer = NodeId([2; 16]);
    let mut counters = vec![];
    append_peer_farm_host(&mut counters, peer, false);
    assert_eq!(farm_host(&counters, Some(peer)), Some(false));
    assert_eq!(farm_host(&counters, None), None);
    assert_eq!(farm_host(&counters, Some(NodeId([3; 16]))), None);
}
