use super::*;

fn v(s: &str) -> Version {
    Version::parse(s).unwrap()
}

#[test]
fn versions_follow_semver_precedence() {
    let order = [
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-alpha.beta",
        "1.0.0-beta",
        "1.0.0-beta.2",
        "1.0.0-beta.11",
        "1.0.0-rc.1",
        "1.0.0-rc.10",
        "1.0.0",
        "1.0.1",
        "1.2.0",
        "10.0.0",
    ];
    for w in order.windows(2) {
        assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
    }
    assert_eq!(v("v1.2.3"), v("1.2.3"));
    assert_eq!(v("1.2.3+build.5").cmp(&v("1.2.3")), Ordering::Equal);
    for bad in [
        "1.2",
        "1.2.3.4",
        "01.2.3",
        "1.2.x",
        "1.2.3-",
        "1.2.3-a..b",
        "",
        "1.2.3-ä",
    ] {
        assert!(Version::parse(bad).is_none(), "{bad}");
    }
}

fn rel(tag: &str, draft: bool, pre: bool) -> ApiRelease {
    ApiRelease {
        tag_name: tag.into(),
        draft,
        prerelease: pre,
        assets: vec![],
    }
}

#[test]
fn the_newest_published_release_wins_and_prereleases_need_pre() {
    let list = vec![
        rel("v1.0.0", false, false),
        rel("v1.1.0-rc.1", false, true),
        rel("v1.2.0", true, false),
        rel("v1.0.1-rc.2", false, false), // a `-` tag counts as a prerelease
        rel("nightly", false, false),
        rel("v0.9.0", false, false),
    ];
    assert_eq!(pick_release(&list, false).unwrap().tag, "v1.0.0");
    assert_eq!(pick_release(&list, true).unwrap().tag, "v1.1.0-rc.1");
    assert!(pick_release(&[rel("v2.0.0", true, false)], true).is_none());
}

#[test]
fn only_this_repositorys_download_url_is_accepted() {
    let mk = |url: &str| Release {
        version: v("1.0.0"),
        tag: "v1.0.0".into(),
        assets: vec![ApiAsset {
            name: "crabfarm-1.0.0-setup.exe".into(),
            browser_download_url: url.into(),
            size: 10,
        }],
    };
    let good =
        "https://github.com/rennerdo30/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe";
    assert!(asset(&mk(good), "crabfarm-1.0.0-setup.exe").is_ok());
    for bad in [
        "http://github.com/rennerdo30/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe",
        "https://github.com/someone/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe",
        "https://github.com.evil.example/rennerdo30/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe",
        "https://github.com/rennerdo30/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe?x=1",
        "https://github.com/rennerdo30/crabfarm/releases/download/v0.9.0/crabfarm-1.0.0-setup.exe",
    ] {
        assert!(
            asset(&mk(bad), "crabfarm-1.0.0-setup.exe").is_err(),
            "{bad}"
        );
    }
    assert!(asset(&mk(good), "missing.exe").is_err());
}

#[test]
fn downloads_must_match_their_listed_checksum() {
    let data = b"setup bytes";
    let hex = data_encoding::HEXLOWER.encode(&Sha256::digest(data));
    let sums = parse_sums(&format!(
        "{hex}  crabfarm-1.0.0-setup.exe\n{hex} *install.sh\nnot a line\n{}  ../evil\n",
        "0".repeat(64)
    ));
    assert_eq!(sums.len(), 2, "{sums:?}");
    assert!(verify(&sums, "crabfarm-1.0.0-setup.exe", data).is_ok());
    assert!(verify(&sums, "install.sh", data).is_ok());
    assert!(verify(&sums, "crabfarm-1.0.0-setup.exe", b"other bytes").is_err());
    assert!(verify(&sums, "unlisted.tar.gz", data).is_err());
}

#[test]
fn the_install_kind_follows_where_the_executable_lives() {
    let setup = Path::new(r"C:\Users\u\AppData\Local\Programs\crabfarm");
    let home = Path::new(r"C:\Users\u\.cargo");
    let local = [PathBuf::from("/home/u/.local/bin")];
    assert_eq!(
        install_kind(
            Path::new(r"c:\users\u\appdata\local\programs\crabfarm\"),
            true,
            Some(setup),
            Some(home),
            &[],
            true
        ),
        InstallKind::WindowsSetup(PathBuf::from(
            r"c:\users\u\appdata\local\programs\crabfarm\"
        ))
    );
    assert_eq!(
        install_kind(
            Path::new(r"C:\Users\u\.cargo\bin"),
            true,
            Some(setup),
            Some(home),
            &[],
            true
        ),
        InstallKind::Cargo
    );
    assert!(matches!(
        install_kind(
            Path::new(r"E:\tools\crabfarm"),
            true,
            Some(setup),
            Some(home),
            &[],
            true
        ),
        InstallKind::Other(_)
    ));
    assert!(matches!(
        install_kind(
            Path::new("/home/u/.local/bin"),
            false,
            None,
            Some(Path::new("/home/u/.cargo")),
            &local,
            true
        ),
        InstallKind::Script(_)
    ));
    // A build tree has all three programs too, and is never overwritten.
    assert!(matches!(
        install_kind(
            Path::new("/home/u/src/crabfarm/target/release"),
            false,
            None,
            None,
            &local,
            true
        ),
        InstallKind::Other(_)
    ));
}
