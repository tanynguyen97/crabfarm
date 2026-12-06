use super::size_band;

#[test]
fn source_size_bands_split_at_each_boundary_through_multi_gib() {
    for (boundary, below, at) in [
        (64 << 10, "small", "medium"),
        (1 << 20, "medium", "1mib"),
        (16 << 20, "1mib", "16mib"),
        (256 << 20, "16mib", "256mib"),
        (1 << 30, "256mib", "1gib"),
        (4 << 30, "1gib", "4gib"),
        (16 << 30, "4gib", "16gib"),
    ] {
        assert_eq!(size_band(boundary - 1), below);
        assert_eq!(size_band(boundary), at);
    }
    assert_eq!(size_band(u64::MAX), "16gib");
}
