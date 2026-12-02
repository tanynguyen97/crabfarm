use super::*;

#[tokio::test]
async fn wrong_token_is_refused_and_right_token_accepted() {
    let d = tempfile::tempdir().unwrap();
    let (listener, token) = bind(d.path()).await.unwrap();
    let server = tokio::spawn(async move {
        let mut results = Vec::new();
        for _ in 0..2 {
            let (s, _) = listener.accept().await.unwrap();
            let mut c = FramedConn::new(s);
            results.push(authenticate(&mut c, &token).await);
        }
        results
    });
    // Right token through the real client path.
    let _ok = connect(d.path()).await.unwrap();
    // Wrong token by hand.
    let port: u16 = std::fs::read_to_string(port_path(d.path()))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut bad = FramedConn::new(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    bad.send(&Message::IpcAuth {
        token: [0; 32],
        proto: PROTO_VERSION,
    })
    .await
    .unwrap();
    assert_eq!(server.await.unwrap(), vec![Auth::Accepted, Auth::Refused]);
}

#[tokio::test]
async fn first_frame_other_than_auth_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let (listener, token) = bind(d.path()).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (s, _) = listener.accept().await.unwrap();
        authenticate(&mut FramedConn::new(s), &token).await
    });
    let mut c = FramedConn::new(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    c.send(&Message::QueryStatus).await.unwrap();
    assert_eq!(server.await.unwrap(), Auth::Refused);
}

/// CF-28: a wrapper of another protocol version is told so, whether it
/// sends a version (5) or the old frame without one, and never mistaken
/// for a valid or an invalid token. A wrong token stays a plain refusal.
#[test]
fn a_wrapper_of_another_version_is_recognised_not_misread() {
    let token = [7u8; 32];
    let enc = |t: [u8; 32], proto: u16| {
        postcard::to_stdvec(&Message::IpcAuth { token: t, proto }).unwrap()
    };
    assert_eq!(classify(&enc(token, PROTO_VERSION), &token), Auth::Accepted);
    assert_eq!(
        classify(&enc(token, 5), &token),
        Auth::OtherVersion(Some(5))
    );
    assert_eq!(classify(&enc([8; 32], 5), &token), Auth::Refused);
    // The frame of protocol 5: tag + token, nothing else.
    let mut old = enc(token, 0);
    old.pop();
    assert_eq!(old.len(), 33);
    assert_eq!(classify(&old, &token), Auth::OtherVersion(None));
    old[1] ^= 1;
    assert_eq!(classify(&old, &token), Auth::Refused, "wrong token");
    for junk in [&[][..], &[1u8][..], &[0xFF; 40][..], &old[..20]] {
        assert_eq!(classify(junk, &token), Auth::Refused);
    }
    assert!(version_error(None).contains("update crabfarm"));
    assert!(version_error(Some(5)).contains("protocol 5"));
}

/// CF-25: the marker is short-lived, rejects implausible content, and goes
/// away when the node answers.
#[test]
fn the_unresponsive_marker_expires_and_is_cleared() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(unresponsive_until(d.path()), None);
    mark_unresponsive(d.path());
    let until = unresponsive_until(d.path()).expect("fresh marker");
    assert!(until > unix_secs() && until <= unix_secs() + 180);
    assert!(
        !d.path().join("node-unresponsive.tmp").exists(),
        "no temporary file is left"
    );
    // Expired, absurdly far in the future, and not a number.
    let now = unix_secs();
    for (text, want) in [
        (format!("{}", now - 1), None),
        (format!("{}", now + 100_000), None),
        ("soon".to_string(), None),
        (format!("{}", now + 60), Some(now + 60)),
    ] {
        std::fs::write(unresponsive_path(d.path()), text).unwrap();
        assert_eq!(unresponsive_until_at(d.path(), now), want);
    }
    clear_unresponsive(d.path());
    assert_eq!(unresponsive_until(d.path()), None);
    clear_unresponsive(d.path());
}

#[tokio::test]
async fn connect_fails_fast_without_a_node() {
    let d = tempfile::tempdir().unwrap();
    assert!(connect(d.path()).await.is_err());
}

/// CF-44: an immediately closed IPC connection returns `Recv::Closed`
/// rather than `Recv::TimedOut`, so it does not trigger `node-unresponsive`.
#[tokio::test]
async fn recv_outcome_distinguishes_closed_from_timeout() {
    let d = tempfile::tempdir().unwrap();
    let (listener, _token) = bind(d.path()).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accept = tokio::spawn(async move {
        let (s, _) = listener.accept().await.unwrap();
        drop(s);
        let (s2, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(s2);
    });
    let mut c1 = FramedConn::new(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    assert!(matches!(
        recv_outcome(&mut c1, Duration::from_secs(2)).await,
        Recv::Closed
    ));
    let mut c2 = FramedConn::new(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    assert!(matches!(
        recv_outcome(&mut c2, Duration::from_millis(80)).await,
        Recv::TimedOut
    ));
    accept.abort();
}
