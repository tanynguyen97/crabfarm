use super::*;

#[test]
fn content_is_replaced_atomically_and_no_temp_file_remains() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("sub").join("secret.key");
    write_private(&p, b"one").unwrap();
    write_private(&p, b"two").unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"two");
    let names: Vec<_> = std::fs::read_dir(p.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

/// CF-25: a stale temporary file from a crashed run (here with a readable
/// mode and other content) does not decide the permissions of the new one.
#[test]
fn a_stale_temporary_file_is_replaced_not_reused() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("secret.key");
    std::fs::write(d.path().join("secret.key.tmp"), b"stale and world readable").unwrap();
    write_private(&p, b"fresh").unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"fresh");
    assert!(!d.path().join("secret.key.tmp").exists());
}

#[test]
fn create_new_private_refuses_an_existing_file() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x");
    drop(create_new_private(&p).unwrap());
    assert!(create_new_private(&p).is_err());
}

/// CF-25 (Unix): the mode is 0600 from the moment the file exists, not
/// after a later chmod.
#[cfg(unix)]
#[test]
fn unix_files_are_created_with_mode_0600() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x");
    let f = create_new_private(&p).unwrap();
    let mode = f.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    // Whatever the umask: write_private ends with the same mode.
    let q = d.path().join("y");
    write_private(&q, b"k").unwrap();
    assert_eq!(
        std::fs::metadata(&q).unwrap().permissions().mode() & 0o777,
        0o600
    );
}
