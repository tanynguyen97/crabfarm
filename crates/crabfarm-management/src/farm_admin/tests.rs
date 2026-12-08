use super::*;
#[test]
fn setup_cannot_race_a_running_node() {
    let dir = tempfile::tempdir().unwrap();
    let _lock = NodeLock::acquire(dir.path()).unwrap();
    assert!(create(dir.path(), "fixture").is_err());
    assert!(!farm::has_identity(dir.path()));
}
#[test]
fn invite_addresses_use_bound_port_and_filter_unusable_interfaces() {
    let addresses = suggested_invite_addresses(
        Some("0.0.0.0:49123\n"),
        "0.0.0.0:47070",
        [
            "192.168.1.25",
            "100.64.0.8",
            "192.168.1.25",
            "127.0.0.1",
            "169.254.1.2",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "100.100.100.200",
            "::1",
            "fe80::1",
            "fd00::1",
        ]
        .map(|ip| ip.parse().unwrap()),
    );
    assert_eq!(addresses, ["100.64.0.8:49123", "192.168.1.25:49123"]);
    assert_eq!(
        suggested_invite_addresses(
            Some("[::]:49123"),
            "0.0.0.0:47070",
            ["192.168.1.25", "::1", "fe80::1", "fd00::1"].map(|ip| ip.parse().unwrap()),
        ),
        ["[fd00::1]:49123"],
    );
}

#[test]
fn invite_addresses_respect_explicit_bind_and_configured_hostname() {
    for address in [
        "192.168.1.25:47123",
        "[fd00::1]:47123",
        "buildbox.tailnet:47123",
    ] {
        assert_eq!(
            suggested_invite_addresses(None, address, ["10.0.0.8".parse().unwrap()]),
            [address],
        );
    }
    assert_eq!(
        suggested_invite_addresses(Some("10.0.0.8:49123"), "192.168.1.25:47123", []),
        ["10.0.0.8:49123"],
    );
    for address in ["127.0.0.1:47070", "[::1]:47070", "0.0.0.0:0", "invalid"] {
        assert!(suggested_invite_addresses(None, address, []).is_empty());
    }
}

#[test]
fn invite_addresses_ignore_stale_bound_address_when_stopped() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("listen.addr"), "192.168.1.1:49123").unwrap();
    assert_eq!(
        invite_addresses(dir.path(), "192.168.1.25:47123", false),
        ["192.168.1.25:47123"],
    );
    assert_eq!(
        invite_addresses(dir.path(), "192.168.1.25:47123", true),
        ["192.168.1.1:49123"],
    );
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

#[tokio::test]
async fn switching_preserves_identity_when_name_invalid_or_node_locked() {
    let dir = tempfile::tempdir().unwrap();
    let original = create(dir.path(), "fixture").unwrap();
    let code = invite(dir.path(), "127.0.0.1:1".into()).unwrap();
    for name in ["", "bad\nname", &"x".repeat(65)] {
        assert!(join_another(dir.path(), name, &code).await.is_err());
        assert!(!dir.path().join("left-farms").exists());
    }
    let _lock = NodeLock::acquire(dir.path()).unwrap();
    assert!(join_another(dir.path(), "fixture", &code).await.is_err());
    assert!(!dir.path().join("left-farms").exists());
    assert_eq!(
        farm::load(dir.path()).unwrap().unwrap().node_id,
        original.node_id
    );
}

#[tokio::test]
async fn failed_switch_keeps_old_identity_in_backup() {
    let dir = tempfile::tempdir().unwrap();
    let original = create(dir.path(), "fixture").unwrap();
    // Pick an unused loopback port: failure must not contact a real farm.
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let code = invite(dir.path(), socket.local_addr().unwrap().to_string()).unwrap();
    drop(socket);
    assert!(join_another(dir.path(), "fixture", &code).await.is_err());
    assert!(!farm::has_identity(dir.path()));
    let backup = std::fs::read_dir(dir.path().join("left-farms"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        farm::load(&backup).unwrap().unwrap().node_id,
        original.node_id
    );
}
