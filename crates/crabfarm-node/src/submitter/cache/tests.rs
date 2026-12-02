use super::*;

/// CF-28: a local run that happened because the crate failed remotely or
/// the wrapper rejected the remote result is not cached; the ordinary
/// reasons are.
#[test]
fn local_results_of_crates_with_hidden_inputs_are_not_stored() {
    use LocalReason::*;
    for r in [RemoteCompileErrorRetry, EnvDependency] {
        assert!(!stores_local_result(r), "{r:?}");
    }
    for r in [
        NoPeer,
        PeersBusy,
        LocalSlotFree,
        RemoteFailed,
        SandboxPathInOutput,
        NotEligible,
    ] {
        assert!(stores_local_result(r), "{r:?}");
    }
}
