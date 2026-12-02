use super::*;

fn pair() -> (
    FramedConn<tokio::io::DuplexStream>,
    FramedConn<tokio::io::DuplexStream>,
) {
    let (a, b) = tokio::io::duplex(64 * 1024);
    (FramedConn::new(a), FramedConn::new(b))
}

/// A stream that reports when it is dropped, that is when the last holder of
/// the connection (reader half, writer half) has let go of it.
struct Probe {
    inner: tokio::io::DuplexStream,
    dropped: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

impl AsyncRead for Probe {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for Probe {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// CF-19: dropping a link ends its reader task. The peer keeps its end open
/// and never writes, so the reader would sit on the connection for ever;
/// only the abort lets go of it.
#[tokio::test]
async fn dropping_a_link_aborts_its_reader() {
    let (a, _silent_peer) = tokio::io::duplex(64 * 1024);
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let link = Link::new(FramedConn::new(Probe {
        inner: a,
        dropped: dropped.clone(),
    }));
    // Let the reader start and block on the silent peer.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!dropped.load(Ordering::SeqCst));
    drop(link);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !dropped.load(Ordering::SeqCst) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the reader of a dropped link still holds the connection"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// CF-25: the ticker sends while its gate is open, stays quiet while it is
/// closed, and does not keep a closing link open.
#[tokio::test]
async fn keepalive_ticker_follows_its_gate_and_does_not_hold_the_link() {
    let (a, mut b) = pair();
    let link = Link::new(a);
    let open = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let gate = open.clone();
    let _t = link.keepalive_ticker(Duration::from_millis(40), move || {
        gate.load(Ordering::SeqCst)
    });
    assert!(matches!(b.recv().await, Ok(Some(Message::Keepalive))));
    open.store(false, Ordering::SeqCst);
    // Frames already in flight arrive; a closed gate then means silence.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut got = 0;
    while tokio::time::timeout(Duration::from_millis(250), b.recv())
        .await
        .is_ok_and(|m| matches!(m, Ok(Some(Message::Keepalive))))
    {
        got += 1;
        assert!(got < 4, "ticker keeps sending with a closed gate");
    }
    open.store(true, Ordering::SeqCst);
    // Closing flushes and ends the connection although the ticker lives.
    assert!(
        tokio::time::timeout(Duration::from_secs(3), link.close())
            .await
            .is_ok()
    );
    loop {
        match tokio::time::timeout(Duration::from_secs(3), b.recv()).await {
            Ok(Ok(Some(Message::Keepalive))) => {}
            Ok(Ok(None)) => break,
            other => panic!("the link did not close: {other:?}"),
        }
    }
}

#[tokio::test]
async fn peer_gone_sees_a_closed_connection_and_a_quiet_one() {
    let (a, b) = pair();
    let mut link = Link::new(a);
    assert!(
        !link.peer_gone(Duration::from_millis(50)).await,
        "quiet but open"
    );
    drop(b);
    assert!(link.peer_gone(Duration::from_millis(500)).await);
}

#[tokio::test]
async fn closing_a_link_flushes_and_releases_the_connection() {
    let (a, mut b) = pair();
    let link = Link::new(a);
    link.send(Message::Started).await.unwrap();
    link.close().await;
    assert!(matches!(b.recv().await, Ok(Some(Message::Started))));
    assert!(matches!(b.recv().await, Ok(None)), "EOF after the flush");
}

#[tokio::test]
async fn closing_a_blocked_writer_releases_the_socket_after_timeout() {
    let (stream, _peer) = tokio::io::duplex(1);
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let link = Link::new(FramedConn::new(Probe {
        inner: stream,
        dropped: dropped.clone(),
    }));
    link.send(Message::Started).await.unwrap();
    link.close_with_timeout(Duration::from_millis(20)).await;
    tokio::task::yield_now().await;
    assert!(dropped.load(Ordering::SeqCst), "writer still owns socket");
}

#[tokio::test]
async fn silent_connection_is_closed_after_the_idle_limit() {
    let (a, _b) = pair();
    let mut link = Link::new_with_idle(a, Some(Duration::from_millis(150)));
    let r = tokio::time::timeout(Duration::from_secs(5), link.recv())
        .await
        .expect("watchdog never fired");
    assert!(r.is_none(), "idle link must end");
}

#[tokio::test]
async fn traffic_in_either_direction_keeps_the_link_alive_and_idle_can_be_lifted() {
    let (a, mut b) = pair();
    let mut link = Link::new_with_idle(a, Some(Duration::from_millis(300)));
    for _ in 0..6 {
        b.send(&Message::Started).await.unwrap();
        assert!(matches!(link.recv().await, Some(Message::Started)));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Sending counts as activity too.
    for _ in 0..6 {
        link.send(Message::Cancel).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(50), link.recv())
            .await
            .is_err(),
        "still open"
    );
    link.set_idle(None);
    assert!(
        tokio::time::timeout(Duration::from_millis(800), link.recv())
            .await
            .is_err(),
        "no limit: stays open"
    );
}
