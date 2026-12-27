use super::*;

#[test]
fn guidance_covers_every_existing_reason_and_unknown_future_reasons() {
    for reason in REASONS {
        let guidance = for_reason(reason);
        assert!(!guidance.explanation.is_empty(), "{reason:?}");
        assert!(!guidance.next_step.is_empty(), "{reason:?}");
    }
    let decisions = ranked(&[
        ("local.FutureReason\n\u{1b}".into(), 5),
        ("local.Linking".into(), 5),
        ("local.NoPeer".into(), 0),
        ("remote_ok".into(), 100),
    ]);
    assert_eq!(decisions.len(), 2);
    assert_eq!(decisions[0].reason, "FutureReason");
    assert_eq!(decisions[0].guidance.kind, DecisionKind::Unclassified);
    assert_eq!(decisions[1].reason, "Linking");
}

#[test]
fn input_guidance_preserves_path_and_proc_macro_policy() {
    let environment = for_reason(LocalReason::EnvDependency);
    assert!(environment.next_step.contains("forward_env"));
    assert!(environment.next_step.contains("accept_env"));
    assert!(environment.next_step.contains("Never-list"));
    let inputs = for_reason(LocalReason::NotEligible);
    assert!(inputs.next_step.contains("extra_inputs"));
    assert!(
        inputs
            .next_step
            .contains("Strict proc-macro consumers intentionally stay local")
    );
    assert_eq!(
        for_reason(LocalReason::LocalOnlyPath).kind,
        DecisionKind::Intentional
    );
}

#[test]
fn strict_policy_is_intentional_without_double_counting_or_inventing_jobs() {
    let counters = [
        ("local.NotEligible".into(), 7),
        ("proc_macro_strict_local".into(), 5),
    ];
    let decisions = ranked(&counters);
    assert_eq!(decisions.iter().map(|d| d.count).sum::<u64>(), 7);
    assert_eq!(decisions[0].reason, "StrictProcMacro");
    assert_eq!(decisions[0].count, 5);
    assert_eq!(decisions[0].guidance.kind, DecisionKind::Intentional);
    assert_eq!(decisions[1].reason, "NotEligible");
    assert_eq!(decisions[1].count, 2);
    assert!(ranked(&[("proc_macro_strict_local".into(), 5)]).is_empty());
    let decisions = ranked(&[
        ("local.NotEligible".into(), 2),
        ("proc_macro_strict_local".into(), 5),
    ]);
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].count, 2);
}

#[test]
fn dependency_guidance_uses_only_complete_session_evidence() {
    let guidance = |missing, changed| {
        let decisions = ranked(&[
            ("local.UnknownDependency".into(), 75),
            ("unknown_dep.not_recorded".into(), missing),
            ("unknown_dep.changed".into(), changed),
        ]);
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].count, 75);
        decisions[0].guidance
    };
    let changed = guidance(0, 75);
    assert!(changed.explanation.contains("failed validation"));
    assert!(changed.next_step.contains("--target-dir"));
    let missing = guidance(75, 0);
    assert!(missing.explanation.contains("no current record"));
    assert!(missing.explanation.contains("eviction"));
    for (missing, changed) in [(0, 0), (1, 74), (0, 74), (1, 75)] {
        assert_eq!(
            guidance(missing, changed).explanation,
            for_reason(LocalReason::UnknownDependency).explanation
        );
    }
}
