use super::*;

#[test]
fn dep_info_preserves_escaped_spaces_drive_colons_and_environment_comments() {
    let portable = Portable {
        client: PathStyle::Windows,
        primary: Some((r"src\lib.rs".into(), "src/lib.rs".into())),
    };
    let input = "C:\\work\\out\\fixture.d: src/lib.rs src/sub\\ folder/helper.rs\n\nsrc/lib.rs:\nsrc/sub\\ folder/helper.rs:\n# env-dep:VALUE=literal/with/slashes\n";
    let expected = "C:\\work\\out\\fixture.d: src\\lib.rs src\\sub\\ folder\\helper.rs\n\nsrc\\lib.rs:\nsrc\\sub\\ folder\\helper.rs:\n# env-dep:VALUE=literal/with/slashes\n";
    assert_eq!(portable.dep_info(input), expected);
    assert_eq!(portable.dep_info("src/lib.rs"), r"src\lib.rs");
}

#[test]
fn source_inclusion_is_conservatively_refused_but_data_inclusion_is_allowed() {
    let portable = Portable {
        client: PathStyle::Windows,
        primary: None,
    };
    for input in [
        b"include!(\"x.rs\")".as_slice(),
        b"use std::include as imported;",
    ] {
        assert!(portable.validate_source(input).is_err());
    }
    assert!(
        portable
            .validate_source(b"const DATA: &str = include_str!(\"x.txt\");")
            .is_ok()
    );
    assert!(is_rust_source("/src/FILE.RS"));
    assert!(!is_rust_source("/src/data.txt"));
}
