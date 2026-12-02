use super::*;

fn names(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

#[test]
fn names_are_recorded_per_crate_and_deduplicated() {
    let d = tempfile::tempdir().unwrap();
    remember(d.path(), "a", &names(&["X", "Y"])).unwrap();
    remember(d.path(), "a", &names(&["Y", "Z"])).unwrap();
    remember(d.path(), "b", &names(&["Q"])).unwrap();
    assert_eq!(recorded(d.path(), "a"), names(&["X", "Y", "Z"]));
    assert_eq!(recorded(d.path(), "b"), names(&["Q"]));
    assert!(recorded(d.path(), "c").is_empty());
    // No temporary file is left behind.
    let left: Vec<_> = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn entry_count_and_name_length_are_capped() {
    let d = tempfile::tempdir().unwrap();
    let many: Vec<String> = (0..MAX_NAMES_PER_CRATE + 10)
        .map(|i| format!("V{i}"))
        .collect();
    remember(d.path(), "a", &many).unwrap();
    assert_eq!(recorded(d.path(), "a").len(), MAX_NAMES_PER_CRATE);
    remember(d.path(), "b", &["L".repeat(MAX_NAME_LEN + 1)]).unwrap();
    assert!(recorded(d.path(), "b").is_empty(), "over-long name kept");
    remember(d.path(), "c", &names(&["A=B", "", "bad\nname"])).unwrap();
    assert!(recorded(d.path(), "c").is_empty(), "invalid name kept");
}

#[test]
fn a_hand_edited_file_over_the_caps_is_cut_down_when_read() {
    let d = tempfile::tempdir().unwrap();
    let mut text = String::new();
    for i in 0..MAX_CRATES + 50 {
        text.push_str(&format!("c{i:05} = [\"V\"]\n"));
    }
    text.push_str(&format!("long = [\"{}\"]\n", "N".repeat(MAX_NAME_LEN + 1)));
    std::fs::write(file_path(d.path()), text).unwrap();
    assert!(load(d.path()).len() <= MAX_CRATES);
    assert!(recorded(d.path(), "long").is_empty());
    // A crate beyond the cap is not added to a full table.
    std::fs::write(file_path(d.path()), {
        let mut t = String::new();
        for i in 0..MAX_CRATES {
            t.push_str(&format!("c{i:05} = [\"V\"]\n"));
        }
        t
    })
    .unwrap();
    remember(d.path(), "zzz-new", &names(&["X"])).unwrap();
    assert!(recorded(d.path(), "zzz-new").is_empty());
}

#[test]
fn a_huge_file_is_ignored() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(
        file_path(d.path()),
        "a = [\"X\"]\n".to_string() + &"# pad\n".repeat(300_000),
    )
    .unwrap();
    assert!(recorded(d.path(), "a").is_empty());
}

#[test]
fn concurrent_writers_do_not_lose_names() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().to_path_buf();
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let p = path.clone();
            std::thread::spawn(move || remember(&p, "a", &[format!("V{i}")]).unwrap())
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(recorded(&path, "a").len(), 8);
}
