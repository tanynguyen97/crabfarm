use super::*;
use crate::proto::NodeId;
use crate::transport::FramedConn;

fn st(name: &str, total: u32, busy: u32) -> Status {
    Status {
        node_id: NodeId([1; 16]),
        node_name: name.into(),
        host_triple: "x86_64-pc-windows-msvc".into(),
        slots_total: total,
        slots_busy: busy,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    }
}

#[test]
fn the_cache_line_shows_hits_misses_and_savings_or_that_it_is_off() {
    assert_eq!(
        cache_line(&[]),
        "compile cache: off
"
    );
    let c = |k: &str, v: u64| (k.to_string(), v);
    let line = cache_line(&[
        c("cache_enabled", 1),
        c("cache_hit_local", 5),
        c("cache_hit_farm", 2),
        c("cache_miss", 3),
        c("cache_bytes_saved", 4 * 1024 * 1024),
        c("cache_local_skipped", 6),
    ]);
    assert!(
        line.contains("7 hits (5 local, 2 farm), 3 misses, 4.0 MiB"),
        "{line}"
    );
    assert!(
        line.trim_end()
            .ends_with("6 local results not cached: they may depend on more than the key covers"),
        "{line}"
    );
}

#[test]
fn status_says_when_wrappers_skip_the_node() {
    assert_eq!(unresponsive_note(None, 100), None);
    assert_eq!(unresponsive_note(Some(100), 100), None, "expired");
    let line = unresponsive_note(Some(160), 100).expect("marker is live");
    assert!(line.contains("did not answer") && line.contains("60 more seconds"));
}

#[test]
fn table_shows_peers_counters_and_offline_nodes() {
    let info = |n: &str, seen: u64| PeerInfo {
        node_id: NodeId([2; 16]),
        node_name: n.into(),
        addrs: vec![],
        last_seen: seen,
    };
    let peers = vec![
        (info("desktop", 995), Some(st("desktop", 16, 4))),
        (info("laptop", 100), None),
    ];
    let counters = vec![
        (format!("reach.{}", NodeId([2; 16]).to_hex()), 2),
        ("remote_ok".to_string(), 12),
        ("local.NoPeer".to_string(), 3),
        ("bytes_up".to_string(), 3 * 1024 * 1024),
        ("local_slots".to_string(), 8),
    ];
    let t = format_status(&st("me", 8, 0), &peers, &counters, 1000);
    assert!(t.starts_with("farm: 1 of 2 peers online, 12 free remote slots"));
    assert!(t.contains("desktop") && t.contains("4/16") && t.contains("5s ago"));
    assert!(t.contains("laptop") && t.contains("offline"));
    assert!(t.contains("12 remote ok") && t.contains("3 local") && t.contains("NoPeer 3"));
    assert!(t.contains("3.0 MiB up"));
    assert!(t.contains("dial-back"), "{t}");
    assert!(!t.contains("warning: jobs cannot reach"));
}

#[test]
fn unknown_dependencies_are_split_by_cause() {
    let c = |k: &str, v: u64| (k.to_string(), v);
    let counters = vec![
        c("local.UnknownDependency", 50),
        c("unknown_dep.not_recorded", 49),
        c("unknown_dep.changed", 1),
    ];
    let local = st("me", 8, 0);
    let status = format_status(&local, &[], &counters, 1000);
    let watch = format_watch_frame(
        &local,
        &[],
        &counters,
        1000,
        Duration::from_secs(1),
        Duration::ZERO,
        &WatchDelta::default(),
        None,
        false,
        false,
    );
    for output in [status, watch] {
        assert!(
            output.contains("49 had a dependency with no current record, 1 one that changed since"),
            "{output}"
        );
        assert!(output.contains("after eviction"), "{output}");
        assert!(output.contains("artifact path in node.log"), "{output}");
        assert!(!output.contains("cargo built without crabfarm"), "{output}");
    }
    let t = format_status(&st("me", 8, 0), &[], &[c("local.NoPeer", 2)], 1000);
    assert!(!t.contains("UnknownDependency:"), "{t}");
}

#[test]
fn a_peer_jobs_cannot_reach_is_named() {
    let p = PeerInfo {
        node_id: NodeId([3; 16]),
        node_name: "desktop".into(),
        addrs: vec![],
        last_seen: 999,
    };
    let counters = vec![(format!("reach.{}", NodeId([3; 16]).to_hex()), 3)];
    let t = format_status(
        &st("me", 8, 0),
        &[(p, Some(st("desktop", 16, 0)))],
        &counters,
        1000,
    );
    assert!(t.contains("FAILING"), "{t}");
    assert!(t.contains("warning: jobs cannot reach desktop"), "{t}");
}

#[test]
fn watch_interval_parser_accepts_valid_and_rejects_bad_values() {
    assert_eq!(parse_watch_interval("1"), Ok(Duration::from_secs(1)));
    assert_eq!(parse_watch_interval("0.5"), Ok(Duration::from_millis(500)));
    assert_eq!(parse_watch_interval("0.1"), Ok(Duration::from_millis(100)));
    assert_eq!(
        parse_watch_interval("2.25"),
        Ok(Duration::from_millis(2250))
    );
    assert_eq!(parse_watch_interval("3600"), Ok(Duration::from_secs(3600)));
    for bad in ["0", "-1", "0.05", "3601", "NaN", "inf", "-inf", "abc", ""] {
        assert!(parse_watch_interval(bad).is_err(), "should reject `{bad}`");
    }
}

#[test]
fn slot_bar_distinguishes_empty_partial_and_full() {
    assert_eq!(slot_bar(0, 16, 16), "[................]");
    assert_eq!(slot_bar(16, 16, 16), "[################]");
    assert_eq!(slot_bar(20, 16, 16), "[################]");
    assert_eq!(slot_bar(0, 0, 16), "[................]");
    // Even 1/64 visibly lights up one cell, and 63/64 leaves one cell open.
    assert_eq!(slot_bar(1, 64, 16), "[#...............]");
    assert_eq!(slot_bar(63, 64, 16), "[###############.]");
    assert_eq!(slot_bar(8, 16, 16), "[########........]");
}

#[test]
fn format_helpers_render_clean_units() {
    assert_eq!(format_interval(Duration::from_secs(1)), "1s");
    assert_eq!(format_interval(Duration::from_millis(500)), "0.5s");
    assert_eq!(format_interval(Duration::from_millis(250)), "250ms");
    assert_eq!(format_interval(Duration::from_millis(1500)), "1.5s");

    assert_eq!(format_elapsed(Duration::from_secs(5)), "00:05");
    assert_eq!(format_elapsed(Duration::from_secs(125)), "02:05");
    assert_eq!(format_elapsed(Duration::from_secs(3661)), "1:01:01");

    assert_eq!(format_rate(0.0), "0 B/s");
    assert_eq!(format_rate(512.0), "512 B/s");
    assert_eq!(format_rate(2048.0), "2.0 KiB/s");
    assert_eq!(format_rate(3.5 * 1024.0 * 1024.0), "3.5 MiB/s");
}

#[test]
fn watch_state_tracks_session_deltas_rates_and_node_restarts() {
    let mut ws = WatchState::default();
    let t0 = Instant::now();
    let c = |k: &str, v: u64| (k.to_string(), v);
    let me = st("me", 8, 0);

    // Initial tick establishes baseline: zero session deltas and zero rates.
    let d0 = ws.record(
        &me,
        &[
            c("remote_ok", 10),
            c("local.NoPeer", 2),
            c("bytes_up", 1_000_000),
            c("bytes_down", 2_000_000),
            c("cache_hit_local", 4),
        ],
        t0,
    );
    assert_eq!(d0.remote_ok, 0);
    assert_eq!(d0.local_total, 0);
    assert_eq!(d0.cache_hits, 0);
    assert_eq!(d0.up_bps, 0.0);
    assert!(!d0.node_restarted);

    // Second tick 2s later: session deltas accumulate and rates reflect last interval.
    let d1 = ws.record(
        &me,
        &[
            c("remote_ok", 15),
            c("local.NoPeer", 3),
            c("bytes_up", 3_000_000),
            c("bytes_down", 6_000_000),
            c("cache_hit_local", 6),
            c("cache_hit_farm", 1),
        ],
        t0 + Duration::from_secs(2),
    );
    assert_eq!(d1.remote_ok, 5);
    assert_eq!(d1.local_total, 1);
    assert_eq!(d1.cache_hits, 3);
    assert!((d1.up_bps - 1_000_000.0).abs() < 1.0, "{}", d1.up_bps);
    assert!((d1.down_bps - 2_000_000.0).abs() < 1.0, "{}", d1.down_bps);
    assert!(!d1.node_restarted);

    // Node restart (counters drop): baseline resets to zero, flag turns true, no bogus rate.
    let d2 = ws.record(
        &me,
        &[c("remote_ok", 2), c("bytes_up", 500_000)],
        t0 + Duration::from_secs(4),
    );
    assert_eq!(d2.remote_ok, 2);
    assert_eq!(d2.up_bps, 0.0);
    assert!(d2.node_restarted);
}

#[test]
fn watch_frame_renders_bars_deltas_rates_and_warnings() {
    let peer_id = NodeId([2; 16]);
    let mut paused = st("paused", 8, 0);
    paused.accepting = false;
    let peers = vec![
        (
            PeerInfo {
                node_id: peer_id,
                node_name: "desktop".into(),
                addrs: vec![],
                last_seen: 998,
            },
            Some(st("desktop", 16, 12)),
        ),
        (
            PeerInfo {
                node_id: NodeId([3; 16]),
                node_name: "paused".into(),
                addrs: vec![],
                last_seen: 999,
            },
            Some(paused),
        ),
        (
            PeerInfo {
                node_id: NodeId([4; 16]),
                node_name: "laptop".into(),
                addrs: vec![],
                last_seen: 100,
            },
            None,
        ),
    ];
    let c = |k: &str, v: u64| (k.to_string(), v);
    let counters = vec![
        (format!("reach.{}", peer_id.to_hex()), 2),
        c("local_slots", 8),
        c("running_local", 2),
        c("running_remote", 6),
        c("remote_ok", 40),
        c("local.NoPeer", 3),
        c("cache_enabled", 1),
        c("cache_hit_local", 10),
        c("cache_hit_farm", 2),
        c("cache_miss", 4),
        c("bytes_up", 10 * 1024 * 1024),
        c("bytes_down", 20 * 1024 * 1024),
    ];
    let delta = WatchDelta {
        remote_ok: 7,
        local_total: 1,
        cache_hits: 3,
        up_bps: 2.0 * 1024.0 * 1024.0,
        down_bps: 512.0 * 1024.0,
        ..WatchDelta::default()
    };
    let frame = format_watch_frame(
        &st("me", 8, 0),
        &peers,
        &counters,
        1000,
        Duration::from_secs(1),
        Duration::from_secs(42),
        &delta,
        None,
        false,
        false,
    );
    assert!(frame.contains("watch 1s  |  elapsed 00:42"), "{frame}");
    assert!(frame.contains("2/3 peers online"), "{frame}");
    assert!(
        frame.contains("remote slots: 12/16 busy (4 free)"),
        "{frame}"
    );
    assert!(frame.contains("active: 6 remote, 2 local"), "{frame}");
    assert!(frame.contains("[############....]  12/16 "), "{frame}");
    assert!(frame.contains("not accepting"), "{frame}");
    assert!(frame.contains("offline"), "{frame}");
    assert!(frame.contains("40 remote ok (+7)"), "{frame}");
    assert!(frame.contains("3 local (+1)"), "{frame}");
    assert!(frame.contains("12 hits (+3)"), "{frame}");
    assert!(frame.contains("2.0 MiB/s"), "{frame}");
    assert!(frame.contains("512.0 KiB/s"), "{frame}");
    assert!(!frame.contains("\x1b["), "plain mode must not emit ANSI");

    // Column alignment: header and every peer/node row place LAST SEEN at the exact same column.
    let hdr = frame.lines().find(|l| l.starts_with("NODE")).unwrap();
    let mode_col = hdr.find("MODE").unwrap();
    for row in frame.lines().filter(|l| {
        l.starts_with("me (")
            || l.starts_with("desktop")
            || l.starts_with("paused")
            || l.starts_with("laptop")
    }) {
        assert!(
            row.len() > mode_col && !row[mode_col..].starts_with(' '),
            "MODE column misaligned on row `{row}` (expected col {mode_col})"
        );
    }

    // Control chars / ANSI escapes in peer-supplied names are stripped.
    let evil_peer = vec![(
        PeerInfo {
            node_id: NodeId([9; 16]),
            node_name: "evil\x1b[31m\nFORGED".into(),
            addrs: vec![],
            last_seen: 999,
        },
        Some(st("evil\x1b[31m", 4, 1)),
    )];
    let safe = format_watch_frame(
        &st("me", 8, 0),
        &evil_peer,
        &counters,
        1000,
        Duration::from_secs(1),
        Duration::from_secs(1),
        &delta,
        None,
        false,
        false,
    );
    assert!(!safe.contains("\x1b["), "peer escape leaked: {safe}");
    assert!(
        !safe.lines().any(|l| l == "FORGED"),
        "newline forged: {safe}"
    );

    let ansi_frame = render_ansi_frame(&frame);
    assert!(ansi_frame.starts_with("\x1b[H"));
    assert!(ansi_frame.contains("\x1b[K\n"));
    assert!(ansi_frame.ends_with("\x1b[J"));
}

#[tokio::test]
async fn watch_loop_renders_online_offline_and_stops_cleanly() {
    struct Scripted {
        samples: std::collections::VecDeque<WatchSample>,
        stop: Option<tokio::sync::oneshot::Sender<()>>,
    }
    impl WatchSource for Scripted {
        async fn poll(&mut self) -> WatchSample {
            let s = self.samples.pop_front().unwrap();
            if self.samples.is_empty()
                && let Some(tx) = self.stop.take()
            {
                let _ = tx.send(());
            }
            s
        }
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let make = |ok: u64| WatchSample {
        reply: Some(StatusReply {
            local: st("me", 8, 0),
            peers: vec![],
            counters: vec![("remote_ok".into(), ok), ("local_slots".into(), 8)],
        }),
        unresponsive: None,
        now_unix: 1000,
    };
    let mut src = Scripted {
        samples: std::collections::VecDeque::from([
            make(10),
            WatchSample {
                reply: None,
                unresponsive: None,
                now_unix: 1001,
            },
            make(14),
        ]),
        stop: Some(tx),
    };
    let mut buf = Vec::new();
    let final_frame = watch_loop(
        &mut buf,
        Duration::from_millis(10),
        false,
        false,
        &mut src,
        async {
            let _ = rx.await;
        },
    )
    .await
    .unwrap();
    let output = String::from_utf8(buf).unwrap();
    assert!(output.contains("10 remote ok"), "{output}");
    assert!(output.contains("node: not running"), "{output}");
    assert!(output.contains("14 remote ok (+4)"), "{output}");
    assert!(
        final_frame
            .as_deref()
            .is_some_and(|f| f.contains("watch stopped after") && f.contains("14 remote ok (+4)")),
        "{final_frame:?}"
    );
}

#[tokio::test]
async fn optional_activity_skips_the_history_request_on_status_only_polls() {
    let d = tempfile::tempdir().unwrap();
    let (listener, token) = ipc::bind(d.path()).await.unwrap();
    let server = tokio::spawn(async move {
        for wants_jobs in [false, true] {
            let (socket, _) = listener.accept().await.unwrap();
            let mut conn = FramedConn::new(socket);
            assert_eq!(
                ipc::authenticate(&mut conn, &token).await,
                ipc::Auth::Accepted
            );
            assert_eq!(conn.recv().await.unwrap(), Some(Message::QueryStatus));
            conn.send(&Message::FarmStatus {
                local: st("fixture", 1, 0),
                peers: vec![],
                counters: vec![("activity.revision".into(), 0)],
            })
            .await
            .unwrap();
            if wants_jobs {
                assert_eq!(conn.recv().await.unwrap(), Some(Message::QueryActivity));
                conn.send(&Message::RecentActivity { jobs: vec![] })
                    .await
                    .unwrap();
            } else {
                assert_eq!(conn.recv().await.unwrap(), None);
            }
        }
    });
    tokio::task::spawn_blocking(move || {
        for wants_jobs in [false, true] {
            let sample = observe_with_activity(d.path(), |status| {
                assert_eq!(status.counter("activity.revision"), Some(0));
                wants_jobs
            });
            assert!(sample.status.is_some());
            assert_eq!(sample.jobs.is_some(), wants_jobs);
        }
    })
    .await
    .unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn ipc_status_client_reuses_connection_and_reconnects_after_drop() {
    let d = tempfile::tempdir().unwrap();
    let (listener, token) = ipc::bind(d.path()).await.unwrap();
    let accepts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accepts_srv = accepts.clone();
    let server = tokio::spawn(async move {
        // Connection 1 serves two QueryStatus requests then closes.
        let (s1, _) = listener.accept().await.unwrap();
        accepts_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut c1 = FramedConn::new(s1);
        assert_eq!(
            ipc::authenticate(&mut c1, &token).await,
            ipc::Auth::Accepted
        );
        for n in [1u64, 2u64] {
            assert!(matches!(
                c1.recv().await.unwrap(),
                Some(Message::QueryStatus)
            ));
            c1.send(&Message::FarmStatus {
                local: st("me", 8, 0),
                peers: vec![],
                counters: vec![("remote_ok".into(), n)],
            })
            .await
            .unwrap();
        }
        drop(c1);

        // Connection 2 serves the reconnected query.
        let (s2, _) = listener.accept().await.unwrap();
        accepts_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut c2 = FramedConn::new(s2);
        assert_eq!(
            ipc::authenticate(&mut c2, &token).await,
            ipc::Auth::Accepted
        );
        assert!(matches!(
            c2.recv().await.unwrap(),
            Some(Message::QueryStatus)
        ));
        c2.send(&Message::FarmStatus {
            local: st("me", 8, 0),
            peers: vec![],
            counters: vec![("remote_ok".into(), 9)],
        })
        .await
        .unwrap();
    });

    let mut client = IpcStatusClient::new();
    let r1 = client.query(d.path()).await.expect("first query");
    let r2 = client.query(d.path()).await.expect("reused connection");
    assert_eq!(counter(&r1.counters, "remote_ok"), 1);
    assert_eq!(counter(&r2.counters, "remote_ok"), 2);
    assert_eq!(accepts.load(std::sync::atomic::Ordering::SeqCst), 1);

    // Next query detects closed connection and reconnects automatically.
    let r3 = client.query(d.path()).await.expect("reconnected query");
    assert_eq!(counter(&r3.counters, "remote_ok"), 9);
    assert_eq!(accepts.load(std::sync::atomic::Ordering::SeqCst), 2);
    server.await.unwrap();
}

#[test]
fn input_reuse_distinguishes_unavailable_zero_and_uncompressed_savings() {
    assert!(input_reuse_line(&[]).contains("unavailable"));
    let counters = vec![("input_reuse_supported".into(), 1)];
    assert!(input_reuse_line(&counters).contains("0 of 0"));
    let counters = vec![
        ("input_reuse_supported".into(), 1),
        ("input_jobs_started".into(), 4),
        ("input_jobs_reused".into(), 3),
        ("input_bytes_reused".into(), 2 << 20),
        ("input_blobs_reused".into(), 5),
        ("input_bytes_requested".into(), 1 << 20),
    ];
    let line = input_reuse_line(&counters);
    assert!(line.contains("2.0 MiB (5 blobs) across 3 of 4"), "{line}");
    assert!(line.contains("1.0 MiB requested (uncompressed)"));
    let mut watch = WatchState::default();
    let at = std::time::Instant::now();
    watch.record(&st("me", 1, 0), &[("input_reuse_supported".into(), 1)], at);
    let delta = watch.record(
        &st("me", 1, 0),
        &counters,
        at + std::time::Duration::from_secs(1),
    );
    assert_eq!(delta.input_bytes_reused, 2 << 20);
    assert_eq!(delta.input_jobs_reused, 3);
    let reset = watch.record(
        &st("me", 1, 0),
        &[("input_reuse_supported".into(), 1)],
        at + std::time::Duration::from_secs(2),
    );
    assert!(reset.node_restarted);
    assert_eq!(reset.input_bytes_reused, 0);
}

#[test]
fn strict_proc_macro_policy_explains_the_coverage_cost() {
    let text = format_status(
        &st("me", 8, 0),
        &[],
        &[
            ("proc_macro_strict".into(), 1),
            ("proc_macro_strict_local".into(), 4),
        ],
        1000,
    );
    assert!(
        text.contains("4 proc-macro dependency jobs kept local"),
        "{text}"
    );
    assert!(text.contains("unverified macro inputs"), "{text}");
    assert!(
        text.contains("remote execution and result reuse disabled"),
        "{text}"
    );
    assert!(!format_status(&st("me", 8, 0), &[], &[], 1000).contains("proc-macro policy"));
}

#[test]
fn local_guidance_ranks_blockers_and_explains_intentional_work_in_status_and_watch() {
    let counters = [
        ("local.Linking".into(), 2),
        ("local.Incremental".into(), 9),
        ("local.NoPeer".into(), 4),
        ("local.RemoteFailed".into(), 1),
        ("local.EnvDependency".into(), 0),
    ];
    let local = st("me", 8, 0);
    let status = format_status(&local, &[], &counters, 1000);
    let watch = format_watch_frame(
        &local,
        &[],
        &counters,
        1000,
        Duration::from_secs(1),
        Duration::ZERO,
        &WatchDelta::default(),
        None,
        false,
        false,
    );
    for output in [status, watch] {
        assert!(
            output.contains("Incremental 9 · intentional local work"),
            "{output}"
        );
        assert!(
            output.contains("[profile.dev] incremental = false"),
            "{output}"
        );
        assert!(
            output.contains("remote_incremental = \"strip\""),
            "{output}"
        );
        assert!(output.contains("loss of incremental reuse"), "{output}");
        assert!(output.contains("NoPeer 4 · delegation blocked"), "{output}");
        assert!(output.contains("rustup target add"), "{output}");
        assert!(
            output.contains("Linking 2 · intentional local work"),
            "{output}"
        );
        assert!(output.contains("RemoteFailed 1 · local retry"), "{output}");
        assert!(!output.contains("EnvDependency 0"), "{output}");
        assert!(output.find("Incremental 9").unwrap() < output.find("NoPeer 4").unwrap());
        assert!(
            output.contains("Jobs bypassing this node are not recorded"),
            "{output}"
        );
    }
}

#[test]
fn watch_recognizes_a_new_instance_even_if_the_new_counters_are_higher() {
    let mut watch = WatchState::default();
    let node = st("same-node", 2, 0);
    let now = Instant::now();
    watch.record(
        &node,
        &[("timing.instance".into(), 1), ("remote_ok".into(), 2)],
        now,
    );
    let later = watch.record(
        &node,
        &[("timing.instance".into(), 2), ("remote_ok".into(), 4)],
        now + Duration::from_secs(1),
    );
    assert!(later.node_restarted);
    assert_eq!(later.remote_ok, 4);
}

#[test]
fn ambiguous_active_settings_cannot_confirm_an_apply() {
    let reply = StatusReply {
        local: st("me", 4, 0),
        peers: vec![],
        counters: vec![
            ("cache_configured".into(), 1),
            ("cache_configured".into(), 0),
            ("build_mode".into(), 1),
            ("build_mode".into(), 2),
        ],
    };
    let settings = reply.active_settings();
    assert_eq!(settings.cache, None);
    assert_eq!(settings.build_mode, None);
}
