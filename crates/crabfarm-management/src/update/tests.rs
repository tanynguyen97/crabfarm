use super::install::{
    backup_files, binary_names, install_files, managed_names, record_version, replace_file,
    update_directory,
};
use super::*;
use std::path::{Path, PathBuf};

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
    let good = "https://github.com/tanynguyen97/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe";
    assert!(asset(&mk(good), "crabfarm-1.0.0-setup.exe").is_ok());
    for bad in [
        "http://github.com/tanynguyen97/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe",
        "https://github.com/someone/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe",
        "https://github.com/rennerdo30/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe", // Old upstream must be rejected.
        "https://github.com.evil.example/tanynguyen97/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe",
        "https://github.com/tanynguyen97/crabfarm/releases/download/v1.0.0/crabfarm-1.0.0-setup.exe?x=1",
        "https://github.com/tanynguyen97/crabfarm/releases/download/v0.9.0/crabfarm-1.0.0-setup.exe",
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
    // A build tree remains unregistered even when it contains sibling binaries.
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

#[test]
fn desktop_release_requires_a_complete_package_for_this_host() {
    let mut release = rel("v2.0.0", false, false);
    let add = |release: &mut ApiRelease, name: &str| {
        release.assets.push(ApiAsset {
            name: name.into(),
            browser_download_url: format!("{DOWNLOAD_PREFIX}{}/{name}", release.tag_name),
            size: 1,
        });
    };
    add(&mut release, "crabfarm-2.0.0-desktop.txt");
    assert!(desktop_release(&[release.clone()], &v("1.0.0")).is_none());
    add(&mut release, "SHA256SUMS.txt");
    if cfg!(windows) {
        add(&mut release, "crabfarm-2.0.0-setup.exe");
    } else if let Some(target) = host_target() {
        add(&mut release, "install.sh");
        add(&mut release, &format!("crabfarm-2.0.0-{target}.tar.gz"));
    } else {
        return;
    }
    assert!(desktop_release(&[release.clone()], &v("1.0.0")).is_some());
    assert!(desktop_release(&[release.clone()], &v("2.0.0")).is_none());
    release.prerelease = true;
    assert!(desktop_release(&[release], &v("1.0.0")).is_none());
}

#[test]
fn rollback_restores_all_four_binaries_after_partial_install() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("install");
    let work = temp.path().join("work");
    std::fs::create_dir(&dir).unwrap();
    std::fs::create_dir(&work).unwrap();
    for name in binary_names() {
        std::fs::write(dir.join(&name), name.as_bytes()).unwrap();
    }
    let names = binary_names();
    let backup = backup_files(&dir, &work, &names).unwrap();
    std::fs::write(dir.join(&names[0]), b"new").unwrap();
    std::fs::remove_file(dir.join(&names[1])).unwrap();
    for name in &names {
        replace_file(&dir, &backup, name).unwrap();
    }
    for name in names {
        assert_eq!(std::fs::read(dir.join(&name)).unwrap(), name.as_bytes());
        assert_eq!(std::fs::read(backup.join(&name)).unwrap(), name.as_bytes());
    }
}

#[test]
fn failed_commit_rolls_back_every_replaced_file() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("installed");
    let staged = temp.path().join("staged");
    std::fs::create_dir(&dir).unwrap();
    std::fs::create_dir(&staged).unwrap();
    let names = binary_names();
    for name in &names {
        std::fs::write(dir.join(name), b"old").unwrap();
        std::fs::write(staged.join(name), b"new").unwrap();
    }
    let backup = backup_files(&dir, temp.path(), &names).unwrap();
    assert!(install_files(&dir, &staged, &backup, &names, || bail!("commit failed")).is_err());
    for name in &names {
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"old");
    }
    std::fs::remove_file(staged.join(&names[1])).unwrap();
    assert!(install_files(&dir, &staged, &backup, &names, || Ok(())).is_err());
    for name in &names {
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"old");
    }
}

#[test]
fn staged_updates_accept_complete_bundles_in_any_directory() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("custom release folder");
    std::fs::create_dir(&dir).unwrap();
    for name in binary_names() {
        std::fs::write(dir.join(name), b"old executable").unwrap();
    }
    for kind in [InstallKind::Other(dir.clone()), InstallKind::Cargo] {
        assert_eq!(update_directory(&dir).unwrap(), dir);
        assert_eq!(update_directory(&dir).unwrap(), dir);
        assert_eq!(managed_names(&kind), binary_names());
    }
}

#[test]
fn staged_updates_require_a_complete_bundle_before_downloading() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for name in binary_names() {
        assert!(update_directory(dir).is_err());
        std::fs::write(dir.join(name), b"old executable").unwrap();
    }
    assert!(update_directory(dir).is_ok());
}

#[test]
fn portable_update_replaces_only_its_own_binaries() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("portable desktop");
    let registered = temp.path().join("separate registered install");
    let staged = temp.path().join("staged");
    for path in [&dir, &registered, &staged] {
        std::fs::create_dir(path).unwrap();
    }
    for name in binary_names() {
        std::fs::write(dir.join(&name), b"portable old").unwrap();
        std::fs::write(registered.join(&name), b"registered old").unwrap();
        std::fs::write(staged.join(&name), b"portable new").unwrap();
    }
    // A same-named file in a portable folder is not installer metadata to update.
    for name in ["uninstall.exe", "LICENSE.txt", "notes.txt"] {
        std::fs::write(dir.join(name), b"keep").unwrap();
        std::fs::write(staged.join(name), b"do not copy").unwrap();
    }
    let kind = install_kind(&dir, true, Some(&registered), None, &[], true);
    let destination = update_directory(&dir).unwrap();
    let names = managed_names(&kind);
    let backup = backup_files(&destination, temp.path(), &names).unwrap();
    install_files(&destination, &staged, &backup, &names, || {
        record_version(&kind, &v("2.0.0"))
    })
    .unwrap();
    for name in names {
        assert_eq!(std::fs::read(dir.join(&name)).unwrap(), b"portable new");
        assert_eq!(std::fs::read(backup.join(&name)).unwrap(), b"portable old");
        assert_eq!(
            std::fs::read(registered.join(&name)).unwrap(),
            b"registered old"
        );
    }
    for name in ["uninstall.exe", "LICENSE.txt", "notes.txt"] {
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"keep");
    }
}
