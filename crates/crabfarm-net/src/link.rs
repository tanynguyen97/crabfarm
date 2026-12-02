//! A framed connection split into a reader task and a writer task, so the
//! owner can `select!` on incoming messages without dropping a half-read frame
//! (`FramedConn::recv` is not cancel-safe).
//!
//! Dropping a `Link` aborts both halves. Explicit `close` drains the writer
//! under a deadline before aborting any unfinished work:
//! a reader blocked on a peer that never speaks would otherwise keep the
//! connection's read half, and the socket, open for good. `close` does the
//! same but waits for the queue to be flushed.

use crate::proto::Message;
use crate::transport::FramedConn;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Frames queued per direction before the sender waits (backpressure).
const QUEUE: usize = 64;

/// Last frame seen in either direction, and the idle limit (0 = none).
struct Activity {
    base: Instant,
    last_ms: AtomicU64,
    limit_ms: AtomicU64,
}

impl Activity {
    fn touch(&self) {
        self.last_ms
            .store(self.base.elapsed().as_millis() as u64, Ordering::Release);
    }

    fn idle_for(&self) -> Duration {
        let last = self.last_ms.load(Ordering::Acquire);
        Duration::from_millis((self.base.elapsed().as_millis() as u64).saturating_sub(last))
    }
}

/// Ends the task it holds when dropped (`JoinHandle` alone detaches).
pub struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub struct Link {
    pub tx: mpsc::Sender<Message>,
    pub rx: mpsc::Receiver<Message>,
    writer: Option<JoinHandle<()>>,
    reader: JoinHandle<()>,
    activity: Arc<Activity>,
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Some(writer) = &self.writer {
            writer.abort();
        }
        self.reader.abort();
    }
}

impl Link {
    pub fn new<S>(conn: FramedConn<S>) -> Link
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        Link::new_with_idle(conn, None)
    }

    /// Like [`Link::new`], with a watchdog that ends the connection (the
    /// owner then sees `recv() == None`) when no frame crossed it in either
    /// direction for `idle`. [`Link::set_idle`] changes or lifts the limit.
    pub fn new_with_idle<S>(conn: FramedConn<S>, idle: Option<Duration>) -> Link
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let activity = Arc::new(Activity {
            base: Instant::now(),
            last_ms: AtomicU64::new(0),
            limit_ms: AtomicU64::new(idle.map_or(0, |d| d.as_millis().max(1) as u64)),
        });
        let (rd, wr) = tokio::io::split(conn.stream);
        let mut rd = FramedConn::new(rd);
        let mut wr = FramedConn::new(wr);
        let (tx, mut out_rx) = mpsc::channel::<Message>(QUEUE);
        let (in_tx, rx) = mpsc::channel::<Message>(QUEUE);
        let act_w = activity.clone();
        let writer = tokio::spawn(async move {
            while let Some(m) = out_rx.recv().await {
                act_w.touch();
                if let Err(e) = wr.send(&m).await {
                    tracing::debug!("link write failed: {e:#}");
                    break;
                }
            }
            // Closing the write half lets the peer see a clean EOF.
            let _ = tokio::io::AsyncWriteExt::shutdown(&mut wr.stream).await;
        });
        let act_r = activity.clone();
        let reader = tokio::spawn(async move {
            loop {
                match rd.recv().await {
                    Ok(Some(m)) => {
                        act_r.touch();
                        if in_tx.send(m).await.is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        tracing::debug!("link read failed: {e:#}");
                        break;
                    }
                }
            }
        });
        if idle.is_some() {
            // The reader cannot time out itself (`recv` is not cancel-safe), so
            // a watchdog aborts it; the owner then sees the connection end.
            let act = activity.clone();
            let reader_handle = reader.abort_handle();
            tokio::spawn(async move {
                loop {
                    if reader_handle.is_finished() {
                        return;
                    }
                    let limit = act.limit_ms.load(Ordering::Acquire);
                    let pause = if limit == 0 {
                        Duration::from_secs(5)
                    } else {
                        let limit = Duration::from_millis(limit);
                        let idle = act.idle_for();
                        if idle >= limit {
                            tracing::debug!("connection idle for {} s, closing", idle.as_secs());
                            reader_handle.abort();
                            return;
                        }
                        (limit - idle).min(Duration::from_secs(5))
                    };
                    tokio::time::sleep(pause).await;
                }
            });
        }
        Link {
            tx,
            rx,
            writer: Some(writer),
            reader,
            activity,
        }
    }

    /// Change or lift (`None`) the idle limit of a link made with
    /// [`Link::new_with_idle`]; the idle clock restarts.
    pub fn set_idle(&self, idle: Option<Duration>) {
        self.activity.touch();
        self.activity.limit_ms.store(
            idle.map_or(0, |d| d.as_millis().max(1) as u64),
            Ordering::Release,
        );
    }

    /// Send `Message::Keepalive` every `every` while `gate` says so. The task
    /// holds only a weak sender, so it never keeps the connection open: a
    /// closing link still drains and shuts down. A full queue skips the tick
    /// (frames are flowing then); a closed link ends the task (CF-25).
    pub fn keepalive_ticker(
        &self,
        every: Duration,
        gate: impl Fn() -> bool + Send + 'static,
    ) -> AbortOnDrop {
        let weak = self.tx.downgrade();
        AbortOnDrop(tokio::spawn(async move {
            let mut t = tokio::time::interval(every);
            t.tick().await;
            loop {
                t.tick().await;
                if !gate() {
                    continue;
                }
                let Some(tx) = weak.upgrade() else { return };
                if let Err(mpsc::error::TrySendError::Closed(_)) = tx.try_send(Message::Keepalive) {
                    return;
                }
            }
        }))
    }

    /// True when the other end has closed the connection or sent a frame this
    /// side never expects at that point, judged within `wait` so a closed
    /// socket whose end-of-file the reader task has not seen yet still counts
    /// (CF-25). A frame read here is dropped.
    pub async fn peer_gone(&mut self, wait: Duration) -> bool {
        tokio::time::timeout(wait, self.rx.recv()).await.is_ok()
    }

    /// Queue a frame. Fails once the writer task has stopped (connection gone).
    pub async fn send(&self, m: Message) -> anyhow::Result<()> {
        self.tx
            .send(m)
            .await
            .map_err(|_| anyhow::anyhow!("connection closed"))
    }

    /// Next frame; `None` when the connection ended.
    pub async fn recv(&mut self) -> Option<Message> {
        self.rx.recv().await
    }

    /// Flush everything queued, then close.
    pub async fn close(self) {
        self.close_with_timeout(Duration::from_secs(10)).await;
    }

    async fn close_with_timeout(mut self, wait: Duration) {
        // Replacing the channel ends drops the real ones: the writer then
        // drains its queue and shuts the write half down.
        drop(std::mem::replace(&mut self.tx, mpsc::channel(1).0));
        drop(std::mem::replace(&mut self.rx, mpsc::channel(1).1));
        if let Some(mut writer) = self.writer.take() {
            // Bounded so a stuck peer cannot hold the caller forever.
            if tokio::time::timeout(wait, &mut writer).await.is_err() {
                tracing::debug!("link writer did not finish in time");
                writer.abort();
                let _ = writer.await;
            }
        }
        self.reader.abort();
        let _ = (&mut self.reader).await;
    }
}

#[cfg(test)]
mod tests;
