//! Daemon initialization, task startup and orderly shutdown.

use super::cache::CACHE_PROBES;
use super::{
    InboundLimits, MAX_DIALBACK_INFLIGHT_TOTAL, MAX_DIALBACKS, MAX_INBOUND, MAX_UNAUTHENTICATED,
    Node, NodeLock, RateLimitedLog, lock,
};
use crate::cas::BlobStore;
use crate::ccache::Ccache;
use crate::config::Config;
use crate::depgraph::DepGraph;
use crate::discovery::{CandidateSet, ConnectLimiter, MDNS_FOUND_QUEUE, Mdns, PeerBook};
use crate::exec::NodeJobserver;
use crate::farm::{self, Invites};
use crate::inputs::HashCache;
use crate::ipc;
use crate::toolchain::Toolchains;
use crate::transport::TlsContext;
use anyhow::Context;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, watch};
use tokio_util::sync::CancellationToken;

/// Run the node until `shutdown` is cancelled. `_lock` is the data directory
/// claim from [`NodeLock::acquire`], kept until the node has shut down.
pub async fn run(
    data_dir: PathBuf,
    shutdown: CancellationToken,
    _lock: NodeLock,
) -> anyhow::Result<()> {
    unpublish(&data_dir);
    let readiness = Readiness(&data_dir);
    let cfg = Config::load(&data_dir).context("read config.toml")?;
    let id = farm::load(&data_dir)?
        .context("this machine is not part of a farm: run `crabfarm farm create` or `crabfarm farm join <code>` first")?;
    for d in ["jobs", "cache", "logs"] {
        std::fs::create_dir_all(data_dir.join(d))
            .with_context(|| format!("create {d} directory"))?;
    }
    // Sandboxes left by a crashed node hold plaintext sources: remove them now,
    // and keep retrying in the background what cannot be removed yet (CF-9).
    let cleanup = crate::cleanup::Cleanup::new()?;
    crate::exec::sweep_jobs_with_cleanup(&data_dir.join("jobs"), &cleanup);

    let Some(listener) = bind_with_retry(
        &cfg.listen,
        &shutdown,
        Duration::from_secs(120),
        Duration::from_secs(1),
        || tokio::net::TcpListener::bind(&cfg.listen),
    )
    .await
    .with_context(|| format!("listen on {}", cfg.listen))?
    else {
        return Ok(());
    };
    let listen_addr = listener.local_addr()?;

    let dd = data_dir.clone();
    let auto = cfg.auto_install;
    let max_auto = cfg.max_auto_toolchains;
    let (toolchains, host_triple) = tokio::task::spawn_blocking(move || {
        let host = crate::toolchain::query(Path::new("rustc"))
            .map(|t| t.host)
            .ok();
        (Toolchains::scan_with(&dd, auto, max_auto), host)
    })
    .await?;
    let toolchains = toolchains.context("scan toolchains")?;
    let host_triple = host_triple
        .or_else(|| toolchains.list().into_iter().next().map(|tc| tc.id.host))
        .unwrap_or_else(|| {
            tracing::warn!("no rustc found; using a guess for the host triple");
            format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
        });
    let mut tls = TlsContext::new(&id)?;
    tls.host_triple = host_triple.clone();

    let depgraph = DepGraph::load(&data_dir.join("depgraph.bin"));
    let hashes: HashCache = std::fs::read(data_dir.join("hashcache.bin"))
        .ok()
        .and_then(|b| postcard::from_bytes(&b).ok())
        .unwrap_or_default();
    let (status_tx, _) = watch::channel(0u64);
    let ccache = match (cfg.cache, id.cache_key) {
        (true, Some(k)) => match Ccache::open(&data_dir, &k, cfg.cache_entries_max_gb) {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!("compile cache unavailable: {e:#}");
                None
            }
        },
        (true, None) => {
            tracing::warn!(
                "compile cache off: this node has no farm cache key (it joined before the cache existed); join the farm again"
            );
            None
        }
        (false, _) => None,
    };
    let node = Arc::new(Node {
        tasks: crate::tasks::Tasks::new(shutdown.clone()),
        update_idle: Arc::new(super::update_idle::UpdateIdle::new()),
        cleanup,
        ccache: std::sync::RwLock::new(ccache.map(Arc::new)),
        cache_ask_sem: Arc::new(Semaphore::new(crate::submitter::CACHE_ASK_CONCURRENCY)),
        cache_serve_sem: Arc::new(Semaphore::new(crate::executor::SERVE_CACHE_LIMIT)),
        cache_fetch_sem: Arc::new(Semaphore::new(crate::submitter::CACHE_FETCH_CONCURRENCY)),
        cache_probe_sem: Arc::new(Semaphore::new(CACHE_PROBES)),
        store: BlobStore::open(
            &data_dir.join("cache"),
            cfg.cache_max_gb.saturating_mul(1 << 30),
        )?,
        jobserver: NodeJobserver::new(cfg.slots)?,
        toolchains,
        peers: super::PeerRegistry::default(),
        book: Mutex::new(PeerBook::load(&data_dir)?),
        dialers: Mutex::new(HashSet::new()),
        depgraph: Arc::new(Mutex::new(depgraph)),
        hashes: Arc::new(Mutex::new(hashes)),
        local_sem: Arc::new(super::capacity::Capacity::new(cfg.local_slots.max(1))),
        resources: crate::resources::Resources::default(),
        queued_local: AtomicU32::new(0),
        serving: AtomicU32::new(0),
        running_local: AtomicU32::new(0),
        running_remote: AtomicU32::new(0),
        counters: Mutex::new(BTreeMap::new()),
        running_history: Mutex::new(super::status::RunningHistory::new()),
        instance: rand::random(),
        activity: Mutex::new(crate::activity::History::open(&data_dir)?),
        invites: Mutex::new(Invites::load(&data_dir)?),
        prep_sem: Semaphore::new(8),
        machine_test_sem: Semaphore::new(1),
        remote_build_sem: Arc::new(Semaphore::new(if cfg.remote_build_retain { 2 } else { 1 })),
        workspace_leases: Default::default(),
        build_history: Default::default(),
        status_tx,
        shutdown: shutdown.clone(),
        listen_addr,
        inbound: InboundLimits::new(MAX_INBOUND, MAX_UNAUTHENTICATED),
        allow_loopback_gossip: cfg
            .peers
            .iter()
            .any(|p| crate::discovery::is_loopback_peer(p)),
        dialbacks: Mutex::new(HashMap::new()),
        dialback_sem: Arc::new(Semaphore::new(MAX_DIALBACKS)),
        dial_back_inflight: Arc::new(Semaphore::new(MAX_DIALBACK_INFLIGHT_TOTAL)),
        logged_unknown_deps: Mutex::new(HashSet::new()),
        inbound_refused_log: RateLimitedLog::new(Duration::from_secs(10)),
        dialback_refused_log: RateLimitedLog::new(Duration::from_secs(10)),
        ipc_refused_log: RateLimitedLog::new(Duration::from_secs(10)),
        host_triple,
        tls,
        id,
        live_settings: Mutex::new(super::RuntimeSettings::from(&cfg)),
        settings_reload: Mutex::new(()),
        settings_changed: tokio::sync::Notify::new(),
        cache_maintenance: tokio::sync::Notify::new(),
        cfg,
        data_dir: data_dir.clone(),
    });

    // Finish fallible setup before starting work that needs cancellation and a join.
    // Publish IPC readiness last so wrappers cannot find a partially started node.
    ipc::write_private(
        &data_dir.join("listen.addr"),
        listen_addr.to_string().as_bytes(),
    )?;
    let (ipc_listener, ipc_token) = ipc::bind(&data_dir).await?;

    tracing::info!(
        "node {} listening on {} (local slots {}, serving slots {}, host {})",
        node.id.node_name,
        listen_addr,
        node.cfg.local_slots,
        node.cfg.slots,
        node.host_triple
    );

    node.start_resource_monitor();
    node.start_cache_maintenance();
    node.cache_maintenance.notify_one();

    // Peers from earlier runs and from the config.
    let known = lock(&node.book).peers.clone();
    node.learn_peers(&known);
    for a in node.cfg.peers.clone() {
        node.ensure_addr_dialer(a);
    }
    let mdns = if node.cfg.mdns {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(String, String)>(MDNS_FOUND_QUEUE);
        match Mdns::start(
            node.id.node_id,
            &node.id.short_farm_id(),
            listen_addr.port(),
            tx,
        ) {
            Ok(m) => {
                let n = node.clone();
                node.tasks.spawn(async move {
                    // Unauthenticated multicast feeds this: bounded candidates and
                    // rate-limited attempts (DESIGN section 4).
                    let cands = Arc::new(Mutex::new(CandidateSet::default()));
                    let mut limiter = ConnectLimiter::default();
                    while let Some((instance, addr)) = rx.recv().await {
                        if !lock(&cands).offer(&instance, &addr)
                            || !limiter.allow(&instance, &addr, Instant::now())
                        {
                            continue;
                        }
                        let (child, cands) = (n.clone(), cands.clone());
                        n.tasks.spawn(async move {
                            child.try_mdns_candidate(instance, addr, cands).await
                        });
                    }
                });
                Some(m)
            }
            Err(e) => {
                tracing::warn!(
                    "mDNS unavailable ({e:#}); only configured and learned peers are used"
                );
                None
            }
        }
    } else {
        None
    };

    node.tasks.spawn(node.clone().peer_listener(listener));
    node.tasks
        .spawn(node.clone().ipc_listener(ipc_listener, ipc_token));
    node.tasks.spawn(node.clone().housekeeping());

    shutdown.cancelled().await;
    tracing::info!("node shutting down");
    drop(readiness);
    node.toolchains.shutdown();
    if let Some(m) = mdns {
        m.stop();
    }
    node.tasks.finish().await;
    node.persist();
    // History and cleanup writers finish while the directory lock is held.
    drop(node);
    Ok(())
}

fn unpublish(data_dir: &Path) {
    ipc::unpublish(data_dir);
    let _ = std::fs::remove_file(data_dir.join("listen.addr"));
}

struct Readiness<'a>(&'a Path);

impl Drop for Readiness<'_> {
    fn drop(&mut self) {
        unpublish(self.0);
    }
}

/// A VPN address can appear after the sign-in startup entry runs. Wait only
/// for that transient error, keeping the configured listener and its TLS policy.
async fn bind_with_retry<T, B, F>(
    listen: &str,
    shutdown: &CancellationToken,
    timeout: Duration,
    retry_interval: Duration,
    mut bind: B,
) -> std::io::Result<Option<T>>
where
    B: FnMut() -> F,
    F: std::future::Future<Output = std::io::Result<T>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    let mut waiting = false;
    loop {
        let result = tokio::select! {
            biased;
            _ = shutdown.cancelled() => return Ok(None),
            result = bind() => result,
        };
        match result {
            Ok(listener) => return Ok(Some(listener)),
            Err(error) if error.kind() == std::io::ErrorKind::AddrNotAvailable => {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return Err(error);
                }
                if !waiting {
                    tracing::warn!(
                        listen,
                        timeout_secs = timeout.as_secs(),
                        "listen address unavailable; waiting for the network interface"
                    );
                    waiting = true;
                }
                tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => return Ok(None),
                    _ = tokio::time::sleep_until((now + retry_interval).min(deadline)) => {},
                }
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests;
