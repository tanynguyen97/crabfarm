use super::*;

fn sample(cpu: f32, available_gb: u64) -> Sample {
    Sample {
        cpu_percent: cpu,
        total_bytes: 16 << 30,
        available_bytes: available_gb << 30,
        at: Instant::now(),
    }
}

#[test]
fn cpu_memory_and_estimated_concurrency_all_bound_admission() {
    let cfg = RuntimeSettings::from(&crate::config::Config::default());
    let now = Instant::now();
    assert!(allows(Some(sample(20.0, 8)), 1, &cfg, now));
    assert!(!allows(Some(sample(90.0, 8)), 1, &cfg, now));
    assert!(!allows(Some(sample(20.0, 2)), 0, &cfg, now));
    assert!(!allows(Some(sample(20.0, 8)), 14, &cfg, now));
}

#[test]
fn unknown_invalid_or_stale_resources_allow_only_one_job() {
    let cfg = RuntimeSettings::from(&crate::config::Config::default());
    let now = Instant::now();
    for reading in [
        None,
        Some(sample(f32::NAN, 8)),
        Some(Sample {
            at: now - Duration::from_secs(10),
            ..sample(0.0, 8)
        }),
    ] {
        assert!(allows(reading, 0, &cfg, now));
        assert!(!allows(reading, 1, &cfg, now));
    }
}
