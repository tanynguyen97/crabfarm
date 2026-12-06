use super::*;
use crate::proto::{ClientPath, PathStyle};

fn input(name: &str, data: &[u8]) -> InputFile {
    InputFile {
        path: ClientPath::parse(PathStyle::Posix, &format!("/src/{name}")).unwrap(),
        hash: BlobHash::of(data),
        size: data.len() as u64,
        executable: false,
    }
}

#[test]
fn warm_cold_and_partial_inputs_count_unique_content() {
    let a = input("a", b"hello");
    let b = input("b", b"there!");
    let duplicate = input("duplicate", b"hello");
    let mut reuse = InputReuse::new(&[a.clone(), b.clone(), duplicate]).unwrap();
    assert_eq!(reuse.counters()[2], ("input_blobs_reused", 2));
    assert_eq!(reuse.counters()[3], ("input_bytes_reused", 11));
    reuse.requested(&[a.hash, a.hash]).unwrap();
    reuse.requested(&[a.hash]).unwrap();
    assert_eq!(reuse.counters()[3], ("input_bytes_reused", 6));
    assert_eq!(reuse.counters()[5], ("input_bytes_requested", 5));
    reuse.requested(&[b.hash]).unwrap();
    assert_eq!(reuse.counters()[1], ("input_jobs_reused", 0));
    assert_eq!(reuse.counters()[2], ("input_blobs_reused", 0));
}

#[test]
fn inconsistent_sizes_and_unknown_requests_are_refused() {
    let a = input("a", b"hello");
    let mut other = a.clone();
    other.size += 1;
    assert!(InputReuse::new(&[a.clone(), other]).is_err());
    let mut reuse = InputReuse::new(&[a]).unwrap();
    assert!(reuse.requested(&[BlobHash::of(b"unknown")]).is_err());
}
