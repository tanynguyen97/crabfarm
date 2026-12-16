use super::*;

#[test]
fn cached_jobs_require_the_same_node_instance_and_revision() {
    let mut status = crabfarm::status::StatusReply {
        local: proto::Status {
            node_id: proto::NodeId([1; 16]),
            node_name: "fixture".into(),
            host_triple: String::new(),
            slots_total: 1,
            slots_busy: 0,
            queue_len: 0,
            speed: 100,
            toolchains: vec![],
            targets: vec![],
            accepting: false,
        },
        peers: vec![],
        counters: vec![
            ("timing.instance".into(), 10),
            ("activity.revision".into(), 0),
        ],
    };
    let jobs = Arc::new(vec![]);
    let cache = ActivityCache {
        sample: Revision::from_status(&status).zip(Some(jobs.clone())),
    };
    assert!(Arc::ptr_eq(&jobs, &cache.reuse(&status).unwrap()));
    status.counters[1].1 = 1;
    assert!(cache.reuse(&status).is_none());
    status.counters[1].1 = 0;
    status.counters[0].1 = 11;
    assert!(cache.reuse(&status).is_none());
    status.counters[0].1 = 10;
    status.local.node_id = proto::NodeId([2; 16]);
    assert!(cache.reuse(&status).is_none());
    status.local.node_id = proto::NodeId([1; 16]);
    status.counters.pop();
    assert!(cache.reuse(&status).is_none());
}
