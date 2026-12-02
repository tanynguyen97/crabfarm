use super::*;
#[test]
fn setup_cannot_race_a_running_node() {
    let dir = tempfile::tempdir().unwrap();
    let _lock = NodeLock::acquire(dir.path()).unwrap();
    assert!(create(dir.path(), "fixture").is_err());
    assert!(!farm::has_identity(dir.path()));
}
#[test]
fn invalid_invitation_does_not_consume_a_token() {
    let dir = tempfile::tempdir().unwrap();
    create(dir.path(), "fixture").unwrap();
    for _ in 0..40 {
        assert!(invite(dir.path(), "invalid".into()).is_err());
    }
    assert!(invite(dir.path(), "127.0.0.1:1234".into()).is_ok());
}
