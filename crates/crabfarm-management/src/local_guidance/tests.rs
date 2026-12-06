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
fn safety_policy_guidance_does_not_offer_an_unsupported_input_setting() {
    let environment = for_reason(LocalReason::EnvDependency);
    assert!(environment.next_step.contains("forward_env"));
    assert!(environment.next_step.contains("accept_env"));
    assert!(environment.next_step.contains("Never-list"));
    let inputs = for_reason(LocalReason::NotEligible);
    assert!(
        inputs
            .next_step
            .contains("Arbitrary extra file declarations are not supported yet")
    );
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
