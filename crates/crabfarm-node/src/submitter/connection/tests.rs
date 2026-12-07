use super::*;
use crate::node::record_connect_failure;

/// CF-27 F4: one dead address never costs more than the deadline, and a
/// live address wins at once even when others hang.
#[tokio::test]
async fn the_first_connect_to_answer_wins_and_the_rest_are_cancelled() {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut race = race_first(
        vec!["dead1".into(), "live".into(), "dead2".into()],
        deadline,
        Duration::ZERO,
        |a: String| async move {
            if a == "live" {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Some(7u32)
            } else {
                tokio::time::sleep(Duration::from_secs(3600)).await;
                None
            }
        },
    );
    let started = Instant::now();
    let (addr, v) = race.next().await.unwrap();
    assert_eq!((addr.as_str(), v), ("live", 7));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn all_addresses_dead_ends_at_the_deadline_not_per_address() {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    let addrs: Vec<String> = (0..16).map(|i| format!("a{i}")).collect();
    let mut race = race_first(addrs, deadline, Duration::ZERO, |_a: String| async {
        tokio::time::sleep(Duration::from_secs(3600)).await;
        None::<u32>
    });
    let started = Instant::now();
    assert!(race.next().await.is_none());
    // Sequentially this would be 16 attempts; here it is one deadline.
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn failed_addresses_are_skipped_and_the_head_start_favours_the_first() {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut race = race_first(
        vec!["good".into(), "other".into()],
        deadline,
        Duration::from_millis(200),
        |a: String| async move { (a == "good" || a == "other").then_some(1u8) },
    );
    let (first, _) = race.next().await.unwrap();
    assert_eq!(first, "good");
    let (second, _) = race.next().await.unwrap();
    assert_eq!(second, "other");
    assert!(race.next().await.is_none());
}

#[test]
fn working_peer_tolerates_one_transient_connect_failure() {
    let mut f = 0;
    assert!(
        record_connect_failure(Reach::Untried, &mut f),
        "untried peer fails on first error"
    );
    let mut f = 0;
    assert!(
        !record_connect_failure(Reach::DialBack, &mut f),
        "working DialBack peer survives one blip"
    );
    assert_eq!(f, 1);
    assert!(
        record_connect_failure(Reach::DialBack, &mut f),
        "second consecutive failure marks Failing"
    );
    assert_eq!(f, 2);
    let mut f = 0;
    assert!(
        !record_connect_failure(Reach::Direct, &mut f),
        "working Direct peer survives one blip"
    );
    assert!(record_connect_failure(Reach::Direct, &mut f));
}
