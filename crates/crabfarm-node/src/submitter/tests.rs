use super::*;
use crate::proto::PathStyle;

fn win(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Windows, s).unwrap()
}

#[test]
fn prefix_matching_is_component_wise() {
    let prefixes = vec![r"C:\secret".to_string(), "not a path".to_string()];
    assert!(under_prefix(&prefixes, &win(r"C:\secret\proj\src\lib.rs")));
    assert!(!under_prefix(&prefixes, &win(r"C:\secrets\proj")));
    assert!(!under_prefix(&prefixes, &win(r"C:\other")));
}

/// CF-25: the wrapper hears keepalives while the node waits for a peer slot
/// or a local one, and while a peer is demonstrably alive; not once a peer
/// went quiet, and not after the wrapper was told to run rustc itself.
#[test]
fn keepalive_to_the_wrapper_needs_a_live_job() {
    let live = Liveness::new();
    assert!(
        live.keepalive_due(),
        "no remote attempt: the node is just busy"
    );
    live.set_remote(true);
    assert!(live.keepalive_due(), "peer heard from just now");
    // Age the last frame by hand: 31 s ago.
    let aged = Liveness {
        job: std::sync::Mutex::new(None),
        base: Instant::now() - Duration::from_secs(40),
        last_ms: AtomicU64::new(9_000),
        remote: AtomicBool::new(true),
        stopped: AtomicBool::new(false),
    };
    assert!(!aged.keepalive_due(), "peer silent for 31 s");
    aged.touch();
    assert!(aged.keepalive_due(), "a frame arrived");
    aged.remote.store(false, Ordering::SeqCst);
    aged.stopped.store(true, Ordering::SeqCst);
    assert!(!aged.keepalive_due(), "the wrapper runs rustc itself");
}
