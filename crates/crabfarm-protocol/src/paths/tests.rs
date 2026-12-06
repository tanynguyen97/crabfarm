use super::*;

fn win(s: &str) -> Option<String> {
    ClientPath::parse(PathStyle::Windows, s).map(|p| p.path)
}
fn cp(style: PathStyle, s: &str) -> ClientPath {
    ClientPath::parse(style, s).expect("valid test path")
}

/// CF-19: `COM0`, `LPT0` and the superscript spellings are device names too.
#[test]
fn all_numbered_device_names_are_refused() {
    for c in [
        "COM0", "LPT0", "COM1", "LPT9", "com¹", "COM²", "COM³", "LPT¹", "lpt²", "LPT³", "COM0.txt",
        "COM¹.rs", "lpt0 ",
    ] {
        assert!(!valid_component(c), "{c:?}");
    }
    for c in ["COM", "COM10", "LPT00", "COM¹²", "COMx", "com0x", "xCOM1"] {
        assert!(valid_component(c), "{c:?}");
    }
}

#[test]
fn windows_parse_normalizes() {
    assert_eq!(win(r"c:\Users\x\..\y\.\z"), Some(r"C:\Users\y\z".into()));
    assert_eq!(win("c:/Users/x/lib.rs"), Some(r"C:\Users\x\lib.rs".into()));
    assert_eq!(win(r"C:\a\b\\c\"), Some(r"C:\a\b\c".into()));
    assert_eq!(win(r"C:\"), Some(r"C:\".into()));
    assert_eq!(win(r"c:\a\.."), Some(r"C:\".into()));
    assert_eq!(win(r"\\?\c:\x\y"), Some(r"C:\x\y".into()));
    assert_eq!(win(r"\\?\UNC\srv\share\x"), Some(r"\\srv\share\x".into()));
    assert_eq!(win(r"\\srv\share"), Some(r"\\srv\share".into()));
    assert_eq!(win("//srv/share/a/../b"), Some(r"\\srv\share\b".into()));
}

#[test]
fn windows_parse_rejects() {
    assert_eq!(win(r"C:\.."), None);
    assert_eq!(win(r"C:\a\..\.."), None);
    assert_eq!(win(r"src\lib.rs"), None);
    assert_eq!(win("C:foo"), None);
    assert_eq!(win("C:"), None);
    assert_eq!(win(r"\\srv"), None);
    assert_eq!(win(r"\\srv\share\.."), None);
    assert_eq!(win(r"\\.\COM1"), None);
    assert_eq!(win(""), None);
}

#[test]
fn posix_parse() {
    let p = |s| ClientPath::parse(PathStyle::Posix, s).map(|p| p.path);
    assert_eq!(p("/a/./b/../c/"), Some("/a/c".into()));
    assert_eq!(p("/"), Some("/".into()));
    assert_eq!(p("/.."), None);
    assert_eq!(p("a/b"), None);
    // A backslash is a separator on a Windows peer, so it is refused on Posix too (CF-7).
    assert_eq!(p(r"/a\b"), None);
}

#[test]
fn starts_with_is_componentwise_and_case_insensitive_on_windows() {
    let a = cp(PathStyle::Windows, r"C:\Users\Me\Proj\src");
    assert!(a.starts_with(&cp(PathStyle::Windows, r"c:\users\me")));
    assert!(a.starts_with(&a.clone()));
    assert!(a.starts_with(&cp(PathStyle::Windows, r"C:\")));
    assert!(!cp(PathStyle::Windows, r"C:\ab").starts_with(&cp(PathStyle::Windows, r"C:\a")));
    assert!(!cp(PathStyle::Windows, r"D:\a").starts_with(&cp(PathStyle::Windows, r"C:\a")));
    assert!(!cp(PathStyle::Windows, r"C:\a").starts_with(&cp(PathStyle::Windows, r"C:\a\b")));
    let u = cp(PathStyle::Windows, r"\\Srv\Share\x");
    assert!(u.starts_with(&cp(PathStyle::Windows, r"\\srv\share")));
    assert!(!u.starts_with(&cp(PathStyle::Windows, r"\\srv\other")));
}

#[test]
fn starts_with_is_case_sensitive_on_posix() {
    let a = cp(PathStyle::Posix, "/Home/me/x");
    assert!(a.starts_with(&cp(PathStyle::Posix, "/Home/me")));
    assert!(!a.starts_with(&cp(PathStyle::Posix, "/home/me")));
    assert!(!cp(PathStyle::Posix, "/ab").starts_with(&cp(PathStyle::Posix, "/a")));
    assert!(a.starts_with(&cp(PathStyle::Posix, "/")));
    // Different styles never match.
    assert!(!a.starts_with(&cp(PathStyle::Windows, r"C:\")));
}

#[test]
fn roots() {
    assert_eq!(cp(PathStyle::Windows, r"c:\a\b").root().path, r"C:\");
    assert_eq!(
        cp(PathStyle::Windows, r"\\srv\share\a").root().path,
        r"\\srv\share"
    );
    assert_eq!(cp(PathStyle::Posix, "/a/b").root().path, "/");
    assert_eq!(cp(PathStyle::Windows, r"C:\").root().path, r"C:\");
}

/// True when mapping `p` yields something that is not strictly below the root.
fn escapes(m: &SandboxMap, p: &ClientPath) -> bool {
    let Some(out) = m.to_sandbox(p) else {
        return false;
    };
    match out.strip_prefix(&m.root) {
        Ok(rel) => !rel.components().all(|c| matches!(c, Component::Normal(_))),
        Err(_) => true,
    }
}

fn map() -> SandboxMap {
    SandboxMap::new(PathBuf::from("sbx").join("job1").join("root"))
}

#[test]
fn sandbox_layout() {
    let m = map();
    let r = &m.root;
    assert_eq!(
        m.to_sandbox(&cp(PathStyle::Windows, r"C:\a\b")),
        Some(r.join("C").join("a").join("b"))
    );
    assert_eq!(
        m.to_sandbox(&cp(PathStyle::Windows, r"\\srv\share\a")),
        Some(r.join("UNC").join("srv").join("share").join("a"))
    );
    assert_eq!(
        m.to_sandbox(&cp(PathStyle::Posix, "/a/b")),
        Some(r.join("_").join("a").join("b"))
    );
    assert_eq!(
        m.to_sandbox(&cp(PathStyle::Windows, r"D:\")),
        Some(r.join("D"))
    );
    assert_eq!(m.to_sandbox(&cp(PathStyle::Posix, "/")), Some(r.join("_")));
}

#[test]
fn sandbox_round_trips() {
    let m = map();
    for (style, s) in [
        (PathStyle::Windows, r"C:\Users\me\proj\src\lib.rs"),
        (PathStyle::Windows, r"D:\"),
        (PathStyle::Windows, r"\\srv\share\a\b.rs"),
        (PathStyle::Windows, r"\\srv\share"),
        (PathStyle::Windows, r"C:\with space\x"),
        (PathStyle::Posix, "/home/me/proj/src/lib.rs"),
        (PathStyle::Posix, "/"),
    ] {
        let p = cp(style, s);
        assert_eq!(
            m.from_sandbox(&m.to_sandbox(&p).expect("maps"), style),
            Some(p.clone()),
            "{s}"
        );
    }
}

#[test]
fn from_sandbox_rejects_outside_and_malformed() {
    let m = map();
    assert_eq!(
        m.from_sandbox(Path::new("elsewhere/C/a"), PathStyle::Windows),
        None
    );
    assert_eq!(m.from_sandbox(&m.root, PathStyle::Windows), None);
    assert_eq!(
        m.from_sandbox(&m.root.join("CC").join("a"), PathStyle::Windows),
        None
    );
    assert_eq!(
        m.from_sandbox(&m.root.join("UNC").join("srv"), PathStyle::Windows),
        None
    );
    assert_eq!(
        m.from_sandbox(&m.root.join("C").join("a"), PathStyle::Posix),
        None
    );
    assert_eq!(
        m.from_sandbox(&m.root.join("_").join("a"), PathStyle::Windows),
        None
    );
    // Escaping the sandbox through `..` is refused.
    assert_eq!(
        m.from_sandbox(&m.root.join("C").join("..").join(".."), PathStyle::Windows),
        None
    );
}

#[test]
fn remaps_distinct_roots_longest_first() {
    let m = map();
    let paths = [
        cp(PathStyle::Windows, r"C:\a"),
        cp(PathStyle::Windows, r"C:\b"),
        cp(PathStyle::Windows, r"\\srv\share\x"),
        cp(PathStyle::Windows, r"D:\z"),
    ];
    let r = m.remaps(&paths);
    assert_eq!(r.len(), 3);
    assert_eq!(r[0].1, r"\\srv\share");
    assert!(r[0].0.len() >= r[1].0.len() && r[1].0.len() >= r[2].0.len());
    let c = r.iter().find(|(_, c)| c == r"C:\").expect("C root");
    assert_eq!(c.0, m.render(&cp(PathStyle::Windows, r"C:\")));
    assert!(c.0.ends_with(if cfg!(windows) { r"root\C" } else { "root/C" }));
    let px = m.remaps(&[cp(PathStyle::Posix, "/a/b")]);
    assert_eq!(px[0].1, "/");
}

/// CF-7: every escape reproduced from the issue. On the old code each of
/// these parses and maps to a path outside the sandbox root.
#[test]
fn components_that_can_replace_the_path_are_rejected() {
    for s in [
        r"C:\a\D:\evil",
        r"C:\a\D:foo",
        r"C:\a\D:\x\y",
        r"C:\a\b:stream",
        r"C:\a\b\nul",
        r"C:\a\com1.txt",
        r"C:\a\x.",
        r"C:\a\x ",
        r"C:\a\b*c",
        r"C:\a\b?c",
        "C:\\a\\b\"c",
        r"C:\a\b<c",
        r"C:\a\b|c",
        "C:\\a\\b\u{1}c",
    ] {
        assert_eq!(win(s), None, "{s:?}");
    }
    for s in [r"\\srv\D:\x", r"\\COM1\share", r"\\srv\share\aux.rs"] {
        assert_eq!(win(s), None, "{s:?}");
    }
    let p = |s: &str| ClientPath::parse(PathStyle::Posix, s);
    for s in [
        r"/D:\Windows\x",
        r"/a\..\..\..\x",
        "/a/D:foo",
        "/a/CON",
        "/a/lpt9.txt",
        "/a/x.",
        "/a/b*c",
        "/a/b\u{0}c",
    ] {
        assert_eq!(p(s), None, "{s:?}");
    }
    // Ordinary names stay valid, including dots inside and device-like prefixes.
    assert_eq!(
        win(r"C:\a\console\com10\nullable\x.y.rs"),
        Some(r"C:\a\console\com10\nullable\x.y.rs".into())
    );
    assert_eq!(
        p("/a/.cargo/registry/serde-1.0/src/lib.rs").map(|p| p.path),
        Some("/a/.cargo/registry/serde-1.0/src/lib.rs".into())
    );
}

/// CF-7: a hand-built `ClientPath` (the fields are public and arrive from
/// the network) must never map outside the sandbox root either.
#[test]
fn hand_built_paths_never_leave_the_sandbox() {
    let m = SandboxMap::new(PathBuf::from("sbx").join("job1").join("root"));
    let evil = [
        (PathStyle::Windows, r"C:\a\D:\evil"),
        (PathStyle::Windows, r"C:\a\D:foo"),
        (PathStyle::Windows, r"C:\a\D:\x"),
        (PathStyle::Posix, r"/D:\Windows\x"),
        (PathStyle::Posix, r"/a\..\..\..\x"),
        (PathStyle::Posix, "/a/../../x"),
        (PathStyle::Windows, r"\\srv\share\D:\x"),
    ];
    for (style, s) in evil {
        let p = ClientPath {
            style,
            path: s.to_string(),
        };
        assert!(
            !escapes(&m, &p),
            "{s} maps outside the sandbox: {:?}",
            m.to_sandbox(&p)
        );
        assert_eq!(m.to_sandbox(&p), None, "{s} must be refused");
    }
}

#[cfg(windows)]
#[test]
fn render_uses_backslashes_only_on_windows() {
    let m = SandboxMap::new(PathBuf::from("E:/data/jobs/x/root"));
    assert_eq!(
        m.render(&cp(PathStyle::Windows, r"C:\a\b")),
        r"E:\data\jobs\x\root\C\a\b"
    );
}

#[test]
fn from_local_joins_cwd() {
    let cwd = if cfg!(windows) {
        Path::new(r"C:\work")
    } else {
        Path::new("/work")
    };
    let p = ClientPath::from_local(Path::new("src/lib.rs"), cwd).expect("abs");
    assert_eq!(
        p.path,
        if cfg!(windows) {
            r"C:\work\src\lib.rs"
        } else {
            "/work/src/lib.rs"
        }
    );
    assert_eq!(p.style, host_style());
    assert_eq!(p.to_local(), PathBuf::from(&p.path));
    let up = ClientPath::from_local(Path::new("../x"), cwd).expect("abs");
    assert_eq!(up.path, if cfg!(windows) { r"C:\x" } else { "/x" });
}

#[test]
fn stable_roots_use_components_and_handle_unicode_case_lengths() {
    let parse = |p| ClientPath::parse(PathStyle::Windows, p).unwrap();
    let roots = vec![(parse("C:\\\u{212a}elvin"), parse("C:\\stable"))];
    assert_eq!(
        super::cache_path(&parse("C:\\kelvin\\file.rs"), &roots, false),
        parse("C:\\stable\\file.rs")
    );
    assert_eq!(
        super::cache_path(&parse("C:\\kelvin-extra\\file.rs"), &roots, false),
        parse("C:\\kelvin-extra\\file.rs")
    );
}
