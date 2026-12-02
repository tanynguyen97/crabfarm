use super::*;

/// CF-29: the cause of a remote failure is the first `error` diagnostic.
#[test]
fn first_error_message_picks_errors_only() {
    let warn = r#"{"level":"warning","message":"unused variable"}"#;
    let err = r#"{"level":"error","message":"couldn't read `x.rs`: path too long"}"#;
    assert_eq!(super::first_error_message(warn), None);
    assert_eq!(
        super::first_error_message(err).as_deref(),
        Some("couldn't read `x.rs`: path too long")
    );
    assert_eq!(
        super::first_error_message("error: linking failed").as_deref(),
        Some("error: linking failed")
    );
    assert_eq!(super::first_error_message("note: hi"), None);
    // An artifact notice has no level.
    assert_eq!(
        super::first_error_message(r#"{"artifact":"a","emit":"link"}"#),
        None
    );
}

/// CF-19: an upload to a peer that does not read ends at the deadline
/// instead of waiting for room in the queue for ever.
#[tokio::test]
async fn an_upload_to_a_peer_that_never_reads_hits_the_deadline() {
    use crate::transport::FramedConn;
    // The peer end is kept open and never read: the 64 KiB pipe fills up
    // and the queue behind it after a few frames.
    let (a, _peer) = tokio::io::duplex(64 * 1024);
    let link = Link::new(FramedConn::new(a));
    let deadline = Instant::now() + Duration::from_millis(300);
    let started = Instant::now();
    let mut result = Ok(());
    for _ in 0..1000 {
        let m = Message::BlobChunk {
            hash: BlobHash([0; 32]),
            offset: 0,
            last: false,
            data: vec![0u8; 256 * 1024],
        };
        result = send_by(&link, m, deadline).await;
        if result.is_err() {
            break;
        }
    }
    let err = result.expect_err("the upload must not wait for ever");
    assert!(format!("{err:#}").contains("deadline"), "{err:#}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

fn duplex_link() -> (Link, crate::transport::FramedConn<tokio::io::DuplexStream>) {
    use crate::transport::FramedConn;
    let (a, b) = tokio::io::duplex(64 * 1024);
    (Link::new(FramedConn::new(a)), FramedConn::new(b))
}

/// CF-25: a peer that sends nothing is given up on after the idle limit,
/// and a quiet but open connection is not mistaken for a closed one.
#[tokio::test]
async fn a_silent_peer_ends_the_job_at_the_idle_limit() {
    let (mut link, _peer) = duplex_link();
    let started = Instant::now();
    let err = next_frame_within(
        &mut link,
        Instant::now() + Duration::from_secs(60),
        Duration::from_millis(200),
    )
    .await
    .unwrap_err();
    assert!(format!("{err:#}").contains("peer silent"), "{err:#}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// CF-25: frames that keep coming (stderr trickled one line per beat) reset
/// the idle limit but cannot extend the overall deadline.
#[tokio::test]
async fn a_peer_that_trickles_frames_cannot_outlive_the_job_deadline() {
    let (mut link, mut peer) = duplex_link();
    let feeder = tokio::spawn(async move {
        loop {
            if peer.send(&Message::Keepalive).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let deadline = Instant::now() + Duration::from_millis(500);
    let result = loop {
        match next_frame_within(&mut link, deadline, Duration::from_millis(300)).await {
            Ok(_) => {}
            Err(e) => break e,
        }
    };
    feeder.abort();
    assert!(
        format!("{result:#}").contains("overall deadline"),
        "{result:#}"
    );
    assert!(Instant::now() < deadline + Duration::from_secs(2));
}
