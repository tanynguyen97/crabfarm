use super::*;
use crate::proto::PeerInfo;
use std::time::Duration;

type Book = Arc<Mutex<HashMap<NodeId, PeerState>>>;

fn book_with_control_link() -> (Book, NodeId, tokio::sync::mpsc::Receiver<Message>) {
    let id = NodeId([5; 16]);
    let mut st = PeerState::new(PeerInfo {
        node_id: id,
        node_name: "p".into(),
        addrs: Vec::new(),
        last_seen: 0,
    });
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    st.ctrl.push((1, tx));
    let book = Arc::new(Mutex::new(HashMap::from([(id, st)])));
    (book, id, rx)
}

/// CF-30 P2.2: cache questions travel on the control connection, never
/// more than [`CACHE_ASKS_PER_PEER`] at a time to one peer; a further one
/// waits for a place and goes out when an answer frees one.
#[tokio::test]
async fn cache_asks_to_one_peer_are_capped_and_answered_by_key() {
    let (book, peer, mut wire) = book_with_control_link();
    let far = tokio::time::Instant::now() + Duration::from_secs(30);
    let keys: Vec<[u8; 32]> = (1..=5u8).map(|i| [i; 32]).collect();
    let mut asks = Vec::new();
    for k in &keys {
        let (book, k) = (book.clone(), *k);
        asks.push(tokio::spawn(async move {
            ask_over_control(&book, peer, k, far).await
        }));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut sent = Vec::new();
    while let Ok(Message::CacheQuery { key }) = wire.try_recv() {
        sent.push(key);
    }
    assert_eq!(sent.len(), 2, "never more than two asks in flight");
    // An answer (matched by key) frees a place for the next question.
    answer_waiters(&book, peer, sent[0], Some(7));
    answer_waiters(&book, peer, sent[1], None);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut more = Vec::new();
    while let Ok(Message::CacheQuery { key }) = wire.try_recv() {
        more.push(key);
    }
    assert_eq!(more.len(), 2, "two more went out after two answers");
    for k in &more {
        answer_waiters(&book, peer, *k, Some(1));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let last = match wire.try_recv() {
        Ok(Message::CacheQuery { key }) => key,
        other => panic!("the fifth question never went out: {other:?}"),
    };
    answer_waiters(&book, peer, last, None);
    let mut results = Vec::new();
    for a in asks {
        results.push(a.await.unwrap());
    }
    assert_eq!(results.iter().filter(|r| r.is_some()).count(), 5);
    let by_key = |k: [u8; 32]| results[keys.iter().position(|x| *x == k).unwrap()];
    assert_eq!(by_key(sent[0]), Some(Some(7)));
    assert_eq!(by_key(sent[1]), Some(None));
}

/// No control connection (or none that answers in time) is a miss, not a
/// new connection and not a hang.
#[tokio::test]
async fn a_cache_ask_without_an_answer_ends_at_its_deadline() {
    let (book, peer, _wire) = book_with_control_link();
    let soon = tokio::time::Instant::now() + Duration::from_millis(100);
    assert_eq!(ask_over_control(&book, peer, [1; 32], soon).await, None);
    assert!(!waiters(&book, peer), "R5: a timed-out ask left its waiter");
    lock(&book).get_mut(&peer).unwrap().ctrl.clear();
    let far = tokio::time::Instant::now() + Duration::from_secs(30);
    assert_eq!(ask_over_control(&book, peer, [2; 32], far).await, None);
    assert_eq!(
        ask_over_control(&book, NodeId([9; 16]), [2; 32], far).await,
        None,
        "unknown peer"
    );
}

fn waiters(book: &Book, peer: NodeId) -> bool {
    !lock(book).get(&peer).unwrap().cache_waiters.is_empty()
}

/// R5: a question that could not be sent (the control channel is full) or
/// whose asker was dropped leaves no waiter behind.
#[tokio::test]
async fn a_failed_or_abandoned_cache_ask_leaves_no_waiter() {
    let id = NodeId([6; 16]);
    let mut st = PeerState::new(PeerInfo {
        node_id: id,
        node_name: "p".into(),
        addrs: Vec::new(),
        last_seen: 0,
    });
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    tx.try_send(Message::Keepalive).unwrap(); // full: the next send fails
    st.ctrl.push((1, tx));
    let book: Book = Arc::new(Mutex::new(HashMap::from([(id, st)])));
    let far = tokio::time::Instant::now() + Duration::from_secs(30);
    assert_eq!(ask_over_control(&book, id, [1; 32], far).await, None);
    assert!(!waiters(&book, id), "a send failure left its waiter");

    // An ask that is aborted while it waits (its caller gave up).
    let (book, peer, _wire) = book_with_control_link();
    let b2 = book.clone();
    let task = tokio::spawn(async move { ask_over_control(&b2, peer, [3; 32], far).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(waiters(&book, peer), "the ask is waiting");
    task.abort();
    let _ = task.await;
    assert!(!waiters(&book, peer), "an aborted ask left its waiter");
}
