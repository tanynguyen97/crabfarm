use super::*;

/// CF-28: a local run that happened because the crate failed remotely or
/// the wrapper rejected the remote result is not cached; the ordinary
/// reasons are.
#[test]
fn local_results_of_crates_with_hidden_inputs_are_not_stored() {
    use LocalReason::*;
    for r in [RemoteCompileErrorRetry, EnvDependency] {
        assert!(!stores_local_result(r), "{r:?}");
    }
    for r in [
        NoPeer,
        PeersBusy,
        LocalSlotFree,
        RemoteFailed,
        SandboxPathInOutput,
        NotEligible,
    ] {
        assert!(stores_local_result(r), "{r:?}");
    }
}

#[tokio::test]
async fn unusable_or_rejected_cache_replays_record_the_next_execution_state() {
    use crate::proto::{
        ClientPath, JobActivity, JobDestination, JobId, JobState, Message, PathStyle, ToolchainId,
    };
    use crate::transport::FramedConn;
    for outcome in 0..4 {
        let dir = tempfile::tempdir().unwrap();
        let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "replay", "peer");
        let node = crate::node::tests::make_test_node(dir.path(), id, 1);
        let path = ClientPath::parse(PathStyle::Posix, "/fixture").unwrap();
        let spec = JobSpec {
            job_id: JobId([1; 16]),
            toolchain: ToolchainId {
                release: "fixture".into(),
                commit_hash: "fixture".into(),
                commit_date: "fixture".into(),
                host: "fixture".into(),
            },
            target: "fixture".into(),
            crate_name: "fixture".into(),
            args: vec![],
            cwd: path.clone(),
            env: vec![],
            extra_env: vec![],
            build_env: vec![],
            inputs: vec![],
            dirs: vec![],
            out_dir: path.clone(),
            no_retain: true,
            needs_host: false,
            cache_paths: vec![],
            shared_cache: false,
            link_profile: None,
        };
        let ctx = CacheCtx {
            key: ccache::cache_key(&spec),
            spec,
            local_ok: false,
        };
        let info = SubmitInfo {
            repo_name: None,
            produces: vec![],
            outputs: vec![],
            externs: vec![],
            input: path,
            search_dirs: vec![],
            link_libs: vec![],
        };
        let live = Liveness::new();
        *lock(&live.job) = Some(ctx.spec.job_id);
        lock(&node.activity).push(JobActivity {
            job_id: ctx.spec.job_id,
            crate_name: ctx.spec.crate_name.clone(),
            started_unix_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64,
            elapsed_ms: 0,
            destination: Some(JobDestination::Cache),
            state: JobState::Running,
            local_reason: None,
            repo_name: None,
        });
        let (a, b) = tokio::io::duplex(4096);
        let mut wrapper = Link::new(FramedConn::new(a));
        let mut client = FramedConn::new(b);
        let retry = outcome >= 2;
        let client_task = tokio::spawn(async move {
            if retry {
                assert_eq!(
                    client.recv().await.unwrap(),
                    Some(Message::RunLocal {
                        reason: LocalReason::EnvDependency
                    })
                );
                client
                    .send(&Message::LocalDone {
                        code: outcome - 2,
                        produces: vec![],
                        capture: None,
                    })
                    .await
                    .unwrap();
            }
        });
        let end = match outcome {
            0 => RemoteEnd::Fallback("fixture".into()),
            1 => RemoteEnd::Tainted,
            _ => RemoteEnd::Retry(LocalReason::EnvDependency),
        };
        assert_eq!(
            node.finish_hit(&mut wrapper, &info, &live, &ctx, end, Replay::Farm)
                .await,
            retry
        );
        client_task.await.unwrap();
        let jobs = lock(&node.activity).snapshot();
        assert_eq!(jobs[0].destination, retry.then_some(JobDestination::Local));
        assert_eq!(
            jobs[0].local_reason,
            retry.then_some(LocalReason::EnvDependency)
        );
        assert_eq!(
            jobs[0].state,
            match outcome {
                2 => JobState::Succeeded,
                3 => JobState::Failed,
                _ => JobState::Queued,
            }
        );
    }
}
