use super::*;

fn sample() -> JoinCode {
    JoinCode {
        token: [7; 16],
        cert_fp: [0xab; 16],
        addr: "192.168.1.5:47070".into(),
    }
}

#[test]
fn join_code_round_trip() {
    let c = sample();
    let s = c.encode();
    assert!(s.starts_with("cf1-"));
    assert_eq!(s.len(), 4 + 26 + 1 + 26 + 1 + "192.168.1.5:47070".len());
    assert_eq!(s, s.to_ascii_lowercase());
    assert_eq!(JoinCode::parse(&s).unwrap(), c);
    assert_eq!(JoinCode::parse(&format!("  {s}\n")).unwrap(), c);
    let v6 = JoinCode {
        addr: "[fe80::1]:47070".into(),
        ..sample()
    };
    assert_eq!(JoinCode::parse(&v6.encode()).unwrap(), v6);
    let named = JoinCode {
        addr: "desk.tailnet:1".into(),
        ..sample()
    };
    assert_eq!(JoinCode::parse(&named.encode()).unwrap(), named);
}

#[test]
fn join_code_exact_format() {
    // Pins the documented layout: base32 lowercase, no padding.
    let c = JoinCode {
        token: [0; 16],
        cert_fp: [0xff; 16],
        addr: "h:1".into(),
    };
    assert_eq!(
        c.encode(),
        "cf1-aaaaaaaaaaaaaaaaaaaaaaaaaa-77777777777777777777777774@h:1"
    );
}

#[test]
fn join_code_malformed() {
    let good = sample().encode();
    let (head, addr) = good.split_once('@').unwrap();
    let fp = head.rsplit('-').next().unwrap();
    let tok = head.split('-').nth(1).unwrap();
    let bad = [
        String::new(),
        "cf2-aaaa-bbbb@h:1".to_string(),
        good.replacen("cf1-", "cf0-", 1),
        head.to_string(),
        format!("{head}@"),
        format!("{head}@host"),
        format!("{head}@:47070"),
        format!("{head}@host:0"),
        format!("{head}@host:70000"),
        format!("{head}@host:x"),
        format!("{head}@ho st:1"),
        format!("cf1-{tok}@{addr}"),               // no fingerprint
        format!("cf1-{tok}1-{fp}@{addr}"),         // '1' is not in the base32 alphabet
        format!("cf1-{}-{fp}@{addr}", &tok[..20]), // short token
        format!("cf1-{tok}-{}@{addr}", &fp[..20]), // short fingerprint
        format!("cf1-{tok}a-{fp}@{addr}"),         // long token
        format!("{good}@x:1"),
    ];
    for s in bad {
        assert!(JoinCode::parse(&s).is_err(), "should reject {s:?}");
    }
}

#[test]
fn occupied_identity_destination_preserves_existing_files_and_leaves_no_partial_farm() {
    for directory in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let occupied = dir.path().join("node.id");
        if directory {
            std::fs::create_dir(&occupied).unwrap();
        } else {
            std::fs::write(&occupied, b"existing identity evidence").unwrap();
        }
        std::fs::write(dir.path().join("config.toml"), b"existing settings").unwrap();

        assert!(create(dir.path(), "new").is_err());
        if !directory {
            assert_eq!(
                std::fs::read(&occupied).unwrap(),
                b"existing identity evidence"
            );
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        assert!(load(dir.path()).unwrap().is_none());
        assert_eq!(
            std::fs::read(dir.path().join("config.toml")).unwrap(),
            b"existing settings"
        );
    }
}

#[test]
fn leave_moves_the_identity_aside_so_create_works_again() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    assert!(!has_identity(d));
    assert!(leave(d).unwrap().is_none(), "nothing to leave");
    assert!(
        !d.join("left-farms").exists(),
        "an empty leave creates nothing"
    );

    let first = create(d, "alpha").unwrap();
    std::fs::write(d.join("peers.toml"), "").unwrap();
    std::fs::write(d.join("config.toml"), "node_name = 'alpha'").unwrap();
    std::fs::create_dir_all(d.join("ccache")).unwrap();
    assert!(has_identity(d) && holds_ca_key(d));

    let backup = leave(d).unwrap().expect("moved");
    assert!(backup.starts_with(d.join("left-farms")));
    assert!(!has_identity(d) && !holds_ca_key(d));
    assert!(load(d).unwrap().is_none());
    for kept in [
        "node.crt",
        "node.key",
        "node.id",
        "blob.key",
        "cache.key",
        "peers.toml",
    ] {
        assert!(backup.join(kept).is_file(), "{kept} kept in the backup");
    }
    assert!(backup.join("farm").join("ca.key").is_file());
    assert!(
        d.join("config.toml").is_file() && d.join("ccache").is_dir(),
        "settings and the compile cache stay"
    );
    // The backup is a complete identity of the old farm.
    assert_eq!(
        load(&backup).unwrap().unwrap().short_farm_id(),
        first.short_farm_id()
    );

    let second = create(d, "alpha").unwrap();
    assert_ne!(second.short_farm_id(), first.short_farm_id());
    let again = leave(d).unwrap().expect("moved");
    assert_ne!(again, backup, "a second leave gets its own folder");
}

#[test]
fn leave_finishes_a_half_left_identity() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    create(d, "alpha").unwrap();
    // As if an earlier leave stopped right after moving node.crt.
    std::fs::remove_file(d.join("node.crt")).unwrap();
    assert!(load(d).unwrap().is_none());
    assert!(has_identity(d), "the rest still blocks join");
    assert!(leave(d).unwrap().is_some());
    assert!(!has_identity(d));
    create(d, "alpha").unwrap();
}

#[test]
fn create_load_and_cert_shape() {
    let dir = tempfile::tempdir().unwrap();
    assert!(load(dir.path()).unwrap().is_none());
    let id = create(dir.path(), "alpha").unwrap();
    assert!(
        create(dir.path(), "again").is_err(),
        "must not overwrite an existing farm"
    );
    let back = load(dir.path()).unwrap().unwrap();
    assert_eq!(back.node_id, id.node_id);
    assert_eq!(back.node_name, "alpha");
    assert_eq!(back.short_farm_id().len(), 32);
    assert!(back.ca_key_der.is_some());
    assert_eq!(node_id_from_cert(&back.node_cert_der).unwrap(), id.node_id);
    assert!(
        node_id_from_cert(&back.ca_cert_der).is_err(),
        "CA has no node id"
    );
    let dbg = format!("{back:?}");
    assert!(!dbg.contains("node_key") && !dbg.contains("blob_key"));

    use x509_parser::extensions::ParsedExtension;
    let (_, cert) = x509_parser::parse_x509_certificate(&back.node_cert_der).unwrap();
    assert!(!cert.is_ca());
    let span = cert.validity().not_after.timestamp() - cert.validity().not_before.timestamp();
    assert!(span > 9 * 365 * 24 * 3600, "about ten years");
    let ekus = cert
        .extensions()
        .iter()
        .find_map(|e| match e.parsed_extension() {
            ParsedExtension::ExtendedKeyUsage(k) => Some(k.clone()),
            _ => None,
        });
    let ekus = ekus.unwrap();
    assert!(ekus.server_auth && ekus.client_auth);
    let (_, ca) = x509_parser::parse_x509_certificate(&back.ca_cert_der).unwrap();
    assert!(ca.is_ca());
    assert_eq!(
        ca.basic_constraints()
            .unwrap()
            .unwrap()
            .value
            .path_len_constraint,
        Some(0)
    );
    assert_eq!(
        ca.public_key().algorithm.algorithm.to_id_string(),
        "1.3.101.112",
        "Ed25519 CA"
    );
    assert!(cert.verify_signature(Some(ca.public_key())).is_ok());
}

#[cfg(unix)]
#[test]
fn key_files_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    create(dir.path(), "alpha").unwrap();
    for f in ["farm/ca.key", "node.key", "blob.key"] {
        let mode = std::fs::metadata(dir.path().join(f))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "{f}");
    }
}

#[test]
fn invite_token_single_use() {
    let dir = tempfile::tempdir().unwrap();
    let mut inv = Invites::load(dir.path()).unwrap();
    let t = inv.issue(dir.path()).unwrap();
    // A second process (the node) sees the CLI's invite through the file.
    let mut node = Invites::load(dir.path()).unwrap();
    assert!(!node.redeem(dir.path(), &[0u8; 16]).unwrap(), "wrong token");
    assert!(node.redeem(dir.path(), &t).unwrap());
    assert!(!node.redeem(dir.path(), &t).unwrap(), "reused token");
    assert!(
        !Invites::load(dir.path())
            .unwrap()
            .redeem(dir.path(), &t)
            .unwrap(),
        "reuse across processes"
    );
}

#[test]
fn concurrent_issue_and_redeem_lose_no_update() {
    // CLI-style issuers and node-style redeemers on one data dir, each with
    // its own `Invites` (as separate processes have). Without the lock a
    // load-modify-save pair overwrites the other's change.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    const THREADS: usize = 4;
    const EACH: usize = 6;
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || {
                let mut inv = Invites::default();
                (0..EACH)
                    .map(|_| inv.issue(&path).unwrap())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let tokens: Vec<[u8; 16]> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    assert_eq!(tokens.len(), THREADS * EACH);
    assert_eq!(
        Invites::load(&path).unwrap().len(),
        tokens.len(),
        "an issue was lost"
    );
    // Racing redeemers: every token redeems exactly once overall.
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let (path, tokens) = (path.clone(), tokens.clone());
            std::thread::spawn(move || {
                let mut inv = Invites::default();
                tokens
                    .iter()
                    .filter(|t| inv.redeem(&path, t).unwrap())
                    .count()
            })
        })
        .collect();
    let won: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
    assert_eq!(won, tokens.len(), "each token must redeem exactly once");
    assert_eq!(Invites::load(&path).unwrap().len(), 0);
}

#[test]
fn join_code_debug_hides_the_token() {
    let c = JoinCode {
        token: [7; 16],
        cert_fp: [0xab; 16],
        addr: "h:1".into(),
    };
    let dbg = format!("{c:?}");
    assert!(
        !dbg.contains(&b32(&c.token)) && !dbg.contains("[7"),
        "{dbg}"
    );
    assert!(dbg.contains("h:1") && dbg.contains("redacted"));
}

#[test]
fn invite_token_expires() {
    let dir = tempfile::tempdir().unwrap();
    let mut inv = Invites::default();
    let t0 = 1_000_000;
    let t = inv.issue_at(dir.path(), t0).unwrap();
    assert!(
        !inv.redeem_at(dir.path(), &t, t0 + INVITE_TTL_SECS).unwrap(),
        "expired at exactly the TTL"
    );
    let t2 = inv.issue_at(dir.path(), t0).unwrap();
    assert!(
        inv.redeem_at(dir.path(), &t2, t0 + INVITE_TTL_SECS - 1)
            .unwrap(),
        "valid just before"
    );
}

#[test]
fn invite_file_holds_no_redeemable_token() {
    let dir = tempfile::tempdir().unwrap();
    let mut inv = Invites::default();
    let t = inv.issue(dir.path()).unwrap();
    let text = std::fs::read_to_string(invite_path(dir.path())).unwrap();
    assert!(!text.contains(&hex(&t)) && !text.contains(&b32(&t)));
}

#[test]
fn handle_join_requires_ca_and_valid_request() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let ca_node = create(a.path(), "ca").unwrap();
    let mut inv = Invites::default();
    let token = inv.issue(a.path()).unwrap();
    let kp = KeyPair::generate_for(&PKCS_ED25519).unwrap();
    let pk = kp.public_key_raw().to_vec();
    let req = |token: [u8; 16], pk: Vec<u8>, name: &str| Message::JoinRequest {
        token,
        node_name: name.into(),
        public_key: pk,
    };
    // Bad key length / name are refused and do not burn the token.
    for bad in [
        req(token, vec![1; 31], "x"),
        req(token, pk.clone(), ""),
        req(token, pk.clone(), "a\nb"),
    ] {
        assert!(matches!(
            handle_join(&ca_node, &mut inv, a.path(), &bad).unwrap(),
            Message::Error { .. }
        ));
    }
    // A joined node (no CA key) cannot sign even with a valid token.
    let t = inv.issue(a.path()).unwrap();
    let Message::JoinAccepted {
        node_id,
        node_cert_der,
        ca_cert_der,
        cache_key,
        ..
    } = handle_join(&ca_node, &mut inv, a.path(), &req(t, pk.clone(), "beta")).unwrap()
    else {
        panic!("expected JoinAccepted")
    };
    // CF-28: the joiner gets the farm's cache secret, the same as the CA's.
    assert_eq!(Some(cache_key), ca_node.cache_key);
    let joined = install_join_response(
        b.path(),
        "beta",
        node_id,
        &kp,
        node_cert_der,
        ca_cert_der,
        cache_key,
    )
    .unwrap();
    assert_eq!(joined.cache_key, Some(cache_key));
    assert_eq!(load(b.path()).unwrap().unwrap().cache_key, Some(cache_key));
    let t = inv.issue(b.path()).unwrap();
    let reply = handle_join(&joined, &mut inv, b.path(), &req(t, pk.clone(), "gamma")).unwrap();
    assert!(matches!(reply, Message::Error { .. }));
    // The original token still works (nothing above consumed it).
    let ok = handle_join(
        &ca_node,
        &mut inv,
        a.path(),
        &req(token, pk.clone(), "delta"),
    )
    .unwrap();
    assert!(matches!(ok, Message::JoinAccepted { .. }));
    // Not a join request at all.
    assert!(matches!(
        handle_join(&ca_node, &mut inv, a.path(), &Message::Started).unwrap(),
        Message::Error { .. }
    ));
}

#[test]
fn ca_chooses_the_node_id() {
    let a = tempfile::tempdir().unwrap();
    let ca_node = create(a.path(), "ca").unwrap();
    let mut inv = Invites::default();
    let kp = KeyPair::generate_for(&PKCS_ED25519).unwrap();
    let mut seen = Vec::new();
    for i in 0..3 {
        let token = inv.issue(a.path()).unwrap();
        let req = Message::JoinRequest {
            token,
            node_name: format!("n{i}"),
            public_key: kp.public_key_raw().to_vec(),
        };
        let Message::JoinAccepted {
            node_id,
            node_cert_der,
            ..
        } = handle_join(&ca_node, &mut inv, a.path(), &req).unwrap()
        else {
            panic!("expected JoinAccepted")
        };
        // The certificate carries exactly the id the CA reported, and it is
        // nobody else's: not the CA's, not an earlier joiner's, not a value
        // a joiner could have predicted (the old requests used [9; 16]).
        assert_eq!(node_id_from_cert(&node_cert_der).unwrap(), node_id);
        assert_ne!(node_id, ca_node.node_id);
        assert_ne!(node_id, NodeId([9; 16]));
        assert!(!seen.contains(&node_id));
        seen.push(node_id);
    }
}

#[test]
fn joiner_rejects_inconsistent_response() {
    let a = tempfile::tempdir().unwrap();
    let ca_node = create(a.path(), "ca").unwrap();
    let mine = KeyPair::generate_for(&PKCS_ED25519).unwrap();
    let other = KeyPair::generate_for(&PKCS_ED25519).unwrap();
    let nid = NodeId([5; 16]);
    let ok_cert = sign_node_cert(&ca_node, "me", nid, mine.public_key_raw()).unwrap();
    let try_install = |cert: Vec<u8>, ca: Vec<u8>, nid: NodeId, kp: &KeyPair| {
        let d = tempfile::tempdir().unwrap();
        let r = install_join_response(d.path(), "me", nid, kp, cert, ca, [7; 32]);
        (r.is_ok(), load(d.path()).unwrap().is_some())
    };
    assert_eq!(
        try_install(ok_cert.clone(), ca_node.ca_cert_der.clone(), nid, &mine),
        (true, true)
    );
    // Certificate for somebody else's key.
    assert_eq!(
        try_install(ok_cert.clone(), ca_node.ca_cert_der.clone(), nid, &other),
        (false, false)
    );
    // Certificate for another node id.
    assert_eq!(
        try_install(
            ok_cert.clone(),
            ca_node.ca_cert_der.clone(),
            NodeId([6; 16]),
            &mine
        ),
        (false, false)
    );
    // Certificate from a different CA than the one handed over.
    let b = tempfile::tempdir().unwrap();
    let foreign = create(b.path(), "foreign").unwrap();
    assert_eq!(
        try_install(ok_cert, foreign.ca_cert_der.clone(), nid, &mine),
        (false, false)
    );
}
