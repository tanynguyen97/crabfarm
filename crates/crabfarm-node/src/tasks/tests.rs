use super::*;

#[tokio::test]
async fn shutdown_waits_for_cancelled_callers_blocking_mutation() {
    let tasks = Tasks::new(CancellationToken::new());
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let blocking = tasks.blocking(move || {
        let _ = started_tx.send(());
        release_rx.recv().unwrap();
    });
    started_rx.await.unwrap();
    drop(blocking); // The original caller no longer owns a join handle.
    let finish = tasks.finish();
    tokio::pin!(finish);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), &mut finish)
            .await
            .is_err()
    );
    release_tx.send(()).unwrap();
    finish.await;
    assert!(tasks.blocking(|| ()).await.unwrap_err().is_cancelled());
}
#[tokio::test]
async fn shutdown_drops_async_work_and_waits_for_blocking_work() {
    let tasks = Tasks::new(CancellationToken::new());
    let (tx, rx) = std::sync::mpsc::channel();
    let blocking = tasks.blocking(move || rx.recv().unwrap());
    let pending = tasks.spawn(std::future::pending::<()>());
    tx.send(7).unwrap();
    tasks.finish().await;
    assert_eq!(blocking.await.unwrap(), 7);
    assert!(pending.await.unwrap().is_none());
    assert!(tasks.spawn(async { 1 }).await.unwrap().is_none());
}
