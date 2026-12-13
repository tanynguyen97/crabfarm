use super::*;
use crate::proto::PathStyle;

#[tokio::test(start_paused = true)]
async fn slow_artifact_check_keeps_the_session_open_for_completion() {
    let (wrapper, node) = tokio::io::duplex(1024);
    let mut wrapper = FramedConn::new(wrapper);
    let mut node = FramedConn::new(node);
    let path = ClientPath::parse(PathStyle::Posix, "/target/libexample.rmeta").unwrap();
    let node_task = tokio::spawn(async move {
        assert!(matches!(
            node.recv().await.unwrap(),
            Some(Message::LocalArtifact { .. })
        ));
        // A busy node can need longer than the old two-second deadline.
        node.send(&Message::Keepalive).await.unwrap();
        tokio::time::sleep(Duration::from_millis(2100)).await;
        node.send(&Message::LocalArtifactChecked).await.unwrap();
        assert!(matches!(
            node.recv().await.unwrap(),
            Some(Message::LocalDone { code: 0, .. })
        ));
    });

    report_artifact(&mut wrapper, path).await.unwrap();
    wrapper
        .send(&Message::LocalDone {
            code: 0,
            produces: Vec::new(),
            capture: None,
        })
        .await
        .unwrap();
    node_task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn unresponsive_artifact_check_has_a_hard_deadline() {
    let (wrapper, node) = tokio::io::duplex(1024);
    let mut wrapper = FramedConn::new(wrapper);
    let mut node = FramedConn::new(node);
    let path = ClientPath::parse(PathStyle::Posix, "/target/libexample.rmeta").unwrap();
    let node_task = tokio::spawn(async move {
        assert!(matches!(
            node.recv().await.unwrap(),
            Some(Message::LocalArtifact { .. })
        ));
        let mut ticks = tokio::time::interval(crate::ipc::KEEPALIVE_INTERVAL);
        loop {
            ticks.tick().await;
            if node.send(&Message::Keepalive).await.is_err() {
                break;
            }
        }
    });

    let started = tokio::time::Instant::now();
    assert_eq!(
        report_artifact(&mut wrapper, path).await,
        Err("timed out waiting for artifact check")
    );
    assert!(started.elapsed() < crate::ipc::NODE_SILENCE_LIMIT + crate::ipc::KEEPALIVE_INTERVAL);
    drop(wrapper);
    node_task.await.unwrap();
}
